#!/usr/bin/env bash
# Gate 21: policies and target tags through the CLIs and the config, black-box.
# - `salsa policy schema`; `show` of the built-in (version 0, its hash, its four ids, the text byte
#   for byte); `check` of a valid file.
# - Each refusal, by check and by set, with nothing stored and no audit entry.
# - `set` from a file and from stdin: versions 1 and 2, `show` and `--json`, `policy.set` with
#   `previous`; the store's version 9 and its rows.
# - Tags: `--tag` (sorted, once each), the list's JSON and TAGS column, `target.added`'s tags, the
#   refusals, `--replace` clearing them; `[[target]] tags` in --dev; `[policy]`'s refusals.
set -euo pipefail
source "$REPO_ROOT/checks/21-per-action-policy-and-confirm/lib.sh"
trap cleanup19 EXIT
# The store's version as the build knows it: tools/checks/schema_version.py reads it from
# store.rs, so a new version is no edit here.
STORE_VERSION=$(python3 -I "$REPO_ROOT/tools/checks/schema_version.py")
export STORE_VERSION

CLI="cli:$(id -u)"
PIN="SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg"
STATE=$W/cli
mkdir -p "$STATE"
chmod 700 "$STATE"
entries() { "$SALSA_BIN" audit list --json --limit 0 --state-dir "$STATE" </dev/null | jq -c '.entries[]'; }

# 1. The schema and the built-in policy.
tcli schema policy schema
want_rc schema 0
for s in 'namespace Salsa' 'entity Agent' 'entity Target' 'type Call' 'tags: Set<String>' 'assurance: String' \
  'action "session.open", "shell.run", "secret.sudo", "shell.write", "file.read", "file.write"'; do
  grep -qF -- "$s" "$W/schema.out" || fail "salsa policy schema has no '$s': $(head -c 400 "$W/schema.out")"
done
tcli bi policy show --built-in
want_rc bi 0
tcli show0 policy show
want_rc show0 0
cmp -s "$W/bi.out" "$W/show0.out" || fail "with no policy set, show doesn't print the built-in"
BH=$(sha256sum "$W/bi.out" | cut -d' ' -f1)
for s in '@id("allow")' '@id("confirm-prod")' '@id("confirm-prod-input")' '@id("confirm-message")' '@hold("confirm")' \
  'resource.tags.contains("prod")' 'context.signal == ""'; do
  grep -qF -- "$s" "$W/bi.out" || fail "the built-in policy has no '$s'"
done
tcli show0j policy show --json
want_rc show0j 0
jq -e --arg h "$BH" --rawfile t "$W/bi.out" '(keys_unsorted == ["version", "sha256", "source", "set_at", "set_by",
    "policies", "text"]) and .version == 0 and .sha256 == $h and .source == "built-in" and .set_at == null
    and .set_by == null and .policies == ["allow", "confirm-prod", "confirm-prod-input", "confirm-message",
    "confirm-secret-type"] and .text == $t' \
  "$W/show0j.out" >/dev/null || fail "policy show --json: $(head -c 600 "$W/show0j.out")"
tcli ck policy check "$W/bi.out"
want_rc ck 0
[[ $(cat "$W/ck.out") == "ok: 5 policies (sha256 $BH)" ]] || fail "policy check printed '$(cat "$W/ck.out")'"
echo "ok: the schema and the built-in policy"

# 2. Refusals, each by check and by set: exit 1, the problem named, nothing stored.
bad() { # NAME TEXT-IN-STDERR (the file is $W/NAME.cedar)
  local cmd
  for cmd in check set; do
    tcli "$1-$cmd" policy "$cmd" "$W/$1.cedar"
    want_rc "$1-$cmd" 1
    grep -q '^salsa policy: ' "$W/$1-$cmd.err" || fail "$1 ($cmd): stderr isn't 'salsa policy: …': $(head -c 400 "$W/$1-$cmd.err")"
    grep -qF -- "$2" "$W/$1-$cmd.err" || fail "$1 ($cmd): stderr doesn't name '$2': $(head -c 600 "$W/$1-$cmd.err")"
  done
}
n0=$(entries | wc -l)
printf 'permit (principal action resource);\n' >"$W/syntax.cedar"
bad syntax 'salsa policy'
policy_file typo '@id("typo") forbid (principal, action, resource) when { resource.tag.contains("x") };'
bad typo 'tag'
policy_file role '@id("role") forbid (principal, action, resource) when { principal.role == "x" };'
bad role 'role'
policy_file act '@id("act") forbid (principal, action == Salsa::Action::"shell.exec", resource);'
bad act 'shell.exec'
policy_file approve '@id("h1") @hold("approve") permit (principal, action, resource);'
bad approve 'policy h1: @hold must be "confirm" or "approver", on a permit'
policy_file hforbid '@id("h2") @hold("confirm") forbid (principal, action, resource);'
bad hforbid 'policy h2: @hold must be "confirm" or "approver", on a permit'
policy_file tpl '@id("t1") permit (principal == ?principal, action, resource);'
bad tpl "policy t1: templates aren't supported"
policy_file dup '@id("allow") permit (principal, action == Salsa::Action::"file.read", resource);'
bad dup 'two policies have @id "allow"'
{
  cat "$W/bi.out"
  head -c 65536 /dev/zero | tr '\0' '/'
} >"$W/big.cedar"
bad big 'at most 65536 are allowed'
printf '\xff\xfe permit (principal, action, resource);\n' >"$W/latin.cedar"
bad latin "the policy isn't UTF-8"
[[ $(db 'SELECT count(*) FROM policies') == "[0]" ]] || fail "a refused policy was stored: $(db 'SELECT version, sha256 FROM policies')"
[[ $(entries | wc -l) == "$n0" ]] || fail "a refused policy appended an audit entry: $(entries | tail -n 2)"
tcli show1 policy show --json
jq -e --arg h "$BH" '.version == 0 and .sha256 == $h' "$W/show1.out" >/dev/null || fail "after refusals: $(head -c 300 "$W/show1.out")"
echo "ok: the refusals"

# 3. Versions: a file, then stdin.
policy_file p1 '@id("no-rm") forbid (principal, action == Salsa::Action::"shell.run", resource) when { context.command like "*rm -rf*" };'
policy_set p1
H1=$PH
[[ $(cat "$W/set-p1.out") == "policy version 1 (sha256 $H1)" ]] || fail "policy set printed '$(cat "$W/set-p1.out")'"
tcli show2 policy show
cmp -s "$W/p1.cedar" "$W/show2.out" || fail "policy show doesn't print version 1 byte for byte"
tcli show2j policy show --json
jq -e --arg h "$H1" --arg cli "$CLI" '.version == 1 and .sha256 == $h and .source == "set" and .set_by == $cli
    and (.set_at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$"))
    and .policies == ["allow", "confirm-prod", "confirm-prod-input", "confirm-message",
    "confirm-secret-type", "no-rm"]' "$W/show2j.out" >/dev/null ||
  fail "policy show --json after set: $(head -c 600 "$W/show2j.out")"
audit_has policy.set "^$CLI\$" '^policy$' "(. == {version: 1, sha256: \"$H1\", previous: \"$BH\"})"
policy_file p2 '@id("no-etc") forbid (principal, action == Salsa::Action::"file.write", resource) when { context.path like "/etc/*" };'
RC=0
SALSA_STATE_DIR=$STATE "$SALSA_BIN" policy set - <"$W/p2.cedar" >"$W/set-p2.out" 2>"$W/set-p2.err" || RC=$?
want_rc set-p2 0
H2=$(sha256sum "$W/p2.cedar" | cut -d' ' -f1)
[[ $(cat "$W/set-p2.out") == "policy version 2 (sha256 $H2)" ]] || fail "policy set - printed '$(cat "$W/set-p2.out")'"
audit_has policy.set "^$CLI\$" '^policy$' "(. == {version: 2, sha256: \"$H2\", previous: \"$H1\"})"
[[ $(db 'SELECT version, sha256, set_by FROM policies ORDER BY version' | jq -sc .) == \
  "$(jq -nc --arg a "$H1" --arg b "$H2" --arg c "$CLI" '[[1, $a, $c], [2, $b, $c]]')" ]] ||
  fail "the policies table: $(db 'SELECT version, sha256, set_by FROM policies')"
cmp -s "$W/p2.cedar" <(db 'SELECT text FROM policies WHERE version = 2' | jq -j '.[0]') ||
  fail "version 2's stored text isn't the file"
echo "ok: versions 1 and 2, audited"

# 4. The store's policy and tag tables; the two clipboard columns follow tags.
python3 -I - "$STATE/salsa.db" <<'PY' || fail "the store's schema"
import os
import sqlite3
import sys

c = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
v = c.execute("PRAGMA user_version").fetchone()[0]
cols = lambda t: [r[1] for r in c.execute(f"PRAGMA table_info({t})")]
# The build's version: version 14 adds open_sessions, version 15 preferences, and so on (store.rs).
if v != int(os.environ["STORE_VERSION"]):
    sys.exit(f"user_version {v}, want {os.environ['STORE_VERSION']}")
if cols("policies") != ["version", "sha256", "text", "set_at", "set_by"]:
    sys.exit(f"policies' columns {cols('policies')}")
# The clipboard columns follow tags, and the rdp login columns follow them (five more columns come
# after).
if cols("targets")[-15:-12] != ["tags", "clipboard", "clipboard_max_bytes"]:
    sys.exit(f"targets' columns don't have tags, clipboard and clipboard_max_bytes before the rdp login columns: {cols('targets')}")
PY
echo "ok: store version $STORE_VERSION, with version 9's tables"

# 5. Tags.
tcli t1 target add t1 --host 10.9.8.7 --port 22 --user u --host-key "$PIN" --role ops --tag prod --tag pci --tag prod
want_rc t1 0
tcli t2 target add t2 --host 10.9.8.8 --port 22 --user u --host-key "$PIN"
want_rc t2 0
tcli list target list --json
want_rc list 0
jq -e '[.targets[] | {name, tags, last: (keys_unsorted | .[-2:])}] == [{name: "t1", tags: ["pci", "prod"],
    last: ["tags", "source"]}, {name: "t2", tags: [], last: ["tags", "source"]}]
    and (.targets[0] | keys_unsorted | index("tags")) == ((.targets[0] | keys_unsorted | index("roles")) + 1)' \
  "$W/list.out" >/dev/null || fail "target list --json's tags: $(head -c 800 "$W/list.out")"
tcli table target list
want_rc table 0
read -r -a header <"$W/table.out"
[[ ${header[*]} == "NAME ADDRESS USER PRINCIPAL ROLES TAGS SOURCE" ]] || fail "target list's header: ${header[*]}"
grep -E '^t1 +10\.9\.8\.7:22 +u +t1/u +ops +pci,prod +cli *$' "$W/table.out" >/dev/null ||
  fail "target list's row for t1: $(cat "$W/table.out")"
grep -E '^t2 +10\.9\.8\.8:22 +u +t2/u +- +- +cli *$' "$W/table.out" >/dev/null ||
  fail "target list's row for t2: $(cat "$W/table.out")"
audit_has target.added '.' '^t1$' '(. == {replaced: false, host: "10.9.8.7", port: 22, user: "u", roles: ["ops"], tags: ["pci", "prod"]})'
n0=$(entries | wc -l)
tcli tb1 target add t1 --host 10.9.8.7 --port 22 --user u --host-key "$PIN" --tag Prod --replace
want_rc tb1 1
grep -qF -- --tag "$W/tb1.err" || fail "a tag with a capital: $(cat "$W/tb1.err")"
tcli tb2 target add t1 --host 10.9.8.7 --port 22 --user u --host-key "$PIN" --tag '' --replace
want_rc tb2 1
mapfile -t many < <(for i in $(seq 1 17); do printf -- '--tag\nt%s\n' "$i"; done)
tcli tb3 target add t1 --host 10.9.8.7 --port 22 --user u --host-key "$PIN" "${many[@]}" --replace
want_rc tb3 1
grep -qF -- --tag "$W/tb3.err" || fail "17 tags: $(cat "$W/tb3.err")"
[[ $(entries | wc -l) == "$n0" ]] || fail "a refused tag appended an audit entry"
tcli list2 target list --json
jq -e '.targets[0].tags == ["pci", "prod"]' "$W/list2.out" >/dev/null || fail "a refused add changed t1: $(head -c 400 "$W/list2.out")"
mapfile -t sixteen < <(for i in $(seq 1 16); do printf -- '--tag\nt%s\n' "$i"; done)
tcli t16 target add t1 --host 10.9.8.7 --port 22 --user u --host-key "$PIN" "${sixteen[@]}" --replace
want_rc t16 0
tcli tr target add t1 --host 10.9.8.7 --port 22 --user u --host-key "$PIN" --role ops --replace
want_rc tr 0
tcli list3 target list --json
jq -e '.targets[0].tags == []' "$W/list3.out" >/dev/null || fail "--replace without --tag kept tags: $(head -c 400 "$W/list3.out")"
audit_has target.added '.' '^t1$' '(. == {replaced: true, host: "10.9.8.7", port: 22, user: "u", roles: ["ops"], tags: []})'
echo "ok: tags in the inventory"

# 6. --dev's [[target]] tags, and [policy].
target_table() { # NAME TAGS-LINE
  printf '[[target]]\nname = "%s"\nkind = "ssh"\nhost = "127.0.0.1"\nport = 22\nuser = "u"\nhost_key_sha256 = "%s"\n%s\n\n' \
    "$1" "$PIN" "$2"
}
target_table p1 'tags = ["prod", "eu"]' >"$W/dev.toml"
target_table p2 '' >>"$W/dev.toml"
STATE=$W/devst
dev_start "$W/dev.toml"
tcli dev-list target list --json
want_rc dev-list 0
jq -e '[.targets[] | {name, tags, source}] == [{name: "p1", tags: ["eu", "prod"], source: "config"},
    {name: "p2", tags: [], source: "config"}]' "$W/dev-list.out" >/dev/null ||
  fail "--dev's provisioned tags: $(head -c 600 "$W/dev-list.out")"
salsa_stop || fail "salsa serve --dev didn't stop cleanly"
for v in '["BAD"]' '"prod"' '["a", 5]'; do
  target_table p1 "tags = $v" >"$W/badtag.toml"
  serve_rc badtag --dev --listen 127.0.0.1:0 --config "$W/badtag.toml"
  want_err badtag 1 tags
done
for t in 'confirm_ttl_s = 5' 'confirm_ttl_s = 3601' 'confirm_ttl_s = "300"' 'other = 1'; do
  { printf '[policy]\n%s\n\n' "$t"; target_table p1 ''; } >"$W/pol.toml"
  serve_rc pol --dev --listen 127.0.0.1:0 --config "$W/pol.toml"
  want_err pol 1 "${t%% *}"
done
{ printf '[policy]\nconfirm_ttl_s = 10\n\n'; target_table p1 ''; } >"$W/pol-ok.toml"
STATE=$W/polst
dev_start "$W/pol-ok.toml"
salsa_stop || fail "salsa serve --dev with [policy] confirm_ttl_s = 10 didn't stop cleanly"
echo "ok: [[target]] tags and [policy]"
echo ok
