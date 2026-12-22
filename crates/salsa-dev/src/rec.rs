//! `salsa-dev rec rewrite`: an attacker who holds the node's keys. It
//! rewrites a recording consistently, so that the format's checks alone accept it: every segment is
//! re-sealed under the same data key, with the same records, times and flags, chained from the
//! same header, after replacing each occurrence of FROM within each `output` record by TO, a
//! string of the same length. Only the anchors catch it.

use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use anyhow::{Context, Result, bail};
use salsa_rec::{DataKey, Sealer, SegmentMeta, kind};
use serde_json::{Value, json};

/// A segment's `len` and plaintext fields: 4 + 61 bytes.
const HEAD: usize = 4 + salsa_rec::SEGMENT_FIXED;

/// The data key of recording `id`, whose header is `header`, opened with `state`'s recording key.
pub(crate) fn data_key(state: &Path, id: &str, header: &salsa_rec::Header) -> Result<DataKey> {
    let recording_key = salsa_keys::RecordingKey::open(state).map_err(anyhow::Error::msg)?;
    let opened = recording_key
        .open_data_key(
            id,
            &header.key.kek,
            &header.wrapped_key().unwrap_or_default(),
        )
        .map_err(anyhow::Error::msg)?;
    DataKey::from_bytes(opened.as_slice()).context("a malformed data key")
}

/// Rewrites the recording `id` in `state`'s spool, replacing `from` by `to` in its output, and
/// replaces the file through `.ID.rec.rewrite` and a rename. Prints `{"recording", "segments",
/// "replaced"}`; fails when the recording doesn't verify or `from` isn't in it.
pub fn rewrite(state: &Path, id: &str, from: &[u8], to: &[u8]) -> Result<Value> {
    if from.is_empty() || from.len() > 256 || from.len() != to.len() {
        bail!("FROM and TO must be 1–256 bytes of the same length");
    }
    if !salsa_rec::valid_id(id) {
        bail!("the recording id must match ^s-[0-9a-f]{{24}}$");
    }
    let spool = state.join("spool");
    let path = salsa_rec::recording_path(&spool, id);
    let data = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let (header, header_end) =
        salsa_rec::parse_header(&data, id).map_err(|e| anyhow::anyhow!("the header: {e}"))?;
    let key = data_key(state, id, &header)?;

    // The format's checks alone, and every record, in order.
    let mut records: Vec<(u64, u8, Vec<u8>)> = Vec::new();
    let verified = salsa_rec::verify(
        &data,
        id,
        |_| Ok(DataKey::from_bytes(key.as_bytes()).expect("32 bytes")),
        |r| records.push((r.t_us, r.kind, r.payload.to_vec())),
    )
    .map_err(|e| anyhow::anyhow!("{id} doesn't verify: {e}"))?;

    // Each segment, re-sealed with its records, times and flags.
    let mut out = data[..header_end].to_vec();
    let mut sealer = Sealer::new(&key, salsa_rec::sha256(&out));
    let mut pos = header_end;
    let mut next = records.into_iter();
    let mut replaced = 0u64;
    for _ in 0..verified.segments {
        let head = &data[pos..pos + HEAD];
        let len = u32::from_be_bytes(head[..4].try_into().expect("4 bytes")) as usize;
        let meta = SegmentMeta::parse(&head[4..]);
        let mut plain = Vec::new();
        for (t_us, k, mut payload) in next.by_ref().take(meta.records as usize) {
            if k == kind::OUTPUT {
                replaced += replace_all(&mut payload, from, to);
            }
            salsa_rec::encode_record(&mut plain, t_us, k, &payload);
        }
        sealer.seal(&plain, meta, &mut out);
        pos += 4 + len;
    }
    // A torn tail stays as it was.
    out.extend_from_slice(&data[pos..]);
    if replaced == 0 {
        bail!("{:?} isn't in {id}'s output", String::from_utf8_lossy(from));
    }
    let tmp = spool.join(format!(".{id}.rec.rewrite"));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .with_context(|| format!("creating {}", tmp.display()))?;
    file.write_all(&out)?;
    file.sync_data()?;
    std::fs::rename(&tmp, &path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(json!({"recording": id, "segments": verified.segments, "replaced": replaced}))
}

/// Replaces every occurrence of `from` in `buf` by `to`, of the same length: how many.
fn replace_all(buf: &mut [u8], from: &[u8], to: &[u8]) -> u64 {
    let mut n = 0;
    let mut i = 0;
    while i + from.len() <= buf.len() {
        if &buf[i..i + from.len()] == from {
            buf[i..i + from.len()].copy_from_slice(to);
            n += 1;
            i += from.len();
        } else {
            i += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_without_overlap() {
        let mut b = b"aaaa-hello-aaa".to_vec();
        assert_eq!(replace_all(&mut b, b"aa", b"bb"), 3);
        assert_eq!(b, b"bbbb-hello-bba");
    }
}
