//! Shared bits: args, raw I420 reading, timing stats, IVF.
use std::collections::HashMap;
use std::io::{Read, Write};

pub fn args() -> (Vec<String>, HashMap<String, String>) {
    let mut pos = vec![];
    let mut kv = HashMap::new();
    for a in std::env::args().skip(1) {
        match a.split_once('=') {
            Some((k, v)) => {
                kv.insert(k.to_string(), v.to_string());
            }
            None => pos.push(a),
        }
    }
    (pos, kv)
}

pub fn read_exact_or_eof(r: &mut impl Read, buf: &mut [u8]) -> bool {
    r.read_exact(buf).is_ok()
}

pub fn max_rss_kb() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines()
        .find(|l| l.starts_with("VmHWM:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

pub fn cpu_ms() -> f64 {
    // utime + stime of the whole process, from /proc/self/stat (clock ticks, 100 Hz).
    let s = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let rest = s.rsplit_once(") ").map(|x| x.1).unwrap_or("");
    let f: Vec<&str> = rest.split_whitespace().collect();
    let t: f64 = f.get(11).and_then(|v| v.parse().ok()).unwrap_or(0.0)
        + f.get(12).and_then(|v| v.parse().ok()).unwrap_or(0.0);
    t * 10.0
}

pub fn ivf_header(w: &mut impl Write, fourcc: &[u8; 4], width: u16, height: u16, frames: u32) {
    w.write_all(b"DKIF").unwrap();
    w.write_all(&0u16.to_le_bytes()).unwrap();
    w.write_all(&32u16.to_le_bytes()).unwrap();
    w.write_all(fourcc).unwrap();
    w.write_all(&width.to_le_bytes()).unwrap();
    w.write_all(&height.to_le_bytes()).unwrap();
    w.write_all(&30u32.to_le_bytes()).unwrap();
    w.write_all(&1u32.to_le_bytes()).unwrap();
    w.write_all(&frames.to_le_bytes()).unwrap();
    w.write_all(&0u32.to_le_bytes()).unwrap();
}

pub fn ivf_frame(w: &mut impl Write, pts: u64, data: &[u8]) {
    w.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
    w.write_all(&pts.to_le_bytes()).unwrap();
    w.write_all(data).unwrap();
}
