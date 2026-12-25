//! Looks at the first bytes and the container layout, so partial downloads are recognised
//! and files with a wrong or temporary name still play.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

#[derive(Debug, PartialEq)]
pub enum Health {
    Complete,
    /// The end is missing but what is there can be played.
    Partial,
    /// The index has not arrived: nothing can be played yet.
    Unplayable,
}

fn read_at(f: &mut File, at: u64, buf: &mut [u8]) -> bool {
    f.seek(SeekFrom::Start(at)).is_ok() && f.read_exact(buf).is_ok()
}

/// The real video container, whatever the file is called.
pub fn sniff(path: &Path) -> Option<&'static str> {
    let mut b = Vec::with_capacity(4096);
    File::open(path).ok()?.take(4096).read_to_end(&mut b).ok()?;
    let at = |i: usize, s: &[u8]| b.get(i..i + s.len()) == Some(s);
    Some(if at(4, b"ftyp") {
        // HEIC, AVIF and CR3 photos use the same box layout.
        let brand = b.get(8..12).unwrap_or_default();
        if [b"heic", b"heix", b"mif1", b"msf1", b"avif", b"avis", b"crx "].iter().any(|p| brand == &p[..]) {
            return None;
        }
        "mp4"
    } else if at(4, b"moov") || at(4, b"mdat") || at(4, b"wide") {
        "mov"
    } else if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) {
        if b.windows(4).any(|w| w == b"webm") { "webm" } else { "mkv" }
    } else if at(0, b"RIFF") && at(8, b"AVI ") {
        "avi"
    } else if at(0, &[0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11]) {
        "wmv"
    } else if at(0, &[0x47]) && at(188, &[0x47]) && at(376, &[0x47]) {
        "ts"
    } else if at(0, &[0, 0, 1, 0xBA]) {
        "mpg"
    } else if at(0, b"OggS") {
        "ogv"
    } else {
        return None;
    })
}

pub fn health(path: &Path, kind: &str) -> Health {
    let Ok(mut f) = File::open(path) else { return Health::Complete };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    match kind {
        "mp4" | "mov" | "m4v" | "3gp" | "3g2" => mp4(&mut f, len),
        "mkv" | "webm" => mkv(f, len),
        "avi" => {
            let mut b = [0u8; 8];
            if read_at(&mut f, 0, &mut b) && u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as u64 + 8 > len {
                Health::Partial
            } else {
                Health::Complete
            }
        }
        _ => Health::Complete,
    }
}

/// Walks the top-level boxes: `moov` is the index, and a box that runs past the end is cut.
fn mp4(f: &mut File, len: u64) -> Health {
    let (mut at, mut index, mut whole) = (0u64, false, true);
    while at < len {
        let mut h = [0u8; 8];
        if !read_at(f, at, &mut h) {
            whole = len - at < 16;
            break;
        }
        let mut size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        if size == 1 {
            let mut big = [0u8; 8];
            if read_at(f, at + 8, &mut big) {
                size = u64::from_be_bytes(big);
            }
        } else if size == 0 && h[4..] != [0; 4] {
            size = len - at;
        }
        // Zeros or a box that is longer than the file: not downloaded yet.
        if size < 8 || at.saturating_add(size) > len {
            whole = false;
            break;
        }
        index |= &h[4..] == b"moov";
        at += size;
    }
    match (index, whole) {
        (true, true) => Health::Complete,
        (true, false) => Health::Partial,
        (false, _) => Health::Unplayable,
    }
}

/// EBML variable-length number. Element IDs keep their length marker.
fn vint(b: &[u8], at: usize, id: bool) -> Option<(u64, usize)> {
    let first = *b.get(at)?;
    if first == 0 {
        return None;
    }
    let n = first.leading_zeros() as usize + 1;
    let mut v = if id { first as u64 } else { first as u64 & (0xFF >> n) };
    for i in 1..n {
        v = (v << 8) | *b.get(at + i)? as u64;
    }
    Some((v, n))
}

fn mkv(f: File, len: u64) -> Health {
    let mut b = Vec::new();
    let cut = f.take(4096).read_to_end(&mut b).ok().and_then(|_| {
        let (_, a) = vint(&b, 0, true)?;
        let (header, c) = vint(&b, a, false)?;
        let segment = a + c + usize::try_from(header).ok()?;
        let (id, d) = vint(&b, segment, true)?;
        let (size, e) = vint(&b, segment + d, false)?;
        // All ones means "length unknown" (live recordings).
        (id == 0x1853_8067 && size != (1u64 << (7 * e)) - 1).then(|| (segment + d + e) as u64 + size > len)
    });
    if cut == Some(true) { Health::Partial } else { Health::Complete }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, bytes: &[u8]) -> Health {
        let p = std::env::temp_dir().join(format!("negah-probe-{name}"));
        std::fs::write(&p, bytes).unwrap();
        let h = health(&p, "mp4");
        let _ = std::fs::remove_file(p);
        h
    }

    #[test]
    fn partial_mp4_is_recognised() {
        let ftyp = [&[0, 0, 0, 12][..], b"ftypisom"].concat();
        let moov = [&[0, 0, 0, 8][..], b"moov"].concat();
        let mdat = [&[0, 0, 0, 100][..], b"mdat", &[1; 20]].concat();
        assert_eq!(check("a", &[ftyp.clone(), moov.clone()].concat()), Health::Complete);
        assert_eq!(check("b", &[ftyp.clone(), moov.clone(), mdat.clone()].concat()), Health::Partial);
        assert_eq!(check("c", &[ftyp, mdat, moov].concat()), Health::Unplayable);
    }
}
