//! Brush work on full-resolution pixels: markup strokes and object removal.
use crate::decode::{Frame, Image};

/// Coverage (0..1) of a round brush stroke, over the box that contains it.
pub struct Mask {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub a: Vec<f32>,
}

/// `points` and `radius` are in picture pixels.
pub fn stroke(iw: u32, ih: u32, points: &[(f32, f32)], radius: f32) -> Option<Mask> {
    let first = *points.first()?;
    let span = |lo: f32, hi: f32, max: u32| {
        let a = (lo - radius - 1.0).floor().max(0.0) as usize;
        let b = (hi + radius + 2.0).ceil().clamp(0.0, max as f32) as usize;
        (a.min(b), b)
    };
    let fold = |f: fn(f32, f32) -> f32, pick: fn(&(f32, f32)) -> f32| points.iter().map(pick).fold(pick(&first), f);
    let (x0, x1) = span(fold(f32::min, |p| p.0), fold(f32::max, |p| p.0), iw);
    let (y0, y1) = span(fold(f32::min, |p| p.1), fold(f32::max, |p| p.1), ih);
    let (w, h) = (x1 - x0, y1 - y0);
    if w == 0 || h == 0 {
        return None;
    }
    let mut a = vec![0.0f32; w * h];
    for i in 0..points.len().max(2) - 1 {
        let (p, q) = (points[i], points[(i + 1).min(points.len() - 1)]);
        let (sx0, sx1) = span(p.0.min(q.0), p.0.max(q.0), iw);
        let (sy0, sy1) = span(p.1.min(q.1), p.1.max(q.1), ih);
        let (vx, vy) = (q.0 - p.0, q.1 - p.1);
        let len = vx * vx + vy * vy;
        for y in sy0.max(y0)..sy1.min(y1) {
            for x in sx0.max(x0)..sx1.min(x1) {
                let (dx, dy) = (x as f32 + 0.5 - p.0, y as f32 + 0.5 - p.1);
                let t = if len > 0.0 { ((dx * vx + dy * vy) / len).clamp(0.0, 1.0) } else { 0.0 };
                let d = ((dx - vx * t).powi(2) + (dy - vy * t).powi(2)).sqrt();
                let slot = &mut a[(y - y0) * w + x - x0];
                *slot = slot.max((radius + 0.5 - d).clamp(0.0, 1.0));
            }
        }
    }
    Some(Mask { x: x0, y: y0, w, h, a })
}

/// Lays ink over the picture. A highlighter multiplies, so what is under it stays readable.
pub fn ink(img: &Image, mask: &Mask, rgb: [u8; 3], highlighter: bool) -> Image {
    let mut px = img.frames[0].px.clone();
    for y in 0..mask.h {
        for x in 0..mask.w {
            let cover = mask.a[y * mask.w + x];
            if cover <= 0.0 {
                continue;
            }
            let i = ((mask.y + y) * img.w as usize + mask.x + x) * 4;
            let alpha = px[i + 3] as f32;
            let new_alpha = alpha + (255.0 - alpha) * cover;
            for c in 0..3 {
                let under = px[i + c] as f32;
                let colour = rgb[2 - c] as f32; // pixels are BGRA
                let over = if highlighter { under * colour / 255.0 } else { colour };
                let k = if highlighter { cover * 0.85 } else { cover };
                px[i + c] = (under * (1.0 - k) + over * k + 0.5) as u8;
            }
            px[i + 3] = (new_alpha + 0.5) as u8;
        }
    }
    Image { w: img.w, h: img.h, frames: vec![Frame { px, delay: 0 }] }
}

/// Object removal lives in `fill`.
pub use crate::fill::erase;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn erase_removes_a_blot_from_a_striped_picture() {
        // Vertical stripes with a black square in the middle.
        let stripe = |x: usize| if x / 8 % 2 == 0 { 60u8 } else { 190 };
        let mut px = Vec::new();
        for y in 0..160 {
            for x in 0..160usize {
                let blot = (70..90).contains(&x) && (70..90).contains(&y);
                let v = if blot { 0 } else { stripe(x) };
                px.extend([v, v, v, 255]);
            }
        }
        let img = Image { w: 160, h: 160, frames: vec![Frame { px, delay: 0 }] };
        let mask = stroke(160, 160, &[(74.0, 80.0), (86.0, 80.0)], 16.0).unwrap();
        let out = erase(&img, &mask);
        let mut error = 0u32;
        for y in 70..90 {
            for x in 70..90 {
                error += out.frames[0].px[(y * 160 + x) * 4].abs_diff(stripe(x)) as u32;
            }
        }
        assert!(error / 400 < 30, "average error {}", error / 400);
    }

    #[test]
    fn ink_colours_only_the_stroke() {
        let img = Image { w: 20, h: 10, frames: vec![Frame { px: [255u8; 4].repeat(200), delay: 0 }] };
        let out = ink(&img, &stroke(20, 10, &[(5.0, 5.0)], 2.0).unwrap(), [255, 0, 0], false);
        assert_eq!(&out.frames[0].px[(5 * 20 + 5) * 4..][..4], &[0, 0, 255, 255]);
        assert_eq!(&out.frames[0].px[..4], &[255; 4]);
    }
}
