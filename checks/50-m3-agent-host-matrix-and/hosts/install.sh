#!/usr/bin/env bash
# install.sh LOG: installs package-lock.json, beside this file, into target/s8-hosts, once per lock
# version, from registry.npmjs.org, and copies the hosts written against it there. For gate 50's
# hosts_install and gate 21's older.sh, which may run at the same time. npm's output goes to LOG.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
dir=$REPO_ROOT/target/s8-hosts
mkdir -p "$REPO_ROOT/target"
exec 9>"$REPO_ROOT/target/s8-hosts.lock"
flock 9
stamp=$(sha256sum "$here/package-lock.json" | cut -c1-16)
if [[ ! -f $dir/.stamp || $(cat "$dir/.stamp") != "$stamp" ]]; then
  rm -rf "$dir"
  mkdir -p "$dir"
  cp "$here/package.json" "$here/package-lock.json" "$dir/"
  # The update notifier can outlive npm and hold its output open.
  (cd "$dir" && NO_UPDATE_NOTIFIER=1 npm ci --ignore-scripts --no-audit --no-fund --no-update-notifier \
    >"$1" 2>&1 </dev/null 9>&-) || {
    tail -n 30 "$1" >&2
    exit 1
  }
  echo "$stamp" >"$dir/.stamp"
fi
cp "$here"/*.mjs "$dir/"
