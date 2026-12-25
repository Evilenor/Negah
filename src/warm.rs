//! Keeps the audio output awake while a video is one step away. Opening it from cold
//! costs Windows hundreds of milliseconds, which would otherwise delay every video.
use std::{
    sync::mpsc::{channel, RecvTimeoutError, Sender},
    time::Duration,
};
use windows::Win32::{Media::Audio::*, System::Com::*};

/// An open stream keeps the PC from sleeping, so it is let go after this long unused.
const HOLD: Duration = Duration::from_secs(60);

pub struct Warm(Sender<bool>);

impl Warm {
    pub fn new() -> Self {
        let (tx, rx) = channel::<bool>();
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut held: Option<IAudioClient> = None;
            loop {
                let next = match held {
                    Some(_) => rx.recv_timeout(HOLD),
                    None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match next {
                    Ok(true) if held.is_none() => held = open().ok(),
                    Ok(true) => {}
                    Ok(false) | Err(RecvTimeoutError::Timeout) => held = None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Warm(tx)
    }

    /// `true` opens the output or extends the hold; `false` lets go at once.
    pub fn set(&self, on: bool) {
        let _ = self.0.send(on);
    }
}

/// A shared-mode stream that is started and never fed: it plays silence.
unsafe fn open() -> windows::core::Result<IAudioClient> {
    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let client: IAudioClient = devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
    let format = client.GetMixFormat()?;
    let ready = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, format, None);
    CoTaskMemFree(Some(format as *const _));
    ready?;
    client.Start()?;
    Ok(client)
}
