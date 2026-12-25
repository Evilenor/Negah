//! Shared by Negah and its Explorer preview handler: what a file really is, where FFmpeg
//! lives, and how to take a still out of a video.
use std::path::{Path, PathBuf};
use windows::{
    core::*,
    Win32::{Graphics::Imaging::*, Media::MediaFoundation::*},
};

/// The FFmpeg reader for a file that starts with these bytes. Anything unknown is refused,
/// so a playlist or a script wearing a video's name is never handed to FFmpeg.
#[allow(dead_code)] // the preview handler
pub fn demuxer(b: &[u8]) -> Option<&'static str> {
    let at = |i: usize, s: &[u8]| b.get(i..i + s.len()) == Some(s);
    let sync = |from: usize, step: usize| (0..4).all(|n| b.get(from + n * step) == Some(&0x47));
    Some(if [b"ftyp", b"moov", b"mdat", b"wide", b"free", b"skip", b"pnot"].iter().any(|t| at(4, &t[..])) {
        "mov"
    } else if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) {
        "matroska"
    } else if at(0, b"RIFF") && at(8, b"AVI ") {
        "avi"
    } else if at(0, &[0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11]) {
        "asf"
    } else if at(0, b"FLV\x01") {
        "flv"
    } else if at(0, b"OggS") {
        "ogg"
    } else if at(0, &[0, 0, 1, 0xBA]) {
        "mpeg"
    } else if at(0, &[0, 0, 1, 0xB3]) {
        "mpegvideo"
    } else if sync(0, 188) || sync(4, 192) {
        "mpegts"
    } else if at(0, b".RMF") {
        "rm"
    } else if at(0, &[0x06, 0x0E, 0x2B, 0x34, 0x02, 0x05, 0x01, 0x01]) {
        "mxf"
    } else if at(0, &[0x1F, 0x07, 0x00]) {
        "dv"
    } else if at(0, b"DKIF") {
        "ivf"
    } else {
        return None;
    })
}

/// FFmpeg decodes what Windows cannot. It is only taken from places the user set up:
/// a `codecs` folder beside Negah, or an installed copy. Never from PATH.
#[allow(dead_code)]
pub fn ffmpeg(beside: &Path) -> Option<PathBuf> {
    let under = |var: &str, rest: &str| std::env::var_os(var).map(|d| PathBuf::from(d).join(rest));
    [
        Some(beside.join(r"codecs\ffmpeg.exe")),
        under("LOCALAPPDATA", r"Microsoft\WinGet\Links\ffmpeg.exe"),
        under("ProgramFiles", r"ffmpeg\bin\ffmpeg.exe"),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_file())
}

/// Media Foundation starts on first use, and without its network (sockets) part.
pub fn startup() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| unsafe {
        let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
    });
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// A reader that hands out the video as BGRA, and the rotation the camera recorded.
pub unsafe fn reader(stream: &IMFByteStream) -> Option<(IMFSourceReader, u32)> {
    let mut attrs = None;
    MFCreateAttributes(&mut attrs, 1).ok()?;
    let attrs = attrs?;
    attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).ok()?;
    let reader = MFCreateSourceReaderFromByteStream(stream, &attrs).ok()?;
    reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).ok()?;
    reader.SetStreamSelection(VIDEO, true).ok()?;
    let turn = reader.GetNativeMediaType(VIDEO, 0).ok()?.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0);
    let wanted = MFCreateMediaType().ok()?;
    wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).ok()?;
    wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).ok()?;
    reader.SetCurrentMediaType(VIDEO, None, &wanted).ok()?;
    Some((reader, turn))
}

/// Explorer takes only the pixels; the player also wants the size on screen.
#[allow(dead_code)]
pub struct Still {
    pub px: Vec<u8>,
    pub w: u32,
    pub h: u32,
    /// The size the video is shown at, before scaling down.
    pub full_w: u32,
    pub full_h: u32,
}

/// The next picture from the reader, upright and no larger than `side`.
pub unsafe fn still(reader: &IMFSourceReader, turn: u32, wic: &IWICImagingFactory, side: u32) -> Option<Still> {
    let mut sample = None;
    for _ in 0..16 {
        let mut flags = 0u32;
        reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample)).ok()?;
        if sample.is_some() || flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0 {
            break;
        }
    }
    let sample: IMFSample = sample?;
    // The type can change while decoding, so it is read after the sample.
    let kind = reader.GetCurrentMediaType(VIDEO).ok()?;
    let size = kind.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
    let (fw, fh) = ((size >> 32) as usize, size as u32 as usize);
    // Coded frames are padded to whole blocks; the aperture is the part to show.
    let (mut x, mut y, mut w, mut h) = (0usize, 0usize, fw, fh);
    let mut area = [0u8; 16];
    if kind.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None).is_ok() {
        let i32_at = |i: usize| i32::from_le_bytes([area[i], area[i + 1], area[i + 2], area[i + 3]]).max(0) as usize;
        x = i16::from_le_bytes([area[2], area[3]]).max(0) as usize;
        y = i16::from_le_bytes([area[6], area[7]]).max(0) as usize;
        (w, h) = (i32_at(8), i32_at(12));
    }
    if w == 0 || h == 0 || x + w > fw || y + h > fh || fw.max(fh) > 16384 {
        return None;
    }
    let buffer: IMF2DBuffer = sample.ConvertToContiguousBuffer().ok()?.cast().ok()?;
    let (mut row0, mut pitch) = (std::ptr::null_mut(), 0i32);
    buffer.Lock2D(&mut row0, &mut pitch).ok()?;
    let mut px = vec![0u8; w * h * 4];
    for (i, row) in px.chunks_exact_mut(w * 4).enumerate() {
        let from = row0.offset((y + i) as isize * pitch as isize + x as isize * 4);
        std::ptr::copy_nonoverlapping(from, row.as_mut_ptr(), w * 4);
        row.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    }
    let _ = buffer.Unlock2D();

    // Shape on screen: pixel aspect first, then the rotation phones record.
    let par = kind.GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO).unwrap_or((1 << 32) | 1);
    let (pn, pd) = ((par >> 32).max(1), (par & 0xFFFF_FFFF).max(1));
    let (shown_w, shown_h) = (((w as u64 * pn / pd) as u32).clamp(1, 32768), h as u32);
    let (mut w, mut h) = (w as u32, h as u32);
    if shown_w.max(shown_h) > side || shown_w != w {
        let s = (side as f32 / shown_w.max(shown_h) as f32).min(1.0);
        let (sw, sh) = (((shown_w as f32 * s) as u32).max(1), ((shown_h as f32 * s) as u32).max(1));
        let bmp = wic.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppPBGRA, w * 4, &px).ok()?;
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler.Initialize(&bmp, sw, sh, WICBitmapInterpolationModeFant).ok()?;
        let mut small = vec![0u8; sw as usize * sh as usize * 4];
        scaler.CopyPixels(std::ptr::null(), sw * 4, &mut small).ok()?;
        (px, w, h) = (small, sw, sh);
    }
    let (mut full_w, mut full_h) = (shown_w, shown_h);
    if turn % 180 == 90 || turn == 180 {
        let (rw, rh) = if turn == 180 { (w, h) } else { (h, w) };
        let mut out = vec![0u8; px.len()];
        for (i, p) in out.chunks_exact_mut(4).enumerate() {
            let (ox, oy) = (i as u32 % rw, i as u32 / rw);
            let (sx, sy) = match turn {
                90 => (w - 1 - oy, ox),
                180 => (w - 1 - ox, h - 1 - oy),
                _ => (oy, h - 1 - ox),
            };
            let at = (sy * w + sx) as usize * 4;
            p.copy_from_slice(&px[at..at + 4]);
        }
        (px, w, h) = (out, rw, rh);
        if turn != 180 {
            std::mem::swap(&mut full_w, &mut full_h);
        }
    }
    Some(Still { px, w, h, full_w, full_h })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_video_containers_reach_ffmpeg() {
        assert_eq!(demuxer(b"\0\0\0\x18ftypqt  "), Some("mov"));
        assert_eq!(demuxer(b"FLV\x01\x05"), Some("flv"));
        for bad in [&b"#EXTM3U\nfile:///c:/secret"[..], b"ffconcat version 1.0", b"export const x = 1;", b""] {
            assert_eq!(demuxer(bad), None);
        }
    }
}
