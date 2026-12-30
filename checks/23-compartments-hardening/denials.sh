#!/usr/bin/env bash
# Gate 23: what each profile's Landlock allows and denies, through `salsa-dev sandbox`, which
# applies the very profile the live process applies: sandbox-live.sh checks that their digests
# match. The server runs, so the store's -wal and -shm exist and the spool holds a recording, as
# they do for the live processes. In order (each part prints `ok: PROCESS`):
# - keys: reads its vault, nothing else; writes nothing but files beneath its vault (it writes the
#   vault for the admin API); signals nothing outside it;
# - the dialer: reads salsa.db (and writes its -shm), not keys/ or the spool; the resolver's files,
#   not /etc/passwd; creates nothing; still connects;
# - the edge: the store, the spool, anchors/, the file witness and the web root, as its profile's
#   table says; not keys/ (the CA, the anchor key, the vault), tls/, a new file in the state
#   directory, /etc/passwd or /tmp;
# - the supervisor's tree-wide profile: executes salsa, not /bin/sh or env; no FIFO, symlink or TCP
#   bind; files are still written and read (each child confines its own).
set -euo pipefail
source "$REPO_ROOT/checks/23-compartments-hardening/lib.sh"
trap jobs_cleanup EXIT

env23
hold_terminal T 60000
REC=""
for ((i = 0; i < 500; i++)); do
  REC=$(find "$SALSA_STATE/spool" -maxdepth 1 -name '*.rec' -print -quit 2>/dev/null)
  [[ -n $REC ]] && break
  sleep 0.01
done
[[ -n $REC ]] || fail "the terminal session made no recording in $SALSA_STATE/spool"
ST=$SALSA_STATE
OUTSIDE=$$

sb_ok keys read "$VAULT_FILE"
sb_ok keys list "$ST/keys/vault"
sb_errno keys EACCES read "$ST/keys/ssh-user-ca"
sb_errno keys EACCES read "$ST/keys/anchor.key"
sb_errno keys EACCES read "$ST/salsa.db"
# The keys process writes the vault for the admin API, so it creates a file beneath keys/vault/: a
# dotfile, which the vault's reader skips, removed at once. It still creates nothing in keys/
# itself.
sb_ok keys create "$ST/keys/vault/.probe-$$"
rm -f "$ST/keys/vault/.probe-$$"
sb_errno keys EACCES create "$ST/keys/probe-$$.json"
sb_errno keys EACCES read /etc/hosts
sb_errno keys EPERM signal "$OUTSIDE"
echo "ok: keys"

sb_ok dialer read "$ST/salsa.db"
sb_ok dialer read "$ST/salsa.db-wal"
sb_ok dialer append "$ST/salsa.db-shm"
sb_errno dialer EACCES append "$ST/salsa.db"
sb_errno dialer EACCES read "$ST/keys/ssh-user-ca"
sb_errno dialer EACCES read "$VAULT_FILE"
sb_errno dialer EACCES list "$ST/spool"
sb_errno dialer EACCES read "$REC"
sb_ok dialer read /etc/hosts
sb_ok dialer read /etc/resolv.conf
sb_errno dialer EACCES read /etc/passwd
sb_errno dialer EACCES create "/tmp/salsa-probe-$$-dialer"
sb_errno dialer EPERM signal "$OUTSIDE"
sb_ok dialer connect "127.0.0.1:$SSHD_PORT"
echo "ok: dialer"

sb_ok edge read "$ST/salsa.db"
sb_ok edge append "$ST/salsa.db-wal"
sb_ok edge append "$ST/salsa.db-shm"
sb_ok edge list "$ST/spool"
sb_ok edge read "$REC"
sb_ok edge create "$ST/spool/probe-$$.tmp"
rm -f "$ST/spool/probe-$$.tmp"
sb_ok edge list "$ST/anchors"
sb_ok edge create "$ST/anchors/probe-$$.tmp"
rm -f "$ST/anchors/probe-$$.tmp"
[[ -f $WITNESS ]] || fail "the edge made no file witness at $WITNESS before its sandbox"
sb_ok edge append "$WITNESS"
sb_ok edge read "$REPO_ROOT/web/dist/app/index.html"
sb_ok edge read /etc/hosts
sb_errno edge EACCES read "$ST/keys/anchor.key"
# Which the client build key comes from: the edge asks the keys process to sign, and can't itself.
sb_errno edge EACCES read "$ST/keys/instance.key"
sb_errno edge EACCES read "$ST/keys/recording.key"
sb_errno edge EACCES read "$ST/keys/ssh-user-ca"
sb_errno edge EACCES list "$ST/keys/vault"
sb_errno edge EACCES read "$VAULT_FILE"
sb_errno edge EACCES read "$ST/tls/key.pem"
sb_errno edge EACCES create "$ST/probe-$$"
sb_errno edge EACCES read /etc/passwd
sb_errno edge EACCES create "/tmp/salsa-probe-$$-edge"
sb_errno edge EPERM signal "$OUTSIDE"
sb_ok edge connect "127.0.0.1:$SSHD_PORT"
[[ ! -e $ST/probe-$$ && ! -e /tmp/salsa-probe-$$-edge && ! -e /tmp/salsa-probe-$$-dialer ]] ||
  fail "a denied create left a file behind"
echo "ok: edge"

BIN=$(realpath "$SALSA_BIN")
sb_ok supervisor exec "$BIN"
jq -e '.status == 2' "$W/sb.json" >/dev/null ||
  fail "salsa with no arguments, run under the tree's profile, should exit 2 (its usage error): $(head -c 300 "$W/sb.json")"
sb_errno supervisor EACCES exec /bin/sh
sb_errno supervisor EACCES exec "$(command -v env)"
sb_errno supervisor EACCES mkfifo "$W/probe-fifo"
sb_errno supervisor EACCES symlink "$W/probe-link"
sb_errno supervisor EACCES bind 127.0.0.1:0
sb_errno supervisor EPERM signal "$OUTSIDE"
sb_ok supervisor create "$W/probe-plain"
sb_ok supervisor read /etc/passwd
sb_ok supervisor connect "127.0.0.1:$SSHD_PORT"
echo "ok: supervisor"
echo ok
