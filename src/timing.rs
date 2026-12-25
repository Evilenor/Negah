//! How many frames an animation has and how long each one stays, read from the file's own
//! structure without decoding a single picture, so the position bar is right from the start.
use crate::decode::shown_for;
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek},
    path::Path,
};

/// No real animation has more; a hostile one stops being counted here.
const MOST: usize = 1 << 18;

/// One delay in milliseconds for each frame of a GIF, APNG or animated WebP; empty for
/// anything else. A file cut short gives the frames that are there.
pub fn delays(path: &Path) -> Vec<u32> {
    let mut out = Vec::new();
    if let Ok(file) = File::open(path) {
        // Running out of file is how a damaged one ends: what was counted still stands.
        let _ = read(&mut BufReader::new(file), &mut out);
    }
    out
}

fn take<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn read<R: Read + Seek>(r: &mut BufReader<R>, out: &mut Vec<u32>) -> io::Result<()> {
    let head: [u8; 6] = take(r)?;
    match &head {
        b"GIF87a" | b"GIF89a" => gif(r, out),
        b"\x89PNG\r\n" => {
            r.seek_relative(2)?;
            png(r, out)
        }
        [b'R', b'I', b'F', b'F', ..] => {
            // The rest of the size, then the kind of RIFF file.
            let rest: [u8; 6] = take(r)?;
            if &rest[2..] == b"WEBP" {
                webp(r, out)
            } else {
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

fn gif<R: Read + Seek>(r: &mut BufReader<R>, out: &mut Vec<u32>) -> io::Result<()> {
    let screen: [u8; 7] = take(r)?;
    colours(r, screen[4])?;
    let mut delay = 0;
    while out.len() < MOST {
        match take::<1>(r)?[0] {
            0x21 => {
                if take::<1>(r)?[0] == 0xF9 {
                    // Size, flags, delay in hundredths of a second, clear colour.
                    let c: [u8; 5] = take(r)?;
                    delay = u16::from_le_bytes([c[2], c[3]]) as u32 * 10;
                }
                blocks(r)?;
            }
            0x2C => {
                let image: [u8; 9] = take(r)?;
                colours(r, image[8])?;
                r.seek_relative(1)?;
                blocks(r)?;
                out.push(shown_for(delay));
                delay = 0;
            }
            _ => break,
        }
    }
    Ok(())
}

fn colours<R: Read + Seek>(r: &mut BufReader<R>, flags: u8) -> io::Result<()> {
    if flags & 0x80 != 0 {
        r.seek_relative(3 << ((flags & 7) + 1))?;
    }
    Ok(())
}

fn blocks<R: Read + Seek>(r: &mut BufReader<R>) -> io::Result<()> {
    loop {
        match take::<1>(r)?[0] {
            0 => return Ok(()),
            n => r.seek_relative(n as i64)?,
        }
    }
}

fn png<R: Read + Seek>(r: &mut BufReader<R>, out: &mut Vec<u32>) -> io::Result<()> {
    while out.len() < MOST {
        let len = u32::from_be_bytes(take(r)?) as i64;
        let kind: [u8; 4] = take(r)?;
        if &kind == b"IEND" {
            break;
        }
        if &kind == b"fcTL" && len == 26 {
            let d: [u8; 26] = take(r)?;
            let num = u16::from_be_bytes([d[20], d[21]]) as u32;
            let den = match u16::from_be_bytes([d[22], d[23]]) as u32 {
                0 => 100,
                n => n,
            };
            out.push(shown_for((num * 1000 + den / 2) / den));
            r.seek_relative(4)?;
        } else {
            r.seek_relative(len + 4)?;
        }
    }
    Ok(())
}

fn webp<R: Read + Seek>(r: &mut BufReader<R>, out: &mut Vec<u32>) -> io::Result<()> {
    while out.len() < MOST {
        let kind: [u8; 4] = take(r)?;
        let len = u32::from_le_bytes(take(r)?) as i64;
        let mut used = 0;
        if &kind == b"ANMF" && len >= 16 {
            let h: [u8; 16] = take(r)?;
            out.push(shown_for(u32::from_le_bytes([h[12], h[13], h[14], 0])));
            used = 16;
        }
        r.seek_relative(len + (len & 1) - used)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn of(bytes: &[u8]) -> Vec<u32> {
        let mut out = Vec::new();
        let _ = read(&mut BufReader::new(Cursor::new(bytes)), &mut out);
        out
    }

    #[test]
    fn a_gif_is_counted_as_it_is_decoded() {
        use image::{codecs::gif::GifEncoder, Delay, Frame, RgbaImage};
        let mut bytes = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut bytes);
            for (n, ms) in [20u32, 40, 0, 500, 10].into_iter().enumerate() {
                let picture = RgbaImage::from_pixel(40, 30, image::Rgba([n as u8 * 50, 0, 0, 255]));
                enc.encode_frame(Frame::from_parts(picture, 0, 0, Delay::from_numer_denom_ms(ms, 1))).unwrap();
            }
        }
        assert_eq!(of(&bytes), [20, 40, 100, 500, 100]);
        let path = std::env::temp_dir().join(format!("negah-timing-{}.gif", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        let decoded: Vec<u32> = crate::decode::frames(&path).unwrap().frames.map(|f| f.delay).collect();
        assert_eq!(delays(&path), decoded);
        let _ = std::fs::remove_file(&path);
        // Cut short: only the frames that are whole.
        assert!((1..5).contains(&of(&bytes[..bytes.len() / 2]).len()));
    }

    #[test]
    fn png_and_webp_frames_are_counted() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        for (num, den) in [(1u16, 25u16), (50, 0)] {
            png.extend(26u32.to_be_bytes());
            png.extend(b"fcTL");
            png.extend([0; 20]);
            png.extend(num.to_be_bytes());
            png.extend(den.to_be_bytes());
            png.extend([0; 6]);
        }
        assert_eq!(of(&png), [40, 500]);
        let mut webp = b"RIFF\0\0\0\0WEBP".to_vec();
        for ms in [30u32, 70] {
            webp.extend(b"ANMF");
            webp.extend(17u32.to_le_bytes());
            webp.extend([0; 12]);
            webp.extend(&ms.to_le_bytes()[..3]);
            // Flags, one byte of picture and the padding to an even length.
            webp.extend([0, 0, 0]);
        }
        assert_eq!(of(&webp), [30, 70]);
        assert!(of(b"not a picture at all").is_empty());
    }
}
