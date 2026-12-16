//! Automatic memory management.
use serde::Serialize;

pub const FLOOR_MB: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MemoryPlan {
    /// What an automatic VM gets right now.
    pub recommended_mb: u32,
    /// The most any VM may be given on this phone.
    pub max_mb: u32,
    /// Cache for translated code. Bigger means less re-translation.
    pub code_cache_mb: u32,
}

/// Sizes a VM from the phone's total and currently free memory.
pub fn plan(total_mb: u32, avail_mb: u32) -> MemoryPlan {
    let code_cache_mb = match total_mb {
        0..=4095 => 128,
        4096..=8191 => 256,
        _ => 512,
    };
    let round = |mb: u32| mb / 128 * 128;
    let max_mb = round((u64::from(total_mb) * 45 / 100) as u32).max(FLOOR_MB);
    // Leave Android at least half of what is free, after our own code cache.
    let usable = avail_mb.saturating_sub(code_cache_mb) / 2;
    let recommended_mb = round(usable.min(total_mb / 3).min(4096)).clamp(FLOOR_MB, max_mb);
    MemoryPlan { recommended_mb, max_mb, code_cache_mb }
}

/// Next balloon target for a running VM. Takes memory back when Android runs
/// low and returns it once there is plenty; the gap between stops it flapping.
pub fn balloon_target(ram_mb: u32, current_mb: u32, avail_mb: u32, threshold_mb: u32) -> u32 {
    let floor = (ram_mb / 2).max(FLOOR_MB).min(ram_mb);
    let step = (ram_mb / 8).max(32);
    if avail_mb < threshold_mb.saturating_mul(3) / 2 {
        current_mb.saturating_sub(step).max(floor)
    } else if avail_mb > threshold_mb.saturating_mul(3) {
        current_mb.saturating_add(step).min(ram_mb)
    } else {
        current_mb
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_for_small_and_large_phones() {
        let small = plan(2800, 1100);
        assert!((256..=640).contains(&small.recommended_mb), "{small:?}");
        assert!(small.max_mb < 1400);
        let big = plan(11500, 6500);
        assert!((2048..=4096).contains(&big.recommended_mb), "{big:?}");
    }

    #[test]
    fn never_exceeds_max_or_drops_below_floor() {
        for total in (0..20000).step_by(333) {
            for avail in (0..=total).step_by(500) {
                let p = plan(total, avail);
                assert!(p.recommended_mb >= FLOOR_MB && p.recommended_mb <= p.max_mb);
            }
        }
    }

    #[test]
    fn balloon_shrinks_grows_and_holds() {
        assert_eq!(balloon_target(2048, 2048, 200, 200), 1792);
        assert_eq!(balloon_target(2048, 1024, 200, 200), 1024);
        assert_eq!(balloon_target(2048, 1792, 400, 200), 1792);
        assert_eq!(balloon_target(2048, 1792, 900, 200), 2048);
        assert_eq!(balloon_target(128, 128, 0, 200), 128);
    }
}
