#!/usr/bin/env python3
"""Generates Salsa's REST clients from its OpenAPI document.

    python3 gen.py [--check] [--lang python|typescript] api/openapi.json OUT

It reads the document into one small model (the schemas as records of typed fields, or unions of
them; the operations with their paths, path, query and header parameters, bodies and security),
then an emitter writes OUT from it:

- `--lang python` (the default): the Python SDK's `src/salsa_sdk/api.py`, a `TypedDict` for each
  schema and a class `Api` with a method for each operation a service principal calls (its
  security names `dpop`), in the document's order;
- `--lang typescript`: `@salsa/api`'s `web/packages/api/src/api.ts`, an interface or a type for
  each schema, `OPERATIONS`, a class `Api` with a method for every operation, and for each schema
  a request body names, `<Name>Schema`: the schema as a standalone JSON Schema 2020-12,
  which a form or an embedder validates against.

Header parameters (an edit's `If-Match` and `If-None-Match`) follow the query
parameters: keyword-only in Python (`if_match`), and in TypeScript one `headers` argument after the
body (`{ifMatch?, ifNoneMatch?}`).

With `--check` it writes nothing, and exits 1 (saying so) when OUT differs from what it would
write; it prints nothing when OUT is current. The output depends only on the document, so it is
reproducible byte for byte.

Standard library only, so it runs under `python3 -I`.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import keyword
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

# -- The model ----------------------------------------------------------------------------------

# A type: ("prim", "str" | "int" | "float" | "bool" | "any"), ("object", [FIELDS]) for a nested
# object (no fields: any object), ("ref", NAME), ("list", TYPE), ("literal", [VALUES]),
# ("union", [TYPES]) for one of several, ("optional", TYPE) for T | null.
Type = tuple[Any, ...]


@dataclass
class Field:
    name: str
    type: Type
    required: bool
    description: str


@dataclass
class Record:
    name: str
    description: str
    fields: list[Field]
    # A schema that is one of several objects (`oneOf`): each one's fields. None for an object.
    variants: list[list[Field]] | None = None
    # A schema that is neither an object nor a union of them (an enum, say): its type.
    alias: Type | None = None


@dataclass
class Operation:
    id: str
    method: str
    path: str
    summary: str
    params: list[str]
    body: str | None
    returns: Type | None  # None: no content (204), or a binary answer (raw)
    query: list[Field] = field(default_factory=list)
    # Header parameters, by their HTTP names.
    headers: list[Field] = field(default_factory=list)
    # The security schemes it takes (its own `security`, else the document's), in order.
    security: list[str] = field(default_factory=list)
    # A 2xx answer of a media type other than application/json is binary:
    # the media type, or the types joined by ", " (live_session_thumbnail's JPEG or text), as
    # `Accept` names them. TypeScript answers the `Response`, unread; Python its bytes.
    raw: str | None = None
    # A request body of bytes (a media type other than application/json), sent
    # as it is: its media types, the first the one sent when the caller names none (a clip to
    # transcribe is WebM, MP4 or Ogg). TypeScript takes a `Blob`, sent as its own type when it has
    # one of several; Python `bytes` and, of several, the type.
    data: list[str] | None = None


@dataclass
class Model:
    base: str
    records: list[Record] = field(default_factory=list)
    operations: list[Operation] = field(default_factory=list)


PRIMS = {"string": "str", "integer": "int", "number": "float", "boolean": "bool"}
METHODS = ("get", "put", "post", "delete", "patch")


def ref_name(ref: str) -> str:
    prefix = "#/components/schemas/"
    if not ref.startswith(prefix):
        raise SystemExit(f"gen.py: unsupported $ref {ref!r}")
    return ref[len(prefix) :]


def is_null(schema: dict[str, Any]) -> bool:
    return schema.get("type") == "null"


def fields_of(schema: dict[str, Any]) -> list[Field]:
    required = set(schema.get("required", []))
    return [
        Field(prop, type_of(sub), prop in required, str(sub.get("description", "")))
        for prop, sub in schema.get("properties", {}).items()
    ]


def type_of(schema: dict[str, Any]) -> Type:
    if "$ref" in schema:
        return ("ref", ref_name(schema["$ref"]))
    for combo in ("oneOf", "anyOf"):
        if combo in schema:
            parts = schema[combo]
            rest = [p for p in parts if not is_null(p)]
            inner = type_of(rest[0]) if len(rest) == 1 else ("union", [type_of(p) for p in rest])
            return ("optional", inner) if len(rest) < len(parts) else inner
    if "const" in schema:
        return ("literal", [schema["const"]])
    if "enum" in schema:
        values = schema["enum"]
        lit: Type = ("literal", [v for v in values if v is not None])
        return ("optional", lit) if None in values else lit
    t = schema.get("type")
    nullable = False
    if isinstance(t, list):
        nullable = "null" in t
        rest = [x for x in t if x != "null"]
        t = rest[0] if len(rest) == 1 else None
    if t in PRIMS:
        out: Type = ("prim", PRIMS[t])
    elif t == "array":
        items = schema.get("items")
        out = ("list", type_of(items) if isinstance(items, dict) else ("prim", "any"))
    elif t == "object":
        out = ("object", fields_of(schema))
    else:
        out = ("prim", "any")
    return ("optional", out) if nullable else out


def json_schema(content: dict[str, Any] | None) -> dict[str, Any] | None:
    if not content:
        return None
    media = content.get("application/json")
    if not isinstance(media, dict):
        return None
    schema = media.get("schema")
    return schema if isinstance(schema, dict) else None


def read_record(name: str, schema: dict[str, Any]) -> Record:
    record = Record(name, str(schema.get("description", "")), fields_of(schema))
    parts = schema.get("oneOf")
    if not record.fields and isinstance(parts, list):
        if all(isinstance(p, dict) and "properties" in p for p in parts):
            record.variants = [fields_of(p) for p in parts]
        else:
            record.alias = type_of(schema)
    elif not record.fields and ("enum" in schema or schema.get("type") not in (None, "object")):
        record.alias = type_of(schema)
    return record


def security_of(doc: dict[str, Any], op: dict[str, Any]) -> list[str]:
    names: list[str] = []
    for requirement in op.get("security", doc.get("security", [])):
        for scheme in requirement:
            if scheme not in names:
                names.append(scheme)
    return names


def params_in(every: list[dict[str, Any]], where: str) -> list[Field]:
    """The parameters of `every` that go `in` the query or the headers, as fields."""
    return [
        Field(
            p["name"],
            type_of(p.get("schema", {})),
            bool(p.get("required", False)),
            str(p.get("description", "")),
        )
        for p in every
        if p.get("in") == where
    ]


def read_model(doc: dict[str, Any]) -> Model:
    servers = doc.get("servers") or [{"url": ""}]
    model = Model(base=str(servers[0].get("url", "")).rstrip("/"))
    for name, schema in doc.get("components", {}).get("schemas", {}).items():
        model.records.append(read_record(name, schema))
    for path, item in doc.get("paths", {}).items():
        shared = item.get("parameters", [])
        for method in item:
            if method not in METHODS:
                continue
            op = item[method]
            every = shared + op.get("parameters", [])
            params = [p for p in every if p.get("in") == "path"]
            query = params_in(every, "query")
            headers = params_in(every, "header")
            order = {p["name"]: path.find("{" + p["name"] + "}") for p in params}
            names = sorted(order, key=lambda n: order[n])
            body = json_schema(op.get("requestBody", {}).get("content"))
            given = op.get("requestBody", {}).get("content", {})
            sent = [m for m in given if m != "application/json"]
            returns: Type | None = None
            raw: str | None = None
            for status in sorted(op.get("responses", {})):
                if not status.startswith("2"):
                    continue
                content = op["responses"][status].get("content")
                schema = json_schema(content)
                if schema is not None:
                    returns = type_of(schema)
                    break
                binary = [m for m in content or {} if m != "application/json"]
                if binary:
                    raw = ", ".join(binary)
                    break
            model.operations.append(
                Operation(
                    id=op["operationId"],
                    method=method.upper(),
                    path=path,
                    summary=str(op.get("summary", "")),
                    params=names,
                    body=ref_name(body["$ref"]) if body and "$ref" in body else None,
                    returns=returns,
                    query=query,
                    headers=headers,
                    security=security_of(doc, op),
                    raw=raw,
                    data=sent or None,
                )
            )
    return model


# -- The Python emitter -------------------------------------------------------------------------


def py_type(t: Type) -> str:
    kind = t[0]
    if kind == "prim":
        return "Any" if t[1] == "any" else str(t[1])
    if kind == "object":
        return "dict[str, Any]"
    if kind == "union":
        return "Any"
    if kind == "ref":
        return str(t[1])
    if kind == "list":
        return f"list[{py_type(t[1])}]"
    if kind == "literal":
        return "Literal[" + ", ".join(json.dumps(v) for v in t[1]) + "]"
    if kind == "optional":
        inner = t[1]
        if inner[0] == "literal":
            return "Literal[" + ", ".join([json.dumps(v) for v in inner[1]] + ["None"]) + "]"
        return f"{py_type(inner)} | None"
    raise SystemExit(f"gen.py: unknown type {t!r}")


def wrap(text: str, width: int) -> list[str]:
    """`text`'s words in lines of at most `width` characters (a longer word alone)."""
    lines, line = [], ""
    for w in text.split(" "):
        if line and len(line) + 1 + len(w) > width:
            lines.append(line)
            line = w
        else:
            line = f"{line} {w}" if line else w
    lines.append(line)
    return lines


def docstring(text: str, indent: str) -> list[str]:
    text = " ".join(text.split()).replace("\\", "\\\\").replace('"""', '\\"\\"\\"')
    if not text:
        return []
    width = 100 - len(indent) - 3
    lines = wrap(text, width)
    if len(lines) == 1 and len(lines[0]) + 6 <= width + 3:
        return [f'{indent}"""{lines[0]}"""']
    return [f'{indent}"""'] + [f"{indent}{x}" for x in lines] + [f'{indent}"""']


def py_field(f: Field) -> list[str]:
    """A record's member, in `ruff format`'s layout: a `Literal` too long for a line is one
    value a line."""
    t = py_type(f.type)
    line = f"    {f.name}: {'Required[' + t + ']' if f.required else t}"
    if len(line) <= 100 or not t.startswith("Literal[") or not t.endswith("]"):
        return [line]
    values = t[len("Literal[") : -1].split(", ")
    if f.required:
        return (
            [f"    {f.name}: Required[", "        Literal["]
            + [f"            {v}," for v in values]
            + ["        ]", "    ]"]
        )
    return [f"    {f.name}: Literal["] + [f"        {v}," for v in values] + ["    ]"]


def emit_record(r: Record) -> list[str]:
    out: list[str] = []
    if r.variants is not None or r.alias is not None:
        # One of several shapes, or no object at all: an alias. A class with no member would
        # refuse every key a caller gives it. The type is a string, since a later schema may be
        # named.
        text = " ".join(r.description.split())
        out += [f"# {line}" for line in wrap(text, 98)] if text else []
        t = "dict[str, Any]" if r.alias is None else py_type(r.alias)
        quoted = f"'{t}'" if '"' in t else f'"{t}"'
        out.append(f"{r.name}: TypeAlias = {quoted}")
        return out
    usable = all(f.name.isidentifier() and not keyword.iskeyword(f.name) for f in r.fields)
    if usable:
        out.append(f"class {r.name}(TypedDict, total=False):")
        doc = docstring(r.description, "    ")
        out += doc + ([""] if doc and r.fields else [])
        for f in r.fields:
            out += py_field(f)
        if not r.fields and not r.description:
            out.append("    pass")
    else:
        # A member that isn't a Python name (such as `return`): the functional syntax, with each
        # type as a string, since a later schema may be named.
        out.append(f"{r.name} = TypedDict(")
        out.append(f'    "{r.name}",')
        out.append("    {")
        for f in r.fields:
            t = py_type(f.type)
            t = f"Required[{t}]" if f.required else t
            quoted = f"'{t}'" if '"' in t else f'"{t}"'
            out.append(f'        "{f.name}": {quoted},')
        out.append("    },")
        out.append("    total=False,")
        out.append(")")
        if r.description:
            text = " ".join(r.description.split())
            out.append(f"{r.name}.__doc__ = {json.dumps(text)}")
    return out


def py_header(name: str) -> str:
    """A header parameter's Python name: `If-Match` is `if_match`."""
    return name.lower().replace("-", "_")


def emit_operation(o: Operation) -> list[str]:
    args = ["self"] + [f"{p}: str" for p in o.params]
    if o.body is not None:
        args.append(f"body: {o.body}")
    if o.data is not None:
        args.append("data: bytes")
        if len(o.data) > 1:
            kinds = ", ".join(json.dumps(m) for m in o.data)
            args.append(f"media: Literal[{kinds}] = {json.dumps(o.data[0])}")
    # Query parameters, then header parameters: keyword-only, typed by their schemas, and not
    # sent when None.
    if o.query or o.headers:
        args.append("*")
    for q in o.query:
        t = py_type(q.type)
        args.append(f"{q.name}: {t}" if q.required else f"{q.name}: {t} | None = None")
    for h in o.headers:
        t = py_type(h.type)
        name = py_header(h.name)
        args.append(f"{name}: {t}" if h.required else f"{name}: {t} | None = None")
    ret = "bytes" if o.raw else "None" if o.returns is None else py_type(o.returns)
    sig = f"    def {o.id}({', '.join(args)}) -> {ret}:"
    if len(sig) > 100:
        sig = f"    def {o.id}(\n        " + ",\n        ".join(args) + f",\n    ) -> {ret}:"
    out = [sig]
    out += docstring(o.summary, "        ")
    path = o.path
    for p in o.params:
        path = path.replace("{" + p + "}", "{_seg(" + p + ")}")
    path_expr = f'f"{path}"' if o.params else f'"{path}"'
    body = "body" if o.body is not None else "None"
    query = ""
    if o.query:
        items = [f'"{q.name}": {q.name}' for q in o.query]
        line = "        query = {" + ", ".join(items) + "}"
        if len(line) > 100:
            line = (
                "        query = {\n" + "".join(f"            {i},\n" for i in items) + "        }"
            )
        out.append(line)
        query = ", query"
    if o.headers:
        items = [f'"{h.name}": {py_header(h.name)}' for h in o.headers]
        line = "        headers = {" + ", ".join(items) + "}"
        if len(line) > 100:
            listed = "".join(f"            {i},\n" for i in items)
            line = "        headers = {\n" + listed + "        }"
        out.append(line)
        query = (query or ", None") + ", headers"
    args = f'"{o.method}", {path_expr}, {body}{query}'
    call = f"self._call({args})"
    prefix = "        " if o.returns is None else "        answer = "
    if len(prefix + call) > 100:
        # As ruff formats it: the arguments on a line of their own, or one a line.
        if len("            " + args) <= 100:
            call = f"self._call(\n            {args}\n        )"
        else:
            parts = [f'"{o.method}"', path_expr, *f"{body}{query}".split(", ")]
            call = "self._call(\n" + "".join(f"            {a},\n" for a in parts) + "        )"
    if o.data is not None:
        media = "media" if len(o.data) > 1 else json.dumps(o.data[0])
        out.append(f'        answer = self._data("{o.method}", {path_expr}, data, {media})')
        out.append(f"        return cast({json.dumps(ret)}, answer)")
        return out
    if o.raw:
        args = [f'"{o.method}"', path_expr, json.dumps(o.raw)] + (["query"] if o.query else [])
        line = f"        return self._raw({', '.join(args)})"
        if len(line) > 100:
            line = (
                "        return self._raw(\n"
                + "".join(f"            {a},\n" for a in args)
                + "        )"
            )
        out.append(line)
        return out
    if o.returns is None:
        out.append(f"        {call}")
    else:
        out.append(f"        answer = {call}")
        out.append(f"        return cast({json.dumps(ret)}, answer)")
    return out


HEADER = """\
# Generated by sdk/python/gen.py from api/openapi.json (sha256 {sha}). Do not edit.
\"\"\"Salsa's agent API over REST (`{base}`): a `TypedDict` for each of the document's schemas, and
`Api`, a method per operation. `salsa_sdk.Salsa().api` is one.

Every method sends its request as the agent file's principal and returns the 2xx answer's JSON
(`None` for 204; the body's `bytes` for a binary answer), or raises `SalsaError` with the
error's code, message, `retryable` and `Retry-After`, from the envelope or from problem details.
Only the operations a service principal calls are here (their security names `dpop`); query and
header parameters (an edit's `if_match` and `if_none_match`) are keyword-only, and `None` isn't
sent. `Api.last_resumed` is true when the last answer carried `Salsa-Resumed: true`: the first
success for a session after it resumed.
\"\"\"

from __future__ import annotations

import sys
from typing import TYPE_CHECKING, Any, Literal, TypeAlias, cast
from urllib.parse import quote

if sys.version_info >= (3, 11):
    from typing import Required, TypedDict
else:  # pragma: no cover
    from typing_extensions import Required, TypedDict

if TYPE_CHECKING:
    import httpx

    from ._http import Transport

__all__ = [
{all}
]

BASE = "{base}"


def _seg(value: str) -> str:
    \"\"\"A path parameter, percent-encoded as one segment.\"\"\"
    return quote(value, safe="")
"""

API_CLASS = '''\
class Api:
    """The agent API's operations (`{base}`), as the agent file's principal."""

    last_resumed: bool
    """Whether the last answer carried `Salsa-Resumed: true`."""

    def __init__(self, transport: Transport) -> None:
        self._transport = transport
        self.last_resumed = False

    def __repr__(self) -> str:
        return f"Api({{self._transport!r}})"

    def _send(
        self,
        method: str,
        path: str,
        body: Any,
        query: dict[str, Any] | None,
        headers: dict[str, str | None] | None,
    ) -> httpx.Response:
        self.last_resumed = False
        sent = {{k: v for k, v in (query or {{}}).items() if v is not None}}
        given = {{k: v for k, v in (headers or {{}}).items() if v is not None}}
        response = self._transport.rest(method, BASE + path, body, sent or None, given or None)
        self.last_resumed = response.headers.get("salsa-resumed") == "true"
        return response

    def _call(
        self,
        method: str,
        path: str,
        body: Any,
        query: dict[str, Any] | None = None,
        headers: dict[str, str | None] | None = None,
    ) -> Any:
        response = self._send(method, path, body, query, headers)
        if response.status_code == 204 or not response.content:
            return None
        return response.json()

    def _data(self, method: str, path: str, data: bytes, media: str) -> Any:
        """A body of bytes (a clip to transcribe) of the type `media`: the JSON answer."""
        self.last_resumed = False
        response = self._transport.rest_bytes(method, BASE + path, data, media)
        self.last_resumed = response.headers.get("salsa-resumed") == "true"
        return response.json()

    def _raw(
        self, method: str, path: str, media: str, query: dict[str, Any] | None = None
    ) -> bytes:
        """A binary answer: the 2xx body's bytes as they came."""
        accept: dict[str, str | None] = {{"Accept": f"{{media}}, application/problem+json"}}
        return self._send(method, path, None, query, accept).content
'''


def emit_python(model: Model, sha: str) -> str:
    names = [r.name for r in model.records] + ["Api"]
    all_list = "\n".join(f"    {json.dumps(n)}," for n in names)
    parts = [HEADER.format(sha=sha, base=model.base, all=all_list)]
    for r in model.records:
        parts.append("\n".join(emit_record(r)) + "\n")
    lines = API_CLASS.format(base=model.base).rstrip("\n").split("\n")
    for o in model.operations:
        # The SDK is a service principal's: a browser's operations aren't its.
        if "dpop" not in o.security:
            continue
        lines.append("")
        lines += emit_operation(o)
    parts.append("\n".join(lines) + "\n")
    return "\n\n".join(parts)


# -- The TypeScript emitter ---------------------------------------------------------------------

TS_HEADER = (
    "// Generated by sdk/python/gen.py from api/openapi.json. Don't edit it: run just sdk-gen.\n"
)
TS_PRIMS = {
    "str": "string",
    "int": "number",
    "float": "number",
    "bool": "boolean",
    "any": "unknown",
}


def ts_name(name: str) -> str:
    """A property name, quoted when it isn't an identifier."""
    if name.isidentifier() and name.isascii():
        return name
    return json.dumps(name)


def camel(op_id: str) -> str:
    head, *rest = op_id.split("_")
    return head + "".join(w[:1].upper() + w[1:] for w in rest)


def pascal(op_id: str) -> str:
    return "".join(w[:1].upper() + w[1:] for w in op_id.split("_"))


def jsdoc(text: str, indent: str) -> list[str]:
    text = " ".join(text.split()).replace("*/", "*\\/")
    if not text:
        return []
    width = 100 - len(indent) - 3
    if len(text) + 7 <= width + 3:
        return [f"{indent}/** {text} */"]
    lines = wrap(text, width)
    return [f"{indent}/**"] + [f"{indent} * {x}" for x in lines] + [f"{indent} */"]


def ts_members(fields: list[Field], indent: str, docs: bool) -> list[str]:
    out: list[str] = []
    for f in fields:
        if docs:
            out += jsdoc(f.description, indent)
        opt = "" if f.required else "?"
        out.append(
            ts_member(f"{indent}readonly {ts_name(f.name)}{opt}:", ts_type(f.type, indent), indent)
        )
    return out


def ts_member(head: str, t: str, indent: str) -> str:
    """`HEAD T;`, with a long one-line union broken into one member a line."""
    line = f"{head} {t};"
    if len(line) <= 100 or "\n" in t or " | " not in t:
        return line
    members = t.split(" | ")
    return head + "".join(f"\n{indent}  | {m}" for m in members) + ";"


def ts_object(fields: list[Field], indent: str) -> str:
    if not fields:
        return "Readonly<Record<string, unknown>>"
    inner = ts_members(fields, indent + "  ", False)
    return "{\n" + "\n".join(inner) + "\n" + indent + "}"


def ts_type(t: Type, indent: str = "") -> str:
    kind = t[0]
    if kind == "prim":
        return TS_PRIMS[t[1]]
    if kind == "object":
        return ts_object(t[1], indent)
    if kind == "ref":
        return str(t[1])
    if kind == "list":
        return f"ReadonlyArray<{ts_type(t[1], indent)}>"
    if kind == "literal":
        return " | ".join(json.dumps(v) for v in t[1])
    if kind == "union":
        return " | ".join(ts_type(x, indent) for x in t[1])
    if kind == "optional":
        return f"{ts_type(t[1], indent)} | null"
    raise SystemExit(f"gen.py: unknown type {t!r}")


def emit_ts_record(r: Record) -> list[str]:
    out = jsdoc(r.description, "")
    if r.variants is not None:
        out.append(f"export type {r.name} =")
        for i, variant in enumerate(r.variants):
            end = ";" if i == len(r.variants) - 1 else ""
            out.append(f"  | {ts_object(variant, '  ')}{end}")
    elif r.alias is not None:
        out.append(f"export type {r.name} = {ts_type(r.alias)};")
    elif not r.fields:
        out.append(f"export type {r.name} = Readonly<Record<string, unknown>>;")
    else:
        out.append(f"export interface {r.name} {{")
        out += ts_members(r.fields, "  ", True)
        out.append("}")
    return out


TS_TRANSPORT = """\
/** One call as `Api` makes it; a `Transport` sends it. */
export interface ApiRequest {
  /** The operation's id. */
  readonly operation: keyof typeof OPERATIONS;
  readonly method: string;
  /** The path under the API's base, its parameters filled in and percent-encoded. */
  readonly path: string;
  /** The query parameters; those left out (undefined) aren't sent. */
  readonly query?: Readonly<Record<string, string | number | boolean | undefined>>;
  /** The JSON body, if the operation takes one. */
  readonly body?: unknown;
  /** Header parameters by their HTTP names (an edit's `If-Match`); those undefined aren't sent. */
  readonly headers?: Readonly<Record<string, string | undefined>>;
  /**
   * A binary operation's media type (`application/x-asciicast`), or its types joined by
   * `, `: the transport accepts them and answers the 2xx `Response` itself, its body unread.
   */
  readonly raw?: string;
  /** A body of bytes, sent as it is with its media type. */
  readonly data?: { readonly body: Blob; readonly type: string };
  readonly signal?: AbortSignal | undefined;
  /** How much of `data` has gone, as it goes: the transport says when it can. */
  readonly progress?: ((sent: number, total: number) => void) | undefined;
}

/**
 * Sends a call and answers its 2xx body (undefined for 204; the `Response` itself for a `raw`
 * call), or rejects.
 */
export interface Transport {
  call(request: ApiRequest): Promise<unknown>;
}

/** Per call. */
export interface CallOptions {
  readonly signal?: AbortSignal | undefined;
  /** A call that sends bytes: how much has gone, as it goes (`createApi`'s own transport). */
  readonly progress?: ((sent: number, total: number) => void) | undefined;
}
"""


def camel_header(name: str) -> str:
    """A header parameter's TypeScript name: `If-None-Match` is `ifNoneMatch`."""
    return camel(py_header(name))


def standalone(doc: dict[str, Any], name: str) -> dict[str, Any]:
    """The component schema `name` as a standalone JSON Schema 2020-12:
    `$schema`, `$id`, its own members, and `$defs` with every component it references,
    transitively, each `#/components/schemas/X` rewritten to `#/$defs/X`."""
    schemas = doc.get("components", {}).get("schemas", {})
    prefix = "#/components/schemas/"

    def refs(node: Any, found: set[str]) -> set[str]:
        if isinstance(node, dict):
            target = node.get("$ref")
            if isinstance(target, str) and target.startswith(prefix):
                key = target[len(prefix) :]
                if key not in found:
                    found.add(key)
                    refs(schemas[key], found)
            for value in node.values():
                refs(value, found)
        elif isinstance(node, list):
            for value in node:
                refs(value, found)
        return found

    def rewrite(node: Any) -> Any:
        if isinstance(node, dict):
            return {
                k: (
                    "#/$defs/" + v[len(prefix) :]
                    if k == "$ref" and isinstance(v, str) and v.startswith(prefix)
                    else rewrite(v)
                )
                for k, v in node.items()
            }
        if isinstance(node, list):
            return [rewrite(v) for v in node]
        return node

    out: dict[str, Any] = {
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": f"urn:salsa:api:{name}",
    }
    out.update(rewrite(schemas[name]))
    used = refs(schemas[name], set())
    if used:
        out["$defs"] = {k: rewrite(schemas[k]) for k in sorted(used)}
    return out


def emit_ts_operation(o: Operation) -> list[str]:
    args = [f"{p}: string" for p in o.params]
    if o.query:
        required = any(q.required for q in o.query)
        args.append(f"query: {pascal(o.id)}Query" + ("" if required else " = {}"))
    if o.body is not None:
        args.append(f"body: {o.body}")
    if o.data is not None:
        args.append("data: Blob")
    if o.headers:
        members = "; ".join(
            f"readonly {camel_header(h.name)}{'' if h.required else '?'}: {ts_type(h.type)}"
            for h in o.headers
        )
        required = any(h.required for h in o.headers)
        args.append(f"headers: {{ {members} }}" + ("" if required else " = {}"))
    args.append("options?: CallOptions")
    ret = "Response" if o.raw else "void" if o.returns is None else ts_type(o.returns, "  ")
    out = jsdoc(o.summary, "  ")
    sig = f"  {camel(o.id)}({', '.join(args)}): Promise<{ret}> {{"
    if len(sig) > 100:
        sig = (
            f"  {camel(o.id)}(\n" + "".join(f"    {a},\n" for a in args) + f"  ): Promise<{ret}> {{"
        )
    out.append(sig)
    path = o.path
    for p in o.params:
        path = path.replace("{" + p + "}", "${encodeURIComponent(" + p + ")}")
    path_expr = f"`{path}`" if o.params else json.dumps(path)
    parts = [
        f"operation: {json.dumps(o.id)}",
        f"method: {json.dumps(o.method)}",
        f"path: {path_expr}",
    ]
    if o.query:
        parts.append("query")
    if o.body is not None:
        parts.append("body")
    if o.headers:
        given = ", ".join(
            f"{json.dumps(h.name)}: headers.{camel_header(h.name)}" for h in o.headers
        )
        parts.append(f"headers: {{ {given} }}")
    if o.raw:
        parts.append(f"raw: {json.dumps(o.raw)}")
    if o.data is not None:
        given = json.dumps(o.data[0])
        if len(o.data) > 1:
            given = f"data.type || {given}"
        parts.append(f"data: {{ body: data, type: {given} }}")
    parts.append("signal: options?.signal")
    if o.data is not None:
        parts.append("progress: options?.progress")
    out.append("    return this.#transport.call({")
    out += [f"      {x}," for x in parts]
    out.append(f"    }}) as Promise<{ret}>;")
    out.append("  }")
    return out


def emit_typescript(model: Model, doc: dict[str, Any]) -> str:
    parts = [TS_HEADER.rstrip("\n")]
    for r in model.records:
        parts.append("\n".join(emit_ts_record(r)))
    bodies: list[str] = []
    for o in model.operations:
        if o.body is not None and o.body not in bodies:
            bodies.append(o.body)
    for name in bodies:
        about = f"{name} as a standalone JSON Schema 2020-12: a request body's rules, for forms."
        parts.append(
            f"/** {about} */\n"
            f"export const {name}Schema = {json.dumps(standalone(doc, name))} as const;"
        )
    ops = ["export const OPERATIONS = {"]
    for o in model.operations:
        sec = ", ".join(json.dumps(x) for x in o.security)
        ops.append(
            f"  {o.id}: {{ method: {json.dumps(o.method)}, path: {json.dumps(o.path)}, "
            f"security: [{sec}] }},"
        )
    ops.append("} as const;")
    parts.append(
        "/** Every operation of the document, by its id: its method, path and security. */\n"
        + "\n".join(ops)
    )
    parts.append(TS_TRANSPORT.rstrip("\n"))
    for o in model.operations:
        if not o.query:
            continue
        q = [f"/** {o.id}'s query parameters. */", f"export type {pascal(o.id)}Query = {{"]
        q += ts_members(o.query, "  ", True)
        q.append("};")
        parts.append("\n".join(q))
    api = [
        f"/** The API's operations (`{model.base}`), a method each, in the document's order. */",
        "export class Api {",
        "  readonly #transport: Transport;",
        "",
        "  constructor(transport: Transport) {",
        "    this.#transport = transport;",
        "  }",
    ]
    for o in model.operations:
        api.append("")
        api += emit_ts_operation(o)
    api.append("}")
    parts.append("\n".join(api))
    return "\n\n".join(parts) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--check", action="store_true", help="write nothing; exit 1 if it differs")
    ap.add_argument("--lang", choices=("python", "typescript"), default="python")
    ap.add_argument("document", type=Path)
    ap.add_argument("output", type=Path)
    a = ap.parse_args()
    raw = a.document.read_bytes()
    doc = json.loads(raw)
    model = read_model(doc)
    if a.lang == "typescript":
        text = emit_typescript(model, doc)
    else:
        text = emit_python(model, hashlib.sha256(raw).hexdigest())
    if a.check:
        try:
            current = a.output.read_text()
        except OSError:
            current = None
        if current != text:
            print(f"gen.py: {a.output} isn't what {a.document} generates; run just sdk-gen")
            return 1
        return 0
    a.output.write_text(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
