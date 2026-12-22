//! A job result's window of output bytes `[offset, next_offset)`, and its truncation.
//!
//! With a budget of B bytes (4 × `max_output_tokens`), a window of at most B bytes is all `head`.
//! A longer one keeps the longest prefix of at most ⌊B/2⌋ bytes that ends on a character
//! boundary, and the longest suffix of at most ⌈B/2⌉ bytes that starts on one. A character is a
//! valid UTF-8 sequence, or one byte that isn't part of one; [`decode`] turns each such byte into
//! U+FFFD.
//!
//! A long window is never read whole: [`plan`] names the bytes the cut needs (3 more than each
//! part, to see the characters at its edges), and [`cut`] works from those.

/// The bytes a window's truncation needs, as absolute offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// The whole window, or the bytes at its start.
    pub head: (u64, u64),
    /// The bytes at its end, when the window exceeds the budget.
    pub tail: Option<(u64, u64)>,
}

/// A truncated window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    pub head: String,
    pub tail: String,
    /// The absolute offsets `[from, to)` between `head` and `tail`.
    pub omitted: Option<(u64, u64)>,
}

/// The longest UTF-8 sequence, and the lookahead a cut needs.
const LOOK: u64 = 3;

/// What [`cut`] needs to truncate `[offset, next)` to `budget` bytes.
pub fn plan(offset: u64, next: u64, budget: u64) -> Plan {
    let len = next - offset;
    if len <= budget {
        return Plan {
            head: (offset, next),
            tail: None,
        };
    }
    let head = (budget / 2 + LOOK).min(len);
    let tail = (budget.div_ceil(2) + LOOK).min(len);
    Plan {
        head: (offset, offset + head),
        tail: Some((next - tail, next)),
    }
}

/// Truncates `[offset, next)` to `budget` bytes, from the bytes [`plan`] named: `head` holds the
/// plan's head range and `tail` its tail range (empty if it had none).
pub fn cut(offset: u64, next: u64, budget: u64, head: &[u8], tail: &[u8]) -> Cut {
    let len = next - offset;
    if len <= budget {
        return Cut {
            head: decode(head),
            tail: String::new(),
            omitted: None,
        };
    }
    // The prefix: whole characters, from the window's start, while they fit.
    let max_head = usize::try_from(budget / 2).unwrap_or(usize::MAX);
    let mut h = 0;
    while h < head.len() {
        let n = char_len(head, h);
        if h + n > max_head {
            break;
        }
        h += n;
    }
    // The suffix: from the first character boundary at least `len - ⌈B/2⌉` into the window.
    let max_tail = usize::try_from(budget.div_ceil(2)).unwrap_or(usize::MAX);
    let tail_starts_window = tail.len() as u64 == len;
    let first = tail.len().saturating_sub(max_tail);
    let start = (first..=tail.len())
        .find(|&p| is_boundary(tail, p, tail_starts_window))
        .unwrap_or(tail.len());
    let t = tail.len() - start;
    Cut {
        head: decode(&head[..h]),
        tail: decode(&tail[start..]),
        omitted: Some((offset + h as u64, next - t as u64)),
    }
}

/// The length of the character at `i`: a valid UTF-8 sequence's, or 1.
fn char_len(b: &[u8], i: usize) -> usize {
    valid_sequence(b, i).unwrap_or(1)
}

/// The length of the valid UTF-8 sequence that starts at `i`, if one does.
fn valid_sequence(b: &[u8], i: usize) -> Option<usize> {
    let n = match b[i] {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    let bytes = b.get(i..i + n)?;
    std::str::from_utf8(bytes).ok().map(|_| n)
}

/// Whether a character starts at `p`. Characters never span more than 4 bytes, so looking back 3
/// is enough: `p` is inside a character only if a valid sequence starts within 3 bytes before it
/// and covers it. `b[0]` is the window's start when `starts_window`.
fn is_boundary(b: &[u8], p: usize, starts_window: bool) -> bool {
    if p == b.len() || (p == 0 && starts_window) {
        return true;
    }
    if !(0x80..=0xbf).contains(&b[p]) {
        return true; // not a continuation byte
    }
    for q in (p.saturating_sub(LOOK as usize)..p).rev() {
        if !(0x80..=0xbf).contains(&b[q]) {
            return valid_sequence(b, q).is_none_or(|n| q + n <= p);
        }
    }
    true
}

/// Decodes `b` as UTF-8, with each byte that isn't part of a valid sequence as U+FFFD.
pub fn decode(b: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_owned();
    }
    // An invalid chunk is a lead byte and some of its continuation bytes, none of which starts
    // a valid sequence, so each of its bytes is one U+FFFD.
    let mut s = String::with_capacity(b.len() + 8);
    for chunk in b.utf8_chunks() {
        s.push_str(chunk.valid());
        s.extend(std::iter::repeat_n('\u{fffd}', chunk.invalid().len()));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Truncates a whole window held in memory: [`plan`] and [`cut`] together.
    fn truncate(offset: u64, window: &[u8], budget: u64) -> Cut {
        let next = offset + window.len() as u64;
        let p = plan(offset, next, budget);
        let slice =
            |(from, to): (u64, u64)| &window[(from - offset) as usize..(to - offset) as usize];
        cut(
            offset,
            next,
            budget,
            slice(p.head),
            p.tail.map_or(&[][..], slice),
        )
    }

    fn seq(n: u32) -> Vec<u8> {
        (1..=n)
            .map(|i| format!("{i}\n"))
            .collect::<String>()
            .into_bytes()
    }

    #[test]
    fn job_truncation_head_and_tail() {
        // seq 1 100000 with 100 tokens.
        let out = seq(100_000);
        assert_eq!(out.len(), 588_895);
        let c = truncate(0, &out, 400);
        assert_eq!(c.head.as_bytes(), &out[..200]);
        assert_eq!(c.tail.as_bytes(), &out[588_695..]);
        assert_eq!(c.omitted, Some((200, 588_695)));

        // 1,000 euro signs with 25 tokens.
        let euros = "€".repeat(1000);
        let c = truncate(0, euros.as_bytes(), 100);
        assert_eq!(c.head, "€".repeat(16));
        assert_eq!(c.tail, "€".repeat(16));
        assert_eq!(c.omitted, Some((48, 2952)));

        // ff 6f 6b.
        let c = truncate(0, b"\xffok", 20_000);
        assert_eq!(
            (c.head.as_str(), c.tail.as_str(), c.omitted),
            ("\u{fffd}ok", "", None)
        );

        // A window within the budget is all head, wherever it starts.
        let c = truncate(10, b"hello", 5);
        assert_eq!(
            (c.head.as_str(), c.tail.as_str(), c.omitted),
            ("hello", "", None)
        );
        let c = truncate(10, b"", 4);
        assert_eq!(
            (c.head.as_str(), c.tail.as_str(), c.omitted),
            ("", "", None)
        );

        // An odd budget: ⌊7/2⌋ = 3 bytes of head, ⌈7/2⌉ = 4 of tail.
        let c = truncate(100, b"abcdefghij", 7);
        assert_eq!((c.head.as_str(), c.tail.as_str()), ("abc", "ghij"));
        assert_eq!(c.omitted, Some((103, 106)));
        // Odd max_output_tokens (budget 4 × 3).
        let c = truncate(0, &seq(20), 12);
        assert_eq!(
            (c.head.as_str(), c.tail.as_str()),
            ("1\n2\n3\n", "19\n20\n")
        );

        // A cut through a character moves inward, to its boundary.
        let c = truncate(0, "aé€😀zzzzzzzzzzzz😀€éa".as_bytes(), 8);
        assert_eq!((c.head.as_str(), c.tail.as_str()), ("aé", "éa"));
        assert_eq!(c.omitted, Some((3, 29)));

        // Invalid bytes at a cut are characters of their own.
        let mut b = b"ab\xe2\x82".to_vec(); // a truncated euro sign
        b.extend_from_slice(b"0123456789");
        b.extend_from_slice(b"\x82\xacyz"); // continuation bytes with no lead
        let c = truncate(0, &b, 8);
        assert_eq!(c.head, "ab\u{fffd}\u{fffd}");
        assert_eq!(c.tail, "\u{fffd}\u{fffd}yz");
        assert_eq!(c.omitted, Some((4, b.len() as u64 - 4)));
        // A valid sequence split by the budget isn't: e2 82 ac at the head's edge.
        let c = truncate(0, b"abc\xe2\x82\xacdefghijkl", 8);
        assert_eq!(c.head, "abc");
        // A lead byte whose sequence the window cuts off is invalid.
        let c = truncate(0, b"0123456789\xf0\x9f\x98", 8);
        assert_eq!(c.tail, "9\u{fffd}\u{fffd}\u{fffd}");

        // plan names only the bytes cut needs.
        assert_eq!(
            plan(0, 588_895, 400),
            Plan {
                head: (0, 203),
                tail: Some((588_692, 588_895))
            }
        );
        assert_eq!(
            plan(5, 9, 4),
            Plan {
                head: (5, 9),
                tail: None
            }
        );
        let p = plan(0, 6, 4);
        assert_eq!((p.head, p.tail), ((0, 5), Some((1, 6))));
    }

    #[test]
    fn decoding_is_per_byte() {
        assert_eq!(decode(b"\xe2\x82A"), "\u{fffd}\u{fffd}A");
        assert_eq!(decode(b"\xc0\xaf"), "\u{fffd}\u{fffd}", "an overlong slash");
        assert_eq!(
            decode(b"\xed\xa0\x80"),
            "\u{fffd}\u{fffd}\u{fffd}",
            "a surrogate"
        );
        assert_eq!(decode("naïve €".as_bytes()), "naïve €");
    }
}
