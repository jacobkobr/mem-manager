//! Small Windows calls that belong to the window itself.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow,
    SystemParametersInfoW,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};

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

pub fn is_in_front(window: isize) -> bool {
    // SAFETY: only compares numbers.
    unsafe { GetForegroundWindow().0 as isize == window }
}

/// Works only right after the user did something with mem-manager, such as pressing
/// its shortcut. Windows keeps programs from taking the focus otherwise.
pub fn bring_to_front(window: isize) {
    // SAFETY: a window that is gone only makes this fail.
    let _ = unsafe { SetForegroundWindow(HWND(window as *mut _)) };
}

/// Programs that Windows starts for this user.
const START: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

fn start_command() -> Option<String> {
    Some(format!("\"{}\" --background", std::env::current_exe().ok()?.to_str()?))
}

/// Whether Windows starts this copy of mem-manager.
pub fn starts_with_windows() -> bool {
    is_listed(START) && super::startup::own_enabled()
}

pub fn start_with_windows(on: bool) {
    list(START, on);
    if on && is_listed(START) {
        super::startup::enable_own();
    }
}

fn is_listed(key: PCWSTR) -> bool {
    let mut text = [0u16; 1024];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: `bytes` is the size of the buffer.
    let found = unsafe {
        let to = Some(text.as_mut_ptr().cast());
        RegGetValueW(HKEY_CURRENT_USER, key, w!("mem-manager"), RRF_RT_REG_SZ, None, to, Some(&mut bytes))
    };
    let len = text.iter().position(|c| *c == 0).unwrap_or(0);
    found.is_ok() && start_command().is_some_and(|c| c.encode_utf16().eq(text[..len].iter().copied()))
}

fn list(key: PCWSTR, on: bool) {
    let Some(command) = start_command().map(HSTRING::from) else { return };
    // SAFETY: the size includes the final zero that `HSTRING` keeps after the text.
    unsafe {
        if on {
            let bytes = (command.len() as u32 + 1) * 2;
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, key, w!("mem-manager"), REG_SZ.0, Some(command.as_ptr().cast()), bytes);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, key, w!("mem-manager"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::RegDeleteKeyW;

    /// In a key of its own, so that the real list is never touched.
    #[test]
    fn start_entry_is_added_and_removed() {
        let key = w!("Software\\mem-managerTest");
        assert!(!is_listed(key));
        list(key, true);
        assert!(is_listed(key));
        list(key, false);
        assert!(!is_listed(key));
        // SAFETY: a plain call with constant names.
        assert!(unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, key) }.is_ok());
    }
}
