use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use tokio::sync::broadcast;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioState {
    pub volume: u8,
    pub muted: bool,
}

enum AudioCmd {
    SetVolume(u8),
    ToggleMute,
    SetMute(bool),
    Shutdown,
}

#[derive(Clone)]
pub struct AudioController {
    tx: mpsc::Sender<AudioCmd>,
    state: Arc<Mutex<AudioState>>,
}

impl AudioController {
    pub fn new(ws_clients: Arc<AtomicUsize>, ws_tx: broadcast::Sender<String>) -> Self {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let state = Arc::new(Mutex::new(AudioState {
            volume: 50,
            muted: false,
        }));
        let state_bg = Arc::clone(&state);

        thread::Builder::new()
            .name("wormhole-audio".into())
            .spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let mut endpoint = get_endpoint();
                let mut last = AudioState {
                    volume: 50,
                    muted: false,
                };

                if let Some(ref ep) = endpoint {
                    if let Some(s) = read_state(ep) {
                        last = s;
                        if let Ok(mut g) = state_bg.lock() {
                            *g = s;
                        }
                    }
                }

                loop {
                    let wait = if ws_clients.load(Ordering::Relaxed) > 0 {
                        Duration::from_millis(350)
                    } else {
                        Duration::from_millis(1200)
                    };

                    match rx.recv_timeout(wait) {
                        Ok(AudioCmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Ok(cmd) => {
                            if endpoint.is_none() {
                                endpoint = get_endpoint();
                            }
                            if let Some(ref ep) = endpoint {
                                let ok = apply_cmd(ep, cmd);
                                if !ok {
                                    endpoint = get_endpoint();
                                    if let Some(ref ep2) = endpoint {
                                        let _ = apply_cmd(ep2, cmd);
                                    }
                                }
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }

                    // Drain any queued volume commands so rapid slider drags coalesce smoothly
                    while let Ok(cmd) = rx.try_recv() {
                        match cmd {
                            AudioCmd::Shutdown => {
                                CoUninitialize();
                                return;
                            }
                            other => {
                                if let Some(ref ep) = endpoint {
                                    if !apply_cmd(ep, other) {
                                        endpoint = get_endpoint();
                                        if let Some(ref ep2) = endpoint {
                                            let _ = apply_cmd(ep2, other);
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if endpoint.is_none() {
                        endpoint = get_endpoint();
                    }
                    if let Some(ref ep) = endpoint {
                        match read_state(ep) {
                            Some(cur) if cur != last => {
                                last = cur;
                                if let Ok(mut g) = state_bg.lock() {
                                    *g = cur;
                                }
                                let msg = format!(
                                    "{{\"t\":\"vol\",\"v\":{},\"m\":{}}}",
                                    cur.volume, cur.muted
                                );
                                let _ = ws_tx.send(msg);
                            }
                            None => {
                                endpoint = None;
                            }
                            _ => {}
                        }
                    }
                }

                CoUninitialize();
            })
            .expect("failed to spawn audio thread");

        Self { tx, state }
    }

    pub fn current(&self) -> AudioState {
        self.state
            .lock()
            .map(|g| *g)
            .unwrap_or(AudioState {
                volume: 50,
                muted: false,
            })
    }

    pub fn set_volume(&self, volume: u8) {
        let clamped = volume.min(100);
        let _ = self.tx.send(AudioCmd::SetVolume(clamped));
    }

    pub fn toggle_mute(&self) {
        let _ = self.tx.send(AudioCmd::ToggleMute);
    }

    #[allow(dead_code)]
    pub fn set_mute(&self, muted: bool) {
        let _ = self.tx.send(AudioCmd::SetMute(muted));
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(AudioCmd::Shutdown);
    }
}

unsafe fn get_endpoint() -> Option<IAudioEndpointVolume> {
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
    let device = enumerator
        .GetDefaultAudioEndpoint(eRender, eConsole)
        .ok()?;
    device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
}

unsafe fn read_state(ep: &IAudioEndpointVolume) -> Option<AudioState> {
    let scalar = ep.GetMasterVolumeLevelScalar().ok()?;
    let muted = ep.GetMute().ok()?.as_bool();
    let volume = (scalar.clamp(0.0, 1.0) * 100.0).round() as u8;
    Some(AudioState { volume, muted })
}

unsafe fn apply_cmd(ep: &IAudioEndpointVolume, cmd: AudioCmd) -> bool {
    match cmd {
        AudioCmd::SetVolume(v) => {
            let scalar = (v.min(100) as f32) / 100.0;
            ep.SetMasterVolumeLevelScalar(scalar, std::ptr::null())
                .is_ok()
        }
        AudioCmd::ToggleMute => {
            if let Ok(cur) = ep.GetMute() {
                ep.SetMute(!cur.as_bool(), std::ptr::null()).is_ok()
            } else {
                false
            }
        }
        AudioCmd::SetMute(m) => ep.SetMute(m, std::ptr::null()).is_ok(),
        AudioCmd::Shutdown => true,
    }
}

impl Copy for AudioCmd {}
impl Clone for AudioCmd {
    fn clone(&self) -> Self {
        *self
    }
}
