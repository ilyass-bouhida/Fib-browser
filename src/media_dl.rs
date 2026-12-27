//! Built-in FiB Media Downloader backend.
//!
//! Downloads YouTube Music (MP3), YouTube Videos (MP4 HD), Instagram Reels,
//! and TikTok Reels (watermark-free) in the background using local `yt-dlp`
//! and `ffmpeg`, saving to `%USERPROFILE%\Downloads\FiB Media` with 0 extra
//! browser processes.

use std::{
    io::{BufRead, BufReader},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Posted when the background download worker reports progress or completion.
pub const WM_APP_MEDIA_DL_UPDATE: u32 = WM_APP + 170;
/// Posted by the Media Downloader extension popup to invoke a command.
pub const WM_APP_MEDIA_DL_CMD: u32 = WM_APP + 171;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadMode {
    MusicMp3,
    VideoMp4,
    ReelNoWatermark,
}

impl DownloadMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::MusicMp3 => "Music MP3",
            Self::VideoMp4 => "Video MP4",
            Self::ReelNoWatermark => "Reel / TikTok",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FinishedItem {
    pub name: String,
    pub path: String,
    pub mode_label: String,
}

#[derive(Clone, Debug)]
pub enum WorkerEvent {
    Progress { percent: f32, status: String },
    Done { item: FinishedItem },
    Failed { error: String },
}

static WORKER_EVENTS: Mutex<Vec<(u64, WorkerEvent)>> = Mutex::new(Vec::new());

pub fn drain_worker_events() -> Vec<(u64, WorkerEvent)> {
    WORKER_EVENTS.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
}

fn push_event(owner_raw: isize, seq: u64, ev: WorkerEvent) {
    if let Ok(mut q) = WORKER_EVENTS.lock() {
        q.push((seq, ev));
    }
    unsafe {
        let _ = PostMessageW(Some(HWND(owner_raw as *mut _)), WM_APP_MEDIA_DL_UPDATE, WPARAM(0), LPARAM(0));
    }
}

pub fn media_dir() -> PathBuf {
    let base = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("Downloads").join("FiB Media");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn open_folder() {
    let dir = media_dir();
    let _ = Command::new("explorer.exe").arg(dir).spawn();
}

pub fn reveal_file(path: &str) {
    let p = Path::new(path);
    if p.exists() {
        let _ = Command::new("explorer.exe").arg(format!("/select,{}", p.display())).spawn();
    } else {
        open_folder();
    }
}

pub fn detect_platform(url: &str) -> &'static str {
    let lower = url.to_ascii_lowercase();
    if lower.contains("youtube.com/shorts/") {
        "YouTube Shorts"
    } else if lower.contains("youtube.com") || lower.contains("youtu.be") || lower.contains("music.youtube.com") {
        "YouTube"
    } else if lower.contains("instagram.com") {
        "Instagram Reel"
    } else if lower.contains("tiktok.com") {
        "TikTok (No Watermark)"
    } else {
        "Media Link"
    }
}

pub fn is_supported_media_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("youtube.com/watch")
        || lower.contains("youtube.com/shorts/")
        || lower.contains("youtu.be/")
        || lower.contains("music.youtube.com")
        || lower.contains("instagram.com/reel")
        || lower.contains("instagram.com/p/")
        || lower.contains("tiktok.com/")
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

/// Spawns a background download using local `yt-dlp` (+ `ffmpeg` for MP3/merge).
pub fn spawn_download(owner: HWND, seq: u64, url: String, mode: DownloadMode) {
    let owner_raw = owner.0 as isize;
    let _ = std::thread::Builder::new().name("fib-media-dl".into()).spawn(move || {
        run_download(owner_raw, seq, &url, mode);
    });
}

fn run_download(owner_raw: isize, seq: u64, url: &str, mode: DownloadMode) {
    let url = url.trim();
    if url.is_empty() || (!url.starts_with("http://") && !url.starts_with("https://")) {
        push_event(
            owner_raw,
            seq,
            WorkerEvent::Failed { error: "Paste a valid YouTube, Instagram, or TikTok link.".into() },
        );
        return;
    }

    let dir = media_dir();
    let template = dir.join("%(title).80s.%(ext)s").to_string_lossy().to_string();
    let platform = detect_platform(url);
    push_event(
        owner_raw,
        seq,
        WorkerEvent::Progress { percent: 3.0, status: format!("Connecting to {platform}…") },
    );

    let mut args: Vec<String> = vec![
        "--newline".into(),
        "--no-playlist".into(),
        "--no-warnings".into(),
        "--restrict-filenames".into(),
        "-o".into(),
        template,
    ];

    match mode {
        DownloadMode::MusicMp3 => {
            args.extend([
                "-x".into(),
                "--audio-format".into(),
                "mp3".into(),
                "--audio-quality".into(),
                "0".into(),
                "--embed-metadata".into(),
            ]);
        }
        DownloadMode::VideoMp4 => {
            args.extend([
                "-f".into(),
                "bv*[height<=1080][ext=mp4]+ba[ext=m4a]/b[ext=mp4]/bv*[height<=1080]+ba/b".into(),
                "--merge-output-format".into(),
                "mp4".into(),
            ]);
        }
        DownloadMode::ReelNoWatermark => {
            // yt-dlp's TikTok extractor fetches the clean watermark-free stream
            // by default; Instagram Reels download as clean MP4 with audio.
            args.extend([
                "-f".into(),
                "bv*[ext=mp4]+ba[ext=m4a]/b[ext=mp4]/b".into(),
                "--merge-output-format".into(),
                "mp4".into(),
            ]);
        }
    }
    args.push(url.to_string());

    let mut child = match Command::new(yt_dlp_binary())
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            push_event(
                owner_raw,
                seq,
                WorkerEvent::Failed {
                    error: format!("yt-dlp not found ({e}). Install: winget install yt-dlp.yt-dlp"),
                },
            );
            return;
        }
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    // Drain stderr on a helper thread so pipes never deadlock and we capture error messages.
    let err_handle = std::thread::spawn(move || {
        let mut last_err = String::new();
        if let Some(err) = stderr {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let t = line.trim();
                if !t.is_empty() {
                    last_err = t.to_string();
                }
            }
        }
        last_err
    });

    let mut last_dest = String::new();
    let mut last_pct: f32 = 3.0;

    if let Some(out) = stdout {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if let Some(dest) = parse_destination(trimmed) {
                last_dest = dest;
            }
            if let Some(pct) = parse_percent(trimmed) {
                last_pct = pct;
                push_event(
                    owner_raw,
                    seq,
                    WorkerEvent::Progress {
                        percent: pct,
                        status: format!("Downloading {} — {:.0}%", mode.label(), pct),
                    },
                );
            } else if trimmed.starts_with("[ExtractAudio]") {
                push_event(
                    owner_raw,
                    seq,
                    WorkerEvent::Progress { percent: 94.0, status: "Converting to MP3…".into() },
                );
            } else if trimmed.starts_with("[Merger]") {
                push_event(
                    owner_raw,
                    seq,
                    WorkerEvent::Progress { percent: 95.0, status: "Merging HD video + audio…".into() },
                );
            }
        }
    }

    let status = child.wait();
    let stderr_last = err_handle.join().unwrap_or_default();

    match status {
        Ok(s) if s.success() => {
            let final_path = if !last_dest.is_empty() {
                last_dest
            } else {
                newest_file_in(&dir).unwrap_or_else(|| dir.to_string_lossy().to_string())
            };
            let name = Path::new(&final_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Downloaded file")
                .to_string();
            let _ = last_pct;
            push_event(
                owner_raw,
                seq,
                WorkerEvent::Done {
                    item: FinishedItem { name, path: final_path, mode_label: mode.label().to_string() },
                },
            );
        }
        Ok(_) => {
            let msg = if stderr_last.is_empty() {
                "Download failed. Check the link or make sure it's public.".to_string()
            } else {
                stderr_last.trim_start_matches("ERROR:").trim().chars().take(120).collect()
            };
            push_event(owner_raw, seq, WorkerEvent::Failed { error: msg });
        }
        Err(e) => {
            push_event(owner_raw, seq, WorkerEvent::Failed { error: format!("Download error: {e}") });
        }
    }
}

fn parse_percent(line: &str) -> Option<f32> {
    if !line.starts_with("[download]") {
        return None;
    }
    let pct_pos = line.find('%')?;
    let before = &line[..pct_pos];
    let token = before.split_whitespace().next_back()?;
    token.parse::<f32>().ok().map(|v| v.clamp(0.0, 100.0))
}

fn parse_destination(line: &str) -> Option<String> {
    if let Some(rest) = line.strip_prefix("[ExtractAudio] Destination:") {
        return Some(rest.trim().to_string());
    }
    if let Some(rest) = line.strip_prefix("[download] Destination:") {
        return Some(rest.trim().to_string());
    }
    if let Some(rest) = line.strip_prefix("[Merger] Merging formats into \"") {
        return Some(rest.trim_end_matches('"').trim().to_string());
    }
    if let Some(rest) = line.strip_prefix("[download] ")
        && let Some(path) = rest.strip_suffix(" has already been downloaded")
    {
        return Some(path.trim().to_string());
    }
    None
}

fn newest_file_in(dir: &Path) -> Option<String> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path().to_string_lossy().to_string())
}
