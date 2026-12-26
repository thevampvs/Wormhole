use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tokio::sync::broadcast;
use windows::core::{GUID, HSTRING, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCommunications, eConsole, eMultimedia, eRender, ERole, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioState {
    pub volume: u8,
    pub muted: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct AppAudioSession {
    pub pid: u32,
    pub name: String,
    pub vol: u8,
    pub mute: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub active: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct MixerSnapshot {
    pub apps: Vec<AppAudioSession>,
    pub devices: Vec<AudioDeviceInfo>,
}

enum AudioCmd {
    SetVolume(u8),
    StepVolume(i16),
    ToggleMute,
    SetMute(bool),
    GetMixer(mpsc::Sender<MixerSnapshot>),
    SetAppVolume {
        pid: u32,
        vol: Option<u8>,
        mute: Option<bool>,
    },
    SetDefaultDevice(String),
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

                let mut running = true;
                while running {
                    let wait = if ws_clients.load(Ordering::Relaxed) > 0 {
                        Duration::from_millis(350)
                    } else {
                        Duration::from_millis(1200)
                    };

                    let mut cmds = Vec::new();
                    match rx.recv_timeout(wait) {
                        Ok(cmd) => cmds.push(cmd),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    while let Ok(cmd) = rx.try_recv() {
                        cmds.push(cmd);
                    }

                    for cmd in cmds {
                        match cmd {
                            AudioCmd::Shutdown => {
                                running = false;
                                break;
                            }
                            AudioCmd::GetMixer(reply) => {
                                let snap = read_mixer_snapshot();
                                let _ = reply.send(snap);
                            }
                            AudioCmd::SetAppVolume { pid, vol, mute } => {
                                set_app_session_audio(pid, vol, mute);
                            }
                            AudioCmd::SetDefaultDevice(id) => {
                                let _ = set_default_audio_endpoint(&id);
                                // Re-acquire master endpoint after switching output device
                                endpoint = get_endpoint();
                            }
                            other => {
                                if endpoint.is_none() {
                                    endpoint = get_endpoint();
                                }
                                if let Some(ref ep) = endpoint {
                                    if !apply_cmd(ep, &other) {
                                        endpoint = get_endpoint();
                                        if let Some(ref ep2) = endpoint {
                                            let _ = apply_cmd(ep2, &other);
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if !running {
                        break;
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
        self.state.lock().map(|g| *g).unwrap_or(AudioState {
            volume: 50,
            muted: false,
        })
    }

    pub fn set_volume(&self, volume: u8) {
        let clamped = volume.min(100);
        let _ = self.tx.send(AudioCmd::SetVolume(clamped));
    }

    pub fn step_volume(&self, delta: i16) {
        let _ = self.tx.send(AudioCmd::StepVolume(delta));
    }

    pub fn toggle_mute(&self) {
        let _ = self.tx.send(AudioCmd::ToggleMute);
    }

    #[allow(dead_code)]
    pub fn set_mute(&self, muted: bool) {
        let _ = self.tx.send(AudioCmd::SetMute(muted));
    }

    pub fn get_mixer(&self) -> MixerSnapshot {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self.tx.send(AudioCmd::GetMixer(reply_tx)).is_err() {
            return MixerSnapshot::default();
        }
        reply_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap_or_default()
    }

    pub fn set_app_volume(&self, pid: u32, vol: Option<u8>, mute: Option<bool>) {
        let _ = self.tx.send(AudioCmd::SetAppVolume {
            pid,
            vol: vol.map(|v| v.min(100)),
            mute,
        });
    }

    pub fn set_default_device(&self, id: String) {
        let _ = self.tx.send(AudioCmd::SetDefaultDevice(id));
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
    device
        .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
        .ok()
}

unsafe fn read_state(ep: &IAudioEndpointVolume) -> Option<AudioState> {
    let scalar = ep.GetMasterVolumeLevelScalar().ok()?;
    let muted = ep.GetMute().ok()?.as_bool();
    let volume = (scalar.clamp(0.0, 1.0) * 100.0).round() as u8;
    Some(AudioState { volume, muted })
}

unsafe fn apply_cmd(ep: &IAudioEndpointVolume, cmd: &AudioCmd) -> bool {
    match *cmd {
        AudioCmd::SetVolume(v) => {
            let scalar = (v.min(100) as f32) / 100.0;
            ep.SetMasterVolumeLevelScalar(scalar, std::ptr::null())
                .is_ok()
        }
        AudioCmd::StepVolume(delta) => {
            if let Ok(scalar) = ep.GetMasterVolumeLevelScalar() {
                let cur = (scalar.clamp(0.0, 1.0) * 100.0).round() as i16;
                let next = (cur + delta).clamp(0, 100) as f32 / 100.0;
                ep.SetMasterVolumeLevelScalar(next, std::ptr::null()).is_ok()
            } else {
                false
            }
        }
        AudioCmd::ToggleMute => {
            if let Ok(cur) = ep.GetMute() {
                ep.SetMute(!cur.as_bool(), std::ptr::null()).is_ok()
            } else {
                false
            }
        }
        AudioCmd::SetMute(m) => ep.SetMute(m, std::ptr::null()).is_ok(),
        _ => true,
    }
}

unsafe fn process_name_for_pid(pid: u32) -> String {
    let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
        return format!("PID {pid}");
    };
    let mut buf = [0u16; 260];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(
        handle,
        PROCESS_NAME_WIN32,
        PWSTR(buf.as_mut_ptr()),
        &mut len,
    )
    .is_ok();
    let _ = CloseHandle(handle);
    if !ok || len == 0 {
        return format!("PID {pid}");
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    let file = path.rsplit(['\\', '/']).next().unwrap_or(&path);
    file.strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(file)
        .to_string()
}

unsafe fn read_mixer_snapshot() -> MixerSnapshot {
    let mut apps_map: HashMap<u32, AppAudioSession> = HashMap::new();
    let mut devices = Vec::new();

    let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    else {
        return MixerSnapshot::default();
    };

    let active_id = enumerator
        .GetDefaultAudioEndpoint(eRender, eConsole)
        .ok()
        .and_then(|d| {
            let p = d.GetId().ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        })
        .unwrap_or_default();

    // Enumerate active output devices
    if let Ok(col) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
        let count = col.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(dev) = col.Item(i) else { continue };
            let Ok(id_ptr) = dev.GetId() else { continue };
            let id = id_ptr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id_ptr.0 as *const _));

            let mut name = String::from("Audio Device");
            if let Ok(store) = dev.OpenPropertyStore(STGM_READ) {
                if let Ok(mut pv) = store.GetValue(&PKEY_Device_FriendlyName) {
                    let s = pv.to_string();
                    if !s.is_empty() {
                        name = s;
                    }
                    let _ = PropVariantClear(&mut pv);
                }
            }
            if !id.is_empty() {
                devices.push(AudioDeviceInfo {
                    active: id == active_id,
                    id,
                    name,
                });
            }
        }
    }

    // Enumerate per-app audio sessions on default render device
    if let Ok(default_dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) {
        if let Ok(mgr) = default_dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) {
            if let Ok(sessions) = mgr.GetSessionEnumerator() {
                let count = sessions.GetCount().unwrap_or(0);
                for i in 0..count {
                    let Ok(ctrl) = sessions.GetSession(i) else {
                        continue;
                    };
                    let Ok(ctrl2): Result<IAudioSessionControl2, _> =
                        windows::core::Interface::cast(&ctrl)
                    else {
                        continue;
                    };
                    let pid = ctrl2.GetProcessId().unwrap_or(0);
                    if pid == 0 {
                        continue;
                    }
                    let Ok(simple): Result<ISimpleAudioVolume, _> =
                        windows::core::Interface::cast(&ctrl)
                    else {
                        continue;
                    };
                    let vol = (simple.GetMasterVolume().unwrap_or(1.0).clamp(0.0, 1.0) * 100.0)
                        .round() as u8;
                    let mute = simple.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                    apps_map.entry(pid).or_insert_with(|| AppAudioSession {
                        pid,
                        name: process_name_for_pid(pid),
                        vol,
                        mute,
                    });
                }
            }
        }
    }

    let mut apps: Vec<AppAudioSession> = apps_map.into_values().collect();
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

    MixerSnapshot { apps, devices }
}

unsafe fn set_app_session_audio(target_pid: u32, vol: Option<u8>, mute: Option<bool>) {
    let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    else {
        return;
    };
    let Ok(default_dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
        return;
    };
    let Ok(mgr) = default_dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
        return;
    };
    let Ok(sessions) = mgr.GetSessionEnumerator() else {
        return;
    };
    let count = sessions.GetCount().unwrap_or(0);
    for i in 0..count {
        let Ok(ctrl) = sessions.GetSession(i) else {
            continue;
        };
        let Ok(ctrl2): Result<IAudioSessionControl2, _> = windows::core::Interface::cast(&ctrl)
        else {
            continue;
        };
        if ctrl2.GetProcessId().unwrap_or(0) != target_pid {
            continue;
        }
        let Ok(simple): Result<ISimpleAudioVolume, _> = windows::core::Interface::cast(&ctrl) else {
            continue;
        };
        if let Some(v) = vol {
            let _ = simple.SetMasterVolume((v.min(100) as f32) / 100.0, std::ptr::null());
        }
        if let Some(m) = mute {
            let _ = simple.SetMute(m, std::ptr::null());
        }
    }
}

// Undocumented Windows COM interface IPolicyConfig to switch default audio output device.
const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

#[repr(C)]
struct IPolicyConfigVtbl {
    base: windows::core::IUnknown_Vtbl,
    get_mix_format: *const std::ffi::c_void,
    get_device_format: *const std::ffi::c_void,
    reset_device_format: *const std::ffi::c_void,
    set_device_format: *const std::ffi::c_void,
    get_processing_period: *const std::ffi::c_void,
    set_processing_period: *const std::ffi::c_void,
    get_share_mode: *const std::ffi::c_void,
    set_share_mode: *const std::ffi::c_void,
    get_property_value: *const std::ffi::c_void,
    set_property_value: *const std::ffi::c_void,
    set_default_endpoint:
        unsafe extern "system" fn(this: *mut std::ffi::c_void, device_id: PCWSTR, role: ERole) -> HRESULT,
}

unsafe fn set_default_audio_endpoint(device_id: &str) -> Result<(), String> {
    let unk: windows::core::IUnknown =
        CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL)
            .map_err(|_| "IPolicyConfig unavailable".to_string())?;
    let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
    let hr = windows::core::Interface::query(&unk, &IID_IPOLICY_CONFIG, &mut raw);
    if hr.is_err() || raw.is_null() {
        return Err("IPolicyConfig query failed".into());
    }

    let vtbl_ptr = *(raw as *const *const IPolicyConfigVtbl);
    let set_fn = (*vtbl_ptr).set_default_endpoint;
    let wide = HSTRING::from(device_id);
    for role in [eConsole, eMultimedia, eCommunications] {
        let _ = set_fn(raw, PCWSTR(wide.as_ptr()), role);
    }

    let release_fn = (*vtbl_ptr).base.Release;
    release_fn(raw);
    Ok(())
}
