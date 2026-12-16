use crate::error::{err, Result};
use serde::{Deserialize, Serialize};

pub const MIN_RAM_MB: u32 = 128;
pub const MAX_RAM_MB: u32 = 32 * 1024;
pub const MAX_DISK_GB: u32 = 512;
pub const MAX_CPUS: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Guest {
    Linux,
    Windows,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Firmware {
    Bios,
    Uefi,
}

/// One virtual machine. Stored as `config.json` in the VM's own folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmConfig {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub guest: Guest,
    pub firmware: Firmware,
    /// Size memory from what the phone has free at launch; `ram_mb` is then ignored.
    pub auto_ram: bool,
    pub ram_mb: u32,
    pub cpus: u32,
    pub disk_gb: u32,
    /// Off by default: a guest with network access can reach the phone's network too.
    #[serde(default)]
    pub network: bool,
    /// Boot the ISO even when the disk is bootable.
    #[serde(default)]
    pub iso_first: bool,
    #[serde(default)]
    pub iso_uri: Option<String>,
    #[serde(default)]
    pub iso_name: Option<String>,
}

impl VmConfig {
    pub fn validate(&self) -> Result<()> {
        let name = self.name.trim();
        if name.is_empty() {
            return err("Give the VM a name.");
        }
        if name.chars().count() > 60 || name.chars().any(char::is_control) {
            return err("Use a name of up to 60 ordinary characters.");
        }
        if !self.auto_ram && !(MIN_RAM_MB..=MAX_RAM_MB).contains(&self.ram_mb) {
            return err(format!("Memory must be at least {MIN_RAM_MB} MB."));
        }
        if !(1..=MAX_CPUS).contains(&self.cpus) {
            return err(format!("Use 1 to {MAX_CPUS} CPU cores."));
        }
        if !(1..=MAX_DISK_GB).contains(&self.disk_gb) {
            return err(format!("Disk size must be 1 to {MAX_DISK_GB} GB."));
        }
        Ok(())
    }
}

/// IDs become folder names, so only the exact form we generate is accepted.
pub fn valid_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
pub(crate) fn sample() -> VmConfig {
    VmConfig {
        id: String::new(),
        name: "Alpine".into(),
        guest: Guest::Linux,
        firmware: Firmware::Bios,
        auto_ram: false,
        ram_mb: 512,
        cpus: 2,
        disk_gb: 4,
        network: false,
        iso_first: false,
        iso_uri: None,
        iso_name: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_values() {
        assert!(sample().validate().is_ok());
        for f in [
            |c: &mut VmConfig| c.name = "  ".into(),
            |c: &mut VmConfig| c.name = "a\nb".into(),
            |c: &mut VmConfig| c.ram_mb = 1,
            |c: &mut VmConfig| c.cpus = 0,
            |c: &mut VmConfig| c.disk_gb = 100_000,
        ] {
            let mut c = sample();
            f(&mut c);
            assert!(c.validate().is_err(), "{c:?}");
        }
    }

    #[test]
    fn ids_cannot_be_paths() {
        assert!(valid_id("0123456789abcdef"));
        for bad in ["", "..", "../../etc/passwd", "0123456789abcde/", "0123456789ABCDEF"] {
            assert!(!valid_id(bad));
        }
    }
}
