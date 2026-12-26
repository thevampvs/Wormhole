use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, RwLock};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tokio::sync::broadcast;
use windows::Foundation::TimeSpan;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

const MAX_COVER_BYTES: usize = 2 * 1024 * 1024;
const TICKS_PER_SEC: i64 = 10_000_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub status: String,
    pub cover: u64,
    pub pos: u64,
    pub dur: u64,
}

impl Default for MediaInfo {
    fn default() -> Self {
        Self {
            title: String::new(),
            artist: String::new(),
            status: "stopped".into(),
            cover: 0,
            pos: 0,
            dur: 0,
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

enum MediaCmd {
    SeekDelta(i64),
    SeekTo(u64),
}

#[derive(Clone)]
pub struct MediaController {
    state: Arc<RwLock<MediaInfo>>,
    cover: Arc<RwLock<Option<CoverData>>>,
    stop: Arc<AtomicBool>,
    tx: mpsc::Sender<MediaCmd>,
}

impl MediaController {
    pub fn new(ws_clients: Arc<AtomicUsize>, ws_tx: broadcast::Sender<String>) -> Self {
        let state = Arc::new(RwLock::new(MediaInfo::default()));
        let cover = Arc::new(RwLock::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<MediaCmd>();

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

                let mut pending_cmd: Option<MediaCmd> = None;

                while !stop_bg.load(Ordering::Relaxed) {
                    if manager.is_none() {
                        manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                            .ok()
                            .and_then(|op| op.get().ok());
                    }

                    // Handle pending seek commands immediately
                    let mut cmds = Vec::new();
                    if let Some(c) = pending_cmd.take() {
                        cmds.push(c);
                    }
                    while let Ok(c) = rx.try_recv() {
                        cmds.push(c);
                    }
                    for cmd in cmds {
                        if let Some(ref mgr) = manager {
                            if let Ok(session) = mgr.GetCurrentSession() {
                                let ok = match cmd {
                                    MediaCmd::SeekTo(secs) => session
                                        .TryChangePlaybackPositionAsync((secs as i64) * TICKS_PER_SEC)
                                        .ok()
                                        .and_then(|op| op.get().ok())
                                        .unwrap_or(false),
                                    MediaCmd::SeekDelta(delta) => {
                                        if let Ok(tl) = session.GetTimelineProperties() {
                                            let cur = tl.Position().map(|t| t.Duration).unwrap_or(0);
                                            let end = tl.EndTime().map(|t| t.Duration).unwrap_or(0);
                                            let mut target = cur + delta * TICKS_PER_SEC;
                                            if target < 0 {
                                                target = 0;
                                            }
                                            if end > 0 && target > end {
                                                target = end;
                                            }
                                            session
                                                .TryChangePlaybackPositionAsync(target)
                                                .ok()
                                                .and_then(|op| op.get().ok())
                                                .unwrap_or(false)
                                        } else {
                                            false
                                        }
                                    }
                                };
                                if !ok {
                                    if let MediaCmd::SeekDelta(delta) = cmd {
                                        crate::input::press_key(if delta < 0 { "left" } else { "right" });
                                    }
                                }
                            } else if let MediaCmd::SeekDelta(delta) = cmd {
                                crate::input::press_key(if delta < 0 { "left" } else { "right" });
                            }
                        }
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

                                let (pos, dur) = session
                                    .GetTimelineProperties()
                                    .ok()
                                    .map(|tl| {
                                        let p: TimeSpan = tl.Position().unwrap_or(TimeSpan { Duration: 0 });
                                        let e: TimeSpan = tl.EndTime().unwrap_or(TimeSpan { Duration: 0 });
                                        let s: TimeSpan = tl.StartTime().unwrap_or(TimeSpan { Duration: 0 });
                                        let d_ticks = (e.Duration - s.Duration).max(0);
                                        let p_ticks = (p.Duration - s.Duration).max(0).min(d_ticks);
                                        (
                                            (p_ticks / TICKS_PER_SEC) as u64,
                                            (d_ticks / TICKS_PER_SEC) as u64,
                                        )
                                    })
                                    .unwrap_or((0, 0));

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
                                            pos,
                                            dur,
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
                                "pos": current_info.pos,
                                "dur": current_info.dur,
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
                    match rx.recv_timeout(Duration::from_millis(sleep_ms)) {
                        Ok(cmd) => pending_cmd = Some(cmd),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }

                CoUninitialize();
            })
            .expect("failed to spawn media thread");

        Self {
            state,
            cover,
            stop,
            tx,
        }
    }

    pub fn current(&self) -> MediaInfo {
        self.state.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn cover_data(&self) -> Option<CoverData> {
        self.cover.read().ok().and_then(|g| g.clone())
    }

    pub fn seek_delta(&self, secs: i64) {
        let _ = self.tx.send(MediaCmd::SeekDelta(secs));
    }

    pub fn seek_to(&self, secs: u64) {
        let _ = self.tx.send(MediaCmd::SeekTo(secs));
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
