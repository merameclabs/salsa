#!/usr/bin/env bash
# Gate 00: `cargo deny --locked check` (design/security.md §12), against a RustSec advisory
# database no older than a day.
#
# cargo deny fetches the advisory database from GitHub on every run. That fetch is the only part
# of the line that leaves the machine for something besides crates.io, and the git proxy
# sometimes answers it 504: the line then failed on code that passes. So the database's fetch is
# this script's own step: a bare mirror under ~/.cache/salsa, fetched each run, which cargo deny
# then fetches from (a git `insteadOf`, for this command only). When the mirror's fetch fails,
# the check runs against the mirror as it stands only if its last good fetch is under MAX_AGE_S
# old, and says so; past that the line fails, as before. Everything else cargo deny fetches (the
# crates, the index for `yanked`) it still fetches itself.
set -euo pipefail

UPSTREAM=https://github.com/RustSec/advisory-db
MAX_AGE_S=86400
cache=${XDG_CACHE_HOME:-$HOME/.cache}/salsa
mirror=$cache/advisory-db.git
stamp=$mirror/salsa-fetched-at # touched after each fetch that succeeded
mkdir -p "$cache"

fetch() {
  if [[ ! -d $mirror ]]; then
    local tmp
    tmp=$(mktemp -d "$cache/advisory-db.XXXX")
    git clone --quiet --bare --depth=1 --branch main "$UPSTREAM" "$tmp/db.git" || {
      rm -rf "$tmp"
      return 1
    }
    mv "$tmp/db.git" "$mirror"
    rmdir "$tmp"
  else
    git -C "$mirror" fetch --quiet --depth=1 "$UPSTREAM" +main:main || return 1
  fi
  touch "$stamp"
}

# One fetch at a time: every checkout on the machine shares the mirror.
exec 9>"$cache/advisory-db.lock"
if ! flock -w 120 9; then
  echo "rust.deny: the advisory mirror stayed locked for 120 s" >&2
  fetched=0
elif fetch; then
  fetched=1
else
  fetched=0
fi
if ((!fetched)); then
  [[ -f $stamp ]] || {
    echo "FAIL: the advisory database couldn't be fetched from $UPSTREAM, and there is no copy" >&2
    exit 1
  }
  age=$(($(date +%s) - $(stat -c %Y "$stamp"))) # wall clock: a file's mtime is on it
  if ((age >= MAX_AGE_S)); then
    echo "FAIL: the advisory database couldn't be fetched from $UPSTREAM, and the copy in" \
      "$mirror was last fetched $((age / 3600)) h ago (the limit is $((MAX_AGE_S / 3600)) h)" >&2
    exit 1
  fi
  echo "rust.deny: the advisory database couldn't be fetched from $UPSTREAM; checking against" \
    "the copy fetched $((age / 60)) min ago (the limit is $((MAX_AGE_S / 3600)) h)" >&2
fi
flock -u 9

# cargo deny's own fetch of UPSTREAM reads the mirror instead. The longest matching `insteadOf`
# wins, so this one is used over a machine's rewrite of all of github.com.
export GIT_CONFIG_COUNT=1
export GIT_CONFIG_KEY_0="url.file://$mirror.insteadOf"
export GIT_CONFIG_VALUE_0=$UPSTREAM
exec cargo deny --locked check
