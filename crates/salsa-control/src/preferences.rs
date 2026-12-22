//! A person's preferences as one document, `Preferences`:
//! what `preferences_get` answers and `preferences_put` takes, one row per principal in the
//! store's `preferences` table.
//!
//! - **The members,** in the schema's order: `escape_chord`, `keyboard_layout`, `cmd_as_ctrl`,
//!   `muted`, `screen_reader`, `recent_targets`, `notify`
//!   (the kinds of a run's news that notify the person, a set of [`NOTIFY_KINDS`], answered in that
//!   order), `palette_key` (whether Ctrl+K opens the app's command palette) and
//!   `input_takes_over` (whether a click or a key on an agent's desktop
//!   the person watches in the app takes it over, and Escape twice pauses it). A body carries
//!   every one:
//!   the wire has no defaults. A row written before a member existed has it at its default.
//! - **The escape chord's grammar** ([`is_chord`]) is checked by hand, with no regex: two or more
//!   of `Ctrl`, `Alt`, `Shift` and `Meta`, in that order, each followed by `+`, then one key named
//!   by its `KeyboardEvent.code`. Tab and Escape are never a chord's key. The library's
//!   `escapeChord` setter and the app's `chord.ts` check the same grammar.
//! - **Its tag:** [`etag`], over the document's compact bytes, members in the schema's order.
//! - **A stored document** today's rules refuse is read member by member ([`read_stored`]): each
//!   member that breaks its rule takes its default.

use serde_json::{Map, Value, json};

use crate::settings::{Problem, problem, type_of};

/// The most bytes of a `Preferences` body.
pub const MAX_BODY: usize = 4096;
/// The escape chord's default.
pub const DEFAULT_ESCAPE_CHORD: &str = "Ctrl+Alt+Shift+Enter";
/// `keyboard_layout`'s values: `auto`, `translated`, then the eight layouts in order.
pub const LAYOUTS: [&str; 10] = [
    "auto",
    "translated",
    "us",
    "gb",
    "de",
    "fr",
    "es",
    "it",
    "se",
    "jp",
];
/// `cmd_as_ctrl`'s values.
pub const CMD_AS_CTRL: [&str; 3] = ["auto", "on", "off"];
/// The members, in the schema's order.
pub const MEMBERS: [&str; 9] = [
    "escape_chord",
    "keyboard_layout",
    "cmd_as_ctrl",
    "muted",
    "screen_reader",
    "recent_targets",
    "notify",
    "palette_key",
    "input_takes_over",
];
/// `notify`'s kinds, in their order: a confirmation held, the agent waiting for
/// the person's reply, the agent asking for a person, a run that ended unfinished (failed, over
/// its budget or killed), and a run that ended (done or stopped).
pub const NOTIFY_KINDS: [&str; 5] = ["confirm", "reply", "request", "failed", "ended"];
/// A chord's modifiers, in the order a chord names them.
const MODIFIERS: [&str; 4] = ["Ctrl", "Alt", "Shift", "Meta"];
/// The keys a chord may end with, besides `KeyA`–`KeyZ`, `Digit0`–`Digit9` and `F1`–`F12`.
const NAMED_KEYS: [&str; 24] = [
    "Enter",
    "Space",
    "Backspace",
    "Insert",
    "Delete",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Backquote",
    "Minus",
    "Equal",
    "BracketLeft",
    "BracketRight",
    "Backslash",
    "Semicolon",
    "Quote",
    "Comma",
    "Period",
    "Slash",
];

/// The grammar, as `errors` and messages say it.
pub const CHORD_RULE: &str = "must be two or more of Ctrl, Alt, Shift and Meta, in that order, \
     each followed by +, then one key by its KeyboardEvent.code (KeyA, Digit1, F2, Enter, Slash, \
     …; never Tab or Escape)";

/// One person's preferences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preferences {
    pub escape_chord: String,
    pub keyboard_layout: String,
    pub cmd_as_ctrl: String,
    pub muted: bool,
    pub screen_reader: bool,
    /// Whether home shows the targets the person opened last.
    pub recent_targets: bool,
    /// The kinds of a run's news that notify the person, in [`NOTIFY_KINDS`]'
    /// order.
    pub notify: Vec<String>,
    /// Whether Ctrl+K (Cmd+K on a Mac) opens the web app's command palette.
    pub palette_key: bool,
    /// Whether a click or a key on an agent's desktop the person watches in the web app takes it
    /// over from the agent, and Escape twice pauses it.
    pub input_takes_over: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            escape_chord: DEFAULT_ESCAPE_CHORD.to_owned(),
            keyboard_layout: "auto".to_owned(),
            cmd_as_ctrl: "auto".to_owned(),
            muted: false,
            screen_reader: false,
            recent_targets: true,
            notify: NOTIFY_KINDS.map(str::to_owned).to_vec(),
            palette_key: true,
            input_takes_over: true,
        }
    }
}

/// Whether `key` is a key a chord may end with.
fn is_chord_key(key: &str) -> bool {
    let one_of = |prefix: &str, range: std::ops::RangeInclusive<u8>| {
        key.strip_prefix(prefix)
            .is_some_and(|rest| rest.len() == 1 && range.contains(&rest.as_bytes()[0]))
    };
    if one_of("Key", b'A'..=b'Z') || one_of("Digit", b'0'..=b'9') {
        return true;
    }
    if let Some(n) = key.strip_prefix('F') {
        // F1–F12, with no leading zero.
        return !n.starts_with('0') && n.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n));
    }
    NAMED_KEYS.contains(&key)
}

/// Whether `text` is an escape chord by the grammar.
pub fn is_chord(text: &str) -> bool {
    let parts: Vec<&str> = text.split('+').collect();
    let Some((key, modifiers)) = parts.split_last() else {
        return false;
    };
    if modifiers.len() < 2 || !is_chord_key(key) {
        return false;
    }
    // Each modifier once, in the order of MODIFIERS.
    let mut last = None;
    for m in modifiers {
        let Some(i) = MODIFIERS.iter().position(|x| x == m) else {
            return false;
        };
        if last.is_some_and(|l| i <= l) {
            return false;
        }
        last = Some(i);
    }
    true
}

/// A member's value, by its rule: `Err` says why it breaks it.
fn member(name: &str, v: &Value) -> Result<Value, String> {
    let one_of = |allowed: &[&str]| match v {
        Value::String(s) if allowed.contains(&s.as_str()) => Ok(v.clone()),
        _ => Err(format!(
            "must be one of {}, not {}",
            allowed.join(", "),
            match v {
                Value::String(s) => format!("{s:?}"),
                other => type_of(other).to_owned(),
            }
        )),
    };
    match name {
        "escape_chord" => match v {
            Value::String(s) if is_chord(s) => Ok(v.clone()),
            Value::String(_) => Err(CHORD_RULE.to_owned()),
            other => Err(format!("must be a string, not {}", type_of(other))),
        },
        "keyboard_layout" => one_of(&LAYOUTS),
        "cmd_as_ctrl" => one_of(&CMD_AS_CTRL),
        "notify" => {
            let Value::Array(items) = v else {
                return Err(format!("must be an array of kinds, not {}", type_of(v)));
            };
            let mut kinds: Vec<&str> = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(k) if NOTIFY_KINDS.contains(&k.as_str()) => {
                        if kinds.contains(&k.as_str()) {
                            return Err(format!("names {k:?} twice"));
                        }
                        kinds.push(k);
                    }
                    other => {
                        return Err(format!(
                            "must list kinds of {}, not {}",
                            NOTIFY_KINDS.join(", "),
                            match other {
                                Value::String(s) => format!("{s:?}"),
                                other => type_of(other).to_owned(),
                            }
                        ));
                    }
                }
            }
            // In the kinds' order, whatever the body's.
            Ok(Value::from(
                NOTIFY_KINDS
                    .iter()
                    .filter(|k| kinds.contains(k))
                    .copied()
                    .collect::<Vec<_>>(),
            ))
        }
        _ => match v {
            Value::Bool(_) => Ok(v.clone()),
            other => Err(format!("must be a boolean, not {}", type_of(other))),
        },
    }
}

fn from_members(fields: &Map<String, Value>) -> Preferences {
    let text = |k: &str| fields[k].as_str().unwrap_or_default().to_owned();
    Preferences {
        escape_chord: text("escape_chord"),
        keyboard_layout: text("keyboard_layout"),
        cmd_as_ctrl: text("cmd_as_ctrl"),
        muted: fields["muted"].as_bool().unwrap_or_default(),
        screen_reader: fields["screen_reader"].as_bool().unwrap_or_default(),
        recent_targets: fields["recent_targets"].as_bool().unwrap_or_default(),
        notify: fields["notify"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        palette_key: fields["palette_key"].as_bool().unwrap_or_default(),
        input_takes_over: fields["input_takes_over"].as_bool().unwrap_or_default(),
    }
}

/// Reads a request's body: every rule it breaks, each at its member's JSON Pointer (`""` for a
/// body that isn't an object).
pub fn check(doc: &Value) -> Result<Preferences, Vec<Problem>> {
    let Value::Object(fields) = doc else {
        return Err(vec![problem(
            "",
            format!(
                "the body must be a Preferences object, not {}",
                type_of(doc)
            ),
        )]);
    };
    let mut problems = Vec::new();
    let mut fields = fields.clone();
    for name in fields.keys() {
        if !MEMBERS.contains(&name.as_str()) {
            problems.push(problem(
                &format!("/{}", name.replace('~', "~0").replace('/', "~1")),
                format!("isn't a member of Preferences ({})", MEMBERS.join(", ")),
            ));
        }
    }
    for name in MEMBERS {
        match fields.get(name) {
            None => problems.push(problem(&format!("/{name}"), "is required")),
            Some(v) => match member(name, v) {
                Ok(normal) => {
                    fields.insert(name.to_owned(), normal);
                }
                Err(why) => problems.push(problem(&format!("/{name}"), why)),
            },
        }
    }
    if problems.is_empty() {
        Ok(from_members(&fields))
    } else {
        Err(problems)
    }
}

/// The preferences as their document, members in the schema's order.
pub fn document(p: &Preferences) -> Value {
    json!({
        "escape_chord": p.escape_chord,
        "keyboard_layout": p.keyboard_layout,
        "cmd_as_ctrl": p.cmd_as_ctrl,
        "muted": p.muted,
        "screen_reader": p.screen_reader,
        "recent_targets": p.recent_targets,
        "notify": p.notify,
        "palette_key": p.palette_key,
        "input_takes_over": p.input_takes_over,
    })
}

/// The tag: `"` + the first 32 hex digits of SHA-256 over the document's compact
/// JSON + `"`.
pub fn etag(p: &Preferences) -> String {
    crate::settings::etag(&document(p))
}

/// A stored document, read member by member: each member that is missing or breaks today's rule
/// takes its default, and the names of those members are answered with it.
pub fn read_stored(text: &str) -> (Preferences, Vec<&'static str>) {
    let parsed: Map<String, Value> = match serde_json::from_str(text) {
        Ok(Value::Object(fields)) => fields,
        _ => Map::new(),
    };
    let defaults = document(&Preferences::default());
    let mut fields = Map::new();
    let mut fell_back = Vec::new();
    for name in MEMBERS {
        let value = parsed.get(name).and_then(|v| member(name, v).ok());
        if value.is_none() {
            fell_back.push(name);
        }
        fields.insert(
            name.to_owned(),
            value.unwrap_or_else(|| defaults[name].clone()),
        );
    }
    (from_members(&fields), fell_back)
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    #[test]
    fn the_chord_grammar() {
        for good in [
            "Ctrl+Alt+Shift+Enter",
            "Ctrl+Alt+KeyQ",
            "Shift+Meta+F12",
            "Ctrl+Alt+Shift+Meta+Slash",
            "Alt+Shift+Digit0",
            "Ctrl+Meta+ArrowUp",
            "Alt+Meta+Backquote",
            "Ctrl+Shift+Space",
            "Ctrl+Alt+F10",
            "Ctrl+Alt+F1",
            "Alt+Shift+Meta+PageDown",
            "Ctrl+Alt+Shift+KeyK",
        ] {
            assert!(is_chord(good), "{good}");
        }
        for bad in [
            "Ctrl+KeyQ",
            "Alt+Ctrl+KeyQ",
            "Ctrl+Alt+Tab",
            "Ctrl+Alt+Escape",
            "Ctrl+Alt+keyq",
            "Ctrl+Alt+Q",
            "Ctrl+Alt+F13",
            "Ctrl+Alt+F0",
            "Ctrl+Alt+F01",
            "Ctrl+Alt+F+1",
            "Ctrl+Alt+Shift+Enter ",
            " Ctrl+Alt+Shift+Enter",
            "Ctrl+Alt+Shift+Enter\n",
            "",
            "Ctrl+Ctrl+KeyQ",
            "Ctrl+Alt+ShiftLeft",
            "ctrl+alt+KeyQ",
            "Ctrl+Alt+",
            "Ctrl+Alt+Shift",
            "Shift+KeyQ",
            "Meta+KeyQ",
            "Ctrl+Alt+Enter+KeyQ",
            "Ctrl+Alt+KeyAB",
            "Ctrl+Alt+Digit10",
            "Ctrl+Alt+Shift+Meta+Ctrl+KeyA",
        ] {
            assert!(!is_chord(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_stored_document_falls_back_member_by_member() {
        let (p, fell) = read_stored(
            r#"{"escape_chord":"Ctrl+KeyQ","keyboard_layout":"de","cmd_as_ctrl":"off","muted":1}"#,
        );
        assert_eq!(
            fell,
            [
                "escape_chord",
                "muted",
                "screen_reader",
                "recent_targets",
                "notify",
                "palette_key",
                "input_takes_over"
            ]
        );
        assert_eq!(p.escape_chord, DEFAULT_ESCAPE_CHORD);
        assert_eq!(
            (p.keyboard_layout.as_str(), p.cmd_as_ctrl.as_str()),
            ("de", "off")
        );
        assert!(
            !p.muted && !p.screen_reader && p.recent_targets && p.palette_key && p.input_takes_over
        );
        // A row from before `recent_targets` (with five members) has it on.
        let (p, fell) = read_stored(
            r#"{"escape_chord":"Ctrl+Alt+KeyQ","keyboard_layout":"de","cmd_as_ctrl":"off","muted":true,"screen_reader":true}"#,
        );
        assert_eq!(
            fell,
            [
                "recent_targets",
                "notify",
                "palette_key",
                "input_takes_over"
            ]
        );
        assert!(
            p.muted && p.screen_reader && p.recent_targets && p.palette_key && p.input_takes_over
        );
        let (p, fell) = read_stored(r#"{"recent_targets":false}"#);
        assert_eq!(fell.len(), 8);
        assert!(!p.recent_targets);
        // A row from before `palette_key` has it on; a stored `false` is kept, and one that isn't a
        // boolean falls back to on.
        let (p, fell) = read_stored(r#"{"palette_key":false}"#);
        assert!(!fell.contains(&"palette_key"));
        assert!(!p.palette_key);
        let (p, fell) = read_stored(r#"{"palette_key":"off"}"#);
        assert!(fell.contains(&"palette_key"));
        assert!(p.palette_key);
        // A row from before `input_takes_over` has it on; a stored `false`
        // is kept, and one that isn't a boolean falls back to on.
        let (p, fell) = read_stored(r#"{"palette_key":false}"#);
        assert!(fell.contains(&"input_takes_over") && p.input_takes_over);
        let (p, fell) = read_stored(r#"{"input_takes_over":false}"#);
        assert!(!fell.contains(&"input_takes_over") && !p.input_takes_over);
        let (p, fell) = read_stored(r#"{"input_takes_over":"off"}"#);
        assert!(fell.contains(&"input_takes_over") && p.input_takes_over);
        let (p, fell) = read_stored("not json");
        assert_eq!((p, fell.len()), (Preferences::default(), 9));
        // A stored `notify` that breaks the rule falls back; one in another order
        // is read in the kinds' order.
        let (p, fell) = read_stored(r#"{"notify":["ended","confirm"]}"#);
        assert!(!fell.contains(&"notify"));
        assert_eq!(p.notify, ["confirm", "ended"]);
        let (p, fell) = read_stored(r#"{"notify":["confirm","nope"]}"#);
        assert!(fell.contains(&"notify"));
        assert_eq!(p.notify, NOTIFY_KINDS);
        let defaults = Preferences::default();
        let (p, fell) = read_stored(&document(&defaults).to_string());
        assert_eq!((p, fell.len()), (defaults, 0));
    }

    #[test]
    fn notify_is_a_set_of_kinds() {
        let mut doc = document(&Preferences::default());
        doc["notify"] = json!(["ended", "confirm"]);
        assert_eq!(check(&doc).unwrap().notify, ["confirm", "ended"]);
        doc["notify"] = json!([]);
        assert!(check(&doc).unwrap().notify.is_empty());
        for (bad, why) in [
            (json!("confirm"), "must be an array of kinds, not a string"),
            (json!(["confirm", "confirm"]), "names \"confirm\" twice"),
            (
                json!(["mail"]),
                "must list kinds of confirm, reply, request, failed, ended, not \"mail\"",
            ),
            (json!([1]), "not a number"),
        ] {
            doc["notify"] = bad.clone();
            let problems = check(&doc).unwrap_err();
            assert_eq!(problems.len(), 1, "{bad}");
            assert_eq!(problems[0].pointer, "/notify");
            assert!(
                problems[0].message.contains(why),
                "{bad}: {}",
                problems[0].message
            );
        }
    }

    #[test]
    fn the_tag_is_over_the_compact_document() {
        let p = Preferences::default();
        assert_eq!(
            document(&p).to_string(),
            r#"{"escape_chord":"Ctrl+Alt+Shift+Enter","keyboard_layout":"auto","cmd_as_ctrl":"auto","muted":false,"screen_reader":false,"recent_targets":true,"notify":["confirm","reply","request","failed","ended"],"palette_key":true,"input_takes_over":true}"#
        );
        let digest = Sha256::digest(document(&p).to_string().as_bytes());
        assert_eq!(etag(&p), format!("\"{}\"", &salsa_ipc::hex(&digest)[..32]));
        assert_eq!(etag(&p).len(), 34);
    }
}

// ---------------------------------------------------------------------------------------------
// The store's `preferences` table

/// A principal's preferences as the store holds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub preferences: Preferences,
    /// When they were last written (Unix seconds); `None` for a principal with no row.
    pub updated_at: Option<i64>,
}

/// Why `preferences_put`'s write was refused.
#[derive(Debug)]
pub enum Refusal {
    /// `If-None-Match: *`: the preferences always exist.
    Exists,
    /// `If-Match` named a tag that isn't the current one.
    Stale,
    Store(anyhow::Error),
}

/// `principal`'s row, read member by member, or the defaults with no row.
fn read(conn: &crate::db::Connection, principal: &str) -> anyhow::Result<Stored> {
    use crate::db::OptionalExtension as _;
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT document, updated_at FROM preferences WHERE principal = ?1",
            [principal],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((text, updated_at)) = row else {
        return Ok(Stored {
            preferences: Preferences::default(),
            updated_at: None,
        });
    };
    let (preferences, mut fell_back) = read_stored(&text);
    // A member the row doesn't hold came after it was written (`recent_targets`): its default,
    // with no warning. One it holds that breaks today's rule is warned of.
    if let Ok(Value::Object(stored)) = serde_json::from_str::<Value>(&text) {
        fell_back.retain(|m| stored.contains_key(*m));
    }
    if !fell_back.is_empty() {
        tracing::warn!(
            principal,
            members = ?fell_back,
            "preferences: a stored member breaks today's rules; answered as its default"
        );
    }
    Ok(Stored {
        preferences,
        updated_at: Some(updated_at),
    })
}

impl crate::store::Store {
    /// `principal`'s preferences: the defaults, with no `updated_at`, until the first write.
    pub fn preferences(&self, principal: &str) -> anyhow::Result<Stored> {
        read(&self.conn, principal)
    }

    /// `preferences_put`: writes `preferences` as `principal`'s if `precondition` holds against
    /// the tag of what [`Store::preferences`](crate::store::Store::preferences) answers now, the
    /// check and the write in one transaction.
    pub fn put_preferences_if(
        &mut self,
        principal: &str,
        preferences: &Preferences,
        precondition: &salsa_ipc::keys::Precondition,
        now: i64,
    ) -> Result<Stored, Refusal> {
        use salsa_ipc::keys::Precondition;
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)
            .map_err(|e| Refusal::Store(e.into()))?;
        let current = read(&tx, principal).map_err(Refusal::Store)?;
        match precondition {
            Precondition::Absent => return Err(Refusal::Exists),
            Precondition::Exists => {}
            Precondition::Etag(tag) if *tag == etag(&current.preferences) => {}
            Precondition::Etag(_) => return Err(Refusal::Stale),
        }
        tx.execute(
            "INSERT INTO preferences (principal, document, updated_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT (principal) DO UPDATE SET document = ?2, updated_at = ?3",
            crate::db::params![principal, document(preferences).to_string(), now],
        )
        .map_err(|e| Refusal::Store(e.into()))?;
        tx.commit().map_err(|e| Refusal::Store(e.into()))?;
        Ok(Stored {
            preferences: preferences.clone(),
            updated_at: Some(now),
        })
    }
}
