# Features

## Appearance

Nea draws its interface with Direct2D and DirectWrite on Win32 windows. It
has no web interface and no Mica, because Mica tints the window with the
wallpaper color. Colors, type, corners, shadows and motion follow one design
system. The system uses neutral grays and the ink (black or white, no hue)
for active items. No text is heavier than medium. [design.md](design.md) has
the table of all tokens.

These items move with measured curves and durations:

- The hover on tabs and buttons (150 ms).
- The card of the active tab, which slides to the selected tab.
- The neighbor tabs, which make space when a tab opens, closes or moves.
- The tab strip column, which comes back from the edge.
- The focus line of the split view.
- The drop hint of a tab held over the page: the panel rises in, and moves to the other half.
- The window of a torn tab: it fades in under the pointer, and out when the new window has the tab. It also fades out when the tab docks into the strip of another window, and in again when the tab leaves that strip.
- The guest tab: a tab held over the strip of another window. The tabs of that strip make room as they do for a reorder, and the guest is raised and follows the pointer.
- The field, the tab card, Settings and the password bar. They fade in and
  fade out.
- The toasts, with a spring curve.
- The checkboxes in Settings.

An interrupted animation continues from its current position. Animations do
not block input. When nothing animates, the interface runs no animation timer.
Nea still has a few background threads: one checks each second that the
window responds (see [Diagnostics](building.md#diagnostics-crashes-and-hangs)),
the update thread wakes every 30 minutes, and the filter list thread wakes
every hour. If the Windows animations are off, all items move to their final
position immediately.

Nea has no title bar. The tab strip uses that space. The window buttons are
small versions of the Windows buttons: minimize, maximize and close. They are
at the right end of the caption row. Their glyphs are 8 px. They sit on a light
capsule with three 28 px segments. The Windows 11 buttons are 46 px.

The position of the window buttons depends on the tab strip:

- Tab strip on top: after the tabs, at the right end of their row.
- Tab strip on the side: at the right end of the toolbar, or of the column's
  top row without the toolbar.
- Tabs hidden: at the right of the window row.

The segment under the pointer becomes darker. The close segment becomes red.
When the window is inactive, the glyphs become dim. When the pointer is on
maximize, Windows shows its snap layouts.

**Back, Forward and Reload** are next to the window buttons. With the tab
strip on the side, they are at the right of the same row, as in Arc. They
apply to the active tab. While the page loads (also after F5), Reload is an
X that stops the load, as in Chrome. An arrow with no destination is dim and does not
respond. Right-click an arrow, or hold it down, to open the tab history in
that direction. The menu shows up to 15 entries, the nearest first. Mouse
buttons 4 and 5 go back and forward on the tab strip. On the page, the page
handles them.

A reload keeps the page on screen until the new page draws, also when F5
is pressed many times. Two hard reloads (Ctrl+F5) in 3 s make the view of
the tab again: that is the recovery for a page that stays blank.

The gear opens Settings and is always visible:

- Tab strip on top: at the end of the tab strip, at the right of the
  extensions.
- Tab strip on the side: at the bottom of the column.
- Tabs hidden: at the end of the window row.

When the pointer is on the gear, the tooltip "Settings (Ctrl+,)" appears.

**Zoom.** Ctrl+wheel, Ctrl+= and Ctrl+- zoom the page. Nea keeps the
level for each site, as Chrome does: every page of that site opens at that
level, also after a restart. A private tab keeps its level only while it
is open. When the level of the active tab is not 100%, a small chip
shows the level, for example "125%". The chip is at the left of the
extensions button, on the row of the gear. It flashes at each change of the
level. Click the chip, or push Ctrl+0, to set the level back to 100%. At
100%, the chip is not shown. A tab that sleeps keeps its level for the next
view.

**New tab position.** A new tab (Ctrl+T, the + button) opens at the end of
the strip, as in Chrome. A link that opens in a new tab and a duplicate
open next to the tab they come from.

Each tab shows the icon of its site. A tab without an icon, or a private tab,
shows the initial of the site. When the pointer stops on a tab, a card
appears, as in Chrome. The card shows these items:

- The full title and the site.
- The state of the tab: asleep, suspended or always awake.
- A small preview of the page from the last time you saw it, if you turn it on.

Nea keeps the previews only in memory, with a limit of 3 MB for all tabs. A
sleeping tab keeps its preview. When the pointer moves to a different tab,
the card moves immediately. A click, a drag or the field closes the card. The
preview is off by default (since 0.1.27): a tab gets a picture only after you
leave it, so most cards had none. Turn it on with "Page preview on hover" in
Settings → General. Off, Nea takes no pictures of the pages.

| | |
|---|---|
| ![Tab strip on top, light theme](showcase/01-tabs-top-light.png) | ![Tab strip on top, dark theme](showcase/01-tabs-top-dark.png) |
| ![Tab strip on the side, light theme](showcase/02-tabs-side-light.png) | ![Tab strip on the side, dark theme](showcase/02-tabs-side-dark.png) |
| ![The gear with its tooltip and the window buttons](showcase/04-settings-button-and-window-buttons-light.png) | ![The gear and the window buttons, dark theme](showcase/04-settings-button-and-window-buttons-dark.png) |
| ![The empty field](showcase/08-field-empty-light.png) | ![The field with suggestions, dark theme](showcase/09-field-autocomplete-dark.png) |
| ![Settings, light theme](showcase/16-settings-light.png) | ![Settings, dark theme](showcase/16-settings-dark.png) |
| ![Tabs hidden: only the window row](showcase/03-tabs-collapsed-light.png) | ![History, dark theme](showcase/13-history-panel-dark.png) |
| ![A tab card, light theme](showcase/06-tab-card-light.png) | ![A tab card, dark theme](showcase/06-tab-card-dark.png) |
| ![A tab group and its menu](showcase/28-tab-groups-light.png) | ![The tab menu](showcase/24-tab-menu-light.png) |

`tools/capture.ps1` and `tools/showcase.ps1` make the screenshots with
PrintWindow. They do not bring the window to the front. The screenshots do
not show the shadow and the border that Windows draws. `tools/frames.ps1`
records the intermediate frames of an animation, with the time of each frame.

The [showcase](showcase/README.md) has 28 scenes of the main features (47
screenshots, most of them in light and in dark) and a video. Some features
have no screenshot there, for example spaces, profiles, notifications and the
floating video.

![Card on hover, tab switch and tab reorder](showcase/animations.gif)

## Status of each feature

This table gives the status of each feature in this version. "Verified" means
that a test used the built program through the script control channel. The
table marks the items that this method cannot test.

| Feature | Status |
|---|---|
| One field for addresses and searches | Verified. Nea sends nothing until Enter. The live page's address is always on screen: a round pill in the toolbar, under the tabs of a top strip or over the column. A click on it opens the field. A click, Ctrl+L and Ctrl+T type in the pill itself; the setting "Toolbar with the address at the top" (Settings → General) turns the toolbar off: the field opens over the page, and the column holds its own field under its caption row. A test clicked both with the real mouse. |
| Site menu | Done, a person checks it. The icon at the left end of the address pill opens it: the host, whether the connection is secure (the address is https and its host had no certificate error in this run: Nea hears the engine's certificate error, leaves the engine's warning page as it is, and keeps the host in memory until Nea exits, so a page that the person opened past the warning shows as not secure, in the icon's ink and in this line), notifications (allow, block, ask), "Block ads and trackers", "Allow pop-ups", "Keep site awake", "Mute tab" and "Delete cookies and site data" (cookies, storage, cache and service workers of the origin; the page loads again). |
| Mute a tab | Done, a person checks it. "Mute tab" in the tab menu and in the site menu. The tab stays muted after it sleeps or its page crashes; not after a restart. |
| Suggestions from the local history | Verified (suggestions and inline completion). |
| Tab strip on top or on the side, collapsible column | Verified. Select it with the **Tabs** list in Settings → General, in the right-click menu of the tab strip or the window, or with Ctrl+Shift+S. |
| Column with icons only | Verified: the layout (unit tests) and the switch with the shortcut (Ctrl+Alt+S). The column is 52 px wide and shows one icon for each tab: pinned tabs, tabs and bookmarks are all 36 px squares. The + is a 28 px square (the size of Back), centred in the column, 8 px under the last tab. The window's buttons, back, forward, reload and the gear go to a slim row over the column and the page. A group shows as a short bar of its color. A tab has no cross: close it with a middle click or Ctrl+W. The bookmarks bar does not show. |
| Pinned tabs | Verified. They stay across sessions. |
| Deferred restore | Verified. At startup, Nea creates only the view of the active tab and of its split pair. |
| Switch to tab by name | Verified (fuzzy search by title and address). |
| Sleep and discard of background tabs | Verified. Nea lowers their memory target after 20 s and suspends them (all but the last one at once, that one after the time in Settings). A suspended tab comes back as it was, with no load. Nea then empties the working set of the renderers that have only suspended pages. It discards a tab only when the system has almost no commit left and Nea holds at least a quarter of it (since 0.1.47: before, a build that filled the commit made Nea discard a tab that freed under 1%), or after the time in Settings (off by default). Since 0.1.30 the time in Settings is 0 by default (an older 60 s, the old default, changes to 0 one time): a tab sleeps as soon as you leave it, and it also gives back its drawing in the GPU process. Thus Nea uses what the page on screen needs, and not more for each tab you visited. Measured with 11 tabs, visiting 10 one after the other: private RAM 214-306 MB for each page (505 MB on a heavy page), before 266-528 MB, more for each visit; commit 963-1137 MB, before 1026-1304 MB. The return to a tab shows its picture in the first frame (see Picture on return). Sites that notify are lowered and, when out of sight, their renderers are emptied with the suspended ones (measured with 7 tabs: private RAM 273 → 195 MB, CPU 1.6 → 1.3 s/min, and their pages keep running). Refer to [memory.md](memory.md). |
| Picture on return | Verified. When you leave a tab, Nea writes a picture of its page as you last saw it to disk (50-180 KB, no RAM). The view stays under the new page until the engine has the picture (one or two frames, at most 300 ms): a hidden view gives an empty picture. Since 0.1.47 the view that is left goes under the other views: Windows draws the views in the order the engine made them, and when you went back to an older tab, the page you left stayed over it for 150-180 ms (5 of 42 changes in a recording; 0 of 70 after). Since 0.1.48 the page you left stays over the new one until the new page has drawn (its first two animation frames, and 20 ms for the screen), and then goes under it: a view hidden a moment ago showed, for its first two frames, a frame of another page of the same site (from a dark page to a Notion page, a third Notion page that was never selected flashed for 33 ms, in a recording of real use). The new page comes on screen 40-140 ms after the change (median 67 ms, 50 changes), with the page you left on screen until then, as in Chrome. Nea also writes one when a page has been on screen for 1.5 s and 5.5 s, and when the pointer rests on another tab. Before 0.1.45 only these were written: after a scroll or a jump in the page (`#section`), the picture was old or missing, and the return showed an empty ground and a white page, or a page that moved when it replaced the picture. When you go back to a tab whose view has nothing drawn (a tab loaded at start that you did not open yet, or one whose surfaces the engine let go), the picture is on screen in the first frame, and the page replaces it when it draws (200-400 ms later). Since 0.1.47 the picture goes when the page ran its first two animation frames and a capture of the view has the page in it (a capture under 4 KB is an empty one, and it is asked for again 50 ms later): before, it went 50 ms after the two frames, and a page that woke from a park was empty or white for 2 to 11 frames in some returns. It goes back over a view that wakes from a park. The picture window shows under the views, paints the new picture there and then goes over them: before, it showed the picture of the tab before for one or two refreshes (3 of 224 changes in a recording; 0 of 224 after). A layered window for it was tried and made some views come on screen empty. Since 0.1.48 a suspended tab and a tab with no view (one you did not open since Nea started, or a discarded one) also show their picture: before, the page area was empty for about 2.8 s while the engine woke the page or made its view (recorded on a Notion page), and now the picture is on screen in the first frame and the page replaces it about 100 ms after it draws. For a view being made the picture stays at most 6 s. Also since 0.1.48, when the picture goes, its place in the window under the views is painted with the page ground: the picture stayed there, and in quick tab changes, in the moment no view covers that place, the picture of a tab you left long ago showed between two other tabs (seen in a recording of real use). The same is done when the pictures of a covered window go. One limit is the engine's: a view that comes back on screen can take one or two frames to show its page, and the page you left shows until then (2 of 224 changes). Before, the page area stayed empty for 280-350 ms. Not for private tabs. |
| Keep site awake | Verified. |
| Split view | Verified (pairs, persistence, private tabs). A person checks the drag of tabs and of the divider. |
| More windows | Verified (a tab moved to a new window, its file of tabs, and the window back after Nea opens again). Each window is a process; the history and the settings are merged between them. The main window keeps its tabs in `session.json`; each other window keeps its tabs in `windows\<slot>.json`, and the windows that are open when the last one closes come back at the next start, each with its tabs. A second window that closes while another stays open takes its tabs with it. When the main window has no tab to restore (its only tab went to another window, or it held private tabs only) and `session.json` can be read, Nea starts the newest saved window as the main window: it writes `session.json` first and deletes that window's file after, so a crash in between can show a tab twice and never loses one. The tabs, the groups, the split pairs, the recent tabs, the place and size of the window and its layout (column or strip, folded, icons only) are those of the saved window; the spaces of the saved window keep their places, and a space that the main window made (an empty one with a name) is added after them, so it does not go with the adoption (a space with the same name and colour is the same one, and the main window's first space is left out while it still has its default name and colour, because the person made nothing in it; at nine spaces the main window's later ones are left out). A window that is open keeps its file, and a plain start while only other windows are open opens a fresh window. As in Chrome, a held tab is raised on its card and follows the pointer along the list (after 4 px; less is a click), the other tabs glide out of its way, and on release it glides to its place. Pulled out of the list (past the column, or below the strip), the tab stays faded in the list, and a window follows the pointer: a copy of what the new window will look like (the strip with the tab, the toolbar, and a picture of the page, at 92% opacity, at the size that the new window gets). The window of the tab is torn off the old one, as in Chrome, but a page cannot move live from one window to another (each window is a process), so the page loads again in the new window: it shows the picture of the page until the page paints. Pulled out, the tab goes in and out of the list at one place: it comes back only when the pointer is over the strip or the column again, so the edge does not make it flicker. Held over the outer quarter of the page (at least 120 px, and kept up to a third) for 80 ms, it shows the drop hint instead of the window: the page dims, a panel over that half shows the page that is dragged (its picture at its own size, from the top, cut around its middle to the width of the panel, so that the panel is full of page from top to bottom), the other half shows the page that stays, and a pill says "Split left" or "Split right"; a release there does what the pill says, and the hint is never more than what the release does. A tab dropped beside the page that was on screen when the drag began makes the pair, with the dragged page on that side; a tab that is in a pair already and is dropped on the other side swaps the two; a page that was on screen and has no pair takes that side, and the field opens to choose the page for the other half (Enter joins it, Escape leaves the tab unsplit and nothing changes). A side where the release would change nothing (a tab dropped on the side it already holds) shows no hint (the tab is out of the strip like anywhere else on the page, so the tear window shows and a release opens a window), and with Split view off there is no hint at all. The only tab of a window that cannot move (a maximized window) has the same zones and no floating tab, and a release outside them does nothing. Released anywhere else (the middle of the page, the toolbar, outside the window, over the page of another Nea window), it opens in a new window exactly where the copy was. The copy stays at full opacity, and the tab stays in the old window (faded in its place, as while it was pulled out), until the new window has the tab: the new window starts with no tab and no field, shows the picture of the page over its page area, and says that it is on screen (3 s at most); the old window then sends the tab in a message (never on the command line: refer to the privacy page), and the new window makes the tab, writes its file of tabs to the disk and answers "taken" (2 s at most); only then does the old window drop the tab, and the copy fades out, so there is no gap between them. If any step fails (no word in 3 s, the new process ended (the old window looks every 100 ms, so the tab shows again at once), the message refused or not answered, the old window closing, a new drag), the tab stays where it was, shown as before the drag, the copy goes, and the new window closes by itself, at once when the old window can tell it and after 8 s when it cannot, and leaves no file of tabs and no picture file. "Move tab to new window" opens its window the same way. Only a tab whose address may go to another window leaves it (`http`, `https`, `file`, `about:`, `data:`, `view-source:` of such an address, `edge://`, or no address): a tab at `javascript:` or any other kind of address stays, and the drag shows no copy and opens no window for it. Where another window lies over this one (a window of Nea or of another program), the strip and the page of this window count only at the points where this window is on top: a tab held there is out of the strip, no hint of a side shows, and it docks if the window on top is a window of the profile with its strip under the pointer; a release over a window of another program opens a new window. Docking, as in Chrome: when the pointer of a tab that has left its window (the copy, or the window of an only tab that moves) is over the tab row of another Nea window of the same profile, the tab shows there as a guest: a tab of the strip with the title and the mark of the page, in the raised look of a held tab, at the place under the pointer. The other tabs make room with the motion of a reorder, and the copy (or the moving window) goes out of sight. The guest moves along the strip like a held tab: a tab that is not pinned never lands among the pinned tabs, a pinned tab stays in the pinned group, a tab takes the group of the tab that it is dropped on, and a private tab is drawn private. The pointer must be 12 px off the strip to leave it, so the edge does not make the guest flicker. When it leaves, the tabs close the gap and the copy (or the window) comes back; a tab can go in and out of one window, or between three windows, any number of times. A release on the guest lands the tab at that place, as the live tab, with that window in front, and the scroll and the mute are kept (the page loads again in that window: it cannot move live, so the window shows the picture of the page until the page paints, as a new window does). The old window loses the tab, a window whose only tab it was closes (the main window too: it writes `session.json` with no tab as it does when you close it), and no second window opens. The window that takes the tab writes its file of tabs to the disk (`session.json`, or its file in `windows`) before it answers "taken", for at most 500 ms: the source may close the moment it hears the answer, and the tab must not live only in memory. When the write fails or does not finish, the tab is not taken: the window makes the strip as it was (the tab goes again before any page is made for it) and the source keeps its tab. A window whose file of tabs is held (it exists and cannot be read) takes no tab, as nothing is written over that file. Escape, a lost capture (a menu or another program took the mouse), the window locking, closing, losing the front (Alt+Tab) or being on other displays, the dragged tab closing, or a source window that is gone ends the drag with nothing dropped, removes the guest and leaves both windows as they were. A second mouse button during the drag does nothing. An Enter that is not answered in 250 ms is followed by a leave, so that a window that is slow does not keep a guest that nobody speaks for. A window removes by itself a guest whose source has been silent for 1.5 s. The guest is only drawn: it is not a tab of the window, so no session, memory or sleep rule sees it, nothing is written to disk for it, and its page does not load before the release (the release writes the picture of the page, never for a private tab, and the window that takes the tab deletes it). A window of another profile, a window that is busy, that does not answer in 250 ms, that is closing, in full screen or minimized, on another virtual desktop, that waits for its own tab, whose file of tabs is held, or that has a drag of its own shows no guest: the drag goes on as if it were not Nea, and a release there opens a new window. A window that cannot make a private view takes no private tab. A window of many tabs that is moved by its title bar does not dock. The scroll position and the mute of the tab are kept: the new window scrolls the page back when it has loaded, and the sound stays off. This is the same for "Move tab to new window" and for a tab that is asleep. The old window can tell the new window to give the tab back (when the send fails) only in the 3 s after the new window took it; a later word is ignored, so a window that has its tab is never closed by a late or stray word. Verified (release build): a page scrolled to y=3000 and one scrolled to y=1750 had the same y in the new window after a drag out and after "Move tab to new window" (from the real menu, from the command, and for a sleeping tab); a cancel 4 s after the take left the window and its tab, one 1 s after the take closed the window, and a window that expected a tab and had none closed at once. A tab that is asleep has no picture taken and no scroll read: its copy shows the small picture of the tab card (or the window ground with the mark of the tab), and the new window loads the page from the top and shows no picture. A private tab shows its picture only in memory: no file is written for it. Escape while the tab is held cancels the drag: nothing drops, no window opens, the tabs go back to their order and groups before the press, and the live tab is the one that was live. The only tab of any window, the main window too, moves its window (live, as the pointer moves; the saved place of the window follows it; Escape puts it back where it was; a window that is out of sight for a guest and gets a tab meanwhile, a link from another program for example, ends the drag within 100 ms and comes back to its place, where it saves its place too); a maximized, minimized or full screen window does not move, and "Move tab to new window" does nothing for the only tab. Verified (release build, `SendInput`): the copy over the desktop, over the page and over the toolbar, in the dark and light themes; a release outside (the new window opens at the copy's rect, the address and the scroll are the same, the mute is kept, the source lost the tab, no picture file is left); Escape; back to the strip; a tear then a zone; the window that moves with its only tab; and a private tab. Docking (release build, `SendInput`, two windows of one profile and once three): the guest at the place under the pointer with the copy out of sight, the moves, the leave with the copy back, five trips in and out, the release (place, live tab, front window, scroll and mute kept, the old window without the tab, no second window, no picture file), an only-tab window that docks and closes, Escape (also from an only-tab window), a source that is killed, a source or a target that is frozen, a window of another profile, a private tab, and a release over the page of another window. The only tab of the main window (release build, `SendInput`): it docks into another window and leaves, the other window shows it at its place with the scroll kept, and the next start opens one window with all the tabs, no empty window and no file of tabs left; the same with three windows; a plain start while another window is open opens a fresh window and does not take the file of the open window; a main window that closed its only tab or held private tabs only, with another window closing last; a `session.json` that cannot be read is not taken and not written; the target killed 100 ms after its answer keeps the tab; the main window killed during the commit leaves the tab once or twice and never none (twice when it ends before its file of tabs is written, about 50 ms after the answer; once after); the window that moves with its only tab and goes back with Escape; a maximized only tab. A drop on a side of the page: the four cases of the rule, the field that chooses the other half and Escape in it, no hint where the drop changes nothing, and no hint with Split view off. The tab sent by message (release build, `SendInput`, each check in a profile of its own): `about:blank`, a `data:` address and `edge://version` cross with their exact address, and `view-source:` crosses as the address of the page (the engine reports that one); no address is on any command line; a private tab crosses with its title and no mark of its address or title is left in a file or in the trace; the new process killed after the spawn leaves the tab once (it stays in the old window); the new process killed after "taken" leaves it once when the old window ends 0.5 s or more later (6 of 6 runs; the old window writes its file of tabs as it lets the tab go, and the file was on disk 38 to 48 ms after the tab left, measured 5 times, where it waited for the 5 s save tick before), and a tab that docks into another window leaves once in the same case (6 of 6 runs, the old window killed 0.5 s after the answer); the old window killed in the 50 ms or so between the answer and that file, or before the answer, can leave the tab twice at the next start (once in the old file and once in the new one) and never none. Release to a visible new window, median of three: 198 → 129 ms for a local page and 187 → 140 ms for a real site (Wikipedia); the page loads in about the same time (521 → 512 ms and 1065 → 1143 ms), and no frame was blank (0 of 75). The ends of a drag: Escape, a lost capture, a cancel-mode message, Alt+Tab, a display change, a lock, the dragged tab closing and the window closing (`WM_CLOSE`: Windows ignores the Alt+F4 key and the close command while a mouse button is down) each end the drag, put the order and the live tab back, and a release afterwards changes nothing; a right or a middle button during the drag does nothing; a window that is out of sight, gains a tab, meets a display change or the end of the session saves its real place. A window over this one, of Nea or of another program (Notepad), takes the strip and the page where it is on top. A `session.json` that is held at the start, or a file of tabs that cannot be written, takes no tab and the tab is once in a new window; a picture file over its size cap is not read and is deleted; old `tear-*.jpg` files are swept; a `WM_COPYDATA` with a bad size or no data is answered with 0 and does no harm. A person checks docking and a tear across two monitors with different scales (the arithmetic is tested). Not verified live: a window that is cloaked on another virtual desktop (the rule is tested), the delivery of a late Enter after the 250 ms (the target did not receive it in either build), and the Alt+F4 key during a drag. |
| Spaces | Verified: swipe (to the next space, back, too short, past the first space, past the last space and back), switch with the shortcuts and Ctrl+K, move a tab, persistence, deferred restore and old session files. The swipe was sent as wheel messages: a person checks it on a real touchpad. A person checks the menus of a space and of a tab. |
| Profiles | Verified: separate folders and passwords for a second profile, its own process, the button and the title with two profiles, and nothing with one. The lock by script: no page shows while locked, the title, and the page back after the unlock. A person checks the menu, the Settings group, the desktop shortcut, the window that comes to the front, the Windows Hello and password prompts and the look of the lock screen. Read [Profiles](#profiles). |
| Tab groups | Verified: create, name, color, collapse, expand, persistence and split pairs in a group. Nea does not save private tabs. A test sent mouse messages to the Nea window to check the tab drag. A person checks the drag of the group label. |
| Reader mode | Verified (Readability). |
| Hide element for each site | Verified. You select the element with a click. Nea hides it before the page appears. A person checks the list of hidden elements (Ctrl+Shift+U), because it is a menu. |
| Floating video | Uses the Picture-in-Picture of the engine. Not verified in this pass, because it needs a page with video. |
| Ad and tracker blocking | Verified, with an exception for each site in the tab menu. It uses EasyList and EasyPrivacy. A small built-in list applies while they download. Read [privacy.md](privacy.md). |
| Links in a new tab | Verified with a probe of the engine (`tests/probes`): the page tells Nea of a middle click or a Ctrl+click on a link before the engine asks for the new window. Such a link opens in a tab behind the current one, as in Chrome; the next links from the same tab go after it, in the order of the clicks. Ctrl+Shift+click opens it in front. A person checks it in Nea. |
| Pop-ups | Verified with local pages. Nea blocks pop-ups that nobody asked for and ad pop-ups. You can allow pop-ups for one site from the tab menu. A pop-up opens as a tab that keeps its `window.opener`, and it can close itself. |
| Sign in to Google one time | Verified without an account: the session cookies stay after a restart, a discard and an engine restart. "Sign in with Google" pop-ups, the Google button and One Tap work (checked with the strict tracking prevention that Nea used until 0.1.24; Nea now uses the balanced level). No Chrome Sync. Read [sign-in.md](sign-in.md). |
| Trackers and cookie banners | Verified. Nea uses the balanced tracking prevention of the engine and blocks trackers with EasyPrivacy (strict hid the pictures of meta.com). It hides banners before the first frame (EasyList Cookie List). The sites that EasyList marks with `$generichide` (Gmail, Drive, Docs, Calendar and others) get only the rules written for them: the generic rules matched their short class names and hid their icons. |
| Passwords in Credential Manager | Verified, except the checks of the keys, of the front window, of the click delay and of the identity before a copy: a person checks those. Nea offers to save a password after a sign-in. It fills in a password only when you click an account in its list under the login field after the list has been in sight for half a second, or press an arrow key and then Enter on the keyboard while the list shows and Nea is the front window. A page cannot click the list, because the list is a window of Nea. A page can send key messages, so Nea moves the pick only while you hold the arrow key down, and fills on Enter only while you hold the key down, and only if you picked the account while Enter was up. A key pressed in another program does not count. Nea opens the list only under a field that is in sight in the page. On the user name or email field of a login, Nea turns off the engine's own list of what was typed there before (its form history), so that list does not open on top of Nea's. Other fields keep it. If you tap a key and Nea does not react, or click at once and Nea does not fill, do it again. Ctrl+Alt+L opens the panel. In the panel, Enter copies a password and Shift+Enter shows it. Both ask Windows to confirm your identity: with Windows Hello (PIN, face or fingerprint) when it is set up, as the profile lock does, and with the Windows password when it is not. Up to 0.1.47 only the password counted, so a PIN gave "Windows did not confirm your identity". After one successful check, Enter copies other passwords without a new check for 60 seconds, until the panel closes. Shift+Enter always asks. Nea clears the clipboard after 30 seconds. |
| Password import from other browsers | Done for Chrome, Edge, Brave, Vivaldi, Opera, Arc and CSV, all on the local computer. Not verified in this pass, because the tests do not read real profiles. The engine's right-click menu of a text field has **Import passwords**; it opened an engine page that a WebView2 view does not have ("can't reach this page"). That item now starts Nea's import at the pointer. A private tab does not show it. `tests/probes/context_menu_probe.rs` lists the items of that menu. |
| Passkeys | The engine sends WebAuthn to the Windows Hello dialog (`tests/probes/webauthn_probe.rs`, in the private test repository). Not verified in this pass. |
| Light, dark or system theme | Light and dark verified. "System" follows the Windows theme when it changes. |
| Bookmarks, history and downloads | Verified. |
| Default browser | The installed copy adds Nea to the list of browsers in Windows Settings → Apps → Default apps, for http, https, .htm, .html, .shtml, .xhtml and .pdf. **Make Nea the default…** in Settings → General opens that page. Windows does not let a program select itself: you select Nea there. Verified: a link from another app opens in a new tab, and when the window of the profile is open, the new process gives the link to it and stops (95 ms). A person checks the Windows Settings page. |
| Usage log | Off by default. Settings → About turns it on. Each minute, `usage.log` in the data folder gets the memory and processor time of Nea and its engine processes, and the tab counts. It also gets events: start, exit, failed navigations (the site only), engine failures, discards and memory pressure. A private tab leaves no site in it: Nea writes no event for a failed navigation of a private tab, and an engine failure of a private tab has no site. Nea does not send it. Verified: the samples, the events and the file limit (4 MB). Refer to [building.md](building.md#usage-log). |
| Bookmarks bar | Verified: chips under a top strip, tiles in the column, the overflow, the setting and its shortcut, click, Ctrl+click, middle click, rename, remove and the drag that reorders. In a drag the held bookmark follows the pointer and the others glide out of its way, as tabs do (since 0.1.47; before, they jumped). A test sent mouse messages to the Nea window. A person checks the menus. A middle click or Ctrl+click opens the bookmark in a tab behind the current one, and that tab loads at once. |
| Private tabs | Verified. They have their own InPrivate profile. Nea writes nothing to the history, the session, Ctrl+Shift+T or settings.json. On a WebView2 Runtime too old to make a private view, the tab closes and Nea says so in a toast, or in the empty window when no page is in view. |
| Chrome extensions | Verified: install with the "Add to Chrome" button of the Chrome Web Store (Nea asks first), load, remove, the button and pinned extensions. One normal window with every tab, tab groups and the new tab given back to store extensions: Claude in Chrome works from Claude Code (a probe extension ran the APIs in Nea). The limitations are in [docs/extensions.md](extensions.md). |
| Find in page | Verified. |
| Signed updates | Verified. Nea checks soon after it starts and then every 4 hours. **Check now** in Settings → About checks at once, also when the timed check is off, and says what it found; when a new version is ready the button becomes **Update** and restarts Nea into it. When a verified update is ready, the **Update** chip next to the gear (and **Restart to update** in the menu of the tab strip) restarts Nea into the new version and opens the tabs again. After any start, the sites that may notify and the two tabs used last before the active one load in the background, one at a time: the next starts when the one before ends its load, or after 30 s (none under memory pressure): the same tabs the memory policy keeps awake, so a restart does not leave them to load from the start when they are opened. Measured with small local pages: two tabs preloaded add about 115 MB of RAM at start. With **Load every tab at start** (Settings → Memory, off by default) every tab loads after them, one at a time, and then sleeps (suspended, not discarded). A load that is not done after 30 s stops, as with Esc: the page keeps what arrived, and its tab does not show a load that never ends. Before 0.1.39, a new tab started each 1.5 s; with 17 real sites, 6 heavy ones were still loading at 30 s, went to sleep in the middle of the load and showed a spinner until they were opened. The same test now ends with none. Opening one later resumes it instead of loading it again. Measured with 13 real sites (not signed in), 2 min after start: RAM 193 MB → 263 MB, private memory 1.29 GB → 2.07 GB (the same as opening each tab by hand), and opening a tab that was never shown 832 ms → 477 ms. A development build never downloads or installs an update. The updater uses the releases of this repository. |
| Script control | Verified. Read [building.md](building.md#script-control). |
| Settings | Verified: the pages General, Memory, Shortcuts, Privacy, Extensions, Profiles and About. Passwords are in Privacy, updates and testing are in About. Nea saves each change immediately. A person checks the Profiles page. Since 0.1.48 a page shows whole in one frame: before, it came together control by control over about 100 ms, with empty boxes and the last page's buttons still in place (recorded at 60 fps). |
| Web notifications | Unit tests cover the site keys, the toast text and a real toast in the notification center (an ignored test, without the pop-up). Not verified with a page in this pass. A person checks the question, the toast and its click. Read [Notifications](#notifications). |

[docs/benchmarks.md](benchmarks.md) compares the memory of Nea with Edge. [docs/memory.md](memory.md) tells how Nea keeps its memory low.

## Spaces

A space is a set of tabs with a name and a color, for example "Work" and
"Personal". The window shows the tabs of one space at a time. Go to a
different space to see its tabs. The tabs of the other spaces stay open in
the background. A new window has one space, "Personal".

- **Swipe:** put two fingers on the touchpad over the tabs (the top strip
  or the column) and move them to the side. The tabs move with your
  fingers, and the tabs of the next space (or of the previous space) come in
  beside them. Lift your fingers: if the tabs moved more than a third of the
  way, or if you swiped quickly, the other space comes in. If not, the tabs
  go back. One swipe moves one space. Before the first space, the tabs
  stretch a little and go back. With a mouse, hold Shift and turn the
  wheel over the tabs: each turn moves one space.
- **New space:** swipe past the last space (it must have one tab or more).
  A new, empty space comes in, and the field opens for its first tab. If you
  swipe back before you open a tab in it, Nea removes the new space. You can
  also right-click an empty area of the tab strip and select "New space":
  the field then opens to name it. New spaces are "Space 2", "Space 3"…
  until you rename them. Nea keeps at most nine spaces.
- **Shortcuts:** Ctrl+N makes a new space. Alt+1 … Alt+9 go to space 1
  to 9. Ctrl+Right and Ctrl+Left go to the next and the previous space,
  except in a text field, where they move the cursor by word. The tabs
  slide in from the side of the space, as with a swipe.
- **Ctrl+K** finds the tabs of all spaces. A tab of a different space shows
  the name of its space. Select it to go to its space and its tab.
- **Which space:** with two spaces or more, a top strip has a 2 px line
  in the color of the active space at its bottom. The column shows the color dot and the
  name of the active space at its bottom, next to the gear. When a switch
  is done (with a key, a swipe or a menu), the color dot and the name of
  the new space show on a small card at the bottom center of the page for
  about one second. The card does not take clicks or the keyboard. It moves
  with the window, and it does not show when the window is minimized or
  when a video fills the screen.
- **Go to a space:** click the name at the bottom of the column. The menu
  lists every space, with a check on the active one; select one to go to it.
- **Rename, color, delete:** the same menu, under the list of spaces (a
  right click opens it too). On a top strip, right-click an empty area of the strip and
  select "This space". The commands are "Rename space…", the color, "New
  space" and "Delete space (keep its tabs)". A deleted space never closes a
  tab: its tabs go to the space before it (the first space gives its tabs
  to the next one).
- **Move a tab:** right-click a tab and select "Move to space", then a space
  or "New space". The tab leaves its group. The two tabs of a split view
  pair move together.

Each space remembers its active tab. When you come back to a space, that
tab is active again. An empty space opens the field for a new tab. When you
close the last tab of a space, the window stays open.

Ctrl+Shift+T opens the last closed tab again with its pin, in the space where
you closed it (or in the active space, if that space no longer exists).

A switch is as fast as a tab switch. Nea moves the tabs from one list to the
other, shows one page and hides one. It creates no page and closes no page.
During a swipe, Nea draws only the tab strip: the page changes one time,
when you lift your fingers and the other space comes in. If the Windows
animations are off, the tabs do not follow the fingers, and the change is
immediate.
The tabs of the other spaces are background tabs: they go to sleep and are
discarded as all other background tabs.

The session keeps the spaces, their names, their colors and their active
tabs. At startup, Nea creates only the view of the active tab of the active
space (and of its split pair). A session file of an older version opens in
one space. A private tab stays in the space where you opened it, and Nea
never saves it.

## Profiles

A profile is a separate browser for one person or one role, for example
"Personal" and "Work". A profile keeps its own tabs, spaces, bookmarks,
history, passwords and site sign-ins, in its own window. Two profiles never
see the cookies, the history or the passwords of each other.

With one profile, nothing about profiles shows, except the **Profiles**
group in Settings. The data that Nea had before profiles is the first
profile, "Personal". It keeps its folders: nothing moves.

- **New profile:** in Settings → Profiles, type a name and click **New
  profile**. Nea gives it the next free color and opens its window. With
  **Add a desktop shortcut** (on by default), a shortcut "Nea (name)" on the
  desktop opens that profile.
- **Rename:** select a profile in the list, type the new name and click
  **Rename**.
- **Open:** select a profile and click **Open** (or double-click it). If its
  window is open, it comes to the front. If not, Nea starts it.
- **With two profiles or more:** a round button with the color and the
  initial of the profile shows in the tab strip. In the column it is at the
  bottom, left of the space mark. On a top strip it is left of the controls
  at the right. Click it to see the profiles: the current one has a check,
  select another one to open it. The menu also has "New profile…" and
  "Profile settings", which open Settings. The window title ends with the
  name of the profile, for example "Nea — Work".
- Deleting a profile is not available yet.

### Locking a profile

A profile can ask for Windows Hello before it shows its pages. It is off
for every profile, and nothing changes for a person who never turns it on.
It works with one profile too. In Settings → Profiles, select the profile
in the list:

- **Ask for Windows Hello to open it:** the profile opens locked.
- **Lock after:** when an open window of the profile locks again. *Never*
  (the default), *5 minutes away*, *15 minutes away*, *1 hour away* or *When
  the window closes*. "Away" is no keyboard or mouse input on the whole
  computer for that long (Nea looks every 15 seconds). With any choice but
  *Never*, the window also locks when Windows locks (Windows+L). *When the
  window closes* means it opens locked the next time, as the box does.

To turn a lock on, Nea first asks for Windows Hello once: a person who
cannot pass it cannot lock themselves out by mistake. Turning a lock off in
the window of that profile does not ask. Any change to the lock of another
profile asks too. When Windows Hello is not set up, the two controls are off
and Settings says "Set up Windows Hello in Windows Settings first" (Accounts
→ Sign-in options). A lock that is already on can still be turned off.

A locked window hides every page. The pages keep running: downloads and
audio continue. The tabs, the bookmarks bar, the field, the previews, the
menus and Settings do not show. The window title is "Nea — *name*
(locked)", so the taskbar shows no page title, and its thumbnail shows the
lock screen. The lock screen shows the profile's mark and name, why it is
locked ("Locked after 15 minutes away.") and **Unlock with Windows Hello**.
Enter or Space does the same; no other shortcut of Nea works. With two
profiles or more, **Use another profile** opens the profiles' menu. After
the unlock, the window is as it was: the active page shows and has the
keyboard.

If Windows Hello is not available when the window unlocks, Nea asks for the
Windows password of the account instead, so nobody is locked out of a
profile. Only the password of the account that runs Nea opens it.

The lock hides the pages from a person at the computer. It does not encrypt
the files of the profile. The options are in `profiles.json` (`lock`,
`lock_after`); a file from before the lock reads as "off".

Each profile runs in its own process (`nea.exe --profile <id>`; without the
argument, the first profile opens). Its files are in
`%APPDATA%\Nea\Profiles\<id>` and `%LOCALAPPDATA%\Nea\Profiles\<id>` (the
engine data is there too). Its passwords are in Credential Manager under
`Nea:p<id>:`. The list of profiles is `%APPDATA%\Nea\profiles.json`. The
profiles share the update (its state and the downloaded package) and the
cache of the filter lists. Profile numbers are never used again.

## Tab groups

Tab groups work as in Chrome and Edge. Right-click a tab to see these
commands:

- "Add tab to new group" (Ctrl+Shift+G).
- "Add to group", with the existing groups.
- "Remove tab from group".

A new group asks for its name in the field. Press Enter with an empty field
to keep the group without a name.

- **Tab strip on top:** each group has a label before its tabs. The label
  shows the name in the group color on a light tint of that color. A group
  without a name shows only a dot. A thin line of the same color joins the
  tabs.
- **Tab strip on the side:** each group is a row with a dot, the name in its
  color and an arrow. A group without a name shows the site of its first tab.
  Its tabs are below the row, with a small indent and a thin guide at the
  left.
- **Click the label** to collapse the group in 220 ms. The tabs fold and fade
  out, and the arrow turns. Only the label stays. On the side, the label shows
  the number of tabs. If the active tab was in the group, a visible tab
  becomes active. Ctrl+Tab skips collapsed tabs. If you select a collapsed tab
  with Ctrl+K or Ctrl+1…8, its group expands.
- **Right-click the label** to see these commands: "Rename group", the color,
  "New tab in group", "Collapse group" or "Expand group", "Ungroup" and "Close group".
  There are nine colors, from the brand hues. They are easy to read in light
  and dark.
- **Drag a tab** onto a different tab to put it in the group of that tab.
  Drop it onto a label to put it before that group, outside it. Drop it after
  the last tab to put it at the end, without a group. Drag the label to move
  the full group. The tabs of a group always stay together.
- Pinned tabs cannot be in groups. Private tabs can be in groups, but Nea
  does not save them. In the next session, the group comes back without them.
  The two tabs of a split view pair always stay in the same group.

The commands "Remove tab from group" and "Collapse or expand group" have no
default shortcut. You can assign a shortcut in Settings.

## Bookmarks bar

The bookmarks bar shows your bookmarks above the tabs, as Safari and Arc do.
It shows only when you have one or more bookmarks. Ctrl+D bookmarks
the current page.

- **Tab strip on top:** on the toolbar, after the address. Each bookmark is
  a chip with the icon of the site and the title. A long title stops at
  160 px. The address keeps at least half of the row; the bookmarks that do
  not fit go into the **»** menu at the right end. With the toolbar off, the
  bookmarks are a slim bar (28 px) under the strip, and the page moves down
  by its height.
- **Tab strip on the side:** square tiles at the top of the column, above
  the tabs, as the favorites of Arc. Each tile shows the icon of the site,
  or its initial. The tiles fill the width of the column, with up to three
  rows. The bookmarks that do not fit go into the **…** tile.
- When the pointer stops on a bookmark, a tooltip shows the title and the
  site.
- **Click** a bookmark to open it in the current tab. **Ctrl+click** or
  **middle-click** it to open it in a new tab behind the current tab. The
  new tab sleeps until you select it.
- **Right-click** a bookmark to see these commands: "Open in new tab", "Open
  in new private tab", "Rename…", "Remove" and "Hide bookmarks bar".
  "Rename…" asks for the name in the field.
- **Drag** a bookmark along the bar to change its place. The bookmarks panel
  (Ctrl+Shift+O) uses the same order. A new bookmark goes first.
- To hide or show the bar, use "Show bookmarks bar" in Settings → General, or
  Ctrl+Shift+B.

Nea keeps the bar in memory. A paint reads no file, and Nea measures the
titles one time for each change. A change in the bookmarks panel, Ctrl+D
and the commands of the bar update it immediately.

## Notifications

A site such as Slack can show notifications in Windows, as in Chrome.

- The first time a site asks, a question shows at the top right corner of
  its page: **Allow**, **Block** or **Not now**. Nea asks each site once.
  "Not now" lets the site ask again later.
- A notification shows as a Windows notification with the title, the text
  and the site. A click on it brings Nea to the front, on the space and the
  tab of the site. A silent notification makes no sound. Windows keeps the
  notifications that you did not close in the notification center until Nea
  closes.
- A notification that a page asks its service worker to show is shown the
  same way. The engine does not give those to Nea (it showed them in its own
  pop-up), so a page in Nea has no push messages: a subscription made
  before ends at the next visit, and the site sends its notifications from
  the open tab.
- A page that asks whether its service worker can show notifications
  (`'showNotification' in ServiceWorkerRegistration.prototype`) gets "no".
  Telegram Web asks this and, with "yes", sent some of its notifications to
  its service worker as a message: those came in the engine's pop-up and
  not in the notification center.
- A tab of a site that may show notifications does not sleep: a sleeping
  page sends nothing.
- Settings → Privacy shows how many sites you allowed or blocked.
  **Forget** clears all the decisions, and each site asks again.
- A private tab asks too, and its decision lasts until Nea closes.
- Only secure pages can ask: https, and http on the computer itself.

When a site shows its first notification, Nea registers its notification
name and icon for the current user in
`HKCU\Software\Classes\AppUserModelId\Nea.Browser`. It does this also for a
portable `nea.exe`. The uninstall removes it. The taskbar pins and the
shortcuts do not change.

## Manual checks

A person checks these items manually:

- The drag of tabs and of the split view divider.
- The menus with a real mouse and a real keyboard: tab, group, space, extensions, hidden elements, the bookmarks bar, the history of Back and Forward and the password import. A script checked how they open, their items, the keys, the submenus and how they close (`tools\menus.ps1`). A person checks the click outside a menu, the release of the right button on an item, a second monitor and a screen reader.
- The accounts of a sign-in.
- The floating video.
- The password import.
- The passkeys.
- The lock of a profile: the Windows Hello prompt over the window, the password prompt without Hello, the lock after Windows+L and the look of the lock screen in both themes.
- The notifications question, a toast from a real site, and a click on it from the pop-up and from the notification center.
