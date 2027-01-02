//! `salsa import guacamole`: moves a Guacamole's connections, users and groups into Salsa
//! ([`salsa_control::guacamole`] reads and maps them; this applies the plan).
//!
//! - **What it writes:** each connection group's folder with its grants (as the API's
//!   `PUT /admin/target-groups/…`), each target `salsa target add` would (audited as `cli:UID`), its
//!   password in the vault bound to it alone (as `salsa secret set`), and each person's roles
//!   granted to their email (as `salsa user grant`, which an invitation or a first sign-in
//!   holds). Nothing else: no admin role, no person's own account.
//! - **Again:** a target that exists is kept as it is (it needs no pin), and so is a secret; a
//!   grant held already is a no-op. A secret counts as the connection's only when it is bound to
//!   the target and holds Guacamole's password: one of the same name that is another target's,
//!   or holds another password (one set for its name ahead of it), is left as it is, and the
//!   password goes to the next free name (`web-1-password-2`), which the report says. So a second run, with `--pin` for the connections the
//!   first skipped, adds those and changes nothing else. A run cut short is finished by running it
//!   again. A kept target that lacks the connection's roles or doesn't name its secret is said so,
//!   with what to give it: the import never widens who reaches a target it didn't add, nor binds
//!   a password to one, since a target of the same name may be another host.
//! - **`--dry-run`** writes nothing and says what a run would do.
//! - **Output:** what it did to each connection and person, then the report (each skipped
//!   connection and person with why, each parameter left out or done differently), then what is
//!   left for the admin; `--json` prints it as one object.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use salsa_control::audit::Event;
use salsa_control::guacamole::{self, Level, Plan, Planned};
use salsa_control::inventory::{AddError, TargetKind};
use salsa_control::store;
use serde_json::{Value, json};

use crate::admin::{StateArgs, audit_now, cli_actor, finish};

#[derive(clap::Args, Debug)]
pub struct ImportArgs {
    #[command(subcommand)]
    command: ImportCommand,
}

#[derive(clap::Subcommand, Debug)]
enum ImportCommand {
    /// Import Apache Guacamole's connections, users and groups: from a dump of its database
    /// (pg_dump's or mysqldump's, of Guacamole 1.x) or its user-mapping.xml.
    ///
    /// Each SSH, VNC and RDP connection becomes a target named after it, with its password in the
    /// vault; each group a role (guac-NAME) its connections admit, and a user's own connections a
    /// role of theirs (guac-user-NAME); each user's roles are granted to their email. Each
    /// connection group is a folder of its connections, and a role that may see it and use all of
    /// them is granted on it. It prints what it did and every parameter it left out or that Salsa
    /// does its own way. Targets, secrets and folders that exist are kept, so running it again
    /// (with --pin) adds what was skipped.
    Guacamole(GuacamoleArgs),
}

#[derive(clap::Args, Debug)]
struct GuacamoleArgs {
    /// The dump (pg_dump guacamole_db, or mysqldump guacamole_db) or user-mapping.xml; - reads
    /// stdin.
    #[arg(value_name = "FILE")]
    file: PathBuf,
    /// Say what it would do, and write nothing.
    #[arg(long)]
    dry_run: bool,
    /// Grant a user who has no email in Guacamole (and whose user name isn't one) at
    /// USERNAME@DOMAIN.
    #[arg(long, value_name = "DOMAIN")]
    email_domain: Option<String>,
    /// A target's pin, for a connection Guacamole holds none for: an ssh target's SHA256:… (as
    /// ssh-keygen -lf prints it), an rdp target's certificate SHA-256 in hex. NAME is the target's
    /// name, as the report gives it. Repeat it for more.
    #[arg(long = "pin", value_name = "NAME=PIN")]
    pins: Vec<String>,
    /// Print JSON: {"source","summary","dry_run","targets":[…],"grants":[…],"notes":[…],"next":[…]};
    /// a kept target's "lacks" names the roles and the secret it doesn't have of its connection's.
    /// With connection groups, each target in one has its folder ("group"), and "folders":[…]
    /// says what became of each folder and the roles granted on it.
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    state: StateArgs,
}

/// `salsa import`.
pub fn import(args: ImportArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    match args.command {
        ImportCommand::Guacamole(args) => finish("import", run_guacamole(args, default)),
    }
}

/// What became of one target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Done {
    Added,
    /// A target of its name exists: left as it is.
    Kept,
    Skipped,
}

impl Done {
    fn as_str(self, dry_run: bool) -> &'static str {
        match (self, dry_run) {
            (Self::Added, false) => "added",
            (Self::Added, true) => "would add",
            (Self::Kept, false) => "kept",
            (Self::Kept, true) => "would keep",
            (Self::Skipped, _) => "skipped",
        }
    }
}

fn read_input(file: &PathBuf) -> Result<Vec<u8>> {
    if file.as_os_str() == "-" {
        let mut bytes = Vec::new();
        std::io::stdin()
            .read_to_end(&mut bytes)
            .context("reading stdin")?;
        return Ok(bytes);
    }
    std::fs::read(file).with_context(|| format!("reading {}", file.display()))
}

fn run_guacamole(args: GuacamoleArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    let mut options = guacamole::Options {
        today: Some(store::rfc3339(store::now())[..10].to_owned()),
        ..guacamole::Options::default()
    };
    if let Some(domain) = &args.email_domain {
        let domain = domain.trim_start_matches('@');
        salsa_control::validate::check_email(&format!("user@{domain}"))
            .map_err(|_| anyhow!("--email-domain {domain:?} isn't a domain an email can have"))?;
        options.email_domain = Some(domain.to_owned());
    }
    for pin in &args.pins {
        let (name, value) = pin
            .split_once('=')
            .ok_or_else(|| anyhow!("--pin {pin:?} must be NAME=PIN"))?;
        if options
            .pins
            .insert(name.to_owned(), value.trim().to_owned())
            .is_some()
        {
            bail!("--pin names {name} twice");
        }
    }
    let bytes = read_input(&args.file)?;
    let export = guacamole::read(&bytes).map_err(|e| anyhow!(e))?;
    let state = if args.dry_run {
        args.state.resolve(default)?
    } else {
        args.state.resolve_node(default)?
    };
    let (existing, groups) = existing_targets(&state)?;
    options.existing = existing.keys().cloned().collect();
    options.existing_groups = groups;
    let plan = guacamole::plan(&export, &options);
    // A pin for no connection is a typo, and one that isn't a pin a mistake: refused before
    // anything is written.
    let protocols: BTreeMap<&str, &str> = plan
        .targets
        .iter()
        .map(|t| (t.name.as_str(), t.protocol.as_str()))
        .collect();
    for (name, pin) in &options.pins {
        let Some(protocol) = protocols.get(name.as_str()) else {
            bail!(
                "--pin {name}: no connection is imported as {name}; the targets are {}",
                protocols.keys().copied().collect::<Vec<_>>().join(", ")
            );
        };
        guacamole::check_pin(name, protocol, pin).map_err(|e| anyhow!(e))?;
    }
    for (t, entry) in plan.importable() {
        if let Some(via) = &entry.target.files_via
            && !existing.contains_key(&t.name)
            && existing.get(via).is_some_and(|e| e.kind != TargetKind::Ssh)
        {
            bail!(
                "{via} is a target already, and not an ssh one: {}'s files connection would be \
                 named so. Rename one of them (the connection, or the target in Connections)",
                t.name
            );
        }
    }
    let vault = Vault::read(&state, &plan)?;
    let looked = look(&plan, &existing, &options.existing_groups, &vault);
    let done = if args.dry_run {
        Outcome {
            targets: looked,
            made: plan
                .folders
                .iter()
                .filter(|f| !f.exists)
                .map(|f| f.path.clone())
                .collect(),
        }
    } else {
        apply(&plan, &state, looked)?
    };
    Ok(if args.json {
        format!("{}\n", report_json(&plan, &done, args.dry_run))
    } else {
        report_text(&plan, &done, args.dry_run)
    })
}

/// A target Salsa has already: what the import compares its connection's with.
struct Existing {
    kind: TargetKind,
    roles: BTreeSet<String>,
    /// The folder it is in.
    group: Option<String>,
    password_ref: Option<String>,
    files_via: Option<String>,
}

/// The folders, each with the roles granted on it.
type Folders = BTreeMap<String, BTreeSet<String>>;

/// The store's targets by name, and its folders (none when a dry run finds no store).
fn existing_targets(state: &std::path::Path) -> Result<(BTreeMap<String, Existing>, Folders)> {
    if let store::Location::File(path) = store::store_location(state)?
        && !path.exists()
    {
        return Ok(Default::default());
    }
    let store = crate::opened::to_read(state)?;
    let targets = store
        .list_targets()?
        .into_iter()
        .map(|e| {
            (
                e.target.name,
                Existing {
                    kind: e.target.kind,
                    roles: e.roles.into_iter().collect(),
                    group: e.group,
                    password_ref: e.target.password_ref,
                    files_via: e.target.files_via,
                },
            )
        })
        .collect();
    Ok((targets, store.group_roles()?))
}

/// The vault as the import sees it: whose each secret is, and which hold the password Guacamole
/// had for a connection's target. Only a secret bound to the target and holding that password
/// is the connection's: any other of the same name (another target's, a password an earlier
/// target of that name had) is left as it is, and the password goes to a free name.
#[derive(Debug, Default)]
struct Vault {
    /// Each secret's targets.
    bound: BTreeMap<String, Vec<String>>,
    /// (secret, target): the secret is bound to the target and holds its connection's password.
    holds: BTreeSet<(String, String)>,
}

/// A secret name, for one target's password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// No secret has it.
    Free,
    /// Bound to the target, holding its connection's password.
    Ours,
    /// Bound to the target, holding another password.
    Other,
    /// Not bound to the target.
    Taken,
}

impl Vault {
    /// The vault under `state` (empty when there is none: a dry run creates nothing).
    fn read(state: &std::path::Path, plan: &Plan) -> Result<Self> {
        use salsa_keys::vault::{FileSecretStore, SecretStore as _, VAULT_DIR};
        if !state
            .join(salsa_keys::store::KEYS_DIR)
            .join(VAULT_DIR)
            .is_dir()
        {
            return Ok(Self::default());
        }
        let vault = FileSecretStore::open(state).map_err(|e| anyhow!(e))?;
        let bound = vault
            .list()
            .map_err(|e| anyhow!(e))?
            .into_iter()
            .map(|s| (s.name, s.targets))
            .collect();
        let mut holds = BTreeSet::new();
        for t in &plan.targets {
            let Some((_, password)) = &t.secret else {
                continue;
            };
            for s in vault.bound_to(&t.name).map_err(|e| anyhow!(e))? {
                if s.value.expose() == password.as_bytes() {
                    holds.insert((s.name, t.name.clone()));
                }
            }
        }
        Ok(Self { bound, holds })
    }

    fn slot(&self, name: &str, target: &str) -> Slot {
        match self.bound.get(name) {
            None => Slot::Free,
            Some(targets) if !targets.iter().any(|t| t == target) => Slot::Taken,
            Some(_) if self.holds.contains(&(name.to_owned(), target.to_owned())) => Slot::Ours,
            Some(_) => Slot::Other,
        }
    }
}

/// What became of each target, and the folders made.
struct Outcome {
    targets: BTreeMap<String, Fate>,
    made: BTreeSet<String>,
}

/// What became of one target, its secret, and what a kept one lacks of the connection's.
#[derive(Debug, Clone, Default)]
struct Fate {
    done: Option<Done>,
    secret: Option<SecretDone>,
    /// The connection's secret name, passed over: the vault's secret of that name is another
    /// target's, or holds another password.
    passed_over: Option<String>,
    /// A kept target: the connection's roles it doesn't have (granted to the connection's people).
    lacks_roles: Vec<String>,
    /// A kept target: the secret to name for the connection's password (it names none, or one it
    /// can't use), and whether the vault holds that password there already.
    lacks_secret: Option<(String, bool)>,
    /// A kept target: the files connection to name, where it has none.
    lacks_files_via: Option<String>,
    /// A kept target: the secret it names, which isn't bound to it.
    unbound: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SecretDone {
    /// Put in the vault under this name, bound to the target alone.
    Set(String),
    /// The vault holds the password under this name already, bound to the target.
    Kept(String),
    /// A kept target's own secret, bound to it, which holds another password: left as it is.
    Other(String),
}

impl SecretDone {
    fn name(&self) -> &str {
        match self {
            Self::Set(n) | Self::Kept(n) | Self::Other(n) => n,
        }
    }
}

/// What becomes of `t` before its secret: kept when a target of its name exists (and the
/// connection is one Salsa serves, also when it lacks only a pin), else added or skipped. A kept
/// one has the roles of its folder and those above it (`folders`) as its own.
fn first_look(t: &Planned, existing: &BTreeMap<String, Existing>, folders: &Folders) -> Fate {
    let Some(have) = existing.get(&t.name) else {
        return Fate {
            done: Some(if t.entry.is_ok() {
                Done::Added
            } else {
                Done::Skipped
            }),
            ..Fate::default()
        };
    };
    if t.entry.is_err() && !t.needs_pin {
        return Fate {
            done: Some(Done::Skipped),
            ..Fate::default()
        };
    }
    let inherited: BTreeSet<&String> =
        salsa_control::groups::and_above(have.group.as_deref().unwrap_or_default())
            .filter_map(|p| folders.get(p))
            .flatten()
            .collect();
    Fate {
        done: Some(Done::Kept),
        lacks_roles: t
            .roles
            .iter()
            .filter(|r| !have.roles.contains(*r) && !inherited.contains(r))
            .cloned()
            .collect(),
        lacks_files_via: (t.entry.as_ref().ok())
            .filter(|_| have.files_via.is_none())
            .and_then(|e| e.target.files_via.clone()),
        ..Fate::default()
    }
}

/// The names `t`'s password may go to, in order: the plan's, then numbered.
fn secret_names(base: &str) -> impl Iterator<Item = String> + '_ {
    (1..).map(move |n| guacamole::numbered(base, n))
}

/// Picks `t`'s secret (`r` its target's fate, `have` the secret a kept target names): sets what
/// it sets in `r`. `claimed` holds the plan's secret names and those picked: never another's.
fn pick_secret(
    t: &Planned,
    r: &mut Fate,
    have: Option<&str>,
    vault: &Vault,
    claimed: &mut BTreeSet<String>,
) {
    let Some((base, _)) = &t.secret else {
        return;
    };
    let ours = |name: &str, claimed: &BTreeSet<String>| name == base || !claimed.contains(name);
    let usable = |claimed: &BTreeSet<String>| {
        secret_names(base)
            .find(|n| ours(n, claimed) && matches!(vault.slot(n, &t.name), Slot::Free | Slot::Ours))
            .expect("a free name")
    };
    match r.done {
        Some(Done::Added) => {
            let name = usable(claimed);
            claimed.insert(name.clone());
            if name != *base {
                r.passed_over = Some(base.clone());
            }
            r.secret = Some(match vault.slot(&name, &t.name) {
                Slot::Ours => SecretDone::Kept(name),
                _ => SecretDone::Set(name),
            });
        }
        Some(Done::Kept) => {
            if let Some(have) = have {
                match vault.slot(have, &t.name) {
                    Slot::Ours => {
                        r.secret = Some(SecretDone::Kept(have.to_owned()));
                        return;
                    }
                    Slot::Other => {
                        r.secret = Some(SecretDone::Other(have.to_owned()));
                        return;
                    }
                    // A name of this connection's that no secret has: a run cut short, or an
                    // admin who gave a target made by hand the secret the report named.
                    Slot::Free
                        if ours(have, claimed)
                            && secret_names(base).take(1000).any(|n| n == have) =>
                    {
                        claimed.insert(have.to_owned());
                        r.secret = Some(SecretDone::Set(have.to_owned()));
                        return;
                    }
                    Slot::Taken => r.unbound = Some(have.to_owned()),
                    Slot::Free => {}
                }
            }
            let name = usable(claimed);
            claimed.insert(name.clone());
            let held = vault.slot(&name, &t.name) == Slot::Ours;
            r.lacks_secret = Some((name, held));
        }
        _ => {}
    }
}

/// What a run would do, or did (`apply`), before it writes: each target's fate and secret.
fn look(
    plan: &Plan,
    existing: &BTreeMap<String, Existing>,
    folders: &Folders,
    vault: &Vault,
) -> BTreeMap<String, Fate> {
    let mut claimed: BTreeSet<String> = plan
        .targets
        .iter()
        .filter_map(|t| t.secret.as_ref().map(|(n, _)| n.clone()))
        .collect();
    plan.targets
        .iter()
        .map(|t| {
            let mut r = first_look(t, existing, folders);
            let have = existing
                .get(&t.name)
                .and_then(|e| e.password_ref.as_deref());
            pick_secret(t, &mut r, have, vault, &mut claimed);
            (t.name.clone(), r)
        })
        .collect()
}

fn apply(
    plan: &Plan,
    state: &std::path::Path,
    mut targets: BTreeMap<String, Fate>,
) -> Result<Outcome> {
    use salsa_keys::vault::FileSecretStore;
    let mut store = crate::opened::to_write(state)?.audited_as(cli_actor());
    let vault = FileSecretStore::open(state).map_err(|e| anyhow!(e))?;
    // Until the secrets set here are in the store (crate::node::lock_vault).
    let _locked = crate::node::lock_vault(state)?;
    // The folders first, with their grants: the targets put in them have as their own only the
    // roles those don't give them.
    let made = plan.make_folders(&mut store, &cli_actor(), store::now())?;
    let mut published = Vec::new();
    // An ssh target before the desktops whose files it moves.
    let (ssh_first, desktops): (Vec<_>, Vec<_>) = plan
        .targets
        .iter()
        .partition(|t| (t.entry.as_ref()).map_or(true, |e| e.target.files_via.is_none()));
    for t in ssh_first.into_iter().chain(desktops) {
        let r = targets.get_mut(&t.name).expect("looked at");
        if r.done == Some(Done::Added) {
            let Ok(entry) = &t.entry else {
                unreachable!("added without an entry")
            };
            let mut entry = entry.clone();
            entry.target.password_ref = r.secret.as_ref().map(|s| s.name().to_owned());
            match store.add_target(&entry, false, store::now()) {
                Ok(_) => {}
                // Added since the store was read: kept, and not compared.
                Err(AddError::Exists(_)) => {
                    *r = Fate {
                        done: Some(Done::Kept),
                        ..Fate::default()
                    };
                }
                Err(AddError::Store(e)) => {
                    return Err(e.context(format!("adding target {}", t.name)));
                }
            }
        }
        if let (Some((_, value)), Some(SecretDone::Set(name))) = (&t.secret, &r.secret) {
            let bound = [t.name.clone()];
            let value = salsa_ipc::Secret::new(value.as_bytes().to_vec());
            vault
                .set_as(name, &bound, &value, false, false, store::now())
                .map_err(|e| anyhow!("the secret {name}: {e}"))?;
            audit_now(
                state,
                name,
                &Event::SecretSet {
                    targets: bound.to_vec(),
                    replaced: false,
                },
            )?;
            published.push(format!("secret/{name}"));
        }
    }
    if !published.is_empty() {
        crate::node::publish_vault(state, &published)?;
    }
    let actor = cli_actor();
    for g in &plan.grants {
        store.grant_to_email(&g.email, &g.roles, &actor, store::now())?;
    }
    Ok(Outcome { targets, made })
}

fn kind_name(kind: Option<TargetKind>, protocol: &str) -> &str {
    kind.map_or(protocol, |k| k.as_str())
}

/// What is left for the admin after the import: the steps Salsa's targets and people need.
fn next_steps(plan: &Plan, done: &Outcome) -> Vec<String> {
    let fate = |t: &Planned| done.targets.get(&t.name).cloned().unwrap_or_default();
    let added = |kind: TargetKind| {
        plan.importable()
            .any(|(t, e)| e.target.kind == kind && fate(t).done == Some(Done::Added))
    };
    let mut next = Vec::new();
    let skipped: Vec<&str> = plan
        .targets
        .iter()
        .filter(|t| t.needs_pin && fate(t).done == Some(Done::Skipped))
        .map(|t| t.name.as_str())
        .collect();
    if !skipped.is_empty() {
        next.push(format!(
            "Pin the hosts of {}: run the import again with --pin NAME=PIN for each (Fetch in \
             Connections' form shows a host's key or certificate).",
            skipped.join(", ")
        ));
    }
    for t in &plan.targets {
        let f = fate(t);
        if let (Some(base), Some(secret)) = (&f.passed_over, &f.secret) {
            next.push(format!(
                "The vault's {base} isn't {}'s password from Guacamole (it is another target's, \
                 or holds another password), and is left as it is: {}'s password goes to {}. \
                 Remove {base} (salsa secret remove) if nothing uses it.",
                t.name,
                t.name,
                secret.name()
            ));
        }
        if f.lacks_roles.is_empty() && f.lacks_secret.is_none() && f.lacks_files_via.is_none() {
            continue;
        }
        let mut what = Vec::new();
        if !f.lacks_roles.is_empty() {
            what.push(format!(
                "its roles {} (granted to the people Guacamole let use it)",
                f.lacks_roles.join(", ")
            ));
        }
        if let Some((secret, held)) = &f.lacks_secret {
            what.push(if *held {
                format!("its Password secret {secret} (which holds Guacamole's password already)")
            } else {
                format!(
                    "its Password secret {secret} (then run the import again, which puts \
                     Guacamole's password there)"
                )
            });
        }
        if let Some(via) = &f.lacks_files_via {
            what.push(format!("its files connection {via}"));
        }
        next.push(format!(
            "{} is a target already, and is left as it is. If it is the host of Guacamole's \
             \"{}\", give it in Connections {}; if it isn't, rename one of them.",
            t.name,
            t.from,
            what.join(", and ")
        ));
    }
    if added(TargetKind::Ssh) {
        next.push(
            "SSH hosts: a session logs in with a certificate from Salsa's SSH user CA, for the \
             principal TARGET/USER: add `salsa ca show` to each host's TrustedUserCAKeys and \
             the principal to its AuthorizedPrincipalsFile; until then the vaulted password is \
             tried after the certificate."
                .to_owned(),
        );
    }
    if added(TargetKind::Rdp) {
        next.push(
            "RDP targets log in with NTLM, as Guacamole does. Salsa's default is Kerberos: \
             switch a target in Connections once its realm and KDC are known."
                .to_owned(),
        );
    }
    if !plan.grants.is_empty() {
        next.push(
            "People: Guacamole's passwords aren't imported. Each person signs in with your \
             identity provider ([oidc]) at the email their roles are granted to, or with a \
             passkey from an invitation (Users, Invite): the roles are theirs from their first \
             sign-in."
                .to_owned(),
        );
    }
    next
}

fn report_text(plan: &Plan, done: &Outcome, dry_run: bool) -> String {
    let mut out = format!(
        "Guacamole {}: {}.{}\n\nTargets:\n",
        plan.source.as_str(),
        plan.summary,
        if dry_run {
            " Nothing was written (--dry-run)."
        } else {
            ""
        }
    );
    if plan.targets.is_empty() {
        out.push_str("  none\n");
    }
    let width = plan.targets.iter().map(|t| t.name.len()).max().unwrap_or(0);
    for t in &plan.targets {
        let f = done.targets.get(&t.name).cloned().unwrap_or_default();
        let d = f.done.unwrap_or(Done::Skipped);
        let mut line = format!(
            "  {:<10} {:<width$}  {:<6} from \"{}\"",
            d.as_str(dry_run),
            t.name,
            kind_name(t.kind(), &t.protocol),
            t.from
        );
        let mut said = Vec::new();
        if d == Done::Kept {
            said.push("a target of this name is there already, and is left as it is".to_owned());
        }
        if let (Done::Added, Some(group)) = (d, &t.group) {
            said.push(format!("in the folder {group}"));
        }
        if let Some(s) = &f.secret {
            let passed = f
                .passed_over
                .as_ref()
                .map(|b| format!(" (the vault's {b} isn't it)"))
                .unwrap_or_default();
            said.push(match (s, dry_run) {
                (SecretDone::Set(name), false) => format!("its password in the vault as {name}{passed}"),
                (SecretDone::Set(name), true) => format!("its password to the vault as {name}{passed}"),
                (SecretDone::Kept(name), _) => {
                    format!("its password is in the vault already, as {name}")
                }
                (SecretDone::Other(name), _) => format!(
                    "its secret {name} holds another password than Guacamole's, and is left as it is"
                ),
            });
        }
        if !f.lacks_roles.is_empty() {
            said.push(format!(
                "it doesn't admit the import's {}",
                f.lacks_roles.join(", ")
            ));
        }
        if let Some(name) = &f.unbound {
            said.push(format!("the secret it names, {name}, isn't bound to it"));
        }
        if let Some((secret, _)) = &f.lacks_secret {
            said.push(format!("it doesn't name the secret {secret}"));
        }
        if !said.is_empty() {
            line.push_str(": ");
            line.push_str(&said.join("; "));
        }
        out.push_str(&line);
        out.push('\n');
    }
    if !plan.folders.is_empty() {
        out.push_str("\nFolders:\n");
        let width = plan.folders.iter().map(|f| f.path.len()).max().unwrap_or(0);
        for f in &plan.folders {
            let made = done.made.contains(&f.path);
            let mut line = format!(
                "  {:<10} {:<width$}  from \"{}\"",
                folder_result(made, dry_run),
                f.path,
                f.from
            );
            let roles = f.roles.join(", ");
            match (made, f.roles.is_empty()) {
                (true, false) if dry_run => {
                    line.push_str(&format!(": {roles} to be granted on it"));
                }
                (true, false) => line.push_str(&format!(": {roles} granted on it")),
                (true, true) => {}
                (false, _) => {
                    line.push_str(": a folder of this path is there already, and is left as it is");
                    if !f.roles.is_empty() {
                        line.push_str(&format!("; {roles} granted on it already"));
                    }
                }
            }
            out.push_str(&line);
            out.push('\n');
        }
    }
    out.push_str("\nGrants:\n");
    if plan.grants.is_empty() {
        out.push_str("  none\n");
    }
    for g in &plan.grants {
        let verb = if dry_run { "would grant" } else { "granted" };
        let who = if g.from.eq_ignore_ascii_case(&g.email) {
            String::new()
        } else {
            format!(" (Guacamole's {})", g.from)
        };
        out.push_str(&format!(
            "  {verb} {} to {}{who}\n",
            g.roles.join(", "),
            g.email
        ));
    }
    if !plan.notes.is_empty() {
        out.push_str("\nReport:\n");
        let mut notes: Vec<&guacamole::Note> = plan.notes.iter().collect();
        notes.sort_by_key(|n| (n.level, n.about.clone()));
        for n in notes {
            out.push_str(&format!(
                "  {:<8} {}: {}\n",
                n.level.as_str(),
                n.about,
                n.text
            ));
        }
    }
    let next = next_steps(plan, done);
    if !next.is_empty() {
        out.push_str("\nNext:\n");
        for n in next {
            out.push_str(&format!("  - {n}\n"));
        }
    }
    out
}

/// What became of a folder: made (`made`), or kept as it was.
fn folder_result(made: bool, dry_run: bool) -> &'static str {
    match (made, dry_run) {
        (true, false) => "made",
        (true, true) => "would make",
        (false, false) => "kept",
        (false, true) => "would keep",
    }
}

fn report_json(plan: &Plan, done: &Outcome, dry_run: bool) -> Value {
    let targets: Vec<Value> = plan
        .targets
        .iter()
        .map(|t| {
            let f = done.targets.get(&t.name).cloned().unwrap_or_default();
            let d = f.done.unwrap_or(Done::Skipped);
            let skipped = d == Done::Skipped;
            let mut target = json!({
                "name": t.name,
                "from": t.from,
                "kind": kind_name(t.kind(), &t.protocol),
                "result": d.as_str(false),
                "why": if skipped { t.entry.as_ref().err() } else { None },
                "roles": (!skipped).then_some(&t.roles),
                "secret": f
                    .secret
                    .as_ref()
                    .map(SecretDone::name)
                    .or(f.lacks_secret.as_ref().map(|(name, _)| name.as_str()))
                    .or(t.secret.as_ref().filter(|_| !skipped).map(|(name, _)| name.as_str())),
                "secret_result": f.secret.as_ref().map(|s| match s {
                    SecretDone::Set(_) => "set",
                    SecretDone::Kept(_) => "kept",
                    SecretDone::Other(_) => "other",
                }),
                "lacks": (d == Done::Kept).then(|| json!({
                    "roles": f.lacks_roles,
                    "secret": f.lacks_secret.as_ref().map(|(name, _)| name),
                })),
            });
            // Only where Guacamole had connection groups: an import of none is as it was.
            if let Some(group) = &t.group {
                target["group"] = json!(group);
            }
            target
        })
        .collect();
    let grants: Vec<Value> = plan
        .grants
        .iter()
        .map(|g| json!({"from": g.from, "email": g.email, "roles": g.roles}))
        .collect();
    let notes: Vec<Value> = plan
        .notes
        .iter()
        .map(|n| {
            json!({
                "about": n.about,
                "level": match n.level {
                    Level::Skipped => "skipped",
                    Level::LeftOut => "left_out",
                    Level::Changed => "changed",
                },
                "text": n.text,
            })
        })
        .collect();
    let mut out = json!({
        "source": plan.source.as_str(),
        "summary": plan.summary,
        "dry_run": dry_run,
        "targets": targets,
        "grants": grants,
        "notes": notes,
        "next": next_steps(plan, done),
    });
    if !plan.folders.is_empty() {
        out["folders"] = plan
            .folders
            .iter()
            .map(|f| {
                json!({
                    "path": f.path,
                    "from": f.from,
                    "result": folder_result(done.made.contains(&f.path), false),
                    "roles": f.roles,
                })
            })
            .collect();
    }
    out
}
