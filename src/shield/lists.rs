//! Where the rules come from: EasyList and EasyPrivacy (network rules) and
//! the EasyList Cookie List (cookie banners: element hiding and the
//! consent managers' scripts it names site by site),
//! cached under the data folder and refreshed at most once a day, with small
//! built-in lists so blocking works offline from the very first start.
//!
//! The thread wakes every hour and reads one stamp file: the time of the
//! last complete refresh, as text. A request for a list that is on disk
//! carries the `ETag` that the server gave for that copy, so a list that did
//! not change costs a 304 and no body. A refresh that failed waits 4 hours
//! before the next try, and twice as long after each further failure (up to
//! one day). Everything here runs on one background thread; the UI thread
//! only ever receives a finished engine.

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use windows::{
    Win32::Networking::WinHttp::*,
    core::{HSTRING, PCWSTR, w},
};

#[cfg(all(test, nea_tests))]
use super::cosmetic::Cosmetic;
use super::{CookieList, filters::Filters};

/// (cache file, host, path). The only traffic of our own besides the pages.
const LISTS: [(&str, &str, &str); 5] = [
    ("easylist.txt", "easylist.to", "/easylist/easylist.txt"),
    ("easyprivacy.txt", "easylist.to", "/easylist/easyprivacy.txt"),
    ("peterlowe.txt", "pgl.yoyo.org", "/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext"),
    ("ublock-filters.txt", "raw.githubusercontent.com", "/uBlockOrigin/uAssets/master/filters/filters.txt"),
    ("ublock-privacy.txt", "raw.githubusercontent.com", "/uBlockOrigin/uAssets/master/filters/privacy.txt"),
];
/// Its network rules go in too, but apart (`CookieList`): they are written
/// site by site, for consent managers whose banner CSS alone can't hide.
const COOKIE_LIST: (&str, &str, &str) = ("cookies.txt", "secure.fanboy.co.nz", "/fanboy-cookiemonster.txt");

const BUILT_IN: &str = include_str!("minimal.txt");
const BUILT_IN_COOKIES: &str = include_str!("cookies-minimal.txt");
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// How often the sleeping thread wakes to see whether a refresh is due.
const RECHECK: Duration = Duration::from_secs(60 * 60);
/// Written after a complete refresh: the seconds since 1970 of that moment,
/// as text. The file's own modification time is not used: Windows does not
/// change it when zero bytes are written over an empty file.
const STAMP: &str = "updated";
/// Written after a failed refresh: the time of the failure and the number
/// of failures in a row. Removed by the next complete refresh.
const FAILED: &str = "failed";
/// The wait after the first failure; each further one doubles it.
const RETRY_BASE: Duration = Duration::from_secs(4 * 60 * 60);
const MAX_LIST_BYTES: usize = 32 * 1024 * 1024;
/// A list that is not longer than this is not a list (`looks_like_a_list`),
/// and a copy that short is never asked for again with its `ETag`.
const MIN_LIST_BYTES: usize = 10_000;

pub fn spawn(dir: PathBuf) {
    // Parsing is flat (no recursion): a small stack is plenty.
    let _ = thread::Builder::new().name("shield".into()).stack_size(256 * 1024).spawn(move || run(&dir));
}

/// Compiles the cookie list once, when it is turned on after start.
pub fn spawn_cosmetic(dir: PathBuf) {
    let _ = thread::Builder::new().name("shield-cookies".into()).stack_size(256 * 1024).spawn(move || {
        super::deliver_cosmetic(compile_cosmetic(&dir));
    });
}

fn cosmetic_wanted() -> bool {
    super::COSMETIC_WANTED.load(std::sync::atomic::Ordering::Relaxed)
}

fn run(dir: &Path) {
    let _ = fs::create_dir_all(dir);
    super::deliver(compile(dir));
    if cosmetic_wanted() {
        super::deliver_cosmetic(compile_cosmetic(dir));
    }
    loop {
        if is_due(dir) {
            let (network, cookies) = refresh(dir);
            if network {
                super::deliver(compile(dir));
            }
            // The network lists carry the sites that get no generic hiding.
            if (cookies || network) && cosmetic_wanted() {
                super::deliver_cosmetic(compile_cosmetic(dir));
            }
        }
        thread::sleep(RECHECK);
    }
}

/// The cached cookie list plus the built-in one, and the sites the network
/// lists say generic hiding breaks (`$generichide`).
fn compile_cosmetic(dir: &Path) -> CookieList {
    let cached = fs::read_to_string(dir.join(COOKIE_LIST.0)).unwrap_or_default();
    let exceptions: String = LISTS
        .iter()
        .filter_map(|(file, _, _)| fs::read_to_string(dir.join(file)).ok())
        .map(|list| super::cosmetic::hiding_exceptions(&list))
        .collect();
    let cosmetic = CookieList::compile([cached.as_str(), BUILT_IN_COOKIES, exceptions.as_str()]);
    #[cfg(debug_assertions)]
    eprintln!("shield: {} cookie rules, {} KB", cosmetic.len(), cosmetic.heap_bytes() / 1024);
    cosmetic
}

/// The cached lists plus the built-in one (which also covers a cache that is
/// missing or was cut short).
fn compile(dir: &Path) -> Filters {
    let texts: Vec<String> = LISTS.iter().filter_map(|(file, _, _)| fs::read_to_string(dir.join(file)).ok()).collect();
    let filters = Filters::compile(texts.iter().map(String::as_str).chain(std::iter::once(BUILT_IN)));
    #[cfg(debug_assertions)]
    eprintln!("shield: {} lists, {} rules, {} KB", texts.len(), filters.len(), filters.heap_bytes() / 1024);
    filters
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn is_due(dir: &Path) -> bool {
    let read = |name: &str| fs::read_to_string(dir.join(name)).ok();
    is_due_at(unix_now(), read(STAMP).as_deref(), read(FAILED).as_deref())
}

/// Whether a refresh is due at `now` (seconds since 1970), given the text
/// of the stamp file and of the failure file. The stamp says "due" when it
/// is missing, empty (what older versions wrote), not a number, in the
/// future (the clock was set back) or a day old. A failure that is still
/// inside its wait says "not due", whatever the stamp says.
fn is_due_at(now: u64, stamp: Option<&str>, failed: Option<&str>) -> bool {
    let old = match stamp.and_then(parse_stamp) {
        Some(at) if at <= now => now - at >= MAX_AGE.as_secs(),
        _ => true,
    };
    old && !is_backing_off(now, failed)
}

fn parse_stamp(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// "<time> <failures in a row>".
fn parse_failure(text: &str) -> Option<(u64, u32)> {
    let mut parts = text.split_whitespace();
    let at = parts.next()?.parse().ok()?;
    let failures = parts.next()?.parse().ok()?;
    Some((at, failures))
}

/// How long to wait after the `failures`-th failure in a row: 4, 8, 16
/// hours, then a day at most.
fn retry_wait(failures: u32) -> Duration {
    let secs = RETRY_BASE.as_secs() << failures.saturating_sub(1).min(3);
    Duration::from_secs(secs.min(MAX_AGE.as_secs()))
}

/// Whether the last failure is too recent to try again. A failure file that
/// does not parse, or says a time in the future, counts for nothing.
fn is_backing_off(now: u64, failed: Option<&str>) -> bool {
    match failed.and_then(parse_failure) {
        Some((at, failures)) if at <= now => now - at < retry_wait(failures).as_secs(),
        _ => false,
    }
}

/// The text of the failure file after a failure at `now`, given the text of
/// the one before (if any).
fn failure_text(now: u64, before: Option<&str>) -> String {
    let failures = before.and_then(parse_failure).map_or(0, |(_, n)| n).saturating_add(1);
    format!("{now} {failures}\n")
}

/// Written to a file next to the target and then moved over it, so a reader
/// (or a crash) never sees half of it.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    fs::write(&tmp, bytes).and_then(|_| fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

fn etag_file(dir: &Path, list: &str) -> PathBuf {
    dir.join(format!("{list}.etag"))
}

/// The `ETag` that the server gave for the copy of `list` on disk, if the
/// copy is there and long enough to be a list.
fn known_etag(dir: &Path, list: &str) -> Option<String> {
    let long_enough = fs::metadata(dir.join(list)).is_ok_and(|m| m.len() > MIN_LIST_BYTES as u64);
    if !long_enough {
        return None;
    }
    let text = fs::read_to_string(etag_file(dir, list)).ok()?;
    let text = text.trim();
    crate::http::valid_etag(text).then(|| text.to_string())
}

/// Asks for every list; whether the network lists and the cookie list
/// changed on disk. The stamp is written only when every list is current,
/// and a failure leaves its mark (`FAILED`) so that the next try waits.
fn refresh(dir: &Path) -> (bool, bool) {
    let (mut network, mut cookies) = (false, false);
    let mut all_ok = true;
    for (file, host, path) in LISTS.into_iter().chain([COOKIE_LIST]) {
        let target = dir.join(file);
        let etag = known_etag(dir, file);
        let (body, new_etag) = match download(host, path, etag.as_deref()) {
            Download::NotModified => continue,
            Download::Body { body, etag } if looks_like_a_list(&body) => (body, etag),
            Download::Body { .. } | Download::Failed => {
                all_ok = false;
                continue;
            }
        };
        if !fs::read(&target).is_ok_and(|old| old == body) {
            if write_atomic(&target, &body).is_err() {
                all_ok = false;
                continue;
            }
            if file == COOKIE_LIST.0 { cookies = true } else { network = true }
        }
        // After the list: an `ETag` is never newer than the copy it names.
        let saved = new_etag.is_some_and(|tag| write_atomic(&etag_file(dir, file), tag.as_bytes()).is_ok());
        if !saved {
            let _ = fs::remove_file(etag_file(dir, file));
        }
    }
    let now = unix_now();
    if all_ok {
        let _ = write_atomic(&dir.join(STAMP), format!("{now}\n").as_bytes());
        let _ = fs::remove_file(dir.join(FAILED));
    } else {
        let before = fs::read_to_string(dir.join(FAILED)).ok();
        let _ = write_atomic(&dir.join(FAILED), failure_text(now, before.as_deref()).as_bytes());
    }
    (network, cookies)
}

/// A captive portal or an error page must never replace a good list.
fn looks_like_a_list(body: &[u8]) -> bool {
    body.len() > MIN_LIST_BYTES && (body.starts_with(b"[Adblock") || body.starts_with(b"! Title"))
}

/// A WinHTTP handle closed on drop.
struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

const DECOMPRESSION_FLAG_ALL: u32 = 3;

/// What a request for a list came back with.
enum Download {
    /// Status 200: the body, and the server's `ETag` for it (valid to send
    /// back).
    Body {
        body: Vec<u8>,
        etag: Option<String>,
    },
    /// Status 304: the copy that the request's `ETag` names is current.
    NotModified,
    Failed,
}

/// GET https://host/path with the system proxy settings, with
/// `If-None-Match: <etag>` when `etag` is given. Unlike `http::fetch`, the
/// session asks for a compressed body (the largest list is 2.1 MB plain and
/// 0.76 MB gzipped).
fn download(host: &str, path: &str, etag: Option<&str>) -> Download {
    send(host, path, etag).unwrap_or(Download::Failed)
}

fn send(host: &str, path: &str, etag: Option<&str>) -> Option<Download> {
    unsafe {
        let session =
            Handle(WinHttpOpen(w!("Nea"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return None;
        }
        let _ = WinHttpSetTimeouts(session.0, 15_000, 15_000, 15_000, 30_000);
        let _ = WinHttpSetOption(
            Some(session.0),
            WINHTTP_OPTION_DECOMPRESSION,
            Some(&DECOMPRESSION_FLAG_ALL.to_ne_bytes()),
        );
        let connection = Handle(WinHttpConnect(session.0, &HSTRING::from(host), 443, 0));
        if connection.0.is_null() {
            return None;
        }
        let request = Handle(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return None;
        }
        let header: Option<Vec<u16>> = etag
            .filter(|tag| crate::http::valid_etag(tag))
            .map(|tag| format!("If-None-Match: {tag}").encode_utf16().collect());
        WinHttpSendRequest(request.0, header.as_deref(), None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;
        let mut status = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut size,
            std::ptr::null_mut(),
        )
        .ok()?;
        if status == 304 && header.is_some() {
            return Some(Download::NotModified);
        }
        if status != 200 {
            return None;
        }
        let etag = response_etag(request.0);
        let mut body = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(request.0, chunk.as_mut_ptr() as *mut _, chunk.len() as u32, &mut read).ok()?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if body.len() > MAX_LIST_BYTES {
                return None;
            }
        }
        Some(Download::Body { body, etag })
    }
}

/// The `ETag` header of the response, if it has one that can be sent back.
///
/// # Safety
/// `request` is an open WinHTTP request that has its response.
unsafe fn response_etag(request: *mut core::ffi::c_void) -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut size = std::mem::size_of_val(&buffer) as u32;
    unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_ETAG,
            PCWSTR::null(),
            Some(buffer.as_mut_ptr() as *mut _),
            &mut size,
            std::ptr::null_mut(),
        )
        .ok()?;
    }
    let len = (size as usize / 2).min(buffer.len());
    String::from_utf16(&buffer[..len]).ok().filter(|tag| crate::http::valid_etag(tag))
}

#[cfg(all(test, nea_tests))]
#[path = "../../tests/unit/shield/lists.rs"]
#[rustfmt::skip]
mod tests;
