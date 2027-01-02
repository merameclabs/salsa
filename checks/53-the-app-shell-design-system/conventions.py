#!/usr/bin/env python3
"""Gate 53: the API's conventions. Run with `python3 -I`.

    conventions.py validate DOC
        Every operation of DOC whose error responses are problem details (`application/problem+json`)
        follows the conventions, and the five operations of FIVE are among them: each error is the
        Problem schema, each success JSON (but the binary answers BINARY names, each
        exactly its media type); the operation names its own security, from dpop and
        session; a list ({items, next_cursor}) takes `limit` (1-200, default 50) and `cursor` (at most
        512); every operation documents 400, since a parameter it doesn't name is one. Problem and
        FieldError have exactly their members; the session scheme is the cookie; the description says
        how browsers sign in.
        A later operation is checked by its error responses' media type, with no edit here.
        Its parameters are in the query or the path, but an edit's precondition
        headers, If-Match and If-None-Match; every PUT, PATCH or DELETE documents If-Match, 412 and
        428, and every PUT If-None-Match too.

    conventions.py live URL CA_FILE
        Against `salsa serve --dev` at URL (conventions.sh: dev-ssh, bulk-00 to bulk-59 (ssh) and
        bulk-vnc-0 to bulk-vnc-2), as --dev's browser (no credentials): target_list's pages follow
        next_cursor through every target once, in byte order; q and kind filter; the default and the
        largest limit; each bad parameter is 400 invalid_request naming it in `errors`; a cursor
        belongs to its query; a query on me or target_get, which take none, is 400 naming it; an
        unknown target is 404; every error is a problem with its status's title.

It prints every problem it finds, and exits 1 if there were any. Standard library only.
"""

from __future__ import annotations

import json
import ssl
import sys
import urllib.error
import urllib.parse
import urllib.request

PROBLEM = "application/problem+json"
METHODS = ("get", "put", "post", "patch", "delete")
FIVE = {"me", "target_list", "target_get", "launch_create", "ticket_redeem"}
# The successes that aren't JSON, by operation and status, and their media type. Among them the
# audit log's export, as JSON Lines.
# The operations a playback grant (the scheme `playback`) may call.
PLAYBACK = {"recording_cast", "recording_records", "recording_checkpoint"}
# The operations a file grant (the scheme `files`) may call.
FILES = {"session_file_download", "session_file_upload",
         "session_files", "session_files_dismiss", "session_folder", "session_folder_create", "session_transfers", "session_transfer_create",
         "session_transfer", "session_transfer_cancel", "session_transfer_part", "session_transfer_data"}
# The operation a transfer's own key takes too (the scheme `transfer_key`): a download's address.
TRANSFER_KEY = {"session_transfer_data"}
# The operations a JSON sign-in's session in the iframe page at Guacamole's address (the scheme
# `guacamole`) may call.
GUACAMOLE = {"launch_create"}
BINARY = {("recording_cast", 200): "application/x-asciicast",
          ("recording_records", 200): "application/vnd.salsa.records",
          ("audit_export", 200): "application/jsonl",
          # A live session's thumbnail: a desktop's JPEG or a terminal's text, joined by ", ".
          ("live_session_thumbnail", 200): "image/jpeg, text/plain",
          # The screen a desktop act was held on; a JPEG when the observation's PNG was over
          # max_bytes.
          ("approval_screen", 200): "image/png, image/jpeg",
          # A file of a person's own terminal session.
          ("session_file_download", 200): "application/octet-stream",
          # A transfer's file, whole or the range a browser asked for, or several as an archive.
          ("session_transfer_data", 200): "application/octet-stream, application/zip",
          ("session_transfer_data", 206): "application/octet-stream",
          # A desktop recording's video, whole or the range a player asked for (HTTP's
          # Range, which the contract describes rather than lists: a header parameter is an edit's).
          ("recording_video", 200): "video/mp4",
          ("recording_video", 206): "video/mp4",
          # A desktop recording's checkpoint, in the records' format.
          ("recording_checkpoint", 200): "application/vnd.salsa.records",
          # A recording's trajectory, as the CLI's export writes it, and an image it names.
          ("recording_trajectory", 200): "application/jsonl",
          ("recording_image", 200): "image/png, image/jpeg"}
TITLES = {400: "Bad Request", 401: "Unauthorized", 403: "Forbidden", 404: "Not Found", 412: "Precondition Failed",
          413: "Content Too Large", 428: "Precondition Required", 429: "Too Many Requests",
          500: "Internal Server Error", 503: "Service Unavailable"}
problems: list[str] = []


def bad(text: str) -> None:
    problems.append(text)
    print(f"FAIL: {text}", file=sys.stderr)


def lookup(doc: dict, ref: str) -> dict:
    node = doc
    for part in ref.lstrip("#/").split("/"):
        node = node[part.replace("~1", "/").replace("~0", "~")]
    return node


def resolve(doc: dict, node: dict) -> dict:
    seen = set()
    while isinstance(node, dict) and isinstance(node.get("$ref"), str):
        if node["$ref"] in seen:
            raise ValueError(f"a $ref cycle at {node['$ref']}")
        seen.add(node["$ref"])
        node = lookup(doc, node["$ref"])
    return node


def nullable(schema: dict) -> bool:
    t = schema.get("type")
    if t == "null" or (isinstance(t, list) and "null" in t):
        return True
    return any(nullable(s) for s in schema.get("oneOf", []) + schema.get("anyOf", []))


def validate(path: str) -> None:
    d = json.loads(open(path, encoding="utf-8").read())
    conv = {}
    for template, item in d.get("paths", {}).items():
        shared = item.get("parameters", [])
        for method in METHODS:
            op = item.get(method)
            if not isinstance(op, dict):
                continue
            errors = {int(s): resolve(d, r) for s, r in op.get("responses", {}).items() if s.isdigit() and int(s) >= 400}
            if any(PROBLEM in (r.get("content") or {}) for r in errors.values()):
                conv[op.get("operationId")] = (method, template, op, shared)
    for missing in sorted(FIVE - set(conv)):
        bad(f"{missing} isn't documented with problem details")
    for op_id, (method, template, op, shared) in sorted(conv.items()):
        where = f"{op_id} ({method.upper()} {template})"
        for status, r in sorted(op.get("responses", {}).items()):
            r = resolve(d, r)
            content = r.get("content") or {}
            if int(status) >= 400:
                if content != {PROBLEM: {"schema": {"$ref": "#/components/schemas/Problem"}}}:
                    bad(f"{where} {status}: the content isn't exactly {PROBLEM} with a $ref to Problem")
            elif (op_id, int(status)) in BINARY:
                if set(content) != set(BINARY[(op_id, int(status))].split(", ")):
                    bad(f"{where} {status}: a binary success isn't exactly {BINARY[(op_id, int(status))]}")
            elif content and set(content) != {"application/json"}:
                bad(f"{where} {status}: a success isn't application/json")
        sec = op.get("security")
        if not isinstance(sec, list):
            bad(f"{where}: no security of its own")
        else:
            # A playback grant reads a recording's records and cast, and nothing else; a file grant
            # moves a session's files, and nothing else; a JSON sign-in's session launches, and
            # nothing else.
            schemes = (
                {"dpop", "session"}
                | ({"playback"} if op_id in PLAYBACK else set())
                | ({"files"} if op_id in FILES else set())
                | ({"transfer_key"} if op_id in TRANSFER_KEY else set())
                | ({"guacamole"} if op_id in GUACAMOLE else set())
            )
            for req in sec:
                if not isinstance(req, dict) or not set(req) <= schemes or any(v != [] for v in req.values()):
                    bad(f"{where}: a security requirement {req!r} isn't {' or '.join(sorted(schemes))}")
        params = [resolve(d, p) for p in shared + op.get("parameters", [])]
        headers = {p.get("name") for p in params if p.get("in") == "header"}
        for p in params:
            if not isinstance(p.get("schema"), dict):
                bad(f"{where}: parameter {p.get('name')!r} has no schema")
            elif p.get("in") == "header":
                # An edit's preconditions, and no other header.
                if p.get("name") not in ("If-Match", "If-None-Match") or method not in ("put", "patch", "delete"):
                    bad(f"{where}: header parameter {p.get('name')!r}: only an edit takes If-Match and If-None-Match")
            elif p.get("in") not in ("query", "path"):
                bad(f"{where}: parameter {p.get('name')!r} isn't a query or path parameter")
        if method in ("put", "patch", "delete"):
            want = {"If-Match"} | ({"If-None-Match"} if method == "put" else set())
            if not want <= headers:
                bad(f"{where}: an edit documents the header parameters {sorted(want)}; it has {sorted(headers)}")
            for status in ("412", "428"):
                if status not in op.get("responses", {}):
                    bad(f"{where}: an edit documents {status}")
        query = {p.get("name"): p for p in params if p.get("in") == "query"}
        # A parameter the operation doesn't name is 400 (the filters rule), so every one documents it.
        if "400" not in op.get("responses", {}):
            bad(f"{where}: it documents no 400, which a parameter it doesn't name answers")
        ok = resolve(d, op.get("responses", {}).get("200", {}))
        schema = resolve(d, (ok.get("content") or {}).get("application/json", {}).get("schema", {}))
        if set(schema.get("properties", {})) == {"items", "next_cursor"}:
            limit = query.get("limit", {}).get("schema", {})
            cursor = query.get("cursor", {}).get("schema", {})
            if (limit.get("type"), limit.get("minimum"), limit.get("maximum"), limit.get("default")) != ("integer", 1, 200, 50):
                bad(f"{where}: a list's limit isn't an integer 1-200 with default 50: {limit!r}")
            if cursor.get("type") != "string" or cursor.get("maxLength") != 512:
                bad(f"{where}: a list's cursor isn't a string of at most 512: {cursor!r}")
            nc = resolve(d, schema["properties"]["next_cursor"])
            if not nullable(nc):
                bad(f"{where}: next_cursor can't be null")
    schemas = d.get("components", {}).get("schemas", {})
    prob = schemas.get("Problem", {})
    props = prob.get("properties", {})
    if set(props) != {"type", "title", "status", "detail", "code", "retryable", "errors"}:
        bad(f"Problem's members are {sorted(props)}")
    if set(prob.get("required", [])) != set(props) or prob.get("additionalProperties") is not False:
        bad("Problem doesn't require every member, or allows others")
    t = props.get("type", {})
    if t.get("const") != "about:blank" and t.get("enum") != ["about:blank"]:
        bad(f"Problem.type isn't about:blank: {t!r}")
    st = props.get("status", {})
    if (st.get("type"), st.get("minimum"), st.get("maximum")) != ("integer", 400, 599):
        bad(f"Problem.status isn't an integer 400-599: {st!r}")
    for name in ("title", "detail"):
        if props.get(name, {}).get("type") != "string" or props.get(name, {}).get("minLength") != 1:
            bad(f"Problem.{name} isn't a non-empty string")
    if "busy" not in (props.get("code", {}).get("enum") or []):
        bad("Problem.code's enum has no busy")
    if props.get("retryable", {}).get("type") != "boolean":
        bad("Problem.retryable isn't a boolean")
    errors = props.get("errors", {})
    if not nullable(errors) or "FieldError" not in json.dumps(errors):
        bad(f"Problem.errors isn't a list of FieldError or null: {errors!r}")
    fe = schemas.get("FieldError", {})
    fp = fe.get("properties", {})
    if set(fp) != {"in", "name", "detail"} or set(fe.get("required", [])) != set(fp) or fe.get("additionalProperties") is not False:
        bad(f"FieldError isn't exactly {{in, name, detail}}, all required: {fe!r}")
    if set(fp.get("in", {}).get("enum") or []) != {"query", "path", "body"}:
        bad("FieldError.in's enum isn't query, path and body")
    session = d.get("components", {}).get("securitySchemes", {}).get("session", {})
    if (session.get("type"), session.get("in"), session.get("name")) != ("apiKey", "cookie", "__Host-salsa_session"):
        bad(f"the session scheme isn't the cookie __Host-salsa_session: {session!r}")
    desc = d.get("info", {}).get("description", "")
    for words in (PROBLEM, "/auth/oidc/start", "return_to", "/auth/logout", "__Host-salsa_session", "If-Match",
                  # A create's precondition.
                  "If-None-Match"):
        if words not in desc:
            bad(f"the document's description doesn't name {words}")
    print(f"{len(conv)} operations under the conventions: {', '.join(sorted(conv))}", file=sys.stderr)


class Server:
    def __init__(self, url: str, ca: str):
        self.base = url.rstrip("/") + "/api/v1"
        self.ctx = ssl.create_default_context(cafile=ca)

    def get(self, path: str):
        req = urllib.request.Request(self.base + path, method="GET")
        try:
            with urllib.request.urlopen(req, context=self.ctx, timeout=60) as r:
                return r.status, r.headers.get("Content-Type", ""), json.loads(r.read() or b"null")
        except urllib.error.HTTPError as e:
            raw = e.read()
            try:
                body = json.loads(raw)
            except ValueError:
                body = raw.decode(errors="replace")
            return e.code, e.headers.get("Content-Type", ""), body


def check_problem(where: str, got, status: int, code: str, name: str | None = None) -> None:
    s, ctype, body = got
    if s != status:
        bad(f"{where}: {s}, want {status}: {str(body)[:300]}")
        return
    if not ctype.startswith(PROBLEM):
        bad(f"{where}: Content-Type {ctype!r}, not {PROBLEM}")
    if not isinstance(body, dict) or set(body) != {"type", "title", "status", "detail", "code", "retryable", "errors"}:
        bad(f"{where}: not a problem: {str(body)[:300]}")
        return
    if body["type"] != "about:blank" or body["status"] != status or body["title"] != TITLES[status] or body["code"] != code:
        bad(f"{where}: type, title, status or code wrong: {body}")
    if not isinstance(body["detail"], str) or not body["detail"]:
        bad(f"{where}: an empty detail")
    if body["retryable"] is not False:
        bad(f"{where}: {code} isn't retryable")
    if code == "invalid_request":
        errs = body["errors"]
        if not isinstance(errs, list) or not errs or not all(isinstance(e, dict) and set(e) == {"in", "name", "detail"} for e in errs):
            bad(f"{where}: errors isn't a list of FieldErrors: {errs!r}")
        elif name is not None and not any(e["in"] == "query" and e["name"] == name for e in errs):
            bad(f"{where}: errors doesn't name the query parameter {name!r}: {errs!r}")
    elif body["errors"] is not None:
        bad(f"{where}: errors isn't null for {code}")


def pages(server: Server, query: str, limit: int, where: str) -> list[str] | None:
    names: list[str] = []
    cursor = None
    for _ in range(200):
        q = query + (("&" if query else "") + f"limit={limit}")
        if cursor is not None:
            q += "&cursor=" + urllib.parse.quote(cursor, safe="")
        s, ctype, body = server.get("/targets?" + q)
        if s != 200 or not ctype.startswith("application/json") or not isinstance(body, dict):
            bad(f"{where}: GET /targets?{q} answered {s} {ctype}: {str(body)[:300]}")
            return None
        if set(body) != {"items", "next_cursor"}:
            bad(f"{where}: a page's members are {sorted(body)}")
            return None
        items = body["items"]
        if len(items) > limit or (body["next_cursor"] is not None and len(items) != limit):
            bad(f"{where}: a page of {len(items)} with limit {limit} and next_cursor {body['next_cursor']!r}")
        for it in items:
            # target-groups: a target's folder, null for none.
            if not isinstance(it, dict) or set(it) != {"name", "kind", "host", "group"}:
                bad(f"{where}: an item isn't {{name, kind, host, group}}: {it!r}")
                return None
            names.append(it["name"])
        cursor = body["next_cursor"]
        if cursor is None:
            return names
        if not isinstance(cursor, str) or not 0 < len(cursor.encode()) <= 512:
            bad(f"{where}: next_cursor {cursor!r} isn't a string of 1-512 bytes")
            return None
    bad(f"{where}: next_cursor never ended")
    return None


def live(url: str, ca: str) -> None:
    s = Server(url, ca)
    every = sorted(["dev-ssh", *[f"bulk-{i:02d}" for i in range(60)], *[f"bulk-vnc-{i}" for i in range(3)]],
                   key=lambda n: n.encode())
    for limit in (7, 1, 64):
        got = pages(s, "", limit, f"every target by {limit}")
        if got is not None and got != every:
            bad(f"paging by {limit}: {len(got)} names, want each of {len(every)} once in byte order: {got[:10]}…")
    got = pages(s, "q=BULK-1", 3, "q=BULK-1")
    if got is not None and got != [f"bulk-1{i}" for i in range(10)]:
        bad(f"q=BULK-1 (ASCII case-insensitive): {got}")
    got = pages(s, "kind=vnc", 2, "kind=vnc")
    if got is not None and got != ["bulk-vnc-0", "bulk-vnc-1", "bulk-vnc-2"]:
        bad(f"kind=vnc: {got}")
    got = pages(s, "kind=ssh&q=vnc", 5, "kind=ssh&q=vnc")
    if got is not None and got != []:
        bad(f"kind=ssh&q=vnc: {got}")
    st, _, body = s.get("/targets")
    if st != 200 or not isinstance(body, dict) or len(body.get("items", [])) != 50 or body.get("next_cursor") is None:
        bad(f"GET /targets: want the default limit's 50 items and a next_cursor: {st} {str(body)[:200]}")
    st, _, body = s.get("/targets?limit=200")
    if st != 200 or not isinstance(body, dict) or len(body.get("items", [])) != len(every) or body.get("next_cursor") is not None:
        bad(f"GET /targets?limit=200: want all {len(every)} and no next_cursor: {st} {str(body)[:200]}")
    st, _, first = s.get("/targets?q=bulk&limit=2")
    cursor = urllib.parse.quote(str((first or {}).get("next_cursor") if isinstance(first, dict) else ""), safe="")
    for q, name in (("limit=0", "limit"), ("limit=201", "limit"), ("limit=abc", "limit"), ("limit=1.5", "limit"),
                    ("kind=telnet", "kind"), ("q=", "q"), ("q=" + "a" * 129, "q"), ("cursor=garbage", "cursor"),
                    ("cursor=" + "A" * 513, "cursor"), ("bogus=1", "bogus"), ("limit=2&limit=3", "limit"),
                    (f"q=other&cursor={cursor}", "cursor"), (f"cursor={cursor}", "cursor"),
                    (f"q=bulk&kind=vnc&cursor={cursor}", "cursor")):
        check_problem(f"GET /targets?{q[:60]}", s.get("/targets?" + q), 400, "invalid_request", name)
    st, _, ok = s.get(f"/targets?q=bulk&limit=2&cursor={cursor}")
    if st != 200:
        bad(f"a cursor with its own query: {st} {str(ok)[:200]}")
    for path in ("/me", "/targets/bulk-vnc-1"):
        check_problem(f"GET {path}?bogus=1", s.get(path + "?bogus=1"), 400, "invalid_request", "bogus")
    check_problem("GET /targets/no-such-target", s.get("/targets/no-such-target"), 404, "not_found")
    st, ctype, body = s.get("/targets/bulk-vnc-1")
    if (st, body) != (200, {"name": "bulk-vnc-1", "kind": "vnc", "files": "both"}) or not ctype.startswith("application/json"):
        bad(f"GET /targets/bulk-vnc-1: {st} {ctype} {body}")


def main(argv: list[str]) -> int:
    if len(argv) == 3 and argv[1] == "validate":
        validate(argv[2])
    elif len(argv) == 4 and argv[1] == "live":
        live(argv[2], argv[3])
    else:
        print(__doc__, file=sys.stderr)
        return 2
    if problems:
        print(f"{len(problems)} problem(s)", file=sys.stderr)
        return 1
    print("ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
