//! FiB Shields toolbar button & popover integration.

use super::App;
use crate::{
    shield,
    shield_popup::{self, ShieldCmd, ShieldSnapshot},
};

impl App {
    pub(super) fn active_shield_state(&self) -> (bool, u64) {
        let Some(tab) = self.tabs.active_tab() else { return (true, 0) };
        let up = shield::is_on(&tab.url);
        let count = shield::site_blocked_count(&tab.url);
        (up, count)
    }

    pub(super) fn shield_tooltip(&self) -> String {
        let (up, count) = self.active_shield_state();
        if !up {
            "FiB Shields DOWN for this site — click to enable".to_string()
        } else if count > 0 {
            format!("FiB Shields UP — {count} ads & trackers blocked on this site")
        } else {
            "FiB Shields UP — blocking ads, trackers & YouTube ads".to_string()
        }
    }

    pub(super) fn shield_snapshot(&self) -> ShieldSnapshot {
        let url = self.tabs.active_tab().map(|t| t.url.as_str()).unwrap_or("");
        let site = shield::site_key(url).to_string();
        let st = shield::stats();
        ShieldSnapshot {
            site,
            shields_up: shield::is_on(url),
            aggressive: shield::is_aggressive(),
            cookies_blocked: shield::is_cosmetic_on(),
            site_blocked: shield::site_blocked_count(url),
            total_blocked: shield::total_blocked(),
            rules_count: st.rules.unwrap_or(0),
            blocked_hosts: shield::site_blocked_hosts(url),
        }
    }

    pub(super) fn open_shield_popup(&mut self) {
        let anchor = self.layout.shield.win();
        let snap = self.shield_snapshot();
        let _ = shield_popup::open(self.hwnd, anchor, self.palette, self.scale, snap);
    }

    pub(super) fn on_shield_cmd(&mut self, code: usize) {
        match code {
            x if x == ShieldCmd::ToggleSite as usize => {
                if let Some(tab) = self.tabs.active_tab() {
                    let site = shield::site_key(&tab.url).to_string();
                    if !site.is_empty() {
                        if !self.settings.shield_disabled.remove(&site) {
                            self.settings.shield_disabled.insert(site);
                        }
                        shield::set_disabled(&self.settings.shield_disabled);
                        self.save_settings();
                        crate::settings_window::sync(&self.settings);
                        self.reload_active(true);
                    }
                }
            }
            x if x == ShieldCmd::ToggleAggressive as usize => {
                let next = !shield::is_aggressive();
                shield::set_aggressive(next);
                self.reload_active(true);
            }
            x if x == ShieldCmd::ToggleCookies as usize => {
                self.settings.block_trackers = !self.settings.block_trackers;
                shield::set_cosmetic(self.settings.block_trackers);
                self.save_settings();
                crate::settings_window::sync(&self.settings);
                self.reload_active(true);
            }
            _ => {}
        }
        shield_popup::update_snapshot(self.shield_snapshot());
        self.invalidate();
    }
}
