//! Plays what Windows cannot: AC3 and DTS sound, ProRes, DNxHR, FLV, 10-bit H.264 and the
//! rest. FFmpeg decodes in the sandbox, one process for the picture and one for the sound.
//! Each is handed the file already open and read-only, and never learns its path.
use crate::{decode, gfx::Gfx, media, sandbox, video};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc::{channel, sync_channel, Receiver, Sender, TryRecvError},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::Interface,
    Win32::{
        Foundation::{HWND, WPARAM},
        Graphics::{
            Direct2D::{Common::*, ID2D1Bitmap1, D2D1_BITMAP_PROPERTIES1},
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
        Media::{Audio::*, MediaFoundation::{MF_MEDIA_ENGINE_EVENT_ENDED, MF_MEDIA_ENGINE_EVENT_ERROR}},
        System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
        UI::WindowsAndMessaging::PostMessageW,
    },
};

/// Sound leaves FFmpeg as stereo 32-bit samples at this rate.
const RATE: u32 = 48_000;
/// The largest picture decoded. Bigger ones are scaled down, which keeps the pipe and the CPU in hand.
const PIXELS: f64 = 1920.0 * 1088.0;

#[derive(Default, Debug, Clone)]
pub struct Info {
    /// The size on screen, after pixel shape and rotation.
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: f64,
    pub video: bool,
    pub audio: bool,
    hdr: bool,
    /// Colour tags an HDR file left out, set before mapping it: the mapping refuses to guess.
    fill: &'static str,
    /// High definition that does not say which colour matrix it uses.
    untagged_hd: bool,
    codec: String,
    /// The picture has transparency, as VP8 and VP9 stickers do.
    alpha: bool,
}

#[derive(Clone)]
pub struct Found {
    pub info: Info,
    exe: PathBuf,
    file: PathBuf,
    format: &'static str,
}

/// Where FFmpeg is, if it has been set up.
pub fn available() -> Option<PathBuf> {
    media::ffmpeg(std::env::current_exe().ok()?.parent()?)
}

/// Asks FFmpeg what a file holds. None without FFmpeg, or for anything that is not a video container.
pub fn probe(file: &Path) -> Option<Found> {
    let mut head = Vec::new();
    File::open(file).ok()?.take(4096).read_to_end(&mut head).ok()?;
    let format = media::demuxer(&head)?;
    let exe = available()?;
    let args = ["-nostdin", "-hide_banner", "-protocol_whitelist", "fd,pipe", "-f", format, "-i", "fd:"];
    let text = said(&exe, &args, file, true)?;
    let info = parse(&text);
    (info.video || info.audio).then(|| Found { info, exe, file: file.to_path_buf(), format })
}

/// Everything a short FFmpeg run prints.
fn said(exe: &Path, args: &[&str], file: &Path, errors_too: bool) -> Option<String> {
    let mut child = sandbox::spawn(exe, args, sandbox::Input::File(file), errors_too, 1 << 30)?;
    let out = child.stdout.take()?;
    Some(thread::scope(|scope| {
        let child = &child;
        // No file may keep anyone waiting.
        scope.spawn(move || {
            if !child.wait(10_000) {
                child.kill();
            }
        });
        let mut text = Vec::new();
        let _ = out.take(1 << 20).read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    }))
}

/// Reads the description FFmpeg prints for its input.
fn parse(text: &str) -> Info {
    let mut info = Info::default();
    let (mut coded, mut sar, mut turned, mut in_video) = ((0u32, 0u32), (1u64, 1u64), false, false);
    let mut tagged = false;
    for line in text.lines().map(str::trim) {
        if let Some(d) = line.strip_prefix("Duration: ") {
            let clock = d.split(',').next().unwrap_or_default();
            info.duration = clock.split(':').fold(0.0, |t, p| t * 60.0 + p.parse::<f64>().unwrap_or(0.0));
        } else if line.starts_with("Stream #") {
            in_video = false;
            info.audio |= line.contains(": Audio: ");
            let Some((_, v)) = line.split_once(": Video: ") else { continue };
            // Cover art is stored as a video stream of one picture.
            if info.video || v.contains("(attached pic)") {
                continue;
            }
            info.codec = v.split([' ', ',']).next().unwrap_or_default().to_string();
            let mut tbr = 0.0;
            for part in v.split(", ") {
                let word = part.split_whitespace().next().unwrap_or_default();
                if let Some((Ok(w), Ok(h))) = word.split_once('x').map(|(w, h)| (w.parse::<u32>(), h.parse::<u32>())) {
                    if coded == (0, 0) && w > 0 && h > 0 && w.max(h) <= 16384 {
                        coded = (w, h);
                    }
                }
                if let Some(n) = part.strip_suffix(" fps") {
                    info.fps = n.parse().unwrap_or(0.0);
                } else if let Some((n, _)) = part.split_once(" tbr") {
                    tbr = n.parse().unwrap_or(0.0);
                }
            }
            if info.fps == 0.0 {
                info.fps = tbr;
            }
            let shape = v.split_once("[SAR ").and_then(|(_, r)| r.split(' ').next()?.split_once(':'));
            if let Some((Ok(n), Ok(d))) = shape.map(|(n, d)| (n.parse::<u64>(), d.parse::<u64>())) {
                if n > 0 && d > 0 {
                    sar = (n, d);
                }
            }
            info.hdr = v.contains("smpte2084") || v.contains("arib-std-b67");
            info.fill = match v.contains("unknown/") || v.contains("/unknown") {
                true if v.contains("smpte2084") => "setparams=color_primaries=bt2020:colorspace=bt2020nc:color_trc=smpte2084,",
                true if info.hdr => "setparams=color_primaries=bt2020:colorspace=bt2020nc:color_trc=arib-std-b67,",
                _ => "",
            };
            tagged = ["bt709", "bt470", "smpte170m", "smpte240m", "bt2020"].iter().any(|m| v.contains(m));
            info.video = coded != (0, 0);
            in_video = info.video;
        } else if in_video {
            info.alpha |= line.to_ascii_lowercase().starts_with("alpha_mode") && line.ends_with('1');
            let degrees = line.split_once("rotation of ").map(|r| r.1).or_else(|| line.strip_prefix("rotate")?.trim_start().strip_prefix(':'));
            if let Some(d) = degrees.and_then(|d| d.split_whitespace().next()?.parse::<f64>().ok()) {
                turned = d.abs().round() as i64 % 180 == 90;
            }
        }
    }
    let wide = (coded.0 as u64 * sar.0 / sar.1).clamp(1, 16384) as u32;
    (info.width, info.height) = if turned { (coded.1, wide) } else { (wide, coded.1) };
    info.untagged_hd = !tagged && coded.1 >= 720;
    info
}

/// The size frames are decoded at.
fn decoded_size(info: &Info) -> (u32, u32) {
    let (w, h) = (info.width.max(1) as f64, info.height.max(1) as f64);
    let s = (PIXELS / (w * h)).sqrt().min(1.0);
    let even = |v: f64| ((v * s / 2.0).round() as u32 * 2).max(2);
    (even(w), even(h))
}

/// A GIF by another name has at most this many frames.
const REEL: usize = 3600;

impl Found {
    /// No sound and standard range: if it is short as well, it is a GIF by another name.
    pub fn silent(&self) -> bool {
        self.info.video && !self.info.audio && !self.info.hdr
    }
}

/// A short silent video taken frame by frame, so it pauses and steps exactly like a GIF.
pub struct Reel {
    found: Found,
    out: (u32, u32),
    /// How long each frame stays, in milliseconds.
    pub delays: Vec<u32>,
}

impl Reel {
    /// Reads when each frame is due. None if that cannot be told, or there is only one.
    pub fn new(found: &Found) -> Option<Reel> {
        let mut args = vec!["-nostdin", "-hide_banner", "-loglevel", "quiet", "-protocol_whitelist", "fd,pipe"];
        args.extend(["-f", found.format, "-i", "fd:", "-map", "0:V:0"]);
        // VP8 hides pictures between the shown ones, so only decoding counts its frames.
        if found.info.codec == "vp8" {
            // WebM keeps time in milliseconds. (Newer FFmpeg refuses the old "-1" here.)
            args.extend(["-fps_mode", "passthrough", "-enc_time_base", "1/1000"]);
        } else {
            args.extend(["-c", "copy"]);
        }
        args.extend(["-f", "framecrc", "pipe:1"]);
        let delays = delays(&said(&found.exe, &args, &found.file, false)?);
        (2..=REEL).contains(&delays.len()).then(|| Reel { found: found.clone(), out: decoded_size(&found.info), delays })
    }

    /// Every frame from the first, at the size it is shown.
    pub fn frames(&self) -> Option<decode::Animation> {
        let (w, h) = self.out;
        let mut pipe = self.pipe(self.found.info.alpha)?;
        let mut first = pipe.next();
        // Without a VPx decoder built in, transparency is given up rather than the clip.
        if first.is_none() && self.found.info.alpha {
            pipe = self.pipe(false)?;
            first = pipe.next();
        }
        Some(decode::Animation { w, h, frames: Box::new(first.into_iter().chain(pipe)) })
    }

    fn pipe(&self, alpha: bool) -> Option<Piped> {
        let f = &self.found;
        let (w, h) = self.out;
        let filter = filter(&f.info, w, h, false);
        let mut args = vec!["-nostdin", "-hide_banner", "-loglevel", "quiet", "-protocol_whitelist", "fd,pipe"];
        if alpha {
            args.extend(["-c:v", if f.info.codec == "vp8" { "libvpx" } else { "libvpx-vp9" }]);
        }
        args.extend(["-f", f.format, "-i", "fd:", "-map", "0:V:0", "-an", "-sn", "-dn", "-vf", &filter]);
        args.extend(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);
        let mut process = sandbox::spawn(&f.exe, &args, sandbox::Input::File(&f.file), false, 1 << 30)?;
        let pipe = process.stdout.take()?;
        Some(Piped { pipe, _process: process, size: w as usize * h as usize * 4, delays: self.delays.clone(), at: 0 })
    }
}

struct Piped {
    pipe: File,
    _process: sandbox::Child,
    size: usize,
    delays: Vec<u32>,
    at: usize,
}

impl Iterator for Piped {
    type Item = decode::Frame;

    fn next(&mut self) -> Option<decode::Frame> {
        let mut px = Vec::new();
        px.try_reserve_exact(self.size).ok()?;
        px.resize(self.size, 0);
        self.pipe.read_exact(&mut px).ok()?;
        decode::premultiply(&mut px);
        let delay = self.delays.get(self.at).or(self.delays.last()).copied().unwrap_or(100);
        self.at += 1;
        Some(decode::Frame { px, delay })
    }
}

/// The delay of every frame, from FFmpeg's list of their times.
fn delays(text: &str) -> Vec<u32> {
    // Milliseconds in one tick.
    let mut unit = 1.0;
    let mut frames = Vec::new();
    for line in text.lines() {
        if let Some((n, d)) = line.strip_prefix("#tb 0:").and_then(|t| t.trim().split_once('/')) {
            if let (Ok(n), Ok(d)) = (n.parse::<f64>(), d.parse::<f64>()) {
                if n > 0.0 && d > 0.0 {
                    unit = n / d * 1000.0;
                }
            }
            continue;
        }
        let mut field = line.split(',').map(str::trim);
        if field.next() != Some("0") {
            continue;
        }
        // Stream, decode time, show time, length.
        let (Some(Ok(at)), Some(Ok(long))) = (field.nth(1).map(str::parse::<i64>), field.next().map(str::parse::<i64>)) else { continue };
        if at >= 0 {
            frames.push((at, long));
        }
    }
    frames.sort_unstable();
    let ms = |t: i64| (t as f64 * unit).round() as i64;
    let mut out: Vec<u32> = Vec::with_capacity(frames.len());
    for (i, &(at, long)) in frames.iter().enumerate() {
        // Rounded as points in time, so a rate like 29.97 does not drift.
        let end = frames.get(i + 1).map_or(at + long.max(0), |next| next.0);
        let wait = ms(end) - ms(at);
        let wait = if wait > 0 { wait.min(10_000) as u32 } else { out.last().copied().unwrap_or(100) };
        out.push(wait);
    }
    out
}

pub struct Player {
    id: u32,
    found: Found,
    window: isize,
    /// The size frames are decoded at.
    out: (u32, u32),
    fps: f64,
    session: Option<Session>,
    frame: Vec<u8>,
    bitmap: Option<(ID2D1Bitmap1, usize)>,
    stale: bool,
    shown: bool,
    paused: bool,
    ended: bool,
    /// Frames were stepped by hand, so the sound must be restarted here before playing on.
    stepped: bool,
    looping: bool,
    rate: f64,
    gain: Arc<AtomicU32>,
    /// The position when `since` was read; time runs on from there while `since` is set.
    base: f64,
    since: Option<Instant>,
    /// A seek waiting its turn, so dragging the bar does not start a process for every pixel.
    wanted: Option<f64>,
    spawned: Option<Instant>,
    /// Tone mapping failed here, so it is not tried again.
    plain: bool,
    /// Seeking fails in this file, so it is read from the start up to the point asked for.
    slow: bool,
    /// Help for a decoder that cannot keep up: 0 the processor alone (quickest to start),
    /// 1 the graphics card too, 2 also leaving out pictures nothing else is built on.
    help: u8,
    /// The graphics card gave no picture here, so it is not asked again.
    no_card: bool,
    /// Since when the picture has trailed the clock, and by how much it did then.
    behind: Option<(Instant, f64)>,
}

impl Player {
    pub fn new(window: HWND, found: Found, at: f64) -> Player {
        let out = decoded_size(&found.info);
        let mut fps = if (1.0..=240.0).contains(&found.info.fps) { found.info.fps } else { 30.0 };
        while fps > 60.5 {
            fps /= 2.0;
        }
        let mut p = Player {
            id: video::next_player(),
            out,
            fps,
            found,
            window: window.0 as isize,
            session: None,
            frame: Vec::new(),
            bitmap: None,
            stale: false,
            shown: false,
            paused: false,
            ended: false,
            stepped: false,
            looping: false,
            rate: 1.0,
            gain: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            base: 0.0,
            since: None,
            wanted: None,
            spawned: None,
            plain: false,
            slow: false,
            help: 0,
            no_card: false,
            behind: None,
        };
        p.seek(at);
        p
    }

    pub fn size(&self) -> (u32, u32) {
        (self.found.info.width, self.found.info.height)
    }
    pub fn started(&self) -> bool {
        self.shown
    }
    pub fn id(&self) -> u32 {
        self.id
    }
    /// Samples the speaker has played; `None` when the picture keeps its own time.
    #[cfg(feature = "testhooks")]
    pub fn heard(&self) -> Option<u64> {
        let sound = self.session.as_ref()?.sound.as_ref()?;
        (!sound.over.load(Relaxed)).then(|| sound.heard.lock().unwrap_or_else(|e| e.into_inner()).0)
    }
    pub fn has_audio(&self) -> bool {
        self.found.info.audio
    }
    pub fn playing(&self) -> bool {
        !self.paused && !self.ended
    }
    pub fn duration(&self) -> f64 {
        self.found.info.duration
    }
    pub fn position(&self) -> f64 {
        let end = if self.duration() > 0.0 { self.duration() } else { f64::MAX };
        self.now().clamp(0.0, end)
    }
    fn now(&self) -> f64 {
        self.base + self.since.map_or(0.0, |t| t.elapsed().as_secs_f64() * self.rate)
    }

    pub fn seek(&mut self, to: f64) {
        let last = if self.duration() > 0.2 { self.duration() - 0.1 } else { f64::MAX };
        let to = to.clamp(0.0, last);
        self.session = None;
        (self.base, self.since, self.wanted) = (to, None, Some(to));
        (self.ended, self.stepped, self.behind) = (false, false, None);
        self.launch();
    }

    /// Starts decoding where a seek asked, unless a start was made only just now.
    fn launch(&mut self) {
        if self.spawned.is_some_and(|t| t.elapsed() < Duration::from_millis(120)) {
            return;
        }
        let Some(from) = self.wanted.take() else { return };
        self.spawned = Some(Instant::now());
        self.session = Session::start(self, from);
        if self.session.is_none() {
            self.fail();
        }
    }

    fn notify(&self, event: i32) {
        unsafe {
            let _ = PostMessageW(HWND(self.window as _), video::WM_MEDIA, WPARAM(event as usize), video::news(self.id, 0));
        }
    }

    fn fail(&mut self) {
        (self.ended, self.since) = (true, None);
        self.notify(MF_MEDIA_ENGINE_EVENT_ERROR.0);
    }

    /// Lets time move: with the sound if there is any, by the clock if not.
    fn run(&mut self, s: &Session) {
        if self.paused {
            return;
        }
        match &s.sound {
            Some(sound) if !sound.over.load(Relaxed) => sound.run.store(true, Relaxed),
            _ => self.since = Some(Instant::now()),
        }
    }

    /// The sound card keeps the time while there is sound.
    fn anchor(&mut self, s: &Session) {
        if self.paused || self.ended {
            return;
        }
        match &s.sound {
            Some(sound) if !sound.over.load(Relaxed) => {
                let (heard, at) = *sound.heard.lock().unwrap_or_else(|e| e.into_inner());
                if at.is_some() {
                    self.base = s.from + heard as f64 / RATE as f64 * self.rate;
                }
                self.since = at;
            }
            _ => {
                self.since.get_or_insert_with(Instant::now);
            }
        }
    }

    fn put(&mut self, s: &mut Session, frame: Vec<u8>) {
        let old = std::mem::replace(&mut self.frame, frame);
        if !old.is_empty() {
            let _ = s.spare.send(old);
        }
        (self.stale, self.shown) = (true, true);
        s.taken += 1;
    }

    /// True when a new picture is waiting to be shown.
    pub fn tick(&mut self) -> bool {
        self.launch();
        let Some(mut s) = self.session.take() else { return false };
        if s.taken > 0 {
            self.anchor(&s);
        }
        let mut changed = false;
        loop {
            if s.next.is_none() && !s.over {
                match s.frames.try_recv() {
                    Ok(f) => s.next = Some(f),
                    Err(TryRecvError::Disconnected) => s.over = true,
                    Err(TryRecvError::Empty) => {}
                }
            }
            // The first picture of a run is shown at once; then time starts.
            let due = s.taken == 0 || s.from + s.taken as f64 / self.fps <= self.now() + 0.5 / self.fps;
            let Some(frame) = s.next.take_if(|_| due) else { break };
            self.put(&mut s, frame);
            changed = true;
            if s.taken == 1 {
                self.run(&s);
                break;
            }
        }
        if self.too_slow(&s) {
            // Start again from here with more help; the old processes end with `s`.
            (self.help, self.spawned) = (self.help + 1, None);
            self.seek(self.now());
            return changed;
        }
        if s.over && s.next.is_none() && !self.ended {
            if s.taken == 0 {
                self.nothing(s.from);
                return false;
            }
            let until = s.from + s.taken as f64 / self.fps;
            let quiet = s.sound.as_ref().map_or(true, |x| x.over.load(Relaxed));
            let at_end = self.duration() > 0.0 && self.now() >= self.duration() - 0.1;
            if !self.paused && self.now() >= until - 0.5 / self.fps && (quiet || at_end) {
                if self.looping {
                    self.seek(0.0);
                    return changed;
                }
                self.base = if self.duration() > 0.0 { self.duration() } else { self.now() };
                (self.ended, self.since) = (true, None);
                self.notify(MF_MEDIA_ENGINE_EVENT_ENDED.0);
            }
        }
        self.session = Some(s);
        changed
    }

    /// How far the pictures shown are behind the clock, in seconds of the video.
    fn lag(&self, s: &Session) -> f64 {
        self.now() - (s.from + s.taken as f64 / self.fps)
    }

    /// True when the decoder has trailed for two seconds and is not catching up by itself.
    fn too_slow(&mut self, s: &Session) -> bool {
        let lag = self.lag(s);
        if self.paused || self.ended || s.over || s.taken == 0 || s.next.is_some() || lag < 0.5 {
            self.behind = None;
            return false;
        }
        let (since, then) = *self.behind.get_or_insert((Instant::now(), lag));
        if since.elapsed() < Duration::from_secs(2) {
            return false;
        }
        // After a stall (the window being dragged) a quick decoder wins the time back.
        self.behind = None;
        lag > then - 0.5 && self.help < 2
    }

    /// Test builds: the help level in use and the current lag.
    #[cfg(feature = "testhooks")]
    pub fn pace(&self) -> (u8, f64) {
        (self.help, self.session.as_ref().filter(|s| s.taken > 0).map_or(0.0, |s| self.lag(s)))
    }

    /// A run that gave no picture at all.
    fn nothing(&mut self, from: f64) {
        if self.help > 0 && !self.no_card {
            self.no_card = true;
        } else if self.found.info.hdr && !self.plain {
            self.plain = true;
        } else if !self.slow && from > 0.0 && (self.duration() <= 0.0 || from + 1.0 < self.duration()) {
            self.slow = true;
        } else if from > 0.5 {
            // Nothing past this point: the file ends here, whatever it claims.
            (self.ended, self.since) = (true, None);
            return self.notify(MF_MEDIA_ENGINE_EVENT_ENDED.0);
        } else {
            return self.fail();
        }
        self.spawned = None;
        self.seek(from);
    }

    pub fn toggle(&mut self) {
        if self.ended {
            self.paused = false;
            self.seek(0.0);
        } else if self.paused {
            self.paused = false;
            if self.stepped {
                self.seek(self.base);
            } else if let Some(s) = self.session.take() {
                if s.taken > 0 {
                    self.run(&s);
                }
                self.session = Some(s);
            }
        } else {
            self.pause();
        }
    }

    pub fn pause(&mut self) {
        if self.paused {
            return;
        }
        (self.base, self.since, self.paused) = (self.now(), None, true);
        if let Some(sound) = self.session.as_ref().and_then(|s| s.sound.as_ref()) {
            sound.run.store(false, Relaxed);
        }
    }

    pub fn step_frame(&mut self, forward: bool) {
        self.pause();
        let Some(mut s) = self.session.take() else { return };
        if !forward {
            let to = s.from + s.taken.saturating_sub(1) as f64 / self.fps - 1.0 / self.fps;
            self.spawned = None;
            return self.seek(to);
        }
        if let Some(frame) = s.next.take().or_else(|| s.frames.recv_timeout(Duration::from_millis(200)).ok()) {
            self.put(&mut s, frame);
            self.base = s.from + (s.taken - 1) as f64 / self.fps;
            self.stepped = true;
        }
        self.session = Some(s);
    }

    pub fn set_audio(&mut self, volume: f64, muted: bool) {
        let gain = if muted { 0.0 } else { volume.clamp(0.0, 1.0) as f32 };
        self.gain.store(gain.to_bits(), Relaxed);
    }
    pub fn set_rate(&mut self, rate: f64) {
        if rate != self.rate {
            let at = self.now();
            // A slower speed may not need the help a faster one did.
            if rate < self.rate {
                self.help = 0;
            }
            self.rate = rate;
            self.seek(at);
        }
    }
    pub fn set_loop(&mut self, on: bool) {
        self.looping = on;
    }
    pub fn invalidate(&mut self) {
        self.stale = true;
    }

    /// The picture, and the piece of it that `part` (fractions of the whole) stands for.
    pub unsafe fn picture(&mut self, gfx: &Gfx, part: [f32; 4]) -> Option<(ID2D1Bitmap1, D2D_RECT_F)> {
        if self.frame.is_empty() {
            return None;
        }
        let (w, h) = self.out;
        let device = gfx.dc.as_raw() as usize;
        if self.bitmap.as_ref().map_or(true, |b| b.1 != device) {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let bitmap = gfx.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, None, 0, &props).ok()?;
            self.bitmap = Some((bitmap, device));
            self.stale = true;
        }
        let bitmap = self.bitmap.as_ref()?.0.clone();
        if self.stale {
            bitmap.CopyFromMemory(None, self.frame.as_ptr() as _, w * 4).ok()?;
            self.stale = false;
        }
        let (w, h) = (w as f32, h as f32);
        Some((bitmap, D2D_RECT_F { left: part[0] * w, top: part[1] * h, right: part[2] * w, bottom: part[3] * h }))
    }
}

/// One pair of FFmpeg processes playing from one position. Dropping it ends them.
struct Session {
    _processes: [Option<sandbox::Child>; 2],
    frames: Receiver<Vec<u8>>,
    spare: Sender<Vec<u8>>,
    next: Option<Vec<u8>>,
    /// Frames shown so far; the next one belongs at `from + taken / fps`.
    taken: u64,
    over: bool,
    from: f64,
    sound: Option<Arc<Sound>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(sound) = &self.sound {
            sound.stop.store(true, Relaxed);
        }
    }
}

impl Session {
    fn start(p: &Player, from: f64) -> Option<Session> {
        let f = &p.found;
        let (w, h) = p.out;
        let at = format!("{from:.3}");
        let quiet = ["-nostdin", "-hide_banner", "-loglevel", "quiet"];
        let seek = ["-ss", at.as_str()];
        // Near the start, reading up to the point is quick and always works. Seeking to before
        // the first picture fails in some containers and leaves nothing to show.
        let (before, after) = match from {
            t if t <= 0.0 => (&seek[..0], &seek[..0]),
            t if t < 2.0 || p.slow => (&seek[..0], &seek[..]),
            _ => (&seek[..], &seek[..0]),
        };
        let source = [&["-protocol_whitelist", "fd,pipe", "-f", f.format][..], before, &["-i", "fd:"], after].concat();
        let fps = format!("{:.3}", p.fps);
        let filter = filter(&f.info, w, h, p.plain);
        let mut args: Vec<&str> = quiet.to_vec();
        if p.help > 0 && !p.no_card {
            args.extend(["-hwaccel", "d3d11va"]);
        }
        if p.help > 1 {
            args.extend(["-skip_frame", "noref"]);
        }
        args.extend(&source);
        args.extend(["-map", "0:V:0", "-an", "-sn", "-dn", "-vf", &filter]);
        args.extend(["-fps_mode", "cfr", "-r", &fps, "-f", "rawvideo", "-pix_fmt", "bgr0", "pipe:1"]);
        let mut video = sandbox::spawn(&f.exe, &args, sandbox::Input::File(&f.file), false, 2 << 30)?;
        let pipe = video.stdout.take()?;
        let (send, frames) = sync_channel(3);
        let (spare, back) = channel::<Vec<u8>>();
        read_frames(pipe, w as usize * h as usize * 4, send, back);

        let (mut audio, mut sound) = (None, None);
        if f.info.audio {
            let tempo = tempo(p.rate);
            let mut args = quiet.to_vec();
            args.extend(&source);
            args.extend(["-map", "0:a:0", "-vn", "-sn", "-dn", "-af", &tempo, "-ac", "2", "-ar", "48000", "-f", "f32le", "pipe:1"]);
            if let Some(mut child) = sandbox::spawn(&f.exe, &args, sandbox::Input::File(&f.file), false, 1 << 29) {
                if let Some(pipe) = child.stdout.take() {
                    let shared = Arc::new(Sound::default());
                    let (theirs, gain) = (shared.clone(), p.gain.clone());
                    thread::spawn(move || unsafe { speak(pipe, &theirs, &gain) });
                    sound = Some(shared);
                }
                audio = Some(child);
            }
        }
        Some(Session { _processes: [Some(video), audio], frames, spare, next: None, taken: 0, over: false, from, sound })
    }
}

fn read_frames(mut pipe: File, size: usize, send: std::sync::mpsc::SyncSender<Vec<u8>>, back: Receiver<Vec<u8>>) {
    thread::spawn(move || loop {
        let mut frame = back.try_recv().unwrap_or_default();
        frame.resize(size, 0);
        if pipe.read_exact(&mut frame).is_err() || send.send(frame).is_err() {
            break;
        }
    });
}

fn filter(info: &Info, w: u32, h: u32, plain: bool) -> String {
    if info.hdr && !plain {
        // High dynamic range is mapped down, or it would look washed out.
        return format!(
            "{}zscale=w={w}:h={h}:t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,\
             zscale=t=bt709:m=bt709:r=tv,format=yuv420p,setsar=1",
            info.fill
        );
    }
    let matrix = if info.untagged_hd { ":in_color_matrix=bt709" } else { "" };
    format!("scale={w}:{h}:flags=bilinear{matrix},setsar=1")
}

/// Sound that starts with the picture, at the chosen speed and the same pitch.
fn tempo(rate: f64) -> String {
    let mut chain = String::from("aresample=async=1:first_pts=0");
    let mut left = rate;
    // One step cannot go below half speed.
    while left < 0.5 {
        chain += ",atempo=0.5";
        left /= 0.5;
    }
    if left != 1.0 {
        chain += &format!(",atempo={left:.4}");
    }
    chain
}

#[derive(Default)]
struct Sound {
    run: AtomicBool,
    stop: AtomicBool,
    /// Run out, or no output device: the picture keeps its own time from here.
    over: AtomicBool,
    /// Samples the speaker has played, and when that was read while it was playing.
    heard: Mutex<(u64, Option<Instant>)>,
}

unsafe fn speaker() -> Option<(IAudioClient, IAudioRenderClient, u32)> {
    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
    let client: IAudioClient = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?.Activate(CLSCTX_ALL, None).ok()?;
    let format = WAVEFORMATEX {
        wFormatTag: 3, // 32-bit floating point
        nChannels: 2,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let convert = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, convert, 2_000_000, 0, &format, None).ok()?;
    let size = client.GetBufferSize().ok()?;
    let render: IAudioRenderClient = client.GetService().ok()?;
    Some((client, render, size))
}

/// Carries the samples from the pipe to the speaker.
unsafe fn speak(mut pipe: File, sound: &Sound, gain: &AtomicU32) {
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let Some((mut client, mut render, mut size)) = speaker() else {
        return sound.over.store(true, Relaxed);
    };
    let mut held: Vec<u8> = Vec::with_capacity(1 << 15);
    let mut chunk = vec![0u8; 1 << 14];
    let (mut sent, mut earlier, mut running, mut dry) = (0u64, 0u64, false, false);
    while !sound.stop.load(Relaxed) {
        let Ok(queued) = client.GetCurrentPadding() else {
            // The output device went away: carry on with the new default.
            (earlier, sent, running) = (earlier + sent, 0, false);
            let Some(next) = speaker() else { break };
            (client, render, size) = next;
            continue;
        };
        let run = sound.run.load(Relaxed);
        if run != running {
            let _ = if run { client.Start() } else { client.Stop() };
            running = run;
        }
        *sound.heard.lock().unwrap_or_else(|e| e.into_inner()) = (earlier + sent.saturating_sub(queued as u64), running.then(Instant::now));
        let room = size.saturating_sub(queued) as usize;
        if room < 240 {
            thread::sleep(Duration::from_millis(5));
            continue;
        }
        if held.len() < 8 && !dry {
            match pipe.read(&mut chunk) {
                Ok(0) | Err(_) => dry = true,
                Ok(n) => held.extend_from_slice(&chunk[..n]),
            }
            continue;
        }
        let count = (held.len() / 8).min(room);
        if count == 0 {
            if queued == 0 && running {
                break;
            }
            thread::sleep(Duration::from_millis(5));
            continue;
        }
        if let Ok(out) = render.GetBuffer(count as u32) {
            let loud = f32::from_bits(gain.load(Relaxed));
            let out = std::slice::from_raw_parts_mut(out as *mut f32, count * 2);
            for (o, s) in out.iter_mut().zip(held.chunks_exact(4)) {
                *o = f32::from_le_bytes([s[0], s[1], s[2], s[3]]) * loud;
            }
            let _ = render.ReleaseBuffer(count as u32, 0);
            sent += count as u64;
        }
        held.drain(..count * 8);
    }
    sound.over.store(true, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_description_is_read() {
        let i = parse(
            "  Duration: 01:02:03.50, start: 0.000000, bitrate: 1 kb/s\n\
             Stream #0:0[0x1](und): Video: hevc (Main 10) (hvc1 / 0x31637668), yuv420p10le(tv, bt2020nc/bt2020/arib-std-b67), 1920x1080, 9 kb/s, 29.97 fps, 30 tbr, 600 tbn (default)\n\
             Side data:\n  displaymatrix: rotation of -90.00 degrees\n\
             Stream #0:1(eng): Audio: eac3 (ec-3 / 0x332D6365), 48000 Hz, 5.1(side), fltp, 640 kb/s\n",
        );
        assert_eq!((i.width, i.height, i.video, i.audio, i.hdr), (1080, 1920, true, true, true));
        assert_eq!((i.fps, i.duration), (29.97, 3723.5));
        // Anamorphic picture, no colour matrix, and cover art that is not the video.
        let i = parse(
            "Stream #0:0: Video: mjpeg, yuvj420p(pc), 600x600, 90k tbr, 90k tbn (attached pic)\n\
             Stream #0:1: Video: mpeg2video (Main), yuv420p(progressive), 1440x1080 [SAR 4:3 DAR 16:9], 25 tbr, 90k tbn\n",
        );
        assert_eq!((i.width, i.height, i.fps, i.audio, i.untagged_hd), (1920, 1080, 25.0, false, true));
        assert!(!parse("Stream #0:0: Audio: mp3, 44100 Hz, stereo, fltp, 128 kb/s\n").video);
    }

    #[test]
    fn missing_hdr_tags_are_filled_in() {
        let line = |tags: &str| parse(&format!("Stream #0:0: Video: hevc (Main 10), yuv420p10le({tags}), 3840x2160, 24 fps\n"));
        let made = |i: &Info| filter(i, 1920, 1080, false);
        assert!(made(&line("tv, bt2020nc/unknown/smpte2084")).starts_with("setparams=color_primaries=bt2020:"));
        assert!(made(&line("tv, unknown/unknown/arib-std-b67")).contains("color_trc=arib-std-b67,zscale="));
        assert!(made(&line("tv, bt2020nc/bt2020/smpte2084")).starts_with("zscale="));
        assert!(made(&line("tv, bt2020nc/unknown/unknown")).starts_with("scale="));
    }

    #[test]
    fn frame_times_become_delays() {
        let list = "#software: x\n#tb 0: 1/30000\n#media_type 0: video\n\
            0,          0,          0,     1001,      10, 0x1\n\
            0,       1001,       3003,     1001,      10, 0x2\n\
            0,       2002,       1001,     1001,      10, 0x3\n\
            0,       3003,       2002,     1001,      10, 0x4\n";
        assert_eq!(delays(list), [33, 34, 33, 33]);
        // WebM often leaves the last length out.
        assert_eq!(delays("#tb 0: 1/1000\n0, 0, 0, 0, 9, 0x1\n0, 80, 80, 0, 9, 0x2\n"), [80, 80]);
        let i = parse("Stream #0:0: Video: vp9 (Profile 0), yuv420p(tv), 512x512, 30 fps\n  Metadata:\n    alpha_mode      : 1\n");
        assert_eq!((i.codec.as_str(), i.alpha), ("vp9", true));
    }

    #[test]
    fn speed_keeps_the_pitch() {
        assert_eq!(tempo(1.0), "aresample=async=1:first_pts=0");
        assert_eq!(tempo(1.5), "aresample=async=1:first_pts=0,atempo=1.5000");
        assert_eq!(tempo(0.25), "aresample=async=1:first_pts=0,atempo=0.5,atempo=0.5000");
    }
}
