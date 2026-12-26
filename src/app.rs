//! Application state and commands. Anything that opens a modal loop is returned as `Modal`
//! so it runs while the state is not borrowed.
use crate::{captions, draw::Reveal, embedded, picker, pictures, resume};
use crate::{export::{self, Format}, field::Field, resize::Resize, decode::{self, Image}, defaults, editor::{self, Editor, ASPECTS, STRAIGHTEN}, gfx::*, loader::*, shell, theme::Theme, video::{self, Engine, Video}, anim, stream, jobs::{self, Kind}, probe, winrt, update::{self, Check}, install};
use std::{cell::RefCell, collections::HashMap, path::{Path, PathBuf}, sync::{atomic::{AtomicU32, Ordering::Relaxed}, Arc}, time::Instant};
use windows::{
    core::*,
    Win32::{Foundation::*, Graphics::Direct2D::ID2D1Bitmap1, Media::MediaFoundation::*, UI::{Shell::*, WindowsAndMessaging::*}},
};

/// Largest decoded neighbour worth keeping whole (4 megapixels).
const LIGHT: usize = 16 << 20;
pub const TIMER_SLIDE: usize = 2;
pub const TIMER_UI: usize = 3;
/// Runs only while the support heart is beating.
pub const TIMER_BEAT: usize = 5;
pub const TIMER_CORNER: usize = 6;
/// Its own, so the hint in the other corner cannot put off a frame of the tools.
pub const TIMER_TOOLS: usize = 7;
/// How long "Resumed at ..." offers to start over.
pub const RESUMED_SHOWN: std::time::Duration = std::time::Duration::from_secs(7);
/// Windows' player is given this long to show a picture.
const TIMER_STUCK: usize = 4;

/// A short clip without sound is what messengers call a GIF: it goes round like one.
fn goes_round(seconds: f64) -> bool {
    seconds > 0.0 && seconds <= 15.0
}

/// A soft "lub-dub" every 1.5 s: the heart's scale `t` seconds after it began.
fn heartbeat(t: f32) -> f32 {
    let t = t.rem_euclid(1.5);
    let bump = |from: f32, long: f32, size: f32| {
        let x = (t - from) / long;
        if (0.0..1.0).contains(&x) { size * (std::f32::consts::PI * x).sin() } else { 0.0 }
    };
    1.0 + bump(0.0, 0.34, 0.2) + bump(0.36, 0.3, 0.12)
}

/// False when the person turned animations off in Windows.
pub unsafe fn motion_allowed() -> bool {
    let mut on = BOOL(1);
    let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut BOOL as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    on.as_bool()
}

/// Why FFmpeg is asked to look at a video.
enum Why {
    /// Windows gave up; this is what to say if FFmpeg cannot help either.
    Failed(String),
    /// Windows has shown no picture yet.
    Stuck,
    /// Windows plays the picture without sound.
    Silent,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Fly {
    More,
    Zoom,
    Subs,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Cmd {
    Open, Prev, Next, ZoomIn, ZoomOut, ZoomTo(u32), Fit, Actual, Rotate, Flip, Crop, ApplyCrop, Save, Delete,
    Copy, CopyPath, Print, Share, ScanText, Wallpaper, LockScreen, Rename, Reveal, OpenWith, Info, Film,
    Slideshow, Full, Settings, Menu(Fly), CloseMenu, Edit, EditTab(usize), EditClose, EditReset, EditSave,
    Aspect(usize), Filter(usize), ResetSlider(usize), SetAs, ResizeOpen, ResizeCancel, ResizeSave, ResizeLink, ResizeFocus(u8), ResizeDrop(u8), ResizePick(u8), Minimize, Maximize, Close, PlayPause, Back,
    Fwd, JumpBy(u32), FrameBack, FrameFwd, Mute, Loop, Speed, Theme(u32), Style(u32), Accent(u32), Corners(u32), SetDefault, DismissBanner, Unregister, Welcome, Previews, Item(usize),
    Escape, Block, Privacy, Undo, Redo, Compare, Auto, Spot(bool), Colour(usize), Marker(bool),
    About, Support, CheckUpdate, InstallUpdate, Restart, Link(Link),
    Vanish, Tab(u8), ResumeSet(bool), MenuSet(u8, u8), ForgetPlaces, StartOver, SubOpen, SubToggle, SubTrack(u8), SubShift(i8), SubSet(u8, u8), SubSettings,
    Pick(u8), Choose(u32), FontFile, Fill, Tuck, SubReset,
}

/// The jump lengths offered in Settings, in seconds.
pub const JUMPS: [u32; 6] = [3, 5, 10, 15, 30, 60];
/// How long a jump stays written over the video.
pub const JUMP_SHOWN: std::time::Duration = std::time::Duration::from_millis(900);

fn jump_length(saved: u32) -> u32 {
    if JUMPS.contains(&saved) { saved } else { 5 }
}

/// The fixed addresses the About card opens in the browser.
#[derive(Clone, Copy, PartialEq)]
pub enum Link {
    Source,
    Releases,
    Issues,
    Website,
}

pub enum Modal {
    SubOpen,
    FontOpen,
    OpenDialog,
    /// `original` is the untouched file, when it can simply be copied. `only` offers `format` alone.
    SaveAs { make: editor::Make, name: String, original: Option<PathBuf>, format: Format, only: bool, quality: u8 },
    Recycle(PathBuf),
    Fullscreen,
    Minimize,
    Maximize,
    Close,
    SetDefault,
    Unregister,
    Previews,
}

pub struct Hit {
    pub r: Rect,
    pub cmd: Cmd,
    pub tip: &'static str,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Drag {
    None,
    Pan(f32, f32),
    Seek,
    Volume,
    Zoom,
    Crop(f32, f32),
    MoveCrop(f32, f32),
    Adjust(usize),
    Paint,
    Quality,
}

pub struct App {
    pub hwnd: HWND,
    pub gfx: Gfx,
    pub theme: Theme,
    pub theme_mode: u32,
    pub files: Vec<PathBuf>,
    pub index: usize,
    pub loader: Loader,
    pub cache: HashMap<PathBuf, Arc<Image>>,
    pub errors: HashMap<PathBuf, String>,
    pub thumbs: HashMap<PathBuf, Option<ID2D1Bitmap1>>,
    pub bmp: Option<(usize, ID2D1Bitmap1)>,
    pub frame: usize,
    pub edited: Option<Arc<Image>>,
    pub video: Option<Video>,
    pub video_error: Option<String>,
    pub zoom: Option<f32>,
    pub scale_now: f32,
    pub pan: (f32, f32),
    pub turns: u8,
    pub flip: bool,
    pub crop_mode: bool,
    pub crop: Option<Rect>,
    pub rename: Option<Field>,
    pub full: bool,
    pub info: bool,
    pub film: bool,
    pub settings: bool,
    pub banner: bool,
    pub welcome: bool,
    pub welcome_scroll: f32,
    /// Which of `welcome::COMMON` open here.
    pub common: [bool; 7],
    /// Explorer video previews: installed, and whether their file came along.
    pub previews: bool,
    pub previews_possible: bool,
    pub slideshow: bool,
    pub meta: Vec<(String, String)>,
    pub defaults: (usize, usize),
    pub mouse: (f32, f32),
    pub last_move: Instant,
    pub toast: Option<(String, Instant)>,
    /// Seconds to jump through a video, and the jump being shown: how far, when, which player.
    pub step: u32,
    pub jump: Option<(i32, Instant, u32)>,
    /// Settings: the tab showing, and how tall it was last drawn.
    pub tab: u8,
    pub tab_height: f32,
    /// The video on screen, told apart so that where it is left can be noted.
    print: Option<(PathBuf, resume::Print)>,
    kept: Instant,
    /// The second this video is being picked up at, and since when that is on screen.
    back_at: Option<f64>,
    pub resumed: Option<(f64, Instant)>,
    /// How many videos are remembered.
    pub places: usize,
    pub style: captions::Style,
    pub tracks: Vec<captions::Track>,
    pub track: Option<usize>,
    /// Seconds the subtitles are held back.
    pub delay: f64,
    /// The close button hidden in the corner of a full screen.
    pub corner: Reveal,
    /// The tools hidden in the other corner of a full screen.
    pub tools: Reveal,
    /// Picture subtitles drawn last, decoded.
    pub art: RefCell<Vec<(usize, Vec<(ID2D1Bitmap1, pictures::Art)>)>>,
    /// The list on screen (0 none, else one of `picker`'s), and what was typed into it.
    pub pick: u8,
    pub pick_scroll: f32,
    pub find: String,
    pub families: Vec<String>,
    /// Counts the files shown, so reading subtitles out of an earlier one stops.
    reading: Arc<AtomicU32>,
    /// No subtitles were chosen by hand for this video yet.
    auto_track: bool,
    /// When full screen began to point out its corner.
    pub corner_hint: Option<Instant>,
    /// Maximum privacy is on.
    pub private: bool,
    /// Opened with "Open privately": stays private whatever the switch says.
    pub locked: bool,
    /// The playlist is files chosen together, not a folder.
    picked: bool,
    /// Kept apart from the side panels, which are drawn behind Settings.
    pub settings_scroll: f32,
    /// When "Turn off" was first clicked: turning it off takes a second click.
    pub privacy_armed: Option<Instant>,
    /// The About card is showing.
    pub about: bool,
    pub about_scroll: f32,
    /// What the last update check found.
    pub update: Check,
    /// When the heart began to beat; None while it is still.
    pub beat: Option<Instant>,
    /// Windows' "show animations" setting.
    pub lively: bool,
    pub born: Instant,
    /// The app icon, for the About card.
    pub logo: Option<ID2D1Bitmap1>,
    pub hits: Vec<Hit>,
    pub canvas: Rect,
    pub image_rect: Rect,
    pub seek_bar: Rect,
    pub volume_bar: Rect,
    pub zoom_bar: Rect,
    pub drag: Drag,
    pub volume: f64,
    pub muted: bool,
    pub rate: f64,
    pub looping: bool,
    pub editor: Option<Editor>,
    /// Set by "--edit": open the editor once the picture has been read.
    pub edit_next: bool,
    pub resize: Option<Resize>,
    /// The "Set as" side menu is showing.
    pub sub: bool,
    pub fly: Option<Fly>,
    pub fly_at: Option<(f32, f32)>,
    pub sliders: Vec<(Rect, usize)>,
    /// Buttons that did not fit in the bars this frame; the "…" menu lists them.
    pub overflow: Vec<Cmd>,
    pub menu_scroll: f32,
    pub panel_scroll: f32,
    pub panel_box: Rect,
    /// Brush points of the stroke being drawn, as fractions of the picture.
    pub stroke: Vec<(f32, f32)>,
    pub ink: usize,
    pub marker: bool,
    pub erasing: bool,
    /// First looks standing in for pictures still being read.
    pub peeks: HashMap<PathBuf, Arc<decode::Peek>>,
    warm: crate::warm::Warm,
    /// The first picture being read for the video named at launch.
    pub early: Option<(PathBuf, std::thread::JoinHandle<Option<decode::Peek>>)>,
    /// The scale at which the current picture or video just fits.
    pub fit: f32,
    comparing: bool,
    scan: u32,
    pub size: Option<u64>,
    /// The current file is a video.
    pub clip: bool,
    /// Plays whatever on screen moves frame by frame.
    player: Option<crate::anim::Player>,
    live: Option<(PathBuf, Arc<Image>)>,
    partial: bool,
    resume: Option<f64>,
    retries: u8,
}

impl App {
    pub unsafe fn new(hwnd: HWND, w: u32, h: u32, loader: Loader) -> Result<App> {
        let theme_mode = defaults::get_u32("Theme", 0);
        loader.set_window(hwnd);
        let empty = rect(0.0, 0.0, 0.0, 0.0);
        let mut app = App {
            private: false, locked: false, picked: false, privacy_armed: None, settings_scroll: 0.0, about: false, about_scroll: 0.0, update: Check::Idle, beat: None, lively: motion_allowed(), born: Instant::now(), logo: None,
            hwnd, gfx: Gfx::new(hwnd, w, h)?, theme: Theme::load(theme_mode), theme_mode,
            files: Vec::new(), index: 0, loader, cache: HashMap::new(), errors: HashMap::new(), thumbs: HashMap::new(),
            bmp: None, frame: 0, edited: None, video: None, video_error: None,
            zoom: None, scale_now: 1.0, pan: (0.0, 0.0), turns: 0, flip: false, crop_mode: false, crop: None, rename: None,
            full: false, info: false, film: defaults::get_u32("Filmstrip", 1) != 0, settings: false,
            banner: false, slideshow: false, meta: Vec::new(), defaults: (0, 0),
            welcome: false, welcome_scroll: 0.0, common: [false; 7], previews: false, previews_possible: defaults::previews_possible(),
            peeks: HashMap::new(), warm: crate::warm::Warm::new(), early: None, fit: 1.0, overflow: Vec::new(), menu_scroll: 0.0, panel_scroll: 0.0, panel_box: empty, stroke: Vec::new(), ink: 2, marker: false, erasing: false, comparing: false, mouse: (-1.0, -1.0), last_move: Instant::now(), toast: None, jump: None, step: jump_length(defaults::get_u32("Jump", 5)), hits: Vec::new(),
            tab: 0, tab_height: 0.0, print: None, kept: Instant::now(), back_at: None, resumed: None, places: 0, style: captions::Style::load(), tracks: Vec::new(), track: None, delay: 0.0, corner: Reveal::default(), tools: Reveal::default(), art: Default::default(), pick: 0, pick_scroll: 0.0, find: String::new(), families: Vec::new(), reading: Default::default(), auto_track: true, corner_hint: None,
            canvas: empty, image_rect: empty, seek_bar: empty, volume_bar: empty, zoom_bar: empty, drag: Drag::None,
            volume: defaults::get_u32("Volume", 80) as f64 / 100.0,
            muted: defaults::get_u32("Muted", 0) != 0,
            rate: 1.0,
            looping: defaults::get_u32("Loop", 0) != 0,
            editor: None, edit_next: false, resize: None, sub: false, fly: None, fly_at: None, sliders: Vec::new(),
            scan: 0, size: None, player: None, live: None, clip: false, partial: false, resume: None, retries: 0,
        };
        // Before the window is first shown, so it is never capturable for a moment.
        if crate::privacy::is_on() {
            app.set_private(true);
        }
        Ok(app)
    }

    unsafe fn set_private(&mut self, on: bool) {
        (self.private, self.privacy_armed) = (on, None);
        (self.fly, self.sub) = (None, false);
        if !crate::privacy::shield(self.hwnd, on) && on {
            self.say("Windows could not hide this window from capture");
        }
    }

    pub unsafe fn lock_private(&mut self) {
        self.locked = true;
        self.set_private(true);
    }

    /// Another Negah window may have flipped the switch.
    pub unsafe fn sync_privacy(&mut self) {
        let on = self.locked || crate::privacy::is_on();
        if on != self.private {
            self.set_private(on);
        }
    }

    pub fn path(&self) -> Option<&PathBuf> {
        self.files.get(self.index)
    }
    pub fn image(&self) -> Option<Arc<Image>> {
        let path = self.path();
        // An animation shows the frame its player reached, not the first one kept in the cache.
        let live = || self.live.as_ref().filter(|l| Some(&l.0) == path).map(|l| l.1.clone());
        self.edited.clone().or_else(live).or_else(|| path.and_then(|p| self.cache.get(p).cloned()))
    }
    pub fn peek(&self) -> Option<Arc<decode::Peek>> {
        self.path().and_then(|p| self.peeks.get(p).cloned())
    }
    pub fn playing(&self) -> bool {
        self.video.as_ref().is_some_and(|v| unsafe { v.playing() })
    }
    pub fn say(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
    }

    /// The heart's size right now, as a factor of its resting size.
    pub fn pulse(&self) -> f32 {
        self.beat.map_or(1.0, |from| heartbeat(from.elapsed().as_secs_f32()))
    }

    /// The heart beats once at launch, while pointed at and while the About card is up.
    /// Its timer runs only then, so a still window costs nothing.
    pub unsafe fn keep_time(&mut self) {
        let (x, y) = self.mouse;
        let pointed = self.hits.iter().any(|h| h.cmd == Cmd::Support && contains(&h.r, x, y));
        let wanted = self.lively && (pointed || self.about || self.born.elapsed().as_secs_f32() < 1.4);
        if wanted && self.beat.is_none() {
            self.beat = Some(Instant::now());
            SetTimer(self.hwnd, TIMER_BEAT, 16, None);
        } else if !wanted && self.beat.take().is_some() {
            let _ = KillTimer(self.hwnd, TIMER_BEAT);
        }
    }

    /// Opens one of the program's own fixed addresses in the browser.
    /// The download has ended. Installing it is a write, so closing waits for it.
    fn install_update(&mut self, version: String, got: Option<(Vec<u8>, Vec<u8>)>) {
        let Some((zip, signature)) = got else {
            self.update = Check::NotInstalled("The download did not finish.");
            return;
        };
        jobs::run(self.hwnd, Kind::Write, move || {
            let done = match std::env::current_exe() {
                Ok(exe) => install::apply(&zip, &signature, &version, &exe),
                Err(_) => Err("Negah's folder cannot be changed."),
            };
            Box::new(move |a: &mut App| match done {
                Ok(()) => {
                    a.say(format!("Negah {version} is installed. Restart to use it."));
                    a.update = Check::Installed(version);
                }
                Err(why) => a.update = Check::NotInstalled(why),
            })
        });
    }

    fn browse(&mut self, address: &'static str) {
        jobs::run(self.hwnd, Kind::Shell, move || {
            let ok = unsafe { shell::browse(address) };
            Box::new(move |a: &mut App| {
                if !ok {
                    a.say(format!("Open this address in your browser: {address}"));
                }
            })
        });
    }

    /// Shows the file at once; the rest of its folder is listed in the background.
    pub unsafe fn open(&mut self, path: PathBuf) {
        if self.welcome {
            self.close_welcome();
        }
        let path = std::path::absolute(&path).unwrap_or(path);
        let folder = path.is_dir();
        self.files = if folder { Vec::new() } else { vec![path.clone()] };
        self.picked = false;
        self.index = 0;
        self.cache.clear();
        self.peeks.clear();
        self.errors.clear();
        self.scan = self.scan.wrapping_add(1);
        self.show();
        let id = self.scan;
        jobs::run(self.hwnd, Kind::Shell, move || {
            let files = folder_list(&path, folder);
            Box::new(move |a: &mut App| unsafe { a.listed(id, files) })
        });
    }

    /// Several files chosen together are the playlist, not the folder around the first.
    pub unsafe fn open_list(&mut self, files: Vec<PathBuf>) {
        let Some(first) = files.first().cloned() else { return };
        self.open(first);
        if files.len() > 1 {
            // The folder listing `open` asked for is no longer wanted.
            self.scan = self.scan.wrapping_add(1);
            (self.files, self.picked) = (files, true);
            self.prefetch();
        }
    }

    unsafe fn listed(&mut self, id: u32, mut files: Vec<PathBuf>) {
        if id != self.scan {
            return;
        }
        let current = self.path().cloned();
        if let Some(c) = &current {
            if !files.contains(c) {
                files.insert(0, c.clone());
            }
        }
        self.index = current.as_ref().and_then(|c| files.iter().position(|p| p == c)).unwrap_or(0);
        self.files = files;
        if current.is_none() {
            self.show();
        } else {
            self.prefetch();
        }
    }

    pub unsafe fn show(&mut self) {
        self.keep_place();
        self.zoom = None;
        self.pan = (0.0, 0.0);
        self.turns = 0;
        self.flip = false;
        self.edited = None;
        self.editor = None;
        self.edit_next = false;
        self.fly = None;
        self.crop = None;
        self.crop_mode = false;
        self.rename = None;
        self.resize = None;
        self.sub = false;
        self.bmp = None;
        self.frame = 0;
        self.player = None;
        self.live = None;
        self.video = None;
        self.video_error = None;
        (self.print, self.back_at, self.resumed) = (None, None, None);
        (self.track, self.delay, self.auto_track, self.pick) = (None, 0.0, true, 0);
        self.tracks.clear();
        self.art.borrow_mut().clear();
        self.reading.fetch_add(1, Relaxed);
        self.size = None;
        self.clip = false;
        self.partial = false;
        self.resume = None;
        self.retries = 0;
        self.rate = 1.0;
        let _ = KillTimer(self.hwnd, TIMER_STUCK);
        // The window title stays "Negah": other programs can read titles, so no file name goes there.
        let Some(path) = self.path().cloned() else { return };
        self.errors.remove(&path);
        // A download with a temporary name is recognised by its first bytes.
        // Messengers and sites often hand out a video under a GIF's name.
        let disguised = decode::ext(&path) == "gif" && probe::sniff(&path).is_some();
        self.clip = disguised || decode::is_video(&path) || (!decode::is_supported(&path) && probe::sniff(&path).is_some());
        if self.clip {
            self.open_video(0.0);
            self.find_captions();
        }
        let p = path.clone();
        jobs::run(self.hwnd, Kind::Work, move || {
            let size = std::fs::metadata(&p).ok().map(|m| m.len());
            Box::new(move |a: &mut App| {
                if a.path() == Some(&p) {
                    a.size = size;
                }
            })
        });
        self.prefetch();
        self.animate();
        if self.info {
            self.read_meta();
        }
    }

    /// Current first, then the neighbours so arrow keys feel instant.
    unsafe fn prefetch(&mut self) {
        let n = self.files.len();
        if n == 0 {
            return;
        }
        let near: Vec<PathBuf> = [0, 1, n - 1].iter().map(|d| self.files[(self.index + d) % n].clone()).collect();
        let current = self.path().cloned();
        let here = |p: &PathBuf| Some(p) == current.as_ref();
        self.wake();
        // JPEGs and GIFs have a quick first look, so a large neighbour is held only as that
        // until it is opened. This keeps memory low without making the arrows wait.
        let looks = |p: &PathBuf| matches!(decode::ext(p).as_str(), "jpg" | "jpeg" | "jpe" | "jfif" | "gif");
        self.cache.retain(|p, i| near.contains(p) && (here(p) || !looks(p) || i.bytes() <= LIGHT));
        self.peeks.retain(|p, _| near.contains(p));
        let mut want: Vec<Want> = Vec::new();
        for p in &near {
            if self.cache.contains_key(p) || want.iter().any(|w| &w.path == p) {
                continue;
            }
            // A video only ever needs its first picture.
            if decode::is_video(p) {
                // The one being opened reads its own first picture, ahead of its player.
                if !here(p) && !self.peeks.contains_key(p) {
                    want.push(Want { path: p.clone(), full: false, peek: true });
                }
                continue;
            }
            if self.clip && here(p) {
                continue;
            }
            let (full, peek) = (here(p) || !looks(p), !self.peeks.contains_key(p));
            if full || peek {
                want.push(Want { path: p.clone(), full, peek });
            }
        }
        self.loader.want(want);
    }

    /// Opens the audio output ahead of a video that is showing or one step away.
    pub fn wake(&self) {
        // A player that is still loading is opening the output itself; a second
        // opener at that moment only slows the first picture.
        if self.clip && self.video.is_none() && self.video_error.is_none() {
            return;
        }
        let n = self.files.len();
        if n > 0 && (self.clip || [0, 1, n - 1].iter().any(|d| decode::is_video(&self.files[(self.index + d) % n]))) {
            self.warm.set(true);
        }
    }

    /// Lets the audio output go, so an unused window never keeps the PC awake.
    pub fn rest(&self) {
        self.warm.set(false);
    }

    /// Opens the file off the UI thread, then attaches the player if it is still shown.
    unsafe fn open_video(&mut self, start: f64) {
        self.video = None;
        self.video_error = None;
        let Some(path) = self.path().cloned() else { return };
        self.resume = (start > 0.0).then_some(start);
        (self.back_at, self.resumed) = (None, None);
        let recall = !self.private && !self.slideshow && resume::enabled();
        crate::mark("v-open");
        // The first picture is read before the player exists: while the player loads,
        // Media Foundation holds up other readers for as long as the audio takes.
        let look = !self.peeks.contains_key(&path);
        let early = self.early.take().filter(|e| e.0 == path).map(|e| e.1);
        jobs::run(self.hwnd, Kind::Work, move || {
            let found = video::source(&path);
            // Waited for here, so it is in hand before the player starts.
            let early = early.and_then(|t| t.join().ok().flatten());
            let first = early.or_else(|| (look && found.is_ok())
                .then(|| std::panic::catch_unwind(|| unsafe { decode::wic_factory().ok().and_then(|w| video::poster(&w, &path)) }).ok().flatten())
                .flatten());
            let print = recall.then(|| resume::print(&path)).flatten();
            let left = print.as_ref().filter(|_| start == 0.0).and_then(|p| unsafe { resume::find(p) });
            Box::new(move |a: &mut App| unsafe {
                if a.path() == Some(&path) && a.video.is_none() {
                    a.print = print.map(|p| (path.clone(), p));
                    if left.is_some() {
                        (a.resume, a.back_at) = (left, left);
                    }
                }
                if let Some(p) = first.filter(|_| a.path() == Some(&path)) {
                    a.bmp = None;
                    a.peeks.insert(path.clone(), Arc::new(p));
                }
                a.video_ready(path, found)
            })
        });
    }

    unsafe fn video_ready(&mut self, path: PathBuf, found: std::result::Result<video::Source, String>) {
        if self.path() != Some(&path) || self.video.is_some() {
            return;
        }
        crate::mark("v-source");
        let opened = found.and_then(|s| {
            self.partial = s.partial;
            Engine::open(self.hwnd, &self.gfx.d3d, &s).map_err(|e| format!("This video could not be opened ({}).", e.message()))
        });
        crate::mark("v-engine");
        match opened {
            Ok(v) => {
                let mut v = Video::Windows(v);
                v.set_audio(self.volume, self.muted);
                v.set_loop(self.looping || gif_clip(&path));
                self.video = Some(v);
                SetTimer(self.hwnd, TIMER_STUCK, 4000, None);
                if self.partial && self.resume.is_none() {
                    self.say("Partly downloaded: playing what is here");
                }
            }
            Err(e) => {
                if !self.try_ffmpeg(Why::Failed(e.clone())) {
                    self.video_error = Some(e);
                }
            }
        }
    }

    /// Sets the picture moving, if it is one that moves. A video that turns out to be a GIF
    /// by another name is handed over in `stream_ready` instead.
    pub unsafe fn animate(&mut self) {
        if self.clip {
            return;
        }
        let Some(path) = self.path().cloned() else { return };
        if self.player.as_ref().is_some_and(|p| p.path == path) {
            return;
        }
        let Some(image) = self.cache.get(&path).filter(|i| i.animated()) else { return };
        // JPEG XL arrives with all its frames; the others are read as they play.
        let source = if image.frames.len() > 1 { anim::Source::Loaded(image.clone()) } else { anim::Source::Picture };
        self.play_frames(path, source);
    }

    fn play_frames(&mut self, path: PathBuf, source: anim::Source) {
        let mut player = anim::Player::start(path, source, self.hwnd);
        if self.rate != 1.0 {
            player.set_rate(self.rate);
        }
        self.player = Some(player);
    }

    /// Takes the player's next frame. True when the screen has to be drawn again.
    pub fn frame_ready(&mut self) -> bool {
        let current = self.files.get(self.index);
        let Some(p) = self.player.as_mut().filter(|p| current == Some(&p.path)) else { return false };
        let Some(shot) = p.take() else { return false };
        self.live = Some((p.path.clone(), shot.image));
        self.bmp = None;
        true
    }

    /// What can be paused and stepped: a GIF, APNG, animated WebP or short silent video.
    pub fn motion(&self) -> Option<&anim::Player> {
        self.player.as_ref().filter(|p| self.path() == Some(&p.path) && p.len() > 1)
    }
    pub fn motion_mut(&mut self) -> Option<&mut anim::Player> {
        let current = self.files.get(self.index);
        self.player.as_mut().filter(|p| current == Some(&p.path) && p.len() > 1)
    }
    /// A video being shown frame by frame.
    pub fn reel(&self) -> bool {
        self.clip && self.video.is_none() && self.player.is_some()
    }
    /// Lets go of the file, so it can be renamed or deleted.
    pub fn stop_motion(&mut self) {
        self.player = None;
    }

    pub unsafe fn loaded(&mut self) {
        for done in self.loader.drain() {
            match done {
                Done::Full(p, Ok(img)) => {
                    let current = self.path() == Some(&p);
                    self.peeks.remove(&p);
                    self.cache.insert(p, img);
                    if current {
                        self.bmp = None;
                        self.animate();
                        if self.info {
                            self.read_meta();
                        }
                    }
                }
                Done::Peek(p, look) => {
                    if !self.cache.contains_key(&p) {
                        if self.path() == Some(&p) {
                            self.bmp = None;
                        }
                        self.peeks.insert(p, look);
                    }
                }
                Done::Full(p, Err(e)) => {
                    self.peeks.remove(&p);
                    self.errors.insert(p, e);
                }
                Done::Thumb(p, t) => {
                    let b = t.and_then(|(px, w, h)| self.gfx.bitmap(&px, w, h).ok());
                    self.thumbs.insert(p, b);
                }
            }
        }
        if self.edit_next && self.image().is_some() {
            self.edit_next = false;
            self.enter_edit(1);
        }
    }

    pub unsafe fn timer(&mut self, id: usize) {
        match id {
            // Each tick only asks for the next frame.
            TIMER_BEAT => {}
            // One frame of the corner button easing in; drawing asks for the next.
            TIMER_CORNER => {
                let _ = KillTimer(self.hwnd, TIMER_CORNER);
            }
            TIMER_TOOLS => {
                let _ = KillTimer(self.hwnd, TIMER_TOOLS);
            }
            TIMER_SLIDE => {
                // Someone looking at one frame is not hurried along.
                if !self.playing() && !self.motion().is_some_and(|p| !p.playing()) {
                    self.step(1);
                }
            }
            TIMER_STUCK => {
                let _ = KillTimer(self.hwnd, TIMER_STUCK);
                if matches!(&self.video, Some(v) if !v.is_ffmpeg() && !v.started()) {
                    self.try_ffmpeg(Why::Stuck);
                }
            }
            _ => {
                if self.toast.as_ref().is_some_and(|t| t.1.elapsed().as_secs() >= 3) {
                    self.toast = None;
                }
                if self.jump.is_some_and(|j| j.1.elapsed() >= JUMP_SHOWN) {
                    self.jump = None;
                }
                if self.resumed.is_some_and(|r| r.1.elapsed() >= RESUMED_SHOWN) {
                    self.resumed = None;
                }
                // Kept while playing too, so a power cut loses seconds and not the place.
                if self.kept.elapsed().as_secs() >= 10 && self.playing() {
                    self.keep_place();
                }
            }
        }
    }

    /// News from a player. One that has since been replaced is no longer listened to.
    pub unsafe fn media_event(&mut self, event: u32, code: usize, player: u32) {
        let Some(ffmpeg) = self.video.as_ref().filter(|v| v.id() == player).map(|v| v.is_ffmpeg()) else { return };
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            let Some(v) = &self.video else { return };
            let (at, end, started) = (v.position(), v.duration(), v.started());
            if at > 0.5 && started && !ffmpeg {
                // It was playing: a damaged stretch, or the end of what has been downloaded.
                if !self.partial && self.retries < 3 && at + 3.0 < end {
                    self.retries += 1;
                    self.say("Skipping a damaged part");
                    self.open_video(at + 3.0);
                } else {
                    self.say("The rest of this video is missing or damaged");
                }
                return;
            }
            let e = self.path().map(|p| decode::ext(p)).unwrap_or_default();
            let why: String = match code {
                _ if self.partial => "This video is only partly downloaded: there is not enough of it to play yet.".into(),
                4 if stream::available().is_none() => format!("Windows cannot play this .{e} video. Installing FFmpeg adds support for it."),
                _ => "This video is damaged and cannot be played.".into(),
            };
            self.video = None;
            let _ = KillTimer(self.hwnd, TIMER_STUCK);
            if ffmpeg || !self.try_ffmpeg(Why::Failed(why.clone())) {
                self.video_error = Some(why);
            }
        } else if event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32 {
            crate::mark("v-meta");
            self.wake();
            if let (Some(t), Some(v)) = (self.resume.take(), &mut self.video) {
                v.seek(t);
                if self.back_at == Some(t) {
                    self.resumed = Some((t, Instant::now()));
                }
            }
            let slideshow = self.slideshow || self.picked;
            if let Some(v) = self.video.as_mut().filter(|v| !v.has_audio()) {
                if !slideshow && goes_round(v.duration()) {
                    v.set_loop(true);
                }
                self.try_ffmpeg(Why::Silent);
            }
        } else if let Some(v) = &mut self.video {
            v.invalidate();
            if event == MF_MEDIA_ENGINE_EVENT_ENDED.0 as u32 && (self.slideshow || self.picked && self.index + 1 < self.files.len()) {
                self.step(1);
            }
        }
    }

    /// Asks FFmpeg about the file, off the UI thread. False when FFmpeg is not there.
    unsafe fn try_ffmpeg(&mut self, why: Why) -> bool {
        if stream::available().is_none() {
            return false;
        }
        let Some(path) = self.path().cloned() else { return false };
        jobs::run(self.hwnd, Kind::Work, move || {
            let found = stream::probe(&path);
            let reel = found.as_ref().filter(|f| f.silent() && goes_round(f.info.duration)).and_then(stream::Reel::new);
            Box::new(move |a: &mut App| unsafe { a.stream_ready(path, found, reel, why) })
        });
        true
    }

    /// Swaps in FFmpeg's player, if it can do better than Windows did.
    unsafe fn stream_ready(&mut self, path: PathBuf, found: Option<stream::Found>, reel: Option<stream::Reel>, why: Why) {
        if self.path() != Some(&path) {
            return;
        }
        // Already taken frame by frame: a second answer (from the stuck timer, say) would
        // start it over and undo a pause.
        if self.reel() {
            return;
        }
        // A short silent video is a GIF by another name: it gets a GIF's controls.
        if let Some(reel) = reel.filter(|_| !self.slideshow && !matches!(self.video, Some(Video::Ffmpeg(_)))) {
            let _ = KillTimer(self.hwnd, TIMER_STUCK);
            (self.video, self.video_error, self.resume, self.bmp) = (None, None, None, None);
            self.play_frames(path, anim::Source::Clip(reel));
            return;
        }
        let windows = match &self.video {
            Some(Video::Ffmpeg(_)) => return,
            Some(Video::Windows(e)) => Some(e),
            None => None,
        };
        let found = found.filter(|f| {
            f.info.video
                && match why {
                    Why::Failed(_) => true,
                    Why::Stuck => windows.is_some_and(|e| !e.started()),
                    Why::Silent => f.info.audio && windows.is_some_and(|e| !e.has_audio()),
                }
        });
        let Some(found) = found else {
            if let (Why::Failed(message), None) = (why, &self.video) {
                self.video_error = Some(message);
            }
            return;
        };
        let round = !found.info.audio && goes_round(found.info.duration) && !self.slideshow && !self.picked;
        let resume = self.resume.take();
        if let Some(t) = resume.filter(|t| self.back_at == Some(*t)) {
            self.resumed = Some((t, Instant::now()));
        }
        let at = self.video.as_ref().map(|v| v.position()).filter(|p| *p > 0.0).or(resume).unwrap_or(0.0);
        let _ = KillTimer(self.hwnd, TIMER_STUCK);
        let mut video = Video::Ffmpeg(stream::Player::new(self.hwnd, found, at));
        video.set_audio(self.volume, self.muted);
        video.set_loop(self.looping || gif_clip(&path) || round);
        video.set_rate(self.rate);
        self.video_error = None;
        self.video = Some(video);
        self.wake();
    }

    /// Notes where the video is, or drops the note once it is as good as finished.
    pub unsafe fn keep_place(&mut self) {
        self.kept = Instant::now();
        let (Some((_, print)), Some(v)) = (&self.print, &self.video) else { return };
        // Nothing is learned before the first picture, or on the way to a remembered place.
        if self.private || self.slideshow || self.resume.is_some() || !v.started() {
            return;
        }
        resume::keep(print, resume::worth(v.position(), v.duration()));
    }

    /// Subtitle files lying with this video and the tracks inside it, read off the UI thread.
    pub fn find_captions(&mut self) {
        let Some(path) = self.path().cloned().filter(|_| self.clip) else { return };
        let code = self.style.code;
        let video = path.clone();
        jobs::run(self.hwnd, Kind::Work, move || {
            let found: Vec<captions::Track> = captions::beside(&video).iter().flat_map(|p| captions::load(p, code)).collect();
            Box::new(move |a: &mut App| a.captions_found(video, found))
        });
        // A long film takes a while to go through: lines arrive as they are read.
        let (reading, mine, window) = (self.reading.clone(), self.reading.load(Relaxed), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            embedded::read(&path, |tracks| {
                if reading.load(Relaxed) != mine {
                    return false;
                }
                let video = path.clone();
                jobs::send(window, Box::new(move |a: &mut App| a.embedded_found(video, tracks)));
                true
            })
        });
    }

    fn chosen(&self) -> Option<(PathBuf, u64)> {
        self.track.and_then(|i| self.tracks.get(i)).map(|t| (t.path.clone(), t.id))
    }

    /// Keeps the chosen track chosen as the list grows. Until the person picks one, a file
    /// lying with the video comes first, then the best track inside it.
    fn settle(&mut self, chosen: Option<(PathBuf, u64)>) {
        self.track = chosen.and_then(|(path, id)| self.tracks.iter().position(|t| t.path == path && t.id == id));
        if self.auto_track && self.style.on {
            self.track = self.usual_track();
        }
    }

    /// The track taken when nobody has chosen: a file lying with the video, else the best inside it.
    pub fn usual_track(&self) -> Option<usize> {
        let video = self.path();
        (0..self.tracks.len()).min_by_key(|&i| {
            let inside = Some(&self.tracks[i].path) == video;
            (inside, if inside { self.tracks[i].wish() } else { 0 })
        })
    }

    /// The tracks in the order they are offered: the usual one first, so it is never lost.
    pub fn listed_tracks(&self) -> Vec<usize> {
        let usual = self.usual_track();
        usual.into_iter().chain((0..self.tracks.len()).filter(|i| Some(*i) != usual)).collect()
    }

    /// Grows the picture until nothing black is left around it; a second time goes back.
    fn fill_screen(&mut self) {
        let (c, r) = (self.canvas, self.image_rect);
        let (rw, rh) = (r.right - r.left, r.bottom - r.top);
        if rw < 1.0 || rh < 1.0 {
            return;
        }
        let more = ((c.right - c.left) / rw).max((c.bottom - c.top) / rh);
        let filled = self.zoom.is_some() && (more - 1.0).abs() < 0.005;
        self.zoom = (!filled).then(|| self.scale_now * more);
        self.pan = (0.0, 0.0);
    }

    fn captions_found(&mut self, path: PathBuf, found: Vec<captions::Track>) {
        if self.path() != Some(&path) {
            return;
        }
        let chosen = self.chosen();
        for t in found {
            if !self.tracks.iter().any(|x| x.path == t.path && x.id == t.id) {
                self.tracks.push(t);
            }
        }
        self.settle(chosen);
    }

    fn embedded_found(&mut self, path: PathBuf, found: Vec<captions::Track>) {
        if self.path() != Some(&path) {
            return;
        }
        let chosen = self.chosen();
        self.tracks.retain(|t| t.path != path);
        self.tracks.extend(found);
        self.settle(chosen);
    }

    /// Reads the files again, after the encoding was changed.
    unsafe fn reread(&mut self) {
        let video = self.path().cloned();
        let code = self.style.code;
        for t in self.tracks.iter_mut().filter(|t| Some(&t.path) != video.as_ref()) {
            if let Some(again) = captions::load(&t.path, code).into_iter().find(|x| x.id == t.id) {
                *t = again;
            }
        }
    }

    /// Subtitles on (the best there is) or off.
    unsafe fn show_captions(&mut self, on: bool) {
        self.style.set(captions::ON, u8::from(on));
        self.auto_track = on;
        self.track = None;
        self.settle(None);
    }

    /// A file the person chose or dropped.
    pub unsafe fn add_captions(&mut self, file: PathBuf) {
        if !self.clip {
            return self.say("Open a video first, then its subtitles");
        }
        let found = captions::load(&file, self.style.code);
        let Some((path, name)) = found.first().map(|t| (t.path.clone(), t.name.clone())) else { return self.say("No subtitles could be read from that file") };
        self.tracks.retain(|x| x.path != path);
        self.tracks.splice(0..0, found);
        self.style.set(captions::ON, 1);
        (self.track, self.auto_track) = (Some(0), false);
        self.say(format!("Subtitles: {name}"));
    }

    /// A font file of the person's, for subtitles.
    pub unsafe fn use_font_file(&mut self, file: &Path) {
        let file = file.display().to_string();
        match self.gfx.family_of(&file) {
            Some(family) => {
                self.style.set_font(&family, &file);
                self.pick = 0;
                self.say(format!("Subtitle font: {family}"));
            }
            None => self.say("That file could not be read as a font"),
        }
    }

    pub unsafe fn step(&mut self, d: isize) {
        let n = self.files.len() as isize;
        if n > 1 {
            self.index = (self.index as isize + d).rem_euclid(n) as usize;
            self.show();
        }
    }

    pub unsafe fn removed(&mut self, path: &Path) {
        if path.exists() {
            return;
        }
        if let Some(i) = self.files.iter().position(|p| p == path) {
            // A deleted video is not remembered.
            if let Some((_, print)) = self.print.take().filter(|p| p.0 == path) {
                resume::keep(&print, None);
            }
            self.files.remove(i);
            self.cache.remove(path);
            self.thumbs.remove(path);
            self.index = i.min(self.files.len().saturating_sub(1));
            self.show();
            self.say("Moved to Recycle Bin");
        }
    }

    /// One notch of zooming. It stops on "fit" and on 100% on the way past them.
    pub fn zoom_step(&mut self, factor: f32, at: (f32, f32)) {
        let old = self.scale_now;
        let new = old * factor;
        let crosses = |mark: f32| (old < mark * 0.999 && new > mark) || (old > mark * 1.001 && new < mark);
        if crosses(1.0) && (!crosses(self.fit) || (1.0 - old).abs() < (self.fit - old).abs()) {
            self.zoom_to(1.0, at);
        } else if crosses(self.fit) {
            self.zoom = None;
            self.pan = (0.0, 0.0);
            self.scale_now = self.fit;
        } else {
            self.zoom_to(new, at);
        }
    }

    /// A bare first launch opens on the welcome page. A launch with a file shows the file,
    /// and the page waits for the next bare one.
    pub unsafe fn greet(&mut self, bare: bool) {
        self.welcome = bare && defaults::get_u32("Welcomed", 0) == 0;
    }

    pub fn close_welcome(&mut self) {
        (self.welcome, self.banner) = (false, false);
        unsafe {
            defaults::set_u32("Welcomed", 1);
            defaults::mark_asked();
        }
    }

    /// Asks Windows which file types open here. It takes a while, so never on the UI thread.
    pub fn check_defaults(&mut self) {
        jobs::run(self.hwnd, Kind::Shell, || {
            let found = unsafe { defaults::status() };
            let common = crate::welcome::COMMON.map(|e| unsafe { crate::shell::is_default(e) });
            let previews = unsafe { defaults::previews_installed() };
            Box::new(move |a: &mut App| {
                (a.defaults, a.common, a.previews) = (found, common, previews);
                // Read here: the welcome page may have closed while Windows was answering.
                a.banner = found.0 == 0 && unsafe { !defaults::was_asked() };
            })
        });
    }

    /// The folder may have changed while another window had the focus.
    pub fn rescan(&mut self) {
        let Some(current) = self.path().cloned() else { return };
        if self.editor.is_some() || self.rename.is_some() || self.resize.is_some() {
            return;
        }
        let id = self.scan;
        let chosen = self.picked.then(|| self.files.clone());
        jobs::run(self.hwnd, Kind::Shell, move || {
            // A chosen list stays as chosen: only files that are gone leave it.
            let files = match chosen {
                Some(mut list) => {
                    list.retain(|p| p.exists());
                    list
                }
                None => folder_list(&current, false),
            };
            let gone = !current.exists();
            Box::new(move |a: &mut App| unsafe { a.rescanned(id, &current, files, gone) })
        });
    }

    unsafe fn rescanned(&mut self, id: u32, was: &Path, files: Vec<PathBuf>, gone: bool) {
        if id != self.scan || self.editor.is_some() || files == self.files || self.path().map(PathBuf::as_path) != Some(was) {
            return;
        }
        match files.iter().position(|p| p == was) {
            Some(i) => {
                (self.files, self.index) = (files, i);
                self.prefetch();
            }
            None if gone => {
                self.index = self.index.min(files.len().saturating_sub(1));
                self.files = files;
                self.show();
            }
            None => {}
        }
    }

    pub fn zoom_to(&mut self, new: f32, at: (f32, f32)) {
        let new = new.clamp(0.02, self.fit.max(64.0));
        let cx = (self.canvas.left + self.canvas.right) / 2.0;
        let cy = (self.canvas.top + self.canvas.bottom) / 2.0;
        let r = new / self.scale_now.max(0.0001);
        self.pan = ((at.0 - cx) - (at.0 - cx - self.pan.0) * r, (at.1 - cy) - (at.1 - cy - self.pan.1) * r);
        self.zoom = Some(new);
        self.scale_now = new;
    }
    fn center(&self) -> (f32, f32) {
        ((self.canvas.left + self.canvas.right) / 2.0, (self.canvas.top + self.canvas.bottom) / 2.0)
    }

    fn apply_crop(&mut self) {
        let r = self.image_rect;
        let (Some(s), Some(e)) = (self.crop, self.editor.as_mut()) else { return };
        if width(&r) <= 0.0 || height(&r) <= 0.0 {
            return;
        }
        e.crop((s.left - r.left) / width(&r), (s.top - r.top) / height(&r), width(&s) / width(&r), height(&s) / height(&r));
        self.crop = None;
        self.zoom = None;
        self.pan = (0.0, 0.0);
    }

    /// Width / height the crop box is locked to, if any.
    pub fn aspect_ratio(&self) -> Option<f32> {
        let e = self.editor.as_ref()?;
        match ASPECTS[e.aspect].1 {
            r if r > 0.0 => Some(r),
            r if r < 0.0 => Some(e.proxy.w as f32 / e.proxy.h as f32),
            _ => None,
        }
    }

    fn sync_edit(&mut self) {
        self.crop_mode = self.editor.as_ref().is_some_and(|e| e.tab == 0);
        self.stroke.clear();
        self.comparing = false;
        self.crop = None;
        self.zoom = None;
        self.pan = (0.0, 0.0);
    }

    unsafe fn enter_edit(&mut self, tab: usize) {
        if let Some(e) = &mut self.editor {
            e.tab = tab;
        } else {
            if !self.clip && self.image().is_none() {
                return self.say("Still loading...");
            }
            let still = !self.clip && self.image().is_some_and(|i| !i.animated());
            let Some(mut img) = self.image().filter(|_| still) else {
                return self.say("Editing works on still pictures");
            };
            if self.turns != 0 || self.flip {
                img = Arc::new(editor::orient(&img, 0, self.turns, self.flip));
                (self.turns, self.flip) = (0, false);
                self.edited = Some(img.clone());
                self.bmp = None;
            }
            self.editor = Some(Editor::new(img, tab));
            self.slideshow = false;
            let _ = KillTimer(self.hwnd, TIMER_SLIDE);
        }
        self.sync_edit();
    }

    fn close_edit(&mut self) {
        self.editor = None;
        self.edited = None;
        self.bmp = None;
        self.sync_edit();
    }

    /// Ends an edit action: one undo step per click, drag or stroke.
    pub fn commit_edit(&mut self) {
        if self.drag == Drag::None {
            if let Some(e) = &mut self.editor {
                e.commit();
            }
        }
    }

    /// Shows the untouched picture while the button is held.
    pub fn compare(&mut self, on: bool) {
        let Some(e) = &mut self.editor else { return };
        if on {
            self.edited = Some(e.before());
            self.bmp = None;
            self.comparing = true;
        } else if self.comparing {
            self.comparing = false;
            e.dirty = true;
        }
    }

    pub fn fraction(&self, x: f32, y: f32) -> (f32, f32) {
        let r = self.image_rect;
        (((x - r.left) / width(&r).max(1.0)).clamp(0.0, 1.0), ((y - r.top) / height(&r).max(1.0)).clamp(0.0, 1.0))
    }

    /// The mouse was released after painting.
    pub fn end_stroke(&mut self) {
        let points = std::mem::take(&mut self.stroke);
        let marker = self.marker;
        let Some(e) = &mut self.editor else { return };
        if points.is_empty() {
            return;
        }
        let draw = e.tab == crate::editor::DRAW;
        e.bake(draw);
        let Some(mask) = e.mask(&points, marker) else { return };
        if draw {
            let c = crate::editor::INKS[self.ink];
            let out = crate::paint::ink(&e.base, &mask, [(c >> 16) as u8, (c >> 8) as u8, c as u8], marker);
            e.replace(out);
            e.commit();
        } else if !self.erasing {
            let (base, spot) = (e.base.clone(), e.spot && mask.w.max(mask.h) as f32 <= e.radius(false) * 5.0);
            self.erasing = true;
            self.say("Removing...");
            jobs::run(self.hwnd, Kind::Work, move || {
                let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    spot.then(|| crate::heal::spot(&base, &mask)).flatten().unwrap_or_else(|| crate::paint::erase(&base, &mask))
                }))
                .ok();
                Box::new(move |a: &mut App| a.erased(base, out))
            });
        }
    }

    fn enhance(&mut self) {
        if self.erasing {
            return;
        }
        let Some(e) = &mut self.editor else { return };
        e.bake(false);
        let base = e.base.clone();
        self.erasing = true;
        self.say("Enhancing...");
        jobs::run(self.hwnd, Kind::Work, move || {
            let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::heal::enhance(&base))).ok();
            Box::new(move |a: &mut App| a.erased(base, out))
        });
    }

    fn erased(&mut self, from: Arc<Image>, out: Option<Image>) {
        self.erasing = false;
        self.toast = None;
        let Some(out) = out else { return self.say("That edit failed. The photo is unchanged.") };
        if let Some(e) = &mut self.editor {
            if Arc::ptr_eq(&e.base, &from) {
                e.replace(out);
                e.commit();
            }
        }
    }

    pub(crate) fn stem(&self) -> String {
        self.path().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The picture exactly as shown, rendered later on a job thread.
    pub(crate) fn export(&self) -> Option<editor::Make> {
        if let Some(e) = &self.editor {
            let (base, look) = (e.base.clone(), e.look);
            return Some(Box::new(move || editor::render(&base, &look)));
        }
        let img = self.image()?;
        let (frame, turns, flip) = (self.frame, self.turns, self.flip);
        Some(Box::new(move || editor::orient(&img, frame, turns, flip)))
    }

    fn save_as(&mut self, suffix: &str) -> Option<Modal> {
        self.apply_crop();
        let make = self.export()?;
        let path = self.path()?.clone();
        let untouched = self.editor.is_none() && self.edited.is_none() && self.turns == 0 && !self.flip && !decode::is_partial(&path);
        let format = Format::of(&decode::ext(&path)).unwrap_or(Format::Png);
        let frame = self.motion().filter(|p| self.editor.is_none() && !p.playing()).map(|p| p.index() + 1);
        let untouched = untouched && frame.is_none();
        let name = match frame {
            Some(n) => format!("{} frame {n}", self.stem()),
            None => format!("{} {suffix}", self.stem()),
        };
        Some(Modal::SaveAs { make, name, original: untouched.then_some(path), format, only: false, quality: export::SAVE_QUALITY })
    }

    pub unsafe fn saved(&mut self, out: &Path, ok: bool) {
        if !ok {
            return self.say("Could not save the picture");
        }
        // The file may have replaced one already read, even the one on screen.
        self.cache.remove(out);
        self.peeks.remove(out);
        self.thumbs.remove(out);
        if self.path().is_some_and(|p| p == out) && self.editor.is_none() {
            self.show();
        } else {
            self.rescan();
        }
        self.say("Saved");
    }

    pub unsafe fn read_meta(&mut self) {
        self.meta.clear();
        let Some(path) = self.path().cloned() else { return };
        let dims = self.image().map(|i| (i.w, i.h));
        jobs::run(self.hwnd, Kind::Work, move || {
            let rows = unsafe { meta_rows(&path, dims) };
            Box::new(move |a: &mut App| {
                if a.path() == Some(&path) {
                    a.meta = rows;
                }
            })
        });
    }

    unsafe fn text_ready(&mut self, text: Option<String>) {
        match text {
            // Privacy may have been switched on while the picture was being read.
            _ if self.private => self.say("Off while Maximum privacy is on"),
            Some(t) if !t.is_empty() => {
                shell::copy_text(self.hwnd, &t);
                self.say(format!("Text copied to the clipboard ({} lines)", t.lines().count()));
            }
            Some(_) => self.say("No text found in this picture"),
            None => self.say("Text recognition is not available on this PC"),
        }
    }

    fn share(&mut self, path: PathBuf) {
        jobs::run(self.hwnd, Kind::Work, move || {
            let file = winrt::storage_file(&path).ok();
            let title = HSTRING::from(path.file_name().unwrap_or_default());
            Box::new(move |a: &mut App| {
                if !file.is_some_and(|f| unsafe { winrt::share(a.hwnd, f, title) }.is_ok()) {
                    a.say("Windows could not open Share");
                }
            })
        });
    }

    fn save_prefs(&self) {
        unsafe {
            defaults::set_u32("Volume", (self.volume * 100.0).round() as u32);
            defaults::set_u32("Muted", self.muted as u32);
            defaults::set_u32("Loop", self.looping as u32);
            defaults::set_u32("Filmstrip", self.film as u32);
            defaults::set_u32("Theme", self.theme_mode);
        }
    }

    pub unsafe fn set_volume(&mut self, v: f64) {
        self.volume = v.clamp(0.0, 1.0);
        self.muted = false;
        if let Some(p) = &mut self.video {
            p.set_audio(self.volume, false);
        }
        self.save_prefs();
    }

    pub unsafe fn commit_rename(&mut self) {
        let (Some(name), Some(old)) = (self.rename.take(), self.path().cloned()) else { return };
        let new = match renamed(&old, &name.text) {
            Ok(Some(new)) => new,
            Ok(None) => return,
            Err(why) => return self.say(why),
        };
        // The player holds the file open, so release it first.
        self.video = None;
        match std::fs::rename(&old, &new) {
            Ok(()) => {
                self.files[self.index] = new;
                self.show();
                self.say("Renamed");
            }
            Err(_) => {
                self.show();
                self.say("Windows would not rename this file");
            }
        }
    }

    pub unsafe fn exec(&mut self, c: Cmd) -> Option<Modal> {
        let path = self.path().cloned();
        let open = self.fly.take();
        // Buttons are hidden too, but shortcuts and anything added later end up here.
        if self.private && crate::privacy::blocks(c) {
            self.sub = false;
            self.say("Off while Maximum privacy is on");
            return None;
        }
        if c == Cmd::SetAs {
            (self.fly, self.sub) = (open, true);
            return None;
        }
        self.sub = false;
        match c {
            Cmd::Menu(f) => {
                self.fly_at = None;
                self.fly = (open != Some(f)).then_some(f);
                self.menu_scroll = 0.0;
                return None;
            }
            Cmd::CloseMenu => return None,
            Cmd::Escape if open.is_some() => return None,
            Cmd::Edit | Cmd::Crop | Cmd::Info | Cmd::EditTab(_) => self.panel_scroll = 0.0,
            _ => {}
        }
        // While editing, nothing may silently throw the edit away.
        if self.editor.is_some() && matches!(c, Cmd::Prev | Cmd::Next | Cmd::Item(_) | Cmd::Delete | Cmd::Slideshow | Cmd::Open | Cmd::Rename | Cmd::Info | Cmd::Film | Cmd::Full) {
            return None;
        }
        match c {
            Cmd::Open => return Some(Modal::OpenDialog),
            Cmd::Prev => self.step(-1),
            Cmd::Next => self.step(1),
            Cmd::Item(i) if i < self.files.len() => {
                self.index = i;
                self.show();
            }
            Cmd::ZoomIn => self.zoom_step(1.25, self.center()),
            Cmd::ZoomOut => self.zoom_step(0.8, self.center()),
            Cmd::Fit => {
                self.zoom = None;
                self.pan = (0.0, 0.0);
            }
            Cmd::Actual => self.zoom_to(1.0, self.center()),
            Cmd::Rotate if self.editor.is_some() => {
                if let Some(e) = &mut self.editor {
                    e.rotate();
                }
                self.sync_edit();
            }
            Cmd::Flip if self.editor.is_some() => {
                if let Some(e) = &mut self.editor {
                    e.flip();
                }
                self.sync_edit();
            }
            Cmd::Rotate if self.video.is_none() => {
                self.turns = (self.turns + if self.flip { 3 } else { 1 }) % 4;
                self.zoom = None;
                self.pan = (0.0, 0.0);
            }
            Cmd::Flip if self.video.is_none() => self.flip = !self.flip,
            Cmd::Edit => self.enter_edit(1),
            Cmd::Crop => self.enter_edit(0),
            Cmd::EditTab(t) => {
                if let Some(e) = &mut self.editor {
                    e.tab = t;
                }
                self.sync_edit();
            }
            Cmd::EditClose => self.close_edit(),
            Cmd::EditReset => {
                if let Some(e) = &mut self.editor {
                    e.reset();
                }
                self.sync_edit();
            }
            Cmd::ApplyCrop => self.apply_crop(),
            Cmd::Aspect(i) => {
                if let Some(e) = &mut self.editor {
                    e.aspect = i.min(ASPECTS.len() - 1);
                }
                let r = self.image_rect;
                self.crop = self.aspect_ratio().map(|ratio| {
                    let w = width(&r).min(height(&r) * ratio);
                    let h = w / ratio;
                    rect((r.left + r.right - w) / 2.0, (r.top + r.bottom - h) / 2.0, w, h)
                });
            }
            Cmd::Filter(i) => {
                if let Some(e) = &mut self.editor {
                    e.look.filter = i;
                    e.dirty = true;
                }
            }
            Cmd::ResetSlider(i) => {
                if let Some(e) = &mut self.editor {
                    match i {
                        STRAIGHTEN => e.look.straighten = 0.0,
                        crate::editor::INTENSITY => e.look.fade = 0.0,
                        crate::editor::BRUSH => e.brush = 0.3,
                        _ => e.look.v[i] = 0.0,
                    }
                    e.dirty = true;
                }
            }
            Cmd::Undo | Cmd::Redo => {
                if let Some(e) = &mut self.editor {
                    e.travel(if c == Cmd::Undo { -1 } else { 1 });
                    self.crop = None;
                }
            }
            Cmd::Auto => self.enhance(),
            Cmd::Spot(v) => {
                if let Some(e) = &mut self.editor {
                    e.spot = v;
                }
            }
            Cmd::Colour(i) => self.ink = i,
            Cmd::Marker(on) => self.marker = on,
            Cmd::Save | Cmd::EditSave => {
                let suffix = if self.editor.is_some() { "edited" } else { "copy" };
                return self.save_as(suffix);
            }
            Cmd::ResizeOpen => self.open_resize(),
            Cmd::ResizeCancel => self.resize = None,
            Cmd::ResizeSave => return self.resize_save(),
            Cmd::ResizeLink | Cmd::ResizeFocus(_) | Cmd::ResizeDrop(_) | Cmd::ResizePick(_) => self.resize_click(c),
            Cmd::ScanText => {
                let make = self.export()?;
                self.say("Reading text...");
                jobs::run(self.hwnd, Kind::Work, move || {
                    let i = make();
                    let text = i.frames.into_iter().next().and_then(|f| winrt::read_text(f.px, i.w, i.h).ok());
                    Box::new(move |a: &mut App| unsafe { a.text_ready(text) })
                });
            }
            Cmd::Share => {
                if let Some(p) = path {
                    self.share(p);
                }
            }
            Cmd::LockScreen => {
                // As shown, so turns count and formats the lock screen cannot read still work.
                let make = self.export()?;
                self.say("Setting the lock screen...");
                jobs::run(self.hwnd, Kind::Work, move || {
                    let ok = export::encode(&make(), Format::Png, 0).is_some_and(|png| winrt::lock_screen(&png).is_ok());
                    Box::new(move |a: &mut App| a.say(if ok { "Lock screen set" } else { "Could not set the lock screen" }))
                });
            }
            Cmd::ZoomTo(pc) => self.zoom_to(pc as f32 / 100.0, self.center()),
            Cmd::Delete => return path.map(Modal::Recycle),
            Cmd::Copy => {
                let make = self.export()?;
                jobs::run(self.hwnd, Kind::Work, move || {
                    let i = make();
                    let ready = i.frames.first().map(|f| {
                        let png = (!export::is_opaque(&f.px)).then(|| export::encode(&i, Format::Png, 0)).flatten();
                        (shell::dib(&export::on_white(&f.px), i.w, i.h), png)
                    });
                    Box::new(move |a: &mut App| {
                        if a.private {
                            return;
                        }
                        let ok = ready.is_some_and(|(dib, png)| unsafe { shell::copy_image(a.hwnd, &dib, png.as_deref()) });
                        a.say(if ok { "Picture copied" } else { "Could not copy the picture" });
                    })
                });
            }
            Cmd::CopyPath => {
                if let Some(p) = &path {
                    shell::copy_text(self.hwnd, &p.display().to_string());
                    self.say("Path copied");
                }
            }
            Cmd::Print => {
                if let Some(p) = path.filter(|p| decode::is_supported(p) && !decode::is_partial(p)) {
                    jobs::run(self.hwnd, Kind::Shell, move || {
                        let ok = unsafe { shell::print(&p) };
                        Box::new(move |a: &mut App| {
                            if !ok {
                                a.say("No print handler for this file type");
                            }
                        })
                    });
                }
            }
            Cmd::Wallpaper => {
                let make = self.export()?;
                self.say("Setting the background...");
                jobs::run(self.hwnd, Kind::Write, move || {
                    let ok = unsafe { shell::set_wallpaper(&make()) };
                    Box::new(move |a: &mut App| a.say(if ok { "Desktop background set" } else { "Could not set the background" }))
                });
            }
            Cmd::Rename => self.rename = path.map(|p| Field::new(p.file_stem().unwrap_or_default().to_string_lossy().into_owned())),
            Cmd::Reveal | Cmd::OpenWith => {
                if let Some(p) = path {
                    let owner = self.hwnd.0 as isize;
                    jobs::run(self.hwnd, Kind::Shell, move || {
                        unsafe {
                            if c == Cmd::Reveal {
                                shell::reveal(&p);
                            } else {
                                shell::open_with(HWND(owner as _), &p);
                            }
                        }
                        Box::new(|_: &mut App| {})
                    });
                }
            }
            Cmd::Info => {
                self.info = !self.info;
                if self.info {
                    self.read_meta();
                }
            }
            Cmd::Film => {
                self.film = !self.film;
                self.save_prefs();
            }
            Cmd::Slideshow => {
                self.slideshow = !self.slideshow;
                if self.slideshow {
                    SetTimer(self.hwnd, TIMER_SLIDE, 4000, None);
                    self.say("Slideshow started. Press Esc to stop.");
                    if !self.full {
                        return Some(Modal::Fullscreen);
                    }
                } else {
                    let _ = KillTimer(self.hwnd, TIMER_SLIDE);
                }
            }
            Cmd::Full => return Some(Modal::Fullscreen),
            Cmd::Privacy if self.locked => self.say("This window was opened privately and stays private"),
            Cmd::Privacy => {
                // Turning on is one click. Turning off takes two, too far apart to be a double-click.
                let armed = self.privacy_armed.map(|t| t.elapsed().as_millis());
                if !self.private {
                    crate::privacy::save(true);
                    self.set_private(true);
                    if self.toast.is_none() {
                        self.say("Maximum privacy is on");
                    }
                } else if armed.is_some_and(|ms| (600..3000).contains(&ms)) {
                    crate::privacy::save(false);
                    self.set_private(false);
                    self.say("Maximum privacy is off");
                } else if armed.map_or(true, |ms| ms >= 3000) {
                    self.privacy_armed = Some(Instant::now());
                    self.say("Click again to turn Maximum privacy off");
                }
            }
            Cmd::Settings => {
                self.settings = !self.settings;
                self.about = false;
                self.settings_scroll = 0.0;
                self.places = resume::count();
                self.check_defaults();
            }
            Cmd::About => {
                self.about = !self.about;
                self.about_scroll = 0.0;
                self.settings = false;
            }
            Cmd::Support => self.browse(update::SUPPORT),
            Cmd::Link(to) => self.browse(match to {
                Link::Source => update::SOURCE,
                Link::Releases => update::RELEASES,
                Link::Issues => update::ISSUES,
                Link::Website => update::WEBSITE,
            }),
            // Negah goes online only from these two: a check, and an update agreed to.
            Cmd::InstallUpdate => {
                if let Check::Newer(version) = self.update.clone() {
                    self.update = Check::Downloading(version.clone());
                    let window = self.hwnd.0 as isize;
                    jobs::run(self.hwnd, Kind::Work, move || {
                        let got = update::fetch(&version, window);
                        Box::new(move |a: &mut App| a.install_update(version, got))
                    });
                }
            }
            Cmd::Restart => {
                if self.editor.is_some() || self.resize.is_some() {
                    self.say("Finish your edit first, then restart");
                } else {
                    let started = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).args(&path).spawn());
                    if started.is_ok() {
                        return Some(Modal::Close);
                    }
                    self.say("Close Negah and open it again");
                }
            }
            Cmd::CheckUpdate if !matches!(self.update, Check::Busy | Check::Downloading(_) | Check::Installed(_)) => {
                self.update = Check::Busy;
                jobs::run(self.hwnd, Kind::Work, || {
                    let found = update::check();
                    Box::new(move |a: &mut App| a.update = found)
                });
            }
            Cmd::Minimize => return Some(Modal::Minimize),
            Cmd::Maximize => return Some(Modal::Maximize),
            Cmd::Close => return Some(Modal::Close),
            Cmd::PlayPause => {
                if let Some(v) = &mut self.video {
                    v.toggle();
                } else if let Some(p) = self.motion_mut() {
                    p.toggle();
                }
            }
            Cmd::Back | Cmd::Fwd => {
                if let Some(v) = &mut self.video {
                    let by = if c == Cmd::Back { -(self.step as i32) } else { self.step as i32 };
                    v.seek(v.position() + by as f64);
                    // Presses in quick succession add up: three of 5 s read as 15 s.
                    let before = self.jump.filter(|j| j.0.signum() == by.signum() && j.1.elapsed() < JUMP_SHOWN).map_or(0, |j| j.0);
                    self.jump = Some((before + by, Instant::now(), v.id()));
                }
            }
            Cmd::JumpBy(n) => {
                self.step = jump_length(n);
                defaults::set_u32("Jump", self.step);
            }
            Cmd::FrameBack | Cmd::FrameFwd => {
                if let Some(v) = &mut self.video {
                    v.step_frame(c == Cmd::FrameFwd);
                } else if let Some(p) = self.motion_mut() {
                    p.step(if c == Cmd::FrameFwd { 1 } else { -1 });
                }
            }
            Cmd::Mute => {
                self.muted = !self.muted;
                if let Some(v) = &mut self.video {
                    v.set_audio(self.volume, self.muted);
                }
                self.save_prefs();
            }
            Cmd::Loop => {
                self.looping = !self.looping;
                if let Some(v) = &mut self.video {
                    v.set_loop(self.looping);
                }
                self.save_prefs();
            }
            Cmd::Speed => {
                const RATES: [f64; 6] = [0.5, 1.0, 1.25, 1.5, 2.0, 0.25];
                let i = RATES.iter().position(|r| *r == self.rate).unwrap_or(1);
                self.rate = RATES[(i + 1) % RATES.len()];
                let rate = self.rate;
                if let Some(v) = &mut self.video {
                    v.set_rate(rate);
                } else if let Some(p) = self.motion_mut() {
                    p.set_rate(rate);
                }
            }
            Cmd::Style(v) => {
                defaults::set_u32("Style", v);
                self.theme = Theme::load(self.theme_mode);
            }
            Cmd::Accent(v) => {
                defaults::set_u32("Accent", v);
                self.theme = Theme::load(self.theme_mode);
            }
            Cmd::Corners(v) => {
                defaults::set_u32("Corners", v);
                self.theme = Theme::load(self.theme_mode);
            }
            Cmd::Theme(m) => {
                self.theme_mode = m;
                self.theme = Theme::load(m);
                self.save_prefs();
            }
            Cmd::SetDefault => {
                self.banner = false;
                defaults::mark_asked();
                return Some(Modal::SetDefault);
            }
            Cmd::DismissBanner => {
                self.banner = false;
                defaults::mark_asked();
            }
            Cmd::Unregister => return Some(Modal::Unregister),
            Cmd::Welcome => self.close_welcome(),
            Cmd::Previews => return Some(Modal::Previews),
            Cmd::Tab(t) => (self.tab, self.settings_scroll) = (t, 0.0),
            Cmd::ResumeSet(on) => {
                resume::set_enabled(on);
                self.places = resume::count();
                if !on {
                    (self.print, self.resumed) = (None, None);
                    self.say("Remembered places erased");
                }
            }
            Cmd::MenuSet(field, value) => {
                let mut want = defaults::menu();
                match field {
                    0 => want.open = value != 0,
                    1 => want.private = value != 0,
                    _ => want.on = u32::from(value),
                }
                defaults::set_menu(want);
                self.say(if want.open || want.private { "Right-click menu updated" } else { "Removed from the right-click menu" });
            }
            Cmd::ForgetPlaces => {
                resume::forget_all();
                (self.places, self.print) = (0, None);
                self.say("Remembered places erased");
            }
            Cmd::StartOver => {
                self.resumed = None;
                if let Some(v) = &mut self.video {
                    v.seek(0.0);
                }
            }
            Cmd::SubOpen => return Some(Modal::SubOpen),
            Cmd::SubToggle if self.tracks.is_empty() => self.say("No subtitles: drop a file here, or use CC"),
            Cmd::SubToggle => {
                let on = self.track.is_none();
                self.show_captions(on);
                self.say(if on { "Subtitles on" } else { "Subtitles off" });
            }
            Cmd::SubTrack(i) => {
                self.track = Some(i as usize).filter(|i| *i < self.tracks.len());
                self.style.set(captions::ON, self.track.is_some() as u8);
                self.auto_track = false;
            }
            Cmd::SubShift(tenths) => {
                // The menu stays open for the next step.
                self.fly = open;
                self.delay = if tenths == 0 { 0.0 } else { ((self.delay * 10.0).round() + tenths as f64) / 10.0 };
                self.say(format!("Subtitle delay {:+.1} s", self.delay));
            }
            Cmd::SubSet(captions::ON, value) => self.show_captions(value != 0),
            Cmd::SubSet(field, value) => {
                self.style.set(field, value);
                if field == captions::CODE {
                    self.reread();
                }
            }
            Cmd::Pick(kind) => {
                (self.pick, self.fly) = (kind, None);
                self.find.clear();
                if kind == picker::FONT && self.families.is_empty() {
                    self.families = self.gfx.families();
                }
                self.pick_scroll = picker::start(self, crate::draw::scale_factor(self));
            }
            Cmd::Choose(i) => {
                let i = i as usize;
                match std::mem::take(&mut self.pick) {
                    picker::FONT => {
                        if let Some(family) = self.families.get(i).cloned() {
                            self.style.set_font(&family, "");
                        }
                    }
                    picker::TRACK => {
                        self.track = Some(i).filter(|i| *i < self.tracks.len());
                        self.style.set(captions::ON, self.track.is_some() as u8);
                        self.auto_track = false;
                    }
                    picker::CODE => {
                        self.style.set(captions::CODE, i as u8);
                        self.reread();
                    }
                    _ => {}
                }
            }
            Cmd::FontFile => return Some(Modal::FontOpen),
            Cmd::Fill => self.fill_screen(),
            Cmd::Tuck => {
                // Out of sight and silent, to come back to where it was.
                if let Some(v) = &mut self.video {
                    if v.playing() {
                        v.toggle();
                    }
                } else if let Some(p) = self.motion_mut() {
                    if p.playing() {
                        p.toggle();
                    }
                }
                return Some(Modal::Minimize);
            }
            Cmd::SubReset => {
                self.style.reset();
                self.delay = 0.0;
                self.reread();
                self.say("Subtitle look is back to default");
            }
            Cmd::SubSettings => {
                (self.settings, self.about, self.tab, self.settings_scroll) = (true, false, 2, 0.0);
                self.check_defaults();
            }
            Cmd::Escape => {
                if self.pick != 0 {
                    self.pick = 0;
                } else if self.resize_escape() {
                } else if self.rename.take().is_some() {
                } else if self.settings {
                    self.settings = false;
                } else if self.about {
                    self.about = false;
                } else if self.welcome {
                    self.close_welcome();
                } else if self.editor.is_some() {
                    if self.crop.take().is_none() {
                        self.close_edit();
                    }
                } else if self.slideshow {
                    self.slideshow = false;
                    let _ = KillTimer(self.hwnd, TIMER_SLIDE);
                    if self.full {
                        return Some(Modal::Fullscreen);
                    }
                } else if self.full {
                    return Some(Modal::Fullscreen);
                } else {
                    return Some(Modal::Close);
                }
            }
            _ => {}
        }
        None
    }
}

/// Media files of the folder in Explorer's order. Runs on a job thread.
fn folder_list(path: &Path, folder: bool) -> Vec<PathBuf> {
    let dir = if folder { Some(path) } else { path.parent() };
    let Some(Ok(entries)) = dir.map(std::fs::read_dir) else { return Vec::new() };
    let mut files: Vec<(HSTRING, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| !t.is_dir()))
        .map(|e| e.path())
        .filter(|p| decode::is_supported(p))
        .map(|p| (decode::wide(&p), p))
        .collect();
    files.sort_by(|a, b| unsafe { StrCmpLogicalW(&a.0, &b.0) }.cmp(&0));
    files.into_iter().map(|f| f.1).collect()
}

/// Facts for the info panel. Reads the disk, so it runs on a job thread.
unsafe fn meta_rows(path: &Path, dims: Option<(u32, u32)>) -> Vec<(String, String)> {
    use std::os::windows::fs::MetadataExt;
    let mut rows = vec![("Name".to_string(), path.file_name().unwrap_or_default().to_string_lossy().into_owned())];
    if let Some((w, h)) = dims {
        rows.push(("Dimensions".into(), format!("{w} × {h}")));
    }
    if let Ok(m) = std::fs::metadata(path) {
        rows.push(("Size".into(), size_text(m.len())));
        let t = m.last_write_time();
        let ft = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
        let mut buf = [0u16; 80];
        let n = SHFormatDateTimeW(&ft, None, &mut buf);
        if n > 1 {
            // Cut at the terminator (the returned count is not reliable enough), and drop
            // the invisible direction marks Windows adds.
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let s: String = String::from_utf16_lossy(&buf[..end]).chars().filter(|c| !matches!(c, '\u{200e}' | '\u{200f}')).collect();
            rows.push(("Modified".into(), s));
        }
    }
    if !decode::is_video(path) {
        rows.extend(shell::exif(path));
    }
    rows.push(("Folder".into(), path.parent().map(|p| p.display().to_string()).unwrap_or_default()));
    rows
}

pub fn size_text(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{:.0} KB", n as f64 / 1024.0),
        1_048_576..=1_073_741_823 => format!("{:.1} MB", n as f64 / 1_048_576.0),
        _ => format!("{:.2} GB", n as f64 / 1_073_741_824.0),
    }
}

/// The path a rename leads to: `None` when nothing changes, or why it cannot be done.
fn renamed(old: &Path, typed: &str) -> std::result::Result<Option<PathBuf>, &'static str> {
    let name = typed.trim();
    let device = name.split('.').next().unwrap_or_default().trim().to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&device.as_str())
        || device.len() == 4 && (device.starts_with("COM") || device.starts_with("LPT")) && device.ends_with(|c: char| c.is_ascii_digit());
    if reserved || name.ends_with('.') {
        return Err("Windows does not allow that name");
    }
    if name.is_empty() || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        return Err("That name is not allowed");
    }
    let mut new = old.with_file_name(name).into_os_string();
    if let Some(e) = old.extension() {
        new.push(".");
        new.push(e);
    }
    let new = PathBuf::from(new);
    if new == old {
        return Ok(None);
    }
    // A change of capitals only is the same file to Windows, not a clash.
    if new.exists() && new.to_string_lossy().to_lowercase() != old.to_string_lossy().to_lowercase() {
        return Err("A file with that name already exists");
    }
    Ok(Some(new))
}

/// A short clip that stands for a GIF, such as "cat.gif.mp4": it goes round like one.
fn gif_clip(path: &Path) -> bool {
    path.file_name().is_some_and(|n| {
        let n = n.to_string_lossy().to_ascii_lowercase();
        n.ends_with(".gif") || n.contains(".gif.")
    })
}

#[cfg(test)]
mod rename_tests {
    use super::*;

    #[test]
    fn rename_rules() {
        let dir = std::env::temp_dir().join(format!("negah-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (old, taken) = (dir.join("a.jpg"), dir.join("taken.jpg"));
        std::fs::write(&old, b"x").unwrap();
        std::fs::write(&taken, b"y").unwrap();
        assert_eq!(renamed(&old, " عکس من "), Ok(Some(dir.join("عکس من.jpg"))));
        assert_eq!(renamed(&old, "v1.2"), Ok(Some(dir.join("v1.2.jpg"))));
        assert_eq!(renamed(&old, "A"), Ok(Some(dir.join("A.jpg"))));
        assert_eq!(renamed(&old, "a"), Ok(None));
        for bad in ["", "  ", "a/b", "a:b", "x.", "con", "COM1", "lpt9.x", "taken", "TAKEN"] {
            assert!(renamed(&old, bad).is_err(), "{bad:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
