use std::cell::RefCell;

use qrcode::{Color, QrCode};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, SelectObject, SetBkMode, SetTextColor, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    HFONT, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, LoadCursorW, LoadImageW, PostMessageW,
    PostQuitMessage, RegisterClassW, SetForegroundWindow, ShowWindow, TrackPopupMenu,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, HICON, IDC_ARROW, IMAGE_ICON,
    LR_DEFAULTSIZE, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, SIZE_MINIMIZED,
    SW_HIDE, SW_SHOW, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_CLOSE, WM_COMMAND,
    WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_PAINT, WM_RBUTTONUP, WM_SIZE,
    WM_USER, WNDCLASSW, WS_CAPTION, WS_EX_TOOLWINDOW, WS_MINIMIZEBOX, WS_SYSMENU,
};

use crate::config;
use crate::server::AppState;
use crate::system;

pub const CLASS_NAME: PCWSTR = w!("WormholeTrayWnd");
pub const WM_SHOW_QR: u32 = WM_USER + 2;

const WM_TRAY: u32 = WM_USER + 1;
const IDM_SHOW_QR: usize = 1001;
const IDM_OPEN_BROWSER: usize = 1002;
const IDM_COPY_LINK: usize = 1003;
const IDM_COPY_TOKEN: usize = 1008;
const IDM_ROTATE_TOKEN: usize = 1004;
const IDM_OPEN_DOWNLOADS: usize = 1005;
const IDM_AUTOSTART: usize = 1006;
const IDM_EXIT: usize = 1007;

thread_local! {
    static TRAY_STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static TRAY_HWND: RefCell<isize> = const { RefCell::new(0) };
}

pub fn notify_repaint(hwnd_raw: isize) {
    if hwnd_raw != 0 {
        unsafe {
            let _ = InvalidateRect(HWND(hwnd_raw as *mut _), None, true);
        }
    }
}

pub fn show_existing_instance(hwnd: HWND) {
    unsafe {
        let _ = PostMessageW(hwnd, WM_SHOW_QR, WPARAM(0), LPARAM(0));
    }
}

fn copy_wide(dst: &mut [u16], text: &str) {
    let encoded: Vec<u16> = text.encode_utf16().collect();
    let len = encoded.len().min(dst.len().saturating_sub(1));
    dst[..len].copy_from_slice(&encoded[..len]);
    dst[len] = 0;
}

unsafe fn load_app_icon(hinst: HINSTANCE) -> HICON {
    let handle = LoadImageW(
        hinst,
        PCWSTR(1 as *const u16),
        IMAGE_ICON,
        0,
        0,
        LR_DEFAULTSIZE,
    );
    match handle {
        Ok(h) => HICON(h.0),
        Err(_) => HICON::default(),
    }
}

pub fn run_tray_loop(state: AppState, hwnd_slot: std::sync::Arc<std::sync::atomic::AtomicIsize>) {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let icon = load_app_icon(hinst);

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS_NAME,
            w!("Wormhole — Wi-Fi пульт"),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            400,
            510,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("CreateWindowExW failed");

        TRAY_STATE.with(|s| *s.borrow_mut() = Some(state));
        TRAY_HWND.with(|h| *h.borrow_mut() = hwnd.0 as isize);
        hwnd_slot.store(hwnd.0 as isize, std::sync::atomic::Ordering::Release);

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: icon,
            ..Default::default()
        };
        copy_wide(&mut nid.szTip, "Wormhole — Wi-Fi пульт");
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);

        // Show QR window immediately on launch so user can scan right away
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        hwnd_slot.store(0, std::sync::atomic::Ordering::Release);
        let _ = DestroyWindow(hwnd);
    }
}

unsafe fn show_qr_window(hwnd: HWND) {
    let _ = InvalidateRect(hwnd, None, true);
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
}

unsafe fn show_context_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let autostart = config::is_autostart_enabled();
    let autostart_flag = if autostart { MF_CHECKED } else { MF_UNCHECKED };

    let _ = AppendMenuW(menu, MF_STRING, IDM_SHOW_QR, w!("Показать QR-код"));
    let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_BROWSER, w!("Открыть в браузере"));
    let _ = AppendMenuW(menu, MF_STRING, IDM_COPY_LINK, w!("Копировать ссылку"));
    let _ = AppendMenuW(menu, MF_STRING, IDM_COPY_TOKEN, w!("Копировать токен"));
    let _ = AppendMenuW(menu, MF_STRING, IDM_ROTATE_TOKEN, w!("Обновить токен"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_DOWNLOADS, w!("Открыть Downloads"));
    let _ = AppendMenuW(
        menu,
        MF_STRING | autostart_flag,
        IDM_AUTOSTART,
        w!("Автозапуск с Windows"),
    );
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT, w!("Закрыть Wormhole"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, None);
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);
}

unsafe fn make_font(height: i32, weight: i32) -> HFONT {
    CreateFontW(
        height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        1,
        0,
        0,
        5,
        0,
        w!("Segoe UI"),
    )
}

unsafe fn paint_qr_window(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);

    // AMOLED dark background (#0A0A12)
    let bg_brush = CreateSolidBrush(COLORREF(0x0012_0A0A));
    let mut client = RECT::default();
    let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);
    FillRect(hdc, &client, bg_brush);
    let _ = DeleteObject(bg_brush);

    let (qr_url, base_url, token, clients) = TRAY_STATE.with(|s| {
        if let Some(ref st) = *s.borrow() {
            (
                st.current_qr_url(),
                st.current_base_url(),
                st.current_token(),
                st.connected_clients(),
            )
        } else {
            (String::new(), String::new(), String::new(), 0)
        }
    });

    SetBkMode(hdc, TRANSPARENT);

    // Header title
    let title_font = make_font(26, 700);
    let old_font = SelectObject(hdc, title_font);
    SetTextColor(hdc, COLORREF(0x00FF_FFFF));
    let mut title_rect = RECT {
        left: 0,
        top: 14,
        right: client.right,
        bottom: 48,
    };
    let mut title: Vec<u16> = "Wormhole".encode_utf16().collect();
    DrawTextW(hdc, &mut title, &mut title_rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

    // White QR card + crisp QR modules
    if let Ok(code) = QrCode::new(qr_url.as_bytes()) {
        let width = code.width() as i32;
        let card_max = (client.right - 64).min(276);
        let module = (card_max / (width + 4)).max(3);
        let qr_px = width * module;
        let pad = module * 2;
        let card_size = qr_px + pad * 2;
        let card_left = (client.right - card_size) / 2;
        let card_top = 58;

        let white_brush = CreateSolidBrush(COLORREF(0x00FF_FFFF));
        let card_rect = RECT {
            left: card_left,
            top: card_top,
            right: card_left + card_size,
            bottom: card_top + card_size,
        };
        FillRect(hdc, &card_rect, white_brush);
        let _ = DeleteObject(white_brush);

        let black_brush = CreateSolidBrush(COLORREF(0x0000_0000));
        let origin_x = card_left + pad;
        let origin_y = card_top + pad;
        let colors = code.to_colors();
        for y in 0..width {
            for x in 0..width {
                if colors[(y * width + x) as usize] == Color::Dark {
                    let r = RECT {
                        left: origin_x + x * module,
                        top: origin_y + y * module,
                        right: origin_x + (x + 1) * module,
                        bottom: origin_y + (y + 1) * module,
                    };
                    FillRect(hdc, &r, black_brush);
                }
            }
        }
        let _ = DeleteObject(black_brush);

        let info_top = card_top + card_size + 14;
        let url_font = make_font(17, 600);
        SelectObject(hdc, url_font);
        SetTextColor(hdc, COLORREF(0x00F6_5C8B)); // #8B5CF6 in BGR
        let mut url_rect = RECT {
            left: 12,
            top: info_top,
            right: client.right - 12,
            bottom: info_top + 26,
        };
        let mut url_w: Vec<u16> = base_url.encode_utf16().collect();
        DrawTextW(hdc, &mut url_w, &mut url_rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        let sub_font = make_font(14, 400);
        let tok_font = make_font(15, 600);
        SelectObject(hdc, tok_font);
        SetTextColor(hdc, COLORREF(0x00F8_BD38)); // #38BDF8 in BGR
        let mut tok_rect = RECT {
            left: 12,
            top: info_top + 28,
            right: client.right - 12,
            bottom: info_top + 52,
        };
        let tok_text = format!("Токен: {token}");
        let mut tok_w: Vec<u16> = tok_text.encode_utf16().collect();
        DrawTextW(hdc, &mut tok_w, &mut tok_rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        SelectObject(hdc, sub_font);
        SetTextColor(hdc, COLORREF(0x00B8_B0A8));
        let mut status_rect = RECT {
            left: 12,
            top: info_top + 54,
            right: client.right - 12,
            bottom: info_top + 76,
        };
        let status_text = format!("Подключено устройств: {clients}");
        let mut status_w: Vec<u16> = status_text.encode_utf16().collect();
        DrawTextW(hdc, &mut status_w, &mut status_rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        let mut hint_rect = RECT {
            left: 12,
            top: info_top + 78,
            right: client.right - 12,
            bottom: info_top + 100,
        };
        let mut hint_w: Vec<u16> = "Отсканируйте QR-код на телефоне (один Wi-Fi)".encode_utf16().collect();
        DrawTextW(hdc, &mut hint_w, &mut hint_rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        let _ = DeleteObject(tok_font);
        let _ = DeleteObject(url_font);
        let _ = DeleteObject(sub_font);
    }

    SelectObject(hdc, old_font);
    let _ = DeleteObject(title_font);
    let _ = EndPaint(hwnd, &ps);
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY => {
            let event = (lparam.0 & 0xffff) as u32;
            match event {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => show_qr_window(hwnd),
                WM_RBUTTONUP => show_context_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_SHOW_QR => {
            show_qr_window(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xffff;
            match cmd {
                IDM_SHOW_QR => show_qr_window(hwnd),
                IDM_OPEN_BROWSER => {
                    let url = TRAY_STATE.with(|s| {
                        s.borrow().as_ref().map(|st| st.current_qr_url()).unwrap_or_default()
                    });
                    let wide = HSTRING::from(url);
                    let _ = ShellExecuteW(
                        HWND::default(),
                        w!("open"),
                        PCWSTR(wide.as_ptr()),
                        None,
                        None,
                        SW_SHOWNORMAL,
                    );
                }
                IDM_COPY_LINK => {
                    let url = TRAY_STATE.with(|s| {
                        s.borrow().as_ref().map(|st| st.current_qr_url()).unwrap_or_default()
                    });
                    let _ = system::set_clipboard_text(&url);
                }
                IDM_COPY_TOKEN => {
                    let tok = TRAY_STATE.with(|s| {
                        s.borrow().as_ref().map(|st| st.current_token()).unwrap_or_default()
                    });
                    let _ = system::set_clipboard_text(&tok);
                }
                IDM_ROTATE_TOKEN => {
                    TRAY_STATE.with(|s| {
                        if let Some(ref st) = *s.borrow() {
                            st.rotate_token();
                        }
                    });
                    let _ = InvalidateRect(hwnd, None, true);
                }
                IDM_OPEN_DOWNLOADS => {
                    system::open_downloads_dir();
                }
                IDM_AUTOSTART => {
                    let next = !config::is_autostart_enabled();
                    let _ = config::set_autostart(next);
                }
                IDM_EXIT => {
                    PostQuitMessage(0);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_PAINT => {
            paint_qr_window(hwnd);
            LRESULT(0)
        }
        WM_SIZE => {
            if wparam.0 == SIZE_MINIMIZED as usize {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
