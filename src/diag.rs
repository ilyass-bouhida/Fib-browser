//! Diagnostics that stay on in every build and cost next to nothing:
//!
//! - `crash.log`: a panic (release aborts on one, leaving no trace
//!   elsewhere), an exception nobody handled, and the engine's own process
//!   failures (a renderer or the browser process that died).
//! - `hang.log`: the UI thread stuck for more than `HANG_AFTER` — what it was
//!   doing and for how long — and any single handler that held the thread
//!   for `STALL_AFTER` or more (a dropped frame the person can feel). Time
//!   in a modal loop (a menu, a message box) is the person reading it, not
//!   the handler: it does not count. A handler slow only because of a slower
//!   one inside it is not written twice: the inner one is the culprit.
//! - `trace.log`, only with `NEA_TRACE=1`: timestamped marks and every
//!   handler slower than a few milliseconds, for measuring.
//!
//! The UI thread only stores atomics and pushes lines to a short queue; a
//! watchdog thread that wakes once a second checks them and does the file
//! writing. All three files live in the data folder and are capped in size.

use std::{
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicIsize, AtomicPtr, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};

/// Posted by the watchdog when the UI thread looks stuck: a nested message
/// loop (a menu, a dialog) still dispatches it, which tells "busy in a modal
/// loop" from "not pumping at all".
pub const WM_APP_PING: u32 = WM_APP + 0x41;

/// The UI thread counts as hung after this long without a message.
const HANG_AFTER: Duration = Duration::from_secs(2);
/// Quiet this long and not idle: the watchdog pings.
const PING_AFTER: Duration = Duration::from_millis(1000);
/// A single handler this slow is written down even if it never reaches a hang.
const STALL_AFTER: Duration = Duration::from_millis(50);
/// With tracing on, handlers slower than this are traced.
const TRACE_SLOW_AFTER: Duration = Duration::from_millis(4);
const CHECK_EVERY: Duration = Duration::from_secs(1);
/// Past this size a log is moved to `<name>.old` and started again.
const MAX_LOG_BYTES: u64 = 256 * 1024;
/// Lines waiting for the watchdog beyond this are dropped.
const MAX_PENDING: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Log {
    Crash,
    Hang,
    Trace,
}

impl Log {
    fn file_name(self) -> &'static str {
        match self {
            Log::Crash => "crash.log",
            Log::Hang => "hang.log",
            Log::Trace => "trace.log",
        }
    }
}

static DIR: OnceLock<PathBuf> = OnceLock::new();
static TRACING: AtomicBool = AtomicBool::new(false);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static PENDING: Mutex<Vec<(Log, String)>> = Mutex::new(Vec::new());

/// When (ms from start) the UI thread last took a message off its queue or
/// had one dispatched to it.
static TICK_AT: AtomicU64 = AtomicU64::new(0);
/// The UI thread is blocked in its top-level `GetMessage`: idle, not hung.
static WAITING: AtomicBool = AtomicBool::new(false);
/// What the UI thread is doing now (see `doing`), with a number that
/// narrows it down (a message id, a tab id) and since when (ms from start).
static NAME: AtomicPtr<&'static str> = AtomicPtr::new(std::ptr::null_mut());
static DETAIL: AtomicU64 = AtomicU64::new(0);
static SINCE: AtomicU64 = AtomicU64::new(0);
/// Microseconds the UI thread spent in modal loops (see `modal`), in all.
static MODAL_US: AtomicU64 = AtomicU64::new(0);
/// Nesting depth of active modal loops (`modal()`): suppresses false watchdog
/// hangs while the user holds a menu or drags/resizes the window.
static IN_MODAL: AtomicU32 = AtomicU32::new(0);
/// When the outermost active modal loop began (us from process start).
static MODAL_SINCE_US: AtomicU64 = AtomicU64::new(0);
/// Microseconds of handlers already written down as stalls, in all.
static REPORTED_US: AtomicU64 = AtomicU64::new(0);

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// Milliseconds since the process started.
pub fn now_ms() -> u64 {
    start().elapsed().as_millis() as u64
}

/// Microseconds since the process started, for traces.
pub fn now_us() -> u64 {
    start().elapsed().as_micros() as u64
}

/// Installs the panic hook and the unhandled-exception filter and starts
/// the watchdog. `NEA_TRACE=1` turns tracing on.
pub fn install(dir: &Path) {
    start();
    let _ = DIR.set(dir.to_path_buf());
    TRACING.store(std::env::var("NEA_TRACE").is_ok_and(|v| v.trim() == "1"), Ordering::Relaxed);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let mut text = panic_line(info);
        for frame in backtrace() {
            text.push_str("\r\n    ");
            text.push_str(&frame);
        }
        write_now(Log::Crash, &text);
        previous(info);
        // Release builds abort on a panic anyway. A build that unwinds would
        // lose only the thread: the writer or a worker gone and the window
        // still up, saving nothing. One rule for every build: a panic ends
        // the process, and the next start restores the session.
        std::process::abort();
    }));
    seh::install(dir);
    trace(|| format!("process started {:.1} ms before", since_process_start_ms()));
    let _ = std::thread::Builder::new().name("watchdog".into()).stack_size(64 * 1024).spawn(watch);
}

/// How long ago the process was created, in ms: the time the loader took
/// before `main`, which every trace mark leaves out.
fn since_process_start_ms() -> f64 {
    use windows::Win32::{
        Foundation::FILETIME,
        System::{
            SystemInformation::GetSystemTimePreciseAsFileTime,
            Threading::{GetCurrentProcess, GetProcessTimes},
        },
    };
    let ticks = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    if unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) }.is_err() {
        return 0.0;
    }
    let now = unsafe { GetSystemTimePreciseAsFileTime() };
    // FILETIME counts 100 ns.
    ticks(now).saturating_sub(ticks(created)) as f64 / 10_000.0
}

/// The window the watchdog pings.
pub fn set_window(hwnd: HWND) {
    WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);
}

pub fn tracing() -> bool {
    TRACING.load(Ordering::Relaxed)
}

/// Queues a line for one of the logs (written by the watchdog within a second).
pub fn log(log: Log, line: String) {
    if let Ok(mut pending) = PENDING.lock()
        && pending.len() < MAX_PENDING
    {
        pending.push((log, line));
    }
}

/// A trace mark, only when tracing is on: `trace(|| format!(...))`.
pub fn trace(line: impl FnOnce() -> String) {
    if tracing() {
        log(Log::Trace, format!("{:>12.3} {}", now_us() as f64 / 1000.0, line()));
    }
}

/// Called by the message loop around `GetMessage` and by the window
/// procedure for every message: proof that the UI thread is pumping.
pub fn waiting(on: bool) {
    if !on {
        tick();
    }
    WAITING.store(on, Ordering::Relaxed);
}

pub fn tick() {
    TICK_AT.store(now_ms(), Ordering::Relaxed);
}

/// Marks what the UI thread is doing until the guard drops; nests.
/// `name` is a promoted literal: `doing(&"timer:save", 0)`.
pub fn doing(name: &'static &'static str, detail: u64) -> Doing {
    let previous = (NAME.load(Ordering::Relaxed), DETAIL.load(Ordering::Relaxed), SINCE.load(Ordering::Relaxed));
    NAME.store(name as *const &'static str as *mut _, Ordering::Relaxed);
    DETAIL.store(detail, Ordering::Relaxed);
    SINCE.store(now_ms(), Ordering::Relaxed);
    let excluded = (MODAL_US.load(Ordering::Relaxed), REPORTED_US.load(Ordering::Relaxed));
    Doing { name, detail, started: Instant::now(), previous, excluded }
}

pub struct Doing {
    name: &'static &'static str,
    detail: u64,
    started: Instant,
    previous: (*mut &'static str, u64, u64),
    /// `MODAL_US` and `REPORTED_US` when the guard was made.
    excluded: (u64, u64),
}

/// Marks a modal loop (`TrackPopupMenu`, move/size drag, a message box) until
/// the guard drops: its time is the person's, not the handler's that opened it,
/// and the watchdog treats the UI thread as waiting rather than hung.
pub fn modal() -> Modal {
    if IN_MODAL.fetch_add(1, Ordering::Relaxed) == 0 {
        MODAL_SINCE_US.store(now_us(), Ordering::Relaxed);
    }
    Modal { _private: () }
}

pub struct Modal {
    _private: (),
}

impl Drop for Modal {
    fn drop(&mut self) {
        if IN_MODAL.fetch_sub(1, Ordering::Relaxed) == 1 {
            let since = MODAL_SINCE_US.load(Ordering::Relaxed);
            MODAL_US.fetch_add(now_us().saturating_sub(since), Ordering::Relaxed);
        }
    }
}

/// Whether the UI thread is legitimately waiting (in `GetMessage` or in a
/// tracked modal loop) and must not be reported as hung.
fn is_waiting() -> bool {
    WAITING.load(Ordering::Relaxed) || IN_MODAL.load(Ordering::Relaxed) > 0
}

/// The time a handler held the thread itself: `took_us` less the modal
/// loops and the inner stalls already written down while it ran.
fn own_time(took_us: u64, modal_us: u64, reported_us: u64) -> u64 {
    took_us.saturating_sub(modal_us).saturating_sub(reported_us)
}

/// Whether a handler that held the thread this long is a stall.
fn is_stall(own_us: u64) -> bool {
    own_us >= STALL_AFTER.as_micros() as u64
}

impl Drop for Doing {
    fn drop(&mut self) {
        let took = self.started.elapsed();
        let (name, detail, since) = self.previous;
        NAME.store(name, Ordering::Relaxed);
        DETAIL.store(detail, Ordering::Relaxed);
        SINCE.store(since, Ordering::Relaxed);
        let modal = MODAL_US.load(Ordering::Relaxed).wrapping_sub(self.excluded.0);
        let reported = REPORTED_US.load(Ordering::Relaxed).wrapping_sub(self.excluded.1);
        let own = own_time(took.as_micros() as u64, modal, reported);
        if is_stall(own) {
            REPORTED_US.fetch_add(own, Ordering::Relaxed);
            log(Log::Hang, format!("{} slow: {} ({}) took {} ms", stamp(), self.name, self.detail, own / 1000));
        }
        if took >= TRACE_SLOW_AFTER && tracing() {
            let (name, detail) = (*self.name, self.detail);
            trace(|| format!("slow {name} {detail} {:.1} ms", took.as_secs_f64() * 1000.0));
        }
    }
}

/// What the UI thread is doing right now, as words.
fn current() -> String {
    let name = NAME.load(Ordering::Relaxed);
    if name.is_null() {
        return "nothing marked (between messages or inside the engine)".to_string();
    }
    // Only promoted 'static literals are ever stored.
    let name = unsafe { *name };
    let since = now_ms().saturating_sub(SINCE.load(Ordering::Relaxed));
    format!("{name} ({}) for {since} ms", DETAIL.load(Ordering::Relaxed))
}

/// Local time with milliseconds, for every line.
pub fn stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn panic_line(info: &std::panic::PanicHookInfo<'_>) -> String {
    let thread = std::thread::current();
    let mut line = format!("{} panic v{} thread {}: ", stamp(), version(), thread.name().unwrap_or("?"));
    if let Some(location) = info.location() {
        let _ = write!(line, "{}:{}:{}: ", location.file(), location.line(), location.column());
    }
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".to_string());
    let _ = write!(line, "{message} | doing: {}", current());
    line.replace(['\r', '\n'], " ")
}

/// Where the panicking thread was: one line per frame, as module+offset
/// (the release build has no symbols; the offset finds the line in the PDB
/// of the same build). The hook's own frames and std's panic machinery are
/// in it too: the culprit is the first frame of nea.exe after them.
fn backtrace() -> Vec<String> {
    use windows::Win32::{
        Foundation::HMODULE,
        System::{
            Diagnostics::Debug::RtlCaptureStackBackTrace,
            LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                GetModuleFileNameW, GetModuleHandleExW,
            },
        },
    };
    let mut frames = [std::ptr::null_mut(); 62];
    let count = unsafe { RtlCaptureStackBackTrace(1, &mut frames, None) } as usize;
    frames
        .iter()
        .take(count)
        .enumerate()
        .map(|(i, &address)| {
            let mut module = HMODULE::default();
            let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
            let found = unsafe { GetModuleHandleExW(flags, windows::core::PCWSTR(address as *const u16), &mut module) };
            if found.is_err() || module.is_invalid() {
                return format!("#{i} 0x{:X}", address as usize);
            }
            let mut name = [0u16; 260];
            let len = unsafe { GetModuleFileNameW(Some(module), &mut name) } as usize;
            let path = String::from_utf16_lossy(&name[..len.min(name.len())]);
            let file = path.rsplit(['\\', '/']).next().unwrap_or("?");
            format!("#{i} {file}+0x{:X}", (address as usize).wrapping_sub(module.0 as usize))
        })
        .collect()
}

/// Writes straight away, on the calling thread (a panic is about to abort).
fn write_now(log: Log, line: &str) {
    if let Some(dir) = DIR.get() {
        append(dir, log, std::iter::once(line));
    }
}

fn append<'a>(dir: &Path, log: Log, lines: impl Iterator<Item = &'a str>) {
    let path = dir.join(log.file_name());
    if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        let _ = fs::rename(&path, path.with_extension("log.old"));
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let mut text = String::new();
        for line in lines {
            text.push_str(line);
            text.push_str("\r\n");
        }
        let _ = file.write_all(text.as_bytes());
    }
}

fn flush() {
    let lines = PENDING.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default();
    let Some(dir) = DIR.get() else { return };
    for log in [Log::Crash, Log::Hang, Log::Trace] {
        let mut of_log = lines.iter().filter(|(l, _)| *l == log).map(|(_, line)| line.as_str()).peekable();
        if of_log.peek().is_some() {
            append(dir, log, of_log);
        }
    }
}

/// Writes whatever is queued; called at exit, before the process ends.
pub fn flush_now() {
    flush();
}

/// The watchdog's view of the UI thread from one check to the next.
#[derive(Debug, Default, PartialEq)]
struct Watch {
    pinged: bool,
    /// The last message before the hang that was reported (ms from start).
    reported: Option<u64>,
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Fine,
    /// Quiet for a while: ask the thread whether it still pumps.
    Ping,
    /// Stuck past the limit: write it down (once).
    Hung {
        for_ms: u64,
    },
    /// Moving again after a reported hang, which lasted about this long.
    Recovered {
        after_ms: u64,
    },
}

impl Watch {
    fn check(&mut self, last_tick: u64, waiting: bool, now: u64) -> Verdict {
        let quiet = if waiting { 0 } else { now.saturating_sub(last_tick) };
        if quiet < PING_AFTER.as_millis() as u64 {
            self.pinged = false;
            return match self.reported.take() {
                Some(before) => Verdict::Recovered { after_ms: last_tick.saturating_sub(before) },
                None => Verdict::Fine,
            };
        }
        if !self.pinged {
            self.pinged = true;
            return Verdict::Ping;
        }
        if self.reported.is_none() && quiet >= HANG_AFTER.as_millis() as u64 {
            self.reported = Some(last_tick);
            return Verdict::Hung { for_ms: quiet };
        }
        Verdict::Fine
    }
}

fn watch() {
    let mut state = Watch::default();
    loop {
        std::thread::sleep(CHECK_EVERY);
        let verdict = state.check(TICK_AT.load(Ordering::Relaxed), is_waiting(), now_ms());
        match verdict {
            Verdict::Fine => {}
            Verdict::Ping => {
                let hwnd = WINDOW.load(Ordering::Relaxed);
                if hwnd != 0 {
                    unsafe {
                        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APP_PING, WPARAM(0), LPARAM(0));
                    }
                }
            }
            Verdict::Hung { for_ms } => {
                log(Log::Hang, format!("{} hung for {for_ms} ms, doing: {}", stamp(), current()));
            }
            Verdict::Recovered { after_ms } => {
                log(Log::Hang, format!("{} answered again after ~{after_ms} ms", stamp()));
            }
        }
        flush();
    }
}

/// An exception nobody handled (an access violation in a COM call, a stack
/// overflow): a line with its code and where (module and offset), then the
/// stack that led there, one frame per line as the panic hook writes them,
/// and then the default handling (the process ends).
mod seh {
    use std::{path::Path, sync::OnceLock};

    use windows::{
        Win32::{
            Foundation::{HANDLE, HMODULE},
            Storage::FileSystem::{
                CreateFileW, FILE_APPEND_DATA, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, OPEN_ALWAYS, WriteFile,
            },
            System::{
                Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter},
                LibraryLoader::{
                    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                    GetModuleFileNameW, GetModuleHandleExW,
                },
            },
        },
        core::PCWSTR,
    };

    static PATH: OnceLock<Vec<u16>> = OnceLock::new();
    const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
    #[cfg(target_arch = "x86_64")]
    const STACK_OVERFLOW: u32 = 0xC000_00FD;
    /// Frames written for an exception.
    pub(super) const MAX_FRAMES: usize = 24;

    pub fn install(dir: &Path) {
        let wide: Vec<u16> = dir.join("crash.log").as_os_str().encode_wide_with_nul();
        let _ = PATH.set(wide);
        unsafe {
            SetUnhandledExceptionFilter(Some(filter));
        }
    }

    trait WideNul {
        fn encode_wide_with_nul(&self) -> Vec<u16>;
    }

    impl WideNul for std::ffi::OsStr {
        fn encode_wide_with_nul(&self) -> Vec<u16> {
            use std::os::windows::ffi::OsStrExt;
            self.encode_wide().chain(std::iter::once(0)).collect()
        }
    }

    /// A fixed buffer: nothing here allocates, the heap may be what broke.
    pub(super) struct Line<const N: usize> {
        bytes: [u8; N],
        len: usize,
    }

    impl<const N: usize> Line<N> {
        pub(super) fn new() -> Self {
            Self { bytes: [0; N], len: 0 }
        }
        pub(super) fn text(&self) -> &[u8] {
            &self.bytes[..self.len]
        }
    }

    impl<const N: usize> std::fmt::Write for Line<N> {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            let room = self.bytes.len() - self.len;
            let n = s.len().min(room);
            self.bytes[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
            self.len += n;
            Ok(())
        }
    }

    /// `address` as `module+0xoffset` (or the bare address, outside any
    /// module), without allocating. The offset is what a PDB resolves.
    pub(super) fn write_place(out: &mut impl std::fmt::Write, address: usize) {
        let mut module = HMODULE::default();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        let found = unsafe { GetModuleHandleExW(flags, PCWSTR(address as *const u16), &mut module) };
        if found.is_err() || module.is_invalid() {
            let _ = write!(out, "0x{address:X}");
            return;
        }
        let mut name = [0u16; 260];
        let len = (unsafe { GetModuleFileNameW(Some(module), &mut name) } as usize).min(name.len());
        let slash = |c: &u16| *c == u16::from(b'\\') || *c == u16::from(b'/');
        let start = name[..len].iter().rposition(slash).map_or(0, |i| i + 1);
        for c in char::decode_utf16(name[start..len].iter().copied()) {
            let _ = out.write_char(c.unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        let _ = write!(out, "+0x{:X}", address.wrapping_sub(module.0 as usize));
    }

    /// The stack from `context` (the state of the thread at the exception),
    /// one `#n module+0xoffset` line per frame, by the unwind data of each
    /// module: the frames of the code that failed, not of this handler.
    #[cfg(target_arch = "x86_64")]
    pub(super) fn write_frames(
        out: &mut impl std::fmt::Write,
        context: &windows::Win32::System::Diagnostics::Debug::CONTEXT,
    ) {
        use windows::Win32::System::Diagnostics::Debug::{RtlLookupFunctionEntry, RtlVirtualUnwind, UNW_FLAG_NHANDLER};
        // The unwinder stores the vector registers with aligned moves.
        #[repr(C, align(16))]
        struct Aligned(windows::Win32::System::Diagnostics::Debug::CONTEXT);
        let mut aligned = Aligned(*context);
        let context = &mut aligned.0;
        for i in 0..MAX_FRAMES {
            let pc = context.Rip;
            if pc == 0 {
                break;
            }
            let _ = write!(out, "    #{i} ");
            write_place(out, pc as usize);
            let _ = out.write_str("\r\n");
            let mut base = 0u64;
            let entry = unsafe { RtlLookupFunctionEntry(pc, &mut base, None) };
            if entry.is_null() {
                // A leaf function: the return address is on top of the stack.
                let Some(&ret) = (unsafe { (context.Rsp as *const u64).as_ref() }) else { break };
                context.Rip = ret;
                context.Rsp += 8;
            } else {
                let (mut data, mut frame) = (std::ptr::null_mut(), 0u64);
                unsafe {
                    RtlVirtualUnwind(UNW_FLAG_NHANDLER, base, pc, entry, context, &mut data, &mut frame, None);
                }
            }
        }
    }

    unsafe fn append(path: &[u16], text: &[u8]) {
        unsafe {
            if let Ok(file) = CreateFileW(
                PCWSTR(path.as_ptr()),
                FILE_APPEND_DATA.0,
                FILE_SHARE_READ,
                None,
                OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                None,
            ) {
                let _ = WriteFile(file, Some(text), None, None);
                let _ = windows::Win32::Foundation::CloseHandle(HANDLE(file.0));
            }
        }
    }

    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        use std::fmt::Write;
        let Some(path) = PATH.get() else { return EXCEPTION_CONTINUE_SEARCH };
        let (code, address) = unsafe {
            match info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) {
                Some(record) => (record.ExceptionCode.0 as u32, record.ExceptionAddress as usize),
                None => (0, 0),
            }
        };
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let mut line = Line::<512>::new();
        let _ = write!(
            line,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} exception v{} code 0x{code:08X} at 0x{address:X} (",
            t.wYear,
            t.wMonth,
            t.wDay,
            t.wHour,
            t.wMinute,
            t.wSecond,
            t.wMilliseconds,
            env!("CARGO_PKG_VERSION"),
        );
        write_place(&mut line, address);
        let _ = line.write_str(")\r\n");
        // The first line is on disk before the walk, which reads the stack
        // of a thread that just failed and can fail itself.
        unsafe { append(path, line.text()) };
        // A thread out of stack has no room for a copy of its context.
        #[cfg(target_arch = "x86_64")]
        if code != STACK_OVERFLOW
            && let Some(context) = unsafe { info.as_ref().and_then(|i| i.ContextRecord.as_ref()) }
        {
            let mut frames = Line::<2048>::new();
            write_frames(&mut frames, context);
            unsafe { append(path, frames.text()) };
        }
        EXCEPTION_CONTINUE_SEARCH
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/diag.rs"]
#[rustfmt::skip]
mod tests;
