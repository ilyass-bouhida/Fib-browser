//! Spaces on screen: the swipe that slides the tab list from one space to
//! the next, the switch itself, the space's mark, the card with
//! its name at the foot of the page (`space_card`), the menus of a space and of a tab, renaming in the single field and the
//! commands. The rules (what a switch moves, what a delete keeps, how far
//! a swipe goes) live in `spaces`.
//!
//! A switch is a tab switch to another set of tabs: the model moves the
//! tabs between two lists, and the engine gets one show and one hide
//! (`views_ui`). On screen the whole list slides sideways: with the
//! fingers during a swipe (the neighbour's list drawn beside it, from the
//! model, with no page), then on its own to its place. Only the strip is
//! drawn during a swipe; the page changes once, when the swipe commits.

use std::time::Instant;

use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

use super::{App, Mode, WebTab, with_app};
use crate::{
    anim::{Tween, specs},
    design::{Palette, group_tone, size},
    gfx::{self, Align, Color, Font, Painter, RectF},
    menu::Menu,
    shortcuts::Command,
    space_card::SpaceCard,
    spaces::{MARK_DOT, MARK_GAP, MARK_PAD, MAX_SPACES, SWIPE_TRAVEL, Swipe, swipe_commits, swipe_offset},
    tab_groups::GroupColor,
    tabbar::{self, HoverKey, Metrics, Rect},
    tabs::Tab,
};

/// In a space's menu.
const MENU_RENAME: usize = 300;
const MENU_DELETE: usize = 301;
const MENU_NEW: usize = 302;
/// "Color ▸": the nth colour of `GroupColor::ALL`.
const MENU_COLOR: usize = 310;
/// In a tab's menu: "Move to space ▸ New space".
pub(super) const MENU_MOVE_NEW: usize = 320;
/// "Move to space ▸": the nth space.
const MENU_MOVE_TO: usize = 330;
/// In a space's menu: the nth space, to go to it.
const MENU_GO_TO: usize = 340;

/// The wheel is still this long: the fingers left the touchpad, and the
/// swipe settles.
const SWIPE_REST_MS: u32 = 120;
const TIMER_SWIPE: usize = 0x4C;

/// The card with the space's name stays this long once it is up, then
/// sinks out.
const CARD_HOLD_MS: u32 = 1000;
const TIMER_CARD: usize = 0x4D;

/// The list landed after switches whose pages were held: the page of the
/// space it landed on shows.
const TIMER_PAGE: usize = 0x4E;

/// What is drawn beside the sliding list.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Beside {
    Space(u64),
    /// Past the last space: the new space that a commit makes.
    New,
    /// Past the first space (or no room for another): the list only
    /// stretches.
    Nothing,
}

struct Slide {
    /// Where the active space's list is, px sideways (negative: out to the
    /// left, the next space coming in from the right).
    offset: f32,
    /// The fingers on it; None once it settles.
    swipe: Option<Swipe>,
    /// Settling: the offset heading back to 0.
    settle: Option<Tween<f32>>,
    beside: Beside,
    /// The side the other list is on: -1 left, 1 right.
    side: f32,
}

#[derive(Default)]
pub(super) struct SpacesUi {
    slide: Option<Slide>,
    /// A space a swipe past the last one made, until it holds a tab: going
    /// away from it while it is still empty removes it.
    fresh: Option<u64>,
    /// The card with the space's name at the foot of the page, made on
    /// the first switch.
    card: Option<SpaceCard>,
    /// Shift+wheel: this burst of notches already switched.
    notched: bool,
    /// A list at rest, to draw the other space's tabs with: no hover, no
    /// motion.
    still: tabbar::Motion,
    /// The slide in the last paint: a frame draws the strip again only
    /// when it changed.
    painted: f32,
    /// A switch came while the list still slid: the engine's show and hide
    /// wait until the list lands, so the spaces passed on the way show no
    /// page. Each show or hide holds the thread 5-70 ms, many frames.
    page_held: bool,
}

unsafe extern "system" fn on_swipe_rest(hwnd: HWND, _: u32, id: usize, _: u32) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
    with_app(|app| app.swipe_rest());
}

unsafe extern "system" fn on_page_lands(hwnd: HWND, _: u32, id: usize, _: u32) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
    with_app(|app| app.space_page_lands());
}

unsafe extern "system" fn on_card_hold(hwnd: HWND, _: u32, id: usize, _: u32) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
    if with_app(|app| app.hide_space_name()).is_none() {
        crate::space_card::hide_current();
    }
}

impl App {
    /// The width of the active space's name in the mark at the foot of the
    /// column, when the column shows the mark (two spaces or more).
    pub(super) fn space_mark_width(&self) -> Option<i32> {
        if !self.vertical || self.tabs.spaces.len() < 2 {
            return None;
        }
        Some(gfx::measure(&self.tabs.active_space().name, mark_font(self.scale)).ceil() as i32)
    }

    // ---------- switching ----------

    /// Goes to the space `id` with a short slide: the new list comes in
    /// from the side it is on (from the right for a later space).
    pub(super) fn switch_space(&mut self, id: u64) {
        let (Some(from), Some(to)) = (self.tabs.space_index(self.tabs.space), self.tabs.space_index(id)) else {
            return;
        };
        let side = if to > from { 1.0 } else { -1.0 };
        self.switch_space_from(id, side);
    }

    /// Goes to `id`, its list coming in from `side` (1: the right).
    fn switch_space_from(&mut self, id: u64, side: f32) {
        if id == self.tabs.space {
            return;
        }
        let leaving = self.tabs.space;
        let width = self.slide_width();
        if !self.swap_space(id) {
            return;
        }
        let now = Instant::now();
        let from = side * width;
        self.spaces.slide = Some(Slide {
            offset: from,
            swipe: None,
            settle: Some(Tween::new(from, 0.0, now, specs::SPACE_SLIDE)),
            beside: Beside::Space(leaving),
            side: -side,
        });
        self.show_space_name();
        self.invalidate_strip();
    }

    /// The switch in the model and on the page: the tabs change lists, the
    /// new space's live page shows (an empty space opens the field). The
    /// list lands at once; the caller slides it. A space a swipe made and
    /// left empty goes away. A switch while the list still slides from the
    /// last one holds the page until the list lands (`page_held`).
    fn swap_space(&mut self, id: u64) -> bool {
        if id == self.tabs.space || self.tabs.space_by_id(id).is_none() {
            return false;
        }
        let held = self.spaces.slide.as_ref().is_some_and(|s| s.settle.is_some());
        if self.mode.is_some() {
            self.close_omnibar();
        }
        if let Some(leaving) = self.tabs.active {
            // A page held off screen keeps the picture it had.
            if matches!(self.tabs.get(leaving).map(|t| &t.live), Some(crate::tabs::Live::Ready(web)) if web.is_shown())
            {
                self.capture_thumb(leaving, false);
            }
            if let Some(crate::tabs::Live::Ready(web)) = self.tabs.get(leaving).map(|t| &t.live) {
                web.read_scroll(leaving);
            }
            self.fullscreen_tab_leaves(leaving);
        }
        self.hide_card();
        self.hide_tip();
        let left = self.tabs.space;
        self.tabs.switch_space(id);
        if self.spaces.fresh == Some(left) {
            self.spaces.fresh = None;
            if self.tabs.space_tabs(left).is_empty() {
                self.tabs.delete_space(left);
            }
        }
        self.motion.swap_tabs();
        self.spaces.page_held = held;
        if held {
            // `relayout` without `show_active`: the page on screen stays.
            self.tidy_pairs();
            self.lay_out();
            self.place_omnibar();
            self.update_title();
            self.invalidate();
        } else {
            self.relayout();
        }
        self.session_dirty = true;
        match self.tabs.active {
            Some(_) if held => {}
            Some(tab) => self.focus_when_settled(tab),
            None => self.open_omnibar(Mode::NewTab),
        }
        true
    }

    /// Selects a tab of any space (Ctrl+K): the space comes first.
    pub(super) fn select_anywhere(&mut self, tab: u64) {
        if let Some(space) = self.tabs.space_of(tab).filter(|s| *s != self.tabs.space) {
            self.switch_space(space);
        }
        self.select(tab);
    }

    /// A new space after the others, made the active one; the field opens
    /// to name it.
    pub(super) fn new_space(&mut self) {
        let Some(id) = self.tabs.add_space() else { return };
        self.switch_space(id);
        self.open_omnibar(Mode::RenameSpace(id));
    }

    pub(super) fn space_command(&mut self, command: Command) {
        match command {
            Command::GoToSpace(n) => {
                if let Some(id) = self.tabs.space_by_number(n) {
                    self.switch_space(id);
                }
            }
            // Past the end they go round, and the list still comes in from
            // the side the key names.
            Command::NextSpace => {
                if let Some(id) = self.tabs.space_neighbour(1) {
                    self.switch_space_from(id, 1.0);
                }
            }
            Command::PrevSpace => {
                if let Some(id) = self.tabs.space_neighbour(-1) {
                    self.switch_space_from(id, -1.0);
                }
            }
            Command::NewSpace => self.new_space(),
            _ => {}
        }
    }

    pub(super) fn space_cue(&self, space: u64) -> (&'static str, String) {
        let name = self.tabs.space_by_id(space).map(|s| s.name.clone()).unwrap_or_default();
        ("Space name (Enter saves it)", name)
    }

    /// Enter in the field while renaming. A new space is still empty: the
    /// field then opens again for its first tab.
    pub(super) fn space_rename_submit(&mut self, space: u64) {
        let name = self.omnibar.text();
        self.close_omnibar();
        if self.tabs.rename_space(space, &name) {
            // Named, it is kept even while it is empty.
            if self.spaces.fresh == Some(space) {
                self.spaces.fresh = None;
            }
            self.session_dirty = true;
            self.relayout();
        }
        if space == self.tabs.space && self.tabs.tabs.is_empty() {
            self.open_omnibar(Mode::NewTab);
        }
    }

    fn delete_space(&mut self, space: u64) {
        let active = space == self.tabs.space;
        if active {
            self.motion.swap_tabs();
        }
        if self.tabs.delete_space(space).is_some() {
            if self.spaces.fresh == Some(space) {
                self.spaces.fresh = None;
            }
            self.session_dirty = true;
            self.relayout();
            if active && let Some(tab) = self.tabs.active {
                self.focus_when_settled(tab);
            }
        }
    }

    /// Moves a tab, and its split partner with it (a pair is in one
    /// space), in the model only.
    fn move_pair(&mut self, tab: u64, space: u64) -> bool {
        let partner = self.split.splits.partner(tab);
        let moved = self.tabs.move_to_space(tab, space);
        if let Some(partner) = partner {
            self.tabs.move_to_space(partner, space);
        }
        moved
    }

    fn move_tab_to_space(&mut self, tab: u64, space: u64) {
        let was_live = self.tabs.active;
        if self.move_pair(tab, space) {
            self.session_dirty = true;
            self.relayout();
            match self.tabs.active {
                None => self.open_omnibar(Mode::NewTab),
                Some(live) if Some(live) != was_live => self.focus_when_settled(live),
                Some(_) => {}
            }
        }
    }

    // ---------- the swipe ----------

    /// How far the list slides for a whole switch: the width it is drawn
    /// in.
    fn slide_width(&self) -> f32 {
        tabbar::tabs_area(&self.layout, self.scale).width().max(0.0)
    }

    /// What a swipe toward `side` pulls in: the space there, a new one past
    /// the last space that has tabs, or nothing.
    fn beside_for(&self, side: f32) -> Beside {
        let step = if side > 0.0 { 1 } else { -1 };
        match self.tabs.space_beside(step) {
            Some(id) => Beside::Space(id),
            None if step > 0 && !self.tabs.tabs.is_empty() && self.tabs.spaces.len() < MAX_SPACES => Beside::New,
            None => Beside::Nothing,
        }
    }

    /// A wheel message at the client point (x, y): a horizontal wheel
    /// (`horizontal`, a two-finger swipe on a precision touchpad) or
    /// Shift+wheel (a mouse). Over the strip it moves between spaces, and
    /// true says so; elsewhere false, and the message goes on.
    pub(super) fn space_wheel(&mut self, x: i32, y: i32, delta: i32, horizontal: bool) -> bool {
        if !self.layout.strip.contains(x, y) || self.fullscreen.on() {
            return false;
        }
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SWIPE, SWIPE_REST_MS, Some(on_swipe_rest));
        }
        if horizontal {
            self.swipe_by(delta as f32);
        } else if !self.spaces.notched {
            // A mouse's notch is a step, not a distance: one space per
            // burst of them. Down (a negative delta) goes on, as on a page.
            self.spaces.notched = true;
            let side = if delta < 0 { 1.0 } else { -1.0 };
            if let Beside::Space(id) = self.beside_for(side) {
                self.switch_space_from(id, side);
            }
        }
        true
    }

    /// The fingers moved `delta` wheel units (positive: to the left, the
    /// next space coming in).
    fn swipe_by(&mut self, delta: f32) {
        let width = self.slide_width();
        if width <= 0.0 {
            return;
        }
        if self.mode.is_some() {
            self.close_omnibar();
        }
        self.hide_card();
        self.hide_tip();
        let now = Instant::now();
        let slide = self.spaces.slide.get_or_insert(Slide {
            offset: 0.0,
            swipe: None,
            settle: None,
            beside: Beside::Nothing,
            side: 1.0,
        });
        // A new swipe takes the list from where it is, settling or not.
        let swipe = slide.swipe.get_or_insert_with(|| {
            let offset = slide.settle.take().map_or(slide.offset, |t| t.value(now));
            Swipe::from(offset)
        });
        swipe.pull -= delta * width / SWIPE_TRAVEL;
        let pull = swipe.pull;
        let side = if pull < 0.0 { 1.0 } else { -1.0 };
        let beside = self.beside_for(side);
        let offset = swipe_offset(pull, width, beside != Beside::Nothing);
        if let Some(slide) = &mut self.spaces.slide {
            slide.beside = beside;
            slide.side = side;
            slide.offset = offset;
            if let Some(swipe) = &mut slide.swipe {
                swipe.sample(now, offset);
            }
        }
        // The frame clock draws the move on its next frame; a paint per
        // wheel message would draw more often than the screen shows. A
        // slower motion that runs already (the loading ring) has its frame
        // brought forward to the next one.
        if self.motion_was_running {
            crate::anim::repaint_area(self.hwnd, super::strip_frame_area, crate::anim::FRAME_MS);
        } else {
            self.invalidate_strip();
        }
    }

    /// The wheel stopped: a swipe settles on the space it pulled in, or
    /// back on this one.
    fn swipe_rest(&mut self) {
        self.spaces.notched = false;
        let width = self.slide_width();
        let Some(slide) = &mut self.spaces.slide else { return };
        let Some(swipe) = slide.swipe.take() else { return };
        let now = Instant::now();
        let (offset, side, beside) = (slide.offset, slide.side, slide.beside);
        let target = match beside {
            _ if !swipe_commits(offset, swipe.speed(), width) => None,
            Beside::Space(id) => Some(id),
            Beside::New => self.tabs.add_space().inspect(|id| self.spaces.fresh = Some(*id)),
            Beside::Nothing => None,
        };
        let leaving = self.tabs.space;
        match target {
            Some(id) if self.swap_space(id) => {
                // The new list carries on from where the fingers left it.
                let from = offset + side * width;
                self.spaces.slide = Some(Slide {
                    offset: from,
                    swipe: None,
                    settle: Some(Tween::new(from, 0.0, now, specs::SPACE_SLIDE)),
                    beside: Beside::Space(leaving),
                    side: -side,
                });
                self.show_space_name();
            }
            _ => {
                if let Some(slide) = &mut self.spaces.slide {
                    slide.settle = Some(Tween::new(offset, 0.0, now, specs::SPACE_SLIDE));
                }
            }
        }
        self.invalidate_strip();
    }

    /// Where the active list is drawn: with reduced motion it does not
    /// follow the fingers, and the switch is at once.
    fn list_dx(&self) -> f32 {
        match &self.spaces.slide {
            Some(slide) if !crate::anim::reduced() => slide.offset,
            _ => 0.0,
        }
    }

    /// Brings the slide up to `now`; Some(the next frame's interval, ms)
    /// while it moves.
    pub(super) fn spaces_advance(&mut self, now: Instant) -> Option<u32> {
        if let Some(slide) = &mut self.spaces.slide
            && let Some(settle) = &slide.settle
        {
            slide.offset = settle.value(now);
            if !settle.moving(now) {
                self.spaces.slide = None;
                if self.spaces.page_held {
                    // Not from inside the paint that calls this.
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_PAGE, 1, Some(on_page_lands));
                    }
                }
            }
        }
        self.spaces.slide.is_some().then_some(crate::anim::FRAME_MS)
    }

    /// The list landed: the page of its space shows and takes the keyboard.
    fn space_page_lands(&mut self) {
        if !std::mem::take(&mut self.spaces.page_held) {
            return;
        }
        self.show_active();
        if let Some(tab) = self.tabs.active {
            self.focus_when_settled(tab);
        }
    }

    /// The tab list slides between spaces (or follows the fingers).
    pub(super) fn spaces_sliding(&self) -> bool {
        self.spaces.slide.is_some()
    }

    /// The slide changed since the last paint: the frame draws the whole
    /// strip.
    pub(super) fn spaces_moving(&self) -> bool {
        self.list_dx() != self.spaces.painted
    }

    // ---------- drawing ----------

    /// The tabs' slide, for `tabbar::Paint`; the paint is noted for
    /// `spaces_moving`.
    pub(super) fn paint_slide(&mut self) -> f32 {
        self.spaces.painted = self.list_dx();
        self.spaces.painted
    }

    /// Draws, over the strip that `tabbar::paint` drew: the other list of a
    /// slide, the line in the space's colour under a top strip and the mark
    /// at the foot of the column.
    pub(super) fn paint_spaces(&self, g: &Painter, pal: &Palette, base: &tabbar::Paint) {
        let dx = base.tabs_dx;
        let width = self.slide_width();
        if let Some(slide) = &self.spaces.slide
            && !crate::anim::reduced()
        {
            let beside_dx = dx + slide.side * width;
            // A new space left empty is gone already: nothing slides out.
            if let Beside::Space(id) = slide.beside
                && self.tabs.space_by_id(id).is_some()
            {
                self.paint_beside(g, id, beside_dx, pal, base);
            }
        }
        let space = self.tabs.active_space();
        if self.tabs.spaces.len() < 2 {
            return;
        }
        let tone = group_tone(space.color, pal.dark).fill;
        let strip = self.layout.strip;
        if !self.layout.vertical && strip.width() > 0 {
            let px2 = (2.0 * self.scale).round();
            let bottom = strip.bottom as f32;
            g.fill(RectF::new(0.0, bottom - px2, strip.right as f32, bottom), Color::from(tone).with_alpha(0.8));
        }
        if let Some(mark) = self.layout.space_mark {
            // The column coming back slides in with everything in it.
            let rail = -(1.0 - self.motion.rail()) * strip.width() as f32;
            g.offset(rail, 0.0, |g| self.paint_mark(g, mark, &space.name, tone, pal));
        }
    }

    /// The rows of the column a frame of the slide draws: those of the
    /// two lists, which are all that moves. None: the whole strip.
    pub(super) fn slide_rows(&self) -> Option<(i32, i32)> {
        let slide = self.spaces.slide.as_ref().filter(|_| !crate::anim::reduced())?;
        let rows = tabbar::list_rows(&self.layout)?;
        let Beside::Space(id) = slide.beside else { return Some(rows) };
        let tabs = self.beside_tabs(id);
        let infos: Vec<tabbar::TabInfo> = tabs.iter().map(|t| super::tab_info(t)).collect();
        let groups = self.group_infos_of(&tabs);
        match tabbar::list_rows(&self.beside_layout(&infos, &groups)) {
            Some((top, bottom)) => Some((rows.0.min(top), rows.1.max(bottom))),
            None => Some(rows),
        }
    }

    fn beside_tabs(&self, id: u64) -> Vec<&Tab<WebTab>> {
        self.tabs.parked.iter().filter(|t| t.space == id).collect()
    }

    /// The layout of another space's list: the active list's, with its tabs.
    fn beside_layout(&self, infos: &[tabbar::TabInfo], groups: &[tabbar::GroupInfo]) -> tabbar::Layout {
        let (width, height) = self.client_size();
        let mut layout = tabbar::layout_chrome_with(
            infos,
            groups,
            width,
            height,
            self.vertical,
            self.collapsed,
            self.compact,
            &Metrics { scale: self.scale },
            self.extension_slots(),
            self.zoom_shown(),
            self.update.is_some(),
            self.space_mark_width(),
            self.profiles_shown(),
            self.settings.show_address_bar,
        );
        self.place_bookmarks_in(&mut layout);
        layout
    }

    /// The other space's list during a slide, from the model: the same
    /// layout as the active list's, with no hover and no motion.
    fn paint_beside(&self, g: &Painter, id: u64, dx: f32, pal: &Palette, base: &tabbar::Paint) {
        let tabs = self.beside_tabs(id);
        let infos: Vec<tabbar::TabInfo> = tabs.iter().map(|t| super::tab_info(t)).collect();
        let groups = self.group_infos_of(&tabs);
        let layout = self.beside_layout(&infos, &groups);
        let active = self.tabs.space_by_id(id).and_then(|s| s.last_active);
        let paint = tabbar::Paint {
            window_muted: self.sound.muted,
            window_volume: self.sound.volume,
            music_playing: self.music.playing,
            shield_up: self.active_shield_state().0,
            shield_blocked: self.active_shield_state().1,
            media_downloading: self.media_dl.downloading,
            layout: &layout,
            tabs: &infos,
            active,
            palette: pal,
            hint: None,
            scale: self.scale,
            pairs: &[],
            tab_groups: &groups,
            fills: &[],
            extension_initials: &[],
            motion: &self.spaces.still,
            maximized: false,
            pressed: None,
            window_active: base.window_active,
            nav: base.nav,
            tabs_dx: dx,
            address_secure: false,
        };
        tabbar::paint_tab_list(g, &paint);
    }

    /// The mark at the foot of the column: the active space's dot and name,
    /// on the same ghost ground as the gear beside it.
    fn paint_mark(&self, g: &Painter, mark: Rect, name: &str, tone: crate::design::Rgb, pal: &Palette) {
        let px = |v: f32| v * self.scale;
        let rect = RectF::from(mark);
        let over = self.motion.hover(HoverKey::SpaceMark);
        let pressed = self.motion.pressed(HoverKey::SpaceMark);
        tabbar::ghost_ground(g, rect, px(size::RADIUS), over, pressed, pal);
        let dot = px(MARK_DOT);
        let (_, cy) = rect.center();
        let dot_x = rect.left + px(MARK_PAD as f32);
        g.round(RectF::new(dot_x, cy - dot / 2.0, dot_x + dot, cy + dot / 2.0), dot / 2.0, tone);
        let left = dot_x + dot + px(MARK_GAP as f32);
        let text = RectF::new(left, rect.top, rect.right - px(MARK_PAD as f32) + px(1.0), rect.bottom);
        g.text(name, text, mark_font(self.scale), pal.ink_muted.mix(pal.ink, over));
    }

    // ---------- the name card ----------

    /// The page area on screen: the card stands at its foot.
    fn page_on_screen(&self) -> Rect {
        self.screen_rect(self.layout.content)
    }

    /// The card cannot show: the window is minimized, covered or locked, or a
    /// page holds the whole screen (a video).
    fn space_name_hidden(&self) -> bool {
        let minimized = unsafe { IsIconic(self.hwnd).as_bool() };
        minimized || self.memory.pages_hidden() || self.locked() || self.fullscreen.by_page().is_some()
    }

    /// A switch committed: the new space's name rises in at the foot of the
    /// page, stays `CARD_HOLD_MS`, then sinks out.
    fn show_space_name(&mut self) {
        if self.tabs.spaces.len() < 2 || self.space_name_hidden() {
            return;
        }
        if self.spaces.card.is_none() {
            self.spaces.card = SpaceCard::create(self.hwnd).ok();
        }
        let space = self.tabs.active_space();
        let dot = Color::from(group_tone(space.color, self.palette.dark).fill);
        let page = self.page_on_screen();
        let Some(card) = &self.spaces.card else { return };
        card.show(&space.name, dot, page, &self.palette, self.scale);
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_CARD, specs::TOAST_IN.ms + CARD_HOLD_MS, Some(on_card_hold));
        }
    }

    pub(super) fn hide_space_name(&self) {
        if let Some(card) = &self.spaces.card {
            card.hide();
        }
    }

    /// The window moved or changed size or state: the card stays at the
    /// foot of the page, or goes at once when the page cannot be seen.
    pub(super) fn space_name_follow(&self) {
        let Some(card) = self.spaces.card.as_ref().filter(|c| c.up()) else { return };
        if self.space_name_hidden() {
            card.hide_now();
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_CARD);
            }
            return;
        }
        card.follow(self.page_on_screen(), self.scale);
    }

    // ---------- the mark ----------

    /// The tooltip over the mark: what a click does (the name is on it).
    pub(super) fn space_tip(&self) -> Option<String> {
        Some("Change space".to_owned())
    }

    pub(super) fn space_tip_anchor(&self) -> Option<Rect> {
        self.layout.space_mark
    }

    /// A press on the mark opens the spaces' menu.
    pub(super) fn space_mouse_down(&mut self, x: i32, y: i32) {
        self.motion.press(HoverKey::SpaceMark);
        self.invalidate_strip();
        self.space_menu(x, y, self.tabs.space);
    }

    // ---------- menus ----------

    /// "Move to space ▸" in a tab's menu: the other spaces and "New space".
    pub(super) fn append_space_items(&self, menu: &mut Menu, tab: u64) {
        let Some(own) = self.tabs.space_of(tab) else { return };
        let mut sub = Menu::new();
        for (i, space) in self.tabs.spaces.iter().enumerate().filter(|(_, s)| s.id != own) {
            let fill = group_tone(space.color, self.palette.dark).fill;
            sub.item(MENU_MOVE_TO + i, &space.name).swatch(fill);
        }
        if self.tabs.spaces.len() > 1 {
            sub.separator();
        }
        sub.item(MENU_MOVE_NEW, "New space").enabled(self.tabs.spaces.len() < MAX_SPACES);
        menu.submenu("Move to space", sub);
    }

    /// Runs a space item chosen in a tab's menu; false when `chosen` is not one.
    pub(super) fn space_menu_choice(&mut self, tab: u64, chosen: usize) -> bool {
        match chosen {
            MENU_MOVE_NEW => {
                let Some(space) = self.tabs.add_space() else { return true };
                // The new space is where the tab went: it is named there.
                self.move_pair(tab, space);
                self.switch_space(space);
                self.open_omnibar(Mode::RenameSpace(space));
            }
            n if (MENU_MOVE_TO..MENU_MOVE_TO + MAX_SPACES).contains(&n) => {
                if let Some(space) = self.tabs.spaces.get(n - MENU_MOVE_TO).map(|s| s.id) {
                    self.move_tab_to_space(tab, space);
                }
            }
            _ => return false,
        }
        true
    }

    /// The items of the active space ("Rename space…", "Color ▸", "Delete
    /// space"), as a "This space ▸" menu in `menu`: the window menu's.
    pub(super) fn append_this_space(&self, menu: &mut Menu) {
        let mut sub = Menu::new();
        self.append_space_menu_items(&mut sub, self.tabs.space);
        menu.submenu("This space", sub);
    }

    /// Runs an item of `append_this_space`; false when `chosen` is not one.
    pub(super) fn this_space_choice(&mut self, chosen: usize) -> bool {
        self.space_menu_chosen(self.tabs.space, chosen)
    }

    fn append_space_menu_items(&self, menu: &mut Menu, space: u64) {
        let Some(s) = self.tabs.space_by_id(space) else { return };
        menu.item(MENU_RENAME, "Rename space…");
        menu.submenu("Color", super::groups_ui::color_menu(MENU_COLOR, s.color, self.palette.dark));
        // Its tabs are kept: they go to the space before it. The last
        // space cannot go.
        menu.item(MENU_DELETE, "Delete space (keep its tabs)").enabled(self.tabs.spaces.len() >= 2);
    }

    fn space_menu_chosen(&mut self, space: u64, chosen: usize) -> bool {
        match chosen {
            n if (MENU_GO_TO..MENU_GO_TO + MAX_SPACES).contains(&n) => {
                if let Some(id) = self.tabs.spaces.get(n - MENU_GO_TO).map(|s| s.id) {
                    self.switch_space(id);
                }
            }
            MENU_RENAME => self.open_omnibar(Mode::RenameSpace(space)),
            MENU_NEW => self.new_space(),
            MENU_DELETE => self.delete_space(space),
            n if (MENU_COLOR..MENU_COLOR + GroupColor::ALL.len()).contains(&n) => {
                self.tabs.set_space_color(space, GroupColor::ALL[n - MENU_COLOR]);
                self.session_dirty = true;
                self.invalidate();
            }
            _ => return false,
        }
        true
    }

    /// The menu of the mark (a click or a right click on it): every space,
    /// the active one checked, to go to another; then `space`'s own items
    /// and "New space".
    pub(super) fn space_menu(&mut self, x: i32, y: i32, space: u64) {
        let mut menu = Menu::new();
        for (i, s) in self.tabs.spaces.iter().enumerate() {
            menu.check(MENU_GO_TO + i, &s.name, s.id == self.tabs.space);
        }
        menu.separator();
        self.append_space_menu_items(&mut menu, space);
        menu.separator();
        let room = self.tabs.spaces.len() < MAX_SPACES;
        menu.item(MENU_NEW, &self.with_chord("New space", Command::NewSpace)).enabled(room);
        let chosen = self.show_menu(menu, x, y);
        self.space_menu_chosen(space, chosen);
    }

    /// The `spaces` key of the script control's state.
    pub(super) fn spaces_state(&self) -> serde_json::Value {
        let spaces: Vec<serde_json::Value> = self
            .tabs
            .spaces
            .iter()
            .map(|s| {
                serde_json::json!({
                    "id": s.id,
                    "name": s.name,
                    "color": s.color.name(),
                    "active": s.id == self.tabs.space,
                    "tabs": self.tabs.space_tabs(s.id),
                    "last_active": if s.id == self.tabs.space { self.tabs.active } else { s.last_active },
                })
            })
            .collect();
        serde_json::json!({
            "list": spaces,
            "mark": self.layout.space_mark.map(|r| [r.left, r.top, r.right, r.bottom]),
            "slide": self.spaces.slide.as_ref().map(|s| serde_json::json!({
                "offset": s.offset,
                "fingers": s.swipe.is_some(),
                "beside": match s.beside {
                    Beside::Space(id) => serde_json::json!(id),
                    Beside::New => serde_json::json!("new"),
                    Beside::Nothing => serde_json::Value::Null,
                },
            })),
            "fresh": self.spaces.fresh,
            "page_held": self.spaces.page_held,
            "card": card_state(),
        })
    }
}

/// The `card` key of the spaces state: up, how far in, where.
fn card_state() -> serde_json::Value {
    let (up, level, at) = crate::space_card::state();
    serde_json::json!({ "up": up, "level": level, "at": at })
}

/// The mark's type: the small size, as the group labels.
fn mark_font(scale: f32) -> Font {
    let font = tabbar::label_font(scale);
    Font::new(font.size, font.weight, Align::Leading)
}
