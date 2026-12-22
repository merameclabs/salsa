//! Speech to text: the LLM provider an admin chose to transcribe what a
//! person says aloud, a task or a message, and the model it does so with. One row at most,
//! `speech`; none is off. It names a provider, so removing that provider turns speech off.
//!
//! - **Which providers can:** those of [`KINDS`], OpenAI's (its transcription endpoint, with a
//!   transcription model) and Google's (a Gemini model's audio input, the provider's own model by
//!   default). Anthropic's API takes no audio.
//! - **What is kept** is the choice alone: a clip and its words are never the store's.

use crate::db::{OptionalExtension, params};
use anyhow::Result;
use serde_json::{Value, json};

use crate::store::Store;

/// The kinds of provider that transcribe.
pub const KINDS: [&str; 2] = ["openai", "gemini"];

/// The model a provider of `kind` transcribes with when the admin names none: OpenAI's
/// transcription model, or the provider's own `model` (a Gemini model hears audio).
pub fn default_model(kind: &str, model: &str) -> String {
    match kind {
        "openai" => "gpt-4o-transcribe".to_owned(),
        _ => model.to_owned(),
    }
}

/// Checks the model's name: 1 to 128 of letters, digits, `.`, `_` and `-`, since Gemini's is a
/// segment of the request's path.
pub fn check_model(model: &str) -> Result<(), String> {
    if model.is_empty()
        || model.len() > crate::providers::MAX_MODEL
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!(
            "the model must be 1 to {} letters, digits, dots, underscores and hyphens",
            crate::providers::MAX_MODEL
        ));
    }
    Ok(())
}

/// The speech choice, as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speech {
    pub provider: String,
    pub model: String,
    pub updated_at: i64,
}

/// `{"provider", "model"}` of a choice, or of none (off): what [`etag`] is taken over.
pub fn document(speech: Option<&Speech>) -> Value {
    json!({
        "provider": speech.map(|s| &s.provider),
        "model": speech.map(|s| &s.model),
    })
}

/// The tag of a choice, or of none: so that a write names what it read, off included.
pub fn etag(speech: Option<&Speech>) -> String {
    crate::settings::etag(&document(speech))
}

/// Why [`Store::put_speech`] wrote nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The tag isn't the choice's now.
    Stale,
    /// No provider of that name.
    NoProvider,
    /// A provider of a kind that doesn't transcribe: its kind.
    CantTranscribe(String),
    /// The model's name breaks [`check_model`]'s rule: why.
    Model(String),
}

fn read(conn: &crate::db::Connection) -> crate::db::Result<Option<Speech>> {
    conn.prepare_cached("SELECT provider, model, updated_at FROM speech WHERE id = 1")?
        .query_row([], |r| {
            Ok(Speech {
                provider: r.get(0)?,
                model: r.get(1)?,
                updated_at: r.get(2)?,
            })
        })
        .optional()
}

impl Store {
    /// The provider that transcribes, and its model; `None`: speech is off.
    pub fn speech(&self) -> Result<Option<Speech>> {
        Ok(read(&self.conn)?)
    }

    /// `admin_speech_put`: the provider `choice` names transcribes with its model (the kind's
    /// default, [`default_model`], when `None`), or with `None` speech is off; if `etag` is the
    /// choice's now (`None`: whatever it is, `If-Match: *`). Audited as `actor` (`speech.set`), in
    /// one transaction with the checks.
    pub fn put_speech(
        &mut self,
        choice: Option<(&str, Option<&str>)>,
        etag: Option<&str>,
        actor: &str,
        now: i64,
    ) -> Result<Result<Option<Speech>, Refusal>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let before = read(&tx)?;
        if etag.is_some_and(|tag| self::etag(before.as_ref()) != tag) {
            return Ok(Err(Refusal::Stale));
        }
        let event = match choice {
            Some((name, model)) => {
                let Some(provider) = crate::providers::named(&tx, name)? else {
                    return Ok(Err(Refusal::NoProvider));
                };
                let kind = &provider.settings.kind;
                if !KINDS.contains(&kind.as_str()) {
                    return Ok(Err(Refusal::CantTranscribe(kind.clone())));
                }
                let model = model.map_or_else(
                    || default_model(kind, &provider.settings.model),
                    str::to_owned,
                );
                if let Err(why) = check_model(&model) {
                    return Ok(Err(Refusal::Model(why)));
                }
                tx.execute(
                    "INSERT INTO speech (id, provider, model, updated_at) VALUES (1, ?1, ?2, ?3) \
                     ON CONFLICT(id) DO UPDATE SET provider = ?1, model = ?2, updated_at = ?3",
                    params![name, model, now],
                )?;
                crate::audit::Event::SpeechSet {
                    provider: Some(name.to_owned()),
                    model: Some(model),
                }
            }
            None => {
                tx.execute("DELETE FROM speech WHERE id = 1", [])?;
                crate::audit::Event::SpeechSet {
                    provider: None,
                    model: None,
                }
            }
        };
        crate::audit::append(&tx, actor, "speech", &event, now)?;
        let written = read(&tx)?;
        tx.commit()?;
        Ok(Ok(written))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::Settings;
    use salsa_ipc::keys::Precondition;

    fn provider(store: &mut Store, name: &str, kind: &str, model: &str) {
        let settings = Settings {
            kind: kind.into(),
            model: model.into(),
            base_url: crate::providers::vendor_base_url(kind).unwrap().into(),
            roles: vec!["ops".into()],
            run_tokens: crate::providers::DEFAULT_RUN_TOKENS,
            ca_certificates: String::new(),
        };
        store
            .put_provider(name, &settings, true, &Precondition::Absent, "u-admin", 1)
            .unwrap()
            .unwrap();
    }

    #[test]
    fn speech_names_a_provider_that_transcribes_and_goes_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        provider(&mut store, "claude", "anthropic", "claude-opus-5-5");
        provider(&mut store, "gpt", "openai", "gpt-6.2-sol");
        provider(&mut store, "gemini", "gemini", "gemini-3.8-flash");
        assert_eq!(store.speech().unwrap(), None);
        let off = etag(None);
        assert_eq!(
            store
                .put_speech(Some(("claude", None)), Some(&off), "u-admin", 2)
                .unwrap()
                .unwrap_err(),
            Refusal::CantTranscribe("anthropic".into())
        );
        assert_eq!(
            store
                .put_speech(Some(("nope", None)), Some(&off), "u-admin", 2)
                .unwrap()
                .unwrap_err(),
            Refusal::NoProvider
        );
        // OpenAI's transcribes with its transcription model by default.
        let set = store
            .put_speech(Some(("gpt", None)), Some(&off), "u-admin", 2)
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            (set.provider.as_str(), set.model.as_str()),
            ("gpt", "gpt-4o-transcribe")
        );
        assert_eq!(store.speech().unwrap().as_ref(), Some(&set));
        // A write that read an older choice is refused.
        assert_eq!(
            store
                .put_speech(None, Some(&off), "u-admin", 3)
                .unwrap()
                .unwrap_err(),
            Refusal::Stale
        );
        // Gemini's hears with the provider's own model, or the one named.
        let tag = etag(Some(&set));
        let gemini = store
            .put_speech(Some(("gemini", None)), Some(&tag), "u-admin", 3)
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(gemini.model, "gemini-3.8-flash");
        let named = store
            .put_speech(
                Some(("gemini", Some("gemini-3.8-pro"))),
                Some(&etag(Some(&gemini))),
                "u-admin",
                4,
            )
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(named.model, "gemini-3.8-pro");
        assert!(matches!(
            store
                .put_speech(Some(("gemini", Some("a/b"))), None, "u-admin", 4)
                .unwrap()
                .unwrap_err(),
            Refusal::Model(_)
        ));
        // Removing the provider turns speech off.
        store
            .delete_provider("gemini", &Precondition::Exists, "u-admin", 5)
            .unwrap()
            .unwrap();
        assert_eq!(store.speech().unwrap(), None);
        // Off, by the admin, audited.
        let set = store
            .put_speech(Some(("gpt", None)), Some(&off), "u-admin", 6)
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .put_speech(None, Some(&etag(Some(&set))), "u-admin", 7)
                .unwrap()
                .unwrap(),
            None
        );
        assert_eq!(store.speech().unwrap(), None);
    }
}
