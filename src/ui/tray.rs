//! A compact summary for the Windows notification area. No extra sampling.
use super::App;
use crate::model::activity::{Level, Levels};
use crate::model::format::size_text;
use crate::model::settings::TrayMode;

const GB: f64 = (1u64 << 30) as f64;
const TIP_LEN: usize = 127; // NOTIFYICONDATAW.szTip includes a final NUL.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Tray {
    pub number: Option<String>,
    pub tip: String,
}

impl Default for Tray {
    fn default() -> Self {
        Self {
            number: None,
            tip: "mem-manager".into(),
        }
    }
}

fn percent(level: Level) -> u64 {
    ((1.0 - level.free_share()) * 100.).round() as u64
}

fn usage(name: &str, level: Option<Level>) -> String {
    match level.filter(|l| l.total > 0) {
        Some(l) => format!("{name}  {:.1} / {:.1} GB", l.used as f64 / GB, l.total as f64 / GB),
        None => format!("{name}  unavailable"),
    }
}

impl Tray {
    pub fn from_app(app: &App) -> Self {
        if app.failure.is_some() {
            return Self {
                number: None,
                tip: "mem-manager\nReadings unavailable".into(),
            };
        }
        let Some(data) = app.data.as_ref() else {
            return Self::default();
        };
        let mut tray = Self::summary(app.settings.tray, app.levels_of(data));
        // Compare the same app across a full rolling window. Do not mistake a
        // missing reading, restart or resume after sleep for an increase.
        let change = data
            .apps
            .apps
            .iter()
            .filter_map(|a| {
                if a.ram.unknown != 0 || a.is_windows {
                    return None;
                }
                let points = app.history.of(&a.id);
                let first = points.first()?;
                let elapsed = data.at.checked_sub(first.at)?;
                let started = (a.started / 10_000_000).checked_sub(11_644_473_600)?;
                let gain = a.ram.bytes.checked_sub(first.ram)?;
                if gain < 64 << 20
                    || !(590..=605).contains(&elapsed)
                    || started > first.at
                    || points.iter().any(|p| !p.ram_complete)
                    || points.windows(2).any(|w| w[1].at - w[0].at > 20)
                    || data.at.checked_sub(points.last()?.at)? > 20
                {
                    return None;
                }
                Some((&a.name, gain))
            })
            .max_by_key(|(_, gain)| *gain);
        if let Some((name, gain)) = change {
            tray.add_change(name, gain);
        }
        tray
    }

    fn summary(mode: TrayMode, levels: Levels) -> Self {
        let ram = (levels.ram.total > 0).then_some(levels.ram);
        let gpu = levels.gpu.filter(|g| g.total > 0);
        let chosen = match mode {
            TrayMode::Higher if gpu.is_some_and(|g| ram.is_none_or(|r| g.free_share() < r.free_share())) => {
                TrayMode::Gpu
            }
            TrayMode::Higher => TrayMode::Ram,
            m => m,
        };
        let mut title = "mem-manager".to_owned();
        let number = match chosen {
            TrayMode::Ram | TrayMode::Gpu => {
                let (name, level) = if chosen == TrayMode::Gpu {
                    ("VRAM", gpu)
                } else {
                    ("RAM", ram)
                };
                level.map(|l| {
                    let n = percent(l);
                    title += &format!(" · {name} {n}%");
                    n.to_string()
                })
            }
            TrayMode::Free => ram.and_then(|r| {
                let gb = r.free() as f64 / GB;
                title += &format!(" · {} available", size_text(r.free()));
                let text = if gb < 9.95 {
                    format!("{gb:.1}")
                } else {
                    format!("{gb:.0}")
                };
                (text.len() <= 3).then_some(text)
            }),
            _ => None,
        };
        let tip = format!(
            "{title}\n{}\n{}\n{}",
            usage("RAM", ram),
            usage("VRAM", gpu),
            usage("Commit", Some(levels.commit))
        );
        Self { number, tip }
    }

    fn add_change(&mut self, name: &str, gain: u64) {
        let suffix = format!(" +{} in 10 min", size_text(gain));
        let room = TIP_LEN.saturating_sub(self.tip.encode_utf16().count() + suffix.len() + 1);
        if room < 4 {
            return;
        }
        let mut label = String::new();
        let mut remaining = room;
        for c in name.chars().filter(|c| !c.is_control()) {
            if c.len_utf16() > remaining {
                if remaining == 0 {
                    label.pop();
                }
                label.push('…');
                break;
            }
            label.push(c);
            remaining -= c.len_utf16();
        }
        if !label.is_empty() {
            self.tip += &format!("\n{label}{suffix}");
        }
    }
}

// Render once at high resolution, then sample the ink (not the font's line
// spacing) so the digits can use nearly the entire notification slot.
const WIDTH: usize = 192;
const HEIGHT: usize = 96;

fn render_mask(text: &str) -> Option<Vec<u32>> {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::*;
    use windows::core::w;

    let text: Vec<_> = text.encode_utf16().collect();
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: WIDTH as i32,
            biHeight: -(HEIGHT as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the DIB owns WIDTH * HEIGHT DWORDs. Flush GDI before
    // reading them, then restore both selected objects before deletion.
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let font = CreateFontW(
            -64,
            0,
            0,
            0,
            700,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            NONANTIALIASED_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let mut result = None;
        if !font.is_invalid() {
            let old_bitmap = SelectObject(dc, bitmap.into());
            let old_font = SelectObject(dc, font.into());
            bits.cast::<u32>().write_bytes(0, WIDTH * HEIGHT);
            // Keep adjacent digits separated after downsampling.
            SetTextCharacterExtra(dc, 3);
            SetBkColor(dc, COLORREF(0));
            SetTextColor(dc, COLORREF(0xffffff));
            if TextOutW(dc, 0, 0, &text).as_bool() && GdiFlush().as_bool() {
                result = Some(std::slice::from_raw_parts(bits.cast::<u32>(), WIDTH * HEIGHT).to_vec());
            }
            SelectObject(dc, old_font);
            SelectObject(dc, old_bitmap);
            let _ = DeleteObject(font.into());
        }
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        result
    }
}

pub(super) fn rgba(side: u32, number: &str) -> Option<Vec<u8>> {
    let mask = render_mask(number)?;
    let (mut left, mut right, mut top, mut bottom) = (WIDTH, 0, HEIGHT, 0);
    for (i, &ink) in mask.iter().enumerate() {
        if ink & 255 != 0 {
            left = left.min(i % WIDTH);
            right = right.max(i % WIDTH + 1);
            top = top.min(i / WIDTH);
            bottom = bottom.max(i / WIDTH + 1);
        }
    }
    if right <= left || bottom <= top {
        return None;
    }
    let n = side as usize;
    let mut pixels = vec![0; n * n * 4];
    let radius = (n as f32 * 0.2).round() as usize;
    // Two digits get 12 of the 16 rows at standard DPI. Leave extra
    // space above and below three-digit values to keep their proportions.
    let three = number.len() == 3 && !number.contains('.');
    let h = if three { n * 10 / 16 } else { (n * 23 + 16) / 32 };
    let w = ((right - left) * h / (bottom - top)).min(n - 2 * ((n + 7) / 16)).max(1);
    let x0 = (n - w) / 2;
    let y0 = (n - h) / 2;
    for y in 0..n {
        for x in 0..n {
            let dx = radius.saturating_sub(x.min(n - 1 - x));
            let dy = radius.saturating_sub(y.min(n - 1 - y));
            if dx * dx + dy * dy > radius * radius + radius {
                continue;
            }
            let mut coverage = 0u32;
            if (x0..x0 + w).contains(&x) && (y0..y0 + h).contains(&y) {
                let ax = left + (x - x0) * (right - left) / w;
                let bx = left + (x - x0 + 1) * (right - left) / w;
                let ay = top + (y - y0) * (bottom - top) / h;
                let by = top + (y - y0 + 1) * (bottom - top) / h;
                for row in ay..by.max(ay + 1) {
                    for col in ax..bx.max(ax + 1) {
                        coverage += mask[row * WIDTH + col] & 255;
                    }
                }
                coverage /= ((by - ay).max(1) * (bx - ax).max(1)) as u32;
            }
            let mix = |base: u32| (base + (255 - base) * coverage / 255) as u8;
            let at = (y * n + x) * 4;
            pixels[at..at + 4].copy_from_slice(&[mix(5), mix(78), mix(93), 255]);
        }
    }
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Levels {
        Levels {
            ram: Level {
                used: 24 << 30,
                total: 32 << 30,
            },
            gpu: Some(Level {
                used: 7 << 30,
                total: 8 << 30,
            }),
            commit: Level {
                used: 31 << 30,
                total: 48 << 30,
            },
        }
    }

    #[test]
    fn modes_use_the_same_readings_as_the_window() {
        let mut levels = sample();
        for (mode, value) in [
            (TrayMode::Ram, Some("75")),
            (TrayMode::Gpu, Some("88")),
            (TrayMode::Higher, Some("88")),
            (TrayMode::Free, Some("8.0")),
            (TrayMode::Icon, None),
        ] {
            let tray = Tray::summary(mode, levels);
            assert_eq!(tray.number.as_deref(), value);
            assert!(tray.tip.contains("RAM  24.0 / 32.0 GB"));
            assert!(tray.tip.contains("VRAM  7.0 / 8.0 GB"));
            assert!(tray.tip.contains("Commit  31.0 / 48.0 GB"));
        }
        levels.gpu = None;
        let gpu = Tray::summary(TrayMode::Gpu, levels);
        assert!(gpu.number.is_none());
        assert!(gpu.tip.contains("VRAM  unavailable"));
        assert_eq!(Tray::summary(TrayMode::Higher, levels).number.as_deref(), Some("75"));
        levels.ram.used = levels.ram.total;
        assert_eq!(Tray::summary(TrayMode::Ram, levels).number.as_deref(), Some("100"));
    }

    #[test]
    fn tip_preserves_values_and_leaves_room_for_the_terminator() {
        let mut tray = Tray::summary(TrayMode::Higher, sample());
        let before = tray.tip.clone();
        tray.add_change(&"a\n\u{1f600}".repeat(100), 512 << 20);
        assert!(tray.tip.starts_with(&before));
        assert_eq!(tray.tip.lines().count(), 5);
        assert!(tray.tip.ends_with("+512 MB in 10 min"));
        assert!(tray.tip.encode_utf16().count() <= TIP_LEN);
    }

    #[test]
    fn numbers_fit_small_and_scaled_icons() {
        for side in [16, 20, 24, 28, 32, 40, 48, 64] {
            for value in ["0", "9", "11", "75", "99", "100", "256", "0.3", "9.9"] {
                let image = rgba(side, value).unwrap();
                assert_eq!(image.len(), (side * side * 4) as usize);
                assert!(image.as_chunks::<4>().0.contains(&[255; 4]));
                assert!(image.as_chunks::<4>().0.iter().any(|p| p[3] == 0));
            }
        }
    }
}
