//! GPU device, flip-model swapchain and a small drawing API on top of Direct2D.
use crate::{captions::Mark, theme::{alpha, rgb, Color, BLACK, PINK, PINK_DEEP, PINK_LIGHT, WHITE}};
use std::{cell::RefCell, collections::HashMap};
use windows::{
    core::*,
    Foundation::Numerics::Matrix3x2,
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D::*,
            Direct3D11::*,
            DirectWrite::*,
            Dxgi::{Common::*, *},
        },
    },
};

pub type Rect = D2D_RECT_F;

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { left: x, top: y, right: x + w, bottom: y + h }
}
pub fn inset(r: Rect, d: f32) -> Rect {
    Rect { left: r.left + d, top: r.top + d, right: r.right - d, bottom: r.bottom - d }
}
pub fn contains(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}
pub fn width(r: &Rect) -> f32 {
    r.right - r.left
}
pub fn height(r: &Rect) -> f32 {
    r.bottom - r.top
}

/// The icon id of the support heart, drawn here because it has colours of its own.
pub const HEART: u16 = 4;

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// How one block of subtitle words is written.
pub struct Caption<'a> {
    pub size: f32,
    pub font: &'a str,
    /// A font file the person picked; empty for an installed family.
    pub file: &'a str,
    pub bold: bool,
    pub locale: &'a str,
    pub color: Color,
    /// 0 outline, 1 shade, 2 solid box.
    pub back: u32,
    /// Where the words hang in their area: 0 left or top, 1 middle, 2 right or bottom.
    pub across: u8,
    pub down: u8,
    pub marks: &'a [Mark],
}

/// The English name of a font family.
unsafe fn family_name(names: &IDWriteLocalizedStrings) -> Result<String> {
    let (mut i, mut there) = (0, BOOL(0));
    names.FindLocaleName(w!("en-us"), &mut i, &mut there)?;
    if !there.as_bool() {
        i = 0;
    }
    let mut buf = vec![0u16; names.GetStringLength(i)? as usize + 1];
    names.GetString(i, &mut buf)?;
    Ok(String::from_utf16_lossy(&buf[..buf.len() - 1]))
}

pub struct Gfx {
    /// Corner radius multiplier of the current theme.
    pub corner: f32,
    pub d3d: ID3D11Device,
    pub dc: ID2D1DeviceContext,
    swap: IDXGISwapChain1,
    target: Option<ID2D1Bitmap1>,
    dw: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
    formats: RefCell<HashMap<(u32, bool, bool), IDWriteTextFormat>>,
    pub size: (u32, u32),
    /// The last font file opened, with its collection and the family inside.
    own: RefCell<Option<(String, Option<(IDWriteFontCollection, String)>)>>,
    /// The heart on a 24-unit grid, and its pink fill.
    heart: ID2D1PathGeometry1,
    rose: ID2D1LinearGradientBrush,
}

pub unsafe fn create_d3d() -> Result<ID3D11Device> {
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    let mut dev = None;
    let mut ctx = None;
    let mut make = |kind: D3D_DRIVER_TYPE, f: D3D11_CREATE_DEVICE_FLAG| {
        D3D11CreateDevice(None, kind, HMODULE::default(), f, None, D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx))
    };
    if make(D3D_DRIVER_TYPE_HARDWARE, flags).is_err() {
        make(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT)?;
    }
    let mt: ID3D11Multithread = ctx.ok_or_else(|| Error::from(E_FAIL))?.cast()?;
    let _ = mt.SetMultithreadProtected(true);
    dev.ok_or_else(|| Error::from(E_FAIL))
}

/// A heart on a 24-unit grid.
unsafe fn heart_path(d2d: &ID2D1Factory1) -> Result<ID2D1PathGeometry1> {
    let shape = d2d.CreatePathGeometry()?;
    let sink = shape.Open()?;
    let p = |x, y| D2D_POINT_2F { x, y };
    let curve = |point1, point2, point3| D2D1_BEZIER_SEGMENT { point1, point2, point3 };
    sink.BeginFigure(p(12.0, 21.35), D2D1_FIGURE_BEGIN_FILLED);
    sink.AddLine(p(10.55, 20.03));
    sink.AddBeziers(&[
        curve(p(5.4, 15.36), p(2.0, 12.28), p(2.0, 8.5)),
        curve(p(2.0, 5.42), p(4.42, 3.0), p(7.5, 3.0)),
        curve(p(9.24, 3.0), p(10.91, 3.81), p(12.0, 5.09)),
        curve(p(13.09, 3.81), p(14.76, 3.0), p(16.5, 3.0)),
        curve(p(19.58, 3.0), p(22.0, 5.42), p(22.0, 8.5)),
        curve(p(22.0, 12.28), p(18.6, 15.36), p(13.45, 20.04)),
    ]);
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    sink.Close()?;
    Ok(shape)
}

impl Gfx {
    pub unsafe fn new(hwnd: HWND, w: u32, h: u32) -> Result<Gfx> {
        let d3d = create_d3d()?;
        let dxgi: IDXGIDevice = d3d.cast()?;
        let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w.max(1),
            Height: h.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_NONE,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        let swap = factory.CreateSwapChainForHwnd(&d3d, hwnd, &desc, None, None)?;
        let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
        let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let dc = d2d.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let brush = dc.CreateSolidColorBrush(&crate::theme::WHITE, None)?;
        let heart = heart_path(&d2d)?;
        let rt: ID2D1RenderTarget = dc.cast()?;
        let stop = |position, color| D2D1_GRADIENT_STOP { position, color };
        let stops = rt.CreateGradientStopCollection(&[stop(0.0, PINK_LIGHT), stop(0.5, PINK), stop(1.0, PINK_DEEP)], D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        let across = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: 5.0, y: 3.0 }, endPoint: D2D_POINT_2F { x: 19.0, y: 21.0 } };
        let rose = rt.CreateLinearGradientBrush(&across, None, &stops)?;
        let mut g = Gfx { corner: 1.0, d3d, dc, swap, target: None, dw, brush, formats: Default::default(), own: Default::default(), size: (w.max(1), h.max(1)), heart, rose };
        g.bind_target()?;
        Ok(g)
    }

    unsafe fn bind_target(&mut self) -> Result<()> {
        let surface: IDXGISurface = self.swap.GetBuffer(0)?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let bmp = self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
        self.dc.SetTarget(&bmp);
        self.target = Some(bmp);
        Ok(())
    }

    pub unsafe fn resize(&mut self, w: u32, h: u32) -> Result<()> {
        let (w, h) = (w.max(1), h.max(1));
        if self.size == (w, h) && self.target.is_some() {
            return Ok(());
        }
        self.dc.SetTarget(None::<&ID2D1Image>);
        self.target = None;
        self.swap.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        self.size = (w, h);
        self.bind_target()
    }

    /// Returns false when the GPU device was lost and must be recreated.
    pub unsafe fn present(&self) -> bool {
        let hr = self.swap.Present(1, DXGI_PRESENT(0));
        hr != DXGI_ERROR_DEVICE_REMOVED && hr != DXGI_ERROR_DEVICE_RESET
    }

    /// Saves the frame that was just drawn (before present) as straight RGB, used by --shot.
    pub unsafe fn capture(&self) -> Result<(Vec<u8>, u32, u32)> {
        let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
        let mut d = D3D11_TEXTURE2D_DESC::default();
        back.GetDesc(&mut d);
        d.Usage = D3D11_USAGE_STAGING;
        d.BindFlags = 0;
        d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        d.MiscFlags = 0;
        let mut staging = None;
        self.d3d.CreateTexture2D(&d, None, Some(&mut staging))?;
        let staging = staging.ok_or_else(|| Error::from(E_FAIL))?;
        let ctx = self.d3d.GetImmediateContext()?;
        ctx.CopyResource(&staging, &back);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let mut out = Vec::with_capacity((d.Width * d.Height * 3) as usize);
        for y in 0..d.Height {
            let row = std::slice::from_raw_parts((map.pData as *const u8).add((y * map.RowPitch) as usize), (d.Width * 4) as usize);
            for p in row.chunks_exact(4) {
                out.extend_from_slice(&[p[2], p[1], p[0]]);
            }
        }
        ctx.Unmap(&staging, 0);
        Ok((out, d.Width, d.Height))
    }

    pub unsafe fn bitmap(&self, pbgra: &[u8], w: u32, h: u32) -> Result<ID2D1Bitmap1> {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(pbgra.as_ptr() as _), w * 4, &props)
    }

    /// Draws a bitmap stretched into `r`.
    pub unsafe fn image(&self, b: &ID2D1Bitmap1, r: Rect) {
        self.dc.DrawBitmap(b, Some(&r), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
    }
    unsafe fn paint(&self, c: Color) -> &ID2D1SolidColorBrush {
        self.brush.SetColor(&c);
        &self.brush
    }
    pub unsafe fn fill(&self, r: Rect, c: Color) {
        self.dc.FillRectangle(&r, self.paint(c));
    }
    /// Circles and pills keep their shape; other corners follow the theme.
    fn cornered(&self, r: Rect, radius: f32) -> f32 {
        let half = (r.right - r.left).min(r.bottom - r.top) / 2.0;
        if radius >= half - 0.5 { radius } else { (radius * self.corner).min(half) }
    }
    pub unsafe fn round(&self, r: Rect, radius: f32, c: Color) {
        let radius = self.cornered(r, radius);
        self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, self.paint(c));
    }
    pub unsafe fn border(&self, r: Rect, radius: f32, c: Color, w: f32) {
        let radius = self.cornered(r, radius);
        let rr = D2D1_ROUNDED_RECT { rect: inset(r, w / 2.0), radiusX: radius, radiusY: radius };
        self.dc.DrawRoundedRectangle(&rr, self.paint(c), w, None);
    }
    pub unsafe fn circle(&self, x: f32, y: f32, radius: f32, c: Color) {
        let e = D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: radius, radiusY: radius };
        self.dc.FillEllipse(&e, self.paint(c));
    }
    pub unsafe fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, w: f32) {
        self.dc.DrawLine(D2D_POINT_2F { x: x0, y: y0 }, D2D_POINT_2F { x: x1, y: y1 }, self.paint(c), w, None);
    }

    /// Vertical fade, used behind overlay controls on top of video.
    pub unsafe fn fade(&self, r: Rect, top: Color, bottom: Color) {
        let Ok(rt) = self.dc.cast::<ID2D1RenderTarget>() else { return };
        let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: top }, D2D1_GRADIENT_STOP { position: 1.0, color: bottom }];
        let Ok(col) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: 0.0, y: r.top }, endPoint: D2D_POINT_2F { x: 0.0, y: r.bottom } };
        if let Ok(b) = rt.CreateLinearGradientBrush(&props, None, &col) {
            rt.FillRectangle(&r, &b);
        }
    }

    /// The support heart, `size` pixels wide around (x, y), with an optional pink glow.
    pub unsafe fn heart(&self, x: f32, y: f32, size: f32, glow: f32) {
        let Ok(rt) = self.dc.cast::<ID2D1RenderTarget>() else { return };
        if glow > 0.0 {
            self.halo(x, y, size * 1.15, alpha(PINK, 0.5 * glow));
        }
        let s = size / 20.0;
        let mut before = Matrix3x2::default();
        rt.GetTransform(&mut before);
        rt.SetTransform(&Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: x - 12.0 * s, M32: y - 12.2 * s });
        rt.FillGeometry(&self.heart, &self.rose, None::<&ID2D1Brush>);
        // Two small highlights make it glossy.
        self.circle(6.7, 7.2, 1.3, alpha(WHITE, 0.65));
        self.circle(5.1, 9.8, 0.65, alpha(WHITE, 0.45));
        rt.SetTransform(&before);
    }

    /// A soft round glow that fades to nothing at `radius`.
    pub unsafe fn halo(&self, x: f32, y: f32, radius: f32, c: Color) {
        let Ok(rt) = self.dc.cast::<ID2D1RenderTarget>() else { return };
        let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: c }, D2D1_GRADIENT_STOP { position: 1.0, color: alpha(c, 0.0) }];
        let Ok(col) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
        let center = D2D_POINT_2F { x, y };
        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center, gradientOriginOffset: D2D_POINT_2F::default(), radiusX: radius, radiusY: radius };
        if let Ok(b) = rt.CreateRadialGradientBrush(&props, None, &col) {
            rt.FillEllipse(&D2D1_ELLIPSE { point: center, radiusX: radius, radiusY: radius }, &b);
        }
    }

    /// A rounded box shading from one colour on the left to another on the right.
    pub unsafe fn blend(&self, r: Rect, radius: f32, from: Color, to: Color) {
        let Ok(rt) = self.dc.cast::<ID2D1RenderTarget>() else { return };
        let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: from }, D2D1_GRADIENT_STOP { position: 1.0, color: to }];
        let Ok(col) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: r.left, y: r.top }, endPoint: D2D_POINT_2F { x: r.right, y: r.top } };
        if let Ok(b) = rt.CreateLinearGradientBrush(&props, None, &col) {
            let radius = self.cornered(r, radius);
            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &b);
        }
    }

    unsafe fn format(&self, size: f32, bold: bool, icon: bool) -> Option<IDWriteTextFormat> {
        let key = ((size * 4.0) as u32, bold, icon);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Some(f.clone());
        }
        let family = if icon { w!("Segoe Fluent Icons") } else { w!("Segoe UI Variable Text") };
        let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let f = self.dw.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us")).ok()?;
        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        if !icon {
            if let Ok(sign) = self.dw.CreateEllipsisTrimmingSign(&f) {
                let t = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                let _ = f.SetTrimming(&t, &sign);
            }
        }
        self.formats.borrow_mut().insert(key, f.clone());
        Some(f)
    }

    unsafe fn draw_str(&self, s: &str, r: Rect, size: f32, bold: bool, icon: bool, c: Color, a: Align) {
        let Some(f) = self.format(size, bold, icon) else { return };
        let _ = f.SetTextAlignment(match a {
            Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
        });
        let u: Vec<u16> = s.encode_utf16().collect();
        self.dc.DrawText(&u, &f, &r, self.paint(c), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
    }
    pub unsafe fn text(&self, s: &str, r: Rect, size: f32, c: Color, a: Align) {
        self.draw_str(s, r, size, false, false, c, a);
    }
    pub unsafe fn bold(&self, s: &str, r: Rect, size: f32, c: Color, a: Align) {
        self.draw_str(s, r, size, true, false, c, a);
    }
    pub unsafe fn icon(&self, glyph: u16, r: Rect, size: f32, c: Color) {
        if glyph < 8 {
            return self.drawn_icon(glyph, r, size, c);
        }
        self.draw_str(&String::from_utf16_lossy(&[glyph]), r, size, false, true, c, Align::Center);
    }
    /// Icons the system font lacks, drawn on a 16-unit grid with pixel-snapped strokes.
    unsafe fn drawn_icon(&self, id: u16, r: Rect, size: f32, c: Color) {
        if id == HEART {
            return self.heart((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, size * 1.1, 0.0);
        }
        let u = size / 16.0;
        let w = u.round().max(1.0);
        let (x, y) = (((r.left + r.right - size) / 2.0).round(), ((r.top + r.bottom - size) / 2.0).round());
        let segments: &[[f32; 4]] = match id {
            // Text inside a scan frame.
            1 => &[[1., 1., 5., 1.], [1., 1., 1., 5.], [11., 1., 15., 1.], [15., 1., 15., 5.], [1., 15., 5., 15.], [1., 11., 1., 15.],
                   [11., 15., 15., 15.], [15., 11., 15., 15.], [4., 5., 12., 5.], [4., 8., 12., 8.], [4., 11., 9., 11.]],
            // 1:1
            2 => &[[1., 2., 15., 2.], [1., 14., 15., 14.], [1., 2., 1., 14.], [15., 2., 15., 14.], [5., 5., 5., 11.], [4., 6., 5., 5.],
                   [11., 5., 11., 11.], [10., 6., 11., 5.], [8., 6., 8., 6.], [8., 10., 8., 10.]],
            // Resize: a small picture growing to a large one.
            _ => &[[1., 1., 15., 1.], [15., 1., 15., 15.], [1., 15., 15., 15.], [1., 1., 1., 15.], [1., 8., 8., 8.], [8., 8., 8., 15.],
                   [8., 8., 12., 4.], [9., 4., 12., 4.], [12., 4., 12., 7.]],
        };
        for l in segments {
            let (x0, y0) = (x + (l[0] * u).round(), y + (l[1] * u).round());
            let (x1, y1) = (x + (l[2] * u).round(), y + (l[3] * u).round());
            // Straight strokes are filled rectangles, so every pixel is fully on or off.
            if l[0] == l[2] || l[1] == l[3] {
                self.fill(rect(x0.min(x1), y0.min(y1), (x1 - x0).abs() + w, (y1 - y0).abs() + w), c);
            } else {
                let half = w / 2.0;
                self.line(x0 + half, y0 + half, x1 + half, y1 + half, c, w);
            }
        }
    }

    unsafe fn open_font(&self, file: &str) -> Result<Option<(IDWriteFontCollection, String)>> {
        let factory: IDWriteFactory5 = self.dw.cast()?;
        let reference = self.dw.CreateFontFileReference(&HSTRING::from(file), None)?;
        let builder = factory.CreateFontSetBuilder()?;
        builder.AddFontFile(&reference)?;
        let set = builder.CreateFontSet()?;
        let collection: IDWriteFontCollection = factory.CreateFontCollectionFromFontSet(&set)?.cast()?;
        if collection.GetFontFamilyCount() == 0 {
            return Ok(None);
        }
        let name = family_name(&collection.GetFontFamily(0)?.GetFamilyNames()?)?;
        Ok(Some((collection, name)))
    }

    /// The collection holding a font file of the person's, opened once.
    unsafe fn own_font(&self, file: &str) -> Option<(IDWriteFontCollection, String)> {
        if let Some((_, found)) = self.own.borrow().as_ref().filter(|o| o.0 == file) {
            return found.clone();
        }
        let found = self.open_font(file).ok().flatten();
        *self.own.borrow_mut() = Some((file.to_owned(), found.clone()));
        found
    }

    /// The family a font file holds; None when it is not a usable font.
    pub unsafe fn family_of(&self, file: &str) -> Option<String> {
        self.own.borrow_mut().take();
        self.own_font(file).map(|f| f.1)
    }

    /// The font families installed in Windows, by name.
    pub unsafe fn families(&self) -> Vec<String> {
        let mut all = None;
        if self.dw.GetSystemFontCollection(&mut all, false).is_err() {
            return Vec::new();
        }
        let Some(all) = all else { return Vec::new() };
        let name = |i| {
            let family = all.GetFontFamily(i).ok()?;
            let name = family_name(&family.GetFamilyNames().ok()?).ok()?;
            // Fonts of icons and signs cannot write words.
            let signs = family.GetFont(0).is_ok_and(|f| f.IsSymbolFont().as_bool()) || name.ends_with("Icons") || name.ends_with("Assets");
            (!signs).then_some(name)
        };
        let mut names: Vec<String> = (0..all.GetFontFamilyCount()).filter_map(name).collect();
        names.sort_by_key(|n| n.to_lowercase());
        names
    }

    /// A few letters in an installed family, to show what it looks like.
    pub unsafe fn sample(&self, s: &str, family: &str, r: Rect, size: f32, c: Color) {
        let family = HSTRING::from(family);
        let Ok(f) = self.dw.CreateTextFormat(&family, None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us")) else { return };
        let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let u: Vec<u16> = s.encode_utf16().collect();
        let Ok(layout) = self.dw.CreateTextLayout(&u, &f, (r.right - r.left).max(1.0), (r.bottom - r.top).max(1.0)) else { return };
        let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        self.dc.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED);
        self.dc.DrawTextLayout(D2D_POINT_2F { x: r.left, y: r.top }, &layout, self.paint(c), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        self.dc.PopAxisAlignedClip();
    }

    /// Subtitle words: wrapped, each line marked with its direction, outlined or on a plate
    /// so they stay legible on any picture.
    pub unsafe fn caption(&self, s: &str, area: Rect, look: &Caption) {
        let weight = if look.bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let own = (!look.file.is_empty()).then(|| self.own_font(look.file)).flatten();
        let family = HSTRING::from(own.as_ref().map_or(look.font, |o| o.1.as_str()));
        let locale = HSTRING::from(look.locale);
        let (style, stretch) = (DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL);
        let format = match &own {
            Some((collection, _)) => self.dw.CreateTextFormat(&family, collection, weight, style, stretch, look.size, &locale),
            None => self.dw.CreateTextFormat(&family, None, weight, style, stretch, look.size, &locale),
        };
        let Ok(f) = format else { return };
        let _ = f.SetTextAlignment(match look.across {
            0 => DWRITE_TEXT_ALIGNMENT_LEADING,
            2 => DWRITE_TEXT_ALIGNMENT_TRAILING,
            _ => DWRITE_TEXT_ALIGNMENT_CENTER,
        });
        let u: Vec<u16> = s.encode_utf16().collect();
        let Ok(layout) = self.dw.CreateTextLayout(&u, &f, (area.right - area.left).max(1.0), 8000.0) else { return };
        let all = u.len() as u32;
        let range = |m: &Mark| DWRITE_TEXT_RANGE { startPosition: m.from.min(all), length: m.len.min(all.saturating_sub(m.from)) };
        for m in look.marks {
            if m.pen.bold {
                let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range(m));
            }
            if m.pen.italic {
                let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range(m));
            }
            if m.pen.underline {
                let _ = layout.SetUnderline(true, range(m));
            }
            if m.pen.strike {
                let _ = layout.SetStrikethrough(true, range(m));
            }
            if m.pen.scale > 0 {
                let _ = layout.SetFontSize(look.size * f32::from(m.pen.scale) / 100.0, range(m));
            }
        }
        let mut m = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut m).is_err() {
            return;
        }
        let x = area.left.round();
        let y = match look.down {
            0 => area.top,
            1 => (area.top + area.bottom - m.height) / 2.0,
            _ => area.bottom - m.height,
        }
        .round();
        let size = look.size;
        let draw = |dx: f32, dy: f32, c: Color| {
            self.dc.DrawTextLayout(D2D_POINT_2F { x: x + dx, y: y + dy }, &layout, self.paint(c), D2D1_DRAW_TEXT_OPTIONS_NONE);
        };
        if look.back == 0 {
            let o = (size * 0.06).max(1.0);
            draw(0.0, o * 2.2, alpha(BLACK, 0.45));
            for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (0.7, 0.7), (-0.7, 0.7), (0.7, -0.7), (-0.7, -0.7)] {
                draw(dx * o, dy * o, alpha(BLACK, 0.92));
            }
        } else {
            let (px, py) = (size * 0.4, size * 0.12);
            let plate = rect(x + m.left - px, y + m.top - py, m.width + 2.0 * px, m.height + 2.0 * py);
            self.round(plate, size * 0.2, alpha(BLACK, if look.back == 1 { 0.55 } else { 0.95 }));
        }
        // The file's colours go on only now, so the outline stays black.
        for mark in look.marks {
            let Some(colour) = mark.pen.colour else { continue };
            if let Ok(brush) = self.dc.CreateSolidColorBrush(&rgb(colour), None) {
                let _ = layout.SetDrawingEffect(&brush, range(mark));
            }
        }
        self.dc.DrawTextLayout(D2D_POINT_2F { x, y }, &layout, self.paint(look.color), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
    }

    /// Real text width, so no control is ever sized by guessing.
    pub unsafe fn measure(&self, s: &str, size: f32, bold: bool) -> f32 {
        let Some(f) = self.format(size, bold, false) else { return 0.0 };
        let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let u: Vec<u16> = s.encode_utf16().collect();
        let Ok(layout) = self.dw.CreateTextLayout(&u, &f, 4000.0, 100.0) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        let _ = layout.GetMetrics(&mut m);
        m.width.ceil()
    }

    /// Where the caret stands after `before` UTF-16 units of `s`, also in right-to-left text.
    pub unsafe fn caret_x(&self, s: &str, size: f32, before: usize) -> f32 {
        let Some(f) = self.format(size, false, false) else { return 0.0 };
        let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let u: Vec<u16> = s.encode_utf16().collect();
        if u.is_empty() {
            return 0.0;
        }
        let Ok(layout) = self.dw.CreateTextLayout(&u, &f, 4000.0, 100.0) else { return 0.0 };
        let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        // The far edge of the character just passed, whichever side that is.
        let (at, trailing) = if before == 0 { (0, false) } else { (before as u32 - 1, true) };
        let _ = layout.HitTestTextPosition(at, trailing, &mut x, &mut y, &mut m);
        x
    }
}
