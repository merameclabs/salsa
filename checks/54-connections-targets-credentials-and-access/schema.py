#!/usr/bin/env python3
"""Gate 54: the server's checks agree with the published schema. Run with `python3 -I`.

    schema.py URL CA_FILE

Against `salsa serve --dev` at URL (schema.sh), as --dev's browser, an admin. A corpus of
TargetSettings documents (every kind and alternative, each member removed, each rule broken, a member
added) and of SecretWrite bodies, each PUT with `If-None-Match: *`:
- what api/openapi.json's schema accepts, the server accepts (201) and reads back normalized (pins in
  lowercase, the realm in uppercase, roles sorted, a host CA without its comment); each is deleted by
  its tag;
- what the schema refuses, the server refuses: 400 invalid_request, with a body FieldError whose
  pointer is on the same branch as one of the schema's failing members, the deepest errors through
  each oneOf's alternatives (one pointer is a prefix of the other);
- each server-only rule (SERVER_ONLY) is refused at its pointer, though the schema accepts
  the document; for secrets, a value under 8 bytes bound to a target that isn't a vnc or rdp target.
It also checks that @salsa/api's TargetSettingsSchema is the document's TargetSettings as a
standalone JSON Schema. It prints every problem it finds, and exits 1 if there were any.
"""

from __future__ import annotations

import base64
import copy
import json
import os
import ssl
import struct
import sys
import urllib.error
import urllib.request
from pathlib import Path

from jsonschema import Draft202012Validator
from jsonschema.exceptions import best_match
from referencing import Registry
from referencing.jsonschema import DRAFT202012

ROOT = Path(os.environ.get("REPO_ROOT", "."))
DOC_URI = "urn:salsa:openapi"
problems: list[str] = []


def bad(text: str) -> None:
    problems.append(text)
    print(f"FAIL: {text}", file=sys.stderr)


def ssh_string(b: bytes) -> bytes:
    return struct.pack(">I", len(b)) + b


ED25519 = "ssh-ed25519 " + base64.b64encode(ssh_string(b"ssh-ed25519") + ssh_string(bytes(range(32)))).decode()
RSA = "ssh-rsa " + base64.b64encode(ssh_string(b"ssh-rsa") + ssh_string(b"\x01\x00\x01") + ssh_string(b"\x00" * 65)).decode()
PIN = "SHA256:" + "Ab+/" * 10 + "Ab+"
HEX = "0123456789abcdef" * 4

SSH = {"name": "", "kind": "ssh", "address": {"type": "tcp", "host": "192.0.2.10", "port": 22}, "user": "u",
       "host_trust": {"type": "pin", "sha256": PIN}, "password_ref": None, "max_sessions": 10,
       "sudo_path": "/usr/bin/sudo", "osc52": "deny", "osc8_schemes": ["http", "https"], "files": "both",
       "roles": ["ops"], "tags": []}
SSH_WS = {**SSH, "address": {"type": "websocket", "url": "wss://a.example/ssh",
                             "headers": [{"name": "x-token", "secret_ref": "tok-1"}], "cert_sha256": None},
          "host_trust": {"type": "ca", "public_key": ED25519}, "password_ref": "ssh-pw", "tags": ["prod"]}
VNC = {"name": "", "kind": "vnc", "address": {"type": "tcp", "host": "192.0.2.11", "port": 5900},
       "user": None, "password_ref": "vnc-pw", "cert_sha256": None, "cert_ca": None, "clipboard": {"mode": "both", "max_bytes": 1048576, "formats": "text-html-image", "max_image_bytes": 8388608},
       "files": "both", "files_via": None, "roles": [], "tags": []}
VNC_WS = {**VNC, "address": {"type": "websocket", "url": "wss://b.example/websockify", "headers": [], "cert_sha256": HEX},
          "password_ref": None, "clipboard": {"mode": "off", "max_bytes": 1, "formats": "text-html-image", "max_image_bytes": 8388608}, "files": "download"}
RDP = {"name": "", "kind": "rdp", "address": {"type": "tcp", "host": "win1.corp.example", "port": 3389},
       "cert_sha256": HEX,
       "login": {"auth": {"type": "kerberos", "realm": "CORP.EXAMPLE", "kdc": "tcp://kdc.corp.example",
                          "kdc_cert_sha256": None, "spn_host": None},
                 "credentials": {"type": "vault", "user": "svc", "password_ref": "rdp-pw"},
                 "logon": "restricted-admin"},
       "clipboard": {"mode": "to-remote", "max_bytes": 4096, "formats": "text-html-image", "max_image_bytes": 8388608}, "audio": "on",
       "class": "full", "session_hosts": [], "files": "off", "files_via": None, "roles": ["ops", "lab"], "tags": []}
RDP_NTLM = {**RDP, "address": {"type": "tcp", "host": "192.0.2.12", "port": 3389}, "class": "lean", "audio": "off",
            "login": {"auth": {"type": "ntlm"}, "credentials": {"type": "prompt"}, "logon": "delegate"}}
RDP_PROXY = copy.deepcopy(RDP)
RDP_PROXY["login"]["auth"].update(kdc="https://kdcproxy.corp.example/KdcProxy", kdc_cert_sha256=HEX)
RDP_NTLM_VAULT = {**RDP_NTLM, "login": {"auth": {"type": "ntlm"},
                                        "credentials": {"type": "vault", "user": "CORP\\svc", "password_ref": "rdp-pw"},
                                        "logon": "delegate"}}
# A Mac's: the user Apple Remote Desktop authentication sends with the password.
VNC_ARD = {**VNC, "user": "Ada Example"}
# VeNCrypt's: the VNC server's certificate pin.
VNC_TLS = {**VNC, "cert_sha256": HEX}
BASES = {"ssh": SSH, "ssh-ws": SSH_WS, "vnc": VNC, "vnc-ws": VNC_WS, "vnc-ard": VNC_ARD, "vnc-tls": VNC_TLS,
         "rdp": RDP, "rdp-ntlm": RDP_NTLM,
         "rdp-proxy": RDP_PROXY, "rdp-ntlm-vault": RDP_NTLM_VAULT}


def at(doc: dict, path: str, value) -> dict:
    """A copy of doc with the member at the slash-separated path set (or removed, for REMOVE)."""
    out = copy.deepcopy(doc)
    *parents, last = path.split("/")
    node = out
    for p in parents:
        node = node[int(p)] if isinstance(node, list) else node[p]
    if value is REMOVE:
        del node[last]
    elif isinstance(node, list):
        node[int(last)] = value
    else:
        node[last] = value
    return out


REMOVE = object()


def members(doc, prefix=""):
    """The slash-separated paths of every object member in doc."""
    if isinstance(doc, dict):
        for k, v in doc.items():
            yield prefix + k
            yield from members(v, prefix + k + "/")
    elif isinstance(doc, list):
        for i, v in enumerate(doc):
            yield from members(v, f"{prefix}{i}/")


# Rules broken, as (base, path, value): each must be refused by the schema and by the server.
BROKEN = [
    ("ssh", "name", "Bad"), ("ssh", "name", "sbx-a"), ("ssh", "name", 5), ("ssh", "name", "a" * 64),
    ("ssh", "kind", "telnet"), ("ssh", "address/type", "udp"), ("ssh", "address/port", 0),
    ("ssh", "address/port", 65536), ("ssh", "address/port", "22"), ("ssh", "address/host", ""),
    ("ssh", "user", ""), ("ssh", "user", "a b"), ("ssh", "user", "a" * 256),
    ("ssh", "host_trust/sha256", "MD5:00"), ("ssh", "host_trust/type", "tofu"),
    ("ssh", "password_ref", "Bad Ref"), ("ssh", "max_sessions", 1), ("ssh", "max_sessions", 257),
    ("ssh", "sudo_path", "sudo"), ("ssh", "osc52", "allow"), ("ssh", "osc8_schemes", ["javascript"]),
    ("ssh", "osc8_schemes", ["http", "http"]), ("ssh", "osc8_schemes", ["Http"]),
    ("ssh", "files", "all"), ("ssh", "files", True), ("vnc", "files", "all"), ("vnc", "files", None), ("rdp", "files", True),
    ("vnc", "files_via", "Bad Name"), ("rdp", "files_via", 5), ("ssh", "files_via", "other"),
    ("ssh", "roles", ["Ops"]), ("ssh", "roles", ["ops", "ops"]), ("ssh", "tags", [f"t{i}" for i in range(17)]),
    ("ssh", "tags", ["a", "a"]), ("ssh-ws", "address/url", "ws://a.example/ssh"),
    ("ssh-ws", "address/url", "wss://" + "a" * 2050), ("ssh-ws", "address/headers/0/name", "bad header"),
    ("ssh-ws", "address/headers", [{"name": f"h{i}", "secret_ref": "tok-1"} for i in range(9)]),
    ("ssh-ws", "address/headers/0/secret_ref", "Bad"), ("ssh-ws", "address/cert_sha256", "zz"),
    ("ssh-ws", "host_trust/public_key", ""), ("vnc", "clipboard/mode", "all"), ("vnc", "clipboard/max_bytes", 0),
    ("vnc", "clipboard/max_bytes", 1048577), ("vnc", "password_ref", 5), ("vnc", "user", ""), ("vnc", "user", "a" * 64),
    ("vnc", "user", "a\tb"), ("vnc", "user", 5), ("vnc", "cert_sha256", "0" * 63), ("vnc", "cert_sha256", 5), ("vnc", "cert_ca", 5),
    ("rdp", "address/type", "websocket"),
    ("rdp", "cert_sha256", "0" * 63), ("rdp", "cert_sha256", None), ("rdp", "login/auth/realm", ".CORP"),
    ("rdp", "login/auth/kdc", "ftp://kdc.corp.example"), ("rdp", "login/auth/kdc_cert_sha256", "x"),
    ("rdp", "login/auth/spn_host", "bad host!"), ("rdp", "login/credentials/type", "ask"),
    ("rdp", "login/credentials/user", ""), ("rdp", "login/credentials/password_ref", None),
    ("rdp", "login/logon", "full"), ("rdp", "class", "medium"), ("rdp", "audio", "mute"), ("rdp", "audio", False), ("rdp", "login/auth/type", "basic"), ("rdp-ntlm", "login/auth", {"type": "ntlm", "realm": "X"}),
    ("rdp-ntlm", "login/credentials", {"type": "prompt", "user": "x"}),
]

# The rules the schema can't say: (base, path, value, pointer).
SERVER_ONLY = [
    # A desktop's files go over an ssh target that is there.
    ("vnc", "files_via", "no-such-target", "/files_via"),
    # ARD sends a vnc target's user with its password: a user without one is refused.
    ("vnc-ard", "password_ref", None, "/user"),
    # A vnc target's own pin is its VNC server's (VeNCrypt), for a tcp address alone.
    ("vnc-ws", "cert_sha256", HEX, "/cert_sha256"),
    # Its CA too: PEM a root store takes, or webpki; never beside the pin.
    ("vnc", "cert_ca", "not pem", "/cert_ca"),
    ("vnc-ws", "cert_ca", "webpki", "/cert_ca"),
    ("vnc-tls", "cert_ca", "webpki", "/cert_ca"),
    ("ssh-ws", "address/url", "wss://user@a.example/ssh", "/address/url"),
    ("ssh-ws", "address/url", "wss://a.example/ssh#frag", "/address/url"),
    ("ssh-ws", "address/headers", [{"name": "X-T", "secret_ref": "a1"}, {"name": "x-t", "secret_ref": "a2"}],
     "/address/headers"),
    ("ssh-ws", "address/headers", [{"name": "Host", "secret_ref": "a1"}], "/address/headers"),
    ("ssh-ws", "address/headers", [{"name": "Sec-WebSocket-Key", "secret_ref": "a1"}], "/address/headers"),
    ("ssh-ws", "host_trust/public_key", RSA, "/host_trust/public_key"),
    ("ssh-ws", "host_trust/public_key", "not a key", "/host_trust/public_key"),
    ("ssh-ws", "host_trust/public_key", f"{ED25519}\n{ED25519}", "/host_trust/public_key"),
    ("rdp", "login/auth/kdc", "tcp://kdc.corp.example/path", "/login/auth/kdc"),
    ("rdp", "login/auth/kdc", "https://kdcproxy.corp.example/KdcProxy", "/login/auth/kdc_cert_sha256"),
    ("rdp", "login/auth/kdc_cert_sha256", HEX, "/login/auth/kdc_cert_sha256"),
    ("rdp", "login/auth/spn_host", "192.0.2.1", "/login/auth/spn_host"),
    ("rdp", "address/host", "192.0.2.12", "/login/auth/spn_host"),
    ("rdp", "login/credentials/user", "svc@OTHER.EXAMPLE", "/login/credentials/user"),
    ("rdp-ntlm-vault", "login/credentials/user", "\\svc", "/login/credentials/user"),
]

# Accepted documents that read back normalized: (base, path, value, the value read back).
NORMALIZED = [
    ("rdp", "cert_sha256", ":".join(HEX[i:i + 2].upper() for i in range(0, 64, 2)), HEX),
    ("vnc", "cert_sha256", ":".join(HEX[i:i + 2].upper() for i in range(0, 64, 2)), HEX),
    ("rdp", "login/auth/realm", "corp.example", "CORP.EXAMPLE"),
    ("rdp", "roles", ["z", "a"], ["a", "z"]),
    ("ssh-ws", "host_trust/public_key", f"# a comment\n{ED25519} host-ca\n", ED25519),
    ("rdp-ntlm-vault", "login/logon", None, "delegate"),
    # Left out, a new desktop's files go as its clipboard does, over no ssh target.
    ("vnc", "files", REMOVE, "both"), ("vnc-ws", "files", REMOVE, "off"), ("rdp", "files", REMOVE, "upload"),
    ("vnc", "files_via", REMOVE, None),
]

SECRETS_OK = [{"value": "abcdefgh", "targets": ["t1"]}, {"value": "x" * 1024, "targets": [f"t{i}" for i in range(64)]},
              {"value": "pässword 1", "targets": ["t1", "t2"]}]
SECRETS_BAD = [{"value": "", "targets": ["t1"]}, {"value": "x" * 1025, "targets": ["t1"]},
               {"value": "abc\ndefgh", "targets": ["t1"]}, {"value": "abcdefgh"}, {"targets": ["t1"]},
               {"value": "abcdefgh", "targets": []}, {"value": "abcdefgh", "targets": [f"t{i}" for i in range(65)]},
               {"value": "abcdefgh", "targets": ["t1", "t1"]}, {"value": "abcdefgh", "targets": ["T1"]},
               {"value": 12345678, "targets": ["t1"]}, {"value": "abcdefgh", "targets": ["t1"], "bogus": 1}]
# A value under 8 bytes is taken only for a secret bound to vnc and rdp targets alone (a Mac
# account's password), which the schema can't say: the server refuses it at /value for t1, which
# isn't one.
SECRETS_SERVER_ONLY = [{"value": "abcdefg", "targets": ["t1"]}, {"value": "k", "targets": ["t1", "t2"]}]


class Server:
    def __init__(self, url: str, ca: str):
        self.base = url.rstrip("/") + "/api/v1"
        self.ctx = ssl.create_default_context(cafile=ca)

    def call(self, method: str, path: str, body=None, headers=None):
        data = None if body is None else json.dumps(body).encode()
        h = {"Sec-Fetch-Site": "same-origin", **(headers or {})}
        if data is not None:
            h["Content-Type"] = "application/json"
        req = urllib.request.Request(self.base + path, data=data, method=method, headers=h)
        try:
            with urllib.request.urlopen(req, context=self.ctx, timeout=60) as r:
                raw, status, hdrs = r.read(), r.status, r.headers
        except urllib.error.HTTPError as e:
            raw, status, hdrs = e.read(), e.code, e.headers
        try:
            parsed = json.loads(raw) if raw else None
        except ValueError:
            parsed = None
        return status, parsed, hdrs


def pointer(path) -> str:
    return "".join("/" + str(p).replace("~", "~0").replace("/", "~1") for p in path)


def leaves(errors) -> set[str]:
    """The pointers of the deepest errors: through each oneOf's alternatives (their context)."""
    out: set[str] = set()
    for e in errors:
        if e.context:
            out |= leaves(e.context)
        else:
            out.add(pointer(e.absolute_path))
    return out


def related(a: str, b: str) -> bool:
    return a == b or a.startswith(b + "/") or b.startswith(a + "/") or a == "" or b == ""


def normalize(doc: dict) -> dict:
    """What the server answers for an accepted document: the corpus's documents are already normal but
    for the NORMALIZED cases and the roles' and tags' order."""
    out = copy.deepcopy(doc)
    out["roles"] = sorted(out["roles"])
    out["tags"] = sorted(out["tags"])
    return out


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    server = Server(argv[1], argv[2])
    doc = json.loads((ROOT / "api/openapi.json").read_text())
    registry = Registry().with_resource(DOC_URI, DRAFT202012.create_resource(doc))

    def validator(name):
        return Draft202012Validator({"$ref": f"{DOC_URI}#/components/schemas/{name}"}, registry=registry)

    settings = validator("TargetSettings")
    answered = validator("TargetSettingsAnswer")
    secret = validator("SecretWrite")
    n = 0

    def name_next():
        nonlocal n
        n += 1
        return f"sc-{n}"

    def put_target(body, name, want_valid, want_pointer=None, read_back=None):
        status, answer, _ = server.call("PUT", f"/admin/targets/{name}", body, {"If-None-Match": "*"})
        shown = json.dumps(body)[:160]
        if want_valid:
            if status != 201 or not isinstance(answer, dict):
                bad(f"the schema accepts {shown}, but the server answered {status}: {json.dumps(answer)[:300]}")
                return
            if not answered.is_valid(answer.get("settings")):
                bad(f"{name}'s answer breaks TargetSettingsAnswer: {json.dumps(answer.get('settings'))[:300]}")
            want = read_back if read_back is not None else normalize(body)
            if answer.get("settings") != want:
                bad(f"{name} read back as {json.dumps(answer.get('settings'))[:300]}, not {json.dumps(want)[:300]}")
            status, _, _ = server.call("DELETE", f"/admin/targets/{name}", None, {"If-Match": answer.get("etag", "")})
            if status != 204:
                bad(f"deleting {name} by its tag answered {status}")
            return
        if status != 400 or not isinstance(answer, dict) or answer.get("code") != "invalid_request":
            bad(f"{shown} should be refused (400 invalid_request), but the server answered {status}: "
                f"{json.dumps(answer)[:300]}")
            if status == 201:
                server.call("DELETE", f"/admin/targets/{name}", None, {"If-Match": "*"})
            return
        names = [e.get("name") for e in answer.get("errors") or [] if e.get("in") == "body"]
        if want_pointer is not None and want_pointer not in names:
            bad(f"{shown} was refused naming {names}, not {want_pointer}")

    # The bases, each accepted.
    for key, base in BASES.items():
        body = {**base, "name": name_next()}
        errors = list(settings.iter_errors(body))
        if errors:
            bad(f"the corpus's base {key} breaks the document's schema: {best_match(errors).message}")
            continue
        put_target(body, body["name"], True)
    # Each member removed, and a member added: the schema refuses each.
    for key, base in BASES.items():
        for path in sorted(set(members(base))):
            nm = name_next()
            body = at({**base, "name": nm}, path, REMOVE)
            if settings.is_valid(body):
                continue  # a member whose removal leaves another alternative valid
            put_target(body, nm, False, None)
        nm = name_next()
        put_target({**base, "name": nm, "bogus": 1}, nm, False, None)
    # Each rule broken.
    for key, path, value in BROKEN:
        nm = name_next()
        body = at({**BASES[key], "name": nm}, path, value)
        if path == "name":
            nm = name_next()  # the path's name is a valid one; the document's breaks its rule
        errors = list(settings.iter_errors(body))
        if not errors:
            bad(f"BROKEN {key} {path}={json.dumps(value)[:60]}: the document's schema accepts it")
            continue
        schema_at = sorted(leaves(errors))
        status, answer, _ = server.call("PUT", f"/admin/targets/{nm}", body, {"If-None-Match": "*"})
        names = [e.get("name") for e in (answer or {}).get("errors") or [] if e.get("in") == "body"]
        if status != 400 or (answer or {}).get("code") != "invalid_request":
            bad(f"{key} {path}={json.dumps(value)[:60]}: the schema refuses it at {schema_at}, but the server "
                f"answered {status}: {json.dumps(answer)[:200]}")
            if status == 201:
                server.call("DELETE", f"/admin/targets/{nm}", None, {"If-Match": "*"})
        elif not any(related(p, at_) for p in names for at_ in schema_at):
            bad(f"{key} {path}={json.dumps(value)[:60]}: the server names {names}, on no branch of the schema's "
                f"failing members {schema_at}")
    # The rules the schema can't say.
    for key, path, value, ptr in SERVER_ONLY:
        nm = name_next()
        body = at({**BASES[key], "name": nm}, path, value)
        if not settings.is_valid(body):
            bad(f"SERVER_ONLY {key} {path}: the document's schema refuses it; it belongs in BROKEN")
            continue
        put_target(body, nm, False, ptr)
    nm = name_next()
    put_target({**SSH, "name": nm + "-other"}, nm, False, "/name")
    # Accepted, and read back normalized.
    for key, path, value, back in NORMALIZED:
        nm = name_next()
        body = at({**BASES[key], "name": nm}, path, value)
        if not settings.is_valid(body):
            bad(f"NORMALIZED {key} {path}: the document's schema refuses it")
            continue
        put_target(body, nm, True, read_back=normalize(at(body, path, back)))
    # Secrets.
    for i, body in enumerate(SECRETS_OK + SECRETS_BAD):
        nm = f"sc-secret-{i}"
        valid = secret.is_valid(body)
        if (body in SECRETS_OK) != valid:
            bad(f"the corpus's secret body {json.dumps(body)[:100]} is {'valid' if valid else 'invalid'} by the schema")
            continue
        status, answer, _ = server.call("PUT", f"/admin/secrets/{nm}", body, {"If-None-Match": "*"})
        if valid:
            if status != 201 or not isinstance(answer, dict) or "value" in answer:
                bad(f"secret {json.dumps(body)[:100]}: want 201 with no value, got {status}: {json.dumps(answer)[:200]}")
                continue
            status, _, _ = server.call("DELETE", f"/admin/secrets/{nm}", None, {"If-Match": answer.get("etag", "")})
            if status != 204:
                bad(f"deleting secret {nm} by its tag answered {status}")
        elif status != 400 or (answer or {}).get("code") != "invalid_request":
            bad(f"secret {json.dumps(body)[:100]}: the schema refuses it, but the server answered {status}")
    for i, body in enumerate(SECRETS_SERVER_ONLY):
        if not secret.is_valid(body):
            bad(f"the corpus's server-only secret body {json.dumps(body)[:100]} is invalid by the schema")
            continue
        status, answer, _ = server.call("PUT", f"/admin/secrets/sc-short-{i}", body, {"If-None-Match": "*"})
        names = [e.get("name") for e in (answer or {}).get("errors") or [] if e.get("in") == "body"]
        if status != 400 or (answer or {}).get("code") != "invalid_request" or "/value" not in names:
            bad(f"secret {json.dumps(body)[:100]}: want 400 at /value, got {status}: {json.dumps(answer)[:200]}")
            if status == 201:
                server.call("DELETE", f"/admin/secrets/sc-short-{i}", None, {"If-Match": "*"})
    # The published constant.
    ts = (ROOT / "web/packages/api/src/api.ts").read_text()
    marker = "export const TargetSettingsSchema = "
    if marker not in ts:
        bad("web/packages/api/src/api.ts exports no TargetSettingsSchema")
    else:
        start = ts.index(marker) + len(marker)
        try:
            const, end = json.JSONDecoder().raw_decode(ts, start)
        except ValueError as e:
            bad(f"TargetSettingsSchema's initializer isn't JSON: {e}")
        else:
            if not ts[end:].lstrip().startswith("as const"):
                bad("TargetSettingsSchema's JSON isn't followed by `as const`")
            if const != standalone(doc, "TargetSettings"):
                bad("TargetSettingsSchema isn't the document's TargetSettings as a standalone JSON Schema")
            elif list(Draft202012Validator(const).iter_errors({**SSH, "name": "x"})):
                bad("TargetSettingsSchema refuses the corpus's ssh base")
    print(f"{n} target documents and {len(SECRETS_OK) + len(SECRETS_BAD) + len(SECRETS_SERVER_ONLY)} secret bodies",
          file=sys.stderr)
    if problems:
        print(f"{len(problems)} problem(s)", file=sys.stderr)
        return 1
    print("ok")
    return 0


def standalone(doc: dict, name: str) -> dict:
    """The component schema `name` as a standalone JSON Schema 2020-12."""
    schemas = doc["components"]["schemas"]
    prefix = "#/components/schemas/"

    def refs(node, found):
        if isinstance(node, dict):
            ref = node.get("$ref")
            if isinstance(ref, str) and ref.startswith(prefix) and ref[len(prefix):] not in found:
                found.add(ref[len(prefix):])
                refs(schemas[ref[len(prefix):]], found)
            for v in node.values():
                refs(v, found)
        elif isinstance(node, list):
            for v in node:
                refs(v, found)
        return found

    def rewrite(node):
        if isinstance(node, dict):
            return {k: ("#/$defs/" + v[len(prefix):] if k == "$ref" and isinstance(v, str) and v.startswith(prefix)
                        else rewrite(v)) for k, v in node.items()}
        if isinstance(node, list):
            return [rewrite(v) for v in node]
        return node

    out = {"$schema": "https://json-schema.org/draft/2020-12/schema", "$id": f"urn:salsa:api:{name}"}
    out.update(rewrite(schemas[name]))
    used = refs(schemas[name], set())
    if used:
        out["$defs"] = {k: rewrite(schemas[k]) for k in sorted(used)}
    return out


if __name__ == "__main__":
    sys.exit(main(sys.argv))
