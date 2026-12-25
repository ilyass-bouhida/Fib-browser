//! The tear proxy: what follows the pointer while a tab is torn off the
//! window, as a window of its own. It looks like the Nea window the tab
//! becomes (the window's ground, the strip with one tab, the toolbar with the
//! address, the picture of the page under them, round corners and the
//! window's soft shadow) and it is the size that window will have. A person
//! lets go, and the real window opens in its place.
//!
//! It is a popup layered per pixel, as the split hint is: it takes no pointer
//! and no keyboard, stands over every other window and is owned by the
//! window the tab left. It is drawn once, and then it only moves: a move is
//! `SetWindowPos` with no size and no copy of its picture. It is drawn again
//! only when its size changes (another monitor with another scale) and when
//! the picture of the page arrives.
//!
//! The picture is made of memory writes, not of Direct2D: a software target
//! renders every pixel that it is bound to, and the page is most of a window
//! 5120 px wide. Direct2D draws the strip and the toolbar, which are the
//! only part that is not a flat colour or a picture. The shadow and the
//! round corners are computed (`shadow_alpha`, `corner_coverage`), so that the
//! window's border follows the curve.
//!
//! Where it goes, how large it is and what the drawing needs are the
//! caller's business (`tear_ui.rs`); what is here that has no window in it
//! is pure (tested).

use std::{cell::RefCell, time::Instant};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::Gdi::GdiFlush,
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

use crate::{
    anim::{self, Tween, specs},
    design::Rgb,
    gfx::{self, Painter, Surface},
    tabbar::{self, Rect},
    tooltip::{Drawn, move_to, new_bitmap, release, update},
};

/// The opacity while the tab is dragged. Held at 1.0 from the release on.
pub const OPACITY: f32 = 0.92;

/// The shadow: its blur (two sigmas, logical px), how far down it falls and
/// its darkest value. Windows draws a window's shadow about this large.
const SHADOW_BLUR: f32 = 28.0;
const SHADOW_DROP: f32 = 8.0;
const SHADOW_PEAK_LIGHT: f32 = 0.34;
const SHADOW_PEAK_DARK: f32 = 0.62;
/// The shadow reaches this many sigmas past the window.
const SHADOW_SIGMAS: f32 = 3.0;

/// The room around the window that its shadow takes, device px.
pub fn margin_for(scale: f32) -> i32 {
    let sigma = SHADOW_BLUR / 2.0 * scale;
    (SHADOW_SIGMAS * sigma + SHADOW_DROP * scale).ceil() as i32
}

/// The window's corner, device px.
pub fn corner_radius(scale: f32) -> f32 {
    tabbar::WINDOW_RADIUS * scale
}

/// The border of the window, device px: one per 100 %.
pub fn border_width(scale: f32) -> usize {
    scale.round().max(1.0) as usize
}

// ---------- geometry (pure) ----------

/// Where the proxy goes for a pointer at `pointer` (screen px) that holds it
/// `grip` px from its top left, `size` large, kept where its top can be
/// reached on `work` (`fit_in_work_area`, which the new window applies too,
/// so a window that opens on this rect does not move).
pub fn proxy_rect(pointer: (i32, i32), grip: (i32, i32), size: (i32, i32), work: RECT) -> RECT {
    let (left, top) = (pointer.0 - grip.0, pointer.1 - grip.1);
    super::fit_in_work_area(RECT { left, top, right: left + size.0, bottom: top + size.1 }, work)
}

/// The size of the window that the tab becomes: the size of the window it
/// leaves, in logical pixels, at the scale of the monitor it lands on (a
/// monitor at 200 % gets twice the pixels of one at 100 %), within what the
/// command line accepts and the work area of that monitor.
pub fn window_size(source: (i32, i32), source_scale: f32, target_scale: f32, work: RECT) -> (i32, i32) {
    let k = if source_scale > 0.0 { target_scale / source_scale } else { 1.0 };
    let side = |v: i32, room: i32| {
        let wanted = (v as f32 * k).round() as i32;
        let (lo, hi) = (*crate::window_launch::SIZE_RANGE.start(), *crate::window_launch::SIZE_RANGE.end());
        wanted.min(room.max(lo)).clamp(lo, hi)
    };
    (side(source.0, work.right - work.left), side(source.1, work.bottom - work.top))
}

/// The invisible resize frame of a window: Windows keeps one on the left, the
/// right and the bottom (the top is gone), so the window's rect is a few
/// pixels larger than what the person sees. The proxy shows what the person
/// sees; the new window gets the rect with the frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Insets {
    pub left: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Insets {
    /// The frame the window has at another scale (device px).
    pub fn scaled(self, from: f32, to: f32) -> Insets {
        let k = if from > 0.0 { to / from } else { 1.0 };
        let side = |v: i32| (v as f32 * k).round() as i32;
        Insets { left: side(self.left), right: side(self.right), bottom: side(self.bottom) }
    }
}

/// What the person sees of a window whose rect is `outer`.
pub fn visible_rect(outer: RECT, frame: Insets) -> RECT {
    RECT {
        left: outer.left + frame.left,
        top: outer.top,
        right: (outer.right - frame.right).max(outer.left + frame.left),
        bottom: (outer.bottom - frame.bottom).max(outer.top),
    }
}

/// The rect of a window that shows `visible`: the frame is added back.
pub fn outer_rect(visible: RECT, frame: Insets) -> RECT {
    RECT {
        left: visible.left - frame.left,
        top: visible.top,
        right: visible.right + frame.right,
        bottom: visible.bottom + frame.bottom,
    }
}

/// How the window's pieces that Direct2D draws are cut: the window less its
/// page (the strip, the toolbar, the margins of a card), and the corners of
/// the page's card, which the strip's painter rounds. All in window pixels.
pub fn chrome_pieces(size: (i32, i32), content: Rect, card_radius: f32) -> Vec<Rect> {
    let (w, h) = size;
    let c = Rect::new(
        content.left.clamp(0, w),
        content.top.clamp(0, h),
        content.right.clamp(0, w),
        content.bottom.clamp(0, h),
    );
    let mut pieces = vec![
        Rect::new(0, 0, w, c.top),
        Rect::new(0, c.bottom, w, h),
        Rect::new(0, c.top, c.left, c.bottom),
        Rect::new(c.right, c.top, w, c.bottom),
    ];
    if card_radius > 0.0 {
        let r = card_radius.ceil() as i32 + 1;
        let (r_w, r_h) = (r.min(c.width() / 2), r.min(c.height() / 2));
        pieces.extend([
            Rect::new(c.left, c.top, c.left + r_w, c.top + r_h),
            Rect::new(c.right - r_w, c.top, c.right, c.top + r_h),
            Rect::new(c.left, c.bottom - r_h, c.left + r_w, c.bottom),
            Rect::new(c.right - r_w, c.bottom - r_h, c.right, c.bottom),
        ]);
    }
    pieces.retain(|p| p.width() > 0 && p.height() > 0);
    pieces
}

/// How much of the pixel at (`x`, `y`) of a window `size` large with corners
/// of `radius` is inside it, 0 to 1 (the pixel's centre against the edge, one
/// pixel of smoothing).
pub fn corner_coverage(x: usize, y: usize, size: (usize, usize), radius: f32) -> f32 {
    let rect = (0.0, 0.0, size.0 as f32, size.1 as f32);
    (0.5 - rounded_distance((x as f32 + 0.5, y as f32 + 0.5), rect, radius)).clamp(0.0, 1.0)
}

/// The same against the window pulled in by `by` on every side (the inside
/// of the border), its corner `by` tighter.
pub fn inner_coverage(x: usize, y: usize, size: (usize, usize), radius: f32, by: f32) -> f32 {
    let rect = (by, by, size.0 as f32 - by, size.1 as f32 - by);
    (0.5 - rounded_distance((x as f32 + 0.5, y as f32 + 0.5), rect, (radius - by).max(0.0))).clamp(0.0, 1.0)
}

/// The distance from a point to the edge of a rounded rectangle, negative
/// inside it.
pub fn rounded_distance(p: (f32, f32), rect: (f32, f32, f32, f32), radius: f32) -> f32 {
    let (cx, cy) = ((rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0);
    let (hx, hy) = ((rect.2 - rect.0) / 2.0 - radius, (rect.3 - rect.1) / 2.0 - radius);
    let (qx, qy) = ((p.0 - cx).abs() - hx, (p.1 - cy).abs() - hy);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

/// The shadow's opacity (0 to 255) at signed distance `d` from the edge of
/// its shape, from `lut`.
pub fn shadow_alpha(lut: &[u8], sigma: f32, d: f32) -> u8 {
    let steps = ((d + SHADOW_SIGMAS * sigma) / LUT_STEP).round();
    if steps < 0.0 {
        return lut.first().copied().unwrap_or(0);
    }
    lut.get(steps as usize).copied().unwrap_or(0)
}

const LUT_STEP: f32 = 0.25;

/// A Gaussian edge: the opacity by distance from the shape's edge, `peak`
/// at and inside it, falling to nothing at `SHADOW_SIGMAS` sigmas outside.
pub fn shadow_lut(sigma: f32, peak: f32) -> Vec<u8> {
    let sigma = sigma.max(0.25);
    let n = ((2.0 * SHADOW_SIGMAS * sigma) / LUT_STEP).ceil() as usize + 1;
    (0..n)
        .map(|i| {
            let d = i as f32 * LUT_STEP - SHADOW_SIGMAS * sigma;
            let v = 0.5 * gfx::erfc(d / (sigma * std::f32::consts::SQRT_2));
            (peak * v * 255.0).round().clamp(0.0, 255.0) as u8
        })
        .collect()
}

// ---------- the pixels (pure over memory) ----------

/// A rectangle of pixels in a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// A picture of the page: premultiplied BGRA, `width` Ã— `height`.
#[derive(Clone, Copy)]
pub struct Shot<'a> {
    pub data: &'a [u8],
    pub width: usize,
    pub height: usize,
}

/// Writes the page into `area` of `dst` (premultiplied BGRA, `stride` pixels
/// a row): the picture fitted to the width of the area, from the top, one
/// source pixel for each; where there is no picture, or it ends, `ground`.
/// A picture as wide as the area is copied row by row.
pub fn paint_page(dst: &mut [u8], stride: usize, area: Area, shot: Option<Shot>, ground: [u8; 4]) {
    if area.w == 0 || area.h == 0 {
        return;
    }
    let shot = shot.filter(|s| s.width > 0 && s.data.len() >= s.width * s.height * 4);
    let ground_row: Vec<u8> = ground.iter().copied().cycle().take(area.w * 4).collect();
    for row in 0..area.h {
        let start = ((area.y + row) * stride + area.x) * 4;
        let Some(line) = dst.get_mut(start..start + area.w * 4) else { return };
        let source = shot.and_then(|s| {
            let sy = row * s.width / area.w;
            (sy < s.height).then(|| &s.data[sy * s.width * 4..(sy + 1) * s.width * 4])
        });
        match source {
            Some(src) if src.len() == line.len() => line.copy_from_slice(src),
            Some(src) => {
                let sw = src.len() / 4;
                for (x, pixel) in line.chunks_exact_mut(4).enumerate() {
                    let sx = x * sw / area.w;
                    pixel.copy_from_slice(&src[sx * 4..sx * 4 + 4]);
                }
            }
            None => line.copy_from_slice(&ground_row),
        }
    }
}

/// The shadow: the Gaussian's sigma, how far down it falls and how dark it
/// is, all in device px but the opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub sigma: f32,
    pub drop: f32,
    pub peak: f32,
}

/// What the corners and the border of the window need.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub radius: f32,
    /// The border's width, px.
    pub border: usize,
    /// The border's colour, blue first.
    pub line: [u8; 3],
    pub shadow: Shadow,
}

/// The shadow into `dst`, around the window at (`margin`, `margin`) of size
/// `size`: the shape of the window moved down, blurred. Only what the window
/// does not cover is written (its corners included).
pub fn paint_shadow(
    dst: &mut [u8],
    bitmap: (usize, usize),
    margin: usize,
    size: (usize, usize),
    radius: f32,
    shadow: Shadow,
) {
    let Shadow { sigma, drop, peak } = shadow;
    let lut = shadow_lut(sigma, peak);
    let (bw, bh) = bitmap;
    let shape = (margin as f32, margin as f32 + drop, (margin + size.0) as f32, (margin + size.1) as f32 + drop);
    let r = radius.ceil() as usize + 1;
    for y in 0..bh {
        let inside_rows = y >= margin + r && y + r < margin + size.1;
        let mut write = |x: usize| {
            let d = rounded_distance((x as f32 + 0.5, y as f32 + 0.5), shape, radius);
            let a = shadow_alpha(&lut, sigma, d);
            if a > 0 {
                let at = (y * bw + x) * 4;
                if let Some(px) = dst.get_mut(at..at + 4) {
                    px.copy_from_slice(&[0, 0, 0, a]);
                }
            }
        };
        if inside_rows {
            (0..margin).for_each(&mut write);
            (margin + size.0..bw).for_each(&mut write);
        } else {
            (0..bw).for_each(&mut write);
        }
    }
}

/// The window's round corners and its border, over a picture whose window
/// starts at (`margin`, `margin`) and is `size` large: the corners cut the
/// window to the arc (the shadow shows through), and the border is
/// `edge.border` px of `edge.line` just inside the edge, following the arc.
/// Straight edges are written as lines.
pub fn finish_edges(dst: &mut [u8], bitmap: (usize, usize), margin: usize, size: (usize, usize), edge: Edge) {
    let (bw, _) = bitmap;
    let (w, h) = size;
    let Edge { radius, border, line, shadow } = edge;
    let r = (radius.ceil() as usize + 1).min(w / 2).min(h / 2);
    let lut = shadow_lut(shadow.sigma, shadow.peak);
    let behind_shape =
        (margin as f32, margin as f32 + shadow.drop, (margin + w) as f32, (margin + h) as f32 + shadow.drop);
    let b = border as f32;
    // The corners: how much of each pixel is the window, and how much is
    // inside its border.
    for (cx, cy) in [(0, 0), (w - r, 0), (0, h - r), (w - r, h - r)] {
        for y in cy..cy + r {
            for x in cx..cx + r {
                let outer = corner_coverage(x, y, size, radius);
                let inner = inner_coverage(x, y, size, radius, b);
                let at = ((margin + y) * bw + margin + x) * 4;
                let Some(px) = dst.get_mut(at..at + 4) else { continue };
                let p = ((margin + x) as f32 + 0.5, (margin + y) as f32 + 0.5);
                let behind = shadow_alpha(&lut, shadow.sigma, rounded_distance(p, behind_shape, radius)) as f32;
                let ring = (outer - inner).max(0.0);
                for c in 0..3 {
                    px[c] = (px[c] as f32 * inner + line[c] as f32 * ring).round().min(255.0) as u8;
                }
                px[3] = (px[3] as f32 * inner + 255.0 * ring + behind * (1.0 - outer)).round().min(255.0) as u8;
            }
        }
    }
    // The straight parts of the border.
    let opaque = [line[0], line[1], line[2], 255];
    for k in 0..border.min(h / 2).min(w / 2) {
        for x in r..w.saturating_sub(r) {
            for y in [k, h - 1 - k] {
                let at = ((margin + y) * bw + margin + x) * 4;
                if let Some(px) = dst.get_mut(at..at + 4) {
                    px.copy_from_slice(&opaque);
                }
            }
        }
        for y in r..h.saturating_sub(r) {
            for x in [k, w - 1 - k] {
                let at = ((margin + y) * bw + margin + x) * 4;
                if let Some(px) = dst.get_mut(at..at + 4) {
                    px.copy_from_slice(&opaque);
                }
            }
        }
    }
}

/// A colour as a premultiplied opaque BGRA pixel.
pub fn bgra(c: Rgb) -> [u8; 4] {
    [c.2, c.1, c.0, 255]
}

// ---------- the window ----------

/// A mark on the page: where it stands and how it is drawn.
pub type Overlay<'a> = (Rect, &'a dyn Fn(&Painter));

/// What a drawing is made of; the caller holds the data (`tear_ui.rs`).
pub struct Scene<'a> {
    /// The window's size, device px.
    pub size: (i32, i32),
    pub scale: f32,
    pub dark: bool,
    /// The page's ground.
    pub ground: Rgb,
    /// The window's border.
    pub line: Rgb,
    /// The page, in window pixels.
    pub content: Rect,
    /// The corner of the page's card (0: the page is square).
    pub card_radius: f32,
    pub picture: Option<Shot<'a>>,
    /// The strip, the toolbar and the rest of the chrome, in window pixels:
    /// called once for each piece that Direct2D is bound to.
    pub chrome: &'a dyn Fn(&Painter),
    /// What stands on the page while there is no picture: where, and how.
    pub overlay: Option<Overlay<'a>>,
}

struct State {
    drawn: Option<Drawn>,
    surface: Surface,
    /// 0 gone, 1 shown.
    level: Tween<f32>,
    /// The opacity at level 1: `OPACITY` while dragged, 1 from the release.
    peak: f32,
    margin: i32,
    /// The window (without its shadow), screen px.
    rect: RECT,
    /// It waits for the new window: it stays, whole, until `hide`.
    holding: bool,
    /// It went out of sight for a guest (`fade_away`): its picture is kept,
    /// so that `reveal` brings it back without drawing it again.
    keep: bool,
    /// Pictures drawn: `show`, and `repaint` (counted in `repaints` too).
    draws: u32,
    /// Of `draws`, the ones that `repaint` made: the picture of the page arriving late.
    repaints: u32,
    moves: u32,
    /// The longest and the total time of the window moves, ms.
    move_ms_max: f32,
    move_ms_total: f32,
    last_draw_ms: f32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        drawn: None,
        surface: Surface::default(),
        level: Tween::rest(0.0),
        peak: OPACITY,
        margin: 0,
        rect: RECT::default(),
        holding: false,
        keep: false,
        draws: 0,
        repaints: 0,
        moves: 0,
        move_ms_max: 0.0,
        move_ms_total: 0.0,
        last_draw_ms: 0.0,
    });
}

/// The proxy's window; its picture and place are in `STATE`.
pub struct Proxy {
    pub hwnd: HWND,
}

impl Proxy {
    pub fn create(owner: HWND) -> windows::core::Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: w!("NeaTearProxy"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("NeaTearProxy"),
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
            )?;
            Ok(Self { hwnd })
        }
    }

    /// Draws the proxy for `scene` with its window at `rect` (screen px) and
    /// shows it: a hidden one fades in (the popover's fade), a shown one is
    /// drawn again where it is, at its new size.
    pub fn show(&self, rect: RECT, scene: &Scene) -> bool {
        let started = Instant::now();
        let margin = margin_for(scene.scale);
        let (w, h) = scene.size;
        let (bw, bh) = (w + 2 * margin, h + 2 * margin);
        let origin = POINT { x: rect.left - margin, y: rect.top - margin };
        let ok = STATE.with(|s| {
            let mut s = s.borrow_mut();
            let shown = s.drawn.is_some() && s.level.target() > 0.0;
            release(&mut s.drawn);
            let Some(drawn) = new_bitmap(self.hwnd, SIZE { cx: bw, cy: bh }, origin) else { return false };
            draw(&mut s.surface, &drawn, margin, scene);
            let now = Instant::now();
            let from = if shown { s.level.value(now) } else { 0.0 };
            s.level = Tween::new(from, 1.0, now, specs::POPOVER_IN);
            s.keep = false;
            s.margin = margin;
            s.rect = rect;
            let alpha = level_alpha(s.level.value(now), s.peak);
            update(&drawn, Some(alpha), true);
            s.drawn = Some(drawn);
            s.draws += 1;
            s.last_draw_ms = started.elapsed().as_secs_f32() * 1000.0;
            true
        });
        if !ok {
            return false;
        }
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                origin.x,
                origin.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        anim::drive(step);
        true
    }

    /// Draws the same window again where it is (the picture of the page
    /// arrived).
    pub fn repaint(&self, scene: &Scene) -> bool {
        let started = Instant::now();
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            let State { drawn, surface, level, peak, margin, draws, repaints, last_draw_ms, .. } = &mut *s;
            let Some(drawn) = drawn.as_mut() else { return false };
            if scene.size.0 + 2 * *margin != drawn.size.cx || scene.size.1 + 2 * *margin != drawn.size.cy {
                return false;
            }
            draw(surface, drawn, *margin, scene);
            update(drawn, Some(level_alpha(level.value(Instant::now()), *peak)), true);
            *draws += 1;
            *repaints += 1;
            *last_draw_ms = started.elapsed().as_secs_f32() * 1000.0;
            true
        })
    }

    /// Moves the window's top left to (`left`, `top`) on the screen. Nothing
    /// is drawn: the picture it has is the picture it keeps.
    pub fn move_to(&self, left: i32, top: i32) {
        let moved = STATE.with(|s| {
            let mut s = s.borrow_mut();
            let margin = s.margin;
            let (dx, dy) = (left - s.rect.left, top - s.rect.top);
            if dx == 0 && dy == 0 {
                return false;
            }
            s.rect = RECT { left, top, right: s.rect.right + dx, bottom: s.rect.bottom + dy };
            if let Some(d) = s.drawn.as_mut() {
                d.origin = POINT { x: left - margin, y: top - margin };
            }
            s.moves += 1;
            true
        });
        if moved {
            let margin = STATE.with(|s| s.borrow().margin);
            let started = Instant::now();
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    left - margin,
                    top - margin,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            let took = started.elapsed().as_secs_f32() * 1000.0;
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.move_ms_max = s.move_ms_max.max(took);
                s.move_ms_total += took;
            });
        }
    }

    /// The tab was let go: the proxy stays where it is, whole (full opacity),
    /// until `hide`.
    pub fn hold(&self) {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.holding = true;
            s.peak = 1.0;
            let now = Instant::now();
            s.level = Tween::rest(1.0);
            if let Some(d) = s.drawn.as_ref() {
                update(d, Some(level_alpha(s.level.value(now), s.peak)), false);
            }
        });
    }

    /// Fades it out with the popover's fade, and hides it.
    pub fn hide(&self) {
        self.fade(false);
    }

    /// Fades it out as `hide` does, but keeps its picture: the tab is a
    /// guest in another window for a while, and `reveal` brings the proxy
    /// back when it leaves.
    pub fn fade_away(&self) {
        self.fade(true);
    }

    fn fade(&self, keep: bool) {
        let moving = STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.drawn.is_none() || s.level.target() <= 0.0 {
                return false;
            }
            let now = Instant::now();
            s.holding = false;
            s.keep = keep;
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

    /// Brings back a proxy that `fade_away` took out of sight, with its
    /// window's top left at (`rect.left`, `rect.top`): it fades in with the
    /// popover's fade, and nothing is drawn again. False when it has no
    /// picture kept (then the caller draws it, `show`).
    pub fn reveal(&self, rect: RECT) -> bool {
        let origin = STATE.with(|s| {
            let mut s = s.borrow_mut();
            if !s.keep {
                return None;
            }
            let margin = s.margin;
            let origin = POINT { x: rect.left - margin, y: rect.top - margin };
            let now = Instant::now();
            let from = s.level.value(now);
            s.level = Tween::new(from, 1.0, now, specs::POPOVER_IN);
            s.keep = false;
            s.rect = rect;
            let alpha = level_alpha(s.level.value(now), s.peak);
            let drawn = s.drawn.as_mut()?;
            drawn.origin = origin;
            move_to(drawn, origin, alpha);
            Some(origin)
        });
        let Some(origin) = origin else { return false };
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                origin.x,
                origin.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        anim::drive(step);
        true
    }

    /// Whether `reveal` has a picture to bring back.
    pub fn kept(&self) -> bool {
        STATE.with(|s| s.borrow().keep)
    }

    /// Hides it at once (the window is closing).
    pub fn hide_now(&self) {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.level = Tween::rest(0.0);
            s.holding = false;
            s.keep = false;
            s.peak = OPACITY;
            if s.drawn.is_some() {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                release(&mut s.drawn);
            }
        });
    }
}

fn level_alpha(level: f32, peak: f32) -> u8 {
    (level.clamp(0.0, 1.0) * peak.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn step() -> bool {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let now = Instant::now();
        let level = s.level.value(now);
        let moving = s.level.moving(now);
        let alpha = level_alpha(level, s.peak);
        let Some(drawn) = s.drawn.as_ref() else { return false };
        update(drawn, Some(alpha), false);
        anim::mark("tear proxy");
        if !moving && s.level.target() == 0.0 {
            unsafe {
                let _ = ShowWindow(drawn.hwnd, SW_HIDE);
            }
            // A guest keeps the picture for the way back.
            if !s.keep {
                release(&mut s.drawn);
                s.peak = OPACITY;
            }
            return false;
        }
        moving
    })
}

/// Draws the whole picture: the shadow, the page, the strip, then the
/// corners and the border.
fn draw(surface: &mut Surface, drawn: &Drawn, margin: i32, scene: &Scene) {
    let (w, h) = (scene.size.0.max(1) as usize, scene.size.1.max(1) as usize);
    let (bw, bh) = (drawn.size.cx as usize, drawn.size.cy as usize);
    let m = margin as usize;
    if drawn.bits.is_null() {
        return;
    }
    // Zero: nothing drawn yet (transparent).
    let bytes = unsafe { std::slice::from_raw_parts_mut(drawn.bits, bw * bh * 4) };
    bytes.fill(0);
    let radius = corner_radius(scene.scale);
    let shadow = Shadow {
        sigma: SHADOW_BLUR / 2.0 * scene.scale,
        drop: (SHADOW_DROP * scene.scale).round(),
        peak: if scene.dark { SHADOW_PEAK_DARK } else { SHADOW_PEAK_LIGHT },
    };
    paint_shadow(bytes, (bw, bh), m, (w, h), radius, shadow);
    // The page: its picture, or its ground.
    let c = scene.content;
    let area = Area {
        x: m + c.left.max(0) as usize,
        y: m + c.top.max(0) as usize,
        w: c.width().max(0) as usize,
        h: c.height().max(0) as usize,
    };
    paint_page(bytes, bw, area, scene.picture, bgra(scene.ground));
    // The strip and the toolbar: Direct2D, bound to the pieces only.
    let offset = margin as f32;
    for piece in chrome_pieces(scene.size, c, scene.card_radius) {
        let bound = RECT {
            left: margin + piece.left,
            top: margin + piece.top,
            right: margin + piece.right,
            bottom: margin + piece.bottom,
        };
        surface.paint(drawn.dc, bound, |g| g.offset(offset, offset, |g| (scene.chrome)(g)));
    }
    if scene.picture.is_none()
        && let Some((rect, paint)) = scene.overlay
    {
        let bound = RECT {
            left: margin + rect.left,
            top: margin + rect.top,
            right: margin + rect.right,
            bottom: margin + rect.bottom,
        };
        surface.paint(drawn.dc, bound, |g| g.offset(offset, offset, |g| paint(g)));
    }
    // Direct2D's pieces are in the bitmap before the next lines read it.
    unsafe {
        let _ = GdiFlush();
    }
    let edge =
        Edge { radius, border: border_width(scene.scale), line: [scene.line.2, scene.line.1, scene.line.0], shadow };
    finish_edges(bytes, (bw, bh), m, (w, h), edge);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// For the script control: whether it is up, how far in, its window on the
/// screen, how many times its picture was drawn and moved, and the last draw.
pub fn state() -> ProxyState {
    STATE.with(|s| {
        let s = s.borrow();
        let r = s.rect;
        ProxyState {
            up: s.drawn.is_some(),
            level: s.level.value(Instant::now()),
            holding: s.holding,
            rect: [r.left, r.top, r.right, r.bottom],
            draws: s.draws,
            repaints: s.repaints,
            moves: s.moves,
            move_ms_max: s.move_ms_max,
            move_ms_total: s.move_ms_total,
            last_draw_ms: s.last_draw_ms,
        }
    })
}

/// What `state` says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProxyState {
    pub up: bool,
    pub level: f32,
    pub holding: bool,
    pub rect: [i32; 4],
    pub draws: u32,
    pub repaints: u32,
    pub moves: u32,
    pub move_ms_max: f32,
    pub move_ms_total: f32,
    pub last_draw_ms: f32,
}

#[cfg(all(test, nea_tests))]
#[path = "../../tests/unit/app/tear_proxy.rs"]
#[rustfmt::skip]
mod tests;
