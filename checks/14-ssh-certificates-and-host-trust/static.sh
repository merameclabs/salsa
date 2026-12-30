#!/usr/bin/env bash
# Gate 14: no static key is left.
# - private_key_file in --dev's config is refused, naming `salsa ca show`; `salsa target add --key`
#   is a usage error.
# - `salsa target list --json`'s exact shape, with principal and host_ca (and the later fields), and
#   its PRINCIPAL column (and TAGS).
# - A --user with a space or a tab is refused, naming --user.
# - A version 3 database becomes version 4: private_key_file gone, host_ca added, its rows, pins,
#   roles and principals kept. The upgrade goes on to the build's version, with the later tables and
#   columns; a newer version (99) is refused.
# - After sessions, the state directory's only private keys are keys/ssh-user-ca,
#   dev-agent-key.pem and tls/key.pem, and every `Accepted publickey` is ED25519-CERT.
set -euo pipefail
source "$REPO_ROOT/checks/14-ssh-certificates-and-host-trust/lib.sh"
trap cleanup14 EXIT
# The store's version as the build knows it: tools/checks/schema_version.py reads it from
# store.rs, so a new version is no edit here.
STORE_VERSION=$(python3 -I "$REPO_ROOT/tools/checks/schema_version.py")
export STORE_VERSION

PIN="SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg"

# The config and the CLI refuse static keys.
printf '[[target]]\nname = "old"\nkind = "ssh"\nhost = "127.0.0.1"\nport = 22\nuser = "u"\nprivate_key_file = "/k"\nhost_key_sha256 = "%s"\n' \
  "$PIN" >"$W/old.toml"
serve_rc old --dev --listen 127.0.0.1:0 --config "$W/old.toml"
want_err old 1 private_key_file
grep -qF 'salsa ca show' "$W/old.err" || fail "the private_key_file error doesn't point at salsa ca show: $(cat "$W/old.err")"
STATE=$W/cli
tcli key target add a --host 10.9.8.7 --port 22 --user alice --key /k --host-key "$PIN"
want_rc key 2

# The listing.
tcli add target add a --host 10.9.8.7 --port 22 --user alice --host-key "$PIN"
want_rc add 0
[[ $(cat "$W/add.out") == "added target a" ]] || fail "add printed '$(cat "$W/add.out")'"
tcli list target list --json
want_rc list 0
# The later fields: password_ref, tags, cert_sha256, clipboard and clipboard_max_bytes, an rdp
# target's login fields (null for an ssh target), a WebSocket target's url and headers and a sandbox
# target's owner and expires_at (null here), and an rdp target's audio (null here).
jq -e --arg pin "$PIN" '. == {targets: [{name: "a", kind: "ssh", host: "10.9.8.7", port: 22, user: "alice",
    principal: "a/alice", host_key_sha256: $pin, host_ca: null, cert_sha256: null, max_sessions: 10, sudo_path: "/usr/bin/sudo",
    password_ref: null, osc52: "deny", osc8_schemes: ["http", "https"], roles: [], tags: [], source: "cli",
    clipboard: null, clipboard_max_bytes: null, audio: null,
    auth: null, kdc: null, kdc_cert_sha256: null, realm: null, spn_host: null, credentials: null, logon: null,
    url: null, headers: null, owner: null, expires_at: null}]}' "$W/list.out" >/dev/null ||
  fail "target list --json: $(cat "$W/list.out")"
tcli table target list
want_rc table 0
read -r -a header <"$W/table.out"
[[ ${header[*]} == "NAME ADDRESS USER PRINCIPAL ROLES TAGS SOURCE" ]] || fail "target list's header: ${header[*]}"
grep -E '^a +10\.9\.8\.7:22 +alice +a/alice +- +- +cli *$' "$W/table.out" >/dev/null ||
  fail "target list's row for a: $(cat "$W/table.out")"
for u in 'al ice' $'al\tice'; do
  tcli bad-user target add b --host 10.9.8.7 --port 22 --user "$u" --host-key "$PIN"
  want_rc bad-user 1
  grep -qF -- --user "$W/bad-user.err" || fail "a user with whitespace: $(cat "$W/bad-user.err")"
done

# A version 3 database.
V3=$W/v3
mkdir -p "$V3"
chmod 700 "$V3"
python3 -I - "$V3/salsa.db" <<'PY'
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
ALTER TABLE users ADD COLUMN passkey_handle BLOB;
CREATE UNIQUE INDEX users_passkey_handle ON users(passkey_handle);
CREATE TABLE passkeys (
  id TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  credential_id BLOB NOT NULL UNIQUE,
  passkey TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  last_used_at INTEGER);
CREATE INDEX passkeys_user ON passkeys(user_id);
CREATE TABLE service_principals (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  jwk TEXT NOT NULL,
  jkt TEXT NOT NULL UNIQUE,
  created_at INTEGER NOT NULL);
CREATE TABLE principal_roles (
  principal TEXT NOT NULL REFERENCES service_principals(id) ON DELETE CASCADE,
  role TEXT NOT NULL, PRIMARY KEY (principal, role));
CREATE INDEX principal_roles_role ON principal_roles(role);
PRAGMA user_version = 3;
INSERT INTO targets VALUES ('old-ssh', 'ssh', '127.0.0.1', 22, 'u', '/k',
  'SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg', 10, '/usr/bin/sudo', 'deny', '["http","https"]',
  'cli', 1, 1);
INSERT INTO target_roles VALUES ('old-ssh', 'ops');
INSERT INTO target_roles VALUES ('old-ssh', 'lab');
INSERT INTO service_principals VALUES ('sp-000000000000000000000001', 'ci',
  '{"kty":"EC","crv":"P-256","x":"x","y":"y"}', 'jkt-1', 1);
INSERT INTO principal_roles VALUES ('sp-000000000000000000000001', 'ops');
""")
c.commit()
c.close()
PY
STATE=$V3
# A command that writes upgrades it (a list leaves the store as it is: gate 11's store.sh).
tcli v3write target remove not-there
want_rc v3write 1
tcli v3list target list --json
want_rc v3list 0
jq -e --arg pin "$PIN" '.targets == [{name: "old-ssh", kind: "ssh", host: "127.0.0.1", port: 22, user: "u",
    principal: "old-ssh/u", host_key_sha256: $pin, host_ca: null, cert_sha256: null, max_sessions: 10, sudo_path: "/usr/bin/sudo",
    password_ref: null, osc52: "deny", osc8_schemes: ["http", "https"], roles: ["lab", "ops"], tags: [], source: "cli",
    clipboard: null, clipboard_max_bytes: null, audio: null,
    auth: null, kdc: null, kdc_cert_sha256: null, realm: null, spn_host: null, credentials: null, logon: null,
    url: null, headers: null, owner: null, expires_at: null}]' \
  "$W/v3list.out" >/dev/null ||
  fail "target list after the upgrade: $(cat "$W/v3list.out")"
python3 -I - "$V3/salsa.db" <<'PY'
import os
import sqlite3
import sys

path = sys.argv[1]
c = sqlite3.connect(f"file:{path}?mode=ro", uri=True)


def want(what, got, expected):
    if got != expected:
        sys.exit(f"FAIL: {path}: {what} is {got!r}, want {expected!r}")


# The versions after 4, to the build's, follow it in the same upgrade, and add their tables and
# columns: password_ref, the audit table, the OAuth tables, connector tokens and jobs' owners,
# policies and targets' tags, the kill log, targets' clipboard and clipboard_max_bytes, an rdp
# target's login fields (rdp_*), WebSocket and sandbox targets' columns, the open_sessions table and
# the preferences table among them.
want("user_version", c.execute("PRAGMA user_version").fetchone()[0], int(os.environ["STORE_VERSION"]))
want("targets' columns", [r[1] for r in c.execute("PRAGMA table_info(targets)")],
     ["name", "kind", "host", "port", "user", "host_key_sha256", "max_sessions", "sudo_path", "osc52",
      "osc8_schemes", "source", "created_at", "updated_at", "host_ca", "password_ref", "tags",
      "clipboard", "clipboard_max_bytes", "rdp_auth", "rdp_kdc",
      "rdp_kdc_cert_sha256", "rdp_realm", "rdp_spn_host", "rdp_credentials", "rdp_logon",
      "ws_url", "ws_headers", "ws_cert_sha256", "owner", "expires_at"])
want("old-ssh's trust", c.execute("SELECT host_key_sha256, host_ca, password_ref FROM targets").fetchall(),
     [("SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg", "", "")])
want("target_roles", sorted(c.execute("SELECT target, role FROM target_roles").fetchall()),
     [("old-ssh", "lab"), ("old-ssh", "ops")])
want("the principals", c.execute("SELECT name FROM service_principals").fetchall(), [("ci",)])
want("principal_roles", c.execute("SELECT role FROM principal_roles").fetchall(), [("ops",)])
PY
# (As a newer salsa moves one that takes its own version alone: application_id is the oldest version
# a store takes; one that takes this salsa's runs on it.)
python3 -I -c 'import sqlite3, sys; c = sqlite3.connect(sys.argv[1]); c.execute("PRAGMA user_version = 99"); c.execute("PRAGMA application_id = 99"); c.commit()' \
  "$V3/salsa.db"
tcli newer target list
want_rc newer 1
grep -qF 'schema version 99' "$W/newer.err" || fail "the newer-schema message: $(cat "$W/newer.err")"

# Sessions, then what the state directory and the sshd show.
sshd_up a
allow a dev-ssh
ttable dev-ssh a pin >"$W/dev.toml"
devserve "$W/dev" "$W/dev.toml"
trust a "$W/dev"
"$DEV" probe term --url "$SWP" --insecure --target dev-ssh --open-then-close >"$W/term.out" 2>&1 ||
  fail "the terminal session failed: $(tail -c 300 "$W/term.out")"
acli exec1 "$AF" exec dev-ssh -- true
want_rc exec1 0
mapfile -t keys < <(cd "$W/dev" && grep -rlF 'PRIVATE KEY' . | sed 's|^\./||' | sort)
[[ ${keys[*]} == "dev-agent-key.pem keys/ssh-user-ca tls/key.pem" ]] ||
  fail "the state directory's private keys: ${keys[*]}; want dev-agent-key.pem, keys/ssh-user-ca and tls/key.pem"
grep -qF 'Accepted publickey' "$(sj a log_file)" || fail "sshd a accepted no login"
if grep -F 'Accepted publickey' "$(sj a log_file)" | grep -vqF ' ED25519-CERT '; then
  fail "sshd a accepted a login that wasn't a certificate: $(grep -F 'Accepted publickey' "$(sj a log_file)")"
fi
echo ok
