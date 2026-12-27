//! User settings (settings.json). Every field has a default, so a missing or
//! partial file is fine and new fields never break an old file.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// Where the single field floats over the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldPosition {
    /// Under the top edge of the page: where it always was.
    #[default]
    Top,
    /// In the middle of the page, as a command palette.
    Middle,
    /// On the bottom edge; its list opens upwards.
    Bottom,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    /// Where the field opens (Settings > Field).
    pub field_position: FieldPosition,
    /// `{q}` is replaced by the encoded query.
    pub search_url: String,
    /// Seconds a background tab stays live before it is suspended. 0: at
    /// once, when it is left (the default since 0.1.30).
    pub suspend_after_secs: u64,
    /// The old default (60 s) was changed to 0 once (`migrate`).
    pub sleep_at_once_set: bool,
    /// Minutes a background tab stays out of sight before its view is
    /// destroyed. 0: never. A suspended tab uses almost no working set and
    /// comes back as it was, but its trimmed pages stay in the compressed
    /// store or the page file and its commit stays. The default is 0: a tab
    /// is discarded only when the commit of the system stays at its limit.
    pub discard_after_mins: u64,
    /// Views out of sight that stay live at most (the most recently seen);
    /// the others are discarded at once. 0: no limit. Views out of sight
    /// for `memory::LONG_OUT_OF_SIGHT` keep only half of it.
    pub live_tabs_limit: usize,
    /// System memory load (percent) from which every background tab is
    /// suspended at once, with no wait (the view is still parked first), and
    /// the app trims its working set (`memory::Pressure::Low`). No tab is
    /// discarded for it.
    pub memory_pressure_percent: u32,
    /// Hosts that never sleep nor get discarded (they cost more memory).
    pub keep_awake: BTreeSet<String>,
    /// Hosts where ad and tracker blocking is off (it is on everywhere else).
    pub shield_disabled: BTreeSet<String>,
    /// Sites (same key as `shield_disabled`) that may open windows on their
    /// own; everywhere else a window nobody clicked for is blocked.
    pub popups_allowed: BTreeSet<String>,
    /// Engine tracking prevention (strict) on the main profile, and cookie
    /// banners hidden with the cookie list. Off turns both off.
    pub block_trackers: bool,
    /// Command name -> "Ctrl+Shift+X" (comma separated for several).
    pub shortcuts: HashMap<String, String>,
    /// Two pages side by side (Ctrl+Alt+N, or a tab dropped on the page). On
    /// by default: it costs nothing until a pair exists.
    pub split_view: bool,
    /// A picture of the page on a tab's hover card (the card shows anyway).
    pub hover_preview: bool,
    /// At start every tab loads in the background, one at a time, and then
    /// sleeps (suspended, not discarded): opening one later shows it at
    /// once. Off: only the tabs used last and the sites that notify load.
    pub load_all_at_start: bool,
    /// The bookmarks bar: chips under a top strip, tiles at the top of the
    /// column. It shows only when there is a bookmark.
    pub show_bookmarks_bar: bool,
    /// Tabs on top: the toolbar row under the tabs, with the address as a
    /// pill that is typed in (Ctrl+L, Ctrl+T). Off: back, forward and
    /// reload go on the tabs' row, and the field opens over the page.
    pub show_address_bar: bool,
    /// Look for a new version every 4 hours (`updater::CHECK_EVERY`).
    pub check_updates: bool,
    /// Manifest address; empty means the one built in (`updater`).
    pub update_url: String,
    /// The local pipe scripts drive the browser through (tests only).
    pub bench_enabled: bool,
    /// Keep a detailed log of how Nea runs, on this computer only (`journal`).
    pub usage_log: bool,
    /// Offer to save a password after a login (filling is always on request).
    pub passwords_offer: bool,
    /// Origins where saving is never offered ("Never for this site").
    pub passwords_never: BTreeSet<String>,
    /// Origins ("https://app.slack.com") and whether they may show
    /// notifications: true allowed, false blocked. A site not here asks.
    pub notifications: BTreeMap<String, bool>,
    /// Hosts (`normalize_host`) and the zoom of their pages, when not 100 %.
    /// Kept after a restart, as in Chrome.
    pub site_zoom: BTreeMap<String, f64>,
    /// Default download folder for both browser downloads and FiB Media Downloader.
    /// Empty means `%USERPROFILE%\Downloads\FiB Media` (media) / Windows Downloads.
    pub download_dir: String,
    /// When true, FiB asks where to save each video or file when clicking Download.
    pub ask_where_to_save: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            field_position: FieldPosition::Top,
            search_url: "https://www.google.com/search?q={q}".to_string(),
            suspend_after_secs: 0,
            sleep_at_once_set: false,
            discard_after_mins: 0,
            live_tabs_limit: 0,
            memory_pressure_percent: 85,
            keep_awake: BTreeSet::new(),
            shield_disabled: BTreeSet::new(),
            popups_allowed: BTreeSet::new(),
            block_trackers: true,
            shortcuts: HashMap::new(),
            split_view: true,
            hover_preview: false,
            load_all_at_start: false,
            show_bookmarks_bar: true,
            show_address_bar: true,
            check_updates: true,
            update_url: String::new(),
            bench_enabled: false,
            usage_log: false,
            passwords_offer: true,
            passwords_never: BTreeSet::new(),
            notifications: BTreeMap::new(),
            site_zoom: BTreeMap::new(),
            download_dir: String::new(),
            ask_where_to_save: true,
        }
    }
}

/// What the Settings window hands back, on top of the settings in force. The
/// window edits a copy taken when it opened and has no control for the
/// per-site lists the app changes from a tab (shield exceptions, "never for
/// this site") nor for the update address: those stay as the app has them.
pub fn from_window(current: &Settings, edited: Settings) -> Settings {
    Settings {
        shield_disabled: current.shield_disabled.clone(),
        popups_allowed: current.popups_allowed.clone(),
        passwords_never: current.passwords_never.clone(),
        update_url: current.update_url.clone(),
        site_zoom: current.site_zoom.clone(),
        // The window can only forget them all; the app adds each one.
        notifications: if edited.notifications.is_empty() { BTreeMap::new() } else { current.notifications.clone() },
        ..edited
    }
}

/// The notifications line of Settings.
pub fn notifications_summary(decisions: &BTreeMap<String, bool>) -> String {
    let allowed = decisions.values().filter(|a| **a).count();
    let blocked = decisions.len() - allowed;
    let sites = |n: usize| if n == 1 { "1 site".to_string() } else { format!("{n} sites") };
    match (allowed, blocked) {
        (0, 0) => "No site has asked to notify.".to_string(),
        (a, 0) => format!("Notifications: {} allowed", sites(a)),
        (0, b) => format!("Notifications: {} blocked", sites(b)),
        (a, b) => format!("Notifications: {} allowed, {b} blocked", sites(a)),
    }
}

/// A search address the field can use: http(s) with a `{q}` for the query.
pub fn valid_search_url(text: &str) -> bool {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && text.contains("{q}")
        && !text.contains(char::is_whitespace)
}

/// A whole number within `range`, as typed in a settings field.
pub fn parse_number(text: &str, range: std::ops::RangeInclusive<u64>) -> Option<u64> {
    text.trim().parse::<u64>().ok().filter(|n| range.contains(n))
}

/// The host a "keep awake" entry is stored as, the way tabs are compared
/// against it: no scheme, no path, no "www.". "https://www.YouTube.com/x" -> "youtube.com".
impl Settings {
    /// The zoom of the pages of the site of `url` (1.0 when none is kept).
    pub fn zoom_for(&self, url: &str) -> f64 {
        normalize_host(url).and_then(|host| self.site_zoom.get(&host).copied()).unwrap_or(1.0)
    }

    /// Keeps `factor` for the site of `url`; 100 % keeps nothing. Tells
    /// whether this changed the settings.
    pub fn set_zoom_for(&mut self, url: &str, factor: f64) -> bool {
        let Some(host) = normalize_host(url) else { return false };
        if (factor - 1.0).abs() < 1e-6 {
            return self.site_zoom.remove(&host).is_some();
        }
        self.site_zoom.insert(host, factor) != Some(factor)
    }

    /// Settings written by an older Nea. The old default sleep time (60 s)
    /// becomes 0 one time; a time the person chose stays, and so does 60
    /// set again after this.
    pub fn migrate(&mut self) {
        if !self.sleep_at_once_set {
            if self.suspend_after_secs == 60 {
                self.suspend_after_secs = 0;
            }
            self.sleep_at_once_set = true;
        }
    }
}

pub fn normalize_host(text: &str) -> Option<String> {
    let text = text.trim().to_lowercase();
    let host = crate::omnibox::display_host(&text);
    (!host.is_empty() && !host.contains(char::is_whitespace) && host.contains(|c: char| c.is_ascii_alphanumeric()))
        .then(|| host.to_string())
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/settings.rs"]
#[rustfmt::skip]
mod tests;
