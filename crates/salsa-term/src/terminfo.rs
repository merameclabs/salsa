//! XTGETTCAP: Ghostty's terminfo, encoded as its `Source.xtgettcapMap` does,
//! with Salsa's two changes: `TN` is the PTY's `TERM`, and `Ms` (OSC 52 set) is known only
//! while the session allows clipboard writes.

use std::collections::HashMap;
use std::sync::OnceLock;

/// A capability's value in `ghostty.zig`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Cap {
    Bool,
    Num(u32),
    Str(&'static str),
}

include!(concat!(env!("OUT_DIR"), "/terminfo.rs"));

/// `TN`: the terminal type the adapter requests for the PTY.
pub const TERM: &str = "xterm-256color";

/// Every queryable name, as uppercase hex, and its full reply.
fn table() -> &'static HashMap<String, Vec<u8>> {
    static TABLE: OnceLock<HashMap<String, Vec<u8>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut entries: Vec<(&str, String)> = vec![
            ("TN", TERM.to_owned()),
            ("Co", "256".to_owned()),
            ("RGB", "8".to_owned()),
        ];
        for (name, cap) in CAPABILITIES {
            entries.push((name, encode(*cap)));
        }
        entries
            .into_iter()
            .map(|(name, value)| {
                let name = hex(name.as_bytes());
                let reply = if value.is_empty() {
                    format!("\x1bP1+r{name}\x1b\\")
                } else {
                    format!("\x1bP1+r{name}={}\x1b\\", hex(value.as_bytes()))
                };
                (name, reply.into_bytes())
            })
            .collect()
    })
}

/// A capability's value as XTGETTCAP reports it: empty for a boolean, decimal for a number. A
/// string with parameters (`%`) is verbatim; any other has `\E` turned into ESC and a leading
/// `^X` into its control character.
fn encode(cap: Cap) -> String {
    match cap {
        Cap::Bool => String::new(),
        Cap::Num(n) => n.to_string(),
        Cap::Str(s) if s.contains('%') => s.to_owned(),
        Cap::Str(s) => {
            let mut out = s.replace("\\E", "\x1b");
            while let Some(i) = out.find('^') {
                // Ghostty's table has `^` only first, which its build enforces.
                if i > 0 {
                    break;
                }
                let Some(c) = out[1..].chars().next() else {
                    break;
                };
                let control = if c == '?' {
                    '\x7f'
                } else {
                    char::from((c as u8).wrapping_sub(64))
                };
                out.replace_range(..1 + c.len_utf8(), &control.to_string());
            }
            out
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// The replies to an XTGETTCAP request: its `;`-separated names (hex, uppercased), each
/// answered in order, `DCS 0 + r NAME ST` if unknown. A name that isn't hex gets no reply:
/// echoing it would type whatever the program sent (a CR, say) into the shell's input.
pub(crate) fn replies(request: &[u8], clipboard_write: bool, out: &mut Vec<u8>) {
    for name in request.split(|&b| b == b';') {
        if name.is_empty() || name.len() % 2 != 0 || !name.iter().all(u8::is_ascii_hexdigit) {
            continue;
        }
        let name = String::from_utf8_lossy(name);
        let known = table()
            .get(&*name)
            .filter(|_| clipboard_write || name != "4D73");
        match known {
            Some(reply) => out.extend_from_slice(reply),
            None => {
                out.extend_from_slice(b"\x1bP0+r");
                out.extend_from_slice(name.as_bytes());
                out.extend_from_slice(b"\x1b\\");
            }
        }
    }
}

/// The names in Ghostty's table, for tests: each with its `ghostty.zig` value.
#[doc(hidden)]
pub fn capability_names() -> impl Iterator<Item = &'static str> {
    CAPABILITIES.iter().map(|(name, _)| *name)
}
