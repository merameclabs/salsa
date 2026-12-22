#!/usr/bin/env python3
"""Gate 17's helpers for its checks: the anchor log, recordings' segment hashes, the audit log in
salsa.db, and the anchoring bench. Each check re-derives what it checks from the format's rules,
independently of Salsa's own code: the signed message, RFC 9162's Merkle tree, and Ed25519 (RFC
8032's reference algorithm; the dev shell's Python has no crypto library). Run with `python3 -I`.

    anchor.py check-log STATE       STATE/anchors/anchors.jsonl against every anchor-log rule,
                                    signatures included, with the key derived from
                                    STATE/keys/anchor.key. Prints {"anchors", "last_seq", "kid",
                                    "newest": {ID: [ANCHOR, INDEX, SEGMENT]}, "audit_seq",
                                    "audit_hash", "sizes"}; exits 1 naming what breaks
    anchor.py kid STATE             the anchor key's id, derived from STATE/keys/anchor.key
    anchor.py same LOCAL WITNESS [--all]   every line of the witness file is an anchor object equal
                                    to the local log's anchor with its seq, seqs run 1..K with
                                    identical repeats allowed, and with --all K is the local last.
                                    Prints {"local", "witness", "repeats"}
    anchor.py seghashes FILE        the SHA-256 of each whole segment of a recording, in file order,
                                    as a JSON list of hex strings, after checking each one's index
                                    and prev (the chain); exits 1 if the chain breaks
    anchor.py proofs STATE ID VERIFY_JSON   the inclusion proofs `salsa recording verify ID --json`
                                    printed: one per leaf of ID in the log, oldest first, each one
                                    proving its leaf against its anchor's root (RFC 9162), naming
                                    the segment hash the recording's file has at its index; and
                                    anchored_segments and anchor follow the newest. Prints {"proofs"}
    anchor.py db-copy FROM TO       copies a SQLite database with SQLite's backup API (its WAL
                                    included): a backup before a tamper, and the restore after
    anchor.py audit-check DB        the audit table against the audit rules. Prints {"entries",
                                    "last_seq", "last_hash"}
    anchor.py audit-entries DB      every entry, parsed, one JSON line each, oldest first
    anchor.py audit-tamper DB OP SEQ   edit (a character of entry SEQ's subject, hashes kept),
                                    rewrite (entry SEQ's subject changed, and every hash from SEQ on
                                    recomputed, as an attacker who knows the rules would), cut
                                    (every entry after SEQ deleted)
    anchor.py bench-poll URL OUT SECONDS SID...   polls each session's dev recording endpoint every
                                    50 ms until all are gone (404) or SECONDS pass; writes
                                    {"sid", "t_ms", "segments"} to OUT whenever a count grows
    anchor.py bench-stats DURABLE ANCHORS RECEIVED   the bench's JSON: when each durable segment
                                    was first held by an anchor, and when the webhook got each anchor
"""

import base64
import hashlib
import json
import os
import sqlite3
import ssl
import struct
import sys
import time
import http.client
from typing import NoReturn

ANCHOR_KEYS = ["v", "seq", "time_ms", "prev", "root", "size", "audit_seq", "audit_hash", "kid", "sig"]
LEAF_KEYS = ["recording", "index", "segment"]
ENTRY_KEYS = ["seq", "at", "actor", "action", "subject", "detail", "prev"]
PREFIX = b"salsa-anchor\x00"
MESSAGE_LEN = 138
ZERO = "0" * 64


def die(msg) -> NoReturn:
    sys.exit(f"anchor.py: {msg}")


# --- Ed25519, RFC 8032 section 6 ---------------------------------------------------------------

P = 2**255 - 19
Q = 2**252 + 27742317777372353535851937790883648493
D = -121665 * pow(121666, P - 2, P) % P
SQRT_M1 = pow(2, (P - 1) // 4, P)


def _add(a, b):
    x = (a[1] - a[0]) * (b[1] - b[0]) % P
    y = (a[1] + a[0]) * (b[1] + b[0]) % P
    c = 2 * a[3] * b[3] * D % P
    d = 2 * a[2] * b[2] % P
    e, f, g, h = y - x, d - c, d + c, y + x
    return (e * f, g * h, f * g, e * h)


def _mul(s, pt):
    acc = (0, 1, 1, 0)
    while s > 0:
        if s & 1:
            acc = _add(acc, pt)
        pt = _add(pt, pt)
        s >>= 1
    return acc


def _equal(a, b):
    return (a[0] * b[2] - b[0] * a[2]) % P == 0 and (a[1] * b[2] - b[1] * a[2]) % P == 0


def _recover_x(y, sign):
    if y >= P:
        return None
    x2 = (y * y - 1) * pow(D * y * y + 1, P - 2, P)
    if x2 == 0:
        return None if sign else 0
    x = pow(x2, (P + 3) // 8, P)
    if (x * x - x2) % P != 0:
        x = x * SQRT_M1 % P
    if (x * x - x2) % P != 0:
        return None
    if (x & 1) != sign:
        x = P - x
    return x


_GY = 4 * pow(5, P - 2, P) % P
_GX = _recover_x(_GY, 0)
assert _GX is not None
G = (_GX, _GY, 1, _GX * _GY % P)


def _compress(pt):
    zi = pow(pt[2], P - 2, P)
    x, y = pt[0] * zi % P, pt[1] * zi % P
    return int.to_bytes(y | ((x & 1) << 255), 32, "little")


def _decompress(s):
    y = int.from_bytes(s, "little")
    sign = y >> 255
    y &= (1 << 255) - 1
    x = _recover_x(y, sign)
    return None if x is None else (x, y, 1, x * y % P)


def public_key(seed):
    h = hashlib.sha512(seed).digest()
    a = int.from_bytes(h[:32], "little")
    a &= (1 << 254) - 8
    a |= 1 << 254
    return _compress(_mul(a, G))


def verify(public, msg, sig):
    if len(public) != 32 or len(sig) != 64:
        return False
    a, r = _decompress(public), _decompress(sig[:32])
    if a is None or r is None:
        return False
    s = int.from_bytes(sig[32:], "little")
    if s >= Q:
        return False
    h = int.from_bytes(hashlib.sha512(sig[:32] + public + msg).digest(), "little") % Q
    return _equal(_mul(s, G), _add(r, _mul(h, a)))


# --- Merkle trees, RFC 9162 section 2.1 --------------------------------------------------------


def sha256(b):
    return hashlib.sha256(b).digest()


def leaf_hash(recording, index, segment_hex):
    return sha256(b"\x00" + recording.encode() + struct.pack(">Q", index) + bytes.fromhex(segment_hex))


def mth(hashes):
    n = len(hashes)
    if n == 0:
        return sha256(b"")
    if n == 1:
        return hashes[0]
    k = 1
    while k * 2 < n:
        k *= 2
    return sha256(b"\x01" + mth(hashes[:k]) + mth(hashes[k:]))


def path(m, hashes):
    n = len(hashes)
    if n <= 1:
        return []
    k = 1
    while k * 2 < n:
        k *= 2
    if m < k:
        return path(m, hashes[:k]) + [mth(hashes[k:])]
    return path(m - k, hashes[k:]) + [mth(hashes[:k])]


def proves(leaf, index, size, proof, root):
    if index >= size:
        return False
    fn, sn, r = index, size - 1, leaf
    for p in proof:
        if sn == 0:
            return False
        if fn & 1 or fn == sn:
            r = sha256(b"\x01" + p + r)
            if not fn & 1:
                while not (fn & 1 or fn == 0):
                    fn >>= 1
                    sn >>= 1
        else:
            r = sha256(b"\x01" + r + p)
        fn >>= 1
        sn >>= 1
    return sn == 0 and r == root


# --- anchors -----------------------------------------------------------------------------------


def message(a):
    m = (PREFIX + bytes([a["v"]]) + struct.pack(">QQ", a["seq"], a["time_ms"]) + bytes.fromhex(a["prev"])
         + bytes.fromhex(a["root"]) + struct.pack(">IQ", a["size"], a["audit_seq"]) + bytes.fromhex(a["audit_hash"]))
    assert len(m) == MESSAGE_LEN, len(m)
    return m


def b64url(s):
    return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))


def read_seed(state):
    path_ = os.path.join(state, "keys", "anchor.key")
    try:
        text = open(path_, "rb").read()
    except OSError as e:
        die(f"{path_}: {e}")
    if not text.endswith(b"\n") or len(text) != 44:
        die(f"{path_} isn't one line of 43 base64url characters")
    seed = b64url(text[:-1].decode())
    if len(seed) != 32:
        die(f"{path_} doesn't hold 32 bytes")
    return seed


def kid_of(public):
    return "ak-" + sha256(public)[:8].hex()


def hex64(v):
    return isinstance(v, str) and len(v) == 64 and all(c in "0123456789abcdef" for c in v)


def uint(v):
    return isinstance(v, int) and not isinstance(v, bool) and v >= 0


def valid_id(s):
    return isinstance(s, str) and len(s) == 26 and s.startswith("s-") and all(c in "0123456789abcdef" for c in s[2:])


def check_anchor(a, where):
    if not isinstance(a, dict) or list(a.keys()) != ANCHOR_KEYS:
        die(f"{where}: an anchor's keys must be exactly {ANCHOR_KEYS}, in order: {a!r:.300}")
    if a["v"] != 1:
        die(f"{where}: v is {a['v']!r}, not 1")
    for k in ("seq", "time_ms", "size", "audit_seq"):
        if not uint(a[k]):
            die(f"{where}: {k} is {a[k]!r}, not an unsigned integer")
    for k in ("prev", "root", "audit_hash"):
        if not hex64(a[k]):
            die(f"{where}: {k} isn't 64 lowercase hex digits: {a[k]!r}")
    if not (isinstance(a["sig"], str) and len(a["sig"]) == 86):
        die(f"{where}: sig isn't 86 base64url characters: {a['sig']!r}")
    if (a["audit_seq"] == 0) != (a["audit_hash"] == ZERO):
        die(f"{where}: audit_seq {a['audit_seq']} with audit_hash {a['audit_hash']}")


def load_log(path_):
    try:
        data = open(path_, "rb").read()
    except OSError as e:
        die(f"{path_}: {e}")
    if data and not data.endswith(b"\n"):
        die(f"{path_} ends inside a line")
    return [json.loads(line) for line in data.decode().split("\n") if line]


def cmd_check_log(state):
    public = public_key(read_seed(state))
    kid = kid_of(public)
    lines = load_log(os.path.join(state, "anchors", "anchors.jsonl"))
    if not lines:
        die("the anchor log is empty")
    prev, newest, last_audit, sizes = ZERO, {}, (0, ZERO), []
    for n, line in enumerate(lines, 1):
        where = f"line {n}"
        if not isinstance(line, dict) or list(line.keys()) != ["anchor", "leaves"]:
            die(f"{where}: a line's keys must be exactly anchor and leaves: {line!r:.300}")
        a, leaves = line["anchor"], line["leaves"]
        check_anchor(a, where)
        where = f"anchor {a['seq']}"
        if a["seq"] != n:
            die(f"{where}: on line {n}; seqs run 1, 2, ...")
        if a["prev"] != prev:
            die(f"{where}: prev {a['prev']} isn't the SHA-256 of anchor {n - 1}'s message ({prev})")
        if a["kid"] != kid:
            die(f"{where}: kid {a['kid']}, but the anchor key's is {kid}")
        msg = message(a)
        if not verify(public, msg, b64url(a["sig"])):
            die(f"{where}: the signature doesn't verify")
        if not isinstance(leaves, list) or len(leaves) != a["size"]:
            die(f"{where}: size {a['size']}, but {len(leaves) if isinstance(leaves, list) else leaves!r} leaves")
        ids = []
        for leaf in leaves:
            if not isinstance(leaf, dict) or list(leaf.keys()) != LEAF_KEYS:
                die(f"{where}: a leaf's keys must be exactly {LEAF_KEYS}: {leaf!r:.200}")
            if not (valid_id(leaf["recording"]) and uint(leaf["index"]) and hex64(leaf["segment"])):
                die(f"{where}: a bad leaf {leaf!r:.200}")
            ids.append(leaf["recording"])
        if ids != sorted(ids) or len(set(ids)) != len(ids):
            die(f"{where}: leaves aren't sorted by recording, one each: {ids}")
        if a["size"] == 0 and a["audit_seq"] == last_audit[0]:
            die(f"{where}: holds nothing new (no leaf, and the audit head didn't move)")
        root = mth([leaf_hash(x["recording"], x["index"], x["segment"]) for x in leaves])
        if root.hex() != a["root"]:
            die(f"{where}: root {a['root']} isn't the Merkle tree hash of its leaves ({root.hex()})")
        hashes = [leaf_hash(x["recording"], x["index"], x["segment"]) for x in leaves]
        for i, x in enumerate(leaves):
            if not proves(hashes[i], i, len(hashes), path(i, hashes), root):
                die(f"{where}: leaf {i}'s inclusion proof doesn't verify (the checker's own Merkle code)")
            old = newest.get(x["recording"])
            if old is not None and x["index"] <= old[1]:
                die(f"{where}: {x['recording']}'s index {x['index']} isn't past anchor {old[0]}'s {old[1]}")
            newest[x["recording"]] = [a["seq"], x["index"], x["segment"]]
        if a["audit_seq"] < last_audit[0]:
            die(f"{where}: audit_seq went back from {last_audit[0]} to {a['audit_seq']}")
        if a["audit_seq"] == last_audit[0] and a["audit_hash"] != last_audit[1]:
            die(f"{where}: audit entry {a['audit_seq']} has another hash than in the anchor before")
        last_audit = (a["audit_seq"], a["audit_hash"])
        sizes.append(a["size"])
        prev = sha256(msg).hex()
    print(json.dumps({"anchors": len(lines), "last_seq": len(lines), "kid": kid, "newest": newest,
                      "audit_seq": last_audit[0], "audit_hash": last_audit[1], "sizes": sizes}))


def cmd_kid(state):
    print(kid_of(public_key(read_seed(state))))


def cmd_same(local_path, witness_path, need_all):
    local = {line["anchor"]["seq"]: line["anchor"] for line in load_log(local_path)}
    seen, repeats, expect = {}, 0, 1
    for n, a in enumerate(load_log(witness_path), 1):
        where = f"{witness_path} line {n}"
        check_anchor(a, where)
        s = a["seq"]
        if s in seen:
            if seen[s] != a:
                die(f"{where}: two different anchors numbered {s}")
            repeats += 1
            continue
        if s != expect:
            die(f"{where}: anchor {s}, but the witness's next should be {expect}")
        if s not in local:
            die(f"{where}: the witness holds anchor {s}, which the local log lacks")
        if local[s] != a:
            die(f"{where}: anchor {s} differs from the local log's")
        seen[s] = a
        expect += 1
    if need_all and len(seen) != len(local):
        die(f"the witness holds {len(seen)} anchors; the local log has {len(local)}")
    print(json.dumps({"local": len(local), "witness": len(seen), "repeats": repeats}))


def cmd_seghashes(path_):
    data = open(path_, "rb").read()
    if data[:8] != b"SALSAREC":
        die(f"{path_} doesn't start with SALSAREC")
    (hlen,) = struct.unpack(">I", data[10:14])
    pos = 14 + hlen
    prev, out = sha256(data[:pos]), []
    while len(data) - pos >= 4:
        (n,) = struct.unpack(">I", data[pos:pos + 4])
        if len(data) - pos - 4 < n:
            break
        seg = data[pos:pos + 4 + n]
        (index,) = struct.unpack(">Q", seg[4:12])
        if index != len(out) or seg[12:44] != prev:
            die(f"{path_}: segment {len(out)} doesn't continue the chain")
        prev = sha256(seg)
        out.append(prev.hex())
        pos += 4 + n
    print(json.dumps(out))


def file_seghashes(path_):
    data = open(path_, "rb").read()
    (hlen,) = struct.unpack(">I", data[10:14])
    pos, out = 14 + hlen, []
    while len(data) - pos >= 4:
        (n,) = struct.unpack(">I", data[pos:pos + 4])
        if len(data) - pos - 4 < n:
            break
        out.append(sha256(data[pos:pos + 4 + n]).hex())
        pos += 4 + n
    return out


def cmd_proofs(state, rid, verify_path):
    v = json.load(open(verify_path))
    lines = {line["anchor"]["seq"]: line for line in load_log(os.path.join(state, "anchors", "anchors.jsonl"))}
    want = [(s, i) for s, line in sorted(lines.items()) for i, x in enumerate(line["leaves"]) if x["recording"] == rid]
    proofs = v.get("proofs")
    if not isinstance(proofs, list) or len(proofs) != len(want):
        die(f"verify printed {proofs!r:.200} as proofs; the log has {len(want)} leaves of {rid}")
    segs = file_seghashes(os.path.join(state, "spool", rid + ".rec"))
    for p, (seq, i) in zip(proofs, want):
        if not isinstance(p, dict) or list(p.keys()) != ["anchor", "index", "segment", "leaf", "size", "path"]:
            die(f"a proof's keys must be exactly anchor, index, segment, leaf, size, path: {p!r:.200}")
        a, leaf = lines[seq]["anchor"], lines[seq]["leaves"][i]
        if (p["anchor"], p["leaf"], p["size"]) != (seq, i, a["size"]):
            die(f"proof {p!r:.200}: want anchor {seq}, leaf {i}, size {a['size']}")
        if (p["index"], p["segment"]) != (leaf["index"], leaf["segment"]):
            die(f"proof {p!r:.200}: the log's leaf is {leaf}")
        if p["index"] >= len(segs) or segs[p["index"]] != p["segment"]:
            die(f"proof {p!r:.200}: the file's segment {p['index']} doesn't hash to it")
        path_ = [bytes.fromhex(x) for x in p["path"]]
        if not proves(leaf_hash(rid, p["index"], p["segment"]), i, a["size"], path_, bytes.fromhex(a["root"])):
            die(f"proof {p!r:.200} doesn't prove its leaf against anchor {seq}'s root")
    newest = proofs[-1] if proofs else None
    if v.get("anchored_segments") != (newest["index"] + 1 if newest else 0) or v.get("anchor") != (
            newest["anchor"] if newest else None):
        die(f"anchored_segments {v.get('anchored_segments')} and anchor {v.get('anchor')} don't follow the newest proof")
    print(json.dumps({"proofs": len(proofs)}))


def cmd_db_copy(src, dst):
    a, b = sqlite3.connect(src), sqlite3.connect(dst)
    a.backup(b)
    a.close()
    b.close()


def entries(db):
    c = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    rows = c.execute("SELECT seq, entry, hash FROM audit ORDER BY seq").fetchall()
    c.close()
    return rows


def cmd_audit_check(db):
    rows = entries(db)
    prev = ZERO
    for i, (seq, text, h) in enumerate(rows, 1):
        where = f"audit entry {seq}"
        if seq != i:
            die(f"{where}: on row {i}; seqs run 1, 2, ...")
        e = json.loads(text)
        if list(e.keys()) != ENTRY_KEYS:
            die(f"{where}: keys {list(e.keys())}, want exactly {ENTRY_KEYS}")
        if e["seq"] != seq or e["prev"] != prev or not isinstance(e["detail"], dict):
            die(f"{where}: seq {e['seq']}, prev {e['prev']}, detail {e['detail']!r:.100}; want {seq}, {prev}, an object")
        if text != json.dumps(e, separators=(",", ":"), ensure_ascii=False):
            die(f"{where}: the entry isn't compact JSON: {text[:200]}")
        if bytes(h) != sha256(text.encode()):
            die(f"{where}: its hash isn't the SHA-256 of its text")
        prev = bytes(h).hex()
    print(json.dumps({"entries": len(rows), "last_seq": len(rows), "last_hash": prev}))


def cmd_audit_entries(db):
    for _, text, _ in entries(db):
        print(json.dumps(json.loads(text)))


def cmd_audit_tamper(db, op, seq):
    c = sqlite3.connect(db)
    rows = c.execute("SELECT seq, entry, hash FROM audit WHERE seq >= ? ORDER BY seq", (seq,)).fetchall()
    if not rows or rows[0][0] != seq:
        die(f"{db} has no audit entry {seq}")
    if op == "cut":
        c.execute("DELETE FROM audit WHERE seq > ?", (seq,))
    elif op in ("edit", "rewrite"):
        e = json.loads(rows[0][1])
        e["subject"] = "x" + e["subject"][1:] if not e["subject"].startswith("x") else "y" + e["subject"][1:]
        text = json.dumps(e, separators=(",", ":"), ensure_ascii=False)
        if op == "edit":
            c.execute("UPDATE audit SET entry = ? WHERE seq = ?", (text, seq))
        else:
            h = sha256(text.encode())
            c.execute("UPDATE audit SET entry = ?, hash = ? WHERE seq = ?", (text, h, seq))
            for s, t, _ in rows[1:]:
                e = json.loads(t)
                e["prev"] = h.hex()
                text = json.dumps(e, separators=(",", ":"), ensure_ascii=False)
                h = sha256(text.encode())
                c.execute("UPDATE audit SET entry = ?, hash = ? WHERE seq = ?", (text, h, s))
    else:
        die(f"unknown audit-tamper op {op}")
    c.commit()
    c.close()


def cmd_bench_poll(url, out, seconds, sids):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    host = url.split("://", 1)[1].rstrip("/")
    conn = http.client.HTTPSConnection(host, context=ctx, timeout=5)
    seen, gone = {s: -1 for s in sids}, set()
    end = time.monotonic() + seconds
    with open(out, "w") as f:
        while len(gone) < len(sids) and time.monotonic() < end:
            for s in sids:
                if s in gone:
                    continue
                try:
                    conn.request("GET", f"/api/dev/sessions/{s}/recording")
                    r = conn.getresponse()
                    body = r.read()
                except (OSError, http.client.HTTPException):
                    conn.close()
                    conn = http.client.HTTPSConnection(host, context=ctx, timeout=5)
                    continue
                t = time.time() * 1000  # wall clock: held against the anchors' time_ms, which are on it
                if r.status == 404:
                    gone.add(s)
                    continue
                if r.status != 200:
                    die(f"the dev recording endpoint of {s} answered {r.status}: {body[:200]!r}")
                n = json.loads(body)["segments"]
                if n > seen[s]:
                    seen[s] = n
                    f.write(json.dumps({"sid": s, "t_ms": t, "segments": n}) + "\n")
                    f.flush()
            time.sleep(0.05)
    if len(gone) < len(sids):
        die(f"sessions still running after {seconds} s: {sorted(set(sids) - gone)}")


def stats(xs):
    xs = sorted(xs)
    if not xs:
        return {"n": 0, "p50": None, "p95": None, "max": None}

    def rank(p):
        return xs[max(0, -(-len(xs) * p // 100) - 1)]

    return {"n": len(xs), "p50": round(rank(50), 1), "p95": round(rank(95), 1), "max": round(xs[-1], 1)}


def cmd_bench_stats(durable_path, anchors_path, received_path):
    durable = {}  # (sid, segment) -> when the poll first saw it durable
    for line in open(durable_path):
        d = json.loads(line)
        for k in range(d["segments"]):
            durable.setdefault((d["sid"], k), d["t_ms"])
    covered, anchor_delay, times = {}, [], {}
    for line in load_log(anchors_path):
        a = line["anchor"]
        times[a["seq"]] = a["time_ms"]
        for leaf in line["leaves"]:
            sid = leaf["recording"]
            for k in range(covered.get(sid, -1) + 1, leaf["index"] + 1):
                if (sid, k) in durable:
                    anchor_delay.append(max(0.0, a["time_ms"] - durable[(sid, k)]))
            covered[sid] = max(covered.get(sid, -1), leaf["index"])
    unanchored = sum(1 for (sid, k) in durable if k > covered.get(sid, -1))
    witness_delay, got = [], set()
    for line in open(received_path):
        r = json.loads(line)
        if r["seq"] in times and r["seq"] not in got:
            got.add(r["seq"])
            witness_delay.append(max(0.0, r["received_ms"] - times[r["seq"]]))
    print(json.dumps({"sessions": len({s for s, _ in durable}), "segments": len(durable),
                      "anchors": len(times), "unanchored": unanchored, "unwitnessed": len(times) - len(got),
                      "anchor_delay_ms": stats(anchor_delay), "witness_delay_ms": stats(witness_delay)}))


def main(argv):
    if len(argv) < 2:
        die(__doc__)
    cmd, args = argv[1], argv[2:]
    if cmd == "check-log" and len(args) == 1:
        cmd_check_log(args[0])
    elif cmd == "kid" and len(args) == 1:
        cmd_kid(args[0])
    elif cmd == "same" and len(args) in (2, 3) and args[2:] in ([], ["--all"]):
        cmd_same(args[0], args[1], args[2:] == ["--all"])
    elif cmd == "seghashes" and len(args) == 1:
        cmd_seghashes(args[0])
    elif cmd == "proofs" and len(args) == 3:
        cmd_proofs(*args)
    elif cmd == "db-copy" and len(args) == 2:
        cmd_db_copy(*args)
    elif cmd == "audit-check" and len(args) == 1:
        cmd_audit_check(args[0])
    elif cmd == "audit-entries" and len(args) == 1:
        cmd_audit_entries(args[0])
    elif cmd == "audit-tamper" and len(args) == 3:
        cmd_audit_tamper(args[0], args[1], int(args[2]))
    elif cmd == "bench-poll" and len(args) >= 4:
        cmd_bench_poll(args[0], args[1], float(args[2]), args[3:])
    elif cmd == "bench-stats" and len(args) == 3:
        cmd_bench_stats(*args)
    else:
        die(f"bad arguments: {argv[1:]}\n{__doc__}")


if __name__ == "__main__":
    main(sys.argv)
