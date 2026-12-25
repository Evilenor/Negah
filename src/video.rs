//! Hardware-accelerated playback through the Media Foundation Media Engine.
//! Frames are copied into our own texture, so controls can be drawn on top of the picture.
use crate::{decode, gfx::Gfx, media::{self, startup}, probe::{self, Health}, still, stream};
use std::path::Path;
use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Direct2D::{Common::*, *}, Direct3D11::*, Dxgi::{Common::*, IDXGISurface}, Imaging::*},
        Media::MediaFoundation::*,
        System::Com::*,
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
};

pub const WM_MEDIA: u32 = WM_APP + 2;

/// A number for each player, so late news from one that was replaced is told apart.
pub fn next_player() -> u32 {
    static PLAYERS: AtomicU32 = AtomicU32::new(1);
    PLAYERS.fetch_add(1, Relaxed)
}

/// What `WM_MEDIA` carries beside the event: who sent it, and its error code.
pub fn news(player: u32, code: usize) -> LPARAM {
    LPARAM(((player as isize) << 8) | (code & 0xFF) as isize)
}

#[implement(IMFMediaEngineNotify)]
struct Notify(isize, u32);

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, p1: usize, _p2: u32) -> Result<()> {
        unsafe {
            let _ = PostMessageW(HWND(self.0 as _), WM_MEDIA, WPARAM(event as usize), news(self.1, p1));
        }
        Ok(())
    }
}

/// An opened file, ready for the player. Made on a job thread.
pub struct Source {
    stream: IMFByteStream,
    url: String,
    pub partial: bool,
    /// MPEG streams start their clock anywhere; the first picture gives the zero point.
    offset_clock: bool,
}
// Media Foundation byte streams are free-threaded.
unsafe impl Send for Source {}

pub fn source(path: &Path) -> std::result::Result<Source, String> {
    startup();
    let kind = probe::sniff(path).map(str::to_string).unwrap_or_else(|| decode::ext(path));
    let health = probe::health(path, &kind);
    if health == Health::Unplayable {
        return Err("This video is incomplete or damaged: its index is missing. If it is still downloading, it will play when the download finishes.".into());
    }
    // The URL's extension tells Media Foundation which reader to use.
    let named = path.extension().is_some_and(|e| e.eq_ignore_ascii_case(&kind));
    let url = if named || kind.is_empty() { path.to_path_buf() } else { path.with_extension(&kind) };
    // Write sharing lets a file play while a downloader is still writing it.
    let stream = unsafe { MFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_ALLOW_WRITE_SHARING, &decode::wide(path)) }
        .map_err(|e| format!("This file could not be opened ({}).", e.message()))?;
    Ok(Source { stream, url: url.to_string_lossy().into_owned(), partial: health == Health::Partial || decode::is_partial(path), offset_clock: matches!(kind.as_str(), "ts" | "m2ts" | "mts" | "mpg" | "mpeg" | "m2v") })
}

/// Reads the first picture on a thread of its own, for the file named at launch.
pub fn early_poster(path: std::path::PathBuf) -> std::thread::JoinHandle<Option<decode::Peek>> {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        decode::wic_factory().ok().and_then(|w| poster(&w, &path))
    })
}

/// The first picture of a video, read without sound on a loader thread. It is shown
/// at once while the player and the audio device start, which takes far longer.
pub unsafe fn poster(wic: &IWICImagingFactory, path: &Path) -> Option<decode::Peek> {
    startup();
    let first = || {
        let (reader, turn) = media::reader(&named_stream(path)?)?;
        media::still(&reader, turn, wic, 1600)
    };
    let s = first().or_else(|| ffmpeg_still(path, 1600))?;
    let img = decode::Image { w: s.w, h: s.h, frames: vec![decode::Frame { px: s.px, delay: 0 }] };
    Some(decode::Peek { img: std::sync::Arc::new(img), w: s.full_w, h: s.full_h })
}

/// A telling picture of a video for the filmstrip.
pub unsafe fn picture(wic: &IWICImagingFactory, path: &Path, side: u32) -> Option<media::Still> {
    startup();
    named_stream(path).and_then(|s| still::from_windows(&s, wic, side)).or_else(|| ffmpeg_still(path, side))
}

/// Windows chooses its reader by name, so a wrong one is replaced by what the file holds.
unsafe fn named_stream(path: &Path) -> Option<IMFByteStream> {
    let stream = MFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_ALLOW_WRITE_SHARING, &decode::wide(path)).ok()?;
    if let (Some(kind), Ok(a)) = (probe::sniff(path), stream.cast::<IMFAttributes>()) {
        let _ = a.SetString(&MF_BYTESTREAM_ORIGIN_NAME, &HSTRING::from(path.with_extension(kind).as_os_str()));
    }
    Some(stream)
}

fn ffmpeg_still(path: &Path, side: u32) -> Option<media::Still> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let home = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let read = |at, b: &mut [u8]| file.seek(SeekFrom::Start(at)).is_ok() && file.read_exact(b).is_ok();
    let (px, w, h) = still::from_ffmpeg(len, read, &home, side)?;
    Some(media::Still { px, w, h, full_w: w, full_h: h })
}

/// The player for the file on screen: Windows' own, or FFmpeg for what Windows cannot play.
pub enum Video {
    Windows(Engine),
    Ffmpeg(stream::Player),
}

/// The same request, made to whichever player there is.
macro_rules! either {
    ($video:expr, $p:ident => $call:expr) => {
        match $video {
            Video::Windows($p) => $call,
            Video::Ffmpeg($p) => $call,
        }
    };
}

impl Video {
    pub fn is_ffmpeg(&self) -> bool {
        matches!(self, Video::Ffmpeg(_))
    }
    pub fn id(&self) -> u32 {
        match self {
            Video::Windows(e) => e.id,
            Video::Ffmpeg(p) => p.id(),
        }
    }
    pub unsafe fn size(&self) -> (u32, u32) {
        either!(self, p => p.size())
    }
    pub fn started(&self) -> bool {
        either!(self, p => p.started())
    }
    pub unsafe fn tick(&mut self) -> bool {
        either!(self, p => p.tick())
    }
    /// The picture to draw over `w` x `h` pixels, and the piece of it to draw if not all of it.
    pub unsafe fn picture(&mut self, gfx: &Gfx, w: u32, h: u32, part: [f32; 4]) -> Option<(ID2D1Bitmap1, Option<D2D_RECT_F>)> {
        match self {
            Video::Windows(e) => e.picture(gfx, w, h, part).map(|b| (b, None)),
            Video::Ffmpeg(p) => p.picture(gfx, part).map(|(b, r)| (b, Some(r))),
        }
    }
    pub unsafe fn has_audio(&self) -> bool {
        either!(self, p => p.has_audio())
    }
    pub unsafe fn playing(&self) -> bool {
        either!(self, p => p.playing())
    }
    pub unsafe fn toggle(&mut self) {
        either!(self, p => p.toggle())
    }
    pub unsafe fn position(&self) -> f64 {
        either!(self, p => p.position())
    }
    pub unsafe fn duration(&self) -> f64 {
        either!(self, p => p.duration())
    }
    pub unsafe fn seek(&mut self, seconds: f64) {
        either!(self, p => p.seek(seconds))
    }
    pub unsafe fn step_frame(&mut self, forward: bool) {
        either!(self, p => p.step_frame(forward))
    }
    pub unsafe fn set_audio(&mut self, volume: f64, muted: bool) {
        either!(self, p => p.set_audio(volume, muted))
    }
    pub unsafe fn set_rate(&mut self, rate: f64) {
        either!(self, p => p.set_rate(rate))
    }
    pub unsafe fn set_loop(&mut self, on: bool) {
        either!(self, p => p.set_loop(on))
    }
    pub fn invalidate(&mut self) {
        either!(self, p => p.invalidate())
    }
}

/// Windows' own hardware player.
pub struct Engine {
    id: u32,
    engine: IMFMediaEngine,
    _manager: IMFDXGIDeviceManager,
    frame: Option<(ID3D11Texture2D, ID2D1Bitmap1, u32, u32)>,
    pts: i64,
    stale: bool,
    part: [f32; 4],
    /// Stream time of the first picture; `None` until known.
    origin: Option<f64>,
}

impl Engine {
    pub unsafe fn open(window: HWND, d3d: &ID3D11Device, src: &Source) -> Result<Engine> {
        startup();
        let mut token = 0;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.ok_or_else(|| Error::from(E_FAIL))?;
        manager.ResetDevice(d3d, token)?;

        let id = next_player();
        let notify: IMFMediaEngineNotify = Notify(window.0 as isize, id).into();
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 3)?;
        let attrs = attrs.ok_or_else(|| Error::from(E_FAIL))?;
        attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
        attrs.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
        attrs.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
        let factory: IMFMediaEngineClassFactory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
        let engine = factory.CreateInstance(0, &attrs)?;

        let ex: IMFMediaEngineEx = engine.cast()?;
        ex.SetAutoPlay(true)?;
        ex.SetSourceFromByteStream(&src.stream, &BSTR::from(src.url.as_str()))?;
        Ok(Engine { id, engine, _manager: manager, frame: None, pts: -1, stale: true, part: [0.0, 0.0, 1.0, 1.0], origin: (!src.offset_clock).then_some(0.0) })
    }

    pub unsafe fn size(&self) -> (u32, u32) {
        let (mut w, mut h) = (0, 0);
        let _ = self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h));
        (w, h)
    }

    /// False until the player has its first picture.
    pub fn started(&self) -> bool {
        self.pts >= 0
    }

    /// True when a new picture is waiting to be shown.
    pub unsafe fn tick(&mut self) -> bool {
        if let Ok(pts) = self.engine.OnVideoStreamTick() {
            if pts != self.pts && pts >= 0 {
                if self.pts < 0 {
                    crate::mark("v-frame");
                }
                self.pts = pts;
                self.origin.get_or_insert(pts as f64 / 1e7);
                self.stale = true;
                return true;
            }
        }
        false
    }

    /// The `part` of the current picture (left, top, right, bottom as fractions),
    /// scaled by the GPU to exactly w x h.
    pub unsafe fn picture(&mut self, gfx: &Gfx, w: u32, h: u32, part: [f32; 4]) -> Option<ID2D1Bitmap1> {
        if w == 0 || h == 0 {
            return None;
        }
        if part != self.part {
            self.part = part;
            self.stale = true;
        }
        if !matches!(&self.frame, Some(f) if f.2 == w && f.3 == h) {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                ..Default::default()
            };
            let mut tex = None;
            gfx.d3d.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
            let tex = tex?;
            let surface: IDXGISurface = tex.cast().ok()?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let bmp = gfx.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props)).ok()?;
            self.frame = Some((tex, bmp, w, h));
            self.stale = true;
        }
        let (tex, bmp, ..) = self.frame.as_ref()?;
        if self.stale {
            let dst = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
            let black = MFARGB { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbAlpha: 255 };
            let src = MFVideoNormalizedRect { left: part[0], top: part[1], right: part[2], bottom: part[3] };
            if self.engine.TransferVideoFrame(tex, Some(&src), &dst, Some(&black)).is_ok() {
                self.stale = false;
            }
        }
        Some(bmp.clone())
    }

    pub unsafe fn has_audio(&self) -> bool {
        self.engine.HasAudio().as_bool()
    }

    pub unsafe fn playing(&self) -> bool {
        !self.engine.IsPaused().as_bool() && !self.engine.IsEnded().as_bool()
    }
    pub unsafe fn toggle(&self) {
        let _ = if self.playing() { self.engine.Pause() } else { self.engine.Play() };
    }
    pub unsafe fn pause(&self) {
        let _ = self.engine.Pause();
    }
    pub unsafe fn position(&self) -> f64 {
        (self.engine.GetCurrentTime() - self.origin.unwrap_or(0.0)).max(0.0)
    }
    pub unsafe fn duration(&self) -> f64 {
        let d = self.engine.GetDuration();
        if d.is_finite() { d } else { 0.0 }
    }
    pub unsafe fn seek(&mut self, seconds: f64) {
        let _ = self.engine.SetCurrentTime(seconds.clamp(0.0, self.duration().max(0.0)) + self.origin.unwrap_or(0.0));
        self.stale = true;
    }
    pub unsafe fn step_frame(&self, forward: bool) {
        self.pause();
        if let Ok(ex) = self.engine.cast::<IMFMediaEngineEx>() {
            let _ = ex.FrameStep(forward);
        }
    }
    pub unsafe fn set_audio(&self, volume: f64, muted: bool) {
        let _ = self.engine.SetVolume(volume.clamp(0.0, 1.0));
        let _ = self.engine.SetMuted(muted);
    }
    pub unsafe fn set_rate(&self, rate: f64) {
        let _ = self.engine.SetDefaultPlaybackRate(rate);
        let _ = self.engine.SetPlaybackRate(rate);
    }
    pub unsafe fn set_loop(&self, on: bool) {
        let _ = self.engine.SetLoop(on);
    }
    pub fn invalidate(&mut self) {
        self.stale = true;
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}
