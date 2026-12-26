//! Explorer's right-click entries. Explorer starts Negah as a COM server and hands it the
//! whole selection at once, so many files make one window with one playlist, and the new
//! window may come to the front.
use crate::decode;
use std::{cell::RefCell, ffi::c_void, ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, rc::Rc};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        System::Com::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

pub struct Entry {
    /// Name of the verb in the registry.
    pub name: &'static str,
    pub label: &'static str,
    /// What Windows puts on the command line when it starts Negah for this entry.
    pub flag: &'static str,
    pub class: u128,
    pub private: bool,
}

pub const ENTRIES: [Entry; 2] = [
    Entry { name: "Negah.Open", label: "Open with Negah", flag: "--shell-open", class: 0x3F9B2C74_8E1A_4D5F_A6B0_7C2E91D4F8A3, private: false },
    Entry { name: "Negah.Private", label: "Open privately with Negah", flag: "--shell-private", class: 0xB7D40E15_62C9_4F83_91AE_0D5C3A7E2B96, private: true },
];

impl Entry {
    /// The class as the registry writes it.
    pub fn id(&self) -> String {
        format!("{{{:?}}}", GUID::from_u128(self.class))
    }
}

/// What a chosen set of files becomes: its pictures and videos, once each, in name order.
pub fn playlist(files: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut list: Vec<(HSTRING, PathBuf)> = files
        .into_iter()
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .filter(|p| decode::is_supported(p) && p.is_file())
        .map(|p| (decode::wide(&p), p))
        .collect();
    list.sort_by(|a, b| unsafe { StrCmpLogicalW(&a.0, &b.0) }.cmp(&0));
    list.dedup_by(|a, b| a.1 == b.1);
    list.into_iter().map(|f| f.1).collect()
}

type Chosen = Rc<RefCell<Option<Vec<PathBuf>>>>;

#[implement(IExecuteCommand, IObjectWithSelection)]
struct Verb {
    items: RefCell<Option<IShellItemArray>>,
    chosen: Chosen,
}

impl IObjectWithSelection_Impl for Verb_Impl {
    fn SetSelection(&self, items: Option<&IShellItemArray>) -> Result<()> {
        *self.items.borrow_mut() = items.cloned();
        Ok(())
    }

    fn GetSelection(&self, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        match &*self.items.borrow() {
            Some(items) => unsafe { items.query(iid, out).ok() },
            None => Err(E_FAIL.into()),
        }
    }
}

impl IExecuteCommand_Impl for Verb_Impl {
    fn SetKeyState(&self, _: u32) -> Result<()> {
        Ok(())
    }
    fn SetParameters(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn SetPosition(&self, _: &POINT) -> Result<()> {
        Ok(())
    }
    fn SetShowWindow(&self, _: i32) -> Result<()> {
        Ok(())
    }
    fn SetNoShowUI(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn SetDirectory(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn Execute(&self) -> Result<()> {
        let files = self.items.borrow().as_ref().map(|i| unsafe { paths(i) }).unwrap_or_default();
        *self.chosen.borrow_mut() = Some(files);
        Ok(())
    }
}

unsafe fn paths(items: &IShellItemArray) -> Vec<PathBuf> {
    (0..items.GetCount().unwrap_or(0))
        .filter_map(|i| {
            let name = items.GetItemAt(i).ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = PathBuf::from(OsString::from_wide(name.as_wide()));
            CoTaskMemFree(Some(name.0 as _));
            Some(path)
        })
        .collect()
}

#[implement(IClassFactory)]
struct Factory {
    chosen: Chosen,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Option<&IUnknown>, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let verb: IExecuteCommand = Verb { items: RefCell::new(None), chosen: self.chosen.clone() }.into();
        unsafe { verb.query(iid, out).ok() }
    }

    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

/// Waits for Explorer to hand over the selection. Empty if it never does.
pub unsafe fn selected(entry: &Entry) -> Vec<PathBuf> {
    let chosen = Chosen::default();
    let factory: IClassFactory = Factory { chosen: chosen.clone() }.into();
    let class = GUID::from_u128(entry.class);
    let Ok(cookie) = CoRegisterClassObject(&class, &factory, CLSCTX_LOCAL_SERVER, REGCLS_SINGLEUSE) else { return Vec::new() };
    let timer = SetTimer(HWND::default(), 0, 30_000, None);
    let mut msg = MSG::default();
    while chosen.borrow().is_none() && GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        if msg.message == WM_TIMER && msg.wParam.0 == timer {
            break;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    let _ = KillTimer(HWND::default(), timer);
    let _ = CoRevokeClassObject(cookie);
    let files = chosen.borrow_mut().take().unwrap_or_default();
    files
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_selection_becomes_its_media_in_name_order() {
        let dir = std::env::temp_dir().join(format!("negah-playlist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["e10.mp4", "e2.mp4", "e2.srt", "cover.jpg", "notes.txt"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let chosen = ["e10.mp4", "notes.txt", "e2.srt", "e2.mp4", "gone.mp4", "cover.jpg", "e2.mp4"].map(|n| dir.join(n));
        let names: Vec<String> = super::playlist(chosen).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["cover.jpg", "e2.mp4", "e10.mp4"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn each_entry_has_its_own_class() {
        let [a, b] = super::ENTRIES.map(|e| e.id());
        assert!(a != b && a.len() == 38 && b.len() == 38 && a.starts_with('{'), "{a} {b}");
    }
}
