//! A person's chat links through the API, with the `session` scheme alone: Preferences' chat
//! sections.
//!
//! - **The operations:** `chat_link_get` and `chat_link_delete` at `/api/v1/me/chats/{chat}`, and
//!   `chat_link_code` at `/api/v1/me/chats/{chat}/code`, `{chat}` one of
//!   `teams`, `slack` and `discord`. Microsoft Teams' own came first, and stay:
//!   `teams_link_get`, `teams_link_delete` and `teams_link_code` at `/api/v1/me/teams`,
//!   the same as `chat_link_*` with `teams`.
//! - **The order:** the API's steps run in `app_api`; then here the query, `If-Match` (a delete),
//!   the caller's kind (a person, or `--dev`'s browser), and the server's bot, each answering its
//!   first failure.
//! - **What it shows:** whether the server has the chat's bot (`bot`), the account linked (the
//!   name the chat shows, and when), the code waiting to be sent to the bot, and what to send it
//!   (`command`, chat_link_* alone). Never the chat's ids or the conversation.
//! - **The link's tag** is a hash of who it links and when, or of nothing when there is none: a
//!   delete by tag removes the link that was read.
//! - **Audited:** a link and an unlink (`chat.linked`, `chat.unlinked`): a linked account
//!   confirms the person's held actions. A code isn't: it links nothing until it is sent. Asking
//!   for a Discord code registers its bot's `/link` command, once a process.

use axum::http::header::IF_MATCH;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::audit::Event;
use salsa_ipc::time::rfc3339;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::admin_api::tagged;
use crate::api::{ApiError, Code};
use crate::app_api::no_query;
use crate::chat::Chat;

/// What a call does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Act {
    Get,
    Code,
    Delete,
}

/// One of the operations: what it does, to which chat's link (`None`: a name that is no chat,
/// 404), and whether by Teams' own path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChatOp {
    pub(crate) act: Act,
    pub(crate) chat: Option<Chat>,
    /// `/me/teams`'s (`teams_link_*`).
    teams_path: bool,
}

/// An operation on a chat there is.
#[derive(Debug, Clone, Copy)]
struct Known {
    act: Act,
    chat: Chat,
    teams_path: bool,
}

impl ChatOp {
    /// The operation `method` and `rest` (the path after `/api/v1/me/`) name: `teams…` or
    /// `chats/{chat}…`.
    pub(crate) fn find(method: &axum::http::Method, rest: &str) -> Option<Self> {
        use axum::http::Method;
        let (chat, tail, teams_path) = if let Some(tail) = rest.strip_prefix("teams") {
            (Some(Chat::Teams), tail, true)
        } else {
            let named = rest.strip_prefix("chats/")?;
            let (name, tail) = named.split_at(named.find('/').unwrap_or(named.len()));
            if name.is_empty() {
                return None;
            }
            (Chat::parse(name), tail, false)
        };
        let act = match (method, tail) {
            (&Method::GET, "") => Act::Get,
            (&Method::DELETE, "") => Act::Delete,
            (&Method::POST, "/code") => Act::Code,
            _ => return None,
        };
        Some(Self {
            act,
            chat,
            teams_path,
        })
    }

    pub(crate) fn id(self) -> &'static str {
        match (self.teams_path, self.act) {
            (true, Act::Get) => "teams_link_get",
            (true, Act::Code) => "teams_link_code",
            (true, Act::Delete) => "teams_link_delete",
            (false, Act::Get) => "chat_link_get",
            (false, Act::Code) => "chat_link_code",
            (false, Act::Delete) => "chat_link_delete",
        }
    }
}

/// A principal's link in a chat, as the API shows it: who, since when, and its tag's text.
struct Linked {
    name: String,
    user_id: String,
    linked_at: i64,
}

/// The operation, for `principal`.
pub(crate) async fn serve(
    state: &AppState,
    op: ChatOp,
    principal: Principal,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    no_query(uri, op.id())?;
    let Some(chat) = op.chat else {
        return Err(ApiError::new(
            Code::NotFound,
            "no such chat: name teams, slack or discord",
        ));
    };
    let op = Known {
        act: op.act,
        chat,
        teams_path: op.teams_path,
    };
    match op.act {
        Act::Get => get(state, op, &owner(&principal, op.chat)?).await,
        Act::Code => code(state, op, &owner(&principal, op.chat)?),
        Act::Delete => delete(state, op.chat, &principal, headers).await,
    }
}

/// The caller's id: a person's, or `--dev`'s browser's.
fn owner(principal: &Principal, chat: Chat) -> Result<String, ApiError> {
    match principal {
        Principal::Dev | Principal::User(_) => Ok(principal.id().to_owned()),
        _ => Err(ApiError::new(
            Code::Forbidden,
            format!(
                "a {} account is linked by a person, in Preferences",
                chat.name()
            ),
        )),
    }
}

/// The link's tag: `"` + 32 hex digits of SHA-256 over who it links and when + `"`, or over
/// nothing when there is none.
fn etag(principal: &str, link: Option<&Linked>) -> String {
    let text = link.map_or_else(String::new, |l| {
        format!("{principal}\n{}\n{}", l.user_id, l.linked_at)
    });
    let digest = Sha256::digest(text.as_bytes());
    format!("\"{}\"", &salsa_ipc::hex(&digest)[..32])
}

/// `principal`'s link in `chat`, from the store: Teams' own, or the other chats'.
fn linked(
    s: &salsa_control::store::Store,
    chat: Chat,
    principal: &str,
) -> anyhow::Result<Option<Linked>> {
    Ok(match chat {
        Chat::Teams => s.teams_link(principal)?.map(|l| Linked {
            name: l.name,
            user_id: l.user_id,
            linked_at: l.linked_at,
        }),
        _ => s.chat_link(principal, chat.as_str())?.map(|l| Linked {
            name: l.name,
            user_id: l.user_id,
            linked_at: l.linked_at,
        }),
    })
}

/// `principal`'s link in `chat`, read.
async fn read(state: &AppState, chat: Chat, principal: &str) -> Result<Option<Linked>, ApiError> {
    let id = principal.to_owned();
    state
        .db
        .run(move |s| linked(s, chat, &id))
        .await
        .map_err(ApiError::store_failed)
}

/// `TeamsLink`, or `ChatLink` (its `chat` and `command` too).
fn shown(state: &AppState, op: Known, who: &str, link: Option<&Linked>) -> Value {
    let code = crate::chat::codes(state, op.chat).waiting(who);
    let mut shown = json!({
        "bot": op.chat.configured(state),
        "linked": link.map(|l| json!({"name": l.name, "linked_at": rfc3339(l.linked_at)})),
        "code": code.as_ref().map(|c| json!({"code": c.code, "expires_at": rfc3339(c.expires_at)})),
        "etag": etag(who, link),
    });
    if !op.teams_path {
        shown["chat"] = json!(op.chat.as_str());
        shown["command"] = json!(code.map(|c| op.chat.command(&c.code)));
    }
    shown
}

/// `GET`: the caller's link.
async fn get(state: &AppState, op: Known, who: &str) -> Result<Response, ApiError> {
    let link = read(state, op.chat, who).await?;
    Ok(tagged(StatusCode::OK, shown(state, op, who, link.as_ref())))
}

/// The error when the server has no bot of `chat`.
fn no_bot(chat: Chat) -> ApiError {
    ApiError::new(
        Code::NotFound,
        format!(
            "this server has no {} bot: an admin sets one up ([{}])",
            chat.name(),
            chat.as_str()
        ),
    )
}

/// `POST …/code`: a new code to send to the bot, replacing the caller's.
fn code(state: &AppState, op: Known, who: &str) -> Result<Response, ApiError> {
    if !op.chat.configured(state) {
        return Err(no_bot(op.chat));
    }
    if op.chat == Chat::Discord {
        let state = state.clone();
        state.tracker.clone().spawn(async move {
            crate::chat::discord::register(&state).await;
        });
    }
    let code = crate::chat::codes(state, op.chat).code(who);
    let mut body = json!({"code": code.code, "expires_at": rfc3339(code.expires_at)});
    if !op.teams_path {
        body["command"] = json!(op.chat.command(&code.code));
    }
    Ok((StatusCode::CREATED, axum::Json(body)).into_response())
}

/// `DELETE`, by its precondition: the caller's link, and any code of theirs waiting.
async fn delete(
    state: &AppState,
    chat: Chat,
    principal: &Principal,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let Some(tag) = headers
        .get(IF_MATCH)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).trim().to_owned())
    else {
        return Err(ApiError::new(
            Code::PreconditionRequired,
            "send If-Match with the link's ETag (or *)",
        ));
    };
    let who = owner(principal, chat)?;
    let id = who.clone();
    let removed = state
        .db
        .run(move |s| {
            let Some(link) = linked(s, chat, &id)? else {
                return Ok(None);
            };
            if tag != "*" && tag != etag(&id, Some(&link)) {
                return Ok(Some(false));
            }
            Ok(Some(match chat {
                Chat::Teams => s.remove_teams_link(&id)?,
                _ => s.remove_chat_link(&id, chat.as_str())?,
            }))
        })
        .await
        .map_err(ApiError::store_failed)?;
    crate::chat::codes(state, chat).forget(&who);
    match removed {
        Some(true) => {
            tracing::info!(principal = %who, chat = chat.as_str(), "chat account unlinked");
            state.audit.append(
                &who,
                &who,
                Event::ChatUnlinked {
                    chat: chat.as_str(),
                },
            );
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Some(false) => Err(ApiError::new(
            Code::Stale,
            format!(
                "that isn't the link's ETag: read your {} link again",
                chat.name()
            ),
        )),
        None => Err(ApiError::new(
            Code::NotFound,
            format!("you have no {} account linked", chat.name()),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_operations_are_found_by_method_and_path() {
        use axum::http::Method;
        let found = |m: &Method, rest: &str| ChatOp::find(m, rest).map(|op| (op.id(), op.chat));
        let teams = Some(Chat::Teams);
        assert_eq!(
            found(&Method::GET, "teams"),
            Some(("teams_link_get", teams))
        );
        assert_eq!(
            found(&Method::DELETE, "teams"),
            Some(("teams_link_delete", teams))
        );
        assert_eq!(
            found(&Method::POST, "teams/code"),
            Some(("teams_link_code", teams))
        );
        assert_eq!(
            found(&Method::GET, "chats/slack"),
            Some(("chat_link_get", Some(Chat::Slack)))
        );
        assert_eq!(
            found(&Method::POST, "chats/discord/code"),
            Some(("chat_link_code", Some(Chat::Discord)))
        );
        assert_eq!(
            found(&Method::DELETE, "chats/teams"),
            Some(("chat_link_delete", teams))
        );
        // A name that is no chat is the operation's, which answers 404.
        assert_eq!(
            found(&Method::GET, "chats/irc"),
            Some(("chat_link_get", None))
        );
        for (m, rest) in [
            (Method::PUT, "teams"),
            (Method::POST, "teams"),
            (Method::GET, "teams/code"),
            (Method::DELETE, "chats/slack/code"),
            (Method::GET, "teams/x"),
            (Method::GET, "chats/"),
            (Method::GET, "chats"),
        ] {
            assert_eq!(ChatOp::find(&m, rest), None, "{m} {rest}");
        }
    }

    #[test]
    fn a_link_s_tag_changes_with_who_it_links() {
        let link = Linked {
            name: "A".into(),
            user_id: "29:1".into(),
            linked_at: 1,
        };
        let other = Linked {
            user_id: "29:2".into(),
            ..Linked {
                name: "A".into(),
                user_id: String::new(),
                linked_at: 1,
            }
        };
        assert_ne!(etag("u-a", Some(&link)), etag("u-a", Some(&other)));
        assert_ne!(etag("u-a", Some(&link)), etag("u-a", None));
        assert_eq!(etag("u-a", None).len(), 34);
    }
}
