# Contributing

Issues and pull requests are welcome.

## Build and test
```powershell
cargo build --release
cargo test --release
# Command-line test modes (never ship this build):
cargo build --release --features testhooks
```

## Layout
| Path | Contents |
|---|---|
| `src/app.rs` | State and commands |
| `src/draw.rs`, `src/chrome.rs` | Direct2D interface |
| `src/decode.rs`, `src/loader.rs` | Image decoding and prefetch |
| `src/video.rs`, `src/stream.rs`, `src/anim.rs` | Media Foundation, FFmpeg and frame-by-frame players |
| `src/sandbox.rs`, `src/guard.rs`, `src/privacy.rs` | Hardening and privacy mode |
| `src/update.rs` | The update check, the only request that goes online |
| `thumbs/` | Explorer video previews |
| `tools/` | Icon, sample, artwork and screenshot generators |

## Rules
- No telemetry or logging of what the user opens. The only request is the update check, sent only on a click.
- A command that takes a file, picture or name out of the app must be covered by `privacy::blocks` and its test.
- Say in the pull request what you tested and what you did not.
