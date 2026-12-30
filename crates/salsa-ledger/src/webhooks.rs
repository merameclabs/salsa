//! Webhooks: `[[webhook]]`, a service principal's own program told, at an address the config names,
//! when one of its runs needs a person and when one ended, so that it need not ask. With `server`,
//! it is told what an admin should know of the server too: `server.disk`, a disk that nears its
//! end.
//!
//! - **The queue is the events stream** ([`crate::events`]), in the store: a webhook is sent its
//!   principal's `run.needs_person`, and `run.state` with a state a run ends in, each a second
//!   after it happened at most. The stream keeps a principal's newest
//!   [`salsa_control::embed_events::KEEP`], and a message is given up once its event is
//!   [`GIVE_UP`] old. A receiver away for longer than either is told so by `events.missed`, before
//!   the messages after the gap: the cursor stays before what was lost until it takes that one, so
//!   a restart changes nothing. A webhook's first start begins with what happens from then on.
//! - **Its principal removed,** a webhook sends nothing, not even what waited. The config names the
//!   principal, so one added again under that name is told of its own runs, and never of the
//!   last one's.
//! - **A message** is a POST of `{"type", "timestamp", "data"}`: `data` has the event's ids, state
//!   and need, and `url`, where the rest is read (the run's events over the API, or the
//!   confirmation's page for an approver). Never the task, the agent's words, a command or a
//!   picture: the receiver reads those as the principal, if it needs them.
//! - **Signed** as Standard Webhooks has it: `webhook-id` (`ev-SEQ`, the same at every attempt, so
//!   a receiver knows a repeat), `webhook-timestamp` (the attempt's) and `webhook-signature`,
//!   `v1,` and the base64 of the HMAC-SHA256 of `ID.TIMESTAMP.BODY` under the secret.
//! - **Delivery** is in order, at least once: a 2xx within [`TIMEOUT`] is the receipt. Anything else
//!   is tried again after 1 s, 2, 4, … up to [`RETRY_MAX`], logged once as `webhook failing` and
//!   once as `webhook resumed`.
//! - **One node sends** a webhook's: whichever holds its lease in the store, as the SIEM's export
//!   ([`crate::siem`]). The cursor is the store's too, so a restart, or another node, goes on
//!   after the last receipt.
//! - **Where it may go:** the operator alone names an address, as `[siem]`'s and `[dlp]`'s, and it
//!   is dialed as they are: https, or http to this machine's loopback.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Result, anyhow};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::hmac;
use salsa_control::embed_events::KEEP;
use salsa_control::oidc::http::HyperClient;
use salsa_control::runs::GOING;
use salsa_control::store::{now, parse_rfc3339, rfc3339};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::db::Db;

/// How often a webhook looks for new events when it has sent every one.
const POLL: Duration = Duration::from_secs(1);
/// How long one attempt may take, connecting included.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// The first wait before a message is tried again, and the longest.
const RETRY_MIN: Duration = Duration::from_secs(1);
pub const RETRY_MAX: Duration = Duration::from_secs(30);
/// How old an event may be before it is given up, in seconds: a day.
pub const GIVE_UP: i64 = 24 * 3600;

/// One `[[webhook]]`.
pub struct Webhook {
    config: salsa_config::config::Webhook,
    client: HyperClient,
    /// Its lease's and its cursor's name: of the principal and the address, so that another
    /// address begins anew.
    id: String,
    lease: Duration,
    /// Whether the log has said that no principal has the name, since one last had it.
    unnamed: AtomicBool,
}

/// How a message went.
#[derive(Debug, PartialEq, Eq)]
enum Sent {
    Taken,
    Failed(String),
}

impl Webhook {
    /// Reads `ca_file` (at the edge's start, before its sandbox). `lease` is how long a node that
    /// went silent keeps the sending.
    pub fn open(
        config: &salsa_config::config::Webhook,
        version: &str,
        lease: Duration,
    ) -> Result<Arc<Self>> {
        let roots = match &config.ca_file {
            None => Vec::new(),
            Some(path) => salsa_control::oidc::read_roots(path, "[[webhook]] ca_file")
                .map_err(|e| anyhow!(e))?,
        };
        let client =
            HyperClient::new(&roots, version).map_err(|e| anyhow!("[[webhook]] ca_file: {e:#}"))?;
        let named = format!("{}\0{}", config.principal, config.url);
        let digest = Sha256::digest(named.as_bytes());
        Ok(Arc::new(Self {
            config: config.clone(),
            client,
            id: digest[..8].iter().map(|b| format!("{b:02x}")).collect(),
            lease,
            unnamed: AtomicBool::new(false),
        }))
    }

    /// The address without its query, which may hold a token: what the log says.
    fn address(&self) -> &str {
        &self.config.url[..url::Position::AfterPath]
    }

    /// Sends what happens from now on, or after the store's cursor, until `stop`. `public` is
    /// Salsa's own URL, which the messages' links begin with.
    pub fn start(
        self: &Arc<Self>,
        db: Db,
        public: &str,
        stop: CancellationToken,
    ) -> tokio::task::JoinHandle<()> {
        let (me, public) = (self.clone(), public.trim_end_matches('/').to_owned());
        tokio::spawn(async move { me.run(db, &public, stop).await })
    }

    async fn run(&self, db: Db, public: &str, stop: CancellationToken) {
        let lease_name = format!("webhook:{}", self.id);
        let lease_ms = i64::try_from(self.lease.as_millis()).unwrap_or(i64::MAX);
        let mut held: Option<Instant> = None;
        let mut failing = false;
        let mut backoff = RETRY_MIN;
        let mut wait = Duration::ZERO;
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                () = tokio::time::sleep(wait) => {}
            }
            wait = POLL;
            if held.is_none_or(|at| at.elapsed() >= self.lease / 3) {
                let name = lease_name.clone();
                match db.run(move |s| s.lease_hold(&name, lease_ms)).await {
                    Ok(true) => {
                        if held.replace(Instant::now()).is_none() {
                            tracing::info!(webhook = self.address(), principal = %self.config.principal, "webhook: this node sends");
                        }
                    }
                    Ok(false) => {
                        held = None;
                        continue;
                    }
                    Err(e) => {
                        tracing::warn!(webhook = self.address(), error = %format!("{e:#}"), "webhook: reading its lease failed");
                        continue;
                    }
                }
            }
            let (seq, message) = match self.next(&db, public).await {
                Ok(Some(next)) => next,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(webhook = self.address(), error = %format!("{e:#}"), "webhook: reading the store failed");
                    continue;
                }
            };
            let sent = match &message {
                None => Sent::Taken,
                Some(m) => tokio::select! {
                    () = stop.cancelled() => break,
                    sent = self.send(m) => sent,
                },
            };
            match sent {
                Sent::Taken => {
                    if let Some(message) = &message {
                        if std::mem::take(&mut failing) {
                            tracing::info!(webhook = self.address(), "webhook resumed");
                        }
                        if message.missed {
                            tracing::warn!(
                                webhook = self.address(),
                                event = seq,
                                "webhook: the events up to this one weren't all sent, and the receiver was told so"
                            );
                        }
                    }
                    backoff = RETRY_MIN;
                }
                Sent::Failed(error) => {
                    if !std::mem::replace(&mut failing, true) {
                        tracing::error!(webhook = self.address(), principal = %self.config.principal, %error, "webhook failing");
                    }
                    wait = backoff;
                    backoff = (backoff * 2).min(RETRY_MAX);
                    continue;
                }
            }
            let id = self.id.clone();
            match db.run(move |s| s.webhook_sent(&id, seq)).await {
                Ok(()) => wait = Duration::ZERO,
                Err(e) => {
                    tracing::warn!(webhook = self.address(), error = %format!("{e:#}"), "webhook: saving its cursor failed");
                }
            }
        }
        if held.is_some() {
            // Another node goes on at once.
            let _ = db.run(move |s| s.lease_release(&lease_name)).await;
        }
    }

    /// The next step: up to which `seq` it moves the cursor, and the message to send for it, if
    /// any. `None`: nothing is new.
    async fn next(&self, db: &Db, public: &str) -> Result<Option<(i64, Option<Message>)>> {
        let (id, name) = (self.id.clone(), self.config.principal.clone());
        let read = db
            .run(move |s| {
                let last = s.embed_events_last()?.unwrap_or_default();
                let Some(cursor) = s.webhook_cursor(&id)? else {
                    // Its first start: from here on.
                    s.webhook_sent(&id, last)?;
                    return Ok(None);
                };
                if cursor >= last {
                    return Ok(None);
                }
                let owner = match name.as_str() {
                    "dev" => Some("dev".to_owned()),
                    name => s.principal_named(name)?.map(|p| p.id),
                };
                let Some(owner) = owner else {
                    return Ok(Some(None));
                };
                let (events, dropped) = s.embed_events_since(&owner, cursor)?;
                Ok(Some(Some((owner, last, events, dropped))))
            })
            .await?;
        let Some(read) = read else {
            return Ok(None);
        };
        let Some((owner, last, events, dropped)) = read else {
            // No such principal, now or yet.
            if !self.unnamed.swap(true, Ordering::Relaxed) {
                tracing::warn!(webhook = self.address(), principal = %self.config.principal, "webhook: no service principal has this name, so it sends nothing");
            }
            return Ok(None);
        };
        self.unnamed.store(false, Ordering::Relaxed);
        let sealer = db.sealer();
        let aad = crate::events::aad(&owner);
        // Up to where some are gone: before the oldest kept, or given up as too old.
        let mut gone = dropped.then(|| events.first().map_or(last, |(seq, _)| seq - 1));
        for (seq, body) in &events {
            let event = sealer
                .open_bytes(&aad, body)
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
            let Some(message) =
                event.and_then(|e| Message::of(*seq, &e, public, self.config.server))
            else {
                continue;
            };
            if now() - message.at > GIVE_UP {
                gone = Some(*seq);
                continue;
            }
            if gone.is_none() {
                return Ok(Some((*seq, Some(message))));
            }
            break;
        }
        if let Some(upto) = gone {
            return Ok(Some((upto, Some(Message::missed(upto, public)))));
        }
        // None of them is a webhook's to say.
        Ok(events.last().map(|(seq, _)| (*seq, None)))
    }

    async fn send(&self, message: &Message) -> Sent {
        let at = now().to_string();
        let headers = [
            ("webhook-id", message.id.clone()),
            ("webhook-timestamp", at.clone()),
            (
                "webhook-signature",
                signature(&self.config.key, &message.id, &at, &message.body),
            ),
        ];
        let sent = self
            .client
            .post_signed(&self.config.url, &message.body, &headers, TIMEOUT)
            .await;
        match sent {
            Ok(200..=299) => Sent::Taken,
            Ok(status) => Sent::Failed(format!("HTTP {status}")),
            Err(e) => Sent::Failed(e),
        }
    }
}

/// `webhook-signature`: Standard Webhooks' `v1`.
fn signature(key: &[u8], id: &str, at: &str, body: &[u8]) -> String {
    let mut mac = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
    mac.update(format!("{id}.{at}.").as_bytes());
    mac.update(body);
    format!("v1,{}", STANDARD.encode(mac.sign()))
}

/// One message.
#[derive(Debug, PartialEq, Eq)]
struct Message {
    id: String,
    body: Vec<u8>,
    /// When its event happened, in Unix seconds.
    at: i64,
    /// Whether it is `events.missed`.
    missed: bool,
}

impl Message {
    fn new(seq: i64, kind: &str, at: i64, data: Value) -> Self {
        let body = json!({"type": kind, "timestamp": rfc3339(at), "data": data});
        Self {
            id: format!("ev-{seq}"),
            body: body.to_string().into_bytes(),
            at,
            missed: false,
        }
    }

    /// The message for the event `event`, if a webhook says it: a run that needs a person, or one
    /// that ended; with `server`, the server's disk.
    fn of(seq: i64, event: &Value, public: &str, server: bool) -> Option<Self> {
        let kind = event["type"].as_str()?;
        let at = parse_rfc3339(event["at"].as_str()?)?;
        if kind == "server.disk" {
            let data = json!({"node": event["node"], "free_bytes": event["free_bytes"],
                "total_bytes": event["total_bytes"], "full_in_hours": event["full_in_hours"],
                "url": format!("{public}/app/admin/operations")});
            return server.then(|| Self::new(seq, kind, at, data));
        }
        let run = event["run"].as_str()?;
        let page = format!("{public}/api/v1/runs/{run}/events");
        let data = match kind {
            "run.needs_person" => {
                let (need, approval) = (event["need"].as_str()?, event["approval"].as_str());
                let url = match approval {
                    // The principal can't decide it: this page is its approver's.
                    Some(approval) if need == "approver" => {
                        format!("{public}/app/confirmations/{approval}")
                    }
                    _ => page,
                };
                json!({"run": run, "target": event["target"], "need": need,
                    "approval": approval, "handle": event["handle"], "url": url})
            }
            "run.state" if !GOING.contains(&event["state"].as_str()?) => {
                // An event from before an upgrade doesn't say.
                json!({"run": run, "target": event["target"], "state": event["state"],
                    "unfinished": event["unfinished"] == true, "url": page})
            }
            _ => return None,
        };
        Some(Self::new(seq, kind, at, data))
    }

    /// Some events up to `seq` are gone: more than [`KEEP`] waited for the receiver, or for longer
    /// than [`GIVE_UP`]. Its id isn't the event's: the receiver may have seen that one.
    fn missed(seq: i64, public: &str) -> Self {
        let data = json!({"kept": KEEP, "url": format!("{public}/api/v1/runs")});
        let message = Self::new(seq, "events.missed", now(), data);
        Self {
            id: format!("ev-{seq}-missed"),
            missed: true,
            ..message
        }
    }
}

#[cfg(test)]
#[path = "webhooks_tests.rs"]
mod tests;
