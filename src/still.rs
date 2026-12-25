//! One picture out of a video, for the filmstrip, the first look and Explorer. Windows'
//! decoders are tried first; what they cannot read goes to FFmpeg, in a weaker process.
use crate::{media, reorder, sandbox};
use std::{
    io::{Read, Write},
    path::Path,
};
use windows::{
    core::*,
    Win32::{Graphics::Imaging::*, Media::MediaFoundation::*},
};

fn light(px: &[u8]) -> u64 {
    let (mut sum, mut n) = (0u64, 0u64);
    for p in px.chunks_exact(4).step_by(37) {
        sum += p[1] as u64;
        n += 1;
    }
    sum / n.max(1)
}

/// A picture from a tenth of the way in, past the black frames and studio logos.
pub unsafe fn from_windows(bytes: &IMFByteStream, wic: &IWICImagingFactory, side: u32) -> Option<media::Still> {
    let (reader, turn) = media::reader(bytes)?;
    let length = reader
        .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
        .ok()
        .and_then(|v| u64::try_from(&v).ok())
        .unwrap_or(0);
    let mut best: Option<(u64, media::Still)> = None;
    for percent in [10, 30, 55] {
        if length > 0 {
            let _ = reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from((length / 100 * percent) as i64));
        }
        let Some(still) = media::still(&reader, turn, wic, side) else { break };
        let bright = light(&still.px);
        if best.as_ref().map_or(true, |b| bright > b.0) {
            best = Some((bright, still));
        }
        if bright > 40 || length == 0 {
            break;
        }
    }
    best.map(|(_, s)| s)
}

/// (BGRA, width, height). `read_at` fills the buffer from that place in the file, so FFmpeg
/// is fed through a pipe and never learns a path. `home` is where Negah is installed.
pub fn from_ffmpeg(len: u64, mut read_at: impl FnMut(u64, &mut [u8]) -> bool, home: &Path, side: u32) -> Option<(Vec<u8>, u32, u32)> {
    let mut head = vec![0u8; len.min(4096) as usize];
    if !read_at(0, &mut head) {
        return None;
    }
    let format = media::demuxer(&head)?;
    let exe = media::ffmpeg(home)?;
    let pieces = if format == "mov" { reorder::index_first(len, &mut read_at) } else { vec![reorder::Piece::Copy(0, len)] };
    let filter = format!(
        "select=not(mod(n\\,8)),thumbnail=n=12,scale=w=iw*sar:h=ih,setsar=1,\
         scale=w=min({side}\\,iw):h=min({side}\\,ih):force_original_aspect_ratio=decrease"
    );
    let args = [
        "-hide_banner", "-loglevel", "quiet", "-threads", "4", "-protocol_whitelist", "pipe",
        "-f", format, "-i", "pipe:0", "-map", "0:V:0", "-vf", &filter, "-frames:v", "1",
        "-f", "image2pipe", "-c:v", "bmp", "-pix_fmt", "bgr24", "pipe:1",
    ];
    let mut child = sandbox::spawn(&exe, &args, sandbox::Input::Feed, false, 1 << 30)?;
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    let picture = std::thread::scope(|scope| {
        let child = &child;
        // No file may keep anyone waiting.
        scope.spawn(move || {
            if !child.wait(12_000) {
                child.kill();
            }
        });
        let reader = scope.spawn(move || {
            let mut out = Vec::new();
            let _ = stdout.take(64 << 20).read_to_end(&mut out);
            out
        });
        // The file is read on this thread, as COM streams require. A write fails once
        // FFmpeg has its picture and closes the pipe.
        let mut chunk = vec![0u8; 1 << 18];
        'send: for piece in &pieces {
            match piece {
                reorder::Piece::Bytes(b) => {
                    if stdin.write_all(b).is_err() {
                        break;
                    }
                }
                &reorder::Piece::Copy(mut at, mut left) => {
                    while left > 0 {
                        let n = left.min(chunk.len() as u64) as usize;
                        if !read_at(at, &mut chunk[..n]) || stdin.write_all(&chunk[..n]).is_err() {
                            break 'send;
                        }
                        at += n as u64;
                        left -= n as u64;
                    }
                }
            }
        }
        drop(stdin);
        reader.join().unwrap_or_default()
    });
    reorder::bmp(&picture)
}
