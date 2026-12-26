#![windows_subsystem = "windows"]
//! Window, input and message loop. State lives in `app`, pixels in `draw`.
mod anim;
mod app;
mod captions;
mod cc608;
mod embedded;
mod picker;
mod pictures;
mod resume;
mod settings;
mod chrome;
mod decode;
mod defaults;
mod draw;
mod editor;
mod export;
mod field;
mod fill;
mod gfx;
mod guard;
mod heal;
mod jobs;
mod loader;
mod media;
mod menu;
mod mru;
mod paint;
mod privacy;
mod probe;
mod reorder;
mod resize;
mod sandbox;
mod shell;
mod still;
mod stream;
mod teletext;
mod theme;
mod timing;
mod update;
mod install;
mod video;
mod warm;
mod welcome;
mod winrt;

use app::{App, Cmd, Drag, Fly, Modal, TIMER_UI};
use gfx::{contains, rect, width};
use jobs::Kind;
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    mem::size_of,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    time::{Duration, Instant},
};
#[cfg(feature = "testhooks")]
use std::path::Path;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{Com::*, LibraryLoader::GetModuleHandleW},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const MOUSE_LEAVE: u32 = 0x02A3;
const NC_MOUSE_LEAVE: u32 = 0x02A2;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static PLACEMENT: Cell<WINDOWPLACEMENT> = Cell::new(WINDOWPLACEMENT::default());
    static PRESSED: Cell<Option<Cmd>> = const { Cell::new(None) };
static PRESS_AT: Cell<(f32, f32)> = const { Cell::new((0.0, 0.0)) };
    static WHEEL: Cell<f32> = const { Cell::new(0.0) };
    static SWIPE: Cell<f32> = const { Cell::new(0.0) };
    static SWIPED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Runs `f` on the app. None while it is already borrowed (re-entrant message).
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|c| c.try_borrow_mut().ok().and_then(|mut s| s.as_mut().map(f)))
}

unsafe fn redraw(h: HWND) {
    let _ = InvalidateRect(h, None, false);
}

fn top_hit(a: &App, x: f32, y: f32) -> Option<Cmd> {
    a.hits.iter().rev().find(|t| contains(&t.r, x, y)).map(|t| t.cmd)
}

unsafe fn run_cmd(h: HWND, c: Cmd) {
    let modal = with(|a| {
        let m = a.exec(c);
        a.commit_edit();
        m
    });
    if let Some(m) = modal.flatten() {
        run_modal(h, m);
    }
    redraw(h);
}

/// Everything that pumps its own messages runs here, with the state not borrowed.
unsafe fn run_modal(h: HWND, m: Modal) {
    match m {
        Modal::OpenDialog => {
            let current = with(|a| a.path().cloned()).flatten();
            if let Some(p) = shell::open_file_dialog(h, current.as_deref()) {
                with(|a| a.open(p));
            }
        }
        Modal::SaveAs { make, name, original, format, only, quality } => {
            let current = with(|a| a.path().cloned()).flatten();
            let private = with(|a| a.private).unwrap_or_else(|| privacy::is_on());
            let mut choices: Vec<(String, String)> = Vec::new();
            // Under privacy the original is offered only when its details can be cut out.
            if let Some(ext) = original.as_deref().map(decode::ext).filter(|e| !private || privacy::can_clean(e)) {
                choices.push((format!("Original (.{ext})"), ext));
            }
            // The likeliest format leads the list.
            let mut kinds = export::FORMATS.to_vec();
            kinds.sort_by_key(|f| *f != format);
            kinds.truncate(if only { 1 } else { kinds.len() });
            choices.extend(kinds.iter().map(|f| (f.name().to_owned(), f.ext().to_owned())));
            let suggested = format!("{name}.{}", choices[0].1);
            // Cancelling here leaves the resize dialog as it was.
            if let Some(out) = shell::save_file_dialog(h, current.as_deref(), &suggested, &choices) {
                with(|a| {
                    a.resize = None;
                    a.say("Saving...");
                });
                jobs::run(h, Kind::Write, move || {
                    let ext = decode::ext(&out);
                    let ok = match &original {
                        Some(from) if export::same_kind(&ext, &decode::ext(from)) && !private => export::copy_file(from, &out),
                        // Re-encoding a GIF would lose its animation, so it is cleaned or not saved.
                        Some(from) if export::same_kind(&ext, &decode::ext(from)) => {
                            privacy::save_clean(from, &out)
                                || !ext.eq_ignore_ascii_case("gif") && export::encode(&make(), export::Format::of(&ext).unwrap_or(format), quality).is_some_and(|b| export::write_file(&out, &b))
                        }
                        _ => export::encode(&make(), export::Format::of(&ext).unwrap_or(format), quality).is_some_and(|b| export::write_file(&out, &b)),
                    };
                    Box::new(move |a: &mut App| unsafe { a.saved(&out, ok) })
                });
            }
        }
        Modal::Recycle(p) => {
            with(|a| {
                a.keep_place();
                a.video = None; // the players hold the file open
                a.stop_motion();
            });
            let window = h.0 as isize;
            jobs::run(h, Kind::Shell, move || {
                unsafe { shell::recycle(HWND(window as _), &p) };
                Box::new(move |a: &mut App| unsafe {
                    if p.exists() {
                        a.show()
                    } else {
                        a.removed(&p)
                    }
                })
            });
        }
        Modal::Fullscreen => fullscreen(h),
        Modal::SubOpen => {
            let current = with(|a| a.path().cloned()).flatten();
            if let Some(p) = shell::open_subtitle_dialog(h, current.as_deref()) {
                with(|a| a.add_captions(p));
            }
        }
        Modal::FontOpen => {
            if let Some(p) = shell::open_font_dialog(h) {
                with(|a| a.use_font_file(&p));
            }
        }
        Modal::Minimize => {
            let _ = ShowWindow(h, SW_MINIMIZE);
        }
        Modal::Maximize => toggle_maximize(h),
        Modal::Close => {
            let _ = DestroyWindow(h);
        }
        Modal::SetDefault => {
            defaults::register();
            with(|a| a.check_defaults());
        }
        Modal::Previews => {
            defaults::enable_previews();
            with(|a| a.check_defaults());
        }
        Modal::Unregister => {
            defaults::unregister();
            with(|a| {
                a.defaults = defaults::status();
                (a.common, a.previews) = (Default::default(), defaults::previews_installed());
                a.say("Negah was removed from Windows file types");
            });
        }
    }
}

/// Gone at once: off the screen, then silent, then closed.
unsafe fn vanish(h: HWND) {
    let _ = ShowWindow(h, SW_HIDE);
    // Used once, the corner needs no more pointing out.
    defaults::set_u32("CornerHint", 9);
    with(|a| {
        if let Some(v) = &mut a.video {
            v.set_audio(0.0, true);
        }
        a.keep_place();
        a.video = None;
        a.stop_motion();
    });
    let _ = DestroyWindow(h);
}

unsafe fn has_frame(h: HWND) -> bool {
    GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0
}

unsafe fn toggle_maximize(h: HWND) {
    let _ = ShowWindow(h, if IsZoomed(h).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
}

unsafe fn fullscreen(h: HWND) {
    let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
    let going_full = has_frame(h);
    with(|a| a.full = going_full);
    if going_full {
        let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetWindowPlacement(h, &mut wp).is_err() || !GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            return;
        }
        PLACEMENT.set(wp);
        SetWindowLongPtrW(h, GWL_STYLE, (style & !WS_OVERLAPPEDWINDOW.0) as isize);
        let r = mi.rcMonitor;
        let _ = SetWindowPos(h, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
    } else {
        SetWindowLongPtrW(h, GWL_STYLE, (style | WS_OVERLAPPEDWINDOW.0) as isize);
        let wp = PLACEMENT.get();
        let _ = SetWindowPlacement(h, &wp);
        let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
    }
}

unsafe fn slide(a: &mut App, x: f32) {
    let at = |r: &gfx::Rect| ((x - r.left) / width(r).max(1.0)).clamp(0.0, 1.0);
    match a.drag {
        Drag::Seek => {
            let t = at(&a.seek_bar);
            if let Some(v) = &mut a.video {
                let d = v.duration();
                if d.is_finite() {
                    v.seek(d * t as f64);
                }
            } else if let Some(p) = a.motion_mut() {
                p.seek(t);
            }
        }
        Drag::Volume => {
            let t = at(&a.volume_bar);
            a.set_volume(t as f64);
        }
        Drag::Adjust(i) => {
            let Some(r) = a.sliders.iter().find(|s| s.1 == i).map(|s| s.0) else { return };
            let t = at(&r);
            let Some(e) = &mut a.editor else { return };
            if i == editor::BRUSH {
                e.brush = t;
                return;
            }
            if i == editor::INTENSITY {
                e.look.fade = if t > 0.97 { 0.0 } else { 1.0 - t };
            } else if i == editor::STRAIGHTEN {
                let d = ((t * 90.0 - 45.0) * 10.0).round() / 10.0;
                e.look.straighten = if d.abs() < 1.0 { 0.0 } else { d };
            } else {
                let v = if i == editor::VIGNETTE { t } else { t * 2.0 - 1.0 };
                e.look.v[i] = if v.abs() < 0.03 { 0.0 } else { v };
            }
            e.dirty = true;
        }
        Drag::Quality => {
            if let Some(r) = a.resize.as_ref().map(|r| r.slider) {
                a.set_quality(at(&r));
            }
        }
        Drag::Zoom => {
            let z = draw::ZOOM_MIN * (draw::ZOOM_MAX / draw::ZOOM_MIN).powf(at(&a.zoom_bar));
            let c = a.canvas;
            a.zoom_to(z, ((c.left + c.right) / 2.0, (c.top + c.bottom) / 2.0));
        }
        _ => {}
    }
}

unsafe fn press(h: HWND, x: f32, y: f32) {
    // The hidden corner button answers on the press itself: nothing waits for it.
    if with(|a| a.full && a.hits.iter().any(|t| t.cmd == Cmd::Vanish && contains(&t.r, x, y))) == Some(true) {
        return vanish(h);
    }
    SetCapture(h);
    with(|a| {
        if a.grab_quality(x, y) {
            return slide(a, x);
        }
        let overlay = a.settings || a.about || a.welcome || a.rename.is_some() || a.resize.is_some() || a.fly.is_some();
        let knob = a.sliders.iter().find(|s| !overlay && contains(&s.0, x, y)).map(|s| s.1);
        if let Some(i) = knob {
            a.drag = Drag::Adjust(i);
        } else if !overlay && contains(&a.seek_bar, x, y) {
            a.drag = Drag::Seek;
            if let Some(p) = a.motion() {
                p.hold(true);
            }
        } else if !overlay && contains(&a.volume_bar, x, y) {
            a.drag = Drag::Volume;
        } else if !overlay && contains(&a.zoom_bar, x, y) {
            a.drag = Drag::Zoom;
        } else {
            let cmd = top_hit(a, x, y);
            PRESSED.set(cmd);
            PRESS_AT.set((x, y));
            let brush = a.editor.as_ref().is_some_and(|e| e.tab >= editor::ERASE);
            if cmd == Some(Cmd::Compare) {
                a.compare(true);
            } else if cmd.is_none() && brush && !a.erasing && contains(&a.canvas, x, y) && contains(&a.image_rect, x, y) {
                a.drag = Drag::Paint;
                a.stroke = vec![a.fraction(x, y)];
            } else if cmd.is_none() && a.crop_mode && contains(&a.canvas, x, y) {
                a.drag = crop_press(a, x, y);
            } else if (cmd.is_none() || cmd == Some(Cmd::PlayPause) && a.zoom.is_some()) && contains(&a.canvas, x, y) {
                a.drag = Drag::Pan(x, y);
            }
        }
        slide(a, x);
    });
    redraw(h);
}

/// A corner resizes the box, the inside moves it, anywhere else starts a new one.
unsafe fn crop_press(a: &mut App, x: f32, y: f32) -> Drag {
    let grab = 16.0 * draw::scale_factor(a);
    if let Some(s) = a.crop {
        let corners = [(s.left, s.top, s.right, s.bottom), (s.right, s.top, s.left, s.bottom), (s.left, s.bottom, s.right, s.top), (s.right, s.bottom, s.left, s.top)];
        if let Some(c) = corners.iter().find(|c| (x - c.0).abs() <= grab && (y - c.1).abs() <= grab) {
            return Drag::Crop(c.2, c.3);
        }
        if contains(&s, x, y) {
            return Drag::MoveCrop(x, y);
        }
    }
    a.crop = None;
    Drag::Crop(x, y)
}

unsafe fn release(h: HWND, x: f32, y: f32) {
    let pressed = PRESSED.take();
    let cmd = with(|a| {
        if a.drag == Drag::Paint {
            a.end_stroke();
        }
        // Dragging a zoomed video moves it; that must not also pause it.
        let (px, py) = PRESS_AT.get();
        let dragged = matches!(a.drag, Drag::Pan(..)) && (x - px).abs() + (y - py).abs() > 4.0;
        if let Some(p) = a.motion().filter(|_| a.drag == Drag::Seek) {
            p.hold(false);
        }
        a.drag = Drag::None;
        a.compare(false);
        a.commit_edit();
        top_hit(a, x, y).filter(|_| !dragged)
    })
    .flatten();
    let _ = ReleaseCapture();
    match cmd {
        Some(c) if pressed == Some(c) && c != Cmd::Block => run_cmd(h, c),
        _ => redraw(h),
    }
}

unsafe fn moved(h: HWND, x: f32, y: f32) {
    with(|a| {
        if a.mouse != (x, y) {
            // Back at the desk: the next click may well open a video.
            if a.last_move.elapsed() > Duration::from_secs(5) {
                a.wake();
            }
            a.last_move = Instant::now();
        }
        a.mouse = (x, y);
        match a.drag {
            Drag::Pan(px, py) => {
                if a.zoom.is_some() {
                    a.pan.0 += x - px;
                    a.pan.1 += y - py;
                }
                a.drag = Drag::Pan(x, y);
            }
            Drag::Crop(sx, sy) => {
                let r = a.image_rect;
                if r.right > r.left && r.bottom > r.top {
                    let (x0, y0) = (sx.clamp(r.left, r.right), sy.clamp(r.top, r.bottom));
                    let (x1, y1) = (x.clamp(r.left, r.right), y.clamp(r.top, r.bottom));
                    let (mut w, mut ht) = ((x1 - x0).abs(), (y1 - y0).abs());
                    if let Some(ratio) = a.aspect_ratio() {
                        w = w.min(ht * ratio);
                        ht = w / ratio;
                    }
                    let left = if x1 < x0 { x0 - w } else { x0 };
                    let top = if y1 < y0 { y0 - ht } else { y0 };
                    a.crop = (w > 4.0 && ht > 4.0).then(|| rect(left, top, w, ht));
                }
            }
            Drag::MoveCrop(px, py) => {
                let r = a.image_rect;
                if let Some(s) = a.crop {
                    let (w, ht) = (width(&s), s.bottom - s.top);
                    let left = (s.left + x - px).min(r.right - w).max(r.left);
                    let top = (s.top + y - py).min(r.bottom - ht).max(r.top);
                    a.crop = Some(rect(left, top, w, ht));
                }
                a.drag = Drag::MoveCrop(x, y);
            }
            Drag::Paint => {
                let p = a.fraction(x, y);
                if a.stroke.last() != Some(&p) {
                    a.stroke.push(p);
                }
            }
            _ => slide(a, x),
        }
    });
    redraw(h);
}

/// Collects fractional wheel deltas; gives the direction once a whole notch is in.
fn notch(total: &'static std::thread::LocalKey<Cell<f32>>, delta: f32) -> Option<f32> {
    total.with(|t| {
        let sum = if t.get() * delta < 0.0 { delta } else { t.get() + delta };
        let full = sum.abs() >= 0.999;
        t.set(if full { 0.0 } else { sum });
        full.then(|| sum.signum())
    })
}

/// Sideways scrolling pans a zoomed picture, and otherwise swipes between files.
unsafe fn swipe(h: HWND, delta: f32) {
    let step = with(|a| {
        if a.zoom.is_some() {
            a.pan.0 -= delta * 80.0;
            return None;
        }
        if a.settings || a.about || a.welcome || a.rename.is_some() || a.resize.is_some() || a.fly.is_some() || a.editor.is_some() {
            return None;
        }
        // One swipe keeps sending after the fingers lift, so steps are spaced out.
        let ready = SWIPED.get().map_or(true, |t| t.elapsed() > Duration::from_millis(300));
        notch(&SWIPE, delta).filter(|_| ready).map(|n| if n > 0.0 { Cmd::Next } else { Cmd::Prev })
    })
    .flatten();
    match step {
        Some(c) => {
            SWIPED.set(Some(Instant::now()));
            run_cmd(h, c);
        }
        None => redraw(h),
    }
}

unsafe fn wheel(h: HWND, delta: f32, x: f32, y: f32) {
    let step = with(|a| {
        if a.pick != 0 {
            a.pick_scroll = (a.pick_scroll - delta * 102.0).max(0.0);
            return None;
        }
        if a.settings {
            a.settings_scroll = (a.settings_scroll - delta * 64.0).max(0.0);
            return None;
        }
        if a.about {
            a.about_scroll = (a.about_scroll - delta * 64.0).max(0.0);
            return None;
        }
        if a.welcome {
            a.welcome_scroll = (a.welcome_scroll - delta * 64.0).max(0.0);
            return None;
        }
        if a.rename.is_some() || a.resize.is_some() {
            return None;
        }
        if a.fly.is_some() {
            a.menu_scroll = (a.menu_scroll - delta * 68.0).max(0.0);
            return None;
        }
        if contains(&a.panel_box, x, y) {
            a.panel_scroll = (a.panel_scroll - delta * 64.0).max(0.0);
            return None;
        }
        if !contains(&a.canvas, x, y) {
            // A touchpad sends many small deltas: one file per whole notch.
            return notch(&WHEEL, delta).map(|n| if n > 0.0 { Cmd::Prev } else { Cmd::Next });
        }
        // Over a video the wheel sets the volume; with Ctrl (or a pinch) it zooms.
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
        if a.video.is_some() && !ctrl {
            let v = a.volume + 0.05 * delta as f64;
            a.set_volume(v);
        } else if !a.crop_mode {
            a.zoom_step(1.2f32.powf(delta), (x, y));
        }
        None
    })
    .flatten();
    match step {
        Some(c) => run_cmd(h, c),
        None => redraw(h),
    }
}

unsafe fn key(h: HWND, vk: VIRTUAL_KEY) {
    // While a list is up, keys belong to it: letters search, the rest moves or leaves.
    if with(|a| a.pick != 0).unwrap_or(false) {
        match vk {
            VK_ESCAPE => run_cmd(h, Cmd::Escape),
            VK_RETURN => {
                if let Some(i) = with(|a| picker::entries(a).first().map(|e| e.0)).flatten() {
                    run_cmd(h, Cmd::Choose(i));
                }
            }
            VK_UP => wheel(h, 1.0 / 3.0, 0.0, 0.0),
            VK_DOWN => wheel(h, -1.0 / 3.0, 0.0, 0.0),
            VK_PRIOR => wheel(h, 3.0, 0.0, 0.0),
            VK_NEXT => wheel(h, -3.0, 0.0, 0.0),
            _ => {}
        }
        return;
    }
    if with(|a| a.rename.is_some() || a.resize.is_some()).unwrap_or(false) {
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
        return match with(|a| a.type_key(vk, ctrl)).flatten() {
            Some(c) => run_cmd(h, c),
            None => redraw(h),
        };
    }
    if vk == VK_RETURN && with(|a| a.welcome && !a.settings && !a.about && a.fly.is_none()).unwrap_or(false) {
        return run_cmd(h, Cmd::Welcome);
    }
    let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
    let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
    let Some((video, moving, paused, crop, count, full)) =
        with(|a| (a.video.is_some(), a.motion().is_some(), a.motion().is_some_and(|p| !p.playing()), a.crop_mode, a.files.len(), a.full))
    else {
        return;
    };
    let c = if ctrl {
        match vk {
            VK_O => Cmd::Open,
            VK_S => Cmd::Save,
            VK_P => Cmd::Print,
            VK_C if shift => Cmd::CopyPath,
            VK_C => Cmd::Copy,
            VK_L => Cmd::LockScreen,
            VK_B => Cmd::Wallpaper,
            VK_W => Cmd::Close,
            VK_R => Cmd::Rotate,
            VK_E => Cmd::Edit,
            VK_OEM_PLUS | VK_ADD => Cmd::ZoomIn,
            VK_OEM_MINUS | VK_SUBTRACT => Cmd::ZoomOut,
            VK_0 | VK_NUMPAD0 => Cmd::Fit,
            VK_1 | VK_NUMPAD1 => Cmd::Actual,
            VK_Z => Cmd::Undo,
            VK_Y => Cmd::Redo,
            VK_LEFT => Cmd::Prev,
            VK_RIGHT => Cmd::Next,
            _ => return,
        }
    } else {
        match vk {
            // A paused animation is being looked through: the arrows walk its frames.
            VK_LEFT if paused => Cmd::FrameBack,
            VK_RIGHT if paused => Cmd::FrameFwd,
            // A video filling the screen is being watched: the arrows jump through it.
            // PgUp and PgDn, or Ctrl with the arrows, still change files.
            VK_LEFT if video && full => Cmd::Back,
            VK_RIGHT if video && full => Cmd::Fwd,
            VK_LEFT | VK_PRIOR => Cmd::Prev,
            VK_RIGHT | VK_NEXT => Cmd::Next,
            VK_HOME => Cmd::Item(0),
            VK_END => Cmd::Item(count.saturating_sub(1)),
            VK_OEM_PLUS | VK_ADD => Cmd::ZoomIn,
            VK_OEM_MINUS | VK_SUBTRACT => Cmd::ZoomOut,
            VK_0 | VK_NUMPAD0 => Cmd::Fit,
            VK_1 | VK_NUMPAD1 => Cmd::Actual,
            VK_R => Cmd::Rotate,
            VK_H => Cmd::Flip,
            VK_C if video => Cmd::SubToggle,
            VK_OEM_4 if video => Cmd::SubShift(-1),
            VK_OEM_6 if video => Cmd::SubShift(1),
            VK_C => Cmd::Crop,
            VK_Z => Cmd::Fill,
            VK_B if full => Cmd::Tuck,
            VK_E => Cmd::Edit,
            VK_SPACE if video || moving => Cmd::PlayPause,
            VK_SPACE => Cmd::Next,
            VK_K => Cmd::PlayPause,
            VK_J => Cmd::Back,
            VK_L => Cmd::Fwd,
            VK_OEM_COMMA => Cmd::FrameBack,
            VK_OEM_PERIOD => Cmd::FrameFwd,
            VK_UP | VK_DOWN => {
                with(|a| {
                    // Volume for video; for a zoomed photo, move up and down it.
                    let up = if vk == VK_UP { 1.0 } else { -1.0 };
                    if a.video.is_some() {
                        let v = a.volume + 0.05 * up as f64;
                        a.set_volume(v);
                    } else if a.zoom.is_some() {
                        a.pan.1 += 80.0 * up;
                    }
                });
                return redraw(h);
            }
            VK_M => Cmd::Mute,
            VK_I => Cmd::Info,
            VK_T => Cmd::Film,
            VK_F5 => Cmd::Slideshow,
            VK_F | VK_F11 => Cmd::Full,
            VK_F1 => Cmd::About,
            VK_F2 => Cmd::Rename,
            VK_DELETE => Cmd::Delete,
            VK_RETURN if crop => Cmd::ApplyCrop,
            VK_RETURN => Cmd::Full,
            VK_ESCAPE => Cmd::Escape,
            _ => return,
        }
    };
    run_cmd(h, c);
}

unsafe fn client_point(h: HWND, lp: LPARAM) -> (f32, f32) {
    let mut p = POINT { x: lp.0 as u16 as i16 as i32, y: (lp.0 >> 16) as u16 as i16 as i32 };
    let _ = ScreenToClient(h, &mut p);
    (p.x as f32, p.y as f32)
}

/// Custom title bar: caption drag, top resize edge and Windows 11 snap layouts.
unsafe fn hit_test(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let r = DefWindowProcW(h, msg, wp, lp);
    if r.0 != HTCLIENT as isize {
        return r;
    }
    let (x, y) = client_point(h, lp);
    let k = GetDpiForWindow(h) as f32 / 96.0;
    if !IsZoomed(h).as_bool() && y < 6.0 * k {
        let mut rc = RECT::default();
        let _ = GetClientRect(h, &mut rc);
        let code = if x < 8.0 * k { HTTOPLEFT } else if x > rc.right as f32 - 8.0 * k { HTTOPRIGHT } else { HTTOP };
        return LRESULT(code as isize);
    }
    let (cmd, bar) = with(|a| (top_hit(a, x, y), draw::TITLE_H * draw::scale_factor(a))).unwrap_or((None, 0.0));
    match cmd {
        Some(Cmd::Maximize) => LRESULT(HTMAXBUTTON as isize),
        None if y < bar => LRESULT(HTCAPTION as isize),
        _ => r,
    }
}

unsafe fn track_leave(h: HWND, flags: TRACKMOUSEEVENT_FLAGS) {
    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: flags, hwndTrack: h, dwHoverTime: 0 };
    let _ = TrackMouseEvent(&mut t);
}

/// Recreates the renderer after the GPU device was lost.
unsafe fn rebuild(h: HWND) {
    APP.with(|c| {
        let Ok(mut slot) = c.try_borrow_mut() else { return };
        let Some(old) = slot.take() else { return };
        let path = old.path().cloned();
        drop(old); // the old swap chain must be gone before a new one is made
        let mut rc = RECT::default();
        let _ = GetClientRect(h, &mut rc);
        if let Ok(mut a) = App::new(h, rc.right.max(1) as u32, rc.bottom.max(1) as u32, loader::Loader::new()) {
            a.full = !has_frame(h);
            if let Some(p) = path {
                a.open(p);
            }
            *slot = Some(a);
        }
    });
    redraw(h);
}

unsafe fn save_window(h: HWND) {
    let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    if has_frame(h) && GetWindowPlacement(h, &mut wp).is_ok() {
        let r = wp.rcNormalPosition;
        defaults::set_u32("Width", (r.right - r.left) as u32);
        defaults::set_u32("Height", (r.bottom - r.top) as u32);
        defaults::set_u32("Maximized", IsZoomed(h).as_bool() as u32);
    }
}

unsafe fn handle(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let x = lp.0 as u16 as i16 as f32;
    let y = (lp.0 >> 16) as u16 as i16 as f32;
    match msg {
        WM_NCCALCSIZE if wp.0 != 0 && has_frame(h) => {
            let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
            let top = p.rgrc[0].top;
            DefWindowProcW(h, msg, wp, lp);
            let d = GetDpiForWindow(h);
            let pad = if IsZoomed(h).as_bool() { GetSystemMetricsForDpi(SM_CYSIZEFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d) } else { 0 };
            p.rgrc[0].top = top + pad;
        }
        WM_NCHITTEST if has_frame(h) => return hit_test(h, msg, wp, lp),
        WM_NCMOUSEMOVE if wp.0 == HTMAXBUTTON as usize => {
            let (x, y) = client_point(h, lp);
            track_leave(h, TME_LEAVE | TME_NONCLIENT);
            moved(h, x, y);
        }
        WM_NCLBUTTONDOWN if wp.0 == HTMAXBUTTON as usize => {}
        WM_NCLBUTTONUP if wp.0 == HTMAXBUTTON as usize => toggle_maximize(h),
        NC_MOUSE_LEAVE | MOUSE_LEAVE => {
            with(|a| a.mouse = (-1.0, -1.0));
            redraw(h);
        }
        WM_PAINT => {
            let ok = with(|a| draw::render(a, None)).unwrap_or(true);
            let _ = ValidateRect(h, None);
            if !ok {
                rebuild(h);
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => redraw(h),
        WM_DPICHANGED => {
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        WM_GETMINMAXINFO => {
            let k = GetDpiForWindow(h) as f32 / 96.0;
            let m = &mut *(lp.0 as *mut MINMAXINFO);
            m.ptMinTrackSize = POINT { x: (520.0 * k) as i32, y: (380.0 * k) as i32 };
        }
        loader::WM_LOADED => {
            with(|a| a.loaded());
            redraw(h);
        }
        video::WM_MEDIA => {
            with(|a| a.media_event(wp.0 as u32, (lp.0 & 0xFF) as usize, (lp.0 >> 8) as u32));
            redraw(h);
        }
        anim::WM_FRAME => {
            if with(|a| a.frame_ready()) == Some(true) {
                redraw(h);
            }
        }
        jobs::WM_JOB => {
            if with(|a| jobs::take().into_iter().for_each(|apply| apply(a))).is_none() {
                jobs::post(h.0 as isize);
            }
            redraw(h);
        }
        WM_TIMER => {
            let front = GetForegroundWindow() == h;
            let dirty = with(|a| {
                let had = (a.toast.is_some(), a.jump.is_some(), a.resumed.is_some());
                a.timer(wp.0);
                // A playing video keeps the output ready for the next one, however long it runs.
                if front && a.video.as_ref().is_some_and(|v| v.playing()) {
                    a.wake();
                }
                let idle = a.last_move.elapsed().as_secs_f32();
                if a.full && front && idle > 2.5 && a.drag == Drag::None {
                    SetCursor(None);
                }
                wp.0 != TIMER_UI || had != (a.toast.is_some(), a.jump.is_some(), a.resumed.is_some()) || (a.full && (2.4..3.2).contains(&idle))
            });
            if dirty.unwrap_or(false) {
                redraw(h);
            }
        }
        WM_MOUSEMOVE => {
            track_leave(h, TME_LEAVE);
            moved(h, x, y);
        }
        WM_LBUTTONDOWN => press(h, x, y),
        WM_LBUTTONUP => release(h, x, y),
        WM_LBUTTONDBLCLK => {
            // Two quick clicks on anything that plays or presses are two clicks: pausing and
            // resuming must never resize the window. Only a still picture, outside crop and
            // the editor, goes full screen by double-click.
            let still = with(|a| {
                a.video.is_none() && a.motion().is_none() && a.editor.is_none() && !a.crop_mode && contains(&a.canvas, x, y) && top_hit(a, x, y).is_none()
            });
            if still == Some(true) {
                run_cmd(h, Cmd::Full);
            } else {
                press(h, x, y);
            }
        }
        WM_CAPTURECHANGED => {
            with(|a| {
                a.drag = Drag::None;
                a.stroke.clear();
                a.compare(false);
            });
        }
        WM_RBUTTONUP => {
            if with(|a| a.path().is_some()).unwrap_or(false) {
                with(|a| {
                    if a.pick == 0 && a.editor.is_none() && a.rename.is_none() && a.resize.is_none() && !a.settings && !a.about && !a.welcome {
                        a.sub = false;
                        a.fly = Some(Fly::More);
                        a.menu_scroll = 0.0;
                        a.fly_at = Some((x, y));
                    }
                });
                redraw(h);
            }
        }
        WM_MOUSEWHEEL => {
            let (x, y) = client_point(h, lp);
            wheel(h, (wp.0 >> 16) as u16 as i16 as f32 / 120.0, x, y);
        }
        WM_MOUSEHWHEEL => swipe(h, (wp.0 >> 16) as u16 as i16 as f32 / 120.0),
        WM_XBUTTONUP => {
            run_cmd(h, if (wp.0 >> 16) & 0xFFFF == 1 { Cmd::Prev } else { Cmd::Next });
            return LRESULT(1);
        }
        WM_KEYDOWN => key(h, VIRTUAL_KEY(wp.0 as u16)),
        WM_CHAR => {
            with(|a| a.type_char(wp.0 as u32));
            redraw(h);
        }
        WM_DROPFILES => {
            let drop = HDROP(wp.0 as _);
            let mut buf = vec![0u16; 32768];
            let n = DragQueryFileW(drop, 0, Some(&mut buf)) as usize;
            DragFinish(drop);
            if n > 0 {
                let p = PathBuf::from(OsString::from_wide(&buf[..n]));
                with(|a| if captions::is_subtitle(&p) { a.add_captions(p) } else { a.open(p) });
                redraw(h);
            }
        }
        WM_ACTIVATE => {
            if wp.0 & 0xFFFF == 0 {
                with(|a| (a.fly, a.sub) = (None, false));
                redraw(h);
            }
            if wp.0 & 0xFFFF != 0 {
                with(|a| {
                    a.sync_privacy();
                    a.wake();
                    a.rescan();
                    if a.settings || a.welcome {
                        a.check_defaults();
                    }
                });
                redraw(h);
            }
        }
        WM_ACTIVATEAPP if wp.0 == 0 => {
            with(|a| a.rest());
        }
        WM_SETTINGCHANGE => {
            with(|a| (a.theme, a.lively) = (theme::Theme::load(a.theme_mode), app::motion_allowed()));
            redraw(h);
        }
        WM_DESTROY => {
            save_window(h);
            with(|a| {
                a.keep_place();
                a.video = None;
            });
            PostQuitMessage(0);
        }
        _ if msg == privacy::changed_message() => {
            with(|a| a.sync_privacy());
            redraw(h);
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    LRESULT(0)
}

/// A bug in one handler must not take the window down.
unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe { handle(h, msg, wp, lp) })).unwrap_or_else(|_| {
        let _ = ValidateRect(h, None);
        LRESULT(0)
    })
}

unsafe fn create_window() -> Result<HWND> {
    let inst: HINSTANCE = GetModuleHandleW(None)?.into();
    let class = w!("NegahWindow");
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(wndproc),
        hInstance: inst,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hIcon: LoadIconW(inst, PCWSTR(1 as _)).unwrap_or_default(),
        lpszClassName: class,
        ..Default::default()
    };
    RegisterClassExW(&wc);
    let k = GetDpiForSystem() as f32 / 96.0;
    let mut work = RECT::default();
    let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut _ as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    let (aw, ah) = ((work.right - work.left).max(640), (work.bottom - work.top).max(480));
    let w = (defaults::get_u32("Width", (1200.0 * k) as u32) as i32).min(aw);
    let h = (defaults::get_u32("Height", (800.0 * k) as u32) as i32).min(ah);
    CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        class,
        w!("Negah"),
        WS_OVERLAPPEDWINDOW,
        work.left + (aw - w) / 2,
        work.top + (ah - h) / 2,
        w,
        h,
        None,
        None,
        inst,
        None,
    )
}

unsafe fn pump(msg: &mut MSG) -> bool {
    while PeekMessageW(msg, None, 0, 0, PM_REMOVE).as_bool() {
        if msg.message == WM_QUIT {
            return false;
        }
        let _ = TranslateMessage(msg);
        DispatchMessageW(msg);
    }
    true
}

/// Like `pump`, but the person's own clicks, keys and wheel are noted and ignored,
/// so a test window on a busy desktop measures only itself.
#[cfg(feature = "testhooks")]
unsafe fn pump_quiet(msg: &mut MSG, touched: &mut Vec<u32>) -> bool {
    while PeekMessageW(msg, None, 0, 0, PM_REMOVE).as_bool() {
        let m = msg.message;
        if m == WM_QUIT {
            return false;
        }
        if (WM_KEYFIRST..=WM_KEYLAST).contains(&m) || (WM_MOUSEFIRST + 1..=WM_MOUSELAST).contains(&m) {
            touched.push(m);
            continue;
        }
        DispatchMessageW(msg);
    }
    true
}

/// Shows a test window without ever taking the keyboard from the person at the desk.
#[cfg(feature = "testhooks")]
unsafe fn show_unfocused(h: HWND) {
    let _ = ShowWindow(h, SW_HIDE);
    SetWindowLongPtrW(h, GWL_EXSTYLE, GetWindowLongPtrW(h, GWL_EXSTYLE) | WS_EX_NOACTIVATE.0 as isize);
    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
}

/// Test hook: steps through the folder and reports how long each file took to appear.
/// With no pause between steps it doubles as a stress test.
#[cfg(feature = "testhooks")]
unsafe fn walk(h: HWND, report: &Path, steps: usize, pause: u64, file: PathBuf) {
    // Off the desktop, so a test never takes the person's keys or clicks.
    let _ = SetWindowPos(h, None, -20000, 0, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    show_unfocused(h);
    with(|a| a.open(file));
    let mut msg = MSG::default();
    let mut out = String::new();
    let mut touched = Vec::new();
    for i in 0..=steps {
        let start = Instant::now();
        if i > 0 {
            with(|a| a.step(1));
        }
        let mut seen = false;
        let mut first = None;
        while !seen && pump_quiet(&mut msg, &mut touched) && start.elapsed() < Duration::from_secs(10) {
            seen = with(|a| {
                if a.clip {
                    let playing = a.video.as_mut().is_some_and(|v| {
                        v.tick();
                        v.size().0 > 0
                    });
                    if first.is_none() && (playing || a.peek().is_some()) {
                        first = Some(start.elapsed().as_millis());
                    }
                    playing || a.video_error.is_some()
                } else {
                    a.image().is_some() || a.peek().is_some() || a.path().is_some_and(|p| a.errors.contains_key(p))
                }
            })
            .unwrap_or(false);
            if !seen {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        redraw(h);
        let _ = UpdateWindow(h);
        let ms = start.elapsed().as_millis();
        // Look at it for a moment, as a person would; neighbours load meanwhile.
        let look = Instant::now();
        let mut frames = 0;
        while look.elapsed() < Duration::from_millis(pause) && pump_quiet(&mut msg, &mut touched) {
            if with(|a| a.video.as_mut().is_some_and(|v| v.tick())).unwrap_or(false) {
                frames += 1;
                redraw(h);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let line = with(|a| {
            let name = a.path().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy().into_owned();
            let failed = a.video_error.clone().or_else(|| a.path().and_then(|p| a.errors.get(p).cloned()));
            let video = a.video.as_ref().map(|v| format!(" frames={frames} pos={:.1} dur={:.1}", v.position(), v.duration()));
            format!(
                "{name} {ms} ms{}{}{}{}\n",
                first.map(|f| format!(" (first picture {f} ms)")).unwrap_or_default(),
                video.unwrap_or_default(),
                failed.map(|e| format!(" (message: {e})")).unwrap_or_default(),
                if seen { "" } else { " NEVER APPEARED" }
            )
        });
        out += &line.unwrap_or_default();
    }
    if !touched.is_empty() {
        out += &format!("ignored input messages: {touched:x?}\n");
    }
    let _ = std::fs::write(report, out);
}

/// Test hook for a folder holding a large picture, a small one and a video, in that order:
/// drives zoom, full-screen layout and every way of stepping, and checks where each file lands.
/// Full screen is laid out by size alone, so nothing appears on the person's desk.
#[cfg(feature = "testhooks")]
unsafe fn zoom_test(h: HWND, report: &Path, first: PathBuf) {
    let size = |w: i32, ht: i32| {
        let _ = SetWindowPos(h, None, -20000, 0, w, ht, SWP_NOZORDER | SWP_NOACTIVATE);
    };
    size(1200, 800);
    show_unfocused(h);
    with(|a| a.open(first));
    let mut msg = MSG::default();
    let mut ignored = Vec::new();
    let mut settle = |ms: u64| {
        let until = Instant::now() + Duration::from_millis(ms);
        while pump_quiet(&mut msg, &mut ignored) && Instant::now() < until {
            with(|a| a.video.as_mut().map(|v| v.tick()));
            std::thread::sleep(Duration::from_millis(5));
        }
        redraw(h);
        let _ = UpdateWindow(h);
    };
    let mut out = String::new();
    // zoom, scale, fit scale, picture box, view box, file index
    let view = || with(|a| (a.zoom, a.scale_now, a.fit, a.image_rect, a.canvas, a.index)).unwrap_or_default();
    let cmd = |c: Cmd| {
        with(|a| {
            let _ = a.exec(c);
        });
    };
    let full = |on: bool| {
        with(|a| a.full = on);
        if on { size(1920, 1080) } else { size(1200, 800) }
    };
    // A picture larger than the view leaves no gap; a smaller one sits in the middle.
    let placed = |r: gfx::Rect, c: gfx::Rect| {
        let axis = |a0: f32, a1: f32, b0: f32, b1: f32| {
            if a1 - a0 >= b1 - b0 { a0 <= b0 + 1.0 && a1 >= b1 - 1.0 } else { (a0 + a1 - b0 - b1).abs() <= 2.0 }
        };
        r.right > r.left && axis(r.left, r.right, c.left, c.right) && axis(r.top, r.bottom, c.top, c.bottom)
    };
    macro_rules! check {
        ($name:expr, $ok:expr) => {{
            let ok = $ok;
            let (z, s, f, r, c, i) = view();
            out += &format!(
                "{} {} [file {i} zoom {z:?} scale {s:.3} fit {f:.3} picture {:.0}x{:.0} view {:.0}x{:.0}]\n",
                if ok { "PASS" } else { "FAIL" }, $name, width(&r), r.bottom - r.top, width(&c), c.bottom - c.top
            );
        }};
    }
    macro_rules! place {
        () => {{
            let v = view();
            placed(v.3, v.4)
        }};
    }
    settle(1500);
    let fit = view().1;
    check!("opens fitted and centred", view().0.is_none() && fit == view().2 && place!());
    for _ in 0..4 {
        cmd(Cmd::ZoomIn);
        settle(30);
    }
    check!("zoom in", view().1 > fit * 1.5 && place!());
    let (_, s0, _, r0, c, _) = view();
    let at = (c.left + width(&c) * 0.3, c.top + (c.bottom - c.top) * 0.6);
    with(|a| a.zoom_to(s0 * 1.5, at));
    settle(30);
    let r1 = view().3;
    let drift_x = ((at.0 - r0.left) / width(&r0) - (at.0 - r1.left) / width(&r1)) * width(&r1);
    let drift_y = ((at.1 - r0.top) / (r0.bottom - r0.top) - (at.1 - r1.top) / (r1.bottom - r1.top)) * (r1.bottom - r1.top);
    check!("zoom keeps the point under the cursor", drift_x.abs() <= 2.0 && drift_y.abs() <= 2.0);
    with(|a| a.pan = (1e6, 1e6));
    settle(30);
    check!("dragging stops at the edge", place!());
    let before = view().1;
    full(true);
    settle(100);
    check!("full screen keeps the zoom", view().1 == before && place!());
    cmd(Cmd::Fit);
    settle(30);
    check!("fit in full screen", view().0.is_none() && place!());
    cmd(Cmd::Actual);
    settle(30);
    check!("actual size", view().1 == 1.0 && place!());
    full(false);
    settle(100);
    check!("leaving full screen keeps 100%", view().1 == 1.0 && place!());
    cmd(Cmd::Fit);
    settle(30);
    let wide = width(&view().3) > view().3.bottom - view().3.top;
    cmd(Cmd::Rotate);
    settle(100);
    check!("rotate turns and refits", wide != (width(&view().3) > view().3.bottom - view().3.top) && place!());

    tap(h, VK_RIGHT);
    settle(600);
    check!("right arrow: next file starts fresh and fitted", view().5 == 1 && view().0.is_none() && view().1 > 1.0 && place!());
    full(true);
    settle(100);
    check!("small picture fills the full screen", view().1 > 1.0 && place!());
    full(false);
    settle(100);
    check!("small picture still fills the window", view().1 > 1.0 && place!());

    let c = view().4;
    for _ in 0..3 {
        wheel(h, -0.25, c.left + 40.0, c.bottom + 12.0);
    }
    let held = view().5;
    wheel(h, -0.25, c.left + 40.0, c.bottom + 12.0);
    settle(2500);
    check!("touchpad scroll: one file per whole notch", held == 1 && view().5 == 2);
    check!("video fits the view", view().0.is_none() && place!());
    let fit = view().1;
    cmd(Cmd::ZoomIn);
    cmd(Cmd::ZoomIn);
    settle(200);
    check!("video zooms in", view().1 > fit * 1.2 && place!());
    full(true);
    settle(200);
    check!("zoomed video in full screen", place!());
    cmd(Cmd::Fit);
    settle(200);
    check!("video fit in full screen", view().0.is_none() && place!());
    full(false);
    settle(200);

    swipe(h, 1.0);
    swipe(h, 1.0);
    settle(600);
    check!("one swipe moves one file", view().5 == 0);
    swipe(h, -1.0);
    settle(600);
    check!("swipe back", view().5 == 2);
    SendMessageW(h, WM_XBUTTONUP, WPARAM(1 << 16), LPARAM(0));
    settle(600);
    check!("mouse back button", view().5 == 1);
    SendMessageW(h, WM_XBUTTONUP, WPARAM(2 << 16), LPARAM(0));
    settle(600);
    check!("mouse forward button", view().5 == 2);
    let _ = std::fs::write(report, out);
}

/// Saves one rendered frame to a PNG. Used by CI to check the interface.
#[cfg(feature = "testhooks")]
unsafe fn screenshot(h: HWND, out: &Path, ui: Option<&str>, file: PathBuf) {
    // Off the desktop, so a test never takes the person's keys or clicks.
    let _ = SetWindowPos(h, None, -20000, 0, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    show_unfocused(h);
    with(|a| a.open(file));
    let start = Instant::now();
    let mut msg = MSG::default();
    while pump(&mut msg) && start.elapsed() < Duration::from_secs(8) {
        let ready = with(|a| match &mut a.video {
            Some(v) => {
                v.tick();
                v.position() > 0.2
            }
            None => a.image().is_some(),
        });
        if ready.unwrap_or(false) && start.elapsed() > Duration::from_millis(700) {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    if ui == Some("jump") {
        let _ = SetWindowPos(h, None, -20000, 0, 1600, 900, SWP_NOZORDER | SWP_NOACTIVATE);
        with(|a| (a.full, a.last_move) = (true, Instant::now()));
    }
    if let Some(v @ ("small" | "small-info")) = ui {
        let _ = SetWindowPos(h, None, -20000, 0, 700, 520, SWP_NOZORDER | SWP_NOACTIVATE);
        with(|a| {
            a.info = v == "small-info";
            a.last_move = Instant::now();
        });
    }
    if let Some(v @ ("erase" | "draw" | "info" | "private-info")) = ui {
        with(|a| {
            if v.ends_with("info") {
                a.private = v == "private-info";
                a.info = true;
                a.read_meta();
                return;
            }
            let _ = a.exec(Cmd::Edit);
            let _ = a.exec(Cmd::EditTab(if v == "erase" { editor::ERASE } else { editor::DRAW }));
            let _ = draw::render(a, None);
            a.stroke = vec![(0.64, 0.31), (0.82, 0.31), (0.82, 0.22), (0.64, 0.22), (0.64, 0.40), (0.82, 0.40)];
            if v == "erase" {
                if let Some(e) = &mut a.editor {
                    e.brush = 1.0; e.spot = false;
                }
            }
            a.end_stroke();
        });
        let start = Instant::now();
        while pump(&mut msg) && start.elapsed() < Duration::from_secs(20) {
            if with(|a| !a.erasing && (!v.ends_with("info") || !a.meta.is_empty())).unwrap_or(true) {
                println!("{v} ready after {} ms", start.elapsed().as_millis());
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    if let Some(v @ ("resize" | "resize-list")) = ui {
        with(|a| a.open_resize());
        let start = Instant::now();
        while pump(&mut msg) && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(15));
        }
        if v == "resize-list" {
            with(|a| a.resize_click(Cmd::ResizeDrop(1)));
        }
    }
    if let Some(mode @ ("full" | "full-fit" | "full-zoom")) = ui {
        run_cmd(h, Cmd::Full);
        with(|a| {
            match mode { "full" => { let _ = a.exec(Cmd::Actual); } "full-zoom" => { let _ = a.exec(Cmd::ZoomTo(300)); } _ => {} }
            a.last_move = Instant::now();
        });
    }
    if let Some(v @ ("corner" | "subs" | "subs-full" | "subs-menu" | "resumed" | "hint" | "tools" | "fonts" | "tracks")) = ui {
        if v == "corner" || v == "subs-full" || v == "hint" || v == "tools" {
            let _ = SetWindowPos(h, None, -20000, 0, 1600, 900, SWP_NOZORDER | SWP_NOACTIVATE);
            with(|a| a.full = true);
        }
        let start = Instant::now();
        while pump(&mut msg) && start.elapsed() < Duration::from_millis(1500) {
            with(|a| {
                if let Some(v) = &mut a.video {
                    v.tick();
                }
            });
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    // Thumbnails are asked for by drawing the strip, and arrive a little later.
    if ui == Some("film") {
        with(|a| { a.film = true; let _ = draw::render(a, None); });
        let start = Instant::now();
        while pump(&mut msg) && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    with(|a| {
        match ui {
            Some("actual") => {
                let _ = a.exec(Cmd::Actual);
            }
            Some("film") => a.film = true,
            Some(v @ ("more" | "setas")) => {
                a.fly = Some(Fly::More);
                a.sub = v == "setas";
            }
            Some("rename") => {
                let _ = a.exec(Cmd::Rename);
            }
            Some("context") => {
                a.fly = Some(Fly::More);
                a.fly_at = Some((60.0, 90.0));
            }
            Some(v @ ("edit" | "crop" | "filter")) => {
                let _ = a.exec(Cmd::Edit);
                if v == "crop" {
                    let _ = a.exec(Cmd::EditTab(0));
                    let _ = draw::render(a, None);
                    let _ = a.exec(Cmd::Aspect(2));
                } else if v == "filter" {
                    let _ = a.exec(Cmd::EditTab(2));
                    let _ = a.exec(Cmd::Filter(6));
                } else if let Some(e) = &mut a.editor {
                    e.look.v[0] = 0.25;
                    e.look.v[5] = 0.4;
                    e.dirty = true;
                }
            }
            Some("menu") => a.fly = Some(Fly::More),
            Some(v @ ("private" | "private-menu" | "private-settings" | "private-info")) => {
                a.private = true;
                if v == "private-menu" {
                    a.fly = Some(Fly::More);
                    a.fly_at = Some((60.0, 90.0));
                }
                a.settings = v == "private-settings";
            }
            Some(v @ ("about" | "about-new" | "about-private" | "about-downloading" | "about-ready")) => {
                (a.about, a.private) = (true, v == "about-private");
                if v == "about-new" {
                    a.update = update::Check::Newer("2.1.0".into());
                }
                if v == "about-downloading" {
                    update::PERCENT.store(62, std::sync::atomic::Ordering::Relaxed);
                    a.update = update::Check::Downloading("2.1.0".into());
                }
                if v == "about-ready" {
                    a.update = update::Check::Installed("2.1.0".into());
                }
            }
            Some("heart") => {
                // Pointed at and caught mid-beat.
                let _ = draw::render(a, None);
                if let Some(t) = a.hits.iter().find(|t| t.cmd == Cmd::Support) {
                    a.mouse = ((t.r.left + t.r.right) / 2.0, (t.r.top + t.r.bottom) / 2.0);
                }
                let _ = draw::render(a, None);
                a.beat = Some(Instant::now() - Duration::from_millis(170));
            }
            Some(v @ ("welcome" | "welcome-done")) => {
                a.files.clear();
                a.welcome = true;
                a.defaults = defaults::status();
                a.common = welcome::COMMON.map(|e| shell::is_default(e));
                a.previews = defaults::previews_installed();
                if v == "welcome-done" {
                    (a.defaults, a.common, a.previews) = ((a.defaults.1, a.defaults.1), [true; 7], true);
                }
            }
            Some("settings") => a.settings = true,
            Some(v @ ("settings-video" | "settings-subs" | "settings-keys" | "settings-windows")) => {
                (a.settings, a.places) = (true, 3);
                a.tab = match v {
                    "settings-video" => 1,
                    "settings-subs" => 2,
                    "settings-keys" => 3,
                    _ => 4,
                };
                let _ = draw::render(a, None);
            }
            Some("corner") => {
                let mut rc = RECT::default();
                let _ = GetClientRect(a.hwnd, &mut rc);
                (a.lively, a.last_move, a.mouse) = (false, Instant::now(), (rc.right as f32 - 6.0, 6.0));
            }
            Some("subs" | "subs-full") => a.last_move = Instant::now(),
            Some("subs-menu") => (a.fly, a.last_move) = (Some(Fly::Subs), Instant::now()),
            Some("hint") => (a.lively, a.corner_hint, a.last_move) = (false, Some(Instant::now() - Duration::from_secs(1)), Instant::now()),
            Some("fonts") => {
                let _ = a.exec(Cmd::SubSettings);
                let _ = a.exec(Cmd::Pick(picker::FONT));
            }
            Some("tracks") => {
                let _ = a.exec(Cmd::Pick(picker::TRACK));
            }
            Some("tools") => (a.lively, a.last_move, a.mouse) = (false, Instant::now(), (32.0, 30.0)),
            Some("resumed") => (a.resumed, a.last_move) = (Some((754.0, Instant::now())), Instant::now()),
            // A jump just made in a full-screen video.
            Some("jump") => {
                if let Some(id) = a.video.as_ref().map(|v| v.id()) {
                    a.jump = Some((-10, Instant::now(), id));
                }
            }
            _ => {}
        }
        let _ = draw::render(a, Some(out));
    });
}

/// The first launch: the page opens only bare and only once, every way out closes it, and a
/// small window still reaches its button. Nothing that changes Windows is ever clicked.
#[cfg(feature = "testhooks")]
unsafe fn welcome_test(h: HWND, file: PathBuf, report: &Path) -> i32 {
    let _ = SetWindowPos(h, None, -20000, 0, 1200, 800, SWP_NOZORDER | SWP_NOACTIVATE);
    show_unfocused(h);
    let (mut out, mut failed) = (String::new(), 0);
    let mut check = |name: &str, ok: bool| {
        out += &format!("{} {name}\n", if ok { "ok  " } else { "FAIL" });
        failed += i32::from(!ok);
    };
    let render = || {
        with(|a| {
            draw::render(a, None);
        });
    };
    let shown = || with(|a| a.welcome).unwrap_or(true);
    let seen = || defaults::get_u32("Welcomed", 0) == 1;
    let first = || {
        defaults::set_u32("Welcomed", 0);
        with(|a| a.greet(true));
        render();
    };
    let spot = |cmd: Cmd| with(|a| a.hits.iter().rev().find(|t| t.cmd == cmd).map(|t| ((t.r.left + t.r.right) / 2.0, (t.r.top + t.r.bottom) / 2.0))).flatten();
    let at = |x: f32, y: f32| LPARAM((((y as i32) << 16) | (x as i32 & 0xFFFF)) as isize);
    let click = |cmd: Cmd| match spot(cmd) {
        Some((x, y)) => {
            SendMessageW(h, WM_LBUTTONDOWN, WPARAM(0), at(x, y));
            SendMessageW(h, WM_LBUTTONUP, WPARAM(0), at(x, y));
            render();
            true
        }
        None => false,
    };
    let key = |vk: VIRTUAL_KEY| {
        tap(h, vk);
        render();
    };

    defaults::set_u32("Welcomed", 0);
    with(|a| a.greet(false));
    check("a launch with a file shows the file", !shown());
    first();
    check("a bare first launch opens the page", shown());
    for (name, cmd) in [("Set as default", Cmd::SetDefault), ("design", Cmd::Style(3)), ("theme", Cmd::Theme(2)), ("privacy", Cmd::Privacy), ("Start", Cmd::Welcome)] {
        check(&format!("{name} is on the page"), spot(cmd).is_some());
    }
    check("no banner behind it", spot(Cmd::DismissBanner).is_none());
    let style = defaults::get_u32("Style", theme::DEFAULT_STYLE);
    check("a design can be picked", click(Cmd::Style(2)) && defaults::get_u32("Style", 9) == 2 && shown());
    click(Cmd::Style(style));
    SendMessageW(h, WM_RBUTTONUP, WPARAM(0), at(20.0, 200.0));
    check("right click opens no menu", with(|a| a.fly.is_none()).unwrap_or(false));
    check("Start closes it for good", click(Cmd::Welcome) && !shown() && seen());
    with(|a| a.greet(true));
    check("the next launch skips it", !shown());
    first();
    key(VK_RETURN);
    check("Enter closes it", !shown() && seen());
    first();
    key(VK_ESCAPE);
    check("Esc closes it", !shown() && seen());
    first();
    with(|a| a.open(file));
    render();
    check("opening a file closes it", !shown() && seen());
    with(|a| a.files.clear());
    let _ = SetWindowPos(h, None, -20000, 0, 560, 440, SWP_NOZORDER | SWP_NOACTIVATE);
    first();
    check("a small window starts above the button", spot(Cmd::Welcome).is_none());
    for _ in 0..40 {
        SendMessageW(h, WM_MOUSEWHEEL, WPARAM((-120i16 as u16 as usize) << 16), LPARAM(0));
    }
    render();
    check("the wheel scrolls to the button", click(Cmd::Welcome) && !shown());
    let _ = std::fs::write(report, out);
    failed
}

unsafe fn run(args: &[OsString]) -> Result<()> {
    mark("start");
    // Read the requested picture while the window and the GPU device are being made.
    let loader = loader::Loader::new();
    // "Edit with Negah" in Explorer: the file follows the flag.
    let edit = args.first().and_then(|a| a.to_str()) == Some("--edit");
    let asked = if edit { &args[1..] } else { args };
    // The walk test names its file last, and takes the same road as a real launch.
    // "Open with Negah" in Explorer hands the whole selection over. Several files on the
    // command line are one choice too.
    let flag = args.first().and_then(|a| a.to_str()).unwrap_or_default();
    let entry = menu::ENTRIES.iter().find(|e| e.flag == flag);
    let chosen = match entry {
        Some(entry) => menu::playlist(menu::selected(entry)),
        None if !flag.starts_with("--") && args.len() > 1 => menu::playlist(args.iter().map(PathBuf::from)),
        None => Vec::new(),
    };
    if entry.is_some() && chosen.is_empty() {
        return Ok(());
    }
    let first = chosen.first().map(|p| p.clone().into_os_string());
    let named = first.as_ref().or(match args.first().and_then(|a| a.to_str()) {
        Some("--walk") => args.get(4),
        Some(a) if a.starts_with("--") => None,
        _ => asked.first(),
    });
    let mut early = None;
    if let Some(p) = named {
        let p = std::path::absolute(p).unwrap_or_else(|_| PathBuf::from(p));
        if decode::is_video(&p) {
            early = Some((p.clone(), video::early_poster(p)));
        } else if decode::is_supported(&p) {
            loader.want(vec![loader::Want { path: p, full: true, peek: true }]);
        }
    }
    let h = create_window()?;
    mark("window");
    let mut rc = RECT::default();
    let _ = GetClientRect(h, &mut rc);
    let mut app = App::new(h, rc.right.max(1) as u32, rc.bottom.max(1) as u32, loader)?;
    app.early = early;
    // Before the window is first shown, so it is never capturable for a moment.
    if entry.is_some_and(|e| e.private) {
        app.lock_private();
    }
    let dark = BOOL::from(app.theme.dark);
    let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
    mark("device");
    APP.with(|c| *c.borrow_mut() = Some(app));
    let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
    // What an update moved aside last time can go now.
    std::thread::spawn(|| {
        if let Ok(exe) = std::env::current_exe() {
            install::sweep(&exe);
        }
    });

    #[cfg(feature = "testhooks")]
    {
        let arg = |i: usize| args.get(i).and_then(|a| a.to_str());
        if arg(0) == Some("--shot") && args.len() >= 3 {
            // Test hook: --size WxH renders the interface at that window size.
            let size = args.iter().position(|a| a.to_str() == Some("--size")).and_then(|i| arg(i + 1));
            if let Some((Ok(cx), Ok(cy))) = size.and_then(|s| s.split_once('x')).map(|(x, y)| (x.parse::<i32>(), y.parse::<i32>())) {
                let _ = SetWindowPos(h, None, 0, 0, cx, cy, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            let ui = if arg(2) == Some("--ui") { arg(3) } else { None };
            screenshot(h, Path::new(&args[1]), ui, PathBuf::from(&args[args.len() - 1]));
            return Ok(());
        }

        if arg(0) == Some("--sizetest") && args.len() >= 3 {
            finish(size_test(h, Path::new(&args[1]), Path::new(&args[2])));
        }

        if arg(0) == Some("--demo") && args.len() >= 3 {
            finish(demo(h, Path::new(&args[1]), Path::new(&args[2])));
        }

        if arg(0) == Some("--steptest") && args.len() >= 3 {
            finish(step_test(h, PathBuf::from(&args[1]), Path::new(&args[2])));
        }
        if arg(0) == Some("--animtest") && args.len() >= 3 {
            finish(anim_test(h, Path::new(&args[1]), PathBuf::from(&args[2])));
        }

        if arg(0) == Some("--abouttest") && args.len() >= 3 {
            finish(about_test(h, PathBuf::from(&args[1]), Path::new(&args[2])));
        }
        if arg(0) == Some("--layouttest") && args.len() >= 3 {
            finish(layout_test(h, Path::new(&args[1]), Path::new(&args[2])));
        }
        if arg(0) == Some("--welcometest") && args.len() >= 3 {
            finish(welcome_test(h, PathBuf::from(&args[1]), Path::new(&args[2])));
        }
        // Installs a signed release archive into the folder this test build runs from.
        if arg(0) == Some("--installtest") && args.len() >= 4 {
            finish(install_test(Path::new(&args[1]), arg(2).unwrap_or_default(), Path::new(&args[3])));
        }
        // The whole road against the published release, as if this were an older version.
        if arg(0) == Some("--livetest") && args.len() >= 4 {
            finish(live_test(h, arg(1).unwrap_or_default(), Path::new(&args[2]), PathBuf::from(&args[3])));
        }
        if arg(0) == Some("--updatetest") && args.len() >= 3 {
            let found = update::check_at(arg(1).unwrap_or_default(), "0.0.0");
            let _ = std::fs::write(&args[2], format!("{found:?}\n"));
            finish(i32::from(!matches!(found, update::Check::Newer(_))));
        }

        if arg(0) == Some("--featuretest") && args.len() >= 3 {
            finish(feature_test(h, Path::new(&args[1]), Path::new(&args[2])));
        }

        if arg(0) == Some("--playtest") && args.len() >= 3 {
            finish(playtest(h, Path::new(&args[1]), Path::new(&args[2])));
        }

        if arg(0) == Some("--videotest") && args.len() >= 3 {
            finish(videotest(h, Path::new(&args[1]), Path::new(&args[2])));
        }

        if arg(0) == Some("--walk") && args.len() >= 5 {
            let number = |i| arg(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            walk(h, Path::new(&args[1]), number(2) as usize, number(3), PathBuf::from(&args[4]));
            return Ok(());
        }

        if arg(0) == Some("--zoomtest") && args.len() >= 3 {
            zoom_test(h, Path::new(&args[1]), PathBuf::from(&args[2]));
            return Ok(());
        }
    }

    DragAcceptFiles(h, true);
    SetTimer(h, TIMER_UI, 400, None);
    if !chosen.is_empty() {
        with(|a| a.open_list(chosen));
    } else if let Some(p) = asked.first() {
        with(|a| {
            a.open(PathBuf::from(p));
            a.edit_next = edit;
        });
    }
    with(|a| a.greet(asked.is_empty()));
    // If the picture is already read, the first frame has it: no "Loading" flash.
    let maximized = defaults::get_u32("Maximized", 0) != 0;
    with(|a| {
        a.loaded();
        if !maximized {
            draw::render(a, None);
        }
    });
    let _ = ShowWindow(h, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOW });
    // Explorer's right-click entry allows this process to come to the front. Windows can
    // still say no; a window the person just asked for then at least goes on top.
    if entry.is_some() && (!SetForegroundWindow(h).as_bool() || GetForegroundWindow() != h) {
        for level in [HWND_TOPMOST, HWND_NOTOPMOST] {
            let _ = SetWindowPos(h, level, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    with(|a| a.check_defaults());

    mark("shown");
    // The right-click entries are there from the first start, unless switched off.
    #[cfg(not(feature = "testhooks"))]
    std::thread::spawn(|| defaults::keep_entries());

    let mut msg = MSG::default();
    loop {
        match with(|a| a.video.as_ref().map(|v| v.playing())).flatten() {
            // No video: sleep until Windows has something for us.
            None => {
                if GetMessageW(&mut msg, None, 0, 0).0 <= 0 {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // Video: draw each new frame; Present waits for the display.
            Some(playing) => {
                if !pump(&mut msg) {
                    break;
                }
                if with(|a| a.video.as_mut().is_some_and(|v| v.tick())).unwrap_or(false) {
                    redraw(h);
                    let _ = UpdateWindow(h);
                } else {
                    MsgWaitForMultipleObjects(None, false, if playing { 4 } else { 60 }, QS_ALLINPUT);
                }
            }
        }
    }
    Ok(())
}

/// Ends a test run the way the program ends: GPU and media objects are released first,
/// or the graphics driver can spin for ever while the process goes down.
#[cfg(feature = "testhooks")]
fn finish(code: i32) -> ! {
    drop(APP.with(|c| c.borrow_mut().take()));
    std::process::exit(code)
}

#[cfg(feature = "testhooks")]
fn install_test(zip: &Path, version: &str, report: &Path) -> i32 {
    let exe = std::env::current_exe().unwrap_or_default();
    let (Ok(data), Ok(signature)) = (std::fs::read(zip), std::fs::read(format!("{}.sig", zip.display()))) else { return 2 };
    let mut bad = data.clone();
    bad[data.len() / 2] ^= 1;
    let tampered = install::apply(&bad, &signature, version, &exe);
    let other = install::apply(&data, &signature, "999.0.0", &exe);
    let done = install::apply(&data, &signature, version, &exe);
    let same = std::env::current_exe().is_ok_and(|e| e == exe);
    let _ = std::fs::write(report, format!("tampered: {tampered:?}\nother version: {other:?}\ninstalled: {done:?}\nsame path: {same}\n"));
    i32::from(!(tampered.is_err() && other.is_err() && done.is_ok() && same))
}

#[cfg(feature = "testhooks")]
unsafe fn live_test(h: HWND, from: &str, report: &Path, file: PathBuf) -> i32 {
    with(|a| a.open(file));
    let found = update::check_at(update::LATEST, from);
    let mut out = format!("check: {found:?}\n");
    with(|a| a.update = found);
    run_cmd(h, Cmd::InstallUpdate);
    let (mut msg, start) = (MSG::default(), Instant::now());
    let state = || with(|a| a.update.clone()).unwrap_or(update::Check::Idle);
    while matches!(state(), update::Check::Downloading(_)) && start.elapsed() < Duration::from_secs(120) {
        pump(&mut msg);
        std::thread::sleep(Duration::from_millis(10));
    }
    let end = state();
    out += &format!("after: {end:?}\n");
    let _ = std::fs::write(report, out);
    // Starts the installed program with the same picture and closes this window.
    if matches!(end, update::Check::Installed(_)) {
        run_cmd(h, Cmd::Restart);
    }
    i32::from(!matches!(end, update::Check::Installed(_)))
}

/// Plays an animation in the real window for four seconds and reports the frames that
/// reached the screen.
#[cfg(feature = "testhooks")]
unsafe fn anim_test(h: HWND, report: &Path, file: PathBuf) -> i32 {
    with(|a| a.open(file));
    let mut msg = MSG::default();
    let (mut seen, mut shown, mut first, start) = (0, 0u32, None, Instant::now());
    while pump(&mut msg) && start.elapsed() < Duration::from_secs(4) {
        let now = with(|a| a.image().map(|i| std::sync::Arc::as_ptr(&i) as usize)).flatten().unwrap_or(0);
        if now != seen {
            (seen, shown) = (now, shown + 1);
            first.get_or_insert(Instant::now());
            with(|a| draw::render(a, None));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let _ = h;
    let seconds = first.map_or(0.0, |f: Instant| f.elapsed().as_secs_f64());
    let rate = if seconds > 0.0 { (shown.saturating_sub(1)) as f64 / seconds } else { 0.0 };
    let _ = std::fs::write(report, format!("shown={shown} seconds={seconds:.2} fps={rate:.1}\n"));
    i32::from(shown < 2)
}

/// Pumps messages until `done`, for at most `ms`. Returns how long it took.
#[cfg(feature = "testhooks")]
unsafe fn spin(msg: &mut MSG, ms: u64, mut done: impl FnMut() -> bool) -> Option<u128> {
    let start = Instant::now();
    loop {
        pump(msg);
        if done() {
            return Some(start.elapsed().as_millis());
        }
        if start.elapsed() >= Duration::from_millis(ms) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Drives an animation the way the buttons and keys do. A frame visited again must be the
/// very same picture.
#[cfg(feature = "testhooks")]
unsafe fn step_test(h: HWND, file: PathBuf, report: &Path) -> i32 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let _ = SetWindowPos(h, None, -20000, 0, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    show_unfocused(h);
    let state = || with(|a| a.motion().map(|p| (p.index(), p.len(), p.playing()))).flatten().unwrap_or((usize::MAX, 0, false));
    let picture = || {
        with(|a| {
            a.image().map(|i| {
                let mut s = DefaultHasher::new();
                i.frames[0].px.hash(&mut s);
                s.finish()
            })
        })
        .flatten()
        .unwrap_or(0)
    };
    let press = |vk: VIRTUAL_KEY| {
        tap(h, vk);
    };
    let seek = |along: f32| {
        with(|a| {
            if let Some(p) = a.motion_mut() {
                p.seek(along)
            }
        });
    };
    let (mut out, mut failed, mut msg) = (String::new(), 0, MSG::default());
    let mut check = |name: &str, ok: bool, detail: String| {
        out += &format!("{} {name}: {detail}\n", if ok { "ok  " } else { "FAIL" });
        failed += i32::from(!ok);
    };

    with(|a| a.open(file.clone()));
    let up = spin(&mut msg, 10_000, || state().1 > 1);
    check("controls appear", up.is_some(), format!("after {up:?} ms, video taken over={}", with(|a| a.reel()).unwrap_or(false)));
    if up.is_some() {
        let mut seen = std::collections::HashSet::new();
        spin(&mut msg, 900, || {
            seen.insert(state().0);
            false
        });
        check("plays", seen.len() >= 2 && state().2, format!("{} different frames in 0.9 s", seen.len()));

        run_cmd(h, Cmd::PlayPause);
        spin(&mut msg, 300, || false);
        let at = state().0;
        spin(&mut msg, 500, || false);
        check("pause holds", state().0 == at && !state().2, format!("frame {at} -> {}, playing={}", state().0, state().2));

        seek(0.0);
        spin(&mut msg, 8000, || state().0 == 0);
        let n = state().1;
        let steps = (n - 1).min(40);
        let mut marks = vec![picture()];
        for k in 1..=steps {
            run_cmd(h, Cmd::FrameFwd);
            if spin(&mut msg, 5000, || state().0 == k).is_none() {
                break;
            }
            marks.push(picture());
        }
        check("steps forward one by one", marks.len() == steps + 1, format!("{} of {steps}, {n} frames", marks.len() - 1));

        let (mut same, mut slowest) = (0, 0);
        for k in (0..marks.len() - 1).rev() {
            run_cmd(h, Cmd::FrameBack);
            if let Some(ms) = spin(&mut msg, 5000, || state().0 == k) {
                slowest = slowest.max(ms);
                same += usize::from(picture() == marks[k]);
            }
        }
        check("steps back to the very same pictures", same == steps, format!("{same} of {steps}, slowest {slowest} ms"));

        run_cmd(h, Cmd::FrameBack);
        let ms = spin(&mut msg, 20_000, || state().0 == n - 1);
        check("goes round backwards", ms.is_some(), format!("frame {} after {ms:?} ms", state().0));
        run_cmd(h, Cmd::FrameFwd);
        let ms = spin(&mut msg, 20_000, || state().0 == 0);
        check("goes round forwards", ms.is_some() && picture() == marks[0], format!("frame {}", state().0));

        for _ in 0..7 {
            run_cmd(h, Cmd::FrameFwd);
        }
        spin(&mut msg, 3000, || state().0 == 7 % n);
        spin(&mut msg, 200, || false);
        check("seven quick presses land seven on", state().0 == 7 % n, format!("frame {}", state().0));

        seek(0.5);
        let want = ((n - 1) as f32 * 0.5).round() as usize;
        let ms = spin(&mut msg, 20_000, || state().0 == want);
        check("the bar goes to its frame", ms.is_some() && !state().2, format!("frame {} wanted {want}", state().0));

        press(VK_RIGHT);
        let right = spin(&mut msg, 5000, || state().0 == (want + 1) % n).is_some();
        press(VK_LEFT);
        let left = spin(&mut msg, 5000, || state().0 == want).is_some();
        check("arrows walk frames while paused", right && left && with(|a| a.path() == Some(&file)) == Some(true), format!("right={right} left={left}"));

        press(VK_SPACE);
        seen.clear();
        spin(&mut msg, 900, || {
            seen.insert(state().0);
            false
        });
        check("space resumes", state().2 && seen.len() >= 2, format!("{} different frames", seen.len()));

        press(VK_SPACE);
        spin(&mut msg, 300, || false);
        let (ok, detail) = quick_clicks(h);
        check("two quick clicks are two clicks", ok, detail);
        spin(&mut msg, 300, || false);
        let shot = report.with_extension("png");
        with(|a| draw::render(a, Some(&shot)));
    }
    let _ = std::fs::write(report, out);
    failed
}

/// Controls of the frame just drawn that are cut off, lie on one another or appear twice.
#[cfg(feature = "testhooks")]
fn layout_faults(a: &app::App, w: f32, h: f32, modal: bool) -> Vec<String> {
    let c = a.canvas;
    let meets = |x: &gfx::Rect, y: &gfx::Rect| x.left.max(y.left) + 1.0 < x.right.min(y.right) && x.top.max(y.top) + 1.0 < x.bottom.min(y.bottom);
    let whole = |r: &gfx::Rect, of: &gfx::Rect| r.left <= of.left + 1.0 && r.top <= of.top + 1.0 && r.right >= of.right - 1.0 && r.bottom >= of.bottom - 1.0;
    // A dialog's controls are those drawn after the veil it lays over the window.
    let first = if modal { a.hits.iter().rposition(|t| t.r.left <= 1.0 && t.r.right >= w - 1.0 && t.r.bottom >= h - 1.0 && t.r.bottom - t.r.top > h * 0.7).map_or(0, |i| i + 1) } else { 0 };
    let mut list: Vec<(gfx::Rect, Option<Cmd>, &str)> = a.hits[first..]
        .iter()
        .filter(|t| t.cmd != Cmd::Block && !matches!(t.cmd, Cmd::Item(_)) && !(t.cmd == Cmd::PlayPause && whole(&t.r, &c)))
        .map(|t| (t.r, Some(t.cmd), t.tip))
        .collect();
    if !modal {
        for (r, name) in [(a.seek_bar, "seek bar"), (a.volume_bar, "volume bar"), (a.zoom_bar, "zoom bar")] {
            if r.right > r.left {
                list.push((r, None, name));
            }
        }
    }
    let mut faults = Vec::new();
    for (i, (r, cmd, name)) in list.iter().enumerate() {
        if r.left < -0.5 || r.top < -0.5 || r.right > w + 0.5 || r.bottom > h + 0.5 {
            faults.push(format!("'{name}' is cut off"));
        }
        for (s, other, second) in &list[i + 1..] {
            if meets(r, s) {
                faults.push(format!("'{name}' overlaps '{second}'"));
            }
            // Previous and next are also the side arrows, on purpose.
            if !modal && cmd.is_some() && cmd == other && !matches!(cmd, Some(Cmd::Prev | Cmd::Next)) && *second != "Close" {
                faults.push(format!("'{name}' is offered twice ('{second}')"));
            }
        }
    }
    faults
}

/// Subtitles found beside a video, the place it is left at, and the corner that closes.
/// `dir` holds clip.mp4 (90 s) with clip.fa.srt and clip.en.srt, and other.jpg.
#[cfg(feature = "testhooks")]
unsafe fn feature_test(h: HWND, dir: &Path, report: &Path) -> i32 {
    let own = resume::snapshot();
    let settings = [("SubOn", 1), ("Width", 0), ("Height", 0), ("Maximized", 0)].map(|(n, d)| (n, defaults::get_u32(n, d)));
    let _ = SetWindowPos(h, None, -20000, 0, 1280, 720, SWP_NOZORDER | SWP_NOACTIVATE);
    show_unfocused(h);
    let (mut msg, mut out, mut failed) = (MSG::default(), String::new(), 0);
    macro_rules! expect {
        ($name:expr, $ok:expr, $($seen:tt)*) => {{
            let ok = $ok;
            failed += i32::from(!ok);
            out += &format!("{} {}: {}\n", if ok { "ok  " } else { "FAIL" }, $name, format!($($seen)*));
        }};
    }
    macro_rules! open {
        ($p:expr) => {{
            with(|a| {
                (a.files, a.index, a.muted) = (vec![$p.clone()], 0, true);
                a.show();
            });
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(10) && with(|a| !a.clip || a.video.as_ref().is_some_and(|v| v.started())) != Some(true) {
                watch(h, &mut msg, 20);
            }
            watch(h, &mut msg, 1200);
        }};
    }
    macro_rules! seek {
        ($t:expr) => {{
            with(|a| {
                if let Some(v) = &mut a.video {
                    v.seek($t);
                }
            });
            watch(h, &mut msg, 900);
        }};
    }
    let at = || with(|a| a.video.as_ref().map(|v| v.position())).flatten().unwrap_or(-1.0);
    let noted = || with(|a| a.resumed.map(|r| r.0)).flatten();
    // A real press and release on the control, found where it was drawn.
    let click = |cmd: Cmd| {
        let spot = with(|a| {
            a.last_move = Instant::now();
            draw::render(a, None);
            a.hits.iter().rev().find(|t| t.cmd == cmd).map(|t| ((t.r.left + t.r.right) / 2.0, (t.r.top + t.r.bottom) / 2.0))
        })
        .flatten();
        let Some((x, y)) = spot else { return false };
        let p = LPARAM((((y as i32) << 16) | (x as i32 & 0xFFFF)) as isize);
        SendMessageW(h, WM_LBUTTONDOWN, WPARAM(0), p);
        SendMessageW(h, WM_LBUTTONUP, WPARAM(0), p);
        true
    };
    let press_key = |vk: VIRTUAL_KEY| {
        tap(h, vk);
    };

    resume::restore((1, None));
    let (clip, other) = (dir.join("clip.mp4"), dir.join("other.jpg"));
    with(|a| (a.private, a.style.on) = (false, true));

    open!(other);
    with(|a| {
        a.full = true;
        let _ = draw::render(a, None);
    });
    let there = with(|a| a.hits.iter().any(|t| t.cmd == Cmd::Vanish));
    with(|a| {
        a.full = false;
        let _ = draw::render(a, None);
    });
    let windowed = with(|a| a.hits.iter().any(|t| t.cmd == Cmd::Vanish));
    expect!("a picture has the corner in full screen only", there == Some(true) && windowed == Some(false), "{there:?} {windowed:?}");

    open!(clip);
    let subs = with(|a| (a.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>(), a.track)).unwrap_or_default();
    expect!("subtitles beside the video are found, Persian first", subs.0 == ["clip.fa.srt", "clip.en.srt"] && subs.1 == Some(0), "{subs:?}");
    press_key(VK_C);
    let off = with(|a| a.track).flatten();
    press_key(VK_C);
    let on = with(|a| a.track).flatten();
    expect!("C turns them off and on", off.is_none() && on == Some(0), "{off:?} {on:?}");
    press_key(VK_OEM_6);
    let delay = with(|a| a.delay).unwrap_or(-9.0);
    expect!("] delays them", (delay - 0.1).abs() < 1e-9, "{delay}");

    seek!(40.0);
    open!(other);
    expect!("leaving in the middle is remembered", resume::count() == 1, "{} kept", resume::count());
    open!(clip);
    let (now, note) = (at(), noted());
    expect!("it goes on from there", (35.0..44.0).contains(&now) && note.is_some(), "at {now:.1}, note {note:?}");
    let pressed = click(Cmd::StartOver);
    watch(h, &mut msg, 900);
    expect!("Start over goes to the beginning", pressed && at() < 4.0, "pressed {pressed}, at {:.1}", at());

    seek!(40.0);
    open!(other);
    with(|a| a.private = true);
    open!(clip);
    let (now, note) = (at(), noted());
    seek!(70.0);
    open!(other);
    with(|a| a.private = false);
    open!(clip);
    let later = at();
    expect!("Maximum privacy neither reads nor writes", now < 5.0 && note.is_none() && (35.0..44.0).contains(&later), "private {now:.1}, after {later:.1}");

    with(|a| (a.settings, a.tab) = (true, 1));
    let pressed = click(Cmd::ResumeSet(false));
    with(|a| a.settings = false);
    seek!(40.0);
    open!(other);
    expect!("turning it off erases and keeps nothing", pressed && resume::count() == 0, "pressed {pressed}, {} kept", resume::count());

    resume::set_enabled(true);
    open!(clip);
    seek!(86.0);
    open!(other);
    expect!("a finished video is not kept", resume::count() == 0, "{} kept", resume::count());

    open!(clip);
    watch(h, &mut msg, 600);
    let drawn = |at: (f32, f32)| {
        with(|a| {
            (a.full, a.lively, a.mouse, a.last_move) = (true, false, at, Instant::now());
            let _ = draw::render(a, None);
            [Cmd::Settings, Cmd::SubSettings, Cmd::Open, Cmd::Fill, Cmd::Tuck].into_iter().filter(|c| a.hits.iter().any(|t| t.cmd == *c)).count()
        })
        .unwrap_or(99)
    };
    let (out_there, away) = (drawn((4.0, 4.0)), drawn((300.0, 300.0)));
    expect!("the tools come out at the top left corner only", out_there == 5 && away == 0, "{out_there} then {away}");
    let covers = with(|a| {
        let _ = a.exec(Cmd::Fill);
        let _ = draw::render(a, None);
        let (c, r) = (a.canvas, a.image_rect);
        r.left <= c.left + 1.0 && r.top <= c.top + 1.0 && r.right >= c.right - 1.0 && r.bottom >= c.bottom - 1.0
    });
    let back = with(|a| {
        let _ = a.exec(Cmd::Fill);
        let _ = draw::render(a, None);
        a.zoom
    })
    .flatten();
    expect!("Fill leaves no black, and a second press goes back", covers == Some(true) && back.is_none(), "{covers:?} {back:?}");
    let listed = with(|a| {
        let _ = a.exec(Cmd::SubTrack(1));
        (a.listed_tracks(), a.usual_track(), a.track)
    });
    expect!("the usual subtitle stays first after another is chosen", listed == Some((vec![0, 1], Some(0), Some(1))), "{listed:?}");
    let reset = with(|a| {
        let kept = a.style.clone();
        a.style.set(captions::SIZE, 3);
        a.style.set_font("Arial", "");
        let _ = a.exec(Cmd::SubReset);
        let got = (a.style.size, a.style.font.clone());
        // The person's own look is put back.
        for (field, value) in [(captions::SIZE, kept.size), (captions::COLOUR, kept.colour), (captions::BACK, kept.back), (captions::BOLD, u32::from(kept.bold)), (captions::PLACE, kept.place), (captions::CODE, kept.code), (captions::OWN, u32::from(kept.own))] {
            a.style.set(field, value as u8);
        }
        a.style.set_font(&kept.font, &kept.file);
        got
    });
    expect!("Reset brings the default look back", reset == Some((1, captions::DEFAULT_FONT.to_owned())), "{reset:?}");

    open!(clip);
    with(|a| {
        (a.full, a.lively, a.mouse) = (true, true, (100.0, 300.0));
        let _ = draw::render(a, None);
    });
    let hidden = with(|a| a.corner.shown).unwrap_or(1.0);
    for _ in 0..30 {
        with(|a| {
            let mut rc = RECT::default();
            let _ = GetClientRect(a.hwnd, &mut rc);
            (a.mouse, a.last_move) = ((rc.right as f32 - 2.0, 1.0), Instant::now());
            let _ = draw::render(a, None);
        });
        std::thread::sleep(Duration::from_millis(10));
    }
    let shown = with(|a| a.corner.shown).unwrap_or(0.0);
    expect!("the corner is unseen until pointed at", hidden == 0.0 && shown == 1.0, "{hidden} then {shown}");
    let mut rc = RECT::default();
    let _ = GetClientRect(h, &mut rc);
    let corner = LPARAM(((1_i32 << 16) | ((rc.right - 2) & 0xFFFF)) as isize);
    let start = Instant::now();
    SendMessageW(h, WM_LBUTTONDOWN, WPARAM(0), corner);
    let took = start.elapsed();
    let gone = !IsWindow(h).as_bool() || !IsWindowVisible(h).as_bool();
    expect!("one press in the corner closes it", gone && took < Duration::from_millis(1500), "gone {gone}, {} ms", took.as_millis());

    resume::restore(own);
    for (name, value) in settings {
        if value != 0 || name == "Maximized" || name == "SubOn" {
            defaults::set_u32(name, value);
        }
    }
    let _ = std::fs::write(report, out);
    failed
}

/// Every file in `dir` at the usual display scales and window sizes, with the info panel, the
/// banner, full screen and each dialog.
#[cfg(feature = "testhooks")]
unsafe fn layout_test(h: HWND, dir: &Path, report: &Path) -> i32 {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect()).unwrap_or_default();
    files.sort();
    show_unfocused(h);
    let (mut msg, mut views, mut found) = (MSG::default(), 0, std::collections::BTreeMap::<String, String>::new());
    for (i, p) in files.iter().enumerate() {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        with(|a| {
            (a.files, a.index) = (files.clone(), i);
            a.show();
        });
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(1800) {
            pump(&mut msg);
            with(|a| {
                if let Some(v) = &mut a.video {
                    v.tick();
                }
            });
            std::thread::sleep(Duration::from_millis(5));
        }
        for k in [1.0_f32, 1.25, 1.5, 2.0] {
            std::env::set_var("NEGAH_SCALE", k.to_string());
            for (lw, lh) in [(520, 380), (660, 480), (760, 600), (900, 700), (1280, 720), (1536, 864)] {
                let _ = SetWindowPos(h, None, -20000, 0, (lw as f32 * k) as i32, (lh as f32 * k) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
                for (info, full, banner, dialog) in [(false, false, false, 0), (true, false, false, 0), (false, false, true, 0), (false, true, false, 0), (false, false, false, 1), (false, false, false, 2), (false, false, false, 3), (false, false, false, 4), (false, false, false, 5), (false, false, false, 6), (false, false, false, 7), (false, true, false, 7), (false, false, false, 8), (false, false, false, 9), (false, true, false, 8), (false, true, false, 9), (false, true, false, 1), (false, true, false, 5), (false, true, false, 6), (false, true, false, 10), (false, false, false, 11), (false, true, false, 11)] {
                    let faults = with(|a| {
                        (a.info, a.full, a.banner, a.film) = (info, full, banner, true);
                        (a.settings, a.about, a.welcome) = (dialog == 1 || (4..=6).contains(&dialog) || dialog == 11, dialog == 2, dialog == 3);
                        a.tab = match dialog { 4..=6 => dialog - 3, 11 => 4, _ => 0 };
                        a.fly = (dialog == 7).then_some(Fly::Subs);
                        // The two long lists, and the word about the hidden corner.
                        a.pick = match dialog { 8 => picker::FONT, 9 => picker::TRACK, _ => 0 };
                        if dialog == 8 && a.families.is_empty() {
                            a.families = a.gfx.families();
                        }
                        a.corner_hint = full.then(|| Instant::now() - Duration::from_secs(1));
                        a.resumed = a.clip.then(|| (754.0, Instant::now()));
                        // Pointed at, so that whatever appears on hover is checked too.
                        for _ in 0..2 {
                            a.last_move = Instant::now();
                            draw::render(a, None);
                            a.mouse = (a.canvas.left + 2.0, (a.canvas.top + a.canvas.bottom) / 2.0);
                            // The tools of the top left corner, out at once.
                            if dialog == 10 {
                                (a.mouse, a.lively) = ((4.0, 4.0), false);
                            }
                        }
                        let mut rc = RECT::default();
                        let _ = GetClientRect(a.hwnd, &mut rc);
                        let faults = layout_faults(a, rc.right as f32, rc.bottom as f32, dialog > 0 && dialog != 10);
                        a.mouse = (-1.0, -1.0);
                        faults
                    })
                    .unwrap_or_default();
                    views += 1;
                    for f in faults {
                        // One line for each fault of a file, with the first view that shows it.
                        found.entry(format!("{name} full={full} dialog={dialog}: {f}")).or_insert(format!("[{lw}x{lh} x{k} info={info} banner={banner}]"));
                    }
                }
            }
        }
    }
    std::env::remove_var("NEGAH_SCALE");
    let mut out = format!("{} files, {views} views, {} faults\n", files.len(), found.len());
    for (fault, view) in found.iter().take(60) {
        out += &format!("FAIL {fault} {view}\n");
    }
    let _ = std::fs::write(report, out);
    i32::from(!found.is_empty() || files.is_empty())
}

/// Decodes every picture in a folder and writes a report. Exit code 0 means all passed.
#[cfg(feature = "testhooks")]
unsafe fn selftest(dir: &Path, report: &Path) -> i32 {
    let Ok(wic) = decode::wic_factory() else { return 2 };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| decode::is_supported(p) && !decode::is_video(p)).collect())
        .unwrap_or_default();
    files.sort();
    let (mut out, mut failed) = (String::new(), 0);
    for p in &files {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        let t = Instant::now();
        if decode::peek(&wic, p).is_some() {
            out += &format!("PEEK {name}  {} ms\n", t.elapsed().as_millis());
        }
        let t = Instant::now();
        match decode::decode(&wic, p) {
            Ok(i) => out += &format!("OK   {name}  {}x{}  frames={}  {} ms\n", i.w, i.h, i.frames.len(), t.elapsed().as_millis()),
            Err(e) => {
                failed += 1;
                out += &format!("FAIL {name}  {e}\n");
            }
        }
    }
    let _ = std::fs::write(report, out);
    i32::from(failed > 0 || files.is_empty())
}

/// The heart and the About card, used the way a person uses them. The browser is stubbed
/// out, so nothing opens.
#[cfg(feature = "testhooks")]
unsafe fn about_test(h: HWND, file: PathBuf, report: &Path) -> i32 {
    use app::Link;
    std::env::set_var("NEGAH_NO_BROWSER", "1");
    let _ = SetWindowPos(h, None, -20000, 0, 1000, 700, SWP_NOZORDER | SWP_NOACTIVATE);
    show_unfocused(h);
    with(|a| a.open(file));
    let (mut msg, mut out, mut failed) = (MSG::default(), String::new(), 0);
    let mut check = |name: &str, ok: bool, detail: String| {
        out += &format!("{} {name}: {detail}\n", if ok { "ok  " } else { "FAIL" });
        failed += i32::from(!ok);
    };
    let render = || {
        with(|a| {
            draw::render(a, None);
        });
    };
    // The centre of the last control drawn that runs `cmd`.
    let spot = |cmd: Cmd| with(|a| a.hits.iter().rev().find(|t| t.cmd == cmd).map(|t| ((t.r.left + t.r.right) / 2.0, (t.r.top + t.r.bottom) / 2.0))).flatten();
    let at = |x: f32, y: f32| LPARAM((((y as i32) << 16) | (x as i32 & 0xFFFF)) as isize);
    let click_at = |x: f32, y: f32| {
        SendMessageW(h, WM_LBUTTONDOWN, WPARAM(0), at(x, y));
        SendMessageW(h, WM_LBUTTONUP, WPARAM(0), at(x, y));
        render();
    };
    let click = |cmd: Cmd| match spot(cmd) {
        Some((x, y)) => {
            click_at(x, y);
            true
        }
        None => false,
    };
    let key = |vk: VIRTUAL_KEY| {
        tap(h, vk);
        render();
    };
    let opened = || shell::OPENED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let beating = || with(|a| a.beat.is_some()).unwrap_or(false);
    let about = || with(|a| a.about).unwrap_or(false);
    let found = || with(|a| a.update.clone()).unwrap_or(update::Check::Idle);

    spin(&mut msg, 5000, || with(|a| a.image().is_some()).unwrap_or(false));
    render();
    let (lively, k) = with(|a| (a.lively, draw::scale_factor(a))).unwrap_or((false, 1.0));
    let Some((hx, hy)) = spot(Cmd::Support) else {
        check("heart in the title bar", false, "missing".into());
        let _ = std::fs::write(report, &out);
        return 1;
    };
    check("heart in the title bar", true, format!("at {hx:.0},{hy:.0}, scale {k}"));
    let mut p = POINT { x: hx as i32, y: hy as i32 };
    let _ = ClientToScreen(h, &mut p);
    let code = SendMessageW(h, WM_NCHITTEST, WPARAM(0), at(p.x as f32, p.y as f32)).0;
    check("heart is a button, not a drag area", code == HTCLIENT as isize, format!("hit test {code}"));
    check("welcome beat", beating() == lively, format!("beating={} animations={lively}", beating()));
    spin(&mut msg, 3000, || {
        render();
        with(|a| a.born.elapsed() > Duration::from_millis(1600)).unwrap_or(false)
    });
    render();
    check("rests after the welcome beat", !beating(), String::new());

    SendMessageW(h, WM_MOUSEMOVE, WPARAM(0), at(hx, hy));
    render();
    check("beats when pointed at", beating() == lively, String::new());
    SendMessageW(h, MOUSE_LEAVE, WPARAM(0), LPARAM(0));
    render();
    check("stops when the pointer leaves", !beating(), String::new());

    click(Cmd::Support);
    spin(&mut msg, 3000, || !opened().is_empty());
    check("heart opens the support page", opened() == [update::SUPPORT], format!("{:?}", opened()));

    click(Cmd::Menu(Fly::More));
    let order = with(|a| {
        let top = |c| a.hits.iter().rev().find(|t| t.cmd == c).map(|t| t.r.top);
        (top(Cmd::Settings), top(Cmd::Support), top(Cmd::About))
    });
    let under = matches!(order, Some((Some(s), Some(d), Some(b))) if s < d && d < b);
    check("Support and About sit under Settings", under, format!("{order:?}"));
    click(Cmd::About);
    check("About opens from the menu", about() && with(|a| a.fly.is_none()) == Some(true), String::new());
    check("the card's heart beats", beating() == lively, String::new());

    for (cmd, address) in [
        (Cmd::Link(Link::Source), update::SOURCE),
        (Cmd::Link(Link::Releases), update::RELEASES),
        (Cmd::Link(Link::Issues), update::ISSUES),
        (Cmd::Link(Link::Website), update::WEBSITE),
        (Cmd::Support, update::SUPPORT),
    ] {
        let had = opened().len();
        let there = click(cmd);
        spin(&mut msg, 3000, || opened().len() > had);
        let got = opened().get(had).cloned().unwrap_or_default();
        check("link", there && got == address, format!("{address} -> {got}"));
    }

    check("nothing is checked until asked", found() == update::Check::Idle, format!("{:?}", found()));
    click(Cmd::CheckUpdate);
    check("checking after the click", found() == update::Check::Busy, format!("{:?}", found()));
    let took = spin(&mut msg, 30000, || {
        render();
        found() != update::Check::Busy
    });
    check("the check answers", took.is_some(), format!("{:?} after {took:?} ms", found()));

    key(VK_ESCAPE);
    check("Esc closes About, not the window", !about() && IsWindow(h).as_bool(), String::new());
    key(VK_F1);
    check("F1 opens About", about(), String::new());
    click(Cmd::About);
    check("the close button closes", !about(), String::new());
    key(VK_F1);
    click_at(8.0, draw::TITLE_H * k + 8.0);
    check("a click beside the card closes", !about(), String::new());

    with(|a| a.private = true);
    key(VK_F1);
    check("no update button under Maximum privacy", about() && spot(Cmd::CheckUpdate).is_none(), String::new());
    let was = found();
    with(|a| {
        let _ = a.exec(Cmd::CheckUpdate);
    });
    let said = with(|a| a.toast.as_ref().map(|t| t.0.clone())).flatten().unwrap_or_default();
    check("and the command is refused", found() == was && said.starts_with("Off while"), said);
    key(VK_ESCAPE);
    with(|a| a.private = false);

    // The smallest window the program allows.
    let _ = SetWindowPos(h, None, -20000, 0, (520.0 * k) as i32, (380.0 * k) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
    render();
    let crowded = with(|a| {
        let r = a.hits.iter().find(|t| t.cmd == Cmd::Support)?.r;
        let bar = draw::TITLE_H * draw::scale_factor(a);
        Some(a.hits.iter().filter(|t| t.cmd != Cmd::Support && t.r.top < bar && t.r.right > r.left && t.r.left < r.right).count())
    })
    .flatten();
    check("the heart has its own room in a small window", crowded == Some(0), format!("overlaps {crowded:?}"));
    key(VK_F1);
    let mut rc = RECT::default();
    let _ = GetClientRect(h, &mut rc);
    let close = spot(Cmd::About);
    check("About fits a small window", close.is_some_and(|(x, y)| x < rc.right as f32 && y < rc.bottom as f32), format!("{close:?} in {}x{}", rc.right, rc.bottom));
    SendMessageW(h, WM_MOUSEWHEEL, WPARAM(((-2400i16) as u16 as usize) << 16), LPARAM(0));
    render();
    check("and scrolls to the end", spot(Cmd::Link(Link::Website)).is_some(), String::new());
    key(VK_ESCAPE);
    spin(&mut msg, 300, || {
        render();
        false
    });
    check("nothing is left animating", !beating(), String::new());

    let _ = std::fs::write(report, &out);
    i32::from(failed > 0)
}

/// Runs the message loop and the player for a while; returns how many new pictures came.
#[cfg(feature = "testhooks")]
unsafe fn watch(h: HWND, msg: &mut MSG, ms: u64) -> u32 {
    let (start, mut frames) = (Instant::now(), 0);
    while start.elapsed() < Duration::from_millis(ms) {
        pump(msg);
        if with(|a| a.video.as_mut().is_some_and(|v| v.tick())).unwrap_or(false) {
            frames += 1;
            redraw(h);
            let _ = UpdateWindow(h);
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    frames
}

/// Runs the player until `want` new pictures have come; returns how long that took.
#[cfg(feature = "testhooks")]
unsafe fn until(h: HWND, msg: &mut MSG, want: u32) -> u128 {
    let (start, mut came) = (Instant::now(), 0);
    while came < want && start.elapsed() < Duration::from_secs(8) {
        came += watch(h, msg, 20);
    }
    start.elapsed().as_millis()
}

/// Two quick clicks, on the picture and on the play button, are two toggles and nothing
/// else: the window keeps its size.
#[cfg(feature = "testhooks")]
unsafe fn quick_clicks(h: HWND) -> (bool, String) {
    let playing = || with(|a| a.video.as_ref().map(|v| v.playing()).or_else(|| a.motion().map(|p| p.playing()))).flatten().unwrap_or(false);
    let spots = with(|a| {
        a.last_move = Instant::now();
        draw::render(a, None);
        let c = a.canvas;
        let mut spots = vec![((c.left + c.right) / 2.0, c.top + (c.bottom - c.top) / 4.0)];
        if let Some(b) = a.hits.iter().find(|t| t.cmd == Cmd::PlayPause && t.r.right - t.r.left < (c.right - c.left) / 2.0) {
            spots.push(((b.r.left + b.r.right) / 2.0, (b.r.top + b.r.bottom) / 2.0));
        }
        spots
    })
    .unwrap_or_default();
    let mut flips = Vec::new();
    for &(x, y) in &spots {
        let at = LPARAM((((y as i32) << 16) | (x as i32 & 0xFFFF)) as isize);
        for down in [WM_LBUTTONDOWN, WM_LBUTTONDBLCLK] {
            let was = playing();
            SendMessageW(h, down, WPARAM(0), at);
            SendMessageW(h, WM_LBUTTONUP, WPARAM(0), at);
            flips.push(playing() != was);
        }
    }
    let steady = with(|a| !a.full) == Some(true) && !IsZoomed(h).as_bool();
    (spots.len() == 2 && flips.iter().all(|f| *f) && steady, format!("spots {}, toggled {flips:?}, window unchanged={steady}, full={:?} zoomed={}", spots.len(), with(|a| a.full), IsZoomed(h).as_bool()))
}

/// Browses a folder. Every file must open filling the view, and the button at the bottom
/// must go to real pixels and back.
#[cfg(feature = "testhooks")]
unsafe fn size_test(h: HWND, dir: &Path, report: &Path) -> i32 {
    let _ = SetWindowPos(h, None, -20000, 0, 1200, 800, SWP_NOZORDER | SWP_NOACTIVATE);
    show_unfocused(h);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    files.sort();
    let (mut msg, mut out, mut failed) = (MSG::default(), String::new(), 0);
    let view = || with(|a| {
        draw::render(a, None);
        (a.zoom, a.scale_now, a.image_rect, a.canvas)
    })
    .unwrap_or_default();
    // Clicks the bottom-most button that does `c`, as the mouse would.
    let click = |c: Cmd| {
        let spot = with(|a| a.hits.iter().filter(|t| t.cmd == c).max_by(|x, y| x.r.top.total_cmp(&y.r.top)).map(|t| t.r)).flatten();
        if let Some(r) = spot {
            let at = LPARAM((((((r.top + r.bottom) / 2.0) as i32) << 16) | (((r.left + r.right) / 2.0) as i32 & 0xFFFF)) as isize);
            SendMessageW(h, WM_LBUTTONDOWN, WPARAM(0), at);
            SendMessageW(h, WM_LBUTTONUP, WPARAM(0), at);
        }
        spot.is_some()
    };
    let fills = |r: gfx::Rect, c: gfx::Rect| {
        let (w, ht, cw, ch) = (r.right - r.left, r.bottom - r.top, c.right - c.left, c.bottom - c.top);
        w <= cw + 1.0 && ht <= ch + 1.0 && (w >= cw - 1.5 || ht >= ch - 1.5) && (r.left + r.right - c.left - c.right).abs() <= 2.0
    };
    for (i, p) in files.iter().enumerate() {
        with(|a| {
            (a.files, a.index) = (files.clone(), i);
            a.show();
        });
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(2500) {
            pump(&mut msg);
            with(|a| {
                if let Some(v) = &mut a.video {
                    v.tick();
                }
            });
            std::thread::sleep(Duration::from_millis(5));
        }
        let first = view();
        let opened = first.0.is_none() && fills(first.2, first.3);
        let pressed = click(Cmd::Actual);
        let real = view();
        let back = click(Cmd::Fit);
        let again = view();
        let ok = opened && pressed && real.1 == 1.0 && back && again.0.is_none() && fills(again.2, again.3);
        failed += i32::from(!ok);
        let size = |r: gfx::Rect| format!("{:.0}x{:.0}", r.right - r.left, r.bottom - r.top);
        out += &format!(
            "{} {}: fit {} ({:.0}%) in {}, 1:1 {} ({:.0}%), back {}\n",
            if ok { "ok  " } else { "FAIL" },
            p.file_name().unwrap_or_default().to_string_lossy(),
            size(first.2), first.1 * 100.0, size(first.3), size(real.2), real.1 * 100.0, size(again.2)
        );
    }
    let _ = std::fs::write(report, out);
    failed
}

/// A short tour of the program, saved as numbered frames and an FFmpeg concat list, so the
/// README's demo shows exactly what the window showed. See tools/make_media.ps1.
#[cfg(feature = "testhooks")]
unsafe fn demo(h: HWND, dir: &Path, out: &Path) -> i32 {
    let _ = SetWindowPos(h, None, -20000, 0, 1200, 800, SWP_NOZORDER | SWP_NOACTIVATE);
    show_unfocused(h);
    let _ = std::fs::create_dir_all(out);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    files.sort();
    let Some(first) = files.first().cloned() else { return 2 };
    let (mut msg, mut list, mut n) = (MSG::default(), String::new(), 0u32);
    macro_rules! wait {
        ($ms:expr) => {{
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis($ms) {
                pump(&mut msg);
                std::thread::sleep(Duration::from_millis(5));
            }
        }};
    }
    macro_rules! shot {
        ($secs:expr) => {{
            let name = format!("f{n:04}.png");
            with(|a| {
                a.last_move = Instant::now();
                draw::render(a, Some(&out.join(&name)));
            });
            list += &format!("file '{name}'\nduration {}\n", $secs);
            n += 1;
        }};
    }
    macro_rules! act {
        ($c:expr, $ms:expr) => {{
            with(|a| {
                let _ = a.exec($c);
            });
            wait!($ms);
        }};
    }
    with(|a| {
        a.film = true;
        a.open(first);
    });
    wait!(2500);
    shot!(1.6);
    for _ in 1..5 {
        act!(Cmd::Next, 900);
        shot!(1.1);
    }
    for _ in 0..5 {
        act!(Cmd::ZoomIn, 60);
        shot!(0.1);
    }
    shot!(0.9);
    act!(Cmd::Fit, 150);
    shot!(0.8);
    act!(Cmd::Edit, 500);
    act!(Cmd::EditTab(2), 1200);
    shot!(1.0);
    act!(Cmd::Filter(6), 500);
    shot!(1.2);
    act!(Cmd::Filter(7), 500);
    shot!(1.2);
    act!(Cmd::Filter(0), 400);
    act!(Cmd::Escape, 700);
    act!(Cmd::Next, 1200);
    for _ in 0..10 {
        wait!(80);
        shot!(0.09);
    }
    act!(Cmd::PlayPause, 300);
    shot!(1.0);
    for _ in 0..7 {
        act!(Cmd::FrameFwd, 180);
        shot!(0.3);
    }
    act!(Cmd::PlayPause, 100);
    for _ in 0..14 {
        wait!(80);
        shot!(0.09);
    }
    list += &format!("file 'f{:04}.png'\n", n.saturating_sub(1));
    let ok = std::fs::write(out.join("list.txt"), list).is_ok();
    i32::from(!ok)
}

/// A key as a test means it. SendMessage leaves the modifiers as this thread last saw them,
/// so a Ctrl held by the person at the PC would otherwise turn an arrow into Ctrl+arrow.
#[cfg(feature = "testhooks")]
unsafe fn tap(h: HWND, vk: VIRTUAL_KEY) {
    let _ = SetKeyboardState(&[0; 256]);
    SendMessageW(h, WM_KEYDOWN, WPARAM(vk.0 as usize), LPARAM(0));
}

/// Drives one video through pause, seek, stepping, speed, the end and looping, and reports
/// what the player did. The exit code is the number of checks that failed.
#[cfg(feature = "testhooks")]
unsafe fn playtest(h: HWND, file: &Path, report: &Path) -> i32 {
    let _ = SetWindowPos(h, None, -20000, 0, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    show_unfocused(h);
    let (mut msg, mut out, mut failed) = (MSG::default(), String::new(), 0);
    macro_rules! expect {
        ($name:expr, $ok:expr, $($seen:tt)*) => {{
            let ok = $ok;
            failed += i32::from(!ok);
            out += &format!("{} {}: {}\n", if ok { "ok  " } else { "FAIL" }, $name, format!($($seen)*));
        }};
    }
    macro_rules! player {
        ($v:ident => $do:expr) => {
            with(|a| {
                if let Some($v) = &mut a.video {
                    $do;
                }
            })
        };
    }
    let state = || with(|a| a.video.as_ref().map(|v| (v.position(), v.duration(), v.playing()))).flatten().unwrap_or((-1.0, 0.0, false));
    let heard = || with(|a| match &a.video {
        Some(video::Video::Ffmpeg(p)) => p.heard(),
        _ => None,
    })
    .flatten();
    // FFmpeg only: the help the decoder has needed, and how far the picture trails.
    let pace = || with(|a| match &a.video {
        Some(video::Video::Ffmpeg(p)) => Some(p.pace()),
        _ => None,
    })
    .flatten()
    .map_or(String::new(), |(help, lag)| format!(", help {help}, {lag:.2}s behind"));

    let start = Instant::now();
    with(|a| {
        (a.files, a.index, a.muted) = (vec![file.to_path_buf()], 0, true);
        a.show();
    });
    let mut ready = 0;
    while ready == 0 && start.elapsed() < Duration::from_secs(12) {
        watch(h, &mut msg, 20);
        if with(|a| a.video.as_ref().is_some_and(|v| v.started())).unwrap_or(false) {
            ready = start.elapsed().as_millis();
        }
    }
    watch(h, &mut msg, 1500);
    let (ok, detail) = quick_clicks(h);
    expect!("two quick clicks are two clicks", ok, "{detail}");
    watch(h, &mut msg, 300);
    let what = with(|a| a.video.as_ref().map(|v| (v.is_ffmpeg(), v.has_audio(), v.size()))).flatten();
    let Some((ffmpeg, sound, size)) = what.filter(|_| ready > 0) else {
        let why = with(|a| a.video_error.clone()).flatten().unwrap_or_default();
        let _ = std::fs::write(report, format!("FAIL never started: {why}\n"));
        return 1;
    };
    let dur = state().1;
    let by = if ffmpeg { "ffmpeg" } else { "windows" };
    out += &format!("{by} {}x{} {dur:.2}s audio={sound} first picture after {ready} ms\n", size.0, size.1);

    player!(v => { v.set_loop(false); v.seek(0.0); if !v.playing() { v.toggle() } });
    watch(h, &mut msg, 1500);
    let (a0, h0) = (state().0, heard());
    let frames = watch(h, &mut msg, 2000);
    let ((a1, _, on), h1) = (state(), heard());
    expect!("plays in real time", on && (1.7..2.3).contains(&(a1 - a0)), "{:.2}s in 2s, {frames} pictures{}", a1 - a0, pace());
    if ffmpeg && sound {
        expect!("sound flows", matches!((h0, h1), (Some(x), Some(y)) if y > x + 60_000), "samples {h0:?} -> {h1:?}");
    }

    player!(v => v.toggle());
    watch(h, &mut msg, 300);
    let b0 = state().0;
    let frames = watch(h, &mut msg, 700);
    let (b1, _, on) = state();
    expect!("pause holds", !on && (b1 - b0).abs() < 0.05 && frames == 0, "{b0:.2} -> {b1:.2}, {frames} pictures");

    player!(v => v.seek(dur * 0.6));
    let took = until(h, &mut msg, 1);
    watch(h, &mut msg, 300);
    let (c, _, on) = state();
    expect!("seek shows the new place", !on && (c - dur * 0.6).abs() < 0.5 && took < 4000, "{c:.2} of {dur:.2}, picture after {took} ms");

    player!(v => v.step_frame(true));
    watch(h, &mut msg, 500);
    let d = state().0;
    expect!("step forward", d > c && d - c < 0.2, "{c:.3} -> {d:.3}");
    player!(v => v.step_frame(false));
    until(h, &mut msg, 1);
    watch(h, &mut msg, 300);
    let e = state().0;
    expect!("step back", e < d && d - e < 0.2, "{d:.3} -> {e:.3}");

    player!(v => v.toggle());
    until(h, &mut msg, 3);
    let f0 = state().0;
    watch(h, &mut msg, 700);
    let (f1, _, on) = state();
    expect!("resumes", on && (0.5..0.9).contains(&(f1 - f0)), "{:.2}s in 0.7s", f1 - f0);

    // From near the start, so a short clip does not end in the middle of the measurement.
    player!(v => { v.seek(0.5); v.set_rate(2.0) });
    until(h, &mut msg, 3);
    let g0 = state().0;
    watch(h, &mut msg, 1000);
    let g1 = state().0;
    expect!("double speed", (1.6..2.4).contains(&(g1 - g0)), "{:.2}s in 1s{}", g1 - g0, pace());
    player!(v => v.set_rate(1.0));

    player!(v => v.seek(dur - 1.5));
    watch(h, &mut msg, 5000);
    let (i, _, on) = state();
    expect!("stops at the end", !on && (i - dur).abs() < 0.3, "{i:.2} of {dur:.2}, playing={on}");
    player!(v => v.toggle());
    until(h, &mut msg, 3);
    watch(h, &mut msg, 700);
    let (j, _, on) = state();
    expect!("play again starts over", on && (0.3..2.5).contains(&j), "{j:.2}, playing={on}");

    // A seek takes as long as the file and the machine make it take: what counts is where
    // it ends up, so these wait for that, and only so long.
    macro_rules! wait_for {
        ($at:ident => $ok:expr) => {{
            let began = Instant::now();
            loop {
                watch(h, &mut msg, 100);
                let $at = state().0;
                if $ok || began.elapsed() > Duration::from_secs(6) {
                    break $at;
                }
            }
        }};
    }
    player!(v => { v.set_loop(true); v.seek(dur - 1.0) });
    watch(h, &mut msg, 1200);
    let k = wait_for!(k => k < dur - 1.0);
    let on = state().2;
    expect!("loops", on && k < dur - 1.0, "{k:.2}, playing={on}");

    player!(v => { v.toggle(); v.seek(0.3) });
    let took = until(h, &mut msg, 1);
    watch(h, &mut msg, 300);
    let l = state().0;
    expect!("seek near the start", took < 4000 && (l - 0.3).abs() < 0.5, "{l:.2}, picture after {took} ms");

    // A long clip at double speed: the player may ask for more help, and must then keep up.
    if ffmpeg && dur >= 20.0 {
        player!(v => { v.set_loop(false); v.seek(0.5); v.set_rate(2.0); if !v.playing() { v.toggle() } });
        until(h, &mut msg, 3);
        let mut seen = String::new();
        for _ in 0..9 {
            let before = state().0;
            let frames = watch(h, &mut msg, 1000);
            seen += &format!("\n     {:.2}s, {frames} pictures{}", state().0 - before, pace());
        }
        out += &format!("info double speed, second by second:{seen}\n");
        player!(v => v.set_rate(1.0));
        until(h, &mut msg, 3);
        watch(h, &mut msg, 1500);
        out += &format!("info back at normal speed{}\n", pace());
    }

    // The arrow keys: a jump through a video filling the screen, the next file in a window.
    let press = |vk: VIRTUAL_KEY| {
        tap(h, vk);
    };
    // The app's own UI timer, which takes the jump note down while a video is paused.
    SetTimer(h, TIMER_UI, 400, None);
    let saved = with(|a| a.step).unwrap_or(5);
    with(|a| (a.full, a.step, a.jump) = (true, 3, None));
    player!(v => { v.set_loop(false); v.set_rate(1.0); if v.playing() { v.toggle() } v.seek(0.2) });
    watch(h, &mut msg, 800);
    for (name, vk, want) in [("right arrow jumps on", VK_RIGHT, 3.2), ("left arrow jumps back", VK_LEFT, 0.2), ("a jump stops at the start", VK_LEFT, 0.0)] {
        press(vk);
        watch(h, &mut msg, 500);
        let to = f64::min(want, dur);
        let at = wait_for!(at => (at - to).abs() < 0.5);
        expect!(name, (at - to).abs() < 0.5, "{at:.2}, wanted {to:.2}");
    }
    with(|a| a.jump = None);
    press(VK_RIGHT);
    press(VK_RIGHT);
    let shown = with(|a| a.jump.map(|j| j.0)).flatten();
    watch(h, &mut msg, 500);
    let to = f64::min(6.0, dur);
    let at = wait_for!(at => (at - to).abs() < 0.5);
    expect!("two quick presses add up", shown == Some(6) && (at - to).abs() < 0.5, "shown {shown:?}, at {at:.2}, wanted {to:.2}");
    watch(h, &mut msg, 800);
    expect!("the jump note goes away", with(|a| a.jump.is_none()).unwrap_or(false), "after 1.6 s");
    with(|a| (a.full, a.step, a.files, a.index) = (false, saved, vec![file.to_path_buf(); 2], 0));
    press(VK_RIGHT);
    watch(h, &mut msg, 400);
    let index = with(|a| a.index).unwrap_or(9);
    expect!("the arrow in a window is the next file", index == 1, "file {index}");

    let _ = std::fs::write(report, out);
    failed
}

/// Plays every file in a folder through the real player, whatever its name, and reports
/// what Windows could decode. Exit code 0 means each one showed a picture.
#[cfg(feature = "testhooks")]
unsafe fn videotest(h: HWND, dir: &Path, report: &Path) -> i32 {
    let _ = SetWindowPos(h, None, -20000, 0, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    show_unfocused(h);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect()).unwrap_or_default();
    files.sort();
    let (mut out, mut failed, mut msg) = (String::new(), 0, MSG::default());
    let Ok(wic) = decode::wic_factory() else { return 2 };
    for p in &files {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let poster = video::poster(&wic, p).is_some();
        let start = Instant::now();
        with(|a| {
            (a.files, a.index, a.muted) = (vec![p.clone()], 0, true);
            a.show();
        });
        let mut result = None;
        while result.is_none() && start.elapsed() < Duration::from_secs(12) {
            pump(&mut msg);
            result = with(|a| {
                if let Some(e) = a.video_error.take() {
                    return Some(Err(e));
                }
                if a.reel() {
                    let p = a.motion().filter(|p| p.index() > 1)?;
                    return Some(Ok(format!("frames={}  by=frames", p.len())));
                }
                let v = a.video.as_mut()?;
                v.tick();
                let (w, h) = v.size();
                // Given time for the other player to take over.
                let settled = start.elapsed() > Duration::from_secs(2) && v.started() && v.position() > 0.2 && w > 0;
                let by = if v.is_ffmpeg() { "ffmpeg" } else { "windows" };
                settled.then(|| Ok(format!("{w}x{h}  {:.1}s  audio={}  by={by}", v.duration(), v.has_audio())))
            })
            .flatten();
            std::thread::sleep(Duration::from_millis(10));
        }
        let ms = start.elapsed().as_millis();
        match result {
            Some(Ok(info)) => out += &format!("OK   {name}  {info}  poster={poster}  {ms} ms\n"),
            other => {
                failed += 1;
                let why = match other {
                    Some(Err(e)) => e,
                    _ => with(|a| a.video.as_ref().map(|v| format!("no picture: size={:?} audio={}", v.size(), v.has_audio()))).flatten().unwrap_or_default(),
                };
                out += &format!("FAIL {name}  poster={poster}  {why}\n");
            }
        }
        with(|a| (a.video, a.video_error) = (None, None));
        let settle = Instant::now();
        while settle.elapsed() < Duration::from_millis(150) {
            pump(&mut msg);
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::write(report, &out);
    }
    i32::from(failed > 0 || files.is_empty())
}

fn main() {
    guard::apply();
    unsafe {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        #[cfg(feature = "testhooks")]
        if args.first().and_then(|a| a.to_str()).is_some_and(|a| a.ends_with("test") || matches!(a, "--shot" | "--demo" | "--walk")) {
            defaults::sandbox_registry();
        }
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        match args.first().and_then(|a| a.to_str()) {
            Some("--install-previews") => std::process::exit(i32::from(!defaults::install_previews())),
            Some("--remove-previews") => std::process::exit(i32::from(!defaults::uninstall_previews())),
            _ => {}
        }
        privacy::watch_dialogs();
        if defaults::is_registered() {
            defaults::keep_out_of_recent();
            defaults::refresh_menu();
        }
        match args.first().and_then(|a| a.to_str()) {
            Some("--register") => return defaults::register(),
            Some("--unregister") => return defaults::unregister(),
            Some("--previews") => return defaults::enable_previews(),
            #[cfg(feature = "testhooks")]
            Some("--selftest") if args.len() >= 3 => std::process::exit(selftest(Path::new(&args[1]), Path::new(&args[2]))),
            _ => {}
        }
        if let Err(e) = run(&args) {
            MessageBoxW(None, &HSTRING::from(format!("Negah could not start.\n{}", e.message())), w!("Negah"), MB_ICONERROR);
            std::process::exit(1);
        }
        // Release GPU and media objects now: doing it during thread teardown can hang the process.
        drop(APP.with(|c| c.borrow_mut().take()));
        jobs::wait_for_writes();
        std::process::exit(0);
    }
}

/// Start-up timing, in test builds only: written when NEGAH_TIMING names a file.
#[cfg(feature = "testhooks")]
pub fn mark(stage: &str) {
    let Some(file) = std::env::var_os("NEGAH_TIMING") else { return };
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = std::io::Write::write_all(&mut f, format!("{stage} {ms}\n").as_bytes());
    }
}

#[cfg(not(feature = "testhooks"))]
pub fn mark(_: &str) {}

pub fn picture_shown() {
    static SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SEEN.swap(true, std::sync::atomic::Ordering::Relaxed) {
        mark("picture");
    }
}
