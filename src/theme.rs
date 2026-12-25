//! Design tokens (Windows 11 Fluent). Every colour used by the UI comes from here.
use windows::{
    core::*,
    Win32::{Foundation::WIN32_ERROR, Graphics::Direct2D::Common::D2D1_COLOR_F, System::Registry::*, UI::Shell::SHGetValueW},
};

pub type Color = D2D1_COLOR_F;

pub const fn rgb(hex: u32) -> Color {
    Color { r: ((hex >> 16) & 255) as f32 / 255.0, g: ((hex >> 8) & 255) as f32 / 255.0, b: (hex & 255) as f32 / 255.0, a: 1.0 }
}

pub const fn alpha(c: Color, a: f32) -> Color {
    Color { r: c.r, g: c.g, b: c.b, a: c.a * a }
}

pub const WHITE: Color = rgb(0xFFFFFF);
pub const BLACK: Color = rgb(0x000000);
pub const CLOSE_RED: Color = rgb(0xC42B1C);
/// The support heart, in the pink the author's other apps use for it.
pub const PINK: Color = rgb(0xFF4D6D);
pub const PINK_LIGHT: Color = rgb(0xFF8FA3);
pub const PINK_DEEP: Color = rgb(0xFF2D95);

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub canvas: Color,
    pub bar: Color,
    pub surface: Color,
    pub stroke: Color,
    pub hover: Color,
    pub press: Color,
    pub text: Color,
    pub text2: Color,
    pub text3: Color,
    pub accent: Color,
    pub on_accent: Color,
    /// Multiplies every corner radius.
    pub round: f32,
}

unsafe fn reg_bytes(sub: PCWSTR, name: PCWSTR, out: &mut [u8]) -> bool {
    let mut len = out.len() as u32;
    SHGetValueW(HKEY_CURRENT_USER, sub, name, None, Some(out.as_mut_ptr() as _), Some(&mut len)) == WIN32_ERROR(0)
}

/// System accent: WinUI uses the light-2 shade on dark surfaces and dark-1 on light ones.
unsafe fn accent(dark: bool) -> Color {
    let mut p = [0u8; 32];
    if reg_bytes(w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent"), w!("AccentPalette"), &mut p) {
        let i = if dark { 4 } else { 16 };
        return Color { r: p[i] as f32 / 255.0, g: p[i + 1] as f32 / 255.0, b: p[i + 2] as f32 / 255.0, a: 1.0 };
    }
    if dark { rgb(0x60CDFF) } else { rgb(0x005FB8) }
}

unsafe fn system_is_light() -> bool {
    let mut v = [0u8; 4];
    reg_bytes(w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), w!("AppsUseLightTheme"), &mut v) && v[0] != 0
}

/// canvas, bar, surface, text, accent
const PALETTES: [[[u32; 5]; 2]; 3] = [
    // Vercel: black and white, hairline borders.
    [[0x000000, 0x0A0A0A, 0x171717, 0xEDEDED, 0xEDEDED], [0xFAFAFA, 0xFFFFFF, 0xF2F2F2, 0x171717, 0x171717]],
    // Cozy: warm paper and amber.
    [[0x1C1714, 0x241E1A, 0x342B24, 0xF7EFE7, 0xF2A65A], [0xF3ECE4, 0xFBF6F0, 0xFFFFFF, 0x2E241C, 0xB4531F]],
    // Midnight: deep blue and violet.
    [[0x0A0E1C, 0x10172B, 0x1B2440, 0xE8EBFF, 0x8B9CFF], [0xEDEFFA, 0xF7F8FF, 0xFFFFFF, 0x141A33, 0x4353C9]],
];
pub const STYLES: [&str; 4] = ["Windows", "Vercel", "Cozy", "Midnight"];
/// The look a new installation starts with: Vercel.
pub const DEFAULT_STYLE: u32 = 1;
pub const CORNERS: [&str; 4] = ["Auto", "Sharp", "Soft", "Round"];
/// Choice 0 keeps the style's own accent.
pub const ACCENTS: [u32; 6] = [0, 0x3B9EFF, 0xA78BFA, 0xF472B6, 0x4ADE80, 0xFB923C];

impl Theme {
    /// mode: 0 follow system, 1 light, 2 dark. Style, accent and corners are read from settings.
    pub unsafe fn load(mode: u32) -> Theme {
        let dark = match mode {
            1 => false,
            2 => true,
            _ => !system_is_light(),
        };
        let style = crate::defaults::get_u32("Style", DEFAULT_STYLE).min(3) as usize;
        let ink = if dark { WHITE } else { BLACK };
        let mut t = if dark {
            Theme {
                dark, accent: accent(dark), round: 1.0,
                canvas: rgb(0x1A1A1A), bar: rgb(0x202020), surface: rgb(0x2C2C2C),
                stroke: alpha(WHITE, 0.085), hover: alpha(WHITE, 0.075), press: alpha(WHITE, 0.045),
                text: WHITE, text2: alpha(WHITE, 0.79), text3: alpha(WHITE, 0.54),
                on_accent: BLACK,
            }
        } else {
            Theme {
                dark, accent: accent(dark), round: 1.0,
                canvas: rgb(0xEEEEEE), bar: rgb(0xF3F3F3), surface: rgb(0xFBFBFB),
                stroke: alpha(BLACK, 0.09), hover: alpha(BLACK, 0.055), press: alpha(BLACK, 0.035),
                text: rgb(0x1B1B1B), text2: alpha(BLACK, 0.68), text3: alpha(BLACK, 0.47),
                on_accent: WHITE,
            }
        };
        if style > 0 {
            let [canvas, bar, surface, text, acc] = PALETTES[style - 1][if dark { 0 } else { 1 }];
            t.canvas = rgb(canvas);
            t.bar = rgb(bar);
            t.surface = rgb(surface);
            t.text = rgb(text);
            t.text2 = alpha(rgb(text), 0.72);
            t.text3 = alpha(rgb(text), 0.5);
            t.stroke = alpha(ink, if style == 1 { 0.14 } else { 0.1 });
            t.accent = rgb(acc);
            t.round = [1.5, 3.0, 2.0][style - 1];
        }
        let pick = crate::defaults::get_u32("Accent", 0) as usize;
        if pick > 0 && pick < ACCENTS.len() {
            t.accent = rgb(ACCENTS[pick]);
        }
        match crate::defaults::get_u32("Corners", 0) {
            1 => t.round = 0.0,
            2 => t.round = 1.5,
            3 => t.round = 3.0,
            _ => {}
        }
        // Text on the accent is whichever of black and white reads better.
        let c = t.accent;
        t.on_accent = if 0.299 * c.r + 0.587 * c.g + 0.114 * c.b > 0.55 { BLACK } else { WHITE };
        t
    }
}
