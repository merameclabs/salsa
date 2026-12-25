#!/usr/bin/env python3
"""The licences of the libraries an artifact holds beside the salsa binary, and where their source is.

    python3 -I tools/notices/libraries.py --out DIR --holds SENTENCE STORE_PATH…

The container image is made of Nix store paths (glibc, GCC's runtime libraries and what they need),
and the quick start's tarball holds two files of one of them. Those libraries are not Salsa's: most
are under the GNU licences, which ask that their text and a way to the source go with every copy.
This writes into DIR, which it makes, for the libraries of the STORE_PATHs (each a store path, or a
path inside one):

- NAME-VERSION/: each library's licence texts, from licences/NAME-VERSION/ (its own release's);
- README: what the artifact holds (SENTENCE, the caller's), each library with its store paths, its
  licence, its texts and the release it was built from, and the nixpkgs commit that built it
  (flake.lock's).

licences/libraries.toml names the libraries. A store path that none of them matches, or one of
another version than the texts here, is refused: the artifact isn't made until the library is named
and its release's texts are in licences/ (licences/README.md says how).

    python3 -I tools/notices/libraries.py --check

checks the table against licences/ with no store path: every text it names is there and nothing
else is.
"""

from __future__ import annotations

import argparse
import json
import re
import shutil
import sys
import textwrap
import tomllib
from pathlib import Path
from typing import NoReturn

ROOT = Path(__file__).resolve().parents[2]
LICENCES = ROOT / "licences"
NIXPKGS = "https://github.com/NixOS/nixpkgs"


def die(message: str) -> NoReturn:
    print(f"libraries: {message}", file=sys.stderr)
    sys.exit(2)


def libraries() -> list[dict]:
    """licences/libraries.toml's libraries, each checked against its directory of texts."""
    found = tomllib.loads((LICENCES / "libraries.toml").read_text())["library"]
    for lib in found:
        for key in ("name", "store", "version", "holds", "licence", "texts", "source", "nixpkgs", "files"):
            if not lib.get(key):
                die(f"licences/libraries.toml: {lib.get('name', 'a library')} has no `{key}`")
        directory = LICENCES / lib["texts"]
        have = {p.name for p in directory.iterdir()} if directory.is_dir() else set()
        if have != set(lib["files"]):
            die(
                f"licences/{lib['texts']}/ holds {sorted(have) or 'nothing'}, "
                f"and licences/libraries.toml names {sorted(lib['files'])}"
            )
        if not lib["texts"].endswith("-" + lib["version"]):
            die(f"licences/libraries.toml: {lib['name']}'s texts ({lib['texts']}) aren't named for its version {lib['version']}")
        for name in have:
            if not (directory / name).read_bytes().strip():
                die(f"licences/{lib['texts']}/{name} is empty")
    return found


def nixpkgs_revision() -> str:
    """The nixpkgs commit the dev shell, and so every build, takes its libraries from."""
    lock = json.loads((ROOT / "flake.lock").read_text())
    node = lock["nodes"][lock["nodes"][lock["root"]]["inputs"]["nixpkgs"]]["locked"]
    if node.get("type") != "github" or node.get("owner") != "NixOS" or node.get("repo") != "nixpkgs":
        die("flake.lock's nixpkgs isn't github:NixOS/nixpkgs: say in libraries.py where it is")
    return node["rev"]


def match(paths: list[str], known: list[dict]) -> list[tuple[dict, list[str]]]:
    """Each library of `known` that `paths` hold, with its store paths, in the table's order."""
    held: dict[int, list[str]] = {}
    for path in paths:
        m = re.match(r"^(/nix/store/[0-9a-z]{32}-([^/]+))(/|$)", path)
        if not m:
            die(f"{path} isn't in the Nix store: its library's licence can't be told")
        store, name = m.group(1), m.group(2)
        for i, lib in enumerate(known):
            named = re.fullmatch(lib["store"], name)
            if not named:
                continue
            if named.group("version") != lib["version"]:
                die(
                    f"{store} is {lib['name']} {named.group('version')}, and licences/ has the texts of "
                    f"{lib['version']}: take that release's (licences/README.md says how)"
                )
            if store not in held.setdefault(i, []):
                held[i].append(store)
            break
        else:
            die(
                f"{store} is no library licences/libraries.toml names: it can't ship without its "
                "licence (licences/README.md says how to add one)"
            )
    return [(known[i], sorted(held[i])) for i in sorted(held)]


def readme(holds: str, held: list[tuple[dict, list[str]]], revision: str) -> str:
    def para(text: str, indent: str = "") -> str:
        return textwrap.fill(text, 96, initial_indent=indent, subsequent_indent=indent, break_long_words=False, break_on_hyphens=False)

    out = [
        "The libraries beside the salsa binary: their licences, and where their source is",
        "",
        para(holds),
        "",
        para(
            "These libraries are not Salsa's work and are not under Salsa's licence. Each is under its "
            "own, named below, whose full text is in the directory beside this file. The salsa binary "
            "loads the ones it needs when it starts."
        ),
        "",
        para(
            f"They were built by nixpkgs ({NIXPKGS}) at commit {revision}, the one Salsa's flake.lock "
            "pins. A store path's name is that build's own: its hash stands for the source, the "
            "patches, the compiler and the options it was built with."
        ),
    ]
    for lib, stores in held:
        out += ["", f"{lib['name']} {lib['version']}", ""]
        out.append(para(f"What: {lib['holds']}.", "  "))
        out += [f"  Built as: {store}" for store in stores]
        out.append(para(f"Licence: {lib['licence']}.", "  "))
        out += [f"  Text: {lib['texts']}/{name}: {what}" for name, what in lib["files"].items()]
        out.append(f"  Source: {lib['source']}")
        out.append(f"  Built by: {NIXPKGS}/tree/{revision}/{lib['nixpkgs']}")
    out += [
        "",
        "Getting the source",
        "",
        para(
            "Each library's complete source is the release named as its Source, with the patches and "
            "the build instructions of the nixpkgs expression named as Built by, at that commit. With "
            f"Nix, `nix build github:NixOS/nixpkgs/{revision}#NAME` builds a library again from them, "
            "and `nix-store --query --deriver` of a store path above names its derivation."
        ),
        "",
    ]
    return "\n".join(out)


def main() -> None:
    p = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    p.add_argument("--out", help="the directory to write the texts and README into")
    p.add_argument("--holds", help="a sentence: what the artifact holds of the libraries")
    p.add_argument("--check", action="store_true", help="check licences/libraries.toml against licences/")
    p.add_argument("paths", nargs="*", help="the store paths the artifact holds, or paths inside them")
    a = p.parse_args()
    known = libraries()
    revision = nixpkgs_revision()
    if a.check:
        print(f"libraries: {len(known)} libraries, each with its texts in licences/; nixpkgs {revision[:12]}")
        return
    if not a.out or not a.holds or not a.paths:
        die("usage: libraries.py --out DIR --holds SENTENCE STORE_PATH… (or --check)")
    held = match(a.paths, known)
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    for lib, _ in held:
        target = out / lib["texts"]
        target.mkdir(exist_ok=True)
        for name in lib["files"]:
            shutil.copyfile(LICENCES / lib["texts"] / name, target / name)
            (target / name).chmod(0o644)
    (out / "README").write_text(readme(a.holds, held, revision))
    (out / "README").chmod(0o644)
    print(f"libraries: {out}: the texts of {', '.join(f'{lib['name']} {lib['version']}' for lib, _ in held)}")


if __name__ == "__main__":
    main()
