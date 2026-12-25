//! Spot healing and one-click enhance on full-resolution pixels.
use crate::{decode::{Frame, Image}, paint::Mask};

/// Spreads the fixed cells (1) smoothly into the free ones (2), coarse to fine.
pub(crate) fn membrane(v: &mut [[f32; 3]], kind: &[u8], w: usize, h: usize) {
    let near = |i: usize| [(i % w > 0).then(|| i - 1), (i % w + 1 < w).then(|| i + 1), (i >= w).then(|| i - w), (i + w < w * h).then(|| i + w)];
    if w > 8 && h > 8 {
        let (sw, sh) = (w.div_ceil(2), h.div_ceil(2));
        let (mut sv, mut sk, mut n) = (vec![[0.0; 3]; sw * sh], vec![0u8; sw * sh], vec![0.0f32; sw * sh]);
        for i in 0..w * h {
            let j = i / w / 2 * sw + i % w / 2;
            if kind[i] == 1 {
                sk[j] = 1;
                n[j] += 1.0;
                for c in 0..3 { sv[j][c] += v[i][c]; }
            } else if kind[i] == 2 && sk[j] == 0 {
                sk[j] = 2;
            }
        }
        for j in 0..sw * sh {
            if sk[j] == 1 { for c in 0..3 { sv[j][c] /= n[j]; } }
        }
        membrane(&mut sv, &sk, sw, sh);
        for i in (0..w * h).filter(|&i| kind[i] == 2) { v[i] = sv[i / w / 2 * sw + i % w / 2]; }
    }
    for _ in 0..30 {
        for i in (0..w * h).filter(|&i| kind[i] == 2) {
            let (mut sum, mut n) = ([0.0f32; 3], 0.0);
            for j in near(i).into_iter().flatten().filter(|&j| kind[j] != 0) {
                for c in 0..3 { sum[c] += v[j][c]; }
                n += 1.0;
            }
            if n > 0.0 { for c in 0..3 { v[i][c] += 1.6 * (sum[c] / n - v[i][c]); } }
        }
    }
}

/// Borrows the nearby area whose rim matches best and bends its colour so no seam shows.
pub fn spot(img: &Image, m: &Mask) -> Option<Image> {
    let (iw, ih) = (img.w as isize, img.h as isize);
    let src = &img.frames[0].px;
    let cover = |x: isize, y: isize| {
        let (a, b) = (x - m.x as isize, y - m.y as isize);
        if a < 0 || b < 0 || a >= m.w as isize || b >= m.h as isize { 0.0 } else { m.a[b as usize * m.w + a as usize] }
    };
    let inside_img = |x: isize, y: isize| x >= 0 && y >= 0 && x < iw && y < ih;
    let px = |x: isize, y: isize, c: usize| src[(y * iw + x) as usize * 4 + c] as f32;
    let (x0, y0, w, h) = (m.x as isize - 2, m.y as isize - 2, m.w + 4, m.h + 4);
    let at = |i: usize| (x0 + (i % w) as isize, y0 + (i / w) as isize);
    let mut kind = vec![0u8; w * h];
    for i in 0..w * h {
        let (x, y) = at(i);
        if !inside_img(x, y) { continue; }
        if cover(x, y) > 0.02 { kind[i] = 2; }
        else if [(2, 0), (-2, 0), (0, 2), (0, -2)].iter().any(|d| cover(x + d.0, y + d.1) > 0.02) { kind[i] = 1; }
    }
    let used: Vec<usize> = (0..w * h).filter(|&i| kind[i] != 0).collect();
    let size = m.w.max(m.h) as f32;
    let mut best: Option<(f32, isize, isize)> = None;
    for d in [1.15, 1.6, 2.2, 3.0] {
        for a in 0..24 {
            let t = a as f32 / 24.0 * std::f32::consts::TAU;
            let (ox, oy) = ((t.cos() * d * size) as isize, (t.sin() * d * size) as isize);
            if used.iter().any(|&i| { let (x, y) = at(i); !inside_img(x + ox, y + oy) || cover(x + ox, y + oy) > 0.02 }) { continue; }
            // Rim difference and texture: [sum, sum of squares, count] each.
            let (mut rim, mut a_in, mut a_rim) = ([0.0f32; 3], [0.0f32; 3], [0.0f32; 3]);
            let add = |s: &mut [f32; 3], v: f32| { s[0] += v; s[1] += v * v; s[2] += 1.0; };
            for &i in used.iter().step_by(used.len() / 1500 + 1) {
                let (x, y) = at(i);
                if kind[i] == 1 {
                    add(&mut rim, px(x, y, 1) - px(x + ox, y + oy, 1));
                    add(&mut a_rim, px(x, y, 1));
                } else {
                    add(&mut a_in, px(x + ox, y + oy, 1));
                }
            }
            let var = |s: [f32; 3]| (s[1] / s[2].max(1.0) - (s[0] / s[2].max(1.0)).powi(2)).max(0.0);
            let score = var(rim) + 0.1 * (rim[0] / rim[2].max(1.0)).powi(2) + (var(a_in).sqrt() - var(a_rim).sqrt()).powi(2);
            if best.is_none_or(|b| score < b.0) { best = Some((score, ox, oy)); }
        }
    }
    let (_, ox, oy) = best?;
    let mut v = vec![[0.0f32; 3]; w * h];
    for &i in used.iter().filter(|&&i| kind[i] == 1) {
        let (x, y) = at(i);
        for c in 0..3 { v[i][c] = px(x, y, c) - px(x + ox, y + oy, c); }
    }
    membrane(&mut v, &kind, w, h);
    let mut out = src.clone();
    for &i in used.iter().filter(|&&i| kind[i] == 2) {
        let (x, y) = at(i);
        let a = cover(x, y);
        for c in 0..3 {
            let new = px(x + ox, y + oy, c) + v[i][c];
            out[(y * iw + x) as usize * 4 + c] = (px(x, y, c) * (1.0 - a) + new * a).round().clamp(0.0, 255.0) as u8;
        }
    }
    Some(Image { w: img.w, h: img.h, frames: vec![Frame { px: out, delay: 0 }] })
}

/// Levels, a gentle colour-cast fix, shadow lift, local contrast, sharpening and vibrance.
pub fn enhance(img: &Image) -> Image {
    let (w, h) = (img.w as usize, img.h as usize);
    let src = &img.frames[0].px;
    let luma = |i: usize| 0.114 * src[i * 4] as f32 + 0.587 * src[i * 4 + 1] as f32 + 0.299 * src[i * 4 + 2] as f32;
    let f = (w.max(h) / 96).max(1);
    let (gw, gh) = (w.div_ceil(f), h.div_ceil(f));
    let (mut grid, mut count, mut hist, mut mean) = (vec![0.0f32; gw * gh], vec![0.0f32; gw * gh], [0u32; 256], [0.0f32; 3]);
    let s = (f / 12).max(1);
    for y in (0..h).step_by(s) {
        for x in (0..w).step_by(s) {
            let (i, g) = (y * w + x, y / f * gw + x / f);
            let l = luma(i);
            grid[g] += l;
            count[g] += 1.0;
            hist[l as usize] += 1;
            for c in 0..3 { mean[c] += src[i * 4 + c] as f32; }
        }
    }
    for (g, n) in grid.iter_mut().zip(&count) { *g /= n.max(1.0); }
    let total: u32 = hist.iter().sum();
    let level = |q: f32| {
        let mut seen = 0;
        hist.iter().position(|&n| { seen += n; seen as f32 > total as f32 * q }).unwrap_or(255) as f32
    };
    // A large black area is a choice, not underexposure: stretching it would turn
    // the soft glow around the subject into a grey disc.
    let low_key = hist[..16].iter().sum::<u32>() as f32 > total as f32 * 0.25;
    let (lo, hi) = if low_key {
        (level(0.004).min(6.0), level(0.996).max(232.0))
    } else {
        (level(0.004).min(40.0), level(0.996).max(170.0))
    };
    let mid = ((level(0.5) - lo) / (hi - lo)).clamp(0.05, 0.95);
    let gamma = if low_key { 1.0 } else { (0.4f32.ln() / mid.ln()).clamp(0.88, 1.0) };
    let curve = |l: f32| 255.0 * ((l - lo) / (hi - lo)).clamp(0.0, 1.0).powf(gamma);
    let grey = (mean[0] + mean[1] + mean[2]) / 3.0;
    let gain: [f32; 3] = std::array::from_fn(|c| (grey / mean[c].max(1.0)).clamp(0.985, 1.015));
    let mut out = src.clone();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let rows = h.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (n, chunk) in out.chunks_mut(rows * w * 4).enumerate() {
            let (grid, luma, curve) = (&grid, &luma, &curve);
            scope.spawn(move || {
                for (k, p) in chunk.chunks_exact_mut(4).enumerate() {
                    let i = n * rows * w + k;
                    let (x, y) = (i % w, i / w);
                    let l = luma(i);
                    let gx = (x as f32 / f as f32 - 0.5).clamp(0.0, (gw - 1) as f32);
                    let gy = (y as f32 / f as f32 - 0.5).clamp(0.0, (gh - 1) as f32);
                    let (ax, ay, tx, ty) = (gx as usize, gy as usize, gx.fract(), gy.fract());
                    let (bx, by) = ((ax + 1).min(gw - 1), (ay + 1).min(gh - 1));
                    let local = (grid[ay * gw + ax] * (1.0 - tx) + grid[ay * gw + bx] * tx) * (1.0 - ty)
                        + (grid[by * gw + ax] * (1.0 - tx) + grid[by * gw + bx] * tx) * ty;
                    let around = (luma(if x > 0 { i - 1 } else { i }) + luma(if x + 1 < w { i + 1 } else { i })
                        + luma(if y > 0 { i - w } else { i }) + luma(if y + 1 < h { i + w } else { i })) / 4.0;
                    let new = curve(l) + 0.1 * (curve(l) - curve(local)) + 0.6 * (l - around).clamp(-16.0, 16.0);
                    let c: [f32; 3] = std::array::from_fn(|c| p[c] as f32 * gain[c]);
                    let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
                    let boost = 1.0 + 0.22 * (1.0 - (max - min) / max.max(1.0));
                    let base = 0.114 * c[0] + 0.587 * c[1] + 0.299 * c[2];
                    for j in 0..3 { p[j] = (new + (c[j] - base) * boost).round().clamp(0.0, 255.0) as u8; }
                }
            });
        }
    });
    Image { w: img.w, h: img.h, frames: vec![Frame { px: out, delay: 0 }] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enhance_leaves_a_black_backdrop_black() {
        let px: Vec<u8> = (0..100 * 100).flat_map(|i| {
            let v = if i % 100 < 60 { 4 } else { 20 + (i % 100) as u8 };
            [v, v, v, 255]
        }).collect();
        let out = enhance(&Image { w: 100, h: 100, frames: vec![Frame { px, delay: 0 }] });
        assert!(out.frames[0].px[(50 * 100 + 20) * 4] <= 6);
        assert!(out.frames[0].px[(50 * 100 + 80) * 4] < 125);
    }

    #[test]
    fn spot_heals_a_dot_on_a_gradient() {
        let mut px = Vec::new();
        for y in 0..120i32 {
            for x in 0..120i32 {
                let dot = (x - 60).pow(2) + (y - 60).pow(2) < 25;
                let v = if dot { 0 } else { 50 + x as u8 };
                px.extend([v, v, v, 255]);
            }
        }
        let img = Image { w: 120, h: 120, frames: vec![Frame { px, delay: 0 }] };
        let out = spot(&img, &crate::paint::stroke(120, 120, &[(60.0, 60.0)], 8.0).unwrap()).unwrap();
        for x in 55..66 {
            assert!(out.frames[0].px[(60 * 120 + x) * 4].abs_diff(50 + x as u8) < 8);
        }
    }
}
