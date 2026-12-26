//! Maximum privacy: nothing leaves Negah by accident. Every way of handing a picture or its
//! name to something else is refused, the window cannot be captured, Negah stays offline, and saved copies
//! carry no location, camera or date.
use crate::{app::Cmd, defaults, export};
use std::{cell::Cell, path::Path, sync::OnceLock};
use windows::Win32::{
    Foundation::{BOOL, HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_DISALLOW_PEEK, DWMWA_FORCE_ICONIC_REPRESENTATION},
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::*,
};

const SETTING: &str = "MaxPrivacy";

pub unsafe fn is_on() -> bool {
    defaults::get_u32(SETTING, 0) != 0
}

pub unsafe fn save(on: bool) {
    defaults::set_u32(SETTING, on as u32);
    // Other open Negah windows follow at once, not when they are next clicked.
    let _ = PostMessageW(HWND_BROADCAST, changed_message(), WPARAM(0), LPARAM(0));
}

/// The message that says the switch moved.
pub fn changed_message() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(windows::core::w!("Negah.PrivacyChanged")) })
}

thread_local!(static HIDE_NEW: Cell<bool> = const { Cell::new(false) });

/// Open and Save dialogs are windows of their own: each is hidden from capture as it appears.
pub unsafe fn watch_dialogs() {
    let _ = SetWindowsHookExW(WH_CBT, Some(on_window), None, GetCurrentThreadId());
}

unsafe extern "system" fn on_window(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HCBT_ACTIVATE as i32 && HIDE_NEW.get() {
        let _ = SetWindowDisplayAffinity(HWND(wp.0 as _), WDA_EXCLUDEFROMCAPTURE);
    }
    CallNextHookEx(None, code, wp, lp)
}

/// Printing, sharing, the clipboard, other programs, the network, and the screens others can see.
pub fn blocks(c: Cmd) -> bool {
    matches!(
        c,
        Cmd::Print | Cmd::Share | Cmd::Copy | Cmd::CopyPath | Cmd::ScanText | Cmd::Wallpaper
            | Cmd::LockScreen | Cmd::SetAs | Cmd::OpenWith | Cmd::Reveal | Cmd::CheckUpdate | Cmd::InstallUpdate
            // Uninstalling removes the settings, this switch among them.
            | Cmd::Unregister
    )
}

/// Keeps the window out of screenshots, recordings, screen sharing and taskbar previews.
/// False when Windows refused to hide it from capture.
pub unsafe fn shield(h: HWND, on: bool) -> bool {
    HIDE_NEW.set(on);
    let flag = BOOL::from(on);
    for attribute in [DWMWA_FORCE_ICONIC_REPRESENTATION, DWMWA_DISALLOW_PEEK] {
        let _ = DwmSetWindowAttribute(h, attribute, &flag as *const _ as _, 4);
    }
    SetWindowDisplayAffinity(h, if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE }).is_ok()
}

/// Kinds whose private details can be cut out without touching the pixels.
pub fn can_clean(ext: &str) -> bool {
    matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "webp" | "gif")
}

/// The same file without metadata or anything appended to it. None when it cannot be
/// done with certainty; the caller must then re-encode or give up, never copy.
pub fn clean(file: &[u8]) -> Option<Vec<u8>> {
    match file {
        [0xFF, 0xD8, ..] => jpeg(file),
        [0x89, b'P', b'N', b'G', ..] => png(file),
        [b'R', b'I', b'F', b'F', ..] => webp(file),
        [b'G', b'I', b'F', b'8', ..] => gif(file),
        _ => None,
    }
}

/// Writes `from` to `out` without its private details. False, and nothing written, when that
/// cannot be done. Only the bytes travel: NTFS streams such as the download address stay behind.
pub fn save_clean(from: &Path, out: &Path) -> bool {
    std::fs::read(from).ok().and_then(|b| clean(&b)).is_some_and(|b| export::write_file(out, &b))
}

/// The turn a camera recorded, from a TIFF block.
fn orientation(tiff: &[u8]) -> Option<u16> {
    let little = tiff.starts_with(b"II");
    let word = |at: usize| -> Option<u16> {
        let b: [u8; 2] = tiff.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let long = |at: usize| -> Option<usize> {
        let (a, b) = (word(at)? as usize, word(at + 2)? as usize);
        Some(if little { b << 16 | a } else { a << 16 | b })
    };
    let dir = long(4)?;
    (0..word(dir)? as usize).map(|i| dir + 2 + i * 12).find(|&at| word(at) == Some(0x0112)).and_then(|at| word(at + 8))
}

fn jpeg(f: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![0xFF, 0xD8];
    let mut turn = 1;
    let mut at = 2;
    loop {
        if *f.get(at)? != 0xFF {
            return None;
        }
        let mark = *f.get(at + 1)?;
        match mark {
            0xFF => at += 1,
            // Whatever follows the end (a second picture, a motion clip) is left behind.
            0xD9 => break,
            0x01 | 0xD0..=0xD7 => {
                out.extend_from_slice(&f[at..at + 2]);
                at += 2;
            }
            _ => {
                let len = u16::from_be_bytes([*f.get(at + 2)?, *f.get(at + 3)?]) as usize;
                let seg = f.get(at..at + 2 + len)?;
                let body = seg.get(4..)?;
                at += 2 + len;
                match mark {
                    // The JFIF header, without the thumbnail it may hold.
                    0xE0 if body.starts_with(b"JFIF\0") && body.len() >= 14 => {
                        out.extend_from_slice(&[0xFF, 0xE0, 0, 16]);
                        out.extend_from_slice(&body[..12]);
                        out.extend_from_slice(&[0, 0]);
                    }
                    0xE1 if body.starts_with(b"Exif\0\0") => turn = orientation(&body[6..]).unwrap_or(turn),
                    // Colour profile and Adobe's colour transform change how pixels look.
                    0xE2 if body.starts_with(b"ICC_PROFILE\0") => out.extend_from_slice(seg),
                    0xEE if body.starts_with(b"Adobe") => out.extend_from_slice(seg),
                    0xE0..=0xEF | 0xFE => {}
                    0xDA => {
                        out.extend_from_slice(seg);
                        // Picture data runs to the next marker that is not part of it.
                        let from = at;
                        while !(*f.get(at)? == 0xFF && !matches!(*f.get(at + 1)?, 0x00 | 0xD0..=0xD7)) {
                            at += 1;
                        }
                        out.extend_from_slice(&f[from..at]);
                    }
                    _ => out.extend_from_slice(seg),
                }
            }
        }
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    if (2..=8).contains(&turn) {
        let mut exif = vec![0xFF, 0xE1, 0, 34];
        exif.extend_from_slice(b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01");
        exif.extend_from_slice(&turn.to_be_bytes());
        exif.extend_from_slice(&[0; 6]);
        out.splice(2..2, exif);
    }
    Some(out)
}

/// Keeps the chunks that decide how the picture looks; text, dates and EXIF are dropped,
/// and so is anything after the end.
fn png(f: &[u8]) -> Option<Vec<u8>> {
    const KEEP: [&[u8; 4]; 15] = [
        b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"sBIT", b"cICP", b"pHYs",
        b"acTL", b"fcTL", b"fdAT",
    ];
    let mut out = f.get(..8)?.to_vec();
    let mut at = 8;
    loop {
        let len = u32::from_be_bytes(f.get(at..at + 4)?.try_into().ok()?) as usize;
        let chunk = f.get(at..at.checked_add(len)?.checked_add(12)?)?;
        let kind: &[u8; 4] = chunk[4..8].try_into().ok()?;
        // A turn recorded here cannot be kept without keeping EXIF: re-encode instead.
        if kind == b"eXIf" && orientation(&chunk[8..8 + len]).is_some_and(|t| t > 1) {
            return None;
        }
        if KEEP.contains(&kind) {
            out.extend_from_slice(chunk);
        }
        if kind == b"IEND" {
            return Some(out);
        }
        at += chunk.len();
    }
}

fn webp(f: &[u8]) -> Option<Vec<u8>> {
    if f.get(8..12)? != b"WEBP" {
        return None;
    }
    let end = (u32::from_le_bytes(f.get(4..8)?.try_into().ok()?) as usize).checked_add(8)?;
    let f = f.get(..end)?;
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    let mut at = 12;
    while at < f.len() {
        let len = u32::from_le_bytes(f.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        let body = f.get(at + 8..at.checked_add(8)?.checked_add(len)?)?;
        let kind = &f[at..at + 4];
        if kind == b"EXIF" && orientation(body.strip_prefix(b"Exif\0\0").unwrap_or(body)).is_some_and(|t| t > 1) {
            return None;
        }
        if matches!(kind, b"VP8 " | b"VP8L" | b"VP8X" | b"ANIM" | b"ANMF" | b"ALPH" | b"ICCP") {
            let from = out.len();
            out.extend_from_slice(&f[at..at + 8 + len]);
            // Chunks are padded to an even length.
            out.resize(out.len() + (len & 1), 0);
            if kind == b"VP8X" {
                // No EXIF and no XMP are announced any more.
                *out.get_mut(from + 8)? &= !0x0C;
            }
        }
        at += 8 + len + (len & 1);
    }
    let size = u32::try_from(out.len() - 8).ok()?;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Some(out)
}

/// Keeps frames, their timing and the loop count; comments and embedded data are dropped.
fn gif(f: &[u8]) -> Option<Vec<u8>> {
    let table = |flags: u8| if flags & 0x80 != 0 { 3 << ((flags & 7) + 1) } else { 0 };
    // Where a run of sub-blocks ends, past its closing zero.
    let skip = |mut at: usize| -> Option<usize> {
        while *f.get(at)? != 0 {
            at += *f.get(at)? as usize + 1;
        }
        Some(at + 1)
    };
    let mut at = 13 + table(*f.get(10)?);
    let mut out = f.get(..at)?.to_vec();
    loop {
        let from = at;
        let keep = match *f.get(at)? {
            0x3B => {
                out.push(0x3B);
                return Some(out);
            }
            0x2C => {
                at = skip(at + 10 + table(*f.get(at + 9)?) + 1)?;
                true
            }
            0x21 => {
                let label = *f.get(at + 1)?;
                let looping = label == 0xFF && matches!(f.get(at + 3..at + 14), Some(b"NETSCAPE2.0" | b"ANIMEXTS1.0"));
                at = skip(at + 2)?;
                label == 0xF9 || looping
            }
            _ => return None,
        };
        if keep {
            out.extend_from_slice(f.get(from..at)?);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, RgbImage};
    use std::io::Cursor;

    fn sample(format: ImageFormat) -> Vec<u8> {
        let img = RgbImage::from_fn(16, 8, |x, y| image::Rgb([(x * 16) as u8, (y * 32) as u8, 90]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    fn check(dirty: &[u8], original: &[u8]) -> Vec<u8> {
        let out = clean(dirty).expect("cleaned");
        assert!(!out.windows(6).any(|w| w == b"SECRET"), "private bytes survived");
        let pixels = |f: &[u8]| image::load_from_memory(f).unwrap().to_rgb8().into_raw();
        assert_eq!(pixels(&out), pixels(original), "pixels changed");
        out
    }

    #[test]
    fn jpeg_loses_everything_private_but_keeps_its_turn() {
        let original = sample(ImageFormat::Jpeg);
        let mut exif = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0".to_vec();
        exif.extend_from_slice(b"SECRET-GPS");
        let mut dirty = original[..2].to_vec();
        for (mark, body) in [(0xE1, exif.as_slice()), (0xFE, b"SECRET comment".as_slice()), (0xE1, b"http://ns.adobe.com/xap/1.0/\0SECRET")] {
            dirty.extend_from_slice(&[0xFF, mark]);
            dirty.extend_from_slice(&(body.len() as u16 + 2).to_be_bytes());
            dirty.extend_from_slice(body);
        }
        dirty.extend_from_slice(&original[2..]);
        dirty.extend_from_slice(b"SECRET trailing clip");
        let out = check(&dirty, &original);
        assert_eq!(orientation(&out[12..]), Some(6));
    }

    #[test]
    fn png_webp_and_gif_lose_text_and_trailing_data() {
        let original = sample(ImageFormat::Png);
        let mut dirty = original[..33].to_vec();
        dirty.extend_from_slice(b"\0\0\0\x0EtEXtAuthor\0SECRET!\0\0\0\0");
        dirty.extend_from_slice(&original[33..]);
        dirty.extend_from_slice(b"SECRET");
        check(&dirty, &original);

        let original = sample(ImageFormat::WebP);
        let mut dirty = original.clone();
        dirty.extend_from_slice(b"EXIF\x06\0\0\0SECRET");
        let size = dirty.len() as u32 - 8;
        dirty[4..8].copy_from_slice(&size.to_le_bytes());
        check(&dirty, &original);

        let original = sample(ImageFormat::Gif);
        let head = 13 + if original[10] & 0x80 != 0 { 3 << ((original[10] & 7) + 1) } else { 0 };
        let mut dirty = original[..head].to_vec();
        dirty.extend_from_slice(b"\x21\xFE\x06SECRET\0");
        dirty.extend_from_slice(&original[head..]);
        dirty.extend_from_slice(b"SECRET");
        check(&dirty, &original);
    }

    #[test]
    fn a_saved_copy_carries_no_text_or_download_address() {
        let dir = std::env::temp_dir().join(format!("negah-clean-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (from, out) = (dir.join("a.png"), dir.join("b.png"));
        let mut file = sample(ImageFormat::Png);
        file.extend_from_slice(b"SECRET");
        std::fs::write(&from, &file).unwrap();
        let stream = |p: &Path| format!("{}:Zone.Identifier", p.display());
        std::fs::write(stream(&from), b"HostUrl=https://SECRET.example").unwrap();
        assert!(save_clean(&from, &out));
        assert!(!std::fs::read(&out).unwrap().windows(6).any(|w| w == b"SECRET"));
        assert!(std::fs::read(stream(&out)).is_err(), "the download address came along");
        std::fs::write(&from, b"not a picture").unwrap();
        assert!(!save_clean(&from, &dir.join("c.png")) && !dir.join("c.png").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_way_out_is_blocked_and_local_work_is_not() {
        use Cmd::*;
        for c in [Print, Share, Copy, CopyPath, ScanText, Wallpaper, LockScreen, SetAs, OpenWith, Reveal, Unregister] {
            assert!(blocks(c));
        }
        for c in [Open, Next, Save, Delete, Rename, Edit, ResizeOpen, Info, Settings, Privacy, Close] {
            assert!(!blocks(c));
        }
    }

    #[test]
    fn damaged_files_are_refused_not_copied() {
        for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP, ImageFormat::Gif] {
            let file = sample(format);
            for cut in 0..file.len() {
                // Never a panic, whatever is missing.
                let _ = clean(&file[..cut]);
            }
            assert!(clean(&file[..file.len() / 2]).is_none(), "{format:?}");
        }
    }

    #[test]
    fn the_window_is_hidden_from_capture_and_shown_again() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            let h = CreateWindowExW(Default::default(), w!("STATIC"), w!(""), WS_OVERLAPPEDWINDOW, 0, 0, 100, 100, HWND::default(), None, None, None).unwrap();
            let affinity = || {
                let mut a = 0u32;
                GetWindowDisplayAffinity(h, &mut a).unwrap();
                a
            };
            assert!(shield(h, true));
            assert_eq!(affinity(), WDA_EXCLUDEFROMCAPTURE.0);
            assert!(shield(h, false));
            assert_eq!(affinity(), WDA_NONE.0);
            let _ = DestroyWindow(h);
        }
    }
}
