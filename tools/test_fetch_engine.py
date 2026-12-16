#!/usr/bin/env python3
"""Runs fetch_engine.py against a tiny made-up package repository (needs gcc)."""
import hashlib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

PREFIX = "data/data/com.termux/files/usr"
SCRIPT = Path(__file__).parent / "fetch_engine.py"


class FetchEngine(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.repo = self.tmp / "repo"
        self.main = self.tmp / "main"
        self.index = []
        a, q = self.tree("liba"), self.tree("qemu-system-x86-64-headless")
        self.gcc("int b(void){return 40;}", a / "lib/libb.so.2.1", "-shared", "-Wl,-soname,libb.so.2")
        (a / "lib/libb.so.2").symlink_to("libb.so.2.1")
        self.gcc("int b(void); int a(void){return b()+2;}", a / "lib/liba.so", "-shared", "-Wl,-soname,liba.so", a / "lib/libb.so.2.1")
        self.gcc("int a(void); int main(){return a()-42;}", q / "bin/qemu-system-x86_64", a / "lib/liba.so", "-Wl,--allow-shlib-undefined")
        for f in ["bios-256k.bin", "vgabios-stdvga.bin", "vgabios-virtio.bin", "kvmvapic.bin", "edk2-x86_64-code.fd", "edk2-i386-vars.fd"]:
            (q / "share/qemu" / f).write_text(f)
        self.pack("liba", "")
        self.pack("unused-tool", "")
        self.pack("qemu-system-x86-64-headless", "liba (>= 1), unused-tool | other")

    def tree(self, name):
        usr = self.tmp / name / PREFIX
        for d in ["bin", "lib", "share/qemu"]:
            (usr / d).mkdir(parents=True)
        return usr

    def gcc(self, code, out, *flags):
        subprocess.run(["gcc", "-x", "c", "-", "-x", "none", "-fPIC", "-o", out, *flags], input=code, text=True, check=True)

    def pack(self, name, depends):
        d = self.tmp / name / "DEBIAN"
        d.mkdir(parents=True)
        (d / "control").write_text(f"Package: {name}\nVersion: 1\nArchitecture: all\nMaintainer: t\nDescription: t\n")
        self.repo.mkdir(exist_ok=True)
        deb = self.repo / f"{name}.deb"
        subprocess.run(["dpkg-deb", "-b", self.tmp / name, deb], check=True, stdout=subprocess.DEVNULL)
        digest = hashlib.sha256(deb.read_bytes()).hexdigest()
        self.index.append(f"Package: {name}\nVersion: 1\nDepends: {depends}\nFilename: {name}.deb\nSHA256: {digest}\n")

    def run_script(self):
        idx = self.repo / "dists/stable/main/binary-x86_64"
        idx.mkdir(parents=True, exist_ok=True)
        (idx / "Packages").write_text("\n".join(self.index))
        cmd = [sys.executable, SCRIPT, "--arch", "x86_64", "--repo", self.repo.as_uri(), "--main-dir", self.main]
        return subprocess.run(cmd, capture_output=True, text=True)

    def test_packages_a_working_engine(self):
        r = self.run_script()
        # libc.so.6 stands in for Android's libc.so here, so it must be reported as missing.
        self.assertIn("libc.so.6", r.stderr)
        text = SCRIPT.read_text().replace('ANDROID_LIBS = {', 'ANDROID_LIBS = {"libc.so.6", ')
        (self.tmp / "LICENSE").write_text("GPL")
        patched = self.tmp / "tools/fetch.py"
        patched.parent.mkdir()
        patched.write_text(text)
        cmd = [sys.executable, patched, "--arch", "x86_64", "--repo", self.repo.as_uri(), "--main-dir", self.main]
        r = subprocess.run(cmd, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        out = self.main / "jniLibs/x86_64"
        self.assertEqual({f.name for f in out.iterdir()}, {"libqemu.so", "libx_a.so", "libx_b.so"})
        self.assertEqual(subprocess.run([out / "libqemu.so"]).returncode, 0)
        self.assertEqual(len(list((self.main / "assets/firmware").iterdir())), 6)

    def test_refuses_a_tampered_package(self):
        with open(self.repo / "liba.deb", "ab") as f:
            f.write(b"x")
        r = self.run_script()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("doesn't match its checksum", r.stderr)


if __name__ == "__main__":
    unittest.main()
