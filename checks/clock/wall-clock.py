"""Every reading of the wall clock in a check's scripts says why it is the wall clock.

The reference machine is a VM that its host pauses, and the wall clock is stepped forward over
each pause, while the processes' own timers didn't count it (gate 00's mono_ms says more). A
deadline, a limit or a duration of the machine's work is measured on the machine's clock: mono_ms
and mono_since, or stamp with ms_since and us_since (gate 00's lib), time.monotonic() in Python,
performance.now() in JavaScript. A reading that must stay on the wall clock (held against a time
the product reports, a certificate's, a file's) has `wall clock:` and the reason on its line or
on the line above it.

    wall-clock.py            checks the tracked scripts of the checks; exits 1 on a reading with no reason
    wall-clock.py FILE...    checks those files
"""

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WHERE = ["checks/**", "tools/checks/**"]
SCRIPT = re.compile(r"\.(sh|py|mjs|js|ts)$|^[^.]*$")
READINGS = re.compile(
    r"""\bdate( -u)? '?\+%s"""  # date +%s, +%s%N, +%s.%N, +%s%3N, -u +%s (not date -d X +%s: no reading)
    r"""|\$SECONDS\b|\(\( *SECONDS\b|\bEPOCH(REAL)?TIME|\bEPOCHSECONDS\b"""  # bash's own, on the wall clock
    r"""|\btime\.time(_ns)?\(\)|\bdatetime\.(datetime\.)?(now|utcnow)\(|\bDate\.now\(\)|\bnew Date\(\)"""
)
MARK = "wall clock:"


def tracked() -> list[Path]:
    out = subprocess.run(["git", "ls-files", "-z", "--", *WHERE], cwd=ROOT, capture_output=True, check=True)
    mine = {Path(__file__).resolve(), Path(__file__).with_name("test_wall_clock.py").resolve()}  # its patterns
    return [ROOT / p for p in out.stdout.decode().split("\0")
            if p and SCRIPT.search(Path(p).name) and (ROOT / p).resolve() not in mine]


def problems(path: Path) -> list[str]:
    try:
        lines = path.read_text().splitlines()
    except (UnicodeDecodeError, FileNotFoundError):
        return []
    out = []
    for i, line in enumerate(lines):
        if READINGS.search(line) and MARK not in line and (i == 0 or MARK not in lines[i - 1]):
            name = path.relative_to(ROOT) if path.is_relative_to(ROOT) else path
            out.append(f"{name}:{i + 1}: reads the wall clock with no `{MARK}` reason: {line.strip()}")
    return out


def main(argv: list[str]) -> int:
    files = [Path(a).resolve() for a in argv] if argv else tracked()
    if not files:
        print("FAIL: no script to read: git lists none under " + ", ".join(WHERE), file=sys.stderr)
        return 1
    found = [p for f in files for p in problems(f)]
    for p in found:
        print(p, file=sys.stderr)
    if found:
        print(f"FAIL: {len(found)} readings of the wall clock: measure on the machine's clock instead "
              "(gate 00's lib: mono_ms, mono_since, stamp and ms_since), or say why beside the reading "
              f"(`# {MARK} …`)", file=sys.stderr)
        return 1
    print(f"ok: {len(files)} files, and every reading of the wall clock in them says why")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
