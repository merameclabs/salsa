"""Does a repeat of S9 reproduce the record?

    python3 -I checks/49-gpu-encode-broker/s9-compare.py docs/reports/s9.json CHECK.json [CHECK.json ...]

Each CHECK is the output of the lab's S9 run (its `s9.sh`) from another run, on a fresh instance or the same
one. For each, it prints one line a criterion (`ok` or `FAIL`) and exits 1 if any failed:

- the same default preset, and its text legibility at least 42 dB (T8);
- T2v: the default preset's and software's `t2v_added_ms_p50` each within its target (+ 8 ms,
  + 20 ms), and the broker's **gain over software** (software's T2v minus the default preset's,
  the columns interleaved on one host) within GAIN_MS of the record's. Not the absolute T2v: a
  run's rects and V p50s each sit in one of a few clusters about 6 ms apart, set per session, and
  their mix differs by instance, so the absolute mean of 21 runs moved 3.7 ms between two
  instances at one commit while every column moved alike: the gain stayed 2.3 ms. GAIN_MS is
  3 ms: a gain's standard error from its runs is 0.8-1.0 ms, so two gains' difference has one of
  1.1-1.4 ms, and 3 ms is over two of them;
- each capacity of the default preset within 20% of the record's, or a single search step (10
  motion or 20 office streams) off it where the check's or the record's `capacity_runs` hold both
  values: that step is the boundary, where one search keeps up and the next doesn't at one commit;
- software's `office_cpu_pct` at most 15% (its target), and within 30% of the median of the
  record's and its committed repeats' (docs/reports/s9-repeats/, beside the record). Not of the
  record's alone: the encoder's CPU a stream is steady on one instance and differs by a third
  between instances of one type (five runs each on two g6.xlarges: 6.3-7.0% and 8.3-8.6%, the
  same CPU model), so one instance's value is a poor centre;
- `meets` the record's, and `salsa gpu check`'s colour and layers the record's.

`record.py`, beside this file (the `s9.record` gate line), runs it on the
repeats committed in docs/reports/s9-repeats/, so a record that its repeats don't reproduce fails.
"""

import json
import math
import pathlib
import sys

GAIN_MS = 3.0
STEP = {"motion_1080p30": 10, "office_15fps": 20}
T2V_TARGET = {"broker": 8.0, "software": 20.0}
CPU_TARGET = 15.0


def median(values):
    v = sorted(values)
    return (v[(len(v) - 1) // 2] + v[len(v) // 2]) / 2


def sd(runs):
    m = sum(runs) / len(runs)
    return math.sqrt(sum((r - m) ** 2 for r in runs) / (len(runs) - 1))


def gain(rec, preset):
    """The default preset's T2v gain over software, and its standard error from the runs."""
    sw, p = rec["software"], rec["presets"][preset]
    se = math.hypot(sd(sw["t2v_added_ms_runs"]) / math.sqrt(len(sw["t2v_added_ms_runs"])),
                    sd(p["t2v_added_ms_runs"]) / math.sqrt(len(p["t2v_added_ms_runs"])))
    return sw["t2v_added_ms_p50"] - p["t2v_added_ms_p50"], se


def compare(rec, chk, repeats):
    """[(ok, text)] for one check against the record and its committed repeats."""
    out = []
    d = rec["default_preset"]
    out.append((chk.get("default_preset") == d,
                f"default preset {chk.get('default_preset')} (record {d})"))
    p, rp = chk["presets"][d], rec["presets"][d]
    out.append((p["text_psnr_min_db"] >= 42, f"{d} text legibility {p['text_psnr_min_db']} dB >= 42"))
    for name, col, target in (
        (d, p, T2V_TARGET["broker"]),
        ("software", chk["software"], T2V_TARGET["software"]),
    ):
        out.append((col["t2v_added_ms_p50"] <= target,
                    f"{name} T2v + {col['t2v_added_ms_p50']} ms <= + {target:g} ms"))
    g, se = gain(chk, d)
    rg, rse = gain(rec, d)
    out.append((abs(g - rg) <= GAIN_MS,
                f"{d}'s T2v gain over software {g:.1f} ms (se {se:.2f}) within {GAIN_MS:g} ms of the "
                f"record's {rg:.1f} ms (se {rse:.2f}); absolute T2v {p['t2v_added_ms_p50']} and "
                f"{chk['software']['t2v_added_ms_p50']} (record {rp['t2v_added_ms_p50']} and "
                f"{rec['software']['t2v_added_ms_p50']})"))
    for k, step in STEP.items():
        got, want = p["capacity"][k], rp["capacity"][k]
        ok = abs(got - want) <= 0.2 * want
        why = "within 20%"
        if not ok and abs(got - want) == step:
            held = [r for r in (p["capacity_runs"][k], rp["capacity_runs"][k])
                    if got in r and want in r]
            ok, why = bool(held), "one step off, both in a search's results" if held else "one step off"
        out.append((ok, f"{d} capacity {k} {got} {p['capacity_runs'][k]} against the record's "
                        f"{want} {rp['capacity_runs'][k]}: {why}"))
    cpu = chk["software"]["office_cpu_pct"]
    pool = [rec["software"]["office_cpu_pct"]] + [r["software"]["office_cpu_pct"] for r in repeats]
    centre = median(pool)
    out.append((cpu <= CPU_TARGET and abs(cpu - centre) <= 0.3 * centre,
                f"software office CPU {cpu}% at most {CPU_TARGET:g}% and within 30% of {centre:.2f}%, "
                f"the median of the record's and its repeats' {pool}"))
    out.append((chk.get("meets") == rec["meets"], f"meets {chk.get('meets')} (record {rec['meets']})"))
    c, rc = chk["check"], rec["check"]
    out.append((c.get("color") == rc["color"] and c.get("layers") == rc["layers"],
                f"gpu check colour {c.get('color')} and layers {c.get('layers')} (record {rc['color']}, {rc['layers']})"))
    return out


def main(argv):
    if len(argv) < 3:
        sys.exit("usage: s9-compare.py RECORD CHECK [CHECK ...]")
    with open(argv[1]) as f:
        rec = json.load(f)
    repeats = [json.loads(p.read_text())
               for p in sorted((pathlib.Path(argv[1]).parent / "s9-repeats").glob("*.json"))]
    failed = False
    for path in argv[2:]:
        with open(path) as f:
            chk = json.load(f)
        print(f"{path} (sha {str(chk.get('sha'))[:12]}, {chk.get('date')}):")
        for ok, text in compare(rec, chk, repeats):
            print(f"  {'ok' if ok else 'FAIL'}: {text}")
            failed |= not ok
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
