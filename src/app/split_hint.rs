//! The drop hint: what shows over the page while a held tab is over a zone
//! where a drop makes a split. A scrim dims the page, a panel marks the half
//! the tab would take (the picture of the page that is dragged, at its own
//! size from the top and cut to the panel's width where the page's content
//! starts, so that the panel is full of page and the text is not cut at its
//! left edge: `fit_picture`; or a wash while that picture is
//! not here; a 2 px border in the ink and a keyline in the ink's ground
//! outside it, so it reads on a page of any colour) and a pill in the middle
//! of the panel says what a drop does.
//!
//! The page is a WebView2 child window, so the hint is made of popups,
//! layered per pixel like the space card: they take no pointer and no
//! keyboard, stand over the engine and under the floating tab. Two of them:
//! the scrim covers the page and is drawn once (only its opacity moves), and
//! the panel has a popup as large as the panel, drawn again as it moves. A
//! single popup the size of a 4K page cost about 25 ms a frame (the copy to
//! the compositor, not the drawing); a frame now costs what the panel covers.
//! The picture goes into the panel with memory writes, as the tear proxy's
//! page does (`tear_proxy::paint_page`): a row copy for each row, once for
//! each draw. Only the border, the keyline and the pill are Direct2D.
//! The hint comes in with the popover fade and a short rise of the panel
//! (the panel's picture is drawn once at its final size, and only the popup's
//! opacity and place move: a redraw of a panel as large as a 5120 px page took
//! 19 to 21 ms a frame when the panel grew), moves to the other half with the
//! shift and goes with the popover fade. While nothing moves it costs
//! nothing: no timer, no redraw.
//!
//! Which side shows, and when, is the caller's business (`split_ui.rs`, from
//! `split::zone_at` and `split::Dwell`); where the panel goes and what the
//! colours are is pure (tested).

use std::{cell::RefCell, rc::Rc, time::Instant};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::Gdi::GdiFlush,
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

use super::tear_proxy::{self, Area, Shot};
use crate::{
    anim::{self, Tween, specs},
    design::{Palette, size},
    gfx::{self, Align, Color, Font, Painter, RectF, Surface},
    image::Pixels,
    split::Side,
    tabbar::{self, Rect},
    tooltip::{Drawn, move_to, new_bitmap, release, update},
};

/// From the edges of the page to the panel (the design's offset), and how
/// far below its place the panel starts when it comes in.
const INSET: f32 = size::OFFSET;
const RISE_FROM: f32 = 12.0;
const RADIUS: f32 = size::RADIUS_PANEL;
/// The panel's border (inside its edge) and the keyline outside it.
const BORDER: f32 = 2.0;
const KEYLINE: f32 = 1.0;
/// The pill: its height, the air at its ends, the glyph (two panes side by
/// side) and the gap from the glyph to the text.
const PILL_HEIGHT: f32 = 28.0;
const PILL_PAD: f32 = 12.0;
const GLYPH_PANE: (f32, f32) = (6.0, 10.0);
const GLYPH_GAP: f32 = 2.0;
const GLYPH_TO_TEXT: f32 = 6.0;
/// A picture shorter than the panel melts into the panel's ground over this
/// many logical px at its end, so that it has no hard edge.
const MELT: f32 = 32.0;

/// What the pill says: the half of the page the tab takes.
pub fn label(side: Side) -> &'static str {
    match side {
        Side::Left => "Split left",
        Side::Right => "Split right",
    }
}

/// The colours of the hint, from the palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tints {
    /// Over the whole page.
    pub scrim: Color,
    /// Over the target half.
    pub wash: Color,
    /// The panel's border, and the keyline outside it and outside the pill.
    pub border: Color,
    pub keyline: Color,
    /// The pill's ground and what is written on it.
    pub pill: Color,
    pub pill_ink: Color,
}

pub fn tints(p: &Palette) -> Tints {
    let (scrim, wash) = if p.dark { (0.20, 0.32) } else { (0.12, 0.28) };
    Tints {
        scrim: Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }.with_alpha(scrim),
        wash: Color::from(p.ink_muted).with_alpha(wash),
        border: Color::from(p.accent),
        keyline: Color::from(p.on_accent).with_alpha(0.9),
        pill: Color::from(p.accent),
        pill_ink: Color::from(p.on_accent),
    }
}

/// `rect` pulled in by `by` on each side, never past its own middle: a tiny
/// page gets a thin panel, never a negative one.
fn pulled_in(rect: RectF, by: f32) -> RectF {
    let by = by.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    rect.inset(by, by)
}

/// The panel of `side` on a page `size` px (in the popup's own pixels, from
/// the page's top left): that half, pulled in by the offset.
pub fn panel_rect(size: (f32, f32), side: Side, scale: f32) -> RectF {
    let middle = (size.0 / 2.0).floor();
    let half = match side {
        Side::Left => RectF::new(0.0, 0.0, middle, size.1),
        Side::Right => RectF::new(middle, 0.0, size.0, size.1),
    };
    pulled_in(half, INSET * scale)
}

/// Where the panel starts when the hint comes in: its place, a little lower,
/// by whole pixels (so the picture drawn once lands on its own pixels).
pub fn risen_from(panel: RectF, scale: f32) -> RectF {
    let by = (RISE_FROM * scale).round();
    RectF::new(panel.left, panel.top + by, panel.right, panel.bottom + by)
}

/// Whether the panel at `now` is the picture drawn for `was`, only somewhere
/// else: the same size, and a whole number of pixels away. Then the popup
/// moves and nothing is drawn again.
pub fn same_picture(was: RectF, now: RectF) -> bool {
    let whole = |v: f32| (v - v.round()).abs() < 0.001;
    (now.width() - was.width()).abs() < 0.001
        && (now.height() - was.height()).abs() < 0.001
        && whole(now.left - was.left)
        && whole(now.top - was.top)
}

/// The panel's corner: the panel token, less on a panel too small for it.
fn radius_of(panel: RectF, scale: f32) -> f32 {
    (RADIUS * scale).min(panel.width() / 2.0).min(panel.height() / 2.0).max(0.0)
}

/// The room the panel takes on the page, with its keyline: whole pixels, from
/// the page's top left, never outside a page `size` px. The panel has a
/// popup of its own as large as this and no larger, so a frame costs what the
/// panel covers, not what the page covers.
pub fn panel_window(panel: RectF, size: (f32, f32), scale: f32) -> Rect {
    let margin = scale.round().max(1.0) * KEYLINE + 1.0;
    let (w, h) = (size.0.max(0.0) as i32, size.1.max(0.0) as i32);
    let edge = |v: f32, max: i32, up: bool| {
        let v = if up { v.ceil() } else { v.floor() };
        (v as i32).clamp(0, max)
    };
    Rect::new(
        edge(panel.left - margin, w, false),
        edge(panel.top - margin, h, false),
        edge(panel.right + margin, w, true),
        edge(panel.bottom + margin, h, true),
    )
}

/// The corners of the scrim, in `tabbar::card_radii`'s order: the page's
/// own. A card follows `card_radii`. A page with no card (under a top strip)
/// is square, but where it meets the window's own rounded corner (the
/// bottom ones) it follows that: a popup is not cut by the window.
pub fn scrim_radii(page: Rect, width: i32, height: i32, scale: f32, card: bool, maximized: bool) -> [f32; 4] {
    if card {
        return tabbar::card_radii(page, width, height, scale, maximized);
    }
    let corners = [(page.left, page.top, 0, 0), (page.right, page.top, width, 0)];
    let corners =
        [corners[0], corners[1], (page.left, page.bottom, 0, height), (page.right, page.bottom, width, height)];
    corners.map(|(x, y, wx, wy)| if !maximized && x == wx && y == wy { tabbar::WINDOW_RADIUS * scale } else { 0.0 })
}

/// The pill in the middle of `panel`, `width` wide, on whole pixels. None
/// when the panel is too small to hold it with a margin.
pub fn pill_rect(panel: RectF, width: f32, scale: f32) -> Option<RectF> {
    let height = (PILL_HEIGHT * scale).round();
    let margin = INSET * scale;
    if panel.width() < width + 2.0 * margin || panel.height() < height + 2.0 * margin {
        return None;
    }
    let (cx, cy) = panel.center();
    let (left, top) = ((cx - width / 2.0).round(), (cy - height / 2.0).round());
    Some(RectF::new(left, top, left + width, top + height))
}

/// How wide the pill is for text `text_w` px wide.
pub fn pill_width(text_w: f32, scale: f32) -> f32 {
    ((2.0 * PILL_PAD + GLYPH_PANE.0 * 2.0 + GLYPH_GAP + GLYPH_TO_TEXT) * scale + text_w).ceil()
}

/// Rows of a picture that the scan for the content looks at: every fourth,
/// and never more than 256 (a picture 5120 px wide is scanned in about as
/// long as one 1400 px wide).
const SPAN_ROW_STEP: usize = 4;
const SPAN_MAX_ROWS: usize = 256;
/// Two pixels differ when their blue, green and red, added up, are this far
/// apart. It is above the noise of a JPEG on a flat colour and below the step
/// from white to the grey of a page margin (`#f8f9fa`: 18).
const SPAN_TOLERANCE: u32 = 15;
/// The air that stays at the left of the content when the panel starts
/// there, at 100%.
const CROP_MARGIN: f32 = 24.0;

/// Where the content of a picture starts and ends across: columns
/// `left..right` of the picture's own pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub left: usize,
    pub right: usize,
}

/// Whether two pixels (BGRA) are more than `SPAN_TOLERANCE` apart.
fn differs(a: &[u8], b: &[u8]) -> bool {
    a != b && (0..3).map(|c| a[c].abs_diff(b[c]) as u32).sum::<u32>() > SPAN_TOLERANCE
}

/// How many sampled rows make a band. The first and the last ink of a line of
/// text are in some of its rows only (the first letter may have no ink in the
/// rows of a descender), so a band, about a line of text, takes the outermost.
const SPAN_BAND_ROWS: usize = 8;

/// The span of the content of a picture, found from a sample of its rows. In
/// each row the content starts at the first pixel that differs from the
/// row's first pixel and ends at the last that differs from the row's last
/// one, so a header bar of one colour from edge to edge, or a margin, is not
/// content. A row that never changes is left out. The sampled rows go in
/// bands of `SPAN_BAND_ROWS`: a band starts at the leftmost start of its rows
/// and ends at the rightmost end. The middle of the starts and the middle of
/// the ends of all bands decide: a band of a full-width picture (a bar that
/// carries a title) does not move them. None when no row changes (a blank
/// page), or the picture cannot be read.
pub fn content_span(shot: Shot) -> Option<Span> {
    let (w, h) = (shot.width, shot.height);
    if w < 2 || h == 0 || shot.data.len() < w * h * 4 {
        return None;
    }
    let step = SPAN_ROW_STEP.max(h.div_ceil(SPAN_MAX_ROWS));
    let (mut starts, mut ends) = (Vec::new(), Vec::new());
    let mut band: Option<(usize, usize)> = None;
    for (n, y) in (0..h).step_by(step).enumerate() {
        let row = &shot.data[y * w * 4..(y + 1) * w * 4];
        let first = &row[..4];
        if let Some(start) = row.chunks_exact(4).position(|p| differs(p, first)) {
            // The row changes: the last pixel that differs from the row's last
            // one is there too, and never before the start.
            let last = &row[(w - 1) * 4..];
            let end = row.chunks_exact(4).rposition(|p| differs(p, last)).map_or(start, |e| e.max(start));
            band = Some(band.map_or((start, end), |(s, e)| (s.min(start), e.max(end))));
        }
        if (n + 1) % SPAN_BAND_ROWS == 0
            && let Some((start, end)) = band.take()
        {
            starts.push(start);
            ends.push(end);
        }
    }
    if let Some((start, end)) = band {
        starts.push(start);
        ends.push(end);
    }
    if starts.is_empty() {
        return None;
    }
    let middle = |v: &mut Vec<usize>| {
        v.sort_unstable();
        v[v.len() / 2]
    };
    Some(Span { left: middle(&mut starts), right: middle(&mut ends) + 1 })
}

/// The picture of the page that is dragged, with where its content is: found
/// once, when the picture is made (`PagePicture::new` runs on the worker that
/// decodes it), never when the panel is drawn.
pub struct PagePicture {
    pub pixels: Pixels,
    pub span: Option<Span>,
}

impl PagePicture {
    pub fn new(pixels: Pixels) -> Self {
        let started = Instant::now();
        let shot = Shot { data: &pixels.data, width: pixels.width as usize, height: pixels.height as usize };
        let span = content_span(shot);
        crate::diag::trace(|| {
            format!(
                "split hint: content span {:?} of a picture {}x{} found in {} us",
                span,
                pixels.width,
                pixels.height,
                started.elapsed().as_micros()
            )
        });
        Self { pixels, span }
    }
}

/// The first column of a picture `picture_w` wide that a panel `panel_w` wide
/// shows. A picture that is not wider is shown whole (0). Without a span, the
/// middle of the picture. Content that is not wider than the panel goes in
/// the middle of the panel, whole. Wider content: the panel starts at its left
/// edge, less `margin`. Always inside the picture.
pub fn crop_start(picture_w: usize, panel_w: usize, span: Option<Span>, margin: usize) -> usize {
    if picture_w <= panel_w {
        return 0;
    }
    let max = picture_w - panel_w;
    let Some(span) = span else { return max / 2 };
    let right = span.right.min(picture_w);
    let left = span.left.min(right);
    let width = right - left;
    let start = if width <= panel_w {
        left as isize - ((panel_w - width) / 2) as isize
    } else {
        left as isize - margin as isize
    };
    start.clamp(0, max as isize) as usize
}

/// How the picture of the page sits in the panel: the page as it was shown
/// (one pixel for each pixel at the panel's scale), from the top, cut to the
/// panel's width where the page's content starts (`crop_start`). Ground shows
/// only where the picture is narrower or shorter than the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    /// The picture's size at the panel's scale, px.
    pub size: (usize, usize),
    /// The part of the picture that shows, in the pixels of `size`.
    pub src: Area,
    /// Where it goes, in the panel's own pixels (from its top left corner).
    pub dst: Area,
}

/// The fit of a picture `source` px big, made at `source_scale`, into a panel
/// `panel` px big at `target_scale`. The same scale on both sides (the
/// window of the drag made the picture) is the picture as it is: no pixel is
/// resampled. `span` is the picture's content, in the picture's own pixels.
pub fn fit_picture(
    source: (usize, usize),
    source_scale: f32,
    panel: (usize, usize),
    target_scale: f32,
    span: Option<Span>,
) -> Fit {
    let ratio = if source_scale > 0.0 && target_scale > 0.0 { target_scale / source_scale } else { 1.0 };
    let scaled = |v: usize| {
        if v == 0 {
            0
        } else if (ratio - 1.0).abs() < 0.001 {
            v
        } else {
            ((v as f32 * ratio).round() as usize).max(1)
        }
    };
    let size = (scaled(source.0), scaled(source.1));
    let shown = (size.0.min(panel.0), size.1.min(panel.1));
    let span = span.map(|s| Span { left: scaled(s.left), right: scaled(s.right) });
    let margin = (CROP_MARGIN * target_scale.max(0.0)).round() as usize;
    // Narrower: the picture in the middle of the panel.
    let (src_x, dst_x) = (crop_start(size.0, panel.0, span, margin), (panel.0 - shown.0) / 2);
    Fit {
        size,
        src: Area { x: src_x, y: 0, w: shown.0, h: shown.1 },
        dst: Area { x: dst_x, y: 0, w: shown.0, h: shown.1 },
    }
}

/// The panel's rectangle in whole pixels: the area the picture fills (the
/// border is drawn over its edge, so half a pixel does not show).
pub fn panel_area(panel: RectF) -> Area {
    let (left, top) = (panel.left.round().max(0.0), panel.top.round().max(0.0));
    let (right, bottom) = (panel.right.round().max(left), panel.bottom.round().max(top));
    Area { x: left as usize, y: top as usize, w: (right - left) as usize, h: (bottom - top) as usize }
}

/// Writes the picture into `area` of `dst` (premultiplied BGRA, `stride`
/// pixels a row) as `fit` says; the ground fills what the picture does not
/// cover. A picture at its own scale is copied row by row; at another scale
/// each pixel takes the nearest of the picture.
pub fn paint_fitted(dst: &mut [u8], stride: usize, area: Area, shot: Shot, fit: &Fit, ground: [u8; 4]) {
    if area.w == 0 || area.h == 0 {
        return;
    }
    let ground_row: Vec<u8> = ground.iter().copied().cycle().take(area.w * 4).collect();
    let usable = shot.width > 0 && shot.height > 0 && shot.data.len() >= shot.width * shot.height * 4;
    let covers = usable && fit.size.0 > 0 && fit.size.1 > 0 && fit.dst.w > 0 && fit.dst.x + fit.dst.w <= area.w;
    for row in 0..area.h {
        let start = ((area.y + row) * stride + area.x) * 4;
        let Some(line) = dst.get_mut(start..start + area.w * 4) else { return };
        if !covers || row >= fit.dst.h {
            line.copy_from_slice(&ground_row);
            continue;
        }
        let (left, rest) = line.split_at_mut(fit.dst.x * 4);
        let (middle, right) = rest.split_at_mut(fit.dst.w * 4);
        left.copy_from_slice(&ground_row[..left.len()]);
        right.copy_from_slice(&ground_row[..right.len()]);
        let sy = if fit.size.1 == shot.height { fit.src.y + row } else { (fit.src.y + row) * shot.height / fit.size.1 };
        let sy = sy.min(shot.height - 1);
        let source = &shot.data[sy * shot.width * 4..(sy + 1) * shot.width * 4];
        if fit.size.0 == shot.width {
            middle.copy_from_slice(&source[fit.src.x * 4..(fit.src.x + fit.dst.w) * 4]);
        } else {
            for (x, pixel) in middle.chunks_exact_mut(4).enumerate() {
                let sx = ((fit.src.x + x) * shot.width / fit.size.0).min(shot.width - 1);
                pixel.copy_from_slice(&source[sx * 4..sx * 4 + 4]);
            }
        }
    }
}

/// A picture that ends before the panel does melts into `ground` over its
/// last `melt` rows: each row is mixed with the ground a little more, and the
/// last one is the ground. `dst` is premultiplied BGRA, `stride` pixels a row;
/// `rows` is how many rows the picture covers (`Fit::dst.h`). A picture that fills the panel (it is
/// cut at the bottom) is left alone.
pub fn melt_into_ground(dst: &mut [u8], stride: usize, area: Area, rows: usize, melt: usize, ground: [u8; 4]) {
    if rows >= area.h || rows == 0 {
        return;
    }
    let melt = melt.min(rows);
    for step in 0..melt {
        let row = rows - melt + step;
        // The share of the ground: 1/melt on the first melting row, 1 on the last.
        let share = (step + 1) as f32 / melt as f32;
        let start = ((area.y + row) * stride + area.x) * 4;
        let Some(line) = dst.get_mut(start..start + area.w * 4) else { return };
        for pixel in line.chunks_exact_mut(4) {
            for c in 0..4 {
                pixel[c] = (pixel[c] as f32 + (ground[c] as f32 - pixel[c] as f32) * share).round() as u8;
            }
        }
    }
}

/// Cuts the corners of `area` to an arc of `radius` px: each pixel of the four
/// corner squares is scaled by how much of it is inside (premultiplied, so
/// the alpha goes with the colour).
pub fn round_area(dst: &mut [u8], stride: usize, area: Area, radius: f32) {
    let r = (radius.ceil() as usize + 1).min(area.w / 2).min(area.h / 2);
    if r == 0 || radius <= 0.0 {
        return;
    }
    for (cx, cy) in [(0, 0), (area.w - r, 0), (0, area.h - r), (area.w - r, area.h - r)] {
        for y in cy..cy + r {
            for x in cx..cx + r {
                let inside = tear_proxy::corner_coverage(x, y, (area.w, area.h), radius);
                if inside >= 1.0 {
                    continue;
                }
                let at = ((area.y + y) * stride + area.x + x) * 4;
                if let Some(px) = dst.get_mut(at..at + 4) {
                    for c in px.iter_mut() {
                        *c = (*c as f32 * inside).round() as u8;
                    }
                }
            }
        }
    }
}

/// What `paint_panel_picture` needs besides the picture and the place.
#[derive(Clone, Copy, Debug)]
pub struct PanelPaint {
    /// The scale the picture was made at, and the panel's.
    pub scales: (f32, f32),
    /// Premultiplied BGRA, for what the picture does not cover.
    pub ground: [u8; 4],
    /// Rows over which a short picture melts into the ground.
    pub melt: usize,
    /// The panel's corner.
    pub radius: f32,
    /// Where the picture's content is (`content_span`).
    pub span: Option<Span>,
}

/// The panel's picture, in the panel's own pixels: the page at its own scale
/// from the top, cut to the width of `area` where its content starts
/// (`fit_picture`),
/// the ground where it is narrower or shorter (melting into it at the
/// bottom), with round corners. `dst` is the popup's picture (`stride`
/// pixels a row); only `area` is written.
pub fn paint_panel_picture(dst: &mut [u8], stride: usize, area: Area, shot: Shot, paint: PanelPaint) {
    let fit = fit_picture((shot.width, shot.height), paint.scales.0, (area.w, area.h), paint.scales.1, paint.span);
    paint_fitted(dst, stride, area, shot, &fit, paint.ground);
    melt_into_ground(dst, stride, area, fit.dst.h, paint.melt, paint.ground);
    round_area(dst, stride, area, paint.radius);
}

/// What a draw needs besides the panel's place.
struct Look {
    palette: Palette,
    scale: f32,
    /// The page's size, px.
    size: (f32, f32),
    radii: [f32; 4],
    /// The pill's width for each side's text (left, right).
    pills: [f32; 2],
    /// The page that is dragged, at its own size; none until it is here
    /// (the panel is a wash meanwhile).
    picture: Option<Rc<PagePicture>>,
}

struct State {
    /// The scrim's popup: the page's size, drawn once, only its opacity moves.
    drawn: Option<Drawn>,
    /// The panel's popup: as large as the panel now, drawn again as it moves.
    panel_win: Option<Drawn>,
    /// The size of the panel popup's picture: no frame is larger.
    room: SIZE,
    /// What the panel popup's picture shows: its side and the panel's place.
    painted: Option<(Side, RectF)>,
    look: Option<Look>,
    /// The panel, in the popup's own pixels.
    panel: Tween<RectF>,
    /// 0 gone, 1 shown.
    level: Tween<f32>,
    side: Side,
    /// The picture must be drawn again (the panel moved, or just stopped).
    dirty: bool,
    surface: Surface,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        drawn: None,
        panel_win: None,
        room: SIZE { cx: 1, cy: 1 },
        painted: None,
        look: None,
        panel: Tween::rest(RectF::default()),
        level: Tween::rest(0.0),
        side: Side::Left,
        dirty: false,
        surface: Surface::default(),
    });
}

/// Two popups, both click-through: the scrim over the page and the panel
/// over the scrim.
pub struct SplitHint {
    pub hwnd: HWND,
    panel: HWND,
}

impl SplitHint {
    pub fn create(owner: HWND) -> windows::core::Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: w!("NeaSplitHint"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let popup = || {
                CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    w!("NeaSplitHint"),
                    None,
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    Some(owner),
                    None,
                    Some(instance),
                    None,
                )
            };
            let hwnd = popup()?;
            let panel = match popup() {
                Ok(panel) => panel,
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    return Err(e);
                }
            };
            Ok(Self { hwnd, panel })
        }
    }

    /// Shows the hint over `page` (screen pixels) with the panel on `side`.
    /// Not up: it grows in. Up: the panel moves to `side` from where it is
    /// (one that was going out comes back). `radii` are the page's corners.
    /// `picture` is the page that is dragged, at its own size, or none
    /// while it is not here (`set_picture` brings it).
    pub fn show(
        &self,
        side: Side,
        page: Rect,
        radii: [f32; 4],
        palette: &Palette,
        scale: f32,
        picture: Option<&Rc<PagePicture>>,
    ) {
        let (w, h) = (page.width().max(1), page.height().max(1));
        let size = (w as f32, h as f32);
        let target = panel_rect(size, side, scale);
        let now = Instant::now();
        let mut start = false;
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            let same_page = s
                .drawn
                .as_ref()
                .is_some_and(|d| d.origin == POINT { x: page.left, y: page.top } && (d.size.cx, d.size.cy) == (w, h));
            // A hint still going out from the last drag has that drag's picture.
            let mut picture_moved = false;
            if let Some(look) = s.look.as_mut()
                && !same_rc(look.picture.as_ref(), picture)
            {
                look.picture = picture.cloned();
                picture_moved = true;
            }
            if same_page && s.level.target() > 0.0 && s.side == side && !picture_moved {
                return;
            }
            if same_page {
                s.side = side;
                s.panel.to(target, now, specs::SHIFT);
                s.level.to(1.0, now, specs::POPOVER_IN);
                if picture_moved {
                    s.painted = None;
                }
                s.dirty = true;
            } else {
                release(&mut s.drawn);
                release(&mut s.panel_win);
                let origin = POINT { x: page.left, y: page.top };
                let Some(drawn) = new_bitmap(self.hwnd, SIZE { cx: w, cy: h }, origin) else {
                    return;
                };
                // The panel's popup holds the larger of the two halves; its
                // size on screen follows the panel.
                let room =
                    [Side::Left, Side::Right].map(|side| panel_window(panel_rect(size, side, scale), size, scale));
                let cap = SIZE {
                    cx: room.iter().map(|r| r.width()).max().unwrap_or(1).max(1) + 2,
                    cy: room.iter().map(|r| r.height()).max().unwrap_or(1).max(1) + 2,
                };
                let Some(panel_win) = new_bitmap(self.panel, cap, origin) else {
                    let mut drawn = Some(drawn);
                    release(&mut drawn);
                    return;
                };
                let font = pill_font(scale);
                let pills = [Side::Left, Side::Right].map(|side| pill_width(gfx::measure(label(side), font), scale));
                let look = Look { palette: *palette, scale, size, radii, pills, picture: picture.cloned() };
                // The scrim never changes: once drawn, only its opacity does.
                let full = RECT { left: 0, top: 0, right: w, bottom: h };
                s.surface.paint(drawn.dc, full, |g| draw_scrim(g, &look));
                update(&drawn, Some(0), true);
                s.look = Some(look);
                s.side = side;
                s.panel = Tween::new(risen_from(target, scale), target, now, specs::MORPH);
                s.level = Tween::new(0.0, 1.0, now, specs::POPOVER_IN);
                s.drawn = Some(drawn);
                s.panel_win = Some(panel_win);
                s.room = cap;
                s.painted = None;
                s.dirty = true;
            }
            frame(&mut s, now);
            start = true;
        });
        if start {
            // The scrim first: the panel is shown after it, so it stands over.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = ShowWindow(self.panel, SW_SHOWNOACTIVATE);
            }
            anim::drive(step);
        }
    }

    /// The picture of the page that is dragged arrived (or went): a panel
    /// that is up is drawn again with it, once, where it is. Nothing is up:
    /// the next `show` is given the picture.
    pub fn set_picture(&self, picture: Option<&Rc<PagePicture>>) {
        let started = Instant::now();
        let redrawn = STATE.with(|s| {
            let mut s = s.borrow_mut();
            let Some(look) = s.look.as_mut() else { return false };
            if same_rc(look.picture.as_ref(), picture) {
                return false;
            }
            look.picture = picture.cloned();
            s.painted = None;
            s.dirty = true;
            frame(&mut s, started);
            true
        });
        if redrawn {
            crate::diag::trace(|| {
                format!(
                    "split hint: panel drawn again with the picture in {:.1} ms",
                    started.elapsed().as_secs_f64() * 1000.0
                )
            });
        }
    }

    /// Fades it out with the popover's fade.
    pub fn hide(&self) {
        let moving = STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.drawn.is_none() || s.level.target() <= 0.0 {
                return false;
            }
            let now = Instant::now();
            s.level.to(0.0, now, specs::POPOVER_OUT);
            true
        });
        if moving {
            // With reduced motion the level is already 0: this frame ends it.
            if !step() {
                return;
            }
            anim::drive(step);
        }
    }
}

/// Whether both are the same picture (or both none).
fn same_rc(a: Option<&Rc<PagePicture>>, b: Option<&Rc<PagePicture>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

fn pill_font(scale: f32) -> Font {
    Font::new(size::TEXT_SMALL * scale, size::MEDIUM, Align::Leading)
}

fn level_alpha(level: f32) -> u8 {
    (level.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Puts the frame of `now` on screen: the panel's popup drawn again, at its
/// place and size, when the panel moved; only the opacity of both otherwise.
fn frame(s: &mut State, now: Instant) {
    let State { drawn, panel_win, room, look, panel, level, side, dirty, surface, painted } = s;
    let (Some(scrim), Some(win), Some(look)) = (drawn.as_ref(), panel_win.as_mut(), look.as_ref()) else { return };
    let alpha = level_alpha(level.value(now));
    update(scrim, Some(alpha), false);
    if *dirty {
        let rect = panel.value(now);
        // The panel rises in, or slides to the other half: the same picture
        // at the same size, so the popup only moves (a picture of this size is
        // costly to draw). A panel that ends a whole number of pixels from the
        // picture needs no more; one that ends a little off it (the other
        // half, a pixel wider) is drawn once more after it stops.
        if let Some((was_side, was)) = *painted
            && was_side == *side
            && (same_picture(was, rect)
                || (panel.moving(now)
                    && (rect.width() - was.width()).abs() < 1.5
                    && (rect.height() - was.height()).abs() < 1.5))
        {
            let to = POINT {
                x: win.origin.x + (rect.left - was.left).round() as i32,
                y: win.origin.y + (rect.top - was.top).round() as i32,
            };
            // `win.origin` and `painted` stay those of the picture.
            move_to(win, to, alpha);
            *dirty = panel.moving(now);
            return;
        }
        let at = panel_window(rect, look.size, look.scale);
        let (w, h) = (at.width().min(room.cx).max(1), at.height().min(room.cy).max(1));
        // The panel in the popup's own pixels.
        let local = RectF::new(
            rect.left - at.left as f32,
            rect.top - at.top as f32,
            rect.right - at.left as f32,
            rect.bottom - at.top as f32,
        );
        let side = *side;
        let drawing = Instant::now();
        // The page goes into the popup's picture first (memory writes, which
        // also clear it), Direct2D draws the border and the pill over it.
        let has_picture = match look.picture.as_deref() {
            Some(page) if !win.bits.is_null() => {
                let stride = room.cx.max(1) as usize;
                let bytes = unsafe { std::slice::from_raw_parts_mut(win.bits, stride * room.cy.max(1) as usize * 4) };
                // Direct2D's last frame is in the bitmap before this one writes into it.
                unsafe {
                    let _ = GdiFlush();
                }
                for row in 0..h as usize {
                    let start = row * stride * 4;
                    if let Some(line) = bytes.get_mut(start..start + w as usize * 4) {
                        line.fill(0);
                    }
                }
                let mut area = panel_area(local);
                area.w = area.w.min((w as usize).saturating_sub(area.x));
                area.h = area.h.min((h as usize).saturating_sub(area.y));
                let shot = Shot {
                    data: &page.pixels.data,
                    width: page.pixels.width as usize,
                    height: page.pixels.height as usize,
                };
                let melt = (MELT * look.scale).round() as usize;
                let ground = tear_proxy::bgra(look.palette.field);
                let radius = radius_of(local, look.scale);
                let paint = PanelPaint { scales: (look.scale, look.scale), ground, melt, radius, span: page.span };
                paint_panel_picture(bytes, stride, area, shot, paint);
                true
            }
            _ => false,
        };
        let in_memory = drawing.elapsed();
        surface.paint(win.dc, RECT { left: 0, top: 0, right: w, bottom: h }, |g| {
            draw_panel(g, look, local, side, has_picture)
        });
        unsafe {
            let _ = GdiFlush();
        }
        let in_direct2d = drawing.elapsed();
        win.origin = POINT { x: scrim.origin.x + at.left, y: scrim.origin.y + at.top };
        win.size = SIZE { cx: w, cy: h };
        update(win, Some(alpha), true);
        crate::diag::trace(|| {
            format!(
                "split hint: panel {}x{} drawn in {} us ({}; the picture {} us, Direct2D to {} us)",
                w,
                h,
                drawing.elapsed().as_micros(),
                if has_picture { "with the picture" } else { "wash" },
                in_memory.as_micros(),
                in_direct2d.as_micros()
            )
        });
        *painted = Some((side, rect));
        // One more frame once the panel stops: its last place.
        *dirty = panel.moving(now);
    } else {
        update(win, Some(alpha), false);
    }
}

fn step() -> bool {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.drawn.is_none() {
            return false;
        }
        let now = Instant::now();
        let moving = s.level.moving(now) || s.panel.moving(now) || s.dirty;
        let started = Instant::now();
        frame(&mut s, now);
        crate::diag::trace(|| format!("split hint: frame in {} us", started.elapsed().as_micros()));
        anim::mark("split hint");
        let gone = !s.level.moving(now) && s.level.target() == 0.0;
        if gone {
            for drawn in [&s.drawn, &s.panel_win].into_iter().flatten() {
                unsafe {
                    let _ = ShowWindow(drawn.hwnd, SW_HIDE);
                }
            }
            release(&mut s.drawn);
            release(&mut s.panel_win);
            s.look = None;
            return false;
        }
        moving
    })
}

/// The scrim: the page's shape, dimmed.
fn draw_scrim(g: &Painter, look: &Look) {
    let t = tints(&look.palette);
    g.clear(Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });
    let page = RectF::new(0.0, 0.0, look.size.0, look.size.1);
    if look.radii.iter().all(|r| *r <= 0.0) {
        g.fill(page, t.scrim);
    } else {
        g.polygon(&tabbar::rounded_points(page, look.radii), t.scrim);
    }
}

/// The panel and the pill, in a picture that starts at the panel's keyline.
/// With `picture` the page is already in it (memory writes cleared it and
/// filled the panel): nothing is cleared or washed here.
fn draw_panel(g: &Painter, look: &Look, panel: RectF, side: Side, picture: bool) {
    let t = tints(&look.palette);
    let scale = look.scale;
    let radius = radius_of(panel, scale);
    let keyline = scale.round().max(1.0) * KEYLINE;
    let border = (BORDER * scale).round().max(1.0);
    if !picture {
        g.clear(Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });
        g.round(panel, radius, t.wash);
    }
    g.outline(panel.inset(-keyline, -keyline), radius + keyline, keyline, t.keyline);
    g.outline(panel, radius, border, t.border);

    let index = if side == Side::Left { 0 } else { 1 };
    let Some(&width) = look.pills.get(index) else { return };
    let Some(pill) = pill_rect(panel, width, scale) else { return };
    let round = pill.height() / 2.0;
    g.round(pill.inset(-keyline, -keyline), round + keyline, t.keyline);
    g.round(pill, round, t.pill);
    // Two panes side by side, the one the tab takes filled.
    let (pane_w, pane_h) = (GLYPH_PANE.0 * scale, GLYPH_PANE.1 * scale);
    let left = pill.left + PILL_PAD * scale;
    let top = ((pill.top + pill.bottom - pane_h) / 2.0).round();
    let panes = [
        (Side::Left, RectF::new(left, top, left + pane_w, top + pane_h)),
        (
            Side::Right,
            RectF::new(left + pane_w + GLYPH_GAP * scale, top, left + 2.0 * pane_w + GLYPH_GAP * scale, top + pane_h),
        ),
    ];
    let corner = size::RADIUS_MARK * scale;
    for (which, rect) in panes {
        if which == side {
            g.round(rect, corner, t.pill_ink);
        } else {
            g.outline(rect, corner, scale.round().max(1.0), t.pill_ink.with_alpha(0.7));
        }
    }
    let text_left = left + 2.0 * pane_w + GLYPH_GAP * scale + GLYPH_TO_TEXT * scale;
    let text = RectF::new(text_left, pill.top, pill.right - PILL_PAD * scale + scale, pill.bottom);
    g.text(label(side), text, pill_font(scale), t.pill_ink);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// For the script control: whether it is up, how far in, its side and the
/// panel's place (the popup's pixels).
pub fn state() -> (bool, f32, Option<Side>, [i32; 4]) {
    STATE.with(|s| {
        let s = s.borrow();
        let now = Instant::now();
        let p = s.panel.value(now);
        let up = s.drawn.is_some();
        (up, s.level.value(now), up.then_some(s.side), [p.left as i32, p.top as i32, p.right as i32, p.bottom as i32])
    })
}

#[cfg(all(test, nea_tests))]
#[path = "../../tests/unit/app/split_hint.rs"]
#[rustfmt::skip]
mod tests;
