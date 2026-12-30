//! Skills, under `/api/v1/skills`, with the `session` scheme a browser's sign-in
//! calls them by (and DPoP, for a service principal): `skill_list`, `skill_get`, `skill_versions`,
//! `skill_put` and `skill_delete`. `salsa_control::skills` holds the rules: who sees one, who changes it, its
//! version.
//!
//! - **A person** writes skills of their own; **an admin** sees and changes every one, and shares
//!   one with roles (`roles`: absent in a `PUT`, they stay as they are). A skill the caller
//!   doesn't see is 404, as if it didn't exist; one of its name is 412 `exists` to a create.
//! - **A target a write adds** must be one the caller may use (an admin: one that exists): a
//!   mistyped name is 400 at `/targets/N`, never saved. One the skill names already stays.
//! - **A run** starts from one with `run_create`'s `skill` and `inputs` ([`for_run`]), or picks
//!   one in a chat: it is told those its owner may use on its targets
//!   ([`for_chat`]) and reads one with `use_skill` ([`picked`]).

use axum::body::Body;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::skills::{self, Put, Refusal, Settings, Skill, Viewer};
use salsa_control::store::rfc3339;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::admin_api::{json_body_within, precondition, tagged};
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{body_error, no_query, unknown_members};

/// The most bytes of `skill_put`'s body: the instructions' most characters, at up to 4 bytes
/// each, and the rest.
pub const MAX_BODY: usize = 4 * skills::MAX_INSTRUCTIONS + 8192;
/// The longest value of a run's input, in characters.
pub const MAX_INPUT: usize = 1000;
const NAME_RULE: &str = "must match ^[a-z0-9][a-z0-9-]{0,62}$";
const MEMBERS: [&str; 5] = ["description", "instructions", "targets", "inputs", "roles"];

/// One of the operations, by its method and the path after `/api/v1/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SkillOp {
    List,
    /// The skill's name, as sent.
    Get(String),
    /// `GET /skills/{name}/versions`: what it said before.
    Versions(String),
    Put(String),
    Delete(String),
    /// `skill_draft`: `POST /skill-drafts`.
    Draft,
}

impl SkillOp {
    pub(crate) fn find(method: &Method, rest: &str) -> Option<Self> {
        if rest == "skills" {
            return (method == Method::GET).then_some(Self::List);
        }
        if rest == "skill-drafts" {
            return (method == Method::POST).then_some(Self::Draft);
        }
        let name = rest.strip_prefix("skills/")?;
        if let Some(name) = name.strip_suffix("/versions") {
            let one = method == Method::GET && !name.is_empty() && !name.contains('/');
            return one.then(|| Self::Versions(name.to_owned()));
        }
        if name.is_empty() || name.contains('/') {
            return None;
        }
        let name = name.to_owned();
        match *method {
            Method::GET => Some(Self::Get(name)),
            Method::PUT => Some(Self::Put(name)),
            Method::DELETE => Some(Self::Delete(name)),
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::List => "skill_list",
            Self::Get(_) => "skill_get",
            Self::Versions(_) => "skill_versions",
            Self::Put(_) => "skill_put",
            Self::Delete(_) => "skill_delete",
            Self::Draft => "skill_draft",
        }
    }
}

/// The caller as a skill's viewer: a person, a service principal, or `--dev`'s user (an admin).
/// An agent acting for someone else (a hosted client, a connector token, a run) has no skills.
pub(crate) async fn viewer(state: &AppState, principal: &Principal) -> Result<Viewer, ApiError> {
    let roles = match principal {
        Principal::Dev => {
            return Ok(Viewer {
                id: principal.id().to_owned(),
                admin: true,
                roles: Vec::new(),
            });
        }
        Principal::User(id) => {
            let id = id.clone();
            state.db.run(move |s| s.roles_of(&id)).await
        }
        Principal::Service(id) => {
            let id = id.clone();
            state.db.run(move |s| s.principal_roles(&id)).await
        }
        _ => {
            return Err(ApiError::new(
                Code::Forbidden,
                "skills are a person's or a service principal's: sign in to use them",
            ));
        }
    }
    .map_err(ApiError::store_failed)?;
    Ok(Viewer {
        id: principal.id().to_owned(),
        // Admin roles: every skill and its roles are a sysadmin's too, as the admin API is.
        admin: crate::admin_api::Admin::of(state, &roles).is_some(),
        roles,
    })
}

/// `Skill`: its members, in the schema's order; `editable` whether the caller may change it.
fn skill_json(s: &Skill, viewer: &Viewer) -> Value {
    json!({
        "name": s.name,
        "owner": s.owner,
        "owner_name": s.owner_name,
        "description": s.settings.description,
        "instructions": s.settings.instructions,
        "targets": s.settings.targets,
        "inputs": s.settings.inputs,
        "roles": s.settings.roles,
        "version": s.version,
        "editable": viewer.may_change(s),
        "created_at": rfc3339(s.created_at),
        "updated_at": rfc3339(s.updated_at),
        "etag": s.etag(),
    })
}

pub(crate) async fn serve(
    state: &AppState,
    op: &SkillOp,
    principal: Principal,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let viewer = viewer(state, &principal).await?;
    match op {
        SkillOp::List => {
            no_query(uri, "skill_list")?;
            let who = viewer.clone();
            let all = state
                .db
                .run(move |s| s.skills(&who))
                .await
                .map_err(ApiError::store_failed)?;
            let items: Vec<Value> = all.iter().map(|s| skill_json(s, &viewer)).collect();
            Ok(axum::Json(json!({ "items": items })).into_response())
        }
        SkillOp::Get(raw) => {
            let name = name_of(raw)?;
            no_query(uri, "skill_get")?;
            let found = seen(state, &viewer, &name).await?;
            Ok(tagged(StatusCode::OK, skill_json(&found, &viewer)))
        }
        SkillOp::Versions(raw) => {
            let name = name_of(raw)?;
            no_query(uri, "skill_versions")?;
            let named = name.clone();
            let kept = state
                .db
                .run(move |s| s.skill_versions(&viewer, &named))
                .await
                .map_err(ApiError::store_failed)?
                .map_err(|refusal| refused(refusal, &name))?;
            let items: Vec<Value> = kept
                .iter()
                .map(|v| {
                    json!({
                        "version": v.version,
                        "description": v.description,
                        "instructions": v.instructions,
                        "targets": v.targets,
                        "inputs": v.inputs,
                        "written_at": rfc3339(v.written_at),
                    })
                })
                .collect();
            Ok(axum::Json(json!({ "items": items })).into_response())
        }
        SkillOp::Put(raw) => put(state, raw, viewer, principal, uri, headers, body).await,
        SkillOp::Draft => {
            no_query(uri, "skill_draft")?;
            let answer = crate::skills_draft::draft(state, &principal, headers, body).await?;
            Ok(axum::Json(answer).into_response())
        }
        SkillOp::Delete(raw) => {
            let name = name_of(raw)?;
            no_query(uri, "skill_delete")?;
            let precondition = precondition(headers, false)?;
            let now = salsa_control::store::now();
            let (who, named) = (viewer.clone(), name.clone());
            state
                .db
                .run(move |s| s.delete_skill(&named, &precondition, &who, now))
                .await
                .map_err(ApiError::store_failed)?
                .map_err(|refusal| refused(refusal, &name))?;
            tracing::info!(skill = %name, by = %viewer.id, "skill removed");
            Ok(StatusCode::NO_CONTENT.into_response())
        }
    }
}

fn name_of(raw: &str) -> Result<String, ApiError> {
    crate::admin_api::name_or_400(raw, |n| skills::check_name(n).is_ok(), NAME_RULE)
}

async fn seen(state: &AppState, viewer: &Viewer, name: &str) -> Result<Skill, ApiError> {
    let (who, named) = (viewer.clone(), name.to_owned());
    state
        .db
        .run(move |s| s.skill(&who, &named))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| refused(Refusal::NotFound, name))
}

/// A list of names at `/{member}`: strings, by `rule`. Absent is `None`.
fn names_at(
    fields: &Map<String, Value>,
    member: &str,
    max: usize,
    rule: impl Fn(&str) -> Result<(), String>,
    errors: &mut Vec<FieldError>,
) -> Option<Vec<String>> {
    let pointer = format!("/{member}");
    let list = match fields.get(member) {
        None | Some(Value::Null) => return None,
        Some(Value::Array(items)) => items,
        Some(_) => {
            errors.push(body_error(&pointer, "must be a list of names"));
            return Some(Vec::new());
        }
    };
    let mut names = Vec::new();
    for (i, item) in list.iter().enumerate() {
        match item {
            Value::String(n) => names.push(n.clone()),
            _ => errors.push(body_error(&format!("{pointer}/{i}"), "must be a name")),
        }
    }
    if let Err(e) = skills::check_names(&names, max, rule) {
        errors.push(body_error(&pointer, e));
    }
    Some(names)
}

/// `SkillWrite`, checked: the settings, with `roles` `None` when absent; or an error per member.
fn check(doc: &Value) -> Result<(Settings, Option<Vec<String>>), Vec<FieldError>> {
    let Some(fields) = doc.as_object() else {
        return Err(vec![body_error("", "the body must be a JSON object")]);
    };
    let mut errors = unknown_members(fields, &MEMBERS, "SkillWrite");
    let mut text = |name: &str, check: fn(&str) -> Result<(), String>| -> String {
        match fields.get(name) {
            Some(Value::String(s)) => {
                if let Err(e) = check(s) {
                    errors.push(body_error(&format!("/{name}"), e));
                }
                s.trim().to_owned()
            }
            Some(_) => {
                errors.push(body_error(&format!("/{name}"), "must be a string"));
                String::new()
            }
            None => {
                errors.push(body_error(&format!("/{name}"), "is required"));
                String::new()
            }
        }
    };
    let description = text("description", |s| {
        skills::check_line(s, skills::MAX_DESCRIPTION)
    });
    let instructions = text("instructions", |s| {
        skills::check_text(s, skills::MAX_INSTRUCTIONS)
    });
    let targets = names_at(
        fields,
        "targets",
        skills::MAX_TARGETS,
        |n| {
            salsa_ipc::control::valid_target_name(n)
                .then_some(())
                .ok_or_else(|| format!("{n:?} isn't a target's name"))
        },
        &mut errors,
    )
    .unwrap_or_default();
    let inputs = names_at(
        fields,
        "inputs",
        skills::MAX_INPUTS,
        |n| {
            skills::valid_input(n)
                .then_some(())
                .ok_or_else(|| format!("{n:?}: {}", skills::INPUT_RULE))
        },
        &mut errors,
    )
    .unwrap_or_default();
    let roles = names_at(
        fields,
        "roles",
        skills::MAX_ROLES,
        |r| salsa_control::validate::check_role("role", r),
        &mut errors,
    );
    if !errors.is_empty() {
        return Err(errors);
    }
    let roles = roles.map(|mut r| {
        r.sort();
        r
    });
    Ok((
        Settings {
            description,
            instructions,
            targets,
            inputs,
            roles: Vec::new(),
        },
        roles,
    ))
}

/// `PUT /skills/{name}`: 201 with the skill made, or 200 with it changed.
async fn put(
    state: &AppState,
    raw: &str,
    viewer: Viewer,
    principal: Principal,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let name = name_of(raw)?;
    no_query(uri, "skill_put")?;
    let doc = json_body_within(headers, body, MAX_BODY).await?;
    let (mut settings, roles) = check(&doc).map_err(ApiError::fields)?;
    let precondition = precondition(headers, true)?;
    let now = salsa_control::store::now();
    let (who, named) = (viewer.clone(), name.clone());
    let done = state
        .db
        .run(move |s| {
            // Roles left out stay as they are; the store checks the write again in its
            // transaction.
            settings.roles = match roles {
                Some(r) => r,
                None => s
                    .skill(&who, &named)?
                    .map(|k| k.settings.roles)
                    .unwrap_or_default(),
            };
            // The targets a write may add: those the caller may use; an admin, who sees every
            // target, any there is.
            let usable: Vec<String> = if who.admin {
                let all = s.list_targets()?;
                all.into_iter().map(|e| e.target.name).collect()
            } else {
                let theirs = s.usable_targets(&principal)?;
                theirs.into_iter().map(|(name, _)| name).collect()
            };
            s.put_skill(&named, &settings, &precondition, &who, &usable, now)
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|refusal| refused(refusal, &name))?;
    let (status, written) = match done {
        Put::Created(s) => (StatusCode::CREATED, s),
        Put::Replaced(s) => (StatusCode::OK, s),
    };
    tracing::info!(skill = %written.name, version = written.version, by = %viewer.id, "skill written");
    Ok(tagged(status, skill_json(&written, &viewer)))
}

fn refused(refusal: Refusal, name: &str) -> ApiError {
    match refusal {
        Refusal::NotFound => ApiError::new(Code::NotFound, format!("no skill {name} that you see")),
        Refusal::Exists => ApiError::new(
            Code::Exists,
            format!(
                "a skill named {name} exists: send If-Match with its ETag to change it, or name \
                 yours otherwise"
            ),
        ),
        Refusal::Stale => ApiError::new(
            Code::Stale,
            format!("skill {name} changed since its ETag was read: read it again"),
        ),
        Refusal::NotYours => ApiError::new(
            Code::Forbidden,
            format!("skill {name} isn't yours: its owner or an admin changes it"),
        ),
        Refusal::RolesAdminOnly => {
            ApiError::new(Code::Forbidden, "only an admin shares a skill with roles")
        }
        Refusal::Targets(unusable) => ApiError::fields(
            unusable
                .iter()
                .map(|(i, target)| {
                    body_error(
                        &format!("/targets/{i}"),
                        format!("no target {target} that you may use"),
                    )
                })
                .collect(),
        ),
    }
}

/// `run_create`'s `skill` (its name) and `inputs`: the skill, if the caller sees it and `inputs`
/// fills in each of its inputs (strings of 1 to [`MAX_INPUT`] characters) and no other, and those
/// inputs, in the skill's order, each trimmed.
pub(crate) async fn for_run(
    state: &AppState,
    principal: &Principal,
    name: &str,
    fields: &Map<String, Value>,
) -> Result<(Skill, Vec<(String, String)>), ApiError> {
    let viewer = viewer(state, principal).await?;
    let unusable = || {
        ApiError::fields(vec![body_error(
            "/skill",
            format!("no skill {name} that you may use"),
        )])
    };
    if skills::check_name(name).is_err() {
        return Err(unusable());
    }
    let (who, named) = (viewer, name.to_owned());
    let skill = state
        .db
        .run(move |s| s.skill(&who, &named))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(unusable)?;
    let given = match fields.get("inputs") {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) => Some(m),
        Some(_) => {
            return Err(ApiError::fields(vec![body_error(
                "/inputs",
                "must be an object of the skill's inputs, each a string",
            )]));
        }
    };
    let inputs = inputs_of(&skill, given).map_err(|faults| {
        ApiError::fields(
            faults
                .into_iter()
                .map(|(input, why)| body_error(&format!("/inputs/{input}"), why.words(&skill)))
                .collect(),
        )
    })?;
    Ok((skill, inputs))
}

/// What is wrong with one of the inputs a run gave a skill.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// It isn't one of the skill's.
    Unknown,
    /// It isn't a string.
    NotText,
    /// It is a string, which breaks [`skills::check_text`]'s rule.
    Text(String),
    /// It wasn't given.
    Missing,
}

impl Fault {
    fn words(self, skill: &Skill) -> String {
        match self {
            Self::Unknown => format!("isn't an input of skill {}", skill.name),
            Self::NotText => "must be a string".to_owned(),
            Self::Text(why) => why,
            Self::Missing => "is required".to_owned(),
        }
    }
}

/// Each input that is wrong, by name, and how.
pub(crate) type Faults = Vec<(String, Fault)>;

/// `given`'s values of `skill`'s inputs, each trimmed, in the skill's order: or each input that
/// is wrong (by name) and how, those it doesn't have first.
pub(crate) fn inputs_of(
    skill: &Skill,
    given: Option<&Map<String, Value>>,
) -> Result<Vec<(String, String)>, Faults> {
    let empty = Map::new();
    let given = given.unwrap_or(&empty);
    let mut faults: Faults = given
        .keys()
        .filter(|k| !skill.settings.inputs.contains(k))
        .map(|k| (k.clone(), Fault::Unknown))
        .collect();
    let mut inputs = Vec::new();
    for input in &skill.settings.inputs {
        match given.get(input) {
            Some(Value::String(v)) => match skills::check_text(v, MAX_INPUT) {
                Ok(()) => inputs.push((input.clone(), v.trim().to_owned())),
                Err(why) => faults.push((input.clone(), Fault::Text(why))),
            },
            Some(_) => faults.push((input.clone(), Fault::NotText)),
            None => faults.push((input.clone(), Fault::Missing)),
        }
    }
    if faults.is_empty() {
        Ok(inputs)
    } else {
        Err(faults)
    }
}

/// The run's owner (`u-…`, `sp-…` or `dev`) as a skill's viewer in a chat, as they are now:
/// `None` for one who is no longer (a person removed), who sees no skill. A chat's skills are
/// the owner's own and those shared with one of their roles, never an admin's view of every
/// person's: what anyone writes in a skill of theirs reaches an admin's run only once an admin
/// shares it with the admin's roles.
async fn owner_viewer(state: &AppState, owner: &str) -> Option<Viewer> {
    let principal = if owner == "dev" {
        Principal::Dev
    } else if salsa_control::is_id(owner, "u-") {
        Principal::User(owner.to_owned())
    } else if salsa_control::is_id(owner, "sp-") {
        Principal::Service(owner.to_owned())
    } else {
        return None;
    };
    let viewer = viewer(state, &principal).await.ok()?;
    Some(Viewer {
        admin: false,
        ..viewer
    })
}

/// Whether `skill` works on every one of `targets`: it names none, or each of them.
fn works_on(skill: &Skill, targets: &[String]) -> bool {
    skill.settings.targets.is_empty() || targets.iter().all(|t| skill.settings.targets.contains(t))
}

/// The most skills a run is told of: the first, by name.
pub(crate) const MAX_TOLD: usize = 64;

/// The skills a run of `owner`'s on `targets` is told of: their own and those
/// shared with one of their roles ([`owner_viewer`]) that work on every one of its targets, by name, at most [`MAX_TOLD`]. None when the store can't
/// be read: the run goes on without them.
pub(crate) async fn for_chat(
    state: &AppState,
    owner: &str,
    targets: &[String],
) -> Vec<salsa_ipc::runner::SkillBrief> {
    let Some(viewer) = owner_viewer(state, owner).await else {
        return Vec::new();
    };
    let seen = state.db.run(move |s| s.skills(&viewer)).await;
    let seen = match seen {
        Ok(seen) => seen,
        Err(e) => {
            tracing::warn!(owner, "reading the skills for a run: {e:#}");
            return Vec::new();
        }
    };
    seen.into_iter()
        .filter(|k| works_on(k, targets))
        .take(MAX_TOLD)
        .map(|k| salsa_ipc::runner::SkillBrief {
            name: k.name,
            description: k.settings.description,
            inputs: k.settings.inputs,
        })
        .collect()
}

/// The skill `name` with `inputs` as the model's `use_skill` gave them, read
/// as `owner` sees it in a chat now ([`owner_viewer`]), for a run on `targets`: it, with its inputs, or why the model can't
/// use it, in words for the model.
pub(crate) async fn picked(
    state: &AppState,
    owner: &str,
    targets: &[String],
    name: &str,
    inputs: Option<&Map<String, Value>>,
) -> Result<(Skill, Vec<(String, String)>), String> {
    let none = || {
        format!(
            "Not used: the person has no skill named {name}. Use one of those the system prompt \
             lists, by its name."
        )
    };
    if skills::check_name(name).is_err() {
        return Err(none());
    }
    let viewer = owner_viewer(state, owner).await.ok_or_else(none)?;
    let named = name.to_owned();
    let skill = state
        .db
        .run(move |s| s.skill(&viewer, &named))
        .await
        .map_err(|e| {
            // The store's error stays in the server's log: the model's provider is told no more.
            tracing::warn!(owner, skill = name, "reading a skill a run picked: {e:#}");
            "Not used: Salsa couldn't read the skill just now. Try again later.".to_owned()
        })?
        .ok_or_else(none)?;
    if !works_on(&skill, targets) {
        return Err(format!(
            "Not used: the skill {name} works only on {}, and this task is on {}.",
            skill.settings.targets.join(", "),
            targets.join(", ")
        ));
    }
    let inputs =
        inputs_of(&skill, inputs).map_err(|faults| {
            let missing: Vec<&str> = faults
                .iter()
                .filter(|(_, f)| *f == Fault::Missing)
                .map(|(k, _)| k.as_str())
                .collect();
            let mut text = String::from("Not used:");
            if !missing.is_empty() {
                text.push_str(&format!(
                " the person hasn't given you its {} {}. Ask them for {} in words, with no tool \
                 call, and once they answer, call use_skill again with every input. Never make \
                 one up.",
                if missing.len() == 1 { "input" } else { "inputs" },
                missing.join(", "),
                if missing.len() == 1 { "it" } else { "them" },
            ));
            }
            for (input, fault) in faults.into_iter().filter(|(_, f)| *f != Fault::Missing) {
                text.push_str(&format!(" The input {input} {}.", fault.words(&skill)));
            }
            if !skill.settings.inputs.is_empty() {
                text.push_str(&format!(
                    " Its inputs: {}.",
                    skill.settings.inputs.join(", ")
                ));
            }
            text
        })?;
    Ok((skill, inputs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use salsa_ipc::keys::Precondition;

    use crate::app_api::tests::{
        Answer, LOGIN_HOST, SO, call, h, login_state, ok, problem, signed_in, with,
    };

    async fn send(
        app: &axum::Router,
        method: &str,
        uri: &str,
        cookie: &(&'static str, String),
        more: &[(&'static str, &str)],
        body: Option<Value>,
    ) -> Answer {
        let mut headers = h(&[("host", LOGIN_HOST), SO]);
        headers.extend(h(more));
        let headers = with(&headers, std::slice::from_ref(cookie));
        call(app, method, uri, &headers, body.map(|b| b.to_string())).await
    }

    /// The Done-when's API half: alice (ops) writes a skill; erin (prod) neither lists nor reads
    /// it, and is told only that its name is taken; frank (admin) sees it and shares it with
    /// prod, and then erin sees it but can't change it; a run starts from it with its input, and
    /// its RUN and `started` event name the skill and its version, and the model's task carries
    /// the instructions and the input.
    #[tokio::test]
    async fn a_skill_is_seen_by_its_owner_its_roles_and_an_admin_and_runs_from_it() {
        use salsa_control::providers::Settings as ProviderSettings;
        let (mut state, _root, _sp) = login_state().await;
        let mut config = (*state.config).clone();
        config.targets.admin_roles = vec!["admin".into()];
        state.config = std::sync::Arc::new(config);
        let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
        let (erin, _) = signed_in(&state, "erin", &["prod"]).await;
        let (frank, _) = signed_in(&state, "frank", &["admin"]).await;
        state
            .db
            .run(|s| {
                let settings = ProviderSettings {
                    kind: "anthropic".into(),
                    model: "claude-opus-5-5".into(),
                    base_url: "http://127.0.0.1:9".into(),
                    roles: vec!["ops".into()],
                    run_tokens: 1000,
                    ca_certificates: String::new(),
                };
                s.put_provider("claude", &settings, true, &Precondition::Absent, "dev", 1)?
                    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
                Ok(())
            })
            .await
            .unwrap();
        let app = crate::http::router(state.clone());
        let skill = json!({
            "description": "Restart a service",
            "instructions": "1. Run `systemctl restart {service}`.\n2. Check its status.",
            "targets": ["dev-ssh"],
            "inputs": ["service"],
        });

        // A create needs If-None-Match; a person may not set roles.
        let path = "/api/v1/skills/restart";
        problem(
            &send(&app, "PUT", path, &alice, &[], Some(skill.clone())).await,
            428,
            "precondition_required",
            &[],
        );
        let mut shared = skill.clone();
        shared["roles"] = json!(["ops"]);
        problem(
            &send(
                &app,
                "PUT",
                path,
                &alice,
                &[("if-none-match", "*")],
                Some(shared),
            )
            .await,
            403,
            "forbidden",
            &[],
        );
        let mut bad = skill.clone();
        bad["description"] = json!("Restart\na service");
        bad["inputs"] = json!(["Service"]);
        bad["extra"] = json!(1);
        problem(
            &send(
                &app,
                "PUT",
                path,
                &alice,
                &[("if-none-match", "*")],
                Some(bad),
            )
            .await,
            400,
            "invalid_request",
            &[
                ("body", "/extra"),
                ("body", "/description"),
                ("body", "/inputs"),
            ],
        );
        let made = send(
            &app,
            "PUT",
            path,
            &alice,
            &[("if-none-match", "*")],
            Some(skill.clone()),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{made:?}");
        assert_eq!(made.json["version"], 1);
        assert_eq!(made.json["editable"], true);
        assert_eq!(made.json["roles"], json!([]));
        assert!(made.json["owner"].as_str().unwrap().starts_with("u-"));
        assert_eq!(made.json["owner_name"], "alice name");
        assert_eq!(made.etag.as_deref(), made.json["etag"].as_str());

        // Erin sees none of it.
        assert_eq!(
            ok(&send(&app, "GET", "/api/v1/skills", &erin, &[], None).await)["items"],
            json!([])
        );
        problem(
            &send(&app, "GET", path, &erin, &[], None).await,
            404,
            "not_found",
            &[],
        );
        problem(
            &send(
                &app,
                "PUT",
                path,
                &erin,
                &[("if-none-match", "*")],
                Some(skill.clone()),
            )
            .await,
            412,
            "exists",
            &[],
        );
        problem(
            &send(
                &app,
                "PUT",
                path,
                &erin,
                &[("if-match", "*")],
                Some(skill.clone()),
            )
            .await,
            404,
            "not_found",
            &[],
        );
        problem(
            &send(&app, "DELETE", path, &erin, &[("if-match", "*")], None).await,
            404,
            "not_found",
            &[],
        );
        // Nor may she start a run from it: it is a skill she has no way to use.
        let unseen = send(
            &app,
            "POST",
            "/api/v1/runs",
            &erin,
            &[],
            Some(json!({"skill": "restart", "target": "dev-ssh", "inputs": {"service": "x"}})),
        )
        .await;
        problem(&unseen, 400, "invalid_request", &[("body", "/skill")]);
        assert!(!unseen.json.to_string().contains("systemctl"), "{unseen:?}");

        // Frank, an admin, sees it and shares it with prod; erin then reads it, and may not
        // change it.
        let listed = send(&app, "GET", "/api/v1/skills", &frank, &[], None).await;
        assert_eq!(ok(&listed)["items"][0]["name"], "restart");
        let tag = made.json["etag"].as_str().unwrap().to_owned();
        let mut to_prod = skill.clone();
        to_prod["roles"] = json!(["prod"]);
        let shared = send(
            &app,
            "PUT",
            path,
            &frank,
            &[("if-match", &tag)],
            Some(to_prod),
        )
        .await;
        assert_eq!(ok(&shared)["version"], 2);
        assert_eq!(shared.json["owner"], made.json["owner"]);
        assert_eq!(shared.json["owner_name"], "alice name");
        let read = send(&app, "GET", path, &erin, &[], None).await;
        assert_eq!(ok(&read)["roles"], json!(["prod"]));
        assert_eq!(read.json["editable"], false);
        problem(
            &send(
                &app,
                "PUT",
                path,
                &erin,
                &[("if-match", "*")],
                Some(skill.clone()),
            )
            .await,
            403,
            "forbidden",
            &[],
        );
        // Alice changes her words without naming roles: frank's stay.
        let mut words = skill.clone();
        words["instructions"] = json!("Restart {service} with systemctl, then check it is active.");
        let changed = send(&app, "PUT", path, &alice, &[("if-match", "*")], Some(words)).await;
        assert_eq!(ok(&changed)["version"], 3);
        assert_eq!(changed.json["roles"], json!(["prod"]));

        // What it said before is hers to read, and an admin's; erin uses it and reads none of it.
        // Frank's sharing it changed nothing it says, so it kept no version.
        let before = "/api/v1/skills/restart/versions";
        for who in [&alice, &frank] {
            let kept = send(&app, "GET", before, who, &[], None).await;
            let items = ok(&kept)["items"].as_array().unwrap().clone();
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0]["version"], 2);
            for member in ["description", "instructions", "targets", "inputs"] {
                assert_eq!(items[0][member], made.json[member], "{member}");
            }
            assert_eq!(items[0]["written_at"], shared.json["updated_at"]);
        }
        problem(
            &send(&app, "GET", before, &erin, &[], None).await,
            403,
            "forbidden",
            &[],
        );

        // A run from it: its input is required, and no other; its target is one of the skill's.
        let start = |body: Value| send(&app, "POST", "/api/v1/runs", &alice, &[], Some(body));
        problem(
            &start(json!({"skill": "restart", "target": "dev-ssh", "inputs": {"other": "x"}}))
                .await,
            400,
            "invalid_request",
            &[("body", "/inputs/service"), ("body", "/inputs/other")],
        );
        problem(
            &start(
                json!({"skill": "restart", "target": "ops-vnc", "inputs": {"service": "nginx"}}),
            )
            .await,
            400,
            "invalid_request",
            &[("body", "/target")],
        );
        problem(
            &start(json!({"skill": "nope", "target": "dev-ssh"})).await,
            400,
            "invalid_request",
            &[("body", "/skill")],
        );
        problem(
            &start(json!({"task": "t", "target": "dev-ssh", "inputs": {"service": "nginx"}})).await,
            400,
            "invalid_request",
            &[("body", "/inputs")],
        );
        problem(
            &start(json!({"target": "dev-ssh"})).await,
            400,
            "invalid_request",
            &[("body", "/task")],
        );
        let created = start(
            json!({"skill": "restart", "target": "dev-ssh", "inputs": {"service": " nginx "}}),
        )
        .await;
        assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
        assert_eq!(created.json["task"], "Restart a service");
        assert_eq!(
            created.json["skill"],
            json!({"name": "restart", "version": 3, "inputs": {"service": "nginx"}, "corrected": false})
        );
        let id = created.json["id"].as_str().unwrap();
        let owner = shared.json["owner"].as_str().unwrap();
        let run = state.runs.get(owner, id).expect("alice's run");
        let told = run.spec.model_task();
        assert!(
            told.contains("Restart {service} with systemctl, then check it is active."),
            "{told}"
        );
        assert!(told.contains("- service: nginx"), "{told}");
        assert!(!told.contains("The person adds"), "{told}");
        let events = format!("/api/v1/runs/{id}/events");
        let followed = send(&app, "GET", &events, &alice, &[], None).await;
        assert_eq!(
            ok(&followed)["events"][0]["detail"]["skill"],
            json!({"name": "restart", "version": 3, "inputs": {"service": "nginx"}})
        );
        run.stop(owner);
        // With words of the person's too, the model hears them after the skill's.
        let created = start(json!({"skill": "restart", "target": "dev-ssh", "inputs": {"service": "db"}, "task": "Only on the replica"})).await;
        assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
        assert_eq!(created.json["task"], "Only on the replica");
        let run = state
            .runs
            .get(owner, created.json["id"].as_str().unwrap())
            .unwrap();
        assert!(
            run.spec
                .model_task()
                .ends_with("The person adds: Only on the replica")
        );
        run.stop(owner);
        // Erin may see it but not run it on a target she may not use.
        problem(
            &send(
                &app,
                "POST",
                "/api/v1/runs",
                &erin,
                &[],
                Some(json!({"skill": "restart", "target": "dev-ssh", "inputs": {"service": "x"}})),
            )
            .await,
            400,
            "invalid_request",
            &[("body", "/target")],
        );

        // Alice removes it.
        assert_eq!(
            send(&app, "DELETE", path, &alice, &[("if-match", "*")], None)
                .await
                .status,
            StatusCode::NO_CONTENT
        );
        problem(
            &send(&app, "GET", path, &frank, &[], None).await,
            404,
            "not_found",
            &[],
        );
    }

    /// A write adds only targets its writer may use (an admin: any there is), so
    /// a mistyped name is refused where it is typed, by its place; a target the skill names
    /// already stays. And a run's input says the one rule it breaks.
    #[tokio::test]
    async fn a_skill_names_only_targets_its_writer_may_use() {
        let (mut state, _root, _sp) = login_state().await;
        let mut config = (*state.config).clone();
        config.targets.admin_roles = vec!["admin".into()];
        state.config = std::sync::Arc::new(config);
        let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
        let (frank, _) = signed_in(&state, "frank", &["admin"]).await;
        let app = crate::http::router(state.clone());
        let path = "/api/v1/skills/check-disk";
        let skill = |targets: Value| {
            json!({
                "description": "Check the disk",
                "instructions": "Run `df -h` and say what is full.",
                "targets": targets,
                "inputs": ["mount"],
            })
        };
        let create = [("if-none-match", "*")];
        // A typo, and a target of another role: neither is hers, each named by its place.
        let refused = send(
            &app,
            "PUT",
            path,
            &alice,
            &create,
            Some(skill(json!(["nope-target", "dev-ssh", "lab-ssh"]))),
        )
        .await;
        problem(
            &refused,
            400,
            "invalid_request",
            &[("body", "/targets/0"), ("body", "/targets/2")],
        );
        assert_eq!(
            refused.json["errors"][0]["detail"],
            "no target nope-target that you may use"
        );
        problem(
            &send(&app, "GET", path, &alice, &[], None).await,
            404,
            "not_found",
            &[],
        );
        let made = send(
            &app,
            "PUT",
            path,
            &alice,
            &create,
            Some(skill(json!(["dev-ssh"]))),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{made:?}");
        // Frank, an admin, names any target there is, and no other.
        let any = [("if-match", "*")];
        problem(
            &send(
                &app,
                "PUT",
                path,
                &frank,
                &any,
                Some(skill(json!(["dev-ssh", "nope-target"]))),
            )
            .await,
            400,
            "invalid_request",
            &[("body", "/targets/1")],
        );
        let widened = send(
            &app,
            "PUT",
            path,
            &frank,
            &any,
            Some(skill(json!(["dev-ssh", "lab-ssh"]))),
        )
        .await;
        assert_eq!(ok(&widened)["targets"], json!(["dev-ssh", "lab-ssh"]));
        // Alice changes its words: lab-ssh, which isn't hers, is named already, and stays.
        let mut words = skill(json!(["dev-ssh", "lab-ssh"]));
        words["description"] = json!("Check the disks");
        let changed = send(&app, "PUT", path, &alice, &any, Some(words)).await;
        assert_eq!(ok(&changed)["version"], 3);
        assert_eq!(changed.json["targets"], json!(["dev-ssh", "lab-ssh"]));

        // A run's input says the one rule it breaks, in words a person reads under the field.
        let start = |mount: String| {
            send(
                &app,
                "POST",
                "/api/v1/runs",
                &alice,
                &[],
                Some(
                    json!({"skill": "check-disk", "target": "dev-ssh", "inputs": {"mount": mount}}),
                ),
            )
        };
        for (mount, why) in [
            (
                "a".repeat(MAX_INPUT + 1),
                "must be at most 1000 characters: it has 1001",
            ),
            ("  ".to_owned(), "must not be empty"),
        ] {
            let long = start(mount).await;
            problem(&long, 400, "invalid_request", &[("body", "/inputs/mount")]);
            assert_eq!(long.json["errors"][0]["detail"], why);
        }
        // As a task of 4,001 characters beside a skill does: "1 to" was never true of it.
        let wordy = send(
            &app,
            "POST",
            "/api/v1/runs",
            &alice,
            &[],
            Some(
                json!({"skill": "check-disk", "target": "dev-ssh", "inputs": {"mount": "/"},
                "task": "a".repeat(crate::runs::MAX_TASK + 1)}),
            ),
        )
        .await;
        problem(&wordy, 400, "invalid_request", &[("body", "/task")]);
        let why = wordy.json["errors"][0]["detail"].as_str().unwrap();
        assert!(
            why.starts_with("must be at most ") && !why.contains("NUL"),
            "{why}"
        );
    }

    #[test]
    fn the_operations_are_found_by_method_and_path() {
        let find = |m: Method, p: &str| SkillOp::find(&m, p);
        assert_eq!(find(Method::GET, "skills"), Some(SkillOp::List));
        assert_eq!(find(Method::POST, "skills"), None);
        assert_eq!(
            find(Method::GET, "skills/deploy"),
            Some(SkillOp::Get("deploy".into()))
        );
        assert_eq!(
            find(Method::PUT, "skills/deploy"),
            Some(SkillOp::Put("deploy".into()))
        );
        assert_eq!(
            find(Method::DELETE, "skills/deploy"),
            Some(SkillOp::Delete("deploy".into()))
        );
        assert_eq!(find(Method::GET, "skills/"), None);
        assert_eq!(find(Method::GET, "skills/a/b"), None);
        assert_eq!(find(Method::POST, "skills/deploy"), None);
        assert_eq!(SkillOp::Put("x".into()).id(), "skill_put");
    }

    /// A chat is told its owner's own skills and those shared with one of their
    /// roles, never an admin's view of every person's. Alice's unshared skill reaches frank's
    /// (an admin's) run neither in its list nor by `use_skill`, until it is shared with his role.
    #[tokio::test]
    async fn a_chat_is_told_the_owner_s_skills_not_every_one_an_admin_sees() {
        let (mut state, _root, _sp) = login_state().await;
        let mut config = (*state.config).clone();
        config.targets.admin_roles = vec!["admin".into()];
        state.config = std::sync::Arc::new(config);
        let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
        let (frank, frank_id) = signed_in(&state, "frank", &["admin"]).await;
        let app = crate::http::router(state.clone());
        let skill = |description: &str| json!({"description": description, "instructions": "Do it.", "targets": [], "inputs": []});
        let made = send(
            &app,
            "PUT",
            "/api/v1/skills/restart",
            &alice,
            &[("if-none-match", "*")],
            Some(skill("Alice's restart")),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{made:?}");
        let made = send(
            &app,
            "PUT",
            "/api/v1/skills/tidy",
            &frank,
            &[("if-none-match", "*")],
            Some(skill("Frank's tidy")),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{made:?}");
        // Frank sees both in Skills, as an admin does.
        let listed =
            ok(&send(&app, "GET", "/api/v1/skills", &frank, &[], None).await)["items"].clone();
        assert_eq!(listed.as_array().map(Vec::len), Some(2), "{listed}");

        let targets = ["dev-ssh".to_owned()];
        let names = |told: Vec<salsa_ipc::runner::SkillBrief>| -> Vec<String> {
            told.into_iter().map(|k| k.name).collect()
        };
        assert_eq!(names(for_chat(&state, &frank_id, &targets).await), ["tidy"]);
        assert_eq!(
            names(for_chat(&state, &alice_id, &targets).await),
            ["restart"]
        );
        let refused = picked(&state, &frank_id, &targets, "restart", None)
            .await
            .unwrap_err();
        assert!(refused.contains("has no skill named restart"), "{refused}");
        assert!(
            picked(&state, &frank_id, &targets, "tidy", None)
                .await
                .is_ok()
        );

        // Shared with admin, it is his too.
        let shared = send(&app, "PUT", "/api/v1/skills/restart", &frank, &[("if-match", "*")], Some(json!({"description": "Alice's restart", "instructions": "Do it.", "targets": [], "inputs": [], "roles": ["admin"]}))).await;
        assert_eq!(ok(&shared)["version"], 2);
        assert_eq!(
            names(for_chat(&state, &frank_id, &targets).await),
            ["restart", "tidy"]
        );
        let (used, _) = picked(&state, &frank_id, &targets, "restart", None)
            .await
            .unwrap();
        assert_eq!(used.version, 2);
    }
}
