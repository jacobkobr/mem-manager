//! The visual system. Every colour, size and duration used by the interface is
//! defined here.
//!
//! Greys do the work. The accent marks what the user is looking at, and amber
//! means a resource is running low or an app keeps growing. Neither is ever the
//! only sign: there is always a word or an icon as well.

use std::sync::Arc;

use egui::epaint::text::VariationCoords;
use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Stroke, Vec2};

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub background: Color32,
    /// Menus and tooltips.
    pub raised: Color32,
    pub text: Color32,
    pub secondary: Color32,
    /// Captions and units. Still readable: at least 4.5 to 1 on the background.
    pub tertiary: Color32,
    pub line: Color32,
    pub hover: Color32,
    pub open: Color32,
    /// Bar segments: apps, then Windows and shared memory.
    pub segment: Color32,
    pub segment_system: Color32,
    pub accent: Color32,
    /// Behind an icon in the segment being pointed at.
    pub accent_fill: Color32,
    pub low: Color32,
    pub low_fill: Color32,
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const LIGHT: Palette = Palette {
    dark: false,
    background: hex(0xFAFAFB),
    raised: hex(0xFFFFFF),
    text: hex(0x1A1C1F),
    secondary: hex(0x565A61),
    tertiary: hex(0x646870),
    line: hex(0xE2E3E6),
    hover: hex(0xF0F1F3),
    open: hex(0xF4F5F6),
    segment: hex(0xD3D6DB),
    segment_system: hex(0xE9EAED),
    accent: hex(0x0B7285),
    accent_fill: hex(0x7CC4D0),
    low: hex(0x9A5B00),
    low_fill: hex(0xFBEFD9),
};

pub const DARK: Palette = Palette {
    dark: true,
    background: hex(0x1E1F22),
    raised: hex(0x2A2C30),
    text: hex(0xEBECEE),
    secondary: hex(0xA9ACB3),
    tertiary: hex(0x8D9199),
    line: hex(0x34363B),
    hover: hex(0x282A2E),
    open: hex(0x242629),
    segment: hex(0x4A4E55),
    segment_system: hex(0x303338),
    accent: hex(0x63BDCD),
    accent_fill: hex(0x2C7F8E),
    low: hex(0xE8AE5C),
    low_fill: hex(0x3A2F1D),
};

// Spacing.
pub const EDGE: f32 = 20.0;
pub const ROW: f32 = 38.0;
pub const SUB_ROW: f32 = 28.0;
pub const ICON: f32 = 20.0;
/// Width of a number column and of the unit inside it.
pub const COLUMN: f32 = 88.0;
pub const UNIT: f32 = 24.0;

pub const RADIUS: u8 = 6;
/// Seconds.
pub const FAST: f32 = 0.12;
pub const SLOW: f32 = 0.18;

const STRONG: &str = "strong";
const FIGURES: &str = "figures";
const SYMBOLS: &str = "symbols";

pub fn body() -> FontId {
    FontId::proportional(13.5)
}
pub fn small() -> FontId {
    FontId::proportional(12.0)
}
pub fn strong() -> FontId {
    FontId::new(13.5, FontFamily::Name(STRONG.into()))
}
/// The two numbers at the top.
pub fn figures() -> FontId {
    FontId::new(22.0, FontFamily::Name(FIGURES.into()))
}
pub fn symbol(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SYMBOLS.into()))
}

/// Characters in Segoe Fluent Icons, the icon font that ships with Windows.
pub mod glyph {
    pub const CHEVRON_RIGHT: &str = "\u{E76C}";
    pub const CHEVRON_DOWN: &str = "\u{E70D}";
    pub const SEARCH: &str = "\u{E721}";
    pub const CLEAR: &str = "\u{E711}";
    pub const STARTUP: &str = "\u{E7E8}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const BACK: &str = "\u{E72B}";
    pub const SORTED: &str = "\u{E74B}";
    pub const GROWING: &str = "\u{E74A}";
    pub const WARNING: &str = "\u{E7BA}";
    pub const APP: &str = "\u{E737}";
    pub const SHARED: &str = "\u{E950}";
    pub const COMPRESSED: &str = "\u{E73F}";
    pub const MORE_APPS: &str = "\u{E712}";
}

/// Loads the fonts that ship with Windows. They may not be copied into the
/// program, so they are read from the Windows folder.
pub fn fonts() -> std::io::Result<FontDefinitions> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let folder = std::path::Path::new(&root).join("Fonts");
    let read = |name: &str| std::fs::read(folder.join(name));

    let mut out = FontDefinitions::empty();
    let mut add = |family: FontFamily, name: &str, data: FontData| {
        out.font_data.insert(name.into(), Arc::new(data));
        out.families.entry(family).or_default().push(name.into());
    };
    let weights = [
        (FontFamily::Proportional, "text", 400.0, 10.5),
        (FontFamily::Name(STRONG.into()), "text-strong", 600.0, 10.5),
        (FontFamily::Name(FIGURES.into()), "text-figures", 600.0, 22.0),
    ];
    match read("SegUIVar.ttf") {
        Ok(bytes) => {
            // One copy in memory serves all three weights.
            let all = FontData::from_owned(bytes);
            for (family, name, weight, optical) in weights {
                let tweak =
                    FontTweak { coords: VariationCoords::new([(b"wght", weight), (b"opsz", optical)]), ..Default::default() };
                add(family, name, all.clone().tweak(tweak));
            }
        }
        // Windows 10 does not have the variable font.
        Err(_) => {
            let regular = FontData::from_owned(read("segoeui.ttf")?);
            let strong = FontData::from_owned(read("seguisb.ttf")?);
            for (family, name, weight, _) in weights {
                add(family, name, if weight > 500.0 { strong.clone() } else { regular.clone() });
            }
        }
    }
    let symbols = read("SegoeIcons.ttf").or_else(|_| read("segmdl2.ttf"))?;
    add(FontFamily::Name(SYMBOLS.into()), "symbols", FontData::from_owned(symbols));
    let text = out.families[&FontFamily::Proportional].clone();
    out.families.insert(FontFamily::Monospace, text);
    Ok(out)
}


/// Applies the palette to the few standard egui parts in use: menus, tooltips,
/// scroll bars and the search field.
pub fn apply(ctx: &egui::Context, p: &Palette, motion: bool) {
    ctx.global_style_mut(|s| {
        s.animation_time = if motion { FAST } else { 0.0 };
        for (style, font) in &mut s.text_styles {
            *font = if *style == egui::TextStyle::Small { small() } else { body() };
        }
        s.spacing.item_spacing = Vec2::new(8.0, 2.0);
        s.spacing.button_padding = Vec2::new(10.0, 5.0);
        s.spacing.menu_margin = egui::Margin::same(4);
        s.interaction.tooltip_delay = 0.4;
        s.interaction.selectable_labels = false;

        let v = &mut s.visuals;
        *v = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.panel_fill = p.background;
        v.window_fill = p.raised;
        v.extreme_bg_color = p.background;
        v.window_stroke = Stroke::new(1.0, p.line);
        v.menu_corner_radius = CornerRadius::same(8);
        v.window_corner_radius = CornerRadius::same(8);
        v.popup_shadow = egui::Shadow {
            offset: [0, 4],
            blur: 14,
            spread: 0,
            color: Color32::from_black_alpha(if p.dark { 90 } else { 34 }),
        };
        v.selection.bg_fill = p.accent.gamma_multiply(0.3);
        v.selection.stroke = Stroke::new(1.0, p.text);
        v.text_cursor.stroke = Stroke::new(1.5, p.accent);
        v.weak_text_color = Some(p.tertiary);
        let w = &mut v.widgets;
        for (state, fill) in [
            (&mut w.noninteractive, Color32::TRANSPARENT),
            (&mut w.inactive, Color32::TRANSPARENT),
            (&mut w.hovered, p.hover),
            (&mut w.active, p.line),
            (&mut w.open, p.hover),
        ] {
            state.weak_bg_fill = fill;
            state.bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, p.text);
            state.corner_radius = CornerRadius::same(5);
            state.expansion = 0.0;
        }
        w.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |c: Color32| {
            let part = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b())
        };
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_is_readable_everywhere_it_is_used() {
        for p in [LIGHT, DARK] {
            for behind in [p.background, p.hover, p.open] {
                for text in [p.text, p.secondary, p.tertiary, p.accent, p.low] {
                    let c = contrast(text, behind);
                    assert!(c >= 4.5, "{text:?} on {behind:?}: {c:.2}");
                }
            }
        }
    }
}
