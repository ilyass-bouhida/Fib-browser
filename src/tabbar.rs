//! The tab strip: where each tab sits (pure geometry, tested), how it is
//! drawn (Direct2D, through `gfx`) and how it moves (`Motion`).

use std::{collections::HashMap, time::Instant};

use windows::Win32::Foundation::RECT;

use crate::{
    anim::{Levels, Tween, specs},
    design::{Palette, Rgb, group_tint, group_tone, motion, size},
    frame::{self, Frame, WindowButton},
    gfx::{Align, Color, Font, Painter, RectF},
    tab_groups::{Drop, GroupColor},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Tab(u64),
    Close(u64),
    /// A tab group's label (top strip) or header (column).
    Group(u64),
    NewTab,
    /// The extensions button (the puzzle piece).
    Extensions,
    /// A pinned extension next to it, by its place among the pinned ones.
    PinnedExtension(usize),
    /// Minimize, maximize or close: the window's own buttons.
    Window(WindowButton),
    /// Back, forward or reload, beside them.
    Nav(NavButton),
    /// The gear: Settings, always there.
    Settings,
    /// Per-window sound button (left-click: volume slider, right-click: menu).
    Sound,
    /// Built-in FiB Music extension button (YouTube ad-free playlist player).
    Music,
    /// FiB Shields ad/tracker blocker button with live blocked counter badge.
    Shield,
    /// Built-in FiB Media Downloader extension button (YouTube, IG Reels, TikTok).
    MediaDl,
    /// The address of the live page, at the top of the column: a click
    /// opens the field on it.
    Address,
    /// The icon at the left end of the toolbar's address pill: the site's
    /// information and its permissions.
    SiteInfo,
    /// The zoom level of the page, shown when it is not 100 %. A click sets
    /// it back to 100 %.
    Zoom,
    /// "Update", shown when a verified update waits. A click restarts the
    /// app into the new version.
    Update,
    /// The active space's mark at the foot of the column (shown with two
    /// spaces or more).
    SpaceMark,
    /// The profile's round mark (shown with two profiles or more).
    Profile,
    /// A bookmark on the bookmarks bar, by its place in the bar's list.
    Bookmark(usize),
    /// The bar's overflow button ("»" or the "…" tile).
    BookmarksMore,
}

/// The page's own buttons, after the window's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavButton {
    Back,
    Forward,
    Reload,
}

impl NavButton {
    pub const ALL: [NavButton; 3] = [NavButton::Back, NavButton::Forward, NavButton::Reload];
}

/// Which of the page's buttons can act: back and forward follow the live
/// tab's history, reload needs a page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavState {
    pub back: bool,
    pub forward: bool,
    pub reload: bool,
    /// The live tab's page loads: reload is drawn as a stop (an X), and a
    /// press stops the load.
    pub loading: bool,
}

impl NavState {
    pub fn enabled(&self, button: NavButton) -> bool {
        match button {
            NavButton::Back => self.back,
            NavButton::Forward => self.forward,
            NavButton::Reload => self.reload,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn win(&self) -> RECT {
        RECT { left: self.left, top: self.top, right: self.right, bottom: self.bottom }
    }
}

/// What the strip needs to know about one tab.
pub struct TabInfo<'a> {
    pub id: u64,
    pub label: &'a str,
    pub initial: char,
    pub pinned: bool,
    pub asleep: bool,
    pub loading: bool,
    pub private: bool,
    /// The site's icon, when one is known; the initial stands in otherwise.
    pub icon: Option<std::rc::Rc<crate::favicon::Icon>>,
    /// Its tab group, if any (see `GroupInfo`).
    pub group: Option<u64>,
    /// The address of the live tab (None for the others): on a top strip
    /// the live tab shows it in place of its title, wider than the others.
    pub address: Option<&'a str>,
}

/// What the strip needs to know about one tab group.
pub struct GroupInfo<'a> {
    pub id: u64,
    pub name: &'a str,
    /// What its header says in the column: the name, or for an unnamed
    /// group the site of its first tab ("Group" when there is none).
    pub title: String,
    pub color: GroupColor,
    /// Folded: only its label shows.
    pub collapsed: bool,
    /// How many tabs it has.
    pub count: usize,
    /// The label's width on a top strip, in pixels (`label_width`).
    pub label_w: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: u64,
    pub rect: Rect,
    pub close: Option<Rect>,
    pub pinned: bool,
    pub group: Option<u64>,
    /// In a folded group: its rect is folded to nothing at the label's end
    /// (so folding and unfolding animate as a resize) and it is not hit.
    pub hidden: bool,
}

/// A tab group's label: before its tabs on a top strip, a row over them in
/// the column.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub id: u64,
    pub rect: Rect,
    pub collapsed: bool,
}

/// The label of a top strip: its name with room either side, capped, or
/// a small dot alone. `text_w` is the name measured in the label's font
/// (0 for an unnamed group).
pub fn label_width(text_w: f32, scale: f32) -> i32 {
    let m = Metrics { scale };
    if text_w <= 0.0 { m.px(LABEL_DOT_W) } else { (text_w.ceil() as i32 + m.px(2 * LABEL_PAD)).min(m.px(LABEL_MAX_W)) }
}

/// The label's font: the strip's small step, medium.
pub fn label_font(scale: f32) -> Font {
    Font::new(size::TEXT_SMALL * scale, size::MEDIUM, Align::Center)
}

const LABEL_DOT_W: i32 = 20;
const LABEL_PAD: i32 = 8;
const LABEL_MAX_W: i32 = 140;
/// The tinted chip of a label on a top strip.
const CHIP_H: f32 = 22.0;
/// The group's mark: a dot a little over half a mark's letter.
const DOT: f32 = 6.0;
/// The header of a group in the column: shorter than a tab's row (32), so
/// it reads as a heading over the tabs rather than one more row.
const GROUP_ROW: i32 = 22;
/// The header's dot: a little under the name's x-height.
const HEADER_DOT: f32 = 5.0;

/// The header's name: the caption step, regular (medium looks too heavy at
/// 11 px). Its ink is muted; only the dot and the guide line carry the
/// group's colour.
fn header_font(scale: f32) -> Font {
    Font::new(size::CAPTION * scale, size::REGULAR, Align::Leading)
}

/// The y of the middle of the name's lowercase letters in a header: the dot
/// sits on the letters, not on the middle of the row (the font's ascent
/// keeps room over the capitals, so the two are about 2 px apart).
fn header_mark_y(rect: RectF, scale: f32) -> f32 {
    crate::gfx::line_marks(header_font(scale)).x_middle_in(rect.top, rect.bottom)
}

/// The guide line's left edge and width: one device pixel per 100 %, on
/// whole pixels, so it stays sharp at every scale. The dot is centred on it.
fn guide_line(left: f32, scale: f32) -> (f32, f32) {
    let w = scale.round().max(1.0);
    ((left + GUIDE_X * scale - w / 2.0).round(), w)
}

/// The centre x of a header's chevron: the centre of the close buttons of
/// the tabs under it, so the two marks share one axis.
fn chevron_center_x(right: f32, scale: f32) -> f32 {
    let m = Metrics { scale };
    let size = m.px(CLOSE_SIZE);
    right - (m.px(CLOSE_INSET) + size) as f32 + size as f32 / 2.0
}

/// The close button of a row in the column: its size and its inset from
/// the row's right end.
const CLOSE_SIZE: i32 = 20;
const CLOSE_INSET: i32 = 6;
/// How far a group's tabs sit in from the column's edge, under its header:
/// clear of the guide line that hangs from the header's dot.
const GROUP_INDENT: i32 = 12;
/// Where the dot and the guide line sit, in from the header's left.
const GUIDE_X: f32 = 6.0;
/// Air between a group and what is next to it in the column.
const GROUP_AIR: i32 = 4;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// The whole strip (top row or left column). Empty when collapsed.
    pub strip: Rect,
    /// Where the page goes.
    pub content: Rect,
    pub items: Vec<Item>,
    /// One per tab group, in strip order.
    pub labels: Vec<Label>,
    pub new_tab: Rect,
    pub vertical: bool,
    /// Back, forward and reload, after the window's buttons.
    pub nav: [Rect; 3],
    /// The extensions button, beside the gear; empty only on the slim caption.
    pub extensions: Rect,
    /// The pinned extensions beside it, in order.
    pub extension_marks: Vec<Rect>,
    /// The gear that opens Settings: at the right end of a top strip and of
    /// the caption row, at the foot of the column.
    pub settings: Rect,
    /// Per-window sound button, just left of Settings.
    pub sound: Rect,
    /// Built-in Music extension button, just left of Sound.
    pub music: Rect,
    /// FiB Shields button, just left of Music.
    pub shield: Rect,
    /// Built-in Media Downloader extension button, just left of Shield.
    pub media_dl: Rect,
    /// The window's caption band and buttons (there is no title bar).
    pub frame: Frame,
    /// The zoom level of the live page, when it is not 100 %: left of the
    /// gear and the extensions, on their row.
    pub zoom: Option<ZoomChip>,
    /// The update chip, when a verified update waits for a restart: left of
    /// the zoom chip (or of what the zoom chip goes beside).
    pub update: Option<Rect>,
    /// The active space's mark (its colour dot and name): at the foot of
    /// the column, left of the gear's controls. None on a top strip and
    /// with one space.
    pub space_mark: Option<Rect>,
    /// The profile's button, with two profiles or more: at the foot of the
    /// column left of the space mark, and on a top strip left of the
    /// controls at its right (and of the chips).
    pub profile: Option<Rect>,
    /// The bookmarks bar, when it shows (`bookmark_bar::place`).
    pub bookmarks: crate::bookmark_bar::BarLayout,
    /// The column shows only the icons: a narrow column under a slim caption
    /// row that holds the window's buttons, the page's and the gear.
    pub compact: bool,
    /// The page is a card: air between it and the window's edges, and round
    /// corners (`corners`). Not with the tabs hidden, nor in full screen.
    pub card: bool,
    /// The live page's address: under the caption row of the column, in
    /// the toolbar of a top strip.
    pub address: Option<Rect>,
    /// A top strip: the bottom of its tabs' row (the toolbar is under it).
    pub tab_row: i32,
    /// A toolbar crosses the top of the window: back, forward and reload,
    /// the address pill, the controls and the window's buttons. Under the
    /// tabs of a top strip, and over the column.
    pub toolbar: bool,
}

/// The zoom level and where it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZoomChip {
    pub rect: Rect,
    /// The level in percent, for example 110.
    pub percent: u32,
}

/// The percent that the zoom chip shows for a zoom factor of the engine,
/// or None at 100 %: then the chip does not show.
pub fn zoom_percent(factor: f64) -> Option<u32> {
    let percent = (factor * 100.0).round();
    (percent.is_finite() && percent >= 1.0 && percent != 100.0).then_some(percent as u32)
}

impl Default for Rect {
    fn default() -> Self {
        Self::new(0, 0, 0, 0)
    }
}

pub struct Metrics {
    pub scale: f32,
}

impl Metrics {
    fn px(&self, v: i32) -> i32 {
        (v as f32 * self.scale).round() as i32
    }
}

#[cfg(all(test, nea_tests))]
pub fn layout(tabs: &[TabInfo], width: i32, height: i32, vertical: bool, collapsed: bool, m: &Metrics) -> Layout {
    layout_with(tabs, &[], width, height, vertical, collapsed, m, None, None)
}

/// The layout of a locked window: no strip, no tabs and no bar, only the
/// caption row with the window's buttons (as the collapsed column's row),
/// over the lock screen that takes the whole client area.
pub fn layout_locked(width: i32, height: i32, vertical: bool, m: &Metrics) -> Layout {
    let edge = m.px(frame::LEAD);
    let row = 2 * edge + m.px(CONTROL_H);
    let caption = Rect::new(0, 0, width.max(0), row);
    Layout {
        content: Rect::new(0, 0, width.max(0), height.max(0)),
        vertical,
        frame: Frame::new(caption, edge, m.scale),
        ..Default::default()
    }
}

/// `layout_chrome` with no update chip.
#[cfg(all(test, nea_tests))]
#[allow(clippy::too_many_arguments)]
pub fn layout_with(
    tabs: &[TabInfo],
    groups: &[GroupInfo],
    width: i32,
    height: i32,
    vertical: bool,
    collapsed: bool,
    m: &Metrics,
    extensions: Option<usize>,
    zoom: Option<u32>,
) -> Layout {
    layout_chrome(tabs, groups, width, height, vertical, collapsed, false, m, extensions, zoom, false, None, false)
}

/// `extensions`: with `Some(pinned)`, the strip also holds the extensions
/// button and that many pinned extensions (as many as fit). `zoom`: the
/// percent of the zoom chip (refer to `zoom_percent`), None for no chip.
/// `update`: the update chip shows (a verified update waits for a restart).
/// `space_mark`: the width of the active space's name, when the column
/// shows the space mark (two spaces or more). `profile`: the strip shows
/// the profile's button (two profiles or more). `compact`: a column shows
/// only the icons (refer to `layout_compact`). A top strip has its
/// toolbar, a column has none (all of it is in the column).
#[cfg(all(test, nea_tests))]
#[allow(clippy::too_many_arguments)]
pub fn layout_chrome(
    tabs: &[TabInfo],
    groups: &[GroupInfo],
    width: i32,
    height: i32,
    vertical: bool,
    collapsed: bool,
    compact: bool,
    m: &Metrics,
    extensions: Option<usize>,
    zoom: Option<u32>,
    update: bool,
    space_mark: Option<i32>,
    profile: bool,
) -> Layout {
    layout_chrome_with(
        tabs, groups, width, height, vertical, collapsed, compact, m, extensions, zoom, update, space_mark, profile,
        !vertical,
    )
}

/// `layout_chrome`; `toolbar`: a top strip has the toolbar row (back,
/// forward, reload, the address pill and the controls) under its tabs.
/// Without it, all of that is on the tabs' row.
#[allow(clippy::too_many_arguments)]
pub fn layout_chrome_with(
    tabs: &[TabInfo],
    groups: &[GroupInfo],
    width: i32,
    height: i32,
    vertical: bool,
    collapsed: bool,
    compact: bool,
    m: &Metrics,
    extensions: Option<usize>,
    zoom: Option<u32>,
    update: bool,
    space_mark: Option<i32>,
    profile: bool,
    toolbar: bool,
) -> Layout {
    if collapsed {
        // No tabs, but the window still needs its buttons and somewhere to
        // be dragged from: a slim caption row over the page.
        // One margin on every side of its controls: the window's edges,
        // above and under them.
        let edge = m.px(frame::LEAD);
        let row = 2 * edge + m.px(CONTROL_H);
        let caption = Rect::new(0, 0, width, row);
        let frame = Frame::new(caption, edge, m.scale);
        let nav = nav_row(edge, edge, row - edge, m);
        let right = frame.left() - m.px(frame::NAV_LEAD);
        let settings = Rect::new(right - m.px(SETTINGS_W), edge, right, row - edge);
        let mut layout = Layout {
            content: Rect::new(0, row, width, height.max(row)),
            vertical,
            frame,
            nav,
            settings,
            ..Default::default()
        };
        place_zoom(&mut layout, zoom, m);
        place_update(&mut layout, update, m);
        return layout;
    }
    // The profile's button takes its room on the controls' row as a chip does.
    let chips = chips_room(zoom.is_some(), update, m) + if profile { m.px(SETTINGS_W + 2) } else { 0 };
    let mut layout = if vertical && compact {
        Layout { toolbar, ..layout_compact(tabs, groups, width, height, m) }
    } else if vertical {
        layout_vertical(tabs, groups, width, height, m, toolbar)
    } else if toolbar {
        layout_horizontal(tabs, groups, width, height, m)
    } else {
        let controls = m.px(SETTINGS_W + 2) * 3 + extensions.map_or(0, |n| m.px(SETTINGS_W + 2) + shown_marks(n, width / 4, m) as i32 * m.px(30));
        layout_one_row(tabs, groups, width, height, m, controls + chips)
    };
    if vertical {
        make_card(&mut layout, m);
    }
    place_sound(&mut layout, m);
    if let Some(pinned) = extensions {
        place_extensions(&mut layout, pinned, chips, m);
    }
    place_zoom(&mut layout, zoom, m);
    place_update(&mut layout, update, m);
    if profile {
        place_profile(&mut layout, m);
    }
    if layout.toolbar {
        place_address_bar(&mut layout, m);
    }
    if let Some(name_w) = space_mark.filter(|_| vertical && !compact) {
        // On the gear's row, from the column's pad (or the profile's
        // button) to the first control: the name gives way first, and a
        // mark with no room for its dot does not show. Under the toolbar the
        // gear is on it, and the mark has the column's foot to itself.
        let (left, end, top, bottom) = if layout.toolbar {
            let (pad, s) = (m.px(TOP_EDGE), layout.strip);
            (pad, s.right - pad + m.px(2), s.bottom - pad - m.px(TOP_TAB_H), s.bottom - pad)
        } else {
            let gear = layout.settings;
            let end = layout.update.or(layout.zoom.map(|z| z.rect)).unwrap_or_else(|| leftmost_control(&layout)).left;
            (layout.profile.map_or(m.px(8), |p| p.right + m.px(2)), end, gear.top, gear.bottom)
        };
        let right = (left + crate::spaces::mark_width(name_w, m.scale)).min(end - m.px(2));
        if right - left >= m.px(crate::spaces::MARK_MIN_W) {
            layout.space_mark = Some(Rect::new(left, top, right, bottom));
        }
    }
    layout
}

/// The toolbar's address field: a pill from after reload to before the
/// first control at its right.
fn place_address_bar(layout: &mut Layout, m: &Metrics) {
    let end = [layout.profile, layout.update, layout.zoom.map(|z| z.rect), layout.extension_marks.first().copied()]
        .into_iter()
        .flatten()
        .chain([layout.extensions, layout.media_dl, layout.shield, layout.music, layout.sound, layout.settings])
        .filter(|r| r.width() > 0)
        .map(|r| r.left)
        .min()
        .unwrap_or(layout.strip.right);
    let gear = layout.settings;
    let (cy, h) = ((gear.top + gear.bottom) / 2, m.px(ADDRESS_BAR_H));
    let left = layout.nav[2].right + m.px(8);
    let right = (end - m.px(8)).max(left);
    layout.address = Some(Rect::new(left, cy - h / 2, right, cy - h / 2 + h));
}

/// The air between the page card and the window's edges: the column's pad
/// beside a column, the strip's edge margin under a top strip.
pub const CARD_AIR: i32 = 8;
/// The page card's corner.
pub const CARD_RADIUS: f32 = size::RADIUS_PANEL;
/// The corner Windows 11 gives a window that is not maximized.
pub const WINDOW_RADIUS: f32 = 8.0;

/// The radius of each corner of a page card `page` (top left, top right,
/// bottom left, bottom right: `corners::Corner::ALL`'s order), device px,
/// in a client area `width` x `height`. `CARD_RADIUS`, but a corner near a
/// corner of the window is concentric with it: the window's radius less
/// the air between them, at least 2 px. So the band of shell around it is
/// as wide on the curve as along the sides. A maximized window has square
/// corners: nothing to follow.
pub fn card_radii(page: Rect, width: i32, height: i32, scale: f32, maximized: bool) -> [f32; 4] {
    let card = CARD_RADIUS * scale;
    if maximized {
        return [card; 4];
    }
    let reach = (CARD_AIR + 4) as f32 * scale;
    let points = [(page.left, page.top, 0, 0), (page.right, page.top, width, 0)];
    let points = [points[0], points[1], (page.left, page.bottom, 0, height), (page.right, page.bottom, width, height)];
    points.map(|(x, y, wx, wy)| {
        let air = (x - wx).abs().max((y - wy).abs()) as f32;
        if air <= reach { (WINDOW_RADIUS * scale - air).max(2.0 * scale) } else { card }
    })
}

/// The outline of `rect` with a radius of its own at each corner (in
/// `card_radii`'s order), clockwise from the top left curve.
pub(crate) fn rounded_points(rect: RectF, radii: [f32; 4]) -> Vec<(f32, f32)> {
    use std::f32::consts::{FRAC_PI_2, PI};
    let [tl, tr, bl, br] = radii;
    let arcs = [
        (rect.left + tl, rect.top + tl, tl, PI),
        (rect.right - tr, rect.top + tr, tr, 1.5 * PI),
        (rect.right - br, rect.bottom - br, br, 0.0),
        (rect.left + bl, rect.bottom - bl, bl, FRAC_PI_2),
    ];
    let mut points = Vec::with_capacity(4 * 13);
    for (cx, cy, r, from) in arcs {
        for k in 0..=12 {
            let a = from + k as f32 * FRAC_PI_2 / 12.0;
            points.push((cx + r * a.cos(), cy + r * a.sin()));
        }
    }
    points
}

/// Sets the page in from the window's edges: the page is a card on the
/// shell. Beside the column its top is level with the column's first row
/// (the caption's controls); under a caption row or a top strip it starts
/// under it.
fn make_card(layout: &mut Layout, m: &Metrics) {
    let c = layout.content;
    let (air, top) = if layout.vertical && layout.toolbar && !layout.compact {
        // The toolbar's own air is over it: the toolbar's air at its sides.
        (m.px(TOP_EDGE), c.top)
    } else if layout.vertical {
        let air = m.px(CARD_AIR);
        (air, if layout.compact { c.top } else { c.top + air })
    } else {
        (m.px(frame::LEAD), c.top)
    };
    let left = if layout.vertical { c.left } else { c.left + air };
    layout.content = Rect::new(left, top, (c.right - air).max(left), (c.bottom - air).max(top));
    layout.card = true;
}

/// The zoom chip's width: room for "500%" in the caption type.
const ZOOM_W: i32 = 40;
/// The update chip's width: room for "Update" in the caption type, with
/// the air of the zoom chip on each side.
const UPDATE_W: i32 = 52;

/// What the zoom chip takes from a row: its width and the gap after it.
fn zoom_room(m: &Metrics) -> i32 {
    m.px(ZOOM_W) + m.px(2)
}

/// What the chips that show take from a row, gaps included.
fn chips_room(zoom: bool, update: bool, m: &Metrics) -> i32 {
    (if zoom { zoom_room(m) } else { 0 }) + if update { m.px(UPDATE_W) + m.px(2) } else { 0 }
}

/// The leftmost of the gear, the extensions button and the pinned
/// extensions: the chips go to its left.
fn leftmost_control(layout: &Layout) -> Rect {
    layout
        .extension_marks
        .first()
        .copied()
        .or((layout.extensions.width() > 0).then_some(layout.extensions))
        .or((layout.media_dl.width() > 0).then_some(layout.media_dl))
        .or((layout.shield.width() > 0).then_some(layout.shield))
        .or((layout.music.width() > 0).then_some(layout.music))
        .or((layout.sound.width() > 0).then_some(layout.sound))
        .unwrap_or(layout.settings)
}

/// The zoom chip goes just left of the leftmost of the gear, the extensions
/// button and the pinned extensions, on their row, with their gap.
fn place_zoom(layout: &mut Layout, zoom: Option<u32>, m: &Metrics) {
    let Some(percent) = zoom else { return };
    let gear = layout.settings;
    let right = leftmost_control(layout).left - m.px(2);
    layout.zoom = Some(ZoomChip { rect: Rect::new(right - m.px(ZOOM_W), gear.top, right, gear.bottom), percent });
}

/// The update chip goes left of the zoom chip, or where the zoom chip
/// goes when it does not show, with the same gap.
fn place_update(layout: &mut Layout, update: bool, m: &Metrics) {
    if !update {
        return;
    }
    let gear = layout.settings;
    let right = layout.zoom.map_or_else(|| leftmost_control(layout), |z| z.rect).left - m.px(2);
    layout.update = Some(Rect::new(right - m.px(UPDATE_W), gear.top, right, gear.bottom));
}

/// The profile's button, the gear's twin. In the column it leads the
/// gear's row, at the column's pad, before the space mark; on a top strip
/// it goes left of the chips, or of what they go beside. A column too
/// narrow for it shows none.
fn place_profile(layout: &mut Layout, m: &Metrics) {
    let gear = layout.settings;
    let first = layout.update.or(layout.zoom.map(|z| z.rect)).unwrap_or_else(|| leftmost_control(layout));
    let (left, right) = if layout.gear_at_foot() {
        (m.px(8), m.px(8) + m.px(SETTINGS_W))
    } else {
        (first.left - m.px(2) - m.px(SETTINGS_W), first.left - m.px(2))
    };
    if right <= first.left - m.px(2) && left >= 0 {
        layout.profile = Some(Rect::new(left, gear.top, right, gear.bottom));
    }
}

/// The gear's width (the extensions button's).
const SETTINGS_W: i32 = 30;
/// The height of the controls in a caption row: the window's capsule,
/// back, forward, reload, the gear (a tab's height).
const CONTROL_H: i32 = 28;
/// A tab's height on a top strip.
const TOP_TAB_H: i32 = 28;
/// Back, forward and reload: a pinned tab's width, a hair narrower.
const NAV_W: i32 = 28;

/// Back, forward and reload from `left`, two pixels apart.
fn nav_row(left: i32, top: i32, bottom: i32, m: &Metrics) -> [Rect; 3] {
    let (w, gap) = (m.px(NAV_W), m.px(2));
    std::array::from_fn(|i| {
        let l = left + i as i32 * (w + gap);
        Rect::new(l, top, l + w, bottom)
    })
}

/// Room always left free between the last tab (or +) and what sits at the
/// right of the strip, so the window can be grabbed however many tabs there are.
/// (Between the window's buttons and back there is always a little more.)
const DRAG_ROOM: i32 = 32;

/// Pinned extensions that fit in `room` pixels.
fn shown_marks(pinned: usize, room: i32, m: &Metrics) -> usize {
    pinned.min((room / (m.px(28) + m.px(2))).max(0) as usize)
}

/// The button just left of the gear, its twin: the same size, on the same
/// row, with the gap that separates back, forward and reload. Pinned ones go
/// to its left. In the column they stop at its pad, with `reserve` kept
/// free before it (for the chips).
fn place_sound(layout: &mut Layout, m: &Metrics) {
    let gear = layout.settings;
    if gear.width() <= 0 {
        return;
    }
    let gap = m.px(2);
    let right = gear.left - gap;
    layout.sound = Rect::new(right - gear.width(), gear.top, right, gear.bottom);
    let mright = layout.sound.left - gap;
    layout.music = Rect::new(mright - gear.width(), gear.top, mright, gear.bottom);
    let sright = layout.music.left - gap;
    layout.shield = Rect::new(sright - gear.width(), gear.top, sright, gear.bottom);
    let dright = layout.shield.left - gap;
    layout.media_dl = Rect::new(dright - gear.width(), gear.top, dright, gear.bottom);
}

fn place_extensions(layout: &mut Layout, pinned: usize, reserve: i32, m: &Metrics) {
    let (mark_w, gap) = (m.px(28), m.px(2));
    let gear = layout.settings;
    let right = if layout.media_dl.width() > 0 {
        layout.media_dl.left - gap
    } else if layout.shield.width() > 0 {
        layout.shield.left - gap
    } else if layout.music.width() > 0 {
        layout.music.left - gap
    } else if layout.sound.width() > 0 {
        layout.sound.left - gap
    } else {
        gear.left - gap
    };
    layout.extensions = Rect::new(right - gear.width(), gear.top, right, gear.bottom);
    let room = if layout.gear_at_foot() {
        layout.extensions.left - m.px(8) - reserve
    } else {
        layout.strip.width().max(layout.frame.caption.width()) / 4
    };
    let mut x = layout.extensions.left - gap;
    for _ in 0..shown_marks(pinned, room, m) {
        layout.extension_marks.insert(0, Rect::new(x - mark_w, gear.top, x, gear.bottom));
        x -= mark_w + gap;
    }
}

/// The group a tab is drawn in: none for a pinned tab or an unknown group.
fn group_of<'a>(tab: &TabInfo, groups: &'a [GroupInfo<'a>]) -> Option<&'a GroupInfo<'a>> {
    if tab.pinned {
        return None;
    }
    tab.group.and_then(|g| groups.iter().find(|i| i.id == g))
}

fn layout_horizontal(tabs: &[TabInfo], groups: &[GroupInfo], width: i32, height: i32, m: &Metrics) -> Layout {
    // Two rows. The tabs, floating as pills, with + after them and the
    // window's buttons at the right end; under them the toolbar: back,
    // forward and reload, the address field, and the controls at the right
    // (placed after this, beside the gear). The same air above the tabs,
    // between them and the toolbar's controls, and under those.
    // The same air at the left and right ends, too.
    let edge = m.px(TOP_EDGE);
    let pad = edge;
    let item_top = edge;
    let item_bottom = item_top + m.px(TOP_TAB_H);
    let tab_row = item_bottom + edge / 3;
    let tool_top = item_bottom + edge;
    let tool_bottom = tool_top + m.px(CONTROL_H);
    let bar = tool_bottom + edge;
    // The window's buttons on the tabs' line.
    let frame = Frame::new(Rect::new(0, 0, width, item_bottom + item_top), m.px(frame::LEAD), m.scale);
    let nav = nav_row(pad, tool_top, tool_bottom, m);
    let settings = Rect::new(width - pad - m.px(SETTINGS_W), tool_top, width - pad, tool_bottom);
    let reserved = (width - frame.left()) + m.px(frame::NAV_LEAD) + m.px(DRAG_ROOM);
    let (items, labels, new_tab) = lay_top_tabs(tabs, groups, pad, width - reserved, (item_top, item_bottom), m);
    Layout {
        strip: Rect::new(0, 0, width, bar),
        tab_row,
        content: Rect::new(0, bar, width, height.max(bar)),
        items,
        labels,
        new_tab,
        vertical: false,
        frame,
        nav,
        settings,
        toolbar: true,
        ..Default::default()
    }
}

/// A top strip without its toolbar: one row with back, forward and
/// reload at its left, then the tabs, and the controls and the window's
/// buttons at its right. `controls`: what the extensions and the chips
/// take left of the gear.
fn layout_one_row(
    tabs: &[TabInfo],
    groups: &[GroupInfo],
    width: i32,
    height: i32,
    m: &Metrics,
    controls: i32,
) -> Layout {
    let edge = m.px(TOP_EDGE);
    let pad = edge;
    let (item_top, item_bottom) = (edge, edge + m.px(TOP_TAB_H));
    let bar = item_bottom + edge;
    let frame = Frame::new(Rect::new(0, 0, width, bar), m.px(frame::LEAD), m.scale);
    let nav = nav_row(pad, item_top, item_bottom, m);
    let right = frame.left() - m.px(frame::NAV_LEAD);
    let settings = Rect::new(right - m.px(SETTINGS_W), item_top, right, item_bottom);
    let end = settings.left - m.px(2) - controls - m.px(DRAG_ROOM);
    let (items, labels, new_tab) = lay_top_tabs(tabs, groups, nav[2].right + pad, end, (item_top, item_bottom), m);
    Layout {
        strip: Rect::new(0, 0, width, bar),
        tab_row: bar,
        content: Rect::new(0, bar, width, height.max(bar)),
        items,
        labels,
        new_tab,
        vertical: false,
        frame,
        nav,
        settings,
        ..Default::default()
    }
}

/// The tabs of a top strip from `start`, sized so they and + end by `end`
/// (each between 44 px and `TOP_TAB_MAX_W`), with each group's label
/// before its first tab: the tabs, the labels and the + button.
fn lay_top_tabs(
    tabs: &[TabInfo],
    groups: &[GroupInfo],
    start: i32,
    end: i32,
    (item_top, item_bottom): (i32, i32),
    m: &Metrics,
) -> (Vec<Item>, Vec<Label>, Rect) {
    let gap = m.px(2);
    let pinned_w = m.px(36);
    let plus_w = m.px(30);
    let pinned = tabs.iter().filter(|t| t.pinned).count() as i32;
    let folded = |t: &TabInfo| group_of(t, groups).is_some_and(|g| g.collapsed);
    let normal = tabs.iter().filter(|t| !t.pinned && !folded(t)).count() as i32;
    // Each group's label, where its first tab is.
    let mut labels_w = 0;
    let mut previous = None;
    for tab in tabs {
        let group = group_of(tab, groups);
        if group.map(|g| g.id) != previous {
            labels_w += group.map_or(0, |g| g.label_w + gap);
            previous = group.map(|g| g.id);
        }
    }
    let available = end - start - plus_w - pinned * (pinned_w + gap) - normal * gap - labels_w;
    let normal_w = if normal > 0 { (available / normal).clamp(m.px(44), m.px(TOP_TAB_MAX_W)) } else { 0 };

    let mut x = start;
    let mut items = Vec::with_capacity(tabs.len());
    let mut labels = Vec::new();
    let mut previous = None;
    for tab in tabs {
        let group = group_of(tab, groups);
        let id = group.map(|g| g.id);
        if id != previous {
            if let Some(g) = group {
                labels.push(Label {
                    id: g.id,
                    rect: Rect::new(x, item_top, x + g.label_w, item_bottom),
                    collapsed: g.collapsed,
                });
                x += g.label_w + gap;
            }
            previous = id;
        }
        if group.is_some_and(|g| g.collapsed) {
            let rect = Rect::new(x, item_top, x, item_bottom);
            items.push(Item { id: tab.id, rect, close: None, pinned: false, group: id, hidden: true });
            continue;
        }
        let w = if tab.pinned { pinned_w } else { normal_w };
        let rect = Rect::new(x, item_top, x + w, item_bottom);
        let close = (!tab.pinned && w >= m.px(80)).then(|| {
            let size = m.px(20);
            let cy = (rect.top + rect.bottom) / 2;
            Rect::new(rect.right - m.px(4) - size, cy - size / 2, rect.right - m.px(4), cy + size / 2)
        });
        items.push(Item { id: tab.id, rect, close, pinned: tab.pinned, group: id, hidden: false });
        x += w + gap;
    }
    let new_tab = Rect::new(x, item_top, x + plus_w, item_bottom);
    (items, labels, new_tab)
}

/// The column. `toolbar`: a toolbar crosses the top of the window, as on a
/// top strip (the window's buttons at its right), and the column under it
/// holds only the tabs, with a top strip's sizes. Without it the column
/// holds everything: its caption row, the address field and the gear.
fn layout_vertical(
    tabs: &[TabInfo],
    groups: &[GroupInfo],
    width: i32,
    height: i32,
    m: &Metrics,
    toolbar: bool,
) -> Layout {
    let side = m.px(COLUMN_W).min(width / 2);
    let (pad, row, cell, air) = if toolbar {
        let edge = m.px(TOP_EDGE);
        (edge, m.px(TOP_TAB_H), m.px(TOP_TAB_H), edge)
    } else {
        (m.px(COLUMN_PAD), m.px(COLUMN_ROW), m.px(PINNED_TILE_H), m.px(10))
    };
    let gap = m.px(2);

    let mut items = Vec::with_capacity(tabs.len());
    let (frame, nav, address, start, top, gear_row) = if toolbar {
        // The toolbar: the same row as under the tabs of a top strip.
        let bar = 2 * pad + m.px(CONTROL_H);
        let frame = Frame::new(Rect::new(0, 0, width, bar), m.px(frame::LEAD), m.scale);
        let nav = nav_row(pad, pad, bar - pad, m);
        let right = frame.left() - m.px(frame::NAV_LEAD);
        let gear = Rect::new(right - m.px(SETTINGS_W), pad, right, bar - pad);
        (frame, nav, None, bar + pad, bar, gear)
    } else {
        // The top row is the caption: the window's buttons at its left,
        // back, forward and reload at its right (Arc's column), the rest of
        // it moves the window.
        // The column's pad is its margin on every side of that row: left
        // of the capsule, right of reload, above the row and under it (the
        // first row starts at the caption's bottom).
        let caption = Rect::new(0, 0, side, 2 * pad + m.px(CONTROL_H));
        let frame = Frame::new(caption, pad, m.scale);
        let nav = nav_row(pad, pad, caption.bottom - pad, m);
        // The live page's address, as a field under the caption row.
        let address = Rect::new(pad, caption.bottom, side - pad, caption.bottom + m.px(ADDRESS_H));
        let foot = height - pad - row;
        let gear = Rect::new(side - pad - m.px(SETTINGS_W), foot, side - pad, foot + row);
        (frame, nav, Some(address), address.bottom + m.px(10), 0, gear)
    };
    // Pinned tabs: a grid of three tiles a row, as wide as the column.
    let per_row = PINNED_PER_ROW;
    let tile = (side - 2 * pad - (per_row - 1) * m.px(PINNED_GAP)) / per_row;
    let mut y = start;
    let mut col = 0;
    for tab in tabs.iter().filter(|t| t.pinned) {
        let x = pad + col * (tile + m.px(PINNED_GAP));
        items.push(Item {
            id: tab.id,
            rect: Rect::new(x, y, x + tile, y + cell),
            close: None,
            pinned: true,
            group: None,
            hidden: false,
        });
        col += 1;
        if col == per_row {
            col = 0;
            y += cell + m.px(PINNED_GAP);
        }
    }
    if col > 0 {
        y += cell + m.px(PINNED_GAP);
    }
    if y > start {
        y += air - m.px(PINNED_GAP);
    }
    // Rows; a group is a header with its tabs under it, set in a little
    // (Edge's vertical tabs), with some air around it.
    let mut labels = Vec::new();
    let mut previous = None;
    let mut first = true;
    for tab in tabs.iter().filter(|t| !t.pinned) {
        let group = group_of(tab, groups);
        let id = group.map(|g| g.id);
        if id != previous {
            if !first {
                y += m.px(GROUP_AIR);
            }
            if let Some(g) = group {
                let header = m.px(GROUP_ROW);
                labels.push(Label {
                    id: g.id,
                    rect: Rect::new(pad, y, side - pad, y + header),
                    collapsed: g.collapsed,
                });
                y += header + gap;
            }
            previous = id;
        }
        first = false;
        let left = if group.is_some() { pad + m.px(GROUP_INDENT) } else { pad };
        if group.is_some_and(|g| g.collapsed) {
            let rect = Rect::new(left, y, side - pad, y);
            items.push(Item { id: tab.id, rect, close: None, pinned: false, group: id, hidden: true });
            continue;
        }
        let rect = Rect::new(left, y, side - pad, y + row);
        let (size, inset) = (m.px(CLOSE_SIZE), m.px(CLOSE_INSET));
        let cy = (rect.top + rect.bottom) / 2;
        let close = Some(Rect::new(rect.right - inset - size, cy - size / 2, rect.right - inset, cy + size / 2));
        items.push(Item { id: tab.id, rect, close, pinned: false, group: id, hidden: false });
        y += row + gap;
    }
    if previous.is_some() {
        y += m.px(GROUP_AIR);
    }
    let new_tab = Rect::new(pad, y, side - pad, y + row);
    Layout {
        settings: gear_row,
        strip: Rect::new(0, top, side, height.max(top)),
        content: Rect::new(side, top, width.max(side), height.max(top)),
        items,
        labels,
        new_tab,
        vertical: true,
        frame,
        nav,
        address,
        toolbar,
        ..Default::default()
    }
}

/// The column: its width, the air at its sides, a tab row's height.
const COLUMN_W: i32 = 248;
const COLUMN_PAD: i32 = 10;
const COLUMN_ROW: i32 = 34;
/// A pinned tile's height in the column.
const PINNED_TILE_H: i32 = 42;
/// The corner of the column's address field, its pinned tiles and the
/// tabs of a top strip: a step rounder than a field's.
pub const TILE_RADIUS: f32 = 10.0;
/// The address field of the column: its height.
const ADDRESS_H: i32 = 36;
/// Pinned tabs in the column: tiles a row, and the gap between them.
const PINNED_PER_ROW: i32 = 3;
const PINNED_GAP: i32 = 6;
/// The tabs of a top strip: this wide at most.
const TOP_TAB_MAX_W: i32 = 220;
/// A top strip's air: above the tabs, between the tabs and the toolbar,
/// and under the toolbar. The same each time, so no row looks pressed
/// against its neighbour.
pub const TOP_EDGE: i32 = 6;
/// The address pill of the toolbar: as high as the controls beside it.
const ADDRESS_BAR_H: i32 = CONTROL_H;

/// An address as the strip shows it: the host, then the rest (path and
/// query), without the scheme, a leading "www." and the "user:password@" of
/// an address with a scheme. That part is never shown: in
/// `https://accounts.google.com@evil.example/` the host is `evil.example`,
/// and a name in front of the "@" must not pass for it. A backslash ends the
/// host as a slash does (the engine reads it so).
pub fn address_parts(url: &str) -> (&str, &str) {
    let (host, rest) = crate::omnibox::split_authority(url);
    (host.strip_prefix("www.").unwrap_or(host), rest)
}

/// The column with icons only. The caption is a slim row over the column
/// and the page, as when the tabs are hidden: the window's buttons, back,
/// forward and reload, and at its right the gear. Under it, a column one
/// pinned tab wide: the pinned tabs, then one icon per row, a group's header
/// as a short bar of its colour, and the + button.
fn layout_compact(tabs: &[TabInfo], groups: &[GroupInfo], width: i32, height: i32, m: &Metrics) -> Layout {
    let edge = m.px(frame::LEAD);
    let bar = 2 * edge + m.px(CONTROL_H);
    let caption = Rect::new(0, 0, width, bar);
    let frame = Frame::new(caption, edge, m.scale);
    let nav = nav_row(edge, edge, bar - edge, m);
    let right = frame.left() - m.px(frame::NAV_LEAD);
    let settings = Rect::new(right - m.px(SETTINGS_W), edge, right, bar - edge);
    let pad = m.px(COMPACT_PAD);
    let cell = m.px(COMPACT_CELL);
    let side = (2 * pad + cell).min(width / 2);
    // Every tile a square: a row is as high as the column is wide.
    let (row, gap) = (cell, m.px(2));

    let mut items = Vec::with_capacity(tabs.len());
    let mut y = bar + pad;
    for tab in tabs.iter().filter(|t| t.pinned) {
        let rect = Rect::new(pad, y, pad + cell, y + cell);
        items.push(Item { id: tab.id, rect, close: None, pinned: true, group: None, hidden: false });
        y += cell + gap;
    }
    if !items.is_empty() {
        y += m.px(6);
    }
    let mut labels = Vec::new();
    let mut previous = None;
    let mut first = true;
    for tab in tabs.iter().filter(|t| !t.pinned) {
        let group = group_of(tab, groups);
        let id = group.map(|g| g.id);
        if id != previous {
            if !first {
                y += m.px(GROUP_AIR);
            }
            if let Some(g) = group {
                let header = m.px(GROUP_ROW);
                labels.push(Label {
                    id: g.id,
                    rect: Rect::new(pad, y, pad + cell, y + header),
                    collapsed: g.collapsed,
                });
                y += header + gap;
            }
            previous = id;
        }
        first = false;
        if group.is_some_and(|g| g.collapsed) {
            let rect = Rect::new(pad, y, pad + cell, y);
            items.push(Item { id: tab.id, rect, close: None, pinned: false, group: id, hidden: true });
            continue;
        }
        let rect = Rect::new(pad, y, pad + cell, y + row);
        items.push(Item { id: tab.id, rect, close: None, pinned: false, group: id, hidden: false });
        y += row + gap;
    }
    if previous.is_some() {
        y += m.px(GROUP_AIR);
    }
    Layout {
        settings,
        strip: Rect::new(0, bar, side, height.max(bar)),
        content: Rect::new(side, bar, width.max(side), height.max(bar)),
        items,
        labels,
        new_tab: compact_plus(side, y - gap, m),
        vertical: true,
        compact: true,
        frame,
        nav,
        ..Default::default()
    }
}

/// The compact column's +: a button of the top row's size (a 28 px square,
/// the corner of back and forward), centred in the column with the
/// column's pad of air above it, so it reads as a button and not a tab.
fn compact_plus(side: i32, last: i32, m: &Metrics) -> Rect {
    let size = m.px(CONTROL_H);
    let left = (side - size) / 2;
    let top = last + m.px(COMPACT_PAD);
    Rect::new(left, top, left + size, top + size)
}

/// The side of the compact column's tiles (tabs, pinned tabs and
/// bookmarks are all squares): a bookmark tile's height.
const COMPACT_CELL: i32 = 36;
/// The compact column's air at the sides of its tiles.
pub const COMPACT_PAD: i32 = 8;

impl Layout {
    /// The site icon at the left end of the toolbar's address pill (a top
    /// strip): a square of the pill's height, and a little more.
    pub fn site_info(&self) -> Option<Rect> {
        let a = self.address.filter(|_| self.toolbar)?;
        Some(Rect::new(a.left, a.top, a.left + a.height() + a.height() / 4, a.bottom))
    }

    /// The gear and its controls are at the foot of the column (a column
    /// with no toolbar over it, and not the compact one).
    pub fn gear_at_foot(&self) -> bool {
        self.vertical && !self.compact && !self.toolbar
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        if let Some(button) = self.frame.button_at(x, y) {
            return Some(Hit::Window(button));
        }
        if let Some(i) = self.nav.iter().position(|r| r.contains(x, y)) {
            return Some(Hit::Nav(NavButton::ALL[i]));
        }
        if self.settings.contains(x, y) {
            return Some(Hit::Settings);
        }
        if self.sound.contains(x, y) {
            return Some(Hit::Sound);
        }
        if self.music.contains(x, y) {
            return Some(Hit::Music);
        }
        if self.shield.contains(x, y) {
            return Some(Hit::Shield);
        }
        if self.media_dl.contains(x, y) {
            return Some(Hit::MediaDl);
        }
        // Beside the gear, also where the gear is out of the strip (the top
        // bar of side tabs).
        if self.extensions.contains(x, y) {
            return Some(Hit::Extensions);
        }
        if let Some(i) = self.extension_marks.iter().position(|r| r.contains(x, y)) {
            return Some(Hit::PinnedExtension(i));
        }
        if self.zoom.is_some_and(|z| z.rect.contains(x, y)) {
            return Some(Hit::Zoom);
        }
        if self.update.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Update);
        }
        // On the toolbar, also where it is out of the strip (over the column).
        if self.profile.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Profile);
        }
        if let Some(hit) = self.bookmarks.hit(x, y) {
            return Some(hit);
        }
        if self.site_info().is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::SiteInfo);
        }
        if self.address.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Address);
        }
        if !self.strip.contains(x, y) {
            return None;
        }
        if self.space_mark.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::SpaceMark);
        }
        if let Some(label) = self.labels.iter().find(|l| l.rect.contains(x, y)) {
            return Some(Hit::Group(label.id));
        }
        for item in self.items.iter().filter(|i| !i.hidden) {
            if item.rect.contains(x, y) {
                if item.close.is_some_and(|c| c.contains(x, y)) {
                    return Some(Hit::Close(item.id));
                }
                return Some(Hit::Tab(item.id));
            }
        }
        self.new_tab.contains(x, y).then_some(Hit::NewTab)
    }

    /// Where a tab dragged to (x, y) would land: in the place of the tab
    /// there (taking its group), right before a group when over its label,
    /// or at the end, out of any group, past the last tab.
    pub fn drop_at(&self, x: i32, y: i32) -> Option<Drop> {
        if let Some(label) = self.labels.iter().find(|l| l.rect.contains(x, y)) {
            return Some(Drop::BeforeGroup(label.id));
        }
        let over = self.items.iter().position(|item| {
            let r = item.rect;
            if item.hidden {
                false
            } else if self.vertical && !item.pinned {
                y < r.bottom
            } else {
                r.contains(x, y) || (y < r.bottom && x < r.right)
            }
        });
        if let Some(index) = over {
            return Some(Drop::Tab(index));
        }
        let last = self.items.iter().rev().find(|i| !i.hidden)?;
        let past = if self.vertical { y >= last.rect.bottom } else { x >= last.rect.right };
        (past && self.strip.contains(x, y)).then_some(Drop::End)
    }
}

pub struct Paint<'a> {
    pub layout: &'a Layout,
    pub tabs: &'a [TabInfo<'a>],
    pub active: Option<u64>,
    pub palette: &'a Palette,
    pub hint: Option<&'a str>,
    pub scale: f32,
    /// Split pairs (left, right), drawn on one shared ground.
    pub pairs: &'a [(u64, u64)],
    /// Tab groups: their labels and colours.
    pub tab_groups: &'a [GroupInfo<'a>],
    /// Extra flat areas over the content (the split divider and focus line).
    pub fills: &'a [(Rect, Rgb)],
    /// Initials of the pinned extensions, in `layout.extension_marks` order.
    pub extension_initials: &'a [char],
    pub motion: &'a Motion,
    /// The window is maximized: the middle button draws "restore".
    pub maximized: bool,
    /// A window button held down.
    pub pressed: Option<WindowButton>,
    /// The window is the active one: its buttons wear their full ink.
    pub window_active: bool,
    /// Which of back, forward and reload can act.
    pub nav: NavState,
    /// How far the tab list is slid sideways, in px: a swipe between
    /// spaces moves it with the fingers (0 at rest).
    pub tabs_dx: f32,
    /// The live tab's page is shown as secure (`omnibox::is_secure`): it is
    /// https and its host had no certificate error.
    pub address_secure: bool,
    pub window_muted: bool,
    pub window_volume: u8,
    pub music_playing: bool,
    pub shield_up: bool,
    pub shield_blocked: u64,
    pub media_downloading: bool,
}

impl From<Rect> for RectF {
    fn from(r: Rect) -> Self {
        RectF::new(r.left as f32, r.top as f32, r.right as f32, r.bottom as f32)
    }
}

/// Draws the strip and, when there is no page on screen, the empty page
/// with its hint.
pub fn paint(g: &Painter, width: i32, height: i32, p: &Paint) {
    let pal = p.palette;
    let px = |v: f32| v * p.scale;

    g.fill(RectF::new(0.0, 0.0, width as f32, height as f32), pal.chrome);
    // The page's ground: what an empty tab (or the space behind a page that
    // has not drawn yet) shows. The field floats on it, as on a page.
    if p.layout.card {
        // A hairline ring just outside the card; the corner windows draw
        // its curve over the page.
        let radii = card_radii(p.layout.content, width, height, p.scale, p.maximized);
        let mut ring = rounded_points(RectF::from(p.layout.content).inset(-0.5, -0.5), radii.map(|r| r + 0.5));
        ring.push(ring[0]);
        g.polyline(&ring, 1.0, pal.line);
        g.polygon(&rounded_points(p.layout.content.into(), radii), pal.field);
    } else {
        g.fill(p.layout.content.into(), pal.field);
    }

    // The column coming back slides in from the window's edge.
    let dx = -(1.0 - p.motion.rail()) * p.layout.strip.width() as f32;
    g.offset(dx, 0.0, |g| paint_strip(g, p));

    // Over the page: the split's divider, and its focus line sliding to
    // the page that has the keyboard (as the tabs' indicator does).
    for &(rect, color) in p.fills {
        if color == pal.accent {
            g.fill(p.motion.indicator_rect(rect), color);
        } else {
            g.fill(rect.into(), color);
        }
    }

    if let Some(hint) = p.hint {
        let font = Font::new(px(size::TEXT), size::REGULAR, Align::Center);
        g.text(hint, p.layout.content.into(), font, pal.ink_asleep);
    }
}

fn paint_strip(g: &Painter, p: &Paint) {
    paint_tab_list(g, p);
    paint_controls(g, p);
}

/// Where the tab list is drawn: the column, or the tabs' row of a top
/// strip up to the window's buttons. On a top strip the tabs, past their
/// smallest width, run on under the buttons: they are cut short of them. A list sliding between spaces is cut
/// to it too.
pub fn tabs_area(layout: &Layout, scale: f32) -> RectF {
    if layout.vertical || layout.strip.width() == 0 {
        return RectF::from(layout.strip);
    }
    if layout.address.is_none() {
        // One row: between reload and the controls.
        let left = layout.nav[2].right + frame::px(2, scale);
        let right = leftmost_control(layout).left - frame::px(2, scale);
        return RectF::new(left as f32, 0.0, right.max(left) as f32, layout.tab_row as f32);
    }
    let right = layout.frame.left() - frame::px(2, scale);
    RectF::new(0.0, 0.0, right as f32, layout.tab_row as f32)
}

/// The rows the tab list takes in the column, top and bottom: from its
/// first tab or label to the + button under the last. None on a top strip,
/// whose list is the strip's one row.
pub fn list_rows(layout: &Layout) -> Option<(i32, i32)> {
    if !layout.vertical || layout.strip.width() == 0 {
        return None;
    }
    let rects = layout.items.iter().map(|i| i.rect).chain(layout.labels.iter().map(|l| l.rect));
    let rows = rects.chain([layout.new_tab]).filter(|r| r.height() > 0);
    rows.fold(None, |rows: Option<(i32, i32)>, r| match rows {
        Some((top, bottom)) => Some((top.min(r.top), bottom.max(r.bottom))),
        None => Some((r.top, r.bottom)),
    })
}

/// The tab list (split grounds, the live card, the tabs, the group labels
/// and the + button), slid by `p.tabs_dx` and cut to `tabs_area`. A swipe
/// draws the neighbour space's list this way too, beside this one.
pub fn paint_tab_list(g: &Painter, p: &Paint) {
    g.clip(tabs_area(p.layout, p.scale), |g| g.offset(p.tabs_dx, 0.0, |g| paint_list(g, p)));
}

fn paint_list(g: &Painter, p: &Paint) {
    let pal = p.palette;
    let px = |v: f32| v * p.scale;
    let radius = px(size::RADIUS);

    // A pair in split view reads as one thing: one faint ground under both.
    for &(left, right) in p.pairs {
        let find = |id: u64| p.layout.items.iter().find(|i| i.id == id).map(|i| p.motion.rect_of(i));
        let (Some(a), Some(b)) = (find(left), find(right)) else { continue };
        let shapes = if a.top == b.top || a.left == b.left {
            vec![RectF::new(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom))]
        } else {
            vec![a, b]
        };
        for shape in shapes {
            g.round(shape.inset(-px(2.0), -px(2.0)), radius + px(2.0), pal.tab_tile);
        }
    }
    // The partner of the active tab is on screen too: its label reads as such.
    let shown_partner = p.active.and_then(|a| {
        p.pairs.iter().find_map(|&(l, r)| {
            if l == a {
                Some(r)
            } else if r == a {
                Some(l)
            } else {
                None
            }
        })
    });

    paint_tabs(g, p, shown_partner);
    paint_new_tab(g, p);
}

/// The + button, after the last tab (the "New tab" row in the column).
fn paint_new_tab(g: &Painter, p: &Paint) {
    if p.layout.strip.width() == 0 {
        return;
    }
    let pal = p.palette;
    let px = |v: f32| v * p.scale;
    let plus = p.motion.rect_of_new_tab(p.layout);
    let over = p.motion.hover(HoverKey::NewTab);
    ghost_ground(g, plus, px(size::RADIUS), over, p.motion.pressed(HoverKey::NewTab), pal);
    let ink = pal.ink_asleep.mix(pal.ink_muted, over);
    if p.layout.vertical && !p.layout.compact {
        let mark_x = plus.left + px(8.0);
        let (_, cy) = plus.center();
        draw_plus(g, RectF::new(mark_x, cy - px(8.0), mark_x + px(16.0), cy + px(8.0)), px(4.5), ink, p.scale);
        let text = RectF::new(mark_x + px(24.0), plus.top, plus.right - px(8.0), plus.bottom);
        let text_size = if p.layout.toolbar { size::TEXT_SMALL } else { size::TEXT };
        g.text("New tab", text, Font::new(px(text_size), size::REGULAR, Align::Leading), ink);
    } else {
        draw_plus(g, plus, px(5.0), ink, p.scale);
    }
}

/// The group lines, the live tab's card, the tabs and the group labels.
fn paint_tabs(g: &Painter, p: &Paint, shown_partner: Option<u64>) {
    let pal = p.palette;
    let radius = TILE_RADIUS * p.scale;
    paint_group_lines(g, p);

    // The live tab's card first, on its own, under the titles. When a
    // group folds over the live tab it fades in on the next one.
    let tabs = order_like(p.layout, p.tabs);
    if let Some((item, tab)) = p.layout.items.iter().zip(&tabs).find(|(i, _)| p.active == Some(i.id)) {
        let ground = if tab.private { pal.private_tab } else { pal.tab_active };
        let opacity = p.motion.opacity_of(item.id) * p.motion.live_opacity();
        let rect = p.motion.live_rect(p.motion.rect_of(item));
        if opacity > 0.0 && !item.hidden && p.motion.lift().is_none_or(|l| l.id != item.id) {
            let fill = Color::from(ground).with_alpha(opacity);
            g.ring_card(rect, radius, fill, pal.dark, opacity, p.scale);
        }
    }
    let lifted = p.motion.lift();
    if !p.layout.vertical {
        paint_separators(g, p);
    }

    let row = 32.0 * p.scale;
    for (item, tab) in p.layout.items.iter().zip(&tabs) {
        if lifted.is_some_and(|l| l.id == item.id) {
            continue;
        }
        let rect = p.motion.rect_of(item);
        // Folded into its group's label, or on its way there: cut to what
        // is left of it.
        if rect.width() < 1.0 || rect.height() < 1.0 || !g.visible(rect.inset(-row / 4.0, -row / 4.0)) {
            continue;
        }
        let folding = item.hidden
            || (rect.width() - item.rect.width() as f32).abs() > 0.5
            || (rect.height() - item.rect.height() as f32).abs() > 0.5;
        if folding && item.group.is_some() {
            // In the column the row keeps its height under the shrinking
            // clip, so its title slides away instead of squashing; either
            // way it fades with what is left of it.
            let (whole, fade) = if p.layout.vertical {
                (RectF::new(rect.left, rect.top, rect.right, rect.top + row), fold_fade(rect.height() / row))
            } else {
                (rect, fold_fade((rect.width() - 8.0 * p.scale) / (48.0 * p.scale)))
            };
            if fade > 0.0 {
                g.clip(rect, |g| paint_tab(g, p, item, tab, whole, shown_partner, fade));
            }
        } else {
            paint_tab(g, p, item, tab, rect, shown_partner, 1.0);
        }
    }
    // The held tab last, over the others: raised on its card while it
    // follows the pointer, faded in its place while it is out.
    if let Some(lift) = lifted
        && let Some((item, tab)) = p.layout.items.iter().zip(&tabs).find(|(i, _)| i.id == lift.id)
    {
        let rect = p.motion.rect_of(item);
        if lift.out {
            paint_tab(g, p, item, tab, rect, shown_partner, 0.35);
        } else {
            let ground = if tab.private { pal.private_tab } else { pal.tab_active };
            g.ring_card(rect, radius, ground, pal.dark, 1.0, p.scale);
            g.ring_card(rect, radius, ground, pal.dark, 1.0, p.scale);
            paint_tab(g, p, item, tab, rect, shown_partner, 1.0);
        }
    }
    paint_labels(g, p);
}

/// A faint line between two tabs of a top strip that rest side by side:
/// none next to the live tab, a pinned one or one under the pointer.
fn paint_separators(g: &Painter, p: &Paint) {
    let quiet =
        |i: &Item| !i.pinned && !i.hidden && p.active != Some(i.id) && p.motion.hover(HoverKey::Tab(i.id)) == 0.0;
    let h = 16.0 * p.scale;
    for pair in p.layout.items.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if !quiet(a) || !quiet(b) || a.group != b.group {
            continue;
        }
        let rect = p.motion.rect_of(b);
        let (_, cy) = rect.center();
        let x = (rect.left - p.scale).round();
        g.fill(RectF::new(x, cy - h / 2.0, x + p.scale.round().max(1.0), cy + h / 2.0), p.palette.line);
    }
}

/// How opaque a folding tab is for how much of it is left (0..1): it is
/// gone a little before its room is, so nothing squeezes at the end.
fn fold_fade(left: f32) -> f32 {
    let t = ((left - 0.15) / 0.85).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One tab: its ground, its mark or icon, its title and its cross.
fn paint_tab(g: &Painter, p: &Paint, item: &Item, tab: &TabInfo, rect: RectF, shown_partner: Option<u64>, fade: f32) {
    let pal = p.palette;
    let px = |v: f32| v * p.scale;
    let radius = px(TILE_RADIUS);
    let vertical = p.layout.vertical;
    {
        let active = p.active == Some(item.id);
        let hover = p.motion.hover(HoverKey::Tab(item.id)) * fade;
        let opacity = p.motion.opacity_of(item.id) * fade;
        if !active {
            // A pinned tile of the column rests on a ground; on a top strip
            // the pinned tabs float as the others do.
            if item.pinned && vertical {
                g.round(rect, radius, Color::from(pal.tab_tile.mix(pal.tab_hover, hover)).with_alpha(opacity));
            } else if hover > 0.0 {
                g.round(rect, radius, Color::from(pal.tab_hover).with_alpha(hover));
            }
        }
        let ink = if shown_partner == Some(item.id) || active {
            pal.ink
        } else if tab.asleep {
            pal.ink_asleep
        } else {
            // A row of the column reads as a sidebar item (ink-quiet).
            let rest = if vertical { pal.ink_quiet } else { pal.ink_muted };
            rest.mix(pal.ink, hover)
        };
        let ink = Color::from(ink).with_alpha(opacity);

        let mark = px(size::MARK);
        let (cx, cy) = rect.center();
        let centred = item.pinned || p.layout.compact;
        let mark_x = if centred { cx - mark / 2.0 } else { rect.left + px(10.0) };
        let mark_rect = RectF::new(mark_x, cy - mark / 2.0, mark_x + mark, cy + mark / 2.0);
        if tab.loading {
            let r = px(5.5);
            let (mx, my) = mark_rect.center();
            g.arc(mx, my, r, 0.0, std::f32::consts::TAU - 0.01, px(1.5), Color::from(pal.ink_muted).with_alpha(0.25));
            g.arc(mx, my, r, p.motion.spin(), 1.9, px(1.5), pal.accent);
        } else if let Some(icon) = &tab.icon {
            let opacity = opacity * if tab.asleep && !active { 0.55 } else { 1.0 };
            let px = &icon.pixels;
            g.image(&px.data, px.width, px.height, snap(mark_rect), opacity);
        } else {
            draw_mark(g, mark_rect, tab.initial, tab.private, tab.asleep && !active, pal, p.scale);
        }

        if !item.pinned && !p.layout.compact && rect.width() >= px(56.0) {
            let air = if vertical { 10.0 } else { 8.0 };
            let mut text = RectF::new(mark_rect.right + px(air), rect.top, rect.right - px(8.0), rect.bottom);
            let close_shown = item.close.is_some() && (active || hover > 0.0);
            if close_shown {
                text.right -= px(18.0);
            }
            // One weight for every tab: a heavier active title is wider and
            // shifts as the selection moves. The ink alone says which is live.
            let text_size = if vertical && !p.layout.toolbar { size::TEXT } else { size::TEXT_SMALL };
            let font = Font::new(px(text_size), size::REGULAR, Align::Leading);
            g.text(tab.label, text, font, ink);
            if let Some(close) = item.close.filter(|_| close_shown) {
                // The cross rides with its tab while the tab glides.
                let dx = rect.left - item.rect.left as f32;
                let dy = rect.top - item.rect.top as f32;
                let close = RectF::from(close);
                let close = RectF::new(close.left + dx, close.top + dy, close.right + dx, close.bottom + dy);
                let over = p.motion.hover(HoverKey::Close(item.id));
                if over > 0.0 {
                    let under = if active { pal.tab_hover } else { pal.pin_live };
                    g.round(close, px(size::RADIUS_CONTROL), Color::from(under).with_alpha(over));
                }
                let strength = if active { 1.0 } else { hover };
                let ink = Color::from(pal.ink_muted.mix(pal.ink, over)).with_alpha(strength);
                draw_cross(g, close, px(3.5), ink, p.scale);
            }
        }
    }
}

/// What joins a group's tabs: a fine line under them on a top strip (from
/// the label to the last tab, as Chrome's), a hairline guide down from the
/// header's dot in the column. It shortens with the tabs as the group folds.
fn paint_group_lines(g: &Painter, p: &Paint) {
    let px = |v: f32| v * p.scale;
    for label in &p.layout.labels {
        let Some(info) = p.tab_groups.iter().find(|i| i.id == label.id) else { continue };
        let tone = group_tone(info.color, p.palette.dark);
        let opacity = p.motion.opacity_of(label.id);
        let at = p.motion.rect_of_label(label);
        let members = p.layout.items.iter().filter(|i| i.group == Some(label.id)).map(|i| p.motion.rect_of(i));
        if p.layout.compact {
            continue;
        }
        if p.layout.vertical {
            let bottom = members.map(|r| r.bottom).fold(at.bottom, f32::max);
            if bottom - at.bottom > px(6.0) {
                // The group's own colour, opaque (it fades only while the
                // group folds), square and on whole pixels.
                let (x, w) = guide_line(at.left, p.scale);
                let line = Color::from(tone.fill).with_alpha(opacity);
                let start = (header_mark_y(at, p.scale) + px(6.0)).round();
                g.fill(RectF::new(x, start, x + w, (bottom - px(4.0)).round()), line);
            }
        } else {
            let right = members.map(|r| r.right).fold(at.right, f32::max);
            if right - at.right > px(1.0) {
                let top = at.bottom + px(2.0);
                // Folded, the line would only underline the chip: it fades
                // out as the tabs fold in.
                let line = Color::from(tone.fill).with_alpha(0.8 * opacity * (1.0 - p.motion.fold_of(label.id)));
                g.round(RectF::new(at.left + px(4.0), top, right - px(4.0), top + px(1.5)), px(0.75), line);
            }
        }
    }
}

/// Each group's label. On a top strip, a chip of the group's colour at a
/// tint, with its name in that colour (or a small dot when it has none).
/// In the column, a heading over its tabs: the dot the guide line hangs
/// from, the name in the group's colour, the count while folded and a
/// chevron that turns as it folds.
fn paint_labels(g: &Painter, p: &Paint) {
    let pal = p.palette;
    let px = |v: f32| v * p.scale;
    for label in &p.layout.labels {
        let Some(info) = p.tab_groups.iter().find(|i| i.id == label.id) else { continue };
        let tone = group_tone(info.color, pal.dark);
        let rect = p.motion.rect_of_label(label);
        if rect.width() < 1.0 {
            continue;
        }
        let opacity = p.motion.opacity_of(label.id);
        let over = p.motion.hover(HoverKey::Group(label.id));
        let fold = p.motion.fold_of(label.id);
        let (_, cy) = rect.center();
        let dot = px(DOT);
        let named = !info.name.trim().is_empty();
        let name_ink = Color::from(tone.ink).with_alpha(opacity);
        if p.layout.compact {
            paint_compact_header(g, p, info, rect, opacity, over, fold);
        } else if p.layout.vertical {
            paint_header(g, p, info, rect, opacity, over, fold);
        } else {
            let h = px(CHIP_H);
            let chip = RectF::new(rect.left, cy - h / 2.0, rect.right, cy + h / 2.0);
            let tint = group_tint(pal.dark) * (1.0 + 0.7 * over);
            g.round(chip, px(size::RADIUS_CONTROL), Color::from(tone.fill).with_alpha(tint * opacity));
            if named {
                if chip.width() > px(2.0 * LABEL_PAD as f32) {
                    g.text(info.name, chip.inset(px(LABEL_PAD as f32), 0.0), label_font(p.scale), name_ink);
                }
            } else {
                let (cx, _) = chip.center();
                g.round(
                    RectF::new(cx - dot / 2.0, cy - dot / 2.0, cx + dot / 2.0, cy + dot / 2.0),
                    dot / 2.0,
                    Color::from(tone.fill).with_alpha(opacity),
                );
            }
        }
    }
}

/// A group's header in the column: the dot the guide line hangs from, the
/// name in muted ink, the count while folded and a chevron that turns as it
/// folds. No ground, at rest or under the pointer: a hover only lifts the
/// ink. The dot, the count and the chevron are centred on the name's
/// lowercase letters (from the font's metrics), not on the row.
fn paint_header(g: &Painter, p: &Paint, info: &GroupInfo, rect: RectF, opacity: f32, over: f32, fold: f32) {
    let pal = p.palette;
    let px = |v: f32| v * p.scale;
    let tone = group_tone(info.color, pal.dark);
    let font = header_font(p.scale);
    let mid = header_mark_y(rect, p.scale);
    let (line_x, line_w) = guide_line(rect.left, p.scale);
    let dx = line_x + line_w / 2.0;
    let chevron_x = chevron_center_x(rect.right, p.scale);
    let mut room = chevron_x - px(10.0);
    if fold > 0.0 {
        let count = info.count.to_string();
        let font = Font { align: Align::Trailing, ..font };
        let ink = Color::from(pal.ink_asleep).with_alpha(opacity * fold);
        g.text(&count, RectF::new(room - px(24.0), rect.top, room, rect.bottom), font, ink);
        room -= px(28.0) * fold;
    }
    let d = px(HEADER_DOT);
    let fill = Color::from(tone.fill).with_alpha(opacity);
    g.round(RectF::new(dx - d / 2.0, mid - d / 2.0, dx + d / 2.0, mid + d / 2.0), d / 2.0, fill);
    let name_ink = Color::from(pal.ink_muted.mix(pal.ink, over)).with_alpha(opacity);
    g.text(&info.title, RectF::new(dx + px(10.0), rect.top, room, rect.bottom), font, name_ink);
    let ink = Color::from(pal.ink_asleep.mix(pal.ink_muted, over)).with_alpha(opacity);
    draw_chevron(g, (chevron_x, mid), fold, ink, p.scale);
}

/// A group's header in the compact column: a short bar of the group's
/// colour across the tile, which shrinks to a dot as the group folds. The
/// pointer lifts it.
#[allow(clippy::too_many_arguments)]
fn paint_compact_header(g: &Painter, p: &Paint, info: &GroupInfo, rect: RectF, opacity: f32, over: f32, fold: f32) {
    let px = |v: f32| v * p.scale;
    let tone = group_tone(info.color, p.palette.dark);
    let (cx, cy) = rect.center();
    let h = px(4.0);
    let half = (px(12.0) * (1.0 - fold) + px(3.0) * fold).max(h / 2.0);
    let alpha = opacity * (0.75 + 0.25 * over);
    let bar = RectF::new(cx - half, cy - h / 2.0, cx + half, cy + h / 2.0);
    g.round(bar, h / 2.0, Color::from(tone.fill).with_alpha(alpha));
}

/// A small chevron, turning from pointing down (open) to pointing right
/// (`folded` 1) as the group folds.
fn draw_chevron(g: &Painter, (cx, cy): (f32, f32), folded: f32, ink: Color, scale: f32) {
    let s = |v: f32| v * scale;
    let (sin, cos) = ((1.0 - folded.clamp(0.0, 1.0)) * std::f32::consts::FRAC_PI_2).sin_cos();
    let turn = |(x, y): (f32, f32)| (cx + s(x * cos - y * sin), cy + s(x * sin + y * cos));
    let points = [turn((-1.5, -3.5)), turn((2.0, 0.0)), turn((-1.5, 3.5))];
    g.polyline(&points, s(1.4), ink);
}

/// The + button, the strip's edge line, the extensions, the gear and the
/// window's buttons.
fn paint_controls(g: &Painter, p: &Paint) {
    let pal = p.palette;
    let px = |v: f32| v * p.scale;
    let radius = px(size::RADIUS);
    let vertical = p.layout.vertical;

    if p.layout.strip.width() > 0 && !p.layout.card {
        let s = p.layout.strip;
        let line = if vertical {
            RectF::new(s.right as f32 - 1.0, s.top as f32, s.right as f32, s.bottom as f32)
        } else {
            RectF::new(0.0, s.bottom as f32 - 1.0, s.right as f32, s.bottom as f32)
        };
        g.fill(line, pal.line);
    }

    if let Some(field) = p.layout.address {
        paint_address_field(g, field, p);
    }

    if p.layout.extensions.width() > 0 {
        let button: RectF = p.layout.extensions.into();
        let over = p.motion.hover(HoverKey::Extensions);
        ghost_ground(g, button, radius, over, p.motion.pressed(HoverKey::Extensions), pal);
        draw_puzzle(g, button, pal.ink_muted.mix(pal.ink, over), p.scale);
        for (i, (mark, initial)) in p.layout.extension_marks.iter().zip(p.extension_initials).enumerate() {
            let mark: RectF = (*mark).into();
            let over = p.motion.hover(HoverKey::PinnedExtension(i));
            if over > 0.0 {
                g.round(mark, radius, Color::from(pal.tab_hover).with_alpha(over));
            }
            let (cx, cy) = mark.center();
            let m = px(size::MARK);
            let square = RectF::new(cx - m / 2.0, cy - m / 2.0, cx + m / 2.0, cy + m / 2.0);
            draw_mark(g, square, *initial, false, false, pal, p.scale);
        }
    }

    // Collapsed or compact: the caption row stands over the page, with its line.
    if (p.layout.strip.width() == 0 || p.layout.compact) && !p.layout.card && p.layout.frame.caption.width() > 0 {
        let c = p.layout.frame.caption;
        g.fill(RectF::new(0.0, c.bottom as f32 - 1.0, c.right as f32, c.bottom as f32), pal.line);
    }
    if p.layout.settings.width() > 0 {
        let gear: RectF = p.layout.settings.into();
        let over = p.motion.hover(HoverKey::Settings);
        ghost_ground(g, gear, radius, over, p.motion.pressed(HoverKey::Settings), pal);
        draw_gear(g, gear, pal.ink_muted.mix(pal.ink, over), p.scale);
    }
    if p.layout.sound.width() > 0 {
        let btn: RectF = p.layout.sound.into();
        let over = p.motion.hover(HoverKey::Sound);
        ghost_ground(g, btn, radius, over, p.motion.pressed(HoverKey::Sound), pal);
        let muted = p.window_muted || p.window_volume == 0;
        let ink = if muted { pal.accent } else { pal.ink_muted.mix(pal.ink, over) };
        draw_sound(g, btn, ink, muted, p.window_volume, p.scale);
    }
    if p.layout.music.width() > 0 {
        let btn: RectF = p.layout.music.into();
        let over = p.motion.hover(HoverKey::Music);
        ghost_ground(g, btn, radius, over, p.motion.pressed(HoverKey::Music), pal);
        let ink = if p.music_playing { pal.accent } else { pal.ink_muted.mix(pal.ink, over) };
        draw_music(g, btn, ink, p.scale);
    }
    if p.layout.shield.width() > 0 {
        let btn: RectF = p.layout.shield.into();
        let over = p.motion.hover(HoverKey::Shield);
        ghost_ground(g, btn, radius, over, p.motion.pressed(HoverKey::Shield), pal);
        let ink = if p.shield_up { pal.accent } else { pal.ink_muted.mix(pal.ink, over) };
        draw_shield(g, btn, ink, p.shield_up, p.shield_blocked, p.scale);
    }
    if p.layout.media_dl.width() > 0 {
        let btn: RectF = p.layout.media_dl.into();
        let over = p.motion.hover(HoverKey::MediaDl);
        ghost_ground(g, btn, radius, over, p.motion.pressed(HoverKey::MediaDl), pal);
        let ink = if p.media_downloading { pal.accent } else { pal.ink_muted.mix(pal.ink, over) };
        draw_media_dl(g, btn, ink, p.media_downloading, p.scale);
    }
    if let Some(zoom) = p.layout.zoom {
        paint_zoom(g, zoom, p);
    }
    if let Some(update) = p.layout.update {
        paint_update(g, update, p);
    }
    for (button, rect) in NavButton::ALL.into_iter().zip(p.layout.nav) {
        if rect.width() == 0 {
            continue;
        }
        let rect: RectF = rect.into();
        let ink = if p.nav.enabled(button) {
            let over = p.motion.hover(HoverKey::Nav(button));
            ghost_ground(g, rect, radius, over, p.motion.pressed(HoverKey::Nav(button)), pal);
            Color::from(pal.ink_muted.mix(pal.ink, over))
        } else {
            // Unavailable: faint, and nothing answers the pointer.
            Color::from(pal.ink_asleep).with_alpha(if pal.dark { 0.6 } else { 0.7 })
        };
        draw_nav(g, rect, button, p.nav.loading, ink, p.scale);
    }
    frame::paint(g, &p.layout.frame, pal, p.scale, p.maximized, p.window_active, p.pressed, |b| {
        p.motion.hover(HoverKey::Window(b))
    });
}

/// The address field, on the soft ground of a pinned tab. In the column:
/// the live page's host in full ink and the rest quieter. In a top strip's
/// toolbar: a pill with the host alone, centred. With no live page, the
/// hint of the field.
fn paint_address_field(g: &Painter, field: Rect, p: &Paint) {
    let pal = p.palette;
    let px = |v: f32| v * p.scale;
    let rect: RectF = field.into();
    let over = p.motion.hover(HoverKey::Address);
    let pressed = p.motion.pressed(HoverKey::Address);
    let ground = pal.tab_tile.mix(pal.tab_hover, over).mix(pal.pin_live, pressed);
    if p.layout.toolbar {
        // A step lighter than the column's field: on the toolbar it stands
        // alone, with nothing around it to frame it.
        let ground = pal.tab_hover.mix(pal.tab_active, over).mix(pal.pin_live, pressed);
        g.round(rect, rect.height() / 2.0, ground);
        let url = p.tabs.iter().find_map(|t| t.address);
        if let Some(icon) = p.layout.site_info().filter(|_| url.is_some()) {
            // The site's settings (Chrome's page info): a round ground of
            // its own under the pointer, in the pill.
            let icon = RectF::from(icon);
            let (cx, cy) = (icon.left + icon.height() / 2.0 + px(4.0), icon.center().1);
            let d = icon.height() - px(6.0);
            let spot = RectF::new(cx - d / 2.0, cy - d / 2.0, cx + d / 2.0, cy + d / 2.0);
            let over = p.motion.hover(HoverKey::SiteInfo);
            let pressed = p.motion.pressed(HoverKey::SiteInfo);
            if over + pressed > 0.0 {
                let under = pal.tab_active.mix(pal.pin_live, pressed);
                g.round(spot, d / 2.0, Color::from(under).with_alpha((over + pressed).min(1.0)));
            }
            let secure = p.address_secure || url.is_some_and(|u| !u.contains("://"));
            let ink = if secure { pal.ink_muted } else { pal.ink };
            draw_tune(g, cx, cy, ink.into(), p.scale);
        }
        let inner = RectF::new(rect.left + px(36.0), rect.top, rect.right - px(36.0), rect.bottom);
        let font = Font::new(px(size::TEXT), size::REGULAR, Align::Center);
        match url {
            Some(url) => g.text(address_parts(url).0, inner, font, pal.ink),
            None => g.text("Search or enter address", inner, font, pal.ink_muted),
        }
        return;
    }
    g.round(rect, px(TILE_RADIUS), ground);
    let mut text = RectF::new(rect.left + px(12.0), rect.top, rect.right - px(12.0), rect.bottom);
    let font = Font::new(px(size::TEXT), size::REGULAR, Align::Leading);
    let url = p.tabs.iter().find_map(|t| t.address);
    if url.is_some() && p.address_secure {
        let (_, cy) = rect.center();
        draw_lock(g, text.left + px(6.0), cy, pal.ink_muted.into(), p.scale);
        text.left += px(20.0);
    }
    match url {
        Some(url) => draw_address(g, url, text, font, pal.ink.into(), pal.ink_muted.into()),
        None => g.text("Search or enter address", text, font, pal.ink_muted),
    }
}

/// Two sliders, 12 px wide, centred on (`cx`, `cy`): the site's settings.
pub(crate) fn draw_tune(g: &Painter, cx: f32, cy: f32, ink: Color, scale: f32) {
    let s = |v: f32| v * scale;
    let w = s(1.4);
    let r = s(2.2);
    for (dy, knob) in [(-3.0, 2.5), (3.0, -2.5)] {
        let (y, kx) = (cy + s(dy), cx + s(knob));
        g.line((cx - s(6.0), y), (kx - r, y), w, ink);
        g.line((kx + r, y), (cx + s(6.0), y), w, ink);
        g.arc(kx, y, r, 0.0, std::f32::consts::TAU - 0.01, w, ink);
    }
}

/// A padlock 12 px high, centred on (`cx`, `cy`): a secure page.
fn draw_lock(g: &Painter, cx: f32, cy: f32, ink: Color, scale: f32) {
    let s = |v: f32| v * scale;
    let w = s(1.4);
    let body = RectF::new(cx - s(5.0), cy - s(1.0), cx + s(5.0), cy + s(6.0));
    g.outline(body, s(2.0), w, ink);
    let r = s(3.0);
    let top = body.top + w / 2.0;
    g.line((cx - r, top), (cx - r, cy - s(3.0)), w, ink);
    g.line((cx + r, top), (cx + r, cy - s(3.0)), w, ink);
    g.arc(cx, cy - s(3.0), r, -std::f32::consts::FRAC_PI_2, std::f32::consts::PI, w, ink);
}

/// An address on one line: the host in `ink`, then the rest in `quiet`.
fn draw_address(g: &Painter, url: &str, rect: RectF, font: Font, ink: Color, quiet: Color) {
    let (host, rest) = address_parts(url);
    // One pixel of slack: the measure and the drawn text round apart.
    let host_w = (g.measure(host, font) + 1.0).min(rect.width());
    g.text(host, RectF::new(rect.left, rect.top, rect.left + host_w, rect.bottom), font, ink);
    if !rest.is_empty() && host_w < rect.width() {
        g.text(rest, RectF::new(rect.left + host_w, rect.top, rect.right, rect.bottom), font, quiet);
    }
}

/// The zoom chip: the percent in the caption type on a soft ground, as a
/// pinned tab rests. The ground and the ink go darker under the pointer.
fn paint_zoom(g: &Painter, zoom: ZoomChip, p: &Paint) {
    let pal = p.palette;
    let rect: RectF = zoom.rect.into();
    let over = p.motion.hover(HoverKey::Zoom);
    let pressed = p.motion.pressed(HoverKey::Zoom);
    let ground = pal.tab_tile.mix(pal.tab_hover, over).mix(pal.pin_live, pressed);
    g.round(rect, size::RADIUS_CONTROL * p.scale, ground);
    let font = Font::new(size::CAPTION * p.scale, size::MEDIUM, Align::Center);
    g.text(&format!("{}%", zoom.percent), rect, font, pal.ink_muted.mix(pal.ink, over));
}

/// The update chip: the zoom chip's shape and ground, with "Update" in the
/// brand ink. It is the only brand ink on the strip at rest, but it is
/// small, and it is there only while an update waits.
fn paint_update(g: &Painter, update: Rect, p: &Paint) {
    let pal = p.palette;
    let rect: RectF = update.into();
    let over = p.motion.hover(HoverKey::Update);
    let pressed = p.motion.pressed(HoverKey::Update);
    let ground = pal.tab_tile.mix(pal.tab_hover, over).mix(pal.pin_live, pressed);
    g.round(rect, size::RADIUS_CONTROL * p.scale, ground);
    let font = Font::new(size::CAPTION * p.scale, size::MEDIUM, Align::Center);
    g.text("Update", rect, font, pal.accent.mix(pal.accent_hover, over));
}

/// Back and forward as Safari draws them (an open chevron), reload as a
/// circular arrow, or as an X while the page loads (`loading`).
fn draw_nav(g: &Painter, rect: RectF, button: NavButton, loading: bool, ink: Color, scale: f32) {
    let s = |v: f32| v * scale;
    let (cx, cy) = rect.center();
    let w = s(1.5);
    match button {
        NavButton::Back => {
            g.polyline(&[(cx + s(2.5), cy - s(5.5)), (cx - s(3.0), cy), (cx + s(2.5), cy + s(5.5))], w, ink)
        }
        NavButton::Forward => {
            g.polyline(&[(cx - s(2.5), cy - s(5.5)), (cx + s(3.0), cy), (cx - s(2.5), cy + s(5.5))], w, ink)
        }
        NavButton::Reload if loading => {
            let d = s(4.5);
            g.line((cx - d, cy - d), (cx + d, cy + d), w, ink);
            g.line((cx - d, cy + d), (cx + d, cy - d), w, ink);
        }
        NavButton::Reload => {
            let r = s(5.5);
            let (start, sweep) = (0.35, 5.2);
            g.arc(cx, cy, r, start, sweep, s(1.4), ink);
            // The arrowhead where the arc ends, pointing on round.
            let a = start + sweep;
            let (sin, cos) = a.sin_cos();
            let (ex, ey) = (cx + r * sin, cy - r * cos);
            let (tx, ty) = (cos, sin);
            let (nx, ny) = (sin, -cos);
            g.polygon(
                &[
                    (ex + tx * s(2.6), ey + ty * s(2.6)),
                    (ex - tx * s(0.8) + nx * s(2.6), ey - ty * s(0.8) + ny * s(2.6)),
                    (ex - tx * s(0.8) - nx * s(2.6), ey - ty * s(0.8) - ny * s(2.6)),
                ],
                ink,
            );
        }
    }
}

/// A ghost button's ground (the design system's ghost variant): nothing at rest, the
/// hover grey under the pointer, a step deeper while a press is answered.
pub fn ghost_ground(g: &Painter, rect: RectF, radius: f32, over: f32, pressed: f32, pal: &Palette) {
    if over > 0.0 || pressed > 0.0 {
        let fill = pal.tab_hover.mix(pal.pin_live, pressed);
        g.round(rect, radius, Color::from(fill).with_alpha(over.max(pressed)));
    }
}

/// A gear, about 16 px: a ring with eight teeth around a hub, in outline
/// like the puzzle piece beside it.
pub fn draw_gear(g: &Painter, rect: RectF, color: Rgb, scale: f32) {
    let s = |v: f32| v * scale;
    let (cx, cy) = rect.center();
    let w = s(1.3);
    g.arc(cx, cy, s(4.6), 0.0, std::f32::consts::TAU - 0.001, w, color);
    g.arc(cx, cy, s(1.9), 0.0, std::f32::consts::TAU - 0.001, w, color);
    for i in 0..8 {
        let (sin, cos) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
        g.line((cx + s(5.0) * sin, cy - s(5.0) * cos), (cx + s(6.6) * sin, cy - s(6.6) * cos), s(2.1), color);
    }
}

/// A site's stand-in: its first letter on a small rounded square, as the
/// marks in Search's rows. Private tabs wear theirs in violet.
pub fn draw_mark(g: &Painter, rect: RectF, initial: char, private: bool, dim: bool, pal: &Palette, scale: f32) {
    let (tile, letter) = if private {
        (Color::from(pal.private_mark).with_alpha(0.18), Color::from(pal.private_mark))
    } else {
        (Color::from(pal.ink).with_alpha(if pal.dark { 0.10 } else { 0.07 }), Color::from(pal.ink_muted))
    };
    let alpha = if dim { 0.55 } else { 1.0 };
    g.round(rect, size::MARK_RADIUS * scale, tile.with_alpha(alpha));
    let mut buffer = [0u8; 4];
    let upper = initial.to_uppercase().next().unwrap_or(initial);
    let text: &str = upper.encode_utf8(&mut buffer);
    let font = Font::new(size::TEXT_MARK * scale, size::MEDIUM, Align::Center);
    g.text(text, rect, font, letter.with_alpha(alpha));
}

/// A rectangle on whole pixels: an icon drawn at its own size stays sharp.
fn snap(r: RectF) -> RectF {
    let (l, t) = (r.left.round(), r.top.round());
    RectF::new(l, t, l + r.width().round(), t + r.height().round())
}

fn draw_cross(g: &Painter, rect: RectF, arm: f32, ink: Color, scale: f32) {
    let (cx, cy) = rect.center();
    let w = 1.25 * scale;
    g.line((cx - arm, cy - arm), (cx + arm, cy + arm), w, ink);
    g.line((cx - arm, cy + arm), (cx + arm, cy - arm), w, ink);
}

fn draw_plus(g: &Painter, rect: RectF, arm: f32, ink: Rgb, scale: f32) {
    let (cx, cy) = rect.center();
    let w = 1.4 * scale;
    g.line((cx - arm, cy), (cx + arm, cy), w, ink);
    g.line((cx, cy - arm), (cx, cy + arm), w, ink);
}

/// Items are laid out pinned-first in both orientations, as the tab list
/// keeps them; this pairs each item with its tab by id.
fn order_like<'a>(layout: &Layout, tabs: &'a [TabInfo<'a>]) -> Vec<&'a TabInfo<'a>> {
    layout.items.iter().filter_map(|item| tabs.iter().find(|t| t.id == item.id)).collect()
}

/// A puzzle piece, the usual mark for extensions, drawn as an outline:
/// a square with a knob on top and one on the right, about 14 px.
fn draw_puzzle(g: &Painter, rect: RectF, color: Rgb, scale: f32) {
    use std::f32::consts::{FRAC_PI_2, PI};
    let s = |v: f32| v * scale;
    let (cx, cy) = rect.center();
    let (l, t, r, b) = (cx - s(6.0), cy - s(4.0), cx + s(4.0), cy + s(6.0));
    let w = s(1.3);
    let knob = s(2.0);
    let top_knob = cx - s(1.0);
    let side_knob = cy + s(1.0);
    g.polyline(&[(top_knob + knob, t), (r, t), (r, side_knob - knob)], w, color);
    g.arc(r, side_knob, knob, 0.0 - PI, PI, w, color);
    g.polyline(&[(r, side_knob + knob), (r, b), (l, b), (l, t), (top_knob - knob, t)], w, color);
    g.arc(top_knob, t, knob, -FRAC_PI_2, PI, w, color);
}

/// What a hover can rest on, for its fade.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HoverKey {
    Tab(u64),
    Close(u64),
    Group(u64),
    NewTab,
    Extensions,
    PinnedExtension(usize),
    Window(WindowButton),
    Nav(NavButton),
    Settings,
    Sound,
    Music,
    Shield,
    MediaDl,
    Address,
    SiteInfo,
    Zoom,
    Update,
    SpaceMark,
    Profile,
    Bookmark(usize),
    BookmarksMore,
}

impl HoverKey {
    fn of(hit: Hit) -> [Option<HoverKey>; 2] {
        match hit {
            Hit::Tab(id) => [Some(HoverKey::Tab(id)), None],
            Hit::Close(id) => [Some(HoverKey::Tab(id)), Some(HoverKey::Close(id))],
            Hit::Group(id) => [Some(HoverKey::Group(id)), None],
            Hit::NewTab => [Some(HoverKey::NewTab), None],
            Hit::Extensions => [Some(HoverKey::Extensions), None],
            Hit::PinnedExtension(i) => [Some(HoverKey::PinnedExtension(i)), None],
            Hit::Window(b) => [Some(HoverKey::Window(b)), None],
            Hit::Nav(b) => [Some(HoverKey::Nav(b)), None],
            Hit::Settings => [Some(HoverKey::Settings), None],
            Hit::Sound => [Some(HoverKey::Sound), None],
            Hit::Music => [Some(HoverKey::Music), None],
            Hit::Shield => [Some(HoverKey::Shield), None],
            Hit::MediaDl => [Some(HoverKey::MediaDl), None],
            Hit::Address => [Some(HoverKey::Address), None],
            Hit::SiteInfo => [Some(HoverKey::SiteInfo), Some(HoverKey::Address)],
            Hit::Zoom => [Some(HoverKey::Zoom), None],
            Hit::Update => [Some(HoverKey::Update), None],
            Hit::SpaceMark => [Some(HoverKey::SpaceMark), None],
            Hit::Profile => [Some(HoverKey::Profile), None],
            Hit::Bookmark(i) => [Some(HoverKey::Bookmark(i)), None],
            Hit::BookmarksMore => [Some(HoverKey::BookmarksMore), None],
        }
    }
}

/// The strip's motion, worked out at paint time from what changed since the
/// last paint: hovers and presses that fade (a button's 150 ms ease-out),
/// the live tab's card sliding to the newly chosen tab (the tabs'
/// indicator), tabs gliding to their places (follow-shift) and growing or
/// shrinking when one opens, closes or is pinned (morph), a new tab
/// unfolding from nothing, the column sliding in from the edge when it is
/// shown again (the rail), the split's focus line moving between pages and
/// the loading ring. `advance` says whether another frame is wanted and how
/// soon, so the frame clock runs only while something moves. Whatever is
/// moving when its target changes heads to the new one from where it is.
#[derive(Default)]
pub struct Motion {
    last: Option<Instant>,
    now: Option<Instant>,
    hovers: Levels<HoverKey>,
    presses: Levels<HoverKey>,
    /// The live tab's card: where it set off from, and how far along.
    live: Option<(RectF, Tween<f32>)>,
    live_id: Option<u64>,
    live_drawn: Option<RectF>,
    /// The live card fading in on the tab that took over from one a group
    /// folded away.
    live_fade: Option<Tween<f32>>,
    /// Each group label's fold, 0 open to 1 folded (its chevron turns with it).
    folds: HashMap<u64, Tween<f32>>,
    /// Tabs and group labels (their ids never clash) gliding or resizing
    /// toward their place in the layout.
    moves: HashMap<u64, Tween<RectF>>,
    /// The tabs folded into a group's label in the last layout.
    hidden: Vec<u64>,
    /// Tabs that just opened, fading in as they unfold.
    appear: HashMap<u64, Tween<f32>>,
    targets: HashMap<u64, RectF>,
    drawn: HashMap<u64, RectF>,
    strip: Rect,
    /// Where the page was in the last layout: empty for an empty client area.
    content: Rect,
    /// The column (or the strip) coming back in from its edge, 0..1.
    rail: Option<Tween<f32>>,
    /// The split's focus line: its target and its slide.
    indicator: Option<Rect>,
    indicator_prev: Option<Rect>,
    indicator_slide: Option<(RectF, Tween<f32>)>,
    indicator_drawn: Option<RectF>,
    spin: f32,
    /// The next layout is another space's set of tabs: it lands at once
    /// (refer to `swap_tabs`).
    swapping: bool,
    /// Windows' "Show animations in Windows" is off: the ring stands still
    /// (the rest lands at once through `anim::reduced`).
    pub reduced: bool,
    /// The tab held by the pointer in a drag.
    lift: Option<Lift>,
    /// Bookmarks gliding to their place after a drag moved them, by index.
    marks: HashMap<usize, Tween<RectF>>,
    /// The bookmark held in a drag (`lift_bookmark`).
    mark_lift: Option<MarkLift>,
}

/// A bookmark held by the pointer: it follows the pointer along the bar
/// (the others glide out of its way), drawn over them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkLift {
    pub index: usize,
    /// Where its leading edge is: its left on the bar, its top among the
    /// tiles of the column.
    pub at: f32,
    pub vertical: bool,
}

/// A tab held by the pointer: it follows the pointer along the list (the
/// others glide out of its way), drawn over them; pulled out of the
/// window, it stays faded in its place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lift {
    pub id: u64,
    /// Where its leading edge is: its left on a top strip, its top in the
    /// column.
    pub at: f32,
    pub vertical: bool,
    /// Pulled out of the window.
    pub out: bool,
}

impl Lift {
    /// The rect of a lifted tab whose place in the list is `slot`.
    pub fn rect(&self, slot: RectF) -> RectF {
        if self.out {
            return slot;
        }
        if self.vertical {
            RectF::new(slot.left, self.at, slot.right, self.at + slot.height())
        } else {
            RectF::new(self.at, slot.top, self.at + slot.width(), slot.bottom)
        }
    }
}

/// Everything of the strip that glides: tabs, then group labels, with
/// whether each is folded away.
fn placed(layout: &Layout) -> impl Iterator<Item = (u64, Rect, bool)> + '_ {
    layout
        .items
        .iter()
        .map(|i| (i.id, i.rect, i.hidden))
        .chain(layout.labels.iter().map(|l| (l.id, l.rect, false)))
        .chain(std::iter::once((NEW_TAB_KEY, layout.new_tab, false)))
}

/// The + button's key among the moves: no tab or group ever gets it.
const NEW_TAB_KEY: u64 = u64::MAX;

/// A tab that opens unfolds from its leading edge.
fn folded(r: RectF, vertical: bool) -> RectF {
    if vertical { RectF::new(r.left, r.top, r.right, r.top) } else { RectF::new(r.left, r.top, r.left, r.bottom) }
}

impl Motion {
    pub fn new(reduced: bool) -> Self {
        Self { reduced, ..Default::default() }
    }

    /// A press on `key` (the gear, the + button): a flash that fades out.
    pub fn press(&mut self, key: HoverKey) {
        self.presses.pulse(key, Instant::now(), specs::HOVER);
    }

    /// The strip is about to show a different set of tabs (a space
    /// switch): the new list lands at once, with no tab unfolding, gliding
    /// or fading and no live card sliding. The whole list slides instead
    /// (`spaces_ui`).
    pub fn swap_tabs(&mut self) {
        self.swapping = true;
    }

    /// The tab held by the pointer, or None when it is let go: then it
    /// glides from where it was drawn to its place.
    pub fn set_lift(&mut self, lift: Option<Lift>) {
        if lift.is_none()
            && let Some(old) = self.lift.take()
            && let (Some(&from), Some(&to)) = (self.drawn.get(&old.id), self.targets.get(&old.id))
            && from != to
        {
            self.moves.insert(old.id, Tween::new(from, to, Instant::now(), specs::SHIFT));
        }
        if let Some(lift) = lift {
            self.moves.remove(&lift.id);
        }
        self.lift = lift;
    }

    pub fn lift(&self) -> Option<Lift> {
        self.lift
    }

    /// Where bookmark `index`, whose place in the bar is `slot`, is drawn
    /// this frame: held, gliding or at its place.
    pub fn bookmark_rect(&self, index: usize, slot: Rect) -> RectF {
        let slot = RectF::from(slot);
        if let Some(lift) = self.mark_lift.filter(|l| l.index == index) {
            return if lift.vertical {
                RectF::new(slot.left, lift.at, slot.right, lift.at + slot.height())
            } else {
                RectF::new(lift.at, slot.top, lift.at + slot.width(), slot.bottom)
            };
        }
        self.marks.get(&index).map_or(slot, |t| t.value(self.at()))
    }

    /// A drag moved the bookmark at `from` to `to`: each bookmark glides
    /// from where it was drawn (`before`, by its old index) to its new
    /// place (`slots`).
    pub fn bookmarks_moved(&mut self, from: usize, to: usize, before: &[RectF], slots: &[Rect]) {
        let now = Instant::now();
        let mut old: Vec<usize> = (0..slots.len()).collect();
        if from < old.len() && to < old.len() {
            let held = old.remove(from);
            old.insert(to, held);
        }
        self.marks.clear();
        for (index, (slot, was)) in slots.iter().zip(old).enumerate() {
            let target = RectF::from(*slot);
            match before.get(was) {
                Some(&drawn) if drawn != target && !self.reduced => {
                    self.marks.insert(index, Tween::new(drawn, target, now, specs::SHIFT));
                }
                _ => {}
            }
        }
    }

    /// The bookmark held by the pointer, or None when it is let go: then it
    /// glides from where it was drawn to its place (`slots`).
    pub fn lift_bookmark(&mut self, lift: Option<MarkLift>, slots: &[Rect]) {
        if lift.is_none()
            && let Some(old) = self.mark_lift
            && let Some(&slot) = slots.get(old.index)
        {
            let from = self.bookmark_rect(old.index, slot);
            let to = RectF::from(slot);
            if from != to && !self.reduced {
                self.marks.insert(old.index, Tween::new(from, to, Instant::now(), specs::SHIFT));
            }
        }
        if let Some(lift) = lift {
            self.marks.remove(&lift.index);
        }
        self.mark_lift = lift;
    }

    /// A tab that goes by another id from now on (a guest that became the
    /// tab it stood for): what is drawn of it, its glide and its place as the
    /// live tab carry over, so the strip does not draw it as a new tab.
    pub fn rename(&mut self, from: u64, to: u64) {
        fn carry<V>(map: &mut HashMap<u64, V>, from: u64, to: u64) {
            if let Some(value) = map.remove(&from) {
                map.insert(to, value);
            }
        }
        carry(&mut self.moves, from, to);
        carry(&mut self.appear, from, to);
        carry(&mut self.targets, from, to);
        carry(&mut self.drawn, from, to);
        if self.live_id == Some(from) {
            self.live_id = Some(to);
        }
        if let Some(lift) = self.lift.as_mut().filter(|l| l.id == from) {
            lift.id = to;
        }
    }

    /// A tab that is gone for good (a guest that left): nothing of it glides.
    pub fn forget(&mut self, id: u64) {
        self.moves.remove(&id);
        self.appear.remove(&id);
        self.targets.remove(&id);
        self.drawn.remove(&id);
        if self.lift.is_some_and(|l| l.id == id) {
            self.lift = None;
        }
    }

    /// Where the split's focus line should be; it slides there.
    pub fn set_indicator(&mut self, target: Option<Rect>) {
        self.indicator = target;
    }

    /// Brings the motion up to `now` for this layout. Returns the frame
    /// interval wanted next, in ms, or None when everything is at rest.
    pub fn advance(
        &mut self,
        layout: &Layout,
        active: Option<u64>,
        hover: Option<Hit>,
        loading: bool,
        now: Instant,
    ) -> Option<u32> {
        let dt = self.last.map_or(0.0, |l| now.duration_since(l).as_secs_f32());
        let first = self.last.is_none();
        self.last = Some(now);
        self.now = Some(now);

        // Hovers head to 1 under the pointer and back to 0 elsewhere.
        let wanted: Vec<HoverKey> = hover.map(HoverKey::of).unwrap_or([None, None]).into_iter().flatten().collect();
        for key in &wanted {
            self.hovers.set(*key, 1.0, now, specs::HOVER);
        }
        self.hovers.release_except(&wanted, now, specs::HOVER);
        self.hovers.prune(now);
        self.presses.prune(now);

        // Shown again after being hidden: it slides in from its edge. Only
        // from a layout that had a page and no column (hidden, full
        // screen): a layout of an empty client area (a minimized window)
        // has no column either, and the window that comes back is no
        // request to show it.
        if !first && self.strip.width() == 0 && self.content.width() > 0 && layout.strip.width() > 0 && layout.vertical
        {
            self.rail = Some(Tween::new(0.0, 1.0, now, specs::RAIL));
        }
        if self.rail.as_ref().is_some_and(|r| !r.moving(now)) || layout.strip.width() == 0 {
            self.rail = None;
        }

        let swapping = std::mem::take(&mut self.swapping);
        let same_strip = self.strip == layout.strip && self.strip.width() > 0 && !swapping;
        if swapping {
            self.live = None;
            self.live_fade = None;
        }
        let hidden: Vec<u64> = layout.items.iter().filter(|i| i.hidden).map(|i| i.id).collect();
        // A group folding or unfolding moves everything on the
        // collapsible's curve, so its tabs and their neighbours keep pace.
        let folding = same_strip && hidden != self.hidden;
        for label in &layout.labels {
            let target = if label.collapsed { 1.0 } else { 0.0 };
            match self.folds.get_mut(&label.id) {
                Some(fold) if same_strip => fold.to(target, now, specs::COLLAPSE),
                _ => {
                    self.folds.insert(label.id, Tween::rest(target));
                }
            }
        }
        self.folds.retain(|id, _| layout.labels.iter().any(|l| l.id == *id));
        if same_strip {
            for (id, rect, gone) in placed(layout) {
                if self.lift.is_some_and(|l| l.id == id) {
                    continue;
                }
                let target = RectF::from(rect);
                match self.drawn.get(&id) {
                    Some(&drawn) => {
                        if self.targets.get(&id) != Some(&target) && drawn != target {
                            let resized = (drawn.width() - target.width()).abs() > 0.5
                                || (drawn.height() - target.height()).abs() > 0.5;
                            let spec = if folding {
                                specs::COLLAPSE
                            } else if resized {
                                specs::MORPH
                            } else {
                                specs::SHIFT
                            };
                            self.moves.insert(id, Tween::new(drawn, target, now, spec));
                        }
                    }
                    None if !self.drawn.is_empty() && !gone => {
                        let from = folded(target, layout.vertical);
                        self.moves.insert(id, Tween::new(from, target, now, specs::MORPH));
                        self.appear.insert(id, Tween::new(0.0, 1.0, now, specs::MORPH));
                    }
                    None => {}
                }
            }
        } else {
            self.moves.clear();
            self.appear.clear();
        }
        self.hidden = hidden;
        self.moves.retain(|_, t| t.moving(now));
        self.appear.retain(|_, t| t.moving(now));
        self.targets = placed(layout).map(|(id, rect, _)| (id, RectF::from(rect))).collect();
        self.strip = layout.strip;
        self.content = layout.content;
        self.drawn = placed(layout).map(|(id, rect, _)| (id, self.rect_at(id, rect))).collect();

        // The live card is on the new tab at once, in the frame the page
        // changes: a card that slid over the tabs between them was one more
        // thing that moved after the switch. A group that folded the tab it
        // was on still fades it in where it lands.
        let now_live = active.and_then(|id| layout.items.iter().find(|i| i.id == id));
        match (now_live, self.live_drawn) {
            (Some(item), Some(_)) if self.live_id != Some(item.id) && same_strip && folding => {
                self.live = None;
                self.live_fade = Some(Tween::new(0.0, 1.0, now, specs::MORPH));
            }
            (Some(item), Some(_)) if self.live_id != Some(item.id) => self.live = None,
            (None, _) => self.live = None,
            _ => {}
        }
        if !same_strip && self.live_id == now_live.map(|i| i.id) {
            self.live = None;
        }
        if self.live.as_ref().is_some_and(|(_, t)| !t.moving(now)) {
            self.live = None;
        }
        if self.live_fade.as_ref().is_some_and(|t| !t.moving(now)) || !same_strip {
            self.live_fade = None;
        }
        self.live_id = now_live.map(|i| i.id);
        self.live_drawn = now_live.map(|item| self.live_rect(self.rect_of(item)));

        // The split's focus line, the same way: a new target sets it off
        // from where it is drawn.
        if self.indicator != self.indicator_prev {
            self.indicator_slide = match (self.indicator, self.indicator_drawn) {
                (Some(_), Some(from)) if same_strip => Some((from, Tween::new(0.0, 1.0, now, specs::INDICATOR))),
                _ => None,
            };
            self.indicator_prev = self.indicator;
        }
        if self.indicator_slide.as_ref().is_some_and(|(_, t)| !t.moving(now)) {
            self.indicator_slide = None;
        }
        self.indicator_drawn = self.indicator.map(|to| self.indicator_rect(to));

        if loading && !self.reduced {
            self.spin = (self.spin + dt.min(0.1) * std::f32::consts::TAU / motion::SPIN_TURN_S) % std::f32::consts::TAU;
        }
        let moving = self.hovers.moving(now)
            || self.presses.moving(now)
            || self.live.is_some()
            || self.live_fade.is_some()
            || self.folds.values().any(|t| t.moving(now))
            || !self.moves.is_empty()
            || !self.appear.is_empty()
            || self.rail.is_some()
            || self.indicator_slide.is_some()
            || self.marks.values().any(|t| t.moving(now));
        self.marks.retain(|_, t| t.moving(now));
        if moving {
            Some(crate::anim::FRAME_MS)
        } else if loading && !self.reduced {
            Some(motion::SPIN_FRAME_MS)
        } else {
            None
        }
    }

    fn at(&self) -> Instant {
        self.now.unwrap_or_else(Instant::now)
    }

    pub fn hover(&self, key: HoverKey) -> f32 {
        self.hovers.get(key, self.at()).clamp(0.0, 1.0)
    }

    pub fn pressed(&self, key: HoverKey) -> f32 {
        self.presses.get(key, self.at()).clamp(0.0, 1.0)
    }

    /// Where an item is drawn this frame.
    pub fn rect_of(&self, item: &Item) -> RectF {
        self.rect_at(item.id, item.rect)
    }

    /// Where the + button is drawn this frame: it follows the last tab.
    pub fn rect_of_new_tab(&self, layout: &Layout) -> RectF {
        self.rect_at(NEW_TAB_KEY, layout.new_tab)
    }

    /// Where a group's label is drawn this frame.
    pub fn rect_of_label(&self, label: &Label) -> RectF {
        self.rect_at(label.id, label.rect)
    }

    fn rect_at(&self, id: u64, target: Rect) -> RectF {
        if let Some(lift) = self.lift.filter(|l| l.id == id) {
            return lift.rect(RectF::from(target));
        }
        match self.moves.get(&id) {
            Some(tween) => tween.value(self.at()),
            None => RectF::from(target),
        }
    }

    /// How opaque an item is drawn (a tab that just opened fades in).
    pub fn opacity_of(&self, id: u64) -> f32 {
        self.appear.get(&id).map_or(1.0, |t| t.value(self.at()).clamp(0.0, 1.0))
    }

    /// How opaque the live card is (1 but while it fades in after a fold).
    pub fn live_opacity(&self) -> f32 {
        self.live_fade.as_ref().map_or(1.0, |t| t.value(self.at()).clamp(0.0, 1.0))
    }

    /// How far a group is folded, 0 (open) to 1.
    pub fn fold_of(&self, group: u64) -> f32 {
        self.folds.get(&group).map_or(0.0, |t| t.value(self.at()).clamp(0.0, 1.0))
    }

    /// Where the live tab's card is drawn this frame, heading to `to`.
    pub fn live_rect(&self, to: RectF) -> RectF {
        match &self.live {
            Some((from, t)) => from.lerp(&to, t.value(self.at())),
            None => to,
        }
    }

    /// Where the split's focus line is drawn this frame.
    pub fn indicator_rect(&self, to: Rect) -> RectF {
        match &self.indicator_slide {
            Some((from, t)) => from.lerp(&RectF::from(to), t.value(self.at())),
            None => RectF::from(to),
        }
    }

    /// How far the column has come back in, 0..1 (1 at rest).
    pub fn rail(&self) -> f32 {
        self.rail.as_ref().map_or(1.0, |t| t.value(self.at()))
    }

    pub fn spin(&self) -> f32 {
        self.spin
    }

    /// The split's focus line slides between the pages.
    pub fn indicator_moving(&self) -> bool {
        self.indicator_slide.is_some()
    }

    /// The column slides in from its edge: everything in it moves.
    pub fn rail_moving(&self) -> bool {
        self.rail.is_some()
    }

    /// Only the loading ring moves at `now`: it turns at its own rate.
    pub fn only_spinning(&self, now: Instant) -> bool {
        !self.settling(now) && !self.hovers.moving(now) && !self.presses.moving(now)
    }

    /// Something of the strip's layout still glides at `now`: a tab, a
    /// group's fold, the live card, the column. Hovers, presses and the
    /// loading ring do not count: they never end while a page loads.
    pub fn settling(&self, now: Instant) -> bool {
        self.live.as_ref().is_some_and(|(_, t)| t.moving(now))
            || self.live_fade.as_ref().is_some_and(|t| t.moving(now))
            || self.folds.values().any(|t| t.moving(now))
            || self.moves.values().any(|t| t.moving(now))
            || self.appear.values().any(|t| t.moving(now))
            || self.rail.as_ref().is_some_and(|t| t.moving(now))
            || self.indicator_slide.as_ref().is_some_and(|(_, t)| t.moving(now))
    }

    /// What this frame draws that motion can change, for `changed_area`.
    /// `loading` are the tabs that show the loading ring.
    pub fn sheet(&self, layout: &Layout, active: Option<u64>, loading: &[u64], scale: f32) -> Sheet {
        let mut sheet = Sheet::with_capacity(layout.items.len() + layout.labels.len() + 16);
        // A card's drop shadow and a ground's ring reach past their rect.
        let margin = (4.0 * scale).ceil();
        let grow = |r: RectF| RectF::new(r.left - margin, r.top - margin, r.right + margin, r.bottom + margin);
        for item in &layout.items {
            let rect = self.rect_of(item);
            let spin = if loading.contains(&item.id) { self.spin } else { -1.0 };
            let look = [
                self.opacity_of(item.id),
                self.hover(HoverKey::Tab(item.id)),
                self.hover(HoverKey::Close(item.id)),
                spin + if active == Some(item.id) { 10.0 } else { 0.0 },
            ];
            let piece = match self.lift.filter(|l| l.id == item.id) {
                // A held tab casts a deeper shadow, and fades when it is out.
                Some(lift) => Piece {
                    bounds: grow(grow(grow(rect))),
                    look: [look[0], look[1], look[2], look[3] + if lift.out { 30.0 } else { 20.0 }],
                },
                None => Piece { bounds: grow(rect), look },
            };
            sheet.insert(SheetKey::Item(item.id), piece);
        }
        if let Some(item) = active.and_then(|id| layout.items.iter().find(|i| i.id == id)) {
            let rect = self.live_rect(self.rect_of(item));
            let look = [self.live_opacity() * self.opacity_of(item.id), 0.0, 0.0, 0.0];
            sheet.insert(SheetKey::Live, Piece { bounds: grow(rect), look });
        }
        for label in &layout.labels {
            let rect = self.rect_of_label(label);
            let look = [self.opacity_of(label.id), self.hover(HoverKey::Group(label.id)), self.fold_of(label.id), 0.0];
            sheet.insert(SheetKey::Item(label.id), Piece { bounds: grow(rect), look });
            // The group's line runs from its label past its last tab.
            let mut line = rect;
            for member in layout.items.iter().filter(|i| i.group == Some(label.id)) {
                let r = self.rect_of(member);
                line = RectF::new(
                    line.left.min(r.left),
                    line.top.min(r.top),
                    line.right.max(r.right),
                    line.bottom.max(r.bottom),
                );
            }
            sheet.insert(SheetKey::Line(label.id), Piece { bounds: grow(line), look });
        }
        let plus = self.rect_of_new_tab(layout);
        let look = [self.hover(HoverKey::NewTab), self.pressed(HoverKey::NewTab), 0.0, 0.0];
        sheet.insert(SheetKey::Item(NEW_TAB_KEY), Piece { bounds: grow(plus), look });
        // A bookmark is where it is drawn: held, gliding or at its place.
        for (i, rect) in layout.bookmarks.items.iter().enumerate() {
            let look = [self.hover(HoverKey::Bookmark(i)), self.pressed(HoverKey::Bookmark(i)), 0.0, 0.0];
            let bounds = grow(self.bookmark_rect(i, *rect));
            sheet.insert(SheetKey::Hover(HoverKey::Bookmark(i)), Piece { bounds, look });
        }
        let mut control = |key: HoverKey, rect: Rect| {
            if rect.width() > 0 {
                let look = [self.hover(key), self.pressed(key), 0.0, 0.0];
                sheet.insert(SheetKey::Hover(key), Piece { bounds: grow(rect.into()), look });
            }
        };
        control(HoverKey::Extensions, layout.extensions);
        for (i, mark) in layout.extension_marks.iter().enumerate() {
            control(HoverKey::PinnedExtension(i), *mark);
        }
        control(HoverKey::Settings, layout.settings);
        control(HoverKey::Sound, layout.sound);
        control(HoverKey::Music, layout.music);
        control(HoverKey::Shield, layout.shield);
        control(HoverKey::MediaDl, layout.media_dl);
        if let Some(mark) = layout.space_mark {
            control(HoverKey::SpaceMark, mark);
        }
        if let Some(profile) = layout.profile {
            control(HoverKey::Profile, profile);
        }
        if let Some(update) = layout.update {
            control(HoverKey::Update, update);
        }
        if let Some(more) = layout.bookmarks.more {
            control(HoverKey::BookmarksMore, more);
        }
        for (button, rect) in NavButton::ALL.into_iter().zip(layout.nav) {
            control(HoverKey::Nav(button), rect);
        }
        let buttons = layout.frame.buttons;
        let all = buttons.iter().skip(1).fold(buttons[0], |a, b| {
            Rect::new(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom))
        });
        for button in [WindowButton::Close, WindowButton::Minimize, WindowButton::Maximize] {
            control(HoverKey::Window(button), all);
        }
        if let Some(zoom) = layout.zoom {
            // The percent is part of its look: a new level draws it again.
            let look = [self.hover(HoverKey::Zoom), self.pressed(HoverKey::Zoom), zoom.percent as f32, 0.0];
            sheet.insert(SheetKey::Hover(HoverKey::Zoom), Piece { bounds: grow(zoom.rect.into()), look });
        }
        sheet
    }
}

/// What a piece of the strip is in a sheet.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum SheetKey {
    /// A tab, a group label or the + button, by id.
    Item(u64),
    /// The live tab's card.
    Live,
    /// A group's line.
    Line(u64),
    /// A control of the strip and the caption row.
    Hover(HoverKey),
}

/// Where a piece is drawn (with the reach of its shadow) and the numbers
/// that decide its look this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub bounds: RectF,
    pub look: [f32; 4],
}

pub type Sheet = HashMap<SheetKey, Piece>;

/// The part of the strip a frame has to draw again: the old and the new
/// place of every piece that moved, changed its look, came or went. None
/// when nothing changed.
pub fn changed_area(old: &Sheet, new: &Sheet) -> Option<RectF> {
    let mut area: Option<RectF> = None;
    let mut add = |r: RectF| {
        if r.width() <= 0.0 || r.height() <= 0.0 {
            return;
        }
        area = Some(match area {
            Some(a) => RectF::new(a.left.min(r.left), a.top.min(r.top), a.right.max(r.right), a.bottom.max(r.bottom)),
            None => r,
        });
    };
    for (key, piece) in new {
        match old.get(key) {
            Some(was) if was == piece => {}
            Some(was) => {
                add(was.bounds);
                add(piece.bounds);
            }
            None => add(piece.bounds),
        }
    }
    for (key, was) in old {
        if !new.contains_key(key) {
            add(was.bounds);
        }
    }
    area
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/tabbar.rs"]
#[rustfmt::skip]
mod tests;


/// Draws a crisp speaker icon for the per-window sound button.
fn draw_sound(g: &Painter, rect: RectF, color: Rgb, muted: bool, volume: u8, scale: f32) {
    let (cx, cy) = rect.center();
    let s = scale;
    // Speaker body + cone
    let pts = [
        (cx - 5.5 * s, cy - 2.2 * s),
        (cx - 2.6 * s, cy - 2.2 * s),
        (cx + 0.6 * s, cy - 5.0 * s),
        (cx + 0.6 * s, cy + 5.0 * s),
        (cx - 2.6 * s, cy + 2.2 * s),
        (cx - 5.5 * s, cy + 2.2 * s),
    ];
    g.polygon(&pts, color);
    let w = (1.4 * s).max(1.0);
    if muted {
        g.line((cx + 2.5 * s, cy - 2.8 * s), (cx + 6.3 * s, cy + 2.8 * s), w, color);
        g.line((cx + 6.3 * s, cy - 2.8 * s), (cx + 2.5 * s, cy + 2.8 * s), w, color);
    } else {
        g.arc(cx + 1.2 * s, cy, 3.0 * s, -0.75, 1.5, w, color);
        if volume > 50 {
            g.arc(cx + 1.2 * s, cy, 5.4 * s, -0.75, 1.5, w, color);
        }
    }
}

/// Draws a crisp double-note icon for the built-in FiB Music extension button.
fn draw_music(g: &Painter, rect: RectF, color: Rgb, scale: f32) {
    let (cx, cy) = rect.center();
    let s = scale;
    let w = (1.5 * s).max(1.0);
    // Two stems + top beam
    g.line((cx - 2.0 * s, cy + 3.2 * s), (cx - 2.0 * s, cy - 4.4 * s), w, color);
    g.line((cx + 4.4 * s, cy + 2.2 * s), (cx + 4.4 * s, cy - 5.4 * s), w, color);
    g.line((cx - 2.0 * s, cy - 4.4 * s), (cx + 4.4 * s, cy - 5.4 * s), (2.0 * s).max(1.2), color);
    // Two note heads
    let r = 2.2 * s;
    g.round(RectF::new(cx - 5.6 * s, cy + 1.4 * s, cx - 5.6 * s + r * 2.0, cy + 1.4 * s + r * 1.7), r, color);
    g.round(RectF::new(cx + 0.8 * s, cy + 0.4 * s, cx + 0.8 * s + r * 2.0, cy + 0.4 * s + r * 1.7), r, color);
}

/// Draws a crisp download arrow + tray icon for the built-in FiB Media Downloader extension.
fn draw_media_dl(g: &Painter, rect: RectF, color: Rgb, active: bool, scale: f32) {
    let (cx, cy) = rect.center();
    let s = scale;
    let sw = (1.5 * s).max(1.0);
    // Downward arrow shaft + head
    g.line((cx, cy - 5.2 * s), (cx, cy + 2.2 * s), sw, color);
    g.polyline(
        &[(cx - 3.2 * s, cy - 0.6 * s), (cx, cy + 2.6 * s), (cx + 3.2 * s, cy - 0.6 * s)],
        sw,
        color,
    );
    // Tray base
    g.polyline(
        &[
            (cx - 5.0 * s, cy + 2.8 * s),
            (cx - 5.0 * s, cy + 5.2 * s),
            (cx + 5.0 * s, cy + 5.2 * s),
            (cx + 5.0 * s, cy + 2.8 * s),
        ],
        sw,
        color,
    );
    if active {
        let r = 2.2 * s;
        let (dx, dy) = (cx + 5.4 * s, cy - 4.8 * s);
        g.round(RectF::new(dx - r, dy - r, dx + r, dy + r), r, color);
    }
}

/// Draws a Brave-style FiB Shield icon with a live blocked-count badge.
fn draw_shield(g: &Painter, rect: RectF, color: Rgb, up: bool, blocked: u64, scale: f32) {
    let (cx, cy) = rect.center();
    let s = scale;
    let pts = [
        (cx, cy - 6.2 * s),
        (cx + 5.2 * s, cy - 3.8 * s),
        (cx + 4.4 * s, cy + 1.8 * s),
        (cx, cy + 6.4 * s),
        (cx - 4.4 * s, cy + 1.8 * s),
        (cx - 5.2 * s, cy - 3.8 * s),
    ];
    if up {
        g.polygon(&pts, Color::from(color).with_alpha(0.22));
    }
    let outline_pts = [pts[0], pts[1], pts[2], pts[3], pts[4], pts[5], pts[0]];
    g.polyline(&outline_pts, (1.4 * s).max(1.0), color);
    if up && blocked > 0 {
        let badge_txt = if blocked > 99 { "99+".to_string() } else { blocked.to_string() };
        let bw = if blocked > 99 { 18.0 * s } else if blocked > 9 { 14.0 * s } else { 11.0 * s };
        let bh = 11.0 * s;
        let br = RectF::new(rect.right - bw - 1.0 * s, rect.bottom - bh - 1.0 * s, rect.right - 1.0 * s, rect.bottom - 1.0 * s);
        g.round(br, bh * 0.5, color);
        g.text(&badge_txt, br, Font::new(8.0 * s, 700, Align::Center), Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 });
    }
}