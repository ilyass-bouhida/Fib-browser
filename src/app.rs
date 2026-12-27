//! The window and the app state: commands, the tab life cycle (live,
//! suspended, asleep) and persistence. One thread, one window.

use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;
use windows::{
    Win32::{
        Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, CLEARTYPE_QUALITY, CreateFontIndirectW, DeleteObject, EndPaint, GetMonitorInfoW, HFONT,
            InvalidateRect, LOGFONTW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
            MonitorFromRect, PAINTSTRUCT,
        },
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData},
            LibraryLoader::GetModuleHandleW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        },
        UI::{
            Controls::WM_MOUSELEAVE,
            Input::KeyboardAndMouse::{SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_MENU},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

mod apply_settings;
mod bench_ui;
mod bookmarks_ui;
mod cover_ui;
mod dock_ui;
mod engine_ui;
mod extensions_ui;
mod frame_ui;
mod fullscreen_ui;
mod groups_ui;
mod hovercard_ui;
mod lock_ui;
mod look_ui;
mod media_dl_ui;
mod memory_ui;
mod music_ui;
mod nav_ui;
mod notify_ui;
mod panel_ui;
mod popups_ui;
mod power_ui;
mod preload_ui;
mod private_tabs;
mod profiles_ui;
mod shield_ui;
mod sound_ui;
mod spaces_ui;
mod split_hint;
mod split_ui;
mod tab_ghost;
mod tear_proxy;
mod tear_ui;
mod tooltip_ui;
mod update_ui;
mod vault_ui;
mod video_ui;
mod views_ui;

pub(crate) use vault_ui::start_import;

use crate::{
    curtain::Curtain,
    design::{self, Palette},
    gfx,
    history::{Entry, History},
    menu::{Anchor, Menu},
    omnibar::{Omnibar, Signal},
    omnibox,
    panels::PanelKind,
    pip, reader,
    session::Session,
    settings::Settings,
    shield,
    shortcuts::{Command, Shortcuts},
    split::{Side, Splits},
    storage,
    tabbar::{self, Hit, Metrics, TabInfo},
    tabs::{Live, TabList},
    web::{self, Event, WebTab},
};

/// How many hosts with a certificate error `App::cert_hosts` keeps.
const MAX_CERT_HOSTS: usize = 4096;
const TIMER_SLEEP: usize = 1;
const SLEEP_EVERY_MS: u32 = 15_000;
/// Closing a view waits on the engine (tens of milliseconds, hundreds when it
/// is busy): under memory pressure thirty of them in one go froze the window
/// for seconds. One per tick, and the next tick comes sooner.
const DISCARDS_PER_TICK: usize = 1;
/// A lower or a suspend is a shorter call: a few in a tick without a discard.
const STAGES_PER_TICK: usize = 4;
const SLEEP_AGAIN_MS: u32 = 250;
/// With sleep at once, the pass after a switch: once the new page is on
/// screen and the switch's own work is done.
const SLEEP_AFTER_SWITCH_MS: u32 = 400;
/// A discard waits until no key or click came for this long.
const QUIET_BEFORE_DISCARD: Duration = Duration::from_secs(1);
const TIMER_SAVE: usize = 2;
const TIMER_RETRY: usize = 3;
/// Work done ahead of time while the person is away (see `idle_work`).
const TIMER_IDLE: usize = 4;
/// How long after startup, or after Settings closed, that work is tried.
const IDLE_WORK_AFTER_MS: u32 = 3_000;
/// The person is away when no key or click came for this long.
const AWAY_AFTER_MS: u32 = 1_500;
/// The pause between two steps of the Settings window made ahead.
const PREPARE_STEP_EVERY_MS: u32 = 32;
/// Losing this much history to a crash is fine; rewriting it every 5 s is not.
const HISTORY_SAVE_EVERY: Duration = Duration::from_secs(30);
/// Engine events left for the next pass (see `drain_events`).
const TIMER_EVENTS: usize = 5;
/// After the first paint, the field draws itself once out of sight (refer
/// to `Omnibar::warm`), when nothing moves.
const TIMER_FIELD_WARM: usize = 6;
const FIELD_WARM_AFTER_MS: u32 = 1_500;
const FIELD_WARM_AGAIN_MS: u32 = 300;
/// One pass over the engine events stops after this much work: 200 views
/// made at once queued 200 events, and handling them in one go held the
/// window for seconds.
const EVENTS_BUDGET: Duration = Duration::from_millis(8);
const WM_APP_LAYOUT: u32 = WM_APP + 2;
/// The smallest window, in DIPs: the strip and the window buttons still fit.
const MIN_WINDOW_DIPS: (i32, i32) = (420, 300);
const WM_APP_REPAINT: u32 = WM_APP + 3;
/// Posted once, after the window's first paint (see `request_environment`).
const WM_APP_PAINTED: u32 = WM_APP + 5;
const MENU_PIN: usize = 10;
const MENU_DUPLICATE: usize = 11;
const MENU_KEEP_AWAKE: usize = 12;
const MENU_CLOSE: usize = 13;
const MENU_CLOSE_OTHERS: usize = 14;
const MENU_SHIELD: usize = 15;
const MENU_POPUPS: usize = 16;
const MENU_DETACH: usize = 17;
const MENU_SPLIT: usize = 40;
const MENU_UNSPLIT: usize = 41;
const MENU_TAB_LAYOUT: usize = 42;
const MENU_COMPACT: usize = 43;
const MENU_MUTE: usize = 44;
const MENU_NOTIFY_ALLOW: usize = 45;
const MENU_NOTIFY_BLOCK: usize = 46;
const MENU_NOTIFY_ASK: usize = 47;
const MENU_CLEAR_SITE: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Navigate the current tab.
    Address,
    /// Open what is typed in a new tab (Ctrl+T): no empty tab exists until Enter.
    NewTab,
    /// Same, in a private tab (Ctrl+Shift+N).
    NewPrivateTab,
    /// Find an open tab by name (Ctrl+K).
    Switch,
    Find,
    /// Bookmarks, history or downloads, listed and searched in the field.
    Panel(PanelKind),
    /// Choose what goes beside the current page (Ctrl+Alt+N).
    Split,
    /// Name a tab group: Enter keeps what is typed.
    RenameGroup(u64),
    /// Name a space: Enter keeps what is typed.
    RenameSpace(u64),
    /// Name the bookmark chosen on the bookmarks bar (`bookmarks_ui`).
    RenameBookmark,
}

#[derive(Clone, Debug)]
enum Row {
    Go(String),
    Switch(u64),
    Info,
    Panel(panel_ui::Item),
    /// A pasted Web Store link: install that extension.
    InstallExtension(String),
    /// Clears all saved search and browsing history.
    ClearHistory,
}

struct App {
    hwnd: HWND,
    settings: Settings,
    shortcuts: Rc<Shortcuts>,
    palette: Palette,
    scale: f32,
    font: HFONT,
    env: Option<ICoreWebView2Environment>,
    env_error: Option<String>,
    env_requested: bool,
    /// The window painted once (see `request_environment`).
    painted: bool,
    /// The field opens once the window painted (no tabs at startup).
    field_after_paint: bool,
    /// The engine was asked for before the first paint.
    env_after_paint: bool,
    tabs: TabList<WebTab>,
    history: History,
    vertical: bool,
    collapsed: bool,
    /// The column shows the icons only (`tabbar::layout_compact`).
    compact: bool,
    layout: tabbar::Layout,
    surface: gfx::Surface,
    motion: tabbar::Motion,
    omnibar: Box<Omnibar>,
    mode: Option<Mode>,
    rows: Vec<Row>,
    typed_len: usize,
    hover: Option<Hit>,
    tracking_mouse: bool,
    drag: Option<u64>,
    session_dirty: bool,
    /// The version of the verified update that waits for a restart: the
    /// update chip shows while it is set (refer to `update_ui`).
    update: Option<String>,
    history_saved: Instant,
    panels: panel_ui::Panels,
    curtain: Curtain,
    split: split_ui::SplitUi,
    /// Tabs of other windows over this strip, and this window's own tab
    /// over another strip (`dock_ui`).
    dock: dock_ui::DockUi,
    groups: groups_ui::GroupsUi,
    bench: bench_ui::BenchState,
    vault: vault_ui::Vault,
    notify: notify_ui::Notify,
    extensions: extensions_ui::Extensions,
    popups: popups_ui::Popups,
    frame: frame_ui::FrameUi,
    nav: nav_ui::NavUi,
    /// The strip was moving at the last paint (for the frame gaps).
    motion_was_running: bool,
    /// The time a frame of the strip's motion is drawn for, set by the
    /// frame clock just before it paints.
    frame_now: Option<Instant>,
    /// What the strip shows on screen, when all of it is known (see
    /// `tabbar::changed_area`).
    painted_sheet: Option<tabbar::Sheet>,
    engine: engine_ui::EngineUi,
    memory: memory_ui::MemoryUi,
    cover: cover_ui::CoverUi,
    /// The round corners of the pages on screen (`corners`).
    corners: crate::corners::Corners,
    /// Where the pages were scrolled when they left the screen (`memory::ScrollMemo`).
    scrolls: crate::memory::ScrollMemo,
    /// Hosts that had a certificate error in this run (`omnibox::site_host`).
    /// Only in memory: the engine forgets the person's "go on" at exit too.
    cert_hosts: std::collections::HashSet<String>,
    power: power_ui::PowerUi,
    fullscreen: fullscreen_ui::FullscreenUi,
    spaces: spaces_ui::SpacesUi,
    /// The bookmarks bar's copy of the list (`bookmarks_ui`).
    bookmarks: bookmarks_ui::BarUi,
    /// The profiles' registry, read at start and again when the window
    /// comes to the front (another window may have changed it).
    profiles: crate::profiles::Registry,
    /// The lock of this window (`lock_ui`).
    lock: lock_ui::LockUi,
    /// Native Windows Media Foundation YouTube watch mode (`video_ui`).
    video: video_ui::VideoUi,
    sound: sound_ui::SoundUi,
    music: music_ui::MusicUi,
    media_dl: media_dl_ui::MediaDlUi,
    /// Last explicit reload on a tab, to escalate a repeated F5/hard-reload
    /// into compositor surface recovery or full view recreation.
    last_reload: Option<(u64, Instant)>,
    /// Secondary window (detached tab or extra window of the same profile):
    /// does not restore or overwrite `session.json`.
    secondary: bool,
    /// What this window opened by a tear owes the old one (`tear_ui`).
    torn: tear_ui::Arrival,
    /// A secondary window's file of tabs (`window_launch::slot_path`).
    slot: Option<u64>,
    /// Closing a secondary window while another stays open closes its tabs
    /// for good, as in other browsers: its file goes.
    drop_slot: bool,
    /// Tabs that load in the background after start (`preload_ui`).
    preload: preload_ui::Preload,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// Messages that found the app busy, waiting for `TIMER_RETRY`.
    static RETRY: RefCell<Vec<(HWND, u32, WPARAM, LPARAM)>> = const { RefCell::new(Vec::new()) };
    /// The last request of a script, which stands for the person's input.
    static LAST_SCRIPT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// A script asked for something: as input from the person (see `quiet_for`).
fn note_script() {
    LAST_SCRIPT.with(|l| l.set(Some(Instant::now())));
}

/// Whether no key, click or pointer move came for `quiet`, in this window,
/// in a page or anywhere in the session (a page's input never reaches this
/// thread), and no script request either.
fn quiet_for(quiet: Duration) -> bool {
    quiet_time().is_some_and(|q| q >= quiet)
}

/// How long nobody used the window (`memory::away_time`). `background`:
/// for how long a window of a different program is in front.
fn away_time(background: Option<Duration>) -> Option<Duration> {
    let script = LAST_SCRIPT.with(|l| l.get()).map(|at| at.elapsed());
    Some(crate::memory::away_time(system_idle()?, background, script))
}

/// Whether the window in front is a window of a different program.
fn in_background() -> bool {
    use windows::Win32::{
        System::Threading::GetCurrentProcessId,
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        pid != 0 && pid != GetCurrentProcessId()
    }
}

/// How long no key, click, pointer move or script request came (refer to
/// `quiet_for`).
fn quiet_time() -> Option<Duration> {
    let idle = system_idle()?;
    Some(LAST_SCRIPT.with(|l| l.get()).map_or(idle, |at| idle.min(at.elapsed())))
}

/// How long the session had no input.
fn system_idle() -> Option<Duration> {
    use windows::Win32::{System::SystemInformation::GetTickCount, UI::Input::KeyboardAndMouse::*};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe { GetLastInputInfo(&mut info).as_bool() }
        .then(|| Duration::from_millis(u64::from(unsafe { GetTickCount() }.wrapping_sub(info.dwTime))))
}

/// The app is busy â€” a menu's modal loop runs inside it, and dispatches
/// our messages meanwhile â€”: the message comes back shortly. Posting it
/// again at once spun the loop at full CPU for as long as the menu was open.
/// Whether `dirty` holds all of `r`.
/// Whether `dirty` holds all of `r` that is inside a `width` Ã— `height` client area.
fn covers(dirty: RECT, r: crate::gfx::RectF, width: i32, height: i32) -> bool {
    let (left, top) = (r.left.max(0.0), r.top.max(0.0));
    let (right, bottom) = (r.right.min(width as f32), r.bottom.min(height as f32));
    right <= left
        || bottom <= top
        || (dirty.left as f32 <= left
            && dirty.top as f32 <= top
            && dirty.right as f32 >= right
            && dirty.bottom as f32 >= bottom)
}

/// `rect` without `hole`: the pieces left around it (at most four, none
/// empty) and the part they share, if any.
fn split_off(rect: RECT, hole: RECT) -> (Vec<RECT>, Option<RECT>) {
    let inner = RECT {
        left: rect.left.max(hole.left),
        top: rect.top.max(hole.top),
        right: rect.right.min(hole.right),
        bottom: rect.bottom.min(hole.bottom),
    };
    if inner.right <= inner.left || inner.bottom <= inner.top {
        return (vec![rect], None);
    }
    let pieces = [
        RECT { bottom: inner.top, ..rect },
        RECT { top: inner.bottom, ..rect },
        RECT { top: inner.top, bottom: inner.bottom, right: inner.left, ..rect },
        RECT { top: inner.top, bottom: inner.bottom, left: inner.right, ..rect },
    ];
    let pieces = pieces.into_iter().filter(|r| r.right > r.left && r.bottom > r.top).collect();
    (pieces, Some(inner))
}

/// The frame clock asks what the strip's next frame draws (see
/// `App::frame_area`); with the app busy, all of it.
fn strip_frame_area(_: HWND, now: Instant) -> Option<RECT> {
    with_app(|app| app.frame_area(now)).flatten()
}

fn retry_later(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) {
    RETRY.with(|pending| {
        let mut pending = pending.borrow_mut();
        if !pending.iter().any(|&(h, m, w, l)| h == hwnd && m == msg && w == wparam && l == lparam) {
            pending.push((hwnd, msg, wparam, lparam));
        }
    });
    unsafe {
        SetTimer(Some(hwnd), TIMER_RETRY, 30, None);
    }
}

fn post_retries(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_RETRY);
    }
    for (target, msg, wparam, lparam) in RETRY.with(|pending| std::mem::take(&mut *pending.borrow_mut())) {
        unsafe {
            let _ = PostMessageW(Some(target), msg, wparam, lparam);
        }
    }
}

/// Runs `f` on the app unless it is already busy (a Win32 call made from
/// inside the app can send a message straight back to the window).
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok().and_then(|mut guard| guard.as_mut().map(f)))
}

/// Whether the app is in the middle of something (refer to `with_app`).
fn app_busy() -> bool {
    APP.with(|cell| cell.try_borrow_mut().is_err())
}

/// Whether the window may go now: the app wrote its session, or there is
/// no app to write one. A busy app gets the close again shortly.
fn close_now(shut_down: bool, busy: bool) -> bool {
    shut_down || !busy
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn wide(text: &str) -> HSTRING {
    HSTRING::from(text)
}

use storage::read_or_hold;

/// A main window that starts with no tab takes the newest saved secondary
/// window as its own (`window_launch::adoption` says which, and when).
///
/// The order of the two writes matters: `session.json` is on disk before the
/// slot file goes. A crash between them leaves the same tabs in two windows
/// at the next start, never a lost tab. When `session.json` cannot be
/// written the slot stays, and it comes back as a window of its own.
fn adopt_saved_window(session: Session, data: &std::path::Path) -> Session {
    if !session.tabs.is_empty() {
        return session;
    }
    let path = data.join("session.json");
    let profile = crate::profile_launch::current();
    let open = crate::profile_launch::open_slots(profile);
    let mut saved = Vec::new();
    let mut sessions = std::collections::HashMap::new();
    for slot in crate::window_launch::leftover_slots(&open) {
        let file = crate::window_launch::slot_path(slot);
        // A file that cannot be read now is left as it is, as the restore does.
        let Ok(window) = storage::try_read_json::<Session>(&file) else { continue };
        let saved_ms = std::fs::metadata(&file)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        saved.push(crate::window_launch::SavedWindow { slot, tabs: window.tabs.len(), saved_ms });
        sessions.insert(slot, window);
    }
    let Some(slot) = crate::window_launch::adoption(session.tabs.len(), storage::is_held(&path), &saved, &open) else {
        return session;
    };
    let Some(adopted) = sessions.remove(&slot) else { return session };
    // The tabs are the saved window's; what the person made in this window
    // and that holds no tab (an empty space) stays.
    let adopted = crate::session::adopt(&session, adopted);
    if let Err(error) = storage::write_json(&path, &adopted) {
        crate::diag::trace(|| format!("startup: cannot adopt the saved window {slot}: {error}"));
        return session;
    }
    let _ = std::fs::remove_file(crate::window_launch::slot_path(slot));
    crate::diag::trace(|| {
        format!("startup: the main window took the saved window {slot} ({} tabs)", adopted.tabs.len())
    });
    adopted
}

/// The UI thread draws in software what the pointer moves (a dragged tab,
/// the highlight of a menu). With every core busy (an emulator, builds), a
/// thread of normal priority waited its turn: a menu row took 10 ms at the
/// median and up to 270 ms, the drag stuttered. One step above normal, as
/// Chromium's UI thread, the same frames took 2-4 ms. Only this thread:
/// the engine's processes keep their priority. True when Windows took it.
fn raise_ui_thread() -> bool {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL).is_ok() }
}

pub fn run() -> windows::core::Result<()> {
    raise_ui_thread();
    gfx::warm_up();
    storage::watch_session_end();
    let data = storage::data_dir();
    // The pictures that torn tabs left behind when their window died first.
    std::thread::Builder::new()
        .name("look sweep".into())
        .spawn({
            let dir = data.join(crate::look::DIR);
            move || {
                crate::look::sweep_tears(&dir, crate::look::TEAR_STALE_AFTER);
            }
        })
        .ok();
    // A file that exists but cannot be read (after the retries of storage)
    // starts the app with the default value and is held: this run does not
    // write it, so the first save cannot replace the real file with an empty
    // one. The next start reads it again.
    let mut settings: Settings = read_or_hold(&data.join("settings.json"));
    settings.migrate();
    let session: Session = read_or_hold(&data.join("session.json"));
    let loading = Instant::now();
    let history = History::from_entries(read_or_hold::<Vec<Entry>>(&data.join("history.json")));
    crate::diag::trace(|| {
        format!(
            "startup: history of {} entries read in {:.1} ms",
            history.entries().len(),
            loading.elapsed().as_secs_f64() * 1000.0
        )
    });
    shield::set_disabled(&settings.shield_disabled);
    shield::set_cosmetic(settings.block_trackers);
    crate::download_watch::sync_prefs(&settings.download_dir, settings.ask_where_to_save);

    crate::diag::trace(|| "startup: settings and session read".to_string());
    let launch = crate::window_launch::take_startup();
    let secondary = launch.new_window;
    // A tab comes to this window by message, from the window that tore it off
    // (which the window must be able to name).
    let tab_comes = launch.tab_comes && launch.torn_from.is_some();
    // A secondary window keeps its tabs in a file of its own (its slot); one
    // brought back reads them there, and its place, like the main one.
    let restoring = secondary && launch.restore.is_some();
    let slot = secondary.then(|| launch.restore.unwrap_or_else(crate::window_launch::new_slot));
    let session: Session = match launch.restore {
        Some(saved) if secondary => read_or_hold(&crate::window_launch::slot_path(saved)),
        _ if secondary => session,
        _ => adopt_saved_window(session, &data),
    };
    let hwnd = create_window(&session, secondary && !restoring, launch.at, launch.size)?;
    crate::diag::trace(|| "startup: window created".to_string());
    crate::app_icon::apply(hwnd);
    if launch.torn_from.is_some() {
        // The window of a tear is the proxy's place taken: Windows' own fade
        // and zoom on show would leave a gap between the two.
        design::dwm::set(hwnd, design::dwm::TRANSITIONS_OFF, 1);
    }
    // Another Nea finds this profile's window by it.
    crate::profile_launch::tag_window(hwnd);
    if let Some(slot) = slot {
        crate::profile_launch::tag_secondary(hwnd);
        crate::profile_launch::tag_slot(hwnd, slot);
    }
    frame_ui::install(hwnd, session.vertical_tabs, session.sidebar_collapsed);
    web::set_window(hwnd);
    crate::notifications::set_window(hwnd);
    crate::diag::set_window(hwnd);
    crate::updater::notify(hwnd.0 as isize, update_ui::WM_APP_UPDATE);
    crate::updater::start(&settings);
    let bench_on = crate::bench::wanted(settings.bench_enabled);
    crate::journal::set_enabled(settings.usage_log);

    let mut omnibar = Box::new(Omnibar::create(hwnd, on_omnibar));
    crate::omnibar::register(&omnibar);
    crate::diag::trace(|| "startup: field created".to_string());

    let palette = design::palette(settings.theme);
    let scale = design::window_scale(hwnd);
    let font = make_font(scale);
    crate::favicon::set_scale(scale);
    omnibar.set_font(font, scale);
    omnibar.set_palette(&palette);
    crate::menu::set_palette(&palette);
    apply_window_theme(hwnd, &palette);

    let mut recent: Vec<u64> = Vec::new();
    // Where the page of a tab that came from another window was scrolled.
    let mut scrolls = crate::memory::ScrollMemo::default();
    let (tabs, splits) = if secondary && !restoring {
        let mut tabs = TabList::default();
        if let Some(url) = launch.url.as_deref() {
            let title = launch.title.as_deref().unwrap_or("");
            let id = if launch.private {
                tabs.insert_private(url, None)
            } else {
                tabs.insert(url, title, launch.pinned, None)
            };
            if let Some(tab) = tabs.get_mut(id) {
                tab.muted = launch.muted;
            }
            if let Some((x, y)) = launch.scroll {
                scrolls.left(id, url, x, y);
            }
            tabs.select(id);
        }
        (tabs, Splits::default())
    } else {
        let (tabs, restored) = TabList::from_session(&session);
        let splits = Splits::from_saved(&session.splits, &restored);
        recent = session.recent.iter().filter_map(|&i| restored.get(i).copied()).collect();
        (tabs, splits)
    };

    let app = App {
        hwnd,
        shortcuts: Rc::new(Shortcuts::new(&settings.shortcuts)),
        settings,
        palette,
        scale,
        font,
        env: None,
        env_error: None,
        env_requested: false,
        painted: false,
        env_after_paint: false,
        field_after_paint: false,
        tabs,
        history,
        vertical: session.vertical_tabs,
        collapsed: session.sidebar_collapsed,
        compact: session.sidebar_compact,
        layout: Default::default(),
        surface: Default::default(),
        motion: {
            crate::anim::refresh_reduced();
            tabbar::Motion::new(!design::animations_enabled())
        },
        omnibar,
        mode: None,
        rows: Vec::new(),
        typed_len: 0,
        hover: None,
        tracking_mouse: false,
        drag: None,
        // A new secondary window writes its file of tabs at once; one that
        // waits for its tab writes it when the tab is in (`arrival_take`).
        session_dirty: secondary && !tab_comes,
        update: None,
        history_saved: Instant::now(),
        panels: Default::default(),
        curtain: Curtain::load(&data),
        split: split_ui::SplitUi::new(splits),
        dock: Default::default(),
        groups: Default::default(),
        bench: Default::default(),
        vault: Default::default(),
        notify: Default::default(),
        extensions: extensions_ui::Extensions::load(),
        popups: Default::default(),
        frame: Default::default(),
        nav: Default::default(),
        motion_was_running: false,
        frame_now: None,
        painted_sheet: None,
        engine: Default::default(),
        memory: Default::default(),
        cover: Default::default(),
        corners: Default::default(),
        scrolls,
        cert_hosts: Default::default(),
        power: Default::default(),
        fullscreen: Default::default(),
        spaces: Default::default(),
        bookmarks: bookmarks_ui::BarUi::load(),
        profiles: crate::profile_launch::load(),
        lock: Default::default(),
        video: Default::default(),
        sound: Default::default(),
        music: Default::default(),
        media_dl: Default::default(),
        last_reload: None,
        secondary,
        torn: tear_ui::Arrival::new(launch.torn_from, launch.look.clone(), tab_comes),
        slot,
        drop_slot: false,
        preload: preload_ui::Preload::new(recent),
    };
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    if !secondary {
        // The secondary windows open when the last window closed come back
        // beside this one, as the main window's tabs do.
        let profile = crate::profile_launch::current();
        for saved in crate::window_launch::leftover_slots(&crate::profile_launch::open_slots(profile)) {
            let path = crate::window_launch::slot_path(saved);
            match storage::try_read_json::<Session>(&path) {
                Ok(session) if session.tabs.is_empty() => {
                    let _ = std::fs::remove_file(&path);
                }
                // A file that cannot be read now is not deleted. The window
                // that restores it reads it again, and holds it if it fails.
                _ => {
                    let _ = crate::window_launch::restore_window(profile, saved);
                }
            }
        }
    }
    if bench_on {
        crate::bench::set_enabled(hwnd, true);
    }
    // Before the window shows: a locked profile never draws its pages.
    with_app(|app| app.lock_at_start());
    with_app(|app| app.start_preload());
    with_app(|app| {
        let tabs = app.tabs.all().count();
        crate::journal::event(
            "start",
            serde_json::json!({
                "version": crate::updater::CURRENT_VERSION,
                "profile": crate::profile_launch::current(),
                "tabs": tabs,
                "vertical": app.vertical,
                "compact": app.compact,
                "secondary": app.secondary,
            }),
        );
    });
    // The link this process started with, from another app.
    if let Some(link) = crate::default_browser::take_startup_link() {
        with_app(|app| app.open_tab(&link, None));
    }

    // A window that a tear opened has the picture of the page up before it
    // shows.
    if launch.look.is_some() {
        with_app(|app| {
            app.relayout();
            app.show_launch_look();
        });
    } else {
        with_app(|app| app.arrival_look_done());
    }
    unsafe {
        // A scripted run must not take the foreground (and the keyboard)
        // from whatever the person is doing. Detached/secondary windows open
        // un-maximized so they can sit side by side right away.
        let show = match (crate::bench::from_env(), session.maximized && (!secondary || restoring)) {
            (true, _) => SW_SHOWNOACTIVATE,
            (false, true) => SW_SHOWMAXIMIZED,
            (false, false) => SW_SHOW,
        };
        crate::diag::trace(|| "startup: window shown".to_string());
        let _ = ShowWindow(hwnd, show);
        crate::diag::trace(|| "startup: show returned".to_string());
        SetTimer(Some(hwnd), TIMER_SLEEP, SLEEP_EVERY_MS, None);
        SetTimer(Some(hwnd), TIMER_SAVE, 5_000, None);
        SetTimer(Some(hwnd), TIMER_IDLE, IDLE_WORK_AFTER_MS, None);
    }
    crate::memory::watch_low_memory(hwnd, memory_ui::WM_APP_LOW_MEMORY);
    power_ui::watch_sight(hwnd);
    cover_ui::watch_cover(hwnd);
    with_app(|app| {
        if app.tabs.tabs.is_empty() && !app.torn.expects_tab() {
            app.open_tab("https://www.google.com", None);
        }
        app.relayout();
        app.field_after_paint = false;
        app.arrival_wait();
    });

    crate::diag::trace(|| "startup: first layout done".to_string());
    message_loop();
    Ok(())
}

thread_local! {
    /// The last chord the message loop ran held Alt (and not Ctrl: AltGr).
    static ALT_CHORD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A native text field (the field, the find bar, Settings): an Edit.
fn is_text_field(hwnd: HWND) -> bool {
    let mut class = [0u16; 16];
    let len = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
    String::from_utf16_lossy(&class[..len]).eq_ignore_ascii_case("edit")
}

/// The main window, for timers set from the message loop.
fn main_window() -> HWND {
    with_app(|app| app.hwnd).unwrap_or_default()
}

/// What the hang log calls a message: input that goes to a window of the
/// engine (wheel and clicks over a page) is told apart, as its time is the
/// engine's answer, not this app's handler.
fn message_target(msg: &MSG) -> &'static &'static str {
    const INPUT: std::ops::RangeInclusive<u32> = 0x0100..=0x020E; // WM_KEYFIRST..=WM_MOUSEHWHEEL
    if !INPUT.contains(&msg.message) || msg.hwnd.is_invalid() || msg.hwnd == main_window() {
        return &"message";
    }
    let mut class = [0u16; 32];
    let len = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(msg.hwnd, &mut class) } as usize;
    if String::from_utf16_lossy(&class[..len]).starts_with("Chrome_") { &"message:engine" } else { &"message:child" }
}

fn message_loop() {
    let mut msg = MSG::default();
    unsafe {
        loop {
            crate::diag::waiting(true);
            let more = GetMessageW(&mut msg, None, 0, 0).as_bool();
            crate::diag::waiting(false);
            if !more {
                break;
            }
            let _doing = crate::diag::doing(message_target(&msg), msg.message as u64);
            if engine_ui::hold_engine_message(main_window(), &msg) {
                continue;
            }
            if crate::settings_window::pre_translate(&msg) {
                continue;
            }
            // Escape while a tab is held cancels its drag. The keyboard is in
            // the page, so the window never sees the key: this is the place.
            if msg.message == WM_KEYDOWN
                && msg.wParam.0 as u16 == VK_ESCAPE.0
                && with_app(|app| app.cancel_tab_drag()) == Some(true)
            {
                continue;
            }
            if msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN {
                // A locked window takes Enter and Space, lets Windows have
                // Alt+F4, and no shortcut of the app runs.
                let repeat = (msg.lParam.0 >> 30) & 1 == 1;
                match with_app(|app| app.lock_key(msg.wParam.0 as u32, repeat)).flatten() {
                    Some(true) => continue,
                    Some(false) => {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                        continue;
                    }
                    None => {}
                }
                let chord = web::current_chord(msg.wParam.0 as u32);
                // In a text field (the field, find, Settings) a word move
                // is the field's.
                let command = if chord.moves_the_caret() && is_text_field(msg.hwnd) {
                    None
                } else {
                    with_app(|app| app.shortcuts.lookup(chord)).flatten()
                };
                if let Some(command) = command {
                    ALT_CHORD.set(chord.alt && !chord.ctrl);
                    // Bit 30: the key was already down (a repeat).
                    let repeat = (msg.lParam.0 >> 30) & 1 == 1;
                    if !(repeat && command.once_per_press()) {
                        with_app(|app| app.run(command));
                    }
                    continue;
                }
                if msg.wParam.0 as u16 != VK_MENU.0 {
                    ALT_CHORD.set(false);
                }
                if msg.message == WM_KEYDOWN
                    && !is_text_field(msg.hwnd)
                    && with_app(|app| app.video_key_down(msg.wParam.0 as u32)) == Some(true)
                {
                    continue;
                }
            }
            // The Alt of an Alt chord (Alt+1): its release would be a lone
            // Alt to the window, which opens the window menu.
            if msg.message == WM_SYSKEYUP && msg.wParam.0 as u16 == VK_MENU.0 && ALT_CHORD.replace(false) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Where the window opens: the saved place when it is a sane size and still
/// on a monitor (one that was unplugged leaves it off screen), else the
/// default. The numbers come from session.json, so they can be anything. A
/// window that only touches a monitor (most of it was on one that is gone,
/// or the work area became smaller) is moved into that monitor's work area.
pub(crate) fn window_rect(saved: Option<[i32; 4]>) -> (i32, i32, i32, i32) {
    const DEFAULT: (i32, i32, i32, i32) = (CW_USEDEFAULT, CW_USEDEFAULT, 1280, 860);
    let Some([l, t, r, b]) = saved else { return DEFAULT };
    let (Some(w), Some(h)) = (r.checked_sub(l), b.checked_sub(t)) else { return DEFAULT };
    if !(200..=32_000).contains(&w) || !(200..=32_000).contains(&h) {
        return DEFAULT;
    }
    let rect = RECT { left: l, top: t, right: r, bottom: b };
    let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) };
    if monitor.is_invalid() {
        return DEFAULT;
    }
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return (l, t, w, h);
    }
    let fit = fit_in_work_area(rect, info.rcWork);
    (fit.left, fit.top, fit.right - fit.left, fit.bottom - fit.top)
}

/// The place a maximized window goes back to, after the scale changed from
/// `from` to `to` while it was maximized: Windows keeps it in pixels of the
/// old scale, so the window came back a size that is not its own (half of
/// it, from 100 % to 200 %). Its corner stays; `None` when nothing changes.
pub(crate) fn restored_at_scale(normal: RECT, from: f32, to: f32) -> Option<RECT> {
    if (from - to).abs() < 0.01 || from <= 0.0 {
        return None;
    }
    Some(bench_ui::scaled_window(normal, from, to))
}

fn scale_restored_place(hwnd: HWND, from: f32, to: f32) {
    let mut placement = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe {
        if GetWindowPlacement(hwnd, &mut placement).is_err() {
            return;
        }
        let Some(normal) = restored_at_scale(placement.rcNormalPosition, from, to) else { return };
        placement.rcNormalPosition = normal;
        // Still maximized: only the place it goes back to changes.
        placement.showCmd = SW_SHOWMAXIMIZED.0 as u32;
        let _ = SetWindowPlacement(hwnd, &placement);
    }
}

/// How much of the top of a window must be on the work area to drag it
/// back: its height and its width, in pixels.
const GRAB_HEIGHT: i32 = 40;
const GRAB_WIDTH: i32 = 160;

/// `rect`, or `rect` moved (and made smaller if it must) into `work` when
/// its top cannot be reached there to drag it: above the work area, below
/// it, or with less than `GRAB_WIDTH` of it across.
pub(crate) fn fit_in_work_area(rect: RECT, work: RECT) -> RECT {
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    let across = rect.right.min(work.right) - rect.left.max(work.left);
    let top_inside = rect.top >= work.top && rect.top + GRAB_HEIGHT <= work.bottom;
    let too_large = w > work.right - work.left || h > work.bottom - work.top;
    if top_inside && across >= GRAB_WIDTH.min(w) && !too_large {
        return rect;
    }
    let w = w.min(work.right - work.left);
    let h = h.min(work.bottom - work.top);
    let left = rect.left.clamp(work.left, work.right - w);
    let top = rect.top.clamp(work.top, work.bottom - h);
    RECT { left, top, right: left + w, bottom: top + h }
}

/// The rect of a window that a tear opened: `at` is its top left corner and
/// `size` its size, in physical pixels, exactly the proxy's rect (the proxy
/// was fitted to the work area already, so there is nothing to move). `work`
/// is given only when no screen shows the rect any more (a monitor that went
/// away since): then the rect is fitted into it.
pub(crate) fn torn_rect(at: (i32, i32), size: (i32, i32), work: Option<RECT>) -> RECT {
    let rect = RECT { left: at.0, top: at.1, right: at.0 + size.0, bottom: at.1 + size.1 };
    work.map_or(rect, |work| fit_in_work_area(rect, work))
}

/// The work area to fit a rect into when no monitor shows it, else none.
fn work_if_lost(rect: RECT) -> Option<RECT> {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
    unsafe {
        if !MonitorFromRect(&rect, MONITOR_DEFAULTTONULL).is_invalid() {
            return None;
        }
        let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        (!monitor.is_invalid() && GetMonitorInfoW(monitor, &mut info).as_bool()).then_some(info.rcWork)
    }
}

fn window_rect_secondary(
    saved: Option<[i32; 4]>,
    at: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
) -> (i32, i32, i32, i32) {
    if let (Some(at), Some(size)) = (at, size) {
        let probe = torn_rect(at, size, None);
        let rect = torn_rect(at, size, work_if_lost(probe));
        return (rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top);
    }
    let (base_x, base_y, w, h) = window_rect(saved);
    let (left, top, anchor) = match at {
        Some((ax, ay)) => (ax - w / 4, ay - 24, POINT { x: ax, y: ay }),
        None if base_x != CW_USEDEFAULT && base_y != CW_USEDEFAULT => {
            let (lx, ly) = (base_x + 32, base_y + 32);
            (lx, ly, POINT { x: lx, y: ly })
        }
        None => return (CW_USEDEFAULT, CW_USEDEFAULT, w, h),
    };
    let rect = RECT { left, top, right: left + w, bottom: top + h };
    let monitor = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !monitor.is_invalid() && unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        let fit = fit_in_work_area(rect, info.rcWork);
        return (fit.left, fit.top, fit.right - fit.left, fit.bottom - fit.top);
    }
    (left, top, w, h)
}

fn create_window(
    session: &Session,
    secondary: bool,
    at: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
) -> windows::core::Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: w!("NeaWindow"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(instance), PCWSTR(crate::app_icon::ICON_ID as usize as _)).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&class);
        let (x, y, w, h) =
            if secondary { window_rect_secondary(session.window, at, size) } else { window_rect(session.window) };
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("NeaWindow"),
            &wide(storage::DISPLAY_NAME),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

fn make_font(scale: f32) -> HFONT {
    make_font_sized(design::size::TEXT, scale)
}

/// A GDI font in the interface's face, for the native controls.
pub(crate) fn make_font_sized(px: f32, scale: f32) -> HFONT {
    make_font_weighted(px, 400, scale)
}

pub(crate) fn make_font_weighted(px: f32, weight: i32, scale: f32) -> HFONT {
    let mut lf = LOGFONTW {
        lfHeight: -(px * scale).round() as i32,
        lfWeight: weight,
        lfQuality: CLEARTYPE_QUALITY,
        ..Default::default()
    };
    for (slot, ch) in lf.lfFaceName.iter_mut().take(31).zip(gfx::family().encode_utf16()) {
        *slot = ch;
    }
    unsafe { CreateFontIndirectW(&lf) }
}

/// The frame Windows draws around the window, made one piece with the strip:
/// dark mode when the palette is, the title bar in the chrome's own grey with
/// muted ink, and round corners (Windows 11 does that by default; asking is
/// harmless on 10, where the attributes are ignored).
///
/// No Mica: it tints the frame with the wallpaper, and the look this follows
/// is flat neutral greys where the page is the only thing with colour.
fn apply_window_theme(hwnd: HWND, palette: &Palette) {
    use design::dwm;
    dwm::set(hwnd, dwm::DARK_MODE, palette.dark as u32);
    dwm::set(hwnd, dwm::CORNERS, dwm::ROUND);
    dwm::set(hwnd, dwm::CAPTION_COLOR, palette.chrome.colorref().0);
    dwm::set(hwnd, dwm::TEXT_COLOR, palette.ink_muted.colorref().0);
    dwm::set(hwnd, dwm::BORDER_COLOR, palette.line.colorref().0);
}

fn on_omnibar(signal: Signal) {
    let _doing = crate::diag::doing(&"field", 0);
    if let Signal::Submit { .. } = signal {
        crate::diag::trace(|| "submit".to_string());
    }
    with_app(|app| app.on_omnibar(signal));
}

/// What the strip is told about a tab.
fn tab_info(t: &crate::tabs::Tab<WebTab>) -> TabInfo<'_> {
    TabInfo {
        id: t.id,
        label: t.label(),
        initial: t.initial(),
        pinned: t.pinned,
        asleep: matches!(t.live, Live::Asleep),
        loading: t.loading,
        private: t.private,
        icon: if t.private { None } else { crate::favicon::for_url(&t.url) },
        group: t.group,
        address: None,
    }
}

fn x_y(lparam: LPARAM) -> (i32, i32) {
    ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32)
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    crate::diag::tick();
    if msg == crate::diag::WM_APP_PING {
        return LRESULT(0);
    }
    // Another Nea opened this profile: its window comes to the front.
    if msg == crate::profile_launch::activate_message() {
        crate::profile_launch::come_forward(hwnd);
        return LRESULT(0);
    }
    // The window that a tear opened is up: the tab goes to it.
    if msg == crate::window_launch::ready_message() {
        if with_app(|app| app.tear_ready(wparam.0, lparam.0)).is_none() {
            retry_later(hwnd, msg, wparam, lparam);
        }
        return LRESULT(0);
    }
    // The window that opened this one for a tab says that there is none for it.
    if msg == crate::window_launch::cancel_message() {
        if with_app(|app| app.arrival_cancel(wparam.0 as isize)).is_none() {
            retry_later(hwnd, msg, wparam, lparam);
        }
        return LRESULT(0);
    }
    // A tab of another window docks onto this strip, or this window's tab
    // onto another's (`dock`).
    if let Some(result) = dock_ui::window_message(hwnd, msg, wparam, lparam) {
        return result;
    }
    // Another Nea transferred a tab or handed over a link from an app. The
    // answer is 1 only when the tab or the link was taken: the sender drops
    // its own tab on a 1, and a busy app (it took the message from inside one
    // of its own calls) took nothing.
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_COPYDATA {
        let taken = if let Some(tab) = crate::window_launch::received_tab(lparam) {
            with_app(|app| app.receive_tab(wparam.0 as isize, tab)).unwrap_or(false)
        } else if let Some(link) = crate::default_browser::received_link(lparam) {
            with_app(|app| app.open_tab(&link, None)).is_some()
        } else {
            false
        };
        if taken {
            crate::profile_launch::come_forward(hwnd);
        }
        return LRESULT(taken as isize);
    }
    if let Some(result) = lock_ui::window_message(hwnd, msg, wparam, lparam) {
        return result;
    }
    if let Some(result) = extensions_ui::window_message(hwnd, msg, wparam, lparam) {
        return result;
    }
    if let Some(result) = frame_ui::window_message(hwnd, msg, wparam, lparam) {
        return result;
    }
    if let Some(result) = power_ui::window_message(hwnd, msg, wparam, lparam) {
        return result;
    }
    match msg {
        web::WM_APP_EVENTS => {
            if with_app(|app| app.drain_events()).is_none() {
                retry_later(hwnd, web::WM_APP_EVENTS, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        memory_ui::WM_APP_LOW_MEMORY => {
            let _doing = crate::diag::doing(&"low memory", 0);
            with_app(|app| app.low_memory());
            LRESULT(0)
        }
        crate::notifications::WM_APP_TOAST => {
            if with_app(|app| app.toast_outcomes()).is_none() {
                retry_later(hwnd, crate::notifications::WM_APP_TOAST, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        update_ui::WM_APP_UPDATE => {
            if with_app(|app| app.update_changed()).is_none() {
                retry_later(hwnd, update_ui::WM_APP_UPDATE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        crate::bench::WM_APP_BENCH => {
            let _doing = crate::diag::doing(&"script", 0);
            bench_ui::drain();
            LRESULT(0)
        }
        WM_SIZE | WM_APP_LAYOUT => {
            let kind = if msg == WM_SIZE { wparam.0 as u32 } else { SIZE_RESTORED };
            if with_app(|app| {
                if msg == WM_SIZE {
                    app.field_follows_maximize(kind);
                }
                if app.window_sized(kind) {
                    app.relayout()
                }
                app.space_name_follow();
            })
            .is_none()
            {
                retry_later(hwnd, WM_APP_LAYOUT, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_MOVE => {
            // A window that follows its only tab tells what follows it once,
            // at the end (`solo_end`), not at every step.
            with_app(|app| {
                if !app.moving_by_tab() {
                    app.window_moved();
                }
            });
            LRESULT(0)
        }
        WM_PAINT => {
            let _doing = crate::diag::doing(&"paint", 0);
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if with_app(|app| app.paint(hdc, ps.rcPaint)).is_none() {
                retry_later(hwnd, WM_APP_REPAINT, WPARAM(0), LPARAM(0));
            }
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            static PAINTED: std::sync::Once = std::sync::Once::new();
            PAINTED.call_once(|| {
                crate::diag::trace(|| "first paint".to_string());
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_APP_PAINTED, WPARAM(0), LPARAM(0));
                }
            });
            LRESULT(0)
        }
        WM_APP_PAINTED => {
            if with_app(|app| app.first_painted()).is_none() {
                retry_later(hwnd, WM_APP_PAINTED, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        vault_ui::WM_APP_VAULT => {
            vault_ui::on_deferred(hwnd, wparam.0);
            LRESULT(0)
        }
        crate::settings_window::WM_APP_RESTART_UPDATE => {
            with_app(|app| app.restart_to_update());
            LRESULT(0)
        }
        crate::favicon::WM_APP_FAVICON => {
            if crate::favicon::take_arrived() {
                with_app(|app| app.invalidate_strip());
            }
            LRESULT(0)
        }
        hovercard_ui::WM_APP_THUMB => {
            with_app(|app| app.thumbs_shrunk());
            LRESULT(0)
        }
        tear_ui::WM_APP_TEAR_PICTURE => {
            if with_app(|app| app.tear_picture_arrived()).is_none() {
                retry_later(hwnd, tear_ui::WM_APP_TEAR_PICTURE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        cover_ui::WM_APP_COVER => {
            with_app(|app| app.cover_pictures_ready());
            LRESULT(0)
        }
        bench_ui::WM_APP_DPI => {
            bench_ui::simulate_dpi(hwnd, wparam.0 as u32);
            LRESULT(0)
        }
        crate::video::WM_APP_VIDEO_RESOLVED => {
            with_app(|app| app.on_video_resolved());
            LRESULT(0)
        }
        crate::video::WM_APP_VIDEO_SEARCHED => {
            with_app(|app| app.on_video_searched());
            LRESULT(0)
        }
        crate::video::WM_APP_VIDEO_EVENT => {
            with_app(|app| app.on_video_event(wparam.0 as u32, lparam.0 as u64));
            LRESULT(0)
        }
        crate::video::WM_APP_VIDEO_CLICK => {
            with_app(|app| app.on_video_click());
            LRESULT(0)
        }
        crate::video::WM_APP_VIDEO_DBLCLICK => {
            with_app(|app| app.on_video_dblclick());
            LRESULT(0)
        }
        crate::sound_popup::WM_APP_SOUND_CHANGE => {
            with_app(|app| app.on_sound_popup_change(wparam.0 as u8, lparam.0 != 0));
            LRESULT(0)
        }
        crate::music::WM_APP_MUSIC_CMD => {
            with_app(|app| app.on_music_commands());
            LRESULT(0)
        }
        crate::music::WM_APP_MUSIC_PLAYLIST => {
            with_app(|app| app.on_music_playlist_loaded());
            LRESULT(0)
        }
        crate::music::WM_APP_MUSIC_TRACK_URL => {
            with_app(|app| app.on_music_track_resolved());
            LRESULT(0)
        }
        crate::music::WM_APP_MUSIC_EVENT => {
            with_app(|app| app.on_music_event(wparam.0 as u32));
            LRESULT(0)
        }
        crate::shield_popup::WM_APP_SHIELD_CMD => {
            with_app(|app| app.on_shield_cmd(wparam.0));
            LRESULT(0)
        }
        crate::media_dl::WM_APP_MEDIA_DL_CMD => {
            let pick = with_app(|app| app.on_media_dl_commands()).flatten();
            if let Some((owner, pending)) = pick {
                // Run the modal Windows Folder Picker OUTSIDE `with_app` so its
                // nested Win32 message loop never re-enters `App`'s `RefCell`.
                let chosen = crate::media_dl::pick_folder_modal(owner);
                with_app(|app| app.finish_media_dl_pick(pending, chosen));
            }
            LRESULT(0)
        }
        crate::media_dl::WM_APP_MEDIA_DL_UPDATE => {
            with_app(|app| app.on_media_dl_update());
            LRESULT(0)
        }
        WM_APP_REPAINT => {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let (x, y) = x_y(lparam);
            // The button as this very message says (MK_LBUTTON, the logical one).
            let left_down = wparam.0 & 0x0001 != 0;
            with_app(|app| app.mouse_move(x, y, left_down));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_app(|app| {
                app.tracking_mouse = false;
                app.lock_mouse_leave();
                app.set_hover(None);
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = x_y(lparam);
            with_app(|app| app.mouse_down(x, y));
            LRESULT(0)
        }
        // A two-finger swipe on a precision touchpad comes as a horizontal
        // wheel, and a mouse has Shift+wheel: over the strip, both go
        // between spaces.
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32)
                && with_app(|app| app.video_char(ch)) == Some(true)
            {
                return LRESULT(0);
            }
            default()
        }
        WM_MOUSEHWHEEL | WM_MOUSEWHEEL => {
            let horizontal = msg == WM_MOUSEHWHEEL;
            let shift = wparam.0 & 0x0004 != 0; // MK_SHIFT
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            if !horizontal && !shift {
                let mut pt =
                    POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
                }
                if with_app(|app| app.sound_wheel(pt.x, pt.y, delta)) == Some(true) {
                    return LRESULT(0);
                }
                if with_app(|app| app.video_wheel(delta)) == Some(true) {
                    return LRESULT(0);
                }
                return default();
            }
            let mut point =
                POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut point);
            }
            match with_app(|app| app.space_wheel(point.x, point.y, delta, horizontal)) {
                Some(true) => LRESULT(0),
                _ => default(),
            }
        }
        WM_LBUTTONUP => {
            let (x, y) = x_y(lparam);
            // The keys held at the release, as the message says (a posted
            // message has no keyboard state of its own).
            let ctrl = wparam.0 & 0x0008 != 0; // MK_CONTROL
            with_app(|app| {
                if app.video_mouse_up() {
                    return;
                }
                app.bookmark_keys(ctrl);
                app.mouse_up(x, y)
            });
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // `lParam` is the window that gets the mouse: this one is no loss.
            if lparam.0 != hwnd.0 as isize && with_app(|app| app.capture_lost()).is_none() {
                // The app is busy: our own ReleaseCapture lands here (the drag
                // is over already), and so does a menu's, inside a call of the
                // app (the drag is not). Once the app is free, a drag with no
                // mouse ends (`capture_check`).
                unsafe {
                    let _ = PostMessageW(Some(hwnd), split_ui::WM_APP_CAPTURE_CHECK, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        split_ui::WM_APP_CAPTURE_CHECK => {
            if with_app(|app| app.capture_check()).is_none() {
                retry_later(hwnd, msg, wparam, lparam);
            }
            LRESULT(0)
        }
        // A modal window or the system took the mouse: a drag is over.
        WM_CANCELMODE => {
            with_app(|app| app.abort_drag("cancel mode", true));
            LRESULT(0)
        }
        // The displays changed (one went, a size or a scale changed): a window
        // out of sight below the screen, or a proxy placed for the old ones,
        // would be left where nobody looks.
        WM_DISPLAYCHANGE => {
            with_app(|app| app.abort_drag("the displays changed", true));
            default()
        }
        WM_SETCURSOR => {
            let own = wparam.0 == hwnd.0 as usize && (lparam.0 & 0xFFFF) as u32 == HTCLIENT;
            if own && with_app(|app| app.lock_hand_cursor()).unwrap_or(false) {
                unsafe {
                    SetCursor(LoadCursorW(None, IDC_HAND).ok());
                }
                return LRESULT(1);
            }
            if own && with_app(|app| app.cursor_on_divider()).unwrap_or(false) {
                unsafe {
                    SetCursor(LoadCursorW(None, IDC_SIZEWE).ok());
                }
                return LRESULT(1);
            }
            default()
        }
        WM_LBUTTONDBLCLK => LRESULT(0),
        WM_XBUTTONDOWN => LRESULT(1),
        WM_XBUTTONUP => {
            let which = ((wparam.0 >> 16) & 0xFFFF) as u16;
            with_app(|app| app.x_button(which));
            LRESULT(1)
        }
        WM_MBUTTONUP => {
            let (x, y) = x_y(lparam);
            with_app(|app| {
                // A tab that is held is not closed by another button.
                if app.locked() || app.drag.is_some() || app.bookmark_middle_click(x, y) {
                    return;
                }
                if let Some(Hit::Tab(id) | Hit::Close(id)) = app.layout.hit(x, y) {
                    app.close_tab(id);
                }
            });
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = x_y(lparam);
            let _doing = crate::diag::doing(&"tab menu", 0);
            crate::menu::clicked();
            with_app(|app| app.context_menu(x, y));
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_SLEEP => {
                    let _doing = crate::diag::doing(&"timer:sleep", 0);
                    with_app(|app| app.sleep_tick());
                }
                TIMER_SAVE => {
                    let _doing = crate::diag::doing(&"timer:save", 0);
                    with_app(|app| app.save(false));
                }
                TIMER_RETRY => post_retries(hwnd),
                TIMER_FIELD_WARM => {
                    let _doing = crate::diag::doing(&"timer:field warm", 0);
                    with_app(|app| app.warm_field());
                }
                TIMER_EVENTS => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_EVENTS);
                    }
                    if with_app(|app| app.drain_events()).is_none() {
                        retry_later(hwnd, web::WM_APP_EVENTS, WPARAM(0), LPARAM(0));
                    }
                }
                TIMER_IDLE => {
                    let _doing = crate::diag::doing(&"timer:idle", 0);
                    with_app(|app| app.idle_work());
                }

                _ => {}
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            // It comes during a menu's or a dialog's own loop too, with the
            // app busy: done then, the change to dark or light was lost
            // until the next one. Its text is not kept, so it comes back bare.
            if with_app(|app| app.refresh_theme()).is_none() {
                retry_later(hwnd, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0));
            }
            default()
        }
        WM_DPICHANGED => {
            // The new scale first: the resize below lays the window out
            // again, and with the old scale that layout was wrong for a frame.
            // A message from anything else than the system can have no DPI.
            let dpi = match (wparam.0 & 0xFFFF) as u32 {
                0 => unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) },
                dpi => dpi,
            };
            let before = with_app(|app| {
                let before = app.scale;
                app.refresh_dpi(dpi);
                before
            });
            if let Some(before) = before
                && unsafe { IsZoomed(hwnd) }.as_bool()
            {
                scale_restored_place(hwnd, before, design::scale_for_dpi(dpi));
            }
            // The system always sends a rect; a message posted by anything
            // else may not have one.
            if let Some(suggested) = unsafe { crate::msg_param::read::<RECT>(lparam) } {
                let (w, h) =
                    (suggested.right.saturating_sub(suggested.left), suggested.bottom.saturating_sub(suggested.top));
                if w > 0 && h > 0 {
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            suggested.left,
                            suggested.top,
                            w,
                            h,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
            }
            crate::app_icon::apply(hwnd);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            if let Some(info) = unsafe { crate::msg_param::write::<MINMAXINFO>(lparam) } {
                let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) };
                let (x, y) = min_window_size(dpi);
                info.ptMinTrackSize = POINT { x, y };
            }
            LRESULT(0)
        }
        WM_NCACTIVATE => {
            // Keep the title bar looking active while our own popup has focus.
            let omnibar_open = with_app(|app| app.mode.is_some()).unwrap_or(false);
            // The window buttons go quieter in a window in the background.
            with_app(|app| app.set_window_active(wparam.0 != 0 || omnibar_open));
            if omnibar_open && wparam.0 == 0 {
                return unsafe { DefWindowProcW(hwnd, msg, WPARAM(1), lparam) };
            }
            default()
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
            if active {
                with_app(|app| {
                    app.reload_profiles();
                    app.adopt_saved_settings();
                    app.adopt_saved_history();
                    app.restore_focus();
                });
            } else {
                // Another program took the keyboard: the account list goes, and a
                // tab that is held is let go (its keys, Escape, are not ours now).
                with_app(|app| {
                    app.autofill_close();
                    app.abort_drag("the window lost the front", true);
                });
            }
            with_app(|app| app.window_activated(active));
            default()
        }
        WM_CLOSE => {
            let _doing = crate::diag::doing(&"close", 0);
            let shut_down = with_app(|app| app.shutdown()).is_some();
            // A modal loop inside the app (a menu) dispatches the close too:
            // destroyed then, the window went without the session written.
            if !close_now(shut_down, app_busy()) {
                retry_later(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            crate::diag::flush_now();
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            crate::journal::event("exit", serde_json::json!({}));
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => default(),
    }
}

impl App {
    // ---------- layout and painting ----------

    fn client_size(&self) -> (i32, i32) {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
        }
        (rect.right - rect.left, rect.bottom - rect.top)
    }

    fn tab_infos(&self) -> Vec<TabInfo<'_>> {
        let active = self.tabs.active;
        let live = |t: &crate::tabs::Tab<WebTab>| Some(t.id) == active;
        let mut infos: Vec<TabInfo<'_>> = self
            .tabs
            .tabs
            .iter()
            .map(|t| TabInfo { address: live(t).then_some(t.url.as_str()), ..tab_info(t) })
            .collect();
        // A tab of another window held over the strip has its place in it.
        if let Some((at, guest)) = self.guest_info() {
            infos.insert(at.min(infos.len()), guest);
        }
        infos
    }

    fn relayout(&mut self) {
        self.drop_look();
        self.tidy_pairs();
        self.lay_out();
        self.show_active();
        self.place_omnibar();
        self.invalidate();
    }

    /// The strip's geometry for the client area of now. A minimized window
    /// keeps the last one: its client area is 0 x 0, and a layout of that
    /// size has no column. Restored, the window then went from no column to
    /// a column, which is the user showing it again, and the column slid
    /// in. `WM_SIZE` lays out again when the window comes back.
    fn lay_out(&mut self) {
        if unsafe { IsIconic(self.hwnd) }.as_bool() {
            return;
        }
        let (width, height) = self.client_size();
        if self.locked() {
            self.lay_out_locked(width, height);
            return;
        }
        let metrics = Metrics { scale: self.scale };
        self.layout = tabbar::layout_chrome_with(
            &self.tab_infos(),
            &self.group_infos(),
            width,
            height,
            self.vertical,
            self.collapsed,
            self.compact,
            &metrics,
            self.extension_slots(),
            self.zoom_shown(),
            self.update.is_some(),
            self.space_mark_width(),
            self.profiles_shown(),
            self.settings.show_address_bar,
        );
        self.place_bookmarks();
        if self.fullscreen.on() {
            self.layout = fullscreen_ui::fullscreen_layout(width, height, self.vertical);
        }
    }

    /// The percent of the zoom chip: the zoom of the live page, when it is
    /// not 100 %.
    fn zoom_shown(&self) -> Option<u32> {
        self.tabs.active_tab().and_then(|t| tabbar::zoom_percent(t.zoom))
    }

    /// The engine changed the zoom of a view. The chip of the live page
    /// shows the new level, and flashes as a press does, so that each step
    /// of Ctrl+wheel is seen.
    fn zoom_changed(&mut self, id: u64, factor: f64) {
        let Some(tab) = self.tabs.get_mut(id) else { return };
        if tab.zoom == factor {
            return;
        }
        tab.zoom = factor;
        // Kept for the site, also after a restart; settings.json would keep
        // the host of a private page.
        if !tab.private && self.settings.set_zoom_for(&tab.url, factor) {
            self.save_settings();
        }
        if self.tabs.active == Some(id) {
            self.relayout_soft();
            self.motion.press(tabbar::HoverKey::Zoom);
        }
    }

    /// Ctrl+0 and a click on the chip: the live page back to 100 %.
    fn reset_zoom(&mut self) {
        let Some(id) = self.tabs.active else { return };
        if let Some(Live::Ready(web)) = self.tabs.get(id).map(|t| &t.live) {
            web.set_zoom(1.0);
        }
        // The engine sends no `ZoomChanged` for a change that the app makes.
        self.zoom_changed(id, 1.0);
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn hint(&self) -> Option<&str> {
        if let Some(error) = &self.env_error {
            return Some(error);
        }
        match self.tabs.active_tab() {
            None if self.engine.private_hint().is_some() => self.engine.private_hint(),
            None => Some("Press Ctrl+L to enter an address or search"),
            Some(_) => None,
        }
    }

    /// Draws the chrome, binding Direct2D only to the parts of `dirty` that
    /// show: a frame of the strip's motion renders the strip, and a full
    /// repaint the chrome around the pages, not the whole client area.
    fn paint(&mut self, hdc: windows::Win32::Graphics::Gdi::HDC, dirty: RECT) {
        if self.locked() {
            self.paint_locked(hdc, dirty);
            return;
        }
        let (width, height) = self.client_size();
        let loading = self.tabs.tabs.iter().any(|t| t.loading);
        let started = Instant::now();
        let frame = self.frame_now.take();
        let now = frame.unwrap_or(started);
        let fills = self.split_fills();
        self.motion.set_indicator(fills.iter().find(|(_, c)| *c == self.palette.accent).map(|(r, _)| *r));
        let next = self.motion.advance(&self.layout, self.strip_active(), self.hover, loading, now);
        let next = crate::anim::sooner(next, self.spaces_advance(now));
        let tabs_dx = self.paint_slide();
        let palette = self.palette;
        let mut surface = std::mem::take(&mut self.surface);
        let infos = self.tab_infos();
        let extension_initials = self.extension_initials();
        let pairs = self.split_pairs();
        let tab_groups = self.group_infos();
        let hint = self.hint().map(str::to_owned);
        let paint = tabbar::Paint {
            layout: &self.layout,
            tabs: &infos,
            active: self.strip_active(),
            palette: &palette,
            hint: hint.as_deref(),
            scale: self.scale,
            pairs: &pairs,
            tab_groups: &tab_groups,
            fills: &fills,
            extension_initials: &extension_initials,
            motion: &self.motion,
            maximized: self.is_maximized(),
            pressed: self.frame.pressed,
            window_active: !self.frame.inactive,
            nav: self.nav.state,
            tabs_dx,
            address_secure: self.tabs.active_tab().is_some_and(|t| omnibox::is_secure(&t.url, &self.cert_hosts)),
            window_muted: self.sound.muted,
            window_volume: self.sound.volume,
            music_playing: self.music.playing,
            shield_up: self.active_shield_state().0,
            shield_blocked: self.active_shield_state().1,
            media_downloading: self.media_dl.downloading,
        };
        let bar = crate::bookmark_bar::BarPaint {
            layout: &self.layout,
            entries: self.bookmark_entries(),
            palette: &palette,
            motion: &self.motion,
            scale: self.scale,
            held: self.bookmark_held(),
        };
        let dirty = RECT {
            left: dirty.left.max(0),
            top: dirty.top.max(0),
            right: dirty.right.min(width),
            bottom: dirty.bottom.min(height),
        };
        // With no page on it (the first paint, a view still being made),
        // the page's ground is one flat colour: GDI fills it, and Direct2D
        // draws only the chrome. A software target renders each pixel it is
        // bound to, and the ground is most of the window: repaints over a
        // view being made took 10-45 ms.
        let flat = (!self.active_is_native_video() && hint.is_none() && fills.is_empty() && self.motion.rail() >= 1.0)
            .then(|| {
                let c = self.layout.content;
                RECT { left: c.left, top: c.top, right: c.right, bottom: c.bottom }
            });
        // The pictures of the hidden pages are the ground (refer to `cover_ui`).
        let pictured = self.cover_pictured();
        if dirty.right > dirty.left && dirty.bottom > dirty.top {
            for rect in gfx::visible_rects(hdc, self.hwnd, dirty) {
                let (chrome, ground) = match flat {
                    Some(content) => split_off(rect, content),
                    None => (vec![rect], None),
                };
                if let Some(ground) = ground
                    && !pictured
                {
                    gfx::fill_gdi(hdc, ground, self.palette.field);
                }
                for piece in chrome {
                    let drawn = surface.paint(hdc, piece, |g| {
                        tabbar::paint(g, width, height, &paint);
                        self.paint_spaces(g, &palette, &paint);
                        self.paint_profile(g, &palette);
                        crate::bookmark_bar::paint(g, &bar);
                        self.paint_video_ui(g, &palette);
                    });
                    if !drawn {
                        gfx::fill_gdi(hdc, piece, palette.chrome);
                    }
                }
            }
            self.paint_cover(hdc);
        }
        self.surface = surface;
        self.dock_painted();
        // What is on screen now is known when this paint drew every change
        // (a frame of the motion) or the whole strip; after any other paint
        // the next frame draws the strip whole.
        let sheet = self.strip_sheet();
        let whole = sheet.values().all(|p| covers(dirty, p.bounds, width, height));
        self.painted_sheet = (frame.is_some() || whole).then_some(sheet);
        // Still moving: the frame clock repaints what moves, and stops by
        // itself when nothing asks again.
        if next.is_some() || self.motion_was_running {
            let ring = self.motion.only_spinning(now) && !self.spaces_sliding();
            crate::anim::mark(if ring { "ring" } else { "strip" });
            crate::anim::frame_shown(started);
        }
        if next.is_none() && self.motion_was_running {
            crate::anim::motion_rested();
        }
        self.motion_was_running = next.is_some();
        if let Some(ms) = next {
            crate::anim::report_frame(started.elapsed());
            crate::anim::repaint_area(self.hwnd, strip_frame_area, ms);
        }
    }

    fn strip_sheet(&self) -> tabbar::Sheet {
        let loading: Vec<u64> = self.tabs.tabs.iter().filter(|t| t.loading).map(|t| t.id).collect();
        self.motion.sheet(&self.layout, self.strip_active(), &loading, self.scale)
    }

    /// The part of the window the next frame of the strip's motion draws:
    /// only what changes since the frame on screen. None: all of it.
    fn frame_area(&mut self, now: Instant) -> Option<RECT> {
        let loading = self.tabs.tabs.iter().any(|t| t.loading);
        let fills = self.split_fills();
        self.motion.set_indicator(fills.iter().find(|(_, c)| *c == self.palette.accent).map(|(r, _)| *r));
        let next = self.motion.advance(&self.layout, self.strip_active(), self.hover, loading, now);
        let next = crate::anim::sooner(next, self.spaces_advance(now));
        self.frame_now = Some(now);
        let old = self.painted_sheet.as_ref()?;
        if self.motion.rail_moving() || self.motion.indicator_moving() {
            return self.moving_area(&fills);
        }
        if self.spaces_moving() {
            return self.slide_area(&fills, old);
        }
        match tabbar::changed_area(old, &self.strip_sheet()) {
            Some(area) => {
                let (width, height) = self.client_size();
                Some(RECT {
                    left: (area.left.floor() as i32).max(0),
                    top: (area.top.floor() as i32).max(0),
                    right: (area.right.ceil() as i32).min(width),
                    bottom: (area.bottom.ceil() as i32).min(height),
                })
            }
            None => {
                // Nothing to draw this frame; the motion goes on.
                self.frame_now = None;
                if let Some(ms) = next {
                    crate::anim::repaint_area(self.hwnd, strip_frame_area, ms);
                }
                Some(RECT::default())
            }
        }
    }

    fn invalidate_strip(&self) {
        let strip = self.layout.strip;
        if strip.width() == 0 {
            self.invalidate();
            return;
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), Some(&strip.win()), false);
        }
    }

    /// What a frame of a space slide repaints: the rows of the two lists
    /// and whatever else changed. The rest of the column stands still. A
    /// frame of the whole column took about 5 ms, close to what a 120 Hz
    /// frame leaves; the rows alone take about 1 ms less.
    fn slide_area(&self, fills: &[(tabbar::Rect, design::Rgb)], old: &tabbar::Sheet) -> Option<RECT> {
        let mut area = self.moving_area(fills)?;
        let Some((top, bottom)) = self.slide_rows() else { return Some(area) };
        // A card's drop shadow reaches past its row (as in `sheet`).
        let margin = (4.0 * self.scale).ceil() as i32;
        let rows = RECT { top: area.top.max(top - margin), bottom: area.bottom.min(bottom + margin), ..area };
        if rows.bottom <= rows.top {
            return Some(area);
        }
        area = rows;
        if let Some(changed) = tabbar::changed_area(old, &self.strip_sheet()) {
            let (width, height) = self.client_size();
            area.left = area.left.min((changed.left.floor() as i32).max(0));
            area.top = area.top.min((changed.top.floor() as i32).max(0));
            area.right = area.right.max((changed.right.ceil() as i32).min(width));
            area.bottom = area.bottom.max((changed.bottom.ceil() as i32).min(height));
        }
        Some(area)
    }

    /// What a frame of the strip's motion has to repaint: the strip (or the
    /// caption row when it is hidden) and the split's focus line.
    fn moving_area(&self, fills: &[(tabbar::Rect, design::Rgb)]) -> Option<RECT> {
        let strip = self.layout.strip;
        let base = if strip.width() > 0 { strip } else { self.layout.frame.caption };
        if base.width() == 0 {
            return None;
        }
        let mut area = base.win();
        for (r, _) in fills.iter().filter(|(_, c)| *c == self.palette.accent) {
            area.left = area.left.min(r.left);
            area.top = area.top.min(r.top);
            area.right = area.right.max(r.right);
            area.bottom = area.bottom.max(r.bottom);
        }
        Some(area)
    }

    fn update_title(&self) {
        if self.set_locked_title() {
            return;
        }
        let active = self.tabs.active_tab().map(|t| (t.label(), t.private));
        let title = private_tabs::window_title(active, &self.app_name());
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &wide(&title));
        }
    }

    fn refresh_theme(&mut self) {
        self.motion.reduced = !design::animations_enabled();
        crate::anim::refresh_reduced();
        for tab in self.tabs.all() {
            if let Live::Ready(web) = &tab.live {
                web.apply_theme(self.settings.theme);
            }
        }
        let palette = design::palette(self.settings.theme);
        // Windows sends WM_SETTINGCHANGE for many settings (the language, the
        // environment, a policyâ€¦): the windows are coloured again only when
        // the colours change, so they do not flash and redraw for nothing.
        if crate::settings_window::palette_key(&palette) == crate::settings_window::palette_key(&self.palette) {
            return;
        }
        self.palette = palette;
        apply_window_theme(self.hwnd, &self.palette);
        self.omnibar.set_palette(&self.palette);
        crate::menu::set_palette(&self.palette);
        crate::settings_window::set_palette(&self.palette);
        // They keep the colours they were shown with: they come back with
        // the new ones at the next hover.
        self.hide_card();
        self.hide_tip();
        self.restyle_vault();
        self.restyle_notify();
        self.invalidate();
    }

    /// The window has a new DPI. `WM_DPICHANGED` gives it.
    fn refresh_dpi(&mut self, dpi: u32) {
        self.scale = design::scale_for_dpi(dpi);
        let old = self.font;
        self.font = make_font(self.scale);
        crate::favicon::set_scale(self.scale);
        self.omnibar.set_font(self.font, self.scale);
        // Before the old font is deleted: the offer's controls still use it.
        self.restyle_vault();
        self.restyle_notify();
        unsafe {
            let _ = DeleteObject(old.into());
        }
        self.relayout();
    }

    // ---------- tab life cycle ----------

    /// A view that went out of sight with the keyboard in it would still get
    /// the keys that the person types (the next page takes the keyboard only
    /// when its slide ends). The main window holds the keyboard until then:
    /// its shortcuts continue to work, and no key goes to a hidden page.
    fn keyboard_off_hidden_views(&self) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
        unsafe {
            let focus = GetFocus();
            let ours = !focus.is_invalid() && focus != self.hwnd && IsChild(self.hwnd, focus).as_bool();
            if keyboard_in_hidden_view(ours, ours && IsWindowVisible(focus).as_bool()) {
                let _ = SetFocus(Some(self.hwnd));
            }
        }
    }

    fn wake_now(&mut self, id: u64) {
        crate::diag::trace(|| format!("wake tab={id}"));
        let Some(env) = self.env.clone() else {
            self.request_environment();
            return;
        };
        let Some(tab) = self.tabs.get(id) else { return };
        if !matches!(tab.live, Live::Asleep) {
            return;
        }
        let private = tab.private;
        self.scrolls.woke(id);
        if !private && self.take_spare(id) {
            if let Some(tab) = self.tabs.get_mut(id) {
                tab.live = Live::Creating;
            }
            return;
        }
        let Some(tab) = self.tabs.get_mut(id) else { return };
        tab.live = Live::Creating;
        let created = if tab.private {
            private_tabs::create_controller(&env, self.hwnd, id)
        } else {
            web::create_controller(&env, self.hwnd, id)
        };
        if let Err(err) = created {
            tab.live = Live::Asleep;
            // No later try can work: the runtime lacks what a private view
            // needs. The tab would stay empty, and each show would ask again.
            if private && err.code() == private_tabs::RUNTIME_TOO_OLD {
                self.private_tab_unsupported(id);
            }
        }
    }

    /// The engine starts with the first tab that needs a page, not with the
    /// window: with no tabs, no engine process runs at all. And not before
    /// the window's first paint: its start holds the UI thread for 25-30 ms,
    /// and the chrome comes first.
    fn request_environment(&mut self) {
        if self.env_requested || !self.environment_allowed() {
            return;
        }
        if !self.painted {
            self.env_after_paint = true;
            return;
        }
        self.env_requested = true;
        shield::start();
        let extensions = self.extensions_for_environment();
        match web::create_environment(&storage::engine_dir(), extensions) {
            Err(err) => self.environment_failed(format!("Cannot start WebView2: {err}")),
            Ok(()) => self.watch_first_view(),
        }
    }

    /// The window drew itself once: what waited for it starts.
    fn first_painted(&mut self) {
        self.painted = true;
        // The tab comes in a moment, and the engine takes the longest to start:
        // it starts with the window, and a view is ready when the tab is.
        if self.torn.expects_tab() {
            self.warm_up();
        }
        self.arrival_painted();
        if std::mem::take(&mut self.field_after_paint) && self.mode.is_none() {
            self.open_omnibar(Mode::NewTab);
        } else {
            self.omnibar.realize();
        }
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_FIELD_WARM, FIELD_WARM_AFTER_MS, None);
        }
        if std::mem::take(&mut self.env_after_paint) {
            self.request_environment();
        }
    }

    /// The field's first drawing, out of sight and before anyone asks for
    /// it: the first opening of the history panel took 15 ms more for it.
    /// Never while something moves or the field is open.
    fn warm_field(&mut self) {
        let busy = self.mode.is_some() || self.something_moves(Instant::now()) || crate::anim::stats().running;
        unsafe {
            if busy {
                SetTimer(Some(self.hwnd), TIMER_FIELD_WARM, FIELD_WARM_AGAIN_MS, None);
                return;
            }
            let _ = KillTimer(Some(self.hwnd), TIMER_FIELD_WARM);
        }
        self.omnibar.warm();
    }

    fn select(&mut self, id: u64) {
        if self.tabs.active == Some(id) {
            return;
        }
        self.unhold(id);
        if let Some(leaving) = self.tabs.active {
            self.leave_view(leaving);
            if let Some(Live::Ready(web)) = self.tabs.get(leaving).map(|t| &t.live) {
                web.read_scroll(leaving);
            }
            self.fullscreen_tab_leaves(leaving);
        }
        // A tab of a folded group (Ctrl+K, Ctrl+1â€¦8) unfolds it.
        let unfolds = self.tabs.is_hidden(id);
        if self.tabs.select(id) {
            // The zoom chip shows the level of the new live page.
            if unfolds || self.layout.zoom.map(|z| z.percent) != self.zoom_shown() {
                self.relayout_soft();
            }
            self.show_look(id);
            self.show_active();
            self.look_wait(id);
            self.cover_incoming(id);
            self.warm_up_if_asleep();
            self.session_dirty = true;
            self.invalidate();
            // Moving the keyboard into the page waits on the engine's process
            // (90-170 ms measured for a page that just woke): it follows once
            // the strip is at rest.
            self.focus_when_settled(id);
            // Sleep at once: the tab just left goes to sleep now, not at the
            // next tick (up to 15 s later).
            if self.settings.suspend_after_secs == 0 {
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_SLEEP, SLEEP_AFTER_SWITCH_MS, None);
                }
            }
        }
    }

    fn focus_page(&self) {
        let foreground = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        let front = keyboard_is_ours(foreground, &[self.hwnd, self.omnibar.popup]) || crate::bench::acts_in_front();
        if self.mode.is_some() || !front {
            return;
        }
        self.focus_page_now();
    }

    /// Gives the keyboard to the active page, or to the window while that
    /// page is being made. Only for a window that is in front.
    fn focus_page_now(&self) {
        if self.locked() {
            // A hidden page gets no key: the window holds the keyboard.
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(self.hwnd));
            }
            return;
        }
        if let Some(Live::Ready(web)) = self.tabs.active_tab().map(|t| &t.live) {
            let _doing = crate::diag::doing(&"view:focus", 0);
            web.focus();
        } else {
            // Also while the page is still being created: the keyboard leaves
            // the page shown before (beside it, in split view) instead of
            // staying there; the new page takes it once it is ready.
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(self.hwnd));
            }
        }
    }

    fn restore_focus(&self) {
        if self.mode.is_some() {
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(self.omnibar.edit));
            }
        } else {
            self.focus_page_now();
        }
    }

    fn open_tab(&mut self, url: &str, at: Option<usize>) {
        let id = self.tabs.insert(url, "", false, at);
        self.tabs.select(id);
        self.maybe_start_native_video(id, url);
        self.relayout();
        self.focus_page();
        self.session_dirty = true;
    }

    fn close_tab(&mut self, id: u64) {
        self.drop_look();
        self.close_tabs(&[id]);
    }

    /// Closes the tabs, then lays out, shows the views and moves the
    /// keyboard once, for the tab that is active at the end. One at a time,
    /// each tab that became active on the way took the keyboard (a call to
    /// the engine's process) and woke its view: 4 s for 300 tabs.
    pub(super) fn close_tabs(&mut self, ids: &[u64]) {
        if ids.is_empty() {
            return;
        }
        for &id in ids {
            self.close_one(id);
        }
        self.relayout();
        self.focus_page();
        self.session_dirty = true;
    }

    fn close_one(&mut self, id: u64) {
        // The tab that is held closes (its page closed itself, the engine died,
        // a key): the drag ends with it, and nothing follows a tab that is gone.
        if self.drag == Some(id) {
            self.abort_drag("its tab closed", false);
        }
        self.fullscreen_tab_leaves(id);
        self.stop_native_video(id);
        self.forget_thumb(id);
        self.scrolls.forget(id);
        self.curtain.closed(id);
        self.notify_tab_closed(id);
        let heir = self.unpair_closing(id);
        self.opening_closed(id);
        if let Some(tab) = self.tabs.close(id)
            && let Live::Ready(web) = tab.live
        {
            if tab.private { self.close_private_view(web) } else { web.close() }
        }
        if let Some(partner) = heir {
            self.tabs.select(partner);
        }
    }

    fn navigate_active(&mut self, url: &str) {
        let Some(id) = self.tabs.active else {
            self.open_tab(url, None);
            return;
        };
        if let Some(tab) = self.tabs.get_mut(id) {
            tab.url = url.to_string();
            tab.title.clear();
        } else {
            return;
        }
        if self.maybe_start_native_video(id, url) {
            self.session_dirty = true;
            return;
        }
        if let Some(tab) = self.tabs.get_mut(id)
            && let Live::Ready(web) = &tab.live
        {
            web.navigate(url);
        }
        self.show_active();
        self.focus_page();
        self.invalidate();
        self.session_dirty = true;
    }

    fn discard(&mut self, id: u64) {
        // Asleep, a private tab would lose its page and its cookies anyway.
        if self.tabs.get(id).is_some_and(|t| t.private) {
            self.close_tab(id);
            return;
        }
        self.fullscreen_tab_leaves(id);
        self.stop_native_video(id);
        if crate::journal::enabled()
            && let Some(tab) = self.tabs.get(id)
            && !tab.private
            && matches!(tab.live, Live::Ready(_))
        {
            let idle = tab.last_active.elapsed().as_secs();
            crate::journal::event(
                "discard",
                serde_json::json!({ "site": crate::journal::site(&tab.url), "idle_s": idle, "pinned": tab.pinned }),
            );
        }
        // Loaded again later, the page is no longer the window a page opened.
        self.popups.openings.forget_page(id);
        if let Some(tab) = self.tabs.get_mut(id) {
            if let Live::Ready(web) = std::mem::replace(&mut tab.live, Live::Asleep) {
                web.close();
            }
            tab.loading = false;
        }
    }

    /// The tabs, counted for the usage log.
    fn journal_tabs(&self) -> crate::journal::Tabs {
        let mut tabs = crate::journal::Tabs { minimized: self.memory.minimized(), ..Default::default() };
        for tab in self.tabs.all() {
            tabs.total += 1;
            tabs.loading += usize::from(tab.loading);
            if let Live::Ready(web) = &tab.live {
                tabs.live += 1;
                tabs.suspended += usize::from(web.suspended);
            }
        }
        tabs
    }

    fn keeps_awake(&self, url: &str) -> bool {
        self.settings.keep_awake.contains(omnibox::display_host(url))
    }

    /// Work that would make a click wait, done ahead while the person is
    /// away: the Settings window is made hidden, so opening it only shows
    /// it. Tried again later while the person is busy or something moves.
    fn idle_work(&mut self) {
        let away = system_idle().is_some_and(|idle| idle >= Duration::from_millis(u64::from(AWAY_AFTER_MS)));
        let busy = crate::anim::stats().running || self.mode.is_some();
        // The work starts while the person is away. Its steps are a few
        // milliseconds each, so once started they also go on while the
        // person uses the window (not while something moves or the field
        // is open).
        let started = crate::settings_window::building();
        unsafe {
            if !(away || started) || busy {
                SetTimer(Some(self.hwnd), TIMER_IDLE, IDLE_WORK_AFTER_MS, None);
                return;
            }
            let _ = KillTimer(Some(self.hwnd), TIMER_IDLE);
        }
        let done = crate::settings_window::prepare(
            self.hwnd,
            &self.settings,
            &self.palette,
            apply_settings::on_settings_changed,
        );
        if !done {
            // The next step soon: the thread is free between two of them.
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_IDLE, PREPARE_STEP_EVERY_MS, None);
            }
        }
    }

    /// Settings closed: its window is made again ahead of the next time.
    pub(super) fn settings_closed(&self) {
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_IDLE, IDLE_WORK_AFTER_MS, None);
        }
    }

    fn sleep_tick(&mut self) {
        let raw = system_pressure(self.settings.memory_pressure_percent);
        let pressure = self.filter_pressure(raw, Instant::now());
        // A discard only where Nea is a large part of the commit in use.
        let pressure = crate::memory::ours_to_answer(pressure, crate::web::engine_commit(), system_commit_in_use());
        crate::journal::pressure(&format!("{pressure:?}"));
        if crate::journal::sample_due(Instant::now()) {
            crate::journal::sample(self.journal_tabs());
        }
        self.sleep_pass(pressure);
        self.engine_trim();
        self.idle_trim();
    }

    /// Tabs out of sight go to their next stage (lowered, suspended, then
    /// destroyed down to their metadata; refer to `memory`). Pinned and
    /// private tabs may sleep but are never destroyed; kept-awake sites are
    /// left alone; a tab playing audio is never destroyed.
    ///
    /// Each stage is a call to the engine: one tick makes one discard or a
    /// few lighter calls, the longest idle tabs first, and the next tick
    /// comes sooner while work is left.
    fn sleep_pass(&mut self, pressure: crate::memory::Pressure) {
        // Under pressure there is no time for a pause of the person. A park
        // is only skipped at High: it costs 200 ms for each view and gives
        // back more commit than it costs (`memory::parks_first`).
        let low = pressure != crate::memory::Pressure::None;
        let urgent = pressure == crate::memory::Pressure::High;
        let may_park = crate::memory::parks_first(pressure);
        let now = Instant::now();
        let policy = crate::memory::Policy::new(self.settings.suspend_after_secs, self.settings.discard_after_mins);
        // Sleep at once (0 s): a tab left gives back all it holds, also its
        // drawing in the GPU process. Its picture covers the return.
        let at_once = policy.suspend_after.is_zero();
        let minimized = self.memory.minimized();
        let mut to_discard = Vec::new();
        let mut stages = Vec::new();
        // Live views out of sight that may still be discarded: what the cap counts.
        let mut capped = Vec::new();
        // Views out of sight that are not suspended and not due for it yet.
        let mut awake_views = Vec::new();
        // A page that waits for its sign-in pop-up stays live too.
        // So does a site that may notify: a sleeping page sends nothing,
        // though a hidden notification-only page can still lower its memory
        // target level without suspending scripts or notifications.
        let keep_awake: Vec<(bool, bool)> = self
            .tabs
            .all()
            .map(|t| {
                let explicit = self.keeps_awake(&t.url) || self.waits_for_popup(t.id);
                let notifies = self.notifies(&t.url, t.private);
                (explicit || notifies, notifies && !explicit)
            })
            .collect();
        let mut suspended_count =
            self.tabs.all().filter(|t| matches!(&t.live, Live::Ready(web) if web.suspended)).count();
        // Both pages of the pair on screen are in use: their idle time starts
        // when they leave the screen, or when the window is minimized. The
        // tabs of the other spaces are background tabs like any other.
        let visible = self.visible_tabs();
        for (tab, (awake, notify_only)) in self.tabs.all_mut().zip(keep_awake) {
            let shown = visible.contains(&tab.id);
            if shown && !minimized {
                tab.last_active = now;
                continue;
            }
            let Live::Ready(web) = &mut tab.live else { continue };
            if web.suspend_refused(now, crate::memory::SUSPEND_AGAIN_AFTER) {
                continue;
            }
            // A page suspended while it loads does not finish its load: it
            // comes back white, and its tab shows a load that never ends.
            // Past the time limit the load stops first: the page keeps what
            // arrived, and it sleeps on the next tick.
            if tab.loading {
                if !urgent && crate::memory::loads_on(true, now.duration_since(tab.loading_since)) {
                    continue;
                }
                web.stop_loading();
                tab.loading = false;
                if !urgent {
                    continue;
                }
            }
            if !urgent && crate::memory::settles(tab.settle_from.map(|at| now.duration_since(at))) {
                continue;
            }
            let idle = now.duration_since(tab.last_active);
            // Keep notification sites alive, but let the engine shed caches
            // once hidden so they use less background memory and CPU.
            if notify_only && !shown && !web.lowered && idle >= policy.lower_after {
                stages.push((tab.last_active, tab.id, crate::memory::Step::Lower, false));
                continue;
            }
            let facts = crate::memory::Facts {
                idle,
                minimized_on_screen: shown,
                keep_awake: awake,
                pinned: tab.pinned,
                private: tab.private,
                playing_audio: false,
                lowered: web.lowered,
                suspended: web.suspended,
            };
            let step = crate::memory::step(&facts, &policy, pressure);
            // With no pressure, recently-suspended tabs keep their compositor
            // surface intact so returning to them is instant; older tabs (or
            // beyond the surface budget) still park to release GPU surfaces.
            // At Low pressure every view parks (`memory::parks_before_suspend`).
            let park = crate::memory::parks_before_suspend(pressure, shown, at_once, idle, suspended_count);
            match step {
                crate::memory::Step::Discard => to_discard.push((tab.last_active, tab.id, Some(facts))),
                crate::memory::Step::Keep => {}
                crate::memory::Step::Suspend => {
                    suspended_count += 1;
                    stages.push((tab.last_active, tab.id, step, park));
                }
                step => stages.push((tab.last_active, tab.id, step, park)),
            }
            if step != crate::memory::Step::Discard && !tab.pinned && !tab.private && !awake && !shown {
                capped.push((tab.last_active, tab.id));
            }
            if matches!(step, crate::memory::Step::Keep | crate::memory::Step::Lower)
                && !facts.suspended
                && !awake
                && !shown
            {
                awake_views.push((tab.last_active, tab.id));
            }
        }
        for id in crate::memory::over_awake(&awake_views, crate::memory::AWAKE_TABS) {
            stages.retain(|(_, stage, ..)| *stage != id);
            let since = awake_views.iter().find(|(_, view)| *view == id).map_or(now, |(since, _)| *since);
            // These views are out of sight, never on screen.
            let park = crate::memory::parks_before_suspend(
                pressure,
                false,
                at_once,
                now.duration_since(since),
                suspended_count,
            );
            suspended_count += 1;
            stages.push((since, id, crate::memory::Step::Suspend, park));
        }
        if let Some(limit) = crate::memory::live_limit(self.settings.live_tabs_limit) {
            to_discard
                .extend(crate::memory::over_cap(&capped, limit, now).into_iter().map(|(since, id)| (since, id, None)));
        }
        // A call to the engine holds the window: never while the strip or
        // the field moves, and a discard (hundreds of ms when the engine is
        // busy) only once the person paused, unless memory is low.
        // The same while the person moves or resizes the window: the timer
        // runs inside that loop, and a call would stop the window for its
        // length. Not under High pressure: there memory comes first.
        let work = !to_discard.is_empty() || !stages.is_empty();
        let busy = !to_discard.is_empty() && !urgent && !quiet_for(QUIET_BEFORE_DISCARD);
        let dragged = !urgent && self.drags_window_or_tab();
        if work && (busy || dragged || self.something_moves(now)) {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_SLEEP, SLEEP_AGAIN_MS, None);
            }
            return;
        }
        if low {
            self.trim_under_pressure();
            self.measure_pages(now);
        }
        // Under High pressure: one tab at a time, the largest first, and the
        // pressure is measured again before the next one.
        let mut held_back = false;
        if urgent {
            if self
                .memory
                .pressure_discard_at
                .is_some_and(|at| now.duration_since(at) < crate::memory::PRESSURE_DISCARD_EVERY)
            {
                held_back = !to_discard.is_empty();
                to_discard.clear();
            }
            crate::memory::discard_order(&mut to_discard, &self.tab_commit());
        } else {
            to_discard.sort_by_key(|(since, ..)| *since);
        }
        stages.sort_by_key(|(since, ..)| *since);
        let mut discarded = 0;
        let mut suspended = false;
        let started = Instant::now();
        let mut pending = to_discard.into_iter();
        for (_, id, facts) in pending.by_ref() {
            let Some(Live::Ready(web)) = self.tabs.get(id).map(|t| &t.live) else { continue };
            if web.is_playing_audio() {
                // A page that plays sound is never cut off; one due for
                // discard goes to the stage it may still take.
                if let Some(mut facts) = facts {
                    facts.playing_audio = true;
                    let step = crate::memory::step(&facts, &policy, pressure);
                    if step != crate::memory::Step::Keep {
                        stages.insert(0, (now, id, step, may_park));
                    }
                }
                continue;
            }
            {
                let _doing = crate::diag::doing(&"view:close", id);
                self.discard(id);
            }
            discarded += 1;
            if discarded == DISCARDS_PER_TICK {
                break;
            }
        }
        let mut more = held_back || pending.next().is_some();
        if discarded > 0 {
            if urgent {
                self.memory.pressure_discard_at = Some(now);
            }
            self.invalidate();
            more |= !stages.is_empty();
        } else {
            more |= stages.len() > STAGES_PER_TICK;
            for (_, id, step, park) in stages.into_iter().take(STAGES_PER_TICK) {
                if let Some(Live::Ready(web)) = self.tabs.get_mut(id).map(|t| &mut t.live) {
                    match step {
                        crate::memory::Step::Suspend => {
                            let parked = web.parked_for(now);
                            match crate::memory::park_step(park, parked) {
                                crate::memory::Park::Start => {
                                    let _doing = crate::diag::doing(&"view:park", id);
                                    web.park(now);
                                    more = true;
                                }
                                crate::memory::Park::Wait => more = true,
                                crate::memory::Park::Done => {
                                    web.suspend();
                                    suspended = true;
                                }
                            }
                        }
                        crate::memory::Step::Lower => {
                            web.lower();
                            // A lowered page runs on, but its renderer is
                            // trimmed with the suspended ones.
                            suspended = true;
                        }
                        crate::memory::Step::Keep | crate::memory::Step::Discard => {}
                    }
                }
            }
        }
        if suspended {
            self.suspended_a_view(now);
        }
        let mut next = if more { sleep_again_ms(started.elapsed()) } else { SLEEP_EVERY_MS };
        if let Some(wait) = self.engine_trim_in(Instant::now()) {
            next = next.min((wait.as_millis() as u32).max(SLEEP_AGAIN_MS));
        }
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SLEEP, next, None);
        }
    }

    // ---------- engine events ----------

    fn drain_events(&mut self) {
        let started = Instant::now();
        while let Some(event) = web::pop() {
            {
                let _doing = crate::diag::doing(event.name(), event.tab());
                self.bench.observe(&event);
                self.handle(event);
            }
            if yield_events(started.elapsed(), web::queued()) {
                // A timer comes after the paint and the input that wait.
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_EVENTS, USER_TIMER_MINIMUM, None);
                }
                break;
            }
        }
        self.bench_poll();
    }

    fn handle(&mut self, event: Event) {
        if event.generation().is_some_and(|g| g != web::generation()) {
            self.stale_engine_event(event);
            return;
        }
        match event {
            Event::EnvironmentReady(_, result) => self.environment_ready(result),
            Event::BrowserExited(_, failed) => self.browser_exited(failed),
            Event::ControllerReady(engine_ui::SPARE, _, result) => {
                self.first_view_came();
                self.spare_ready(result)
            }
            Event::ControllerReady(id, _, result) => {
                self.first_view_came();
                self.view_ready(id, result)
            }
            Event::TitleChanged(id) => {
                let records = self.tabs.records(id);
                if let Some(tab) = self.tabs.get_mut(id)
                    && let Live::Ready(web) = &tab.live
                {
                    tab.title = web.title();
                    if records {
                        self.history.set_title(&tab.url, &tab.title);
                    }
                }
                self.after_tab_change(id);
            }
            Event::SourceChanged(id) => {
                let mut site_zoom = None;
                if let Some(tab) = self.tabs.get_mut(id)
                    && let Live::Ready(web) = &tab.live
                {
                    let source = web.source();
                    if !source.is_empty() {
                        // The view keeps its zoom from page to page: a page of
                        // another site gets the zoom kept for that site.
                        let zoom = (!tab.private).then(|| self.settings.zoom_for(&source));
                        tab.url = source;
                        if let Some(zoom) = zoom.filter(|&z| z != tab.zoom) {
                            web.set_zoom(zoom);
                            site_zoom = Some(zoom);
                        }
                    }
                }
                // The engine sends no `ZoomChanged` for a change that the app makes.
                if let Some(zoom) = site_zoom {
                    self.zoom_changed(id, zoom);
                }
                if let Some(url) = self.tabs.get(id).map(|t| t.url.clone()) {
                    if crate::youtube::video_id(&url).is_some() {
                        self.maybe_start_native_video(id, &url);
                    }
                    if crate::youtube::is_youtube_host(&url)
                        && let Some(Live::Ready(web)) = self.tabs.get(id).map(|t| &t.live)
                    {
                        crate::inject::execute_without_gesture(&web.webview, crate::inject::YOUTUBE_LITE);
                    }
                }
                self.apply_window_sound_to_tab(id);
                if self.tabs.active == Some(id) {
                    self.schedule_settle_trim();
                }
                self.after_tab_change(id);
            }
            Event::NavigationStarting(id) => {
                self.curtain.navigated(id);
                if let Some(tab) = self.tabs.get_mut(id) {
                    tab.loading = true;
                    tab.loading_since = Instant::now();
                }
                if let Some(tab) = self.tabs.get(id)
                    && crate::youtube::is_youtube_host(&tab.url)
                    && let Live::Ready(web) = &tab.live
                {
                    crate::inject::execute_without_gesture(&web.webview, crate::inject::YOUTUBE_LITE);
                }
                if let Some(tab) = self.tabs.get(id)
                    && crate::youtube::is_youtube_host(&tab.url)
                    && let Live::Ready(web) = &tab.live
                {
                    crate::inject::execute_without_gesture(&web.webview, crate::inject::YOUTUBE_LITE);
                }
                self.apply_window_sound_to_tab(id);
                if self.tabs.active == Some(id) {
                    self.refresh_nav();
                    self.schedule_settle_trim();
                }
                self.invalidate();
            }
            Event::NavigationCompleted(id, ok, status) => {
                self.page_arrived();
                // A private tab leaves nothing in the usage log, not even a site.
                if let Some(tab) = self.tabs.get(id)
                    && !tab.private
                    && web::is_real_navigation_failure(ok, status, &tab.url)
                {
                    crate::journal::event(
                        "navigation_failed",
                        serde_json::json!({ "site": crate::journal::site(&tab.url), "status": status }),
                    );
                }
                let records = self.tabs.records(id);
                if let Some(tab) = self.tabs.get_mut(id) {
                    tab.loading = false;
                    tab.settle_from = Some(Instant::now());
                    if ok && records {
                        self.history.record_visit(&tab.url, &tab.title, unix_now());
                    }
                }
                if let Some(tab) = self.tabs.get(id)
                    && crate::youtube::is_youtube_host(&tab.url)
                    && let Live::Ready(web) = &tab.live
                {
                    crate::inject::execute_without_gesture(&web.webview, crate::inject::YOUTUBE_LITE);
                }
                if let Some(tab) = self.tabs.get(id)
                    && crate::youtube::is_youtube_host(&tab.url)
                    && let Live::Ready(web) = &tab.live
                {
                    crate::inject::execute_without_gesture(&web.webview, crate::inject::YOUTUBE_LITE);
                }
                self.apply_window_sound_to_tab(id);
                if self.tabs.active == Some(id) {
                    self.refresh_nav();
                    self.schedule_settle_trim();
                }
                if ok && self.visible_tabs().contains(&id) {
                    self.capture_thumb(id, true);
                }
                self.launch_look_navigated(id);
                if let Some(Live::Ready(web)) = self.tabs.get(id).map(|t| &t.live)
                    && let Some((x, y)) = self.scrolls.arrived(id, &web.source(), ok)
                {
                    web.restore_scroll(x, y);
                }
                self.invalidate();
            }
            Event::NewWindow(from, url, user_initiated, request) => self.new_window(from, url, user_initiated, request),
            Event::CloseRequested(id) => self.page_closed_itself(id),
            Event::ProcessFailed(id, _, kind) => self.process_failed(id, kind),
            Event::PageClicked(id) => self.page_focused(id),
            Event::HistoryChanged(id) => {
                if let Some(tab) = self.tabs.get(id)
                    && crate::youtube::is_youtube_host(&tab.url)
                    && let Live::Ready(web) = &tab.live
                {
                    crate::inject::execute_without_gesture(&web.webview, crate::inject::YOUTUBE_LITE);
                }
                if let Some(tab) = self.tabs.get(id)
                    && crate::youtube::is_youtube_host(&tab.url)
                    && let Live::Ready(web) = &tab.live
                {
                    crate::inject::execute_without_gesture(&web.webview, crate::inject::YOUTUBE_LITE);
                }
                self.apply_window_sound_to_tab(id);
                if self.tabs.active == Some(id) {
                    self.refresh_nav();
                    self.schedule_settle_trim();
                }
            }
            Event::NavHistory(id, back, json) => self.on_nav_history(id, back, &json),
            Event::Drawn(id) => self.look_drawn(id),
            Event::LookProof(id, shown) => self.look_proof(id, shown),
            Event::Captured(id) => self.view_captured(id),
            Event::FindChanged(id) => {
                if self.mode == Some(Mode::Find) && self.tabs.active == Some(id) {
                    self.show_find_status();
                }
            }
            Event::WebMessage(id, source, json) => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
                if let Some(message) = crate::extension_shim::parse(&json, crate::extension_shim::token(), now) {
                    self.on_shim_message(id, message);
                    return;
                }
                if let Some(request) = crate::webstore::store_request(&source, &json) {
                    self.store_page_request(id, request);
                    return;
                }
                // A private tab hides nothing for good: curtain.json outlives it.
                if !self.tabs.get(id).is_some_and(|t| t.private) {
                    let live = live_webs(&self.tabs);
                    self.curtain.on_message(id, &source, &json, live);
                }
            }
            Event::Command(command) => self.run(command),
            Event::CancelTabDrag => {
                self.cancel_tab_drag();
            }
            Event::FullScreen(id) => self.page_fullscreen(id),
            Event::ZoomChanged(id, factor) => self.zoom_changed(id, factor),
            Event::Download(download) => self.on_download(download),
            Event::Vault(id, message) => self.on_vault_message(id, message),
            Event::Scrolled(id, url, x, y) => {
                if self.tabs.get(id).is_some() {
                    self.scrolls.left(id, &url, x, y);
                    self.tear_scroll_arrived(id, x, y);
                }
            }
            Event::Extension(event) => self.on_extension_event(event),
            Event::Notify(id, message) => self.on_notify(id, message),
            Event::ImportPasswords => self.import_from_page(),
            Event::CertificateError(_, host) => self.certificate_error(host),
        }
    }

    /// A server's certificate was not trusted: its pages are not shown as
    /// secure from now on, whatever the person does with the error page.
    fn certificate_error(&mut self, host: String) {
        // A page can ask for many names: the list stays small.
        if host.is_empty() || self.cert_hosts.len() >= MAX_CERT_HOSTS || !self.cert_hosts.insert(host) {
            return;
        }
        self.invalidate();
    }

    fn after_tab_change(&mut self, id: u64) {
        if self.tabs.active == Some(id) {
            self.update_title();
        }
        self.session_dirty = true;
        self.relayout_soft();
    }

    /// Repaint the strip without touching the views (labels changed).
    fn relayout_soft(&mut self) {
        self.lay_out();
        self.invalidate();
    }

    fn controller_ready(
        &mut self,
        id: u64,
        result: windows::core::Result<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller>,
    ) {
        let started = Instant::now();
        let _traced = Traced(started, id);
        // A failure, or a view nobody waits for any more (the tab closed or
        // slept while it was made), ends here.
        let Some(controller) = self.view_arrived(id, result) else { return };
        let Some(tab) = self.tabs.get_mut(id) else {
            unsafe {
                let _ = controller.Close();
            }
            return;
        };
        // Its navigation comes after the wiring: it does not sleep before.
        tab.settle_from = Some(started);
        let mut main_profile = None;
        match WebTab::new(id, controller, self.shortcuts.clone(), self.settings.theme) {
            Ok(mut web) => {
                // A page may ask to notify from any tab; the decisions the
                // engine kept are read from the main profile.
                let _ = crate::notify_watch::watch(&web.webview, id);
                if !tab.private {
                    main_profile = Some(web.webview.clone());
                }
                // A private tab keeps no passwords: no capture, no account menu.
                web.passwords = !tab.private;
                // The engine's "Import passwords" opens a page the engine does not have.
                let _ = crate::context_menu::watch(&web.webview, !tab.private);
                // A private download is not listed in the panel: downloads.json outlives it.
                if !tab.private {
                    let _ = crate::download_watch::watch(&web.webview, id);
                }
                self.curtain.install(&web, id);
                crate::webstore::watch(&web.webview);
                web.apply_privacy(self.settings.block_trackers);
                if web.passwords {
                    let _ = crate::vault_watch::watch(&web.webview, id);
                }
                if !tab.private {
                    crate::favicon::watch(&web.webview, self.hwnd);
                }
                // A new view starts at 100 %: it gets the level of the view
                // before it, or the one kept for its site.
                if tab.zoom == 1.0 && !tab.private {
                    tab.zoom = self.settings.zoom_for(&tab.url);
                }
                if tab.zoom != 1.0 {
                    web.set_zoom(tab.zoom);
                }
                if tab.muted || self.sound.muted {
                    web.set_muted(true);
                }
                let url = if tab.url.is_empty() { "about:blank".to_string() } else { tab.url.clone() };
                // A tab that a page opened gets its page from the engine.
                if !self.answer_opening(id, &web.webview) {
                    web.navigate(&url);
                }
                let Some(tab) = self.tabs.get_mut(id) else {
                    web.close();
                    return;
                };
                tab.live = Live::Ready(web);
            }
            Err(_) => {
                tab.live = Live::Asleep;
                if tab.private {
                    self.close_tab(id);
                    return;
                }
            }
        }
        if let Some(view) = main_profile {
            self.notify_import(&view);
        }
        self.extensions_view_ready();
        self.show_active();
        // A new view is on top of its siblings: the picture of a torn tab
        // stays over it until the page paints.
        self.launch_look_raise();
        self.look_new_view(id);
        // Moving the keyboard waits on the engine's process: only for the
        // page that takes it, not for each view made out of sight.
        if self.tabs.active == Some(id) {
            self.focus_page();
        }
        self.invalidate();
    }

    // ---------- commands ----------

    fn run(&mut self, command: Command) {
        let _doing = crate::diag::doing(&"command", 0);
        crate::diag::trace(|| format!("command {}", command.name()));
        // A locked window runs nothing: not from a key, a page, a menu or
        // the window menu.
        if self.locked() {
            return;
        }
        let started = Instant::now();
        self.run_command(command);
        // For measurements (NEA_TRACE=1): how long the command held the window.
        crate::diag::trace(|| {
            format!("command {} done in {:.3} ms", command.name(), started.elapsed().as_secs_f64() * 1000.0)
        });
    }

    fn run_command(&mut self, command: Command) {
        match command {
            Command::FocusAddress => {
                let mode = if self.tabs.active.is_some() { Mode::Address } else { Mode::NewTab };
                self.open_omnibar(mode);
            }
            Command::NewTab => self.open_omnibar(Mode::NewTab),
            Command::Fullscreen => self.toggle_fullscreen(),
            Command::ResetZoom => self.reset_zoom(),
            Command::NewPrivateTab => self.open_omnibar(Mode::NewPrivateTab),
            Command::SwitchTab => self.open_omnibar(Mode::Switch),
            Command::Find => {
                if self.tabs.active.is_some() {
                    self.open_omnibar(Mode::Find);
                }
            }
            Command::CloseTab => {
                if let Some(id) = self.tabs.active {
                    self.close_omnibar();
                    self.close_tab(id);
                }
            }
            Command::ReopenTab => {
                if let Some(closed) = self.tabs.pop_closed() {
                    // Back in the space it was closed in, if that space still
                    // exists; if not, in the active one. It keeps its pin.
                    if self.tabs.space_by_id(closed.space).is_some() {
                        self.switch_space(closed.space);
                    }
                    let id = self.tabs.insert(&closed.url, &closed.title, closed.pinned, Some(closed.index));
                    self.tabs.select(id);
                    self.relayout();
                    self.focus_page();
                }
            }
            Command::Back => self.with_active_web(|w| w.back()),
            Command::Forward => self.with_active_web(|w| w.forward()),
            Command::Reload => self.reload_active(false),
            Command::HardReload => self.reload_active(true),
            Command::Downloads => self.open_panel(PanelKind::Downloads),
            Command::Bookmarks => self.open_panel(PanelKind::Bookmarks),
            Command::History => self.open_panel(PanelKind::History),
            Command::ToggleBookmark => self.toggle_bookmark(),
            Command::ToggleBookmarksBar => self.toggle_bookmarks_bar(),
            Command::Settings => self.open_settings(),
            Command::Passwords => self.open_panel(PanelKind::Passwords),
            Command::PrevTab => {
                if let Some(id) = self.tabs.neighbour(-1) {
                    self.select(id);
                }
            }
            Command::NextTab => {
                if let Some(id) = self.tabs.neighbour(1) {
                    self.select(id);
                }
            }
            Command::GoToTab(n) => {
                if let Some(id) = self.tabs.by_number(n) {
                    self.select(id);
                }
            }
            Command::ToggleTabLayout => self.set_tab_layout(!self.vertical, false),
            Command::ToggleSidebar => self.set_tab_layout(self.vertical, !self.collapsed),
            // From a top strip it goes to the column, with the icons only.
            Command::ToggleCompactTabs => {
                let compact = !self.vertical || !self.compact;
                self.set_tab_layout_with(true, false, compact);
            }
            Command::DuplicateTab => {
                if let Some(tab) = self.tabs.active_tab() {
                    let (url, private) = (tab.url.clone(), tab.private);
                    let at = self.tabs.after_active();
                    if private { self.open_private_tab(&url, at) } else { self.open_tab(&url, at) }
                }
            }
            Command::CopyAddress => {
                if let Some(tab) = self.tabs.active_tab() {
                    set_clipboard(self.hwnd, &tab.url);
                }
            }
            Command::PasteAndGo => {
                if let Some(text) = get_clipboard(self.hwnd)
                    && let Some(url) = omnibox::resolve(&text, &self.settings.search_url)
                {
                    self.close_omnibar();
                    self.navigate_active(&url);
                }
            }
            Command::PinTab => {
                if let Some(id) = self.tabs.active {
                    self.toggle_pin_with_pair(id);
                    self.session_dirty = true;
                    self.relayout_soft();
                }
            }
            Command::KeepAwake => {
                // settings.json would keep the host of a private page.
                if let Some(tab) = self.tabs.active_tab().filter(|t| !t.private) {
                    let host = omnibox::display_host(&tab.url).to_string();
                    if !host.is_empty() && !self.settings.keep_awake.remove(&host) {
                        self.settings.keep_awake.insert(host);
                    }
                    self.save_settings();
                    crate::settings_window::sync(&self.settings);
                }
            }
            Command::ReaderMode => self.with_active_web(|w| reader::toggle(w)),
            Command::FloatingVideo => self.with_active_web(|w| pip::toggle(w)),
            Command::HideElement => {
                if let Some(tab) = self.tabs.active_tab().filter(|t| !t.private)
                    && let Live::Ready(web) = &tab.live
                {
                    self.curtain.toggle_picker(tab.id, web);
                }
            }
            Command::ShowHidden => {
                self.save_before_modal();
                let frame = self.omnibar_frame();
                let (x, y, width) = (frame.left, frame.top, frame.width);
                if let Some(tab) = self.tabs.active_tab()
                    && let Live::Ready(web) = &tab.live
                {
                    self.curtain.show_hidden(self.hwnd, (x + width / 2, y), web, live_webs(&self.tabs));
                }
                self.focus_page();
            }
            Command::ToggleShield => {
                // settings.json would keep the host of a private page.
                if let Some(tab) = self.tabs.active_tab().filter(|t| !t.private) {
                    let host = shield::site_key(&tab.url).to_string();
                    if !host.is_empty() && !self.settings.shield_disabled.remove(&host) {
                        self.settings.shield_disabled.insert(host);
                    }
                    shield::set_disabled(&self.settings.shield_disabled);
                    self.save_settings();
                    // An open Settings window holds a copy: its next change would undo this.
                    crate::settings_window::sync(&self.settings);
                    // Bypassing the cache: what loaded while blocking was off
                    // sits there and is served without passing the filters.
                    self.reload_active(true);
                }
            }
            Command::TogglePopups => self.toggle_popups(),
            Command::SplitPage => self.split_command(),
            Command::Unsplit => {
                if let Some(id) = self.tabs.active {
                    self.unsplit(id);
                }
            }
            Command::FocusLeftPage => self.focus_side(Side::Left),
            Command::FocusRightPage => self.focus_side(Side::Right),
            Command::GroupTab | Command::UngroupTab | Command::ToggleGroup => self.group_command(command),
            Command::GoToSpace(_) | Command::NextSpace | Command::PrevSpace | Command::NewSpace => {
                self.space_command(command)
            }
            Command::NewWindow => self.open_new_window(),
            Command::DetachTab => {
                if let Some(id) = self.tabs.active {
                    self.detach_tab(id);
                }
            }
        }
    }

    fn open_new_window(&self) {
        let torn = crate::window_launch::Torn::default();
        let _ = crate::window_launch::spawn_window(crate::profile_launch::current(), None, &torn);
    }

    /// The tab as another window takes it. Its scroll is not here: the
    /// caller that knows it adds it (`tear_ui`).
    fn tab_transfer(&self, id: u64) -> Option<crate::window_launch::TabTransfer> {
        let tab = self.tabs.get(id)?;
        Some(crate::window_launch::TabTransfer {
            url: tab.url.clone(),
            // The window that takes it cuts it too; cut here, the message fits.
            title: tab.title.chars().take(crate::window_launch::MAX_TITLE_CHARS).collect(),
            private: tab.private,
            pinned: tab.pinned && !tab.private,
            muted: tab.muted,
            ..Default::default()
        })
    }

    /// Makes the tab that came from another window, at the end of the strip,
    /// with its mute and where its page was scrolled. The caller places and
    /// selects it. Nothing is loaded: a tab has no page until it is shown.
    fn insert_transferred(&mut self, tab: &crate::window_launch::TabTransfer) -> u64 {
        let id = if tab.private {
            self.tabs.insert_private(&tab.url, None)
        } else {
            self.tabs.insert(&tab.url, &tab.title, tab.pinned, None)
        };
        if let Some(inserted) = self.tabs.get_mut(id) {
            inserted.muted = tab.muted;
        }
        self.scrolls.left(id, &tab.url, tab.scroll_x, tab.scroll_y);
        id
    }

    /// The tab that `insert_transferred` made goes again, before any page was
    /// made for it: the window that sent it keeps it, because this one could
    /// not hold it safely (its file of tabs did not reach the disk).
    fn undo_transferred(&mut self, id: u64, active_before: Option<u64>) {
        self.scrolls.forget(id);
        self.tabs.take(id);
        self.tabs.active = active_before.filter(|before| self.tabs.get(*before).is_some()).or(self.tabs.active);
        self.session_dirty = true;
    }

    /// Where this window's own tabs are written, and whether that file is held
    /// (it exists and could not be read: nothing is written over it, so a tab
    /// that came would live only in memory).
    fn session_held(&self) -> bool {
        let path = match self.slot {
            None => storage::data_dir().join("session.json"),
            Some(slot) => crate::window_launch::slot_path(slot),
        };
        storage::is_held(&path)
    }

    /// A tab sent by another Nea window. A window that opened for a torn tab
    /// takes it only from the window that opened it (`arrival_take`); any
    /// other window takes it as an older Nea sent it, at the pointer. True
    /// only when the tab is in: the sender drops its own tab on that.
    fn receive_tab(&mut self, from: isize, tab: crate::window_launch::TabTransfer) -> bool {
        if self.torn.expects_tab() {
            return self.arrival_take(from, tab);
        }
        // The window that opened this one sent its tab already: once.
        if self.torn.opened_by(from) || self.locked() || self.session_held() {
            return false;
        }
        let before = self.tabs.active;
        let id = self.insert_transferred(&tab);
        // Dropped on the strip, it lands where the pointer is, as in Chrome.
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_ok()
                && windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut pt).as_bool()
                && let Some(at) = self.layout.drop_at(pt.x, pt.y)
            {
                self.tabs.drop_tab(id, at);
            }
        }
        self.tabs.select(id);
        // Its file of tabs is on disk before the sender hears "taken".
        if let Err(why) = self.save_session_flushed(Duration::from_millis(crate::dock::SAVE_BEFORE_ANSWER_MS)) {
            crate::diag::trace(|| format!("tab received: not taken, the file of tabs did not reach the disk: {why}"));
            self.undo_transferred(id, before);
            return false;
        }
        self.relayout();
        self.focus_page();
        true
    }

    /// Removes a tab that was successfully moved/detached to another window
    /// without pushing it to the closed-tabs history or wiping the shared
    /// InPrivate profile. A window left with no tab closes (the main window
    /// too, through the normal close: it writes `session.json` with no tab,
    /// and the next start takes the tabs of the window that holds them,
    /// `adopt_saved_window`).
    fn take_transferred(&mut self, id: u64) {
        // The tab that is held (a script or a key moved it) lets go of the hand first.
        if self.drag == Some(id) {
            self.abort_drag("its tab moved to another window", false);
        }
        self.fullscreen_tab_leaves(id);
        self.stop_native_video(id);
        self.forget_thumb(id);
        self.scrolls.forget(id);
        self.curtain.closed(id);
        self.notify_tab_closed(id);
        let heir = self.unpair_closing(id);
        self.opening_closed(id);
        if let Some(tab) = self.tabs.take(id)
            && let Live::Ready(web) = tab.live
        {
            web.close();
        }
        if let Some(partner) = heir {
            self.tabs.select(partner);
        }
        // The file of tabs goes to the writer thread now, not at the next tick
        // of `TIMER_SAVE`: the other window has the tab on disk already, and a
        // window that dies before its own tick would give the tab twice at the
        // next start. `session_dirty` stays set, so the tick writes the file
        // again with the window as it is when the drag is over (a window that
        // followed its tab has moved). A window with no file (`drop_slot`)
        // queues nothing.
        let _ = self.queue_session();
        if self.tabs.count() == 0 {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            return;
        }
        self.relayout();
        self.focus_page();
        self.session_dirty = true;
    }

    /// Moves a tab to a window of its own (the menu and the shortcut), as a
    /// torn tab goes: the window opens and says when it is up, the tab is sent
    /// to it, and this window lets it go only when the new one has it
    /// (`tear_ui`). The only tab of a window stays: it would be the same window
    /// again, in both roles. A tab goes to another window only by docking onto
    /// its strip (`dock_ui`) or in a window of its own, never by a release over
    /// its page. A tab that may not cross stays too.
    fn detach_tab(&mut self, id: u64) {
        if self.tabs.count() <= 1 || self.split.tear.waiting_for_window() {
            return;
        }
        let Some(transfer) = self.tab_transfer(id) else { return };
        if !crate::window_launch::may_cross(&transfer) {
            return;
        }
        // There is no pick-up for this tab, so its scroll is asked for now: the
        // new window takes a moment to come up, and the answer is here by then.
        if self.tear_open_window(id, None, crate::window_launch::Torn::default(), None, None) {
            self.tear_ask_scroll(id);
        }
    }

    fn with_active_web(&mut self, f: impl FnOnce(&mut WebTab)) {
        if let Some(id) = self.tabs.active
            && let Some(tab) = self.tabs.get_mut(id)
            && let Live::Ready(web) = &mut tab.live
        {
            f(web);
        }
    }

    // ---------- mouse ----------

    /// Reloads the active tab, also recovering views that went asleep or
    /// stuck suspended. A failed COM call or a repeated hard reload
    /// recreates the view cleanly. A reload never hides the view: for that
    /// instant the window behind it showed, with an old picture of the tab
    /// that was there before.
    fn reload_active(&mut self, hard: bool) {
        let Some(id) = self.tabs.active else { return };
        let now = Instant::now();
        let repeated = self
            .last_reload
            .is_some_and(|(last_id, at)| last_id == id && now.saturating_duration_since(at) < Duration::from_secs(3));
        self.last_reload = Some((id, now));
        let bounds = self
            .shown_panes()
            .into_iter()
            .find(|(pane_id, _)| *pane_id == id)
            .map_or_else(|| self.layout.content.win(), |(_, r)| r);
        match self.tabs.get_mut(id).map(|t| &mut t.live) {
            Some(Live::Asleep) => {
                self.show_active();
            }
            Some(Live::Ready(web)) => {
                if hard && repeated {
                    self.discard(id);
                    self.show_active();
                    return;
                }
                let ok = if hard { web.hard_reload(bounds) } else { web.reload(bounds) };
                if !ok {
                    self.discard(id);
                    self.show_active();
                }
            }
            _ => {}
        }
    }

    /// Rebinds compositor surfaces of visible tabs after a GPU process exit so
    /// pages do not stay blank white.
    pub(super) fn nudge_visible_views(&mut self) {
        for (id, bounds) in self.shown_panes() {
            if let Some(Live::Ready(web)) = self.tabs.get_mut(id).map(|t| &mut t.live) {
                web.nudge_surface(bounds);
            }
        }
    }

    fn set_hover(&mut self, hover: Option<Hit>) {
        if self.hover != hover {
            self.hover = hover;
            self.card_follow_hover();
            // A click on a sleeping tab is likely next: its view gets made meanwhile.
            let mut pre_resume = None;
            if let Some(Hit::Tab(id)) = hover
                && let Some(tab) = self.tabs.get(id)
            {
                match &tab.live {
                    Live::Asleep if !tab.private => self.warm_up(),
                    Live::Ready(web) if !web.is_shown() && (web.suspended || web.lowered) => {
                        pre_resume = Some(id);
                    }
                    _ => {}
                }
            }
            self.schedule_pre_resume(pre_resume);
            self.tip_follow_hover();
            self.invalidate_hover_area();
        }
    }

    /// A modal loop (a popup menu) took the mouse, and no move or leave
    /// came here meanwhile: the hover is set again from where the pointer
    /// is, and the leave is tracked anew.
    pub(super) fn rehover(&mut self) {
        let mut point = POINT::default();
        let inside = unsafe {
            GetCursorPos(&mut point).is_ok()
                && windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut point).as_bool()
        };
        self.tracking_mouse = false;
        let hover = if inside { self.layout.hit(point.x, point.y) } else { None };
        self.set_hover(hover);
    }

    /// Everything a hover can light up lives in the strip, the caption row
    /// and the window's buttons: only those repaint, never the page area.
    fn invalidate_hover_area(&self) {
        let l = &self.layout;
        let [close, min, max] = l.frame.buttons;
        let [back, forward, reload] = l.nav;
        let areas = [l.strip, l.frame.caption, l.settings, min, max, close, back, forward, reload];
        if areas.iter().all(|r| r.width() == 0) {
            self.invalidate();
            return;
        }
        for r in areas.iter().filter(|r| r.width() > 0) {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), Some(&r.win()), false);
            }
        }
    }

    fn mouse_move(&mut self, x: i32, y: i32, left_down: bool) {
        if !self.tracking_mouse {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
            self.tracking_mouse = true;
        }
        if self.locked() {
            self.lock_mouse_move(x, y);
            return;
        }
        if self.video_mouse_move(x, left_down) {
            return;
        }
        if self.divider_drag(x) {
            return;
        }
        if self.group_mouse_move(x, y) || self.bookmark_mouse_move(x, y) {
            self.set_hover(self.layout.hit(x, y));
            return;
        }
        if let Some(dragged) = self.drag {
            // The release can go to a menu or another window and never reach
            // this one: a drag with no mouse button or no capture is over.
            if self.drag_orphaned(left_down) {
                self.abort_drag("the button or the capture is gone", true);
            } else {
                self.drag_tab(dragged, x, y);
            }
        }
        self.set_hover(self.layout.hit(x, y));
    }

    fn mouse_down(&mut self, x: i32, y: i32) {
        if self.locked() {
            self.lock_mouse_down(x, y);
            return;
        }
        self.hide_card();
        self.hide_tip();
        if self.video_mouse_down(x, y) {
            return;
        }
        if self.divider_mouse_down(x, y) {
            return;
        }
        match self.layout.hit(x, y) {
            Some(Hit::Tab(id)) => {
                self.split.drag_origin = self.tabs.active;
                self.close_omnibar();
                self.select(id);
                self.drag = Some(id);
                let grip = self.layout.items.iter().find(|i| i.id == id).map_or(0.0, |i| {
                    if self.layout.vertical { (y - i.rect.top) as f32 } else { (x - i.rect.left) as f32 }
                });
                self.split.press = Some((x, y, grip));
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            Some(Hit::Close(id)) => self.close_tab(id),
            Some(Hit::Address) => {
                // Not through `close_omnibar`: that hands the keyboard to the
                // page, and the page taking it back after the field did kept
                // the field from typing for a moment.
                self.end_omnibar_mode();
                self.open_omnibar(Mode::Address);
            }
            Some(Hit::SiteInfo) => {
                self.close_omnibar();
                self.motion.press(tabbar::HoverKey::SiteInfo);
                self.site_menu();
            }
            Some(Hit::Group(group)) => self.group_mouse_down(group, x, y),
            Some(Hit::SpaceMark) => self.space_mouse_down(x, y),
            Some(Hit::Profile) => {
                self.close_omnibar();
                self.profile_mouse_down(x, y);
            }
            Some(Hit::NewTab) => {
                self.motion.press(tabbar::HoverKey::NewTab);
                self.open_omnibar(Mode::NewTab);
            }
            Some(Hit::Extensions) => {
                self.motion.press(tabbar::HoverKey::Extensions);
                self.invalidate();
                self.close_omnibar();
                self.extensions_menu();
            }
            Some(Hit::Settings) => {
                self.motion.press(tabbar::HoverKey::Settings);
                self.invalidate();
                self.close_omnibar();
                self.open_settings();
            }
            Some(Hit::Sound) => {
                self.motion.press(tabbar::HoverKey::Sound);
                self.close_omnibar();
                self.open_sound_popup();
            }
            Some(Hit::Music) => {
                self.motion.press(tabbar::HoverKey::Music);
                self.close_omnibar();
                self.open_music_popup();
            }
            Some(Hit::Shield) => {
                self.motion.press(tabbar::HoverKey::Shield);
                self.close_omnibar();
                self.open_shield_popup();
            }
            Some(Hit::MediaDl) => {
                self.motion.press(tabbar::HoverKey::MediaDl);
                self.close_omnibar();
                self.open_media_dl_popup();
            }
            Some(Hit::Zoom) => {
                self.close_omnibar();
                self.reset_zoom();
            }
            Some(Hit::Update) => {
                self.motion.press(tabbar::HoverKey::Update);
                self.close_omnibar();
                self.restart_to_update();
            }
            Some(Hit::PinnedExtension(nth)) => {
                self.close_omnibar();
                self.open_pinned_extension(nth);
            }
            Some(Hit::Window(button)) => self.press_window_button(button),
            Some(Hit::Nav(button)) => self.nav_mouse_down(button),
            Some(Hit::Bookmark(index)) => self.bookmark_mouse_down(index, x, y),
            Some(Hit::BookmarksMore) => self.bookmarks_more_menu(),
            None => {
                if self.mode.is_some() {
                    self.close_omnibar();
                }
            }
        }
    }

    fn context_menu(&mut self, x: i32, y: i32) {
        // A second button while a tab is held does nothing: a menu would take the
        // mouse, and the release of the tab would go to it.
        if self.locked() || self.drag.is_some() {
            return;
        }
        if let Some(Hit::Nav(button)) = self.layout.hit(x, y) {
            self.ask_history(button);
            return;
        }
        if let Some(Hit::Group(group)) = self.layout.hit(x, y) {
            self.group_menu(x, y, group);
            return;
        }
        if let Some(Hit::SpaceMark) = self.layout.hit(x, y) {
            self.space_menu(x, y, self.tabs.space);
            return;
        }
        if let Some(Hit::Sound) = self.layout.hit(x, y) {
            self.sound_menu(x, y);
            return;
        }
        if let Some(Hit::Profile) = self.layout.hit(x, y) {
            self.profile_menu(x, y);
            return;
        }
        if let Some(Hit::Bookmark(index)) = self.layout.hit(x, y) {
            self.bookmark_menu(x, y, index);
            return;
        }
        let Some(Hit::Tab(id) | Hit::Close(id)) = self.layout.hit(x, y) else {
            if self.layout.strip.contains(x, y) && self.layout.hit(x, y).is_none() {
                self.layout_menu(x, y);
            }
            return;
        };
        let Some(tab) = self.tabs.get(id) else { return };
        let pinned = tab.pinned;
        let awake = self.keeps_awake(&tab.url);
        let site = if tab.private { "" } else { shield::site_key(&tab.url) };
        let shielded = (!site.is_empty()).then(|| !self.settings.shield_disabled.contains(site));
        // Offered in private tabs too: there the choice is not saved.
        let popups = crate::curtain::host_of(&tab.url).map(|_| self.popups_allowed_for(&tab.url, tab.private));
        let paired = self.split.splits.partner(id).is_some();
        let can_split = self.settings.split_view && !paired && self.tabs.active.is_some_and(|a| a != id);
        let mut menu = Menu::new();
        menu.item(MENU_PIN, if pinned { "Unpin tab" } else { "Pin tab" });
        menu.item(MENU_DUPLICATE, &self.with_chord("Duplicate tab", Command::DuplicateTab));
        let may_leave = self.tab_transfer(id).is_some_and(|tab| crate::window_launch::may_cross(&tab));
        menu.item(MENU_DETACH, &self.with_chord("Move to new window", Command::DetachTab))
            .enabled(self.tabs.count() > 1 && may_leave);
        menu.check(MENU_MUTE, "Mute tab", tab.muted);
        menu.check(MENU_KEEP_AWAKE, "Keep site awake (uses more memory)", awake);
        if let Some(on) = shielded {
            menu.check(MENU_SHIELD, "Block ads on this site", on);
        }
        if let Some(on) = popups {
            menu.check(MENU_POPUPS, "Allow pop-ups on this site", on);
        }
        if paired {
            menu.item(MENU_UNSPLIT, "Close split view");
        } else if can_split {
            menu.item(MENU_SPLIT, "Open next to the current page");
        }
        self.append_group_items(&mut menu, id);
        self.append_space_items(&mut menu, id);
        menu.separator();
        menu.item(MENU_TAB_LAYOUT, &self.with_chord(frame_ui::layout_label(self.vertical), Command::ToggleTabLayout));
        if self.vertical {
            menu.item(
                MENU_COMPACT,
                &self.with_chord(frame_ui::compact_label(self.compact), Command::ToggleCompactTabs),
            );
        }
        menu.separator();
        menu.item(MENU_CLOSE, "Close tab");
        menu.item(MENU_CLOSE_OTHERS, "Close other tabs");
        let chosen = self.show_menu(menu, x, y);
        if chosen == MENU_TAB_LAYOUT {
            self.run(Command::ToggleTabLayout);
            return;
        }
        if chosen == MENU_COMPACT {
            self.run(Command::ToggleCompactTabs);
            return;
        }
        if self.group_menu_choice(id, chosen) || self.space_menu_choice(id, chosen) {
            return;
        }
        if chosen != 0
            && self.tabs.active != Some(id)
            && chosen != MENU_CLOSE
            && chosen != MENU_SPLIT
            && chosen != MENU_DETACH
        {
            self.select(id);
        }
        match chosen {
            MENU_SPLIT => self.split_with(id),
            MENU_UNSPLIT => self.unsplit(id),
            MENU_DETACH => self.detach_tab(id),
            MENU_PIN => {
                self.toggle_pin_with_pair(id);
                self.session_dirty = true;
                self.relayout_soft();
            }
            MENU_DUPLICATE => self.run(Command::DuplicateTab),
            MENU_MUTE => self.toggle_mute(id),
            MENU_KEEP_AWAKE => self.run(Command::KeepAwake),
            MENU_SHIELD => self.run(Command::ToggleShield),
            MENU_POPUPS => self.run(Command::TogglePopups),
            MENU_CLOSE => self.close_tab(id),
            MENU_CLOSE_OTHERS => {
                let others: Vec<u64> =
                    self.tabs.tabs.iter().filter(|t| t.id != id && !t.pinned).map(|t| t.id).collect();
                self.close_tabs(&others);
            }
            _ => {}
        }
    }

    /// Shows `menu` with its corner at (x, y) of the window. Returns the id
    /// of the item selected, or 0.
    fn show_menu(&mut self, menu: Menu, x: i32, y: i32) -> usize {
        let mut point = POINT { x, y };
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut point);
        }
        self.show_menu_at(menu, Anchor::point(point.x, point.y))
    }

    /// Shows `menu` at `at` (screen pixels). Returns the id of the item
    /// selected, or 0.
    fn show_menu_at(&mut self, menu: Menu, at: Anchor) -> usize {
        // The menu lets go of the mouse: never while a tab is pressed or held.
        if self.drag.is_some() {
            return 0;
        }
        self.hide_tip();
        self.hide_card();
        // Its time is the person reading the menu.
        self.save_before_modal();
        crate::menu::track(self.hwnd, menu, at)
    }

    /// `label` with the keys of `command` after it, when it has keys.
    fn with_chord(&self, label: &str, command: Command) -> String {
        let chord = self.chord_hint(command);
        if chord.is_empty() { label.to_string() } else { format!("{label}	{chord}") }
    }

    // ---------- the single field ----------

    /// The column of the focused page the field may float in (screen px).
    /// The site info menu, under the icon of the address pill: what the
    /// live page's site may do, and its data.
    fn site_menu(&mut self) {
        let Some(icon) = self.layout.site_info() else { return };
        let Some(tab) = self.tabs.active_tab() else { return };
        let (id, url, private, muted) = (tab.id, tab.url.clone(), tab.private, tab.muted);
        let host = omnibox::display_host(&url).to_string();
        if host.is_empty() {
            return;
        }
        let secure = omnibox::is_secure(&url, &self.cert_hosts);
        let origin = crate::notifications::origin_of(&url);
        let site = if private { "" } else { shield::site_key(&url) };
        let mut menu = Menu::new();
        menu.note(&host);
        menu.note(if secure { "Connection is secure" } else { "Connection is not secure" });
        menu.separator();
        if let Some(origin) = origin.as_deref().filter(|_| !private) {
            let decided = self.notify_decision(origin, false);
            let mut notify = Menu::new();
            notify.check(MENU_NOTIFY_ALLOW, "Allow", decided == Some(true));
            notify.check(MENU_NOTIFY_BLOCK, "Block", decided == Some(false));
            notify.check(MENU_NOTIFY_ASK, "Ask", decided.is_none());
            menu.submenu("Notifications", notify);
        }
        if !site.is_empty() {
            menu.check(MENU_SHIELD, "Block ads and trackers", !self.settings.shield_disabled.contains(site));
        }
        menu.check(MENU_POPUPS, "Allow pop-ups", self.popups_allowed_for(&url, private));
        if !private {
            menu.check(MENU_KEEP_AWAKE, "Keep site awake (uses more memory)", self.keeps_awake(&url));
        }
        menu.check(MENU_MUTE, "Mute tab", muted);
        if origin.is_some() {
            menu.separator();
            menu.item(MENU_CLEAR_SITE, "Delete cookies and site data");
        }
        let chosen = self.show_menu(menu, icon.left, icon.bottom + (4.0 * self.scale).round() as i32);
        let notify = |app: &mut Self, allowed| {
            if let Some(origin) = &origin {
                app.notify_set(origin, allowed);
            }
        };
        match chosen {
            MENU_NOTIFY_ALLOW => notify(self, Some(true)),
            MENU_NOTIFY_BLOCK => notify(self, Some(false)),
            MENU_NOTIFY_ASK => notify(self, None),
            MENU_SHIELD => self.run(Command::ToggleShield),
            MENU_POPUPS => self.run(Command::TogglePopups),
            MENU_KEEP_AWAKE => self.run(Command::KeepAwake),
            MENU_MUTE => self.toggle_mute(id),
            MENU_CLEAR_SITE => {
                if let (Some(origin), Some(Live::Ready(web))) = (&origin, self.tabs.get(id).map(|t| &t.live)) {
                    web.clear_site_data(origin);
                }
            }
            _ => {}
        }
        self.invalidate();
    }

    /// Turns the sound of a tab off, or on again.
    fn toggle_mute(&mut self, id: u64) {
        let Some(tab) = self.tabs.get_mut(id) else { return };
        tab.muted = !tab.muted;
        let muted = tab.muted || self.sound.muted;
        if let Live::Ready(web) = &tab.live {
            web.set_muted(muted);
        }
        self.invalidate();
    }

    fn omnibar_frame(&self) -> crate::omnibar::Frame {
        let content = self.focused_pane();
        let px = |v: f32| (v * self.scale).round() as i32;
        let mut width = px(640.0).min(content.width() - px(32.0)).max(px(240.0));
        let mut left = content.left + (content.width() - width) / 2;
        let gap = px(crate::omnibar::EDGE_GAP);
        let mut top = POINT { x: left, y: content.top + gap };
        // A top strip's toolbar: the field is the address pill itself.
        let pill = self.pill_field();
        if let Some(address) = pill {
            width = address.width().max(px(240.0));
            left = address.left;
            top = POINT { x: left, y: address.top };
        }
        let mut bottom = POINT { x: left, y: content.bottom - gap };
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut top);
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut bottom);
        }
        crate::omnibar::Frame { left: top.x, top: top.y, width, bottom: bottom.y, field: pill.map(|a| a.height()) }
    }

    /// The toolbar's address pill, when the field of the mode open now is
    /// typed in it: an address, or a new tab's.
    fn pill_field(&self) -> Option<tabbar::Rect> {
        let typed_there = matches!(self.mode, Some(Mode::Address | Mode::NewTab | Mode::NewPrivateTab));
        self.layout.address.filter(|_| self.layout.toolbar && typed_there)
    }

    pub(super) fn place_omnibar(&self) {
        self.place_vault_bar();
        if self.mode.is_some() && !frame_ui::field_away() {
            self.omnibar.place(self.omnibar_frame());
        }
    }

    fn open_omnibar(&mut self, mode: Mode) {
        if self.locked() {
            return;
        }
        self.autofill_close();
        self.hide_card();
        self.forget_group_target();
        if self.mode == Some(Mode::Find) {
            self.with_active_web(|w| w.find_stop());
        }
        let (cue, text, select_all) = match mode {
            Mode::Address => {
                ("Search or enter address", self.tabs.active_tab().map(|t| t.url.clone()).unwrap_or_default(), true)
            }
            Mode::NewTab => ("New tab: search or enter address", String::new(), false),
            Mode::NewPrivateTab => ("New private tab: search or enter address", String::new(), false),
            Mode::Switch => ("Switch to tab", String::new(), false),
            Mode::Find => ("Find in page", String::new(), false),
            Mode::Panel(kind) => (kind.cue(), String::new(), false),
            Mode::Split => {
                ("Split view: search, address or open tab (empty Enter: the same page)", String::new(), false)
            }
            Mode::RenameGroup(group) => {
                let (cue, name) = self.group_cue(group);
                (cue, name, true)
            }
            Mode::RenameSpace(space) => {
                let (cue, name) = self.space_cue(space);
                (cue, name, true)
            }
            Mode::RenameBookmark => {
                let (cue, name) = self.bookmark_rename_cue();
                (cue, name, true)
            }
        };
        self.mode = Some(mode);
        // With no engine and no tab (the window just opened, empty), the
        // first keystroke starts it instead: a window left open untouched
        // never loads it at all.
        let engine_in_use = self.env.is_some() || self.tabs.count() > 0;
        if matches!(mode, Mode::NewTab | Mode::Split) && engine_in_use {
            self.warm_up();
        }
        self.load_panel_data(mode);
        self.rows.clear();
        self.typed_len = text.encode_utf16().count();
        let frame = self.omnibar_frame();
        match mode {
            Mode::Panel(_) => self.omnibar.set_list_mode(panel_ui::PANEL_VISIBLE_ROWS, true),
            _ => self.omnibar.set_list_mode(usize::MAX, false),
        }
        let position = if self.pill_field().is_some() {
            crate::settings::FieldPosition::Top
        } else {
            crate::omnibar::position_for(self.settings.field_position, mode == Mode::Find)
        };
        // A list that shows at once opens with its rows: the field is
        // placed, shaped and drawn once, not empty and then again.
        let rows = match mode {
            Mode::Switch | Mode::Panel(_) | Mode::Split => self.rows_for(mode, &text, false).unwrap_or_default(),
            _ => Vec::new(),
        };
        let labels: Vec<String> = rows.iter().map(|(label, _)| label.clone()).collect();
        self.rows = rows.into_iter().map(|(_, row)| row).collect();
        self.omnibar.open(frame, position, cue, &text, select_all, &labels);
        self.invalidate();
    }

    fn close_omnibar(&mut self) {
        self.end_omnibar_mode();
        self.omnibar.close();
        self.focus_page();
    }

    /// Ends the open mode, leaving the field and the keyboard where they are.
    fn end_omnibar_mode(&mut self) {
        self.forget_group_target();
        if self.mode.take() == Some(Mode::Find) {
            self.with_active_web(|w| w.find_stop());
        }
        self.panels.release();
    }

    fn on_omnibar(&mut self, signal: Signal) {
        let Some(mode) = self.mode else { return };
        match signal {
            Signal::Cancel => self.close_omnibar(),
            Signal::Changed => {
                let text_len = self.omnibar.text().encode_utf16().count();
                let typing_forward = text_len > self.typed_len;
                self.typed_len = text_len;
                match mode {
                    Mode::Find => {
                        let term = self.omnibar.text();
                        let env = self.env.clone();
                        let id = self.tabs.active;
                        if let (Some(env), Some(id)) = (env, id) {
                            self.with_active_web(|w| {
                                w.find_start(id, &env, &term);
                            });
                        }
                        if term.is_empty() {
                            self.set_rows(Vec::new());
                        }
                    }
                    _ => {
                        if matches!(mode, Mode::NewTab | Mode::Split) {
                            // Still typing: keep the spare view for the Enter.
                            self.warm_up();
                        }
                        self.refresh_rows(typing_forward)
                    }
                }
            }
            Signal::Submit { row, shift } => self.submit(mode, row, shift),
            Signal::Delete { row } => {
                if let Mode::Panel(kind) = mode {
                    self.panel_delete(kind, row);
                } else if matches!(mode, Mode::Address | Mode::NewTab | Mode::NewPrivateTab)
                    && let Some(Row::Go(url)) = self.rows.get(row).cloned()
                    && self.history.remove(&url)
                {
                    self.save(true);
                    self.refresh_rows(false);
                }
            }
        }
    }

    fn set_rows(&mut self, rows: Vec<(String, Row)>) {
        let _doing = crate::diag::doing(&"field:rows", rows.len() as u64);
        let labels: Vec<String> = rows.iter().map(|(label, _)| label.clone()).collect();
        self.rows = rows.into_iter().map(|(_, row)| row).collect();
        {
            let _doing = crate::diag::doing(&"field:list", 0);
            self.omnibar.set_rows(&labels);
        }
        let _doing = crate::diag::doing(&"field:place", 0);
        self.omnibar.place(self.omnibar_frame());
    }

    fn refresh_rows(&mut self, typing_forward: bool) {
        let Some(mode) = self.mode else { return };
        let text = self.omnibar.text();
        if let Some(rows) = self.rows_for(mode, &text, typing_forward) {
            self.set_rows(rows);
        }
    }

    /// The rows of the field in `mode` for `text`; None for a mode without a list.
    fn rows_for(&mut self, mode: Mode, text: &str, typing_forward: bool) -> Option<Vec<(String, Row)>> {
        let rows = match mode {
            // Every space's tabs, the active space's first; another space's
            // row says which space it is in.
            Mode::Switch => self
                .tabs
                .all()
                .filter(|t| fuzzy_match(text, t.label()) || fuzzy_match(text, &t.url))
                .take(12)
                .map(|t| {
                    let host = omnibox::display_host(&t.url);
                    let label = match self.tabs.space_by_id(t.space).filter(|s| s.id != self.tabs.space) {
                        Some(space) => format!("{}    {host} Â· {}", t.label(), space.name),
                        None => format!("{}    {host}", t.label()),
                    };
                    (label, Row::Switch(t.id))
                })
                .collect(),
            Mode::Address | Mode::NewTab | Mode::NewPrivateTab => {
                let (start, end) = self.omnibar.selection();
                let caret_at_end = start == end && end == text.encode_utf16().count();
                let _doing = crate::diag::doing(&"field:history", 0);
                if typing_forward
                    && caret_at_end
                    && let Some(completion) = self.history.inline_completion(text)
                {
                    self.omnibar.complete_inline(text, &completion);
                }
                let history: Vec<_> = self
                    .history
                    .suggest(text, 8, unix_now())
                    .into_iter()
                    .map(|e| {
                        let address = omnibox::display_address(&e.url);
                        let title = if e.title.is_empty() { address.as_str() } else { &e.title };
                        (format!("{title}    {address}"), Row::Go(e.url.clone()))
                    })
                    .collect();
                let has_history = !history.is_empty();
                let mut rows = self.with_bookmark_suggestions(text, history);
                if let Some(row) = self.extension_row(text) {
                    rows.insert(0, row);
                }
                if has_history {
                    rows.push(("Clear all search history".to_string(), Row::ClearHistory));
                }
                rows
            }
            Mode::Panel(kind) => {
                let _doing = crate::diag::doing(&"field:panel", 0);
                self.panel_rows(kind, text)
            }
            Mode::Split => self.split_rows(text),
            Mode::Find | Mode::RenameGroup(_) | Mode::RenameSpace(_) | Mode::RenameBookmark => return None,
        };
        Some(rows)
    }

    fn show_find_status(&mut self) {
        let status = self.tabs.active_tab().and_then(|t| match &t.live {
            Live::Ready(web) => web.find_status(),
            _ => None,
        });
        let label = match status {
            Some((_, 0)) | None => "No matches".to_string(),
            Some((index, count)) => format!("{} of {count}    Enter: next Â· Shift+Enter: previous", index.max(1)),
        };
        self.set_rows(vec![(label, Row::Info)]);
    }

    fn submit(&mut self, mode: Mode, row: Option<usize>, shift: bool) {
        let chosen = row.and_then(|r| self.rows.get(r)).cloned();
        if let Mode::Panel(kind) = mode {
            self.panel_submit(kind, row, shift);
            return;
        }
        if mode == Mode::Split {
            self.split_submit(row);
            return;
        }
        if let Mode::RenameGroup(group) = mode {
            self.rename_submit(group);
            return;
        }
        if let Mode::RenameSpace(space) = mode {
            self.space_rename_submit(space);
            return;
        }
        if mode == Mode::RenameBookmark {
            self.bookmark_rename_submit();
            return;
        }
        if mode != Mode::Find {
            self.page_typed();
        }
        match (mode, chosen) {
            (Mode::Find, _) => {
                let id = self.tabs.active;
                if let Some(id) = id {
                    self.with_active_web(|w| w.find_step(id, !shift));
                }
            }
            (_, Some(Row::Switch(id))) => {
                self.close_omnibar();
                self.select_anywhere(id);
            }
            (Mode::Switch, _) => {
                if let Some(Row::Switch(id)) = self.rows.first().cloned() {
                    self.close_omnibar();
                    self.select_anywhere(id);
                }
            }
            (_, Some(Row::Go(url))) => self.go(mode, &url),
            (_, Some(Row::InstallExtension(id))) => {
                self.close_omnibar();
                self.install_from_store(&id, None);
            }
            (_, Some(Row::ClearHistory)) => {
                self.history.clear();
                self.save(true);
                self.refresh_rows(false);
            }
            (_, Some(Row::Info | Row::Panel(_))) => {}
            (_, None) => {
                if let Some(url) = omnibox::resolve(&self.omnibar.text(), &self.settings.search_url) {
                    self.go(mode, &url);
                }
            }
        }
    }

    fn go(&mut self, mode: Mode, url: &str) {
        let group = self.take_group_target();
        self.close_omnibar();
        if let (Mode::NewTab, Some(group)) = (mode, group) {
            self.open_tab_in_group(url, group);
        } else if mode == Mode::NewTab {
            // A new tab goes last, as in Chrome; a link opens next to its page.
            self.open_tab(url, None);
        } else if mode == Mode::NewPrivateTab {
            self.open_private_tab(url, None);
        } else {
            self.navigate_active(url);
        }
    }

    // ---------- persistence ----------

    fn save_settings(&self) {
        storage::write_json_later(storage::data_dir().join("settings.json"), self.settings.clone());
    }

    /// The session on every tick it changed; the history, megabytes of it,
    /// at most every `HISTORY_SAVE_EVERY`. Both are written off this thread.
    fn save(&mut self, force: bool) {
        let dir = storage::data_dir();
        if self.session_dirty || force {
            self.queue_session();
            self.session_dirty = false;
        }
        let due = self.history_saved.elapsed() >= HISTORY_SAVE_EVERY;
        if self.history.dirty && (due || force) {
            // Merged with what is on disk: another window of this profile
            // writes the same file (`history::merge`).
            let path = dir.join("history.json");
            let ours = self.history.snapshot();
            let read = path.clone();
            storage::write_later(path, move || {
                // A file that exists but cannot be read is left as it is:
                // this window's entries alone would replace it. The next
                // write carries them all again (`ours` is the whole list).
                let disk = storage::try_read_json::<Vec<Entry>>(&read).ok()?;
                serde_json::to_vec(&crate::history::merge(disk, &ours)).ok()
            });
            self.history.dirty = false;
            self.history_saved = Instant::now();
        }
    }

    /// Queues this window's file of tabs: `session.json` for the main window,
    /// the slot for a secondary one. Returns the file and the bytes queued;
    /// none when this window writes no file (its slot was dropped).
    fn queue_session(&self) -> Option<(std::path::PathBuf, Vec<u8>)> {
        let path = match self.slot {
            None => storage::data_dir().join("session.json"),
            Some(_) if self.drop_slot => return None,
            Some(slot) => crate::window_launch::slot_path(slot),
        };
        let bytes = serde_json::to_vec(&self.session()).ok()?;
        let queued = bytes.clone();
        let file = path.clone();
        storage::write_later(path.clone(), move || {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            Some(queued)
        });
        Some((path, bytes))
    }

    /// The file of tabs is on disk before this returns, or `limit` went by.
    /// For a window that took a tab from another one: the source may close
    /// the moment it hears the answer, and until the file is written the tab
    /// lives only in this window's memory. Returns why it could not be
    /// confirmed; the caller still has the tab, and traces the reason.
    fn save_session_flushed(&mut self, limit: Duration) -> Result<(), String> {
        let Some((path, bytes)) = self.queue_session() else { return Err("this window writes no file".to_string()) };
        self.session_dirty = false;
        if !storage::flush_writes(limit) {
            return Err(format!("the write did not finish in {} ms", limit.as_millis()));
        }
        // The writer thread logs a failed write and goes on: read the file to know.
        match std::fs::read(&path) {
            Ok(on_disk) if on_disk == bytes => Ok(()),
            Ok(_) => Err("the file on disk is not the one queued (the write failed or the file is held)".to_string()),
            Err(error) => Err(format!("cannot read the file back: {error}")),
        }
    }

    /// The visits another window of this profile saved, taken in when this
    /// one comes to the front.
    fn adopt_saved_history(&mut self) {
        if self.history_saved.elapsed() < Duration::from_secs(2) {
            // Our own write may not be on disk yet.
            return;
        }
        let disk = storage::read_json::<Vec<Entry>>(&storage::data_dir().join("history.json"));
        self.history.absorb(disk);
    }

    /// Before a modal loop (a menu, a dialog): the session goes to disk now.
    /// Windows can end the session while the loop runs, and the app, busy
    /// inside it, can then write nothing new.
    fn save_before_modal(&mut self) {
        self.save(false);
    }

    fn session(&self) -> Session {
        let mut placement =
            WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe {
            let _ = GetWindowPlacement(self.hwnd, &mut placement);
        }
        // In full screen, the place the window goes back to.
        if let Some(normal) = self.fullscreen.normal_placement() {
            placement = normal;
        }
        if let Some(place) = self.saved_place() {
            placement.rcNormalPosition = place;
        }
        let r = placement.rcNormalPosition;
        let (tabs, active) = private_tabs::saved_tabs(&self.tabs);
        let (spaces, active_space) = private_tabs::saved_spaces(&self.tabs);
        Session {
            tabs,
            active,
            vertical_tabs: self.vertical,
            sidebar_collapsed: self.collapsed,
            sidebar_compact: self.compact,
            window: Some([r.left, r.top, r.right, r.bottom]),
            maximized: placement.showCmd == SW_SHOWMAXIMIZED.0 as u32,
            splits: self.saved_splits(),
            groups: private_tabs::saved_groups(&self.tabs),
            spaces,
            active_space,
            recent: private_tabs::recent_tabs(&self.tabs, preload_ui::RECENT),
        }
    }

    fn shutdown(&mut self) {
        self.dock.close();
        // A tab that is held is let go before the session is written: the strip
        // as it was, and a window that followed its tab or hid for a guest at
        // the place it had.
        self.abort_drag("the window closes", false);
        self.notify_shutdown();
        // A tab on its way to a new window stays here, and that window is told.
        self.tear_shutdown();
        self.drop_launch_look_file();
        if let Some(slot) = self.slot {
            let profile = crate::profile_launch::current();
            if self.drop_slot {
                // No tab for this window, or it gave its tab back: no file.
                let path = crate::window_launch::slot_path(slot);
                storage::write_later(path.clone(), move || {
                    let _ = std::fs::remove_file(&path);
                    None
                });
            } else if crate::updater::restart_requested() {
                crate::updater::set_restart_args(crate::window_launch::restore_args(profile, slot));
            } else if crate::profile_launch::other_window(profile, self.hwnd) {
                // Closed while another window stays: its tabs close with it.
                self.drop_slot = true;
                let path = crate::window_launch::slot_path(slot);
                storage::write_later(path.clone(), move || {
                    let _ = std::fs::remove_file(&path);
                    None
                });
            }
        }
        self.save(true);
        self.video_shutdown();
        self.music_shutdown();
        crate::shield_popup::close_if_open();
        self.release_spare();
        storage::flush_writes(Duration::from_secs(10));
        for tab in self.tabs.all_mut() {
            if let Live::Ready(web) = std::mem::replace(&mut tab.live, Live::Asleep) {
                web.close();
            }
        }
    }
}

/// The smallest size of the window in pixels at `dpi`: the same size in
/// DIPs at each scale. A size in pixels was half as large at 200 %.
fn min_window_size(dpi: u32) -> (i32, i32) {
    let scale = design::dpi_scale(dpi.max(96));
    let px = |dips: i32| (dips as f32 * scale).round() as i32;
    (px(MIN_WINDOW_DIPS.0), px(MIN_WINDOW_DIPS.1))
}

/// The keyboard is in a child window of the main window (`in_window`) that
/// is not on screen: a hidden view, or a window inside one.
fn keyboard_in_hidden_view(in_window: bool, visible: bool) -> bool {
    in_window && !visible
}

/// Whether the app may move the keyboard into the main window: only when
/// that window or the field over it (`windows`) is in front. `SetFocus`
/// also activates the window that gets the focus, so a page that became
/// ready while Settings or another program was in front pulled the main
/// window over it.
fn keyboard_is_ours(foreground: HWND, windows: &[HWND]) -> bool {
    !foreground.is_invalid() && windows.contains(&foreground)
}

/// When the next sleep tick comes while work is left, after one that took
/// `took`: the window is free at least three quarters of the time.
fn sleep_again_ms(took: Duration) -> u32 {
    let took = took.as_millis().min(10_000) as u32;
    SLEEP_AGAIN_MS.max(took * 3)
}

/// Whether a pass over the engine events stops here, after `spent`, and
/// leaves the rest for the next one.
fn yield_events(spent: Duration, more: bool) -> bool {
    more && spent >= EVENTS_BUDGET
}

/// Traces how long wiring a new view took (on drop, so every return counts).
struct Traced(Instant, u64);

impl Drop for Traced {
    fn drop(&mut self) {
        let (took, id) = (self.0.elapsed(), self.1);
        crate::diag::trace(|| format!("view wired tab={id} in {:.1} ms", took.as_secs_f64() * 1000.0));
    }
}

/// The tabs that have a web view right now.
fn live_webs(tabs: &TabList<WebTab>) -> impl Iterator<Item = (u64, &WebTab)> {
    tabs.all().filter_map(|t| match &t.live {
        Live::Ready(web) => Some((t.id, web)),
        _ => None,
    })
}

/// Every character of the query appears in order in the text (case-insensitive).
fn fuzzy_match(query: &str, text: &str) -> bool {
    let mut chars = text.chars().flat_map(char::to_lowercase);
    query.chars().flat_map(char::to_lowercase).filter(|c| !c.is_whitespace()).all(|q| chars.any(|c| c == q))
}

/// The commit of the system in use now, in bytes (0 when unknown).
fn system_commit_in_use() -> u64 {
    let mut status = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        if GlobalMemoryStatusEx(&mut status).is_err() {
            return 0;
        }
    }
    status.ullTotalPageFile.saturating_sub(status.ullAvailPageFile)
}

/// How low the system is on memory and on commit now (`memory::pressure`).
fn system_pressure(memory_pressure_percent: u32) -> crate::memory::Pressure {
    let mut status = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        if GlobalMemoryStatusEx(&mut status).is_err() {
            return crate::memory::Pressure::None;
        }
    }
    let commit = crate::memory::commit_percent(status.ullTotalPageFile, status.ullAvailPageFile);
    crate::memory::pressure(status.dwMemoryLoad, commit, memory_pressure_percent)
}

const CF_UNICODETEXT: u32 = 13;

fn set_clipboard(hwnd: HWND, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let target = GlobalLock(memory) as *mut u16;
            if !target.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), target, wide.len());
                let _ = GlobalUnlock(memory);
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(memory.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

fn get_clipboard(hwnd: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT).ok().and_then(|handle| {
            let memory = HGLOBAL(handle.0);
            let source = GlobalLock(memory) as *const u16;
            if source.is_null() {
                return None;
            }
            let mut len = 0;
            while *source.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(source, len));
            let _ = GlobalUnlock(memory);
            Some(text)
        });
        let _ = CloseClipboard();
        text
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/app.rs"]
#[rustfmt::skip]
mod tests;
