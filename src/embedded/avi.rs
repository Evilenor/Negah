//! AVI: text subtitles packed whole into one chunk (GAB2), and DivX picture subtitles (XSUB).
use super::{track, Found, Stream, BLOCK, MOST_TRACKS};
use crate::{
    captions::{language, parse, text_of, Cue, Track},
    pictures::{Dvd, Packet},
};
use std::{path::Path, sync::Arc};

struct Sub {
    /// The stream's number, as its chunks are named, and where its lines go.
    number: usize,
    slot: usize,
    /// Set for XSUB: the video's frame, and in the first colour whether colours carry strength.
    picture: Option<Arc<Dvd>>,
}

fn le16(b: &[u8], at: usize) -> usize {
    b.get(at..at + 2).map_or(0, |v| usize::from(u16::from_le_bytes([v[0], v[1]])))
}

fn le32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
}

/// (name, body) of each chunk in a header list.
fn chunks(mut b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        if b.len() < 8 {
            return None;
        }
        let size = le32(b, 4) as usize;
        let end = size.saturating_add(8).min(b.len());
        let item = (&b[..4], &b[8..end]);
        b = b.get(end.saturating_add(size & 1)..).unwrap_or_default();
        Some(item)
    })
}

/// The subtitle streams of the header list.
fn header<R: FnMut(Vec<Track>) -> bool>(body: &[u8], video: &Path, found: &mut Found<R>) -> Vec<Sub> {
    let (mut frame, mut number, mut list) = ((0, 0), 0, Vec::new());
    for (name, chunk) in chunks(body) {
        if name == b"avih" {
            frame = (le32(chunk, 32), le32(chunk, 36));
        }
        if name != b"LIST" || chunk.get(..4) != Some(b"strl") {
            continue;
        }
        let part = |want: &[u8]| chunks(&chunk[4..]).find(|c| c.0 == want).map(|c| c.1).unwrap_or_default();
        let (kind, format) = (part(b"strh"), part(b"strf"));
        let coded = |b: Option<&[u8]>| b.map(|c| c.to_ascii_uppercase()).filter(|c| c == b"DXSB" || c == b"DXSA");
        let xsub = coded(format.get(16..20)).or_else(|| coded(kind.get(4..8)));
        if (xsub.is_some() || kind.get(..4) == Some(b"txts")) && list.len() < MOST_TRACKS {
            let title = String::from_utf8_lossy(part(b"strn")).trim_end_matches('\0').to_owned();
            let lang = title.split(|c: char| !c.is_alphabetic()).find(|w| language(w).is_some()).unwrap_or_default().to_owned();
            let picture = xsub.map(|c| {
                let mut palette = [0; 16];
                palette[0] = u32::from(c == b"DXSA");
                Arc::new(Dvd { palette, width: frame.0, height: frame.1 })
            });
            list.push(Sub { number, slot: found.tracks.len(), picture });
            // DivX writes "Subtitle - en-xx;02" to carry the language; it is not a name to show.
            let label = if title.starts_with("Subtitle - ") && title.contains(';') { "" } else { title.as_str() };
            found.tracks.push(track(video, number as u64 + 1, &lang, label, false, false));
        }
        number += 1;
    }
    list
}

/// "[00:01:02.500-00:01:04.000]": when an XSUB picture is on screen.
fn shown(d: &[u8]) -> Option<(f64, f64)> {
    let head = std::str::from_utf8(d.get(..27)?).ok()?;
    let time = |s: &str| {
        let mut total = 0.0;
        for part in s.split(':') {
            total = total * 60.0 + part.parse::<f64>().ok()?;
        }
        Some(total)
    };
    let (from, to) = head.strip_prefix('[')?.strip_suffix(']')?.split_once('-')?;
    Some((time(from)?, time(to)?))
}

/// A whole subtitle file behind a small header: its name, then its bytes.
fn gab2<R: FnMut(Vec<Track>) -> bool>(found: &mut Found<R>, slot: usize, d: &[u8]) {
    let mut at = 5;
    while at + 6 <= d.len() {
        let (code, len) = (le16(d, at), le32(d, at + 2) as usize);
        let Some(body) = d.get(at + 6..(at + 6).saturating_add(len).min(d.len())) else { break };
        if code == 4 {
            let lang = found.tracks[slot].lang.clone();
            for cue in parse(&text_of(body, 0, &lang)) {
                let (from, to) = (cue.start, cue.end);
                found.add(slot, cue, from, to);
            }
        }
        at = (at + 6).saturating_add(len);
    }
}

pub(super) fn read<R: FnMut(Vec<Track>) -> bool>(s: &mut Stream, found: &mut Found<R>, video: &Path) -> Option<()> {
    let mut list = Vec::new();
    while s.at + 8 <= s.len {
        let head = s.take(8)?;
        let n = u64::from(le32(&head, 4));
        let next = s.at + n + (n & 1);
        match &head[..4] {
            b"RIFF" | b"LIST" => match &s.take(4)?[..] {
                b"hdrl" => {
                    list = header(&s.table(n.saturating_sub(4))?, video, found);
                    if list.is_empty() || !found.tell(false) {
                        break;
                    }
                }
                // The lists that hold the picture and sound are stepped into.
                b"AVI " | b"AVIX" | b"movi" | b"rec " => continue,
                _ => {}
            },
            name => {
                let digit = |i: usize| name[i].checked_sub(b'0').filter(|d| *d < 10).map(usize::from);
                let number = digit(0).zip(digit(1)).map(|(a, b)| a * 10 + b);
                if let Some(sub) = list.iter().find(|x: &&Sub| Some(x.number) == number && n <= BLOCK as u64) {
                    let data = s.take(n as usize)?;
                    if data.starts_with(b"GAB2\0") {
                        gab2(found, sub.slot, &data);
                    } else if let (Some(dvd), Some((from, to))) = (&sub.picture, shown(&data)) {
                        let picture = Some(Arc::new(Packet { data, dvd: Some(dvd.clone()) }));
                        found.add(sub.slot, Cue { picture, ..Default::default() }, from, to);
                    }
                }
                if !found.tell(false) {
                    break;
                }
            }
        }
        if next >= s.len {
            break;
        }
        s.go(next)?;
    }
    Some(())
}
