//! A tab torn off the window, on the window's side: the proxy that follows
//! the pointer (`tear_proxy.rs`) with the page's picture, what a release does
//! (a new window that opens where the proxy is; a release over the strip of
//! another window of the profile docks there instead, see `dock_ui`), the new
//! window's own start (its picture, its tab, the word to the old window that
//! it is up), and the window that moves with its only tab.
//!
//! A tab cannot move to a window of another process alive: the new window
//! loads the page again. So the tab crosses by message (the table is in
//! `window_launch`), never on the command line, and the old window lets it go
//! only when the new one has it, with its file of tabs on disk:
//!
//! 1. The release spawns the window at the proxy's place and size, with the
//!    picture's file and the name of this window (`--look`, `--torn-from`,
//!    `--tab-comes`). The proxy stays, whole and in place, and the tab stays in
//!    the strip, faded as while it was pulled out.
//! 2. The new window starts with no tab and no field, shows the picture over
//!    its page, and posts `NeaTearReady` (3 s at most) when it is up.
//! 3. This window sends the tab (`WM_COPYDATA`, 2 s at most). The new window
//!    takes it only from the window it was opened by, writes its file of tabs
//!    to disk, and answers 1.
//! 4. On the 1 this window drops the tab and the proxy goes; the new window
//!    shows the picture until the page paints.
//!
//! Every failure (no `NeaTearReady`, the send refused or lost, the new window
//! gone, this window closing, a new drag) keeps the tab here, shown again as
//! before the drag, removes the proxy, and tells the new window to go.
//!
//! The rules that have no window in them are pure and tested: the phase
//! (`split_ui::phase`), the proxy's rect and size (`tear_proxy`), the name
//! of the picture's file (`look_file_name`), the arguments and the messages
//! (`window_launch`).

use std::{
    path::PathBuf,
    rc::Rc,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use webview2_com::{
    CapturePreviewCompletedHandler, Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, StructuredStorage::CreateStreamOnHGlobal},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        WindowsAndMessaging::*,
    },
};

use super::{
    App,
    split_hint::PagePicture,
    tear_proxy::{self, Proxy, Scene, Shot},
    with_app,
};
use crate::{
    bookmark_bar,
    design::{self, Palette},
    gfx::Painter,
    image::{self, Pixels},
    look,
    tabbar::{self, Metrics, NavState, Rect, TabInfo},
    tabs::Live,
    window_launch::{self, Ready, Sent, Torn},
};

/// Whether the person drags a window or a torn tab: Windows' own move loop
/// holds (`in_size_move`), a torn tab's proxy follows the pointer
/// (`tab_torn`), or a window follows its only tab (`solo_moving`). In all
/// three a call into the engine stops what follows the pointer for as long as
/// it takes, so the sleep pass and the spare wait.
pub fn drags_window_or_tab(in_size_move: bool, tab_torn: bool, solo_moving: bool) -> bool {
    in_size_move || tab_torn || solo_moving
}

/// Polls the new window: the proxy goes when it did not say that it is up in
/// time, or its process is gone (`window_launch::ready_verdict`).
const TIMER_READY: usize = 0x5A;
/// A window that waits for its tab goes when none comes (`arrival_wait`).
const TIMER_ARRIVAL: usize = 0x5D;
/// Posted when the page's picture, made away from the UI thread, is ready.
pub(super) const WM_APP_TEAR_PICTURE: u32 = WM_APP + 0x54;
/// The mark on a page with no picture yet, logical px.
const MARK: f32 = 48.0;

/// The picture a worker made: the generation it was asked for, the capture's
/// JPEG (for the file of the new window, or of the window it docks in), its
/// pixels at the proxy's width and its pixels at the width of the split
/// hint's panel, with where the content of that page is (found on the worker).
struct Arrived {
    generation: u64,
    jpeg: Vec<u8>,
    pixels: Option<Pixels>,
    half: Option<PagePicture>,
}

static ARRIVED: Mutex<Option<Arrived>> = Mutex::new(None);

/// The page's pictures of a tear: the small one of the hover card, and the
/// capture at full size.
#[derive(Default)]
struct Picture {
    generation: u64,
    thumb: Option<Pixels>,
    full: Option<Pixels>,
    /// The page as it was shown, at its own size (kept in memory only,
    /// also for a private tab; the hint holds the same picture).
    half: Option<Rc<PagePicture>>,
    jpeg: Option<Vec<u8>>,
}

impl Picture {
    /// What the proxy shows: the capture when it is here, else the thumb.
    fn shot(&self) -> Option<Shot<'_>> {
        let p = self.full.as_ref().or(self.thumb.as_ref())?;
        Some(Shot { data: &p.data, width: p.width as usize, height: p.height as usize })
    }
}

/// What the monitor under the pointer says: which one it is, its scale, its
/// work area, and with them the proxy's size and the pointer's grip on it.
struct Geo {
    monitor: isize,
    scale: f32,
    work: RECT,
    /// What the person sees of the new window (the proxy's size).
    size: (i32, i32),
    /// The frame that the new window has around that, at `scale`.
    frame: tear_proxy::Insets,
    /// The pointer's place in the proxy: the tab's, as it is in the strip.
    grip: (i32, i32),
}

/// The tab, the strip and the window of the proxy: what the strip's painter
/// draws, owned (the painter borrows it for each of the proxy's pieces).
struct Owned {
    layout: tabbar::Layout,
    palette: Palette,
    scale: f32,
    id: u64,
    label: String,
    address: String,
    initial: char,
    pinned: bool,
    private: bool,
    icon: Option<Rc<crate::favicon::Icon>>,
    secure: bool,
    extension_initials: Vec<char>,
    entries: Vec<bookmark_bar::Entry>,
    motion: tabbar::Motion,
    size: (i32, i32),
}

impl Owned {
    fn chrome(&self, g: &Painter) {
        let info = TabInfo {
            id: self.id,
            label: &self.label,
            initial: self.initial,
            pinned: self.pinned,
            asleep: false,
            loading: false,
            private: self.private,
            icon: self.icon.clone(),
            group: None,
            address: Some(&self.address),
        };
        let infos = [info];
        let paint = tabbar::Paint {
            window_muted: false,
            window_volume: 100,
            music_playing: false,
            shield_up: true,
            shield_blocked: 0,
            media_downloading: false,
            layout: &self.layout,
            tabs: &infos,
            active: Some(self.id),
            palette: &self.palette,
            hint: None,
            scale: self.scale,
            pairs: &[],
            tab_groups: &[],
            fills: &[],
            extension_initials: &self.extension_initials,
            motion: &self.motion,
            maximized: false,
            pressed: None,
            window_active: true,
            nav: NavState { back: false, forward: false, reload: true, loading: false },
            tabs_dx: 0.0,
            address_secure: self.secure,
        };
        tabbar::paint(g, self.size.0, self.size.1, &paint);
        if !self.entries.is_empty() {
            let bar = bookmark_bar::BarPaint {
                layout: &self.layout,
                entries: &self.entries,
                palette: &self.palette,
                motion: &self.motion,
                scale: self.scale,
                held: None,
            };
            bookmark_bar::paint(g, &bar);
        }
    }

    /// The tab's mark in the middle of the page, while it has no picture.
    fn mark_rect(&self) -> Rect {
        let c = self.layout.content;
        let side = (MARK * self.scale).round() as i32;
        let (cx, cy) = ((c.left + c.right) / 2, (c.top + c.bottom) / 2);
        Rect::new(cx - side / 2, cy - side / 2, cx - side / 2 + side, cy - side / 2 + side)
    }

    fn mark(&self, g: &Painter) {
        let rect = self.mark_rect();
        let rect = crate::gfx::RectF::from(rect);
        match &self.icon {
            Some(icon) => g.image(&icon.pixels.data, icon.pixels.width, icon.pixels.height, rect, 1.0),
            None => tabbar::draw_mark(g, rect, self.initial, self.private, false, &self.palette, self.scale),
        }
    }

    /// The pointer's place in the proxy: on the tab, `grip` px from its
    /// leading edge on a top strip, and at its middle.
    fn grip(&self, grip: i32) -> (i32, i32) {
        let rect = self.layout.items.first().map_or(Rect::new(0, 0, 0, 0), |i| i.rect);
        let lead = if self.layout.vertical { (12.0 * self.scale).round() as i32 } else { grip };
        grip_in_proxy(rect, lead)
    }
}

/// The pointer's place in a proxy whose tab is `tab`: `lead` px from the
/// tab's left edge and level with its middle (the strip's tab is where the
/// person took hold of it).
pub fn grip_in_proxy(tab: Rect, lead: i32) -> (i32, i32) {
    (tab.left + lead.clamp(0, tab.width().max(0)), (tab.top + tab.bottom) / 2)
}

/// The name of the picture file of a tear: `tear-` and the time in
/// nanoseconds and a count in hex (one-time).
pub fn look_file_name(nanos: u64, count: u32) -> String {
    format!("{}{:x}{:08x}{}", window_launch::LOOK_PREFIX, nanos, count, window_launch::LOOK_EXT)
}

/// A window that the proxy waits for, and the tab that goes to it.
struct Waiting {
    pid: u32,
    /// The tab that leaves: it stays in this window until the new one has it.
    tab: u64,
    /// Where its page was scrolled when it was let go.
    scroll: Option<(i64, i64)>,
    /// The picture's file made for the new window: this window deletes it
    /// when the new one does not take over.
    look: Option<PathBuf>,
    /// When the window was started: the wait for its word counts from here.
    since: Instant,
}

/// The window that moves with its only tab.
struct Solo {
    /// Where the window was when the tab was picked up (Escape goes back).
    start: RECT,
    /// The pointer's place in it, screen px.
    grab: (i32, i32),
    size: (i32, i32),
    /// The window is out of sight, below the screen, while its tab is a
    /// guest in another window (`solo_park`).
    parked: bool,
}

#[derive(Default)]
pub(super) struct TearUi {
    proxy: Option<Proxy>,
    geo: Option<Geo>,
    owned: Option<Owned>,
    picture: Picture,
    /// Where the page was scrolled when the tab was picked up.
    scroll: Option<(i64, i64)>,
    /// The tab was pulled out at this moment (for the trace).
    pulled_at: Option<Instant>,
    waiting: Option<Waiting>,
    solo: Option<Solo>,
    /// Where the session keeps this window while it is out of sight for a
    /// guest, and after its tab went (the window closes): the place it had
    /// before the drag, not the spot below the screen (`saved_place`).
    keep_place: Option<RECT>,
    /// The proxy is up and follows the pointer.
    on: bool,
    /// The proxy faded out for a guest and kept its picture (`reveal`).
    parked: bool,
    /// A count for the names of the pictures' files.
    files: u32,
}

/// What a window opened by a tear holds until it is up: the window to tell,
/// and whether the first paint and the picture are done, and the tab that
/// comes to it.
#[derive(Default)]
pub(super) struct Arrival {
    from: Option<HWND>,
    /// The picture's file name (`--look`), in the profile's `looks` folder.
    pub(super) look: Option<String>,
    painted: bool,
    look_done: bool,
    posted: bool,
    /// A tab comes from `from` by message and has not come yet.
    expects: bool,
    /// The tab that came and when, until the other window's word that it is
    /// not its to give: a tab taken after the other window gave up goes back,
    /// but only for `window_launch::CANCEL_GRACE_MS` (`arrival_cancel`).
    taken: Option<(u64, Instant)>,
}

impl Arrival {
    pub(super) fn new(from: Option<isize>, look: Option<String>, tab_comes: bool) -> Self {
        let from = from.map(|h| HWND(h as *mut _));
        Self { from, look, expects: tab_comes && from.is_some(), ..Self::default() }
    }

    /// Whether the tab of the window that opened this one has not come yet.
    pub(super) fn expects_tab(&self) -> bool {
        self.expects
    }

    /// Whether `sender` is the window that opened this one.
    pub(super) fn opened_by(&self, sender: isize) -> bool {
        self.from.is_some_and(|from| from.0 as isize == sender)
    }

    /// Whether the word to the old window can go: this window drew its chrome
    /// and the picture of the page is up (or there is none or no tab).
    pub(super) fn ready_to_say(&self) -> bool {
        self.from.is_some() && self.painted && self.look_done && !self.posted
    }
}

pub(super) fn unix_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

/// The monitor at `pt`: which one, its scale and its work area.
fn monitor_at(pt: POINT, fallback_scale: f32) -> (isize, f32, RECT) {
    unsafe {
        let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT { left: i32::MIN / 2, top: i32::MIN / 2, right: i32::MAX / 2, bottom: i32::MAX / 2 }
        };
        let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
        let scale = if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x > 0 {
            design::scale_for_dpi(dpi_x)
        } else {
            fallback_scale
        };
        (monitor.0 as isize, scale, work)
    }
}

impl App {
    // ---------- what the tab is picked up with ----------

    /// The tab was picked up (held): its page is read for the proxy now,
    /// not at the release. The scroll, one script call, and a fresh picture
    /// at full size, kept in memory (not on disk, also for a private tab).
    pub(super) fn tear_prepare(&mut self, dragged: u64, solo: bool) {
        // A new drag while the proxy of the last one waits: it goes now, and
        // the tab that was to leave stays.
        self.tear_failed("a new drag began");
        let tear = &mut self.split.tear;
        tear.scroll = None;
        tear.picture = Picture { generation: tear.picture.generation + 1, ..Picture::default() };
        tear.pulled_at = None;
        let Some(tab) = self.tabs.get(dragged) else { return };
        let Live::Ready(web) = &tab.live else {
            // A tab that sleeps has no page to ask: the place it had is kept.
            self.split.tear.scroll = self.scrolls.known(dragged, &tab.url);
            return;
        };
        web.read_scroll(dragged);
        // A window that moves with its tab shows no proxy, and no hint: only
        // the capture, for the window that it may dock in.
        self.capture_tear_picture(dragged, !solo);
        if solo {
            return;
        }
        let width = ((crate::hovercard::THUMB_WIDTH as f32) * self.scale).round() as u32;
        self.split.tear.picture.thumb = self.small_page(dragged, width);
    }

    /// `Event::Scrolled` for the tab held: the scroll that goes with it. For a
    /// tab that waits for its new window with no scroll yet (it was not
    /// picked up: "Move to new window"), the first answer is the one that goes.
    pub(super) fn tear_scroll_arrived(&mut self, id: u64, x: i64, y: i64) {
        if self.drag == Some(id) && self.split.held {
            self.split.tear.scroll = Some((x, y));
        }
        if let Some(waiting) = self.split.tear.waiting.as_mut()
            && waiting.tab == id
            && waiting.scroll.is_none()
        {
            waiting.scroll = Some((x, y));
        }
    }

    /// The scroll of tab `id`, that waits for its new window without having
    /// been picked up: a page that is up is asked (`tear_scroll_arrived` gets
    /// the answer); a tab with no page has the place that it had when it left
    /// the screen.
    pub(super) fn tear_ask_scroll(&mut self, id: u64) {
        let Some(tab) = self.tabs.get(id) else { return };
        if let Live::Ready(web) = &tab.live {
            web.read_scroll(id);
            return;
        }
        let known = self.scrolls.known(id, &tab.url);
        if let Some(waiting) = self.split.tear.waiting.as_mut()
            && waiting.tab == id
        {
            waiting.scroll = waiting.scroll.or(known);
        }
    }

    /// Asks the engine for the page at full size; a worker decodes it to the
    /// proxy's width and to the hint's panel's (never on the UI thread) and
    /// posts `WM_APP_TEAR_PICTURE`. `pixels` false: only the JPEG is kept.
    fn capture_tear_picture(&self, id: u64, pixels: bool) {
        let Some(tab) = self.tabs.get(id) else { return };
        let Live::Ready(web) = &tab.live else { return };
        if web.suspended {
            return;
        }
        let Ok(stream) = (unsafe { CreateStreamOnHGlobal(Default::default(), true) }) else { return };
        let generation = self.split.tear.picture.generation;
        // The proxy's page is as wide as this window's, at the scale of its monitor.
        let content = self.layout.content;
        let width = content.width().max(1) as u32;
        let kept = stream.clone();
        let window = self.hwnd.0 as isize;
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
            let Some(full) = result.ok().and_then(|_| image::stream_bytes(&kept)) else { return Ok(()) };
            let _ = std::thread::Builder::new().name("tear picture".into()).spawn(move || {
                let (mut shown, mut half) = (None, None);
                if pixels {
                    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                    // The split hint's panel shows the page at its own size
                    // (`split_hint::fit_picture`). The proxy's picture is the
                    // same one when the capture is not wider than the window.
                    let native = image::decode_fit(&full, u32::MAX);
                    shown = match &native {
                        Some(native) if native.width <= width => {
                            Some(Pixels { width: native.width, height: native.height, data: native.data.clone() })
                        }
                        _ => image::decode_fit(&full, width),
                    };
                    // Where the content is is found here, once, and never on the UI thread.
                    half = native.map(PagePicture::new);
                    if com {
                        unsafe { CoUninitialize() };
                    }
                }
                if let Ok(mut slot) = ARRIVED.lock() {
                    *slot = Some(Arrived { generation, jpeg: full, pixels: shown, half });
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(window as *mut _)), WM_APP_TEAR_PICTURE, WPARAM(0), LPARAM(0));
                }
            });
            Ok(())
        }));
        let _ =
            unsafe { web.webview.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG, &stream, &handler) };
    }

    /// `WM_APP_TEAR_PICTURE`: the full picture is here. The proxy that is up
    /// is drawn again with it, once.
    pub(super) fn tear_picture_arrived(&mut self) {
        let Some(arrived) = ARRIVED.lock().ok().and_then(|mut slot| slot.take()) else { return };
        let wanted = self.split.tear.picture.generation;
        if arrived.generation != wanted || self.drag.is_none() {
            return;
        }
        let tear = &mut self.split.tear;
        tear.picture.full = arrived.pixels;
        tear.picture.half = arrived.half.map(Rc::new);
        tear.picture.jpeg = Some(arrived.jpeg);
        crate::diag::trace(|| format!("tear: page picture arrived (unix_ms {})", unix_ms()));
        // A proxy that waits out of sight for a guest has the picture too.
        if tear.on || tear.parked {
            self.tear_repaint();
        }
        // A hint that is up shows the page in its panel from now on.
        self.hint_picture_arrived();
    }

    // ---------- the proxy follows the pointer ----------

    /// This window's size in pixels, as the window of the tab will be: the
    /// size it has restored (a maximized window gives its normal size).
    fn tear_source_size(&self) -> (i32, i32) {
        let mut rect = RECT::default();
        unsafe {
            let mut placement =
                WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if (IsZoomed(self.hwnd).as_bool() || self.fullscreen.on())
                && GetWindowPlacement(self.hwnd, &mut placement).is_ok()
            {
                rect = placement.rcNormalPosition;
            } else {
                let _ = GetWindowRect(self.hwnd, &mut rect);
            }
        }
        (rect.right - rect.left, rect.bottom - rect.top)
    }

    /// The invisible frame of this window (its rect less what DWM draws), at
    /// this window's scale. A window that is maximized or full screen has none
    /// on screen, so the frame the normal window has is taken from the
    /// system's metrics.
    fn tear_source_frame(&self) -> tear_proxy::Insets {
        use windows::Win32::{
            Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            UI::HiDpi::GetSystemMetricsForDpi,
        };
        unsafe {
            if !IsZoomed(self.hwnd).as_bool() && !IsIconic(self.hwnd).as_bool() && !self.fullscreen.on() {
                let (mut outer, mut seen) = (RECT::default(), RECT::default());
                if GetWindowRect(self.hwnd, &mut outer).is_ok()
                    && DwmGetWindowAttribute(
                        self.hwnd,
                        DWMWA_EXTENDED_FRAME_BOUNDS,
                        &mut seen as *mut RECT as *mut _,
                        std::mem::size_of::<RECT>() as u32,
                    )
                    .is_ok()
                    && seen.right > seen.left
                {
                    let frame = tear_proxy::Insets {
                        left: (seen.left - outer.left).max(0),
                        right: (outer.right - seen.right).max(0),
                        bottom: (outer.bottom - seen.bottom).max(0),
                    };
                    return frame;
                }
            }
            let dpi = (self.scale * 96.0).round() as u32;
            let side = GetSystemMetricsForDpi(SM_CXFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
            tear_proxy::Insets { left: side, right: side, bottom: side }
        }
    }

    /// The strip and the window of the proxy at `scale` and `size`.
    fn tear_owned(&self, dragged: u64, scale: f32, size: (i32, i32)) -> Option<Owned> {
        let tab = self.tabs.get(dragged)?;
        let pinned = tab.pinned && !tab.private;
        let icon = if tab.private { None } else { crate::favicon::for_url(&tab.url) };
        let info = TabInfo {
            id: tab.id,
            label: tab.label(),
            initial: tab.initial(),
            pinned,
            asleep: false,
            loading: false,
            private: tab.private,
            icon: icon.clone(),
            group: None,
            address: Some(&tab.url),
        };
        let mut layout = tabbar::layout_chrome_with(
            &[info],
            &[],
            size.0,
            size.1,
            self.vertical,
            self.collapsed,
            self.compact,
            &Metrics { scale },
            self.extension_slots(),
            None,
            false,
            None,
            self.profiles_shown(),
            self.settings.show_address_bar,
        );
        // The bar's widths are measured at this window's scale.
        let entries = if scale == self.scale && self.settings.show_bookmarks_bar && !self.collapsed {
            self.place_bookmarks_in(&mut layout);
            self.bookmark_entries().to_vec()
        } else {
            Vec::new()
        };
        // The strip's painter takes its card, its live tab and its marks from a
        // motion that has run once, at rest.
        let mut motion = tabbar::Motion::new(true);
        motion.advance(&layout, Some(tab.id), None, false, Instant::now());
        Some(Owned {
            layout,
            palette: self.palette,
            scale,
            id: tab.id,
            label: tab.label().to_string(),
            address: tab.url.clone(),
            initial: tab.initial(),
            pinned,
            private: tab.private,
            icon,
            secure: crate::omnibox::is_secure(&tab.url, &self.cert_hosts),
            extension_initials: self.extension_initials(),
            entries,
            motion,
            size,
        })
    }

    /// Draws the proxy over the data (`show`, at `rect`) or redraws it
    /// where it is (`repaint`).
    fn tear_draw(&self, rect: Option<RECT>) -> bool {
        let tear = &self.split.tear;
        let (Some(proxy), Some(owned)) = (&tear.proxy, &tear.owned) else { return false };
        let chrome = |g: &Painter| owned.chrome(g);
        let mark = |g: &Painter| owned.mark(g);
        let scene = Scene {
            size: owned.size,
            scale: owned.scale,
            dark: owned.palette.dark,
            ground: owned.palette.field,
            line: owned.palette.line,
            content: owned.layout.content,
            card_radius: if owned.layout.card { tabbar::CARD_RADIUS * owned.scale } else { 0.0 },
            picture: tear.picture.shot(),
            chrome: &chrome,
            overlay: Some((owned.mark_rect(), &mark)),
        };
        match rect {
            Some(rect) => proxy.show(rect, &scene),
            None => proxy.repaint(&scene),
        }
    }

    fn tear_repaint(&mut self) {
        let started = Instant::now();
        if self.tear_draw(None) {
            crate::diag::trace(|| {
                format!(
                    "tear: proxy drawn again with the picture in {:.1} ms",
                    started.elapsed().as_secs_f64() * 1000.0
                )
            });
        }
    }

    /// The tab is torn: the proxy is under the pointer at (`x`, `y`) (client
    /// px), at once, and moves with it. Drawn when it first shows and when
    /// the monitor under the pointer has another scale; moved otherwise.
    pub(super) fn tear_follow(&mut self, dragged: u64, x: i32, y: i32) {
        let pointer = self.drag_screen_point(x, y);
        let (monitor, scale, work) = monitor_at(pointer, self.scale);
        if self.split.tear.proxy.is_none() {
            self.split.tear.proxy = Proxy::create(self.hwnd).ok();
        }
        // A proxy that went out of sight for a guest comes back as it is, if
        // the monitor under the pointer has the same scale.
        let kept = self.split.tear.parked && self.split.tear.proxy.as_ref().is_some_and(Proxy::kept);
        let rebuild = self.split.tear.geo.as_ref().is_none_or(|g| g.monitor != monitor || g.scale != scale)
            || (!self.split.tear.on && !kept)
            || self.split.tear.owned.is_none();
        if self.split.tear.proxy.is_none() {
            // No window for it: the floating tab stands in.
            self.show_ghost(dragged, x, y);
            return;
        }
        if rebuild {
            let outer = tear_proxy::window_size(self.tear_source_size(), self.scale, scale, work);
            let frame = self.tear_source_frame().scaled(self.scale, scale);
            let seen = tear_proxy::visible_rect(RECT { left: 0, top: 0, right: outer.0, bottom: outer.1 }, frame);
            let size = (seen.right - seen.left, seen.bottom - seen.top);
            let Some(owned) = self.tear_owned(dragged, scale, size) else { return };
            let press = self.split.press.map_or(0.0, |(_, _, grip)| grip);
            let grip = owned.grip((press * scale / self.scale).round() as i32);
            self.split.tear.geo = Some(Geo { monitor, scale, work, size, frame, grip });
            self.split.tear.owned = Some(owned);
        }
        let Some(geo) = &self.split.tear.geo else { return };
        let rect = tear_proxy::proxy_rect((pointer.x, pointer.y), geo.grip, geo.size, geo.work);
        if rebuild {
            let started = Instant::now();
            let first = !self.split.tear.on;
            self.split.ghost.hide_now();
            if !self.tear_draw(Some(rect)) {
                return;
            }
            self.split.tear.on = true;
            let took = started.elapsed().as_secs_f64() * 1000.0;
            let since = self.split.tear.pulled_at.get_or_insert(started).elapsed().as_secs_f64() * 1000.0;
            crate::diag::trace(|| {
                format!(
                    "tear: proxy {} {}x{} at ({}, {}) drawn in {took:.1} ms, {since:.1} ms after the pull-out (unix_ms {})",
                    if first { "shown" } else { "drawn again" },
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    rect.left,
                    rect.top,
                    unix_ms()
                )
            });
        } else if !self.split.tear.on {
            // Back from a guest: the same picture fades in under the pointer,
            // and nothing is drawn again.
            let revealed = self.split.tear.proxy.as_ref().is_some_and(|p| p.reveal(rect));
            self.split.tear.on = revealed;
            self.split.tear.parked = !revealed;
            crate::diag::trace(|| format!("tear: the proxy fades back in (unix_ms {})", unix_ms()));
        } else if let Some(proxy) = &self.split.tear.proxy {
            proxy.move_to(rect.left, rect.top);
        }
    }

    /// The tab is a guest in another window: the proxy fades out with the
    /// popover's fade and keeps its picture, so that it comes back whole
    /// when the tab leaves that window.
    pub(super) fn tear_park(&mut self) {
        if !self.split.tear.on {
            return;
        }
        self.split.tear.on = false;
        self.split.tear.parked = true;
        self.split.tear.pulled_at = None;
        if let Some(proxy) = &self.split.tear.proxy {
            proxy.fade_away();
        }
        crate::diag::trace(|| format!("tear: the proxy fades out for a guest (unix_ms {})", unix_ms()));
    }

    /// Where the page was scrolled when the tab was picked up.
    pub(super) fn scroll_read(&self) -> Option<(i64, i64)> {
        self.split.tear.scroll
    }

    /// The tab is out of the torn phase (back over the strip, or over a zone
    /// of the page): the proxy goes at once, so that it and the floating tab
    /// or the hint are never on screen together.
    pub(super) fn tear_hide(&mut self) {
        if !self.split.tear.on {
            // A proxy that waits out of sight for a guest goes with the rest.
            if std::mem::take(&mut self.split.tear.parked)
                && let Some(proxy) = &self.split.tear.proxy
            {
                proxy.hide_now();
            }
            return;
        }
        self.split.tear.on = false;
        self.split.tear.pulled_at = None;
        if let Some(proxy) = &self.split.tear.proxy {
            proxy.hide_now();
        }
        crate::diag::trace(|| format!("tear: proxy hidden (unix_ms {})", unix_ms()));
    }

    /// The drag ends with nothing torn (Escape, the mouse taken): the proxy
    /// goes, and what was kept of the page.
    pub(super) fn tear_abort(&mut self) {
        self.tear_hide();
        let tear = &mut self.split.tear;
        tear.picture = Picture { generation: tear.picture.generation + 1, ..Picture::default() };
        tear.owned = None;
        tear.geo = None;
        tear.scroll = None;
        tear.pulled_at = None;
    }

    // ---------- the release ----------

    /// The tab is let go in the torn phase: another window of the profile
    /// under the pointer takes it; else a new window opens where the proxy
    /// is, and the proxy waits for it.
    pub(super) fn tear_release(&mut self, dragged: u64, screen: POINT) {
        let Some(mut transfer) = self.tab_transfer(dragged) else {
            self.dock_cancel();
            self.tear_abort();
            return;
        };
        if let Some((x, y)) = self.split.tear.scroll {
            (transfer.scroll_x, transfer.scroll_y) = (x, y);
        }
        // Over the strip of another window the tab is a guest there: the
        // release lands it, and no window opens. Over its page there is no
        // guest, and the tab gets a window of its own, as it does anywhere.
        if self.dock_commit(dragged, screen) {
            self.tear_abort();
            self.take_transferred(dragged);
            return;
        }
        // A tab that may not cross is never let go (the phase has not torn it
        // either; the address may have changed since).
        if !window_launch::may_cross(&transfer) {
            self.tear_abort();
            return;
        }
        // A window that did not take the tab: the proxy is back under the pointer.
        if self.split.tear.parked {
            self.tear_follow(dragged, 0, 0);
        }
        // The proxy where the pointer is now.
        let (Some(geo), Some(proxy)) = (&self.split.tear.geo, &self.split.tear.proxy) else {
            self.tear_abort();
            return;
        };
        let seen = tear_proxy::proxy_rect((screen.x, screen.y), geo.grip, geo.size, geo.work);
        proxy.move_to(seen.left, seen.top);
        // The window gets the proxy's rect with its invisible frame around it.
        let rect = tear_proxy::outer_rect(seen, geo.frame);
        let size = (rect.right - rect.left, rect.bottom - rect.top);
        let look = if transfer.private { None } else { self.write_tear_look() };
        let torn = Torn {
            size: Some(size),
            look: look.as_ref().and_then(|p| p.file_name()).and_then(|n| n.to_str()).map(str::to_string),
            from: Some(self.hwnd.0 as isize),
            tab_comes: true,
        };
        let scroll = self.split.tear.scroll;
        if self.tear_open_window(dragged, Some((rect.left, rect.top)), torn, scroll, look) {
            let tear = &mut self.split.tear;
            tear.on = false;
            tear.parked = false;
            tear.picture = Picture { generation: tear.picture.generation + 1, ..Picture::default() };
            tear.owned = None;
        } else {
            self.tear_abort();
        }
    }

    /// Opens the new window for the tab `tab` and waits for it to say that it is
    /// up (`tear_ready`): the tab stays in this window, faded in its place as
    /// while it was pulled out, until the new window has it. `look`: the
    /// picture's file named in `torn`, deleted here if the window does not
    /// take over. Returns false when the window did not start (the file goes).
    pub(super) fn tear_open_window(
        &mut self,
        tab: u64,
        at: Option<(i32, i32)>,
        mut torn: Torn,
        scroll: Option<(i64, i64)>,
        look: Option<PathBuf>,
    ) -> bool {
        // One new window at a time: a tab already on its way goes back first.
        self.tear_failed("another tab leaves");
        torn.from = Some(self.hwnd.0 as isize);
        torn.tab_comes = true;
        let profile = crate::profile_launch::current();
        match window_launch::spawn_window(profile, at, &torn) {
            Ok(pid) => {
                if let Some(proxy) = &self.split.tear.proxy {
                    proxy.hold();
                }
                crate::diag::trace(|| {
                    format!("tear: window {pid} started, the tab goes when it is up (unix_ms {})", unix_ms())
                });
                self.split.tear.waiting = Some(Waiting { pid, tab, scroll, look, since: Instant::now() });
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_READY, window_launch::READY_POLL_MS, Some(on_ready_timeout));
                }
                // The tab shows as pulled out, not as if it stayed.
                self.motion.set_lift(Some(tabbar::Lift {
                    id: tab,
                    at: 0.0,
                    vertical: self.layout.vertical,
                    out: true,
                }));
                self.invalidate_strip();
                true
            }
            Err(error) => {
                crate::diag::trace(|| format!("tear: the new window did not start: {error}"));
                if let Some(file) = look {
                    let _ = std::fs::remove_file(file);
                }
                false
            }
        }
    }

    /// The picture of the page for the new window: a file in the profile's
    /// `looks` folder with a name that is used once. Only what was captured
    /// (the picture of a tab that was not live is not asked for).
    pub(super) fn write_tear_look(&mut self) -> Option<PathBuf> {
        let jpeg = self.split.tear.picture.jpeg.as_ref().filter(|j| j.len() >= look::MIN_BYTES)?;
        let dir = crate::storage::data_dir().join(look::DIR);
        std::fs::create_dir_all(&dir).ok()?;
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        self.split.tear.files += 1;
        let file = dir.join(look_file_name(nanos, self.split.tear.files));
        std::fs::write(&file, jpeg).ok()?;
        Some(file)
    }

    /// `NeaTearReady`: the new window is up and can take the tab. Only the one
    /// that was started counts (`window_launch::ready_matches`), and the window
    /// that the message names must be a window of this profile made by that
    /// process: the tab goes nowhere else.
    pub(super) fn tear_ready(&mut self, wparam: usize, lparam: isize) {
        let pending = self.split.tear.waiting.as_ref().map(|w| w.pid);
        let Some(ready) = window_launch::ready_matches(pending, wparam, lparam) else {
            crate::diag::trace(|| format!("tear: a ready message nobody waits for was ignored (wParam {wparam})"));
            return;
        };
        let Some(waiting) = self.split.tear.waiting.as_ref() else { return };
        let (pid, tab_id, scroll) = (waiting.pid, waiting.tab, waiting.scroll);
        let Ready::Window(handle) = ready else {
            self.tear_failed("the new window takes no tab");
            return;
        };
        let window = HWND(handle as *mut _);
        let profile = crate::profile_launch::current();
        if !crate::profile_launch::is_window_of_profile(window, profile)
            || crate::profile_launch::window_process(window) != pid
        {
            self.tear_failed("the ready message names a window that is not the new one");
            return;
        }
        crate::diag::trace(|| format!("tear: the new window says it is up (unix_ms {})", unix_ms()));
        // The tab as it is now: the page may have moved on, or the tab may be gone.
        let Some(mut tab) = self.tab_transfer(tab_id) else {
            self.tear_failed("the tab is gone");
            return;
        };
        if let Some((x, y)) = scroll {
            (tab.scroll_x, tab.scroll_y) = (x, y);
        }
        if !window_launch::may_cross(&tab) {
            self.tear_failed("the tab may not cross");
            return;
        }
        let started = Instant::now();
        let sent = window_launch::send_tab(window, self.hwnd, &tab, window_launch::SEND_TIMEOUT_MS);
        let took = started.elapsed().as_secs_f64() * 1000.0;
        crate::diag::trace(|| {
            format!("tear: the new window answered {sent:?} in {took:.1} ms (unix_ms {})", unix_ms())
        });
        match sent {
            Sent::Taken => self.tear_taken(),
            Sent::Refused => self.tear_failed_to(window, "the new window did not take the tab"),
            Sent::Lost => self.tear_failed_to(window, "the new window did not answer in time"),
        }
    }

    /// The new window has the tab, on disk: this one lets it go, and the proxy
    /// leaves with the popover's fade.
    fn tear_taken(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_READY);
        }
        let Some(waiting) = self.split.tear.waiting.take() else { return };
        self.motion.set_lift(None);
        if self.tabs.get(waiting.tab).is_some() {
            self.take_transferred(waiting.tab);
        }
        if let Some(proxy) = &self.split.tear.proxy {
            proxy.hide();
        }
        crate::diag::trace(|| format!("tear: the tab left, the proxy fades out (unix_ms {})", unix_ms()));
    }

    /// One look at the tab that waits for its new window: it is let go when
    /// the new process ended or no word came in time (`ready_verdict`).
    fn tear_poll(&mut self) {
        let Some(waiting) = self.split.tear.waiting.as_ref() else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_READY);
            }
            return;
        };
        let waited = waiting.since.elapsed().as_millis() as u64;
        if let Some(why) = window_launch::ready_verdict(waited, window_launch::process_gone(waiting.pid)) {
            self.tear_failed(why);
        }
    }

    /// The tab does not leave: no `NeaTearReady` in time, a refusal, a new
    /// drag, a tab that went. The tab is shown again as before the drag, the
    /// proxy goes, and the new window is told to go if it can be found (else
    /// it goes by itself, `window_launch::ARRIVAL_WAIT_MS`).
    pub(super) fn tear_failed(&mut self, why: &str) {
        let Some(waiting) = self.split.tear.waiting.as_ref() else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_READY);
            }
            return;
        };
        let window = crate::profile_launch::window_of_process(waiting.pid, crate::profile_launch::current());
        match window {
            Some(window) => self.tear_failed_to(window, why),
            None => self.tear_back(why, None),
        }
    }

    /// `tear_failed`, with the new window known: it is told, by a posted
    /// message, so that a window that took the tab after all (its answer came
    /// too late) gives it back once it has dealt with the tab.
    fn tear_failed_to(&mut self, window: HWND, why: &str) {
        self.tear_back(why, Some(window));
    }

    fn tear_back(&mut self, why: &str, window: Option<HWND>) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_READY);
        }
        let Some(waiting) = self.split.tear.waiting.take() else { return };
        if let Some(window) = window {
            unsafe {
                let _ = PostMessageW(
                    Some(window),
                    window_launch::cancel_message(),
                    WPARAM(self.hwnd.0 as usize),
                    LPARAM(0),
                );
            }
        }
        if let Some(file) = waiting.look {
            let _ = std::fs::remove_file(file);
        }
        // The tab is shown as it was before the drag.
        if self.motion.lift().is_some_and(|lift| lift.id == waiting.tab && lift.out) {
            self.motion.set_lift(None);
        }
        self.invalidate_strip();
        if let Some(proxy) = &self.split.tear.proxy {
            proxy.hide();
        }
        crate::diag::trace(|| format!("tear: the tab stays, the proxy fades out ({why}) (unix_ms {})", unix_ms()));
    }

    /// This window closes: a tab on its way to a new window stays here (it is
    /// in this window's session), the new window is told, and the proxy goes.
    pub(super) fn tear_shutdown(&mut self) {
        self.tear_failed("this window closes");
        if let Some(proxy) = &self.split.tear.proxy {
            proxy.hide_now();
        }
    }

    // ---------- a window with one tab moves with it ----------

    /// The only tab of a window (the main one too) is picked up: the window
    /// itself follows the pointer, and nothing floats. Not when the window is
    /// maximized, minimized or full screen: it has no place to move.
    pub(super) fn solo_begin(&mut self, dragged: u64) -> bool {
        let eligible = self.tabs.count() == 1
            && self.tabs.get(dragged).is_some()
            && !self.fullscreen.on()
            && unsafe { !IsZoomed(self.hwnd).as_bool() && !IsIconic(self.hwnd).as_bool() };
        if !eligible {
            return false;
        }
        let mut rect = RECT::default();
        let mut pointer = POINT::default();
        unsafe {
            if GetWindowRect(self.hwnd, &mut rect).is_err() || GetCursorPos(&mut pointer).is_err() {
                return false;
            }
        }
        self.split.tear.solo = Some(Solo {
            start: rect,
            grab: (pointer.x - rect.left, pointer.y - rect.top),
            size: (rect.right - rect.left, rect.bottom - rect.top),
            parked: false,
        });
        crate::diag::trace(|| format!("tear: the window follows its only tab (unix_ms {})", unix_ms()));
        true
    }

    pub(super) fn solo_active(&self) -> bool {
        self.split.tear.solo.is_some()
    }

    /// The window goes where the pointer takes it. A window whose size
    /// changed meanwhile (another monitor's scale) keeps the same grip,
    /// in proportion.
    pub(super) fn solo_follow(&mut self) {
        let Some(solo) = &mut self.split.tear.solo else { return };
        let mut pointer = POINT::default();
        let mut rect = RECT::default();
        unsafe {
            if GetCursorPos(&mut pointer).is_err() || GetWindowRect(self.hwnd, &mut rect).is_err() {
                return;
            }
        }
        let size = (rect.right - rect.left, rect.bottom - rect.top);
        if size != solo.size && solo.size.0 > 0 && solo.size.1 > 0 {
            solo.grab = (
                (solo.grab.0 as i64 * size.0 as i64 / solo.size.0 as i64) as i32,
                (solo.grab.1 as i64 * size.1 as i64 / solo.size.1 as i64) as i32,
            );
            solo.size = size;
        }
        let (x, y) = (pointer.x - solo.grab.0, pointer.y - solo.grab.1);
        solo.parked = false;
        self.split.tear.keep_place = None;
        if (x, y) != (rect.left, rect.top) {
            unsafe {
                let _ = SetWindowPos(self.hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }

    /// The tab is let go: the window stays where it is, its pages and
    /// popups told once. Over another window of the profile it merges into it
    /// instead. Returns whether the tab went to another window.
    pub(super) fn solo_end(&mut self, dragged: u64, screen: POINT) -> bool {
        let Some(start) = self.split.tear.solo.as_ref().map(|s| s.start) else {
            return false;
        };
        // Over the strip of another window the tab is a guest there: the
        // release lands it, and this window, with nothing in it, closes.
        if self.dock_commit(dragged, screen) {
            self.split.tear.solo = None;
            self.tear_abort();
            self.take_transferred(dragged);
            // A tab came to this window while it was out of sight (a link, a
            // pop-up): the window stays, and it stays where it was before the
            // drag, which is also what it saves.
            if self.tabs.count() > 0 {
                self.solo_back_to(start);
            }
            return true;
        }
        // The window is back under the pointer if it was out of sight.
        self.solo_unpark();
        self.split.tear.solo = None;
        // Its top stays where it can be reached.
        let mut rect = RECT::default();
        unsafe {
            if GetWindowRect(self.hwnd, &mut rect).is_ok() {
                let (_, _, work) = monitor_at(screen, self.scale);
                let fit = super::fit_in_work_area(rect, work);
                if (fit.left, fit.top) != (rect.left, rect.top) {
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        fit.left,
                        fit.top,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
        self.window_moved();
        self.tear_abort();
        false
    }

    /// A window that did not close after its tab left goes back to the place it
    /// had before the drag, fitted to the screens as they are, and saves that
    /// place (not the spot below the screen).
    fn solo_back_to(&mut self, start: RECT) {
        self.split.tear.keep_place = None;
        let (_, _, work) = monitor_at(POINT { x: start.left, y: start.top }, self.scale);
        let fit = super::fit_in_work_area(start, work);
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, fit.left, fit.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.window_moved();
    }

    /// A window that is out of sight for a guest gained a tab (a link from
    /// another program, a pop-up): it is no longer a window with one tab, and
    /// it is not left below the screen. The drag ends, the guest goes and the
    /// window comes back, at once (`abort_drag`).
    pub(super) fn solo_gained_tab(&mut self) -> bool {
        // (`abort_drag` puts the window back and ends the drag.)
        let parked = self.split.tear.solo.as_ref().is_some_and(|s| s.parked);
        parked && self.tabs.count() > 1 && self.abort_drag("the window gained a tab while out of sight", true)
    }

    /// The window is out of sight while its tab is a guest in another
    /// window: below the screen, not hidden, so that it keeps the mouse
    /// capture and the keyboard (Escape).
    pub(super) fn solo_park(&mut self) {
        let Some(solo) = &mut self.split.tear.solo else { return };
        if solo.parked {
            return;
        }
        solo.parked = true;
        self.split.tear.keep_place = Some(solo.start);
        let mut rect = RECT::default();
        unsafe {
            if GetWindowRect(self.hwnd, &mut rect).is_err() {
                return;
            }
            let below = GetSystemMetrics(SM_YVIRTUALSCREEN) + GetSystemMetrics(SM_CYVIRTUALSCREEN) + 200;
            let _ = SetWindowPos(self.hwnd, None, rect.left, below, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        crate::diag::trace(|| format!("tear: the window goes out of sight for a guest (unix_ms {})", unix_ms()));
    }

    /// The window is under the pointer again, if a guest had it out of sight.
    fn solo_unpark(&mut self) {
        if self.split.tear.solo.as_ref().is_some_and(|s| s.parked) {
            self.solo_follow();
        }
    }

    /// Escape (and every exit with no release): the window goes back to where
    /// it was, fitted to the screens as they are now.
    pub(super) fn solo_cancel(&mut self) {
        let Some(solo) = self.split.tear.solo.take() else { return };
        self.solo_back_to(solo.start);
        self.tear_abort();
    }

    /// The window moved (or finished moving): what follows it is told once.
    /// A move that the tab drives tells nothing per step (`moving_by_tab`).
    pub(super) fn window_moved(&mut self) {
        self.session_dirty = true;
        self.autofill_follow();
        self.place_omnibar();
        self.space_name_follow();
        // The engine places its own popups from the window position.
        for id in self.visible_tabs() {
            if let Some(Live::Ready(web)) = self.tabs.get(id).map(|t| &t.live) {
                web.parent_moved();
            }
        }
    }

    /// Whether the person drags this window or a torn tab: Windows' own move
    /// loop, a window that follows its tab, or the proxy of a torn tab that
    /// follows the pointer. A call into the engine holds the thread for as
    /// long as it takes, and the window or the proxy stops following the
    /// pointer for that time: the sleep pass and the spare wait.
    pub(super) fn drags_window_or_tab(&self) -> bool {
        drags_window_or_tab(
            super::frame_ui::in_size_move(),
            self.split.tear.on && self.split.held,
            self.split.tear.solo.is_some(),
        )
    }

    /// The window moves by its own tab (`WM_MOVE` tells nothing then).
    pub(super) fn moving_by_tab(&self) -> bool {
        self.split.tear.solo.is_some()
    }

    /// The place the session writes instead of the window's own: a window
    /// that is out of sight for a guest, or closing after its tab docked, is
    /// below the screen, and a next start must not open it there.
    pub(super) fn saved_place(&self) -> Option<RECT> {
        self.split.tear.keep_place
    }

    // ---------- the new window ----------

    /// The first paint of this window is done (for a window that a tear
    /// opened).
    pub(super) fn arrival_painted(&mut self) {
        self.torn.painted = true;
        self.arrival_say();
    }

    /// The picture of the page is up, or there is none or it failed.
    pub(super) fn arrival_look_done(&mut self) {
        self.torn.look_done = true;
        self.arrival_say();
    }

    /// Tells the old window that this one is on screen, once.
    fn arrival_say(&mut self) {
        if !self.torn.ready_to_say() {
            return;
        }
        self.torn.posted = true;
        let Some(from) = self.torn.from else { return };
        // The handle came from a command line: it must be a Nea window of this profile.
        if !crate::profile_launch::is_window_of_profile(from, crate::profile_launch::current()) {
            crate::diag::trace(|| "tear: the window to tell is not one of this profile".to_string());
            return;
        }
        let pid = std::process::id() as usize;
        // A window that takes a tab says which window it is: the tab goes there.
        let window = if self.torn.expects_tab() { self.hwnd.0 as isize } else { 0 };
        unsafe {
            let _ = PostMessageW(Some(from), window_launch::ready_message(), WPARAM(pid), LPARAM(window));
        }
        crate::diag::trace(|| format!("tear: told the old window that this one is up (unix_ms {})", unix_ms()));
    }

    /// A window that waits for its tab starts the wait: it goes when no tab
    /// comes in `window_launch::ARRIVAL_WAIT_MS` (the old window died, or it
    /// had a failure and could not say so).
    pub(super) fn arrival_wait(&mut self) {
        if !self.torn.expects_tab() {
            return;
        }
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_ARRIVAL, window_launch::ARRIVAL_WAIT_MS, Some(on_arrival_timeout));
        }
    }

    /// No tab came, or the old window said there is none: the window goes, and
    /// leaves no file of tabs and no picture (`shutdown` removes both).
    fn arrival_gave_up(&mut self, why: &str) {
        if !self.torn.expects_tab() {
            return;
        }
        crate::diag::trace(|| format!("tear: this window gets no tab and closes ({why}) (unix_ms {})", unix_ms()));
        self.arrival_close();
    }

    fn arrival_close(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_ARRIVAL);
        }
        self.torn.expects = false;
        self.drop_slot = true;
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    /// The old window sends its tab (`receive_tab`). It is taken only from the
    /// window that opened this one, once, by a window that can keep it: not
    /// locked, and with a file of tabs that can be written. The tab is made
    /// and shown at the front, and the file of tabs is on disk before this
    /// answers "taken": the old window drops its own tab on that word.
    pub(super) fn arrival_take(&mut self, from: isize, tab: window_launch::TabTransfer) -> bool {
        let opener = self.torn.from.map(|h| h.0 as isize);
        if !window_launch::tab_accepted(self.torn.expects, opener, from) {
            return false;
        }
        if self.locked() || self.session_held() {
            crate::diag::trace(|| "tear: this window cannot keep the tab (locked, or its file is held)".to_string());
            return false;
        }
        let id = self.insert_transferred(&tab);
        self.tabs.select(id);
        let saved = Instant::now();
        if let Err(why) = self.save_session_flushed(Duration::from_millis(crate::dock::SAVE_BEFORE_ANSWER_MS)) {
            crate::diag::trace(|| format!("tear: the tab is not taken, its file did not reach the disk: {why}"));
            self.undo_transferred(id, None);
            return false;
        }
        crate::diag::trace(|| {
            format!(
                "tear: the tab is on disk before the answer ({} ms) (unix_ms {})",
                saved.elapsed().as_millis(),
                unix_ms()
            )
        });
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_ARRIVAL);
        }
        self.torn.expects = false;
        self.torn.taken = Some((id, Instant::now()));
        self.relayout();
        // The picture that stood over the empty page area is this tab's now.
        self.adopt_launch_look(id);
        self.focus_page();
        true
    }

    /// `NeaTearCancel`: the window that opened this one keeps its tab (it did
    /// not hear this window in time, or its send failed). A window that has no
    /// tab closes; one that took the tab all the same (the answer came too
    /// late) lets it go and closes, so that the tab exists once. That holds
    /// only just after the take (`window_launch::cancel_verdict`): later, the
    /// word is ignored and the tab stays.
    pub(super) fn arrival_cancel(&mut self, sender: isize) {
        if !self.torn.opened_by(sender) {
            return;
        }
        let ago = self.torn.taken.map(|(_, at)| at.elapsed().as_millis() as u64);
        match window_launch::cancel_verdict(ago, self.torn.expects_tab()) {
            window_launch::CancelVerdict::GiveBack => {
                if let Some((id, _)) = self.torn.taken.take() {
                    crate::diag::trace(|| "tear: the old window kept the tab, this one gives it back".to_string());
                    self.scrolls.forget(id);
                    self.tabs.take(id);
                    self.arrival_close();
                }
            }
            window_launch::CancelVerdict::Close => self.arrival_gave_up("the old window told it to go"),
            window_launch::CancelVerdict::Ignore => {
                if self.torn.taken.take().is_some() {
                    crate::diag::trace(|| {
                        format!(
                            "tear: a late word that the old window keeps the tab was ignored ({} ms after the take)",
                            ago.unwrap_or(0)
                        )
                    });
                }
            }
        }
    }

    /// For the script control: the proxy, the phase and what waits.
    pub(super) fn tear_state(&self) -> serde_json::Value {
        let s = tear_proxy::state();
        serde_json::json!({
            "up": s.up,
            "level": s.level,
            "holding": s.holding,
            "rect": s.rect,
            "draws": s.draws,
            "repaints": s.repaints,
            "moves": s.moves,
            "move_ms_max": s.move_ms_max,
            "move_ms_total": s.move_ms_total,
            "last_draw_ms": s.last_draw_ms,
            "on": self.split.tear.on,
            "parked": self.split.tear.parked,
            "solo_parked": self.split.tear.solo.as_ref().is_some_and(|s| s.parked),
            "waiting": self.split.tear.waiting.as_ref().map(|w| w.pid),
            "solo": self.split.tear.solo.is_some(),
            "scroll": self.split.tear.scroll,
            "picture": {
                "thumb": self.split.tear.picture.thumb.is_some(),
                "full": self.split.tear.picture.full.is_some(),
                "jpeg_bytes": self.split.tear.picture.jpeg.as_ref().map(Vec::len),
            },
        })
    }
}

impl TearUi {
    /// The held page at its own size, for the split hint's panel, once it is here.
    pub(super) fn page_picture(&self) -> Option<&Rc<PagePicture>> {
        self.picture.half.as_ref()
    }

    /// A new window was started for a tab and has not taken it yet.
    pub(super) fn waiting_for_window(&self) -> bool {
        self.waiting.is_some()
    }
}

/// The poll of a tab that waits for its new window. The timer keeps going
/// while the window is waited for; the app being busy only delays the next look.
unsafe extern "system" fn on_ready_timeout(_hwnd: HWND, _: u32, _: usize, _: u32) {
    with_app(|app| app.tear_poll());
}

unsafe extern "system" fn on_arrival_timeout(hwnd: HWND, _: u32, id: usize, _: u32) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
    if with_app(|app| app.arrival_gave_up("no tab came in time")).is_none() {
        unsafe {
            SetTimer(Some(hwnd), TIMER_ARRIVAL, 30, Some(on_arrival_timeout));
        }
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../../tests/unit/app/tear_ui.rs"]
#[rustfmt::skip]
mod tests;
