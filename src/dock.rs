//! Docking a tab that left its window onto the strip of another window of the
//! same profile, as in Chrome: the rules that have no window in them. The
//! window side is `app/dock_ui.rs`.
//!
//! Two processes talk (each Nea window is a process). The window that holds
//! the drag is the *source*: it holds the mouse capture and decides. The
//! window under the pointer is the *target*: it draws the guest tab and
//! answers. A target that does not know these messages (an older version)
//! never answers, and the source goes on as if the window were not Nea.
//!
//! | Message | From | How | Carries |
//! |---|---|---|---|
//! | `NeaDockProbe` | source | posted | `wParam`: the source's window |
//! | `NeaDockInfo` | target | posted | `wParam`: its window, `lParam`: its strip, or 0 (refuses) |
//! | Enter (`NEAD`) | source | `WM_COPYDATA`, waits 250 ms at most | `Enter` |
//! | `NeaDockMove` | source | posted, one at a time | `wParam`: source, `lParam`: the pointer |
//! | `NeaDockAck` | target | posted | `wParam`: its window, `lParam`: 1 guest still here, 0 gone |
//! | `NeaDockLeave` | source | posted | `wParam`: the source's window |
//! | Commit (`NEAC`) | source | `WM_COPYDATA`, waits 2 s at most | `Commit` |
//!
//! A Commit also carries the bare name of a picture file of the page (in the
//! profile's `looks` folder; none for a private tab) that the target shows over
//! the tab's page until it paints. The target answers 2 when it took the tab and
//! owns that file (it deletes it on every path); any other answer (1 from an
//! older version, 0, or none in time) leaves the file to the source.
//!
//! The target computes the guest's place itself, from the pointer; nothing
//! that crosses the process boundary says where the guest goes. A guest
//! never loads a page: nothing is navigated before the commit.

use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use windows::{Win32::UI::WindowsAndMessaging::RegisterWindowMessageW, core::w};

use crate::{
    tab_groups::Drop,
    tabbar::Rect,
    window_launch::{self, TabTransfer},
};

// The messages pack a point or a rectangle in the 64 bits of an `LPARAM`.
const _: () = assert!(isize::BITS == 64);

/// The id that the guest has in the strip: no tab ever gets it (ids count up
/// from 1), and it is not the + button's (`u64::MAX`).
pub const GUEST_ID: u64 = u64::MAX - 1;

/// `WM_COPYDATA` tag of the Enter message ("NEAD") and of the Commit ("NEAC").
pub const COPYDATA_ENTER: usize = 0x4E45_4144;
pub const COPYDATA_COMMIT: usize = 0x4E45_4143;
/// An upper bound on the payload of either, from another process.
pub const MAX_BYTES: usize = 64 * 1024;
/// The farthest that a screen coordinate goes (as `window_launch::parse_point`).
const COORD_LIMIT: i32 = 64_000;

/// How long the source waits for the target to take the Enter, ms. The target
/// answered a probe just before, so it is not hung: this bounds the time that
/// a busy one can hold the drag.
pub const ENTER_TIMEOUT_MS: u32 = 250;
/// How long the source waits for the target to make the tab, ms.
pub const COMMIT_TIMEOUT_MS: u32 = 2000;
/// How long the target waits for its file of tabs to reach the disk before it
/// answers "taken", ms. A quarter of `COMMIT_TIMEOUT_MS`: the rest is for the
/// tab to be made and for the answer to go back. When the write does not
/// finish or fails, the tab is still taken (the source has already let it
/// go), and the reason is traced.
pub const SAVE_BEFORE_ANSWER_MS: u64 = 500;
/// The source posts the pointer again after this long with no move, ms: the
/// target hears it is still being dragged.
pub const HEARTBEAT_MS: u64 = 200;
/// The source waits this long for the answer to a move, ms; after it the
/// target is taken as gone and the guest leaves.
pub const ACK_TIMEOUT_MS: u64 = 1000;
/// The target drops a guest that heard nothing from its source for this
/// long, ms (the source's process died, or its window).
pub const GUEST_TTL_MS: u64 = 1500;
/// How often the target looks at its guest, ms.
pub const WATCHDOG_MS: u32 = 250;
/// What the source knows of a window's strip is asked again after this
/// long, ms; a probe that has no answer is not asked again before
/// `PROBE_RETRY_MS`.
pub const INFO_MAX_AGE_MS: u64 = 3000;
pub const PROBE_RETRY_MS: u64 = 500;
/// A window that refused, or did not answer, is not tried again for this
/// long, ms.
pub const REFUSED_MS: u64 = 1000;

// ---------- the names of the messages ----------

macro_rules! message {
    ($name:ident, $text:expr) => {
        pub fn $name() -> u32 {
            static MESSAGE: OnceLock<u32> = OnceLock::new();
            *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!($text)) })
        }
    };
}
message!(probe_message, "NeaDockProbe");
message!(info_message, "NeaDockInfo");
message!(move_message, "NeaDockMove");
message!(ack_message, "NeaDockAck");
message!(leave_message, "NeaDockLeave");

// ---------- the place of the guest ----------

/// What the place of a guest needs to know of each tab of the strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub pinned: bool,
    pub group: Option<u64>,
}

/// Where a guest stands in the strip: its index among the tabs with the
/// guest in them, and the group that it joins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub index: usize,
    pub group: Option<u64>,
}

/// Where the guest goes when the pointer is `over` the strip, as
/// `Layout::drop_at` says, with the same rules as a tab that moves along its
/// own strip (`TabList::drop_tab`): over a tab it takes the place of that
/// tab and its group, over a group's label it goes right before that group,
/// past the last tab it goes to the end, out of any group. A pinned guest
/// stays among the pinned tabs, and one that is not never lands among them.
///
/// `tabs` are the strip's own tabs, the guest not in them. `guest` is where
/// it stands now, or None when it is not in the strip yet: `over` is read
/// on the strip as it is drawn, so with the guest in it.
pub fn place(tabs: &[Slot], guest: Option<Place>, pinned: bool, over: Drop) -> Place {
    let mut shown: Vec<Slot> = tabs.to_vec();
    if let Some(g) = guest {
        shown.insert(g.index.min(shown.len()), Slot { pinned, group: g.group });
    }
    let own = guest.map(|g| g.index.min(tabs.len()));
    let mut at = match (over, own) {
        (Drop::Tab(i), _) => {
            let i = i.min(shown.len().saturating_sub(1));
            Place { index: i, group: shown.get(i).and_then(|t| t.group) }
        }
        (Drop::End, _) => Place { index: tabs.len(), group: None },
        (Drop::BeforeGroup(group), own) => match shown.iter().position(|t| t.group == Some(group)) {
            Some(first) => {
                let index = match own {
                    Some(own) if own < first => first - 1,
                    _ => first,
                };
                Place { index, group: None }
            }
            // A group that is not there: the guest stays where it is.
            None => guest.unwrap_or(Place { index: tabs.len(), group: None }),
        },
    };
    let pinned_tabs = tabs.iter().filter(|t| t.pinned).count();
    if pinned {
        at.index = at.index.min(pinned_tabs);
        at.group = None;
    } else {
        at.index = at.index.clamp(pinned_tabs, tabs.len());
    }
    at
}

/// Where a guest's leading edge is, `pointer` along the strip less `grip`
/// (how far in the tab the person holds it), kept within the tabs'
/// extent (`lo` to `hi`) for a tab `size` long: as a held tab of the strip's
/// own window (`split_ui::hold_tab`).
pub fn lift_start(pointer: f32, grip: f32, lo: f32, hi: f32, size: f32) -> f32 {
    (pointer - grip).clamp(lo, (hi - size).max(lo))
}

// ---------- the source: in and out of the strip ----------

/// Whether the pointer is on the strip `strip` (screen px), with the
/// hysteresis of the held tab (`split_ui::pulled_out`): it enters only when
/// it is on the strip, and it stays in until it is more than `margin` px
/// off it, so that the edge does not make the guest flicker.
pub fn inside(was_in: bool, (x, y): (i32, i32), strip: Rect, margin: i32) -> bool {
    if strip.width() <= 0 || strip.height() <= 0 {
        return false;
    }
    let m = if was_in { margin.max(0) } else { 0 };
    x >= strip.left - m && x < strip.right + m && y >= strip.top - m && y < strip.bottom + m
}

/// What the source does with the pointer's last place while the tab is a
/// guest: post it, wait, or give the target up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveStep {
    Send,
    Hold,
    /// The target did not answer the last move in time.
    Dead,
}

/// At most one move is on its way (`awaiting_ms`: how long since the last
/// one was posted, while it is not answered). With none: a new place is
/// posted at once, and the same place again as a heartbeat after
/// `HEARTBEAT_MS`. The source never waits on the target: a move not
/// answered yet holds the next one back, and it is the newest that goes.
pub fn move_step(awaiting_ms: Option<u64>, since_sent_ms: u64, moved: bool) -> MoveStep {
    match awaiting_ms {
        Some(waited) if waited >= ACK_TIMEOUT_MS => MoveStep::Dead,
        Some(_) => MoveStep::Hold,
        None if moved || since_sent_ms >= HEARTBEAT_MS => MoveStep::Send,
        None => MoveStep::Hold,
    }
}

/// Whether the source asks a window for its strip now. `known_ms`: the age
/// of the answer it has; `asked_ms`: how long since it asked last.
pub fn probe_due(known_ms: Option<u64>, asked_ms: Option<u64>) -> bool {
    if asked_ms.is_some_and(|ago| ago < PROBE_RETRY_MS) {
        return false;
    }
    !info_fresh(known_ms)
}

/// Whether the source tells the target to drop its guest after an Enter: the
/// target did not answer in time (`answer` None), so the source stopped waiting
/// and the target may still make the guest when it gets to the message, a guest
/// that nobody speaks for. Any answer (taken or refused) says what the target
/// did, and needs no word.
pub fn leave_after_enter(answer: Option<isize>) -> bool {
    answer.is_none()
}

/// Whether the tab stays a guest of `target`: the window on top at the pointer
/// is still that window. Another window that came over it (a window of the
/// profile or of another program) takes the pointer from it.
pub fn stays_docked(top: Option<isize>, target: isize) -> bool {
    top == Some(target)
}

/// Whether the answer to a probe is recent enough to enter on. A window that
/// has not answered lately may be frozen, and an Enter waits on its window
/// (up to `ENTER_TIMEOUT_MS`): it is given none.
pub fn info_fresh(known_ms: Option<u64>) -> bool {
    known_ms.is_some_and(|age| age < INFO_MAX_AGE_MS)
}

// ---------- the target: the guest that nobody speaks for ----------

/// Whether the target drops its guest: its source is gone (`sender_alive`
/// false: the window does not exist, or is not a window of this profile) or
/// has been silent for `GUEST_TTL_MS`. The source posts a move at least
/// every `HEARTBEAT_MS`, so a source that lives is never silent that long.
pub fn guest_expired(silent_ms: u64, sender_alive: bool) -> bool {
    !sender_alive || silent_ms >= GUEST_TTL_MS
}

/// Whether a message is from the source that the guest came from.
pub fn same_sender(entered: Option<isize>, sender: isize) -> bool {
    sender > 0 && entered == Some(sender)
}

// ---------- packing into the parameters of a message ----------

/// A screen point in an `LPARAM`: `x` in the low 32 bits, `y` in the high.
pub fn pack_point(x: i32, y: i32) -> isize {
    (((y as u32 as u64) << 32) | x as u32 as u64) as isize
}

/// The point, or None when it is not a screen point (beyond `COORD_LIMIT`).
pub fn unpack_point(value: isize) -> Option<(i32, i32)> {
    let v = value as u64;
    let (x, y) = (v as u32 as i32, (v >> 32) as u32 as i32);
    sane_point(x, y).then_some((x, y))
}

/// A strip, in px from the top left corner of the window, in an `LPARAM`:
/// `left`, `top`, `right`, `bottom` of 16 bits each. None when it does not
/// fit or is empty (an `LPARAM` of 0 is a refusal).
pub fn pack_rect([left, top, right, bottom]: [i32; 4]) -> Option<isize> {
    let fits = |v: i32| (0..=0xFFFF).contains(&v);
    if ![left, top, right, bottom].into_iter().all(fits) || right <= left || bottom <= top {
        return None;
    }
    Some((left as u64 | (top as u64) << 16 | (right as u64) << 32 | (bottom as u64) << 48) as isize)
}

pub fn unpack_rect(value: isize) -> Option<[i32; 4]> {
    let v = value as u64;
    let part = |shift: u32| ((v >> shift) & 0xFFFF) as i32;
    let rect = [part(0), part(16), part(32), part(48)];
    (rect[2] > rect[0] && rect[3] > rect[1]).then_some(rect)
}

// ---------- what crosses in a `WM_COPYDATA` ----------

/// The tab at the moment it becomes a guest: what its tab shows and nothing
/// of the page (no scroll, no mute).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enter {
    /// The source's window.
    pub sender: isize,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub pinned: bool,
    /// Where the person holds the tab, in thousandths of its width.
    #[serde(default)]
    pub grip: u32,
    /// The pointer, screen px.
    pub x: i32,
    pub y: i32,
}

/// The release over the strip: the whole tab (its URL again, its scroll and
/// its mute), the pointer, and the bare name of the picture file of the page
/// (in the profile's `looks` folder) that the window shows until the page
/// paints. An older window ignores the name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub sender: isize,
    pub tab: TabTransfer,
    pub x: i32,
    pub y: i32,
    #[serde(default)]
    pub look: Option<String>,
}

/// What the target answers to a Commit (the `WM_COPYDATA` result).
pub const ANSWER_REFUSED: isize = 0;
/// The tab is in the window. Any version says it; the picture file, if there
/// was one, is still the source's to delete.
pub const ANSWER_TAKEN: isize = 1;
/// The tab is in the window and the window owns the picture file: it deletes
/// it whatever happens next. Only a version that knows the picture says it.
pub const ANSWER_TAKEN_WITH_LOOK: isize = 2;

/// The answer of a target that did (`took`) or did not take the tab of a
/// Commit that carried a picture name (`had_look`).
pub fn commit_answer(took: bool, had_look: bool) -> isize {
    match (took, had_look) {
        (false, _) => ANSWER_REFUSED,
        (true, false) => ANSWER_TAKEN,
        (true, true) => ANSWER_TAKEN_WITH_LOOK,
    }
}

/// Whether the source must delete the picture file after the Commit: always,
/// but when the target answered that it owns the file. A target that timed
/// out, refused, or is an older version never deletes it.
pub fn source_deletes_look(answer: isize) -> bool {
    answer != ANSWER_TAKEN_WITH_LOOK
}

fn bounded(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.len() <= MAX_BYTES
}

fn sane_point(x: i32, y: i32) -> bool {
    x.unsigned_abs() <= COORD_LIMIT as u32 && y.unsigned_abs() <= COORD_LIMIT as u32
}

pub fn encode_enter(enter: &Enter) -> Option<Vec<u8>> {
    let bytes = serde_json::to_vec(enter).ok()?;
    bounded(&bytes).then_some(bytes)
}

/// Validates an Enter that came from another process: a sender, a point on
/// the screen, a title cleaned and cut (`window_launch::clean_title`), a URL
/// that may cross between Nea windows (`window_launch::crossing_url`, or
/// none) and a grip within the tab. A private tab is never pinned.
pub fn decode_enter(bytes: &[u8]) -> Option<Enter> {
    if !bounded(bytes) {
        return None;
    }
    let mut enter: Enter = serde_json::from_slice(bytes).ok()?;
    if enter.sender <= 0 || !sane_point(enter.x, enter.y) {
        return None;
    }
    enter.url = window_launch::crossing_url(&enter.url)?;
    enter.title = window_launch::clean_title(&enter.title).unwrap_or_default();
    enter.grip = enter.grip.min(1000);
    if enter.private {
        enter.pinned = false;
    }
    Some(enter)
}

pub fn encode_commit(commit: &Commit) -> Option<Vec<u8>> {
    let bytes = serde_json::to_vec(commit).ok()?;
    bounded(&bytes).then_some(bytes)
}

/// Validates a Commit: as an Enter, and the tab as any tab that crosses
/// (`window_launch::clean_transfer`), with its title cleaned too.
pub fn decode_commit(bytes: &[u8]) -> Option<Commit> {
    if !bounded(bytes) {
        return None;
    }
    let mut commit: Commit = serde_json::from_slice(bytes).ok()?;
    if commit.sender <= 0 || !sane_point(commit.x, commit.y) {
        return None;
    }
    commit.tab = window_launch::clean_transfer(commit.tab)?;
    // Only a name that this program wrote (no folder, nothing else); a private
    // tab has no picture.
    commit.look = commit.look.filter(|name| !commit.tab.private && window_launch::look_name_ok(name));
    commit.tab.title = window_launch::clean_title(&commit.tab.title).unwrap_or_default();
    Some(commit)
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/dock.rs"]
#[rustfmt::skip]
mod tests;
