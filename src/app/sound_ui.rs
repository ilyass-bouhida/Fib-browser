//! Per-window sound management: independent mute toggle, volume level (10%-100%),
//! and a quick per-tab audio control menu for every FiB window.

use super::App;
use crate::{
    menu::Menu,
    tabs::Live,
};

const MENU_WINDOW_MUTE: usize = 1;
const MENU_VOL_100: usize = 10;
const MENU_VOL_75: usize = 11;
const MENU_VOL_50: usize = 12;
const MENU_VOL_25: usize = 13;
const MENU_VOL_10: usize = 14;
const MENU_TAB_BASE: usize = 100;

pub(super) struct SoundUi {
    pub(super) muted: bool,
    pub(super) volume: u8,
}

impl Default for SoundUi {
    fn default() -> Self {
        Self { muted: false, volume: 100 }
    }
}

fn volume_script(percent: u8) -> String {
    let v = (percent.min(100) as f64) / 100.0;
    format!(
        "(() => {{\
            const vol = {v:.2};\
            window.__fibWinVol = vol;\
            const apply = (el) => {{ try {{ if (el && typeof el.volume === 'number') el.volume = vol; }} catch (_) {{}} }};\
            document.querySelectorAll('video, audio').forEach(apply);\
            if (!window.__fibVolHooked) {{\
                window.__fibVolHooked = true;\
                document.addEventListener('play', (e) => apply(e.target), true);\
                document.addEventListener('loadedmetadata', (e) => apply(e.target), true);\
            }}\
        }})();"
    )
}

impl App {
    /// Toggles mute for this FiB window without affecting any other FiB window.
    pub(super) fn toggle_window_mute(&mut self) {
        self.sound.muted = !self.sound.muted;
        self.apply_window_sound_all();
        self.invalidate();
    }

    /// Sets volume (0..=100) for all media in this FiB window.
    pub(super) fn set_window_volume(&mut self, percent: u8) {
        self.sound.volume = percent.min(100);
        if self.sound.volume == 0 {
            self.sound.muted = true;
        } else if self.sound.muted {
            self.sound.muted = false;
        }
        self.apply_window_sound_all();
        self.invalidate();
    }

    /// Applies this window's mute and volume settings to every live tab in this window.
    pub(super) fn apply_window_sound_all(&self) {
        let win_muted = self.sound.muted;
        let vol = self.sound.volume;
        let script = volume_script(vol);
        for tab in self.tabs.all() {
            if let Live::Ready(web) = &tab.live {
                web.set_muted(win_muted || tab.muted);
                crate::inject::execute_without_gesture(&web.webview, &script);
            }
        }
        self.sync_music_with_window_sound();
    }

    /// Applies this window's mute and volume to a single tab (after navigation or wake).
    pub(super) fn apply_window_sound_to_tab(&self, id: u64) {
        let Some(tab) = self.tabs.get(id) else { return };
        if let Live::Ready(web) = &tab.live {
            web.set_muted(self.sound.muted || tab.muted);
            if self.sound.volume < 100 {
                let script = volume_script(self.sound.volume);
                crate::inject::execute_without_gesture(&web.webview, &script);
            }
        }
    }

    /// Opens the 0%-100% interactive volume slider popup below the speaker icon.
    pub(super) fn open_sound_popup(&mut self) {
        let anchor = self.layout.sound.win();
        let _ = crate::sound_popup::open(
            self.hwnd,
            anchor,
            self.palette,
            self.scale,
            self.sound.volume,
            self.sound.muted,
        );
    }

    /// Handles live 0%-100% slider/mute updates from `sound_popup`.
    pub(super) fn on_sound_popup_change(&mut self, volume: u8, muted: bool) {
        self.sound.volume = volume.min(100);
        self.sound.muted = muted || self.sound.volume == 0;
        self.apply_window_sound_all();
        self.invalidate();
    }

    /// Mouse wheel directly over the speaker icon adjusts window volume by +/-5% (0%-100%).
    pub(super) fn sound_wheel(&mut self, x: i32, y: i32, delta: i32) -> bool {
        if !self.layout.sound.contains(x, y) {
            return false;
        }
        let step = if delta > 0 { 5i32 } else { -5i32 };
        let base = if self.sound.muted { 0i32 } else { self.sound.volume as i32 };
        let next = (base + step).clamp(0, 100) as u8;
        self.set_window_volume(next);
        true
    }

    /// Tooltip text for the window sound button.
    pub(super) fn sound_tooltip(&self) -> String {
        if self.sound.muted {
            "Window muted — click for 0–100% slider, scroll to adjust, right-click for tabs".to_string()
        } else {
            format!("Window sound: {}% — click for 0–100% slider, scroll to adjust", self.sound.volume)
        }
    }

    /// Opens the per-window sound menu (window mute, volume presets, and per-tab mute).
    pub(super) fn sound_menu(&mut self, x: i32, y: i32) {
        let mut menu = Menu::new();
        menu.check(MENU_WINDOW_MUTE, "Mute this window", self.sound.muted);
        menu.separator();
        menu.check(MENU_VOL_100, "Volume: 100%", !self.sound.muted && self.sound.volume == 100);
        menu.check(MENU_VOL_75, "Volume: 75%", !self.sound.muted && self.sound.volume == 75);
        menu.check(MENU_VOL_50, "Volume: 50%", !self.sound.muted && self.sound.volume == 50);
        menu.check(MENU_VOL_25, "Volume: 25%", !self.sound.muted && self.sound.volume == 25);
        menu.check(MENU_VOL_10, "Volume: 10%", !self.sound.muted && self.sound.volume == 10);

        let tab_entries: Vec<(u64, String, bool)> = self
            .tabs
            .tabs
            .iter()
            .take(15)
            .map(|t| {
                let playing = matches!(&t.live, Live::Ready(web) if web.is_playing_audio());
                let mut label: String = t.label().chars().take(36).collect();
                if playing {
                    label = format!("🔊 {label}");
                }
                (t.id, label, t.muted)
            })
            .collect();

        if !tab_entries.is_empty() {
            menu.separator();
            for (i, (_, label, muted)) in tab_entries.iter().enumerate() {
                menu.check(MENU_TAB_BASE + i, label, *muted);
            }
        }

        let chosen = self.show_menu(menu, x, y);
        if chosen == 0 {
            return;
        }
        match chosen {
            MENU_WINDOW_MUTE => self.toggle_window_mute(),
            MENU_VOL_100 => self.set_window_volume(100),
            MENU_VOL_75 => self.set_window_volume(75),
            MENU_VOL_50 => self.set_window_volume(50),
            MENU_VOL_25 => self.set_window_volume(25),
            MENU_VOL_10 => self.set_window_volume(10),
            id if id >= MENU_TAB_BASE => {
                if let Some(&(tab_id, _, _)) = tab_entries.get(id - MENU_TAB_BASE) {
                    self.toggle_mute(tab_id);
                }
            }
            _ => {}
        }
    }
}
