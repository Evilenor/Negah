//! Subtitles: the text and picture formats people actually have, in any language and
//! encoding, from a file beside the video or from inside it, and how they are drawn.
use crate::{app::*, chrome::{line, sheet}, defaults, draw::*, gfx::*, pictures, theme::*};
use std::{path::{Path, PathBuf}, sync::Arc};

pub const EXTS: [&str; 13] = ["srt", "vtt", "ass", "ssa", "sub", "idx", "sup", "smi", "sami", "ttml", "dfxp", "sbv", "mpl"];
const LARGEST: u64 = 10 << 20;
const LARGEST_PICTURES: u64 = 200 << 20;
pub const MOST_CUES: usize = 30_000;
const MOST_FILES: usize = 8;

pub const SIZES: [(&str, f32); 4] = [("Small", 0.040), ("Medium", 0.052), ("Large", 0.065), ("Huge", 0.082)];
pub const COLOURS: [(&str, u32); 4] = [("White", 0xFFFFFF), ("Yellow", 0xFFE14D), ("Cyan", 0x7FE7FF), ("Green", 0x9BF28A)];
pub const BACKS: [&str; 3] = ["Outline", "Shade", "Box"];
pub const PLACES: [&str; 3] = ["Bottom", "Raised", "Top"];
pub const DEFAULT_FONT: &str = "Segoe UI";
/// Encodings for old files that are not Unicode: the name shown and the label it goes by.
pub const CODES: [(&str, &str); 16] = [
    ("Auto detect", ""), ("Persian, Arabic", "windows-1256"), ("Western European", "windows-1252"), ("Cyrillic", "windows-1251"),
    ("Central European", "windows-1250"), ("Cyrillic (KOI8-R)", "koi8-r"), ("Greek", "windows-1253"), ("Turkish", "windows-1254"),
    ("Hebrew", "windows-1255"), ("Baltic", "windows-1257"), ("Vietnamese", "windows-1258"), ("Thai", "windows-874"),
    ("Japanese", "shift_jis"), ("Chinese, simplified", "gb18030"), ("Chinese, traditional", "big5"), ("Korean", "euc-kr"),
];

/// Codes that files and containers use, the locale the letters are shaped for, and the name.
const LANGUAGES: &[(&str, &str, &str)] = &[
    ("fa per fas farsi persian", "fa-ir", "Persian"), ("en eng english", "en-us", "English"), ("ar ara arabic", "ar-sa", "Arabic"),
    ("de ger deu german", "de-de", "German"), ("fr fre fra french", "fr-fr", "French"), ("es spa spanish", "es-es", "Spanish"),
    ("it ita italian", "it-it", "Italian"), ("pt por portuguese", "pt-pt", "Portuguese"), ("ru rus russian", "ru-ru", "Russian"),
    ("uk ukr ukrainian", "uk-ua", "Ukrainian"), ("tr tur turkish", "tr-tr", "Turkish"), ("el gre ell greek", "el-gr", "Greek"),
    ("he heb iw hebrew", "he-il", "Hebrew"), ("hi hin hindi", "hi-in", "Hindi"), ("ur urd urdu", "ur-pk", "Urdu"),
    ("bn ben bengali", "bn-in", "Bengali"), ("ta tam tamil", "ta-in", "Tamil"), ("te tel telugu", "te-in", "Telugu"),
    ("th tha thai", "th-th", "Thai"), ("vi vie vietnamese", "vi-vn", "Vietnamese"), ("id ind indonesian", "id-id", "Indonesian"),
    ("ms may msa malay", "ms-my", "Malay"), ("ja jpn japanese", "ja-jp", "Japanese"), ("ko kor korean", "ko-kr", "Korean"),
    ("zh chi zho chs chinese", "zh-cn", "Chinese"), ("cht", "zh-tw", "Chinese (traditional)"), ("nl dut nld dutch", "nl-nl", "Dutch"),
    ("sv swe swedish", "sv-se", "Swedish"), ("no nor nob norwegian", "nb-no", "Norwegian"), ("da dan danish", "da-dk", "Danish"),
    ("fi fin finnish", "fi-fi", "Finnish"), ("pl pol polish", "pl-pl", "Polish"), ("cs cze ces czech", "cs-cz", "Czech"),
    ("sk slo slk slovak", "sk-sk", "Slovak"), ("hu hun hungarian", "hu-hu", "Hungarian"), ("ro rum ron romanian", "ro-ro", "Romanian"),
    ("bg bul bulgarian", "bg-bg", "Bulgarian"), ("sr srp serbian", "sr-rs", "Serbian"), ("hr hrv croatian", "hr-hr", "Croatian"),
    ("az aze azerbaijani", "az-az", "Azerbaijani"), ("ku kur ckb kurdish", "ku-arab-iq", "Kurdish"), ("ps pus pashto", "ps-af", "Pashto"),
    ("hy arm hye armenian", "hy-am", "Armenian"), ("ka geo kat georgian", "ka-ge", "Georgian"), ("kk kaz kazakh", "kk-kz", "Kazakh"),
];

/// (locale, name) of a language code such as "per", "pt-BR" or "zh-Hant".
pub fn language(code: &str) -> Option<(&'static str, &'static str)> {
    let code = code.to_ascii_lowercase();
    let mut parts = code.split(['-', '_']);
    let first = parts.next().unwrap_or_default();
    let traditional = matches!(first, "zh" | "chi" | "zho") && parts.any(|p| matches!(p, "hant" | "tw" | "hk"));
    let first = if traditional { "cht" } else { first };
    LANGUAGES.iter().find(|l| l.0.split(' ').any(|c| c == first)).map(|l| (l.1, l.2))
}

/// The look a file asks for on a stretch of words.
#[derive(Debug, PartialEq, Clone, Copy, Default)]
pub struct Pen {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub colour: Option<u32>,
    /// Size in percent of the chosen one; 0 is the same.
    pub scale: u16,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Mark {
    /// In UTF-16 units, as DirectWrite counts.
    pub from: u32,
    pub len: u32,
    pub pen: Pen,
}

#[derive(Debug, PartialEq, Clone, Default)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub marks: Vec<Mark>,
    /// Numpad alignment 1..9 when the file asks for a place; 0 otherwise.
    pub align: u8,
    /// An anchor the file sets, as a share of the picture.
    pub pos: Option<(f32, f32)>,
    /// Blu-ray and DVD subtitles are pictures, kept packed until they are on screen.
    pub picture: Option<Arc<pictures::Packet>>,
}

#[derive(Clone, Default)]
pub struct Track {
    pub name: String,
    /// The subtitle file, or the video itself for a track inside it.
    pub path: PathBuf,
    /// Tells apart the tracks of one file; 0 for a plain subtitle file.
    pub id: u64,
    pub cues: Vec<Cue>,
    /// Mostly written right to left.
    pub rtl: bool,
    pub lang: String,
    pub forced: bool,
    pub preferred: bool,
}

impl Track {
    pub fn finish(&mut self) {
        self.cues.sort_by(|a, b| a.start.total_cmp(&b.start));
        // Picture lines share one place on screen: the next one ends the one before it.
        for i in 1..self.cues.len() {
            let next = self.cues[i].start;
            let before = &mut self.cues[i - 1];
            if before.picture.is_some() && next > before.start {
                before.end = before.end.min(next);
            }
        }
        self.rtl = self.cues.iter().filter(|c| c.text.chars().any(rtl_letter)).count() * 2 > self.cues.len();
    }
    /// Lower is picked first when nothing was chosen.
    pub fn wish(&self) -> u8 {
        let by = match language(&self.lang).map(|l| l.1) {
            Some("Persian") => 0,
            _ if self.preferred => 1,
            Some("English") => 2,
            _ => 3,
        };
        by + if self.forced { 4 } else { 0 }
    }
}

/// How subtitles look; each field is a saved setting.
#[derive(Clone)]
pub struct Style {
    pub on: bool,
    pub size: u32,
    pub colour: u32,
    pub back: u32,
    /// An installed family, or the family inside `file`.
    pub font: String,
    /// A font file the person picked, when it is not installed.
    pub file: String,
    pub bold: bool,
    pub place: u32,
    pub code: u32,
    /// Follow the italics, colours and places written in the subtitle itself.
    pub own: bool,
}

const NAMES: [&str; 9] = ["SubOn", "SubSize", "SubColour", "SubBack", "", "SubBold", "SubPlace", "SubCode", "SubOwn"];
pub const ON: u8 = 0;
pub const SIZE: u8 = 1;
pub const COLOUR: u8 = 2;
pub const BACK: u8 = 3;
pub const BOLD: u8 = 5;
pub const PLACE: u8 = 6;
pub const CODE: u8 = 7;
pub const OWN: u8 = 8;

impl Style {
    pub unsafe fn load() -> Style {
        let get = |field: u8, default: u32| unsafe { defaults::get_u32(NAMES[field as usize], default) };
        let pick = |field, default, count: usize| Some(get(field, default)).filter(|v| (*v as usize) < count).unwrap_or(default);
        Style {
            on: get(ON, 1) != 0,
            size: pick(SIZE, 1, SIZES.len()),
            colour: pick(COLOUR, 0, COLOURS.len()),
            back: pick(BACK, 0, BACKS.len()),
            font: defaults::get_text("SubFace").filter(|f| !f.is_empty()).unwrap_or_else(|| DEFAULT_FONT.into()),
            file: defaults::get_text("SubFile").unwrap_or_default(),
            bold: get(BOLD, 1) != 0,
            place: pick(PLACE, 0, PLACES.len()),
            code: pick(CODE, 0, CODES.len()),
            own: get(OWN, 1) != 0,
        }
    }

    pub unsafe fn set(&mut self, field: u8, value: u8) {
        let Some(name) = NAMES.get(field as usize).filter(|n| !n.is_empty()) else { return };
        defaults::set_u32(name, value as u32);
        *self = Style::load();
    }

    pub unsafe fn set_font(&mut self, family: &str, file: &str) {
        defaults::set_text("SubFace", family);
        defaults::set_text("SubFile", file);
        *self = Style::load();
    }

    /// Every part of the look as it first came. Whether subtitles show is left alone.
    pub unsafe fn reset(&mut self) {
        for (field, value) in [(SIZE, 1), (COLOUR, 0), (BACK, 0), (BOLD, 1), (PLACE, 0), (CODE, 0), (OWN, 1)] {
            self.set(field, value);
        }
        self.set_font(DEFAULT_FONT, "");
    }
}

pub fn is_subtitle(path: &Path) -> bool {
    path.extension().is_some_and(|e| EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The encoding a language's old files were nearly always written in.
fn usual(lang: &str) -> Option<&'static encoding_rs::Encoding> {
    let label = match language(lang)?.1 {
        "Persian" | "Arabic" | "Urdu" => "windows-1256",
        "Russian" | "Ukrainian" | "Bulgarian" | "Serbian" => "windows-1251",
        "Greek" => "windows-1253",
        "Hebrew" => "windows-1255",
        "Turkish" | "Azerbaijani" => "windows-1254",
        "Polish" | "Czech" | "Slovak" | "Hungarian" | "Romanian" | "Croatian" => "windows-1250",
        "Vietnamese" => "windows-1258",
        "Thai" => "windows-874",
        "Japanese" => "shift_jis",
        "Korean" => "euc-kr",
        "Chinese" => "gb18030",
        "Chinese (traditional)" => "big5",
        _ => return None,
    };
    encoding_rs::Encoding::for_label(label.as_bytes())
}

/// Unicode is recognised by itself. For older files the person's choice comes first, then
/// the language in the file's name, then detection from the letters.
pub fn text_of(bytes: &[u8], code: usize, lang: &str) -> String {
    if let Some((encoding, mark)) = encoding_rs::Encoding::for_bom(bytes) {
        return encoding.decode_without_bom_handling(&bytes[mark..]).0.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let chosen = CODES.get(code).filter(|c| !c.1.is_empty()).and_then(|c| encoding_rs::Encoding::for_label(c.1.as_bytes()));
    if chosen.is_none() {
        // UTF-8 with a stray broken byte is still UTF-8.
        let lossy = String::from_utf8_lossy(bytes);
        let bad = lossy.matches('\u{FFFD}').count();
        if bad * 20 < lossy.chars().filter(|c| !c.is_ascii()).count() {
            return lossy.into_owned();
        }
    }
    let encoding = chosen.or_else(|| usual(lang)).unwrap_or_else(|| {
        let mut detector = chardetng::EncodingDetector::new();
        detector.feed(bytes, true);
        detector.guess(None, false)
    });
    encoding.decode_without_bom_handling(bytes).0.into_owned()
}

/// "01:02:03,450", "02:03.450" or "1:02:03.45".
fn seconds(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    parts.iter().try_fold(0.0, |total, p| p.parse::<f64>().ok().filter(|v| *v >= 0.0).map(|v| total * 60.0 + v))
}

/// "&HBBGGRR&" in ASS, a plain number in SSA. White is left to the person's own colour.
fn ass_colour(v: &str) -> Option<u32> {
    let v = v.trim();
    let n = match v.strip_prefix("&H").or_else(|| v.strip_prefix("&h")) {
        Some(hex) => u32::from_str_radix(hex.trim_end_matches('&'), 16).ok()?,
        None => v.parse::<i64>().ok()? as u32,
    };
    let rgb = (n & 0xFF) << 16 | (n & 0xFF00) | (n >> 16) & 0xFF;
    (rgb != 0xFF_FFFF).then_some(rgb)
}

fn web_colour(v: &str) -> Option<u32> {
    let named = [("yellow", 0xFFFF00), ("red", 0xFF4040), ("green", 0x40E040), ("cyan", 0x00FFFF), ("blue", 0x6090FF), ("magenta", 0xFF40FF)];
    if let Some(n) = named.iter().find(|n| v.eq_ignore_ascii_case(n.0)) {
        return Some(n.1);
    }
    let hex = v.trim_start_matches('#');
    u32::from_str_radix(hex, 16).ok().filter(|n| hex.len() == 6 && *n != 0xFF_FFFF)
}

/// The value of `name="..."` inside a tag.
pub fn attribute(tag: &str, name: &str) -> Option<String> {
    let at = tag.to_ascii_lowercase().find(&format!("{name}="))? + name.len() + 1;
    let rest = tag.get(at..)?;
    let value = match rest.chars().next()? {
        q @ ('"' | '\'') => rest[1..].split(q).next()?,
        _ => rest.split([' ', '>']).next()?,
    };
    Some(value.to_owned())
}

/// `<i>`, `<b>`, `<u>`, `<s>` and `<font color>`; every other tag is dropped.
fn html(tag: &str, pen: &mut Pen, saved: &mut Vec<Pen>) {
    let closing = tag.starts_with('/');
    let body = tag.trim_start_matches('/');
    let name = body.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default().to_ascii_lowercase();
    match name.as_str() {
        "i" | "em" => pen.italic = !closing,
        "b" | "strong" => pen.bold = !closing,
        "u" => pen.underline = !closing,
        "s" | "strike" => pen.strike = !closing,
        "font" if closing => *pen = saved.pop().unwrap_or(*pen),
        "font" if saved.len() < 32 => {
            saved.push(*pen);
            pen.colour = attribute(body, "color").and_then(|v| web_colour(&v)).or(pen.colour);
        }
        _ => {}
    }
}

fn entity(rest: &str) -> Option<(char, usize)> {
    const NAMED: [(&str, char); 8] = [("&lt;", '<'), ("&gt;", '>'), ("&nbsp;", ' '), ("&lrm;", '\u{200E}'), ("&rlm;", '\u{200F}'), ("&amp;", '&'), ("&quot;", '"'), ("&apos;", '\'')];
    if let Some(n) = NAMED.iter().find(|n| rest.starts_with(n.0)) {
        return Some((n.1, n.0.len()));
    }
    let body = rest.strip_prefix("&#")?;
    let end = body.find(';').filter(|e| *e <= 8)?;
    let number = &body[..end];
    let n = match number.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => number.parse().ok()?,
    };
    Some((char::from_u32(n)?, end + 3))
}

/// What an ASS script sets for all its lines.
#[derive(Default)]
pub struct Script {
    styles: Vec<(String, Pen, u8)>,
    play: (f32, f32),
    size: f32,
}

/// SSA counts 1-3 along the bottom, 5-7 along the top and 9-11 across the middle.
fn old_align(v: u8) -> u8 {
    let across = v & 3;
    if across == 0 { 0 } else { across + if v & 4 != 0 { 6 } else if v & 8 != 0 { 3 } else { 0 } }
}

/// The digits after `name`, as in "\b1" or "\fs28"; "\blur" is not "\b".
fn number(tag: &str, name: &str) -> Option<f32> {
    let rest = tag.strip_prefix(name).filter(|r| r.starts_with(|c: char| c.is_ascii_digit()))?;
    rest.split(|c: char| !c.is_ascii_digit() && c != '.').next()?.parse().ok()
}

/// A size as percent of the script's usual one, so the person's own size still counts.
fn percent(usual: f32, size: f32) -> u16 {
    if usual <= 0.0 || size <= 0.0 {
        return 0;
    }
    let p = (size / usual * 100.0).clamp(60.0, 200.0).round() as u16;
    if p == 100 { 0 } else { p }
}

impl Script {
    pub fn header(text: &str) -> Script {
        let mut s = Script { styles: Vec::new(), play: (384.0, 288.0), size: 0.0 };
        let (mut section, mut names) = (String::new(), Vec::new());
        for l in text.lines().map(str::trim) {
            if l.starts_with('[') {
                section = l.to_ascii_lowercase();
            } else if let Some(v) = l.strip_prefix("PlayResX:") {
                s.play.0 = v.trim().parse().ok().filter(|v| *v > 0.0).unwrap_or(s.play.0);
            } else if let Some(v) = l.strip_prefix("PlayResY:") {
                s.play.1 = v.trim().parse().ok().filter(|v| *v > 0.0).unwrap_or(s.play.1);
            } else if section.contains("styles") {
                if let Some(format) = l.strip_prefix("Format:") {
                    names = format.split(',').map(|n| n.trim().to_ascii_lowercase()).collect();
                } else if let Some(style) = l.strip_prefix("Style:").filter(|_| s.styles.len() < 512) {
                    let parts: Vec<&str> = style.split(',').map(str::trim).collect();
                    let get = |n: &str| names.iter().position(|x| x == n).and_then(|i| parts.get(i)).copied().unwrap_or_default();
                    let flag = |n: &str| !matches!(get(n), "" | "0");
                    let size: f32 = get("fontsize").parse().unwrap_or(0.0);
                    let align = get("alignment").parse::<u8>().unwrap_or(2);
                    let align = if section.contains("v4+") { align } else { old_align(align) };
                    let pen = Pen { bold: flag("bold"), italic: flag("italic"), underline: flag("underline"), strike: flag("strikeout"), colour: ass_colour(get("primarycolour")), scale: size as u16 };
                    let name = get("name").to_owned();
                    if name.eq_ignore_ascii_case("default") || s.size == 0.0 {
                        s.size = size;
                    }
                    s.styles.push((name, pen, align));
                }
            }
        }
        let usual = s.size;
        for style in &mut s.styles {
            style.1.scale = percent(usual, style.1.scale as f32);
        }
        s
    }

    /// One event's words in its style. None when nothing is written (a drawing, say).
    pub fn words(&self, style: &str, raw: &str) -> Option<Cue> {
        let (pen, align) = self.styles.iter().find(|s| s.0 == style.trim().trim_start_matches('*')).map_or((Pen::default(), 2), |s| (s.1, s.2));
        let raw = raw.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " ");
        let mut cue = markup(&raw, pen, self);
        if cue.align == 0 && (cue.pos.is_some() || align != 2) {
            cue.align = align;
        }
        (!cue.text.is_empty()).then_some(cue)
    }

    fn overrides(&self, block: &str, base: Pen, pen: &mut Pen, cue: &mut Cue, drawing: &mut bool) {
        for tag in block.split('\\').skip(1).map(str::trim) {
            if let Some(v) = number(tag, "an") {
                cue.align = (v as u8).min(9);
            } else if tag.starts_with("pos(") || tag.starts_with("move(") {
                let inside = tag.split_once('(').map_or("", |p| p.1).trim_end_matches(')');
                let n: Vec<f32> = inside.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                // A moving line is shown where it ends up.
                let from = if tag.starts_with('m') && n.len() >= 4 { 2 } else { 0 };
                if let (Some(x), Some(y)) = (n.get(from), n.get(from + 1)) {
                    cue.pos = Some(((x / self.play.0).clamp(0.0, 1.0), (y / self.play.1).clamp(0.0, 1.0)));
                }
            } else if let Some(v) = number(tag, "a") {
                cue.align = old_align(v as u8);
            } else if let Some(v) = number(tag, "i") {
                pen.italic = v != 0.0;
            } else if let Some(v) = number(tag, "b") {
                pen.bold = v == 1.0 || v >= 600.0;
            } else if let Some(v) = number(tag, "u") {
                pen.underline = v != 0.0;
            } else if let Some(v) = number(tag, "s") {
                pen.strike = v != 0.0;
            } else if let Some(v) = number(tag, "fs") {
                pen.scale = percent(self.size, v);
            } else if let Some(v) = tag.strip_prefix("1c").or_else(|| tag.strip_prefix('c')).filter(|v| v.starts_with('&')) {
                pen.colour = ass_colour(v);
            } else if let Some(v) = number(tag, "p") {
                *drawing = v != 0.0;
            } else if tag.starts_with('r') {
                *pen = base;
            }
        }
    }
}

/// Turns markup (`<i>`, `<font>`, `{\an8}` and the rest) into words and the looks on them.
pub fn markup(raw: &str, base: Pen, script: &Script) -> Cue {
    let mut cue = Cue::default();
    let mut chars: Vec<(char, Pen)> = Vec::new();
    let (mut pen, mut saved, mut drawing) = (base, Vec::new(), false);
    let mut rest = raw;
    while let Some(c) = rest.chars().next() {
        if c == '<' && rest[1..].starts_with(|n: char| n.is_ascii_alphabetic() || n == '/') {
            if let Some(end) = rest.find('>') {
                html(&rest[1..end], &mut pen, &mut saved);
                rest = &rest[end + 1..];
                continue;
            }
        }
        if c == '{' && rest[1..].starts_with('\\') {
            if let Some(end) = rest.find('}') {
                script.overrides(&rest[1..end], base, &mut pen, &mut cue, &mut drawing);
                rest = &rest[end + 1..];
                continue;
            }
        }
        let (c, used) = if c == '&' { entity(rest).unwrap_or((c, 1)) } else { (c, c.len_utf8()) };
        if !drawing && chars.len() < 2000 {
            chars.push((c, pen));
        }
        rest = &rest[used..];
    }
    // Lines are trimmed and empty ones dropped; the looks are counted afresh.
    let mut units = 0u32;
    for line in chars.split(|c| c.0 == '\n') {
        let Some(first) = line.iter().position(|c| !c.0.is_whitespace()) else { continue };
        let last = line.iter().rposition(|c| !c.0.is_whitespace()).unwrap_or(first);
        if !cue.text.is_empty() {
            cue.text.push('\n');
            units += 1;
        }
        for &(c, pen) in &line[first..=last] {
            let n = c.len_utf16() as u32;
            if pen != Pen::default() {
                match cue.marks.last_mut() {
                    Some(m) if m.pen == pen && m.from + m.len == units => m.len += n,
                    _ => cue.marks.push(Mark { from: units, len: n, pen }),
                }
            }
            cue.text.push(c);
            units += n;
        }
    }
    cue
}

fn push(cues: &mut Vec<Cue>, mut cue: Cue, start: f64, end: f64) {
    if !cue.text.is_empty() && end > start && cues.len() < MOST_CUES {
        (cue.start, cue.end) = (start, end);
        cues.push(cue);
    }
}

/// "a --> b" (SubRip, WebVTT) or "a,b" (SBV, SubViewer).
fn times(head: &str) -> Option<(f64, f64)> {
    let (from, to) = match head.split_once("-->") {
        Some((a, b)) => (a, b.split_whitespace().next()?),
        None => head.trim().split_once(',').filter(|p| p.0.contains(':') && p.0.contains('.'))?,
    };
    Some((seconds(from)?, seconds(to)?))
}

/// A timing line, then text up to a blank line.
fn timed(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(head) = lines.next() {
        let Some((start, end)) = times(head) else { continue };
        let mut body = Vec::new();
        while let Some(l) = lines.peek().copied().filter(|l| !l.trim().is_empty() && !l.contains("-->")) {
            body.push(l);
            lines.next();
        }
        // Without the blank line, the number of the next cue ends up here.
        if lines.peek().is_some_and(|l| l.contains("-->")) && body.last().is_some_and(|l| l.trim().parse::<u32>().is_ok()) {
            body.pop();
        }
        let body = body.join("\n").replace("[br]", "\n");
        push(&mut cues, markup(&body, Pen::default(), &Script::default()), start, end);
    }
    cues
}

/// ASS and SSA: each "Dialogue" line in its style.
fn scripted(text: &str) -> Vec<Cue> {
    let script = Script::header(text);
    let mut cues = Vec::new();
    let mut events = false;
    let (mut start_at, mut end_at, mut style_at, mut fields) = (1, 2, 3, 10);
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            events = l.eq_ignore_ascii_case("[events]");
        } else if let Some(format) = l.strip_prefix("Format:").filter(|_| events) {
            let names: Vec<&str> = format.split(',').map(str::trim).collect();
            let at = |n: &str| names.iter().position(|x| x.eq_ignore_ascii_case(n));
            (start_at, end_at, style_at, fields) = (at("Start").unwrap_or(1), at("End").unwrap_or(2), at("Style").unwrap_or(3), names.len().max(1));
        } else if let Some(line) = l.strip_prefix("Dialogue:").filter(|_| events) {
            let parts: Vec<&str> = line.splitn(fields, ',').collect();
            if parts.len() < fields {
                continue;
            }
            let time = |i: usize| parts.get(i).and_then(|s| seconds(s));
            let (Some(start), Some(end)) = (time(start_at), time(end_at)) else { continue };
            if let Some(cue) = script.words(parts.get(style_at).copied().unwrap_or_default(), parts[fields - 1]) {
                push(&mut cues, cue, start, end);
            }
        }
    }
    cues
}

fn breaks(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(i) = rest.to_ascii_lowercase().find("<br") {
        out.push_str(&rest[..i]);
        out.push('\n');
        rest = match rest[i..].find('>') {
            Some(g) => &rest[i + g + 1..],
            None => "",
        };
    }
    out + rest
}

/// SAMI: each <SYNC> shows until the next one.
fn sami(text: &str) -> Vec<Cue> {
    let low = text.to_ascii_lowercase();
    let starts: Vec<usize> = low.match_indices("<sync").map(|m| m.0).take(MOST_CUES * 2).collect();
    let mut cues: Vec<Cue> = Vec::new();
    for (i, &at) in starts.iter().enumerate() {
        let part = &text[at..starts.get(i + 1).copied().unwrap_or(text.len())];
        let Some(open) = part.find('>') else { continue };
        let Some(start) = attribute(&part[..open], "start").and_then(|v| v.parse::<f64>().ok()) else { continue };
        let start = start / 1000.0;
        if let Some(last) = cues.last_mut().filter(|c| c.end > start) {
            last.end = start;
        }
        let body = breaks(&part[open + 1..].replace(['\r', '\n'], " "));
        push(&mut cues, markup(&body, Pen::default(), &Script::default()), start, start + 6.0);
    }
    cues
}

/// "00:01:02.500", "00:01:02:12", "62.5s" or "62500ms".
fn clock(s: &str) -> Option<f64> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() == 4 {
        return Some(seconds(&parts[..3].join(":"))? + parts[3].parse::<f64>().ok()? / 30.0);
    }
    if parts.len() > 1 {
        return seconds(s);
    }
    let unit = [("ms", 0.001), ("s", 1.0), ("m", 60.0), ("h", 3600.0)].into_iter().find(|u| s.ends_with(u.0))?;
    Some(s.strip_suffix(unit.0)?.parse::<f64>().ok()? * unit.1)
}

/// TTML and DFXP: the text of each paragraph.
pub fn ttml(text: &str) -> Vec<Cue> {
    let text = text.replace("<tt:", "<").replace("</tt:", "</");
    let mut cues = Vec::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("<p") {
        rest = &rest[i + 2..];
        if !rest.starts_with([' ', '>', '\t', '\r', '\n']) {
            continue;
        }
        let Some(open) = rest.find('>') else { break };
        let head = &rest[..open];
        if head.ends_with('/') {
            continue;
        }
        let Some(close) = rest[open..].find("</p>").map(|c| c + open) else { break };
        let time = |n| attribute(head, n).and_then(|v| clock(&v));
        if let Some(start) = time("begin") {
            let end = time("end").or_else(|| Some(start + time("dur")?)).unwrap_or(start + 4.0);
            let body = breaks(&rest[open + 1..close].replace(['\r', '\n'], " "));
            push(&mut cues, markup(&body, Pen::default(), &Script::default()), start, end);
        }
        rest = &rest[close..];
    }
    cues
}

/// MicroDVD "{start}{end}text" in frames and MPL2 "[start][end]text" in tenths of seconds.
fn framed(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut rate = 23.976;
    for l in text.lines().map(str::trim) {
        let (open, close) = match l.chars().next() {
            Some('{') => ('{', '}'),
            Some('[') => ('[', ']'),
            _ => continue,
        };
        let number = |s: &str| {
            let (n, rest) = s.strip_prefix(open)?.split_once(close)?;
            Some((n.trim().parse::<f64>().ok()?, rest.to_owned()))
        };
        let Some((start, rest)) = number(l) else { continue };
        let Some((end, words)) = number(&rest) else { continue };
        if open == '{' && start == 1.0 && end == 1.0 {
            rate = words.trim().replace(',', ".").parse().ok().filter(|v| (10.0..121.0).contains(v)).unwrap_or(rate);
            continue;
        }
        let per = if open == '{' { rate } else { 10.0 };
        let lines: Vec<String> = words
            .split('|')
            .map(|mut line| {
                // Codes like {y:i} come before the words.
                while let Some((code, after)) = line.strip_prefix('{').and_then(|x| x.split_once('}')).filter(|c| c.0.contains(':')) {
                    if code.eq_ignore_ascii_case("y:i") {
                        return format!("<i>{after}</i>");
                    }
                    line = after;
                }
                match line.strip_prefix('/').filter(|_| open == '[') {
                    Some(slanted) => format!("<i>{slanted}</i>"),
                    None => line.to_owned(),
                }
            })
            .collect();
        push(&mut cues, markup(&lines.join("\n"), Pen::default(), &Script::default()), start / per, end / per);
    }
    cues
}

pub fn parse(text: &str) -> Vec<Cue> {
    let head = text.chars().take(4000).collect::<String>().to_ascii_lowercase();
    let mut cues = if text.lines().any(|l| l.trim().eq_ignore_ascii_case("[events]")) {
        scripted(text)
    } else if head.contains("<sami") {
        sami(text)
    } else if head.contains("<tt ") || head.contains("<tt>") || head.contains("<tt:tt") {
        ttml(text)
    } else {
        Some(timed(text)).filter(|c| !c.is_empty()).unwrap_or_else(|| framed(text))
    };
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    cues
}

/// What is on screen at `t`.
pub fn at(cues: &[Cue], t: f64) -> Vec<&Cue> {
    let i = cues.partition_point(|c| c.start <= t);
    let mut on: Vec<&Cue> = cues[i.saturating_sub(48)..i].iter().filter(|c| t < c.end).collect();
    on.dedup_by(|a, b| a.text == b.text && a.pos == b.pos && a.align == b.align && a.picture == b.picture);
    on
}

fn rtl_letter(c: char) -> bool {
    c.is_alphabetic() && matches!(c as u32, 0x590..=0x8FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

/// The first letter that has a direction decides it.
pub fn right_to_left(s: &str) -> bool {
    s.chars().find(|c| c.is_alphabetic()).is_some_and(rtl_letter)
}

/// Marks each line with its own direction, so a Persian line keeps its full stop on the
/// left whatever stands above it. In a right-to-left file one Persian word is enough, for
/// lines that open with an English name. True when any line reads right to left.
fn directed(text: &str, rtl_file: bool) -> (String, bool) {
    let mut any = false;
    let lines: Vec<String> = text
        .lines()
        .map(|l| {
            let rtl = right_to_left(l) || rtl_file && (l.chars().any(rtl_letter) || !l.chars().any(char::is_alphabetic));
            any |= rtl;
            format!("{}{l}\u{202C}", if rtl { '\u{202B}' } else { '\u{202A}' })
        })
        .collect();
    (lines.join("\n"), any)
}

/// Every track a subtitle file holds (a DVD index can hold several).
pub fn load(path: &Path, code: u32) -> Vec<Track> {
    let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    if ext == "sub" && path.with_extension("idx").is_file() {
        return load(&path.with_extension("idx"), code);
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let lang = stem.rsplit(['.', '_', ' ', '-', '[', ']', '(', ')']).filter(|t| !t.is_empty()).take(2).find(|t| language(t).is_some()).unwrap_or_default().to_owned();
    let base = Track { name, path: path.to_path_buf(), lang, ..Default::default() };
    let small = |limit: u64| std::fs::metadata(path).is_ok_and(|m| m.len() <= limit);
    let mut tracks = match ext.as_str() {
        "idx" if small(LARGEST) => pictures::vobsub(path, &base),
        "sup" if small(LARGEST_PICTURES) => std::fs::read(path).map(|b| vec![Track { cues: pictures::sup(&b), ..base }]).unwrap_or_default(),
        "idx" | "sup" => Vec::new(),
        _ if small(LARGEST) => std::fs::read(path).map(|b| vec![Track { cues: parse(&text_of(&b, code as usize, &base.lang)), ..base }]).unwrap_or_default(),
        _ => Vec::new(),
    };
    tracks.retain_mut(|t| {
        t.finish();
        !t.cues.is_empty()
    });
    tracks
}

/// How well a subtitle's name fits a video's: the same name first, then the same name with
/// a language or release after it, Persian and English ahead of others.
fn rank(video: &str, subtitle: &str) -> Option<(u8, u8)> {
    let rest = subtitle.strip_prefix(video)?;
    if !rest.is_empty() && !rest.starts_with(['.', '_', ' ', '-', '[', '(']) {
        return None;
    }
    let found = rest.split(|c: char| !c.is_alphanumeric()).find_map(|t| language(t).map(|l| l.1));
    let language = match found {
        Some("Persian") => 0,
        Some("English") => 1,
        _ => 2,
    };
    Some((u8::from(!rest.is_empty()), language))
}

/// Subtitle files that belong to this video: beside it, or in a "Subs" folder.
pub fn beside(video: &Path) -> Vec<PathBuf> {
    let (Some(folder), Some(stem)) = (video.parent(), video.file_stem()) else { return Vec::new() };
    let stem = stem.to_string_lossy().to_lowercase();
    let mut found = Vec::new();
    for dir in [folder.to_path_buf(), folder.join("Subs"), folder.join("Subtitles")] {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            // A DVD's ".sub" is read through its ".idx".
            let paired = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("sub")) && path.with_extension("idx").is_file();
            if !is_subtitle(&path) || paired {
                continue;
            }
            let name = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
            if let Some(r) = rank(&stem, &name) {
                found.push((r, name, path));
            }
        }
    }
    found.sort();
    found.into_iter().take(MOST_FILES).map(|f| f.2).collect()
}

/// Draws one block of words. `hang`: across and down, 0 start, 1 middle, 2 end.
pub unsafe fn paint(g: &Gfx, style: &Style, cue: &Cue, area: Rect, hang: (u8, u8), size: f32, rtl_file: bool, lang: &str) {
    let (text, rtl) = directed(&cue.text, rtl_file);
    // Each line gained a direction mark in front and one behind it.
    let units: Vec<u16> = cue.text.encode_utf16().collect();
    let marks: Vec<Mark> = if style.own {
        cue.marks.iter().map(|m| Mark { from: m.from + 2 * units.iter().take(m.from as usize).filter(|u| **u == 10).count() as u32 + 1, ..*m }).collect()
    } else {
        Vec::new()
    };
    let locale = language(lang).map_or(if rtl { "fa-ir" } else { "en-us" }, |l| l.0);
    let look = Caption {
        size,
        font: &style.font,
        file: &style.file,
        bold: style.bold,
        locale,
        color: rgb(COLOURS[style.colour as usize % COLOURS.len()].1),
        back: style.back,
        across: hang.0,
        down: hang.1,
        marks: &marks,
    };
    g.caption(&text, area, &look);
}

unsafe fn picture(a: &App, cue: &Cue, seen: Rect, lift: f32) {
    let Some(packet) = &cue.picture else { return };
    let key = Arc::as_ptr(packet) as usize;
    let mut cache = a.art.borrow_mut();
    if !cache.iter().any(|c| c.0 == key) {
        let made = pictures::decode(packet).into_iter().filter_map(|p| Some((a.gfx.bitmap(&p.px, p.w, p.h).ok()?, p))).collect();
        cache.push((key, made));
        if cache.len() > 4 {
            cache.remove(0);
        }
    }
    for (bitmap, p) in cache.iter().find(|c| c.0 == key).map(|c| &c.1).into_iter().flatten() {
        let (sx, sy) = (width(&seen) / p.plane.0.max(1) as f32, height(&seen) / p.plane.1.max(1) as f32);
        // A Blu-ray plane keeps its shape over a cropped film; a DVD plane stretches with it.
        let sy = if p.square { sx } else { sy };
        let top = seen.top + (height(&seen) - p.plane.1 as f32 * sy) / 2.0;
        let mut r = rect(seen.left + p.x as f32 * sx, top + p.y as f32 * sy, p.w as f32 * sx, p.h as f32 * sy);
        let over = r.bottom - lift;
        if over > 0.0 && r.top > (seen.top + seen.bottom) / 2.0 {
            r.top -= over;
            r.bottom -= over;
        }
        a.gfx.image(bitmap, r);
    }
}

/// The lines of this moment. `seen` is what the picture covers of `canvas`; with
/// `controls` showing, the words stay above them.
pub unsafe fn overlay(a: &App, k: f32, seen: Rect, canvas: Rect, controls: bool) {
    let Some(track) = a.track.and_then(|i| a.tracks.get(i)) else { return };
    let Some(v) = a.video.as_ref().filter(|v| v.started()) else { return };
    let on = at(&track.cues, v.position() - a.delay);
    if on.is_empty() {
        return;
    }
    let tall = height(&seen).min(width(&seen) * 0.75);
    let size = (tall * SIZES[a.style.size as usize % SIZES.len()].1).clamp(13.0 * k, 110.0 * k).round();
    // A narrow upright video still gets a readable line length.
    let wide = (width(&seen) * 0.9).max((520.0 * k).min(width(&canvas) * 0.9));
    let left = (seen.left + seen.right - wide) / 2.0;
    let edge = height(&seen) * 0.045;
    let lift = if controls { canvas.bottom - 108.0 * k } else { canvas.bottom };
    // Lines in the usual place are one block; a line the file places stands on its own.
    let mut usual = Cue::default();
    for cue in on {
        if cue.picture.is_some() {
            picture(a, cue, seen, lift);
        } else if a.style.own && (cue.align != 0 || cue.pos.is_some()) {
            let n = if cue.align == 0 { 2 } else { cue.align };
            // `down` 0 hangs from the top, 2 sits on the bottom.
            let hang = ((n - 1) % 3, if n <= 3 { 2 } else if n <= 6 { 1 } else { 0 });
            let area = match cue.pos {
                Some((px, py)) => {
                    let (x, y) = (seen.left + px * width(&seen), seen.top + py * height(&seen));
                    rect(x - wide * f32::from(hang.0) / 2.0, y - 2000.0 * f32::from(hang.1), wide, 4000.0)
                }
                None => rect(left, seen.top + edge, wide, (seen.bottom - edge).min(lift) - seen.top - edge),
            };
            paint(&a.gfx, &a.style, cue, area, hang, size, track.rtl, &track.lang);
        } else {
            if !usual.text.is_empty() {
                usual.text.push('\n');
            }
            let from = usual.text.encode_utf16().count() as u32;
            usual.marks.extend(cue.marks.iter().map(|m| Mark { from: m.from + from, ..*m }));
            usual.text.push_str(&cue.text);
        }
    }
    if usual.text.is_empty() {
        return;
    }
    let mut bottom = (seen.bottom - edge).min(lift);
    if a.style.place == 1 {
        bottom -= height(&seen) * 0.14;
    }
    let top = seen.top + edge;
    let down = if a.style.place == 2 { 0 } else { 2 };
    paint(&a.gfx, &a.style, &usual, rect(left, top, wide, (bottom - top).max(size * 2.0)), (1, down), size, track.rtl, &track.lang);
}

/// The CC menu, above its button.
pub unsafe fn menu(a: &mut App, k: f32, w: f32, h: f32) {
    let row = (34.0 * k).round();
    let fit = (((h - 16.0 * k) / row) as usize).saturating_sub(5).clamp(1, 8);
    let shown = a.tracks.len().min(fit);
    let more = usize::from(a.tracks.len() > shown);
    let tall = row * ((shown + more) as f32 + 4.0) + 18.0 * k;
    let wide = (340.0 * k).min(w - 16.0 * k).round();
    let anchor = a.hits.iter().find(|x| x.cmd == Cmd::Menu(Fly::Subs)).map(|x| x.r).unwrap_or(rect(w - 16.0 * k, h - 60.0 * k, 0.0, 0.0));
    let x = (anchor.right - wide).min(w - wide - 8.0 * k).max(8.0 * k).round();
    let y = (anchor.top - tall - 10.0 * k).max(4.0 * k).round();
    hit(a, rect(0.0, 0.0, w, h), Cmd::CloseMenu, "");
    sheet(a, k, rect(x, y, wide, tall));
    let mut iy = y + 4.0 * k;
    let cell = |iy: f32| rect(x + 4.0 * k, iy, wide - 8.0 * k, row - 2.0 * k);
    let mut entries: Vec<(u16, String, &str, Cmd)> = vec![(if a.track.is_none() { 0xE73E } else { 0 }, "Subtitles off".into(), "C", Cmd::SubTrack(u8::MAX))];
    let usual = a.usual_track();
    for i in a.listed_tracks().into_iter().take(shown) {
        let mark = if a.track == Some(i) { 0xE73E } else { 0 };
        let tag = if Some(i) == usual { "Default" } else { "" };
        entries.push((mark, a.tracks[i].name.clone(), tag, Cmd::SubTrack(i as u8)));
    }
    if more == 1 {
        entries.push((0xE712, format!("All {} subtitles...", a.tracks.len()), "", Cmd::Pick(2)));
    }
    entries.push((0xE8E5, "Load subtitle file...".into(), "", Cmd::SubOpen));
    for (i, (glyph, label, keys, cmd)) in entries.iter().enumerate() {
        if i == shown + more + 1 {
            a.gfx.fill(rect(x, (iy + 4.0 * k).round(), wide, 1.0), a.theme.stroke);
            iy += 9.0 * k;
        }
        let r = cell(iy);
        let lit = hot(a, &r);
        line(a, k, r, (*glyph, label, keys), lit);
        hit(a, r, *cmd, "");
        iy += row;
    }
    // Timing: earlier, what it is now, later.
    let r = cell(iy);
    let bw = 76.0 * k;
    pill(a, k, rect(r.left + 4.0 * k, r.top + 2.0 * k, bw, r.bottom - r.top - 4.0 * k), "-0.5 s", Cmd::SubShift(-5), false);
    pill(a, k, rect(r.right - 4.0 * k - bw, r.top + 2.0 * k, bw, r.bottom - r.top - 4.0 * k), "+0.5 s", Cmd::SubShift(5), false);
    let label = format!("Delay {:+.1} s", a.delay);
    a.gfx.text(&label, r, 13.0 * k, a.theme.text, Align::Center);
    hit(a, rect(r.left + bw + 8.0 * k, r.top, width(&r) - 2.0 * bw - 16.0 * k, r.bottom - r.top), Cmd::SubShift(0), "Reset delay ( [ and ] move it by 0.1 s)");
    iy += row;
    let r = cell(iy);
    let lit = hot(a, &r);
    line(a, k, r, (0xE713, "Subtitle settings", ""), lit);
    hit(a, r, Cmd::SubSettings, "");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(cues: &[&Cue]) -> String {
        cues.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn subrip_and_webvtt_keep_their_words_and_their_italics() {
        let srt = "1\r\n00:00:01,500 --> 00:00:03,000\r\n<i>Hello</i> {\\an8}there\r\nfriend\r\n\r\n2\r\n00:00:04,000 --> 00:00:05,000\r\nA &amp; B <3\r\n";
        let cues = parse(&text_of(srt.as_bytes(), 0, ""));
        assert_eq!(cues.len(), 2);
        assert_eq!((cues[0].start, cues[0].end, cues[0].align), (1.5, 3.0, 8));
        assert_eq!(cues[0].text, "Hello there\nfriend");
        assert_eq!(cues[0].marks, vec![Mark { from: 0, len: 5, pen: Pen { italic: true, ..Default::default() } }]);
        assert_eq!(cues[1].text, "A & B <3");
        assert_eq!(parse("WEBVTT\n\n00:01.000 --> 00:02.000 line:80%\nShort\n")[0].text, "Short");
        assert_eq!(words(&at(&cues, 2.0)), "Hello there\nfriend");
        assert!(at(&cues, 3.5).is_empty());
    }

    #[test]
    fn ass_styles_places_and_drawings_are_understood() {
        let ass = "[Script Info]\nPlayResX: 1000\nPlayResY: 500\n[V4+ Styles]\nFormat: Name, Fontsize, PrimaryColour, Bold, Italic, Alignment\nStyle: Default,40,&H00FFFFFF,0,0,2\nStyle: Sign,60,&H000000FF,-1,0,8\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:02.00,0:00:04.50,Default,,0,0,0,,{\\blur2}One, two\\Nthree\nDialogue: 0,0:00:05.00,0:00:06.00,Sign,,0,0,0,,{\\pos(500,250)}Shop\nDialogue: 0,0:00:07.00,0:00:08.00,Default,,0,0,0,,{\\p1}m 0 0 l 10 10{\\p0}\n";
        let cues = parse(ass);
        assert_eq!(cues.len(), 2);
        assert_eq!((cues[0].text.as_str(), cues[0].align, cues[0].marks.len()), ("One, two\nthree", 0, 0));
        assert_eq!((cues[1].align, cues[1].pos), (8, Some((0.5, 0.5))));
        assert_eq!(cues[1].marks[0].pen, Pen { bold: true, colour: Some(0xFF0000), scale: 150, ..Default::default() });
    }

    #[test]
    fn the_other_text_formats_are_read() {
        assert_eq!(parse("{1}{1}25\n{25}{50}{y:i}Hi|there\n")[0].text, "Hi\nthere");
        assert_eq!(parse("[10][30]/Hi\n")[0].end, 3.0);
        assert_eq!(parse("0:00:01.000,0:00:03.000\nSBV line\n")[0].text, "SBV line");
        let smi = parse("<SAMI><BODY><SYNC Start=1000><P>One<br>two\n<SYNC Start=3000><P>&nbsp;\n</BODY></SAMI>");
        assert_eq!((smi.len(), smi[0].end, smi[0].text.as_str()), (1, 3.0, "One\ntwo"));
        let t = parse("<tt xml:lang=\"en\"><body><p begin=\"00:00:01.000\" dur=\"2s\">A<br/><span>B</span></p></body></tt>");
        assert_eq!((t[0].end, t[0].text.as_str()), (3.0, "A\nB"));
    }

    #[test]
    fn old_files_in_several_languages_are_read() {
        // "salam" in Windows-1256, as a Persian file name says.
        assert_eq!(text_of(&[0xD3, 0xE1, 0xC7, 0xE3], 0, "fa"), "\u{633}\u{644}\u{627}\u{645}");
        assert_eq!(text_of(&[0xFF, 0xFE, 0x41, 0x00], 0, ""), "A");
        for (label, line) in [
            ("windows-1256", "من فکر می‌کنم که این کار خیلی خوب است و باید ادامه بدهیم."),
            ("windows-1251", "Я думаю, что это очень хорошая работа и нужно продолжать."),
            ("shift_jis", "これはとても良い仕事だと思います。続けなければなりません。"),
            ("euc-kr", "저는 이것이 아주 좋은 일이라고 생각합니다. 계속해야 합니다."),
        ] {
            let line = line.replace('\u{200c}', " ").replace('ی', "ي");
            let bytes = encoding_rs::Encoding::for_label(label.as_bytes()).unwrap().encode(&line).0.into_owned();
            assert_eq!(text_of(&bytes, 0, ""), line, "{label}");
        }
        assert!(right_to_left("- \u{633}\u{644}\u{627}\u{645} Bob"));
        assert!(!right_to_left("123 hello"));
    }

    #[test]
    fn every_line_reads_its_own_way() {
        let (marked, rtl) = directed("Hello.\n\u{633}\u{644}\u{627}\u{645}.", false);
        assert_eq!(marked, "\u{202A}Hello.\u{202C}\n\u{202B}\u{633}\u{644}\u{627}\u{645}.\u{202C}");
        assert!(rtl);
        assert!(directed("iPhone \u{633}.", true).1);
        assert!(!directed("iPhone \u{633}.", false).1);
        assert!(!directed("OK.", true).1);
        assert!(directed("...", true).1);
    }

    #[test]
    fn only_this_videos_files_are_picked() {
        assert_eq!(rank("show.e01", "show.e01"), Some((0, 2)));
        assert_eq!(rank("show.e01", "show.e01.fa"), Some((1, 0)));
        assert_eq!(rank("show.e01", "show.e01_english"), Some((1, 1)));
        assert_eq!(rank("show.e1", "show.e10"), None);
        assert_eq!(language("zh-Hant").unwrap().0, "zh-tw");
        assert_eq!(language("pt-BR").unwrap().1, "Portuguese");
    }
}
