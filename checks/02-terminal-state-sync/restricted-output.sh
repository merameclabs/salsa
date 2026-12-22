#!/usr/bin/env bash
# Gate 02 (black box): a real session prints sequences that must never reach a browser (OSC 52,
# DCS and sixel, APC/kitty graphics, OSC 1337). The bytes the client receives contain only the
# restricted VT subset, and the visible text still gets through.
set -euo pipefail
source "$REPO_ROOT/checks/01-ssh-terminal/lib.sh"
trap cleanup EXIT

# The test sshd runs as this user on this machine, so the remote shell can read this file.
hostile="$GATE_TMP/hostile.bin"
printf '\033]52;c;aGk=\007\033P+q544e\033\\\033Pq#0;2;0;0;0#0~~@@vv@@~~$\033\\\033_Gi=1;AAAA\033\\' >"$hostile"
printf '\033]1337;File=name=eA==:AAAA\007\033[31mRED-TEXT\033[0m ' >>"$hostile"
printf '\033]8;;https://example.com\033\\LINK-TEXT\033]8;;\033\\\n' >>"$hostile"

sshd_start
write_config "$GATE_TMP/good.toml" "$SSHD_HOSTKEY"
salsa_start --config "$GATE_TMP/good.toml"
dump="$GATE_TMP/diffs.bin"
"$DEV" probe term --url "$SALSA_SWP" --insecure --target dev-ssh --cmd "cat $hostile" --dump-diffs "$dump" ||
  fail "the probe failed"

python3 - "$dump" <<'PY'
import re
import sys

data = open(sys.argv[1], "rb").read()
problems = []


def csi_ok(params: str, inter: str, final: str) -> bool:
    if final == "q":
        return inter == " " and re.fullmatch(r"\d*", params) is not None
    if inter:
        return False
    if final == "H":
        return re.fullmatch(r"(\d*(;\d*)?)?", params) is not None
    if final in "KJ":
        return params in ("", "0", "2")
    if final == "m":
        return re.fullmatch(r"[0-9:;]*", params) is not None
    if final == "r":
        return params == ""
    if final in "hl":
        return params in ("?25", "?1049")
    return False


i, n = 0, len(data)
while i < n:
    b = data[i]
    if b == 0x1B:
        if i + 1 >= n:
            problems.append("a dangling ESC")
            break
        c = data[i + 1]
        if c == ord("["):
            j = i + 2
            while j < n and 0x30 <= data[j] <= 0x3F:
                j += 1
            k = j
            while k < n and 0x20 <= data[k] <= 0x2F:
                k += 1
            if k >= n:
                problems.append("an unterminated CSI")
                break
            params, inter, final = data[i + 2:j].decode("latin1"), data[j:k].decode("latin1"), chr(data[k])
            if not csi_ok(params, inter, final):
                problems.append(f"CSI {params}{inter}{final}")
            i = k + 1
            continue
        if c == ord("]"):
            j = i + 2
            while j < n and data[j] not in (0x07, 0x1B):
                j += 1
            if j >= n:
                problems.append("an unterminated OSC")
                break
            if data[j] == 0x1B:
                if j + 1 < n and data[j + 1] == ord("\\"):
                    end = j + 2
                else:
                    problems.append("an OSC not ended by ST or BEL")
                    break
            else:
                end = j + 1
            body = data[i + 2:j].decode("utf-8", "replace")
            if not (re.fullmatch(r"8;[^;]*;(https?://\S*)?", body)
                    or re.fullmatch(r"2;[^\x00-\x1f\x7f]{0,256}", body)):
                problems.append(f"OSC {body[:40]!r}")
            i = end
            continue
        problems.append(f"ESC {chr(c)!r}")  # DCS (P), APC (_), PM (^), SOS (X), RIS (c), …
        i += 2
        continue
    if (b < 0x20 and b not in (0x0D, 0x0A)) or b == 0x7F:
        problems.append(f"control byte 0x{b:02x}")
    elif b == 0xC2 and i + 1 < n and 0x80 <= data[i + 1] <= 0x9F:
        problems.append("a C1 control")
    i += 1

if not data:
    sys.exit("FAIL: the client received no diff data")
for text in (b"RED-TEXT", b"LINK-TEXT"):
    if text not in data:
        sys.exit(f"FAIL: {text.decode()} never reached the client")
if not re.search(rb"\x1b\[[0-9;:]*[1-9][0-9;:]*m", data):
    sys.exit("FAIL: no styling (SGR) reached the client")
if problems:
    unique = sorted(set(problems))
    sys.exit("FAIL: sequences outside the restricted subset reached the client: " + "; ".join(unique[:12]))
print(f"ok: {len(data)} bytes, all within the restricted subset")
PY
