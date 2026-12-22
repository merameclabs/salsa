#!/usr/bin/env bash
# container.start: the image from the release binary, then start.py on it.
set -euo pipefail
out="$GATE_TMP/image"
"$REPO_ROOT/tools/container/image" --bin "$REPO_ROOT/target/release/salsa" --out "$out"
shopt -s nullglob
images=("$out"/salsa-*-linux-*.tar.gz)
((${#images[@]} == 1)) || { echo "container.start: no one image in $out" >&2; exit 1; }
python3 -I "$REPO_ROOT/checks/container/start.py" "${images[0]}"
rm -rf "$out"
