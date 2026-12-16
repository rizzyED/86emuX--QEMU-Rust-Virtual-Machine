//! End-to-end: boots a real x86_64 ISO in QEMU through the core.
//!
//! Set EMUX_TEST_ISO to an image from tools/make_test_iso.sh; skipped otherwise.
use emux_core::config::{Firmware, Guest, VmConfig};
use emux_core::engine::Host;
use emux_core::session::{Phase, Session};
use emux_core::store::Store;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Rig {
    _dir: tempfile::TempDir,
    run: PathBuf,
    store: Store,
    iso: PathBuf,
}

fn rig() -> Option<Rig> {
    let iso = PathBuf::from(std::env::var_os("EMUX_TEST_ISO")?);
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    Some(Rig { run: dir.path().to_path_buf(), _dir: dir, store, iso })
}

fn host() -> Host {
    Host {
        qemu: "/usr/bin/qemu-system-x86_64".into(),
        firmware: std::env::var_os("EMUX_FIRMWARE").map_or("/usr/share/seabios".into(), PathBuf::from),
        lib_dir: "/nonexistent".into(),
        total_mb: 6000,
        avail_mb: 3000,
        width: 1600,
        height: 900,
        dns: None,
    }
}

fn config(network: bool) -> VmConfig {
    VmConfig {
        id: String::new(),
        name: "Test, with a comma".into(),
        guest: Guest::Linux,
        firmware: Firmware::Bios,
        auto_ram: false,
        ram_mb: 512,
        cpus: 2,
        disk_gb: 1,
        network,
        iso_first: false,
        iso_uri: None,
        iso_name: None,
    }
}

fn until(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !ok() {
        assert!(Instant::now() < end, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn disk_text(store: &Store, id: &str) -> String {
    let mut b = [0u8; 512];
    File::open(store.disk(id).unwrap()).unwrap().read_exact_at(&mut b, 0).unwrap();
    String::from_utf8_lossy(&b).trim_end_matches('\0').to_string()
}

fn save_ppm(s: &Session, path: &Path) {
    let (w, h) = s.display().size();
    let mut px = vec![0u32; w * h];
    assert!(s.display().draw(&mut px, w, h, w));
    let mut out = format!("P6 {w} {h} 255\n").into_bytes();
    px.iter().for_each(|p| out.extend(&p.to_le_bytes()[..3]));
    std::fs::write(path, out).unwrap();
}

#[test]
fn boots_types_resizes_and_powers_off() {
    let Some(r) = rig() else { return eprintln!("skipped: EMUX_TEST_ISO not set") };
    let iso = File::open(&r.iso).unwrap();
    assert!(emux_core::iso::inspect(&iso).unwrap().bios);
    let vm = r.store.create(config(true)).unwrap();
    let t = Instant::now();
    let s = Session::start(&r.store, &vm, &host(), &r.run, Some(iso.into())).unwrap();
    until("guest to boot and write to its disk", 180, || disk_text(&r.store, &vm.id).starts_with("BOOTED"));
    eprintln!("booted in {:?}", t.elapsed());

    // Typed text reaches the guest, with shift and symbols intact.
    s.type_text("echo \"Hi_$(nproc) ~{86emuX}\" >/dev/vda; sync\n").unwrap();
    until("typed command to run", 30, || disk_text(&r.store, &vm.id).starts_with("Hi_2 ~{86emuX}"));

    // Android key codes from a hardware keyboard work too.
    s.type_text("echo ").unwrap();
    for k in [46, 33, 30, 43, 43, 48] {
        assert!(s.key(k, true).unwrap() && s.key(k, false).unwrap());
        std::thread::sleep(Duration::from_millis(20));
    }
    s.type_text(" >/dev/vda; sync\n").unwrap();
    until("android keys to arrive", 30, || disk_text(&r.store, &vm.id).starts_with("reboot"));
    assert!(!s.key(24, true).unwrap(), "volume is not a PC key");

    assert_eq!(s.display().size(), (1600, 900), "starts at the requested shape");

    // The guest follows a new window size, as when scrcpy opens a differently sized display.
    until("resize support", 10, || s.display().request_size(1280, 720).unwrap());
    until("guest to switch resolution", 20, || s.display().size() == (1280, 720));
    s.display().request_size(1600, 900).unwrap();
    until("guest to switch back", 20, || s.display().size() == (1600, 900));
    s.display().pointer(100, 100, 0).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    if let Some(p) = std::env::var_os("EMUX_SCREENSHOT") {
        save_ppm(&s, Path::new(&p));
    }

    // Under memory pressure the guest really gives memory back.
    s.balance_memory(100, 200).unwrap();
    assert_eq!(s.status().balloon_mb, 448);

    s.set_paused(true).unwrap();
    until("pause", 5, || s.status().phase == Phase::Paused);
    s.set_paused(false).unwrap();
    until("resume", 5, || s.status().phase == Phase::Running);

    s.power_button().unwrap();
    assert!(s.wait_ended(Duration::from_secs(60)), "guest ignored the power button");
    assert_eq!(s.status().phase, Phase::PoweredOff);
    until("display to close", 5, || s.display().wait(0, Duration::ZERO).is_none());
}

#[test]
fn forced_stop_and_engine_failures_are_reported() {
    let Some(r) = rig() else { return eprintln!("skipped: EMUX_TEST_ISO not set") };
    let vm = r.store.create(config(false)).unwrap();
    let s = Session::start(&r.store, &vm, &host(), &r.run, None).unwrap();
    assert_eq!(s.status().phase, Phase::Running);
    s.kill();
    assert!(s.wait_ended(Duration::from_secs(5)));
    assert_eq!(s.status().phase, Phase::Killed);

    let mut broken = host();
    broken.firmware = "/nonexistent".into();
    let uefi = VmConfig { firmware: Firmware::Uefi, ..vm.clone() };
    let e = Session::start(&r.store, &uefi, &broken, &r.run, None).err().unwrap();
    assert!(e.0.contains("UEFI"), "{e}");

    // An engine that dies at once is reported, not waited on.
    let mut wrong = host();
    wrong.qemu = "/bin/false".into();
    let t = Instant::now();
    let e = Session::start(&r.store, &vm, &wrong, &r.run, None).err().unwrap();
    assert!(e.0.contains("stopped while starting"), "{e}");
    assert!(t.elapsed() < Duration::from_secs(3));

    let greedy = VmConfig { ram_mb: 30_000, ..vm };
    let e = Session::start(&r.store, &greedy, &host(), &r.run, None).err().unwrap();
    assert!(e.0.contains("at most"), "{e}");
}

/// Every combination the app offers must be a command line the engine accepts.
#[test]
fn engine_accepts_every_configuration() {
    let Some(r) = rig() else { return eprintln!("skipped: EMUX_TEST_ISO not set") };
    if std::env::var_os("EMUX_FIRMWARE").is_none() {
        return eprintln!("skipped: EMUX_FIRMWARE not set");
    }
    for guest in [Guest::Linux, Guest::Windows, Guest::Other] {
        for firmware in [Firmware::Bios, Firmware::Uefi] {
            let cfg = VmConfig { guest, firmware, iso_first: true, auto_ram: true, ..config(true) };
            let vm = r.store.create(cfg).unwrap();
            let iso = File::open(&r.iso).unwrap();
            let s = Session::start(&r.store, &vm, &host(), &r.run, Some(iso.into()))
                .unwrap_or_else(|e| panic!("{guest:?} {firmware:?}: {e}"));
            assert!(!s.wait_ended(Duration::from_secs(2)), "{guest:?} {firmware:?}: {:?}", s.status());
            s.kill();
            assert_eq!(s.status().phase, Phase::Killed);
            let dir = r.store.dir(&vm.id).unwrap();
            assert_eq!(dir.join("uefi-vars.fd").exists(), firmware == Firmware::Uefi);
            let log = std::fs::read_to_string(dir.join("engine.log")).unwrap();
            eprintln!("{guest:?} {firmware:?} ok {}", log.trim());
        }
    }
}
