//! The page a bare first launch opens on: make Negah the default viewer, pick a look,
//! set privacy. Everything on it is also in Settings.
use crate::{app::*, chrome::*, defaults, draw::*, gfx::*, theme::*};
use windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC;

/// The types people open most; each shows whether it already opens here.
pub const COMMON: [&str; 7] = ["jpg", "png", "gif", "webp", "heic", "mp4", "mkv"];
const PAD: f32 = 16.0;

/// Text calls do not wrap, so the lines are broken here.
unsafe fn wrap(g: &Gfx, text: &str, size: f32, max: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if g.measure(&format!("{line} {word}"), size, false) <= max => *line = format!("{line} {word}"),
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

/// A card with its heading. Returns where its content starts.
unsafe fn card(a: &App, k: f32, r: Rect, title: &str, strong: bool) -> f32 {
    a.gfx.round(r, 8.0 * k, a.theme.bar);
    a.gfx.border(r, 8.0 * k, if strong { a.theme.accent } else { a.theme.stroke }, if strong { 1.5 * k } else { 1.0 });
    a.gfx.bold(title, rect(r.left + PAD * k, r.top + 12.0 * k, width(&r) - 2.0 * PAD * k, 24.0 * k), 15.0 * k, a.theme.text, Align::Left);
    r.top + 42.0 * k
}

/// Draws the lines and returns where the next thing goes.
unsafe fn paragraph(a: &App, k: f32, x: f32, y: f32, w: f32, lines: &[String]) -> f32 {
    for (i, line) in lines.iter().enumerate() {
        a.gfx.text(line, rect(x, y + i as f32 * 18.0 * k, w, 18.0 * k), 12.0 * k, a.theme.text2, Align::Left);
    }
    y + lines.len() as f32 * 18.0 * k
}

pub unsafe fn draw(a: &mut App, k: f32, w: f32, h: f32) {
    let top = if a.full { 0.0 } else { (TITLE_H * k).round() };
    let page = rect(0.0, top, w, h - top);
    a.gfx.fill(page, a.theme.canvas);
    hit(a, page, Cmd::Block, "");

    // Two columns when there is room, one that scrolls when there is not.
    let gap = 14.0 * k;
    let wide = w >= 880.0 * k;
    let cw = if wide { ((w - 48.0 * k - gap) / 2.0).min(440.0 * k) } else { (w - 32.0 * k).min(480.0 * k) }.floor();
    let span = if wide { 2.0 * cw + gap } else { cw };
    let left = ((w - span) / 2.0).round();
    let right = if wide { left + cw + gap } else { left };
    let inner = cw - 2.0 * PAD * k;

    let why = wrap(&a.gfx, "Only you can make this choice in Windows. In the Settings page that opens, press \u{201c}Set default\u{201d} if you see it; if not, click each type (.jpg, .png, .mp4 \u{2026}) and pick Negah.", 12.0 * k, inner);
    let video = wrap(&a.gfx, "Optional and experimental: thumbnails for your videos. Windows asks for administrator permission.", 12.0 * k, inner);
    let private = wrap(&a.gfx, "No account, no history, no tracking. Maximum privacy also blocks printing, sharing and screen capture.", 12.0 * k, inner);

    let per_row = (((inner + 5.0 * k) / (59.0 * k) + 0.01) as usize).max(1);
    let rows = COMMON.len().div_ceil(per_row);
    let h_default = (134.0 + 18.0 * why.len() as f32 + 28.0 * rows as f32) * k;
    let h_video = (96.0 + 18.0 * video.len() as f32) * k;
    let h_private = (96.0 + 18.0 * private.len() as f32) * k;
    let h_look = 168.0 * k;
    let left_h = h_default + if a.previews_possible { gap + h_video } else { 0.0 };
    let right_h = h_look + gap + h_private;
    let columns = if wide { left_h.max(right_h) } else { left_h + gap + right_h };
    let content = 154.0 * k + columns + 146.0 * k;

    let behind = std::mem::replace(&mut a.panel_scroll, a.welcome_scroll);
    let mark = begin_scroll(a, page, content);
    // Centred when it fits, from the top when it has to scroll.
    let mut y = top + ((height(&page) - content) / 2.0).max(0.0).round() - mark.0;

    if a.logo.is_none() {
        a.logo = logo(&a.gfx);
    }
    if let Some(icon) = &a.logo {
        let to = rect((w / 2.0 - 28.0 * k).round(), (y + 20.0 * k).round(), (56.0 * k).round(), (56.0 * k).round());
        a.gfx.dc.DrawBitmap(icon, Some(&to), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
    }
    a.gfx.bold("Welcome to Negah", rect(left, y + 84.0 * k, span, 34.0 * k), 24.0 * k, a.theme.text, Align::Center);
    a.gfx.text("A private photo and video viewer. Your files stay on this PC.", rect(left, y + 118.0 * k, span, 20.0 * k), 13.0 * k, a.theme.text2, Align::Center);
    y += 154.0 * k;

    // Left: the default viewer, then Explorer previews.
    let x = left + PAD * k;
    let r = rect(left, y, cw, h_default);
    let mut cy = card(a, k, r, "Make Negah your default viewer", true);
    cy = paragraph(a, k, x, cy, inner, &why) + 10.0 * k;
    for (i, ext) in COMMON.into_iter().enumerate() {
        let on = a.common[i];
        let c = rect(x + (i % per_row) as f32 * 59.0 * k, cy + (i / per_row) as f32 * 28.0 * k, 54.0 * k, 22.0 * k);
        a.gfx.round(c, 6.0 * k, if on { a.theme.accent } else { a.theme.surface });
        let ink = if on { a.theme.on_accent } else { a.theme.text2 };
        let mut label = c;
        if on {
            a.gfx.icon(0xE73E, rect(c.left + 4.0 * k, c.top, 11.0 * k, height(&c)), 10.0 * k, ink);
            label.left += 13.0 * k;
            label.right -= 2.0 * k;
        } else {
            a.gfx.border(c, 6.0 * k, a.theme.stroke, 1.0);
        }
        a.gfx.text(ext, label, 12.0 * k, ink, Align::Center);
    }
    cy += rows as f32 * 28.0 * k + 4.0 * k;
    let (mine, total) = a.defaults;
    // Judged on the common types: hardly anyone moves every camera format over.
    let done = total > 0 && a.common.iter().all(|&on| on);
    let status = match mine {
        _ if total == 0 => "Checking\u{2026}".to_owned(),
        _ if done => "Negah is your default viewer.".to_owned(),
        0 => "Not your default yet.".to_owned(),
        1 => "1 file type opens with Negah so far.".to_owned(),
        n => format!("{n} file types open with Negah so far."),
    };
    a.gfx.text(&status, rect(x, cy, inner, 18.0 * k), 12.0 * k, if done { a.theme.text } else { a.theme.text2 }, Align::Left);
    cy += 28.0 * k;
    pill(a, k, rect(x, cy, 180.0 * k, 34.0 * k), if done { "Open Windows settings" } else { "Set as default" }, Cmd::SetDefault, !done);
    let mut bottom = r.bottom;

    if a.previews_possible {
        let r = rect(left, bottom + gap, cw, h_video);
        let cy = card(a, k, r, "Video previews in File Explorer", false);
        let cy = paragraph(a, k, x, cy, inner, &video) + 10.0 * k;
        if a.previews {
            a.gfx.icon(0xE73E, rect(x, cy, 16.0 * k, 30.0 * k), 13.0 * k, a.theme.text);
            a.gfx.text("Added", rect(x + 22.0 * k, cy, 120.0 * k, 30.0 * k), 14.0 * k, a.theme.text, Align::Left);
        } else {
            pill(a, k, rect(x, cy, 180.0 * k, 30.0 * k), "Add video previews", Cmd::Previews, false);
        }
        bottom = r.bottom;
    }

    // Right: the look and privacy.
    let x = right + PAD * k;
    let r = rect(right, if wide { y } else { bottom + gap }, cw, h_look);
    let cy = card(a, k, r, "Appearance", false);
    let pw = ((inner - 24.0 * k) / 4.0).floor();
    let cell = |i: usize, y: f32| rect(x + i as f32 * (pw + 8.0 * k), y, pw, 30.0 * k);
    a.gfx.text("Design", rect(x, cy, inner, 18.0 * k), 12.0 * k, a.theme.text2, Align::Left);
    let style = defaults::get_u32("Style", DEFAULT_STYLE);
    for (i, label) in STYLES.into_iter().enumerate() {
        pill(a, k, cell(i, cy + 22.0 * k), label, Cmd::Style(i as u32), style == i as u32);
    }
    a.gfx.text("Theme", rect(x, cy + 60.0 * k, inner, 18.0 * k), 12.0 * k, a.theme.text2, Align::Left);
    for (i, label) in ["System", "Light", "Dark"].into_iter().enumerate() {
        pill(a, k, cell(i, cy + 82.0 * k), label, Cmd::Theme(i as u32), a.theme_mode == i as u32);
    }

    let r = rect(right, r.bottom + gap, cw, h_private);
    let cy = card(a, k, r, "Private by design", false);
    let cy = paragraph(a, k, x, cy, inner, &private) + 10.0 * k;
    let armed = a.privacy_armed.is_some_and(|t| t.elapsed().as_secs() < 3);
    let label = if !a.private { "Turn on Maximum privacy" } else if armed { "Click again to turn off" } else { "Turn off Maximum privacy" };
    pill(a, k, rect(x, cy, 200.0 * k, 30.0 * k), label, Cmd::Privacy, false);
    bottom = bottom.max(r.bottom);

    let y = bottom + 18.0 * k;
    pill(a, k, rect((w / 2.0 - 110.0 * k).round(), y, 220.0 * k, 40.0 * k), "Start using Negah", Cmd::Welcome, true);
    a.gfx.text("\u{2190} \u{2192} browse  \u{b7}  Wheel zoom  \u{b7}  E edit  \u{b7}  Space play  \u{b7}  F11 full screen", rect(0.0, y + 50.0 * k, w, 18.0 * k), 12.0 * k, a.theme.text3, Align::Center);
    a.gfx.text("In full screen, the hidden top-right corner closes Negah at once.", rect(0.0, y + 72.0 * k, w, 18.0 * k), 12.0 * k, a.theme.text2, Align::Center);
    a.gfx.text("All of this is also in Settings, under the \u{2026} menu.", rect(0.0, y + 94.0 * k, w, 18.0 * k), 12.0 * k, a.theme.text3, Align::Center);

    end_scroll(a, k, page, content, mark);
    a.welcome_scroll = std::mem::replace(&mut a.panel_scroll, behind);
}
