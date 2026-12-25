//! Native YouTube Mode (Home/Search + Watch) with zero WebView2 overhead.
//!
//! Intercepts all YouTube URLs (`youtube.com`, `/results?search_query=...`,
//! `/watch?v=...`, `youtu.be/...`, `/shorts/...`):
//! - Home & Search are rendered natively with Direct2D (~15–25 MB RAM).
//! - Videos play natively via Windows Media Foundation (`IMFMediaEngine`,
//!   ~50–85 MB RAM total).
//! - WebView2 is completely torn down when no other web tab needs it.

use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, RECT, WPARAM},
    Graphics::Gdi::InvalidateRect,
    Media::MediaFoundation::{
        MF_MEDIA_ENGINE_EVENT_CANPLAY, MF_MEDIA_ENGINE_EVENT_ENDED, MF_MEDIA_ENGINE_EVENT_ERROR,
        MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA, MF_MEDIA_ENGINE_EVENT_PAUSE, MF_MEDIA_ENGINE_EVENT_PLAYING,
        MF_MEDIA_ENGINE_EVENT_TIMEUPDATE,
    },
    UI::{
        Input::KeyboardAndMouse::{
            ReleaseCapture, SetCapture, VK_BACK, VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
        },
        WindowsAndMessaging::{KillTimer, PostMessageW, SetTimer},
    },
};

use super::{App, with_app};
use crate::{
    design::Palette,
    gfx::{Align, Color, Font, Painter, RectF},
    tabs::Live,
    video::{NativePlayer, WM_APP_VIDEO_RESOLVED, WM_APP_VIDEO_SEARCHED},
    youtube::{self, ResolvedStream, VideoItem},
};

const TIMER_VIDEO_TICK: usize = 0x5649;
const VIDEO_TICK_MS: u32 = 250;
const BAR_HEIGHT_DIP: f32 = 48.0;
const CHIPS: [&str; 6] = ["4K Nature", "Music", "Gaming", "Tech", "Coding", "News"];

struct ResolvedItem {
    tab_id: u64,
    video_id: String,
    result: Result<ResolvedStream, String>,
}

struct SearchItem {
    tab_id: u64,
    query: String,
    result: Result<Vec<VideoItem>, String>,
}

static RESOLVED_QUEUE: Mutex<Vec<ResolvedItem>> = Mutex::new(Vec::new());
static SEARCH_QUEUE: Mutex<Vec<SearchItem>> = Mutex::new(Vec::new());

#[derive(Clone, Debug, PartialEq, Eq)]
enum VideoStatus {
    Resolving,
    Playing,
    Error(String),
}

struct WatchSession {
    video_id: String,
    url: String,
    title: String,
    author: String,
    quality: String,
    duration: f64,
    status: VideoStatus,
    player: Option<NativePlayer>,
    back_query: Option<String>,
}

struct BrowseSession {
    url: String,
    query: String,
    input: String,
    input_focused: bool,
    loading: bool,
    error: Option<String>,
    items: Vec<VideoItem>,
    scroll: f32,
}

enum NativeYt {
    Browse(BrowseSession),
    Watch(WatchSession),
}

#[derive(Default)]
pub(super) struct VideoUi {
    sessions: HashMap<u64, NativeYt>,
    /// Tabs where the user explicitly chose "WebView" for YouTube.
    bypass: HashSet<u64>,
    scrubbing: bool,
    timer_running: bool,
}

#[derive(Clone, Copy)]
struct BarRects {
    bar: RectF,
    back: RectF,
    play: RectF,
    time: RectF,
    seek: RectF,
    mute: RectF,
    badge: RectF,
    webview: RectF,
}

struct BrowseLayout {
    search_box: RectF,
    search_btn: RectF,
    webview_btn: RectF,
    chips: Vec<(RectF, &'static str)>,
    grid_top: f32,
    cards: Vec<(RectF, usize)>,
}

unsafe extern "system" fn on_video_tick(_hwnd: HWND, _: u32, _: usize, _: u32) {
    with_app(|app| app.invalidate_video_bar());
}

impl App {
    /// Returns true if `tab_id` is handled by Native YouTube Mode (Browse or Watch).
    pub(super) fn is_native_video(&self, tab_id: u64) -> bool {
        self.video.sessions.contains_key(&tab_id)
    }

    /// Returns true if the active tab is in Native YouTube Mode.
    pub(super) fn active_is_native_video(&self) -> bool {
        self.tabs.active.is_some_and(|id| self.video.sessions.contains_key(&id))
    }

    /// Intercepts YouTube URLs into Native YouTube Lite Mode only when
    /// `FIB_NATIVE_YOUTUBE=1` is set. By default, YouTube opens normally in
    /// FiB's memory-optimized WebView2 with real thumbnails, comments, and player.
    pub(super) fn maybe_start_native_video(&mut self, tab_id: u64, url: &str) -> bool {
        if std::env::var_os("FIB_NATIVE_YOUTUBE").is_none() || self.video.bypass.contains(&tab_id) {
            return false;
        }
        if !youtube::is_youtube_host(url) {
            self.stop_native_video(tab_id);
            return false;
        }

        if let Some(vid) = youtube::video_id(url) {
            let back_query = match self.video.sessions.get(&tab_id) {
                Some(NativeYt::Browse(b)) => Some(b.query.clone()),
                Some(NativeYt::Watch(w)) if w.video_id == vid => return true,
                Some(NativeYt::Watch(w)) => w.back_query.clone(),
                None => None,
            };
            self.start_watch_session(tab_id, url, vid, back_query);
            return true;
        }

        // YouTube Home / Search / Feed -> Native Browse Mode (zero WebView2!)
        let query = youtube::search_query(url).unwrap_or_default();
        self.start_browse_session(tab_id, url, query);
        true
    }

    fn start_browse_session(&mut self, tab_id: u64, url: &str, query: String) {
        self.discard(tab_id);
        if let Some(tab) = self.tabs.get_mut(tab_id) {
            tab.url = url.to_string();
            tab.title = if query.is_empty() { "YouTube (Lite)".to_string() } else { format!("{query} - YouTube") };
            tab.loading = true;
        }
        self.video.sessions.insert(
            tab_id,
            NativeYt::Browse(BrowseSession {
                url: url.to_string(),
                query: query.clone(),
                input: query.clone(),
                input_focused: false,
                loading: true,
                error: None,
                items: Vec::new(),
                scroll: 0.0,
            }),
        );
        self.release_engine_if_unused();
        self.spawn_search(tab_id, query);
        self.show_active();
        self.invalidate();
    }

    fn spawn_search(&self, tab_id: u64, query: String) {
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::Builder::new()
            .name("yt-search".into())
            .spawn(move || {
                let result = youtube::search(&query);
                if let Ok(mut q) = SEARCH_QUEUE.lock() {
                    q.push(SearchItem { tab_id, query, result });
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_VIDEO_SEARCHED, WPARAM(0), LPARAM(0));
                }
            })
            .ok();
    }

    fn start_watch_session(&mut self, tab_id: u64, url: &str, vid: String, back_query: Option<String>) {
        self.discard(tab_id);
        if let Some(tab) = self.tabs.get_mut(tab_id) {
            tab.url = url.to_string();
            tab.title = "YouTube (Native)".to_string();
            tab.loading = true;
        }

        self.video.sessions.insert(
            tab_id,
            NativeYt::Watch(WatchSession {
                video_id: vid.clone(),
                url: url.to_string(),
                title: "Loading YouTube video…".to_string(),
                author: String::new(),
                quality: "Native".to_string(),
                duration: 0.0,
                status: VideoStatus::Resolving,
                player: None,
                back_query,
            }),
        );

        self.release_engine_if_unused();

        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::Builder::new()
            .name("yt-resolve".into())
            .spawn(move || {
                let result = youtube::resolve(&vid);
                if let Ok(mut q) = RESOLVED_QUEUE.lock() {
                    q.push(ResolvedItem { tab_id, video_id: vid, result });
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_VIDEO_RESOLVED, WPARAM(0), LPARAM(0));
                }
            })
            .ok();

        self.show_active();
        self.invalidate();
    }

    /// Stops and removes any native YouTube session for `tab_id`.
    pub(super) fn stop_native_video(&mut self, tab_id: u64) {
        self.video.sessions.remove(&tab_id);
        self.video.bypass.remove(&tab_id);
        self.sync_video_timer();
    }

    /// Shuts down the WebView2 environment when no tab holds a live or creating WebView2 view.
    pub(super) fn release_engine_if_unused(&mut self) {
        let any_web = self.tabs.all().any(|t| matches!(t.live, Live::Ready(_) | Live::Creating));
        if any_web {
            return;
        }
        self.release_spare();
        if self.env.is_some() || self.env_requested {
            self.env = None;
            self.env_requested = false;
            self.env_after_paint = false;
            crate::memory::trim_working_set();
        }
    }

    pub(super) fn on_video_searched(&mut self) {
        let items: Vec<SearchItem> = SEARCH_QUEUE.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
        for item in items {
            if let Some(NativeYt::Browse(browse)) = self.video.sessions.get_mut(&item.tab_id) {
                if browse.query != item.query {
                    continue;
                }
                browse.loading = false;
                match item.result {
                    Ok(list) => {
                        browse.items = list;
                        browse.error = None;
                        browse.scroll = 0.0;
                    }
                    Err(e) => {
                        browse.error = Some(e);
                    }
                }
            }
            if let Some(tab) = self.tabs.get_mut(item.tab_id) {
                tab.loading = false;
            }
        }
        self.update_title();
        self.invalidate();
    }

    pub(super) fn on_video_resolved(&mut self) {
        let items: Vec<ResolvedItem> = RESOLVED_QUEUE.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
        let bounds = self.video_surface_rect();
        let hidden = self.memory.pages_hidden() || self.locked();
        let active = self.tabs.active;
        let hwnd = self.hwnd;
        for item in items {
            let Some(NativeYt::Watch(session)) = self.video.sessions.get_mut(&item.tab_id) else {
                continue;
            };
            if session.video_id != item.video_id {
                continue;
            }
            if let Some(tab) = self.tabs.get_mut(item.tab_id) {
                tab.loading = false;
            }
            match item.result {
                Ok(stream) => {
                    session.title = stream.title.clone();
                    session.author = stream.author.clone();
                    session.quality = stream.quality_label.clone();
                    session.duration = stream.duration_secs;
                    session.status = VideoStatus::Playing;
                    if let Some(tab) = self.tabs.get_mut(item.tab_id) {
                        tab.title = format!("{} - YouTube", stream.title);
                    }
                    match NativePlayer::new(hwnd, item.tab_id, bounds) {
                        Ok(mut player) => {
                            if active != Some(item.tab_id) || hidden {
                                player.hide();
                            }
                            if let Err(e) = player.set_source(&stream.stream_url) {
                                session.status = VideoStatus::Error(format!("Media Foundation error: {e}"));
                            } else {
                                player.play();
                                session.player = Some(player);
                            }
                        }
                        Err(e) => {
                            session.status = VideoStatus::Error(format!("Could not create player: {e}"));
                        }
                    }
                }
                Err(err) => {
                    session.status = VideoStatus::Error(err);
                }
            }
        }
        self.sync_video_timer();
        self.update_title();
        self.invalidate();
    }

    pub(super) fn on_video_event(&mut self, event: u32, tab_id: u64) {
        if let Some(NativeYt::Watch(session)) = self.video.sessions.get_mut(&tab_id) {
            if event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32 || event == MF_MEDIA_ENGINE_EVENT_CANPLAY.0 as u32 {
                if let Some(player) = &session.player {
                    let d = player.duration();
                    if d > 0.0 {
                        session.duration = d;
                    }
                }
            } else if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
                session.status = VideoStatus::Error(
                    "Playback failed in Media Foundation. Click WebView to open in WebView2.".to_string(),
                );
                session.player = None;
            }
            if event == MF_MEDIA_ENGINE_EVENT_PLAYING.0 as u32
                || event == MF_MEDIA_ENGINE_EVENT_PAUSE.0 as u32
                || event == MF_MEDIA_ENGINE_EVENT_ENDED.0 as u32
                || event == MF_MEDIA_ENGINE_EVENT_TIMEUPDATE.0 as u32
                || event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32
            {
                self.invalidate_video_bar();
            }
        }
    }

    pub(super) fn on_video_click(&mut self) {
        if let Some(id) = self.tabs.active
            && let Some(NativeYt::Watch(session)) = self.video.sessions.get(&id)
            && let Some(player) = &session.player
        {
            player.toggle_play();
            self.invalidate_video_bar();
        }
    }

    pub(super) fn on_video_dblclick(&mut self) {
        self.run(crate::shortcuts::Command::Fullscreen);
    }

    pub(super) fn place_video_views(&mut self) {
        let hidden = self.memory.pages_hidden() || self.locked();
        let active = self.tabs.active;
        let bounds = self.video_surface_rect();
        for (&id, yt) in &mut self.video.sessions {
            if let NativeYt::Watch(session) = yt
                && let Some(player) = &mut session.player
            {
                if !hidden && active == Some(id) {
                    player.show(bounds);
                } else {
                    player.pause();
                    player.hide();
                }
            }
        }
        self.sync_video_timer();
    }

    pub(super) fn switch_video_to_webview(&mut self) {
        let Some(id) = self.tabs.active else { return };
        let Some(yt) = self.video.sessions.remove(&id) else { return };
        let url = match yt {
            NativeYt::Watch(w) => w.url,
            NativeYt::Browse(b) => b.url,
        };
        self.video.bypass.insert(id);
        if let Some(tab) = self.tabs.get_mut(id) {
            tab.url = url;
        }
        self.sync_video_timer();
        self.show_active();
        self.invalidate();
    }

    fn sync_video_timer(&mut self) {
        let need = self.tabs.active.and_then(|id| self.video.sessions.get(&id)).is_some_and(|yt| {
            matches!(yt, NativeYt::Watch(s) if s.player.is_some())
        });
        if need && !self.video.timer_running {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_VIDEO_TICK, VIDEO_TICK_MS, Some(on_video_tick));
            }
            self.video.timer_running = true;
        } else if !need && self.video.timer_running {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_VIDEO_TICK);
            }
            self.video.timer_running = false;
        }
    }

    fn video_bar_height(&self) -> i32 {
        (BAR_HEIGHT_DIP * self.scale).round() as i32
    }

    fn video_surface_rect(&self) -> RECT {
        let c = self.layout.content;
        let bar_h = self.video_bar_height();
        RECT { left: c.left, top: c.top, right: c.right, bottom: (c.bottom - bar_h).max(c.top + 1) }
    }

    fn video_bar_rects(&self) -> BarRects {
        let c = self.layout.content;
        let s = self.scale;
        let bar_h = self.video_bar_height() as f32;
        let top = (c.bottom as f32 - bar_h).max(c.top as f32);
        let bar = RectF::new(c.left as f32, top, c.right as f32, c.bottom as f32);
        let pad = 10.0 * s;
        let btn_h = 30.0 * s;
        let cy = top + bar_h * 0.5;
        let btn_top = cy - btn_h * 0.5;
        let btn_bot = cy + btn_h * 0.5;

        let back_w = 56.0 * s;
        let back = RectF::new(bar.left + pad, btn_top, bar.left + pad + back_w, btn_bot);

        let play_w = 34.0 * s;
        let play = RectF::new(back.right + 6.0 * s, btn_top, back.right + 6.0 * s + play_w, btn_bot);

        let time_w = 96.0 * s;
        let time = RectF::new(play.right + 8.0 * s, btn_top, play.right + 8.0 * s + time_w, btn_bot);

        let webview_w = 74.0 * s;
        let webview = RectF::new(bar.right - pad - webview_w, btn_top, bar.right - pad, btn_bot);

        let badge_w = 104.0 * s;
        let badge = RectF::new(webview.left - 8.0 * s - badge_w, btn_top, webview.left - 8.0 * s, btn_bot);

        let mute_w = 38.0 * s;
        let mute = RectF::new(badge.left - 8.0 * s - mute_w, btn_top, badge.left - 8.0 * s, btn_bot);

        let seek_left = time.right + 10.0 * s;
        let seek_right = (mute.left - 12.0 * s).max(seek_left + 20.0 * s);
        let seek = RectF::new(seek_left, top + 6.0 * s, seek_right, bar.bottom - 6.0 * s);

        BarRects { bar, back, play, time, seek, mute, badge, webview }
    }

    fn browse_layout(&self, browse: &BrowseSession) -> BrowseLayout {
        let c = RectF::from(self.layout.content);
        let s = self.scale;
        let pad = 18.0 * s;
        let top = c.top + pad;

        let webview_w = 92.0 * s;
        let search_btn_w = 76.0 * s;
        let row_h = 36.0 * s;
        let webview_btn = RectF::new(c.right - pad - webview_w, top, c.right - pad, top + row_h);
        let search_btn =
            RectF::new(webview_btn.left - 8.0 * s - search_btn_w, top, webview_btn.left - 8.0 * s, top + row_h);
        let search_box = RectF::new(c.left + pad, top, (search_btn.left - 8.0 * s).max(c.left + pad + 100.0 * s), top + row_h);

        let chip_top = top + row_h + 12.0 * s;
        let chip_h = 28.0 * s;
        let mut cx = c.left + pad;
        let mut chips = Vec::new();
        for &label in &CHIPS {
            let w = (label.len() as f32 * 8.0 + 24.0) * s;
            if cx + w <= c.right - pad {
                chips.push((RectF::new(cx, chip_top, cx + w, chip_top + chip_h), label));
                cx += w + 8.0 * s;
            }
        }

        let grid_top = chip_top + chip_h + 14.0 * s;
        let avail_w = (c.width() - pad * 2.0).max(200.0 * s);
        let cols = if avail_w >= 860.0 * s { 3 } else if avail_w >= 520.0 * s { 2 } else { 1 };
        let gap = 12.0 * s;
        let card_w = (avail_w - gap * (cols - 1) as f32) / cols as f32;
        let card_h = 84.0 * s;

        let mut cards = Vec::with_capacity(browse.items.len());
        for i in 0..browse.items.len() {
            let col = i % cols;
            let row = i / cols;
            let x = c.left + pad + col as f32 * (card_w + gap);
            let y = grid_top + row as f32 * (card_h + gap) - browse.scroll;
            let r = RectF::new(x, y, x + card_w, y + card_h);
            if r.bottom >= grid_top && r.top <= c.bottom {
                cards.push((r, i));
            }
        }

        BrowseLayout { search_box, search_btn, webview_btn, chips, grid_top, cards }
    }

    fn invalidate_video_bar(&self) {
        if !self.active_is_native_video() {
            return;
        }
        let r = self.video_bar_rects().bar;
        let rect = RECT { left: r.left as i32, top: r.top as i32, right: r.right as i32, bottom: r.bottom as i32 };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), Some(&rect), false);
        }
    }

    pub(super) fn paint_video_ui(&self, g: &Painter, pal: &Palette) {
        let Some(id) = self.tabs.active else { return };
        let Some(yt) = self.video.sessions.get(&id) else { return };
        match yt {
            NativeYt::Browse(browse) => self.paint_browse_ui(g, pal, browse),
            NativeYt::Watch(session) => self.paint_watch_ui(g, pal, session),
        }
    }

    fn paint_browse_ui(&self, g: &Painter, pal: &Palette, browse: &BrowseSession) {
        let c = RectF::from(self.layout.content);
        let s = self.scale;
        g.fill(c, pal.field);

        let lay = self.browse_layout(browse);

        // Search box
        g.round(lay.search_box, 8.0 * s, pal.chrome);
        let border = if browse.input_focused { pal.accent } else { pal.line };
        g.outline(lay.search_box, 8.0 * s, if browse.input_focused { 1.5 } else { 1.0 }, border);
        let text_area = lay.search_box.inset(12.0 * s, 0.0);
        let display = if browse.input.is_empty() && !browse.input_focused {
            "Search YouTube Lite (zero WebView2, < 100 MB RAM)…".to_string()
        } else if browse.input_focused {
            format!("{}|", browse.input)
        } else {
            browse.input.clone()
        };
        let muted_col = Color::from(pal.ink).with_alpha(0.62);
        let text_col: Color = if browse.input.is_empty() && !browse.input_focused { muted_col } else { pal.ink.into() };
        g.text(&display, text_area, Font::new(13.0 * s, 400, Align::Leading), text_col);

        // Search button
        g.round(lay.search_btn, 8.0 * s, pal.accent);
        g.text(
            "Search",
            lay.search_btn,
            Font::new(12.5 * s, 600, Align::Center),
            Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
        );

        // WebView fallback button
        g.round(lay.webview_btn, 8.0 * s, pal.chrome);
        g.outline(lay.webview_btn, 8.0 * s, 1.0, pal.line);
        g.text("WebView", lay.webview_btn, Font::new(12.0 * s, 500, Align::Center), pal.ink);

        // Category chips
        for &(rect, label) in &lay.chips {
            let active = browse.query.eq_ignore_ascii_case(label);
            g.round(rect, 14.0 * s, if active { pal.accent } else { pal.chrome });
            if !active {
                g.outline(rect, 14.0 * s, 1.0, pal.line);
            }
            let col: Color = if active { Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } } else { pal.ink.into() };
            g.text(label, rect, Font::new(11.5 * s, 500, Align::Center), col);
        }

        // Video grid area
        let grid_clip = RectF::new(c.left, lay.grid_top, c.right, c.bottom);
        g.clip(grid_clip, |g| {
            if browse.loading {
                g.text("Loading videos…", grid_clip, Font::new(14.0 * s, 500, Align::Center), muted_col);
                return;
            }
            if let Some(err) = &browse.error {
                g.text(err, grid_clip.inset(24.0 * s, 24.0 * s), Font::new(13.0 * s, 500, Align::Center), muted_col);
                return;
            }
            for &(rect, idx) in &lay.cards {
                let item = &browse.items[idx];
                g.round(rect, 10.0 * s, pal.chrome);
                g.outline(rect, 10.0 * s, 1.0, pal.line);

                let inner = rect.inset(12.0 * s, 10.0 * s);
                let title_r = RectF::new(inner.left, inner.top, inner.right, inner.top + 36.0 * s);
                g.text(&item.title, title_r, Font::new(13.0 * s, 600, Align::Leading), pal.ink);

                let meta = match (item.author.is_empty(), item.views.is_empty(), item.duration.is_empty()) {
                    (false, false, false) => format!("{}  •  {}  •  {}", item.author, item.views, item.duration),
                    (false, _, false) => format!("{}  •  {}", item.author, item.duration),
                    (false, _, true) => item.author.clone(),
                    _ => item.duration.clone(),
                };
                let meta_r = RectF::new(inner.left, inner.bottom - 22.0 * s, inner.right, inner.bottom);
                g.text(&meta, meta_r, Font::new(11.5 * s, 400, Align::Leading), muted_col);
            }
        });
    }

    fn paint_watch_ui(&self, g: &Painter, pal: &Palette, session: &WatchSession) {
        let s = self.scale;
        let rects = self.video_bar_rects();

        if session.player.is_none() {
            let surf = self.video_surface_rect();
            let area = RectF::from(surf);
            g.fill(area, Color { r: 0.05, g: 0.05, b: 0.06, a: 1.0 });
            let msg = match &session.status {
                VideoStatus::Resolving => format!("Loading YouTube in Native Lite Mode…\n{}", session.url),
                VideoStatus::Error(e) => e.clone(),
                VideoStatus::Playing => session.title.clone(),
            };
            let font = Font::new(14.0 * s, 500, Align::Center);
            g.text(&msg, area.inset(24.0 * s, 24.0 * s), font, Color { r: 0.92, g: 0.92, b: 0.94, a: 1.0 });
        }

        g.fill(rects.bar, pal.chrome);
        g.line((rects.bar.left, rects.bar.top), (rects.bar.right, rects.bar.top), 1.0, pal.line);

        // Back to search button
        g.round(rects.back, 6.0 * s, pal.field);
        g.text("← List", rects.back, Font::new(11.0 * s, 500, Align::Center), pal.ink);

        let paused = session.player.as_ref().is_none_or(|p| p.is_paused());
        let muted = session.player.as_ref().is_some_and(|p| p.is_muted());
        let cur = session.player.as_ref().map_or(0.0, |p| p.current_time());
        let dur = session.player.as_ref().map_or(session.duration, |p| {
            let d = p.duration();
            if d > 0.0 { d } else { session.duration }
        });

        // Play / Pause button
        g.round(rects.play, 6.0 * s, pal.field);
        let (px, py) = rects.play.center();
        if paused {
            let r = 5.5 * s;
            g.polygon(&[(px - r * 0.7, py - r), (px + r, py), (px - r * 0.7, py + r)], pal.ink);
        } else {
            let bw = 3.0 * s;
            let bh = 11.0 * s;
            g.fill(RectF::new(px - 4.5 * s, py - bh * 0.5, px - 4.5 * s + bw, py + bh * 0.5), pal.ink);
            g.fill(RectF::new(px + 1.5 * s, py - bh * 0.5, px + 1.5 * s + bw, py + bh * 0.5), pal.ink);
        }

        let time_text = format!("{} / {}", fmt_time(cur), fmt_time(dur));
        g.text(&time_text, rects.time, Font::new(11.5 * s, 500, Align::Center), pal.ink);

        let track_h = 4.0 * s;
        let (_, sy) = rects.seek.center();
        let track = RectF::new(rects.seek.left, sy - track_h * 0.5, rects.seek.right, sy + track_h * 0.5);
        g.round(track, track_h * 0.5, pal.line);
        let frac = if dur > 0.0 { (cur / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let fill_x = track.left + track.width() * frac;
        if fill_x > track.left {
            g.round(RectF::new(track.left, track.top, fill_x, track.bottom), track_h * 0.5, pal.accent);
        }
        let knob = 5.5 * s;
        g.round(RectF::new(fill_x - knob, sy - knob, fill_x + knob, sy + knob), knob, pal.accent);

        g.round(rects.mute, 6.0 * s, pal.field);
        g.text(if muted { "Mute" } else { "Vol" }, rects.mute, Font::new(11.0 * s, 500, Align::Center), pal.ink);

        let badge_text = format!("Lite • {}", session.quality);
        g.text(&badge_text, rects.badge, Font::new(11.0 * s, 500, Align::Center), pal.ink);

        g.round(rects.webview, 6.0 * s, pal.field);
        g.outline(rects.webview, 6.0 * s, 1.0, pal.line);
        g.text("WebView", rects.webview, Font::new(11.0 * s, 500, Align::Center), pal.ink);
    }

    pub(super) fn video_mouse_down(&mut self, x: i32, y: i32) -> bool {
        let Some(id) = self.tabs.active else { return false };
        let fx = x as f32;
        let fy = y as f32;

        if matches!(self.video.sessions.get(&id), Some(NativeYt::Browse(_))) {
            let content = RectF::from(self.layout.content);
            if !contains(content, fx, fy) {
                return false;
            }
            let (hit_search, hit_webview, hit_chip, hit_video, hit_box) = {
                let Some(NativeYt::Browse(browse)) = self.video.sessions.get(&id) else { return false };
                let lay = self.browse_layout(browse);
                let chip = lay.chips.iter().find(|(r, _)| contains(*r, fx, fy)).map(|(_, l)| *l);
                let vid = if fy >= lay.grid_top {
                    lay.cards.iter().find(|(r, _)| contains(*r, fx, fy)).map(|(_, i)| browse.items[*i].id.clone())
                } else {
                    None
                };
                (
                    contains(lay.search_btn, fx, fy),
                    contains(lay.webview_btn, fx, fy),
                    chip,
                    vid,
                    contains(lay.search_box, fx, fy),
                )
            };

            if hit_webview {
                self.switch_video_to_webview();
                return true;
            }
            if let Some(vid) = hit_video {
                let url = format!("https://www.youtube.com/watch?v={vid}");
                let back_q = match self.video.sessions.get(&id) {
                    Some(NativeYt::Browse(b)) => Some(b.query.clone()),
                    _ => None,
                };
                self.start_watch_session(id, &url, vid, back_q);
                return true;
            }
            if let Some(chip) = hit_chip {
                let url = format!("https://www.youtube.com/results?search_query={}", chip.replace(' ', "+"));
                self.start_browse_session(id, &url, chip.to_string());
                return true;
            }
            if hit_search {
                let q = match self.video.sessions.get(&id) {
                    Some(NativeYt::Browse(b)) => b.input.trim().to_string(),
                    _ => String::new(),
                };
                let url = if q.is_empty() {
                    "https://www.youtube.com/".to_string()
                } else {
                    format!("https://www.youtube.com/results?search_query={}", q.replace(' ', "+"))
                };
                self.start_browse_session(id, &url, q);
                return true;
            }
            if let Some(NativeYt::Browse(browse)) = self.video.sessions.get_mut(&id) {
                browse.input_focused = hit_box;
                self.invalidate();
            }
            return true;
        }

        if !matches!(self.video.sessions.get(&id), Some(NativeYt::Watch(_))) {
            return false;
        }
        let rects = self.video_bar_rects();
        if !contains(rects.bar, fx, fy) {
            return false;
        }
        if contains(rects.back, fx, fy) {
            let q = match self.video.sessions.get(&id) {
                Some(NativeYt::Watch(w)) => w.back_query.clone().unwrap_or_default(),
                _ => String::new(),
            };
            let url = if q.is_empty() {
                "https://www.youtube.com/".to_string()
            } else {
                format!("https://www.youtube.com/results?search_query={}", q.replace(' ', "+"))
            };
            self.start_browse_session(id, &url, q);
            return true;
        }
        if contains(rects.play, fx, fy) {
            self.on_video_click();
            return true;
        }
        if contains(rects.mute, fx, fy) {
            if let Some(NativeYt::Watch(session)) = self.video.sessions.get(&id)
                && let Some(player) = &session.player
            {
                player.toggle_mute();
                self.invalidate_video_bar();
            }
            return true;
        }
        if contains(rects.webview, fx, fy) {
            self.switch_video_to_webview();
            return true;
        }
        if contains(rects.seek, fx, fy) {
            self.video.scrubbing = true;
            unsafe {
                SetCapture(self.hwnd);
            }
            self.seek_to_x(fx);
            return true;
        }
        true
    }

    pub(super) fn video_mouse_move(&mut self, x: i32, left_down: bool) -> bool {
        if !self.video.scrubbing {
            return false;
        }
        if !left_down {
            self.video.scrubbing = false;
            unsafe {
                let _ = ReleaseCapture();
            }
            return true;
        }
        self.seek_to_x(x as f32);
        true
    }

    pub(super) fn video_mouse_up(&mut self) -> bool {
        if !self.video.scrubbing {
            return false;
        }
        self.video.scrubbing = false;
        unsafe {
            let _ = ReleaseCapture();
        }
        true
    }

    pub(super) fn video_wheel(&mut self, delta: i32) -> bool {
        let Some(id) = self.tabs.active else { return false };
        let Some(NativeYt::Browse(browse)) = self.video.sessions.get_mut(&id) else { return false };
        let step = (delta as f32 / 120.0) * 72.0 * self.scale;
        browse.scroll = (browse.scroll - step).clamp(0.0, 2400.0 * self.scale);
        self.invalidate();
        true
    }

    fn seek_to_x(&mut self, x: f32) {
        let seek = self.video_bar_rects().seek;
        let frac = ((x - seek.left) / seek.width().max(1.0)).clamp(0.0, 1.0) as f64;
        if let Some(id) = self.tabs.active
            && let Some(NativeYt::Watch(session)) = self.video.sessions.get(&id)
            && let Some(player) = &session.player
        {
            let dur = player.duration();
            if dur > 0.0 {
                player.seek(dur * frac);
                self.invalidate_video_bar();
            }
        }
    }

    pub(super) fn video_char(&mut self, ch: char) -> bool {
        if self.mode.is_some() || ch.is_control() {
            return false;
        }
        let Some(id) = self.tabs.active else { return false };
        let Some(NativeYt::Browse(browse)) = self.video.sessions.get_mut(&id) else { return false };
        if !browse.input_focused {
            return false;
        }
        browse.input.push(ch);
        self.invalidate();
        true
    }

    pub(super) fn video_key_down(&mut self, vk: u32) -> bool {
        if self.mode.is_some() {
            return false;
        }
        let Some(id) = self.tabs.active else { return false };

        if let Some(NativeYt::Browse(browse)) = self.video.sessions.get_mut(&id) {
            if !browse.input_focused {
                return false;
            }
            if vk == VK_BACK.0 as u32 {
                browse.input.pop();
                self.invalidate();
                return true;
            }
            if vk == VK_RETURN.0 as u32 {
                let q = browse.input.trim().to_string();
                let url = if q.is_empty() {
                    "https://www.youtube.com/".to_string()
                } else {
                    format!("https://www.youtube.com/results?search_query={}", q.replace(' ', "+"))
                };
                self.start_browse_session(id, &url, q);
                return true;
            }
            return false;
        }

        let Some(NativeYt::Watch(session)) = self.video.sessions.get(&id) else { return false };
        let Some(player) = &session.player else { return false };

        let handled = if vk == VK_SPACE.0 as u32 || vk == b'K' as u32 {
            player.toggle_play();
            true
        } else if vk == b'M' as u32 {
            player.toggle_mute();
            true
        } else if vk == VK_LEFT.0 as u32 {
            player.seek((player.current_time() - 5.0).max(0.0));
            true
        } else if vk == VK_RIGHT.0 as u32 {
            player.seek(player.current_time() + 5.0);
            true
        } else if vk == VK_UP.0 as u32 {
            player.set_volume(player.volume() + 0.1);
            true
        } else if vk == VK_DOWN.0 as u32 {
            player.set_volume(player.volume() - 0.1);
            true
        } else if vk == b'F' as u32 {
            self.run(crate::shortcuts::Command::Fullscreen);
            return true;
        } else {
            false
        };

        if handled {
            self.invalidate_video_bar();
        }
        handled
    }

    pub(super) fn video_shutdown(&mut self) {
        self.video.sessions.clear();
        self.sync_video_timer();
    }
}

fn contains(r: RectF, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn fmt_time(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}
