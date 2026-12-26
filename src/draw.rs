//! Immediate-mode Fluent UI. Every control registers its hit box as it is drawn,
//! so what you see and what you click can never drift apart. All sizes are physical pixels.
use std::time::Instant;
use crate::{app::*, captions, chrome::*, decode, editor, gfx::*, theme::*, update::{self, Check}};
use windows::{
    Foundation::Numerics::Matrix3x2,
    Win32::{
        Foundation::RECT,
        Graphics::Direct2D::*,
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::{GetClientRect, SetTimer}},
    },
};

pub const TITLE_H: f32 = 48.0;
pub const STATUS_H: f32 = 44.0;
const FILM_H: f32 = 80.0;
const PANEL_W: f32 = 320.0;
pub const CAPTION_W: f32 = 46.0;
/// Below this window height the filmstrip would crowd out the picture.
pub const FILM_MIN_H: f32 = 480.0;

pub unsafe fn scale_factor(a: &App) -> f32 {
    // The layout test goes through the common display scales on one screen.
    #[cfg(feature = "testhooks")]
    if let Some(k) = std::env::var("NEGAH_SCALE").ok().and_then(|v| v.parse().ok()) {
        return k;
    }
    GetDpiForWindow(a.hwnd) as f32 / 96.0
}

pub fn hot(a: &App, r: &Rect) -> bool {
    contains(r, a.mouse.0, a.mouse.1)
}
pub fn hit(a: &mut App, r: Rect, cmd: Cmd, tip: &'static str) {
    a.hits.push(Hit { r, cmd, tip });
}

pub unsafe fn button(a: &mut App, k: f32, r: Rect, glyph: u16, cmd: Cmd, tip: &'static str, active: bool, fg: Color) {
    if hot(a, &r) {
        a.gfx.round(r, 4.0 * k, a.theme.hover);
    } else if active {
        a.gfx.round(r, 4.0 * k, a.theme.press);
    }
    a.gfx.icon(glyph, r, 16.0 * k, if active { a.theme.accent } else { fg });
    hit(a, r, cmd, tip);
}

pub unsafe fn pill(a: &mut App, k: f32, r: Rect, label: &str, cmd: Cmd, primary: bool) {
    let fill = if primary { a.theme.accent } else { a.theme.surface };
    a.gfx.round(r, 4.0 * k, fill);
    if hot(a, &r) {
        a.gfx.round(r, 4.0 * k, a.theme.hover);
    }
    if !primary {
        a.gfx.border(r, 4.0 * k, a.theme.stroke, 1.0);
    }
    let c = if primary { a.theme.on_accent } else { a.theme.text };
    a.gfx.text(label, r, 14.0 * k, c, Align::Center);
    hit(a, r, cmd, "");
}

/// Track with a thumb; returns nothing, the caller keeps the rect for dragging.
pub unsafe fn slider(a: &App, k: f32, r: Rect, t: f32, track: Color) {
    let cy = ((r.top + r.bottom) / 2.0).round();
    let x = r.left + width(&r) * t.clamp(0.0, 1.0);
    a.gfx.round(rect(r.left, cy - 2.0 * k, width(&r), 4.0 * k), 2.0 * k, track);
    a.gfx.round(rect(r.left, cy - 2.0 * k, x - r.left, 4.0 * k), 2.0 * k, a.theme.accent);
    a.gfx.circle(x, cy, 7.0 * k, a.theme.accent);
}

fn time_text(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub const ZOOM_MIN: f32 = 0.05;
pub const ZOOM_MAX: f32 = 16.0;

/// Draws one frame. Returns false if the GPU device was lost.
pub unsafe fn render(a: &mut App, capture: Option<&std::path::Path>) -> bool {
    let mut rc = RECT::default();
    let _ = GetClientRect(a.hwnd, &mut rc);
    let (wpx, hpx) = (rc.right.max(1) as u32, rc.bottom.max(1) as u32);
    if a.gfx.resize(wpx, hpx).is_err() {
        return false;
    }
    let (w, h) = (wpx as f32, hpx as f32);
    let k = scale_factor(a);
    a.gfx.corner = a.theme.round;
    // Before the hit boxes of the last frame are dropped: they say what is pointed at.
    a.keep_time();
    a.hits.clear();
    a.sliders.clear();
    if let Some(e) = a.editor.as_mut().filter(|e| e.dirty) {
        a.edited = Some(std::sync::Arc::new(editor::render(&e.proxy, &e.look)));
        a.bmp = None;
        e.dirty = false;
    }
    a.seek_bar = rect(0.0, 0.0, 0.0, 0.0);
    a.volume_bar = a.seek_bar;
    a.zoom_bar = a.seek_bar;
    a.panel_box = a.seek_bar;
    a.overflow.clear();

    let chrome = !a.full;
    let top = if chrome { (TITLE_H * k).round() } else { 0.0 };
    let editing = a.editor.is_some();
    let bottom = if chrome && !editing { (STATUS_H * k).round() } else { 0.0 };
    let film = if chrome && !editing && a.film && a.files.len() > 1 && h >= FILM_MIN_H * k { (FILM_H * k).round() } else { 0.0 };
    let side = if chrome && (editing || a.info && !a.files.is_empty()) { (w * 0.36).clamp(260.0 * k, PANEL_W * k).min(w * 0.55).round() } else { 0.0 };
    a.canvas = rect(0.0, top, w - side, (h - top - bottom - film).max(1.0));

    a.gfx.dc.BeginDraw();
    a.gfx.dc.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 });
    let back = if a.full { BLACK } else { a.theme.canvas };
    a.gfx.dc.Clear(Some(&back));

    canvas(a, k);
    if chrome {
        title_bar(a, k, w);
        if !editing {
            status_bar(a, k, w, h - bottom);
        }
        if film > 0.0 {
            filmstrip(a, k, rect(0.0, h - bottom - film, w, film));
        }
        if editing {
            edit_panel(a, k, rect(w - side, top, side, h - top));
        } else if side > 0.0 {
            info_panel(a, k, rect(w - side, top, side, h - top - bottom - film));
        }
    }
    if a.full && (!a.clip || a.reel()) && a.editor.is_none() && !a.files.is_empty() {
        full_bar(a, k, w, h);
    }
    jumped(a, k);
    if a.welcome {
        crate::welcome::draw(a, k, w, h);
    }
    if a.settings {
        crate::settings::draw(a, k, w, h);
    }
    if a.about {
        about(a, k, w, h);
    }
    if a.rename.is_some() {
        rename_box(a, k, w, h);
    }
    if a.resize.is_some() {
        crate::resize::draw(a, k, w, h);
    }
    crate::picker::draw(a, k, w, h);
    flyout(a, k, w, h);
    toast(a, k);
    tools(a, k, w);
    tooltip(a, k, w, h);
    corner(a, k, w);

    if a.gfx.dc.EndDraw(None, None).is_err() {
        return false;
    }
    if let Some(out) = capture {
        if let Ok((px, cw, ch)) = a.gfx.capture() {
            if let Some(img) = image::RgbImage::from_raw(cw, ch, px) {
                let _ = img.save(out);
            }
        }
    }
    if a.image().is_some() || a.peek().is_some() || a.video.as_ref().is_some_and(|v| v.position() > 0.0) {
        crate::picture_shown();
    }
    a.gfx.present()
}

/// Something that eases in and out of view; `shown` runs from 0 to 1.
#[derive(Default)]
pub struct Reveal {
    pub shown: f32,
    at: Option<Instant>,
}

impl Reveal {
    /// Moves towards `target`, a whole run taking `seconds`. True while still on the way.
    pub fn toward(&mut self, target: f32, seconds: f32) -> bool {
        let now = Instant::now();
        let step = match self.at {
            _ if seconds <= 0.0 => 1.0,
            Some(then) => (now - then).as_secs_f32() / seconds,
            None => 0.0,
        };
        self.shown = if self.shown < target { (self.shown + step).min(target) } else { (self.shown - step).max(target) };
        let moving = self.shown != target;
        self.at = moving.then_some(now);
        moving
    }
}

/// Full screen hides a close button in its top right corner. It takes a press at any
/// moment and shows itself as the pointer arrives.
unsafe fn corner(a: &mut App, k: f32, w: f32) {
    if !a.full {
        a.corner = Reveal::default();
        return;
    }
    let zone = rect(w - 64.0 * k, 0.0, 64.0 * k, 64.0 * k);
    let pointed = hot(a, &zone) && a.drag == Drag::None && a.last_move.elapsed().as_secs_f32() < 2.5;
    if a.corner.toward(if pointed { 1.0 } else { 0.0 }, if a.lively { 0.13 } else { 0.0 }) {
        SetTimer(a.hwnd, TIMER_CORNER, 10, None);
    }
    let t = a.corner.shown;
    if t > 0.0 {
        // It overshoots a little on the way in.
        let e = 1.0 + 2.2 * (t - 1.0).powi(3) + 1.2 * (t - 1.0).powi(2);
        let radius = 60.0 * k * e;
        a.gfx.halo(w, 0.0, radius * 1.7, alpha(BLACK, 0.55 * t));
        a.gfx.circle(w, 0.0, radius, alpha(rgb(0xE5283C), 0.96 * t));
        let out = (1.0 - e) * 22.0 * k;
        a.gfx.icon(0xE8BB, rect(w - 38.0 * k + out, 5.0 * k - out, 32.0 * k, 32.0 * k), 16.0 * k, alpha(WHITE, t));
    } else {
        point_out_corner(a, k, w);
    }
    hit(a, zone, Cmd::Vanish, "");
}

/// Full screen keeps what a viewer reaches for behind its top left corner: a tab of tools that
/// drops in as the pointer arrives. What the bar below already offers is not repeated here.
unsafe fn tools(a: &mut App, k: f32, w: f32) {
    let busy = a.settings || a.about || a.welcome || a.pick != 0 || a.fly.is_some()
        || a.rename.is_some() || a.resize.is_some() || a.editor.is_some();
    if !a.full || busy || a.files.is_empty() {
        a.tools = Reveal::default();
        return;
    }
    let video = a.clip && !a.reel();
    let mut list: Vec<(u16, Cmd, &'static str)> = vec![(0xE713, Cmd::Settings, "Settings")];
    if video {
        list.push((0xE8D2, Cmd::SubSettings, "Subtitle look"));
    }
    list.push((0xE8E5, Cmd::Open, "Open a file (Ctrl+O)"));
    list.push((0xE799, Cmd::Fill, "Fill the screen (Z)"));
    if !video {
        list.push((0xE7AD, Cmd::Rotate, "Rotate (R)"));
        list.push((0xE786, Cmd::Slideshow, "Slideshow (F5)"));
    }
    list.push((0xE921, Cmd::Tuck, "Pause and minimize (B)"));
    let n = list.len() as f32;
    // Never as far as the close button in the other corner.
    let b = (44.0 * k).min((w - 96.0 * k) / n).round();
    let (pw, ph) = (b * n + 20.0 * k, b + 18.0 * k);
    let zone = rect(0.0, 0.0, 64.0 * k, 64.0 * k);
    let near = rect(0.0, 0.0, pw + 16.0 * k, ph + 16.0 * k);
    let idle = a.last_move.elapsed().as_secs_f32();
    let pointed = a.drag == Drag::None && (idle < 2.5 && hot(a, &zone) || idle < 6.0 && a.tools.shown > 0.0 && hot(a, &near));
    if a.tools.toward(if pointed { 1.0 } else { 0.0 }, if a.lively { 0.16 } else { 0.0 }) {
        SetTimer(a.hwnd, crate::app::TIMER_TOOLS, 10, None);
    }
    let t = a.tools.shown;
    if t <= 0.0 {
        return;
    }
    // It drops a little past its place and settles, like the button in the other corner.
    let e = 1.0 + 2.2 * (t - 1.0).powi(3) + 1.2 * (t - 1.0).powi(2);
    let off = ((e - 1.0) * ph).round();
    let bright = if a.theme.dark { a.theme.accent } else { WHITE };
    a.gfx.halo(0.0, 0.0, pw * 0.9, alpha(BLACK, 0.45 * t));
    // Larger than what shows, so only the corner inside the screen is round.
    let tab = rect(-32.0 * k, off - 32.0 * k, pw + 32.0 * k, ph + 32.0 * k);
    a.gfx.round(tab, 18.0 * k, alpha(rgb(0x121317), 0.94 * t));
    a.gfx.border(tab, 18.0 * k, alpha(WHITE, 0.14 * t), 1.0);
    a.gfx.round(rect(16.0 * k, off + ph - 6.0 * k, pw - 34.0 * k, 2.5 * k), 1.25 * k, alpha(bright, 0.9 * t));
    hit(a, rect(0.0, 0.0, pw, (ph + off).max(0.0)), Cmd::Block, "");
    for (i, (glyph, cmd, tip)) in list.into_iter().enumerate() {
        let r = rect(10.0 * k + i as f32 * b, off + 6.0 * k, b, b);
        let over = hot(a, &r);
        if over {
            a.gfx.round(r, 10.0 * k, alpha(WHITE, 0.14 * t));
        }
        let ink = if cmd == Cmd::Fill && a.zoom.is_some() { bright } else { WHITE };
        a.gfx.icon(glyph, r, if over { 19.0 } else { 17.0 } * k, alpha(ink, t));
        let top = r.top.max(0.0);
        hit(a, rect(r.left, top, b, (r.bottom - top).max(0.0)), cmd, tip);
    }
}

/// The first few times, full screen says where its hidden button is. Using it once ends that.
unsafe fn point_out_corner(a: &mut App, k: f32, w: f32) {
    const SHOWN: f32 = 6.0;
    if a.files.is_empty() || a.editor.is_some() || a.settings || a.about || a.pick != 0 {
        return;
    }
    let since = *a.corner_hint.get_or_insert_with(|| {
        let seen = crate::defaults::get_u32("CornerHint", 0);
        if seen < 3 {
            crate::defaults::set_u32("CornerHint", seen + 1);
            Instant::now()
        } else {
            Instant::now().checked_sub(std::time::Duration::from_secs(60)).unwrap_or_else(Instant::now)
        }
    });
    let gone = since.elapsed().as_secs_f32();
    if gone >= SHOWN {
        return;
    }
    let (come, go) = (0.25, 0.6);
    let t = if a.lively { (gone / come).min((SHOWN - gone) / go).clamp(0.0, 1.0) } else { 1.0 };
    a.gfx.circle(w, 0.0, 40.0 * k, alpha(rgb(0xE5283C), 0.6 * t));
    a.gfx.icon(0xE8BB, rect(w - 28.0 * k, 4.0 * k, 24.0 * k, 24.0 * k), 12.0 * k, alpha(WHITE, t));
    let text = "Need to hide this fast? Click this corner.";
    let tw = a.gfx.measure(text, 13.0 * k, false) + 28.0 * k;
    let r = rect((w - 52.0 * k - tw).max(4.0 * k).round(), (10.0 * k).round(), tw, 32.0 * k);
    a.gfx.round(r, 6.0 * k, alpha(BLACK, 0.82 * t));
    a.gfx.text(text, r, 13.0 * k, alpha(WHITE, t), Align::Center);
    // The other corner has the tools.
    let other = "More tools: point at this corner";
    let ow = a.gfx.measure(other, 13.0 * k, false) + 28.0 * k;
    if a.tools.shown == 0.0 && ow + tw + 130.0 * k < w {
        let l = rect((10.0 * k).round(), (10.0 * k).round(), ow, 32.0 * k);
        a.gfx.round(l, 6.0 * k, alpha(BLACK, 0.82 * t));
        a.gfx.text(other, l, 13.0 * k, alpha(WHITE, t), Align::Center);
    }
    // Asks for the frame it next changes in: fading, or the start of the fade.
    let wait = if a.lively && (gone < come || gone > SHOWN - go) { 16.0 } else { (SHOWN - go - gone).max(0.02) * 1000.0 };
    SetTimer(a.hwnd, TIMER_CORNER, wait as u32, None);
}

/// A video picked up where it was left says so, and offers the beginning.
unsafe fn resumed(a: &mut App, k: f32) {
    let Some((at, since)) = a.resumed else { return };
    if since.elapsed() >= RESUMED_SHOWN {
        return;
    }
    let c = a.canvas;
    let label = format!("Resumed at {}", time_text(at));
    let lw = a.gfx.measure(&label, 13.0 * k, false);
    let bw = 92.0 * k;
    // Full screen keeps its top corners for what hides there.
    let down = if a.full { 76.0 } else { 16.0 };
    let r = rect((c.left + 16.0 * k).round(), (c.top + down * k).round(), (lw + bw + 34.0 * k).round(), 40.0 * k);
    a.gfx.round(r, 8.0 * k, alpha(BLACK, 0.78));
    hit(a, r, Cmd::Block, "");
    a.gfx.text(&label, rect(r.left + 14.0 * k, r.top, lw + 4.0 * k, 40.0 * k), 13.0 * k, WHITE, Align::Left);
    let b = rect(r.right - bw - 6.0 * k, r.top + 6.0 * k, bw, 28.0 * k);
    a.gfx.round(b, 4.0 * k, alpha(WHITE, if hot(a, &b) { 0.26 } else { 0.14 }));
    a.gfx.bold("Start over", b, 13.0 * k, WHITE, Align::Center);
    hit(a, b, Cmd::StartOver, "");
}

/// What a jump through a video just did, written on the side it went to.
unsafe fn jumped(a: &mut App, k: f32) {
    let Some((by, at, player)) = a.jump else { return };
    let Some(v) = &a.video else { return };
    if v.id() != player || at.elapsed() >= crate::app::JUMP_SHOWN {
        return;
    }
    let place = format!("{} / {}", time_text(v.position()), time_text(v.duration()));
    let c = a.canvas;
    let (w, h) = ((140.0 * k).min(width(&c) / 2.0), 64.0 * k);
    let middle = c.left + width(&c) * if by < 0 { 0.25 } else { 0.75 };
    let r = rect((middle - w / 2.0).round(), ((c.top + c.bottom - h) / 2.0).round(), w, h);
    a.gfx.round(r, 8.0 * k, alpha(BLACK, 0.7));
    let amount = format!("{}{} s", if by < 0 { '−' } else { '+' }, by.abs());
    a.gfx.bold(&amount, rect(r.left, r.top + 7.0 * k, w, 28.0 * k), 20.0 * k, WHITE, Align::Center);
    a.gfx.text(&place, rect(r.left, r.top + 36.0 * k, w, 20.0 * k), 12.0 * k, alpha(WHITE, 0.8), Align::Center);
}

/// Full screen has no bars, so zoom and navigation float in while the mouse moves.
unsafe fn full_bar(a: &mut App, k: f32, w: f32, h: f32) {
    let b = (36.0 * k).round();
    let label = (60.0 * k).round();
    let (pw, ph) = (b * 6.0 + label + 16.0 * k, b + 12.0 * k);
    let pill = rect(((w - pw) / 2.0).round(), (h - ph - 24.0 * k).round(), pw.round(), ph);
    if a.last_move.elapsed().as_secs_f32() >= 2.5 && !hot(a, &pill) {
        return;
    }
    a.gfx.round(pill, 8.0 * k, alpha(BLACK, 0.72));
    hit(a, pill, Cmd::Block, "");
    let y = pill.top + (6.0 * k).round();
    let mut x = pill.left + (8.0 * k).round();
    let (glyph, fit, tip) = if a.zoom.is_none() { (2, Cmd::Actual, "Actual size (1)") } else { (0xE9A6, Cmd::Fit, "Zoom to fit (0)") };
    button(a, k, rect(x, y, b, b), 0xE76B, Cmd::Prev, "Previous (Left)", false, WHITE);
    x += b;
    button(a, k, rect(x, y, b, b), 0xE71F, Cmd::ZoomOut, "Zoom out (-)", false, WHITE);
    x += b;
    let percent = format!("{:.0}%", a.scale_now * 100.0);
    a.gfx.text(&percent, rect(x, y, label, b), 13.0 * k, WHITE, Align::Center);
    x += label;
    for (glyph, cmd, tip) in [(0xE8A3, Cmd::ZoomIn, "Zoom in (+)"), (glyph, fit, tip), (0xE73F, Cmd::Full, "Exit full screen (Esc)"), (0xE76C, Cmd::Next, "Next (Right)")] {
        button(a, k, rect(x, y, b, b), glyph, cmd, tip, false, WHITE);
        x += b;
    }
}

unsafe fn canvas(a: &mut App, k: f32) {
    let c = a.canvas;
    let fg2 = if a.full { alpha(WHITE, 0.75) } else { a.theme.text2 };
    let fg = if a.full { WHITE } else { a.theme.text };
    let (cx, cy) = (((c.left + c.right) / 2.0).round(), ((c.top + c.bottom) / 2.0).round());
    if a.files.is_empty() {
        a.gfx.icon(0xE91B, rect(cx - 40.0 * k, cy - 110.0 * k, 80.0 * k, 80.0 * k), 56.0 * k, a.theme.text3);
        a.gfx.bold("Open a photo or video", rect(c.left, cy - 20.0 * k, width(&c), 32.0 * k), 20.0 * k, fg, Align::Center);
        a.gfx.text("Or drop a file anywhere in this window", rect(c.left, cy + 14.0 * k, width(&c), 24.0 * k), 14.0 * k, fg2, Align::Center);
        pill(a, k, rect(cx - 70.0 * k, cy + 54.0 * k, 140.0 * k, 34.0 * k), "Open file", Cmd::Open, true);
        banner(a, k);
        return;
    }
    a.gfx.dc.PushAxisAlignedClip(&c, D2D1_ANTIALIAS_MODE_ALIASED);
    let path = a.path().cloned().unwrap_or_default();
    if a.clip && !a.reel() {
        video(a, k);
    } else if let Some(msg) = a.errors.get(&path).cloned() {
        message(a, k, &msg);
    } else if a.image().is_some() || a.peek().is_some() {
        picture(a, k);
        transport(a, k);
    } else {
        a.gfx.text("Loading…", c, 14.0 * k, fg2, Align::Center);
    }
    a.gfx.dc.PopAxisAlignedClip();

    // Side arrows appear while the pointer is over the picture.
    if a.files.len() > 1 && a.editor.is_none() && hot(a, &c) && (!a.full || a.last_move.elapsed().as_secs_f32() < 2.5) {
        for (x, glyph, cmd, tip) in [(c.left + 12.0 * k, 0xE76B_u16, Cmd::Prev, "Previous (Left)"), (c.right - 52.0 * k, 0xE76C, Cmd::Next, "Next (Right)")] {
            let r = rect(x, cy - 28.0 * k, 40.0 * k, 56.0 * k);
            a.gfx.round(r, 6.0 * k, alpha(BLACK, if hot(a, &r) { 0.75 } else { 0.45 }));
            a.gfx.icon(glyph, r, 16.0 * k, WHITE);
            hit(a, r, cmd, tip);
        }
    }
    banner(a, k);
}

unsafe fn message(a: &mut App, k: f32, msg: &str) {
    let c = a.canvas;
    let (cx, cy) = ((c.left + c.right) / 2.0, (c.top + c.bottom) / 2.0);
    let fg = if a.full { WHITE } else { a.theme.text };
    a.gfx.icon(0xE783, rect(cx - 30.0 * k, cy - 70.0 * k, 60.0 * k, 60.0 * k), 36.0 * k, a.theme.text3);
    a.gfx.text(msg, rect(c.left + 16.0 * k, cy, width(&c) - 32.0 * k, 30.0 * k), 14.0 * k, fg, Align::Center);
    if !a.private {
        pill(a, k, rect(cx - 70.0 * k, cy + 44.0 * k, 140.0 * k, 34.0 * k), "Open with…", Cmd::OpenWith, false);
    }
}

unsafe fn picture(a: &mut App, k: f32) {
    // Until the full picture arrives, a first look stands in at the same size.
    let (img, full_w, full_h) = match (a.image(), a.peek()) {
        (Some(i), _) => {
            let (w, h) = (i.w, i.h);
            (i, w, h)
        }
        (None, Some(p)) => (p.img.clone(), p.w, p.h),
        _ => return,
    };
    let index = a.frame % img.frames.len();
    if a.bmp.as_ref().map(|b| b.0) != Some(index) {
        match a.gfx.bitmap(&img.frames[index].px, img.w, img.h) {
            Ok(b) => a.bmp = Some((index, b)),
            Err(_) => return message(a, k, "This picture is too large for the graphics card."),
        }
    }
    let Some(bmp) = a.bmp.as_ref().map(|b| b.1.clone()) else { return };
    // Editing leaves a margin so the crop handles are always fully visible.
    let c = if a.editor.is_some() { inset(a.canvas, 24.0 * k) } else { a.canvas };
    let quarter = a.turns % 2 == 1;
    let (iw, ih) = if quarter { (full_h as f32, full_w as f32) } else { (full_w as f32, full_h as f32) };
    // Fit is the same for everything, photo or video: as large as the view allows, whole. So
    // files of any size look alike while browsing, and "actual size" (1) shows real pixels.
    let fit = (width(&c) / iw).min(height(&c) / ih);
    a.fit = fit;
    let s = a.zoom.unwrap_or(fit);
    a.scale_now = s;
    let (rw, rh) = (iw * s, ih * s);
    let max_x = ((rw - width(&c)) / 2.0).max(0.0);
    let max_y = ((rh - height(&c)) / 2.0).max(0.0);
    a.pan = (a.pan.0.clamp(-max_x, max_x), a.pan.1.clamp(-max_y, max_y));
    // Snap the top-left corner to a whole pixel so 100% is pixel exact.
    let left = ((c.left + c.right - rw) / 2.0 + a.pan.0).round();
    let top = ((c.top + c.bottom - rh) / 2.0 + a.pan.1).round();
    a.image_rect = rect(left, top, rw, rh);

    let (dw, dh) = (full_w as f32 * s, full_h as f32 * s);
    let (cos, sin) = match a.turns {
        1 => (0.0, 1.0),
        2 => (-1.0, 0.0),
        3 => (0.0, -1.0),
        _ => (1.0, 0.0),
    };
    let f = if a.flip { -1.0 } else { 1.0 };
    a.gfx.dc.SetTransform(&Matrix3x2 {
        M11: cos * f, M12: sin * f, M21: -sin, M22: cos,
        M31: left + rw / 2.0, M32: top + rh / 2.0,
    });
    // Hard pixel edges only when the person zoomed in that far on purpose.
    let mode = if s == 1.0 || (s >= 3.0 && a.zoom.is_some()) {
        D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
    } else if s < 1.0 || a.zoom.is_none() {
        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
    } else {
        D2D1_INTERPOLATION_MODE_LINEAR
    };
    let dst = rect(-dw / 2.0, -dh / 2.0, dw, dh);
    a.gfx.dc.DrawBitmap(&bmp, Some(&dst), 1.0, mode, None, None);
    a.gfx.dc.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 });

    if a.crop_mode {
        if let Some(sel) = a.crop {
            let shade = alpha(BLACK, 0.55);
            let r = a.image_rect;
            a.gfx.fill(rect(r.left, r.top, width(&r), sel.top - r.top), shade);
            a.gfx.fill(rect(r.left, sel.bottom, width(&r), r.bottom - sel.bottom), shade);
            a.gfx.fill(rect(r.left, sel.top, sel.left - r.left, height(&sel)), shade);
            a.gfx.fill(rect(sel.right, sel.top, r.right - sel.right, height(&sel)), shade);
            a.gfx.border(sel, 0.0, WHITE, (1.5 * k).round());
            for i in [1.0, 2.0] {
                let (gx, gy) = ((sel.left + width(&sel) * i / 3.0).round(), (sel.top + height(&sel) * i / 3.0).round());
                a.gfx.fill(rect(gx, sel.top, 1.0, height(&sel)), alpha(WHITE, 0.45));
                a.gfx.fill(rect(sel.left, gy, width(&sel), 1.0), alpha(WHITE, 0.45));
            }
            for (hx, hy) in [(sel.left, sel.top), (sel.right, sel.top), (sel.left, sel.bottom), (sel.right, sel.bottom)] {
                a.gfx.circle(hx, hy, 6.0 * k, WHITE);
            }
        }
    }
    brush_preview(a, k);
}

/// The stroke being painted and a ring showing the brush size.
unsafe fn brush_preview(a: &mut App, k: f32) {
    let r = a.image_rect;
    let Some(e) = a.editor.as_ref().filter(|e| e.tab >= editor::ERASE) else { return };
    let radius = e.radius(a.marker) * width(&r) / e.base.w as f32;
    let colour = if e.tab == editor::ERASE {
        alpha(a.theme.accent, 0.55)
    } else {
        alpha(rgb(editor::INKS[a.ink]), if a.marker { 0.5 } else { 1.0 })
    };
    let points: Vec<(f32, f32)> = a.stroke.iter().map(|p| (r.left + p.0 * width(&r), r.top + p.1 * height(&r))).collect();
    if let Some(&(x, y)) = points.first() {
        a.gfx.circle(x, y, radius, colour);
    }
    for pair in points.windows(2) {
        a.gfx.line(pair[0].0, pair[0].1, pair[1].0, pair[1].1, colour, radius * 2.0);
        a.gfx.circle(pair[1].0, pair[1].1, radius, colour);
    }
    if contains(&r, a.mouse.0, a.mouse.1) {
        let ring = rect(a.mouse.0 - radius, a.mouse.1 - radius, radius * 2.0, radius * 2.0);
        a.gfx.border(ring, radius, WHITE, (1.5 * k).round());
    }
}

/// Play, single frames and a position bar for whatever moves frame by frame. It steps out of
/// the way while playing and stays while paused.
unsafe fn transport(a: &mut App, k: f32) {
    if a.editor.is_some() {
        return;
    }
    let Some(p) = a.motion() else { return };
    let (index, count, playing, rate) = (p.index(), p.len(), p.playing(), p.rate());
    let (before, total) = p.times();
    let c = a.canvas;
    // A click on the picture pauses or plays, as on a video. Drawn before the bar and the
    // side arrows, so both stay on top of it.
    hit(a, c, Cmd::PlayPause, "");
    // Full screen has its own bar along the bottom.
    let lift = if a.full { 80.0 * k } else { 12.0 * k };
    let w = (520.0 * k).min(width(&c) - 24.0 * k).round();
    let h = (86.0 * k).round();
    if w < 160.0 * k || height(&c) < h + lift + 8.0 * k {
        return;
    }
    let bar = rect(((c.left + c.right - w) / 2.0).round(), (c.bottom - lift - h).round(), w, h);
    if playing && a.drag == Drag::None && a.last_move.elapsed().as_secs_f32() > 2.5 {
        return;
    }
    a.gfx.round(bar, 10.0 * k, alpha(BLACK, 0.74));
    hit(a, bar, Cmd::Block, "");
    a.seek_bar = rect(bar.left + 16.0 * k, bar.top + 10.0 * k, w - 32.0 * k, 24.0 * k);
    slider(a, k, a.seek_bar, index as f32 / (count - 1).max(1) as f32, alpha(WHITE, 0.3));

    let y = bar.top + 40.0 * k;
    let b = 40.0 * k;
    let cx = ((bar.left + bar.right) / 2.0).round();
    button(a, k, rect(cx - 1.5 * b, y, b, b), 0xE892, Cmd::FrameBack, "Previous frame (, or Left while paused)", false, WHITE);
    button(a, k, rect(cx - 0.5 * b, y, b, b), if playing { 0xE769 } else { 0xE768 }, Cmd::PlayPause, "Play or pause (Space)", false, WHITE);
    button(a, k, rect(cx + 0.5 * b, y, b, b), 0xE893, Cmd::FrameFwd, "Next frame (. or Right while paused)", false, WHITE);

    let side = cx - 1.5 * b - bar.left - 20.0 * k;
    if side >= 56.0 * k {
        a.gfx.bold(&format!("{} / {count}", index + 1), rect(bar.left + 16.0 * k, y, side, b), 13.0 * k, WHITE, Align::Left);
    }
    if side >= 64.0 * k {
        let r = rect(bar.right - 60.0 * k, y, 48.0 * k, b);
        if hot(a, &r) {
            a.gfx.round(r, 4.0 * k, alpha(WHITE, 0.12));
        }
        a.gfx.text(&format!("{rate}×"), r, 13.0 * k, WHITE, Align::Center);
        hit(a, r, Cmd::Speed, "Playback speed");
    }
    if side >= 168.0 * k {
        let when = format!("{:.2} / {:.2} s", before as f64 / 1000.0, total as f64 / 1000.0);
        a.gfx.text(&when, rect(bar.right - 190.0 * k, y, 122.0 * k, b), 12.0 * k, alpha(WHITE, 0.7), Align::Right);
    }
}

unsafe fn video(a: &mut App, k: f32) {
    if let Some(msg) = a.video_error.clone() {
        return message(a, k, &msg);
    }
    let c = a.canvas;
    a.gfx.fill(c, BLACK);
    if !a.video.as_ref().is_some_and(|v| v.started()) {
        // The first frame read ahead stands where the player will draw.
        if let Some(p) = a.peek() {
            if a.bmp.is_none() {
                a.bmp = a.gfx.bitmap(&p.img.frames[0].px, p.img.w, p.img.h).ok().map(|b| (0, b));
            }
            if let Some(b) = a.bmp.as_ref().map(|b| b.1.clone()) {
                let fit = (width(&c) / p.w as f32).min(height(&c) / p.h as f32);
                let (dw, dh) = ((p.w as f32 * fit).round(), (p.h as f32 * fit).round());
                let r = rect(((c.left + c.right - dw) / 2.0).round(), ((c.top + c.bottom - dh) / 2.0).round(), dw, dh);
                a.image_rect = r;
                (a.fit, a.scale_now) = (fit, fit);
                a.gfx.dc.DrawBitmap(&b, Some(&r), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
            }
            return;
        }
    }
    let Some(v) = a.video.as_mut() else { return };
    let (vw, vh) = v.size();
    if vw == 0 || vh == 0 {
        a.gfx.text("Loading…", c, 14.0 * k, alpha(WHITE, 0.7), Align::Center);
    } else {
        a.fit = (width(&c) / vw as f32).min(height(&c) / vh as f32);
        let s = a.zoom.unwrap_or(a.fit);
        let (dw, dh) = ((vw as f32 * s).round().max(1.0), (vh as f32 * s).round().max(1.0));
        let max_x = ((dw - width(&c)) / 2.0).max(0.0);
        let max_y = ((dh - height(&c)) / 2.0).max(0.0);
        a.pan = (a.pan.0.clamp(-max_x, max_x), a.pan.1.clamp(-max_y, max_y));
        let r = rect(((c.left + c.right - dw) / 2.0 + a.pan.0).round(), ((c.top + c.bottom - dh) / 2.0 + a.pan.1).round(), dw, dh);
        a.image_rect = r;
        a.scale_now = s;
        // Only the visible part is scaled, so a deep zoom costs no extra memory.
        let (x0, y0) = (r.left.max(c.left), r.top.max(c.top));
        let (x1, y1) = (r.right.min(c.right), r.bottom.min(c.bottom));
        let seen = rect(x0, y0, x1 - x0, y1 - y0);
        let part = [(x0 - r.left) / dw, (y0 - r.top) / dh, (x1 - r.left) / dw, (y1 - r.top) / dh];
        if let Some((b, piece)) = v.picture(&a.gfx, (x1 - x0) as u32, (y1 - y0) as u32, part) {
            let piece = piece.as_ref().map(|r| r as *const _);
            a.gfx.dc.DrawBitmap(&b, Some(&seen), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, piece, None);
        }
    }
    let (pos, dur, playing) = (v.position(), v.duration(), v.playing());
    let cw = width(&c);
    if cw < 500.0 * k {
        a.overflow.extend([Cmd::Menu(Fly::Subs), Cmd::Speed, Cmd::Loop]);
    }
    hit(a, c, Cmd::PlayPause, "");
    // An open menu keeps the controls it hangs from.
    let controls = !(playing && a.last_move.elapsed().as_secs_f32() > 2.5 && a.drag == Drag::None && a.fly.is_none());
    if vw > 0 && vh > 0 {
        let r = a.image_rect;
        let (x0, y0) = (r.left.max(c.left), r.top.max(c.top));
        captions::overlay(a, k, rect(x0, y0, r.right.min(c.right) - x0, r.bottom.min(c.bottom) - y0), c, controls);
    }
    resumed(a, k);
    if !controls {
        return;
    }
    let h = 96.0 * k;
    a.gfx.fade(rect(c.left, c.bottom - h - 24.0 * k, width(&c), h + 24.0 * k), alpha(BLACK, 0.0), alpha(BLACK, 0.85));
    hit(a, rect(c.left, c.bottom - h, width(&c), h), Cmd::Block, "");

    let y = c.bottom - 84.0 * k;
    a.gfx.text(&time_text(pos), rect(c.left + 16.0 * k, y, 60.0 * k, 24.0 * k), 12.0 * k, WHITE, Align::Left);
    a.gfx.text(&time_text(dur), rect(c.right - 76.0 * k, y, 60.0 * k, 24.0 * k), 12.0 * k, WHITE, Align::Right);
    a.seek_bar = rect(c.left + 80.0 * k, y, (width(&c) - 160.0 * k).max(1.0), 24.0 * k);
    let t = if dur > 0.0 { (pos / dur) as f32 } else { 0.0 };
    slider(a, k, a.seek_bar, t, alpha(WHITE, 0.3));

    let y = c.bottom - 50.0 * k;
    let b = 40.0 * k;
    let cx = ((c.left + c.right) / 2.0).round();
    let play = if playing { 0xE769 } else { 0xE768 };
    button(a, k, rect(cx - b / 2.0, y, b, b), play, Cmd::PlayPause, "Play or pause (Space)", false, WHITE);
    let skips = if cw >= 300.0 * k { 2 } else { 0 };
    let (back, ahead) = if a.full { ("Jump back (Left arrow or J)", "Jump forward (Right arrow or L)") } else { ("Jump back (J)", "Jump forward (L)") };
    for (dx, label, cmd, tip) in [(-1.5_f32, format!("−{}", a.step), Cmd::Back, back), (0.5, format!("+{}", a.step), Cmd::Fwd, ahead)].into_iter().take(skips) {
        let r = rect(cx + dx * b, y, b, b);
        if hot(a, &r) {
            a.gfx.round(r, 4.0 * k, alpha(WHITE, 0.12));
        }
        a.gfx.bold(&label, r, 13.0 * k, WHITE, Align::Center);
        hit(a, r, cmd, tip);
    }
    let narrow = width(&c) < 640.0 * k;
    let mute = if a.muted || a.volume == 0.0 { 0xE74F } else { 0xE767 };
    button(a, k, rect(c.left + 12.0 * k, y, b, b), mute, Cmd::Mute, "Mute (M)", false, WHITE);
    if !narrow {
        a.volume_bar = rect(c.left + 60.0 * k, y + 8.0 * k, 96.0 * k, 24.0 * k);
        let vol = if a.muted { 0.0 } else { a.volume as f32 };
        slider(a, k, a.volume_bar, vol, alpha(WHITE, 0.3));
        button(a, k, rect(cx - 2.5 * b, y, b, b), 0xE892, Cmd::FrameBack, "Previous frame (,)", false, WHITE);
        button(a, k, rect(cx + 1.5 * b, y, b, b), 0xE893, Cmd::FrameFwd, "Next frame (.)", false, WHITE);
    }
    // In a window the status bar below already has full screen and zoom. Full screen has no
    // bars, so only there are they offered here.
    let mut x = c.right - 12.0 * k - b;
    if a.full {
        button(a, k, rect(x, y, b, b), 0xE73F, Cmd::Full, "Exit full screen (Esc)", false, WHITE);
        x -= b;
    }
    if cw < 500.0 * k {
        return;
    }
    button(a, k, rect(x, y, b, b), 0xE8EE, Cmd::Loop, "Repeat (R with Ctrl)", a.looping, WHITE);
    x -= 52.0 * k;
    let r = rect(x, y, 52.0 * k, b);
    if hot(a, &r) {
        a.gfx.round(r, 4.0 * k, alpha(WHITE, 0.12));
    }
    a.gfx.text(&format!("{}×", a.rate), r, 13.0 * k, WHITE, Align::Center);
    hit(a, r, Cmd::Speed, "Playback speed");
    x -= b;
    button(a, k, rect(x, y, b, b), 0xE7F0, Cmd::Menu(Fly::Subs), "Subtitles (C)", a.track.is_some(), WHITE);
    // Zoom is offered where it fits without crowding the play controls.
    if a.full && cw >= 840.0 * k {
        x -= b;
        button(a, k, rect(x, y, b, b), 0xE8A3, Cmd::ZoomIn, "Zoom in (+)", false, WHITE);
        x -= 52.0 * k;
        let r = rect(x, y, 52.0 * k, b);
        if hot(a, &r) {
            a.gfx.round(r, 4.0 * k, alpha(WHITE, 0.12));
        }
        a.gfx.text(&format!("{:.0}%", a.scale_now * 100.0), r, 13.0 * k, WHITE, Align::Center);
        hit(a, r, Cmd::Fit, "Zoom to fit (0)");
        x -= b;
        button(a, k, rect(x, y, b, b), 0xE71F, Cmd::ZoomOut, "Zoom out (-)", false, WHITE);
    }
}

unsafe fn filmstrip(a: &mut App, k: f32, area: Rect) {
    a.gfx.fill(area, a.theme.bar);
    a.gfx.fill(rect(area.left, area.top, width(&area), 1.0), a.theme.stroke);
    let cell = (68.0 * k).round();
    let n = a.files.len();
    let visible = (width(&area) / cell).ceil() as usize + 1;
    // Keep the current item centred, without leaving gaps at either end.
    let total = cell * n as f32;
    let offset = if total <= width(&area) {
        -((width(&area) - total) / 2.0)
    } else {
        (a.index as f32 * cell + cell / 2.0 - width(&area) / 2.0).clamp(0.0, total - width(&area))
    };
    let first = (offset / cell).floor().max(0.0) as usize;
    let last = (first + visible).min(n);
    let mut want = Vec::new();
    for i in first..last {
        let x = (area.left + i as f32 * cell - offset).round();
        let r = rect(x + 4.0 * k, area.top + 10.0 * k, cell - 8.0 * k, cell - 8.0 * k);
        let path = a.files[i].clone();
        a.gfx.round(r, 4.0 * k, a.theme.surface);
        match a.thumbs.get(&path) {
            Some(Some(b)) => {
                let size = b.GetPixelSize();
                let (tw, th) = (size.width as f32, size.height as f32);
                let s = (width(&r) / tw).min(height(&r) / th);
                let d = rect(((r.left + r.right - tw * s) / 2.0).round(), ((r.top + r.bottom - th * s) / 2.0).round(), tw * s, th * s);
                a.gfx.dc.DrawBitmap(b, Some(&d), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
            }
            Some(None) => a.gfx.icon(0xE91B, r, 18.0 * k, a.theme.text3),
            None => want.push(path.clone()),
        }
        if decode::is_video(&path) {
            a.gfx.circle(r.left + 12.0 * k, r.bottom - 12.0 * k, 9.0 * k, alpha(BLACK, 0.65));
            a.gfx.icon(0xE768, rect(r.left + 3.0 * k, r.bottom - 21.0 * k, 18.0 * k, 18.0 * k), 9.0 * k, WHITE);
        }
        if i == a.index {
            a.gfx.border(r, 4.0 * k, a.theme.accent, (2.0 * k).round());
        } else if hot(a, &r) {
            a.gfx.round(r, 4.0 * k, a.theme.hover);
        }
        hit(a, r, Cmd::Item(i), "");
    }
    if !want.is_empty() {
        a.loader.want_thumbs(want);
    }
}

unsafe fn info_panel(a: &mut App, k: f32, r: Rect) {
    a.gfx.fill(r, a.theme.bar);
    a.gfx.fill(rect(r.left, r.top, 1.0, height(&r)), a.theme.stroke);
    hit(a, r, Cmd::Block, "");
    let x = r.left + 20.0 * k;
    let w = width(&r) - 40.0 * k;
    a.gfx.bold("Info", rect(x, r.top + 10.0 * k, w, 30.0 * k), 18.0 * k, a.theme.text, Align::Left);
    button(a, k, rect(r.right - 44.0 * k, r.top + 9.0 * k, 32.0 * k, 32.0 * k), 0xE8BB, Cmd::Info, "Close", false, a.theme.text);
    let view = rect(r.left + 1.0, r.top + 48.0 * k, width(&r) - 1.0, (height(&r) - 48.0 * k).max(1.0));
    let content = a.meta.len() as f32 * 48.0 * k + if a.private { 46.0 } else { 92.0 } * k;
    let mark = begin_scroll(a, view, content);
    let mut y = view.top + 6.0 * k - mark.0;
    for (label, value) in a.meta.clone() {
        a.gfx.text(&label, rect(x, y, w, 18.0 * k), 12.0 * k, a.theme.text3, Align::Left);
        a.gfx.text(&value, rect(x, y + 18.0 * k, w, 22.0 * k), 14.0 * k, a.theme.text, Align::Left);
        y += 48.0 * k;
    }
    let half = (w - 8.0 * k) / 2.0;
    // Under privacy only what keeps the file where it is remains.
    if a.private {
        pill(a, k, rect(x, y + 6.0 * k, w, 32.0 * k), "Rename", Cmd::Rename, false);
    } else {
        pill(a, k, rect(x, y + 6.0 * k, half, 32.0 * k), "Rename", Cmd::Rename, false);
        pill(a, k, rect(x + half + 8.0 * k, y + 6.0 * k, half, 32.0 * k), "Copy path", Cmd::CopyPath, false);
        pill(a, k, rect(x, y + 46.0 * k, w, 32.0 * k), "Show in File Explorer", Cmd::Reveal, false);
    }
    end_scroll(a, k, view, content, mark);
}

unsafe fn banner(a: &mut App, k: f32) {
    if !a.banner || a.full || a.settings || a.about || a.welcome {
        return;
    }
    let c = a.canvas;
    let w = (width(&c) - 32.0 * k).min(680.0 * k);
    if w < 270.0 * k {
        return;
    }
    let narrow = w < 560.0 * k;
    let r = rect(((c.left + c.right - w) / 2.0).round(), c.top + 12.0 * k, w, if narrow { 92.0 * k } else { 56.0 * k });
    let by = if narrow { r.top + 48.0 * k } else { r.top + 12.0 * k };
    a.gfx.round(r, 8.0 * k, a.theme.surface);
    a.gfx.border(r, 8.0 * k, a.theme.stroke, 1.0);
    hit(a, r, Cmd::Block, "");
    a.gfx.text("Open your photos and videos with Negah?", rect(r.left + 16.0 * k, r.top, if narrow { w - 32.0 * k } else { w - 270.0 * k }, if narrow { 48.0 * k } else { height(&r) }), 14.0 * k, a.theme.text, Align::Left);
    pill(a, k, rect(r.right - 244.0 * k, by, 130.0 * k, 32.0 * k), "Set as default", Cmd::SetDefault, true);
    pill(a, k, rect(r.right - 106.0 * k, by, 94.0 * k, 32.0 * k), "Not now", Cmd::DismissBanner, false);
}

/// The About card: what this is, whether it is up to date, where it lives and how to
/// support it.
unsafe fn about(a: &mut App, k: f32, w: f32, h: f32) {
    let top = if a.full { 0.0 } else { (TITLE_H * k).round() };
    let all = rect(0.0, top, w, h - top);
    a.gfx.fill(all, alpha(BLACK, 0.5));
    hit(a, all, Cmd::About, "");
    let content = 444.0 * k;
    let (mw, mh) = ((400.0 * k).min(w - 24.0 * k).round(), (content + 2.0).min(h - top - 20.0 * k).ceil());
    let r = rect(((w - mw) / 2.0).round(), (top + (h - top - mh) / 2.0).round(), mw, mh);
    a.gfx.round(r, 8.0 * k, a.theme.bar);
    a.gfx.border(r, 8.0 * k, a.theme.stroke, 1.0);
    hit(a, r, Cmd::Block, "");

    // Inside the border, so a card that fits whole shows no scroll bar.
    let view = rect(r.left + 1.0, r.top + 1.0, mw - 2.0, (mh - 2.0).max(1.0));
    let behind = std::mem::replace(&mut a.panel_scroll, a.about_scroll);
    let mark = begin_scroll(a, view, content);
    let (x, iw) = (r.left + 22.0 * k, mw - 44.0 * k);
    let mut y = r.top + 22.0 * k - mark.0;
    if a.logo.is_none() {
        a.logo = logo(&a.gfx);
    }
    if let Some(icon) = &a.logo {
        let to = rect(((r.left + r.right) / 2.0 - 36.0 * k).round(), y.round(), (72.0 * k).round(), (72.0 * k).round());
        a.gfx.dc.DrawBitmap(icon, Some(&to), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
    }
    y += 80.0 * k;
    a.gfx.bold("Negah \u{b7} \u{646}\u{6af}\u{627}\u{647}", rect(x, y, iw, 30.0 * k), 22.0 * k, a.theme.text, Align::Center);
    y += 30.0 * k;
    let version = format!("Version {}  \u{b7}  MIT licence", env!("CARGO_PKG_VERSION"));
    a.gfx.text(&version, rect(x, y, iw, 18.0 * k), 12.0 * k, a.theme.text3, Align::Center);
    y += 22.0 * k;
    a.gfx.text("A private photo and video viewer, written in Rust.", rect(x, y, iw, 18.0 * k), 12.0 * k, a.theme.text2, Align::Center);
    y += 18.0 * k;
    a.gfx.text("The name is Persian for \u{201c}a look\u{201d}.", rect(x, y, iw, 18.0 * k), 12.0 * k, a.theme.text2, Align::Center);
    y += 32.0 * k;

    let (head, note, action): (String, String, Option<(&str, Cmd, bool)>) = if a.private {
        ("Updates".into(), "Off while Maximum privacy is on.".into(), None)
    } else {
        match &a.update {
            Check::Idle => ("Updates".into(), "Goes online only when you ask.".into(), Some(("Check for updates", Cmd::CheckUpdate, true))),
            Check::Busy => ("Checking GitHub\u{2026}".into(), "One request, nothing about you.".into(), None),
            Check::Current => ("You're up to date".into(), "This is the newest release.".into(), Some(("Check again", Cmd::CheckUpdate, false))),
            Check::Newer(v) => (format!("Version {v} is available"), "Download and install it now?".into(), Some(("Update now", Cmd::InstallUpdate, true))),
            Check::Downloading(v) => {
                let percent = update::PERCENT.load(std::sync::atomic::Ordering::Relaxed);
                (format!("Downloading {v}\u{2026}"), format!("{percent}%  \u{b7}  verified before it is installed"), None)
            }
            Check::Installed(v) => (format!("Version {v} is installed"), "Restart Negah to use it.".into(), Some(("Restart", Cmd::Restart, true))),
            Check::NotInstalled(why) => ("Not updated".into(), (*why).into(), Some(("Download", Cmd::Link(Link::Releases), true))),
            Check::Failed => ("Could not check".into(), "GitHub did not answer.".into(), Some(("Try again", Cmd::CheckUpdate, false))),
        }
    };
    let card = rect(x, y, iw, 62.0 * k);
    a.gfx.round(card, 8.0 * k, a.theme.surface);
    a.gfx.border(card, 8.0 * k, a.theme.stroke, 1.0);
    let bw = action.map_or(0.0, |(label, _, _)| a.gfx.measure(label, 14.0 * k, false) + 28.0 * k);
    let tw = iw - bw - 32.0 * k;
    a.gfx.bold(&head, rect(card.left + 14.0 * k, card.top + 10.0 * k, tw, 22.0 * k), 14.0 * k, a.theme.text, Align::Left);
    a.gfx.text(&note, rect(card.left + 14.0 * k, card.top + 32.0 * k, tw, 20.0 * k), 12.0 * k, a.theme.text2, Align::Left);
    if matches!(a.update, Check::Downloading(_)) && !a.private {
        let done = update::PERCENT.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.0;
        a.gfx.round(rect(card.left + 14.0 * k, card.bottom - 7.0 * k, (iw - 28.0 * k) * done, 3.0 * k), 1.5 * k, a.theme.accent);
    }
    if let Some((label, cmd, primary)) = action {
        pill(a, k, rect(card.right - bw - 12.0 * k, card.top + 15.0 * k, bw, 32.0 * k), label, cmd, primary);
    }
    y += 72.0 * k;

    let third = ((iw - 16.0 * k) / 3.0).floor();
    for (i, (label, to)) in [("Source code", Link::Source), ("Releases", Link::Releases), ("Report a bug", Link::Issues)].into_iter().enumerate() {
        pill(a, k, rect(x + i as f32 * (third + 8.0 * k), y, third, 32.0 * k), label, Cmd::Link(to), false);
    }
    y += 44.0 * k;
    donate_card(a, k, rect(x, y, iw, 78.0 * k));
    y += 88.0 * k;
    let by = rect(x, y, iw, 22.0 * k);
    let ink = if hot(a, &by) { a.theme.text } else { a.theme.text3 };
    a.gfx.text("Made by The Evilenor  \u{b7}  the-evilenor.vercel.app", by, 12.0 * k, ink, Align::Center);
    hit(a, by, Cmd::Link(Link::Website), "");
    end_scroll(a, k, view, content, mark);
    a.about_scroll = std::mem::replace(&mut a.panel_scroll, behind);
    // Outside the scrolled area, so it stays put.
    button(a, k, rect(r.right - 42.0 * k, r.top + 10.0 * k, 32.0 * k, 32.0 * k), 0xE8BB, Cmd::About, "Close", false, a.theme.text);
}

/// The pink support card: a beating heart, why, and where it goes.
unsafe fn donate_card(a: &mut App, k: f32, c: Rect) {
    let lit = hot(a, &c);
    a.gfx.blend(c, 8.0 * k, alpha(PINK, if lit { 0.36 } else { 0.24 }), alpha(PINK_DEEP, if lit { 0.16 } else { 0.07 }));
    a.gfx.border(c, 8.0 * k, alpha(PINK, if lit { 0.9 } else { 0.5 }), 1.0);
    let mid = (c.top + c.bottom) / 2.0;
    let size = 27.0 * k * a.pulse();
    a.gfx.heart(c.left + 32.0 * k, mid, size, 0.9);
    let go = rect(c.right - 90.0 * k, mid - 16.0 * k, 76.0 * k, 32.0 * k);
    let tw = go.left - c.left - 68.0 * k;
    a.gfx.bold("Support Negah", rect(c.left + 60.0 * k, c.top + 10.0 * k, tw, 22.0 * k), 15.0 * k, a.theme.text, Align::Left);
    a.gfx.text("Free and open source.", rect(c.left + 60.0 * k, c.top + 34.0 * k, tw, 18.0 * k), 12.0 * k, a.theme.text2, Align::Left);
    a.gfx.text("Crypto or any currency.", rect(c.left + 60.0 * k, c.top + 51.0 * k, tw, 18.0 * k), 12.0 * k, a.theme.text2, Align::Left);
    a.gfx.round(go, 16.0 * k, PINK);
    a.gfx.bold("Donate", go, 14.0 * k, WHITE, Align::Center);
    hit(a, c, Cmd::Support, "");
}

/// The app icon as the premultiplied pixels Direct2D draws.
pub(crate) unsafe fn logo(g: &Gfx) -> Option<ID2D1Bitmap1> {
    let img = image::load_from_memory(include_bytes!("../assets/negah.png")).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    let mut px = img.into_raw();
    for p in px.chunks_exact_mut(4) {
        let alpha = p[3] as u32;
        let mul = |c: u8| ((c as u32 * alpha + 127) / 255) as u8;
        let (red, green, blue) = (p[0], p[1], p[2]);
        p[..3].copy_from_slice(&[mul(blue), mul(green), mul(red)]);
    }
    g.bitmap(&px, w, h).ok()
}

unsafe fn rename_box(a: &mut App, k: f32, w: f32, h: f32) {
    let all = rect(0.0, 0.0, w, h);
    a.gfx.fill(all, alpha(BLACK, 0.45));
    hit(a, all, Cmd::Block, "");
    let bw = (420.0 * k).min(w - 24.0 * k);
    let iw = bw - 40.0 * k;
    let r = rect(((w - bw) / 2.0).round(), ((h - 128.0 * k) / 2.0).round(), bw, 128.0 * k);
    a.gfx.round(r, 8.0 * k, a.theme.bar);
    a.gfx.bold("Rename", rect(r.left + 20.0 * k, r.top + 12.0 * k, iw, 26.0 * k), 16.0 * k, a.theme.text, Align::Left);
    let field = rect(r.left + 20.0 * k, r.top + 46.0 * k, iw, 32.0 * k);
    if let Some(f) = a.rename.clone() {
        field_box(a, k, field, &f, true);
    }
    a.gfx.text("Enter to save, Esc to cancel", rect(r.left + 20.0 * k, r.top + 90.0 * k, iw, 24.0 * k), 12.0 * k, a.theme.text3, Align::Left);
}

/// A text box. Long text scrolls so the caret stays in view.
pub unsafe fn field_box(a: &App, k: f32, r: Rect, f: &crate::field::Field, focused: bool) {
    a.gfx.round(r, 4.0 * k, a.theme.surface);
    a.gfx.border(r, 4.0 * k, a.theme.stroke, 1.0);
    if focused {
        a.gfx.fill(rect(r.left, r.bottom - 2.0 * k, width(&r), 2.0 * k), a.theme.accent);
    }
    let inner = rect(r.left + 10.0 * k, r.top, width(&r) - 20.0 * k, height(&r));
    let caret = a.gfx.caret_x(&f.text, 14.0 * k, f.before_caret().encode_utf16().count());
    let left = inner.left - (caret - width(&inner)).max(0.0);
    a.gfx.dc.PushAxisAlignedClip(&inner, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
    if focused && f.all && !f.text.is_empty() {
        let wide = a.gfx.measure(&f.text, 14.0 * k, false);
        a.gfx.fill(rect(left, r.top + 6.0 * k, wide, height(&r) - 12.0 * k), alpha(a.theme.accent, 0.45));
    }
    a.gfx.text(&f.text, rect(left, r.top, 4000.0 * k, height(&r)), 14.0 * k, a.theme.text, Align::Left);
    a.gfx.dc.PopAxisAlignedClip();
    if focused && !f.all {
        a.gfx.fill(rect((left + caret).min(inner.right), r.top + 7.0 * k, 1.0_f32.max(k.floor()), height(&r) - 14.0 * k), a.theme.text);
    }
}

unsafe fn toast(a: &mut App, k: f32) {
    let Some((msg, _)) = a.toast.clone() else { return };
    let c = a.canvas;
    let w = (a.gfx.measure(&msg, 14.0 * k, false) + 32.0 * k).min(width(&c) - 16.0 * k);
    let r = rect(((c.left + c.right - w) / 2.0).round(), (c.bottom - 150.0 * k).max(c.top + 8.0 * k), w, 36.0 * k);
    a.gfx.round(r, 6.0 * k, alpha(BLACK, 0.85));
    a.gfx.text(&msg, r, 14.0 * k, WHITE, Align::Center);
}

unsafe fn tooltip(a: &mut App, k: f32, w: f32, h: f32) {
    if a.drag != Drag::None {
        return;
    }
    let Some((r, tip)) = a.hits.iter().rev().find(|x| hot(a, &x.r)).map(|x| (x.r, x.tip)) else { return };
    if tip.is_empty() {
        return;
    }
    let tw = a.gfx.measure(tip, 12.0 * k, false) + 20.0 * k;
    let x = ((r.left + r.right - tw) / 2.0).clamp(4.0, (w - tw - 4.0).max(4.0)).round();
    let y = if r.bottom + 36.0 * k < h && r.top < h / 2.0 { r.bottom + 4.0 * k } else { r.top - 32.0 * k };
    let t = rect(x, y.round(), tw, 28.0 * k);
    a.gfx.round(t, 4.0 * k, a.theme.surface);
    a.gfx.border(t, 4.0 * k, a.theme.stroke, 1.0);
    a.gfx.text(tip, t, 12.0 * k, a.theme.text, Align::Center);
}
