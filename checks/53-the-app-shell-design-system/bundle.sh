#!/usr/bin/env bash
# Gate 53: the app's bundles (`budget bundle`), gzip -9 of what 00.web.build left in web/dist/app.
# Prints {"app_entry_js_kb", "app_js_kb", "app_css_kb"}, in kB of 1,000 bytes:
# - app_entry_js_kb: the JavaScript /app/ loads before any session: index.html's module script and
#   its modulepreload links, and every module they import statically (followed through the chunks'
#   `import … from "./x.js"` and `import "./x.js"`), each once;
# - app_js_kb: every web/dist/app/assets/*.js, without the client's assets (client-HASH/);
# - app_css_kb: every web/dist/app/assets/*.css.
# The sizes don't vary from run to run, so the limits are budgets, not headroom over noise.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
gz() { # FILE... → the sum of their gzip -9 sizes, in bytes
  local total=0 f
  for f in "$@"; do total=$((total + $(gzip -9 -c "$f" | wc -c))); done
  echo "$total"
}
cd "$REPO_ROOT/web/dist/app" 2>/dev/null || fail "web/dist/app is missing (00.web.build makes it)"
shopt -s nullglob
js=(assets/*.js)
css=(assets/*.css)
((${#js[@]} >= 1)) || fail "web/dist/app/assets holds no .js file"
((${#css[@]} >= 1)) || fail "web/dist/app/assets holds no .css file"
mapfile -t entry < <(python3 -I - index.html <<'PY'
import re, sys
from pathlib import Path
html = Path(sys.argv[1]).read_text(encoding="utf-8")
roots = re.findall(r'<script[^>]*\btype="module"[^>]*\bsrc="/app/([^"]+)"', html)
roots += re.findall(r'<link[^>]*\brel="modulepreload"[^>]*\bhref="/app/([^"]+)"', html)
if not roots:
    sys.exit("index.html loads no module")
seen, todo = [], list(roots)
static = re.compile(r'''(?:\bimport\s*(?:[\w*{}\s,$]*?\bfrom\s*)?|\bexport\s*[\w*{}\s,$]*?\bfrom\s*)["'](\.{1,2}/[^"']+\.js)["']''')
while todo:
    f = todo.pop(0)
    if f in seen:
        continue
    seen.append(f)
    text = Path(f).read_text(encoding="utf-8", errors="replace")
    for spec in static.findall(text):
        todo.append(str((Path(f).parent / spec).resolve().relative_to(Path.cwd().resolve())))
print("\n".join(seen))
PY
) || fail "reading the app's entry: ${entry[*]:-}"
((${#entry[@]} >= 1)) || fail "the app's entry loads no JavaScript"
# In the line's log: where to see the same sizes, and what the entry is made of, before a check run.
echo "just bundle-size: these sizes against their limits, what each counts by its largest modules, and a module in two chunks, in seconds; --against origin/main: the files and modules that grew or shrank since" >&2
jq -n --argjson e "$(gz "${entry[@]}")" --argjson j "$(gz "${js[@]}")" --argjson c "$(gz "${css[@]}")" \
  '{app_entry_js_kb: ($e / 1000), app_js_kb: ($j / 1000), app_css_kb: ($c / 1000)}'
