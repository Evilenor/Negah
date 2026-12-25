//! Windows' file dialogs note what was picked in them. Negah takes its own notes back.
#[cfg(test)]
use std::path::Path;
#[cfg(test)]
use windows::Win32::UI::Shell::{Common::ITEMIDLIST, SHGetPathFromIDListEx, GPFIDL_DEFAULT};
use windows::{
    core::*,
    Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::*,
    },
};

const ROOT: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\ComDlg32";

/// Call after a file dialog closes. The privacy flag keeps picked files out of Windows' lists;
/// this drops the other note, the last folder per program (the exe's name, then the folder).
pub unsafe fn forget_folder() {
    let Some(exe) = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase())) else { return };
    drop_values(&format!(r"{ROOT}\LastVisitedPidlMRU"), |data| {
        let name: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
        String::from_utf16_lossy(&name).to_lowercase() == exe
    });
}

/// For the dialog test: takes back what its unprotected control dialog made Windows note.
#[cfg(test)]
pub unsafe fn forget_file(picked: &Path) {
    let wanted = picked.to_string_lossy().to_lowercase();
    let ext = picked.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    for list in [ext.as_str(), "*"] {
        drop_values(&format!(r"{ROOT}\OpenSavePidlMRU\{list}"), |data| path_of(data).is_some_and(|p| p.to_lowercase() == wanted));
    }
}

#[cfg(test)]
unsafe fn path_of(pidl: &[u8]) -> Option<String> {
    // Walk the item list first, so a damaged value is never read past its end.
    let mut at = 0;
    loop {
        let size = u16::from_le_bytes([*pidl.get(at)?, *pidl.get(at + 1)?]) as usize;
        if size == 0 {
            break;
        }
        at += size;
    }
    let mut buf = [0u16; 32768];
    SHGetPathFromIDListEx(pidl.as_ptr() as *const ITEMIDLIST, &mut buf, GPFIDL_DEFAULT)
        .as_bool()
        .then(|| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]))
}

/// Every value of a key as (name, bytes).
pub unsafe fn values(key: HKEY) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for i in 0.. {
        let (mut name, mut data) = ([0u16; 256], vec![0u8; 65536]);
        let (mut name_len, mut data_len) = (name.len() as u32, data.len() as u32);
        let r = RegEnumValueW(key, i, PWSTR(name.as_mut_ptr()), &mut name_len, None, None, Some(data.as_mut_ptr()), Some(&mut data_len));
        if r != ERROR_SUCCESS {
            break;
        }
        data.truncate(data_len as usize);
        out.push((String::from_utf16_lossy(&name[..name_len as usize]), data));
    }
    out
}

/// Deletes the numbered values `unwanted` picks, and takes them out of the MRUListEx order.
unsafe fn drop_values(path: &str, unwanted: impl Fn(&[u8]) -> bool) {
    let mut key = HKEY::default();
    if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(path), 0, KEY_QUERY_VALUE | KEY_SET_VALUE, &mut key) != ERROR_SUCCESS {
        return;
    }
    let all = values(key);
    let mut gone = Vec::new();
    for (name, data) in &all {
        let Ok(index) = name.parse::<u32>() else { continue };
        if unwanted(data) && RegDeleteValueW(key, &HSTRING::from(name.as_str())) == ERROR_SUCCESS {
            gone.push(index);
        }
    }
    if let Some((_, order)) = all.iter().find(|(n, _)| n == "MRUListEx").filter(|_| !gone.is_empty()) {
        let kept: Vec<u8> = order
            .chunks_exact(4)
            .filter(|c| !gone.contains(&u32::from_le_bytes([c[0], c[1], c[2], c[3]])))
            .flatten()
            .copied()
            .collect();
        let _ = RegSetValueExW(key, w!("MRUListEx"), 0, REG_BINARY, Some(&kept));
    }
    let _ = RegCloseKey(key);
}
