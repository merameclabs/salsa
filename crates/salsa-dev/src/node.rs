//! `salsa-dev node hello`: a node's hello made by hand from its state
//! directory's `keys/node.key`, sent to another node's `POST /cluster/hello`, as the relay's
//! nodes will send theirs. Each part can be made wrong, to see the refusal: the name it claims
//! (`--from`), the key (`--random-key`), its age (`--age-s`) and its nonce (`--nonce`).
//!
//! It prints one JSON line: `{"status", "answer", "answer_checked"}`. `answer` is the node's
//! JSON (its hello back, or `{"error", "reason"}`); `answer_checked` says whether that hello back
//! is from the node it was sent to, for this node, with this nonce, and signed by its key in the
//! store (null when it refused).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use salsa_ipc::keys::{HELLO_NONCE_BYTES, NodeHello};
use serde_json::{Value, json};

/// What `salsa-dev node hello` sends, and where.
#[derive(clap::Args, Debug)]
pub struct HelloArgs {
    /// The state directory of the node it speaks as: its `keys/node.key` signs, its `node` file
    /// names it, and its store holds the other nodes' keys.
    #[arg(long, value_name = "DIR")]
    pub state_dir: PathBuf,
    /// The node it is for, by name.
    #[arg(long, value_name = "NAME")]
    pub to: String,
    /// That node's URL, `https://HOST:PORT`.
    #[arg(long, value_name = "URL")]
    pub url: String,
    /// The name it claims; the state directory's own by default.
    #[arg(long, value_name = "NAME")]
    pub from: Option<String>,
    /// Sign with a key of no node's, made now, instead of the state directory's.
    #[arg(long)]
    pub random_key: bool,
    /// Date it this many seconds before now (negative: after).
    #[arg(
        long,
        value_name = "S",
        default_value_t = 0,
        allow_hyphen_values = true
    )]
    pub age_s: i64,
    /// Its nonce (32 lowercase hex digits); a random one by default.
    #[arg(long, value_name = "HEX")]
    pub nonce: Option<String>,
    /// Accept the node's self-signed certificate.
    #[arg(long, short = 'k')]
    pub insecure: bool,
}

/// The node's name in its state directory's `node` file.
fn node_name(state_dir: &Path) -> Result<String> {
    let path = state_dir.join("node");
    let text = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let file: Value = serde_json::from_slice(&text)
        .with_context(|| format!("reading {}: not the node's name", path.display()))?;
    file["name"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("{}: no name", path.display()))
}

/// Sends the hello, and prints what the node answered.
pub async fn hello(args: &HelloArgs) -> Result<String> {
    let from = match &args.from {
        Some(from) => from.clone(),
        None => node_name(&args.state_dir)?,
    };
    let nonce = match &args.nonce {
        Some(nonce) => nonce.clone(),
        None => {
            let mut bytes = [0u8; HELLO_NONCE_BYTES];
            getrandom::fill(&mut bytes).map_err(|e| anyhow!("getrandom: {e}"))?;
            salsa_ipc::hex(&bytes)
        }
    };
    let now = salsa_control::store::now_ms() as i64;
    let hello = NodeHello {
        from,
        to: args.to.clone(),
        at_ms: now - args.age_s * 1000,
        nonce,
        binding: None,
    };
    let signature = if args.random_key {
        let mut seed = zeroize::Zeroizing::new([0u8; 32]);
        getrandom::fill(seed.as_mut()).map_err(|e| anyhow!("getrandom: {e}"))?;
        ring::signature::Ed25519KeyPair::from_seed_unchecked(seed.as_ref())
            .map_err(|_| anyhow!("an Ed25519 key"))?
            .sign(&hello.message())
            .as_ref()
            .to_vec()
    } else {
        salsa_keys::node::sign_hello_with_file(&args.state_dir, &hello).map_err(|e| anyhow!(e))?
    };
    let body = json!({
        "from": hello.from,
        "to": hello.to,
        "at_ms": hello.at_ms,
        "nonce": hello.nonce,
        "signature": URL_SAFE_NO_PAD.encode(signature),
    });
    let base = salsa_devkit::ticket::https_base(&args.url)?;
    let answer = salsa_devkit::ticket::post(&base, "/cluster/hello", &body, &[], args.insecure)
        .await
        .with_context(|| format!("POST {base}/cluster/hello"))?;
    let checked = if answer.status == 200 {
        Some(check_answer(&args.state_dir, &hello, &answer.body)?)
    } else {
        None
    };
    Ok(
        json!({"status": answer.status, "answer": answer.body, "answer_checked": checked})
            .to_string(),
    )
}

/// Whether `answer` is the hello back from `sent.to` to `sent.from`, with its nonce, signed by
/// `sent.to`'s key in the store. Why not, when it isn't.
fn check_answer(state_dir: &Path, sent: &NodeHello, answer: &Value) -> Result<Value> {
    let field = |name: &str| {
        answer[name]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("the answer has no {name}: {answer}"))
    };
    let back = NodeHello {
        from: field("from")?,
        to: field("to")?,
        at_ms: answer["at_ms"]
            .as_i64()
            .ok_or_else(|| anyhow!("the answer has no at_ms: {answer}"))?,
        nonce: field("nonce")?,
        binding: None,
    };
    if back.from != sent.to || back.to != sent.from || back.nonce != sent.nonce {
        bail!("the answer isn't the hello back to this one: {answer}");
    }
    let signature = URL_SAFE_NO_PAD
        .decode(field("signature")?)
        .context("the answer's signature")?;
    let store = salsa_control::Store::open(state_dir)?;
    let now = salsa_control::store::now_ms() as i64;
    Ok(
        match store.check_hello(&back, &signature, &sent.from, now)? {
            Ok(()) => json!(true),
            Err(refused) => json!({"code": refused.code, "reason": refused.reason}),
        },
    )
}
