//! Built-in FiB Media Downloader Extension controller.
//!
//! Coordinates the toolbar Download (`↓`) button, background `yt-dlp` worker,
//! live progress bar, and Explorer reveal for YouTube Music (MP3), YouTube
//! Video (MP4), Instagram Reels, and watermark-free TikTok downloads.

use super::App;
use crate::{
    media_dl::{self, DownloadMode, FinishedItem, WorkerEvent},
    media_dl_popup::{self, MediaDlCmd, MediaDlSnapshot},
};

#[derive(Default)]
pub(super) struct MediaDlUi {
    pub(super) last_url: String,
    pub(super) downloading: bool,
    pub(super) percent: f32,
    pub(super) status: String,
    pub(super) is_error: bool,
    pub(super) finished: Vec<FinishedItem>,
    seq: u64,
}

impl App {
    pub(super) fn media_dl_tooltip(&self) -> String {
        if self.media_dl.downloading {
            format!("FiB Downloader — {:.0}%", self.media_dl.percent)
        } else {
            "FiB Media Downloader — YouTube MP3/MP4, Instagram Reels & TikTok (No Watermark)".to_string()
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
            downloading: self.media_dl.downloading,
            percent: self.media_dl.percent,
            status: self.media_dl.status.clone(),
            is_error: self.media_dl.is_error,
            finished: self.media_dl.finished.clone(),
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

    pub(super) fn on_media_dl_commands(&mut self) {
        for cmd in media_dl_popup::drain_commands() {
            match cmd {
                MediaDlCmd::Start { url, mode } => self.start_media_download(url, mode),
                MediaDlCmd::OpenFolder => media_dl::open_folder(),
                MediaDlCmd::RevealFile(path) => media_dl::reveal_file(&path),
            }
        }
    }

    fn start_media_download(&mut self, url: String, mode: DownloadMode) {
        if self.media_dl.downloading {
            self.media_dl.status = "A download is already running — wait a moment.".to_string();
            self.media_dl.is_error = false;
            self.sync_media_dl_popup();
            return;
        }
        let url = url.trim().to_string();
        if url.is_empty() {
            self.media_dl.status = "Paste a YouTube, Instagram, or TikTok link first.".to_string();
            self.media_dl.is_error = true;
            self.sync_media_dl_popup();
            return;
        }
        self.media_dl.seq = self.media_dl.seq.wrapping_add(1);
        let seq = self.media_dl.seq;
        self.media_dl.last_url = url.clone();
        self.media_dl.downloading = true;
        self.media_dl.percent = 2.0;
        self.media_dl.is_error = false;
        self.media_dl.status = format!("Starting {}…", mode.label());
        self.sync_media_dl_popup();
        self.invalidate();
        media_dl::spawn_download(self.hwnd, seq, url, mode);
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
                    self.media_dl.status = format!("Saved: {}", item.name);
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
