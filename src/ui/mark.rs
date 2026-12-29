//! mem-manager's own icon: a frame that is partly full, with the room left on top.

/// Rows from the top, as red, green, blue and alpha bytes.
pub fn rgba(side: u32) -> Vec<u8> {
    let unit = side as f32 / 16.0;
    let inside = |x: f32, y: f32, left: f32, top: f32, right: f32, bottom: f32, r: f32| {
        let dx = (left + r - x).max(x - (right - r)).max(0.0);
        let dy = (top + r - y).max(y - (bottom - r)).max(0.0);
        (r - (dx * dx + dy * dy).sqrt() + 0.5 / unit).clamp(0.0, 1.0 / unit) * unit
    };
    let mut rgba = Vec::with_capacity((side * side * 4) as usize);
    for i in 0..side * side {
        let (x, y) = (((i % side) as f32 + 0.5) / unit, ((i / side) as f32 + 0.5) / unit);
        let frame = inside(x, y, 1.5, 1.0, 14.5, 15.0, 3.0) - inside(x, y, 3.0, 2.5, 13.0, 13.5, 1.7);
        let level = inside(x, y, 4.2, 7.6, 11.8, 12.3, 0.8);
        let alpha = frame.max(level).clamp(0.0, 1.0);
        rgba.extend([0x2C, 0x98, 0xAA, (alpha * 255.0) as u8]);
    }
    rgba
}
