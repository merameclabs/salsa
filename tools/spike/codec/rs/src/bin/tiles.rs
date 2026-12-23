//! A lossless tile codec's cost on a capture: BGR0 frames on stdin.
//! tiles W H OUT.csv level=1
//! Per frame: 64x64 tiles compared with the last frame; then
//!  A: the changed tiles' RGB (runs of tiles along a row), one zstd frame;
//!  B: the changed tiles' bounding box as RGB rows, one zstd frame whose prefix is the last
//!     frame's same box grown 160 rows up and down (so a scroll or a drag matches what moved).
use codec_spike::*;
use std::io::{Read, Write};
use std::time::Instant;
use zstd::zstd_safe::{CCtx, CParameter};

const T: usize = 64;

fn rgb_rows(frame: &[u8], w: usize, x0: usize, x1: usize, y0: usize, y1: usize, out: &mut Vec<u8>) {
    for y in y0..y1 {
        let row = &frame[(y * w + x0) * 4..(y * w + x1) * 4];
        for px in row.chunks_exact(4) {
            out.extend_from_slice(&px[..3]);
        }
    }
}

fn main() {
    let (pos, kv) = args();
    let (w, h): (usize, usize) = (pos[0].parse().unwrap(), pos[1].parse().unwrap());
    let level: i32 = kv.get("level").map(|v| v.parse().unwrap()).unwrap_or(1);
    let mut csv = std::io::BufWriter::new(std::fs::File::create(&pos[2]).unwrap());
    let mut stdin = std::io::stdin().lock();
    let mut cur = vec![0u8; w * h * 4];
    let mut prev = vec![0u8; w * h * 4];
    let (tw, th) = (w.div_ceil(T), h.div_ceil(T));
    let mut cctx = CCtx::create();
    let mut dst = vec![0u8; zstd::zstd_safe::compress_bound(w * h * 3) + 1024];
    writeln!(csv, "frame,tiles,a_bytes,a_us,b_bytes,b_us,diff_us,c_bytes,c_us,c_copied,c_dx,c_dy").unwrap();
    let mut n = 0;
    loop {
        if stdin.read_exact(&mut cur).is_err() {
            break;
        }
        let t = Instant::now();
        let mut changed = vec![false; tw * th];
        let mut count = 0;
        for ty in 0..th {
            for tx in 0..tw {
                let (x0, x1) = (tx * T, ((tx + 1) * T).min(w));
                let c = (ty * T..((ty + 1) * T).min(h)).any(|y| {
                    cur[(y * w + x0) * 4..(y * w + x1) * 4] != prev[(y * w + x0) * 4..(y * w + x1) * 4]
                });
                changed[ty * tw + tx] = c || n == 0;
                count += (c || n == 0) as usize;
            }
        }
        let diff_us = t.elapsed().as_micros();
        // A
        let t = Instant::now();
        let mut a = Vec::with_capacity(count * T * T * 3);
        let (mut bx0, mut bx1, mut by0, mut by1) = (usize::MAX, 0, usize::MAX, 0);
        for ty in 0..th {
            let mut tx = 0;
            while tx < tw {
                if !changed[ty * tw + tx] {
                    tx += 1;
                    continue;
                }
                let start = tx;
                while tx < tw && changed[ty * tw + tx] {
                    tx += 1;
                }
                let (x0, x1, y0, y1) = (start * T, (tx * T).min(w), ty * T, ((ty + 1) * T).min(h));
                rgb_rows(&cur, w, x0, x1, y0, y1, &mut a);
                bx0 = bx0.min(x0);
                bx1 = bx1.max(x1);
                by0 = by0.min(y0);
                by1 = by1.max(y1);
            }
        }
        let a_bytes = if count == 0 {
            0
        } else {
            cctx.reset(zstd::zstd_safe::ResetDirective::SessionAndParameters).unwrap();
            cctx.set_parameter(CParameter::CompressionLevel(level)).unwrap();
            cctx.compress2(&mut dst[..], &a).unwrap() + 4 + count.div_ceil(8)
        };
        let a_us = t.elapsed().as_micros();
        // B
        let t = Instant::now();
        let b_bytes = if count == 0 {
            0
        } else {
            let mut b = Vec::with_capacity((bx1 - bx0) * (by1 - by0) * 3);
            rgb_rows(&cur, w, bx0, bx1, by0, by1, &mut b);
            let mut prefix = Vec::new();
            if n > 0 {
                rgb_rows(&prev, w, bx0, bx1, by0.saturating_sub(160), (by1 + 160).min(h), &mut prefix);
            }
            let mut c2 = CCtx::create();
            c2.set_parameter(CParameter::CompressionLevel(level)).unwrap();
            c2.set_parameter(CParameter::WindowLog(23)).unwrap();
            if n > 0 {
                c2.ref_prefix(&prefix).unwrap();
            }
            c2.compress2(&mut dst[..], &b).unwrap() + 12
        };
        let b_us = t.elapsed().as_micros();
        // C: one motion vector for the frame (a scroll, a dragged window): exact 16x16 blocks of
        // the changed tiles searched in the last frame within 64 pixels, the vector most of them
        // agree on; a changed tile that is the last frame's pixels moved by it is a copy, and the
        // others go as in A.
        let t = Instant::now();
        let (mut c_bytes, mut copied, mut vx, mut vy) = (0usize, 0usize, 0i32, 0i32);
        if count > 0 && n > 0 {
            let px = |f: &[u8], x: usize, y: usize| -> [u8; 3] { let o = (y * w + x) * 4; [f[o], f[o + 1], f[o + 2]] };
            let tiles: Vec<usize> = (0..tw * th).filter(|&i| changed[i]).collect();
            let mut votes: std::collections::HashMap<(i32, i32), u32> = std::collections::HashMap::new();
            let step = (tiles.len() / 24).max(1);
            for &ti in tiles.iter().step_by(step) {
                let (bx, by) = ((ti % tw) * T + 24, (ti / tw) * T + 24);
                if bx + 16 > w || by + 16 > h { continue; }
                let first = px(&cur, bx, by);
                if (0..16).all(|j| (0..16).all(|i| px(&cur, bx + i, by + j) == first)) { continue; }
                'search: for dy in -64i32..=64 {
                    for dx in -64i32..=64 {
                        let (sx, sy) = (bx as i32 + dx, by as i32 + dy);
                        if sx < 0 || sy < 0 || sx as usize + 16 > w || sy as usize + 16 > h || (dx == 0 && dy == 0) { continue; }
                        let (sx, sy) = (sx as usize, sy as usize);
                        if (0..16).all(|j| cur[((by + j) * w + bx) * 4..((by + j) * w + bx + 16) * 4] == prev[((sy + j) * w + sx) * 4..((sy + j) * w + sx + 16) * 4]) {
                            *votes.entry((dx, dy)).or_default() += 1;
                            break 'search;
                        }
                    }
                }
            }
            let best = votes.iter().max_by_key(|(_, v)| **v).map(|(k, v)| (*k, *v));
            let mut rest = Vec::new();
            for &ti in &tiles {
                let (x0, y0) = ((ti % tw) * T, (ti / tw) * T);
                let (x1, y1) = ((x0 + T).min(w), (y0 + T).min(h));
                let moved = best.is_some_and(|((dx, dy), v)| {
                    let (sx0, sy0, sx1, sy1) = (x0 as i32 + dx, y0 as i32 + dy, x1 as i32 + dx, y1 as i32 + dy);
                    v >= 2 && sx0 >= 0 && sy0 >= 0 && sx1 as usize <= w && sy1 as usize <= h
                        && (y0..y1).all(|y| {
                            let sy = (y as i32 + dy) as usize;
                            cur[(y * w + x0) * 4..(y * w + x1) * 4] == prev[(sy * w + sx0 as usize) * 4..(sy * w + sx1 as usize) * 4]
                        })
                });
                if moved { copied += 1; } else { rgb_rows(&cur, w, x0, x1, y0, y1, &mut rest); }
            }
            if let Some(((dx, dy), _)) = best { vx = dx; vy = dy; }
            c_bytes = 16 + 2 * count.div_ceil(8);
            if !rest.is_empty() {
                cctx.reset(zstd::zstd_safe::ResetDirective::SessionAndParameters).unwrap();
                cctx.set_parameter(CParameter::CompressionLevel(level)).unwrap();
                c_bytes += cctx.compress2(&mut dst[..], &rest).unwrap();
            }
        } else if count > 0 { c_bytes = a_bytes; }
        let c_us = t.elapsed().as_micros();
        writeln!(csv, "{n},{count},{a_bytes},{a_us},{b_bytes},{b_us},{diff_us},{c_bytes},{c_us},{copied},{vx},{vy}").unwrap();
        std::mem::swap(&mut cur, &mut prev);
        n += 1;
    }
    eprintln!("frames={n} cpu_ms={:.0} maxrss_kb={}", cpu_ms(), max_rss_kb());
}
