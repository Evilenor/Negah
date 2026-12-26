//! Closed captions inside MP4, MOV and Matroska: in a caption track of their own, or tucked
//! into the picture data. The picture is only walked when its first pictures carry them.
use super::{be32, be64, boxes, child, children, num, samples, text, Found, Sample, Stream};
use super::{BLOCK, BLOCK_GROUP, CLUSTER, SIMPLE_BLOCK, TIMESTAMP};
use crate::{captions::Track, cc608::Picture};

/// Broadcasts that have captions send them with every picture, so these tell.
const PROBE: usize = 600;
/// The messages sit in front of the picture itself.
const HEAD: usize = 4096;

/// The caption block of one coded frame: NAL units behind their lengths, or MPEG-2.
fn frame(kind: Picture, length: usize, data: &[u8]) -> Vec<u8> {
    if kind == Picture::Mpeg2 {
        return kind.scan(data);
    }
    let (mut out, mut at) = (Vec::new(), 0);
    while let Some(head) = data.get(at..at + length) {
        let n = head.iter().fold(0usize, |v, b| v << 8 | usize::from(*b));
        at += length;
        let unit = &data[at..at.saturating_add(n).min(data.len())];
        let Some(&first) = unit.first() else { break };
        let (message, picture) = kind.nal(first);
        if picture {
            break;
        }
        if message {
            kind.read(unit, &mut out);
        }
        at = at.saturating_add(n);
    }
    out
}

/// The NAL length size of an "avcC" or "hvcC" record.
fn lengths(kind: Picture, record: &[u8]) -> Option<usize> {
    let at = if kind == Picture::H264 { 4 } else { 21 };
    Some(usize::from(record.get(at)? & 3) + 1)
}

// ---- MP4 and MOV ----

struct Trak<'a> {
    stbl: &'a [u8],
    scale: f64,
    /// Added to a sample's time: the edit list's delay, less what it skips.
    shift: f64,
}

fn shift(trak: &[u8], movie_scale: u32, scale: f64) -> f64 {
    let Some(b) = child(trak, &[b"edts", b"elst"]) else { return 0.0 };
    let wide = b.first() == Some(&1);
    let mut delay = 0.0;
    for i in 0..(be32(b, 4) as usize).min(8) {
        let at = 8 + i * if wide { 20 } else { 12 };
        let (length, media) = if wide { (be64(b, at), be64(b, at + 8) as i64) } else { (u64::from(be32(b, at)), i64::from(be32(b, at + 4) as i32)) };
        if media >= 0 {
            return delay - media as f64 / scale;
        }
        if movie_scale > 0 {
            delay += length as f64 / f64::from(movie_scale);
        }
    }
    delay
}

/// The bytes of one sample, or its front.
fn sample(s: &mut Stream, x: &Sample, most: usize) -> Option<Vec<u8>> {
    s.go(x.at.min(s.len))?;
    s.take((x.size as usize).min(most))
}

/// A caption track: "cdat" holds byte pairs of the first field, "cdt2" of the second.
fn own<R: FnMut(Vec<Track>) -> bool>(s: &mut Stream, found: &mut Found<R>, t: &Trak) -> Option<()> {
    for x in samples(t.stbl) {
        if !found.tell(false) {
            break;
        }
        let Some(data) = sample(s, &x, BLOCK) else { continue };
        let start = x.start as f64 / t.scale + t.shift;
        let last = start + f64::from(x.long) / t.scale;
        for (name, pairs) in boxes(&data) {
            let second = name == b"cdt2";
            if second || name == b"cdat" {
                // One pair goes with each picture.
                for (k, p) in pairs.chunks_exact(2).enumerate() {
                    let at = (start + k as f64 * 1001.0 / 30000.0).min(last.max(start));
                    found.captions.pair(at, second, p[0], p[1]);
                }
            }
        }
    }
    Some(())
}

fn inside<R: FnMut(Vec<Track>) -> bool>(s: &mut Stream, found: &mut Found<R>, t: &Trak, kind: Picture, length: usize) -> Option<()> {
    // How long after being decoded each picture is shown.
    let ctts = child(t.stbl, &[b"ctts"]).unwrap_or_default();
    let mut offsets = ctts.get(8..).unwrap_or_default().chunks_exact(8).flat_map(|e| std::iter::repeat(be32(e, 4) as i32).take(be32(e, 0) as usize));
    let mut captioned = false;
    for (i, x) in samples(t.stbl).iter().enumerate() {
        if (!captioned && i >= PROBE) || !found.tell(false) {
            break;
        }
        let offset = offsets.next().unwrap_or(0);
        let Some(data) = sample(s, x, HEAD) else { continue };
        let block = frame(kind, length, &data);
        if !block.is_empty() {
            captioned = true;
            found.captions.data((x.start as f64 + f64::from(offset)) / t.scale + t.shift, &block);
        }
    }
    Some(())
}

pub(super) fn mp4<R: FnMut(Vec<Track>) -> bool>(s: &mut Stream, found: &mut Found<R>, moov: &[u8], movie_scale: u32) -> Option<()> {
    let (mut tracks, mut picture) = (Vec::new(), None);
    for (_, trak) in boxes(moov).filter(|b| b.0 == b"trak") {
        let Some(mdia) = child(trak, &[b"mdia"]) else { continue };
        let Some(mdhd) = child(mdia, &[b"mdhd"]) else { continue };
        let scale = f64::from(be32(mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 }));
        let Some(stbl) = child(mdia, &[b"minf", b"stbl"]) else { continue };
        let Some((name, entry)) = child(stbl, &[b"stsd"]).and_then(|d| boxes(d.get(8..)?).next()) else { continue };
        if scale <= 0.0 {
            continue;
        }
        let t = Trak { stbl, scale, shift: shift(trak, movie_scale, scale) };
        let kind = match name {
            b"c608" => {
                tracks.push(t);
                continue;
            }
            b"avc1" | b"avc3" => Picture::H264,
            b"hvc1" | b"hev1" => Picture::Hevc,
            _ => continue,
        };
        // The settings follow the fixed part of a picture's description.
        let record: &[u8] = if kind == Picture::H264 { b"avcC" } else { b"hvcC" };
        let length = entry.get(78..).and_then(|b| child(b, &[record])).and_then(|r| lengths(kind, r));
        if let Some(length) = length {
            picture.get_or_insert((t, kind, length));
        }
    }
    // A caption track is the tidy copy of what the picture may carry too.
    if tracks.is_empty() {
        if let Some((t, kind, length)) = picture {
            inside(s, found, &t, kind, length)?;
        }
    }
    for t in &tracks {
        own(s, found, t)?;
    }
    Some(())
}

// ---- Matroska ----

pub(super) struct Video {
    number: u64,
    kind: Picture,
    length: usize,
    /// Bytes taken off the front of every frame when the file was made.
    strip: Vec<u8>,
}

/// The entry of a picture track that may carry captions.
pub(super) fn mkv_video(body: &[u8]) -> Option<Video> {
    let (mut number, mut picture, mut codec, mut private, mut strip) = (0, false, String::new(), Vec::new(), Vec::new());
    for (id, v) in children(body) {
        match id {
            0xD7 => number = num(v),
            0x83 => picture = num(v) == 1,
            0x86 => codec = text(v),
            0x63A2 => private = v.to_vec(),
            0x6D80 => {
                for (id, v) in children(v).filter(|c| c.0 == 0x6240).flat_map(|c| children(c.1)) {
                    if id == 0x5034 {
                        // Frames squeezed with zlib would all have to be unpacked: left alone.
                        if !children(v).any(|c| c.0 == 0x4254 && num(c.1) == 3) {
                            return None;
                        }
                        strip = children(v).find(|c| c.0 == 0x4255).map(|c| c.1.to_vec()).unwrap_or_default();
                    }
                }
            }
            _ => {}
        }
    }
    let kind = match codec.as_str() {
        "V_MPEG4/ISO/AVC" => Picture::H264,
        "V_MPEGH/ISO/HEVC" => Picture::Hevc,
        "V_MPEG2" => Picture::Mpeg2,
        _ => return None,
    };
    let length = if kind == Picture::Mpeg2 { 0 } else { lengths(kind, &private)? };
    picture.then_some(Video { number, kind, length, strip })
}

/// Walks the clusters from `from`, reading the front of every frame of the picture.
pub(super) fn mkv<R: FnMut(Vec<Track>) -> bool>(s: &mut Stream, found: &mut Found<R>, from: u64, end: u64, tick: f64, v: &Video) -> Option<()> {
    s.go(from)?;
    let (mut cluster, mut seen, mut captioned) = (0i64, 0usize, false);
    while s.at < end && (captioned || seen < PROBE) {
        let Some((id, size)) = s.element() else { break };
        if id == CLUSTER {
            if !found.tell(false) {
                break;
            }
            continue;
        }
        // A block group is stepped into, down to its block.
        if id == BLOCK_GROUP {
            continue;
        }
        let Some(n) = size else { break };
        let Some(next) = s.at.checked_add(n) else { break };
        match id {
            TIMESTAMP if n <= 8 => cluster = num(&s.take(n as usize)?).min(i64::MAX as u64) as i64,
            SIMPLE_BLOCK | 0xA1 => {
                if s.vint(false)?? == v.number {
                    let relative = i16::from_be_bytes([s.byte()?, s.byte()?]);
                    // Pictures are never laced.
                    if s.byte()? & 0x06 == 0 {
                        let left = next.saturating_sub(s.at).min(HEAD as u64) as usize;
                        let data = s.take(left)?;
                        let data = if v.strip.is_empty() { data } else { [v.strip.as_slice(), &data].concat() };
                        let block = frame(v.kind, v.length, &data);
                        seen += 1;
                        if !block.is_empty() {
                            captioned = true;
                            let at = cluster.saturating_add(i64::from(relative)).max(0) as f64 * tick;
                            found.captions.data(at, &block);
                        }
                    }
                }
            }
            _ => {}
        }
        if s.go(next).is_none() {
            break;
        }
    }
    Some(())
}
