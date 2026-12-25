//! What it takes to feed FFmpeg through a pipe and read its picture back.

/// A stretch of a file to send, or bytes to send in its place.
pub enum Piece {
    Copy(u64, u64),
    Bytes(Vec<u8>),
}

/// QuickTime and MP4 often keep their index at the end, which a pipe cannot seek to. This
/// lays the file out with the index first and moves the offsets it holds to match.
pub fn index_first(len: u64, mut read_at: impl FnMut(u64, &mut [u8]) -> bool) -> Vec<Piece> {
    let plain = vec![Piece::Copy(0, len)];
    let (mut at, mut first, mut media, mut index) = (0u64, 0u64, false, None);
    while len - at >= 8 {
        let mut h = [0u8; 16];
        if !read_at(at, &mut h[..8]) {
            break;
        }
        let mut size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        if size == 1 && read_at(at + 8, &mut h[8..]) {
            size = u64::from_be_bytes([h[8], h[9], h[10], h[11], h[12], h[13], h[14], h[15]]);
        } else if size == 0 {
            size = len - at;
        }
        if size < 8 || size > len - at {
            break;
        }
        match &h[4..8] {
            b"ftyp" if at == 0 => first = size,
            b"mdat" => media = true,
            b"moov" => {
                index = Some((at, size));
                break;
            }
            _ => {}
        }
        at += size;
    }
    // Already in front of the media, or too large to be a real index.
    let Some((at, size)) = index.filter(|&(_, size)| media && (16..=64 << 20).contains(&size)) else { return plain };
    let mut moov = vec![0u8; size as usize];
    if !read_at(at, &mut moov) {
        return plain;
    }
    let header = if moov[..4] == [0, 0, 0, 1] { 16 } else { 8 };
    if !shift(&mut moov[header..], first..at, size, 0) {
        return plain;
    }
    vec![Piece::Copy(0, first), Piece::Bytes(moov), Piece::Copy(first, at - first)]
}

/// Adds `by` to every chunk offset that points into `moved`.
fn shift(mut b: &mut [u8], moved: std::ops::Range<u64>, by: u64, depth: u32) -> bool {
    while b.len() >= 8 {
        let size = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
        if size < 8 || size > b.len() {
            return false;
        }
        let (one, rest) = std::mem::take(&mut b).split_at_mut(size);
        b = rest;
        let kind = [one[4], one[5], one[6], one[7]];
        match &kind {
            b"trak" | b"mdia" | b"minf" | b"stbl" if depth < 8 => {
                if !shift(&mut one[8..], moved.clone(), by, depth + 1) {
                    return false;
                }
            }
            b"stco" | b"co64" if one.len() >= 16 => {
                let width = if &kind == b"co64" { 8 } else { 4 };
                let count = u32::from_be_bytes([one[12], one[13], one[14], one[15]]) as usize;
                let Some(table) = count.checked_mul(width).and_then(|n| one[16..].get_mut(..n)) else { return false };
                for entry in table.chunks_exact_mut(width) {
                    let value = entry.iter().fold(0u64, |v, &x| (v << 8) | x as u64);
                    if moved.contains(&value) {
                        let new = value + by;
                        if width == 4 && new > u32::MAX as u64 {
                            return false;
                        }
                        entry.copy_from_slice(&new.to_be_bytes()[8 - width..]);
                    }
                }
            }
            _ => {}
        }
    }
    true
}

/// A 24-bit BMP, as FFmpeg writes it, to top-down BGRA.
pub fn bmp(d: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let word = |i: usize| d.get(i..i + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if d.get(..2)? != b"BM" || d.get(28..30)? != [24, 0] {
        return None;
    }
    let (from, w, h) = (word(10)? as usize, word(18)?, word(22)?);
    let (w, tall) = (usize::try_from(w).ok()?, h.unsigned_abs() as usize);
    if !(1..=4096).contains(&w) || !(1..=4096).contains(&tall) {
        return None;
    }
    let stride = (w * 3 + 3) & !3;
    let body = d.get(from..from.checked_add(stride * tall)?)?;
    let mut px = vec![255u8; w * tall * 4];
    for (y, row) in px.chunks_exact_mut(w * 4).enumerate() {
        // A positive height means the rows run bottom up.
        let line = &body[if h > 0 { tall - 1 - y } else { y } * stride..];
        for (p, s) in row.chunks_exact_mut(4).zip(line.chunks_exact(3)) {
            p[..3].copy_from_slice(s);
        }
    }
    Some((px, w as u32, tall as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8], body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat()
    }

    #[test]
    fn an_index_at_the_end_moves_to_the_front() {
        let ftyp = boxed(b"ftyp", b"qt  ");
        let mdat = boxed(b"mdat", b"PICTURE!");
        let data_at = (ftyp.len() + 8) as u32;
        let table = [&[0u8; 4][..], &1u32.to_be_bytes(), &data_at.to_be_bytes()].concat();
        let moov = boxed(b"moov", &boxed(b"trak", &boxed(b"mdia", &boxed(b"minf", &boxed(b"stbl", &boxed(b"stco", &table))))));
        let file = [ftyp.clone(), mdat, moov.clone()].concat();
        let pieces = index_first(file.len() as u64, |at, b| {
            file.get(at as usize..at as usize + b.len()).map(|s| b.copy_from_slice(s)).is_some()
        });
        let mut out = Vec::new();
        for p in pieces {
            match p {
                Piece::Copy(at, n) => out.extend_from_slice(&file[at as usize..(at + n) as usize]),
                Piece::Bytes(b) => out.extend(b),
            }
        }
        assert_eq!(&out[ftyp.len() + 4..ftyp.len() + 8], b"moov");
        let moved = u32::from_be_bytes(out[ftyp.len() + moov.len() - 4..ftyp.len() + moov.len()].try_into().unwrap()) as usize;
        assert_eq!(&out[moved..moved + 8], b"PICTURE!");
    }

    #[test]
    fn a_bottom_up_bitmap_is_turned_over() {
        let mut d = vec![0u8; 54];
        d[..2].copy_from_slice(b"BM");
        (d[10], d[18], d[22], d[28]) = (54, 1, 2, 24);
        d.extend([1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(bmp(&d), Some((vec![4, 5, 6, 255, 1, 2, 3, 255], 1, 2)));
        assert_eq!(bmp(&d[..50]), None);
    }
}
