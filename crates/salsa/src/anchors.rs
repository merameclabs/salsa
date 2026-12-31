//! `salsa anchor` and `salsa audit`, and the anchors that `salsa
//! recording` checks recordings against.
//!
//! - **The anchor log** is `STATE/anchors/anchors.jsonl`. Checking it needs the anchor key's public
//!   key, which these commands derive from `STATE/keys/anchor.key` alone; with no log, nothing is
//!   anchored yet, and no key is needed.
//! - **The audit log** is the `audit` table of `STATE/salsa.db`, read through a read-only
//!   connection: every command here works while `salsa serve` runs.
//! - **Every node's anchors**: each node of a cluster anchors what it recorded in
//!   a log of its own, with a key of its own. `salsa anchor verify` given any node's state
//!   directory checks the others' too, read over a link to each (`crate::link`): its log, with its
//!   anchor key's public key, then the audit heads it anchored against the one audit log, and each
//!   recording it names, read from its spool. A node that is away can't be checked, and says so.
//! - **Errors** of a command print `salsa anchor: MESSAGE` (or `salsa audit: …`) and exit 1; what
//!   a check finds wrong prints the same way, one line each, and exits 1. Usage errors exit 2.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use salsa_control::audit::{self, AnchoredHead, Chain};
use salsa_control::store::{self, Store};
use salsa_rec::anchor::{self, Log, LogError, WitnessCopy};
use serde_json::{Value, json};

use crate::admin::StateArgs;

#[derive(clap::Args, Debug)]
pub struct AnchorArgs {
    #[command(subcommand)]
    command: AnchorCommand,
}

#[derive(clap::Subcommand, Debug)]
enum AnchorCommand {
    /// The anchors made so far, and how far behind each witness is: how many anchors it has, its
    /// lag, and its latest error.
    Status {
        /// Print JSON: {"last_seq","last_time_ms","kid","witnesses":[{"name","kind","target",
        /// "delivered","lag_ms","error"}]}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Check everything the anchors hold: the anchor log's chain, signatures and Merkle roots;
    /// every recording a leaf names, against its anchored segments (a recording rewritten, cut
    /// or deleted is named); the audit log's chain and its anchored heads; and, with --witness,
    /// that the witness's copy agrees with the log (a log rolled back or remade is caught).
    Verify {
        /// A witness's copy of the anchors: one anchor per line, as a file witness writes it.
        #[arg(long, value_name = "FILE")]
        witness: Option<PathBuf>,
        /// Print JSON: {"ok","last_seq","recordings","audit_seq","witness","errors"}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
}

#[derive(clap::Args, Debug)]
pub struct AuditArgs {
    #[command(subcommand)]
    command: AuditCommand,
}

#[derive(clap::Subcommand, Debug)]
enum AuditCommand {
    /// The newest audit entries, oldest first: who did what, to what, and when.
    List {
        /// How many of the newest entries; 0 for all.
        #[arg(long, value_name = "N", default_value_t = 100)]
        limit: u64,
        /// Print JSON: {"entries":[{"seq","at","actor","action","subject","detail"}]}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Check the audit log's hash chain, then the heads the anchors hold: an entry edited,
    /// removed, or rewritten after the fact is named.
    Verify {
        /// Print JSON: {"ok","last_seq","anchored_seq","anchor","error"}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Match a content to the clipboard transfers that carried it: the HMAC-SHA256 of FILE's bytes
    /// under this installation's clipboard key, and each clipboard entry with a format of exactly
    /// those bytes (a text, an HTML, a PNG).
    ///
    /// The log holds the HMACs, never the content. Reads STATE/keys/instance.key.
    Clipboard {
        /// The content, as its exact bytes (a text's line ends as they were copied); - for
        /// standard input.
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// Print JSON: {"hmac","entries":[{"seq","at","actor","action","subject","detail"}]}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
}

/// Reads and checks the anchor log in `state`: `Ok(None)` when there is none, `Ok(Some(Err(…)))` when it
/// breaks a rule. Its signatures are checked with the anchor key's public key, so a
/// log with anchors needs `STATE/keys/anchor.key`.
pub(crate) fn load(state: &Path) -> Result<Option<Result<Log, LogError>>> {
    let path = salsa_edge::anchor_log_path(state);
    let data = match std::fs::read(&path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(anyhow::anyhow!("reading {}: {e}", path.display())),
    };
    checked(&data, || {
        salsa_keys::anchor::public_key(state).map_err(anyhow::Error::msg)
    })
}

/// [`load`]'s check of an anchor log's bytes `data`, whose anchor key's public key `public`
/// gives: another node's log too, which that node sent with its key.
pub(crate) fn checked(
    data: &[u8],
    public: impl FnOnce() -> Result<[u8; 32]>,
) -> Result<Option<Result<Log, LogError>>> {
    // Every rule of each anchor before the next's: the first error names the anchor changed.
    let log = match anchor::parse_lines(data) {
        Ok(log) => log,
        Err(e) => return Ok(Some(Err(e))),
    };
    if log.lines.is_empty() {
        return Ok(None);
    }
    let public = public()?;
    Ok(Some(anchor::verify_log(&log, &public).map(|()| log)))
}

/// The audit log's chain, read only: empty when `salsa.db` isn't there.
fn audit_chain(state: &Path) -> Result<Result<Chain, String>> {
    match Store::open_read_only(state)? {
        None => Ok(Ok(Chain::default())),
        Some(store) => store.audit_verify(),
    }
}

/// The audit log's last `seq`, and the entry and anchor it is anchored through.
pub(crate) type Verified = (u64, Option<(u64, u64)>);

/// The audit log of `state` checked, its chain then the heads its anchors hold: its last entry's
/// `seq`, and the entry and anchor it is anchored through; `Err` says what is wrong
/// (`salsa audit verify`, and `salsa store restore`'s check of what it restores).
pub(crate) fn audit_verified(state: &Path) -> Result<Result<Verified, String>> {
    Ok(audit_chain(state)?.and_then(|chain| {
        let anchored = match load(state).map_err(|e| format!("{e:#}"))? {
            None => None,
            Some(Ok(log)) => audit::check_heads(&chain, &heads(&log))?,
            Some(Err(e)) => return Err(e.to_string()),
        };
        Ok((chain.last_seq(), anchored))
    }))
}

/// Each anchor's audit head, oldest first.
fn heads(log: &Log) -> Vec<AnchoredHead> {
    log.lines
        .iter()
        .map(|l| AnchoredHead {
            anchor: l.anchor.seq,
            audit_seq: l.anchor.audit_seq,
            audit_hash: l.anchor.audit_hash,
        })
        .collect()
}

/// What a command prints on stdout and stderr, and whether it succeeded.
struct Done {
    out: String,
    errors: Vec<String>,
    ok: bool,
}

fn finish(what: &str, result: Result<Done>) -> ExitCode {
    match result {
        Ok(done) => {
            for e in &done.errors {
                eprintln!("salsa {what}: {e}");
            }
            if std::io::stdout()
                .lock()
                .write_all(done.out.as_bytes())
                .is_err()
                || !done.ok
            {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("salsa {what}: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// `salsa anchor`.
pub fn anchor(args: AnchorArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    finish("anchor", run_anchor(args, default))
}

fn run_anchor(args: AnchorArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<Done> {
    match args.command {
        AnchorCommand::Status { json, state } => status(&state.resolve(default)?, json),
        AnchorCommand::Verify {
            witness,
            json,
            state,
        } => verify(&state.resolve(default)?, witness.as_deref(), json),
    }
}

fn status(state: &Path, json: bool) -> Result<Done> {
    let path = salsa_edge::anchor_log_path(state);
    let log = match std::fs::read(&path) {
        Ok(data) => {
            anchor::parse_log(&data).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Log::default(),
        Err(e) => return Err(anyhow::anyhow!("reading {}: {e}", path.display())),
    };
    let witnesses_path = salsa_edge::witnesses_path(state);
    let saved: Vec<Value> = match std::fs::read(&witnesses_path) {
        Ok(data) => serde_json::from_slice::<Value>(&data)
            .ok()
            .and_then(|v| v["witnesses"].as_array().cloned())
            .with_context(|| format!("{} isn't the witnesses' state", witnesses_path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(anyhow::anyhow!("reading {}: {e}", witnesses_path.display())),
    };
    let last = log.last();
    let last_seq = last.map_or(0, |a| a.seq);
    let now = store::now_ms();
    let witnesses: Vec<Value> = saved
        .iter()
        .map(|w| {
            let delivered = w["delivered"].as_u64().unwrap_or(0);
            // The lag: now minus the time of the oldest anchor it doesn't have.
            let lag_ms = log
                .lines
                .get(delivered as usize)
                .map_or(0, |l| now.saturating_sub(l.anchor.time_ms));
            json!({
                "name": w["name"],
                "kind": w["kind"],
                "target": w["target"],
                "delivered": delivered,
                "lag_ms": lag_ms,
                "error": w["error"],
            })
        })
        .collect();
    if json {
        let out = json!({
            "last_seq": last.map(|a| a.seq),
            "last_time_ms": last.map(|a| a.time_ms),
            "kid": last.map(|a| a.kid.clone()),
            "witnesses": witnesses,
        });
        return Ok(Done {
            out: format!("{out}\n"),
            errors: Vec::new(),
            ok: true,
        });
    }
    let mut out = match last {
        None => "anchors: none yet\n".to_owned(),
        Some(a) => format!(
            "anchors: {}, the newest at {} (key {})\n",
            a.seq,
            store::rfc3339((a.time_ms / 1000) as i64),
            a.kid
        ),
    };
    if witnesses.is_empty() {
        out.push_str("witnesses: none: anchors stay on this node\n");
    }
    for w in &witnesses {
        let s = |k: &str| w[k].as_str().unwrap_or_default().to_owned();
        let head = format!("witness {} ({} {})", s("name"), s("kind"), s("target"));
        let delivered = w["delivered"].as_u64().unwrap_or(0);
        if delivered >= last_seq {
            out.push_str(&format!("{head}: has every anchor\n"));
        } else {
            let behind = w["lag_ms"].as_u64().unwrap_or(0) / 1000;
            out.push_str(&format!(
                "{head}: has {delivered} of {last_seq}, {behind} s behind"
            ));
            if let Some(error) = w["error"].as_str() {
                out.push_str(&format!(": {error}"));
            }
            out.push('\n');
        }
    }
    Ok(Done {
        out,
        errors: Vec::new(),
        ok: true,
    })
}

fn verify(state: &Path, witness: Option<&Path>, json: bool) -> Result<Done> {
    let mut errors = Vec::new();
    let loaded = load(state)?;
    let (log, verified) = match loaded {
        None => (Log::default(), false),
        Some(Ok(log)) => (log, true),
        Some(Err(e)) => {
            errors.push(e.to_string());
            (Log::default(), false)
        }
    };
    // Every recording a leaf names.
    let mut recordings = 0;
    if verified {
        let (n, spool_errors) = anchor::check_spool(&salsa_edge::spool_dir(state), &log);
        recordings = n;
        errors.extend(spool_errors);
    }
    // The audit log: its own chain, then the heads the anchors hold.
    let chain = audit_chain(state)?;
    // Every other node's anchors, against the same chain.
    let others = other_nodes(state, chain.as_ref().ok())?;
    for other in &others {
        errors.extend(
            other
                .errors
                .iter()
                .map(|e| format!("node {}: {e}", other.node)),
        );
    }
    let audit_seq = match chain {
        Ok(chain) => {
            if verified && let Err(e) = audit::check_heads(&chain, &heads(&log)) {
                errors.push(e);
            }
            chain.last_seq()
        }
        Err(e) => {
            errors.push(e);
            Store::open_read_only(state)?
                .map_or(Ok((0, audit::ZERO)), |s| s.audit_head())?
                .0
        }
    };
    // A witness's copy.
    let mut copy: Option<WitnessCopy> = None;
    if let Some(file) = witness {
        let data = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
        let public = salsa_keys::anchor::public_key(state).map_err(anyhow::Error::msg)?;
        match anchor::compare_witness(&data, &log, &public) {
            Ok(c) => copy = Some(c),
            Err(e) => errors.push(e),
        }
    }
    let last_seq = verified.then(|| log.last().map_or(0, |a| a.seq));
    let ok = errors.is_empty();
    let out = if json {
        let witness = copy.map(|c| json!({"last_seq": c.last_seq, "repeats": c.repeats}));
        let mut out = json!({
            "ok": ok,
            "last_seq": last_seq,
            "recordings": recordings,
            "audit_seq": audit_seq,
            "witness": witness,
            "errors": errors,
        });
        // A cluster's other nodes, when there are any: one node alone prints what it always did.
        if !others.is_empty() {
            out["nodes"] = others
                .iter()
                .map(|o| {
                    json!({"node": o.node, "last_seq": o.last_seq, "recordings": o.recordings,
                           "errors": o.errors})
                })
                .collect();
        }
        format!("{out}\n")
    } else if !ok {
        String::new()
    } else {
        let audit = if audit_seq == 0 {
            "no audit entries".to_owned()
        } else {
            format!("audit entries 1–{audit_seq}")
        };
        let mut out = match last_seq {
            None => "anchors: none yet\n".to_owned(),
            Some(n) => format!("anchors 1–{n}: ok: {recordings} recordings, {audit}\n"),
        };
        for o in &others {
            out.push_str(&match o.last_seq {
                None => format!("node {}: anchors: none yet\n", o.node),
                Some(n) => format!(
                    "node {}: anchors 1–{n}: ok: {} recordings\n",
                    o.node, o.recordings
                ),
            });
        }
        if let (Some(file), Some(c)) = (witness, copy) {
            let n = last_seq.unwrap_or(0);
            out.push_str(&format!(
                "witness {}: anchors 1–{}, the same as the log's",
                file.display(),
                c.last_seq
            ));
            if c.last_seq < n {
                out.push_str(&format!("; {} newer ones aren't there yet", n - c.last_seq));
            }
            out.push('\n');
        }
        out
    };
    Ok(Done {
        out,
        errors: if json { Vec::new() } else { errors },
        ok,
    })
}

/// Another node's anchors, checked from this node's state directory.
struct OtherNode {
    node: String,
    /// Its last anchor's `seq`; `None` when it has none, or they couldn't be read.
    last_seq: Option<u64>,
    recordings: usize,
    errors: Vec<String>,
}

/// Each node of the instance other than the one whose state directory is `state`, its anchors
/// checked: its log (with the public key it gives), the audit heads it anchored against `chain`
/// (when the chain itself verified), and each recording it names, read from its spool. None for
/// a state directory that is no node's, or a store that isn't there.
fn other_nodes(state: &Path, chain: Option<&Chain>) -> Result<Vec<OtherNode>> {
    let Some(me) = salsa_edge::cluster::node_name(state) else {
        return Ok(Vec::new());
    };
    let location = store::store_location(state)?;
    if location.file().is_some_and(|f| !f.exists()) {
        return Ok(Vec::new());
    }
    let store = Store::open_at(&location)?;
    let nodes: Vec<_> = store
        .nodes()?
        .into_iter()
        .filter(|n| n.name != me)
        .collect();
    if nodes.is_empty() {
        return Ok(Vec::new());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut out = Vec::new();
    for node in nodes {
        let mut other = OtherNode {
            node: node.name.clone(),
            last_seq: None,
            recordings: 0,
            errors: Vec::new(),
        };
        if node.gone {
            other
                .errors
                .push("it is away, so its anchors weren't checked (salsa node list)".to_owned());
            out.push(other);
            continue;
        }
        if let Err(e) = check_other(&runtime, state, &store, &node.name, chain, &mut other) {
            other.errors.push(format!("{e:#}"));
        }
        out.push(other);
    }
    Ok(out)
}

/// [`other_nodes`]' check of the node `name`, over a link.
fn check_other(
    runtime: &tokio::runtime::Runtime,
    state: &Path,
    store: &Store,
    name: &str,
    chain: Option<&Chain>,
    other: &mut OtherNode,
) -> Result<()> {
    let mut link = runtime.block_on(crate::link::connect(state, store, name))?;
    let (data, public) = runtime.block_on(link.anchors(None))?;
    let log = match checked(&data, || Ok(public))? {
        None => return Ok(()),
        Some(Err(e)) => {
            other.errors.push(e.to_string());
            return Ok(());
        }
        Some(Ok(log)) => log,
    };
    other.last_seq = Some(log.last().map_or(0, |a| a.seq));
    if let Some(chain) = chain
        && let Err(e) = audit::check_heads(chain, &heads(&log))
    {
        other.errors.push(e);
    }
    let (n, errors) = anchor::check_recordings(&log, |id| {
        let asked = runtime.block_on(link.post(
            "/cluster/recording",
            &json!({"recording": id, "part": "file"}),
            usize::MAX,
        ));
        match asked {
            Ok((hyper::StatusCode::OK, _, file)) => Ok(Some(std::io::Cursor::new(file))),
            Ok((hyper::StatusCode::NOT_FOUND, _, _)) => Ok(None),
            Ok((status, _, body)) => Err(format!(
                "it didn't give its file ({status}): {}",
                String::from_utf8_lossy(&body)
            )),
            Err(e) => Err(format!("{e:#}")),
        }
    });
    other.recordings = n;
    other.errors.extend(errors);
    Ok(())
}

/// `salsa audit`.
pub fn audit(args: AuditArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    finish("audit", run_audit(args, default))
}

fn run_audit(args: AuditArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<Done> {
    match args.command {
        AuditCommand::List { limit, json, state } => {
            let state = state.resolve(default)?;
            let entries = match Store::open_read_only(&state)? {
                None => Vec::new(),
                Some(store) => store.audit_entries(limit)?,
            };
            let out = if json {
                let entries: Vec<Value> = entries.iter().map(audit::Entry::to_value).collect();
                format!("{}\n", json!({ "entries": entries }))
            } else {
                let rows: Vec<[String; 6]> = entries
                    .iter()
                    .map(|e| {
                        [
                            e.seq.to_string(),
                            e.at.clone(),
                            e.actor.clone(),
                            e.action.clone(),
                            e.subject.clone(),
                            e.detail.to_string(),
                        ]
                    })
                    .collect();
                crate::admin::table(["SEQ", "AT", "ACTOR", "ACTION", "SUBJECT", "DETAIL"], &rows)
            };
            Ok(Done {
                out,
                errors: Vec::new(),
                ok: true,
            })
        }
        AuditCommand::Clipboard { file, json, state } => {
            let state = state.resolve(default)?;
            let content = if file.as_os_str() == "-" {
                let mut buf = Vec::new();
                std::io::Read::read_to_end(&mut std::io::stdin(), &mut buf)
                    .context("reading standard input")?;
                buf
            } else {
                std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?
            };
            let key = salsa_keys::instance::InstanceKey::open(&state)
                .map_err(anyhow::Error::msg)?
                .edge_key();
            let hmac = salsa_edge::clipboard::hmac_hex(&*key, &content);
            let entries: Vec<audit::Entry> = match Store::open_read_only(&state)? {
                None => Vec::new(),
                Some(store) => store.audit_entries(0)?,
            }
            .into_iter()
            .filter(|e| {
                e.action.starts_with("clipboard.")
                    && e.detail["hmac"]
                        .as_object()
                        .is_some_and(|m| m.values().any(|v| v.as_str() == Some(hmac.as_str())))
            })
            .collect();
            let out = if json {
                let entries: Vec<Value> = entries.iter().map(audit::Entry::to_value).collect();
                format!("{}\n", json!({ "hmac": hmac, "entries": entries }))
            } else {
                let rows: Vec<[String; 7]> = entries
                    .iter()
                    .map(|e| {
                        let format = e.detail["hmac"]
                            .as_object()
                            .into_iter()
                            .flatten()
                            .filter(|(_, v)| v.as_str() == Some(hmac.as_str()))
                            .map(|(k, _)| k.as_str())
                            .collect::<Vec<_>>()
                            .join(",");
                        [
                            e.seq.to_string(),
                            e.at.clone(),
                            e.actor.clone(),
                            e.action.clone(),
                            e.subject.clone(),
                            e.detail["direction"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                            format,
                        ]
                    })
                    .collect();
                let mut out = format!("hmac {hmac}\n");
                if rows.is_empty() {
                    out.push_str(
                        "no clipboard entry holds this content (its HMAC is of these exact \
                         bytes)\n",
                    );
                    // An editor's or `echo`'s last newline, which a copied text seldom has.
                    if content.ends_with(b"\n") {
                        out.push_str(
                            "it ends with a newline, which a copied text seldom does: try it \
                             without (printf '%s' TEXT | salsa audit clipboard -)\n",
                        );
                    }
                } else {
                    out.push_str(&crate::admin::table(
                        [
                            "SEQ",
                            "AT",
                            "ACTOR",
                            "ACTION",
                            "SUBJECT",
                            "DIRECTION",
                            "FORMAT",
                        ],
                        &rows,
                    ));
                }
                out
            };
            Ok(Done {
                out,
                errors: Vec::new(),
                ok: true,
            })
        }
        AuditCommand::Verify { json, state } => {
            let checked = audit_verified(&state.resolve(default)?)?;
            let out = if json {
                let out = match &checked {
                    Ok((last, anchored)) => json!({
                        "ok": true,
                        "last_seq": last,
                        "anchored_seq": anchored.map(|a| a.0),
                        "anchor": anchored.map(|a| a.1),
                        "error": null,
                    }),
                    Err(e) => json!({
                        "ok": false,
                        "last_seq": null,
                        "anchored_seq": null,
                        "anchor": null,
                        "error": e,
                    }),
                };
                format!("{out}\n")
            } else {
                match &checked {
                    Ok((0, _)) => "the audit log is empty\n".to_owned(),
                    Ok((last, Some((seq, anchor)))) => format!(
                        "audit entries 1–{last}: ok; anchored through entry {seq} (anchor {anchor})\n"
                    ),
                    Ok((last, None)) => format!("audit entries 1–{last}: ok; not anchored yet\n"),
                    Err(_) => String::new(),
                }
            };
            Ok(Done {
                out,
                ok: checked.is_ok(),
                errors: match checked {
                    Err(e) if !json => vec![e],
                    _ => Vec::new(),
                },
            })
        }
    }
}
