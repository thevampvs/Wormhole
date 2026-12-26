use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, LUID, WPARAM};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_QUERY, TOKEN_PRIVILEGES,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    ExitWindowsEx, LockWorkStation, EWX_FORCEIFHUNG, EWX_POWEROFF, EWX_REBOOT, SHUTDOWN_REASON,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, ShellExecuteW, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, HWND_BROADCAST, SC_MONITORPOWER, SW_SHOWNORMAL, WM_SYSCOMMAND,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn clipboard_seq() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn open_clipboard_retry() -> Result<(), String> {
    for _ in 0..5 {
        if unsafe { OpenClipboard(HWND::default()) }.is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err("Не удалось открыть буфер обмена Windows".into())
}

pub fn get_clipboard_text() -> Result<String, String> {
    open_clipboard_retry()?;
    let res = unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT.0 as u32);
        match handle {
            Ok(h) if !h.0.is_null() => {
                let hglob = HGLOBAL(h.0);
                let ptr = GlobalLock(hglob) as *const u16;
                if ptr.is_null() {
                    Ok(String::new())
                } else {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    let text = String::from_utf16_lossy(slice);
                    let _ = GlobalUnlock(hglob);
                    Ok(text)
                }
            }
            _ => Ok(String::new()),
        }
    };
    unsafe {
        let _ = CloseClipboard();
    }
    res
}

pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    open_clipboard_retry()?;
    let result = unsafe {
        if EmptyClipboard().is_err() {
            Err("EmptyClipboard failed".into())
        } else {
            match GlobalAlloc(GMEM_MOVEABLE, byte_len) {
                Ok(hmem) => {
                    let ptr = GlobalLock(hmem) as *mut u16;
                    if ptr.is_null() {
                        Err("GlobalLock failed".into())
                    } else {
                        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                        let _ = GlobalUnlock(hmem);
                        SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(hmem.0))
                            .map(|_| ())
                            .map_err(|e| format!("SetClipboardData failed: {e}"))
                    }
                }
                Err(e) => Err(format!("GlobalAlloc failed: {e}")),
            }
        }
    };
    unsafe {
        let _ = CloseClipboard();
    }
    result
}

pub fn validate_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Пустая ссылка".into());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("Ссылка содержит недопустимые символы".into());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("Разрешены только http:// и https:// ссылки".into());
    }
    Ok(trimmed.to_string())
}

pub fn open_url(raw: &str) -> Result<(), String> {
    let url = validate_url(raw)?;
    let wide = HSTRING::from(url);
    let rc = unsafe {
        ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if (rc.0 as isize) <= 32 {
        return Err("Не удалось открыть ссылку в браузере".into());
    }
    Ok(())
}

pub fn get_downloads_dir() -> PathBuf {
    unsafe {
        if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let s = pwstr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pwstr.0 as *const _));
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Downloads")
}

pub fn open_downloads_dir() {
    let dir = get_downloads_dir();
    let wide = HSTRING::from(dir.as_os_str());
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

pub fn sanitize_filename(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("file.bin")
        .trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches(|c| c == ' ' || c == '.').to_string();
    if cleaned.is_empty() || cleaned == ".." {
        "file.bin".to_string()
    } else {
        cleaned
    }
}

pub fn unique_path(dir: &Path, filename: &str) -> PathBuf {
    let safe = sanitize_filename(filename);
    let candidate = dir.join(&safe);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(&safe);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = path.extension().and_then(|s| s.to_str());
    for i in 1..10_000 {
        let name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({i}).{e}"),
            _ => format!("{stem} ({i})"),
        };
        let next = dir.join(name);
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{stem}_{}", std::process::id()))
}

pub fn lock_workstation() {
    unsafe {
        let _ = LockWorkStation();
    }
}

pub fn sleep_pc() {
    unsafe {
        let _ = SetSuspendState(false, false, false);
    }
}

unsafe fn enable_shutdown_privilege() -> bool {
    let mut token = HANDLE::default();
    if OpenProcessToken(
        GetCurrentProcess(),
        TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
        &mut token,
    )
    .is_err()
    {
        return false;
    }
    let mut luid = LUID::default();
    if LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut luid).is_err() {
        return false;
    }
    let tp = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [windows::Win32::Security::LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None).is_ok()
}

pub fn shutdown_now() {
    let ok = unsafe {
        enable_shutdown_privilege()
            && ExitWindowsEx(EWX_POWEROFF | EWX_FORCEIFHUNG, SHUTDOWN_REASON(0)).is_ok()
    };
    if !ok {
        let _ = Command::new("shutdown")
            .args(["/s", "/t", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

pub fn reboot_now() {
    let ok = unsafe {
        enable_shutdown_privilege()
            && ExitWindowsEx(EWX_REBOOT | EWX_FORCEIFHUNG, SHUTDOWN_REASON(0)).is_ok()
    };
    if !ok {
        let _ = Command::new("shutdown")
            .args(["/r", "/t", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

pub fn screen_off() {
    unsafe {
        let _ = PostMessageW(
            HWND_BROADCAST,
            WM_SYSCOMMAND,
            WPARAM(SC_MONITORPOWER as usize),
            LPARAM(2),
        );
    }
}

#[derive(Clone)]
struct DroppedEntry {
    id: u64,
    path: PathBuf,
    name: String,
    size: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SharedFileInfo {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub src: String,
}

pub struct SharedFiles {
    dropped: RwLock<Vec<DroppedEntry>>,
    next_id: AtomicU64,
}

impl SharedFiles {
    pub fn new() -> Self {
        Self {
            dropped: RwLock::new(Vec::new()),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn add_dropped_file(&self, path: PathBuf) -> bool {
        let Ok(meta) = std::fs::metadata(&path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file.bin")
            .to_string();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut g) = self.dropped.write() {
            g.insert(
                0,
                DroppedEntry {
                    id,
                    path,
                    name,
                    size: meta.len(),
                },
            );
            if g.len() > 25 {
                g.truncate(25);
            }
        }
        true
    }

    pub fn list_files(&self) -> Vec<SharedFileInfo> {
        let mut out = Vec::new();
        if let Ok(g) = self.dropped.read() {
            for e in g.iter() {
                if e.path.exists() {
                    out.push(SharedFileInfo {
                        id: e.id,
                        name: e.name.clone(),
                        size: e.size,
                        src: "drop".into(),
                    });
                }
            }
        }

        let downloads = get_downloads_dir();
        if let Ok(rd) = std::fs::read_dir(&downloads) {
            let mut recent: Vec<(SystemTime, String, u64)> = rd
                .filter_map(|e| e.ok())
                .filter_map(|entry| {
                    let meta = entry.metadata().ok()?;
                    if !meta.is_file() {
                        return None;
                    }
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') {
                        return None;
                    }
                    let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    Some((mtime, name, meta.len()))
                })
                .collect();
            recent.sort_by(|a, b| b.0.cmp(&a.0));
            for (_, name, size) in recent.into_iter().take(12) {
                out.push(SharedFileInfo {
                    id: 0,
                    name,
                    size,
                    src: "downloads".into(),
                });
            }
        }
        out
    }

    pub fn resolve(&self, src: &str, id: Option<u64>, name: Option<&str>) -> Option<(PathBuf, String)> {
        if src == "drop" {
            let target_id = id?;
            let g = self.dropped.read().ok()?;
            let entry = g.iter().find(|e| e.id == target_id)?;
            if entry.path.is_file() {
                return Some((entry.path.clone(), entry.name.clone()));
            }
            return None;
        }
        let raw_name = name?;
        let safe = sanitize_filename(raw_name);
        let downloads = get_downloads_dir();
        let path = downloads.join(&safe);
        if path.is_file() {
            Some((path, safe))
        } else {
            None
        }
    }
}

pub struct ShutdownTimer {
    deadline: Mutex<Option<Instant>>,
}

impl ShutdownTimer {
    pub fn new() -> Self {
        Self {
            deadline: Mutex::new(None),
        }
    }

    pub fn set_minutes(&self, minutes: u32) {
        let secs = minutes.clamp(1, 1440) * 60;
        let _ = Command::new("shutdown")
            .args(["/a"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let _ = Command::new("shutdown")
            .args(["/s", "/t", &secs.to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        if let Ok(mut g) = self.deadline.lock() {
            *g = Some(Instant::now() + Duration::from_secs(secs as u64));
        }
    }

    pub fn cancel(&self) {
        let _ = Command::new("shutdown")
            .args(["/a"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        if let Ok(mut g) = self.deadline.lock() {
            *g = None;
        }
    }

    pub fn remaining_secs(&self) -> u64 {
        if let Ok(mut g) = self.deadline.lock() {
            if let Some(deadline) = *g {
                let now = Instant::now();
                if deadline > now {
                    return (deadline - now).as_secs();
                } else {
                    *g = None;
                }
            }
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_url() {
        assert_eq!(
            validate_url("  https://example.com/a?b=1  ").unwrap(),
            "https://example.com/a?b=1"
        );
        assert!(validate_url("http://192.168.1.1").is_ok());
        assert!(validate_url("javascript:alert(1)").is_err());
        assert!(validate_url("file:///C:/Windows/System32").is_err());
        assert!(validate_url("https://bad\nurl.com").is_err());
        assert!(validate_url("   ").is_err());
    }

    #[test]
    fn test_sanitize_filename() {
        assert_eq!(sanitize_filename("../../evil/test:file?.png"), "test_file_.png");
        assert_eq!(sanitize_filename("C:\\Users\\a\\photo.jpg"), "photo.jpg");
        assert_eq!(sanitize_filename("..."), "file.bin");
        assert_eq!(sanitize_filename(""), "file.bin");
    }

    #[test]
    fn test_unique_path() {
        let tmp = std::env::temp_dir().join(format!("wormhole_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let p1 = unique_path(&tmp, "report.txt");
        assert_eq!(p1.file_name().unwrap(), "report.txt");
        std::fs::write(&p1, b"1").unwrap();

        let p2 = unique_path(&tmp, "report.txt");
        assert_eq!(p2.file_name().unwrap(), "report (1).txt");
        std::fs::write(&p2, b"2").unwrap();

        let p3 = unique_path(&tmp, "report.txt");
        assert_eq!(p3.file_name().unwrap(), "report (2).txt");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
