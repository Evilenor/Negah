//! A card with a list to choose from: the subtitle font, every subtitle track of a video,
//! or the encoding of old subtitle files. Typing narrows the list.
use crate::{app::*, captions, chrome::{begin_scroll, end_scroll}, draw::*, gfx::*, theme::*};

pub const FONT: u8 = 1;
pub const TRACK: u8 = 2;
pub const CODE: u8 = 3;
const ROW: f32 = 34.0;

/// Fonts that read well under a video, offered near the top when they are installed.
const RECOMMENDED: [&str; 7] = ["Tahoma", "Arial", "Verdana", "Calibri", "Trebuchet MS", "Vazirmatn", "IRANSansX"];

/// What a list offers, in the order shown: what to choose, its name, whether it is the choice,
/// and a word on why it stands where it does.
fn names(a: &App) -> Vec<(u32, String, bool, &'static str)> {
    match a.pick {
        FONT => {
            let chosen = |i: usize| a.style.file.is_empty() && a.families[i] == a.style.font;
            let at = |name: &str| a.families.iter().position(|f| f == name);
            // The default and the one in use come first, so a wrong pick is easy to take back.
            let first = at(captions::DEFAULT_FONT).map(|i| (i, "Default")).into_iter()
                .chain((0..a.families.len()).find(|&i| chosen(i)).map(|i| (i, "In use")))
                .chain(RECOMMENDED.iter().filter_map(|n| at(n)).map(|i| (i, "Recommended")));
            let mut order: Vec<(usize, &'static str)> = Vec::new();
            for (i, tag) in first {
                if !order.iter().any(|o| o.0 == i) {
                    order.push((i, tag));
                }
            }
            let rest: Vec<_> = (0..a.families.len()).filter(|i| !order.iter().any(|o| o.0 == *i)).map(|i| (i, "")).collect();
            order.extend(rest);
            order.into_iter().map(|(i, tag)| (i as u32, a.families[i].clone(), chosen(i), tag)).collect()
        }
        TRACK => {
            let usual = a.usual_track();
            a.listed_tracks().into_iter()
                .map(|i| (i as u32, a.tracks[i].name.clone(), a.track == Some(i), if Some(i) == usual { "Default" } else { "" }))
                .collect()
        }
        CODE => captions::CODES.iter().enumerate()
            .map(|(i, c)| (i as u32, c.0.to_owned(), a.style.code as usize == i, if i == 0 { "Default" } else { "" }))
            .collect(),
        _ => Vec::new(),
    }
}

/// The entries matching what was typed.
pub fn entries(a: &App) -> Vec<(u32, String, bool, &'static str)> {
    let find = a.find.to_lowercase();
    names(a).into_iter().filter(|e| find.is_empty() || e.1.to_lowercase().contains(&find)).collect()
}

/// Where to scroll when a list opens. The font list starts at its default; the others show the choice.
pub fn start(a: &App, k: f32) -> f32 {
    if a.pick == FONT {
        return 0.0;
    }
    let at = names(a).iter().position(|e| e.2).unwrap_or(0);
    (at.saturating_sub(3) as f32 * ROW * k).round()
}

pub unsafe fn draw(a: &mut App, k: f32, w: f32, h: f32) {
    if a.pick == 0 {
        return;
    }
    let all = rect(0.0, (TITLE_H * k).round(), w, h);
    a.gfx.fill(all, alpha(BLACK, 0.45));
    hit(a, all, Cmd::Pick(0), "");
    let list = entries(a);
    let row = (ROW * k).round();
    let footer = if a.pick == FONT { 52.0 * k } else { 10.0 * k };
    // The height follows the whole list, so the card holds still while typing.
    let wanted = 92.0 * k + row * names(a).len().max(1) as f32 + footer;
    let (mut mw, mh) = ((440.0 * k).min(w - 24.0 * k), wanted.min(560.0 * k).min(h - 56.0 * k));
    // In full screen the top right corner belongs to the hidden close button: a card tall
    // enough to reach up there stays clear of it sideways.
    if a.full && (h - mh) / 2.0 + 16.0 * k < 64.0 * k {
        mw = mw.min(w - 128.0 * k);
    }
    let r = rect(((w - mw) / 2.0).round(), ((h - mh) / 2.0 + 16.0 * k).round(), mw, mh);
    a.gfx.round(r, 8.0 * k, a.theme.bar);
    a.gfx.border(r, 8.0 * k, a.theme.stroke, 1.0);
    hit(a, r, Cmd::Block, "");

    let title = match a.pick {
        FONT => "Subtitle font",
        TRACK => "Subtitles",
        _ => "Encoding of old subtitle files",
    };
    a.gfx.bold(title, rect(r.left + 16.0 * k, r.top + 10.0 * k, mw - 72.0 * k, 28.0 * k), 16.0 * k, a.theme.text, Align::Left);
    button(a, k, rect(r.right - 42.0 * k, r.top + 8.0 * k, 32.0 * k, 32.0 * k), 0xE8BB, Cmd::Pick(0), "Close (Esc)", false, a.theme.text);
    let field = rect(r.left + 12.0 * k, r.top + 48.0 * k, mw - 24.0 * k, 32.0 * k);
    a.gfx.round(field, 4.0 * k, a.theme.surface);
    a.gfx.border(field, 4.0 * k, a.theme.stroke, 1.0);
    let typed = rect(field.left + 10.0 * k, field.top, width(&field) - 20.0 * k, height(&field));
    if a.find.is_empty() {
        a.gfx.text("Type to search", typed, 13.0 * k, a.theme.text3, Align::Left);
    } else {
        a.gfx.text(&a.find, typed, 13.0 * k, a.theme.text, Align::Left);
    }

    let view = rect(r.left + 1.0, r.top + 88.0 * k, mw - 2.0, (mh - 88.0 * k - footer).max(row));
    let content = row * list.len().max(1) as f32;
    let behind = std::mem::replace(&mut a.panel_scroll, a.pick_scroll);
    let mark = begin_scroll(a, view, content);
    let mut y = view.top - mark.0;
    if list.is_empty() {
        a.gfx.text("Nothing matches", rect(view.left, y, width(&view), row), 13.0 * k, a.theme.text2, Align::Center);
    }
    for (i, name, chosen, tag) in list {
        if y + row > view.top && y < view.bottom {
            let cell = rect(r.left + 8.0 * k, y, mw - 16.0 * k, row - 2.0 * k);
            if hot(a, &cell) && hot(a, &view) {
                a.gfx.round(cell, 4.0 * k, a.theme.hover);
            }
            if chosen {
                a.gfx.icon(0xE73E, rect(cell.left, cell.top, 30.0 * k, height(&cell)), 13.0 * k, a.theme.accent);
            }
            let room = width(&cell) - 40.0 * k;
            let label = if a.pick == FONT { room * 0.56 } else { room };
            let said = if tag.is_empty() { 0.0 } else { a.gfx.measure(tag, 11.0 * k, false) + 14.0 * k };
            a.gfx.text(&name, rect(cell.left + 32.0 * k, cell.top, label - said, height(&cell)), 13.0 * k, a.theme.text, Align::Left);
            if !tag.is_empty() {
                a.gfx.text(tag, rect(cell.left + 32.0 * k + label - said, cell.top, said - 8.0 * k, height(&cell)), 11.0 * k, a.theme.text3, Align::Right);
            }
            if a.pick == FONT {
                let sample = rect(cell.left + 32.0 * k + label, cell.top, room - label, height(&cell));
                a.gfx.sample("Abc \u{633}\u{644}\u{627}\u{645}", &name, sample, 15.0 * k, a.theme.text2);
            }
            hit(a, cell, Cmd::Choose(i), "");
        }
        y += row;
    }
    end_scroll(a, k, view, content, mark);
    a.pick_scroll = std::mem::replace(&mut a.panel_scroll, behind);
    if a.pick == FONT {
        pill(a, k, rect(r.left + 12.0 * k, r.bottom - 42.0 * k, mw - 24.0 * k, 32.0 * k), "Use a font file of your own\u{2026}", Cmd::FontFile, false);
    }
}
