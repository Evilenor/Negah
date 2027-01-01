> [!IMPORTANT]
> **2 January 2027:** War started in Iran today. If we don’t publish new updates, please know that my internet has most likely been cut off, or I don’t have access to the internet. The project has not been abandoned.

<div align="center">

<img src="assets/negah.png" width="112" alt="Negah app icon">

# Negah · نگاه

**The private, instant replacement for Windows Photos, written in pure Rust.**<br>
A photo and video viewer for Windows 11 with a real editor built in: one-click Enhance, object removal and more.<br>
No telemetry, no list of the files you open, online only when you ask.

[![Release](https://img.shields.io/github/v/release/Evilenor/Negah?style=flat-square&color=000)](https://github.com/Evilenor/Negah/releases/latest)
![Windows 11](https://img.shields.io/badge/Windows-11%20x64-000?style=flat-square)
![Written in Rust](https://img.shields.io/badge/written%20in-Rust-000?style=flat-square&logo=rust)
[![License: MIT](https://img.shields.io/badge/license-MIT-000?style=flat-square)](LICENSE)
[![Downloads](https://img.shields.io/github/downloads/Evilenor/Negah/total?style=flat-square&color=000)](https://github.com/Evilenor/Negah/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/Evilenor/Negah/build.yml?branch=main&style=flat-square&label=build)](https://github.com/Evilenor/Negah/actions/workflows/build.yml)
[![Donate](https://img.shields.io/badge/%E2%99%A5%20donate-keep%20it%20free-ff4d6d?style=flat-square)](https://the-evilenor.vercel.app/support)

**English** · [فارسی](README.fa.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md)

### [⬇ Download the latest release](https://github.com/Evilenor/Negah/releases/latest)

[♥ Support](https://the-evilenor.vercel.app/support) · [Website](https://the-evilenor.vercel.app/)

<img src="docs/media/demo.webp" width="900" alt="Negah browsing photos, zooming, applying filters and stepping through a GIF frame by frame">

</div>

## Why Negah

**Private by design.** Nothing about you or your files is sent anywhere. Negah goes online only when you check for updates or accept one, and `negah.exe` imports no networking library: Windows’ own is loaded at that click. It keeps no list of the files you opened, writes no crash dumps, and does not add its thumbnails to the Windows thumbnail cache. Resuming a video keeps only an encrypted fingerprint and a time, never a name, and one switch turns it off.

**Instant.** A native executable under 10 MB (about a 4 MB download) with no runtime to load. Neighbouring pictures are decoded ahead, so the arrow keys flip without waiting.

**Pure Rust.** The viewer and its Explorer preview handler are written entirely in Rust and drawn with Direct2D. No Electron, no web view, no .NET, no background service.

**Opens almost anything.** Common and modern image formats, camera RAW, vector SVG and dozens of video containers, in one window.

**Built for moving pictures.** Pause any GIF, APNG or animated WebP and walk it one frame at a time, forwards or backwards. Short silent videos get the same controls (needs FFmpeg).

**A real video player.** Subtitles from inside the file or beside it, in any language, in your own font, size and colour. Videos carry on where you stopped, and in full screen the arrow keys skip. Someone walking in? A hidden button waits in the top-right corner of full screen: move the pointer there, click, and everything is gone. The top-left corner of full screen holds the tools: settings, the subtitle look, open a file, fill the screen (Z), and pause and minimize (B).

**Consistent viewing.** Every file fits the window, small or huge. One key shows real pixels.

**A real editor, all local.** One-click Enhance, object removal, spot healing, light and colour controls, filters, crop, markup and resize, processed on your PC in pure Rust. [See the editor](#the-editor).

## The editor

Press **E** on any photo. Everything below is processed **on your PC, in pure Rust**: no cloud, no account, no upload. You see a live preview while you work, and saving renders the picture at full resolution.

### One-click Enhance

![A flat, hazy sunset before and after one click of Enhance](docs/media/enhance.webp)

A flat or hazy shot gets its depth back in one click. Enhance sets the black and white points, gently corrects colour casts, lifts midtones, adds local contrast and sharpness, and wakes up muted colours, while dark backgrounds stay dark. It is not an AI model, so it does not make up detail. **Undo** it, or hold **Compare** to see the original.

### Object removal and spot healing

![A balloon over a misty forest before and after Remove object](docs/media/remove.webp)

Paint over what you do not want and Negah rebuilds the area from its surroundings, using multi-scale PatchMatch (Barnes et al.) with coherent patch voting (Wexler et al.), written from scratch in Rust. For small blemishes, one click with **Spot heal** is enough. Strong regular patterns, such as striped reflections, can still leave a trace.

### And the rest of the toolbox

| Tool | What you get |
|---|---|
| **Light and colour** | Exposure, brightness, contrast, highlights, shadows, saturation, warmth, tint, vignette |
| **Filters** | Vivid, Warm, Cool, Soft, Mono, Noir, Sepia, with adjustable intensity |
| **Crop** | Free or fixed ratios, straighten up to 45°, rotate, flip |
| **Markup** | Pen and highlighter in six colours |
| **Resize and export** | Lanczos resampling; JPEG, PNG, lossless WebP, BMP or TIFF, with a file-size estimate |
| **Safety net** | Undo and redo, hold to compare, save as a new file |

More editing tools and refinements are coming in the next releases. Ideas are welcome in [Issues](https://github.com/Evilenor/Negah/issues).

## Screenshots

| Browse | Light theme |
|---|---|
| ![Photo view with filmstrip, dark theme](docs/media/main.webp) | ![Photo view with filmstrip, light theme](docs/media/light.webp) |
| **Filters** | **Crop and straighten** |
| ![Filter panel](docs/media/edit.webp) | ![Crop tool with aspect ratios](docs/media/crop.webp) |
| **File information** | **Maximum privacy** |
| ![Info panel](docs/media/info.webp) | ![Menu with sharing commands removed](docs/media/private.webp) |

<sub>All pictures shown are generated by [`tools/make_demo_art.py`](tools/make_demo_art.py); the screenshots come from the real program.</sub>

## Replace Windows Photos

1. Run `negah.exe`. The welcome page has **Set as default** (later: **⋯ → Settings → Set as default**). Negah also adds **Open with Negah** and **Open privately with Negah** to Explorer's right-click menu (select several files for one playlist); **Settings → Windows** chooses which of the two appear, on photos, videos or both, or removes them. In the standard Windows 11 menu they are under **Show more options**.
2. Windows shows its Default apps page for Negah: pick it for the picture and video types you want.

Negah covers the everyday jobs: viewing, zoom, slideshow, crop and straighten, adjustments and filters, markup, resize, print and copying the text in a picture. It does not have a photo library, cloud sync, AI generation tools or video trimming. Windows Photos stays installed, so you can switch back at any time.

## The name

**Negah** (Persian: **نگاه**, pronounced *neh-GAH*) means *a look* or *a gaze*: the act of seeing. A fitting name for something whose only job is to let you look.

## Install

1. Download `Negah-<version>-windows-x64.zip` from [Releases](https://github.com/Evilenor/Negah/releases/latest).
2. Unzip it into a folder you intend to keep, for example `%LOCALAPPDATA%\Programs\Negah`.
3. Run `negah.exe`. A welcome page lets you make it your default viewer and pick the look.

The app is portable; there is no installer. Video previews in File Explorer are a separate, optional button *(experimental; asks for administrator permission)*.

> [!NOTE]
> The programs are signed by The Evilenor and time-stamped. The certificate is self-signed, so Windows does not know the publisher and SmartScreen may still warn on first launch. Compare the download with `SHA256SUMS.txt` from the release (`Get-FileHash <file>`), then choose **More info → Run anyway**. To check who signed it, run `(Get-AuthenticodeSignature .\negah.exe).SignerCertificate.Thumbprint`: it should print `EB74387CDDAA66B1AD330F219F523C8F09ED5009`.

### FFmpeg (optional, recommended)

Windows cannot play everything. With FFmpeg installed, Negah also plays AC3/DTS audio, ProRes, DNxHR, FLV, 10-bit H.264 and more, and gives short silent clips frame-by-frame controls:

```powershell
winget install --id Gyan.FFmpeg -e
```

FFmpeg is not bundled. Negah runs it in a restricted process: low integrity, memory-capped, unable to start other programs, and fed through pipes only.

### Uninstall

**Settings → Uninstall** removes the file associations and registry entries; then delete the folder.

## Formats

| Kind | Extensions |
|---|---|
| Images | JPG, PNG, APNG, GIF, BMP, TIFF, WebP, SVG/SVGZ, ICO, JXL, TGA, QOI, PNM, HDR, EXR, farbfeld, JXR, DDS |
| Images via Windows codecs | HEIC/HEIF, AVIF (install the matching Microsoft Store extension if missing) |
| Camera RAW via Windows codecs | DNG, CR2, CR3, NEF, NRW, ARW, SRF, SR2, RAF, ORF, RW2, PEF, SRW |
| Video | MP4, MKV, WebM, MOV, AVI, WMV, M4V, 3GP, MPG, TS/M2TS, OGV, FLV, VOB, MXF, RM and more (some need FFmpeg) |
| Subtitles | SRT, WebVTT, ASS/SSA, SAMI, TTML, SBV, MicroDVD, MPL2, and picture subtitles (Blu-ray, DVD, DivX). From files, or from inside MKV, WebM, MP4, MOV, AVI and TS/M2TS, with DVB, teletext and CEA-608 closed captions. Not read yet: captions sent only as CEA-708, fragmented MP4, and tracks inside VOB/MPG, WMV, FLV, OGV and MXF |

## Keyboard

| Key | Action | Key | Action |
|---|---|---|---|
| ← → | Previous / next (step paused animations; skip in full-screen video) | Space, K | Play / pause |
| Wheel, + − | Zoom | , . | Previous / next frame |
| 0 / 1 | Fit to window / actual size | J / L | Back / forward (5 s, adjustable) |
| F, F11, Enter | Full screen | ↑ ↓, M | Volume, mute |
| E / C | Edit / crop (on a video, C is subtitles) | R / H | Rotate / flip |
| I / T | Info / filmstrip | F5 | Slideshow |
| F2 / Del | Rename / move to Recycle Bin | Ctrl+O / Ctrl+S | Open / save a copy |
| Ctrl+C / Ctrl+Shift+C | Copy / copy path | Ctrl+P | Print |
| F1 | About, updates, support | Esc | Close panel or window |
| PgUp / PgDn | Previous / next file | [ / ] | Subtitles earlier / later |

## Privacy and security

- **Nothing is sent.** No telemetry, accounts or cloud features. The update check runs only when you click it, asks GitHub where the newest release is, and is switched off under Maximum privacy. Details in [PRIVACY.md](PRIVACY.md#the-update-check).
- **Traceless.** No recent-files list, no log, no crash report. Settings live in `HKCU\Software\Negah`.
- **Maximum privacy mode.** One switch removes Print, Share, Copy, Set as wallpaper and similar commands, hides the window from screenshots and screen sharing, and strips location and camera data from saved copies.
- **Hardened.** DLLs load only from Windows or the app folder, SVG files cannot pull in other files, and FFmpeg runs sandboxed.

What no app can control: Windows' own traces (Prefetch, page file, Explorer history) and a camera pointed at your screen. Details in [PRIVACY.md](PRIVACY.md).

## Build from source

Needs Windows 11 and the [Rust toolchain](https://rustup.rs) with the MSVC build tools.

```powershell
git clone https://github.com/Evilenor/Negah.git
cd Negah
cargo build --release
cargo test --release
```

The result is `target\release\negah.exe`. See [CONTRIBUTING.md](CONTRIBUTING.md).

## FAQ

**Does Negah need the internet?** No. Everything works offline.

**How do updates work?** Open **⋯ → About Negah** (or press F1) and choose **Check for updates**. If there is a newer release, Negah asks first; **Update now** downloads it, verifies its signature and installs it, and one restart finishes. Nothing is downloaded without your yes.

**Is it a Windows Photos replacement?** Yes, for viewing and everyday editing. It can take over image and video types and adds *Edit with Negah* to the context menu. See [Replace Windows Photos](#replace-windows-photos).

**Is Enhance AI? Are my photos uploaded?** No to both. Enhance computes tone, colour and sharpness from your own pixels, on your PC; there is no model and no server.

**Is it free?** Yes. It is open source under the MIT licence, with no ads. [Support](#support-negah) is optional.

**Windows 10 or Linux?** Negah is built and tested on Windows 11 x64. Windows 10 is untested; Linux is not supported.

**Which language is the interface?** English.

## Support Negah

Negah is free and open source, with no ads and nothing to unlock. If it is useful to you, you can support it in crypto or any currency you like at **[the-evilenor.vercel.app/support](https://the-evilenor.vercel.app/support)**, or click the heart in the title bar.

<div align="center">

<img src="docs/media/about.webp" width="640" alt="The About card with the update check and the support button">

</div>

## License

[MIT](LICENSE). Third-party components are listed in `THIRD-PARTY-LICENSES.txt` inside each release.

<div align="center">

If Negah is useful to you, a ⭐ helps others find it.

</div>
