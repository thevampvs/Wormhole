use std::cell::RefCell;

use qrcode::{Color, QrCode};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect,
    RoundRect, SelectObject, SetBkMode, SetTextColor, DT_CENTER, DT_SINGLELINE, DT_VCENTER, HFONT,
    PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, ShellExecuteW, Shell_NotifyIconW, HDROP,
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos, GetMessageW,
    KillTimer, LoadCursorW, LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW,
    SetForegroundWindow, SetTimer, ShowWindow, TrackPopupMenu, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, CW_USEDEFAULT, HICON, IDC_ARROW, IDC_HAND, IMAGE_ICON, LR_DEFAULTSIZE,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, SIZE_MINIMIZED, SW_HIDE, SW_RESTORE,
    SW_SHOW, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WINDOW_EX_STYLE, WM_CLOSE, WM_COMMAND,
    WM_DESTROY, WM_DROPFILES, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NULL, WM_PAINT, WM_RBUTTONUP, WM_SIZE, WM_TIMER, WM_USER, WNDCLASSW, WS_CAPTION,
    WS_MINIMIZEBOX, WS_SYSMENU,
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
const IDM_OPEN_MIRROR: usize = 1009;

const TIMER_FEEDBACK: usize = 1;
const CLIENT_W: i32 = 420;
const CLIENT_H: i32 = 626;

const BTN_COUNT: usize = 8;

#[derive(Clone, Copy)]
struct UiButton {
    id: usize,
    rect: RECT,
}

const BTN_TOP: i32 = 408;
const BTN_H: i32 = 38;
const BTN_GAP_X: i32 = 10;
const BTN_GAP_Y: i32 = 9;
const BTN_PAD_X: i32 = 20;

fn button_layout(client_w: i32) -> [UiButton; BTN_COUNT] {
    let col_w = (client_w - BTN_PAD_X * 2 - BTN_GAP_X) / 2;
    let ids = [
        IDM_COPY_LINK,
        IDM_COPY_TOKEN,
        IDM_ROTATE_TOKEN,
        IDM_OPEN_DOWNLOADS,
        IDM_AUTOSTART,
        IDM_OPEN_MIRROR,
        IDM_SHOW_QR, // used as "Свернуть в трей" inside window
        IDM_EXIT,
    ];
    let mut out = [UiButton {
        id: 0,
        rect: RECT::default(),
    }; BTN_COUNT];
    for i in 0..BTN_COUNT {
        let row = (i / 2) as i32;
        let col = (i % 2) as i32;
        let left = BTN_PAD_X + col * (col_w + BTN_GAP_X);
        let top = BTN_TOP + row * (BTN_H + BTN_GAP_Y);
        out[i] = UiButton {
            id: ids[i],
            rect: RECT {
                left,
                top,
                right: left + col_w,
                bottom: top + BTN_H,
            },
        };
    }
    out
}

fn hit_test_button(client_w: i32, x: i32, y: i32) -> Option<usize> {
    for (idx, btn) in button_layout(client_w).iter().enumerate() {
        if x >= btn.rect.left && x <= btn.rect.right && y >= btn.rect.top && y <= btn.rect.bottom {
            return Some(idx);
        }
    }
    None
}

thread_local! {
    static TRAY_STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static HOVER_BTN: RefCell<Option<usize>> = const { RefCell::new(None) };
    static FEEDBACK_TEXT: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn notify_repaint(hwnd_raw: isize) {
    if hwnd_raw != 0 {
        unsafe {
            let _ = InvalidateRect(HWND(hwnd_raw as *mut _), None, false);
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

unsafe fn set_feedback(hwnd: HWND, text: &str) {
    FEEDBACK_TEXT.with(|f| *f.borrow_mut() = Some(text.to_string()));
    let _ = SetTimer(hwnd, TIMER_FEEDBACK, 2000, None);
    let _ = InvalidateRect(hwnd, None, false);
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

pub fn run_tray_loop(
    state: AppState,
    hwnd_slot: std::sync::Arc<std::sync::atomic::AtomicIsize>,
    start_minimized: bool,
) {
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

        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut win_rect = RECT {
            left: 0,
            top: 0,
            right: CLIENT_W,
            bottom: CLIENT_H,
        };
        let _ = AdjustWindowRectEx(&mut win_rect, style, false, WINDOW_EX_STYLE(0));
        let win_w = win_rect.right - win_rect.left;
        let win_h = win_rect.bottom - win_rect.top;

        // No WS_EX_TOOLWINDOW -> shows normally in taskbar when open,
        // and hides completely to tray when minimized / closed / "Свернуть в трей".
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME,
            w!("Wormhole — Wi-Fi пульт"),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            win_w,
            win_h,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("CreateWindowExW failed");

        // Enable native dark titlebar on Windows 10/11
        let dark_mode: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_mode as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );

        TRAY_STATE.with(|s| *s.borrow_mut() = Some(state));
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
        DragAcceptFiles(hwnd, true);

        if !start_minimized {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }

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
    let _ = InvalidateRect(hwnd, None, false);
    let _ = ShowWindow(hwnd, SW_RESTORE);
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
}

unsafe fn execute_action(hwnd: HWND, id: usize, from_window: bool) {
    match id {
        IDM_SHOW_QR => {
            if from_window {
                let _ = ShowWindow(hwnd, SW_HIDE);
            } else {
                show_qr_window(hwnd);
            }
        }
        IDM_OPEN_BROWSER => {
            let url = TRAY_STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .map(|st| st.current_qr_url())
                    .unwrap_or_default()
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
            set_feedback(hwnd, "Открыто в браузере");
        }
        IDM_OPEN_MIRROR => {
            let url = TRAY_STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .map(|st| format!("http://127.0.0.1:{}/mirror?t={}", st.port, st.current_token()))
                    .unwrap_or_default()
            });
            if !url.is_empty() {
                let wide = HSTRING::from(url);
                let _ = ShellExecuteW(
                    HWND::default(),
                    w!("open"),
                    PCWSTR(wide.as_ptr()),
                    None,
                    None,
                    SW_SHOWNORMAL,
                );
                set_feedback(hwnd, "Окно трансляции открыто");
            }
        }
        IDM_COPY_LINK => {
            let url = TRAY_STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .map(|st| st.current_qr_url())
                    .unwrap_or_default()
            });
            if system::set_clipboard_text(&url).is_ok() {
                set_feedback(hwnd, "✓ Ссылка скопирована");
            }
        }
        IDM_COPY_TOKEN => {
            let tok = TRAY_STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .map(|st| st.current_token())
                    .unwrap_or_default()
            });
            if system::set_clipboard_text(&tok).is_ok() {
                set_feedback(hwnd, "✓ Токен скопирован");
            }
        }
        IDM_ROTATE_TOKEN => {
            TRAY_STATE.with(|s| {
                if let Some(ref st) = *s.borrow() {
                    st.rotate_token();
                }
            });
            set_feedback(hwnd, "✓ Токен обновлён");
        }
        IDM_OPEN_DOWNLOADS => {
            system::open_downloads_dir();
            set_feedback(hwnd, "Папка Downloads открыта");
        }
        IDM_AUTOSTART => {
            let next = !config::is_autostart_enabled();
            if config::set_autostart(next).is_ok() {
                set_feedback(
                    hwnd,
                    if next {
                        "✓ Автозапуск включён"
                    } else {
                        "Автозапуск выключен"
                    },
                );
            }
        }
        IDM_EXIT => {
            PostQuitMessage(0);
        }
        _ => {}
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let autostart = config::is_autostart_enabled();
    let autostart_flag = if autostart { MF_CHECKED } else { MF_UNCHECKED };

    let _ = AppendMenuW(menu, MF_STRING, IDM_SHOW_QR, w!("Показать окно Wormhole"));
    let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_MIRROR, w!("Экран телефона"));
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

unsafe fn draw_centered_text(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    rect: RECT,
    text: &str,
    color: u32,
) {
    SetTextColor(hdc, COLORREF(color));
    let mut r = rect;
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    DrawTextW(hdc, &mut wide, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

unsafe fn paint_qr_window(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let screen_dc = BeginPaint(hwnd, &mut ps);

    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let w = (client.right - client.left).max(1);
    let h = (client.bottom - client.top).max(1);

    // Double buffer to eliminate any hover flicker
    let hdc = CreateCompatibleDC(screen_dc);
    let bmp = CreateCompatibleBitmap(screen_dc, w, h);
    let old_bmp = SelectObject(hdc, bmp);

    // Obsidian dark background (#0B0B0D)
    let bg_brush = CreateSolidBrush(COLORREF(0x000D_0B0B));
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
    let autostart = config::is_autostart_enabled();
    let hover = HOVER_BTN.with(|h| *h.borrow());
    let feedback = FEEDBACK_TEXT.with(|f| f.borrow().clone());

    SetBkMode(hdc, TRANSPARENT);

    // Header
    let title_font = make_font(25, 700);
    let old_font = SelectObject(hdc, title_font);
    draw_centered_text(
        hdc,
        RECT {
            left: 0,
            top: 12,
            right: client.right,
            bottom: 44,
        },
        "Wormhole",
        0x00FF_FFFF,
    );

    // QR Code white card
    if let Ok(code) = QrCode::new(qr_url.as_bytes()) {
        let width = code.width() as i32;
        let card_max = (client.right - 90).min(248);
        let module = (card_max / (width + 4)).max(3);
        let qr_px = width * module;
        let pad = module * 2;
        let card_size = qr_px + pad * 2;
        let card_left = (client.right - card_size) / 2;
        let card_top = 52;

        let white_brush = CreateSolidBrush(COLORREF(0x00FF_FFFF));
        let white_pen = CreatePen(PS_SOLID, 1, COLORREF(0x00FF_FFFF));
        let old_p = SelectObject(hdc, white_pen);
        let old_b = SelectObject(hdc, white_brush);
        let _ = RoundRect(
            hdc,
            card_left,
            card_top,
            card_left + card_size,
            card_top + card_size,
            16,
            16,
        );
        SelectObject(hdc, old_b);
        SelectObject(hdc, old_p);
        let _ = DeleteObject(white_brush);
        let _ = DeleteObject(white_pen);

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

        let info_top = card_top + card_size + 12;
        let url_font = make_font(16, 600);
        SelectObject(hdc, url_font);
        draw_centered_text(
            hdc,
            RECT {
                left: 12,
                top: info_top,
                right: client.right - 12,
                bottom: info_top + 22,
            },
            &base_url,
            0x00E4_E4E7, // crisp light gray
        );

        let tok_font = make_font(15, 600);
        SelectObject(hdc, tok_font);
        draw_centered_text(
            hdc,
            RECT {
                left: 12,
                top: info_top + 24,
                right: client.right - 12,
                bottom: info_top + 46,
            },
            &format!("Токен: {token}"),
            0x00FA_C7A8, // #A8C7FA Google sky accent
        );

        let sub_font = make_font(13, 400);
        SelectObject(hdc, sub_font);
        let status_line = if let Some(msg) = feedback {
            (msg, 0x005E_C522) // #22C55E green feedback
        } else {
            (
                format!("Подключено устройств: {clients}  •  один Wi-Fi"),
                0x00A3_8B8B,
            )
        };
        draw_centered_text(
            hdc,
            RECT {
                left: 12,
                top: info_top + 49,
                right: client.right - 12,
                bottom: info_top + 70,
            },
            &status_line.0,
            status_line.1,
        );

        let _ = DeleteObject(url_font);
        let _ = DeleteObject(tok_font);
        let _ = DeleteObject(sub_font);
    }

    // Subtle divider line above buttons
    let div_brush = CreateSolidBrush(COLORREF(0x002E_1D1D));
    FillRect(
        hdc,
        &RECT {
            left: BTN_PAD_X,
            top: BTN_TOP - 14,
            right: client.right - BTN_PAD_X,
            bottom: BTN_TOP - 13,
        },
        div_brush,
    );
    let _ = DeleteObject(div_brush);

    // 4x2 control buttons
    let btn_font = make_font(14, 600);
    SelectObject(hdc, btn_font);
    let labels = [
        "Копировать ссылку",
        "Копировать токен",
        "Обновить токен",
        "Открыть Downloads",
        if autostart {
            "Автозапуск: ВКЛ"
        } else {
            "Автозапуск: ВЫКЛ"
        },
        "Экран телефона",
        "Свернуть в трей",
        "Закрыть Wormhole",
    ];
    for (idx, btn) in button_layout(client.right).iter().enumerate() {
        let is_hover = hover == Some(idx);
        let is_danger = btn.id == IDM_EXIT;
        let is_auto_on = btn.id == IDM_AUTOSTART && autostart;

        let (fill, border, text_color) = if is_danger {
            if is_hover {
                (0x001E_1938, 0x0052_52D8, 0x0099_99FF)
            } else {
                (0x0014_1222, 0x002B_234A, 0x007E_7EF5)
            }
        } else if is_auto_on {
            if is_hover {
                (0x001C_2C1A, 0x0058_B84A, 0x00AE_F0A8)
            } else {
                (0x0014_2013, 0x0033_6E2A, 0x008A_E884)
            }
        } else if is_hover {
            (0x0024_2429, 0x0046_464F, 0x00FF_FFFF)
        } else {
            (0x0019_191D, 0x002B_2B32, 0x00F2_F2F5)
        };

        let brush = CreateSolidBrush(COLORREF(fill));
        let pen = CreatePen(PS_SOLID, 1, COLORREF(border));
        let old_b = SelectObject(hdc, brush);
        let old_p = SelectObject(hdc, pen);
        let _ = RoundRect(
            hdc,
            btn.rect.left,
            btn.rect.top,
            btn.rect.right,
            btn.rect.bottom,
            12,
            12,
        );
        SelectObject(hdc, old_b);
        SelectObject(hdc, old_p);
        let _ = DeleteObject(brush);
        let _ = DeleteObject(pen);

        draw_centered_text(hdc, btn.rect, labels[idx], text_color);
    }

    let _ = DeleteObject(btn_font);

    let hint_font = make_font(12, 400);
    SelectObject(hdc, hint_font);
    draw_centered_text(
        hdc,
        RECT {
            left: 12,
            top: client.bottom - 28,
            right: client.right - 12,
            bottom: client.bottom - 8,
        },
        "Перетащите файлы сюда, чтобы забрать с телефона",
        0x0078_6464,
    );
    let _ = DeleteObject(hint_font);

    SelectObject(hdc, old_font);
    let _ = DeleteObject(title_font);

    let _ = BitBlt(screen_dc, 0, 0, w, h, hdc, 0, 0, SRCCOPY);
    SelectObject(hdc, old_bmp);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(hdc);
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
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xffff) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
            let mut client = RECT::default();
            let _ = GetClientRect(hwnd, &mut client);
            let next = hit_test_button(client.right, x, y);
            let changed = HOVER_BTN.with(|h| {
                let mut g = h.borrow_mut();
                if *g != next {
                    *g = next;
                    true
                } else {
                    false
                }
            });
            if next.is_some() {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetCursor(
                    LoadCursorW(None, IDC_HAND).unwrap_or_default(),
                );
            }
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            if msg == WM_LBUTTONUP {
                let x = (lparam.0 & 0xffff) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);
                if let Some(idx) = hit_test_button(client.right, x, y) {
                    let btn_id = button_layout(client.right)[idx].id;
                    execute_action(hwnd, btn_id, true);
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_FEEDBACK {
                let _ = KillTimer(hwnd, TIMER_FEEDBACK);
                FEEDBACK_TEXT.with(|f| *f.borrow_mut() = None);
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xffff;
            execute_action(hwnd, cmd, false);
            LRESULT(0)
        }
        WM_PAINT => {
            paint_qr_window(hwnd);
            LRESULT(0)
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut _);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            let mut added = 0usize;
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; (len + 1) as usize];
                let copied = DragQueryFileW(hdrop, i, Some(&mut buf));
                if copied > 0 {
                    let path = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..copied as usize]));
                    let ok = TRAY_STATE.with(|s| {
                        if let Some(ref st) = *s.borrow() {
                            st.shared_files.add_dropped_file(path)
                        } else {
                            false
                        }
                    });
                    if ok {
                        added += 1;
                    }
                }
            }
            DragFinish(hdrop);
            if added > 0 {
                TRAY_STATE.with(|s| {
                    if let Some(ref st) = *s.borrow() {
                        let _ = st.ws_tx.send("{\"t\":\"pc_files\"}".into());
                    }
                });
                set_feedback(hwnd, &format!("✓ Доступно на телефоне: {added} файл(ов)"));
            }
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
