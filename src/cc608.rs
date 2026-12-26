//! Closed captions (CEA-608), as broadcasters and discs carry them: two bytes with every
//! picture, in a track of their own or tucked into the picture data itself.
use crate::captions::{markup, Cue, Pen, Script, MOST_CUES};

const ROWS: usize = 15;
const COLS: usize = 32;
const COLOURS: [&str; 7] = ["", "#00FF00", "#5C7CFF", "#00FFFF", "#FF5050", "#FFFF00", "#FF60FF"];

#[derive(Clone, Copy, Default, PartialEq)]
struct Cell {
    ch: char,
    colour: u8,
    italic: bool,
}

type Screen = [[Cell; COLS]; ROWS];
const BLANK: Screen = [[Cell { ch: '\0', colour: 0, italic: false }; COLS]; ROWS];

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    PopOn,
    RollUp(usize),
    PaintOn,
    /// The text service, which is not captions.
    Text,
}

struct Channel {
    shown: Screen,
    hidden: Screen,
    mode: Mode,
    row: usize,
    col: usize,
    colour: u8,
    italic: bool,
    /// When the words now being typed straight onto the screen began, and the last one.
    typing: Option<(f64, f64)>,
    /// The line on screen: since when, its markup, and where it sits.
    now: Option<(f64, String, u8)>,
    cues: Vec<Cue>,
}

impl Default for Channel {
    fn default() -> Self {
        Channel { shown: BLANK, hidden: BLANK, mode: Mode::PopOn, row: ROWS - 1, col: 0, colour: 0, italic: false, typing: None, now: None, cues: Vec::new() }
    }
}

/// The screen as marked-up lines, and the numpad place it asks for.
fn words(screen: &Screen) -> (String, u8) {
    let (mut out, mut lowest) = (String::new(), 0);
    for (r, row) in screen.iter().enumerate() {
        let inked = |c: &Cell| c.ch != '\0' && c.ch != ' ';
        let (Some(first), Some(last)) = (row.iter().position(inked), row.iter().rposition(inked)) else { continue };
        if !out.is_empty() {
            out.push('\n');
        }
        lowest = r;
        let mut look = (0, false);
        for cell in &row[first..=last] {
            let wanted = (cell.colour, cell.italic);
            if cell.ch != '\0' && wanted != look {
                if look.1 {
                    out += "</i>";
                }
                if look.0 != 0 {
                    out += "</font>";
                }
                if wanted.0 != 0 {
                    out += &format!("<font color=\"{}\">", COLOURS[usize::from(wanted.0).min(6)]);
                }
                if wanted.1 {
                    out += "<i>";
                }
                look = wanted;
            }
            match cell.ch {
                '&' => out += "&amp;",
                '<' => out += "&lt;",
                '\0' => out.push(' '),
                c => out.push(c),
            }
        }
        if look.1 {
            out += "</i>";
        }
        if look.0 != 0 {
            out += "</font>";
        }
    }
    let align = if !out.is_empty() && lowest < 6 { 8 } else { 0 };
    (out, align)
}

impl Channel {
    fn buffer(&mut self) -> &mut Screen {
        if self.mode == Mode::PopOn { &mut self.hidden } else { &mut self.shown }
    }

    fn put(&mut self, ch: char, t: f64) {
        if self.mode == Mode::Text {
            return;
        }
        let cell = Cell { ch, colour: self.colour, italic: self.italic };
        let (row, col) = (self.row, self.col);
        self.buffer()[row][col] = cell;
        self.col = (col + 1).min(COLS - 1);
        if self.mode != Mode::PopOn {
            self.typing = Some((self.typing.map_or(t, |x| x.0), t));
        }
    }

    fn close(&mut self, t: f64) {
        let Some((start, text, align)) = self.now.take() else { return };
        let mut cue = markup(&text, Pen::default(), &Script::default());
        (cue.start, cue.end, cue.align) = (start, t.min(start + 16.0), align);
        if !cue.text.is_empty() && cue.end > start + 0.03 && self.cues.len() < MOST_CUES {
            self.cues.push(cue);
        }
    }

    /// The screen changed at `t`.
    fn show(&mut self, t: f64) {
        let (text, align) = words(&self.shown);
        if self.now.as_ref().map_or("", |n| n.1.as_str()) == text {
            return;
        }
        self.close(t);
        if !text.is_empty() {
            self.now = Some((t, text, align));
        }
    }

    /// What was typed onto the screen counts from when its first letter arrived.
    fn flush(&mut self) {
        if let Some((since, _)) = self.typing.take() {
            self.show(since);
        }
    }

    /// Starts a new roll-up base row, taking the window's lines along.
    fn base(&mut self, row: usize) {
        if let Mode::RollUp(n) = self.mode {
            if row != self.row {
                let old = self.shown;
                self.shown = BLANK;
                for i in 0..n {
                    if let (Some(from), Some(to)) = (self.row.checked_sub(i), row.checked_sub(i)) {
                        self.shown[to] = old[from];
                    }
                }
            }
        }
        self.row = row;
    }

    fn command(&mut self, code: u8, t: f64) {
        match code {
            0x20 => {
                self.flush();
                self.mode = Mode::PopOn;
            }
            0x21 => {
                self.col = self.col.saturating_sub(1);
                let (row, col) = (self.row, self.col);
                self.buffer()[row][col] = Cell::default();
            }
            0x24 => {
                let (row, col) = (self.row, self.col);
                self.buffer()[row][col..].fill(Cell::default());
            }
            0x25..=0x27 => {
                self.flush();
                if !matches!(self.mode, Mode::RollUp(_)) {
                    (self.shown, self.hidden, self.row) = (BLANK, BLANK, ROWS - 1);
                    self.show(t);
                }
                self.mode = Mode::RollUp(usize::from(code - 0x23));
                self.col = 0;
            }
            0x29 => {
                self.flush();
                self.mode = Mode::PaintOn;
            }
            0x2A | 0x2B => {
                self.flush();
                self.mode = Mode::Text;
            }
            0x2C => {
                self.flush();
                self.shown = BLANK;
                self.show(t);
            }
            0x2D => {
                if let Mode::RollUp(n) = self.mode {
                    self.flush();
                    let top = (self.row + 1).saturating_sub(n);
                    for r in top..self.row {
                        self.shown[r] = self.shown[r + 1];
                    }
                    self.shown[self.row] = [Cell::default(); COLS];
                    self.col = 0;
                }
            }
            0x2E => self.hidden = BLANK,
            0x2F => {
                self.flush();
                std::mem::swap(&mut self.shown, &mut self.hidden);
                self.mode = Mode::PopOn;
                self.show(t);
            }
            _ => {}
        }
    }

    fn control(&mut self, a: u8, b: u8, t: f64) {
        match (a, b) {
            (_, 0x40..=0x7F) => {
                let first = [11, 1, 3, 12, 14, 5, 7, 9][usize::from(a & 7)];
                let row = (first + usize::from(b >> 5 & 1) - 1).min(ROWS - 1);
                self.base(row);
                let style = (b & 0x1E) >> 1;
                (self.colour, self.italic, self.col) = match style {
                    0..=6 => (style, false, 0),
                    7 => (0, true, 0),
                    _ => (0, false, usize::from(style - 8) * 4),
                };
            }
            (0x14 | 0x15, 0x20..=0x2F) => self.command(b, t),
            (0x17, 0x21..=0x23) => self.col = (self.col + usize::from(b - 0x20)).min(COLS - 1),
            (0x11, 0x20..=0x2F) => {
                self.put(' ', t);
                match (b & 0x0E) >> 1 {
                    7 => self.italic = true,
                    colour => (self.colour, self.italic) = (colour, false),
                }
            }
            (0x11, 0x39) => self.col = (self.col + 1).min(COLS - 1),
            (0x11, 0x30..=0x3F) => {
                const SPECIAL: &str = "®°½¿™¢£♪à èâêîôû";
                self.put(SPECIAL.chars().nth(usize::from(b - 0x30)).unwrap_or(' '), t);
            }
            // Accented letters arrive after a plain stand-in, which they replace.
            (0x12 | 0x13, 0x20..=0x3F) => {
                const WEST: &str = "ÁÉÓÚÜü‘¡*'—©℠•“”ÀÂÇÈÊËëÎÏïÔÙùÛ«»";
                const NORTH: &str = "ÃãÍÌìÒòÕõ{}\\^_|~ÄäÖöß¥¤│ÅåØø┌┐└┘";
                let set = if a == 0x12 { WEST } else { NORTH };
                self.col = self.col.saturating_sub(1);
                self.put(set.chars().nth(usize::from(b - 0x20)).unwrap_or(' '), t);
            }
            _ => {}
        }
    }
}

fn letter(b: u8) -> char {
    match b {
        0x2A => 'á',
        0x5C => 'é',
        0x5E => 'í',
        0x5F => 'ó',
        0x60 => 'ú',
        0x7B => 'ç',
        0x7C => '÷',
        0x7D => 'Ñ',
        0x7E => 'ñ',
        0x7F => '█',
        _ => char::from(b),
    }
}

/// One of the two byte streams: field 1 holds CC1 and CC2, field 2 holds CC3 and CC4.
#[derive(Default)]
struct Field {
    channels: [Channel; 2],
    current: usize,
    last: Option<(u8, u8)>,
    /// Programme information shares field 2 and is not captions.
    info: bool,
}

impl Field {
    fn feed(&mut self, second: bool, t: f64, a: u8, b: u8) {
        let (a, b) = (a & 0x7F, b & 0x7F);
        if a == 0 && b == 0 {
            return;
        }
        for c in &mut self.channels {
            if c.typing.is_some_and(|x| t - x.1 > 1.5) {
                c.flush();
            }
        }
        if second && (0x01..=0x0F).contains(&a) {
            self.info = a != 0x0F;
            return;
        }
        if (0x10..=0x1F).contains(&a) {
            self.info = false;
            // Control codes are sent twice; the echo is dropped.
            if self.last.take() == Some((a, b)) {
                return;
            }
            self.last = Some((a, b));
            self.current = usize::from(a >> 3 & 1);
            self.channels[self.current].control(a & 0xF7, b, t);
        } else {
            self.last = None;
            if !self.info {
                for x in [a, b].into_iter().filter(|x| *x >= 0x20) {
                    self.channels[self.current].put(letter(x), t);
                }
            }
        }
    }
}

#[derive(Default)]
pub struct Captions {
    fields: [Box<Field>; 2],
    /// Pairs wait here until no earlier picture can still arrive.
    waiting: Vec<(f64, bool, u8, u8)>,
    newest: f64,
    last: f64,
}

impl Captions {
    /// A byte pair of field 1 or 2 shown at `t`; pictures may arrive out of order.
    pub fn pair(&mut self, t: f64, second: bool, a: u8, b: u8) {
        self.waiting.push((t, second, a, b));
        self.newest = self.newest.max(t);
        if self.waiting.len() > 240 {
            self.release(self.newest - 1.0);
        }
    }

    /// The `cc_data` of an ATSC A/53 block: a count, a spare byte, then triplets.
    pub fn data(&mut self, t: f64, d: &[u8]) {
        let Some(&flags) = d.first() else { return };
        if flags & 0x40 == 0 {
            return;
        }
        for c in d.get(2..).unwrap_or_default().chunks_exact(3).take(usize::from(flags & 0x1F)) {
            // Types 2 and 3 belong to the newer 708 captions.
            if c[0] & 0x04 != 0 && c[0] & 0x02 == 0 {
                self.pair(t, c[0] & 1 != 0, c[1], c[2]);
            }
        }
    }

    fn release(&mut self, until: f64) {
        self.waiting.sort_by(|a, b| a.0.total_cmp(&b.0));
        let n = self.waiting.partition_point(|w| w.0 <= until);
        for (t, second, a, b) in self.waiting.drain(..n) {
            self.last = self.last.max(t);
            self.fields[usize::from(second)].feed(second, t, a, b);
        }
    }

    pub fn finish(&mut self) {
        self.release(f64::MAX);
        let end = self.last + 4.0;
        for c in self.fields.iter_mut().flat_map(|f| f.channels.iter_mut()) {
            c.flush();
            c.close(end);
        }
    }

    /// (channel number 1..=4, its lines so far) for each channel that said anything.
    pub fn channels(&self) -> impl Iterator<Item = (u64, &[Cue])> {
        self.fields.iter().enumerate().flat_map(|(f, field)| field.channels.iter().enumerate().map(move |(c, ch)| ((f * 2 + c + 1) as u64, ch.cues.as_slice()))).filter(|c| !c.1.is_empty())
    }
}

/// The captions inside an SEI message list (H.264 and HEVC), NAL header already removed.
fn sei(nal: &[u8], out: &mut Vec<u8>) {
    // Undo the bytes added so the data never looks like a start code.
    let mut d = Vec::with_capacity(nal.len());
    for &b in nal {
        if b == 3 && d.ends_with(&[0, 0]) {
            continue;
        }
        d.push(b);
    }
    let mut at = 0;
    let number = |at: &mut usize| {
        let mut n = 0usize;
        while let Some(&b) = d.get(*at) {
            *at += 1;
            n += usize::from(b);
            if b != 0xFF {
                return Some(n);
            }
        }
        None
    };
    while at + 2 < d.len() {
        let (Some(kind), Some(size)) = (number(&mut at), number(&mut at)) else { break };
        let Some(body) = at.checked_add(size).and_then(|end| d.get(at..end)) else { break };
        // Registered user data: United States, ATSC, "GA94", captions.
        if kind == 4 && body.starts_with(&[0xB5, 0, 0x31]) && body.get(3..8) == Some(b"GA94\x03") {
            out.extend_from_slice(&body[8..]);
        }
        at += size;
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Picture {
    Mpeg2,
    H264,
    Hevc,
}

impl Picture {
    /// Whether a NAL unit starting with `head` carries messages, or is already the picture.
    pub fn nal(self, head: u8) -> (bool, bool) {
        match self {
            Picture::H264 => (head & 0x1F == 6, matches!(head & 0x1F, 1..=5)),
            Picture::Hevc => (matches!(head >> 1 & 0x3F, 39 | 40), head >> 1 & 0x3F < 32),
            Picture::Mpeg2 => (head == 0xB2, (0x01..=0xAF).contains(&head)),
        }
    }

    /// The caption block of one NAL unit (or MPEG-2 user data), appended to `out`.
    pub fn read(self, unit: &[u8], out: &mut Vec<u8>) {
        match self {
            Picture::H264 => sei(unit.get(1..).unwrap_or_default(), out),
            Picture::Hevc => sei(unit.get(2..).unwrap_or_default(), out),
            Picture::Mpeg2 => {
                if unit.get(1..6) == Some(b"GA94\x03") {
                    out.extend_from_slice(&unit[6..]);
                }
            }
        }
    }

    /// The caption block at the front of one picture given as start-code separated units.
    pub fn scan(self, es: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let start = |from: usize| es.get(from..).and_then(|e| e.windows(3).position(|w| w == [0, 0, 1])).map(|p| from + p + 3);
        let mut at = start(0);
        while let Some(begin) = at {
            let Some(&head) = es.get(begin) else { break };
            let (message, picture) = self.nal(head);
            if picture {
                break;
            }
            at = start(begin);
            if message {
                let end = at.map_or(es.len(), |n| n - 3);
                self.read(&es[begin..end], &mut out);
            }
        }
        out
    }
}
