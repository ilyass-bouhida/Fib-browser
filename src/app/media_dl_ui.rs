//! Built-in FiB Media Downloader Extension controller.
//!
//! Coordinates the toolbar Download (`↓`) button, Settings-synced default
//! folder and deadlock-free modal "Ask where to save" folder picker, background
//! `yt-dlp` worker, live progress bar, Explorer reveal, and Wi-Fi QR transfer.

use std::path::PathBuf;

use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::SetForegroundWindow};

use super::App;
use crate::{
    media_dl::{self, DownloadMode, FinishedItem, PhoneShare, WorkerEvent},
    media_dl_popup::{self, MediaDlCmd, MediaDlSnapshot},
};

pub(super) enum PendingPick {
    SetDefaultDir,
    StartDownload { url: String, mode: DownloadMode },
}

pub(super) struct MediaDlUi {
    pub(super) last_url: String,
    pub(super) save_dir: PathBuf,
    pub(super) downloading: bool,
    pub(super) percent: f32,
    pub(super) status: String,
    pub(super) is_error: bool,
    pub(super) finished: Vec<FinishedItem>,
    pub(super) phone_share: Option<PhoneShare>,
    seq: u64,
}

impl Default for MediaDlUi {
    fn default() -> Self {
        Self {
            last_url: String::new(),
            save_dir: media_dl::load_save_dir(),
            downloading: false,
            percent: 0.0,
            status: String::new(),
            is_error: false,
            finished: Vec::new(),
            phone_share: None,
            seq: 0,
        }
    }
}

impl App {
    pub(super) fn effective_download_dir(&self) -> PathBuf {
        let s = self.settings.download_dir.trim();
        if !s.is_empty() {
            PathBuf::from(s)
        } else {
            self.media_dl.save_dir.clone()
        }
    }

    pub(super) fn sync_media_dl_from_settings(&mut self) {
        let s = self.settings.download_dir.trim();
        if !s.is_empty() {
            self.media_dl.save_dir = PathBuf::from(s);
        }
        self.sync_media_dl_popup();
    }

    pub(super) fn media_dl_tooltip(&self) -> String {
        if self.media_dl.downloading {
            format!("FiB Downloader — {:.0}%", self.media_dl.percent)
        } else {
            "FiB Media Downloader — YouTube MP3/MP4, IG Reels, TikTok (PC or Phone)".to_string()
        }
    }

    pub(super) fn media_dl_snapshot(&self) -> MediaDlSnapshot {
        let current_tab_url = self
            .tabs
            .active_tab()
            .map(|t| t.url.clone())
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .unwrap_or_default();
        MediaDlSnapshot {
            current_tab_url,
            last_url: self.media_dl.last_url.clone(),
            save_dir: self.effective_download_dir().to_string_lossy().to_string(),
            ask_every_time: self.settings.ask_where_to_save,
            downloading: self.media_dl.downloading,
            percent: self.media_dl.percent,
            status: self.media_dl.status.clone(),
            is_error: self.media_dl.is_error,
            finished: self.media_dl.finished.clone(),
            phone_share: self.media_dl.phone_share.clone(),
        }
    }

    fn sync_media_dl_popup(&self) {
        media_dl_popup::update_snapshot(self.media_dl_snapshot());
    }

    pub(super) fn open_media_dl_popup(&mut self) {
        let anchor = self.layout.media_dl.win();
        let snap = self.media_dl_snapshot();
        let _ = media_dl_popup::open(self.hwnd, anchor, self.palette, self.scale, snap);
    }

    /// Processes queued commands from `media_dl_popup`. If a Windows Folder Picker
    /// is needed, returns `Some((owner_hwnd, PendingPick))` so `wnd_proc` can run
    /// the modal dialog OUTSIDE `with_app(...)` with zero deadlock.
    pub(super) fn on_media_dl_commands(&mut self) -> Option<(HWND, PendingPick)> {
        for cmd in media_dl_popup::drain_commands() {
            match cmd {
                MediaDlCmd::Start { url, mode } => {
                    if let Some(pick) = self.start_media_download(url, mode) {
                        return Some((self.hwnd, pick));
                    }
                }
                MediaDlCmd::ToggleAskEveryTime => {
                    self.settings.ask_where_to_save = !self.settings.ask_where_to_save;
                    self.save_settings();
                    crate::download_watch::sync_prefs(&self.settings.download_dir, self.settings.ask_where_to_save);
                    crate::settings_window::sync(&self.settings);
                    self.media_dl.status = if self.settings.ask_where_to_save {
                        "Ask where to save: ON (you pick the folder on each download)".to_string()
                    } else {
                        format!("Ask where to save: OFF (saves to {})", self.effective_download_dir().display())
                    };
                    self.media_dl.is_error = false;
                    self.sync_media_dl_popup();
                }
                MediaDlCmd::ChooseFolder => {
                    media_dl_popup::close_if_open();
                    return Some((self.hwnd, PendingPick::SetDefaultDir));
                }
                MediaDlCmd::OpenFolder => media_dl::open_folder(&self.effective_download_dir()),
                MediaDlCmd::RevealFile(path) => media_dl::reveal_file(&path, &self.effective_download_dir()),
                MediaDlCmd::ShareToPhone(path) => match media_dl::start_phone_share(&path) {
                    Ok(share) => {
                        self.media_dl.phone_share = Some(share);
                        self.media_dl.is_error = false;
                        self.sync_media_dl_popup();
                    }
                    Err(e) => {
                        self.media_dl.status = e;
                        self.media_dl.is_error = true;
                        self.sync_media_dl_popup();
                    }
                },
                MediaDlCmd::ClosePhoneShare => {
                    media_dl::stop_phone_share();
                    self.media_dl.phone_share = None;
                    self.sync_media_dl_popup();
                }
            }
        }
        None
    }

    pub(super) fn finish_media_dl_pick(&mut self, pending: PendingPick, picked: Option<PathBuf>) {
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }
        match (pending, picked) {
            (PendingPick::SetDefaultDir, Some(dir)) => {
                self.media_dl.save_dir = dir.clone();
                self.settings.download_dir = dir.to_string_lossy().to_string();
                self.save_settings();
                crate::download_watch::sync_prefs(&self.settings.download_dir, self.settings.ask_where_to_save);
                crate::settings_window::sync(&self.settings);
                self.media_dl.status = format!("Default folder set to {}", dir.display());
                self.media_dl.is_error = false;
                self.open_media_dl_popup();
            }
            (PendingPick::SetDefaultDir, None) => {
                self.open_media_dl_popup();
            }
            (PendingPick::StartDownload { url, mode }, Some(dir)) => {
                self.media_dl.save_dir = dir.clone();
                self.launch_media_download(url, mode, dir, true);
            }
            (PendingPick::StartDownload { .. }, None) => {
                self.media_dl.status = "Download cancelled.".to_string();
                self.media_dl.is_error = false;
                self.open_media_dl_popup();
            }
        }
    }

    fn start_media_download(&mut self, url: String, mode: DownloadMode) -> Option<PendingPick> {
        if self.media_dl.downloading {
            self.media_dl.status = "A download is already running — wait a moment.".to_string();
            self.media_dl.is_error = false;
            self.sync_media_dl_popup();
            return None;
        }
        let url = url.trim().to_string();
        if url.is_empty() {
            self.media_dl.status = "Paste a YouTube, Instagram, or TikTok link first.".to_string();
            self.media_dl.is_error = true;
            self.sync_media_dl_popup();
            return None;
        }

        if self.settings.ask_where_to_save {
            media_dl_popup::close_if_open();
            self.media_dl.last_url = url.clone();
            return Some(PendingPick::StartDownload { url, mode });
        }

        let dir = self.effective_download_dir();
        self.launch_media_download(url, mode, dir, false);
        None
    }

    fn launch_media_download(&mut self, url: String, mode: DownloadMode, target_dir: PathBuf, reopen_popup: bool) {
        self.media_dl.seq = self.media_dl.seq.wrapping_add(1);
        let seq = self.media_dl.seq;
        self.media_dl.last_url = url.clone();
        self.media_dl.downloading = true;
        self.media_dl.percent = 2.0;
        self.media_dl.is_error = false;
        self.media_dl.status = format!("Starting {}…", mode.label());
        if reopen_popup {
            self.open_media_dl_popup();
        } else {
            self.sync_media_dl_popup();
        }
        self.invalidate();
        media_dl::spawn_download(self.hwnd, seq, url, mode, target_dir);
    }

    pub(super) fn on_media_dl_update(&mut self) {
        let mut repaint_toolbar = false;
        for (seq, ev) in media_dl::drain_worker_events() {
            if seq != self.media_dl.seq {
                continue;
            }
            match ev {
                WorkerEvent::Progress { percent, status } => {
                    self.media_dl.percent = percent;
                    self.media_dl.status = status;
                    self.media_dl.is_error = false;
                }
                WorkerEvent::Done { item } => {
                    self.media_dl.downloading = false;
                    self.media_dl.percent = 100.0;
                    self.media_dl.is_error = false;
                    self.media_dl.status = format!("Saved: {} — click Phone for QR!", item.name);
                    self.media_dl.finished.insert(0, item);
                    if self.media_dl.finished.len() > 25 {
                        self.media_dl.finished.truncate(25);
                    }
                    repaint_toolbar = true;
                }
                WorkerEvent::Failed { error } => {
                    self.media_dl.downloading = false;
                    self.media_dl.percent = 0.0;
                    self.media_dl.is_error = true;
                    self.media_dl.status = error;
                    repaint_toolbar = true;
                }
            }
        }
        self.sync_media_dl_popup();
        if repaint_toolbar {
            self.invalidate();
        }
    }
}
