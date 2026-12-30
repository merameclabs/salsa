//! Anchors (`README.md` is the reference): signed Merkle roots that
//! bind recordings and the audit log, hash-chained to each other, one per line of
//! `<state>/anchors/anchors.jsonl`.
//!
//! - **An anchor** ([`Anchor`]) is signed over its 138-byte [`message`](Anchor::message), whose
//!   SHA-256 is the next anchor's `prev`.
//! - **Its leaves** ([`Leaf`]) stay on the node: one per recording that has new segments, naming its
//!   newest whole segment. `root` is RFC 9162's Merkle tree hash of them ([`tree_hash`]).
//! - **Reading:** [`parse_log`] checks a log's syntax and chain (what the edge checks at start),
//!   and [`verify_log`] everything else, signatures included.
//! - **Checking against it:** [`Chain`] reads a recording's segment hashes without its key,
//!   [`check_segments`] compares them with the log's leaves, and [`compare_witness`] compares a
//!   witness's copy with the log.

use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::digest::{Context, SHA256};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde_json::{Map, Value, json};

use crate::{MAX_SEGMENT, MIN_SEGMENT, SEGMENT_FIXED, sha256, valid_id};

/// A SHA-256 hash.
pub type Hash = [u8; 32];
/// The `prev` of anchor 1, and the `audit_hash` of an empty audit log.
pub const ZERO: Hash = [0; 32];
/// The anchor format's version, `v`.
pub const ANCHOR_VERSION: u8 = 1;
/// The signed message's first bytes: `salsa-anchor` and a NUL byte. `salsa_ipc::keys` has the
/// same constant (this crate depends on no other Salsa crate), and the edge asserts they agree.
pub const ANCHOR_MESSAGE_PREFIX: &[u8; 13] = b"salsa-anchor\0";
/// The signed message's length.
pub const ANCHOR_MESSAGE_LEN: usize = 138;
/// An Ed25519 signature's length.
pub const SIGNATURE_LEN: usize = 64;
/// The `anchor` object's keys, in order.
pub const ANCHOR_KEYS: [&str; 10] = [
    "v",
    "seq",
    "time_ms",
    "prev",
    "root",
    "size",
    "audit_seq",
    "audit_hash",
    "kid",
    "sig",
];
const LINE_KEYS: [&str; 2] = ["anchor", "leaves"];
const LEAF_KEYS: [&str; 3] = ["recording", "index", "segment"];
/// A leaf's data: the recording's id (26 bytes), `index` (8) and the segment's hash (32).
pub const LEAF_DATA_LEN: usize = 66;

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 64 lowercase hex digits as a hash.
pub fn parse_hash(text: &str) -> Option<Hash> {
    let b = text.as_bytes();
    if b.len() != 64 {
        return None;
    }
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut out = ZERO;
    for (i, pair) in b.chunks(2).enumerate() {
        out[i] = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}

/// The anchor key's id: `ak-` and the first 8 bytes of the SHA-256 of its 32-byte public key, in
/// hex.
pub fn kid_of(public_key: &[u8; 32]) -> String {
    format!("ak-{}", hex(&sha256(public_key)[..8]))
}

/// One anchor: exactly what witnesses receive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub v: u8,
    pub seq: u64,
    pub time_ms: u64,
    pub prev: Hash,
    pub root: Hash,
    pub size: u32,
    pub audit_seq: u64,
    pub audit_hash: Hash,
    pub kid: String,
    /// The Ed25519 signature of [`message`](Self::message): 64 bytes.
    pub sig: Vec<u8>,
}

impl Anchor {
    /// The 138 bytes that are signed and hashed: the prefix, `v`, `seq`, `time_ms`, `prev`, `root`,
    /// `size`, `audit_seq` and `audit_hash`, big-endian. `kid` and `sig` aren't in it.
    pub fn message(&self) -> [u8; ANCHOR_MESSAGE_LEN] {
        let mut m = [0u8; ANCHOR_MESSAGE_LEN];
        let mut at = 0;
        let mut put = |bytes: &[u8]| {
            m[at..at + bytes.len()].copy_from_slice(bytes);
            at += bytes.len();
        };
        put(ANCHOR_MESSAGE_PREFIX);
        put(&[self.v]);
        put(&self.seq.to_be_bytes());
        put(&self.time_ms.to_be_bytes());
        put(&self.prev);
        put(&self.root);
        put(&self.size.to_be_bytes());
        put(&self.audit_seq.to_be_bytes());
        put(&self.audit_hash);
        debug_assert_eq!(at, ANCHOR_MESSAGE_LEN);
        m
    }

    /// The anchor's hash: the SHA-256 of its message, which the next anchor's `prev` names.
    pub fn hash(&self) -> Hash {
        sha256(&self.message())
    }

    /// Whether `sig` is the Ed25519 signature of the message under `public_key`.
    pub fn signature_verifies(&self, public_key: &[u8; 32]) -> bool {
        UnparsedPublicKey::new(&ED25519, public_key)
            .verify(&self.message(), &self.sig)
            .is_ok()
    }

    /// The anchor object, its keys in order.
    pub fn to_value(&self) -> Value {
        json!({
            "v": self.v,
            "seq": self.seq,
            "time_ms": self.time_ms,
            "prev": hex(&self.prev),
            "root": hex(&self.root),
            "size": self.size,
            "audit_seq": self.audit_seq,
            "audit_hash": hex(&self.audit_hash),
            "kid": self.kid,
            "sig": URL_SAFE_NO_PAD.encode(&self.sig),
        })
    }

    /// The anchor object as compact JSON: what a witness receives.
    pub fn to_json(&self) -> String {
        self.to_value().to_string()
    }

    /// An anchor object, with exactly an anchor's keys in order and their types.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let map = keys_in_order(value, &ANCHOR_KEYS, "the anchor")?;
        let uint = |k: &str| {
            map[k]
                .as_u64()
                .ok_or_else(|| format!("{k} isn't an unsigned integer"))
        };
        let hash = |k: &str| {
            map[k]
                .as_str()
                .and_then(parse_hash)
                .ok_or_else(|| format!("{k} isn't 64 lowercase hex digits"))
        };
        let v = uint("v")?;
        if v != u64::from(ANCHOR_VERSION) {
            return Err(format!("v is {v}, not {ANCHOR_VERSION}"));
        }
        let size = u32::try_from(uint("size")?).map_err(|_| "size is over 2^32 − 1".to_owned())?;
        let kid = map["kid"].as_str().ok_or("kid isn't a string")?.to_owned();
        let sig = map["sig"]
            .as_str()
            .filter(|s| s.len() == 86)
            .and_then(|s| URL_SAFE_NO_PAD.decode(s).ok())
            .filter(|s| s.len() == SIGNATURE_LEN)
            .ok_or("sig isn't 86 base64url characters")?;
        let anchor = Self {
            v: ANCHOR_VERSION,
            seq: uint("seq")?,
            time_ms: uint("time_ms")?,
            prev: hash("prev")?,
            root: hash("root")?,
            size,
            audit_seq: uint("audit_seq")?,
            audit_hash: hash("audit_hash")?,
            kid,
            sig,
        };
        if (anchor.audit_seq == 0) != (anchor.audit_hash == ZERO) {
            return Err(format!(
                "audit_seq {} with audit_hash {}: an empty audit log has 64 zeros, and only it",
                anchor.audit_seq,
                hex(&anchor.audit_hash)
            ));
        }
        Ok(anchor)
    }
}

/// `value` as an object with exactly `keys`, in that order.
fn keys_in_order<'a>(
    value: &'a Value,
    keys: &[&str],
    what: &str,
) -> Result<&'a Map<String, Value>, String> {
    let map = value
        .as_object()
        .ok_or_else(|| format!("{what} isn't a JSON object"))?;
    if !map.keys().map(String::as_str).eq(keys.iter().copied()) {
        return Err(format!(
            "{what}'s keys must be exactly {}, in that order",
            keys.join(", ")
        ));
    }
    Ok(map)
}

/// One leaf: a recording, the `index` of its newest whole segment, and that
/// segment's hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leaf {
    pub recording: String,
    pub index: u64,
    pub segment: Hash,
}

impl Leaf {
    /// The leaf's data: the id's 26 ASCII bytes, `index` (8 bytes) and `segment` (32 bytes).
    pub fn data(&self) -> [u8; LEAF_DATA_LEN] {
        let mut d = [0u8; LEAF_DATA_LEN];
        d[..26].copy_from_slice(self.recording.as_bytes());
        d[26..34].copy_from_slice(&self.index.to_be_bytes());
        d[34..].copy_from_slice(&self.segment);
        d
    }

    /// RFC 9162's leaf hash: SHA-256(0x00 ‖ data).
    pub fn hash(&self) -> Hash {
        leaf_hash(&self.data())
    }

    /// What anchor `anchor`, holding this leaf, holds of its recording.
    pub fn held(&self, anchor: u64) -> Held {
        Held {
            anchor,
            index: self.index,
            segment: self.segment,
        }
    }

    fn to_value(&self) -> Value {
        json!({"recording": self.recording, "index": self.index, "segment": hex(&self.segment)})
    }

    fn from_value(value: &Value) -> Result<Self, String> {
        let map = keys_in_order(value, &LEAF_KEYS, "a leaf")?;
        let recording = map["recording"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or("a leaf's recording isn't a recording's id")?
            .to_owned();
        Ok(Self {
            recording,
            index: map["index"]
                .as_u64()
                .ok_or("a leaf's index isn't an unsigned integer")?,
            segment: map["segment"]
                .as_str()
                .and_then(parse_hash)
                .ok_or("a leaf's segment isn't 64 lowercase hex digits")?,
        })
    }
}

/// One line of the anchor log: the anchor, and its leaves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub anchor: Anchor,
    pub leaves: Vec<Leaf>,
}

impl Line {
    /// The anchor after `prev` (`None` for a log's first) holding `leaves`, which this sorts by
    /// recording, and the audit head; unsigned, its `kid` and `sig` empty until the anchor key
    /// signs its [`message`](Anchor::message).
    pub fn unsigned(
        prev: Option<&Anchor>,
        time_ms: u64,
        mut leaves: Vec<Leaf>,
        audit_seq: u64,
        audit_hash: Hash,
    ) -> Self {
        leaves.sort_by(|a, b| a.recording.cmp(&b.recording));
        let anchor = Anchor {
            v: ANCHOR_VERSION,
            seq: prev.map_or(1, |p| p.seq + 1),
            time_ms,
            prev: prev.map_or(ZERO, Anchor::hash),
            root: leaves_root(&leaves),
            size: leaves.len() as u32,
            audit_seq,
            audit_hash,
            kid: String::new(),
            sig: Vec::new(),
        };
        Self { anchor, leaves }
    }

    /// The line as the log stores it: compact JSON, then `\n`.
    pub fn to_line(&self) -> String {
        let leaves: Vec<Value> = self.leaves.iter().map(Leaf::to_value).collect();
        let mut text = json!({"anchor": self.anchor.to_value(), "leaves": leaves}).to_string();
        text.push('\n');
        text
    }

    /// A line's text, without its `\n`.
    pub fn parse(text: &[u8]) -> Result<Self, String> {
        let value: Value =
            serde_json::from_slice(text).map_err(|e| format!("it isn't JSON: {e}"))?;
        let map = keys_in_order(&value, &LINE_KEYS, "the line")?;
        let anchor = Anchor::from_value(&map["anchor"])?;
        let leaves = map["leaves"]
            .as_array()
            .ok_or("leaves isn't a list")?
            .iter()
            .map(Leaf::from_value)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { anchor, leaves })
    }
}

// --- RFC 9162's Merkle tree (§2.1) ---------------------------------------------------------------

/// SHA-256(0x00 ‖ data).
pub fn leaf_hash(data: &[u8]) -> Hash {
    let mut c = Context::new(&SHA256);
    c.update(&[0]);
    c.update(data);
    finish(c)
}

fn node_hash(left: &Hash, right: &Hash) -> Hash {
    let mut c = Context::new(&SHA256);
    c.update(&[1]);
    c.update(left);
    c.update(right);
    finish(c)
}

fn finish(c: Context) -> Hash {
    c.finish().as_ref().try_into().expect("SHA-256 is 32 bytes")
}

/// The largest power of two below `n` (n ≥ 2).
fn split(n: usize) -> usize {
    let mut k = 1;
    while k * 2 < n {
        k *= 2;
    }
    k
}

/// The Merkle tree hash of leaf hashes (§2.1.1): SHA-256 of nothing for none, the leaf's hash for
/// one, else SHA-256(0x01 ‖ left ‖ right), split at the largest power of two below n.
pub fn tree_hash(leaves: &[Hash]) -> Hash {
    match leaves.len() {
        0 => sha256(b""),
        1 => leaves[0],
        n => {
            let k = split(n);
            node_hash(&tree_hash(&leaves[..k]), &tree_hash(&leaves[k..]))
        }
    }
}

/// The audit path of leaf `m` (§2.1.3.1), from the leaf's sibling up.
pub fn audit_path(m: usize, leaves: &[Hash]) -> Vec<Hash> {
    let n = leaves.len();
    if n <= 1 || m >= n {
        return Vec::new();
    }
    let k = split(n);
    if m < k {
        let mut path = audit_path(m, &leaves[..k]);
        path.push(tree_hash(&leaves[k..]));
        path
    } else {
        let mut path = audit_path(m - k, &leaves[k..]);
        path.push(tree_hash(&leaves[..k]));
        path
    }
}

/// Whether `path` proves the leaf hash `leaf`, at `index` of a tree of `size` leaves, against
/// `root` (§2.1.3.2).
pub fn verify_path(leaf: &Hash, index: u64, size: u64, path: &[Hash], root: &Hash) -> bool {
    if index >= size {
        return false;
    }
    let (mut fn_, mut sn, mut r) = (index, size - 1, *leaf);
    for p in path {
        if sn == 0 {
            return false;
        }
        if fn_ & 1 == 1 || fn_ == sn {
            r = node_hash(p, &r);
            if fn_ & 1 == 0 {
                while fn_ & 1 == 0 && fn_ != 0 {
                    fn_ >>= 1;
                    sn >>= 1;
                }
            }
        } else {
            r = node_hash(&r, p);
        }
        fn_ >>= 1;
        sn >>= 1;
    }
    sn == 0 && r == *root
}

/// The root of an anchor's leaves.
pub fn leaves_root(leaves: &[Leaf]) -> Hash {
    tree_hash(&leaves.iter().map(Leaf::hash).collect::<Vec<_>>())
}

// --- The log -------------------------------------------------------------------------------------

/// Where an anchor log breaks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogError {
    /// Line N (from 1) doesn't parse.
    Line(usize, String),
    /// The anchor numbered N breaks a rule.
    Anchor(u64, String),
}

impl LogError {
    /// `line N: REASON` or `anchor N: REASON`.
    pub fn located(&self) -> String {
        match self {
            Self::Line(n, r) => format!("line {n}: {r}"),
            Self::Anchor(n, r) => format!("anchor {n}: {r}"),
        }
    }
}

impl std::fmt::Display for LogError {
    /// The error's message: `the anchor log: line N: REASON` or `anchor N: REASON`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Line(..) => write!(f, "the anchor log: {}", self.located()),
            Self::Anchor(..) => f.write_str(&self.located()),
        }
    }
}

impl std::error::Error for LogError {}

/// An anchor log, read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Log {
    pub lines: Vec<Line>,
    /// The bytes of a final line without `\n`, which readers ignore: a write the edge didn't
    /// finish.
    pub torn_bytes: usize,
}

impl Log {
    /// The last anchor.
    pub fn last(&self) -> Option<&Anchor> {
        self.lines.last().map(|l| &l.anchor)
    }

    /// The bytes of the whole lines: where a torn line starts.
    pub fn whole_len(data: &[u8]) -> usize {
        data.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1)
    }

    /// Each leaf naming the recording `id`, oldest first: its anchor's line, and its position
    /// among that anchor's leaves.
    pub fn leaves_of<'a>(&'a self, id: &'a str) -> impl Iterator<Item = (&'a Line, usize)> + 'a {
        self.lines.iter().filter_map(move |line| {
            line.leaves
                .binary_search_by(|l| l.recording.as_str().cmp(id))
                .ok()
                .map(|i| (line, i))
        })
    }

    /// Each recording's newest leaf.
    pub fn newest_leaves(&self) -> BTreeMap<String, Held> {
        let mut out = BTreeMap::new();
        for line in &self.lines {
            for leaf in &line.leaves {
                out.insert(leaf.recording.clone(), leaf.held(line.anchor.seq));
            }
        }
        out
    }

    /// Each recording's leaves, oldest first, in one pass over the log.
    fn held_by_recording(&self) -> BTreeMap<&str, Vec<Held>> {
        let mut out: BTreeMap<&str, Vec<Held>> = BTreeMap::new();
        for line in &self.lines {
            for leaf in &line.leaves {
                out.entry(&leaf.recording)
                    .or_default()
                    .push(leaf.held(line.anchor.seq));
            }
        }
        out
    }

    /// The inclusion proofs of each leaf of the recording `id`, oldest first.
    pub fn proofs(&self, id: &str) -> Vec<Proof> {
        self.leaves_of(id)
            .map(|(line, i)| {
                let hashes: Vec<Hash> = line.leaves.iter().map(Leaf::hash).collect();
                Proof {
                    anchor: line.anchor.seq,
                    index: line.leaves[i].index,
                    segment: line.leaves[i].segment,
                    leaf: i,
                    size: line.anchor.size,
                    path: audit_path(i, &hashes),
                }
            })
            .collect()
    }
}

/// What an anchor holds of one recording: the anchor's `seq`, and the leaf's `index` and
/// `segment`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub anchor: u64,
    pub index: u64,
    pub segment: Hash,
}

impl Held {
    /// Checks the recording's segment `index`, whose hash is `found` (`None`: the recording ends
    /// before it), against what the anchor holds: the error's message when it isn't.
    pub fn check(&self, found: Option<&Hash>) -> Result<(), String> {
        match found {
            None => Err(format!(
                "the recording ends before segment {}, which anchor {} holds",
                self.index, self.anchor
            )),
            Some(h) if *h != self.segment => Err(format!(
                "segment {} isn't the one anchor {} holds",
                self.index, self.anchor
            )),
            Some(_) => Ok(()),
        }
    }
}

/// A leaf's inclusion proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proof {
    /// The anchor's `seq`.
    pub anchor: u64,
    pub index: u64,
    pub segment: Hash,
    /// The leaf's position among the anchor's leaves.
    pub leaf: usize,
    /// The anchor's `size`.
    pub size: u32,
    pub path: Vec<Hash>,
}

impl Proof {
    /// `{"anchor", "index", "segment", "leaf", "size", "path"}`, the hashes in hex.
    pub fn to_value(&self) -> Value {
        let path: Vec<String> = self.path.iter().map(|h| hex(h)).collect();
        json!({
            "anchor": self.anchor,
            "index": self.index,
            "segment": hex(&self.segment),
            "leaf": self.leaf,
            "size": self.size,
            "path": path,
        })
    }
}

/// Reads an anchor log's bytes, checking each line's syntax only. A final line without `\n` is
/// ignored, and counted in `torn_bytes`.
pub fn parse_lines(data: &[u8]) -> Result<Log, LogError> {
    let whole = Log::whole_len(data);
    let mut log = Log {
        lines: Vec::new(),
        torn_bytes: data.len() - whole,
    };
    for (i, text) in whole_lines(&data[..whole]).enumerate() {
        log.lines
            .push(Line::parse(text).map_err(|r| LogError::Line(i + 1, r))?);
    }
    Ok(log)
}

/// Checks that the anchor on line `n` (`i` + 1) follows `prev`, the hash of the anchor before it:
/// its `seq` is `n`, and its `prev` that hash.
fn check_chain(log: &Log, i: usize, prev: &Hash) -> Result<(), LogError> {
    let (a, n) = (&log.lines[i].anchor, i + 1);
    if a.seq != n as u64 {
        let fork = if forks(log, i) {
            format!(
                "; it and the anchor on line {} both follow anchor {}, as when two servers ran on \
                 this state directory at once",
                a.seq,
                a.seq - 1
            )
        } else {
            String::new()
        };
        return Err(LogError::Anchor(
            a.seq,
            format!("it is on line {n}: anchors run 1, 2, … with no gap{fork}"),
        ));
    }
    if a.prev != *prev {
        return Err(LogError::Anchor(
            a.seq,
            if n == 1 {
                "prev isn't 64 zeros".into()
            } else {
                format!("prev isn't anchor {}'s hash", n - 1)
            },
        ));
    }
    Ok(())
}

/// Whether the anchor on line `i` + 1 is a second one that follows an earlier line's: another
/// anchor of its `seq` has that line's place, with the same `prev`. Two servers that each read the
/// log and then append leave this. It names a likely cause and clears nobody: whoever can write
/// the file can leave it too, so the log is refused all the same.
fn forks(log: &Log, i: usize) -> bool {
    let a = &log.lines[i].anchor;
    let place = (a.seq as usize).checked_sub(1).filter(|&at| at < i);
    place.is_some_and(|at| {
        let first = &log.lines[at].anchor;
        first.seq == a.seq && first.prev == a.prev && first.hash() != a.hash()
    })
}

/// Reads an anchor log's bytes, checking its syntax and its chain: each line parses,
/// `seq`s run 1, 2, … and each `prev` is the previous anchor's hash. What the edge checks at
/// start; [`verify_log`] checks everything.
pub fn parse_log(data: &[u8]) -> Result<Log, LogError> {
    let log = parse_lines(data)?;
    let mut prev = ZERO;
    for (i, line) in log.lines.iter().enumerate() {
        check_chain(&log, i, &prev)?;
        prev = line.anchor.hash();
    }
    Ok(log)
}

/// Reads and checks an anchor log's bytes by every rule ([`parse_lines`], then [`verify_log`]).
pub fn read_log(data: &[u8], public_key: &[u8; 32]) -> Result<Log, LogError> {
    let log = parse_lines(data)?;
    verify_log(&log, public_key)?;
    Ok(log)
}

/// The lines of `data`, which ends with `\n`, without their `\n`.
fn whole_lines(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split_inclusive(|&b| b == b'\n')
        .map(|l| &l[..l.len() - 1])
}

/// Checks the anchors' rules on a log's lines, anchor by anchor, each anchor's every rule before
/// the next's, so that the first error names the anchor that was changed: its `seq` and `prev`
/// follow the anchor before it; its `kid` is the anchor key's, and its signature verifies under
/// `public_key`; its `size` is the number of leaves, which are sorted by recording, one each, and
/// hash to `root`; a recording's leaves rise in `index`, `audit_seq` never falls (repeating it
/// repeats `audit_hash`), and every anchor holds something new.
pub fn verify_log(log: &Log, public_key: &[u8; 32]) -> Result<(), LogError> {
    let kid = kid_of(public_key);
    // Each recording's newest leaf, and the newest audit head, so far.
    let mut newest: BTreeMap<&str, Held> = BTreeMap::new();
    let (mut audit_seq, mut audit_hash) = (0, ZERO);
    let mut prev = ZERO;
    for (i, line) in log.lines.iter().enumerate() {
        let a = &line.anchor;
        check_chain(log, i, &prev)?;
        prev = a.hash();
        let bad = |r: String| LogError::Anchor(a.seq, r);
        if a.kid != kid {
            return Err(bad(format!("kid {}, but the anchor key's is {kid}", a.kid)));
        }
        if !a.signature_verifies(public_key) {
            return Err(bad("the signature doesn't verify".into()));
        }
        if line.leaves.len() != a.size as usize {
            return Err(bad(format!(
                "size {}, but {} leaves",
                a.size,
                line.leaves.len()
            )));
        }
        if line
            .leaves
            .windows(2)
            .any(|w| w[0].recording >= w[1].recording)
        {
            return Err(bad("its leaves aren't sorted by recording, one each".into()));
        }
        if leaves_root(&line.leaves) != a.root {
            return Err(bad("root isn't the Merkle tree hash of its leaves".into()));
        }
        for leaf in &line.leaves {
            if let Some(old) = newest.get(leaf.recording.as_str())
                && leaf.index <= old.index
            {
                return Err(bad(format!(
                    "{}'s index {} isn't past {}, which anchor {} holds",
                    leaf.recording, leaf.index, old.index, old.anchor
                )));
            }
        }
        if a.audit_seq < audit_seq {
            return Err(bad(format!(
                "audit_seq fell from {audit_seq} to {}",
                a.audit_seq
            )));
        }
        if a.audit_seq == audit_seq {
            if a.audit_hash != audit_hash {
                return Err(bad(format!(
                    "audit entry {} has another hash than the anchor before holds",
                    a.audit_seq
                )));
            }
            if line.leaves.is_empty() {
                return Err(bad(
                    "it holds nothing new: no leaf, and the audit head didn't move".into(),
                ));
            }
        }
        for leaf in &line.leaves {
            newest.insert(&leaf.recording, leaf.held(a.seq));
        }
        (audit_seq, audit_hash) = (a.audit_seq, a.audit_hash);
    }
    Ok(())
}

// --- Recordings against the log ------------------------------------------------------------------

/// Checks a recording's whole segments' hashes (in file order) against every leaf naming it:
/// each leaf's segment must be there, with its hash.
pub fn check_segments(segments: &[Hash], leaves: &[Held]) -> Result<(), String> {
    for held in leaves {
        held.check(
            usize::try_from(held.index)
                .ok()
                .and_then(|k| segments.get(k)),
        )?;
    }
    Ok(())
}

/// Each leaf of the recording `id` in the log, oldest first.
pub fn held_of(log: &Log, id: &str) -> Vec<Held> {
    log.leaves_of(id)
        .map(|(line, i)| line.leaves[i].held(line.anchor.seq))
        .collect()
}

/// What the log says of one recording that agrees with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Anchored {
    /// The newest leaf's `index` + 1, or 0.
    pub anchored_segments: u64,
    /// The newest anchor holding a leaf of it.
    pub anchor: Option<u64>,
    /// One per leaf, oldest first.
    pub proofs: Vec<Proof>,
}

/// Checks the recording `id`, whose whole segments hash to `segments` (in file order, as
/// [`Verified::segment_hashes`](crate::Verified) gives them), against every leaf of it in `log`.
pub fn check_recording(log: &Log, id: &str, segments: &[Hash]) -> Result<Anchored, String> {
    let held = held_of(log, id);
    check_segments(segments, &held)?;
    let newest = held.last();
    Ok(Anchored {
        anchored_segments: newest.map_or(0, |h| h.index + 1),
        anchor: newest.map(|h| h.anchor),
        proofs: log.proofs(id),
    })
}

/// Checks every recording the log's leaves name in the spool directory: each must
/// exist (`recording ID is missing, but anchor A holds its segment K`), chain from its header
/// through its newest anchored segment, and hold each leaf's segment. Gives how many recordings
/// the leaves name, and each error, prefixed `recording ID: `.
pub fn check_spool(spool: &std::path::Path, log: &Log) -> (usize, Vec<String>) {
    check_recordings(log, |id| {
        let path = crate::recording_path(spool, id);
        match std::fs::File::open(&path) {
            Ok(f) => Ok(Some(f)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    })
}

/// [`check_spool`]'s check of every recording `log` names, each opened by `open`: `Ok(None)` when
/// it isn't there, else its bytes, or why they can't be read. Another node's spool's recordings
/// too, read over a link.
pub fn check_recordings<R: Read + Seek>(
    log: &Log,
    mut open: impl FnMut(&str) -> Result<Option<R>, String>,
) -> (usize, Vec<String>) {
    let leaves = log.held_by_recording();
    let mut errors = Vec::new();
    for (id, held) in &leaves {
        let last = held.last().expect("a recording the log names has a leaf");
        let mut file = match open(id) {
            Ok(Some(f)) => f,
            Ok(None) => {
                errors.push(format!(
                    "recording {id} is missing, but anchor {} holds its segment {}",
                    last.anchor, last.index
                ));
                continue;
            }
            Err(e) => {
                errors.push(format!("recording {id}: {e}"));
                continue;
            }
        };
        match check_file(&mut file, id, held) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => errors.push(format!("recording {id}: {e}")),
            Err(e) => errors.push(format!("recording {id}: {e}")),
        }
    }
    (leaves.len(), errors)
}

/// Why a recording's chain can't be read without its key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChainError {
    /// The header can't be read.
    Header(String),
    /// The segment at this position doesn't continue the chain.
    Segment(u64),
}

impl std::fmt::Display for ChainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Header(r) => write!(f, "the header can't be read: {r}"),
            Self::Segment(k) => write!(f, "segment {k} doesn't continue the chain"),
        }
    }
}

/// Reads a recording's segments without its key, hashing each and checking that it continues the
/// chain: its `index` is the next, and its `prev` the hash of the segment before it (the
/// header's, for segment 0). It keeps where it is, so a live file can be read on as it grows; a
/// torn final segment is read once it is whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chain {
    /// Where the next segment starts.
    pub pos: u64,
    /// The next segment's index.
    pub next: u64,
    /// The hash of the last segment read (the header's, before any).
    pub prev: Hash,
    /// The last segment read has `last`.
    pub last: bool,
}

impl Chain {
    /// Segment `index` is the last one read, and has `last`: nothing follows it.
    pub fn is_done(&self, index: u64) -> bool {
        self.last && self.next == index + 1
    }

    /// Reads the recording `id`'s header.
    pub fn open<R: Read + Seek>(file: &mut R, id: &str) -> io::Result<Result<Self, ChainError>> {
        Ok(crate::read::header_of(file, id)?
            .map(|(_, header, _)| Self {
                pos: header.len() as u64,
                next: 0,
                prev: sha256(&header),
                last: false,
            })
            .map_err(ChainError::Header))
    }

    /// Reads on through the whole segments in the file's first `size` bytes, handing each one's
    /// index and hash to `each` until it returns false. Reading stops at a short segment, and
    /// after a `last` one.
    pub fn advance<R: Read + Seek>(
        &mut self,
        file: &mut R,
        size: u64,
        mut each: impl FnMut(u64, &Hash) -> bool,
    ) -> io::Result<Result<(), ChainError>> {
        file.seek(SeekFrom::Start(self.pos))?;
        let mut head = [0u8; 4 + SEGMENT_FIXED];
        // Allocated once a segment is whole: a tick that finds nothing new needs none.
        let mut buf = Vec::new();
        while !self.last && size.saturating_sub(self.pos) >= head.len() as u64 {
            file.read_exact(&mut head)?;
            let len = u32::from_be_bytes(head[..4].try_into().expect("4 bytes"));
            if !(MIN_SEGMENT..=MAX_SEGMENT).contains(&len) {
                return Ok(Err(ChainError::Segment(self.next)));
            }
            if size - self.pos - 4 < u64::from(len) {
                break;
            }
            let fixed = crate::read::Fixed::parse(&head[4..]);
            if fixed.index != self.next || fixed.prev != self.prev {
                return Ok(Err(ChainError::Segment(self.next)));
            }
            let mut c = Context::new(&SHA256);
            c.update(&head);
            let mut left = len as usize - SEGMENT_FIXED;
            buf.resize(64 * 1024, 0);
            while left > 0 {
                let n = left.min(buf.len());
                file.read_exact(&mut buf[..n])?;
                c.update(&buf[..n]);
                left -= n;
            }
            let hash = finish(c);
            self.pos += 4 + u64::from(len);
            self.next += 1;
            self.prev = hash;
            self.last = fixed.flags & crate::FLAG_LAST != 0;
            if !each(fixed.index, &hash) {
                break;
            }
        }
        Ok(Ok(()))
    }
}

/// Checks the recording `id`'s file against its leaves with no key (the spool check): it
/// must chain from the header through the newest anchored segment, and each leaf's segment must
/// be there with its hash. Messages aren't prefixed with the recording.
pub fn check_file<R: Read + Seek>(
    file: &mut R,
    id: &str,
    leaves: &[Held],
) -> io::Result<Result<(), String>> {
    let Some(newest) = leaves.iter().map(|h| h.index).max() else {
        return Ok(Ok(()));
    };
    let size = file.seek(SeekFrom::End(0))?;
    let mut chain = match Chain::open(file, id)? {
        Ok(c) => c,
        Err(e) => return Ok(Err(e.to_string())),
    };
    let mut hashes = Vec::new();
    if let Err(e) = chain.advance(file, size, |index, hash| {
        hashes.push(*hash);
        index < newest
    })? {
        return Ok(Err(e.to_string()));
    }
    Ok(check_segments(&hashes, leaves))
}

// --- A witness's copy ----------------------------------------------------------------------------

/// What [`compare_witness`] found in a witness's copy that agrees with the log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WitnessCopy {
    /// Its newest anchor's `seq`, 0 for none.
    pub last_seq: u64,
    /// Anchors it holds more than once, identically.
    pub repeats: u64,
}

/// Compares a witness's copy (anchor objects, one per line, a final line without `\n` ignored)
/// with the local log: each line is an anchor whose signature verifies under
/// `public_key`; `seq`s run from 1, each once or repeated identically; each equals the local
/// anchor with its `seq`; none is beyond the local log's last. Local anchors after the witness's
/// last aren't an error.
pub fn compare_witness(
    data: &[u8],
    log: &Log,
    public_key: &[u8; 32],
) -> Result<WitnessCopy, String> {
    let whole = Log::whole_len(data);
    let mut seen: Vec<Anchor> = Vec::new();
    let mut repeats = 0;
    for (i, text) in whole_lines(&data[..whole]).enumerate() {
        let n = i + 1;
        let bad = |r: &str| format!("the witness: line {n}: {r}");
        let value: Value =
            serde_json::from_slice(text).map_err(|e| bad(&format!("it isn't JSON: {e}")))?;
        let a = Anchor::from_value(&value).map_err(|r| bad(&r))?;
        if !a.signature_verifies(public_key) {
            return Err(bad("the signature doesn't verify"));
        }
        let s = a.seq;
        match usize::try_from(s)
            .ok()
            .filter(|&s| s >= 1)
            .and_then(|s| seen.get(s - 1))
        {
            Some(old) if *old == a => repeats += 1,
            Some(_) => {
                return Err(format!(
                    "the witness holds two different anchors numbered {s}"
                ));
            }
            None if s == seen.len() as u64 + 1 => seen.push(a),
            None => {
                return Err(format!(
                    "the witness skips from anchor {} to {s}",
                    seen.len()
                ));
            }
        }
    }
    for a in &seen {
        match log.lines.get(a.seq as usize - 1) {
            None => {
                return Err(format!(
                    "the witness holds anchor {}, which the local log lacks",
                    a.seq
                ));
            }
            Some(line) if line.anchor != *a => {
                return Err(format!("anchor {} differs from the witness's", a.seq));
            }
            Some(_) => {}
        }
    }
    Ok(WitnessCopy {
        last_seq: seen.len() as u64,
        repeats,
    })
}
