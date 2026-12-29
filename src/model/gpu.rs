//! Rules for GPU counter values and names.

use super::snapshot::{AdapterId, Reading};

/// Windows sometimes reports impossible values and still marks them valid: more
/// than 1 TB for one process on an 8 GB card, for example. Those are unknown.
pub fn plausible(raw: Option<i64>, capacity: u64) -> Reading {
    match raw.map(u64::try_from) {
        Some(Ok(v)) if v <= capacity => Reading::Bytes(v),
        _ => Reading::Unknown,
    }
}

/// Reads `pid_1234_luid_0x00000000_0x000117bc_phys_0`. Adapter totals use the
/// same form without the PID.
pub fn parse_instance(name: &str) -> Option<(Option<u32>, AdapterId)> {
    let mut parts = name.split('_');
    let mut pid = None;
    let mut next = parts.next()?;
    if next.eq_ignore_ascii_case("pid") {
        pid = Some(parts.next()?.parse().ok()?);
        next = parts.next()?;
    }
    if !next.eq_ignore_ascii_case("luid") {
        return None;
    }
    let high = hex(parts.next()?)?;
    let low = hex(parts.next()?)?;
    Some((pid, AdapterId((u64::from(high) << 32) | u64::from(low))))
}

fn hex(s: &str) -> Option<u32> {
    let digits = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    u32::from_str_radix(digits, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    #[test]
    fn impossible_values_are_unknown() {
        // Both were seen on a real 8 GB card.
        assert_eq!(plausible(Some(487 * GB as i64), 8 * GB), Reading::Unknown);
        assert_eq!(plausible(Some(1_800_992_000_000), 8 * GB), Reading::Unknown);
        assert_eq!(plausible(Some(-1), 8 * GB), Reading::Unknown);
        assert_eq!(plausible(None, 8 * GB), Reading::Unknown);
    }

    #[test]
    fn possible_values_are_kept() {
        assert_eq!(plausible(Some(0), 8 * GB), Reading::Bytes(0));
        assert_eq!(plausible(Some(8 * GB as i64), 8 * GB), Reading::Bytes(8 * GB));
    }

    #[test]
    fn instance_names() {
        assert_eq!(
            parse_instance("pid_43076_luid_0x00000001_0x000117BC_phys_0"),
            Some((Some(43076), AdapterId(0x1_0001_17bc)))
        );
        assert_eq!(
            parse_instance("luid_0x00000000_0x000117bc_phys_0"),
            Some((None, AdapterId(0x117bc)))
        );
        assert_eq!(parse_instance("_Total"), None);
        assert_eq!(parse_instance("pid_x_luid_0x0_0x1_phys_0"), None);
        assert_eq!(parse_instance(""), None);
    }
}
