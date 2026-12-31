"""The SDK's core: the agent file, DPoP, tokens, errors, the generated REST
client and `Salsa-Resumed`."""

from __future__ import annotations

import base64
import hashlib
import inspect
import json
import os
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

import httpx
import pytest
from conftest import URL, FakeSalsa, ToolError, observation, png, write_agent, write_key
from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.asymmetric.utils import encode_dss_signature

from salsa_sdk import Salsa, SalsaError, _auth
from salsa_sdk import api as generated
from salsa_sdk._auth import parse_server
from salsa_sdk.api import Api

SDK = Path(__file__).resolve().parents[1]
REPO = SDK.parents[1]


def b64d(text: str) -> bytes:
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def jwt_parts(token: str) -> tuple[dict[str, Any], dict[str, Any], bytes, bytes]:
    h, c, s = token.split(".")
    return json.loads(b64d(h)), json.loads(b64d(c)), b64d(s), f"{h}.{c}".encode()


def clear_env(monkeypatch: pytest.MonkeyPatch) -> None:
    for name in ("SALSA_AGENT_FILE", "SALSA_STATE_DIR", "XDG_STATE_HOME"):
        monkeypatch.delenv(name, raising=False)


def test_agent_file_is_found_as_salsa_exec_finds_it(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    clear_env(monkeypatch)
    places = {
        "arg": write_agent(tmp_path / "arg"),
        "env": write_agent(tmp_path / "env"),
        "state_dir": write_agent(tmp_path / "state", "dev-agent.json"),
        "state_env": write_agent(tmp_path / "state-env", "dev-agent.json"),
        "xdg": write_agent(tmp_path / "xdg" / "salsa", "dev-agent.json"),
        "home": write_agent(tmp_path / "home" / ".local" / "state" / "salsa", "dev-agent.json"),
    }
    monkeypatch.setenv("HOME", str(tmp_path / "home"))

    def found(**kw: Any) -> Path:
        return _auth.locate(kw.get("agent_file"), kw.get("state_dir"))[0]

    # From the last of the six places to the first, each one found once it exists.
    assert found() == places["home"]
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path / "xdg"))
    assert found() == places["xdg"]
    monkeypatch.setenv("SALSA_STATE_DIR", str(tmp_path / "state-env"))
    assert found() == places["state_env"]
    assert found(state_dir=tmp_path / "state") == places["state_dir"]
    monkeypatch.setenv("SALSA_AGENT_FILE", str(places["env"]))
    assert found(state_dir=tmp_path / "state") == places["env"]
    assert found(agent_file=places["arg"], state_dir=tmp_path / "state") == places["arg"]
    # Empty variables count as unset, as salsa exec takes them.
    monkeypatch.setenv("SALSA_AGENT_FILE", "")
    monkeypatch.setenv("SALSA_STATE_DIR", "")
    assert found() == places["xdg"]
    # Salsa() reads the one it finds, and the agent's principal and URL come from it.
    s = Salsa()
    assert s.url == URL
    assert Salsa(url="https://example.test:9443/salsa").url == "https://example.test:9443/salsa"

    # Exact keys; relative paths are the file's directory's.
    d = tmp_path / "bad"
    for extra, want in [
        ({"extra": 1}, "unknown field 'extra'"),
        ({"url": "http://x:1"}, "must be https://HOST[:PORT]"),
        ({"url": "http://127.0.0.1.example.com"}, "http:// only for this machine"),
        ({"url": "ftp://localhost"}, "must be https://HOST[:PORT]"),
    ]:
        p = write_agent(d, extra=extra)
        with pytest.raises(SalsaError) as e:
            Salsa(p)
        assert (
            e.value.code == "agent_file" and want in e.value.message and str(p) in e.value.message
        )
    # The app's agent file has the page's origin: no port on 443, and plain HTTP on a quick start's
    # localhost.
    for url, port in [
        ("https://salsa.example.com", 443),
        ("https://[2001:db8::1]", 443),
        ("http://localhost:8443", 8443),
        ("http://127.0.0.1", 80),
        ("http://[::1]:9", 9),
    ]:
        server = parse_server(url)
        assert (server.url, server.port) == (url, port)
    p = d / "missing.json"
    p.write_text(json.dumps({"url": URL, "principal": "dev"}))
    with pytest.raises(SalsaError, match="missing field 'key_file'"):
        Salsa(p)
    (tmp_path / "rel" / "keys").mkdir(parents=True)
    write_key(tmp_path / "rel" / "keys" / "k.pem")
    (tmp_path / "rel" / "a.json").write_text(
        json.dumps({"url": URL, "principal": "p", "key_file": "keys/k.pem"})
    )
    monkeypatch.chdir(tmp_path)
    assert Salsa(Path("rel/a.json")).url == URL

    # A bad key: other curves, loose modes, not PKCS#8.
    for name, curve, mode, want in [
        ("p384.pem", ec.SECP384R1(), 0o600, "isn't a P-256 private key"),
        ("loose.pem", None, 0o644, "readable or writable by others (mode 644)"),
    ]:
        write_key(d / name, curve, mode)
        (d / "k.json").write_text(json.dumps({"url": URL, "principal": "p", "key_file": name}))
        with pytest.raises(SalsaError) as e:
            Salsa(d / "k.json")
        assert want in e.value.message and str(d / name) in e.value.message
    (d / "text.pem").write_text("not a key")
    os.chmod(d / "text.pem", 0o600)
    (d / "k.json").write_text(json.dumps({"url": URL, "principal": "p", "key_file": "text.pem"}))
    with pytest.raises(SalsaError, match="isn't a PKCS#8 PEM file"):
        Salsa(d / "k.json")
    # --dev's file, missing: the message says what to do.
    monkeypatch.setenv("SALSA_STATE_DIR", str(tmp_path / "nothing"))
    with pytest.raises(SalsaError, match="is salsa serve --dev running"):
        Salsa()


def test_dpop_proofs_follow_rfc_9449(agent_file: Path, fake: FakeSalsa) -> None:
    s = fake.salsa(agent_file)
    s.api.session_list()
    s.api.session_list()
    token_req, first, second = fake.requests
    # The token request: an assertion and a proof without ath.
    form = dict(x.split("=", 1) for x in token_req.content.decode().split("&"))
    assert form["grant_type"] == "client_credentials"
    assert (
        form["client_assertion_type"]
        == "urn%3Aietf%3Aparams%3Aoauth%3Aclient-assertion-type%3Ajwt-bearer"
    )
    ah, ac, _, _ = jwt_parts(form["client_assertion"])
    assert ah == {"alg": "ES256", "typ": "JWT"}
    assert ac["iss"] == ac["sub"] == "dev" and ac["aud"] == f"{URL}/oauth/token"
    assert ac["exp"] == ac["iat"] + 60 and len(ac["jti"]) == 22
    _, tc, _, _ = jwt_parts(token_req.headers["dpop"])
    assert "ath" not in tc and tc["htm"] == "POST" and tc["htu"] == f"{URL}/oauth/token"

    jtis = set()
    for req in (first, second):
        header, claims, sig, signed = jwt_parts(req.headers["dpop"])
        assert header["typ"] == "dpop+jwt" and header["alg"] == "ES256"
        jwk = header["jwk"]
        assert set(jwk) == {"kty", "crv", "x", "y"} and jwk["crv"] == "P-256"
        assert claims["htm"] == "GET"
        assert claims["htu"] == f"{URL}/api/v1/sessions"
        assert abs(claims["iat"] - time.time()) < 5
        token = req.headers["authorization"].removeprefix("DPoP ")
        assert req.headers["authorization"].startswith("DPoP ")
        want_ath = base64.urlsafe_b64encode(hashlib.sha256(token.encode()).digest()).rstrip(b"=")
        assert claims["ath"] == want_ath.decode()
        jtis.add(claims["jti"])
        # The signature is the raw 64-byte r‖s, and it verifies with the jwk.
        assert len(sig) == 64
        public = ec.EllipticCurvePublicNumbers(
            int.from_bytes(b64d(jwk["x"]), "big"),
            int.from_bytes(b64d(jwk["y"]), "big"),
            ec.SECP256R1(),
        ).public_key()
        der = encode_dss_signature(int.from_bytes(sig[:32], "big"), int.from_bytes(sig[32:], "big"))
        public.verify(der, signed, ec.ECDSA(hashes.SHA256()))
    assert len(jtis) == 2

    # htu without the query.
    key = _auth.read_key(agent_file.parent / "key.pem")
    _, claims, _, _ = jwt_parts(key.proof("post", f"{URL}/x/y?beta=true#f", "t"))
    assert claims["htu"] == f"{URL}/x/y" and claims["htm"] == "POST"
    # The key's repr is a thumbprint, never the key.
    assert "BEGIN" not in repr(key) and repr(key).startswith("Key(thumbprint=")


def test_tokens_are_reused_and_renewed(
    agent_file: Path, fake: FakeSalsa, monkeypatch: pytest.MonkeyPatch
) -> None:
    clock = [1000.0]
    monkeypatch.setattr("salsa_sdk._http.time.monotonic", lambda: clock[0])
    s = fake.salsa(agent_file)
    for _ in range(5):
        s.api.session_list()
    assert fake.tokens == 1
    # Reused until 60 s before it expires (600 s).
    clock[0] += 539
    s.api.session_list()
    assert fake.tokens == 1
    clock[0] += 2
    s.api.session_list()
    assert fake.tokens == 2
    # Each token request reads the key again: a restarted --dev server writes a new one.
    old = fake.requests[-1].headers["dpop"]
    write_key(agent_file.parent / "key.pem")
    clock[0] += 600
    s.api.session_list()
    assert jwt_parts(fake.requests[-1].headers["dpop"])[0]["jwk"] != jwt_parts(old)[0]["jwk"]

    # One retry, with a new token and proof, on invalid_token.
    before = fake.tokens
    fake.unauthorized = ['DPoP error="invalid_token", error_description="expired"']
    s.api.session_list()
    assert fake.tokens == before + 1
    a, b = fake.requests[-3], fake.requests[-1]
    assert a.headers["dpop"] != b.headers["dpop"]
    assert a.headers["authorization"] != b.headers["authorization"]
    # A second invalid_token raises.
    fake.unauthorized = ['DPoP error="invalid_token"', 'DPoP error="invalid_token"']
    with pytest.raises(SalsaError) as e:
        s.api.session_list()
    assert e.value.status == 401
    # invalid_dpop_proof: no retry.
    n = len(fake.requests)
    fake.unauthorized = ['DPoP error="invalid_dpop_proof"']
    with pytest.raises(SalsaError) as e:
        s.api.session_list()
    assert e.value.status == 401 and len(fake.requests) == n + 1


def test_errors_carry_code_retryable_and_retry_after(agent_file: Path, fake: FakeSalsa) -> None:
    fake.rest = lambda r: httpx.Response(
        429,
        headers={"Retry-After": "7"},
        json={"error": {"code": "rate_limited", "message": "slow down", "retryable": True}},
    )
    s = fake.salsa(agent_file)
    with pytest.raises(SalsaError) as e:
        s.api.session_list()
    err = e.value
    assert (err.code, err.message, err.status, err.retryable, err.retry_after) == (
        "rate_limited",
        "slow down",
        429,
        True,
        7.0,
    )
    assert str(err) == "rate_limited: slow down"
    token = fake.requests[-1].headers["authorization"].removeprefix("DPoP ")
    proof = fake.requests[-1].headers["dpop"]
    for text in (str(err), repr(err), repr(s), repr(s.api), repr(s.mcp)):
        assert token not in text and proof not in text

    # An MCP tool error: its structuredContent and image.
    shot = png(2, 2)

    def stale(args: dict[str, Any]) -> Any:
        raise ToolError(
            {"code": "rate_limited", "message": "later", "retryable": True, "retry_after": 3}, shot
        )

    fake.tools["act"] = stale
    with pytest.raises(SalsaError) as e:
        s.mcp.call("act", {"handle": "sh-x"})
    assert e.value.code == "rate_limited" and e.value.retryable and e.value.retry_after == 3
    assert e.value.png == shot and e.value.data and e.value.data["message"] == "later"
    # A JSON-RPC error: code protocol.
    with pytest.raises(SalsaError) as e:
        s.mcp.request("nope/nope", {})
    assert e.value.code == "protocol" and "-32601" in e.value.message

    # A transport failure: unreachable, and no request (so no header) in its context.
    def down(request: httpx.Request) -> httpx.Response:
        raise httpx.ConnectError("connection refused", request=request)

    t = Salsa(agent_file, transport=httpx.MockTransport(down))
    with pytest.raises(SalsaError) as e:
        t.api.session_list()
    assert e.value.code == "unreachable" and e.value.retryable
    assert e.value.__context__ is None and e.value.__cause__ is None


def test_the_generated_client_covers_every_operation() -> None:
    # A method for every operation whose security names dpop (its own security, else the
    # document's), in document order: its path parameters (str), then the body, then its query
    # parameters as keyword-only arguments typed by their schemas (None, not sent, unless
    # required). A browser's operations (launch_create, ticket_redeem) aren't a service
    # principal's. Then its header parameters (an edit's If-Match and If-None-Match),
    # keyword-only too, named in snake case (`if_match`).
    doc = json.loads((REPO / "api" / "openapi.json").read_text())
    ops = []
    for path, item in doc["paths"].items():
        for method, op in item.items():
            if method not in ("get", "post", "put", "delete", "patch"):
                continue
            security = op.get("security", doc.get("security", []))
            if any("dpop" in requirement for requirement in security):
                ops.append((path, method, op, item.get("parameters", [])))
    methods = [m for m in vars(Api) if not m.startswith("_")]
    assert methods == [op["operationId"] for _, _, op, _ in ops]
    assert "launch_create" not in methods and "ticket_redeem" not in methods

    def typed(schema: dict[str, Any]) -> str:
        if "enum" in schema:
            # As `from __future__ import annotations` keeps it: ast.unparse's quotes.
            return "Literal[" + ", ".join(repr(v) for v in schema["enum"]) + "]"
        return {"string": "str", "integer": "int", "boolean": "bool", "number": "float"}[
            schema["type"]
        ]

    for path, _, op, shared in ops:
        fn = getattr(Api, op["operationId"])
        params = list(inspect.signature(fn).parameters.values())[1:]
        names = [p.name for p in params]
        want = [seg[1:-1] for seg in path.split("/") if seg.startswith("{")]
        body = (
            op.get("requestBody", {}).get("content", {}).get("application/json", {}).get("schema")
        )
        if body:
            want.append("body")
        # A body of bytes (speech_transcribe's clip): `data`, and its type when it may be several.
        given = op.get("requestBody", {}).get("content", {})
        binary = [m for m in given if m != "application/json"]
        if binary:
            want.append("data")
            if len(binary) > 1:
                want.append("media")
        query = [p for p in shared + op.get("parameters", []) if p["in"] == "query"]
        want += [p["name"] for p in query]
        headers = [
            {**p, "name": p["name"].lower().replace("-", "_")}
            for p in shared + op.get("parameters", [])
            if p["in"] == "header"
        ]
        want += [p["name"] for p in headers]
        assert names == want, op["operationId"]
        for p in params:
            q = next((x for x in query + headers if x["name"] == p.name), None)
            if q is not None:
                assert p.kind == inspect.Parameter.KEYWORD_ONLY, (op["operationId"], p.name)
                t = typed(q["schema"])
                if q.get("required"):
                    assert p.annotation == t and p.default is inspect.Parameter.empty
                else:
                    assert p.annotation == f"{t} | None" and p.default is None, p
            elif p.name == "data":
                assert p.annotation == "bytes"
            elif p.name == "media":
                kinds = ", ".join(repr(m) for m in binary)
                assert p.annotation == f"Literal[{kinds}]" and p.default == binary[0], p
            elif p.name != "body":
                assert p.kind == inspect.Parameter.POSITIONAL_OR_KEYWORD
                assert p.annotation == "str"
            else:
                assert p.annotation == body["$ref"].rsplit("/", 1)[1]
        ret = inspect.signature(fn).return_annotation
        ok = [s for s in op["responses"] if s.startswith("2")]
        schemas = [
            op["responses"][s].get("content", {}).get("application/json", {}).get("schema")
            for s in ok
        ]
        schemas = [x for x in schemas if x]
        # A 2xx of a binary media type answers the body's bytes.
        binary = [
            m for s in ok for m in op["responses"][s].get("content", {}) if m != "application/json"
        ]
        if not schemas and binary:
            assert ret == "bytes", op["operationId"]
        elif not schemas:
            assert ret == "None", op["operationId"]
        elif "$ref" in schemas[0]:
            assert ret == schemas[0]["$ref"].rsplit("/", 1)[1]
        else:
            assert ret == "dict[str, Any]"
        assert fn.__doc__ == op["summary"]
    # The module's first line, and gen.py --check.
    api = SDK / "src" / "salsa_sdk" / "api.py"
    sha = hashlib.sha256((REPO / "api" / "openapi.json").read_bytes()).hexdigest()
    assert api.read_text().split("\n", 1)[0] == (
        f"# Generated by sdk/python/gen.py from api/openapi.json (sha256 {sha}). Do not edit."
    )
    out = subprocess.run(
        [
            sys.executable,
            "-I",
            str(SDK / "gen.py"),
            "--check",
            str(REPO / "api" / "openapi.json"),
            str(api),
        ],
        capture_output=True,
        text=True,
    )
    assert out.returncode == 0, out.stdout + out.stderr


def test_a_schema_of_several_shapes_is_no_class_without_members() -> None:
    """A schema that is only a `oneOf` has no members of its own: as a `TypedDict` with none it
    would refuse, to a type checker, every key a caller gives it. It is an alias."""
    doc = json.loads((REPO / "api" / "openapi.json").read_text())
    schemas = doc["components"]["schemas"]
    several = [n for n, s in schemas.items() if "oneOf" in s and "properties" not in s]
    assert "EmbedTicketRequest" in several and "LaunchRequest" in several
    for name in several:
        made = getattr(generated, name)
        assert not hasattr(made, "__required_keys__"), name


def test_rest_reports_resumed(agent_file: Path, fake: FakeSalsa) -> None:
    answers = iter(
        [
            httpx.Response(201, headers={"Salsa-Resumed": "true"}, json={"handle": "sh-1"}),
            httpx.Response(201, json={"job": "j-1"}),
            httpx.Response(
                410,
                headers={"Salsa-Resumed": "true"},
                json={"error": {"code": "session_expired", "message": "gone", "retryable": False}},
            ),
            httpx.Response(204),
        ]
    )
    fake.rest = lambda r: next(answers)
    s = fake.salsa(agent_file)
    assert s.api.last_resumed is False
    s.api.session_open({"target": "dev-ssh"})
    assert s.api.last_resumed is True
    s.api.shell_run("sh-1", {"cmd": "true"})
    assert s.api.last_resumed is False
    with pytest.raises(SalsaError):
        s.api.shell_run("sh-1", {"cmd": "true"})
    assert s.api.last_resumed is False
    assert s.api.session_close("sh-1") is None
    assert (
        fake.requests[-1].method == "DELETE"
        and fake.requests[-1].url.path == "/api/v1/sessions/sh-1"
    )


def test_a_clip_is_sent_as_its_bytes(agent_file: Path, fake: FakeSalsa) -> None:
    """speech_transcribe's body is the clip itself, of its type, with the token and a proof."""
    answers = iter(
        [
            httpx.Response(200, json={"text": "Open the logs.", "trouble": None}),
            httpx.Response(
                413,
                json={
                    "type": "about:blank",
                    "code": "invalid_request",
                    "status": 413,
                    "detail": "a clip may be at most 2 minutes (2 MiB)",
                },
            ),
        ]
    )
    fake.rest = lambda r: next(answers)
    s = fake.salsa(agent_file)
    said = s.api.speech_transcribe(b"\x1aE\xdf\xa3clip", "audio/mp4")
    assert said == {"text": "Open the logs.", "trouble": None}
    sent = fake.requests[-1]
    assert (sent.method, sent.url.path) == ("POST", "/api/v1/speech/transcriptions")
    assert sent.headers["content-type"] == "audio/mp4"
    assert sent.content == b"\x1aE\xdf\xa3clip"
    assert sent.headers["authorization"].startswith("DPoP ") and "dpop" in sent.headers
    with pytest.raises(SalsaError) as refused:
        s.api.speech_transcribe(b"x" * 10)
    assert refused.value.code == "invalid_request" and "2 minutes" in str(refused.value)
    assert fake.requests[-1].headers["content-type"] == "audio/webm"


def test_rest_waits_for_the_lease_and_asks_for_a_person(agent_file: Path, fake: FakeSalsa) -> None:
    # request_human pauses the session (an act is then `paused`), and
    # wait_event answers `timeout` until the hand-back's `lease_returned`, with what the person did.
    request = {
        "id": "hr-" + "1" * 24,
        "kind": "2fa",
        "reason": "Enter the code",
        "state": "pending",
        "created": "2026-12-11T10:00:00Z",
        "expires_at": "2026-12-11T10:10:00Z",
    }
    activity = {
        "by": "u-1",
        "took_control": True,
        "revoked_at": "2026-12-11T10:00:00Z",
        "returned_at": "2026-12-11T10:01:00Z",
        "key_presses": 6,
        "pointer_presses": 1,
        "pastes": 0,
        "job": None,
    }

    def waited(event: str, state: str, epoch: int, request_state: str) -> httpx.Response:
        back = event == "lease_returned"
        return httpx.Response(
            200,
            json={
                "event": event,
                "lease": {"state": state, "epoch": epoch},
                "human_activity": activity if back else None,
                "request": {"id": request["id"], "kind": "2fa", "state": request_state},
                "observation": observation() if back else None,
                "handle": "sh-1",
            },
        )

    answers = iter(
        [
            httpx.Response(
                200,
                json={
                    "handle": "sh-1",
                    "request": request,
                    "created": True,
                    "lease": {"state": "paused", "epoch": 1},
                },
            ),
            httpx.Response(
                403,
                json={
                    "error": {
                        "code": "paused",
                        "message": "session sh-1 is paused for your request for a person",
                        "retryable": True,
                    }
                },
            ),
            waited("timeout", "paused", 1, "pending"),
            waited("timeout", "person", 2, "taken"),
            waited("lease_returned", "agent", 3, "done"),
        ]
    )
    fake.rest = lambda r: next(answers)
    s = fake.salsa(agent_file)
    asked = s.api.request_human("sh-1", {"kind": "2fa", "reason": "Enter the code"})
    assert asked["created"] is True and asked["request"]["state"] == "pending"
    r = fake.requests[-1]
    assert (r.method, r.url.path) == ("POST", "/api/v1/sessions/sh-1/request-human")
    assert json.loads(r.content) == {"kind": "2fa", "reason": "Enter the code"}
    with pytest.raises(SalsaError) as e:
        s.api.act("sh-1", {"actions": [{"type": "click", "x": 1, "y": 1}]})
    assert e.value.code == "paused" and e.value.retryable and e.value.status == 403
    events = []
    while (back := s.api.wait_event("sh-1", {"timeout_ms": 25_000}))["event"] != "lease_returned":
        events.append(back["event"])
        r = fake.requests[-1]
        assert (r.method, r.url.path) == ("POST", "/api/v1/sessions/sh-1/wait")
        assert json.loads(r.content) == {"timeout_ms": 25_000}
    assert events == ["timeout", "timeout"]
    assert back["lease"] == {"state": "agent", "epoch": 3}
    assert back["human_activity"] == activity
    assert back["request"] == {"id": request["id"], "kind": "2fa", "state": "done"}
    assert back["observation"] is not None and back["observation"]["frame"] == 1


def test_rest_annotates_a_desktop_for_its_watchers(agent_file: Path, fake: FakeSalsa) -> None:
    # Annotate's marks go as the body, and its answer is their ids.
    fake.rest = lambda r: httpx.Response(200, json={"handle": "sh-1", "ids": [1, 2], "count": 2})
    s = fake.salsa(agent_file)
    marks = [
        {
            "type": "circle",
            "rect": {"x": 600, "y": 360, "width": 160, "height": 48},
            "label": "Sign in",
        },
        {"type": "note", "at": {"x": 780, "y": 370}, "text": "Type your code here"},
    ]
    drawn = s.api.annotate("sh-1", {"marks": marks, "ttl_ms": 2000})
    assert drawn == {"handle": "sh-1", "ids": [1, 2], "count": 2}
    r = fake.requests[-1]
    assert (r.method, r.url.path) == ("POST", "/api/v1/sessions/sh-1/annotate")
    assert json.loads(r.content) == {"marks": marks, "ttl_ms": 2000}


def test_rest_sends_query_parameters_and_reads_problem_details(
    agent_file: Path, fake: FakeSalsa
) -> None:
    # The conventions' operations take query parameters (None isn't sent, and the DPoP
    # proof's htu has no query), and answer errors as problem details.
    problem = {
        "type": "about:blank",
        "title": "Bad Request",
        "status": 400,
        "detail": "limit: must be an integer from 1 to 200",
        "code": "invalid_request",
        "retryable": False,
        "errors": [{"in": "query", "name": "limit", "detail": "must be an integer from 1 to 200"}],
    }
    answers = iter(
        [
            httpx.Response(200, json={"items": [], "next_cursor": None}),
            httpx.Response(
                400,
                headers={"Content-Type": "application/problem+json"},
                content=json.dumps(problem),
            ),
            httpx.Response(
                429,
                headers={"Content-Type": "application/problem+json", "Retry-After": "7"},
                content=json.dumps(
                    {
                        **problem,
                        "status": 429,
                        "title": "Too Many Requests",
                        "errors": None,
                        "code": "rate_limited",
                        "retryable": True,
                        "detail": "slow; retry after 7 s",
                    }
                ),
            ),
        ]
    )
    fake.rest = lambda r: next(answers)
    s = fake.salsa(agent_file)
    assert s.api.target_list(q="dev ssh", kind="ssh") == {"items": [], "next_cursor": None}
    sent = fake.requests[-1]
    assert sent.url.path == "/api/v1/targets"
    assert dict(sent.url.params) == {"q": "dev ssh", "kind": "ssh"}
    proof = sent.headers["DPoP"].split(".")[1]
    claims = json.loads(base64.urlsafe_b64decode(proof + "=" * (-len(proof) % 4)))
    assert claims["htu"].endswith("/api/v1/targets")
    with pytest.raises(SalsaError) as e:
        s.api.target_list(limit=0)
    assert dict(fake.requests[-1].url.params) == {"limit": "0"}
    assert (e.value.code, e.value.status, e.value.retryable) == ("invalid_request", 400, False)
    assert e.value.message == problem["detail"]
    assert e.value.data is not None and e.value.data["errors"] == problem["errors"]
    with pytest.raises(SalsaError) as e:
        s.api.me()
    assert (e.value.code, e.value.retryable, e.value.retry_after) == ("rate_limited", True, 7.0)


def test_binary_answers_are_bytes(agent_file: Path, fake: FakeSalsa) -> None:
    # recording_cast answers the response's bytes as they came, accepting
    # its own media type; recording_records sends its query; a 409 raises SalsaError with its code.
    cast = b'{"version": 2, "width": 80, "height": 24}\n[0.5, "o", "\xc3\xa9t\xc3\xa9\r\n"]\n'
    records = bytes([0, 0, 0, 2]) + b"{}" + bytes(13)
    problem = {
        "type": "about:blank",
        "title": "Conflict",
        "status": 409,
        "detail": "segment 0: the seal doesn't open",
        "code": "recording_invalid",
        "retryable": False,
        "errors": None,
    }
    answers = iter(
        [
            httpx.Response(200, headers={"Content-Type": "application/x-asciicast"}, content=cast),
            httpx.Response(
                200, headers={"Content-Type": "application/vnd.salsa.records"}, content=records
            ),
            httpx.Response(
                409,
                headers={"Content-Type": "application/problem+json"},
                content=json.dumps(problem),
            ),
        ]
    )
    fake.rest = lambda r: next(answers)
    s = fake.salsa(agent_file)
    rid = "s-0123456789abcdef01234567"
    got = s.api.recording_cast(rid)
    assert isinstance(got, bytes) and got == cast
    sent = fake.requests[-1]
    assert sent.url.path == f"/api/v1/recordings/{rid}/cast"
    assert sent.headers["Accept"] == "application/x-asciicast, application/problem+json"
    assert s.api.recording_records(rid, from_ms=1500) == records
    assert dict(fake.requests[-1].url.params) == {"from_ms": "1500"}
    with pytest.raises(SalsaError) as e:
        s.api.recording_cast(rid)
    assert (e.value.code, e.value.status, e.value.retryable) == ("recording_invalid", 409, False)
    assert e.value.message == problem["detail"]


def test_a_malformed_token_never_reaches_an_error(agent_file: Path, fake: FakeSalsa) -> None:
    """A token a header can't carry is refused unquoted, and an error raised while
    writing a request names its type alone (h11 quotes the header it refuses)."""
    for bad in ("tok\x01secret-1", "tok-sécret-2", "tok secret-3", ""):

        def token(request: httpx.Request, bad: str = bad) -> httpx.Response:
            return httpx.Response(
                200, json={"access_token": bad, "token_type": "DPoP", "expires_in": 600}
            )

        s = Salsa(agent_file, transport=httpx.MockTransport(token))
        with pytest.raises(SalsaError) as e:
            s.api.session_list()
        assert e.value.code == "unauthenticated"
        if bad:
            assert bad not in str(e.value) and bad not in repr(e.value)
            assert "secret" not in str(e.value.message)

    def refuse(request: httpx.Request) -> httpx.Response:
        if request.url.path == "/oauth/token":
            return fake.handler(request)
        raise httpx.LocalProtocolError("Illegal header value b'DPoP tok-secret-4'")

    s = Salsa(agent_file, transport=httpx.MockTransport(refuse))
    with pytest.raises(SalsaError) as e:
        s.api.session_list()
    assert e.value.code == "unreachable" and "secret" not in str(e.value)
    assert "LocalProtocolError" in str(e.value)
