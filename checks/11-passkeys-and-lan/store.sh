#!/usr/bin/env bash
# Gate 11: the store's version 2, black-box.
# - A version 1 database (with a target and its role, a user, a grant and a login session) is read by
#   the CLIs' lists, which show the old rows and leave its file as it was, byte for byte. A CLI that
#   writes upgrades it: version 2, with passkeys, users.passkey_handle and both indexes; every row
#   kept; the file still 0600; and the CLIs list the old rows.
# - Another version 1 database is upgraded by salsa serve at startup.
# - Each upgrade first keeps a backup of the store as it was (STATE/before-update/, 0600), says
#   where, and `salsa store restore` puts it back at version 1 with its rows. When the backup can't be
#   kept, neither a CLI nor salsa serve upgrades it, and they say so.
# - A database newer than the build's is refused, naming its version.
# - The versions after 2 sit on top of it: an upgrade ends at the build's version, with every table
#   the migrations make (the later ones empty) and the later columns' defaults on the old rows.
set -euo pipefail
source "$REPO_ROOT/checks/11-passkeys-and-lan/lib.sh"
trap login_cleanup EXIT
# The store's version (and tables) as the build knows them: tools/checks/schema_version.py reads
# them from store.rs, so a new version is no edit here.
STORE_VERSION=$(python3 -I "$REPO_ROOT/tools/checks/schema_version.py")
STORE_TABLES=$(python3 -I "$REPO_ROOT/tools/checks/schema_version.py" --tables)
export STORE_VERSION STORE_TABLES

# make_v1 DIR: a version 1 database in DIR, with one row per table.
make_v1() {
  mkdir -p "$1"
  chmod 700 "$1"
  python3 -I - "$1/salsa.db" <<'PY'
import os
import sqlite3
import sys

path = sys.argv[1]
os.close(os.open(path, os.O_CREAT | os.O_WRONLY, 0o600))
c = sqlite3.connect(path)
c.executescript("""
CREATE TABLE targets (
  name TEXT PRIMARY KEY, kind TEXT NOT NULL,
  host TEXT NOT NULL, port INTEGER NOT NULL, user TEXT NOT NULL,
  private_key_file TEXT NOT NULL,
  host_key_sha256 TEXT NOT NULL, max_sessions INTEGER NOT NULL, sudo_path TEXT NOT NULL,
  osc52 TEXT NOT NULL,
  osc8_schemes TEXT NOT NULL,
  source TEXT NOT NULL,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE target_roles (
  target TEXT NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  role TEXT NOT NULL, PRIMARY KEY (target, role));
CREATE TABLE users (
  id TEXT PRIMARY KEY,
  issuer TEXT NOT NULL, subject TEXT NOT NULL,
  email TEXT, email_verified INTEGER NOT NULL, name TEXT,
  created_at INTEGER NOT NULL, last_login_at INTEGER NOT NULL,
  UNIQUE (issuer, subject));
CREATE TABLE role_grants (
  email TEXT NOT NULL, role TEXT NOT NULL, created_at INTEGER NOT NULL,
  PRIMARY KEY (email, role));
CREATE TABLE login_sessions (
  token_sha256 BLOB PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  method TEXT NOT NULL,
  created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL);
CREATE INDEX target_roles_role ON target_roles(role);
CREATE INDEX role_grants_role ON role_grants(role);
PRAGMA user_version = 1;
INSERT INTO targets VALUES ('old-ssh', 'ssh', '127.0.0.1', 22, 'u', '/k',
  'SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg', 10, '/usr/bin/sudo', 'deny', '["http","https"]',
  'cli', 1, 1);
INSERT INTO target_roles VALUES ('old-ssh', 'ops');
INSERT INTO users VALUES ('u-000000000000000000000001', 'https://idp.example', 'sub-1', 'old@example.test',
  1, 'Old', 1, 1);
INSERT INTO role_grants VALUES ('old@example.test', 'ops', 1);
INSERT INTO login_sessions VALUES (zeroblob(32), 'u-000000000000000000000001', 'oidc', 1, 4102444800);
""")
c.commit()
c.close()
PY
}

# is_v2 FILE: version 2's schema, with make_v1's rows kept, and the file 0600. The upgrade goes on
# to the build's version: the later tables are there, empty, and the old target has the later
# columns' defaults (no tags; clipboard 'both' and 1048576).
is_v2() {
  python3 -I - "$1" <<'PY'
import json
import os
import sqlite3
import stat
import sys

path = sys.argv[1]
c = sqlite3.connect(f"file:{path}?mode=ro", uri=True)


def want(what, got, expected):
    if got != expected:
        sys.exit(f"FAIL: {path}: {what} is {got!r}, want {expected!r}")


# The upgrade goes on to the build's version, with every table the migrations make.
want("user_version", c.execute("PRAGMA user_version").fetchone()[0], int(os.environ["STORE_VERSION"]))
tables = sorted(r[0] for r in c.execute("SELECT name FROM sqlite_master WHERE type = 'table'"))
want("the tables", tables, json.loads(os.environ["STORE_TABLES"]))
cols = lambda t: [r[1] for r in c.execute(f"PRAGMA table_info({t})")]
want("passkeys' columns", cols("passkeys"), ["id", "user_id", "credential_id", "passkey", "created_at", "last_used_at"])
want("targets' columns", cols("targets"), ["name", "kind", "host", "port", "user", "host_key_sha256", "max_sessions",
                                            "sudo_path", "osc52", "osc8_schemes", "source", "created_at", "updated_at",
                                            "host_ca", "password_ref", "tags", "clipboard",
                                            "clipboard_max_bytes", "rdp_auth", "rdp_kdc", "rdp_kdc_cert_sha256",
                                            "rdp_realm", "rdp_spn_host", "rdp_credentials", "rdp_logon",
                                            "ws_url", "ws_headers", "ws_cert_sha256", "owner", "expires_at"])
want("users' columns", cols("users"), ["id", "issuer", "subject", "email", "email_verified", "name", "created_at",
                                        "last_login_at", "passkey_handle"])
indexes = {r[0] for r in c.execute("SELECT name FROM sqlite_master WHERE type = 'index'")}
for i in ("users_passkey_handle", "passkeys_user", "target_roles_role", "role_grants_role"):
    if i not in indexes:
        sys.exit(f"FAIL: {path} has no index {i} (it has {sorted(indexes)})")
for table, n in (("targets", 1), ("target_roles", 1), ("users", 1), ("role_grants", 1), ("login_sessions", 1),
                 ("passkeys", 0), ("service_principals", 0), ("principal_roles", 0), ("audit", 0),
                 ("oauth_clients", 0), ("oauth_grants", 0), ("oauth_refresh_tokens", 0), ("connector_tokens", 0),
                 ("jobs", 0), ("policies", 0)):
    want(f"the rows of {table}", c.execute(f"SELECT count(*) FROM {table}").fetchone()[0], n)
want("old-ssh's host", c.execute("SELECT host FROM targets WHERE name = 'old-ssh'").fetchone(), ("127.0.0.1",))
want("old-ssh's tags", c.execute("SELECT tags FROM targets WHERE name = 'old-ssh'").fetchone(), ("[]",))
want("old-ssh's clipboard columns",
     c.execute("SELECT clipboard, clipboard_max_bytes FROM targets WHERE name = 'old-ssh'").fetchone(),
     ("both", 1048576))
want("the user's passkey_handle", c.execute("SELECT passkey_handle FROM users").fetchone(), (None,))
want("the mode", oct(stat.S_IMODE(os.stat(path).st_mode)), oct(0o600))
PY
}

# A CLI's list reads a version 1 database's rows, and leaves it alone.
make_v1 "$STATE"
v1=$(sha256sum <"$STATE/salsa.db")
as_it_was() {
  [[ $(sha256sum <"$STATE/salsa.db") == "$v1" && $(ls -A "$STATE") == salsa.db ]] ||
    fail "salsa $1 changed a version 1 store: $(ls -lA "$STATE")"
}
tcli old-list target list --json
want_rc old-list 0
jq -e '.targets | length == 1 and .[0].name == "old-ssh"' "$W/old-list.out" >/dev/null ||
  fail "salsa target list of a version 1 store: $(head -c 400 "$W/old-list.out")"
as_it_was "target list"
for list in "user list" "principal list" "recording list" "provider list" "node list" "agent killed" "policy show"; do
  # shellcheck disable=SC2086  # two words
  tcli old-read $list
  want_rc old-read 0
  as_it_was "$list"
done

# kept STATE: the backup an upgrade of STATE's store kept, restored: version 1 again, its rows there.
kept() {
  local tar=$1/before-update/schema-1.tar
  [[ $(ls -A "$1/before-update") == schema-1.tar && $(stat -c %a "$tar") == 600 ]] ||
    fail "the upgrade kept $(ls -lA "$1/before-update" 2>&1)"
  "$SALSA_BIN" store restore "$tar" --state-dir "$1-back" >"$W/restore.out" 2>&1 || fail "$(cat "$W/restore.out")"
  python3 -I -c 'import sqlite3, sys
c = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
got = [c.execute(q).fetchone()[0] for q in ("PRAGMA user_version", "SELECT name FROM targets", "SELECT email FROM users")]
got == [1, "old-ssh", "old@example.test"] or sys.exit(f"the backup restored holds {got}")' "$1-back/salsa.db" ||
    fail "the backup kept isn't the store as it was"
}

# With no backup of it kept (here a file is in its directory's place), neither a command that writes
# nor salsa serve upgrades it.
touch "$STATE/before-update"
tcli unkept target remove not-there
want_rc unkept 1
rc=0
timeout 20 "$SALSA_BIN" serve --listen 127.0.0.1:0 --public-url http://localhost:1 --state-dir "$STATE" \
  >"$W/unkept-serve.out" 2>"$W/unkept-serve.err" </dev/null || rc=$?
[[ $rc == 1 ]] || fail "salsa serve with no backup kept exited $rc: $(cat "$W/unkept-serve.err")"
for err in unkept unkept-serve; do
  grep -qF "the store is as it was, at schema version 1" "$W/$err.err" || fail "$err said $(cat "$W/$err.err")"
done
[[ $(sha256sum <"$STATE/salsa.db") == "$v1" ]] || fail "a store with no backup kept was changed"
rm "$STATE/before-update"

# One that writes upgrades it (here a removal that finds nothing to remove), and keeps it as it was.
tcli upgrade target remove not-there
want_rc upgrade 1
grep -qF "the store moves from schema version 1 to $STORE_VERSION" "$W/upgrade.err" &&
  grep -qF "$STATE/before-update/schema-1.tar" "$W/upgrade.err" || fail "the upgrade said $(cat "$W/upgrade.err")"
kept "$STATE"
tcli list target list --json
want_rc list 0
jq -e '.targets | length == 1 and .[0].name == "old-ssh" and .[0].roles == ["ops"]' "$W/list.out" >/dev/null ||
  fail "salsa target list after the upgrade: $(head -c 400 "$W/list.out")"
is_v2 "$STATE/salsa.db"
tcli users user list --json
want_rc users 0
jq -e '(.users | map(.email)) == ["old@example.test"] and .users[0].roles == ["ops"]
    and .grants == [{"email": "old@example.test", "role": "ops"}]' "$W/users.out" >/dev/null ||
  fail "salsa user list after the upgrade: $(head -c 400 "$W/users.out")"

# A newer version is refused, naming it.
# (As a newer salsa moves one that takes its own version alone: application_id is the oldest version
# a store takes; one that takes this salsa's runs on it.)
python3 -I -c 'import sqlite3, sys; c = sqlite3.connect(sys.argv[1]); c.execute("PRAGMA user_version = 99"); c.execute("PRAGMA application_id = 99"); c.commit()' \
  "$STATE/salsa.db"
tcli newer target list
want_rc newer 1
grep -qF 'schema version 99' "$W/newer.err" || fail "the newer-schema message: $(cat "$W/newer.err")"

# salsa serve's edge upgrades one at startup.
STATE=$W/state-serve
make_v1 "$STATE"
fake_oidc "$W/login.toml"
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
serve_at "127.0.0.1:$PORT" "$W/login.toml"
salsa_stop || fail "salsa serve didn't stop cleanly"
is_v2 "$STATE/salsa.db"
kept "$STATE"
echo ok
