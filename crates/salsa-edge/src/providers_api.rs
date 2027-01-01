//! LLM providers (Agents in the app), as an admin sets them up: `admin_provider_list`, `admin_provider_put`,
//! `admin_provider_delete` and `admin_provider_test` under `/api/v1/admin/providers`, after the admin check; and
//! `provider_list` under `/api/v1/providers`, the ones a person may run tasks on.
//!
//! - **A provider** is named as a target is. Its settings are `ProviderSettings`: its kind
//!   (`anthropic`, `openai` or `gemini`), model, base URL, the roles whose users may use it, a run's token budget, and
//!   the CA certificates its connection trusts beside the web PKI's (PEM, optional).
//! - **Its key** is written with a `PUT` (`key`, required to create one and to change its base
//!   URL or its CA certificates, else optional), into the keys process (`keys/vault/providers/`), bound to no target. It
//!   is never answered, logged or audited: an answer says only whether one is set, and when it
//!   was written. A kept key is never sent to a base URL it wasn't written with.
//! - **The order:** the body, the precondition, the provider as the store holds it, then the key,
//!   then the store's write, which checks the precondition again in its transaction. A delete
//!   removes the row, then the key.
//! - **A test** asks the provider for one short answer, as a run would ask: a wrong key, model or
//!   address, a private CA or an account with no credit is said to the admin who set it up, not to
//!   the first person who gives an agent a task.
//! - **Audit**, as the caller: `provider.set` (whether a key was written, never the key),
//!   `provider.tested` and `provider.removed`.

use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::audit::Event as AuditEvent;
use salsa_control::providers::{self, Provider, Put, Refusal, Settings};
use salsa_control::store::rfc3339;
use salsa_ipc::Secret;
use salsa_ipc::keys::Precondition;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin_api::{json_body_within, name_or_400, precondition, tagged};
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{body_error, no_query, percent_decode, unknown_members};

/// The most bytes of `admin_provider_put`'s body: its CA certificates' most, and 8 KiB for the rest.
pub const MAX_BODY: usize = providers::MAX_CA + 8192;
/// How long a test waits for the provider's answer.
const TEST_TIMEOUT: Duration = Duration::from_secs(60);
/// What a test asks (checks/app/vendor.py knows it by these words).
const TEST_ASKS: &str = "Reply with OK.";
const NAME_RULE: &str = "must match ^[a-z0-9][a-z0-9-]{0,62}$";
const MEMBERS: [&str; 7] = [
    "kind",
    "model",
    "base_url",
    "roles",
    "run_tokens",
    "ca_certificates",
    "key",
];

/// `AdminProvider`: `{name, settings, key, updated_at, etag}`.
fn admin_provider(p: &Provider) -> Value {
    json!({
        "name": p.name,
        "settings": p.settings.document(),
        "key": {
            "set": p.key_updated_at > 0,
            "updated_at": (p.key_updated_at > 0).then(|| rfc3339(p.key_updated_at)),
        },
        "updated_at": rfc3339(p.updated_at),
        "etag": p.etag(),
    })
}

/// `GET /admin/providers`: `{items}`, by name.
pub(crate) async fn list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    no_query(uri, "admin_provider_list")?;
    let all = state
        .db
        .run(|s| s.providers())
        .await
        .map_err(ApiError::store_failed)?;
    let items: Vec<Value> = all.iter().map(admin_provider).collect();
    Ok(axum::Json(json!({ "items": items })).into_response())
}

/// `ProviderWrite`, checked: the settings and the key, if given; or an error per member.
fn check(doc: &Value) -> Result<(Settings, Option<Secret>), Vec<FieldError>> {
    let Some(fields) = doc.as_object() else {
        return Err(vec![body_error("", "the body must be a JSON object")]);
    };
    let mut errors = unknown_members(fields, &MEMBERS, "ProviderWrite");
    let text = |name: &str, errors: &mut Vec<FieldError>| -> Option<String> {
        match fields.get(name) {
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => {
                errors.push(body_error(&format!("/{name}"), "must be a string"));
                None
            }
            None => {
                errors.push(body_error(&format!("/{name}"), "is required"));
                None
            }
        }
    };
    let kind = text("kind", &mut errors);
    if let Some(k) = &kind
        && !providers::KINDS.contains(&k.as_str())
    {
        errors.push(body_error(
            "/kind",
            format!("must be one of {}", providers::KINDS.join(", ")),
        ));
    }
    let model = text("model", &mut errors);
    if let Some(m) = &model
        && let Err(e) = providers::check_model(m)
    {
        errors.push(body_error("/model", e));
    }
    let base_url = text("base_url", &mut errors);
    if let Some(u) = &base_url
        && let Err(e) = providers::parse_base_url(u)
    {
        errors.push(body_error("/base_url", e));
    }
    let mut roles = Vec::new();
    match fields.get("roles") {
        Some(Value::Array(items)) => {
            for (i, item) in items.iter().enumerate() {
                match item {
                    Value::String(r) => roles.push(r.clone()),
                    _ => errors.push(body_error(&format!("/roles/{i}"), "must be a role's name")),
                }
            }
            if let Err(e) = providers::check_roles(&roles) {
                errors.push(body_error("/roles", e));
            }
        }
        Some(_) => errors.push(body_error("/roles", "must be a list of role names")),
        None => errors.push(body_error("/roles", "is required")),
    }
    let run_tokens = match fields.get("run_tokens") {
        None | Some(Value::Null) => providers::DEFAULT_RUN_TOKENS,
        Some(v) => match v.as_u64() {
            Some(n) if (providers::MIN_RUN_TOKENS..=providers::MAX_RUN_TOKENS).contains(&n) => n,
            _ => {
                errors.push(body_error(
                    "/run_tokens",
                    format!(
                        "must be a whole number of tokens from {} to {}",
                        providers::MIN_RUN_TOKENS,
                        providers::MAX_RUN_TOKENS
                    ),
                ));
                0
            }
        },
    };
    let ca_certificates = match fields.get("ca_certificates") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(pem)) if pem.trim().is_empty() => String::new(),
        Some(Value::String(pem)) => {
            if let Err(e) = providers::check_ca(pem) {
                errors.push(body_error("/ca_certificates", e));
            }
            pem.clone()
        }
        Some(_) => {
            errors.push(body_error("/ca_certificates", "must be a string of PEM"));
            String::new()
        }
    };
    let key = match fields.get("key") {
        None | Some(Value::Null) => None,
        Some(Value::String(k)) if salsa_ipc::control::valid_secret_value(k.as_bytes()) => {
            Some(Secret::new(k.as_bytes().to_vec()))
        }
        // The message never holds the value.
        Some(_) => {
            errors.push(body_error(
                "/key",
                format!("must be {}", salsa_ipc::control::SECRET_VALUE_RULE),
            ));
            None
        }
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    roles.sort();
    Ok((
        Settings {
            kind: kind.unwrap_or_default(),
            model: model.unwrap_or_default(),
            base_url: base_url.unwrap_or_default(),
            roles,
            run_tokens,
            ca_certificates,
        },
        key,
    ))
}

/// `PUT /admin/providers/{name}`: 201 with the provider made, or 200 with it replaced.
pub(crate) async fn put(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let name = name_or_400(raw, salsa_ipc::control::valid_target_name, NAME_RULE)?;
    no_query(uri, "admin_provider_put")?;
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let (settings, key) = check(&doc).map_err(ApiError::fields)?;
    let precondition = precondition(headers, true)?;
    // The precondition as the store holds it now, before the key is written.
    let who = name.clone();
    let current = state
        .db
        .run(move |s| s.provider(&who))
        .await
        .map_err(ApiError::store_failed)?;
    match (&precondition, &current) {
        (Precondition::Absent, Some(_)) => return Err(refused(Refusal::Exists, &name)),
        (Precondition::Absent, None) if key.is_none() => {
            return Err(ApiError::fields(vec![body_error(
                "/key",
                "is required to set up a provider",
            )]));
        }
        (Precondition::Absent, None) => {}
        (_, None) => return Err(refused(Refusal::NotFound, &name)),
        (Precondition::Etag(tag), Some(p)) if *tag != p.etag() => {
            return Err(refused(Refusal::Stale, &name));
        }
        (_, Some(_)) => {}
    }
    let key_written = key.is_some();
    if let Some(key) = key {
        state
            .keys
            .put_provider_key(&name, key)
            .await
            .map_err(|e| ApiError::new(Code::Internal, format!("writing the key: {e}")))?;
    }
    let now = salsa_control::store::now();
    let who = name.clone();
    let done = state
        .db
        .run(move |s| s.put_provider(&who, &settings, key_written, &precondition, &actor, now))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refusal| refused(refusal, &name))?;
    let (status, written) = match done {
        Put::Created(p) => (StatusCode::CREATED, p),
        Put::Replaced(p) => (StatusCode::OK, p),
    };
    tracing::info!(
        provider = %written.name,
        kind = %written.settings.kind,
        model = %written.settings.model,
        key_written,
        "admin: provider written"
    );
    Ok(tagged(status, admin_provider(&written)))
}

/// `DELETE /admin/providers/{name}`: 204.
pub(crate) async fn delete(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let name = percent_decode(raw)
        .filter(|n| salsa_ipc::control::valid_target_name(n))
        .ok_or_else(|| refused(Refusal::NotFound, raw))?;
    no_query(uri, "admin_provider_delete")?;
    let precondition = precondition(headers, false)?;
    let now = salsa_control::store::now();
    let who = name.clone();
    state
        .db
        .run(move |s| s.delete_provider(&who, &precondition, &actor, now))
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refusal| refused(refusal, &name))?;
    if let Err(e) = state.keys.remove_provider_key(&name).await {
        tracing::warn!(provider = %name, "removing the provider's key failed: {e}");
    }
    tracing::info!(provider = %name, "admin: provider removed");
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /admin/providers/{name}/test`: 200 with `ProviderTest`, whatever the provider answered.
pub(crate) async fn test(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &Uri,
) -> Result<Response, ApiError> {
    let name = percent_decode(raw)
        .filter(|n| salsa_ipc::control::valid_target_name(n))
        .ok_or_else(|| refused(Refusal::NotFound, raw))?;
    no_query(uri, "admin_provider_test")?;
    let (who, now) = (name.clone(), salsa_control::store::now());
    let provider = state
        .db
        .run(move |s| {
            let provider = s.provider(&who)?;
            if provider.is_some() {
                s.audit_append(&actor, &who, &AuditEvent::ProviderTested, now)?;
            }
            Ok(provider)
        })
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| refused(Refusal::NotFound, &name))?;
    let body = json!({
        "model": provider.settings.model,
        // The fewest OpenAI takes.
        "max_tokens": 16,
        "messages": [{"role": "user", "content": [{"type": "text", "text": TEST_ASKS}]}],
    });
    let asked = crate::skills_draft::ask(state, &provider, &body);
    let answered = match tokio::time::timeout(TEST_TIMEOUT, asked).await {
        Err(_) => Err(format!(
            "The provider {name} gave no answer within {} s.",
            TEST_TIMEOUT.as_secs()
        )),
        Ok(Err(why)) => Err(why),
        Ok(Ok(answer)) => crate::runs::messages_answer(Some(&answer))
            .map_err(|why| format!("The provider {name} isn't an LLM's API: {why}.")),
    };
    tracing::info!(provider = %name, ok = answered.is_ok(), "admin: provider tested");
    let message = match &answered {
        Ok(()) => format!("The provider {name} answers."),
        Err(why) => why.clone(),
    };
    Ok(axum::Json(json!({"ok": answered.is_ok(), "message": message})).into_response())
}

fn refused(refusal: Refusal, name: &str) -> ApiError {
    match refusal {
        Refusal::NotFound => ApiError::new(Code::NotFound, format!("no provider {name}")),
        Refusal::Exists => ApiError::new(
            Code::Exists,
            format!("a provider named {name} exists: send If-Match with its ETag to change it"),
        ),
        Refusal::Stale => ApiError::new(
            Code::Stale,
            format!("provider {name} changed since its ETag was read: read it again"),
        ),
        Refusal::KeyRequired => ApiError::fields(vec![body_error(
            "/key",
            "is required to change the base URL or the CA certificates: a kept key is never sent to \
             a new address, or through a new trust",
        )]),
    }
}

/// The providers `principal` may run tasks on: a user's or a service principal's by their roles,
/// `--dev`'s user every one.
pub(crate) async fn usable(
    state: &AppState,
    principal: &Principal,
) -> Result<Vec<Provider>, ApiError> {
    let user = match principal {
        Principal::Dev => None,
        Principal::User(id) | Principal::Service(id) => Some(id.clone()),
        _ => return Ok(Vec::new()),
    };
    state
        .db
        .run(move |s| s.usable_providers(user.as_deref()))
        .await
        .map_err(ApiError::store_failed)
}

/// The provider a run or a skill's draft uses: the one named, or the caller's only one; the
/// body's `/provider` error for one they may not use, for a choice they must make, or for one with
/// no key.
pub(crate) async fn chosen(
    state: &AppState,
    principal: &Principal,
    wanted: Option<&str>,
) -> Result<Provider, ApiError> {
    choice(state, principal, wanted)
        .await?
        .map_err(|why| ApiError::fields(vec![body_error("/provider", why)]))
}

/// [`chosen`], with why there is none apart from a store that fails: a run's start says it beside
/// what is wrong with its targets.
pub(crate) async fn choice(
    state: &AppState,
    principal: &Principal,
    wanted: Option<&str>,
) -> Result<Result<Provider, String>, ApiError> {
    let mut usable = usable(state, principal).await?;
    let found = match wanted {
        Some(name) => usable
            .into_iter()
            .find(|p| p.name == name)
            .ok_or_else(|| format!("no provider {name} that you may use")),
        None if usable.len() == 1 => Ok(usable.remove(0)),
        None if usable.is_empty() => {
            Err("no provider is set up for you: an admin sets one up".to_owned())
        }
        None => Err("name the provider: more than one is set up for you".to_owned()),
    };
    Ok(found.and_then(|p| {
        if p.key_updated_at == 0 {
            return Err(format!("the provider {} has no key", p.name));
        }
        Ok(p)
    }))
}

/// `GET /providers`: `{items: [{name, kind, model}], speech}`, the caller's, by name; `speech`
/// whether one of them transcribes what they say.
pub(crate) async fn mine(
    state: &AppState,
    principal: &Principal,
    uri: &Uri,
) -> Result<Value, ApiError> {
    no_query(uri, "provider_list")?;
    let usable = usable(state, principal).await?;
    let speech = state
        .db
        .run(|s| s.speech())
        .await
        .map_err(ApiError::store_failed)?
        .is_some_and(|s| usable.iter().any(|p| p.name == s.provider));
    let items: Vec<Value> = usable
        .iter()
        .map(|p| json!({"name": p.name, "kind": p.settings.kind, "model": p.settings.model}))
        .collect();
    Ok(json!({ "items": items, "speech": speech }))
}
