#!/bin/sh
# Salsa's quick start (README.md, "Quick start"): Salsa on this machine, from nothing, for the
# person at it. Run it as
#
#   curl -fsSL https://github.com/merameclabs/salsa/releases/latest/download/quick-start.sh | sh
#
# It downloads Salsa's one binary into ~/.salsa, starts `salsa serve` on http://localhost:8443
# (127.0.0.1 alone) and prints the first-run link, with what to type for a first connection to this
# machine's own SSH server. It runs until Ctrl-C. Run it again to update Salsa and start it again,
# once it has stopped: what it made (the state, the config) is kept. A run while Salsa runs from the same SALSA_HOME, or while
# anything listens on the port, stops before it touches anything, and says so. (A Salsa that runs as
# the service below is the exception: a run updates it and starts it again.)
#
# - Needs: Linux on aarch64 or x86_64 (with AVX2) with glibc 2.39 or newer (Ubuntu 24.04, Debian
#   13, Fedora 40 and later), and curl, tar and sha256sum. On Ubuntu, sudo once: AppArmor keeps programs
#   from the user namespaces each Salsa session sandboxes itself in, and a profile lets this
#   binary alone use them (docs/guides/operator.md, "The release binary").
# - SALSA_HOME (default ~/.salsa) is where everything goes: bin/ and lib/ (the binary),
#   share/salsa-client/ (the Salsa client's builds, for computers that enrol), LICENSE,
#   NOTICE, THIRD-PARTY-NOTICES and licences/ (its licence, and those of the works of others it
#   carries and of the libraries of lib/), salsa.toml, state/ (salsa serve's state directory), salsa.log (its log), serve.json (its
#   listening line), quick-start.lock (held while a run is going) and, as a service, its unit and
#   salsa.log.1 (the log before: of the start before, or this one's older part, once salsa.log
#   reaches 10 MB) and before/ (the program that the last update replaced). SALSA_PORT (default 8443)
#   is the port. SALSA_DOWNLOAD is where the files come from (tools/quick-start/bundle.sh sets
#   its default).
# - SALSA_PUBLIC_URL=https://NAME[:PORT] opens it to your other computers and your phone
#   (docs/guides/operator.md, "From the quick start to your other computers"): it then listens on
#   every address, over HTTPS alone, with the certificate of salsa.toml's [tls], or Let's Encrypt's
#   (SALSA_ACME=letsencrypt), or else one it makes for NAME in tls/, with the authority to trust. It
#   keeps to that on later runs (the file public-url), until SALSA_PUBLIC_URL=http://localhost:8443
#   takes it back. Passkeys are bound to the name, so a run that changes it prints a sign-in link.
# - SALSA_SERVICE=on keeps it running without this terminal, as a service of the person's own systemd
#   (salsa-quick-start.service, `systemctl --user`), only when asked: the run starts it, prints the
#   same steps, and ends. Later runs keep to it, until SALSA_SERVICE=off takes the service away and
#   runs Salsa in the terminal again. Whether it outlives a logout, and starts with the machine, is
#   up to lingering, which this never changes: it says the command.
# - SALSA_BACK=on goes back: it puts the program that the last update replaced (kept in before/) in
#   place of this one, downloading nothing; run so again, it returns to the newer. What Salsa keeps
#   stays as it is: a store takes the salsa before the one that moved it, too.
# - Otherwise plain HTTP, and no certificate to trust: browsers count http://localhost as a secure context, so
#   passkeys work there, and salsa serve allows plain HTTP only on a loopback listener. A browser on
#   another computer reaches it through `ssh -L`, which carries it encrypted, to its own localhost.
set -eu
# What it makes is the person's alone: salsa.log holds the first-run link, which makes the first
# admin, and salsa serve listens on 127.0.0.1, which every local user can reach.
umask 077

DOWNLOAD=${SALSA_DOWNLOAD:-@SALSA_DOWNLOAD@}
SALSA_HOME=${SALSA_HOME:-$HOME/.salsa}

say() { printf '%s\n' "$*"; }
die() {
  printf 'quick start: %s\n' "$*" >&2
  exit 1
}

# What the machine must have.
[ "$(uname -s)" = Linux ] || die "Salsa runs on Linux, and this is $(uname -s)"
case $(uname -m) in
  aarch64 | arm64) ARCH=aarch64 ;;
  x86_64 | amd64) ARCH=x86_64 ;;
  *) die "Salsa runs on aarch64 and x86_64, and this is $(uname -m)" ;;
esac
# The x86_64 binary is built for x86-64-v3 (the justfile's release_x86_cpu): without AVX2 it would
# stop at its first such instruction.
if [ "$ARCH" = x86_64 ] && ! grep -qw avx2 /proc/cpuinfo 2>/dev/null; then
  die "this x86_64 CPU has no AVX2, which Salsa's x86_64 build needs (Intel Haswell, AMD Excavator or newer)"
fi
glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null | sed -n 's/^glibc //p')
[ -n "$glibc" ] || die "this system's C library isn't glibc, which Salsa needs (2.39 or newer)"
major=${glibc%%.*}
minor=${glibc#*.}
minor=${minor%%.*}
if [ "$major" -lt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -lt 39 ]; }; then
  die "glibc $glibc is older than 2.39, which Salsa needs (Ubuntu 24.04, Debian 13, Fedora 40 or newer)"
fi
for tool in curl tar sha256sum; do
  command -v "$tool" >/dev/null 2>&1 || die "$tool isn't installed, and the quick start needs it"
done

# Who reaches it: this machine alone, or, only when asked, every computer that finds NAME. The
# answer is kept in public-url: the URL, the port listened on, and SALSA_ACME's value.
kept() { [ ! -f "$SALSA_HOME/public-url" ] || sed -n "$1p" "$SALSA_HOME/public-url"; }
KEPT_URL=$(kept 1)
URL=${SALSA_PUBLIC_URL:-$KEPT_URL}
ACME=${SALSA_ACME:-}
PORT=${SALSA_PORT:-}
if [ "$URL" = "$KEPT_URL" ] && [ -n "$URL" ]; then
  [ -n "$ACME" ] || ACME=$(kept 3)
  [ -n "$PORT" ] || PORT=$(kept 2)
fi
URL=${URL%/}
NAME=${URL#*://}
urlport=""
case $NAME in *:*) urlport=${NAME##*:} NAME=${NAME%:*} ;; esac
case $URL in
  '' | http://localhost | http://localhost:*)
    OPEN=0 NAME=localhost ACME=""
    PORT=${PORT:-${urlport:-8443}}
    URL=http://localhost:$PORT
    ;;
  https://*)
    OPEN=1
    PORT=${PORT:-${urlport:-8443}}
    case $NAME in
      '' | localhost | *[!A-Za-z0-9.-]*) die "SALSA_PUBLIC_URL=$URL needs this machine's name, such as https://salsa.example.com:8443" ;;
      *[!0-9.]*) ;;
      *) die "SALSA_PUBLIC_URL=$URL is an address, and passkeys need a name, such as https://salsa.example.com:8443" ;;
    esac
    ;;
  *) die "SALSA_PUBLIC_URL=$URL isn't https://NAME[:PORT], nor http://localhost[:PORT] for this machine alone" ;;
esac
unset SALSA_PUBLIC_URL SALSA_ACME
case $PORT in
  '' | *[!0-9]*) die "SALSA_PORT=$PORT isn't a port" ;;
esac
[ "$PORT" -ge 1 ] && [ "$PORT" -le 65535 ] || die "SALSA_PORT=$PORT isn't a port"

BACK=${SALSA_BACK:-}
unset SALSA_BACK
case $BACK in
  '' | off) BACK=off ;;
  on)
    [ -x "$SALSA_HOME/before/bin/salsa" ] ||
      die "there is no Salsa to go back to: $SALSA_HOME/before holds the one that an update replaced"
    ;;
  *) die "SALSA_BACK=$BACK isn't on (go back to the Salsa that the last update replaced)" ;;
esac

# In a terminal, or as a service of the person's systemd: when asked, and then until told otherwise.
UNIT=salsa-quick-start
SERVICE=${SALSA_SERVICE:-}
unset SALSA_SERVICE
unit_file=$SALSA_HOME/$UNIT.service
case $SERVICE in
  on | off) ;;
  '') [ ! -f "$unit_file" ] || SERVICE=on ;;
  *) die "SALSA_SERVICE=$SERVICE isn't on (keep Salsa running as a service of yours) or off" ;;
esac
# Without the shell's XDG_CONFIG_HOME, which says where `enable` puts its links and which the user's
# systemd, started before any shell, doesn't have: it would not find them.
sysd() { (unset XDG_CONFIG_HOME && systemctl --user "$@"); }
if [ "$SERVICE" = on ] || [ -f "$unit_file" ]; then
  sysd show-environment >/dev/null 2>&1 ||
    die "no systemd of yours answers here (systemctl --user), which a service needs: run this as
yourself, logged in to this machine or over ssh, not through su or sudo. On a machine without systemd,
leave SALSA_SERVICE out: Salsa then runs in this terminal"
fi

# Words for a shell, quoted where they need it: the command printed to start Salsa again.
q() {
  case $1 in
    '' | *[!A-Za-z0-9_./:=@%+,-]*) printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")" ;;
    *) printf '%s' "$1" ;;
  esac
}

# A Salsa already running from this SALSA_HOME, or anything on the port, is left alone: found
# before anything is touched (the binary, the log, serve.json), and before a new SALSA_HOME is made
# at all. Running from this SALSA_HOME is any process of this user's whose binary is its
# bin/salsa, or that names its state/ as --state-dir: started by the quick start, by the command it
# prints when it stops, or by hand.
[ ! -d "$SALSA_HOME" ] || SALSA_HOME=$(cd "$SALSA_HOME" && pwd -P)
# opt PID NAME: the value of --NAME in process PID's arguments (--NAME VALUE or --NAME=VALUE).
opt() {
  tr '\0' '\n' 2>/dev/null <"/proc/$1/cmdline" |
    awk -v n="--$2" '$0 == n { getline; print; exit } index($0, n "=") == 1 { print substr($0, length(n) + 2); exit }'
}
# Every process of this user's whose binary is named salsa: "PID PATH" lines (PATH without
# " (deleted)", which a binary replaced under it reads as). Others' processes don't say.
salsas() {
  LC_ALL=C ls -l /proc/[0-9]*/exe 2>/dev/null |
    sed -n 's|^.* /proc/\([0-9][0-9]*\)/exe -> \(.*/salsa\)\( (deleted)\)\{0,1\}$|\1 \2|p'
}
# A process from SALSA_HOME: rpid, and rport, the port it listens on, from its salsa serve (not
# from its keys or session processes) where there is one.
running() {
  rpid="" rport="" rurl=""
  found=$(salsas)
  [ -n "$found" ] || return 1
  while read -r p exe; do
    [ -n "$p" ] || continue
    if [ "$exe" != "$SALSA_HOME/bin/salsa" ]; then
      sd=$(opt "$p" state-dir)
      [ -n "$sd" ] || continue
      case $sd in
        /*) ;;
        *) sd=$(readlink "/proc/$p/cwd" 2>/dev/null)/$sd ;;
      esac
      [ "$(cd "$sd" 2>/dev/null && pwd -P)" = "$SALSA_HOME/state" ] || continue
    fi
    listen=$(opt "$p" listen)
    if [ -z "$rpid" ] || { [ -z "$rport" ] && [ -n "$listen" ]; }; then
      rpid=$p
      rport=${listen##*:}
      rurl=$(opt "$p" public-url)
    fi
  done <<EOF
$found
EOF
  [ -n "$rpid" ]
}
already() {
  if running; then
    die "Salsa is already running from $SALSA_HOME,
on ${rurl:-http://localhost:${rport:-?}} (pid $rpid), and this run leaves it alone. To update it or start it
again, stop it first (Ctrl-C where the quick start runs, or kill $rpid), then run the quick start
again. Its log: $SALSA_HOME/salsa.log"
  fi
  die "another run of the quick start is starting Salsa from $SALSA_HOME,
and this run leaves it alone. Stop that one first (Ctrl-C where it runs) to run it again."
}
# The service's own Salsa is this run's to stop and start again.
service_up=0
by_service() {
  [ -f "$unit_file" ] && [ "$(sysd show -p MainPID --value "$UNIT" 2>/dev/null)" = "$rpid" ]
}
if running; then
  by_service || already
  service_up=1
fi
# listens PORT: something listens on 127.0.0.1:PORT. 7 is curl's "couldn't connect".
listens() {
  rc=0
  curl -s --noproxy '*' --max-time 3 -o /dev/null "http://127.0.0.1:$1/" || rc=$?
  [ "$rc" != 7 ]
}
if { [ "$service_up" = 0 ] || [ "$rport" != "$PORT" ]; } && listens "$PORT"; then
  # Who, if it is a Salsa of this user's (from another SALSA_HOME), and a port that is free.
  who=""
  while read -r p exe; do
    [ -n "$p" ] || continue
    l=$(opt "$p" listen)
    if [ "${l##*:}" = "$PORT" ]; then
      who=": Salsa, from ${exe%/bin/salsa} (pid $p)"
      break
    fi
  done <<EOF
$(salsas)
EOF
  free=$((PORT + 1))
  while [ "$free" -le 65535 ] && [ "$free" -lt $((PORT + 50)) ] && listens "$free"; do
    free=$((free + 1))
  done
  [ "$free" -le 65535 ] || free=8444
  die "something already listens on 127.0.0.1:$PORT$who. Stop it, or give Salsa another port:
  curl -fsSL $DOWNLOAD/quick-start.sh | SALSA_PORT=$free sh"
fi
mkdir -p "$SALSA_HOME"
chmod 0700 "$SALSA_HOME"
SALSA_HOME=$(cd "$SALSA_HOME" && pwd -P)
BIN=$SALSA_HOME/bin/salsa
if command -v flock >/dev/null 2>&1; then
  # Held until this run ends (salsa serve doesn't inherit it), so two runs at once can't both go on.
  exec 9>"$SALSA_HOME/quick-start.lock"
  flock -n 9 || already
fi
! running || by_service || already
if [ "$SERVICE" = on ] && [ ! -f "$unit_file" ]; then
  other=$(sysd show -p ExecStart --value "$UNIT" 2>/dev/null | sed -n 's/^{ path=\(.*\)\/bin\/salsa ; .*/\1/p')
  [ -z "$other" ] || [ "$other" = "$SALSA_HOME" ] ||
    die "the service $UNIT is already Salsa's from $other: only one of yours can be a service.
Take that one away first (SALSA_HOME=$(q "$other") SALSA_SERVICE=off), or leave SALSA_SERVICE out"
fi

tmp=$(mktemp -d)
pid=""
stopped=0
cleanup() {
  rm -rf "$tmp"
  # A run that failed half way leaves the service as it found it: running.
  [ "$stopped" = 0 ] || sysd start "$UNIT" || true
}
trap cleanup EXIT

# What a run with a certificate of its own made, which this one doesn't use (on localhost, and with
# Let's Encrypt): salsa.toml's [tls] table, as it wrote it (salsa serve refuses [tls] there), and its
# certificate in tls/. On localhost a [tls] of anyone else's stops the run, before anything is
# downloaded or removed. The change is made below, once Salsa has stopped.
old_tls=0
new_config=0
own_cert=0
config=$SALSA_HOME/salsa.toml
[ "$OPEN" = 0 ] || [ -n "$ACME" ] || own_cert=1
if [ "$own_cert" = 1 ]; then
  : # Kept, or made below.
elif [ -f "$config" ] && grep -q '^\[tls\]' "$config"; then
  awk '
    $0 == "[tls]" {
      a = ""; b = ""
      getline a; getline b
      if (a == "cert_file = \"tls/cert.pem\"" && b == "key_file = \"tls/key.pem\"") { gone = 1; next }
      print; print a; print b; next
    }
    gone && $0 == "" { gone = 0; next }
    { gone = 0; print }
  ' "$config" >"$tmp/salsa.toml"
  [ "$OPEN" = 0 ] && grep -q '^\[tls\]' "$tmp/salsa.toml" &&
    die "$config has a [tls] table, which Salsa here doesn't take: it serves plain HTTP on
localhost. Remove [tls] and its cert_file and key_file from it, then run the quick start again"
  new_config=1
  old_tls=1
fi
[ "$own_cert" = 1 ] || [ ! -d "$SALSA_HOME/tls" ] || old_tls=1

# The program: the one an update replaced, or else downloaded and checked against SHA256SUMS; run
# once, then put in place.
if [ "$BACK" = on ]; then
  cp -R "$SALSA_HOME/before" "$tmp/salsa"
else
  tarball=salsa-linux-$ARCH.tar.gz
  say "Downloading Salsa ($tarball) from $DOWNLOAD"
  curl -fsSL -o "$tmp/$tarball" "$DOWNLOAD/$tarball" || die "couldn't download $DOWNLOAD/$tarball"
  curl -fsSL -o "$tmp/SHA256SUMS" "$DOWNLOAD/SHA256SUMS" || die "couldn't download $DOWNLOAD/SHA256SUMS"
  grep " \*\{0,1\}$tarball\$" "$tmp/SHA256SUMS" >"$tmp/sum" || die "SHA256SUMS doesn't list $tarball"
  (cd "$tmp" && sha256sum -c --quiet sum) || die "$tarball doesn't match its sha256 in SHA256SUMS"
  tar -xzf "$tmp/$tarball" -C "$tmp"
fi
version=$("$tmp/salsa/bin/salsa" version </dev/null 2>&1) || die "that salsa doesn't run here: $version"
if [ "$BACK" = on ]; then
  # Before anything is touched: whether it runs on the store as the newer one left it.
  why=$("$tmp/salsa/bin/salsa" target list --state-dir "$SALSA_HOME/state" </dev/null 2>&1 >/dev/null) ||
    die "the Salsa before the last update can't run on what Salsa keeps now, and nothing was changed:
$why"
  say "Going back to the Salsa before the last update. It goes on with everything as it is now: nothing"
  say "done since the update is lost, and what only the newer Salsa knows waits until you return to it."
fi

# Everything is here: the service, if it runs, stops for the moment the rest takes.
if [ "$service_up" = 1 ]; then
  say "Stopping Salsa to put it in place"
  stopped=1
  sysd stop "$UNIT" || die "couldn't stop the service: systemctl --user status $UNIT says why"
fi
if [ "$SERVICE" = off ] && [ -f "$unit_file" ]; then
  # Stopped first, also between two tries of a Salsa that fails: `disable --now` takes the link away
  # and then no longer finds the unit to stop. The person may have disabled it already.
  sysd stop "$UNIT" 2>/dev/null || true
  sysd disable -q "$UNIT" 2>/dev/null || true
  stopped=0
  rm -f "$unit_file"
  sysd daemon-reload
  say "The service $UNIT is gone: Salsa runs in this terminal"
fi
[ "$new_config" = 0 ] || cat "$tmp/salsa.toml" >"$config"
[ "$own_cert" = 1 ] || rm -rf "${SALSA_HOME:?}/tls"
# The program in place, when this one is another, is kept whole in before/, for SALSA_BACK=on.
updated=0
if [ -x "$BIN" ] && ! cmp -s "$BIN" "$tmp/salsa/bin/salsa"; then
  updated=1
  rm -rf "${SALSA_HOME:?}/before"
  mkdir "$SALSA_HOME/before"
fi
for part in bin lib share licences LICENSE NOTICE THIRD-PARTY-NOTICES; do
  [ "$updated" = 0 ] || [ ! -e "$SALSA_HOME/$part" ] || mv "$SALSA_HOME/$part" "$SALSA_HOME/before/"
  rm -rf "${SALSA_HOME:?}/$part"
done
mv "$tmp/salsa/bin" "$tmp/salsa/lib" "$SALSA_HOME/"
[ ! -d "$tmp/salsa/share" ] || mv "$tmp/salsa/share" "$SALSA_HOME/"
mv -f "$tmp/salsa/LICENSE" "$tmp/salsa/NOTICE" "$tmp/salsa/THIRD-PARTY-NOTICES" "$tmp/salsa/licences" "$SALSA_HOME/"
# "salsa 0.2.0", and its commit where it names one.
named() { printf '%s\n' "$1" | sed -n '1p; s/^commit: \(.\{1,12\}\).*/(commit \1)/p' | paste -s -d ' ' -; }
say "Installed $(named "$version") as $BIN"
if [ "$updated" = 1 ]; then
  say "in place of $(named "$("$SALSA_HOME/before/bin/salsa" version </dev/null 2>&1)"), kept in $SALSA_HOME/before."
  say "To go back to that one: the quick start again, with SALSA_BACK=on."
fi

# Ubuntu 24.04 and later: user namespaces for this binary alone.
userns=/proc/sys/kernel/apparmor_restrict_unprivileged_userns
if [ -r "$userns" ] && [ "$(cat "$userns")" = 1 ]; then
  profile=/etc/apparmor.d/salsa-quick-start
  printf '%s\n' 'abi <abi/4.0>,' 'include <tunables/global>' '' \
    "profile salsa-quick-start \"$BIN\" flags=(unconfined) {" '  userns,' \
    '  include if exists <local/salsa-quick-start>' '}' >"$tmp/profile"
  if ! cmp -s "$tmp/profile" "$profile"; then
    say "AppArmor keeps programs here from using user namespaces, which each Salsa session sandboxes"
    say "itself in. Allowing them for $BIN alone, with sudo: $profile"
    command -v sudo >/dev/null 2>&1 || die "there is no sudo: as root, copy this into $profile and run apparmor_parser -r $profile:
$(cat "$tmp/profile")"
    sudo install -m 0644 "$tmp/profile" "$profile" && sudo apparmor_parser -r "$profile" ||
      die "couldn't load $profile with sudo"
  fi
fi

# The config: written once, then yours.
if [ ! -e "$config" ]; then
  cat >"$config" <<'EOF'
# Salsa's config, as the quick start wrote it (README.md, "Quick start"). It is yours now: the quick
# start never writes it again. docs/guides/operator.md says what else goes here.

[dialer]
# Targets may be on this machine (127.0.0.1): its own SSH server, for a first connection. Remove
# this before Salsa serves anyone but you: it lets whoever may add a target reach every service
# on this machine's loopback.
allow_loopback = true
EOF
fi

# The certificate of an open Salsa: [tls]'s own files where the person named some, else one made for
# NAME, with those that follow it for ten years: salsa serve goes on to each by itself.
made=""
if [ "$own_cert" = 1 ]; then
  if ! grep -q '^\[tls\]' "$config"; then
    printf '\n%s\n%s\n%s\n' '[tls]' 'cert_file = "tls/cert.pem"' 'key_file = "tls/key.pem"' >>"$config"
  fi
  if grep -A 2 '^\[tls\]' "$config" | grep -q '^cert_file = "tls/cert.pem"$'; then
    made=$("$BIN" cert "$NAME" --out "$SALSA_HOME/tls" 2>&1) || die "couldn't make a certificate for $NAME: $made"
  fi
fi

# This machine's SSH server, for the first connection: its ed25519 key's pin.
user=$(id -un)
pin=""
if command -v ssh-keyscan >/dev/null 2>&1 && command -v ssh-keygen >/dev/null 2>&1; then
  pin=$(ssh-keyscan -T 3 -t ed25519 -p 22 127.0.0.1 2>/dev/null | ssh-keygen -lf - 2>/dev/null |
    awk '{ print $2; exit }') || pin=""
fi

# Salsa.
mkdir -p "$SALSA_HOME/state"
chmod 0700 "$SALSA_HOME/state"
: >"$SALSA_HOME/serve.json"
had_state=0
[ ! -f "$SALSA_HOME/state/salsa.db" ] || had_state=1
listen=127.0.0.1
[ "$OPEN" = 0 ] || listen=0.0.0.0
set -- serve --listen "$listen:$PORT" --public-url "$URL" \
  --state-dir "$SALSA_HOME/state" --config "$SALSA_HOME/salsa.toml"
[ -z "$ACME" ] || set -- "$@" --acme "$ACME"
again=$(q "$BIN")
for arg in "$@"; do again="$again $(q "$arg")"; done
# By hand, in a terminal, its log goes there: the limit is the file's.
# A Salsa gone back to may be from before the flag.
! "$BIN" serve --help 2>/dev/null | grep -q -e --log-max-mb || set -- "$@" --log-max-mb 10
if [ "$SERVICE" = on ]; then
  # A word of a unit's command line, and a path in its other lines.
  uq() { printf '"%s"' "$(printf '%s' "$1" | sed 's/[\\"]/\\&/g; s/%/%%/g; s/\$/$$/g')"; }
  up() { printf '%s' "$1" | sed 's/%/%%/g'; }
  command=$(uq "$BIN")
  for arg in "$@"; do command="$command $(uq "$arg")"; done
  cat >"$unit_file" <<EOF
# Salsa as a service of yours, as the quick start wrote it (docs/guides/operator.md, "Keeping it
# running"). Each run of the quick start writes it again: put changes of yours in a drop-in
# (systemctl --user edit $UNIT).
[Unit]
Description=Salsa, on $(up "$URL")
# It starts again however often it fails: nobody may be there to start it.
StartLimitIntervalSec=0

[Service]
UMask=0077
# Each start has a log of its own, and the one before it is kept.
ExecStartPre=-mv -f $(uq "$SALSA_HOME/salsa.log") $(uq "$SALSA_HOME/salsa.log.1")
ExecStart=$command
StandardOutput=truncate:$(up "$SALSA_HOME/serve.json")
StandardError=append:$(up "$SALSA_HOME/salsa.log")
Delegate=cpu memory pids
KillMode=mixed
Restart=on-failure
RestartSec=5s
ExecReload=/bin/kill -HUP \$MAINPID

[Install]
WantedBy=default.target
EOF
  stopped=0
  sysd daemon-reload && sysd enable -q "$unit_file" && sysd restart "$UNIT" ||
    die "couldn't start the service: systemctl --user status $UNIT says why"
  alive() { [ "$(sysd show -p NRestarts --value "$UNIT")" = 0 ] && sysd is-active -q "$UNIT"; }
  trap 'exit 1' INT TERM HUP
else
  : >"$SALSA_HOME/salsa.log"
  "$BIN" "$@" \
    >"$SALSA_HOME/serve.json" 2>>"$SALSA_HOME/salsa.log" </dev/null 9>&- &
  pid=$!
  alive() { kill -0 "$pid" 2>/dev/null; }
  stop() {
    kill -TERM "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    say "Salsa stopped. Run the quick start again, or this, to start it again:"
    say "  $again"
    exit 0
  }
  trap stop INT TERM HUP
fi
i=0
copying=""
while [ ! -s "$SALSA_HOME/serve.json" ]; do
  if ! alive; then
    if [ "$SERVICE" = on ]; then sysd stop "$UNIT" || true; else wait "$pid" 2>/dev/null || true; fi
    die "salsa serve stopped as it started. Its log, $SALSA_HOME/salsa.log, ends:
$(tail -n 5 "$SALSA_HOME/salsa.log")"
  fi
  i=$((i + 1))
  # A newer Salsa's first start keeps a backup of the store first, which takes a large one minutes
  # and says how far it is: each such line is shown, and the wait begins again.
  if [ $((i % 10)) = 0 ]; then
    copied=$(sed -n 's/^.* \(keeping a backup of the store (\)/\1/p; s/^.* \(the backup of the store: \)/\1/p' "$SALSA_HOME/salsa.log" | tail -n 1)
    [ "$copied" = "$copying" ] || { say "$copied"; copying=$copied; i=0; }
  fi
  [ "$i" -le 600 ] || die "salsa serve didn't listen within 60 s: see $SALSA_HOME/salsa.log"
  sleep 0.1
done
link=$(sed -n 's/^salsa serve: first run: open \(https\{0,1\}:[^ ]*\) to make the first admin$/\1/p' "$SALSA_HOME/salsa.log" | tail -n 1)
# A newer Salsa's first start moves an older one's store, and says where it keeps it as it was.
moves=$(sed -n 's/^.* the store moves from /The store moves from /p' "$SALSA_HOME/salsa.log" | tail -n 1)
[ -z "$moves" ] || say "$moves"
# A name that changed took the passkeys with it: the first admin gets a link for a new one.
moved=""
KEPT_NAME=${KEPT_URL#*://}
KEPT_NAME=${KEPT_NAME%%[:/]*}
if [ -z "$link" ] && [ "$had_state" = 1 ] && [ "${KEPT_NAME:-localhost}" != "$NAME" ]; then
  moved=$("$BIN" user link --public-url "$URL" --state-dir "$SALSA_HOME/state" 2>&1) || true
fi
printf '%s\n%s\n%s\n' "$URL" "$PORT" "$ACME" >"$SALSA_HOME/public-url"
links() {
  say "   ($(q "$BIN") user link EMAIL --public-url $URL --state-dir $(q "$SALSA_HOME/state")"
  say "   makes another person's: their passkeys were for the old name too.)"
}

# How it runs, and what to do with that.
if [ "$SERVICE" = on ]; then
  how="as a service of yours"
else
  how="until Ctrl-C"
fi
manage() {
  if [ "$SERVICE" = off ] || [ -z "$SERVICE" ]; then
    say "To keep it running without this terminal: the quick start again, with SALSA_SERVICE=on."
    return
  fi
  say "It needs no terminal, and starts again if it fails:"
  say "     systemctl --user stop $UNIT      (or start, or status)"
  say "Run the quick start again to update it; with SALSA_SERVICE=off, it is a service no longer."
  if [ "$(loginctl show-user "$user" -p Linger --value 2>/dev/null)" = yes ]; then
    say "It starts with this machine, and stays when you log out (lingering is on for $user)."
  else
    say "It stops when you log out, and starts when you log in, until you turn on lingering, which"
    say "lets your services run without you, from the machine's start:"
    say "     sudo loginctl enable-linger $user"
  fi
}

if [ "$OPEN" = 1 ]; then
  addr=$(ip -4 route get 192.0.2.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p') || addr=""
  say ""
  say "Salsa is running on $URL, $how, for every computer that"
  say "reaches port $PORT here. Its log: $SALSA_HOME/salsa.log"
  manage
  say ""
  say "1. $NAME must lead to this machine${addr:+ ($addr)} on each of them, and a firewall here"
  say "   must let port $PORT in, TCP and UDP."
  [ -n "$urlport" ] || say "   Browsers use port 443 of $NAME: have your router send it to port $PORT here."
  if [ -n "$made" ]; then
    say "2. On each phone and computer with a browser, trust this file as an authority, once:"
    say "     $SALSA_HOME/tls/ca.pem"
    say "   ($(printf '%s\n' "$made" | tail -n 1).) It vouches for this Salsa and can't for anything else."
    case $made in
      *', renewed by itself: '*)
        say "   Its certificate is renewed by itself, and nobody has to trust anything again, until"
        ;;
      *)
        say "   An earlier Salsa made it, with none to follow it: run the quick start again in its last 30"
        say "   days, and trust the new file on each of them. It ends"
        ;;
    esac
    say "   $(printf '%s\n' "$made" | sed -n '1s/.*good until \([0-9-]*\).*/\1/p')."
  elif [ -n "$ACME" ]; then
    say "2. Its certificate comes from $ACME within a minute: the log says so, or why not."
  else
    say "2. Its certificate is the one $config names in [tls]."
  fi
  if [ -n "$link" ]; then
    say "3. Open the first-run link, and make the first admin with a passkey:"
    say "     $link"
  elif [ -n "$moved" ]; then
    say "3. Passkeys belong to a name, so make one for $NAME with this link:"
    printf '%s\n' "$moved" | sed 's/^/     /'
    links
  else
    say "3. Sign in with your passkey: $URL/app/"
    say "   (With none for $NAME yet, this makes a link for one:"
    say "   $(q "$BIN") user link --public-url $URL --state-dir $(q "$SALSA_HOME/state"))"
  fi
  say "4. Enrol another computer: Connections, Add a connection, VNC, Connect over: Salsa client."
  say "5. Connect an agent of your own: your account's menu, Your agents, has the command."
  say ""
  if grep -q '^allow_loopback = true' "$config"; then
    say "Admins may add connections to this machine's own 127.0.0.1 (allow_loopback in"
    say "$config): remove that before you give anyone else a role."
    say ""
  fi
  if [ "$SERVICE" = on ]; then
    say "To serve this machine alone again, run the quick start with"
  else
    say "To serve this machine alone again, stop it, then run the quick start with"
  fi
  say "SALSA_PUBLIC_URL=http://localhost:$PORT"
  say ""
  [ "$SERVICE" != on ] || exit 0
  rc=0
  wait "$pid" || rc=$?
  die "salsa serve stopped ($rc). Its log, $SALSA_HOME/salsa.log, ends:
$(tail -n 5 "$SALSA_HOME/salsa.log")"
fi

say ""
say "Salsa is running on http://localhost:$PORT, $how. Its log: $SALSA_HOME/salsa.log"
manage
say ""
if [ "$old_tls" = 1 ]; then
  say "It no longer uses a certificate: if your browser trusts the authority an earlier quick start"
  say "made (\"Salsa on\" and its name), you may remove it from the browser."
  say ""
fi
say "With the browser on another computer, reach Salsa through SSH from there first, HOST being"
say "this machine's address, and open the links there as they are (localhost is that computer's):"
say "     ssh -N -L $PORT:127.0.0.1:$PORT $user@HOST"
if [ -n "$link" ]; then
  say "1. Open the first-run link, and make the first admin with a passkey:"
  say "     $link"
elif [ -n "$moved" ]; then
  say "1. Sign in with your passkey for localhost, http://localhost:$PORT/app/, or make one:"
  printf '%s\n' "$moved" | sed 's/^/     /'
  links
else
  say "1. Sign in with your passkey: http://localhost:$PORT/app/"
fi
say "2. Add a first connection: Connections, then Add a connection. For this machine's SSH server:"
if [ -n "$pin" ]; then
  say "     Name this-machine, Host 127.0.0.1, User $user,"
  say "     Host key pin $pin;"
  say "     Password secret: New secret, your password on this machine as its Value. Then Save."
else
  say "     no SSH server answered on 127.0.0.1:22. Install one (sudo apt install openssh-server)"
  say "     and run the quick start again, or add another machine's: its host key's pin is what"
  say "     ssh-keyscan -t ed25519 HOST | ssh-keygen -lf - prints (SHA256:…)."
fi
say "3. Open it: Targets, then this-machine: its terminal, in the browser."
say "4. Set up an LLM provider: Agents, LLM providers, Set up a provider, with your API key."
say "5. Give an agent a task: Targets, then What should an agent do?"
say "6. Or use an agent of your own, with no provider. For Claude Code, then /mcp in it to sign in:"
say "     claude mcp add --transport http salsa http://localhost:$PORT/mcp"
say ""
[ "$SERVICE" != on ] || exit 0
rc=0
wait "$pid" || rc=$?
die "salsa serve stopped ($rc). Its log, $SALSA_HOME/salsa.log, ends:
$(tail -n 5 "$SALSA_HOME/salsa.log")"
