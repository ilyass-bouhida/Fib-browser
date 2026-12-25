//! The usage log: a detailed record of how this copy of Nea behaves day to
//! day, for finding what goes wrong. Off by default; Settings → About turns
//! it on. It stays on this computer: nothing reads it but a person (or a
//! tool) with access to the data folder. Nea never sends it anywhere.
//!
//! `usage.log` in the data folder, one JSON object per line:
//! - `sample`, once a minute: the memory of Nea and all its engine processes
//!   (the engine's browser process and its children too when another Nea
//!   started it: copies of Nea with one data folder share one engine), with
//!   `pid` to tell two copies apart and `other_copies` for how many more run
//!   (`mb` private working set, `private_mb` private bytes, the five largest),
//!   their processor time since the last sample, the system's memory load and
//!   commit, and the tabs (how many, with a view, suspended, loading).
//! - events: `start`, `navigation_failed` (the site only, not the address),
//!   `process_failed`, `discard`, `pressure` (the level changed), `exit`.
//!
//! Hangs, stalls and crashes stay in `hang.log` and `crash.log` (`diag`).
//! The file is capped: at `MAX_BYTES` it moves to `usage.1.log` and a new
//! one starts, so the two hold several days.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::bench::memory::{ProcessEntry, descendants};
use windows::Win32::{
    Foundation::{CloseHandle, FILETIME},
    System::{
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

const FILE: &str = "usage.log";
const OLD_FILE: &str = "usage.1.log";
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// How often the app asks for a sample.
pub const SAMPLE_EVERY: Duration = Duration::from_secs(60);

static ON: AtomicBool = AtomicBool::new(false);
static DIR: OnceLock<PathBuf> = OnceLock::new();
/// Serializes the writes of the UI thread and of the sampling threads.
static WRITE: Mutex<()> = Mutex::new(());
/// The engine's browser process, from the last view made; 0 before one.
static ENGINE: AtomicU32 = AtomicU32::new(0);

/// A view reported the engine's browser process.
pub fn engine_is(pid: u32) {
    ENGINE.store(pid, Ordering::Relaxed);
}

/// The processes a sample measures: Nea and its descendants, then the
/// engine and its descendants when they are not among them, each once. The
/// engine's parent is the copy of Nea that started it, which can be another
/// copy, or one that has closed since (an update restarts only the window).
pub fn measured(entries: &[ProcessEntry], me: u32, engine: u32) -> Vec<u32> {
    let mut pids = vec![me];
    pids.extend(descendants(entries, me).into_iter().map(|e| e.pid));
    if engine != 0 && !pids.contains(&engine) && entries.iter().any(|e| e.pid == engine) {
        pids.push(engine);
        let below: Vec<u32> = descendants(entries, engine).into_iter().map(|e| e.pid).collect();
        pids.extend(below.into_iter().filter(|pid| *pid != me));
    }
    let mut seen = std::collections::HashSet::new();
    pids.retain(|pid| seen.insert(*pid));
    pids
}

/// The other copies of Nea that run now.
pub fn other_copies(entries: &[ProcessEntry], me: u32) -> usize {
    let exe = entries.iter().find(|e| e.pid == me).map(|e| e.exe.to_ascii_lowercase());
    entries.iter().filter(|e| e.pid != me && Some(e.exe.to_ascii_lowercase()) == exe).count()
}

type CpuSample = (Instant, Vec<(u32, u64)>);

/// The tree's processor time at the last sample (when taken, and per-process
/// 100 ns). `None` until the first sample seeds the baseline.
static LAST_CPU: Mutex<Option<CpuSample>> = Mutex::new(None);

/// Where the log goes; called once at start, before any event.
pub fn install(dir: &Path) {
    let _ = DIR.set(dir.to_path_buf());
}

/// The setting changed (or was read at start).
pub fn set_enabled(on: bool) {
    let was = ON.swap(on, Ordering::Relaxed);
    if on && !was {
        event("log_on", json!({ "version": crate::updater::CURRENT_VERSION }));
    }
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// What the app knows about its tabs and window at a sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tabs {
    pub total: usize,
    /// With a web view.
    pub live: usize,
    pub suspended: usize,
    pub loading: usize,
    pub minimized: bool,
}

/// The pressure level of the last tick; a change is an event.
static PRESSURE: Mutex<String> = Mutex::new(String::new());
/// When the last sample was asked for.
static LAST_SAMPLE: Mutex<Option<Instant>> = Mutex::new(None);

/// The memory pressure of this tick: written when it differs from the last.
pub fn pressure(level: &str) {
    if !enabled() {
        return;
    }
    let mut last = PRESSURE.lock().unwrap_or_else(|e| e.into_inner());
    if *last != level {
        if !last.is_empty() || level != "None" {
            event("pressure", json!({ "from": *last, "to": level }));
        }
        *last = level.to_string();
    }
}

/// Whether a sample is due at `now`; true marks it as taken.
pub fn sample_due(now: Instant) -> bool {
    if !enabled() {
        return false;
    }
    let mut last = LAST_SAMPLE.lock().unwrap_or_else(|e| e.into_inner());
    if due(*last, now) {
        *last = Some(now);
        return true;
    }
    false
}

/// The first sample is due at once, the next ones `SAMPLE_EVERY` apart.
pub fn due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|t| now.saturating_duration_since(t) >= SAMPLE_EVERY)
}

/// An event, written at once (they are rare).
pub fn event(kind: &str, fields: Value) {
    if !enabled() {
        return;
    }
    write(&line(kind, fields));
}

/// A sample: measuring the process tree takes a few milliseconds, so it
/// runs on a thread of its own.
pub fn sample(tabs: Tabs) {
    if !enabled() {
        return;
    }
    let _ = std::thread::Builder::new().name("usage sample".into()).spawn(move || {
        let me = std::process::id();
        let entries = crate::bench::memory::snapshot();
        let pids = measured(&entries, me, ENGINE.load(Ordering::Relaxed));
        let working: u64 = pids.iter().map(|&pid| crate::bench::memory::private_working_set(pid)).sum();
        let taken_at = Instant::now();
        let now: Vec<(u32, u64)> = pids.iter().map(|&pid| (pid, cpu_time(pid))).collect();
        let (cpu, dt_s, first) = {
            let mut last = LAST_CPU.lock().unwrap_or_else(|e| e.into_inner());
            let prev = last.as_ref().map(|(at, vec)| (*at, vec.as_slice()));
            let out = sample_cpu(prev, taken_at, &now);
            *last = Some((taken_at, now));
            out
        };
        let mb = |bytes: u64| (bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0;
        // Private bytes stay when a working set is trimmed: a leak shows there.
        let mut held: Vec<u64> = pids.iter().map(|&pid| crate::bench::memory::private_bytes(pid)).collect();
        let held_total: u64 = held.iter().sum();
        held.sort_unstable_by(|a, b| b.cmp(a));
        held.truncate(5);
        let (load, commit) = system_load();
        let mut map = serde_json::Map::new();
        map.insert("other_copies".into(), json!(other_copies(&entries, me)));
        map.insert("mb".into(), json!(mb(working)));
        map.insert("private_mb".into(), json!(mb(held_total)));
        map.insert("processes".into(), json!(pids.len()));
        map.insert("largest_private_mb".into(), json!(held.into_iter().map(mb).collect::<Vec<_>>()));
        map.insert("cpu_s".into(), json!((cpu as f64 / 1e7 * 100.0).round() / 100.0));
        if let Some(dt) = dt_s {
            map.insert("dt_s".into(), json!(dt));
        }
        if first {
            map.insert("first".into(), json!(true));
        }
        map.insert("system_load".into(), json!(load));
        map.insert("system_commit".into(), json!(commit));
        map.insert("tabs".into(), json!(tabs.total));
        map.insert("live".into(), json!(tabs.live));
        map.insert("suspended".into(), json!(tabs.suspended));
        map.insert("loading".into(), json!(tabs.loading));
        map.insert("minimized".into(), json!(tabs.minimized));
        write(&line("sample", Value::Object(map)));
    });
}

/// Computes `(cpu_delta_100ns, dt_s, first)` for a usage sample. The very
/// first sample of a process seeds the baseline and reports 0 CPU so an
/// inherited long-running WebView2 engine does not create a fake CPU spike.
pub fn sample_cpu(
    previous: Option<(Instant, &[(u32, u64)])>,
    taken_at: Instant,
    now: &[(u32, u64)],
) -> (u64, Option<f64>, bool) {
    match previous {
        None => (0, None, true),
        Some((prev_at, prev_cpu)) => {
            let dt = (taken_at.saturating_duration_since(prev_at).as_secs_f64() * 10.0).round() / 10.0;
            (cpu_delta(prev_cpu, now), Some(dt), false)
        }
    }
}

/// Processor time used since the last sample by the processes that were
/// there both times, plus all of a new process's time. In 100 ns units.
pub fn cpu_delta(before: &[(u32, u64)], now: &[(u32, u64)]) -> u64 {
    now.iter()
        .map(|(pid, t)| match before.iter().find(|(p, _)| p == pid) {
            Some((_, b)) => t.saturating_sub(*b),
            None => *t,
        })
        .sum()
}

fn cpu_time(pid: u32) -> u64 {
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return 0 };
        let (mut created, mut exited, mut kernel, mut user) = Default::default();
        let ok = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user).is_ok();
        let _ = CloseHandle(process);
        if ok { ticks(kernel) + ticks(user) } else { 0 }
    }
}

/// The system's memory load and commit, in percent.
fn system_load() -> (u32, u32) {
    let mut status = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    if unsafe { GlobalMemoryStatusEx(&mut status) }.is_err() {
        return (0, 0);
    }
    (status.dwMemoryLoad, crate::memory::commit_percent(status.ullTotalPageFile, status.ullAvailPageFile))
}

/// One line: the time (`t`), the kind, this copy's `pid`, and the fields.
pub fn line(kind: &str, fields: Value) -> String {
    let mut object = serde_json::Map::new();
    object.insert("t".into(), Value::String(crate::diag::stamp()));
    object.insert("kind".into(), Value::String(kind.to_string()));
    object.insert("pid".into(), json!(std::process::id()));
    if let Value::Object(map) = fields {
        object.extend(map);
    }
    Value::Object(object).to_string()
}

/// The site of an address, for the log: the host only.
pub fn site(url: &str) -> String {
    crate::omnibox::display_host(url).to_string()
}

fn write(line: &str) {
    let Some(dir) = DIR.get() else { return };
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let path = dir.join(FILE);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() >= MAX_BYTES) {
        let _ = std::fs::rename(&path, dir.join(OLD_FILE));
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{line}");
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/journal.rs"]
#[rustfmt::skip]
mod tests;
