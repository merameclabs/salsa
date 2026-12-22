#!/usr/bin/env bash
# The vision demo's environment: `just demo` starts it for people, and
# checks/32-vision-milestone-one-binary-end/demo.sh for the walk.
#
#   tools/demo-env.sh --bin SALSA --dev-bin SALSA_DEV --dir DIR --port PORT [--fresh] [--first-run]
#
# - With --first-run (`just demo-first-run`): nobody is granted a role, so salsa serve's
#   first run is open. The script prints the first-run line salsa serve wrote on stderr, then
#   `First run: …` as its last line. Everything else is as without it.
# - DIR must not exist, or be empty. With --fresh, a DIR this script made (it holds .salsa-demo)
#   is emptied first; any other non-empty DIR is refused (exit 2).
# - Test servers (salsa-dev testenv): an sshd for dev-ssh, prod-ssh and lab-ssh trusting salsa's
#   user CA, a VNC desktop, an RDP desktop and an OIDC provider (Dex, with alice@example.test).
# - Provisioning, through SALSA's CLI alone, into DIR/state, which starts empty: the user CA, the
#   four targets, the two desktops' passwords, alice's roles (ops and admin), bob's
#   (lab) and the demo agent's client. The config names [admin] roles = ["admin"].
# - DIR/connections.json (mode 0600): what an admin types in the app to add lab-ssh, lab-vnc and
#   lab-rdp: the sshd's address, user and host key pin, and each desktop's
#   address and credentials, its RDP certificate's pin included.
# - Then `SALSA serve` in login mode on 127.0.0.1:PORT as https://localhost:PORT, from the empty
#   DIR/run, with no --web-root: the binary serves the web client it carries.
# - Once it listens: DIR/demo.json, and the lines that say what runs, `Open …` last.
# - It runs until SIGINT or SIGTERM, then stops everything it started (TERM, then KILL after 5 s)
#   and exits 0. If salsa serve exits first, it stops the rest and exits 1. DIR stays.
#
# Passwords come from /dev/urandom, reach files only through printf (a builtin) and the vault only
# through stdin: none is ever a process's argument.
set -euo pipefail
# A command that ends the script under set -e names itself, so that no exit is silent.
trap 'rc=$?; echo "demo-env: line $LINENO: \"$BASH_COMMAND\" exited $rc" >&2' ERR

usage() {
  echo "usage: tools/demo-env.sh --bin SALSA --dev-bin SALSA_DEV --dir DIR --port PORT [--fresh] [--first-run]" >&2
  exit 2
}
die() {
  echo "demo-env: $*" >&2
  exit 2
}

SALSA="" DEV="" DIR="" PORT="" FRESH=0 FIRST_RUN=0
while (($# > 0)); do
  case $1 in
    --bin) SALSA=${2:-}; shift 2 || usage ;;
    --dev-bin) DEV=${2:-}; shift 2 || usage ;;
    --dir) DIR=${2:-}; shift 2 || usage ;;
    --port) PORT=${2:-}; shift 2 || usage ;;
    --fresh) FRESH=1; shift ;;
    --first-run) FIRST_RUN=1; shift ;;
    *) usage ;;
  esac
done
[[ -n $SALSA && -n $DEV && -n $DIR && -n $PORT ]] || usage
if ! [[ $PORT =~ ^[0-9]+$ ]] || ((PORT < 1 || PORT > 65535)); then die "--port $PORT isn't a port"; fi

# Absolute paths first: salsa serve runs from DIR/run, and `just demo` passes relative ones. -s
# keeps symlinks as given, so the paths are the ones the caller named.
SALSA=$(realpath -s -- "$SALSA")
DEV=$(realpath -s -- "$DEV")
DIR=$(realpath -m -s -- "$DIR")
[[ -x $SALSA && -f $SALSA ]] || die "$SALSA isn't an executable file"
[[ -x $DEV && -f $DEV ]] || die "$DEV isn't an executable file"
WEB=$("$SALSA" version </dev/null | sed -n 2p)
[[ $WEB == "web client: built in"* ]] ||
  die "$SALSA has no web client built in ($WEB): build it with just release"

# DIR: new, empty, or (with --fresh) one this script made.
if [[ -e $DIR || -L $DIR ]]; then
  [[ -d $DIR && ! -L $DIR ]] || die "$DIR isn't a directory"
  if [[ -n $(ls -A "$DIR") ]]; then
    if ((FRESH)) && [[ -f $DIR/.salsa-demo ]]; then
      find "$DIR" -mindepth 1 -maxdepth 1 -exec rm -rf -- {} +
    else
      die "$DIR isn't empty; --fresh empties only a directory demo-env made"
    fi
  fi
fi
mkdir -p "$DIR"
: >"$DIR/.salsa-demo"
mkdir -p "$DIR/run" "$DIR/logs"
mkdir -m 0700 "$DIR/state" "$DIR/testenv"
T=$DIR/testenv
STATE=$DIR/state
CONFIG=$DIR/salsa.toml
URL=https://localhost:$PORT

# Everything started, stopped together: TERM, then KILL after 5 s.
pids=()
# shellcheck disable=SC2329 # the traps call it
stop_all() {
  local p i
  for p in "${pids[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for ((i = 0; i < 50; i++)); do
    local left=0
    for p in "${pids[@]}"; do if kill -0 "$p" 2>/dev/null; then left=1; fi; done
    ((left)) || break
    sleep 0.1
  done
  for p in "${pids[@]}"; do kill -KILL "$p" 2>/dev/null || true; done
  for p in "${pids[@]}"; do wait "$p" 2>/dev/null || true; done
  pids=()
}
# shellcheck disable=SC2329 # the traps call it
on_signal() {
  stop_all
  exit 0
}
trap on_signal INT TERM
trap 'stop_all' EXIT

# start NAME ARGS…: `salsa-dev testenv NAME --json ARGS…` in the background, printing into
# $T/NAME.json.
declare -A pid
start() {
  local name=$1
  shift
  "$DEV" testenv "$name" --json "$@" >"$T/$name.json" 2>"$DIR/logs/$name.err" </dev/null &
  pid[$name]=$!
  pids+=($!)
}
# wait_json NAME: waits up to 90 s until $T/NAME.json holds a JSON line, or fails if its testenv
# exits.
wait_json() {
  local i
  for ((i = 0; i < 900; i++)); do
    if jq -e . "$T/$1.json" >/dev/null 2>&1; then return 0; fi
    kill -0 "${pid[$1]}" 2>/dev/null || {
      echo "demo-env: salsa-dev testenv $1 exited: $(tail -c 800 "$DIR/logs/$1.err")" >&2
      exit 1
    }
    sleep 0.1
  done
  echo "demo-env: salsa-dev testenv $1 printed nothing within 90 s" >&2
  exit 1
}
# A random password of N letters and digits, printed.
random_pw() {
  local raw
  raw=$(head -c 192 /dev/urandom | base64 -w 0 | tr -dc 'A-Za-z0-9')
  ((${#raw} >= $1)) || die "too few random characters"
  printf '%s\n' "${raw:0:$1}"
}

# The user CA, which the sshd trusts: `salsa ca show` makes it in the empty state directory.
"$SALSA" ca show --state-dir "$STATE" >"$T/user-ca.pub" </dev/null

# The test servers, in parallel.
start sshd --user-ca "$T/user-ca.pub" --target dev-ssh --target prod-ssh --target lab-ssh
vnc_pw=$(random_pw 8)
rdp_pw=$(random_pw 24)
(umask 077 && printf '%s\n' "$vnc_pw" >"$T/vnc-password" && printf '%s\n' "$rdp_pw" >"$T/rdp-password")
start vnc --password-file "$T/vnc-password"
start rdp --password-file "$T/rdp-password"
start idp --redirect-uri "$URL/auth/oidc/callback"
for name in sshd vnc rdp idp; do wait_json "$name"; done
j() { jq -r "$2" "$T/$1.json"; }

# Provisioning, in the operator guide's order, with salsa's CLI alone.
S=(--state-dir "$STATE")
for t in "dev-ssh" "prod-ssh prod"; do
  read -r name tag <<<"$t"
  "$SALSA" target add "$name" "${S[@]}" --host 127.0.0.1 --port "$(j sshd .port)" --user "$(j sshd .user)" \
    --host-key "$(j sshd .host_key_sha256)" --role ops ${tag:+--tag "$tag"} >/dev/null </dev/null
done
"$SALSA" target add dev-vnc "${S[@]}" --kind vnc --host 127.0.0.1 --port "$(j vnc .port)" \
  --password-ref dev-vnc-password --role ops >/dev/null </dev/null
"$SALSA" target add dev-rdp "${S[@]}" --kind rdp --host 127.0.0.1 --port "$(j rdp .port)" --user "$(j rdp .user)" \
  --password-ref dev-rdp-password --cert-sha256 "$(j rdp .cert_sha256)" --auth ntlm --role ops >/dev/null </dev/null
printf '%s\n' "$vnc_pw" | "$SALSA" secret set dev-vnc-password --target dev-vnc "${S[@]}" >/dev/null
printf '%s\n' "$rdp_pw" | "$SALSA" secret set dev-rdp-password --target dev-rdp "${S[@]}" >/dev/null
# What an admin types in the app: the passwords through printf alone, the file 0600. The
# values are letters, digits, a host name, a port and pins, which need no JSON escape.
(umask 077 && printf '{"ssh": {"host": "127.0.0.1", "port": %s, "user": "%s", "host_key_sha256": "%s"},\n "vnc": {"host": "127.0.0.1", "port": %s, "password": "%s"},\n "rdp": {"host": "127.0.0.1", "port": %s, "user": "%s", "password": "%s", "cert_sha256": "%s"}}\n' \
  "$(j sshd .port)" "$(j sshd .user)" "$(j sshd .host_key_sha256)" "$(j vnc .port)" "$vnc_pw" \
  "$(j rdp .port)" "$(j rdp .user)" "$rdp_pw" "$(j rdp .cert_sha256)" >"$DIR/connections.json")
jq -e . "$DIR/connections.json" >/dev/null || die "connections.json isn't JSON"
unset vnc_pw rdp_pw
if ((!FIRST_RUN)); then
  "$SALSA" user grant alice@example.test ops admin "${S[@]}" >/dev/null </dev/null
  "$SALSA" user grant bob@example.test lab "${S[@]}" >/dev/null </dev/null
fi
"$SALSA" client add demo-agent --redirect-uri http://127.0.0.1/callback --display-name "Demo agent" "${S[@]}" \
  >/dev/null </dev/null

# The config: the IdP, loopback targets, and the admins' role. Nothing else.
jq -r '"[oidc]\nissuer = \(.issuer | tojson)\nclient_id = \(.client_id | tojson)\nclient_secret_file = \(.client_secret_file | tojson)\nca_file = \(.ca_file | tojson)\n\n[dialer]\nallow_loopback = true\n\n[admin]\nroles = [\"admin\"]"' \
  "$T/idp.json" >"$CONFIG"

# salsa serve, from the empty DIR/run, with no other flag.
# Its logs are created here, so the first poll can't run before the background shell has opened
# them: jq on a missing file exits 2, which ends this script under set -e.
: >"$DIR/logs/salsa.out"
: >"$DIR/logs/salsa.err"
# A check that holds PORT for it (SALSA_HELD_PORT=PORT) hands it the sockets (tools/held_port.py).
held=()
[[ ${SALSA_HELD_PORT:-} != "$PORT" ]] ||
  held=(python3 -I "$(dirname "${BASH_SOURCE[0]}")/held_port.py" exec --port "$PORT" --unheld-ok --)
(cd "$DIR/run" && exec "${held[@]}" "$SALSA" serve --listen "127.0.0.1:$PORT" --public-url "$URL" --state-dir "$STATE" \
  --config "$CONFIG") >"$DIR/logs/salsa.out" 2>"$DIR/logs/salsa.err" </dev/null &
salsa=$!
pids+=("$salsa")
line=""
for ((i = 0; i < 600; i++)); do # up to 60 s
  line=$(jq -cR 'fromjson? | select(.event? == "listening")' "$DIR/logs/salsa.out" 2>/dev/null | head -n 1)
  [[ -n $line ]] && break
  kill -0 "$salsa" 2>/dev/null || {
    echo "demo-env: salsa serve exited before listening: $(tail -c 1500 "$DIR/logs/salsa.err")" >&2
    exit 1
  }
  sleep 0.1
done
[[ -n $line ]] || {
  echo "demo-env: salsa serve printed no startup line within 60 s" >&2
  exit 1
}

# demo.json, written whole, then the lines.
jq -n --arg url "$URL" --argjson port "$PORT" --arg dir "$DIR" --arg bin "$SALSA" \
  --argjson salsa "$(jq .pid <<<"$line")" \
  --slurpfile sshd "$T/sshd.json" --slurpfile vnc "$T/vnc.json" --slurpfile rdp "$T/rdp.json" \
  --slurpfile idp "$T/idp.json" '{
    url: $url, port: $port, dir: $dir, state_dir: ($dir + "/state"), config: ($dir + "/salsa.toml"),
    bin: $bin, ca: ($dir + "/state/tls/cert.pem"),
    user: {email: "alice@example.test", password: "password"},
    agent: {client_id: "demo-agent", name: "Demo agent", redirect_uri: "http://127.0.0.1/callback"},
    targets: [
      {name: "dev-ssh", kind: "ssh", tags: []},
      {name: "prod-ssh", kind: "ssh", tags: ["prod"]},
      {name: "dev-vnc", kind: "vnc", tags: [], display: $vnc[0].display, width: $vnc[0].width, height: $vnc[0].height},
      {name: "dev-rdp", kind: "rdp", tags: [], display: $rdp[0].display, width: $rdp[0].width, height: $rdp[0].height}
    ],
    pids: {salsa: $salsa, sshd: $sshd[0].pid, vnc: $vnc[0].pid, rdp: $rdp[0].pid, idp: $idp[0].pid}
  }' >"$DIR/demo.json.tmp"
mv "$DIR/demo.json.tmp" "$DIR/demo.json"
echo "demo: $DIR"
echo "state: $STATE (empty at the start; salsa's CLI filled it)"
echo "binary: $SALSA ($WEB; no --web-root)"
echo "targets: dev-ssh (ssh), prod-ssh (ssh, tagged prod), dev-vnc (vnc, Xvfb $(j vnc .display)), dev-rdp (rdp, Xvfb $(j rdp .display))"
echo "agent: Demo agent (client demo-agent, returning to http://127.0.0.1/callback)"
echo "connections: $DIR/connections.json (what an admin types in the app)"
if ((FIRST_RUN)); then
  # salsa serve writes its first-run line before its listening line, so it is there by now.
  first=$(grep -m 1 '^salsa serve: first run: ' "$DIR/logs/salsa.err" || true)
  [[ -n $first ]] || {
    echo "demo-env: salsa serve printed no first-run line: $(tail -c 1500 "$DIR/logs/salsa.err")" >&2
    exit 1
  }
  echo "$first"
  echo "First run: open the link above and make the admin; people sign in with Dex as alice@example.test (password: password)"
else
  echo "Open $URL and sign in as alice@example.test (password: password)"
fi

# Until a signal (on_signal exits 0), or until salsa serve exits (1).
rc=0
wait "$salsa" || rc=$?
echo "demo-env: salsa serve exited ($rc): $(tail -c 1500 "$DIR/logs/salsa.err")" >&2
exit 1
