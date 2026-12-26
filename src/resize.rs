//! The "Resize image" dialog, and the typing it shares with the rename box.
use crate::{
    app::{App, Cmd, Drag, Modal},
    decode::{self, Image},
    draw::{field_box, hit, hot, pill, slider},
    editor,
    export::{self, Format, FORMATS},
    field::Field,
    gfx::*,
    jobs::{self, Kind},
    shell,
    theme::*,
};
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc,
};
use windows::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::KillTimer};

/// Largest side every offered format can hold (WebP's limit).
const MAX_SIDE: u32 = 16383;
const MAX_PIXELS: u64 = 120_000_000;

/// What the output depends on: width, height, format, JPEG quality.
type Want = (u32, u32, Format, u8);

pub struct Resize {
    id: u32,
    /// The picture as shown, rendered off the UI thread.
    source: Option<Arc<Image>>,
    size: (u32, u32),
    bytes: u64,
    ext: String,
    percent: bool,
    link: bool,
    width: Field,
    height: Field,
    /// 0: typing goes to the width, 1: to the height.
    focus: u8,
    /// Open drop-down list: 0 unit, 1 format.
    drop: Option<u8>,
    format: Format,
    quality: u8,
    pub slider: Rect,
    estimate: Option<(Want, Option<usize>)>,
    scaled: Option<Arc<Image>>,
    busy: bool,
}

impl Resize {
    fn new(size: (u32, u32), bytes: u64, ext: String) -> Resize {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let see_through = matches!(ext.as_str(), "gif" | "svg" | "svgz" | "ico");
        Resize {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            source: None,
            size,
            bytes,
            format: Format::of(&ext).unwrap_or(if see_through { Format::Png } else { Format::Jpeg }),
            ext,
            percent: false,
            link: true,
            width: Field::new(size.0.to_string()),
            height: Field::new(size.1.to_string()),
            focus: 0,
            drop: None,
            quality: 90,
            slider: rect(0.0, 0.0, 0.0, 0.0),
            estimate: None,
            scaled: None,
            busy: false,
        }
    }

    /// The new size in pixels, when both boxes hold a usable number.
    fn target(&self) -> Option<(u32, u32)> {
        let side = |f: &Field, src: u32| {
            let v: u64 = f.text.parse().ok()?;
            let px = if self.percent { (src as u64 * v + 50) / 100 } else { v };
            (1..=MAX_SIDE as u64).contains(&px).then_some(px as u32)
        };
        let (w, h) = (side(&self.width, self.size.0)?, side(&self.height, self.size.1)?);
        (w as u64 * h as u64 <= MAX_PIXELS).then_some((w, h))
    }

    fn want(&self) -> Option<Want> {
        let (w, h) = self.target()?;
        let quality = if self.format == Format::Jpeg { self.quality } else { 0 };
        Some((w, h, self.format, quality))
    }

    fn focused(&mut self) -> &mut Field {
        if self.focus == 0 {
            &mut self.width
        } else {
            &mut self.height
        }
    }

    /// With the proportions locked, the other box follows the one being typed in.
    fn follow(&mut self) {
        if !self.link {
            return;
        }
        let (from, a, b) = if self.focus == 0 { (&self.width, self.size.0, self.size.1) } else { (&self.height, self.size.1, self.size.0) };
        let text = match from.text.parse::<u64>() {
            Ok(v) if self.percent => v.to_string(),
            Ok(v) => ((v * b as u64 + a as u64 / 2) / a.max(1) as u64).max(1).to_string(),
            Err(_) => String::new(),
        };
        let mut other = Field::new(text);
        other.all = false;
        if self.focus == 0 {
            self.height = other;
        } else {
            self.width = other;
        }
    }

    fn set_percent(&mut self, percent: bool) {
        if percent == self.percent {
            return;
        }
        let (w, h) = self.target().unwrap_or(self.size);
        let value = |px: u32, src: u32| if percent { ((px as u64 * 100 + src as u64 / 2) / src.max(1) as u64).max(1).to_string() } else { px.to_string() };
        self.width = Field::new(value(w, self.size.0));
        self.height = Field::new(value(h, self.size.1));
        self.percent = percent;
    }
}

impl App {
    pub unsafe fn open_resize(&mut self) {
        if self.clip || self.editor.is_some() {
            return;
        }
        let Some(img) = self.image() else { return self.say("Still loading...") };
        if img.animated() {
            return self.say("Resizing works on still pictures");
        }
        let size = if self.turns % 2 == 1 { (img.h, img.w) } else { (img.w, img.h) };
        let Some(path) = self.path().cloned() else { return };
        let Some(make) = self.export() else { return };
        self.slideshow = false;
        let _ = KillTimer(self.hwnd, crate::app::TIMER_SLIDE);
        let bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
        let dialog = Resize::new(size, bytes, decode::ext(&path));
        let id = dialog.id;
        self.resize = Some(dialog);
        jobs::run(self.hwnd, Kind::Work, move || {
            let source = Arc::new(make());
            Box::new(move |a: &mut App| {
                if let Some(r) = a.resize.as_mut().filter(|r| r.id == id) {
                    r.source = Some(source);
                }
                a.estimate();
            })
        });
    }

    /// Encodes the result in the background to show its exact size. One job at a time;
    /// whatever changed meanwhile is picked up when it returns.
    pub fn estimate(&mut self) {
        let Some(r) = &mut self.resize else { return };
        let (Some(source), Some(want), false) = (r.source.clone(), r.want(), r.busy) else { return };
        if r.estimate.is_some_and(|e| e.0 == want) {
            return;
        }
        r.busy = true;
        let (id, ready) = (r.id, r.scaled.clone().filter(|s| (s.w, s.h) == (want.0, want.1)));
        jobs::run(self.hwnd, Kind::Work, move || {
            let scaled = ready.or_else(|| export::scale(&source, want.0, want.1).map(Arc::new));
            let bytes = scaled.as_ref().and_then(|s| export::encode(s, want.2, want.3)).map(|b| b.len());
            Box::new(move |a: &mut App| {
                if let Some(r) = a.resize.as_mut().filter(|r| r.id == id) {
                    (r.busy, r.scaled, r.estimate) = (false, scaled, Some((want, bytes)));
                    a.estimate();
                }
            })
        });
    }

    pub fn resize_save(&mut self) -> Option<Modal> {
        let r = self.resize.as_ref()?;
        let (source, (w, h)) = (r.source.clone()?, r.target()?);
        let (format, quality) = (r.format, r.quality);
        let make: editor::Make = Box::new(move || export::scale(&source, w, h).unwrap_or(Image { w: 0, h: 0, frames: Vec::new() }));
        Some(Modal::SaveAs { make, name: format!("{} resized", self.stem()), original: None, format, only: true, quality })
    }

    pub fn resize_click(&mut self, c: Cmd) {
        let Some(r) = &mut self.resize else { return };
        match c {
            Cmd::ResizeLink => {
                r.link = !r.link;
                r.follow();
            }
            Cmd::ResizeFocus(i) => {
                (r.focus, r.drop) = (i, None);
                r.focused().select_all();
            }
            Cmd::ResizeDrop(i) => r.drop = (i < 2 && r.drop != Some(i)).then_some(i),
            Cmd::ResizePick(i) => {
                match r.drop.take() {
                    Some(0) => r.set_percent(i == 1),
                    Some(1) => r.format = FORMATS[(i as usize).min(FORMATS.len() - 1)],
                    _ => {}
                }
            }
            _ => {}
        }
        self.estimate();
    }

    /// Escape closes an open list first, then the dialog.
    pub fn resize_escape(&mut self) -> bool {
        let Some(r) = &mut self.resize else { return false };
        if r.drop.take().is_none() {
            self.resize = None;
        }
        true
    }

    pub fn set_quality(&mut self, t: f32) {
        if let Some(r) = &mut self.resize {
            r.quality = 1 + (t.clamp(0.0, 1.0) * 99.0).round() as u8;
        }
        self.estimate();
    }

    pub fn grab_quality(&mut self, x: f32, y: f32) -> bool {
        let on = self.resize.as_ref().is_some_and(|r| r.drop.is_none() && r.format == Format::Jpeg && contains(&r.slider, x, y));
        if on {
            self.drag = Drag::Quality;
        }
        on
    }

    /// Changes the text box that has the keyboard: the rename box or a resize side.
    fn edit_field(&mut self, change: impl FnOnce(&mut Field)) {
        if let Some(f) = &mut self.rename {
            change(f);
        } else if let Some(r) = &mut self.resize {
            let before = r.focused().text.clone();
            change(r.focused());
            if r.focused().text != before {
                r.follow();
                self.estimate();
            }
        }
    }

    pub fn type_char(&mut self, code: u32) {
        // A list on screen takes the letters as its search.
        if self.pick != 0 {
            match char::from_u32(code) {
                _ if code == 8 => {
                    self.find.pop();
                }
                Some(c) if !c.is_control() && self.find.chars().count() < 40 => self.find.push(c),
                _ => return,
            }
            self.pick_scroll = 0.0;
            return;
        }
        if code == 8 {
            return self.edit_field(Field::backspace);
        }
        let Some(c) = char::from_u32(code).filter(|c| !c.is_control()) else { return };
        if self.rename.is_some() {
            self.edit_field(|f| f.insert(&c.to_string(), 200));
        } else if c.is_ascii_digit() {
            self.edit_field(|f| f.insert(&c.to_string(), 5));
        }
    }

    /// Keys while a text box is open. Returns a command for the caller to run.
    pub unsafe fn type_key(&mut self, vk: VIRTUAL_KEY, ctrl: bool) -> Option<Cmd> {
        let renaming = self.rename.is_some();
        match vk {
            VK_ESCAPE if renaming => self.rename = None,
            VK_ESCAPE => return Some(Cmd::Escape),
            VK_RETURN if renaming => self.commit_rename(),
            VK_RETURN => return Some(Cmd::ResizeSave),
            VK_TAB => {
                if let Some(r) = &mut self.resize {
                    r.focus ^= 1;
                    r.focused().select_all();
                }
            }
            VK_UP | VK_DOWN if !renaming => {
                let step: i64 = if vk == VK_UP { 1 } else { -1 };
                self.edit_field(|f| {
                    let v = f.text.parse::<i64>().unwrap_or(0);
                    *f = Field::new((v + step).clamp(1, MAX_SIDE as i64).to_string());
                });
            }
            VK_LEFT => self.edit_field(Field::left),
            VK_RIGHT => self.edit_field(Field::right),
            VK_HOME => self.edit_field(Field::home),
            VK_END => self.edit_field(Field::end),
            VK_DELETE => self.edit_field(Field::delete),
            VK_A if ctrl => self.edit_field(Field::select_all),
            VK_C if ctrl => {
                if let Some(f) = self.rename.as_ref().filter(|f| f.all && !self.private) {
                    shell::copy_text(self.hwnd, &f.text);
                }
            }
            VK_V if ctrl => {
                let text = shell::paste_text(self.hwnd);
                if renaming {
                    self.edit_field(|f| f.insert(&text, 200));
                } else {
                    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
                    self.edit_field(|f| f.insert(&digits, 5));
                }
            }
            _ => {}
        }
        None
    }
}

fn file_size(bytes: u64) -> String {
    if bytes < 1 << 20 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1 << 20) as f64)
    }
}

unsafe fn dropdown(a: &mut App, k: f32, r: Rect, label: &str, cmd: Cmd) {
    a.gfx.round(r, 4.0 * k, a.theme.surface);
    if hot(a, &r) {
        a.gfx.round(r, 4.0 * k, a.theme.hover);
    }
    a.gfx.border(r, 4.0 * k, a.theme.stroke, 1.0);
    a.gfx.text(label, rect(r.left + 12.0 * k, r.top, width(&r) - 36.0 * k, height(&r)), 14.0 * k, a.theme.text, Align::Left);
    a.gfx.icon(0xE70D, rect(r.right - 28.0 * k, r.top, 20.0 * k, height(&r)), 10.0 * k, a.theme.text2);
    hit(a, r, cmd, "");
}

pub unsafe fn draw(a: &mut App, k: f32, w: f32, h: f32) {
    let Some(r) = &a.resize else { return };
    // The whole dialog always fits, however small the window.
    let k = k.min((h - 12.0) / 452.0).min((w - 12.0) / 480.0).max(0.1);
    let (percent, link, focus, drop, format, quality) = (r.percent, r.link, r.focus, r.drop, r.format, r.quality);
    let (wide, tall) = (r.width.clone(), r.height.clone());
    let (size, bytes, ext, target) = (r.size, r.bytes, r.ext.clone(), r.target());
    let ready = r.source.is_some() && target.is_some();
    let new_bytes = r.estimate.filter(|e| Some(e.0) == r.want()).map(|e| e.1);

    let all = rect(0.0, 0.0, w, h);
    a.gfx.fill(all, alpha(BLACK, 0.5));
    hit(a, all, Cmd::Block, "");
    let p = rect(((w - 480.0 * k) / 2.0).round(), ((h - 452.0 * k) / 2.0).round(), 480.0 * k, 452.0 * k);
    a.gfx.round(p, 8.0 * k, a.theme.bar);
    a.gfx.border(p, 8.0 * k, a.theme.stroke, 1.0);
    // A click on the panel itself only closes an open list.
    hit(a, p, Cmd::ResizeDrop(2), "");

    let x = p.left + 28.0 * k;
    let at = |dx: f32, dy: f32, cw: f32, ch: f32| rect((x + dx * k).round(), (p.top + dy * k).round(), cw * k, ch * k);
    a.gfx.bold("Resize", at(0.0, 18.0, 300.0, 30.0), 20.0 * k, a.theme.text, Align::Left);

    let unit = if percent { "%" } else { "px" };
    a.gfx.bold("Unit", at(0.0, 64.0, 150.0, 32.0), 14.0 * k, a.theme.text, Align::Left);
    let unit_box = at(170.0, 64.0, 190.0, 32.0);
    dropdown(a, k, unit_box, if percent { "Percentage" } else { "Pixels" }, Cmd::ResizeDrop(0));
    for (i, (label, field, top)) in [("Width", &wide, 114.0), ("Height", &tall, 160.0)].into_iter().enumerate() {
        a.gfx.bold(&format!("{label}  ({unit})"), at(0.0, top, 150.0, 32.0), 14.0 * k, a.theme.text, Align::Left);
        let b = at(170.0, top, 190.0, 32.0);
        field_box(a, k, b, field, focus == i as u8);
        hit(a, b, Cmd::ResizeFocus(i as u8), "");
    }
    // The bracket tying both sides to the lock.
    for (from, to) in [((364.0, 130.0), (384.0, 130.0)), ((364.0, 176.0), (384.0, 176.0)), ((384.0, 130.0), (384.0, 176.0)), ((384.0, 153.0), (392.0, 153.0))] {
        a.gfx.line(x + from.0 * k, p.top + from.1 * k, x + to.0 * k, p.top + to.1 * k, a.theme.text3, 1.0);
    }
    let lock = at(392.0, 137.0, 32.0, 32.0);
    a.gfx.round(lock, 4.0 * k, if link { a.theme.accent } else { a.theme.surface });
    if hot(a, &lock) {
        a.gfx.round(lock, 4.0 * k, a.theme.hover);
    }
    a.gfx.icon(0xE71B, lock, 15.0 * k, if link { a.theme.on_accent } else { a.theme.text });
    hit(a, lock, Cmd::ResizeLink, "Keep proportions");

    a.gfx.bold("File extension", at(0.0, 206.0, 170.0, 24.0), 14.0 * k, a.theme.text, Align::Left);
    let format_box = at(0.0, 232.0, 170.0, 32.0);
    dropdown(a, k, format_box, format.name(), Cmd::ResizeDrop(1));
    let track = at(200.0, 232.0, 220.0, 32.0);
    if format == Format::Jpeg {
        let grade = match quality {
            90.. => "Best",
            70.. => "High",
            40.. => "Medium",
            _ => "Low",
        };
        a.gfx.bold(&format!("Quality  {quality}% ({grade})"), at(200.0, 206.0, 224.0, 24.0), 14.0 * k, a.theme.text, Align::Left);
        slider(a, k, track, (quality - 1) as f32 / 99.0, a.theme.stroke);
        if let Some(r) = &mut a.resize {
            r.slider = track;
        }
        hit(a, track, Cmd::Block, "");
    } else {
        a.gfx.text("Lossless: every pixel is kept", track, 12.0 * k, a.theme.text2, Align::Left);
    }

    let info = at(0.0, 284.0, 424.0, 76.0);
    a.gfx.round(info, 6.0 * k, a.theme.surface);
    let new_dims = target.map_or("Enter a valid size".to_owned(), |(w, h)| format!("{w} x {h} pixels"));
    let new_size = match new_bytes {
        Some(Some(n)) => file_size(n as u64),
        Some(None) => "Not possible".to_owned(),
        None if target.is_some() => "Calculating...".to_owned(),
        None => String::new(),
    };
    let rows = [
        ("Current", format!("{} x {} pixels", size.0, size.1), file_size(bytes), format!(".{ext}")),
        ("New", new_dims, new_size, format!(".{}", format.ext())),
    ];
    for (i, (name, dims, weight, kind)) in rows.into_iter().enumerate() {
        let y = 294.0 + i as f32 * 30.0;
        a.gfx.bold(name, at(16.0, y, 90.0, 26.0), 14.0 * k, a.theme.text, Align::Left);
        a.gfx.text(&dims, at(110.0, y, 170.0, 26.0), 14.0 * k, a.theme.text, Align::Left);
        a.gfx.text(&weight, at(282.0, y, 90.0, 26.0), 14.0 * k, a.theme.text, Align::Left);
        a.gfx.text(&kind, at(374.0, y, 46.0, 26.0), 14.0 * k, a.theme.text2, Align::Left);
    }

    let save = at(0.0, 388.0, 208.0, 38.0);
    if ready {
        pill(a, k, save, "Save", Cmd::ResizeSave, true);
    } else {
        a.gfx.round(save, 4.0 * k, a.theme.surface);
        a.gfx.text("Save", save, 14.0 * k, a.theme.text3, Align::Center);
    }
    pill(a, k, at(216.0, 388.0, 208.0, 38.0), "Cancel", Cmd::ResizeCancel, false);

    // An open list is drawn last, so it lies over everything.
    if let Some(open) = drop {
        let (under, names, chosen): (Rect, Vec<&str>, usize) = if open == 0 {
            (unit_box, vec!["Pixels", "Percentage"], percent as usize)
        } else {
            (format_box, FORMATS.iter().map(|f| f.name()).collect(), FORMATS.iter().position(|f| *f == format).unwrap_or(0))
        };
        let list = rect(under.left, under.bottom + 4.0 * k, width(&under), names.len() as f32 * 30.0 * k + 8.0 * k);
        a.gfx.round(list, 6.0 * k, a.theme.surface);
        a.gfx.border(list, 6.0 * k, a.theme.stroke, 1.0);
        hit(a, list, Cmd::Block, "");
        for (i, name) in names.into_iter().enumerate() {
            let row = rect(list.left + 4.0 * k, list.top + 4.0 * k + i as f32 * 30.0 * k, width(&list) - 8.0 * k, 28.0 * k);
            if i == chosen || hot(a, &row) {
                a.gfx.round(row, 4.0 * k, a.theme.hover);
            }
            if i == chosen {
                a.gfx.fill(rect(row.left, row.top + 7.0 * k, 3.0 * k, 14.0 * k), a.theme.accent);
            }
            a.gfx.text(name, rect(row.left + 12.0 * k, row.top, width(&row) - 16.0 * k, height(&row)), 14.0 * k, a.theme.text, Align::Left);
            hit(a, row, Cmd::ResizePick(i as u8), "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_follow_each_other_and_units_convert() {
        let mut r = Resize::new((2048, 1365), 0, "jpg".into());
        r.width = Field::new("1024".into());
        r.follow();
        assert_eq!(r.target(), Some((1024, 683)));
        r.set_percent(true);
        assert_eq!((r.width.text.as_str(), r.target()), ("50", Some((1024, 683))));
        r.focus = 1;
        r.height = Field::new("200".into());
        r.follow();
        assert_eq!(r.target(), Some((4096, 2730)));
        r.height = Field::new(String::new());
        r.follow();
        assert_eq!(r.target(), None);
    }
}
