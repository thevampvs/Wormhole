use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tokio::sync::broadcast;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

const MAX_COVER_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub status: String,
    pub cover: u64,
}

impl Default for MediaInfo {
    fn default() -> Self {
        Self {
            title: String::new(),
            artist: String::new(),
            status: "stopped".into(),
            cover: 0,
        }
    }
}

#[derive(Clone)]
pub struct CoverData {
    pub bytes: Vec<u8>,
    pub content_type: String,
    #[allow(dead_code)]
    pub id: u64,
}

#[derive(Clone)]
pub struct MediaController {
    state: Arc<RwLock<MediaInfo>>,
    cover: Arc<RwLock<Option<CoverData>>>,
    stop: Arc<AtomicBool>,
}

impl MediaController {
    pub fn new(ws_clients: Arc<AtomicUsize>, ws_tx: broadcast::Sender<String>) -> Self {
        let state = Arc::new(RwLock::new(MediaInfo::default()));
        let cover = Arc::new(RwLock::new(None));
        let stop = Arc::new(AtomicBool::new(false));

        let state_bg = Arc::clone(&state);
        let cover_bg = Arc::clone(&cover);
        let stop_bg = Arc::clone(&stop);

        thread::Builder::new()
            .name("wormhole-media".into())
            .spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

                let mut manager: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
                let mut last_info = MediaInfo::default();
                let mut last_track_key = (String::new(), String::new());
                let mut next_cover_id: u64 = 1;

                while !stop_bg.load(Ordering::Relaxed) {
                    if manager.is_none() {
                        manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                            .ok()
                            .and_then(|op| op.get().ok());
                    }

                    let mut current_info = MediaInfo::default();
                    let mut fetched_cover: Option<Option<CoverData>> = None;

                    if let Some(ref mgr) = manager {
                        match mgr.GetCurrentSession() {
                            Ok(session) => {
                                let status = session
                                    .GetPlaybackInfo()
                                    .and_then(|p| p.PlaybackStatus())
                                    .map(|s| match s {
                                        GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing => "playing",
                                        GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused => "paused",
                                        _ => "stopped",
                                    })
                                    .unwrap_or("stopped");

                                if let Ok(props_op) = session.TryGetMediaPropertiesAsync() {
                                    if let Ok(props) = props_op.get() {
                                        let title = props
                                            .Title()
                                            .map(|h| h.to_string_lossy())
                                            .unwrap_or_default();
                                        let artist = props
                                            .Artist()
                                            .map(|h| h.to_string_lossy())
                                            .unwrap_or_default();

                                        let track_key = (title.clone(), artist.clone());
                                        let is_same_track = track_key == last_track_key;

                                        let cover_id = if !is_same_track
                                            || (last_info.cover == 0 && !title.is_empty())
                                        {
                                            let data = read_thumbnail(&props, next_cover_id);
                                            if let Some(ref cd) = data {
                                                let id = cd.id;
                                                next_cover_id = next_cover_id.wrapping_add(1).max(1);
                                                fetched_cover = Some(data);
                                                id
                                            } else {
                                                fetched_cover = Some(None);
                                                0
                                            }
                                        } else {
                                            last_info.cover
                                        };

                                        last_track_key = track_key;
                                        current_info = MediaInfo {
                                            title,
                                            artist,
                                            status: status.into(),
                                            cover: cover_id,
                                        };
                                    }
                                }
                            }
                            Err(_) => {
                                if last_info.cover != 0 {
                                    fetched_cover = Some(None);
                                }
                                last_track_key = (String::new(), String::new());
                            }
                        }
                    }

                    if let Some(new_cover) = fetched_cover {
                        if let Ok(mut g) = cover_bg.write() {
                            *g = new_cover;
                        }
                    }

                    if current_info != last_info {
                        last_info = current_info.clone();
                        if let Ok(mut g) = state_bg.write() {
                            *g = current_info.clone();
                        }
                        if ws_clients.load(Ordering::Relaxed) > 0 {
                            let msg = serde_json::json!({
                                "t": "media",
                                "title": current_info.title,
                                "artist": current_info.artist,
                                "status": current_info.status,
                                "cover": current_info.cover,
                            })
                            .to_string();
                            let _ = ws_tx.send(msg);
                        }
                    }

                    let sleep_ms = if ws_clients.load(Ordering::Relaxed) > 0 {
                        500
                    } else {
                        2000
                    };
                    let step = Duration::from_millis(100);
                    let mut waited = 0u64;
                    while waited < sleep_ms && !stop_bg.load(Ordering::Relaxed) {
                        thread::sleep(step);
                        waited += 100;
                    }
                }

                CoUninitialize();
            })
            .expect("failed to spawn media thread");

        Self { state, cover, stop }
    }

    pub fn current(&self) -> MediaInfo {
        self.state.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn cover_data(&self) -> Option<CoverData> {
        self.cover.read().ok().and_then(|g| g.clone())
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn read_thumbnail(
    props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
    id: u64,
) -> Option<CoverData> {
    let thumb_ref = props.Thumbnail().ok()?;
    let stream = thumb_ref.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size as usize > MAX_COVER_BYTES {
        return None;
    }

    let content_type = stream
        .ContentType()
        .map(|s| s.to_string_lossy())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "image/jpeg".into());

    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    let loaded = reader.LoadAsync(size as u32).ok()?.get().ok()?;
    if loaded == 0 {
        return None;
    }
    let mut bytes = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut bytes).ok()?;

    Some(CoverData {
        bytes,
        content_type,
        id,
    })
}
