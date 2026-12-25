//! Docking, on the window's side (the rules are in `dock`): a tab that left
//! its window comes over the strip of another window of the same profile and
//! shows there as a guest tab, at the place where it would land, with the
//! other tabs making room as they do for a reorder; a release there lands it.
//!
//! Two roles, one process each. The *source* holds the drag: it asks the
//! window under the pointer where its strip is (`NeaDockProbe`), sends the
//! tab's face when the pointer is on that strip (Enter), keeps the target
//! told where the pointer is (a posted move, one at a time), and lands the tab
//! on a release (Commit). The *target* draws the guest, computes its place
//! from the pointer, and answers; it never trusts a place from outside, and a
//! guest nobody speaks for goes after `dock::GUEST_TTL_MS`.
//!
//! The guest is not a tab. It is one more entry in what the strip is laid out
//! from (`tab_infos`) and drawn as a held tab of the window's own strip
//! (`Motion::set_lift`); the tabs, the live tab, the session and every other
//! rule never see it. It never loads a page: nothing is navigated, nothing is
//! written to disk, and the title and the address of a private tab stay in
//! memory (the trace does not carry them either).

use std::{
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{ClientToScreen, ScreenToClient},
    System::DataExchange::COPYDATASTRUCT,
    UI::WindowsAndMessaging::{
        GetCursorPos, GetWindowRect, IsIconic, KillTimer, PostMessageW, SetTimer, WM_COPYDATA, WM_TIMER,
    },
};

use super::{App, with_app};
use crate::{
    dock::{self, Commit, Enter, GUEST_ID, MoveStep, Place, Slot},
    favicon,
    tab_groups::Drop,
    tabbar::{Lift, Rect, TabInfo},
    window_launch,
};

/// The source's tick while it holds a drag: the heartbeat, the answers that
/// came late, a target that went quiet.
const TIMER_DOCK: usize = 0x5B;
const TICK_MS: u32 = 100;
/// The target's look at its guest.
const TIMER_GUEST: usize = 0x5C;
/// Logical pixels off the strip where the pointer is still on it, once on.
const STRIP_MARGIN: i32 = 12;

fn hwnd_of(value: isize) -> HWND {
    HWND(value as *mut _)
}

fn ms_since(at: Instant) -> u64 {
    at.elapsed().as_millis() as u64
}

/// What the source knows of a window of its profile: where its strip is
/// (from the window's top left corner), when it was asked, and until when
/// it is not tried again.
#[derive(Default)]
struct Peer {
    strip: Option<[i32; 4]>,
    known: Option<Instant>,
    asked: Option<Instant>,
    refused_until: Option<Instant>,
}

/// The target that holds the tab as a guest now.
struct Docked {
    target: isize,
    strip: [i32; 4],
    /// The last move that was posted and not answered yet.
    awaiting: Option<Instant>,
    last_sent: Instant,
    last_point: (i32, i32),
}

/// The tab of another window in this window's strip.
struct Guest {
    sender: isize,
    label: String,
    initial: char,
    private: bool,
    pinned: bool,
    /// Where it is held, as a share of its width.
    grip: f32,
    icon: Option<Rc<favicon::Icon>>,
    place: Place,
    /// The pointer, screen px.
    point: (i32, i32),
    last_heard: Instant,
    entered: Instant,
    painted: bool,
}

#[derive(Default)]
struct Stats {
    /// Source: the time that Enter took, and the moves posted.
    enter_ms: f32,
    posted: u32,
    /// Source: the time that `dock_drive` took while the tab was a guest.
    drive_ms_max: f32,
    drive_ms_total: f32,
    drives: u32,
    /// Target: how long after the Enter the guest was on screen.
    painted_ms: f32,
    guests: u32,
}

#[derive(Default)]
pub(super) struct DockUi {
    // The source.
    docked: Option<Docked>,
    peers: HashMap<isize, Peer>,
    // The target.
    guest: Option<Guest>,
    closing: bool,
    stats: Stats,
}

impl DockUi {
    /// The window is going: it takes no guest from now on.
    pub(super) fn close(&mut self) {
        self.closing = true;
        self.guest = None;
    }
}

/// The messages of the protocol that come to the window. Returns None for
/// any other message.
pub(super) fn window_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if msg == WM_COPYDATA {
        return copy_data(wparam, lparam);
    }
    if msg == WM_TIMER {
        return match wparam.0 {
            TIMER_DOCK => {
                with_app(|app| app.dock_tick());
                Some(LRESULT(0))
            }
            TIMER_GUEST => {
                with_app(|app| app.dock_watchdog());
                Some(LRESULT(0))
            }
            _ => None,
        };
    }
    let sender = wparam.0 as isize;
    if msg == dock::probe_message() {
        with_app(|app| app.dock_probe(sender));
    } else if msg == dock::info_message() {
        with_app(|app| app.dock_info(sender, lparam.0));
    } else if msg == dock::ack_message() {
        with_app(|app| app.dock_ack(sender, lparam.0));
    } else if msg == dock::move_message() {
        // A busy window hears it again in a moment (a move is not lost: the
        // source waits for its answer).
        if with_app(|app| app.dock_move_message(sender, dock::unpack_point(lparam.0))).is_none() {
            super::retry_later(hwnd, msg, wparam, lparam);
        }
    } else if msg == dock::leave_message() {
        // A leave is never lost.
        if with_app(|app| app.dock_leave_message(sender)).is_none() {
            super::retry_later(hwnd, msg, wparam, lparam);
        }
    } else {
        return None;
    }
    Some(LRESULT(0))
}

/// Enter and Commit: the answer is 1 when the guest is in the strip, or the
/// tab is in the window; for a Commit that carried a picture it is 2 when the
/// window also owns the picture file (`dock::commit_answer`). A window that is
/// busy answers 0, and the source goes on as if the window were not Nea.
fn copy_data(wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if lparam.0 == 0 {
        return None;
    }
    let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
    let tag = data.dwData;
    if tag != dock::COPYDATA_ENTER && tag != dock::COPYDATA_COMMIT {
        return None;
    }
    // The size is checked before the slice is made: a count from another
    // process is never trusted (`window_launch::payload_ok`).
    if !window_launch::payload_ok(!data.lpData.is_null(), data.cbData, dock::MAX_BYTES) {
        return Some(LRESULT(0));
    }
    let bytes = unsafe { std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize) };
    let taken = if tag == dock::COPYDATA_ENTER {
        // The window that sent it is the one the payload names.
        dock::decode_enter(bytes)
            .filter(|e| e.sender == wparam.0 as isize)
            .and_then(|enter| with_app(|app| app.dock_enter(enter)))
            .map(|taken| if taken { dock::ANSWER_TAKEN } else { dock::ANSWER_REFUSED })
    } else {
        dock::decode_commit(bytes)
            .filter(|c| c.sender == wparam.0 as isize)
            .and_then(|commit| with_app(|app| app.dock_commit_message(commit)))
    };
    Some(LRESULT(taken.unwrap_or(dock::ANSWER_REFUSED)))
}

fn post(to: isize, msg: u32, wparam: usize, lparam: isize) {
    unsafe {
        let _ = PostMessageW(Some(hwnd_of(to)), msg, WPARAM(wparam), LPARAM(lparam));
    }
}

/// Deletes the picture file of a dock that the target does not own.
fn remove_look(file: Option<std::path::PathBuf>) {
    if let Some(file) = file {
        let _ = std::fs::remove_file(file);
    }
}

fn window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect).ok().map(|_| rect) }
}

/// The strip of a window on the screen, from its place in the window.
fn strip_on_screen(target: isize, rel: [i32; 4]) -> Option<Rect> {
    let w = window_rect(hwnd_of(target))?;
    Some(Rect::new(w.left + rel[0], w.top + rel[1], w.left + rel[2], w.top + rel[3]))
}

/// The label of a tab with this title and address, as `Tab::label` has it.
fn label_of(title: &str, url: &str) -> String {
    if !title.trim().is_empty() {
        return title.to_string();
    }
    let host = crate::omnibox::display_host(url);
    if host.is_empty() { "New tab".to_string() } else { host.to_string() }
}

/// The initial on the mark of a tab without an icon, as `Tab::initial` has it.
fn initial_of(title: &str, url: &str) -> char {
    crate::omnibox::display_host(url)
        .chars()
        .next()
        .or_else(|| title.chars().next())
        .unwrap_or('·')
        .to_ascii_uppercase()
}

/// Sends a `WM_COPYDATA` and waits: the target's answer, or None when it did
/// not answer in time (or the call failed).
fn send_copy_data(target: isize, sender: HWND, tag: usize, bytes: &[u8], timeout_ms: u32) -> Option<isize> {
    window_launch::send_copy_data(hwnd_of(target), sender, tag, bytes, timeout_ms)
}

// ---------- the source ----------

impl App {
    /// A tab was picked up: nothing is known of any window yet.
    pub(super) fn dock_begin(&mut self) {
        self.dock.docked = None;
        self.dock.peers.clear();
        self.dock.stats.posted = 0;
        self.dock.stats.drives = 0;
        self.dock.stats.drive_ms_max = 0.0;
        self.dock.stats.drive_ms_total = 0.0;
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_DOCK, TICK_MS, None);
        }
    }

    /// The pointer is let go (or the drag is over): the tick stops. A tab
    /// that is a guest stays one until the caller lands it or takes it back.
    pub(super) fn dock_stop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_DOCK);
        }
    }

    /// Whether the tab is a guest in another window, at this moment of the
    /// drag: it enters a window when the pointer is on its strip, keeps it
    /// told where the pointer is, and leaves it when the pointer is off its
    /// strip. Nothing here waits on another process but Enter, and that
    /// only when the window answered a probe a moment ago.
    pub(super) fn dock_drive(&mut self, dragged: u64) -> bool {
        let started = Instant::now();
        let docked = self.dock_step(dragged);
        if docked {
            let took = started.elapsed().as_secs_f32() * 1000.0;
            let stats = &mut self.dock.stats;
            stats.drives += 1;
            stats.drive_ms_total += took;
            stats.drive_ms_max = stats.drive_ms_max.max(took);
        }
        docked
    }

    fn dock_step(&mut self, dragged: u64) -> bool {
        let mut cursor = POINT::default();
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            return self.dock.docked.is_some();
        }
        let point = (cursor.x, cursor.y);
        let profile = crate::profile_launch::current();
        let margin = self.px(STRIP_MARGIN);
        if let Some(d) = &self.dock.docked {
            let target = d.target;
            let strip = strip_on_screen(target, d.strip);
            let alive = crate::profile_launch::is_window_of_profile(hwnd_of(target), profile);
            let Some(strip) = strip.filter(|_| alive) else {
                self.dock_leave("the window is gone");
                return false;
            };
            // Another window that came over the target takes the pointer from it.
            let top = crate::profile_launch::top_window_at(cursor, self.hwnd, self.solo_active().then_some(self.hwnd))
                .map(|hwnd| hwnd.0 as isize);
            if !dock::stays_docked(top, target) {
                self.dock_leave("another window is over the target");
                return false;
            }
            if !dock::inside(true, point, strip, margin) {
                self.dock_leave("the pointer left the strip");
                return false;
            }
            return self.dock_keep_told(point);
        }
        // The window on top under the pointer: this one counts where it lies
        // over another, unless it is the window that follows the tab.
        let Some(target) = crate::profile_launch::find_window_below(cursor, profile, self.hwnd, self.solo_active())
        else {
            return false;
        };
        let key = target.0 as isize;
        let now = Instant::now();
        let peer = self.dock.peers.entry(key).or_default();
        if dock::probe_due(peer.known.map(ms_since), peer.asked.map(ms_since)) {
            peer.asked = Some(now);
            post(key, dock::probe_message(), self.hwnd.0 as usize, 0);
        }
        let (Some(rel), true) = (peer.strip, peer.refused_until.is_none_or(|until| now >= until)) else {
            return false;
        };
        if !dock::info_fresh(peer.known.map(ms_since)) {
            return false;
        }
        let Some(strip) = strip_on_screen(key, rel) else { return false };
        if !dock::inside(false, point, strip, 0) {
            return false;
        }
        self.dock_enter_target(dragged, key, rel, point)
    }

    /// The target is told where the pointer is: at most one move is on its
    /// way, and the newest goes when it is answered. The target is given up
    /// when it does not answer in time.
    fn dock_keep_told(&mut self, point: (i32, i32)) -> bool {
        let Some(d) = &mut self.dock.docked else { return false };
        let step = dock::move_step(d.awaiting.map(ms_since), ms_since(d.last_sent), point != d.last_point);
        match step {
            MoveStep::Send => {
                post(d.target, dock::move_message(), self.hwnd.0 as usize, dock::pack_point(point.0, point.1));
                d.awaiting = Some(Instant::now());
                d.last_sent = Instant::now();
                d.last_point = point;
                self.dock.stats.posted += 1;
                true
            }
            MoveStep::Hold => true,
            MoveStep::Dead => {
                let target = d.target;
                self.dock_refuse(target);
                self.dock_leave("the window did not answer");
                false
            }
        }
    }

    fn dock_refuse(&mut self, target: isize) {
        let peer = self.dock.peers.entry(target).or_default();
        peer.refused_until = Some(Instant::now() + std::time::Duration::from_millis(dock::REFUSED_MS));
    }

    /// Sends the tab's face to the window whose strip the pointer is on. It
    /// answers 1 when the guest is in its strip.
    fn dock_enter_target(&mut self, dragged: u64, target: isize, strip: [i32; 4], point: (i32, i32)) -> bool {
        let Some(tab) = self.tabs.get(dragged) else { return false };
        let width = self.layout.items.iter().find(|i| i.id == dragged).map_or(0, |i| i.rect.width());
        let grip = match (self.split.press, width) {
            (Some((_, _, grip)), w) if w > 0 && !self.layout.vertical => (grip / w as f32 * 1000.0).round() as u32,
            _ => 500,
        };
        let enter = Enter {
            sender: self.hwnd.0 as isize,
            url: tab.url.clone(),
            title: tab.title.clone(),
            private: tab.private,
            pinned: tab.pinned && !tab.private,
            grip,
            x: point.0,
            y: point.1,
        };
        let Some(bytes) = dock::encode_enter(&enter) else {
            self.dock_refuse(target);
            return false;
        };
        let started = Instant::now();
        crate::diag::trace(|| {
            format!(
                "dock: the pointer is on a strip, asking it to take the tab (unix_ms {})",
                super::tear_ui::unix_ms()
            )
        });
        let answer = send_copy_data(target, self.hwnd, dock::COPYDATA_ENTER, &bytes, dock::ENTER_TIMEOUT_MS);
        let taken = answer == Some(dock::ANSWER_TAKEN);
        let took = started.elapsed().as_secs_f32() * 1000.0;
        self.dock.stats.enter_ms = took;
        // The window did not answer in time: it may make its guest when it gets
        // to the Enter, and nobody would speak for it. It is told to drop it.
        if dock::leave_after_enter(answer) {
            post(target, dock::leave_message(), self.hwnd.0 as usize, 0);
        }
        if !taken {
            crate::diag::trace(|| format!("dock: the window did not take the tab ({took:.1} ms)"));
            self.dock_refuse(target);
            return false;
        }
        crate::diag::trace(|| {
            format!(
                "dock: the tab is a guest in another window, entered in {took:.1} ms (unix_ms {})",
                super::tear_ui::unix_ms()
            )
        });
        let now = Instant::now();
        self.dock.docked = Some(Docked { target, strip, awaiting: None, last_sent: now, last_point: point });
        true
    }

    /// The tab is not a guest any more: the target is told, and takes its
    /// guest away.
    pub(super) fn dock_leave(&mut self, why: &str) {
        let Some(d) = self.dock.docked.take() else { return };
        post(d.target, dock::leave_message(), self.hwnd.0 as usize, 0);
        crate::diag::trace(|| {
            format!("dock: the tab left the guest place ({why}) (unix_ms {})", super::tear_ui::unix_ms())
        });
    }

    /// The drag ends with no drop (Escape, the mouse taken): a guest goes.
    pub(super) fn dock_cancel(&mut self) {
        self.dock_leave("the drag was cancelled");
    }

    /// The pointer is let go over the strip where the tab is a guest: the
    /// tab goes to that window, at the place of the guest. True when the
    /// window took it (the caller removes the tab from this one); false when
    /// the tab was not a guest, or the window did not answer in time (then
    /// the tab stays here and the release goes on as if it were not).
    pub(super) fn dock_commit(&mut self, dragged: u64, screen: POINT) -> bool {
        let Some(d) = self.dock.docked.take() else { return false };
        let Some(mut tab) = self.tab_transfer(dragged) else {
            post(d.target, dock::leave_message(), self.hwnd.0 as usize, 0);
            return false;
        };
        if let Some((x, y)) = self.scroll_read() {
            (tab.scroll_x, tab.scroll_y) = (x, y);
        }
        // The window shows the picture of the page until the page paints, as a
        // window opened by a tear does: a file with a name used once, never for
        // a private tab.
        let look = if tab.private { None } else { self.write_tear_look() };
        let name = look.as_ref().and_then(|p| p.file_name()).and_then(|n| n.to_str()).map(str::to_string);
        let commit = Commit { sender: self.hwnd.0 as isize, tab, x: screen.x, y: screen.y, look: name };
        let Some(bytes) = dock::encode_commit(&commit) else {
            post(d.target, dock::leave_message(), self.hwnd.0 as usize, 0);
            remove_look(look);
            return false;
        };
        let started = Instant::now();
        let answer = send_copy_data(d.target, self.hwnd, dock::COPYDATA_COMMIT, &bytes, dock::COMMIT_TIMEOUT_MS);
        let took = started.elapsed().as_secs_f32() * 1000.0;
        let taken = matches!(answer, Some(dock::ANSWER_TAKEN | dock::ANSWER_TAKEN_WITH_LOOK));
        if !taken {
            // Whatever the window did, its guest goes.
            post(d.target, dock::leave_message(), self.hwnd.0 as usize, 0);
        }
        // The file is the window's only when it says so: a refusal, a window
        // that did not answer in time and a version that does not know the
        // picture all leave it here.
        if dock::source_deletes_look(answer.unwrap_or(dock::ANSWER_REFUSED)) {
            remove_look(look);
        }
        crate::diag::trace(|| {
            format!(
                "dock: the tab {} the window it was a guest of in {took:.1} ms (unix_ms {})",
                if taken { "landed in" } else { "was not taken by" },
                super::tear_ui::unix_ms()
            )
        });
        taken
    }

    /// `NeaDockInfo`: the window we asked says where its strip is, or that
    /// it takes no tab. Only a window we asked counts.
    pub(super) fn dock_info(&mut self, target: isize, packed: isize) {
        let profile = crate::profile_launch::current();
        let Some(peer) = self.dock.peers.get_mut(&target) else { return };
        if peer.asked.is_none() || !crate::profile_launch::is_window_of_profile(hwnd_of(target), profile) {
            return;
        }
        peer.known = Some(Instant::now());
        peer.strip = dock::unpack_rect(packed);
        if peer.strip.is_none() {
            self.dock_refuse(target);
        }
        self.dock_tick();
    }

    /// `NeaDockAck`: the target heard the last move. With a guest still
    /// there, the newest place goes now; with none, it dropped the guest.
    pub(super) fn dock_ack(&mut self, target: isize, state: isize) {
        let Some(d) = &mut self.dock.docked else { return };
        if d.target != target {
            return;
        }
        d.awaiting = None;
        if state == 0 {
            self.dock_refuse(target);
            self.dock_leave("the window dropped the guest");
        }
        self.dock_tick();
    }

    /// The source's tick: what only time changes (a heartbeat, an answer
    /// that came late) is looked at, and the proxy or the window follows what
    /// it says.
    pub(super) fn dock_tick(&mut self) {
        let Some(dragged) = self.drag.filter(|_| self.split.held) else {
            self.dock_stop();
            return;
        };
        // The mouse is not this window's: a menu took it inside a call of the
        // app, and no message said so. The drag is over, with nothing dropped.
        // (The button itself is not read here: a touch or a pen has no key.)
        if self.drag_orphaned(true) {
            self.abort_drag("the tick found no mouse capture", true);
            return;
        }
        if self.solo_active() {
            self.solo_or_dock(dragged);
        } else if self.split.in_tear() {
            self.tear_or_dock(dragged, 0, 0);
        } else if self.dock.docked.is_some() {
            self.dock_leave("the tab is not torn any more");
        }
    }

    /// Phase `Tear`: the tab is a guest, and the proxy is out of sight, or
    /// it is not, and the proxy follows the pointer.
    pub(super) fn tear_or_dock(&mut self, dragged: u64, x: i32, y: i32) {
        if self.dock_drive(dragged) {
            self.tear_park();
        } else {
            self.tear_follow(dragged, x, y);
        }
    }

    /// The window that moves with its only tab: it is out of sight while the
    /// tab is a guest, and under the pointer otherwise.
    pub(super) fn solo_or_dock(&mut self, dragged: u64) {
        // A tab came to the window while it was out of sight: it is not a window
        // with one tab any more, and it comes back at once.
        if self.solo_gained_tab() {
            return;
        }
        if self.dock_drive(dragged) {
            self.solo_park();
        } else {
            self.solo_follow();
        }
    }

    // ---------- the target ----------

    /// Why this window takes no tab now, if it does not: it cannot show a
    /// strip (locked, full screen, minimized, no strip), it is busy with a
    /// drag of its own, or it is closing.
    fn dock_refusal(&self) -> Option<&'static str> {
        if self.dock.closing {
            Some("closing")
        } else if self.locked() {
            Some("locked")
        } else if self.fullscreen.on() {
            Some("full screen")
        } else if unsafe { IsIconic(self.hwnd) }.as_bool() {
            Some("minimized")
        } else if crate::profile_launch::is_cloaked(self.hwnd) {
            Some("on another desktop")
        } else if self.torn.expects_tab() {
            Some("waiting for its own tab")
        } else if self.session_held() {
            // The tab would live only in memory: nothing is written over a file that cannot be read.
            Some("its file of tabs is held")
        } else if self.drag.is_some() {
            Some("a drag of its own")
        } else if super::frame_ui::in_size_move() {
            Some("being moved or resized")
        } else if self.dock_strip().width() <= 0 || self.dock_strip().height() <= 0 {
            Some("no strip")
        } else {
            None
        }
    }

    /// `NeaDockProbe`: says where the strip is, or that it takes no tab.
    pub(super) fn dock_probe(&mut self, sender: isize) {
        let profile = crate::profile_launch::current();
        let from = hwnd_of(sender);
        if sender <= 0 || from == self.hwnd || !crate::profile_launch::is_window_of_profile(from, profile) {
            return;
        }
        let packed = if self.dock_refusal().is_some() {
            0
        } else {
            self.strip_in_window().and_then(dock::pack_rect).unwrap_or(0)
        };
        post(sender, dock::info_message(), self.hwnd.0 as usize, packed);
    }

    /// Where a tab can dock: the tabs' row of a top strip (its toolbar is
    /// under it and takes no tab), or the whole column of a side strip.
    fn dock_strip(&self) -> Rect {
        let s = self.layout.strip;
        if self.layout.vertical {
            return s;
        }
        Rect::new(s.left, s.top, s.right, self.layout.tab_row.clamp(s.top, s.bottom))
    }

    /// The strip in px from the top left corner of the window.
    fn strip_in_window(&self) -> Option<[i32; 4]> {
        let window = window_rect(self.hwnd)?;
        let mut origin = POINT::default();
        unsafe {
            if !ClientToScreen(self.hwnd, &mut origin).as_bool() {
                return None;
            }
        }
        let (dx, dy) = (origin.x - window.left, origin.y - window.top);
        let s = self.dock_strip();
        Some([dx + s.left, dy + s.top, dx + s.right, dy + s.bottom])
    }

    fn strip_slots(&self) -> Vec<Slot> {
        self.tabs.tabs.iter().map(|t| Slot { pinned: t.pinned, group: t.group }).collect()
    }

    /// The pointer's place on the strip, in the window: where the guest goes
    /// when the pointer is `point` (screen px). None off the tabs.
    fn guest_place_at(&self, point: (i32, i32), guest: Option<Place>, pinned: bool) -> Option<Place> {
        let mut at = POINT { x: point.0, y: point.1 };
        unsafe {
            if !ScreenToClient(self.hwnd, &mut at).as_bool() {
                return None;
            }
        }
        // A top strip reads the pointer along the tabs' row, wherever on the
        // row's height it is (the air above and under the tabs counts).
        if !self.layout.vertical {
            at.y = self.layout.tab_row / 2;
        }
        let over: Drop = self.layout.drop_at(at.x, at.y)?;
        Some(dock::place(&self.strip_slots(), guest, pinned, over))
    }

    /// Enter: the tab of another window comes over the strip. True when the
    /// guest is in it.
    pub(super) fn dock_enter(&mut self, enter: Enter) -> bool {
        let profile = crate::profile_launch::current();
        let from = hwnd_of(enter.sender);
        if from == self.hwnd || !crate::profile_launch::is_window_of_profile(from, profile) {
            return false;
        }
        if let Some(why) = self.dock_refusal() {
            crate::diag::trace(|| format!("dock: refused a guest ({why})"));
            return false;
        }
        // One guest at a time; a source that went quiet gives way.
        if let Some(g) = &self.dock.guest
            && g.sender != enter.sender
            && !dock::guest_expired(
                ms_since(g.last_heard),
                crate::profile_launch::is_window_of_profile(hwnd_of(g.sender), profile),
            )
        {
            crate::diag::trace(|| "dock: refused a guest (another is here)".to_string());
            return false;
        }
        // A window that cannot make a private view takes no private tab.
        if enter.private && self.engine.private_hint().is_some() {
            crate::diag::trace(|| "dock: refused a guest (no private tabs here)".to_string());
            return false;
        }
        let point = (enter.x, enter.y);
        let icon = if enter.private { None } else { favicon::for_url(&enter.url) };
        let tabs = self.tabs.tabs.len();
        // The same source enters again: the strip is as it was, then.
        if self.dock.guest.take().is_some() {
            self.motion.forget(GUEST_ID);
            self.lay_out();
        }
        // Where it lands: on the strip as it is, with no guest yet.
        let place = self
            .guest_place_at(point, None, enter.pinned)
            .unwrap_or(Place { index: if enter.pinned { 0 } else { tabs }, group: None });
        let now = Instant::now();
        self.dock.guest = Some(Guest {
            sender: enter.sender,
            label: label_of(&enter.title, &enter.url),
            initial: initial_of(&enter.title, &enter.url),
            private: enter.private,
            pinned: enter.pinned,
            grip: enter.grip as f32 / 1000.0,
            icon,
            place,
            point,
            last_heard: now,
            entered: now,
            painted: false,
        });
        self.dock.stats.guests += 1;
        self.lay_out();
        self.guest_lift();
        self.invalidate_strip();
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_GUEST, dock::WATCHDOG_MS, None);
        }
        crate::diag::trace(|| {
            format!("dock: a guest is in the strip at place {} (unix_ms {})", place.index, super::tear_ui::unix_ms())
        });
        true
    }

    /// `NeaDockMove`: the pointer moved: the guest goes where it would land.
    pub(super) fn dock_move_message(&mut self, sender: isize, point: Option<(i32, i32)>) {
        let mine = dock::same_sender(self.dock.guest.as_ref().map(|g| g.sender), sender);
        if !mine {
            // Not the guest's source: if it is a window of this profile it
            // is told that there is no guest for it.
            let profile = crate::profile_launch::current();
            if sender > 0 && crate::profile_launch::is_window_of_profile(hwnd_of(sender), profile) {
                post(sender, dock::ack_message(), self.hwnd.0 as usize, 0);
            }
            return;
        }
        if let Some(point) = point {
            self.guest_move(point);
        }
        if let Some(g) = &mut self.dock.guest {
            g.last_heard = Instant::now();
        }
        post(sender, dock::ack_message(), self.hwnd.0 as usize, 1);
    }

    fn guest_move(&mut self, point: (i32, i32)) {
        let Some(g) = &self.dock.guest else { return };
        let (place, pinned) = (g.place, g.pinned);
        let moved = self.guest_place_at(point, Some(place), pinned).filter(|p| *p != place);
        if let Some(g) = &mut self.dock.guest {
            g.point = point;
            if let Some(p) = moved {
                g.place = p;
            }
        }
        if moved.is_some() {
            self.lay_out();
        }
        self.guest_lift();
        self.invalidate_strip();
    }

    /// The guest is raised on its card and follows the pointer along the
    /// strip, as a held tab of the window's own strip does (`hold_tab`).
    fn guest_lift(&mut self) {
        let Some(g) = &self.dock.guest else { return };
        let Some(item) = self.layout.items.iter().find(|i| i.id == GUEST_ID) else { return };
        let vertical = self.layout.vertical;
        // A pinned tile of the column sits in a grid: it is not lifted.
        if vertical && item.pinned {
            return;
        }
        let row =
            |i: &crate::tabbar::Item| if vertical { (i.rect.top, i.rect.bottom) } else { (i.rect.left, i.rect.right) };
        let peers = self.layout.items.iter().filter(|i| !i.hidden && (!vertical || !i.pinned));
        let (lo, hi) = peers.map(row).fold((i32::MAX, i32::MIN), |(lo, hi), (a, b)| (lo.min(a), hi.max(b)));
        let (start, end) = row(item);
        let mut at = POINT { x: g.point.0, y: g.point.1 };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut at);
        }
        let pointer = if vertical { at.y } else { at.x } as f32;
        let size = (end - start) as f32;
        let grip = if vertical { 12.0 * self.scale } else { g.grip * size };
        let lift = Lift {
            id: GUEST_ID,
            at: dock::lift_start(pointer, grip, lo as f32, hi as f32, size),
            vertical,
            out: false,
        };
        if self.motion.lift() != Some(lift) {
            self.motion.set_lift(Some(lift));
        }
    }

    /// `NeaDockLeave`: the source took the tab away from the strip.
    pub(super) fn dock_leave_message(&mut self, sender: isize) {
        if dock::same_sender(self.dock.guest.as_ref().map(|g| g.sender), sender) {
            self.dock_drop("the tab left");
        }
    }

    /// The guest goes, and the strip is as it was: its tabs close the gap.
    fn dock_drop(&mut self, why: &str) {
        if self.dock.guest.take().is_none() {
            return;
        }
        self.motion.forget(GUEST_ID);
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_GUEST);
        }
        self.lay_out();
        self.invalidate_strip();
        crate::diag::trace(|| format!("dock: the guest is gone ({why}) (unix_ms {})", super::tear_ui::unix_ms()));
    }

    /// The target's look at its guest: one whose source is gone or silent
    /// goes (`dock::guest_expired`).
    pub(super) fn dock_watchdog(&mut self) {
        let Some(g) = &self.dock.guest else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_GUEST);
            }
            return;
        };
        let profile = crate::profile_launch::current();
        let alive = crate::profile_launch::is_window_of_profile(hwnd_of(g.sender), profile);
        if dock::guest_expired(ms_since(g.last_heard), alive) {
            self.dock_drop(if alive { "its source went silent" } else { "its source is gone" });
        }
    }

    /// Commit: the tab lands at the place of the guest, becomes the live tab,
    /// and the window comes to the front. The guest becomes the tab in its
    /// slot: nothing moves.
    ///
    /// The answer (`dock::commit_answer`) says whether the tab is here and
    /// whether this window owns the picture file of the commit: it shows it
    /// over the tab's page until the page paints, and deletes it on every path.
    pub(super) fn dock_commit_message(&mut self, commit: Commit) -> isize {
        if !dock::same_sender(self.dock.guest.as_ref().map(|g| g.sender), commit.sender) {
            return dock::ANSWER_REFUSED;
        }
        if self.dock_refusal().is_some() {
            self.dock_drop("it cannot take the tab now");
            return dock::ANSWER_REFUSED;
        }
        // The place at the release point, then the guest's own: the last move may not be here yet.
        self.guest_move((commit.x, commit.y));
        let Some(guest) = self.dock.guest.take() else { return dock::ANSWER_REFUSED };
        let tab = commit.tab;
        let before = self.tabs.active;
        let id = if guest.private {
            self.tabs.insert_private(&tab.url, None)
        } else {
            self.tabs.insert(&tab.url, &tab.title, guest.pinned, None)
        };
        if let Some(inserted) = self.tabs.get_mut(id) {
            inserted.muted = tab.muted;
        }
        self.scrolls.left(id, &tab.url, tab.scroll_x, tab.scroll_y);
        self.tabs.move_to(id, guest.place.index);
        if !guest.pinned
            && let Some(group) = guest.place.group.filter(|g| self.tabs.group(*g).is_some())
            && let Some(inserted) = self.tabs.get_mut(id)
        {
            inserted.group = Some(group);
        }
        self.tabs.normalize_groups();
        self.tabs.select(id);
        // The tab is in this window's file, on disk, before the source hears
        // "taken": the source drops its tab on that word (and may close at once:
        // the last tab of a window goes with it), so the tab must not live only
        // in memory. A file that cannot be written means the tab is not taken:
        // it is made again as it was, and the source keeps it.
        let saved = Instant::now();
        if let Err(why) = self.save_session_flushed(Duration::from_millis(dock::SAVE_BEFORE_ANSWER_MS)) {
            crate::diag::trace(|| format!("dock: the tab is not taken, its file did not reach the disk: {why}"));
            self.undo_transferred(id, before);
            self.motion.set_lift(None);
            self.motion.forget(GUEST_ID);
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_GUEST);
            }
            self.lay_out();
            self.invalidate_strip();
            return dock::ANSWER_REFUSED;
        }
        crate::diag::trace(|| {
            format!("dock: the tab is on disk before the answer ({} ms)", saved.elapsed().as_millis())
        });
        // The strip draws the tab where the guest was.
        self.motion.set_lift(None);
        self.motion.rename(GUEST_ID, id);
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_GUEST);
        }
        self.relayout();
        self.focus_page();
        // The picture of the page stands over it until it paints (a private
        // tab has none: the source never writes one, and one that came is
        // deleted).
        let had_look = commit.look.is_some();
        if let Some(name) = &commit.look {
            self.show_dock_look(name, guest.private);
        }
        crate::profile_launch::come_forward(self.hwnd);
        crate::diag::trace(|| format!("dock: the guest became a tab (unix_ms {})", super::tear_ui::unix_ms()));
        dock::commit_answer(true, had_look)
    }

    // ---------- what the strip draws ----------

    /// The guest's entry among the strip's tabs, at its place.
    pub(super) fn guest_info(&self) -> Option<(usize, TabInfo<'_>)> {
        let g = self.dock.guest.as_ref()?;
        let info = TabInfo {
            id: GUEST_ID,
            label: &g.label,
            initial: g.initial,
            pinned: g.pinned,
            asleep: false,
            loading: false,
            private: g.private,
            icon: g.icon.clone(),
            group: g.place.group,
            address: None,
        };
        Some((g.place.index, info))
    }

    /// The tab that the strip draws as the live one: the guest while it is
    /// here (it is the tab that the person holds), else the window's own.
    pub(super) fn strip_active(&self) -> Option<u64> {
        if self.dock.guest.is_some() { Some(GUEST_ID) } else { self.tabs.active }
    }

    /// The first paint with the guest in it: how long the pointer took to
    /// make it appear.
    pub(super) fn dock_painted(&mut self) {
        let Some(g) = self.dock.guest.as_mut().filter(|g| !g.painted) else { return };
        g.painted = true;
        let ms = g.entered.elapsed().as_secs_f32() * 1000.0;
        self.dock.stats.painted_ms = ms;
        crate::diag::trace(|| {
            format!("dock: the guest is on screen {ms:.1} ms after the enter (unix_ms {})", super::tear_ui::unix_ms())
        });
    }

    /// For the script control: both roles, and no title or address.
    pub(super) fn dock_state(&self) -> serde_json::Value {
        let s = &self.dock.stats;
        serde_json::json!({
            "guest": self.dock.guest.as_ref().map(|g| serde_json::json!({
                "index": g.place.index,
                "group": g.place.group,
                "pinned": g.pinned,
                "private": g.private,
                "silent_ms": ms_since(g.last_heard),
                "painted": g.painted,
                "rect": self.layout.items.iter().find(|i| i.id == GUEST_ID).map(|i| [i.rect.left, i.rect.top, i.rect.right, i.rect.bottom]),
            })),
            "strip": [self.dock_strip().left, self.dock_strip().top, self.dock_strip().right, self.dock_strip().bottom],
            "active_drawn": self.strip_active(),
            "docked": self.dock.docked.as_ref().map(|d| serde_json::json!({
                "target": d.target,
                "awaiting": d.awaiting.is_some(),
            })),
            "peers": self.dock.peers.len(),
            "enter_ms": s.enter_ms,
            "posted": s.posted,
            "drives": s.drives,
            "drive_ms_max": s.drive_ms_max,
            "drive_ms_total": s.drive_ms_total,
            "painted_ms": s.painted_ms,
            "guests": s.guests,
        })
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../../tests/unit/app/dock_ui.rs"]
#[rustfmt::skip]
mod tests;
