//! Photos-style chrome. Every bar measures its room first: what does not fit moves
//! into the "…" menu, and panels and menus scroll instead of spilling out.
use crate::{app::*, decode, draw::*, privacy, editor::*, gfx::*, theme::*};
use windows::Win32::{Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED, UI::WindowsAndMessaging::IsZoomed};

/// Glyph, label, shortcut and tooltip of a command that can sit in a bar or a menu.
fn describe(c: Cmd) -> (u16, &'static str, &'static str, &'static str) {
    match c {
        Cmd::Edit => (0xE70F, "Edit", "E", "Edit picture (E)"),
        Cmd::Rotate => (0xE7AD, "Rotate", "R", "Rotate (R)"),
        Cmd::Delete => (0xE74D, "Delete", "Del", "Delete (Del)"),
        Cmd::Print => (0xE749, "Print", "Ctrl+P", "Print (Ctrl+P)"),
        Cmd::Share => (0xE72D, "Share", "", "Share"),
        Cmd::ScanText => (1, "Copy text from picture", "", "Copy the text in this picture"),
        Cmd::Slideshow => (0xE786, "Slideshow", "F5", "Slideshow (F5)"),
        Cmd::Fit => (0xE9A6, "Fit to window", "0", "Fit to window (0)"),
        Cmd::Speed => (0xEC57, "Change playback speed", "", "Playback speed"),
        Cmd::Loop => (0xE8EE, "Repeat", "", "Repeat"),
        Cmd::Menu(Fly::Subs) => (0xE7F0, "Subtitles", "C", "Subtitles (C)"),
        _ => (0, "", "", ""),
    }
}

pub unsafe fn title_bar(a: &mut App, k: f32, w: f32) {
    let h = (TITLE_H * k).round();
    a.gfx.fill(rect(0.0, 0.0, w, h), a.theme.bar);
    a.gfx.fill(rect(0.0, h - 1.0, w, 1.0), a.theme.stroke);

    let cw = (CAPTION_W * k).round();
    let zoomed = IsZoomed(a.hwnd).as_bool();
    for (i, glyph, cmd) in [(3.0, 0xE921_u16, Cmd::Minimize), (2.0, if zoomed { 0xE923 } else { 0xE922 }, Cmd::Maximize), (1.0, 0xE8BB, Cmd::Close)] {
        let r = rect(w - cw * i, 0.0, cw, h - 1.0);
        let over = hot(a, &r);
        if over {
            a.gfx.fill(r, if cmd == Cmd::Close { CLOSE_RED } else { a.theme.hover });
        }
        a.gfx.icon(glyph, r, 10.0 * k, if over && cmd == Cmd::Close { WHITE } else { a.theme.text });
        hit(a, r, cmd, "");
    }
    let right = w - cw * 3.0;
    if a.editor.is_some() {
        return edit_bar(a, k, w, h, right);
    }
    let right = support_heart(a, k, h, right);

    let video = a.clip;
    let has = !a.files.is_empty();
    let still = !video && a.image().is_some_and(|i| !i.animated());
    let b = (36.0 * k).round();
    let step = b + (4.0 * k).round();
    let wide_edit = (80.0 * k).round();
    let y = ((h - b) / 2.0).round();

    let mut shown: Vec<Cmd> = Vec::new();
    if has {
        if still {
            shown.push(Cmd::Edit);
        }
        if !video {
            shown.push(Cmd::Rotate);
        }
        shown.push(Cmd::Delete);
        if !video {
            shown.push(Cmd::Print);
        }
        shown.push(Cmd::Share);
    }
    let private = a.private;
    shown.retain(|c| !(private && privacy::blocks(*c)));
    // The file name keeps this much room; buttons give way to it, least used first.
    let room = right - 170.0 * k - 6.0 * k - step * if private { 2.0 } else { 1.0 };
    let mut label = true;
    for victim in [Some(Cmd::Print), Some(Cmd::Share), None, Some(Cmd::Rotate), Some(Cmd::Edit), Some(Cmd::Delete)] {
        let need: f32 = shown.iter().map(|c| if *c == Cmd::Edit && label { wide_edit } else { step }).sum();
        if need <= room {
            break;
        }
        match victim {
            None => label = false,
            Some(c) => {
                if let Some(i) = shown.iter().position(|x| *x == c) {
                    shown.remove(i);
                    a.overflow.push(c);
                }
            }
        }
    }

    let mut x = (6.0 * k).round();
    for c in shown {
        let (glyph, _, _, tip) = describe(c);
        if c == Cmd::Edit && label {
            let r = rect(x, y, wide_edit - (4.0 * k).round(), b);
            if hot(a, &r) {
                a.gfx.round(r, 4.0 * k, a.theme.hover);
            }
            a.gfx.icon(glyph, rect(x + 8.0 * k, y, 20.0 * k, b), 16.0 * k, a.theme.text);
            a.gfx.text("Edit", rect(x + 36.0 * k, y, 36.0 * k, b), 14.0 * k, a.theme.text, Align::Left);
            hit(a, r, c, tip);
            x += wide_edit;
        } else {
            button(a, k, rect(x, y, b, b), glyph, c, tip, false, a.theme.text);
            x += step;
        }
    }
    if !has {
        button(a, k, rect(x, y, b, b), 0xE8E5, Cmd::Open, "Open (Ctrl+O)", false, a.theme.text);
        x += step;
    }
    let on = a.fly == Some(Fly::More) && a.fly_at.is_none();
    button(a, k, rect(x, y, b, b), 0xE712, Cmd::Menu(Fly::More), "See more", on, a.theme.text);
    x += step;
    if private {
        button(a, k, rect(x, y, b, b), 0xE72E, Cmd::Settings, "Maximum privacy is on", false, a.theme.accent);
        x += step;
    }
    title(a, k, w, h, x, right);
}

/// The way to support the project, beside the window buttons: a heart that beats when
/// pointed at. Returns where the room left of it ends.
unsafe fn support_heart(a: &mut App, k: f32, h: f32, right: f32) -> f32 {
    let side = (36.0 * k).round();
    let r = rect((right - side - 6.0 * k).round(), ((h - side) / 2.0).round(), side, side);
    let over = hot(a, &r);
    if over {
        a.gfx.round(r, side / 2.0, alpha(PINK, 0.16));
    }
    let size = 19.0 * k * a.pulse();
    a.gfx.heart((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, size, if over { 1.0 } else { 0.0 });
    hit(a, r, Cmd::Support, "Support Negah");
    r.left - 2.0 * k
}

/// File name and position: centred on the window, pushed aside only when buttons need the room.
unsafe fn title(a: &mut App, k: f32, w: f32, h: f32, from: f32, to: f32) {
    let Some(name) = a.path().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()) else {
        a.gfx.text("Negah", rect(from, 0.0, (to - from).max(0.0), h), 13.0 * k, a.theme.text, Align::Center);
        return;
    };
    let (from, to) = (from + 8.0 * k, to - 8.0 * k);
    let free = to - from;
    if free < 48.0 * k {
        return;
    }
    let count = format!("{} of {}", a.index + 1, a.files.len());
    let mut count_w = a.gfx.measure(&count, 12.0 * k, false) + 12.0 * k;
    if free < count_w + 80.0 * k {
        count_w = 0.0;
    }
    let name_w = (a.gfx.measure(&name, 13.0 * k, false) + 2.0).min(free - count_w);
    let total = name_w + count_w;
    let start = ((w - total) / 2.0).min(to - total).max(from).round();
    a.gfx.text(&name, rect(start, 0.0, name_w, h), 13.0 * k, a.theme.text, Align::Left);
    if count_w > 0.0 {
        a.gfx.text(&count, rect(start + name_w + 12.0 * k, 0.0, count_w, h), 12.0 * k, a.theme.text3, Align::Left);
    }
}

unsafe fn edit_bar(a: &mut App, k: f32, w: f32, h: f32, right: f32) {
    let b = (36.0 * k).round();
    let step = b + (4.0 * k).round();
    let y = ((h - b) / 2.0).round();
    let (undo, redo) = a.editor.as_ref().map_or((false, false), |e| (e.can_undo(), e.can_redo()));
    let dim = a.theme.text3;
    let full = a.theme.text;
    let mut x = (6.0 * k).round();
    button(a, k, rect(x, y, b, b), 0xE72B, Cmd::EditClose, "Discard and go back (Esc)", false, full);
    x += step;
    button(a, k, rect(x, y, b, b), 0xE7B3, Cmd::Compare, "Hold to see the original", false, full);
    x += step;
    button(a, k, rect(x, y, b, b), 0xE7A7, Cmd::Undo, "Undo (Ctrl+Z)", false, if undo { full } else { dim });
    x += step;
    button(a, k, rect(x, y, b, b), 0xE7A6, Cmd::Redo, "Redo (Ctrl+Y)", false, if redo { full } else { dim });
    x += step;
    if w >= 720.0 * k {
        pill(a, k, rect(x, y + 2.0 * k, 68.0 * k, b - 4.0 * k), "Revert", Cmd::EditReset, false);
        x += 72.0 * k;
    } else {
        button(a, k, rect(x, y, b, b), 0xE72C, Cmd::EditReset, "Revert to the original", false, full);
        x += step;
    }
    let narrow = w < 640.0 * k;
    let save = (if narrow { 68.0 * k } else { 100.0 * k }).round();
    let label = if narrow { "Save" } else { "Save copy" };
    pill(a, k, rect(right - save - 8.0 * k, y + 2.0 * k, save, b - 4.0 * k), label, Cmd::EditSave, true);
    title(a, k, w, h, x, right - save - 8.0 * k);
}

/// Starts a scrollable area. Returns the offset and where its hit boxes begin.
pub unsafe fn begin_scroll(a: &mut App, view: Rect, content: f32) -> (f32, usize, usize) {
    a.panel_box = view;
    a.panel_scroll = a.panel_scroll.min(content - height(&view)).max(0.0).round();
    a.gfx.dc.PushAxisAlignedClip(&view, D2D1_ANTIALIAS_MODE_ALIASED);
    (a.panel_scroll, a.hits.len(), a.sliders.len())
}

/// Ends it: nothing scrolled out of sight stays clickable.
pub unsafe fn end_scroll(a: &mut App, k: f32, view: Rect, content: f32, mark: (f32, usize, usize)) {
    a.gfx.dc.PopAxisAlignedClip();
    let mut hits = a.hits.split_off(mark.1);
    hits.retain_mut(|h| {
        h.r.top = h.r.top.max(view.top);
        h.r.bottom = h.r.bottom.min(view.bottom);
        h.r.bottom > h.r.top
    });
    a.hits.append(&mut hits);
    let mut sliders = a.sliders.split_off(mark.2);
    sliders.retain(|(r, _)| contains(&view, r.left, (r.top + r.bottom) / 2.0));
    a.sliders.append(&mut sliders);
    thumb(a, k, view, content, mark.0);
}

unsafe fn thumb(a: &mut App, k: f32, view: Rect, content: f32, scroll: f32) {
    let v = height(&view);
    if content > v {
        let len = (v * v / content).max(24.0 * k);
        let at = view.top + (v - len) * scroll / (content - v);
        a.gfx.round(rect(view.right - 5.0 * k, at, 3.0 * k, len), 1.5 * k, a.theme.text3);
    }
}

unsafe fn labelled_slider(a: &mut App, k: f32, r: Rect, index: usize, label: &str, value: f32, t: f32) {
    a.gfx.text(label, rect(r.left, r.top, width(&r), 18.0 * k), 12.0 * k, a.theme.text, Align::Left);
    let shown = if index == STRAIGHTEN { format!("{value:.1}°") } else { format!("{:.0}", value * 100.0) };
    let reset = rect(r.right - 48.0 * k, r.top, 48.0 * k, 18.0 * k);
    a.gfx.text(&shown, reset, 12.0 * k, if value == 0.0 { a.theme.text3 } else { a.theme.accent }, Align::Right);
    hit(a, reset, Cmd::ResetSlider(index), "Reset");
    let track = rect(r.left + 7.0 * k, r.top + 18.0 * k, width(&r) - 14.0 * k, r.bottom - r.top - 20.0 * k);
    slider(a, k, track, t, a.theme.stroke);
    a.sliders.push((track, index));
}

pub unsafe fn edit_panel(a: &mut App, k: f32, r: Rect) {
    let Some((tab, look, aspect)) = a.editor.as_ref().map(|e| (e.tab, e.look, e.aspect)) else { return };
    a.gfx.fill(r, a.theme.bar);
    a.gfx.fill(rect(r.left, r.top, 1.0, height(&r)), a.theme.stroke);
    hit(a, r, Cmd::Block, "");

    let tall = height(&r) >= 440.0 * k;
    let th = (if tall { 68.0 * k } else { 44.0 * k }).round();
    let tw = ((width(&r) - 16.0 * k) / 5.0).floor();
    for (i, (glyph, label)) in [(0xE7A8_u16, "Crop"), (0xE706, "Adjust"), (0xE771, "Filter"), (0xE75C, "Retouch"), (0xE76D, "Draw")].into_iter().enumerate() {
        let c = rect(r.left + 8.0 * k + i as f32 * tw, r.top + 4.0 * k, tw, th - 8.0 * k);
        if hot(a, &c) {
            a.gfx.round(c, 4.0 * k, a.theme.hover);
        }
        if tall {
            a.gfx.icon(glyph, rect(c.left, c.top + 6.0 * k, tw, 22.0 * k), 18.0 * k, a.theme.text);
            a.gfx.text(label, rect(c.left, c.top + 30.0 * k, tw, 20.0 * k), 12.0 * k, a.theme.text, Align::Center);
        } else {
            a.gfx.text(label, c, 12.0 * k, a.theme.text, Align::Center);
        }
        if i == tab {
            let mid = ((c.left + c.right) / 2.0).round();
            a.gfx.round(rect(mid - 10.0 * k, r.top + th - 4.0 * k, 20.0 * k, 3.0 * k), 1.5 * k, a.theme.accent);
        }
        hit(a, c, Cmd::EditTab(i), "");
    }
    a.gfx.fill(rect(r.left, r.top + th, width(&r), 1.0), a.theme.stroke);

    let view = rect(r.left + 1.0, r.top + th + 1.0, width(&r) - 1.0, (r.bottom - r.top - th - 1.0).max(1.0));
    let x = r.left + 20.0 * k;
    let w = width(&r) - 40.0 * k;
    let row = ((height(&view) - 24.0 * k) / SLIDERS.len() as f32).clamp(42.0 * k, 52.0 * k);
    let ch = ((height(&view) - 24.0 * k) / 4.0).clamp(80.0 * k, 112.0 * k);
    let head = 28.0 * k;
    let content = match tab {
        0 => if height(&view) < 320.0 * k { 282.0 * k } else { 320.0 * k },
        1 => SLIDERS.len() as f32 * row + 2.0 * head + 64.0 * k,
        2 => 4.0 * ch + 76.0 * k,
        ERASE => 240.0 * k,
        _ => 240.0 * k,
    };
    let (brush, fade) = a.editor.as_ref().map_or((0.3, 0.0), |e| (e.brush, e.look.fade));
    let mark = begin_scroll(a, view, content);
    let mut y = view.top + 12.0 * k - mark.0;
    match tab {
        0 => {
            // Three columns in a short window, so "Apply crop" stays in view.
            let cols: usize = if height(&view) < 320.0 * k { 3 } else { 2 };
            let cw = (w - 8.0 * k * (cols - 1) as f32) / cols as f32;
            let half = (w - 8.0 * k) / 2.0;
            for (i, (label, _)) in ASPECTS.iter().enumerate() {
                let p = rect(x + (i % cols) as f32 * (cw + 8.0 * k), y + (i / cols) as f32 * 38.0 * k, cw, 32.0 * k);
                pill(a, k, p, label, Cmd::Aspect(i), aspect == i);
            }
            y += ((ASPECTS.len() + cols - 1) / cols) as f32 * 38.0 * k + 10.0 * k;
            let t = (look.straighten + 45.0) / 90.0;
            labelled_slider(a, k, rect(x, y, w, 44.0 * k), STRAIGHTEN, "Straighten", look.straighten, t);
            y += 56.0 * k;
            pill(a, k, rect(x, y, half, 32.0 * k), "Rotate", Cmd::Rotate, false);
            pill(a, k, rect(x + half + 8.0 * k, y, half, 32.0 * k), "Flip", Cmd::Flip, false);
            y += 44.0 * k;
            if a.crop.is_some() {
                pill(a, k, rect(x, y, w, 34.0 * k), "Apply crop", Cmd::ApplyCrop, true);
            } else {
                a.gfx.text("Drag on the picture to select", rect(x, y, w, 34.0 * k), 12.0 * k, a.theme.text3, Align::Center);
            }
        }
        1 => {
            pill(a, k, rect(x, y, w, 32.0 * k), "Auto enhance", Cmd::Auto, false);
            y += 40.0 * k;
            for (title, list) in [("Light", &[0usize, 1, 2, 3, 4, VIGNETTE][..]), ("Color", &[5usize, 6, 7][..])] {
                a.gfx.bold(title, rect(x, y, w, head), 13.0 * k, a.theme.text, Align::Left);
                y += head;
                for &i in list {
                    let v = look.v[i];
                    let t = if i == VIGNETTE { v } else { (v + 1.0) / 2.0 };
                    labelled_slider(a, k, rect(x, y, w, row), i, SLIDERS[i], v, t);
                    y += row;
                }
            }
        }
        ERASE => {
            let spot = a.editor.as_ref().is_some_and(|e| e.spot);
            let half = (w - 8.0 * k) / 2.0;
            pill(a, k, rect(x, y, half, 32.0 * k), "Spot heal", Cmd::Spot(true), spot);
            pill(a, k, rect(x + half + 8.0 * k, y, half, 32.0 * k), "Remove object", Cmd::Spot(false), !spot);
            y += 40.0 * k;
            let hint = if spot { "Click a blemish to heal it." } else { "Paint over the whole object." };
            a.gfx.text(hint, rect(x, y, w, 30.0 * k), 12.0 * k, a.theme.text2, Align::Left);
            y += 40.0 * k;
            labelled_slider(a, k, rect(x, y, w, 44.0 * k), BRUSH, "Brush size", brush, brush);
            y += 56.0 * k;
            if a.erasing {
                a.gfx.text("Working...", rect(x, y, w, 24.0 * k), 12.0 * k, a.theme.accent, Align::Center);
            }
            y += 32.0 * k;
            pill(a, k, rect(x, y, w, 32.0 * k), "Enhance photo", Cmd::Auto, false);
        }
        DRAW => {
            let half = (w - 8.0 * k) / 2.0;
            let marker = a.marker;
            pill(a, k, rect(x, y, half, 32.0 * k), "Pen", Cmd::Marker(false), !marker);
            pill(a, k, rect(x + half + 8.0 * k, y, half, 32.0 * k), "Highlighter", Cmd::Marker(true), marker);
            y += 48.0 * k;
            let cell = (w / INKS.len() as f32).floor();
            for (i, ink) in INKS.into_iter().enumerate() {
                let c = rect(x + i as f32 * cell, y, cell, cell);
                let (cx, cy) = ((c.left + c.right) / 2.0, (c.top + c.bottom) / 2.0);
                if a.ink == i {
                    a.gfx.circle(cx, cy, cell * 0.48, a.theme.accent);
                    a.gfx.circle(cx, cy, cell * 0.40, a.theme.bar);
                }
                a.gfx.circle(cx, cy, cell * 0.33, a.theme.text3);
                a.gfx.circle(cx, cy, cell * 0.30, rgb(ink));
                hit(a, c, Cmd::Colour(i), "");
            }
            y += cell + 14.0 * k;
            labelled_slider(a, k, rect(x, y, w, 44.0 * k), BRUSH, "Size", brush, brush);
            y += 52.0 * k;
            a.gfx.text("Drag on the picture to draw", rect(x, y, w, 24.0 * k), 12.0 * k, a.theme.text3, Align::Center);
        }
        _ => {
            labelled_slider(a, k, rect(x, y, w, 44.0 * k), INTENSITY, "Intensity", 1.0 - fade, 1.0 - fade);
            y += 52.0 * k;
            if let Some(e) = &mut a.editor {
                if e.bitmaps.is_empty() {
                    e.bitmaps = e.previews.iter().filter_map(|p| a.gfx.bitmap(&p.frames[0].px, p.w, p.h).ok()).collect();
                }
            }
            let bitmaps = a.editor.as_ref().map(|e| e.bitmaps.clone()).unwrap_or_default();
            let cell = (w - 8.0 * k) / 2.0;
            for (i, label) in FILTERS.iter().enumerate() {
                let c = rect((x + (i % 2) as f32 * (cell + 8.0 * k)).round(), (y + (i / 2) as f32 * ch).round(), cell, ch - 8.0 * k);
                a.gfx.round(c, 4.0 * k, a.theme.surface);
                let pic = rect(c.left + 4.0 * k, c.top + 4.0 * k, width(&c) - 8.0 * k, height(&c) - 26.0 * k);
                if let Some(b) = bitmaps.get(i) {
                    let size = b.GetPixelSize();
                    let s = (width(&pic) / size.width as f32).min(height(&pic) / size.height as f32);
                    let (tw, th) = (size.width as f32 * s, size.height as f32 * s);
                    let d = rect(((pic.left + pic.right - tw) / 2.0).round(), ((pic.top + pic.bottom - th) / 2.0).round(), tw, th);
                    a.gfx.dc.DrawBitmap(b, Some(&d), 1.0, windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
                }
                a.gfx.text(label, rect(c.left, c.bottom - 22.0 * k, width(&c), 20.0 * k), 12.0 * k, a.theme.text, Align::Center);
                if look.filter == i {
                    a.gfx.border(c, 4.0 * k, a.theme.accent, (2.0 * k).round());
                } else if hot(a, &c) {
                    a.gfx.round(c, 4.0 * k, a.theme.hover);
                }
                hit(a, c, Cmd::Filter(i), "");
            }
        }
    }
    end_scroll(a, k, view, content, mark);
}

pub unsafe fn status_bar(a: &mut App, k: f32, w: f32, y: f32) {
    let h = (STATUS_H * k).round();
    a.gfx.fill(rect(0.0, y, w, h), a.theme.bar);
    a.gfx.fill(rect(0.0, y, w, 1.0), a.theme.stroke);
    let Some(path) = a.path().cloned() else { return };
    let video = a.clip;
    let b = (32.0 * k).round();
    let by = y + ((h - b) / 2.0).round();

    // Right first: full screen and zoom are the last things to give way.
    let mut x = w - 8.0 * k - b;
    button(a, k, rect(x, by, b, b), if a.full { 0xE73F } else { 0xE740 }, Cmd::Full, "Full screen (F11)", false, a.theme.text);
    let zoomable = if video && !a.reel() { a.video.is_some() } else { a.image().is_some() || a.peek().is_some() };
    if zoomable {
        a.gfx.fill(rect((x - 7.0 * k).round(), y + 12.0 * k, 1.0, h - 24.0 * k), a.theme.stroke);
        x -= b + 14.0 * k;
        button(a, k, rect(x, by, b, b), 0xE8A3, Cmd::ZoomIn, "Zoom in (+)", false, a.theme.text);
        if w >= 900.0 * k {
            x -= 108.0 * k;
            a.zoom_bar = rect(x + 6.0 * k, by, 96.0 * k, b);
            let t = ((a.scale_now / ZOOM_MIN).ln() / (ZOOM_MAX / ZOOM_MIN).ln()).clamp(0.0, 1.0);
            slider(a, k, a.zoom_bar, t, a.theme.stroke);
        }
        x -= b;
        button(a, k, rect(x, by, b, b), 0xE71F, Cmd::ZoomOut, "Zoom out (-)", false, a.theme.text);
        x -= 74.0 * k;
        let r = rect(x, by, 70.0 * k, b);
        if hot(a, &r) || a.fly == Some(Fly::Zoom) {
            a.gfx.round(r, 4.0 * k, a.theme.hover);
        }
        a.gfx.text(&format!("{:.0}%", a.scale_now * 100.0), rect(r.left + 8.0 * k, by, 44.0 * k, b), 12.0 * k, a.theme.text, Align::Right);
        a.gfx.icon(0xE70D, rect(r.right - 18.0 * k, by, 14.0 * k, b), 9.0 * k, a.theme.text2);
        hit(a, r, Cmd::Menu(Fly::Zoom), "Zoom level");
        if w >= 660.0 * k {
            x -= b + 4.0 * k;
            let (glyph, cmd, tip) = if a.zoom.is_none() { (2, Cmd::Actual, "Actual size (1)") } else { (0xE9A6, Cmd::Fit, "Zoom to fit (0)") };
        button(a, k, rect(x, by, b, b), glyph, cmd, tip, false, a.theme.text);
        } else {
            a.overflow.push(Cmd::Fit);
        }
    }

    // Centre: information and on-device text recognition.
    let still = !video && a.image().is_some_and(|i| !i.animated());
    let scan = still && !a.private && w >= 700.0 * k;
    if still && !scan {
        a.overflow.push(Cmd::ScanText);
    }
    let group = if scan { 2.0 * b + 4.0 * k } else { b };
    let mid = ((w - group) / 2.0).min(x - group - 8.0 * k).round();
    button(a, k, rect(mid, by, b, b), 0xE946, Cmd::Info, "File info (I)", a.info, a.theme.text);
    if scan {
        button(a, k, rect(mid + b + 4.0 * k, by, b, b), 1, Cmd::ScanText, "Copy the text in this picture", false, a.theme.text);
    }

    // Left: filmstrip, slideshow, then as many facts about the file as fit.
    let mut x = (8.0 * k).round();
    if a.files.len() > 1 && y + h >= FILM_MIN_H * k {
        button(a, k, rect(x, by, b, b), 0xE8A9, Cmd::Film, "Filmstrip (T)", a.film, a.theme.text);
        x += b + 2.0 * k;
    }
    if w >= 600.0 * k {
        button(a, k, rect(x, by, b, b), 0xE786, Cmd::Slideshow, "Slideshow (F5)", a.slideshow, a.theme.text);
        x += b + 10.0 * k;
    } else {
        a.overflow.push(Cmd::Slideshow);
        x += 8.0 * k;
    }
    let mut parts: Vec<(Option<u16>, String)> = vec![(None, decode::ext(&path).to_uppercase())];
    if let Some(v) = a.video.as_ref().filter(|_| video) {
        let (vw, vh) = v.size();
        if vw > 0 {
            parts.push((Some(0xE91B), format!("{vw} × {vh}")));
        }
    } else if let Some(p) = a.peek().filter(|_| a.image().is_none()) {
        parts.push((Some(0xE91B), format!("{} \u{d7} {}", p.w, p.h)));
    } else if let Some(i) = a.image() {
        parts.push((Some(0xE91B), format!("{} × {}", i.w, i.h)));
    }
    if let Some(n) = a.size {
        parts.push((Some(0xE74E), size_text(n)));
    }
    let limit = mid - 12.0 * k;
    for (i, (icon, text)) in parts.iter().enumerate() {
        let tw = a.gfx.measure(text, 12.0 * k, false);
        let iw = if icon.is_some() { 20.0 * k } else { 0.0 };
        if x + iw + tw > limit {
            break;
        }
        if i > 0 {
            a.gfx.fill(rect((x - 9.0 * k).round(), y + 14.0 * k, 1.0, h - 28.0 * k), a.theme.stroke);
        }
        if let Some(g) = icon {
            a.gfx.icon(*g, rect(x, y, 14.0 * k, h), 12.0 * k, a.theme.text3);
        }
        a.gfx.text(text, rect(x + iw, y, tw + 1.0, h), 12.0 * k, a.theme.text2, Align::Left);
        x += iw + tw + 18.0 * k;
    }
}

type Item = Option<(u16, &'static str, &'static str, Cmd)>;

fn item(c: Cmd) -> Item {
    let (glyph, label, keys, _) = describe(c);
    Some((glyph, label, keys, c))
}

pub unsafe fn flyout(a: &mut App, k: f32, w: f32, h: f32) {
    let Some(kind) = a.fly else { return };
    if kind == Fly::Subs {
        return crate::captions::menu(a, k, w, h);
    }
    let video = a.clip;
    let has = !a.files.is_empty();
    // A right-click opens at the pointer and offers every action.
    let at = a.fly_at.filter(|_| kind != Fly::Zoom);
    let mut items: Vec<Item> = Vec::new();
    match kind {
        Fly::More => {
            let mut first = a.overflow.clone();
            if at.is_some() && has {
                let still = !video && a.image().is_some_and(|i| !i.animated());
                first = vec![Cmd::Edit, Cmd::Rotate, Cmd::Delete, Cmd::Print, Cmd::Share];
                first.retain(|c| match c {
                    Cmd::Edit => still,
                    Cmd::Rotate | Cmd::Print => !video,
                    _ => true,
                });
            }
            items.extend(first.iter().map(|c| item(*c)));
            if !items.is_empty() {
                items.push(None);
            }
            if has {
                if !video || a.reel() {
                    items.extend([Some((0xE74E, "Save as", "Ctrl+S", Cmd::Save)), Some((0xE8C8, "Copy", "Ctrl+C", Cmd::Copy))]);
                }
                items.push(Some((0xE71B, "Copy as path", "Ctrl+Shift+C", Cmd::CopyPath)));
                items.push(None);
                if !video {
                    items.extend([
                        Some((3, "Resize image", "", Cmd::ResizeOpen)),
                        Some((0xE91B, "Set as", "", Cmd::SetAs)),
                        None,
                    ]);
                }
                items.extend([
                    Some((0xE8AC, "Rename", "F2", Cmd::Rename)),
                    Some((0xE838, "Show in File Explorer", "", Cmd::Reveal)),
                    Some((0xE7AC, "Open with", "", Cmd::OpenWith)),
                    None,
                ]);
            }
            items.extend([
                Some((0xE8E5, "Open file", "Ctrl+O", Cmd::Open)),
                Some((0xE713, "Settings", "", Cmd::Settings)),
                None,
                Some((HEART, "Support Negah", "", Cmd::Support)),
                Some((0xE946, "About Negah", "F1", Cmd::About)),
            ]);
        }
        Fly::Subs => {}
        Fly::Zoom => {
            items.push(item(Cmd::Fit));
            for (label, pc) in [("25%", 25), ("50%", 50), ("100%", 100), ("200%", 200), ("400%", 400), ("800%", 800)] {
                items.push(Some((0, label, "", Cmd::ZoomTo(pc))));
            }
        }
    }
    if a.private {
        items.retain(|i| i.map_or(true, |e| !privacy::blocks(e.3)));
        // No doubled or dangling separators where entries were taken out.
        items.dedup_by(|a, b| a.is_none() && b.is_none());
        while items.first().is_some_and(Option::is_none) {
            items.remove(0);
        }
        while items.last().is_some_and(Option::is_none) {
            items.pop();
        }
    }
    let anchor_cmd = Cmd::Menu(if kind == Fly::Zoom { Fly::Zoom } else { Fly::More });
    let anchor = a.hits.iter().find(|x| x.cmd == anchor_cmd).map(|x| x.r).unwrap_or(rect(8.0, 0.0, 0.0, TITLE_H * k));
    let row = (34.0 * k).round();
    let gap = (9.0 * k).round();
    let content: f32 = items.iter().map(|i| if i.is_some() { row } else { gap }).sum::<f32>() + 8.0 * k;
    let room = match (at, kind) {
        (Some(_), _) => h - 8.0 * k,
        (None, Fly::Zoom) => anchor.top - 12.0 * k,
        _ => h - anchor.bottom - 8.0 * k,
    };
    let tall = content.min(room.max(row * 2.0));
    let wide = ((if kind == Fly::More { 300.0 * k } else { 200.0 * k }).min(w - 16.0 * k)).round();
    let (left, top) = match at {
        Some(p) => p,
        None => (anchor.left, if kind == Fly::Zoom { anchor.top - tall - 8.0 * k } else { anchor.bottom + 4.0 * k }),
    };
    let x = left.min(w - wide - 8.0 * k).max(8.0 * k).round();
    let y = top.min(h - tall - 4.0 * k).max(4.0 * k).round();
    a.menu_scroll = a.menu_scroll.min(content - tall).max(0.0).round();

    let all = rect(0.0, 0.0, w, h);
    hit(a, all, Cmd::CloseMenu, "");
    let m = rect(x, y, wide, tall);
    sheet(a, k, m);

    // "Set as" opens a side menu, to the left when there is no room on the right.
    let mut set_top = None;
    let mut iy = y + 4.0 * k - a.menu_scroll;
    for entry in &items {
        if entry.is_some_and(|e| e.3 == Cmd::SetAs) {
            set_top = Some(iy);
        }
        iy += if entry.is_some() { row } else { gap };
    }
    let side = set_top.map(|top| {
        let (sw, sh) = ((240.0 * k).round(), 2.0 * row + 8.0 * k);
        let sx = if x + wide + sw + 4.0 * k <= w { x + wide - 2.0 * k } else { (x - sw + 2.0 * k).max(4.0 * k) };
        rect(sx.round(), (top - 4.0 * k).min(h - sh - 4.0 * k).round(), sw, sh)
    });
    let over_side = a.sub && side.is_some_and(|s| contains(&s, a.mouse.0, a.mouse.1));

    let inner = rect(x, y + 1.0, wide, tall - 2.0);
    a.gfx.dc.PushAxisAlignedClip(&inner, D2D1_ANTIALIAS_MODE_ALIASED);
    let mut iy = y + 4.0 * k - a.menu_scroll;
    for entry in items {
        let Some((glyph, label, keys, cmd)) = entry else {
            a.gfx.fill(rect(x, (iy + 4.0 * k).round(), wide, 1.0), a.theme.stroke);
            iy += gap;
            continue;
        };
        let r = rect(x + 4.0 * k, iy, wide - 8.0 * k, row - 2.0 * k);
        let pointed = !over_side && hot(a, &r) && contains(&inner, a.mouse.0, a.mouse.1);
        if pointed {
            a.sub = cmd == Cmd::SetAs;
        }
        line(a, k, r, (glyph, label, keys), pointed || cmd == Cmd::SetAs && a.sub);
        if cmd == Cmd::SetAs {
            a.gfx.icon(0xE76C, rect(r.right - 26.0 * k, r.top, 18.0 * k, height(&r)), 10.0 * k, a.theme.text3);
        }
        let seen = rect(r.left, r.top.max(inner.top), width(&r), r.bottom.min(inner.bottom) - r.top.max(inner.top));
        if seen.bottom > seen.top {
            hit(a, seen, cmd, "");
        }
        iy += row;
    }
    a.gfx.dc.PopAxisAlignedClip();
    // A bar only when something really is out of sight.
    let scroll = a.menu_scroll;
    thumb(a, k, m, content, scroll);

    if let Some(s) = side.filter(|_| a.sub) {
        sheet(a, k, s);
        let entries = [(0xE72E, "Lock screen", "Ctrl+L", Cmd::LockScreen), (0xE7F4, "Desktop background", "Ctrl+B", Cmd::Wallpaper)];
        for (i, (glyph, label, keys, cmd)) in entries.into_iter().enumerate() {
            let r = rect(s.left + 4.0 * k, s.top + 4.0 * k + i as f32 * row, width(&s) - 8.0 * k, row - 2.0 * k);
            let pointed = hot(a, &r);
            line(a, k, r, (glyph, label, keys), pointed);
            hit(a, r, cmd, "");
        }
    }
}

/// The raised surface a menu sits on.
pub(crate) unsafe fn sheet(a: &mut App, k: f32, m: Rect) {
    a.gfx.round(rect(m.left - 2.0 * k, m.top + 2.0 * k, width(&m) + 4.0 * k, height(&m) + 4.0 * k), 10.0 * k, alpha(BLACK, 0.28));
    a.gfx.round(m, 8.0 * k, a.theme.surface);
    a.gfx.border(m, 8.0 * k, a.theme.stroke, 1.0);
    hit(a, m, Cmd::Block, "");
}

pub(crate) unsafe fn line(a: &mut App, k: f32, r: Rect, (glyph, label, keys): (u16, &str, &str), lit: bool) {
    if lit {
        a.gfx.round(r, 4.0 * k, a.theme.hover);
    }
    if glyph != 0 {
        a.gfx.icon(glyph, rect(r.left + 8.0 * k, r.top, 20.0 * k, height(&r)), 15.0 * k, a.theme.text);
    }
    a.gfx.text(label, rect(r.left + 40.0 * k, r.top, width(&r) - 48.0 * k, height(&r)), 14.0 * k, a.theme.text, Align::Left);
    if !keys.is_empty() {
        a.gfx.text(keys, rect(r.left, r.top, width(&r) - 10.0 * k, height(&r)), 12.0 * k, a.theme.text3, Align::Right);
    }
}
