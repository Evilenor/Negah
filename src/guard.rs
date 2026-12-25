//! Start-up hardening. Nothing about a session is written down or reported, and no code
//! is picked up from the folder of whatever is being viewed.
use std::{ffi::c_void, mem::size_of, path::PathBuf};
use windows::{
    core::*,
    Win32::System::{
        Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX},
        ErrorReporting::{WerAddExcludedApplication, WerRemoveExcludedApplication, WerSetFlags, WER_FAULT_REPORTING_FLAG_NOHEAP},
        LibraryLoader::{SetDefaultDllDirectories, SetDllDirectoryW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS},
        Threading::{ProcessExtensionPointDisablePolicy, ProcessImageLoadPolicy, SetProcessMitigationPolicy, PROCESS_MITIGATION_POLICY},
    },
};

pub fn apply() {
    // A panic is recovered from where it happens. Its text can name files, so it goes nowhere.
    std::panic::set_hook(Box::new(|_| {}));
    // Earlier versions kept a crash note: remove it.
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        let _ = std::fs::remove_file(PathBuf::from(base).join("Negah").join("crash.log"));
    }
    unsafe {
        // DLLs come from Windows or from beside Negah, never from the current folder or PATH.
        let _ = SetDllDirectoryW(w!(""));
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
        // No DLLs from network shares or low-integrity files, and System32 wins a name clash.
        policy(ProcessImageLoadPolicy, 0b111);
        // No injection through the old global-hook and AppInit mechanisms.
        policy(ProcessExtensionPointDisablePolicy, 1);
        // A crash must not hand Windows Error Reporting a memory dump holding the picture.
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        let _ = WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP);
        if let Some(name) = exe_name() {
            let _ = WerAddExcludedApplication(&name, false);
        }
    }
}

/// Takes back the one setting `apply` leaves in Windows, for uninstalling.
pub unsafe fn forget() {
    if let Some(name) = exe_name() {
        let _ = WerRemoveExcludedApplication(&name, false);
    }
}

fn exe_name() -> Option<HSTRING> {
    std::env::current_exe().ok()?.file_name().map(HSTRING::from)
}

unsafe fn policy(which: PROCESS_MITIGATION_POLICY, flags: u32) {
    let _ = SetProcessMitigationPolicy(which, &flags as *const u32 as *const c_void, size_of::<u32>());
}
