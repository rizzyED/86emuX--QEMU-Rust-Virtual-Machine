#!/usr/bin/env python3
"""Puts the Android build of QEMU into the app project.

Downloads the Termux QEMU package and everything it depends on, checks each
file against the repository's SHA-256 index, and keeps only the engine, the
libraries it really links to, and the PC firmware. Libraries are renamed to
libx_*.so because Android only installs files named lib*.so, and so they can't
be mistaken for the phone's own libraries.

Needs: dpkg-deb, patchelf 0.17 or newer (pip install patchelf)
"""
import argparse
import hashlib
import json
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

REPO = "https://packages.termux.dev/apt/termux-main"
PACKAGE = "qemu-system-x86-64-headless"
PREFIX = "data/data/com.termux/files/usr"
# Part of Android itself; every phone has these.
ANDROID_LIBS = {"libc.so", "libm.so", "libdl.so", "liblog.so", "libandroid.so", "libaaudio.so", "libOpenSLES.so"}
FIRMWARE = ["bios-256k.bin", "vgabios-stdvga.bin", "vgabios-virtio.bin", "kvmvapic.bin"]
UEFI = ["edk2-x86_64-code.fd", "edk2-i386-vars.fd"]
ELF_MACHINE = {"aarch64": 183, "x86_64": 62}
ABI = {"aarch64": "arm64-v8a", "x86_64": "x86_64"}
PAGE = 16384  # Newer phones use 16 KB memory pages.


def get(url):
    with urllib.request.urlopen(url, timeout=120) as r:
        return r.read()


def read_index(text):
    packages = {}
    for block in text.strip().split("\n\n"):
        fields = dict(line.split(": ", 1) for line in block.splitlines() if not line.startswith(" ") and ": " in line)
        if "Package" in fields:
            packages[fields["Package"]] = fields
    return packages


def closure(packages, root):
    wanted, todo = {}, [root]
    while todo:
        name = todo.pop()
        if name in wanted:
            continue
        if name not in packages:
            sys.exit(f"Package {name} isn't in the repository.")
        wanted[name] = p = packages[name]
        for field in ("Depends", "Pre-Depends"):
            for dep in filter(None, p.get(field, "").split(",")):
                names = [re.split(r"[\s(:]", alt.strip())[0] for alt in dep.split("|")]
                todo.append(next((n for n in names if n in packages), names[0]))
    return wanted


def check_elf(path, arch):
    head = path.read_bytes()[:20]
    if head[:4] != b"\x7fELF" or struct.unpack("<H", head[18:20])[0] != ELF_MACHINE[arch]:
        sys.exit(f"{path.name} isn't an {arch} program.")


def needed(path):
    out = subprocess.run(["patchelf", "--print-needed", path], check=True, capture_output=True, text=True)
    return out.stdout.split()


def packaged_name(soname, taken):
    stem, _, version = soname.partition(".so")
    name = f"libx_{stem.removeprefix('lib')}.so"
    if name in taken:
        name = f"libx_{stem.removeprefix('lib')}{version.replace('.', '_')}.so"
    if name in taken:
        sys.exit(f"Two libraries would both be called {name}.")
    return name


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--repo", default=REPO)
    ap.add_argument("--arch", default="aarch64", choices=ELF_MACHINE)
    ap.add_argument("--main-dir", type=Path, default=Path(__file__).parent.parent / "app/src/main")
    args = ap.parse_args()
    libs_out = args.main_dir / "jniLibs" / ABI[args.arch]
    assets = args.main_dir / "assets"

    index = read_index(get(f"{args.repo}/dists/stable/main/binary-{args.arch}/Packages").decode())
    packages = closure(index, PACKAGE)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "root"
        root.mkdir()
        for name, p in sorted(packages.items()):
            print(f"  {name} {p['Version']}")
            deb = get(f"{args.repo}/{p['Filename']}")
            if hashlib.sha256(deb).hexdigest() != p["SHA256"]:
                sys.exit(f"{name} doesn't match its checksum. Stopping.")
            file = Path(tmp) / "package.deb"
            file.write_bytes(deb)
            subprocess.run(["dpkg-deb", "-x", file, root], check=True)
        usr = root / PREFIX

        # Follow real link dependencies from the engine; most packages only exist for their tools.
        found = {"qemu-system-x86_64": usr / "bin/qemu-system-x86_64"}
        todo = list(found)
        while todo:
            path = found[todo.pop()]
            check_elf(path.resolve(), args.arch)
            for lib in needed(path):
                candidate = usr / "lib" / lib
                if lib in found:
                    continue
                if candidate.exists():
                    if not candidate.resolve().is_relative_to(root.resolve()):
                        sys.exit(f"{lib} points outside the package.")
                    found[lib] = candidate
                    todo.append(lib)
                elif lib not in ANDROID_LIBS:
                    sys.exit(f"{path.name} needs {lib}, which no package provides.")

        names = {}
        for lib in sorted(found):
            names[lib] = "libqemu.so" if lib == "qemu-system-x86_64" else packaged_name(lib, names.values())

        libs_out.mkdir(parents=True, exist_ok=True)
        for old in [*libs_out.glob("libx_*.so"), libs_out / "libqemu.so"]:
            old.unlink(missing_ok=True)
        for lib, path in found.items():
            out = libs_out / names[lib]
            shutil.copyfile(path.resolve(), out)
            out.chmod(0o755)
            edit = ["patchelf", "--page-size", str(PAGE), "--set-rpath", "$ORIGIN"]
            if lib != "qemu-system-x86_64":
                edit += ["--set-soname", names[lib]]
            for dep in needed(path):
                if dep in names:
                    edit += ["--replace-needed", dep, names[dep]]
            subprocess.run([*edit, out], check=True)

        share = usr / "share/qemu"
        firmware = assets / "firmware"
        shutil.rmtree(firmware, ignore_errors=True)
        firmware.mkdir(parents=True)
        for name in FIRMWARE:
            shutil.copyfile(share / name, firmware / name)
        if all((share / n).exists() for n in UEFI):
            for name in UEFI:
                shutil.copyfile(share / name, firmware / name)
        else:
            print("warning: no UEFI firmware in this QEMU package; only BIOS VMs will work", file=sys.stderr)
        if list((usr / "lib/qemu").glob("*.so")):
            print("warning: this QEMU loads plug-in modules, which aren't packaged", file=sys.stderr)

    # Ships in the app: what it contains and where the matching source code is (GPL).
    (assets / "engine.json").write_text(json.dumps({
        "source": "https://github.com/termux/termux-packages",
        "packages": {n: {"version": p["Version"], "sha256": p["SHA256"]} for n, p in sorted(packages.items())},
    }, indent=1))
    shutil.copyfile(Path(__file__).parent.parent / "LICENSE", assets / "LICENSE")
    size = sum(f.stat().st_size for f in libs_out.iterdir()) >> 20
    print(f"Packaged the engine and {len(found) - 1} libraries ({size} MB).")


if __name__ == "__main__":
    main()
