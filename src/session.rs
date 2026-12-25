//! What survives a restart: open tabs (metadata only), their spaces and
//! groups, split pairs and their widths, layout and window position. Restoring creates no web view except
//! the active one (and its partner, when it is split).

use serde::{Deserialize, Serialize};

use crate::spaces::SavedSpace;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    pub pinned: bool,
    /// Position in `Session::groups` of the tab's group.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<usize>,
    /// Position in `Session::spaces` of the tab's space (0 for a session
    /// written before spaces existed).
    #[serde(skip_serializing_if = "is_zero")]
    pub space: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    pub vertical_tabs: bool,
    pub sidebar_collapsed: bool,
    /// The column shows the icons only.
    pub sidebar_compact: bool,
    /// left, top, right, bottom in screen pixels; None the first time.
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
    /// Split view pairs, by position in `tabs` (see `split`).
    pub splits: Vec<crate::split::SavedPair>,
    /// Tab groups: name, colour and whether folded; their tabs point at
    /// them by position (see `tab_groups`).
    pub groups: Vec<crate::tab_groups::SavedGroup>,
    /// Spaces: name, colour and live tab; their tabs point at them by
    /// position (see `spaces`). Empty: one space holds every tab.
    pub spaces: Vec<crate::spaces::SavedSpace>,
    /// Position in `spaces` of the space on the strip.
    pub active_space: usize,
    /// Positions in `tabs` of the tabs used last before the active one,
    /// the latest first: they load in the background at start.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<usize>,
}

/// The session of a main window that starts with no tab and takes `adopted`,
/// a saved window (`window_launch::adoption`), as its own. The adopted
/// window's file decides everything that is about its tabs and about how it
/// looked, and the main window's spaces that it made are kept:
///
/// - `tabs`, `active`, `splits`, `groups` and `recent` point at each other by
///   position in the tabs, so they travel together: the adopted ones. The
///   main window has no tab, so none of its groups, split pairs or recent
///   tabs can be there (a group is written only with a tab in it).
/// - `window`, `maximized`, `vertical_tabs`, `sidebar_collapsed` and
///   `sidebar_compact` are how the window that held the tabs looked when it
///   closed, and the person sees that window again: the adopted ones.
/// - `spaces` belong to the window that made them, and a space has no tab to
///   anchor it: one that the main window made (an empty one with a name)
///   stays. The adopted spaces keep their places (the tabs, `active_space` and
///   each space's live tab point at positions), and those of the main window
///   that the adopted file does not have are added after them. A space is the
///   same when it has the same name and colour; the main window's first space
///   in its default state holds nothing the person made and is not carried.
///   At `MAX_SPACES` the later ones of the main window are left out.
///
/// The list of tabs closed last (`TabList::pop_closed`) lives in memory only,
/// never in this file, so there is nothing of it to keep.
pub fn adopt(main: &Session, adopted: Session) -> Session {
    use crate::{
        spaces::{FIRST_NAME, MAX_SPACES},
        tab_groups::GroupColor,
    };
    let mut session = adopted;
    let key = |s: &SavedSpace, index: usize| (s.restored_name(index), s.restored_color());
    let default = (FIRST_NAME.to_string(), GroupColor::ALL[0]);
    // The tabs of a file with no spaces are all in one: the default.
    let mut known: Vec<_> = if session.spaces.is_empty() {
        vec![default.clone()]
    } else {
        session.spaces.iter().enumerate().map(|(i, s)| key(s, i)).collect()
    };
    let mut carried = Vec::new();
    for (i, space) in main.spaces.iter().enumerate() {
        let id = key(space, i);
        if (i == 0 && id == default) || known.contains(&id) || known.len() >= MAX_SPACES {
            continue;
        }
        // Named as it would be at its old place, and with no live tab: that
        // pointed into tabs of the main window, and it has none.
        carried.push(SavedSpace { name: id.0.clone(), color: id.1.name().to_string(), active: None });
        known.push(id);
    }
    if carried.is_empty() {
        return session;
    }
    if session.spaces.is_empty() {
        session.spaces.push(SavedSpace { name: default.0, color: default.1.name().to_string(), active: None });
    }
    session.spaces.extend(carried);
    session
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/session.rs"]
#[rustfmt::skip]
mod tests;
