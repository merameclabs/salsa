"""`ssh-keygen -L` of one OpenSSH certificate (`ALGO BASE64 [COMMENT]`, the first argument), as one
JSON object:

    {"algorithm", "type": "user" | "host", "key_type", "public_key", "ca_type", "ca", "key_id",
     "serial", "valid_s", "principals", "critical_options", "extensions"}

`public_key` and `ca` are `SHA256:` fingerprints. `valid_s` is valid-before minus valid-after:
`ssh-keygen -L` prints both in local time, so only their difference is compared.
"""

import datetime
import json
import re
import subprocess
import sys

line = sys.argv[1].strip()
out = subprocess.run(["ssh-keygen", "-L", "-f", "-"], input=line + "\n", capture_output=True, text=True,
                     check=True).stdout

fields: dict[str, str] = {}
lists: dict[str, list[str]] = {}
current = None
for raw in out.splitlines()[1:]:
    m = re.match(r"^ {8}([A-Za-z ]+):\s*(.*)$", raw)
    if m:
        current = m.group(1)
        fields[current] = m.group(2).strip()
        lists[current] = []
        continue
    if current and raw.startswith(" " * 16) and raw.strip():
        lists[current].append(raw.strip())


def listed(name: str) -> list[str]:
    if fields.get(name, "") == "(none)":
        return []
    return lists.get(name, [])


def need(pattern: str, text: str) -> re.Match:
    m = re.match(pattern, text)
    if not m:
        sys.exit(f"unexpected ssh-keygen -L output: {text!r}")
    return m


m = need(r"^(\S+) (user|host) certificate$", fields.get("Type", ""))
algorithm, kind = m.group(1), m.group(2)
key_type, public_key = fields["Public key"].split()[:2]
ca_type, ca = fields["Signing CA"].split()[:2]
key_id = fields["Key ID"]
if key_id.startswith('"') and key_id.endswith('"'):
    key_id = key_id[1:-1]
valid = need(r"^from (\S+) to (\S+)$", fields.get("Valid", ""))
start = datetime.datetime.fromisoformat(valid.group(1))
end = datetime.datetime.fromisoformat(valid.group(2))
# Options and extensions print as `name` or `name UNKNOWN OPTION …`: keep the name.
print(json.dumps({
    "algorithm": algorithm,
    "type": kind,
    "key_type": key_type,
    "public_key": public_key,
    "ca_type": ca_type,
    "ca": ca,
    "key_id": key_id,
    "serial": int(fields["Serial"]),
    "valid_s": int((end - start).total_seconds()),
    "principals": listed("Principals"),
    "critical_options": [o.split()[0] for o in listed("Critical Options")],
    "extensions": [e.split()[0] for e in listed("Extensions")],
}))
