//! An engine left behind by a Nea that is gone. The engine's browser process
//! holds the profile folder, and a browser process lives on while anything
//! it started still runs (an extension's native host, for one). A new Nea
//! then asks for an engine on that folder and gets no answer, ever: the
//! window stays empty and says nothing. Measured on 0.1.25, where a browser
//! process of 0.1.23 outlived its app by hours.
//!
//! When the engine does not start in time, the processes that hold the
//! profile's lock file and whose parent is gone are ended, and the start is
//! tried again. A browser process whose parent still runs belongs to a Nea
//! that runs (another window, or this one starting slowly) and is left alone.

use std::path::Path;

use windows::{
    Win32::{
        Foundation::{CloseHandle, FILETIME, STILL_ACTIVE},
        System::{
            RestartManager::{
                CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources, RmStartSession,
            },
            Threading::{
                GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
                TerminateProcess,
            },
        },
    },
    core::{HSTRING, PCWSTR, PWSTR},
};

/// What is known of the parent of a process that holds the lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parent {
    /// It runs, and it started before the holder: the holder is its own.
    Runs { started: u64 },
    /// It ended, or it cannot be opened at all.
    Gone,
}

/// Whether the holder that started at `started` is left behind. A parent
/// that started after the holder is another process with a reused ID.
pub fn is_orphan(parent: Parent, started: u64) -> bool {
    match parent {
        Parent::Gone => true,
        Parent::Runs { started: parent_started } => parent_started > started,
    }
}

/// Ends the left-behind processes that hold the profile in `engine_dir`.
/// Returns how many were ended.
pub fn end_orphans(engine_dir: &Path) -> usize {
    let lock = engine_dir.join("EBWebView").join("lockfile");
    let me = std::process::id();
    let entries = crate::bench::memory::snapshot();
    let mut ended = 0;
    for pid in holders(&lock) {
        if pid == me {
            continue;
        }
        let Some(entry) = entries.iter().find(|e| e.pid == pid) else { continue };
        let Some(started) = start_time(pid) else { continue };
        let parent = if entry.parent == me { Parent::Runs { started: 0 } } else { parent_state(entry.parent) };
        if is_orphan(parent, started) && end(pid) {
            crate::diag::log(
                crate::diag::Log::Crash,
                format!("{} engine: ended a left-behind engine process {pid}", crate::diag::stamp()),
            );
            ended += 1;
        }
    }
    ended
}

/// The processes that hold `file` open, as the Restart Manager sees them.
fn holders(file: &Path) -> Vec<u32> {
    let mut found = Vec::new();
    unsafe {
        let mut session = 0u32;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        if RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())).is_err() {
            return found;
        }
        let name = HSTRING::from(file.as_os_str());
        let names = [PCWSTR(name.as_ptr())];
        if RmRegisterResources(session, Some(&names), None, None).is_ok() {
            let mut infos = vec![RM_PROCESS_INFO::default(); 16];
            let (mut needed, mut count, mut reasons) = (0u32, infos.len() as u32, 0u32);
            if RmGetList(session, &mut needed, &mut count, Some(infos.as_mut_ptr()), &mut reasons).is_ok() {
                found.extend(infos[..count as usize].iter().map(|i| i.Process.dwProcessId));
            }
        }
        let _ = RmEndSession(session);
    }
    found
}

fn parent_state(pid: u32) -> Parent {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return Parent::Gone };
        let mut code = 0u32;
        let runs = GetExitCodeProcess(process, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let started = times(process);
        let _ = CloseHandle(process);
        match (runs, started) {
            (true, Some(started)) => Parent::Runs { started },
            _ => Parent::Gone,
        }
    }
}

fn start_time(pid: u32) -> Option<u64> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let started = times(process);
        let _ = CloseHandle(process);
        started
    }
}

fn times(process: windows::Win32::Foundation::HANDLE) -> Option<u64> {
    let (mut created, mut exited, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
    Some(((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64)
}

fn end(pid: u32) -> bool {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, pid) else { return false };
        let ended = TerminateProcess(process, 1).is_ok();
        let _ = CloseHandle(process);
        ended
    }
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/stray_engine.rs"]
#[rustfmt::skip]
mod tests;
