//! Turns a file into premultiplied BGRA pixels. Runs on worker threads.
use std::{path::Path, sync::Arc};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Gdi::*, Imaging::*},
        System::Com::*,
        UI::Shell::*,
    },
};

pub const VIDEO: &[&str] = &["mp4", "webm", "mkv", "mov", "avi", "wmv", "m4v", "3gp", "3g2", "mpg", "mpeg", "m2v", "m2ts", "mts", "ts", "asf", "ogv",
    "qt", "mqv", "3gpp", "mk3d", "flv", "f4v", "vob", "divx", "dv", "mxf", "rm", "rmvb", "ogm", "m1v", "ivf"];

pub const IMAGE: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "apng", "gif", "bmp", "dib", "tif", "tiff", "webp", "svg", "svgz",
    "heic", "heif", "avif", "ico", "jxr", "wdp", "dds", "jxl", "tga", "qoi", "pnm", "pbm", "pgm", "ppm", "hdr", "exr", "ff",
    "dng", "cr2", "cr3", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw",
];

/// Largest bitmap a Direct3D 11 GPU accepts.
const MAX_SIDE: u32 = 16384;
const MAX_ANIM_BYTES: usize = 512 << 20;
/// The largest animation canvas, in pixels.
const MAX_CANVAS: u64 = 40_000_000;

/// Names browsers and download managers give a file that is still arriving.
const PARTIAL: &[&str] = &["crdownload", "part", "partial", "download", "opdownload", "downloading", "!qb", "!ut", "bc!"];
const MAX_PIXELS: u64 = 120_000_000;

fn raw_ext(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}
pub fn is_partial(p: &Path) -> bool {
    PARTIAL.contains(&raw_ext(p).as_str())
}
/// The media extension: "clip.mp4.crdownload" is an mp4.
pub fn ext(p: &Path) -> String {
    match is_partial(p) {
        true => p.file_stem().map(|s| raw_ext(Path::new(s))).unwrap_or_default(),
        false => raw_ext(p),
    }
}
pub fn is_video(p: &Path) -> bool {
    VIDEO.contains(&ext(p).as_str())
}
pub fn is_supported(p: &Path) -> bool {
    let e = ext(p);
    IMAGE.contains(&e.as_str()) || VIDEO.contains(&e.as_str())
}
pub fn wide(p: &Path) -> HSTRING {
    HSTRING::from(p.as_os_str())
}

pub struct Frame {
    pub px: Vec<u8>,
    pub delay: u32,
}

pub struct Image {
    pub w: u32,
    pub h: u32,
    pub frames: Vec<Frame>,
}

impl Image {
    /// Moves, so it cannot be edited as one picture.
    pub fn animated(&self) -> bool {
        self.frames.len() > 1 || self.frames.first().is_some_and(|f| f.delay > 0)
    }
    pub fn bytes(&self) -> usize {
        self.frames.iter().map(|f| f.px.len()).sum()
    }
    fn still(w: u32, h: u32, px: Vec<u8>) -> Image {
        Image { w, h, frames: vec![Frame { px, delay: 0 }] }
    }
}

pub unsafe fn wic_factory() -> Result<IWICImagingFactory> {
    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
}

pub(crate) fn premultiply(rgba: &mut [u8]) {
    for p in rgba.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
        p.swap(0, 2);
    }
}

unsafe fn meta_u32(r: Option<&IWICMetadataQueryReader>, name: PCWSTR) -> u32 {
    let mut v = PROPVARIANT::default();
    match r {
        Some(r) if r.GetMetadataByName(name, &mut v).is_ok() => u32::try_from(&v).unwrap_or(0),
        _ => 0,
    }
}

unsafe fn to_pbgra(wic: &IWICImagingFactory, src: &IWICBitmapSource) -> Result<(Vec<u8>, u32, u32)> {
    let c = wic.CreateFormatConverter()?;
    c.Initialize(src, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
    let (mut w, mut h) = (0u32, 0u32);
    c.GetSize(&mut w, &mut h)?;
    // Report "too large" instead of aborting when memory runs out.
    let size = w as usize * h as usize * 4;
    let mut px = Vec::new();
    px.try_reserve_exact(size).map_err(|_| Error::from(E_OUTOFMEMORY))?;
    px.resize(size, 0);
    if let Err(e) = c.CopyPixels(std::ptr::null(), w * 4, &mut px) {
        // A file cut short: keep the rows that can still be read.
        let (row, mut got) = (w as usize * 4, 0);
        for y in (0..h).step_by(16) {
            let n = 16.min(h - y);
            let area = WICRect { X: 0, Y: y as i32, Width: w as i32, Height: n as i32 };
            let from = y as usize * row;
            if c.CopyPixels(&area, w * 4, &mut px[from..from + n as usize * row]).is_err() {
                break;
            }
            got += n;
        }
        if got == 0 {
            return Err(e);
        }
    }
    Ok((px, w, h))
}

/// Converts pixels tagged with an ICC profile (wide gamut phone and camera photos) to sRGB.
unsafe fn color_managed(wic: &IWICImagingFactory, frame: &IWICBitmapFrameDecode, src: IWICBitmapSource) -> IWICBitmapSource {
    let attempt = || -> Result<IWICBitmapSource> {
        let mut count = 0u32;
        frame.GetColorContexts(&mut [], &mut count)?;
        if count == 0 {
            return Err(E_FAIL.into());
        }
        let mut list = [Some(wic.CreateColorContext()?)];
        frame.GetColorContexts(&mut list, &mut count)?;
        let from = list[0].clone().ok_or_else(|| Error::from(E_FAIL))?;
        let to = wic.CreateColorContext()?;
        to.InitializeFromExifColorSpace(1)?;
        let t = wic.CreateColorTransformer()?;
        t.Initialize(&src, &from, &to, &GUID_WICPixelFormat32bppBGRA)?;
        // Force one pixel through so unsupported profiles fail here, not later.
        let mut probe = [0u8; 4];
        t.CopyPixels(&WICRect { X: 0, Y: 0, Width: 1, Height: 1 }, 4, &mut probe)?;
        t.cast()
    };
    attempt().unwrap_or(src)
}

/// Applies the rotation a camera recorded. The flag says the sides were swapped.
unsafe fn upright(wic: &IWICImagingFactory, frame: &IWICBitmapFrameDecode, path: &Path, src: IWICBitmapSource) -> Result<(IWICBitmapSource, bool)> {
    // HEIF applies its own rotation inside the codec; JPEG and TIFF need the EXIF tag.
    let q = frame.GetMetadataQueryReader().ok();
    let orient = match ext(path).as_str() {
        "jpg" | "jpeg" | "jpe" | "jfif" => meta_u32(q.as_ref(), w!("/app1/ifd/{ushort=274}")),
        "tif" | "tiff" => meta_u32(q.as_ref(), w!("/ifd/{ushort=274}")),
        _ => 0,
    };
    let t = match orient {
        2 => 8,
        3 => 2,
        4 => 16,
        5 => 11,
        6 => 1,
        7 => 9,
        8 => 3,
        _ => 0,
    };
    if t == 0 {
        return Ok((src, false));
    }
    let cached = wic.CreateBitmapFromSource(&src, WICBitmapCacheOnLoad)?;
    let flip = wic.CreateBitmapFlipRotator()?;
    flip.Initialize(&cached, WICBitmapTransformOptions(t))?;
    Ok((flip.cast()?, (5..=8).contains(&orient)))
}

/// A quick first look at a file that takes a while: a GIF's first frame, or a large JPEG
/// read at a fraction of its size. `w` and `h` are those of the full picture.
pub struct Peek {
    pub img: Arc<Image>,
    pub w: u32,
    pub h: u32,
}

const PEEK_PIXELS: u64 = 4_000_000;

pub unsafe fn peek(wic: &IWICImagingFactory, path: &Path) -> Option<Peek> {
    let e = ext(path);
    let is_gif = e == "gif";
    if !is_gif && !matches!(e.as_str(), "jpg" | "jpeg" | "jpe" | "jfif") {
        return None;
    }
    let dec = wic.CreateDecoderFromFilename(&wide(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
    if is_gif {
        if dec.GetContainerFormat().ok()? != GUID_ContainerFormatGif {
            return None;
        }
        let img = gif(wic, &dec, 1).ok()?;
        let (w, h) = (img.w, img.h);
        return Some(Peek { img: Arc::new(img), w, h });
    }
    let frame = dec.GetFrame(0).ok()?;
    let (mut w, mut h) = (0u32, 0u32);
    frame.GetSize(&mut w, &mut h).ok()?;
    let pixels = w as u64 * h as u64;
    if pixels < PEEK_PIXELS || w.max(h) > MAX_SIDE || pixels > MAX_PIXELS {
        return None;
    }
    // The JPEG codec can scale by halves while it reads, far less work than a full decode.
    let mut div = 2;
    while div < 8 && w.max(h) / (div * 2) >= 1024 {
        div *= 2;
    }
    let reader: IWICBitmapSourceTransform = frame.cast().ok()?;
    let (mut sw, mut sh) = ((w / div).max(1), (h / div).max(1));
    reader.GetClosestSize(&mut sw, &mut sh).ok()?;
    let mut format = GUID_WICPixelFormat32bppBGRA;
    reader.GetClosestPixelFormat(&mut format).ok()?;
    // Colour and grey JPEGs; anything rarer (CMYK) simply waits for the full decode.
    let bytes = match format {
        f if f == GUID_WICPixelFormat24bppBGR => 3,
        f if f == GUID_WICPixelFormat32bppBGRA || f == GUID_WICPixelFormat32bppBGR => 4,
        f if f == GUID_WICPixelFormat8bppGray => 1,
        _ => return None,
    };
    let stride = (sw * bytes + 3) & !3;
    let mut buf = vec![0u8; stride as usize * sh as usize];
    reader.CopyPixels(std::ptr::null(), sw, sh, &format, WICBitmapTransformRotate0, stride, &mut buf).ok()?;
    let small = wic.CreateBitmapFromMemory(sw, sh, &format, stride, &buf).ok()?;
    let src = color_managed(wic, &frame, small.cast().ok()?);
    let (src, swapped) = upright(wic, &frame, path, src).ok()?;
    let (px, pw, ph) = to_pbgra(wic, &src).ok()?;
    if swapped {
        std::mem::swap(&mut w, &mut h);
    }
    Some(Peek { img: Arc::new(Image::still(pw, ph, px)), w, h })
}

unsafe fn wic_still(wic: &IWICImagingFactory, dec: &IWICBitmapDecoder, path: &Path) -> Result<Image> {
    // Icons store several sizes: pick the largest.
    let mut best = dec.GetFrame(0)?;
    if ext(path) == "ico" {
        let mut area = 0u64;
        for i in 0..dec.GetFrameCount()? {
            let f = dec.GetFrame(i)?;
            let (mut w, mut h) = (0, 0);
            f.GetSize(&mut w, &mut h)?;
            if w as u64 * h as u64 > area {
                area = w as u64 * h as u64;
                best = f;
            }
        }
    }
    let mut src: IWICBitmapSource = best.cast()?;
    src = color_managed(wic, &best, src);

    let (mut w, mut h) = (0u32, 0u32);
    src.GetSize(&mut w, &mut h)?;
    let pixels = w as u64 * h as u64;
    if w.max(h) > MAX_SIDE || pixels > MAX_PIXELS {
        let s = (MAX_SIDE as f64 / w.max(h) as f64).min((MAX_PIXELS as f64 / pixels as f64).sqrt());
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&src, ((w as f64 * s) as u32).max(1), ((h as f64 * s) as u32).max(1), WICBitmapInterpolationModeFant)?;
        src = scaler.cast()?;
    }

    let (src, _) = upright(wic, &best, path, src)?;
    let (px, w, h) = to_pbgra(wic, &src)?;
    Ok(Image::still(w, h, px))
}

/// Composes GIF frames on the logical screen, honouring the disposal method of each one.
unsafe fn gif(wic: &IWICImagingFactory, dec: &IWICBitmapDecoder, limit: u32) -> Result<Image> {
    let g = dec.GetMetadataQueryReader().ok();
    let w = meta_u32(g.as_ref(), w!("/logscrdesc/Width")) as usize;
    let h = meta_u32(g.as_ref(), w!("/logscrdesc/Height")) as usize;
    if w == 0 || h == 0 || (w * h) as u64 > MAX_CANVAS {
        return Err(E_FAIL.into());
    }
    let mut canvas = vec![0u8; w * h * 4];
    let mut frames = Vec::new();
    for i in 0..dec.GetFrameCount()?.min(limit) {
        if (i as usize + 1) * canvas.len() > MAX_ANIM_BYTES {
            break;
        }
        // A GIF cut short still plays the frames that arrived.
        let Ok(f) = dec.GetFrame(i) else { break };
        let q = f.GetMetadataQueryReader().ok();
        let x = meta_u32(q.as_ref(), w!("/imgdesc/Left")) as usize;
        let y = meta_u32(q.as_ref(), w!("/imgdesc/Top")) as usize;
        let disposal = meta_u32(q.as_ref(), w!("/grctlext/Disposal"));
        let delay = meta_u32(q.as_ref(), w!("/grctlext/Delay")) * 10;
        let Ok((px, fw, fh)) = to_pbgra(wic, &f.cast()?) else { break };
        let (fw, fh) = (fw as usize, fh as usize);
        let previous = (disposal == 3).then(|| canvas.clone());
        for row in 0..fh.min(h.saturating_sub(y)) {
            for col in 0..fw.min(w.saturating_sub(x)) {
                let s = (row * fw + col) * 4;
                if px[s + 3] != 0 {
                    let d = ((row + y) * w + col + x) * 4;
                    canvas[d..d + 4].copy_from_slice(&px[s..s + 4]);
                }
            }
        }
        frames.push(Frame { px: canvas.clone(), delay: if delay < 20 { 100 } else { delay } });
        if disposal == 2 {
            for row in y.min(h)..(y + fh).min(h) {
                canvas[(row * w + x.min(w)) * 4..(row * w + (x + fw).min(w)) * 4].fill(0);
            }
        } else if let Some(prev) = previous {
            canvas = prev;
        }
    }
    if frames.is_empty() {
        return Err(E_FAIL.into());
    }
    if frames.len() == 1 {
        frames[0].delay = 0;
    }
    Ok(Image { w: w as u32, h: h as u32, frames })
}

/// An animation, read one composed frame at a time.
pub struct Animation {
    pub w: u32,
    pub h: u32,
    pub frames: Box<dyn Iterator<Item = Frame>>,
}

/// As browsers do: a delay too short to mean anything plays at ten frames a second.
/// Anything above that is kept, so a 60 fps WebP stays at 60.
pub fn shown_for(ms: u32) -> u32 {
    if ms <= 10 { 100 } else { ms }
}

/// The frames of a GIF, APNG or animated WebP. The file's own bytes decide which it is,
/// not its name. None for anything else, a still PNG or WebP too.
pub fn frames(path: &Path) -> Option<Animation> {
    use image::{codecs, AnimationDecoder, ImageDecoder, ImageFormat, ImageReader};
    let format = ImageReader::open(path).ok()?.with_guessed_format().ok()?.format()?;
    // The size in the header is checked before any frame is given memory.
    let fits = |(w, h): (u32, u32)| (w > 0 && h > 0 && w.max(h) <= MAX_SIDE && w as u64 * h as u64 <= MAX_CANVAS).then_some((w, h));
    let open = || std::fs::File::open(path).ok().map(std::io::BufReader::new);
    let ((w, h), frames) = match format {
        ImageFormat::Gif => {
            let d = codecs::gif::GifDecoder::new(open()?).ok()?;
            (fits(d.dimensions())?, d.into_frames())
        }
        ImageFormat::WebP => {
            let d = codecs::webp::WebPDecoder::new(open()?).ok()?;
            if !d.has_animation() {
                return None;
            }
            (fits(d.dimensions())?, d.into_frames())
        }
        ImageFormat::Png => {
            let d = codecs::png::PngDecoder::new(open()?).ok()?;
            if !d.is_apng().ok()? {
                return None;
            }
            (fits(d.dimensions())?, d.apng().ok()?.into_frames())
        }
        _ => return None,
    };
    // A file cut short still plays the frames that arrived.
    let frames = frames.map_while(|f| f.ok()).map(|f| {
        let (num, den) = f.delay().numer_denom_ms();
        let ms = if den == 0 { 100 } else { (num + den / 2) / den };
        let mut buf = f.into_buffer();
        premultiply(&mut buf);
        Frame { px: buf.into_raw(), delay: shown_for(ms) }
    });
    let size = w as usize * h as usize * 4;
    Some(Animation { w, h, frames: Box::new(frames.filter(move |f| f.px.len() == size)) })
}

fn svg(path: &Path) -> Option<Image> {
    use resvg::{tiny_skia, usvg};
    let data = std::fs::read(path).ok()?;
    // An SVG is shown by itself: it may not pull in other files or reach a network share.
    let mut opt = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver { resolve_string: Box::new(|_, _| None), ..Default::default() },
        ..Default::default()
    };
    if ext(path) == "svgz" || data.windows(5).any(|w| w == b"<text") {
        opt.fontdb_mut().load_system_fonts();
    }
    let tree = usvg::Tree::from_data(&data, &opt).ok()?;
    let size = tree.size();
    // Rasterize large enough to stay sharp on a 4K screen.
    let scale = (3072.0 / size.width().max(size.height())).clamp(0.1, 32.0);
    let w = (size.width() * scale).round().max(1.0) as u32;
    let h = (size.height() * scale).round().max(1.0) as u32;
    let mut pm = tiny_skia::Pixmap::new(w, h)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pm.as_mut());
    let mut px = pm.take();
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    Some(Image::still(w, h, px))
}

fn rust_decoder(path: &Path) -> Option<Image> {
    let mut img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    if w.max(h) > MAX_SIDE {
        return None;
    }
    premultiply(&mut img);
    Some(Image::still(w, h, img.into_raw()))
}

/// Some icons hold a PNG without transparency, which strict readers refuse: read that PNG itself.
fn ico_png(path: &Path) -> Option<Image> {
    if std::fs::metadata(path).ok()?.len() > 32 << 20 {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let count = u16::from_le_bytes([*data.get(4)?, *data.get(5)?]) as usize;
    let png = (0..count)
        .filter_map(|i| {
            let e = data.get(6 + i * 16..22 + i * 16)?;
            let side = |v: u8| if v == 0 { 256u32 } else { v as u32 };
            let at = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
            let len = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
            let body = data.get(at..at.checked_add(len)?)?;
            body.starts_with(b"\x89PNG").then(|| (side(e[0]) * side(e[1]), body))
        })
        .max_by_key(|(area, _)| *area)?
        .1;
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    reader.limits(image::Limits::default());
    let mut img = reader.decode().ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    premultiply(&mut img);
    Some(Image::still(w, h, img.into_raw()))
}

/// JPEG XL without any Windows extension (pure Rust), still or animated.
fn jxl(path: &Path) -> Option<Image> {
    use jxl_oxide::{AllocTracker, EnumColourEncoding, JxlImage, RenderingIntent};
    // The memory limit stops a small hostile file from asking for everything.
    let mut file = JxlImage::builder().alloc_tracker(AllocTracker::with_limit(1 << 30)).open(path).ok()?;
    let (w, h) = (file.width(), file.height());
    if w.max(h) > MAX_SIDE || w as u64 * h as u64 > MAX_PIXELS {
        return None;
    }
    file.request_color_encoding(EnumColourEncoding::srgb(RenderingIntent::Relative));
    // Frame times are counted in ticks of this many milliseconds.
    let tick = file.image_header().metadata.animation.as_ref().map(|a| 1000.0 * a.tps_denominator as f64 / a.tps_numerator.max(1) as f64);
    let count = if tick.is_some() { file.num_loaded_keyframes().max(1) } else { 1 };
    let (mut frames, mut size, mut total) = (Vec::new(), (0, 0), 0usize);
    for i in 0..count {
        let render = file.render_frame(i).ok()?;
        let mut stream = render.stream();
        let (w, h, n) = (stream.width(), stream.height(), stream.channels() as usize);
        let pixels = (w as usize).checked_mul(h as usize)?;
        let mut raw = vec![0u8; pixels.checked_mul(n)?];
        stream.write_to_buffer(&mut raw);
        let mut px = vec![255u8; pixels * 4];
        for (o, s) in px.chunks_exact_mut(4).zip(raw.chunks_exact(n.max(1))) {
            match n {
                1 => o[..3].fill(s[0]),
                2 => {
                    o[..3].fill(s[0]);
                    o[3] = s[1];
                }
                3 => o[..3].copy_from_slice(s),
                _ => o.copy_from_slice(&s[..4]),
            }
        }
        premultiply(&mut px);
        total += px.len();
        size = (w, h);
        let delay = tick.map_or(0, |t| ((render.duration() as f64 * t) as u32).max(20));
        frames.push(Frame { px, delay });
        if total > MAX_ANIM_BYTES {
            break;
        }
    }
    (!frames.is_empty()).then_some(Image { w: size.0, h: size.1, frames })
}

pub unsafe fn decode(wic: &IWICImagingFactory, path: &Path) -> std::result::Result<Image, String> {
    let e = ext(path);
    let damaged = || "The file may be damaged, or this format is not supported.".to_string();
    if !path.is_file() {
        return Err("The file no longer exists.".into());
    }
    if e == "svg" || e == "svgz" {
        return svg(path).ok_or_else(damaged);
    }
    // An animation hands over its first picture here; the player reads the rest as it goes.
    if let Some(mut a) = frames(path) {
        if let Some(mut first) = a.frames.next() {
            if a.frames.next().is_none() {
                first.delay = 0;
            }
            return Ok(Image { w: a.w, h: a.h, frames: vec![first] });
        }
    }
    let result = wic
        .CreateDecoderFromFilename(&wide(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
        .and_then(|dec| if dec.GetContainerFormat()? == GUID_ContainerFormatGif { gif(wic, &dec, u32::MAX) } else { wic_still(wic, &dec, path) });
    match result {
        Ok(img) => Ok(img),
        Err(err) => rust_decoder(path).or_else(|| match e.as_str() {
            "ico" => ico_png(path),
            "jxl" => jxl(path),
            _ => None,
        }).ok_or_else(|| {
            if err.code() == WINCODEC_ERR_COMPONENTNOTFOUND && matches!(e.as_str(), "heic" | "heif" | "avif" | "webp" | "dng" | "cr2" | "cr3" | "nef" | "arw") {
                format!("Windows needs an extension to open .{e} files. Search the Microsoft Store for it.")
            } else {
                damaged()
            }
        }),
    }
}

/// Asks Windows for a thumbnail first: instant when it has one, and it covers video, HEIC and
/// RAW too. A thumbnail made for Negah is not added to Windows' thumbnail cache.
pub unsafe fn thumbnail(wic: &IWICImagingFactory, path: &Path, side: i32) -> Option<(Vec<u8>, u32, u32)> {
    let shell = || -> Result<(Vec<u8>, u32, u32)> {
        let item: IShellItem = SHCreateItemFromParsingName(&wide(path), None)?;
        let cache: IThumbnailCache = CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER)?;
        let mut shared = None;
        cache.GetThumbnail(&item, side as u32, WTS_EXTRACTDONOTCACHE, Some(&mut shared), None, None)?;
        let shared: ISharedBitmap = shared.ok_or_else(|| Error::from(E_FAIL))?;
        // The bitmap belongs to `shared`, which frees it.
        let bmp = wic.CreateBitmapFromHBITMAP(shared.GetSharedBitmap()?, HPALETTE::default(), WICBitmapUsePremultipliedAlpha)?;
        let (mut px, w, h) = to_pbgra(wic, &bmp.cast()?)?;
        if px.chunks_exact(4).all(|p| p[3] == 0) {
            px.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        }
        Ok((px, w, h))
    };
    if let Ok(t) = shell() {
        return Some(t);
    }
    let img = match (!is_video(path)).then(|| decode(wic, path)) {
        Some(Ok(img)) => img,
        // A video, or one under another name. Windows has no picture for many of them.
        _ if is_video(path) || crate::probe::sniff(path).is_some() => {
            return crate::video::picture(wic, path, side as u32).map(|s| (s.px, s.w, s.h));
        }
        _ => return None,
    };
    let first = &img.frames[0];
    let bmp = wic.CreateBitmapFromMemory(img.w, img.h, &GUID_WICPixelFormat32bppPBGRA, img.w * 4, &first.px).ok()?;
    let s = (side as f32 / img.w.max(img.h) as f32).min(1.0);
    let scaler = wic.CreateBitmapScaler().ok()?;
    scaler.Initialize(&bmp, ((img.w as f32 * s) as u32).max(1), ((img.h as f32 * s) as u32).max(1), WICBitmapInterpolationModeFant).ok()?;
    to_pbgra(wic, &scaler.cast().ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("negah-{name}-{stamp}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn gif_of(path: &Path, frames: u32, delay_ms: u32) {
        use image::{codecs::gif::GifEncoder, Delay};
        let mut e = GifEncoder::new(std::fs::File::create(path).unwrap());
        for i in 0..frames {
            let px = image::RgbaImage::from_pixel(16, 16, image::Rgba([(i % 251) as u8, 40, 90, 255]));
            e.encode_frame(image::Frame::from_parts(px, 0, 0, Delay::from_numer_denom_ms(delay_ms, 1))).unwrap();
        }
    }

    #[test]
    fn every_frame_of_a_long_gif_plays() {
        let dir = scratch("gif");
        let path = dir.join("long.gif");
        gif_of(&path, 700, 40);
        let a = frames(&path).unwrap();
        let delays: Vec<u32> = a.frames.map(|f| f.delay).collect();
        assert_eq!(delays.len(), 700);
        assert!(delays.iter().all(|&d| d == 40));
        let wic = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok(); wic_factory().unwrap() };
        assert!(unsafe { decode(&wic, &path) }.unwrap().animated());
        // A download's name does not matter, and one picture is not an animation.
        let renamed = dir.join("renamed.png");
        std::fs::copy(&path, &renamed).unwrap();
        assert_eq!(frames(&renamed).unwrap().frames.count(), 700);
        gif_of(&path, 1, 40);
        assert!(!unsafe { decode(&wic, &path) }.unwrap().animated());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// NEGAH_ANIM names a file: how many frames it has and how fast they are read.
    #[test]
    #[ignore]
    fn animation_speed() {
        let path = std::path::PathBuf::from(std::env::var_os("NEGAH_ANIM").unwrap());
        let a = frames(&path).unwrap();
        let (t, mut n, mut screen) = (std::time::Instant::now(), 0u32, 0u64);
        for f in a.frames {
            n += 1;
            screen += f.delay as u64;
        }
        println!("{}x{} frames={n} on screen {screen} ms, decoded in {} ms", a.w, a.h, t.elapsed().as_millis());
    }

    /// NEGAH_THUMBS names a folder of videos: each should give the filmstrip a picture.
    #[test]
    #[ignore]
    fn folder_thumbnails() {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok();
            let wic = wic_factory().unwrap();
            let dir = std::env::var_os("NEGAH_THUMBS").unwrap();
            let (mut total, mut none, mut slowest) = (0, Vec::new(), 0);
            for p in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_file()) {
                total += 1;
                let t = std::time::Instant::now();
                if thumbnail(&wic, &p, 160).is_none() {
                    none.push(p.file_name().unwrap().to_string_lossy().into_owned());
                }
                slowest = slowest.max(t.elapsed().as_millis());
            }
            println!("files={total} without_picture={} slowest={slowest} ms {none:?}", none.len());
        }
    }

    #[test]
    fn svg_cannot_read_other_files() {
        use resvg::usvg;
        let dir = scratch("svg");
        let private = dir.join("private.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255])).save(&private).unwrap();
        for href in ["private.png".to_string(), private.display().to_string()] {
            let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><image href="{href}" width="8" height="8"/></svg>"#);
            std::fs::write(dir.join("a.svg"), &text).unwrap();
            // The library's own defaults do read the file, which is what has to be stopped.
            let open = usvg::Options { resources_dir: Some(dir.clone()), ..Default::default() };
            assert!(usvg::Tree::from_data(text.as_bytes(), &open).unwrap().root().has_children());
            let img = svg(&dir.join("a.svg")).unwrap();
            assert!(img.frames[0].px.iter().all(|&b| b == 0), "the SVG pulled in {href}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn svg_has_a_thumbnail() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let wic = wic_factory().unwrap();
            let dir = scratch("svgthumb");
            let path = dir.join("vector.svg");
            std::fs::write(&path, r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200"><rect width="320" height="200" fill="#256"/></svg>"##).unwrap();
            let (px, w, h) = thumbnail(&wic, &path, 160).expect("no thumbnail for an SVG");
            assert!(px.chunks_exact(4).any(|p| p[3] != 0), "blank {w}x{h} thumbnail for an SVG");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    unsafe fn cached(path: &Path, flags: WTS_FLAGS) -> bool {
        let item: IShellItem = SHCreateItemFromParsingName(&wide(path), None).unwrap();
        let cache: IThumbnailCache = CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER).unwrap();
        let mut shared = None;
        cache.GetThumbnail(&item, 160, flags, Some(&mut shared), None, None).is_ok()
    }

    #[test]
    fn thumbnails_are_not_added_to_the_windows_cache() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let wic = wic_factory().unwrap();
            let dir = scratch("thumb");
            let path = dir.join("picture.png");
            image::RgbaImage::from_pixel(640, 480, image::Rgba([0, 128, 255, 255])).save(&path).unwrap();
            assert!(thumbnail(&wic, &path, 160).is_some());
            assert!(!cached(&path, WTS_INCACHEONLY), "Negah left a thumbnail in the Windows cache");
            // Proof that the check can tell: an ordinary request does leave one.
            assert!(cached(&path, WTS_EXTRACT));
            assert!(cached(&path, WTS_INCACHEONLY));
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
