#!/usr/bin/env bash
# Gate 13: service principals and `salsa principal`, black-box.
# - keygen makes a 0600 PKCS#8 P-256 key and prints its public JWK; run again, it prints the same
#   JWK; a key file open to others, or a file that isn't a key, is refused.
# - add refuses bad names and roles, JWKs that aren't exactly a P-256 public key, a name that
#   exists and a key another principal has, and writes nothing then; --jwk - reads stdin.
# - list (the table and --json), and remove.
# - grant and revoke change its roles and keep its id; check names what it still needs to work on a
#   target, in order, each with its own cause, exits 1 while something is missing, and changes
#   nothing.
# - A version 2 database is upgraded to version 3, its rows kept (and on to the build's version).
# - With login mode running, a principal added gets a token at once, and once removed is
#   invalid_client (reason client).
set -euo pipefail
source "$REPO_ROOT/checks/13-service-principals-and-dpop/lib.sh"
trap login_cleanup EXIT
# The store's version (and tables) as the build knows them: tools/checks/schema_version.py reads
# them from store.rs, so a new version is no edit here.
STORE_VERSION=$(python3 -I "$REPO_ROOT/tools/checks/schema_version.py")
STORE_TABLES=$(python3 -I "$REPO_ROOT/tools/checks/schema_version.py" --tables)
export STORE_VERSION STORE_TABLES
STATE=$W/cli

plist() { # the --json listing, in $W/plist.out
  tcli plist principal list --json
  want_rc plist 0
}
bad_add() { # NAME WHAT ARGS...
  local name=$1 what=$2
  shift 2
  tcli "$name" principal add "$@"
  want_rc "$name" 1
  grep -q '^salsa principal: ' "$W/$name.err" || fail "add with $what printed: $(cat "$W/$name.err")"
}
thumbprint() { # JWK_FILE
  python3 -I -c '
import base64, hashlib, json, sys
j = json.load(open(sys.argv[1]))
c = json.dumps({"crv": j["crv"], "kty": j["kty"], "x": j["x"], "y": j["y"]}, separators=(",", ":"))
print(base64.urlsafe_b64encode(hashlib.sha256(c.encode()).digest()).decode().rstrip("="))' "$1"
}

# keygen: a new key, then the same JWK again; a key open to others and a file that isn't a key
# are refused.
tcli k1 principal keygen "$W/a.pem"
want_rc k1 0
[[ $(stat -c %a "$W/a.pem") == 600 ]] || fail "keygen made a.pem with mode $(stat -c %a "$W/a.pem"), want 600"
[[ $(head -n 1 "$W/a.pem") == '-----BEGIN PRIVATE KEY-----' ]] || fail "keygen's file isn't PKCS#8 PEM: $(head -n 1 "$W/a.pem")"
[[ $(wc -l <"$W/k1.out") == 1 ]] || fail "keygen printed $(wc -l <"$W/k1.out") lines, want 1"
jq -e '(keys == ["crv", "kty", "x", "y"]) and .kty == "EC" and .crv == "P-256"
  and (.x | test("^[A-Za-z0-9_-]{43}$")) and (.y | test("^[A-Za-z0-9_-]{43}$"))' "$W/k1.out" >/dev/null ||
  fail "keygen printed $(cat "$W/k1.out")"
tcli k1b principal keygen "$W/a.pem"
want_rc k1b 0
cmp -s "$W/k1.out" "$W/k1b.out" || fail "keygen of the existing key printed another JWK: $(cat "$W/k1b.out")"
cp -p "$W/a.pem" "$W/open.pem"
chmod 644 "$W/open.pem"
tcli k2 principal keygen "$W/open.pem"
want_rc k2 1
grep -q '^salsa principal: .*readable or writable by others' "$W/k2.err" || fail "keygen of a 0644 key printed: $(cat "$W/k2.err")"
(umask 077 && printf 'not a key\n' >"$W/junk.pem")
tcli k3 principal keygen "$W/junk.pem"
want_rc k3 1
grep -q '^salsa principal: ' "$W/k3.err" || fail "keygen of a file that isn't a key printed: $(cat "$W/k3.err")"
cp "$W/k1.out" "$W/a.jwk"
JKT=$(thumbprint "$W/a.jwk")

# add: every refusal writes nothing.
jq -c '. + {d: "AAAA"}' "$W/a.jwk" >"$W/d.jwk"
jq -c '.crv = "P-384"' "$W/a.jwk" >"$W/crv.jwk"
jq -c '.x = "AAAA"' "$W/a.jwk" >"$W/x.jwk"
jq -c '. + {kid: "k"}' "$W/a.jwk" >"$W/kid.jwk"
bad_add b1 "an upper-case name" Bad --jwk "$W/a.jwk"
bad_add b2 "a bad role" ok --jwk "$W/a.jwk" --role 'R!'
bad_add b3 "a JWK with d" ok --jwk "$W/d.jwk"
bad_add b4 "a P-384 JWK" ok --jwk "$W/crv.jwk"
bad_add b5 "a short x" ok --jwk "$W/x.jwk"
bad_add b6 "a JWK with another member" ok --jwk "$W/kid.jwk"
bad_add b7 "a missing file" ok --jwk "$W/none.jwk"
plist
jq -e '.principals == []' "$W/plist.out" >/dev/null || fail "refused adds wrote principals: $(cat "$W/plist.out")"

# add, then a name that exists and a key that another principal has.
tcli add1 principal add ci --jwk "$W/a.jwk" --role ops --role lab
want_rc add1 0
grep -qE '^added principal ci \(sp-[0-9a-f]{24}\)$' "$W/add1.out" || fail "add printed $(cat "$W/add1.out")"
ID=$(grep -o 'sp-[0-9a-f]\{24\}' "$W/add1.out")
tcli kb principal keygen "$W/b.pem"
want_rc kb 0
cp "$W/kb.out" "$W/b.jwk"
bad_add b8 "a name that exists" ci --jwk "$W/b.jwk"
grep -q 'exists' "$W/b8.err" || fail "a name that exists printed: $(cat "$W/b8.err")"
bad_add b9 "a key another principal has" other --jwk "$W/a.jwk"
grep -q 'ci' "$W/b9.err" || fail "a key another principal has doesn't name ci: $(cat "$W/b9.err")"

# --jwk - reads stdin.
rc=0
SALSA_STATE_DIR=$STATE "$SALSA_BIN" principal add bot --jwk - <"$W/b.jwk" >"$W/add2.out" 2>"$W/add2.err" || rc=$?
((rc == 0)) || fail "add --jwk - exited $rc: $(cat "$W/add2.err")"

# list, as JSON and as a table.
plist
jq -e --arg id "$ID" --arg jkt "$JKT" '(keys == ["principals"]) and (.principals | length == 2)
  and all(.principals[]; (keys == ["created_at", "id", "jkt", "name", "roles"])
    and (.id | test("^sp-[0-9a-f]{24}$")) and (.jkt | test("^[A-Za-z0-9_-]{43}$"))
    and (.created_at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$")))
  and .principals[0].name == "bot" and .principals[0].roles == []
  and .principals[1].name == "ci" and .principals[1].id == $id and .principals[1].jkt == $jkt
  and .principals[1].roles == ["lab", "ops"]' "$W/plist.out" >/dev/null ||
  fail "principal list --json: $(cat "$W/plist.out")"
tcli tbl principal list
want_rc tbl 0
head -n 1 "$W/tbl.out" | grep -qE '^NAME +ID +ROLES +KEY$' || fail "the table's header: $(head -n 1 "$W/tbl.out")"
grep -qE "^ci +$ID +lab,ops +$JKT\$" "$W/tbl.out" || fail "the table has no row for ci: $(cat "$W/tbl.out")"
grep -qE '^bot +sp-[0-9a-f]{24} +- +[A-Za-z0-9_-]{43}$' "$W/tbl.out" || fail "the table has no row for bot: $(cat "$W/tbl.out")"

# check: each gap by its own cause; grant closes the role's; revoke opens it again.
says() { # NAME WHAT_IS_WRONG REGEX...: principal check ci --target desk-1 exits 1 and has each line
  local name=$1 what=$2 want
  shift 2
  tcli "$name" principal check ci --target desk-1
  want_rc "$name" 1
  for want in "$@"; do
    grep -qE "$want" "$W/$name.out" || fail "check with $what has no line $want: $(cat "$W/$name.out")"
  done
}
says c1 "no target" '^principal +ok +ci,' '^target +missing +no target is named desk-1\.' '^provider +missing +no LLM provider is set up'
desk=(target add desk-1 --host 192.0.2.1 --port 22 --user alice --host-key SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg)
tcli d1 "${desk[@]}"
want_rc d1 0
says c2 "a target of no role" '^target +ok ' '^role +missing +ci has lab, ops, and desk-1 admits no role, so nobody may use it'
tcli d2 "${desk[@]}" --role desks --replace
want_rc d2 0
says c3 "a target of another role" '^role +missing .*desk-1 admits desks\..*: salsa principal grant ci desks$'
tcli g0 principal grant nobody desks
want_rc g0 1
grep -q 'no principal named nobody' "$W/g0.err" || fail "a grant to an unknown principal printed: $(cat "$W/g0.err")"
tcli g1 principal grant ci desks
want_rc g1 0
grep -qx 'granted desks to ci' "$W/g1.out" || fail "grant printed $(cat "$W/g1.out")"
says c4 "the role granted" '^role +ok +desks, which desk-1 admits$'
plist
jq -e --arg id "$ID" '.principals[1] | .id == $id and .roles == ["desks", "lab", "ops"]' "$W/plist.out" >/dev/null ||
  fail "after grant: $(cat "$W/plist.out")"
tcli g2 principal revoke ci desks
want_rc g2 0
says c5 "the role revoked" '^role +missing '
plist
jq -e --arg id "$ID" '.principals[1] | .id == $id and .roles == ["lab", "ops"]' "$W/plist.out" >/dev/null ||
  fail "after revoke: $(cat "$W/plist.out")"
tcli c6 principal check cd --target desk-1
want_rc c6 1
grep -qE '^principal +missing +no service principal is named cd\.' "$W/c6.out" || fail "check of an unknown principal printed $(cat "$W/c6.out")"

# remove.
tcli r0 principal remove nobody
want_rc r0 1
grep -q 'no principal named nobody' "$W/r0.err" || fail "removing an unknown principal printed: $(cat "$W/r0.err")"
tcli r1 principal remove bot
want_rc r1 0
grep -qx 'removed principal bot' "$W/r1.out" || fail "remove printed $(cat "$W/r1.out")"
plist
jq -e '[.principals[].name] == ["ci"]' "$W/plist.out" >/dev/null || fail "after remove: $(cat "$W/plist.out")"

# A version 2 database becomes version 3, its rows kept, and then the versions after it.
STATE=$W/v2
mkdir -p "$STATE"
chmod 700 "$STATE"
python3 -I - "$STATE/salsa.db" <<'PY'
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
PRAGMA user_version = 2;
INSERT INTO targets VALUES ('old-ssh', 'ssh', '127.0.0.1', 22, 'u', '/k',
  'SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg', 10, '/usr/bin/sudo', 'deny', '["http","https"]',
  'cli', 1, 1);
INSERT INTO target_roles VALUES ('old-ssh', 'ops');
INSERT INTO users VALUES ('u-000000000000000000000001', 'https://idp.example', 'sub-1', 'old@example.test',
  1, 'Old', 1, 1, zeroblob(16));
INSERT INTO role_grants VALUES ('old@example.test', 'ops', 1);
INSERT INTO login_sessions VALUES (zeroblob(32), 'u-000000000000000000000001', 'oidc', 1, 4102444800);
INSERT INTO passkeys VALUES ('pk-1', 'u-000000000000000000000001', zeroblob(16), '{}', 1, NULL);
""")
c.commit()
c.close()
PY
# A command that writes upgrades it (a list leaves the store as it is: gate 11's store.sh).
tcli v2write principal remove nobody
want_rc v2write 1
plist
jq -e '.principals == []' "$W/plist.out" >/dev/null || fail "principal list on the upgraded store: $(cat "$W/plist.out")"
python3 -I - "$STATE/salsa.db" <<'PY'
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


# The versions after 3, to the build's, follow it in the same upgrade, with every table the
# migrations make.
want("user_version", c.execute("PRAGMA user_version").fetchone()[0], int(os.environ["STORE_VERSION"]))
tables = sorted(r[0] for r in c.execute("SELECT name FROM sqlite_master WHERE type = 'table'"))
want("the tables", tables, json.loads(os.environ["STORE_TABLES"]))
cols = lambda t: [r[1] for r in c.execute(f"PRAGMA table_info({t})")]
want("service_principals' columns", cols("service_principals"), ["id", "name", "jwk", "jkt", "created_at"])
want("principal_roles' columns", cols("principal_roles"), ["principal", "role"])
indexes = {r[0] for r in c.execute("SELECT name FROM sqlite_master WHERE type = 'index'")}
for i in ("principal_roles_role", "users_passkey_handle", "passkeys_user", "target_roles_role", "role_grants_role"):
    if i not in indexes:
        sys.exit(f"FAIL: {path} has no index {i} (it has {sorted(indexes)})")
for table, n in (("targets", 1), ("target_roles", 1), ("users", 1), ("role_grants", 1), ("login_sessions", 1),
                 ("passkeys", 1), ("service_principals", 0), ("principal_roles", 0)):
    want(f"the rows of {table}", c.execute(f"SELECT count(*) FROM {table}").fetchone()[0], n)
want("the mode", oct(stat.S_IMODE(os.stat(path).st_mode)), oct(0o600))
PY

# A running server: a principal added gets a token at once; once removed, invalid_client.
login_mode
principal live ops
tok t1 "$W/live.json"
answered t1 200
jq -e --arg sp "$SP" '.body.token_type == "DPoP"' "$W/t1.out" >/dev/null || fail "the token: $(cat "$W/t1.out")"
[[ $(token_claims "$(jq -r .body.access_token "$W/t1.out")" | jq -r .sub) == "$SP" ]] ||
  fail "the token's sub isn't $SP"
tcli rm-live principal remove live
want_rc rm-live 0
mark
tok t2 "$W/live.json"
answered t2 401 invalid_client
refused token client client
echo ok
