//! App icons, read straight from the program file. This avoids the Windows shell,
//! which would load other programs' add-ons into mem-manager.

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW,
    HBITMAP, ReleaseDC,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, HICON, ICONINFO, PrivateExtractIconsW,
};

/// Square image, rows from the top, as red, green, blue and alpha bytes. Colours
/// are not multiplied by alpha.
#[derive(Clone)]
pub struct Icon {
    pub side: usize,
    pub rgba: Vec<u8>,
}

/// `None` if the file has no icon or cannot be read.
pub fn load(path: &str, side: usize) -> Option<Icon> {
    // The call takes a fixed buffer, so longer paths are not supported.
    let mut name = [0u16; 260];
    let mut used = 0;
    for unit in path.encode_utf16() {
        *name.get_mut(used)? = unit;
        used += 1;
    }
    if used == name.len() {
        return None;
    }
    let mut icons = [HICON::default()];
    // SAFETY: the path ends with a zero, and there is room for one icon.
    let found = unsafe { PrivateExtractIconsW(&name, 0, side as i32, side as i32, Some(&mut icons), None, 0) };
    if found == 0 || found == u32::MAX || icons[0].is_invalid() {
        return None;
    }
    let icon = pixels(icons[0]);
    // SAFETY: the icon was created for us above.
    let _ = unsafe { DestroyIcon(icons[0]) };
    icon
}

fn pixels(icon: HICON) -> Option<Icon> {
    let mut info = ICONINFO::default();
    // SAFETY: gives us two bitmaps, both deleted below.
    unsafe { GetIconInfo(icon, &mut info).ok()? };
    let colour = read(info.hbmColor);
    let mask = read(info.hbmMask);
    // SAFETY: as above.
    unsafe {
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
    }
    let (side, mut rgba) = colour?;
    // Old icons have no alpha. For those the mask says what is see-through.
    if rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        let mask = mask.filter(|(s, _)| *s == side);
        for (i, p) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let hidden = mask.as_ref().is_some_and(|(_, m)| m[i * 4] != 0);
            p[3] = if hidden { 0 } else { 255 };
        }
    }
    Some(Icon { side, rgba })
}

fn read(bitmap: HBITMAP) -> Option<(usize, Vec<u8>)> {
    let mut size = BITMAP::default();
    // SAFETY: the size given is that of the structure.
    let got = unsafe { GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut size).cast())) };
    let side = usize::try_from(size.bmWidth).ok()?;
    if got == 0 || side == 0 || side > 256 || size.bmHeight != size.bmWidth {
        return None;
    }
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side as i32,
            // Negative means the first row is the top one.
            biHeight: -(side as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut out = vec![0u8; side * side * 4];
    // SAFETY: the buffer holds `side` rows of `side` pixels of 4 bytes.
    let rows = unsafe {
        let screen = GetDC(None);
        let rows = GetDIBits(
            screen,
            bitmap,
            0,
            side as u32,
            Some(out.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        rows
    };
    // Windows stores blue first.
    out.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
    (rows as usize == side).then_some((side, out))
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_a_windows_icon() {
        let icon = super::load(r"C:\Windows\explorer.exe", 40).expect("Explorer has an icon");
        assert_eq!((icon.side, icon.rgba.len()), (40, 40 * 40 * 4));
        assert!(icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 255) && icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 0));
        assert!(super::load(r"C:\nothing here.exe", 40).is_none());
    }
}
