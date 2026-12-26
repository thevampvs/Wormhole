use std::sync::{Mutex, OnceLock};

use windows::core::{s, w};
use windows::Win32::Foundation::{BOOL, POINT};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Controls::{
    CreateSyntheticPointerDevice, HSYNTHETICPOINTERDEVICE, POINTER_FEEDBACK_DEFAULT,
    POINTER_TYPE_INFO, POINTER_TYPE_INFO_0,
};
use windows::Win32::UI::Input::Pointer::{
    POINTER_FLAG_DOWN, POINTER_FLAG_FIRSTBUTTON, POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE,
    POINTER_FLAG_UP, POINTER_FLAG_UPDATE, POINTER_INFO, POINTER_PEN_INFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, PT_PEN, SM_CXSCREEN, SM_CYSCREEN,
};

use crate::input;

const PEN_FLAG_BARREL: u32 = 0x0001;
const PEN_FLAG_ERASER: u32 = 0x0004;

const PEN_MASK_PRESSURE: u32 = 0x0001;
const PEN_MASK_TILT_X: u32 = 0x0004;
const PEN_MASK_TILT_Y: u32 = 0x0008;

type InjectFn = unsafe extern "system" fn(
    device: HSYNTHETICPOINTERDEVICE,
    pointer_info: *const POINTER_TYPE_INFO,
    count: u32,
) -> BOOL;

struct PenInjector {
    device: HSYNTHETICPOINTERDEVICE,
    inject_fn: Option<InjectFn>,
    frame_id: u32,
    fallback_down: bool,
}

unsafe impl Send for PenInjector {}

impl PenInjector {
    fn new() -> Self {
        unsafe {
            let inject_fn: Option<InjectFn> = GetModuleHandleW(w!("user32.dll"))
                .ok()
                .and_then(|hmod| GetProcAddress(hmod, s!("InjectSyntheticPointerInput")))
                .map(|proc_addr| std::mem::transmute(proc_addr));

            let device = if inject_fn.is_some() {
                CreateSyntheticPointerDevice(PT_PEN, 1, POINTER_FEEDBACK_DEFAULT)
                    .unwrap_or_default()
            } else {
                HSYNTHETICPOINTERDEVICE::default()
            };

            Self {
                device,
                inject_fn,
                frame_id: 1,
                fallback_down: false,
            }
        }
    }

    fn inject(&mut self, x: f64, y: f64, pressure: f32, tilt_x: i32, tilt_y: i32, state: &str, buttons: u8) {
        let nx = x.clamp(0.0, 1.0);
        let ny = y.clamp(0.0, 1.0);

        if let Some(inject_fn) = self.inject_fn {
            if !self.device.is_invalid() {
                let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1);
                let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1);
                let px = (nx * (sw - 1) as f64).round() as i32;
                let py = (ny * (sh - 1) as f64).round() as i32;

                let pointer_flags = match state {
                    "hover" => POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE,
                    "down" => {
                        POINTER_FLAG_INRANGE
                            | POINTER_FLAG_INCONTACT
                            | POINTER_FLAG_DOWN
                            | POINTER_FLAG_FIRSTBUTTON
                    }
                    "move" => {
                        POINTER_FLAG_INRANGE
                            | POINTER_FLAG_INCONTACT
                            | POINTER_FLAG_UPDATE
                            | POINTER_FLAG_FIRSTBUTTON
                    }
                    "up" => POINTER_FLAG_INRANGE | POINTER_FLAG_UP,
                    _ => POINTER_FLAG_UPDATE, // "leave"
                };

                let mut pen_flags = 0u32;
                if buttons & 1 != 0 {
                    pen_flags |= PEN_FLAG_BARREL;
                }
                if buttons & 2 != 0 {
                    pen_flags |= PEN_FLAG_ERASER;
                }

                let p_val = (pressure.clamp(0.0, 1.0) * 1024.0).round() as u32;
                let tx = tilt_x.clamp(-90, 90);
                let ty = tilt_y.clamp(-90, 90);

                let frame_id = self.frame_id;
                self.frame_id = self.frame_id.wrapping_add(1).max(1);

                let info = POINTER_TYPE_INFO {
                    r#type: PT_PEN,
                    Anonymous: POINTER_TYPE_INFO_0 {
                        penInfo: POINTER_PEN_INFO {
                            pointerInfo: POINTER_INFO {
                                pointerType: PT_PEN,
                                pointerId: 1,
                                frameId: frame_id,
                                pointerFlags: pointer_flags,
                                ptPixelLocation: POINT { x: px, y: py },
                                ..Default::default()
                            },
                            penFlags: pen_flags,
                            penMask: PEN_MASK_PRESSURE | PEN_MASK_TILT_X | PEN_MASK_TILT_Y,
                            pressure: p_val,
                            rotation: 0,
                            tiltX: tx,
                            tiltY: ty,
                        },
                    },
                };

                let ok = unsafe { inject_fn(self.device, &info, 1).as_bool() };
                if ok {
                    return;
                }
            }
        }

        // Graceful fallback to absolute mouse input if Windows Ink injection is unavailable
        input::mouse_move_abs(nx, ny);
        let btn = if buttons & 1 != 0 { "right" } else { "left" };
        match state {
            "down" => {
                if !self.fallback_down {
                    self.fallback_down = true;
                    input::mouse_click(btn, "down");
                }
            }
            "up" | "leave" => {
                if self.fallback_down {
                    self.fallback_down = false;
                    input::mouse_click(btn, "up");
                }
            }
            _ => {}
        }
    }
}

static PEN_INJECTOR: OnceLock<Mutex<PenInjector>> = OnceLock::new();

pub fn inject_pen(x: f64, y: f64, pressure: f32, tilt_x: i32, tilt_y: i32, state: &str, buttons: u8) {
    let lock = PEN_INJECTOR.get_or_init(|| Mutex::new(PenInjector::new()));
    if let Ok(mut inj) = lock.lock() {
        inj.inject(x, y, pressure, tilt_x, tilt_y, state, buttons);
    }
}
