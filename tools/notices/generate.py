#!/usr/bin/env python3
"""THIRD-PARTY-NOTICES: the copyright notices and licence texts of the works of others that Salsa's
programs are built from, which go with every copy of them.

    python3 -I tools/notices/generate.py            # writes THIRD-PARTY-NOTICES
    python3 -I tools/notices/generate.py --check    # fails when the file isn't what it would write
    python3 -I tools/notices/generate.py --report   # what it found, and the crates with no text

The permissive licences (MIT, the BSDs, ISC, Apache-2.0, Zlib, Unicode's) ask that a work's
copyright notice and licence go with a program built from it. The file has, for each of the three
things Salsa ships, every such work and its texts:

- **salsa**, the server (Linux, arm64 and x86_64): the crates `cargo tree -p salsa -e normal` names
  for either target (what is linked, and the procedural macros whose output is compiled in; no
  build or development dependency), the C and C++ libraries their build scripts compile from the
  source they carry (CARRIED), and Rust's standard library (RUST_STD);
- **the web client**, which the salsa binary carries and serves: the npm packages of
  web/package-lock.json that aren't development-only, read from web/node_modules, what their
  WebAssembly holds and the icons (WEB), and the crates of the codecs' WebAssembly;
- **salsa-client**, the downloadable client (Linux, and Windows): its crates as above, and what
  its Windows build links from Zig (WINDOWS).

A crate's texts are the licence files of its own package (LICENSE*, COPYING*, NOTICE*…), from
cargo's registry or vendor/, each whole and unchanged. For a licence offered as a choice (`MIT OR
Apache-2.0`) every text the package has is kept. When a package has no text of a licence its
manifest names, the licence's standard text (licences/spdx/, SPDX's) stands in, with the authors
the manifest names as its copyright line; `--report` lists those crates, and so does the file.
The generator stops on a licence it has no way to recognise the text of (MARKS), on a crate with no
licence, and on a CARRIED crate of another version than the one whose works are named.

It reads Cargo.lock and web/package-lock.json through cargo (`cargo metadata` and `cargo tree`,
which download a crate the registry lacks) and web/node_modules, so it needs `npm ci` done in web/
(`just web-install`; `just notices` does both). The same lockfiles give the same file.
"""

from __future__ import annotations

import argparse
import difflib
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path
from typing import NoReturn

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "THIRD-PARTY-NOTICES"
SPDX = ROOT / "licences/spdx"
THIRD = ROOT / "web/packages/client/third-party"

SERVER = "salsa"
WEB = "the web client"
CLIENT = "salsa-client"
# What is shipped, in the file's order, each with the workspace crate cargo builds it from and the
# targets it is built for (deny.toml's `[graph] targets` are the same four).
LINUX = ["aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"]
BUILDS = {
    SERVER: ("salsa", LINUX),
    WEB: ("salsa-codecs", ["wasm32-unknown-unknown"]),
    CLIENT: ("salsa-client", [*LINUX, "x86_64-pc-windows-gnu"]),
}
ABOUT = {
    SERVER: "salsa, the server: the release binary, for Linux on arm64 and x86_64",
    WEB: "The web client, which the salsa binary carries and serves to browsers",
    CLIENT: "salsa-client, the downloadable client: for Linux on arm64 and x86_64, and for Windows on x86_64",
}

# What a licence's text says, whitespace aside: a file is a licence's text when it has every mark.
MARKS = {
    "MIT": ["Permission is hereby granted, free of charge", "The above copyright notice and this permission notice"],
    "Apache-2.0": ["Apache License", "Version 2.0, January 2004", "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION"],
    "Apache-2.0 WITH LLVM-exception": ["Apache License", "Version 2.0, January 2004", "LLVM Exceptions to the Apache 2.0 License"],
    "BSD-2-Clause": ["Redistribution and use in source and binary forms", "Redistributions in binary form must reproduce"],
    "BSD-3-Clause": ["Redistribution and use in source and binary forms", "endorse or promote products"],
    "ISC": ["Permission to use, copy, modify, and/or distribute this software for any purpose"],
    "0BSD": ["Permission to use, copy, modify, and/or distribute this software for any purpose"],
    "Zlib": ["This software is provided 'as-is'", "must not be misrepresented"],
    "Unicode-3.0": ["UNICODE LICENSE V3"],
    "Unlicense": ["This is free and unencumbered software released into the public domain"],
    "MPL-2.0": ["Mozilla Public License Version 2.0"],
    "CDLA-Permissive-2.0": ["Community Data License Agreement - Permissive - Version 2.0"],
    "BSL-1.0": ["Boost Software License - Version 1.0"],
}
LICENCE_FILE = re.compile(r"^(licen[cs]e|copying|unlicense|notice|copyright|patents)", re.IGNORECASE)
LICENCE_DIR = re.compile(r"^licen[cs]es?$", re.IGNORECASE)

# The works a crate's build script compiles from source the crate carries, or fetches at a pinned
# commit: not crates, so cargo doesn't name them. Each is tied to the crate at one version: another
# version stops the generator until its works are named again. `files` are in the crate's
# directory; `repo` files in this repository. NOTICE says the same in prose.
CARRIED = {
    "libaom-sys": {
        "version": "0.18.1+libaom.3.15.3",
        "works": [
            {
                "name": "libaom",
                "version": "3.15.3",
                "licence": "BSD-2-Clause, with the Alliance for Open Media Patent License 1.0",
                "from": "https://aomedia.googlesource.com/aom",
                "files": ["vendor/LICENSE", "vendor/PATENTS"],
            },
            {
                "name": "fastfeat (in libaom)",
                "version": "as libaom 3.15.3 carries it",
                "licence": "BSD-3-Clause",
                "from": "https://aomedia.googlesource.com/aom, third_party/fastfeat",
                "files": ["vendor/third_party/fastfeat/LICENSE"],
            },
            {
                "name": "vector (in libaom)",
                "version": "as libaom 3.15.3 carries it",
                "licence": "MIT",
                "from": "https://aomedia.googlesource.com/aom, third_party/vector",
                "files": ["vendor/third_party/vector/LICENSE"],
            },
            {
                "name": "x86inc (in libaom, on x86_64)",
                "version": "as libaom 3.15.3 carries it",
                "licence": "ISC",
                "from": "https://aomedia.googlesource.com/aom, third_party/x86inc",
                "files": ["vendor/third_party/x86inc/LICENSE"],
            },
            {
                "name": "Highway (in libaom)",
                "version": "as libaom 3.15.3 carries it",
                "licence": "BSD-3-Clause",
                "from": "https://aomedia.googlesource.com/aom, third_party/highway",
                "files": ["vendor/third_party/highway/LICENSE-BSD3"],
            },
        ],
    },
    "opusic-sys": {
        "version": "0.7.7",
        "works": [{"name": "Opus (libopus)", "version": "1.6.1", "licence": "BSD-3-Clause", "from": "https://opus-codec.org", "files": ["opus/COPYING"]}],
    },
    "zstd-sys": {
        "version": "2.1.2+zstd.1.5.7",
        "works": [
            {
                "name": "Zstandard (libzstd)",
                "version": "1.5.7",
                "licence": "BSD-3-Clause, the one taken of the two it is offered under",
                "from": "https://github.com/facebook/zstd",
                "files": ["zstd/LICENSE"],
            }
        ],
    },
    "libsqlite3-sys": {
        "version": "0.39.1",
        "works": [
            {
                "name": "SQLite",
                "version": "3.54.1",
                "licence": "public domain",
                "from": "https://sqlite.org",
                "files": [],
                "note": "SQLite's authors disclaim copyright to its source: it carries no licence and asks for no notice.",
            }
        ],
    },
    "ring": {
        "version": "0.17.14",
        "works": [
            {
                "name": "fiat-crypto (in ring)",
                "version": "as ring 0.17.14 carries it",
                "licence": "Apache-2.0, the one taken of the three it is offered under",
                "from": "https://github.com/mit-plv/fiat-crypto",
                "files": ["third_party/fiat/LICENSE"],
            }
        ],
    },
    "libz-sys": {
        "version": "1.1.33",
        "works": [
            {
                "name": "zlib",
                "version": "1.3.2",
                "licence": "Zlib",
                "from": "https://zlib.net; nixpkgs' build, linked statically",
                "repo": ["licences/zlib-1.3.2/LICENSE"],
            }
        ],
    },
    "libghostty-vt-sys": {
        "version": "0.2.2",
        "works": [
            {
                "name": "Ghostty's terminal emulator (libghostty-vt)",
                "version": "at commit a887df42c56f6de86c0fe6da9c4eeca37931e083",
                "licence": "MIT",
                "from": "https://github.com/ghostty-org/ghostty",
                "repo": ["web/packages/client/third-party/ghostty-LICENSE"],
            },
            {
                "name": "Zig's standard library and compiler-rt (in libghostty-vt)",
                "version": "0.15.2",
                "licence": "MIT",
                "from": "https://ziglang.org",
                "repo": ["web/packages/client/third-party/zig-0.15.2-LICENSE"],
            },
            {
                "name": "The Unicode Character Database (tables in libghostty-vt)",
                "version": "16.0.0",
                "licence": "Unicode-3.0",
                "from": "https://www.unicode.org/ucd/",
                "repo": ["web/packages/client/third-party/unicode-16.0.0-LICENSE"],
            },
            {
                "name": "simdutf (in libghostty-vt)",
                "version": "5.2.8",
                "licence": "Apache-2.0 OR MIT",
                "from": "https://github.com/simdutf/simdutf",
                "repo": ["licences/simdutf-5.2.8/LICENSE-MIT", "licences/simdutf-5.2.8/LICENSE-APACHE"],
            },
            {
                "name": "Highway (in libghostty-vt)",
                "version": "1.2.0",
                "licence": "Apache-2.0 OR BSD-3-Clause",
                "from": "https://github.com/google/highway",
                "repo": ["licences/highway-1.2.0/LICENSE-BSD3", "licences/highway-1.2.0/LICENSE"],
            },
        ],
    },
}

# Rust's standard library, which every program links and cargo doesn't name: the texts vendored for
# the toolchain (their README says where each came from), under THIRD. Another rustc in
# rust-toolchain.toml stops the generator until that toolchain's are vendored.
RUST_STD = {"rustc": "1.99.1", "dir": "rust-1.99.1", "licence": "(MIT OR Apache-2.0) AND Unicode-3.0, and those of the crates it links"}

# What the web client holds besides its npm packages and the codecs' crates. `of`: the npm package
# at the version whose build the work is part of; another version stops the generator.
WEB_WORKS = [
    {
        "name": "Ghostty (in ghostty-web's WebAssembly)",
        "version": "at commit 5714ed07a1012573261b7b7e3ed2add9c1504496",
        "licence": "MIT",
        "from": "https://github.com/ghostty-org/ghostty",
        "repo": ["web/packages/client/third-party/ghostty-LICENSE"],
        "of": ("ghostty-web", "0.4.0"),
    },
    {
        "name": "Zig's standard library and compiler-rt (in ghostty-web's WebAssembly)",
        "version": "0.15.2",
        "licence": "MIT",
        "from": "https://ziglang.org",
        "repo": ["web/packages/client/third-party/zig-0.15.2-LICENSE"],
        "of": ("ghostty-web", "0.4.0"),
    },
    {
        "name": "The Unicode Character Database (tables in ghostty-web's WebAssembly)",
        "version": "16.0.0",
        "licence": "Unicode-3.0",
        "from": "https://www.unicode.org/ucd/",
        "repo": ["web/packages/client/third-party/unicode-16.0.0-LICENSE"],
        "of": ("ghostty-web", "0.4.0"),
    },
    {
        "name": "Lucide icons",
        "version": "1.84.0",
        "licence": "ISC",
        "from": "https://lucide.dev",
        "repo": ["web/app/src/ds/icons/LICENSE"],
    },
]

# What salsa-client's Windows build links besides its crates. It is linked by Zig (cargo-zigbuild,
# `just client-windows`), which builds the C runtime and the unwinder from its own sources: the
# Zig that nixpkgs' cargo-zigbuild runs, which isn't the dev shell's `zig`. A build's .exe holds
# the mingw-w64 runtime (its startup code and pseudo-relocation fixer) and LLVM's libunwind (their
# messages are in it), with Zig's compiler-rt; it imports the Universal C Runtime, which is
# Windows' own. No file of that Zig's mingw, libunwind or compiler_rt sources is under the GPL or
# LGPL (only mingw's COPYING names them). The texts are that Zig's, in licences/zig-VERSION/;
# another Zig behind cargo-zigbuild stops the generator until its texts are there.
WINDOWS = {
    "zig": "0.17.0",
    "works": [
        {
            "name": "The mingw-w64 runtime (in salsa-client for Windows)",
            "version": "as Zig 0.17.0 carries it",
            "licence": "ZPL-2.1, with parts in the public domain and under BSD licences",
            "from": "https://www.mingw-w64.org; https://ziglang.org, lib/libc/mingw",
            "repo": ["licences/zig-0.17.0/mingw-w64-COPYING"],
        },
        {
            "name": "LLVM's libunwind (in salsa-client for Windows)",
            "version": "as Zig 0.17.0 carries it",
            "licence": "Apache-2.0 WITH LLVM-exception",
            "from": "https://llvm.org; https://ziglang.org, lib/libunwind",
            "repo": ["licences/zig-0.17.0/libunwind-LICENSE.TXT"],
        },
        {
            "name": "Zig's compiler-rt (in salsa-client for Windows)",
            "version": "0.17.0",
            "licence": "MIT",
            "from": "https://ziglang.org",
            "repo": ["licences/zig-0.17.0/LICENSE"],
        },
    ],
}


def die(message: str) -> NoReturn:
    print(f"notices: {message}", file=sys.stderr)
    sys.exit(2)


def read(path: Path) -> str:
    """A text file as it is, but for its line ends (LF) and the blank lines at its end."""
    data = path.read_bytes()
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        text = data.decode("latin-1")
    return text.replace("\r\n", "\n").replace("\r", "\n").lstrip("﻿").rstrip() + "\n"


def cargo(*args: str) -> str:
    run = subprocess.run(["cargo", *args, "--locked"], cwd=ROOT, capture_output=True, text=True, check=False)
    if run.returncode != 0:
        die(f"cargo {args[0]} failed (run it in the dev shell: nix develop):\n{run.stderr}")
    return run.stdout


# --- licence expressions ---

TOKEN = re.compile(r"\s*(\(|\)|[A-Za-z0-9.+-]+)")


def parse(expression: str):
    """An SPDX expression (and the old `A/B`) as a tree: an id, or ("AND"|"OR", [trees])."""
    text = expression.replace("/", " OR ").strip()
    tokens, at = [], 0
    while at < len(text):
        m = TOKEN.match(text, at)
        if not m:
            raise ValueError(expression)
        tokens.append(m.group(1))
        at = m.end()
    tokens.reverse()

    def term():
        if not tokens:
            raise ValueError(expression)
        token = tokens.pop()
        if token == "(":
            value = either()
            if not tokens or tokens.pop() != ")":
                raise ValueError(expression)
            return value
        if token in (")", "AND", "OR", "WITH"):
            raise ValueError(expression)
        if tokens and tokens[-1] == "WITH":
            tokens.pop()
            token = f"{token} WITH {tokens.pop()}"
        return token

    def chain(op: str, part):
        parts = [part()]
        while tokens and tokens[-1] == op:
            tokens.pop()
            parts.append(part())
        return parts[0] if len(parts) == 1 else (op, parts)

    def both():
        return chain("AND", term)

    def either():
        return chain("OR", both)

    tree = either()
    if tokens:
        raise ValueError(expression)
    return tree


def ids(tree) -> list[str]:
    return [tree] if isinstance(tree, str) else [i for part in tree[1] for i in ids(part)]


def met(tree, have: set[str]) -> bool:
    if isinstance(tree, str):
        return tree in have
    return (all if tree[0] == "AND" else any)(met(part, have) for part in tree[1])


def licences_of(text: str) -> set[str]:
    # Whitespace aside, and what a text kept as a comment starts its lines with.
    squashed = re.sub(r"\s+", " ", re.sub(r"(?m)^[ \t]*(//+|#+|\*+|>+)", "", text))
    found = {i for i, marks in MARKS.items() if all(mark in squashed for mark in marks)}
    # The marks of one are in the other's text too: the longer text is the one it is.
    if "Apache-2.0 WITH LLVM-exception" in found:
        found.add("Apache-2.0")
    if "BSD-3-Clause" in found:
        found.discard("BSD-2-Clause")
    if "ISC" in found and "0BSD" in found:
        found.discard("0BSD" if "copyright notice and this permission notice appear in all copies" in squashed else "ISC")
    return found


# --- the works ---


def licence_files(directory: Path) -> dict[str, str]:
    """The licence and notice files of a package's directory, and of a licences directory in it."""
    files = {}
    if not directory.is_dir():
        return files
    for entry in sorted(directory.iterdir()):
        if entry.is_file() and LICENCE_FILE.match(entry.name):
            files[entry.name] = read(entry)
        elif entry.is_dir() and LICENCE_DIR.match(entry.name):
            for inner in sorted(entry.iterdir()):
                if inner.is_file():
                    files[f"{entry.name}/{inner.name}"] = read(inner)
    return files


def named_work(work: dict, directory: Path | None, where: str) -> dict:
    texts = []
    for name in work.get("files", []):
        if directory is None or not (directory / name).is_file():
            die(f"{work['name']}: {directory}/{name} isn't there")
        texts.append((name, read(directory / name)))
    for name in work.get("repo", []):
        if not (ROOT / name).is_file():
            die(f"{work['name']}: {name} isn't in the repository")
        texts.append((os.path.basename(name), read(ROOT / name)))
    return {
        "name": work["name"],
        "version": work["version"],
        "licence": work["licence"],
        "from": work["from"],
        "where": {where},
        "texts": texts,
        "note": work.get("note"),
        "kind": "other",
    }


def crate_work(pkg: dict, where: set[str], fallbacks: list[str]) -> dict:
    label = f"{pkg['name']} {pkg['version']}"
    directory = Path(pkg["manifest_path"]).parent
    files = licence_files(directory)
    if pkg.get("license_file") and (directory / pkg["license_file"]).is_file():
        files.setdefault(pkg["license_file"], read(directory / pkg["license_file"]))
    expression = pkg.get("license")
    note = None
    if expression:
        try:
            tree = parse(expression)
        except ValueError:
            die(f"{label}: its licence, {expression!r}, isn't an SPDX expression")
        unknown = [i for i in ids(tree) if i not in MARKS]
        if unknown:
            die(f"{label}: MARKS doesn't know the text of {', '.join(unknown)}: add what it says")
        have = set().union(*(licences_of(text) for text in files.values())) if files else set()
        if not met(tree, have):
            lacking = [i for i in dict.fromkeys(ids(tree)) if i not in have]
            authors = ", ".join(pkg.get("authors") or []) or f"the {pkg['name']} authors"
            for i in lacking:
                standard = SPDX / f"{i}.txt"
                if not standard.is_file():
                    die(f"{label} ships no text of {i}, and licences/spdx/ has no {i}.txt to stand in (licences/README.md says where they come from)")
                files[f"{i}, SPDX's standard text"] = read(standard)
            note = (
                f"Its package carries no text of {' or '.join(lacking)}: the standard text stands in. "
                f"Copyright: {authors}, as its manifest names its authors."
            )
            fallbacks.append(f"{label} ({expression}): no text of {', '.join(lacking)}; copyright line: {authors}")
            if not met(tree, have | set(lacking)):
                die(f"{label}: no text for its licence {expression}")
        if "MPL-2.0" in ids(tree):
            # MPL-2.0, 3.2(a): where the source is.
            source_form = "Used unchanged. Its source code is at the address above."
            note = f"{note} {source_form}" if note else source_form
    elif not files:
        die(f"{label}: its manifest names no licence and its package has no licence file")
    source = pkg.get("source") or ""
    if source.startswith("registry+https://github.com/rust-lang/crates.io-index"):
        origin = f"https://crates.io/crates/{pkg['name']}/{pkg['version']}"
    else:
        origin = f"{pkg.get('repository') or 'its authors'}; vendored in this repository ({directory.relative_to(ROOT)}), with the changes its SALSA.md names"
    return {
        "name": pkg["name"],
        "version": pkg["version"],
        "licence": expression or f"see {pkg.get('license_file')}",
        "from": origin,
        "where": set(where),
        "texts": list(files.items()),
        "note": note,
        "kind": "crate",
    }


def crates() -> tuple[list[dict], list[str]]:
    """The works that are crates, and those their build scripts compile (CARRIED)."""
    meta = json.loads(cargo("metadata", "--format-version", "1"))
    by_key = {(p["name"], p["version"]): p for p in meta["packages"]}
    own = set(meta["workspace_members"])
    where: dict[tuple[str, str], set[str]] = {}
    for build, (root, targets) in BUILDS.items():
        for target in targets:
            tree = cargo("tree", "-p", root, "--target", target, "-e", "normal", "--prefix", "none", "--format", "{p}")
            for line in tree.splitlines():
                m = re.match(r"^(\S+) v(\S+)", line)
                if m:
                    where.setdefault((m.group(1), m.group(2)), set()).add(build)
    works, fallbacks = [], []
    for key in sorted(where):
        pkg = by_key.get(key)
        if pkg is None:
            die(f"cargo tree names {key[0]} {key[1]}, which cargo metadata doesn't have")
        # Salsa's own: the workspace's crates, and vendor/salsa-aom.
        if pkg["id"] in own or (pkg["source"] is None and pkg.get("license") == "BUSL-1.1"):
            continue
        works.append(crate_work(pkg, where[key], fallbacks))
        carried = CARRIED.get(pkg["name"])
        if carried:
            if carried["version"] != pkg["version"]:
                die(
                    f"{pkg['name']} is {pkg['version']}, and CARRIED names what {carried['version']} compiles: "
                    "name this version's works, their versions and their licence files (and NOTICE's)"
                )
            for work in carried["works"]:
                for build in sorted(where[key], key=list(BUILDS).index):
                    works.append(named_work(work, Path(pkg["manifest_path"]).parent, build))
    missing = [name for name in CARRIED if not any(k[0] == name for k in where)]
    if missing:
        die(f"CARRIED names {', '.join(missing)}, which no shipped build has: take it out (and NOTICE's line)")
    return works, fallbacks


def rust_std() -> list[dict]:
    channel = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    if channel != RUST_STD["rustc"]:
        die(
            f"rust-toolchain.toml's rustc is {channel}, and the standard library's texts are {RUST_STD['rustc']}'s: "
            f"vendor that toolchain's (web/packages/client/third-party/{RUST_STD['dir']}/README.md says how) and name it in RUST_STD"
        )
    base = THIRD / RUST_STD["dir"]
    texts = []
    for directory in sorted(p for p in base.iterdir() if p.is_dir()):
        for name, text in licence_files(directory).items():
            texts.append((f"{directory.name}/{name}", text))
    if not texts:
        die(f"{base} has no texts")
    return [
        {
            "name": "The Rust standard library, and the crates it links",
            "version": RUST_STD["rustc"],
            "licence": RUST_STD["licence"],
            "from": f"https://github.com/rust-lang/rust/tree/{RUST_STD['rustc']}/library",
            "where": set(BUILDS),
            "texts": texts,
            "note": None,
            "kind": "other",
        }
    ]


def npm() -> list[dict]:
    lock = json.loads((ROOT / "web/package-lock.json").read_text())
    works, versions = [], {}
    for path, package in sorted(lock["packages"].items()):
        if "node_modules/" not in path or package.get("link") or package.get("dev"):
            continue  # the root, a workspace's member, or what only development installs
        name = path.rpartition("node_modules/")[2]
        directory = ROOT / "web" / path
        manifest = directory / "package.json"
        if not manifest.is_file():
            die(f"web/{path} isn't installed: just web-install (npm ci --ignore-scripts, in web/)")
        installed = json.loads(manifest.read_text())
        if installed.get("version") != package.get("version"):
            die(f"web/{path} is {installed.get('version')}, and the lockfile's is {package.get('version')}: just web-install")
        files = licence_files(directory)
        if not files:
            die(f"the npm package {name} {package['version']} has no licence file to ship")
        versions[name] = package["version"]
        works.append(
            {
                "name": name,
                "version": package["version"],
                "licence": package.get("license") or die(f"the npm package {name} names no licence"),
                "from": f"https://www.npmjs.com/package/{name}/v/{package['version']}",
                "where": {WEB},
                "texts": list(files.items()),
                "note": None,
                "kind": "npm",
            }
        )
    for work in WEB_WORKS:
        if "of" in work and versions.get(work["of"][0]) != work["of"][1]:
            die(f"{work['name']} is named for {work['of'][0]} {work['of'][1]}, and the lockfile's is {versions.get(work['of'][0])}: name that version's")
        works.append(named_work(work, None, WEB))
    return works


def windows() -> list[dict]:
    # The Zig that links it: the one cargo-zigbuild's wrapper (nixpkgs') names.
    tool = shutil.which("cargo-zigbuild")
    if tool is None:
        die("cargo-zigbuild isn't on PATH (run it in the dev shell): it names the Zig that links salsa-client for Windows")
    zigs = set(re.findall(rb"/nix/store/[0-9a-z]{32}-zig-([0-9.]+)/", Path(tool).resolve().read_bytes()))
    if zigs != {WINDOWS["zig"].encode()}:
        found = ", ".join(sorted(z.decode() for z in zigs)) or "no Zig of the Nix store"
        die(
            f"cargo-zigbuild runs {found}, and WINDOWS names what Zig {WINDOWS['zig']} links into salsa-client for Windows: "
            "take that Zig's texts (licences/README.md says which) and name it"
        )
    return [named_work(work, None, CLIENT) for work in WINDOWS["works"]]


def collect() -> tuple[list[dict], list[str]]:
    crate_works, fallbacks = crates()
    merged: dict[tuple, dict] = {}
    for work in [*crate_works, *rust_std(), *npm(), *windows()]:
        key = (work["kind"], work["name"], work["version"])
        if key in merged:
            merged[key]["where"] |= work["where"]
        else:
            merged[key] = work
    return list(merged.values()), fallbacks


# --- the file ---

RULE = "=" * 96
KINDS = [("other", "Libraries and other works"), ("crate", "Rust crates"), ("npm", "npm packages")]


def render(works: list[dict], fallbacks: list[str]) -> str:
    # Each distinct text once, numbered in the order its first work comes.
    numbers: dict[str, int] = {}
    users: dict[int, list[str]] = {}
    names: dict[int, str] = {}
    ordered = sorted(works, key=lambda w: (w["name"].lower(), w["version"]))
    for work in ordered:
        for name, text in work["texts"]:
            n = numbers.setdefault(text, len(numbers) + 1)
            users.setdefault(n, []).append(f"{work['name']} {work['version']} ({name})")
            names.setdefault(n, name)
    out = [
        "Salsa: third-party notices",
        "",
        "Salsa's programs are built from the works of others named here. Each is under its own",
        "licence, not Salsa's (LICENSE): this file gives, for each, its name and version, where it",
        "comes from, its licence, and the number of each of its copyright notices and licence texts,",
        "which are in full in part 3. NOTICE says in prose what Salsa carries and ships beside its",
        "programs. The libraries that the container image and the quick start's tarball hold beside",
        "the salsa binary aren't here: their texts are in licences/, beside this file there.",
        "",
        "This file is generated from Cargo.lock and web/package-lock.json by",
        "tools/notices/generate.py, from the licence files of the works' own packages. Don't edit it.",
        "",
        "Contents",
        "",
        "1. What each program is built from",
    ]
    out += [f"   1.{i}. {ABOUT[build]}" for i, build in enumerate(BUILDS, 1)]
    out += ["2. Crates whose packages carry no licence text", f"3. The texts, [1] to [{len(numbers)}]", ""]
    out += [RULE, "1. What each program is built from", RULE]
    for i, build in enumerate(BUILDS, 1):
        mine = [w for w in ordered if build in w["where"]]
        out += ["", f"1.{i}. {ABOUT[build]}", ""]
        for kind, title in KINDS:
            of_kind = [w for w in mine if w["kind"] == kind]
            if not of_kind:
                continue
            out += [f"{title} ({len(of_kind)})", ""]
            for work in of_kind:
                refs = " ".join(f"[{numbers[text]}]" for _, text in work["texts"]) or "no text"
                sep = " " if kind == "crate" or kind == "npm" else ", "
                out.append(f"- {work['name']}{sep}{work['version']}. {work['licence']}. {refs}")
                out.append(f"  {work['from']}")
                if work["note"]:
                    out.append(f"  {work['note']}")
            out.append("")
    out += [RULE, "2. Crates whose packages carry no licence text", RULE, ""]
    if fallbacks:
        out += [
            "These crates' packages, as crates.io has them, hold no text of the licence their manifests",
            "name. For each, the licence's standard text (SPDX's) is given in its place, and its",
            "copyright line is the authors its manifest names.",
            "",
        ]
        out += [f"- {line}" for line in fallbacks]
    else:
        out.append("None: every crate's package carries its licence's text.")
    out += ["", RULE, "3. The texts", RULE]
    for text, n in numbers.items():
        out += ["", "-" * 96, f"[{n}] {names[n]}", "For: " + "; ".join(users[n]), "-" * 96, "", text.rstrip("\n")]
    return "\n".join(out) + "\n"


def main() -> int:
    p = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    p.add_argument("--check", action="store_true", help="fail when THIRD-PARTY-NOTICES isn't what would be written")
    p.add_argument("--report", action="store_true", help="print what was found, and write nothing")
    a = p.parse_args()
    works, fallbacks = collect()
    text = render(works, fallbacks)
    counts = ", ".join(
        f"{build}: {sum(build in w['where'] and w['kind'] == 'crate' for w in works)} crates"
        + (f", {sum(w['kind'] == 'npm' for w in works)} npm packages" if build == WEB else "")
        for build in BUILDS
    )
    summary = f"{len(works)} works ({counts}), {len({t for w in works for _, t in w['texts']})} texts, {len(text.encode()) // 1024} KiB"
    if a.report:
        print(f"notices: {summary}")
        print(f"notices: {len(fallbacks)} crates with no text of their own, given the standard one:")
        for line in fallbacks:
            print(f"  {line}")
        return 0
    if a.check:
        have = OUT.read_text() if OUT.is_file() else ""
        if have != text:
            diff = list(difflib.unified_diff(have.splitlines(), text.splitlines(), "THIRD-PARTY-NOTICES", "what the lockfiles give", lineterm="", n=0))
            print("\n".join(diff[:60]), file=sys.stderr)
            print(
                f"FAIL: THIRD-PARTY-NOTICES isn't what Cargo.lock and web/package-lock.json give ({len(diff)} lines of difference): "
                "write it again with `just notices` and commit it",
                file=sys.stderr,
            )
            return 1
        print(f"notices: THIRD-PARTY-NOTICES is current: {summary}")
        return 0
    OUT.write_text(text)
    print(f"notices: wrote {OUT.relative_to(ROOT)}: {summary}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
