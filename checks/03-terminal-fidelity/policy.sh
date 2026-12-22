#!/usr/bin/env bash
# Gate 03 (black box): the side-effect policy.
# Run A, the default policy: a real session prints every kind of side effect and runs `sz`.
#   - Each is blocked, notified to the client, listed by the dev policy endpoint, and logged as a
#     `terminal_policy` line; the log never carries a payload or a URI.
#   - The client receives only the restricted VT subset, with only the https link.
#   - ZMODEM is cancelled, so `sz` exits at once with a failure.
# Run B, `osc52 = "allow-write"` for the target (the global default still "deny"):
#   - an OSC 52 write reaches the controller as Clipboard, and not a joined viewer;
#   - an OSC 52 read is still blocked.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap cleanup EXIT

secret=salsa-clip-secret
b64=$(printf '%s' "$secret" | base64)

# --- Run A ----------------------------------------------------------------------------------
a="$GATE_TMP/policy-a"
mkdir -p "$a"
hostile="$a/hostile.bin"
{
  printf '\033]52;c;%s\007' "$b64"
  printf '\033]52;c;?\033\\'
  printf '\033]1337;Copy=:%s\007' "$b64"
  printf '\033]8;;https://example.com/ok\033\\LINK-OK\033]8;;\033\\ '
  printf '\033]8;;file:///etc/passwd\033\\LINK-FILE\033]8;;\033\\ '
  printf '\033]8;;javascript:alert(1)\033\\LINK-JS\033]8;;\033\\ '
  printf '\033]8;;ssh://example.com/x\033\\LINK-SSH\033]8;;\033\\\n'
  printf '\033]1337;File=name=eA==:AAAA\007'
  printf '\033_Gi=1;AAAA\033\\'
  printf '\033Pq#0;2;0;0;0#0~~@@vv@@~~$\033\\'
  printf '\033[31mRED-TEXT\033[0m\n'
} >"$hostile"
printf 'payload\n' >"$a/payload.txt"

start_env
python3 - "$a" "$hostile" <<'PY'
import json
import pathlib
import sys

a, hostile = pathlib.Path(sys.argv[1]), sys.argv[2]
steps = [
    {"wait_prompt": True, "timeout_ms": 15000},
    {"type": f"cat {hostile}; echo CAT-$((1+1))-DONE\r"},
    {"wait": "CAT-2-DONE", "timeout_ms": 10000},
    {"quiet_ms": 300},
    {"type": f"sz {a}/payload.txt; echo SZ-$((1+1))-STATUS=$?\r"},
    {"wait": "SZ-2-STATUS=", "timeout_ms": 15000},
    {"quiet_ms": 1200},
    {"snapshot": "end"},
    {"dev": "policy", "save": "policy"},
]
with open(a / "script.jsonl", "w") as f:
    for s in steps:
        f.write(json.dumps(s) + "\n")
PY
run_script "$a/script.jsonl" "$a" 80x24 --dump-diffs "$a/diffs.bin"
cp "$SALSA_STATE/stderr" "$a/serve.log"
cleanup

python3 - "$a" "$secret" "$b64" <<'PY'
import json
import pathlib
import re
import sys

a, secret, b64 = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3]
problems = []

# 1. The client got only the restricted subset, and the right links.
data = (a / "diffs.bin").read_bytes()


def csi_ok(params, inter, final):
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


links = []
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
            p, it, fin = data[i + 2:j].decode("latin1"), data[j:k].decode("latin1"), chr(data[k])
            if not csi_ok(p, it, fin):
                problems.append(f"CSI {p}{it}{fin} is outside the subset")
            i = k + 1
            continue
        if c == ord("]"):
            j = i + 2
            while j < n and data[j] not in (0x07, 0x1B):
                j += 1
            if j >= n or (data[j] == 0x1B and (j + 1 >= n or data[j + 1] != ord("\\"))):
                problems.append("an OSC not ended by ST or BEL")
                break
            end = j + 2 if data[j] == 0x1B else j + 1
            body = data[i + 2:j].decode("utf-8", "replace")
            m = re.fullmatch(r"8;[^;]*;(\S*)", body)
            if m:
                if m.group(1):
                    links.append(m.group(1))
            elif not re.fullmatch(r"2;[^\x00-\x1f\x7f]{0,256}", body):
                problems.append(f"OSC {body[:40]!r} is outside the subset")
            i = end
            continue
        problems.append(f"ESC {chr(c)!r} is outside the subset")
        i += 2
        continue
    if (b < 0x20 and b not in (0x0D, 0x0A)) or b == 0x7F:
        problems.append(f"control byte 0x{b:02x}")
    i += 1
for text in (b"LINK-OK", b"LINK-FILE", b"LINK-JS", b"LINK-SSH", b"RED-TEXT"):
    if text not in data:
        problems.append(f"{text.decode()} never reached the client")
if set(links) != {"https://example.com/ok"}:
    problems.append(f"the client got links {sorted(set(links))}; only https://example.com/ok is allowed")
if secret.encode() in data or b64.encode() in data:
    problems.append("the clipboard payload reached the client")

# 2. Every kind was blocked, per the policy endpoint.
policy = json.load(open(a / "policy.json"))
seen = {(e.get("kind"), e.get("action"), e.get("detail")) for e in policy.get("events", [])}
for kind, detail in (("clipboard_write", "clipboard"), ("clipboard_read", "clipboard"),
                     ("hyperlink", "file"), ("hyperlink", "javascript"), ("hyperlink", "ssh"),
                     ("file_transfer", "osc1337"), ("file_transfer", "zmodem"),
                     ("graphics", "kitty"), ("graphics", "sixel")):
    if (kind, "blocked", detail) not in seen:
        problems.append(f"the policy endpoint has no blocked {kind} event with detail {detail}")
writes = [e for e in policy.get("events", []) if e.get("kind") == "clipboard_write"]
if len(writes) < 2:
    problems.append(f"{len(writes)} clipboard_write events; OSC 52 and OSC 1337 Copy make 2")
if any(e.get("action") != "blocked" for e in policy.get("events", [])):
    problems.append("an event was allowed under the default policy")
if any(e.get("kind") == "hyperlink" and e.get("detail") in ("http", "https")
       for e in policy.get("events", [])):
    problems.append("an https link was reported as blocked")
totals = policy.get("totals", {})
for kind in ("clipboard_write", "clipboard_read", "hyperlink", "file_transfer", "graphics"):
    if totals.get(kind, {}).get("blocked", 0) < 1:
        problems.append(f"totals has no blocked {kind}")

# 3. The client was notified, and never handed the clipboard.
events = [json.loads(l) for l in open(a / "events.jsonl") if l.strip()]
notices = {(e.get("kind"), e.get("action")) for e in events if e.get("type") == "Notice"}
for kind in ("clipboard_write", "clipboard_read", "hyperlink", "file_transfer", "graphics"):
    if (kind, "blocked") not in notices:
        problems.append(f"no Notice for a blocked {kind}")
if any(e.get("type") == "Clipboard" for e in events):
    problems.append("the client got a Clipboard message under the default policy")

# 4. ZMODEM was cancelled: sz failed, and promptly (the step's 15 s wait passed).
lines = json.load(open(a / "end.json"))["gateway"]["lines"]
status = [re.search(r"SZ-2-STATUS=(\d+)", l) for l in lines]
status = [int(m.group(1)) for m in status if m]
if not status:
    problems.append("the screen doesn't show sz's exit status")
elif status[-1] == 0:
    problems.append("sz exited 0: the ZMODEM transfer wasn't cancelled")

# 5. Logged, without payloads.
log = (a / "serve.log").read_text(errors="replace")
for kind, detail in (("clipboard_write", "clipboard"), ("clipboard_read", "clipboard"),
                     ("hyperlink", "javascript"), ("file_transfer", "zmodem"),
                     ("graphics", "sixel")):
    pat = rf"terminal_policy\b.*\bkind={kind}\b.*\baction=blocked\b.*\bdetail={detail}\b"
    if not re.search(pat, log):
        problems.append(f"no log line matching {pat!r}")
for leak in (secret, b64, "etc/passwd", "alert(1)", "example.com"):
    if leak in log:
        problems.append(f"the log contains {leak!r}")

if problems:
    sys.exit("FAIL (default policy):\n  " + "\n  ".join(problems))
print("ok: run A, the default policy blocks, notifies and logs every kind")
PY

# --- Run B ----------------------------------------------------------------------------------
b="$GATE_TMP/policy-b"
mkdir -p "$b"
start_env 'osc52 = "deny"' 'osc52 = "allow-write"'
python3 - "$b" "$b64" <<'PY'
import json
import pathlib
import sys

b, b64 = pathlib.Path(sys.argv[1]), sys.argv[2]
steps = [
    {"wait_prompt": True, "timeout_ms": 15000},
    {"join": "viewer"},
    {"quiet_ms": 300},
    {"type": f"printf '\\e]52;c;{b64}\\a'; printf '\\e]52;c;?\\e\\\\'; echo CLIP-$((1+1))-DONE\r"},
    {"wait": "CLIP-2-DONE", "timeout_ms": 10000},
    {"quiet_ms": 1200},
    {"dev": "policy", "save": "policy"},
]
with open(b / "script.jsonl", "w") as f:
    for s in steps:
        f.write(json.dumps(s) + "\n")
PY
run_script "$b/script.jsonl" "$b" 80x24
cp "$SALSA_STATE/stderr" "$b/serve.log"

python3 - "$b" "$secret" "$b64" <<'PY'
import json
import pathlib
import re
import sys

b, secret, b64 = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3]
problems = []
mine = [json.loads(l) for l in open(b / "events.jsonl") if l.strip()]
theirs = [json.loads(l) for l in open(b / "viewer.events.jsonl") if l.strip()]
clips = [e.get("text") for e in mine if e.get("type") == "Clipboard"]
if clips != [secret]:
    problems.append(f"the controller got Clipboard texts {clips}; expected exactly [{secret!r}]")
if any(e.get("type") == "Clipboard" for e in theirs):
    problems.append("a viewer got a Clipboard message")
if any(e.get("type") == "Notice" and e.get("kind") == "clipboard_write" for e in theirs):
    problems.append("a viewer got the notice for an allowed clipboard write")
if not any(e.get("type") == "Notice" and e.get("kind") == "clipboard_write"
           and e.get("action") == "allowed" for e in mine):
    problems.append("the controller got no Notice for the allowed clipboard write")
policy = json.load(open(b / "policy.json"))
seen = {(e.get("kind"), e.get("action")) for e in policy.get("events", [])}
for want in (("clipboard_write", "allowed"), ("clipboard_read", "blocked")):
    if want not in seen:
        problems.append(f"the policy endpoint has no {want[1]} {want[0]} event")
log = (b / "serve.log").read_text(errors="replace")
if not re.search(r"terminal_policy\b.*\bkind=clipboard_write\b.*\baction=allowed\b", log):
    problems.append("no log line for the allowed clipboard write")
for leak in (secret, b64):
    if leak in log:
        problems.append(f"the log contains {leak!r}")
if problems:
    sys.exit("FAIL (allow-write):\n  " + "\n  ".join(problems))
print("ok: run B, allow-write sends the clipboard to the controller only; reads stay blocked")
PY
