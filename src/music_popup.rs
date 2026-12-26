//! Built-in FiB Music Extension popover (`WS_POPUP` + Direct2D).
//!
//! Opens directly below the toolbar's Music Note icon like a browser extension
//! popup (not a separate browser window). Supports pasting any YouTube playlist
//! link, ad-free background playback, seek bar, prev/play/next/shuffle/repeat,
//! 0%-100% volume slider, and a scrollable clickable track list.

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
            Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_RETURN},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    design::Palette,
    gfx::{Align, Color, Font, RectF, Surface},
    music::{Track, WM_APP_MUSIC_CMD},
};

const POPUP_CLASS: PCWSTR = w!("FiBMusicExtensionPopup");
const POPUP_W_DIP: f32 = 356.0;
const POPUP_H_DIP: f32 = 468.0;
const TIMER_REFRESH: usize = 0x4D50;

/// Snapshot of the player's current state rendered by the extension popup.
#[derive(Clone, Debug, Default)]
pub struct MusicSnapshot {
    pub playlist_url: String,
    pub status: String,
    pub tracks: Vec<Track>,
    pub current: Option<usize>,
    pub playing: bool,
    pub shuffle: bool,
    pub repeat: bool,
    pub volume: u8,
    pub current_secs: f64,
    pub duration_secs: f64,
}

/// Commands posted from the extension popup to `App`.
#[derive(Clone, Debug)]
pub enum MusicCmd {
    LoadPlaylist(String),
    TogglePlay,
    Prev,
    Next,
    ToggleShuffle,
    ToggleRepeat,
    PlayTrack(usize),
    Seek(f64),
    SetVolume(u8),
}

static SHARED_SNAP: Mutex<MusicSnapshot> = Mutex::new(MusicSnapshot {
    playlist_url: String::new(),
    status: String::new(),
    tracks: Vec::new(),
    current: None,
    playing: false,
    shuffle: false,
    repeat: false,
    volume: 100,
    current_secs: 0.0,
    duration_secs: 0.0,
});
static CMD_QUEUE: Mutex<Vec<MusicCmd>> = Mutex::new(Vec::new());
static ACTIVE_POPUP: Mutex<isize> = Mutex::new(0);
static CLASS_INIT: Once = Once::new();

pub fn update_snapshot(snap: MusicSnapshot) {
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

pub fn drain_commands() -> Vec<MusicCmd> {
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

fn send_cmd(owner: HWND, cmd: MusicCmd) {
    if let Ok(mut q) = CMD_QUEUE.lock() {
        q.push(cmd);
    }
    unsafe {
        let _ = PostMessageW(Some(owner), WM_APP_MUSIC_CMD, WPARAM(0), LPARAM(0));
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragMode {
    None,
    Seek,
    Volume,
}

struct PopupState {
    owner: HWND,
    palette: Palette,
    scale: f32,
    input: String,
    input_focused: bool,
    scroll: f32,
    drag: DragMode,
    surface: Surface,
}

struct LayoutRects {
    input: RectF,
    paste_btn: RectF,
    load_btn: RectF,
    seek: RectF,
    prev: RectF,
    play: RectF,
    next: RectF,
    shuffle: RectF,
    repeat: RectF,
    vol_slider: RectF,
    list: RectF,
    row_h: f32,
}

impl PopupState {
    fn rects(&self, w: f32, h: f32) -> LayoutRects {
        let s = self.scale;
        let pad = 12.0 * s;

        let row1_top = pad + 24.0 * s;
        let row1_h = 30.0 * s;
        let load_w = 50.0 * s;
        let paste_w = 50.0 * s;
        let load_btn = RectF::new(w - pad - load_w, row1_top, w - pad, row1_top + row1_h);
        let paste_btn = RectF::new(load_btn.left - 6.0 * s - paste_w, row1_top, load_btn.left - 6.0 * s, row1_top + row1_h);
        let input = RectF::new(pad, row1_top, (paste_btn.left - 6.0 * s).max(pad + 60.0 * s), row1_top + row1_h);

        let now_top = row1_top + row1_h + 12.0 * s;
        let seek_top = now_top + 42.0 * s;
        let seek = RectF::new(pad, seek_top, w - pad, seek_top + 18.0 * s);

        let ctrl_top = seek.bottom + 8.0 * s;
        let ctrl_h = 28.0 * s;
        let btn_w = 48.0 * s;
        let gap = 6.0 * s;
        let prev = RectF::new(pad, ctrl_top, pad + btn_w, ctrl_top + ctrl_h);
        let play = RectF::new(prev.right + gap, ctrl_top, prev.right + gap + 58.0 * s, ctrl_top + ctrl_h);
        let next = RectF::new(play.right + gap, ctrl_top, play.right + gap + btn_w, ctrl_top + ctrl_h);
        let repeat = RectF::new(w - pad - 44.0 * s, ctrl_top, w - pad, ctrl_top + ctrl_h);
        let shuffle = RectF::new(repeat.left - gap - 44.0 * s, ctrl_top, repeat.left - gap, ctrl_top + ctrl_h);

        let vol_top = ctrl_top + ctrl_h + 10.0 * s;
        let vol_slider = RectF::new(pad + 62.0 * s, vol_top, w - pad, vol_top + 18.0 * s);

        let list_top = vol_slider.bottom + 10.0 * s;
        let list = RectF::new(pad, list_top, w - pad, (h - pad).max(list_top + 40.0 * s));
        let row_h = 34.0 * s;

        LayoutRects { input, paste_btn, load_btn, seek, prev, play, next, shuffle, repeat, vol_slider, list, row_h }
    }

    fn apply_drag(&mut self, hwnd: HWND, x: i32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        let r = self.rects(rc.right as f32, rc.bottom as f32);
        match self.drag {
            DragMode::Seek => {
                let dur = SHARED_SNAP.lock().map(|s| s.duration_secs).unwrap_or(0.0);
                if dur > 0.0 {
                    let frac = ((x as f32 - r.seek.left) / r.seek.width().max(1.0)).clamp(0.0, 1.0) as f64;
                    send_cmd(self.owner, MusicCmd::Seek(dur * frac));
                }
            }
            DragMode::Volume => {
                let frac = ((x as f32 - r.vol_slider.left) / r.vol_slider.width().max(1.0)).clamp(0.0, 1.0);
                let pct = (frac * 100.0).round() as u8;
                send_cmd(self.owner, MusicCmd::SetVolume(pct));
            }
            DragMode::None => {}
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

fn fmt_time(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m:02}:{s:02}")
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
                        st.input.push_str(clip.trim());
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
                        send_cmd(st.owner, MusicCmd::LoadPlaylist(url));
                    }
                    return LRESULT(0);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CHAR => {
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                if st.input_focused
                    && let Some(ch) = char::from_u32(wparam.0 as u32)
                    && !ch.is_control()
                {
                    st.input.push(ch);
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
            }
            LRESULT(0)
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
                if contains(r.input, fx, fy) {
                    st.input_focused = true;
                } else if contains(r.paste_btn, fx, fy) {
                    if let Some(clip) = read_clipboard_text(hwnd) {
                        st.input = clip.trim().to_string();
                        st.input_focused = true;
                        if !st.input.is_empty() {
                            send_cmd(st.owner, MusicCmd::LoadPlaylist(st.input.clone()));
                        }
                    }
                } else if contains(r.load_btn, fx, fy) {
                    let url = st.input.trim().to_string();
                    if !url.is_empty() {
                        send_cmd(st.owner, MusicCmd::LoadPlaylist(url));
                    }
                } else if contains(r.seek, fx, fy) {
                    st.input_focused = false;
                    st.drag = DragMode::Seek;
                    unsafe {
                        SetCapture(hwnd);
                    }
                    st.apply_drag(hwnd, x);
                } else if contains(r.vol_slider, fx, fy) {
                    st.input_focused = false;
                    st.drag = DragMode::Volume;
                    unsafe {
                        SetCapture(hwnd);
                    }
                    st.apply_drag(hwnd, x);
                } else if contains(r.prev, fx, fy) {
                    send_cmd(st.owner, MusicCmd::Prev);
                } else if contains(r.play, fx, fy) {
                    send_cmd(st.owner, MusicCmd::TogglePlay);
                } else if contains(r.next, fx, fy) {
                    send_cmd(st.owner, MusicCmd::Next);
                } else if contains(r.shuffle, fx, fy) {
                    send_cmd(st.owner, MusicCmd::ToggleShuffle);
                } else if contains(r.repeat, fx, fy) {
                    send_cmd(st.owner, MusicCmd::ToggleRepeat);
                } else if contains(r.list, fx, fy) {
                    st.input_focused = false;
                    let idx = ((fy - r.list.top + st.scroll) / r.row_h).floor() as isize;
                    let count = SHARED_SNAP.lock().map(|s| s.tracks.len()).unwrap_or(0) as isize;
                    if idx >= 0 && idx < count {
                        send_cmd(st.owner, MusicCmd::PlayTrack(idx as usize));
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
        WM_MOUSEMOVE => {
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                if st.drag != DragMode::None {
                    let left_down = wparam.0 & 0x0001 != 0;
                    if !left_down {
                        st.drag = DragMode::None;
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    } else {
                        let x = (lparam.0 & 0xFFFF) as i16 as i32;
                        st.apply_drag(hwnd, x);
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let ptr = unsafe { state_ptr(hwnd) };
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                if st.drag != DragMode::None {
                    st.drag = DragMode::None;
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
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let r = st.rects(rc.right as f32, rc.bottom as f32);
                let count = SHARED_SNAP.lock().map(|s| s.tracks.len()).unwrap_or(0) as f32;
                let max_scroll = (count * r.row_h - r.list.height()).max(0.0);
                let step = (delta as f32 / 120.0) * r.row_h * 2.0;
                st.scroll = (st.scroll - step).clamp(0.0, max_scroll);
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
                let r = st.rects(w, h);
                let snap = SHARED_SNAP.lock().map(|g| g.clone()).unwrap_or_default();
                let input_text = st.input.clone();
                let input_focused = st.input_focused;
                let scroll = st.scroll;
                let muted_col = Color::from(pal.ink).with_alpha(0.60);
                let white = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

                st.surface.paint(hdc, rc, |g| {
                    let full = RectF::new(0.0, 0.0, w, h);
                    g.fill(full, pal.chrome);
                    g.outline(full.inset(0.5, 0.5), 10.0 * s, 1.0, pal.line);

                    // Header
                    let header_r = RectF::new(12.0 * s, 8.0 * s, w - 12.0 * s, 30.0 * s);
                    g.text("FiB Music  •  Ad-Free YouTube Playlists", header_r, Font::new(12.5 * s, 600, Align::Leading), pal.ink);

                    // Input box
                    g.round(r.input, 6.0 * s, pal.field);
                    g.outline(r.input, 6.0 * s, if input_focused { 1.5 } else { 1.0 }, if input_focused { pal.accent } else { pal.line });
                    let disp = if input_text.is_empty() && !input_focused {
                        "Paste YouTube playlist URL…".to_string()
                    } else if input_focused {
                        format!("{input_text}|")
                    } else {
                        input_text
                    };
                    let in_col: Color = if disp.starts_with("Paste YouTube") { muted_col } else { pal.ink.into() };
                    g.text(&disp, r.input.inset(8.0 * s, 0.0), Font::new(11.5 * s, 400, Align::Leading), in_col);

                    // Paste & Load buttons
                    g.round(r.paste_btn, 6.0 * s, pal.field);
                    g.outline(r.paste_btn, 6.0 * s, 1.0, pal.line);
                    g.text("Paste", r.paste_btn, Font::new(11.0 * s, 500, Align::Center), pal.ink);

                    g.round(r.load_btn, 6.0 * s, pal.accent);
                    g.text("Load", r.load_btn, Font::new(11.0 * s, 600, Align::Center), white);

                    // Now Playing title + status
                    let title_y = r.input.bottom + 10.0 * s;
                    let title_r = RectF::new(12.0 * s, title_y, w - 92.0 * s, title_y + 20.0 * s);
                    let time_r = RectF::new(w - 90.0 * s, title_y, w - 12.0 * s, title_y + 20.0 * s);
                    let sub_r = RectF::new(12.0 * s, title_y + 19.0 * s, w - 12.0 * s, title_y + 36.0 * s);

                    let now_title = snap
                        .current
                        .and_then(|i| snap.tracks.get(i))
                        .map(|t| t.title.as_str())
                        .unwrap_or("No track playing");
                    g.text(now_title, title_r, Font::new(12.5 * s, 600, Align::Leading), pal.ink);

                    let time_str = format!("{} / {}", fmt_time(snap.current_secs), fmt_time(snap.duration_secs));
                    g.text(&time_str, time_r, Font::new(11.0 * s, 500, Align::Trailing), muted_col);

                    let sub = if !snap.status.is_empty() {
                        snap.status.clone()
                    } else if let Some(i) = snap.current
                        && let Some(t) = snap.tracks.get(i)
                    {
                        format!("{}  •  Track {} / {}", t.artist, i + 1, snap.tracks.len())
                    } else {
                        "Click Paste to load a YouTube playlist".to_string()
                    };
                    g.text(&sub, sub_r, Font::new(11.0 * s, 400, Align::Leading), muted_col);

                    // Seek bar
                    let (_, sy) = r.seek.center();
                    let th = 4.0 * s;
                    let track_r = RectF::new(r.seek.left, sy - th * 0.5, r.seek.right, sy + th * 0.5);
                    g.round(track_r, th * 0.5, pal.line);
                    let frac = if snap.duration_secs > 0.0 {
                        (snap.current_secs / snap.duration_secs).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };
                    let sx = track_r.left + track_r.width() * frac;
                    if sx > track_r.left {
                        g.round(RectF::new(track_r.left, track_r.top, sx, track_r.bottom), th * 0.5, pal.accent);
                    }
                    let kr = 5.5 * s;
                    g.round(RectF::new(sx - kr, sy - kr, sx + kr, sy + kr), kr, pal.accent);

                    // Transport buttons
                    let btn = |rect: RectF, label: &str, active: bool| {
                        g.round(rect, 6.0 * s, if active { pal.accent } else { pal.field });
                        if !active {
                            g.outline(rect, 6.0 * s, 1.0, pal.line);
                        }
                        let c: Color = if active { white } else { pal.ink.into() };
                        g.text(label, rect, Font::new(11.0 * s, 500, Align::Center), c);
                    };
                    btn(r.prev, "Prev", false);
                    btn(r.play, if snap.playing { "Pause" } else { "Play" }, snap.playing);
                    btn(r.next, "Next", false);
                    btn(r.shuffle, "Shuf", snap.shuffle);
                    btn(r.repeat, "Rep", snap.repeat);

                    // Volume row (0% - 100%)
                    let vol_label = RectF::new(12.0 * s, r.vol_slider.top, r.vol_slider.left - 6.0 * s, r.vol_slider.bottom);
                    g.text(&format!("Vol {}%", snap.volume), vol_label, Font::new(11.0 * s, 500, Align::Leading), muted_col);
                    let (_, vy) = r.vol_slider.center();
                    let vtrack = RectF::new(r.vol_slider.left, vy - th * 0.5, r.vol_slider.right, vy + th * 0.5);
                    g.round(vtrack, th * 0.5, pal.line);
                    let vx = vtrack.left + vtrack.width() * (snap.volume as f32 / 100.0);
                    if vx > vtrack.left {
                        g.round(RectF::new(vtrack.left, vtrack.top, vx, vtrack.bottom), th * 0.5, pal.accent);
                    }
                    g.round(RectF::new(vx - kr, vy - kr, vx + kr, vy + kr), kr, pal.accent);

                    // Playlist track list
                    g.round(r.list, 8.0 * s, pal.field);
                    g.outline(r.list, 8.0 * s, 1.0, pal.line);
                    g.clip(r.list.inset(2.0 * s, 2.0 * s), |g| {
                        if snap.tracks.is_empty() {
                            g.text(
                                "Paste a YouTube playlist URL above.\nPlays ad-free audio in the background.",
                                r.list.inset(12.0 * s, 12.0 * s),
                                Font::new(11.5 * s, 400, Align::Center),
                                muted_col,
                            );
                            return;
                        }
                        for (i, t) in snap.tracks.iter().enumerate() {
                            let y = r.list.top + i as f32 * r.row_h - scroll;
                            let row_r = RectF::new(r.list.left + 4.0 * s, y + 2.0 * s, r.list.right - 4.0 * s, y + r.row_h - 2.0 * s);
                            if row_r.bottom < r.list.top || row_r.top > r.list.bottom {
                                continue;
                            }
                            let is_cur = snap.current == Some(i);
                            if is_cur {
                                g.round(row_r, 6.0 * s, Color::from(pal.accent).with_alpha(0.22));
                            }
                            let title_col: Color = if is_cur { pal.accent.into() } else { pal.ink.into() };
                            let left_r = RectF::new(row_r.left + 8.0 * s, row_r.top, row_r.right - 46.0 * s, row_r.bottom);
                            let dur_r = RectF::new(row_r.right - 44.0 * s, row_r.top, row_r.right - 6.0 * s, row_r.bottom);
                            let label = format!("{}. {}", i + 1, t.title);
                            g.text(&label, left_r, Font::new(11.5 * s, if is_cur { 600 } else { 400 }, Align::Leading), title_col);
                            g.text(&t.duration, dur_r, Font::new(10.5 * s, 400, Align::Trailing), muted_col);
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

/// Opens the built-in Music Extension popup anchored below `anchor_client` in `owner`.
pub fn open(owner: HWND, anchor_client: RECT, palette: Palette, scale: f32, snap: MusicSnapshot) -> Option<HWND> {
    if is_open() {
        close_if_open();
        return None;
    }
    ensure_class();
    let initial_input = snap.playlist_url.clone();
    let empty = snap.tracks.is_empty();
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
        input_focused: empty,
        scroll: 0.0,
        drag: DragMode::None,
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
