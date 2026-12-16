//! A running VM: the engine process plus its control and display links.
use crate::config::VmConfig;
use crate::engine::{self, Host, Paths};
use crate::error::{err, Error, Result};
use crate::keys;
use crate::memory;
use crate::qmp::Qmp;
use crate::rfb::Display;
use crate::store::Store;
use serde::Serialize;
use serde_json::json;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Running,
    Paused,
    /// The system inside shut itself down.
    PoweredOff,
    /// The user forced it off.
    Killed,
    Crashed,
}

impl Phase {
    pub fn ended(self) -> bool {
        !matches!(self, Phase::Running | Phase::Paused)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub phase: Phase,
    pub detail: Option<String>,
    pub ram_mb: u32,
    pub balloon_mb: u32,
}

struct Shared {
    status: Mutex<Status>,
    changed: Condvar,
    guest_shutdown: Mutex<bool>,
    kill_requested: Mutex<bool>,
    pid: i32,
}

pub struct Session {
    pub vm_id: String,
    shared: Arc<Shared>,
    qmp: Qmp,
    display: Display,
    input: Mutex<()>,
}

impl Session {
    pub fn start(store: &Store, cfg: &VmConfig, host: &Host, run_dir: &Path, iso: Option<OwnedFd>) -> Result<Session> {
        let dir = store.dir(&cfg.id)?;
        let paths = Paths {
            disk: store.disk(&cfg.id)?,
            uefi_vars: dir.join("uefi-vars.fd"),
            log: dir.join("engine.log"),
            qmp: socket(run_dir, &cfg.id, "q")?,
            vnc: socket(run_dir, &cfg.id, "v")?,
        };
        let plan = memory::plan(host.total_mb, host.avail_mb);
        let ram_mb = if cfg.auto_ram { plan.recommended_mb } else { cfg.ram_mb };
        if ram_mb > plan.max_mb {
            return err(format!("This phone can give a VM at most {} MB of memory.", plan.max_mb));
        }
        engine::prepare_uefi(cfg, host, &paths)?;
        let args = engine::args(cfg, ram_mb, plan.code_cache_mb, host, &paths, iso.is_some())?;

        // The engine dies with the thread that started it, so one thread owns it start to finish.
        let (tx, rx) = sync_channel(1);
        let (log, host2) = (paths.log.clone(), host.clone());
        let (qmp_path, vnc_path) = (paths.qmp.clone(), paths.vnc.clone());
        std::thread::Builder::new().name("engine".into()).spawn(move || {
            let mut child = match engine::spawn(&host2, args, iso.as_ref(), &paths) {
                Ok(c) => c,
                Err(e) => return drop(tx.send(Err(e))),
            };
            drop(iso);
            let shared = Arc::new(Shared {
                status: Mutex::new(Status { phase: Phase::Running, detail: None, ram_mb, balloon_mb: ram_mb }),
                changed: Condvar::new(),
                guest_shutdown: Mutex::new(false),
                kill_requested: Mutex::new(false),
                pid: child.id() as i32,
            });
            let _ = tx.send(Ok(shared.clone()));
            let exit = wait_without_reaping(&child);
            let mut s = shared.status.lock().unwrap();
            // Reaped under the lock, so `force_stop` can never signal a recycled pid.
            let code = child.wait().ok();
            (s.phase, s.detail) = if *shared.kill_requested.lock().unwrap() {
                (Phase::Killed, None)
            } else if *shared.guest_shutdown.lock().unwrap() || (exit && code.is_some_and(|c| c.success())) {
                (Phase::PoweredOff, None)
            } else {
                (Phase::Crashed, Some(log_tail(&paths.log)))
            };
            drop(s);
            shared.changed.notify_all();
            let _ = std::fs::remove_file(&paths.qmp);
            let _ = std::fs::remove_file(&paths.vnc);
        })?;
        let shared = rx.recv().map_err(|_| Error("The x86 engine couldn't start.".into()))??;

        let links = || -> Result<(Qmp, Display)> {
            let events = shared.clone();
            let qmp = Qmp::new(connect(&qmp_path, &shared, &log)?, move |name, data| {
                let set = |phase| {
                    let mut s = events.status.lock().unwrap();
                    if !s.phase.ended() {
                        s.phase = phase;
                    }
                };
                match name {
                    "SHUTDOWN" if data["guest"] == true => *events.guest_shutdown.lock().unwrap() = true,
                    "STOP" => set(Phase::Paused),
                    "RESUME" => set(Phase::Running),
                    _ => {}
                }
            })?;
            Ok((qmp, Display::connect(connect(&vnc_path, &shared, &log)?)?))
        };
        match links() {
            Ok((qmp, display)) => {
                Ok(Session { vm_id: cfg.id.clone(), shared, qmp, display, input: Mutex::new(()) })
            }
            Err(e) => {
                force_stop(&shared);
                Err(e)
            }
        }
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    pub fn display(&self) -> &Display {
        &self.display
    }

    /// Waits for the VM to end, up to `timeout`.
    pub fn wait_ended(&self, timeout: Duration) -> bool {
        let s = self.shared.status.lock().unwrap();
        let (s, _) = self.shared.changed.wait_timeout_while(s, timeout, |s| !s.phase.ended()).unwrap();
        s.phase.ended()
    }

    /// Presses the virtual power button; the system inside decides what to do.
    pub fn power_button(&self) -> Result<()> {
        self.qmp.run("system_powerdown", json!({})).map(drop)
    }

    pub fn reset(&self) -> Result<()> {
        self.qmp.run("system_reset", json!({})).map(drop)
    }

    pub fn set_paused(&self, paused: bool) -> Result<()> {
        self.qmp.run(if paused { "stop" } else { "cont" }, json!({})).map(drop)
    }

    /// Like pulling the plug. Lets the engine flush the disk first if it still answers.
    pub fn kill(&self) {
        *self.shared.kill_requested.lock().unwrap() = true;
        let asked = self.qmp.run("quit", json!({})).is_ok();
        if !(asked && self.wait_ended(Duration::from_secs(3))) {
            force_stop(&self.shared);
        }
    }

    /// Called every few seconds with Android's memory readings.
    pub fn balance_memory(&self, avail_mb: u32, threshold_mb: u32) -> Result<()> {
        let s = self.status();
        if s.phase != Phase::Running {
            return Ok(());
        }
        let target = memory::balloon_target(s.ram_mb, s.balloon_mb, avail_mb, threshold_mb);
        if target != s.balloon_mb {
            self.qmp.run("balloon", json!({"value": u64::from(target) << 20}))?;
            self.shared.status.lock().unwrap().balloon_mb = target;
        }
        Ok(())
    }

    /// Returns false for keys a PC doesn't have.
    pub fn key(&self, android_key: i32, down: bool) -> Result<bool> {
        let Some(code) = keys::android_to_scancode(android_key) else { return Ok(false) };
        let _one_at_a_time = self.input.lock().unwrap();
        self.display.key(code, down)?;
        Ok(true)
    }

    /// Types text on a US keyboard, skipping characters it doesn't have.
    pub fn type_text(&self, text: &str) -> Result<()> {
        let _one_at_a_time = self.input.lock().unwrap();
        for (code, shift) in text.chars().filter_map(keys::char_to_scancode) {
            if shift {
                self.display.key(keys::SHIFT, true)?;
            }
            self.display.key(code, true)?;
            self.display.key(code, false)?;
            if shift {
                self.display.key(keys::SHIFT, false)?;
            }
            // The emulated keyboard buffers only 16 bytes.
            std::thread::sleep(Duration::from_millis(12));
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        force_stop(&self.shared);
    }
}

fn force_stop(shared: &Shared) {
    let s = shared.status.lock().unwrap();
    if !s.phase.ended() {
        // SAFETY: the child isn't reaped until `phase` ends, which needs this lock.
        unsafe { libc::kill(shared.pid, libc::SIGKILL) };
    }
}

/// Blocks until the child exits but leaves it as a zombie, keeping its pid reserved.
fn wait_without_reaping(child: &std::process::Child) -> bool {
    loop {
        // SAFETY: zeroed siginfo_t is valid, and waitid only writes to it.
        let r = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(libc::P_PID, child.id() as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT)
        };
        if r == 0 {
            return true;
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return false;
        }
    }
}

fn socket(run_dir: &Path, id: &str, kind: &str) -> Result<PathBuf> {
    let p = run_dir.join(format!("{id}.{kind}"));
    if p.as_os_str().len() > 100 {
        return err("App storage path is too long.");
    }
    match std::fs::remove_file(&p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(p),
    }
}

fn connect(path: &Path, shared: &Shared, log: &Path) -> Result<UnixStream> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(s) = UnixStream::connect(path) {
            return Ok(s);
        }
        if shared.status.lock().unwrap().phase.ended() {
            return err(format!("The x86 engine stopped while starting.\n{}", log_tail(log)));
        }
        if Instant::now() > deadline {
            return err("The x86 engine took too long to start.");
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn log_tail(log: &Path) -> String {
    let text = std::fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(6)..].join("\n")
}
