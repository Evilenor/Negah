//! Subtitle tracks inside the video itself: Matroska and WebM, MP4 and MOV, AVI and transport
//! streams, with teletext and closed captions. Sound is stepped over, and so is the picture
//! unless captions are tucked into it.
//! Nothing in a file is trusted: every length is checked and every loop moves forward.
use crate::{
    captions::{language, markup, ttml, Cue, Pen, Script, Track, MOST_CUES},
    cc608::{Captions, Picture},
    pictures::{self, Bluray, Broadcast, Dvd, Packet},
    teletext::Teletext,
};
use std::{
    fs::File,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

mod avi;
mod closed;

const MOST_TRACKS: usize = 64;
/// The largest single line, the largest table of contents, and all pictures together.
const BLOCK: usize = 4 << 20;
const TABLE: u64 = 64 << 20;
const KEPT: usize = 400 << 20;
const MOST_SAMPLES: usize = 400_000;

struct Found<R: FnMut(Vec<Track>) -> bool> {
    tracks: Vec<Track>,
    video: PathBuf,
    /// Closed captions, whose channels become tracks as they speak.
    captions: Captions,
    report: R,
    next: Instant,
    kept: usize,
    stopped: bool,
}

impl<R: FnMut(Vec<Track>) -> bool> Found<R> {
    /// Passes on what has been read, now and then. False once it is no longer wanted.
    fn tell(&mut self, last: bool) -> bool {
        if self.stopped || (!last && Instant::now() < self.next) {
            return !self.stopped;
        }
        self.next = Instant::now() + Duration::from_secs(2);
        let mut out = self.tracks.clone();
        if last {
            out.retain(|t| !t.cues.is_empty());
        }
        for (channel, cues) in self.captions.channels() {
            let mut t = track(&self.video, channel, "", &format!("Closed captions CC{channel}"), false, false);
            // Above every number a track of the file itself can have.
            (t.id, t.cues) = (1 << 62 | channel, cues.to_vec());
            out.push(t);
        }
        out.iter_mut().for_each(Track::finish);
        self.stopped = !(self.report)(out);
        !self.stopped
    }

    fn add(&mut self, i: usize, mut cue: Cue, start: f64, end: f64) {
        let size = cue.picture.as_ref().map_or(0, |p| p.data.len());
        let empty = cue.text.is_empty() && cue.picture.is_none();
        if empty || end <= start || self.kept + size > KEPT || self.tracks[i].cues.len() >= MOST_CUES {
            return;
        }
        self.kept += size;
        (cue.start, cue.end) = (start, end);
        self.tracks[i].cues.push(cue);
    }

    /// Takes over what the teletext pages have said since the last time.
    fn pages(&mut self, slot: usize, count: usize, teletext: &Teletext) {
        for p in 0..count {
            let cues = &mut self.tracks[slot + p].cues;
            if let Some(new) = teletext.lines(p).get(cues.len()..) {
                cues.extend_from_slice(new);
            }
        }
    }

    fn broadcast(&mut self, i: usize, dvb: &mut Broadcast, data: &[u8], start: f64) {
        if self.kept < KEPT {
            let before = self.tracks[i].cues.len();
            dvb.set(data, start, &mut self.tracks[i].cues);
            let added = self.tracks[i].cues[before..].iter().filter_map(|c| c.picture.as_ref());
            self.kept += added.map(|p| p.data.len()).sum::<usize>();
        }
    }

    fn screen(&mut self, i: usize, bluray: &mut Bluray, data: &[u8], start: f64) {
        if self.kept < KEPT {
            let before = self.tracks[i].cues.len();
            bluray.set(data, start, &mut self.tracks[i].cues);
            let added = self.tracks[i].cues[before..].iter().filter_map(|c| c.picture.as_ref());
            self.kept += added.map(|p| p.data.len()).sum::<usize>();
        }
    }
}

fn track(video: &Path, number: u64, lang: &str, title: &str, forced: bool, preferred: bool) -> Track {
    let known = language(lang).map(|l| l.1);
    let mut name = match (known, title.trim()) {
        (Some(l), "") => l.to_owned(),
        (Some(l), t) if t.eq_ignore_ascii_case(l) => l.to_owned(),
        (Some(l), t) => format!("{l} - {t}"),
        (None, "") => format!("Track {number}"),
        (None, t) => t.to_owned(),
    };
    name = name.chars().filter(|c| !c.is_control()).take(48).collect();
    if forced {
        name += " (forced)";
    }
    name += " \u{00B7} in video";
    Track { name, path: video.to_path_buf(), id: number, lang: lang.to_owned(), forced, preferred, ..Default::default() }
}

struct Stream {
    r: BufReader<File>,
    at: u64,
    len: u64,
}

impl Stream {
    fn go(&mut self, to: u64) -> Option<()> {
        self.r.seek_relative((to.min(i64::MAX as u64) as i64) - self.at as i64).ok()?;
        self.at = to;
        Some(())
    }
    fn byte(&mut self) -> Option<u8> {
        let mut b = [0];
        self.r.read_exact(&mut b).ok()?;
        self.at += 1;
        Some(b[0])
    }
    fn take(&mut self, n: usize) -> Option<Vec<u8>> {
        if n as u64 > self.len.saturating_sub(self.at) {
            return None;
        }
        let mut v = vec![0; n];
        self.r.read_exact(&mut v).ok()?;
        self.at += n as u64;
        Some(v)
    }
    /// A table of contents, read whole.
    fn table(&mut self, n: u64) -> Option<Vec<u8>> {
        self.take(usize::try_from(n).ok().filter(|_| n <= TABLE)?)
    }
    /// An EBML number; the inner None is "size not known".
    fn vint(&mut self, id: bool) -> Option<Option<u64>> {
        let first = self.byte()?;
        let n = first.leading_zeros() + 1;
        if n > if id { 4 } else { 8 } {
            return None;
        }
        let mask = if id { 0xFF } else { 0xFFu64 >> n };
        let mut v = u64::from(first) & mask;
        let mut ones = v == mask;
        for _ in 1..n {
            let b = self.byte()?;
            ones &= b == 0xFF;
            v = v << 8 | u64::from(b);
        }
        Some((id || !ones).then_some(v))
    }
    fn element(&mut self) -> Option<(u32, Option<u64>)> {
        let id = self.vint(true)??;
        Some((id as u32, self.vint(false)?))
    }
}

// ---- Matroska and WebM ----

const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const INFO: u32 = 0x1549_A966;
const TRACKS: u32 = 0x1654_AE6B;
const CUES: u32 = 0x1C53_BB6B;
const CLUSTER: u32 = 0x1F43_B675;
const TIMESTAMP: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;

fn vint(b: &[u8], id: bool) -> Option<(u64, usize)> {
    let first = *b.first()?;
    let n = first.leading_zeros() as usize + 1;
    if n > if id { 4 } else { 8 } {
        return None;
    }
    let mask = if id { 0xFF } else { 0xFFu64 >> n };
    Some((b.get(1..n)?.iter().fold(u64::from(first) & mask, |v, x| v << 8 | u64::from(*x)), n))
}

fn children(mut b: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        let (id, a) = vint(b, true)?;
        let (size, c) = vint(b.get(a..)?, false)?;
        let start = a + c;
        let end = start.saturating_add(usize::try_from(size).unwrap_or(usize::MAX)).min(b.len());
        let item = (id as u32, b.get(start..end)?);
        b = &b[end..];
        Some(item)
    })
}

fn num(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0, |v, x| v << 8 | u64::from(*x))
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).trim_end_matches('\0').to_owned()
}

#[derive(Clone, Copy)]
enum Codec {
    Dvb,
    Plain,
    Vtt,
    OldVtt,
    Ass,
    Pgs,
    VobSub,
}

struct Mkv {
    number: u64,
    codec: Codec,
    strip: Vec<u8>,
    zlib: bool,
    script: Script,
    bluray: Bluray,
    broadcast: Broadcast,
    dvd: Option<Arc<Dvd>>,
}

/// A subtitle entry of the track list. None for anything else, or what cannot be read.
fn mkv_track(body: &[u8], video: &Path) -> Option<(Mkv, Track)> {
    let (mut number, mut kind, mut codec, mut private) = (0, 0, String::new(), Vec::new());
    let (mut lang, mut ietf, mut title) = (String::new(), String::new(), String::new());
    let (mut forced, mut default, mut strip, mut zlib) = (false, true, Vec::new(), false);
    for (id, v) in children(body) {
        match id {
            0xD7 => number = num(v),
            0x83 => kind = num(v),
            0x86 => codec = text(v),
            0x63A2 => private = v.to_vec(),
            0x22B59C => lang = text(v),
            0x22B59D => ietf = text(v),
            0x536E => title = text(v),
            0x55AA => forced = num(v) != 0,
            0x88 => default = num(v) != 0,
            0x6D80 => {
                for (_, encoding) in children(v).filter(|c| c.0 == 0x6240) {
                    let (mut scope, mut encrypted, mut algorithm, mut settings) = (1, false, None, Vec::new());
                    for (id, v) in children(encoding) {
                        match id {
                            0x5032 => scope = num(v),
                            0x5033 => encrypted = num(v) != 0,
                            0x5034 => {
                                algorithm = Some(0);
                                for (id, v) in children(v) {
                                    match id {
                                        0x4254 => algorithm = Some(num(v)),
                                        0x4255 => settings = v.to_vec(),
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    if encrypted {
                        return None;
                    }
                    match algorithm.filter(|_| scope & 1 != 0) {
                        Some(0) => zlib = true,
                        Some(3) => strip = settings,
                        Some(_) => return None,
                        None => {}
                    }
                }
            }
            _ => {}
        }
    }
    let codec = match codec.as_str() {
        _ if kind != 0x11 => return None,
        "S_TEXT/UTF8" | "S_TEXT/ASCII" => Codec::Plain,
        "S_TEXT/WEBVTT" => Codec::Vtt,
        "D_WEBVTT/SUBTITLES" | "D_WEBVTT/CAPTIONS" => Codec::OldVtt,
        "S_TEXT/ASS" | "S_TEXT/SSA" | "S_ASS" | "S_SSA" => Codec::Ass,
        "S_HDMV/PGS" => Codec::Pgs,
        "S_DVBSUB" => Codec::Dvb,
        "S_VOBSUB" => Codec::VobSub,
        _ => return None,
    };
    let script = if matches!(codec, Codec::Ass) { Script::header(&text(&private)) } else { Script::default() };
    let dvd = matches!(codec, Codec::VobSub).then(|| Arc::new(pictures::dvd_header(&text(&private))));
    let lang = if ietf.is_empty() { lang } else { ietf };
    let lang = if lang == "und" { String::new() } else { lang };
    let found = track(video, number, &lang, &title, forced, default);
    Some((Mkv { number, codec, strip, zlib, script, bluray: Bluray::default(), broadcast: Broadcast::default(), dvd }, found))
}

/// One block: whose it is, its time within the cluster, and its bytes.
fn block(s: &mut Stream, end: u64, list: &[Mkv]) -> Option<(usize, i16, Vec<u8>)> {
    let number = s.vint(false)??;
    let i = list.iter().position(|m| m.number == number)?;
    let relative = i16::from_be_bytes([s.byte()?, s.byte()?]);
    // Subtitles are never laced.
    if s.byte()? & 0x06 != 0 {
        return None;
    }
    let n = usize::try_from(end.checked_sub(s.at)?).ok().filter(|n| *n <= BLOCK)?;
    Some((i, relative, s.take(n)?))
}

/// A block group: the block and, when written, how long it stays.
fn group(s: &mut Stream, end: u64, list: &[Mkv]) -> (Option<(usize, i16, Vec<u8>)>, Option<u64>) {
    let (mut one, mut long) = (None, None);
    while s.at < end {
        let Some((id, Some(n))) = s.element() else { break };
        let Some(next) = s.at.checked_add(n).filter(|x| *x <= end) else { break };
        match id {
            0xA1 => one = block(s, next, list),
            0x9B if n <= 8 => long = s.take(n as usize).map(|v| num(&v)),
            _ => {}
        }
        if s.go(next).is_none() {
            break;
        }
    }
    (one, long)
}

fn put<R: FnMut(Vec<Track>) -> bool>(found: &mut Found<R>, m: &mut Mkv, i: usize, mut data: Vec<u8>, start: f64, long: Option<f64>) {
    if !m.strip.is_empty() {
        data = [m.strip.as_slice(), &data].concat();
    }
    if m.zlib {
        let Ok(out) = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&data, BLOCK) else { return };
        data = out;
    }
    let plain = |s: &str| markup(s, Pen::default(), &Script::default());
    let words = String::from_utf8_lossy(&data);
    let words = words.trim_end_matches('\0');
    let cue = match m.codec {
        Codec::Pgs => return found.screen(i, &mut m.bluray, &data, start),
        Codec::Dvb => return found.broadcast(i, &mut m.broadcast, data.strip_prefix(&[0x20, 0]).unwrap_or(&data), start),
        Codec::VobSub => {
            let sane = |d: &f64| *d < 600.0;
            let end = start + long.filter(sane).or_else(|| pictures::dvd_shown(&data).filter(sane)).unwrap_or(6.0);
            let picture = Some(Arc::new(Packet { data, dvd: m.dvd.clone() }));
            return found.add(i, Cue { picture, ..Default::default() }, start, end);
        }
        // "ReadOrder, Layer, Style, Name, three margins, Effect, Text"
        Codec::Ass => {
            let parts: Vec<&str> = words.splitn(9, ',').collect();
            let Some(cue) = parts.get(8).and_then(|t| m.script.words(parts[2], t)) else { return };
            cue
        }
        Codec::OldVtt => plain(&words.lines().skip(2).collect::<Vec<_>>().join("\n")),
        Codec::Plain | Codec::Vtt => plain(words),
    };
    found.add(i, cue, start, start + long.filter(|d| *d < 3600.0).unwrap_or(5.0));
}

struct Spot {
    track: usize,
    time: u64,
    cluster: u64,
    inside: u64,
    long: Option<u64>,
}

/// Where the index says each subtitle block is.
fn spots(index: &[u8], list: &[Mkv]) -> Vec<Spot> {
    let mut out = Vec::new();
    for (_, point) in children(index).filter(|c| c.0 == 0xBB) {
        let mut time = 0;
        for (id, v) in children(point) {
            if id == 0xB3 {
                time = num(v);
            } else if id == 0xB7 {
                let (mut number, mut cluster, mut inside, mut long) = (0, None, None, None);
                for (id, v) in children(v) {
                    match id {
                        0xF7 => number = num(v),
                        0xF1 => cluster = Some(num(v)),
                        0xF0 => inside = Some(num(v)),
                        0xB2 => long = Some(num(v)),
                        _ => {}
                    }
                }
                let track = list.iter().position(|m| m.number == number);
                if let (Some(track), Some(cluster), Some(inside)) = (track, cluster, inside) {
                    if out.len() < MOST_SAMPLES {
                        out.push(Spot { track, time, cluster, inside, long });
                    }
                }
            }
        }
    }
    out
}

fn matroska<R: FnMut(Vec<Track>) -> bool>(s: &mut Stream, found: &mut Found<R>, video: &Path) -> Option<()> {
    let (_, size) = s.element()?;
    s.go(s.at.checked_add(size?)?)?;
    let (id, size) = s.element()?;
    if id != SEGMENT {
        return None;
    }
    let base = s.at;
    let end = size.map_or(s.len, |n| base.saturating_add(n).min(s.len));
    let (mut scale, mut list, mut index, mut index_at) = (1_000_000u64, Vec::<Mkv>::new(), Vec::new(), None);
    let mut picture = None;
    let first_cluster = loop {
        let start = s.at;
        let (id, size) = s.element()?;
        if id == CLUSTER {
            break start;
        }
        let size = size?;
        let next = s.at.checked_add(size).filter(|n| *n < end)?;
        match id {
            SEEK_HEAD => {
                for (_, seek) in children(&s.table(size)?).filter(|c| c.0 == 0x4DBB) {
                    let part = |want| children(seek).find(|c| c.0 == want).map(|c| num(c.1));
                    if part(0x53AB) == Some(u64::from(CUES)) {
                        index_at = part(0x53AC);
                    }
                }
            }
            INFO => {
                let info = s.table(size)?;
                scale = children(&info).find(|c| c.0 == 0x2A_D7B1).map_or(scale, |c| num(c.1).clamp(1, 1_000_000_000));
            }
            TRACKS => {
                for (_, entry) in children(&s.table(size)?).filter(|c| c.0 == 0xAE) {
                    picture = picture.or_else(|| closed::mkv_video(entry));
                    if let Some((m, t)) = mkv_track(entry, video).filter(|_| list.len() < MOST_TRACKS) {
                        list.push(m);
                        found.tracks.push(t);
                    }
                }
            }
            CUES => index = s.table(size)?,
            _ => {}
        }
        s.go(next)?;
    };
    if !found.tell(false) {
        return Some(());
    }
    if index.is_empty() && !list.is_empty() {
        if let Some(at) = index_at.and_then(|at| base.checked_add(at)).filter(|at| *at < s.len) {
            s.go(at)?;
            if let Some((CUES, Some(n))) = s.element() {
                index = s.table(n).unwrap_or_default();
            }
        }
    }
    let tick = scale as f64 / 1e9;
    if !list.is_empty() {
        // A damaged stretch among the lines is no reason to skip the captions.
        let _ = mkv_lines(s, found, &mut list, &index, base, first_cluster, end, tick);
    }
    if let Some(v) = picture {
        closed::mkv(s, found, first_cluster, end, tick, &v)?;
    }
    Some(())
}

#[allow(clippy::too_many_arguments)]
fn mkv_lines<R: FnMut(Vec<Track>) -> bool>(s: &mut Stream, found: &mut Found<R>, list: &mut [Mkv], index: &[u8], base: u64, first_cluster: u64, end: u64, tick: f64) -> Option<()> {
    let seconds = |ticks: i64| ticks.max(0) as f64 * tick;
    let spots = spots(index, list);
    // mkvmerge and FFmpeg list every subtitle block, so the index alone is enough.
    if (0..list.len()).all(|i| spots.iter().any(|p| p.track == i)) {
        for p in spots {
            if !found.tell(false) {
                break;
            }
            let Some(at) = base.checked_add(p.cluster).filter(|at| *at < s.len) else { continue };
            s.go(at)?;
            let Some((CLUSTER, _)) = s.element() else { continue };
            let Some(at) = s.at.checked_add(p.inside).filter(|at| *at < s.len) else { continue };
            s.go(at)?;
            let (one, long) = match s.element() {
                Some((BLOCK_GROUP, Some(n))) => group(s, s.at.saturating_add(n), list),
                Some((SIMPLE_BLOCK, Some(n))) => (block(s, s.at.saturating_add(n), list), None),
                _ => continue,
            };
            if let Some((i, _, data)) = one {
                let long = long.or(p.long).map(|l| seconds(l as i64));
                put(found, &mut list[i], i, data, seconds(p.time as i64), long);
            }
        }
        return Some(());
    }
    let mut cluster = 0i64;
    s.go(first_cluster)?;
    while s.at < end {
        let Some((id, size)) = s.element() else { break };
        // A cluster is stepped into, which also copes with one of unknown size.
        if id == CLUSTER {
            if !found.tell(false) {
                break;
            }
            continue;
        }
        let Some(n) = size else { break };
        let Some(next) = s.at.checked_add(n) else { break };
        let (one, long) = match id {
            TIMESTAMP if n <= 8 => {
                cluster = num(&s.take(n as usize)?).min(i64::MAX as u64) as i64;
                (None, None)
            }
            SIMPLE_BLOCK => (block(s, next, list), None),
            BLOCK_GROUP => group(s, next, list),
            _ => (None, None),
        };
        if let Some((i, relative, data)) = one {
            let start = seconds(cluster.saturating_add(i64::from(relative)));
            put(found, &mut list[i], i, data, start, long.map(|l| seconds(l as i64)));
        }
        if s.go(next).is_none() {
            break;
        }
    }
    Some(())
}

// ---- MP4 and MOV ----

fn be16(b: &[u8], at: usize) -> usize {
    b.get(at..at + 2).map_or(0, |v| usize::from(u16::from_be_bytes([v[0], v[1]])))
}

fn be32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]))
}

fn be64(b: &[u8], at: usize) -> u64 {
    u64::from(be32(b, at)) << 32 | u64::from(be32(b, at + 4))
}

fn boxes(mut b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        if b.len() < 8 {
            return None;
        }
        let (size, head) = match be32(b, 0) {
            0 => (b.len() as u64, 8),
            1 => (be64(b, 8), 16),
            n => (u64::from(n), 8),
        };
        let size = usize::try_from(size).ok().filter(|s| *s >= head && *s <= b.len())?;
        let item = (&b[4..8], &b[head..size]);
        b = &b[size..];
        Some(item)
    })
}

fn child<'a>(b: &'a [u8], names: &[&[u8]]) -> Option<&'a [u8]> {
    names.iter().try_fold(b, |b, name| boxes(b).find(|x| x.0 == *name).map(|x| x.1))
}

struct Sample {
    at: u64,
    size: u32,
    start: u64,
    long: u32,
}

/// Where each sample lies and when it is shown, from the four sample tables.
fn samples(stbl: &[u8]) -> Vec<Sample> {
    let get = |name: &[u8]| child(stbl, &[name]).unwrap_or_default();
    let (sizes, times, runs) = (get(b"stsz"), get(b"stts"), get(b"stsc"));
    let (chunks, wide) = match get(b"stco") {
        b if !b.is_empty() => (b, 4),
        _ => (get(b"co64"), 8),
    };
    let same = be32(sizes, 4);
    let listed = if same == 0 { sizes.len().saturating_sub(12) / 4 } else { MOST_SAMPLES };
    let count = (be32(sizes, 8) as usize).min(listed).min(MOST_SAMPLES);
    let chunk_count = (be32(chunks, 4) as usize).min(chunks.len().saturating_sub(8) / wide);
    let run_count = runs.len().saturating_sub(8) / 12;
    let time_count = times.len().saturating_sub(8) / 8;
    let mut out = Vec::new();
    let (mut run, mut entry, mut left, mut long, mut time) = (0, 0, 0u32, 0u32, 0u64);
    for chunk in 0..chunk_count {
        while run + 1 < run_count && be32(runs, 8 + 12 * (run + 1)) as usize <= chunk + 1 {
            run += 1;
        }
        let mut at = if wide == 4 { u64::from(be32(chunks, 8 + 4 * chunk)) } else { be64(chunks, 8 + 8 * chunk) };
        for _ in 0..be32(runs, 12 + 12 * run) {
            if out.len() >= count {
                return out;
            }
            let size = if same == 0 { be32(sizes, 12 + 4 * out.len()) } else { same };
            while left == 0 && entry < time_count {
                (left, long) = (be32(times, 8 + 8 * entry), be32(times, 12 + 8 * entry));
                entry += 1;
            }
            out.push(Sample { at, size, start: time, long });
            at = at.saturating_add(u64::from(size));
            time = time.saturating_add(u64::from(long));
            left = left.saturating_sub(1);
        }
    }
    out
}

/// A descriptor of an "esds" box: its tag and body.
fn descriptor(b: &[u8]) -> Option<(u8, &[u8])> {
    let tag = *b.first()?;
    let (mut len, mut i) = (0usize, 1);
    loop {
        let x = *b.get(i)?;
        i += 1;
        len = len << 7 | usize::from(x & 0x7F);
        if x & 0x80 == 0 || i > 4 {
            break;
        }
    }
    Some((tag, b.get(i..(i + len).min(b.len()))?))
}

/// The sixteen colours of a DVD subtitle track kept in an MP4.
fn dvd_colours(esds: &[u8]) -> Option<[u32; 16]> {
    let (3, stream) = descriptor(esds.get(4..)?)? else { return None };
    let flags = *stream.get(2)?;
    let mut at = 3 + if flags & 0x80 != 0 { 2 } else { 0 };
    if flags & 0x40 != 0 {
        at += 1 + usize::from(*stream.get(at)?);
    }
    at += if flags & 0x20 != 0 { 2 } else { 0 };
    let (4, config) = descriptor(stream.get(at..)?)? else { return None };
    let (5, own) = descriptor(config.get(13..)?)? else { return None };
    let mut colours = [0; 16];
    for (slot, c) in colours.iter_mut().zip(own.get(..64)?.chunks_exact(4)) {
        let y = 1.164 * (f32::from(c[1]) - 16.0);
        let (cr, cb) = (f32::from(c[2]) - 128.0, f32::from(c[3]) - 128.0);
        let part = |v: f32| v.clamp(0.0, 255.0) as u32;
        *slot = part(y + 1.596 * cr) << 16 | part(y - 0.813 * cr - 0.391 * cb) << 8 | part(y + 2.018 * cb);
    }
    Some(colours)
}

/// A tx3g line: a length, the words, then boxes saying which letters are bold or slanted.
fn timed_text(d: &[u8]) -> Option<String> {
    let n = be16(d, 0);
    let raw = d.get(2..2 + n)?;
    let wide = |b: &[u8], big: bool| {
        let units: Vec<u16> = b.chunks_exact(2).map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&units)
    };
    let words = match raw {
        [0xFE, 0xFF, rest @ ..] => wide(rest, true),
        [0xFF, 0xFE, rest @ ..] => wide(rest, false),
        _ => String::from_utf8_lossy(raw).into_owned(),
    };
    let looks: Vec<(usize, usize, u8)> = child(d.get(2 + n..)?, &[b"styl"])
        .and_then(|b| b.get(2..))
        .map(|b| b.chunks_exact(12).take(64).map(|e| (be16(e, 0), be16(e, 2), e[6])).filter(|l| l.0 < l.1).collect())
        .unwrap_or_default();
    if looks.is_empty() {
        return Some(words);
    }
    let mut out = String::new();
    let mut letters = words.chars();
    for i in 0.. {
        let letter = letters.next();
        for l in &looks {
            for (bit, name) in [(4, "u"), (2, "i"), (1, "b")] {
                if l.2 & bit != 0 && l.1 == i {
                    out += &format!("</{name}>");
                }
                if l.2 & bit != 0 && l.0 == i {
                    out += &format!("<{name}>");
                }
            }
        }
        let Some(letter) = letter else { break };
        out.push(letter);
    }
    Some(out)
}

struct Mp4 {
    kind: [u8; 4],
    scale: f64,
    offset: f64,
    dvd: Option<Arc<Dvd>>,
}

fn mp4_track(trak: &[u8], video: &Path, movie_scale: u32, chapters: &[u32]) -> Option<(Mp4, Track, Vec<Sample>)> {
    let tkhd = child(trak, &[b"tkhd"])?;
    let wide = tkhd.first() == Some(&1);
    let number = be32(tkhd, if wide { 20 } else { 12 });
    let mdia = child(trak, &[b"mdia"])?;
    let mdhd = child(mdia, &[b"mdhd"])?;
    let long = mdhd.first() == Some(&1);
    let scale = be32(mdhd, if long { 20 } else { 12 });
    let handler = child(mdia, &[b"hdlr"])?.get(8..12)?;
    let stbl = child(mdia, &[b"minf", b"stbl"])?;
    let (kind, entry) = boxes(child(stbl, &[b"stsd"])?.get(8..)?).next()?;
    let kind: [u8; 4] = kind.try_into().ok()?;
    let pictures = &kind == b"mp4s" && matches!(handler, b"subp" | b"subt");
    // A track the video names as its chapter list is not subtitles.
    let worded = matches!(&kind, b"tx3g" | b"text" | b"wvtt" | b"stpp") && !chapters.contains(&number);
    if scale == 0 || !(worded || pictures) {
        return None;
    }
    let dvd = if pictures {
        let palette = dvd_colours(child(entry.get(8..)?, &[b"esds"])?)?;
        let side = |back: usize, usual| Some(be16(tkhd, tkhd.len().checked_sub(back)?) as u32).filter(|v| *v > 0).or(Some(usual));
        Some(Arc::new(Dvd { palette, width: side(8, 720)?, height: side(4, 576)? }))
    } else {
        None
    };
    let packed = be16(mdhd, if long { 32 } else { 20 }) as u16;
    // QuickTime files number their languages the old Macintosh way.
    const MAC: [&str; 34] = ["eng", "fre", "ger", "ita", "dut", "swe", "spa", "dan", "por", "nor", "heb", "jpn", "ara", "fin", "gre", "ice", "mlt", "tur", "hrv", "chi", "urd", "hin", "tha", "kor", "lit", "pol", "hun", "est", "lav", "", "fao", "per", "rus", "chi"];
    let mut lang: String = if (0x400..0x7FFF).contains(&packed) {
        [10, 5, 0].iter().map(|s| char::from(0x60 + (packed >> s & 31) as u8)).collect()
    } else {
        MAC.get(usize::from(packed)).copied().unwrap_or_default().to_owned()
    };
    if let Some(full) = child(mdia, &[b"elng"]).and_then(|b| b.get(4..)) {
        lang = text(full);
    }
    if lang == "und" {
        lang.clear();
    }
    // An empty edit at the start delays the whole track.
    let offset = child(trak, &[b"edts", b"elst"]).filter(|b| be32(b, 4) > 0).map_or(0.0, |b| {
        let (length, empty) = if b.first() == Some(&1) { (be64(b, 8), be64(b, 16) == u64::MAX) } else { (u64::from(be32(b, 8)), be32(b, 12) == u32::MAX) };
        if empty && movie_scale > 0 { length as f64 / f64::from(movie_scale) } else { 0.0 }
    });
    let title = child(trak, &[b"udta", b"name"]).map(text).unwrap_or_default();
    let enabled = tkhd.get(3).is_some_and(|f| f & 1 != 0);
    let found = track(video, u64::from(number), &lang, &title, false, enabled);
    Some((Mp4 { kind, scale: f64::from(scale), offset, dvd }, found, samples(stbl)))
}

fn mp4<R: FnMut(Vec<Track>) -> bool>(s: &mut Stream, found: &mut Found<R>, video: &Path) -> Option<()> {
    let moov = loop {
        let start = s.at;
        let head = s.take(8)?;
        let size = match be32(&head, 0) {
            0 => s.len - start,
            1 => be64(&s.take(8)?, 0),
            n => u64::from(n),
        };
        let end = start.checked_add(size).filter(|e| *e >= s.at && *e <= s.len)?;
        if &head[4..] == b"moov" {
            break s.table(end - s.at)?;
        }
        s.go(end)?;
    };
    let movie_scale = child(&moov, &[b"mvhd"]).map_or(0, |b| be32(b, if b.first() == Some(&1) { 20 } else { 12 }));
    let traks = || boxes(&moov).filter(|b| b.0 == b"trak").map(|b| b.1);
    let chapters: Vec<u32> = traks().filter_map(|t| child(t, &[b"tref", b"chap"])).flat_map(|c| c.chunks_exact(4).take(16).map(|v| be32(v, 0))).collect();
    let mut list = Vec::new();
    let mut all = Vec::new();
    for trak in traks() {
        let Some((info, t, samples)) = mp4_track(trak, video, movie_scale, &chapters) else { continue };
        if list.len() < MOST_TRACKS && all.len() + samples.len() <= MOST_SAMPLES {
            all.extend(samples.into_iter().map(|x| (x, list.len())));
            list.push(info);
            found.tracks.push(t);
        }
    }
    if !found.tell(false) {
        return Some(());
    }
    // In file order, so the disk head moves one way.
    all.sort_by_key(|x| x.0.at);
    for (sample, i) in all {
        if !found.tell(false) {
            break;
        }
        let size = sample.size as usize;
        if size <= 2 || size > BLOCK || sample.at.saturating_add(u64::from(sample.size)) > s.len {
            continue;
        }
        s.go(sample.at)?;
        let data = s.take(size)?;
        let m = &list[i];
        let start = m.offset + sample.start as f64 / m.scale;
        let end = start + f64::from(sample.long) / m.scale;
        let plain = |s: &str| markup(s, Pen::default(), &Script::default());
        match &m.kind {
            b"tx3g" | b"text" => {
                if let Some(words) = timed_text(&data) {
                    found.add(i, plain(&words), start, end);
                }
            }
            b"wvtt" => {
                let lines: Vec<String> = boxes(&data).filter(|b| b.0 == b"vttc").filter_map(|b| child(b.1, &[b"payl"])).map(text).collect();
                found.add(i, plain(&lines.join("\n")), start, end);
            }
            // Each sample is a whole document, timed from the start of the track.
            b"stpp" => {
                for cue in ttml(&String::from_utf8_lossy(&data)) {
                    let (from, to) = (cue.start + m.offset, cue.end + m.offset);
                    found.add(i, cue, from, to);
                }
            }
            _ => {
                let end = start + pictures::dvd_shown(&data).unwrap_or(end - start);
                let picture = Some(Arc::new(Packet { data, dvd: m.dvd.clone() }));
                found.add(i, Cue { picture, ..Default::default() }, start, end);
            }
        }
    }
    for t in &mut found.tracks {
        t.cues.sort_by(|a, b| a.start.total_cmp(&b.start));
        t.cues.dedup_by(|a, b| a.start == b.start && a.end == b.end && a.text == b.text && a.picture.is_none());
    }
    closed::mp4(s, found, &moov, movie_scale)
}

// ---- Transport streams (.ts, .m2ts) ----

/// One subtitle stream of a transport stream.
struct Pgs {
    pid: usize,
    /// Where its lines go in the list of tracks.
    slot: usize,
    dvb: bool,
    /// A teletext stream and how many subtitle pages it carries.
    teletext: Option<(Teletext, usize)>,
    pes: Vec<u8>,
    set: Vec<u8>,
    start: f64,
    bluray: Bluray,
    broadcast: Broadcast,
}

/// Seconds from the first picture's stamp. The 33-bit clock may wrap round.
fn since(stamp: u64, base: u64) -> f64 {
    let ticks = stamp.wrapping_sub(base) & 0x1_FFFF_FFFF;
    if ticks > 0xFFFF_FFFF {
        0.0
    } else {
        ticks as f64 / 90_000.0
    }
}

/// The captions in the front of one picture, when it has them.
fn captioned<R: FnMut(Vec<Track>) -> bool>(found: &mut Found<R>, coding: Picture, pes: &[u8], base: u64) -> bool {
    let Some(time) = stamp(pes) else { return false };
    let block = coding.scan(pes.get(9 + usize::from(pes[8])..).unwrap_or_default());
    if block.is_empty() {
        return false;
    }
    found.captions.data(since(time, base), &block);
    true
}

/// The 90 kHz time stamp of a PES header, when it has one.
fn stamp(pes: &[u8]) -> Option<u64> {
    if !pes.starts_with(&[0, 0, 1]) || pes.get(7)? & 0x80 == 0 {
        return None;
    }
    let b = pes.get(9..14)?;
    let v = |i: usize| u64::from(b[i]);
    Some((v(0) >> 1 & 7) << 30 | v(1) << 22 | (v(2) >> 1) << 15 | v(3) << 7 | v(4) >> 1)
}

/// One finished packet of a subtitle stream: segments, with 0x80 closing a screen.
fn packet<R: FnMut(Vec<Track>) -> bool>(found: &mut Found<R>, t: &mut Pgs, base: u64) {
    let i = t.slot;
    let pes = std::mem::take(&mut t.pes);
    let Some(time) = stamp(&pes) else { return };
    let time = since(time, base);
    let end = match be16(&pes, 4) {
        0 => pes.len(),
        n => (6 + n).min(pes.len()),
    };
    let mut at = 9 + usize::from(pes[8]);
    if let Some((pages, count)) = &mut t.teletext {
        pages.feed(pes.get(at..end).unwrap_or_default(), time);
        return found.pages(i, *count, pages);
    }
    if t.dvb {
        let data = pes.get(at..end).unwrap_or_default();
        return found.broadcast(i, &mut t.broadcast, data.strip_prefix(&[0x20, 0]).unwrap_or(data), time);
    }
    while at + 3 <= end {
        let len = be16(&pes, at + 1);
        let Some(segment) = pes.get(at..at + 3 + len) else { break };
        if segment[0] == 0x16 {
            t.start = time;
            t.set.clear();
        }
        if t.set.len() < BLOCK {
            t.set.extend_from_slice(segment);
        }
        if segment[0] == 0x80 {
            found.screen(i, &mut t.bluray, &t.set, t.start);
            t.set.clear();
        }
        at += 3 + len;
    }
}

/// The picture stream, how it is coded, and the subtitle streams of a program map.
fn program(section: &[u8], video_path: &Path, found: &mut Vec<Track>) -> Option<(usize, Option<Picture>, Vec<Pgs>)> {
    if section.first() != Some(&2) {
        return None;
    }
    let end = 3 + (be16(section, 1) & 0x0FFF);
    if section.len() < end || end < 16 {
        return None;
    }
    let (mut video, mut coding, mut list) = (0, None, Vec::new());
    let mut at = 12 + (be16(section, 10) & 0x0FFF);
    while at + 5 <= end - 4 {
        let (kind, pid) = (section[at], be16(section, at + 1) & 0x1FFF);
        let len = be16(section, at + 3) & 0x0FFF;
        let mut more = section.get(at + 5..at + 5 + len).unwrap_or_default();
        if matches!(kind, 0x01 | 0x02 | 0x1B | 0x24 | 0xEA) && video == 0 {
            video = pid;
            coding = match kind {
                0x01 | 0x02 => Some(Picture::Mpeg2),
                0x1B => Some(Picture::H264),
                0x24 => Some(Picture::Hevc),
                _ => None,
            };
        } else if matches!(kind, 0x06 | 0x90) && list.len() < MOST_TRACKS {
            let (mut lang, mut dvb, mut pages) = (String::new(), false, Vec::new());
            while let [tag, n, rest @ ..] = more {
                let body = rest.get(..usize::from(*n)).unwrap_or_default();
                if matches!(*tag, 0x0A | 0x59) && body.len() >= 3 {
                    lang = text(&body[..3]);
                    dvb |= *tag == 0x59;
                }
                if matches!(*tag, 0x46 | 0x56) {
                    // Pages of types 2 and 5 are the subtitles; magazine 0 is the eighth.
                    for e in body.chunks_exact(5).filter(|e| matches!(e[3] >> 3, 2 | 5)).take(8) {
                        pages.push((text(&e[..3]), if e[3] & 7 == 0 { 8 } else { e[3] & 7 }, e[4]));
                    }
                }
                more = rest.get(usize::from(*n)..).unwrap_or_default();
            }
            let slot = found.len();
            let (mut teletext, mut dvb_stream) = (None, false);
            if !pages.is_empty() {
                let mut reader = Teletext::default();
                for (lang, magazine, number) in &pages {
                    reader.add(*magazine, *number, lang);
                    let mut t = track(video_path, found.len() as u64 + 1, lang, &format!("Teletext {magazine}{number:02x}"), false, false);
                    t.id = pid as u64 | u64::from(*magazine) << 16 | u64::from(*number) << 24;
                    found.push(t);
                }
                teletext = Some((reader, pages.len()));
            } else if kind == 0x90 || dvb {
                // A private stream holds subtitles only when its descriptor says so.
                let mut t = track(video_path, list.len() as u64 + 1, &lang, "", false, false);
                t.id = pid as u64;
                found.push(t);
                dvb_stream = kind == 0x06;
            } else {
                at += 5 + len;
                continue;
            }
            let (bluray, broadcast) = (Bluray::default(), Broadcast::default());
            list.push(Pgs { pid, slot, dvb: dvb_stream, teletext, pes: Vec::new(), set: Vec::new(), start: 0.0, bluray, broadcast });
        }
        at += 5 + len;
    }
    Some((video, coding, list))
}

fn transport<R: FnMut(Vec<Track>) -> bool>(s: &mut Stream, found: &mut Found<R>, video_path: &Path, size: usize, skip: usize) -> Option<()> {
    let (mut map_pid, mut section, mut video, mut base, mut list) = (None, Vec::new(), None, None, Vec::<Pgs>::new());
    // The front of the picture now arriving, for the captions tucked into it.
    let (mut coding, mut head, mut pictures, mut with_captions) = (None, Vec::new(), 0, false);
    loop {
        let n = ((s.len - s.at) / size as u64).min(2048) as usize * size;
        if n == 0 {
            break;
        }
        for raw in s.take(n)?.chunks_exact(size) {
            let p = &raw[skip..skip + 188];
            if p[0] != 0x47 || p[3] & 0x10 == 0 {
                continue;
            }
            let pid = be16(p, 1) & 0x1FFF;
            let starts = p[1] & 0x40 != 0;
            let at = if p[3] & 0x20 != 0 { 5 + usize::from(p[4]) } else { 4 };
            let Some(body) = p.get(at..).filter(|b| !b.is_empty()) else { continue };
            let pointed = || body.get(1 + usize::from(body[0])..).unwrap_or_default();
            if pid == 0 && starts && map_pid.is_none() {
                let pat = pointed();
                let end = (3 + (be16(pat, 1) & 0x0FFF)).min(pat.len()).saturating_sub(4);
                map_pid = pat.get(8..end).and_then(|e| e.chunks_exact(4).find(|e| be16(e, 0) != 0)).map(|e| be16(e, 2) & 0x1FFF);
            } else if Some(pid) == map_pid && video.is_none() {
                if starts {
                    section = pointed().to_vec();
                } else if !section.is_empty() && section.len() < 4096 {
                    section.extend_from_slice(body);
                }
                if let Some((picture, coded, tracks)) = program(&section, video_path, &mut found.tracks) {
                    (video, coding, list) = (Some(picture), coded, tracks);
                }
            } else if Some(pid) == video {
                if starts {
                    base = base.or_else(|| stamp(body));
                    if let Some(c) = coding {
                        with_captions |= captioned(found, c, &head, base.unwrap_or(0));
                        pictures += 1;
                        // Broadcasts that have captions send them with every picture.
                        if !with_captions && pictures > 600 {
                            coding = None;
                        }
                        head.clear();
                        head.extend_from_slice(body);
                    }
                } else if coding.is_some() && !head.is_empty() && head.len() < 4096 {
                    head.extend_from_slice(body);
                }
            } else if let Some(t) = list.iter_mut().find(|t| t.pid == pid) {
                if starts {
                    packet(found, t, base.unwrap_or(0));
                    t.pes = body.to_vec();
                } else if !t.pes.is_empty() && t.pes.len() < BLOCK {
                    t.pes.extend_from_slice(body);
                }
                let want = be16(&t.pes, 4);
                if want != 0 && t.pes.len() >= 6 + want {
                    packet(found, t, base.unwrap_or(0));
                }
            }
        }
        // Without subtitle streams or captions, or without a program map at all, there is nothing to do.
        if (video.is_some() && list.is_empty() && coding.is_none()) || (video.is_none() && s.at > 32 << 20) || !found.tell(false) {
            break;
        }
    }
    if let Some(c) = coding {
        captioned(found, c, &head, base.unwrap_or(0));
    }
    for t in &mut list {
        if let Some((pages, count)) = &mut t.teletext {
            pages.finish();
            found.pages(t.slot, *count, pages);
        }
    }
    Some(())
}

/// Reads the subtitle tracks of a video. `report` gets everything read so far, now and then
/// and once at the end; returning false stops the reading.
pub fn read(video: &Path, report: impl FnMut(Vec<Track>) -> bool) {
    let Ok(file) = File::open(video) else { return };
    let Ok(len) = file.metadata().map(|m| m.len()) else { return };
    let mut s = Stream { r: BufReader::with_capacity(1 << 16, file), at: 0, len };
    let Some(head) = s.take(len.min(400) as usize) else { return };
    if s.go(0).is_none() {
        return;
    }
    let mut found = Found { tracks: Vec::new(), video: video.to_path_buf(), captions: Captions::default(), report, next: Instant::now(), kept: 0, stopped: false };
    let packets = [(188, 0), (192, 4)].into_iter().find(|&(n, k)| (0..3).all(|i| head.get(k + i * n) == Some(&0x47)));
    // What was read before a damaged spot is still worth showing, so the result is not asked.
    let _ = if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        matroska(&mut s, &mut found, video)
    } else if matches!(head.get(4..8), Some(b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip")) {
        mp4(&mut s, &mut found, video)
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"AVI ") {
        avi::read(&mut s, &mut found, video)
    } else if let Some((size, skip)) = packets {
        transport(&mut s, &mut found, video, size, skip)
    } else {
        None
    };
    found.captions.finish();
    if !found.tracks.is_empty() || found.captions.channels().next().is_some() {
        found.tell(true);
    }
}

#[cfg(test)]
mod real_videos {
    /// What the reader makes of real files: `NEGAH_SUBS=folder cargo test real_videos -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads the videos in the folder NEGAH_SUBS names"]
    fn read_back() {
        let dir = std::env::var("NEGAH_SUBS").expect("NEGAH_SUBS");
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        files.sort();
        for f in files {
            let mut tracks = Vec::new();
            super::read(&f, |t| {
                tracks = t;
                true
            });
            println!("== {}: {} tracks", f.file_name().unwrap().to_string_lossy(), tracks.len());
            for t in tracks {
                println!("   {} [{}] n={}", t.name, t.lang, t.cues.len());
                for c in t.cues.iter().take(4) {
                    let pieces = c.picture.as_ref().map(|p| crate::pictures::decode(p).iter().map(|b| (b.x, b.y, b.w, b.h, b.px.chunks(4).filter(|p| p[3] != 0).count())).collect::<Vec<_>>());
                    println!("      {:.2}-{:.2} {:?} {:?}", c.start, c.end, c.text, pieces);
                }
            }
        }
    }
}

#[cfg(test)]
mod damage {
    use std::{path::PathBuf, sync::mpsc, time::Duration};

    /// Cut short, bytes flipped, lengths blown up: what a broken or hostile file looks like.
    fn hurt(data: &[u8], seed: &mut u64) -> Vec<u8> {
        let mut next = |n: usize| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            (*seed % n.max(1) as u64) as usize
        };
        let mut d = data.to_vec();
        if next(4) == 0 {
            d.truncate(next(d.len()));
        }
        for _ in 0..1 + next(12) {
            if d.is_empty() {
                break;
            }
            // Half of the damage lands near the start, where the tables are.
            let at = if next(2) == 0 { next(d.len().min(4096)) } else { next(d.len()) };
            match next(4) {
                0 => d[at] ^= 1 << next(8),
                1 => d[at] = next(256) as u8,
                2 => d.iter_mut().skip(at).take(4).for_each(|b| *b = 0xFF),
                _ => d.iter_mut().skip(at).take(4).for_each(|b| *b = 0),
            }
        }
        d
    }

    /// `NEGAH_SUBS=folder cargo test --release survives_damage -- --ignored --nocapture`.
    #[test]
    #[ignore = "damages the files in the folder NEGAH_SUBS names"]
    fn survives_damage() {
        let dir = PathBuf::from(std::env::var("NEGAH_SUBS").expect("NEGAH_SUBS"));
        let work = std::env::temp_dir().join("negah-damage");
        std::fs::create_dir_all(&work).unwrap();
        let mut samples: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_file())
            .map(|p| (p.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase(), std::fs::read(p).unwrap())).collect();
        for (ext, text) in [
            ("srt", "1\n00:00:01,000 --> 00:00:02,000\n<i>سلام</i> {\\an8}x\n"),
            ("vtt", "WEBVTT\n\n00:01.000 --> 00:02.000 line:0\n<c.red>a</c>\n"),
            ("ass", "[Script Info]\nPlayResX: 640\n[V4+ Styles]\nFormat: Name, Fontsize, PrimaryColour, Alignment\nStyle: D,20,&H00FFFFFF,2\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:01.00,0:00:02.00,D,{\\pos(1,2)\\c&HFF&}a\\Nb\n"),
            ("smi", "<SAMI><BODY><SYNC Start=1000><P Class=ENCC>a<br>b<SYNC Start=2000><P>&nbsp;</BODY></SAMI>"),
            ("ttml", "<tt><body><div><p begin=\"00:00:01.000\" end=\"00:00:02.000\">a<br/>b</p></div></body></tt>"),
            ("sbv", "0:00:01.000,0:00:02.000\na\n"),
            ("sub", "{25}{50}a|b\n"),
            ("mpl", "[10][20]a|/b\n"),
        ] {
            samples.push((ext.into(), text.as_bytes().to_vec()));
        }
        let (mut seed, mut runs, mut bad) = (0x9E37_79B9_7F4A_7C15u64, 0, Vec::new());
        for (n, (ext, data)) in samples.iter().enumerate() {
            let text = crate::captions::EXTS.contains(&ext.as_str());
            for round in 0..if text { 1000 } else { 400 } {
                let file = work.join(format!("case.{ext}"));
                std::fs::write(&file, hurt(data, &mut seed)).unwrap();
                let (done, wait) = mpsc::channel();
                let path = file.clone();
                let job = std::thread::spawn(move || {
                    if text {
                        let _ = crate::captions::load(&path, 0);
                    } else {
                        super::read(&path, |tracks| {
                            for c in tracks.iter().flat_map(|t| t.cues.iter()).take(20) {
                                c.picture.as_deref().map(crate::pictures::decode);
                            }
                            true
                        });
                    }
                    let _ = done.send(());
                });
                runs += 1;
                let hung = wait.recv_timeout(Duration::from_secs(5)) == Err(mpsc::RecvTimeoutError::Timeout);
                if hung || job.join().is_err() {
                    let keep = work.join(format!("bad-{n}-{round}.{ext}"));
                    std::fs::copy(&file, &keep).unwrap();
                    bad.push(format!("{} {}", if hung { "HANG" } else { "PANIC" }, keep.display()));
                    if bad.len() >= 10 {
                        panic!("{runs} runs, {bad:#?}");
                    }
                }
            }
        }
        println!("{runs} damaged files read");
        assert!(bad.is_empty(), "{bad:#?}");
    }
}
