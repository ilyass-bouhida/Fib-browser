//! Local history and the autocomplete built on it. A flat vector scanned on
//! each keystroke: tens of thousands of entries take well under a millisecond
//! and cost no extra index in memory.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::omnibox::strip_for_match;

const MAX_ENTRIES: usize = 20_000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub url: String,
    pub title: String,
    pub visits: u32,
    /// Unix seconds.
    pub last: u64,
}

#[derive(Default)]
pub struct History {
    entries: Vec<Entry>,
    by_url: HashMap<String, usize>,
    pub dirty: bool,
    /// Addresses forgotten in this window, and when (Unix seconds): the
    /// merge with the file leaves them out (`merge`).
    removed: HashMap<String, u64>,
    /// When this window cleared it all.
    cleared_at: Option<u64>,
}

/// What a window writes: its entries and what it forgot. Each window of a
/// profile is a process with its own copy; the file is the merge of all.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub entries: Vec<Entry>,
    pub removed: HashMap<String, u64>,
    pub cleared_at: Option<u64>,
}

/// The file's entries and a window's, as one list: per address the newest
/// visit, the larger count and the newer title. An address forgotten in the
/// window goes unless it was visited again after; a clear drops what is
/// older. Merging the same snapshot again changes nothing, so a write that
/// replaces a waiting one loses nothing.
pub fn merge(disk: Vec<Entry>, ours: &Snapshot) -> Vec<Entry> {
    let forgotten = |e: &Entry| {
        ours.cleared_at.is_some_and(|t| e.last <= t) || ours.removed.get(&e.url).is_some_and(|t| e.last <= *t)
    };
    let mut by_url: HashMap<String, Entry> = HashMap::new();
    for entry in disk.into_iter().chain(ours.entries.iter().cloned()) {
        if forgotten(&entry) {
            continue;
        }
        match by_url.get_mut(&entry.url) {
            Some(kept) => {
                kept.visits = kept.visits.max(entry.visits);
                if entry.last >= kept.last {
                    kept.last = entry.last;
                    if !entry.title.is_empty() {
                        kept.title = entry.title;
                    }
                }
            }
            None => {
                by_url.insert(entry.url.clone(), entry);
            }
        }
    }
    let mut merged: Vec<Entry> = by_url.into_values().collect();
    merged.sort_by(|a, b| b.last.cmp(&a.last).then_with(|| a.url.cmp(&b.url)));
    merged.truncate(MAX_ENTRIES);
    merged
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl History {
    pub fn from_entries(mut entries: Vec<Entry>) -> Self {
        entries.sort_by_key(|e| std::cmp::Reverse(e.last));
        // An address twice (a file edited by hand or damaged) keeps its
        // newest entry: the index has room for one.
        let mut seen = HashSet::new();
        entries.retain(|e| seen.insert(e.url.clone()));
        entries.truncate(MAX_ENTRIES);
        let by_url = entries.iter().enumerate().map(|(i, e)| (e.url.clone(), i)).collect();
        Self { entries, by_url, ..Self::default() }
    }

    /// What to write (`merge`).
    pub fn snapshot(&self) -> Snapshot {
        Snapshot { entries: self.entries.clone(), removed: self.removed.clone(), cleared_at: self.cleared_at }
    }

    /// Takes in what another window saved, keeping what this one forgot and
    /// whether it has something to write.
    pub fn absorb(&mut self, disk: Vec<Entry>) {
        let merged = merge(disk, &self.snapshot());
        if merged.len() == self.entries.len() && merged.iter().all(|e| self.by_url.contains_key(&e.url)) {
            // Nothing new by address: titles and counts may differ, which the
            // next write merges anyway.
            return;
        }
        let (dirty, removed, cleared_at) = (self.dirty, std::mem::take(&mut self.removed), self.cleared_at);
        *self = Self::from_entries(merged);
        self.dirty = dirty;
        self.removed = removed;
        self.cleared_at = cleared_at;
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn record_visit(&mut self, url: &str, title: &str, now: u64) {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        if let Some(&i) = self.by_url.get(url) {
            let entry = &mut self.entries[i];
            entry.visits = entry.visits.saturating_add(1);
            entry.last = now;
            if !title.is_empty() {
                entry.title = title.to_string();
            }
        } else {
            if self.entries.len() >= MAX_ENTRIES {
                self.evict_oldest();
            }
            self.by_url.insert(url.to_string(), self.entries.len());
            self.entries.push(Entry { url: url.to_string(), title: title.to_string(), visits: 1, last: now });
        }
        self.dirty = true;
    }

    pub fn set_title(&mut self, url: &str, title: &str) {
        if let Some(&i) = self.by_url.get(url)
            && self.entries[i].title != title
            && !title.is_empty()
        {
            self.entries[i].title = title.to_string();
            self.dirty = true;
        }
    }

    /// Forgets one address. True when it was there.
    pub fn remove(&mut self, url: &str) -> bool {
        let Some(index) = self.by_url.remove(url) else { return false };
        self.removed.insert(url.to_string(), unix_now());
        self.entries.swap_remove(index);
        if let Some(moved) = self.entries.get(index) {
            self.by_url.insert(moved.url.clone(), index);
        }
        self.dirty = true;
        true
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.by_url.clear();
        self.removed.clear();
        self.cleared_at = Some(unix_now());
        self.dirty = true;
    }

    /// The panel's list: entries with every word typed in the title or the
    /// address, most recent first.
    pub fn recent(&self, query: &str, limit: usize) -> Vec<&Entry> {
        let query = crate::panels::Query::new(query);
        let mut found: Vec<&Entry> = self.entries.iter().filter(|e| query.matches(&[&e.title, &e.url])).collect();
        // Only the `limit` most recent are sorted: the history panel opens
        // on all twenty thousand entries.
        // Equal times keep the order of the list, as a stable sort did.
        let newest_first = |a: &&Entry, b: &&Entry| {
            b.last.cmp(&a.last).then_with(|| std::ptr::from_ref(*a).cmp(&std::ptr::from_ref(*b)))
        };
        if found.len() > limit && limit > 0 {
            found.select_nth_unstable_by(limit - 1, newest_first);
        }
        found.truncate(limit);
        found.sort_by(newest_first);
        found
    }

    fn evict_oldest(&mut self) {
        if let Some((oldest, _)) = self.entries.iter().enumerate().min_by_key(|(_, e)| e.last) {
            let removed = self.entries.swap_remove(oldest);
            self.by_url.remove(&removed.url);
            if let Some(moved) = self.entries.get(oldest) {
                self.by_url.insert(moved.url.clone(), oldest);
            }
        }
    }

    /// Best matches for the typed text: prefix of the address first, then
    /// words of the title or address, weighted by visits and recency.
    pub fn suggest(&self, query: &str, limit: usize, now: u64) -> Vec<&Entry> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        // Every keystroke scans the whole history: no lowercase copies of
        // twenty thousand addresses and titles each time.
        let mut scored: Vec<(f64, &Entry)> = self
            .entries
            .iter()
            .filter_map(|e| {
                let address = strip_for_match(&e.url);
                let base = if starts_with_folded(address, &query) {
                    3.0
                } else if contains_folded(address, &query) {
                    1.5
                } else if contains_folded(&e.title, &query) {
                    1.0
                } else {
                    return None;
                };
                let age_days = now.saturating_sub(e.last) as f64 / 86_400.0;
                let frequency = (e.visits as f64).ln_1p();
                let short = 1.0 / (1.0 + address.len() as f64 / 40.0);
                Some((base + frequency + short - age_days.min(90.0) / 30.0, e))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored.into_iter().take(limit).map(|(_, e)| e).collect()
    }

    /// Text to complete inline after what was typed: the rest of the best
    /// host (or address) that starts with it. "git" -> "hub.com".
    pub fn inline_completion(&self, typed: &str) -> Option<String> {
        let typed_lower = typed.to_lowercase();
        if typed_lower.is_empty() || typed_lower.contains(char::is_whitespace) {
            return None;
        }
        let mut best: Option<(&str, u32)> = None;
        for entry in &self.entries {
            let address = strip_for_match(&entry.url);
            // Bytes of the address that the typed text covers: not always as
            // many as were typed (the Kelvin sign is three bytes and folds to "k").
            let Some(matched) = folded_prefix_len(address, &typed_lower) else { continue };
            // Complete up to the end of the host when the typed text is still
            // inside it; otherwise up to the whole address.
            let host_end = address.find('/').unwrap_or(address.len());
            let candidate = if matched < host_end { &address[..host_end] } else { address };
            let candidate = candidate.trim_end_matches('/');
            let Some(rest) = candidate.get(matched..).filter(|rest| !rest.is_empty()) else { continue };
            if best.is_none_or(|(_, visits)| entry.visits > visits) {
                best = Some((rest, entry.visits));
            }
        }
        best.map(|(rest, _)| rest.to_string())
    }
}

/// `text` starts with `lower` (already lowercase) ignoring case. ASCII is
/// compared in place; anything else falls back to a lowercase copy.
fn starts_with_folded(text: &str, lower: &str) -> bool {
    if lower.is_ascii() {
        let (text, lower) = (text.as_bytes(), lower.as_bytes());
        return text.len() >= lower.len() && text[..lower.len()].eq_ignore_ascii_case(lower);
    }
    text.to_lowercase().starts_with(lower)
}

/// How many bytes at the start of `text` fold to `lower` (already
/// lowercase), or None when `text` doesn't start with it. Always a
/// character boundary of `text`.
fn folded_prefix_len(text: &str, lower: &str) -> Option<usize> {
    if lower.is_ascii() {
        // Only ASCII bytes of `text` can equal ASCII bytes of `lower`.
        let head = text.as_bytes().get(..lower.len())?;
        return head.eq_ignore_ascii_case(lower.as_bytes()).then_some(lower.len());
    }
    let mut folded = String::new();
    for (at, c) in text.char_indices() {
        folded.extend(c.to_lowercase());
        if folded.len() >= lower.len() {
            return (folded == lower).then_some(at + c.len_utf8());
        }
        if !lower.starts_with(&folded) {
            return None;
        }
    }
    None
}

/// `text` contains `lower` (already lowercase) ignoring case, as above.
fn contains_folded(text: &str, lower: &str) -> bool {
    if lower.is_empty() {
        return true;
    }
    if lower.is_ascii() {
        let (text, lower) = (text.as_bytes(), lower.as_bytes());
        return text.windows(lower.len()).any(|w| w.eq_ignore_ascii_case(lower));
    }
    text.to_lowercase().contains(lower)
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/history.rs"]
#[rustfmt::skip]
mod tests;
