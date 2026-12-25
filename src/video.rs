//! Native Windows Media Foundation video player (`IMFMediaEngine`).
//!
//! Renders hardware-decoded video directly into a Win32 child `HWND` inside
//! Nea's window with ~20–45 MB total RAM and zero Chromium/WebView2 processes.

use std::sync::Once;

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::{
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH},
        },
        Media::MediaFoundation::{
            CLSID_MFMediaEngineClassFactory, IMFMediaEngine, IMFMediaEngineClassFactory, IMFMediaEngineNotify,
            IMFMediaEngineNotify_Impl, MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_PLAYBACK_HWND,
            MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION, MFCreateAttributes, MFSTARTUP_LITE, MFStartup,
        },
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            LibraryLoader::GetModuleHandleW,
        },
        UI::WindowsAndMessaging::{
            CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOP, IDC_ARROW, LoadCursorW,
            PostMessageW, RegisterClassW, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
            ShowWindow, WM_APP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN,
            WS_CLIPSIBLINGS, WS_VISIBLE,
        },
    },
    core::{BSTR, Result, implement, w},
};

/// Posted to the main window when `IMFMediaEngine` fires a playback event.
/// `wparam` = `MF_MEDIA_ENGINE_EVENT` code, `lparam` = tab id.
pub const WM_APP_VIDEO_EVENT: u32 = WM_APP + 40;
/// Posted when the user clicks the video surface (toggle play/pause).
pub const WM_APP_VIDEO_CLICK: u32 = WM_APP + 41;
/// Posted when the user double-clicks the video surface (toggle fullscreen).
pub const WM_APP_VIDEO_DBLCLICK: u32 = WM_APP + 42;
/// Posted by a background thread when YouTube stream resolution finishes.
pub const WM_APP_VIDEO_RESOLVED: u32 = WM_APP + 43;
/// Posted by a background thread when YouTube search finishes.
pub const WM_APP_VIDEO_SEARCHED: u32 = WM_APP + 44;

const VIDEO_CLASS: windows::core::PCWSTR = w!("NeaNativeVideo");

static MF_INIT: Once = Once::new();
static CLASS_INIT: Once = Once::new();

fn ensure_mf() {
    MF_INIT.call_once(|| unsafe {
        let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
    });
}

fn ensure_class() {
    CLASS_INIT.call_once(|| unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(video_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: VIDEO_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
}

unsafe extern "system" fn video_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => unsafe {
            if let Ok(parent) = windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) {
                let _ = PostMessageW(Some(parent), WM_APP_VIDEO_CLICK, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        },
        WM_LBUTTONDBLCLK => unsafe {
            if let Ok(parent) = windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) {
                let _ = PostMessageW(Some(parent), WM_APP_VIDEO_DBLCLICK, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[implement(IMFMediaEngineNotify)]
struct MediaNotify {
    parent: isize,
    tab_id: u64,
}

impl IMFMediaEngineNotify_Impl for MediaNotify_Impl {
    fn EventNotify(&self, event: u32, _param1: usize, _param2: u32) -> Result<()> {
        unsafe {
            let parent = HWND(self.parent as *mut _);
            let _ = PostMessageW(Some(parent), WM_APP_VIDEO_EVENT, WPARAM(event as usize), LPARAM(self.tab_id as isize));
        }
        Ok(())
    }
}

/// An active Windows Media Foundation video player hosted in a child `HWND`.
pub struct NativePlayer {
    hwnd: HWND,
    engine: IMFMediaEngine,
    shown: bool,
}

impl NativePlayer {
    pub fn new(parent: HWND, tab_id: u64, bounds: RECT) -> Result<Self> {
        ensure_mf();
        ensure_class();

        let width = (bounds.right - bounds.left).max(1);
        let height = (bounds.bottom - bounds.top).max(1);

        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).unwrap_or_default();
            CreateWindowExW(
                Default::default(),
                VIDEO_CLASS,
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                bounds.left,
                bounds.top,
                width,
                height,
                Some(parent),
                None,
                Some(hinstance.into()),
                None,
            )?
        };

        let engine: IMFMediaEngine = unsafe {
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let attrs = attrs.ok_or_else(|| windows::core::Error::from_thread())?;

            let notify: IMFMediaEngineNotify = MediaNotify { parent: parent.0 as isize, tab_id }.into();
            attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attrs.SetUINT64(&MF_MEDIA_ENGINE_PLAYBACK_HWND, hwnd.0 as usize as u64)?;
            attrs.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;

            factory.CreateInstance(0, &attrs)?
        };

        Ok(Self { hwnd, engine, shown: true })
    }

    pub fn set_source(&self, url: &str) -> Result<()> {
        unsafe {
            let bstr = BSTR::from(url);
            self.engine.SetSource(&bstr)?;
            self.engine.Load()?;
        }
        Ok(())
    }

    pub fn play(&self) {
        unsafe {
            let _ = self.engine.Play();
        }
    }

    pub fn pause(&self) {
        unsafe {
            let _ = self.engine.Pause();
        }
    }

    pub fn is_paused(&self) -> bool {
        unsafe { self.engine.IsPaused().as_bool() }
    }

    pub fn toggle_play(&self) {
        if self.is_paused() {
            self.play();
        } else {
            self.pause();
        }
    }

    pub fn current_time(&self) -> f64 {
        let t = unsafe { self.engine.GetCurrentTime() };
        if t.is_finite() && t >= 0.0 { t } else { 0.0 }
    }

    pub fn duration(&self) -> f64 {
        let d = unsafe { self.engine.GetDuration() };
        if d.is_finite() && d > 0.0 { d } else { 0.0 }
    }

    pub fn seek(&self, secs: f64) {
        let dur = self.duration();
        let target = if dur > 0.0 { secs.clamp(0.0, dur) } else { secs.max(0.0) };
        unsafe {
            let _ = self.engine.SetCurrentTime(target);
        }
    }

    pub fn volume(&self) -> f64 {
        let v = unsafe { self.engine.GetVolume() };
        if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 }
    }

    pub fn set_volume(&self, v: f64) {
        unsafe {
            let _ = self.engine.SetVolume(v.clamp(0.0, 1.0));
        }
    }

    pub fn is_muted(&self) -> bool {
        unsafe { self.engine.GetMuted().as_bool() }
    }

    pub fn toggle_mute(&self) {
        unsafe {
            let _ = self.engine.SetMuted(!self.is_muted());
        }
    }

    pub fn show(&mut self, bounds: RECT) {
        let width = (bounds.right - bounds.left).max(1);
        let height = (bounds.bottom - bounds.top).max(1);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                bounds.left,
                bounds.top,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
            if !self.shown {
                let _ = ShowWindow(self.hwnd, SW_SHOWNA);
                self.shown = true;
            }
        }
    }

    pub fn hide(&mut self) {
        if self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.shown = false;
        }
    }
}

impl Drop for NativePlayer {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
