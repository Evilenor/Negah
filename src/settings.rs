//! The Settings card: pages down the side, each one groups of rows with the control at the right.
use crate::{app::*, captions, chrome::{begin_scroll, end_scroll}, defaults, draw::*, gfx::*, picker, theme::*};

pub const TABS: [&str; 5] = ["General", "Video", "Subtitles", "Keyboard", "Windows"];
const GLYPHS: [u16; 5] = [0xE713, 0xE714, 0xE7F0, 0xE765, 0xE770];
const ACCENT_NAMES: [&str; 6] = ["The style's own", "Blue", "Violet", "Pink", "Green", "Orange"];

enum Control {
    None,
    Switch(bool, Cmd),
    /// Choices side by side, one of them taken.
    Segments(Vec<(String, Cmd)>, usize),
    Drop(String, Cmd),
    Buttons(Vec<(&'static str, Cmd, bool)>),
    /// Colour dots: colour, command, name, taken. No colour means the automatic one.
    Dots(Vec<(Option<Color>, Cmd, &'static str, bool)>),
    Key(&'static str),
}

struct Row {
    label: String,
    notes: Vec<String>,
    control: Control,
}

fn row(label: &str, notes: &[&str], control: Control) -> Row {
    Row { label: label.to_owned(), notes: notes.iter().map(|n| (*n).to_owned()).collect(), control }
}

fn segments(names: &[&str], taken: usize, cmd: impl Fn(u8) -> Cmd) -> Control {
    Control::Segments(names.iter().enumerate().map(|(i, n)| ((*n).to_owned(), cmd(i as u8))).collect(), taken)
}

pub unsafe fn draw(a: &mut App, k: f32, w: f32, h: f32) {
    let all = rect(0.0, (TITLE_H * k).round(), w, h);
    a.gfx.fill(all, alpha(BLACK, 0.5));
    hit(a, all, Cmd::Settings, "");
    let (mut mw, mh) = ((760.0 * k).min(w - 24.0 * k), (620.0 * k).min(h - 64.0 * k));
    // In full screen the top right corner belongs to the hidden close button.
    if a.full && (h - mh) / 2.0 + 16.0 * k < 64.0 * k {
        mw = mw.min(w - 128.0 * k);
    }
    let r = rect(((w - mw) / 2.0).round(), ((h - mh) / 2.0 + 16.0 * k).round(), mw.round(), mh.round());
    a.gfx.round(r, 8.0 * k, a.theme.bar);
    a.gfx.border(r, 8.0 * k, a.theme.stroke, 1.0);
    hit(a, r, Cmd::Block, "");

    let side = if mw >= 600.0 * k { (180.0 * k).round() } else { 0.0 };
    let x = r.left + side + 20.0 * k;
    let iw = mw - side - 40.0 * k;
    let tab = (a.tab as usize).min(TABS.len() - 1);
    let head = if side > 0.0 {
        sidebar(a, k, r, side, tab);
        a.gfx.bold(TABS[tab], rect(x, r.top + 14.0 * k, iw - 40.0 * k, 30.0 * k), 18.0 * k, a.theme.text, Align::Left);
        56.0 * k
    } else {
        a.gfx.bold("Settings", rect(x, r.top + 12.0 * k, iw - 40.0 * k, 32.0 * k), 18.0 * k, a.theme.text, Align::Left);
        let tw = (iw - 6.0 * k * (TABS.len() - 1) as f32) / TABS.len() as f32;
        for (i, label) in TABS.into_iter().enumerate() {
            pill(a, k, rect((x + i as f32 * (tw + 6.0 * k)).round(), r.top + 50.0 * k, tw.round(), 30.0 * k), label, Cmd::Tab(i as u8), tab == i);
        }
        92.0 * k
    };
    button(a, k, rect(r.right - 44.0 * k, r.top + 12.0 * k, 32.0 * k, 32.0 * k), 0xE8BB, Cmd::Settings, "Close (Esc)", false, a.theme.text);
    a.gfx.fill(rect(r.left + side + 1.0, (r.top + head - 2.0 * k).round(), mw - side - 2.0, 1.0), a.theme.stroke);

    let view = rect(r.left + side + 1.0, r.top + head, mw - side - 2.0, (mh - head - 8.0 * k).max(1.0));
    // The height of what was drawn last time; Settings scrolls by it.
    let content = a.tab_height;
    let behind = std::mem::replace(&mut a.panel_scroll, a.settings_scroll);
    let mark = begin_scroll(a, view, content);
    let top = view.top + 14.0 * k - mark.0;
    let bottom = match tab {
        1 => video(a, k, x, top, iw),
        2 => subtitles(a, k, x, top, iw),
        3 => keyboard(a, k, x, top, iw),
        4 => system(a, k, x, top, iw),
        _ => general(a, k, x, top, iw),
    };
    a.tab_height = bottom - top + 14.0 * k;
    end_scroll(a, k, view, content, mark);
    a.settings_scroll = std::mem::replace(&mut a.panel_scroll, behind);
}

unsafe fn sidebar(a: &mut App, k: f32, r: Rect, side: f32, tab: usize) {
    a.gfx.fill(rect((r.left + side).round(), r.top + 1.0, 1.0, r.bottom - r.top - 2.0), a.theme.stroke);
    a.gfx.bold("Settings", rect(r.left + 20.0 * k, r.top + 14.0 * k, side - 28.0 * k, 30.0 * k), 18.0 * k, a.theme.text, Align::Left);
    let mut y = r.top + 56.0 * k;
    for (i, label) in TABS.into_iter().enumerate() {
        let cell = rect(r.left + 8.0 * k, y.round(), side - 16.0 * k, 36.0 * k);
        if tab == i {
            a.gfx.round(cell, 6.0 * k, a.theme.surface);
            a.gfx.round(rect(cell.left, cell.top + 10.0 * k, 3.0 * k, 16.0 * k), 1.5 * k, a.theme.accent);
        }
        if hot(a, &cell) {
            a.gfx.round(cell, 6.0 * k, a.theme.hover);
        }
        let ink = if tab == i { a.theme.text } else { a.theme.text2 };
        a.gfx.icon(GLYPHS[i], rect(cell.left + 10.0 * k, cell.top, 24.0 * k, 36.0 * k), 15.0 * k, if tab == i { a.theme.accent } else { ink });
        a.gfx.text(label, rect(cell.left + 44.0 * k, cell.top, side - 68.0 * k, 36.0 * k), 13.0 * k, ink, Align::Left);
        hit(a, cell, Cmd::Tab(i as u8), "");
        y += 40.0 * k;
    }
    let mut foot = r.bottom - 68.0 * k;
    if foot > y + 8.0 * k {
        for line in ["Works on this PC.", "Online only when you", "ask about updates."] {
            a.gfx.text(line, rect(r.left + 20.0 * k, foot, side - 28.0 * k, 18.0 * k), 11.0 * k, a.theme.text3, Align::Left);
            foot += 18.0 * k;
        }
    }
}

unsafe fn control_width(a: &App, k: f32, control: &Control) -> f32 {
    let wide = |s: &str| a.gfx.measure(s, 13.0 * k, false);
    match control {
        Control::None => 0.0,
        Control::Switch(..) => 44.0 * k,
        Control::Segments(list, _) => list.iter().map(|(n, _)| (wide(n) + 22.0 * k).max(42.0 * k)).sum::<f32>() + 4.0 * k,
        Control::Drop(s, _) => (wide(s) + 46.0 * k).clamp(150.0 * k, 240.0 * k),
        Control::Buttons(list) => list.iter().map(|(n, ..)| wide(n) + 34.0 * k).sum::<f32>() + 8.0 * k * list.len().saturating_sub(1) as f32,
        Control::Dots(list) => 30.0 * k * list.len() as f32,
        Control::Key(s) => wide(s) + 20.0 * k,
    }
}

/// A heading and a box of rows. A control that leaves too little room for its words goes under them.
unsafe fn group(a: &mut App, k: f32, x: f32, mut y: f32, iw: f32, title: &str, rows: Vec<Row>) -> f32 {
    if !title.is_empty() {
        a.gfx.bold(title, rect(x + 2.0 * k, y, iw - 4.0 * k, 20.0 * k), 13.0 * k, a.theme.text2, Align::Left);
        y += 26.0 * k;
    }
    let inner = iw - 28.0 * k;
    let plans: Vec<(f32, bool, f32, f32)> = rows.iter().map(|row| {
        let cw = control_width(a, k, &row.control).min(inner);
        let words = row.notes.iter().map(|n| a.gfx.measure(n, 12.0 * k, false))
            .fold(a.gfx.measure(&row.label, 13.0 * k, false), f32::max);
        let below = cw > 0.0 && !matches!(row.control, Control::Switch(..) | Control::Key(_)) && words + cw + 16.0 * k > inner;
        let text = 20.0 * k + 17.0 * k * row.notes.len() as f32;
        let tall = if below { text + 58.0 * k } else { (text + 20.0 * k).max(48.0 * k) };
        (cw, below, text, tall.round())
    }).collect();
    let total: f32 = plans.iter().map(|p| p.3).sum();
    let card = rect(x, y.round(), iw, total);
    a.gfx.round(card, 8.0 * k, a.theme.surface);
    a.gfx.border(card, 8.0 * k, a.theme.stroke, 1.0);
    y = y.round();
    for (i, (row, (cw, below, text, tall))) in rows.into_iter().zip(plans).enumerate() {
        if i > 0 {
            a.gfx.fill(rect(x + 1.0, y, iw - 2.0, 1.0), a.theme.stroke);
        }
        let left = x + 14.0 * k;
        let room = if below || cw == 0.0 { inner } else { inner - cw - 12.0 * k };
        let mut ty = if below { y + 10.0 * k } else { y + ((tall - text) / 2.0).round() };
        a.gfx.text(&row.label, rect(left, ty, room, 20.0 * k), 13.0 * k, a.theme.text, Align::Left);
        ty += 20.0 * k;
        for note in &row.notes {
            a.gfx.text(note, rect(left, ty, room, 17.0 * k), 12.0 * k, a.theme.text3, Align::Left);
            ty += 17.0 * k;
        }
        let at = if below {
            rect(left, (ty + 8.0 * k).round(), cw, 30.0 * k)
        } else {
            rect((x + iw - 14.0 * k - cw).round(), (y + (tall - 30.0 * k) / 2.0).round(), cw, 30.0 * k)
        };
        control(a, k, at, row.control);
        y += tall;
    }
    y + 18.0 * k
}

unsafe fn control(a: &mut App, k: f32, r: Rect, control: Control) {
    match control {
        Control::None => {}
        Control::Switch(on, cmd) => {
            let t = rect(r.left, r.top + 4.0 * k, 44.0 * k, 22.0 * k);
            let cy = (t.top + t.bottom) / 2.0;
            let grow = if hot(a, &t) { 1.0 * k } else { 0.0 };
            if on {
                a.gfx.round(t, 11.0 * k, a.theme.accent);
                a.gfx.circle(t.right - 11.0 * k, cy, 7.0 * k + grow, a.theme.on_accent);
            } else {
                a.gfx.round(t, 11.0 * k, a.theme.bar);
                a.gfx.border(t, 11.0 * k, a.theme.text3, 1.0);
                a.gfx.circle(t.left + 11.0 * k, cy, 6.0 * k + grow, a.theme.text2);
            }
            hit(a, t, cmd, "");
        }
        Control::Segments(list, taken) => {
            a.gfx.round(r, 6.0 * k, a.theme.bar);
            a.gfx.border(r, 6.0 * k, a.theme.stroke, 1.0);
            let widths: Vec<f32> = list.iter().map(|(n, _)| (a.gfx.measure(n, 13.0 * k, false) + 22.0 * k).max(42.0 * k)).collect();
            // Squeezed alike when the card is narrow.
            let scale = (width(&r) - 4.0 * k) / widths.iter().sum::<f32>().max(1.0);
            let mut x = r.left + 2.0 * k;
            for (i, ((name, cmd), wide)) in list.into_iter().zip(widths).enumerate() {
                let cell = rect(x, r.top + 2.0 * k, wide * scale, height(&r) - 4.0 * k);
                if i == taken {
                    a.gfx.round(cell, 4.0 * k, a.theme.accent);
                } else if hot(a, &cell) {
                    a.gfx.round(cell, 4.0 * k, a.theme.hover);
                }
                let ink = if i == taken { a.theme.on_accent } else { a.theme.text };
                a.gfx.text(&name, cell, 13.0 * k, ink, Align::Center);
                hit(a, cell, cmd, "");
                x += wide * scale;
            }
        }
        Control::Drop(label, cmd) => {
            a.gfx.round(r, 4.0 * k, a.theme.bar);
            if hot(a, &r) {
                a.gfx.round(r, 4.0 * k, a.theme.hover);
            }
            a.gfx.border(r, 4.0 * k, a.theme.stroke, 1.0);
            a.gfx.text(&label, rect(r.left + 12.0 * k, r.top, width(&r) - 40.0 * k, height(&r)), 13.0 * k, a.theme.text, Align::Left);
            a.gfx.icon(0xE70D, rect(r.right - 28.0 * k, r.top, 24.0 * k, height(&r)), 10.0 * k, a.theme.text2);
            hit(a, r, cmd, "");
        }
        Control::Buttons(list) => {
            let mut x = r.left;
            let widths: Vec<f32> = list.iter().map(|(n, ..)| a.gfx.measure(n, 13.0 * k, false) + 34.0 * k).collect();
            let gaps = 8.0 * k * list.len().saturating_sub(1) as f32;
            let scale = ((width(&r) - gaps) / widths.iter().sum::<f32>().max(1.0)).min(1.0);
            for ((name, cmd, primary), wide) in list.into_iter().zip(widths) {
                pill(a, k, rect(x.round(), r.top, (wide * scale).round(), height(&r)), name, cmd, primary);
                x += wide * scale + 8.0 * k;
            }
        }
        Control::Dots(list) => {
            let step = width(&r) / list.len().max(1) as f32;
            for (i, (colour, cmd, name, taken)) in list.into_iter().enumerate() {
                let spot = rect((r.left + i as f32 * step + 2.0 * k).round(), r.top + 2.0 * k, step - 4.0 * k, 26.0 * k);
                let (cx, cy) = ((spot.left + spot.right) / 2.0, (spot.top + spot.bottom) / 2.0);
                a.gfx.circle(cx, cy, 9.0 * k, colour.unwrap_or(a.theme.bar));
                if colour.is_none() {
                    a.gfx.text("A", spot, 11.0 * k, a.theme.text, Align::Center);
                }
                if taken {
                    a.gfx.border(spot, 13.0 * k, a.theme.text, 1.5 * k);
                }
                hit(a, spot, cmd, name);
            }
        }
        Control::Key(keys) => {
            let chip = rect(r.left, r.top + 3.0 * k, width(&r), 24.0 * k);
            a.gfx.round(chip, 4.0 * k, a.theme.bar);
            a.gfx.border(chip, 4.0 * k, a.theme.stroke, 1.0);
            a.gfx.text(keys, chip, 12.0 * k, a.theme.text2, Align::Center);
        }
    }
}

unsafe fn footnote(a: &App, k: f32, x: f32, mut y: f32, iw: f32, lines: &[&str]) -> f32 {
    y -= 8.0 * k;
    for line in lines {
        a.gfx.text(line, rect(x + 2.0 * k, y, iw - 4.0 * k, 18.0 * k), 12.0 * k, a.theme.text3, Align::Left);
        y += 18.0 * k;
    }
    y
}

unsafe fn general(a: &mut App, k: f32, x: f32, mut y: f32, iw: f32) -> f32 {
    let armed = a.privacy_armed.is_some_and(|t| t.elapsed().as_secs() < 3);
    let notes: [&str; 2] = if a.locked {
        ["This window was opened privately.", "It stays private until you close it."]
    } else if armed && a.private {
        ["Click the switch again", "to turn it off."]
    } else {
        ["Locks printing, sharing and copying.", "Blocks screen capture and cleans saved copies."]
    };
    y = group(a, k, x, y, iw, "Privacy", vec![row("Maximum privacy", &notes, Control::Switch(a.private, Cmd::Privacy))]);

    let style = defaults::get_u32("Style", DEFAULT_STYLE) as usize;
    let corners = defaults::get_u32("Corners", 0) as usize;
    let accent = defaults::get_u32("Accent", 0) as usize;
    let dots = ACCENTS.into_iter().enumerate()
        .map(|(i, hex)| ((i > 0).then(|| rgb(hex)), Cmd::Accent(i as u32), ACCENT_NAMES[i], accent == i))
        .collect();
    group(a, k, x, y, iw, "Appearance", vec![
        row("Style", &[], segments(&STYLES, style, |i| Cmd::Style(i as u32))),
        row("Theme", &[], segments(&["System", "Light", "Dark"], a.theme_mode as usize, |i| Cmd::Theme(i as u32))),
        row("Corners", &[], segments(&CORNERS, corners, |i| Cmd::Corners(i as u32))),
        row("Accent colour", &[], Control::Dots(dots)),
    ])
}

unsafe fn system(a: &mut App, k: f32, x: f32, mut y: f32, iw: f32) -> f32 {
    let (mine, total) = a.defaults;
    let status = if total == 0 { "Checking file types.".to_owned() } else { format!("{mine} of {total} formats open with Negah.") };
    let mut buttons = vec![("Set as default", Cmd::SetDefault, true)];
    if !a.private {
        buttons.push(("Uninstall", Cmd::Unregister, false));
    }
    let mut rows = vec![row("Default app", &[&status], Control::Buttons(buttons))];
    if a.previews_possible && !a.previews {
        rows.push(row("Video previews in Explorer", &[], Control::Buttons(vec![("Add", Cmd::Previews, false)])));
    }
    y = group(a, k, x, y, iw, "Files", rows);

    let menu = defaults::menu();
    let flip = |field: u8, on: bool| Control::Switch(on, Cmd::MenuSet(field, u8::from(!on)));
    let mut rows = vec![
        row("Open with Negah", &["Several chosen files make one playlist."], flip(0, menu.open)),
        row("Open privately with Negah", &["The same, in a private window."], flip(1, menu.private)),
    ];
    if menu.open || menu.private {
        rows.push(row("Show on", &[], segments(&["Both", "Photos", "Videos"], menu.on as usize, |i| Cmd::MenuSet(2, i))));
    }
    y = group(a, k, x, y, iw, "Right-click menu", rows);
    footnote(a, k, x, y, iw, &["On Windows 11, look under \"Show more options\"."])
}

unsafe fn video(a: &mut App, k: f32, x: f32, mut y: f32, iw: f32) -> f32 {
    let jumps = Control::Segments(
        JUMPS.into_iter().map(|n| (format!("{n} s"), Cmd::JumpBy(n))).collect(),
        JUMPS.into_iter().position(|n| n == a.step).unwrap_or(usize::MAX),
    );
    y = group(a, k, x, y, iw, "Playback", vec![row("Skip by", &["Arrows in full screen, J, L and the buttons."], jumps)]);

    let on = crate::resume::enabled();
    let places = match a.places {
        _ if a.private => "Paused while Maximum privacy is on.".to_owned(),
        0 => "Nothing is remembered at the moment.".to_owned(),
        1 => "1 video".to_owned(),
        n => format!("{n} videos"),
    };
    let forget = if on && a.places > 0 { Control::Buttons(vec![("Forget all", Cmd::ForgetPlaces, false)]) } else { Control::None };
    y = group(a, k, x, y, iw, "Continue where you left off", vec![
        row("Remember my place", &["For videos over a minute long."], Control::Switch(on, Cmd::ResumeSet(!on))),
        row("Remembered", &[&places], forget),
    ]);
    footnote(a, k, x, y, iw, &["No file names, paths or dates are stored.", "It stays on this PC, encrypted for your Windows account.", "Turning it off erases it."])
}

unsafe fn subtitles(a: &mut App, k: f32, x: f32, mut y: f32, iw: f32) -> f32 {
    // A preview over a dim "scene" that is light on one side, the hard case for reading.
    let stage = rect(x, y.round(), iw, 116.0 * k);
    a.gfx.blend(stage, 8.0 * k, rgb(0x20242C), rgb(0x8A93A3));
    a.gfx.dc.PushAxisAlignedClip(&stage, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
    let size = (240.0 * k * captions::SIZES[a.style.size as usize % 4].1 * 1.4).round();
    let text = "This is how subtitles look.\n\u{632}\u{6CC}\u{631}\u{646}\u{648}\u{6CC}\u{633} \u{627}\u{6CC}\u{646}\u{200C}\u{637}\u{648}\u{631} \u{62F}\u{6CC}\u{62F}\u{647} \u{645}\u{6CC}\u{200C}\u{634}\u{648}\u{62F}.";
    let sample = captions::Cue { text: text.into(), ..Default::default() };
    let down = if a.style.place == 2 { 0 } else { 2 };
    captions::paint(&a.gfx, &a.style, &sample, rect(x + 8.0 * k, stage.top + 6.0 * k, iw - 16.0 * k, 104.0 * k), (1, down), size, false, "");
    a.gfx.dc.PopAxisAlignedClip();
    y += 132.0 * k;

    let st = a.style.clone();
    let set = |field: u8| move |i: u8| Cmd::SubSet(field, i);
    let font = if st.file.is_empty() { st.font.clone() } else { format!("{} (your file)", st.font) };
    let colours = captions::COLOURS.into_iter().enumerate()
        .map(|(i, (name, hex))| (Some(rgb(hex)), Cmd::SubSet(captions::COLOUR, i as u8), name, st.colour as usize == i))
        .collect();
    y = group(a, k, x, y, iw, "Look", vec![
        row("Show subtitles", &[], Control::Switch(st.on, Cmd::SubSet(captions::ON, u8::from(!st.on)))),
        row("Font", &[], Control::Drop(font, Cmd::Pick(picker::FONT))),
        row("Size", &[], segments(&captions::SIZES.map(|s| s.0), st.size as usize, set(captions::SIZE))),
        row("Colour", &[], Control::Dots(colours)),
        row("Background", &[], segments(&captions::BACKS, st.back as usize, set(captions::BACK))),
        row("Weight", &[], segments(&["Regular", "Bold"], usize::from(st.bold), set(captions::BOLD))),
        row("Position", &[], segments(&captions::PLACES, st.place as usize, set(captions::PLACE))),
    ]);
    let code = captions::CODES[st.code as usize % captions::CODES.len()].0.to_owned();
    y = group(a, k, x, y, iw, "Files", vec![
        row("Follow the file's own style", &["Its italics, colours and places."], Control::Switch(st.own, Cmd::SubSet(captions::OWN, u8::from(!st.own)))),
        row("Encoding of old files", &["Only for files that are not Unicode."], Control::Drop(code, Cmd::Pick(picker::CODE))),
        row("Back to default", &["Font, size, colour and the rest."], Control::Buttons(vec![("Reset", Cmd::SubReset, false)])),
    ]);
    footnote(a, k, x, y, iw, &[
        "Tracks inside MKV, MP4 and Blu-ray files show up under CC.",
        "So does a file named like the video, also in a \"Subs\" folder.",
        "SRT, ASS, VTT, SUB/IDX, SUP, SMI, TTML, SBV: drop one, or use CC.",
    ])
}

unsafe fn keyboard(a: &mut App, k: f32, x: f32, mut y: f32, iw: f32) -> f32 {
    let key = |what: &str, keys: &'static str| row(what, &[], Control::Key(keys));
    y = group(a, k, x, y, iw, "Watching", vec![
        key("Play or pause", "Space"),
        key("Jump in a video, full screen", "\u{2190}  \u{2192}"),
        key("Jump back or forward", "J  L"),
        key("One frame back or forward", ",  ."),
        key("Volume and mute", "\u{2191}  \u{2193}  M"),
        key("Subtitles on or off", "C"),
        key("Subtitles earlier or later", "[  ]"),
        key("Fill the screen", "Z"),
        key("Pause and minimize, full screen", "B"),
        key("Close at once, full screen", "Top-right corner"),
        key("Tools, full screen", "Top-left corner"),
    ]);
    let mut rows = vec![
        key("Previous or next file", "\u{2190}  \u{2192}  PgUp  PgDn"),
        key("Full screen, back", "F11  Esc"),
        key("Zoom", "Mouse wheel"),
        key("Fit, actual size", "0  1"),
        key("Rotate, flip, crop", "R  H  C"),
        key("Info, filmstrip, slideshow", "I  T  F5"),
        key("Move to Recycle Bin", "Del"),
        key("Save a copy", "Ctrl+S"),
        key("Rename", "F2"),
    ];
    if !a.private {
        rows.push(key("Copy, print", "Ctrl+C  Ctrl+P"));
    }
    group(a, k, x, y, iw, "Files and view", rows)
}
