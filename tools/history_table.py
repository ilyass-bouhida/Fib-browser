"""Draws the results of tools/history.py as one HTML page: a line per
measure across the versions, and a table with one row per version.

In the table each column is coloured against itself: green for the best
version of that measure, red for the worst, white in the middle. A version
measured while the computer was busy (load above 25 % before or after) is
marked: its times are slower for reasons that are not Nea's.

Usage:
  python tools/history_table.py --dir target/history
"""

from __future__ import annotations

import argparse
import json
import math
from pathlib import Path

from compare_table import SITE_GROUPS
from history import version_key

BUSY = 25.0

# (title, unit, digits, higher is better, how to read it from a result)
MEASURES = [
    ("Memory, 20 heavy sites after 5 min", "MB", 0, False, lambda r: r.get("memory", {}).get("idle-300s", {}).get("own")),
    ("Memory, 20 heavy sites open", "MB", 0, False, lambda r: r.get("memory", {}).get("open", {}).get("own")),
    ("Start to first paint", "ms", 0, False, lambda r: r.get("startup", {}).get("Nea", {}).get("median")),
    ("Load of 5 light sites", "ms", 0, False, lambda r: sites(r, SITE_GROUPS[0][1])),
    ("Load of 5 sites with ads and video", "ms", 0, False, lambda r: sites(r, SITE_GROUPS[1][1])),
    ("CPU at rest, 10 sites open", "% of one core", 1, False, lambda r: r.get("idle", {}).get("Nea", {}).get("median")),
    ("Speedometer 3.1", "score", 1, True, lambda r: r.get("speedometer", {}).get("Nea", {}).get("median")),
    ("JetStream 2.2", "score", 1, True, lambda r: r.get("jetstream", {}).get("Nea", {}).get("median")),
    ("MotionMark 1.3.2", "score", 0, True, lambda r: r.get("motionmark", {}).get("Nea", {}).get("median")),
]

CSS = (
    "html,body{background:#fff;color:#1f2328;color-scheme:light}"
    "body{font:13px/1.35 -apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;margin:0;padding:12px}"
    "h3{font-size:15px;margin:18px 0 6px}p.s{color:#6b7280;font-size:12px;margin:6px 0}"
    "table{border-collapse:collapse}td,th{border:1px solid #e5e7eb;padding:3px 7px;white-space:nowrap;text-align:right}"
    "th{background:#f6f7f9;font-weight:600;vertical-align:bottom;white-space:normal;max-width:110px}"
    "td:first-child{text-align:left}.busy{color:#b45309}"
    ".charts{display:grid;grid-template-columns:repeat(auto-fill,minmax(300px,1fr));gap:10px;margin-bottom:8px}"
    ".chart{border:1px solid #e5e7eb;border-radius:8px;padding:8px}.chart b{font-weight:600}.chart span{color:#6b7280;font-size:12px}"
)


def sites(result: dict, hosts: list[str]) -> float | None:
    times = result.get("sites", {}).get("Nea", {}).get("per_site_ms", {})
    picked = [ms for url, ms in times.items() if any(h in url for h in hosts)]
    if len(picked) != len(hosts):
        return None
    return math.exp(sum(math.log(ms) for ms in picked) / len(picked))


def fmt(value: float | None, digits: int) -> str:
    return "—" if value is None else f"{value:,.{digits}f}".replace(",", " ")


def colour(t: float) -> str:
    """t from 0 (worst) to 1 (best): red, white, green."""
    if t >= 0.5:
        k = (t - 0.5) * 2
        rgb = (round(255 + (187 - 255) * k), round(255 + (247 - 255) * k), round(255 + (208 - 255) * k))
    else:
        k = (0.5 - t) * 2
        rgb = (round(255 + (254 - 255) * k), round(255 + (202 - 255) * k), round(255 + (202 - 255) * k))
    return f"background:rgb{rgb}"


def chart(title: str, unit: str, higher: bool, points: list[tuple[str, float]]) -> str:
    width, height, pad = 280, 90, 4
    if len(points) < 2:
        return ""
    values = [v for _, v in points]
    lo, hi = min(values), max(values)
    span = (hi - lo) or 1
    xs = [pad + i * (width - 2 * pad) / (len(points) - 1) for i in range(len(points))]
    ys = [height - pad - (v - lo) / span * (height - 2 * pad) for v in values]
    line = " ".join(f"{x:.1f},{y:.1f}" for x, y in zip(xs, ys))
    dots = "".join(f"<circle cx='{x:.1f}' cy='{y:.1f}' r='2.2' fill='#2563eb'><title>{t}: {v:g}</title></circle>" for (t, v), x, y in zip(points, xs, ys))
    better = "higher" if higher else "lower"
    return (
        f"<div class='chart'><b>{title}</b> <span>{unit}, {better} is better · {points[0][0]} → {points[-1][0]}</span>"
        f"<svg width='{width}' height='{height}'><polyline points='{line}' fill='none' stroke='#2563eb' stroke-width='1.5'/>{dots}</svg>"
        f"<span>{fmt(lo, 1)} – {fmt(hi, 1)}</span></div>"
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--dir", default="target/history")
    args = parser.parse_args()
    root = Path(args.dir)
    runs = {p.stem: json.loads(p.read_text()) for p in (root / "results").glob("*.json") if not p.stem.endswith(".partial")}
    tags = sorted(runs, key=version_key)

    charts = ""
    columns = []
    for title, unit, digits, higher, read in MEASURES:
        values = {t: read(runs[t]) for t in tags}
        present = {t: v for t, v in values.items() if v is not None}
        charts += chart(title, unit, higher, [(t, v) for t, v in present.items()])
        columns.append((title, unit, digits, higher, values, present))

    head = "<tr><th>version</th>" + "".join(f"<th>{c[0]}<br><span style='font-weight:400;color:#6b7280'>{c[1]}</span></th>" for c in columns) + "<th>load</th></tr>"
    body = ""
    for tag in tags:
        run = runs[tag]
        load = max(run.get("load_before", 0), run.get("load_after", 0))
        busy = load > BUSY
        cells = ""
        for _, _, digits, higher, values, present in columns:
            value = values[tag]
            if value is None or len(present) < 2:
                cells += f"<td>{fmt(value, digits)}</td>"
                continue
            lo, hi = min(present.values()), max(present.values())
            t = 0.5 if hi == lo else (value - lo) / (hi - lo)
            cells += f"<td style='{colour(t if higher else 1 - t)}'>{fmt(value, digits)}</td>"
        mark = " class='busy'" if busy else ""
        body += f"<tr><td{mark}>{tag}</td>{cells}<td{mark}>{load:.0f} %</td></tr>"

    machine = next(iter(runs.values()), {}).get("machine", {})
    footer = (
        f"<p class='s'>{len(tags)} versions · {machine.get('cpu', '')}, {machine.get('ram_gb', '')} GB, {machine.get('system', '')}. "
        "Each column is coloured against itself: green the best version, red the worst. "
        f"Load: how busy the processor was before and after the version's measures; above {BUSY:.0f} % (in orange) its times are slower for reasons that are not Nea's. "
        "Memory: tools/system-memory.ps1, the same filter lists for every version; the rest: tools/compare.py.</p>"
    )
    page = (
        f"<!doctype html><html><head><meta charset='utf-8'><style>{CSS}</style></head><body>"
        f"<h3>Nea, version by version</h3><div class='charts'>{charts}</div><table>{head}{body}</table>{footer}</body></html>"
    )
    out = root / "history.html"
    out.write_text(page, encoding="utf-8")
    print(out)


if __name__ == "__main__":
    main()
