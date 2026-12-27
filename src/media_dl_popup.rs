//! Built-in FiB Media Downloader Extension popover (`WS_POPUP` + Direct2D).
//!
//! Supports:
//! - Choosing any save folder on PC (or USB-connected phone) via Windows Folder Picker
//! - Downloading YouTube Music (MP3), YouTube Video (MP4 HD), Instagram Reels,
//!   and TikTok Reels (No Watermark)
//! - Instant Wi-Fi Phone Transfer: click "Phone" on any downloaded file to
//!   render a scannable QR code that downloads the file straight to your phone!

use std::sync::{Mutex, Once};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{BeginPaint, ClientToScreen, EndPaint, InvalidateRect, PAINTSTRUCT},
        System::{
            DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
            LibraryLoader::GetModuleHandleW,
            Memory::{GlobalLock, GlobalUnlock},
        },
        UI::{
            Input::KeyboardAndMouse::{GetKeyState, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_RETURN},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    design::Palette,
    gfx::{Align, Color, Font, RectF, Surface},
    media_dl::{self, DownloadMode, FinishedItem, PhoneShare, WM_APP_MEDIA_DL_CMD},
};

const POPUP_CLASS: PCWSTR = w!("FiBMediaDownloaderPopup");
const POPUP_W_DIP: f32 = 382.0;
const POPUP_H_DIP: f32 = 468.0;
const TIMER_REFRESH: usize = 0x444C;

#[derive(Clone, Debug, Default)]
pub struct MediaDlSnapshot {
    pub current_tab_url: String,
    pub last_url: String,
    pub save_dir: String,
    pub ask_every_time: bool,
    pub downloading: bool,
    pub percent: f32,
    pub status: String,
    pub is_error: bool,
    pub finished: Vec<FinishedItem>,
    pub phone_share: Option<PhoneShare>,
}

#[derive(Clone, Debug)]
pub enum MediaDlCmd {
    Start { url: String, mode: DownloadMode },
    ChooseFolder,
    ToggleAskEveryTime,
    OpenFolder,
    RevealFile(String),
    ShareToPhone(String),
    ClosePhoneShare,
}

static SHARED_SNAP: Mutex<MediaDlSnapshot> = Mutex::new(MediaDlSnapshot {
    current_tab_url: String::new(),
    last_url: String::new(),
    save_dir: String::new(),
    ask_every_time: true,
    downloading: false,
    percent: 0.0,
    status: String::new(),
    is_error: false,
    finished: Vec::new(),
    phone_share: None,
});
static CMD_QUEUE: Mutex<Vec<MediaDlCmd>> = Mutex::new(Vec::new());
static ACTIVE_POPUP: Mutex<isize> = Mutex::new(0);
static CLASS_INIT: Once = Once::new();

pub fn update_snapshot(snap: MediaDlSnapshot) {
    if let Ok(mut s) = SHARED_SNAP.lock() {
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

pub fn drain_commands() -> Vec<MediaDlCmd> {
    CMD_QUEUE.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
}

pub fn is_open() -> bool {
    ACTIVE_POPUP.lock().is_ok_and(|raw| *raw != 0)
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

fn send_cmd(owner: HWND, cmd: MediaDlCmd) {
    if let Ok(mut q) = CMD_QUEUE.lock() {
        q.push(cmd);
    }
    unsafe {
        let _ = PostMessageW(Some(owner), WM_APP_MEDIA_DL_CMD, WPARAM(0), LPARAM(0));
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
    input: String,
    input_focused: bool,
    scroll: f32,
    surface: Surface,
}

struct LayoutRects {
    ask_btn: RectF,
    choose_btn: RectF,
    folder_btn: RectF,
    back_btn: RectF,
    input: RectF,
    paste_btn: RectF,
    tab_btn: RectF,
    music_btn: RectF,
    video_btn: RectF,
    reel_btn: RectF,
    progress_bar: RectF,
    list: RectF,
    row_h: f32,
}

impl PopupState {
    fn rects(&self, w: f32, h: f32) -> LayoutRects {
        let s = self.scale;
        let pad = 14.0 * s;

        let folder_btn = RectF::new(w - pad - 48.0 * s, pad - 2.0 * s, w - pad, pad + 20.0 * s);
        let choose_btn = RectF::new(
            folder_btn.left - 4.0 * s - 56.0 * s,
            pad - 2.0 * s,
            folder_btn.left - 4.0 * s,
            pad + 20.0 * s,
        );
        let ask_btn = RectF::new(
            choose_btn.left - 4.0 * s - 56.0 * s,
            pad - 2.0 * s,
            choose_btn.left - 4.0 * s,
            pad + 20.0 * s,
        );
        let back_btn = RectF::new(w - pad - 60.0 * s, pad - 2.0 * s, w - pad, pad + 20.0 * s);

        // Save-to path sits cleanly between header and URL input
        let row1_top = pad + 44.0 * s;
        let row1_h = 30.0 * s;
        let tab_w = 42.0 * s;
        let paste_w = 50.0 * s;
        let tab_btn = RectF::new(w - pad - tab_w, row1_top, w - pad, row1_top + row1_h);
        let paste_btn = RectF::new(
            tab_btn.left - 5.0 * s - paste_w,
            row1_top,
            tab_btn.left - 5.0 * s,
            row1_top + row1_h,
        );
        let input = RectF::new(pad, row1_top, (paste_btn.left - 6.0 * s).max(pad + 60.0 * s), row1_top + row1_h);

        // 2-up row: Music MP3 | Video MP4
        let mode_top = row1_top + row1_h + 24.0 * s;
        let mode_h = 34.0 * s;
        let gap = 8.0 * s;
        let half_w = (w - pad * 2.0 - gap) * 0.5;
        let music_btn = RectF::new(pad, mode_top, pad + half_w, mode_top + mode_h);
        let video_btn = RectF::new(music_btn.right + gap, mode_top, w - pad, mode_top + mode_h);

        // Full-width row: Reel / TikTok (No Watermark)
        let reel_top = mode_top + mode_h + 8.0 * s;
        let reel_btn = RectF::new(pad, reel_top, w - pad, reel_top + mode_h);

        // Progress bar
        let prog_top = reel_btn.bottom + 14.0 * s;
        let progress_bar = RectF::new(pad, prog_top, w - pad, prog_top + 6.0 * s);

        // Recent downloads list
        let list_top = progress_bar.bottom + 36.0 * s;
        let list = RectF::new(pad, list_top, w - pad, (h - pad).max(list_top + 40.0 * s));
        let row_h = 38.0 * s;

        LayoutRects {
            ask_btn,
            choose_btn,
            folder_btn,
            back_btn,
            input,
            paste_btn,
            tab_btn,
            music_btn,
            video_btn,
            reel_btn,
            progress_bar,
            list,
            row_h,
        }
    }
}

fn read_clipboard_text(hwnd: HWND) -> Option<String> {
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return None;
        }
        let result = GetClipboardData(CF_UNICODETEXT).ok().and_then(|h| {
            let ptr = GlobalLock(windows::Win32::Foundation::HGLOBAL(h.0 as *mut _)) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 && len < 4096 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(windows::Win32::Foundation::HGLOBAL(h.0 as *mut _));
            Some(s)
        });
        let _ = CloseClipboard();
        result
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
        WM_TIMER => {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
                if st.input_focused && ctrl && vk == b'V' as u16 {
                    if let Some(clip) = read_clipboard_text(hwnd) {
                        st.input = clip.trim().to_string();
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    return LRESULT(0);
                }
                if st.input_focused && ctrl && vk == b'A' as u16 {
                    st.input.clear();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                if st.input_focused && vk == VK_BACK.0 {
                    st.input.pop();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                if st.input_focused && vk == VK_RETURN.0 {
                    let url = st.input.trim().to_string();
                    if !url.is_empty() {
                        let lower = url.to_ascii_lowercase();
                        let mode = if lower.contains("tiktok.com") || lower.contains("instagram.com") {
                            DownloadMode::ReelNoWatermark
                        } else {
                            DownloadMode::VideoMp4
                        };
                        send_cmd(st.owner, MediaDlCmd::Start { url, mode });
                    }
                    return LRESULT(0);
                }
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                if st.input_focused {
                    let ch = char::from_u32(wparam.0 as u32).unwrap_or('\0');
                    if !ch.is_control() && st.input.len() < 1024 {
                        st.input.push(ch);
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let r = st.rects(rc.right as f32, rc.bottom as f32);
                let s = st.scale;
                let in_qr = SHARED_SNAP.lock().is_ok_and(|g| g.phone_share.is_some());

                if in_qr {
                    if contains(r.back_btn, x, y) {
                        send_cmd(st.owner, MediaDlCmd::ClosePhoneShare);
                    }
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }

                if contains(r.ask_btn, x, y) {
                    send_cmd(st.owner, MediaDlCmd::ToggleAskEveryTime);
                } else if contains(r.choose_btn, x, y) {
                    send_cmd(st.owner, MediaDlCmd::ChooseFolder);
                } else if contains(r.folder_btn, x, y) {
                    send_cmd(st.owner, MediaDlCmd::OpenFolder);
                } else if contains(r.input, x, y) {
                    st.input_focused = true;
                } else if contains(r.paste_btn, x, y) {
                    if let Some(clip) = read_clipboard_text(hwnd) {
                        st.input = clip.trim().to_string();
                        st.input_focused = true;
                    }
                } else if contains(r.tab_btn, x, y) {
                    if let Ok(snap) = SHARED_SNAP.lock()
                        && !snap.current_tab_url.is_empty()
                    {
                        st.input = snap.current_tab_url.clone();
                        st.input_focused = true;
                    }
                } else if contains(r.music_btn, x, y) {
                    st.input_focused = false;
                    let url = st.input.trim().to_string();
                    send_cmd(st.owner, MediaDlCmd::Start { url, mode: DownloadMode::MusicMp3 });
                } else if contains(r.video_btn, x, y) {
                    st.input_focused = false;
                    let url = st.input.trim().to_string();
                    send_cmd(st.owner, MediaDlCmd::Start { url, mode: DownloadMode::VideoMp4 });
                } else if contains(r.reel_btn, x, y) {
                    st.input_focused = false;
                    let url = st.input.trim().to_string();
                    send_cmd(st.owner, MediaDlCmd::Start { url, mode: DownloadMode::ReelNoWatermark });
                } else if contains(r.list, x, y) {
                    st.input_focused = false;
                    let idx = ((y - r.list.top + st.scroll) / r.row_h).floor() as isize;
                    if idx >= 0
                        && let Ok(snap) = SHARED_SNAP.lock()
                        && let Some(item) = snap.finished.get(idx as usize)
                    {
                        let top = r.list.top + idx as f32 * r.row_h - st.scroll;
                        let bottom = top + r.row_h;
                        let row_right = r.list.right - 4.0 * s;
                        let open_left = row_right - 46.0 * s;
                        let phone_right = open_left - 5.0 * s;
                        let phone_left = phone_right - 52.0 * s;
                        let phone_rect = RectF::new(phone_left, top, phone_right, bottom);
                        if contains(phone_rect, x, y) {
                            send_cmd(st.owner, MediaDlCmd::ShareToPhone(item.path.clone()));
                        } else {
                            send_cmd(st.owner, MediaDlCmd::RevealFile(item.path.clone()));
                        }
                    }
                } else {
                    st.input_focused = false;
                }
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                let delta = ((wparam.0 >> 16) as i16) as f32 / 120.0;
                let count = SHARED_SNAP.lock().map(|s| s.finished.len()).unwrap_or(0) as f32;
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let r = st.rects(rc.right as f32, rc.bottom as f32);
                let max_scroll = (count * r.row_h - r.list.height()).max(0.0);
                st.scroll = (st.scroll - delta * r.row_h * 1.5).clamp(0.0, max_scroll);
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
                let (w, h) = (rc.right.max(1) as f32, rc.bottom.max(1) as f32);
                let snap = SHARED_SNAP.lock().map(|s| s.clone()).unwrap_or_default();
                let s = st.scale;
                let pal = st.palette;
                let r = st.rects(w, h);
                let pad = 14.0 * s;
                let input_text = st.input.clone();
                let input_focused = st.input_focused;
                let scroll = st.scroll;
                let muted_col = Color::from(pal.ink).with_alpha(0.60);
                let white = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
                let black = Color { r: 0.05, g: 0.05, b: 0.06, a: 1.0 };
                let err_col = Color { r: 0.90, g: 0.28, b: 0.28, a: 1.0 };

                st.surface.paint(hdc, rc, |g| {
                    let full = RectF::new(0.0, 0.0, w, h);
                    g.fill(full, pal.chrome);
                    g.outline(full.inset(0.5, 0.5), 10.0 * s, 1.0, pal.line);

                    // --- Phone QR Code Transfer View ---
                    if let Some(share) = &snap.phone_share {
                        g.text(
                            "Send to Phone (Wi-Fi)",
                            RectF::new(pad, pad - 2.0 * s, r.back_btn.left - 8.0 * s, pad + 20.0 * s),
                            Font::new(13.0 * s, 600, Align::Leading),
                            pal.ink,
                        );
                        g.round(r.back_btn, 5.0 * s, pal.field);
                        g.outline(r.back_btn, 5.0 * s, 1.0, pal.line);
                        g.text("Back", r.back_btn, Font::new(11.0 * s, 500, Align::Center), pal.ink);

                        // Scannable QR card (white background + crisp black modules)
                        let card_size = 248.0 * s;
                        let card_left = (w - card_size) * 0.5;
                        let card_top = pad + 42.0 * s;
                        let card = RectF::new(card_left, card_top, card_left + card_size, card_top + card_size);
                        g.round(card, 12.0 * s, white);
                        g.outline(card, 12.0 * s, 1.0, pal.line);

                        if share.qr_size > 0 {
                            let quiet = 16.0 * s;
                            let avail = card_size - quiet * 2.0;
                            let cell = (avail / share.qr_size as f32).floor().max(1.0);
                            let total = cell * share.qr_size as f32;
                            let ox = card_left + (card_size - total) * 0.5;
                            let oy = card_top + (card_size - total) * 0.5;
                            for row in 0..share.qr_size {
                                for col in 0..share.qr_size {
                                    if share.qr_dark.get(row * share.qr_size + col).copied().unwrap_or(false) {
                                        let rx = ox + col as f32 * cell;
                                        let ry = oy + row as f32 * cell;
                                        g.fill(RectF::new(rx, ry, rx + cell, ry + cell), black);
                                    }
                                }
                            }
                        }

                        // Filename + URL + Hint
                        let fn_top = card.bottom + 14.0 * s;
                        g.text(
                            &share.file_name,
                            RectF::new(pad, fn_top, w - pad, fn_top + 20.0 * s),
                            Font::new(12.0 * s, 600, Align::Center),
                            pal.ink,
                        );
                        g.text(
                            "Point your phone camera at the QR code (same Wi-Fi)",
                            RectF::new(pad, fn_top + 22.0 * s, w - pad, fn_top + 40.0 * s),
                            Font::new(11.0 * s, 400, Align::Center),
                            muted_col,
                        );
                        let url_box = RectF::new(pad, fn_top + 46.0 * s, w - pad, fn_top + 74.0 * s);
                        g.round(url_box, 6.0 * s, pal.field);
                        g.outline(url_box, 6.0 * s, 1.0, pal.line);
                        g.text(&share.url, url_box, Font::new(11.0 * s, 500, Align::Center), pal.accent);
                        return;
                    }

                    // --- Main Downloader View ---
                    g.text(
                        "FiB Downloader",
                        RectF::new(pad, pad - 2.0 * s, r.ask_btn.left - 6.0 * s, pad + 20.0 * s),
                        Font::new(12.5 * s, 600, Align::Leading),
                        pal.ink,
                    );

                    // Ask ON/OFF, Choose..., & Folder buttons
                    let ask_bg = if snap.ask_every_time { pal.accent } else { pal.field };
                    let ask_fg: Color = if snap.ask_every_time { white } else { pal.ink.into() };
                    g.round(r.ask_btn, 5.0 * s, ask_bg);
                    if !snap.ask_every_time {
                        g.outline(r.ask_btn, 5.0 * s, 1.0, pal.line);
                    }
                    g.text(
                        if snap.ask_every_time { "Ask: ON" } else { "Ask: OFF" },
                        r.ask_btn,
                        Font::new(10.0 * s, 600, Align::Center),
                        ask_fg,
                    );

                    g.round(r.choose_btn, 5.0 * s, pal.field);
                    g.outline(r.choose_btn, 5.0 * s, 1.0, pal.line);
                    g.text("Choose…", r.choose_btn, Font::new(10.0 * s, 500, Align::Center), pal.ink);

                    g.round(r.folder_btn, 5.0 * s, pal.field);
                    g.outline(r.folder_btn, 5.0 * s, 1.0, pal.line);
                    g.text("Folder", r.folder_btn, Font::new(10.0 * s, 500, Align::Center), pal.ink);

                    // Current save path line
                    let dir_rect = RectF::new(pad, pad + 22.0 * s, w - pad, pad + 38.0 * s);
                    let dir_label = if snap.ask_every_time {
                        "Ask where to save on every download (or turn Ask OFF / change in Settings)".to_string()
                    } else if snap.save_dir.is_empty() {
                        "Save to: Downloads\\FiB Media".to_string()
                    } else {
                        format!("Save to: {}", snap.save_dir)
                    };
                    g.text(&dir_label, dir_rect, Font::new(10.0 * s, 400, Align::Leading), muted_col);

                    // URL input box
                    g.round(r.input, 6.0 * s, pal.field);
                    g.outline(
                        r.input,
                        6.0 * s,
                        if input_focused { 1.5 } else { 1.0 },
                        if input_focused { pal.accent } else { pal.line },
                    );
                    let disp = if input_text.is_empty() && !input_focused {
                        "Paste YouTube, Instagram, or TikTok URL…".to_string()
                    } else if input_focused {
                        format!("{input_text}|")
                    } else {
                        input_text.clone()
                    };
                    let in_col: Color = if input_text.is_empty() && !input_focused { muted_col } else { pal.ink.into() };
                    g.text(&disp, r.input.inset(8.0 * s, 0.0), Font::new(11.0 * s, 400, Align::Leading), in_col);

                    // Paste & Tab buttons
                    for (btn, label) in [(r.paste_btn, "Paste"), (r.tab_btn, "Tab")] {
                        g.round(btn, 6.0 * s, pal.field);
                        g.outline(btn, 6.0 * s, 1.0, pal.line);
                        g.text(label, btn, Font::new(11.0 * s, 500, Align::Center), pal.ink);
                    }

                    // Detected platform subtitle
                    let plat_rect = RectF::new(pad, r.input.bottom + 5.0 * s, w - pad, r.input.bottom + 20.0 * s);
                    let plat_label = if input_text.trim().is_empty() {
                        "Supports YouTube, Shorts, Instagram Reels & TikTok (no watermark)".to_string()
                    } else {
                        format!("Detected: {}", media_dl::detect_platform(&input_text))
                    };
                    g.text(&plat_label, plat_rect, Font::new(10.5 * s, 400, Align::Leading), muted_col);

                    // Action buttons
                    let draw_action = |rect: RectF, label: &str, primary: bool| {
                        let bg = if snap.downloading {
                            pal.field
                        } else if primary {
                            pal.accent
                        } else {
                            pal.field
                        };
                        let fg: Color = if snap.downloading {
                            muted_col
                        } else if primary {
                            white
                        } else {
                            pal.ink.into()
                        };
                        g.round(rect, 7.0 * s, bg);
                        if !primary || snap.downloading {
                            g.outline(rect, 7.0 * s, 1.0, pal.line);
                        }
                        g.text(label, rect, Font::new(11.5 * s, 600, Align::Center), fg);
                    };

                    draw_action(r.music_btn, "♫  Music (MP3)", false);
                    draw_action(r.video_btn, "▶  Video (MP4 HD)", false);
                    draw_action(r.reel_btn, "✦  Reel / TikTok (No Watermark)", true);

                    // Progress track
                    g.round(r.progress_bar, 3.0 * s, pal.line);
                    let frac = (snap.percent / 100.0).clamp(0.0, 1.0);
                    if frac > 0.0 {
                        let fill = RectF::new(
                            r.progress_bar.left,
                            r.progress_bar.top,
                            r.progress_bar.left + r.progress_bar.width() * frac,
                            r.progress_bar.bottom,
                        );
                        g.round(fill, 3.0 * s, pal.accent);
                    }

                    // Status line
                    let status_rect = RectF::new(
                        pad,
                        r.progress_bar.bottom + 5.0 * s,
                        w - pad,
                        r.progress_bar.bottom + 22.0 * s,
                    );
                    let status_text = if snap.status.is_empty() {
                        "Ready — click Choose… for PC folder or Phone for QR transfer".to_string()
                    } else {
                        snap.status.clone()
                    };
                    let status_color: Color = if snap.is_error {
                        err_col
                    } else if snap.downloading {
                        pal.accent.into()
                    } else {
                        muted_col
                    };
                    g.text(&status_text, status_rect, Font::new(10.5 * s, 400, Align::Leading), status_color);

                    // Section header for recent downloads
                    let sec_rect = RectF::new(pad, r.list.top - 16.0 * s, w - pad, r.list.top - 2.0 * s);
                    g.text(
                        "Recent downloads — Phone (Wi-Fi QR) or Open on PC",
                        sec_rect,
                        Font::new(10.0 * s, 400, Align::Leading),
                        muted_col,
                    );

                    // Downloads list container
                    g.round(r.list, 8.0 * s, pal.field);
                    g.outline(r.list, 8.0 * s, 1.0, pal.line);

                    g.clip(r.list.inset(2.0 * s, 2.0 * s), |g| {
                        if snap.finished.is_empty() {
                            g.text(
                                "No downloads yet — pick a mode above.",
                                r.list.inset(12.0 * s, 12.0 * s),
                                Font::new(11.0 * s, 400, Align::Center),
                                muted_col,
                            );
                            return;
                        }
                        for (i, item) in snap.finished.iter().enumerate() {
                            let top = r.list.top + i as f32 * r.row_h - scroll;
                            let bottom = top + r.row_h;
                            if bottom < r.list.top || top > r.list.bottom {
                                continue;
                            }
                            let row = RectF::new(r.list.left + 4.0 * s, top + 2.0 * s, r.list.right - 4.0 * s, bottom - 2.0 * s);
                            if i % 2 == 1 {
                                g.round(row, 4.0 * s, Color::from(pal.ink).with_alpha(0.05));
                            }
                            let open_badge = RectF::new(row.right - 44.0 * s, row.top + 6.0 * s, row.right - 4.0 * s, row.bottom - 6.0 * s);
                            let phone_badge = RectF::new(
                                open_badge.left - 5.0 * s - 50.0 * s,
                                row.top + 6.0 * s,
                                open_badge.left - 5.0 * s,
                                row.bottom - 6.0 * s,
                            );

                            g.round(phone_badge, 4.0 * s, pal.accent);
                            g.text("Phone", phone_badge, Font::new(10.0 * s, 600, Align::Center), white);

                            g.round(open_badge, 4.0 * s, pal.chrome);
                            g.outline(open_badge, 4.0 * s, 1.0, pal.line);
                            g.text("Open", open_badge, Font::new(10.0 * s, 500, Align::Center), pal.ink);

                            let name_rect = RectF::new(row.left + 8.0 * s, row.top + 2.0 * s, phone_badge.left - 8.0 * s, row.top + 18.0 * s);
                            g.text(&item.name, name_rect, Font::new(11.0 * s, 600, Align::Leading), pal.ink);

                            let sub_rect = RectF::new(row.left + 8.0 * s, row.top + 18.0 * s, phone_badge.left - 8.0 * s, row.bottom - 1.0 * s);
                            g.text(&item.mode_label, sub_rect, Font::new(9.5 * s, 400, Align::Leading), muted_col);
                        }
                    });
                });
            }
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_REFRESH);
            }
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

/// Opens the built-in Media Downloader Extension popup anchored below `anchor_client` in `owner`.
pub fn open(owner: HWND, anchor_client: RECT, palette: Palette, scale: f32, snap: MediaDlSnapshot) -> Option<HWND> {
    if is_open() {
        close_if_open();
        return None;
    }
    ensure_class();
    let initial_input = if media_dl::is_supported_media_url(&snap.current_tab_url) {
        snap.current_tab_url.clone()
    } else if !snap.last_url.is_empty() {
        snap.last_url.clone()
    } else {
        snap.current_tab_url.clone()
    };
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
    let state = Box::new(PopupState {
        owner,
        palette,
        scale,
        input: initial_input,
        input_focused: false,
        scroll: 0.0,
        surface: Surface::default(),
    });
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        if let Ok(mut raw) = ACTIVE_POPUP.lock() {
            *raw = hwnd.0 as isize;
        }
        let _ = SetTimer(Some(hwnd), TIMER_REFRESH, 300, None);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    Some(hwnd)
}
