use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::config;

pub const DISCOVERY_PORT: u16 = 7879;

pub fn spawn_discovery_responder(http_port: u16, stop: Arc<AtomicBool>) {
    let _ = thread::Builder::new()
        .name("wormhole-discovery".into())
        .spawn(move || {
            let Ok(socket) = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)) else {
                return;
            };
            let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));
            let mut buf = [0u8; 128];

            while !stop.load(Ordering::Relaxed) {
                match socket.recv_from(&mut buf) {
                    Ok((len, src)) => {
                        if !config::is_local_ip(src.ip()) {
                            continue;
                        }
                        let msg = std::str::from_utf8(&buf[..len]).unwrap_or("").trim();
                        if msg == "WORMHOLE_DISCOVER" {
                            let ip = config::detect_lan_ip().to_string();
                            let host = std::env::var("COMPUTERNAME")
                                .unwrap_or_else(|_| "Windows PC".into());
                            let reply = serde_json::json!({
                                "app": "wormhole",
                                "host": host,
                                "ip": ip,
                                "port": http_port,
                            })
                            .to_string();
                            let _ = socket.send_to(reply.as_bytes(), src);
                        }
                    }
                    Err(_) => {}
                }
            }
        });
}
