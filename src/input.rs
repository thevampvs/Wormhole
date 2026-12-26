use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END,
    VK_ESCAPE, VK_F4, VK_HOME, VK_LEFT, VK_LWIN, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE,
    VK_MEDIA_PREV_TRACK, VK_MENU, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};

fn send_inputs(inputs: &[INPUT]) {
    if inputs.is_empty() {
        return;
    }
    unsafe {
        let _ = SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn mouse_input(dx: i32, dy: i32, mouse_data: u32, flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn key_input(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub fn mouse_move(dx: i32, dy: i32) {
    if dx == 0 && dy == 0 {
        return;
    }
    send_inputs(&[mouse_input(dx, dy, 0, MOUSEEVENTF_MOVE)]);
}

pub fn mouse_move_abs(nx: f64, ny: f64) {
    let x = (nx.clamp(0.0, 1.0) * 65535.0).round() as i32;
    let y = (ny.clamp(0.0, 1.0) * 65535.0).round() as i32;
    send_inputs(&[mouse_input(x, y, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE)]);
}

pub fn mouse_click(button: &str, action: &str) {
    let (down, up) = match button {
        "right" => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        "middle" => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        _ => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
    };
    match action {
        "down" => send_inputs(&[mouse_input(0, 0, 0, down)]),
        "up" => send_inputs(&[mouse_input(0, 0, 0, up)]),
        "dblclick" => send_inputs(&[
            mouse_input(0, 0, 0, down),
            mouse_input(0, 0, 0, up),
            mouse_input(0, 0, 0, down),
            mouse_input(0, 0, 0, up),
        ]),
        _ => send_inputs(&[
            mouse_input(0, 0, 0, down),
            mouse_input(0, 0, 0, up),
        ]),
    }
}

pub fn mouse_wheel(dx: i32, dy: i32) {
    let mut inputs = Vec::with_capacity(2);
    if dy != 0 {
        inputs.push(mouse_input(0, 0, dy as u32, MOUSEEVENTF_WHEEL));
    }
    if dx != 0 {
        inputs.push(mouse_input(0, 0, dx as u32, MOUSEEVENTF_HWHEEL));
    }
    send_inputs(&inputs);
}

pub fn type_text(text: &str) {
    if text.is_empty() {
        return;
    }
    let mut inputs = Vec::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            inputs.push(key_input(VK_RETURN, 0, KEYBD_EVENT_FLAGS(0)));
            inputs.push(key_input(VK_RETURN, 0, KEYEVENTF_KEYUP));
        } else {
            let mut buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut buf) {
                let code = *unit;
                inputs.push(key_input(VIRTUAL_KEY(0), code, KEYEVENTF_UNICODE));
                inputs.push(key_input(
                    VIRTUAL_KEY(0),
                    code,
                    KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                ));
            }
        }
        // Flush in chunks to avoid hitting any OS input queue limit on huge pastes
        if inputs.len() >= 120 {
            send_inputs(&inputs);
            inputs.clear();
        }
    }
    send_inputs(&inputs);
}

fn tap_vk(vk: VIRTUAL_KEY, extended: bool) {
    let flags = if extended {
        KEYEVENTF_EXTENDEDKEY
    } else {
        KEYBD_EVENT_FLAGS(0)
    };
    send_inputs(&[
        key_input(vk, 0, flags),
        key_input(vk, 0, flags | KEYEVENTF_KEYUP),
    ]);
}

pub fn press_key(key: &str) {
    match key {
        "esc" => tap_vk(VK_ESCAPE, false),
        "tab" => tap_vk(VK_TAB, false),
        "enter" => tap_vk(VK_RETURN, false),
        "backspace" => tap_vk(VK_BACK, false),
        "space" => tap_vk(VK_SPACE, false),
        "left" => tap_vk(VK_LEFT, true),
        "right" => tap_vk(VK_RIGHT, true),
        "up" => tap_vk(VK_UP, true),
        "down" => tap_vk(VK_DOWN, true),
        "delete" => tap_vk(VK_DELETE, true),
        "home" => tap_vk(VK_HOME, true),
        "end" => tap_vk(VK_END, true),
        "f" => tap_vk(VIRTUAL_KEY(b'F' as u16), false),
        "media_prev" => tap_vk(VK_MEDIA_PREV_TRACK, true),
        "media_play" => tap_vk(VK_MEDIA_PLAY_PAUSE, true),
        "media_next" => tap_vk(VK_MEDIA_NEXT_TRACK, true),
        _ => {}
    }
}

fn send_combo(mods: &[VIRTUAL_KEY], key: VIRTUAL_KEY) {
    let mut inputs = Vec::with_capacity(mods.len() * 2 + 2);
    for &m in mods {
        inputs.push(key_input(m, 0, KEYBD_EVENT_FLAGS(0)));
    }
    inputs.push(key_input(key, 0, KEYBD_EVENT_FLAGS(0)));
    inputs.push(key_input(key, 0, KEYEVENTF_KEYUP));
    for &m in mods.iter().rev() {
        inputs.push(key_input(m, 0, KEYEVENTF_KEYUP));
    }
    send_inputs(&inputs);
}

pub fn press_hotkey(combo: &str) {
    match combo {
        "win_d" => send_combo(&[VK_LWIN], VIRTUAL_KEY(b'D' as u16)),
        "alt_tab" => send_combo(&[VK_MENU], VK_TAB),
        "ctrl_c" => send_combo(&[VK_CONTROL], VIRTUAL_KEY(b'C' as u16)),
        "ctrl_v" => send_combo(&[VK_CONTROL], VIRTUAL_KEY(b'V' as u16)),
        "ctrl_a" => send_combo(&[VK_CONTROL], VIRTUAL_KEY(b'A' as u16)),
        "ctrl_z" => send_combo(&[VK_CONTROL], VIRTUAL_KEY(b'Z' as u16)),
        "ctrl_y" => send_combo(&[VK_CONTROL], VIRTUAL_KEY(b'Y' as u16)),
        "ctrl_w" => send_combo(&[VK_CONTROL], VIRTUAL_KEY(b'W' as u16)),
        "alt_f4" => send_combo(&[VK_MENU], VK_F4),
        _ => {}
    }
}
