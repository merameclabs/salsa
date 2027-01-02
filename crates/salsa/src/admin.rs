//! The admin CLIs over the store: `salsa target` (the inventory),
//! `salsa user` (users and role grants) and `salsa principal` (service principals),
//! `salsa client` (hosted MCP clients), `salsa ca` (the SSH
//! user CA), `salsa secret` (the vault), `salsa template` (field templates), `salsa policy`
//! (the agent policy), `salsa cert` (a private certificate), and the hidden `salsa routes` (the
//! route table).
//!
//! - **The state directory:** `--state-dir`, else `$SALSA_STATE_DIR`, else `salsa serve`'s
//!   default. The first read-write opener creates `salsa.db` there.
//! - **Errors** exit 1 with `salsa target: MESSAGE` (or `salsa user: …`, `salsa principal: …`) on
//!   stderr, and nothing is written. Usage errors keep clap's exit 2.
//! - A change applies to a running server's next request: it reads the store every time.
//! - **Every change is audited** as `cli:UID`, the real uid: a change to
//!   the store commits with its entry, in one transaction; a vault change appends its entry right
//!   after it succeeds. A command that fails appends nothing.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use salsa_control::audit::Event;
use salsa_control::inventory::{Added, Osc52, RdpLogin, RdpLoginInput, TargetInput, TargetKind};
use salsa_control::invitations::NoLink;
use salsa_control::oauth::{cimd, clients};
use salsa_control::policy;
use salsa_control::principals;
use salsa_control::rdp_login::Refusal;
use salsa_control::store::{self, Location, Store};
use salsa_control::validate;
use salsa_ipc::HostTrust;
use salsa_ipc::keys::Precondition;
use serde_json::{Value, json};

#[derive(clap::Args, Debug)]
pub struct CertArgs {
    /// The server's name, the host of its public URL.
    name: String,
    /// Where to write cert.pem, key.pem and ca.pem. Those there for NAME are kept until their last
    /// 30 days.
    #[arg(long, value_name = "DIR")]
    out: PathBuf,
}

/// `salsa cert`.
pub fn cert(args: &CertArgs) -> ExitCode {
    let make = || -> Result<String> {
        // The name a public URL may have, and no port or path with it.
        let url = crate::public_url(&format!("https://{}", args.name)).map_err(|_| {
            anyhow!(
                "{:?} isn't a DNS name such as salsa.home.example",
                args.name
            )
        })?;
        let name = url.trim_start_matches("https://");
        if name.contains(':') {
            return Err(anyhow!(
                "{:?}: give the name alone, with no port",
                args.name
            ));
        }
        let made = salsa_edge::tls::private_cert(&args.out, name, store::now())?;
        let at = |file: &str| args.out.join(file).display().to_string();
        Ok(format!(
            "{} a certificate for {name}, good until {}{}: {} and {}, for [tls]\n\
             Trust {} on each phone and computer that opens Salsa.\nIts SHA-256: {}\n",
            if made.made { "Made" } else { "Kept" },
            store::rfc3339(made.until),
            if made.until > made.info.not_after {
                ", renewed by itself"
            } else {
                ""
            },
            at("cert.pem"),
            at("key.pem"),
            at("ca.pem"),
            made.ca_sha256
        ))
    };
    finish("cert", make())
}

/// `--state-dir` and `--config`.
#[derive(clap::Args, Debug)]
pub struct StateArgs {
    /// salsa serve's state directory, which holds salsa.db (or names the store salsa serve
    /// uses) and the instance's keys/ [default: $SALSA_STATE_DIR, else salsa serve's default].
    #[arg(long, value_name = "DIR")]
    pub state_dir: Option<PathBuf>,
    /// salsa serve's config file: its [store] (path, or url and password_file for Postgres) is
    /// the store this command opens, whatever the state directory names.
    #[arg(long, value_name = "FILE")]
    pub config: Option<PathBuf>,
}

impl StateArgs {
    /// The same options, for a command this one names: each with a space before it.
    fn again(&self) -> String {
        [("--state-dir", &self.state_dir), ("--config", &self.config)]
            .into_iter()
            .filter_map(|(flag, path)| Some(format!(" {flag} {}", path.as_ref()?.display())))
            .collect()
    }

    /// The state directory; with `--config`, its `[store]` made this process's store first.
    pub(crate) fn resolve(&self, default: impl FnOnce() -> Result<PathBuf>) -> Result<PathBuf> {
        if let Some(config) = &self.config {
            use_config_store(config)?;
        }
        let mut fell_back = false;
        let state = crate::cli::state_dir(self.state_dir.as_ref(), || {
            fell_back = true;
            default()
        })?;
        // No one said where, and nothing is there: a command that made a store of its own here
        // would say it did its work, and no server would ever read it.
        if fell_back && self.config.is_none() && !state.exists() {
            new_state(
                &state,
                std::env::var_os("HOME").map(PathBuf::from).as_deref(),
            )?;
        }
        Ok(state)
    }

    /// [`Self::resolve`], for a CLI that keeps the instance's keys in the state directory:
    /// refused when it isn't a node's of the store's instance ([`crate::node::check_node_state`]).
    pub(crate) fn resolve_node(
        &self,
        default: impl FnOnce() -> Result<PathBuf>,
    ) -> Result<PathBuf> {
        let state = self.resolve(default)?;
        crate::node::check_node_state(&state, store::location_given())?;
        Ok(state)
    }
}

/// `--agent-file`: a running server's admin API, from anywhere, in place of the state directory
/// (`salsa target` and `salsa secret`, [`crate::admin_http`]).
#[derive(clap::Args, Debug)]
pub struct RemoteArgs {
    /// Work on a running salsa serve through its admin API, as this agent file's service
    /// principal (the file salsa exec takes: url, principal, key_file and an optional ca_file),
    /// in place of the state directory. The principal needs a role that [admin] roles or [admin]
    /// sysadmin_roles lists (salsa principal add --role admin); the server audits its changes as
    /// it.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["state_dir", "config"])]
    pub agent_file: Option<PathBuf>,
}

/// The default state directory `state` isn't there yet, and no other was named: refused when the
/// quick start's server (README, "Quick start") has one in `home`, whose commands name it; else a
/// line on stderr says that it is new.
fn new_state(state: &Path, home: Option<&Path>) -> Result<()> {
    let quick = home.map(|home| home.join(".salsa/state"));
    if let Some(quick) = quick.filter(|quick| quick.join(store::DB_FILE).exists()) {
        bail!(
            "which server? There is no state directory at {}, salsa serve's default, and the \
             quick start's is {quick}: give --state-dir {quick}, or export SALSA_STATE_DIR={quick}",
            state.display(),
            quick = quick.display()
        );
    }
    eprintln!(
        "salsa: {} is new: if your salsa serve runs with another --state-dir, name it here too, or \
         it never sees this",
        state.display()
    );
    Ok(())
}

/// Makes the `[store]` of the config file `config` this process's store, when it names one.
pub(crate) fn use_config_store(config: &Path) -> Result<()> {
    let settings = salsa_edge::config::load_store(config)?;
    if let Some(location) = settings.location {
        store::use_location(salsa_edge::cluster::absolute(&location)?);
    }
    Ok(())
}

/// Makes the store that `salsa serve` on `state` with `config` opens this process's: the config's
/// `[store]`, or `salsa.db` in `state`, whatever an earlier start recorded there. A config it can't
/// read is left for the server's own refusal.
pub(crate) fn use_serve_store(state: &Path, config: Option<&Path>) {
    let given = config.map_or(Ok(None), |c| {
        salsa_edge::config::load_store(c)?
            .location
            .map(|at| salsa_edge::cluster::absolute(&at))
            .transpose()
    });
    if let Ok(at) = given {
        store::use_location(at.unwrap_or_else(|| Location::File(state.join(store::DB_FILE))));
    }
}

#[derive(clap::Args, Debug)]
pub struct TargetArgs {
    #[command(subcommand)]
    command: TargetCommand,
}

#[derive(clap::Subcommand, Debug)]
enum TargetCommand {
    /// Add a target to the inventory, or replace one with --replace: an SSH host, or with --kind
    /// a VNC or RDP desktop.
    ///
    /// An SSH target's sessions log in with certificates from Salsa's user CA (salsa ca show) for
    /// the principal NAME/USER, which the host lists in its AuthorizedPrincipalsFile. Its host
    /// key is trusted by its pin (--host-key) or by a host CA (--host-ca).
    Add(Box<AddArgs>),
    /// Remove a target from the inventory.
    ///
    /// Running sessions on it end within seconds. A client target's (--client) computer's Salsa
    /// client is told it was removed, deletes its enrolment and stops, within seconds: the sessions
    /// of the ssh targets reached through it (--client-of) end too. Its vault secrets are unbound
    /// from it, so that a new target of its name gets none: one bound to it alone is removed, and
    /// one bound to other targets too stays theirs.
    Remove {
        /// The target's name.
        name: String,
        #[command(flatten)]
        state: StateArgs,
        #[command(flatten)]
        remote: RemoteArgs,
    },
    /// Make a one-time code that enrols a computer's Salsa client as a client target (one added
    /// with --client): `salsa-client enrol URL CODE` on that computer.
    ///
    /// The code lasts an hour; a new one replaces it, and enrolling again shuts out the computer
    /// enrolled before.
    Code {
        /// The client target's name.
        name: String,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Enrolment keys: one key enrols many computers' Salsa clients, each as a
    /// client target of its own in a folder (`salsa-client enrol … --key KEY` on each, a command it prints whole).
    Key {
        #[command(subcommand)]
        command: KeyCommand,
    },
    /// The Salsa clients' updates: whether each computer's client replaces itself with the build
    /// this server offers in [client] downloads, signed with `updates sign`; and each computer's
    /// build, by count.
    Updates {
        #[command(subcommand)]
        command: UpdatesCommand,
    },
    /// List the computers enrolment keys enrolled that wait for an admin (keys made with
    /// --admit): nobody may open them until admitted.
    Waiting {
        /// Print JSON: {"waiting":[…]}, sorted by name.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Admit a computer that waits (salsa target waiting): it and its shell go in its key's
    /// folder, under the folder's grants.
    Admit {
        /// The waiting computer's name, as salsa target waiting lists it.
        name: String,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Refuse a computer that waits: its targets are removed, and its Salsa client is told so,
    /// deletes its enrolment and stops.
    Refuse {
        /// The waiting computer's name, as salsa target waiting lists it.
        name: String,
        #[command(flatten)]
        state: StateArgs,
    },
    /// List the inventory's targets, with their roles and tags.
    List {
        /// Print JSON: {"targets":[…]}, sorted by name. With --agent-file, the admin API's
        /// admin_target_list answer, {"items":[…],"next_cursor":null}, with every page's items.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
        #[command(flatten)]
        remote: RemoteArgs,
    },
}

#[derive(clap::Subcommand, Debug)]
enum UpdatesCommand {
    /// Show whether the clients update, the build that is halted, and the fleet's builds, by
    /// version and count.
    Show {
        /// Print JSON: {"mode", "halted", "builds":[…]}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Choose: off (the default), on, or a share of each system's fleet at a time, as 10%, which a
    /// larger share moves on.
    ///
    /// A new build goes first to two computers, and to the rest once one of them linked on it.
    /// Choosing again lifts a halted build (one a client couldn't take).
    Set {
        /// off, on, or a share: 10%.
        mode: String,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Sign builds in [client] downloads with this instance's client build key, which each
    /// client checks before it takes a build: FILE.sig is written beside each FILE.
    Sign {
        /// The builds: salsa-client-linux-x86_64, salsa-client-windows-x86_64.exe…
        #[arg(required = true)]
        files: Vec<PathBuf>,
        #[command(flatten)]
        state: StateArgs,
    },
}

#[derive(clap::Subcommand, Debug)]
enum KeyCommand {
    /// Make an enrolment key for the folder FOLDER (made if it isn't there), shown once.
    ///
    /// Each computer that enrols with it becomes a client target named from its host name (its
    /// first part, lowercased; a second computer of the same name gets NAME-2, then NAME-3…), and
    /// with a shell, an ssh target NAME-shell through it, in FOLDER under its grants.
    Add(Box<KeyAddArgs>),
    /// List the enrolment keys, the newest first: each one's folder, who made it, and how many
    /// computers it has enrolled.
    List {
        /// Print JSON: {"keys":[…]}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Revoke the enrolment key ID: no computer enrols with it from then on. The computers it
    /// enrolled stay enrolled.
    Revoke {
        /// The key's id, as salsa target key list shows it.
        id: String,
        #[command(flatten)]
        state: StateArgs,
    },
}

#[derive(clap::Args, Debug)]
struct KeyAddArgs {
    /// The folder its computers go in: names joined by /, as --group's.
    folder: String,
    /// What each computer offers: its desktop (through its VNC server, or on Windows its own
    /// screen), its shell (its sshd), or both, from one enrolment.
    #[arg(long, value_parser = salsa_control::client_keys::Offers::NAMES, default_value = "desktop")]
    offers: String,
    /// The user Salsa logs in as to each computer's sshd: required with a shell. Each sshd trusts
    /// Salsa's user CA (salsa ca show) for the principal NAME-shell/USER.
    #[arg(long, value_name = "USER")]
    shell_user: Option<String>,
    /// Each computer waits for an admin (salsa target admit or refuse), and nobody may open it
    /// until then.
    #[arg(long)]
    admit: bool,
    /// The most computers it enrols, 1 to 100000.
    #[arg(long, default_value_t = 100)]
    cap: i64,
    /// The most computers it enrols in a minute, 1 to 10000: the next are refused until the
    /// minute ends (the client waits for it, up to its --wait).
    #[arg(long, default_value_t = 60)]
    per_minute: i64,
    /// How long it lasts: a number and s, m, h or d, up to a year.
    #[arg(long, value_name = "DURATION", default_value = "7d")]
    expires: String,
    #[command(flatten)]
    state: StateArgs,
}

/// `30s`, `10m`, `2h` or `7d`: seconds.
fn duration_s(text: &str) -> Result<i64> {
    let bad = || anyhow!("--expires {text:?}: give a number and s, m, h or d, as 7d");
    let unit = match text.chars().last() {
        Some('s') => 1,
        Some('m') => 60,
        Some('h') => 3600,
        Some('d') => 86_400,
        _ => return Err(bad()),
    };
    let n: i64 = text[..text.len() - 1].parse().map_err(|_| bad())?;
    n.checked_mul(unit).filter(|s| *s > 0).ok_or_else(bad)
}

/// What `salsa target key add` prints: the key, then what it does and the command for each
/// computer.
fn client_key_text(
    made: &salsa_control::client_keys::NewKey,
    input: &salsa_control::client_keys::KeyInput,
    served: Option<&salsa_edge::tls::ServedAt>,
) -> String {
    use salsa_control::client_keys::Offers;
    let key = made.key.as_str();
    let offers = match input.offers {
        Offers::Desktop => "its desktop",
        Offers::Shell => "its shell",
        Offers::Both => {
            "its desktop and its shell (its desktop alone with --ssh off, for a computer with no sshd)"
        }
    };
    let admit = if input.admit {
        "; each waits for an admin (salsa target waiting, then admit or refuse)"
    } else {
        ""
    };
    let mut text = format!(
        "{key}\nThe key {} enrols up to {} computers into {} until {}, {} a minute at most, \
         each offering {offers}{admit}.",
        made.id,
        input.cap,
        input.folder,
        store::rfc3339(made.expires_at),
        input.per_minute,
    );
    match enrol_command(&format!("--key {key}"), served, "Enrolment keys") {
        Ok((command, note)) => {
            text.push_str(&format!(" On each computer, run:\n  {command}\n"));
            if !note.is_empty() {
                text.push_str(&format!("{note}\n"));
            }
        }
        Err(why) => text.push_str(&format!(" {why}\n")),
    }
    if let Some(user) = &input.shell_user {
        text.push_str(&format!(
            "Each computer's sshd trusts Salsa's user CA (salsa ca show) and lists \
             NAME-shell/{user} in its AuthorizedPrincipalsFile: give the client --principals \
             FILE to write that line.\n"
        ));
    }
    text
}

/// What `mode`, a share, says of each system whose `fleet` it allows none of to take a build at
/// a time: at 10%, a system of fewer than ten computers.
fn share_of_none(
    mode: salsa_control::client_updates::Mode,
    fleet: &[salsa_control::client_updates::ClientBuild],
) -> String {
    use salsa_control::client_updates::Mode;
    let Mode::Share(share) = mode else {
        return String::new();
    };
    let mut systems: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for c in fleet {
        *systems.entry(&c.platform).or_default() += 1;
    }
    systems
        .into_iter()
        .filter(|(_, n)| mode.allowed(*n) == 0)
        .map(|(system, n)| {
            format!(
                "{share}% of the {n} {system} computer(s) is none of them: none is offered a \
                 build until a larger share is set\n"
            )
        })
        .collect()
}

fn run_updates(
    command: UpdatesCommand,
    default: impl FnOnce() -> Result<PathBuf>,
) -> Result<String> {
    use salsa_control::client_updates::Mode;
    match command {
        UpdatesCommand::Set { mode, state } => {
            let mode = Mode::parse(&mode)?;
            let mut store = crate::opened::to_write(&state.resolve(default)?)?;
            store.client_updates_set(mode, &cli_actor(), store::now())?;
            let said = match mode {
                Mode::Off => {
                    "the Salsa clients' updates are off: no client is offered a build\n".to_owned()
                }
                Mode::On => "the Salsa clients' updates are on: each linked client takes this \
                             server's build for its system (the one that came with it, or the \
                             signed one in [client] downloads), two first, then the rest, each \
                             once no session of its is open\n"
                    .to_owned(),
                Mode::Share(n) => format!(
                    "the Salsa clients' updates are on for {n}% of each system's fleet: no more \
                     take a new build until a larger share is set\n"
                ),
            };
            Ok(said + &share_of_none(mode, &store.client_builds()?))
        }
        UpdatesCommand::Show { json, state } => {
            let store = crate::opened::to_read(&state.resolve(default)?)?;
            let updates = store.client_updates()?;
            let mut builds: std::collections::BTreeMap<(String, String, String), usize> =
                std::collections::BTreeMap::new();
            for b in store.client_builds()? {
                *builds.entry((b.platform, b.version, b.build)).or_default() += 1;
            }
            let halted = updates.halted.as_ref().map(|h| {
                json!({"build": h.build, "target": h.target, "message": h.message,
                    "at": store::rfc3339(h.at)})
            });
            if json {
                let builds: Vec<Value> = builds
                    .iter()
                    .map(|((platform, version, build), count)| {
                        json!({"platform": platform, "version": version, "build": build,
                            "count": count})
                    })
                    .collect();
                return Ok(format!(
                    "{}\n",
                    json!({"mode": updates.mode.as_string(), "halted": halted,
                        "key": updates.build_key, "builds": builds})
                ));
            }
            let mut out = format!("updates: {}\n", updates.mode.as_string());
            out.push_str(&share_of_none(updates.mode, &store.client_builds()?));
            if let Some(h) = &updates.halted {
                out.push_str(&format!(
                    "halted: {} ({} couldn't take it, {}: {}); set the updates again to lift it\n",
                    h.build,
                    h.target,
                    store::rfc3339(h.at),
                    h.message
                ));
            }
            for ((platform, version, build), count) in &builds {
                out.push_str(&format!("{count}  {platform}  {version}  {build}\n"));
            }
            Ok(out)
        }
        UpdatesCommand::Sign { files, state } => {
            let dir = state.resolve(default)?;
            let instance = salsa_keys::InstanceKey::open(&dir).map_err(|e| anyhow!(e))?;
            let key = salsa_keys::client_build::BuildKey::of(&instance);
            let mut out = String::new();
            for file in &files {
                let name = file
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|n| n.starts_with("salsa-client-") && !n.ends_with(".sig"))
                    .ok_or_else(|| {
                        anyhow!(
                            "{}: a build's file is named salsa-client-SYSTEM-ARCH, as [client] \
                             downloads serves it",
                            file.display()
                        )
                    })?;
                let bytes =
                    std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
                let sha = salsa_keys::client_build::sha256_hex(&bytes);
                let sig = file.with_file_name(format!("{name}.sig"));
                std::fs::write(&sig, format!("{}\n", key.sign(name, &sha)))
                    .with_context(|| format!("writing {}", sig.display()))?;
                out.push_str(&format!("signed {name} ({sha}): {}\n", sig.display()));
            }
            let mut store = crate::opened::to_write(&dir)?;
            store.client_build_key_set(&key.public())?;
            out.push_str(&format!(
                "the clients check it with this instance's client build key, {}\n",
                key.public()
            ));
            Ok(out)
        }
    }
}

fn run_key(command: KeyCommand, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    use salsa_control::client_keys::{KeyInput, Offers};
    match command {
        KeyCommand::Add(add) => {
            let dir = add.state.resolve(default)?;
            let now = store::now();
            let input = KeyInput {
                folder: add.folder,
                offers: Offers::parse(&add.offers).ok_or_else(|| anyhow!("--offers"))?,
                shell_user: add.shell_user,
                admit: add.admit,
                cap: add.cap,
                per_minute: add.per_minute,
                expires_at: now.saturating_add(duration_s(&add.expires)?),
            };
            let mut store = crate::opened::to_write(&dir)?;
            let made = store
                .client_key_make(&input, &cli_actor(), now)?
                .map_err(|why| anyhow!(why))?;
            Ok(client_key_text(
                &made,
                &input,
                salsa_edge::tls::ServedAt::read(&dir).as_ref(),
            ))
        }
        KeyCommand::List { json, state } => {
            let store = crate::opened::to_read(&state.resolve(default)?)?;
            let keys = store.client_keys()?;
            let now = store::now();
            if json {
                let keys: Vec<Value> = keys
                    .iter()
                    .map(|k| {
                        json!({
                            "id": k.id,
                            "folder": k.folder,
                            "offers": k.offers.as_str(),
                            "shell_user": (!k.shell_user.is_empty()).then_some(&k.shell_user),
                            "admit": k.admit,
                            "cap": k.cap,
                            "per_minute": k.per_minute,
                            "enrolled": k.enrolled,
                            "made_by": k.made_by,
                            "made_at": store::rfc3339(k.made_at),
                            "expires_at": store::rfc3339(k.expires_at),
                            "revoked_at": k.revoked_at.map(store::rfc3339),
                            "live": k.live(now),
                        })
                    })
                    .collect();
                return Ok(format!("{}\n", json!({ "keys": keys })));
            }
            let mut out = String::new();
            for k in &keys {
                let state = match k.revoked_at {
                    Some(at) => format!("revoked {}", store::rfc3339(at)),
                    None if k.expires_at <= now => "ended".to_owned(),
                    None if k.enrolled >= k.cap => "full".to_owned(),
                    None => format!("until {}", store::rfc3339(k.expires_at)),
                };
                out.push_str(&format!(
                    "{}  {}  {}  {}/{} enrolled  {}  made by {}{}\n",
                    k.id,
                    k.folder,
                    k.offers.as_str(),
                    k.enrolled,
                    k.cap,
                    state,
                    k.made_by,
                    if k.admit { "  admit" } else { "" },
                ));
            }
            Ok(out)
        }
        KeyCommand::Revoke { id, state } => {
            let mut store = crate::opened::to_write(&state.resolve(default)?)?;
            match store.client_key_revoke(&id, &cli_actor(), store::now())? {
                None => Err(anyhow!("no enrolment key {id} (salsa target key list)")),
                Some(false) => Ok(format!("{id} was revoked already\n")),
                Some(true) => Ok(format!(
                    "revoked {id}: no computer enrols with it now; those it enrolled stay\n"
                )),
            }
        }
    }
}

#[derive(clap::Args, Debug)]
#[command(group(clap::ArgGroup::new("trust").args(["host_key", "host_ca"])))]
struct AddArgs {
    /// The target's name: ^[a-z0-9][a-z0-9-]{0,62}$, not starting sbx- (agents' sandbox targets).
    name: String,
    /// What the target serves: SSH, a VNC desktop (which takes --host and --port or --url, and
    /// --user, --password-ref, --cert-sha256 or --cert-ca, --role and --tag), or an RDP desktop (which takes --host, --port,
    /// --user, --password-ref, --cert-sha256, --role and --tag; its usual port is 3389). An ssh or vnc target may be reached over WebSocket (--url, --header, --cert-sha256).
    #[arg(long, value_enum, default_value_t = KindArg::Ssh)]
    kind: KindArg,
    /// The SSH, VNC or RDP server's host name or address. Required, with --port, unless --url is
    /// given.
    #[arg(long, value_name = "HOST")]
    host: Option<String>,
    /// The server's port, 1 to 65535: usually 22 for SSH, 5900 for VNC and 3389 for RDP. Required
    /// with --host.
    #[arg(long, value_name = "PORT", allow_negative_numbers = true)]
    port: Option<i64>,
    /// An ssh or vnc target reached over WebSocket, in place of --host and --port:
    /// wss://HOST[:PORT]/PATH, SSH or RFB in binary WebSocket messages, as websocat and websockify
    /// serve them (E2B's sandboxes, for one). Salsa's dialer dials HOST and PORT (443 by default).
    /// A Proxmox VE guest's console is one:
    /// wss://HOST:8006/api2/json/nodes/NODE/qemu/VMID/vncwebsocket with --kind vnc is a VM's
    /// screen, and …/lxc/VMID/vncwebsocket with --kind ssh a container's terminal (which has no
    /// SSH: no --user and no host key), each with --header Authorization=REF, whose secret holds
    /// an API token, PVEAPIToken=USER@REALM!TOKENID=SECRET.
    #[arg(long, value_name = "URL")]
    url: Option<String>,
    /// A header the --url target's WebSocket upgrade sends, such as E2B's
    /// e2b-traffic-access-token: NAME=SECRET_REF, its value the vault secret SECRET_REF bound to
    /// this target (salsa secret set SECRET_REF --target followed by this target's name). Repeat
    /// it for more (at most 8).
    #[arg(long = "header", value_name = "NAME=SECRET_REF")]
    headers: Vec<String>,
    /// A vnc target reached through the Salsa client on the computer itself, which dials out to
    /// Salsa (no inbound port), in place of --host and --port or --url. Enrol the computer with
    /// the code `salsa target code NAME` makes.
    #[arg(long)]
    client: bool,
    /// An ssh target reached through the Salsa client of the client target NAME (a vnc target
    /// added with --client), in place of --host and --port or --url: that computer's client
    /// relays its own sshd (salsa-client's --ssh, 127.0.0.1:22 by default) over the same link.
    /// Trusted by its host key's pin (--host-key), which `ssh-keygen -lf
    /// /etc/ssh/ssh_host_ed25519_key.pub` prints on the computer. Removing NAME, or giving it an
    /// address, ends its sessions too.
    #[arg(long, value_name = "NAME")]
    client_of: Option<String>,
    /// The SSH user: 1–255 bytes, with no whitespace or control character. Required for ssh.
    /// An rdp target's user, required unless --credentials prompt: USER, DOMAIN\USER or
    /// USER@DOMAIN, 1–256 bytes.
    /// A vnc target's, optional: the macOS account Apple Remote Desktop authentication (Screen
    /// Sharing) logs in as, with --password-ref's password; 1–63 bytes.
    #[arg(long, value_name = "USER")]
    user: Option<String>,
    /// The host key's pin, as `ssh-keygen -lf` prints it.
    #[arg(long, value_name = "SHA256:…")]
    host_key: Option<String>,
    /// A file holding the host CA's public key, or - for stdin: the host presents a host
    /// certificate it signed, whose principals must include the target's host: --host, or a
    /// --url target's HOST.
    #[arg(long, value_name = "FILE")]
    host_ca: Option<PathBuf>,
    /// The sshd's MaxSessions, for agent sessions: 2–256 [default: 10].
    #[arg(long, value_name = "N", allow_negative_numbers = true)]
    max_sessions: Option<i64>,
    /// The target's sudo, an absolute path [default: /usr/bin/sudo].
    #[arg(long, value_name = "PATH")]
    sudo_path: Option<String>,
    /// The vault secret that holds the target account's password (salsa secret set NAME --target
    /// TARGET): sessions log in with it when the target asks for a password after the
    /// certificate. A vnc target's VNC password, of which only the first 8 bytes count. An rdp
    /// target's password, required unless --credentials prompt: --auth's login takes it.
    /// ^[a-z0-9][a-z0-9._-]{0,62}$.
    #[arg(long, value_name = "NAME")]
    password_ref: Option<String>,
    /// Whether programs may write the browser's clipboard (OSC 52) [default: deny].
    #[arg(long, value_enum)]
    osc52: Option<Osc52Arg>,
    /// A link scheme that reaches the browser (OSC 8); repeat it for more. Given once or more,
    /// it replaces the default list, http and https.
    #[arg(long = "osc8-scheme", value_name = "SCHEME")]
    osc8_schemes: Vec<String>,
    /// A role that may use the target; repeat it for more. A target with no roles is no one's.
    #[arg(long = "role", value_name = "ROLE")]
    roles: Vec<String>,
    /// A tag the agent policy reads, such as prod (salsa policy schema); repeat it for more (at
    /// most 16). ^[a-z0-9][a-z0-9-]{0,62}$.
    #[arg(long = "tag", value_name = "TAG")]
    tags: Vec<String>,
    /// The folder the target is in, made if it isn't there: folder names joined by /, such as
    /// floor-3/east, each ^[a-z0-9][a-z0-9-]{0,62}$, at most 8 deep. The roles granted on the
    /// folder, and on the folders above it, may use the target as its own --role may.
    #[arg(long, value_name = "PATH")]
    group: Option<String>,
    /// An rdp target's pin, required: the SHA-256 of its server's TLS certificate (of its DER), 64
    /// hex digits, optionally colon-separated as FreeRDP prints it. A vnc target's, optional: its
    /// VNC server's, which then speaks VeNCrypt's X.509 TLS or isn't connected to. A --url
    /// target's, optional: its WebSocket server's certificate; without it, the web PKI and the
    /// URL's host name.
    #[arg(long, value_name = "HEX")]
    cert_sha256: Option<String>,
    /// A vnc target's CA, in place of --cert-sha256: a file holding the PEM certificate of the CA
    /// that signed its VNC server's certificate for --host (as a DNS name or an IP address the
    /// certificate carries), or - for stdin, or webpki for the web PKI's roots. The server then
    /// speaks VeNCrypt's X.509 TLS or isn't connected to, and a renewed certificate from the same
    /// CA needs no change here.
    #[arg(long, value_name = "FILE", conflicts_with = "cert_sha256")]
    cert_ca: Option<PathBuf>,
    /// A vnc or rdp target's clipboard: which directions carry it (text, and the formats
    /// --clipboard-formats lets cross) [default: both].
    #[arg(long, value_name = "POLICY", value_parser = salsa_ipc::ClipboardPolicy::MODES)]
    clipboard: Option<String>,
    /// The most UTF-8 bytes of one clipboard transfer's text, and of its HTML, for a vnc or rdp
    /// target: 1–1048576 [default: 1048576]. One over it is left out, and the rest crosses.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(i64).range(1..=i64::from(salsa_ipc::MAX_CLIPBOARD_TEXT)))]
    clipboard_max_bytes: Option<i64>,
    /// The formats a vnc or rdp target's clipboard carries: text, and html and image if they
    /// cross too [default: text-html-image].
    #[arg(long, value_name = "FORMATS", value_parser = salsa_ipc::ClipboardPolicy::FORMAT_SETS)]
    clipboard_formats: Option<String>,
    /// The most bytes of one clipboard image (a PNG), for a vnc or rdp target: 1–8388608
    /// [default: 8388608]. One over it is left out, and the rest crosses.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(i64).range(1..=i64::from(salsa_ipc::MAX_CLIPBOARD_IMAGE)))]
    clipboard_max_image_bytes: Option<i64>,
    /// Which directions people may move files in, in this target's sessions: both, upload,
    /// download or off [default: both; for a vnc or rdp target, the directions of --clipboard].
    #[arg(long, value_name = "MODE", value_parser = salsa_control::inventory::Files::MODES)]
    files: Option<String>,
    /// The files connection of a vnc or rdp target: an ssh target of this inventory (the same
    /// computer's, as a rule) whose SFTP lists its folders and moves its files. Whoever may use
    /// this target moves files there as that target's login, with no right to open it, in the
    /// directions that --files of both targets allows.
    #[arg(long, value_name = "TARGET")]
    files_via: Option<String>,
    /// An rdp target's class: full, or lean, where a person's passthrough session runs its
    /// adapter alone, with no salsa frame, and only its opener views it [default: full].
    #[arg(long, value_name = "CLASS", value_parser = salsa_control::inventory::RdpClass::NAMES)]
    class: Option<String>,
    /// An rdp target's sound: on, or off, where no session takes the host's sound, whatever the
    /// person's Mute (Guacamole's disable-audio) [default: on].
    #[arg(long, value_name = "AUDIO", value_parser = salsa_control::inventory::RdpAudio::NAMES)]
    audio: Option<String>,
    /// An rdp target that is an RDS farm's connection broker: a session host its redirect may
    /// send a session to, as HOST[:PORT]=SHA256, the host's DNS name (as the broker names it) and
    /// its own certificate's SHA-256, the port the target's without one. Repeat it for each; a
    /// redirect to any other host, or to an address, ends the session.
    #[arg(long = "session-host", value_name = "HOST[:PORT]=SHA256")]
    session_hosts: Vec<String>,
    /// How an rdp target logs in: kerberos, or ntlm by opt-in (never a fallback), or tls for a
    /// host without NLA such as xrdp (TLS alone, the account sent once the pin matched)
    /// [default: kerberos].
    #[arg(long, value_name = "kerberos|ntlm|tls")]
    auth: Option<String>,
    /// A kerberos target's realm, required: 1–255 letters, digits, dots and hyphens; stored
    /// uppercased.
    #[arg(long, value_name = "REALM")]
    realm: Option<String>,
    /// A kerberos target's KDC, required: tcp://HOST[:PORT] (port 88 by default), or a KDC proxy
    /// (MS-KKDCP) at https://HOST[:PORT]/PATH. Salsa's dialer reaches it under the destination
    /// policy.
    #[arg(long, value_name = "URL")]
    kdc: Option<String>,
    /// The KDC proxy's pin, required with an https --kdc: the SHA-256 of its TLS certificate, as
    /// --cert-sha256 takes it.
    #[arg(long, value_name = "HEX")]
    kdc_cert_sha256: Option<String>,
    /// A kerberos target's service host, for its principal TERMSRV/NAME: a DNS name [default:
    /// --host]. Required when --host is an address.
    #[arg(long, value_name = "NAME")]
    spn_host: Option<String>,
    /// Whose credentials an rdp target logs in with: the vault's (--user and --password-ref), or
    /// prompt, the person who opens it types their own account (agents can't open it) [default:
    /// vault].
    #[arg(long, value_name = "vault|prompt")]
    credentials: Option<String>,
    /// What an rdp target's host receives: restricted-admin (no password; the account must be an
    /// administrator there) or delegate (the password, for single sign-on in the session)
    /// [default: restricted-admin for vaulted kerberos accounts, delegate otherwise].
    #[arg(long, value_name = "delegate|restricted-admin")]
    logon: Option<String>,
    /// Replace every field, the roles, the tags and the folder of a target with this name. A
    /// client target (--client) replaced by one with an address is no longer its client's: its
    /// open sessions end, and its computer's Salsa client stops.
    #[arg(long)]
    replace: bool,
    #[command(flatten)]
    state: StateArgs,
    #[command(flatten)]
    remote: RemoteArgs,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum KindArg {
    Ssh,
    Vnc,
    Rdp,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum Osc52Arg {
    Deny,
    AllowWrite,
}

#[derive(clap::Args, Debug)]
pub struct UserArgs {
    #[command(subcommand)]
    command: UserCommand,
}

#[derive(clap::Subcommand, Debug)]
enum UserCommand {
    /// Grant roles to whoever signs in with this verified email.
    Grant {
        /// The person's email.
        email: String,
        /// The roles to grant, one or more.
        #[arg(required = true, value_name = "ROLE")]
        roles: Vec<String>,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Revoke roles from an email.
    ///
    /// Running sessions on a target the email's roles no longer let it use end within seconds.
    Revoke {
        /// The person's email.
        email: String,
        /// The roles to revoke, one or more.
        #[arg(required = true, value_name = "ROLE")]
        roles: Vec<String>,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Make a link that adds a passkey to a local account and signs its person in, once, within a
    /// day: for passkeys that no longer work, since the server's name changed (passkeys are bound
    /// to it) or the device is lost.
    ///
    /// The account keeps its roles and all it has. Whoever opens the link is signed in as them:
    /// give it to nobody else.
    Link {
        /// Whose [default: the first admin, made at first run].
        email: Option<String>,
        /// The URL browsers use, as salsa serve's.
        #[arg(long, value_name = "URL", env = "SALSA_PUBLIC_URL")]
        public_url: String,
        #[command(flatten)]
        state: StateArgs,
    },
    /// List the users who have signed in, and every grant.
    List {
        /// Print JSON: {"users":[…],"grants":[…]}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
}

#[derive(clap::Args, Debug)]
pub struct PrincipalArgs {
    #[command(subcommand)]
    command: PrincipalCommand,
}

#[derive(clap::Subcommand, Debug)]
enum PrincipalCommand {
    /// Make a P-256 key in FILE (PKCS#8 PEM, mode 0600), or read the one there, and print its
    /// public JWK as one line, for salsa principal add --jwk.
    Keygen {
        /// The key file. An existing one must not be readable or writable by others.
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },
    /// Register a service principal: an agent that authenticates with its key (private_key_jwt
    /// and DPoP) and may use the targets that have one of its roles.
    Add {
        /// Its name, the client_id its agent file names: ^[a-z0-9][a-z0-9-]{0,62}$.
        name: String,
        /// Its public key: a file holding the JWK salsa principal keygen printed, or - for stdin.
        #[arg(long, value_name = "FILE")]
        jwk: PathBuf,
        /// A role whose targets it may use; repeat it for more.
        #[arg(long = "role", value_name = "ROLE")]
        roles: Vec<String>,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Remove a service principal: its tokens are refused from their next request.
    Remove {
        /// The service principal's name.
        name: String,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Give a service principal roles, beside those it has.
    Grant {
        /// The service principal's name.
        name: String,
        /// The roles to give it, one or more.
        #[arg(required = true, value_name = "ROLE")]
        roles: Vec<String>,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Take roles from a service principal.
    ///
    /// Its sessions on a target its other roles don't let it use end within seconds.
    Revoke {
        /// The service principal's name.
        name: String,
        /// The roles to take from it, one or more.
        #[arg(required = true, value_name = "ROLE")]
        roles: Vec<String>,
        #[command(flatten)]
        state: StateArgs,
    },
    /// What a service principal still needs to work on a target, and to give Salsa's agents tasks
    /// there: the principal, the target, a role they share, and an LLM provider, each ok or
    /// missing, with what to do.
    ///
    /// Exits 1 when one is missing. It changes nothing.
    Check {
        /// The service principal's name.
        name: String,
        /// The target it is to work on.
        #[arg(long, value_name = "TARGET")]
        target: String,
        /// The LLM provider its tasks name [default: any it may use].
        #[arg(long, value_name = "PROVIDER")]
        provider: Option<String>,
        #[command(flatten)]
        state: StateArgs,
    },
    /// List the service principals, with their roles and key thumbprints.
    List {
        /// Print JSON: {"principals":[…]}, sorted by name.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
}

#[derive(clap::Args, Debug)]
pub struct ClientArgs {
    #[command(subcommand)]
    command: ClientCommand,
}

#[derive(clap::Subcommand, Debug)]
enum ClientCommand {
    /// Pre-register a hosted MCP client: a public client (no secret) whose client_id is NAME, for
    /// an app that can't register through a Client ID Metadata Document.
    ///
    /// Users still consent to it in their browser.
    Add {
        /// Its client_id, which the app sends: ^[a-z0-9][a-z0-9-]{0,62}$.
        name: String,
        /// Where the app receives its code: https, or http on localhost, 127.0.0.1 or [::1]
        /// (whose port the request may change); repeat it for more (at most 10).
        #[arg(long = "redirect-uri", value_name = "URI", required = true)]
        redirect_uris: Vec<String>,
        /// The name the consent page shows: 1–100 characters [default: NAME].
        #[arg(long, value_name = "TEXT")]
        display_name: Option<String>,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Remove a client, registered or CIMD, by its client_id (a name or a URL), and revoke every
    /// grant users gave it: its tokens are refused from their next request.
    ///
    /// A CIMD client can come back with a new consent.
    Remove {
        /// The client's client_id: a name or a URL, as salsa client list shows it.
        client_id: String,
        #[command(flatten)]
        state: StateArgs,
    },
    /// List the clients, registered and CIMD, with how many users have granted each.
    List {
        /// Print JSON: {"clients":[…]}, sorted by client_id.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
}

#[derive(clap::Args, Debug)]
pub struct CaArgs {
    #[command(subcommand)]
    command: CaCommand,
}

#[derive(clap::Subcommand, Debug)]
enum CaCommand {
    /// Print Salsa's SSH user CA, which targets trust in TrustedUserCAKeys. It is created on
    /// first use.
    Show {
        /// Print JSON: {"public_key","fingerprint"}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
}

#[derive(clap::Args, Debug)]
pub struct SecretArgs {
    #[command(subcommand)]
    command: SecretCommand,
}

#[derive(clap::Subcommand, Debug)]
enum SecretCommand {
    /// Put a secret in the vault, bound to the targets it may be sent to.
    ///
    /// The value is read from stdin, and only from there: typed with echo off at a terminal, else
    /// stdin to its end, without one final newline. It is 8–1024 bytes of UTF-8, with no NUL, CR or
    /// LF; 1–1024 when each target is a vnc or rdp target already, whose password (a Mac account's)
    /// may be short.
    Set {
        /// The secret's name, which a target's password_ref or a job's sudo_secret_ref gives:
        /// ^[a-z0-9][a-z0-9._-]{0,62}$.
        name: String,
        /// A target the secret may be sent to; repeat it for more (at most 64).
        #[arg(long = "target", value_name = "TARGET", required = true)]
        targets: Vec<String>,
        /// Replace the value and the targets of a secret with this name.
        #[arg(long)]
        replace: bool,
        /// Let an agent type it into a desktop (act's type_secret), once a person confirms
        /// each time: only a secret that is changed after use, such as a one-time password,
        /// since what is typed can be shown on the screen. Each value is typed once; setting a
        /// new value (with --typeable again) lets it be typed once more. No control characters.
        /// Not with --agent-file: the admin API sets no typeable secret.
        #[arg(long, conflicts_with = "agent_file")]
        typeable: bool,
        #[command(flatten)]
        state: StateArgs,
        #[command(flatten)]
        remote: RemoteArgs,
    },
    /// List the vault's secrets: their names, targets and when they were set, never their
    /// values.
    List {
        /// Print JSON: {"secrets":[{"name","targets","updated_at","typeable","typed_at"}]},
        /// sorted by name; typed_at is when a typeable secret's value was typed, else null. With
        /// --agent-file, the admin API's admin_secret_list answer,
        /// {"items":[{"name","targets","updated_at","etag"}],"next_cursor":null}, every page's.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
        #[command(flatten)]
        remote: RemoteArgs,
    },
    /// Remove a secret from the vault. Sessions that hold it keep it until they end.
    Remove {
        /// The secret's name.
        name: String,
        #[command(flatten)]
        state: StateArgs,
        #[command(flatten)]
        remote: RemoteArgs,
    },
}

#[derive(clap::Args, Debug)]
pub struct TemplateArgs {
    #[command(subcommand)]
    command: TemplateCommand,
}

#[derive(clap::Subcommand, Debug)]
enum TemplateCommand {
    /// List a target's field templates: their names and when they were registered (the field
    /// and the screen are sealed with the instance's key: the app and the admin API show them).
    List {
        /// The target's name.
        target: String,
        /// Print JSON: {"templates":[{"name","created_at"}]}, sorted by name.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Remove a target's field template: the agent's type_secret into its field asks a person
    /// again, or is refused, as the policy says.
    Remove {
        /// The target's name.
        target: String,
        /// The template's name, as salsa template list shows it.
        name: String,
        #[command(flatten)]
        state: StateArgs,
    },
}

#[derive(clap::Args, Debug)]
pub struct PolicyArgs {
    #[command(subcommand)]
    command: PolicyCommand,
}

#[derive(clap::Subcommand, Debug)]
enum PolicyCommand {
    /// Print the Cedar schema policies are written against: the agent, the target and the call
    /// each action is decided on.
    Schema {
        /// Accepted as every admin CLI's; the schema is the build's.
        #[command(flatten)]
        state: StateArgs,
    },
    /// Print the policy in force, byte for byte: the newest version salsa policy set stored, else
    /// the built-in one (version 0).
    Show {
        /// Print the built-in policy instead.
        #[arg(long)]
        built_in: bool,
        /// Print JSON: {"version","sha256","source","set_at","set_by","policies","text"}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Check a policy file, or - for stdin, without storing it: Cedar policies that validate
    /// against the schema, @hold("confirm"), @hold("grace") (with @grace, 1s to 30s) and
    /// @require_observer only on permits, no template, no two policies with one @id, at most
    /// 65536 bytes.
    Check {
        /// The policy file, or - for stdin.
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// Accepted as every admin CLI's; checking stores nothing.
        #[command(flatten)]
        state: StateArgs,
    },
    /// Check a policy file, or - for stdin, and store it as the next version: the policy in force
    /// from the next decision, without a restart.
    Set {
        /// The policy file, or - for stdin.
        #[arg(value_name = "FILE")]
        file: PathBuf,
        #[command(flatten)]
        state: StateArgs,
    },
}

#[derive(clap::Args, Debug)]
pub struct RoutesArgs {
    /// Dev mode's table.
    #[arg(long)]
    dev: bool,
    /// Print JSON: {"routes":[{"method","path","access"}]}.
    #[arg(long)]
    json: bool,
}

/// Who this process's changes are audited as: `cli:UID`, its real uid.
pub(crate) fn cli_actor() -> String {
    salsa_control::audit::cli_actor(nix::unistd::getuid().as_raw())
}

/// The store in `state`, its changes audited as this process's actor.
fn audited(state: &std::path::Path) -> Result<Store> {
    Ok(crate::opened::to_write(state)?.audited_as(cli_actor()))
}

/// Appends an entry for a change outside the store (the vault), which has just succeeded.
pub(crate) fn audit_now(state: &std::path::Path, subject: &str, event: &Event) -> Result<()> {
    crate::opened::to_write(state)?
        .audit_append(&cli_actor(), subject, event, store::now())
        .context("the audit log")?;
    Ok(())
}

/// Prints `out` and exits 0, or prints `salsa WHAT: MESSAGE` and exits 1.
pub(crate) fn finish(what: &str, result: Result<String>) -> ExitCode {
    match result {
        Ok(out) => {
            let mut stdout = std::io::stdout().lock();
            if stdout.write_all(out.as_bytes()).is_err() {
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

/// `salsa target list`'s columns.
pub(crate) const TARGET_COLUMNS: [&str; 7] = [
    "NAME",
    "ADDRESS",
    "USER",
    "PRINCIPAL",
    "ROLES",
    "TAGS",
    "SOURCE",
];

/// A name a target of the inventory may have: not an agent's sandbox's.
pub(crate) fn admin_target_name(name: &str) -> bool {
    validate::valid_name(name) && !name.starts_with(salsa_control::inventory::SANDBOX_PREFIX)
}

/// `salsa target`.
pub fn target(args: TargetArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    // An ssh target's --user and host trust are usage errors when missing (exit 2),
    // as clap's own are, and so are an rdp target's --user, --password-ref and --cert-sha256;
    // a vnc target takes none of them.
    if let TargetCommand::Add(add) = &args.command {
        // A prompt target takes neither --user nor --password-ref: its checks refuse
        // them.
        let vault = add.credentials.as_deref() != Some("prompt");
        // A Proxmox console's terminal has no SSH: its checks refuse an SSH account's flags. A
        // URL in the Proxmox API that isn't quite a console's is refused by them too, naming the
        // URL, before an SSH flag is asked for.
        let console = add
            .url
            .as_deref()
            .and_then(|url| salsa_ipc::ws::parse_wss(url).ok())
            .is_some_and(|url| !matches!(salsa_ipc::ws::ProxmoxConsole::of_target(&url), Ok(None)));
        let missing = match add.kind {
            KindArg::Ssh if console => None,
            KindArg::Ssh if add.user.is_none() => Some("--user <USER>"),
            KindArg::Rdp if vault && add.user.is_none() => Some("--user <USER>"),
            KindArg::Ssh if add.host_key.is_none() && add.host_ca.is_none() => {
                Some("<--host-key <SHA256:…>|--host-ca <FILE>>")
            }
            KindArg::Rdp if vault && add.password_ref.is_none() => Some("--password-ref <NAME>"),
            KindArg::Rdp if add.cert_sha256.is_none() => Some("--cert-sha256 <HEX>"),
            _ => None,
        };
        if let Some(missing) = missing {
            clap::Error::raw(
                clap::error::ErrorKind::MissingRequiredArgument,
                format!("the following required arguments were not provided:\n  {missing}\n"),
            )
            .exit();
        }
    }
    match run_target(args, default) {
        // A required login field missing: a usage error, as clap's are.
        Err(e) if e.downcast_ref::<Refusal>().is_some_and(|r| r.usage) => {
            eprintln!("salsa target: {e}");
            ExitCode::from(2)
        }
        result => finish("target", result),
    }
}

/// `salsa-client enrol` with `credential` (a code, or `--key KEY`), whole, as the app shows it: with
/// the address and the pin the server wrote down in its state directory (`served`), and what to
/// know of that address. An error, a sentence, where the address can't enrol a computer, or none is
/// written down; `in_app` is where the app shows the command.
fn enrol_command(
    credential: &str,
    served: Option<&salsa_edge::tls::ServedAt>,
    in_app: &str,
) -> Result<(String, &'static str), String> {
    let Some(at) = served else {
        return Err(format!(
            "The server's own address isn't known here: a server writes it down in this state \
             directory as it starts, and none has. Start it once and ask again, or do this in the \
             app ({in_app}), which shows the whole command."
        ));
    };
    if !at.url.starts_with("https://") {
        return Err(format!(
            "But this server is at {}, which only this machine reaches, and a Salsa client \
             connects to an https address: give the server a name and a certificate first (the \
             operator's guide, \"From the quick start to your other computers\").",
            at.url
        ));
    }
    let url = at.url.trim_end_matches('/');
    let mut command = format!("./salsa-client enrol {url} {credential}");
    if let Some(pin) = &at.pin {
        command.push_str(&format!(" --pin {pin}"));
    }
    let host = url.trim_start_matches("https://");
    let here = ["localhost", "127.0.0.1", "[::1]"].iter().any(|name| {
        let port = host.strip_prefix(name);
        port.is_some_and(|port| port.is_empty() || port.starts_with(':'))
    });
    let note = if here {
        "That address is this machine alone: no other computer reaches the server there."
    } else {
        ""
    };
    Ok((command, note))
}

/// What `salsa target code` prints: the code, then the command that enrols the computer.
fn client_code_text(
    name: &str,
    code: &str,
    until: &str,
    served: Option<&salsa_edge::tls::ServedAt>,
) -> String {
    let head = format!("{code}\nIt enrols {name} until {until}.");
    match enrol_command(code, served, &format!("Connections, {name}")) {
        Ok((command, "")) => format!("{head} On the computer, run:\n  {command}\n"),
        Ok((command, note)) => format!("{head} On the computer, run:\n  {command}\n{note}\n"),
        Err(why) => format!("{head} {why}\n"),
    }
}

/// What `salsa target remove`, and `add --replace` with an address, add for a client target:
/// unlike any other target's, its open sessions end with its client's link.
pub(crate) fn client_stops_text(name: &str, how: &str) -> String {
    format!(
        "{name} was a client target, now {how}: its open sessions end, and its computer's Salsa \
         client is told so, deletes its enrolment and stops, within seconds, ending the sessions of \
         the ssh targets reached through it (--client-of) too. Enrolling a computer again takes a \
         client target and a new code (salsa target code).\n"
    )
}

fn run_target(args: TargetArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    match args.command {
        TargetCommand::Add(add) => {
            let (replace, remote) = (add.replace, add.remote.agent_file.clone());
            if let Some(file) = remote {
                return crate::admin_http::target_add(&file, &target_entry(*add)?, replace);
            }
            let state = add.state.resolve(default)?;
            let entry = target_entry(*add)?;
            let mut store = audited(&state)?;
            let name = entry.target.name.clone();
            // A client target given an address loses its client.
            let was_client = replace && store.client_state(&name, store::now())?.is_some();
            let added = store.add_target(&entry, replace, store::now())?;
            Ok(match added {
                Added::Added => format!("added target {name}\n"),
                Added::Replaced if was_client && !entry.target.enrolled_client() => {
                    format!(
                        "replaced target {name}\n{}",
                        client_stops_text(&name, "given an address")
                    )
                }
                Added::Replaced => format!("replaced target {name}\n"),
            })
        }
        TargetCommand::Key { command } => run_key(command, default),
        TargetCommand::Updates { command } => run_updates(command, default),
        TargetCommand::Waiting { json, state } => {
            let store = crate::opened::to_read(&state.resolve(default)?)?;
            let waiting = store.waiting_clients()?;
            if json {
                let waiting: Vec<Value> = waiting
                    .iter()
                    .map(|w| {
                        json!({
                            "name": w.target,
                            "shell": w.shell,
                            "hostname": w.hostname,
                            "key": w.key,
                            "folder": w.folder,
                            "enrolled_at": store::rfc3339(w.enrolled_at),
                        })
                    })
                    .collect();
                return Ok(format!("{}\n", json!({ "waiting": waiting })));
            }
            if waiting.is_empty() {
                return Ok("no computer waits for an admin\n".into());
            }
            Ok(waiting
                .iter()
                .map(|w| {
                    format!(
                        "{}  {}  {}  {}  {}\n",
                        w.target,
                        w.hostname,
                        w.key,
                        w.folder.as_deref().unwrap_or("-"),
                        store::rfc3339(w.enrolled_at)
                    )
                })
                .collect())
        }
        TargetCommand::Admit { name, state } => {
            let mut store = crate::opened::to_write(&state.resolve(default)?)?;
            if !store.client_admit(&name, &cli_actor(), store::now())? {
                return Err(anyhow!(
                    "no computer named {name} waits (salsa target waiting)"
                ));
            }
            Ok(format!("admitted {name}\n"))
        }
        TargetCommand::Refuse { name, state } => {
            let mut store = crate::opened::to_write(&state.resolve(default)?)?;
            if !store.client_refuse(&name, &cli_actor(), store::now())? {
                return Err(anyhow!(
                    "no computer named {name} waits (salsa target waiting)"
                ));
            }
            Ok(format!(
                "refused {name}: its targets are removed, and its Salsa client stops\n"
            ))
        }
        TargetCommand::Code { name, state } => {
            let dir = state.resolve(default)?;
            let mut store = crate::opened::to_write(&dir)?;
            let Some(made) = store.client_code(&name, &cli_actor(), store::now())? else {
                return Err(anyhow!(
                    "no client target named {name}: add one with salsa target add {name} --kind \
                     vnc --client"
                ));
            };
            Ok(client_code_text(
                &name,
                made.code.display().as_str(),
                &store::rfc3339(made.expires_at),
                salsa_edge::tls::ServedAt::read(&dir).as_ref(),
            ))
        }
        TargetCommand::Remove {
            name,
            remote: RemoteArgs {
                agent_file: Some(file),
            },
            ..
        } => crate::admin_http::target_remove(&file, &name),
        TargetCommand::Remove { name, state, .. } => {
            // The vault is a node's: its secrets bound to the target are unbound with it.
            let state = state.resolve_node(default)?;
            let mut store = audited(&state)?;
            let was_client = store.client_state(&name, store::now())?.is_some();
            // A state directory with no vault yet has no secret to unbind, and isn't given one.
            let has_vault = state
                .join(salsa_keys::store::KEYS_DIR)
                .join(salsa_keys::vault::VAULT_DIR)
                .exists();
            let _locked = has_vault
                .then(|| crate::node::lock_vault(&state))
                .transpose()?;
            let unbind = || {
                if !has_vault {
                    return Ok(Default::default());
                }
                let at = salsa_keys::vault::rfc3339_ms(store::now_ms() as i64);
                salsa_keys::FileSecretStore::open(&state)
                    .and_then(|vault| vault.unbind_target(&name, &at))
                    .map_err(|e| anyhow!("unbinding its secrets in the vault: {e}"))
            };
            let Some(unbound) = store.remove_target_with(&name, unbind)? else {
                return Err(anyhow!("no target named {name}"));
            };
            let changed: Vec<String> = unbound.names().map(|s| format!("secret/{s}")).collect();
            if !changed.is_empty() {
                crate::node::publish_vault(&state, &changed)?;
            }
            let mut out = format!("removed target {name}\n");
            for secret in &unbound.unbound {
                out.push_str(&format!(
                    "unbound secret {secret} from {name}: it stays bound to its other targets\n"
                ));
            }
            for secret in &unbound.removed {
                out.push_str(&format!(
                    "removed secret {secret}: it was bound to {name} alone\n"
                ));
            }
            if was_client {
                out.push_str(&client_stops_text(&name, "removed"));
            }
            Ok(out)
        }
        TargetCommand::List {
            json,
            remote: RemoteArgs {
                agent_file: Some(file),
            },
            ..
        } => crate::admin_http::target_list(&file, json),
        TargetCommand::List { json, state, .. } => {
            let store = crate::opened::to_read(&state.resolve(default)?)?;
            let entries = store.list_targets()?;
            if json {
                let targets: Vec<Value> = entries
                    .iter()
                    .map(|e| {
                        let t = &e.target;
                        let rdp = t.kind == TargetKind::Rdp;
                        let mut row = if t.kind != TargetKind::Ssh {
                            // The same keys, with those for ssh targets null; an rdp target's
                            // user as given, and its pin, with a prompt target's user
                            // null; a vnc target's user (ARD) as given, or null, and
                            // the CA its VNC server's certificate is checked by as its host_ca.
                            let user = (!t.ssh.user.is_empty()).then_some(&t.ssh.user);
                            json!({
                                "name": t.name,
                                "kind": t.kind.as_str(),
                                "host": t.ssh.host,
                                "port": t.ssh.port,
                                "user": user,
                                "principal": null,
                                "host_key_sha256": null,
                                "host_ca": t.cert_ca(),
                                "cert_sha256": t.listed_cert_sha256(),
                                "max_sessions": null,
                                "sudo_path": null,
                                "password_ref": t.password_ref,
                                "osc52": null,
                                "osc8_schemes": null,
                                "clipboard": t.clipboard.mode(),
                                "clipboard_max_bytes": t.clipboard.max_bytes,
                                // An rdp target's sound.
                                "audio": rdp.then(|| t.rdp_audio.as_str()),
                            })
                        } else {
                            let (pin, ca) = match &t.ssh.host_trust {
                                HostTrust::Pin(pin) => (Some(pin).filter(|p| !p.is_empty()), None),
                                HostTrust::Ca(ca) => (None, Some(ca)),
                            };
                            // A Proxmox console's terminal has no SSH: no user, no principal
                            // and no host key.
                            let user = Some(&t.ssh.user).filter(|user| !user.is_empty());
                            json!({
                                "name": t.name,
                                "kind": t.kind.as_str(),
                                "host": t.ssh.host,
                                "port": t.ssh.port,
                                "user": user,
                                "principal": user.map(|user| salsa_ipc::keys::principal(&t.name, user)),
                                "host_key_sha256": pin,
                                "host_ca": ca,
                                "cert_sha256": t.listed_cert_sha256(),
                                "max_sessions": t.max_sessions,
                                "sudo_path": t.sudo_path,
                                "password_ref": t.password_ref,
                                "osc52": Osc52::of(&t.terminal).as_str(),
                                "osc8_schemes": t.terminal.hyperlink_schemes,
                                "clipboard": null,
                                "clipboard_max_bytes": null,
                                "audio": null,
                            })
                        };
                        // The login, its keys null but for an rdp target's; a WebSocket
                        // target's url and headers and a sandbox target's owner and expiry,
                        // null for the others; then the roles, the tags and the source stay
                        // last.
                        merge(
                            &mut row,
                            if rdp {
                                t.rdp.json()
                            } else {
                                RdpLogin::json_none()
                            },
                        );
                        let ws = t.websocket.as_ref();
                        merge(
                            &mut row,
                            json!({
                                "url": ws.map(|ws| &ws.url),
                                "headers": ws.map(|ws| ws.headers.iter().map(|h| json!({
                                    "name": h.name, "secret": h.secret,
                                })).collect::<Vec<_>>()),
                                "owner": t.sandbox.as_ref().map(|s| &s.owner),
                                "expires_at": t.sandbox.as_ref().map(|s| store::rfc3339(s.expires_at)),
                            }),
                        );
                        merge(
                            &mut row,
                            json!({"roles": e.roles, "tags": t.tags, "source": e.source.as_str()}),
                        );
                        row
                    })
                    .collect();
                return Ok(format!("{}\n", json!({ "targets": targets })));
            }
            let list = |items: &[String]| {
                if items.is_empty() {
                    "-".into()
                } else {
                    items.join(",")
                }
            };
            let rows: Vec<[String; 7]> = entries
                .iter()
                .map(|e| {
                    let t = &e.target;
                    let (user, principal) = match t.kind {
                        // A prompt target's user is whoever opens it; a vnc target
                        // has one only for Apple Remote Desktop; and a Proxmox console's
                        // terminal has no SSH, so no user.
                        _ if t.ssh.user.is_empty() => ("-".into(), "-".into()),
                        TargetKind::Ssh => (
                            t.ssh.user.clone(),
                            salsa_ipc::keys::principal(&t.name, &t.ssh.user),
                        ),
                        TargetKind::Vnc | TargetKind::Rdp => (t.ssh.user.clone(), "-".into()),
                    };
                    // A WebSocket target's URL, without its query.
                    let address = match &t.websocket {
                        // No address; its client dials out.
                        None => match t.client_computer() {
                            // Through that target's client.
                            Some(computer) => format!("salsa-client:{computer}"),
                            None if t.client => "salsa-client".into(),
                            None => {
                                format!("{}:{}", salsa_ipc::ws::bracket(&t.ssh.host), t.ssh.port)
                            }
                        },
                        Some(ws) => salsa_ipc::ws::parse_wss(&ws.url)
                            .map_or_else(|_| ws.url.clone(), |u| u.without_query()),
                    };
                    [
                        t.name.clone(),
                        address,
                        user,
                        principal,
                        list(&e.roles),
                        list(&t.tags),
                        e.source.as_str().into(),
                    ]
                })
                .collect();
            Ok(table(TARGET_COLUMNS, &rows))
        }
    }
}

/// `salsa target add`'s target, by the CLI's checks: a usage refusal is a [`Refusal`], which
/// [`target`] exits 2 for.
fn target_entry(add: AddArgs) -> Result<salsa_control::inventory::Entry> {
    let kind = match add.kind {
        KindArg::Ssh => TargetKind::Ssh,
        KindArg::Vnc => TargetKind::Vnc,
        KindArg::Rdp => TargetKind::Rdp,
    };
    // An empty --user is refused, as the config and the admin API refuse "", not taken
    // as no user (a vnc target without one skips Apple Remote Desktop authentication).
    if kind == TargetKind::Vnc && add.user.as_deref() == Some("") {
        validate::check_vnc_user("--user", "").map_err(|e| anyhow!(e))?;
    }
    let host_ca = match &add.host_ca {
        None => None,
        // A vnc or rdp target refuses --host-ca before its file is read.
        Some(_) if kind != TargetKind::Ssh => Some(String::new()),
        Some(file) => Some(read_text("--host-ca", file)?),
    };
    let cert_ca = match &add.cert_ca {
        None => None,
        // Another kind refuses --cert-ca before its file is read.
        Some(_) if kind != TargetKind::Vnc => Some(String::new()),
        Some(file) if file.as_os_str() == validate::WEB_PKI => Some(validate::WEB_PKI.to_owned()),
        Some(file) => Some(read_text("--cert-ca", file)?),
    };
    TargetInput {
        client: add.client,
        client_of: add.client_of,
        name: add.name,
        kind,
        host: add.host,
        port: add.port,
        url: add.url,
        headers: add.headers,
        user: add.user.unwrap_or_default(),
        host_key_sha256: add.host_key,
        host_ca,
        max_sessions: add.max_sessions,
        sudo_path: add.sudo_path,
        password_ref: add.password_ref,
        osc52: add.osc52.map(|o| match o {
            Osc52Arg::Deny => Osc52::Deny,
            Osc52Arg::AllowWrite => Osc52::AllowWrite,
        }),
        osc8_schemes: (!add.osc8_schemes.is_empty()).then_some(add.osc8_schemes),
        roles: add.roles,
        tags: add.tags,
        group: add.group,
        cert_sha256: add.cert_sha256,
        cert_ca,
        clipboard: add.clipboard,
        clipboard_max_bytes: add.clipboard_max_bytes,
        clipboard_formats: add.clipboard_formats,
        clipboard_max_image_bytes: add.clipboard_max_image_bytes,
        files: add.files,
        files_via: add.files_via,
        class: add.class,
        audio: add.audio,
        session_hosts: add.session_hosts,
        rdp_login: RdpLoginInput {
            auth: add.auth,
            realm: add.realm,
            kdc: add.kdc,
            kdc_cert_sha256: add.kdc_cert_sha256,
            spn_host: add.spn_host,
            credentials: add.credentials,
            logon: add.logon,
        },
    }
    .check_cli()
    // A usage refusal exits 2: `target` downcasts to it.
    .map_err(anyhow::Error::new)
}

/// `row` with `more`'s keys added.
fn merge(row: &mut Value, more: Value) {
    if let (Value::Object(row), Value::Object(more)) = (row, more) {
        row.extend(more);
    }
}

/// The text of `flag`'s FILE (`--host-ca`, `--cert-ca`); `-` is stdin.
fn read_text(flag: &str, file: &std::path::Path) -> Result<String> {
    if file.as_os_str() == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
            .with_context(|| format!("{flag} -: reading stdin"))?;
        return Ok(text);
    }
    std::fs::read_to_string(file).with_context(|| format!("{flag} {}", file.display()))
}

/// Rows in columns, under a header.
pub(crate) fn table<const N: usize>(header: [&str; N], rows: &[[String; N]]) -> String {
    let mut widths = header.map(str::len);
    for row in rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let mut out = String::new();
    let mut line = |cells: Vec<&str>| {
        let mut l = String::new();
        for (i, (cell, w)) in cells.iter().zip(widths).enumerate() {
            if i + 1 == N {
                l.push_str(cell);
            } else {
                l.push_str(&format!("{cell:<w$}  "));
            }
        }
        out.push_str(l.trim_end());
        out.push('\n');
    };
    line(header.to_vec());
    for row in rows {
        line(row.iter().map(String::as_str).collect());
    }
    out
}

/// `salsa user`.
pub fn user(args: UserArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    finish("user", run_user(args, default))
}

fn run_user(args: UserArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    let checked = |email: &str, roles: &[String]| -> Result<String> {
        let email = validate::check_email(email).map_err(|e| anyhow!(e))?;
        for role in roles {
            validate::check_role("ROLE", role).map_err(|e| anyhow!(e))?;
        }
        Ok(email)
    };
    match args.command {
        UserCommand::Grant {
            email,
            roles,
            state,
        } => {
            let email = checked(&email, &roles)?;
            let mut store = audited(&state.resolve(default)?)?;
            store.grant_roles(&email, &roles, store::now())?;
            Ok(roles
                .iter()
                .map(|role| format!("granted {role} to {email}\n"))
                .collect())
        }
        UserCommand::Revoke {
            email,
            roles,
            state,
        } => {
            let email = checked(&email, &roles)?;
            let mut store = audited(&state.resolve(default)?)?;
            store.revoke_roles(&email, &roles, store::now())?;
            Ok(roles
                .iter()
                .map(|role| format!("revoked {role} from {email}\n"))
                .collect())
        }
        UserCommand::Link {
            email,
            public_url,
            state,
        } => {
            let public_url =
                crate::public_url(&public_url).map_err(|why| anyhow!("--public-url {why}"))?;
            let email = email
                .map(|e| validate::check_email(&e).map_err(|e| anyhow!(e)))
                .transpose()?;
            let mut store = crate::opened::to_write(&state.resolve(default)?)?;
            let code = salsa_control::first_run::Code::generate();
            let made = store.create_sign_in_link(
                email.as_deref(),
                &code.digest(),
                &cli_actor(),
                store::now(),
            )?;
            let who = email.as_deref().unwrap_or("the first admin");
            let made = made.map_err(|why| match why {
                NoLink::NoFirstAdmin => anyhow!(
                    "first run made no admin here: name the account's email (salsa user list)"
                ),
                NoLink::NoAccount => anyhow!("nobody has the email {who} (salsa user list)"),
                NoLink::NotLocal => {
                    anyhow!("{who} signs in through the identity provider, which needs no link")
                }
                NoLink::Off => anyhow!("{who} is turned off: turn them on in the app's Users"),
            })?;
            Ok(format!(
                "{}\nIt adds a passkey for {} and signs them in, once, until {}.\n",
                salsa_control::invitations::link(&public_url, &code).as_str(),
                made.email,
                store::rfc3339(made.expires_at)
            ))
        }
        UserCommand::List { json, state } => {
            let store = crate::opened::to_read(&state.resolve(default)?)?;
            let users = store.list_users()?;
            let grants = store.list_grants()?;
            if json {
                let users: Vec<Value> = users
                    .iter()
                    .map(|(u, roles)| {
                        json!({
                            "id": u.id,
                            "email": u.email,
                            "email_verified": u.email_verified,
                            "name": u.name,
                            "issuer": u.issuer,
                            "created_at": store::rfc3339(u.created_at),
                            "last_login_at": store::rfc3339(u.last_login_at),
                            "roles": roles,
                        })
                    })
                    .collect();
                let grants: Vec<Value> = grants
                    .iter()
                    .map(|g| json!({"email": g.email, "role": g.role}))
                    .collect();
                return Ok(format!("{}\n", json!({"users": users, "grants": grants})));
            }
            let mut out = String::from("Users:\n");
            let rows: Vec<[String; 4]> = users
                .iter()
                .map(|(u, roles)| {
                    [
                        u.id.clone(),
                        match (&u.email, u.email_verified) {
                            (Some(e), true) => e.clone(),
                            (Some(e), false) => format!("{e} (unverified)"),
                            (None, _) => "-".into(),
                        },
                        store::rfc3339(u.last_login_at),
                        if roles.is_empty() {
                            "-".into()
                        } else {
                            roles.join(",")
                        },
                    ]
                })
                .collect();
            out.push_str(&table(["ID", "EMAIL", "LAST SIGN-IN", "ROLES"], &rows));
            out.push_str("\nGrants:\n");
            let rows: Vec<[String; 2]> = grants
                .iter()
                .map(|g| [g.email.clone(), g.role.clone()])
                .collect();
            out.push_str(&table(["EMAIL", "ROLE"], &rows));
            Ok(out)
        }
    }
}

/// `salsa principal`.
pub fn principal(args: PrincipalArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    // What is missing is the command's answer, on stdout, and its exit status says that there is.
    if let PrincipalCommand::Check {
        name,
        target,
        provider,
        state,
    } = &args.command
    {
        let checked = check_principal(name, target, provider.as_deref(), state, default);
        let met = checked.as_ref().is_ok_and(|(_, met)| *met);
        let printed = finish("principal", checked.map(|(out, _)| out));
        return if met { printed } else { ExitCode::FAILURE };
    }
    finish("principal", run_principal(args, default))
}

fn check_principal(
    name: &str,
    target: &str,
    provider: Option<&str>,
    state: &StateArgs,
    default: impl FnOnce() -> Result<PathBuf>,
) -> Result<(String, bool)> {
    // Names that a command could be made of: the answer has some to copy.
    for name in [Some(name), Some(target), provider].into_iter().flatten() {
        principals::check_name(name).map_err(|e| anyhow!(e))?;
    }
    let store = crate::opened::to_read(&state.resolve(default)?)?;
    crate::needs::report(&store, name, target, provider, &state.again())
}

/// Changes the roles of the service principal `name` as `change` does.
fn change_roles(
    store: &mut Store,
    name: &str,
    change: impl FnOnce(&mut Vec<String>),
) -> Result<()> {
    let before = store
        .principal_named(name)?
        .ok_or_else(|| anyhow!("no principal named {name}"))?;
    let mut roles = before.roles.clone();
    change(&mut roles);
    roles.sort();
    roles.dedup();
    if roles == before.roles {
        return Ok(());
    }
    let unchanged = Precondition::Etag(principals::principal_etag(&before));
    store
        .put_principal(
            name,
            &before.jwk,
            &roles,
            &unchanged,
            None,
            &cli_actor(),
            store::now(),
        )?
        .map(drop)
        .map_err(|_| anyhow!("{name} was changed or removed meanwhile: try again"))
}

fn run_principal(args: PrincipalArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    match args.command {
        PrincipalCommand::Keygen { file } => {
            let key = crate::agent::key_file(&file)?;
            Ok(format!("{}\n", key.jwk().to_value()))
        }
        PrincipalCommand::Add {
            name,
            jwk,
            roles,
            state,
        } => {
            principals::check_name(&name).map_err(|e| anyhow!(e))?;
            for role in &roles {
                validate::check_role("--role", role).map_err(|e| anyhow!(e))?;
            }
            let text = if jwk.as_os_str() == "-" {
                let mut text = Vec::new();
                std::io::Read::read_to_end(&mut std::io::stdin(), &mut text)
                    .context("reading the JWK from stdin")?;
                text
            } else {
                std::fs::read(&jwk).with_context(|| format!("reading {}", jwk.display()))?
            };
            let key = principals::parse_jwk(&text).map_err(|e| anyhow!(e))?;
            let mut store = audited(&state.resolve(default)?)?;
            let id = store.add_principal(&name, &key, &roles, store::now())?;
            Ok(format!("added principal {name} ({id})\n"))
        }
        PrincipalCommand::Remove { name, state } => {
            let mut store = audited(&state.resolve(default)?)?;
            if !store.remove_principal(&name)? {
                return Err(anyhow!("no principal named {name}"));
            }
            Ok(format!("removed principal {name}\n"))
        }
        PrincipalCommand::Grant { name, roles, state } => {
            for role in &roles {
                validate::check_role("ROLE", role).map_err(|e| anyhow!(e))?;
            }
            let mut store = audited(&state.resolve(default)?)?;
            change_roles(&mut store, &name, |has| has.extend_from_slice(&roles))?;
            Ok(roles
                .iter()
                .map(|role| format!("granted {role} to {name}\n"))
                .collect())
        }
        PrincipalCommand::Revoke { name, roles, state } => {
            let mut store = audited(&state.resolve(default)?)?;
            change_roles(&mut store, &name, |has| has.retain(|r| !roles.contains(r)))?;
            Ok(roles
                .iter()
                .map(|role| format!("revoked {role} from {name}\n"))
                .collect())
        }
        // `principal` answers it: its exit status isn't an error's.
        PrincipalCommand::Check { .. } => Err(anyhow!("check is answered by itself")),
        PrincipalCommand::List { json, state } => {
            let store = crate::opened::to_read(&state.resolve(default)?)?;
            let listed = store.list_principals()?;
            if json {
                let principals: Vec<Value> = listed
                    .iter()
                    .map(|p| {
                        json!({
                            "name": p.name,
                            "id": p.id,
                            "jkt": p.jkt,
                            "roles": p.roles,
                            "created_at": store::rfc3339(p.created_at),
                        })
                    })
                    .collect();
                return Ok(format!("{}\n", json!({ "principals": principals })));
            }
            let rows: Vec<[String; 4]> = listed
                .iter()
                .map(|p| {
                    [
                        p.name.clone(),
                        p.id.clone(),
                        if p.roles.is_empty() {
                            "-".into()
                        } else {
                            p.roles.join(",")
                        },
                        p.jkt.clone(),
                    ]
                })
                .collect();
            Ok(table(["NAME", "ID", "ROLES", "KEY"], &rows))
        }
    }
}

/// `salsa client`.
pub fn client(args: ClientArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    finish("client", run_client(args, default))
}

fn run_client(args: ClientArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    match args.command {
        ClientCommand::Add {
            name,
            redirect_uris,
            display_name,
            state,
        } => {
            validate::check_role("client name", &name).map_err(|e| anyhow!(e))?;
            if redirect_uris.len() > clients::MAX_REDIRECT_URIS {
                return Err(anyhow!(
                    "a client has at most {} redirect URIs; {} were given",
                    clients::MAX_REDIRECT_URIS,
                    redirect_uris.len()
                ));
            }
            for uri in &redirect_uris {
                cimd::check_redirect_uri(uri, cimd::MAX_REDIRECT_URI).map_err(|e| anyhow!(e))?;
            }
            let display_name = display_name.unwrap_or_else(|| name.clone());
            clients::check_display_name(&display_name).map_err(|e| anyhow!(e))?;
            let mut store = audited(&state.resolve(default)?)?;
            let id = store.add_client(&name, &display_name, &redirect_uris, store::now())?;
            Ok(format!("added client {name} ({id})\n"))
        }
        ClientCommand::Remove { client_id, state } => {
            let mut store = audited(&state.resolve(default)?)?;
            let Some(grants) = store.remove_client(&client_id, store::now())? else {
                return Err(anyhow!("no client {client_id}"));
            };
            Ok(format!(
                "removed client {client_id} ({grants} grants revoked)\n"
            ))
        }
        ClientCommand::List { json, state } => {
            let store = crate::opened::to_read(&state.resolve(default)?)?;
            let listed = store.list_clients()?;
            if json {
                let clients: Vec<Value> = listed
                    .iter()
                    .map(|(c, grants)| {
                        json!({
                            "client_id": c.client_id,
                            "id": c.id,
                            "kind": c.kind.as_str(),
                            "name": c.name,
                            "redirect_uris": c.redirect_uris,
                            "grants": grants,
                            "created_at": store::rfc3339(c.created_at),
                        })
                    })
                    .collect();
                return Ok(format!("{}\n", json!({ "clients": clients })));
            }
            let rows: Vec<[String; 5]> = listed
                .iter()
                .map(|(c, grants)| {
                    [
                        c.client_id.clone(),
                        c.id.clone(),
                        c.kind.as_str().to_owned(),
                        c.name.clone(),
                        grants.to_string(),
                    ]
                })
                .collect();
            Ok(table(["CLIENT_ID", "ID", "KIND", "NAME", "GRANTS"], &rows))
        }
    }
}

/// `salsa ca`.
pub fn ca(args: CaArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    finish("ca", run_ca(args, default))
}

fn run_ca(args: CaArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    match args.command {
        CaCommand::Show { json, state } => {
            // The keys process holds the CA while salsa serve runs; this opens it only to print
            // it, and writes the key only when it makes the CA.
            let (store, _) = salsa_keys::FileKeyStore::open(&state.resolve_node(default)?)
                .map_err(|e| anyhow!(e))?;
            let line = store.public_line();
            if json {
                return Ok(format!(
                    "{}\n",
                    json!({"public_key": line, "fingerprint": store.fingerprint()})
                ));
            }
            Ok(format!("{line}\n"))
        }
    }
}

/// `salsa secret`.
pub fn secret(args: SecretArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    finish("secret", run_secret(args, default))
}

fn run_secret(args: SecretArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    use salsa_keys::vault::{self, FileSecretStore, Put};
    match args.command {
        SecretCommand::Set {
            name,
            targets,
            replace,
            remote: RemoteArgs {
                agent_file: Some(file),
            },
            ..
        } => crate::admin_http::secret_set(&file, &name, &targets, replace),
        SecretCommand::Set {
            name,
            targets,
            replace,
            typeable,
            state,
            ..
        } => {
            let state = state.resolve_node(default)?;
            vault::check_binding(&name, &targets).map_err(|e| anyhow!(e))?;
            let value = read_secret(&name)?;
            // A short value only for desktops alone (a Mac account's password can be short).
            if value.expose().len() < salsa_ipc::control::MASKED_SECRET_MIN
                && !crate::opened::to_read(&state)?.only_desktops(&targets)?
            {
                return Err(anyhow!(vault::value_rule(&name)));
            }
            let vault = FileSecretStore::open(&state).map_err(|e| anyhow!(e))?;
            let _locked = crate::node::lock_vault(&state)?;
            let put = vault
                .set_as(&name, &targets, &value, replace, typeable, store::now())
                .map_err(|e| anyhow!(e))?;
            let event = Event::SecretSet {
                targets: targets.clone(),
                replaced: put == Put::Replaced,
            };
            audit_now(&state, &name, &event)?;
            crate::node::publish_vault(&state, &[format!("secret/{name}")])?;
            let verb = match put {
                Put::Set => "set",
                Put::Replaced => "replaced",
            };
            let typeable = if typeable { " (typeable)" } else { "" };
            Ok(format!(
                "{verb} secret {name}{typeable} for {}\n",
                targets.join(", ")
            ))
        }
        SecretCommand::List {
            json,
            remote: RemoteArgs {
                agent_file: Some(file),
            },
            ..
        } => crate::admin_http::secret_list(&file, json),
        SecretCommand::List { json, state, .. } => {
            let vault =
                FileSecretStore::open(&state.resolve_node(default)?).map_err(|e| anyhow!(e))?;
            let listed = vault.list().map_err(|e| anyhow!(e))?;
            if json {
                let secrets: Vec<Value> = listed
                    .iter()
                    .map(|s| {
                        json!({"name": s.name, "targets": s.targets, "updated_at": s.updated_at,
                               "typeable": s.typeable, "typed_at": s.typed_at})
                    })
                    .collect();
                return Ok(format!("{}\n", json!({ "secrets": secrets })));
            }
            let rows: Vec<[String; 4]> = listed
                .into_iter()
                .map(|s| {
                    let typing = match (s.typeable, s.typed_at) {
                        (false, _) => "-".to_owned(),
                        (true, None) => "typeable".to_owned(),
                        (true, Some(at)) => format!("typed {at}"),
                    };
                    [s.name, s.targets.join(","), s.updated_at, typing]
                })
                .collect();
            Ok(table(["NAME", "TARGETS", "UPDATED", "TYPING"], &rows))
        }
        SecretCommand::Remove {
            name,
            remote: RemoteArgs {
                agent_file: Some(file),
            },
            ..
        } => crate::admin_http::secret_remove(&file, &name),
        SecretCommand::Remove { name, state, .. } => {
            let state = state.resolve_node(default)?;
            let vault = FileSecretStore::open(&state).map_err(|e| anyhow!(e))?;
            let _locked = crate::node::lock_vault(&state)?;
            vault.remove(&name).map_err(|e| anyhow!(e))?;
            audit_now(&state, &name, &Event::SecretRemoved)?;
            crate::node::publish_vault(&state, &[format!("secret/{name}")])?;
            Ok(format!("removed secret {name}\n"))
        }
    }
}

/// `salsa template`.
pub fn template(args: TemplateArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    finish("template", run_template(args, default))
}

fn run_template(args: TemplateArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    /// The store, once `target` is found in it.
    fn store_of(
        state: &StateArgs,
        target: &str,
        default: impl FnOnce() -> Result<PathBuf>,
    ) -> Result<Store> {
        let store = crate::opened::to_write(&state.resolve(default)?)?;
        if store.target(target)?.is_none() {
            return Err(anyhow!("no target {target}"));
        }
        Ok(store)
    }
    match args.command {
        TemplateCommand::List {
            target,
            json,
            state,
        } => {
            let store = store_of(&state, &target, default)?;
            let listed = store.field_templates(&target)?;
            if json {
                let templates: Vec<Value> = listed
                    .iter()
                    .map(|t| json!({"name": t.name, "created_at": store::rfc3339(t.created_at)}))
                    .collect();
                return Ok(format!("{}\n", json!({ "templates": templates })));
            }
            let rows: Vec<[String; 2]> = listed
                .into_iter()
                .map(|t| [t.name, store::rfc3339(t.created_at)])
                .collect();
            Ok(table(["NAME", "REGISTERED"], &rows))
        }
        TemplateCommand::Remove {
            target,
            name,
            state,
        } => {
            let mut store = store_of(&state, &target, default)?;
            let removed = store
                .remove_field_template_if(&target, &name, |_| Ok::<(), ()>(()))?
                .unwrap_or(false);
            if !removed {
                return Err(anyhow!("no field template {name} on {target}"));
            }
            store
                .audit_append(
                    &cli_actor(),
                    &target,
                    &Event::FieldTemplateRemoved { name: name.clone() },
                    store::now(),
                )
                .context("the audit log")?;
            Ok(format!("removed field template {name} from {target}\n"))
        }
    }
}

/// `salsa policy`: a refusal is a `salsa policy: …` line per problem.
pub fn policy(args: PolicyArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    match run_policy(args, default) {
        Ok(out) => finish("policy", Ok(out)),
        Err(PolicyError::Refused(problems)) => {
            for p in problems {
                eprintln!("salsa policy: {p}");
            }
            ExitCode::FAILURE
        }
        Err(PolicyError::Other(e)) => finish("policy", Err(e)),
    }
}

enum PolicyError {
    /// The file's problems, one per line.
    Refused(Vec<String>),
    Other(anyhow::Error),
}

impl From<anyhow::Error> for PolicyError {
    fn from(e: anyhow::Error) -> Self {
        Self::Other(e)
    }
}

/// A policy file's bytes; `-` is stdin. It reads one byte past the limit, so that a longer file
/// is refused with its size without reading all of it.
fn read_policy(file: &std::path::Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let limit = policy::MAX_POLICY_BYTES as u64 + 1;
    let mut bytes = Vec::new();
    if file.as_os_str() == "-" {
        std::io::stdin()
            .take(limit)
            .read_to_end(&mut bytes)
            .context("reading the policy from stdin")?;
    } else {
        std::fs::File::open(file)
            .and_then(|f| f.take(limit).read_to_end(&mut bytes))
            .with_context(|| format!("reading {}", file.display()))?;
    }
    Ok(bytes)
}

/// Reads and checks a policy file: its text and the parsed policy.
fn checked_policy(file: &std::path::Path) -> Result<(String, policy::Policy), PolicyError> {
    let bytes = read_policy(file)?;
    let parsed = policy::Policy::parse(&bytes).map_err(PolicyError::Refused)?;
    let text = String::from_utf8(bytes).expect("Policy::parse refuses a policy that isn't UTF-8");
    Ok((text, parsed))
}

fn run_policy(
    args: PolicyArgs,
    default: impl FnOnce() -> Result<PathBuf>,
) -> Result<String, PolicyError> {
    match args.command {
        PolicyCommand::Schema { state: _ } => Ok(policy::SCHEMA.to_owned()),
        PolicyCommand::Show {
            built_in,
            json,
            state,
        } => {
            let stored = if built_in {
                None
            } else {
                crate::opened::to_read(&state.resolve(default)?)?.policy()?
            };
            let text = stored
                .as_ref()
                .map_or(policy::BUILT_IN, |s| s.text.as_str());
            if !json {
                return Ok(text.to_owned());
            }
            // A stored version that doesn't parse (salsa.db edited) has no ids to list.
            let ids = policy::Policy::parse(text.as_bytes())
                .ok()
                .map(|p| p.ids().to_vec());
            Ok(format!(
                "{}\n",
                json!({
                    "version": stored.as_ref().map_or(0, |s| s.version),
                    "sha256": policy::sha256_hex(text.as_bytes()),
                    "source": if stored.is_some() { "set" } else { "built-in" },
                    "set_at": stored.as_ref().map(|s| store::rfc3339(s.set_at)),
                    "set_by": stored.as_ref().map(|s| s.set_by.clone()),
                    "policies": ids,
                    "text": text,
                })
            ))
        }
        PolicyCommand::Check { file, state: _ } => {
            let (text, parsed) = checked_policy(&file)?;
            Ok(format!(
                "ok: {} policies (sha256 {})\n",
                parsed.ids().len(),
                policy::sha256_hex(text.as_bytes())
            ))
        }
        PolicyCommand::Set { file, state } => {
            let (text, _) = checked_policy(&file)?;
            let mut store = audited(&state.resolve(default)?)?;
            let (version, sha256) = store.set_policy(&text, store::now())?;
            Ok(format!("policy version {version} (sha256 {sha256})\n"))
        }
    }
}

/// The most bytes `salsa secret set` reads: more than any value may be.
const MAX_SECRET_READ: usize = 2048;

/// A secret's value from stdin: one line typed with echo off at a terminal, else stdin to its end
/// (at most [`MAX_SECRET_READ`] bytes), without one final newline. Read unbuffered, so no copy
/// is left in a buffer, and checked against the vault's rule.
pub(crate) fn read_secret(name: &str) -> Result<salsa_ipc::Secret> {
    let value = read_raw(&format!("Value for {name}: "))?;
    salsa_keys::vault::check_value(name, value.expose()).map_err(|e| anyhow!(e))?;
    Ok(value)
}

/// What [`read_secret`] reads, with `prompt` at a terminal, before any rule is checked: the
/// caller checks its own (`salsa provider set`'s asks for an API key, and refuses one in a
/// provider's words).
pub(crate) fn read_raw(prompt: &str) -> Result<salsa_ipc::Secret> {
    use nix::sys::termios::{self, LocalFlags, SetArg};
    use std::io::{IsTerminal, Read};
    use std::os::fd::AsFd;
    use zeroize::Zeroizing;

    let stdin = std::io::stdin();
    let mut file = std::fs::File::from(
        stdin
            .as_fd()
            .try_clone_to_owned()
            .context("reading stdin")?,
    );
    let mut value = Zeroizing::new(Vec::with_capacity(MAX_SECRET_READ));
    if stdin.is_terminal() {
        eprint!("{prompt}");
        let old = termios::tcgetattr(stdin.as_fd()).context("reading the terminal's mode")?;
        let mut quiet = old.clone();
        quiet.local_flags.remove(LocalFlags::ECHO);
        quiet.local_flags.insert(LocalFlags::ECHONL);
        termios::tcsetattr(stdin.as_fd(), SetArg::TCSAFLUSH, &quiet)
            .context("turning the terminal's echo off")?;
        let mut byte = [0u8; 1];
        let read = loop {
            match file.read(&mut byte) {
                Ok(0) => break Ok(()),
                Ok(_) if byte[0] == b'\n' => break Ok(()),
                Ok(_) if value.len() < MAX_SECRET_READ => value.push(byte[0]),
                Ok(_) => {}
                Err(e) => break Err(e),
            }
        };
        zeroize::Zeroize::zeroize(&mut byte);
        let _ = termios::tcsetattr(stdin.as_fd(), SetArg::TCSAFLUSH, &old);
        read.context("reading stdin")?;
    } else {
        (&mut file)
            .take(MAX_SECRET_READ as u64)
            .read_to_end(&mut value)
            .context("reading stdin")?;
        if value.last() == Some(&b'\n') {
            value.pop();
        }
    }
    Ok(salsa_ipc::Secret::new(std::mem::take(&mut *value)))
}

/// `salsa routes`: the route table the router is built from.
pub fn routes(args: RoutesArgs) -> ExitCode {
    let routes = salsa_edge::http::routes(args.dev);
    let out = if args.json {
        let routes: Vec<Value> = routes
            .iter()
            .map(|r| {
                json!({"method": r.methods.as_str(), "path": r.path, "access": r.access.as_str()})
            })
            .collect();
        format!("{}\n", json!({ "routes": routes }))
    } else {
        let rows: Vec<[String; 3]> = routes
            .iter()
            .map(|r| {
                [
                    r.methods.as_str().into(),
                    r.path.into(),
                    r.access.as_str().into(),
                ]
            })
            .collect();
        table(["METHOD", "PATH", "ACCESS"], &rows)
    };
    finish("routes", Ok(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key's command is whole too, and what its computers' sshds need is a line after it.
    #[test]
    fn a_key_comes_with_the_command_as_it_is_run() {
        let made = salsa_control::client_keys::NewKey {
            id: "ek-1".into(),
            key: "sek_x".to_owned().into(),
            expires_at: 0,
        };
        let input = salsa_control::client_keys::KeyInput {
            folder: "floor-3".into(),
            offers: salsa_control::client_keys::Offers::Both,
            shell_user: Some("ops".into()),
            admit: false,
            cap: 4,
            per_minute: 10,
            expires_at: 0,
        };
        let served = salsa_edge::tls::ServedAt {
            url: "https://salsa.example.com/".into(),
            pin: Some("ab12".into()),
            cert_file: None,
        };
        let text = client_key_text(&made, &input, Some(&served));
        assert!(text.starts_with("sek_x\nThe key ek-1 enrols up to 4 computers into floor-3"));
        assert!(
            text.contains(
                "On each computer, run:\n  ./salsa-client enrol https://salsa.example.com --key \
                 sek_x --pin ab12\nEach computer's sshd trusts"
            ),
            "{text}"
        );
        let none = client_key_text(&made, &input, None);
        assert!(
            none.contains("address isn't known here") && !none.contains("enrol "),
            "{none}"
        );
    }

    /// The command is whole, to be pasted as it is; an address that enrols nothing, or none known,
    /// is said, with no placeholder in its place.
    #[test]
    fn a_target_s_code_comes_with_the_command_as_it_is_run() {
        let text = |served: Option<(&str, Option<&str>)>| {
            let served = served.map(|(url, pin)| salsa_edge::tls::ServedAt {
                url: url.into(),
                pin: pin.map(str::to_owned),
                cert_file: None,
            });
            client_code_text("desk", "ABCD-EFGH", "2026-01-01T00:00:00Z", served.as_ref())
        };
        let head = "ABCD-EFGH\nIt enrols desk until 2026-01-01T00:00:00Z.";
        assert_eq!(
            text(Some(("https://salsa.example.com:8443/", Some("ab12")))),
            format!(
                "{head} On the computer, run:\n  ./salsa-client enrol \
                 https://salsa.example.com:8443 ABCD-EFGH --pin ab12\n"
            )
        );
        let acme = text(Some(("https://salsa.example.com", None)));
        assert!(
            acme.ends_with("enrol https://salsa.example.com ABCD-EFGH\n"),
            "{acme}"
        );
        let local = text(Some(("https://localhost:8444", Some("ab12"))));
        assert!(
            local.contains("ABCD-EFGH --pin ab12\nThat address is this machine alone"),
            "{local}"
        );
        for (served, says) in [
            (
                Some(("http://localhost:8443", None)),
                "is at http://localhost:8443, which only this",
            ),
            (None, "address isn't known here"),
        ] {
            let text = text(served);
            assert!(text.starts_with(head) && text.contains(says), "{text}");
            assert!(!text.contains("URL") && !text.contains(" enrol "), "{text}");
        }
    }

    /// A command that finds no default state directory says so: refused, with the quick start's
    /// named, when that is the server there is; else it goes on, in a new one. A directory given
    /// is taken as it is.
    #[test]
    fn a_command_doesnt_make_a_store_beside_the_quick_starts() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        new_state(&state, Some(dir.path())).unwrap();
        new_state(&state, None).unwrap();
        let quick = dir.path().join(".salsa/state");
        std::fs::create_dir_all(&quick).unwrap();
        std::fs::write(quick.join(store::DB_FILE), "").unwrap();
        let e = new_state(&state, Some(dir.path())).unwrap_err().to_string();
        assert!(
            e.contains(&format!("--state-dir {}", quick.display())),
            "{e}"
        );
        let args = StateArgs {
            state_dir: Some(state.clone()),
            config: None,
        };
        assert_eq!(args.resolve(|| unreachable!()).unwrap(), state);
    }

    /// `salsa target key add --expires`: a number and its unit, or refused with how to give it
    /// (never a panic, whatever its last character).
    #[test]
    fn a_key_s_expiry_is_a_number_and_a_unit() {
        for (text, s) in [("30s", 30), ("10m", 600), ("2h", 7200), ("7d", 604_800)] {
            assert_eq!(duration_s(text).unwrap(), s, "{text}");
        }
        for bad in [
            "",
            "d",
            "7",
            "7w",
            "0d",
            "-1d",
            "7é",
            "é",
            "99999999999999999d",
        ] {
            let e = duration_s(bad).unwrap_err().to_string();
            assert!(e.contains("give a number and s, m, h or d"), "{bad:?}: {e}");
        }
    }

    /// `salsa target updates set|show`: a share that allows none of a system's computers says so.
    #[test]
    fn a_share_of_none_of_a_system_is_said() {
        use salsa_control::client_updates::{ClientBuild, Mode};
        let computer = |i: usize, platform: &str| ClientBuild {
            target: format!("pc-{platform}-{i}"),
            version: "0.1.0".into(),
            build: "a".repeat(64),
            platform: platform.into(),
            seen_at: 1,
        };
        let mut fleet: Vec<ClientBuild> = (0..5).map(|i| computer(i, "linux-x86_64")).collect();
        fleet.extend((0..20).map(|i| computer(i, "windows-x86_64")));
        let said = share_of_none(Mode::Share(10), &fleet);
        assert_eq!(
            said,
            "10% of the 5 linux-x86_64 computer(s) is none of them: none is offered a build \
             until a larger share is set\n"
        );
        assert_eq!(share_of_none(Mode::Share(20), &fleet), "");
        assert_eq!(share_of_none(Mode::On, &fleet), "");
    }
}
