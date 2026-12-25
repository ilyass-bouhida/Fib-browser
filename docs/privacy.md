# Privacy and data

## Blocking and privacy

All blocking controls are in two locations. The tab menu applies to one
site. Settings → Privacy applies to all sites.

### Ads and trackers (network)

Nea uses EasyList and EasyPrivacy and downloads them once a day. "Block ads
on this site" in the tab menu turns off the blocking for that site. It also
turns off the pop-up and cookie banner blocking for that site. It does not
change the tracking prevention of the engine.

### Pop-ups

- Nea always blocks a pop-up that a page opens without a click or a key
  press.
- Nea blocks a pop-up that opens after a click only if the lists identify its
  address as an ad. The lists use `$popup` rules or block a full ad server.
  This stops the popunders that open on the first click.
- Sign-in pop-ups open (Google, Microsoft, Facebook, Apple, GitHub, PayPal). A
  test with the real lists checks this. The pop-up keeps its `window.opener`
  and can close itself. Refer to [sign-in.md](sign-in.md).
- When Nea blocks a pop-up, the page shows "Pop-up blocked". To allow pop-ups
  for the site, select "Allow pop-ups on this site" in the tab menu.
- In a private tab, this permission stays until Nea closes. Nea does not save
  it.
- Nea does not change extension pages.

### Trackers and third-party cookies

The setting is "Block third-party cookies and trackers" in Settings →
Privacy. It is on by default. It uses the *balanced* level of the engine's
tracking prevention (off: the *basic* level).

- Until 0.1.24 Nea used the *strict* level. That level also blocked the
  pictures that a company keeps on its other domains: meta.com showed no
  pictures, because they come from fbcdn.net. The balanced level shows them.
- The scripts from Facebook, Google Analytics and Hotjar on other sites are
  still blocked: the ad blocker (EasyPrivacy) stops them, on every level.
- Sign-ins from Google, Microsoft, GitHub and Amazon continue to work. The
  Google button and One Tap on other sites can read the `accounts.google.com`
  cookies (measured), so Nea has no exception for Google.
- The engine blocks the cookies and the storage of these trackers. It does
  not block the cookies of the site that you visit, such as session cookies.
- The engine has no site exceptions for this level. The ad blocking exception
  of a site does not change it.
- Nea does not block third-party cookies from unknown trackers. WebView2 has
  no supported option for this. The only option that works is
  `--test-third-party-cookie-phaseout`. It is a Chromium test switch with no
  WebView2 documentation, so Nea does not use it.

### Cookie banners

The same setting controls cookie banners. Nea uses the EasyList Cookie List
from `secure.fanboy.co.nz`, which it downloads with the other lists. Nea
downloads it also when the setting is off, and then does not compile it.

- The list hides consent notices with its `##`, `domain##` and `#@#` rules.
- For each site, the list stops the consent-manager scripts that it names.
- When a document starts, it asks Nea for the rules of its site (about 180).
  Then it asks for the generic rules of each `#id` and `.class` that it
  contains, as uBlock does.
- Until the first frame, the document asks without a wait. Thus a banner does
  not appear before Nea hides it. These requests stay on the local computer.
- If Nea loaded all 15,000 generic rules into each page, each tab would use
  ~10 MB more. With this method, a tab uses less than 1 MB more. The page
  becomes ready ~15 ms later.
- If a banner stopped the page from scrolling, Nea lets the page scroll again.
- The list does not hide "accept or pay" walls (Spiegel, Corriere, The
  Guardian). This is intentional.
- The compiled list uses ~1.3 MB of Nea memory. When the setting is off, Nea
  does not compile it.

## Network

Nea has no accounts, no sync, no telemetry and no crash reporting of its own.
Nea itself contacts only these servers:

| Server | When | What |
|---|---|---|
| `easylist.to` (EasyList, EasyPrivacy) and `secure.fanboy.co.nz` (EasyList Cookie List) | At the first start, and then once a day. Nea wakes each hour and asks only when a day has passed since the last complete update. After a failure, Nea waits 4 hours, and twice as long after each next failure (up to one day). | The three filter lists. A request for a list that Nea has on disk carries the `ETag` of that copy: when the list did not change, the server sends no list (status 304). The user agent is `Nea`. Nea downloads the cookie list also when "Block third-party cookies and trackers" is off. No setting turns the download off. |
| `github.com` (the releases of this repository) | 20 seconds after Nea starts (not if a check ran less than 10 minutes before), and then every 4 hours. **Check now** in Settings → About checks at once. | The manifest `latest.json`, with the `ETag` of the last one. For a new version, also the package, from the download servers of GitHub. The user agent is `Nea/<version>`. Settings → About → "Check for a new version every 4 hours" turns off the timed check. A development build does not check. |
| `clients2.google.com`, and the host of the package (`clients2.googleusercontent.com`) | Only when you install an extension from the Chrome Web Store. | The extension package. The Web Store cookies of the engine profile go to `clients2.google.com`, and only when it refuses the first request. They go to no other host. |

The web engine makes all other requests: the pages that you open, their icons,
and what their scripts and your extensions ask for. The field sends nothing
until you press Enter, and then only to the search engine that you chose. The
suggestions come from the local history.

The installer of Nea opens the official WebView2 download
(`go.microsoft.com/fwlink/p/?LinkId=2124703`) in your browser. It does this
only when the WebView2 runtime is missing and you answer Yes. Nea does not
download the runtime.

### The WebView2 runtime

The WebView2 runtime is a Microsoft component, not part of Nea. It has its
own services, and Nea does not turn them off. Nea changes only these engine
settings: it turns off FedCM (`--disable-features=FedCm`), it sets the
tracking prevention level (see above) and it turns off the password saving of
the engine in normal tabs. Microsoft says this about the runtime:

- It follows the Windows **Diagnostic data** setting (Settings → Privacy &
  security → Diagnostics & feedback). It also collects the diagnostic data
  that it needs for performance and reliability, with any setting.
- It can send a crash dump of a failed engine process to Microsoft.
- Microsoft Defender SmartScreen is on by default. Nea does not change it.

Refer to [Data and privacy in WebView2](https://learn.microsoft.com/microsoft-edge/webview2/concepts/data-privacy).
The crash logs of Nea itself (`crash.log`, `hang.log`) stay on your computer.

## Local data

| Data | Location |
|---|---|
| Settings, open tabs, history, bookmarks, downloads, hidden elements, extensions | `%APPDATA%\Nea\*.json` |
| The addresses and titles of the tabs of each window other than the main one (private tabs are not written), so that the windows come back at the next start. A window that takes a tab by docking writes its file before it answers the window that gave the tab, so the tab is on disk before that window can close. A window that closes while another stays open deletes its file | `%APPDATA%\Nea\windows\<slot>.json` |
| Filter lists (ads, tracking, cookies) and Web Store extensions | `%APPDATA%\Nea\shield`, `%APPDATA%\Nea\extensions` |
| Sites with a blocking exception or with pop-ups allowed | `settings.json` (`shield_disabled`, `popups_allowed`) |
| Passwords | Windows Credential Manager (generic credentials `Nea:<origin> <username>`) |
| Site icons, up to 4 MB (never from private tabs) | `%APPDATA%\Nea\favicons` |
| A picture of the page of a tab that you drag out to a new window, or that you drop on the tab row of another window of the profile, for a moment (never from private tabs: their picture stays in memory, and so does the picture in the split hint's panel). While the tab is only held over another window's tab row, nothing is written: its address and title go to that window in memory only. At the release, the window that takes the tab saves its tabs to its own file (`windows<slot>.json`, or `session.json` for the main window) before it answers, so the tab is on disk before the old window closes | `%APPDATA%\Nea\looks\tear-*.jpg`; the window that takes the tab (the new window, or the one it docks in) deletes it when the page has painted, when the tab closes or another tab is chosen, or when that window closes; the old window deletes it if the new window does not start, or if the other window refuses the tab, does not answer, or is an older version. A window that reads such a file reads at most 16 MB of it. Each window also deletes, when it starts, the `tear-*.jpg` files that are older than 60 seconds: a window that died before it showed or deleted its picture left them |
| Cookies, cache and site data | `%LOCALAPPDATA%\Nea\engine` (a separate profile, not the Edge profile) |
| Downloaded update | `%LOCALAPPDATA%\Nea\update` |
| Installed program | `%LOCALAPPDATA%\Programs\Nea` |

### A tab that goes to another window

A tab that you drag out of its window, or move with "Move tab to new window",
goes to the new window **in a message from window to window**, in memory. The
command line of the new window has the place, the size, the name of the picture
file and the handle of the old window, and nothing else: no address, no title,
no pin, no mute, no scroll. Any program of yours can read the command line of
a process, so an address that was on it would not be private, and a private
tab's address and title are never on it (nor in a file of tabs, nor in the
picture folder, nor in the trace that `NEA_TRACE` writes). The new window takes
the tab only from the window that opened it, and only once: the window writes
its file of tabs to the disk first, and then it answers "taken". If the new
window does not start, does not answer in time, or cannot write its file, the
tab stays in the old window and the new window closes. The new window leaves no
file of tabs and no picture file when it gets no tab. The old window writes its own file of tabs, without the tab, as it lets the tab go (the file is on disk about 50 ms later), so a window that ends after that does not give the tab a second time at the next start; a window that ends in those 50 ms, or before the answer, can show the tab twice, once in each file, and never none. The old window can tell
the new window to give the tab back only in the 3 s after the new window took
it (the wait of the old window, 2 s, and 1 s more for a window that is busy).
A word of that kind that comes later is ignored: it is from no window that
waited for the answer, and it must not close a window that has its tab.

Only an address that the field opens goes to another window: `http`, `https`,
`file`, `about:`, `data:`, `view-source:` (of such an address) and `edge://`.
`javascript:` and every other kind do not. A tab whose address does not go
stays in its window, and the drag shows no window for it.


A page receives a saved password only when you click an account in Nea's
list after the list has been in sight for half a second, or press an arrow key
and then Enter on the keyboard while the list shows and Nea is the front
window. A script of the page cannot do this for you. The passwords panel asks
Windows to confirm your identity before it copies or shows a password.

Nea writes the JSON files atomically: it writes a temporary file and then
replaces the old file. Thus a power failure does not leave a partial file.
Each write has its own temporary file, so two windows of one profile never
write the same one. If another program holds the old file, Nea tries again for
a short time. Nea removes the temporary files that a crash left, when they are
more than one day old. If a file exists and Nea cannot read it, Nea does not
replace it with an empty one. For a file that Nea reads once at start
(settings, session, history, the list of extensions, the hidden elements), Nea
does not write that file again until it restarts. For a file that a change
reads first (bookmarks, downloads, the list of profiles), Nea does not make
that change. Thus a read that fails for a moment cannot replace your
bookmarks, downloads, settings, session, extensions or profiles with an empty
list.
The uninstaller removes the program and the downloaded update. When a
window of an older version is still open, Windows keeps that file and the
install folder: the uninstaller removes the rest (the shortcut, the entries,
the downloaded update) and reports the folder. Close the window and delete
the install folder. It keeps the
data for a new installation. To remove the data, delete these folders.
