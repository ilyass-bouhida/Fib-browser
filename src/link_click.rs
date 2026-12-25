//! A link opened with the middle button, or with Ctrl and the left button,
//! opens in a tab behind the current one, as in Chrome (Ctrl+Shift: in
//! front). The engine's new-window request does not say which button or
//! keys opened it, and at that time the button is already up.
//!
//! A small script in the top document tells the app when such a press
//! starts on a link. The press comes before the new-window request (that
//! comes at the release), so the app keeps the time of the press beside
//! the view and reads it when the request comes. A page can post the
//! message itself: the most it gets is that its next window opens behind.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2,
    WebMessageReceivedEventHandler, take_pwstr,
};
use windows::core::{HSTRING, PWSTR, Result};

pub const SCRIPT: &str = r#"(() => {
  if (window.top !== window || !window.chrome || !chrome.webview) return;
  addEventListener('mousedown', (event) => {
    const middle = event.button === 1;
    const modified = event.button === 0 && (event.ctrlKey || event.metaKey) && !event.shiftKey;
    if (!middle && !modified) return;
    const link = event.composedPath().find((el) => el instanceof Element && el.matches('a[href], area[href]'));
    if (link) chrome.webview.postMessage({ nea: 'open-behind' });
  }, true);
})();"#;

/// After the press, the request must come in this time to open behind. A
/// long press on the middle button stays in it; a later window that the
/// page opens by itself does not.
pub const WAIT: Duration = Duration::from_secs(3);

/// True for the script's message.
pub fn parse(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|value| value.get("nea")?.as_str().map(|kind| kind == "open-behind"))
        .unwrap_or(false)
}

/// Whether a new-window request that comes `now` opens behind. The press
/// counts only one time.
pub fn take(pressed: &Cell<Option<Instant>>, now: Instant) -> bool {
    pressed.take().is_some_and(|at| now.saturating_duration_since(at) <= WAIT)
}

/// Starts the script in the view and keeps the time of the last press.
pub fn watch(webview: &ICoreWebView2, pressed: Rc<Cell<Option<Instant>>>) -> Result<()> {
    let mut token = 0i64;
    unsafe {
        webview.AddScriptToExecuteOnDocumentCreated(
            &HSTRING::from(SCRIPT),
            &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
        )?;
        webview.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut json = PWSTR::null();
                if args.WebMessageAsJson(&mut json).is_err() {
                    return Ok(());
                }
                if parse(&take_pwstr(json)) {
                    pressed.set(Some(Instant::now()));
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/link_click.rs"]
#[rustfmt::skip]
mod tests;
