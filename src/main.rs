#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod config;
mod discovery;
mod input;
mod media;
mod mirror;
mod pen;
mod screen;
mod server;
mod stats;
mod system;
mod tray;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::Duration;

use tokio::sync::{broadcast, oneshot};
use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

use audio::AudioController;
use media::MediaController;
use mirror::MirrorState;
use server::AppState;
use stats::StatsController;
use system::{SharedFiles, ShutdownTimer};

fn main() {
    // Single-instance guard
    let _mutex = unsafe {
        let h = CreateMutexW(None, false, w!("Local\\WormholeRemoteSingleton"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(existing) = FindWindowW(tray::CLASS_NAME, None) {
                tray::show_existing_instance(existing);
            }
            return;
        }
        h
    };

    let start_minimized = std::env::args().any(|a| a == "--minimized");
    let port = config::port();
    let lan_ip = config::detect_lan_ip();
    let lan_mac = config::detect_lan_mac(lan_ip);
    let lan_url = format!("http://{lan_ip}:{port}");
    let token = config::load_or_create_token();

    let (ws_tx, _) = broadcast::channel::<String>(32);
    let (shutdown_watch_tx, shutdown_watch_rx) = tokio::sync::watch::channel(false);
    let ws_clients = Arc::new(AtomicUsize::new(0));
    let audio = AudioController::new(Arc::clone(&ws_clients), ws_tx.clone());
    let media = MediaController::new(Arc::clone(&ws_clients), ws_tx.clone());
    let stats = StatsController::new(Arc::clone(&ws_clients), ws_tx.clone());
    let discovery_stop = Arc::new(AtomicBool::new(false));
    discovery::spawn_discovery_responder(port, Arc::clone(&discovery_stop));
    let timer = Arc::new(ShutdownTimer::new());
    let shared_files = Arc::new(SharedFiles::new());
    let mirror = Arc::new(MirrorState::new());

    let hwnd_slot = Arc::new(AtomicIsize::new(0));
    let hwnd_for_notify = Arc::clone(&hwnd_slot);
    let tray_notify = Arc::new(move || {
        tray::notify_repaint(hwnd_for_notify.load(Ordering::Acquire));
    });

    let state = AppState {
        token: Arc::new(RwLock::new(token)),
        lan_url: Arc::new(RwLock::new(lan_url)),
        port,
        mac: lan_mac,
        audio: audio.clone(),
        media: media.clone(),
        stats: stats.clone(),
        timer: Arc::clone(&timer),
        shared_files,
        mirror,
        ws_clients: Arc::clone(&ws_clients),
        ws_tx: ws_tx.clone(),
        shutdown_rx: shutdown_watch_rx,
        tray_notify,
    };

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let server_state = state.clone();

    let _server_thread = thread::Builder::new()
        .name("wormhole-server".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("failed to build tokio runtime");

            rt.block_on(async move {
                // Broadcast shutdown timer countdown + live PC clipboard changes while clients are connected
                let timer_bg = Arc::clone(&server_state.timer);
                let tx_bg = server_state.ws_tx.clone();
                let clients_bg = Arc::clone(&server_state.ws_clients);
                tokio::spawn(async move {
                    let mut last_rem = 0u64;
                    let mut last_clip_seq = system::clipboard_seq();
                    let mut interval = tokio::time::interval(Duration::from_millis(850));
                    loop {
                        interval.tick().await;
                        let rem = timer_bg.remaining_secs();
                        let active_clients = clients_bg.load(Ordering::Relaxed) > 0;
                        if rem != last_rem {
                            last_rem = rem;
                            if active_clients {
                                let _ = tx_bg.send(format!("{{\"t\":\"tmr\",\"r\":{rem}}}"));
                            }
                        }
                        if active_clients {
                            let seq = system::clipboard_seq();
                            if seq != last_clip_seq {
                                last_clip_seq = seq;
                                if let Ok(Ok(text)) = tokio::task::spawn_blocking(system::get_clipboard_text).await {
                                    if !text.is_empty() && text.len() <= 16_384 {
                                        let payload = serde_json::json!({ "t": "clip", "text": text }).to_string();
                                        let _ = tx_bg.send(payload);
                                    }
                                }
                            }
                        } else {
                            last_clip_seq = system::clipboard_seq();
                        }
                    }
                });

                let app = server::build_router(server_state.clone());
                let addr = SocketAddr::from(([0, 0, 0, 0], server_state.port));
                let listener = match tokio::net::TcpListener::bind(addr).await {
                    Ok(l) => l,
                    Err(e) => {
                        eprintln!("Wormhole bind error on {addr}: {e}");
                        return;
                    }
                };

                let _ = axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
            });
        })
        .expect("failed to spawn server thread");

    tray::run_tray_loop(state, hwnd_slot, start_minimized);

    discovery_stop.store(true, Ordering::Relaxed);
    let _ = shutdown_watch_tx.send(true);
    let _ = shutdown_tx.send(());
    stats.shutdown();
    media.shutdown();
    audio.shutdown();
    std::thread::sleep(Duration::from_millis(250));
    std::process::exit(0);
}
