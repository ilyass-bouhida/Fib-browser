//! The tab itself, floating under the pointer once it is pulled out of the
//! list, as in Chrome: its icon and its title on the live tab's ground,
//! with the window shadow. Where it lands shows on the page (the split's
//! half) or by the window it opens; the floating tab says nothing more.

use std::cell::RefCell;

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

use crate::{
    anim::specs,
    design::{Palette, dwm, size},
    fade,
    gfx::{Align, Font, RectF, Surface},
};

/// Logical size of the floating tab.
const WIDTH: f32 = 220.0;
const HEIGHT: f32 = 36.0;

/// What the floating tab shows.
#[derive(Clone)]
pub struct Look {
    pub title: String,
    pub url: String,
    pub initial: char,
    pub private: bool,
    pub palette: Palette,
    pub scale: f32,
}

thread_local! {
    static LOOK: RefCell<Option<Look>> = const { RefCell::new(None) };
    static SURFACE: RefCell<Surface> = RefCell::new(Surface::default());
}

/// Where the floating tab goes, as (x, y, width, height): for the pointer
/// at `at`, held `grip` pixels from the tab's left edge, centred on it.
pub fn placement(at: (i32, i32), grip: i32, scale: f32) -> (i32, i32, i32, i32) {
    let (w, h) = ((WIDTH * scale).round() as i32, (HEIGHT * scale).round() as i32);
    let grip = grip.clamp(0, w);
    (at.0 - grip, at.1 - h / 2, w, h)
}

#[derive(Default)]
pub struct Ghost {
    hwnd: Option<HWND>,
}

impl Ghost {
    /// Shows the floating tab (or moves it) under screen point `at`.
    pub fn show(&mut self, owner: HWND, at: POINT, grip: i32, look: Look) {
        let changed = LOOK.with(|l| {
            let mut l = l.borrow_mut();
            let changed = l.as_ref().is_none_or(|old| old.title != look.title || old.scale != look.scale);
            *l = Some(look.clone());
            changed
        });
        let hwnd = match self.hwnd {
            Some(hwnd) => hwnd,
            None => {
                let Some(hwnd) = create(owner) else { return };
                dwm::set(hwnd, dwm::DARK_MODE, look.palette.dark as u32);
                dwm::set(hwnd, dwm::BORDER_COLOR, look.palette.line.colorref().0);
                fade::fade_in(hwnd, specs::POPOVER_IN, 255, 0);
                self.hwnd = Some(hwnd);
                hwnd
            }
        };
        let (x, y, w, h) = placement((at.x, at.y), grip, look.scale);
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            if changed {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    pub fn hide(&mut self) {
        if let Some(hwnd) = self.hwnd.take() {
            fade::fade_out(hwnd, specs::POPOVER_OUT, 0, Some(destroy));
        }
    }
}

impl Ghost {
    /// Gone at once, with no fade: the torn window's proxy takes its place.
    pub fn hide_now(&mut self) {
        if let Some(hwnd) = self.hwnd.take() {
            fade::hide_now(hwnd, Some(destroy));
        }
    }
}

fn destroy(hwnd: HWND) {
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    LOOK.with(|l| *l.borrow_mut() = None);
}

fn create(owner: HWND) -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).ok()?.into();
        let class = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(ghost_proc),
            hInstance: instance,
            lpszClassName: w!("NeaTabGhost"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST,
            w!("NeaTabGhost"),
            None,
            WS_POPUP,
            0,
            0,
            10,
            10,
            Some(owner),
            None,
            Some(instance),
            None,
        )
        .ok()?;
        dwm::set(hwnd, dwm::CORNERS, dwm::ROUND);
        fade::prepare(hwnd, 255);
        Some(hwnd)
    }
}

fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    unsafe {
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rect = RECT::default();
        let _ = GetClientRect(hwnd, &mut rect);
        LOOK.with(|l| {
            let l = l.borrow();
            let Some(look) = l.as_ref() else { return };
            let (pal, s) = (&look.palette, look.scale);
            SURFACE.with(|surface| {
                surface.borrow_mut().paint(hdc, rect, |g| {
                    let ground = if look.private { pal.private_tab } else { pal.tab_active };
                    g.fill(rect.into(), ground);
                    let mark = (size::MARK * s).round();
                    let top = ((rect.bottom as f32 - mark) / 2.0).round();
                    let left = (10.0 * s).round();
                    let mark_rect = RectF::new(left, top, left + mark, top + mark);
                    let icon = if look.private { None } else { crate::favicon::for_url(&look.url) };
                    match icon {
                        Some(icon) => {
                            let px = &icon.pixels;
                            g.image(&px.data, px.width, px.height, mark_rect, 1.0);
                        }
                        None => crate::tabbar::draw_mark(g, mark_rect, look.initial, look.private, false, pal, s),
                    }
                    let text =
                        RectF::new(mark_rect.right + 8.0 * s, 0.0, rect.right as f32 - 10.0 * s, rect.bottom as f32);
                    let title = if look.title.is_empty() { "New tab" } else { &look.title };
                    g.text(title, text, Font::new(size::TEXT * s, size::REGULAR, Align::Leading), pal.ink);
                })
            });
        });
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn ghost_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../../tests/unit/app/tab_ghost.rs"]
#[rustfmt::skip]
mod tests;
