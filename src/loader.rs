//! Background decoding so the window never blocks. The newest request always wins.
use crate::decode;
use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::Com::{CoInitializeEx, COINIT_MULTITHREADED},
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};

pub const WM_LOADED: u32 = WM_APP + 1;
const THUMB_SIDE: i32 = 160;
const FULL: u8 = 0;
const PEEK: u8 = 1;
const THUMB: u8 = 2;

pub enum Done {
    Full(PathBuf, Result<Arc<decode::Image>, String>),
    /// A quick first look, shown until the full picture arrives.
    Peek(PathBuf, Arc<decode::Peek>),
    Thumb(PathBuf, Option<(Vec<u8>, u32, u32)>),
}

/// One picture to read: all of it, or only the first look.
pub struct Want {
    pub path: PathBuf,
    pub full: bool,
    pub peek: bool,
}

#[derive(Default)]
struct Queue {
    pictures: VecDeque<Want>,
    thumbs: VecDeque<PathBuf>,
    busy: HashSet<(u8, PathBuf)>,
    done: Vec<Done>,
    window: isize,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

#[derive(Clone)]
pub struct Loader(Arc<Shared>);

fn lock(s: &Shared) -> std::sync::MutexGuard<'_, Queue> {
    s.queue.lock().unwrap_or_else(|e| e.into_inner())
}

impl Loader {
    pub fn new() -> Loader {
        let shared = Arc::new(Shared::default());
        // Three for pictures, so a jump is never stuck behind two stale neighbours.
        for thumbs in [false, false, false, true, true] {
            let s = shared.clone();
            std::thread::spawn(move || worker(s, thumbs));
        }
        Loader(shared)
    }

    pub fn set_window(&self, h: HWND) {
        lock(&self.0).window = h.0 as isize;
        notify(h.0 as isize);
    }

    /// Replaces everything still waiting with this list, most urgent first.
    pub fn want(&self, list: Vec<Want>) {
        let mut q = lock(&self.0);
        let pending: VecDeque<Want> = list
            .into_iter()
            .filter(|w| {
                !q.busy.contains(&(if w.full { FULL } else { PEEK }, w.path.clone()))
                    && !q.done.iter().any(|d| match d {
                        Done::Full(p, _) => *p == w.path,
                        Done::Peek(p, _) => !w.full && *p == w.path,
                        Done::Thumb(..) => false,
                    })
            })
            .collect();
        q.pictures = pending;
        self.0.wake.notify_all();
    }

    pub fn want_thumbs(&self, paths: Vec<PathBuf>) {
        let mut q = lock(&self.0);
        let pending: VecDeque<PathBuf> = paths.into_iter().filter(|p| !q.busy.contains(&(THUMB, p.clone()))).collect();
        q.thumbs = pending;
        self.0.wake.notify_all();
    }

    pub fn drain(&self) -> Vec<Done> {
        std::mem::take(&mut lock(&self.0).done)
    }
}

fn notify(window: isize) {
    if window != 0 {
        unsafe {
            let _ = PostMessageW(HWND(window as _), WM_LOADED, WPARAM(0), LPARAM(0));
        }
    }
}

fn deliver(s: &Shared, done: Done) {
    let window = {
        let mut q = lock(s);
        q.done.push(done);
        q.window
    };
    notify(window);
}

enum Job {
    Picture(Want),
    Thumb(PathBuf),
}

fn worker(s: Arc<Shared>, thumbs: bool) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let Ok(wic) = (unsafe { decode::wic_factory() }) else { return };
    loop {
        let (key, job) = {
            let mut q = lock(&s);
            loop {
                let next = if thumbs {
                    q.thumbs.pop_front().map(|p| ((THUMB, p.clone()), Job::Thumb(p)))
                } else {
                    q.pictures.pop_front().map(|w| ((if w.full { FULL } else { PEEK }, w.path.clone()), Job::Picture(w)))
                };
                if let Some(n) = next {
                    q.busy.insert(n.0.clone());
                    break n;
                }
                q = s.wake.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        // A decoder bug on a hostile file must not take the app down.
        match job {
            Job::Thumb(path) => {
                let t = std::panic::catch_unwind(|| unsafe { decode::thumbnail(&wic, &path, THUMB_SIDE) }).unwrap_or(None);
                deliver(&s, Done::Thumb(path, t));
            }
            Job::Picture(w) if decode::is_video(&w.path) => {
                crate::mark("poster-go");
                if let Some(p) = std::panic::catch_unwind(|| unsafe { crate::video::poster(&wic, &w.path) }).unwrap_or(None) {
                    crate::mark("poster-done");
                    deliver(&s, Done::Peek(w.path.clone(), Arc::new(p)));
                }
            }
            Job::Picture(w) => {
                let mut full = w.full;
                if w.peek {
                    match std::panic::catch_unwind(|| unsafe { decode::peek(&wic, &w.path) }).unwrap_or(None) {
                        Some(p) => deliver(&s, Done::Peek(w.path.clone(), Arc::new(p))),
                        // Small files have no first look: read them whole.
                        None => full = true,
                    }
                }
                if full {
                    let r = std::panic::catch_unwind(|| unsafe { decode::decode(&wic, &w.path) })
                        .unwrap_or_else(|_| Err("This file could not be decoded.".into()));
                    deliver(&s, Done::Full(w.path.clone(), r.map(Arc::new)));
                }
            }
        }
        lock(&s).busy.remove(&key);
    }
}
