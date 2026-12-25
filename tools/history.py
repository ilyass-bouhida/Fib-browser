"""Measures many versions of Nea with the same tests, to see how each
measure moved from release to release.

Each version is a nea.exe in its own folder of --dir (target/history/<tag>/,
as target/history/build.sh leaves them). For each one the script runs:

  tools/compare.py all --only Nea   start, sites, CPU at rest, Speedometer,
                                    JetStream and MotionMark
  tools/system-memory.ps1           memory of 20 heavy sites, open and after
                                    5 minutes, with the filter lists of
                                    --lists (the same files for every version)

It does not go through the versions in order: it takes the first and the
last, then the one in the middle, then the middles of each half, and so on.
Stopped at any point, the versions measured are spread over the whole
history. A version already measured is skipped, so a second run goes on
where the first one stopped.

The results go to --dir/results/<tag>.json. Before each version the script
notes how busy the computer was (the load of the processor over 10 s): a
busy computer makes every measure slower, and tools/history_table.py marks
those versions.

Keep the computer free while it runs, as for tools/compare.py.

Usage:
  python tools/history.py --dir target/history --lists target/compare/shield-cache
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def version_key(tag: str) -> tuple:
    return tuple(int(n) for n in re.findall(r"\d+", tag))


def spread(items: list[str]) -> list[str]:
    """The first, the last, then the middles of ever smaller halves."""
    if len(items) <= 2:
        return list(items)
    order = [items[0], items[-1]]
    spans = [(0, len(items) - 1)]
    while spans:
        next_spans = []
        for lo, hi in spans:
            if hi - lo < 2:
                continue
            mid = (lo + hi) // 2
            order.append(items[mid])
            next_spans += [(lo, mid), (mid, hi)]
        spans = next_spans
    return order


def load_percent(seconds: int = 10) -> float:
    script = (
        f"$s=@();1..{seconds}|%{{$s+=(Get-CimInstance Win32_Processor|Measure-Object LoadPercentage -Average).Average;Start-Sleep 1}};"
        "($s|Measure-Object -Average).Average"
    )
    out = subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True).stdout.strip()
    try:
        return round(float(out.replace(",", ".")), 1)
    except ValueError:
        return -1.0


def memory(exe: Path, lists: Path, bench: Path) -> dict:
    """The phases of tools/system-memory.ps1 that matter here, in MB."""
    script = ROOT / "tools" / "system-memory.ps1"
    command = [
        "powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(script),
        "-Exe", str(exe), "-BenchExe", str(bench), "-ShieldCache", str(lists),
    ]
    out = subprocess.run(command, capture_output=True, text=True).stdout
    phases = {}
    for line in out.splitlines():
        if line.startswith("{"):
            row = json.loads(line)
            if row.get("browser") == "Nea":
                phases[row["phase"]] = {"own": row["pws_mb"], "commit": row["commit_mb"]}
    return phases


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--dir", default="target/history")
    parser.add_argument("--lists", required=True, help="a folder with the filter lists (refer to tools/system-memory.ps1)")
    parser.add_argument("--bench", default="target/release/examples/bench.exe", help="the bench client of tools/system-memory.ps1")
    parser.add_argument("--only", default="", help="comma list of tags to measure, in this order")
    args = parser.parse_args()

    root = Path(args.dir).resolve()
    results = root / "results"
    results.mkdir(parents=True, exist_ok=True)
    tags = sorted((p.parent.name for p in root.glob("*/nea.exe")), key=version_key)
    order = args.only.split(",") if args.only else spread(tags)
    for tag in order:
        out = results / f"{tag}.json"
        if out.exists():
            continue
        exe = root / tag / "nea.exe"
        started = time.time()
        load = load_percent()
        print(f"=== {tag} (load {load} %) {time.strftime('%H:%M:%S')}", flush=True)
        partial = results / f"{tag}.partial.json"
        partial.unlink(missing_ok=True)
        compare = [sys.executable, str(ROOT / "tools" / "compare.py"), "all", "--only", "Nea", "--nea", str(exe), "--out", str(partial)]
        if subprocess.run(compare).returncode != 0 or not partial.exists():
            print(f"{tag}: compare.py failed", flush=True)
            continue
        result = json.loads(partial.read_text())
        result["memory"] = memory(exe, Path(args.lists).resolve(), Path(args.bench).resolve())
        result["load_before"] = load
        result["load_after"] = load_percent()
        result["minutes"] = round((time.time() - started) / 60, 1)
        out.write_text(json.dumps(result, indent=2))
        partial.unlink(missing_ok=True)
        print(f"{tag}: done in {result['minutes']} min", flush=True)


if __name__ == "__main__":
    main()
