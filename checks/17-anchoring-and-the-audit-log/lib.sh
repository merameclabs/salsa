# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 17's helpers, on top of gate 16's (which bring 15, 14, 13, 11, 10, 01 and 00's): the anchor
# log, witnesses (a file, and witness.py's HTTPS webhook), `salsa anchor` and `salsa audit`
# (gate 10's tcli, which sets SALSA_STATE_DIR=$STATE), and anchor.py.
#
#   C17                         this directory
#   anc ARGS...                 python3 -I anchor.py ARGS…
#   alog                        $STATE/anchors/anchors.jsonl
#   n_anchors                   how many whole lines the anchor log has (0 when there is none)
#   last_anchor FILTER          the anchor log's last line through the jq FILTER (-e)
#   wfile NAME PATH             a [[witness]] table for a file witness
#   whook NAME URL CA           a [[witness]] table for a webhook witness
#   witness_up NAME             a test certificate and witness.py in $W/NAME; sets HOOK_URL,
#                               HOOK_CA and HOOK_DIR. cleanup17 stops it
#   anchored SID                true once `salsa recording verify SID --json` says it is complete,
#                               and anchored through its last segment; the JSON in $W/anchored.json
#   status_of NAME FILTER       the witness NAME's entry in `salsa anchor status --json`, through the
#                               jq FILTER (-e)
#   refuses NAME STATE CONFIG PATTERN...   salsa serve --dev --config CONFIG exits non-zero within
#                               15 s without listening, and its stderr matches each PATTERN
#   restart CONFIG              stops salsa serve and starts it again on the same $STATE with CONFIG
#   cleanup17                   the EXIT trap: the witness receivers, then gate 16's cleanup
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"

C17=$REPO_ROOT/checks/17-anchoring-and-the-audit-log
HOOKS=()
HOOK_URL=""
HOOK_CA=""
HOOK_DIR=""

anc() { python3 -I "$C17/anchor.py" "$@"; }

alog() { echo "${STATE:?}/anchors/anchors.jsonl"; }

n_anchors() {
  local f
  f=$(alog)
  # wc counts newlines, so a torn final line isn't counted.
  if [[ -f $f ]]; then wc -l <"$f"; else echo 0; fi
}

last_anchor() { # FILTER
  tail -n 1 "$(alog)" | jq -e "$1"
}

wfile() { # NAME PATH
  printf '[[witness]]\nname = "%s"\nkind = "file"\npath = "%s"\n\n' "$1" "$2"
}

whook() { # NAME URL CA
  printf '[[witness]]\nname = "%s"\nkind = "webhook"\nurl = "%s"\nca_file = "%s"\n\n' "$1" "$2" "$3"
}

witness_up() { # NAME
  local name=$1 d=$W/$1 i
  mkdir -p "$d"
  "$DEV" testenv cert --dir "$d" --name localhost --ip 127.0.0.1 >"$d/cert.json" ||
    fail "salsa-dev testenv cert for the witness $name failed"
  python3 -I "$C17/witness.py" serve --dir "$d" --cert "$d/cert.pem" --key "$d/key.pem" \
    >"$d/serve.json" 2>"$d/serve.err" </dev/null &
  HOOKS+=("$!")
  for ((i = 0; i < 1000; i++)); do # up to 10 s
    jq -e .url "$d/serve.json" >/dev/null 2>&1 && break
    alive "${HOOKS[-1]}" || fail "witness.py ($name) exited: $(tail -c 400 "$d/serve.err")"
    sleep 0.01
  done
  HOOK_URL=$(jq -er .url "$d/serve.json") || fail "witness.py ($name) printed no url"
  HOOK_CA=$d/ca.pem
  HOOK_DIR=$d
}

anchored() { # SID
  local rc=0
  "$SALSA_BIN" recording verify "$1" --json --state-dir "${STATE:?}" >"$W/anchored.json" 2>"$W/anchored.err" \
    </dev/null || rc=$?
  ((rc == 0)) && jq -e '.state == "complete" and .anchored_segments == .segments' "$W/anchored.json" >/dev/null
}

status_of() { # NAME FILTER
  tcli status anchor status --json
  [[ $RC == 0 ]] || fail "salsa anchor status --json exited $RC: $(head -c 400 "$W/status.err")"
  jq -e --arg n "$1" ".witnesses[] | select(.name == \$n) | $2" "$W/status.out"
}

refuses() { # NAME STATE CONFIG PATTERN...
  local name=$1 state=$2 cfg=$3 rc=0 p
  shift 3
  timeout 15 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$state" --web-root "$REPO_ROOT/web/dist" \
    --config "$cfg" >"$W/$name.serve.out" 2>"$W/$name.serve.err" </dev/null || rc=$?
  [[ $rc != 0 && $rc != 124 ]] || fail "$name: salsa serve exited $rc; want it to refuse to start"
  if jq -e 'select(.event? == "listening")' "$W/$name.serve.out" >/dev/null 2>&1; then
    fail "$name: salsa serve listened before it failed"
  fi
  for p in "$@"; do
    grep -q -- "$p" "$W/$name.serve.err" || fail "$name: salsa serve's error doesn't match $p: $(tail -c 400 "$W/$name.serve.err")"
  done
}

restart() { # CONFIG
  salsa_stop || fail "salsa serve didn't stop cleanly"
  devserve "${STATE:?}" "$1"
}

cleanup17() {
  local p
  for p in "${HOOKS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${HOOKS[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup16
}
