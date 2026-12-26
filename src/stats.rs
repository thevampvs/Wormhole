use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::broadcast;
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, FILETIME};
use windows::Win32::NetworkManagement::IpHelper::{GetIfTable, MIB_IFTABLE};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Clone, Debug, Default, Serialize)]
pub struct SysStats {
    pub cpu: u8,
    pub ram_used: f32,
    pub ram_total: f32,
    pub ram_pct: u8,
    pub rx_kbps: u32,
    pub tx_kbps: u32,
}

#[derive(Clone)]
pub struct StatsController {
    state: Arc<RwLock<SysStats>>,
    stop: Arc<AtomicBool>,
}

impl StatsController {
    pub fn new(ws_clients: Arc<AtomicUsize>, ws_tx: broadcast::Sender<String>) -> Self {
        let state = Arc::new(RwLock::new(SysStats::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let state_bg = Arc::clone(&state);
        let stop_bg = Arc::clone(&stop);

        thread::Builder::new()
            .name("wormhole-stats".into())
            .spawn(move || {
                let mut prev_cpu = read_cpu_times();
                let mut prev_net = read_net_bytes();
                let mut prev_at = Instant::now();

                while !stop_bg.load(Ordering::Relaxed) {
                    let sleep_ms = if ws_clients.load(Ordering::Relaxed) > 0 {
                        1500
                    } else {
                        4000
                    };
                    let mut waited = 0u64;
                    while waited < sleep_ms && !stop_bg.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(100));
                        waited += 100;
                    }
                    if stop_bg.load(Ordering::Relaxed) {
                        break;
                    }

                    let cur_cpu = read_cpu_times();
                    let cpu_pct = calc_cpu_pct(prev_cpu, cur_cpu);
                    prev_cpu = cur_cpu;

                    let (ram_used, ram_total, ram_pct) = read_memory();

                    let cur_net = read_net_bytes();
                    let now = Instant::now();
                    let elapsed = now.duration_since(prev_at).as_secs_f64().max(0.2);
                    let rx_kbps = ((cur_net.0.saturating_sub(prev_net.0)) as f64 / 1024.0 / elapsed)
                        .round() as u32;
                    let tx_kbps = ((cur_net.1.saturating_sub(prev_net.1)) as f64 / 1024.0 / elapsed)
                        .round() as u32;
                    prev_net = cur_net;
                    prev_at = now;

                    let snap = SysStats {
                        cpu: cpu_pct,
                        ram_used,
                        ram_total,
                        ram_pct,
                        rx_kbps,
                        tx_kbps,
                    };

                    if let Ok(mut g) = state_bg.write() {
                        *g = snap.clone();
                    }

                    if ws_clients.load(Ordering::Relaxed) > 0 {
                        let msg = serde_json::json!({
                            "t": "sys",
                            "cpu": snap.cpu,
                            "ram_used": snap.ram_used,
                            "ram_total": snap.ram_total,
                            "ram_pct": snap.ram_pct,
                            "rx_kbps": snap.rx_kbps,
                            "tx_kbps": snap.tx_kbps,
                        })
                        .to_string();
                        let _ = ws_tx.send(msg);
                    }
                }
            })
            .expect("failed to spawn stats thread");

        Self { state, stop }
    }

    pub fn current(&self) -> SysStats {
        self.state.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn read_cpu_times() -> (u64, u64, u64) {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() };
    if ok {
        (ft_to_u64(idle), ft_to_u64(kernel), ft_to_u64(user))
    } else {
        (0, 0, 0)
    }
}

fn calc_cpu_pct(prev: (u64, u64, u64), cur: (u64, u64, u64)) -> u8 {
    let d_idle = cur.0.saturating_sub(prev.0);
    let d_kernel = cur.1.saturating_sub(prev.1);
    let d_user = cur.2.saturating_sub(prev.2);
    let total = d_kernel.saturating_add(d_user);
    if total == 0 {
        return 0;
    }
    let busy = total.saturating_sub(d_idle);
    ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0).round() as u8
}

fn read_memory() -> (f32, f32, u8) {
    let mut ms = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let ok = unsafe { GlobalMemoryStatusEx(&mut ms).is_ok() };
    if !ok || ms.ullTotalPhys == 0 {
        return (0.0, 0.0, 0);
    }
    let total_gb = (ms.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0)) as f32;
    let used_gb = ((ms.ullTotalPhys.saturating_sub(ms.ullAvailPhys)) as f64
        / (1024.0 * 1024.0 * 1024.0)) as f32;
    (
        (used_gb * 10.0).round() / 10.0,
        (total_gb * 10.0).round() / 10.0,
        ms.dwMemoryLoad.min(100) as u8,
    )
}

fn read_net_bytes() -> (u64, u64) {
    unsafe {
        let mut size = 0u32;
        let rc = GetIfTable(None, &mut size, false);
        if rc != ERROR_INSUFFICIENT_BUFFER.0 && rc != 0 {
            return (0, 0);
        }
        if size == 0 {
            return (0, 0);
        }
        let mut buf = vec![0u8; size as usize];
        let table = buf.as_mut_ptr() as *mut MIB_IFTABLE;
        if GetIfTable(Some(table), &mut size, false) != 0 {
            return (0, 0);
        }
        let count = (*table).dwNumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).table.as_ptr(), count);
        let mut rx = 0u64;
        let mut tx = 0u64;
        for row in rows {
            // Skip loopback (MIB_IF_TYPE_LOOPBACK = 24)
            if row.dwType == 24 {
                continue;
            }
            rx = rx.saturating_add(row.dwInOctets as u64);
            tx = tx.saturating_add(row.dwOutOctets as u64);
        }
        (rx, tx)
    }
}
