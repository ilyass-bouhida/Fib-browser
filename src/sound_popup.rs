//! Native Direct2D 0%-100% per-window volume slider popup.
//!
//! Opens below the toolbar's speaker icon on left-click, lets the user drag
//! smoothly to any exact percentage from 0% to 100% (or toggle mute), and
//! closes automatically on Escape or clicking outside.

use std::sync::Once;

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{BeginPaint, ClientToScreen, EndPaint, InvalidateRect, PAINTSTRUCT},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    design::Palette,
    gfx::{Align, Color, Font, RectF, Surface},
};

const POPUP_CLASS: PCWSTR = w!("FiBSoundPopup");
const POPUP_W_DIP: f32 = 224.0;
const POPUP_H_DIP: f32 = 76.0;

/// Posted to the owner window whenever the user changes volume or mute.
/// `wparam` = volume (0..=100), `lparam` = 1 if muted else 0.
pub const WM_APP_SOUND_CHANGE: u32 = WM_APP + 46;

static CLASS_INIT: Once = Once::new();

fn ensure_class() {
    CLASS_INIT.call_once(|| unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(popup_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: POPUP_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
}

struct PopupState {
    owner: HWND,
    palette: Palette,
    scale: f32,
    volume: u8,
    muted: bool,
    dragging: bool,
    surface: Surface,
}

impl PopupState {
    fn rects(&self, w: f32, h: f32) -> (RectF, RectF, RectF) {
        let s = self.scale;
        let pad = 12.0 * s;
        let mute_w = 54.0 * s;
        let top_h = 24.0 * s;
        let mute_btn = RectF::new(w - pad - mute_w, pad, w - pad, pad + top_h);
        let label_r = RectF::new(pad, pad, mute_btn.left - 8.0 * s, pad + top_h);
        let slider = RectF::new(pad, h - pad - 22.0 * s, w - pad, h - pad);
        (label_r, mute_btn, slider)
    }

    fn set_from_x(&mut self, hwnd: HWND, x: i32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        let (_, _, slider) = self.rects(rc.right as f32, rc.bottom as f32);
        let frac = ((x as f32 - slider.left) / slider.width().max(1.0)).clamp(0.0, 1.0);
        let pct = (frac * 100.0).round() as u8;
        let muted = pct == 0;
        if pct != self.volume || muted != self.muted {
            self.volume = pct;
            self.muted = muted;
            self.notify_owner();
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    fn notify_owner(&self) {
        unsafe {
            let _ = PostMessageW(
                Some(self.owner),
                WM_APP_SOUND_CHANGE,
                WPARAM(self.volume as usize),
                LPARAM(isize::from(self.muted)),
            );
        }
    }
}

unsafe fn state_ptr(hwnd: HWND) -> *mut PopupState {
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PopupState }
}

unsafe extern "system" fn popup_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONDOWN => {
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let (_, mute_btn, slider) = st.rects(rc.right as f32, rc.bottom as f32);
                let (fx, fy) = (x as f32, y as f32);
                if fx >= mute_btn.left && fx <= mute_btn.right && fy >= mute_btn.top && fy <= mute_btn.bottom {
                    st.muted = !st.muted;
                    if !st.muted && st.volume == 0 {
                        st.volume = 50;
                    }
                    st.notify_owner();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                } else if fy >= slider.top - 8.0 * st.scale && fy <= slider.bottom + 8.0 * st.scale {
                    st.dragging = true;
                    unsafe {
                        SetCapture(hwnd);
                    }
                    st.set_from_x(hwnd, x);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                if st.dragging {
                    let left_down = wparam.0 & 0x0001 != 0;
                    if !left_down {
                        st.dragging = false;
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    } else {
                        let x = (lparam.0 & 0xFFFF) as i16 as i32;
                        st.set_from_x(hwnd, x);
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                if st.dragging {
                    st.dragging = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                let step = if delta > 0 { 5i32 } else { -5i32 };
                let next = (st.volume as i32 + step).clamp(0, 100) as u8;
                st.volume = next;
                st.muted = next == 0;
                st.notify_owner();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let (w, h) = (rc.right as f32, rc.bottom as f32);
                let s = st.scale;
                let pal = st.palette;
                let (label_r, mute_btn, slider) = st.rects(w, h);
                let vol = st.volume;
                let muted = st.muted;
                st.surface.paint(hdc, rc, |g| {
                    let full = RectF::new(0.0, 0.0, w, h);
                    g.fill(full, pal.chrome);
                    g.outline(full.inset(0.5, 0.5), 8.0 * s, 1.0, pal.line);

                    let title = if muted { "Volume: Muted (0%)".to_string() } else { format!("Volume: {vol}%") };
                    g.text(&title, label_r, Font::new(12.5 * s, 600, Align::Leading), pal.ink);

                    // Mute toggle chip
                    g.round(mute_btn, 6.0 * s, if muted { pal.accent } else { pal.field });
                    if !muted {
                        g.outline(mute_btn, 6.0 * s, 1.0, pal.line);
                    }
                    let btn_col: Color =
                        if muted { Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } } else { pal.ink.into() };
                    g.text(if muted { "Unmute" } else { "Mute" }, mute_btn, Font::new(11.0 * s, 500, Align::Center), btn_col);

                    // 0% - 100% slider track
                    let (_, cy) = slider.center();
                    let th = 5.0 * s;
                    let track = RectF::new(slider.left, cy - th * 0.5, slider.right, cy + th * 0.5);
                    g.round(track, th * 0.5, pal.line);
                    let frac = if muted { 0.0 } else { vol as f32 / 100.0 };
                    let fx = track.left + track.width() * frac;
                    if fx > track.left {
                        g.round(RectF::new(track.left, track.top, fx, track.bottom), th * 0.5, pal.accent);
                    }
                    let r = 7.0 * s;
                    g.round(RectF::new(fx - r, cy - r, fx + r, cy + r), r, pal.accent);
                });
            }
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut PopupState };
            if !ptr.is_null() {
                unsafe {
                    drop(Box::from_raw(ptr));
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Opens the 0%-100% volume slider popup anchored below `anchor_client` in `owner`.
pub fn open(owner: HWND, anchor_client: RECT, palette: Palette, scale: f32, volume: u8, muted: bool) -> Option<HWND> {
    ensure_class();
    let w = (POPUP_W_DIP * scale).round() as i32;
    let h = (POPUP_H_DIP * scale).round() as i32;
    let mut pt = POINT { x: anchor_client.right, y: anchor_client.bottom + (4.0 * scale).round() as i32 };
    unsafe {
        let _ = ClientToScreen(owner, &mut pt);
    }
    let x = (pt.x - w).max(0);
    let y = pt.y;

    let hinstance = unsafe { GetModuleHandleW(None).ok()? };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            POPUP_CLASS,
            w!(""),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            w,
            h,
            Some(owner),
            None,
            Some(hinstance.into()),
            None,
        )
        .ok()?
    };
    let state = Box::new(PopupState {
        owner,
        palette,
        scale,
        volume,
        muted,
        dragging: false,
        surface: Surface::default(),
    });
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    Some(hwnd)
}
