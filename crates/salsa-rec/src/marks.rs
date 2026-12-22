//! The marks an agent drew on a desktop: what `annotate` showed the
//! people watching the session, kept in its recording beside the agent's calls, so that whoever
//! plays it back sees them where and when the watchers did.
//!
//! - **`mark`** (an `event` record, `{"event": "mark", "call", "by", "id", "type", "rect": {"x",
//!   "y", "width", "height"}, "label", "text", "screen": {"width", "height"}}`) begins a mark:
//!   `call` is the `annotate` call's number (null for a REST call), `by` the principal that made
//!   it, `id` the mark's (from 1 in its session), `type` `point`, `box`, `circle` or `note`, `rect`
//!   its place in the screen's pixels (a point's and a note's of no size), `label` and `text` ""
//!   when it has none, and `screen` the size of the screen it was drawn on.
//! - **`mark_ended`** (`{"event": "mark_ended", "ids", "why"}`) ends the marks `ids` names: `why`
//!   is `cleared` (the agent's `clear`), `replaced` (newer marks took their place: past
//!   [`MAX_MARKS`], or drawn on a screen of another size) or `expired` (their `ttl_ms` passed).
//! - **The recording's `end`** ends every mark still shown: the session closed (`closed`).
//! - A person's dismissal of a mark on their own view isn't recorded: the mark was still shown to
//!   the others.
//!
//! [`Marked`] follows them through a recording's records, in order. At most [`MAX_MARKS`] are
//! shown at once; one more ends the oldest.

use serde_json::Value;

use crate::kind;

/// The event that begins a mark.
pub const MARK: &str = "mark";
/// The event that ends marks.
pub const MARK_ENDED: &str = "mark_ended";
/// Why the marks still shown at the recording's `end` ended.
pub const CLOSED: &str = "closed";
/// The most marks shown at once: the edge's (`salsa_proto::control::MAX_MARKS`).
pub const MAX_MARKS: usize = 16;

/// The marks shown at a point in a recording, each with what its taker keeps of its `mark` event
/// (the edge, where its record is), oldest first.
#[derive(Clone, Debug)]
pub struct Marked<T> {
    open: Vec<(u64, T)>,
}

impl<T> Default for Marked<T> {
    fn default() -> Self {
        Self { open: Vec::new() }
    }
}

impl<T> Marked<T> {
    /// Takes the next record. A `mark` with an id not shown begins one, `keep` given its event;
    /// a `mark_ended` or the `end` ends those it names: then why, and what was kept of each (a
    /// mark past [`MAX_MARKS`] ends the oldest, `replaced`).
    pub fn push(
        &mut self,
        k: u8,
        payload: &[u8],
        keep: impl FnOnce(&Value) -> T,
    ) -> Option<(String, Vec<T>)> {
        if k != kind::EVENT {
            return None;
        }
        let v: Value = serde_json::from_slice(payload).unwrap_or_default();
        match v["event"].as_str()? {
            MARK => {
                let id = v["id"].as_u64()?;
                if self.open.iter().any(|(i, _)| *i == id) {
                    return None;
                }
                let over = (self.open.len() == MAX_MARKS).then(|| self.open.remove(0).1);
                self.open.push((id, keep(&v)));
                over.map(|t| ("replaced".to_owned(), vec![t]))
            }
            MARK_ENDED => {
                let why = v["why"].as_str()?.to_owned();
                let ids: Vec<u64> = v["ids"]
                    .as_array()?
                    .iter()
                    .filter_map(Value::as_u64)
                    .collect();
                let (ended, open) = std::mem::take(&mut self.open)
                    .into_iter()
                    .partition(|(i, _)| ids.contains(i));
                self.open = open;
                Self::ended(why, ended)
            }
            "end" => Self::ended(CLOSED.to_owned(), std::mem::take(&mut self.open)),
            _ => None,
        }
    }

    fn ended(why: String, ended: Vec<(u64, T)>) -> Option<(String, Vec<T>)> {
        (!ended.is_empty()).then(|| (why, ended.into_iter().map(|(_, t)| t).collect()))
    }

    /// What was kept of each mark shown, oldest first.
    pub fn kept(&self) -> impl Iterator<Item = &T> {
        self.open.iter().map(|(_, t)| t)
    }

    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn mark(id: u64) -> Vec<u8> {
        json!({"event": MARK, "call": 3, "by": "dev", "id": id, "type": "circle",
            "rect": {"x": 10, "y": 20, "width": 30, "height": 40}, "label": "Sign in", "text": "",
            "screen": {"width": 1920, "height": 1080}})
        .to_string()
        .into_bytes()
    }

    fn ended(ids: &[u64], why: &str) -> Vec<u8> {
        json!({"event": MARK_ENDED, "ids": ids, "why": why})
            .to_string()
            .into_bytes()
    }

    #[test]
    fn a_mark_is_shown_from_its_mark_to_its_end() {
        let mut m = Marked::default();
        assert_eq!(m.push(kind::EVENT, br#"{"event":"lease"}"#, |_| 0), None);
        assert_eq!(
            m.push(kind::EVENT, &mark(1), |v| v["id"].as_u64().unwrap()),
            None
        );
        // An id already shown begins nothing; another record's bytes aren't an event.
        assert_eq!(m.push(kind::EVENT, &mark(1), |_| 9), None);
        assert_eq!(m.push(kind::REPLY, &mark(5), |_| 5), None);
        assert_eq!(m.push(kind::EVENT, &mark(2), |_| 2), None);
        assert_eq!(m.push(kind::EVENT, &mark(3), |_| 3), None);
        assert_eq!(m.kept().copied().collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(
            m.push(kind::EVENT, &ended(&[1, 3, 7], "cleared"), |_| 0),
            Some(("cleared".into(), vec![1, 3]))
        );
        // Marks none shown end nothing.
        assert_eq!(m.push(kind::EVENT, &ended(&[1], "expired"), |_| 0), None);
        // The recording's end ends the rest.
        assert_eq!(
            m.push(kind::EVENT, br#"{"event":"end","reason":"closed"}"#, |_| 0),
            Some((CLOSED.into(), vec![2]))
        );
        assert!(m.is_empty());
    }

    #[test]
    fn at_most_max_marks_are_shown_the_oldest_giving_way() {
        let mut m = Marked::default();
        for id in 1..=MAX_MARKS as u64 {
            assert_eq!(m.push(kind::EVENT, &mark(id), |_| id), None);
        }
        assert_eq!(
            m.push(kind::EVENT, &mark(99), |_| 99),
            Some(("replaced".into(), vec![1]))
        );
        assert_eq!(m.kept().count(), MAX_MARKS);
    }
}
