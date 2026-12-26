use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Multipart, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::sync::broadcast;

use crate::audio::AudioController;
use crate::config;
use crate::input;
use crate::media::{MediaController, MediaInfo};
use crate::mirror::{MirrorEvent, MirrorState};
use crate::pen;
use crate::screen;
use crate::stats::{StatsController, SysStats};
use crate::system::{self, SharedFiles, ShutdownTimer};

#[derive(RustEmbed)]
#[folder = "web/"]
struct WebAssets;

#[derive(Clone)]
pub struct AppState {
    pub token: Arc<RwLock<String>>,
    pub lan_url: Arc<RwLock<String>>,
    pub port: u16,
    pub mac: Option<String>,
    pub audio: AudioController,
    pub media: MediaController,
    pub stats: StatsController,
    pub timer: Arc<ShutdownTimer>,
    pub shared_files: Arc<SharedFiles>,
    pub mirror: Arc<MirrorState>,
    pub ws_clients: Arc<AtomicUsize>,
    pub ws_tx: broadcast::Sender<String>,
    pub shutdown_rx: tokio::sync::watch::Receiver<bool>,
    pub tray_notify: Arc<dyn Fn() + Send + Sync>,
}

impl AppState {
    pub fn current_token(&self) -> String {
        self.token.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn current_qr_url(&self) -> String {
        let base = self.lan_url.read().map(|g| g.clone()).unwrap_or_default();
        let tok = self.current_token();
        format!("{base}/?t={tok}")
    }

    pub fn current_base_url(&self) -> String {
        self.lan_url.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn rotate_token(&self) -> String {
        let new_token = config::generate_token();
        config::save_token(&new_token);
        if let Ok(mut g) = self.token.write() {
            *g = new_token.clone();
        }
        (self.tray_notify)();
        new_token
    }

    pub fn connected_clients(&self) -> usize {
        self.ws_clients.load(Ordering::Relaxed)
    }
}

pub fn build_router(state: AppState) -> Router {
    let api = Router::new()
        .route("/api/state", get(api_state))
        .route("/api/media/cover", get(api_media_cover))
        .route("/api/audio/mixer", get(api_audio_mixer))
        .route("/api/audio/app", post(api_audio_app))
        .route("/api/audio/device", post(api_audio_device))
        .route("/api/screenshot", get(api_screenshot))
        .route("/api/pc-files", get(api_pc_files))
        .route("/api/pc-files/download", get(api_pc_file_download))
        .route(
            "/api/mirror/frame",
            post(api_mirror_frame).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
        .route("/api/mirror/stop", post(api_mirror_stop))
        .route("/api/quick/play-pause", post(api_quick_play_pause))
        .route("/ws/mirror", get(ws_mirror_handler))
        .route("/api/clipboard", get(api_get_clipboard).post(api_set_clipboard))
        .route("/api/open-url", post(api_open_url))
        .route(
            "/api/upload",
            post(api_upload).layer(DefaultBodyLimit::disable()),
        )
        .route("/ws", get(ws_handler))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth_middleware));

    Router::new()
        .route("/", get(serve_index))
        .route("/mirror", get(serve_mirror))
        .merge(api)
        .route("/{*path}", get(serve_static))
        .layer(middleware::from_fn(local_only_middleware))
        .with_state(state)
}

async fn local_only_middleware(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    if !config::is_local_ip(addr.ip()) {
        return (StatusCode::FORBIDDEN, "Local Wi-Fi network only").into_response();
    }
    next.run(req).await
}

fn extract_token_from_request(req: &Request) -> Option<String> {
    if let Some(val) = req
        .headers()
        .get("x-wormhole-token")
        .and_then(|v| v.to_str().ok())
    {
        if !val.is_empty() {
            return Some(val.to_string());
        }
    }
    if let Some(query) = req.uri().query() {
        for pair in query.split('&') {
            if let Some(v) = pair.strip_prefix("t=") {
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    if let Some(cookie) = req
        .headers()
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
    {
        for part in cookie.split(';') {
            let trimmed = part.trim();
            if let Some(v) = trimmed.strip_prefix("wh_token=") {
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

async fn auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let expected = state.current_token();
    let provided = extract_token_from_request(&req);
    if provided.as_deref() == Some(expected.as_str()) {
        next.run(req).await
    } else {
        (StatusCode::UNAUTHORIZED, "Unauthorized").into_response()
    }
}

#[derive(Deserialize)]
struct IndexQuery {
    t: Option<String>,
}

async fn serve_index(
    State(state): State<AppState>,
    Query(q): Query<IndexQuery>,
) -> Response {
    let mut resp = serve_embedded("index.html");
    if let Some(t) = q.t {
        if t == state.current_token() {
            let cookie = format!("wh_token={t}; Path=/; SameSite=Lax; Max-Age=31536000");
            if let Ok(hv) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().append(header::SET_COOKIE, hv);
            }
        }
    }
    resp
}

async fn serve_mirror(
    State(state): State<AppState>,
    Query(q): Query<IndexQuery>,
) -> Response {
    let mut resp = serve_embedded("mirror.html");
    if let Some(t) = q.t {
        if t == state.current_token() {
            let cookie = format!("wh_token={t}; Path=/; SameSite=Lax; Max-Age=31536000");
            if let Ok(hv) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().append(header::SET_COOKIE, hv);
            }
        }
    }
    resp
}

async fn serve_static(AxumPath(path): AxumPath<String>) -> Response {
    serve_embedded(&path)
}

fn serve_embedded(path: &str) -> Response {
    let trimmed = path.trim_start_matches('/');
    let asset = WebAssets::get(trimmed);
    match asset {
        Some(content) => {
            let mime = mime_guess::from_path(trimmed).first_or_octet_stream();
            let cache_ctrl = if trimmed == "sw.js" || trimmed == "manifest.json" || trimmed == "index.html" {
                "no-cache"
            } else if trimmed.starts_with("icons/") || trimmed == "favicon.ico" {
                "public, max-age=86400"
            } else {
                "no-cache"
            };
            let mut headers = HeaderMap::new();
            if let Ok(ct) = HeaderValue::from_str(mime.as_ref()) {
                headers.insert(header::CONTENT_TYPE, ct);
            }
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_ctrl));
            (StatusCode::OK, headers, content.data.into_owned()).into_response()
        }
        None => (StatusCode::NOT_FOUND, "Not found").into_response(),
    }
}

#[derive(Serialize)]
struct StateResponse {
    vol: u8,
    mute: bool,
    rem: u64,
    host: String,
    mac: Option<String>,
    media: MediaInfo,
    sys: SysStats,
}

async fn api_state(State(state): State<AppState>) -> Json<StateResponse> {
    let audio = state.audio.current();
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into());
    Json(StateResponse {
        vol: audio.volume,
        mute: audio.muted,
        rem: state.timer.remaining_secs(),
        host,
        mac: state.mac.clone(),
        media: state.media.current(),
        sys: state.stats.current(),
    })
}

async fn api_quick_play_pause() -> Response {
    input::press_key("media_play");
    (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response()
}

async fn api_audio_mixer(State(state): State<AppState>) -> Response {
    let audio = state.audio.clone();
    match tokio::task::spawn_blocking(move || audio.get_mixer()).await {
        Ok(snap) => (StatusCode::OK, Json(snap)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct AppAudioPayload {
    pid: u32,
    vol: Option<u8>,
    mute: Option<bool>,
}

async fn api_audio_app(State(state): State<AppState>, Json(payload): Json<AppAudioPayload>) -> Response {
    state.audio.set_app_volume(payload.pid, payload.vol, payload.mute);
    (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response()
}

#[derive(Deserialize)]
struct DevicePayload {
    id: String,
}

async fn api_audio_device(State(state): State<AppState>, Json(payload): Json<DevicePayload>) -> Response {
    state.audio.set_default_device(payload.id);
    (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response()
}

async fn api_screenshot() -> Response {
    match tokio::task::spawn_blocking(|| screen::capture_primary_jpeg(75)).await {
        Ok(Ok(bytes)) => {
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            (StatusCode::OK, headers, bytes).into_response()
        }
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_pc_files(State(state): State<AppState>) -> Response {
    let files = state.shared_files.list_files();
    (StatusCode::OK, Json(serde_json::json!({ "files": files }))).into_response()
}

#[derive(Deserialize)]
struct DownloadQuery {
    src: Option<String>,
    id: Option<u64>,
    name: Option<String>,
}

async fn api_pc_file_download(
    State(state): State<AppState>,
    Query(q): Query<DownloadQuery>,
) -> Response {
    let src = q.src.as_deref().unwrap_or("downloads");
    let Some((path, filename)) = state.shared_files.resolve(src, q.id, q.name.as_deref()) else {
        return (StatusCode::NOT_FOUND, "File not found").into_response();
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Failed to read file").into_response();
    };
    let mime = mime_guess::from_path(&filename).first_or_octet_stream();
    let safe_ascii = filename
        .chars()
        .map(|c| if c.is_ascii() && c != '"' && c != '\\' { c } else { '_' })
        .collect::<String>();
    let disp = format!("attachment; filename=\"{safe_ascii}\"");
    let mut headers = HeaderMap::new();
    if let Ok(ct) = HeaderValue::from_str(mime.as_ref()) {
        headers.insert(header::CONTENT_TYPE, ct);
    }
    if let Ok(cd) = HeaderValue::from_str(&disp) {
        headers.insert(header::CONTENT_DISPOSITION, cd);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    (StatusCode::OK, headers, bytes).into_response()
}

async fn api_media_cover(State(state): State<AppState>) -> Response {
    match state.media.cover_data() {
        Some(data) => {
            let mut headers = HeaderMap::new();
            if let Ok(ct) = HeaderValue::from_str(&data.content_type) {
                headers.insert(header::CONTENT_TYPE, ct);
            }
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=3600"),
            );
            (StatusCode::OK, headers, data.bytes).into_response()
        }
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

#[derive(Serialize, Deserialize)]
struct ClipboardPayload {
    text: String,
}

async fn api_get_clipboard() -> Response {
    match tokio::task::spawn_blocking(system::get_clipboard_text).await {
        Ok(Ok(text)) => (StatusCode::OK, Json(ClipboardPayload { text })).into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_set_clipboard(Json(payload): Json<ClipboardPayload>) -> Response {
    match tokio::task::spawn_blocking(move || system::set_clipboard_text(&payload.text)).await {
        Ok(Ok(())) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct OpenUrlPayload {
    url: String,
}

async fn api_open_url(Json(payload): Json<OpenUrlPayload>) -> Response {
    match system::open_url(&payload.url) {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[derive(Serialize)]
struct UploadResponse {
    saved: Vec<String>,
    dir: String,
}

async fn api_upload(mut multipart: Multipart) -> Response {
    let downloads_dir = system::get_downloads_dir();
    if let Err(e) = tokio::fs::create_dir_all(&downloads_dir).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Не удалось открыть Downloads: {e}"),
        )
            .into_response();
    }

    let mut saved = Vec::new();
    while let Ok(Some(mut field)) = multipart.next_field().await {
        let raw_name = field.file_name().unwrap_or("file.bin").to_string();
        let dest = system::unique_path(&downloads_dir, &raw_name);
        let mut file = match tokio::fs::File::create(&dest).await {
            Ok(f) => f,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Ошибка создания файла: {e}"),
                )
                    .into_response();
            }
        };

        let mut failed = false;
        while let Ok(Some(chunk)) = field.chunk().await {
            if file.write_all(&chunk).await.is_err() {
                failed = true;
                break;
            }
        }
        if failed {
            let _ = tokio::fs::remove_file(&dest).await;
            return (StatusCode::INTERNAL_SERVER_ERROR, "Ошибка записи файла").into_response();
        }
        let _ = file.flush().await;

        if let Some(name) = dest.file_name().and_then(|n| n.to_str()) {
            saved.push(name.to_string());
        }
    }

    (
        StatusCode::OK,
        Json(UploadResponse {
            saved,
            dir: downloads_dir.to_string_lossy().to_string(),
        }),
    )
        .into_response()
}

async fn api_mirror_frame(State(state): State<AppState>, body: Bytes) -> Response {
    if body.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let started = state.mirror.push_frame(body.to_vec());
    if started {
        let port = state.port;
        let tok = state.current_token();
        let url = format!("http://127.0.0.1:{port}/mirror?t={tok}");
        std::thread::spawn(move || {
            let _ = system::open_url(&url);
        });
    }
    StatusCode::OK.into_response()
}

async fn api_mirror_stop(State(state): State<AppState>) -> Response {
    state.mirror.stop();
    StatusCode::OK.into_response()
}

async fn ws_mirror_handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| handle_mirror_ws(socket, state))
}

async fn handle_mirror_ws(mut socket: WebSocket, state: AppState) {
    let mut rx = state.mirror.subscribe();
    let mut shutdown = state.shutdown_rx.clone();

    let status_msg = format!("{{\"t\":\"status\",\"active\":{}}}", state.mirror.is_active());
    if socket.send(Message::Text(status_msg.into())).await.is_err() {
        return;
    }
    if let Some(frame) = state.mirror.latest_frame() {
        if socket
            .send(Message::Binary(frame.as_ref().clone().into()))
            .await
            .is_err()
        {
            return;
        }
    }

    loop {
        tokio::select! {
            ev = rx.recv() => {
                match ev {
                    Ok(MirrorEvent::Frame(frame)) => {
                        if socket.send(Message::Binary(frame.as_ref().clone().into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(MirrorEvent::Stopped) => {
                        if socket.send(Message::Text("{\"t\":\"status\",\"active\":false}".into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Ping(p))) => {
                        let _ = socket.send(Message::Pong(p)).await;
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    let _ = socket.send(Message::Close(None)).await;
                    break;
                }
            }
        }
    }
}

async fn ws_handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| handle_ws(socket, state))
}

#[derive(Deserialize)]
#[serde(tag = "t")]
enum WsCommand {
    #[serde(rename = "mm")]
    MouseMove { dx: f64, dy: f64 },
    #[serde(rename = "mc")]
    MouseClick {
        #[serde(default = "default_left")]
        b: String,
        #[serde(default = "default_click")]
        a: String,
    },
    #[serde(rename = "mw")]
    MouseWheel {
        #[serde(default)]
        dx: f64,
        #[serde(default)]
        dy: f64,
    },
    #[serde(rename = "pen")]
    Pen {
        x: f64,
        y: f64,
        #[serde(default)]
        p: f32,
        #[serde(default)]
        tx: i32,
        #[serde(default)]
        ty: i32,
        s: String,
        #[serde(default)]
        b: u8,
    },
    #[serde(rename = "txt")]
    Text { s: String },
    #[serde(rename = "key")]
    Key { k: String },
    #[serde(rename = "hk")]
    Hotkey { c: String },
    #[serde(rename = "vol")]
    Volume { v: u8 },
    #[serde(rename = "vol_step")]
    VolumeStep { d: i16 },
    #[serde(rename = "mute")]
    Mute,
    #[serde(rename = "seek")]
    Seek { d: i64 },
    #[serde(rename = "seek_to")]
    SeekTo { p: u64 },
    #[serde(rename = "pwr")]
    Power { a: String },
    #[serde(rename = "tmr")]
    Timer { m: u32 },
    #[serde(rename = "ping")]
    Ping,
}

fn default_left() -> String {
    "left".into()
}
fn default_click() -> String {
    "click".into()
}

async fn handle_ws(mut socket: WebSocket, state: AppState) {
    state.ws_clients.fetch_add(1, Ordering::Relaxed);
    (state.tray_notify)();

    let mut rx = state.ws_tx.subscribe();
    let mut shutdown = state.shutdown_rx.clone();
    let audio = state.audio.current();
    let media = state.media.current();
    let sys = state.stats.current();
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into());
    let init = serde_json::json!({
        "t": "init",
        "vol": audio.volume,
        "mute": audio.muted,
        "rem": state.timer.remaining_secs(),
        "host": host,
        "mac": state.mac,
        "media": media,
        "sys": sys
    })
    .to_string();
    let _ = socket.send(Message::Text(init.into())).await;

    loop {
        tokio::select! {
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(cmd) = serde_json::from_str::<WsCommand>(&text) {
                            match cmd {
                                WsCommand::MouseMove { dx, dy } => {
                                    input::mouse_move(dx.round() as i32, dy.round() as i32);
                                }
                                WsCommand::MouseClick { b, a } => {
                                    input::mouse_click(&b, &a);
                                }
                                WsCommand::MouseWheel { dx, dy } => {
                                    input::mouse_wheel(dx.round() as i32, dy.round() as i32);
                                }
                                WsCommand::Pen { x, y, p, tx, ty, s, b } => {
                                    pen::inject_pen(x, y, p, tx, ty, &s, b);
                                }
                                WsCommand::Text { s } => {
                                    input::type_text(&s);
                                }
                                WsCommand::Key { k } => {
                                    input::press_key(&k);
                                }
                                WsCommand::Hotkey { c } => {
                                    input::press_hotkey(&c);
                                }
                                WsCommand::Volume { v } => {
                                    state.audio.set_volume(v);
                                }
                                WsCommand::VolumeStep { d } => {
                                    state.audio.step_volume(d);
                                }
                                WsCommand::Mute => {
                                    state.audio.toggle_mute();
                                }
                                WsCommand::Seek { d } => {
                                    state.media.seek_delta(d);
                                }
                                WsCommand::SeekTo { p } => {
                                    state.media.seek_to(p);
                                }
                                WsCommand::Power { a } => match a.as_str() {
                                    "lock" => system::lock_workstation(),
                                    "screen_off" => system::screen_off(),
                                    "sleep" => {
                                        std::thread::spawn(system::sleep_pc);
                                    }
                                    "reboot" => {
                                        std::thread::spawn(system::reboot_now);
                                    }
                                    "shutdown" => {
                                        std::thread::spawn(system::shutdown_now);
                                    }
                                    _ => {}
                                },
                                WsCommand::Timer { m } => {
                                    if m == 0 {
                                        state.timer.cancel();
                                    } else {
                                        state.timer.set_minutes(m);
                                    }
                                    let rem = state.timer.remaining_secs();
                                    let _ = state.ws_tx.send(format!("{{\"t\":\"tmr\",\"r\":{rem}}}"));
                                }
                                WsCommand::Ping => {
                                    let _ = socket.send(Message::Text("{\"t\":\"pong\"}".into())).await;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Ping(p))) => {
                        let _ = socket.send(Message::Pong(p)).await;
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
            bcast = rx.recv() => {
                if let Ok(payload) = bcast {
                    if socket.send(Message::Text(payload.into())).await.is_err() {
                        break;
                    }
                }
            }
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    let _ = socket.send(Message::Close(None)).await;
                    break;
                }
            }
        }
    }

    state.ws_clients.fetch_sub(1, Ordering::Relaxed);
    (state.tray_notify)();
}
