//! The round corners of the page card. The page is a view of the engine:
//! its own child window, and nothing that Nea draws can go over it. Thus
//! each corner of a page on screen gets a small layered child window over
//! the view (per-pixel alpha, `UpdateLayeredWindow`): the window's ground
//! outside a quarter circle, the card's 1 px ring along it, clear inside
//! it, smoothed at the edges. Clicks
//! go through it (`WS_EX_TRANSPARENT`). Four for each page on screen: eight
//! in split view.

use std::cell::Cell;

use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
        Graphics::Gdi::{
            AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
            CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

use crate::design::Rgb;

/// Which corner of a rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];

    /// Where the square of a corner of `radius` goes on `rect`.
    pub fn square(self, rect: RECT, radius: i32) -> RECT {
        let (left, top) = match self {
            Corner::TopLeft => (rect.left, rect.top),
            Corner::TopRight => (rect.right - radius, rect.top),
            Corner::BottomLeft => (rect.left, rect.bottom - radius),
            Corner::BottomRight => (rect.right - radius, rect.bottom - radius),
        };
        RECT { left, top, right: left + radius, bottom: top + radius }
    }
}

/// How much of pixel (x, y) is the ring (the first pixel outside the
/// curve) and how much is past it, 0 to 1 each.
pub fn coverage(corner: Corner, radius: i32, x: i32, y: i32) -> (f32, f32) {
    let r = radius as f32;
    let (cx, cy) = match corner {
        Corner::TopLeft => (r, r),
        Corner::TopRight => (0.0, r),
        Corner::BottomLeft => (r, 0.0),
        Corner::BottomRight => (0.0, 0.0),
    };
    let (mut ring, mut past) = (0, 0);
    for sy in 0..4 {
        for sx in 0..4 {
            let px = x as f32 + (sx as f32 + 0.5) / 4.0;
            let py = y as f32 + (sy as f32 + 0.5) / 4.0;
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            if d > r + 1.0 {
                past += 1;
            } else if d > r {
                ring += 1;
            }
        }
    }
    (ring as f32 / 16.0, past as f32 / 16.0)
}

/// The premultiplied BGRA pixels of one corner: `ring` along the curve,
/// `color` past it.
pub fn pixels(corner: Corner, radius: i32, color: Rgb, ring: Rgb) -> Vec<u32> {
    let mut data = Vec::with_capacity((radius * radius).max(0) as usize);
    for y in 0..radius {
        for x in 0..radius {
            let (on, past) = coverage(corner, radius, x, y);
            let pre = |r: u8, c: u8| (r as f32 * on + c as f32 * past).round() as u32;
            let alpha = ((on + past) * 255.0).round() as u32;
            data.push(alpha << 24 | pre(ring.0, color.0) << 16 | pre(ring.1, color.1) << 8 | pre(ring.2, color.2));
        }
    }
    data
}

/// What a corner window shows: its radius, the ground and the ring.
type Drawn = (i32, Rgb, Rgb);

/// The corner windows of one top-level window.
#[derive(Default)]
pub struct Corners {
    /// Each window, its corner, and what it shows now: radius, ground and ring.
    windows: Vec<(HWND, Corner, Option<Drawn>)>,
}

impl Corners {
    /// Puts four corners on each of `pages` (client coordinates of
    /// `parent`), over the views, each with its own radius (in
    /// `Corner::ALL`'s order); hides the rest. A radius of 0 shows none.
    pub fn place(&mut self, parent: HWND, pages: &[(RECT, [i32; 4])], color: Rgb, ring: Rgb) {
        let wanted = pages.len() * 4;
        while self.windows.len() < wanted {
            let corner = Corner::ALL[self.windows.len() % 4];
            let Some(hwnd) = make(parent) else { return };
            self.windows.push((hwnd, corner, None));
        }
        for (i, (hwnd, corner, drawn)) in self.windows.iter_mut().enumerate() {
            let radius = if i < wanted { pages[i / 4].1[i % 4] } else { 0 };
            unsafe {
                if radius <= 0 {
                    let _ = ShowWindow(*hwnd, SW_HIDE);
                    continue;
                }
                if *drawn != Some((radius, color, ring)) {
                    draw(*hwnd, *corner, radius, color, ring);
                    *drawn = Some((radius, color, ring));
                }
                let r = corner.square(pages[i / 4].0, radius);
                let _ =
                    SetWindowPos(*hwnd, Some(HWND_TOP), r.left, r.top, radius, radius, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
    }
}

unsafe extern "system" fn corner_proc(
    hwnd: HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    if msg == WM_NCHITTEST {
        return windows::Win32::Foundation::LRESULT(HTTRANSPARENT as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn register() {
    thread_local! {
        static DONE: Cell<bool> = const { Cell::new(false) };
    }
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW {
            lpfnWndProc: Some(corner_proc),
            hInstance: instance.into(),
            lpszClassName: w!("NeaCorner"),
            ..Default::default()
        };
        RegisterClassW(&class);
    }
}

fn make(parent: HWND) -> Option<HWND> {
    register();
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            w!("NeaCorner"),
            w!(""),
            WS_CHILD | WS_DISABLED,
            0,
            0,
            1,
            1,
            Some(parent),
            None,
            Some(instance.into()),
            None,
        )
        .ok()
    }
}

fn draw(hwnd: HWND, corner: Corner, radius: i32, color: Rgb, ring: Rgb) {
    let data = pixels(corner, radius, color, ring);
    unsafe {
        let dc = CreateCompatibleDC(None);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: radius,
                biHeight: -radius,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return;
        };
        std::ptr::copy_nonoverlapping(data.as_ptr(), bits as *mut u32, data.len());
        let old = SelectObject(dc, bitmap.into());
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let size = SIZE { cx: radius, cy: radius };
        let zero = POINT::default();
        let _ = UpdateLayeredWindow(
            hwnd,
            None,
            None,
            Some(&size),
            Some(dc),
            Some(&zero),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/corners.rs"]
#[rustfmt::skip]
mod tests;
