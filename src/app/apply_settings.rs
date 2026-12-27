//! Settings, as the app receives them: each change from the settings window
//! is applied at once — theme, shortcuts, timers — and written to settings.json.

use super::{App, with_app};
use crate::{settings::Settings, settings_window};

pub(super) fn on_settings_changed(settings: Settings) {
    with_app(|app| app.apply_settings(settings));
}

fn on_settings_closed() {
    with_app(|app| app.settings_closed());
}

fn on_tab_layout_changed(vertical: bool, collapsed: bool, compact: bool) {
    with_app(|app| app.set_tab_layout_with(vertical, collapsed, compact));
}

impl App {
    pub(super) fn open_settings(&mut self) {
        if self.locked() {
            return;
        }
        self.close_omnibar();
        settings_window::set_layout_handler(on_tab_layout_changed);
        settings_window::set_closed_handler(on_settings_closed);
        settings_window::set_tab_layout(self.vertical, self.collapsed, self.compact);
        settings_window::open(self.hwnd, &self.settings, &self.palette, on_settings_changed);
        self.attach_settings_extensions();
        self.attach_settings_profiles();
        self.check_hello_for_settings();
    }

    /// Search address, sleep times and kept-awake sites are read where they
    /// are used, so replacing the settings is enough for them; the theme and
    /// the shortcut table are rebuilt here.
    fn apply_settings(&mut self, settings: Settings) {
        let settings = crate::settings::from_window(&self.settings, settings);
        self.install_settings(settings, true);
    }

    /// Another window of this profile wrote settings.json: this one takes
    /// what it holds when it comes to the front. Each window is a process of
    /// its own, and one that wrote its old copy would undo the other's change.
    pub(super) fn adopt_saved_settings(&mut self) {
        let path = crate::storage::data_dir().join("settings.json");
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let Ok(saved) = serde_json::from_str::<Settings>(&text) else { return };
        if serde_json::to_value(&saved).ok() != serde_json::to_value(&self.settings).ok() {
            self.install_settings(saved, false);
            crate::settings_window::sync(&self.settings);
        }
    }

    fn install_settings(&mut self, settings: Settings, save: bool) {
        let theme_changed = settings.theme != self.settings.theme;
        let shortcuts_changed = settings.shortcuts != self.settings.shortcuts;
        let split_changed = settings.split_view != self.settings.split_view;
        let bar_changed = settings.show_bookmarks_bar != self.settings.show_bookmarks_bar
            || settings.show_address_bar != self.settings.show_address_bar;
        let bench_changed = settings.bench_enabled != self.settings.bench_enabled;
        let trackers_changed = settings.block_trackers != self.settings.block_trackers;
        let forgotten: Vec<String> =
            self.settings.notifications.keys().filter(|o| !settings.notifications.contains_key(*o)).cloned().collect();
        self.settings = settings;
        if !forgotten.is_empty() {
            self.notify_forget(&forgotten);
        }
        if trackers_changed {
            crate::shield::set_cosmetic(self.settings.block_trackers);
            for tab in self.tabs.all() {
                if let super::Live::Ready(web) = &tab.live {
                    web.apply_privacy(self.settings.block_trackers);
                }
            }
        }
        crate::download_watch::sync_prefs(&self.settings.download_dir, self.settings.ask_where_to_save);
        self.sync_media_dl_from_settings();
        crate::updater::configure(&self.settings);
        crate::journal::set_enabled(self.settings.usage_log);
        if bench_changed {
            crate::bench::set_enabled(self.hwnd, crate::bench::wanted(self.settings.bench_enabled));
        }
        if shortcuts_changed {
            self.shortcuts.reload(&self.settings.shortcuts);
        }
        if theme_changed {
            self.refresh_theme();
        }
        if save {
            self.save_settings();
        }
        if split_changed || bar_changed {
            self.relayout();
        }
        self.invalidate();
    }
}
