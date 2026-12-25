//! What makes a Chrome extension work on the engine's windows and tabs
//! (`extension_shim.js`). Every tab of the engine is a window of its own,
//! of type "popup", and the engine keeps no tab groups: Claude in Chrome
//! stopped at "Failed to create fallback window for session group".
//!
//! Only folders Nea owns (store installs) are changed; a developer's folder
//! is loaded as it is. The service worker becomes `nea-sw.js`, which loads
//! the shim and then the extension's own worker; the extension's pages load
//! the shim first. Applying it again changes nothing.

use std::{fs, path::Path, sync::OnceLock};

use serde_json::Value;
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};

pub const SHIM_FILE: &str = "nea-shim.js";
pub const WORKER_FILE: &str = "nea-sw.js";
/// Opened for a click on the button of an extension with no pop-up.
pub const ACTION_PAGE: &str = "nea-action.html";
const ACTION_SCRIPT: &str = "nea-action.js";
const SHIM: &str = include_str!("extension_shim.js");
const ACTION: &str = include_str!("extension_action.js");
const TAG: &str = "<script src=\"/nea-shim.js\"></script>";
/// In the shim, replaced by `token()`.
const TOKEN_SLOT: &str = "__NEA_TOKEN__";
/// A message is late after this: one from a page that slept meanwhile
/// must not take the screen.
const SHOW_WITHIN_MS: u64 = 3000;

/// What `token` is when Windows gives no random bytes. The shim signs with
/// it, so that the extension keeps working, but `parse` refuses every
/// message that carries it: Nea never trusts a key that anybody can know.
const NO_TOKEN: &str = "no-random-key";

/// A secret of this run of Nea, written into the shim: the key that signs
/// its messages. 128 bits from the system generator (CNG, the one that
/// `crx.rs` uses for its hashes). Pages cannot read the shim (it is not a
/// web-accessible file of the extension).
///
/// If the generator fails (it does not, in practice), the answer is
/// `NO_TOKEN`: no message of the shim is accepted, so the extension cannot
/// show a tab or open a side panel through Nea, and everything else of it
/// works. It is never a guessable key.
pub fn token() -> &'static str {
    static TOKEN: OnceLock<String> = OnceLock::new();
    TOKEN.get_or_init(|| token_text(random_bytes()))
}

fn random_bytes() -> Option<[u8; 16]> {
    let mut bytes = [0u8; 16];
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_ok().then_some(bytes)
}

fn token_text(bytes: Option<[u8; 16]>) -> String {
    bytes.map_or_else(|| NO_TOKEN.to_string(), |bytes| hex(&bytes))
}

/// What the shim tells Nea through a page (`chrome.webview.postMessage`).
#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    /// The page that sent it is the engine's tab with this id.
    Tab(i64),
    /// Show the engine's tab with this id: the extension acts on it, and a
    /// tab out of sight draws nothing.
    Show(i64),
    /// The extension opens its side panel (this address, a page of the
    /// extension) for the page that sent it: Nea shows the two side by side.
    Panel(String),
}

/// HMAC-SHA-256 (RFC 2104) of `message` with `key`.
pub fn hmac(key: &[u8], message: &[u8]) -> Option<[u8; 32]> {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&crate::crx::sha256(&[key])?);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner_pad: Vec<u8> = block.iter().map(|b| b ^ 0x36).collect();
    let outer_pad: Vec<u8> = block.iter().map(|b| b ^ 0x5c).collect();
    let inner = crate::crx::sha256(&[&inner_pad, message])?;
    crate::crx::sha256(&[&outer_pad, &inner])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A message of the shim: `{"nea": <HMAC of body>, "body": "<json>"}`.
/// The page it goes through sees it but cannot make or change one: it has
/// no key. Read with the secret `token` at `now_ms` (since 1970, as the
/// page's clock); an old one is not taken.
pub fn parse(json: &str, token: &str, now_ms: u64) -> Option<Message> {
    if token == NO_TOKEN {
        return None;
    }
    let value: Value = serde_json::from_str(json).ok()?;
    let mac = value.get("nea")?.as_str()?;
    let body = value.get("body")?.as_str()?;
    if hex(&hmac(token.as_bytes(), body.as_bytes())?) != mac {
        return None;
    }
    let body: Value = serde_json::from_str(body).ok()?;
    let at = body.get("at")?.as_u64()?;
    if now_ms.abs_diff(at) > SHOW_WITHIN_MS {
        return None;
    }
    if let Some(tab) = body.get("tab").and_then(Value::as_i64) {
        return Some(Message::Tab(tab));
    }
    if let Some(url) = body.get("panel").and_then(Value::as_str) {
        // Only a page of an extension goes beside a site this way.
        return url.starts_with("chrome-extension://").then(|| Message::Panel(url.to_string()));
    }
    Some(Message::Show(body.get("show")?.as_i64()?))
}

/// The worker that loads the shim, then the extension's `original` worker.
pub fn worker_source(original: &str, module: bool) -> String {
    let original = format!("/{}", original.trim_start_matches(['/', '.']).trim_start_matches('/'));
    if module {
        format!("import '/{SHIM_FILE}';\nimport '{original}';\n")
    } else {
        format!("importScripts('/{SHIM_FILE}', '{original}');\n")
    }
}

/// The manifest with its worker replaced, and the original worker; `None`
/// when it has no worker or is already changed.
pub fn with_worker(manifest: &str) -> Result<Option<(String, String, bool)>, String> {
    let mut value: Value = serde_json::from_str(manifest).map_err(|e| format!("manifest.json is not valid: {e}"))?;
    let Some(background) = value.get_mut("background").and_then(Value::as_object_mut) else { return Ok(None) };
    let Some(original) = background.get("service_worker").and_then(Value::as_str).map(str::to_string) else {
        return Ok(None);
    };
    if original == WORKER_FILE {
        return Ok(None);
    }
    let module = background.get("type").and_then(Value::as_str) == Some("module");
    background.insert("service_worker".into(), Value::String(WORKER_FILE.into()));
    let text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
    Ok(Some((text, original, module)))
}

/// A page with the shim as its first script.
pub fn with_tag(html: &str) -> Option<String> {
    if html.contains(TAG) {
        return None;
    }
    let lower = html.to_ascii_lowercase();
    let at = lower.find("<head").and_then(|start| lower[start..].find('>').map(|end| start + end + 1)).unwrap_or(0);
    Some(format!("{}{TAG}{}", &html[..at], &html[at..]))
}

/// Puts the shim in an extension folder. The shim file is written each
/// time, so a new Nea brings its new shim.
pub fn apply(folder: &Path) -> Result<(), String> {
    let write = |name: &str, text: &str| -> Result<(), String> {
        let path = folder.join(name);
        if fs::read_to_string(&path).ok().as_deref() == Some(text) {
            return Ok(());
        }
        fs::write(&path, text).map_err(|e| format!("cannot write {name}: {e}"))
    };
    let manifest_path = folder.join("manifest.json");
    let manifest = fs::read_to_string(&manifest_path).map_err(|e| format!("cannot read manifest.json: {e}"))?;
    write(SHIM_FILE, &SHIM.replace(TOKEN_SLOT, token()))?;
    write(ACTION_SCRIPT, ACTION)?;
    write(ACTION_PAGE, "<!doctype html><meta charset=utf-8><script src=\"/nea-action.js\"></script>")?;
    if let Some((text, original, module)) = with_worker(&manifest)? {
        write(WORKER_FILE, &worker_source(&original, module))?;
        write("manifest.json", &text)?;
    }
    let Ok(entries) = fs::read_dir(folder) else { return Ok(()) };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("html"))
            && !path.ends_with(ACTION_PAGE)
            && let Some(html) = fs::read_to_string(&path).ok().and_then(|html| with_tag(&html))
        {
            let _ = fs::write(&path, html);
        }
    }
    Ok(())
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/extension_shim.rs"]
#[rustfmt::skip]
mod tests;
