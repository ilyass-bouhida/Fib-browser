//! Built-in FiB Media Downloader backend.
//!
//! Downloads YouTube Music (MP3), YouTube Videos (MP4 HD), Instagram Reels,
//! and TikTok Reels (watermark-free) in the background using local `yt-dlp`
//! and `ffmpeg`, with:
//! - Custom PC folder picker (native Windows `IFileOpenDialog`, persisted)
//! - Instant Wi-Fi Phone Transfer (local HTTP file server + QR code)

use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream, UdpSocket},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::{
            Shell::{
                FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
                SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{PostMessageW, WM_APP},
        },
    },
    core::w,
};

use crate::storage;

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
pub struct PhoneShare {
    pub file_name: String,
    pub url: String,
    pub qr_size: usize,
    pub qr_dark: Vec<bool>,
}

#[derive(Clone, Debug)]
pub enum WorkerEvent {
    Progress { percent: f32, status: String },
    Done { item: FinishedItem },
    Failed { error: String },
}

static WORKER_EVENTS: Mutex<Vec<(u64, WorkerEvent)>> = Mutex::new(Vec::new());
static SHARE_GEN: AtomicU64 = AtomicU64::new(0);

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

pub fn default_media_dir() -> PathBuf {
    let base = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("Downloads").join("FiB Media");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn dir_pref_path() -> PathBuf {
    storage::shared_data_dir().join("media_dl_dir.txt")
}

pub fn load_save_dir() -> PathBuf {
    if let Ok(text) = std::fs::read_to_string(dir_pref_path()) {
        let p = PathBuf::from(text.trim());
        if !text.trim().is_empty() && (p.is_dir() || std::fs::create_dir_all(&p).is_ok()) {
            return p;
        }
    }
    default_media_dir()
}

pub fn save_save_dir(dir: &Path) {
    let pref = dir_pref_path();
    if let Some(parent) = pref.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(pref, dir.to_string_lossy().as_bytes());
}

/// Opens the native Windows Folder Picker cleanly on the UI thread with `owner`.
/// MUST be called OUTSIDE `with_app(...)` / `with_state(...)` so its modal
/// message loop never re-enters a `RefCell::borrow_mut()`.
pub fn pick_folder_modal(owner: HWND) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
        let _ = dialog.SetTitle(w!("Choose download folder for FiB"));
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const _));
        let path = PathBuf::from(path_str?);
        if path.is_dir() {
            save_save_dir(&path);
            Some(path)
        } else {
            None
        }
    }
}

pub fn open_folder(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = Command::new("explorer.exe").arg(dir).spawn();
}

pub fn reveal_file(path: &str, fallback_dir: &Path) {
    let p = Path::new(path);
    if p.exists() {
        let _ = Command::new("explorer.exe").arg(format!("/select,{}", p.display())).spawn();
    } else {
        open_folder(fallback_dir);
    }
}

/// Stops any active Wi-Fi phone transfer server.
pub fn stop_phone_share() {
    SHARE_GEN.fetch_add(1, Ordering::SeqCst);
}

/// Starts a lightweight local Wi-Fi HTTP file server for `file_path` and returns
/// a scannable QR code + URL so the user can download it straight to their phone.
pub fn start_phone_share(file_path: &str) -> Result<PhoneShare, String> {
    let p = PathBuf::from(file_path);
    if !p.is_file() {
        return Err("File no longer exists on disk.".into());
    }
    let file_name = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("media.mp4")
        .to_string();

    let lan_ip = local_lan_ip().ok_or_else(|| "Could not detect Wi-Fi / LAN IP address.".to_string())?;
    let listener = TcpListener::bind("0.0.0.0:0").map_err(|e| format!("Failed to start Wi-Fi share: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let _ = listener.set_nonblocking(true);

    let share_id = SHARE_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0u128, |d| d.as_nanos());
    let token = format!("{:08x}", ((nanos as u64) ^ (share_id.wrapping_mul(0x9E37_79B9_7F4A_7C15))) as u32);
    let url = format!("http://{lan_ip}:{port}/{token}");

    let qr = qrcode::QrCode::new(url.as_bytes()).map_err(|e| format!("QR error: {e}"))?;
    let qr_size = qr.width();
    let qr_dark: Vec<bool> = qr
        .to_colors()
        .into_iter()
        .map(|c| matches!(c, qrcode::Color::Dark))
        .collect();

    let serve_path = p.clone();
    let serve_name = file_name.clone();
    let serve_token = format!("/{token}");
    let _ = std::thread::Builder::new().name("fib-phone-share".into()).spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(600);
        while SHARE_GEN.load(Ordering::SeqCst) == share_id && Instant::now() < deadline {
            match listener.accept() {
                Ok((stream, _)) => {
                    let sp = serve_path.clone();
                    let sn = serve_name.clone();
                    let st = serve_token.clone();
                    let _ = std::thread::spawn(move || handle_http_download(stream, &sp, &sn, &st));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(80));
                }
                Err(_) => break,
            }
        }
    });

    Ok(PhoneShare { file_name, url, qr_size, qr_dark })
}

fn local_lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        return None;
    }
    Some(ip.to_string())
}

fn handle_http_download(mut stream: TcpStream, file_path: &Path, file_name: &str, expected_path: &str) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));

    let mut req_buf = [0u8; 2048];
    let n = match stream.read(&mut req_buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req = String::from_utf8_lossy(&req_buf[..n]);
    let first_line = req.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    if (method != "GET" && method != "HEAD") || !path.starts_with(expected_path) {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }

    let mut file = match File::open(file_path) {
        Ok(f) => f,
        Err(_) => {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let lower = file_name.to_ascii_lowercase();
    let mime = if lower.ends_with(".mp3") {
        "audio/mpeg"
    } else if lower.ends_with(".mp4") {
        "video/mp4"
    } else {
        "application/octet-stream"
    };
    let safe_name: String = file_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') { c } else { '_' })
        .collect();

    let header = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: {mime}\r\n\
         Content-Disposition: attachment; filename=\"{safe_name}\"\r\n\
         Content-Length: {len}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n"
    );
    if stream.write_all(header.as_bytes()).is_err() || method == "HEAD" {
        return;
    }

    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(read) => {
                if stream.write_all(&buf[..read]).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = stream.flush();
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

fn find_in_winget_packages(exe_name: &str) -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let links = PathBuf::from(&local).join("Microsoft").join("WinGet").join("Links").join(exe_name);
    if links.is_file() {
        return Some(links);
    }
    let pkgs = PathBuf::from(&local).join("Microsoft").join("WinGet").join("Packages");
    let entries = std::fs::read_dir(pkgs).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let direct = p.join(exe_name);
        if direct.is_file() {
            return Some(direct);
        }
        if let Ok(sub) = std::fs::read_dir(&p) {
            for s in sub.flatten() {
                let sp = s.path();
                if sp.is_dir() {
                    let bin = sp.join("bin").join(exe_name);
                    if bin.is_file() {
                        return Some(bin);
                    }
                    let flat = sp.join(exe_name);
                    if flat.is_file() {
                        return Some(flat);
                    }
                }
            }
        }
    }
    None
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
    if let Some(found) = find_in_winget_packages("yt-dlp.exe") {
        return found;
    }
    PathBuf::from("yt-dlp")
}

/// Builds an enriched `PATH` containing WinGet's `yt-dlp`, `ffmpeg`, and `deno`
/// directories so downloads work even when FiB is launched from Explorer or an
/// older terminal session.
fn enriched_path() -> String {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for tool in ["ffmpeg.exe", "deno.exe", "yt-dlp.exe"] {
        if let Some(p) = find_in_winget_packages(tool)
            && let Some(parent) = p.parent()
            && !dirs.iter().any(|d| d == parent)
        {
            dirs.push(parent.to_path_buf());
        }
    }
    let existing = std::env::var("PATH").unwrap_or_default();
    if dirs.is_empty() {
        return existing;
    }
    let prefix: Vec<String> = dirs.into_iter().map(|d| d.to_string_lossy().to_string()).collect();
    format!("{};{existing}", prefix.join(";"))
}

/// Spawns a background download using local `yt-dlp` (+ `ffmpeg` for MP3/merge)
/// into the user's chosen `save_dir`.
pub fn spawn_download(owner: HWND, seq: u64, url: String, mode: DownloadMode, save_dir: PathBuf) {
    let owner_raw = owner.0 as isize;
    let _ = std::thread::Builder::new().name("fib-media-dl".into()).spawn(move || {
        run_download(owner_raw, seq, &url, mode, &save_dir);
    });
}

fn run_download(owner_raw: isize, seq: u64, url: &str, mode: DownloadMode, dir: &Path) {
    let url = url.trim();
    if url.is_empty() || (!url.starts_with("http://") && !url.starts_with("https://")) {
        push_event(
            owner_raw,
            seq,
            WorkerEvent::Failed { error: "Paste a valid YouTube, Instagram, or TikTok link.".into() },
        );
        return;
    }

    let _ = std::fs::create_dir_all(dir);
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
        .env("PATH", enriched_path())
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

    if let Some(out) = stdout {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if let Some(dest) = parse_destination(trimmed) {
                last_dest = dest;
            }
            if let Some(pct) = parse_percent(trimmed) {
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
                newest_file_in(dir).unwrap_or_else(|| dir.to_string_lossy().to_string())
            };
            let name = Path::new(&final_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Downloaded file")
                .to_string();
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
