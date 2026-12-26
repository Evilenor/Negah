//! Checks a downloaded release against Negah's own signature and puts it in place.
//! Nothing here goes online.
use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{core::PCWSTR, Win32::Security::Cryptography::*};

/// The public half of the key releases are signed with, as tools/sign.ps1 wrote it. A
/// download that the private half did not sign is never installed, whoever published it.
const KEY: &[u8] = include_bytes!("../assets/update-key.pub");
const DLL: &str = "negah_thumbs.dll";
const NEW: &str = ".negah-new";
const OLD: &str = ".negah-old";
/// No file in a release comes near this.
const LARGEST: usize = 100 << 20;

/// Verifies first and only then looks inside. `exe` is the program to replace.
pub fn apply(zip: &[u8], signature: &[u8], version: &str, exe: &Path) -> Result<(), &'static str> {
    if !signed(KEY, zip, signature, version) {
        return Err("The download is not signed by Negah.");
    }
    let (Some(program), Some(dll)) = (entry(zip, "negah.exe"), entry(zip, DLL)) else {
        return Err("The download is incomplete.");
    };
    swap(&[(exe.to_path_buf(), program), (exe.with_file_name(DLL), dll)]).map_err(|_| "Negah's folder cannot be changed.")
}

pub fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    unsafe {
        let mut provider = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(&mut provider, BCRYPT_SHA256_ALGORITHM, PCWSTR::null(), Default::default()).ok().ok()?;
        let mut out = [0u8; 32];
        let done = BCryptHash(provider, None, data, &mut out);
        let _ = BCryptCloseAlgorithmProvider(provider, 0);
        done.is_ok().then_some(out)
    }
}

/// What is signed names the version too, so an old release cannot pass as a newer one.
fn statement(zip: &[u8], version: &str) -> Option<[u8; 32]> {
    let hex: String = sha256(zip)?.iter().map(|b| format!("{b:02x}")).collect();
    sha256(format!("Negah {version}\n{hex}\n").as_bytes())
}

/// ECDSA P-256 over that statement, checked by Windows itself.
fn signed(key: &[u8], zip: &[u8], signature: &[u8], version: &str) -> bool {
    let Some(digest) = statement(zip, version) else { return false };
    unsafe {
        let mut provider = BCRYPT_ALG_HANDLE::default();
        if BCryptOpenAlgorithmProvider(&mut provider, BCRYPT_ECDSA_P256_ALGORITHM, PCWSTR::null(), Default::default()).is_err() {
            return false;
        }
        let mut public = BCRYPT_KEY_HANDLE::default();
        let good = BCryptImportKeyPair(provider, BCRYPT_KEY_HANDLE::default(), BCRYPT_ECCPUBLIC_BLOB, &mut public, key, 0).is_ok()
            && BCryptVerifySignature(public, None, &digest, signature, BCRYPT_FLAGS(0)).is_ok();
        if !public.is_invalid() {
            let _ = BCryptDestroyKey(public);
        }
        let _ = BCryptCloseAlgorithmProvider(provider, 0);
        good
    }
}

/// One file out of the archive.
fn entry(zip: &[u8], name: &str) -> Option<Vec<u8>> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(zip.get(at..at + 2)?.try_into().ok()?) as usize);
    let u32_at = |at: usize| Some(u32::from_le_bytes(zip.get(at..at + 4)?.try_into().ok()?) as usize);
    let end = (0..=zip.len().checked_sub(22)?).rev().find(|&i| zip[i..].starts_with(b"PK\x05\x06"))?;
    let mut at = u32_at(end + 16)?;
    for _ in 0..u16_at(end + 10)? {
        if !zip.get(at..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let (name_len, extra, comment) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?);
        if zip.get(at + 46..at + 46 + name_len)? == name.as_bytes() {
            let (method, packed, size, local) = (u16_at(at + 10)?, u32_at(at + 20)?, u32_at(at + 24)?, u32_at(at + 42)?);
            let start = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
            let data = zip.get(start..start.checked_add(packed)?)?;
            if size > LARGEST {
                return None;
            }
            let out = match method {
                0 => data.to_vec(),
                8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, size).ok()?,
                _ => return None,
            };
            return (out.len() == size).then_some(out);
        }
        at += 46 + name_len + extra + comment;
    }
    None
}

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(end);
    name.into()
}

/// A running program cannot be overwritten in Windows, but it can be renamed. All new
/// files are written before anything moves, and a failed step puts everything back.
fn swap(files: &[(PathBuf, Vec<u8>)]) -> io::Result<()> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let clean = || files.iter().for_each(|(path, _)| drop(fs::remove_file(beside(path, NEW))));
    for (path, data) in files {
        if let Err(e) = fs::write(beside(path, NEW), data) {
            clean();
            return Err(e);
        }
    }
    let mut moved: Vec<(&Path, Option<PathBuf>)> = Vec::new();
    for (path, _) in files {
        let old = beside(path, &format!(".{stamp}{OLD}"));
        let had = path.exists();
        let step = if had { fs::rename(path, &old) } else { Ok(()) }.and_then(|()| {
            fs::rename(beside(path, NEW), path).inspect_err(|_| {
                if had {
                    let _ = fs::rename(&old, path);
                }
            })
        });
        if let Err(e) = step {
            for (path, old) in moved.iter().rev() {
                let _ = fs::remove_file(path);
                if let Some(old) = old {
                    let _ = fs::rename(old, path);
                }
            }
            clean();
            return Err(e);
        }
        moved.push((path, had.then_some(old)));
    }
    Ok(())
}

/// Removes what an earlier update moved aside. Anything still in use waits for next time.
pub fn sweep(exe: &Path) {
    let (Some(folder), Some(program)) = (exe.parent(), exe.file_name().and_then(OsStr::to_str)) else { return };
    let Ok(entries) = fs::read_dir(folder) else { return };
    let ours = [format!("{program}."), format!("{DLL}.")];
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.ends_with(OLD) && ours.iter().any(|start| name.starts_with(start.as_str())) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    /// A throwaway key: its public blob and a signature over `digest`.
    fn sign(digest: &[u8]) -> (Vec<u8>, Vec<u8>) {
        unsafe {
            let (mut provider, mut key) = (BCRYPT_ALG_HANDLE::default(), BCRYPT_KEY_HANDLE::default());
            BCryptOpenAlgorithmProvider(&mut provider, BCRYPT_ECDSA_P256_ALGORITHM, PCWSTR::null(), Default::default()).ok().unwrap();
            BCryptGenerateKeyPair(provider, &mut key, 256, 0).ok().unwrap();
            BCryptFinalizeKeyPair(key, 0).ok().unwrap();
            let (mut public, mut signature, mut n) = (vec![0u8; 72], vec![0u8; 64], 0u32);
            BCryptExportKey(key, BCRYPT_KEY_HANDLE::default(), BCRYPT_ECCPUBLIC_BLOB, Some(&mut public), &mut n, 0).ok().unwrap();
            BCryptSignHash(key, None, digest, Some(&mut signature), &mut n, BCRYPT_FLAGS(0)).ok().unwrap();
            let _ = BCryptDestroyKey(key);
            let _ = BCryptCloseAlgorithmProvider(provider, 0);
            (public, signature)
        }
    }

    #[test]
    fn only_the_signed_bytes_of_that_version_pass() {
        let zip = b"the release".to_vec();
        let (key, signature) = sign(&statement(&zip, "2.0.2").unwrap());
        assert!(signed(&key, &zip, &signature, "2.0.2"));
        assert!(!signed(&key, &zip, &signature, "2.0.3"));
        assert!(!signed(&key, b"the releasE", &signature, "2.0.2"));
        assert!(!signed(&key, &zip, &[0; 64], "2.0.2"));
        assert!(!signed(KEY, &zip, &signature, "2.0.2"));
        assert_eq!(apply(&zip, &signature, "2.0.2", Path::new("nowhere")), Err("The download is not signed by Negah."));
    }

    /// An archive of one file, stored or deflated.
    fn archive(name: &str, data: &[u8], method: u16) -> Vec<u8> {
        let packed = if method == 8 { miniz_oxide::deflate::compress_to_vec(data, 6) } else { data.to_vec() };
        let sizes = [(packed.len() as u32).to_le_bytes(), (data.len() as u32).to_le_bytes()].concat();
        let length = (name.len() as u16).to_le_bytes();
        let mut zip = [&b"PK\x03\x04"[..], &[0; 4], &method.to_le_bytes(), &[0; 8], &sizes, &length, &[0; 2], name.as_bytes(), &packed].concat();
        let central = zip.len() as u32;
        zip.extend([&b"PK\x01\x02"[..], &[0; 6], &method.to_le_bytes(), &[0; 8], &sizes, &length, &[0; 16], name.as_bytes()].concat());
        let size = zip.len() as u32 - central;
        zip.extend([&b"PK\x05\x06"[..], &[0; 4], &[1, 0, 1, 0], &size.to_le_bytes(), &central.to_le_bytes(), &[0; 2]].concat());
        zip
    }

    #[test]
    fn files_come_out_of_the_archive_whole() {
        let data = b"negah negah negah negah".repeat(40);
        for method in [0, 8] {
            let zip = archive("negah.exe", &data, method);
            assert_eq!(entry(&zip, "negah.exe").as_deref(), Some(&data[..]));
            assert_eq!(entry(&zip, DLL), None);
            assert_eq!(entry(&zip[..zip.len() - 30], "negah.exe"), None);
        }
    }

    #[test]
    fn a_failed_swap_changes_nothing() {
        let folder = std::env::temp_dir().join(format!("negah-swap-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (exe, dll) = (folder.join("negah.exe"), folder.join(DLL));
        fs::write(&exe, "old program").unwrap();
        fs::write(&dll, "old library").unwrap();
        let files = [(exe.clone(), b"new program".to_vec()), (dll.clone(), b"new library".to_vec())];
        // Held without delete sharing, the library cannot be moved.
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(&dll).unwrap();
        assert!(swap(&files).is_err());
        assert_eq!(fs::read_to_string(&exe).unwrap(), "old program");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        drop(held);
        swap(&files).unwrap();
        assert_eq!(fs::read_to_string(&exe).unwrap(), "new program");
        assert_eq!(fs::read_to_string(&dll).unwrap(), "new library");
        sweep(&exe);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        fs::remove_dir_all(folder).unwrap();
    }
}
