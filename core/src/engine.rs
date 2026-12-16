//! Builds the QEMU command line and starts it with nothing it doesn't need.
use crate::config::{Firmware, Guest, VmConfig};
use crate::error::{err, Error, Result};
use serde::Deserialize;
use std::ffi::OsString;
use std::fs::File;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Where the engine lives on this device, and what the phone looks like right now.
#[derive(Debug, Clone, Deserialize)]
pub struct Host {
    pub qemu: PathBuf,
    /// Firmware files (BIOS, VGA BIOS, UEFI).
    pub firmware: PathBuf,
    pub lib_dir: PathBuf,
    pub total_mb: u32,
    pub avail_mb: u32,
    /// Screen shape the guest starts with.
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    /// DNS server for guests with network access.
    #[serde(default)]
    pub dns: Option<std::net::Ipv4Addr>,
}

fn default_width() -> u32 {
    1280
}

fn default_height() -> u32 {
    720
}

pub struct Paths {
    pub disk: PathBuf,
    pub uefi_vars: PathBuf,
    pub log: PathBuf,
    pub qmp: PathBuf,
    pub vnc: PathBuf,
}

const UEFI_CODE: [&str; 2] = ["edk2-x86_64-code.fd", "OVMF_CODE_4M.fd"];
const UEFI_VARS: [&str; 2] = ["edk2-i386-vars.fd", "OVMF_VARS_4M.fd"];

/// QEMU splits option values at commas, so a literal one is doubled.
fn esc(v: impl AsRef<Path>) -> String {
    v.as_ref().to_string_lossy().replace(',', ",,")
}

fn firmware(host: &Host, names: &[&str]) -> Result<PathBuf> {
    names
        .iter()
        .map(|n| host.firmware.join(n))
        .find(|p| p.is_file())
        .ok_or_else(|| Error("UEFI firmware isn't included in this build. Switch the VM to BIOS.".into()))
}

pub fn args(cfg: &VmConfig, ram_mb: u32, cache_mb: u32, host: &Host, p: &Paths, has_iso: bool) -> Result<Vec<String>> {
    let mut a: Vec<String> = Vec::new();
    let mut add = |flag: &str, value: String| {
        a.push(flag.into());
        a.push(value);
    };
    let windows = cfg.guest == Guest::Windows;
    let linux = cfg.guest == Guest::Linux;

    add("-name", esc(&cfg.name));
    add("-machine", "q35,vmport=off".into());
    add("-accel", format!("tcg,thread=multi,tb-size={cache_mb}"));
    // Modern enough for current systems, without the AVX that is slow to translate.
    add("-cpu", "Nehalem".into());
    add("-smp", format!("cpus={0},sockets=1,cores={0}", cfg.cpus));
    add("-m", ram_mb.to_string());
    add("-L", host.firmware.to_string_lossy().into());
    add("-rtc", if windows { "base=localtime" } else { "base=utc" }.into());
    add("-display", "none".into());
    add("-qmp", format!("unix:{},server=on,wait=off", esc(&p.qmp)));
    add("-vnc", format!("unix:{}", esc(&p.vnc)));
    let (w, h) = (host.width.clamp(640, 2560) & !7, host.height.clamp(480, 2560) & !1);
    add("-device", format!("{},xres={w},yres={h}", if linux { "virtio-vga" } else { "VGA" }));
    add("-device", "qemu-xhci,id=usb".into());
    add("-device", "usb-tablet,bus=usb.0".into());
    add("-device", "virtio-balloon-pci,id=balloon".into());
    if linux {
        add("-device", "virtio-rng-pci".into());
    }

    if cfg.firmware == Firmware::Uefi {
        add("-drive", format!("if=pflash,format=raw,readonly=on,file={}", esc(firmware(host, &UEFI_CODE)?)));
        add("-drive", format!("if=pflash,format=raw,file={}", esc(&p.uefi_vars)));
    }

    // An empty disk isn't bootable, so disk-first still starts the installer,
    // then boots the installed system on later starts.
    let (disk_order, iso_order) = if cfg.iso_first { (1, 0) } else { (0, 1) };
    add("-drive", format!("if=none,id=disk,format=raw,discard=unmap,detect-zeroes=unmap,file={}", esc(&p.disk)));
    let disk = if linux { "virtio-blk-pci" } else { "ide-hd,bus=ide.0" };
    add("-device", format!("{disk},drive=disk,bootindex={disk_order}"));
    if has_iso {
        add("-drive", "if=none,id=iso,media=cdrom,format=raw,readonly=on,file=/dev/fdset/1".into());
        add("-device", format!("ide-cd,bus=ide.1,drive=iso,bootindex={iso_order}"));
    }

    if cfg.network {
        let dns = host.dns.map_or("1.1.1.1".into(), |d| d.to_string());
        add("-netdev", format!("user,id=net,ipv6=off,dns={dns}"));
        // No boot ROM: nothing boots from the network here.
        add("-device", format!("{},netdev=net,romfile=", if linux { "virtio-net-pci" } else { "e1000e" }));
    }
    a.push("-nodefaults".into());
    a.push("-no-user-config".into());
    Ok(a)
}

/// Creates this VM's own copy of the UEFI settings on first use.
pub fn prepare_uefi(cfg: &VmConfig, host: &Host, p: &Paths) -> Result<()> {
    if cfg.firmware == Firmware::Uefi && !p.uefi_vars.exists() {
        let template = std::fs::read(firmware(host, &UEFI_VARS)?)?;
        let tmp = p.uefi_vars.with_extension("tmp");
        std::io::Write::write_all(&mut crate::store::private_file(&tmp)?, &template)?;
        std::fs::rename(tmp, &p.uefi_vars)?;
    }
    Ok(())
}

/// Must be called from a thread that outlives the VM: the engine is killed when that thread ends.
pub fn spawn(host: &Host, mut args: Vec<String>, iso: Option<&OwnedFd>, p: &Paths) -> Result<Child> {
    if !host.qemu.is_file() {
        return err("The x86 engine is missing from this build.");
    }
    let iso_fd = iso.map(AsRawFd::as_raw_fd);
    if let Some(fd) = iso_fd {
        args.splice(0..0, ["-add-fd".to_string(), format!("fd={fd},set=1,opaque=iso")]);
    }
    let log: File = crate::store::private_file(&p.log)?;
    let dir = p.log.parent().unwrap_or(Path::new("/"));
    let env: [(&str, OsString); 3] =
        [("LD_LIBRARY_PATH", host.lib_dir.clone().into()), ("TMPDIR", dir.into()), ("HOME", dir.into())];
    let mut cmd = Command::new(&host.qemu);
    cmd.args(args)
        .env_clear()
        .envs(env)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log));
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            if let Some(fd) = iso_fd {
                if libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    cmd.spawn().map_err(|e| Error(format!("The x86 engine couldn't start: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::sample;

    fn build(cfg: &VmConfig) -> String {
        let host = Host {
            qemu: "/q".into(),
            firmware: "/fw".into(),
            lib_dir: "/l".into(),
            total_mb: 4000,
            avail_mb: 2000,
            width: 1600,
            height: 720,
            dns: None,
        };
        let p = |s: &str| PathBuf::from(s);
        let paths = Paths { disk: p("/d"), uefi_vars: p("/v"), log: p("/log"), qmp: p("/q"), vnc: p("/n") };
        args(cfg, 512, 128, &host, &paths, true).unwrap().join(" ")
    }

    #[test]
    fn names_cannot_inject_options() {
        let mut c = sample();
        c.name = "x,debug-threads=on".into();
        assert!(build(&c).contains("-name x,,debug-threads=on "));
    }

    #[test]
    fn network_is_off_unless_asked_for() {
        let mut c = sample();
        assert!(!build(&c).contains("netdev"));
        c.network = true;
        assert!(build(&c).contains("-netdev user,id=net,ipv6=off,dns=1.1.1.1"));
        assert!(!build(&c).contains("hostfwd"));
    }
}
