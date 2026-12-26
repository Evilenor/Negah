//! Where a video was left, so it can go on from there next time.
//!
//! Nothing kept here can name a file. An entry is a salted hash of the file's size and of
//! its first and last 64 KB, and a number of seconds: no name, path or date. The list is
//! encrypted for this Windows account (DPAPI), holds at most `KEPT` videos, newest first,
//! and is erased the moment the feature is turned off.
use crate::{defaults, install::sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{LocalFree, HLOCAL, WIN32_ERROR},
        Security::Cryptography::*,
        System::Registry::*,
    },
};

/// What tells one video from another, before it is salted.
pub type Print = [u8; 32];
type Key = [u8; 16];
const KEPT: usize = 200;
const PIECE: u64 = 64 * 1024;
const VERSION: u8 = 1;

pub fn enabled() -> bool {
    unsafe { defaults::get_u32("Resume", 1) != 0 }
}

/// Turning it off also erases what was remembered.
pub unsafe fn set_enabled(on: bool) {
    defaults::set_u32("Resume", on as u32);
    if !on {
        forget_all();
    }
}

/// Read from the file's content, so a renamed or moved video keeps its place.
pub fn print(path: &Path) -> Option<Print> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut data = len.to_le_bytes().to_vec();
    Read::by_ref(&mut f).take(PIECE).read_to_end(&mut data).ok()?;
    if len > PIECE {
        f.seek(SeekFrom::Start((len - PIECE).max(PIECE))).ok()?;
        f.take(PIECE).read_to_end(&mut data).ok()?;
    }
    sha256(&data)
}

/// The second worth remembering. None for a short video, one barely started and one as
/// good as finished.
pub fn worth(at: f64, length: f64) -> Option<u32> {
    if !(length >= 60.0) {
        return None;
    }
    let end = (length * 0.04).clamp(10.0, 240.0);
    (at >= 10.0 && at < length - end).then(|| at as u32)
}

struct List {
    salt: [u8; 16],
    seen: Vec<(Key, u32)>,
}

impl List {
    fn key(&self, print: &Print) -> Option<Key> {
        let mut data = self.salt.to_vec();
        data.extend_from_slice(print);
        sha256(&data)?[..16].try_into().ok()
    }

    /// Newest first. No second to keep drops the entry.
    fn put(&mut self, key: Key, at: Option<u32>) {
        self.seen.retain(|e| e.0 != key);
        if let Some(seconds) = at {
            self.seen.insert(0, (key, seconds));
            self.seen.truncate(KEPT);
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = vec![VERSION];
        out.extend_from_slice(&self.salt);
        for (key, seconds) in &self.seen {
            out.extend_from_slice(key);
            out.extend_from_slice(&seconds.to_le_bytes());
        }
        out
    }

    fn parse(b: &[u8]) -> Option<List> {
        if b.first() != Some(&VERSION) || b.len() < 17 {
            return None;
        }
        let seen = b[17..].chunks_exact(20).take(KEPT).filter_map(|c| Some((c[..16].try_into().ok()?, u32::from_le_bytes(c[16..].try_into().ok()?)))).collect();
        Some(List { salt: b[1..17].try_into().ok()?, seen })
    }
}

/// Encrypts, or with `open` decrypts, for the signed-in Windows account only.
unsafe fn seal(data: &[u8], open: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    if open {
        CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
    } else {
        CryptProtectData(&input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
    }
    let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
    let _ = LocalFree(HLOCAL(out.pbData as _));
    Some(bytes)
}

unsafe fn load() -> Option<List> {
    let mut size = 0u32;
    let key = w!("Software\\Negah");
    if RegGetValueW(HKEY_CURRENT_USER, key, w!("Places"), RRF_RT_REG_BINARY, None, None, Some(&mut size)) != WIN32_ERROR(0) {
        return None;
    }
    let mut buf = vec![0u8; size.min(1 << 20) as usize];
    if RegGetValueW(HKEY_CURRENT_USER, key, w!("Places"), RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as _), Some(&mut size)) != WIN32_ERROR(0) {
        return None;
    }
    buf.truncate(size as usize);
    List::parse(&seal(&buf, true)?)
}

unsafe fn fresh() -> Option<List> {
    let mut salt = [0u8; 16];
    BCryptGenRandom(None, &mut salt, BCRYPT_USE_SYSTEM_PREFERRED_RNG).is_ok().then(|| List { salt, seen: Vec::new() })
}

/// Where this video was left, a few seconds early so the scene can be picked up.
pub unsafe fn find(print: &Print) -> Option<f64> {
    if !enabled() {
        return None;
    }
    let list = load()?;
    let key = list.key(print)?;
    list.seen.iter().find(|e| e.0 == key).map(|e| e.1.saturating_sub(3) as f64)
}

pub unsafe fn keep(print: &Print, at: Option<u32>) {
    if !enabled() {
        return;
    }
    let Some(mut list) = load().or_else(|| fresh()) else { return };
    let Some(key) = list.key(print) else { return };
    let old = list.seen.iter().find(|e| e.0 == key).map(|e| e.1);
    if old == at {
        return;
    }
    list.put(key, at);
    if let Some(sealed) = seal(&list.bytes(), false) {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, w!("Software\\Negah"), w!("Places"), REG_BINARY.0, Some(sealed.as_ptr() as _), sealed.len() as u32);
    }
}

pub unsafe fn count() -> usize {
    load().map_or(0, |l| l.seen.len())
}

pub unsafe fn forget_all() {
    let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, w!("Software\\Negah"), w!("Places"));
}

/// The person's own list and choice, so that a test can put them back.
#[cfg(feature = "testhooks")]
pub unsafe fn snapshot() -> (u32, Option<Vec<u8>>) {
    let mut buf = vec![0u8; 1 << 16];
    let mut size = buf.len() as u32;
    let found = RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Negah"), w!("Places"), RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as _), Some(&mut size)) == WIN32_ERROR(0);
    buf.truncate(size as usize);
    (defaults::get_u32("Resume", 1), found.then_some(buf))
}

#[cfg(feature = "testhooks")]
pub unsafe fn restore((on, list): (u32, Option<Vec<u8>>)) {
    defaults::set_u32("Resume", on);
    match list {
        Some(b) => {
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, w!("Software\\Negah"), w!("Places"), REG_BINARY.0, Some(b.as_ptr() as _), b.len() as u32);
        }
        None => forget_all(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_video_left_in_the_middle_is_remembered() {
        assert_eq!(worth(30.0, 45.0), None);
        assert_eq!(worth(5.0, 3600.0), None);
        assert_eq!(worth(1800.0, 3600.0), Some(1800));
        assert_eq!(worth(3500.0, 3600.0), None);
        assert_eq!(worth(30.0, f64::NAN), None);
    }

    #[test]
    fn the_list_is_newest_first_bounded_and_survives_a_round_trip() {
        let mut list = List { salt: [7; 16], seen: Vec::new() };
        for i in 0..KEPT as u32 + 5 {
            list.put(list.key(&[i as u8; 32]).unwrap(), Some(i));
        }
        assert_eq!(list.seen.len(), KEPT);
        let back = List::parse(&list.bytes()).unwrap();
        assert_eq!(back.seen, list.seen);
        let first = back.seen[0].0;
        list.put(first, None);
        assert!(list.seen.iter().all(|e| e.0 != first));
        assert!(List::parse(b"junk").is_none());
    }

    #[test]
    fn what_is_stored_is_encrypted_and_names_nothing() {
        let plain = b"\x01 a list of places";
        let sealed = unsafe { seal(plain, false) }.unwrap();
        assert!(!sealed.windows(6).any(|w| w == b"places"));
        assert_eq!(unsafe { seal(&sealed, true) }.unwrap(), plain);
    }
}
