#!/usr/bin/env bash
# Gate 02: the terminal fixture corpus is complete, well-formed, and contains what each fixture
# is named for.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
dir=testdata/term
for name in ls-color vim htop less unicode-wide alt-screen truecolor long-wrap scroll-burst; do
  [[ -f $dir/$name.bin && -f $dir/$name.json ]] || fail "missing $dir/$name.bin or $dir/$name.json"
  size=$(stat -c %s "$dir/$name.bin")
  ((size >= 512 && size <= 262144)) || fail "$name.bin is $size bytes; want 512 B to 256 KiB"
  jq -e '(.cols | type == "number") and (.rows | type == "number") and (.description | type == "string")' \
    "$dir/$name.json" >/dev/null || fail "$name.json needs cols, rows and description"
done

python3 - "$dir" <<'PY'
import pathlib
import re
import sys
import unicodedata

d = pathlib.Path(sys.argv[1])
text = (d / "unicode-wide.bin").read_bytes().decode("utf-8", "replace")
wanted = {
    "CJK": any("\u4e00" <= c <= "\u9fff" for c in text),
    "ZWJ": "\u200d" in text,
    "VS16": "\ufe0f" in text,
    "a flag": any("\U0001F1E6" <= c <= "\U0001F1FF" for c in text),
    "a combining mark": any(unicodedata.combining(c) for c in text),
}
missing = [k for k, ok in wanted.items() if not ok]
if missing:
    sys.exit("FAIL: unicode-wide.bin lacks " + ", ".join(missing))
if b"\x1b[?1049h" not in (d / "alt-screen.bin").read_bytes():
    sys.exit("FAIL: alt-screen.bin never enters the alternate screen")
if not re.search(rb"\x1b\[[0-9;]*[34]8;2;", (d / "truecolor.bin").read_bytes()):
    sys.exit("FAIL: truecolor.bin has no truecolour SGR")
if (d / "scroll-burst.bin").read_bytes().count(b"\n") < 1000:
    sys.exit("FAIL: scroll-burst.bin should scroll at least 1000 lines")
print("ok")
PY
