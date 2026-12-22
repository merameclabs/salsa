#!/usr/bin/env python3
"""The stability check: what a host depends on, held to the last release by its version.

    python3 -I checks/embed/stability.py [--root DIR]            compare the tree with the last release
    python3 -I checks/embed/stability.py record [--root DIR]     a release was made: it is the last one now
    python3 -I checks/embed/stability.py api-version [--root DIR]   @salsa/api takes the API's version (`just sdk-gen`)

What a host depends on is three files, in two surfaces, each with one version:

- **the packages**, @salsa/client and @salsa/elements, which share a version
  (web/packages/*/package.json): their API reports, web/packages/*/api/*.api.d.ts;
- **the API**, whose version is `info.version` of api/openapi.json: that document. @salsa/api,
  the TypeScript client a host's backend installs, is generated from it and has its version: the
  check fails when web/packages/api/package.json (or web/package.json's dependency on it,
  @salsa/sdk's in web/packages/sdk/package.json, or web/package-lock.json's three entries) says
  another, and `api-version` (which `just sdk-gen` runs) writes the API's in those six places.

The last release is api/released/: `release.json` (each surface's version and its files' digests)
and the three files as they were, gzipped (so that a search of the tree finds each name once, in
the file to edit; nobody edits these). `record` writes them, and only that.

**What is compared.** A package's surface is every name its entries export (`@salsa/client`,
`@salsa/elements`, `@salsa/elements/lists`), each member of an exported class or interface (its
bases' too), every declaration those name, and the elements' tags. The API's is every operation:
its parameters, what its request takes and what its answers give, schema by schema, and the ways to
authenticate. Comments and descriptions aren't compared. A difference is one of:

- **breaking:** something a host uses is gone or no longer fits. In a package: an export or a
  member removed, a class, a function or a constant exported as a type only, a declaration or a
  member's signature changed (this check can't tell a change that still fits from one that
  doesn't, so each counts), a required member added to an interface (a host may make that object;
  an event map `…EventMap` and the tag map are Salsa's to make). In the API: an operation, a
  parameter, a way to authenticate or a member removed (an operation that now asks for
  credentials, or for two schemes where either did); an operation's id changed; a request that
  must now carry more or is held to tighter limits; an answer that may now lack a member or have
  another type.
- **an addition:** a new export, member, operation, optional parameter or request member, a new
  member or value in an answer (a client ignores what it doesn't know: the guide says so).

**The rule** (docs/guides/embedding.md, "Versions and what stays stable"), for each surface, with
R the released version and V the tree's:

- V is never below R.
- While R is 0.y.z (before the first stable release): a breaking change needs V at 0.(y+1).0 or
  above; an addition needs V above R.
- From 1.0.0 on: a breaking change needs a new major version, and what it removes or changes must
  have been deprecated in R (`@deprecated` in the declarations, `deprecated: true` in the
  contract); an addition needs a new minor version (or major).

It prints every difference, and exits 1 with what the version would have to be when the rule
doesn't hold. Standard library only.
"""

from __future__ import annotations

import gzip
import hashlib
import json
import re
import sys
import zlib
from dataclasses import dataclass, field, replace
from pathlib import Path, PurePosixPath

REPO = Path(__file__).resolve().parents[2]
RELEASED = "api/released"
# Each package: its directory under web/packages, and its entries (the name a host imports, and
# the declaration file of the report it is).
PACKAGES = {
    "client": {"@salsa/client": "index.d.ts"},
    "elements": {"@salsa/elements": "index.d.ts", "@salsa/elements/lists": "lists.d.ts"},
}
REPORTS = {name: f"web/packages/{name}/api/{name}.api.d.ts" for name in PACKAGES}
CONTRACT = "api/openapi.json"
# Where @salsa/api's version is written, each the API's: a file, and a pattern that matches it once
# with the version as its second group.
API_PACKAGE = {
    "web/packages/api/package.json": [r'(\A\{\n  "name": "@salsa/api",\n  "version": ")([^"]*)(")'],
    "web/package.json": [r'(\n    "@salsa/api": ")([^"]*)(")'],
    # @salsa/sdk depends on @salsa/api at exactly its version (web/scripts/pack-packages.mjs).
    "web/packages/sdk/package.json": [r'(\n    "@salsa/api": ")([^"]*)(")'],
    "web/package-lock.json": [
        # The root's dependency, and @salsa/sdk's: each within its own entry (its lines indented 6+).
        r'(\n    "": \{\n(?:      .*\n)*?        "@salsa/api": ")([^"]*)(")',
        r'(\n    "packages/sdk": \{\n(?:      .*\n)*?        "@salsa/api": ")([^"]*)(")',
        r'(\n    "packages/api": \{\n      "name": "@salsa/api",\n      "version": ")([^"]*)(")',
    ],
}
DEPRECATED = "__deprecated__"
USAGE = "usage: python3 -I checks/embed/stability.py [record|api-version] [--root DIR]"


@dataclass(frozen=True)
class Finding:
    kind: str  # "breaking" or "addition"
    text: str
    # For a breaking finding: whether what it removes or changes was deprecated in the release
    # (None when nothing released is removed: a new requirement).
    deprecated: bool | None = None


# ---- Versions --------------------------------------------------------------------------------

VERSION = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")


def version(text: str, where: str) -> tuple[int, int, int]:
    m = VERSION.match(text) if isinstance(text, str) else None
    if m is None:
        raise Problem(f"{where}: {text!r} isn't a version MAJOR.MINOR.PATCH")
    return int(m.group(1)), int(m.group(2)), int(m.group(3))


def dotted(v: tuple[int, int, int]) -> str:
    return ".".join(str(n) for n in v)


class Problem(Exception):
    """What is wrong with the tree or the release's files, in words."""


def verdict(surface: str, released: tuple[int, int, int], current: tuple[int, int, int], found: list[Finding]) -> list[str]:
    """Why `surface` at `current` breaks the rule against `released`, given what differs: no line when it holds."""
    breaking = [f for f in found if f.kind == "breaking"]
    additions = [f for f in found if f.kind == "addition"]
    r, v = dotted(released), dotted(current)
    if current < released:
        return [f"{surface} is {v}, below the last release, {r}: a version never goes back"]
    out = []
    if released[0] == 0:
        if breaking and current[0] == 0 and current[1] == released[1]:
            out.append(f"{surface} {v} breaks hosts written for {r} ({len(breaking)} breaking, above): a breaking change before "
                       f"1.0.0 needs a new minor version, 0.{released[1] + 1}.0 (or keep what {r} has)")
        elif additions and current == released:
            out.append(f"{surface} {v} has more than the release {r} had ({len(additions)} added, above): what is added needs a "
                       f"new version, {released[0]}.{released[1]}.{released[2] + 1} or above")
        return out
    if breaking and current[0] == released[0]:
        out.append(f"{surface} {v} breaks hosts written for {r} ({len(breaking)} breaking, above): a breaking change needs a new "
                   f"major version, {released[0] + 1}.0.0 (or keep what {r} has, deprecated)")
    elif additions and current[:2] == released[:2]:
        out.append(f"{surface} {v} has more than the release {r} had ({len(additions)} added, above): what is added needs a new "
                   f"minor version, {released[0]}.{released[1] + 1}.0")
    undeprecated = [f for f in breaking if f.deprecated is False]
    if undeprecated:
        out.append(f"{surface}: {len(undeprecated)} of these remove or change what {r} had without {r} having deprecated it "
                   f"(marked 'not deprecated', above): a release of {released[0]}.x deprecates it first, and {released[0] + 1}.0.0 may then take it away")
    return out


# ---- The packages' API reports ---------------------------------------------------------------


def strip_comments(text: str) -> str:
    """`text` without its comments; a comment with `@deprecated` leaves the word DEPRECATED, which
    the declaration or member after it then starts with."""
    out: list[str] = []
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        if c in "'\"`":
            j = i + 1
            while j < n and text[j] != c:
                j += 2 if text[j] == "\\" else 1
            out.append(text[i : j + 1])
            i = j + 1
        elif text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j
        elif text.startswith("/*", i):
            j = text.find("*/", i + 2)
            j = n if j < 0 else j + 2
            out.append(f" {DEPRECATED} " if re.search(r"@deprecated\b", text[i:j]) else " ")
            i = j
        else:
            out.append(c)
            i += 1
    return "".join(out)


def squeeze(text: str) -> str:
    return re.sub(r"\s+", " ", text).strip()


BLOCK = re.compile(r"^(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:abstract\s+)?(?:class|interface|namespace|module|global|enum)\b")


def split(text: str, blocks: bool) -> list[str]:
    """The statements of comment-free `text` (or, without `blocks`, a body's members): each ends at a
    `;` outside every bracket, or, for a class, an interface, a namespace or `declare global`, at the
    brace that closes it."""
    out: list[str] = []
    depth, start, i, n = 0, 0, 0, len(text)
    while i < n:
        c = text[i]
        if c in "'\"`":
            j = i + 1
            while j < n and text[j] != c:
                j += 2 if text[j] == "\\" else 1
            i = j
        elif c in "({[":
            depth += 1
        elif c in ")}]":
            depth -= 1
            if blocks and depth == 0 and c == "}" and BLOCK.match(text[start:i].replace(DEPRECATED, " ").lstrip()):
                out.append(text[start : i + 1])
                start = i + 1
        elif c == ";" and depth == 0:
            out.append(text[start:i])
            start = i + 1
        i += 1
    out.append(text[start:])
    return [s for s in (squeeze(s) for s in out) if s]


def deprecation(text: str) -> tuple[bool, str]:
    """Whether a statement or a member is deprecated (the mark leads it), and it without that mark.
    The marks inside it, its own members', stay."""
    text, deprecated = squeeze(text), False
    while text.startswith(DEPRECATED):
        text, deprecated = text[len(DEPRECATED) :].lstrip(), True
    return deprecated, text


def unmarked(text: str) -> str:
    return squeeze(text.replace(DEPRECATED, " "))


@dataclass
class Decl:
    kind: str  # class, interface, type, function, const, let, var, enum, namespace
    name: str
    text: str  # the statement, squeezed, without `export` and `declare`
    file: str
    deprecated: bool
    # Reached through `export { type X }`, `export type { X }` or an `import type`: a host can name
    # it as a type and no longer use it (`new`, `instanceof`, a call).
    type_only: bool = False


@dataclass
class Module:
    decls: dict[str, list[Decl]] = field(default_factory=dict)
    exported: dict[str, tuple[str, ...]] = field(default_factory=dict)  # name -> ("local", name) | ("from", spec, name) | ("all", spec)
    stars: list[str] = field(default_factory=list)
    imports: dict[str, tuple[str, str]] = field(default_factory=dict)  # local name -> (spec, its name there)
    # What is exported or imported as a type only: ("export", name), ("import", local name), ("star", spec).
    type_only: set[tuple[str, str]] = field(default_factory=set)
    globals: list[Decl] = field(default_factory=list)


DECL = re.compile(
    r"^(?P<export>export\s+)?(?P<default>default\s+)?(?:declare\s+)?(?:abstract\s+)?"
    r"(?P<kind>class|interface|type|function|const|let|var|enum|namespace)\s+(?P<name>[A-Za-z_$][\w$]*)"
)
LIST = re.compile(r"^(?P<what>import|export)\s+(?P<typed>type\s+)?(?:(?P<default>[A-Za-z_$][\w$]*)\s*,?\s*)?(?:\{(?P<names>[^}]*)\})?\s*(?:from\s*['\"](?P<spec>[^'\"]+)['\"])?$")
STAR = re.compile(r"^(?P<what>import|export)\s+(?P<typed>type\s+)?\*\s*(?:as\s+(?P<as>[A-Za-z_$][\w$]*)\s*)?from\s*['\"](?P<spec>[^'\"]+)['\"]$")
SIDE = re.compile(r"^import\s*['\"][^'\"]+['\"]$")


def names(listed: str, typed: bool) -> list[tuple[str, str, bool]]:
    """`a, type b as c` as [(a, a, False), (b, c, True)]: each name there, here, and whether it is
    a type only (each is when the statement is: `typed`)."""
    out = []
    for part in listed.split(","):
        words, as_type = part.split(), typed
        if words and words[0] == "type" and len(words) > 1:
            words, as_type = words[1:], True
        if not words:
            continue
        out.append((words[0], words[2] if len(words) == 3 and words[1] == "as" else words[0], as_type))
    return out


def as_types(decls: list[Decl]) -> list[Decl]:
    return [replace(d, type_only=True) for d in decls]


def module(text: str, file: str) -> Module:
    m = Module()
    for raw in split(strip_comments(text), blocks=True):
        deprecated, s = deprecation(raw)
        if SIDE.match(s) or s == "export {}":
            continue
        if re.match(r"^declare\s+global\s*\{", s):
            inner = module(s[s.index("{") + 1 : s.rindex("}")], file)
            m.globals += [d for ds in inner.decls.values() for d in ds]
            continue
        star = STAR.match(s)
        if star:
            if star["what"] == "export" and star["as"] is None:
                m.stars.append(star["spec"])
                if star["typed"]:
                    m.type_only.add(("star", star["spec"]))
            elif star["what"] == "export":
                m.exported[star["as"]] = ("all", star["spec"])
            else:
                m.imports[star["as"]] = (star["spec"], "*")
            continue
        found = DECL.match(s)
        if found:
            body = squeeze(re.sub(r"^(?:export\s+)?(?:default\s+)?(?:declare\s+)?", "", s))
            m.decls.setdefault(found["name"], []).append(Decl(found["kind"], found["name"], body, file, deprecated))
            if found["export"]:
                m.exported["default" if found["default"] else found["name"]] = ("local", found["name"])
            continue
        listed = LIST.match(s)
        if listed and (listed["names"] is not None or listed["default"] is not None):
            what, typed = listed["what"], listed["typed"] is not None
            pairs = names(listed["names"] or "", typed)
            if what == "import" and listed["default"]:
                pairs.append(("default", listed["default"], typed))
            for there, here, as_type in pairs:
                if what == "import":
                    m.imports[here] = (listed["spec"], there)
                else:
                    m.exported[here] = ("from", listed["spec"], there) if listed["spec"] else ("local", there)
                if as_type:
                    m.type_only.add((what, here))
            continue
        found = re.match(r"^export\s+default\s+([A-Za-z_$][\w$]*)$", s)
        if found:
            m.exported["default"] = ("local", found[1])
            continue
        raise Problem(f"{file}: a statement this check can't read: {s[:120]}")
    return m


class Report:
    """An API report: its declaration files, and what each name in them is."""

    def __init__(self, text: str, where: str):
        self.where = where
        self.modules: dict[str, Module] = {}
        parts = re.split(r"^// src/(\S+\.d\.ts)\n", text, flags=re.M)
        m = re.match(r"// The public API of (\S+) (\S+):", parts[0])
        if m is None:
            raise Problem(f"{where}: its first line isn't an API report's")
        self.package, self.version = m[1], m[2]
        for file, body in zip(parts[1::2], parts[2::2]):
            self.modules[file] = module(body, file)

    def target(self, file: str, spec: str) -> str | None:
        """The report's file that `spec`, in `file`, names: None for another package's."""
        if not spec.startswith("."):
            return None
        path = PurePosixPath(file).parent / spec
        parts: list[str] = []
        for part in path.parts:
            if part == "..":
                parts.pop()
            elif part != ".":
                parts.append(part)
        return re.sub(r"\.(?:d\.)?(?:ts|js|mts|mjs)$", "", "/".join(parts)) + ".d.ts"

    def exports(self, file: str, seen: set[str] | None = None) -> set[str]:
        seen = seen if seen is not None else set()
        if file in seen or file not in self.modules:
            return set()
        seen.add(file)
        m = self.modules[file]
        out = set(m.exported)
        for spec in m.stars:
            target = self.target(file, spec)
            if target is not None:
                out |= self.exports(target, seen) - {"default"}
        return out

    def exported(self, file: str, name: str, seen: set[tuple[str, str]] | None = None) -> list[Decl]:
        """What `file` exports as `name`: its declarations ([] when there is none)."""
        seen = seen if seen is not None else set()
        if (file, name) in seen or file not in self.modules:
            return []
        seen.add((file, name))
        m = self.modules[file]
        how = m.exported.get(name)
        if how is not None:
            if how[0] == "all":
                return [Decl("namespace", name, f"namespace {name} = * from {how[1]!r}", file, False)]
            found = self.named(file, how[1], seen) if how[0] == "local" else self.through(file, how[1], how[2], seen)
            return as_types(found) if ("export", name) in m.type_only else found
        for spec in m.stars:
            found = self.through(file, spec, name, seen)
            if found:
                return as_types(found) if ("star", spec) in m.type_only else found
        return []

    def through(self, file: str, spec: str, name: str, seen: set[tuple[str, str]]) -> list[Decl]:
        target = self.target(file, spec)
        if target is None:  # another package's: it is that package's to keep
            return [Decl("external", name, f"{name} of {spec}", file, False)]
        return self.exported(target, name, seen)

    def named(self, file: str, name: str, seen: set[tuple[str, str]] | None = None) -> list[Decl]:
        """What `name` is in `file`'s own scope: declared there, or imported."""
        m = self.modules.get(file)
        if m is None:
            return []
        if name in m.decls:
            return m.decls[name]
        if name in m.imports:
            spec, there = m.imports[name]
            if there == "*":
                return []
            found = self.through(file, spec, there, seen if seen is not None else set())
            return as_types(found) if ("import", name) in m.type_only else found
        return []


@dataclass
class Item:
    text: str
    deprecated: bool = False
    owner: str | None = None  # a member's class or interface
    owner_kind: str | None = None
    optional: bool = False


MODIFIERS = re.compile(r"^(?:public|protected|static|readonly|abstract|declare|override|accessor)\s+")


def head_and_body(text: str) -> tuple[str, str]:
    """A class's or interface's head and body: around its first brace outside `<…>` and `(…)`."""
    depth = 0
    for i, c in enumerate(text):
        if c in "<(":
            depth += 1
        elif c in ">)" and not (c == ">" and text[i - 1] == "="):
            depth -= 1
        elif c == "{" and depth <= 0:
            return unmarked(text[:i]), text[i + 1 : text.rindex("}")]
    return unmarked(text), ""


def bases(head: str) -> list[str]:
    """The names a head extends or implements, without their type arguments."""
    found = re.search(r"\b(?:extends|implements)\b(.*)$", head)
    if found is None:
        return []
    rest, out, depth, word = found[1], [], 0, ""
    for c in rest + ",":
        if c in "<(":
            depth += 1
        elif c in ">)":
            depth -= 1
        elif depth == 0 and (c == "," or c.isspace()):
            if word and word not in ("extends", "implements"):
                out.append(word)
            word = ""
            continue
        if depth == 0 and c not in ">)":
            word += c
    return [w for w in out if re.match(r"^[A-Za-z_$][\w$.]*$", w)]


def members(body: str) -> dict[str, tuple[str, bool, bool]]:
    """A body's public members: key -> (its declarations, optional, deprecated). An accessor's
    getter and setter, and a method's overloads, are one member."""
    out: dict[str, list[tuple[str, bool, bool]]] = {}
    for raw in split(body, blocks=False):
        deprecated, text = deprecation(raw)
        text = unmarked(text)
        rest, static = text, False
        while True:
            found = MODIFIERS.match(rest)
            if found is None:
                break
            static = static or found[0].startswith("static")
            rest = rest[found.end() :]
        if rest.startswith("private ") or rest.startswith("#"):
            continue
        optional = False
        if re.match(r"^constructor\s*\(", rest):
            key = "constructor"
        elif found := re.match(r"^(?:get|set)\s+([\w$]+|'[^']*'|\"[^\"]*\")\s*\(", rest):
            key = found[1].strip("'\"")
        elif rest.startswith("["):
            key = squeeze(rest[: rest.index("]") + 1])
        elif re.match(r"^new\s*[(<]", rest):
            key = "(new)"
        elif rest[0] in "(<":
            key = "(call)"
        elif found := re.match(r"^([\w$]+|'[^']*'|\"[^\"]*\")\s*(\?)?", rest):
            key, optional = found[1].strip("'\""), found[2] is not None
        else:
            raise Problem(f"a member this check can't read: {text[:120]}")
        out.setdefault(("static " if static else "") + key, []).append((text, optional, deprecated))
    return {key: ("; ".join(t for t, _, _ in parts), all(o for _, o, _ in parts), any(d for _, _, d in parts)) for key, parts in out.items()}


def shape(report: Report, decls: list[Decl], seen: set[tuple[str, str]]) -> tuple[str, dict[str, tuple[str, bool, bool]]]:
    """A class's or interface's head, and its members with those of the bases the report declares."""
    heads, own, inherited = [], {}, {}
    for decl in decls:
        head, body = head_and_body(decl.text)
        heads.append(head)
        own.update(members(body))
        for base in bases(head):
            found = [d for d in report.named(decl.file, base) if d.kind in ("class", "interface")]
            if found and (found[0].file, found[0].name) not in seen:
                for key, value in shape(report, found, seen | {(found[0].file, found[0].name)})[1].items():
                    if key != "constructor":
                        inherited.setdefault(key, value)
    return "; ".join(heads), {**inherited, **own}


IDENT = re.compile(r"[A-Za-z_$][\w$]*")
# The kinds a host uses as more than a type ("external": another package's, which may be one).
VALUES = ("class", "function", "const", "let", "var", "enum", "namespace", "external")


def surface(report: Report, entries: dict[str, str], whole: bool = True) -> dict[str, Item]:
    """What a host depends on in a package: each thing by a name that says where it is, and its text.
    Without `whole`, an entry the report doesn't have is left out (a release from before that entry),
    and every export of it is then an addition."""
    items: dict[str, Item] = {}
    reached: list[list[Decl]] = []
    seen: set[tuple[str, str]] = set()

    def add(label: str, name: str, decls: list[Decl], exported: bool = False) -> None:
        kind = decls[0].kind
        deprecated = any(d.deprecated for d in decls)
        # An entry's export that is a type only (what an export merely names is never more).
        only = "as a type only: " if exported and kind in VALUES and any(d.type_only for d in decls) else ""
        if kind in ("class", "interface"):
            head, parts = shape(report, decls, {(decls[0].file, decls[0].name)})
            items[f"{label}: {name}"] = Item(only + head, deprecated)
            for key, (text, optional, old) in parts.items():
                items[f"{label}: {name}.{key}"] = Item(text, deprecated or old, f"{label}: {name}", kind, optional)
        else:
            items[f"{label}: {name}"] = Item(only + "; ".join(unmarked(d.text) for d in decls), deprecated)
        if kind != "external" and (decls[0].file, decls[0].name) not in seen:
            seen.add((decls[0].file, decls[0].name))
            reached.append(decls)

    for label, file in entries.items():
        if file not in report.modules:
            if not whole:
                continue
            raise Problem(f"{report.where}: no src/{file}, the entry {label}")
        for name in sorted(report.exports(file)):
            decls = report.exported(file, name)
            if not decls:
                raise Problem(f"{report.where}: {label} exports {name}, which the report doesn't declare")
            add(label, name, decls, exported=True)
    package = next(iter(entries))
    # The elements' tags, and whatever else the package adds to the page's own types.
    for m in report.modules.values():
        for decl in m.globals:
            if decl.kind == "interface":
                owner = f"{package}, the page's {decl.name}"
                items[owner] = Item(f"interface {decl.name}")
                for key, (text, _, old) in members(head_and_body(decl.text)[1]).items():
                    items[f"{owner}: {key}"] = Item(text, old or decl.deprecated, owner, "global", True)
                reached.append([decl])
    # What those declarations name that no entry exports: a host's code is typed by it all the same.
    while reached:
        for decl in reached.pop():
            for word in sorted(set(IDENT.findall(decl.text))):
                found = report.named(decl.file, word)
                if found and found[0].kind != "external" and (found[0].file, found[0].name) not in seen:
                    add(f"{package}, named by its exports", found[0].name, found)
    return items


def compare_packages(old: dict[str, Item], new: dict[str, Item]) -> list[Finding]:
    found: list[Finding] = []
    for key, was in old.items():
        if was.owner is not None and was.owner not in new:
            continue  # its class or interface is gone: said once, for that
        now = new.get(key)
        how = "deprecated" if was.deprecated else "not deprecated"
        if now is None:
            found.append(Finding("breaking", f"{key} was removed ({how})", was.deprecated))
        elif now.text != was.text:
            found.append(Finding("breaking", f"{key} changed ({how}):\n      was  {was.text}\n      is   {now.text}", was.deprecated))
    for key, now in new.items():
        if key in old or (now.owner is not None and now.owner not in old):
            continue
        if now.owner_kind == "interface" and not now.optional and not (now.owner or "").endswith("EventMap"):
            found.append(Finding("breaking", f"{key} was added, a required member of an interface a host may make ({now.text})", None))
        else:
            found.append(Finding("addition", f"{key} was added"))
    return found


# ---- The API's contract ----------------------------------------------------------------------

METHODS = ("get", "put", "post", "delete", "patch", "head", "options")
WORDS = ("description", "summary", "title", "examples", "example", "default", "deprecated", "$comment", "externalDocs")
LOWER = ("minimum", "exclusiveMinimum", "minLength", "minItems", "minProperties")
UPPER = ("maximum", "exclusiveMaximum", "maxLength", "maxItems", "maxProperties")
CONDITIONS = ("if", "then", "else", "not", "allOf", "propertyNames", "patternProperties", "dependentRequired", "dependentSchemas", "contains", "prefixItems")


def bare(node):
    """A schema without its words: what it accepts, not what it says."""
    if isinstance(node, dict):
        return {k: bare(v) for k, v in sorted(node.items()) if k not in WORDS}
    if isinstance(node, list):
        return [bare(v) for v in node]
    return node


def dump(value) -> str:
    return json.dumps(value, sort_keys=True)


class Contract:
    def __init__(self, old: dict, new: dict):
        self.old, self.new = old, new
        self.found: list[Finding] = []
        self.done: set[tuple[str, str, str]] = set()  # (the schema's name in the release, in the tree, the direction)

    def breaking(self, text: str, deprecated: bool | None = False) -> None:
        how = "" if deprecated is None else " (deprecated)" if deprecated else " (not deprecated)"
        self.found.append(Finding("breaking", text + how, deprecated))

    def addition(self, text: str) -> None:
        self.found.append(Finding("addition", text))

    @staticmethod
    def follow(doc: dict, node: dict) -> tuple[dict, str | None]:
        """`node`, or what its `$ref` names (and that name)."""
        name = None
        hops = 0
        while isinstance(node, dict) and "$ref" in node:
            ref = node["$ref"]
            if not ref.startswith("#/"):
                raise Problem(f"a $ref this check can't follow: {ref}")
            name = ref.rsplit("/", 1)[1]
            target = doc
            for part in ref[2:].split("/"):
                target = target[part.replace("~1", "/").replace("~0", "~")]
            node = target
            hops += 1
            if hops > 50:
                raise Problem(f"a $ref that names itself: {ref}")
        return node, name

    @staticmethod
    def types(schema: dict) -> set[str] | None:
        t = schema.get("type")
        if t is None:
            return None
        got = {t} if isinstance(t, str) else set(t)
        return got | {"integer"} if "number" in got else got

    @staticmethod
    def values(schema: dict) -> set[str] | None:
        if "const" in schema:
            return {dump(schema["const"])}
        if "enum" in schema:
            return {dump(v) for v in schema["enum"]}
        return None

    def schema(self, o: dict, n: dict, request: bool, where: str) -> None:
        """What differs between the schemas `o` and `n` for a client: of what it sends (`request`), or of what it reads."""
        o, oname = self.follow(self.old, o)
        n, nname = self.follow(self.new, n)
        if not isinstance(o, dict) or not isinstance(n, dict):
            if o != n:
                self.breaking(f"{where} changed")
            return
        if oname is not None and nname is not None:
            # Once a pair of names and a direction: a schema is in many operations, and may name
            # itself, under another name in the tree too.
            key = (oname, nname, "request" if request else "answer")
            if key in self.done:
                return
            self.done.add(key)
            where = f"{oname}{'' if oname == nname else f' (now {nname})'}, in {'a request' if request else 'an answer'}"
        old_dep = o.get("deprecated") is True

        ot, nt = self.types(o), self.types(n)
        if ot != nt:
            if ot is None or nt is None:
                self.breaking(f"{where}: its type was {sorted(ot) if ot else 'any'} and is {sorted(nt) if nt else 'any'}", old_dep)
            else:
                lost, gained = sorted(ot - nt), sorted(nt - ot)
                if request and lost:
                    self.breaking(f"{where} no longer takes {', '.join(lost)}", old_dep)
                elif not request and gained:
                    self.breaking(f"{where} may now be {', '.join(gained)}", old_dep)
                elif request and gained:
                    self.addition(f"{where} takes {', '.join(gained)} too")
        ov, nv = self.values(o), self.values(n)
        if ov != nv:
            if request:
                if nv is not None and (ov is None or ov - nv):
                    gone = "any value" if ov is None else ", ".join(sorted(ov - nv))
                    self.breaking(f"{where} no longer takes {gone}", old_dep)
                else:
                    self.addition(f"{where} takes {'any value' if nv is None else ', '.join(sorted(nv - (ov or set())))} too")
            elif nv is None or (ov is not None and nv - ov):
                self.addition(f"{where} may be {'any value' if nv is None or ov is None else ', '.join(sorted(nv - ov))} too")
        if o.get("format") != n.get("format"):
            self.breaking(f"{where}: its format was {o.get('format')} and is {n.get('format')}", old_dep)
        if request:
            for keys, tighter in ((LOWER, lambda b, a: b > a), (UPPER, lambda b, a: b < a)):
                for key in keys:
                    a, b = o.get(key), n.get(key)
                    if a == b:
                        continue
                    if b is not None and (a is None or tighter(b, a)):
                        self.breaking(f"{where}: {key} is {b}, and was {'unset' if a is None else a}", None)
                    else:
                        self.addition(f"{where}: {key} is {'unset' if b is None else b}, and was {a}")
            if o.get("pattern") != n.get("pattern"):
                self.breaking(f"{where}: its pattern changed, from {o.get('pattern')} to {n.get('pattern')}", None)
            if n.get("uniqueItems") is True and o.get("uniqueItems") is not True:
                self.breaking(f"{where}: its items must now be unique", None)

        op, np = o.get("properties", {}), n.get("properties", {})
        orq, nrq = set(o.get("required", [])), set(n.get("required", []))
        for name, sub in op.items():
            member_dep = old_dep or (isinstance(sub, dict) and self.follow(self.old, sub)[0].get("deprecated") is True)
            if name not in np:
                self.breaking(f"{where}: {name} was removed", member_dep)
                continue
            self.schema(sub, np[name], request, f"{where}.{name}")
            if request and name in nrq and name not in orq:
                self.breaking(f"{where}: {name} is now required", None)
            if not request and name in orq and name not in nrq:
                self.breaking(f"{where}: {name} may now be absent", member_dep)
        for name in np:
            if name in op:
                continue
            if request and name in nrq:
                self.breaking(f"{where}: {name}, a new member, is required", None)
            else:
                self.addition(f"{where}: {name} was added")
        oa, na = o.get("additionalProperties"), n.get("additionalProperties")
        if isinstance(oa, dict) and isinstance(na, dict):
            self.schema(oa, na, request, f"{where}.*")
        elif bare(oa) != bare(na):
            if request and na is False:
                self.breaking(f"{where} no longer takes members it doesn't name", None)
            elif request and isinstance(oa, dict) != isinstance(na, dict) and oa is not False:
                self.breaking(f"{where}: what its other members may be changed", None)
            else:
                self.addition(f"{where}: what its other members may be changed")
        oi, ni = o.get("items"), n.get("items")
        if isinstance(oi, dict) and isinstance(ni, dict):
            self.schema(oi, ni, request, f"{where}[]")
        elif bare(oi) != bare(ni):
            self.breaking(f"{where}: its items changed", old_dep)
        for word in ("oneOf", "anyOf"):
            self.alternatives(o.get(word), n.get(word), request, where, word, old_dep)
        for word in CONDITIONS:
            if bare(o.get(word)) != bare(n.get(word)) and dump(self.inlined(self.old, o.get(word))) != dump(self.inlined(self.new, n.get(word))):
                self.breaking(f"{where}: its {word} changed", old_dep)

    def inlined(self, doc: dict, node, depth: int = 0):
        """`node` with each `$ref` replaced by what it names, without words (to a depth: a schema may name itself)."""
        if isinstance(node, dict):
            if "$ref" in node and depth < 6:
                return self.inlined(doc, self.follow(doc, node)[0], depth + 1)
            return {k: self.inlined(doc, v, depth) for k, v in sorted(node.items()) if k not in WORDS}
        if isinstance(node, list):
            return [self.inlined(doc, v, depth) for v in node]
        return node

    def arm(self, doc: dict, node: dict) -> str:
        """A name for one alternative of a oneOf: its schema's, its title, or what tells it apart."""
        if "$ref" in node:
            return node["$ref"].rsplit("/", 1)[1]
        if isinstance(node.get("title"), str):
            return node["title"]
        for name, sub in sorted(node.get("properties", {}).items()):
            sub = self.follow(doc, sub)[0]
            if "const" in sub:
                return f"{name} {dump(sub['const'])}"
        if "const" in node:
            return dump(node["const"])
        if isinstance(node.get("type"), str):
            return node["type"]
        return dump(self.inlined(doc, node))

    def alternatives(self, o, n, request: bool, where: str, word: str, old_dep: bool) -> None:
        if o is None and n is None:
            return
        if not isinstance(o, list) or not isinstance(n, list):
            if dump(self.inlined(self.old, o)) != dump(self.inlined(self.new, n)):
                self.breaking(f"{where}: its {word} changed", old_dep)
            return
        olds = {self.arm(self.old, a): a for a in o}
        news = {self.arm(self.new, a): a for a in n}
        if len(olds) != len(o) or len(news) != len(n):  # two alternatives nothing tells apart: by place
            olds = {str(i): a for i, a in enumerate(o)}
            news = {str(i): a for i, a in enumerate(n)}
        for name, sub in olds.items():
            short = name if len(name) < 60 else name[:57] + "..."
            if name in news:
                self.schema(sub, news[name], request, f"{where} ({short})")
            elif request:
                self.breaking(f"{where}: the alternative {short} is no longer taken", old_dep)
        for name in news:
            if name not in olds:
                short = name if len(name) < 60 else name[:57] + "..."
                self.addition(f"{where}: the alternative {short} was added")

    def operations(self, doc: dict) -> dict[tuple[str, str], tuple[dict, list]]:
        out = {}
        for path, item in doc.get("paths", {}).items():
            item = self.follow(doc, item)[0]
            for method in METHODS:
                if method in item:
                    out[(method, path)] = (item[method], item.get("parameters", []))
        return out

    def parameters(self, doc: dict, op: dict, shared: list) -> dict[tuple[str, str], dict]:
        out = {}
        for p in [*shared, *op.get("parameters", [])]:
            p = self.follow(doc, p)[0]
            out[(p["in"], p["name"])] = p
        return out

    def security(self, doc: dict, op: dict) -> list[frozenset[str]]:
        """The ways to call `op`: each the schemes one call carries together, none of them for a
        call with no credentials (which is also what no way at all says)."""
        return [frozenset(way) for way in op.get("security", doc.get("security", []))] or [frozenset()]

    @staticmethod
    def way(schemes: frozenset[str]) -> str:
        if not schemes:
            return "a call with no credentials"
        return " and ".join(sorted(schemes)) + (" together" if len(schemes) > 1 else "")

    def compare(self) -> list[Finding]:
        olds, news = self.operations(self.old), self.operations(self.new)
        for (method, path), (op, shared) in olds.items():
            oid = op.get("operationId", f"{method.upper()} {path}")
            what = f"{oid} ({method.upper()} {path})"
            dep = op.get("deprecated") is True
            if (method, path) not in news:
                self.breaking(f"the operation {what} was removed", dep)
                continue
            now, now_shared = news[(method, path)]
            if now.get("operationId") != op.get("operationId"):
                self.breaking(f"the operation {what} is now called {now.get('operationId')}: the generated clients' method changes", dep)
            # The ways to authenticate.
            # A call made one of the release's ways still passes when a way of the tree's asks for
            # no more than it carries: so an operation that now wants credentials, or two schemes
            # where either did, breaks.
            was_ways, now_ways = self.security(self.old, op), self.security(self.new, now)
            for way in was_ways:
                if not any(now_way <= way for now_way in now_ways):
                    self.breaking(f"{oid} no longer takes {self.way(way)}", dep)
            for way in now_ways:
                if not any(was_way <= way for was_way in was_ways):
                    self.addition(f"{oid} takes {self.way(way)} too")
            # Its parameters.
            op_params, now_params = self.parameters(self.old, op, shared), self.parameters(self.new, now, now_shared)
            for (place, name), p in op_params.items():
                q = now_params.get((place, name))
                if q is None:
                    self.breaking(f"{oid}: the {place} parameter {name} was removed", dep or p.get("deprecated") is True)
                    continue
                if q.get("required") is True and p.get("required") is not True:
                    self.breaking(f"{oid}: the {place} parameter {name} is now required", None)
                self.schema(p.get("schema", {}), q.get("schema", {}), True, f"{oid}: the {place} parameter {name}")
            for (place, name), q in now_params.items():
                if (place, name) in op_params:
                    continue
                if q.get("required") is True:
                    self.breaking(f"{oid}: {name}, a new {place} parameter, is required", None)
                else:
                    self.addition(f"{oid}: the {place} parameter {name} was added")
            # What it takes.
            ob, nb = self.follow(self.old, op.get("requestBody", {}))[0], self.follow(self.new, now.get("requestBody", {}))[0]
            if nb.get("required") is True and ob.get("required") is not True:
                self.breaking(f"{oid} now requires a body", None)
            for kind, media in ob.get("content", {}).items():
                if kind not in nb.get("content", {}):
                    self.breaking(f"{oid} no longer takes a {kind} body", dep)
                else:
                    self.schema(media.get("schema", {}), nb["content"][kind].get("schema", {}), True, f"{oid}: its body")
            for kind in nb.get("content", {}):
                if kind not in ob.get("content", {}) and ob.get("content"):
                    self.addition(f"{oid} takes a {kind} body too")
            # What it answers.
            orr, nrr = op.get("responses", {}), now.get("responses", {})
            for status, answer in orr.items():
                if status not in nrr:
                    if status.startswith("2"):
                        self.breaking(f"{oid} no longer answers {status}", dep)
                    continue
                answer, new_answer = self.follow(self.old, answer)[0], self.follow(self.new, nrr[status])[0]
                for kind, media in answer.get("content", {}).items():
                    if kind not in new_answer.get("content", {}):
                        if status.startswith("2"):
                            self.breaking(f"{oid}: its {status} is no longer {kind}", dep)
                    else:
                        self.schema(media.get("schema", {}), new_answer["content"][kind].get("schema", {}), False, f"{oid}: its {status}")
                for name in answer.get("headers", {}):
                    if name not in new_answer.get("headers", {}) and status.startswith("2"):
                        self.breaking(f"{oid}: its {status} no longer has the header {name}", dep)
            for status in nrr:
                if status not in orr:
                    self.addition(f"{oid} may answer {status}")
        for (method, path), (op, _) in news.items():
            if (method, path) not in olds:
                self.addition(f"the operation {op.get('operationId', '')} ({method.upper()} {path}) was added")
        return self.found


def compare_contracts(old: dict, new: dict) -> list[Finding]:
    return Contract(old, new).compare()


# ---- The tree, and the last release ------------------------------------------------------------


def read(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except OSError as e:
        raise Problem(f"{path}: {e.strerror}") from e


def digest(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


@dataclass
class State:
    """One state of what a host depends on: the tree's, or a release's."""

    packages: tuple[int, int, int]
    reports: dict[str, str]  # package directory -> its API report
    api: tuple[int, int, int]
    contract: str


def api_package_versions(root: Path) -> list[tuple[str, str]]:
    """Each place @salsa/api's version is written (API_PACKAGE): where it is, and what it says."""
    found = []
    for rel, patterns in API_PACKAGE.items():
        text = read(root / rel)
        for pattern in patterns:
            matches = re.findall(pattern, text)
            if len(matches) != 1:
                raise Problem(f"{rel}: @salsa/api's version is found {len(matches)} times, not once, where {pattern!r} looks")
            found.append((rel, matches[0][1]))
    return found


def api_version(root: Path) -> list[str]:
    """Writes the API's version (info.version) as @salsa/api's in each place it is (API_PACKAGE);
    what it changed."""
    want = json.loads(read(root / CONTRACT)).get("info", {}).get("version")
    version(want, f"{CONTRACT}'s info.version")
    changed = list(dict.fromkeys(rel for rel, said in api_package_versions(root) if said != want))
    for rel in changed:
        path = root / rel
        text = read(path)
        for pattern in API_PACKAGE[rel]:
            text = re.sub(pattern, lambda m: m.group(1) + want + m.group(3), text, count=1)
        path.write_text(text, encoding="utf-8")
    return [f"@salsa/api is {want} in {rel}" for rel in changed]


def tree(root: Path) -> State:
    versions = {}
    for name in PACKAGES:
        manifest = json.loads(read(root / "web/packages" / name / "package.json"))
        versions[name] = manifest.get("version")
    if len(set(versions.values())) != 1:
        raise Problem(f"the packages' versions differ ({versions}): @salsa/client and @salsa/elements share one")
    reports = {name: read(root / path) for name, path in REPORTS.items()}
    packages = version(versions["client"], "web/packages/client/package.json")
    for name, text in reports.items():
        said = Report(text, REPORTS[name]).version
        if said != dotted(packages):
            raise Problem(f"{REPORTS[name]} is the report of {said}, and the package is {dotted(packages)}: npm --prefix web run api")
    contract = read(root / CONTRACT)
    api = version(json.loads(contract).get("info", {}).get("version"), f"{CONTRACT}'s info.version")
    for rel, said in api_package_versions(root):
        if said != dotted(api):
            raise Problem(f"{rel} has @salsa/api {said}, and the API is {dotted(api)}: @salsa/api, generated from {CONTRACT}, "
                          "has the API's version (`just sdk-gen` writes it)")
    return State(packages, reports, api, contract)


def files(state: State) -> dict[str, dict[str, str]]:
    """A state's files, as api/released/ names them, by surface."""
    return {"packages": {f"{name}.api.d.ts": text for name, text in state.reports.items()}, "api": {"openapi.json": state.contract}}


def released(root: Path) -> State:
    base = root / RELEASED
    try:
        release = json.loads(read(base / "release.json"))
    except ValueError as e:
        raise Problem(f"{RELEASED}/release.json: {e}") from e
    texts: dict[str, str] = {}
    for surface_name in ("packages", "api"):
        for name, want in release[surface_name]["files"].items():
            try:
                text = gzip.decompress((base / f"{name}.gz").read_bytes()).decode("utf-8")
            except (OSError, EOFError, UnicodeDecodeError, zlib.error) as e:
                raise Problem(f"{RELEASED}/{name}.gz: {e}") from e
            if digest(text) != want:
                raise Problem(f"{RELEASED}/{name}.gz isn't the file release.json records: nobody edits a release (`stability.py record` writes it)")
            texts[name] = text
    state = State(
        version(release["packages"]["version"], f"{RELEASED}/release.json's packages"),
        {name: texts[f"{name}.api.d.ts"] for name in PACKAGES},
        version(release["api"]["version"], f"{RELEASED}/release.json's api"),
        texts["openapi.json"],
    )
    for name, text in state.reports.items():
        if Report(text, f"{RELEASED}/{name}.api.d.ts").version != dotted(state.packages):
            raise Problem(f"{RELEASED}/{name}.api.d.ts.gz isn't the report of {dotted(state.packages)}")
    if json.loads(state.contract)["info"]["version"] != dotted(state.api):
        raise Problem(f"{RELEASED}/openapi.json.gz isn't the contract of {dotted(state.api)}")
    return state


def differences(old: State, new: State) -> tuple[list[Finding], list[Finding]]:
    """What differs for a host between two states: in the packages, and in the API."""
    packages: list[Finding] = []
    for name, entries in PACKAGES.items():
        was = surface(Report(old.reports[name], f"the release's {name}.api.d.ts"), entries, whole=False)
        now = surface(Report(new.reports[name], REPORTS[name]), entries)
        packages += compare_packages(was, now)
    return packages, compare_contracts(json.loads(old.contract), json.loads(new.contract))


def check(root: Path) -> tuple[list[str], list[str]]:
    """What to print, and why the rule doesn't hold (no line when it does)."""
    old, new = released(root), tree(root)
    packages, api = differences(old, new)
    lines, problems = [], []
    for surface_name, was, now, found in (
        ("@salsa/client and @salsa/elements", old.packages, new.packages, packages),
        ("the API", old.api, new.api, api),
    ):
        lines.append(f"{surface_name}: {dotted(now)}; the last release is {dotted(was)}" + ("; nothing differs for a host" if not found else ""))
        for kind in ("breaking", "addition"):
            for f in found:
                if f.kind == kind:
                    lines.append(f"  {'breaking' if kind == 'breaking' else 'added'}: {f.text}")
        problems += verdict(surface_name, was, now, found)
    return lines, problems


def record(root: Path) -> list[str]:
    """Writes the tree's state as the last release; what it wrote."""
    new = tree(root)
    base = root / RELEASED
    if (base / "release.json").exists():
        _, problems = check(root)
        if problems:
            raise Problem("the tree doesn't hold the rule against the last release, so it isn't recorded as the next:\n  " + "\n  ".join(problems))
    base.mkdir(parents=True, exist_ok=True)
    release = {}
    for surface_name, texts in files(new).items():
        release[surface_name] = {"version": dotted(new.packages if surface_name == "packages" else new.api), "files": {}}
        for name, text in texts.items():
            # mtime 0 and no name: the same text is the same bytes.
            (base / f"{name}.gz").write_bytes(gzip.compress(text.encode("utf-8"), compresslevel=9, mtime=0))
            release[surface_name]["files"][name] = digest(text)
    (base / "release.json").write_text(json.dumps(release, indent=2) + "\n", encoding="utf-8")
    return [f"recorded in {RELEASED}/: @salsa/client and @salsa/elements {dotted(new.packages)}, the API {dotted(new.api)}"]


def main(argv: list[str]) -> int:
    args = list(argv)
    root = REPO
    if "--root" in args:
        i = args.index("--root")
        if i + 1 >= len(args):
            print(USAGE, file=sys.stderr)
            return 2
        root = Path(args[i + 1]).resolve()
        del args[i : i + 2]
    if args not in ([], ["record"], ["api-version"]):
        print(USAGE, file=sys.stderr)
        return 2
    try:
        if args == ["record"]:
            print("\n".join(record(root)))
            return 0
        if args == ["api-version"]:
            print("\n".join(api_version(root)) or "@salsa/api has the API's version already")
            return 0
        lines, problems = check(root)
    except Problem as e:
        print(f"FAIL: {e}", file=sys.stderr)
        return 1
    print("\n".join(lines))
    if problems:
        for p in problems:
            print(f"FAIL: {p}", file=sys.stderr)
        print("(what is compared, and the rule: this script's head; docs/guides/embedding.md, \"Versions and what stays stable\". "
              "A package's version is in web/packages/client/package.json and web/packages/elements/package.json, "
              "and where `git grep -nF '\"@salsa/client\": \"' -- web` and gate 52's packages.py pin it; the API's is api/openapi.json's info.version, then `just sdk-gen`.)",
              file=sys.stderr)
        return 1
    print("ok: each version fits what changed since the last release")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
