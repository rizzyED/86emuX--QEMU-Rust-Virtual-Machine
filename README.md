# 86emuX

Runs x86_64 operating systems from ISO files on arm64 Android phones (Android 11 and newer).

- **Engine:** QEMU, translating x86_64 code to arm64
- **Core:** Rust (`core/`) for VM storage, ISO checks, memory management, engine control, display and input
- **App:** Kotlin with Android's built-in UI toolkit (`app/`)

Version 0.1.0 has been tested on a PC, **not yet on a phone**. See [Not tested yet](#not-tested-yet).

## Build the APK

The easy way is GitHub:

1. Push this folder to a GitHub repository.
2. Open **Actions → Build APK** and wait for it to finish.
3. Download **86emuX-apk** from the run, unzip it, and install the APK on your phone.

To build on a Linux PC you need JDK 17, the Android SDK and NDK, Rust, `dpkg-deb`, and `pip install patchelf==0.17.2.4`. Run the steps of the `apk` job in `.github/workflows/build.yml`.

Each GitHub build is signed with a new debug key, so uninstall the old app before installing a newer build. **That deletes your VMs.** Before you keep anything important in a VM, create your own signing key and build with `./gradlew assembleRelease`. The variables to set are in `app/build.gradle.kts`.

## First run

Start with **Alpine Linux, "Virtual", x86_64**. It is small and shows quickly how fast your phone is. Full desktops and Windows 10/11 will be slow.

| Action | How |
|---|---|
| Move the pointer | Slide one finger |
| Click / right-click | Tap / tap with two fingers |
| Scroll | Slide two fingers |
| Drag | Tap, then touch again and slide |
| Shortcuts such as Ctrl+C | Menu → Show extra keys, tap Ctrl, then type C |

## How the main features behave

**Separate VMs.** Each VM has its own private folder with its settings, disk and UEFI state. One VM runs at a time.

**Memory.** "Automatic" sizes the VM from what is free when it starts. While it runs, 86emuX takes memory back when Android runs low and returns it later. The guest needs a virtio balloon driver for that: Linux has one, Windows doesn't by default.

**Screen size and scrcpy.** The guest is asked to match the app's window whenever it changes. Plain scrcpy mirroring doesn't change the phone's screen, so nothing happens there. To get a PC-sized screen, open the app on its own scrcpy display:

```
scrcpy --new-display=1920x1080 --start-app=com.emux86.app
```

Guests without a resizable display driver are scaled instead.

**Focus mode.** It keeps you in the VM until the VM shuts down or the phone turns off. On a normal phone it uses Android's app pinning, which can still be undone with the system gesture. To block that too, make 86emuX the device owner. This only works on a phone with no accounts set up:

```
adb shell dpm set-device-owner com.emux86.app/.AdminReceiver
```

If a VM hangs, hold both volume buttons for 10 seconds to force it off. Android can still close any app if the phone runs out of memory.

**Graphics.** The phone's display hardware scales the picture. 3D acceleration inside the VM isn't included yet.

## Security

- VM files are private to the app and left out of backups.
- Networking is off for each VM unless you turn it on. When on, the guest can also reach the phone's own services and devices on your Wi-Fi.
- ISO files are opened read-only and checked before the engine sees them.
- Everything the engine sends back is bounds-checked in Rust.
- The engine starts with a clean environment and can't gain privileges. Its control sockets are in private storage.
- Engine downloads are checked against the package index's SHA-256 list. The index itself is trusted through HTTPS only.

**Main remaining risk:** QEMU is C code, and its developers don't treat this kind of emulation as a security barrier. A malicious guest that broke out would have 86emuX's permissions: its VM files and internet access. Only run systems you trust, and rebuild now and then to pick up QEMU fixes.

## Tests

```
sudo tools/make_test_iso.sh /tmp/test.iso
cd core && EMUX_TEST_ISO=/tmp/test.iso EMUX_FIRMWARE=/path/to/firmware cargo test -- --test-threads=1
python3 tools/test_fetch_engine.py
```

The first test run boots a real x86_64 Linux in QEMU through the core, types into it, resizes it, pauses it and powers it off.

### Not tested yet

- Anything on a phone: speed, touch, keyboard, focus mode, scrcpy, and the Android build of QEMU
- Installing a full system, and Windows guests beyond starting the engine
- Android 17's app memory limits

## Not in this version

3D acceleration, sound, USB devices, shared folders, snapshots, and running several VMs at once.

## License

GPL-3.0-or-later, because the app ships with QEMU. If you share the APK, share this source too. The bundled package versions are listed in `assets/engine.json` inside the APK.
