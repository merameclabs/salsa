#!/usr/bin/env python3
"""Gate 55: the server's preferences agree with the published schema. Run with `python3 -I`.

    prefs.py URL CA_FILE

Against `salsa serve --dev` at URL (prefs.sh), as --dev's browser, whose preferences are the dev
principal's. A corpus of Preferences bodies (each member's values, the escape chord's grammar at its
edges, each member removed, a member added, bodies that aren't objects), each PUT with `If-Match: *`:
- what api/openapi.json's Preferences accepts, the server accepts (200) and answers as it was sent,
  with a strong tag;
- what the schema refuses, the server refuses: 400 invalid_request, with a body FieldError whose
  pointer is on the same branch as one of the schema's failing members (one pointer a prefix of the
  other).
It also checks that @salsa/api's PreferencesSchema is the document's Preferences as a standalone
JSON Schema, and puts the defaults back at the end. It prints every problem
it finds, and exits 1 if there were any.
"""

from __future__ import annotations

import json
import os
import re
import ssl
import sys
import urllib.error
import urllib.request
from pathlib import Path

from jsonschema import Draft202012Validator
from referencing import Registry
from referencing.jsonschema import DRAFT202012

ROOT = Path(os.environ.get("REPO_ROOT", "."))
DOC_URI = "urn:salsa:openapi"
DEFAULTS = {"escape_chord": "Ctrl+Alt+Shift+Enter", "keyboard_layout": "auto", "cmd_as_ctrl": "auto",
            "muted": False, "screen_reader": False, "recent_targets": True,
            "notify": ["confirm", "reply", "request", "failed", "ended"],
            "palette_key": True,
            "input_takes_over": True}
LAYOUTS = ["auto", "translated", "us", "gb", "de", "fr", "es", "it", "se", "jp"]
TAG = re.compile(r'^"[0-9a-f]{32}"$')
problems: list[str] = []


def bad(text: str) -> None:
    problems.append(text)
    print(f"FAIL: {text}", file=sys.stderr)


class Server:
    def __init__(self, url: str, ca: str):
        self.base = url.rstrip("/") + "/api/v1"
        self.ctx = ssl.create_default_context(cafile=ca)

    def call(self, method: str, path: str, body=None, headers=None, raw: bytes | None = None):
        data = raw if raw is not None else (None if body is None else json.dumps(body).encode())
        h = {"Sec-Fetch-Site": "same-origin", **(headers or {})}
        if data is not None:
            h["Content-Type"] = "application/json"
        req = urllib.request.Request(self.base + path, data=data, method=method, headers=h)
        try:
            with urllib.request.urlopen(req, context=self.ctx, timeout=60) as r:
                raw_answer, status, hdrs = r.read(), r.status, r.headers
        except urllib.error.HTTPError as e:
            raw_answer, status, hdrs = e.read(), e.code, e.headers
        try:
            parsed = json.loads(raw_answer) if raw_answer else None
        except ValueError:
            parsed = None
        return status, parsed, hdrs


def pointer(path) -> str:
    return "".join("/" + str(p).replace("~", "~0").replace("/", "~1") for p in path)


def related(a: str, b: str) -> bool:
    return a == b or a.startswith(b + "/") or b.startswith(a + "/") or a == "" or b == ""


def corpus() -> list:
    """The bodies: dicts (documents) and bytes (raw bodies that aren't JSON objects)."""
    out: list = [dict(DEFAULTS)]
    for layout in LAYOUTS + ["AUTO", "xx", "", None, 1]:
        out.append({**DEFAULTS, "keyboard_layout": layout})
    for cmd in ["auto", "on", "off", True, "yes", None]:
        out.append({**DEFAULTS, "cmd_as_ctrl": cmd})
    for member in ("muted", "screen_reader", "recent_targets", "palette_key", "input_takes_over"):
        for value in [True, False, "true", 0, None]:
            out.append({**DEFAULTS, member: value})
    # agent-notify: a set of kinds, in any order.
    for kinds in [[], ["ended", "confirm"], ["confirm", "confirm"], ["mail"], "confirm", None, [1], ["reply"]]:
        out.append({**DEFAULTS, "notify": kinds})
    chords = [
        # The grammar's accepted edges.
        "Ctrl+Alt+Shift+Enter", "Ctrl+Alt+KeyQ", "Shift+Meta+F12", "Ctrl+Alt+Shift+Meta+Slash",
        "Alt+Shift+Digit0", "Ctrl+Meta+ArrowUp", "Alt+Meta+Backquote", "Ctrl+Shift+Space", "Ctrl+Alt+F10",
        "Alt+Shift+Meta+PageDown", "Ctrl+Alt+Shift+KeyK",
        # And what it refuses.
        "Ctrl+KeyQ", "Alt+Ctrl+KeyQ", "Ctrl+Alt+Tab", "Ctrl+Alt+Escape", "Ctrl+Alt+keyq", "Ctrl+Alt+Q",
        "Ctrl+Alt+F13", "Ctrl+Alt+F0", "Ctrl+Alt+Shift+Enter ", " Ctrl+Alt+Shift+Enter", "", "Ctrl+Ctrl+KeyQ",
        "Ctrl+Alt+ShiftLeft", "ctrl+alt+KeyQ", "Ctrl+Alt+", "Ctrl+Alt+Shift", "Shift+KeyQ", "Meta+KeyQ",
        # No case ends in a newline: Python's `$`, which jsonschema uses, matches before one, and
        # ECMA-262's, the schema's dialect, doesn't.
        "Ctrl+Alt+Enter+KeyQ", 5, None,
    ]
    for chord in chords:
        out.append({**DEFAULTS, "escape_chord": chord})
    for member in DEFAULTS:
        out.append({k: v for k, v in DEFAULTS.items() if k != member})
    out.append({**DEFAULTS, "theme": "dark"})
    out.append({})
    out.extend([b"[]", b'"x"', b"null", b"5", b"nope", b""])
    return out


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

    out: dict = {"$schema": "https://json-schema.org/draft/2020-12/schema", "$id": f"urn:salsa:api:{name}"}
    out.update(rewrite(schemas[name]))
    used = refs(schemas[name], set())
    if used:
        out["$defs"] = {k: rewrite(schemas[k]) for k in sorted(used)}
    return out


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    server = Server(argv[1], argv[2])
    doc = json.loads((ROOT / "api/openapi.json").read_text())
    if "Preferences" not in doc.get("components", {}).get("schemas", {}):
        bad("api/openapi.json has no components.schemas.Preferences")
        return 1
    registry = Registry().with_resource(DOC_URI, DRAFT202012.create_resource(doc))
    schema = Draft202012Validator({"$ref": f"{DOC_URI}#/components/schemas/Preferences"}, registry=registry)
    if list(schema.iter_errors(DEFAULTS)):
        bad("the document's Preferences refuses the defaults")
    # The schema's defaults are the server's.
    props = doc["components"]["schemas"]["Preferences"].get("properties", {})
    got_defaults = {k: props.get(k, {}).get("default") for k in DEFAULTS}
    if got_defaults != DEFAULTS:
        bad(f"Preferences' defaults are {got_defaults}, want {DEFAULTS}")

    n_ok = n_refused = 0
    for body in corpus():
        raw = body if isinstance(body, bytes) else None
        if raw is not None:
            try:
                value = json.loads(raw)
                errors = list(schema.iter_errors(value))
            except ValueError:
                value, errors = None, ["not JSON"]
        else:
            value, errors = body, list(schema.iter_errors(body))
        status, answer, hdrs = server.call("PUT", "/me/preferences", None if raw is not None else body,
                                           {"If-Match": "*"}, raw=raw)
        shown = (raw.decode(errors="replace") if raw is not None else json.dumps(body))[:120]
        if not errors:
            n_ok += 1
            if status != 200 or not isinstance(answer, dict):
                bad(f"{shown}: the schema accepts it, but the server answered {status}: {json.dumps(answer)[:200]}")
                continue
            # agent-notify: `notify` is answered in its kinds' order, whatever the body's.
            if isinstance(value.get("notify"), list):
                value = {**value, "notify": [k for k in DEFAULTS["notify"] if k in value["notify"]]}
            if answer.get("preferences") != value:
                bad(f"{shown}: answered as {json.dumps(answer.get('preferences'))[:200]}")
            if not TAG.match(str(answer.get("etag", ""))) or hdrs.get("ETag") != answer.get("etag"):
                bad(f"{shown}: the ETag {hdrs.get('ETag')!r} isn't a strong tag equal to etag {answer.get('etag')!r}")
            if "no-store" not in (hdrs.get("Cache-Control") or ""):
                bad(f"{shown}: Cache-Control {hdrs.get('Cache-Control')!r}, want no-store")
            continue
        n_refused += 1
        if status != 400 or not isinstance(answer, dict) or answer.get("code") != "invalid_request":
            bad(f"{shown}: the schema refuses it, but the server answered {status}: {json.dumps(answer)[:200]}")
            continue
        named = [e.get("name", "") for e in (answer.get("errors") or []) if e.get("in") == "body"]
        wanted = [pointer(e.absolute_path) for e in errors if not isinstance(e, str)] or [""]
        if not any(related(a, b) for a in named for b in wanted):
            bad(f"{shown}: the server names {named}, the schema's errors are at {wanted}")

    # The published constant.
    ts = (ROOT / "web/packages/api/src/api.ts").read_text()
    marker = "export const PreferencesSchema = "
    if marker not in ts:
        bad("web/packages/api/src/api.ts exports no PreferencesSchema")
    else:
        start = ts.index(marker) + len(marker)
        try:
            const, end = json.JSONDecoder().raw_decode(ts, start)
        except ValueError as e:
            bad(f"PreferencesSchema's initializer isn't JSON: {e}")
        else:
            if not ts[end:].lstrip().startswith("as const"):
                bad("PreferencesSchema's JSON isn't followed by `as const`")
            if const != standalone(doc, "Preferences"):
                bad("PreferencesSchema isn't the document's Preferences as a standalone JSON Schema")

    # The defaults back, for whatever runs next on this server.
    status, _, _ = server.call("PUT", "/me/preferences", DEFAULTS, {"If-Match": "*"})
    if status != 200:
        bad(f"putting the defaults back answered {status}")
    print(f"{n_ok} accepted and {n_refused} refused preferences bodies", file=sys.stderr)
    if problems:
        print(f"{len(problems)} problem(s)", file=sys.stderr)
        return 1
    print("ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
