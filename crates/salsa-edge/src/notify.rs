//! Notifications of a person's runs: when a run needs its person, or ends, the
//! edge sends a Web Push message to each browser the person turned notifications on in
//! ([`crate::push`]), for each kind their preferences choose (`notify`).
//!
//! - **What notifies** ([`Kind`], [`kind_of`]): a confirmation held (`confirm`), the agent waiting
//!   for their reply (`reply`), the agent asking for a person (`request`), a run that ended
//!   without finishing (`failed`: failed, over its budget, or killed), and a run that ended
//!   (`ended`: done, or stopped). Each is read from the run's own events, which a follower
//!   ([`follow`]) reads as they come. It remembers what the person was told of and hasn't answered
//!   ([`Told`]), so that a run a restart of the server resumed, which says what it waits for
//!   again, doesn't notify of it again.
//! - **What a message says** ([`Note`]): the run's name (its task's first line, clipped), its
//!   target, what it needs, and the path in the app that answers it: the confirmation, or the run
//!   beside its target. Never a held action's words, the agent's request's reason (untrusted text
//!   that may hold anything), a secret or a screenshot. A failed run says why only when the edge
//!   saw the reason itself (its `ended` event's `why`: its provider's refusal or trouble, or its
//!   turns), as its first line clipped ([`MAX_REASON`]): never the model's or a target's words.
//! - **Chats**: the same news goes to each chat the person
//!   linked (Microsoft Teams, Slack, Discord: [`crate::chat::notify`]), for the kinds they chose,
//!   with or without a browser subscribed.
//! - **E-mail**: a person with no browser subscribed gets the same news by
//!   e-mail, at their account's verified email, when `[smtp]` names a mail server
//!   ([`crate::mail::notify`]). One with a browser gets none: the push reaches them.
//! - **A browser that is gone** (the push service's 404 or 410) is forgotten. Nothing is retried:
//!   the push service keeps a message for the browser while it is away ([`crate::push::TTL_S`]).

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;

use crate::AppState;
use crate::push::{self, Endpoint, Sent};
use crate::runs::Run;

/// Why a notification is sent: the members of the preferences' `notify`, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Confirm,
    Reply,
    Request,
    Failed,
    Ended,
}

impl Kind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Reply => "reply",
            Self::Request => "request",
            Self::Failed => "failed",
            Self::Ended => "ended",
        }
    }
}

/// The longest run name a message carries, in characters.
const MAX_NAME: usize = 80;
/// How long a follower waits for a run's next event before it looks again.
const FOLLOW_WAIT: Duration = Duration::from_secs(300);

/// What a run's person was told of and hasn't answered yet: its follower's memory, so that a need
/// the run says again isn't news. A run says one again after a restart of the server (its
/// `resumed` event): its runner goes on from the model's last answer, so it waits for the same
/// reply with a new `asking` event, has the call that was held held again (a new `confirmation`,
/// under a new approval), or asks for a person again (a new `lease`). Each of those once, after
/// the restart, is what the person already has a notification of.
///
/// Each need keeps the `at` of the event that began it, said again or not: since when the person
/// has been waited for, which the run's `since` says.
#[derive(Debug, Default)]
pub(crate) struct Told {
    /// The agent waits for their reply, since this: until their next message.
    reply: Option<Value>,
    /// The held action that waits for their confirmation, in its event's words, and since when:
    /// until it is decided.
    held: Option<(String, Value)>,
    /// The agent's open request for a person, as its `lease` event has it, and since when: until
    /// the lease has none.
    asked: Option<(Value, Value)>,
    /// The held action that waited when the server restarted: the same one held next isn't news.
    held_before: Option<(String, Value)>,
    /// The kind of the request that was open when the server restarted: the next request of that
    /// kind isn't news (its reason is the model's words, which it may put differently).
    asked_before: Option<(String, Value)>,
}

impl Told {
    /// What `event` notifies of, if anything, and what stands after it.
    pub(crate) fn hears(&mut self, event: &Value) -> Option<Kind> {
        let detail = &event["detail"];
        let at = || event["at"].clone();
        match event["kind"].as_str()? {
            "resumed" => {
                // The approvals and the sessions were the stopped server's: nothing is held or
                // asked for now. What was is kept apart, for the resumed runner's saying it again.
                if let Some(held) = self.held.take() {
                    self.held_before = Some(held);
                }
                if let Some((asked, since)) = self.asked.take()
                    && let Some(kind) = asked["kind"].as_str()
                {
                    self.asked_before = Some((kind.to_owned(), since));
                }
                None
            }
            "confirmation" => {
                let text = event["text"].as_str().unwrap_or_default().to_owned();
                let before = self
                    .held_before
                    .take()
                    .filter(|(before, _)| *before == text)
                    .map(|(_, since)| since);
                let again = before.is_some();
                self.held = Some((text, before.unwrap_or_else(at)));
                (!again).then_some(Kind::Confirm)
            }
            "decided" => {
                self.held = None;
                None
            }
            "asking" => {
                let new = self.reply.is_none();
                self.reply.get_or_insert_with(at);
                new.then_some(Kind::Reply)
            }
            "message" => {
                self.reply = None;
                None
            }
            "lease" => {
                let request = detail.get("request").filter(|r| !r.is_null()).cloned();
                let Some(asked) = request else {
                    self.asked = None;
                    return None;
                };
                let before = self
                    .asked_before
                    .take()
                    .filter(|(before, _)| asked["kind"] == before.as_str())
                    .map(|(_, since)| since);
                let same = self
                    .asked
                    .take()
                    .filter(|(was, _)| *was == asked)
                    .map(|(_, since)| since);
                let since = same.or(before);
                let new = since.is_none();
                self.asked = Some((asked, since.unwrap_or_else(at)));
                new.then_some(Kind::Request)
            }
            "ended" => match detail["state"].as_str()? {
                "done" | "stopped" => Some(Kind::Ended),
                _ => Some(Kind::Failed),
            },
            _ => None,
        }
    }

    /// Since when the agent has waited for the person's reply, if it does.
    pub(crate) fn reply_since(&self) -> Option<&Value> {
        self.reply.as_ref()
    }

    /// Since when the held action has waited for the person's confirmation, if one does.
    pub(crate) fn held_since(&self) -> Option<&Value> {
        self.held.as_ref().map(|(_, since)| since)
    }

    /// Since when the agent's request for a person has been open, if one is.
    pub(crate) fn asked_since(&self) -> Option<&Value> {
        self.asked.as_ref().map(|(_, since)| since)
    }
}

/// A run's name in a message: its task's first line, clipped to [`MAX_NAME`] characters.
fn name_of(task: &str) -> String {
    let line = task
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut name: String = line.chars().take(MAX_NAME).collect();
    if line.chars().count() > MAX_NAME {
        name.push('…');
    }
    name
}

/// The most characters of a failed run's reason a message says.
const MAX_REASON: usize = 200;

/// A failed run's reason in a message: its `ended` event's text, its first line clipped to
/// [`MAX_REASON`] characters, with no full stop at its end.
fn reason_of(event: &Value) -> String {
    let text = event["text"].as_str().unwrap_or("");
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut reason: String = line.chars().take(MAX_REASON).collect();
    if line.chars().count() > MAX_REASON {
        reason.push('…');
    }
    reason.trim_end_matches('.').to_owned()
}

/// What a message says: the service worker shows `title` and `body`, and opens `url` (a path
/// in the app) when the notification is clicked. `tag` is the run's id: a newer notification
/// of a run replaces the one before it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Note {
    pub(crate) kind: &'static str,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) url: String,
    pub(crate) tag: String,
}

/// `text` as one segment of a path: every byte but the unreserved ones percent-encoded.
pub(crate) fn segment(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The note of `kind` for the run `id` of `task` on `target`, from its event `event`.
pub(crate) fn note(kind: Kind, id: &str, task: &str, target: &str, event: &Value) -> Note {
    let name = name_of(task);
    let run_url = format!("/app/targets/{}?focus=agent&run={id}", segment(target));
    let (title, body, url) = match kind {
        Kind::Confirm => {
            let approval = event["detail"]["approval"].as_str().unwrap_or_default();
            let url = if approval.is_empty() {
                run_url
            } else {
                format!("/app/confirmations/{}", segment(approval))
            };
            // Held for an approver (approver role): another person decides it.
            if event["detail"]["hold"] == "approver" {
                (
                    "An approver confirms your agent's action",
                    format!("{name}, on {target}: the agent waits for an approver other than you."),
                    url,
                )
            } else {
                (
                    "A confirmation waits for you",
                    format!("{name}, on {target}: confirm or deny the agent's action."),
                    url,
                )
            }
        }
        Kind::Reply => (
            "An agent waits for your reply",
            format!("{name}, on {target}: the agent answered. Reply, or mark it done."),
            run_url,
        ),
        Kind::Request => (
            "An agent asks for a person",
            format!("{name}, on {target}: the agent needs you to step in."),
            run_url,
        ),
        Kind::Failed => {
            let detail = &event["detail"];
            let why = match detail["state"].as_str() {
                Some("budget") => "it reached its token budget".to_owned(),
                Some("killed") => "its agent was killed".to_owned(),
                // Why it failed, when Salsa's own words or its provider's say it (never the
                // model's or the target's): its `ended_reason`.
                _ => match detail["why"].as_str() {
                    Some(crate::runs::WHY_PROVIDER) => format!(
                        "it failed: {}. Its LLM provider {} is an admin's to mend, under Agents, \
                         LLM providers",
                        reason_of(event),
                        detail["provider"].as_str().unwrap_or("")
                    ),
                    Some(crate::runs::WHY_TURNS) => format!("it failed: {}", reason_of(event)),
                    // Their text holds the target's or the model's words: whose it is, alone.
                    Some(crate::runs::WHY_TARGET) => {
                        "it failed: a target wouldn't open a session for it".to_owned()
                    }
                    Some(crate::runs::WHY_MODEL) => {
                        "it failed: the model gave up on the task".to_owned()
                    }
                    _ => "it failed".to_owned(),
                },
            };
            (
                "A run ended unfinished",
                format!("{name}, on {target}: {why}."),
                run_url,
            )
        }
        Kind::Ended => {
            let how = match event["detail"]["state"].as_str() {
                Some("stopped") => "it was stopped",
                _ => "it is done",
            };
            (
                "A run ended",
                format!("{name}, on {target}: {how}."),
                run_url,
            )
        }
    };
    Note {
        kind: kind.as_str(),
        title: title.to_owned(),
        body,
        url,
        tag: id.to_owned(),
    }
}

/// Tells each approver but its user of `approval`, held for an approver (approver role): a
/// person with a role of `[admin] approver_roles` or `[admin] roles` now, as their preferences'
/// `confirm` chooses, by each way a confirmation of their own's news reaches them (their browsers,
/// their chats with Confirm and Decline, else their email). Its note names whose agent asks and
/// the target, never what it does; a chat's buttons say that, as for their own. A grace hold
/// (a service principal's) tells no one, as a person's own doesn't: it
/// asks no one to decide, and runs by itself when its grace is out.
pub(crate) fn approvers(state: &AppState, approval: &crate::approvals::Approval) {
    if approval.grace_ms.is_some() {
        return;
    }
    let (state, a) = (state.clone(), approval.clone());
    tokio::spawn(async move {
        let config = &state.config.targets;
        let roles: Vec<String> = config
            .approver_roles
            .iter()
            .chain(&config.admin_roles)
            .cloned()
            .collect();
        let people = match state.db.run(move |s| s.holders_of(&roles)).await {
            // `--dev`'s person is its admin.
            Ok(_) if state.config.dev => vec!["dev".to_owned()],
            Ok(people) => people,
            Err(e) => {
                tracing::warn!(approval = %a.id, "notify: reading the approvers: {e:#}");
                return;
            }
        };
        let note = approver_note(&a);
        let event = serde_json::json!({
            "kind": "confirmation",
            "text": crate::runs::held_text(&a.item()),
            "detail": {"approval": a.id},
        });
        for person in people.iter().filter(|p| *p != a.user()) {
            send(&state, person, Kind::Confirm, &note, &event).await;
        }
    });
}

/// What tells an approver of `a` (approver role): whose agent asks, on which target, and the
/// confirmation's page.
fn approver_note(a: &crate::approvals::Approval) -> Note {
    let who = match &a.user_label {
        Some(user) => format!("{user}'s agent"),
        // A service principal's: its name is an admin's, not an agent's words.
        None => format!("The agent {}", a.agent_name),
    };
    Note {
        kind: Kind::Confirm.as_str(),
        title: "An agent's action waits for an approver".to_owned(),
        body: format!("{who}, on {}: confirm or deny its action.", a.target),
        url: format!("/app/confirmations/{}", segment(&a.id)),
        tag: a.id.clone(),
    }
}

/// Follows `run`'s events until it has ended, sending what each notifies of to its owner: its
/// task. A run read from the store and going on (`resumed`: its `resumed` event's sequence number)
/// is followed from its first kept event, for what stood when the server stopped ([`Told`]), but
/// nothing up to that event is sent: it was news before the restart.
pub(crate) fn follow(
    state: &AppState,
    run: &Arc<Run>,
    resumed: Option<u64>,
) -> tokio::task::JoinHandle<()> {
    let (state, run) = (state.clone(), run.clone());
    tokio::spawn(async move {
        let mut after = None;
        let mut told = Told::default();
        loop {
            let (events, next) = tokio::select! {
                read = run.events_after(after, FOLLOW_WAIT) => read,
                () = state.shutdown.cancelled() => return,
            };
            let mut ended = false;
            for event in &events {
                ended |= event["kind"] == "ended";
                let news = told.hears(event);
                let old = resumed.is_some_and(|seq| event["seq"].as_u64().is_none_or(|s| s <= seq));
                if let (Some(kind), false) = (news, old) {
                    let note = note(kind, &run.id, &run.spec.task, &run.spec.target, event);
                    send(&state, &run.owner, kind, &note, event).await;
                }
            }
            if ended || (events.is_empty() && run.state().ended()) {
                return;
            }
            after = Some(next);
        }
    })
}

/// Sends `note` to each browser of `owner`'s, and to their Teams chat ([`crate::teams::notify`],
/// with `event`, what it tells of), if their preferences choose `kind`.
pub(crate) async fn send(state: &AppState, owner: &str, kind: Kind, note: &Note, event: &Value) {
    let who = owner.to_owned();
    let read = state
        .db
        .run(move |s| Ok((s.preferences(&who)?, s.push_subscriptions(&who)?)))
        .await;
    let (prefs, subs) = match read {
        Ok(read) => read,
        Err(e) => {
            tracing::warn!(
                owner,
                kind = kind.as_str(),
                "notify: reading the store: {e:#}"
            );
            return;
        }
    };
    if !prefs.preferences.notify.iter().any(|k| k == kind.as_str()) {
        return;
    }
    crate::chat::notify(state, owner, kind, note, event).await;
    if subs.is_empty() {
        // No browser to push to, so their email, if [smtp] is set up.
        crate::mail::notify(state, owner, kind, note).await;
        return;
    }
    let Some(egress) = state.runs.egress.clone() else {
        tracing::warn!(owner, "notify: this edge has no egress to send through");
        return;
    };
    let payload = serde_json::to_vec(note).unwrap_or_default();
    let user_agent = format!("salsa/{}", state.config.server_version);
    let public = state.public_url();
    let contact = public.starts_with("https://").then_some(public);
    for sub in subs {
        let endpoint = match Endpoint::parse(&sub.endpoint, &state.config.targets.push_services) {
            Ok(endpoint) => endpoint,
            Err(why) => {
                tracing::warn!(owner, subscription = %sub.id, "notify: the endpoint {why}");
                continue;
            }
        };
        let origin = endpoint.origin.clone();
        let sent = message(state, &sub, endpoint, &payload, contact, &note.tag).await;
        let sent = match sent {
            Ok(message) => push::send(egress.as_ref(), message, &user_agent).await,
            Err(e) => Err(e),
        };
        match sent {
            Ok(Sent::Accepted(status)) => {
                tracing::info!(owner, kind = kind.as_str(), subscription = %sub.id, %origin, status, "notification sent")
            }
            Ok(Sent::Gone(status)) => {
                tracing::info!(owner, subscription = %sub.id, %origin, status, "notify: the browser's subscription is gone; forgotten");
                let (id, endpoint) = (sub.id.clone(), sub.endpoint.clone());
                if let Err(e) = state
                    .db
                    .run(move |s| s.forget_push_subscription(&id, &endpoint))
                    .await
                {
                    tracing::warn!(subscription = %sub.id, "notify: forgetting it: {e:#}");
                }
            }
            Ok(Sent::Refused(status)) => {
                tracing::warn!(owner, kind = kind.as_str(), subscription = %sub.id, %origin, status, "notification refused by the push service")
            }
            Err(e) => {
                tracing::warn!(owner, kind = kind.as_str(), subscription = %sub.id, %origin, "notification not sent: {e}")
            }
        }
    }
}

/// The message for one browser: the payload encrypted for it, and a VAPID token the keys process
/// signs.
async fn message(
    state: &AppState,
    sub: &salsa_control::push::Subscription,
    endpoint: Endpoint,
    payload: &[u8],
    contact: Option<&str>,
    topic: &str,
) -> Result<push::Message, String> {
    let body = push::encrypt(&sub.p256dh, &sub.auth, payload)?;
    let exp = salsa_control::store::now() + 12 * 3600;
    let input = push::token_input(&endpoint.origin, exp, contact);
    let (public, signature) = state.keys.sign_push(input.clone().into_bytes()).await?;
    let token = format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature));
    Ok(push::Message {
        endpoint,
        body,
        authorization: format!("vapid t={token}, k={}", URL_SAFE_NO_PAD.encode(public)),
        // A run's id is 27 base64url characters: within a Topic's 32.
        topic: Some(topic.to_owned()).filter(|t| t.len() <= 32),
    })
}

/// The push key's public key, base64url: what a browser subscribes with (its
/// `applicationServerKey`). The keys process makes the key at its first use, so this signs a token
/// of its own to learn it.
pub(crate) async fn public_key(state: &AppState) -> Result<String, String> {
    let input = push::token_input("https://salsa.invalid", 0, None);
    let (public, _) = state.keys.sign_push(input.into_bytes()).await?;
    Ok(URL_SAFE_NO_PAD.encode(public))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::net::SocketAddr;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU16, Ordering};

    use salsa_control::preferences::Preferences;
    use salsa_control::push::{Subscription, id_of};
    use salsa_ipc::keys::Precondition;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::mpsc;

    use super::*;
    use crate::oauth::cimd::{Dialing, Egress};

    /// A push service on loopback: it answers each request with `status`, and keeps what it was
    /// sent, the head and the body as text.
    async fn push_service(status: Arc<AtomicU16>) -> (SocketAddr, mpsc::UnboundedReceiver<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (got, requests) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut buf = [0u8; 8192];
                // The head, then as many bytes of body as its Content-Length says.
                let whole = |r: &[u8]| {
                    let text = String::from_utf8_lossy(r).to_ascii_lowercase();
                    text.split_once("\r\n\r\n").is_some_and(|(head, _)| {
                        let length = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .and_then(|n| n.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        r.len() >= head.len() + 4 + length
                    })
                };
                while !whole(&request) {
                    match tcp.read(&mut buf).await {
                        Ok(n) if n > 0 => request.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                let _ = got.send(String::from_utf8_lossy(&request).into_owned());
                let answer = format!(
                    "HTTP/1.1 {} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                    status.load(Ordering::SeqCst)
                );
                let _ = tcp.write_all(answer.as_bytes()).await;
            }
        });
        (addr, requests)
    }

    /// An egress that dials every push endpoint at `at`, and keeps what it was asked for.
    pub(crate) struct ToPush {
        at: SocketAddr,
        asked: Mutex<Vec<(String, u16)>>,
    }

    impl Egress for ToPush {
        fn dial<'a>(&'a self, _host: &'a str, _port: u16) -> Dialing<'a> {
            Box::pin(async { Err(crate::oauth::cimd::refused_for_tests("not here")) })
        }

        fn push<'a>(&'a self, host: &'a str, port: u16) -> Dialing<'a> {
            self.asked.lock().unwrap().push((host.to_owned(), port));
            let at = self.at;
            Box::pin(async move {
                tokio::net::TcpStream::connect(at)
                    .await
                    .map_err(|e| crate::oauth::cimd::refused_for_tests(&e.to_string()))
            })
        }
    }

    /// Gives `state` a push service on loopback that its config lists, an egress that dials it,
    /// and a browser of the dev principal's subscribed there: the egress, and what the service is
    /// sent. It answers each request with `status`.
    pub(crate) async fn subscribed(
        state: &mut crate::AppState,
        status: Arc<AtomicU16>,
    ) -> (Arc<ToPush>, mpsc::UnboundedReceiver<String>) {
        let (addr, got) = push_service(status).await;
        let egress = Arc::new(ToPush {
            at: addr,
            asked: Mutex::default(),
        });
        state.runs = Arc::new(crate::runs::Runs::new(
            Some(egress.clone()),
            crate::runs::Spawner::InProcess,
        ));
        // The push service is one the config lists: `http:` on loopback.
        let mut config = (*state.config).clone();
        config.targets.push_services = vec![crate::config::PushService {
            tls: false,
            host: "127.0.0.1".into(),
            port: addr.port(),
        }];
        state.config = Arc::new(config);
        let browser = ring::agreement::EphemeralPrivateKey::generate(
            &ring::agreement::ECDH_P256,
            &ring::rand::SystemRandom::new(),
        )
        .unwrap();
        let endpoint = format!("http://127.0.0.1:{}/wpush/its-capability", addr.port());
        let sub = Subscription {
            id: id_of(&endpoint),
            principal: "dev".into(),
            endpoint,
            p256dh: browser.compute_public_key().unwrap().as_ref().to_vec(),
            auth: vec![7; 16],
            user_agent: "a test".into(),
            created_at: 1,
        };
        state
            .db
            .run(move |s| s.put_push_subscription(&sub))
            .await
            .unwrap();
        (egress, got)
    }

    /// A person's news goes to their own browsers, for the kinds they chose, through the egress,
    /// encrypted and with a VAPID token; a browser its push service says is gone is forgotten.
    #[tokio::test]
    async fn a_person_s_browsers_get_the_kinds_they_chose_and_a_gone_one_is_forgotten() {
        let status = Arc::new(AtomicU16::new(201));
        let dir = tempfile::tempdir().unwrap();
        let mut state = crate::lease::tests::dev_state(dir.path()).await;
        let (egress, mut got) = subscribed(&mut state, status.clone()).await;
        let addr = egress.at;
        let held = json!({"kind": "confirmation", "detail": {"approval": "ap-1"}});
        let note = note(Kind::Confirm, "ru-1", "Deploy the change", "prod", &held);

        // Sent: to the subscription's endpoint, with what a push service needs, and none of the
        // note in the clear.
        send(&state, "dev", Kind::Confirm, &note, &held).await;
        let request = got.try_recv().expect("the push service got the message");
        assert!(
            request.starts_with("POST /wpush/its-capability HTTP/1.1\r\n"),
            "{request}"
        );
        let head = request
            .split("\r\n\r\n")
            .next()
            .unwrap()
            .to_ascii_lowercase();
        for header in [
            "content-encoding: aes128gcm",
            "ttl: 43200",
            "urgency: high",
            "topic: ru-1",
            "authorization: vapid t=eyj0exaioijkv1qilcjhbgcioijfuzi1nij9.",
        ] {
            assert!(head.contains(header), "{header}: {head}");
        }
        assert!(!request.contains("Deploy") && !request.contains("ap-1"));
        assert_eq!(
            *egress.asked.lock().unwrap(),
            [("127.0.0.1".to_owned(), addr.port())]
        );

        // Another person's news isn't for this browser.
        send(&state, "u-someone-else", Kind::Confirm, &note, &held).await;
        assert!(got.try_recv().is_err());

        // Nor a kind its person turned off; the kinds left on still are.
        let chosen = Preferences {
            notify: vec!["confirm".into()],
            ..Preferences::default()
        };
        state
            .db
            .run(move |s| {
                s.put_preferences_if("dev", &chosen, &Precondition::Exists, 2)
                    .map(|_| ())
                    .map_err(|_| anyhow::anyhow!("the preferences weren't written"))
            })
            .await
            .unwrap();
        send(&state, "dev", Kind::Ended, &note, &held).await;
        assert!(got.try_recv().is_err());
        send(&state, "dev", Kind::Confirm, &note, &held).await;
        assert!(got.try_recv().is_ok());

        // 410: the browser's subscription is gone, and forgotten.
        status.store(410, Ordering::SeqCst);
        send(&state, "dev", Kind::Confirm, &note, &held).await;
        assert!(got.try_recv().is_ok());
        let left = state.db.run(|s| s.push_subscriptions("dev")).await;
        assert!(left.unwrap().is_empty());
        send(&state, "dev", Kind::Confirm, &note, &held).await;
        assert!(got.try_recv().is_err());
    }

    fn ev(kind: &str, text: &str, detail: Value) -> Value {
        json!({"kind": kind, "text": text, "detail": detail})
    }

    /// What a run's events notify of, one after another.
    fn news(told: &mut Told, events: &[Value]) -> Vec<Option<Kind>> {
        events.iter().map(|e| told.hears(e)).collect()
    }

    #[test]
    fn what_each_event_notifies_of() {
        let mut told = Told::default();
        assert_eq!(
            told.hears(&ev("confirmation", "run x", json!({"approval": "ap-1"}))),
            Some(Kind::Confirm)
        );
        assert_eq!(told.hears(&ev("asking", "", json!({}))), Some(Kind::Reply));
        for (state, kind) in [
            ("done", Kind::Ended),
            ("stopped", Kind::Ended),
            ("failed", Kind::Failed),
            ("budget", Kind::Failed),
            ("killed", Kind::Failed),
        ] {
            assert_eq!(
                told.hears(&ev("ended", "", json!({"state": state}))),
                Some(kind)
            );
        }
        for kind in [
            "started", "model", "action", "result", "session", "sleeping", "usage", "decided",
            "message", "resumed", "woke", "retrying",
        ] {
            assert_eq!(told.hears(&ev(kind, "", json!({}))), None, "{kind}");
        }
        // A request notifies once, until it changes or goes and comes again.
        let request = json!({"state": "paused", "request": {"kind": "sign_in", "reason": "r"}});
        let none = ev("lease", "", json!({"state": "agent", "request": null}));
        let mut told = Told::default();
        assert_eq!(
            news(
                &mut told,
                &[
                    ev("lease", "", request.clone()),
                    ev("lease", "", request.clone()),
                    none,
                    ev("lease", "", request),
                ]
            ),
            [Some(Kind::Request), None, None, Some(Kind::Request)]
        );
        // Each question notifies, and each held action: the same one again too, once the first
        // was answered.
        let mut told = Told::default();
        let held = ev("confirmation", "run x", json!({"approval": "ap-1"}));
        assert_eq!(
            news(
                &mut told,
                &[
                    ev("asking", "", json!({})),
                    ev("message", "blue", json!({})),
                    ev("asking", "", json!({})),
                    held.clone(),
                    ev("decided", "declined", json!({})),
                    held.clone(),
                    held,
                ]
            ),
            [
                Some(Kind::Reply),
                None,
                Some(Kind::Reply),
                Some(Kind::Confirm),
                None,
                Some(Kind::Confirm),
                Some(Kind::Confirm),
            ]
        );
    }

    /// A run a restart resumed says what it waited for again (its
    /// runner goes on from the model's last answer), and that isn't news: not the reply it still
    /// waits for, the same action held again, or a request of the same kind. What comes after
    /// the person answered, or differs, is.
    #[test]
    fn what_a_resumed_run_says_again_isn_t_news() {
        let asking = || ev("asking", "", json!({}));
        let resumed = || ev("resumed", "", json!({}));
        let message = || ev("message", "blue", json!({}));
        let held = |text: &str, id: &str| ev("confirmation", text, json!({"approval": id}));
        let asks = |kind: &str, reason: &str| {
            ev(
                "lease",
                "",
                json!({"state": "paused", "request": {"kind": kind, "reason": reason}}),
            )
        };
        let session = || ev("session", "", json!({"handle": "sh-1"}));

        // The reply: as it was seen, a restart after another.
        let mut told = Told::default();
        assert_eq!(
            news(
                &mut told,
                &[
                    asking(),
                    resumed(),
                    session(),
                    asking(),
                    resumed(),
                    resumed(),
                    asking(),
                    // The person replies, and the agent asks something else: news.
                    message(),
                    asking(),
                ]
            ),
            [
                Some(Kind::Reply),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(Kind::Reply)
            ]
        );
        // A reply written before the resumed runner asked again: its next question is news.
        let mut told = Told::default();
        assert_eq!(
            news(&mut told, &[asking(), resumed(), message(), asking()]),
            [Some(Kind::Reply), None, None, Some(Kind::Reply)]
        );

        // A held action, held again under a new approval: once, not after it is decided, and
        // not when another action is held in its place.
        let mut told = Told::default();
        assert_eq!(
            news(
                &mut told,
                &[
                    held("run rm x on prod", "ap-1"),
                    resumed(),
                    resumed(),
                    session(),
                    held("run rm x on prod", "ap-2"),
                    ev("decided", "declined", json!({})),
                    held("run rm x on prod", "ap-3"),
                ]
            ),
            [
                Some(Kind::Confirm),
                None,
                None,
                None,
                None,
                None,
                Some(Kind::Confirm)
            ]
        );
        let mut told = Told::default();
        assert_eq!(
            news(
                &mut told,
                &[
                    held("run rm x on prod", "ap-1"),
                    resumed(),
                    held("run rm y on prod", "ap-2"),
                    held("run rm x on prod", "ap-3"),
                ]
            ),
            [
                Some(Kind::Confirm),
                None,
                Some(Kind::Confirm),
                Some(Kind::Confirm)
            ]
        );
        // One decided before the restart doesn't stand: the next is news.
        let mut told = Told::default();
        assert_eq!(
            news(
                &mut told,
                &[
                    held("run rm x on prod", "ap-1"),
                    ev("decided", "confirmed", json!({})),
                    resumed(),
                    held("run rm x on prod", "ap-2"),
                ]
            ),
            [Some(Kind::Confirm), None, None, Some(Kind::Confirm)]
        );

        // A request for a person, asked again in the model's words of then: once, by its kind.
        let mut told = Told::default();
        assert_eq!(
            news(
                &mut told,
                &[
                    asks("login", "Sign in, please"),
                    resumed(),
                    session(),
                    asks("login", "Please sign in to the mail"),
                    ev("lease", "", json!({"state": "agent", "request": null})),
                    asks("login", "Please sign in to the mail"),
                ]
            ),
            [
                Some(Kind::Request),
                None,
                None,
                None,
                None,
                Some(Kind::Request)
            ]
        );
        let mut told = Told::default();
        assert_eq!(
            news(
                &mut told,
                &[
                    asks("login", "Sign in, please"),
                    resumed(),
                    asks("captcha", "Sign in, please"),
                ]
            ),
            [Some(Kind::Request), None, Some(Kind::Request)]
        );
        // The same request word for word, after a restart with none open: news.
        let mut told = Told::default();
        assert_eq!(
            news(
                &mut told,
                &[
                    asks("login", "Sign in, please"),
                    ev("lease", "", json!({"state": "agent", "request": null})),
                    resumed(),
                    asks("login", "Sign in, please"),
                ]
            ),
            [Some(Kind::Request), None, None, Some(Kind::Request)]
        );

        // Nothing stood: a restart changes nothing of what is news.
        let mut told = Told::default();
        assert_eq!(
            news(
                &mut told,
                &[
                    resumed(),
                    asking(),
                    held("run x", "ap-1"),
                    asks("login", "r")
                ]
            ),
            [
                None,
                Some(Kind::Reply),
                Some(Kind::Confirm),
                Some(Kind::Request)
            ]
        );
    }

    /// What a resumed run says again (and isn't news) waits since
    /// the event that began the wait before the restart; what is news waits since itself.
    #[test]
    fn a_wait_said_again_after_a_restart_counts_from_before_it() {
        // An event at minute `m` of the day.
        let at = |m: u32, kind: &str, text: &str, detail: Value| {
            let mut e = ev(kind, text, detail);
            e["at"] = json!(format!("2026-11-30T00:{m:02}:00.000Z"));
            e
        };
        let t = |m: u32| json!(format!("2026-11-30T00:{m:02}:00.000Z"));
        let asks =
            |kind: &str| json!({"state": "paused", "request": {"kind": kind, "reason": kind}});

        // The reply: asked at 11, again after two restarts; answered, and asked anew at 40.
        let mut told = Told::default();
        for e in [
            at(1, "model", "Hello.", json!({})),
            at(11, "asking", "", json!({})),
            at(20, "resumed", "", json!({})),
            at(21, "session", "", json!({"handle": "sh-2"})),
            at(21, "asking", "", json!({})),
            at(30, "resumed", "", json!({})),
            at(31, "asking", "", json!({})),
        ] {
            told.hears(&e);
        }
        assert_eq!(told.reply_since(), Some(&t(11)));
        told.hears(&at(35, "message", "blue", json!({})));
        assert_eq!(told.reply_since(), None);
        told.hears(&at(40, "asking", "", json!({})));
        assert_eq!(told.reply_since(), Some(&t(40)));

        // A held action held again under a new approval: since the first hold; another action
        // held in its place, or the same one once decided, since its own.
        let held =
            |m: u32, text: &str, id: &str| at(m, "confirmation", text, json!({"approval": id}));
        let mut told = Told::default();
        told.hears(&held(11, "run rm x on prod", "ap-1"));
        told.hears(&at(20, "resumed", "", json!({})));
        assert_eq!(told.held_since(), None);
        told.hears(&held(21, "run rm x on prod", "ap-2"));
        assert_eq!(told.held_since(), Some(&t(11)));
        told.hears(&at(22, "decided", "declined", json!({})));
        assert_eq!(told.held_since(), None);
        told.hears(&held(23, "run rm x on prod", "ap-3"));
        assert_eq!(told.held_since(), Some(&t(23)));
        told.hears(&at(30, "resumed", "", json!({})));
        told.hears(&held(31, "run rm y on prod", "ap-4"));
        assert_eq!(told.held_since(), Some(&t(31)));

        // A request asked again by its kind after a restart, in other words: since the first;
        // the same request said again (the lease changed otherwise), since the first too; one
        // that went and came again, since its own.
        let mut told = Told::default();
        told.hears(&at(11, "lease", "", asks("login")));
        told.hears(&at(12, "lease", "", asks("login")));
        assert_eq!(told.asked_since(), Some(&t(11)));
        told.hears(&at(20, "resumed", "", json!({})));
        assert_eq!(told.asked_since(), None);
        let mut again = asks("login");
        again["request"]["reason"] = json!("Please sign in");
        told.hears(&at(21, "lease", "", again));
        assert_eq!(told.asked_since(), Some(&t(11)));
        told.hears(&at(
            22,
            "lease",
            "",
            json!({"state": "agent", "request": null}),
        ));
        assert_eq!(told.asked_since(), None);
        told.hears(&at(23, "lease", "", asks("login")));
        assert_eq!(told.asked_since(), Some(&t(23)));
        told.hears(&at(30, "resumed", "", json!({})));
        told.hears(&at(31, "lease", "", asks("captcha")));
        assert_eq!(told.asked_since(), Some(&t(31)));
    }

    #[test]
    fn a_note_says_the_run_s_name_what_it_needs_and_where() {
        let held = json!({"kind": "confirmation", "text": "Run rm -rf /secret on prod", "detail": {"approval": "ap-0123"}});
        let n = note(
            Kind::Confirm,
            "ru-1",
            "Deploy the change\nwith the token sk-123",
            "prod-vnc",
            &held,
        );
        assert_eq!(n.title, "A confirmation waits for you");
        assert_eq!(
            n.body,
            "Deploy the change, on prod-vnc: confirm or deny the agent's action."
        );
        assert_eq!(
            (n.url.as_str(), n.tag.as_str(), n.kind),
            ("/app/confirmations/ap-0123", "ru-1", "confirm")
        );
        let text = serde_json::to_string(&n).unwrap();
        assert!(
            !text.contains("secret") && !text.contains("sk-123"),
            "{text}"
        );
        // Approver role: one held for an approver says another person decides it.
        let for_approver = json!({"kind": "confirmation", "text": "Run x", "detail": {"approval": "ap-0123", "hold": "approver"}});
        let n = note(Kind::Confirm, "ru-1", "Deploy", "prod", &for_approver);
        assert_eq!(
            (n.title.as_str(), n.body.as_str(), n.url.as_str()),
            (
                "An approver confirms your agent's action",
                "Deploy, on prod: the agent waits for an approver other than you.",
                "/app/confirmations/ap-0123"
            )
        );
        let asked = json!({"kind": "lease", "detail": {"request": {"kind": "sign_in", "reason": "type the password hunter2"}}});
        let n = note(Kind::Request, "ru-2", "x", "dev ssh", &asked);
        assert_eq!(n.url, "/app/targets/dev%20ssh?focus=agent&run=ru-2");
        assert!(!serde_json::to_string(&n).unwrap().contains("hunter2"));
        let long = "a".repeat(200);
        let n = note(
            Kind::Failed,
            "ru-3",
            &long,
            "t",
            &json!({"detail": {"state": "budget"}}),
        );
        assert_eq!(
            n.body,
            format!("{}…, on t: it reached its token budget.", "a".repeat(80))
        );
        let n = note(
            Kind::Ended,
            "ru-4",
            "  \n Tidy up",
            "t",
            &json!({"detail": {"state": "stopped"}}),
        );
        assert_eq!(n.body, "Tidy up, on t: it was stopped.");
        // A provider's refusal says what it answered,
        // and whose it is to mend; a reason Salsa doesn't know (the model's words) isn't said.
        let refused = json!({"text": "the provider answered 400: You have reached your specified API usage limits.", "detail": {"state": "failed", "why": "provider", "provider": "claude"}});
        let n = note(Kind::Failed, "ru-5", "Print it", "box", &refused);
        assert_eq!(
            n.body,
            "Print it, on box: it failed: the provider answered 400: You have reached your \
             specified API usage limits. Its LLM provider claude is an admin's to mend, under \
             Agents, LLM providers."
        );
        let long = json!({"text": format!("{}\nmore", "b".repeat(300)), "detail": {"state": "failed", "why": "turns"}});
        let n = note(Kind::Failed, "ru-6", "x", "t", &long);
        assert_eq!(n.body, format!("x, on t: it failed: {}….", "b".repeat(200)));
        let declined =
            json!({"text": "The model declined: hunter2", "detail": {"state": "failed"}});
        let n = note(Kind::Failed, "ru-7", "x", "t", &declined);
        assert_eq!(n.body, "x, on t: it failed.");
        // A target's refusal and the model giving up
        // say whose they are, and never their words.
        let target = json!({"text": "Salsa couldn't open box: auth_failed: hunter2", "detail": {"state": "failed", "why": "target"}});
        let n = note(Kind::Failed, "ru-8", "x", "box", &target);
        assert_eq!(
            n.body,
            "x, on box: it failed: a target wouldn't open a session for it."
        );
        let model = json!({"text": "The model declined to go on with the task: hunter2", "detail": {"state": "failed", "why": "model"}});
        let n = note(Kind::Failed, "ru-9", "x", "t", &model);
        assert_eq!(n.body, "x, on t: it failed: the model gave up on the task.");
    }
}
