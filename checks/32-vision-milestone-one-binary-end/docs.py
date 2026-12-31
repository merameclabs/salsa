#!/usr/bin/env python3
"""Gate 32's docs check. Run with `python3 -I` from the repository root;
$SALSA_BIN is the release salsa (default target/release/salsa).

1. docs/guides/operator.md and docs/guides/agents.md exist, with their heading lines in
   order, and each names its terms. README.md has a `## Documentation` section that links both
   guides and docs/homelab.md.
2. Every relative link in README.md, docs/homelab.md, its reference pages and docs/guides/*.md
   names a file that exists, and its #anchor a heading of that file (GitHub's slugs).
3. Every `salsa …` command in the guides' fenced code blocks (the operator's guide with its
   other pages, docs/guides/operator-*.md, and the agents' guide) names a real command, and each
   of its --flags is one that command's --help lists.
4. No line of README.md, docs/homelab.md, its reference pages or docs/guides/*.md that runs `salsa serve` passes
   --web-root: the binary carries its web client.

Prints `ok: …` lines, or every problem as a `FAIL: …` line and exits 1.
"""

import os
import pathlib
import re
import shlex
import subprocess
import sys

ROOT = pathlib.Path(os.environ.get("REPO_ROOT") or ".").resolve()
SALSA = os.environ.get("SALSA_BIN") or str(ROOT / "target" / "release" / "salsa")

OPERATOR = ROOT / "docs" / "guides" / "operator.md"
# The operator's guide's other pages, one subject each.
OPERATOR_PAGES = sorted((ROOT / "docs" / "guides").glob("operator-*.md"))
AGENTS = ROOT / "docs" / "guides" / "agents.md"
README = ROOT / "README.md"
HOMELAB = ROOT / "docs" / "homelab.md"
# The reference pages beside it, read as it is.
REFERENCE = [ROOT / "docs" / f"{name}.md" for name in ("desktops", "agent-reference", "recordings", "server-reference")]

HEADINGS = {
    OPERATOR: [
        "# Running Salsa",
        "## What you need",
        # The image first, then the release binary, then a build from source.
        "## Salsa in a container",
        "## The release binary",
        "## Build from source",
        "## First run",
        "## Terminals: SSH targets",
        "## Desktops: VNC and RDP targets",
        "## People and roles",
        "## Using it in the browser",
        "## Agents",
        "## Watching and taking over",
        "## Recordings and the audit log",
        "## The state directory",
        "## Trying it on one machine",
    ],
    AGENTS: [
        "# Directing agents",
        "## How agents reach Salsa",
        "## Connecting Claude Code",
        "## Giving an agent a task",
        "## Confirmations",
        "## Watching and taking over",
        "## Stopping an agent",
        "## What is recorded",
    ],
}

TERMS = {
    OPERATOR: [
        "just release", "--state-dir", "--config", "--public-url", "[oidc]", "[tls]", "[dialer]",
        "UDP", "salsa ca show", "TrustedUserCAKeys", "AuthorizedPrincipalsFile", "--kind vnc",
        "--kind rdp", "salsa rdp probe", "salsa secret set", "salsa user grant",
        # The session's details in the app.
        "Connection: WebTransport", "Picture: V",
        # The video codec: AV1 with libaom in every build, and OpenH264 only behind the cargo
        # feature `h264`, whose build command the guide gives.
        "AV1 video", "libaom", "OpenH264", "--features h264", "salsa recording list",
        "salsa audit list", "just demo", "just dev-ssh",
    ],
    AGENTS: [
        "claude mcp add --transport http", "NODE_EXTRA_CA_CERTS", "salsa mcp", "salsa exec",
        "salsa agent-guide", "shell_run", "fs_write", "observe", "act", "wait_event",
        "approval_required", "control_revoked", "lease_returned", "Take over", "Hand back", "Kill",
    ],
}

USING_LINKS = ["docs/guides/operator.md", "docs/guides/agents.md", "docs/homelab.md"]

FENCE = re.compile(r"^\s*(```|~~~)")
HEADING = re.compile(r"^(#{1,6})\s+(.*?)\s*#*\s*$")
LINK = re.compile(r"(?<!!)\[(?:[^\]\[]|\[[^\]]*\])*\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)")
CODE_SPAN = re.compile(r"`+[^`]*`+")

problems = []


def problem(message):
    if message not in problems:
        problems.append(message)


def rel(path):
    try:
        return str(path.relative_to(ROOT))
    except ValueError:
        return str(path)


def read(path):
    try:
        return path.read_text(encoding="utf-8")
    except OSError as e:
        problem(f"{rel(path)}: {e.strerror}")
        return None


def prose_lines(text):
    """(line number, line) outside fenced code blocks."""
    fenced = False
    for n, line in enumerate(text.splitlines(), 1):
        if FENCE.match(line):
            fenced = not fenced
            continue
        if not fenced:
            yield n, line


def fenced_blocks(text):
    """(info string, [(line number, line)]) for each fenced code block."""
    block, info = None, ""
    for n, line in enumerate(text.splitlines(), 1):
        m = FENCE.match(line)
        if m:
            if block is None:
                block, info = [], line.strip()[3:].strip().lower()
            else:
                yield info, block
                block = None
            continue
        if block is not None:
            block.append((n, line))


def slug(heading):
    """GitHub's anchor for a heading's text (github-slugger)."""
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", heading)
    text = re.sub(r"<[^>]+>", "", text)
    text = text.strip().lower()
    text = re.sub(r"[^\w\- ]", "", text)
    return text.replace(" ", "-")


_anchors = {}


def anchors(path):
    if path not in _anchors:
        found, seen = set(), {}
        text = read(path) or ""
        for _, line in prose_lines(text):
            m = HEADING.match(line)
            if not m:
                continue
            base = slug(m.group(2))
            k = seen.get(base, 0)
            seen[base] = k + 1
            found.add(base if k == 0 else f"{base}-{k}")
        _anchors[path] = found
    return _anchors[path]


def check_structure():
    for path, headings in HEADINGS.items():
        text = read(path)
        if text is None:
            continue
        lines = [line for _, line in prose_lines(text)]
        at = 0
        for h in headings:
            try:
                at = lines.index(h, at) + 1
            except ValueError:
                order = "after the headings before it" if h in lines else "at all"
                problem(f"{rel(path)} has no heading line {h!r} {order}")
        for term in TERMS[path]:
            if term not in text:
                problem(f"{rel(path)} doesn't mention {term!r}")
    text = read(README)
    if text is None:
        return
    lines = text.splitlines()
    if "## Documentation" not in lines:
        problem("README.md has no heading line '## Documentation'")
        return
    start = lines.index("## Documentation") + 1
    end = next((i for i in range(start, len(lines)) if lines[i].startswith("## ")), len(lines))
    section = "\n".join(lines[start:end])
    targets = {pathlib.PurePosixPath(m.group(1).split("#")[0]).as_posix() for m in LINK.finditer(section)}
    for want in USING_LINKS:
        if want not in targets:
            problem(f"README.md's 'Documentation' doesn't link {want}")


def check_links():
    docs = [README, HOMELAB, *REFERENCE] + sorted((ROOT / "docs" / "guides").glob("*.md"))
    count = 0
    for doc in docs:
        text = read(doc)
        if text is None:
            continue
        for n, line in prose_lines(text):
            for m in LINK.finditer(CODE_SPAN.sub("", line)):
                target = m.group(1)
                if re.match(r"^[a-z][a-z0-9+.-]*:", target, re.I) or target.startswith("//"):
                    continue
                count += 1
                path_part, _, anchor = target.partition("#")
                dest = doc if not path_part else (doc.parent / path_part).resolve()
                if path_part and not dest.exists():
                    problem(f"{rel(doc)}:{n}: the link {target} names no file ({rel(dest)})")
                    continue
                if anchor and dest.suffix == ".md" and anchor not in anchors(dest):
                    problem(f"{rel(doc)}:{n}: the link {target} names no heading of {rel(dest)}")
    return count


_help = {}


def help_of(words):
    key = tuple(words)
    if key not in _help:
        r = subprocess.run([SALSA, *words, "--help"], capture_output=True, text=True, stdin=subprocess.DEVNULL)
        _help[key] = r.stdout if r.returncode == 0 else None
    return _help[key]


def subcommands(text):
    names, inside = [], False
    for line in text.splitlines():
        if line.startswith("Commands:"):
            inside = True
            continue
        if inside:
            if not line.startswith("  "):
                break
            word = line.split()[0] if line.split() else ""
            if word:
                names.append(word)
    return names


def segments(command):
    lex = shlex.shlex(command, posix=True, punctuation_chars="|&;")
    lex.whitespace_split = True
    lex.commenters = "#"
    seg = []
    for tok in lex:
        if tok and set(tok) <= set("|&;"):
            if seg:
                yield seg
            seg = []
        else:
            seg.append(tok)
    if seg:
        yield seg


def salsa_words(seg):
    """The words after `salsa` in a pipeline segment that runs salsa, else None."""
    i = 0
    while i < len(seg):
        w = seg[i]
        if re.match(r"^[A-Za-z_][A-Za-z0-9_]*=", w) or w in ("env", "exec", "command"):
            i += 1
        elif w == "sudo":
            i += 1
            while i < len(seg) and seg[i].startswith("-"):
                i += 2 if seg[i] in ("-u", "-g") else 1
        else:
            break
    if i < len(seg) and (seg[i] == "salsa" or seg[i].endswith("/salsa")):
        return seg[i + 1:]
    return None


def check_commands():
    count = 0
    for doc in (OPERATOR, *OPERATOR_PAGES, AGENTS):
        text = read(doc)
        if text is None:
            continue
        for info, block in fenced_blocks(text):
            if info not in ("", "sh", "bash", "shell", "console"):
                continue
            logical, first = "", None
            for n, line in block:
                stripped = line.strip()
                if stripped.startswith("$ "):
                    stripped = stripped[2:]
                if first is None:
                    first = n
                logical += stripped
                if logical.endswith("\\"):
                    logical = logical[:-1] + " "
                    continue
                cmd, at = logical, first
                logical, first = "", None
                if "salsa" not in cmd:
                    continue
                try:
                    segs = list(segments(cmd))
                except ValueError as e:
                    problem(f"{rel(doc)}:{at}: can't read the command ({e}): {cmd}")
                    continue
                for seg in segs:
                    words = salsa_words(seg)
                    if not words or words[0].startswith("-"):
                        continue
                    count += 1
                    path = [words[0]]
                    h = help_of(path)
                    if h is None:
                        problem(f"{rel(doc)}:{at}: salsa {words[0]} isn't a salsa command")
                        continue
                    # Down the subcommands, as deep as they go (`salsa target key add`).
                    bad = False
                    while subs := subcommands(h):
                        if len(words) > len(path) and words[len(path)] in subs:
                            path.append(words[len(path)])
                            h = help_of(path)
                            if h is None:
                                problem(f"{rel(doc)}:{at}: `salsa {' '.join(path)} --help` failed")
                                bad = True
                                break
                        else:
                            problem(f"{rel(doc)}:{at}: salsa {' '.join(path)} needs one of {', '.join(subs)}: {cmd}")
                            bad = True
                            break
                    if bad:
                        continue
                    for w in words[len(path):]:
                        if not w.startswith("--") or w == "--":
                            continue
                        flag = w.split("=", 1)[0]
                        if not re.search(r"(?<![\w-])" + re.escape(flag) + r"(?![\w-])", h):
                            problem(f"{rel(doc)}:{at}: `salsa {' '.join(path)}` has no {flag}: {cmd}")
    return count


def check_web_root():
    docs = [README, HOMELAB, *REFERENCE] + sorted((ROOT / "docs" / "guides").glob("*.md"))
    for doc in docs:
        text = read(doc) or ""
        for n, line in enumerate(text.splitlines(), 1):
            if "salsa serve" in line and "--web-root" in line:
                problem(f"{rel(doc)}:{n}: salsa serve with --web-root: the binary carries its web client")


def main():
    if not os.access(SALSA, os.X_OK):
        print(f"FAIL: {SALSA} isn't an executable salsa (the build.release check builds it)", file=sys.stderr)
        sys.exit(1)
    check_structure()
    links = check_links()
    commands = check_commands()
    check_web_root()
    # A count of none is a doc that moved or a fence this stopped reading, not a doc with no fault.
    if not links:
        problem("the guides have no relative link to check")
    if not commands:
        problem("the guides have no salsa command in a fenced block to check")
    if problems:
        for p in problems:
            print(f"FAIL: {p}", file=sys.stderr)
        sys.exit(1)
    print("ok: the guides have their headings and terms; README.md's Documentation links them")
    print(f"ok: {links} relative links resolve")
    print(f"ok: {commands} salsa commands in the guides are real, with real flags")
    print("ok: no salsa serve line passes --web-root")


if __name__ == "__main__":
    main()
