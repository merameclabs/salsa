//! The fields a desktop's recording blanks: what a
//! `type_secret` typed into, which the edge greys in the agent's screens, and which whatever shows
//! the recording greys too: the player in the app, and the video `salsa replay` makes of it.
//!
//! - **`secret_typed`** (an `event` record, `{"event": "secret_typed", "call", "secret_ref",
//!   "region": {"x", "y", "width", "height"}}`, screen pixels) marks the field as its keys go: it
//!   is blanked from there, where it was typed.
//! - **`secret_blanks`** (`{"event": "secret_blanks", "fields": [region…], "inks": [region…]}`)
//!   is what an agent's screen greyed, where the edge
//!   records one whose blanks differ from the last it recorded: the fields where they are on it
//!   (moved with what is around them: a form scrolled, a terminal's lines), and the boxes of what
//!   the typings drew wherever `salsa frame` found it (a terminal's echo scrolled up, a password's
//!   dots), the field gone too. Both lists empty: that screen greyed nothing. It takes the place
//!   of the last one, and of the fields typed before it.
//! - **`secret_field_gone`** (`{"event": "secret_field_gone", "region"}`, the field as it was
//!   typed) marks where the edge's blank of it ended: the field was found gone, at the first screen
//!   the edge took after it went. A field typed again is one blank; its end ends it.
//!
//! So what is blanked at a point is the last `secret_blanks`' places, and each field typed since
//! and not gone, where it was typed (a recording made before `secret_blanks` has only these). A
//! person playing it sees greyed what the agent's last screen had grey, until its next one.
//!
//! [`Blanked`] follows them through a recording's records, in order. At most [`MAX_FIELDS`] typed
//! fields are blanked at once (one more ends the oldest), and a `secret_blanks`' first
//! [`MAX_SHOWN`] places.

use serde_json::Value;

use crate::kind;

/// The event that marks a field a `type_secret` typed into.
pub const SECRET_TYPED: &str = "secret_typed";
/// The event that marks where its blank ended.
pub const SECRET_FIELD_GONE: &str = "secret_field_gone";
/// The event that marks what an agent's screen greyed.
pub const SECRET_BLANKS: &str = "secret_blanks";
/// The most fields blanked at once: the edge's (`salsa_ipc::frame::MAX_BLANKS`).
pub const MAX_FIELDS: usize = 64;
/// The most places of a `secret_blanks` taken: its fields, and each of as many inks at its 16
/// best places and where what was around it is (`salsa_ipc::frame::MAX_INKS_PAINTED`).
pub const MAX_SHOWN: usize = MAX_FIELDS * 18;
/// The largest `secret_blanks` event the edge records and the adapter takes: [`MAX_SHOWN`] places
/// of at most 47 bytes each (`{"x":65535,"y":65535,"width":65535,"height":65535}`, with its
/// comma), and the rest.
pub const MAX_BLANKS_EVENT: usize = 65_536;

/// A field, in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Field {
    /// A `region` member: four integers that fit the screen's pixels, the size at least one.
    fn of(v: &Value) -> Option<Self> {
        let n = |k: &str| u16::try_from(v[k].as_u64()?).ok();
        let f = Self {
            x: n("x")?,
            y: n("y")?,
            width: n("width")?,
            height: n("height")?,
        };
        (f.width > 0 && f.height > 0).then_some(f)
    }

    /// The `region` member of its events.
    pub fn json(&self) -> Value {
        serde_json::json!({"x": self.x, "y": self.y, "width": self.width, "height": self.height})
    }
}

/// The fields blanked at a point in a recording ([the module's](self) rule), each with what its
/// taker keeps of its mark (the edge, where its record is), oldest first.
#[derive(Clone, Debug)]
pub struct Blanked<T> {
    /// The last `secret_blanks`' places, with its mark; `None` before one, or when it had none.
    shown: Option<(Vec<Field>, T)>,
    /// The fields typed since, until their end.
    typed: Vec<(Field, T)>,
}

impl<T> Default for Blanked<T> {
    fn default() -> Self {
        Self {
            shown: None,
            typed: Vec::new(),
        }
    }
}

impl<T> Blanked<T> {
    /// Takes the next record: whether the fields blanked changed. `mark` is kept with a field its
    /// `secret_typed` begins, and with a `secret_blanks` that has places.
    pub fn push(&mut self, k: u8, payload: &[u8], mark: impl FnOnce() -> T) -> bool {
        if k != kind::EVENT {
            return false;
        }
        let v: Value = serde_json::from_slice(payload).unwrap_or_default();
        match v["event"].as_str() {
            Some(SECRET_BLANKS) => {
                let places = |k: &str| {
                    v[k].as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Field::of)
                        .collect::<Vec<_>>()
                };
                let mut shown = places("fields");
                shown.extend(places("inks"));
                shown.truncate(MAX_SHOWN);
                let before: Vec<Field> = self.fields().copied().collect();
                self.typed.clear();
                self.shown = (!shown.is_empty()).then(|| (shown, mark()));
                self.fields().ne(before.iter())
            }
            Some(SECRET_TYPED) => {
                let Some(field) = Field::of(&v["region"]) else {
                    return false;
                };
                if self.typed.iter().any(|(f, _)| *f == field) {
                    return false;
                }
                if self.typed.len() == MAX_FIELDS {
                    self.typed.remove(0);
                }
                self.typed.push((field, mark()));
                true
            }
            Some(SECRET_FIELD_GONE) => {
                let Some(field) = Field::of(&v["region"]) else {
                    return false;
                };
                let before = self.typed.len();
                self.typed.retain(|(f, _)| *f != field);
                self.typed.len() != before
            }
            _ => false,
        }
    }

    /// The places blanked now: the last `secret_blanks`', then the fields typed since, oldest
    /// first.
    pub fn fields(&self) -> impl Iterator<Item = &Field> {
        let shown = self.shown.iter().flat_map(|(places, _)| places);
        shown.chain(self.typed.iter().map(|(f, _)| f))
    }

    /// What was kept of the marks of what is blanked, oldest first.
    pub fn marks(&self) -> impl Iterator<Item = &T> {
        let shown = self.shown.iter().map(|(_, m)| m);
        shown.chain(self.typed.iter().map(|(_, m)| m))
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_none() && self.typed.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(name: &str, x: u16) -> Vec<u8> {
        serde_json::json!({"event": name, "call": 3, "secret_ref": "otp",
            "region": {"x": x, "y": 20, "width": 100, "height": 30}})
        .to_string()
        .into_bytes()
    }

    #[test]
    fn a_typed_field_is_blanked_until_its_end() {
        let mut b = Blanked::default();
        assert!(!b.push(kind::EVENT, br#"{"event":"lease","op":"take"}"#, || 0));
        assert!(b.push(kind::EVENT, &event(SECRET_TYPED, 10), || 1));
        // Typed again: still one blank, the first mark's.
        assert!(!b.push(kind::EVENT, &event(SECRET_TYPED, 10), || 2));
        assert!(b.push(kind::EVENT, &event(SECRET_TYPED, 500), || 3));
        let field = Field {
            x: 10,
            y: 20,
            width: 100,
            height: 30,
        };
        assert_eq!(b.fields().next(), Some(&field));
        assert_eq!(b.marks().copied().collect::<Vec<_>>(), [1, 3]);
        // Another record's bytes aren't an event.
        assert!(!b.push(kind::REPLY, &event(SECRET_FIELD_GONE, 10), || 0));
        assert!(b.push(kind::EVENT, &event(SECRET_FIELD_GONE, 10), || 0));
        assert_eq!(b.marks().copied().collect::<Vec<_>>(), [3]);
        // An end of no field blanked, or a region that isn't one, changes nothing.
        assert!(!b.push(kind::EVENT, &event(SECRET_FIELD_GONE, 10), || 0));
        let bad = br#"{"event":"secret_typed","region":{"x":1,"y":2,"width":0,"height":3}}"#;
        assert!(!b.push(kind::EVENT, bad, || 0));
        assert!(b.push(kind::EVENT, &event(SECRET_FIELD_GONE, 500), || 0));
        assert!(b.is_empty());
    }

    fn rect(x: u16, y: u16) -> Field {
        Field {
            x,
            y,
            width: 100,
            height: 30,
        }
    }

    fn shown(fields: &[Field], inks: &[Field]) -> Vec<u8> {
        let list = |l: &[Field]| l.iter().map(Field::json).collect::<Vec<_>>();
        serde_json::json!({"event": SECRET_BLANKS, "fields": list(fields), "inks": list(inks)})
            .to_string()
            .into_bytes()
    }

    /// What a screen greyed takes the place of the last
    /// screen's and of the fields typed before it, and stays until the next; a field typed since
    /// is blanked where it was typed with it, until its end.
    #[test]
    fn a_screens_blanks_are_greyed_until_the_next() {
        let mut b = Blanked::default();
        assert!(b.push(kind::EVENT, &event(SECRET_TYPED, 10), || 1));
        // The terminal scrolled a line: the field a line up, its echo there too.
        let (moved, echo) = (rect(10, 7), rect(30, 7));
        assert!(b.push(kind::EVENT, &shown(&[moved], &[echo]), || 2));
        assert_eq!(b.fields().copied().collect::<Vec<_>>(), [moved, echo]);
        assert_eq!(b.marks().copied().collect::<Vec<_>>(), [2]);
        // The same screen again changes nothing.
        assert!(!b.push(kind::EVENT, &shown(&[moved], &[echo]), || 3));
        // Another field typed: with the screen's, until the next screen.
        assert!(b.push(kind::EVENT, &event(SECRET_TYPED, 500), || 4));
        assert_eq!(
            b.fields().copied().collect::<Vec<_>>(),
            [moved, echo, rect(500, 20)]
        );
        assert_eq!(b.marks().copied().collect::<Vec<_>>(), [3, 4]);
        // The first field's end ends no screen's place (the next screen has it no longer).
        assert!(!b.push(kind::EVENT, &event(SECRET_FIELD_GONE, 10), || 0));
        // Its field gone, the echo still greyed where it scrolled; a place that isn't one is
        // skipped.
        let bad = serde_json::json!({"event": SECRET_BLANKS, "fields": [{"x": 1}],
            "inks": [echo.json(), {"x": 1, "y": 2, "width": 0, "height": 3}]});
        assert!(b.push(kind::EVENT, bad.to_string().as_bytes(), || 5));
        assert_eq!(b.fields().copied().collect::<Vec<_>>(), [echo]);
        // A screen that greyed nothing: nothing blanked, no mark kept.
        assert!(b.push(kind::EVENT, &shown(&[], &[]), || 6));
        assert!(b.is_empty());
        assert_eq!(b.marks().count(), 0);
        // At most MAX_SHOWN places of one.
        let many: Vec<Field> = (0..=MAX_SHOWN as u16).map(|x| rect(x, 0)).collect();
        assert!(b.push(kind::EVENT, &shown(&many[..10], &many[10..]), || 7));
        assert_eq!(b.fields().count(), MAX_SHOWN);
    }

    /// The largest `secret_blanks` the edge records, every place's numbers their largest, is
    /// within what the adapter takes.
    #[test]
    fn the_largest_screens_blanks_fit_the_event_bound() {
        let max = Field {
            x: u16::MAX,
            y: u16::MAX,
            width: u16::MAX,
            height: u16::MAX,
        };
        let fields = vec![max; MAX_FIELDS];
        let inks = vec![max; MAX_SHOWN - MAX_FIELDS];
        assert!(shown(&fields, &inks).len() <= MAX_BLANKS_EVENT);
    }

    #[test]
    fn at_most_max_fields_are_blanked_the_oldest_ending_first() {
        let mut b = Blanked::default();
        for x in 0..=MAX_FIELDS as u16 {
            assert!(b.push(kind::EVENT, &event(SECRET_TYPED, x), || x));
        }
        assert_eq!(b.marks().count(), MAX_FIELDS);
        assert_eq!(b.marks().next(), Some(&1));
    }
}
