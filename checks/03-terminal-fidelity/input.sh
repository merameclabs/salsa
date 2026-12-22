#!/usr/bin/env bash
# Gate 03 (black box): input reaches a program byte-exact. For each case, a program in the
# session sets terminal modes, puts the tty in raw mode, and records what it reads for 2 s while
# the probe sends Mouse, Focus, Key and Paste messages. The bytes must equal the encodings
# libghostty-vt's own encoders give for the engine's state. The Modes messages the client
# receives must follow the program.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap cleanup EXIT

out="$GATE_TMP/input"
mkdir -p "$out"
start_env

python3 - "$out" <<'PY'
import json
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
# Cell (col 10, row 5), 0-based, with 9 x 18 px cells, is pixel (94, 99).
P = (94, 99)


def mouse(action, button, x=P[0], y=P[1], mods=0):
    return {"mouse": {"action": action, "button": button, "mods": mods, "x": x, "y": y}}


def key(k, code, mods=0, action="press", text=None):
    step = {"key": k, "code": code, "mods": mods, "action": action}
    if text is not None:
        step["text"] = text
    return {"key": step}


PASTE = "a\x1b[201~b\x03c\td\r\ne\x7ff\u0085g"
E = "\x1b"
# (name, modes the program sets, modes it resets afterwards, events, expected bytes)
CASES = [
    ("x10", r"\e[?1000h", r"\e[?1000l",
     [mouse("press", "left"), mouse("release", "left")], E + "[M +&" + E + "[M#+&"),
    ("sgr", r"\e[?1000h\e[?1006h", r"\e[?1000l\e[?1006l",
     [mouse("press", "left"), mouse("release", "left"), mouse("press", "right"),
      mouse("press", "wheel_up"), mouse("press", "wheel_down"),
      mouse("press", "left", mods=1 | 4)],
     E + "[<0;11;6M" + E + "[<0;11;6m" + E + "[<2;11;6M" + E + "[<64;11;6M"
     + E + "[<65;11;6M" + E + "[<20;11;6M"),
    ("button", r"\e[?1002h\e[?1006h", r"\e[?1002l\e[?1006l",
     [mouse("press", "left"), mouse("motion", "left", x=103), mouse("release", "left", x=103)],
     E + "[<0;11;6M" + E + "[<32;12;6M" + E + "[<0;12;6m"),
    ("any", r"\e[?1003h\e[?1006h", r"\e[?1003l\e[?1006l",
     [mouse("motion", "none", x=112)], E + "[<35;13;6M"),
    ("pixels", r"\e[?1000h\e[?1016h", r"\e[?1000l\e[?1016l",
     [mouse("press", "left")], E + "[<0;94;99M"),
    ("last_wins", r"\e[?1000h\e[?1002h\e[?1006h\e[?1002l", r"\e[?1000l\e[?1006l",
     [mouse("press", "left")], ""),
    ("mouse_off", "", "", [mouse("press", "left")], ""),
    ("focus", r"\e[?1004h", r"\e[?1004l", [{"focus": False}, {"focus": True}],
     E + "[O" + E + "[I"),
    ("focus_off", "", "", [{"focus": False}], ""),
    ("kitty1", r"\e[>1u", r"\e[<u",
     [key("Escape", "Escape"), key("a", "KeyA", mods=4)], E + "[27u" + E + "[97;5u"),
    ("kitty3", r"\e[>3u", r"\e[<u",
     [key("a", "KeyA", text="a"), key("a", "KeyA", action="release", text="a")],
     "a" + E + "[97;1:3u"),
    ("kitty11", r"\e[>11u", r"\e[<u",
     [key("Enter", "Enter"), key("Shift", "ShiftLeft", mods=1)], E + "[13u" + E + "[57441;2u"),
    ("mok2", r"\e[>4;2m", r"\e[>4m", [key("A", "KeyA", mods=1 | 4)], E + "[27;6;65~"),
    ("paste_bracketed", r"\e[?2004h", r"\e[?2004l", [{"paste": PASTE}],
     E + "[200~abc\td\nefg" + E + "[201~"),
    ("paste_plain", "", "", [{"paste": PASTE}], "abc\td\refg"),
    ("app_cursor", r"\e[?1h", r"\e[?1l", [key("ArrowUp", "ArrowUp")], E + "OA"),
    ("alt_screen", r"\e[?1049h", r"\e[?1049l", [], ""),
]

steps = [{"wait_prompt": True, "timeout_ms": 15000}, {"appearance": {"cell_px": [9, 18]}},
         {"quiet_ms": 300}]
for n, (name, on, off, events, _) in enumerate(CASES, 1):
    rec = out / f"{name}.bin"
    # The READY marker is computed by the shell, so the typed command line never matches it.
    cmd = (f"printf '{on}'; stty raw -echo; echo READY-$((1000+{n})); timeout 2 cat > {rec}; "
           f"stty sane; printf '{off}'\r")
    steps += [{"type": cmd}, {"wait": f"READY-{1000 + n}", "timeout_ms": 10000}]
    steps += events
    steps += [{"wait_prompt": True, "timeout_ms": 10000}, {"quiet_ms": 200}]
with open(out / "script.jsonl", "w") as f:
    for s in steps:
        f.write(json.dumps(s) + "\n")
with open(out / "cases.json", "w") as f:
    json.dump([[c[0], c[4]] for c in CASES], f)
PY

run_script "$out/script.jsonl" "$out" 80x24

python3 - "$out" <<'PY'
import json
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
problems = []
for name, want in json.load(open(out / "cases.json")):
    rec = out / f"{name}.bin"
    if not rec.exists():
        problems.append(f"{name}: the program recorded nothing (no {rec.name})")
        continue
    got = rec.read_bytes()
    if got != want.encode("utf-8"):
        problems.append(f"{name}: the program read {got!r}, expected {want.encode('utf-8')!r}")

modes = [json.loads(line) for line in open(out / "events.jsonl") if line.strip()]
modes = [m for m in modes if m.get("type") == "Modes"]
levels = {m.get("mouse") for m in modes}
for level, why in ((2, "1000"), (3, "1002"), (4, "1003")):
    if level not in levels:
        problems.append(f"no Modes message reported mouse={level} while the program set {why}")
if not any(m.get("focus") is True for m in modes):
    problems.append("no Modes message reported focus=true while the program set 1004")
if not any(m.get("alt_scroll") is True for m in modes):
    problems.append("no Modes message reported alt_scroll=true on the alternate screen")
if not modes:
    problems.append("the client received no Modes messages")
else:
    last = modes[-1]
    if (last.get("mouse"), last.get("focus"), last.get("alt_scroll")) != (0, False, False):
        problems.append(f"the last Modes message is {last}; every mode was reset by then")
if problems:
    sys.exit("FAIL:\n  " + "\n  ".join(problems))
print("ok: every input case reached the program byte-exact, and Modes followed the program")
PY
