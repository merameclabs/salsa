//! The server's settings, read-only: `admin_settings_get`, `GET
//! /api/v1/admin/settings`, after the admin check. The configuration file and `salsa
//! serve`'s flags stay the source: this reads what the edge started with, and changes nothing.
//!
//! - **The shape** is generic, so a new key needs no new schema: `{mode, sections}`, each section
//!   a table (`server` for the flags; a repeated table, `[[witness]]` or `[[mcp.client]]`, once per
//!   entry with its `name`) and its keys, each with its value and, for the budgets, its default
//!   and range.
//! - **Never a secret.** `[oidc]`'s client secret (and `[teams]`'s) is a key with a null value and
//!   `redacted` true;
//!   a webhook witness's URL is shown as its origin alone, `redacted` when it had a userinfo,
//!   path, query or fragment (any may hold a credential). A file's path is shown, never its
//!   contents (a TLS key's included).
//! - Not listed: `--dev`'s `[[target]]` tables (the inventory, in Connections) and `salsa
//!   serve`'s own `[cgroups]`, `[compartments]` and `[gpu]`, which the edge never reads.

use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::ApiError;
use crate::app_api::no_query;
use crate::config::{self, Config, WitnessKind};

/// One key of a section: `{key, value, default, min, max, redacted}`.
fn key(name: &str, value: Value) -> Value {
    json!({"key": name, "value": value, "default": null, "min": null, "max": null, "redacted": false})
}

/// A budget's key: its value, default and range.
fn bounded(name: &str, value: u32, default: u32, range: &std::ops::RangeInclusive<u32>) -> Value {
    json!({
        "key": name,
        "value": value,
        "default": default,
        "min": range.start(),
        "max": range.end(),
        "redacted": false,
    })
}

/// A key whose value is a secret: never shown.
fn secret(name: &str) -> Value {
    json!({"key": name, "value": null, "default": null, "min": null, "max": null, "redacted": true})
}

fn section(table: &str, name: Option<&str>, keys: Vec<Value>) -> Value {
    json!({"table": table, "name": name, "keys": keys})
}

/// A webhook's URL as its origin alone (`https://host[:port]/`): its userinfo, path, query and
/// fragment may each hold a credential (many webhooks' paths are their secret); and whether any of
/// them was there.
fn shown_url(url: &url::Url) -> (String, bool) {
    let shown = format!("{}/", url.origin().ascii_serialization());
    let redacted = !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some();
    (shown, redacted)
}

fn path(p: &std::path::Path) -> Value {
    json!(p.display().to_string())
}

/// `AdminSettings` of the edge's settings.
pub(crate) fn document(edge: &crate::EdgeConfig) -> Value {
    let c: &Config = &edge.targets;
    let mut sections = Vec::new();
    let webtransport = match edge.webtransport {
        crate::quic::WebTransport::Off => "off",
        crate::quic::WebTransport::On => "on",
        crate::quic::WebTransport::Blackhole => "blackhole",
    };
    sections.push(section(
        "server",
        None,
        vec![
            key("version", json!(edge.server_version)),
            key("commit", json!(edge.commit)),
            key("listen", json!(edge.listen.to_string())),
            key("public_url", json!(edge.public_url)),
            key("state_dir", path(&edge.state_dir)),
            key("session_linger_s", json!(edge.session_linger.as_secs())),
            key("webtransport", json!(webtransport)),
        ],
    ));
    let mut limit_keys = Vec::new();
    for (name, default, range, field) in &config::LIMITS {
        let mut value = c.limits;
        limit_keys.push(bounded(name, *field(&mut value), *default, range));
    }
    sections.push(section("limits", None, limit_keys));
    let budget = c.budget_defaults;
    sections.push(section(
        "budget",
        None,
        vec![
            bounded(
                "desktops",
                c.budget.desktops,
                budget.desktops,
                &config::BUDGET_DESKTOPS,
            ),
            bounded(
                "encode_units",
                c.budget.encode_units,
                budget.encode_units,
                &config::BUDGET_ENCODE_UNITS,
            ),
            {
                let mut lean = key("lean_launch", json!(c.budget.lean_launch));
                lean["default"] = json!(budget.lean_launch);
                lean
            },
        ],
    ));
    if !edge.dev {
        sections.push(section(
            "admin",
            None,
            vec![
                key("roles", json!(c.admin_roles)),
                key("sysadmin_roles", json!(c.sysadmin_roles)),
                key("approver_roles", json!(c.approver_roles)),
            ],
        ));
        let oidc = match &c.oidc {
            None => vec![key("issuer", Value::Null)],
            Some(o) => vec![
                key("issuer", json!(o.0.issuer)),
                key("client_id", json!(o.0.client_id)),
                secret("client_secret"),
                key("scopes", json!(o.0.scopes)),
                key("ca_certificates", json!(o.0.extra_roots.len())),
            ],
        };
        sections.push(section("oidc", None, oidc));
        sections.push(section(
            "login",
            None,
            vec![key("session_ttl_s", json!(c.session_ttl_s))],
        ));
        sections.push(section(
            "oauth",
            None,
            vec![
                key("cimd", json!(c.oauth.cimd)),
                key("ca_certificates", json!(c.oauth.extra_roots.len())),
            ],
        ));
    }
    sections.push(section(
        "ssh",
        None,
        vec![
            key("cert_ttl_s", json!(c.cert_ttl_s)),
            key("prompt_timeout_s", json!(c.prompt_timeout_s)),
        ],
    ));
    sections.push(section(
        "policy",
        None,
        vec![key("confirm_ttl_s", json!(c.confirm_ttl_s))],
    ));
    sections.push(section(
        "recording",
        None,
        vec![
            key("mode", json!(c.recording.mode.as_str())),
            key("input", json!(c.recording.input)),
            key("freeze_after_s", json!(c.recording.freeze_after_s)),
            key("auditor_role", json!(c.recording.auditor_role)),
        ],
    ));
    sections.push(section(
        "dialer",
        None,
        vec![key("allow_loopback", json!(c.allow_loopback))],
    ));
    sections.push(section(
        "tls",
        None,
        match &c.tls {
            None => vec![key("cert_file", Value::Null), key("key_file", Value::Null)],
            Some(t) => vec![
                key("cert_file", path(&t.cert_file)),
                key("key_file", path(&t.key_file)),
            ],
        },
    ));
    sections.push(section(
        "jobs",
        None,
        vec![key("ttl_s", json!(c.jobs.ttl_s))],
    ));
    let cidrs: Vec<String> = c.sandboxes.cidrs.iter().map(ToString::to_string).collect();
    sections.push(section(
        "sandboxes",
        None,
        vec![
            key("domains", json!(c.sandboxes.domains)),
            key("cidrs", json!(cidrs)),
            key("max_ttl_s", json!(c.sandboxes.max_ttl_s)),
        ],
    ));
    sections.push(section(
        "rdp",
        None,
        vec![key(
            "h264_decoder",
            json!(
                c.h264_decoder
                    .map(|config::H264Decoder::OpenH264| "openh264")
            ),
        )],
    ));
    sections.push(section(
        "embed",
        None,
        match &c.embed {
            None => vec![key("origins", json!([])), key("principals", json!([]))],
            Some(e) => vec![
                key("origins", json!(e.origins)),
                key("principals", json!(e.principals)),
            ],
        },
    ));
    // The Teams bot, its client secret never shown.
    sections.push(section(
        "teams",
        None,
        match &c.teams {
            None => vec![key("app_id", Value::Null)],
            Some(t) => vec![
                key("app_id", json!(t.app_id)),
                secret("app_password"),
                key("tenant", json!(t.tenant)),
                key(
                    "bot_framework",
                    json!(t.bot_framework.as_ref().map(config::PushService::origin)),
                ),
                key(
                    "other_recipients",
                    json!(
                        t.other_recipients
                            .iter()
                            .map(config::Recipient::shown)
                            .collect::<Vec<_>>()
                    ),
                ),
                key("agent_words", json!(t.agent_words)),
            ],
        },
    ));
    // The Slack app and the Discord bot, their secrets never shown.
    sections.push(section(
        "slack",
        None,
        match &c.slack {
            None => vec![key("api", Value::Null)],
            Some(s) => vec![
                secret("bot_token"),
                secret("signing_secret"),
                key("agent_words", json!(s.agent_words)),
                key(
                    "api",
                    json!(s.api.as_ref().map(config::PushService::origin)),
                ),
            ],
        },
    ));
    sections.push(section(
        "discord",
        None,
        match &c.discord {
            None => vec![key("application_id", Value::Null)],
            Some(d) => vec![
                key("application_id", json!(d.application_id)),
                key("public_key", json!(salsa_ipc::hex(&d.public_key))),
                secret("bot_token"),
                key("agent_words", json!(d.agent_words)),
                key(
                    "api",
                    json!(d.api.as_ref().map(config::PushService::origin)),
                ),
            ],
        },
    ));
    for w in &c.witnesses {
        let keys = match &w.kind {
            WitnessKind::File { path: p } => vec![key("kind", json!("file")), key("path", path(p))],
            WitnessKind::Webhook { url, ca_file } => {
                let (shown, redacted) = shown_url(url);
                let mut url = key("url", json!(shown));
                url["redacted"] = json!(redacted);
                vec![
                    key("kind", json!("webhook")),
                    url,
                    key(
                        "ca_file",
                        json!(ca_file.as_deref().map(|p| p.display().to_string())),
                    ),
                ]
            }
        };
        sections.push(section("witness", Some(&w.name), keys));
    }
    for m in &c.mcp_clients {
        sections.push(section(
            "mcp.client",
            Some(&m.name),
            vec![key("max_wait_ms", json!(m.max_wait_ms))],
        ));
    }
    json!({
        "mode": if edge.dev { "dev" } else { "login" },
        "sections": sections,
    })
}

/// `GET /admin/settings`: the settings the edge started with.
pub(crate) async fn get(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    no_query(uri, "admin_settings_get")?;
    Ok(axum::Json(document(&state.config)).into_response())
}
