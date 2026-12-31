#!/usr/bin/env bash
# The local demo of computer use (`just demo-local`): Salsa on this machine, with three targets
# that are this machine, so that a person can give an agent a task on a terminal and a desktop
# without AWS, root or Docker. README.md, "Development", says how a person uses it.
#
#   tools/demo-local/demo-local.sh --bin SALSA --dev-bin SALSA_DEV --dir DIR --port PORT [--confirm]
#   tools/demo-local/demo-local.sh --check --dir DIR [--confirm]
#
# `--check` (the recipe's, before it builds) starts nothing: it says so and exits 3 when a run
# holds DIR's lock, and refuses flags that aren't these (exit 2).
#
# - self-ssh: a shell as you, on this machine: `salsa-dev testenv sshd`, an unprivileged OpenSSH
#   sshd on 127.0.0.1 that trusts only this demo's user CA (no password, nothing to install).
# - self-vnc and self-rdp: one desktop of the demo's own, never your screen, reached two ways:
#   `salsa-dev testenv rdp --vnc-password-file` (Xvfb, an xterm, FreeRDP's shadow server and
#   x11vnc on the same display), with a window manager (jwm, from the flake's pinned nixpkgs) and a
#   browser (the dev shell's Chromium, Playwright's) on it.
# - What narrows an agent's reach: each target runs in a home of the demo's own (DIR/home: HOME
#   and the working directory) with a clean environment (none of your variables, so no API key
#   in it), and listens on 127.0.0.1 alone. It still runs as you: your files and your network are
#   within its reach. `--confirm` tags the three targets prod, so that the built-in policy holds
#   an agent's commands, file writes, pointer and keys for the person's confirmation.
# - Salsa: `SALSA serve --dev` on 127.0.0.1:PORT (no sign-in: the browser is the dev user, an
#   admin), from DIR/state, which starts empty each run, with the web client SALSA carries.
# - DIR must be new, empty, or one this script made (it holds .salsa-demo-local): each run empties
#   it first, all but its lock. While a run holds the lock (DIR/demo-local.pid), a second one
#   says so and exits 3, leaving the first alone. A lock whose process is gone (killed with
#   SIGKILL) is taken over, and what that run left running is stopped first.
# - model providers, from the keys it finds: each vendor's own variables, ANTHROPIC_API_KEY,
#   OPENAI_API_KEY and GEMINI_API_KEY (with PREFIX_BASE_URL, PREFIX_MODEL and PREFIX_CA_FILE beside
#   each), in its environment or as NAME=value lines in ${XDG_CONFIG_HOME:-~/.config}/salsa/providers.env, a file
#   only its owner may read (another's, or one others may read, is refused by name and not read),
#   read as a shell reads them (providers-env.sh).
#   The environment wins over the file, variable by variable. A key of a kind the runner speaks
#   (`salsa provider kinds`) becomes the provider of that kind's name, set up with `salsa provider
#   set` (the key on its stdin) before Salsa starts; one it doesn't speak yet is said, and left.
#   Without a base URL or a model: the vendor's own address, and the model VENDORS names (below).
#   PREFIX_CA_FILE names a PEM file of CA certificates the provider trusts beside the web PKI's
#   (a gateway behind a private CA): those of them the web PKI doesn't already hold, so that a
#   system's bundle works (ANTHROPIC_CA_FILE=$SSL_CERT_FILE).
#   The keys are read first, then dropped from this script's environment, so that nothing it
#   starts (Salsa, a target) has one: they are never an argument, a log's line or printed.
# - Once Salsa listens: DIR/demo.json, then the lines that say what runs, `Open URL` last.
# - It runs until SIGINT, SIGTERM or SIGHUP, then stops everything it started (each in a process group of
#   its own: TERM, then KILL after 5 s), and every process marked SALSA_DEMO_LOCAL=DIR (what those
#   started: a program opened from the desktop's bar, one an agent left running), and exits 0. If something it started exits first, it stops
#   the rest and exits 1.
#
# Passwords come from /dev/urandom, reach files only through printf (a builtin) and the vault only
# through stdin: none is ever a process's argument.
set -euo pipefail
trap 'rc=$?; echo "demo-local: line $LINENO: \"$BASH_COMMAND\" exited $rc" >&2' ERR

# usage [FLAG]: the recipe's usage (a person types `just demo-local …`), then the script's.
usage() {
  if [[ -n ${1:-} ]]; then echo "demo-local: no such flag: $1" >&2; fi
  echo "usage: just demo-local [--confirm]" >&2
  echo "  (the script: tools/demo-local/demo-local.sh --bin SALSA --dev-bin SALSA_DEV --dir DIR --port PORT [--confirm])" >&2
  exit 2
}
die() {
  echo "demo-local: $*" >&2
  exit 2
}

SALSA="" DEV="" DIR="" PORT="" CONFIRM=0 CHECK=0
while (($# > 0)); do
  case $1 in
    --check) CHECK=1; shift ;;
    --bin) SALSA=${2:-}; shift 2 || usage ;;
    --dev-bin) DEV=${2:-}; shift 2 || usage ;;
    --dir) DIR=${2:-}; shift 2 || usage ;;
    --port) PORT=${2:-}; shift 2 || usage ;;
    --confirm) CONFIRM=1; shift ;;
    *) usage "$1" ;;
  esac
done
# running_other: prints the pid of a live run that holds DIR's lock, if one does.
running_other() {
  local other
  other=$(cat "$DIR/demo-local.pid" 2>/dev/null || true)
  if [[ $other =~ ^[0-9]+$ ]] && [[ $other != "$$" ]] && kill -0 "$other" 2>/dev/null &&
    [[ $(tr '\0' ' ' <"/proc/$other/cmdline" 2>/dev/null) == *demo-local* ]]; then
    printf '%s\n' "$other"
  fi
}
# already_running PID: says so, and exits 3.
already_running() {
  local url
  url=$(jq -r '.url // empty' "$DIR/demo.json" 2>/dev/null || true)
  echo "demo-local: already running (pid $1)${url:+ at $url}, from $DIR. Stop it first (Ctrl-C where it runs, or kill -INT $1); this run leaves it alone." >&2
  exit 3
}
if ((CHECK)); then
  [[ -n $DIR ]] || usage
  other=$(running_other)
  if [[ -n $other ]]; then already_running "$other"; fi
  exit 0
fi
[[ -n $SALSA && -n $DEV && -n $DIR && -n $PORT ]] || usage
if ! [[ $PORT =~ ^[0-9]+$ ]] || ((PORT < 1 || PORT > 65535)); then die "--port $PORT isn't a port"; fi
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
SALSA=$(realpath -s -- "$SALSA")
DEV=$(realpath -s -- "$DEV")
DIR=$(realpath -m -s -- "$DIR")
[[ -x $SALSA && -f $SALSA ]] || die "$SALSA isn't an executable file"
[[ -x $DEV && -f $DEV ]] || die "$DEV isn't an executable file"
WEB=$("$SALSA" version </dev/null | sed -n 2p)
[[ $WEB == "web client: built in"* ]] || die "$SALSA has no web client built in ($WEB): build it with just release"
for tool in sshd Xvfb x11vnc xterm xdotool freerdp-shadow-cli jq nix; do
  command -v "$tool" >/dev/null || die "$tool isn't on PATH: run it in the dev shell (nix develop, or direnv)"
done
chromes=("${PLAYWRIGHT_BROWSERS_PATH:-/nonexistent}"/chromium-*/chrome-linux*/chrome)
CHROME=${chromes[0]}
[[ -x $CHROME ]] || die "no Chromium under \$PLAYWRIGHT_BROWSERS_PATH: run it in the dev shell"

# The vendors whose keys it looks for: the kind (a provider of that name), the prefix of its
# variables (PREFIX_API_KEY, PREFIX_BASE_URL, PREFIX_MODEL), and the model it asks for when none is
# given: for each, the vendor's best for computer use when this was written. Change it here.
VENDORS=("anthropic ANTHROPIC claude-opus-5-5" "openai OPENAI gpt-6.2-sol" "gemini GEMINI gemini-3.8-flash")
PROVIDERS_FILE=${XDG_CONFIG_HOME:-$HOME/.config}
PROVIDERS_FILE=${PROVIDERS_FILE%/}/salsa/providers.env
declare -A FROM_FILE=()
providers_note=""
# The reader of the file, read_providers_file: its own file, so that checks/demo-local/providers-env.sh
# tries its lines without a demo.
# shellcheck source=providers-env.sh
source "$HERE/providers-env.sh"
read_providers_file
# found: one entry a key found, "KIND PREFIX MODEL": its key in key[KIND], where it came from in
# key_from[KIND], its base URL (or none) in base[KIND], its CA file (or none) in ca[KIND] and its
# variable and where it came from in ca_from[KIND]; the model's, the base URL's and the CA file's
# variable and where it came from, when one was given, in given[KIND] (for a refusal's line).
found=()
declare -A key=() key_from=() base=() given=() ca=() ca_from=()
# given_where PREFIX_NAME: where that variable is, "in the environment" or "in FILE", or nothing.
given_where() {
  if [[ -n ${!1:-} ]]; then
    echo "in the environment"
  elif [[ -n ${FROM_FILE[$1]:-} ]]; then
    echo "in $PROVIDERS_FILE"
  fi
}
for v in "${VENDORS[@]}"; do
  read -r kind prefix model <<<"$v"
  var=${prefix}_API_KEY
  if [[ -n ${!var:-} ]]; then
    key[$kind]=${!var}
    key_from[$kind]="$var in the environment"
  elif [[ -n ${FROM_FILE[$var]:-} ]]; then
    key[$kind]=${FROM_FILE[$var]}
    key_from[$kind]="$var in $PROVIDERS_FILE"
  else
    continue
  fi
  given[$kind]=""
  for var in "${prefix}_MODEL" "${prefix}_BASE_URL" "${prefix}_CA_FILE"; do
    w=$(given_where "$var")
    if [[ -n $w ]]; then given[$kind]+=", $var $w"; fi
  done
  var=${prefix}_MODEL
  model=${!var:-${FROM_FILE[$var]:-$model}}
  var=${prefix}_BASE_URL
  base[$kind]=${!var:-${FROM_FILE[$var]:-}}
  var=${prefix}_CA_FILE
  ca[$kind]=${!var:-${FROM_FILE[$var]:-}}
  if [[ -n ${ca[$kind]} ]]; then ca_from[$kind]="$var $(given_where "$var")"; fi
  found+=("$kind $prefix $model")
done
# The keys leave the environment: nothing this script starts has one.
for v in "${VENDORS[@]}"; do
  read -r _ prefix _ <<<"$v"
  unset "${prefix}_API_KEY"
done
FROM_FILE=()

# marked: the processes marked SALSA_DEMO_LOCAL=DIR, which only this demo's processes are, one a
# line. Each process the demo starts has the mark, and what those start inherit it: a program
# opened from the desktop's bar, one an agent left running in a self-ssh session (its sshd passes
# the mark on with --session-env).
marked() {
  grep -lzxF "SALSA_DEMO_LOCAL=$DIR" /proc/[0-9]*/environ 2>/dev/null | cut -d/ -f3 | grep -vxF -e "$$" -e "$BASHPID" || true
}
# stop_marked: stops the marked processes, TERM then KILL after 5 s.
stop_marked() {
  local left p i alive
  mapfile -t left < <(marked)
  ((${#left[@]} > 0)) || return 0
  kill -TERM "${left[@]}" 2>/dev/null || true
  for ((i = 0; i < 50; i++)); do
    alive=0
    for p in "${left[@]}"; do if kill -0 "$p" 2>/dev/null; then alive=1; fi; done
    ((alive)) || break
    sleep 0.1
  done
  kill -KILL "${left[@]}" 2>/dev/null || true
}

# The lock: DIR/demo-local.pid, made with noclobber (O_EXCL), so that of two runs one has it.
mkdir -p "$DIR"
LOCK=$DIR/demo-local.pid
take_lock() {
  (set -C && printf '%s\n' "$$" >"$LOCK") 2>/dev/null
}
if ! take_lock; then
  other=$(running_other)
  if [[ -n $other ]]; then already_running "$other"; fi
  # The process that held it is gone (killed, so it stopped nothing): its lock is stale, and
  # what it started may still run. Those processes are marked: they are stopped, so that their
  # ports and their files are free.
  rm -f "$LOCK"
  take_lock || die "another demo-local took $LOCK just now"
  mapfile -t left < <(marked)
  if ((${#left[@]} > 0)); then
    echo "demo-local: an earlier run from $DIR was killed; stopping the ${#left[@]} processes it left" >&2
    stop_marked
  fi
fi
# A port taken by something else is named before anything starts.
if (exec 3<>"/dev/tcp/127.0.0.1/$PORT") 2>/dev/null; then
  rm -f "$LOCK"
  die "port $PORT on 127.0.0.1 is in use by another program"
fi

# DIR: emptied, but for the lock, when this script made it; refused otherwise.
if [[ -n $(find "$DIR" -mindepth 1 -maxdepth 1 ! -name demo-local.pid -print -quit) ]]; then
  if [[ -f $DIR/.salsa-demo-local ]]; then
    find "$DIR" -mindepth 1 -maxdepth 1 ! -name demo-local.pid -exec rm -rf -- {} +
  else
    rm -f "$LOCK"
    die "$DIR isn't empty, and isn't a directory demo-local made"
  fi
fi
: >"$DIR/.salsa-demo-local"
# Only you read what it holds: its logs, the testenvs' files and the targets' home.
chmod 0700 "$DIR"
mkdir -p "$DIR/logs" "$DIR/bin" "$DIR/run"
mkdir -m 0700 "$DIR/state" "$DIR/testenv" "$DIR/home"
T=$DIR/testenv
STATE=$DIR/state
HOMEDIR=$DIR/home
CONFIG=$DIR/salsa.toml
URL=https://127.0.0.1:$PORT
ME=$(id -un)

# Everything started, each in a process group of its own, so that stopping one stops all it started
# (Chromium's helpers too). The groups are stopped together: TERM, then KILL after 5 s.
# Job control (set -m) is on only while a background job starts (that gives it its group): with it
# on, a command in the foreground (a sleep, nix build) would take the terminal, and a Ctrl-C would
# reach that command alone rather than this script and its trap.
pids=()
# shellcheck disable=SC2329 # the traps call it
stop_all() {
  local p i left
  for p in "${pids[@]}"; do kill -TERM -- "-$p" 2>/dev/null || true; done
  for ((i = 0; i < 50; i++)); do
    left=0
    for p in "${pids[@]}"; do if kill -0 -- "-$p" 2>/dev/null; then left=1; fi; done
    ((left)) || break
    sleep 0.1
  done
  for p in "${pids[@]}"; do kill -KILL -- "-$p" 2>/dev/null || true; done
  for p in "${pids[@]}"; do wait "$p" 2>/dev/null || true; done
  pids=()
  # What isn't in those groups: a program opened from the desktop's bar (the window manager starts
  # each in a session of its own), or one an agent left running in a session.
  stop_marked
  # The lock goes last, and only this run's.
  if [[ $(cat "$LOCK" 2>/dev/null || true) == "$$" ]]; then rm -f "$LOCK"; fi
}
# shellcheck disable=SC2329 # the traps call it
on_signal() {
  trap '' INT TERM
  stop_all
  exit 0
}
trap on_signal INT TERM HUP
trap 'stop_all' EXIT

# What the targets' programs get: a clean environment, which names the demo's home and its own
# bin first on PATH. Of yours, only what programs need to find their files.
CLEAN=(env -i "HOME=$HOMEDIR" "USER=$ME" "LOGNAME=$ME" "PATH=$DIR/bin:$PATH" "LANG=C.UTF-8"
  "TERM=xterm-256color" "SHELL=$(command -v bash)" "SALSA_DEMO_LOCAL=$DIR")
for v in TZ TZDIR LOCALE_ARCHIVE FONTCONFIG_FILE FONTCONFIG_PATH XDG_DATA_DIRS SSL_CERT_FILE NIX_SSL_CERT_FILE; do
  if [[ -n ${!v:-} ]]; then CLEAN+=("$v=${!v}"); fi
done

# start NAME CMD…: CMD in the background, in the clean environment and the demo's home, with its
# output in logs/.
declare -A pid
start() {
  local name=$1
  shift
  set -m
  (cd "$HOMEDIR" && exec "${CLEAN[@]}" "$@") >"$DIR/logs/$name.out" 2>"$DIR/logs/$name.err" </dev/null &
  pid[$name]=$!
  set +m
  pids+=("${pid[$name]}")
}
# wait_json NAME: waits up to 90 s until logs/NAME.out holds a JSON line, or fails if NAME exits.
wait_json() {
  local i
  for ((i = 0; i < 900; i++)); do
    if jq -e . "$DIR/logs/$1.out" >/dev/null 2>&1; then
      cp "$DIR/logs/$1.out" "$T/$1.json"
      return 0
    fi
    kill -0 "${pid[$1]}" 2>/dev/null || {
      echo "demo-local: $1 exited: $(tail -c 800 "$DIR/logs/$1.err")" >&2
      exit 1
    }
    sleep 0.1
  done
  echo "demo-local: $1 printed nothing within 90 s" >&2
  exit 1
}
random_pw() {
  local raw
  raw=$(head -c 192 /dev/urandom | base64 -w 0 | tr -dc 'A-Za-z0-9')
  ((${#raw} >= $1)) || die "too few random characters"
  printf '%s\n' "${raw:0:$1}"
}

# The window manager: jwm from the flake's pinned nixpkgs (as tools/harness/desk fetches its tools),
# with a patch so that a click on the bar opens what it names however fast its release follows
# (jwm.nix): built once (some seconds), then a store path. That path is kept as a link (a GC root)
# in ${XDG_CACHE_HOME:-~/.cache}/salsa-demo-local, named by a hash of what decides it (flake.lock,
# jwm.nix, the patch, the machine): asking nix again costs 1.5 s a start even when nothing is built.
JWM_KEY=$(cat "$REPO/flake.lock" "$HERE/jwm.nix" "$HERE/jwm-tray-click.patch" <(uname -m) | sha256sum | cut -c1-32)
JWM_CACHE=${XDG_CACHE_HOME:-$HOME/.cache}
JWM_LINK=${JWM_CACHE%/}/salsa-demo-local/jwm-$JWM_KEY
if [[ ! -x $JWM_LINK/bin/jwm ]]; then
  mkdir -p "$(dirname "$JWM_LINK")"
  NIXPKGS=$(nix eval --raw --inputs-from "$REPO" nixpkgs#path 2>"$DIR/logs/nix.err") ||
    die "nix eval nixpkgs#path failed: $(tail -c 800 "$DIR/logs/nix.err")"
  nix build --impure --out-link "$JWM_LINK" -f "$HERE/jwm.nix" --arg nixpkgs "$NIXPKGS" 2>"$DIR/logs/nix.err" ||
    die "building the window manager ($HERE/jwm.nix) failed: $(tail -c 800 "$DIR/logs/nix.err")"
fi
JWM=$(readlink -f "$JWM_LINK")/bin/jwm
[[ -x $JWM ]] || die "nixpkgs#jwm has no bin/jwm"

# The desktop's programs, on the targets' PATH: `chromium` opens the browser.
printf '#!/bin/sh\n# The local demo'"'"'s browser: the dev shell'"'"'s Chromium, with a profile in the demo'"'"'s home.\nexec %q --user-data-dir="$HOME/.config/chromium" --no-first-run --no-default-browser-check --password-store=basic --ozone-platform=x11 --disable-gpu "$@"\n' \
  "$CHROME" >"$DIR/bin/chromium"
chmod 0755 "$DIR/bin/chromium"
sed "s|@HOST@|$(uname -n)|g; s|@USER@|$ME|g; s|@HOME@|$HOMEDIR|g" "$HERE/welcome.html" >"$HOMEDIR/welcome.html"
cp "$HERE/jwmrc" "$HOMEDIR/.jwmrc"

# The user CA, which the sshd trusts: `salsa ca show` makes it in the empty state directory.
"$SALSA" ca show --state-dir "$STATE" >"$T/user-ca.pub" </dev/null

# The two testenvs, side by side.
vnc_pw=$(random_pw 8)
rdp_pw=$(random_pw 24)
(umask 077 && printf '%s\n' "$vnc_pw" >"$T/vnc-password" && printf '%s\n' "$rdp_pw" >"$T/rdp-password")
start sshd "$DEV" testenv sshd --json --user-ca "$T/user-ca.pub" --target self-ssh --home "$HOMEDIR" \
  --session-env "SALSA_DEMO_LOCAL=$DIR"
start desktop "$DEV" testenv rdp --json --password-file "$T/rdp-password" --vnc-password-file "$T/vnc-password" \
  --home "$HOMEDIR"
wait_json sshd
wait_json desktop
j() { jq -r "$2" "$T/$1.json"; }
DISPLAY_N=$(j desktop .display)

# The desktop's window manager and browser. The xterm the testenv started is at its top left;
# the browser opens the demo's page beside it.
start jwm env "DISPLAY=$DISPLAY_N" "$JWM"
start browser env "DISPLAY=$DISPLAY_N" "$DIR/bin/chromium" --window-position=330,70 --window-size=680,620 \
  "file://$HOMEDIR/welcome.html"

# The browser's window, before anything else: it takes the focus when it shows, and a click in the
# terminal before then would leave an agent's keys to the browser.
for ((i = 0; i < 600; i++)); do # up to 60 s
  if DISPLAY=$DISPLAY_N xdotool search --onlyvisible --name "local demo" >/dev/null 2>&1; then break; fi
  sleep 0.1
done
if ((i == 600)); then
  echo "demo-local: the browser's window didn't show within 60 s ($DIR/logs/browser.err); the desktop goes on without it" >&2
fi

# The config: three [[target]] tables (salsa serve --dev provisions the inventory from them).
TAGS=""
if ((CONFIRM)); then TAGS='tags = ["prod"]'; fi
{
  jq -r --arg tags "$TAGS" '"[[target]]\nname = \"self-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = \(.port)\nuser = \(.user | tojson)\nhost_key_sha256 = \(.host_key_sha256 | tojson)\n\($tags)"' "$T/sshd.json"
  jq -r --arg tags "$TAGS" '"\n[[target]]\nname = \"self-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = \(.vnc_port)\npassword_ref = \"self-vnc-password\"\n\($tags)"' "$T/desktop.json"
  jq -r --arg tags "$TAGS" '"\n[[target]]\nname = \"self-rdp\"\nkind = \"rdp\"\nhost = \"127.0.0.1\"\nport = \(.port)\nuser = \(.user | tojson)\npassword_ref = \"self-rdp-password\"\nauth = \"ntlm\"\ncert_sha256 = \(.cert_sha256 | tojson)\n\($tags)"' "$T/desktop.json"
} >"$CONFIG"
printf '%s\n' "$vnc_pw" | "$SALSA" secret set self-vnc-password --target self-vnc --state-dir "$STATE" >/dev/null
printf '%s\n' "$rdp_pw" | "$SALSA" secret set self-rdp-password --target self-rdp --state-dir "$STATE" >/dev/null
unset vnc_pw rdp_pw

# The providers, from the keys found: those of a kind the runner speaks, each through salsa
# provider set with its key on stdin (printf is a builtin: the key is no process's argument).
mapfile -t spoken < <("$SALSA" provider kinds </dev/null)
provider_lines=()
for f in "${found[@]}"; do
  read -r kind prefix model <<<"$f"
  # A word of the list, with no pipe: under pipefail, `printf … | grep -q` fails when grep has its
  # match and exits before printf has written the rest (SIGPIPE), and said anthropic wasn't spoken.
  if [[ " ${spoken[*]} " != *" $kind "* ]]; then
    provider_lines+=("${prefix}_API_KEY found (${key_from[$kind]}): no provider set up, since Salsa's agent runner doesn't speak $kind yet (it speaks ${spoken[*]})")
    continue
  fi
  args=(provider set "$kind" --kind "$kind" --model "$model" --state-dir "$STATE")
  if [[ -n ${base[$kind]} ]]; then args+=(--base-url "${base[$kind]}"); fi
  if [[ -n ${ca[$kind]} ]]; then args+=(--ca-file "${ca[$kind]}"); fi
  if printf '%s\n' "${key[$kind]}" | "$SALSA" "${args[@]}" >/dev/null 2>"$DIR/logs/provider-$kind.err"; then
    # Its base URL and how many CA certificates it kept: "URL N".
    url=$("$SALSA" provider list --json --state-dir "$STATE" </dev/null |
      jq -r --arg k "$kind" '.providers[] | select(.name == $k) | "\(.base_url) \(.ca_sha256 | length)"')
    n=${url##* } url=${url% *}
    trust=""
    if [[ -n ${ca[$kind]} ]]; then
      if ((n == 0)); then
        trust=", no CA certificate of ${ca[$kind]} (${ca_from[$kind]}) kept: the web PKI already trusts them all"
      else
        trust=", trusting $n CA certificate$( ((n == 1)) || echo s) of ${ca[$kind]} (${ca_from[$kind]})"
      fi
    fi
    provider_lines+=("Provider $kind: model $model, base URL $url, its key from ${key_from[$kind]}$trust")
  else
    # The CLI's refusal of --ca-file FILE is said as the variable the person gave it by.
    why=$(sed 's/^salsa provider: //' "$DIR/logs/provider-$kind.err" | head -c 600)
    if [[ $why == "--ca-file ${ca[$kind]}:"* ]]; then why="${prefix}_CA_FILE ${why#--ca-file }"; fi
    provider_lines+=("${prefix}_API_KEY found (${key_from[$kind]}${given[$kind]}): no provider set up: $why")
  fi
done
key=()
# The providers set up, for demo.json and the Agents line.
providers=$("$SALSA" provider list --json --state-dir "$STATE" </dev/null | jq -c '[.providers[] | {name, kind, model, base_url}]')

# salsa serve --dev, from the empty DIR/run, with the web client it carries. Not in the clean
# environment: it is Salsa, not a target (and its runner reaches the providers set up in the app).
: >"$DIR/logs/salsa.out"
: >"$DIR/logs/salsa.err"
set -m
# A check that holds PORT for it (SALSA_HELD_PORT=PORT) hands it the sockets (tools/held_port.py).
held=()
[[ ${SALSA_HELD_PORT:-} != "$PORT" ]] || held=(python3 -I "$REPO/tools/held_port.py" exec --port "$PORT" --unheld-ok --)
(cd "$DIR/run" && exec env "SALSA_DEMO_LOCAL=$DIR" "${held[@]}" "$SALSA" serve --dev --listen "127.0.0.1:$PORT" \
  --state-dir "$STATE" --config "$CONFIG") >"$DIR/logs/salsa.out" 2>"$DIR/logs/salsa.err" </dev/null &
salsa=$!
set +m
pids+=("$salsa")
line=""
for ((i = 0; i < 600; i++)); do # up to 60 s
  line=$(jq -cR 'fromjson? | select(.event? == "listening")' "$DIR/logs/salsa.out" 2>/dev/null | head -n 1)
  [[ -n $line ]] && break
  kill -0 "$salsa" 2>/dev/null || {
    echo "demo-local: salsa serve exited before listening: $(tail -c 1500 "$DIR/logs/salsa.err")" >&2
    exit 1
  }
  sleep 0.1
done
[[ -n $line ]] || {
  echo "demo-local: salsa serve printed no startup line within 60 s" >&2
  exit 1
}

jq -n --arg url "$URL" --argjson port "$PORT" --arg dir "$DIR" --arg bin "$SALSA" --arg home "$HOMEDIR" \
  --arg user "$ME" --argjson confirm "$CONFIRM" --argjson salsa "$(jq .pid <<<"$line")" \
  --argjson pid "$$" --argjson jwm "${pid[jwm]}" --argjson browser "${pid[browser]}" \
  --slurpfile sshd "$T/sshd.json" --slurpfile desktop "$T/desktop.json" \
  --argjson providers "$providers" '{
    url: $url, port: $port, dir: $dir, state_dir: ($dir + "/state"), config: ($dir + "/salsa.toml"),
    bin: $bin, home: $home, user: $user, confirm: ($confirm == 1), providers: $providers,
    display: $desktop[0].display, width: $desktop[0].width, height: $desktop[0].height,
    targets: [
      {name: "self-ssh", kind: "ssh", tags: (if $confirm == 1 then ["prod"] else [] end)},
      {name: "self-vnc", kind: "vnc", tags: (if $confirm == 1 then ["prod"] else [] end)},
      {name: "self-rdp", kind: "rdp", tags: (if $confirm == 1 then ["prod"] else [] end)}
    ],
    pids: {demo: $pid, salsa: $salsa, sshd: $sshd[0].pid, desktop: $desktop[0].pid, jwm: $jwm, browser: $browser}
  }' >"$DIR/demo.json.tmp"
mv "$DIR/demo.json.tmp" "$DIR/demo.json"

echo "demo-local: $DIR (Salsa's state: $STATE, empty at the start)"
echo "targets: self-ssh, a shell as $ME on this machine; self-vnc and self-rdp, one desktop of the demo's own (X display $DISPLAY_N, $(j desktop .width)x$(j desktop .height), not your screen) with a window manager, a terminal and a browser, over VNC and over RDP"
echo "What an agent reaches: these run as you ($ME) on this machine, so your files and your network are within its reach. They start in a home of their own ($HOMEDIR) with none of your environment's variables, and listen on 127.0.0.1 alone."
if ((CONFIRM)); then
  echo "--confirm: the three targets are tagged prod, so an agent's commands, file writes, pointer and keys wait for your Confirm in the app."
else
  echo "Nothing an agent does here waits for you: just demo-local --confirm holds each of its actions for your Confirm."
fi
if [[ -n $providers_note ]]; then echo "demo-local: $providers_note" >&2; fi
for l in "${provider_lines[@]}"; do echo "$l"; done
if jq -e 'length > 0' <<<"$providers" >/dev/null; then
  echo "Agents: Agent on a target gives an agent a task, on a provider above (Agents, Model providers has them)."
else
  echo "Agents: no model provider. Put ANTHROPIC_API_KEY (or OPENAI_API_KEY, or GEMINI_API_KEY) in the environment of just demo-local, or as a line ANTHROPIC_API_KEY=… in $PROVIDERS_FILE (yours alone: chmod 600), and start it again; or set one up under Agents, Model providers. Then Agent on a target gives an agent a task."
fi
echo "From another computer: ssh -N -L $PORT:127.0.0.1:$PORT $ME@$(uname -n), then open the link there."
echo "Ctrl-C stops everything."
echo "Open $URL"

# Until a signal (on_signal exits 0), or until Salsa or a testenv exits (1). The window manager
# and the browser are the person's to close.
pid[salsa]=$salsa
rc=0
wait -n "$salsa" "${pid[sshd]}" "${pid[desktop]}" || rc=$?
for name in salsa sshd desktop; do
  if ! kill -0 "${pid[$name]}" 2>/dev/null; then
    echo "demo-local: $name exited ($rc): $(tail -c 1500 "$DIR/logs/$name.err")" >&2
    break
  fi
done
exit 1
