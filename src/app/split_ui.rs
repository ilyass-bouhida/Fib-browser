//! Split view on screen: two tabs of a pair side by side, the divider that
//! resizes them, a tab dropped on the page, the field opened to choose the
//! other side, and focus moving between the two pages. The rules (pairs,
//! widths, persistence) live in `split`; this is the window side of them.

use std::time::Instant;

use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{ClientToScreen, ScreenToClient},
    UI::{
        Input::KeyboardAndMouse::{GetCapture, GetFocus, ReleaseCapture, SetCapture},
        WindowsAndMessaging::*,
    },
};

use super::{App, Mode, Row, fuzzy_match, split_hint::SplitHint, unix_now, with_app};
use crate::{
    design::Rgb,
    omnibox,
    split::{self, Dwell, Pair, SavedPair, Side, Splits},
    tab_groups::Drop,
    tabbar::Rect,
    tabs::{Live, StripOrder},
};

/// The mouse capture left this window while the app was busy: once it is free,
/// a drag that has no capture ends (`capture_check`).
pub(super) const WM_APP_CAPTURE_CHECK: u32 = WM_APP + 0x55;

/// Divider width, the narrowest a page gets and the focus line above the
/// page that has the keyboard, in logical pixels.
const DIVIDER: i32 = 6;
const MIN_SIDE: i32 = 240;
const FOCUS_LINE: i32 = 2;
/// Logical pixels past the column's edge (or below the strip) where a
/// held tab leaves the list.
const PULL_OUT: i32 = 12;
/// Logical pixels a pressed tab moves before it is held (less is a click).
const DRAG_SLOP: i32 = 4;

/// Whether client point `(x, y)` is past `margin` pixels outside a
/// `width` × `height` window, meaning a dragged tab drop detaches or moves it.
pub(crate) fn outside_window(x: i32, y: i32, width: i32, height: i32, margin: i32) -> bool {
    x < -margin || y < -margin || x >= width + margin || y >= height + margin
}

/// Whether a held tab at `(x, y)` is out of the tab list: out of the
/// `window` (width, height), or past `margin` px beyond the column's edge
/// (below the strip on top). `was_out` is where the last move left it, and
/// it comes back only when the pointer is over the strip or the column
/// again: on the line itself the tab does not flicker between the two.
pub(crate) fn pulled_out(
    was_out: bool,
    (x, y): (i32, i32),
    window: (i32, i32),
    strip: Rect,
    vertical: bool,
    margin: i32,
) -> bool {
    if outside_window(x, y, window.0, window.1, 0) {
        return true;
    }
    let (past, edge) = if vertical { (x, strip.right) } else { (y, strip.bottom) };
    if was_out { past >= edge } else { past >= edge + margin }
}

/// What a held tab is doing, from where the pointer is. The drop does what
/// the phase shows (`mouse_up`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Over the strip: the tab moves along it.
    #[default]
    Strip,
    /// Out of the strip, and the tab cannot go anywhere (the only tab of a
    /// window that cannot follow it, as a maximized one): a drop does nothing.
    Held,
    /// Out of the strip and torn off: the window's proxy follows the pointer
    /// and a drop opens the window there.
    Tear,
    /// Over a half of the page that is ready to take it (the hint shows).
    Split(Side),
}

/// The phase of a held tab. `out`: it is out of the strip (`pulled_out`).
/// `tearable`: it may leave this window as a window of its own. `zone`: the
/// side of the page that is ready (the hint shows it), if any. A zone wins
/// over the tear, as the hint over the proxy: they are never on screen
/// together.
pub(crate) fn phase(out: bool, tearable: bool, zone: Option<Side>) -> Phase {
    if !out {
        return Phase::Strip;
    }
    match zone {
        Some(side) => Phase::Split(side),
        None if tearable => Phase::Tear,
        None => Phase::Held,
    }
}

/// Whether another window lies over this one where the pointer is: the
/// top-level window under the pointer (`top`, a handle) is not `own`. With no
/// window found (the pointer is on none) nothing covers it.
pub(crate) fn covered_by(top: Option<isize>, own: isize) -> bool {
    top.is_some_and(|top| top != own)
}

/// Whether a held tab is out of its strip: the pointer left it, or another
/// window covers the window there (the strip under the pointer is not the one
/// the person sees).
pub(crate) fn out_of_strip(left_strip: bool, covered: bool) -> bool {
    left_strip || covered
}

/// Whether the zones of the page (the split hint) count at the pointer: only
/// where this window itself is under it, never where another one covers it.
pub(crate) fn zones_count(out: bool, covered: bool) -> bool {
    out && !covered
}

/// Whether the drag of a held tab has lost what keeps it alive: the mouse
/// capture is not this window's, or the button is up (`left_down` is what the
/// last pointer message says) and no release reached this window (a menu took
/// it). Nothing is dropped then.
pub(crate) fn drag_orphaned(capture_is_ours: bool, left_down: bool) -> bool {
    !capture_is_ours || !left_down
}

/// What a tab dropped on a side of the page does. The hint shows only a
/// drop that does something: it never promises more than the drop does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DropEffect {
    /// The dragged tab and the page that was on screen make a pair, the
    /// dragged one on that side.
    Pair,
    /// The dragged tab is in a pair already, on the other side: the two swap.
    Swap,
    /// The dragged tab is alone and was the page on screen: it takes that
    /// side, and the field opens to choose the page for the other one.
    Choose,
    /// The drop leaves everything as it is: no hint.
    Nothing,
}

/// What a drop of `dragged` on `side` of the page does. `origin` is the tab
/// that was on screen when the drag began (the click on the dragged tab had
/// not selected it yet).
pub(crate) fn drop_effect(splits: &Splits, dragged: u64, origin: Option<u64>, side: Side) -> DropEffect {
    let pair = splits.pair_of(dragged);
    match origin.filter(|o| *o != dragged) {
        // Already as the drop would make it: nothing to do.
        Some(origin) => match pair {
            Some(p) if p.partner(dragged) == Some(origin) && p.side_of(dragged) == Some(side) => DropEffect::Nothing,
            _ => DropEffect::Pair,
        },
        None => match pair.and_then(|p| p.side_of(dragged)) {
            Some(current) if current != side => DropEffect::Swap,
            Some(_) => DropEffect::Nothing,
            None => DropEffect::Choose,
        },
    }
}

/// The dwell timer: the pointer rested in a zone as long as `split::DWELL_MS`.
const TIMER_DWELL: usize = 0x59;

enum Holder {
    Page(u64),
    /// The field, another window, or no page on screen.
    Elsewhere,
    Unknown,
}

#[derive(Default)]
pub(super) struct SplitUi {
    pub(super) splits: Splits,
    /// The divider is being dragged.
    resizing: bool,
    /// The active tab when a tab drag began: the page a tab dropped on the
    /// content area is paired with (the click already selected the dragged one).
    pub(super) drag_origin: Option<u64>,
    /// The field is open to choose the page for the other half of a tab
    /// dropped on a side (`DropEffect::Choose`): the tab and the side it
    /// took. Escape leaves it unused, and the next field in split mode
    /// replaces it (`split_command`).
    chooser: Option<(u64, Side)>,
    /// What shows over the half a dragged tab would land on.
    hint: Option<SplitHint>,
    /// While the hint is up: the page that stays (the one on screen when the
    /// drag began) and the side the dragged tab would take. Its page is on
    /// the other half, where the drop puts it (`shown_panes`).
    preview: Option<(u64, Side)>,
    /// Where the held tab is over the page, and for how long: the hint shows
    /// it, and a drop does what the hint shows.
    zone: Dwell,
    /// The held tab is out of the tab list (`pulled_out`).
    out: bool,
    /// The strip when the tab was picked up: Escape puts it back.
    order: Option<StripOrder>,
    /// The dragged tab is pulled out of the window (to detach or move it).
    detaching: bool,
    /// The card that follows the pointer meanwhile.
    pub(super) ghost: super::tab_ghost::Ghost,
    /// Where the press on the dragged tab was, and how far from the tab's
    /// leading edge: the tab keeps that grip while it follows the pointer.
    pub(super) press: Option<(i32, i32, f32)>,
    /// The pointer went far enough from the press: the tab is held.
    pub(super) held: bool,
    /// What the held tab is doing now.
    pub(super) phase: Phase,
    /// The tab torn off the window: its proxy, its page and its window.
    pub(super) tear: super::tear_ui::TearUi,
}

impl SplitUi {
    pub(super) fn new(splits: Splits) -> Self {
        Self { splits, ..Default::default() }
    }

    /// The held tab is torn off the window (its proxy follows the pointer, or
    /// it is a guest in another window).
    pub(super) fn in_tear(&self) -> bool {
        self.phase == Phase::Tear
    }
}

impl App {
    pub(super) fn px(&self, v: i32) -> i32 {
        (v as f32 * self.scale).round() as i32
    }

    /// The pair on screen: the active tab's, when split view is on.
    pub(super) fn shown_pair(&self) -> Option<Pair> {
        // A page in full screen fills the window alone.
        if !self.settings.split_view || self.fullscreen.by_page().is_some() {
            return None;
        }
        self.tabs.active.and_then(|id| self.split.splits.pair_of(id)).copied()
    }

    fn panes_of(&self, pair: &Pair) -> split::Panes {
        let c = self.layout.content;
        let content = Rect::new(c.left, c.top + self.px(FOCUS_LINE), c.right, c.bottom);
        split::panes(content, pair.ratio, self.px(DIVIDER), self.px(MIN_SIDE))
    }

    /// Where each page on screen goes: the active tab alone, or both of its pair.
    pub(super) fn shown_panes(&self) -> Vec<(u64, RECT)> {
        // The hint of a drop is up: the page that stays is on its half, as the
        // drop will put it, and the dragged page is in the hint's panel.
        if let Some((origin, side)) = self.split.preview
            && let Some(pane) = self.preview_pane(origin, side)
        {
            return vec![(origin, pane)];
        }
        match self.shown_pair() {
            Some(pair) => {
                let panes = self.panes_of(&pair);
                vec![(pair.left, panes.left.win()), (pair.right, panes.right.win())]
            }
            None => self.tabs.active.map(|id| (id, self.layout.content.win())).into_iter().collect(),
        }
    }

    /// Where the page that stays goes while the hint shows: the half that the
    /// dragged tab does not take, with the ratio the drop gives the pair
    /// (`Splits::join`).
    fn preview_pane(&self, origin: u64, side: Side) -> Option<RECT> {
        let dragged = self.drag?;
        let mut splits = self.split.splits.clone();
        if !splits.join(dragged, side, origin) {
            return None;
        }
        let pair = *splits.pair_of(origin)?;
        Some(self.panes_of(&pair).of(side.opposite()).win())
    }

    /// The tabs whose pages are on screen: the active one and its partner.
    pub(super) fn visible_tabs(&self) -> Vec<u64> {
        self.shown_panes().into_iter().map(|(id, _)| id).collect()
    }

    /// The page with the keyboard: the field opens over it.
    pub(super) fn focused_pane(&self) -> Rect {
        let Some(pair) = self.shown_pair() else { return self.layout.content };
        let side = self.tabs.active.and_then(|id| pair.side_of(id)).unwrap_or(Side::Left);
        self.panes_of(&pair).of(side)
    }

    /// What the strip draws on one ground: every pair, while split view is on.
    pub(super) fn split_pairs(&self) -> Vec<(u64, u64)> {
        if !self.settings.split_view {
            return Vec::new();
        }
        self.split.splits.pairs().iter().map(|p| (p.left, p.right)).collect()
    }

    /// The divider (with a line down its middle) and the focus line over the
    /// page that has the keyboard.
    pub(super) fn split_fills(&self) -> Vec<(Rect, Rgb)> {
        let Some(pair) = self.shown_pair() else { return Vec::new() };
        let panes = self.panes_of(&pair);
        let d = panes.divider;
        let middle = (d.left + d.right) / 2;
        let top = self.layout.content.top;
        let focused = self.focused_pane();
        vec![
            (Rect::new(middle, d.top, middle + 1, d.bottom), self.palette.line),
            (Rect::new(focused.left, top, focused.right, focused.top), self.palette.accent),
        ]
    }

    // ---------- keeping the strip and the pairs consistent ----------

    /// Puts partners side by side in the strip (see `split::arrange`), in
    /// the same tab group, and keeps every group's tabs together.
    pub(super) fn arrange_tabs(&mut self, anchor: Option<u64>) -> bool {
        let regrouped = self.pair_groups(anchor);
        let order: Vec<(u64, bool)> = self.tabs.tabs.iter().map(|t| (t.id, t.pinned)).collect();
        let arranged = split::arrange(&order, self.split.splits.pairs(), anchor);
        let moved = arranged != order;
        if moved {
            for tab in &mut self.tabs.tabs {
                if let Some(&(_, pinned)) = arranged.iter().find(|(id, _)| *id == tab.id) {
                    tab.pinned = pinned;
                }
            }
            self.tabs.tabs.sort_by_key(|t| arranged.iter().position(|(id, _)| *id == t.id));
        }
        let gathered = self.tabs.normalize_groups();
        if moved || regrouped || gathered {
            self.session_dirty = true;
        }
        moved || regrouped || gathered
    }

    /// A pair sits in one tab group or in none: the partner takes the
    /// group of the anchor (the tab being dragged or the page that stays),
    /// or else of the pair's first tab in the strip.
    fn pair_groups(&mut self, anchor: Option<u64>) -> bool {
        let mut changed = false;
        for pair in self.split.splits.pairs().to_vec() {
            let (a, b) = (self.tabs.group_of(pair.left), self.tabs.group_of(pair.right));
            if a == b {
                continue;
            }
            let lead = match anchor {
                Some(x) if pair.contains(x) => x,
                _ => match (self.tabs.index_of(pair.left), self.tabs.index_of(pair.right)) {
                    (Some(l), Some(r)) if r < l => pair.right,
                    _ => pair.left,
                },
            };
            let group = self.tabs.group_of(lead);
            let partner = pair.partner(lead).unwrap_or(lead);
            if let Some(t) = self.tabs.get_mut(partner) {
                t.group = group;
                changed = true;
            }
        }
        changed
    }

    /// Before every layout: pairs that lost a tab are gone, partners sit together.
    pub(super) fn tidy_pairs(&mut self) {
        let tabs = &self.tabs;
        self.split.splits.retain(|id| tabs.get(id).is_some());
        self.arrange_tabs(None);
    }

    /// Closing a tab undoes its pair. When it was the page with focus, its
    /// partner is the tab to show next.
    pub(super) fn unpair_closing(&mut self, id: u64) -> Option<u64> {
        let partner = self.split.splits.split_off(id)?;
        (self.tabs.active == Some(id)).then_some(partner)
    }

    /// Pinning one tab of a pair pins both.
    pub(super) fn toggle_pin_with_pair(&mut self, id: u64) {
        self.tabs.toggle_pin(id);
        let Some(partner) = self.split.splits.partner(id) else { return };
        let pinned = self.tabs.get(id).is_some_and(|t| t.pinned);
        if self.tabs.get(partner).is_some_and(|t| t.pinned != pinned) {
            self.tabs.toggle_pin(partner);
        }
        self.arrange_tabs(Some(id));
    }

    /// The pairs for session.json, by position among the tabs written there:
    /// the same tabs `saved_tabs` keeps (no private, test or empty ones).
    pub(super) fn saved_splits(&self) -> Vec<SavedPair> {
        self.split.splits.to_saved(&super::private_tabs::kept_ids(&self.tabs))
    }

    // ---------- commands ----------

    /// Ctrl+Alt+N: the field opens to choose what goes beside the current page.
    pub(super) fn split_command(&mut self) {
        if self.settings.split_view && self.tabs.active.is_some() {
            self.split.chooser = None;
            self.open_omnibar(Mode::Split);
        }
    }

    /// A lone page is dropped on `side`: it stays there, and the field opens
    /// to choose the page for the other half. Escape in the field leaves the
    /// tab unsplit, with nothing changed.
    fn split_choose(&mut self, dragged: u64, side: Side) {
        if !self.settings.split_view || self.tabs.active != Some(dragged) {
            return;
        }
        self.open_omnibar(Mode::Split);
        self.split.chooser = Some((dragged, side));
    }

    pub(super) fn unsplit(&mut self, id: u64) {
        if self.split.splits.split_off(id).is_some() {
            self.session_dirty = true;
            self.relayout();
            self.focus_page();
        }
    }

    /// Alt+Shift+Left/Right: the keyboard goes to that page of the pair.
    pub(super) fn focus_side(&mut self, side: Side) {
        if let Some(pair) = self.shown_pair() {
            if self.mode.is_some() {
                self.close_omnibar();
            }
            self.select(pair.at(side));
        }
    }

    /// Pairs `other` with the active tab: it takes the side the active tab's
    /// partner had (the active tab stays where it is), or the right.
    pub(super) fn split_with(&mut self, other: u64) {
        self.split_beside(other, None);
    }

    /// `split_with`, for a tab that was dropped on a side (`taken`): the
    /// active tab keeps that side, and `other` takes the opposite one.
    fn split_beside(&mut self, other: u64, taken: Option<Side>) {
        let Some(anchor) = self.tabs.active else { return };
        let side = taken.map(Side::opposite).unwrap_or_else(|| {
            self.split.splits.pair_of(anchor).and_then(|p| p.side_of(anchor)).map_or(Side::Right, Side::opposite)
        });
        if !self.split.splits.join(other, side, anchor) {
            return;
        }
        self.arrange_tabs(Some(anchor));
        self.tabs.select(other);
        self.session_dirty = true;
        self.relayout();
        self.focus_page();
    }

    fn split_open(&mut self, url: &str, taken: Option<Side>) {
        let at = self.tabs.after_active();
        // Beside a private page the new one is private too: what is typed
        // there must not reach the history.
        let private = self.tabs.active_tab().is_some_and(|t| t.private);
        let id = if private { self.tabs.insert_private(url, at) } else { self.tabs.insert(url, "", false, at) };
        self.split_beside(id, taken);
    }

    /// The field in split mode: open tabs first, then the history.
    pub(super) fn split_rows(&self, text: &str) -> Vec<(String, Row)> {
        let shown = self.visible_tabs();
        let tabs = self
            .tabs
            .tabs
            .iter()
            .filter(|t| !shown.contains(&t.id) && (fuzzy_match(text, t.label()) || fuzzy_match(text, &t.url)))
            .take(6)
            .map(|t| (format!("Tab: {}    {}", t.label(), omnibox::display_host(&t.url)), Row::Switch(t.id)));
        let history = self.history.suggest(text, 6, unix_now()).into_iter().map(|e| {
            let address = omnibox::display_address(&e.url);
            let title = if e.title.is_empty() { address.as_str() } else { &e.title };
            (format!("{title}    {address}"), Row::Go(e.url.clone()))
        });
        tabs.chain(history).collect()
    }

    /// Enter in split mode: a listed tab or address, what was typed, or —
    /// with nothing typed — the same page again.
    pub(super) fn split_submit(&mut self, row: Option<usize>) {
        let chosen = row.and_then(|r| self.rows.get(r)).cloned();
        let text = self.omnibar.text();
        // The side the dropped tab took, if the field was opened by a drop
        // and the tab is still the one on screen.
        let taken = self.split.chooser.take().filter(|(id, _)| self.tabs.active == Some(*id)).map(|(_, side)| side);
        self.close_omnibar();
        match chosen {
            Some(Row::Switch(id)) => self.split_beside(id, taken),
            Some(Row::Go(url)) => self.split_open(&url, taken),
            Some(Row::Info | Row::Panel(_) | Row::InstallExtension(_) | Row::ClearHistory) => {}
            None if text.trim().is_empty() => {
                if let Some(url) = self.tabs.active_tab().map(|t| t.url.clone()) {
                    self.split_open(&url, taken);
                }
            }
            None => {
                if let Some(url) = omnibox::resolve(&text, &self.settings.search_url) {
                    self.split_open(&url, taken);
                }
            }
        }
    }

    /// Where the keyboard is right now. Focus events arrive queued, so the one
    /// being handled can be stale: the app may have moved focus to the other
    /// page since (the field closing, then a new page selected).
    fn keyboard_holder(&self) -> Holder {
        unsafe {
            let focus = GetFocus();
            if focus.is_invalid() {
                return Holder::Unknown;
            }
            if !IsChild(self.hwnd, focus).as_bool() {
                return Holder::Elsewhere;
            }
            let mut rect = RECT::default();
            let _ = GetWindowRect(focus, &mut rect);
            let mut center = POINT { x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 };
            let _ = ScreenToClient(self.hwnd, &mut center);
            let inside =
                |r: &RECT| center.x >= r.left && center.x < r.right && center.y >= r.top && center.y < r.bottom;
            match self.shown_panes().into_iter().find(|(_, r)| inside(r)) {
                Some((id, _)) => Holder::Page(id),
                None => Holder::Elsewhere,
            }
        }
    }

    /// A page took focus. When it is the other page of the pair on screen,
    /// that page becomes the active tab: the field, the search and the
    /// commands follow the keyboard.
    pub(super) fn page_focused(&mut self, event_id: u64) {
        let id = match self.keyboard_holder() {
            Holder::Page(id) => id,
            // A stale event: the keyboard went somewhere else since.
            Holder::Elsewhere => return,
            Holder::Unknown => event_id,
        };
        let switches = self.tabs.active != Some(id) && self.shown_pair().is_some_and(|p| p.contains(id));
        if switches {
            if self.mode == Some(Mode::Find) {
                self.with_active_web(|w| w.find_stop());
            }
            self.tabs.select(id);
            self.update_title();
            self.session_dirty = true;
            self.invalidate();
        }
        if self.mode.is_some() {
            self.close_omnibar();
        }
    }

    // ---------- mouse ----------

    fn divider_rect(&self) -> Option<Rect> {
        let pair = self.shown_pair()?;
        let d = self.panes_of(&pair).divider;
        // The visible gap is thin: the grip reaches a little past it (the
        // pages cover the rest, so only the gap itself gets the cursor).
        Some(Rect::new(d.left - self.px(2), self.layout.content.top, d.right + self.px(2), d.bottom))
    }

    /// A press on the divider starts resizing the pair.
    pub(super) fn divider_mouse_down(&mut self, x: i32, y: i32) -> bool {
        if !self.divider_rect().is_some_and(|r| r.contains(x, y)) {
            return false;
        }
        if self.mode.is_some() {
            self.close_omnibar();
        }
        self.split.resizing = true;
        unsafe {
            SetCapture(self.hwnd);
            SetCursor(LoadCursorW(None, IDC_SIZEWE).ok());
        }
        true
    }

    /// While resizing, the divider follows the pointer.
    pub(super) fn divider_drag(&mut self, x: i32) -> bool {
        if !self.split.resizing {
            return false;
        }
        let Some(id) = self.tabs.active else { return true };
        let c = self.layout.content;
        let ratio = split::ratio_at(c, x, self.px(DIVIDER), self.px(MIN_SIDE));
        self.split.splits.set_ratio(id, ratio);
        unsafe {
            SetCursor(LoadCursorW(None, IDC_SIZEWE).ok());
        }
        self.show_active();
        self.invalidate();
        true
    }

    /// The resize cursor over the divider (WM_SETCURSOR).
    pub(super) fn cursor_on_divider(&self) -> bool {
        if self.locked() {
            return false;
        }
        let Some(rect) = self.divider_rect() else { return false };
        let mut point = POINT::default();
        unsafe {
            if GetCursorPos(&mut point).is_err() {
                return false;
            }
            let _ = ScreenToClient(self.hwnd, &mut point);
        }
        rect.contains(point.x, point.y)
    }

    /// A dragged tab pulled outside the window detaches/moves on release; over
    /// the page it shows where a split would land; over the strip it moves
    /// along it, its partner with it.
    pub(super) fn drag_tab(&mut self, dragged: u64, x: i32, y: i32) {
        // A press that hardly moves is a click: nothing is held yet.
        if !self.split.held {
            let Some((px, py, _)) = self.split.press else { return };
            let slop = self.px(DRAG_SLOP);
            if (x - px).abs() < slop && (y - py).abs() < slop {
                return;
            }
            self.split.held = true;
            crate::web::set_tab_held(true);
            // Escape puts the strip back as it is now.
            self.split.order = Some(self.tabs.strip_order());
            self.hide_card();
            // The only tab of a window moves the window; any other is read
            // now (its scroll and its picture) in case it is torn off.
            let solo = self.solo_begin(dragged);
            self.tear_prepare(dragged, solo);
            self.dock_begin();
        }
        if self.solo_active() {
            // Over the strip of another window it docks there, else it
            // follows the pointer.
            self.solo_or_dock(dragged);
            return;
        }
        // Another window over this one: its strip and its page are not this
        // window's, so the tab is out of it wherever the pointer is.
        let covered = self.covered_at(self.drag_screen_point(x, y));
        let out = self.track_out(x, y, covered);
        let leaves = out && self.may_leave(dragged);
        if leaves != self.split.detaching {
            self.split.detaching = leaves;
            crate::diag::trace(|| {
                format!("tab drag: {}", if leaves { "pulled out, floating" } else { "back in the list" })
            });
        }
        self.hold_tab(dragged, x, y);
        // Over the page's zones it would make a split; elsewhere it opens a
        // window of its own (the proxy says so by itself).
        let side = self.track_zone(dragged, x, y, zones_count(out, covered), leaves);
        let phase = phase(out, leaves && self.tabs.count() > 1, side);
        self.show_phase(dragged, x, y, phase, leaves);
        if out {
            return;
        }
        let Some(at) = self.layout.drop_at(x, y) else { return };
        if at == Drop::Tab(self.tabs.index_of(dragged).unwrap_or(usize::MAX)) {
            return;
        }
        // Dropped onto a tab it takes its place and its group; over a
        // label it goes right before that group; past the end, out of any.
        let before: Vec<(u64, Option<u64>)> = self.tabs.tabs.iter().map(|t| (t.id, t.group)).collect();
        self.tabs.drop_tab(dragged, at);
        self.arrange_tabs(Some(dragged));
        if self.tabs.tabs.iter().map(|t| (t.id, t.group)).ne(before) {
            self.session_dirty = true;
            self.relayout_soft();
        }
    }

    pub(super) fn mouse_up(&mut self, x: i32, y: i32) {
        if self.locked() {
            self.lock_mouse_up(x, y);
            return;
        }
        if self.nav_mouse_up(x, y) || self.group_mouse_up() || self.bookmark_mouse_up(x, y) {
            return;
        }
        if self.split.resizing {
            self.split.resizing = false;
            unsafe {
                let _ = ReleaseCapture();
            }
            self.session_dirty = true;
            self.focus_page();
            return;
        }
        let Some(dragged) = self.drag.take() else { return };
        unsafe {
            let _ = ReleaseCapture();
        }
        let held = self.split.held;
        let screen = self.drag_screen_point(x, y);
        if self.solo_active() {
            // The window followed its tab: it stays where it is, or its tab
            // goes into the window of the profile under it.
            self.finish_drag();
            self.split.drag_origin = None;
            self.solo_end(dragged, screen);
            return;
        }
        // What the drop does is what the phase shows: the same state, taken
        // up to the release point with the same rules.
        let phase = if held {
            let covered = self.covered_at(screen);
            let out = self.track_out(x, y, covered);
            let leaves = out && self.may_leave(dragged);
            let side = self.track_zone(dragged, x, y, zones_count(out, covered), leaves);
            phase(out, leaves && self.tabs.count() > 1, side)
        } else {
            Phase::Strip
        };
        self.finish_drag();
        let origin = self.split.drag_origin.take();
        // A guest lands only from the torn phase (`tear_release`).
        if phase != Phase::Tear {
            self.dock_cancel();
        }
        match phase {
            // Nothing was torn: what was kept of the page goes.
            Phase::Strip => self.tear_abort(),
            Phase::Split(side) => {
                self.tear_abort();
                self.drop_on_page(dragged, origin, side);
            }
            Phase::Tear => self.tear_release(dragged, screen),
            Phase::Held => self.tear_abort(),
        }
    }

    /// The pointer is let go: the tab glides to its place, the floating tab
    /// and the hint go. The proxy stays until the drop has used it.
    fn finish_drag(&mut self) {
        self.dock_stop();
        self.let_go_tab();
        self.split.detaching = false;
        self.split.out = false;
        self.split.phase = Phase::Strip;
        self.split.ghost.hide();
        self.end_zone();
    }

    /// What shows for the phase: the proxy of the window in `Tear`; else the
    /// floating tab (when the tab leaves the window) and the hint. The proxy
    /// and the floating tab or the hint are never on screen together: the one
    /// that goes, goes at once.
    fn show_phase(&mut self, dragged: u64, x: i32, y: i32, phase: Phase, leaves: bool) {
        if phase != self.split.phase {
            crate::diag::trace(|| format!("tab drag: phase {:?} (unix_ms {})", phase, super::tear_ui::unix_ms()));
            self.split.phase = phase;
        }
        // A guest is a guest of the torn phase only.
        if phase != Phase::Tear {
            self.dock_leave("the tab is not torn any more");
        }
        match phase {
            Phase::Tear => self.tear_or_dock(dragged, x, y),
            Phase::Split(_) => {
                self.tear_hide();
                if leaves {
                    self.show_ghost(dragged, x, y);
                } else {
                    self.split.ghost.hide();
                }
            }
            // Nothing to carry anywhere: no floating tab that promises it.
            Phase::Held => {
                self.tear_hide();
                self.split.ghost.hide();
            }
            Phase::Strip => {
                self.tear_hide();
                self.split.ghost.hide();
            }
        }
    }

    /// Escape during a held tab: the drag ends with no drop. Returns whether
    /// a drag was cancelled; with none, the key is not ours.
    pub(super) fn cancel_tab_drag(&mut self) -> bool {
        if self.drag.is_none() || !self.split.held {
            return false;
        }
        self.abort_drag("Escape", true)
    }

    /// The one way a tab drag ends with no drop, for every exit that has no
    /// release: Escape, the mouse capture lost, the window locked, closed,
    /// deactivated or on other displays, the tab closed. The strip goes back
    /// to its order before the press (a move along it is applied as it
    /// happens), the tab that was live comes back, a guest in another window
    /// goes, the proxy and the hint go, a window that followed its only tab
    /// goes back where it was, the mouse is let go and the pages are told that
    /// no tab is held. `relayout`: lay the window out again (a caller that does
    /// it next skips it). Returns whether a held tab was dropped from the hand.
    pub(super) fn abort_drag(&mut self, why: &str, relayout: bool) -> bool {
        let held = self.drag.is_some() && self.split.held;
        if self.drag.is_none() && !self.split.held && self.split.press.is_none() && !self.solo_active() {
            return false;
        }
        crate::diag::trace(|| format!("tab drag: cancelled ({why}) (unix_ms {})", super::tear_ui::unix_ms()));
        self.drag = None;
        unsafe {
            // Only a capture that is this window's: a menu's is not ours to take.
            if GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
        }
        let order = self.split.order.take();
        let origin = self.split.drag_origin.take();
        // A guest goes, and a window that followed its tab goes back where it was.
        self.dock_cancel();
        self.solo_cancel();
        self.tear_abort();
        self.finish_drag();
        if let Some(order) = order
            && self.tabs.restore_order(&order)
        {
            self.session_dirty = true;
        }
        if let Some(origin) = origin.filter(|id| self.tabs.index_of(*id).is_some()) {
            self.select(origin);
        }
        if held && relayout {
            self.relayout();
        }
        held
    }

    /// Someone else took the mouse mid-drag: nothing is dropped.
    pub(super) fn capture_lost(&mut self) {
        self.group_capture_lost();
        self.bookmark_capture_lost();
        self.nav_capture_lost();
        self.split.resizing = false;
        self.abort_drag("the mouse was taken", true);
    }

    /// `WM_CAPTURECHANGED` came while the app was busy (a menu's loop lets go
    /// of the mouse inside a call of the app): once the app is free, a drag
    /// that is left with no capture ends. A capture that is this window's again
    /// (a press made it meanwhile) is no loss.
    pub(super) fn capture_check(&mut self) {
        if unsafe { GetCapture() } != self.hwnd {
            self.capture_lost();
        }
    }

    /// Whether the held tab's drag lost the mouse (`drag_orphaned`), as far as
    /// the window can tell: `left_down` is the button as the last pointer
    /// message says, or true when there is no message to ask.
    pub(super) fn drag_orphaned(&self, left_down: bool) -> bool {
        self.drag.is_some() && drag_orphaned(unsafe { GetCapture() } == self.hwnd, left_down)
    }

    /// Whether another window lies over this one at the screen point `at`
    /// (`covered_by`). Only asked inside this window: outside it, the tab is
    /// out of it anyway. The helpers of this window (the proxy, the hint, the
    /// floating tab, a card) are click-through or owned by it, and never count.
    pub(super) fn covered_at(&self, at: POINT) -> bool {
        let mut rect = RECT::default();
        unsafe {
            if GetWindowRect(self.hwnd, &mut rect).is_err() {
                return false;
            }
        }
        if at.x < rect.left || at.x >= rect.right || at.y < rect.top || at.y >= rect.bottom {
            return false;
        }
        let top = crate::profile_launch::top_window_at(at, self.hwnd, None).map(|hwnd| hwnd.0 as isize);
        covered_by(top, self.hwnd.0 as isize)
    }

    /// The dragged tab goes on `side`, beside the page that was on screen
    /// when the drag began. Dragging the page already on screen to the other
    /// half of its own pair swaps the two; a lone page opens the field for
    /// the page that goes on the other half (`drop_effect`).
    fn drop_on_page(&mut self, dragged: u64, origin: Option<u64>, side: Side) {
        match drop_effect(&self.split.splits, dragged, origin, side) {
            DropEffect::Pair => {
                let Some(origin) = origin.filter(|o| *o != dragged) else { return };
                self.split.splits.join(dragged, side, origin);
                self.arrange_tabs(Some(origin));
            }
            DropEffect::Swap => self.split.splits.swap_sides(dragged),
            DropEffect::Choose => {
                self.split_choose(dragged, side);
                return;
            }
            DropEffect::Nothing => return,
        }
        self.session_dirty = true;
        self.relayout();
        self.focus_page();
    }

    /// The held tab follows the pointer along the list, within the list.
    fn hold_tab(&mut self, dragged: u64, x: i32, y: i32) {
        let Some((_, _, grip)) = self.split.press else { return };
        let Some(item) = self.layout.items.iter().find(|i| i.id == dragged) else { return };
        let vertical = self.layout.vertical;
        // A pinned tile in the column sits in a grid: it is not lifted.
        if vertical && item.pinned {
            return;
        }
        let row =
            |i: &crate::tabbar::Item| if vertical { (i.rect.top, i.rect.bottom) } else { (i.rect.left, i.rect.right) };
        let peers = self.layout.items.iter().filter(|i| !i.hidden && (!vertical || !i.pinned));
        let (lo, hi) = peers.map(row).fold((i32::MAX, i32::MIN), |(lo, hi), (a, b)| (lo.min(a), hi.max(b)));
        let (start, end) = row(item);
        let pointer = if vertical { y } else { x } as f32;
        let at = (pointer - grip).clamp(lo as f32, (hi - (end - start)).max(lo) as f32);
        let out = self.split.detaching;
        let lift = crate::tabbar::Lift { id: dragged, at, vertical, out };
        if self.motion.lift() != Some(lift) {
            self.motion.set_lift(Some(lift));
            self.invalidate_strip();
        }
    }

    /// The tab is let go: it glides to its place.
    fn let_go_tab(&mut self) {
        self.split.press = None;
        self.split.order = None;
        crate::web::set_tab_held(false);
        if std::mem::take(&mut self.split.held) {
            self.motion.set_lift(None);
            self.invalidate_strip();
        }
    }

    /// Whether the pointer at `(x, y)` is out of the tab list, and keeps
    /// that (`pulled_out`) for the next move.
    fn track_out(&mut self, x: i32, y: i32, covered: bool) -> bool {
        let window = self.client_size();
        let margin = self.px(PULL_OUT);
        let left = pulled_out(self.split.out, (x, y), window, self.layout.strip, self.layout.vertical, margin);
        let out = out_of_strip(left, covered);
        self.split.out = out;
        out
    }

    /// Whether the tab may leave its window: a tab whose address may cross to
    /// another Nea window and whose message fits (`window_launch::may_cross`).
    /// The only tab of a window takes the window with it (`solo_begin`, or the
    /// dock into another window, which closes this one). A tab that may not
    /// stays: no proxy and no floating tab promise it a window.
    fn may_leave(&self, dragged: u64) -> bool {
        self.tab_transfer(dragged).is_some_and(|tab| crate::window_launch::may_cross(&tab))
    }

    /// Where the held tab is over the page, for a drop and for the hint:
    /// `split::zone_at` with the last decision's hysteresis, then the dwell.
    /// Returns the side a drop would make a split on at this moment, that is
    /// the side the hint shows or is about to.
    fn track_zone(&mut self, dragged: u64, x: i32, y: i32, out: bool, leaves: bool) -> Option<Side> {
        let now = Instant::now();
        let zone = if out && self.settings.split_view {
            let current = self.split.zone.side();
            split::zone_at(self.layout.content, x, y, leaves, current, self.px(split::MIN_ZONE))
                // A side where the drop does nothing has no zone, so no hint.
                .filter(|side| {
                    drop_effect(&self.split.splits, dragged, self.split.drag_origin, *side) != DropEffect::Nothing
                })
        } else {
            None
        };
        self.split.zone.update(zone, now);
        self.sync_hint(now);
        self.split.zone.armed(now)
    }

    /// The hint shows the zone that is ready, and goes when there is none.
    /// A zone that is not ready yet wakes `dwell_tick` when it will be.
    fn sync_hint(&mut self, now: Instant) {
        match self.split.zone.armed(now) {
            Some(side) => self.show_drop_hint(side),
            None => self.hide_drop_hint(),
        }
        unsafe {
            match self.split.zone.wait(now) {
                Some(left) => {
                    SetTimer(Some(self.hwnd), TIMER_DWELL, (left.as_millis() as u32).max(1), Some(on_dwell));
                }
                None => {
                    let _ = KillTimer(Some(self.hwnd), TIMER_DWELL);
                }
            }
        }
    }

    /// The pointer rested in the zone: its hint shows.
    fn dwell_tick(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_DWELL);
        }
        if self.drag.is_some() && self.split.held {
            self.sync_hint(Instant::now());
        }
    }

    /// The drag is over: no zone, no hint, no timer.
    fn end_zone(&mut self) {
        self.split.zone.clear();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_DWELL);
        }
        // The caller lays the pages out again (a drop does, Escape does):
        // the page that stays is not put back and forth in between.
        self.split.preview = None;
        self.hide_drop_hint();
    }

    /// Where the pointer is on the screen, for a drag: the cursor itself.
    /// The client point of a mouse message is two `i16`, and past 32767 px
    /// (a window far along a wide desktop) it wraps; `ClientToScreen` of it
    /// is the fallback.
    pub(super) fn drag_screen_point(&self, x: i32, y: i32) -> POINT {
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_ok() {
                return pt;
            }
            pt = POINT { x, y };
            let _ = ClientToScreen(self.hwnd, &mut pt);
        }
        pt
    }

    pub(super) fn show_ghost(&mut self, dragged: u64, x: i32, y: i32) {
        let pt = self.drag_screen_point(x, y);
        let Some(tab) = self.tabs.get(dragged) else { return };
        let look = super::tab_ghost::Look {
            title: tab.label().to_string(),
            url: tab.url.clone(),
            initial: tab.initial(),
            private: tab.private,
            palette: self.palette,
            scale: self.scale,
        };
        let grip = if self.layout.vertical {
            (12.0 * self.scale) as i32
        } else {
            self.split.press.map_or(0, |(_, _, grip)| grip as i32)
        };
        self.split.ghost.show(self.hwnd, pt, grip, look);
    }

    fn show_drop_hint(&mut self, side: Side) {
        if self.split.hint.is_none() {
            self.split.hint = SplitHint::create(self.hwnd).ok();
        }
        let Some(hint) = &self.split.hint else { return };
        let page = self.screen_rect(self.layout.content);
        let (width, height) = self.client_size();
        let radii = super::split_hint::scrim_radii(
            self.layout.content,
            width,
            height,
            self.scale,
            self.layout.card,
            self.is_maximized(),
        );
        hint.show(side, page, radii, &self.palette, self.scale, self.split.tear.page_picture());
        self.preview_stay(side);
    }

    /// The hint goes: the page that stays is back to the place it had, and
    /// the dragged page is the one on screen again.
    fn hide_drop_hint(&mut self) {
        if let Some(hint) = &self.split.hint {
            hint.hide();
        }
        if self.split.preview.take().is_some() {
            self.show_active();
        }
    }

    /// The panel shows the dragged page, so the other half shows the page
    /// that the drop leaves there: the one that was on screen when the drag
    /// began. Only once the dragged page is in the panel (its view is hidden
    /// meanwhile, and a hidden view gives an empty picture), and only for a
    /// page that is live: a sleeping one is not woken for a preview.
    fn preview_stay(&mut self, side: Side) {
        // The release is being decided: what shows stays as it is.
        let Some(dragged) = self.drag else { return };
        let origin = self
            .split
            .drag_origin
            .filter(|o| *o != dragged && self.split.tear.page_picture().is_some())
            .filter(|o| self.tabs.get(*o).is_some_and(|t| matches!(t.live, Live::Ready(_))));
        let want = origin.map(|o| (o, side));
        if self.split.preview == want {
            return;
        }
        let started = Instant::now();
        self.split.preview = want;
        self.show_active();
        crate::diag::trace(|| {
            format!("split hint: the page that stays moved in {:.1} ms", started.elapsed().as_secs_f64() * 1000.0)
        });
    }

    /// The dragged page's picture arrived: a hint that is up has it in its
    /// panel, then the half that stays shows its own page.
    pub(super) fn hint_picture_arrived(&mut self) {
        let Some(hint) = &self.split.hint else { return };
        hint.set_picture(self.split.tear.page_picture());
        if let Some(side) = self.split.zone.armed(Instant::now()) {
            self.preview_stay(side);
        }
    }
}

/// For the script control: where the held tab is, and what the hint shows.
pub(super) fn hint_state(split: &SplitUi) -> serde_json::Value {
    let name = |side: Option<Side>| side.map(|s| if s == Side::Left { "left" } else { "right" });
    let (up, level, side, panel) = super::split_hint::state();
    serde_json::json!({
        "up": up,
        "level": level,
        "side": name(side),
        "panel": panel,
        "zone": name(split.zone.side()),
        "held": split.held,
        "out": split.out,
        "floating": split.detaching,
        "phase": format!("{:?}", split.phase),
    })
}

unsafe extern "system" fn on_dwell(hwnd: HWND, _: u32, id: usize, _: u32) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
    if with_app(|app| app.dwell_tick()).is_none() {
        // The app was busy: ask again in a moment.
        unsafe {
            SetTimer(Some(hwnd), TIMER_DWELL, 16, Some(on_dwell));
        }
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../../tests/unit/app/split_ui.rs"]
#[rustfmt::skip]
mod tests;
