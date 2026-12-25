# Shortcuts

You can change all shortcuts in Settings (Ctrl+,).

| Action | Shortcut |
|---|---|
| Field | Ctrl+L (and F6, Alt+D) |
| Switch to tab by name | Ctrl+K |
| New tab / close tab / reopen closed tab | Ctrl+T / Ctrl+W / Ctrl+Shift+T |
| New private tab | Ctrl+Shift+N |
| Back / forward | Alt+Left / Alt+Right |
| Previous tab / next tab | Ctrl+Shift+Tab / Ctrl+Tab (and Ctrl+PgUp / Ctrl+PgDn) |
| Go to tab 1 to 8 / go to last tab | Ctrl+1 … Ctrl+8 / Ctrl+9 |
| New space | Ctrl+N |
| Go to space 1 to 9 | Alt+1 … Alt+9 |
| Previous space / next space | Ctrl+Left / Ctrl+Right |
| Previous space / next space, with the mouse | Shift+wheel over the tabs |
| Previous space / next space, on a touchpad | Swipe sideways with two fingers over the tabs |
| Open a link in a new tab behind / in front | Middle click or Ctrl+click / Ctrl+Shift+click on the link |
| Tab strip on top / on the side | Ctrl+Shift+S |
| Hide tabs / show tabs | Ctrl+S |
| Side tabs: icons only / with titles | Ctrl+Alt+S |
| Find in page | Ctrl+F |
| Duplicate tab | Ctrl+Shift+D |
| Copy address / paste and go | Ctrl+Shift+C / Ctrl+Shift+V |
| Reload / hard reload | F5 or Ctrl+R / Ctrl+F5 |
| Bookmark page | Ctrl+D |
| Show or hide the bookmarks bar | Ctrl+Shift+B |
| Bookmarks / history / downloads | Ctrl+Shift+O / Ctrl+Y / Ctrl+Shift+J |
| Reader mode | Ctrl+Shift+R |
| Floating video | Ctrl+Shift+P |
| Hide element / show hidden elements | Ctrl+Shift+H / Ctrl+Shift+U |
| Split view / close split view | Ctrl+Alt+N / Ctrl+Alt+Shift+N (a tab dragged to a side of the page also splits: when it has no pair, the field opens to choose the page for the other half, and Escape in it leaves the tab unsplit) |
| Add tab to new group | Ctrl+Shift+G |
| Focus left page / focus right page | Alt+Shift+Left / Alt+Shift+Right |
| Cancel a tab drag | Escape, while the tab is held (no drop; the tabs and the live tab go back as before the press). A drag also ends the same way when the window locks, closes or loses the front (Alt+Tab), when a menu or another program takes the mouse, or when the dragged tab closes. Over the page or outside the window it also removes the window that follows the pointer and opens none; over the strip of another window it also removes the guest tab there, and both windows are as before; a window with one tab (the main window too), which moves with the tab, goes back where it was |
| Passwords | Ctrl+Alt+L |
| Full screen | F11 |
| Zoom in / zoom out / reset zoom to 100% | Ctrl+= or Ctrl+wheel up / Ctrl+- or Ctrl+wheel down / Ctrl+0 |
| Settings | Ctrl+, |

Ctrl+Shift+T opens the last closed tab again, at its old place and with its
pin. It goes back to the space where you closed it. If that space no longer
exists, the tab opens in the active space.

To put the tab strip on top or on the side, use the **Tabs** list in
Settings → General ("On top", "On the side" or "Side, icons only"). **Hide
tabs** is in the same page. "Side, icons only" makes the column narrow: it
shows only the icon of each tab. The right-click menu of a tab, or
of the empty area of the tab strip, has the same commands: "Tabs on the
side", "Tabs on top" and "Show icons only" or "Show tab titles".

Another program can hold a shortcut for the full system. For example,
PowerToys often holds Ctrl+Shift+S. In that case, the shortcut list in
Settings marks the shortcut "Used by another program". Nea does not receive
that shortcut. Assign a different shortcut.

The engine does the zoom in and the zoom out. You cannot change these two
shortcuts. Nea does the reset (Ctrl+0), and you can change its shortcut.

These commands have no default shortcut: "Pin tab", "Keep site awake",
"Block ads on this site", "Allow pop-ups on this site", "Remove tab from
group", "Collapse or expand group", "New window" and "Move tab to new
window". You can assign a shortcut to them in Settings → Shortcuts.

"Move tab to new window" opens a window of the usual size and loads the
page again there. The tab goes to the new window in a message, and the old
window keeps it until the new one has it (refer to "More windows" in the
features). The mute of the tab and its scroll position are kept (the
same as for a tab that is dragged out of the strip), also for a tab that is
asleep. If the window has
only one tab, or the address of the tab may not go to another window (for
example `javascript:`), the command does nothing.

Ctrl+N makes a new space and opens the field to name it. "New space" is
also in the menu of the tab strip, and a swipe past the last space also
makes a new space.

Ctrl+Left and Ctrl+Right go to the previous and the next space only when
you do not type. In a text field they move the cursor by word, as always:
in the field, in the find bar, in Settings, and in a text field or text
editor of a page. If you click in a frame of a page (for example an
embedded video), Nea also treats it as a text field: click outside the
frame, or use Alt+1 … Alt+9.

Alt or F10 pressed alone does nothing. Nea has no menu bar, so the Windows
menu mode does not start: it would take the next key and hold back the
answers of the engine until a key or a click ended it. This holds in the window and in
Settings. Alt+Space still opens the window menu, and the Alt shortcuts that
Nea has (Alt+D, Alt+Left, Alt+1 and others) run as before.

The space shortcuts do not use Ctrl+Alt: on some keyboards (for example
Spanish), Ctrl+Alt is AltGr, which types characters. AltGr+1 types its
character and does not go to space 1.

Windows reports AltGr as Ctrl and Alt held together. Thus a shortcut with
Ctrl+Alt (Ctrl+Alt+S, Ctrl+Alt+L, Ctrl+Alt+N and Ctrl+Alt+Shift+N, or one
that you assigned) could run when you type a letter with AltGr, for example
ś, ł or ń on a Polish keyboard. Nea does not run a shortcut when both of
these are true: the **right** Alt key is down with Ctrl, and the layout of
your keyboard gives a character for the key you press with AltGr. Nea asks
Windows for each key press, and the answer is for the layout in use at that
moment. The key then types its character, in the field and in the windows
of Nea, and in a page. On a layout that has no AltGr character for the key
(for example US), Ctrl with the right Alt runs the shortcut. Nea looks only
at the right Alt key: Ctrl with the left Alt always runs the shortcut.

If you changed a space shortcut in Settings, your shortcut stays.
