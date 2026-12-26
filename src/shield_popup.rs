//! Professional Brave-style FiB Shields popover (`WS_POPUP` + Direct2D).
//!
//! Opens below the toolbar's Shield icon: displays live per-site and total
//! blocked counts, a big Shields UP/DOWN power toggle for the current site,
//! Aggressive vs Standard mode switch, Cookie Banner switch, and a live list
//! of blocked ad & tracker domains.

use std::sync::{Mutex, Once};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{BeginPaint, ClientToScreen, EndPaint, InvalidateRect, PAINTSTRUCT},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::VK_ESCAPE,
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    design::Palette,
    gfx::{Align, Color, Font, RectF, Surface},
};

const POPUP_CLASS: PCWSTR = w!("FiBShieldPopup");
const POPUP_W_DIP: f32 = 316.0;
const POPUP_H_DIP: f32 = 408.0;

/// Posted to `App` when the user clicks a toggle inside FiB Shields.
pub const WM_APP_SHIELD_CMD: u32 = WM_APP + 160;

#[derive(Clone, Copy, Debug)]
pub enum ShieldCmd {
    ToggleSite = 1,
    ToggleAggressive = 2,
    ToggleCookies = 3,
}

#[derive(Clone, Debug, Default)]
pub struct ShieldSnapshot {
    pub site: String,
    pub shields_up: bool,
    pub aggressive: bool,
    pub cookies_blocked: bool,
    pub site_blocked: u64,
    pub total_blocked: u64,
    pub rules_count: usize,
    pub blocked_hosts: Vec<String>,
}

static SHARED: Mutex<ShieldSnapshot> = Mutex::new(ShieldSnapshot {
    site: String::new(),
    shields_up: true,
    aggressive: true,
    cookies_blocked: true,
    site_blocked: 0,
    total_blocked: 0,
    rules_count: 0,
    blocked_hosts: Vec::new(),
});
static ACTIVE_POPUP: Mutex<isize> = Mutex::new(0);
static CLASS_INIT: Once = Once::new();

pub fn update_snapshot(snap: ShieldSnapshot) {
    if let Ok(mut s) = SHARED.lock() {
        *s = snap;
    }
    if let Ok(raw) = ACTIVE_POPUP.lock()
        && *raw != 0
    {
        unsafe {
            let _ = InvalidateRect(Some(HWND(*raw as *mut _)), None, false);
        }
    }
}

pub fn close_if_open() {
    if let Ok(raw) = ACTIVE_POPUP.lock()
        && *raw != 0
    {
        unsafe {
            let _ = DestroyWindow(HWND(*raw as *mut _));
        }
    }
}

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
    surface: Surface,
}

struct Rects {
    power_card: RectF,
    stat_left: RectF,
    stat_right: RectF,
    mode_row: RectF,
    cookie_row: RectF,
    list_box: RectF,
}

impl PopupState {
    fn rects(&self, w: f32, h: f32) -> Rects {
        let s = self.scale;
        let pad = 14.0 * s;
        let power_card = RectF::new(pad, pad + 26.0 * s, w - pad, pad + 72.0 * s);

        let stat_top = power_card.bottom + 10.0 * s;
        let stat_h = 54.0 * s;
        let mid = w * 0.5;
        let stat_left = RectF::new(pad, stat_top, mid - 4.0 * s, stat_top + stat_h);
        let stat_right = RectF::new(mid + 4.0 * s, stat_top, w - pad, stat_top + stat_h);

        let mode_top = stat_left.bottom + 10.0 * s;
        let row_h = 34.0 * s;
        let mode_row = RectF::new(pad, mode_top, w - pad, mode_top + row_h);
        let cookie_row = RectF::new(pad, mode_row.bottom + 6.0 * s, w - pad, mode_row.bottom + 6.0 * s + row_h);

        let list_top = cookie_row.bottom + 12.0 * s;
        let list_box = RectF::new(pad, list_top, w - pad, (h - pad).max(list_top + 40.0 * s));

        Rects { power_card, stat_left, stat_right, mode_row, cookie_row, list_box }
    }
}

fn contains(r: RectF, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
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
                let (fx, fy) = (x as f32, y as f32);
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let r = st.rects(rc.right as f32, rc.bottom as f32);
                let cmd = if contains(r.power_card, fx, fy) {
                    Some(ShieldCmd::ToggleSite)
                } else if contains(r.mode_row, fx, fy) {
                    Some(ShieldCmd::ToggleAggressive)
                } else if contains(r.cookie_row, fx, fy) {
                    Some(ShieldCmd::ToggleCookies)
                } else {
                    None
                };
                if let Some(c) = cmd {
                    unsafe {
                        let _ = PostMessageW(Some(st.owner), WM_APP_SHIELD_CMD, WPARAM(c as usize), LPARAM(0));
                    }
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
                let r = st.rects(w, h);
                let snap = SHARED.lock().map(|g| g.clone()).unwrap_or_default();
                let muted_col = Color::from(pal.ink).with_alpha(0.62);
                let white = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

                st.surface.paint(hdc, rc, |g| {
                    let full = RectF::new(0.0, 0.0, w, h);
                    g.fill(full, pal.chrome);
                    g.outline(full.inset(0.5, 0.5), 10.0 * s, 1.0, pal.line);

                    // Header
                    let title_r = RectF::new(14.0 * s, 10.0 * s, w * 0.52, 34.0 * s);
                    let site_r = RectF::new(w * 0.45, 10.0 * s, w - 14.0 * s, 34.0 * s);
                    g.text("FiB Shields", title_r, Font::new(13.5 * s, 700, Align::Leading), pal.ink);
                    let site_lbl = if snap.site.is_empty() { "Browser" } else { snap.site.as_str() };
                    g.text(site_lbl, site_r, Font::new(11.5 * s, 500, Align::Trailing), muted_col);

                    // Power toggle card
                    let power_bg = if snap.shields_up {
                        Color::from(pal.accent).with_alpha(0.16)
                    } else {
                        Color::from(pal.field)
                    };
                    g.round(r.power_card, 8.0 * s, power_bg);
                    g.outline(r.power_card, 8.0 * s, 1.0, if snap.shields_up { pal.accent } else { pal.line });
                    let status_txt = if snap.shields_up { "Shields are UP" } else { "Shields are DOWN" };
                    let p_left = RectF::new(r.power_card.left + 12.0 * s, r.power_card.top, r.power_card.right - 68.0 * s, r.power_card.bottom);
                    g.text(status_txt, p_left, Font::new(13.0 * s, 600, Align::Leading), if snap.shields_up { pal.accent } else { pal.ink });

                    // Pill switch
                    let pill = RectF::new(r.power_card.right - 54.0 * s, r.power_card.center().1 - 11.0 * s, r.power_card.right - 12.0 * s, r.power_card.center().1 + 11.0 * s);
                    g.round(pill, 11.0 * s, if snap.shields_up { pal.accent } else { pal.line });
                    let knob_x = if snap.shields_up { pill.right - 11.0 * s } else { pill.left + 11.0 * s };
                    let kr = 8.0 * s;
                    g.round(RectF::new(knob_x - kr, pill.center().1 - kr, knob_x + kr, pill.center().1 + kr), kr, white);

                    // Stat cards
                    let draw_stat = |rect: RectF, num: u64, lbl: &str| {
                        g.round(rect, 8.0 * s, pal.field);
                        g.outline(rect, 8.0 * s, 1.0, pal.line);
                        let n_r = RectF::new(rect.left + 10.0 * s, rect.top + 6.0 * s, rect.right - 10.0 * s, rect.top + 30.0 * s);
                        let l_r = RectF::new(rect.left + 10.0 * s, rect.top + 30.0 * s, rect.right - 10.0 * s, rect.bottom - 4.0 * s);
                        g.text(&num.to_string(), n_r, Font::new(18.0 * s, 700, Align::Leading), pal.accent);
                        g.text(lbl, l_r, Font::new(10.5 * s, 400, Align::Leading), muted_col);
                    };
                    draw_stat(r.stat_left, snap.site_blocked, "Blocked on this site");
                    draw_stat(r.stat_right, snap.total_blocked, "Total blocked");

                    // Toggle rows
                    let draw_row = |rect: RectF, left: &str, right: &str, on: bool| {
                        g.round(rect, 7.0 * s, pal.field);
                        g.outline(rect, 7.0 * s, 1.0, pal.line);
                        let lr = RectF::new(rect.left + 10.0 * s, rect.top, rect.right - 92.0 * s, rect.bottom);
                        let rr = RectF::new(rect.right - 90.0 * s, rect.top, rect.right - 10.0 * s, rect.bottom);
                        g.text(left, lr, Font::new(11.5 * s, 500, Align::Leading), pal.ink);
                        let rc: Color = if on { pal.accent.into() } else { muted_col };
                        g.text(right, rr, Font::new(11.5 * s, 600, Align::Trailing), rc);
                    };
                    draw_row(
                        r.mode_row,
                        "YT Ad-Skip & Anti-Fingerprint",
                        if snap.aggressive { "Aggressive" } else { "Standard" },
                        snap.aggressive,
                    );
                    draw_row(
                        r.cookie_row,
                        "Cookie Banners",
                        if snap.cookies_blocked { "Blocked" } else { "Allowed" },
                        snap.cookies_blocked,
                    );

                    // Blocked domains list
                    g.round(r.list_box, 8.0 * s, pal.field);
                    g.outline(r.list_box, 8.0 * s, 1.0, pal.line);
                    let hdr = RectF::new(r.list_box.left + 10.0 * s, r.list_box.top + 6.0 * s, r.list_box.right - 10.0 * s, r.list_box.top + 24.0 * s);
                    let hdr_txt = if snap.rules_count > 0 {
                        format!("Recently blocked  •  {}k+ rules", snap.rules_count / 1000)
                    } else {
                        "Recently blocked".to_string()
                    };
                    g.text(&hdr_txt, hdr, Font::new(10.5 * s, 600, Align::Leading), muted_col);

                    let body = RectF::new(r.list_box.left + 10.0 * s, hdr.bottom + 2.0 * s, r.list_box.right - 10.0 * s, r.list_box.bottom - 6.0 * s);
                    g.clip(body, |g| {
                        if snap.blocked_hosts.is_empty() {
                            g.text("No ads or trackers detected yet on this site.", body, Font::new(11.0 * s, 400, Align::Center), muted_col);
                            return;
                        }
                        let row_h = 20.0 * s;
                        for (i, host) in snap.blocked_hosts.iter().enumerate() {
                            let y = body.top + i as f32 * row_h;
                            if y + row_h > body.bottom {
                                break;
                            }
                            let rr = RectF::new(body.left, y, body.right, y + row_h);
                            g.text(&format!("•  {host}"), rr, Font::new(11.0 * s, 400, Align::Leading), pal.ink);
                        }
                    });
                });
            }
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            if let Ok(mut raw) = ACTIVE_POPUP.lock()
                && *raw == hwnd.0 as isize
            {
                *raw = 0;
            }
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

pub fn open(owner: HWND, anchor_client: RECT, palette: Palette, scale: f32, snap: ShieldSnapshot) -> Option<HWND> {
    if ACTIVE_POPUP.lock().is_ok_and(|raw| *raw != 0) {
        close_if_open();
        return None;
    }
    ensure_class();
    update_snapshot(snap);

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
    let state = Box::new(PopupState { owner, palette, scale, surface: Surface::default() });
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        if let Ok(mut raw) = ACTIVE_POPUP.lock() {
            *raw = hwnd.0 as isize;
        }
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    Some(hwnd)
}
