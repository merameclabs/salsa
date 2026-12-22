"""Vendor key names as Salsa's.

`salsa_key(name)`: the name lowercased, through `KEYS`, else as given (Salsa refuses a name it
doesn't know, and says so). `chord(names)`: the keys of one chord joined with `+`, a `+` key as
`plus`.
"""

from __future__ import annotations

from collections.abc import Iterable

KEYS: dict[str, str] = {
    "arrowleft": "left",
    "arrowright": "right",
    "arrowup": "up",
    "arrowdown": "down",
    "option": "alt",
    "control_l": "ctrl",
    "control_r": "ctrl",
    "shift_l": "shift",
    "shift_r": "shift",
    "alt_l": "alt",
    "alt_r": "alt",
    "super_l": "super",
    "super_r": "super",
    "meta_l": "meta",
    "meta_r": "meta",
    "kp_enter": "return",
    "minus": "-",
    "equal": "=",
    "period": ".",
    "comma": ",",
    "slash": "/",
    "backslash": "\\",
    "semicolon": ";",
    "apostrophe": "'",
    "grave": "`",
    "bracketleft": "[",
    "bracketright": "]",
}


def salsa_key(name: str) -> str:
    """One key's Salsa name. A single character keeps its case (`A` types a capital)."""
    if name == "+":
        return "plus"
    if len(name) == 1:
        return name
    return KEYS.get(name.lower(), name)


def chord(names: Iterable[str]) -> str:
    """The keys of one chord, pressed together, as Salsa's `key {keys}`."""
    return "+".join(salsa_key(n) for n in names)


def split_chord(text: str) -> list[str]:
    """A vendor's `ctrl+s` or `ctrl+shift++` as its key names: `+` separates, and a `+` key is the
    one an empty part leaves."""
    parts = text.split("+")
    out: list[str] = []
    i = 0
    while i < len(parts):
        part = parts[i]
        if part == "":
            # `a++` or a lone `+`: the empty parts stand for a `+` key.
            out.append("+")
            i += 2
            continue
        out.append(part)
        i += 1
    return out
