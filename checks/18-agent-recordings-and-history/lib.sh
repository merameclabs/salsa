# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 18's helpers, on top of gate 17's (which bring 16, 15, 14, 13, 11, 10, 01 and 00's): agent
# sessions through agentrec.py, the lines endpoint, and the probe's scrollback.
#
#   C18                         this directory
#   ar ARGS...                  python3 -I agentrec.py ARGS…, with SALSA_STATE=$STATE
#   agent_serve NAME [TOML]     the test sshd (once), then salsa serve --dev with TOML (whole tables,
#                               first) and dev-ssh, whose sudo_path is gate 07's fake sudo, state in
#                               $W/NAME (gate 16's rec_serve); sets STATE, URL, SWP, LOG_FILE, AF,
#                               SPOOL (the target's job spool) and FAKE_DIR (the fake sudo's)
#   ar_open NAME [OPEN_KEY]     opens an agent session on dev-ssh; sets HANDLE and ASID (its session id)
#   ar_act NAME METHOD PATH [BODY]   one REST call through agentrec.py; its JSON in $W/NAME.json
#   ar_tool NAME TOOL ARGS      one MCP tools/call; its JSON in $W/NAME.json
#   arj NAME FILTER             $W/NAME.json through the jq FILTER (-e)
#   lines NAME ID QUERY [CURL ARGS...]   recording_lines: GET /api/v1/recordings/ID/lines?QUERY ($BASE,
#                               or $PUBLIC);
#                               the body in $W/NAME.lines.json, the status in HTTP_STATUS
#   gap_of NAME                 the newest gap of probe NAME, from its saved scrollback ($W/NAME/sb.json,
#                               the probe's `scrollback` step, written while the session is still
#                               open), whose marker that scrollback holds, as "FIRST COUNT BELOW":
#                               BELOW is the text of the line below the marker
#   audit_has ACTION SUBJECT DETAIL   `salsa audit list --json` has the entry, with DETAIL (JSON)
#   cleanup18                   the EXIT trap: gate 17's cleanup
source "$REPO_ROOT/checks/17-anchoring-and-the-audit-log/lib.sh"

C18=$REPO_ROOT/checks/18-agent-recordings-and-history
FAKE=$REPO_ROOT/checks/07-files-and-sudo/fake-sudo.sh

ar() { SALSA_STATE=${STATE:?} python3 -I "$C18/agentrec.py" "$@"; }

agent_serve() { # NAME [TOML]
  local name=$1
  [[ -n ${SSHD_PID:-} ]] || sshd_start
  sshd_allow dev-ssh
  {
    if [[ -n ${2:-} ]]; then printf '%s\n\n' "$2"; fi
    printf '[[target]]\nname = "dev-ssh"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\n' \
      "$SSHD_PORT" "$SSHD_USER"
    printf 'host_key_sha256 = "%s"\nsudo_path = "%s"\n' "$SSHD_HOSTKEY" "$FAKE"
  } >"$W/$name.toml"
  devserve "$W/$name" "$W/$name.toml"
  SPOOL=$SSHD_DIR/home/.salsa/jobs
  FAKE_DIR=$SSHD_DIR/home/.fake-sudo
}

ar_open() { # NAME [OPEN_KEY]
  ar open ${2:+"$2"} >"$W/$1.json" 2>"$W/$1.err" || fail "opening an agent session ($1): $(tail -c 400 "$W/$1.err")"
  HANDLE=$(jq -er .handle "$W/$1.json") || fail "ar open ($1) printed no handle"
  ASID=$(jq -er .session "$W/$1.json") || fail "ar open ($1) printed no session"
}

ar_act() { # NAME METHOD PATH [BODY]
  local name=$1
  shift
  ar act "$name" "$@" >"$W/$name.json" 2>"$W/$name.err" || fail "agentrec act $* failed: $(tail -c 400 "$W/$name.err")"
}

ar_tool() { # NAME TOOL ARGS
  ar tool "$1" "$2" "$3" >"$W/$1.json" 2>"$W/$1.err" || fail "agentrec tool $2 failed: $(tail -c 400 "$W/$1.err")"
}

arj() { jq -e "$2" "$W/$1.json"; }

lines() { # NAME ID QUERY [CURL ARGS...]
  local name=$1 id=$2 q=$3
  shift 3
  LAST="GET /api/v1/recordings/$id/lines?$q ($name)"
  HTTP_STATUS=$(curl -sS -k -o "$W/$name.lines.json" -w '%{http_code}' "$@" "${BASE:-$PUBLIC}/api/v1/recordings/$id/lines?$q") ||
    fail "curl $LAST failed"
}

gap_of() { # NAME
  python3 -I - "$W/$1/sb.json" <<'PY' || fail "probe $1: no gap whose marker its scrollback holds"
import json, re, sys
saved = json.load(open(sys.argv[1]))
gaps, lines = saved["gaps"], saved["lines"]
marker = re.compile(r"^--- (\d+) lines? skipped ---$")
marks = [(i, int(m.group(1))) for i, l in enumerate(lines) if (m := marker.match(l))]
if not gaps or not marks:
    sys.exit(f"{len(gaps)} gaps, {len(marks)} markers in the scrollback")
i, n = marks[-1]
first, count = gaps[-1]
if count != n:
    sys.exit(f"the newest marker stands for {n} lines, the newest gap for {count}")
if i + 1 >= len(lines):
    sys.exit("nothing below the newest marker")
print(first, count, lines[i + 1])
PY
}

audit_has() { # ACTION SUBJECT DETAIL
  tcli audit audit list --json --limit 0
  [[ $RC == 0 ]] || fail "salsa audit list --json exited $RC: $(head -c 400 "$W/audit.err")"
  jq -e --arg a "$1" --arg s "$2" --argjson d "$3" \
    'any(.entries[]; .action == $a and .subject == $s and .detail == $d)' "$W/audit.out" >/dev/null
}

cleanup18() { cleanup17; }
