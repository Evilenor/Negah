//! The preview Explorer shows on video files. Windows loads this into its own isolated,
//! low-integrity thumbnail process and hands it the file as a stream, never as a path.
//! Windows' decoders are tried first; what they cannot read goes to FFmpeg, one step
//! further contained.
#![cfg(windows)]
#[path = "../../src/media.rs"]
mod media;
#[path = "../../src/reorder.rs"]
mod reorder;
#[path = "../../src/sandbox.rs"]
mod sandbox;
#[path = "../../src/still.rs"]
mod still;

use std::{cell::OnceCell, ffi::c_void, panic::{catch_unwind, AssertUnwindSafe}, path::PathBuf};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Gdi::*, Imaging::*},
        Media::MediaFoundation::*,
        System::{Com::*, LibraryLoader::*},
        UI::Shell::{PropertiesSystem::*, *},
    },
};


/// Also written by Negah when it registers the handler.
const CLSID: GUID = GUID::from_u128(0x8a7c3e91_5b2d_4f6a_9c1e_3d7b2a4e5f10);

#[implement(IInitializeWithStream, IThumbnailProvider)]
struct Provider(OnceCell<IStream>);

impl IInitializeWithStream_Impl for Provider_Impl {
    fn Initialize(&self, stream: Option<&IStream>, _mode: u32) -> Result<()> {
        let stream = stream.ok_or_else(|| Error::from(E_POINTER))?;
        self.0.set(stream.clone()).map_err(|_| Error::from(ERROR_ALREADY_INITIALIZED.to_hresult()))
    }
}

impl IThumbnailProvider_Impl for Provider_Impl {
    fn GetThumbnail(&self, cx: u32, out: *mut HBITMAP, alpha: *mut WTS_ALPHATYPE) -> Result<()> {
        if out.is_null() || alpha.is_null() {
            return Err(E_POINTER.into());
        }
        let stream = self.0.get().ok_or_else(|| Error::from(E_UNEXPECTED))?;
        let side = cx.clamp(32, 2560);
        let drawn = catch_unwind(AssertUnwindSafe(|| unsafe {
            let (name, len) = describe(stream);
            from_windows(stream, &name, side)
                .or_else(|| from_ffmpeg(stream, len, side))
                .and_then(|(px, w, h)| bitmap(&px, w, h))
        }));
        match drawn {
            Ok(Some(bmp)) => unsafe {
                *out = bmp;
                *alpha = WTSAT_RGB;
                Ok(())
            },
            _ => Err(E_FAIL.into()),
        }
    }
}

/// (file name, length)
unsafe fn describe(stream: &IStream) -> (String, u64) {
    let mut stat = STATSTG::default();
    if stream.Stat(&mut stat, STATFLAG_DEFAULT).is_err() {
        return (String::new(), 0);
    }
    let name = if stat.pwcsName.is_null() { String::new() } else { stat.pwcsName.to_string().unwrap_or_default() };
    CoTaskMemFree(Some(stat.pwcsName.0 as _));
    (name, stat.cbSize)
}

fn read_at(stream: &IStream, at: u64, buf: &mut [u8]) -> bool {
    unsafe {
        if stream.Seek(at as i64, STREAM_SEEK_SET, None).is_err() {
            return false;
        }
        let mut done = 0;
        while done < buf.len() {
            let mut n = 0u32;
            let want = (buf.len() - done).min(1 << 20) as u32;
            if stream.Read(buf[done..].as_mut_ptr() as _, want, Some(&mut n)).is_err() || n == 0 {
                return false;
            }
            done += n as usize;
        }
        true
    }
}

unsafe fn from_windows(stream: &IStream, name: &str, side: u32) -> Option<(Vec<u8>, u32, u32)> {
    media::startup();
    let _ = stream.Seek(0, STREAM_SEEK_SET, None);
    let bytes = MFCreateMFByteStreamOnStreamEx(stream).ok()?;
    if let Ok(a) = bytes.cast::<IMFAttributes>() {
        let _ = a.SetString(&MF_BYTESTREAM_ORIGIN_NAME, &HSTRING::from(name));
    }
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
    still::from_windows(&bytes, &wic, side).map(|s| (s.px, s.w, s.h))
}

/// The folder this DLL is in.
unsafe fn home() -> Option<PathBuf> {
    let mut module = HMODULE::default();
    let here = home as unsafe fn() -> Option<PathBuf>;
    GetModuleHandleExW(
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        PCWSTR(here as *const u16),
        &mut module,
    )
    .ok()?;
    let mut buf = [0u16; 1024];
    let n = GetModuleFileNameW(module, &mut buf) as usize;
    PathBuf::from(String::from_utf16_lossy(&buf[..n])).parent().map(|p| p.to_path_buf())
}

unsafe fn from_ffmpeg(stream: &IStream, len: u64, side: u32) -> Option<(Vec<u8>, u32, u32)> {
    still::from_ffmpeg(len, |at, b| read_at(stream, at, b), &home()?, side)
}

unsafe fn bitmap(px: &[u8], w: u32, h: u32) -> Option<HBITMAP> {
    if px.len() != w as usize * h as usize * 4 {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            // Negative: rows from the top.
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bmp = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
    Some(bmp)
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Option<&IUnknown>, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let provider: IThumbnailProvider = Provider(OnceCell::new()).into();
        unsafe { provider.query(iid, out).ok() }
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(class: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if class.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    if *class != CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory.into();
    factory.query(iid, out)
}

/// Stays loaded for as long as the thumbnail process lives.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
