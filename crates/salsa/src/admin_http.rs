//! `salsa target` and `salsa secret` against a running server: with `--agent-file`, they work
//! through the admin API (`/api/v1/admin/`) as the file's service principal, from any machine, in
//! place of the state directory's store and vault.
//!
//! - **Who:** the principal must be an admin or a sysadmin by its roles, read by the server at
//!   each request. The API's refusal is `salsa target: forbidden: you aren't an admin of this
//!   server`, with what the principal lacks.
//! - **The CLI's checks first:** a target is checked by `salsa target add`'s own rules, and a
//!   secret's name, targets and value by `salsa secret set`'s, before anything is sent; the API
//!   checks them again.
//! - **Lists** follow `next_cursor` to the last page: `--json` prints the API's answer
//!   (`admin_target_list`, `admin_secret_list`) with every page's items and `next_cursor` null.
//! - **Edits by tag:** an add sends `If-None-Match: *`. A target's `--replace` reads the target
//!   for its `ETag` and sends it in `If-Match` (or `If-None-Match: *` when there is none), so that
//!   a change made in between is refused, not overwritten; a secret's sends `If-Match: *`, then
//!   `If-None-Match: *` when there is none. A remove sends `If-Match: *`.
//! - **A target's folder** isn't one of its settings: `--group`, and `--replace`'s folder (none
//!   without `--group`), is `admin_target_group_set` after the put.
//! - The server audits each change as the principal.

use std::path::Path;

use anyhow::{Result, anyhow};
use hyper::Method;
use hyper::body::Bytes;
use salsa_control::inventory::Entry;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::admin::{TARGET_COLUMNS, client_stops_text, read_secret, table};
use crate::cli::{self, Client, Response, ServerArgs};

/// A connection to the admin API, as the agent file's principal.
struct Admin {
    client: Client,
}

impl Admin {
    async fn connect(file: &Path) -> Result<Self> {
        let server = ServerArgs {
            json: false,
            agent_file: Some(file.to_path_buf()),
            url: None,
            state_dir: None,
        };
        // The agent file is named, so no state directory is looked for.
        let client = Client::connect(&server, || unreachable!("--agent-file is given")).await?;
        Ok(Self { client })
    }

    /// `method` on `/api/v1/admin/REST`: the answer, whatever its status.
    async fn call(
        &mut self,
        method: Method,
        rest: &str,
        headers: &[(&'static str, &str)],
        body: Option<Bytes>,
    ) -> Result<Response> {
        let path = format!("{}/api/v1/admin/{rest}", self.client.server.base_path);
        self.client.request(method, &path, headers, body).await
    }

    /// [`Admin::call`], with a status other than 2xx as its refusal.
    async fn ok(
        &mut self,
        method: Method,
        rest: &str,
        headers: &[(&'static str, &str)],
        body: Option<Bytes>,
    ) -> Result<Response> {
        let response = self.call(method, rest, headers, body).await?;
        if (200..300).contains(&response.status) {
            Ok(response)
        } else {
            Err(self.refusal(&response))
        }
    }

    /// Every item of the list at `rest`, page after page.
    async fn list(&mut self, rest: &str) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        let mut path = rest.to_owned();
        loop {
            let page = self.ok(Method::GET, &path, &[], None).await?;
            let Some(Value::Array(got)) = page.body.get("items") else {
                return Err(anyhow!("the server's answer to {rest} has no items"));
            };
            items.extend(got.iter().cloned());
            match page.body.get("next_cursor").and_then(Value::as_str) {
                Some(cursor) => {
                    let cursor: String =
                        url::form_urlencoded::byte_serialize(cursor.as_bytes()).collect();
                    path = format!("{rest}?cursor={cursor}");
                }
                None => return Ok(items),
            }
        }
    }

    /// An answer that isn't 2xx, from its problem details: `CODE: DETAIL`, or each field's
    /// refusal for `invalid_request`; `--replace` for `exists`; and for the admin check's
    /// refusal, what the principal lacks.
    fn refusal(&self, response: &Response) -> anyhow::Error {
        let body = &response.body;
        let (Some(code), Some(detail)) = (body["code"].as_str(), body["detail"].as_str()) else {
            return anyhow!(
                "the server answered HTTP {} without problem details",
                response.status
            );
        };
        // The API's way to replace is If-Match; the CLI's is --replace.
        if code == "exists"
            && let Some((exists, _)) = detail.split_once(": ")
        {
            return anyhow!("{code}: {exists}: use --replace to replace it");
        }
        // A refused request's fields each say what is wrong with it.
        let fields: Vec<&str> = body["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["detail"].as_str())
            .collect();
        let mut message = if fields.is_empty() {
            format!("{code}: {detail}")
        } else {
            format!("{code}: {}", fields.join("; "))
        };
        if code == "forbidden" && detail == salsa_edge::NOT_AN_ADMIN {
            message.push_str(&format!(
                ": the service principal {} holds no role that the server's [admin] roles or \
                 [admin] sysadmin_roles lists (an admin of the server gives it one, as salsa \
                 principal add --role admin does)",
                self.client.principal
            ));
        }
        anyhow!(message)
    }
}

/// Runs `work` on a new connection to the server the agent file `file` names.
fn with_admin<T>(file: &Path, work: impl AsyncFnOnce(&mut Admin) -> Result<T>) -> Result<T> {
    cli::runtime()?.block_on(async {
        let mut admin = Admin::connect(file).await?;
        work(&mut admin).await
    })
}

/// A JSON body.
fn json_body(value: &Value) -> Option<Bytes> {
    Some(Bytes::from(value.to_string()))
}

/// `salsa target list`: the table, or with `json` the API's answer with every page.
pub(crate) fn target_list(file: &Path, json: bool) -> Result<String> {
    let items = with_admin(file, async |admin| admin.list("targets").await)?;
    if json {
        return Ok(format!(
            "{}\n",
            json!({"items": items, "next_cursor": null})
        ));
    }
    let rows: Vec<[String; 7]> = items.iter().map(target_row).collect();
    Ok(table(TARGET_COLUMNS, &rows))
}

/// A target's row of `salsa target list`'s table, from its `AdminTarget`.
fn target_row(item: &Value) -> [String; 7] {
    let settings = &item["settings"];
    let text = |v: &Value| v.as_str().unwrap_or("-").to_owned();
    let list = |v: &Value| {
        let names: Vec<&str> = v
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if names.is_empty() {
            "-".to_owned()
        } else {
            names.join(",")
        }
    };
    let address = &settings["address"];
    let address = match address["type"].as_str() {
        Some("tcp") => format!(
            "{}:{}",
            salsa_ipc::ws::bracket(address["host"].as_str().unwrap_or_default()),
            address["port"]
        ),
        // Without its query.
        Some("websocket") => {
            let url = address["url"].as_str().unwrap_or_default();
            salsa_ipc::ws::parse_wss(url).map_or_else(|_| url.to_owned(), |u| u.without_query())
        }
        Some("client") => match address["computer"].as_str() {
            Some(computer) => format!("salsa-client:{computer}"),
            None => "salsa-client".to_owned(),
        },
        _ => "-".to_owned(),
    };
    // An rdp target's user is its login's, a vault one's.
    let user = match &settings["user"] {
        Value::Null => &settings["login"]["credentials"]["user"],
        user => user,
    };
    [
        text(&settings["name"]),
        address,
        text(user),
        text(&item["principal"]),
        list(&settings["roles"]),
        list(&settings["tags"]),
        text(&item["source"]),
    ]
}

/// `salsa target add`: puts `entry`'s settings, then its folder.
pub(crate) fn target_add(file: &Path, entry: &Entry, replace: bool) -> Result<String> {
    let name = entry.target.name.as_str();
    let rest = format!("targets/{name}");
    let body = json_body(&salsa_control::settings::document(entry));
    with_admin(file, async |admin| {
        // `--replace` replaces what it read, or makes a target of its name.
        let (etag, was_client) = if replace {
            let found = admin.call(Method::GET, &rest, &[], None).await?;
            match found.status {
                200 => (
                    found.body["etag"].as_str().map(str::to_owned),
                    !found.body["client"].is_null(),
                ),
                404 => (None, false),
                _ => return Err(admin.refusal(&found)),
            }
        } else {
            (None, false)
        };
        let precondition = match &etag {
            Some(tag) => ("if-match", tag.as_str()),
            None => ("if-none-match", "*"),
        };
        let put = admin.ok(Method::PUT, &rest, &[precondition], body).await?;
        let mut out = if put.status == 201 {
            format!("added target {name}\n")
        } else {
            format!("replaced target {name}\n")
        };
        if replace || entry.group.is_some() {
            let group = json_body(&json!({ "group": entry.group }));
            admin
                .ok(Method::POST, &format!("{rest}/group"), &[], group)
                .await
                .map_err(|e| anyhow!("{out}but its folder wasn't set: {e:#}"))?;
        }
        // A client target given an address loses its client.
        if was_client && !entry.target.enrolled_client() {
            out.push_str(&client_stops_text(name, "given an address"));
        }
        Ok(out)
    })
}

/// `salsa target remove`.
pub(crate) fn target_remove(file: &Path, name: &str) -> Result<String> {
    if !crate::admin::admin_target_name(name) {
        return Err(anyhow!("no target named {name}"));
    }
    with_admin(file, async |admin| {
        let rest = format!("targets/{name}");
        admin
            .ok(Method::DELETE, &rest, &[("if-match", "*")], None)
            .await?;
        Ok(format!("removed target {name}\n"))
    })
}

/// `SecretWrite`, serialized from borrowed parts, so that the value is in no `Value`.
#[derive(serde::Serialize)]
struct SecretWrite<'a> {
    value: &'a str,
    targets: &'a [String],
}

/// `salsa secret set`: the value read from stdin, as the CLI reads it, put by the API.
pub(crate) fn secret_set(
    file: &Path,
    name: &str,
    targets: &[String],
    replace: bool,
) -> Result<String> {
    salsa_keys::vault::check_binding(name, targets).map_err(|e| anyhow!(e))?;
    let value = read_secret(name)?;
    let value = std::str::from_utf8(value.expose())
        .map_err(|_| anyhow!(salsa_keys::vault::value_rule(name)))?;
    let body = Zeroizing::new(serde_json::to_vec(&SecretWrite { value, targets })?);
    let rest = format!("secrets/{name}");
    with_admin(file, async |admin| {
        let put = async |admin: &mut Admin, precondition| {
            let body = Some(Bytes::copy_from_slice(&body));
            admin.call(Method::PUT, &rest, &[precondition], body).await
        };
        let mut answer = if replace {
            put(admin, ("if-match", "*")).await?
        } else {
            put(admin, ("if-none-match", "*")).await?
        };
        // `--replace` of a secret there isn't sets it.
        if replace && answer.status == 404 {
            answer = put(admin, ("if-none-match", "*")).await?;
        }
        let verb = match answer.status {
            201 => "set",
            200 => "replaced",
            _ => return Err(admin.refusal(&answer)),
        };
        Ok(format!("{verb} secret {name} for {}\n", targets.join(", ")))
    })
}

/// `salsa secret list`: the table, or with `json` the API's answer with every page.
pub(crate) fn secret_list(file: &Path, json: bool) -> Result<String> {
    let items = with_admin(file, async |admin| admin.list("secrets").await)?;
    if json {
        return Ok(format!(
            "{}\n",
            json!({"items": items, "next_cursor": null})
        ));
    }
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let rows: Vec<[String; 3]> = items
        .iter()
        .map(|s| {
            let targets: Vec<&str> = s["targets"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            [text(&s["name"]), targets.join(","), text(&s["updated_at"])]
        })
        .collect();
    Ok(table(["NAME", "TARGETS", "UPDATED"], &rows))
}

/// `salsa secret remove`.
pub(crate) fn secret_remove(file: &Path, name: &str) -> Result<String> {
    if !salsa_ipc::control::valid_secret_name(name) {
        return Err(anyhow!("no secret named {name}"));
    }
    with_admin(file, async |admin| {
        let rest = format!("secrets/{name}");
        admin
            .ok(Method::DELETE, &rest, &[("if-match", "*")], None)
            .await?;
        Ok(format!("removed secret {name}\n"))
    })
}
