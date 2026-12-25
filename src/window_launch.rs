//! Secondary windows and tab transfer: detaching a tab into a clean window of
//! the same profile (`--new-window`), launching a second window without
//! duplicating `session.json`, and the message that hands a tab to a window
//! of the same profile (`WM_COPYDATA`, "NEAT").
//!
//! A torn tab (or "Move to new window") crosses to its new window by message,
//! never on the command line: a command line can be read by any process of
//! the user, and it does not say whether the window took the tab.
//!
//! | Step | From | How | Carries |
//! |---|---|---|---|
//! | spawn | source | command line | place, size, `--look`, `--torn-from`, `--tab-comes`: no address, title or flag of the tab |
//! | `NeaTearReady` | new window | posted, when it is up and can take a tab | `wParam`: its process id, `lParam`: its window |
//! | "NEAT" | source | `WM_COPYDATA`, waits `SEND_TIMEOUT_MS` at most | `TabTransfer`; `wParam`: the source's window |
//! | answer | new window | the `WM_COPYDATA` result | 1: the tab is in the window and its file of tabs is on disk; any other: not taken |
//! | `NeaTearCancel` | source | posted, on every failure | `wParam`: the source's window |
//!
//! The source lets its tab go only after the answer 1. On any failure the
//! tab stays in the source and the new window is told to go; a new window
//! that was never told anything goes by itself after `ARRIVAL_WAIT_MS`. A
//! tab can exist twice after a crash between the answer and the source's own
//! file of tabs (queued as the tab leaves, on disk about 50 ms later), never
//! zero times.

use std::{
    ffi::OsString,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};

use serde::{Deserialize, Serialize};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::DataExchange::COPYDATASTRUCT,
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, GetWindowThreadProcessId, RegisterWindowMessageW, SMTO_ABORTIFHUNG,
            SendMessageTimeoutW, WM_COPYDATA,
        },
    },
    core::w,
};

pub const ARG_NEW_WINDOW: &str = "--new-window";
pub const ARG_AT: &str = "--at";
pub const ARG_PRIVATE: &str = "--private";
pub const ARG_PINNED: &str = "--pinned";
/// A secondary window that comes back with the tabs it saved (`slot_path`).
pub const ARG_RESTORE: &str = "--restore-window";
/// The size of the new window, `w,h` in physical pixels (a torn tab: the
/// size of the proxy that was dragged).
pub const ARG_SIZE: &str = "--size";
/// The title of the first tab, shown until the page gives its own.
pub const ARG_TITLE: &str = "--title";
/// The picture of the page to show until the page paints: the bare name of a
/// file in the profile's `looks` folder (`look_name_ok`).
pub const ARG_LOOK: &str = "--look";
/// The window that tore the tab off (a handle), told when this one is up.
pub const ARG_TORN_FROM: &str = "--torn-from";
/// A tab will come by message from the window named in `ARG_TORN_FROM`: the
/// window starts with no tab, and does not open the field for a new one.
pub const ARG_TAB_COMES: &str = "--tab-comes";
/// Where the page was scrolled, `x,y` in CSS pixels. Only a window of an older
/// version writes it: a tab no longer crosses on the command line.
pub const ARG_SCROLL: &str = "--scroll";
/// The tab was muted (as `ARG_SCROLL`: read, no longer written).
pub const ARG_MUTED: &str = "--muted";

/// The smallest and the largest side of a window that the command line may
/// ask for, in physical pixels.
pub const SIZE_RANGE: std::ops::RangeInclusive<i32> = 200..=32_000;
/// The largest scroll offset that crosses a window boundary.
pub const SCROLL_MAX: i64 = 100_000_000;
/// The longest title the command line carries (it is shown only until the
/// page names itself).
const MAX_ARG_TITLE_CHARS: usize = 200;
/// Prefix and extension of the one-time picture file of a torn tab.
pub const LOOK_PREFIX: &str = "tear-";
pub const LOOK_EXT: &str = ".jpg";

/// Tags the `WM_COPYDATA` of a transferred tab ("NEAT").
const COPYDATA_TAB: usize = 0x4E45_4154;
/// Upper bound on a `WM_COPYDATA` payload from another process.
pub const MAX_TRANSFER_BYTES: usize = 64 * 1024;
/// What a tab's message leaves free for the fields that a dock adds around it
/// (the sender, the point, the picture's name): a tab that fits crosses by
/// every message.
const TRANSFER_HEADROOM: usize = 1024;
pub const MAX_TITLE_CHARS: usize = 512;
/// How long the source waits for the new window to take the tab, ms. The
/// window makes the tab and writes its file of tabs before it answers
/// (`dock::SAVE_BEFORE_ANSWER_MS` at most).
pub const SEND_TIMEOUT_MS: u32 = 2000;
/// How long after it took a tab a window still gives the tab back when the
/// old window says "keep it" (`NeaTearCancel`), ms. The old window posts that
/// word when its wait of `SEND_TIMEOUT_MS` ends, at the latest that long after
/// it sent the tab, and the new window handles it right after the tab (the
/// tab is a sent message, the word a posted one). The extra second is for a
/// window that is busy in between. A word later than this is not from that
/// wait: a stray or forged message, or a window handle that was used again.
/// It must not remove a tab that the person has used for a while.
pub const CANCEL_GRACE_MS: u64 = SEND_TIMEOUT_MS as u64 + 1000;
/// A window opened for a tab that never came goes after this long, ms: its
/// source died, or gave up and could not tell it. Longer than the source's
/// own wait for `NeaTearReady` (3 s).
pub const ARRIVAL_WAIT_MS: u32 = 8000;

/// What the command line asked for when starting a secondary window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launch {
    pub new_window: bool,
    pub at: Option<(i32, i32)>,
    pub private: bool,
    pub pinned: bool,
    pub url: Option<String>,
    /// The saved window to bring back (`ARG_RESTORE`).
    pub restore: Option<u64>,
    /// The size to open with, in physical pixels (`ARG_SIZE`); `at` is then
    /// the exact top left corner.
    pub size: Option<(i32, i32)>,
    pub title: Option<String>,
    /// The file name of the picture to show until the page paints.
    pub look: Option<String>,
    /// The window to tell when this one is up (`ARG_TORN_FROM`).
    pub torn_from: Option<isize>,
    pub scroll: Option<(i64, i64)>,
    pub muted: bool,
    /// A tab comes by message (`ARG_TAB_COMES`).
    pub tab_comes: bool,
}

/// What a torn-off tab adds to the arguments of the window it opens. The tab
/// itself is not here: it follows by message once the window is up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Torn {
    /// The size of the window in physical pixels (with `at`: the proxy's rect).
    pub size: Option<(i32, i32)>,
    pub look: Option<String>,
    pub from: Option<isize>,
    /// The window waits for a tab from `from`.
    pub tab_comes: bool,
}

/// A new secondary window's slot: the name of the file of its tabs.
pub fn new_slot() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_millis() as u64).max(1)
}

/// Where a secondary window keeps its tabs while it is open, and after it
/// closed as the last window of its profile.
pub fn slot_path(slot: u64) -> std::path::PathBuf {
    crate::storage::data_dir().join("windows").join(format!("{slot}.json"))
}

/// The saved secondary windows (`slot_path`) that no open window holds.
pub fn leftover_slots(open: &[u64]) -> Vec<u64> {
    let Ok(dir) = std::fs::read_dir(crate::storage::data_dir().join("windows")) else { return Vec::new() };
    let mut slots: Vec<u64> = dir
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json")?.parse().ok())
        .filter(|slot| !open.contains(slot))
        .collect();
    slots.sort_unstable();
    slots
}

/// A saved secondary window, as the choice of `adoption` sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedWindow {
    pub slot: u64,
    /// How many tabs its file holds.
    pub tabs: usize,
    /// When its file was written last, in milliseconds since the epoch.
    pub saved_ms: u64,
}

/// The saved window that a starting main window takes as its own, if any.
///
/// The main window is the one that writes `session.json`. When the last tab
/// of the main window moved to another window and that window closed last,
/// `session.json` holds no tab and the tabs wait in a slot file. Without this
/// choice the start would open an empty main window beside the restored one.
///
/// Only a session with no tab, that is not held (a held file may hold tabs
/// that cannot be read now: nothing is put over it), takes one. A window that
/// is open holds its slot, and a slot with no tab is not worth a window. The
/// newest file wins, and the larger slot (the later window) on a tie.
pub fn adoption(session_tabs: usize, session_held: bool, windows: &[SavedWindow], open: &[u64]) -> Option<u64> {
    if session_tabs > 0 || session_held {
        return None;
    }
    windows
        .iter()
        .filter(|w| w.tabs > 0 && !open.contains(&w.slot))
        .max_by_key(|w| (w.saved_ms, w.slot))
        .map(|w| w.slot)
}

/// A tab moved between two windows of the same profile.
///
/// The fields added after the first version carry `serde(default)`, and no
/// field is denied: a window of an older version reads a newer message and
/// ignores the scroll and the mute, and a newer one reads an older message
/// with the page at the top and not muted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabTransfer {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub pinned: bool,
    /// Where the page was scrolled, in CSS pixels.
    #[serde(default)]
    pub scroll_x: i64,
    #[serde(default)]
    pub scroll_y: i64,
    #[serde(default)]
    pub muted: bool,
}

static STARTUP: Mutex<Option<Launch>> = Mutex::new(None);

pub fn set_startup(launch: Launch) {
    if let Ok(mut slot) = STARTUP.lock() {
        *slot = Some(launch);
    }
}

pub fn take_startup() -> Launch {
    STARTUP.lock().ok().and_then(|mut slot| slot.take()).unwrap_or_default()
}

/// Parses `"x,y"` into screen coordinates within a sane range.
pub fn parse_point(text: &str) -> Option<(i32, i32)> {
    let (x, y) = text.split_once(',')?;
    let x: i32 = x.trim().parse().ok()?;
    let y: i32 = y.trim().parse().ok()?;
    const LIMIT: i32 = 64_000;
    ((-LIMIT..=LIMIT).contains(&x) && (-LIMIT..=LIMIT).contains(&y)).then_some((x, y))
}

/// Parses `"w,h"`: a window size in physical pixels within `SIZE_RANGE`.
pub fn parse_size(text: &str) -> Option<(i32, i32)> {
    let (w, h) = text.split_once(',')?;
    let w: i32 = w.trim().parse().ok()?;
    let h: i32 = h.trim().parse().ok()?;
    (SIZE_RANGE.contains(&w) && SIZE_RANGE.contains(&h)).then_some((w, h))
}

/// Parses `"x,y"`: a scroll position, never negative and within `SCROLL_MAX`.
pub fn parse_scroll_arg(text: &str) -> Option<(i64, i64)> {
    let (x, y) = text.split_once(',')?;
    let x: i64 = x.trim().parse().ok()?;
    let y: i64 = y.trim().parse().ok()?;
    ((0..=SCROLL_MAX).contains(&x) && (0..=SCROLL_MAX).contains(&y)).then_some((x, y))
}

/// The name of a picture file that this program wrote: `tear-` + 1 to 32 hex
/// digits + `.jpg`. Nothing else is a name: no folder, no `..`, no stream.
pub fn look_name_ok(name: &str) -> bool {
    let Some(digits) = name.strip_prefix(LOOK_PREFIX).and_then(|rest| rest.strip_suffix(LOOK_EXT)) else {
        return false;
    };
    (1..=32).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The title as the command line carries it: no control characters, at most
/// `MAX_ARG_TITLE_CHARS`; `None` when nothing is left.
pub fn clean_title(title: &str) -> Option<String> {
    let clean: String = title.chars().filter(|c| !c.is_control()).take(MAX_ARG_TITLE_CHARS).collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

/// A window handle from the command line: a positive number.
pub fn parse_handle(text: &str) -> Option<isize> {
    let value: i64 = text.trim().parse().ok()?;
    if value > 0 { isize::try_from(value).ok() } else { None }
}

/// `--name=value`: the value, in the one form that these options take.
fn option_value<'a>(arg: &'a str, name: &str) -> Option<&'a str> {
    arg.strip_prefix(name)?.strip_prefix('=')
}

/// Parses secondary-window flags and the optional initial URL from CLI args.
pub fn from_args<I: IntoIterator<Item = OsString>>(args: I) -> Launch {
    let args: Vec<String> = args.into_iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let mut launch = Launch::default();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == crate::profiles::ARG {
            i += 2;
            continue;
        }
        if arg == ARG_NEW_WINDOW {
            launch.new_window = true;
            i += 1;
            continue;
        }
        if arg == ARG_PRIVATE {
            launch.private = true;
            i += 1;
            continue;
        }
        if arg == ARG_PINNED {
            launch.pinned = true;
            i += 1;
            continue;
        }
        if arg == ARG_RESTORE {
            launch.restore = args.get(i + 1).and_then(|v| v.parse().ok()).filter(|&slot| slot != 0);
            i += 2;
            continue;
        }
        if arg == ARG_AT {
            if let Some(val) = args.get(i + 1) {
                launch.at = parse_point(val);
            }
            i += 2;
            continue;
        }
        if let Some(rest) = arg.strip_prefix(ARG_AT).and_then(|r| r.strip_prefix('=')) {
            launch.at = parse_point(rest);
            i += 1;
            continue;
        }
        if arg == ARG_MUTED {
            launch.muted = true;
            i += 1;
            continue;
        }
        if arg == ARG_TAB_COMES {
            launch.tab_comes = true;
            i += 1;
            continue;
        }
        if let Some(value) = option_value(arg, ARG_SIZE) {
            launch.size = parse_size(value);
            i += 1;
            continue;
        }
        if let Some(value) = option_value(arg, ARG_TITLE) {
            launch.title = clean_title(value);
            i += 1;
            continue;
        }
        if let Some(value) = option_value(arg, ARG_LOOK) {
            launch.look = look_name_ok(value).then(|| value.to_string());
            i += 1;
            continue;
        }
        if let Some(value) = option_value(arg, ARG_TORN_FROM) {
            launch.torn_from = parse_handle(value);
            i += 1;
            continue;
        }
        if let Some(value) = option_value(arg, ARG_SCROLL) {
            launch.scroll = parse_scroll_arg(value);
            i += 1;
            continue;
        }
        if arg.starts_with("--") {
            i += 1;
            continue;
        }
        if launch.url.is_none() {
            launch.url = crate::default_browser::link(arg);
        }
        i += 1;
    }
    if launch.private {
        launch.pinned = false;
    }
    launch
}

/// Arguments to pass when spawning a clean secondary window of `profile`. A
/// tab never travels here: not its address, its title, nor any flag of it (a
/// command line is readable by any process of the user, and a private tab's
/// address must stay in memory). `from_args` still reads those flags from
/// a window of an older version.
pub fn spawn_args(profile: u32, at: Option<(i32, i32)>, torn: &Torn) -> Vec<String> {
    let mut args = Vec::new();
    if profile != crate::profiles::DEFAULT_ID {
        args.push(crate::profiles::ARG.to_string());
        args.push(profile.to_string());
    }
    args.push(ARG_NEW_WINDOW.to_string());
    if let Some((x, y)) = at {
        args.push(format!("{ARG_AT}={x},{y}"));
    }
    if let Some((w, h)) = torn.size {
        args.push(format!("{ARG_SIZE}={w},{h}"));
    }
    if let Some(name) = torn.look.as_deref().filter(|name| look_name_ok(name)) {
        args.push(format!("{ARG_LOOK}={name}"));
    }
    if let Some(from) = torn.from {
        args.push(format!("{ARG_TORN_FROM}={from}"));
        // A tab comes only from a window that the new one can name.
        if torn.tab_comes {
            args.push(ARG_TAB_COMES.to_string());
        }
    }
    args
}

/// The schemes that the address of a tab may have when it crosses between two
/// Nea windows: what the field accepts (`omnibox::resolve`). A window of the
/// profile is as trusted as the one that sent the tab; `default_browser::link`
/// is the stricter rule for what comes from outside.
const CROSSING_SCHEMES: [&str; 7] = ["http://", "https://", "file://", "about:", "data:", "view-source:", "edge://"];

/// The address of a tab as it may cross between two Nea windows, or None when
/// it may not: the address is one of `CROSSING_SCHEMES` and holds no control
/// character (`javascript:` and every other scheme never cross), and a
/// `view-source:` shows a page that may itself cross. An empty address (a
/// new tab) crosses as a new tab.
pub fn crossing_url(url: &str) -> Option<String> {
    let text = url.trim();
    if text.chars().any(char::is_control) {
        return None;
    }
    if text.is_empty() {
        return Some(String::new());
    }
    let lower = text.to_ascii_lowercase();
    let allowed = |address: &str| CROSSING_SCHEMES.iter().any(|scheme| address.starts_with(scheme));
    if !allowed(&lower) {
        return None;
    }
    if let Some(shown) = lower.strip_prefix("view-source:") {
        let shown = shown.trim_start();
        if !allowed(shown) || shown.starts_with("view-source:") {
            return None;
        }
    }
    Some(text.to_string())
}

/// Whether a tab may leave its window for another (a tear, "Move to new
/// window", a dock): its address may cross, and the message fits. A tab that
/// may not stays where it is; it is never let go and lost.
pub fn may_cross(tab: &TabTransfer) -> bool {
    crossing_url(&tab.url).is_some() && encode_transfer(tab).is_some()
}

/// Serializes a tab for its new window. None when it does not fit in a
/// message with room left for what a dock adds around it.
pub fn encode_transfer(tab: &TabTransfer) -> Option<Vec<u8>> {
    let bytes = serde_json::to_vec(tab).ok()?;
    (bytes.len() <= MAX_TRANSFER_BYTES - TRANSFER_HEADROOM).then_some(bytes)
}

/// Validates and decodes a tab transfer received from another process.
pub fn decode_transfer(bytes: &[u8]) -> Option<TabTransfer> {
    if bytes.is_empty() || bytes.len() > MAX_TRANSFER_BYTES {
        return None;
    }
    clean_transfer(serde_json::from_slice(bytes).ok()?)
}

/// A tab that crossed from another process, made safe to use: an address that
/// may cross (`crossing_url`, or none), a title cut to `MAX_TITLE_CHARS`, a
/// private tab never pinned, and a scroll within `SCROLL_MAX`.
pub fn clean_transfer(mut tab: TabTransfer) -> Option<TabTransfer> {
    tab.url = crossing_url(&tab.url)?;
    if tab.title.chars().count() > MAX_TITLE_CHARS {
        tab.title = tab.title.chars().take(MAX_TITLE_CHARS).collect();
    }
    if tab.private {
        tab.pinned = false;
    }
    tab.scroll_x = tab.scroll_x.clamp(0, SCROLL_MAX);
    tab.scroll_y = tab.scroll_y.clamp(0, SCROLL_MAX);
    Some(tab)
}

/// The arguments that bring back the saved secondary window `slot`.
pub fn restore_args(profile: u32, slot: u64) -> Vec<String> {
    let mut args = spawn_args(profile, None, &Torn::default());
    args.push(ARG_RESTORE.to_string());
    args.push(slot.to_string());
    args
}

/// Starts the saved secondary window `slot` again.
pub fn restore_window(profile: u32, slot: u64) -> Result<(), String> {
    spawn_with(restore_args(profile, slot)).map(|_| ())
}

/// Starts a new clean window of `profile`, optionally placed near `at`.
/// Returns the process id of the new window. A tab for it is sent later
/// (`send_tab`), when the window says it is up.
pub fn spawn_window(profile: u32, at: Option<(i32, i32)>, torn: &Torn) -> Result<u32, String> {
    spawn_with(spawn_args(profile, at, torn))
}

fn spawn_with(args: Vec<String>) -> Result<u32, String> {
    static SPAWNED: AtomicU32 = AtomicU32::new(0);
    let exe = std::env::current_exe().map_err(|e| format!("Cannot find the program: {e}"))?;
    let mut command = std::process::Command::new(exe);
    command.args(args);
    command.env_remove(crate::updater::WAIT_VAR);
    // A scripted run's pipe belongs to this process: the new window gets its
    // own, named for the order of the windows this one started (`-w1`, `-w2`).
    command.env_remove("NEA_BENCH_PIPE");
    if let Ok(pipe) = std::env::var("NEA_BENCH_PIPE") {
        command.env("NEA_BENCH_PIPE", format!("{pipe}-w{}", SPAWNED.fetch_add(1, Ordering::Relaxed) + 1));
    }
    command.spawn().map(|child| child.id()).map_err(|e| format!("Cannot start a new window: {e}"))
}

/// The message that a window opened by a tear posts to the window that tore
/// the tab off, once it is up and can take a tab: "the real window is on
/// screen, send the tab". `wParam` is the process id of the sender and
/// `lParam` its window (0 from a window that expects no tab).
pub fn ready_message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("NeaTearReady")) })
}

/// The message that the source posts to the window it opened when the tab
/// stays with it (any failure) or the source goes: "go, there is no tab for
/// you". `wParam` is the source's window. A window that already took the
/// tab (its answer came too late) gives it back.
pub fn cancel_message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("NeaTearCancel")) })
}

/// Who a `NeaTearReady` says it is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ready {
    /// The new window, by its handle (the one to send the tab to; check it is
    /// a window of that process).
    Window(isize),
    /// A window that expects no tab (an older version): nothing to send.
    Unnamed,
}

/// How long the source waits for `NeaTearReady` before the tab stays with it.
pub const READY_WAIT_MS: u32 = 3000;
/// How often the source asks whether it has waited long enough, and whether
/// the new process is still there.
pub const READY_POLL_MS: u32 = 100;

/// Whether a tab that waits for its new window is let go, and why: the new
/// process ended (a crash, a kill), or no `NeaTearReady` came within
/// `READY_WAIT_MS`. `None`: it keeps waiting.
pub fn ready_verdict(waited_ms: u64, process_gone: bool) -> Option<&'static str> {
    if process_gone {
        Some("the new window's process is gone")
    } else if waited_ms >= u64::from(READY_WAIT_MS) {
        Some("the new window did not say it was up in time")
    } else {
        None
    }
}

/// Whether the process `pid` has ended. A process that cannot be opened at
/// all is gone too.
pub fn process_gone(pid: u32) -> bool {
    use windows::Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return true };
        let ended = WaitForSingleObject(process, 0) == WAIT_OBJECT_0;
        let _ = CloseHandle(process);
        ended
    }
}

/// Whether a `NeaTearReady` is the one that the window waits for: from the
/// process it started (`pending`), with a window handle or 0 in `lParam`.
pub fn ready_matches(pending: Option<u32>, wparam: usize, lparam: isize) -> Option<Ready> {
    let pid = pending.filter(|pid| *pid != 0)?;
    if wparam != pid as usize || lparam < 0 {
        return None;
    }
    Some(if lparam == 0 { Ready::Unnamed } else { Ready::Window(lparam) })
}

/// Whether a window that waits for its tab (`expects`) takes a message from
/// `sender`: only from the window named in `--torn-from`. After the tab came,
/// or for a window that was not opened by a tear, nothing is taken this way.
pub fn tab_accepted(expects: bool, torn_from: Option<isize>, sender: isize) -> bool {
    expects && sender > 0 && torn_from == Some(sender)
}

/// What a window does with `NeaTearCancel` from the window that opened it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelVerdict {
    /// The window took the tab a moment ago and gives it back, then closes.
    GiveBack,
    /// The window waits for a tab and gets none: it closes.
    Close,
    /// The word is not for this window now: nothing changes.
    Ignore,
}

/// What a `NeaTearCancel` does. `taken_ms_ago`: how long ago the window took
/// the tab that came from the window that opened it (`None`: it took none);
/// `expects`: it still waits for that tab. A tab taken longer ago than
/// `CANCEL_GRACE_MS` stays, whoever says so.
pub fn cancel_verdict(taken_ms_ago: Option<u64>, expects: bool) -> CancelVerdict {
    match taken_ms_ago {
        Some(ago) if ago <= CANCEL_GRACE_MS => CancelVerdict::GiveBack,
        Some(_) => CancelVerdict::Ignore,
        None if expects => CancelVerdict::Close,
        None => CancelVerdict::Ignore,
    }
}

/// What the new window made of a tab that was sent to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    /// The tab is in the window, and its file of tabs is on disk.
    Taken,
    /// The window answered that it did not take it.
    Refused,
    /// No answer: the window is hung, gone, or took longer than the wait.
    /// It may have taken the tab all the same.
    Lost,
}

/// The `WM_COPYDATA` result as what happened to the tab.
pub fn sent_from(answer: Option<isize>) -> Sent {
    match answer {
        Some(1) => Sent::Taken,
        Some(_) => Sent::Refused,
        None => Sent::Lost,
    }
}

/// Whether a `WM_COPYDATA` payload may be read: it has data and it is no
/// larger than `max` bytes. Checked before the slice is made.
pub fn payload_ok(has_data: bool, bytes: u32, max: usize) -> bool {
    has_data && bytes != 0 && bytes as usize <= max
}

/// Sends a `WM_COPYDATA` to `target` and waits: the target's answer, or None
/// when it did not answer in time (or the call failed). The target gets the
/// right to take the foreground, as it comes forward when it takes a tab.
pub fn send_copy_data(target: HWND, sender: HWND, tag: usize, bytes: &[u8], timeout_ms: u32) -> Option<isize> {
    let data = COPYDATASTRUCT { dwData: tag, cbData: bytes.len() as u32, lpData: bytes.as_ptr() as *mut _ };
    let mut result = 0usize;
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(target, Some(&mut pid));
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        let sent = SendMessageTimeoutW(
            target,
            WM_COPYDATA,
            WPARAM(sender.0 as usize),
            LPARAM(&data as *const COPYDATASTRUCT as isize),
            SMTO_ABORTIFHUNG,
            timeout_ms,
            Some(&mut result),
        );
        (sent.0 != 0).then_some(result as isize)
    }
}

/// Sends `tab` to the new window `to` and waits for its answer.
pub fn send_tab(to: HWND, from: HWND, tab: &TabTransfer, timeout_ms: u32) -> Sent {
    let Some(bytes) = encode_transfer(tab) else { return Sent::Refused };
    sent_from(send_copy_data(to, from, COPYDATA_TAB, &bytes, timeout_ms))
}

/// Decodes a tab transfer from a `WM_COPYDATA` message if its tag matches.
pub fn received_tab(lparam: LPARAM) -> Option<TabTransfer> {
    if lparam.0 == 0 {
        return None;
    }
    let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
    if data.dwData != COPYDATA_TAB || !payload_ok(!data.lpData.is_null(), data.cbData, MAX_TRANSFER_BYTES) {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize) };
    decode_transfer(bytes)
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/window_launch.rs"]
#[rustfmt::skip]
mod tests;
