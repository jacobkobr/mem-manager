//! Small Windows calls that belong to the window itself.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{BOOL, w};

use super::theme::Palette;

/// Keeps the real Windows title bar, with its snapping and accessibility, and
/// gives it the colour of the window so the two read as one surface.
pub fn blend_title_bar(window: isize, p: &Palette) {
    let window = HWND(window as *mut _);
    let colour = |c: egui::Color32| u32::from(c.r()) | u32::from(c.g()) << 8 | u32::from(c.b()) << 16;
    let set = |what: DWMWINDOWATTRIBUTE, value: u32| {
        // SAFETY: each of these attributes is a 32-bit value. Older versions of
        // Windows refuse them, and then the title bar just looks standard.
        let _ = unsafe { DwmSetWindowAttribute(window, what, (&raw const value).cast(), 4) };
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(p.dark));
    set(DWMWA_CAPTION_COLOR, colour(p.background));
    set(DWMWA_TEXT_COLOR, colour(p.secondary));
}

/// Whether the user has left animations on in Windows.
pub fn motion() -> bool {
    let mut on = BOOL(1);
    // SAFETY: this query fills in one BOOL.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    on.as_bool()
}

pub fn dark() -> bool {
    let mut light = 1u32;
    let mut bytes = 4u32;
    // SAFETY: `bytes` is the size of `light`. If the value is missing, the default stays.
    let _ = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut bytes),
        )
    };
    light == 0
}
