use std::path::{Path, PathBuf};
use windows::{
    core::*,
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WIN32_ERROR},
        System::{Com::CoTaskMemFree, Registry::*, Threading::{GetExitCodeProcess, WaitForSingleObject}},
        UI::{Shell::*, WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL}},
    },
};

/// Microsoft Photos' own right-click entry ("Edit with Photos" / "Photo Viewer").
const PHOTOS_VERB: &str = "{BFE0E2A4-C70C-4AD7-AC3D-10D1ECEBB5B4}";
/// The preview handler in negah_thumbs.dll, and the slot Explorer looks it up in.
const THUMBS: &str = "{8A7C3E91-5B2D-4F6A-9C1E-3D7B2A4E5F10}";
const THUMB_SLOT: &str = r"shellex\{e357fccd-a995-4576-b01f-234630154e96}";
const BLOCKED: &str = r"Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked";

/// Puts "Edit with Negah" on pictures and hides the Photos entry, for this user only.
unsafe fn take_over_menu(exe: &str) {
    for e in crate::decode::IMAGE {
        let key = format!("Classes\\SystemFileAssociations\\.{e}\\shell\\Negah.Edit");
        set_sz(&key, "MUIVerb", "Edit with Negah");
        // Offered for one picture at a time: twenty selected must not open twenty editors.
        set_sz(&key, "MultiSelectModel", "Single");
        set_sz(&key, "Icon", &format!("\"{exe}\",0"));
        set_sz(&format!("{key}\\command"), "", &format!("\"{exe}\" --edit \"%1\""));
    }
    let hidden = SHGetValueW(
        HKEY_CURRENT_USER,
        &HSTRING::from(format!("Software\\{BLOCKED}")),
        &HSTRING::from(PHOTOS_VERB),
        None,
        None,
        None,
    ) == WIN32_ERROR(0);
    // Remember whether the block is ours, so uninstalling never lifts one the user made.
    if !hidden {
        set_sz(BLOCKED, PHOTOS_VERB, "Negah");
        set_u32("HidPhotosVerb", 1);
    }
}

fn preview_keys(ext: &str) -> [String; 2] {
    [format!("Classes\\.{ext}\\{THUMB_SLOT}"), format!("Classes\\SystemFileAssociations\\.{ext}\\{THUMB_SLOT}")]
}

const THUMB_DLL: &str = "negah_thumbs.dll";

fn server_key() -> String {
    format!(r"SOFTWARE\Classes\CLSID\{THUMBS}")
}

/// Where the preview handler lives. Only administrators can write there, so no ordinary
/// program can swap the DLL that Windows loads.
unsafe fn preview_home() -> Option<PathBuf> {
    let found = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, HANDLE::default()).ok()?;
    let folder = found.to_string().ok();
    CoTaskMemFree(Some(found.0 as _));
    Some(PathBuf::from(folder?).join("Negah"))
}

/// The preview handler ships beside the program.
pub fn previews_possible() -> bool {
    std::env::current_exe().is_ok_and(|e| e.with_file_name(THUMB_DLL).is_file())
}

pub unsafe fn previews_installed() -> bool {
    let Some(dll) = preview_home().map(|h| h.join(THUMB_DLL)) else { return false };
    let key = format!(r"{}\InprocServer32", server_key());
    dll.is_file() && get_in(HKEY_LOCAL_MACHINE, &key, "").is_some_and(|v| v.eq_ignore_ascii_case(&dll.display().to_string()))
}

/// The per-user entries take the place of Windows' own previews, and Explorer's thumbnail
/// process only loads a handler registered for the whole computer. So they are written only
/// while that one is there, and taken back otherwise. Another program's entry is left alone.
unsafe fn sync_previews() {
    remove_previews();
    if !previews_installed() {
        return;
    }
    for e in crate::decode::VIDEO {
        for key in preview_keys(e) {
            if get_sz(&key, "").is_none() {
                set_sz(&key, "", THUMBS);
            }
        }
    }
}

/// Takes back only the per-user entries that are ours.
unsafe fn remove_previews() {
    for e in crate::decode::VIDEO {
        for key in preview_keys(e) {
            if get_sz(&key, "").is_some_and(|v| v.eq_ignore_ascii_case(THUMBS)) {
                delete_tree(&key);
            }
        }
    }
    delete_tree(&format!("Classes\\CLSID\\{THUMBS}"));
}

/// Video previews in Explorer. Windows asks for administrator permission when the handler
/// has to be installed or updated; without it, Windows' own previews stay as they are.
pub unsafe fn enable_previews() {
    let Ok(exe) = std::env::current_exe() else { return };
    let beside = exe.with_file_name(THUMB_DLL);
    let current = previews_installed()
        && preview_home().is_some_and(|h| std::fs::read(h.join(THUMB_DLL)).ok() == std::fs::read(&beside).ok());
    if beside.is_file() && !current {
        elevated("--install-previews");
    }
    sync_previews();
    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
}

/// Runs this program as administrator for one task, and waits for it.
unsafe fn elevated(task: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let (file, task) = (HSTRING::from(exe.as_os_str()), HSTRING::from(task));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(task.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if ShellExecuteExW(&mut info).is_err() {
        return false;
    }
    let mut code = 1;
    let done = WaitForSingleObject(info.hProcess, 60_000) == WAIT_OBJECT_0
        && GetExitCodeProcess(info.hProcess, &mut code).is_ok()
        && code == 0;
    let _ = CloseHandle(info.hProcess);
    done
}

fn clear_old(home: &Path) {
    for f in std::fs::read_dir(home).into_iter().flatten().flatten() {
        if f.file_name().to_string_lossy().starts_with("old-") {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// A thumbnail process may still hold a loaded DLL: it can be renamed, not overwritten.
fn set_aside(home: &Path) -> bool {
    let dll = home.join(THUMB_DLL);
    !dll.is_file() || std::fs::rename(dll, home.join(format!("old-{}.dll", std::process::id()))).is_ok()
}

/// Runs as administrator.
pub unsafe fn install_previews() -> bool {
    let (Some(home), Ok(exe)) = (preview_home(), std::env::current_exe()) else { return false };
    let (from, to) = (exe.with_file_name(THUMB_DLL), home.join(THUMB_DLL));
    if !from.is_file() || std::fs::create_dir_all(&home).is_err() {
        return false;
    }
    clear_old(&home);
    if !set_aside(&home) || std::fs::copy(&from, &to).is_err() {
        return false;
    }
    let inproc = format!(r"{}\InprocServer32", server_key());
    set_in(HKEY_LOCAL_MACHINE, &server_key(), "", "Negah video previews");
    set_in(HKEY_LOCAL_MACHINE, &inproc, "", &to.display().to_string());
    set_in(HKEY_LOCAL_MACHINE, &inproc, "ThreadingModel", "Apartment");
    previews_installed()
}

/// Runs as administrator.
pub unsafe fn uninstall_previews() -> bool {
    let _ = RegDeleteTreeW(HKEY_LOCAL_MACHINE, &HSTRING::from(server_key()));
    if let Some(home) = preview_home() {
        set_aside(&home);
        clear_old(&home);
        let _ = std::fs::remove_dir(&home);
    }
    !previews_installed()
}

unsafe fn get_sz(key: &str, name: &str) -> Option<String> {
    get_in(HKEY_CURRENT_USER, &format!("Software\\{key}"), name)
}

unsafe fn get_in(root: HKEY, path: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let found = SHGetValueW(
        root,
        &HSTRING::from(path),
        &HSTRING::from(name),
        None,
        Some(buf.as_mut_ptr() as _),
        Some(&mut len),
    ) == WIN32_ERROR(0);
    found.then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1).min(buf.len())]))
}

/// Brings the menu of an earlier registration up to date, from the registered program only.
pub unsafe fn refresh_menu() {
    const MENU: u32 = 3;
    if get_u32("Menu", 0) >= MENU {
        return;
    }
    let registered = get_sz("Negah", "RegisteredExe");
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.display().to_string();
    if registered.is_some_and(|r| exe.eq_ignore_ascii_case(&r)) {
        take_over_menu(&exe);
        sync_previews();
        set_u32("Menu", MENU);
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

/// Undoes `take_over_menu`. Runs before Negah's own settings are removed.
unsafe fn give_back_menu() {
    for e in crate::decode::IMAGE {
        delete_tree(&format!("Classes\\SystemFileAssociations\\.{e}\\shell\\Negah.Edit"));
    }
    if get_u32("HidPhotosVerb", 0) == 1 {
        let _ = SHDeleteValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(format!("Software\\{BLOCKED}")),
            &HSTRING::from(PHOTOS_VERB),
        );
    }
}

/// The right-click entries wanted. Everything, unless changed in Settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Menu {
    pub open: bool,
    pub private: bool,
    /// 0 photos and videos, 1 photos only, 2 videos only.
    pub on: u32,
}

pub unsafe fn menu() -> Menu {
    Menu { open: get_u32("MenuOpen", 1) != 0, private: get_u32("MenuPrivate", 1) != 0, on: get_u32("MenuFor", 0).min(2) }
}

/// The file types the entries are offered on.
fn offered(on: u32) -> impl Iterator<Item = &'static &'static str> {
    let images = if on == 2 { &[][..] } else { crate::decode::IMAGE };
    let videos = if on == 1 { &[][..] } else { crate::decode::VIDEO };
    images.iter().chain(videos)
}

/// Extensions that source code also uses (TypeScript): the entries wait for a video's size.
const SHARED_WITH_CODE: [&str; 2] = ["ts", "mts"];

/// "Open with Negah" and "Open privately with Negah", for this user only.
unsafe fn write_entries(exe: &str) {
    let want = menu();
    for entry in crate::menu::ENTRIES.iter().filter(|e| if e.private { want.private } else { want.open }) {
        let id = entry.id();
        set_sz(&format!("Classes\\CLSID\\{id}"), "", entry.label);
        set_sz(&format!("Classes\\CLSID\\{id}\\LocalServer32"), "", &format!("\"{exe}\" {}", entry.flag));
        for e in offered(want.on) {
            let key = format!("Classes\\SystemFileAssociations\\.{e}\\shell\\{}", entry.name);
            set_sz(&key, "MUIVerb", entry.label);
            set_sz(&key, "Icon", &format!("\"{exe}\",0"));
            // Any number of files, all handed to one window.
            set_sz(&key, "MultiSelectModel", "Player");
            set_sz(&key, "Position", "Top");
            if SHARED_WITH_CODE.contains(e) {
                set_sz(&key, "AppliesTo", "System.Size:>=1048576");
            }
            set_sz(&format!("{key}\\command"), "DelegateExecute", &id);
        }
    }
    set_sz("Negah", "MenuStamp", &stamp(exe));
}

fn stamp(exe: &str) -> String {
    format!("{}|{exe}", env!("CARGO_PKG_VERSION"))
}

unsafe fn remove_entries() {
    for entry in &crate::menu::ENTRIES {
        delete_tree(&format!("Classes\\CLSID\\{}", entry.id()));
        for e in crate::decode::IMAGE.iter().chain(crate::decode::VIDEO) {
            delete_tree(&format!("Classes\\SystemFileAssociations\\.{e}\\shell\\{}", entry.name));
        }
    }
    let _ = SHDeleteValueW(HKEY_CURRENT_USER, w!("Software\\Negah"), w!("MenuStamp"));
}

/// The choices in Settings: the entries are rewritten to match them.
pub unsafe fn set_menu(want: Menu) {
    set_u32("MenuOpen", u32::from(want.open));
    set_u32("MenuPrivate", u32::from(want.private));
    set_u32("MenuFor", want.on);
    remove_entries();
    if let Some(exe) = std::env::current_exe().ok().filter(|_| want.open || want.private) {
        write_entries(&exe.display().to_string());
    }
    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
}

/// Adds the entries on a normal start, or brings them up to date. The registered copy owns
/// them, so a second copy run from somewhere else does not take them over.
#[cfg_attr(feature = "testhooks", allow(dead_code))]
pub unsafe fn keep_entries() {
    let want = menu();
    if !want.open && !want.private {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.display().to_string();
    // Run from inside a zip or a temporary folder: it will not be there tomorrow.
    let temp = std::env::temp_dir().display().to_string().to_lowercase();
    if exe.to_lowercase().starts_with(&temp) {
        return;
    }
    let written = get_sz("Negah", "MenuStamp");
    if written.as_deref() == Some(stamp(&exe).as_str()) {
        return;
    }
    let owner = get_sz("Negah", "RegisteredExe")
        .filter(|r| Path::new(r).is_file())
        .or_else(|| written.and_then(|w| w.split_once('|').map(|s| s.1.to_owned())).filter(|w| Path::new(w).is_file()));
    if owner.is_some_and(|o| !o.eq_ignore_ascii_case(&exe)) {
        return;
    }
    remove_entries();
    write_entries(&exe);
    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
}

unsafe fn set_sz(key: &str, name: &str, data: &str) {
    set_in(HKEY_CURRENT_USER, &format!("Software\\{key}"), name, data);
}

unsafe fn set_in(root: HKEY, path: &str, name: &str, data: &str) {
    let d: Vec<u16> = data.encode_utf16().chain([0]).collect();
    let _ = SHSetValueW(
        root,
        &HSTRING::from(path),
        &HSTRING::from(name),
        REG_SZ.0,
        Some(d.as_ptr() as _),
        (d.len() * 2) as u32,
    );
}

unsafe fn delete_tree(key: &str) {
    let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(format!("Software\\{key}")));
}

pub unsafe fn is_registered() -> bool {
    SHGetValueW(
        HKEY_CURRENT_USER,
        w!("Software\\RegisteredApplications"),
        w!("Negah"),
        None,
        None,
        None,
    ) == WIN32_ERROR(0)
}

pub unsafe fn was_asked() -> bool {
    SHGetValueW(
        HKEY_CURRENT_USER,
        w!("Software\\Negah"),
        w!("Asked"),
        None,
        None,
        None,
    ) == WIN32_ERROR(0)
}

pub unsafe fn mark_asked() {
    set_sz("Negah", "Asked", "1");
}

/// A saved piece of text of ours, such as the chosen subtitle font.
pub unsafe fn get_text(name: &str) -> Option<String> {
    get_sz("Negah", name)
}

pub unsafe fn set_text(name: &str, value: &str) {
    set_sz("Negah", name, value);
}

pub unsafe fn get_u32(name: &str, default: u32) -> u32 {
    let mut val: u32 = default;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let ok = SHGetValueW(
        HKEY_CURRENT_USER,
        w!("Software\\Negah"),
        &HSTRING::from(name),
        None,
        Some(&mut val as *mut _ as _),
        Some(&mut size),
    ) == WIN32_ERROR(0);
    if ok { val } else { default }
}

pub unsafe fn set_u32(name: &str, val: u32) {
    let _ = SHSetValueW(
        HKEY_CURRENT_USER,
        w!("Software\\Negah"),
        &HSTRING::from(name),
        REG_DWORD.0,
        Some(&val as *const _ as _),
        std::mem::size_of::<u32>() as u32,
    );
}

/// A test run gets an empty registry of its own, so it can never change the person's
/// settings or point their right-click entries at a test build.
#[cfg(feature = "testhooks")]
pub unsafe fn sandbox_registry() {
    const HOME: PCWSTR = w!("Software\\NegahTests");
    let _ = RegDeleteTreeW(HKEY_CURRENT_USER, HOME);
    let mut key = HKEY::default();
    let made = RegCreateKeyW(HKEY_CURRENT_USER, HOME, &mut key) == WIN32_ERROR(0);
    // Rather no run at all than one on the real settings.
    assert!(made && RegOverridePredefKey(HKEY_CURRENT_USER, key) == WIN32_ERROR(0), "no test registry");
}

/// Files opened through Negah are left out of Windows' Recent list and jump lists.
pub unsafe fn keep_out_of_recent() {
    let no_recent_docs: u32 = 0x0010_0000; // FTA_NoRecentDocs
    for id in ["Negah.Image", "Negah.Video", "Negah.Media", "Applications\\negah.exe"] {
        let _ = SHSetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(format!("Software\\Classes\\{id}")),
            w!("EditFlags"),
            REG_DWORD.0,
            Some(&no_recent_docs as *const _ as _),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

pub unsafe fn register() {
    mark_asked();
    keep_out_of_recent();
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.display().to_string();
    let cmd = format!("\"{exe}\" \"%1\"");
    let icon = format!("\"{exe}\",0");

    set_sz("Classes\\Negah.Media\\shell\\open\\command", "", &cmd);
    set_sz("Classes\\Negah.Media\\DefaultIcon", "", &icon);

    set_sz("Classes\\Applications\\negah.exe", "FriendlyAppName", "Negah");
    set_sz("Classes\\Applications\\negah.exe\\shell\\open\\command", "", &cmd);
    set_sz("Classes\\Applications\\negah.exe\\DefaultIcon", "", &icon);

    set_sz("Negah\\Capabilities", "ApplicationName", "Negah");
    set_sz(
        "Negah\\Capabilities",
        "ApplicationDescription",
        "Fast, local, private photo and video viewer for Windows 11",
    );
    set_sz("Negah\\Capabilities", "ApplicationIcon", &icon);
    set_sz("RegisteredApplications", "Negah", "Software\\Negah\\Capabilities");

    for (list, id, label) in [
        (crate::decode::IMAGE, "Negah.Image", "Image"),
        (crate::decode::VIDEO, "Negah.Video", "Video"),
    ] {
        set_sz(&format!("Classes\\{id}"), "", &format!("{label} (Negah)"));
        set_sz(&format!("Classes\\{id}\\DefaultIcon"), "", &icon);
        set_sz(&format!("Classes\\{id}\\shell\\open\\command"), "", &cmd);
        for e in list {
            let ext = format!(".{e}");
            set_sz("Negah\\Capabilities\\FileAssociations", &ext, id);
            set_sz(&format!("Classes\\{ext}\\OpenWithProgids"), id, "");
            set_sz("Classes\\Applications\\negah.exe\\SupportedTypes", &ext, "");
        }
    }

    take_over_menu(&exe);
    write_entries(&exe);
    set_sz("Negah", "RegisteredExe", &exe);
    // Previews need administrator rights, so they are added only when asked for.
    // Ones already there are kept up to date.
    if previews_installed() {
        enable_previews();
    }
    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    let _ = ShellExecuteW(
        None,
        w!("open"),
        w!("ms-settings:defaultapps?registeredAppUser=Negah"),
        PCWSTR::null(),
        PCWSTR::null(),
        SW_SHOWNORMAL,
    );
}

pub unsafe fn unregister() {
    crate::guard::forget();
    give_back_menu();
    remove_entries();
    if previews_installed() {
        elevated("--remove-previews");
    }
    remove_previews();
    for id in ["Negah.Image", "Negah.Video", "Negah.Media"] {
        delete_tree(&format!("Classes\\{id}"));
    }
    delete_tree("Classes\\Applications\\negah.exe");
    delete_tree("Negah");
    let _ = SHDeleteValueW(HKEY_CURRENT_USER, w!("Software\\RegisteredApplications"), w!("Negah"));
    for e in crate::decode::IMAGE.iter().chain(crate::decode::VIDEO) {
        let ext = HSTRING::from(format!("Software\\Classes\\.{e}\\OpenWithProgids"));
        let _ = SHDeleteValueW(HKEY_CURRENT_USER, &ext, w!("Negah.Image"));
        let _ = SHDeleteValueW(HKEY_CURRENT_USER, &ext, w!("Negah.Video"));
    }
    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
}

/// (file types that open in Negah, file types Negah can open)
pub unsafe fn status() -> (usize, usize) {
    let all = crate::decode::IMAGE.iter().chain(crate::decode::VIDEO);
    (all.clone().filter(|e| crate::shell::is_default(e)).count(), all.count())
}

#[cfg(test)]
mod menu_tests {
    #[test]
    fn the_menu_can_be_kept_to_photos_or_videos() {
        let has = |on, e: &str| super::offered(on).any(|x| *x == e);
        assert!(has(0, "jpg") && has(0, "mp4"));
        assert!(has(1, "jpg") && !has(1, "mp4"));
        assert!(!has(2, "jpg") && has(2, "mp4"));
    }
}
