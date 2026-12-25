//! How Nea keeps its memory low: the stages of a tab out of sight, the
//! window while minimized, and what changes when the system is low on
//! memory.
//!
//! A tab out of sight goes through three stages, each cheaper than the one
//! before and each slower to come back from:
//!
//! 1. Lowered, after `LOWER_AFTER`: the engine may drop what it can make
//!    again (caches, decoded images, garbage). Scripts and timers go on.
//!    Coming back costs a few milliseconds of decoding.
//! 2. Suspended, after the "suspend" setting: scripts and timers stop, and
//!    the engine trims the page's working set. The trim does not free the
//!    pages: they stay in the compressed store or in the page file. Coming
//!    back is a resume. Just before, the view is parked (`park_step`), so
//!    that the GPU process lets go of the surfaces that drew it.
//! 3. Discarded: the view and its renderer are closed and only the
//!    address, the title and the scroll position (`ScrollMemo`) stay.
//!    Coming back loads the page again, and the page loses its history,
//!    its form fields and the state of its scripts.
//!
//! Stage 2 lowers the working set (the memory of the computer that the
//! page uses) but frees neither the pages nor the commit (space that the
//! system keeps for it, in the page file if necessary). The trimmed pages
//! stay in the compressed store (still RAM) or in the page file. Thus a
//! suspended tab uses almost no working set, but it is not free, and stage 3
//! is not a stage in time by default. The "discard after" and "live tabs limit" settings bring back
//! a discard by time and by number. Both are off by default. Tabs that
//! are never discarded (pinned, private, playing sound, kept awake) are
//! not counted.
//!
//! The tabs on screen stay as they are. While the window is minimized, they
//! are hidden after `MINIMIZED_HIDE_AFTER` and then follow stages 1 and 2
//! from the time the window was minimized, but are never discarded: they
//! are the pages the person sees first when the window comes back.
//!
//! When the system is low on memory (`Pressure::Low`: the load setting, or
//! a commit near its limit), every tab out of sight is suspended at once.
//! No tab is discarded then: a suspended tab holds commit and compressed
//! pages, not a working set, and a commit spike of another program (a
//! build) often goes away again. The low memory signal of Windows is about
//! memory in use, which a discard of a suspended tab hardly lowers, so it
//! counts as `Pressure::Low` too. Tabs are discarded only when the commit
//! stays at its limit (`Pressure::High`), one at a time, the tab that holds
//! the most commit first, and only while the pressure stays
//! (`PRESSURE_DISCARD_EVERY`), and only when Nea holds a large part of the
//! commit in use (`ours_to_answer`): when another program filled it, what a
//! discard gives back changes nothing, and the person loses a page for it. In both cases the app trims its own working
//! set (that frees no pages either), and no spare view is made ahead of
//! time.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::{
        Memory::{
            CreateMemoryResourceNotification, GetProcessWorkingSetSizeEx, HeapOptimizeResources, HeapSetInformation,
            LowMemoryResourceNotification, QUOTA_LIMITS_HARDWS_MAX_DISABLE, QUOTA_LIMITS_HARDWS_MAX_ENABLE,
            QUOTA_LIMITS_HARDWS_MIN_DISABLE, SetProcessWorkingSetSizeEx,
        },
        ProcessStatus::{EmptyWorkingSet, K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::{
            GetCurrentProcess, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
            WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::PostMessageW,
};

/// A hidden tab is lowered this long after it left the screen. Shorter, and
/// a quick look back at the last tab decodes its images again.
pub const LOWER_AFTER: Duration = Duration::from_secs(20);
/// A window minimized for this long hides its pages. A minimize that comes
/// right back (a look at the desktop) costs nothing.
pub const MINIMIZED_HIDE_AFTER: Duration = Duration::from_secs(3);
/// A page that loads does not sleep until its load ends, or for this long
/// at most: a page that never ends its load (a stream) sleeps too.
pub const LOAD_BEFORE_SLEEP: Duration = Duration::from_secs(30);

/// A tab out of sight stays awake this long after its view was made and
/// after each load ends. Before, a tab opened behind (a middle click) slept
/// in the moment between its view and its navigation, or as its load ended
/// while the page's scripts still built it: it came back unloaded.
pub const SETTLE_AFTER_LOAD: Duration = Duration::from_secs(10);

/// Whether a tab out of sight waits before it sleeps: `settled_for` is the
/// time since its view was made or its last load ended.
pub fn settles(settled_for: Option<Duration>) -> bool {
    settled_for.is_some_and(|time| time < SETTLE_AFTER_LOAD)
}

/// Whether a page waits for its load to end before it sleeps. `loading`:
/// its navigation did not end; `for_time`: since the navigation started.
pub fn loads_on(loading: bool, for_time: Duration) -> bool {
    loading && for_time < LOAD_BEFORE_SLEEP
}

/// After a low memory signal, the next one is waited for this long later.
/// The signal stays on while memory is low, and the sleep timer already
/// looks at the load every few seconds.
pub const PRESSURE_RECHECK: Duration = Duration::from_secs(30);
/// A window on screen that got no input for this long has its working set
/// trimmed, one time for each such pause. The trim frees no pages: they stay
/// in the compressed store or in the page file. The person is away: the first
/// paint after it comes back takes the pages back into the working set.
pub const IDLE_TRIM_AFTER: Duration = Duration::from_secs(120);

/// Whether the app trims its working set now: nothing came (no input and no
/// script request) for `quiet`, at least `IDLE_TRIM_AFTER`, and the last trim
/// (`since_trim` ago) came before this pause started. One trim for each pause.
pub fn idle_trim_due(quiet: Duration, since_trim: Option<Duration>) -> bool {
    quiet >= IDLE_TRIM_AFTER && since_trim.is_none_or(|t| t > quiet)
}

/// While nobody uses the window, the engine trims its working set
/// again after this time. Nobody uses the window, so a page fault costs
/// nobody a frame. At five minutes (0.1.29 to 0.1.31), 20 heavy tabs held
/// 148 MB after five minutes at rest; at one minute, 19 MB.
pub const REST_TRIM_EVERY: Duration = Duration::from_secs(60);

/// How long nobody used the window. `idle`: no input in the session.
/// `background`: a window of a different program is in front. A person who
/// works in a different program is away from this window too. `script`:
/// the time since the last script request, which is a use of the window.
pub fn away_time(idle: Duration, background: Option<Duration>, script: Option<Duration>) -> Duration {
    let away = background.map_or(idle, |b| b.max(idle));
    script.map_or(away, |s| s.min(away))
}

/// Whether the engine trims its working set now: nobody used the window for
/// `away`, at least `IDLE_TRIM_AFTER`, and the last trim (`since_trim` ago)
/// came before this pause started or `REST_TRIM_EVERY` ago.
pub fn rest_trim_due(away: Duration, since_trim: Option<Duration>) -> bool {
    away >= IDLE_TRIM_AFTER && since_trim.is_none_or(|t| t > away || t >= REST_TRIM_EVERY)
}

/// How low the system is on memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pressure {
    #[default]
    None,
    /// Tabs out of sight are suspended at once. None is discarded.
    Low,
    /// Tabs out of sight that may be discarded go, one at a time, the
    /// largest first, while the pressure stays.
    High,
}

/// The commit of the system (percent of its limit) from which it is low.
/// Suspended tabs keep their commit, so many of them can fill a small page
/// file.
pub const COMMIT_LOW_PERCENT: u32 = 90;
/// The commit from which the system has almost nothing left: at the limit,
/// an allocation fails in any program.
pub const COMMIT_HIGH_PERCENT: u32 = 97;
/// Under `Pressure::High`, one discard at most this often. The engine
/// process of a discarded tab takes some time to end and give back its
/// commit; the next tick measures the pressure again before it takes one
/// more tab.
pub const PRESSURE_DISCARD_EVERY: Duration = Duration::from_secs(2);

/// How often the commit of each page is measured while the system is low
/// on memory (`page_commit`).
pub const MEASURE_PAGES_EVERY: Duration = Duration::from_secs(5);

/// How low the system is, from its memory load and its commit (percent)
/// and the "memory pressure" setting.
pub fn pressure(memory_load: u32, commit_load: u32, memory_pressure_percent: u32) -> Pressure {
    if commit_load >= COMMIT_HIGH_PERCENT {
        Pressure::High
    } else if memory_load >= memory_pressure_percent || commit_load >= COMMIT_LOW_PERCENT {
        Pressure::Low
    } else {
        Pressure::None
    }
}

/// How long high commit pressure must stay sustained before polling escalates
/// from `Pressure::Low` to `Pressure::High` and discards tabs. Prevents a
/// brief system commit spike from wiping out every background tab at once.
pub const HIGH_PRESSURE_CONFIRM: Duration = Duration::from_secs(10);

/// Smooths polled system pressure so a momentary commit spike suspends and
/// trims (`Pressure::Low`) first, escalating to `Pressure::High` discards only
/// once the spike persists for `HIGH_PRESSURE_CONFIRM`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PressureFilter {
    high_since: Option<Instant>,
}

impl PressureFilter {
    pub fn filter(&mut self, raw: Pressure, now: Instant) -> Pressure {
        if raw != Pressure::High {
            self.high_since = None;
            return raw;
        }
        let since = *self.high_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= HIGH_PRESSURE_CONFIRM { Pressure::High } else { Pressure::Low }
    }
}

/// The part of the system's commit in use (percent) that Nea and its
/// engine hold at least before `Pressure::High` discards. Below it the
/// pressure comes from another program (a build, another app): a discard
/// gives back a few hundred MB of tens of GB and stops nothing.
pub const DISCARD_SHARE_PERCENT: u64 = 25;

/// `Pressure::High` stays only when Nea holds at least
/// `DISCARD_SHARE_PERCENT` of the commit in use (`own` and `in_use` in
/// bytes); otherwise it is `Pressure::Low`: tabs are suspended, none is
/// discarded. `own` is 0 before the engine was measured, and then the
/// pressure stays as it is.
pub fn ours_to_answer(pressure: Pressure, own: u64, in_use: u64) -> Pressure {
    let small = own > 0 && own.saturating_mul(100) < in_use.saturating_mul(DISCARD_SHARE_PERCENT);
    if pressure == Pressure::High && small { Pressure::Low } else { pressure }
}

/// The live views out of sight that stay at most: the "live tabs limit"
/// setting (0: no limit). None: all of them stay. The pressure of the
/// system does not lower it: under pressure tabs are suspended, and
/// discarded only at `Pressure::High`, largest first (`discard_order`).
pub fn live_limit(setting: usize) -> Option<usize> {
    (setting > 0).then_some(setting)
}

/// Orders the tabs due for a discard under `Pressure::High` (when each was
/// last on screen, and its id): the most commit first (`commit`, measured
/// for each tab), then the least recently seen. A tab not measured goes
/// after the measured ones.
pub fn discard_order<T>(due: &mut [(Instant, u64, T)], commit: &HashMap<u64, u64>) {
    due.sort_by(|a, b| {
        let size = |id: &u64| commit.get(id).copied();
        size(&b.1).cmp(&size(&a.1)).then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1))
    });
}

/// The commit of each page (its main frame) from the renderers of the
/// engine (each process id, the main frames it serves) and the private
/// bytes of each process. A renderer that serves more pages shares out its
/// commit evenly: a discard of one of them gives back only its part.
pub fn page_commit(renderers: &[(u32, Vec<u32>)], private: impl Fn(u32) -> u64) -> HashMap<u32, u64> {
    let mut out = HashMap::new();
    for (pid, pages) in renderers {
        let mut pages: Vec<u32> = pages.iter().copied().filter(|p| *p != u32::MAX).collect();
        pages.sort_unstable();
        pages.dedup();
        if pages.is_empty() {
            continue;
        }
        let part = private(*pid) / pages.len() as u64;
        for page in pages {
            *out.entry(page).or_insert(0) += part;
        }
    }
    out
}

/// The commit in use as a percent of the commit limit.
pub fn commit_percent(limit: u64, available: u64) -> u32 {
    if limit == 0 {
        return 0;
    }
    (limit.saturating_sub(available).saturating_mul(100) / limit) as u32
}

/// When a tab out of sight goes to its next stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub lower_after: Duration,
    pub suspend_after: Duration,
    /// None: a tab is never discarded for its time out of sight.
    pub discard_after: Option<Duration>,
}

impl Policy {
    /// `discard_after_mins` 0: no discard by time.
    pub fn new(suspend_after_secs: u64, discard_after_mins: u64) -> Self {
        let suspend_after = Duration::from_secs(suspend_after_secs);
        Policy {
            // A suspend set sooner than the lower stage takes its place.
            lower_after: LOWER_AFTER.min(suspend_after),
            suspend_after,
            discard_after: (discard_after_mins > 0).then(|| Duration::from_secs(discard_after_mins * 60)),
        }
    }
}

/// What the policy needs to know about one tab with a live view that is out
/// of sight, or on screen in a minimized window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// How long since the tab was last on screen.
    pub idle: Duration,
    /// On screen in a minimized window: it may sleep but not be discarded.
    pub minimized_on_screen: bool,
    /// A site the person keeps awake.
    pub keep_awake: bool,
    pub pinned: bool,
    pub private: bool,
    pub playing_audio: bool,
    pub lowered: bool,
    pub suspended: bool,
}

/// The next stage of one tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Keep,
    Lower,
    Suspend,
    Discard,
}

/// The next stage of a tab, now.
pub fn step(facts: &Facts, policy: &Policy, pressure: Pressure) -> Step {
    if facts.keep_awake {
        return Step::Keep;
    }
    // Pinned and private tabs may sleep but are never destroyed; a page that
    // plays sound is never cut off.
    let may_discard = !facts.pinned && !facts.private && !facts.playing_audio && !facts.minimized_on_screen;
    if may_discard && (pressure == Pressure::High || policy.discard_after.is_some_and(|after| facts.idle >= after)) {
        return Step::Discard;
    }
    if !facts.suspended && (pressure != Pressure::None || facts.idle >= policy.suspend_after) {
        return Step::Suspend;
    }
    if !facts.suspended && !facts.lowered && facts.idle >= policy.lower_after {
        return Step::Lower;
    }
    Step::Keep
}

/// A view is parked this long before it is suspended: time for the engine
/// to draw one frame at the small size. Each sleep tick that has work left
/// comes 250 ms or more after the last one.
pub const PARK_FOR: Duration = Duration::from_millis(200);

/// Whether a view is parked before its suspend at this pressure. The park
/// gives back commit: with no park, 20 heavy tabs held 440 MB more at Low
/// (GPU process 185 MB, renderers 285 MB, tests of 2026-12-08), more than the
/// 200 ms of each view that it costs. Only at High, where memory comes first
/// and a tab is discarded in any case, a view goes to its last stage at once.
pub fn parks_first(pressure: Pressure) -> bool {
    pressure != Pressure::High
}

/// Whether the view of a tab is parked before its suspend (`park_step`).
///
/// - A view on screen (`shown`, in a minimized window) and any view at High
///   pressure are not parked.
/// - At Low pressure every other view is parked: memory comes first, so no
///   recent view keeps its GPU surfaces.
/// - With no pressure, a view is parked when the suspend is at once (the
///   "suspend" setting is 0), or when it is out of sight for
///   `LONG_OUT_OF_SIGHT`, or when `KEEP_SURFACE_TABS` views are suspended
///   already. Otherwise the most recent suspended views keep their GPU
///   surfaces, so they come back with no new layout.
///
/// `out_of_sight` is the time since the view was last on screen.
pub fn parks_before_suspend(
    pressure: Pressure,
    shown: bool,
    at_once: bool,
    out_of_sight: Duration,
    suspended_count: usize,
) -> bool {
    if shown || !parks_first(pressure) {
        return false;
    }
    pressure == Pressure::Low || at_once || out_of_sight >= LONG_OUT_OF_SIGHT || suspended_count >= KEEP_SURFACE_TABS
}

/// The next part of a suspend for one view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Park {
    /// Park the view now.
    Start,
    /// The view is parked; the frame at the small size may not be drawn yet.
    Wait,
    /// Suspend the view now.
    Done,
}

/// The engine keeps the surfaces of a hidden view at the size that it last
/// drew (approximately 11 MB of GPU process commit for each view at
/// 1400 x 900). It lets them go only after it draws the view at a new
/// size, and it draws only a visible view. Thus a view that is due for a
/// suspend is first parked (`WebTab::park`): visible again, but out of the
/// window and 1 pixel high. After `PARK_FOR`, it is hidden and suspended.
/// `may_park` is false at High pressure (each tab goes to its last stage at
/// once: `parks_first`) and for a page on screen in a minimized window (it
/// comes back first, at its size).
pub fn park_step(may_park: bool, parked_for: Option<Duration>) -> Park {
    match parked_for {
        _ if !may_park => Park::Done,
        None => Park::Start,
        Some(time) if time < PARK_FOR => Park::Wait,
        Some(_) => Park::Done,
    }
}

/// Where a view is parked, from its bounds in the window: above the
/// window's client area, where the system clips it away, with the same
/// width and 1 pixel high.
pub fn parked_bounds(bounds: windows::Win32::Foundation::RECT) -> windows::Win32::Foundation::RECT {
    let width = (bounds.right - bounds.left).max(1);
    windows::Win32::Foundation::RECT { left: 0, top: -PARK_OFFSET, right: width, bottom: -PARK_OFFSET + 1 }
}

/// How far above the client area a parked view is.
const PARK_OFFSET: i32 = 1000;

/// A view out of sight for this long counts against half of the cap: the
/// person went through the recent tabs a while ago, not now.
pub const LONG_OUT_OF_SIGHT: Duration = Duration::from_secs(5 * 60);

/// Of the tabs out of sight that may be discarded (when each was last on
/// screen, and its id), the ones beyond the `cap` seen most recently: the
/// least recently seen first. A suspended view still holds its commit, so
/// only a cap on their number bounds that total. The app applies it only
/// when there is a limit (`live_limit`).
///
/// The views out of sight for `LONG_OUT_OF_SIGHT` or more keep only half of
/// the cap (rounded up): eight tabs looked at one after the other stay
/// live while the person goes back and forth, but not for the rest of the
/// day. Each one costs approximately 60 MB of commit in the engine.
pub fn over_cap(candidates: &[(Instant, u64)], cap: usize, now: Instant) -> Vec<(Instant, u64)> {
    let mut newest_first = candidates.to_vec();
    newest_first.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let long_cap = cap.div_ceil(2);
    let mut over: Vec<(Instant, u64)> = newest_first
        .iter()
        .enumerate()
        .filter(|&(i, &(since, _))| {
            i >= cap || (i >= long_cap && now.saturating_duration_since(since) >= LONG_OUT_OF_SIGHT)
        })
        .map(|(_, c)| *c)
        .collect();
    over.reverse();
    over
}

/// After the trims of `ENGINE_TRIM_AGAIN`, one more each this long while
/// there are suspended pages. The renderer of a heavy page (frames of
/// other sites, workers) continues to bring memory back for minutes after
/// its suspend: 20 real pages went from 238 MB to 583 MB in 3 min.
pub const ENGINE_TRIM_EVERY: Duration = Duration::from_secs(30);

/// The engine can say no to a suspend (a page that plays media, for
/// example). Nea asks again this long after.
pub const SUSPEND_AGAIN_AFTER: Duration = Duration::from_secs(30);

/// The views out of sight that stay awake (not suspended) at most before
/// `suspend_after_secs` elapses. Three keeps the tabs a person bounces between
/// instant to switch to while older background tabs still suspend right away.
pub const AWAKE_TABS: usize = 3;

/// Recently suspended views kept with their compositor surface intact (not
/// 1-px parked) while idle for less than `LONG_OUT_OF_SIGHT`, so returning to
/// them avoids a full layout reflow and GPU surface rebuild. Only with no
/// pressure: at Low every view is parked, at High none (`parks_before_suspend`).
pub const KEEP_SURFACE_TABS: usize = 4;

/// Of the views out of sight that are awake (when each was last on screen,
/// and its id), the ones beyond the `cap` seen most recently: the least
/// recently seen first.
pub fn over_awake(awake: &[(Instant, u64)], cap: usize) -> Vec<u64> {
    let mut newest_first = awake.to_vec();
    newest_first.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    newest_first.iter().skip(cap).rev().map(|(_, id)| *id).collect()
}

/// The engine trims a suspended page, but its renderer keeps some
/// megabytes in memory (4 MB for each tab in the test, 30 tabs). The
/// renderer does not run, so the system can take all of it: this long
/// after a suspend, Nea empties the working set of the renderers that
/// serve only suspended pages. The suspend is not complete at once.
pub const ENGINE_TRIM_AFTER: Duration = Duration::from_secs(2);
/// The engine works again in the renderer of a page approximately 20 s
/// after its suspend, and that brings back 12 to 15 MB for each tab, all
/// that a trim gave to the system (30 tabs: 374 MB at 16 s, 717 MB at
/// 26 s). Thus more trims come, close together in that time: each one this
/// long after the one before.
pub const ENGINE_TRIM_AGAIN: [Duration; 6] = [
    Duration::from_secs(18),
    Duration::from_secs(5),
    Duration::from_secs(5),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(35),
];

/// Of the renderer processes (the id of each one, and the main frame of
/// each page that has a frame in it), the ones that serve only suspended
/// pages. `suspended`: the main frames of the suspended pages. A renderer
/// with no frame (a spare one, a worker) and a renderer that a live page
/// also uses stay as they are: a trim of a process that runs makes it
/// slow.
pub fn renderers_to_trim(renderers: &[(u32, Vec<u32>)], suspended: &HashSet<u32>) -> Vec<u32> {
    renderers
        .iter()
        .filter(|(_, pages)| !pages.is_empty() && pages.iter().all(|page| suspended.contains(page)))
        .map(|(pid, _)| *pid)
        .collect()
}

/// Gives the working set of another process back to the system. The pages
/// come back from the standby list or the page file when the process uses
/// them again.
pub fn trim_process(pid: u32) {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return;
        };
        let _ = EmptyWorkingSet(process);
        let _ = windows::Win32::Foundation::CloseHandle(process);
    }
}

/// The most memory a renderer that serves only suspended pages keeps. A
/// trim alone does not hold: the workers and frames of other sites in a
/// heavy page bring back 12 to 15 MB for each tab within a minute, so 20
/// heavy tabs went from 44 MB to 270 MB between two trims. With this hard
/// limit the system takes back each page the renderer does not use, at the
/// time it does not use it.
pub const FROZEN_LIMIT: usize = 4 << 20;
const FROZEN_MINIMUM: usize = 256 << 10;

/// The renderers with a limit, and a count of the times all limits were
/// removed: a trim that started before a removal sets no limit.
static LIMITED: std::sync::Mutex<(Vec<u32>, u64)> = std::sync::Mutex::new((Vec::new(), 0));

/// A renderer under `FROZEN_LIMIT` that takes more page faults than this in
/// a second still runs (a worker, a frame of another site, a timer). Under
/// the limit, each page it touches goes out and comes back: 10 heavy tabs
/// used 2 to 7 cores this way, with 55,000 faults a second (0.1.47), and 2 %
/// of one core with no limit. Such a renderer loses its limit; the trims
/// still give its working set back from time to time. A still renderer
/// under the limit also faults, up to some hundreds a second for 2 % of one
/// core at most: it keeps its limit. The two that burned the cores (a
/// muted video that played on in a sleeping tab) took 10,000 and 15,000.
pub const BUSY_FAULTS_PER_SECOND: u32 = 2_000;
/// How often the limited renderers are examined.
const BUSY_CHECK: Duration = Duration::from_secs(1);

/// The renderers that lost their limit because they run. They get no limit
/// again until `unlimit_renderers`.
static BUSY: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
/// A thread examines the limited renderers (`watch_limits`).
static WATCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a renderer under the limit runs: from its page faults at two
/// times.
pub fn busy_under_limit(faults_before: u32, faults_now: u32, elapsed: Duration) -> bool {
    let seconds = elapsed.as_secs_f64().max(0.001);
    f64::from(faults_now.wrapping_sub(faults_before)) / seconds > f64::from(BUSY_FAULTS_PER_SECOND)
}

/// The count of page faults of a process since it started.
fn page_faults(pid: u32) -> Option<u32> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut counters =
            PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
        let read = K32GetProcessMemoryInfo(process, &mut counters, counters.cb).as_bool();
        let _ = windows::Win32::Foundation::CloseHandle(process);
        read.then_some(counters.PageFaultCount)
    }
}

/// Starts the thread that takes the limit off each renderer that runs
/// under it (`busy_under_limit`), if it does not run. The thread stops when
/// no renderer has a limit.
fn watch_limits() {
    if WATCHING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let started = std::thread::Builder::new().name("limit watch".into()).spawn(|| {
        let mut seen: HashMap<u32, (u32, Instant)> = HashMap::new();
        loop {
            std::thread::sleep(BUSY_CHECK);
            let Ok(mut limited) = LIMITED.lock() else { break };
            if limited.0.is_empty() {
                WATCHING.store(false, std::sync::atomic::Ordering::SeqCst);
                break;
            }
            let mut release = Vec::new();
            for &pid in &limited.0 {
                let Some(faults) = page_faults(pid) else { continue };
                let now = Instant::now();
                if let Some(&(before, at)) = seen.get(&pid)
                    && busy_under_limit(before, faults, now - at)
                {
                    release.push(pid);
                }
                seen.insert(pid, (faults, now));
            }
            limited.0.retain(|pid| !release.contains(pid));
            seen.retain(|pid, _| limited.0.contains(pid));
            drop(limited);
            if let Ok(mut busy) = BUSY.lock() {
                busy.extend(&release);
            }
            for pid in release {
                crate::diag::trace(|| format!("limit {pid}: removed, the renderer runs"));
                remove_limit(pid);
            }
        }
    });
    if started.is_err() {
        WATCHING.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The count of `LIMITED` now. Read before the processes are listed.
pub fn limit_epoch() -> u64 {
    LIMITED.lock().map_or(0, |l| l.1)
}

/// Trims a renderer that serves only suspended pages and holds it at
/// `FROZEN_LIMIT` until `unlimit_renderers`. Nothing when the limits were
/// removed after `epoch`: a page in it may run again.
pub fn limit_process(pid: u32, epoch: u64) {
    let Ok(mut limited) = LIMITED.lock() else { return };
    if limited.1 != epoch {
        return;
    }
    if BUSY.lock().is_ok_and(|busy| busy.contains(&pid)) {
        trim_process(pid);
        return;
    }
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return;
        };
        let _ = EmptyWorkingSet(process);
        let set = SetProcessWorkingSetSizeEx(
            process,
            FROZEN_MINIMUM,
            FROZEN_LIMIT,
            QUOTA_LIMITS_HARDWS_MAX_ENABLE | QUOTA_LIMITS_HARDWS_MIN_DISABLE,
        );
        crate::diag::trace(|| format!("limit {pid}: {}", set.is_ok()));
        let _ = windows::Win32::Foundation::CloseHandle(process);
        if set.is_ok() && !limited.0.contains(&pid) {
            limited.0.push(pid);
            watch_limits();
        }
    }
}

/// Removes every limit of `limit_process`. Called before a page is
/// resumed or made, and when a page starts a navigation: it can use a
/// renderer with a limit, and a page that runs under one is slow. Cheap
/// when no renderer has a limit (a lock and a count).
pub fn unlimit_renderers() {
    let Ok(mut limited) = LIMITED.lock() else { return };
    limited.1 += 1;
    if let Ok(mut busy) = BUSY.lock() {
        busy.clear();
    }
    for pid in limited.0.drain(..) {
        remove_limit(pid);
    }
}

/// Whether some renderer has a limit now.
pub fn has_limits() -> bool {
    LIMITED.lock().is_ok_and(|l| !l.0.is_empty())
}

/// Of the renderers with a limit, the ones that must lose it: those that
/// no longer serve only suspended pages (`frozen`: the ones that do).
fn limits_to_remove(limited: &[u32], frozen: &[u32]) -> Vec<u32> {
    limited.iter().copied().filter(|pid| !frozen.contains(pid)).collect()
}

/// Removes the limit of each renderer that is not in `frozen` and keeps
/// the others. A renderer can serve a live page after it got its limit
/// (the engine reuses it for a new frame or a navigation of that site).
/// Does not change the count of `limit_epoch`: a renderer that still
/// serves only suspended pages may get its limit again.
pub fn keep_limits(frozen: &[u32]) {
    let Ok(mut limited) = LIMITED.lock() else { return };
    let release = limits_to_remove(&limited.0, frozen);
    if release.is_empty() {
        return;
    }
    limited.0.retain(|pid| !release.contains(pid));
    for pid in release {
        remove_limit(pid);
    }
}

/// Takes the hard limit off one process. Keeps its sizes.
fn remove_limit(pid: u32) {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return;
        };
        let (mut minimum, mut maximum, mut flags) = (0usize, 0usize, 0u32);
        if GetProcessWorkingSetSizeEx(process, &mut minimum, &mut maximum, &mut flags).as_bool() {
            let _ = SetProcessWorkingSetSizeEx(
                process,
                minimum,
                maximum,
                QUOTA_LIMITS_HARDWS_MAX_DISABLE | QUOTA_LIMITS_HARDWS_MIN_DISABLE,
            );
        }
        let _ = windows::Win32::Foundation::CloseHandle(process);
    }
}

/// Where each page was scrolled when it last left the screen. A tab that
/// was discarded since loads its page again when it comes back, and the
/// page then goes to the same place: the return is a reload, but the
/// person does not have to look for where they were. Only the position of
/// the page itself is kept (not of a box that scrolls inside it), and only
/// while the address is the same.
#[derive(Default)]
pub struct ScrollMemo {
    saved: HashMap<u64, SavedScroll>,
}

struct SavedScroll {
    url: String,
    x: i64,
    y: i64,
    /// The view was made again after a discard: its next load restores.
    woken: bool,
}

impl ScrollMemo {
    /// The page of tab `id` (at `url`) was at (`x`, `y`) when it left the
    /// screen. The top left corner needs nothing.
    pub fn left(&mut self, id: u64, url: &str, x: i64, y: i64) {
        if x <= 0 && y <= 0 {
            self.saved.remove(&id);
            return;
        }
        self.saved.insert(id, SavedScroll { url: url.to_string(), x, y, woken: false });
    }

    /// The tab gets a new view after a discard: its page loads again.
    pub fn woke(&mut self, id: u64) {
        if let Some(saved) = self.saved.get_mut(&id) {
            saved.woken = true;
        }
    }

    /// A page of tab `id` finished loading at `url`. After a discard, the
    /// place to go to, once: a later load (a link, a reload) keeps its own.
    pub fn arrived(&mut self, id: u64, url: &str, ok: bool) -> Option<(i64, i64)> {
        if !self.saved.get(&id)?.woken {
            return None;
        }
        let saved = self.saved.remove(&id)?;
        (ok && saved.url == url).then_some((saved.x, saved.y))
    }

    /// Where tab `id` was scrolled when it left the screen, if its page is
    /// still at `url`: for a tab that has no page now (it sleeps) and goes to
    /// another window, which loads the page there and scrolls it to the same
    /// place.
    pub fn known(&self, id: u64, url: &str) -> Option<(i64, i64)> {
        let saved = self.saved.get(&id).filter(|saved| saved.url == url)?;
        Some((saved.x, saved.y))
    }

    pub fn forget(&mut self, id: u64) {
        self.saved.remove(&id);
    }
}

/// Posts `message` to `hwnd` each time Windows signals that the system is
/// low on memory. The thread waits on the signal and uses no CPU.
pub fn watch_low_memory(hwnd: HWND, message: u32) {
    let window = hwnd.0 as isize;
    let _ = std::thread::Builder::new().name("low memory".into()).spawn(move || unsafe {
        let Ok(signal) = CreateMemoryResourceNotification(LowMemoryResourceNotification) else { return };
        loop {
            if WaitForSingleObject(signal, INFINITE).0 != 0 {
                return;
            }
            crate::diag::trace(|| "low memory signal".to_string());
            if PostMessageW(Some(HWND(window as *mut _)), message, WPARAM(0), LPARAM(0)).is_err() {
                return;
            }
            std::thread::sleep(PRESSURE_RECHECK);
        }
    });
}

/// `HEAP_OPTIMIZE_RESOURCES_INFORMATION`.
#[repr(C)]
struct HeapOptimize {
    version: u32,
    flags: u32,
}

/// Gives the app's memory back to the system. First the heaps release the
/// free pages that they keep for later allocations (this decreases the
/// commit), then the working set goes: the pages that stay come back from
/// the page file when they are used again. For a window that nobody looks
/// at (minimized, or no input for a long time) or a system that is low on
/// memory.
pub fn trim_working_set() {
    let optimize = HeapOptimize { version: 1, flags: 0 };
    unsafe {
        // No heap handle: all the heaps of the process.
        let _ = HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some(&optimize as *const HeapOptimize as *const _),
            std::mem::size_of::<HeapOptimize>(),
        );
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/memory.rs"]
#[rustfmt::skip]
mod tests;
