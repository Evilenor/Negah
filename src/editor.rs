//! Photo editing in pure Rust. Pixels are premultiplied BGRA; work is split across all cores.
//! The screen shows a small proxy so sliders react instantly; saving renders the full picture.
use crate::decode::{Frame, Image};
use std::sync::Arc;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;

pub const SLIDERS: [&str; 9] = ["Exposure", "Brightness", "Contrast", "Highlights", "Shadows", "Saturation", "Warmth", "Tint", "Vignette"];
pub const VIGNETTE: usize = 8;
/// Slider index used for the straighten control.
pub const STRAIGHTEN: usize = 9;
/// Slider indices of the filter strength and the brush size.
pub const INTENSITY: usize = 10;
pub const BRUSH: usize = 11;
/// Tabs that paint on the picture.
pub const ERASE: usize = 3;
pub const DRAW: usize = 4;
pub const INKS: [u32; 6] = [0x141414, 0xFFFFFF, 0xE81123, 0xFFD600, 0x10893E, 0x0078D7];
pub const FILTERS: [&str; 8] = ["Original", "Vivid", "Warm", "Cool", "Soft", "Mono", "Noir", "Sepia"];
/// Width / height. 0 = free, -1 = the picture's own shape.
pub const ASPECTS: [(&str, f32); 8] = [("Free", 0.0), ("Original", -1.0), ("1 : 1", 1.0), ("4 : 3", 4.0 / 3.0), ("3 : 2", 1.5), ("16 : 9", 16.0 / 9.0), ("9 : 16", 9.0 / 16.0), ("3 : 4", 0.75)];

const PROXY_SIDE: u32 = 2048;

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Look {
    /// How far the filter is turned down, 0..1.
    pub fade: f32,
    /// -1..1 (vignette 0..1), in the order of `SLIDERS`.
    pub v: [f32; 9],
    pub filter: usize,
    /// Degrees, -45..45.
    pub straighten: f32,
}

pub struct Editor {
    original: Arc<Image>,
    pub base: Arc<Image>,
    pub proxy: Arc<Image>,
    pub look: Look,
    pub tab: usize,
    pub aspect: usize,
    pub dirty: bool,
    pub previews: Vec<Image>,
    pub bitmaps: Vec<ID2D1Bitmap1>,
    /// Brush size, 0..1.
    pub brush: f32,
    /// Retouch mode: spot heal (click a blemish) or remove object (paint over it).
    pub spot: bool,
    history: Vec<(Arc<Image>, Look)>,
    at: usize,
}

fn still(w: u32, h: u32, px: Vec<u8>) -> Image {
    Image { w, h, frames: vec![Frame { px, delay: 0 }] }
}

/// Area-average downscale on all cores: clean, and fast enough for the UI thread.
fn shrink(img: &Arc<Image>, side: u32) -> Arc<Image> {
    let long = img.w.max(img.h);
    if long <= side {
        return img.clone();
    }
    let w = (img.w as u64 * side as u64 / long as u64).max(1) as u32;
    let h = (img.h as u64 * side as u64 / long as u64).max(1) as u32;
    let src = &img.frames[0].px;
    let (sw, sh, dw, dh) = (img.w as usize, img.h as usize, w as usize, h as usize);
    let mut out = vec![0u8; dw * dh * 4];
    rows(&mut out, w, h, |y, line| {
        let (y0, y1) = (y * sh / dh, (y + 1) * sh / dh);
        for (x, p) in line.chunks_exact_mut(4).enumerate() {
            let (x0, x1) = (x * sw / dw, (x + 1) * sw / dw);
            let mut sum = [0u32; 4];
            for row in y0..y1 {
                for s in src[(row * sw + x0) * 4..(row * sw + x1) * 4].chunks_exact(4) {
                    for c in 0..4 {
                        sum[c] += s[c] as u32;
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            for c in 0..4 {
                p[c] = ((sum[c] + n / 2) / n) as u8;
            }
        }
    });
    Arc::new(still(w, h, out))
}

/// Produces a finished picture on whatever thread calls it.
pub type Make = Box<dyn FnOnce() -> Image + Send>;

/// Mirror, then rotate by quarter turns, across all cores.
pub fn orient(img: &Image, frame: usize, turns: u8, flip: bool) -> Image {
    let src = &img.frames[frame % img.frames.len()].px;
    let (sw, sh) = (img.w as usize, img.h as usize);
    let (w, h) = if turns % 2 == 1 { (img.h, img.w) } else { (img.w, img.h) };
    if turns % 4 == 0 && !flip {
        return still(w, h, src.clone());
    }
    let mut out = vec![0u8; src.len()];
    rows(&mut out, w, h, |y, line| {
        for (x, p) in line.chunks_exact_mut(4).enumerate() {
            let (fx, fy) = match turns % 4 {
                1 => (y, sh - 1 - x),
                2 => (sw - 1 - x, sh - 1 - y),
                3 => (sw - 1 - y, x),
                _ => (x, y),
            };
            let sx = if flip { sw - 1 - fx } else { fx };
            let i = (fy * sw + sx) * 4;
            p.copy_from_slice(&src[i..i + 4]);
        }
    });
    still(w, h, out)
}

impl Editor {
    pub fn new(img: Arc<Image>, tab: usize) -> Editor {
        let proxy = shrink(&img, PROXY_SIDE);
        let mut e = Editor { original: img.clone(), base: img, proxy, look: Look::default(), tab, aspect: 0, dirty: true, previews: Vec::new(), bitmaps: Vec::new(), brush: 0.3, spot: true, history: Vec::new(), at: 0 };
        e.history.push((e.base.clone(), e.look));
        e.refresh_previews();
        e
    }

    fn refresh_previews(&mut self) {
        let small = shrink(&self.proxy, 160);
        self.previews = (0..FILTERS.len()).map(|filter| render(&small, &Look { filter, ..Look::default() })).collect();
        self.bitmaps.clear();
    }

    pub fn replace(&mut self, base: Image) {
        self.base = Arc::new(base);
        self.proxy = shrink(&self.base, PROXY_SIDE);
        self.dirty = true;
        self.refresh_previews();
    }

    /// Back to the file as opened. This is a step like any other, so Undo brings the edit back.
    pub fn reset(&mut self) {
        self.look = Look::default();
        self.restore(self.original.clone());
    }

    fn restore(&mut self, base: Arc<Image>) {
        if !Arc::ptr_eq(&self.base, &base) {
            self.proxy = shrink(&base, PROXY_SIDE);
            self.base = base;
            self.refresh_previews();
        }
        self.dirty = true;
    }

    /// Records the current state as an undo step, if anything changed.
    pub fn commit(&mut self) {
        let (base, look) = &self.history[self.at];
        if Arc::ptr_eq(base, &self.base) && *look == self.look {
            return;
        }
        self.history.truncate(self.at + 1);
        self.history.push((self.base.clone(), self.look));
        // Large photos: forget the oldest steps before memory grows without bound.
        while self.history.len() > 2 && (self.history.len() > 60 || self.history_bytes() > 600 << 20) {
            self.history.remove(1);
        }
        self.at = self.history.len() - 1;
    }

    fn history_bytes(&self) -> usize {
        let mut seen: Vec<*const Image> = Vec::new();
        let mut total = 0;
        for (base, _) in &self.history {
            if !seen.contains(&Arc::as_ptr(base)) {
                seen.push(Arc::as_ptr(base));
                total += base.frames[0].px.len();
            }
        }
        total
    }

    pub fn can_undo(&self) -> bool {
        self.at > 0
    }

    pub fn can_redo(&self) -> bool {
        self.at + 1 < self.history.len()
    }

    /// Undo (-1) or redo (+1).
    pub fn travel(&mut self, d: isize) {
        let to = self.at as isize + d;
        if to < 0 || to as usize >= self.history.len() {
            return;
        }
        self.at = to as usize;
        let (base, look) = self.history[self.at].clone();
        self.look = look;
        self.restore(base);
    }

    /// The untouched picture at screen size, for Compare.
    pub fn before(&self) -> Arc<Image> {
        shrink(&self.original, PROXY_SIDE)
    }

    /// Burns adjustments into the pixels before brush work: straighten always, colour with `all`.
    pub fn bake(&mut self, all: bool) {
        let look = if all { self.look } else { Look { straighten: self.look.straighten, ..Look::default() } };
        if look == Look::default() {
            return;
        }
        let out = render(&self.base, &look);
        if all {
            self.look = Look::default();
        } else {
            self.look.straighten = 0.0;
        }
        self.replace(out);
    }

    /// Brush radius in picture pixels for the current tab.
    pub fn radius(&self, marker: bool) -> f32 {
        let size = (3.0 + self.brush * 97.0) * self.base.w.max(self.base.h) as f32 / 2000.0;
        match self.tab {
            ERASE if self.spot => size * 0.35,
            ERASE => size,
            _ if marker => size * 0.7,
            _ => size * 0.22,
        }
    }

    /// Stroke outline in picture pixels from points given as fractions.
    pub fn mask(&self, points: &[(f32, f32)], marker: bool) -> Option<crate::paint::Mask> {
        let (w, h) = (self.base.w, self.base.h);
        let px: Vec<(f32, f32)> = points.iter().map(|p| (p.0 * w as f32, p.1 * h as f32)).collect();
        // Removal swallows a little more than painted, so no outline of the object survives.
        let grow = if self.tab == ERASE && !self.spot { 1.12 } else { 1.0 };
        crate::paint::stroke(w, h, &px, self.radius(marker) * grow)
    }

    pub fn rotate(&mut self) {
        let r = orient(&self.base, 0, 1, false);
        self.replace(r);
    }

    pub fn flip(&mut self) {
        let r = orient(&self.base, 0, 0, true);
        self.replace(r);
    }

    /// Crop by fractions of the picture as shown (straighten is applied first).
    pub fn crop(&mut self, fx: f32, fy: f32, fw: f32, fh: f32) {
        let src = if self.look.straighten != 0.0 { straighten(&self.base, self.look.straighten) } else { self.base.frames[0].px.clone() };
        self.look.straighten = 0.0;
        let (bw, bh) = (self.base.w, self.base.h);
        let x = ((fx * bw as f32).round().max(0.0) as u32).min(bw - 1);
        let y = ((fy * bh as f32).round().max(0.0) as u32).min(bh - 1);
        let w = ((fw * bw as f32).round() as u32).clamp(1, bw - x);
        let h = ((fh * bh as f32).round() as u32).clamp(1, bh - y);
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for row in y..y + h {
            let a = ((row * bw + x) * 4) as usize;
            px.extend_from_slice(&src[a..a + (w * 4) as usize]);
        }
        self.replace(still(w, h, px));
    }
}

/// Runs `f(row_index, row)` for every row, using all cores.
fn rows(px: &mut [u8], w: u32, h: u32, f: impl Fn(usize, &mut [u8]) + Sync) {
    let stride = w as usize * 4;
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let band = (h as usize).div_ceil(cores).max(1);
    std::thread::scope(|s| {
        for (i, chunk) in px.chunks_mut(stride * band).enumerate() {
            let f = &f;
            s.spawn(move || {
                for (j, line) in chunk.chunks_exact_mut(stride).enumerate() {
                    f(i * band + j, line);
                }
            });
        }
    });
}

/// Rotates by a small angle and scales up just enough that no empty corner shows.
fn straighten(img: &Image, degrees: f32) -> Vec<u8> {
    let src = &img.frames[0].px;
    let (w, h) = (img.w as usize, img.h as usize);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let fill = cos + sin.abs() * (w as f32 / h as f32).max(h as f32 / w as f32);
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let mut out = vec![0u8; src.len()];
    rows(&mut out, img.w, img.h, |y, line| {
        let dy = (y as f32 + 0.5 - cy) / fill;
        for (x, p) in line.chunks_exact_mut(4).enumerate() {
            let dx = (x as f32 + 0.5 - cx) / fill;
            let sx = (cos * dx + sin * dy + cx - 0.5).clamp(0.0, (w - 1) as f32);
            let sy = (cos * dy - sin * dx + cy - 0.5).clamp(0.0, (h - 1) as f32);
            let (x0, y0) = (sx as usize, sy as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (tx, ty) = (sx - x0 as f32, sy - y0 as f32);
            for c in 0..4 {
                let at = |x: usize, y: usize| src[(y * w + x) * 4 + c] as f32;
                let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
                let bottom = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
                p[c] = (top * (1.0 - ty) + bottom * ty + 0.5) as u8;
            }
        }
    });
    out
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub fn render(img: &Image, look: &Look) -> Image {
    let mut px = if look.straighten != 0.0 { straighten(img, look.straighten) } else { img.frames[0].px.clone() };
    if look.filter == 0 && look.v.iter().all(|v| *v == 0.0) {
        return still(img.w, img.h, px);
    }
    let [exposure, brightness, contrast, highlights, shadows, saturation, warmth, tint, vignette] = look.v;
    // Filters are presets on top of the sliders: (saturation, contrast, warmth, brightness, vignette).
    let (fs, fc, fw, fb, fv) = match look.filter {
        1 => (1.3, 1.1, 0.0, 0.0, 0.0),
        2 => (1.05, 1.0, 0.06, 0.0, 0.0),
        3 => (1.0, 1.0, -0.06, 0.0, 0.0),
        4 => (0.95, 0.85, 0.0, 0.04, 0.0),
        5 => (0.0, 1.05, 0.0, 0.0, 0.0),
        6 => (0.0, 1.35, 0.0, 0.0, 0.35),
        7 => (0.0, 1.0, 0.0, 0.0, 0.0),
        _ => (1.0, 1.0, 0.0, 0.0, 0.0),
    };
    let s = 1.0 - look.fade;
    let (fs, fc, fw, fb, fv) = (1.0 + (fs - 1.0) * s, 1.0 + (fc - 1.0) * s, fw * s, fb * s, fv * s);
    let gain = 2.0f32.powf(exposure);
    let con = (1.0 + contrast * if contrast > 0.0 { 1.0 } else { 0.6 }) * fc;
    let bright = brightness * 0.25 + fb;
    let sat = (1.0 + saturation) * fs;
    let warm = warmth * 0.12 + fw;
    let tint = tint * 0.10;
    let vig = (vignette + fv).min(1.0);
    let sepia = look.filter == 7;
    let (w, h) = (img.w, img.h);
    rows(&mut px, w, h, |y, line| {
        let ny = (y as f32 + 0.5) / h as f32 * 2.0 - 1.0;
        for (x, p) in line.chunks_exact_mut(4).enumerate() {
            let alpha = p[3] as f32;
            if alpha == 0.0 {
                continue;
            }
            let inv = 1.0 / alpha;
            let (mut r, mut g, mut b) = (p[2] as f32 * inv, p[1] as f32 * inv, p[0] as f32 * inv);
            let tone = |c: f32| (c * gain - 0.5) * con + 0.5 + bright;
            (r, g, b) = (tone(r), tone(g), tone(b));
            let l = luma(r, g, b).clamp(0.0, 1.0);
            let lift = smooth(0.4, 1.0, l) * highlights * 0.3 + (1.0 - smooth(0.0, 0.6, l)) * shadows * 0.3;
            r += lift + warm + tint * 0.5;
            g += lift - tint;
            b += lift - warm + tint * 0.5;
            let l = luma(r, g, b);
            r = l + (r - l) * sat;
            g = l + (g - l) * sat;
            b = l + (b - l) * sat;
            if sepia {
                (r, g, b) = (r + (l * 1.10 - r) * s, g + (l * 0.95 - g) * s, b + (l * 0.76 - b) * s);
            }
            if vig > 0.0 {
                let nx = (x as f32 + 0.5) / w as f32 * 2.0 - 1.0;
                let fall = 1.0 - vig * smooth(0.35, 1.0, ((nx * nx + ny * ny) * 0.5).sqrt());
                (r, g, b) = (r * fall, g * fall, b * fall);
            }
            p[2] = (r.clamp(0.0, 1.0) * alpha + 0.5) as u8;
            p[1] = (g.clamp(0.0, 1.0) * alpha + 0.5) as u8;
            p[0] = (b.clamp(0.0, 1.0) * alpha + 0.5) as u8;
        }
    });
    still(w, h, px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orient_matches_the_image_crate() {
        let px: Vec<u8> = (0..24).collect();
        let img = still(3, 2, px.clone());
        let b = image::RgbaImage::from_raw(3, 2, px).unwrap();
        assert_eq!(orient(&img, 0, 1, false).frames[0].px, image::imageops::rotate90(&b).into_raw());
        let both = image::imageops::rotate270(&image::imageops::flip_horizontal(&b)).into_raw();
        assert_eq!(orient(&img, 0, 3, true).frames[0].px, both);
    }

    #[test]
    fn undo_and_redo_walk_the_history() {
        let mut e = Editor::new(Arc::new(still(4, 2, [10u8, 120, 240, 255].repeat(8))), 1);
        e.rotate();
        e.commit();
        e.look.v[0] = 0.5;
        e.commit();
        e.travel(-1);
        assert_eq!((e.base.w, e.look.v[0]), (2, 0.0));
        e.travel(-1);
        assert!(e.base.w == 4 && !e.can_undo() && e.can_redo());
        e.travel(1);
        e.travel(1);
        assert_eq!(e.look.v[0], 0.5);
    }

    #[test]
    fn neutral_look_keeps_pixels() {
        let img = still(2, 1, vec![10, 20, 30, 255, 200, 100, 50, 255]);
        assert_eq!(render(&img, &Look::default()).frames[0].px, img.frames[0].px);
    }

    #[test]
    fn mono_is_grey_and_crop_and_rotate_keep_size() {
        let img = Arc::new(still(4, 2, [10u8, 120, 240, 255].repeat(8)));
        let grey = render(&img, &Look { filter: 5, ..Look::default() });
        assert_eq!(grey.frames[0].px[0], grey.frames[0].px[2]);
        let mut e = Editor::new(img, 0);
        e.crop(0.0, 0.0, 0.5, 1.0);
        e.rotate();
        assert_eq!((e.base.w, e.base.h, e.base.frames[0].px.len()), (2, 2, 16));
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    #[test]
    #[ignore]
    fn bench_24mp() {
        let (w, h) = (6000u32, 4000u32);
        let px = (0..w * h).flat_map(|i| [(i % 251) as u8, (i / w % 256) as u8, 128, 255]).collect();
        let img = Arc::new(still(w, h, px));
        macro_rules! t {
            ($n:expr, $e:expr) => {{
                let s = std::time::Instant::now();
                let r = $e;
                println!("BENCH {:<16}{:>6} ms", $n, s.elapsed().as_millis());
                r
            }};
        }
        let mut e = t!("open editor", Editor::new(img.clone(), ERASE));
        e.look.v.iter_mut().for_each(|v| *v = 0.2);
        t!("slider preview", render(&e.proxy, &e.look));
        t!("full render", render(&img, &e.look));
        let mask = e.mask(&[(0.4, 0.4), (0.6, 0.5)], false).unwrap();
        t!("erase", crate::paint::erase(&img, &mask));
        t!("draw", crate::paint::ink(&img, &mask, [255, 0, 0], false));
        // Worst case: the widest brush scribbled across the whole photo.
        e.brush = 1.0;
        let zigzag = [(0.1, 0.1), (0.9, 0.3), (0.1, 0.6), (0.9, 0.9)];
        let big = t!("mask worst", e.mask(&zigzag, false)).unwrap();
        t!("erase worst", crate::paint::erase(&img, &big));
        t!("rotate", e.rotate());
        t!("crop", e.crop(0.1, 0.1, 0.8, 0.8));
        e.look.straighten = 3.0;
        t!("straighten", e.bake(false));
    }
}
