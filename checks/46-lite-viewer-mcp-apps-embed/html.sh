#!/usr/bin/env bash
# Gate 46: the live view app is one file that a host's sandbox can
# run: web/dist/mcp-app/live-view.html is an HTML5 document of at most 262,144 bytes with exactly
# one inline module script and no external reference (every src and href is a fragment), and it
# uses no WebAssembly, no worker, no storage and no cookie. salsa serve --dev never serves it as a
# page (gate 32's rule: only / and /assets/).
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
HTML=$REPO_ROOT/web/dist/mcp-app/live-view.html
[[ -s $HTML ]] || fail "$HTML is missing: the web.build check builds it (npm run build)"
size=$(stat -c %s "$HTML")
((size <= 262144)) || fail "$HTML is $size bytes; at most 262,144"
python3 -I - "$HTML" <<'PY'
import re
import sys
from html.parser import HTMLParser

text = open(sys.argv[1], encoding="utf-8").read()
problems = []
if not re.match(r"\s*<!doctype html>", text, re.I):
    problems.append("it doesn't start with <!doctype html>")


class Scan(HTMLParser):
    def __init__(self):
        super().__init__()
        self.scripts = []
        self.refs = []
        self.stylesheets = 0

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if tag == "script":
            self.scripts.append(a)
        if tag == "link" and (a.get("rel") or "").lower() == "stylesheet":
            self.stylesheets += 1
        for k in ("src", "href", "srcset", "action", "poster", "data"):
            if k in a and not (a[k] or "").startswith("#"):
                self.refs.append(f"<{tag} {k}={a[k]!r}>")


s = Scan()
s.feed(text)
if len(s.scripts) != 1 or s.scripts[0].get("type") != "module" or "src" in s.scripts[0]:
    problems.append(f"want exactly one inline <script type=\"module\">, got {s.scripts}")
if s.stylesheets:
    problems.append("it links a stylesheet")
if s.refs:
    problems.append("it references " + ", ".join(s.refs[:5]))
for word in ("WebAssembly", "Worker(", "SharedWorker", "serviceWorker", "localStorage", "sessionStorage",
             "indexedDB", "document.cookie", "@import"):
    if word in text:
        problems.append(f"it uses {word}")
if problems:
    sys.exit("FAIL: " + "; ".join(problems))
PY
SALSA_LISTEN=127.0.0.1:0 salsa_start
code=$(curl -sk -o /dev/null -w '%{http_code}' "$SALSA_URL/mcp-app/live-view.html") || fail "curl failed"
[[ $code == 404 ]] || fail "GET /mcp-app/live-view.html answered $code, want 404: only / and /assets/ are pages"
salsa_stop
echo "ok: live-view.html is one $size-byte document with one inline module script, no reference, no worker, WebAssembly or storage; not served as a page"
