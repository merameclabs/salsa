//! `salsa provider`: the LLM providers Salsa starts agents on (Agents in the app), from the command
//! line, beside `salsa target` and `salsa secret`: what an admin sets up under Agents, Model
//! providers (`admin_provider_put`), written to the same store and vault.
//!
//! - **The key** is read from stdin, and only from there, as `salsa secret set` reads a value
//!   (echo off at a terminal). It goes to the vault (`keys/vault/providers/NAME.key`, 0600) and is
//!   never printed, logged or audited.
//! - **The order** is the API's: the settings checked, the key written, then the store's write
//!   (which checks again in its transaction) with its audit entry, `provider.set` as `cli:UID`. A
//!   removal removes the row (`provider.removed`), then the key.
//! - **A change applies to a running server's next run:** it reads the store and the key at each.
//! - **Its CA certificates** come from `--ca-file`, a PEM file: those of its certificates that the
//!   web PKI's roots don't already hold, so that a system's bundle (`SSL_CERT_FILE`) gives the
//!   private CA in it alone.
//! - `salsa provider kinds` prints the kinds the runner speaks, one a line
//!   (`salsa_control::providers::KINDS`): what `--kind` takes. The local demo
//!   (`tools/demo-local`) asks it which of the keys it finds it can set up.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, anyhow};
use salsa_control::providers::{self, Put, Refusal, Settings};
use salsa_control::store;
use salsa_ipc::keys::Precondition;
use salsa_keys::vault::{FileSecretStore, SecretStore};
use serde_json::{Value, json};

use crate::admin::{StateArgs, cli_actor, finish, read_raw, table};

#[derive(clap::Args, Debug)]
pub struct ProviderArgs {
    #[command(subcommand)]
    command: ProviderCommand,
}

#[derive(clap::Subcommand, Debug)]
enum ProviderCommand {
    /// Set up an LLM provider that Salsa starts agents on, or replace one with --replace.
    ///
    /// Its API key is read from stdin, and only from there: typed with echo off at a terminal, else
    /// stdin to its end, without one final newline (8–1024 bytes, no NUL, CR or LF).
    Set {
        /// The provider's name, which a run names: ^[a-z0-9][a-z0-9-]{0,62}$.
        name: String,
        /// The vendor's API it speaks (salsa provider kinds lists them).
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(providers::KINDS))]
        kind: String,
        /// The model a run asks for, such as claude-opus-5-5 (anthropic), gpt-6.2-sol (openai) or
        /// gemini-3.8-flash (gemini).
        #[arg(long)]
        model: String,
        /// Where its API is: https://HOST[:PORT][/PATH], or http:// to a loopback host (a gateway
        /// on this machine) [default: the vendor's own: https://api.anthropic.com for anthropic,
        /// https://api.openai.com/v1 for openai, https://generativelanguage.googleapis.com for
        /// gemini].
        #[arg(long, value_name = "URL")]
        base_url: Option<String>,
        /// A role whose people may run tasks on it; repeat it for more (at most 64). With none,
        /// only salsa serve --dev's user may (an admin can add roles in the app).
        #[arg(long = "role", value_name = "ROLE")]
        roles: Vec<String>,
        /// A run's token budget, input and output together [default: 2000000].
        #[arg(long, value_name = "N")]
        run_tokens: Option<u64>,
        /// A PEM file of CA certificates its connection trusts beside the web PKI's roots: a
        /// gateway's private CA. Those the web PKI already holds are left out, so a system's
        /// bundle (such as $SSL_CERT_FILE) gives the private ones in it.
        #[arg(long, value_name = "FILE")]
        ca_file: Option<PathBuf>,
        /// Replace the settings and the key of a provider with this name.
        #[arg(long)]
        replace: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// List the providers: their settings, and whether a key is set and when, never the key.
    List {
        /// Print JSON: {"providers":[{"name","kind","model","base_url","roles","run_tokens",
        /// "ca_sha256","key_set","key_updated_at","updated_at"}]}, sorted by name; ca_sha256 is
        /// the SHA-256 of each CA certificate it trusts beside the web PKI's.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Remove a provider and its key. A run going on it fails at its next request.
    Remove {
        /// The provider's name.
        name: String,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Print the kinds of provider the runner speaks, one a line: what --kind takes.
    Kinds,
}

/// `salsa provider`.
pub fn provider(args: ProviderArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    finish("provider", run(args, default))
}

fn run(args: ProviderArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    match args.command {
        ProviderCommand::Set {
            name,
            kind,
            model,
            base_url,
            roles,
            run_tokens,
            ca_file,
            replace,
            state,
        } => {
            let state = state.resolve_node(default)?;
            let mut settings = settings(&name, kind, model, base_url, roles, run_tokens)?;
            if let Some(file) = &ca_file {
                let shown = file.display();
                let bundle = std::fs::read(file).map_err(|e| anyhow!("--ca-file {shown}: {e}"))?;
                let bundle = String::from_utf8(bundle)
                    .map_err(|_| anyhow!("--ca-file {shown}: the file isn't PEM text"))?;
                settings.ca_certificates = providers::own_certificates(&bundle)
                    .map_err(|e| anyhow!("--ca-file {shown}: {e}"))?;
            }
            let mut store = crate::opened::to_write(&state)?;
            // Refused before the key is asked for: a name taken, without --replace.
            let exists = store.provider(&name)?.is_some();
            if exists && !replace {
                return Err(anyhow!(
                    "a provider named {name} exists: --replace replaces its settings and its key"
                ));
            }
            // The key's rule is the vault's (1 to 1024 bytes of UTF-8, no NUL, CR or LF) and 8
            // bytes at least, refused in a provider's words: none of a secret's targets.
            let key = read_raw(&format!("API key for {name}: "))?;
            if key.expose().len() < salsa_ipc::control::MASKED_SECRET_MIN
                || !salsa_ipc::control::valid_secret_value(key.expose())
            {
                return Err(anyhow!(
                    "the key of {name} must be 8 to 1024 bytes of UTF-8, with no NUL, CR or LF"
                ));
            }
            let locked = crate::node::lock_vault(&state)?;
            FileSecretStore::open(&state)
                .map_err(|e| anyhow!(e))?
                .put_provider_key(&name, &key)
                .map_err(|e| anyhow!("writing the key: {e}"))?;
            drop(key);
            crate::node::publish_vault(&state, &[format!("provider/{name}")])?;
            drop(locked);
            let precondition = if exists {
                Precondition::Exists
            } else {
                Precondition::Absent
            };
            let put = store
                .put_provider(
                    &name,
                    &settings,
                    true,
                    &precondition,
                    &cli_actor(),
                    store::now(),
                )?
                .map_err(|r| refused(r, &name))?;
            let (verb, p) = match put {
                Put::Created(p) => ("set up", p),
                Put::Replaced(p) => ("replaced", p),
            };
            let trust = match (
                &ca_file,
                providers::ca_fingerprints(&p.settings.ca_certificates).len(),
            ) {
                (None, _) => String::new(),
                (Some(f), 0) => format!(
                    ", no CA certificate of {} kept: the web PKI already trusts them all",
                    f.display()
                ),
                (Some(f), n) => format!(
                    ", trusting {n} CA certificate{} of {}",
                    if n == 1 { "" } else { "s" },
                    f.display()
                ),
            };
            Ok(format!(
                "{verb} provider {}: {}, model {}, base URL {}{trust}\n",
                p.name, p.settings.kind, p.settings.model, p.settings.base_url
            ))
        }
        ProviderCommand::List { json, state } => {
            let all = crate::opened::to_read(&state.resolve(default)?)?.providers()?;
            if json {
                let items: Vec<Value> = all
                    .iter()
                    .map(|p| {
                        let set = p.key_updated_at > 0;
                        json!({
                            "name": p.name,
                            "kind": p.settings.kind,
                            "model": p.settings.model,
                            "base_url": p.settings.base_url,
                            "roles": p.settings.roles,
                            "run_tokens": p.settings.run_tokens,
                            "ca_sha256": providers::ca_fingerprints(&p.settings.ca_certificates),
                            "key_set": set,
                            "key_updated_at": set.then(|| store::rfc3339(p.key_updated_at)),
                            "updated_at": store::rfc3339(p.updated_at),
                        })
                    })
                    .collect();
                return Ok(format!("{}\n", json!({ "providers": items })));
            }
            let rows: Vec<[String; 6]> = all
                .into_iter()
                .map(|p| {
                    let key = if p.key_updated_at > 0 {
                        store::rfc3339(p.key_updated_at)
                    } else {
                        "none".into()
                    };
                    [
                        p.name,
                        p.settings.kind,
                        p.settings.model,
                        p.settings.base_url,
                        p.settings.roles.join(","),
                        key,
                    ]
                })
                .collect();
            Ok(table(
                ["NAME", "KIND", "MODEL", "BASE URL", "ROLES", "KEY SET"],
                &rows,
            ))
        }
        ProviderCommand::Remove { name, state } => {
            let state = state.resolve_node(default)?;
            crate::opened::to_write(&state)?
                .delete_provider(&name, &Precondition::Exists, &cli_actor(), store::now())?
                .map_err(|r| refused(r, &name))?;
            let _locked = crate::node::lock_vault(&state)?;
            FileSecretStore::open(&state)
                .map_err(|e| anyhow!(e))?
                .remove_provider_key(&name)
                .map_err(|e| anyhow!("removing the key: {e}"))?;
            crate::node::publish_vault(&state, &[format!("provider/{name}")])?;
            Ok(format!("removed provider {name}\n"))
        }
        ProviderCommand::Kinds => Ok(providers::KINDS.map(|k| format!("{k}\n")).concat()),
    }
}

/// The settings `set` writes, checked as `admin_provider_put` checks them.
fn settings(
    name: &str,
    kind: String,
    model: String,
    base_url: Option<String>,
    mut roles: Vec<String>,
    run_tokens: Option<u64>,
) -> Result<Settings> {
    providers::check_name(name).map_err(|e| anyhow!(e))?;
    providers::check_model(&model).map_err(|e| anyhow!(e))?;
    let base_url = match base_url {
        Some(u) => u,
        None => providers::vendor_base_url(&kind)
            .ok_or_else(|| anyhow!("--base-url is required for a provider of kind {kind}"))?
            .to_owned(),
    };
    providers::parse_base_url(&base_url).map_err(|e| anyhow!(e))?;
    providers::check_roles(&roles).map_err(|e| anyhow!(e))?;
    let run_tokens = run_tokens.unwrap_or(providers::DEFAULT_RUN_TOKENS);
    if !(providers::MIN_RUN_TOKENS..=providers::MAX_RUN_TOKENS).contains(&run_tokens) {
        return Err(anyhow!(
            "--run-tokens must be from {} to {}",
            providers::MIN_RUN_TOKENS,
            providers::MAX_RUN_TOKENS
        ));
    }
    roles.sort();
    Ok(Settings {
        kind,
        model,
        base_url,
        roles,
        run_tokens,
        ca_certificates: String::new(),
    })
}

fn refused(refusal: Refusal, name: &str) -> anyhow::Error {
    match refusal {
        Refusal::NotFound => anyhow!("no provider named {name}"),
        Refusal::Exists => anyhow!("a provider named {name} was set up meanwhile: run it again"),
        Refusal::Stale | Refusal::KeyRequired => {
            anyhow!("provider {name} changed meanwhile: run it again")
        }
    }
}
