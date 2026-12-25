"""Compares Nea with Edge, Chrome and Brave on the same machine.

Each browser starts with a profile of its own (never the one you use), with
the same window size, and in its default configuration. A server on this
computer (127.0.0.1 only) serves the test pages and receives their results.

Measures:
  startup     From the start of the process to the first paint of a page with
              text (first-contentful-paint). The profile was used once before:
              this is a second start, with the files in the file cache.
  speedometer Speedometer 3.1 score (web app responsiveness). Higher is better.
  jetstream   JetStream 2.2 score (JavaScript and WebAssembly). Higher is better.
  motionmark  MotionMark 1.3.2 score (graphics). Higher is better.
  sites       Time from the request for a new tab with the site to the end of
              its load event, for real sites. Every round visits the sites in all the browsers before
              the next round, so a slow moment of the network does not fall on
              one browser only.
  idle        Part of one core that all the processes of the browser use,
              with the sites of `sites` open, while nobody touches it (one
              measure in each round of `sites`, which makes it).

The three benchmarks are the official WebKit sources, served from this
computer: clone them into target/bench-assets first (see docs/compare.md).

The script drives Nea through its bench pipe (NEA_BENCH) and the Chromium
browsers through their debug protocol, which listens on 127.0.0.1 only.
Keep the browser window in front and do not use the computer while a measure
runs: a covered window gets less time to draw.

Usage:
  python tools/compare.py startup speedometer --nea target/release/nea.exe
  python tools/compare.py all --nea target/release/nea.exe --out compare.json
"""

from __future__ import annotations

import argparse
import ctypes
import ctypes.wintypes as wt
import http.server
import json
import mimetypes
import os
import shutil
import socketserver
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path
from urllib.parse import parse_qs, unquote, urlparse

from websockets.sync.client import connect as ws_connect

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "target" / "bench-assets"
WINDOW = (80, 80, 1480, 980)

BROWSERS = {
    "Edge": r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
    "Chrome": r"C:\Program Files\Google\Chrome\Application\chrome.exe",
    "Brave": r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
}

BENCHMARKS = {
    # name: (folder in ASSETS, start page, kind of reporter, timeout in s)
    "speedometer": ("sp31", "index.html?startAutomatically=true", "sp", 600),
    "jetstream": ("js22", "index.html?report=true", "js", 1500),
    "motionmark": ("mm132/MotionMark", "index.html", "mm", 900),
}

SITES = [
    "https://en.wikipedia.org/wiki/Web_browser",
    "https://www.bbc.com/news",
    "https://www.cnn.com/",
    "https://www.reddit.com/r/programming/",
    "https://github.com/rust-lang/rust",
    "https://stackoverflow.com/questions/11227809",
    "https://www.amazon.com/",
    "https://www.youtube.com/",
    "https://www.theverge.com/",
    "https://www.espn.com/",
]

START_PAGE = """<!doctype html><html><head><meta charset="utf-8"><title>Nea compare</title>
<style>body{font:16px/1.5 system-ui;margin:40px;max-width:760px}</style></head><body>
<h1>Start</h1><p>%s</p>
<script>
const run = new URLSearchParams(location.search).get('run');
new PerformanceObserver((list) => {
  for (const e of list.getEntries()) {
    if (e.name === 'first-contentful-paint') {
      fetch('/mark?run=' + run + '&fcp=' + (performance.timeOrigin + e.startTime), {keepalive: true});
    }
  }
}).observe({type: 'paint', buffered: true});
</script></body></html>""" % ("Text of the page. " * 200)

# Put into the start page of a benchmark: it starts the run when the page
# does not start by itself, and sends the score when the page shows it.
REPORTER = """<script>(() => {
const run = location.pathname.split('/')[2];
const kind = '%s';
const score = () => {
  if (kind === 'sp' && location.hash === '#summary') return document.getElementById('result-number').textContent;
  if (kind === 'js') { const e = document.querySelector('#result-summary.done .score'); return e && e.textContent; }
  if (kind === 'mm') { const e = document.querySelector('.score-container .score'); return e && e.textContent; }
  return null;
};
const check = () => {
  const value = parseFloat(score());
  if (!isNaN(value)) { fetch('/mark?run=' + run + '&score=' + value); return; }
  setTimeout(check, 1000);
};
if (kind === 'mm') {
  const go = () => {
    // The page measures the frame rate of the screen first; a run that
    // starts before has no frame rate, and its score means nothing.
    const label = document.getElementById('frame-rate-label');
    const button = document.getElementById('start-button');
    if (label && label.textContent.trim() && !button.disabled) { setTimeout(() => button.click(), 1000); return; }
    setTimeout(go, 250);
  };
  go();
}
setTimeout(check, 1000);
})();</script>"""

mimetypes.add_type("text/javascript", ".mjs")
mimetypes.add_type("text/javascript", ".js")
mimetypes.add_type("application/wasm", ".wasm")


def log(text: str) -> None:
    print(text, file=sys.stderr, flush=True)


class Marks:
    """What the pages told the server, by run id."""

    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.values: dict[str, dict[str, float]] = {}

    def put(self, run: str, key: str, value: float) -> None:
        with self.lock:
            self.values.setdefault(run, {})[key] = value

    def wait(self, run: str, key: str, timeout: float) -> float | None:
        deadline = time.time() + timeout
        while time.time() < deadline:
            with self.lock:
                if key in self.values.get(run, {}):
                    return self.values[run][key]
            time.sleep(0.02)
        return None


def serve(marks: Marks) -> tuple[socketserver.TCPServer, int]:
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self) -> None:  # noqa: N802 (the name is the library's)
            url = urlparse(self.path)
            query = {k: v[0] for k, v in parse_qs(url.query).items()}
            if url.path == "/mark":
                for key, value in query.items():
                    if key != "run":
                        marks.put(query.get("run", ""), key, float(value))
                return self.answer(b"", "text/plain")
            if url.path.startswith("/r/"):
                # /r/<run>/<benchmark folder>/<file>
                parts = unquote(url.path).split("/", 3)
                return self.bench_file(parts[3] if len(parts) > 3 else "")
            return self.answer(START_PAGE.encode(), "text/html; charset=utf-8")

        def bench_file(self, rest: str) -> None:
            path = (ASSETS / rest).resolve()
            if path.is_dir():
                path = path / "index.html"
            if ASSETS.resolve() not in path.parents or not path.is_file():
                if os.environ.get("COMPARE_DEBUG"):
                    log(f"404 {rest}")
                self.send_error(404)
                return
            body = path.read_bytes()
            kind = mimetypes.guess_type(path.name)[0] or "application/octet-stream"
            for folder, page, reporter, _ in BENCHMARKS.values():
                if rest == f"{folder}/{page.split('?')[0]}":
                    body = body.replace(b"</body>", (REPORTER % reporter).encode() + b"</body>", 1)
            self.answer(body, kind)

        def answer(self, body: bytes, kind: str) -> None:
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_: object) -> None:
            pass

    server = socketserver.ThreadingTCPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, server.server_address[1]


# --- Processes -------------------------------------------------------------

kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
user32 = ctypes.WinDLL("user32", use_last_error=True)
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
WM_CLOSE = 0x0010


def pids_mentioning(text: str) -> list[int]:
    """Processes whose command line has `text` (a profile folder)."""
    script = (
        "Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -and $_.ProcessId -ne $PID -and "
        f"$_.CommandLine.Contains('{text}') }} | ForEach-Object {{ $_.ProcessId }}"
    )
    out = subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True).stdout
    return [int(x) for x in out.split() if x.isdigit()]


def alive(pid: int) -> bool:
    handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not handle:
        return False
    code = wt.DWORD()
    kernel32.GetExitCodeProcess(handle, ctypes.byref(code))
    kernel32.CloseHandle(handle)
    return code.value == 259  # STILL_ACTIVE


def cpu_seconds(pids: list[int]) -> float:
    """User and kernel time of the processes, in seconds."""
    total = 0
    for pid in pids:
        handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
        if not handle:
            continue
        times = [wt.FILETIME() for _ in range(4)]
        if kernel32.GetProcessTimes(handle, *[ctypes.byref(t) for t in times]):
            for t in times[2:]:
                total += (t.dwHighDateTime << 32) | t.dwLowDateTime
        kernel32.CloseHandle(handle)
    return total / 1e7


def close_windows(pids: list[int]) -> None:
    """Sends WM_CLOSE to the visible top windows of the processes, as a
    person who closes the window: the profile is not marked as crashed."""
    wanted = set(pids)
    found: list[int] = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def each(hwnd, _):
        pid = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        if pid.value in wanted and user32.IsWindowVisible(hwnd):
            found.append(hwnd)
        return True

    user32.EnumWindows(each, 0)
    for hwnd in found:
        user32.PostMessageW(hwnd, WM_CLOSE, 0, 0)


def bring_to_front(pids_of, timeout: float = 20) -> None:
    """Puts the browser window above all others, so that nothing covers it
    while it draws: a covered window gets less time to draw."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        wanted = set(pids_of())
        found: list[int] = []

        @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
        def each(hwnd, _):
            pid = wt.DWORD()
            user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
            rect = wt.RECT()
            user32.GetWindowRect(hwnd, ctypes.byref(rect))
            if pid.value in wanted and user32.IsWindowVisible(hwnd) and rect.right - rect.left > 400:
                found.append(hwnd)
            return True

        user32.EnumWindows(each, 0)
        if found:
            for hwnd in found:
                # An ALT press lets this process give the focus away.
                user32.keybd_event(0x12, 0, 0, 0)
                user32.keybd_event(0x12, 0, 2, 0)
                user32.SetWindowPos(hwnd, -1, 0, 0, 0, 0, 0x0001 | 0x0002)  # HWND_TOPMOST
                user32.SetWindowPos(hwnd, -2, 0, 0, 0, 0, 0x0001 | 0x0002)  # HWND_NOTOPMOST
                user32.SetForegroundWindow(hwnd)
            return
        time.sleep(0.1)


def end_all(pids_of, timeout: float = 15) -> None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if not [p for p in pids_of() if alive(p)]:
            return
        time.sleep(0.25)
    for pid in pids_of():
        subprocess.run(["taskkill", "/PID", str(pid), "/T", "/F"], capture_output=True)


def clear_strays(when: str) -> None:
    """Kills what an earlier measure left running: a stray browser keeps
    using CPU and memory and spoils every number taken after it."""
    left = pids_mentioning("nea-compare-")
    if not left:
        return
    log(f"{when}: {len(left)} processes left by a measure, ended")
    for pid in left:
        subprocess.run(["taskkill", "/PID", str(pid), "/T", "/F"], capture_output=True)
    time.sleep(1)


# --- Browsers --------------------------------------------------------------


class Chromium:
    def __init__(self, name: str, exe: str) -> None:
        self.name, self.exe = name, exe
        self.ws = None
        self.next_id = 0

    def prepare(self, root: Path) -> Path:
        profile = root / f"{self.name}-profile"
        profile.mkdir(parents=True)
        return profile

    def start(self, profile: Path, url: str, drive: bool = False) -> None:
        x, y, w, h = WINDOW
        args = [
            self.exe,
            f"--user-data-dir={profile}",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            f"--window-position={x},{y}",
            f"--window-size={w},{h}",
        ]
        if drive:
            args.append("--remote-debugging-port=0")
        self.profile = profile
        self.process = subprocess.Popen(args + [url])
        if drive:
            port_file = profile / "DevToolsActivePort"
            deadline = time.time() + 30
            while not port_file.exists() and time.time() < deadline:
                time.sleep(0.1)
            time.sleep(0.2)
            port, path = port_file.read_text().split("\n")[:2]
            self.ws = ws_connect(
                f"ws://127.0.0.1:{port}{path}", max_size=None, max_queue=None, open_timeout=10, ping_interval=None
            )

    def pids(self) -> list[int]:
        return pids_mentioning(str(self.profile))

    def call(self, method: str, params: dict | None = None, session: str | None = None) -> dict:
        self.next_id += 1
        message = {"id": self.next_id, "method": method, "params": params or {}}
        if session:
            message["sessionId"] = session
        self.ws.send(json.dumps(message))
        while True:
            answer = json.loads(self.ws.recv())
            if answer.get("id") == self.next_id:
                if "error" in answer:
                    raise RuntimeError(f"{method}: {answer['error']}")
                return answer.get("result", {})

    def load(self, url: str, timeout: float = 60) -> float | None:
        """Opens `url` in a new tab; ms from the request for the tab to the
        end of the load event of the page. As with Nea, the time to make the
        tab is in it."""
        started = time.time() * 1000
        target = self.call("Target.createTarget", {"url": url})["targetId"]
        session = self.call("Target.attachToTarget", {"targetId": target, "flatten": True})["sessionId"]
        probe = "location.protocol.startsWith('http') && document.readyState === 'complete' ? performance.timing.loadEventEnd : 0"
        deadline = time.time() + timeout
        try:
            while time.time() < deadline:
                try:
                    answer = self.call("Runtime.evaluate", {"expression": probe, "returnByValue": True}, session=session)
                except RuntimeError:
                    # Between two documents the page has no context to ask.
                    time.sleep(0.05)
                    continue
                end = answer.get("result", {}).get("value") or 0
                if end > 0:
                    return end - started
                time.sleep(0.05)
            return None
        finally:
            self.call("Target.detachFromTarget", {"sessionId": session})

    def stop(self) -> None:
        if self.ws:
            try:
                self.call("Browser.close")
            except Exception:  # noqa: BLE001 (it closes the socket as it goes)
                pass
            self.ws = None
        else:
            close_windows(self.pids())
        end_all(self.pids)


class Nea:
    name = "Nea"

    def __init__(self, exe: str) -> None:
        self.exe = str(Path(exe).resolve())
        self.pipe = None

    def prepare(self, root: Path) -> Path:
        data = root / "Nea-data"
        data.mkdir(parents=True)
        (data / "settings.json").write_text(json.dumps({"bench_enabled": True}))
        return data

    def start(self, data: Path, url: str, drive: bool = False) -> None:
        x, y, w, h = WINDOW
        session = {"tabs": [{"url": url, "title": "Start", "pinned": False}], "active": 0, "window": [x, y, x + w, y + h], "maximized": False}
        (data / "session.json").write_text(json.dumps(session))
        self.data = data
        self.pipe_name = "compare-" + uuid.uuid4().hex[:6]
        env = dict(os.environ, NEA_DATA_DIR=str(data), NEA_BENCH="1", NEA_BENCH_PIPE=self.pipe_name)
        self.process = subprocess.Popen([self.exe], env=env)
        self.next_id = 0

    def pids(self) -> list[int]:
        return [self.process.pid] + pids_mentioning(str(self.data))

    def call(self, cmd: str, **args: object) -> dict:
        if self.pipe is None:
            user = "".join(c if c.isalnum() or c in "_-" else "_" for c in os.environ.get("USERNAME", "user"))
            path = rf"\\.\pipe\nea-bench-{user}-{self.pipe_name}"
            deadline = time.time() + 20
            while True:
                try:
                    self.pipe = open(path, "r+b", buffering=0)  # noqa: SIM115 (kept open)
                    break
                except OSError:
                    if time.time() > deadline:
                        raise
                    time.sleep(0.2)
        self.next_id += 1
        self.pipe.write((json.dumps({"id": self.next_id, "cmd": cmd, **args}) + "\n").encode())
        line = b""
        while not line.endswith(b"\n"):
            chunk = self.pipe.read(1)
            if not chunk:
                raise RuntimeError("Nea closed the pipe")
            line += chunk
        answer = json.loads(line)
        if not answer.get("ok"):
            raise RuntimeError(f"Nea {cmd}: {answer.get('error')}")
        return answer.get("result") or {}

    def load(self, url: str, timeout: float = 60) -> float | None:
        started = time.perf_counter()
        tab = self.call("open", url=url)["tab"]
        try:
            self.call("wait", tab=tab, timeout_ms=int(timeout * 1000))
        except RuntimeError:
            return None
        return (time.perf_counter() - started) * 1000

    def stop(self) -> None:
        try:
            self.call("quit")
        except Exception:  # noqa: BLE001 (it closes the pipe as it goes)
            pass
        if self.pipe:
            self.pipe.close()
            self.pipe = None
        end_all(self.pids)


# --- Measures --------------------------------------------------------------


def measure_startup(browser, ctx, repeat: int) -> dict:
    base = browser.prepare(ctx.root / f"{browser.name}-startup")
    # One start that is not measured: the profile is made, and the files go
    # into the file cache.
    run = uuid.uuid4().hex
    browser.start(base, ctx.url(f"/?run={run}"))
    ctx.marks.wait(run, "fcp", 30)
    time.sleep(3)
    browser.stop()
    values = []
    for i in range(repeat):
        time.sleep(2)
        profile = ctx.root / f"{browser.name}-startup-{i}"
        shutil.copytree(base, profile)
        run = uuid.uuid4().hex
        started = time.time() * 1000
        browser.start(profile, ctx.url(f"/?run={run}"))
        fcp = ctx.marks.wait(run, "fcp", 30)
        bring_to_front(browser.pids, timeout=3)
        time.sleep(2)
        browser.stop()
        shutil.rmtree(profile, ignore_errors=True)
        if fcp is not None:
            values.append(fcp - started)
        log(f"  {browser.name} startup {i}: {'-' if fcp is None else round(fcp - started)} ms")
    return summary(values)


def measure_benchmark(name: str):
    folder, page, _, timeout = BENCHMARKS[name]

    def measure(browser, ctx, repeat: int) -> dict:
        if not (ASSETS / folder).is_dir():
            raise SystemExit(f"{ASSETS / folder} is missing: see docs/compare.md")
        values = []
        for i in range(repeat):
            profile = browser.prepare(ctx.root / f"{browser.name}-{name}-{i}")
            run = uuid.uuid4().hex
            browser.start(profile, ctx.url(f"/r/{run}/{folder}/{page}"))
            bring_to_front(browser.pids)
            score = ctx.marks.wait(run, "score", timeout)
            browser.stop()
            if score is not None:
                values.append(score)
            log(f"  {browser.name} {name} {i}: {score}")
        return summary(values, higher_is_better=True)

    return measure


def measure_sites_all(browsers, ctx, repeat: int, idle_seconds: int) -> tuple[dict, dict]:
    """Loads SITES in every browser, round by round; then measures the CPU
    of each browser at rest with the sites of the last round open."""
    times: dict[str, dict[str, list[float]]] = {b.name: {s: [] for s in SITES} for b in browsers}
    idle: dict[str, list[float]] = {b.name: [] for b in browsers}
    for round_number in range(repeat):
        for browser in browsers:
            profile = browser.prepare(ctx.root / f"{browser.name}-sites-{round_number}")
            browser.start(profile, ctx.url("/?run=sites"), drive=True)
            bring_to_front(browser.pids)
            if isinstance(browser, Nea):
                browser.call("ping")
            time.sleep(3)
            for site in SITES:
                ms = browser.load(site)
                if ms is not None:
                    times[browser.name][site].append(ms)
                log(f"  {browser.name} round {round_number} {site}: {'-' if ms is None else round(ms)} ms")
            if idle_seconds:
                time.sleep(30)
                pids = browser.pids()
                before, at = cpu_seconds(pids), time.perf_counter()
                time.sleep(idle_seconds)
                pids = [p for p in browser.pids() if p in set(pids)]
                used = cpu_seconds(pids) - before
                share = used / (time.perf_counter() - at) * 100
                idle[browser.name].append(share)
                log(f"  {browser.name} idle: {share:.2f} % of one core")
            browser.stop()
            clear_strays(f"after {browser.name}")
    sites = {}
    for name, by_site in times.items():
        medians = {s: statistics.median(v) for s, v in by_site.items() if v}
        sites[name] = {
            "per_site_ms": {s: round(v) for s, v in medians.items()},
            "median": round(statistics.median(medians.values())) if medians else None,
            "failed": [s for s, v in by_site.items() if not v],
        }
    idle_summary = {name: {**summary(values), "seconds": idle_seconds} for name, values in idle.items() if values}
    return sites, idle_summary


def summary(values: list[float], higher_is_better: bool = False) -> dict:
    return {
        "runs": [round(v, 1) for v in values],
        "median": round(statistics.median(values), 1) if values else None,
        "higher_is_better": higher_is_better,
    }


class Context:
    def __init__(self) -> None:
        self.marks = Marks()
        self.server, self.port = serve(self.marks)
        self.root = Path(tempfile.mkdtemp(prefix="nea-compare-"))

    def url(self, path: str) -> str:
        return f"http://127.0.0.1:{self.port}{path}"

    def close(self) -> None:
        self.server.shutdown()
        shutil.rmtree(self.root, ignore_errors=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("measures", nargs="+", choices=["all", "startup", "speedometer", "jetstream", "motionmark", "sites"])
    parser.add_argument("--nea", required=True, help="nea.exe to measure")
    parser.add_argument("--repeat", type=int, default=0, help="runs per browser (default: 7 startup, 1 benchmark, 3 sites)")
    parser.add_argument("--idle", type=int, default=120, help="seconds of the idle CPU measure (0: none)")
    parser.add_argument("--only", default="", help="comma list of browsers, e.g. Nea,Edge")
    parser.add_argument("--out", default="compare.json", help="results file; new results replace the old ones")
    args = parser.parse_args()

    browsers = [Nea(args.nea)] + [Chromium(n, p) for n, p in BROWSERS.items() if Path(p).exists()]
    if args.only:
        wanted = set(args.only.split(","))
        browsers = [b for b in browsers if b.name in wanted]
    measures = ["startup", "speedometer", "jetstream", "motionmark", "sites"] if "all" in args.measures else args.measures

    out_path = Path(args.out)
    results = json.loads(out_path.read_text()) if out_path.exists() else {}
    results.setdefault("machine", machine())
    ctx = Context()

    def save() -> None:
        out_path.write_text(json.dumps(results, indent=2))

    clear_strays("before")
    try:
        for measure in measures:
            log(f"{measure}:")
            if measure == "sites":
                sites, idle = measure_sites_all(browsers, ctx, args.repeat or 3, args.idle)
                results.setdefault("sites", {}).update(sites)
                if idle:
                    results.setdefault("idle", {}).update(idle)
            else:
                fn = measure_startup if measure == "startup" else measure_benchmark(measure)
                default = 7 if measure == "startup" else 1
                for browser in browsers:
                    results.setdefault(measure, {})[browser.name] = fn(browser, ctx, args.repeat or default)
                    log(f"{browser.name} {measure}: {results[measure][browser.name]['median']}")
                    save()
            save()
            clear_strays(f"after {measure}")
    finally:
        ctx.close()
        clear_strays("at the end")


def machine() -> dict:
    script = (
        "$c=Get-CimInstance Win32_Processor|Select-Object -First 1;"
        "$m=(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory;"
        "$o=Get-CimInstance Win32_OperatingSystem;"
        "\"$($c.Name.Trim())|$([math]::Round($m/1GB))|$($o.Caption) $($o.BuildNumber)\""
    )
    cpu, ram, system = subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True).stdout.strip().split("|")
    versions = {name: file_version(exe) for name, exe in BROWSERS.items() if Path(exe).exists()}
    return {"cpu": cpu, "ram_gb": int(ram), "system": system, "versions": versions, "date": time.strftime("%Y-%m-%d")}


def file_version(exe: str) -> str:
    script = f"(Get-Item '{exe}').VersionInfo.ProductVersion"
    return subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True).stdout.strip()


if __name__ == "__main__":
    main()
