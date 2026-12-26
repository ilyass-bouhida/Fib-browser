//! Built-in ad-free YouTube playlist music player backend.
//!
//! Fetches YouTube playlist tracks via `yt-dlp --flat-playlist`, resolves direct
//! ad-free M4A/AAC audio streams (`itag 140 / bestaudio[ext=m4a]`), and plays
//! them headlessly using Windows Media Foundation (`IMFMediaEngine`) with ~10 MB
//! RAM and zero browser tabs or ads.

use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::Command,
    sync::Once,
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        Media::MediaFoundation::{
            CLSID_MFMediaEngineClassFactory, IMFMediaEngine, IMFMediaEngineClassFactory, IMFMediaEngineNotify,
            IMFMediaEngineNotify_Impl, MF_MEDIA_ENGINE_AUDIOONLY, MF_MEDIA_ENGINE_CALLBACK, MF_VERSION,
            MFCreateAttributes, MFSTARTUP_LITE, MFStartup,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
    core::{BSTR, Result, implement},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Posted when `IMFMediaEngine` fires an audio playback event (`wparam` = event code).
pub const WM_APP_MUSIC_EVENT: u32 = WM_APP + 150;
/// Posted when background playlist loading completes.
pub const WM_APP_MUSIC_PLAYLIST: u32 = WM_APP + 151;
/// Posted when background audio stream URL resolution completes.
pub const WM_APP_MUSIC_TRACK_URL: u32 = WM_APP + 152;
/// Posted by the music extension popup to invoke a player command.
pub const WM_APP_MUSIC_CMD: u32 = WM_APP + 153;

#[derive(Clone, Debug)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration: String,
}

static MF_INIT: Once = Once::new();

fn ensure_mf() {
    MF_INIT.call_once(|| unsafe {
        let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
    });
}

fn yt_dlp_binary() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join("yt-dlp.exe");
        if beside.is_file() {
            return beside;
        }
    }
    PathBuf::from("yt-dlp")
}

/// Fetches all tracks from a YouTube playlist URL (or a single YouTube video URL).
pub fn fetch_playlist(url: &str) -> std::result::Result<Vec<Track>, String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("Paste a YouTube playlist or video link first.".into());
    }
    let output = Command::new(yt_dlp_binary())
        .args([
            "--flat-playlist",
            "--no-warnings",
            "--ignore-errors",
            "--playlist-end",
            "100",
            "--print",
            "%(id)s\t%(title)s\t%(uploader)s\t%(duration_string)s",
            url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("yt-dlp not found ({e}). Install with: winget install yt-dlp.yt-dlp"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut tracks = Vec::new();
    for line in stdout.lines() {
        let mut parts = line.split('\t');
        let id = parts.next().unwrap_or("").trim();
        let title = parts.next().unwrap_or("").trim();
        let artist = parts.next().unwrap_or("").trim();
        let duration = parts.next().unwrap_or("").trim();
        if id.len() == 11 && !title.is_empty() && title != "[Deleted video]" && title != "[Private video]" {
            let clean_artist = if artist.is_empty() || artist == "NA" { "" } else { artist };
            let clean_dur = if duration.is_empty() || duration == "NA" { "" } else { duration };
            tracks.push(Track {
                id: id.to_string(),
                title: title.to_string(),
                artist: clean_artist.to_string(),
                duration: clean_dur.to_string(),
            });
        }
    }
    if tracks.is_empty() {
        let err = String::from_utf8_lossy(&output.stderr);
        let msg = err.lines().next().unwrap_or("No playable tracks found in that link.").trim();
        return Err(msg.to_string());
    }
    Ok(tracks)
}

/// Resolves a direct, ad-free M4A/AAC audio stream URL for `video_id`.
pub fn resolve_audio(video_id: &str) -> std::result::Result<String, String> {
    let watch_url = format!("https://www.youtube.com/watch?v={video_id}");
    let output = Command::new(yt_dlp_binary())
        .args([
            "--no-playlist",
            "--no-warnings",
            "-f",
            "140/bestaudio[ext=m4a]/bestaudio[ext=mp4]/18/b",
            "-g",
            &watch_url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("yt-dlp error: {e}"))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(err.lines().next().unwrap_or("Could not extract audio stream").trim().to_string());
    }
    let stream_url = String::from_utf8_lossy(&output.stdout).lines().next().unwrap_or("").trim().to_string();
    if !stream_url.starts_with("http") {
        return Err("No audio stream URL returned.".into());
    }
    Ok(stream_url)
}

#[implement(IMFMediaEngineNotify)]
struct AudioNotify {
    owner: isize,
}

impl IMFMediaEngineNotify_Impl for AudioNotify_Impl {
    fn EventNotify(&self, event: u32, _param1: usize, _param2: u32) -> Result<()> {
        unsafe {
            let owner = HWND(self.owner as *mut _);
            let _ = PostMessageW(Some(owner), WM_APP_MUSIC_EVENT, WPARAM(event as usize), LPARAM(0));
        }
        Ok(())
    }
}

/// Headless audio-only Windows Media Foundation player (no video window, ~10 MB RAM).
pub struct AudioEngine {
    engine: IMFMediaEngine,
}

impl AudioEngine {
    pub fn new(owner: HWND) -> Result<Self> {
        ensure_mf();
        let engine: IMFMediaEngine = unsafe {
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 2)?;
            let attrs = attrs.ok_or_else(|| windows::core::Error::from_thread())?;
            let notify: IMFMediaEngineNotify = AudioNotify { owner: owner.0 as isize }.into();
            attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            factory.CreateInstance(MF_MEDIA_ENGINE_AUDIOONLY.0 as u32, &attrs)?
        };
        Ok(Self { engine })
    }

    pub fn play_url(&self, url: &str) -> Result<()> {
        unsafe {
            let bstr = BSTR::from(url);
            self.engine.SetSource(&bstr)?;
            self.engine.Load()?;
            self.engine.Play()?;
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

    pub fn set_volume(&self, v: f64) {
        unsafe {
            let _ = self.engine.SetVolume(v.clamp(0.0, 1.0));
        }
    }

    pub fn set_muted(&self, muted: bool) {
        unsafe {
            let _ = self.engine.SetMuted(muted);
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}
