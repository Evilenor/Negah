//! Anything that can be slow runs here, off the UI thread, so the window never stops answering.
use crate::app::App;
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED},
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};

pub const WM_JOB: u32 = WM_APP + 3;

/// The second half of a job: applies the result on the window thread.
pub type Apply = Box<dyn FnOnce(&mut App) + Send>;

static DONE: Mutex<Vec<Apply>> = Mutex::new(Vec::new());
/// Jobs that write to disk. The process waits for them before it exits.
static WRITING: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Pure work and WinRT calls (multi-threaded apartment).
    Work,
    /// Shell calls, which want a single-threaded apartment.
    Shell,
    /// Writes a file: finished even if the window is closed meanwhile.
    Write,
}

pub fn run(hwnd: HWND, kind: Kind, work: impl FnOnce() -> Apply + Send + 'static) {
    let window = hwnd.0 as isize;
    if kind == Kind::Write {
        WRITING.fetch_add(1, Ordering::SeqCst);
    }
    std::thread::spawn(move || {
        let model = if kind == Kind::Shell { COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE } else { COINIT_MULTITHREADED };
        unsafe {
            let _ = CoInitializeEx(None, model);
        }
        let apply = catch_unwind(AssertUnwindSafe(work))
            .unwrap_or_else(|_| Box::new(|a: &mut App| a.say("That action failed. Negah is still fine.")));
        if kind == Kind::Write {
            WRITING.fetch_sub(1, Ordering::SeqCst);
        }
        done().push(apply);
        post(window);
    });
}

/// A part of the result of work that is still going on.
pub fn send(window: isize, apply: Apply) {
    done().push(apply);
    post(window);
}

fn done() -> MutexGuard<'static, Vec<Apply>> {
    DONE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn post(window: isize) {
    unsafe {
        let _ = PostMessageW(HWND(window as _), WM_JOB, WPARAM(0), LPARAM(0));
    }
}

pub fn take() -> Vec<Apply> {
    std::mem::take(&mut *done())
}

pub fn wait_for_writes() {
    let until = Instant::now() + Duration::from_secs(60);
    while WRITING.load(Ordering::SeqCst) > 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
}
