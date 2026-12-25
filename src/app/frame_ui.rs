//! The window without a title bar. Windows is told the client area reaches
//! the top edge (`WM_NCCALCSIZE`) and what each point is (`WM_NCHITTEST`):
//! the strip's empty space is the caption, the top edge resizes, and the
//! maximize button answers `HTMAXBUTTON` so Windows 11 offers its Snap
//! Layouts there. Minimize and close are plain client buttons; maximize is
//! non-client, so its hover and press arrive as `WM_NC*` messages.
//!
//! The left, right and bottom frames stay Windows' own (invisible resize
//! borders, shadow, rounded corners): only the top one is taken.

use std::cell::RefCell;

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::{
            Dwm::DwmExtendFrameIntoClientArea,
            Gdi::{InvalidateRect, ScreenToClient},
        },
        UI::{
            Controls::MARGINS,
            HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
            Input::KeyboardAndMouse::{
                ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
            },
            WindowsAndMessaging::*,
        },
    },
    core::PCWSTR,
};

use super::{App, wide, with_app, x_y};
use crate::{
    frame::{self, FrameHit, WindowButton},
    menu::Menu,
    shortcuts::Command,
    tabbar::Hit,
};

/// "Tabs on the side / on top" in the window's system menu (right click
/// on the strip's empty space, Alt+Espacio). System command ids are below
/// 0xF000 with the low four bits clear.
const SC_TAB_LAYOUT: usize = 0x0110;
/// "Hide tabs / Show tabs", beside it.
const SC_SIDEBAR: usize = 0x0120;
/// "New window" in the system menu.
const SC_NEW_WINDOW: usize = 0x0130;
/// `WM_NCMOUSELEAVE` (not in the bindings' WindowsAndMessaging set).
const WM_NCMOUSELEAVE: u32 = 0x02A2;

thread_local! {
    /// Active modal guard while Windows runs its move/size loop.
    static SIZE_MOVE_MODAL: RefCell<Option<crate::diag::Modal>> = const { RefCell::new(None) };
}

/// Whether Windows runs its move/size loop for this window now: the person
/// holds the title bar or a border. Timers still run inside that loop, and
/// each call that a timer makes into the engine holds the window's thread,
/// so the window stops following the pointer for that time.
pub(super) fn in_size_move() -> bool {
    SIZE_MOVE_MODAL.with(|slot| slot.try_borrow().is_ok_and(|modal| modal.is_some()))
}

#[derive(Default)]
pub(super) struct FrameUi {
    /// A window button held down (by the mouse, until it is released).
    pub(super) pressed: Option<WindowButton>,
    /// Leaving the non-client maximize button is being watched.
    nc_tracking: bool,
    /// The window is in the background (its buttons go quieter).
    pub(super) inactive: bool,
}

/// Takes the title bar away and adds the layout entries to the system menu.
pub(super) fn install(hwnd: HWND, vertical: bool, collapsed: bool) {
    unsafe {
        // Nothing extended: the frame is only asked to keep its shadow and
        // corners, which it does with zero margins as long as the window
        // keeps its caption style.
        let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS::default());
        let menu = GetSystemMenu(hwnd, false);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, SC_NEW_WINDOW, &wide("New window"));
        let _ = AppendMenuW(menu, MF_STRING, SC_TAB_LAYOUT, &wide(layout_label(vertical)));
        let _ = AppendMenuW(menu, MF_STRING, SC_SIDEBAR, &wide(sidebar_label(collapsed)));
        // The new frame takes effect with the next WM_NCCALCSIZE.
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

pub(super) fn layout_label(vertical: bool) -> &'static str {
    if vertical { "Tabs on top" } else { "Tabs on the side" }
}

pub(super) fn sidebar_label(collapsed: bool) -> &'static str {
    if collapsed { "Show tabs" } else { "Hide tabs" }
}

pub(super) fn compact_label(compact: bool) -> &'static str {
    if compact { "Show tab titles" } else { "Show icons only" }
}

/// The frame Windows puts around a maximized window, off the monitor.
fn frame_thickness(hwnd: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

/// Maximized with its frame: a maximized window in full screen has no frame
/// off the screen to make up for (refer to `fullscreen_ui`).
fn is_maximized(hwnd: HWND) -> bool {
    unsafe { IsZoomed(hwnd).as_bool() && GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0 }
}

fn ht(hit: FrameHit) -> u32 {
    match hit {
        FrameHit::Client | FrameHit::Minimize | FrameHit::Close => HTCLIENT,
        FrameHit::Caption => HTCAPTION,
        FrameHit::Top => HTTOP,
        FrameHit::TopLeft => HTTOPLEFT,
        FrameHit::TopRight => HTTOPRIGHT,
        FrameHit::Maximize => HTMAXBUTTON,
    }
}

/// The frame's messages; `None` lets the window proc go on with the rest.
pub(super) fn window_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let default = || unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    match msg {
        WM_NCCALCSIZE if wparam.0 != 0 => {
            // Posted by another program, lParam can point anywhere: then
            // not even the default handling reads it.
            let Some(params) = (unsafe { crate::msg_param::write::<NCCALCSIZE_PARAMS>(lparam) }) else {
                return Some(LRESULT(0));
            };
            let top = params.rgrc[0].top;
            // Windows works out the side and bottom frames; the top goes
            // back to the window's edge (past the off-screen frame when maximized).
            let result = default();
            params.rgrc[0].top = frame::client_top(top, is_maximized(hwnd), frame_thickness(hwnd));
            Some(result)
        }
        WM_NCHITTEST => {
            let native = default();
            if native.0 as u32 != HTCLIENT {
                return Some(native);
            }
            let (sx, sy) = x_y(lparam);
            let mut point = POINT { x: sx, y: sy };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut point);
            }
            let hit = with_app(|app| app.frame_hit(point.x, point.y)).unwrap_or(FrameHit::Client);
            Some(LRESULT(ht(hit) as isize))
        }
        WM_NCMOUSEMOVE => {
            let over = (wparam.0 as u32 == HTMAXBUTTON).then_some(WindowButton::Maximize);
            with_app(|app| app.nc_hover(over));
            if over.is_some() { Some(LRESULT(0)) } else { None }
        }
        WM_NCMOUSELEAVE => {
            with_app(|app| app.nc_leave());
            None
        }
        WM_ENTERSIZEMOVE => {
            with_app(|app| app.save_before_modal());
            SIZE_MOVE_MODAL.with(|slot| *slot.borrow_mut() = Some(crate::diag::modal()));
            None
        }
        WM_EXITSIZEMOVE => {
            SIZE_MOVE_MODAL.with(|slot| {
                slot.borrow_mut().take();
            });
            None
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wparam.0 as u32 == HTMAXBUTTON => {
            // Not passed on: Windows would draw its classic button there.
            with_app(|app| app.press_window_button(WindowButton::Maximize));
            Some(LRESULT(0))
        }
        WM_NCLBUTTONDOWN => {
            let hit = wparam.0 as u32;
            if hit == HTCAPTION {
                // Grabbing the window puts the field away, as a click on the strip did.
                with_app(|app| {
                    if app.mode.is_some() {
                        app.close_omnibar();
                    }
                });
            }
            // DefWindowProcW enters a synchronous move/size/sysmenu modal loop
            // here before WM_ENTERSIZEMOVE: mark it modal so the watchdog does
            // not log false hangs or stalls while the user drags the window.
            if hit == HTCAPTION || hit == HTSYSMENU || (HTLEFT..=HTBOTTOMRIGHT).contains(&hit) {
                let _modal = crate::diag::modal();
                Some(default())
            } else {
                None
            }
        }
        WM_NCLBUTTONUP if wparam.0 as u32 == HTMAXBUTTON => {
            with_app(|app| app.release_nc_button(WindowButton::Maximize));
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            let (x, y) = x_y(lparam);
            with_app(|app| app.release_window_button(x, y)).unwrap_or(false).then_some(LRESULT(0))
        }
        WM_SYSCOMMAND => {
            let sys = wparam.0 & 0xFFF0;
            if frame::is_lone_menu_key(wparam.0, lparam.0) {
                // Nea has no menu bar: the mode would eat the next key and
                // hold the engine's callbacks until a key or click ended it.
                return Some(LRESULT(0));
            }
            let command = match sys {
                SC_NEW_WINDOW => Command::NewWindow,
                SC_TAB_LAYOUT => Command::ToggleTabLayout,
                SC_SIDEBAR => Command::ToggleSidebar,
                s if s == SC_MOVE as usize
                    || s == SC_SIZE as usize
                    || s == SC_KEYMENU as usize
                    || s == SC_MOUSEMENU as usize =>
                {
                    let _modal = crate::diag::modal();
                    return Some(default());
                }
                _ => return None,
            };
            with_app(|app| app.run(command));
            Some(LRESULT(0))
        }
        _ => None,
    }
}

impl App {
    pub(super) fn set_window_active(&mut self, active: bool) {
        if self.frame.inactive == !active {
            return;
        }
        self.frame.inactive = !active;
        self.invalidate_frame();
    }

    pub(super) fn is_maximized(&self) -> bool {
        is_maximized(self.hwnd)
    }

    fn frame_hit(&self, x: i32, y: i32) -> FrameHit {
        if self.fullscreen.on() {
            return FrameHit::Client;
        }
        let (width, _) = self.client_size();
        frame::hit(&self.layout, width, x, y, self.is_maximized(), self.scale)
    }

    /// The system menu's entries follow the layout they would change.
    pub(super) fn sync_frame_menu(&self) {
        unsafe {
            let menu = GetSystemMenu(self.hwnd, false);
            let _ = ModifyMenuW(
                menu,
                SC_TAB_LAYOUT as u32,
                MF_BYCOMMAND | MF_STRING,
                SC_TAB_LAYOUT,
                &wide(layout_label(self.vertical)),
            );
            let _ = ModifyMenuW(
                menu,
                SC_SIDEBAR as u32,
                MF_BYCOMMAND | MF_STRING,
                SC_SIDEBAR,
                &wide(sidebar_label(self.collapsed)),
            );
        }
    }

    /// Tabs on top or at the side, column shown or hidden: from the
    /// shortcut, the menus or Settings, which all show the result.
    pub(super) fn set_tab_layout(&mut self, vertical: bool, collapsed: bool) {
        self.set_tab_layout_with(vertical, collapsed, self.compact);
    }

    /// The same, with the column's titles shown or not (`compact`).
    pub(super) fn set_tab_layout_with(&mut self, vertical: bool, collapsed: bool, compact: bool) {
        if (self.vertical, self.collapsed, self.compact) == (vertical, collapsed, compact) {
            return;
        }
        self.vertical = vertical;
        self.collapsed = collapsed;
        self.compact = compact;
        self.session_dirty = true;
        self.relayout();
        self.sync_frame_menu();
        crate::settings_window::set_tab_layout(vertical, collapsed, compact);
    }

    /// Right click on the column's empty space (in a row of tabs that space
    /// is the caption, and Windows opens the system menu there instead,
    /// which carries the same entries).
    pub(super) fn layout_menu(&mut self, x: i32, y: i32) {
        const TAB_LAYOUT: usize = 1;
        const SIDEBAR: usize = 2;
        const NEW_TAB: usize = 3;
        const RESTART: usize = 4;
        const NEW_SPACE: usize = 5;
        const COMPACT: usize = 6;
        const NEW_WINDOW: usize = 7;
        let mut menu = Menu::new();
        menu.item(NEW_TAB, &self.with_chord("New tab", Command::NewTab));
        menu.item(NEW_WINDOW, &self.with_chord("New window", Command::NewWindow));
        let room = self.tabs.spaces.len() < crate::spaces::MAX_SPACES;
        menu.item(NEW_SPACE, &self.with_chord("New space", Command::NewSpace)).enabled(room);
        self.append_this_space(&mut menu);
        menu.separator();
        menu.item(TAB_LAYOUT, &self.with_chord(layout_label(self.vertical), Command::ToggleTabLayout));
        menu.item(SIDEBAR, &self.with_chord(sidebar_label(self.collapsed), Command::ToggleSidebar));
        if self.vertical && !self.collapsed {
            menu.item(COMPACT, &self.with_chord(compact_label(self.compact), Command::ToggleCompactTabs));
        }
        if let Some(version) = &self.update {
            menu.separator();
            menu.item(RESTART, &super::update_ui::restart_label(version));
        }
        let chosen = self.show_menu(menu, x, y);
        match chosen {
            TAB_LAYOUT => self.run(Command::ToggleTabLayout),
            SIDEBAR => self.run(Command::ToggleSidebar),
            COMPACT => self.run(Command::ToggleCompactTabs),
            NEW_TAB => self.run(Command::NewTab),
            NEW_WINDOW => self.run(Command::NewWindow),
            NEW_SPACE => self.run(Command::NewSpace),
            RESTART => self.restart_to_update(),
            other => {
                self.this_space_choice(other);
            }
        }
    }

    fn invalidate_frame(&self) {
        for r in self.layout.frame.buttons {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), Some(&r.win()), false);
            }
        }
    }

    pub(super) fn press_window_button(&mut self, button: WindowButton) {
        self.frame.pressed = Some(button);
        if button != WindowButton::Maximize {
            unsafe {
                SetCapture(self.hwnd);
            }
        }
        self.invalidate_frame();
    }

    /// The mouse came up in the client area: a held button acts if the
    /// pointer is still on it. True when a button was held.
    fn release_window_button(&mut self, x: i32, y: i32) -> bool {
        let Some(button) = self.frame.pressed.take() else { return false };
        if button != WindowButton::Maximize {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        if self.layout.hit(x, y) == Some(Hit::Window(button)) {
            self.window_button(button);
        }
        self.invalidate_frame();
        true
    }

    fn release_nc_button(&mut self, button: WindowButton) {
        if self.frame.pressed.take() == Some(button) {
            self.window_button(button);
        }
        self.invalidate_frame();
    }

    /// Through WM_SYSCOMMAND, as the title bar's own buttons do: Windows
    /// animates them and the restore size is kept.
    fn window_button(&self, button: WindowButton) {
        let command = match button {
            WindowButton::Minimize => SC_MINIMIZE,
            WindowButton::Maximize if self.is_maximized() => SC_RESTORE,
            WindowButton::Maximize => SC_MAXIMIZE,
            WindowButton::Close => SC_CLOSE,
        };
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_SYSCOMMAND, WPARAM(command as usize), LPARAM(0));
        }
    }

    fn nc_hover(&mut self, over: Option<WindowButton>) {
        if over.is_some() && !self.frame.nc_tracking {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE | TME_NONCLIENT,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
            self.frame.nc_tracking = true;
        }
        self.set_hover(over.map(Hit::Window));
    }

    fn nc_leave(&mut self) {
        self.frame.nc_tracking = false;
        if self.frame.pressed == Some(WindowButton::Maximize) {
            self.frame.pressed = None;
        }
        if self.hover == Some(Hit::Window(WindowButton::Maximize)) {
            self.set_hover(None);
        }
    }
}

/// How long Windows animates a window to or from maximized (about 250 ms
/// measured); the field comes back after it.
const MAXIMIZE_ANIMATION_MS: u32 = 300;
const TIMER_FIELD_AFTER_MAXIMIZE: usize = 0x5b;

thread_local! {
    /// The window was maximized at its last `WM_SIZE`.
    static WAS_MAXIMIZED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The field waits out a maximize or restore animation.
    static FIELD_AWAY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

unsafe extern "system" fn on_field_after_maximize(hwnd: HWND, _: u32, id: usize, _: u32) {
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(hwnd), id);
    }
    FIELD_AWAY.with(|a| a.set(false));
    with_app(|app| app.place_omnibar());
}

/// Whether the field is out of sight for an animation of the window.
pub(super) fn field_away() -> bool {
    FIELD_AWAY.with(|a| a.get())
}

impl App {
    /// `WM_SIZE`: going to or from maximized, Windows animates the window
    /// from one rectangle to the other, and the window already has the new
    /// one. The field, a window of its own, went at once to the new place
    /// and stood alone over the desktop, out of the window still growing
    /// (seen on a laptop). It is out of sight until the animation ends.
    pub(super) fn field_follows_maximize(&mut self, kind: u32) {
        use windows::Win32::UI::WindowsAndMessaging::{SIZE_MAXIMIZED, SIZE_MINIMIZED, SetTimer};
        if kind == SIZE_MINIMIZED {
            return;
        }
        let maximized = kind == SIZE_MAXIMIZED;
        let changed = WAS_MAXIMIZED.with(|m| m.replace(maximized)) != maximized;
        if !changed || self.mode.is_none() || !crate::design::animations_enabled() {
            return;
        }
        FIELD_AWAY.with(|a| a.set(true));
        self.omnibar.move_away();
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_FIELD_AFTER_MAXIMIZE, MAXIMIZE_ANIMATION_MS, Some(on_field_after_maximize));
        }
    }
}
