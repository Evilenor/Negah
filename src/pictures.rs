//! Picture subtitles: Blu-ray (PGS), DVD (VobSub) and television (DVB), inside a video or in files of their
//! own. A line stays packed until it is on screen. Every length from a file is checked.
use crate::captions::{language, Cue, Track, MOST_CUES};
use std::{path::Path, sync::Arc};

const SIDE: usize = 4096;

#[derive(Debug, PartialEq)]
pub struct Packet {
    pub data: Vec<u8>,
    /// Set for a DVD line, which needs the disc's colours and frame size.
    pub dvd: Option<Arc<Dvd>>,
}

#[derive(Debug, PartialEq)]
pub struct Dvd {
    pub palette: [u32; 16],
    pub width: u32,
    pub height: u32,
}

/// One decoded picture: premultiplied BGRA and where it goes on the subtitle plane.
pub struct Art {
    pub px: Vec<u8>,
    pub w: u32,
    pub h: u32,
    pub x: u32,
    pub y: u32,
    pub plane: (u32, u32),
    /// Blu-ray pixels are square; a DVD plane stretches with the video.
    pub square: bool,
}

pub fn decode(p: &Packet) -> Vec<Art> {
    let d = &p.data;
    // A DivX line starts with its times in brackets.
    let divx = d.len() > 27 && d[0] == b'[' && d[13] == b'-' && d[26] == b']';
    match &p.dvd {
        Some(dvd) if divx => xsub(d, dvd).into_iter().collect(),
        Some(dvd) => spu(&p.data, dvd).into_iter().collect(),
        None if p.data.first() == Some(&0x0F) => dvb(&p.data),
        None => pgs(&p.data),
    }
}

/// A DivX picture line (XSUB): a place, four colours, then run-length rows, every other one
/// first. The first of the four is the see-through background.
fn xsub(d: &[u8], dvd: &Dvd) -> Option<Art> {
    let le = |at: usize| d.get(at..at + 2).map(|v| usize::from(u16::from_le_bytes([v[0], v[1]])));
    let (w, h, x, y) = (le(27)?, le(29)?, le(31)?, le(33)?);
    if w == 0 || h == 0 || w > SIDE || h > SIDE {
        return None;
    }
    let strength = dvd.palette[0] != 0;
    let mut colours = [[0u8; 4]; 4];
    for (i, c) in d.get(41..53)?.chunks_exact(3).enumerate() {
        let a = if strength { *d.get(53 + i)? } else if i == 0 { 0 } else { 255 };
        let by = |v: u8| (u16::from(v) * u16::from(a) / 255) as u8;
        colours[i] = [by(c[2]), by(c[1]), by(c[0]), a];
    }
    let bits = d.get(if strength { 57 } else { 53 }..)?;
    let mut at = 0;
    let take = |at: &mut usize, n: usize| {
        let mut v = 0usize;
        for _ in 0..n {
            v = v << 1 | usize::from(bits.get(*at / 8).map_or(0, |b| b >> (7 - *at % 8) & 1));
            *at += 1;
        }
        v
    };
    let mut px = vec![0u8; w * h * 4];
    let top = (h + 1) / 2;
    for row in 0..h {
        if at / 8 >= bits.len() {
            break;
        }
        let line = if row < top { row * 2 } else { (row - top) * 2 + 1 };
        let mut col = 0;
        while col < w {
            // The leading zeros say how long the run's number is.
            let ahead = take(&mut at.clone(), 8);
            let size = match ahead {
                64.. => 2,
                16.. => 6,
                4.. => 10,
                _ => 14,
            };
            let run = take(&mut at, size);
            let colour = take(&mut at, 2);
            let run = if run == 0 { w - col } else { run.min(w - col) };
            let from = (line * w + col) * 4;
            px[from..from + run * 4].chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&colours[colour]));
            col += run;
        }
        at = (at + 7) / 8 * 8;
    }
    let plane = (dvd.width.max((x + w) as u32), dvd.height.max((y + h) as u32));
    Some(Art { px, w: w as u32, h: h as u32, x: x as u32, y: y as u32, plane, square: false })
}

fn be16(b: &[u8], at: usize) -> usize {
    b.get(at..at + 2).map_or(0, |v| usize::from(u16::from_be_bytes([v[0], v[1]])))
}

/// (type, payload) of each segment of a Blu-ray display set.
fn segments(mut b: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let len = usize::from(u16::from_be_bytes([*b.get(1)?, *b.get(2)?]));
        let segment = (b[0], b.get(3..3 + len)?);
        b = &b[3 + len..];
        Some(segment)
    })
}

/// Turns Blu-ray display sets, one after another, into timed lines.
#[derive(Default, Clone)]
pub struct Bluray {
    /// The last set that brought its own pictures: later ones may only move or fade them.
    kept: Vec<u8>,
}

impl Bluray {
    /// The screen as it is from `start` on.
    pub fn set(&mut self, data: &[u8], start: f64, cues: &mut Vec<Cue>) {
        let Some((_, screen)) = segments(data).find(|s| s.0 == 0x16) else { return };
        if let Some(last) = cues.last_mut().filter(|c| c.end > start) {
            last.end = start;
        }
        if screen.get(10).copied().unwrap_or(0) == 0 || cues.len() >= MOST_CUES {
            return;
        }
        let full = if segments(data).any(|s| s.0 == 0x15) {
            self.kept = data.to_vec();
            data.to_vec()
        } else {
            [self.kept.as_slice(), data].concat()
        };
        let picture = Some(Arc::new(Packet { data: full, dvd: None }));
        cues.push(Cue { start, end: start + 30.0, picture, ..Default::default() });
    }
}

/// A ".sup" file.
pub fn sup(mut b: &[u8]) -> Vec<Cue> {
    let (mut cues, mut screen, mut set, mut start) = (Vec::new(), Bluray::default(), Vec::new(), 0.0);
    while b.len() >= 13 && b.starts_with(b"PG") {
        let len = be16(b, 11);
        let Some(segment) = b.get(10..13 + len) else { break };
        if segment[0] == 0x16 {
            start = f64::from(u32::from_be_bytes([b[2], b[3], b[4], b[5]])) / 90_000.0;
        }
        if set.len() < 16 << 20 {
            set.extend_from_slice(segment);
        }
        if segment[0] == 0x80 {
            screen.set(&set, start, &mut cues);
            set.clear();
        }
        b = &b[13 + len..];
    }
    cues
}

/// (type, payload, whole segment) of each DVB subtitle segment.
fn dvb_segments(mut b: &[u8]) -> impl Iterator<Item = (u8, &[u8], &[u8])> {
    std::iter::from_fn(move || {
        if *b.first()? != 0x0F {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([*b.get(4)?, *b.get(5)?]));
        let whole = b.get(..6 + len)?;
        b = &b[6 + len..];
        Some((whole[1], &whole[6..], whole))
    })
}

/// Turns DVB display sets into timed lines. Regions, colours and objects stay in force
/// until an epoch ends, so each line is packed with what it is built from.
#[derive(Default, Clone)]
pub struct Broadcast {
    /// The latest segment of each kind and number.
    kept: Vec<(u8, u16, Vec<u8>)>,
}

impl Broadcast {
    pub fn set(&mut self, data: &[u8], start: f64, cues: &mut Vec<Cue>) {
        let Some((_, page, _)) = dvb_segments(data).find(|s| s.0 == 0x10) else { return };
        if page.len() < 2 {
            return;
        }
        if let Some(last) = cues.last_mut().filter(|c| c.end > start) {
            last.end = start;
        }
        if page[1] >> 2 & 3 != 0 {
            self.kept.clear();
        }
        for (kind, s, whole) in dvb_segments(data) {
            let id = match kind {
                0x11 | 0x12 => s.first().map(|b| u16::from(*b)),
                0x13 => s.get(..2).map(|v| u16::from_be_bytes([v[0], v[1]])),
                0x10 | 0x14 => Some(0),
                _ => None,
            };
            let Some(id) = id else { continue };
            self.kept.retain(|k| (k.0, k.1) != (kind, id));
            if self.kept.len() < 256 && self.kept.iter().map(|k| k.2.len()).sum::<usize>() < 4 << 20 {
                self.kept.push((kind, id, whole.to_vec()));
            }
        }
        if page.len() < 8 || cues.len() >= MOST_CUES {
            return;
        }
        let data = self.kept.iter().flat_map(|k| k.2.iter().copied()).collect();
        let picture = Some(Arc::new(Packet { data, dvd: None }));
        cues.push(Cue { start, end: start + f64::from(page[0].clamp(1, 60)), picture, ..Default::default() });
    }
}

struct Bits<'a> {
    d: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn get(&mut self, n: u32) -> Option<usize> {
        let mut v = 0;
        for _ in 0..n {
            v = v << 1 | usize::from(self.d.get(self.at / 8)? >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Some(v)
    }
}

/// One run of a DVB code string as (pixels, colour); None where the string ends.
fn dvb_run(b: &mut Bits, depth: u32) -> Option<(usize, usize)> {
    let v = b.get(depth)?;
    if v != 0 {
        return Some((1, v));
    }
    let long = |b: &mut Bits, bits: u32, least: usize, colour: u32| {
        let n = b.get(bits)? + least;
        Some((n, b.get(colour)?))
    };
    match depth {
        2 if b.get(1)? == 1 => long(b, 3, 3, 2),
        2 if b.get(1)? == 1 => Some((1, 0)),
        2 => match b.get(2)? {
            0 => None,
            1 => Some((2, 0)),
            2 => long(b, 4, 12, 2),
            _ => long(b, 8, 29, 2),
        },
        4 if b.get(1)? == 0 => b.get(3).filter(|n| *n != 0).map(|n| (n + 2, 0)),
        4 if b.get(1)? == 0 => long(b, 2, 4, 4),
        4 => match b.get(2)? {
            0 => Some((1, 0)),
            1 => Some((2, 0)),
            2 => long(b, 4, 9, 4),
            _ => long(b, 8, 25, 4),
        },
        _ if b.get(1)? == 0 => b.get(7).filter(|n| *n != 0).map(|n| (n, 0)),
        _ => long(b, 7, 0, 8),
    }
}

/// Paints one field of an object: every other line from `y`, in the region's colour numbers.
fn dvb_field(data: &[u8], depth: u32, into: &mut [u8], (w, h): (usize, usize), x: usize, mut y: usize) {
    let mut two_four = [0x0u8, 0x7, 0x8, 0xF];
    let mut two_eight = [0x00u8, 0x77, 0x88, 0xFF];
    let mut four_eight: [u8; 16] = std::array::from_fn(|i| i as u8 * 0x11);
    let (mut at, mut col) = (0, x);
    while at < data.len() && y < h {
        let kind = data[at];
        at += 1;
        match kind {
            0x10..=0x12 => {
                let from = 2u32 << (kind - 0x10);
                let mut bits = Bits { d: &data[at..], at: 0 };
                while let Some((n, colour)) = dvb_run(&mut bits, from) {
                    let colour = match (from, depth) {
                        (2, 4) => two_four[colour & 3],
                        (2, 8) => two_eight[colour & 3],
                        (4, 8) => four_eight[colour & 15],
                        _ => colour as u8,
                    };
                    let end = (col + n).min(w);
                    if col < end {
                        into[y * w + col..y * w + end].fill(colour);
                    }
                    col = end;
                }
                at += bits.at.div_ceil(8);
            }
            0x20 => {
                if let Some(t) = data.get(at..at + 2) {
                    two_four = [t[0] >> 4, t[0] & 15, t[1] >> 4, t[1] & 15];
                }
                at += 2;
            }
            0x21 => {
                if let Some(t) = data.get(at..at + 4) {
                    two_eight.copy_from_slice(t);
                }
                at += 4;
            }
            0x22 => {
                if let Some(t) = data.get(at..at + 16) {
                    four_eight.copy_from_slice(t);
                }
                at += 16;
            }
            0xF0 => (col, y) = (x, y + 2),
            _ => break,
        }
    }
}

/// The colour of an entry the broadcast did not define.
fn dvb_usual(i: usize, depth: u32) -> [u8; 4] {
    if i == 0 {
        return [0; 4];
    }
    if depth == 2 {
        return match i {
            1 => [255; 4],
            2 => [0, 0, 0, 255],
            _ => [128, 128, 128, 255],
        };
    }
    let level = if i & 8 != 0 { 128 } else { 255 };
    let part = |bit: usize| if i & bit != 0 { level } else { 0 };
    [part(4), part(2), part(1), 255]
}

fn dvb(data: &[u8]) -> Vec<Art> {
    let mut plane = (720, 576);
    let mut shown: Vec<(u8, u32, u32)> = Vec::new();
    for (kind, s, _) in dvb_segments(data) {
        match kind {
            0x14 if s.len() >= 5 => plane = (be16(s, 1) as u32 + 1, be16(s, 3) as u32 + 1),
            0x10 => {
                let regions = s.get(2..).unwrap_or_default().chunks_exact(6).take(16);
                shown = regions.map(|r| (r[0], be16(r, 2) as u32, be16(r, 4) as u32)).collect();
            }
            _ => {}
        }
    }
    let of = |kind: u8| dvb_segments(data).filter(move |s| s.0 == kind).map(|s| s.1);
    let mut out = Vec::new();
    for (id, x, y) in shown {
        let Some(r) = of(0x11).find(|s| s.len() >= 10 && s[0] == id) else { continue };
        let (w, h) = (be16(r, 2), be16(r, 4));
        if w == 0 || h == 0 || w > SIDE || h > SIDE || w * h > 4 << 20 {
            continue;
        }
        let depth = match r[6] >> 2 & 7 {
            1 => 2,
            2 => 4,
            _ => 8,
        };
        let back = match depth {
            _ if r[1] & 8 == 0 => 0,
            2 => r[9] >> 2 & 3,
            4 => r[9] >> 4,
            _ => r[8],
        };
        let mut pixels = vec![back; w * h];
        let mut at = 10;
        while let Some(o) = r.get(at..at + 6) {
            let (object, kind) = (be16(o, 0), o[2] >> 6);
            let (ox, oy) = (be16(o, 2) & 0x0FFF, be16(o, 4) & 0x0FFF);
            at += if kind == 1 || kind == 2 { 8 } else { 6 };
            // Only objects made of pixels; ones spelled out in characters are not used on air.
            let Some(d) = of(0x13).find(|s| s.len() >= 7 && be16(s, 0) == object && s[2] >> 2 & 3 == 0) else { continue };
            let (top, bottom) = (be16(d, 3), be16(d, 5));
            let Some(first) = d.get(7..7 + top) else { continue };
            let second = d.get(7 + top..7 + top + bottom).filter(|s| !s.is_empty()).unwrap_or(first);
            dvb_field(first, depth, &mut pixels, (w, h), ox, oy);
            dvb_field(second, depth, &mut pixels, (w, h), ox, oy + 1);
        }
        let mut colours: Vec<[u8; 4]> = (0..1 << depth).map(|i| dvb_usual(i, depth)).collect();
        if let Some(c) = of(0x12).find(|s| s.len() >= 2 && s[0] == r[7]) {
            let mut at = 2;
            while let Some(e) = c.get(at..at + 2) {
                let full = e[1] & 1 != 0;
                let value = if full {
                    c.get(at + 2..at + 6).map(|v| (v[0], v[1], v[2], v[3]))
                } else {
                    c.get(at + 2..at + 4).map(|v| {
                        let n = u16::from_be_bytes([v[0], v[1]]);
                        ((n >> 10 << 2) as u8, ((n >> 6 & 15) << 4) as u8, ((n >> 2 & 15) << 4) as u8, ((n & 3) << 6) as u8)
                    })
                };
                let Some((luma, cr, cb, clear)) = value else { break };
                at += if full { 6 } else { 4 };
                let flag = match depth {
                    2 => 0x80,
                    4 => 0x40,
                    _ => 0x20,
                };
                if let Some(slot) = colours.get_mut(usize::from(e[0])).filter(|_| e[1] & flag != 0) {
                    *slot = if luma == 0 { [0; 4] } else { bgra(luma, cr, cb, 255 - clear) };
                }
            }
        }
        let px: Vec<u8> = pixels.iter().flat_map(|i| colours[usize::from(*i) % colours.len()]).collect();
        if px.chunks_exact(4).any(|c| c[3] != 0) {
            out.push(Art { px, w: w as u32, h: h as u32, x, y, plane, square: false });
        }
    }
    out
}

fn bgra(y: u8, cr: u8, cb: u8, a: u8) -> [u8; 4] {
    let y = 1.164 * (f32::from(y) - 16.0);
    let (cr, cb) = (f32::from(cr) - 128.0, f32::from(cb) - 128.0);
    let part = |v: f32| (v.clamp(0.0, 255.0) * f32::from(a) / 255.0) as u8;
    [part(y + 2.112 * cb), part(y - 0.213 * cb - 0.533 * cr), part(y + 1.793 * cr), a]
}

fn bluray_runs(d: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    let (mut x, mut y) = (0, 0);
    let mut bytes = d.iter().copied();
    while y < h {
        let Some(first) = bytes.next() else { break };
        let (run, colour) = if first != 0 {
            (1, first)
        } else {
            let flags = bytes.next().unwrap_or(0);
            if flags == 0 {
                (x, y) = (0, y + 1);
                continue;
            }
            let mut run = usize::from(flags & 0x3F);
            if flags & 0x40 != 0 {
                run = run << 8 | usize::from(bytes.next().unwrap_or(0));
            }
            (run, if flags & 0x80 != 0 { bytes.next().unwrap_or(0) } else { 0 })
        };
        let end = (x + run).min(w);
        out[y * w + x..y * w + end].fill(colour);
        x = end;
    }
    out
}

fn pgs(data: &[u8]) -> Vec<Art> {
    let mut plane = (0, 0);
    let mut places: Vec<(usize, u32, u32)> = Vec::new();
    let mut palette = [[0u8; 4]; 256];
    let mut objects: Vec<(usize, usize, usize, Vec<u8>)> = Vec::new();
    for (kind, s) in segments(data) {
        match kind {
            0x16 => {
                plane = (be16(s, 0) as u32, be16(s, 2) as u32);
                places.clear();
                let mut at = 11;
                for _ in 0..s.get(10).copied().unwrap_or(0).min(8) {
                    if s.len() < at + 8 {
                        break;
                    }
                    places.push((be16(s, at), be16(s, at + 4) as u32, be16(s, at + 6) as u32));
                    at += if s[at + 3] & 0x80 != 0 { 16 } else { 8 };
                }
            }
            0x14 => {
                for e in s.get(2..).unwrap_or_default().chunks_exact(5) {
                    palette[usize::from(e[0])] = bgra(e[1], e[2], e[3], e[4]);
                }
            }
            0x15 if s.len() >= 4 => {
                let id = be16(s, 0);
                if s[3] & 0x80 != 0 && s.len() >= 11 {
                    objects.retain(|o| o.0 != id);
                    objects.push((id, be16(s, 7), be16(s, 9), s[11..].to_vec()));
                } else if let Some(o) = objects.iter_mut().find(|o| o.0 == id && o.3.len() < 8 << 20) {
                    o.3.extend_from_slice(&s[4..]);
                }
            }
            _ => {}
        }
    }
    places
        .iter()
        .filter_map(|&(id, x, y)| {
            let o = objects.iter().find(|o| o.0 == id)?;
            let (w, h) = (o.1, o.2);
            if w == 0 || h == 0 || w > SIDE || h > SIDE {
                return None;
            }
            let px = bluray_runs(&o.3, w, h).iter().flat_map(|i| palette[usize::from(*i)]).collect();
            Some(Art { px, w: w as u32, h: h as u32, x, y, plane, square: true })
        })
        .collect()
}

/// Seconds until a DVD line is taken down, if it says.
pub fn dvd_shown(d: &[u8]) -> Option<f64> {
    let mut at = be16(d, 2);
    for _ in 0..16 {
        let next = be16(d, at + 2);
        let mut i = at + 4;
        while let Some(&command) = d.get(i) {
            i += 1;
            match command {
                0x02 => return Some(be16(d, at) as f64 * 1024.0 / 90_000.0).filter(|t| *t > 0.0),
                0x00 | 0x01 => {}
                0x03 | 0x04 => i += 2,
                0x05 => i += 6,
                0x06 => i += 4,
                0x07 => i += be16(d, i),
                _ => break,
            }
        }
        if next <= at {
            break;
        }
        at = next;
    }
    None
}

fn spu(d: &[u8], dvd: &Dvd) -> Option<Art> {
    let mut at = be16(d, 2);
    let (mut colours, mut alphas) = ([0usize; 4], [0u8; 4]);
    let (mut x1, mut x2, mut y1, mut y2, mut fields) = (0, 0, 0, 0, None);
    for _ in 0..16 {
        let next = be16(d, at + 2);
        let mut i = at + 4;
        while let Some(&command) = d.get(i) {
            i += 1;
            match command {
                0x00..=0x02 => {}
                0x03 | 0x04 => {
                    let b = d.get(i..i + 2)?;
                    let four = [b[1] & 15, b[1] >> 4, b[0] & 15, b[0] >> 4];
                    if command == 0x03 {
                        colours = four.map(usize::from);
                    } else {
                        alphas = four.map(|a| a * 17);
                    }
                    i += 2;
                }
                0x05 => {
                    let b = d.get(i..i + 6)?;
                    let pair = |b: &[u8]| (usize::from(b[0]) << 4 | usize::from(b[1] >> 4), usize::from(b[1] & 15) << 8 | usize::from(b[2]));
                    (x1, x2) = pair(&b[0..3]);
                    (y1, y2) = pair(&b[3..6]);
                    i += 6;
                }
                0x06 => {
                    fields = Some([be16(d, i), be16(d, i + 2)]);
                    i += 4;
                }
                0x07 => i += be16(d, i),
                _ => break,
            }
        }
        if next <= at {
            break;
        }
        at = next;
    }
    let (w, h) = (x2.checked_sub(x1)? + 1, y2.checked_sub(y1)? + 1);
    if w > SIDE || h > SIDE {
        return None;
    }
    let shades: [[u8; 4]; 4] = std::array::from_fn(|i| {
        let (rgb, a) = (dvd.palette[colours[i] & 15], alphas[i]);
        let part = |v: u32| ((v & 255) * u32::from(a) / 255) as u8;
        [part(rgb), part(rgb >> 8), part(rgb >> 16), a]
    });
    let mut px = vec![0u8; w * h * 4];
    // Two interlaced fields of runs, counted in half bytes.
    for (field, offset) in fields?.into_iter().enumerate() {
        let mut n = offset * 2;
        let half = |n: &mut usize| {
            let byte = d.get(*n / 2).copied().unwrap_or(0);
            let v = if *n % 2 == 0 { byte >> 4 } else { byte & 15 };
            *n += 1;
            usize::from(v)
        };
        for y in (field..h).step_by(2) {
            let mut x = 0;
            while x < w {
                let mut v = half(&mut n);
                for limit in [0x4, 0x10, 0x40] {
                    if v >= limit {
                        break;
                    }
                    v = v << 4 | half(&mut n);
                }
                let run = if v >> 2 == 0 { w - x } else { (v >> 2).min(w - x) };
                for p in px[(y * w + x) * 4..(y * w + x + run) * 4].chunks_exact_mut(4) {
                    p.copy_from_slice(&shades[v & 3]);
                }
                x += run;
            }
            n += n % 2;
        }
    }
    Some(Art { px, w: w as u32, h: h as u32, x: x1 as u32, y: y1 as u32, plane: (dvd.width, dvd.height), square: false })
}

/// The "palette:" and "size:" lines of an index, from a file or from inside a video.
pub fn dvd_header(text: &str) -> Dvd {
    let mut dvd = Dvd { palette: [0x00FF_FFFF; 16], width: 720, height: 576 };
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("palette:") {
            for (slot, colour) in dvd.palette.iter_mut().zip(v.split(',')) {
                *slot = u32::from_str_radix(colour.trim(), 16).unwrap_or(0);
            }
        } else if let Some((w, h)) = line.strip_prefix("size:").and_then(|v| v.trim().split_once('x')) {
            dvd.width = w.parse().unwrap_or(dvd.width);
            dvd.height = h.parse().unwrap_or(dvd.height);
        }
    }
    dvd
}

/// The subtitle packet that starts at `at` in a DVD program stream.
fn demux(sub: &[u8], mut at: usize) -> Option<Vec<u8>> {
    let (mut out, mut stream) = (Vec::new(), None);
    for _ in 0..128 {
        match sub.get(at..at.checked_add(4)?)? {
            [0, 0, 1, 0xBA] => at += 14 + usize::from(sub.get(at + 13)? & 7),
            [0, 0, 1, kind] => {
                let len = be16(sub, at + 4);
                if *kind == 0xBD {
                    let head = usize::from(*sub.get(at + 8)?);
                    let id = *sub.get(at + 9 + head)?;
                    if *stream.get_or_insert(id) == id {
                        out.extend_from_slice(sub.get(at + 10 + head..at + 6 + len)?);
                    }
                }
                at += 6 + len;
            }
            _ => return None,
        }
        if out.len() >= 2 && out.len() >= be16(&out, 0) {
            return Some(out);
        }
    }
    None
}

/// An ".idx" with its ".sub": one track for each language on the disc.
pub fn vobsub(path: &Path, base: &Track) -> Vec<Track> {
    let pair = path.with_extension("sub");
    if !std::fs::metadata(&pair).is_ok_and(|m| m.len() <= 200 << 20) {
        return Vec::new();
    }
    let (Ok(index), Ok(sub)) = (std::fs::read(path), std::fs::read(pair)) else { return Vec::new() };
    let index = String::from_utf8_lossy(&index);
    let dvd = Arc::new(dvd_header(&index));
    let mut tracks: Vec<Track> = Vec::new();
    let mut total = 0;
    for line in index.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("id:") {
            let lang = v.split(',').next().unwrap_or_default().trim().to_owned();
            let name = format!("{} ({})", base.name, language(&lang).map_or(lang.as_str(), |l| l.1));
            if tracks.len() < 32 {
                tracks.push(Track { name, lang, id: tracks.len() as u64, ..base.clone() });
            }
        } else if let Some(v) = line.strip_prefix("timestamp:") {
            let Some((time, position)) = v.split_once(", filepos:") else { continue };
            let parts: Vec<f64> = time.trim().split(':').filter_map(|p| p.parse().ok()).collect();
            let [h, m, s, ms] = parts[..] else { continue };
            let start = h * 3600.0 + m * 60.0 + s + ms / 1000.0;
            let Some(data) = usize::from_str_radix(position.trim(), 16).ok().and_then(|p| demux(&sub, p)) else { continue };
            if tracks.is_empty() {
                tracks.push(base.clone());
            }
            total += 1;
            if total <= MOST_CUES {
                let end = start + dvd_shown(&data).unwrap_or(6.0);
                let picture = Some(Arc::new(Packet { data, dvd: Some(dvd.clone()) }));
                if let Some(t) = tracks.last_mut() {
                    t.cues.push(Cue { start, end, picture, ..Default::default() });
                }
            }
        }
    }
    tracks
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_broadcast_line_is_drawn() {
        let seg = |kind: u8, body: &[u8]| [&[0x0F, kind, 0, 1, 0, body.len() as u8], body].concat();
        let data = [
            seg(0x10, &[5, 0x08, 1, 0, 0, 10, 0, 20]),
            seg(0x11, &[1, 0, 0, 4, 0, 2, 0x28, 0, 0, 0, 0, 1, 0, 0, 0, 0]),
            seg(0x12, &[0, 0, 1, 0x41, 235, 128, 128, 0]),
            seg(0x13, &[0, 1, 0, 0, 5, 0, 0, 0x11, 0x11, 0x11, 0x00, 0xF0]),
        ]
        .concat();
        let mut cues = Vec::new();
        super::Broadcast::default().set(&data, 2.0, &mut cues);
        assert_eq!((cues.len(), cues[0].start, cues[0].end), (1, 2.0, 7.0));
        let art = super::decode(cues[0].picture.as_ref().unwrap());
        assert_eq!((art[0].w, art[0].h, art[0].x, art[0].y), (4, 2, 10, 20));
        assert!(art[0].px.chunks_exact(4).all(|c| c[0] > 250 && c[3] == 255));
    }

    use super::*;

    fn segment(kind: u8, body: &[u8]) -> Vec<u8> {
        [&[kind][..], &(body.len() as u16).to_be_bytes(), body].concat()
    }

    #[test]
    fn a_bluray_line_is_timed_and_drawn() {
        let screen = segment(0x16, &[7, 128, 4, 56, 16, 0, 1, 0x80, 0, 0, 1, 0, 9, 0, 0, 0, 100, 3, 132]);
        let colours = segment(0x14, &[0, 0, 1, 235, 128, 128, 255]);
        let runs = [0, 0x84, 1, 0, 0, 0, 4, 0, 0];
        let object = segment(0x15, &[&[0, 9, 0, 0xC0, 0, 0, 13, 0, 4, 0, 2][..], &runs].concat());
        let shown = [screen, colours, object].concat();
        let clear = segment(0x16, &[7, 128, 4, 56, 16, 0, 2, 0, 0, 0, 0]);
        let (mut cues, mut bluray) = (Vec::new(), Bluray::default());
        bluray.set(&shown, 1.0, &mut cues);
        bluray.set(&clear, 3.0, &mut cues);
        assert_eq!((cues.len(), cues[0].start, cues[0].end), (1, 1.0, 3.0));
        let art = decode(cues[0].picture.as_ref().unwrap());
        assert_eq!((art[0].w, art[0].h, art[0].x, art[0].y, art[0].plane), (4, 2, 100, 900, (1920, 1080)));
        assert!(art[0].px[0] > 250 && art[0].px[3] == 255 && art[0].px[16..].iter().all(|b| *b == 0));
    }

    #[test]
    fn a_dvd_line_is_drawn_with_the_disc_colours() {
        // 4x2 pixels, one run of four in each field; shown, then stopped after 100 ticks.
        let d = [0, 32, 0, 6, 0x11, 0x11, 0, 0, 0, 24, 0x03, 0x32, 0x10, 0x04, 0xFF, 0xF0, 0x05, 0, 0, 3, 0, 0, 1, 0x06, 0, 4, 0, 5, 0x01, 0xFF, 0, 0];
        let stop = [&d[..24], &d[24..], &[0, 100, 0, 24, 0x02, 0xFF][..]].concat();
        let dvd = dvd_header("size: 720x480\npalette: 000000, ff0000, 00ff00, 0000ff");
        assert_eq!((dvd.width, dvd.height, dvd.palette[1]), (720, 480, 0xFF0000));
        let art = spu(&stop, &dvd).unwrap();
        assert_eq!((art.w, art.h), (4, 2));
        assert_eq!(&art.px[..4], &[0, 0, 255, 255]);
    }
}
