//! `salsa-dev query-probe --out FILE [--repeat N]`: runs *inside* a session and asks the
//! terminal every query in its list, the way a program would.
//!
//! It puts `/dev/tty` in raw mode, and for each query writes its setup and the query, then the
//! sentinel `CSI ? 1234 $ p` (DECRQM for a mode no terminal has). It reads until the
//! sentinel's reply `CSI ? 1234 ; 0 $ y`: the bytes before it are the query's reply, and the
//! time to it is the round trip. Then it restores the terminal and writes
//! `{"results":[{"name","sent","reply","stable","rtt_ms":[…]}],"rtt_ms":{"p50","p95","max","n"}}`.
//!
//! The list is `checks/03-terminal-fidelity/queries.sh`'s, byte for byte.

use std::io::{Read as _, Write as _};
use std::os::fd::AsFd;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::termios::{SetArg, cfmakeraw, tcgetattr, tcsetattr};
use serde_json::json;

use crate::probe::{ms, percentile_ms};

/// The sentinel, and its reply.
const SENTINEL: &[u8] = b"\x1b[?1234$p";
const SENTINEL_REPLY: &[u8] = b"\x1b[?1234;0$y";
/// How long one query may take.
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);

/// The queries: (name, what the program sends before the sentinel).
pub const QUERIES: [(&str, &str); 42] = [
    ("da1", "\x1b[c"),
    ("da1_0", "\x1b[0c"),
    ("da2", "\x1b[>c"),
    ("da3", "\x1b[=c"),
    ("dsr", "\x1b[5n"),
    ("cpr", "\x1b[5;10H\x1b[6n"),
    ("decrqm_dec_set", "\x1b[?7$p"),
    ("decrqm_dec_reset", "\x1b[?1049$p"),
    ("decrqm_dec_unknown", "\x1b[?9999$p"),
    ("decrqm_pinned", "\x1b[?40h\x1b[?40$p"),
    ("decrqm_ansi_irm", "\x1b[4$p"),
    ("decrqm_ansi_irm_set", "\x1b[4h\x1b[4$p\x1b[4l"),
    ("decrqm_ansi_unknown", "\x1b[99$p"),
    ("decrqss_sgr", "\x1b[0;1;31m\x1bP$qm\x1b\\\x1b[0m"),
    ("decrqss_sgr_rgb", "\x1b[48;2;1;2;3m\x1bP$qm\x1b\\\x1b[0m"),
    ("decrqss_decscusr", "\x1b[4 q\x1bP$q q\x1b\\\x1b[0 q"),
    ("decrqss_decstbm", "\x1b[5;20r\x1bP$qr\x1b\\\x1b[r"),
    (
        "decrqss_decslrm",
        "\x1b[?69h\x1b[3;40s\x1bP$qs\x1b\\\x1b[?69l",
    ),
    ("decrqss_decslrm_off", "\x1bP$qs\x1b\\"),
    ("decrqss_unknown", "\x1bP$q\"p\x1b\\"),
    ("xtversion", "\x1b[>q"),
    ("xtgettcap_tn", "\x1bP+q544E\x1b\\"),
    ("xtgettcap_two", "\x1bP+q436f;524742\x1b\\"),
    ("xtgettcap_smulx", "\x1bP+q536D756C78\x1b\\"),
    ("xtgettcap_bool", "\x1bP+q616D\x1b\\"),
    ("xtgettcap_ms", "\x1bP+q4D73\x1b\\"),
    ("xtgettcap_unknown", "\x1bP+q78787878\x1b\\"),
    ("kitty_flags", "\x1b[?u"),
    ("kitty_flags_pushed", "\x1b[>5u\x1b[?u\x1b[<u"),
    ("osc10", "\x1b]10;?\x1b\\"),
    ("osc11_bel", "\x1b]11;?\x07"),
    ("osc12", "\x1b]12;?\x1b\\"),
    ("osc4", "\x1b]4;1;?\x1b\\"),
    ("osc4_256", "\x1b]4;196;?\x1b\\"),
    ("color_scheme", "\x1b[?996n"),
    ("size_px", "\x1b[14t"),
    ("cell_px", "\x1b[16t"),
    ("size_chars", "\x1b[18t"),
    ("title", "\x1b]2;secret-title\x1b\\\x1b[21t"),
    ("decrqcra", "\x1b[2J\x1b[1;1HABC\x1b[7;0;1;1;1;3*y"),
    (
        "decrqcra_origin",
        "\x1b[2J\x1b[5;5HX\x1b[5;7r\x1b[?69h\x1b[5;7s\x1b[?6h\x1b[9;0;1;1;1;1*y\x1b[?6l\x1b[r\x1b[?69l",
    ),
    ("osc52_read", "\x1b]52;c;?\x1b\\"),
];

/// Runs the probe `repeat` times over the list and writes the result to `out`.
pub fn run(out: &Path, repeat: usize) -> Result<()> {
    let mut tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .context("opening /dev/tty (query-probe runs inside a terminal session)")?;
    let saved = tcgetattr(tty.as_fd()).context("reading the terminal's settings")?;
    let mut raw = saved.clone();
    cfmakeraw(&mut raw);
    tcsetattr(tty.as_fd(), SetArg::TCSAFLUSH, &raw).context("entering raw mode")?;
    let result = ask_all(&mut tty, repeat);
    let _ = tcsetattr(tty.as_fd(), SetArg::TCSAFLUSH, &saved);
    let doc = result?;
    std::fs::write(out, serde_json::to_vec_pretty(&doc)?)
        .with_context(|| format!("writing {}", out.display()))?;
    Ok(())
}

fn ask_all(tty: &mut std::fs::File, repeat: usize) -> Result<serde_json::Value> {
    let mut all_rtts = Vec::new();
    let mut results = Vec::new();
    let mut replies: Vec<Vec<Vec<u8>>> = vec![Vec::new(); QUERIES.len()];
    let mut rtts: Vec<Vec<Duration>> = vec![Vec::new(); QUERIES.len()];
    for _ in 0..repeat.max(1) {
        for (i, (_, sent)) in QUERIES.iter().enumerate() {
            let (reply, rtt) = ask(tty, sent.as_bytes())?;
            replies[i].push(reply);
            rtts[i].push(rtt);
            all_rtts.push(rtt);
        }
    }
    for (i, (name, sent)) in QUERIES.iter().enumerate() {
        let first = &replies[i][0];
        results.push(json!({
            "name": name,
            "sent": sent,
            "reply": String::from_utf8_lossy(first),
            "stable": replies[i].iter().all(|r| r == first),
            "rtt_ms": rtts[i].iter().map(|d| ms(*d)).collect::<Vec<_>>(),
        }));
    }
    Ok(json!({
        "results": results,
        "rtt_ms": {
            "p50": percentile_ms(&all_rtts, 50.0),
            "p95": percentile_ms(&all_rtts, 95.0),
            "max": all_rtts.iter().max().map_or(0.0, |d| ms(*d)),
            "n": all_rtts.len(),
        },
    }))
}

/// Sends one query and the sentinel; returns the reply and the round trip.
fn ask(tty: &mut std::fs::File, sent: &[u8]) -> Result<(Vec<u8>, Duration)> {
    let mut request = sent.to_vec();
    request.extend_from_slice(SENTINEL);
    let start = Instant::now();
    tty.write_all(&request)?;
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        if let Some(at) = find(&got, SENTINEL_REPLY) {
            let rtt = start.elapsed();
            if at + SENTINEL_REPLY.len() != got.len() {
                bail!(
                    "bytes after the sentinel's reply: {:?}",
                    String::from_utf8_lossy(&got)
                );
            }
            got.truncate(at);
            return Ok((got, rtt));
        }
        let left = QUERY_TIMEOUT.saturating_sub(start.elapsed());
        if left.is_zero() {
            bail!(
                "no reply to {:?} within {QUERY_TIMEOUT:?}; read {:?}",
                String::from_utf8_lossy(sent),
                String::from_utf8_lossy(&got)
            );
        }
        let timeout = PollTimeout::try_from(left).unwrap_or(PollTimeout::MAX);
        let mut fds = [PollFd::new(tty.as_fd(), PollFlags::POLLIN)];
        if poll(&mut fds, timeout)? == 0 {
            continue;
        }
        let n = tty.read(&mut buf)?;
        if n == 0 {
            bail!("the terminal closed");
        }
        got.extend_from_slice(&buf[..n]);
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
