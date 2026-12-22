//! The clipboard's DLP webhook (`design/security.md` §9,
//! `design/input-clipboard-files.md` §3): `[dlp]` decides each clipboard transfer of a desktop
//! session, both ways, once the target's own policy has let it through ([`crate::clipboard`]).
//!
//! - **The request** is a POST of JSON to `[dlp] url`, through the IdP client's transport
//!   (https only, the web PKI's roots and `ca_file`): `{"version": 1, "direction", "session",
//!   "target", "person", "formats": [{"format", "bytes", "sha256", "content" | "content_base64"}]}`,
//!   one member per format that would cross (`text`, `html`, `image`, the image a PNG). With `send =
//!   "digest"` no format's content goes, its SHA-256 and size alone.
//! - **The answer** allows the transfer only when it is 2xx with a JSON object whose `allow` is
//!   `true`. Anything else refuses it, and so does an error, a webhook that is down, or no answer
//!   within `timeout_ms`, connecting included: the webhook fails closed. A refusal is `dlp`.
//! - **The hub** waits for the answer without stopping: what the controller sends after a paste
//!   (its keys, another paste) waits behind it, so that a paste's keystroke never reaches the target
//!   before its text ([`crate::hub`]'s `dlp`). Behind a copy from the target, the keys go on.
//!
//! The request is built and sent in a task of its own; its body is zeroized when it goes.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use base64::Engine as _;
use salsa_control::oidc::http::HyperClient;
use salsa_ipc::{ClipDirection, ClipText, RichClip};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::config::{Dlp, DlpSend};

/// What the webhook decided of one transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decision {
    /// 2xx with `{"allow": true}`.
    Allow,
    /// Its answer refused it: an `allow` that isn't `true`, or a status that isn't 2xx.
    Deny(String),
    /// No answer: an error, a webhook that is down, or the timeout.
    Failed(String),
}

impl Decision {
    pub(crate) fn allows(&self) -> bool {
        *self == Self::Allow
    }
}

/// Who and what a transfer is, for the webhook.
pub(crate) struct About<'a> {
    pub(crate) direction: ClipDirection,
    pub(crate) session: &'a str,
    pub(crate) target: &'a str,
    pub(crate) person: &'a str,
}

/// The webhook, set up from `[dlp]`.
pub(crate) struct Webhook {
    config: Dlp,
    client: HyperClient,
}

impl std::fmt::Debug for Webhook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Webhook")
            // Not its query, which may hold the webhook's token.
            .field("url", &&self.config.url[..url::Position::AfterPath])
            .finish_non_exhaustive()
    }
}

impl Webhook {
    /// Reads `ca_file` (at the edge's start, before its sandbox).
    pub(crate) fn open(config: &Dlp, version: &str) -> Result<Arc<Self>> {
        let roots = match &config.ca_file {
            None => Vec::new(),
            Some(path) => {
                salsa_control::oidc::read_roots(path, "[dlp] ca_file").map_err(|e| anyhow!(e))?
            }
        };
        let client =
            HyperClient::new(&roots, version).map_err(|e| anyhow!("[dlp] ca_file: {e:#}"))?;
        Ok(Arc::new(Self {
            config: config.clone(),
            client,
        }))
    }

    /// How long one decision may take.
    pub(crate) fn timeout(&self) -> Duration {
        Duration::from_millis(self.config.timeout_ms)
    }

    /// The request's body for `clip`, the formats that would cross.
    pub(crate) fn body(&self, about: &About<'_>, clip: &RichClip) -> Zeroizing<Vec<u8>> {
        body(self.config.send, about, clip)
    }

    /// Asks the webhook about the transfer whose request is `body`.
    pub(crate) async fn decide(&self, body: &[u8]) -> Decision {
        let answer = match self
            .client
            .post_json(&self.config.url, body, self.timeout())
            .await
        {
            Ok(answer) => answer,
            Err(e) => return Decision::Failed(e),
        };
        if !(200..300).contains(&answer.status) {
            return Decision::Deny(format!("HTTP {}", answer.status));
        }
        match serde_json::from_slice::<Value>(&answer.body) {
            Ok(v) if v.get("allow") == Some(&Value::Bool(true)) => Decision::Allow,
            Ok(_) => Decision::Deny("its answer's allow isn't true".into()),
            Err(_) => Decision::Deny("its answer isn't JSON".into()),
        }
    }
}

/// [`Webhook::body`].
pub(crate) fn body(send: DlpSend, about: &About<'_>, clip: &RichClip) -> Zeroizing<Vec<u8>> {
    let content = send == DlpSend::Content;
    let text = |format: &str, t: &ClipText| {
        let mut one = json!({
            "format": format,
            "bytes": t.len(),
            "sha256": sha256(t.as_str().as_bytes()),
        });
        if content {
            one["content"] = Value::String(t.as_str().to_owned());
        }
        one
    };
    let mut formats = Vec::new();
    if let Some(t) = &clip.text {
        formats.push(text("text", t));
    }
    if let Some(h) = &clip.html {
        formats.push(text("html", h));
    }
    if let Some(png) = &clip.png {
        let mut one = json!({
            "format": "image",
            "bytes": png.len(),
            "sha256": sha256(png.as_slice()),
        });
        if content {
            one["content_base64"] =
                Value::String(base64::engine::general_purpose::STANDARD.encode(png.as_slice()));
        }
        formats.push(one);
    }
    let mut value = json!({
        "version": 1,
        "direction": about.direction.as_str(),
        "session": about.session,
        "target": about.target,
        "person": about.person,
        "formats": formats,
    });
    let out = Zeroizing::new(serde_json::to_vec(&value).expect("JSON serializes"));
    // The copies the value held of the content: overwritten before they are dropped.
    zeroize_value(&mut value);
    out
}

/// Overwrites every string in `value`.
fn zeroize_value(value: &mut Value) {
    match value {
        Value::String(s) => zeroize::Zeroize::zeroize(s),
        Value::Array(a) => a.iter_mut().for_each(zeroize_value),
        Value::Object(o) => o.values_mut().for_each(zeroize_value),
        _ => {}
    }
}

fn sha256(bytes: &[u8]) -> String {
    salsa_ipc::hex(&Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A webhook's printed form names where it is, never its query (which may hold a token).
    #[test]
    fn a_webhooks_debug_leaves_out_its_query() {
        let hook = Webhook::open(
            &Dlp {
                url: url::Url::parse("https://dlp.example:8443/check?token=s3cret").unwrap(),
                ca_file: None,
                timeout_ms: 2000,
                send: DlpSend::Digest,
            },
            "test",
        )
        .unwrap();
        let printed = format!("{hook:?}");
        assert!(
            printed.contains("https://dlp.example:8443/check"),
            "{printed}"
        );
        assert!(!printed.contains("s3cret"), "{printed}");
    }

    #[test]
    fn the_body_names_each_format_and_holds_its_content_as_asked() {
        let about = About {
            direction: ClipDirection::ToRemote,
            session: "s1",
            target: "desk",
            person: "dev",
        };
        let clip = RichClip {
            text: Some("abc".into()),
            html: Some("<b>abc</b>".into()),
            png: Some(salsa_ipc::ClipBytes::new(vec![1, 2, 3])),
        };
        let v: Value = serde_json::from_slice(&body(DlpSend::Content, &about, &clip)).unwrap();
        assert_eq!(
            v,
            json!({
                "version": 1, "direction": "to_remote", "session": "s1", "target": "desk",
                "person": "dev",
                "formats": [
                    {"format": "text", "bytes": 3, "content": "abc",
                     "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"},
                    {"format": "html", "bytes": 10, "content": "<b>abc</b>",
                     "sha256": sha256(b"<b>abc</b>")},
                    {"format": "image", "bytes": 3, "content_base64": "AQID",
                     "sha256": sha256(&[1, 2, 3])},
                ],
            })
        );
        let v: Value = serde_json::from_slice(&body(DlpSend::Digest, &about, &clip)).unwrap();
        for f in v["formats"].as_array().unwrap() {
            assert!(f.get("content").is_none() && f.get("content_base64").is_none());
            assert!(f["sha256"].as_str().unwrap().len() == 64);
        }
    }
}
