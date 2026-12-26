//! Windows shell integration: dialogs, file operations, clipboard, wallpaper, EXIF.
use crate::{
    decode::{self, wide, Image},
    export::{self, Format},
    mru,
};
use std::{
    path::{Path, PathBuf},
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Imaging::*,
        System::{
            Com::{CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER},
            DataExchange::*,
            Memory::*,
            Ole::{IDropTarget, DROPEFFECT_COPY},
            SystemInformation::GetSystemDirectoryW,
            SystemServices::MODIFIERKEYS_FLAGS,
            Threading::{GetCurrentProcessId, GetCurrentThreadId},
        },
        UI::{Controls::Dialogs::*, Shell::*, WindowsAndMessaging::*},
    },
};

fn filter_string(groups: &[(&str, Vec<&str>)]) -> Vec<u16> {
    let mut s = String::new();
    for (name, exts) in groups {
        let pattern: Vec<String> = exts.iter().map(|e| format!("*.{e}")).collect();
        s.push_str(&format!("{name}\0{}\0", pattern.join(";")));
    }
    s.push('\0');
    s.encode_utf16().collect()
}

/// `current` is the picture on screen: the dialog starts in its folder, held only in memory.
pub unsafe fn open_file_dialog(hwnd: HWND, current: Option<&Path>) -> Option<PathBuf> {
    let picked = ask_open(hwnd, current.and_then(Path::parent), "");
    mru::forget_folder();
    picked
}

/// A subtitle file for the video on screen. Like every pick here, forgotten at once.
pub unsafe fn open_subtitle_dialog(hwnd: HWND, current: Option<&Path>) -> Option<PathBuf> {
    pick_file(hwnd, current.and_then(Path::parent), ("Subtitles", crate::captions::EXTS.to_vec()))
}

/// A font file of the person's own, for subtitles.
pub unsafe fn open_font_dialog(hwnd: HWND) -> Option<PathBuf> {
    pick_file(hwnd, None, ("Fonts", vec!["ttf", "otf", "ttc", "otc"]))
}

unsafe fn pick_file(hwnd: HWND, folder: Option<&Path>, kind: (&str, Vec<&str>)) -> Option<PathBuf> {
    let folder = folder.map(wide);
    let filter = filter_string(&[kind]);
    let mut buf = vec![0u16; 32768];
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrInitialDir: folder.as_ref().map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr())),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_DONTADDTORECENT | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    let picked = GetOpenFileNameW(&mut ofn).as_bool().then(|| from_wide(&buf));
    mru::forget_folder();
    picked
}

unsafe fn ask_open(hwnd: HWND, folder: Option<&Path>, prefill: &str) -> Option<PathBuf> {
    let folder = folder.map(wide);
    let filter = filter_string(&[
        ("Photos and videos", decode::IMAGE.iter().chain(decode::VIDEO).copied().collect()),
        ("Photos", decode::IMAGE.to_vec()),
        ("Videos", decode::VIDEO.to_vec()),
    ]);
    let mut buf = vec![0u16; 32768];
    for (i, c) in prefill.encode_utf16().take(buf.len() - 1).enumerate() {
        buf[i] = c;
    }
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrInitialDir: folder.as_ref().map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr())),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_DONTADDTORECENT | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    GetOpenFileNameW(&mut ofn).as_bool().then(|| from_wide(&buf))
}

/// `choices` are (label, extension); the first is selected.
pub unsafe fn save_file_dialog(hwnd: HWND, current: Option<&Path>, suggested: &str, choices: &[(String, String)]) -> Option<PathBuf> {
    let folder = current.and_then(Path::parent).map(wide);
    let filter = filter_string(&choices.iter().map(|(name, ext)| (name.as_str(), vec![ext.as_str()])).collect::<Vec<_>>());
    let default: Vec<u16> = choices.first().map_or("png", |c| &c.1).encode_utf16().chain([0]).collect();
    let mut buf = vec![0u16; 32768];
    for (i, c) in suggested.encode_utf16().take(buf.len() - 1).enumerate() {
        buf[i] = c;
    }
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrDefExt: PCWSTR(default.as_ptr()),
        lpstrInitialDir: folder.as_ref().map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr())),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_DONTADDTORECENT | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    let picked = GetSaveFileNameW(&mut ofn).as_bool().then(|| from_wide(&buf));
    mru::forget_folder();
    picked
}

fn from_wide(buf: &[u16]) -> PathBuf {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    PathBuf::from(String::from_utf16_lossy(&buf[..end]))
}

pub unsafe fn recycle(hwnd: HWND, path: &Path) {
    let mut from: Vec<u16> = wide(path).as_wide().to_vec();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW {
        hwnd,
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_WANTNUKEWARNING.0) as u16,
        ..Default::default()
    };
    let _ = SHFileOperationW(&mut op);
}

/// Marks what is being copied so it stays out of Clipboard History and cloud sync.
unsafe fn keep_off_history() {
    for name in [w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard"), w!("ExcludeClipboardContentFromMonitorProcessing")] {
        let format = RegisterClipboardFormatW(name);
        if let Ok(zero) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 4) {
            let _ = SetClipboardData(format, HANDLE(zero.0));
        }
    }
}

pub unsafe fn copy_text(hwnd: HWND, text: &str) {
    if OpenClipboard(hwnd).is_err() {
        return;
    }
    let _ = EmptyClipboard();
    keep_off_history();
    let data: Vec<u16> = text.encode_utf16().chain([0]).collect();
    if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2) {
        let ptr = GlobalLock(mem) as *mut u16;
        if !ptr.is_null() {
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
            let _ = GlobalUnlock(mem);
            let _ = SetClipboardData(13u32, HANDLE(mem.0)); // CF_UNICODETEXT
        }
    }
    let _ = CloseClipboard();
}

/// Clipboard programs hold it for an instant now and then, so try a few times.
unsafe fn open_clipboard(hwnd: HWND) -> bool {
    (0..10).any(|_| {
        OpenClipboard(hwnd).is_ok() || {
            std::thread::sleep(std::time::Duration::from_millis(10));
            false
        }
    })
}

unsafe fn put(format: u32, bytes: &[u8]) -> bool {
    let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else { return false };
    let ptr = GlobalLock(mem) as *mut u8;
    if ptr.is_null() {
        return false;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
    let _ = GlobalUnlock(mem);
    SetClipboardData(format, HANDLE(mem.0)).is_ok()
}

/// An opaque BGRA picture as a clipboard bitmap: header, then rows from the bottom up.
pub fn dib(bgra: &[u8], w: u32, h: u32) -> Vec<u8> {
    let header: [u32; 10] = [40, w, h, (32 << 16) | 1, 0, bgra.len() as u32, 0, 0, 0, 0];
    let mut out: Vec<u8> = header.iter().flat_map(|v| v.to_le_bytes()).collect();
    for row in bgra.chunks_exact((w as usize * 4).max(4)).rev() {
        out.extend_from_slice(row);
    }
    out
}

/// `png` carries the transparency to programs that understand it.
pub unsafe fn copy_image(hwnd: HWND, dib: &[u8], png: Option<&[u8]>) -> bool {
    if dib.len() <= 40 || !open_clipboard(hwnd) {
        return false;
    }
    let _ = EmptyClipboard();
    keep_off_history();
    if let Some(png) = png {
        put(RegisterClipboardFormatW(w!("PNG")), png);
    }
    let ok = put(8, dib); // CF_DIB
    let _ = CloseClipboard();
    ok
}

/// Plain text from the clipboard, for pasting into a text box.
pub unsafe fn paste_text(hwnd: HWND) -> String {
    let mut out = String::new();
    if !open_clipboard(hwnd) {
        return out;
    }
    if let Ok(data) = GetClipboardData(13) {
        let mem = HGLOBAL(data.0);
        let ptr = GlobalLock(mem) as *const u16;
        if !ptr.is_null() {
            let all = std::slice::from_raw_parts(ptr, (GlobalSize(mem) / 2).min(4096));
            out = String::from_utf16_lossy(&all[..all.iter().position(|&c| c == 0).unwrap_or(all.len())]);
            let _ = GlobalUnlock(mem);
        }
    }
    let _ = CloseClipboard();
    out
}

pub unsafe fn set_wallpaper(img: &Image) -> bool {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else { return false };
    let dir = PathBuf::from(base).join("Negah");
    let _ = std::fs::create_dir_all(&dir);
    let out = dir.join("wallpaper.png");
    if !export::encode(img, Format::Png, 0).is_some_and(|png| export::write_file(&out, &png)) {
        return false;
    }
    let mut p: Vec<u16> = out.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, Some(p.as_mut_ptr() as _), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE).is_ok()
}

/// Programs are started by full path and from here, never from the picture's folder.
unsafe fn system_dir() -> PathBuf {
    let mut buf = [0u16; 260];
    let n = GetSystemDirectoryW(Some(&mut buf)) as usize;
    PathBuf::from(String::from_utf16_lossy(&buf[..n.min(buf.len())]))
}

/// NOASYNC: the calling job thread ends right after, so finish the launch first.
unsafe fn launch(verb: PCWSTR, file: &HSTRING, args: PCWSTR) -> bool {
    let dir = wide(&system_dir());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: verb,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: args,
        lpDirectory: PCWSTR(dir.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    ShellExecuteExW(&mut info).is_ok()
}

/// Addresses the tests asked to open, recorded instead of starting a browser.
#[cfg(feature = "testhooks")]
pub static OPENED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Shows a web address in the person's default browser.
pub unsafe fn browse(address: &str) -> bool {
    #[cfg(feature = "testhooks")]
    if std::env::var_os("NEGAH_NO_BROWSER").is_some() {
        OPENED.lock().unwrap_or_else(|e| e.into_inner()).push(address.to_owned());
        return true;
    }
    launch(w!("open"), &HSTRING::from(address), PCWSTR::null())
}

pub unsafe fn reveal(path: &Path) {
    let arg = HSTRING::from(format!("/select,\"{}\"", path.display()));
    launch(w!("open"), &wide(&system_dir().with_file_name("explorer.exe")), PCWSTR(arg.as_ptr()));
}

pub unsafe fn open_with(owner: HWND, path: &Path) {
    let file = wide(path);
    let info = OPENASINFO { pcszFile: PCWSTR(file.as_ptr()), pcszClass: PCWSTR::null(), oaifInFlags: OAIF_EXEC | OAIF_ALLOW_REGISTRATION };
    let _ = SHOpenWithDialog(owner, &info);
}

/// Windows' own "Print Pictures" window.
const PRINT_PICTURES: GUID = GUID::from_u128(0x60fd46de_f830_4894_a628_6fa81bc0190d);

/// Hands the picture to that window directly: most picture types have no "print" verb of their own.
/// The window lives on this thread's process, so the thread serves it until it is closed.
pub unsafe fn print(path: &Path) -> bool {
    let shown = (|| -> Result<()> {
        let item: IShellItem = SHCreateItemFromParsingName(&wide(path), None)?;
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
        let window: IDropTarget = CoCreateInstance(&PRINT_PICTURES, None, CLSCTX_INPROC_SERVER)?;
        let (keys, at, mut effect) = (MODIFIERKEYS_FLAGS(1), POINTL::default(), DROPEFFECT_COPY);
        window.DragEnter(&data, keys, at, &mut effect)?;
        window.Drop(&data, keys, at, &mut effect)
    })();
    if shown.is_ok() {
        serve_windows();
    }
    shown.is_ok()
}

unsafe extern "system" fn any_shown(h: HWND, found: LPARAM) -> BOOL {
    let mut pid = 0;
    GetWindowThreadProcessId(h, Some(&mut pid));
    let mut class = [0u16; 32];
    let n = GetClassNameW(h, &mut class) as usize;
    if pid == GetCurrentProcessId() && IsWindowVisible(h).as_bool() && String::from_utf16_lossy(&class[..n]) != "NegahWindow" {
        *(found.0 as *mut bool) = true;
    }
    TRUE
}

/// Keeps messages moving until the other windows on this desktop are gone for a few seconds.
unsafe fn serve_windows() {
    let mut quiet = std::time::Instant::now();
    while quiet.elapsed().as_secs() < 5 {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let mut found = false;
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(any_shown), LPARAM(&mut found as *mut _ as _));
        let _ = EnumWindows(Some(any_shown), LPARAM(&mut found as *mut _ as _));
        if found {
            quiet = std::time::Instant::now();
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

/// True when the user's own choice for this extension is Negah.
pub unsafe fn is_default(ext: &str) -> bool {
    let key = HSTRING::from(format!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.{ext}\\UserChoice"));
    let mut buf = [0u16; 260];
    let mut len = (buf.len() * 2) as u32;
    let status = SHGetValueW(
        windows::Win32::System::Registry::HKEY_CURRENT_USER,
        &key,
        w!("ProgId"),
        None,
        Some(buf.as_mut_ptr() as _),
        Some(&mut len),
    );
    if status.0 != 0 {
        return false;
    }
    let id = from_wide(&buf).to_string_lossy().to_ascii_lowercase();
    id.starts_with("negah.") || id == "applications\\negah.exe"
}

unsafe fn meta_str(r: &IWICMetadataQueryReader, name: PCWSTR) -> Option<String> {
    let mut v = PROPVARIANT::default();
    r.GetMetadataByName(name, &mut v).ok()?;
    let s = v.to_string().trim().to_string();
    (!s.is_empty() && s != "0").then_some(s)
}

/// Camera and capture date from EXIF, when the photo carries them.
pub unsafe fn exif(path: &Path) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    let Ok(wic) = decode::wic_factory() else { return rows };
    let Ok(dec) = wic.CreateDecoderFromFilename(&wide(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand) else {
        return rows;
    };
    let Ok(q) = dec.GetFrame(0).and_then(|f| f.GetMetadataQueryReader()) else { return rows };
    let model = meta_str(&q, w!("/app1/ifd/{ushort=272}"));
    if let Some(m) = model {
        rows.push(("Camera".to_string(), m));
    }
    let date = meta_str(&q, w!("/app1/ifd/exif/{ushort=36867}")).or_else(|| meta_str(&q, w!("/app1/ifd/{ushort=306}")));
    if let Some(d) = date {
        rows.push(("Date taken".to_string(), d));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::{
        Com::{CoInitializeEx, COINIT_APARTMENTTHREADED},
        Registry::*,
        StationsAndDesktops::*,
    };

    static DIALOG_AFFINITY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    unsafe extern "system" fn press_ok(h: HWND, _: LPARAM) -> BOOL {
        let (mut pid, mut class) = (0, [0u16; 16]);
        GetWindowThreadProcessId(h, Some(&mut pid));
        let n = GetClassNameW(h, &mut class) as usize;
        if pid == GetCurrentProcessId() && IsWindowVisible(h).as_bool() && String::from_utf16_lossy(&class[..n]) == "#32770" {
            let mut affinity = 0;
            let _ = GetWindowDisplayAffinity(h, &mut affinity);
            DIALOG_AFFINITY.store(affinity, std::sync::atomic::Ordering::SeqCst);
            let _ = PostMessageW(h, WM_COMMAND, WPARAM(IDOK.0 as usize), LPARAM(0));
        }
        TRUE
    }

    /// Runs a file dialog on a desktop nobody sees and presses its default button.
    fn answered(show: impl FnOnce() -> Option<PathBuf> + Send + 'static) -> Option<PathBuf> {
        unsafe {
            let name = HSTRING::from(format!("negah-test-{}", GetCurrentProcessId()));
            let desk = CreateDesktopW(&name, None, None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None).unwrap();
            let id = desk.0 as isize;
            let dialog = std::thread::spawn(move || {
                SetThreadDesktop(HDESK(id as _)).unwrap();
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                show()
            });
            let start = std::time::Instant::now();
            // Messages only travel within a desktop, so the presser moves there too.
            SetThreadDesktop(desk).unwrap();
            while !dialog.is_finished() {
                assert!(start.elapsed().as_secs() < 30, "the dialog never closed");
                std::thread::sleep(std::time::Duration::from_millis(700));
                let _ = EnumDesktopWindows(desk, Some(press_ok), LPARAM(0));
            }
            let picked = dialog.join().unwrap();
            let _ = CloseDesktop(desk);
            picked
        }
    }

    /// The same dialog without the flag, to show what Windows would otherwise keep.
    unsafe fn plain_open(dir: &Path, name: &str) -> Option<PathBuf> {
        let folder = wide(dir);
        let mut buf = vec![0u16; 32768];
        for (i, c) in name.encode_utf16().enumerate() {
            buf[i] = c;
        }
        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            lpstrFile: PWSTR(buf.as_mut_ptr()),
            nMaxFile: buf.len() as u32,
            lpstrInitialDir: PCWSTR(folder.as_ptr()),
            Flags: OFN_FILEMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        GetOpenFileNameW(&mut ofn).as_bool().then(|| from_wide(&buf))
    }

    /// How many of the dialogs' remembered entries contain this text.
    unsafe fn noted(text: &str) -> usize {
        let needle: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let ext = "png";
        let root = r"Software\Microsoft\Windows\CurrentVersion\Explorer\ComDlg32";
        let mut n = 0;
        for sub in [format!(r"OpenSavePidlMRU\{ext}"), r"OpenSavePidlMRU\*".into(), "LastVisitedPidlMRU".into()] {
            let mut key = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(format!(r"{root}\{sub}")), 0, KEY_QUERY_VALUE, &mut key) != ERROR_SUCCESS {
                continue;
            }
            let found = mru::values(key).iter().filter(|(_, d)| d.windows(needle.len()).any(|w| w == needle)).count();
            println!("  {sub}: {found}");
            n += found;
            let _ = RegCloseKey(key);
        }
        n
    }

    unsafe extern "system" fn list_windows(h: HWND, out: LPARAM) -> BOOL {
        let (mut pid, mut class, mut title) = (0, [0u16; 128], [0u16; 128]);
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == GetCurrentProcessId() && IsWindowVisible(h).as_bool() {
            let c = GetClassNameW(h, &mut class) as usize;
            let t = GetWindowTextW(h, &mut title) as usize;
            let found = &mut *(out.0 as *mut Vec<(isize, String)>);
            found.push((h.0 as isize, format!("{} | {}", String::from_utf16_lossy(&class[..c]), String::from_utf16_lossy(&title[..t]))));
        }
        TRUE
    }

    /// Runs this one test again as a process that lives wholly on a desktop nobody sees: threads
    /// that Windows starts by itself would otherwise open their windows on the real screen.
    unsafe fn on_hidden_desktop(test: &str) -> u32 {
        use windows::Win32::System::Threading::*;
        let name = format!("negah-print-{}", GetCurrentProcessId());
        let mut desk_name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let desk = CreateDesktopW(PCWSTR(desk_name.as_ptr()), None, None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None).unwrap();
        let exe = std::env::current_exe().unwrap();
        let line = format!("\"{}\" {test} --ignored --nocapture", exe.display());
        let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
        let start = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, lpDesktop: PWSTR(desk_name.as_mut_ptr()), ..Default::default() };
        let mut child = PROCESS_INFORMATION::default();
        std::env::set_var("NEGAH_HIDDEN", "1");
        CreateProcessW(None, PWSTR(line.as_mut_ptr()), None, None, false, PROCESS_CREATION_FLAGS(0), None, None, &start, &mut child).unwrap();
        if WaitForSingleObject(child.hProcess, 90_000) != WAIT_OBJECT_0 {
            let _ = TerminateProcess(child.hProcess, 99);
        }
        let mut code = 99;
        let _ = GetExitCodeProcess(child.hProcess, &mut code);
        let _ = CloseHandle(child.hProcess);
        let _ = CloseHandle(child.hThread);
        let _ = CloseDesktop(desk);
        code
    }

    #[test]
    #[ignore = "starts the Windows photo printing wizard on a hidden desktop; nothing is printed"]
    fn print_opens_a_window_for_a_picture() {
        unsafe {
            if std::env::var_os("NEGAH_HIDDEN").is_none() {
                let code = on_hidden_desktop("print_opens_a_window_for_a_picture");
                let log = std::env::temp_dir().join("negah-print.log");
                println!("{}", std::fs::read_to_string(&log).unwrap_or_default());
                let _ = std::fs::remove_file(log);
                assert_eq!(code, 0, "the hidden run failed");
                return;
            }
            // Under the same restrictions as the real program.
            crate::guard::apply();
            let _ = std::panic::take_hook();
            let file = std::env::temp_dir().join(format!("negah-print-{}.jpg", GetCurrentProcessId()));
            image::RgbImage::from_pixel(640, 480, image::Rgb([200, 120, 40])).save(&file).unwrap();
            let target = file.clone();
            // Like the job thread in the program.
            let job = std::thread::spawn(move || {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                print(&target)
            });
            let mut log = String::new();
            let mut found: Vec<(isize, String)> = Vec::new();
            for second in 1..=12 {
                std::thread::sleep(std::time::Duration::from_secs(1));
                found.clear();
                let _ = EnumWindows(Some(list_windows), LPARAM(&mut found as *mut _ as _));
                log += &format!("{second}s finished={} windows={:?}\n", job.is_finished(), found.iter().map(|f| &f.1).collect::<Vec<_>>());
            }
            let open = !found.is_empty() && !job.is_finished();
            for (h, _) in &found {
                let _ = PostMessageW(HWND(*h as _), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            let closing = std::time::Instant::now();
            while !job.is_finished() && closing.elapsed().as_secs() < 20 {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            let ended = job.is_finished();
            crate::guard::forget();
            let _ = std::fs::remove_file(file);
            log += &format!("window stayed open: {open}, ended after closing: {ended}\n");
            let _ = std::fs::write(std::env::temp_dir().join("negah-print.log"), log);
            std::process::exit(if open && ended { 0 } else { 1 });
        }
    }

    #[test]
    #[ignore = "uses a window station of its own, so the real clipboard is not touched"]
    fn copying_puts_the_picture_and_text_on_the_clipboard() {
        unsafe {
            // The station belongs to the whole process: it is put back for the tests that follow.
            let home = GetProcessWindowStation().unwrap();
            let home_desk = GetThreadDesktop(windows::Win32::System::Threading::GetCurrentThreadId()).unwrap();
            let station = CreateWindowStationW(None, 0, GENERIC_ALL.0, None).unwrap();
            SetProcessWindowStation(station).unwrap();
            let desk = CreateDesktopW(w!("negah-copy"), None, None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None).unwrap();
            SetThreadDesktop(desk).unwrap();
            let owner = CreateWindowExW(Default::default(), w!("STATIC"), w!(""), Default::default(), 0, 0, 0, 0, HWND::default(), None, None, None).unwrap();

            // 2 x 2, BGRA: the top row red, the bottom row blue.
            let px = [[0u8, 0, 255, 255], [0, 0, 255, 255], [255, 0, 0, 255], [255, 0, 0, 255]].concat();
            let png = b"not really a png".to_vec();
            assert!(copy_image(owner, &dib(&px, 2, 2), Some(&png)));
            assert!(OpenClipboard(owner).is_ok());
            let read = |format: u32| {
                let mem = HGLOBAL(GetClipboardData(format).unwrap().0);
                let bytes = std::slice::from_raw_parts(GlobalLock(mem) as *const u8, GlobalSize(mem)).to_vec();
                let _ = GlobalUnlock(mem);
                bytes
            };
            let got = read(8);
            assert_eq!(&got[..4], &40u32.to_le_bytes());
            // Bitmaps run bottom up.
            assert_eq!(&got[40..44], &[255, 0, 0, 255]);
            assert!(read(RegisterClipboardFormatW(w!("PNG"))).starts_with(&png));
            assert_eq!(&read(RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")))[..4], &[0; 4]);
            let _ = CloseClipboard();

            copy_text(owner, "E:\\عکس‌ها\\a.jpg");
            assert_eq!(paste_text(owner), "E:\\عکس‌ها\\a.jpg");

            let _ = DestroyWindow(owner);
            SetThreadDesktop(home_desk).unwrap();
            SetProcessWindowStation(home).unwrap();
            let _ = CloseDesktop(desk);
            let _ = CloseWindowStation(station);
        }
    }

    #[test]
    #[ignore = "opens a real file dialog on a hidden desktop"]
    fn a_file_dialog_is_hidden_from_capture_under_privacy() {
        let dir = std::env::temp_dir().join(format!("negah-shield-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), b"x").unwrap();
        let folder = dir.clone();
        let picked = answered(move || unsafe {
            crate::privacy::watch_dialogs();
            let owner = CreateWindowExW(Default::default(), w!("STATIC"), w!(""), WS_OVERLAPPEDWINDOW, 0, 0, 100, 100, HWND::default(), None, None, None).unwrap();
            crate::privacy::shield(owner, true);
            ask_open(owner, Some(&folder), "a.png")
        });
        assert!(picked.is_some());
        assert_eq!(DIALOG_AFFINITY.load(std::sync::atomic::Ordering::SeqCst), WDA_EXCLUDEFROMCAPTURE.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "opens real file dialogs on a hidden desktop and reads this account's dialog history"]
    fn file_dialogs_leave_no_trace() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("negah-mru-{stamp}"));
        std::fs::create_dir_all(&dir).unwrap();
        let seen = format!("seen-{stamp}");
        let file = dir.join(format!("{seen}.png"));
        std::fs::write(&file, b"x").unwrap();
        let exe = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();

        let (folder, name) = (dir.clone(), format!("{seen}.png"));
        assert!(answered(move || unsafe { plain_open(&folder, &name) }).is_some());
        println!("plain dialog:");
        let plain = unsafe { (noted(&seen), noted(&exe)) };
        unsafe { mru::forget_file(&file) };
        println!("plain dialog, after forgetting:");
        unsafe { assert_eq!((noted(&seen), noted(&exe)), (0, 0)) };
        println!("control counts: {plain:?}");

        // Negah's own dialog.
        let (folder, name) = (dir.clone(), format!("{seen}.png"));
        let picked = answered(move || unsafe { ask_open(HWND::default(), Some(&folder), &name) });
        assert_eq!(picked.as_deref(), Some(file.as_path()));
        println!("open dialog, before forgetting:");
        let (of_file, of_exe) = unsafe { (noted(&seen), noted(&exe)) };
        unsafe {
            assert_eq!(noted(&seen), 0, "the picked file is still remembered");
            assert_eq!(noted(&exe), 0, "the program's folder is still remembered");
        }
        println!("control counts for Negah's dialog: {:?}", (of_file, of_exe));
        assert!(plain.0 + plain.1 > 0, "control: nothing was recorded, so the test proves nothing");

        let out = dir.join(format!("{seen}-copy.png"));
        let (current, name) = (file.clone(), format!("{seen}-copy.png"));
        let picked = answered(move || unsafe { save_file_dialog(HWND::default(), Some(&current), &name, &[("PNG".into(), "png".into())]) });
        assert_eq!(picked.as_deref(), Some(out.as_path()));
        println!("save dialog:");
        unsafe {
            assert_eq!(noted(&seen), 0, "the saved file is remembered");
            assert_eq!(noted(&exe), 0);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
