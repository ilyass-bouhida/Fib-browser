<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/nea-dark.svg">
    <img src="assets/logo/nea.svg" width="96" height="96" alt="Nea logo: a white feather on a graphite square">
  </picture>
</p>

<h1 align="center">Nea</h1>

<p align="center">Nea is a Windows browser that uses little memory. It has one tab strip, one field and the page.</p>

<p align="center">
  <a href="https://github.com/Agustin-Delgado/nea/actions/workflows/ci.yml"><img src="https://github.com/Agustin-Delgado/nea/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/Agustin-Delgado/nea/actions/workflows/release.yml"><img src="https://github.com/Agustin-Delgado/nea/actions/workflows/release.yml/badge.svg" alt="Release"></a>
  <a href="https://github.com/Agustin-Delgado/nea/releases/latest"><img src="https://img.shields.io/github/v/release/Agustin-Delgado/nea" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 and 11">
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/showcase/01-tabs-top-dark.png">
  <img src="docs/showcase/01-tabs-top-light.png" alt="Nea with the tab strip on top and a page open">
</picture>

Nea has one slim toolbar (back, forward, reload and the address), no start
page, no accounts and no telemetry of its own. You use one field for
addresses and searches. Nea is written in Rust. Its native Win32 interface is
drawn with Direct2D. It uses the WebView2 engine that Windows already
includes. That engine is a Microsoft component: see [Privacy](#privacy).

## Why Nea uses little memory

The program itself uses a few MB. A tab that you leave goes to sleep in
seconds: its scripts and timers stop. Then Nea takes the pages of that tab
out of the working set of its process. These pages are not freed. Windows
keeps them in a compressed store in RAM, or writes them to the page file,
and the commit of the tab stays. The tab is not closed, so it comes back as
it was, with no load. At startup, Nea creates only the view of the active
tab. The [comparison](#comparison) gives the working set and the memory
that the system really gives up.

## Comparison

| | Nea | Edge | Chrome | Brave |
|---|---:|---:|---:|---:|
| **Memory (private working set)** | | | | |
| One blank tab | 119 MB | 165 MB | 245 MB | 200 MB |
| 20 heavy sites, open | 107 MB ⁷ | 2620 MB | 2893 MB | 2654 MB |
| 20 heavy sites, 5 min with no input | 23 MB | 2726 MB | 3241 MB | 2519 MB |
| 20 light pages, open | 60 MB | 403 MB | 435 MB | 448 MB |
| 20 light pages, 5 min with no input | 16 MB | 417 MB | 461 MB | 462 MB |
| **Other memory measures (20 heavy sites, 5 min with no input)** | | | | |
| Commit of the process tree (private bytes) | 2462–2563 MB | 3134–3143 MB | not measured | not measured |
| Memory taken from the system | 653–757 MB | 2717–3315 MB | not measured | not measured |
| **Size** | | | | |
| Installed size | 3.6 MB ¹ | 1177 MB | 527 MB | 1104 MB |
| **Features** | | | | |
| Engine | WebView2 (Chromium) | Chromium | Chromium | Chromium |
| Blocks ads by default | Yes | No ² | No | Yes |
| Extensions from the Chrome Web Store | Partly ³ | Yes | Yes | Yes |
| Accounts and sync | No | Yes | Yes | Yes |
| Telemetry on by default | None from Nea ⁶ | Yes | Yes | Yes ⁴ |
| Built-in AI assistant | No | Yes (Copilot) | Yes (Gemini) | Yes (Leo) |
| Open source | Yes (MIT) | No | Partly ⁵ | Yes (MPL 2.0) |

Each browser opened the same pages with a new profile, with nothing forced,
on the full process tree. "Heavy sites" are 10 real sites, each two times:
Wikipedia, GitHub, MDN, YouTube, Reddit, Infobae, La Nación, Amazon, Stack
Overflow and NYTimes. All the figures were measured on one day, 2026-12-08,
except the installed size of Nea (see the bullet "Installed size").

- **Private working set** (first group): the pages of the process tree that
  are in RAM and private to a process. The trims of Nea act on this counter
  directly (they empty the working set of the engine processes), so it is
  the figure most favorable to Nea. The trimmed pages are not freed: see
  [Why Nea uses little memory](#why-nea-uses-little-memory).
- **Commit and memory taken from the system** (second group, 2026-12-08,
  two runs on a quiet machine; the ranges are the two runs). Commit is the
  private bytes of the process tree, as the mean of the samples from 2 to
  5 min: memory that the system promised, which counts against RAM plus the
  page file. "Taken from the system" is the rise of available memory when
  the browser closes after the 5 min. At rest, Edge takes 3.6 to 5.1 times
  what Nea takes (about 4 times; two runs). Just after the pages open, it
  takes 2.3 times: Nea takes 1214 to 1324 MB and Edge 2810 to 3011 MB. The
  tree of Nea has 18 to 22 % less commit than that of Edge (mean of the
  samples from 2 to 5 min), and 22 to 27 % less at the sample at 5 min. The
  commit counter of the whole system shows no clear difference: when the
  browser opens, the two runs gave 1 % less for Nea in one and 7 % more in
  the other. About 0.5 GB of the memory that Nea takes is the compressed
  store that holds its trimmed pages (480 and 577 MB when the tabs open).
  The tool measures only Edge with these counters, so Chrome and Brave have
  no figure for them.
- **Rest is a snapshot.** The trims at rest come each 60 s, so the figure
  depends on the moment of the sample. In the runs of 2026-12-08, the working
  set of Nea was 19.6 to 39.7 MB in the 3 runs of the table and in the 8
  samples from 2 min on of the two runs of the second group. On 2026-12-01,
  with the light pages and no input, Nea gave 2 to 38 MB from one run to the
  next.
- **Runs.** One blank tab: the median of 3 runs for each browser, each the
  median of 3 samples (Nea 118.6, 118.9 and 118.7 MB; Edge 164.8, 161.9 and
  166.9; Chrome 244.6, 242.6 and 244.8; Brave 199.5, 199.5 and 202.1). The
  other rows are the median of 31 samples taken 2 s apart, in one run, except
  Nea with the heavy sites (3 runs: open 181.9, 102.9 and 107.4 MB; at rest
  21.2, 39.7 and 23.3 MB; the median is in the table). Thus the Edge,
  Chrome and Brave cells of those rows, and the light pages of Nea, are one
  run, and their spread from run to run was not measured. The figures are
  rounded to the nearest MB.
- **Machine and versions.** Windows 11 Pro (10.0.26200) with 32 GB of RAM
  and a Ryzen 5 2600. Edge 158.0.4370.61, Chrome 158.0.8127.108, Brave
  158.1.100.62 and the WebView2 runtime 158.0.4370.61. The Nea of the table
  is the development build of 2026-12-08 after release 0.1.45 (`nea.exe` of
  3,781,120 bytes). Release 0.1.46 is that code plus two later changes of
  the memory policy at Low pressure (the park before the suspend also runs
  at Low). The scenarios of the table do not reach them: they have no
  memory pressure. A check of 0.1.46 on 2026-12-09, Nea alone, built from
  the release tag, gave 118.9 MB for one blank tab, 133.1 MB open and
  32.5 MB at rest for 20 heavy sites, and 59.7 MB open and 14.4 MB at rest
  for 20 light pages. Each figure is inside the spread of 2026-12-08 where
  that spread exists (the light pages had one run): see
  [the check of 0.1.46](docs/memory.md#2026-12-09-release-0146-nea-alone).
  The real sites change from day to day, so compare only figures of one
  day. No machine with less RAM was measured: see
  [Machines with little RAM](docs/memory.md#machines-with-little-ram).
- **Blocker.** Nea blocks ads by default, and Edge and Chrome do not. This
  lowers the "open" figures of Nea: with the blocker off, an earlier version
  had 735 MB open, against 416 MB with it on (2026-11-27).
- **Installed size.** The sum of the sizes of all program files of the
  current version, with no user data, in MB of 1,048,576 bytes. Edge, Chrome
  and Brave were measured on 2026-12-08: Edge 158.0.4370.61, Chrome
  158.0.8127.108 and Brave 158.1.100.62. Nea is `nea.exe` of release 0.1.46
  as published (3,783,168 bytes, read on 2026-12-09 from the release, not
  downloaded). An older Edge version folder that Edge keeps for a time is not
  counted.
- **Coming back.** A tab that comes back from sleep answers a script in the
  page after a median of 132 ms (10 tabs, maximum 198 ms, 2026-12-07), with
  no load. The trimmed pages were still in RAM: a return from the page file
  on a slow disk was not measured.

1. `nea.exe` only (3,783,168 bytes, release 0.1.46 as published). Nea needs
   the WebView2 Runtime (1152 MB on disk), and Windows 11 includes it. On a
   PC with Edge, the files of the runtime and of Edge of the same version are
   hard links to the same data. So the runtime adds almost no disk space of
   its own there: Edge and the runtime together take 969 MB.
2. Edge blocks trackers, not ads.
3. Some extension APIs are not available: see
   [docs/extensions.md](docs/extensions.md).
4. Brave sends private product analytics (P3A) by default.
5. Chromium is open source. Chrome adds closed parts.
6. Nea sends no telemetry. The WebView2 runtime that Nea uses is a Microsoft
   component: it follows the Windows diagnostic data setting, and it can
   send crash reports and SmartScreen requests to Microsoft. Read
   [Privacy](#privacy).
7. The figure is the median of 31 samples from 10 to 70 s after the last
   page loaded, and the median of 3 runs (181.9, 102.9 and 107.4 MB). One
   sample taken in the first 25 s or so after the last load can read from
   about 150 MB to about 1,600 MB: the tabs that just loaded stay awake
   until the next sleep tick (each 15 s). The 218 MB that this row had for
   version 0.1.33 (2026-12-01) was not reproduced, and its cause is not
   known.

The runs, the method and the limits are in
[docs/memory.md](docs/memory.md#results). The tables of the same day are in
[docs/memory.md](docs/memory.md#2026-12-08-the-same-day-comparison-of-four-browsers),
the tables of 2026-12-07 are in
[docs/memory.md](docs/memory.md#2026-12-07-three-measures-of-memory), and
`tools/system-memory.ps1` repeats the second group. The older single-page
scenarios are in [docs/benchmarks.md](docs/benchmarks.md): they are from
2026-11-20, with another build, and they are not the source of the figures
above.

## Features

- **One field** for addresses and searches, with suggestions from the local
  history. Nea sends nothing until you press Enter.
- **Tab strip on top or on the side.** You can hide it, or make the column
  narrow with only the icons (Ctrl+Alt+S). It has pinned tabs, colored groups
  and a search for tabs by name.
- **Split view**: two pages side by side.
- **Private tabs** with their own InPrivate profile.
- **Reader mode**, **floating video** and **hide element** for each site.
- **Passwords** in Windows Credential Manager. You can import them from
  Chrome, Edge, Brave, Vivaldi, Opera, Arc or a CSV file. Nea cannot read
  passwords under Chrome's app-bound encryption: it tells you, and you export
  a CSV from that browser.
- **Bookmarks, history and downloads** in panels that open from the field.
- **Default browser.** Settings → General → **Make Nea the default…** opens
  the page in Windows Settings where you select Nea. Links from other apps
  then open in a new tab.
- **Chrome extensions** from the Web Store, with
  [known limitations](docs/extensions.md).
- **Light, dark or system theme.** The animations obey the Windows setting.
- **Signed updates** with an Ed25519 signature. Nea checks every 4 hours
  and shows **Update** when a new version is ready. Settings → About →
  **Check now** checks at once.

The status of each feature and the screenshots are in
[docs/features.md](docs/features.md). The [showcase](docs/showcase/README.md)
has 28 scenes of the main features (47 screenshots, most of them in light and
in dark) and a video. Some features have no screenshot there, for example
spaces, profiles and notifications.

## Install

Requirements: Windows 10 or 11 (x64) and the
[WebView2 runtime](https://developer.microsoft.com/microsoft-edge/webview2/).
Windows 11 and almost all updated Windows 10 installations include it.

1. Download `nea.exe` from the
   [latest release](https://github.com/Agustin-Delgado/nea/releases/latest).
2. Run it.

Or install it with [winget](https://learn.microsoft.com/windows/package-manager/)
(after the package is accepted):

```powershell
winget install nea
```

Nea runs from where it is, as a portable app. Your data goes to
`%APPDATA%\Nea`. A portable `nea.exe` writes to the registry, for the current
user only, in two cases: when you select **Make Nea the default…** (it adds
Nea to the list of browsers in Windows), and when a site shows its first
notification (it adds the name and icon of Nea's notifications).

To install Nea for the current user, download `Nea-<version>-setup.exe`
instead and run it, or run `nea.exe --install`. The installer copies Nea to
`%LOCALAPPDATA%\Programs\Nea` and adds a Start menu shortcut, an entry in
Settings → Apps and Nea in the list of browsers in Windows. It does not need
administrator rights. Use the entry in Settings → Apps to uninstall Nea.

**SmartScreen warning.** The files are not signed with a code signing
certificate. When you run them for the first time, Windows can show "Windows
protected your PC". Select **More info**, then **Run anyway**. To make sure
that the file is the published one, compare its SHA-256 hash with
`SHA256SUMS.txt` in the release:

```powershell
Get-FileHash .\nea.exe -Algorithm SHA256
```

Nea checks for updates soon after it starts and then every 4 hours. It keeps
an update only if the Ed25519 signature of the update is correct. When an
update is ready, a small **Update** button shows next to the gear. Click it
(or select **Restart to update** in the menu of the tab strip) to restart
Nea. Nea saves your tabs, starts the new version and opens your tabs again.
If you do not click it, Nea installs the update at the next start.

### Build from the source code

You need the Visual Studio build tools (MSVC) with the Windows SDK, and
[rustup](https://rustup.rs). `rust-toolchain.toml` selects the Rust version.

```powershell
git clone https://github.com/Agustin-Delgado/nea.git
cd nea
cargo build --release
.\target\release\nea.exe
```

If you have access to the tests, clone with `--recurse-submodules`. The
tests are in a private repository. For a pull request from a branch of this
repository, CI runs them. A pull request from a fork has no access to them:
CI checks only the format, the lints and the build, and the maintainer runs
the tests before the merge (see [CONTRIBUTING.md](CONTRIBUTING.md#tests)).
[docs/building.md](docs/building.md) explains the build, the tests and the
release.

## Shortcuts

| Action | Shortcut |
|---|---|
| Field | Ctrl+L |
| Switch to tab by name | Ctrl+K |
| New tab / close tab / reopen closed tab | Ctrl+T / Ctrl+W / Ctrl+Shift+T |
| New private tab | Ctrl+Shift+N |
| Tab strip on top or on the side / hide tabs | Ctrl+Shift+S / Ctrl+S |
| Side tabs: icons only / with titles | Ctrl+Alt+S |
| Find in page | Ctrl+F |
| Reader mode | Ctrl+Shift+R |
| Split view | Ctrl+Alt+N |
| Bookmarks / history / downloads | Ctrl+Shift+O / Ctrl+Y / Ctrl+Shift+J |
| Settings | Ctrl+, |

You can change all shortcuts in Settings. The full list is in
[docs/shortcuts.md](docs/shortcuts.md).

## Privacy

Nea has no accounts, no sync, no telemetry and no crash reporting of its own.
Nea itself contacts only these servers:

- `easylist.to` and `secure.fanboy.co.nz`: the filter lists, once a day. No
  setting turns this off.
- `github.com`: the update check, soon after Nea starts and then every 4
  hours. Settings → About → **Check for a new version every 4 hours** turns it
  off.
- `clients2.google.com`: only when you install an extension from the Chrome
  Web Store.

The engine makes all other requests: the pages that you open, their icons, and
what their scripts and your extensions ask for. The field sends nothing until
you press Enter.

The WebView2 runtime is a Microsoft component with its own services. It
follows the Windows diagnostic data setting, it can send crash reports of its
processes to Microsoft, and Microsoft Defender SmartScreen is on by default.
Nea does not turn these off. Microsoft describes them in
[Data and privacy in WebView2](https://learn.microsoft.com/microsoft-edge/webview2/concepts/data-privacy).

- **Ads and trackers:** Nea blocks them at the network level with EasyList and
  EasyPrivacy.
- **Trackers and third-party cookies:** Nea uses the balanced level of the
  engine's tracking prevention (the basic level when you turn the setting
  off).
- **Cookie banners:** Nea hides them before they appear. It uses the EasyList
  Cookie List.
- **Pop-ups:** Nea blocks pop-ups that nobody asked for and ad pop-ups.
  Sign-in pop-ups continue to work.

You can allow ads and pop-ups for one site from the tab menu.
[docs/privacy.md](docs/privacy.md) gives the details and the location of each
data file.

## Code signing policy

Nea is not signed with a code signing certificate yet. The SignPath
Foundation declined the application in November 2026 until the project is
better known, and invited a new application later. When a certificate
comes, these rules apply to it.

- Committers and reviewers: [Agustin-Delgado](https://github.com/Agustin-Delgado)
- Approvers: [Agustin-Delgado](https://github.com/Agustin-Delgado)

Only the files that the [Release workflow](.github/workflows/release.yml)
builds from this repository on GitHub-hosted runners get a signature. A
person approves each signing request. Each change from outside the team gets
a review before the merge.

Privacy: Nea itself sends no data about you or your browsing to the
project or to any analytics service. Its own network requests are the filter
lists, the update check and the extension download. The web engine makes the
other requests. [Privacy](#privacy) and [docs/privacy.md](docs/privacy.md)
give the details.

## Documentation

- [Features](docs/features.md): what Nea does, how it looks and what is verified.
- [Shortcuts](docs/shortcuts.md).
- [Privacy and data](docs/privacy.md).
- [Sign-in with Google](docs/sign-in.md): one sign-in for all sites, and what Nea cannot sync.
- [Build, install and publish](docs/building.md): `build.ps1`, script control,
  diagnostics and updates.
- [Memory benchmarks](docs/benchmarks.md).
- [Extensions](docs/extensions.md).
- [Design and motion](docs/design.md).
- [Showcase](docs/showcase/README.md): screenshots and video.

## Status

- **Code signing certificate.** Nea has none yet. Thus SmartScreen shows a
  warning when you open the installer or the program, and Microsoft Defender
  can quarantine it by mistake (see [Code signing policy](#code-signing-policy)).
- **winget.** The package `Nea.Browser` is in review in
  [microsoft/winget-pkgs#486029](https://github.com/microsoft/winget-pkgs/pull/486029).
  `packaging/winget/` holds the submitted manifest.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md). To report a vulnerability, read
[SECURITY.md](SECURITY.md). Do not open a public issue.

## License

[MIT](LICENSE). The ideas come from the
[Search](https://github.com/driceroland/Search) browser by driceroland (MIT).
Search was a functional reference. Nea does not contain its code, its name or
its icon. The third-party components are in [NOTICE](NOTICE).
