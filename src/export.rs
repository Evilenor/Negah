//! Writing pictures. Save, Resize and the clipboard share one encoder, so the size the
//! resize dialog promises is the size that lands on disk.
use crate::decode::{Frame, Image};
use image::{codecs::jpeg::JpegEncoder, imageops, ImageBuffer, ImageFormat, Rgba, RgbImage, RgbaImage};
use std::{
    io::Cursor,
    path::{Path, PathBuf},
};

/// JPEG quality for a plain "Save as"; the resize dialog has its own slider.
pub const SAVE_QUALITY: u8 = 95;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Jpeg,
    Png,
    Webp,
    Bmp,
    Tiff,
}

pub const FORMATS: [Format; 5] = [Format::Jpeg, Format::Png, Format::Webp, Format::Bmp, Format::Tiff];

impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Format::Jpeg => "jpg",
            Format::Png => "png",
            Format::Webp => "webp",
            Format::Bmp => "bmp",
            Format::Tiff => "tif",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::Jpeg => "JPEG",
            Format::Png => "PNG",
            Format::Webp => "WebP (lossless)",
            Format::Bmp => "BMP",
            Format::Tiff => "TIFF",
        }
    }

    pub fn of(ext: &str) -> Option<Format> {
        match ext.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => Some(Format::Jpeg),
            "png" => Some(Format::Png),
            "webp" => Some(Format::Webp),
            "bmp" | "dib" => Some(Format::Bmp),
            "tif" | "tiff" => Some(Format::Tiff),
            _ => None,
        }
    }

    fn codec(self) -> ImageFormat {
        match self {
            Format::Jpeg => ImageFormat::Jpeg,
            Format::Png => ImageFormat::Png,
            Format::Webp => ImageFormat::WebP,
            Format::Bmp => ImageFormat::Bmp,
            Format::Tiff => ImageFormat::Tiff,
        }
    }
}

/// True when two extensions name the same kind of file.
pub fn same_kind(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || Format::of(a).is_some_and(|f| Format::of(b) == Some(f))
}

/// Negah's premultiplied BGRA laid over white, for places without transparency.
pub fn on_white(px: &[u8]) -> Vec<u8> {
    px.chunks_exact(4)
        .flat_map(|p| {
            let w = 255 - p[3];
            [p[0].saturating_add(w), p[1].saturating_add(w), p[2].saturating_add(w), 255]
        })
        .collect()
}

pub fn is_opaque(px: &[u8]) -> bool {
    px.chunks_exact(4).all(|p| p[3] == 255)
}

/// The first frame as a file of the given kind. `quality` matters to JPEG only.
pub fn encode(img: &Image, format: Format, quality: u8) -> Option<Vec<u8>> {
    let px = &img.frames.first()?.px;
    let mut out = Cursor::new(Vec::new());
    if format == Format::Jpeg || is_opaque(px) {
        let rgb: Vec<u8> = px
            .chunks_exact(4)
            .flat_map(|p| {
                let w = 255 - p[3];
                [p[2].saturating_add(w), p[1].saturating_add(w), p[0].saturating_add(w)]
            })
            .collect();
        let rgb = RgbImage::from_raw(img.w, img.h, rgb)?;
        match format {
            Format::Jpeg => JpegEncoder::new_with_quality(&mut out, quality).encode_image(&rgb).ok()?,
            _ => rgb.write_to(&mut out, format.codec()).ok()?,
        }
    } else {
        let mut rgba = Vec::with_capacity(px.len());
        for p in px.chunks_exact(4) {
            let a = p[3] as u32;
            let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a / 2) / a).min(255) as u8 };
            rgba.extend_from_slice(&[un(p[2]), un(p[1]), un(p[0]), p[3]]);
        }
        RgbaImage::from_raw(img.w, img.h, rgba)?.write_to(&mut out, format.codec()).ok()?;
    }
    Some(out.into_inner())
}

/// High quality (Lanczos) resampling; premultiplied pixels keep edges clean.
pub fn scale(img: &Image, w: u32, h: u32) -> Option<Image> {
    let px = &img.frames.first()?.px;
    let px = if (w, h) == (img.w, img.h) {
        px.clone()
    } else {
        let view = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(img.w, img.h, px.as_slice())?;
        imageops::resize(&view, w, h, imageops::FilterType::Lanczos3).into_raw()
    };
    Some(Image { w, h, frames: vec![Frame { px, delay: 0 }] })
}

/// Written next to the target and renamed, so a half-written file never replaces a good one.
fn replace(out: &Path, write: impl FnOnce(&Path) -> std::io::Result<()>) -> bool {
    let mut tmp = out.as_os_str().to_owned();
    tmp.push(".negah-tmp");
    let tmp = PathBuf::from(tmp);
    let ok = write(&tmp).is_ok() && std::fs::rename(&tmp, out).is_ok();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
    }
    ok
}

pub fn write_file(out: &Path, bytes: &[u8]) -> bool {
    replace(out, |tmp| std::fs::write(tmp, bytes))
}

/// An untouched picture is saved as the very same bytes: nothing re-encoded or lost.
pub fn copy_file(from: &Path, out: &Path) -> bool {
    replace(out, |tmp| std::fs::copy(from, tmp).map(|_| ()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(px: [u8; 4]) -> Image {
        Image { w: 8, h: 4, frames: vec![Frame { px: px.repeat(32), delay: 0 }] }
    }

    #[test]
    fn transparency_turns_white_in_jpeg_and_stays_in_png() {
        let clear = picture([0, 0, 0, 0]);
        let jpg = image::load_from_memory(&encode(&clear, Format::Jpeg, 95).unwrap()).unwrap().to_rgb8();
        assert!(jpg.get_pixel(3, 2).0.iter().all(|&c| c > 250));
        let png = image::load_from_memory(&encode(&clear, Format::Png, 0).unwrap()).unwrap().to_rgba8();
        assert_eq!(png.get_pixel(3, 2).0[3], 0);
    }

    #[test]
    fn every_format_writes_and_keeps_size_and_colour() {
        // Premultiplied BGRA: a solid orange.
        let img = picture([0, 128, 255, 255]);
        for format in FORMATS {
            let back = image::load_from_memory(&encode(&img, format, 95).unwrap()).unwrap().to_rgb8();
            assert_eq!(back.dimensions(), (8, 4), "{format:?}");
            let p = back.get_pixel(4, 2).0;
            assert!(p[0] > 250 && p[1].abs_diff(128) < 4 && p[2] < 4, "{format:?} {p:?}");
        }
    }

    #[test]
    fn scaling_and_copying() {
        let img = scale(&picture([10, 20, 30, 255]), 4, 2).unwrap();
        assert_eq!((img.w, img.h, img.frames[0].px.len()), (4, 2, 32));
        assert!(same_kind("JPG", "jpeg") && same_kind("gif", "GIF") && !same_kind("png", "jpg"));
        let dir = std::env::temp_dir().join(format!("negah-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.bin");
        assert!(write_file(&file, b"original"));
        // Saving a file onto itself must not empty it.
        assert!(copy_file(&file, &file));
        assert_eq!(std::fs::read(&file).unwrap(), b"original");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
