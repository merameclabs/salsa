//! `salsa node`: the instance's nodes, from the store's `nodes`. Each `salsa
//! serve` is a node, and writes its row every 2 s; one not seen for 15 s (by the store's clock)
//! is `gone`. A node whose clock is more than 5 s from the store's says so here.
//!
//! `salsa node token` makes a join token on a node, and [`join`] is `salsa serve
//! --join TOKEN`'s first step on the new one: the instance's keys, from the token's bundle, into
//! a new state directory. [`publish_vault`] puts the vault files a CLI wrote in the store, for the
//! other nodes.
//!
//! `salsa node file FILE` writes the instance's file, and [`from_file`] is
//! `salsa serve --instance-file FILE`'s first step: a node with a new state directory starts from
//! it with nothing typed, as a container or an autoscaler's machine is started. With `--new`, a
//! new instance's file, made with no node and no store: the first node started from it on an
//! empty store makes the instance's keys and keeps them in the store, sealed under the file.
//!
//! `salsa node remove NAME` takes a node out of the instance: its row and
//! its key go, a node that runs on stops at its next beat, and its state directory never starts
//! again (`salsa_control::trust`).
//!
//! Refusals are `salsa node: MESSAGE` lines with exit 1, as the other admin CLIs'.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use salsa_control::nodes::{DrainRefused, Node, NodeState};
use salsa_control::store::{self, Store};
use salsa_edge::cluster::node_json;
use serde_json::{Value, json};

use salsa_keys::join::InstanceFile;

use crate::admin::{StateArgs, finish, table};

#[derive(clap::Args, Debug)]
pub struct NodeArgs {
    #[command(subcommand)]
    command: NodeCommand,
}

#[derive(clap::Subcommand, Debug)]
enum NodeCommand {
    /// List the instance's nodes, by name: each one's state (serving; draining, while a drained
    /// node still holds something, and what; drained, once it holds nothing; gone, not seen for
    /// 15 s), address, version, schema version, when it started and was last seen, its sessions,
    /// runs and Salsa client links, its room, its clock and its key's id.
    List {
        /// Print JSON: {"nodes":[{"name","address","version","schema_version","started_at",
        /// "seen_at","seen_ago_ms","state","draining","drained_by","drained_at","clock_offset_ms",
        /// "clock_skewed","sessions","runs","client_links","carried_streams","holding",
        /// "room":{"desktops","encode_units"},"key":{"id","public_key"}}]}: the key is the node's
        /// Ed25519 public key (base64url), which the other nodes know it by (null before its
        /// first start on this version); holding is what a draining node still holds, in words.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Make a join token on this node: good once, for an hour.
    ///
    /// On the new machine, `salsa serve --join TOKEN --config FILE --state-dir NEW_DIR`, with this
    /// node's config file (the store's place is in it), makes it a node with the instance's keys:
    /// the SSH user CA, the recording key, the self-signed certificate, and the vault, which the
    /// nodes keep the same from then on. The token is shown once, and is as good as those keys for
    /// its hour: pass it as a secret.
    Token {
        /// Print JSON: {"token","expires_at"}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Write the instance's file. A node whose state directory is new starts from it (salsa serve
    /// --instance-file FILE, with the instance's config file) and becomes a node of the instance
    /// with nothing typed: a container, or a machine an autoscaler starts.
    ///
    /// With --new, a new instance's file, made with no node running and no store: the first node
    /// started from it on an empty store makes the instance's keys, and several started at once
    /// make one instance. Without --new, the instance of the node whose state directory this is:
    /// its keys go in the store sealed under the new file, which replaces the one made before (a
    /// new node given the old one is refused, saying so). The file is as good as the instance's
    /// keys: keep it as you keep a node's keys/, and give it to nodes as a secret (a Docker secret,
    /// a file only salsa serve's user reads), never in an argument or the environment.
    File {
        /// Where to write it: a new file, made 0600.
        file: PathBuf,
        /// A new instance's file: no node, no store.
        #[arg(long)]
        new: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Drain a node, to stop it without cutting anyone off (an upgrade): it takes no new session,
    /// agent run or Salsa client link from now on, its idle client links are told to link to
    /// another node, and what it holds goes on. salsa node list says what still holds it, and says
    /// it is drained once nothing does: then it can be stopped.
    ///
    /// A node started again stays drained until salsa node undrain. The last node serving is
    /// drained only with --last.
    Drain {
        /// The node's name, as salsa node list shows it.
        name: String,
        /// Drain it though it is the last node serving: nothing takes a new session until a node
        /// is undrained.
        #[arg(long)]
        last: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Put a drained node back to serving: it takes new sessions, runs and client links again.
    Undrain {
        /// The node's name, as salsa node list shows it.
        name: String,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Remove a node from the instance: it is trusted no more.
    ///
    /// Its row and its key go from the store, so it is listed nowhere and the other nodes refuse
    /// its hellos; if it is running, it stops at its next beat (within 2 s), saying why; its state
    /// directory never starts again. To add the machine again, join it with a new token on a new
    /// state directory (salsa node token, then salsa serve --join), or start a new state directory
    /// from the instance's file (salsa serve --instance-file). A node that is up is removed only
    /// with --force: its sessions end.
    Remove {
        /// The node's name, as salsa node list shows it.
        name: String,
        /// Remove it even though it is up: its sessions end.
        #[arg(long)]
        force: bool,
        #[command(flatten)]
        state: StateArgs,
    },
}

/// `salsa node`.
pub fn node(args: NodeArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    finish("node", run(args, default))
}

/// `+0.0 s`, and ` (more than 5 s off)` past the bar.
fn clock(n: &Node) -> String {
    let mut text = format!("{:+.1} s", n.clock_offset_ms as f64 / 1000.0);
    if n.skewed() {
        text.push_str(" (more than 5 s off)");
    }
    text
}

/// `12 s ago`, `3 min ago`.
fn ago(ms: i64) -> String {
    let s = ms / 1000;
    if s < 120 {
        format!("{s} s ago")
    } else if s < 7200 {
        format!("{} min ago", s / 60)
    } else {
        format!("{} h ago", s / 3600)
    }
}

fn run(args: NodeArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    match args.command {
        NodeCommand::Drain { name, last, state } => {
            let mut store = crate::opened::to_write(&state.resolve(default)?)?;
            drain(&mut store, &name, last, &crate::admin::cli_actor())
        }
        NodeCommand::Undrain { name, state } => {
            let mut store = crate::opened::to_write(&state.resolve(default)?)?;
            match store.node_undrain(&name)? {
                Ok(true) => Ok(format!(
                    "{name} serves again: it takes new sessions, runs and client links\n"
                )),
                Ok(false) => Ok(format!("{name} wasn't drained: it serves\n")),
                Err(_) => {
                    bail!("no node named {name:?}: salsa node list names the instance's nodes")
                }
            }
        }
        NodeCommand::Remove { name, force, state } => {
            let mut store = crate::opened::to_write(&state.resolve(default)?)?;
            remove(&mut store, &name, force)
        }
        NodeCommand::Token { json, state } => {
            let state = state.resolve(default)?;
            let (token, expires_at) = token(&state)?;
            let expires = store::rfc3339(expires_at);
            if json {
                return Ok(format!(
                    "{}\n",
                    json!({"token": token.as_str(), "expires_at": expires})
                ));
            }
            Ok(format!(
                "{}\ngood once, until {expires}. On the new machine, with this node's config file:\n  \
                 salsa serve --join TOKEN --config FILE --state-dir NEW_DIR\n",
                token.as_str()
            ))
        }
        NodeCommand::File { file, new, state } => {
            if new {
                let made = InstanceFile::generate().map_err(|e| anyhow!(e))?;
                write_instance_file(&file, &made)?;
                return Ok(format!(
                    "{}: a new instance's file ({}). Start each node from it, on a new state \
                     directory, with the instance's config file:\n  salsa serve \
                     --instance-file {} --config FILE --state-dir NEW_DIR\nThe first to start \
                     makes the instance's keys. Keep the file as you keep a node's keys/.\n",
                    file.display(),
                    made.short_id(),
                    file.display()
                ));
            }
            let state = state.resolve(default)?;
            let mut store = crate::opened::to_write(&state)?;
            let (instance, bundle) = instance_bundle(&state, &store)?;
            // The file names its instance: a node given it on another store, one with no
            // instance, refuses rather than make a second instance under it.
            let made = InstanceFile::generate_for(&instance).map_err(|e| anyhow!(e))?;
            let sealed = made.seal(&bundle).map_err(|e| anyhow!(e))?;
            let label = store::store_location(&state)?.label();
            write_instance_file(&file, &made)?;
            let replaced = store.instance_file_replace(&made.id, &instance, &sealed, store::now());
            let replaced = match replaced {
                Ok(replaced) => replaced,
                Err(e) => {
                    let _ = std::fs::remove_file(&file);
                    return Err(e);
                }
            };
            let replaced = match replaced.as_slice() {
                [] => String::new(),
                ids => format!(
                    " It replaces {}: a new node given that one is refused, and a node that holds \
                     the keys already starts as before.",
                    ids.iter()
                        .map(|id| format!("sif-{}", &id[..12.min(id.len())]))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            };
            Ok(format!(
                "{}: the instance {instance}'s file ({}).{replaced} Start a node from it, on a \
                 new state directory, with a config file whose [store] is this instance's store, \
                 {label}:\n  salsa serve --instance-file {} --config FILE --state-dir \
                 NEW_DIR\nA node given it on another store is refused. Keep the file as you keep \
                 a node's keys/.\n",
                file.display(),
                made.short_id(),
                file.display()
            ))
        }
        NodeCommand::List { json, state } => {
            let store = crate::opened::to_read(&state.resolve(default)?)?;
            let nodes = store.nodes()?;
            if json {
                let nodes: Vec<Value> = nodes.iter().map(node_json).collect();
                return Ok(format!("{}\n", json!({ "nodes": nodes })));
            }
            let lines: Vec<[String; 12]> = nodes
                .iter()
                .map(|n| {
                    [
                        n.name.clone(),
                        state_words(n),
                        n.address.clone(),
                        format!("{} (store {})", n.version, n.schema_version),
                        store::rfc3339(n.started_at_ms / 1000),
                        ago(n.seen_ago_ms),
                        n.sessions.to_string(),
                        n.runs.to_string(),
                        n.links.to_string(),
                        format!("{} desktops, {} units", n.desktops, n.encode_units),
                        clock(n),
                        n.key.as_ref().map_or("-".to_owned(), |k| k.kid.clone()),
                    ]
                })
                .collect();
            Ok(table(
                [
                    "NAME", "STATE", "ADDRESS", "VERSION", "STARTED", "SEEN", "SESSIONS", "RUNS",
                    "LINKS", "ROOM", "CLOCK", "KEY",
                ],
                &lines,
            ))
        }
    }
}

/// A node's state for the list: `draining (1 session, 1 run)` while a drained node holds
/// something.
fn state_words(n: &Node) -> String {
    let state = n.state();
    let holding = n.holding();
    if state == NodeState::Draining && !holding.is_empty() {
        format!("{} ({})", state.as_str(), holding.join(", "))
    } else {
        state.as_str().to_owned()
    }
}

/// `salsa node drain NAME [--last]`, as `by`: what it did, or why it did nothing.
fn drain(store: &mut Store, name: &str, last: bool, by: &str) -> Result<String> {
    match store.node_drain(name, by, last)? {
        // The last node serving drained (`--last`): no other node opens what reaches it, so it
        // goes on opening it, as the API, the page and the guide say.
        Ok(true) if !store.nodes()?.iter().any(|n| n.name != name && n.serving()) => Ok(format!(
            "draining {name}: no other node serves, so it goes on opening new sessions itself \
                 until another one does, and what it holds goes on. salsa node list says what \
                 still holds it; salsa node undrain {name} puts it back\n"
        )),
        Ok(true) => Ok(format!(
            "draining {name}: it takes no new session, run or client link (within 2 s), and what \
             it holds goes on. salsa node list says what still holds it, and says drained once \
             nothing does; then stop it. salsa node undrain {name} puts it back\n"
        )),
        Ok(false) => Ok(format!(
            "{name} was drained already: salsa node list says whether it is still draining or \
             drained\n"
        )),
        Err(DrainRefused::NoSuchNode) => {
            bail!("no node named {name:?}: salsa node list names the instance's nodes")
        }
        Err(DrainRefused::Last) => bail!(
            "{name} is the last node serving: drained, it is the only one that opens what reaches \
             it, and goes on opening new sessions itself until another node serves. salsa node \
             drain {name} --last drains it all the same"
        ),
    }
}

/// `salsa node remove NAME [--force]`: what it did, or why it did nothing.
fn remove(store: &mut Store, name: &str, force: bool) -> Result<String> {
    use salsa_control::trust::RemoveRefused;
    const AGAIN: &str = "Its state directory never starts again; to add the machine again, join \
                         it with a new token: salsa node token, then salsa serve --join TOKEN \
                         --config FILE --state-dir NEW_DIR, or start a new state directory from \
                         the instance's file (salsa serve --instance-file FILE)";
    match store.node_remove(name, force)? {
        Ok(removal) if removal.was_up => Ok(format!(
            "removed {name}: it was running, holding {} session(s), and stops at its next beat (within \
             2 s), ending them. {AGAIN}\n",
            removal.sessions
        )),
        Ok(_) => Ok(format!("removed {name}. {AGAIN}\n")),
        Err(RemoveRefused::NoSuchNode) => {
            bail!("no node named {name:?}: salsa node list names the instance's nodes")
        }
        Err(RemoveRefused::Up { sessions, address }) => bail!(
            "{name} is running (at {address}), holding {sessions} session(s): removing it stops it and \
             ends them. salsa node remove {name} --force removes it all the same"
        ),
    }
}

/// The files of the self-signed certificate a node serves without `[tls]`, by their path in the
/// state directory: the instance's one certificate, which a joined node serves too.
fn dev_cert_files() -> [String; 2] {
    let paths = salsa_edge::tls::DevCertPaths::new(Path::new(""));
    [paths.cert, paths.key].map(|p| p.to_string_lossy().into_owned())
}

/// The instance's keys that a new node needs, from the node whose state directory is `state`:
/// the instance's id, and the bundle (`salsa_keys::join::bundle`). Refused unless `store`'s
/// instance is `state`'s.
fn instance_bundle(state: &Path, store: &Store) -> Result<(String, zeroize::Zeroizing<Vec<u8>>)> {
    let instance = salsa_keys::InstanceKey::open(state).map_err(|e| anyhow!(e))?;
    match store.instance_key_id()? {
        Some(id) if id == instance.id() => {}
        Some(id) => bail!(
            "this state directory's instance key is {}, and the store's instance is {id}'s: run \
             it on a node of the instance",
            instance.id()
        ),
        None => bail!("no node has started on this store yet: start this node first"),
    }
    let certs = dev_cert_files();
    let optional: Vec<&str> = certs.iter().map(String::as_str).collect();
    let bundle = salsa_keys::join::bundle(state, &salsa_keys::join::KEY_FILES, &optional)
        .map_err(|e| anyhow!(e))?;
    Ok((instance.id().to_owned(), bundle))
}

/// Writes the instance file `made` at `path`, a new file (0600), synced.
fn write_instance_file(path: &Path, made: &InstanceFile) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => anyhow!(
                "{} is there already: salsa node file writes a new file, and never over one",
                path.display()
            ),
            _ => anyhow!("writing {}: {e}", path.display()),
        })?;
    let written = out
        .write_all(made.text().as_bytes())
        .and_then(|()| out.sync_all());
    if let Err(e) = written {
        let _ = std::fs::remove_file(path);
        bail!("writing {}: {e}", path.display());
    }
    Ok(())
}

/// A new join token for the instance whose node has the state directory `state`, kept in the
/// store with its bundle: the token, and when it ends.
fn token(state: &Path) -> Result<(zeroize::Zeroizing<String>, i64)> {
    let mut store = crate::opened::to_write(state)?;
    let (_, bundle) = instance_bundle(state, &store)?;
    let token = salsa_keys::join::Token::generate().map_err(|e| anyhow!(e))?;
    let sealed = token.seal(&bundle).map_err(|e| anyhow!(e))?;
    let expires_at = store.join_token_add(&token.id, &sealed, store::now())?;
    Ok((token.text(), expires_at))
}

/// `salsa serve --join TOKEN`'s first step: the instance's keys from the token's bundle into
/// `state_dir`, a new state directory, with the store at `[store] path` or `url` from the config file
/// `config`. Refused, with the reason, before the state directory holds anything of the
/// instance's: a token that isn't one, a wrong one, one used or ended, a state directory that
/// is a node's already, and a config with no store of its own. The files written.
pub fn join(state_dir: &Path, config: Option<&Path>, typed: &str) -> Result<Vec<String>> {
    let token = salsa_keys::join::Token::parse(typed).map_err(|e| anyhow!(e))?;
    let keys = state_dir.join(salsa_keys::store::KEYS_DIR);
    if std::fs::read_dir(&keys).is_ok_and(|mut d| d.next().is_some()) {
        bail!(
            "{} holds keys already: --join makes a new node, on a new state directory",
            keys.display()
        );
    }
    let location = config
        .map(salsa_edge::config::load_store)
        .transpose()?
        .and_then(|s| s.location)
        .ok_or_else(|| {
            anyhow!(
                "--join needs the instance's store: --config with the first node's config file, \
                 whose [store] path or url names it"
            )
        })?;
    // A node that runs on the store moves it, its copy kept first; a new one, whose token may be
    // wrong, doesn't.
    if let Some(version) = store::older_at(&location)? {
        bail!(
            "the store {} is at schema version {version}, and this salsa's is {}: a new node \
             doesn't move the store its instance runs on. Upgrade a node that runs on it to this \
             release first (the operator's guide, \"Upgrading a cluster\"), then join; or join \
             with the release its nodes run",
            location.label(),
            store::SCHEMA_VERSION
        );
    }
    let mut store = match &location {
        store::Location::File(file) => {
            if !file.is_file() {
                bail!(
                    "the store {} isn't there: --join needs the instance's store, as the first \
                     node's config file names it",
                    file.display()
                );
            }
            Store::open_file(file)?
        }
        store::Location::Postgres(_) => match Store::open_at_read_only(&location)? {
            Some(_) => Store::open_at(&location)?,
            None => bail!(
                "the store {} holds no instance yet: start the first node on it, then join",
                location.label()
            ),
        },
    };
    let now = store::now();
    let row = store.join_token(&token.id)?.ok_or_else(|| {
        anyhow!(
            "no join token of this instance has that id: it was mistyped, or made on another \
             instance's node"
        )
    })?;
    if let Some(why) = row.refusal(now) {
        bail!("{why}");
    }
    let sealed = row.bundle.as_deref().unwrap_or_default();
    let bundle = token.open(sealed).ok_or_else(|| {
        anyhow!(
            "that join token's secret is wrong: it was mistyped; make another with salsa node token"
        )
    })?;
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let by = format!("{}:{}", host.trim(), state_dir.display());
    if !store.join_token_claim(&token.id, &by, now)? {
        let why = store
            .join_token(&token.id)?
            .and_then(|row| row.refusal(store::now()))
            .unwrap_or_else(|| "the join token is gone".into());
        bail!("{why}");
    }
    make_dir(state_dir)?;
    install(state_dir, &bundle)
}

/// What `salsa serve --instance-file` did before the node's start ([`from_file`]).
#[derive(Debug, PartialEq, Eq)]
pub enum FromFile {
    /// The state directory held the instance's keys, and the file is its instance's: the node
    /// starts as before. When another file replaced it, when.
    Kept { replaced_at: Option<i64> },
    /// The store held the instance: its keys came from the file's bundle (the files written), and
    /// the node starts as a new node of it.
    Joined(Vec<String>),
    /// The store held no instance: this node made its keys, and the store keeps them for the
    /// others, sealed under the file (the files written).
    Made(Vec<String>),
}

/// A temporary directory in a state directory where [`from_file`] makes a new instance's keys:
/// gone at its end, and at the next start if a stop left one.
const MAKING_PREFIX: &str = ".instance-new-";

/// Reads the instance file at `path`: refused, with the reason, when it can't be read or isn't
/// one whole.
fn read_instance_file(path: &Path) -> Result<InstanceFile> {
    use std::io::Read;
    let cant =
        |e: &dyn std::fmt::Display| anyhow!("can't read the instance file {}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(|e| cant(&e))?;
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(salsa_keys::join::FILE_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| cant(&e))?;
    if bytes.len() as u64 > salsa_keys::join::FILE_MAX {
        bail!(
            "the instance file {} isn't one: it is over {} bytes, and one is two lines, as salsa \
             node file writes it",
            path.display(),
            salsa_keys::join::FILE_MAX
        );
    }
    // A byte that isn't UTF-8 is damage, which the parse names, not a file it can't read.
    let text = zeroize::Zeroizing::new(String::from_utf8_lossy(&bytes).into_owned());
    InstanceFile::parse(&text).map_err(|e| anyhow!("the instance file {}: {e}", path.display()))
}

/// `salsa serve --instance-file FILE`'s first step, with the store at the config
/// file `config`'s `[store]`, else the state directory's own. A state directory that holds the
/// instance's keys already starts as before, once the file is its instance's. A new one takes the
/// instance's keys from the file's bundle in the store, or, on a store with no instance yet, makes
/// them and keeps them there for the others: of several nodes started at once from the file, one
/// makes them and the others take its. Refused, with the reason, before the state directory holds
/// anything: a file that can't be read, isn't one or is damaged, another instance's, or one
/// replaced since.
pub fn from_file(state_dir: &Path, config: Option<&Path>, path: &Path) -> Result<FromFile> {
    let file = read_instance_file(path)?;
    let named = format!("the instance file {} ({})", path.display(), file.short_id());
    let settings = config.map(salsa_edge::config::load_store).transpose()?;
    let location = salsa_edge::cluster::store_location(
        state_dir,
        settings.as_ref().and_then(|s| s.location.as_ref()),
    )?;
    let keys = state_dir.join(salsa_keys::store::KEYS_DIR);
    if std::fs::read_dir(&keys).is_ok_and(|mut d| d.next().is_some()) {
        if !salsa_keys::instance::path(state_dir).exists() {
            bail!(
                "{} holds keys of its own, and no instance key yet: start it once without \
                 --instance-file",
                keys.display()
            );
        }
        let mine = salsa_keys::InstanceKey::open(state_dir).map_err(|e| anyhow!(e))?;
        let mine = mine.id();
        if let Some(theirs) = file.instance().filter(|theirs| theirs != mine) {
            bail!(
                "this state directory's keys are the instance {mine}'s, and {named} is the \
                 instance {theirs}'s: give this node its own instance's file"
            );
        }
        // A store not made yet, or one to be migrated: the node's own start checks its keys
        // against the store's instance.
        let Ok(Some(store)) = Store::open_at_read_only(&location) else {
            return Ok(FromFile::Kept { replaced_at: None });
        };
        return match store.instance_file(&file.id)? {
            Some(row) if row.instance_key_id == mine => Ok(FromFile::Kept {
                replaced_at: row.replaced_at,
            }),
            Some(row) => bail!(
                "this state directory's keys are the instance {mine}'s, and {named} is the \
                 instance {}'s: give this node its own instance's file",
                row.instance_key_id
            ),
            None => bail!(
                "this state directory's keys are the instance {mine}'s, and {named} is none of \
                 its: another instance's file, or a new instance's (salsa node file --new). Make \
                 this instance's file on this node: salsa node file FILE --state-dir {}",
                state_dir.display()
            ),
        };
    }
    // A store file not made yet holds no instance: an instance's own file is refused before it
    // is made, and before the state directory (whose own salsa.db it may be) holds anything.
    if let (Some(ours), Some(db)) = (file.instance(), location.file())
        && !db.exists()
    {
        bail!(not_its_store(&named, &ours, &location, config));
    }
    // An instance's store on a file that an older salsa made is read from a copy: the node's own start
    // moves it, a backup kept first.
    let older = match location.file() {
        Some(db) if store::older_at(&location)?.is_some() => {
            Some(Store::copy_to_read(db)?).filter(|s| matches!(s.instance_key_id(), Ok(Some(_))))
        }
        _ => None,
    };
    let mut store = match older {
        Some(copy) => copy,
        None => Store::open_at(&location)?,
    };
    // The instance first, then the file's row: the first node writes both in one transaction, so
    // a node that sees the instance sees its file's row too. Read the other way round, a node
    // started beside the first read no row, then the instance it had just made, and refused its
    // own instance's file as another's.
    let theirs = store.instance_key_id()?;
    let row = store.instance_file(&file.id)?;
    let bundle = match row {
        Some(row) => open_file_bundle(&file, &named, row)?,
        None => {
            if let Some(theirs) = theirs {
                bail!(not_this_instance(&named, &theirs));
            }
            // Only a new instance's file makes one: an instance's own, on a store with no
            // instance, is another store than the instance's.
            if let Some(ours) = file.instance() {
                bail!(not_its_store(&named, &ours, &location, config));
            }
            make_dir(state_dir)?;
            remove_left_making(state_dir);
            let making = tempfile::Builder::new()
                .prefix(MAKING_PREFIX)
                .tempdir_in(state_dir)
                .with_context(|| format!("making a directory in {}", state_dir.display()))?;
            let (instance, bundle) = new_instance(making.path())?;
            drop(making);
            let sealed = file.seal(&bundle).map_err(|e| anyhow!(e))?;
            if store.instance_file_first(&file.id, &instance, &sealed, store::now())? {
                return Ok(FromFile::Made(install(state_dir, &bundle)?));
            }
            // Another node made the instance first: from the file, its keys; else refused.
            match store.instance_file(&file.id)? {
                Some(row) => open_file_bundle(&file, &named, row)?,
                None => {
                    let theirs = store.instance_key_id()?.unwrap_or_default();
                    bail!(not_this_instance(&named, &theirs));
                }
            }
        }
    };
    make_dir(state_dir)?;
    Ok(FromFile::Joined(install(state_dir, &bundle)?))
}

/// The refusal of the instance `ours`'s file on `location`, a store with no instance: only a new
/// instance's file (`salsa node file --new`) makes an instance.
fn not_its_store(
    named: &str,
    ours: &str,
    location: &store::Location,
    config: Option<&Path>,
) -> String {
    let fix = match config {
        Some(config) => format!(
            "Give the node a config file whose [store] is the instance's store ({} names this \
             one)",
            config.display()
        ),
        None => "With no --config, a node's store is its own state directory's salsa.db: give \
                 it the instance's config file, whose [store] is the instance's store (--config \
                 FILE)"
            .to_owned(),
    };
    format!(
        "{named} is the instance {ours}'s, and the store this node opened, {}, holds no \
         instance: it isn't that instance's store, and the node doesn't make a second instance \
         under its file. {fix}",
        location.label()
    )
}

fn not_this_instance(named: &str, theirs: &str) -> String {
    format!(
        "the store's instance is {theirs}'s, and {named} is none of its: another instance's file, \
         or a new instance's (salsa node file --new) given after the instance was made. Make this \
         instance's file on one of its nodes: salsa node file FILE"
    )
}

/// The instance's keys from an instance file's row: refused when it was replaced, or the file's
/// secret doesn't open it.
fn open_file_bundle(
    file: &InstanceFile,
    named: &str,
    row: salsa_control::instance::InstanceFileRow,
) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    let Some(sealed) = row.bundle else {
        bail!(
            "{named} was replaced at {} by a newer one (salsa node file): give the node the \
             instance's file as it is now",
            store::rfc3339(row.replaced_at.unwrap_or_default())
        );
    };
    file.open(&sealed).ok_or_else(|| {
        anyhow!(
            "{named} doesn't open its instance's keys in the store: it isn't the file made with \
             that id. Give the node the instance's file as salsa node file wrote it"
        )
    })
}

/// Makes `dir` (0700) if it isn't there.
pub(crate) fn make_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))
}

/// Removes what a start stopped while it made an instance's keys left in `state_dir`.
fn remove_left_making(state_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(state_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(MAKING_PREFIX)
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// A new instance's keys, made in the empty directory `dir`: the instance key, the SSH user CA,
/// the recording key and the self-signed certificate, as a node's first start makes them. The
/// instance's id, and their bundle.
fn new_instance(dir: &Path) -> Result<(String, zeroize::Zeroizing<Vec<u8>>)> {
    salsa_keys::FileKeyStore::open(dir).map_err(|e| anyhow!(e))?;
    let (instance, _) = salsa_keys::InstanceKey::open_or_create(dir).map_err(|e| anyhow!(e))?;
    salsa_keys::RecordingKey::open_or_create(dir).map_err(|e| anyhow!(e))?;
    salsa_edge::tls::load_or_create_dev_cert(dir)?;
    let certs = dev_cert_files();
    let certs: Vec<&str> = certs.iter().map(String::as_str).collect();
    let bundle = salsa_keys::join::bundle(dir, &salsa_keys::join::KEY_FILES, &certs)
        .map_err(|e| anyhow!(e))?;
    Ok((instance.id().to_owned(), bundle))
}

/// Writes the instance's keys `bundle` into the new state directory `state_dir`: the files
/// written.
fn install(state_dir: &Path, bundle: &[u8]) -> Result<Vec<String>> {
    let certs = dev_cert_files();
    let allowed: Vec<&str> = salsa_keys::join::KEY_FILES
        .into_iter()
        .chain(certs.iter().map(String::as_str))
        .collect();
    salsa_keys::join::install(state_dir, bundle, &allowed).map_err(|e| anyhow!(e))
}

/// Refuses `state` unless it is a node's state directory of its store's instance: the store's
/// instance key (written at its first node's start) is the one in `state`'s `keys/`. The CLIs
/// that keep the instance's keys there (`salsa secret`, `salsa ca`, `salsa provider set` and
/// `remove`, `salsa rdp probe`) call it before they read or write any, so that one given
/// `--config` and a directory that isn't a node's doesn't put a secret, a provider's key or a new
/// CA where no node reads it. Before any node's start (no store yet, or no instance in it) there
/// is nothing to compare: the node that starts on `state` puts what is there in the store.
///
/// When the store is `state`'s own (no `--config` named another, `elsewhere` false) and `state`
/// holds an instance key, `state` is the node's that wrote that key, and the store isn't opened:
/// `salsa ca show` on a node's directory works with the database away, and before a dev recipe
/// has started its Postgres.
pub fn check_node_state(state: &Path, elsewhere: bool) -> Result<()> {
    if !elsewhere && salsa_keys::instance::path(state).exists() {
        return Ok(());
    }
    if let store::Location::File(path) = store::store_location(state)?
        && !path.exists()
    {
        return Ok(());
    }
    let Some(theirs) = crate::opened::to_read(state)?.instance_key_id()? else {
        return Ok(());
    };
    let why = if salsa_keys::instance::path(state).exists() {
        let mine = salsa_keys::InstanceKey::open(state).map_err(|e| anyhow!(e))?;
        if mine.id() == theirs {
            return Ok(());
        }
        format!("holds the instance key {}", mine.id())
    } else {
        "holds no instance key".to_owned()
    };
    bail!(
        "{} isn't a node's state directory of this store's instance ({theirs}): it {why}. The \
         instance's keys (the vault, the provider keys, the SSH user CA) are in a node's state \
         directory: give --state-dir one of this instance's nodes'",
        state.display()
    )
}

/// The vault's lock of the node's state directory `state` ([`VaultLock`]), which a CLI takes
/// before it writes a vault file and holds until [`publish_vault`] has put it in the store: the
/// node's sync, which holds it too, then never writes an older entry of the name over the file.
pub fn lock_vault(state: &Path) -> Result<salsa_control::instance::VaultLock> {
    salsa_control::instance::VaultLock::hold(state)
}

/// Puts the vault files `names` (`secret/NAME`, `provider/NAME`) that a CLI wrote in the store,
/// sealed under the instance key, so that the other nodes take them. Nothing to do before the
/// node's first start, which puts every file there itself. The CLI holds [`lock_vault`]'s lock
/// from its write until this returns.
pub fn publish_vault(state: &Path, names: &[String]) -> Result<()> {
    let instance = match salsa_keys::InstanceKey::open(state) {
        Ok(key) => key,
        Err(_) if !salsa_keys::instance::path(state).exists() => return Ok(()),
        Err(e) => return Err(anyhow!(e)),
    };
    let vault = salsa_keys::FileSecretStore::open(state).map_err(|e| anyhow!(e))?;
    let entries =
        salsa_keys::sync::export(vault.dir(), &instance, Some(names)).map_err(|e| anyhow!(e))?;
    let mut store = crate::opened::to_write(state)?;
    let now = store::now();
    for e in &entries {
        store
            .vault_entry_put(&e.name, e.sealed.as_deref(), "cli", now, false)
            .context("putting the vault's change in the store, for the other nodes")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(gone: bool, offset: i64) -> Node {
        Node {
            name: "a".into(),
            address: "127.0.0.1:8443".into(),
            version: "0.1.0".into(),
            schema_version: 30,
            started_at_ms: 1_000_000,
            seen_at_ms: 2_000_000,
            seen_ago_ms: 16_500,
            gone,
            stopped: false,
            clock_offset_ms: offset,
            sessions: 2,
            desktops: 3,
            encode_units: 40,
            key: Some(salsa_control::nodes::PublicKey {
                kid: "nk-0011223344556677".into(),
                public_key: vec![0xfb; 32],
            }),
            runs: 1,
            links: 0,
            drain: None,
        }
    }

    /// A state directory with `keys/` (0700) and its instance key, whose id it returns.
    fn with_instance_key(state: &Path) -> String {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(state.join(salsa_keys::store::KEYS_DIR))
            .unwrap();
        let (key, _) = salsa_keys::InstanceKey::open_or_create(state).unwrap();
        key.id().to_owned()
    }

    #[test]
    fn new_state_directories_start_from_the_instance_s_file() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("salsa.toml");
        let db = dir.path().join("shared/salsa.db");
        std::fs::write(
            &config,
            format!("[store]\npath = {:?}\n", db.display().to_string()),
        )
        .unwrap();
        let file = dir.path().join("instance");
        write_instance_file(&file, &InstanceFile::generate().unwrap()).unwrap();
        let start =
            |name: &str, given: &Path| from_file(&dir.path().join(name), Some(&config), given);
        let pub_key = |name: &str| {
            std::fs::read_to_string(dir.path().join(name).join("keys/ssh-user-ca.pub")).unwrap()
        };

        // The first makes the instance's keys, the next takes them; nothing else is left.
        let Ok(FromFile::Made(files)) = start("n1", &file) else {
            panic!("the first node didn't make the instance");
        };
        assert_eq!(files.len(), 6, "{files:?}");
        assert_eq!(start("n2", &file).unwrap(), FromFile::Joined(files));
        assert_eq!(pub_key("n1"), pub_key("n2"));
        let left: Vec<_> = std::fs::read_dir(dir.path().join("n1"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            !left.iter().any(|f| f.starts_with(MAKING_PREFIX)),
            "{left:?}"
        );
        // A node that holds the keys starts as before.
        assert_eq!(
            start("n1", &file).unwrap(),
            FromFile::Kept { replaced_at: None }
        );

        // Another instance's file: refused on a new state directory and on a node's, which
        // stay as they were.
        let other = dir.path().join("other");
        write_instance_file(&other, &InstanceFile::generate().unwrap()).unwrap();
        let e = format!("{:#}", start("n3", &other).unwrap_err());
        assert!(
            e.contains("the store's instance is ik-") && e.contains("sif-"),
            "{e}"
        );
        assert!(!dir.path().join("n3").exists());
        let e = format!("{:#}", start("n1", &other).unwrap_err());
        assert!(
            e.contains("keys are the instance ik-") && e.contains("is none of its"),
            "{e}"
        );
        // A damaged file, and none.
        let damaged = dir.path().join("damaged");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&damaged, &text[..text.len() - 3]).unwrap();
        let e = format!("{:#}", start("n3", &damaged).unwrap_err());
        assert!(e.contains("is damaged"), "{e}");
        let mut bytes = text.into_bytes();
        let at = bytes.len() - 10;
        bytes[at] = 0xff;
        std::fs::write(&damaged, bytes).unwrap();
        let e = format!("{:#}", start("n3", &damaged).unwrap_err());
        assert!(e.contains("is damaged"), "{e}");
        let e = format!("{:#}", start("n3", &dir.path().join("none")).unwrap_err());
        assert!(e.contains("can't read the instance file"), "{e}");
        assert!(!dir.path().join("n3").exists());
        // An instance's own file (salsa node file, not --new) on a store with no instance: refused,
        // naming the instance and the store, and no second instance made. With another config's
        // store, and with none (the state directory's own salsa.db).
        let instance = salsa_keys::InstanceKey::open(&dir.path().join("n1"))
            .unwrap()
            .id()
            .to_owned();
        let bound = dir.path().join("bound");
        write_instance_file(&bound, &InstanceFile::generate_for(&instance).unwrap()).unwrap();
        let elsewhere = dir.path().join("elsewhere.toml");
        let other_db = dir.path().join("other-store/salsa.db");
        std::fs::write(
            &elsewhere,
            format!("[store]\npath = {:?}\n", other_db.display().to_string()),
        )
        .unwrap();
        let e = format!(
            "{:#}",
            from_file(&dir.path().join("n5"), Some(&elsewhere), &bound).unwrap_err()
        );
        assert!(
            e.contains(&format!("is the instance {instance}'s"))
                && e.contains(&other_db.display().to_string())
                && e.contains("holds no instance"),
            "{e}"
        );
        assert!(!dir.path().join("n5").exists());
        let e = format!(
            "{:#}",
            from_file(&dir.path().join("n5"), None, &bound).unwrap_err()
        );
        assert!(e.contains("With no --config"), "{e}");
        assert!(!dir.path().join("n5").exists());
        assert!(!other_db.exists());
        // A store made and empty (a Postgres database, or a node's that never started) the same.
        let location = salsa_control::store::Location::File(other_db.clone());
        drop(Store::open_at(&location).unwrap());
        let e = format!(
            "{:#}",
            from_file(&dir.path().join("n5"), Some(&elsewhere), &bound).unwrap_err()
        );
        assert!(e.contains("holds no instance"), "{e}");
        assert!(!dir.path().join("n5").exists());
        let store = Store::open_at(&location).unwrap();
        assert_eq!(store.instance_key_id().unwrap(), None);
        // On its instance's store it isn't in the store (salsa node file writes its row), and
        // on a node of another instance it is refused by the name it carries.
        let foreign = dir.path().join("foreign");
        write_instance_file(
            &foreign,
            &InstanceFile::generate_for("ik-0123456789abcdef").unwrap(),
        )
        .unwrap();
        let e = format!("{:#}", start("n1", &foreign).unwrap_err());
        assert!(
            e.contains(&format!("keys are the instance {instance}'s"))
                && e.contains("is the instance ik-0123456789abcdef's"),
            "{e}"
        );

        // Never over a file that is there.
        let e = write_instance_file(&file, &InstanceFile::generate().unwrap()).unwrap_err();
        assert!(e.to_string().contains("is there already"), "{e}");
    }

    #[test]
    fn nodes_started_at_once_from_a_new_file_make_one_instance() {
        // Rounds of nodes started at once on an empty store: one makes the instance, and every
        // other takes its keys, never refusing the file as another instance's.
        for round in 0..6 {
            let dir = tempfile::tempdir().unwrap();
            let config = dir.path().join("salsa.toml");
            let db = dir.path().join("shared/salsa.db");
            std::fs::write(
                &config,
                format!("[store]\npath = {:?}\n", db.display().to_string()),
            )
            .unwrap();
            drop(Store::open_at(&salsa_control::store::Location::File(db)).unwrap());
            let file = dir.path().join("instance");
            write_instance_file(&file, &InstanceFile::generate().unwrap()).unwrap();
            let barrier = std::sync::Barrier::new(6);
            let started: Vec<_> = std::thread::scope(|s| {
                let handles: Vec<_> = (0..6)
                    .map(|i| {
                        let (dir, config, file, barrier) = (&dir, &config, &file, &barrier);
                        s.spawn(move || {
                            barrier.wait();
                            from_file(&dir.path().join(format!("n{i}")), Some(config), file)
                                .map_err(|e| format!("{e:#}"))
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            let made = started
                .iter()
                .filter(|s| matches!(s, Ok(FromFile::Made(_))))
                .count();
            let joined = started
                .iter()
                .filter(|s| matches!(s, Ok(FromFile::Joined(_))))
                .count();
            assert_eq!((made, joined), (1, 5), "round {round}: {started:?}");
        }
    }

    #[test]
    fn the_instance_s_keys_are_kept_in_a_node_s_state_directory_alone() {
        let dir = tempfile::tempdir().unwrap();
        let node = dir.path().join("node");
        std::fs::create_dir(&node).unwrap();
        // No store yet, then a store no node has started on: the first start publishes.
        for elsewhere in [false, true] {
            check_node_state(&node, elsewhere).unwrap();
        }
        let mut store = Store::open(&node).unwrap();
        for elsewhere in [false, true] {
            check_node_state(&node, elsewhere).unwrap();
        }
        let id = with_instance_key(&node);
        store.instance_key(&id, 10).unwrap();
        for elsewhere in [false, true] {
            check_node_state(&node, elsewhere).unwrap();
        }
        drop(store);

        // A directory that isn't the node's, with the node's store as --config gives it (or its
        // store-path names): no instance key, or another instance's.
        let bare = dir.path().join("bare");
        std::fs::create_dir(&bare).unwrap();
        store::set_store_location(
            &bare,
            Some(&store::Location::File(node.join(store::DB_FILE))),
        )
        .unwrap();
        for elsewhere in [false, true] {
            let e = check_node_state(&bare, elsewhere).unwrap_err().to_string();
            assert!(
                e.contains("isn't a node's state directory of this store's instance")
                    && e.contains("holds no instance key")
                    && e.contains(&id),
                "{e}"
            );
        }
        let other = with_instance_key(&bare);
        let e = check_node_state(&bare, true).unwrap_err().to_string();
        assert!(
            e.contains(&format!("holds the instance key {other}")),
            "{e}"
        );
    }

    /// The dev recipes ran `salsa ca show` on a node's
    /// directory whose store-path named a Postgres not started yet, and it failed connecting.
    #[test]
    fn a_node_s_own_directory_is_taken_with_its_store_away() {
        let dir = tempfile::tempdir().unwrap();
        let node = dir.path().join("node");
        std::fs::create_dir(&node).unwrap();
        with_instance_key(&node);
        let gone = dir.path().join("no-such-socket-dir");
        let url = format!("postgres://salsa@/salsa?host={}", gone.display());
        store::set_store_location(
            &node,
            Some(&store::Location::postgres(&url, None, None).unwrap()),
        )
        .unwrap();
        check_node_state(&node, false).unwrap();
        // Given --config, the store is checked, and away is said so.
        let e = format!("{:#}", check_node_state(&node, true).unwrap_err());
        assert!(e.contains("connecting"), "{e}");
    }

    /// The CLI said the last node drained takes no new session, refused and then drained with
    /// --last, when it goes on opening what reaches it (as the API, the page and the guide say);
    /// and a node only draining was called drained.
    #[test]
    fn drain_says_what_the_last_node_and_a_node_drained_already_do() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let at = salsa_control::store::now_ms() as i64;
        for (name, id) in [("n1", "id-1"), ("n2", "id-2")] {
            let starting = salsa_control::nodes::Starting {
                name: name.into(),
                id: id.into(),
                machine: "m".into(),
                address: format!("127.0.0.1:{}", 8000 + id.len()),
                version: "0.1.0".into(),
                key: salsa_control::nodes::PublicKey {
                    kid: format!("nk-{id}"),
                    public_key: id.as_bytes().to_vec(),
                },
            };
            store.node_start(&starting, at).unwrap();
        }
        let first = drain(&mut store, "n2", false, "cli:1000").unwrap();
        assert!(
            first.starts_with("draining n2: it takes no new session"),
            "{first}"
        );
        let again = drain(&mut store, "n2", false, "cli:1000").unwrap();
        assert!(
            again.starts_with("n2 was drained already") && again.contains("draining or drained"),
            "{again}"
        );
        let last = format!(
            "{:#}",
            drain(&mut store, "n1", false, "cli:1000").unwrap_err()
        );
        assert!(
            last.contains("the last node serving")
                && last.contains("goes on opening new sessions itself until another node serves")
                && last.contains("--last")
                && !last.contains("takes no new session"),
            "{last}"
        );
        // The last node drained with --last says it goes on opening, never
        // that it takes nothing new.
        let last = drain(&mut store, "n1", true, "cli:1000").unwrap();
        assert!(
            last.starts_with("draining n1: no other node serves")
                && last.contains("goes on opening new sessions itself until another one does")
                && !last.contains("takes no new session"),
            "{last}"
        );
        let none = format!(
            "{:#}",
            drain(&mut store, "n9", false, "cli:1000").unwrap_err()
        );
        assert!(none.contains("no node named \"n9\""), "{none}");
        // A node up, serving or draining, is running (never `up`, a state this item renamed).
        let refused = format!("{:#}", remove(&mut store, "n2", false).unwrap_err());
        assert!(refused.starts_with("n2 is running (at "), "{refused}");
        let removed = remove(&mut store, "n2", true).unwrap();
        assert!(
            removed.starts_with("removed n2: it was running"),
            "{removed}"
        );
    }

    #[test]
    fn a_node_s_line_says_gone_and_a_clock_more_than_5_s_off() {
        assert_eq!(clock(&node(false, 0)), "+0.0 s");
        assert_eq!(clock(&node(false, -7_200)), "-7.2 s (more than 5 s off)");
        assert_eq!(ago(16_500), "16 s ago");
        assert_eq!(ago(600_000), "10 min ago");
        let j = node_json(&node(true, 7_000));
        assert_eq!(j["state"], "gone");
        assert_eq!(j["clock_skewed"], true);
        assert_eq!(j["room"]["encode_units"], 40);
        assert_eq!(node_json(&node(false, 0))["state"], "serving");
        assert_eq!(state_words(&node(false, 0)), "serving");
        // A drained node says what still holds it.
        let mut drained = node(false, 0);
        drained.drain = Some(salsa_control::nodes::Drain {
            since_ms: 3_000_000,
            by: "cli:1000".into(),
            carried: Some(0),
        });
        assert_eq!(state_words(&drained), "draining (2 sessions, 1 run)");
        let dj = node_json(&drained);
        assert_eq!(dj["state"], "draining");
        assert_eq!(dj["drained_by"], "cli:1000");
        assert_eq!(dj["holding"], serde_json::json!(["2 sessions", "1 run"]));
        (drained.sessions, drained.runs) = (0, 0);
        assert_eq!(state_words(&drained), "drained");
        assert_eq!(j["key"]["id"], "nk-0011223344556677");
        assert_eq!(j["key"]["public_key"], "-_v7".repeat(10) + "-_s");
    }
}
