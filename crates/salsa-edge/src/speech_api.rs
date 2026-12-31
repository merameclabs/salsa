//! Speech to text: a task or a message said aloud, transcribed by the
//! LLM provider an admin chose, for the person to read, edit and send as typed words.
//! `admin_speech_get` and `admin_speech_put` at `/api/v1/admin/speech`, after the admin
//! check; `speech_transcribe` at `POST /api/v1/speech/transcriptions`, a person's or a service
//! principal's (an embedder's backend).
//!
//! - **The choice** is `SpeechSettings`: a provider of a kind that transcribes (OpenAI's, or
//!   Google's: [`salsa_control::speech::KINDS`]) and its model, or none (off). Removing the
//!   provider turns speech off. Audited as the caller: `speech.set`.
//! - **Who may transcribe:** those who may use the provider that transcribes, by its roles, as a
//!   run on it ([`crate::providers_api::usable`]). `provider_list` says whether the caller may
//!   (`speech`), so the app shows the microphone only then.
//! - **The clip** is the body, as the browser recorded it: `audio/webm` (Opus), `audio/mp4` (AAC,
//!   Safari's) or `audio/ogg`, of at most [`MAX_CLIP`] bytes, the most two minutes ([`MAX_SECONDS`],
//!   where the app stops a recording) take at the bitrates browsers record at. One over it, or of
//!   another type, is refused with the reason before it reaches the provider; so is one past the
//!   caller's rate ([`Rate`]).
//! - **To the provider** it goes as any of a run's requests do, through the dialer with the key
//!   the keys process holds ([`crate::runs::provider::send`]): to OpenAI's transcription endpoint
//!   (`/audio/transcriptions`), or as a Gemini model's audio input (`generateContent`).
//! - **The answer** is `{text, trouble}`: the words, or why there are none, in words for the
//!   person (the provider unreachable or refusing).
//! - **Nothing is kept:** the clip and its words are never stored, recorded, audited or logged.
//!   What the person sends with them is a message as any typed one is.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use base64::Engine as _;
use salsa_control::Principal;
use salsa_control::providers::Provider;
use salsa_control::speech::{self, Refusal, Speech};
use salsa_control::store::rfc3339;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin_api::{json_body_within, precondition, tagged};
use crate::api::{ApiError, Code, FieldError, Limited};
use crate::app_api::{body_error, no_query, unknown_members};
use crate::runs::provider;

/// The longest clip, in seconds: the app stops a recording there.
pub const MAX_SECONDS: u64 = 120;
/// The most bytes of a clip: two minutes at about 128 kbit/s, more than a browser's Opus or AAC
/// voice takes.
pub const MAX_CLIP: usize = 2 * 1024 * 1024;
/// The media types a clip may be, without their parameters (`;codecs=opus`).
pub const MEDIA: [&str; 3] = ["audio/webm", "audio/mp4", "audio/ogg"];
/// How many clips a caller may send at once, and how many a minute after that.
pub const PER_MINUTE: u32 = 10;
/// The most bytes of `admin_speech_put`'s body.
const MAX_BODY: usize = 4096;
const MEMBERS: [&str; 2] = ["provider", "model"];
/// What a Gemini model is asked with the clip.
const GEMINI_ASK: &str = "Transcribe this recording of a person speaking, word for word, in the \
    language they speak. Answer with the words alone: no notes, labels or quotation marks. If \
    nothing is said, answer with nothing.";

/// `AdminSpeech`: `{provider, model, updated_at, etag}`, each null but the tag when speech is off.
fn admin_speech(s: Option<&Speech>) -> Value {
    json!({
        "provider": s.map(|s| &s.provider),
        "model": s.map(|s| &s.model),
        "updated_at": s.map(|s| rfc3339(s.updated_at)),
        "etag": speech::etag(s),
    })
}

/// `GET /admin/speech`.
pub(crate) async fn get(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    no_query(uri, "admin_speech_get")?;
    let now = state
        .db
        .run(|s| s.speech())
        .await
        .map_err(ApiError::store_failed)?;
    Ok(tagged(StatusCode::OK, admin_speech(now.as_ref())))
}

/// `SpeechSettings`, checked: the provider, and the model if named; `None`: off.
#[allow(clippy::type_complexity)]
fn check(doc: &Value) -> Result<Option<(String, Option<String>)>, Vec<FieldError>> {
    let Some(fields) = doc.as_object() else {
        return Err(vec![body_error("", "the body must be a JSON object")]);
    };
    let mut errors = unknown_members(fields, &MEMBERS, "SpeechSettings");
    let provider = match fields.get("provider") {
        Some(Value::Null) => None,
        Some(Value::String(name)) if salsa_ipc::control::valid_target_name(name) => {
            Some(name.clone())
        }
        Some(_) => {
            errors.push(body_error(
                "/provider",
                "must be a provider's name, or null for off",
            ));
            None
        }
        None => {
            errors.push(body_error(
                "/provider",
                "is required: a provider's name, or null",
            ));
            None
        }
    };
    let model = match fields.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(m)) if m.is_empty() => None,
        Some(Value::String(m)) => {
            if let Err(e) = speech::check_model(m) {
                errors.push(body_error("/model", e));
            }
            Some(m.clone())
        }
        Some(_) => {
            errors.push(body_error("/model", "must be a string"));
            None
        }
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(provider.map(|p| (p, model)))
}

/// `PUT /admin/speech`: 200 with the choice as it is now.
pub(crate) async fn put(
    state: &AppState,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_speech_put")?;
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let choice = check(&doc).map_err(ApiError::fields)?;
    // Speech to text is always set, on or off: there is nothing to create.
    let tag = match precondition(headers, true)? {
        salsa_ipc::keys::Precondition::Etag(tag) => Some(tag),
        salsa_ipc::keys::Precondition::Absent => {
            return Err(ApiError::new(
                Code::Exists,
                "speech to text is always set, on or off: send If-Match with the ETag you read",
            ));
        }
        salsa_ipc::keys::Precondition::Exists => None,
    };
    let now = salsa_control::store::now();
    let written = state
        .db
        .run(move |s| {
            let choice = choice.as_ref().map(|(p, m)| (p.as_str(), m.as_deref()));
            s.put_speech(choice, tag.as_deref(), &actor, now)
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refusal| match refusal {
            Refusal::Stale => ApiError::new(
                Code::Stale,
                "speech to text changed since its ETag was read: read it again",
            ),
            Refusal::NoProvider => {
                ApiError::fields(vec![body_error("/provider", "no such provider")])
            }
            Refusal::CantTranscribe(kind) => ApiError::fields(vec![body_error(
                "/provider",
                format!(
                    "a provider of kind {kind} can't transcribe: choose one of kind {}",
                    speech::KINDS.join(" or ")
                ),
            )]),
            Refusal::Model(why) => ApiError::fields(vec![body_error("/model", why)]),
        })?;
    tracing::info!(
        provider = written.as_ref().map(|s| s.provider.as_str()),
        "admin: speech to text set"
    );
    Ok(tagged(StatusCode::OK, admin_speech(written.as_ref())))
}

/// The provider that transcribes for `principal`, and its model: `None` when speech is off, or
/// when it is a provider they may not use.
pub(crate) async fn transcriber(
    state: &AppState,
    principal: &Principal,
) -> Result<Option<(Provider, String)>, ApiError> {
    let Some(choice) = state
        .db
        .run(|s| s.speech())
        .await
        .map_err(ApiError::store_failed)?
    else {
        return Ok(None);
    };
    Ok(crate::providers_api::usable(state, principal)
        .await?
        .into_iter()
        .find(|p| p.name == choice.provider)
        .map(|p| (p, choice.model)))
}

/// Each caller's clips: a bucket of [`PER_MINUTE`], refilled continuously. In the node's memory:
/// a clip is answered by the node it reaches, and each node holds a caller to the rate.
#[derive(Debug, Default)]
pub(crate) struct Rate {
    buckets: Mutex<HashMap<String, (f64, Instant)>>,
}

impl Rate {
    /// Takes one of `who`'s clips at `now`, or says in how many seconds one is back.
    fn take(&self, who: &str, now: Instant) -> Result<(), u64> {
        let full = f64::from(PER_MINUTE);
        let per_second = full / 60.0;
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        // A full bucket needs no entry: those of callers gone quiet go.
        if buckets.len() > 1024 {
            buckets.retain(|_, (left, at)| {
                *left + now.saturating_duration_since(*at).as_secs_f64() * per_second < full
            });
        }
        let (left, at) = buckets.entry(who.to_owned()).or_insert((full, now));
        let now_left =
            (*left + now.saturating_duration_since(*at).as_secs_f64() * per_second).min(full);
        if now_left < 1.0 {
            return Err(((1.0 - now_left) / per_second).ceil() as u64);
        }
        (*left, *at) = (now_left - 1.0, now);
        Ok(())
    }
}

/// The clip's media type, without its parameters: one of [`MEDIA`].
fn media_of(headers: &HeaderMap) -> Option<&'static str> {
    let sent = headers
        .get(axum::http::header::CONTENT_TYPE)?
        .to_str()
        .ok()?;
    let bare = sent.split(';').next()?.trim().to_ascii_lowercase();
    MEDIA.into_iter().find(|m| *m == bare)
}

/// `POST /speech/transcriptions`: `{text, trouble}`.
pub(crate) async fn transcribe(
    state: &AppState,
    principal: &Principal,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Value, ApiError> {
    no_query(uri, "speech_transcribe")?;
    let Some((provider, model)) = transcriber(state, principal).await? else {
        return Err(ApiError::new(
            Code::Forbidden,
            "speech to text isn't set up for you: an admin chooses a provider that transcribes \
             under Agents, Model providers",
        ));
    };
    let Some(media) = media_of(headers) else {
        return Err(ApiError::fields(vec![body_error(
            "",
            format!("a clip must be audio: {}", MEDIA.join(", ")),
        )]));
    };
    let too_long = || {
        ApiError::new(
            Code::TooLarge,
            format!(
                "a clip may be at most {} minutes ({} MiB), and this one is longer: say it in \
                 parts",
                MAX_SECONDS / 60,
                MAX_CLIP / (1024 * 1024)
            ),
        )
    };
    let clip = crate::api::read_body(headers, body, MAX_CLIP)
        .await
        .map_err(|e| {
            if e.code == Code::TooLarge {
                too_long()
            } else {
                e
            }
        })?;
    if clip.is_empty() {
        return Err(ApiError::fields(vec![body_error(
            "",
            "the clip is empty: nothing was recorded",
        )]));
    }
    if let Err(retry_after) = state.runs.speech.take(principal.id(), Instant::now()) {
        return Err(ApiError::limited(
            format!("you may send {PER_MINUTE} clips a minute; retry after {retry_after} s"),
            Limited {
                retry_after,
                limit: "speech_per_minute",
            },
        ));
    }
    let bytes = clip.len();
    let (text, trouble) = match ask(state, &provider, &model, media, &clip).await {
        Ok(text) => (Some(text), None),
        Err(why) => (None, Some(why)),
    };
    drop(clip);
    // Neither the clip nor its words: who, by which provider, how much, and whether it worked.
    tracing::info!(
        by = %principal.id(),
        provider = %provider.name,
        bytes,
        transcribed = text.is_some(),
        "speech transcribed"
    );
    Ok(json!({"text": text, "trouble": trouble}))
}

/// The request that asks `provider` (of kind `kind`) for the words of `clip`, of type `media`,
/// with `model`: its path, body and media type.
fn request(kind: &str, model: &str, media: &str, clip: &[u8]) -> Result<provider::Request, String> {
    speech::check_model(model)?;
    match kind {
        "openai" => {
            let boundary = format!(
                "salsa-{:016x}",
                getrandom::u64().map_err(|e| format!("getrandom: {e}"))?
            );
            let extension = media.trim_start_matches("audio/");
            let mut body = Vec::with_capacity(clip.len() + 512);
            for (name, value) in [("model", model), ("response_format", "json")] {
                body.extend_from_slice(
                    format!(
                        "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n\
                         {value}\r\n"
                    )
                    .as_bytes(),
                );
            }
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; \
                     filename=\"clip.{extension}\"\r\nContent-Type: {media}\r\n\r\n"
                )
                .as_bytes(),
            );
            body.extend_from_slice(clip);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            Ok(provider::Request {
                path: "/audio/transcriptions".into(),
                betas: Vec::new(),
                body,
                content_type: format!("multipart/form-data; boundary={boundary}"),
            })
        }
        "gemini" => {
            let doc = json!({
                "contents": [{
                    "role": "user",
                    "parts": [
                        {"text": GEMINI_ASK},
                        {"inline_data": {
                            "mime_type": media,
                            "data": base64::engine::general_purpose::STANDARD.encode(clip),
                        }},
                    ],
                }],
            });
            Ok(provider::Request {
                path: format!("/v1beta/models/{model}:generateContent"),
                betas: Vec::new(),
                body: serde_json::to_vec(&doc).map_err(|e| e.to_string())?,
                content_type: provider::JSON.into(),
            })
        }
        other => Err(format!("a provider of kind {other} can't transcribe")),
    }
}

/// The words of a provider's 200: OpenAI's `text`, or the text of a Gemini answer's first
/// candidate.
fn words(kind: &str, answer: &Value) -> Option<String> {
    let text = if kind == "openai" {
        answer.get("text")?.as_str()?.to_owned()
    } else {
        answer
            .pointer("/candidates/0/content/parts")?
            .as_array()?
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<String>()
    };
    Some(text.trim().to_owned())
}

/// Sends `clip` to `provider` to transcribe with `model`: the words, or why none came, in words
/// for the person.
async fn ask(
    state: &AppState,
    provider: &Provider,
    model: &str,
    media: &str,
    clip: &[u8],
) -> Result<String, String> {
    let named = &provider.name;
    let kind = provider.settings.kind.as_str();
    let request = request(kind, model, media, clip)
        .map_err(|why| format!("The provider {named} can't transcribe: {why}."))?;
    let key = match crate::runs::provider_key(state, provider).await {
        Ok(Some(key)) => key,
        Ok(None) => return Err(format!("The provider {named} has no key.")),
        Err(e) => return Err(format!("The provider {named}'s key couldn't be read: {e}")),
    };
    let Some(egress) = state.runs.egress.clone() else {
        return Err("This server has no egress to providers.".into());
    };
    let user_agent = format!("salsa/{}", state.config.server_version);
    let sent = provider::send(egress.as_ref(), provider, &key, request, &user_agent).await;
    drop(key);
    let answer = sent.map_err(|t| format!("The provider {named} couldn't answer: {}.", t.why))?;
    if !(200..300).contains(&answer.status) {
        tracing::warn!(provider = %named, status = answer.status, "a transcription was refused");
        return Err(format!(
            "The provider {named} answered {}{}.",
            answer.status,
            crate::runs::error_words(&answer.body)
        ));
    }
    serde_json::from_slice::<Value>(&answer.body)
        .ok()
        .and_then(|v| words(kind, &v))
        .ok_or_else(|| format!("The provider {named}'s answer holds no words."))
}

#[cfg(test)]
#[path = "speech_api_tests.rs"]
mod api_tests;

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_caller_has_ten_clips_a_minute() {
        let rate = Rate::default();
        let t0 = Instant::now();
        for _ in 0..PER_MINUTE {
            rate.take("u-a", t0).unwrap();
        }
        assert_eq!(rate.take("u-a", t0), Err(6));
        // Another caller has their own.
        rate.take("u-b", t0).unwrap();
        // One comes back every six seconds, and never more than ten are kept.
        rate.take("u-a", t0 + Duration::from_secs(6)).unwrap();
        assert!(rate.take("u-a", t0 + Duration::from_secs(7)).is_err());
        let later = t0 + Duration::from_secs(600);
        for _ in 0..PER_MINUTE {
            rate.take("u-a", later).unwrap();
        }
        assert!(rate.take("u-a", later).is_err());
    }

    #[test]
    fn a_clip_goes_to_openai_as_a_file_and_to_gemini_as_audio() {
        let clip = b"\x1aE\xdf\xa3 clip";
        let openai = request("openai", "gpt-4o-transcribe", "audio/webm", clip).unwrap();
        assert_eq!(openai.path, "/audio/transcriptions");
        let boundary = openai
            .content_type
            .strip_prefix("multipart/form-data; boundary=")
            .unwrap();
        let body = String::from_utf8_lossy(&openai.body);
        assert!(
            body.contains("name=\"model\"\r\n\r\ngpt-4o-transcribe\r\n"),
            "{body}"
        );
        assert!(
            body.contains(
                "name=\"file\"; filename=\"clip.webm\"\r\nContent-Type: audio/webm\r\n\r\n"
            ),
            "{body}"
        );
        assert!(openai.body.windows(clip.len()).any(|w| w == clip));
        assert!(body.ends_with(&format!("\r\n--{boundary}--\r\n")));
        let gemini = request("gemini", "gemini-3.8-flash", "audio/mp4", clip).unwrap();
        assert_eq!(
            gemini.path,
            "/v1beta/models/gemini-3.8-flash:generateContent"
        );
        let doc: Value = serde_json::from_slice(&gemini.body).unwrap();
        assert_eq!(
            doc.pointer("/contents/0/parts/1/inline_data/mime_type"),
            Some(&json!("audio/mp4"))
        );
        assert!(request("gemini", "models/../x", "audio/mp4", clip).is_err());
        assert!(request("anthropic", "claude-opus-5-5", "audio/mp4", clip).is_err());
        assert_eq!(
            words("openai", &json!({"text": " Open the logs. "})).as_deref(),
            Some("Open the logs.")
        );
        assert_eq!(
            words(
                "gemini",
                &json!({"candidates": [{"content": {"parts": [{"text": "Open "}, {"text": "the logs.\n"}]}}]})
            )
            .as_deref(),
            Some("Open the logs.")
        );
        assert_eq!(words("openai", &json!({"error": {}})), None);
    }

    #[test]
    fn a_clip_is_one_of_the_audio_types() {
        let typed = |t: &str| {
            let mut h = HeaderMap::new();
            h.insert(axum::http::header::CONTENT_TYPE, t.parse().unwrap());
            media_of(&h)
        };
        assert_eq!(typed("audio/webm;codecs=opus"), Some("audio/webm"));
        assert_eq!(typed("Audio/MP4"), Some("audio/mp4"));
        assert_eq!(typed("audio/ogg; codecs=opus"), Some("audio/ogg"));
        assert_eq!(typed("video/webm"), None);
        assert_eq!(typed("application/json"), None);
        assert_eq!(media_of(&HeaderMap::new()), None);
    }
}
