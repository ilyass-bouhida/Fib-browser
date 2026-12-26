//! Built-in FiB Music Extension controller.
//!
//! Manages playlist loading, ad-free audio stream resolution, headless Windows
//! Media Foundation playback, auto-advance (normal / shuffle / repeat), and
//! live state sync with `music_popup`.

use std::sync::Mutex;

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Media::MediaFoundation::{
        MF_MEDIA_ENGINE_EVENT_ENDED, MF_MEDIA_ENGINE_EVENT_ERROR, MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA,
        MF_MEDIA_ENGINE_EVENT_PAUSE, MF_MEDIA_ENGINE_EVENT_PLAYING, MF_MEDIA_ENGINE_EVENT_TIMEUPDATE,
    },
    UI::WindowsAndMessaging::PostMessageW,
};

use super::App;
use crate::{
    music::{self, AudioEngine, Track, WM_APP_MUSIC_PLAYLIST, WM_APP_MUSIC_TRACK_URL},
    music_popup::{self, MusicCmd, MusicSnapshot},
};

static PLAYLIST_RESULT: Mutex<Option<(u64, String, Result<Vec<Track>, String>)>> = Mutex::new(None);
static TRACK_URL_RESULT: Mutex<Option<(u64, usize, Result<String, String>)>> = Mutex::new(None);

pub(super) struct MusicUi {
    pub(super) playlist_url: String,
    pub(super) status: String,
    pub(super) tracks: Vec<Track>,
    pub(super) current: Option<usize>,
    pub(super) playing: bool,
    pub(super) shuffle: bool,
    pub(super) repeat: bool,
    pub(super) volume: u8,
    playlist_gen: u64,
    track_gen: u64,
    rng_state: u64,
    engine: Option<AudioEngine>,
}

impl Default for MusicUi {
    fn default() -> Self {
        Self {
            playlist_url: String::new(),
            status: String::new(),
            tracks: Vec::new(),
            current: None,
            playing: false,
            shuffle: false,
            repeat: false,
            volume: 100,
            playlist_gen: 0,
            track_gen: 0,
            rng_state: 0x9E37_79B9_7F4A_7C15,
            engine: None,
        }
    }
}

impl MusicUi {
    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        x
    }
}

impl App {
    pub(super) fn music_tooltip(&self) -> String {
        if let Some(i) = self.music.current
            && let Some(t) = self.music.tracks.get(i)
        {
            let state = if self.music.playing { "Playing" } else { "Paused" };
            format!("FiB Music ({state}): {}", t.title)
        } else {
            "FiB Music — Ad-free YouTube playlist player".to_string()
        }
    }

    pub(super) fn music_snapshot(&self) -> MusicSnapshot {
        let (cur, dur) = self
            .music
            .engine
            .as_ref()
            .map_or((0.0, 0.0), |e| (e.current_time(), e.duration()));
        MusicSnapshot {
            playlist_url: self.music.playlist_url.clone(),
            status: self.music.status.clone(),
            tracks: self.music.tracks.clone(),
            current: self.music.current,
            playing: self.music.playing,
            shuffle: self.music.shuffle,
            repeat: self.music.repeat,
            volume: self.music.volume,
            current_secs: cur,
            duration_secs: dur,
        }
    }

    fn sync_music_popup(&self) {
        music_popup::update_snapshot(self.music_snapshot());
    }

    pub(super) fn open_music_popup(&mut self) {
        let anchor = self.layout.music.win();
        let snap = self.music_snapshot();
        let _ = music_popup::open(self.hwnd, anchor, self.palette, self.scale, snap);
    }

    pub(super) fn on_music_commands(&mut self) {
        for cmd in music_popup::drain_commands() {
            match cmd {
                MusicCmd::LoadPlaylist(url) => self.music_load_playlist(url),
                MusicCmd::TogglePlay => self.music_toggle_play(),
                MusicCmd::Prev => self.music_prev(),
                MusicCmd::Next => self.music_next(),
                MusicCmd::ToggleShuffle => {
                    self.music.shuffle = !self.music.shuffle;
                    self.sync_music_popup();
                }
                MusicCmd::ToggleRepeat => {
                    self.music.repeat = !self.music.repeat;
                    self.sync_music_popup();
                }
                MusicCmd::PlayTrack(idx) => self.music_play_index(idx),
                MusicCmd::Seek(secs) => {
                    if let Some(eng) = &self.music.engine {
                        eng.seek(secs);
                    }
                    self.sync_music_popup();
                }
                MusicCmd::SetVolume(vol) => {
                    self.music.volume = vol.min(100);
                    self.music_apply_volume();
                    self.sync_music_popup();
                }
            }
        }
    }

    fn music_apply_volume(&self) {
        if let Some(eng) = &self.music.engine {
            let eff = (self.music.volume as f64 / 100.0) * (self.sound.volume as f64 / 100.0);
            eng.set_volume(eff);
            eng.set_muted(self.sound.muted || self.music.volume == 0);
        }
    }

    pub(super) fn sync_music_with_window_sound(&self) {
        self.music_apply_volume();
    }

    fn music_load_playlist(&mut self, url: String) {
        self.music.playlist_gen = self.music.playlist_gen.wrapping_add(1);
        let seq = self.music.playlist_gen;
        self.music.playlist_url = url.clone();
        self.music.status = "Loading playlist…".to_string();
        self.sync_music_popup();

        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::Builder::new()
            .name("fib-music-list".into())
            .spawn(move || {
                let res = music::fetch_playlist(&url);
                if let Ok(mut slot) = PLAYLIST_RESULT.lock() {
                    *slot = Some((seq, url, res));
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_MUSIC_PLAYLIST, WPARAM(0), LPARAM(0));
                }
            })
            .ok();
    }

    pub(super) fn on_music_playlist_loaded(&mut self) {
        let Some((seq, _url, result)) = PLAYLIST_RESULT.lock().ok().and_then(|mut s| s.take()) else {
            return;
        };
        if seq != self.music.playlist_gen {
            return;
        }
        match result {
            Ok(tracks) => {
                self.music.tracks = tracks;
                self.music.status.clear();
                self.music_play_index(0);
            }
            Err(err) => {
                self.music.status = err;
                self.sync_music_popup();
            }
        }
    }

    fn music_play_index(&mut self, idx: usize) {
        let Some(track) = self.music.tracks.get(idx).cloned() else { return };
        self.music.track_gen = self.music.track_gen.wrapping_add(1);
        let seq = self.music.track_gen;
        self.music.current = Some(idx);
        self.music.playing = false;
        self.music.status = format!("Loading track {} / {}…", idx + 1, self.music.tracks.len());
        if let Some(eng) = &self.music.engine {
            eng.pause();
        }
        self.sync_music_popup();
        self.invalidate();

        let vid = track.id;
        let hwnd_raw = self.hwnd.0 as isize;
        std::thread::Builder::new()
            .name("fib-music-track".into())
            .spawn(move || {
                let res = music::resolve_audio(&vid);
                if let Ok(mut slot) = TRACK_URL_RESULT.lock() {
                    *slot = Some((seq, idx, res));
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_MUSIC_TRACK_URL, WPARAM(0), LPARAM(0));
                }
            })
            .ok();
    }

    pub(super) fn on_music_track_resolved(&mut self) {
        let Some((seq, idx, result)) = TRACK_URL_RESULT.lock().ok().and_then(|mut s| s.take()) else {
            return;
        };
        if seq != self.music.track_gen {
            return;
        }
        match result {
            Ok(stream_url) => {
                if self.music.engine.is_none() {
                    match AudioEngine::new(self.hwnd) {
                        Ok(eng) => self.music.engine = Some(eng),
                        Err(e) => {
                            self.music.status = format!("Audio engine error: {e}");
                            self.sync_music_popup();
                            return;
                        }
                    }
                }
                self.music_apply_volume();
                if let Some(eng) = &self.music.engine {
                    if let Err(e) = eng.play_url(&stream_url) {
                        self.music.status = format!("Playback error: {e}");
                    } else {
                        self.music.current = Some(idx);
                        self.music.playing = true;
                        self.music.status.clear();
                    }
                }
            }
            Err(err) => {
                self.music.status = format!("Skipped track ({err})");
                if idx + 1 < self.music.tracks.len() {
                    self.music_play_index(idx + 1);
                    return;
                }
            }
        }
        self.sync_music_popup();
        self.invalidate();
    }

    pub(super) fn on_music_event(&mut self, event: u32) {
        if event == MF_MEDIA_ENGINE_EVENT_PLAYING.0 as u32 {
            self.music.playing = true;
            self.music.status.clear();
            self.invalidate();
        } else if event == MF_MEDIA_ENGINE_EVENT_PAUSE.0 as u32 {
            self.music.playing = false;
            self.invalidate();
        } else if event == MF_MEDIA_ENGINE_EVENT_ENDED.0 as u32 {
            self.music.playing = false;
            if self.music.repeat {
                if let Some(i) = self.music.current {
                    self.music_play_index(i);
                }
            } else {
                self.music_next();
            }
            return;
        } else if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.music.playing = false;
            self.music.status = "Audio stream error — skipping…".to_string();
            self.music_next();
            return;
        } else if event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32
            || event == MF_MEDIA_ENGINE_EVENT_TIMEUPDATE.0 as u32
        {
            if !music_popup::is_open() {
                return;
            }
        }
        self.sync_music_popup();
    }

    fn music_toggle_play(&mut self) {
        if let Some(eng) = &self.music.engine {
            if eng.is_paused() {
                eng.play();
                self.music.playing = true;
            } else {
                eng.pause();
                self.music.playing = false;
            }
            self.sync_music_popup();
            self.invalidate();
        } else if !self.music.tracks.is_empty() {
            let idx = self.music.current.unwrap_or(0);
            self.music_play_index(idx);
        }
    }

    fn music_next(&mut self) {
        let n = self.music.tracks.len();
        if n == 0 {
            return;
        }
        let cur = self.music.current.unwrap_or(0);
        let next = if self.music.shuffle && n > 1 {
            let mut cand = (self.music.next_rand() as usize) % n;
            if cand == cur {
                cand = (cand + 1) % n;
            }
            cand
        } else {
            (cur + 1) % n
        };
        self.music_play_index(next);
    }

    fn music_prev(&mut self) {
        let n = self.music.tracks.len();
        if n == 0 {
            return;
        }
        let cur = self.music.current.unwrap_or(0);
        let prev = if cur == 0 { n - 1 } else { cur - 1 };
        self.music_play_index(prev);
    }

    pub(super) fn music_shutdown(&mut self) {
        music_popup::close_if_open();
        self.music.engine = None;
    }
}
