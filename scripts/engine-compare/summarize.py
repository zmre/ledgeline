"""Summarize bench.sh results into markdown tables (best-of time, peak RSS)."""
import json
import re
import sys
from pathlib import Path

OUT = Path(sys.argv[1] if len(sys.argv) > 1 else "/tmp/hledger-bench/results")
SIZES = ["1k", "10k", "100k", "1M"]
SETS = {"hl": "hledger generatejournal corpus (1k accounts, short names)", "ll": "Ledgeline corpus.rs v1"}
REPORTS = ["balance", "print", "register", "stats"]
ROWS = [
    ("ledgeline", "Ledgeline (cold)"),
    ("ledgeline_warm", "Ledgeline (warm, report only)"),
    ("hledger", "hledger 2.0"),
    ("hledger_warm", "hledger 2.0 (run, report only)"),
    ("rledger", "rustledger 0.25.0"),
    ("rledger_cached", "rustledger 0.25.0 (cached)"),
]


def best(name):
    p = OUT / f"{name}.json"
    if not p.exists():
        return None, None
    r = json.loads(p.read_text())["results"][0]
    if any(m.get("exit_code", 0) != 0 for m in r.get("measurements", [])):
        return "fail", None
    wall = r["summary"]["time_wall_clock"]
    return wall["min"], wall["median"]


def rss(name):
    p = OUT / f"{name}.rss"
    try:
        return int(p.read_text().split()[0])
    except (FileNotFoundError, IndexError, ValueError):
        return None


def warm_ll(name):
    p = OUT / f"{name}.txt"
    if not p.exists():
        return None
    m = re.search(r"min ([0-9.]+) ms", p.read_text())
    return float(m.group(1)) / 1000 if m else None


def fmt_t(t):
    if t is None:
        return "—"
    if t == "fail":
        return "failed/killed"
    if t < 1:
        return f"{t * 1000:.1f}ms" if t < 0.01 else f"{t * 1000:.0f}ms"
    return f"{t:.2f}s" if t < 10 else f"{t:.1f}s"


def fmt_m(b):
    if b is None:
        return ""
    mb = b / 1e6
    return f", {mb / 1000:.1f} GB" if mb >= 1000 else f", {mb:.0f} MB"


def cell(set_, size, report, key):
    base = f"{set_}-{size}-{report}"
    if key == "ledgeline_warm":
        return fmt_t(warm_ll(f"{base}-ledgeline_warm"))
    if key == "hledger_warm":
        t1, _ = best(f"{base}-hledger_run1")
        t2, _ = best(f"{base}-hledger_run2")
        if not isinstance(t1, float) or not isinstance(t2, float):
            return fmt_t(None if t1 is None else "fail")
        return fmt_t(max(t2 - t1, 0.0))
    t, _ = best(f"{base}-{key}")
    return fmt_t(t) + ("" if t in (None, "fail") else fmt_m(rss(f"{base}-{key}")))


for set_, title in SETS.items():
    sizes = [s for s in SIZES if any(OUT.glob(f"{set_}-{s}-*"))]
    if not sizes:
        continue
    print(f"\n## {title}\n")
    for report in REPORTS:
        rows = [(label, [cell(set_, s, report, key) for s in sizes]) for key, label in ROWS]
        rows = [r for r in rows if any(c != "—" for c in r[1])]
        if not rows:
            continue
        header = ["App"] + sizes
        widths = [max(len(header[i]), *(len(([lab] + cs)[i]) for lab, cs in rows)) for i in range(len(header))]
        line = lambda cols: "| " + " | ".join(c.ljust(w) for c, w in zip(cols, widths)) + " |"
        print(f"### {report}\n")
        print(line(header))
        print("| " + " | ".join("-" * w for w in widths) + " |")
        for lab, cs in rows:
            print(line([lab] + cs))
        print()
