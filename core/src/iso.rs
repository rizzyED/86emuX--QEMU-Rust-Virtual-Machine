//! Checks that a picked file really is a bootable CD/DVD image before it reaches the engine.
use crate::error::{err, Result};
use serde::Serialize;
use std::fs::File;
use std::os::unix::fs::FileExt;

const SECTOR: u64 = 2048;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct IsoInfo {
    pub label: String,
    pub size: u64,
    pub bios: bool,
    pub uefi: bool,
}

pub fn inspect(file: &File) -> Result<IsoInfo> {
    let size = file.metadata()?.len();
    let mut sector = [0u8; SECTOR as usize];
    let mut label = None;
    let mut catalog = None;
    for lba in 16..32 {
        if file.read_exact_at(&mut sector, lba * SECTOR).is_err() || &sector[1..6] != b"CD001" {
            break;
        }
        match sector[0] {
            1 => label = Some(clean(&sector[40..72])),
            0 if sector[7..30] == *b"EL TORITO SPECIFICATION" => {
                catalog = Some(u32::from_le_bytes([sector[71], sector[72], sector[73], sector[74]]))
            }
            255 => break,
            _ => {}
        }
    }
    let Some(label) = label else {
        return err("This file isn't an ISO disc image.");
    };
    let Some(catalog) = catalog else {
        return err("This ISO isn't bootable.");
    };
    if file.read_exact_at(&mut sector, u64::from(catalog) * SECTOR).is_err()
        || sector[0] != 1
        || sector[30..32] != [0x55, 0xAA]
    {
        return err("This ISO's boot record is damaged. Try downloading it again.");
    }
    let (mut bios, mut uefi) = (false, false);
    let mut mark = |platform: u8| match platform {
        0 => bios = true,
        0xEF => uefi = true,
        _ => {}
    };
    if sector[32] == 0x88 {
        mark(sector[1]);
    }
    // Section headers: 0x90 = more follow, 0x91 = last.
    let mut at = 64;
    while at + 32 <= sector.len() && matches!(sector[at], 0x90 | 0x91) {
        mark(sector[at + 1]);
        let entries = usize::from(u16::from_le_bytes([sector[at + 2], sector[at + 3]]));
        if sector[at] == 0x91 {
            break;
        }
        at += 32 * (1 + entries);
    }
    if !bios && !uefi {
        return err("This ISO isn't made for PCs (x86), so it can't boot here.");
    }
    Ok(IsoInfo { label, size, bios, uefi })
}

fn clean(raw: &[u8]) -> String {
    let s: String = raw.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { ' ' }).collect();
    s.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn image(edit: impl Fn(&mut Vec<u8>)) -> File {
        let mut d = vec![0u8; 24 * 2048];
        let s = |n: usize| n * 2048;
        d[s(16)] = 1;
        d[s(16) + 1..s(16) + 6].copy_from_slice(b"CD001");
        d[s(16) + 40..s(16) + 44].copy_from_slice(b"TEST");
        d[s(17) + 1..s(17) + 6].copy_from_slice(b"CD001");
        d[s(17) + 7..s(17) + 30].copy_from_slice(b"EL TORITO SPECIFICATION");
        d[s(17) + 71] = 20;
        d[s(18)] = 255;
        d[s(18) + 1..s(18) + 6].copy_from_slice(b"CD001");
        d[s(20)] = 1;
        d[s(20) + 30] = 0x55;
        d[s(20) + 31] = 0xAA;
        d[s(20) + 32] = 0x88;
        d[s(20) + 64] = 0x91;
        d[s(20) + 65] = 0xEF;
        edit(&mut d);
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(&d).unwrap();
        f
    }

    #[test]
    fn reads_hybrid_iso() {
        let i = inspect(&image(|_| {})).unwrap();
        assert_eq!((i.label.as_str(), i.bios, i.uefi), ("TEST", true, true));
    }

    #[test]
    fn rejects_non_iso_unbootable_and_hostile_files() {
        let no = |f: File, want: &str| {
            let e = inspect(&f).unwrap_err().to_string();
            assert!(e.contains(want), "{e}");
        };
        no(image(|d| d.truncate(100)), "isn't an ISO");
        no(image(|d| d[17 * 2048 + 7] = b'X'), "isn't bootable");
        no(image(|d| d[17 * 2048 + 71..17 * 2048 + 75].fill(0xFF)), "damaged");
        no(
            image(|d| {
                d[20 * 2048 + 1] = 2;
                d[20 * 2048 + 65] = 2;
            }),
            "x86",
        );
        // Section header claiming a huge entry count must not read out of bounds.
        inspect(&image(|d| d[20 * 2048 + 64..20 * 2048 + 68].copy_from_slice(&[0x90, 0, 0xFF, 0xFF]))).unwrap();
    }
}
