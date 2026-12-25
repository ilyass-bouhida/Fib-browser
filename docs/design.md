# Design and motion

The native interface follows the language of a web design system. It uses
neutral grays, the ink as the primary for active items (black or white, no hue) and seven type steps. No text is
heavier than medium. The tokens are in `src/design.rs`. The motion is in
`src/anim.rs` (`curves` and `specs`).

## Tokens

| Token | Value in Nea |
|---|---|
| Page canvas / field canvas | `canvas` / `field` #FAFAFA |
| Window background (shell) | `chrome` #F5F5F5 |
| Hover / row | #F0F0F0 / #F3F3F3 |
| Ink | ink #171717, quiet #525252, muted #696969, subtle #929292 |
| Line | #E8E8E8, strong #D7D7D7 |
| Primary | The ink: #171717 (hover #404040) on the light shell, #EDEDED (hover #FFFFFF) on the dark one. Text on it is the ground: #FCFCFC / #141414. No hue |
| Tooltip | ink background #171717, text #FAFAFA, caption 11 px medium, padding 8×2, offset 8 px |
| Type | caption 11, small 12, body 13, emphasis 14; maximum weight 500 |
| Corners | mark 2, chip 4, control 6, field 8, tile 10 (the column's address field and pinned tiles, the tabs), panel 12. The address pill of the toolbar is fully round |
| Shadows | Active tab: `shadow-ring`. A 1 px ring outside the edge, black/0.09, and a drop 0 1 2 black/0.05. In the dark theme: ring white/0.08, drop black/0.3. The ring is one device pixel per 100 % on whole pixels. The same card is on the side strip and on the top strip. Focus halo brand/0.18 |
| Button | height 26 px, field corner, brand primary, outlined secondary |
| Checkbox | corner 4, `line-strong` border, hover brand/40, checked state in brand with a white check mark |
| Tab groups | Nine hues: gray, blue, red, yellow, green, pink, purple, cyan and orange. Light theme: the `ink` step of the hue. Dark theme: the `solid` step (the fill, ≥ 3:1 on the tab strip). The name uses the group color, moved 20% toward the ink (25% in dark). The name sits on a 10% tint of the hue (14% in dark). The contrast is ≥ 4.5:1 on the tab strip, on the tint and on hover. A test checks it. Tab strip on top: label height 22, control corner, small (12) medium text, as a tab title. A group without a name shows a 6 px dot. The line is 1.5 px. Tab strip on the side: the header row is 22 px, shorter than a tab row (34). It has a 5 px dot in the group color, the name (or the site of the first tab) in caption (11) regular (400) `ink_muted`, and a chevron. The header has no background, at rest or on hover. On hover the name goes to `ink`. The dot, the count and the chevron are centered on the middle of the lowercase letters. This position comes from the DirectWrite font metrics, not from the middle of the row. The chevron center is on the same x as the close button center of the tabs below it. A test checks this at 100, 125 and 150 %. The guide is one device pixel per 100 % wide (1 px at 100 % and 125 %, 2 px at 150 %), on whole pixels, in the group color without transparency. The dot is centered on the guide. The tab indent is 12 px. |
| Space | Shown only with two spaces or more. The ground of the strip does not change with the space. Top strip: a 2 px line in the `fill` at 80% at the bottom of the strip. Column: the mark on the row of the gear, from the column pad (8) to the first control less 2 px: 8 px pad, a 6 px dot in the `fill`, 6 px, the name in small (12) in `ink_muted` (`ink` on hover), at most 96 px, 8 px pad; no ground, at rest or on hover, as a group header; it does not show in less than 24 px. Name card: a popup of its own over the page (layered, no focus, no clicks), centered on the page area, 32 px above its bottom edge. 32 px high, round ends, `tab_active` with the card ring and a soft drop, 14 px pad, an 8 px dot in the `fill`, 8 px, the name in text (13) medium in `ink`, at most 240 px, 14 px pad. |
| Split drop hint | Shown while a held tab is over a zone of the page where a drop makes a split. Two popups over the page area (layered, no focus, no clicks; over the engine, under the floating tab): the scrim, as large as the page, and the panel over it, as large as the panel. A scrim over the whole page: black at 12% (20% in dark), with the corners of the page (the card's, or the window's own under a top strip). A panel on the half the tab would take, pulled in by the offset (8 px), with the panel corner (12): the picture of the page that is dragged, at its own size (one pixel of the picture for each pixel of the panel at the scale of the window; another scale resamples it) from the top of the panel, cut to the width of the panel where the content of the page starts and at the bottom, so that the panel is full of page from top to bottom (the content is found once for each picture, when it is made, from every fourth row of it, at most 256 rows: in each row from the first pixel that differs from the row's first one to the last that differs from the row's last one, the rows go in bands of 8, a band starts at the leftmost start of its rows and ends at the rightmost end (the first letter of a line has no ink in the rows of a descender), and the middle of the starts and the middle of the ends of all bands decide, so that a bar from edge to edge, or a coloured ground, does not; content wider than the panel puts its left edge 24 px from the left of the panel (at 100%; the panel starts at the picture's left edge when the content starts nearer than that), content that is not wider than the panel goes whole in the middle of the panel, and a page with no content found, a blank one, is cut around its middle; so that the text is not cut at the panel's left edge on a page whose text starts at the left, and a centred column on a very wide window is not lost in its margin) (the `field` ground shows only where the picture is narrower or shorter than the panel: on both sides of a narrow picture, and under a short one, which melts into the ground over its last 32 px; the panel's corners are cut to the panel corner); until that picture arrives, and for a tab that has none (a sleeping tab, a capture that failed), a wash of `ink_muted` at 28% (32% in dark) instead; a 2 px border inside its edge in the primary (`accent`) and a 1 px keyline outside it in `on_accent` at 90%. When the ink has no contrast with the page (white ink on a white page), the keyline has. A pill in the middle of the panel: 28 px high, round ends, `accent` ground, a 1 px `on_accent` keyline outside it, 12 px pad; a glyph of two 6 × 10 panes side by side, the target one filled, 6 px, then "Split left" or "Split right" in small (12) medium, `on_accent`. The pill does not show in a panel too small for it. The picture has no veil over it: the border, the keyline and the pill mark the panel, and the pill (its own ground and keyline) reads on a white and on a black page in both themes. The picture of a private tab stays in memory. The half that stays shows the page that stays: the one that was on screen when the drag began, laid out at the size that the drop gives it (the dragged page is hidden meanwhile, once its picture is in the panel); a page that is asleep is not woken for it, and then that half shows the dragged page under the scrim. Zones: a tab that may leave the window splits on the outer 25% of the page (at least 120 px) and keeps the zone up to 33%; the middle of the page shows no hint: there the tab is torn off and the tear window follows the pointer (next row). The strip, the toolbar, the bookmarks row and the outside of the window show no hint, and a tab that may leave shows the tear window there. |
| Guest tab | Shown in the tab row of a window while a tab of another window of the same profile is held over it. It is not a tab of the window: the strip draws one more tab at the place under the pointer, with the label and the mark of the page, the private look for a private tab, and the card of the live tab on it (the card jumps to it with no slide: the live tab of the window is not drawn as live while the guest is here). It is raised and follows the pointer along the row as a held tab does, within the same limits (the left edge of the first tab to the right edge of the last). It takes no click. The tab row of a top strip is the strip's height without its toolbar; of a column, the whole column. |
| Tear window | Shown while a tab that may leave the window is held out of the strip and not in a zone of the split hint: over the middle of the page, over the toolbar rows, or outside the window. A layered popup (per-pixel alpha, topmost, no focus, no clicks) owned by the main window. It looks like a Nea window with one tab: the window ground, the strip with the tab (the tab strip's own painter, so the tab, the toolbar, the address pill and the window buttons are the real ones), the corner of the window (12), a 1 px border inside the edge in `line`, and a soft shadow (28 px blur, 8 px drop, 34% black in light and 62% in dark). Under the strip and the toolbar is a picture of the page, fitted to the page's width. Its size is what the new window gets: the size of the window the tab leaves, at the scale of the monitor under the pointer, never more than that monitor's work area. It is the size that the person sees; the invisible resize frame that Windows adds on the left, the right and the bottom (7 to 8 px at 100%) is added only to the rect that the new window opens on, so the proxy and the new window show the same pixels. It keeps the pointer where it held the tab. Its opacity is 0.92 while it is held (the desktop and the page below show through), and 1 from the release until the new window is up. It fades in with the popover fade (100 ms, `ease`) at its place, with no change of size (a growth would draw it again for each frame, and the window can be 5120 px wide). Over the strip or a zone it goes at once, and the floating tab or the hint takes its place: they are never on screen together. While the tab is a guest in another window's strip, it is out of sight (kept, not drawn again); it comes back when the tab leaves that strip. |
| Profile button | Shown only with two profiles or more. The gear's twin: 30 × 28 px on the gear's row, control corner (6), the ghost ground of the gear (nothing at rest, `hover` under the pointer, a step deeper on a press). Column: at the column pad (8), left of the space mark, which starts 2 px after it. Top strip: left of the update chip, the zoom chip or the extensions (what is leftmost), with the same 2 px gap; the tabs make room for it. In it: an 18 px disc in the `fill` of the profile's hue (profile 0 is gray), with the initial in the tab mark type (medium), white on the light theme and #171717 on the dark one. The tooltip is "Profile". |
| Lock screen | A locked window draws it over the whole client area, on `chrome`; only the window buttons stay, on their caption row (as the hidden column's row). Centered, one under the other: a 64 px disc in the `fill` of the profile's hue with its initial in display (28) medium (white on the light theme, #171717 on the dark one, as the profile button); 16 px; the name in emphasis (14) medium, `ink`; 4 px; why it is locked and "Its tabs stay hidden until it opens." in body (13) regular, `ink_muted`, at most 480 px wide and 16 px from the edges; 24 px; the primary button "Unlock with Windows Hello" (the ink: near-black on light, near-white on dark), 32 px high, at least 200 px wide, 16 px pad, the field corner; 8 px; with two profiles or more, the link "Use another profile" in small (12) regular, `ink_muted`, `ink` on hover, the hand cursor; a note from the last try under it in small `ink_muted`. The block is centered in the window and never above the caption row. While a prompt is up, the button is at 45 %. No fades on this screen. |
| Window buttons | The Windows glyphs (dash, square, cross) at 8 px, with a 1 px stroke on whole pixels, in three 28 px wide buttons at the right end of the caption row, in Windows' order. At rest they sit on one faint capsule (a tab high, radius 7, 5% from `chrome` toward `ink`). On hover a segment goes 6% further (11% when pressed); under close it is red #C42B1C with white ink. The end segments keep the capsule's rounded end. All controls of a caption row have one margin on each side: left of Back, right of Close, above and below. In the collapsed row this margin is 6 px (6 + 28 + 6 = 40 px). In the column it is the column pad, 10 px (the row is 48 px, and the address field starts below it). The buttons and Back, Forward and Reload are on one center line. On a top strip the buttons are on the tabs' row, 6 px from the right edge. The gap from the last control before them is 12 px. Tests check this at 100, 125 and 150 %. Glyphs use `ink_muted` at rest and `ink_asleep` when the window is inactive. |
| Top strip | Two rows on one ground (`chrome`), 74 px. One air of 6 px everywhere: above the tabs, between the tabs and the toolbar, under the toolbar, and at the left and right edges. Tabs 28 px high, the tile corner (10), at most 220 px wide (pinned ones 36 px), then +; the window buttons close the tabs' row, on its line. The live tab floats as a pill (`tab_active` with the card ring); the others have no ground at rest and a faint 1 px `line` between two that rest side by side. The toolbar: Back, Forward and Reload (28 px), then the address pill, then the bookmarks, the chips, the extensions and the gear. The page runs edge to edge under the toolbar. Without the toolbar (setting "Toolbar with the address at the top" off): one 40 px row with Back, Forward and Reload, the tabs, the controls and the window buttons, the field opens over the page and the bookmarks are a band under the row. |
| Address pill | The top strip's address: 28 px high (the controls' height), fully round, from 8 px after Reload to 8 px before the bookmarks or the first control. Ground `hover` (`tab_active` under the pointer). At its left end, the site icon (two sliders, 12 px, `ink_muted`; `ink` on a page that is not secure: an address that is not https, or a host that had a certificate error in this run, also after the person went on past the engine's warning) in a 22 px round spot (`tab_active` under the pointer); then the host alone, in text (13) regular `ink`, centred. A click on the icon opens the site menu; a click on the rest, Ctrl+L and Ctrl+T type in the pill itself: the field takes its place and height, keeps the pill's icon where it was and the pill's ground under the pointer (`tab_active`), and its list opens under it. Opened (a click, Ctrl+L, Ctrl+T) the field takes the pill's place with no motion, no ring and no shadow: the pill takes the text cursor; the ring and the shadow come with the suggestions. |
| Column | 248 px wide, a 10 px pad. Under the caption row: the address field (36 px, tile corner, `tab_tile` ground, padlock on a secure page only (https and no certificate error for its host in this run), the host in `ink` and the rest in `ink_muted`), 10 px, the pinned tabs as tiles three a row (42 px high, 6 px gap, tile corner, `tab_tile`), 10 px, then the tab rows (34 px, 2 px gap; the icon 10 px from the edge, the title 10 px after it). That is the column without the toolbar. With the toolbar (the default) the toolbar of a top strip crosses the window over the column (40 px: Back, Forward and Reload, the address pill, the controls and the gear, the window buttons at the right), and the column under it has a top strip's sizes: a 6 px pad, pinned tiles and tab rows 28 px high, titles in the small text; the space mark is at its foot and the page card has 6 px of air. |
| Page card | Beside the column the page is a card: 8 px of air at its top, right and bottom, the panel corner (12), and a 1 px `line` ring just outside it. A corner near a corner of the window (Windows rounds it to 8 px) follows that curve: its radius is the window's less the air between them, at least 2 px, so the band of shell is as wide on the curve as along the sides. Maximized, the window is square and every corner is 12. The view is a window of its own, so its corners are four small layered windows over it (`src/corners.rs`) with the shell's ground and the ring, smoothed at the curve. A top strip has no card. |
| Zoom chip | 40 × 28 px, control corner (6). The percent is in caption (11) medium, `ink_muted`. The ground is `tab_tile`, as a pinned tab at rest. On hover, the ground goes to `hover` and the text to `ink`. A press, and each change of the level, flashes the ground to `line` for 150 ms. The gap to the next control is 2 px. |
| Update chip | 52 × 28 px, left of the zoom chip (or where the zoom chip goes), with the same 2 px gap. It shows only while a verified update waits for a restart. The zoom chip's corner, ground, hover and press. The text is "Update" in caption (11) medium, `accent`. On hover, the text goes to `accent_hover`. The tooltip is "Restart to update to x.y.z". |
| Bookmarks bar | Top strip: on the toolbar, after the address pill and 8 px from it; the pill gives them what it does not need and keeps at least half the row (and 320 px). Without the toolbar: a 28 px band under the strip, with one line under the band. Chips 24 px high, control corner (6), a ghost ground: nothing at rest, `hover` under the pointer, `line` for 150 ms on a press. The icon is 16 px, 8 px from the left edge, then 6 px to the title. The title is small (12) regular, `ink_muted`, `ink` on hover. A chip is 160 px at most, with a 2 px gap. The **»** button is 28 px wide at the right end. Column: tiles 36 px high and at least 40 px wide, stretched to fill the row, with a 2 px gap and the field corner (8). The ground is `tab_tile`, as a pinned tab, `hover` on hover. The icon (or the initial) is centered. Up to three rows; the last cell is the **…** tile. 6 px of air under the tiles. |
| Menu | One component (`src/menu.rs`) draws each menu: the tab, the group, the space, the bookmark, the extensions button, the history of Back and Forward and the lists of the other features. The panel uses `field`, the panel corner (12), a 1 px ring (black/0.08; white/0.12 in dark) and `shadow-pop` (0 1 3 black/0.06 and 0 12 32 -8 black/0.18; 1.6 times as strong in dark). Padding 4. A row is 28 px high with the field corner (8), thus the corners of the row and the panel have one center. The text is text (13) regular in `ink`, 8 px from the edge of the row. A disabled item uses `ink_asleep`. A note (a line that only informs) is small (12) in `ink_muted`. The highlight is `selection`, with no animation. A check mark (1.5 px stroke, `ink`) or a 10 px color dot is in a 16 px column before the label, then 8 px. The keys of a command are small (12) in `ink_muted` at the right end, at least 24 px from the label. A submenu arrow uses `ink_muted`. In a color list, the dot is before the label and the check mark is at the right end. A separator is one line in `line` across the panel, in a 9 px block. Width 176 to 360 px; a longer label gets an ellipsis. A submenu covers 4 px of its parent, with its first row level with the row that opens it. A list too long for the screen scrolls (wheel, arrow keys) and shows a 16 px band with an arrow at the end that has more rows. |
| Back, forward, reload | 28×28 buttons with a ghost background and hover. A disabled button uses `subtle` and has no hover. Stroke 1.5 px. |

The dark theme is specific to Nea, because the design system has no dark
theme. It keeps the same steps and roles, in reverse. The primary is the ink, so
it is white on a dark background.

Two items from Search agree with this language and did not change:

- Tabs are soft backgrounds on the tab strip.
- Private tabs use purple.

## Motion

The UI thread runs one step above normal priority (`THREAD_PRIORITY_ABOVE_NORMAL`, as Chromium's UI thread). It draws in software what the pointer moves: a dragged tab or bookmark, the highlight of a menu. With every core busy (an emulator, a build), at normal priority it waited its turn: a menu row took 10 ms at the median, 116 ms at the 95th percentile and 270 ms at worst. One step above normal, 2 ms and 4 ms. The engine's processes keep their priority.

| Item | Duration and curve |
|---|---|
| Hover and press on buttons, tabs and rows | 150 ms, `ease-out` (0, 0, 0.2, 1) |
| The field and its list | It opens as a macOS panel (Spotlight). It grows from 0.96 with the spring in 320 ms, with most of the growth in the first 100 ms. The fade takes 140 ms, `ease-out`. It closes in 150 ms, `ease`: it shrinks to 0.96 and fades out. In the middle position, it grows from its center. In the top and bottom positions, it grows from its edge, with 4 px of travel. |
| Menu | It shows at once, with no animation: the first frame is the full menu. It closes with a 100 ms fade, `ease`. A submenu shows and closes at once. The pointer rests 180 ms on an item before its submenu opens. |
| Settings (dialog) | 100 ms, `ease` |
| Tooltip | 600 ms delay, 100 ms to open, 80 ms to close. It closes after 100 ms. If a different tooltip closed less than 300 ms before, it opens with no delay. |
| Toast and password bar | 396 ms to open with a `linear()` spring (it goes to 1.038 and settles). It moves up 6 px. 400 ms to close. |
| Split view focus line | 200 ms, `ease-out` |
| Split drop hint | It shows after the pointer rests 80 ms in a zone, so a sweep over the page toward the edge of the window shows nothing. The panel rises from 12 px lower to its place with the morph (200 ms, `--ease-out-strong`), while the whole hint fades in with the popover fade (100 ms, `ease`); its size does not change. To the other half, the panel moves with the shift (160 ms, `--ease-out-strong`) from where it is, also when it was moving; the pill goes with it. It goes with the popover fade (100 ms, `ease`). The scrim is drawn once and only its opacity moves. The panel's popup is drawn once, at its final size (the picture goes in with memory writes, as the tear window's page does, and costs about what the wash cost: at 5120 x 1392 a draw takes 19 ms, 5.8 ms of it the picture (24 ms for the first one); at 1400 x 900, 4.5 ms, 1.0 ms of it the picture (5.5 ms for the first one); where the content of the picture is was found before, once, on the worker that decodes it and never on the UI thread, in 0.2 ms for a picture 1384 x 818 and 0.3 to 0.7 ms for one 5120 x 1318), and then only moved (the rise and the slide) and faded: its picture is not drawn again, so it ends on its pixels. A frame costs one move of a popup, not a draw of what the panel covers (at 5120 x 1392 a draw of the growing panel took 19 to 21 ms a frame; now a frame takes 0.36 ms on average and 1.2 ms at most, measured in 150 frames at 5120 x 1392 and 176 at 1400 x 900). Nothing draws or ticks while nothing moves. Reduced motion: it shows and goes at once. |
| Tear window | It fades in with the popover fade (100 ms, `ease`) and then it is only moved: it follows the pointer with one `SetWindowPos` for each move of the pointer (0.75 ms on average at 5120 px wide), and is not drawn again by a move. It is drawn again once when the full picture of the page arrives. At the release it stays at full opacity until the new window says that it is on screen, or 3 s pass, and then it fades out with the popover fade (100 ms, `ease`). Going over the strip or a zone it goes at once (the floating tab or the hint comes in with its own fade). When the tab becomes a guest of another window it fades out with the popover fade (100 ms, `ease`) and keeps its picture; when the guest leaves, it fades in again with the same fade, at the pointer, only moved (no new draw). Reduced motion: it shows and goes at once. |
| Guest tab | It comes in at once, with no fade of its own: the tabs of the strip make room with the motion of a reorder (the neighbor tabs' own curve and duration), and the guest is raised and follows the pointer as a held tab does. A move to another place makes room again the same way. On a release the guest glides from its raised place to its slot and becomes the tab, as a held tab does on its release. When it leaves, the tabs close the gap. The pointer enters the strip at its edge and leaves it only when it is 12 px (at 100%; scaled with the window) off the row, as a held tab is pulled out: the edge does not make the guest flicker. No new motion constant: the 12 px is a distance, not a time. |
| Active tab background on a tab switch | No motion: it is on the new tab in the frame the page changes. A slide over the tabs between them was one more thing that moved after the switch. When a group folds over the live tab, it fades in on the next one. |
| Neighbor tabs that make space (move, open, close) | 160 ms and 200 ms, `--ease-out-strong` (0.23, 1, 0.32, 1) |
| Tab strip column that comes back | 250 ms, `--ease-move` (0.77, 0, 0.175, 1) |
| Group collapse or expand | 220 ms, `--ease-out-strong`. The tabs fold into the label (or come out of it) and fade. The arrow turns and the group line fades. The adjacent items move with the same curve. If the active tab is in the group, its background does not move. It fades in on the tab that replaces it. |
| Label of a new group | 200 ms, `--ease-out-strong`. It opens and fades in, as a new tab does. |
| Space switch | The whole tab list slides sideways; the other space's list comes in beside it, one tab-area width away. A key: 200 ms, `--ease-out-strong`, from the side of the space. A swipe: the list follows the fingers (600 wheel units are one width) and, when the wheel stops for 120 ms, goes on to the other space (past a third of the width, or a flick of 3 widths a second) or back, in 200 ms, `--ease-out-strong`. Past the first space: a rubber band, at most a quarter of the width. Nothing in the list moves on its own during a switch. The line and the mark change at once. The name card comes in when the switch is done, as a toast (396 ms spring, up 6 px), stays 1 s, and goes as a toast (400 ms, down 6 px). It does not show while the fingers pull. Reduced motion: no slide; the card shows and goes at once. |
| Checkbox check mark | 75 ms |
| Loading ring | 1 turn/s, at 20 frames/s, as Tailwind's `animate-spin` |

Nea calculates the CSS curves as the browser does:

- `cubic-bezier` with Newton's method and, if necessary, bisection.
- The `linear()` spring with the same points.

The tests compare the results with the Chromium values.

An interrupted animation continues from its current position. It does not
jump. When a hover reverses halfway, the return time is proportional to the
distance that the item moved.

If the Windows interface animations are off (`SPI_GETCLIENTAREAANIMATION`),
all items move to their final position immediately.

## Intentional differences

- **The field scales with an image of itself.** A window with a native
  `Edit` control cannot scale. During the open and close animations, the
  `Edit` window is invisible (opacity 0) and already has the keyboard focus.
  The background window draws the full field from a snapshot. The snapshot
  contains the background, the shadow and the `WM_PRINT` output of the field
  and its child windows. Nea resamples the snapshot in each frame at the
  current scale and opacity. The last frame is the snapshot without changes.
  Thus the change to the real windows does not change a pixel. Nea releases
  the snapshot and the frame bitmap at the end. Settings does not scale. It
  only fades.
- **Nea draws the placeholder of the field.** The cue banner of the `Edit`
  control uses the system gray, and you cannot change its color. When the
  field is empty, Nea draws the placeholder in `ink-muted`. The contrast is
  more than 4.5:1 in light and dark. Nea uses the font of the `Edit` control
  and the position of its first character.
- **The field is a pill in two windows.** Windows rounds only a few fixed
  pixels. The lower window uses per-pixel alpha (`UpdateLayeredWindow`). It
  has the smooth shape, the ring and a shadow in three layers: contact, key
  and ambient. The ambient layer is wide and diffuse, as in macOS panels. The
  upper window contains the `Edit` control and the list. A region one pixel
  inside the edge clips it. The steps of the region fall on the plain
  background below. Thus the visible edge is the smooth edge. When the list is
  open, the field side stays round. The list side uses the dialog corner
  (16 px).
- **At the bottom position, the list reads upward.** The first suggestion is
  next to the field. The Up key moves into the list, as in fzf. Find in page
  never uses the middle position, because the page centers each match there.
- **The tab strip column animates only when it comes back.** When you hide
  it, it disappears immediately. Thus the page gets the space with no wait.
  It slides in only when you show it, or when you leave full screen. A
  window that comes back from the taskbar shows the column at once.
- **Nea draws its menus.** A Windows menu (`TrackPopupMenu`) has the
  system colors, type and corners, not those of Nea. Each level of a Nea
  menu is a small window with per-pixel alpha, as the field's backdrop
  is. The windows never take the activation or the keyboard focus, thus
  the page keeps its focus and its selection, as with a Windows menu.
  While a menu is open, two low-level hooks and one window event give
  the keys to the menu and tell it about a click outside it or a different
  program in front. When no menu is open, nothing of the menus is alive:
  no window, no bitmap, no drawing target, no timer and no hook. The combo box lists in Settings and the window menu (Alt+Space, or
  a right-click on the caption) stay the Windows ones. The menu of a page
  is the engine's.
- **A menu does not animate when it opens.** The design system opens a
  menu in 120 ms. Nea shows the full menu in the first frame, because a
  menu is read and used at once. Only the close has a fade.
- **A letter moves the highlight in a menu and selects nothing.** Windows
  runs an item at once when its first letter is the only match. Nea only
  moves the highlight. Press Enter to select the item.
- **A menu takes the keys, but not the shortcuts.** While a menu is open,
  the arrow keys, Home, End, Enter, Space, Escape, the letters and all
  other keys go to the menu and not to the page. A key with Ctrl or Alt
  closes the menu and then does what it does without a menu. Alt, the
  Windows key and F10 close the menu. The volume keys and Print Screen
  go on as usual.
- **A menu tells a screen reader less than a Windows menu.** A Nea menu
  has no accessibility tree: its items are not objects that a screen
  reader can list, and the menu does not have the system focus. When a
  screen reader runs (the Windows flag `SPI_GETSCREENREADER`), Nea sends
  the menu start and end events, and for each change of the highlight it
  sets the name of the menu window to the item (with "checked", "not
  checked", "submenu" and its keys) and sends a name change and a focus
  event for that window. Without a screen reader, Nea sends no event:
  each event took about 1 ms on the test computer.
- **No `DwmFlush`.** `DwmFlush` blocks the interface thread until the next
  compositor frame. The clock is one 15 ms timer. The timer exists only while
  an item moves.
- **You rename a group in the field.** Chrome opens a bubble with the name
  and the palette. Nea uses the field for the name and the label menu for the
  color. Thus Nea has no extra window to maintain.
- **The gear has no accessible name.** No drawn button has UIA support yet.
  This is separate work for the full tab strip.

## How to see the motion

- `tools/frames.ps1` records the intermediate frames of an animation. It
  starts the trigger and captures with PrintWindow every N ms. It composes
  each layered window with its current opacity and makes a strip of frames.
- Each frame takes about 300 ms to capture, because PrintWindow captures the
  full window with its WebView. Thus a short animation gives no intermediate
  frames. To record the field animations, make a build with the field
  durations multiplied by 8.
- `NEA_BENCH=1` adds the `anim` key to the pipe's `state`. It contains the
  frame count, the worst frame and the number of frames over 16 ms.

## Logo

The logo is a white feather on a graphite square with round corners. The
graphite goes from #51515C at the top to #27272F at the bottom. The feather
shows lightness. It points up, which shows forward movement. The graphite is
neutral on purpose, like the rest of the window.

A script makes the feather, not a person. A few numbers in `tools/logo.py`
set its shape. They give the curved rachis, the width of each vane, the
angle of the barbs and the positions of the splits.

- `python -I tools/logo.py` is the source. It writes these files:
  - `assets/logo/nea.svg` (light).
  - `nea-dark.svg` (dark: a white and silver feather on near black).
  - `nea-mono.svg` (the feather only, in `currentColor`).
  - `nea.ico` (16 to 64 in BMP, 256 in PNG).
  - The previews in `docs/logo/`.

  Do not edit the SVG files.
- Below 48 px, the barbs and the thin splits become unclear. Thus the small
  sizes use a simpler feather (the `DETAIL` table). It is larger in the
  square, has no barbs, has one deep split and has a thicker rachis.
- `build.rs` embeds the `.ico` as resource 1 with `nea.rc`. The exe contains
  only the light icon, because Windows does not change the icon of an exe
  with the theme.
