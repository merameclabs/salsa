"""The lines of a `salsa serve` log (the first argument) whose message is the second argument, as
JSON lines: `{"t": UNIX_SECONDS, FIELD: VALUE, …}`.

tracing's default format is `2026-11-05T15:40:54.123456Z  INFO span{…}: target: MESSAGE k=v k="v" …`.
Fields come from the line's spans and its own fields; a quoted value is unquoted. Numbers stay
strings, except `serial`, and `renewal`, which becomes a boolean.
"""

import datetime
import json
import re
import sys

path, message = sys.argv[1], sys.argv[2]
field = re.compile(r'(\w+)=("(?:[^"\\]|\\.)*"|[^\s{}]+)')
stamp = re.compile(r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?)Z\s")
with open(path, errors="replace") as f:
    for line in f:
        m = stamp.match(line)
        if not m or not re.search(r"(^|[\s:])" + re.escape(message) + r"(\s|$)", line):
            continue
        t = datetime.datetime.fromisoformat(m.group(1)).replace(tzinfo=datetime.timezone.utc).timestamp()
        out: dict = {"t": t}
        for k, v in field.findall(line):
            if v.startswith('"'):
                v = json.loads(v)
            out[k] = v
        if "serial" in out:
            out["serial"] = int(out["serial"])
        if "renewal" in out:
            out["renewal"] = out["renewal"] == "true"
        print(json.dumps(out))
