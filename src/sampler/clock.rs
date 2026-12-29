//! How this PC writes times.

use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows::core::w;

use crate::model::format::Clock;

pub fn read() -> Clock {
    let mut zone = TIME_ZONE_INFORMATION::default();
    // SAFETY: fills a structure we own.
    let kind = unsafe { GetTimeZoneInformation(&mut zone) };
    // 1 is standard time and 2 is daylight time.
    let extra = match kind {
        1 => zone.StandardBias,
        2 => zone.DaylightBias,
        _ => 0,
    };
    Clock { offset: -60 * i64::from(zone.Bias + extra), hour24: hour24() }
}

fn hour24() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let mut buf = [0u16; 8];
    let mut bytes = size_of_val(&buf) as u32;
    // SAFETY: `bytes` is the real size of the buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\International"),
            w!("iTime"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    status.is_ok() && buf[0] == u16::from(b'1')
}
