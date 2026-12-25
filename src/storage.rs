//! Plain JSON files under %APPDATA%\Nea, read on demand and written
//! atomically (temp file + rename) so a crash never leaves half a file.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex, OnceLock,
        atomic::{AtomicIsize, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Serialize, de::DeserializeOwned};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, RegisterClassW, WM_ENDSESSION,
            WM_QUERYENDSESSION, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
    core::w,
};

pub const APP_NAME: &str = "FiB";
/// What the window, the shortcut and the installed entry are called. A debug
/// build says so, so it is never mistaken for the published one.
pub const DISPLAY_NAME: &str = if cfg!(debug_assertions) { "FiB (development)" } else { "FiB" };

/// Set when the folders of the former name could not be moved this launch
/// (`legacy`): the session reads and writes them where they are.
static ROAMING_INSTEAD: OnceLock<PathBuf> = OnceLock::new();
static LOCAL_INSTEAD: OnceLock<PathBuf> = OnceLock::new();
/// Set when this process opens a profile other than 0 (`use_profile`). It
/// wins over the folders above: those are profile 0's.
static PROFILE_ROAMING: OnceLock<PathBuf> = OnceLock::new();
static PROFILE_LOCAL: OnceLock<PathBuf> = OnceLock::new();

/// Where the roaming files live (settings, history, bookmarks, extensions)
/// when nothing else was chosen. NEA_DATA_DIR puts everything in one folder.
pub fn default_roaming_root() -> PathBuf {
    std::env::var_os("NEA_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join(APP_NAME)))
        .unwrap_or_else(|| PathBuf::from(".").join(APP_NAME))
}

/// Where the machine-local files live (engine profile, downloaded updates).
pub fn default_local_root() -> PathBuf {
    std::env::var_os("NEA_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join(APP_NAME)))
        .unwrap_or_else(default_roaming_root)
}

/// Makes this session use other folders. Only the first call counts.
pub fn use_instead(roaming: Option<PathBuf>, local: Option<PathBuf>) {
    if let Some(dir) = roaming {
        let _ = ROAMING_INSTEAD.set(dir);
    }
    if let Some(dir) = local {
        let _ = LOCAL_INSTEAD.set(dir);
    }
}

/// Makes this session use a profile's own folders. Only the first call
/// counts. Kept apart from `use_instead`, which the move of the former
/// name's folders may already have called for profile 0.
pub fn use_profile(roaming: PathBuf, local: PathBuf) {
    let _ = PROFILE_ROAMING.set(roaming);
    let _ = PROFILE_LOCAL.set(local);
}

/// Profile 0's machine-local folder: shared by every profile for what is
/// the program's, not a person's (the downloaded update).
pub fn shared_local_root() -> PathBuf {
    LOCAL_INSTEAD.get().cloned().unwrap_or_else(default_local_root)
}

/// Profile 0's roaming folder, made if missing: shared by every profile for
/// the update's state and the filter lists.
pub fn shared_data_dir() -> PathBuf {
    let base = ROAMING_INSTEAD.get().cloned().unwrap_or_else(default_roaming_root);
    let _ = fs::create_dir_all(&base);
    base
}

pub fn local_root() -> PathBuf {
    PROFILE_LOCAL.get().cloned().unwrap_or_else(shared_local_root)
}

pub fn data_dir() -> PathBuf {
    match PROFILE_ROAMING.get() {
        Some(base) => {
            let _ = fs::create_dir_all(base);
            base.clone()
        }
        None => shared_data_dir(),
    }
}

/// Engine profile data (cookies, cache) is machine-local, not roaming.
pub fn engine_dir() -> PathBuf {
    let base = local_root().join("engine");
    let _ = fs::create_dir_all(&base);
    base
}

/// How often a read that failed for a reason other than "the file is not
/// there" is tried, and the pause between two tries. Another window of the
/// profile, an antivirus or a sync tool can hold a file for a moment. The
/// total stays under 100 ms: some callers read on the window's thread.
const READ_TRIES: u32 = 3;
const READ_PAUSE: Duration = Duration::from_millis(30);

/// The bytes of a file. `NotFound` comes back at once (the file does not
/// exist: that is an answer). Any other error is tried again a few times.
fn read_with_retry(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut tries = 1;
    loop {
        match fs::read(path) {
            Ok(bytes) => return Ok(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(error),
            Err(error) if tries >= READ_TRIES => return Err(error),
            Err(_) => {
                tries += 1;
                std::thread::sleep(READ_PAUSE);
            }
        }
    }
}

/// The file's value, the default when the file is missing, or an error when
/// it exists and cannot be read (a read that still fails after a few tries).
/// A caller that reads, changes and writes back must skip its write on an
/// error: the default plus one change would replace the real file.
///
/// A file that does not parse (damaged, cut short, edited by hand) is set
/// aside first, so the default written over it later does not destroy what
/// it held. When the file cannot be set aside, that is an error too.
pub fn try_read_json<T: DeserializeOwned + Default>(path: &Path) -> std::io::Result<T> {
    let bytes = match read_with_retry(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(error) => {
            crate::diag::log(
                crate::diag::Log::Crash,
                format!("{} cannot read {}: {error}; it is left as it is", crate::diag::stamp(), path.display()),
            );
            return Err(error);
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => Ok(value),
        Err(error) => {
            let kept = set_aside(path);
            crate::diag::log(
                crate::diag::Log::Crash,
                format!(
                    "{} unreadable {}: {error}; kept as {}",
                    crate::diag::stamp(),
                    path.display(),
                    kept.as_deref().map_or("nothing (the move failed)".into(), |p| p.display().to_string())
                ),
            );
            match kept {
                Some(_) => Ok(T::default()),
                None => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
            }
        }
    }
}

/// The file's value, or the default when it is missing or cannot be read.
/// Only for a caller that does not write the result back (use
/// `try_read_json` for one that does).
pub fn read_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    try_read_json(path).unwrap_or_default()
}

/// How many set-aside copies of one file are kept.
const KEEP_CORRUPT: usize = 3;

/// Moves a file that does not parse to `<name>.corrupt-<unix seconds>` and
/// removes the oldest copies past `KEEP_CORRUPT`. Returns the new path.
pub fn set_aside(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let dir = path.parent()?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let prefix = format!("{name}.corrupt-");
    let mut target = dir.join(format!("{prefix}{secs}"));
    // Two in the same second (several files share a start) get a suffix.
    for n in 1..100 {
        if !target.exists() {
            break;
        }
        target = dir.join(format!("{prefix}{secs}-{n}"));
    }
    fs::rename(path, &target).ok()?;
    let mut copies: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.path()))
        .collect();
    copies.sort();
    let extra = copies.len().saturating_sub(KEEP_CORRUPT);
    for (_, old) in copies.into_iter().take(extra) {
        let _ = fs::remove_file(old);
    }
    Some(target)
}

/// How hard `write_bytes` tries to put the new file in place when the
/// rename fails (another process can hold the old file open for a moment).
#[derive(Clone, Copy)]
struct Patience {
    tries: u32,
    pause: Duration,
}

/// For a write on the caller's thread, which can be the window's: at most
/// about 40 ms of waiting.
const SHORT: Patience = Patience { tries: 3, pause: Duration::from_millis(20) };
/// For the writer thread, which blocks nobody: at most about 450 ms.
const LONG: Patience = Patience { tries: 10, pause: Duration::from_millis(50) };

/// Paths that this process must not write (`hold_writes`).
static HELD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// This process does not write `path` from now on. For a file that exists
/// but could not be read: the app runs with an empty value, and its first
/// save must not replace what the file holds. The next start reads it again.
pub fn hold_writes(path: &Path) {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if !held.iter().any(|p| p == path) {
        held.push(path.to_path_buf());
    }
}

/// The file's value. When the file exists and cannot be read, the default,
/// and this process does not write the file (`hold_writes`). For a value
/// read once at start and saved whole later.
pub fn read_or_hold<T: DeserializeOwned + Default>(path: &Path) -> T {
    try_read_json(path).unwrap_or_else(|_| {
        hold_writes(path);
        T::default()
    })
}

/// Whether `hold_writes` was called for `path`.
pub fn is_held(path: &Path) -> bool {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p == path)
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    write_bytes(path, &serde_json::to_vec(value)?, SHORT)
}

/// Each write has its own temporary file: every window of a profile is a
/// process of its own, and two of them write `settings.json` and
/// `history.json`. The name is the file's, the process and a counter.
static TEMP_COUNT: AtomicU64 = AtomicU64::new(0);

fn temp_path(path: &Path) -> PathBuf {
    let name = path.file_name().map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    let n = TEMP_COUNT.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!("{name}.{}-{n}.tmp", std::process::id()))
}

/// Whether `name` is a temporary file of `temp_path`: `<name>.<digits>-<digits>.tmp`.
fn is_temp_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".tmp") else { return false };
    let Some((rest, tail)) = stem.rsplit_once('.') else { return false };
    let Some((pid, count)) = tail.split_once('-') else { return false };
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    !rest.is_empty() && digits(pid) && digits(count)
}

/// How old a temporary file is before it counts as left by a crash.
const STALE_TEMP: Duration = Duration::from_secs(24 * 60 * 60);

/// Removes the temporary files of `temp_path` in `dir` (not in its folders)
/// that are at least `older_than` old. A write that is still going is
/// seconds old, so only the files that a crash left are removed. Returns how
/// many it removed.
pub fn sweep_stale_temps(dir: &Path, older_than: Duration) -> usize {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    let mut removed = 0;
    for entry in entries.flatten() {
        if !is_temp_name(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let old = entry
            .metadata()
            .is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|age| age >= older_than)));
        if old && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Sweeps a folder the first time this process writes in it.
fn sweep_once(dir: &Path) {
    static SWEPT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    {
        let mut swept = SWEPT.lock().unwrap_or_else(|e| e.into_inner());
        if swept.iter().any(|d| d == dir) {
            return;
        }
        swept.push(dir.to_path_buf());
    }
    sweep_stale_temps(dir, STALE_TEMP);
}

fn write_bytes(path: &Path, bytes: &[u8], patience: Patience) -> std::io::Result<()> {
    if is_held(path) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "writes to this file are held"));
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        sweep_once(dir);
    }
    let tmp = temp_path(path);
    let written = write_temp(&tmp, bytes).and_then(|()| replace_with_retry(&tmp, path, patience));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

fn write_temp(tmp: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = fs::File::create(tmp)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn replace_with_retry(tmp: &Path, path: &Path, patience: Patience) -> std::io::Result<()> {
    let mut tries = 1;
    loop {
        match fs::rename(tmp, path) {
            Ok(()) => return Ok(()),
            Err(error) if tries >= patience.tries => return Err(error),
            Err(_) => {
                tries += 1;
                std::thread::sleep(patience.pause);
            }
        }
    }
}

/// A file to write, serialized on the writer thread.
type Job = Box<dyn FnOnce() -> Option<Vec<u8>> + Send>;

#[derive(Default)]
struct Queue {
    /// One job per path: a newer one replaces what was still waiting.
    jobs: Vec<(PathBuf, Job)>,
    /// The writer holds jobs it took and has not finished.
    busy: bool,
    started: bool,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue { jobs: Vec::new(), busy: false, started: false });
static CHANGED: Condvar = Condvar::new();

/// Writes `value` (moved here, so the caller hands over a copy) on a
/// background thread: serializing and the flush to disk of a large file
/// (the history: megabytes, plus `sync_all`, which an antivirus scan can
/// stretch to seconds) never block the window. Same atomic replace as
/// `write_json`. Only for files read once at start: a read right after this
/// may still see the old contents.
pub fn write_json_later<T: Serialize + Send + 'static>(path: PathBuf, value: T) {
    write_later(path, move || serde_json::to_vec(&value).ok());
}

/// Like `write_json_later`, with the bytes made on the writer thread (a
/// merge with the file as it is then). A later job for the same file
/// replaces an earlier one still waiting, so a job must carry all it needs.
pub fn write_later(path: PathBuf, make: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) {
    let job: Job = Box::new(make);
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    queue.jobs.retain(|(p, _)| *p != path);
    queue.jobs.push((path, job));
    if !queue.started {
        let spawned = std::thread::Builder::new().name("writer".into()).stack_size(256 * 1024).spawn(write_loop);
        queue.started = spawned.is_ok();
    }
    if !queue.started {
        // No thread: write here rather than lose it.
        let jobs = std::mem::take(&mut queue.jobs);
        drop(queue);
        run_jobs(jobs);
        return;
    }
    CHANGED.notify_all();
}

/// Waits (up to `limit`) until everything queued is on disk. At exit.
pub fn flush_writes(limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    while !queue.jobs.is_empty() || queue.busy {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        queue = CHANGED.wait_timeout(queue, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    true
}

fn run_jobs(jobs: Vec<(PathBuf, Job)>) {
    for (path, job) in jobs {
        // Held: the file could not be read at start, and the job (a write, or
        // the removal of the file) must leave it as it is.
        if is_held(&path) {
            continue;
        }
        if let Some(bytes) = job()
            && let Err(error) = write_bytes(&path, &bytes, LONG)
        {
            crate::diag::log(
                crate::diag::Log::Crash,
                format!("{} cannot write {}: {error}", crate::diag::stamp(), path.display()),
            );
        }
    }
}

/// How long the end of the session waits for the queued files on the
/// watcher's thread. Windows gives a program about 5 s before it asks the
/// person.
const SESSION_END_WRITE_LIMIT: Duration = Duration::from_secs(3);

static WATCHER: AtomicIsize = AtomicIsize::new(0);

/// Starts a thread that only waits for the end of the Windows session (sign
/// out, restart, shut down) in a hidden window of its own, and then waits
/// until the queued files are on disk. The window's thread can be in a
/// modal loop or a long handler when Windows ends the session: this thread
/// is free, so what the app queued last (refer to `write_json_later`) is
/// not cut off when the process stops. It does no other work and never
/// writes itself, so a broadcast to all windows never waits for a disk.
/// Only the first call counts.
pub fn watch_session_end() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new().name("session end".into()).stack_size(64 * 1024).spawn(session_end_loop);
    });
}

/// The watcher's window, once it is made.
#[cfg(test)]
pub fn session_end_window() -> Option<HWND> {
    let raw = WATCHER.load(Ordering::Acquire);
    (raw != 0).then_some(HWND(raw as _))
}

fn session_end_loop() {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW {
            lpfnWndProc: Some(session_end_proc),
            hInstance: module.into(),
            lpszClassName: w!("NeaSessionEnd"),
            ..Default::default()
        };
        RegisterClassW(&class);
        // Top-level and never shown: a message-only window does not get the
        // end of the session.
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("NeaSessionEnd"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        ) else {
            return;
        };
        WATCHER.store(hwnd.0 as isize, Ordering::Release);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn session_end_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // Nea never stops the end of the session.
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                flush_writes(SESSION_END_WRITE_LIMIT);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn write_loop() {
    loop {
        let jobs = {
            let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            while queue.jobs.is_empty() {
                queue = CHANGED.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
            queue.busy = true;
            std::mem::take(&mut queue.jobs)
        };
        run_jobs(jobs);
        QUEUE.lock().unwrap_or_else(|e| e.into_inner()).busy = false;
        CHANGED.notify_all();
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/storage.rs"]
#[rustfmt::skip]
mod tests;
