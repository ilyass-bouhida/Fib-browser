"""Draws the results of compare.py as two HTML tables (inline CSS, no script).

  nea-vs-best.html   One row per measure: the value of Nea, how far it is
                     from the best of the other browsers, and which one that
                     is. Green when Nea wins, red when it loses, amber for a
                     tie; the stronger the colour, the larger the margin
                     (full colour at 60 %).
  side-by-side.html  One column per browser. Only the best value of each row
                     is green, stronger the further it is ahead of the second.

The memory and size rows come from the performance table of README.md, which
measure.ps1 makes; the other rows come from the results file.

Usage:
  python tools/compare_table.py target/compare/results.json --dir target/compare
"""

from __future__ import annotations

import argparse
import json
import math
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ORDER = ["Nea", "Edge", "Chrome", "Brave"]

# (key in the results, title, unit, digits, higher is better, tie margin)
MEASURES = [
    ("startup", "Start to first paint", "ms", 0, False, 0.05),
    ("idle", "CPU at rest, 10 sites open", "% of one core", 1, False, 0.10),
    ("speedometer", "Speedometer 3.1", "score", 1, True, 0.03),
    ("jetstream", "JetStream 2.2", "score", 1, True, 0.03),
    ("motionmark", "MotionMark 1.3.2", "score", 0, True, 0.05),
]

# Rows of the README table that this script repeats: (row title, our title).
README_ROWS = [
    ("One blank tab", "Memory, one blank tab"),
    ("20 heavy sites, open", "Memory, 20 heavy sites"),
    ("20 heavy sites, 5 min with no input", "Memory, 20 heavy sites after 5 min"),
    ("20 light pages, open", "Memory, 20 light pages"),
    ("20 light pages, 5 min with no input", "Memory, 20 light pages after 5 min"),
    ("Memory taken from the system", "Memory taken from the system, 20 heavy sites after 5 min"),
    ("Installed size", "Installed size"),
]


def readme_rows() -> list[dict]:
    rows = []
    lines = (ROOT / "README.md").read_text(encoding="utf-8").splitlines()
    for title, ours in README_ROWS:
        line = next((x for x in lines if x.startswith(f"| {title} |")), None)
        if not line:
            continue
        cells = [c.strip() for c in line.strip("|").split("|")][1:]
        values = {}
        for name, cell in zip(ORDER, cells):
            number = re.match(r"([\d.]+)", cell)
            if number:
                values[name] = float(number.group(1))
        group = "Size" if "size" in ours else "Memory (RAM)"
        rows.append({"title": ours, "unit": "MB", "digits": 0 if "size" not in ours else 1, "higher": False, "tie": 0.05, "values": values, "group": group})
    return rows


# The sites of compare.py in two groups: pages with little besides their
# text, and pages full of ads and video. One median of all ten hid that a
# blocker wins on the second group and the time to make a tab loses on the
# first.
SITE_GROUPS = [
    ("Load of 5 light sites", ["wikipedia.org", "stackoverflow.com", "github.com", "amazon.com", "reddit.com"]),
    ("Load of 5 sites with ads and video", ["bbc.com", "cnn.com", "youtube.com", "theverge.com", "espn.com"]),
]


def site_rows(results: dict) -> list[dict]:
    rows = []
    by_browser = results.get("sites", {})
    for title, hosts in SITE_GROUPS:
        values = {}
        for name in ORDER:
            times = by_browser.get(name, {}).get("per_site_ms", {})
            picked = [ms for url, ms in times.items() if any(h in url for h in hosts)]
            if len(picked) == len(hosts):
                values[name] = math.exp(sum(math.log(ms) for ms in picked) / len(picked))
        if values:
            rows.append({"title": title, "unit": "ms, geometric mean", "digits": 0, "higher": False, "tie": 0.05, "values": values, "group": "Speed"})
    return rows


def result_rows(results: dict) -> list[dict]:
    rows = []
    for key, title, unit, digits, higher, tie in MEASURES:
        by_browser = results.get(key, {})
        values = {name: by_browser[name]["median"] for name in ORDER if by_browser.get(name, {}).get("median") is not None}
        if values:
            group = {"startup": "Speed", "idle": "Processor"}.get(key, "Benchmarks")
            rows.append({"title": title, "unit": unit, "digits": digits, "higher": higher, "tie": tie, "values": values, "group": group})
    # Start first, then the loads, then the rest.
    return rows[:1] + site_rows(results) + rows[1:]


def memory_rows(results: dict) -> list[dict]:
    """The README rows, with Nea's figures replaced by newer ones of the
    results file ("memory": {our row title: MB}) when it has them."""
    rows = readme_rows()
    newer = results.get("memory", {}).get("Nea", {})
    for row in rows:
        if row["title"] in newer:
            row["values"]["Nea"] = newer[row["title"]]
    return rows


def mix(a: int, b: int, t: float) -> int:
    return round(a + (b - a) * t)


def shade(margin: float, light: tuple, strong: tuple) -> str:
    t = max(0.0, min(1.0, margin / 0.6))
    color = ",".join(str(mix(a, b, t)) for a, b in zip(light, strong))
    return f"background:rgb({color})" + (";color:#fff" if t > 0.45 else "")


def green(margin: float) -> str:
    return shade(margin, (220, 252, 231), (21, 128, 61))


def red(margin: float) -> str:
    return shade(margin, (254, 226, 226), (185, 28, 28))


TIE = "background:rgb(254,243,199)"
CSS = (
    'body{font:13px/1.35 -apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;color:#1f2328;margin:0;padding:8px}'
    "h3{font-size:15px;margin:18px 0 4px}p.s{color:#6b7280;margin:6px 0 8px;font-size:12px}"
    "table{border-collapse:collapse;margin-bottom:6px}td,th{border:1px solid #e5e7eb;padding:4px 8px;white-space:nowrap;text-align:right}"
    "html,body{background:#fff;color-scheme:light}th.grp{background:#eef0f3;text-align:left;font-size:14px;padding:6px 8px}"
    "th{background:#f6f7f9;font-weight:600}td:first-child,th:first-child{text-align:left}th.nea{font-weight:800}"
    ".g{color:#9ca3af}td[style*='#fff'] .g{color:#f1f5f9}"
    ".lg{display:flex;align-items:center;gap:8px;font-size:12px;color:#4b5563;margin:4px 0 10px}"
    ".bar{width:180px;height:12px;border-radius:3px;background:linear-gradient(90deg,rgb(220,252,231),rgb(21,128,61))}"
)


def fmt(value: float, digits: int) -> str:
    return f"{value:,.{digits}f}".replace(",", " ")


def vs_best(rows: list[dict]) -> str:
    legend = (
        '<div class="lg">Nea loses by a lot <span class="bar" style="background:linear-gradient(90deg,rgb(185,28,28),rgb(254,226,226))"></span>'
        ' <span style="display:inline-block;width:28px;height:12px;border-radius:3px;background:rgb(254,243,199)"></span> tie'
        ' <span class="bar"></span> Nea wins by a lot (60 % or more at the ends)</div>'
    )
    body = ""
    group = None
    for row in rows:
        values = row["values"]
        if "Nea" not in values or len(values) < 2:
            continue
        if row["group"] != group:
            group = row["group"]
            body += f"<tr><th colspan=2 class='grp'>{group}</th></tr>"
        rivals = {k: v for k, v in values.items() if k != "Nea"}
        best_name = max(rivals, key=rivals.get) if row["higher"] else min(rivals, key=rivals.get)
        nea, best = values["Nea"], rivals[best_name]
        # Positive: Nea is better. Measured against the better of the two.
        gain = (nea - best) / nea if row["higher"] else (best - nea) / best
        loss = (best - nea) / best if row["higher"] else (nea - best) / nea
        pct = (nea - best) / best * 100
        text = f"<b>{fmt(nea, row['digits'])}</b> {'+' if pct > 0 else '−'}{abs(round(pct))} % <span class='g'>vs {best_name} {fmt(best, row['digits'])}</span>"
        if abs(pct) / 100 <= row["tie"]:
            cell = f"<td style='{TIE}'>{text} <span class='g'>tie</span></td>"
        elif gain > 0:
            cell = f"<td style='{green(gain)}'>{text}</td>"
        else:
            cell = f"<td style='{red(loss)}'>{text}</td>"
        body += f"<tr><td>{row['title']} <span class='g'>({row['unit']}, {'higher' if row['higher'] else 'lower'} is better)</span></td>{cell}</tr>"
    return f"<h3>Nea against the best of Edge, Chrome and Brave</h3>{legend}<table><tr><th>measure</th><th class='nea'>Nea</th></tr>{body}</table>"


def side_by_side(rows: list[dict]) -> str:
    legend = '<div class="lg">wins by a little <span class="bar"></span> wins by a lot (60 % or more) · no colour: does not win</div>'
    head = "".join(f"<th{' class=nea' if n == 'Nea' else ''}>{n}</th>" for n in ORDER)
    body = ""
    group = None
    for row in rows:
        values = row["values"]
        if row["group"] != group:
            group = row["group"]
            body += f"<tr><th colspan={len(ORDER) + 1} class='grp'>{group}</th></tr>"
        shown = {k: fmt(v, row["digits"]) for k, v in values.items()}
        best = max(values.values()) if row["higher"] else min(values.values())
        winners = {k for k in values if shown[k] == fmt(best, row["digits"])}
        rest = [v for k, v in values.items() if k not in winners]
        second = (max(rest) if row["higher"] else min(rest)) if rest else None
        margin = 0 if second is None else ((best - second) / best if row["higher"] else (second - best) / second)
        cells = ""
        for name in ORDER:
            if name not in values:
                cells += "<td class='g'>—</td>"
            elif name in winners and second is not None:
                cells += f"<td style='{green(margin)}'><b>{shown[name]}</b></td>"
            else:
                cells += f"<td>{shown[name]}</td>"
        body += f"<tr><td>{row['title']} <span class='g'>({row['unit']}, {'higher' if row['higher'] else 'lower'} is better)</span></td>{cells}</tr>"
    return f"<h3>Side by side</h3>{legend}<table><tr><th>measure</th>{head}</tr>{body}</table>"


def footer(results: dict) -> str:
    m = results.get("machine", {})
    versions = ", ".join(f"{k} {v}" for k, v in m.get("versions", {}).items())
    return (
        f"<p class='s'>{m.get('date', '')} · {m.get('cpu', '')}, {m.get('ram_gb', '')} GB, {m.get('system', '')} · {versions}. "
        "Each browser in its default configuration, with a new profile and the same window. Memory and installed size: "
        "README.md (tools/measure.ps1, 2026-12-08)"
        + (f"; Nea's 20 heavy sites: {results['memory']['note']}" if results.get("memory", {}).get("note") else "")
        + "; the rest: tools/compare.py. Tie: within 3–10 % by measure.</p>"
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("results")
    parser.add_argument("--dir", default="target/compare")
    args = parser.parse_args()
    results = json.loads(Path(args.results).read_text())
    memory = memory_rows(results)
    # Memory first: it is where the browsers differ the most.
    rows = [r for r in memory if r["group"] != "Size"] + result_rows(results) + [r for r in memory if r["group"] == "Size"]
    out = Path(args.dir)
    out.mkdir(parents=True, exist_ok=True)
    page = "<!doctype html><html><head><meta charset='utf-8'><style>{}</style></head><body>{}{}</body></html>"
    (out / "nea-vs-best.html").write_text(page.format(CSS, vs_best(rows), footer(results)), encoding="utf-8")
    (out / "side-by-side.html").write_text(page.format(CSS, side_by_side(rows), footer(results)), encoding="utf-8")
    print(out / "nea-vs-best.html")
    print(out / "side-by-side.html")


if __name__ == "__main__":
    main()
