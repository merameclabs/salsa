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
# anything listens on the port, stops before it touches anything, and says so.
#
# - Needs: Linux on aarch64 or x86_64 (with AVX2) with glibc 2.39 or newer (Ubuntu 24.04, Debian
#   13, Fedora 40 and later), and curl, tar and sha256sum. On Ubuntu, sudo once: AppArmor keeps programs
#   from the user namespaces each Salsa session sandboxes itself in, and a profile lets this
#   binary alone use them (docs/guides/operator.md, "The release binary").
# - SALSA_HOME (default ~/.salsa) is where everything goes: bin/ and lib/ (the binary), LICENSE,
#   NOTICE, THIRD-PARTY-NOTICES and licences/ (its licence, and those of the works of others it
#   carries and of the two libraries of lib/), salsa.toml, state/ (salsa serve's state directory), salsa.log (its log), serve.json (its
#   listening line) and quick-start.lock (held while a run is going). SALSA_PORT (default 8443)
#   is the port. SALSA_DOWNLOAD is where the files come from (tools/quick-start/bundle.sh sets
#   its default).
# - Plain HTTP, and no certificate to trust: browsers count http://localhost as a secure context, so
#   passkeys work there, and salsa serve allows plain HTTP only on a loopback listener. A browser on
#   another computer reaches it through `ssh -L`, which carries it encrypted, to its own localhost.
set -eu
# What it makes is the person's alone: salsa.log holds the first-run link, which makes the first
# admin, and salsa serve listens on 127.0.0.1, which every local user can reach.
umask 077

DOWNLOAD=${SALSA_DOWNLOAD:-@SALSA_DOWNLOAD@}
SALSA_HOME=${SALSA_HOME:-$HOME/.salsa}
PORT=${SALSA_PORT:-8443}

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
case $PORT in
  '' | *[!0-9]*) die "SALSA_PORT=$PORT isn't a port" ;;
esac
[ "$PORT" -ge 1 ] && [ "$PORT" -le 65535 ] || die "SALSA_PORT=$PORT isn't a port"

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
  tr '\0' '\n' <"/proc/$1/cmdline" 2>/dev/null |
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
  rpid="" rport=""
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
    fi
  done <<EOF
$found
EOF
  [ -n "$rpid" ]
}
already() {
  if running; then
    die "Salsa is already running from $SALSA_HOME,
on http://localhost:${rport:-?} (pid $rpid), and this run leaves it alone. To update it or start it
again, stop it first (Ctrl-C where the quick start runs, or kill $rpid), then run the quick start
again. Its log: $SALSA_HOME/salsa.log"
  fi
  die "another run of the quick start is starting Salsa from $SALSA_HOME,
and this run leaves it alone. Stop that one first (Ctrl-C where it runs) to run it again."
}
! running || already
# listens PORT: something listens on 127.0.0.1:PORT. 7 is curl's "couldn't connect".
listens() {
  rc=0
  curl -s --noproxy '*' --max-time 3 -o /dev/null "http://127.0.0.1:$1/" || rc=$?
  [ "$rc" != 7 ]
}
if listens "$PORT"; then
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
! running || already

tmp=$(mktemp -d)
pid=""
cleanup() { rm -rf "$tmp"; }
trap cleanup EXIT

# What earlier quick starts made for HTTPS, which this one doesn't use: salsa.toml's [tls] table,
# as they wrote it (salsa serve refuses [tls] on plain HTTP), and its certificate in tls/ (whose
# authority's key was deleted as it signed). A [tls] of anyone else's stops the run, before anything
# is downloaded or removed.
old_tls=0
config=$SALSA_HOME/salsa.toml
if [ -f "$config" ] && grep -q '^\[tls\]' "$config"; then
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
  grep -q '^\[tls\]' "$tmp/salsa.toml" &&
    die "$config has a [tls] table, which Salsa here doesn't take: it serves plain HTTP on
localhost. Remove [tls] and its cert_file and key_file from it, then run the quick start again"
  cat "$tmp/salsa.toml" >"$config"
  old_tls=1
fi
if [ -d "$SALSA_HOME/tls" ]; then
  rm -rf "${SALSA_HOME:?}/tls"
  old_tls=1
fi

# The binary: downloaded, checked against SHA256SUMS, run once, then put in place.
tarball=salsa-linux-$ARCH.tar.gz
say "Downloading Salsa ($tarball) from $DOWNLOAD"
curl -fsSL -o "$tmp/$tarball" "$DOWNLOAD/$tarball" || die "couldn't download $DOWNLOAD/$tarball"
curl -fsSL -o "$tmp/SHA256SUMS" "$DOWNLOAD/SHA256SUMS" || die "couldn't download $DOWNLOAD/SHA256SUMS"
grep " \*\{0,1\}$tarball\$" "$tmp/SHA256SUMS" >"$tmp/sum" || die "SHA256SUMS doesn't list $tarball"
(cd "$tmp" && sha256sum -c --quiet sum) || die "$tarball doesn't match its sha256 in SHA256SUMS"
tar -xzf "$tmp/$tarball" -C "$tmp"
version=$("$tmp/salsa/bin/salsa" version </dev/null 2>&1) || die "the downloaded salsa doesn't run here: $version"
rm -rf "${SALSA_HOME:?}/bin" "${SALSA_HOME:?}/lib"
mv "$tmp/salsa/bin" "$tmp/salsa/lib" "$SALSA_HOME/"
rm -rf "${SALSA_HOME:?}/licences"
mv -f "$tmp/salsa/LICENSE" "$tmp/salsa/NOTICE" "$tmp/salsa/THIRD-PARTY-NOTICES" "$tmp/salsa/licences" "$SALSA_HOME/"
say "Installed $(printf '%s' "$version" | head -n 1) as $BIN"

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
"$BIN" serve --listen "127.0.0.1:$PORT" --public-url "http://localhost:$PORT" \
  --state-dir "$SALSA_HOME/state" --config "$SALSA_HOME/salsa.toml" \
  >"$SALSA_HOME/serve.json" 2>"$SALSA_HOME/salsa.log" </dev/null 9>&- &
pid=$!
stop() {
  kill -TERM "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  say "Salsa stopped. Run the quick start again, or this, to start it again:"
  say "  $(q "$BIN") serve --listen 127.0.0.1:$PORT --public-url http://localhost:$PORT --state-dir $(q "$SALSA_HOME/state") --config $(q "$SALSA_HOME/salsa.toml")"
  exit 0
}
trap stop INT TERM HUP
i=0
while [ ! -s "$SALSA_HOME/serve.json" ]; do
  if ! kill -0 "$pid" 2>/dev/null; then
    wait "$pid" 2>/dev/null || true
    die "salsa serve stopped as it started. Its log, $SALSA_HOME/salsa.log, ends:
$(tail -n 5 "$SALSA_HOME/salsa.log")"
  fi
  i=$((i + 1))
  [ "$i" -le 600 ] || die "salsa serve didn't listen within 60 s: see $SALSA_HOME/salsa.log"
  sleep 0.1
done
link=$(sed -n 's/^salsa serve: first run: open \(http:[^ ]*\) to make the first admin$/\1/p' "$SALSA_HOME/salsa.log")

say ""
say "Salsa is running on http://localhost:$PORT, until Ctrl-C. Its log: $SALSA_HOME/salsa.log"
say ""
if [ "$old_tls" = 1 ]; then
  say "It no longer uses a certificate: if your browser trusts the authority an earlier quick start"
  say "made (\"Salsa quick start on $(uname -n)\"), you may remove it from the browser."
  say ""
fi
say "With the browser on another computer, reach Salsa through SSH from there first, HOST being"
say "this machine's address, and open the links there as they are (localhost is that computer's):"
say "     ssh -N -L $PORT:127.0.0.1:$PORT $user@HOST"
if [ -n "$link" ]; then
  say "1. Open the first-run link, and make the first admin with a passkey:"
  say "     $link"
else
  say "1. Sign in with your passkey: http://localhost:$PORT/app/"
fi
say "2. Add a first connection: Connections, then Add a connection. For this machine's SSH server:"
if [ -n "$pin" ]; then
  say "     Name this-machine, Host 127.0.0.1, Port 22, User $user,"
  say "     Host key $pin, Roles admin;"
  say "     Password: New secret, and your password on this machine. Then Save."
else
  say "     no SSH server answered on 127.0.0.1:22. Install one (sudo apt install openssh-server)"
  say "     and run the quick start again, or add another machine's: its host key's pin is what"
  say "     ssh-keyscan -t ed25519 HOST | ssh-keygen -lf - prints (SHA256:…)."
fi
say "3. Open it: Targets, then this-machine: its terminal, in the browser."
say ""
rc=0
wait "$pid" || rc=$?
die "salsa serve stopped ($rc). Its log, $SALSA_HOME/salsa.log, ends:
$(tail -n 5 "$SALSA_HOME/salsa.log")"
