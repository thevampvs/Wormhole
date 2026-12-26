use std::fs;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::PathBuf;

use windows::core::w;
use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows::Win32::NetworkManagement::IpHelper::{GetAdaptersInfo, IP_ADAPTER_INFO};
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};

pub const DEFAULT_PORT: u16 = 7878;
const RUN_KEY_PATH: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE_NAME: windows::core::PCWSTR = w!("Wormhole");

pub fn port() -> u16 {
    std::env::var("WORMHOLE_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(DEFAULT_PORT)
}

pub fn detect_lan_ip() -> IpAddr {
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = socket.local_addr() {
                if !addr.ip().is_unspecified() {
                    return addr.ip();
                }
            }
        }
    }
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

pub fn detect_lan_mac(lan_ip: IpAddr) -> Option<String> {
    let target_ip = match lan_ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(_) => String::new(),
    };

    unsafe {
        let mut buf_len = 0u32;
        let rc = GetAdaptersInfo(None, &mut buf_len);
        if rc != ERROR_BUFFER_OVERFLOW.0 && rc != 0 {
            return None;
        }
        if buf_len == 0 {
            return None;
        }
        let mut buf = vec![0u8; buf_len as usize];
        let head = buf.as_mut_ptr() as *mut IP_ADAPTER_INFO;
        if GetAdaptersInfo(Some(head), &mut buf_len) != 0 {
            return None;
        }

        let mut fallback: Option<String> = None;
        let mut cur = head;
        while !cur.is_null() {
            let info = &*cur;
            let len = info.AddressLength as usize;
            if len == 6 && info.Address[..6].iter().any(|&b| b != 0) {
                let mac = format!(
                    "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                    info.Address[0],
                    info.Address[1],
                    info.Address[2],
                    info.Address[3],
                    info.Address[4],
                    info.Address[5]
                );
                let ip_bytes: Vec<u8> = info
                    .IpAddressList
                    .IpAddress
                    .String
                    .iter()
                    .take_while(|&&b| b != 0)
                    .map(|&b| b as u8)
                    .collect();
                let ip_str = String::from_utf8_lossy(&ip_bytes).trim().to_string();
                if !target_ip.is_empty() && ip_str == target_ip {
                    return Some(mac);
                }
                if fallback.is_none() && ip_str != "0.0.0.0" && !ip_str.is_empty() {
                    fallback = Some(mac);
                }
            }
            cur = info.Next;
        }
        fallback
    }
}

pub fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_local_ip(IpAddr::V4(mapped));
            }
            if v6.is_loopback() {
                return true;
            }
            let segs = v6.segments();
            // fe80::/10 link-local or fc00::/7 unique local
            (segs[0] & 0xffc0) == 0xfe80 || (segs[0] & 0xfe00) == 0xfc00
        }
    }
}

pub fn generate_token() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut bytes = [0u8; 16];
    let ok = unsafe {
        BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG).is_ok()
    };
    if !ok {
        // Fallback entropy if BCryptGenRandom unexpectedly fails
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let mut state = nanos ^ (std::process::id() as u128).wrapping_mul(0x9e3779b97f4a7c15);
        for b in &mut bytes {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            *b = (state >> 32) as u8;
        }
    }
    bytes
        .iter()
        .map(|&b| ALPHABET[(b as usize) % ALPHABET.len()] as char)
        .collect()
}

fn token_file_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Wormhole").join("token.txt")
}

pub fn load_or_create_token() -> String {
    let path = token_file_path();
    if let Ok(content) = fs::read_to_string(&path) {
        let trimmed = content.trim();
        if trimmed.len() >= 8
            && trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return trimmed.to_string();
        }
    }
    let token = generate_token();
    save_token(&token);
    token
}

pub fn save_token(token: &str) {
    let path = token_file_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, token);
}

pub fn is_autostart_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY_PATH, 0, KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let mut size = 0u32;
        let exists = RegQueryValueExW(
            hkey,
            RUN_VALUE_NAME,
            None,
            None,
            None,
            Some(&mut size),
        )
        .is_ok()
            && size > 2;
        let _ = RegCloseKey(hkey);
        exists
    }
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY_PATH, 0, KEY_WRITE, &mut hkey)
            .ok()
            .map_err(|e| format!("RegOpenKeyExW failed: {e}"))?;

        let result = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("current_exe failed: {e}"))?;
            let value = format!("\"{}\" --minimized", exe.to_string_lossy());
            let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, RUN_VALUE_NAME, 0, REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("RegSetValueExW failed: {e}"))
        } else {
            let _ = RegDeleteValueW(hkey, RUN_VALUE_NAME);
            Ok(())
        };

        let _ = RegCloseKey(hkey);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv6Addr;

    #[test]
    fn test_is_local_ip() {
        assert!(is_local_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))));
        assert!(is_local_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42))));
        assert!(is_local_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))));
        assert!(is_local_ip(IpAddr::V4(Ipv4Addr::new(172, 16, 10, 1))));
        assert!(is_local_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 1, 2))));
        assert!(is_local_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(is_local_ip(IpAddr::V6(Ipv6Addr::new(
            0, 0, 0, 0, 0, 0xffff, 0xc0a8, 0x0102
        ))));
        assert!(!is_local_ip(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
        assert!(!is_local_ip(IpAddr::V4(Ipv4Addr::new(172, 32, 0, 1))));
        assert!(!is_local_ip(IpAddr::V6(Ipv6Addr::new(
            0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888
        ))));
    }

    #[test]
    fn test_generate_token() {
        let t1 = generate_token();
        let t2 = generate_token();
        assert_eq!(t1.len(), 16);
        assert_ne!(t1, t2);
        assert!(t1.chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
