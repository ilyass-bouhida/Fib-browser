//! The last look of a page (`look.rs`) wired to the window. A tab that
//! comes back with a view that has nothing to draw (made out of sight, or
//! parked) shows its picture from disk at once, in a window over the
//! page; the window goes when the page has drawn its first frame
//! (`WebTab::after_frame`) and a capture of the view shows the page, and at
//! the latest after `look::HOLD`.
//!
//! Measured before: a page loaded out of sight came on screen 350 ms after
//! the click, with an empty ground until then.
//!
//! A window that a torn tab opened (`tear_ui`) shows the picture the old
//! window made of the page, from a file with a one-time name in the same
//! folder, until the page paints. The window deletes the file when the
//! picture goes, and at exit.

use std::{cell::RefCell, path::PathBuf};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{BeginPaint, EndPaint, GdiFlush, PAINTSTRUCT, UpdateWindow},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

use super::App;
use crate::{image, look, tabs::Live};

const TIMER_LOOK: usize = 0x56;
/// Two animation frames do not prove that the page is on screen: a view that
/// wakes from a park makes its surfaces again, and Notion stayed white for 5
/// frames 150 ms after them. The picture goes when a capture of the view has
/// the page in it; the screen shows that frame this much later.
const AFTER_PROOF_MS: u32 = 50;
const TIMER_LOOK_PROOF: usize = 0x59;
/// A capture that came back empty is asked for again this much later.
const PROOF_AGAIN_MS: u32 = 50;
const TIMER_LOOK_SAVE: usize = 0x57;
/// A page that came on screen gets its picture this much later.
const SAVE_AFTER_MS: u32 = 1500;
const SAVE_AGAIN_MS: u32 = 4000;
const TIMER_LOOK_HELD: usize = 0x58;
/// The longest a left view stays under the new page for its picture. The
/// engine takes it in a frame or two.
const HELD_MS: u32 = 300;
/// A view hidden this long has lost its frame: going back to one that had
/// been hidden for minutes showed the empty ground for 400 ms (recorded).
/// Shorter, the frame is often still there, and the picture would only
/// cover the page for its first frames.
const HIDDEN_COLD: std::time::Duration = std::time::Duration::from_secs(1);
const TIMER_INCOMING: usize = 0x5a;
/// After the new page says it drew (two of its animation frames), the
/// screen shows that frame this much later; the view left goes under it then.
const AFTER_INCOMING_MS: u32 = 20;
/// The longest the picture of a torn tab stays when the page does not say
/// that it drew: a slow page. The page is left empty after it, as any other.
const LAUNCH_HOLD_MS: u32 = 6000;

thread_local! {
    /// The second picture of this time on screen is asked for.
    static SAVED_AGAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static WINDOW: RefCell<Option<HWND>> = const { RefCell::new(None) };
    static PICTURE: RefCell<Option<image::Pixels>> = const { RefCell::new(None) };
    /// The page's ground, which the place of a picture taken down gets.
    static GROUND: std::cell::Cell<Option<crate::design::Rgb>> = const { std::cell::Cell::new(None) };
    /// The tab whose picture is up.
    static TAB: RefCell<Option<u64>> = const { RefCell::new(None) };
    /// The file of the picture of a torn tab, while that picture is up.
    static LAUNCH_FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    /// The tab just shown under a view left a moment ago, until it draws.
    static INCOMING: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// When the incoming tab was shown, for the trace.
    static INCOMING_AT: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
    /// The held views whose picture came while the new page had not drawn.
    static CAPTURED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn look_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                PICTURE.with(|p| {
                    if let Some(px) = p.borrow().as_ref() {
                        let rect = RECT { left: 0, top: 0, right: px.width as i32, bottom: px.height as i32 };
                        crate::gfx::picture_gdi(hdc, rect, &px.data, px.width, px.height);
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe extern "system" fn on_timer(hwnd: HWND, _: u32, id: usize, _: u32) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
    hide();
}

unsafe extern "system" fn on_proof_timer(hwnd: HWND, _: u32, id: usize, _: u32) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
    if let Some(tab) = shown_for() {
        super::with_app(|app| app.prove_look(tab));
    }
}

unsafe extern "system" fn on_save_timer(hwnd: HWND, _: u32, id: usize, _: u32) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
    super::with_app(|app| {
        for tab in app.visible_tabs() {
            app.capture_thumb(tab, true);
        }
    });
    // A page that woke may not have drawn yet at the first one (its empty
    // picture is not kept): one more, later.
    if !SAVED_AGAIN.with(|s| s.replace(true)) {
        unsafe {
            SetTimer(Some(hwnd), TIMER_LOOK_SAVE, SAVE_AGAIN_MS, Some(on_save_timer));
        }
    }
}

unsafe extern "system" fn on_held_timer(hwnd: HWND, _: u32, id: usize, _: u32) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
    if INCOMING.with(|i| i.take()).is_some() {
        crate::diag::trace(|| "held views released before the new page drew".to_string());
    }
    CAPTURED.with(|c| c.borrow_mut().clear());
    super::with_app(|app| app.release_views(None));
}

unsafe extern "system" fn on_incoming_timer(hwnd: HWND, _: u32, id: usize, _: u32) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
    super::with_app(|app| app.incoming_on_screen());
}

fn window(owner: HWND) -> Option<HWND> {
    if let Some(hwnd) = WINDOW.with(|w| *w.borrow()) {
        return Some(hwnd);
    }
    let hwnd = unsafe {
        let instance = GetModuleHandleW(None).ok()?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(look_proc),
            hInstance: instance,
            lpszClassName: w!("NeaLook"),
            hCursor: LoadCursorW(None, IDC_ARROW).ok()?,
            ..Default::default()
        };
        RegisterClassW(&class);
        CreateWindowExW(
            // Layered: it has pixels of its own, and it is clear while it paints.
            WS_EX_NOACTIVATE,
            w!("NeaLook"),
            None,
            WS_CHILD,
            0,
            0,
            0,
            0,
            Some(owner),
            None,
            Some(instance),
            None,
        )
        .ok()?
    };
    WINDOW.with(|w| *w.borrow_mut() = Some(hwnd));
    Some(hwnd)
}

/// Shows the picture window with the new picture in it. A hidden window
/// keeps the pixels it last showed, and they came on screen at the show, for
/// one or two refreshes before the paint (the picture of another tab: 3 of
/// 224 tab changes). The window shows first under the views, which cover it,
/// is painted there, and then goes over them. It does not clip its siblings,
/// or the paint under the views would draw nothing. A layered window, which
/// has pixels of its own, made some views come on screen empty (3 of 224;
/// 14 of 224 when it was layered only while it showed).
fn show_painted(hwnd: HWND, x: i32, y: i32, width: i32, height: i32) {
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = UpdateWindow(hwnd);
        let _ = GdiFlush();
        let _ = SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// Takes the picture down and lets go of its pixels.
fn hide() {
    TAB.with(|t| *t.borrow_mut() = None);
    PICTURE.with(|p| *p.borrow_mut() = None);
    delete_launch_file();
    let Some(hwnd) = WINDOW.with(|w| *w.borrow()) else { return };
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return;
        }
        let mut rect = RECT::default();
        let _ = GetWindowRect(hwnd, &mut rect);
        let _ = ShowWindow(hwnd, SW_HIDE);
        // The picture was painted into the window's own pixels, and they
        // stay there under the views: a picture of a tab left long ago
        // showed between two other tabs (seen in a recording).
        let (Ok(parent), Some(ground)) = (GetParent(hwnd), GROUND.with(|g| g.get())) else { return };
        let mut corners = [POINT { x: rect.left, y: rect.top }, POINT { x: rect.right, y: rect.bottom }];
        windows::Win32::Graphics::Gdi::MapWindowPoints(None, Some(parent), &mut corners);
        let rect = RECT { left: corners[0].x, top: corners[0].y, right: corners[1].x, bottom: corners[1].y };
        crate::gfx::fill_under_children(parent, rect, ground);
    }
}

/// The torn tab's picture file goes: the picture is down, or the window ends.
fn delete_launch_file() {
    if let Some(file) = LAUNCH_FILE.with(|f| f.borrow_mut().take()) {
        let _ = std::fs::remove_file(file);
    }
}

/// The bytes of a picture file that another process wrote: nothing is read
/// from a file larger than `look::MAX_NAMED_BYTES`, or from one that is not
/// there.
fn read_capped(file: &std::path::Path) -> Option<Vec<u8>> {
    let len = std::fs::metadata(file).ok()?.len();
    if !look::within_cap(len) {
        crate::diag::trace(|| format!("look: a picture file of {len} bytes is over the cap and was not read"));
        return None;
    }
    std::fs::read(file).ok()
}

fn launch_up() -> bool {
    LAUNCH_FILE.with(|f| f.borrow().is_some())
}

/// Whether the picture of `id` is up (for scripts).
pub(super) fn shown_for() -> Option<u64> {
    TAB.with(|t| *t.borrow())
}

impl App {
    /// Before the view of `id` is shown: its picture, when the view has
    /// nothing to draw. Call `look_wait` after the view is shown.
    pub(super) fn show_look(&mut self, id: u64) {
        hide();
        let Some(tab) = self.tabs.get(id) else { return };
        // A private tab has no picture, and nothing of it is traced.
        if tab.private {
            return;
        }
        // A suspended view also has nothing to draw until the engine wakes it,
        // and a tab with no view has to make one: going back to either showed
        // the empty ground for 2.8 s (recorded).
        let making = !matches!(tab.live, Live::Ready(_));
        let cold = match &tab.live {
            Live::Ready(web) => {
                !web.drawn
                    || web.suspended
                    || web.is_engine_suspended()
                    || web.hidden_at.is_some_and(|at| at.elapsed() >= HIDDEN_COLD)
            }
            Live::Asleep | Live::Creating => true,
        };
        crate::diag::trace(|| format!("look tab={id} cold={cold} url={}", tab.url));
        if !cold || !look::wanted(&tab.url) {
            return;
        }
        let panes = self.shown_panes();
        let [(pane_id, pane)] = panes.as_slice() else { return };
        if *pane_id != id {
            return;
        }
        crate::diag::trace(|| format!("look tab={id} file={}", look::key(&tab.url)));
        let rect = RECT { left: pane.left, top: pane.top, right: pane.right, bottom: pane.bottom };
        let width = (rect.right - rect.left).max(0) as u32;
        let file = look::path(&crate::storage::data_dir().join(look::DIR), &tab.url);
        let Some(px) = std::fs::read(file).ok().and_then(|bytes| image::decode_fit(&bytes, width)) else { return };
        let Some(hwnd) = window(self.hwnd) else { return };
        // The picture fits the width; it never stands past the page.
        let height = (px.height as i32).min(rect.bottom - rect.top);
        PICTURE.with(|p| *p.borrow_mut() = Some(px));
        TAB.with(|t| *t.borrow_mut() = Some(id));
        GROUND.with(|g| g.set(Some(self.palette.field)));
        show_painted(hwnd, rect.left, rect.top, width as i32, height);
        unsafe {
            // A view being made loads its page first: as long as a torn tab's.
            let hold = if making { LAUNCH_HOLD_MS } else { look::HOLD.as_millis() as u32 };
            SetTimer(Some(self.hwnd), TIMER_LOOK, hold, Some(on_timer));
        }
    }

    /// After the view of `id` is shown: the picture goes when it draws,
    /// and a new one is taken a moment later. The one taken when the tab
    /// is left is often lost: the view is hidden before the engine
    /// finishes it.
    pub(super) fn look_wait(&self, id: u64) {
        SAVED_AGAIN.with(|s| s.set(false));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_LOOK_SAVE, SAVE_AFTER_MS, Some(on_save_timer));
        }
        if shown_for() != Some(id) {
            return;
        }
        match self.tabs.get(id).map(|t| &t.live) {
            Some(Live::Ready(web)) => web.after_frame(id),
            // `look_new_view` asks when the view is made.
            Some(Live::Asleep | Live::Creating) => {}
            None => hide(),
        }
    }

    /// The view of `id` was just made: a picture up for it goes back over
    /// the new view, until the page draws.
    pub(super) fn look_new_view(&self, id: u64) {
        if shown_for() != Some(id) || launch_up() {
            return;
        }
        self.look_raise();
        if let Some(Live::Ready(web)) = self.tabs.get(id).map(|t| &t.live) {
            web.after_frame(id);
        }
    }

    /// The tab `id` is left: its picture is taken now, as the person last
    /// saw it. A picture from the first seconds on screen is wrong after a
    /// scroll, and the page then moves when it replaces the picture. The
    /// view stays visible until the engine has the picture
    /// (`Event::Captured`): a hidden view gives an empty one.
    ///
    /// It stays over the new page until that page has drawn
    /// (`cover_incoming`), as Chrome keeps the old tab until the new one has
    /// a frame. A view hidden a moment ago showed, for its first two frames
    /// on screen, a frame of another page of the same site: going quickly
    /// from a dark page to a Notion page, a third Notion page, never
    /// selected, flashed for 33 ms (seen in a recording).
    pub(super) fn leave_view(&mut self, id: u64) {
        let drawn = matches!(self.tabs.get(id).map(|t| &t.live), Some(Live::Ready(web)) if web.drawn && web.presented);
        // A view that did not draw yet would put an empty page over the picture.
        // `presented` too: left 45 ms after it came back, a view had no frame
        // yet, and held on top it showed the empty ground over the new page
        // for up to 200 ms (recorded while switching fast).
        if !drawn || !self.capture_thumb(id, true) {
            crate::diag::trace(|| format!("no hold tab={id} drawn={drawn}"));
            return;
        }
        // Under the new page, which may be an older view: Windows draws the
        // views in the order the engine made them.
        let known: Vec<isize> = self
            .tabs
            .all()
            .filter_map(|t| match &t.live {
                Live::Ready(web) => web.window,
                _ => None,
            })
            .collect();
        let parent = self.hwnd;
        if let Some(Live::Ready(web)) = self.tabs.get_mut(id).map(|t| &mut t.live) {
            web.held = true;
            if web.window.is_none()
                && let Some(at) = web.shown_at()
            {
                web.window = crate::web::view_window(parent, at, &known);
            }
            web.bring_to_front();
            let known = web.window.is_some();
            crate::diag::trace(|| format!("hold tab={id} window={known}"));
        }
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_LOOK_HELD, HELD_MS, Some(on_held_timer));
        }
    }

    /// Before the tab `id` is shown: a view held there a moment ago is the
    /// page on screen now, not a view left.
    pub(super) fn unhold(&mut self, id: u64) {
        if let Some(Live::Ready(web)) = self.tabs.get_mut(id).map(|t| &mut t.live) {
            web.held = false;
        }
        CAPTURED.with(|c| c.borrow_mut().retain(|&t| t != id));
    }

    /// After the tab `id` is shown: the views held over it stay there until
    /// its page has drawn (`Event::Drawn`), and at the latest `HELD_MS`.
    pub(super) fn cover_incoming(&mut self, id: u64) {
        let shown = matches!(self.tabs.get(id).map(|t| &t.live), Some(Live::Ready(web)) if web.is_shown());
        let held: Vec<u64> =
            self.tabs.all().filter(|t| matches!(&t.live, Live::Ready(web) if web.held)).map(|t| t.id).collect();
        if !shown || held.is_empty() {
            INCOMING.with(|i| i.set(None));
            return;
        }
        INCOMING.with(|i| i.set(Some(id)));
        INCOMING_AT.with(|i| i.set(Some(std::time::Instant::now())));
        // Showing the new view does not raise it, but the held ones go over
        // it again in case it did; the picture and the corners stay on top.
        for tab in &held {
            if let Some(Live::Ready(web)) = self.tabs.get(*tab).map(|t| &t.live) {
                web.bring_to_front();
            }
        }
        self.look_raise();
        self.place_corners();
        if let Some(Live::Ready(web)) = self.tabs.get(id).map(|t| &t.live) {
            web.after_frame(id);
        }
    }

    /// `Event::Drawn` of the page just shown: its frame is on screen a moment later.
    fn incoming_drawn(&self, id: u64) {
        if INCOMING.with(|i| i.get()) != Some(id) {
            return;
        }
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_INCOMING, AFTER_INCOMING_MS, Some(on_incoming_timer));
        }
    }

    /// The new page is on screen: the held views go under it, and those whose
    /// picture already came go.
    fn incoming_on_screen(&mut self) {
        let Some(id) = INCOMING.with(|i| i.take()) else { return };
        if let Some(at) = INCOMING_AT.with(|i| i.take()) {
            crate::diag::trace(|| format!("held views under tab={id} after {} ms", at.elapsed().as_millis()));
        }
        for tab in self.tabs.all() {
            if let Live::Ready(web) = &tab.live
                && web.held
            {
                web.send_to_back();
            }
        }
        for id in CAPTURED.with(|c| std::mem::take(&mut *c.borrow_mut())) {
            self.release_views(Some(id));
        }
    }

    /// `Event::Captured`: a view held for its picture can go, once the new
    /// page has drawn.
    pub(super) fn view_captured(&mut self, id: u64) {
        if INCOMING.with(|i| i.get()).is_some() {
            CAPTURED.with(|c| c.borrow_mut().push(id));
            return;
        }
        self.release_views(Some(id));
    }

    /// Lets the held views go (all of them for `None`), and hides the ones
    /// out of sight.
    fn release_views(&mut self, id: Option<u64>) {
        let mut released = false;
        for tab in self.tabs.all_mut() {
            if id.is_some_and(|id| id != tab.id) {
                continue;
            }
            if let Live::Ready(web) = &mut tab.live
                && web.held
            {
                web.held = false;
                released = true;
            }
        }
        if released {
            self.show_active();
        }
    }

    /// `Event::Drawn`: the page ran its frames; a capture tells whether
    /// they are on screen.
    pub(super) fn look_drawn(&mut self, id: u64) {
        if let Some(Live::Ready(web)) = self.tabs.get_mut(id).map(|t| &mut t.live)
            && web.shown_at().is_some()
        {
            web.presented = true;
        }
        self.incoming_drawn(id);
        if shown_for() == Some(id) {
            self.prove_look(id);
        }
    }

    /// Captures the view under the picture; `Event::LookProof` tells what
    /// it showed. `look::HOLD` still takes the picture down if no capture
    /// ever shows the page.
    pub(super) fn prove_look(&self, id: u64) {
        let started = match self.tabs.get(id).map(|t| &t.live) {
            Some(Live::Ready(web)) => web.capture_proof(id),
            _ => false,
        };
        if !started {
            self.look_proof(id, false);
        }
    }

    /// `Event::LookProof`: the picture goes, or the page is captured again.
    pub(super) fn look_proof(&self, id: u64, shown: bool) {
        if shown_for() != Some(id) {
            return;
        }
        crate::diag::trace(|| format!("look tab={id} proof={shown}"));
        unsafe {
            if shown {
                SetTimer(Some(self.hwnd), TIMER_LOOK, AFTER_PROOF_MS, Some(on_timer));
            } else {
                SetTimer(Some(self.hwnd), TIMER_LOOK_PROOF, PROOF_AGAIN_MS, Some(on_proof_timer));
            }
        }
    }

    /// The picture of the page that a torn tab had, over the page that loads.
    /// The file (`--look`) is in the profile's `looks` folder; it is deleted
    /// when the picture goes. Called once the window is laid out, before it
    /// shows; it tells `arrival_look_done` in every case.
    pub(super) fn show_launch_look(&mut self) {
        let Some(name) = self.torn.look.clone() else {
            self.arrival_look_done();
            return;
        };
        self.use_look_file(&name);
        self.arrival_look_done();
    }

    /// A tab docked in this window (`dock_ui`): its picture, from the file the
    /// other window wrote, stands over its page until the page paints, as for
    /// a window that a tear opened. The file is this window's from now on: it
    /// is deleted on every path (a private tab has no picture: the file goes
    /// at once).
    pub(super) fn show_dock_look(&mut self, name: &str, private: bool) {
        if private {
            let _ = std::fs::remove_file(crate::storage::data_dir().join(look::DIR).join(name));
            return;
        }
        self.use_look_file(name);
    }

    /// Puts the picture in `name` (a file of the looks folder, already
    /// checked) over the active tab's page, and keeps the file until the
    /// picture goes. Without a place for it the file goes now.
    fn use_look_file(&mut self, name: &str) {
        let file = crate::storage::data_dir().join(look::DIR).join(name);
        // A picture that is still up goes first, with its file.
        hide();
        if self.place_launch_look(&file) {
            LAUNCH_FILE.with(|f| *f.borrow_mut() = Some(file));
            crate::diag::trace(|| "look: the picture of the torn tab is up".to_string());
        } else {
            let _ = std::fs::remove_file(&file);
            crate::diag::trace(|| "look: the picture of the torn tab was not used".to_string());
        }
    }

    /// Shows the picture in `file` over the page area. The area is the
    /// active tab's pane; a window that waits for its tab (a tear) has none
    /// yet, and the picture stands over the whole page area, with no tab
    /// (`adopt_launch_look` gives it one).
    fn place_launch_look(&self, file: &std::path::Path) -> bool {
        let (id, pane) = match self.tabs.active {
            Some(id) => {
                let panes = self.shown_panes();
                let [(pane_id, pane)] = panes.as_slice() else { return false };
                if *pane_id != id {
                    return false;
                }
                (Some(id), *pane)
            }
            None if self.torn.expects_tab() => (None, self.layout.content.win()),
            None => return false,
        };
        // A window that a tab docks in can have a page of another size than
        // the one the picture was made at: the picture fills the pane's width.
        let width = (pane.right - pane.left).max(0) as u32;
        let Some(px) = read_capped(file).and_then(|bytes| image::decode_to_width(&bytes, width)) else {
            return false;
        };
        let Some(hwnd) = window(self.hwnd) else { return false };
        let height = (px.height as i32).min(pane.bottom - pane.top);
        PICTURE.with(|p| *p.borrow_mut() = Some(px));
        TAB.with(|t| *t.borrow_mut() = id);
        show_painted(hwnd, pane.left, pane.top, width as i32, height);
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_LOOK, LAUNCH_HOLD_MS, Some(on_timer));
        }
        true
    }

    /// The tab of a torn window came: the picture that stood over the empty
    /// page area is now its tab's, and goes after the page's first frame.
    pub(super) fn adopt_launch_look(&self, id: u64) {
        if launch_up() && shown_for().is_none() {
            TAB.with(|t| *t.borrow_mut() = Some(id));
        }
    }

    /// A page loaded: when it is the torn tab's, the picture goes after the
    /// page's first frame.
    pub(super) fn launch_look_navigated(&self, id: u64) {
        if !launch_up() || shown_for() != Some(id) {
            return;
        }
        if let Some(Live::Ready(web)) = self.tabs.get(id).map(|t| &t.live) {
            web.after_frame(id);
        }
    }

    /// A new view stands over its siblings: the picture goes back on top of
    /// it (and the round corners over the picture).
    pub(super) fn launch_look_raise(&mut self) {
        if !launch_up() {
            return;
        }
        if let Some(hwnd) = WINDOW.with(|w| *w.borrow()) {
            unsafe {
                let _ = SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        self.place_corners();
    }

    /// The picture that is up goes back over the views. A view that wakes
    /// from a park can come over it, and then its first frame (a frame of
    /// another page, seen in a recording) showed for one refresh.
    pub(super) fn look_raise(&self) {
        if shown_for().is_none() {
            return;
        }
        if let Some(hwnd) = WINDOW.with(|w| *w.borrow()) {
            unsafe {
                let _ = SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    /// The window ends: the file of a picture that is still up goes.
    pub(super) fn drop_launch_look_file(&self) {
        delete_launch_file();
    }

    /// The tab was left, closed or moved: its picture goes at once.
    pub(super) fn drop_look(&self) {
        // The picture of a torn tab is for the page that has not drawn yet:
        // a layout (the window is sized) does not take it down, but it does
        // when the page it covers is not the one on screen (its tab closed).
        let strayed = launch_up() && shown_for() != self.tabs.active;
        if shown_for().is_some() && (!launch_up() || strayed) {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_LOOK);
            }
            hide();
        }
    }
}
