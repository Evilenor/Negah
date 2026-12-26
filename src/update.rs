//! The only part of Negah that goes online, and only when someone presses "Check for
//! updates" and then, if they say yes, "Update now". The check is one HEAD request whose
//! redirect names the newest release; the update downloads that release and its signature.
//! No account, nothing about the person or their files. Windows' winhttp.dll is loaded
//! from System32 at that moment.
use crate::jobs;
use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicU32, Ordering},
};
use windows::{
    core::{s, w, PCWSTR},
    Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
};

pub const SOURCE: &str = "https://github.com/Evilenor/Negah";
pub const RELEASES: &str = "https://github.com/Evilenor/Negah/releases";
pub const ISSUES: &str = "https://github.com/Evilenor/Negah/issues/new/choose";
pub const WEBSITE: &str = "https://the-evilenor.vercel.app/";
pub const SUPPORT: &str = "https://the-evilenor.vercel.app/support";

/// How far the download has come, for the About card.
pub static PERCENT: AtomicU32 = AtomicU32::new(0);

/// GitHub answers this with the page of the newest published release.
pub const LATEST: &str = "/Evilenor/Negah/releases/latest";

#[derive(Clone, PartialEq, Debug)]
pub enum Check {
    /// Nobody has asked yet.
    Idle,
    Busy,
    Current,
    /// The version of a newer release, digits and dots only.
    Newer(String),
    /// Agreed to: the newer release is on its way.
    Downloading(String),
    /// In place, and in use after a restart.
    Installed(String),
    /// Why it could not be installed.
    NotInstalled(&'static str),
    Failed,
}

pub fn check() -> Check {
    check_at(LATEST, env!("CARGO_PKG_VERSION"))
}

pub fn check_at(path: &str, current: &str) -> Check {
    match unsafe { redirect(path) } {
        Some(location) => judge(&location, current),
        None => Check::Failed,
    }
}

/// "v2.1.0", "2.1" and the like as numbers. None for anything else.
fn numbers(tag: &str) -> Option<[u32; 3]> {
    let parts: Vec<&str> = tag.trim_start_matches(['v', 'V']).split('.').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut out = [0; 3];
    for (slot, part) in out.iter_mut().zip(parts) {
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    Some(out)
}

/// The address is the newest release's page, or the list of releases while there is none.
fn judge(location: &str, current: &str) -> Check {
    let path = location.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    if path.ends_with("/releases") {
        return Check::Current;
    }
    let Some((_, tag)) = path.rsplit_once("/releases/tag/") else { return Check::Failed };
    match (numbers(tag), numbers(current)) {
        (Some(new), Some(now)) if new > now => Check::Newer(tag.trim_start_matches(['v', 'V']).to_owned()),
        (Some(_), Some(_)) => Check::Current,
        _ => Check::Failed,
    }
}

type Handle = *mut c_void;

/// The few WinHTTP functions used, looked up when they are first needed.
struct Http {
    open: unsafe extern "system" fn(PCWSTR, u32, PCWSTR, PCWSTR, u32) -> Handle,
    connect: unsafe extern "system" fn(Handle, PCWSTR, u16, u32) -> Handle,
    request: unsafe extern "system" fn(Handle, PCWSTR, PCWSTR, PCWSTR, PCWSTR, *const PCWSTR, u32) -> Handle,
    option: unsafe extern "system" fn(Handle, u32, *const c_void, u32) -> i32,
    timeouts: unsafe extern "system" fn(Handle, i32, i32, i32, i32) -> i32,
    send: unsafe extern "system" fn(Handle, PCWSTR, u32, *const c_void, u32, u32, usize) -> i32,
    receive: unsafe extern "system" fn(Handle, *mut c_void) -> i32,
    query: unsafe extern "system" fn(Handle, u32, PCWSTR, *mut c_void, *mut u32, *mut u32) -> i32,
    read: unsafe extern "system" fn(Handle, *mut c_void, u32, *mut u32) -> i32,
    close: unsafe extern "system" fn(Handle) -> i32,
}

unsafe fn load() -> Option<Http> {
    let dll = LoadLibraryExW(w!("winhttp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
    macro_rules! get {
        ($name:literal) => {
            std::mem::transmute(GetProcAddress(dll, s!($name))?)
        };
    }
    Some(Http {
        open: get!("WinHttpOpen"),
        connect: get!("WinHttpConnect"),
        request: get!("WinHttpOpenRequest"),
        option: get!("WinHttpSetOption"),
        timeouts: get!("WinHttpSetTimeouts"),
        send: get!("WinHttpSendRequest"),
        receive: get!("WinHttpReceiveResponse"),
        query: get!("WinHttpQueryHeaders"),
        read: get!("WinHttpReadData"),
        close: get!("WinHttpCloseHandle"),
    })
}

struct Open<'a>(&'a Http, Handle);
impl Drop for Open<'_> {
    fn drop(&mut self) {
        if !self.1.is_null() {
            unsafe { (self.0.close)(self.1) };
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// A request to github.com over HTTPS, as [session, server, request].
unsafe fn ask<'a>(http: &'a Http, method: PCWSTR, path: &str) -> Option<[Open<'a>; 3]> {
    let none = PCWSTR::null();
    let agent = wide(concat!("Negah/", env!("CARGO_PKG_VERSION")));
    // 4: the proxy settings of this PC and this user.
    let session = Open(http, (http.open)(PCWSTR(agent.as_ptr()), 4, none, none, 0));
    if session.1.is_null() {
        return None;
    }
    (http.timeouts)(session.1, 8000, 8000, 8000, 8000);
    let server = Open(http, (http.connect)(session.1, w!("github.com"), 443, 0));
    if server.1.is_null() {
        return None;
    }
    let path = wide(path);
    // 0x800000: HTTPS.
    let request = Open(http, (http.request)(server.1, method, PCWSTR(path.as_ptr()), none, none, ptr::null(), 0x80_0000));
    (!request.1.is_null()).then_some([session, server, request])
}

unsafe fn send(http: &Http, request: Handle) -> bool {
    (http.send)(request, PCWSTR::null(), 0, ptr::null(), 0, 0, 0) != 0 && (http.receive)(request, ptr::null_mut()) != 0
}

/// A numeric header: 19 is the status code, 5 the content length.
unsafe fn number(http: &Http, request: Handle, which: u32) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    // 0x20000000: as a number.
    let ok = (http.query)(request, which | 0x2000_0000, PCWSTR::null(), &mut value as *mut u32 as *mut c_void, &mut size, ptr::null_mut());
    (ok != 0).then_some(value)
}

/// Where https://github.com<path> redirects to. None on any failure or other answer.
unsafe fn redirect(path: &str) -> Option<String> {
    let http = load()?;
    let [_session, _server, request] = ask(&http, w!("HEAD"), path)?;
    // Option 63, value 2: do not follow redirects, the address itself is the answer.
    let stay = 2u32;
    if (http.option)(request.1, 63, &stay as *const u32 as *const c_void, 4) == 0 || !send(&http, request.1) {
        return None;
    }
    if !matches!(number(&http, request.1, 19), Some(301 | 302)) {
        return None;
    }
    // 33: the Location header. The size is in bytes.
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    if (http.query)(request.1, 33, PCWSTR::null(), buf.as_mut_ptr() as *mut c_void, &mut size, ptr::null_mut()) == 0 {
        return None;
    }
    String::from_utf16(&buf[..(size as usize / 2).min(buf.len())]).ok()
}

/// A file of a release. GitHub hands these over from another of its addresses, which
/// WinHTTP follows and never down to plain HTTP. None when it fails, stops short or is
/// larger than `limit`. With a window, the percentage is reported to it.
unsafe fn download(path: &str, limit: usize, window: Option<isize>) -> Option<Vec<u8>> {
    let http = load()?;
    let [_session, _server, request] = ask(&http, w!("GET"), path)?;
    if !send(&http, request.1) || number(&http, request.1, 19) != Some(200) {
        return None;
    }
    let total = number(&http, request.1, 5).unwrap_or(0) as usize;
    if total > limit {
        return None;
    }
    let (mut body, mut chunk) = (Vec::with_capacity(total), vec![0u8; 64 << 10]);
    loop {
        let mut n = 0u32;
        if (http.read)(request.1, chunk.as_mut_ptr() as *mut c_void, chunk.len() as u32, &mut n) == 0 {
            return None;
        }
        if n == 0 {
            break;
        }
        body.extend_from_slice(chunk.get(..n as usize)?);
        if body.len() > limit {
            return None;
        }
        if let (Some(window), true) = (window, total > 0) {
            let percent = (body.len() * 100 / total).min(100) as u32;
            if PERCENT.swap(percent, Ordering::Relaxed) != percent {
                jobs::post(window);
            }
        }
    }
    (total == 0 || body.len() == total).then_some(body)
}

/// The zip of release `version` and its signature. Only after the person has said yes.
pub fn fetch(version: &str, window: isize) -> Option<(Vec<u8>, Vec<u8>)> {
    // Digits and dots only: nothing else goes into an address.
    numbers(version)?;
    PERCENT.store(0, Ordering::Relaxed);
    let zip = format!("/Evilenor/Negah/releases/download/v{version}/Negah-{version}-windows-x64.zip");
    unsafe {
        let signature = download(&format!("{zip}.sig"), 64, None)?;
        Some((download(&zip, 100 << 20, Some(window))?, signature))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_redirect_names_the_newest_release() {
        let at = |tag: &str| format!("{RELEASES}/tag/{tag}");
        assert_eq!(judge(&at("v2.0.0"), "2.0.0"), Check::Current);
        assert_eq!(judge(&at("v2.0.1"), "2.0.0"), Check::Newer("2.0.1".into()));
        assert_eq!(judge(&at("v10.0.0"), "9.9.9"), Check::Newer("10.0.0".into()));
        assert_eq!(judge(&at("v1.9.0"), "2.0.0"), Check::Current);
        assert_eq!(judge(RELEASES, "2.0.0"), Check::Current);
        assert_eq!(judge(&at("nightly"), "2.0.0"), Check::Failed);
        assert_eq!(judge("https://example.com/login", "2.0.0"), Check::Failed);
    }

    /// Goes online: run by hand with `cargo test -- --ignored the_live_check`.
    #[test]
    #[ignore]
    fn the_live_check_reads_a_public_release() {
        assert!(matches!(check_at("/Evilenor/LiteDocs/releases/latest", "0.0.0"), Check::Newer(_)));
    }
}
