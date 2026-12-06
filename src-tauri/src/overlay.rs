//! The in-game overlay window.
//!
//! Two modes share one transparent, always-on-top window:
//! - `full`: the control panel. Takes focus so the keyboard works, and hands focus
//!   back to the game when it closes.
//! - `toast`: a brief confirmation after a hotkey. Never takes focus and lets clicks
//!   pass through, so the game doesn't notice it.

use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewWindow};

pub const FULL: (f64, f64) = (492.0, 252.0);
pub const TOAST: (f64, f64) = (400.0, 96.0);
const MARGIN: f64 = 28.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Hidden,
    Full,
    Toast,
}

pub struct Overlay {
    mode: Mutex<Mode>,
    prev_foreground: Mutex<isize>,
    toast_seq: AtomicU64,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ToastPayload {
    pub seq: u64,
    pub action: String,
    pub detail: Option<String>,
}

impl Overlay {
    pub fn new() -> Self {
        Overlay { mode: Mutex::new(Mode::Hidden), prev_foreground: Mutex::new(0), toast_seq: AtomicU64::new(0) }
    }

    pub fn mode(&self) -> Mode {
        *self.mode.lock().unwrap()
    }

    pub fn set_hidden(&self) {
        *self.mode.lock().unwrap() = Mode::Hidden;
    }
}

fn window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("overlay")
}

/// Places the window in the chosen corner of the monitor the game is on.
fn place(app: &AppHandle, win: &WebviewWindow, size: (f64, f64), corner: &str, anchor: isize) {
    let monitors = win.available_monitors().unwrap_or_default();
    let anchor_rect = native::window_rect(anchor);
    let mon = monitors
        .iter()
        .find(|m| {
            let Some((l, t, r, b)) = anchor_rect else { return false };
            let (cx, cy) = ((l + r) / 2, (t + b) / 2);
            let p = m.position();
            let s = m.size();
            cx >= p.x && cx < p.x + s.width as i32 && cy >= p.y && cy < p.y + s.height as i32
        })
        .cloned()
        .or_else(|| win.primary_monitor().ok().flatten())
        .or_else(|| monitors.first().cloned());
    let Some(mon) = mon else { return };
    let scale = mon.scale_factor();
    let _ = win.set_size(LogicalSize::new(size.0, size.1));
    let (w, h) = ((size.0 * scale) as i32, (size.1 * scale) as i32);
    let m = (MARGIN * scale) as i32;
    let p = mon.position();
    let s = mon.size();
    let (mw, mh) = (s.width as i32, s.height as i32);
    let x = match corner {
        "top-left" | "bottom-left" => p.x + m,
        "top-center" | "bottom-center" => p.x + (mw - w) / 2,
        _ => p.x + mw - w - m,
    };
    let y = if corner.starts_with("bottom") { p.y + mh - h - m - (24.0 * scale) as i32 } else { p.y + m };
    let _ = win.set_position(PhysicalPosition::new(x, y));
    let _ = app;
}

pub fn show_full(app: &AppHandle, corner: &str) {
    let Some(win) = window(app) else { return };
    let ov = app.state::<Overlay>();
    if ov.mode() != Mode::Full {
        let fg = native::foreground();
        if !native::is_ours(fg) {
            *ov.prev_foreground.lock().unwrap() = fg;
        }
    }
    *ov.mode.lock().unwrap() = Mode::Full;
    let anchor = *ov.prev_foreground.lock().unwrap();
    let _ = win.set_ignore_cursor_events(false);
    place(app, &win, FULL, corner, anchor);
    let _ = app.emit_to("overlay", "overlay-mode", "full");
    let _ = win.show();
    let _ = win.set_always_on_top(true);
    native::force_foreground(&win);
    let _ = win.set_focus();
}

pub fn show_toast(app: &AppHandle, corner: &str, action: &str, detail: Option<String>) {
    let Some(win) = window(app) else { return };
    let ov = app.state::<Overlay>();
    let seq = ov.toast_seq.fetch_add(1, Ordering::SeqCst) + 1;
    let payload = ToastPayload { seq, action: action.to_string(), detail };
    if ov.mode() == Mode::Full {
        // The panel is already open; it shows the change itself.
        let _ = app.emit_to("overlay", "toast", payload);
        return;
    }
    let first = ov.mode() == Mode::Hidden;
    *ov.mode.lock().unwrap() = Mode::Toast;
    if first {
        let anchor = native::foreground();
        place(app, &win, TOAST, corner, anchor);
        let _ = win.set_ignore_cursor_events(true);
    }
    let _ = app.emit_to("overlay", "overlay-mode", "toast");
    let _ = app.emit_to("overlay", "toast", payload);
    native::show_no_activate(&win);
}

/// Called by the overlay when a toast has finished showing.
pub fn toast_done(app: &AppHandle, seq: u64) {
    let ov = app.state::<Overlay>();
    if ov.mode() == Mode::Toast && ov.toast_seq.load(Ordering::SeqCst) == seq {
        if let Some(win) = window(app) {
            let _ = win.hide();
        }
        ov.set_hidden();
    }
}

pub fn hide(app: &AppHandle, restore_focus: bool) {
    let ov = app.state::<Overlay>();
    let was_full = ov.mode() == Mode::Full;
    if let Some(win) = window(app) {
        let _ = win.hide();
    }
    ov.set_hidden();
    let _ = app.emit_to("overlay", "overlay-mode", "hidden");
    if was_full && restore_focus {
        let prev = *ov.prev_foreground.lock().unwrap();
        native::set_foreground(prev);
    }
}

pub fn toggle(app: &AppHandle, corner: &str) {
    let ov = app.state::<Overlay>();
    if ov.mode() == Mode::Full {
        hide(app, true);
    } else {
        show_full(app, corner);
    }
}

#[cfg(windows)]
mod native {
    use tauri::WebviewWindow;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::*;

    pub fn foreground() -> isize {
        unsafe { GetForegroundWindow().0 as isize }
    }

    pub fn is_ours(hwnd: isize) -> bool {
        if hwnd == 0 {
            return true;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(HWND(hwnd as _), Some(&mut pid)) };
        pid == std::process::id()
    }

    pub fn window_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
        if hwnd == 0 {
            return None;
        }
        let mut r = RECT::default();
        unsafe { GetWindowRect(HWND(hwnd as _), &mut r).ok()? };
        Some((r.left, r.top, r.right, r.bottom))
    }

    pub fn set_foreground(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            let h = HWND(hwnd as _);
            if IsWindow(Some(h)).as_bool() {
                let _ = SetForegroundWindow(h);
            }
        }
    }

    pub fn force_foreground(win: &WebviewWindow) {
        if let Ok(h) = win.hwnd() {
            unsafe {
                let h = HWND(h.0 as _);
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
                let _ = SetForegroundWindow(h);
            }
        }
    }

    pub fn show_no_activate(win: &WebviewWindow) {
        if let Ok(h) = win.hwnd() {
            unsafe {
                let h = HWND(h.0 as _);
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    h,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    }
}

#[cfg(not(windows))]
mod native {
    use tauri::WebviewWindow;
    pub fn foreground() -> isize { 0 }
    pub fn is_ours(_: isize) -> bool { true }
    pub fn window_rect(_: isize) -> Option<(i32, i32, i32, i32)> { None }
    pub fn set_foreground(_: isize) {}
    pub fn force_foreground(_: &WebviewWindow) {}
    pub fn show_no_activate(w: &WebviewWindow) { let _ = w.show(); }
}
