//! The few WinRT services Negah calls: on-device OCR, the Share sheet and the lock screen.
//! These waits block, so they run on job threads and never on the UI thread.
use std::{cell::RefCell, path::Path};
use windows::{
    core::*,
    ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager},
    Foundation::{Collections::IIterable, EventRegistrationToken, TypedEventHandler},
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Security::Cryptography::CryptographicBuffer,
    Storage::{IStorageItem, StorageFile, Streams::InMemoryRandomAccessStream},
    System::UserProfile::LockScreen,
    Win32::{Foundation::{E_FAIL, HWND}, UI::Shell::IDataTransferManagerInterop},
};

/// WinRT storage objects are agile (safe on any thread); windows-rs just does not mark them Send.
pub struct Agile<T>(T);
unsafe impl<T> Send for Agile<T> {}
impl<T> Agile<T> {
    fn get(&self) -> &T {
        &self.0
    }
}

pub fn storage_file(path: &Path) -> Result<Agile<StorageFile>> {
    StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.get().map(Agile)
}

/// Text in a picture, read by the Windows OCR engine on this PC.
pub fn read_text(px: Vec<u8>, w: u32, h: u32) -> Result<String> {
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
    let max = OcrEngine::MaxImageDimension()?;
    let (mut px, mut w, mut h) = (px, w, h);
    if w.max(h) > max {
        let (nw, nh) = if w > h { (max, (h as u64 * max as u64 / w as u64).max(1) as u32) } else { ((w as u64 * max as u64 / h as u64).max(1) as u32, max) };
        let img = image::RgbaImage::from_raw(w, h, px).ok_or_else(|| Error::from(E_FAIL))?;
        px = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle).into_raw();
        (w, h) = (nw, nh);
    }
    let buffer = CryptographicBuffer::CreateFromByteArray(&px)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, w as i32, h as i32)?;
    let mut out = Vec::new();
    for line in engine.RecognizeAsync(&bitmap)?.get()?.Lines()? {
        out.push(line.Text()?.to_string());
    }
    Ok(out.join("\r\n"))
}

pub fn lock_screen(picture: &[u8]) -> Result<()> {
    let stream = InMemoryRandomAccessStream::new()?;
    stream.WriteAsync(&CryptographicBuffer::CreateFromByteArray(picture)?)?.get()?;
    stream.Seek(0)?;
    LockScreen::SetImageStreamAsync(&stream)?.get()
}

thread_local! {
    static SHARE: RefCell<Option<(DataTransferManager, EventRegistrationToken)>> = const { RefCell::new(None) };
}

/// Opens the Windows Share sheet for one file. Nothing leaves the PC unless the user picks a target.
pub unsafe fn share(hwnd: HWND, file: Agile<StorageFile>, title: HSTRING) -> Result<()> {
    let interop = factory::<DataTransferManager, IDataTransferManagerInterop>()?;
    let manager: DataTransferManager = interop.GetForWindow(hwnd)?;
    if let Some((old, token)) = SHARE.take() {
        let _ = old.RemoveDataRequested(token);
    }
    let token = manager.DataRequested(&TypedEventHandler::new(move |_, args: &Option<DataRequestedEventArgs>| {
        if let Some(args) = args {
            let data = args.Request()?.Data()?;
            data.Properties()?.SetTitle(&title)?;
            let items: IIterable<IStorageItem> = vec![Some(file.get().cast::<IStorageItem>()?)].try_into()?;
            data.SetStorageItemsReadOnly(&items)?;
        }
        Ok(())
    }))?;
    SHARE.set(Some((manager, token)));
    interop.ShowShareUIForWindow(hwnd)
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "needs the Windows OCR engine; set NEGAH_OCR to a picture of text"]
    fn ocr_reads_text() {
        let img = image::open(std::env::var("NEGAH_OCR").unwrap()).unwrap().to_rgba8();
        let (w, h) = img.dimensions();
        let mut px = img.into_raw();
        px.chunks_exact_mut(4).for_each(|c| c.swap(0, 2));
        let text = super::read_text(px, w, h).unwrap();
        println!("OCR: {text}");
        assert!(text.contains("Negah"));
    }
}
