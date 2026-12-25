//! Object removal by multi-scale PatchMatch (Barnes et al.) with coherent voting
//! (Wexler et al.): the hole is rebuilt from whole patches of its surroundings,
//! coarse to fine, so structure carries on and texture stays crisp.
use crate::{decode::{Frame, Image}, paint::Mask};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Patch half size: patches are 7x7.
const P: usize = 3;
const N: usize = 2 * P + 1;
/// Matching runs on this many pixels at most; larger areas are copied up at full resolution.
const WORK: usize = 700_000;
const NONE: u64 = u64::MAX;

type Px = [u8; 4];

struct Level {
    w: usize,
    h: usize,
    px: Vec<Px>,
    hole: Vec<bool>,
}

/// How many set cells each window of a grid holds.
struct Count {
    w: usize,
    h: usize,
    s: Vec<u32>,
}

impl Count {
    fn new(cells: &[bool], w: usize, h: usize) -> Count {
        let mut s = vec![0u32; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut row = 0;
            for x in 0..w {
                row += cells[y * w + x] as u32;
                s[(y + 1) * (w + 1) + x + 1] = s[y * (w + 1) + x + 1] + row;
            }
        }
        Count { w, h, s }
    }
    fn around(&self, x: usize, y: usize, r: usize) -> u32 {
        let (x0, y0) = (x.saturating_sub(r), y.saturating_sub(r));
        let (x1, y1) = ((x + r + 1).min(self.w), (y + r + 1).min(self.h));
        let at = |x: usize, y: usize| self.s[y * (self.w + 1) + x];
        at(x1, y1) + at(x0, y0) - at(x0, y1) - at(x1, y0)
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

impl Level {
    /// Half size. A pixel is a hole if any of the four under it was.
    fn half(&self) -> Level {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let (mut px, mut hole) = (vec![[0u8; 4]; w * h], vec![false; w * h]);
        for y in 0..h {
            for x in 0..w {
                let (mut sum, mut n) = ([0u32; 3], 0);
                for yy in 2 * y..(2 * y + 2).min(self.h) {
                    for xx in 2 * x..(2 * x + 2).min(self.w) {
                        let i = yy * self.w + xx;
                        if self.hole[i] {
                            hole[y * w + x] = true;
                        } else {
                            for c in 0..3 {
                                sum[c] += self.px[i][c] as u32;
                            }
                            n += 1;
                        }
                    }
                }
                if n > 0 {
                    px[y * w + x] = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 0];
                }
            }
        }
        Level { w, h, px, hole }
    }

    /// Puts the local amount of detail in the fourth channel of every known pixel.
    fn texture(&mut self) {
        let (w, h) = (self.w, self.h);
        let luma = |p: Px| (p[0] as i32 + 5 * p[1] as i32 + 2 * p[2] as i32) / 8;
        let mut grad = vec![0u32; w * h];
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if self.hole[i] {
                    continue;
                }
                let get = |j: usize| luma(if self.hole[j] { self.px[i] } else { self.px[j] });
                let gx = get(if x + 1 < w { i + 1 } else { i }) - get(if x > 0 { i - 1 } else { i });
                let gy = get(if y + 1 < h { i + w } else { i }) - get(if y > 0 { i - w } else { i });
                grad[i] = gx.unsigned_abs() + gy.unsigned_abs();
            }
        }
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if self.hole[i] {
                    continue;
                }
                let (mut sum, mut n) = (0, 0);
                for yy in y.saturating_sub(2)..(y + 3).min(h) {
                    for xx in x.saturating_sub(2)..(x + 3).min(w) {
                        if !self.hole[yy * w + xx] {
                            sum += grad[yy * w + xx];
                            n += 1;
                        }
                    }
                }
                self.px[i][3] = (2 * sum / n.max(1)).min(255) as u8;
            }
        }
    }

    /// Centres whose whole patch is inside the picture and clear of the hole.
    fn sources(&self) -> Vec<bool> {
        let n = Count::new(&self.hole, self.w, self.h);
        (0..self.w * self.h)
            .map(|i| {
                let (x, y) = (i % self.w, i / self.w);
                x >= P && y >= P && x + P < self.w && y + P < self.h && n.around(x, y, P) == 0
            })
            .collect()
    }

    /// Smallest side of the box around the hole.
    fn thickness(&self) -> usize {
        let (mut x0, mut y0, mut x1, mut y1) = (self.w, self.h, 0, 0);
        for i in (0..self.w * self.h).filter(|&i| self.hole[i]) {
            let (x, y) = (i % self.w, i / self.w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
        x1.saturating_sub(x0).min(y1.saturating_sub(y0))
    }

    /// How far into the hole each pixel lies.
    fn depth(&self) -> Vec<u16> {
        let (w, h) = (self.w, self.h);
        let mut d: Vec<u16> = self.hole.iter().map(|&o| if o { u16::MAX - 1 } else { 0 }).collect();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if x > 0 {
                    d[i] = d[i].min(d[i - 1] + 1);
                }
                if y > 0 {
                    d[i] = d[i].min(d[i - w] + 1);
                }
            }
        }
        for y in (0..h).rev() {
            for x in (0..w).rev() {
                let i = y * w + x;
                if x + 1 < w {
                    d[i] = d[i].min(d[i + 1] + 1);
                }
                if y + 1 < h {
                    d[i] = d[i].min(d[i + w] + 1);
                }
            }
        }
        d
    }

    /// A first guess for the hole: colours creeping in from the rim.
    fn onion(&mut self) {
        let (w, h) = (self.w, self.h);
        let mut open = self.hole.clone();
        let mut left: Vec<usize> = (0..w * h).filter(|&i| open[i]).collect();
        while !left.is_empty() {
            let mut next = Vec::new();
            for &i in &left {
                let (mut sum, mut n) = ([0u32; 4], 0);
                let near = [(i % w > 0).then(|| i - 1), (i % w + 1 < w).then(|| i + 1), (i >= w).then(|| i - w), (i + w < w * h).then(|| i + w)];
                for j in near.into_iter().flatten().filter(|&j| !open[j]) {
                    for c in 0..4 {
                        sum[c] += self.px[j][c] as u32;
                    }
                    n += 1;
                }
                if n > 0 {
                    next.push((i, sum.map(|v| (v / n) as u8)));
                }
            }
            if next.is_empty() {
                break;
            }
            for (i, c) in next {
                self.px[i] = c;
                open[i] = false;
            }
            left.retain(|&i| open[i]);
        }
    }

    /// Sum of squared differences between the patches at `t` and `s`, given up at `stop`.
    #[inline]
    fn dist(&self, t: usize, s: usize, stop: u32) -> u32 {
        let (w, h) = (self.w, self.h);
        let (tx, ty) = (t % w, t / w);
        let mut sum = 0u32;
        let mut b = s - P * w - P;
        let inner = tx >= P && tx + P < w && ty >= P && ty + P < h;
        for dy in 0..N {
            let theirs = &self.px[b..b + N];
            if inner {
                let a = t + dy * w - P * w - P;
                for (p, q) in self.px[a..a + N].iter().zip(theirs) {
                    for c in 0..4 {
                        let d = p[c] as i32 - q[c] as i32;
                        sum += (d * d) as u32;
                    }
                }
            } else {
                let y = (ty + dy).saturating_sub(P).min(h - 1);
                for (dx, q) in theirs.iter().enumerate() {
                    let p = self.px[y * w + (tx + dx).saturating_sub(P).min(w - 1)];
                    for c in 0..4 {
                        let d = p[c] as i32 - q[c] as i32;
                        sum += (d * d) as u32;
                    }
                }
            }
            if sum >= stop {
                break;
            }
            b += w;
        }
        sum
    }
}

/// Cost of a patch that is off by `rms` levels in every colour channel.
const fn off_by(rms: u32) -> u32 {
    (N * N * 3) as u32 * rms * rms
}

/// Keeps matching with the surroundings of the hole. Colour alone lets a stub of the
/// removed object lead the fill to a look-alike further off (hair to clothing), so a
/// source also pays for being far away and for a colour the rim hardly has.
struct Prior {
    rare: Vec<u32>,
    /// Cost per squared pixel between a patch and its source.
    far: f32,
    /// How deep the hole is: the distance at which near probing starts.
    reach: usize,
}

impl Prior {
    fn new(l: &Level, valid: &[bool], depth: &[u16]) -> Prior {
        let (w, h) = (l.w, l.h);
        let holes = Count::new(&l.hole, w, h);
        let rim: Vec<usize> = (0..w * h).filter(|&i| !l.hole[i] && holes.around(i % w, i / w, P + 1) > 0).collect();
        let rim: Vec<[i32; 3]> = rim.iter().step_by((rim.len() / 1500).max(1)).map(|&i| std::array::from_fn(|c| l.px[i][c] as i32)).collect();
        // What each of 16x16x16 colours costs: nothing once a twelfth of the rim is close to it.
        let table: Vec<u32> = (0..4096usize)
            .map(|k| {
                let mid = [k >> 8, (k >> 4) & 15, k & 15].map(|v| v as i32 * 16 + 8);
                let near = rim.iter().filter(|p| (0..3).map(|c| (p[c] - mid[c]).pow(2)).sum::<i32>() < 40 * 40).count();
                let share = near as f32 / rim.len().max(1) as f32;
                (off_by(30) as f32 * (1.0 - share * 12.0).max(0.0)) as u32
            })
            .collect();
        let rare = (0..w * h)
            .map(|i| {
                if !valid[i] {
                    return 0;
                }
                let mut sum = [0usize; 3];
                for dy in (0..N).step_by(2) {
                    for dx in (0..N).step_by(2) {
                        let q = l.px[i + dy * w + dx - P * w - P];
                        for c in 0..3 {
                            sum[c] += q[c] as usize;
                        }
                    }
                }
                let [a, b, c] = sum.map(|v| v / 16 / 16);
                table[a << 8 | b << 4 | c]
            })
            .collect();
        let reach = (2 * depth.iter().zip(&l.hole).filter(|(_, &o)| o).map(|(&d, _)| d as usize).max().unwrap_or(1)).clamp(4 * N, w.max(h).max(4 * N));
        Prior { rare, far: off_by(10) as f32 / (reach * reach) as f32, reach }
    }

    #[inline]
    fn cost(&self, t: usize, s: usize, w: usize) -> u32 {
        let (dx, dy) = ((t % w).abs_diff(s % w), (t / w).abs_diff(s / w));
        self.rare[s] + (self.far * (dx * dx + dy * dy) as f32) as u32
    }
}

/// One PatchMatch pass: good matches spread to neighbours, then random probing.
fn search(l: &Level, valid: &[bool], prior: &Prior, targets: &[usize], nnf: &[AtomicU64], pass: usize, reach: usize) {
    let (w, h) = (l.w, l.h);
    let chunk = targets.len().div_ceil(threads()).max(256);
    std::thread::scope(|scope| {
        for (n, part) in targets.chunks(chunk).enumerate() {
            scope.spawn(move || {
                let mut rng = Rng((n as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (pass as u64 * 0x2545_F491 + 1));
                let forward = pass % 2 == 0;
                for k in 0..part.len() {
                    let t = part[if forward { k } else { part.len() - 1 - k }];
                    let mut best = (nnf[t].load(Relaxed) >> 32) as usize;
                    let mut score = prior.cost(t, best, w).saturating_add(l.dist(t, best, u32::MAX));
                    let consider = |s: usize, best: &mut usize, score: &mut u32| {
                        if s != *best && s < w * h && valid[s] {
                            let base = prior.cost(t, s, w);
                            if base < *score {
                                let d = base + l.dist(t, s, *score - base);
                                if d < *score {
                                    (*best, *score) = (s, d);
                                }
                            }
                        }
                    };
                    let (x, y) = (t % w, t / w);
                    let beside = if forward {
                        [(x > 0).then(|| t - 1), (y > 0).then(|| t - w)]
                    } else {
                        [(x + 1 < w).then(|| t + 1), (y + 1 < h).then(|| t + w)]
                    };
                    for b in beside.into_iter().flatten() {
                        let v = nnf[b].load(Relaxed);
                        if v != NONE {
                            consider(((v >> 32) as usize + t).wrapping_sub(b), &mut best, &mut score);
                        }
                    }
                    // Probe around the patch itself, then around the best found so far.
                    let mut r = prior.reach;
                    while r >= P {
                        let cx = (x + rng.below(2 * r + 1)).saturating_sub(r).min(w - 1);
                        let cy = (y + rng.below(2 * r + 1)).saturating_sub(r).min(h - 1);
                        consider(cy * w + cx, &mut best, &mut score);
                        r /= 2;
                    }
                    let mut r = reach;
                    while r >= 1 {
                        let cx = (best % w + rng.below(2 * r + 1)).saturating_sub(r).min(w - 1);
                        let cy = (best / w + rng.below(2 * r + 1)).saturating_sub(r).min(h - 1);
                        consider(cy * w + cx, &mut best, &mut score);
                        r /= 2;
                    }
                    nnf[t].store((best as u64) << 32 | score as u64, Relaxed);
                }
            });
        }
    });
}

/// How much each patch has to say: close matches, and patches nearer the rim, say more.
fn weights(targets: &[usize], nnf: &[AtomicU64], depth: &[u16], quantile: f32, weight: &mut [f32]) {
    let mut all: Vec<u32> = targets.iter().map(|&t| nnf[t].load(Relaxed) as u32).collect();
    let k = ((all.len() - 1) as f32 * quantile) as usize;
    let sigma = (*all.select_nth_unstable(k).1 as f32).max((N * N * 3 * 4) as f32);
    for &t in targets {
        let d = nnf[t].load(Relaxed) as u32 as f32;
        weight[t] = (-d / sigma).exp().max(1e-9) * 1.3f32.powi(-(depth[t].min(60) as i32));
    }
}

/// The value the patches covering (x, y) agree on. `at` turns a source offset (in
/// matching pixels) into the value found there. A soft vote averages; a crisp one
/// sides with the most trusted patch, so grain and edges are not averaged away.
#[allow(clippy::too_many_arguments)]
fn agree(w: usize, h: usize, x: usize, y: usize, nnf: &[AtomicU64], weight: &[f32], crisp: bool, at: impl Fn(isize, isize) -> [f32; 4]) -> Option<[f32; 4]> {
    let mut votes = [([0.0f32; 4], 0.0f32); N * N];
    let (mut n, mut best) = (0, 0);
    for ty in y.saturating_sub(P)..(y + P + 1).min(h) {
        for tx in x.saturating_sub(P)..(x + P + 1).min(w) {
            let t = ty * w + tx;
            let v = nnf[t].load(Relaxed);
            if v == NONE {
                continue;
            }
            let s = (v >> 32) as usize;
            votes[n] = (at((s % w) as isize - tx as isize, (s / w) as isize - ty as isize), weight[t]);
            if votes[n].1 > votes[best].1 {
                best = n;
            }
            n += 1;
        }
    }
    let lead = votes[best].0;
    let (mut sum, mut total) = ([0.0f32; 4], 0.0f32);
    for &(c, k) in &votes[..n] {
        let k = if crisp {
            let far: f32 = (0..3).map(|i| (c[i] - lead[i]) * (c[i] - lead[i])).sum();
            k * (-far / 600.0).exp()
        } else {
            k
        };
        for i in 0..4 {
            sum[i] += c[i] * k;
        }
        total += k;
    }
    (total > 0.0).then(|| sum.map(|v| v / total))
}

fn vote(l: &mut Level, spots: &[usize], nnf: &[AtomicU64], weight: &[f32]) {
    let (w, h) = (l.w, l.h);
    let mut out = vec![[0u8; 4]; spots.len()];
    let chunk = spots.len().div_ceil(threads()).max(256);
    let px = &l.px;
    std::thread::scope(|scope| {
        for (part, slot) in spots.chunks(chunk).zip(out.chunks_mut(chunk)) {
            scope.spawn(move || {
                for (&p, o) in part.iter().zip(slot) {
                    let (x, y) = (p % w, p / w);
                    let found = agree(w, h, x, y, nnf, weight, false, |dx, dy| px[(y as isize + dy) as usize * w + (x as isize + dx) as usize].map(f32::from));
                    *o = found.map_or(px[p], |c| c.map(|v| (v + 0.5) as u8));
                }
            });
        }
    });
    for (&p, c) in spots.iter().zip(out) {
        l.px[p] = c;
    }
}

/// Fills the hole of the finest level and returns, for each patch touching it,
/// where it was matched and how much it is trusted.
fn solve(base: Level) -> Option<(Level, Vec<AtomicU64>, Vec<f32>)> {
    let mut levels = vec![base];
    while let Some(last) = levels.last() {
        if last.thickness() <= N || last.w.min(last.h) < 8 * N {
            break;
        }
        let next = last.half();
        if !next.sources().contains(&true) {
            break;
        }
        levels.push(next);
    }
    let mut coarse: Option<(usize, Vec<AtomicU64>)> = None;
    let mut depth_from_top = 0;
    while let Some(mut l) = levels.pop() {
        l.texture();
        let (w, h) = (l.w, l.h);
        let valid = l.sources();
        let pool: Vec<usize> = (0..w * h).filter(|&i| valid[i]).collect();
        if pool.is_empty() {
            return None;
        }
        let holes = Count::new(&l.hole, w, h);
        let targets: Vec<usize> = (0..w * h).filter(|&i| holes.around(i % w, i / w, P) > 0).collect();
        let spots: Vec<usize> = (0..w * h).filter(|&i| l.hole[i]).collect();
        let depth = l.depth();
        let prior = Prior::new(&l, &valid, &depth);
        let mut rng = Rng(0x1234_5678_9ABC_DEF1 ^ w as u64);
        let nnf: Vec<AtomicU64> = (0..w * h).map(|_| AtomicU64::new(NONE)).collect();
        for &t in &targets {
            let carried = coarse.as_ref().and_then(|(cw, c)| {
                let (x, y) = (t % w, t / w);
                let v = c[y / 2 * cw + x / 2].load(Relaxed);
                (v != NONE).then(|| {
                    let s = (v >> 32) as usize;
                    (2 * (s / cw) + y % 2) * w + 2 * (s % cw) + x % 2
                })
            });
            let s = carried.filter(|&s| s < w * h && valid[s]).unwrap_or_else(|| pool[rng.below(pool.len())]);
            nnf[t].store((s as u64) << 32, Relaxed);
        }
        let mut weight = vec![0.0f32; w * h];
        if coarse.is_some() {
            weights(&targets, &nnf, &depth, 0.5, &mut weight);
            vote(&mut l, &spots, &nnf, &weight);
        } else {
            l.onion();
        }
        let finest = levels.is_empty();
        let top = depth_from_top == 0;
        let rounds = if top { 12 } else if finest { 2 } else { 6usize.saturating_sub(depth_from_top).max(3) };
        let mut pass = 0;
        for round in 0..rounds {
            for _ in 0..if top && round == 0 { 6 } else if top || finest { 2 } else { 1 } {
                search(&l, &valid, &prior, &targets, &nnf, pass, if top || pass == 0 { w.max(h) } else { 24 });
                pass += 1;
            }
            let last = finest && round + 1 == rounds;
            weights(&targets, &nnf, &depth, if last { 0.1 } else { 0.6 }, &mut weight);
            if !last {
                vote(&mut l, &spots, &nnf, &weight);
            }
        }
        if finest {
            return Some((l, nnf, weight));
        }
        coarse = Some((w, nnf));
        depth_from_top += 1;
    }
    None
}

/// The mask grown by `by` pixels, so the object's soft fringe goes with it.
fn grow(mask: &Mask, by: usize, x0: usize, y0: usize, w: usize, h: usize) -> Vec<bool> {
    let cells: Vec<bool> = (0..w * h)
        .map(|i| {
            let (x, y) = (x0 + i % w, y0 + i / w);
            x >= mask.x && y >= mask.y && x < mask.x + mask.w && y < mask.y + mask.h && mask.a[(y - mask.y) * mask.w + x - mask.x] > 0.05
        })
        .collect();
    let n = Count::new(&cells, w, h);
    (0..w * h).map(|i| n.around(i % w, i / w, by) > 0).collect()
}

/// A clean, even backdrop (a graded sky, a studio wall, a screenshot) needs no patches:
/// copied ones come from other heights of the grade and leave a ghost of the shape.
/// Paints the hole and returns true only when everything around it lies on one ramp.
#[allow(clippy::too_many_arguments)]
fn ramp(src: &[u8], out: &mut [u8], iw: usize, x0: usize, y0: usize, hole: &[bool], rw: usize, rh: usize) -> bool {
    let holes = Count::new(hole, rw, rh);
    let rim: Vec<usize> = (0..rw * rh).filter(|&i| !hole[i] && holes.around(i % rw, i / rw, 4) > 0).collect();
    if rim.len() < 16 {
        return false;
    }
    let at = |i: usize| ((y0 + i / rw) * iw + x0 + i % rw) * 4;
    let n = rim.len() as f64;
    let (sx, sy) = rim.iter().fold((0.0, 0.0), |(x, y), &i| (x + (i % rw) as f64, y + (i / rw) as f64));
    let (mx, my) = (sx / n, sy / n);
    // Least squares for value = mean + a*dx + b*dy, per channel.
    let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
    let (mut sum, mut xv, mut yv) = ([0.0f64; 3], [0.0f64; 3], [0.0f64; 3]);
    for &i in &rim {
        let (dx, dy) = ((i % rw) as f64 - mx, (i / rw) as f64 - my);
        (xx, xy, yy) = (xx + dx * dx, xy + dx * dy, yy + dy * dy);
        for c in 0..3 {
            let v = src[at(i) + c] as f64;
            (sum[c], xv[c], yv[c]) = (sum[c] + v, xv[c] + dx * v, yv[c] + dy * v);
        }
    }
    let det = xx * yy - xy * xy;
    if det <= 0.0 {
        return false;
    }
    let plane: [[f64; 3]; 3] = std::array::from_fn(|c| [sum[c] / n, (xv[c] * yy - yv[c] * xy) / det, (yv[c] * xx - xv[c] * xy) / det]);
    let value = |i: usize, c: usize| plane[c][0] + plane[c][1] * ((i % rw) as f64 - mx) + plane[c][2] * ((i / rw) as f64 - my);
    let mut off: Vec<f64> = rim.iter().map(|&i| (0..3).map(|c| (src[at(i) + c] as f64 - value(i, c)).abs()).fold(0.0, f64::max)).collect();
    let average = off.iter().sum::<f64>() / n;
    let high = off.len() * 99 / 100;
    if average > 1.5 || *off.select_nth_unstable_by(high, f64::total_cmp).1 > 5.0 {
        return false;
    }
    for i in (0..rw * rh).filter(|&i| hole[i]) {
        for c in 0..3 {
            out[at(i) + c] = value(i, c).round().clamp(0.0, 255.0) as u8;
        }
    }
    true
}

/// Replaces what the mask covers with texture taken from around it.
pub fn erase(img: &Image, mask: &Mask) -> Image {
    let (iw, ih) = (img.w as usize, img.h as usize);
    let src = &img.frames[0].px;
    let mut out = src.clone();
    let pad = mask.w.max(mask.h).max(96);
    let (x0, y0) = (mask.x.saturating_sub(pad), mask.y.saturating_sub(pad));
    let (x1, y1) = ((mask.x + mask.w + pad).min(iw), (mask.y + mask.h + pad).min(ih));
    let (rw, rh) = (x1 - x0, y1 - y0);
    let fringe = (mask.w.min(mask.h) / 32).clamp(2, 8);
    let hole = grow(mask, fringe, x0, y0, rw, rh);
    if !hole.contains(&true) || ramp(src, &mut out, iw, x0, y0, &hole, rw, rh) {
        return Image { w: img.w, h: img.h, frames: vec![Frame { px: out, delay: 0 }] };
    }

    let mut k = 1;
    while (rw / k) * (rh / k) > WORK {
        k += 1;
    }
    let (w, h) = (rw.div_ceil(k), rh.div_ceil(k));
    let mut base = Level { w, h, px: vec![[0; 4]; w * h], hole: vec![false; w * h] };
    for y in 0..h {
        for x in 0..w {
            let (mut sum, mut n) = ([0u32; 3], 0);
            for yy in y * k..((y + 1) * k).min(rh) {
                for xx in x * k..((x + 1) * k).min(rw) {
                    if hole[yy * rw + xx] {
                        base.hole[y * w + x] = true;
                    } else {
                        let i = ((y0 + yy) * iw + x0 + xx) * 4;
                        for c in 0..3 {
                            sum[c] += src[i + c] as u32;
                        }
                        n += 1;
                    }
                }
            }
            if n > 0 {
                base.px[y * w + x] = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 0];
            }
        }
    }
    let Some((level, nnf, weight)) = solve(base) else {
        // No clean patch anywhere: all that is left is to blend the rim inwards.
        let mut flat = Level { w: rw, h: rh, px: vec![[0; 4]; rw * rh], hole };
        for i in 0..rw * rh {
            let j = ((y0 + i / rw) * iw + x0 + i % rw) * 4;
            flat.px[i] = [src[j], src[j + 1], src[j + 2], 0];
        }
        flat.onion();
        for i in (0..rw * rh).filter(|&i| flat.hole[i]) {
            let j = ((y0 + i / rw) * iw + x0 + i % rw) * 4;
            out[j..j + 3].copy_from_slice(&flat.px[i][..3]);
        }
        return Image { w: img.w, h: img.h, frames: vec![Frame { px: out, delay: 0 }] };
    };

    // Copy at full resolution. The rim is predicted too: the difference there
    // shows how the light has to be bent for the patch to sit without a seam.
    let ring = Count::new(&hole, rw, rh);
    let spots: Vec<usize> = (0..rw * rh).filter(|&i| ring.around(i % rw, i / rw, 1) > 0).collect();
    let predict = |i: usize| -> [f32; 4] {
        let (x, y) = (i % rw, i / rw);
        let original = |px: usize, py: usize| {
            let j = (py * iw + px) * 4;
            [src[j] as f32, src[j + 1] as f32, src[j + 2] as f32, 0.0]
        };
        agree(level.w, level.h, x / k, y / k, &nnf, &weight, true, |dx, dy| {
            let sx = ((x0 + x) as isize + dx * k as isize).clamp(0, iw as isize - 1) as usize;
            let sy = ((y0 + y) as isize + dy * k as isize).clamp(0, ih as isize - 1) as usize;
            original(sx, sy)
        })
        .unwrap_or_else(|| original(x0 + x, y0 + y))
    };
    let mut made = vec![[0.0f32; 4]; spots.len()];
    let chunk = spots.len().div_ceil(threads()).max(256);
    std::thread::scope(|scope| {
        for (part, slot) in spots.chunks(chunk).zip(made.chunks_mut(chunk)) {
            let predict = &predict;
            scope.spawn(move || {
                for (&i, o) in part.iter().zip(slot) {
                    *o = predict(i);
                }
            });
        }
    });
    let (w, h) = (level.w, level.h);
    let mut shift = vec![[0.0f32; 3]; w * h];
    let mut kind = vec![0u8; w * h];
    let mut seen = vec![0.0f32; w * h];
    for (n, &i) in spots.iter().enumerate() {
        let cell = i / rw / k * w + i % rw / k;
        if hole[i] {
            if kind[cell] == 0 {
                kind[cell] = 2;
            }
        } else {
            let j = ((y0 + i / rw) * iw + x0 + i % rw) * 4;
            kind[cell] = 1;
            seen[cell] += 1.0;
            for c in 0..3 {
                shift[cell][c] += (src[j + c] as f32 - made[n][c]).clamp(-40.0, 40.0);
            }
        }
    }
    for (s, &n) in shift.iter_mut().zip(&seen) {
        if n > 0.0 {
            *s = s.map(|v| v / n);
        }
    }
    crate::heal::membrane(&mut shift, &kind, w, h);
    // Bilinear between the cells that hold a value.
    let light = |x: usize, y: usize| -> [f32; 3] {
        let fx = ((x as f32 + 0.5) / k as f32 - 0.5).clamp(0.0, (w - 1) as f32);
        let fy = ((y as f32 + 0.5) / k as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        let (ax, ay, tx, ty) = (fx as usize, fy as usize, fx.fract(), fy.fract());
        let (mut sum, mut total) = ([0.0f32; 3], 0.0);
        for (cx, cy, a) in [(ax, ay, (1.0 - tx) * (1.0 - ty)), (ax + 1, ay, tx * (1.0 - ty)), (ax, ay + 1, (1.0 - tx) * ty), (ax + 1, ay + 1, tx * ty)] {
            let (cx, cy) = (cx.min(w - 1), cy.min(h - 1));
            if kind[cy * w + cx] != 0 {
                for c in 0..3 {
                    sum[c] += shift[cy * w + cx][c] * a;
                }
                total += a;
            }
        }
        if total > 0.0 {
            sum.map(|v| v / total)
        } else {
            sum
        }
    };
    for (n, &i) in spots.iter().enumerate().filter(|(_, &i)| hole[i]) {
        let j = ((y0 + i / rw) * iw + x0 + i % rw) * 4;
        let bend = light(i % rw, i / rw);
        for c in 0..3 {
            out[j + c] = (made[n][c] + bend[c]).round().clamp(0.0, 255.0) as u8;
        }
    }
    Image { w: img.w, h: img.h, frames: vec![Frame { px: out, delay: 0 }] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize, f: impl Fn(usize, usize) -> u8) -> Image {
        let px = (0..w * h).flat_map(|i| {
            let v = f(i % w, i / w);
            [v, v, v, 255]
        });
        Image { w: w as u32, h: h as u32, frames: vec![Frame { px: px.collect(), delay: 0 }] }
    }

    fn error(img: &Image, x: std::ops::Range<usize>, y: std::ops::Range<usize>, want: impl Fn(usize, usize) -> u8) -> u32 {
        let (mut sum, mut n) = (0, 0);
        for yy in y {
            for xx in x.clone() {
                sum += img.frames[0].px[(yy * img.w as usize + xx) * 4].abs_diff(want(xx, yy)) as u32;
                n += 1;
            }
        }
        sum / n
    }

    /// A thick blot across a checked pattern on a slow gradient: both must carry on.
    #[test]
    fn a_big_hole_in_a_pattern_is_rebuilt() {
        let want = |x: usize, y: usize| (if (x / 12 + y / 12) % 2 == 0 { 40 } else { 150 }) + (x / 8) as u8;
        let blot = |x: usize, y: usize| (150..230).contains(&x) && (110..180).contains(&y);
        let img = picture(400, 300, |x, y| if blot(x, y) { 255 } else { want(x, y) });
        let mask = crate::paint::stroke(400, 300, &[(178.0, 145.0), (202.0, 145.0)], 46.0).unwrap();
        let out = erase(&img, &mask);
        let e = error(&out, 150..230, 110..180, want);
        assert!(e < 22, "average error {e}");
    }

    /// On a clean ramp the removed shape leaves no ghost behind.
    #[test]
    fn a_blot_on_an_even_ramp_leaves_nothing_behind() {
        let want = |x: usize, y: usize| (30 + y / 2 + x / 8) as u8;
        let blot = |x: usize, y: usize| (150..230).contains(&x) && (110..180).contains(&y);
        let img = picture(400, 300, |x, y| if blot(x, y) { 255 } else { want(x, y) });
        let mask = crate::paint::stroke(400, 300, &[(178.0, 145.0), (202.0, 145.0)], 46.0).unwrap();
        let out = erase(&img, &mask);
        let e = error(&out, 150..230, 110..180, want);
        assert!(e <= 1, "average error {e}");
    }

    /// Tiny pictures, corners, everything covered, nothing covered: never a panic.
    #[test]
    fn odd_sizes_and_masks_are_safe() {
        for (w, h) in [(1usize, 1usize), (2, 90), (90, 2), (7, 7), (8, 8), (57, 61), (200, 3), (129, 97)] {
            let img = picture(w, h, |x, y| (x * 7 + y * 13) as u8);
            let (fw, fh) = (w as f32, h as f32);
            for (at, radius) in [((0.0, 0.0), 1.0), ((fw, fh), 4.0), ((fw / 2.0, fh / 2.0), 3.0), ((fw / 2.0, fh / 2.0), 500.0)] {
                let Some(mask) = crate::paint::stroke(w as u32, h as u32, &[at], radius) else { continue };
                assert_eq!(erase(&img, &mask).frames[0].px.len(), w * h * 4);
            }
            let empty = Mask { x: 0, y: 0, w: 1, h: 1, a: vec![0.0] };
            assert_eq!(erase(&img, &empty).frames[0].px, img.frames[0].px);
        }
    }

    /// NEGAH_FILL="in.jpg;out.png;x0,y0,x1,y1;..." with fractions of the picture.
    #[test]
    #[ignore]
    fn fill_a_real_photo() {
        let Ok(spec) = std::env::var("NEGAH_FILL") else { return };
        let mut parts = spec.split(';');
        let (input, output) = (parts.next().unwrap(), parts.next().unwrap());
        let rgba = image::open(input).unwrap().to_rgba8();
        let (w, h) = rgba.dimensions();
        let mut px = rgba.into_raw();
        px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        let mut img = Image { w, h, frames: vec![Frame { px, delay: 0 }] };
        for area in parts {
            // "x0,y0,x1,y1" is a box, "s,radius,x,y,x,y..." a brush stroke as the editor makes it.
            let mask = if let Some(stroke) = area.strip_prefix("s,") {
                let v: Vec<f32> = stroke.split(',').map(|s| s.parse().unwrap()).collect();
                let points: Vec<(f32, f32)> = v[1..].chunks_exact(2).map(|p| (p[0] * w as f32, p[1] * h as f32)).collect();
                crate::paint::stroke(w, h, &points, v[0]).unwrap()
            } else {
                let v: Vec<f32> = area.split(',').map(|s| s.parse().unwrap()).collect();
                let (x, y) = ((v[0] * w as f32) as usize, (v[1] * h as f32) as usize);
                let (mw, mh) = ((v[2] * w as f32) as usize - x, (v[3] * h as f32) as usize - y);
                Mask { x, y, w: mw, h: mh, a: vec![1.0; mw * mh] }
            };
            let (x, y, mw, mh) = (mask.x, mask.y, mask.w, mask.h);
            let start = std::time::Instant::now();
            img = erase(&img, &mask);
            println!("filled {mw}x{mh} at {x},{y} in {:?}", start.elapsed());
        }
        let mut px = img.frames[0].px.clone();
        px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        image::RgbaImage::from_raw(w, h, px).unwrap().save(output).unwrap();
    }
}
