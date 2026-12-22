#!/usr/bin/env bash
# Gate 12: the test vectors.
# - testdata/paseto/v4.json is paseto-standard's test-vectors file, byte for byte, with its ISC
#   licence beside it.
# - testdata/swp/pop.json has the four proof-of-possession cases. Each is complete, its input is
#   built from its parts, its jkt is its JWK's RFC 7638 thumbprint, and its signature has the case's
#   form. The Rust and TypeScript tests verify the signatures.
# - The SWP golden vectors have a valid Challenge, a valid Proof and a Hello with a ticket, the
#   invalid cases by name, and hello-reserved-tag-ignored on tag 63.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
cd "$REPO_ROOT"
C0=checks/00-walking-skeleton

p=testdata/paseto/v4.json
[[ -f $p ]] || fail "$p is missing"
sum=$(sha256sum "$p" | cut -d' ' -f1)
[[ $sum == 0b72948b65d1f73f574c9ad2aa3481ec27bf8c632f5f6e1596cd41f5b9703387 ]] ||
  fail "$p's SHA-256 is $sum, not that of the file at paseto-standard/test-vectors 32d7406"
head -n 1 testdata/paseto/LICENSE 2>/dev/null | grep -q '^ISC License' ||
  fail "testdata/paseto/LICENSE isn't the vectors' ISC licence"

python3 -I - testdata/swp/pop.json <<'PY'
import base64, hashlib, json, re, sys

def fail(msg):
    sys.exit(f"FAIL: {msg}")

def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()

def unb64(s):
    if not re.fullmatch(r"[A-Za-z0-9_-]*", s):
        fail(f"{s[:20]}… isn't base64url without padding")
    return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))

try:
    cases = json.load(open(sys.argv[1]))["cases"]
except (OSError, ValueError, KeyError) as e:
    fail(f"{sys.argv[1]} isn't {{\"cases\": [...]}}: {e}")
names = sorted(c.get("name") for c in cases)
if names != ["der-signature", "input-changed", "other-key", "valid"]:
    fail(f"the cases are {names}, want der-signature, input-changed, other-key and valid")
keys = ["edge", "input", "jkt", "jwk", "name", "nonce", "signature", "ticket", "transport", "valid"]
for c in cases:
    n = c["name"]
    if sorted(c) != keys:
        fail(f"case {n} has the members {sorted(c)}, want {keys}")
    jwk = c["jwk"]
    if sorted(jwk) != ["crv", "kty", "x", "y"] or jwk["kty"] != "EC" or jwk["crv"] != "P-256":
        fail(f"case {n}'s jwk isn't exactly kty EC, crv P-256, x and y: {jwk}")
    if len(unb64(jwk["x"])) != 32 or len(unb64(jwk["y"])) != 32:
        fail(f"case {n}'s x and y aren't 32 bytes each")
    canon = json.dumps({"crv": "P-256", "kty": "EC", "x": jwk["x"], "y": jwk["y"]}, separators=(",", ":"))
    if c["jkt"] != b64(hashlib.sha256(canon.encode()).digest()):
        fail(f"case {n}'s jkt isn't its jwk's RFC 7638 thumbprint")
    if len(unb64(c["nonce"])) != 32 or not c["ticket"].startswith("v4.public."):
        fail(f"case {n}'s nonce isn't 32 bytes, or its ticket isn't v4.public")
    if not re.fullmatch(r"e-[0-9a-f]{24}", c["edge"]) or c["transport"] != "wss":
        fail(f"case {n}'s edge or transport is wrong: {c['edge']} {c['transport']}")
    want = "\n".join(["salsa-pop-v1", c["nonce"], b64(hashlib.sha256(c["ticket"].encode()).digest()),
                      c["edge"], c["transport"]])
    if c["input"] != want:
        fail(f"case {n}'s input isn't built from its parts: {c['input']!r}, want {want!r}")
    sig = unb64(c["signature"])
    if n == "der-signature":
        if len(sig) == 64 or sig[:1] != b"\x30":
            fail("der-signature's signature isn't in DER form")
    elif len(sig) != 64:
        fail(f"case {n}'s signature is {len(sig)} bytes, not 64")
    if c["valid"] is not (n == "valid"):
        fail(f"case {n} has valid = {c['valid']}")
print(f"ok: {len(cases)} PoP cases")
PY

f=testdata/swp/vectors.json
bash "$C0/vectors-cover.sh" 0:Challenge 0:Proof >/dev/null
jq -e '[.cases[] | select(.kind == "message" and .channel == 0 and .error == null and .message.type? == "Hello"
  and (.message.ticket | type == "string" and startswith("v4.public.")))] | length > 0' "$f" >/dev/null ||
  fail "no valid Hello vector with a ticket"
jq -e '[.cases[] | select(.kind == "message" and .channel == 0 and .error == null and .message.type? == "Challenge"
  and (.message.nonce | test("^[0-9a-f]{64}$")))] | length > 0' "$f" >/dev/null || fail "no valid Challenge vector with a 32-byte nonce"
jq -e '[.cases[] | select(.kind == "message" and .channel == 0 and .error == null and .message.type? == "Proof"
  and (.message.signature | test("^[0-9a-f]{128}$")))] | length > 0' "$f" >/dev/null || fail "no valid Proof vector with a 64-byte signature"
for c in hello-ticket-4097-bytes:invalid_value challenge-nonce-31-bytes:invalid_value \
  challenge-missing-nonce:missing_field proof-signature-63-bytes:invalid_value proof-missing-signature:missing_field; do
  jq -e --arg n "${c%%:*}" --arg e "${c#*:}" '[.cases[] | select(.name == $n and .kind == "message" and .channel == 0
    and .error == $e)] | length == 1' "$f" >/dev/null || fail "no $f case ${c%%:*} with error ${c#*:} on channel 0"
done
jq -e '[.cases[] | select(.name == "hello-reserved-tag-ignored" and .hex == "0101010102076465736b746f703f067469636b6574"
  and .canonical_hex == "0101010102076465736b746f70"
  and .message == {"type": "Hello", "versions": [1], "client_mode": "desktop"})] | length == 1' "$f" >/dev/null ||
  fail "hello-reserved-tag-ignored must carry its unknown field on tag 63"
echo "ok: the PASETO vectors, the PoP vectors and the SWP vectors"
