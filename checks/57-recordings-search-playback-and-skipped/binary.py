#!/usr/bin/env python3
"""Gate 57: the contract's binary answers. Run with `python3 -I`.

    binary.py

- api/openapi.json: exactly the operations WANT names answer a 2xx that isn't application/json:
  recording_cast (200 application/x-asciicast), recording_records (200
  application/vnd.salsa.records), audit_export (200 application/jsonl), live_session_thumbnail
  (200 image/jpeg or text/plain), approval_screen (200 image/png or image/jpeg) and the rest of
  WANT, each with exactly those media types, each with the schema
  {"type": "string", "format": "binary"} (a description beside it is fine). An operation's `raw`
  (api.ts) names its types joined by ", ".
- web/packages/api/src/api.ts (the generated client): `ApiRequest` has `readonly raw?: string`; the
  methods recordingCast and recordingRecords answer `Promise<Response>` and send `raw` with their media
  type; no other method answers a Response.
- sdk/python/src/salsa_sdk/api.py (the generated Python SDK): recording_cast and recording_records
  answer `bytes`; no other method does. It has only the operations an agent calls (their security
  names `dpop`): a person's own, such as approval_screen, are left out of it.
- sdk/python/tests/test_core.py has `def test_binary_answers_are_bytes` (48.sdk.tests runs it).

It prints every problem it finds, and exits 1 if there was any. Standard library only.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DOC = ROOT / "api" / "openapi.json"
TS = ROOT / "web" / "packages" / "api" / "src" / "api.ts"
PY = ROOT / "sdk" / "python" / "src" / "salsa_sdk" / "api.py"
PY_TEST = ROOT / "sdk" / "python" / "tests" / "test_core.py"
# The audit log's export is JSON Lines.
WANT = {"recording_cast": ("get", "/recordings/{id}/cast", "application/x-asciicast"),
        "recording_records": ("get", "/recordings/{id}/records", "application/vnd.salsa.records"),
        "audit_export": ("get", "/audit/export", "application/jsonl"),
        # A live session's thumbnail: a desktop's JPEG or a terminal's text.
        "live_session_thumbnail": ("get", "/live-sessions/{id}/thumbnail", "image/jpeg, text/plain"),
        # The screen a desktop act was held on; a JPEG when the observation's PNG was over
        # max_bytes.
        "approval_screen": ("get", "/me/approvals/{id}/screen", "image/png, image/jpeg"),
        # A file of a person's own terminal session.
        "session_file_download": ("get", "/live-sessions/{id}/file", "application/octet-stream"),
        # A transfer's file, or several as an archive.
        "session_transfer_data": ("get", "/live-sessions/{id}/transfers/{transfer}/data",
                                  "application/octet-stream, application/zip"),
        # A desktop recording's video.
        "recording_video": ("get", "/recordings/{id}/video", "video/mp4"),
        # A desktop recording's display checkpoint.
        "recording_checkpoint": ("get", "/recordings/{id}/checkpoint", "application/vnd.salsa.records"),
        # A recording's trajectory, and an image it names.
        "recording_trajectory": ("get", "/recordings/{id}/trajectory", "application/jsonl"),
        "recording_image": ("get", "/recordings/{id}/image", "image/png, image/jpeg")}
TS_NAMES = {"recording_cast": "recordingCast", "recording_records": "recordingRecords",
            "audit_export": "auditExport", "live_session_thumbnail": "liveSessionThumbnail",
            "approval_screen": "approvalScreen", "session_file_download": "sessionFileDownload",
            "session_transfer_data": "sessionTransferData",
            "recording_video": "recordingVideo", "recording_checkpoint": "recordingCheckpoint",
            "recording_trajectory": "recordingTrajectory", "recording_image": "recordingImage"}


def medias(joined: str) -> list[str]:
    """WANT's media types, joined by ", "."""
    return joined.split(", ")
problems: list[str] = []


def bad(text: str) -> None:
    problems.append(text)


def resolve(doc: dict, node: dict) -> dict:
    while isinstance(node, dict) and "$ref" in node:
        at = doc
        for part in node["$ref"].lstrip("#/").split("/"):
            at = at[part]
        node = at
    return node


def contract() -> None:
    before = len(problems)
    doc = json.loads(DOC.read_text())
    binary: dict[str, tuple[str, str, str, dict]] = {}
    for path, item in doc.get("paths", {}).items():
        for method, op in item.items():
            if not isinstance(op, dict) or "operationId" not in op:
                continue
            for status, resp in op.get("responses", {}).items():
                if not status.startswith("2"):
                    continue
                content = resolve(doc, resp).get("content") or {}
                others = [media for media in content if media != "application/json"]
                if status == "206":
                    # A range of what the 200 answers, never anything else.
                    whole = resolve(doc, op["responses"].get("200", {})).get("content") or {}
                    if not set(content) <= set(whole):
                        bad(f"{op['operationId']} 206's content is {sorted(content)}, not of 200's {sorted(whole)}")
                elif others:
                    binary[op["operationId"]] = (method, path, ", ".join(others), content)
    if set(binary) != set(WANT):
        bad(f"the operations with a binary answer are {sorted(binary)}, not {sorted(WANT)}")
    for op_id, (method, path, media) in WANT.items():
        got = binary.get(op_id)
        if got is None:
            bad(f"{op_id} has no binary answer")
            continue
        if (got[0], got[1], got[2]) != (method, path, media):
            bad(f"{op_id} is {got[0].upper()} {got[1]} answering {got[2]}, not {method.upper()} {path} answering {media}")
        op = doc["paths"][path][method] if path in doc["paths"] and method in doc["paths"][path] else {}
        content = resolve(doc, op.get("responses", {}).get("200", {})).get("content") or {}
        if set(content) != set(medias(media)):
            bad(f"{op_id} 200's content is {sorted(content)}, not exactly {media}")
        for one in medias(media):
            schema = (content.get(one) or {}).get("schema") or {}
            if {k: v for k, v in schema.items() if k != "description"} != {"type": "string", "format": "binary"}:
                bad(f"{op_id} 200's {one} schema is {schema}, not {{type: string, format: binary}}")
    if len(problems) == before:
        print(f"ok: the document's binary answers: {sorted(binary)}")


def typescript() -> None:
    before = len(problems)
    text = TS.read_text()
    if not re.search(r"interface ApiRequest \{[^}]*\breadonly raw\?: string;", text, re.S):
        bad("api.ts: ApiRequest has no `readonly raw?: string`")
    for op_id, name in TS_NAMES.items():
        # The arguments may hold `{}`: the generator writes `query: XQuery = {}` when every query
        # parameter is optional (recordingRecords' from_ms).
        m = re.search(rf"^  {name}\((?P<args>(?:[^{{]|\{{\}})*?)\): Promise<Response> \{{(?P<body>.*?)^  \}}", text,
                      re.M | re.S)
        if m is None:
            bad(f"api.ts: {name} doesn't answer Promise<Response>")
        elif f'raw: "{WANT[op_id][2]}"' not in m.group("body"):
            bad(f'api.ts: {name} doesn\'t send raw: "{WANT[op_id][2]}"')
    others = [n for n in re.findall(r"^  (\w+)\((?:[^{]|\{\})*?\): Promise<Response> \{", text, re.M | re.S)
              if n not in TS_NAMES.values()]
    if others:
        bad(f"api.ts: other methods answer Promise<Response>: {others}")
    if len(problems) == before:
        print(f"ok: @salsa/api's {', '.join(TS_NAMES.values())} answer Promise<Response>")


def agents_ops() -> set[str]:
    """The operations whose security names `dpop`: the Python SDK, an agent's, has those alone
    (sdk/python/gen.py), so a person's own (approval_screen) isn't in it."""
    doc = json.loads(DOC.read_text())
    return {op["operationId"] for item in doc.get("paths", {}).values() for op in item.values()
            if isinstance(op, dict) and any("dpop" in s for s in op.get("security", []))}


def python() -> None:
    before = len(problems)
    text = PY.read_text()
    wanted = [op_id for op_id in WANT if op_id in agents_ops()]
    for op_id in wanted:
        if not re.search(rf"^    def {op_id}\((?:[^)]|\n)*?\) -> bytes:", text, re.M):
            bad(f"api.py: {op_id} doesn't answer bytes")
    for op_id in set(WANT) - set(wanted):
        if re.search(rf"^    def {op_id}\(", text, re.M):
            bad(f"api.py: {op_id} is a person's operation alone, and is in the agent's SDK")
    # The operations are Api's public methods; `Api._raw` is the helper they answer through, not
    # an operation.
    others = [n for n in re.findall(r"^    def (\w+)\((?:[^)]|\n)*?\) -> bytes:", text, re.M)
              if n not in wanted and not n.startswith("_")]
    if others:
        bad(f"api.py: other operations answer bytes: {others}")
    if not re.search(r"^    def _raw\((?:[^)]|\n)*?\) -> bytes:", text, re.M):
        bad("api.py: no Api._raw answering bytes")
    if not re.search(r"^def test_binary_answers_are_bytes\(", PY_TEST.read_text(), re.M):
        bad(f"{PY_TEST.relative_to(ROOT)} has no test_binary_answers_are_bytes")
    if len(problems) == before:
        print(f"ok: the Python SDK's {', '.join(wanted)} answer bytes, with their test")


def main() -> int:
    for f in (DOC, TS, PY, PY_TEST):
        if not f.is_file():
            print(f"FAIL: {f.relative_to(ROOT)} is missing", file=sys.stderr)
            return 1
    contract()
    typescript()
    python()
    for p in problems:
        print(f"FAIL: {p}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
