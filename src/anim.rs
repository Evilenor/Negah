//! Plays a GIF, APNG, animated WebP or short silent video one frame at a time, so it can be
//! paused, stepped either way and scrubbed. A thread stays a frame ahead of the screen and
//! keeps as many frames as fit a fixed budget: a short animation is then instant to step
//! through and is decoded once, and a long one still costs bounded memory.
use crate::{
    decode::{self, Frame, Image},
    stream, timing,
};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{channel, Receiver, Sender},
        Arc, Mutex, MutexGuard,
    },
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{IsIconic, PostMessageW, WM_APP},
};

/// A new frame is waiting in the player.
pub const WM_FRAME: u32 = WM_APP + 4;

/// Memory for the decoded frames of the animation on screen.
const BUDGET: usize = 256 << 20;

/// Where the frames come from.
pub enum Source {
    /// A GIF, APNG or animated WebP, read as it plays.
    Picture,
    /// A picture whose frames were all read already (JPEG XL).
    Loaded(Arc<Image>),
    /// A short silent video.
    Clip(stream::Reel),
}

type Decoder = Box<dyn Iterator<Item = Frame>>;
type Opened = Option<(u32, u32, Decoder)>;

impl Source {
    fn open(&self, path: &Path) -> Opened {
        match self {
            Source::Picture => decode::frames(path).map(|a| (a.w, a.h, a.frames)),
            Source::Loaded(image) => {
                let image = image.clone();
                let (w, h) = (image.w, image.h);
                let frames = (0..image.frames.len()).map(move |n| Frame { px: image.frames[n].px.clone(), delay: image.frames[n].delay.max(10) });
                Some((w, h, Box::new(frames)))
            }
            Source::Clip(reel) => reel.frames().map(|a| (a.w, a.h, a.frames)),
        }
    }

    fn delays(&self, path: &Path) -> Vec<u32> {
        match self {
            Source::Picture => timing::delays(path),
            Source::Loaded(image) => image.frames.iter().map(|f| f.delay.max(10)).collect(),
            Source::Clip(reel) => reel.delays.clone(),
        }
    }
}

/// A frame for the screen.
pub struct Shot {
    pub index: usize,
    pub image: Arc<Image>,
}

enum Order {
    Play(bool),
    Step(isize),
    Seek(usize),
    Rate(f64),
    /// The position bar is held: nothing moves on by itself.
    Hold(bool),
}

#[derive(Default)]
struct Shared {
    next: Mutex<Option<Shot>>,
    /// How long each frame stays, in milliseconds. Its length is the number of frames.
    delays: Mutex<Arc<Vec<u32>>>,
    stop: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The screen's side of the player. Dropping it ends the thread.
pub struct Player {
    pub path: PathBuf,
    shared: Arc<Shared>,
    orders: Sender<Order>,
    playing: bool,
    index: usize,
    rate: f64,
}

impl Player {
    pub fn start(path: PathBuf, source: Source, window: HWND) -> Player {
        let shared = Arc::new(Shared::default());
        let (orders, inbox) = channel();
        let (theirs, file, window) = (shared.clone(), path.clone(), window.0 as isize);
        thread::spawn(move || {
            // A decoder bug on a hostile file must not take the app down.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| play(&file, &source, &theirs, &inbox, window)));
        });
        Player { path, shared, orders, playing: true, index: 0, rate: 1.0 }
    }

    pub fn take(&mut self) -> Option<Shot> {
        let shot = lock(&self.shared.next).take()?;
        self.index = shot.index;
        Some(shot)
    }

    /// Frames in the animation; 0 until that is known.
    pub fn len(&self) -> usize {
        lock(&self.shared.delays).len()
    }
    /// The frame on screen, counted from 0.
    pub fn index(&self) -> usize {
        self.index
    }
    pub fn playing(&self) -> bool {
        self.playing
    }
    pub fn rate(&self) -> f64 {
        self.rate
    }
    /// Milliseconds before the frame on screen, and in the whole animation.
    pub fn times(&self) -> (u64, u64) {
        let delays = lock(&self.shared.delays).clone();
        let sum = |d: &[u32]| d.iter().map(|&n| n as u64).sum();
        (sum(&delays[..self.index.min(delays.len())]), sum(&delays))
    }

    fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }
    pub fn toggle(&mut self) {
        self.playing = !self.playing;
        self.order(Order::Play(self.playing));
    }
    /// Pauses and moves `by` frames, going round at either end.
    pub fn step(&mut self, by: isize) {
        self.playing = false;
        self.order(Order::Step(by));
    }
    /// Goes to the frame this far along the bar.
    pub fn seek(&mut self, along: f32) {
        let last = self.len().saturating_sub(1);
        self.order(Order::Seek((along.clamp(0.0, 1.0) * last as f32).round() as usize));
    }
    pub fn set_rate(&mut self, rate: f64) {
        self.rate = rate;
        self.order(Order::Rate(rate));
    }
    pub fn hold(&self, on: bool) {
        self.order(Order::Hold(on));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
    }
}

/// The run of decoded frames that is kept. It ends where the decoder stands.
struct Cache<'a> {
    open: Box<dyn FnMut() -> Opened + 'a>,
    decoder: Option<Decoder>,
    size: (u32, u32),
    /// The number of the oldest frame kept.
    first: usize,
    kept: VecDeque<Arc<Image>>,
    bytes: usize,
    budget: usize,
    /// Frames in all, once the decoder has reached the end.
    total: Option<usize>,
    delays: Arc<Vec<u32>>,
}

enum Got {
    Frame(Arc<Image>),
    /// Asked past the last frame; this is how many there are.
    End(usize),
    /// Something newer was asked for while decoding towards it.
    Interrupted,
    Failed,
}

impl<'a> Cache<'a> {
    fn new(open: impl FnMut() -> Opened + 'a, delays: Vec<u32>, budget: usize) -> Cache<'a> {
        Cache { open: Box::new(open), decoder: None, size: (0, 0), first: 0, kept: VecDeque::new(), bytes: 0, budget, total: None, delays: Arc::new(delays) }
    }

    fn count(&self) -> usize {
        self.total.unwrap_or(self.delays.len())
    }

    fn delay(&self, i: usize) -> u32 {
        self.delays.get(i).copied().unwrap_or(100)
    }

    fn holds(&self, i: usize) -> bool {
        i >= self.first && i < self.first + self.kept.len()
    }

    fn get(&mut self, i: usize, interrupted: &mut dyn FnMut() -> bool) -> Got {
        if let Some(n) = self.total.filter(|n| i >= *n) {
            return Got::End(n);
        }
        // Behind what is kept: decoders only go forward, so it starts over.
        if i < self.first || self.decoder.is_none() && !self.holds(i) {
            let Some((w, h, decoder)) = (self.open)() else { return Got::Failed };
            (self.size, self.decoder, self.first, self.bytes) = ((w, h), Some(decoder), 0, 0);
            self.kept.clear();
        }
        while i >= self.first + self.kept.len() {
            if interrupted() {
                return Got::Interrupted;
            }
            let Some(frame) = self.decoder.as_mut().and_then(Iterator::next) else {
                let n = self.first + self.kept.len();
                (self.decoder, self.total) = (None, Some(n));
                if self.delays.len() > n {
                    Arc::make_mut(&mut self.delays).truncate(n);
                }
                return Got::End(n);
            };
            self.keep(frame);
        }
        Got::Frame(self.kept[i - self.first].clone())
    }

    fn keep(&mut self, frame: Frame) {
        let at = self.first + self.kept.len();
        if self.delays.get(at) != Some(&frame.delay) {
            let delays = Arc::make_mut(&mut self.delays);
            delays.resize(delays.len().max(at + 1), frame.delay);
            delays[at] = frame.delay;
        }
        self.bytes += frame.px.len();
        let (w, h) = self.size;
        self.kept.push_back(Arc::new(Image { w, h, frames: vec![frame] }));
        // The newest two always stay: the one on screen and the one after it.
        while self.bytes > self.budget && self.kept.len() > 2 {
            if let Some(old) = self.kept.pop_front() {
                self.bytes -= old.bytes();
                self.first += 1;
            }
        }
    }
}

/// `by` frames on from `at`, going round at either end.
fn stepped(at: usize, by: isize, count: usize) -> usize {
    if count == 0 {
        return at;
    }
    (at as isize + by).rem_euclid(count as isize) as usize
}

fn lasts(ms: u32, rate: f64) -> Duration {
    Duration::from_secs_f64(ms as f64 / 1000.0 / rate.max(0.05))
}

/// When the frame after this one belongs on screen. A short stall is made up, so the speed
/// stays true; after a long one the clock starts again instead of racing.
fn next_due(due: Instant, now: Instant, delay: Duration) -> Instant {
    let from = if now.saturating_duration_since(due) > Duration::from_millis(250) { now } else { due };
    from + delay
}

fn play(path: &Path, source: &Source, shared: &Shared, orders: &Receiver<Order>, window: isize) {
    let mut cache = Cache::new(|| source.open(path), source.delays(path), BUDGET);
    *lock(&shared.delays) = cache.delays.clone();
    let (mut target, mut shown) = (0usize, None::<usize>);
    let (mut playing, mut held, mut rate) = (true, false, 1.0f64);
    let mut due = Instant::now();
    let mut inbox = VecDeque::new();
    while !shared.stop.load(Relaxed) {
        while let Some(order) = inbox.pop_front().or_else(|| orders.try_recv().ok()) {
            match order {
                Order::Play(on) => {
                    playing = on;
                    due = Instant::now() + lasts(cache.delay(target), rate);
                }
                Order::Step(by) => {
                    playing = false;
                    target = stepped(target, by, cache.count());
                }
                Order::Seek(to) => target = to.min(cache.count().saturating_sub(1)),
                Order::Rate(to) => rate = to,
                Order::Hold(on) => {
                    held = on;
                    due = Instant::now() + lasts(cache.delay(target), rate);
                }
            }
        }
        let mut newer = || match orders.try_recv() {
            Ok(order) => {
                inbox.push_back(order);
                true
            }
            Err(_) => shared.stop.load(Relaxed),
        };
        if shown != Some(target) {
            match cache.get(target, &mut newer) {
                Got::Frame(image) => {
                    // The frame after the one on screen keeps the clock; a jump restarts it.
                    let follows = playing && !held && shown.is_some_and(|s| target == s + 1 || target == 0 && s + 1 == cache.count());
                    let wait = lasts(cache.delay(target), rate);
                    due = if follows { next_due(due, Instant::now(), wait) } else { Instant::now() + wait };
                    *lock(&shared.delays) = cache.delays.clone();
                    *lock(&shared.next) = Some(Shot { index: target, image });
                    unsafe {
                        let _ = PostMessageW(HWND(window as _), WM_FRAME, WPARAM(0), LPARAM(0));
                    }
                    shown = Some(target);
                }
                Got::End(0) | Got::Failed => return,
                Got::End(n) => {
                    target = if playing { 0 } else { n - 1 };
                    *lock(&shared.delays) = cache.delays.clone();
                }
                Got::Interrupted => {}
            }
            continue;
        }
        // One frame ahead, so the next step costs nothing. This also finds the end.
        if cache.total.is_none() && !cache.holds(target + 1) {
            let _ = cache.get(target + 1, &mut newer);
            *lock(&shared.delays) = cache.delays.clone();
        }
        if !inbox.is_empty() {
            continue;
        }
        if !playing || held || cache.total == Some(1) {
            // Nothing to do until asked.
            match orders.recv() {
                Ok(order) => inbox.push_back(order),
                Err(_) => return,
            }
            continue;
        }
        // Nothing is watching a minimised window.
        if unsafe { IsIconic(HWND(window as _)) }.as_bool() {
            thread::sleep(Duration::from_millis(200));
            due = Instant::now();
            continue;
        }
        let left = due.saturating_duration_since(Instant::now());
        if left.is_zero() {
            target = if cache.total.is_some_and(|n| target + 1 >= n) { 0 } else { target + 1 };
        } else {
            thread::sleep(left.min(Duration::from_millis(8)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn fake(frames: usize) -> Opened {
        let made = (0..frames).map(|n| Frame { px: vec![n as u8; 4], delay: 10 * (n as u32 + 1) });
        Some((1, 1, Box::new(made)))
    }

    fn number(got: Got) -> u8 {
        match got {
            Got::Frame(image) => image.frames[0].px[0],
            _ => panic!("no frame"),
        }
    }

    #[test]
    fn a_short_animation_is_decoded_once_and_steps_both_ways() {
        let opened = Cell::new(0);
        let mut c = Cache::new(|| { opened.set(opened.get() + 1); fake(5) }, vec![10, 20, 30, 40, 50, 60], 1000);
        let mut never = || false;
        for i in [0, 1, 2, 3, 4, 3, 0, 4] {
            assert_eq!(number(c.get(i, &mut never)), i as u8);
        }
        // The index promised six; the file holds five.
        assert!(matches!(c.get(5, &mut never), Got::End(5)));
        assert_eq!((c.count(), c.delays.len(), opened.get()), (5, 5, 1));
        assert_eq!(number(c.get(2, &mut never)), 2);
        assert_eq!(opened.get(), 1);
    }

    #[test]
    fn a_long_animation_keeps_a_window_and_starts_over_behind_it() {
        let opened = Cell::new(0);
        // Room for three frames of four bytes.
        let mut c = Cache::new(|| { opened.set(opened.get() + 1); fake(20) }, Vec::new(), 12);
        let mut never = || false;
        assert_eq!(number(c.get(10, &mut never)), 10);
        assert_eq!((c.first, c.kept.len()), (8, 3));
        assert_eq!(number(c.get(9, &mut never)), 9);
        assert_eq!(opened.get(), 1);
        assert_eq!(number(c.get(3, &mut never)), 3);
        assert_eq!((opened.get(), c.first), (2, 1));
        assert!(matches!(c.get(99, &mut never), Got::End(20)));
        assert_eq!(c.delays.len(), 20);
        assert_eq!(number(c.get(19, &mut never)), 19);
    }

    #[test]
    fn a_newer_request_cuts_in() {
        let mut c = Cache::new(|| fake(20), Vec::new(), 1000);
        let mut left = 4;
        assert!(matches!(c.get(10, &mut || { left -= 1; left == 0 }), Got::Interrupted));
        assert_eq!(number(c.get(2, &mut || false)), 2);
    }

    #[test]
    fn steps_go_round() {
        assert_eq!(stepped(0, -1, 12), 11);
        assert_eq!(stepped(11, 1, 12), 0);
        assert_eq!(stepped(5, -30, 12), 11);
        assert_eq!(stepped(3, 1, 0), 3);
    }

    #[test]
    fn the_clock_keeps_true_speed() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        // Woken a little late: the next frame is still counted from when this one was due.
        assert_eq!(next_due(start, start + ms(12), ms(40)), start + ms(40));
        // After a long stall there is no burst of frames.
        assert_eq!(next_due(start, start + ms(900), ms(40)), start + ms(940));
        assert_eq!(lasts(100, 2.0), ms(50));
    }
}
