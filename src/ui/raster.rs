//! Draws egui's output on the CPU.
//!
//! A graphics API costs 75 to 170 MB before the first pixel, plus some of the GPU
//! memory mem-manager is there to protect. This window is small and mostly still, so
//! plain code is cheap enough, and it draws the same pixels on every PC.

use std::collections::HashMap;

use egui::epaint::{ImageData, ImageDelta, Primitive, Vertex};
use egui::{ClippedPrimitive, Color32, Pos2, TextureId, TexturesDelta};

struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
}

#[derive(Default)]
pub struct Raster {
    textures: HashMap<TextureId, Texture>,
}

/// Pixels as `0x00RRGGBB`, rows from the top.
pub struct Canvas<'a> {
    pub width: usize,
    pub height: usize,
    pub pixels: &'a mut [u32],
}

#[derive(Clone, Copy)]
struct Clip {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Raster {
    /// Takes the new textures. Call before drawing.
    pub fn update(&mut self, delta: &mut TexturesDelta) {
        for (id, changes) in std::mem::take(&mut delta.set) {
            changes.iter().for_each(|change| self.set(id, change));
        }
    }

    /// Drops textures that are no longer used. Call after drawing.
    pub fn free(&mut self, delta: &mut TexturesDelta) {
        for id in std::mem::take(&mut delta.free) {
            self.textures.remove(&id);
        }
    }

    fn set(&mut self, id: TextureId, change: &ImageDelta) {
        let ImageData::Color(image) = &change.image;
        let [width, height] = image.resolution();
        match change.pos {
            None => {
                self.textures.insert(id, Texture { width, height, pixels: image.pixels().to_vec() });
            }
            Some([x, y]) => {
                let Some(t) = self.textures.get_mut(&id) else { return };
                if x + width > t.width || y + height > t.height {
                    return;
                }
                for (row, from) in image.pixels().chunks_exact(width).enumerate() {
                    let at = (y + row) * t.width + x;
                    t.pixels[at..at + width].copy_from_slice(from);
                }
            }
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, background: Color32, scale: f32, primitives: &[ClippedPrimitive]) {
        canvas.pixels.fill(pack(background));
        for p in primitives {
            let Primitive::Mesh(mesh) = &p.primitive else { continue };
            let Some(texture) = self.textures.get(&mesh.texture_id) else { continue };
            let edge = |v: f32, max: usize| ((v * scale).round() as i32).clamp(0, max as i32);
            let clip = Clip {
                left: edge(p.clip_rect.min.x, canvas.width),
                top: edge(p.clip_rect.min.y, canvas.height),
                right: edge(p.clip_rect.max.x, canvas.width),
                bottom: edge(p.clip_rect.max.y, canvas.height),
            };
            // Text is laid out on whole pixels. Icons may slide between them.
            let smooth = mesh.texture_id != TextureId::default();
            for t in mesh.indices.as_chunks::<3>().0 {
                let corner = |i: usize| {
                    let v = mesh.vertices[t[i] as usize];
                    Vertex { pos: (v.pos.to_vec2() * scale).to_pos2(), ..v }
                };
                triangle(canvas, clip, texture, smooth, [corner(0), corner(1), corner(2)]);
            }
        }
    }
}

fn pack(c: Color32) -> u32 {
    u32::from(c.r()) << 16 | u32::from(c.g()) << 8 | u32::from(c.b())
}

/// Where an edge crosses the middle of a pixel row. The ends are put in a fixed
/// order first, so two triangles that share an edge get exactly the same answer
/// and leave neither a gap nor an overlap.
fn crossing(a: Pos2, b: Pos2, y: f32) -> f32 {
    let (a, b) = if (a.y, a.x) <= (b.y, b.x) { (a, b) } else { (b, a) };
    a.x + (y - a.y) * ((b.x - a.x) / (b.y - a.y))
}

fn triangle(canvas: &mut Canvas, clip: Clip, texture: &Texture, smooth: bool, v: [Vertex; 3]) {
    let [a, b, c] = v;
    let area = (b.pos.x - a.pos.x) * (c.pos.y - a.pos.y) - (c.pos.x - a.pos.x) * (b.pos.y - a.pos.y);
    if area == 0.0 || !area.is_finite() {
        return;
    }
    let low = a.pos.y.min(b.pos.y).min(c.pos.y);
    let high = a.pos.y.max(b.pos.y).max(c.pos.y);
    let first = ((low - 0.5).ceil() as i32).max(clip.top);
    let last = ((high - 0.5).ceil() as i32).min(clip.bottom);

    let flat_uv = a.uv == b.uv && b.uv == c.uv;
    let flat_colour = a.color == b.color && b.color == c.color;
    let one = flat_uv.then(|| sample(texture, a.uv, false));
    if flat_colour && (a.color == Color32::TRANSPARENT || one == Some(Color32::TRANSPARENT)) {
        return;
    }

    for row in first..last {
        let y = row as f32 + 0.5;
        let (mut left, mut right) = (f32::MAX, f32::MIN);
        for (p, q) in [(a.pos, b.pos), (b.pos, c.pos), (c.pos, a.pos)] {
            // Half open, so that a corner is counted once.
            if (p.y <= y) != (q.y <= y) {
                let x = crossing(p, q, y);
                left = left.min(x);
                right = right.max(x);
            }
        }
        if left >= right {
            continue;
        }
        let from = ((left - 0.5).ceil() as i32).max(clip.left);
        let to = ((right - 0.5).ceil() as i32).min(clip.right);
        if from >= to {
            continue;
        }
        let start = row as usize * canvas.width;
        let line = &mut canvas.pixels[start + from as usize..start + to as usize];

        if let (Some(texel), true) = (one, flat_colour) {
            let colour = tint(texel, a.color);
            match colour.a() {
                255 => line.fill(pack(colour)),
                _ => line.iter_mut().for_each(|p| *p = blend(colour, *p)),
            }
            continue;
        }
        // How much of each corner is in this pixel. Changes evenly along the row.
        let weight = |x: f32, p: Pos2, q: Pos2| ((q.x - p.x) * (y - p.y) - (x - p.x) * (q.y - p.y)) / area;
        let x0 = from as f32 + 0.5;
        let (mut wb, mut wc) = (weight(x0, c.pos, a.pos), weight(x0, a.pos, b.pos));
        let (step_b, step_c) = (-(a.pos.y - c.pos.y) / area, -(b.pos.y - a.pos.y) / area);
        for p in line {
            let wa = 1.0 - wb - wc;
            let texel = one.unwrap_or_else(|| {
                let uv = Pos2::new(
                    a.uv.x * wa + b.uv.x * wb + c.uv.x * wc,
                    a.uv.y * wa + b.uv.y * wb + c.uv.y * wc,
                );
                sample(texture, uv, smooth)
            });
            let colour = if flat_colour { a.color } else { mix([a.color, b.color, c.color], [wa, wb, wc]) };
            *p = blend(tint(texel, colour), *p);
            wb += step_b;
            wc += step_c;
        }
    }
}

fn mix(c: [Color32; 3], w: [f32; 3]) -> Color32 {
    let [p, q, r] = c.map(|c| c.to_array().map(f32::from));
    let at = |i: usize| (p[i] * w[0] + q[i] * w[1] + r[i] * w[2] + 0.5) as u8;
    Color32::from_rgba_premultiplied(at(0), at(1), at(2), at(3))
}

fn sample(t: &Texture, uv: Pos2, smooth: bool) -> Color32 {
    let (x, y) = (uv.x * t.width as f32, uv.y * t.height as f32);
    let get = |x: i32, y: i32| {
        let x = x.clamp(0, t.width as i32 - 1) as usize;
        let y = y.clamp(0, t.height as i32 - 1) as usize;
        t.pixels[y * t.width + x]
    };
    if !smooth {
        return get(x as i32, y as i32);
    }
    let (x, y) = (x - 0.5, y - 0.5);
    let (left, top) = (x.floor(), y.floor());
    let (fx, fy) = (x - left, y - top);
    let (left, top) = (left as i32, top as i32);
    let [a, b, c, d] = [get(left, top), get(left + 1, top), get(left, top + 1), get(left + 1, top + 1)]
        .map(|c| c.to_array().map(f32::from));
    let at = |i: usize| {
        let (upper, lower) = (a[i] + (b[i] - a[i]) * fx, c[i] + (d[i] - c[i]) * fx);
        (upper + (lower - upper) * fy + 0.5) as u8
    };
    Color32::from_rgba_premultiplied(at(0), at(1), at(2), at(3))
}

fn times(a: u8, b: u8) -> u8 {
    let n = u32::from(a) * u32::from(b) + 128;
    ((n + (n >> 8)) >> 8) as u8
}

fn tint(a: Color32, b: Color32) -> Color32 {
    if a == Color32::WHITE {
        return b;
    }
    Color32::from_rgba_premultiplied(times(a.r(), b.r()), times(a.g(), b.g()), times(a.b(), b.b()), times(a.a(), b.a()))
}

/// Puts a colour, already multiplied by its alpha, over an opaque pixel.
fn blend(over: Color32, under: u32) -> u32 {
    let keep = 255 - over.a();
    if keep == 255 && over == Color32::TRANSPARENT {
        return under;
    }
    let part = |shift: u32, c: u8| {
        u32::from(c.saturating_add(times((under >> shift) as u8, keep))) << shift
    };
    part(16, over.r()) | part(8, over.g()) | part(0, over.b())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white() -> Texture {
        Texture { width: 1, height: 1, pixels: vec![Color32::WHITE] }
    }

    #[test]
    fn triangles_that_share_edges_cover_each_pixel_once() {
        // Half-transparent white over black: a pixel drawn twice would be brighter.
        let half = Color32::from_rgba_premultiplied(128, 128, 128, 128);
        let v = |x: f32, y: f32| Vertex { pos: Pos2::new(x, y), uv: Pos2::ZERO, color: half };
        let corners = [v(2.3, 1.7), v(29.6, 4.2), v(27.1, 30.4), v(3.9, 26.8)];
        let middle = v(14.2, 17.9);
        let mut pixels = vec![0u32; 32 * 32];
        let mut canvas = Canvas { width: 32, height: 32, pixels: &mut pixels };
        let clip = Clip { left: 0, top: 0, right: 32, bottom: 32 };
        for i in 0..4 {
            triangle(&mut canvas, clip, &white(), false, [corners[i], corners[(i + 1) % 4], middle]);
        }
        for y in 6..26 {
            for x in 5..27 {
                assert_eq!(pixels[y * 32 + x], 0x0080_8080, "pixel {x},{y}");
            }
        }
    }

    #[test]
    fn stays_inside_the_clip_area() {
        let v = |x: f32, y: f32| Vertex { pos: Pos2::new(x, y), uv: Pos2::ZERO, color: Color32::WHITE };
        let mut pixels = vec![0u32; 100];
        let mut canvas = Canvas { width: 10, height: 10, pixels: &mut pixels };
        let clip = Clip { left: 2, top: 3, right: 5, bottom: 6 };
        triangle(&mut canvas, clip, &white(), false, [v(-50., -50.), v(90., -50.), v(0., 90.)]);
        assert_eq!(pixels.iter().filter(|p| **p != 0).count(), 9);
        assert_eq!(pixels[3 * 10 + 2], 0x00FF_FFFF);
    }
}
