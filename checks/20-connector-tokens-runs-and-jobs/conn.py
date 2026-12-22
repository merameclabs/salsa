#!/usr/bin/env python3
"""Gate 20's scripted client (and its bench), on gate 19's oauth.py, which it loads by path. Run
with `python3 -I`. It speaks to a login-mode `salsa serve` at --base, trusting --ca, and prints one
JSON object per run, for jq.

    conn.py --base URL --ca FILE SUBCOMMAND …

    mint         connector_token_create: POST /api/v1/me/connector-tokens with --name, --tool and --target (each
                 repeatable) and --ttl; or --raw TEXT, a body sent as it is   {"status", "body"}
    mints        one mint for each line of stdin, in order, each on a connection of its own as
                 `mint`'s is. A line is a JSON object: {"file": NAME, "raw": TEXT} (a body sent as
                 it is) or {"file": NAME, "body": {…}}, and "cookie" when it isn't --cookie's.
                 Each answer is written to --out/NAME.json as `mint` prints it       {"sent": N}
    list         connector_token_list: GET /api/v1/me/connector-tokens?limit=200, a page that
                 holds the most a person may have                             {"status", "body"}
    revoke       connector_token_revoke: DELETE /api/v1/me/connector-tokens/ID with If-Match *
                 (--if-match TAG; an empty TAG sends none)                    {"status", "body"}
    narrow-flow  gate 19's flow for a registered client, whose decision, when the consent page
                 asks for one, is {"decision": "allow", "targets": [--target …]}, or
                 {"decision": "allow"} without --target; then the token request for the code
                 {"authorize", "request", "decide", "location", "params", "token"}
    bench-poll   N wait_event calls (timeout_ms 0) on --job through --handle with --token, on one
                 kept-alive connection; each must say the job exited    {"job_poll_ms": {...}}

Every web API call is same-origin (`Sec-Fetch-Site: same-origin`) with the session cookie --cookie.
"""

import argparse
import importlib.util
import json
import pathlib
import sys
import time
import urllib.parse

_OAUTH = pathlib.Path(__file__).resolve().parents[1] / "19-mcp-authorization-server" / "oauth.py"
_spec = importlib.util.spec_from_file_location("oauth19", _OAUTH)
assert _spec is not None and _spec.loader is not None, f"can't load {_OAUTH}"
oauth = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(oauth)

# The contract's operations (the old page's /api/oauth/connector-tokens are gone).
TOKENS = "/api/v1/me/connector-tokens"


def answer(r):
    return {"status": r["status"], "body": r["body"]}


def mint(srv, a):
    if a.raw is not None:
        body = a.raw
    else:
        body = {"name": a.name, "tools": a.tool or [], "targets": a.target or [], "ttl_s": a.ttl}
    return answer(srv.send("POST", TOKENS, oauth.site(a.cookie, post=True), body))


def mints(srv, a):
    out = pathlib.Path(a.out)
    sent = 0
    for n, line in enumerate(sys.stdin, 1):
        if not line.strip():
            continue
        try:
            m = json.loads(line)
            name = m["file"]
            body = m["raw"] if "raw" in m else m["body"]
            cookie = m.get("cookie", a.cookie)
            if not (isinstance(name, str) and name and "/" not in name and isinstance(cookie, str)
                    and isinstance(body, (str, dict))):
                raise ValueError("file and cookie are strings, raw a string, body an object")
        except (ValueError, KeyError, TypeError) as e:
            sys.exit(f"conn.py mints: line {n} of stdin isn't a mint ({e!r}): {line[:200]!r}")
        r = answer(srv.send("POST", TOKENS, oauth.site(cookie, post=True), body))
        (out / f"{name}.json").write_text(json.dumps(r, ensure_ascii=False) + "\n")
        sent += 1
    return {"sent": sent}


def revoke(srv, a):
    h = oauth.site(a.cookie)
    if a.if_match:
        h["If-Match"] = a.if_match
    return answer(srv.send("DELETE", TOKENS + "/" + urllib.parse.quote(a.id, safe=""), h))


def narrow_flow(srv, a):
    ns = argparse.Namespace(client_id=a.client_id, redirect_uri=a.redirect_uri, resource=None,
                            scope="mcp offline_access", state=None, prompt=a.prompt, challenge=None,
                            param=None, dup=None, omit=None, raw_query=None)
    out = {"authorize": oauth.authorize(srv, ns), "request": None, "decide": None, "location": None,
           "params": {}, "token": None}
    rid = out["authorize"]["request"]
    if rid is None:
        return out
    out["request"] = oauth.get_request(srv, a.cookie, rid)
    body = out["request"]["body"]
    if out["request"]["status"] != 200 or not isinstance(body, dict):
        return out
    if body.get("state") == "consent":
        decision = {"decision": "allow"}
        if a.target:
            decision["targets"] = a.target
        out["decide"] = oauth.decide(srv, a.cookie, rid, "allow", raw=decision)
        d = out["decide"]["body"]
        out["location"] = d.get("location") if isinstance(d, dict) else None
    elif body.get("state") == "redirect":
        out["location"] = body.get("location")
    out["params"] = oauth.location_params(out["location"])
    code = out["params"].get("code", [None])[0]
    if code is None:
        return out
    pairs = [("grant_type", "authorization_code"), ("code", code), ("redirect_uri", a.redirect_uri),
             ("code_verifier", out["authorize"]["verifier"]), ("client_id", a.client_id),
             ("resource", srv.base + "/mcp")]
    out["token"] = oauth.form_post(srv, pairs)
    return out


def bench_poll(srv, a):
    times = []
    for _ in range(a.count):
        t0 = time.perf_counter()
        r = oauth.tool(srv, a.token, "wait_event", {"handle": a.handle, "job": a.job, "timeout_ms": 0}, keep=True)
        times.append((time.perf_counter() - t0) * 1000)
        if r["status"] != 200 or r["is_error"] or (r["sc"] or {}).get("status") != "exited":
            sys.exit(f"conn.py bench-poll: a poll failed: {json.dumps(r)[:600]}")
    return {"job_poll_ms": oauth.summary(times)}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--base", required=True)
    p.add_argument("--ca", required=True)
    sub = p.add_subparsers(dest="cmd", required=True)
    q = sub.add_parser("mint")
    q.add_argument("--cookie", required=True)
    q.add_argument("--name")
    q.add_argument("--tool", action="append")
    q.add_argument("--target", action="append")
    q.add_argument("--ttl", type=int, default=3600)
    q.add_argument("--raw")
    q = sub.add_parser("mints")
    q.add_argument("--cookie", required=True)
    q.add_argument("--out", required=True)
    q = sub.add_parser("list")
    q.add_argument("--cookie", required=True)
    q = sub.add_parser("revoke")
    q.add_argument("--cookie", required=True)
    q.add_argument("--if-match", default="*")
    q.add_argument("id")
    q = sub.add_parser("narrow-flow")
    q.add_argument("--cookie", required=True)
    q.add_argument("--client-id", required=True)
    q.add_argument("--redirect-uri", required=True)
    q.add_argument("--prompt")
    q.add_argument("--target", action="append")
    q = sub.add_parser("bench-poll")
    q.add_argument("--token", required=True)
    q.add_argument("--handle", required=True)
    q.add_argument("--job", required=True)
    q.add_argument("--count", type=int, default=50)
    a = p.parse_args()

    srv = oauth.Server(a.base, a.ca)
    if a.cmd == "mint":
        out = mint(srv, a)
    elif a.cmd == "mints":
        out = mints(srv, a)
    elif a.cmd == "list":
        out = answer(srv.send("GET", TOKENS + "?limit=200", oauth.site(a.cookie)))
    elif a.cmd == "revoke":
        out = revoke(srv, a)
    elif a.cmd == "narrow-flow":
        out = narrow_flow(srv, a)
    else:
        out = bench_poll(srv, a)
    print(json.dumps(out, ensure_ascii=False))


if __name__ == "__main__":
    main()
