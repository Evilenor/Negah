//! Teletext subtitles from DVB broadcasts (ETSI EN 300 706): pages of 40-letter rows,
//! sent line by line beside the picture. Latin alphabets, with their national letters.
use crate::captions::{markup, Cue, Pen, Script, MOST_CUES};

const COLOURS: [&str; 8] = ["", "#FF5050", "#00FF00", "#FFFF00", "#5C7CFF", "#FF60FF", "#00FFFF", ""];
/// Where the national letters sit, and what each alphabet puts there.
const PLACES: [u8; 13] = [0x23, 0x24, 0x40, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x60, 0x7B, 0x7C, 0x7D, 0x7E];
const ENGLISH: &str = "£$@←½→↑#―¼‖¾÷";
/// In the order the page header numbers them.
const NATIONAL: [&str; 8] = [
    ENGLISH,
    "#$§ÄÖÜ^_°äöüß",
    "#¤ÉÄÖÅÜ_éäöåü",
    "£$é°ç→↑#ùàòèì",
    "éïàëêùî#èâôûç",
    "ç$¡áéíóú¿üñèà",
    "#ůčťžýířéáěúš",
    ENGLISH,
];

/// Alphabets a broadcaster names by language rather than in the page header.
fn by_language(lang: &str) -> Option<&'static str> {
    Some(match lang {
        "pol" => "#ńąŻŚŁćóężśłź",
        "tur" => "₺ğİŞÖÇÜĞışöçü",
        "rum" | "ron" => "#¤ŢÂŞĂÎıţâşăî",
        "est" => "#õŠÄÖŽÜÕšäöžü",
        "lav" | "lit" => "#$ŠėęŽčūšąųžį",
        "hrv" | "slv" | "scc" | "scr" => "#ËČĆŽĐŠëčćžđš",
        _ => return None,
    })
}

/// A byte with four bits of value and four of protection; one flipped bit is put right.
fn hamming(b: u8) -> Option<u8> {
    const CODES: [u8; 16] = [0x15, 0x02, 0x49, 0x5E, 0x64, 0x73, 0x38, 0x2F, 0xD0, 0xC7, 0x8C, 0x9B, 0xA1, 0xB6, 0xFD, 0xEA];
    CODES.iter().position(|c| (c ^ b).count_ones() <= 1).map(|n| n as u8)
}

struct Page {
    magazine: u8,
    number: u8,
    lang: String,
    rows: [[u8; 40]; 24],
    /// Letters with accents, sent apart from the rows: (row, column, letter).
    accents: Vec<(usize, usize, String)>,
    national: usize,
    /// When the page now being received began.
    receiving: Option<f64>,
    now: Option<(f64, String)>,
    cues: Vec<Cue>,
}

impl Page {
    fn words(&self) -> String {
        let table = by_language(&self.lang).unwrap_or(NATIONAL[self.national]);
        let boxed = self.rows[1..].iter().any(|r| r.contains(&0x0B));
        let mut lines = Vec::new();
        for (r, row) in self.rows.iter().enumerate().skip(1) {
            let (mut inside, mut colour) = (!boxed, 7usize);
            let mut letters: Vec<(String, usize)> = Vec::new();
            for (col, &code) in row.iter().enumerate() {
                match code {
                    0..=7 => colour = usize::from(code),
                    0x0B => inside = true,
                    0x0A => inside = !boxed,
                    _ => {}
                }
                if !inside {
                    continue;
                }
                let plain = if code < 0x20 {
                    " ".to_owned()
                } else if let Some(a) = self.accents.iter().find(|a| a.0 == r && a.1 == col) {
                    a.2.clone()
                } else if let Some(i) = PLACES.iter().position(|p| *p == code) {
                    table.chars().nth(i).unwrap_or(' ').to_string()
                } else if code == 0x7F {
                    " ".to_owned()
                } else {
                    char::from(code).to_string()
                };
                letters.push((plain, colour));
            }
            let blank = |l: &(String, usize)| l.0 == " ";
            let (Some(first), Some(last)) = (letters.iter().position(|l| !blank(l)), letters.iter().rposition(|l| !blank(l))) else { continue };
            let (mut line, mut look) = (String::new(), 7);
            for (letter, colour) in &letters[first..=last] {
                if *colour != look && letter != " " {
                    if !COLOURS[look].is_empty() {
                        line += "</font>";
                    }
                    if !COLOURS[*colour].is_empty() {
                        line += &format!("<font color=\"{}\">", COLOURS[*colour]);
                    }
                    look = *colour;
                }
                match letter.as_str() {
                    "&" => line += "&amp;",
                    "<" => line += "&lt;",
                    l => line += l,
                }
            }
            if !COLOURS[look].is_empty() {
                line += "</font>";
            }
            lines.push(line);
        }
        lines.join("\n")
    }

    fn close(&mut self, t: f64) {
        let Some((start, text)) = self.now.take() else { return };
        let mut cue = markup(&text, Pen::default(), &Script::default());
        (cue.start, cue.end) = (start, t.min(start + 12.0));
        if !cue.text.is_empty() && cue.end > start + 0.03 && self.cues.len() < MOST_CUES {
            self.cues.push(cue);
        }
    }

    /// The page being received is whole: it replaces what was on screen since it began.
    fn complete(&mut self) {
        let Some(start) = self.receiving.take() else { return };
        let text = self.words();
        if self.now.as_ref().map_or("", |n| n.1.as_str()) == text {
            return;
        }
        self.close(start);
        if !text.is_empty() {
            self.now = Some((start, text));
        }
    }

    /// An X/26 packet: thirteen triplets that place accented letters.
    fn enhance(&mut self, body: &[u8]) {
        const MARKS: [char; 15] = ['\u{300}', '\u{301}', '\u{302}', '\u{303}', '\u{304}', '\u{306}', '\u{307}', '\u{308}', '\u{323}', '\u{30A}', '\u{327}', '\u{332}', '\u{30B}', '\u{328}', '\u{30C}'];
        let mut row = 0;
        for t in body.get(1..40).unwrap_or_default().chunks_exact(3) {
            // Hamming 24/18: the value bits are those that are not at a power of two.
            let word = u32::from(t[0]) | u32::from(t[1]) << 8 | u32::from(t[2]) << 16;
            let value = [2, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14, 16, 17, 18, 19, 20, 21, 22].iter().enumerate().fold(0u32, |v, (i, bit)| v | (word >> bit & 1) << i);
            let (address, mode, data) = ((value & 0x3F) as usize, value >> 6 & 0x1F, (value >> 11 & 0x7F) as u8);
            if address >= 40 {
                match mode {
                    // Set the active row; the last marker ends the list.
                    0x04 => row = if address == 40 { 24 } else { address - 40 },
                    0x1F => break,
                    _ => {}
                }
            } else if (0x10..=0x1F).contains(&mode) && data >= 0x20 && row < 24 {
                let mut letter = char::from(data).to_string();
                if mode == 0x10 && data == 0x2A {
                    letter = "@".into();
                } else if mode > 0x10 {
                    letter.push(MARKS[(mode - 0x11) as usize]);
                }
                self.accents.retain(|a| (a.0, a.1) != (row, address));
                if self.accents.len() < 200 {
                    self.accents.push((row, address, letter));
                }
            }
        }
    }
}

/// The subtitle pages of one teletext stream.
#[derive(Default)]
pub struct Teletext {
    pages: Vec<Page>,
    last: f64,
}

impl Teletext {
    /// `magazine` 1 to 8 and the two-digit page number, as the stream's descriptor gives them.
    pub fn add(&mut self, magazine: u8, number: u8, lang: &str) {
        let page = Page { magazine, number, lang: lang.to_ascii_lowercase(), rows: [[b' '; 40]; 24], accents: Vec::new(), national: 0, receiving: None, now: None, cues: Vec::new() };
        self.pages.push(page);
    }

    pub fn lines(&self, i: usize) -> &[Cue] {
        self.pages.get(i).map_or(&[], |p| p.cues.as_slice())
    }

    /// One PES packet's payload, shown at `t`.
    pub fn feed(&mut self, data: &[u8], t: f64) {
        if !data.first().is_some_and(|id| (0x10..=0x1F).contains(id)) {
            return;
        }
        self.last = self.last.max(t);
        let mut at = 1;
        while let (Some(&unit), Some(&len)) = (data.get(at), data.get(at + 1)) {
            let Some(body) = data.get(at + 2..at + 2 + usize::from(len)) else { break };
            at += 2 + usize::from(len);
            if matches!(unit, 0x02 | 0x03) && len == 44 {
                // Sent lowest bit first: a field byte and a framing code, then the line.
                let mut line = [0u8; 42];
                line.iter_mut().zip(&body[2..]).for_each(|(to, from)| *to = from.reverse_bits());
                self.line(&line, t);
            }
        }
    }

    fn line(&mut self, line: &[u8; 42], t: f64) {
        let (Some(low), Some(high)) = (hamming(line[0]), hamming(line[1])) else { return };
        let magazine = if low & 7 == 0 { 8 } else { low & 7 };
        let packet = low >> 3 | high << 1;
        let body = &line[2..];
        if packet == 0 {
            let h: Vec<u8> = body[..8].iter().map(|b| hamming(*b).unwrap_or(0)).collect();
            let number = h[1] << 4 | h[0];
            // C12 to C14 arrive in this order, and C12 is the high bit of the alphabet's number.
            let (erase, serial, national) = (h[3] & 8 != 0, h[7] & 1 != 0, usize::from((h[7] & 2) << 1 | (h[7] & 4) >> 1 | (h[7] & 8) >> 3));
            for page in &mut self.pages {
                // Any new header of this magazine (of any, when they take turns) ends a page.
                if serial || magazine == page.magazine {
                    page.complete();
                }
                if magazine == page.magazine && number == page.number {
                    page.receiving = Some(t);
                    page.national = national;
                    if erase {
                        page.rows = [[b' '; 40]; 24];
                        page.accents.clear();
                    }
                }
            }
            return;
        }
        for page in self.pages.iter_mut().filter(|p| p.magazine == magazine && p.receiving.is_some()) {
            match packet {
                1..=23 => {
                    let row = &mut page.rows[usize::from(packet)];
                    row.iter_mut().zip(body).for_each(|(to, from)| *to = from & 0x7F);
                }
                26 => page.enhance(body),
                _ => {}
            }
        }
    }

    pub fn finish(&mut self) {
        let end = self.last + 4.0;
        for page in &mut self.pages {
            page.complete();
            page.close(end);
        }
    }
}
