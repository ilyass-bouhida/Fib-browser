# Memory policy

This page tells how Nea keeps the memory of its full process tree low. The
tree is `nea.exe` and all its WebView2 processes (browser, GPU, utility,
renderers and crashpad). The code is in `src/memory.rs` and
`src/app/memory_ui.rs`.

Three counters appear on this page. The private working set is the part of
the memory of a process that is in RAM now. The commit (private bytes) is
the memory that the system promised to the process: it counts against RAM
plus the page file, whether or not the pages are in RAM. The memory taken
from the system is the fall of the available memory of the computer. A trim
(`EmptyWorkingSet`) lowers the working set at once. It does not free the
pages: Windows keeps them in RAM (its standby list or its compressed store)
or writes them to the page file, the commit stays, and the pages come back
when the process uses them. Thus a figure of working set alone does not tell
what a tab costs. The three counters are measured together in
[Results](#2026-12-07-three-measures-of-memory).

## Tabs out of sight

A tab that is not on screen goes through these stages:

| Stage | When | What the engine does | Cost to come back |
|---|---|---|---|
| Lowered | When a site that notifies leaves the screen. With a "suspend" setting above 0, also each other tab, 20 s after it left the screen | Memory target level "low": it drops caches and decoded images. Scripts and timers continue. | A few milliseconds |
| Suspended | After the "suspend" setting: 0 s by default since 0.1.30, that is, when the tab is left (the sleep pass runs 0.4 s after a tab change) | First the view is parked (see below). Then `TrySuspend`: scripts and timers stop, and the working set is trimmed | A resume |
| Discarded | Only when the system has almost no commit left, or after the "discard" setting (off by default) | The view and its renderer close. The address, the title and the scroll position stay. | The page loads again, at the same scroll position |

By default, a tab is not discarded for its time out of sight: it stays
suspended, and it comes back as it was, with no load. A suspended tab has
almost no working set, but it is not free: its trimmed pages stay in the
compressed store or in the page file, and its commit stays (see "Trim of the
suspended renderers" and "Commit, and the limit on live views").

### Parked before the suspend

The engine keeps the surfaces of a hidden view at the size that it last
drew (DirectComposition surfaces in the GPU process, 4 to 11 MB for
each view at 1400 × 900, as the page uses more or fewer layers). A smaller size or another parent window
does not free them while the view is hidden: the engine lets them go only
after it draws the view at the new size, and it draws only a visible view.
Thus, when a view is due for its suspend, Nea first parks it: the view is
visible again, but 1000 pixels above the client area of the window (the
system clips it away, so nobody sees it), 1 pixel high and as wide as
before. On the next sleep tick (200 ms or more later) Nea hides and
suspends it. A longer park frees no more (10 tabs, GPU process after
90 s: 145 MB with 200 ms, 600 ms and 1500 ms; 182 to 192 MB without a
park). The width stays the same, so the text keeps its lines and
the page keeps its scroll position.

The page sees this: one `visibilitychange` to "visible" and back to
"hidden" in less than a second, and one `resize` (height 1). When the tab
comes back, it gets one more `resize`. The first frame after the return
took 15 to 46 ms (before: 15 to 174 ms; the views without a park were
slower to come back, not faster). The park is the same at Low pressure
(see "Low memory"). At High pressure, and for a page on screen in a
minimized window, there is no park. With no pressure and a "suspend"
setting above 0 (not the default), the views suspended most recently are not
parked: see "Views awake before the suspend". At Low pressure they are parked
too (`memory::parks_before_suspend`).

The park frees commit, not only GPU surfaces. With 20 heavy sites (2026-12-08,
see "Results"), the tree holds 2.35 to 2.44 GB of commit with the park and
2.85 to 2.94 GB without it: 440 MB more (medians), of which 185 MB in the GPU
process and 285 MB in the 24 renderers. The renderer lets go of memory too when it
draws the view at the new size (the cause in the renderer is not isolated).

### Trim of the suspended renderers

After a suspend, the renderer of the page still keeps some megabytes in
memory (4 to 9 MB for each tab in the test). The renderer does not run, so
2 s after a suspend Nea empties the working set of each renderer process
that has only suspended pages (`EmptyWorkingSet`). The engine tells which
main frames each renderer has (`GetProcessExtendedInfos`). A frame of a
different site is in its own renderer: Nea goes up through the parent
frames to find the page that the frame is in. A renderer that also has a
live page, or no frame of a page, stays as it is. When the tab comes back,
the system gives the pages back from its standby list, from its compressed
store or from the page file. The trim does not free them (see the start of
this page): in the check of 2026-12-07, the compressed store of the
computer grew by about 0.5 GB with 19 suspended tabs.

The engine works again in a suspended renderer from time to time and
brings memory back, for minutes with a heavy page. Thus the trims come
again: 2, 20, 25, 30, 35, 45 and 80 s after the last suspend, and then
each 30 s while a suspended page exists.

A trim alone did not hold. Between two trims, the workers and frames of
other sites in a heavy page brought back 12 to 15 MB for each tab: 20
heavy tabs after 5 min with no input were at 44 to 270 MB, by when the
sample came. Since 0.1.32 the trim also sets a hard limit on the working
set of such a renderer (`memory::FROZEN_LIMIT`, 4 MB,
`SetProcessWorkingSetSizeEx`). The system then takes each page that the
renderer does not use at that time out of its working set (it does not free
the page). Only a renderer whose pages are
all suspended gets the limit: a lowered page (a site that notifies) runs,
and a limit makes it slow. Before a view resumes, is made, or goes to an
address, Nea removes all the limits, because the page can use one of
those renderers. It does the same when a page starts a navigation itself
(a link, a form, a script, back, forward or reload): the engine can give
that navigation a renderer that has a limit. The next trim sets the limits
again. Each trim also removes the limit of a renderer that no longer
serves only suspended pages.

A renderer whose pages are all suspended is not always still: a worker,
a frame of another site or a timer can run in it. Under the limit, each
page that it touches goes out of its working set and comes back, again
and again. In 0.1.47, 10 heavy sites with no input took 55,000 page
faults a second and used 2 to 7 cores; with no limit, the same renderers
used 2 % of one core. Since 0.1.48 a thread examines each renderer with a
limit once a second (`BUSY_CHECK`). A renderer that takes more than
`BUSY_FAULTS_PER_SECOND` page faults in a second loses its limit and gets
none again until Nea removes all the limits (see above): the trims still
give its working set back.

The threshold comes from a measure of each renderer of 20 heavy sites
(the 10 of the README, two times each) with 0.1.47, 60 s after 90 s with
no input. Two renderers took 15,273 and 10,367 page faults a second and
used 137 % and 58 % of one core: the two YouTube tabs, whose home page
plays a muted video that went on in the sleeping tab. The other 19 took
421 page faults a second at most, for 2 % of one core at most, and most
took less than 150. A first threshold of 100 faults a second took the
limit off 20 of 21 renderers within 3 s, and the private working set at
rest went from 60-78 MB to 87-115 MB. At 2,000 only the renderers that
really run lose their limit.

The engine can refuse a suspend. Then the view stays awake for Nea, and
Nea tries again after 30 s.

### Screen off, session locked

While the screen is off or the session is locked, nobody can see the
window. Nea hides its views then, as it does for a minimized window, and
shows them again when the screen comes on or the session is unlocked. The
engine does not draw a hidden view. Sound continues. Without this, a page
with an animation that never stops (a small dot that pulses is sufficient)
used 17 s of processor time each minute on a 120 Hz screen that was off;
with it, 0.7 s. Edge and Chrome also stop then.

A test run (`NEA_BENCH`) does not do this: it measures the pages as a
person sees them, also at night.

### Window covered by a different window

The engine does not know that a window of a different program is on top
of the view: it draws the page below a maximized editor as if a person
looked at it. While the window of Nea is not the active one, it asks each
second if one window covers all of it (`cover::out_of_sight`), or if it is
on a different virtual desktop. Only one window that contains all of the
window of Nea counts. A transparent window (a layered window, or one with
a region) does not count, and the round corners of Windows 11 are part of
the test.

After two yes answers (a window that only moves across is not a cover),
Nea takes a picture of each page on screen, hides the views and draws the
pictures in their place. Thus the small pictures that Windows shows of
the window (Alt+Tab, the taskbar) continue to show the page. A picture is
at most 1920 pixels wide, and Nea drops it when the views come back. The
views come back in 250 ms at most after the cover goes, and immediately
when the window becomes the active one. Sound continues. The page is not
suspended: its scripts run, as in a minimized window.

Measured with a page that draws an animation that never stops, processor
time of Nea and its engine in 20 s: 8.3 s in sight, 0.4 s covered, 5.2 s
in sight again (a development build, 120 Hz screen). Edge and Chrome do
the same thing for their own windows.

A test run does not do this, unless `NEA_BENCH_SIGHT` is set.

### Views awake before the suspend

With the default "suspend" setting (0 s), no view out of sight stays
awake: each tab sleeps when it is left. A site that notifies is only
lowered, because WebView2 has no push service and a suspended page sends
no notification.

With a "suspend" setting above 0, at most 3 views out of sight stay awake
until that time (`memory::AWAKE_TABS`): the tabs seen most recently. Nea
suspends the others at once. With no pressure, of the suspended views the
4 seen most recently keep their GPU surfaces for 5 min
(`memory::KEEP_SURFACE_TABS`, `memory::LONG_OUT_OF_SIGHT`): they are not
parked, so they come back without a new layout. A view is parked before its
suspend when the suspend is at once (the default), when it was out of sight
for 5 min or more, or when 4 views are suspended already. At Low pressure
there is no such exception: memory comes first, and every view out of sight
is parked before its suspend, also the most recent ones. At High pressure
no view is parked. The rule is one function (`memory::parks_before_suspend`).
A view that is awake costs 30 to 40 MB in its renderer, and a suspended tab
comes back in tens of milliseconds.

### Commit, and the limit on live views

A suspended view loses its working set, but it keeps most of its commit:
approximately 50 MB for each page in the test, approximately 110 MB for
each real page in daily use (6 discards gave back 650 MB on 2 December), and
about 115 to 120 MB for each tab with the 20 heavy sites (2.3 to 2.4 GB of
commit for the 20 tabs, with the shared processes counted; check of
2026-12-07). Commit is a promise: the system counts it against RAM plus the
page file, whether or not it writes the pages to the file. A suspended tab
also holds some RAM: its trimmed pages in the compressed store (23 to 25 MB
for each heavy tab on 2026-12-07: 457 to 500 MB for the 20 tabs). A discard
ends the renderer, and that gives back its commit and its compressed pages
(closing all of Nea gave back that 457 to 500 MB). Nea discards a
suspended tab only when the commit of the system is almost at its limit
(see "Low memory").

Two settings in `settings.json` bring back a discard by time and by
number. Both are 0 (off) by default. `discard_after_mins` discards a tab
after that time out of sight. `live_tabs_limit` is a maximum number of
live views out of sight: Nea discards the views that were seen least
recently first, and the views that are out of sight for 5 min or more keep
only half of the limit. These tabs are never discarded, and are not
counted: pinned tabs, private tabs, tabs that play sound and sites that
you keep awake.

Each live view out of sight costs approximately 64 MB of commit: 50 MB in
its renderer, 8.5 MB in the GPU process and 5.5 MB in the browser process
(1400 × 900 window). After the park, the GPU part is approximately 0.

The time that the computer sleeps does not count as idle time: after the
resume, each tab is as idle as it was before the sleep.

Each stage is a call to the engine, and each call stops the window: tens of
milliseconds, and hundreds when the engine is busy. Thus Nea closes at most
one view in one sleep tick, or else lowers or suspends at most 4 views. The
next tick comes after 250 ms, or after three times the length of the last
tick if that is more. Nea does not change a stage while the strip or the
field moves, or while the person moves or resizes the window, drags a tab out
of the strip (the window that follows the pointer), or moves a window by its
only tab (except under high memory pressure), and it closes a view only after 1 s without a key, a
click or a pointer move (except when memory is low).

Nea also makes at most 2 views at the same time. A tab on screen goes
before the tabs out of sight. When a tab leaves the screen before its view
is started, it stays asleep.

## Back to a discarded tab

A discarded tab loads its page again when it comes back. Its back and
forward history is lost (WebView2 cannot keep it), and so are the form
fields and the state of the page's scripts. Nea keeps the scroll
position: when a tab leaves the screen, Nea reads `scrollX` and `scrollY`
of the page. When the view is made again after a discard and the page
loads at the same address, Nea scrolls it there, if the page is still at
the top. Only the page itself scrolls back, not a box that scrolls inside
it. The hover card keeps its last picture of the page.

## Same site, one environment

All the tabs share one WebView2 environment and one profile (private tabs
use a second profile in the same browser process). Thus there is one
browser process, one GPU process and one network service. Each tab that
the person opens gets its own renderer, also for the same site: 4 tabs of
one site had 4 renderers (approximately 64 MB each with the test page).
`--process-per-site` puts them in one renderer, with the costs above. The
engine's feature `ProcessPerSiteUpToMainFrameThreshold` is in the engine,
but it changed nothing (4 renderers with a threshold of 4).

## Minimized window

The window keeps its layout when it is minimized. After 3 s, Nea hides the
views, releases its own drawing target and gives back its working set. The
pages on screen then go through the stages "lowered" and "suspended" from
the time of the minimize. They are never discarded. When the window comes
back, Nea only shows the views again. The first paint takes approximately
8 ms more than before, because Nea makes the drawing target again.

## Window on screen, but nobody uses it

When the session has no input (and no script request) for 2 min, Nea trims
its own memory one time for each such pause. First the heaps release
the free pages that they keep for later allocations
(`HeapOptimizeResources`), then the working set goes. After 150 rounds of
tab churn, this changed the app process from 25.2 MB working set and
32.1 MB commit to 0.3 MB and 21.3 MB. The minimized window and low memory
use the same step. The first paint after the pause takes the pages back
from memory.

At the same time, all the engine processes give back their working set:
the browser, GPU and utility processes, and each renderer, also that of
the page on screen. This comes again each 60 s for as long as nobody uses
the window (`memory::REST_TRIM_EVERY`). It also comes when the window is
in the background for 2 min: a window of a different program is the active
one, and the person works there. Before this, the engine trim came one
time for each pause and left the page on screen as it was. That page, the
browser process and the GPU process took their pages back into the working
set in the next minutes, and they were most of what stayed: 20 heavy sites
after 5 min with no input had approximately 296 MB of working set, and have
42 to 65 MB now (3 runs). The commit does not change with a trim.

Nea does not do this while a page plays sound: a person can watch a video
with no input, and a trim of a process that runs can drop a frame. A
script request counts as use, so a test that drives Nea measures it as in
use.

The cost was measured (`tools/return.ps1`, 9 tabs of heavy sites, 300 s
with no input, 2 runs before and 4 after). The processor time did not
change: 71.5 and 74.1 s, against 76.4 s before. The time to come back to a
suspended tab did not change: 160 to 190 ms. The first script call on the
page on screen after the trims took 72 and 103 ms, less than the same call
just after the load (189 and 328 ms): the pages that the trim took out
come back from memory, not from the disk, while the system has free memory.

## Browser and GPU processes after a tab sleeps

Each trim that comes after a tab is suspended (2 s after, and then on the
same schedule as the suspended renderers) also gives back the working set
of the browser, GPU and utility processes. Most of what they hold is the
memory of pages that are not on screen and graphics driver memory, and it
is not used again soon. Of a GPU process of 163 MB with 20 heavy tabs, the
engine tracked approximately 60 to 110 MB (page surfaces 32 to 90 MB,
Dawn 20 MB, compositor 9 MB); the rest was driver memory. After the trim,
the GPU process had 9 MB, and 20 MB one minute later with an animation on
screen. The browser process went from 125 MB to less than 10 MB. A page
that scrolled immediately after the trim did not drop a frame (3 of 3
runs).

Nea does not do this while a page plays sound, as for the trims at rest.

Measured on 2026-12-01 against 0.1.32 (`tools/measure.ps1`, one after the
other): 20 heavy sites open, 396 MB before and 218 MB after (3 runs;
on 2026-12-08 a later build gave 107 MB, and the 218 was not reproduced: see
"By version");
20 light pages open, 202 MB before and 53 MB after (7 runs). With no
input for 5 min, the heavy sites went from 44 to 31 MB. The light pages
gave 2 to 38 MB with each version (average 20.6 MB before, 16.8 MB after).
The time to come back to a suspended tab did not change (160 to 270 ms),
and the processor time in 150 s with no input did not increase (32 to
73 s before, 35 to 38 s after: most of it is the animations of the page
on screen, in the GPU process).

## Low memory

There are two levels.

Low: the memory load is at the "memory pressure" setting (85%) or more, or
the commit of the system is at 90% of its limit or more. Nea does these
steps immediately:

- It suspends each tab out of sight, with no "suspend" wait. The view is
  parked first, as with no pressure (see "Parked before the suspend"): the
  park gives back commit, and 200 ms for each view is small beside it. At
  Low every view out of sight is parked, also the views that keep their GPU
  surfaces with no pressure when the "suspend" setting is above 0. A tab
  that still loads (30 s at most), or whose view is less than 10 s old or
  whose load ended less than 10 s ago, waits for that time first. At High,
  it does not wait and it does not park: only High skips the park.
- It does not discard a tab, except for the two settings of "Commit, and
  the limit on live views", if they are on.
- It measures the commit of each page, at most each 5 s.
- It empties its own working set (at most each 30 s).
- It does not make a spare view.

Windows signals low memory (`CreateMemoryResourceNotification`): Nea does
the same as at Low at once, and writes `low_memory_signal` in the usage
log. The signal is about memory in use. A discard of a suspended tab
gives back only its compressed pages and its commit, because its working
set is already out (23 to 25 MB for a heavy tab on 2026-12-07), so a
discard is not the answer to this signal.

High: the commit of the system stays at 97% of its limit or more for
10 s, and Nea with its engine holds at least 25% of the commit in use
(`DISCARD_SHARE_PERCENT`). Nea then discards one tab out of sight: the tab
that holds the most commit. It measures the pressure again and discards the next one only if
the pressure stays, at most one each 2 s. A discard of a suspended tab
gives back mostly commit (see "Commit, and the limit on live views"), so Nea
does it only here.

Before 0.1.35, Low also kept only 8 live views out of sight and discarded
the others. On 2 December another program took the commit of the system
from 56% to 99% in 2 minutes, with the memory load at 55%. Nea discarded 6
suspended tabs that a person used, and the system went back to 68%. The
commit spike of a build or an installer often goes away again, so Low now
only suspends. Test (`low_memory` in the bench pipe, 10 tabs, memory
pressure setting at 1% to hold Low): after 45 s at Low, all 9 tabs out of
sight were suspended and none was discarded. Three `low_memory` signals
discarded the tabs of 264, 193 and 88 MB, the largest each time. A second
signal at once discarded nothing.

Before 0.1.41, the low memory signal of Windows was High. On 4 December
the memory load of the system went to 93% (a build), with the commit at
94% to 96%: never at 97%. Windows signalled low memory each 30 s, and Nea
discarded 6 tabs in 11 minutes. The pressure in the usage log stayed at
Low, because the signal did not go through it. Now the signal only
suspends and trims.

Before 0.1.47, High discarded whoever filled the commit. On 8 and 9
December a build and other programs took the commit to 96% to 97% of a
48 GB limit, while Nea held about 4.4 GB (about 10%) and did not grow. Nea
discarded ChatGPT and then Notion, about 330 MB: less than 1% of the limit,
which stopped nothing, and the person found the page loading again. Now,
when Nea holds less than 25% of the commit in use, High counts as Low: the
tabs out of sight suspend and none is discarded. If the commit reaches its
limit anyway, an allocation fails in whichever program asks, a page of Nea
too; that is not measured.

## Machines with little RAM

Nea was not measured on a computer with less than 32 GB of RAM: each
measurement on this page is from one computer with 31.95 GB. This section
tells only what the code does, and what follows from the figures of this page.

- The levels depend on two different numbers. Low starts when the memory
  load is at the "memory pressure" setting (85 % by default) or more, or when
  the commit of the system is at 90 % of its limit or more. High starts when
  the commit stays at 97 % or more for 10 s. The memory load depends on the
  RAM. The commit limit is RAM plus the page file, so a small page file brings
  the commit levels sooner.
- While the load stays at the setting or more, Nea stays at Low. All the tabs
  out of sight then suspend at once (each one after its park), and the trims
  of Nea's own working set (at most each 30 s) and the measure of the commit
  of each page (each 5 s) go on. The trims of the suspended renderers do not depend on the
  level.
- At High, Nea discards one tab out of sight each 2 s at most, the one with
  most commit first. It does not wait for a load, for a quiet moment of the
  person or for the window to stop moving. Pinned tabs, private tabs, tabs
  that play sound, tabs on screen in a minimized window and sites that you
  keep awake are never discarded.
- A suspended tab still holds commit: about 50 MB for a test page, about 110
  MB for a real page, and 115 to 120 MB for a heavy site (see "Commit, and
  the limit on live views"). Thus, on a computer with a small page file, the
  commit limit decides when tabs are discarded, not the working set. For
  scale: the 20 heavy sites of 2026-12-07 held 2.3 to 2.4 GB of commit while
  the working set was some tens of MB.
- The low memory signal of Windows does what Low does, one time, and Nea
  waits 30 s before it listens for the next one.

Not measured: Low and High on a computer with little RAM, the time to
come back to a tab from a page file on a slow disk, and a small page file.
The only tests under pressure are on the 32 GB computer: `tools/pressure.ps1`
(commit 93 to 95 %, load 83 %: no discard, the same return times), the
`low_memory` test above and the simulated test of 2026-12-08 (see "Results").

## Constants

The values of the policy. A unit test (`the_memory_doc_states_every_constant`)
reads this table, and it fails when a public constant of `src/memory.rs`
or a memory setting is not in the table, or has a different value here.
Thus a change of a value changes this page in the same commit.

| Name | Value | What it is |
|---|---|---|
| `LOWER_AFTER` | 20 s | Time out of sight before a tab is lowered (a "suspend" setting below it takes its place) |
| `MINIMIZED_HIDE_AFTER` | 3 s | Time minimized before the views are hidden |
| `SETTLE_AFTER_LOAD` | 10 s | A tab out of sight stays awake this long after its view is made and after each load ends, so that a tab opened behind (a middle click) loads and its scripts build the page before it sleeps |
| `LOAD_BEFORE_SLEEP` | 30 s | A page that loads sleeps after its load, or after this time; then its load stops first (as Esc), so that it does not sleep in the middle of it |
| `PRESSURE_RECHECK` | 30 s | Wait after a low memory signal of Windows before Nea waits for the next one |
| `IDLE_TRIM_AFTER` | 120 s | Time with no use before the app and the engine trim their working set (the pages stay in the compressed store or the page file) |
| `REST_TRIM_EVERY` | 60 s | The engine trim at rest comes again after this time |
| `COMMIT_LOW_PERCENT` | 90 % | Commit of the system for `Pressure::Low` |
| `COMMIT_HIGH_PERCENT` | 97 % | Commit of the system for `Pressure::High` |
| `HIGH_PRESSURE_CONFIRM` | 10 s | `Pressure::High` from the commit must stay this long |
| `DISCARD_SHARE_PERCENT` | 25 % | Part of the commit in use that Nea holds at least for `Pressure::High` to discard |
| `PRESSURE_DISCARD_EVERY` | 2 s | Under `Pressure::High`, one discard at most this often |
| `MEASURE_PAGES_EVERY` | 5 s | Under pressure, the commit of each page is measured this often |
| `PARK_FOR` | 200 ms | Time parked before the suspend |
| `LONG_OUT_OF_SIGHT` | 300 s | After this time out of sight, a view is parked (also with no pressure and a "suspend" setting above 0) and counts against half of `live_tabs_limit` |
| `ENGINE_TRIM_AFTER` | 2 s | First trim of the suspended renderers after a suspend |
| `ENGINE_TRIM_AGAIN` | 18, 5, 5, 5, 10, 35 s | Waits between the next trims |
| `ENGINE_TRIM_EVERY` | 30 s | Then one trim each this time while a page is suspended |
| `SUSPEND_AGAIN_AFTER` | 30 s | The engine refused a suspend: Nea asks again after this time |
| `AWAKE_TABS` | 3 | Views out of sight that stay awake before the "suspend" time |
| `KEEP_SURFACE_TABS` | 4 | With no pressure and a "suspend" setting above 0, suspended views that are not parked and keep their GPU surfaces (at Low every view is parked) |
| `FROZEN_LIMIT` | 4 MB | Hard working set limit of a renderer with only suspended pages |
| `BUSY_FAULTS_PER_SECOND` | 2000 | Page faults in a second that take the limit off a renderer (it runs) |
| `suspend_after_secs` | 0 | Setting: seconds out of sight before the suspend |
| `discard_after_mins` | 0 | Setting: minutes out of sight before a discard (0: never) |
| `live_tabs_limit` | 0 | Setting: live views out of sight at most (0: no limit) |
| `memory_pressure_percent` | 85 % | Setting: memory load for `Pressure::Low` |

## What Nea does not do, and why

- No `--renderer-process-limit` and no `--process-per-site`. Each one puts
  many pages in one renderer. Then one slow page makes the other pages slow,
  and one crash closes all of them.
- No `--disable-features=SpareRendererForSitePerProcess`. The measured
  difference was in the noise (less than 2%).
- No other engine switches. Each one was measured with 10 tabs (idle,
  total commit; 765 MB without a switch), and none saves memory without a
  cost:

  | Switch | Commit | Why not |
  |---|---:|---|
  | `--js-flags=--optimize-for-size` | 758 MB | In the noise |
  | `--force-gpu-mem-available-mb=128` | 775 MB | No change |
  | `--gpu-program-cache-size-kb=1024 --force-gpu-mem-discardable-limit-mb=32` | 768 MB | No change |
  | `--num-raster-threads=1` | 772 MB | No change, and slower raster |
  | `--disable-gpu-rasterization` | 766 MB | 20 MB less GPU commit with 1 tab, but the CPU draws the pages |
  | `--enable-low-end-device-mode` | 741 MB | 16-bit textures and smaller caches: the pages look worse |
  | `--enable-features=InvisibleWindowSwapchainRecreate` | 767 MB | No change |

- No smaller bounds while hidden. The GPU commit of a live view
  increases with the size of the window (8.5 MB for each view at
  1400 × 900, 4 MB at 700 × 500), but the engine keeps it while the view is
  hidden, also when the view is made 1 pixel high or 0 × 0, or moved to
  another parent window (pass 3, 10 tabs: GPU 190 and 192 MB, before 179
  to 192 MB). Only a view that draws at the new size frees it: refer to
  "Parked before the suspend".
- No `--disable-direct-composition` and no `--in-process-gpu`. Both save
  much memory (10 tabs: 618 MB and 609 MB of commit, before 745 MB; 1 tab:
  199 MB and 173 MB, before 247 MB): without DirectComposition, the GPU
  process does not keep surfaces for hidden views, and `--in-process-gpu`
  also turns DirectComposition off. But the pages lose frames: a page that
  scrolls at 120 Hz dropped 2 to 19 frames out of 960 (before: 0 or 1),
  and 3 to 104 with `--in-process-gpu`. `--in-process-gpu` also puts the
  GPU driver in the browser process: a GPU crash then ends the engine and
  reloads all the tabs. And without DirectComposition there are no
  hardware overlays for video.
- No other engine switches of pass 3 (1 tab, total commit, 247 to 250 MB
  without a switch): `--enable-features=NetworkServiceInProcess` 248,
  `--gpu-rasterization-msaa-sample-count=0` 248,
  `--disable-accelerated-2d-canvas` 249, `--enable-zero-copy` 247,
  `--disable-gpu-shader-disk-cache` 247, `--disable-features=SkiaGraphite`
  246, `--js-flags=--max-semi-space-size=2` 247. With 10 tabs,
  `--disable-features=DCompPresenter` 746 (before 745). The browser
  process loads only the engine and its telemetry DLLs (`telclient.dll`,
  `oneds.dll`, 7.5 MB of image); there is nothing else to cut there.
- No memory target "low" for the tab on screen. Set after 1 min on a
  visible page, it decreased the working set of the tree from 165 MB to
  100 MB, but it increased the commit from 281 MB to 312 MB, and the page
  lost a few more frames. The working set comes back when the page draws.
- No forced purge through DevTools (`Memory.simulatePressureNotification`
  "critical" and `HeapProfiler.collectGarbage` at the "lowered" stage):
  with 10 tabs, the renderers kept 447 MB (before 446 to 450 MB), and the
  GPU process increased by 8 MB.

## Leaks

`tools/leaks.ps1` opens, selects and closes tabs, opens and closes Settings,
and opens the field with its list and closes it, for many rounds. It writes
the commit, the working set, the GDI and USER objects and the handles of
the app process, and the commit of the engine processes.

2026-11-22, 500 rounds (1500 views made and closed, Settings and the field
500 times each, 19 min): the app commit increases from 9 MB to 37 MB in the
first 250 rounds and then stays flat (9 KB for each round in the second
half). GDI objects (59), USER objects (99) and handles (443) stay flat.
Settings alone and the field alone stay flat from the first round. The
engine processes stay at approximately 350 MB with 3 tabs. Thus there is
no leak: the app's heaps keep their largest size, and the idle trim gives
it back.

A discarded tab costs approximately 80 KB in the app process (address,
title, its place on the strip). Icons (300 sites at most), previews (3 MB
at most) and the bitmaps of the strip (only what the last frame drew)
have limits.

## Measure

`tools/memory.ps1` measures the private working set and the commit of the
process tree of the instance that it starts, by process type. It serves
local pages on the loopback interface only. Without `-Heavy`, it sends
nothing outside the computer: the blocker lists are marked fresh, and the
engine resolves only the loopback addresses. With `-Heavy`, it also opens
some real pages if they are reachable.

The idle phases depend on the person: Nea's idle trim waits for 2 min with
no input in the whole session (`GetLastInputInfo`). A run while somebody
uses the computer does not get it.

`tools/system-memory.ps1` measures the scenario "20 heavy sites" of the
README with three counters, for Nea and (with `-Edge`) for Edge: the
private working set and the commit of the process tree, and the counters of
the system. See "Results", 2026-12-07.

```powershell
tools\memory.ps1 -Exe C:\Temp\nearam\release\nea.exe -Heavy -Out C:\Temp\memory.json
```

The phases are: idle (30 s after all tabs were selected), idle for 5 min,
minimized for 60 s, and after tab churn (3 rounds of 10 tabs opened and
closed).

## Results

The table of the README has the figures of one day, 2026-12-08 (see the
section of that day below). The older sections of this page are the history
of each day: their figures are real, but the real sites change from day to
day, so compare only the figures of one day.

### By version

The 20-tab scenarios of the README (`tools/measure.ps1`, MB, medians). Each
pair of versions was measured on the same day, one run after the other: the
real sites change from day to day, so compare only the columns of one day.

| Day | Version | Heavy, open | Heavy, 5 min idle | Light, open | Light, 5 min idle |
|---|---|---:|---:|---:|---:|
| 2026-11-27 | 0.1.16 | 416 | 47 | 192 | 20 |
| 2026-12-01 | 0.1.16 | 1020 | 58 | 215 | 6.2 |
| 2026-12-01 | 0.1.32 | 632 | 38 | 209 | 5.6 |
| 2026-12-01 (later) | 0.1.32 | 396 | 44 | 202 | 18 |
| 2026-12-01 (later) | 0.1.33 | 218 | 31 | 53 | 20 |
| 2026-12-08 | development build after 0.1.45 | 107 | 23 | 60 | 16 |
| 2026-12-09 | 0.1.46 (built from the tag) | 133 | 32.5 | 59.7 | 14.4 |
| 2026-12-12 | 0.1.47 (published) | not measured | not measured | 81.1 | 13.8 |
| 2026-12-12 | 0.1.48 (release build) | not measured | not measured | 69.5 | 14.9 |

The 218 MB of 0.1.33 (heavy, open) was not reproduced on 2026-12-08 and
its cause is not known: that day the build after 0.1.45 gave 102.9 to
181.9 MB in three runs with the same protocol (median 107). There is no
binary of 0.1.33 to test again. The row of 2026-12-08 is the development
build after 0.1.45: release 0.1.46 is that code plus two later changes of
the memory policy at Low pressure. The light-page figures of both rows are
one run. The row of 2026-12-09 is Nea alone (the
[section of that day](#2026-12-09-release-0146-nea-alone) has the runs).

When a version changes the memory, add its rows here. The README has only one
table, from one day: it takes its figures from the last day on which all
four browsers were measured together (now 2026-12-08).

2026-11-21, WebView2 157.0.4341.60, Windows 11, 32 GB of RAM. Each tab has
a local page (large DOM, four images, 10 MB of script objects, an animation
and a timer). Tabs 2 to 5 have real pages (Wikipedia, GitHub, MDN,
Infobae). Values are the total of the process tree in MB: private working
set / commit. "Before" is commit f208939.

| Tabs | Phase | Before | After |
|---:|---|---:|---:|
| 1 | idle | 151 / 230 | 151 / 228 |
| 1 | idle 5 min | 141 / 216 | 140 / 215 |
| 1 | minimized | 140 / 204 | 91 / 203 |
| 1 | after churn | 184 / 273 | 129 / 275 |
| 10 | idle | 723 / 1025 | 453 / 939 |
| 10 | idle 5 min | 563 / 986 | 592 / 958 |
| 10 | minimized | 561 / 972 | 538 / 946 |
| 10 | after churn | 715 / 1101 | 552 / 1005 |
| 40 | idle | 1608 / 2936 | 571 / 897 |
| 40 | idle 5 min | 1665 / 2928 | 552 / 868 |
| 40 | minimized | 1666 / 2910 | 28 / 855 |
| 40 | after churn | 1819 / 3064 | 378 / 967 |

The cap gives most of the decrease: with 40 tabs, 31 tabs are discarded,
and the browser and GPU processes also become smaller (each view costs
approximately 5 MB in the browser process and 11 MB of GPU commit). With 1
tab, only the minimized window changes. The working set of real pages
changes from run to run by approximately 10%. The commit is more stable.

### Pass 2

2026-11-22, same engine, computer and pages. "Before" is commit 5a5e921.
The 40-tab rows come from a second run of both builds at the same time
(the first run of "before" had low memory during a build and discarded
more tabs). The change is in the phases after 5 min: the smaller cap for
views out of sight for long, and the idle trim of the app.

| Tabs | Phase | Before | After |
|---:|---|---:|---:|
| 1 | idle | 153 / 231 | 159 / 236 |
| 1 | idle 5 min | 134 / 218 | 144 / 223 |
| 1 | minimized | 92 / 207 | 5 / 211 |
| 1 | after churn | 129 / 276 | 125 / 282 |
| 10 | idle | 462 / 762 | 471 / 766 |
| 10 | idle 5 min | 272 / 740 | 198 / 512 |
| 10 | minimized | 14 / 728 | 8 / 498 |
| 10 | after churn | 222 / 870 | 170 / 825 |
| 40 | idle | 429 / 813 | 368 / 808 |
| 40 | idle 5 min | 301 / 795 | 232 / 559 |
| 40 | minimized | 249 / 782 | 5 / 544 |
| 40 | after churn | 263 / 815 | 258 / 808 |

With 10 tabs, the live views out of sight cost 455 MB of the 766 MB (9
renderers), the GPU process 182 MB and the browser process 88 MB. The app
process is 17 MB. The working set while minimized changes much from run to
run, because the engine trims its processes when it wants to.

### Pass 3

2026-11-22, same engine, computer and pages, but no real pages: the run
is offline (tabs 2 to 5 are local pages too). "Before" is commit be0afe8
(release 0.1.5). Each value is the mean of two runs of each build, one
after the other (before, after, before, after). The change is the park
before the suspend: it shows in the phases after the suspend (idle 5 min,
minimized), in the GPU process.

| Tabs | Phase | Before | After |
|---:|---|---:|---:|
| 1 | idle | 154 / 235 | 153 / 234 |
| 1 | idle 5 min | 143 / 222 | 142 / 221 |
| 1 | minimized | 5 / 211 | 6 / 209 |
| 1 | after churn | 131 / 279 | 92 / 270 |
| 10 | idle | 408 / 771 | 440 / 776 |
| 10 | idle 5 min | 318 / 510 | 201 / 486 |
| 10 | minimized | 16 / 497 | 81 / 472 |
| 10 | after churn | 212 / 827 | 223 / 812 |
| 40 | idle | 527 / 858 | 528 / 846 |
| 40 | idle 5 min | 363 / 591 | 240 / 553 |
| 40 | minimized | 21 / 576 | 14 / 538 |
| 40 | after churn | 239 / 821 | 278 / 837 |

GPU process commit with 10 tabs after 5 min: 150 MB before, 127 to 136 MB
after; with 40 tabs, 168 to 210 MB before, 144 to 176 MB after. The
working set after 5 min is also smaller (by approximately 120 MB, in the
renderers), but it changes from run to run more than the commit. The
"minimized" and "after churn" working sets change much from run to run
(the engine trims when it wants to).

### Pass 4

2026-11-26, same engine and computer, offline, 30 tabs, one run of each
build, memory pressure off (`memory_pressure_percent` 100). "Before" is
release 0.1.9. The change: no discard by time or by number, only one view
out of sight stays awake (the others are suspended at once), the trim of
the suspended renderers, and the trim of the engine when nobody uses the
window.

| Phase | Before | After |
|---|---:|---:|
| idle 5 min | 190 / 534 | 121 / 1834 |
| minimized | 6 / 514 | 14 / 1815 |
| Tabs that load again when they come back | 25 | 0 |

The time after a look at each of the 30 tabs, private working set in MB,
one point each 10 s, each the median of 3 samples taken 2 s apart
(`tools/memory.ps1 -SeriesSec 70`):

| Seconds | 5 | 16 | 26 | 37 | 47 | 57 | 68 |
|---|---:|---:|---:|---:|---:|---:|---:|
| Before | 645 | 634 | 458 | 459 | 458 | 456 | 465 |
| After | 407 | 458 | 263 | 251 | 254 | 271 | 223 |

The engine works again in the renderer of a page approximately 20 s after
its suspend, and brings back into the working set the pages that a trim took out
(717 MB at 26 s when the next trim came only at 40 s). Thus the trims
come close together in that time: 2, 20, 25, 30, 35, 45 and 80 s after
the last suspend. The commit is more than two times as much: it is a
promise against RAM plus the page file, and the trimmed pages are in the
compressed store or in the page file, not free. Nea gives the commit back
when the system is near its limit (see "Low memory").

20 tabs of light pages, nothing forced (`tools/measure.ps1`, scenarios
"20-tabs-open" and "20-tabs-idle"), total private working set in MB:

| | Nea | Nea 0.1.9 | Edge | Chrome |
|---|---:|---:|---:|---:|
| Open | 192 | 225 | 401 | 466 |
| 5 min with no input | 20 | 151 | 408 | 506 |

These are the medians of 3 runs on 2026-11-27, by day. Each run is the
median of 31 samples taken 2 s apart, so in 60 s. The runs: Nea 188, 192, 197
and 20, 22, 13;
release 0.1.9 224, 226, 225 and 164, 150, 151; Edge 439, 395, 401 and 415,
397, 408; Chrome 480, 466, 465 and 499, 512, 506.

20 tabs of heavy sites (10 sites, each two times: Wikipedia, GitHub, MDN,
YouTube, Reddit, Infobae, La Nación, Amazon, Stack Overflow, NYTimes),
nothing forced, a new profile for each browser:

| | Nea | Nea 0.1.9 | Edge | Chrome |
|---|---:|---:|---:|---:|
| Open | 416 | 1025 | 2586 | 3041 |
| 5 min with no input | 47 | 442 | 2619 | 3152 |

These are medians of the runs on 2026-11-27, by day. Each run is the
median of 31 samples taken 2 s apart, so in 60 s. Nea, 7 runs: open 380, 404, 408, 416, 441,
472, 484, and after 5 min 31, 40, 42, 47, 64, 65, 176. One run stayed at
176 MB; the cause is not known (possibly a page with sound, which stops the trim at
rest). Release 0.1.9, 3 runs: 1025, 978, 1089 and 518, 442, 377. Edge, 3
runs: 2632, 2586, 2440 and 2672, 2619, 2601. Chrome: 3158 and 2924 (2
runs, the mean), and 3052, 3152, 3220. A run in which a browser did not
load all the pages does not count.

Brave 1.100.59 (Chromium 158), 2026-11-28, by day, 3 runs. Nea ran in the
same runs, one after the other, so that the two have the same sites:

| | Nea | Brave |
|---|---:|---:|
| Heavy sites, open | 473 | 2651 |
| Heavy sites, 5 min with no input | 55 | 2323 |
| Light pages, open | 191 | 456 |
| Light pages, 5 min with no input | 20 | 463 |
| One blank tab | 109 | 204 |

The runs: heavy, open, Nea 632, 473, 423 and Brave 2897, 2651, 2487; after
5 min, Nea 55, 34, 67 and Brave 2298, 2672, 2323. Light, open, Nea 191,
191, 189 and Brave 456, 458, 456; after 5 min, Nea 20, 14, 40 and Brave
469, 463, 453. One blank tab: Nea 110, 109, 107 and Brave 201, 206, 204.
Brave blocks ads by default, as Nea does. With the heavy sites, Brave had
33 to 51 processes and Nea 30 or 31.

One blank tab in the four browsers, 2026-11-28, 3 more runs: Nea 109,
111, 109 (median 109); Edge 122, 118, 123 (122); Chrome 192, 189, 191
(191); Brave 161, 202, 204 (202). Edge was near Nea in that run: with one
tab, the browser and GPU processes of the engine are most of the cost (see
the 152 MB of one tab below), and Nea cannot make them smaller. On
2026-12-08 the same scenario gave Nea 119, Edge 165, Chrome 245 and Brave 200
MB (see that section): Edge was 1.4 times Nea, and the Edge and Chrome
figures of that day are 35 % and 28 % above the ones of this run (122 and
191). The earlier run gave less, and the cause is not known.

Before the repeated trim at rest, Nea had approximately 296 MB after
5 min (6 runs: 344, 513, 316, 276, 167, 111), and release 0.1.9
approximately 521 MB (466, 856, 524, 519). The sites change from day to
day: one day earlier, Nea opened at 610 MB and release 0.1.9 at 1633 MB.

Before that trim, the figure after 5 min changed much from run to run.
The page on screen (NYTimes) and the browser and GPU processes make
the difference: one run had 104 MB in the page on screen, a different one
37 MB. Each suspended tab has 0 to 2 MB. With 9 heavy sites and a
Wikipedia article on screen, 5 runs gave 125 to 135 MB: the page on screen
84, the browser process 16 to 20, the GPU process 14 to 18.

With the blocker off, the 20 tabs open at 735 MB (median of 3 runs).
`--js-flags=--optimize-for-size` and `--disable-features=BackForwardCache`
made no difference larger than the noise.

The time to come back to a suspended tab did not change (`tools/return.ps1`,
real pages, 2 runs of each build): approximately 40 ms more than a script
call on the tab on screen, with and without the trims. The computer had
free memory, so the system did not write the trimmed pages to the disk.

With low memory (`tools/pressure.ps1` held 6.6 GB: commit of the system
93 to 95 %, memory load 83 %), the same test gave the same times for Nea
(151 to 177 ms) and no tab was discarded. Release 0.1.9 discarded a tab in
the first 90 s. The page file of the test computer has a fixed size, so
the test did not go as far as a return from the disk.

The trim each 30 s uses no processor time that the test can measure
(`tools/return.ps1`, 9 tabs of heavy sites, 300 s with no input): 76.4 s
for Nea and 77.1 s for release 0.1.9, of which the app used 0.2 s. Almost
all of that time is the page on screen: a Wikipedia article used 17 s of
processor time each minute (GPU process 11, renderer 6), and example.com
or an MDN page used 0.7 to 1.3 s. The article has an animation that
never stops, and the screen was off: see "Screen off, session locked".

That animation costs the same in each browser while a person can see the
window. A page with only a dot of 10 pixels that pulses, each window on
top of the others and its frames counted through the DevTools protocol
(120 each second), processor time in 40 s: Nea 18.0 s, Edge 17.2 s,
Chrome 20.3 s. A measurement that gives 1 s for Edge or Chrome is a
measurement of a covered window: they do not draw then, and Nea does not
draw then either (see "Window covered by a different window").

One tab costs 152 MB: renderer 56, GPU process 55, browser process 25,
utility 9, app 6. No engine switch changed this by more than 3 MB (GPU
rasterization off, shader cache off, one raster thread, background
networking and component update off). `--disable-gpu` gave 108 MB, but
then the engine draws in software.

Tried and not used: `--in-process-gpu` (one process less, but 207 MB after
5 min: the trim does not hold). `--process-per-site` gave 190 MB open and
54 MB after 5 min (11 processes, not 24); it is not on, because a page
that hangs stops the other pages of its site.

The text below is about the cap of the passes before (the setting is now
`live_tabs_limit`, off by default).

A smaller cap is a choice, not a default. With `live_tabs_out_of_sight`
set to 4 (2 after 5 min), the same run gave, with 10 tabs: idle
329 / 535 (default 440 / 776), idle 5 min 55 / 371 (201 / 486); with 40
tabs: idle 387 / 637 (528 / 846), idle 5 min 239 / 481 (240 / 553). The
cost: more tabs are discarded, and a discarded tab loads its page again
when it comes back (approximately 160 ms for the local test page, more
for a real page; a suspended view shows in 15 to 46 ms). It also loses its
back and forward history, its form fields and the state of its scripts.
Its scroll position comes back.

### 2026-12-07: three measures of memory

The README table reports the private working set of the process tree. The
trims of Nea lower exactly that counter (see the start of this page), so
this pass also measures the commit of the tree and what the system gives up.

Windows 11 Pro build 26200, 31.95 GB of RAM, page file of 16 to 64 GB on
C:. Edge and WebView2 runtime 158.0.4370.61. Nea is the working tree after
release 0.1.45, with fixes that were not in a release on that day (`nea.exe`
of 3,582,464 bytes; release 0.1.46 has them). The scenario is "20 heavy sites" of the README (the 10
sites, each two times), a new temporary profile for each browser, no
input, and the window of the browser not in front. `tools/system-memory.ps1`
made the samples: for Nea, 10 s after the last of the 20 tabs loaded, then
each 60 s for 5 min; for Edge, 55 s after the start, then each 60 s for
5 min. Nea was not asked anything during the rest (a request counts as use
and stops the trims at rest). Each sample has:

- the private working set (PWS) of the process tree, in MB;
- the commit (private bytes) of the same tree, in MB;
- the counters of the system: available memory, committed bytes, and the
  working set of the process "Memory Compression" (the RAM that the
  compressed store uses).

"Memory taken from the system" below is the fall of the available memory
between the sample before the browser starts and the sample with the
tabs open, or the rise between the sample at 300 s and a sample about 15 s
after the browser closed. Three runs: run A at 16:30 while compilers ran on
the computer (its system counters are noisy), runs B (18:11) and C (18:24)
on a quiet computer. At the end of each run Nea had 19 tabs suspended, 1
ready, and none whose load was late.

The process tree, in MB:

| | Nea A | Nea B | Nea C | Edge A | Edge B | Edge C |
|---|---:|---:|---:|---:|---:|---:|
| PWS, open | 100.6 | 104.5 | 131.0 | 2288.8 | 2473.6 | 2710.6 |
| PWS, idle 60 s | 121.6 | 135.6 | 136.8 | 2484.2 | 2432.8 | 2585.0 |
| PWS, idle 120 s | 34.1 | 20.7 | 15.5 | 2461.0 | 2405.1 | 2523.2 |
| PWS, idle 180 s | 17.5 | 31.8 | 17.9 | 2411.7 | 2353.9 | 2461.6 |
| PWS, idle 240 s | 28.0 | 20.6 | 16.8 | 2416.6 | 2341.3 | 2456.5 |
| PWS, idle 300 s | 82.7 | 29.3 | 23.0 | 2668.5 | 2622.9 | 2704.5 |
| Commit, open | 2733.8 | 2695.8 | 2429.0 | 2845.3 | 3058.1 | 3362.3 |
| Commit, idle 300 s | 2377.0 | 2375.7 | 2287.6 | 3252.6 | 3184.2 | 3291.6 |
| Commit, mean of 120 to 300 s | 2381.3 | 2389.8 | 2287.4 | 3064.8 | 2980.3 | 3103.3 |
| Processes | 30 | 30 | 30 | 45 to 48 | 48 to 49 | 48 to 49 |

The system, in MB (the quiet runs B and C):

| Change | Available memory | Committed bytes | Memory Compression |
|---|---:|---:|---:|
| B: before Nea to Nea open | -934 | +3358 | +536 |
| B: Nea idle 300 s to Nea closed | +670 | -3043 | -500 |
| B: before Edge to Edge open | -2861 | +3425 | -71 |
| B: Edge idle 300 s to Edge closed | +2943 | -3403 | 0 |
| C: before Nea to Nea open | -1009 | +3295 | +518 |
| C: Nea idle 300 s to Nea closed | +696 | -3254 | -457 |
| C: before Edge to Edge open | -3028 | +3888 | +55 |
| C: Edge idle 300 s to Edge closed | +3043 | -3498 | -1 |

Run A, with noise: Nea open, -840 MB available memory and +575 MB in the
compressed store; Nea closed, +942 and -564.

What the figures show:

- **Working set.** With 20 heavy sites, the working set of Nea at rest is
  15.5 to 34.1 MB in 11 of the 12 samples from 120 s on, and 82.7 MB in one
  (run A, at 300 s). Edge has 2341 to 2705 MB in the same samples. At 60 s
  the trims at rest have not come yet (they start at 120 s), and Nea has
  122 to 137 MB. The figure at rest is a snapshot: the trims come each 60 s
  and the pages come back between them.
- **Memory taken from the system.** Nea takes 934 to 1009 MB with the tabs
  open and 670 to 696 MB at rest. Edge takes 2861 to 3028 MB open and 2943 to
  3043 MB at rest (quiet runs). Nea's trimmed pages are in the compressed store: it grows by 518 to 536 MB
  when the tabs open, and gives back 457 to 500 MB when Nea closes, that is,
  two thirds to three quarters of the memory that Nea takes at rest. Edge
  uses the store little (-71 to +55 MB). Thus the working set of Nea,
  some tens of MB, is not what the tabs cost the computer: they cost about
  0.7 GB at rest. The two runs of 2026-12-08 gave other ratios (2.3 open,
  3.6 to 5.1 at rest) and a higher figure for Nea open (1214 to 1324 MB):
  those are the figures of the README, and the ones of this pass are only
  the record of this day.
- **Commit.** The tree of Nea has 2287 to 2390 MB of commit (mean of the
  samples from 120 s on), and the tree of Edge 2980 to 3103 MB: Nea has 20 to
  26 % less (22, 20 and 26 % in runs A, B and C). At the sample at 300 s the
  difference is 25 to 30 % (27, 25 and 30 % in runs A, B and C). The commit
  of Nea falls between "open" and 300 s (by 141 to 357 MB). The commit of
  Edge goes up in runs A and B (by 407 and 126 MB) and falls in run C (by
  71 MB). On 2026-12-08 the difference was 18 to 22 % (mean) and 22 to 27 %
  (300 s): see that section.
- **The system's own commit counter.** Committed bytes of the whole system
  change by +3295 to +3358 MB (Nea) and +3425 to +3888 MB (Edge) when the
  browser opens, and by -3043 to -3254 MB (Nea) and -3403 to -3498 MB (Edge)
  when it closes. In these runs the rise on open was 2 to 15 % lower for Nea.
  The two runs of 2026-12-08 did not repeat that: the rise on open was 1 %
  lower for Nea in one run and 7 % higher in the other. So Nea and Edge are
  about equal by this counter, and there is no claim that Nea has less
  commit by it. In the runs of 2026-12-07, the system counter was 0.7 to
  1.0 GB larger than the commit of the tree for Nea, and 0.2 to 0.5 GB larger
  for Edge. The difference is not explained, and nobody investigated it.

The figures of this pass and of 2026-11-27 and 2026-12-01: the Edge figures
agree (open, median 2474 MB against 2586; at 300 s, median 2669 against
2619; the runs of 2026-11-27 were 2440 to 2632 and 2601 to 2672). Nea at
300 s agrees (median 29 MB against 31; 23.0 to 82.7 in these runs). Nea open
does not: 100.6 to 131.0 MB against 218 MB for 0.1.33, and 396 MB for 0.1.32
on 2026-12-01. The build differs, the sites differ from day to day, and the
protocol differs (here one sample at the stated time). The next section
explains the moment of the sample: a single sample 10 s after the last load
is not stable for Nea (about 150 to about 1,600 MB in the runs of
2026-12-08), so the range of 100.6 to 131.0 MB of this pass came from
samples taken at a good moment of the sleep tick. The median of 107 MB of
2026-12-08 is inside that range. The 218 MB of 0.1.33 was not reproduced and
its cause is not known.

Time to come back to a tab (same computer and day; 20 heavy sites, 5 min
with no input, the 19 tabs out of sight suspended and trimmed). The
measure is the one of `tools/return.ps1`: the time from the select command
to the first answer of a script in the page. 10 tabs: median 132 ms,
minimum 52 ms, maximum 198 ms. A second pass about 50 s later, with the
tabs suspended again: median 125 ms, maximum 248 ms. Earlier runs of the
test of `tools/return.ps1` (9 tabs, 3 sites) gave 160 to 270 ms (see above).
The trimmed pages were still in RAM (the compressed store), so this is not a
return from the page file.

Limits:

- Three runs, and one of them (A) was on a noisy computer: its system
  counters are not used above, only its tree figures.
- A person touched the computer once in the Edge phase of run B (between
  the samples at 60 s and 120 s). Nea's phases had no input in any run.
- Only Edge was measured with the new counters. Chrome and Brave were not.
- The "memory taken" figures are differences of the available memory of the
  whole computer. Other programs, and the cache of the file system, move
  that counter too.
- The computer has 32 GB. No computer with less RAM was measured (Windows
  Sandbox was not available), and no return of a tab from a page file on a
  disk was measured.
- The return time is from one pass of 10 tabs and a second pass: not a
  distribution over many runs.

### 2026-12-08: the same-day comparison of four browsers

The table of the README comes from this pass: Nea, Edge, Chrome and Brave on
one computer, on one day, with the tools of the repository unchanged
(`tools/measure.ps1` for the private working set, `tools/system-memory.ps1`
for the commit and the system counters).

- Computer: Windows 11 Pro 10.0.26200, 32,719 MB of visible RAM, Ryzen 5
  2600 (12 logical processors), page file of 16 GB at the start and 64 GB at
  most, commit limit 49,103 MB. PowerShell 5.1.
- Versions: Edge 158.0.4370.61, Chrome 158.0.8127.108, Brave 158.1.100.62
  (Chromium 158), WebView2 runtime 158.0.4370.61. Each browser had a new
  temporary profile (the one of the tool).
- Nea: `target\release\nea.exe` of 3,781,120 bytes (time stamp 2026-12-08
  17:01:22, SHA-256 `F681BE8D...3FCE2`): the development build after release
  0.1.45, with the work tree of that day (release 0.1.46 is that code plus
  the two later changes at Low pressure). The build was
  not made again during the pass. The change of the park at Low pressure,
  later on the same day, concerns only Low pressure, and these runs had none
  (available RAM 14.2 to 15.0 GB of 32 GB).
- "Heavy sites" are the 10 sites of `tools/system-memory.ps1`, each two
  times, in that order (the tool `measure.ps1` has no heavy list of its own:
  the same 10 addresses were passed to `-ManyUrls`). The light pages are the
  default of the tool: 5 sites, each 4 times.
- Samples: one blank tab, the median of 3 samples for each run; 20 tabs, the
  median of 31 samples 2 s apart (so in 60 s), also for the phase after 300 s
  with no input. The runs of the second group are the single samples of
  `tools/system-memory.ps1` (10 s after the last load for Nea, 55 s after the
  start for Edge, then each 60 s for 5 min), with the definitions of the
  section of 2026-12-07.
- Machine state: one process that the test did not start (`node`) used 10.7
  to 11.6 % of the processor in all the runs, steady. The machine was quiet,
  not idle. One run of Nea with the heavy sites (the third) may have had
  input in the last minutes of its rest phase (the idle time of the session
  was 194 s at its end); its figure (23.3 MB) is in line with the other two,
  and it is kept.
- The figures in the README are these, rounded to the nearest MB.

One blank tab, MB (3 runs, each the median of 3 samples):

| Browser | Run 1 | Run 2 | Run 3 | Median | Processes |
|---|---:|---:|---:|---:|---:|
| Nea | 118.6 | 118.9 | 118.7 | 118.7 | 8 |
| Edge | 164.8 | 161.9 | 166.9 | 164.8 | 11 to 12 |
| Chrome | 244.6 | 242.6 | 244.8 | 244.6 | 16 |
| Brave | 199.5 | 199.5 | 202.1 | 199.5 | 7 |

The blank-tab figures of Edge and Chrome are 35 % and 28 % above the ones that
this page and the README had before (122 and 191 MB, 2026-11-28). The spread
between the three new runs is 5 MB, so it does not explain the difference.
The earlier run gave less, and the cause is not known (the version of the
browser, the work of a new profile at its first start, or something else).
Brave (199.5 against 202) and Nea (118.7 against 113) agree with the figures
before.

20 light pages (one run for each browser), MB:

| Browser | Open | 5 min with no input | Processes |
|---|---:|---:|---:|
| Nea | 59.8 | 15.7 | 23 |
| Edge | 403.3 | 416.9 | 24 |
| Chrome | 434.5 | 461.1 | 24 |
| Brave | 448.4 | 461.8 | 23 |

20 heavy sites, MB (Nea: 3 runs; the others: one run):

| Browser | Open | 5 min with no input | Processes (open / idle) |
|---|---:|---:|---|
| Nea, run 1 | 181.9 | 21.2 | 63 / 30 |
| Nea, run 2 | 102.9 | 39.7 | 31 / 30 |
| Nea, run 3 | 107.4 | 23.3 | 30 / 30 |
| Nea, median | 107.4 | 23.3 | |
| Edge | 2620.3 | 2725.6 | 48 / 49 |
| Chrome | 2892.8 | 3240.8 | 63 / 64 |
| Brave | 2654.4 | 2519.4 | 46 / 36 |

Nea open and the moment of the sample. The figure of Nea with the heavy
sites open depends on the moment: the tool takes 31 samples from 10 to 70 s
after the last page loaded, and the tabs that just loaded stay awake until
the next sleep tick (each 15 s, `SLEEP_EVERY_MS` in `src/app.rs`, after the
10 s of `SETTLE_AFTER_LOAD`). Loading the 20 tabs takes 29 to 40 s, so the
first tabs are long out of sight when the last one loads, and a number of the
last ones are still awake. One sample at that moment is a lottery. These
were measured on the same build, with the 20 heavy sites opened one after the
other:

| Sample | Nea, private working set (MB) | Tabs ready / suspended |
|---|---:|---|
| `system-memory.ps1`, 10 s after the last load, run 1 | 798.1 | not recorded |
| the same, run 2 | 153.8 | not recorded |
| a timeline, 9 s after the last load, run 1 | 302.7 | 3 / 17 |
| a timeline, 9 s, run 2 | 1595.8 | 13 / 7 |
| a timeline, 9 s, run 3 | 1641.4 | 13 / 7 |
| the same timelines, 23 s | 124.9, 107.4, 123.0 | 1 / 19 |
| the same timelines, 60 s | 107.6, 84.5, 95.8 | 1 / 19 |

The next sleep tick suspended the awake tabs: the working set fell from 1596
to 689 MB (run 2) and from 1641 to 805 MB (run 3) 12 s after the last load,
and to 107 to 123 MB at 23 s. After that it moves between 56 and 180 MB in
the next minutes, as the engine trims come (2, 20, 25, 30, 35, 45 and 80 s
after the last suspend, then each 30 s). The median of the samples from 10 to
70 s of the timelines was 107.6, 93.4 and 96.0 MB. So one sample in the first
25 s or so after the last load can read from about 150 MB to about 1,600 MB,
and the median over 10 to 70 s mostly cancels it, but not wholly: the three
runs of the tool gave 102.9 to 181.9 MB with the same protocol (a spread of
77 %). The timelines were made with a script that only reads the state of the
tabs and the memory: it is not in the repository.

The 218 MB that this table had for release 0.1.33 (2026-12-01) is above the
three new runs (102.9 to 181.9 MB). It was not reproduced and it is not
explained: there is no binary of 0.1.33, and the day, the content of the real
sites and the build differ. The cause of the 218 is not known. The range of
100.6 to 131.0 MB of 2026-12-07 came from samples taken at a good moment of
the tick.

The second group, two runs of `tools/system-memory.ps1` (18:49 and 19:04),
MB. Nea and Edge only: the tool measures only Edge with these counters, so
Chrome and Brave have no "memory taken from the system" and no commit of the
system:

| | Nea 1 | Nea 2 | Edge 1 | Edge 2 |
|---|---:|---:|---:|---:|
| PWS, open (10 s after the last load for Nea) | 798.1 | 153.8 | 2703.4 | 2697.1 |
| PWS, idle 60 s | 116.4 | 140.4 | 2642.9 | 2639.9 |
| PWS, idle 120 / 180 / 240 / 300 s | 21.3 / 19.7 / 19.6 / 39.6 | 26.2 / 23.2 / 24.6 / 34.4 | 2533.7 / 2496.6 / 2508.6 / 2692.1 | 2530.2 / 2464.5 / 2481.8 / 2716.2 |
| Commit, open | 3017 | 2847 | 3298.3 | 3367.2 |
| Commit, mean of 120 to 300 s | 2563.3 | 2461.9 | 3143.2 | 3134.4 |
| Commit, 300 s | 2545.2 | 2426.3 | 3286.2 | 3308.1 |
| Taken from the system, tabs open | 1214 | 1324 | 2810 | 3011 |
| Taken from the system, at rest | 653 | 757 | 3315 | 2717 |
| Committed bytes of the system, change on open | +3214 | +3665 | +3248 | +3439 |
| Committed bytes of the system, change on close | -2759 | -3355 | -3906 | -3328 |
| Compressed store, change on open / on close | +480 / -550 | +577 / -523 | -3 / 0 | -9 / 0 |
| Processes | 30 to 31 | 31 | 49 | 47 to 49 |

What the figures show:

- **Memory taken from the system** (the figure that the README uses for the
  ratio; the working set is not what the tabs cost the computer). At rest,
  Edge takes 3.6 to 5.1 times what Nea takes (2717 / 757 and 3315 / 653):
  about 4 times, from two runs. Just after the pages open, it takes 2.3 times
  (2810 / 1214 and 3011 / 1324). Nea takes 1214 to 1324 MB with the tabs open
  and 653 to 757 MB at rest. The width of the range at rest comes from both
  browsers: the Edge figures are 22 % apart between the two runs and the Nea
  figures 16 %.
- **Commit.** The tree of Nea has 18 to 22 % less commit than the tree of
  Edge (mean of the samples from 120 to 300 s; 18.4 and 21.5 % in the two
  runs) and 22 to 27 % less at the sample at 300 s (22.5 and 26.7 %).
- **The system's own commit counter shows no clear difference.** When the
  browser opens, committed bytes of the whole system rose by 3214 and 3665 MB
  for Nea and by 3248 and 3439 MB for Edge: 1 % less for Nea in one run and
  7 % more in the other. When it closes, they fell by 2759 and 3355 MB for
  Nea, and by 3906 and 3328 MB for Edge (29 % less and 1 % more for Nea). The
  same counter gave 2 to 15 % less for Nea in the runs of 2026-12-07; the
  two runs of this day do not repeat it, so the claim is not made. The
  system counter minus the commit of the tree (open, and at 300 s against the
  fall on close) is between -0.05 and +0.93 GB in the 8 pairs of these two
  runs; the difference is not explained.
- **The compressed store.** Nea's trimmed pages are in it: it grows by 480
  and 577 MB when the tabs open and gives back 550 and 523 MB when Nea closes
  (84 and 69 % of the memory that Nea takes at rest). Edge uses it little
  (-9 to -3 MB when it opens).
- **The working set.** Edge has 24 times the working set of Nea with the
  heavy sites open (2620 / 107.4; Chrome 27, Brave 25; 14 to 25 for Edge
  with the three runs of Nea) and 117 times at rest (2726 / 23.3). That is
  true for this counter, but it is the figure most favorable to Nea: the
  trims of Nea act on it directly and the pages stay in the compressed store.
  What the tabs cost the computer is the ratio of memory taken from the
  system: 3.6 to 5.1 times at rest, not a hundred times.

Limits:

- The "taken from the system" figures are differences of the available
  memory of the whole computer: other programs and the cache of the file
  system move that counter too. Two runs only.
- The cells of Edge, Chrome and Brave with 20 tabs, and the light pages of
  Nea, are one run each. Their spread from run to run was not measured on
  this day (Nea with the heavy sites, the only repeated one, had a spread of
  77 % in the open figure).
- Not measured: the commit and the "taken from the system" of Chrome and
  Brave, any build of Nea other than this one, and a computer with less RAM.
- A Chrome window that the test did not start was open during the runs; the
  tool counts only the process trees that it started.

### 2026-12-08: a simulated low-memory test

This is a **simulation**: a helper process on the 32 GB computer takes RAM and
touches it until the available RAM is at a target. It is not a computer with
8 GB. The build is the "before" one of the next section (it did not park a
view at Low pressure): `nea.exe` of 3,781,120 bytes, with a new data folder,
the usage log on and the 20 heavy sites opened one after the other in each
run. The pressure was held for 60 to 90 s, with a sample each 2 s (the
private working set and the commit of the whole tree, the state of the tabs
and the counters of the system).

The helper allocates chunks of 128 MB with `VirtualAlloc`, fills them with
random bytes and writes one byte in each page each 2 s, so that the pages stay
in RAM. It frees everything when the available RAM is under 1800 MB, when the
free commit is under 1800 MB, when a loop of it stops for more than 5 s, or
after 900 s. A second process kills it under 1500 MB of available RAM, under
2000 MB of free commit, when its status file is 10 s old, or after 900 s; it
never had to.

Limits of the simulation:

- The total RAM stays 32 GB. The threshold of the memory load (85 % by
  default) is a percentage, so it is exercised only as a percentage: 85 % is
  4.9 GB of available RAM here and 1.2 GB on 8 GB.
- The lowest available RAM reached with the 20 heavy sites was 5.0 GB, at the
  start of one hold (median of that run 5.7 GB, lowest sample 5.5 GB). The
  helper could not go lower: the other programs of the computer hold 35 to
  36 GB of commit (72 to 73 % of the limit of 49.1 GB), the memory of the
  helper counts as commit, and the guard on the free commit stopped it. The
  system commit was never above 95.3 %. A target of 2.5 GB was not run.
- The page file (16 to 64 GB) was almost unused (peak 5.3 GB) and the standby
  list held 11 to 13 GB, which a computer with 8 GB would not have.

| Run | Pressure | Reached (available RAM, load, system commit) | What happened |
|---|---|---|---|
| 3 runs, no pressure | none | 13.6 to 14.1 GB, 57 to 59 %, 78 to 79 % | no pressure event; 19 tabs suspended, 1 ready |
| 3 runs, pressure first, then Nea starts | target 6.5 GB | 6.4 GB (lowest sample 6.0), 80 %, 93.5 to 95.3 % | Low at the first tick after Nea started (15 s); back to None 0 to 5 s after the release |
| 1 run, the same | target 5.0 GB | 5.7 GB (lowest sample 5.5), 82 %, 95.0 to 95.2 % | the same |
| Nea first with its 20 tabs asleep, then 3 steps of pressure | 6.5 GB, then 5.0 and 4.0 as targets | 6.4 GB at the three steps (the guard held it), 80 %, 95.0 to 95.3 % | None to Low once, 25 s after the first target; Low to None 1 s after the release |
| Nea first, `memory_pressure_percent` 70 | 9.0 GB | 8.8 to 9.1 GB, load 72 %, commit 88.8 to 89.5 % | None to Low at the first tick after the crossing |
| Nea first, the default 85 | 9.0 GB | 8.6 to 9.0 GB, load 72 %, commit 90.0 to 90.7 % | None to Low |
| Nea first, `suspend_after_secs` 300 | 6.5 GB | 6.3 to 6.5 GB, 80 %, 94.7 to 95.3 % | None to Low; see below |

Confirmed:

- **Low by the commit path.** With the default setting, the load was 72 %
  (under 85) and the commit 90.0 to 90.7 %: Low began. The run sat right at
  the threshold of 90 %, so this is a borderline confirmation.
- **Low by the load path.** With `memory_pressure_percent` at 70, the load was
  72 % and the commit under 90 % (88.8 to 89.5): Low began.
- **The tabs suspend at once with a "suspend" setting above 0.** With
  `suspend_after_secs` 300, 4 views were ready and 16 suspended before the
  pressure (the active tab and `AWAKE_TABS`). The first sample after Low (10
  s after the event) had 1 ready and 19 suspended: within one sleep tick of
  15 s. The sample before it was too far back to tell which tab went first.
  The same on the build of the next section (14.6 s after the event).
- **No crash, no blank page.** `crash.log` was empty in all runs, no engine
  process failed, and the length of the text of each page that was read was
  the same as with no pressure (two of the sites send an empty or a blocking
  page to this client in every run, with or without pressure). The tabs came
  back after the pressure ended with the same page text.
- **Return times** (script reply on the tab, build before the fix): the first
  tab 145 to 187 ms under Low against 80 to 115 ms with no pressure; the
  others 14 to 61 ms against 29 to 83 ms. A new tab opened in 339 to 446 ms
  in all runs, but one (1726 ms after a release, not repeated).
- **The effect of Low with the default settings.** With the default "suspend"
  setting of 0 every tab already sleeps when it is left, so in all runs 19
  tabs were suspended and 1 ready with and without pressure: Low changes how
  tabs sleep, not whether.
- **A cost.** Nea held more commit under Low: the commit of the tree (median
  of the second half of the hold) was 2390, 2403 and 2347 MB with no pressure
  and 2849, 2953 and 2957 MB at Low (three runs each; 450 to 610 MB more, 19 to
  26 %). When the tabs were asleep before the pressure began, the pressure
  alone did not raise it (2541 MB before, 2276 MB during). This build did
  not park a view at Low. The next section isolates the cause and gives the
  fix.

Not confirmed:

- The default memory load of 85 % alone. No run had a load of 85 % or more
  with a commit under 90 %: here 85 % needs about 10.1 GB held, and that is a
  commit of 93 to 94 %.
- The Windows low-memory signal. It never signalled in these runs (the query
  was false each time, no `low_memory_signal` event in any usage log).
- High (commit of 97 % or more for 10 s) and the discard of a tab: the
  system commit never went above 95.3 %, and no tab was discarded.
- The time between the crossing of the threshold and Low: Low appeared 20 to
  25 s after the target was set, during the 20 to 30 s that the helper takes to
  reach it, and the instant of the crossing was not logged. "Within one tick"
  follows from the code, not from a measurement.
- The order in which tabs go to sleep or are discarded.
- A computer with 8 GB, a return from a page file on a slow disk, and any rule
  that depends on the total RAM.

### 2026-12-08: the park at Low pressure

Until this change, a view was not parked at Low pressure (the park was only
for no pressure). The simulated test above, with the helper that holds memory,
showed that 20 heavy tabs then held 450 to 610 MB more
commit. This pass isolates the cause and checks the fix.

Same computer and engine as the pass of 2026-12-07 (32 GB, Windows 11 build
26200, WebView2 runtime 158.0.4370.61). Scenario: a new data folder, Nea
started, the 20 heavy sites opened one after the other, then 90 s with no
input; the commit of the tree (private bytes of all the processes) is the
median of the second half of the 90 s, and the figures of the GPU process
and of the 24 renderers are the sum at the end of it. The builds are
release 0.1.45 with fixes that were not in a release on that day (release
0.1.46 has them; a later change, the
function `memory::parks_before_suspend`, also parks at Low the views that
keep their GPU surfaces with a "suspend" setting above 0; it is unit tested
and was not measured, and with the default setting the behavior is the one
measured here): "before" is
`nea.exe` of 3,781,120 bytes (SHA-256 `F681BE8D...3FCE2`), "after" is the
one of this change (3,781,632 bytes, SHA-256 `9C7C0DB8...88737`; a later
build, after a change of a comment, has `37F290EB...09D80`). The
variants for the isolation were the "before" build with a temporary switch
for the park, built for the test and not kept. Low pressure with no real
pressure was forced with `memory_pressure_percent` 40 (the load was 45 to
60 %); no helper ran. MB, three runs each:

| Case | Tree commit | Tree PWS | GPU process commit | Renderers commit |
|---|---:|---:|---:|---:|
| Before, no pressure | 2361, 2412, 2437 | 105, 111, 170 | 413, 433, 453 | 1708, 1768, 1782 |
| Before, Low forced | 2846, 2852, 2935 | 136, 137, 142 | 588, 618, 645 | 2001, 2054, 2167 |
| Before, no Low, no park (switch) | 2872, 2895, 2935 | 140, 142, 150 | 611, 614, 619 | 2053, 2109, 2117 |
| Before, Low forced, park allowed (switch) | 2353, 2385, 2602 | 88, 103, 118 | 413, 426, 448 | 1776, 1788, 1970 |
| After, Low forced | 2338, 2355, 2409 | 90, 93, 115 | 422, 425, 450 | 1745, 1757, 1783 |

- The extra is the park: with no park and no Low, the tree holds the same
  extra as at Low with no park (2.87 to 2.94 GB). The other parts that
  change at Low (the trim of Nea's own working set, the measure of the
  commit of each page, no spare view) are off in that case, so they are
  not needed to explain the extra, and they were not tested one by one.
  The real system was at Low part of the time in one of the three runs
  (the commit of the other programs was near 90 %); the park was off in all
  three.
- One run with the park allowed (2602 MB, renderers 1970 MB) was 190 MB above
  the other two; the cause was not found. The median of the three is
  2385 MB.
- With a real pressure (simulated: the helper held 8.7 GB, so that the
  commit of the system was 92 to 93 % with the tabs of Nea, the memory load
  73 %, and Low came from the commit; one run of each, 90 s): before 2941 MB
  (GPU 610, renderers 2161); after 2467 MB (GPU 431, renderers 1861). The
  "after" run is 30 MB above the highest of the no-pressure runs of
  "before" (55 MB above their median) and its renderers are 80 MB above the
  highest: inside what one run can show, but it is one run.
- The views still suspend as fast: with `suspend_after_secs` 300, 4 views
  were awake before the pressure and 1 (the one on screen) in the first
  sample, 14.6 s after Low began (a sleep tick is 15 s). This run was with the
  "after" build and a helper at its commit guard (commit 94.9 %).
- Time to come back to a tab under Low (script reply on the tab, ms): before
  the change 182, 151 and 113 for the first tab, and 14 to 62 for the
  others; after, 95, 97 and 117 for the first tab, and 27 to 68 for the
  others, as with no pressure (70 to 134, and 28 to 75). The park costs 200
  ms of the tick of each view and the return is not slower.
- Not measured: Low or High on a computer with less RAM, the Windows
  low-memory signal (it did not fire), and High (the commit of the system
  did not reach 97 %: no tab was discarded in any run).

### 2026-12-09: release 0.1.46, Nea alone

A check of release 0.1.46 on the computer of the pass of 2026-12-08, Nea only
(no Edge, Chrome or Brave), with `tools/measure.ps1` unchanged and the same
command lines: one blank tab (`-Only about-blank`, 3 samples), 20 light pages
and 20 heavy sites (`-Only 20-tabs-open,20-tabs-idle -Samples 31`; the heavy
sites are the same 10 addresses in the same order, passed to `-ManyUrls`).
The table of the README is not changed: it keeps its figures of 2026-12-08.

- Nea: `nea.exe` built on the test machine from the commit of the tag
  `v0.1.46` (work tree clean): 3,781,632 bytes, time stamp 2026-12-09
  09:27:25, SHA-256 `00DA3CB7...EAB65`. This is not the published file. The
  published `nea.exe` has 3,783,168 bytes (read from the release, not
  downloaded), so it is not the same file, and it was not run.
- Machine: Windows 11 Pro 10.0.26200, 32,719 MB of RAM, WebView2 runtime
  158.0.4370.61. Available RAM was 13.7 to 16.7 GB of 32 GB: no memory
  pressure, so the changes of the memory policy at Low pressure are not in
  these figures. One `node` process that the test did not start used 11.5 to
  12.8 % of the processor in all the runs, as on 2026-12-08.
- Some runs were discarded because the owner minimized the test window: a
  minimized window puts its pages to sleep and wakes no new tab, so the
  figure is 4 to 11 MB and tabs do not finish loading. A light run and two
  heavy runs with no record of the state of the window were not counted
  either. A watcher that only reads the state of the window was on for the
  runs of the medians of the light pages and the heavy sites, and it saw no
  minimized window.

Runs that count, MB (the median is in bold):

| Scenario | Runs | Median | 2026-12-08: runs and median | Median inside that spread? |
|---|---|---:|---|---|
| One blank tab | 118.0, 120.7, 118.9 | **118.9** | 118.6, 118.9, 118.7; 118.7 | yes, at its upper end (single runs 118.0 and 120.7 are outside, by 0.6 and 1.8 MB) |
| 20 light pages, open | 59.7 | **59.7** | 59.8 | not testable: one run on each day |
| 20 light pages, 5 min | 14.4 | **14.4** | 15.7 | not testable: one run on each day |
| 20 heavy sites, open | 116.1, 139.3, 133.1 | **133.1** | 181.9, 102.9, 107.4; 107.4 | yes (102.9 to 181.9) |
| 20 heavy sites, 5 min | 32.8, 21.3, 32.5 | **32.5** | 21.2, 39.7, 23.3; 23.3 | yes (21.2 to 39.7) |

- The medians of the heavy sites are higher than those of 2026-12-08 (24 %
  open, 39 % at rest). Each of the 3 runs is inside the spread of that day,
  which was wide (77 % open), and 3 runs on each day cannot say if the
  difference is real. The real sites change from day to day.
- Two more valid blank-tab runs exist (119.4 with `NEA_TRACE=1`, and 120.5):
  they are not in the median. The first two runs of the median have no record
  of the state of the window, but their largest process is 55 MB, and a
  minimized window had 4 MB.
- Not measured: the other browsers on this day, a published `nea.exe`, any
  pressure (Low or High), and a second run of the light pages.

### 2026-12-12: release 0.1.48 against 0.1.47

`tools/measure.ps1`, one run of each scenario with each version, one version
after the other on the same day. 0.1.47 is the published `nea.exe`. The
idle light pages had three runs of each version, in turns. Other programs
used 30 to 100 % of the processor during the runs (`node` and headless
Chromium processes that the test did not start).

| Scenario | 0.1.47 (MB) | 0.1.48 (MB) |
|---|---:|---:|
| The app with no views | 5.9 | 6.0 |
| One blank tab | 122.7 | 119.0 |
| A light page | 128.5 | 137.4 |
| A heavy page, with blocking | 322.1 | 299.2 |
| 20 tabs, 19 discarded by a command | 174.7 | 184.9 |
| 20 light pages, open | 81.1 | 69.5 |
| 20 light pages, 5 min with no input | 6.9, 16.8, 13.8 (**13.8**) | 14.9, 13.4, 15.1 (**14.9**) |
| Start with a session of 50 tabs | 124.1 | 121.6 |

- No scenario is out of the spread of the other version. The first idle run
  of 0.1.47 (6.9 MB) is the only one far from the others.
- Start (`tools/compare.py startup`, median of 7 starts): 924.5 and 934.1 ms
  with 0.1.47, 939.9 and 942.9 ms with 0.1.48. Single starts went from 886
  to 1002 ms. Speedometer 3.1 went down in each run, whatever the version:
  17.4 (0.1.47), 17.0 (0.1.48), 16.5 (0.1.47), 16.2 (0.1.48).
- Not measured: the 20 heavy sites, the other browsers, any pressure.
