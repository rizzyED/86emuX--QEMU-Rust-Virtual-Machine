//! VM containers: one folder per VM holding its settings, disk and firmware state.
use crate::config::{valid_id, VmConfig};
use crate::error::{err, Error, Result};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const GB: u64 = 1 << 30;

pub struct Store {
    root: PathBuf,
}

impl Store {
    /// `base` is the app's private files folder.
    pub fn open(base: &Path) -> Result<Self> {
        let root = base.join("vms");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&root)?;
        Ok(Store { root })
    }

    pub fn dir(&self, id: &str) -> Result<PathBuf> {
        if !valid_id(id) {
            return err("Unknown VM.");
        }
        Ok(self.root.join(id))
    }

    pub fn disk(&self, id: &str) -> Result<PathBuf> {
        Ok(self.dir(id)?.join("disk.img"))
    }

    pub fn list(&self) -> Result<Vec<VmConfig>> {
        let mut vms: Vec<VmConfig> = fs::read_dir(&self.root)?
            .flatten()
            .filter_map(|e| self.get(e.file_name().to_str()?).ok())
            .collect();
        vms.sort_by_key(|v| (v.name.to_lowercase(), v.id.clone()));
        Ok(vms)
    }

    pub fn get(&self, id: &str) -> Result<VmConfig> {
        let raw = fs::read(self.dir(id)?.join("config.json")).map_err(|_| Error("This VM no longer exists.".into()))?;
        let mut cfg: VmConfig = serde_json::from_slice(&raw)?;
        cfg.id = id.to_string();
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn create(&self, mut cfg: VmConfig) -> Result<VmConfig> {
        cfg.validate()?;
        cfg.id = new_id()?;
        self.build(&cfg.id, |dir| {
            let disk = private_file(&dir.join("disk.img"))?;
            disk.set_len(u64::from(cfg.disk_gb) * GB)?;
            write_config(dir, &cfg)
        })?;
        Ok(cfg)
    }

    /// Saves settings. A disk can grow but never shrink, since that would cut off data.
    pub fn update(&self, cfg: &VmConfig) -> Result<()> {
        cfg.validate()?;
        let old = self.get(&cfg.id)?;
        if cfg.disk_gb < old.disk_gb {
            return err("A disk can be made bigger, not smaller.");
        }
        if cfg.disk_gb > old.disk_gb {
            let disk = OpenOptions::new().write(true).open(self.disk(&cfg.id)?)?;
            disk.set_len(u64::from(cfg.disk_gb) * GB)?;
        }
        write_config(&self.dir(&cfg.id)?, cfg)
    }

    pub fn duplicate(&self, id: &str, name: &str) -> Result<VmConfig> {
        let mut cfg = self.get(id)?;
        let from = self.dir(id)?;
        cfg.id = new_id()?;
        cfg.name = name.trim().to_string();
        cfg.validate()?;
        self.build(&cfg.id, |dir| {
            for name in ["disk.img", "uefi-vars.fd"] {
                if let Ok(src) = File::open(from.join(name)) {
                    copy_sparse(&src, &private_file(&dir.join(name))?)?;
                }
            }
            write_config(dir, &cfg)
        })?;
        Ok(cfg)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        fs::remove_dir_all(self.dir(id)?)?;
        Ok(())
    }

    /// Builds in a hidden folder and renames it, so a failure never leaves half a VM.
    fn build(&self, id: &str, fill: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        let tmp = self.root.join(format!(".new-{id}"));
        fs::DirBuilder::new().mode(0o700).create(&tmp)?;
        let done = fill(&tmp).and_then(|()| Ok(fs::rename(&tmp, self.root.join(id))?));
        if done.is_err() {
            let _ = fs::remove_dir_all(&tmp);
        }
        done
    }

    /// Removes leftovers from copies that were interrupted. Call once at app start.
    pub fn sweep(&self) -> Result<()> {
        for e in fs::read_dir(&self.root)?.flatten() {
            if e.file_name().to_string_lossy().starts_with(".new-") {
                let _ = fs::remove_dir_all(e.path());
            }
        }
        Ok(())
    }
}

pub fn private_file(path: &Path) -> Result<File> {
    Ok(OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?)
}

fn write_config(dir: &Path, cfg: &VmConfig) -> Result<()> {
    let tmp = dir.join("config.json.tmp");
    let mut f = private_file(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(cfg)?)?;
    f.sync_all()?;
    fs::rename(tmp, dir.join("config.json"))?;
    Ok(())
}

fn new_id() -> Result<String> {
    let mut raw = [0u8; 8];
    File::open("/dev/urandom")?.read_exact(&mut raw)?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// Copies only the parts of a disk that hold data.
fn copy_sparse(src: &File, dst: &File) -> Result<()> {
    let len = src.metadata()?.len();
    dst.set_len(len)?;
    let mut buf = vec![0u8; 1 << 20];
    let seek = |from: u64, whence| {
        // SAFETY: plain lseek on a file descriptor we hold open.
        let r = unsafe { libc::lseek64(src.as_raw_fd(), from as i64, whence) };
        u64::try_from(r).ok()
    };
    let mut pos = 0;
    while pos < len {
        let Some(start) = seek(pos, libc::SEEK_DATA) else { break };
        let end = seek(start, libc::SEEK_HOLE).unwrap_or(len).min(len);
        pos = start;
        while pos < end {
            let want = buf.len().min((end - pos) as usize);
            let n = src.read_at(&mut buf[..want], pos)?;
            if n == 0 {
                return err("The disk changed while it was being copied.");
            }
            dst.write_all_at(&buf[..n], pos)?;
            pos += n as u64;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::sample;
    use std::os::unix::fs::MetadataExt;

    fn store() -> (tempfile::TempDir, Store) {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        (d, s)
    }

    #[test]
    fn create_list_update_delete() {
        let (_d, s) = store();
        let mut vm = s.create(sample()).unwrap();
        assert_eq!(s.list().unwrap(), vec![vm.clone()]);
        let meta = fs::metadata(s.disk(&vm.id).unwrap()).unwrap();
        assert_eq!(meta.len(), 4 * GB);
        assert!(meta.blocks() < 100, "disk must start sparse");
        assert_eq!(meta.mode() & 0o077, 0, "disk must be private");
        vm.disk_gb = 6;
        s.update(&vm).unwrap();
        assert_eq!(fs::metadata(s.disk(&vm.id).unwrap()).unwrap().len(), 6 * GB);
        vm.disk_gb = 5;
        assert!(s.update(&vm).is_err());
        s.delete(&vm.id).unwrap();
        assert!(s.list().unwrap().is_empty());
    }

    #[test]
    fn duplicate_is_independent_and_sparse() {
        let (_d, s) = store();
        let a = s.create(sample()).unwrap();
        let open = |id: &str| OpenOptions::new().read(true).write(true).open(s.disk(id).unwrap()).unwrap();
        open(&a.id).write_all_at(b"hello", 3 * GB).unwrap();
        let b = s.duplicate(&a.id, "Copy").unwrap();
        open(&a.id).write_all_at(b"XXXXX", 3 * GB).unwrap();
        let mut got = [0u8; 5];
        open(&b.id).read_exact_at(&mut got, 3 * GB).unwrap();
        assert_eq!(&got, b"hello");
        assert!(fs::metadata(s.disk(&b.id).unwrap()).unwrap().blocks() < 5000);
    }

    #[test]
    fn path_traversal_and_corrupt_configs_are_contained() {
        let (d, s) = store();
        fs::write(d.path().join("keep"), "x").unwrap();
        for bad in ["..", "../keep", "", "/"] {
            assert!(s.delete(bad).is_err() && s.get(bad).is_err());
        }
        assert!(d.path().join("keep").exists());
        let vm = s.create(sample()).unwrap();
        fs::write(s.dir(&vm.id).unwrap().join("config.json"), "{").unwrap();
        assert!(s.list().unwrap().is_empty());
    }

    #[test]
    fn sweep_removes_interrupted_copies() {
        let (d, s) = store();
        fs::create_dir(d.path().join("vms/.new-abc")).unwrap();
        s.sweep().unwrap();
        assert!(!d.path().join("vms/.new-abc").exists());
    }
}
