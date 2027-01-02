//! `salsa-dev seed`: an instance of a given size in a state directory's
//! store, made at once, or added to a running dev server's (the store takes a second writer).
//!
//! - `--targets N`: `zz-0000` to `zz-NNNN`, most of them at `.invalid` addresses that never
//!   resolve (every tenth from the eighth a vnc target, from the tenth an rdp one, the rest ssh).
//!   Target `i` has the role `team-(i % roles)`.
//! - A few real ones among them (`--real`, 5 unless given): copies of the store's own targets that
//!   a dialer reaches (a dev recipe's test hosts: `dev-ssh`, `dev-vnc`…), under seeded names
//!   spread through the list, each of the last role (which `--usable` grants first), so that a
//!   seeded list has targets that open. A store with none (a new state directory) gets none.
//! - `--people N`: users `person-NNNN@seed.test`, each granted one role, `team-(p % roles)`.
//! - `--agents N`: service principals `agent-NNNN`, agent `a` with the
//!   role `team-(a % roles)`, each with a key of its own that no one holds (it never signs in).
//! - `--usable EMAIL=N`: grants EMAIL the seeded roles from the last down until they cover at
//!   least N targets (`alice@example.test=3000` on `just dev-login`, of 5,000 in 50 roles).
//! - `--folders N`: N folders four deep (`site-A/floor-A-B/wing-A-B-C/room-A-B-C-D`,
//!   [`folder_path`]), and target `i` in folder `i % N`. The folders have no roles: the targets'
//!   own roles still say who may use them.
//! - `--recordings N`: recordings `s-5eed…`, a minute apart up to now, each
//!   by a seeded person (`dev` with none) of a seeded target (`dev-ssh` with none): a terminal's,
//!   a line of output long, sealed under the state directory's recording key (made when missing,
//!   as a first start makes it) in its spool, which plays and verifies; and its row in the
//!   recordings' index, as the node whose state directory it is (`<state>/node`). Before a
//!   node's first start there is none, and its start indexes the files.
//! - `--run-recordings N`: recordings `s-4ec0…` by
//!   agent runs, each a run of its own (`ru-4ec0…`) acting for a seeded person (`dev` with none),
//!   of a seeded target, a minute apart up to now: rows of the recordings' index alone, placed on
//!   [`SEEDED_NODE`], with no file in any spool. The list and its search read them as any others;
//!   playing one finds no node to ask.
//!
//! - `--live N`: live sessions `s-11fe…`, a second apart up to now, each a
//!   seeded person's (`dev` with none) on a seeded target (`dev-ssh` with none), a desktop on a vnc
//!   or rdp one, every tenth an agent's (`sh-11fe…`): each a `session.opened` entry in the audit
//!   log, which keeps it open, placed on [`SEEDED_NODE`], with no process behind it. The live
//!   sessions' list shows them with no one attached and nothing to watch, and nothing reaches for
//!   them: no node is named so.
//! - `--audit N`: N entries appended to the audit log, a second apart up to
//!   now (never before the log's newest: in the seconds since it, then), a chain that verifies ([`audit`]): half of them `session.opened`, ten by one actor of
//!   their own, the rest by the seeded people. The log can't be rewritten, so a seed again appends
//!   N more.
//!
//! - `--runs N`: agent runs going, `ru-5eed…`, each asleep (waiting for a change), a
//!   seeded person's (`dev`'s with none), placed on [`SEEDED_NODE`]: their rows and their cards,
//!   which a list on any node shows, and nothing drives them. `--ended-runs N`: `dev`'s ended ones,
//!   `ru-e2d0…`, done, whose Runs page reads them a page at a time.
//!
//! Seeding again replaces what an earlier seed wrote, and never removes anything. The other
//! `…-at-thousands` items add their own rows here (recordings, audit entries, runs, sessions).

use std::path::Path;

use anyhow::{Context, Result, bail};
use salsa_control::audit::{Event, NewEntry};
use salsa_control::inventory::{Entry, RdpLoginInput, Source, TargetInput, TargetKind};
use salsa_control::nodes::SEEDED_NODE;
use salsa_control::store::Store;
use salsa_control::users::Identity;
use serde_json::{Value, json};

/// What to seed.
#[derive(Debug, Clone, clap::Args)]
pub struct Sizes {
    /// The state directory whose store is filled: a new one, or a running dev server's (the
    /// state directory its recipe prints).
    #[arg(long, value_name = "DIR")]
    pub state_dir: std::path::PathBuf,
    /// How many targets.
    #[arg(long, value_name = "N", default_value_t = 5_000)]
    pub targets: usize,
    /// How many roles the targets are spread over.
    #[arg(long, value_name = "N", default_value_t = 50)]
    pub roles: usize,
    /// How many people, each with one of the roles.
    #[arg(long, value_name = "N", default_value_t = 500)]
    pub people: usize,
    /// How many service principals (agents), each with one of the roles and a key no one holds.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub agents: usize,
    /// How many of the targets are copies of the store's own reachable targets.
    #[arg(long, value_name = "N", default_value_t = 5)]
    pub real: usize,
    /// The test sshd's principals file (the one a dev recipe prints: "needs NAME/USER in FILE"):
    /// each real ssh copy's `NAME/USER` is listed there once, so that its certificate is accepted.
    /// Without it, the JSON's `principals` says what the copies need.
    #[arg(long, value_name = "FILE")]
    pub principals: Option<std::path::PathBuf>,
    /// EMAIL=N: the email (a dev recipe's person) is granted the seeded roles that cover at least
    /// N targets. Repeat it for more.
    #[arg(long, value_name = "EMAIL=N")]
    pub usable: Vec<String>,
    /// How many folders four deep the targets are put in, one after another (none by default).
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub folders: usize,
    /// How many recordings: terminal recordings of the seeded targets by the
    /// seeded people, a minute apart up to now, each a small file in the spool that plays, sealed
    /// under the state directory's recording key, and its row in the recordings' index.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub recordings: usize,
    /// How many recordings by agent runs, each a run of its own acting for the seeded person
    /// `i % people`, of the seeded targets, a minute apart up to now: rows in the recordings'
    /// index alone, placed on a node no one reaches, with no file.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub run_recordings: usize,
    /// How many live sessions: rows in the store with no process behind them,
    /// of the seeded people on the seeded targets, placed on a node no one reaches.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub live: usize,
    /// How many audit entries are appended to the log, a second apart up to
    /// now (but never before its newest entry: in the seconds since it, then), chained to the
    /// entries before: every other one a terminal's `session.opened`, the rest
    /// `session.closed`, `run.message` and `login.signed_in` in turn, by the seeded people (fifty
    /// actors of the seed's own with none), and ten of the opens by one actor of their own
    /// (`audit.few` in the JSON), spread through them. Each seed appends them anew.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub audit: usize,
    /// How many agent runs going: each asleep, waiting for a change, placed on a
    /// node no one reaches (nothing drives it), run `i` the seeded person `i % people`'s (`dev`'s
    /// with none), a minute apart up to now.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub runs: usize,
    /// How many ended agent runs of `dev`'s (`--dev`'s person, whose Runs page reads
    /// them), done, a minute apart up to now.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub ended_runs: usize,
}

/// A pin that no host has: the seeded ssh targets' host trust.
const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
/// A certificate pin that no host has: the seeded rdp targets'.
const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The name of target `i` of `n`: `zz-` and at least four digits, as wide as the largest.
pub fn target_name(i: usize, n: usize) -> String {
    let width = n.saturating_sub(1).to_string().len().max(4);
    format!("zz-{i:0width$}")
}

/// The path of folder `k` of `n`, four deep: `k`'s digits in base `b`, the least `b` whose
/// fourth power is at least `n`, name each level (`site-0/floor-0-1/wing-0-1-2/room-0-1-2-3`).
pub fn folder_path(k: usize, n: usize) -> String {
    let mut base = 1;
    while base * base * base * base < n {
        base += 1;
    }
    let digits = [
        k / (base * base * base) % base,
        k / (base * base) % base,
        k / base % base,
        k % base,
    ];
    let mut path = String::new();
    for (level, name) in ["site", "floor", "wing", "room"].iter().enumerate() {
        if level > 0 {
            path.push('/');
        }
        path.push_str(name);
        for d in &digits[..=level] {
            path.push_str(&format!("-{d}"));
        }
    }
    path
}

/// The name of role `r`.
pub fn role_name(r: usize) -> String {
    format!("team-{r:02}")
}

/// Target `i`'s input: an unreachable ssh, vnc or rdp target with role `role`.
fn unreachable(name: &str, i: usize, role: String) -> TargetInput {
    let ssh = TargetInput {
        group: None,
        client: false,
        client_of: None,
        name: name.to_owned(),
        kind: TargetKind::Ssh,
        host: Some(format!("{name}.seed.invalid")),
        port: Some(22),
        url: None,
        headers: Vec::new(),
        user: "seed".into(),
        host_key_sha256: Some(PIN.into()),
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: None,
        osc52: None,
        osc8_schemes: None,
        roles: vec![role],
        tags: Vec::new(),
        cert_sha256: None,
        cert_ca: None,
        clipboard: None,
        clipboard_max_bytes: None,
        clipboard_formats: None,
        clipboard_max_image_bytes: None,
        files: None,
        files_via: None,
        class: None,
        audio: None,
        session_hosts: Vec::new(),
        rdp_login: RdpLoginInput::default(),
    };
    match i % 10 {
        7 => TargetInput {
            kind: TargetKind::Vnc,
            port: Some(5900),
            user: String::new(),
            host_key_sha256: None,
            password_ref: Some("seed-vnc".into()),
            ..ssh
        },
        9 => TargetInput {
            kind: TargetKind::Rdp,
            port: Some(3389),
            host_key_sha256: None,
            password_ref: Some("seed-rdp".into()),
            cert_sha256: Some(CERT.into()),
            rdp_login: RdpLoginInput {
                auth: Some("ntlm".into()),
                ..RdpLoginInput::default()
            },
            ..ssh
        },
        _ => ssh,
    }
}

/// `EMAIL=N`, parsed: the email lowercased.
fn usable(text: &str) -> Result<(String, usize)> {
    let (email, n) = text
        .split_once('=')
        .with_context(|| format!("--usable {text:?} isn't EMAIL=N"))?;
    let n = n
        .parse()
        .with_context(|| format!("--usable {text:?}: {n:?} isn't a count"))?;
    if !email.contains('@') {
        bail!("--usable {text:?}: {email:?} isn't an email");
    }
    Ok((email.to_ascii_lowercase(), n))
}

/// Seeds the store of `sizes.state_dir`, and says what it wrote: one JSON object.
pub fn seed(sizes: &Sizes) -> Result<Value> {
    let (n, roles) = (sizes.targets, sizes.roles);
    if roles == 0 && (n > 0 || sizes.people > 0 || sizes.agents > 0) {
        bail!("--roles must be at least 1 to seed targets, people or agents");
    }
    let usable: Vec<(String, usize)> = sizes
        .usable
        .iter()
        .map(|u| usable(u))
        .collect::<Result<_>>()?;
    let now = salsa_control::store::now();
    let mut store = open(&sizes.state_dir)?;

    // The real ones: the store's own targets that a dialer reaches by an address, before any of
    // this seed's (whose names it replaces) are counted.
    let own: Vec<Entry> = store
        .list_targets()?
        .into_iter()
        .filter(|e| {
            let t = &e.target;
            !t.name.starts_with("zz-")
                && t.sandbox.is_none()
                && !t.client
                // An ssh target through a client names its computer's target, at port 0.
                && ((!t.ssh.host.is_empty() && t.ssh.port != 0) || t.websocket.is_some())
        })
        .collect();
    let real = if own.is_empty() { 0 } else { sizes.real.min(n) };
    // Spread through the list, from the middle of each of `real` stretches, each on the next target
    // of the last role, which `--usable` grants first: the person seeded to use targets opens them.
    // Each at an index of its own: a few targets in many roles can put two on one.
    let last = roles.max(1) - 1;
    let mut real_at: Vec<usize> = Vec::with_capacity(real);
    for k in 0..real {
        let mid = (2 * k + 1) * n / (2 * real);
        let at = mid - mid % roles.max(1) + last;
        let free = |i: &usize| *i < n && !real_at.contains(i);
        let at = [at, mid]
            .into_iter()
            .chain(0..n)
            .find(free)
            .expect("real is at most n");
        real_at.push(at);
    }

    let group_of =
        |i: usize| (sizes.folders > 0).then(|| folder_path(i % sizes.folders, sizes.folders));
    let mut entries = Vec::with_capacity(n);
    let mut reals = Vec::new();
    let mut principals = Vec::new();
    for i in 0..n {
        let name = target_name(i, n);
        let role = role_name(i % roles.max(1));
        if let Some(k) = real_at.iter().position(|&at| at == i) {
            let copy = &own[k % own.len()];
            let mut target = copy.target.clone();
            target.name = name.clone();
            reals.push(json!({"name": name, "copy_of": copy.target.name}));
            if target.kind == TargetKind::Ssh && target.websocket.is_none() {
                principals.push(format!("{name}/{}", target.ssh.user));
            }
            entries.push(Entry {
                group: group_of(i),
                target,
                roles: vec![role],
                source: Source::Cli,
            });
            continue;
        }
        let mut entry = unreachable(&name, i, role)
            .check()
            .map_err(|e| anyhow::anyhow!("seeding {name}: {e}"))?;
        entry.group = group_of(i);
        entries.push(entry);
    }
    store.add_targets(&entries, now)?;
    if let Some(file) = &sizes.principals {
        list_principals(file, &principals)?;
    }

    let mut people = Vec::with_capacity(sizes.people);
    for p in 0..sizes.people {
        let email = format!("person-{p:04}@seed.test");
        let id = store.upsert_user(
            &Identity {
                issuer: "https://seed.invalid".into(),
                subject: format!("person-{p:04}"),
                email: Some(email.clone()),
                email_verified: true,
                name: Some(format!("Person {p:04}")),
            },
            now,
        )?;
        people.push(id);
        store.grant(&email, &role_name(p % roles), now)?;
    }
    agents(&mut store, sizes.agents, roles, now)?;
    let recordings = recordings(&mut store, sizes, &people, now)?;
    run_recordings(&mut store, sizes, &people, now)?;
    live(&sizes.state_dir, sizes, &people, now)?;
    let audit = audit(&mut store, sizes.audit, &people, now)?;
    runs(&sizes.state_dir, sizes, &people, now)?;

    // Target i has role i % roles: role r has the targets below n that are r mod roles.
    let per_role = |r: usize| n / roles.max(1) + usize::from(r < n % roles.max(1));
    let mut granted = serde_json::Map::new();
    for (email, want) in usable {
        let mut covered = 0;
        let mut given = Vec::new();
        for r in (0..roles).rev() {
            if covered >= want {
                break;
            }
            covered += per_role(r);
            given.push(role_name(r));
        }
        if covered < want {
            bail!("--usable {email}={want}: the seed has {n} targets");
        }
        store.grant_roles(&email, &given, now)?;
        granted.insert(email, json!({"targets": covered, "roles": given}));
    }

    Ok(json!({
        "state_dir": sizes.state_dir,
        "targets": n,
        "roles": roles,
        "people": sizes.people,
        "agents": sizes.agents,
        "folders": sizes.folders,
        "real": reals,
        "principals": principals,
        "usable": granted,
        "recordings": recordings,
        "run_recordings": sizes.run_recordings,
        "live": sizes.live,
        "audit": audit,
        "runs": sizes.runs,
        "ended_runs": sizes.ended_runs,
    }))
}

/// Adds `n` service principals, `agent-NNNN`, agent `a` with role `a % roles`, each with a key of
/// its own made of its number (off the curve: the store holds a key and only a signature checks
/// it). One seeded already is left as it is.
fn agents(store: &mut Store, n: usize, roles: usize, now: i64) -> Result<()> {
    for a in 0..n {
        let mut point = vec![4, 0x5e];
        point.extend((a as u64).to_be_bytes());
        point.resize(65, 0xed);
        let jwk = salsa_control::ticket::pop::Jwk::from_point(&point).context("an agent's key")?;
        let name = format!("agent-{a:04}");
        match store.add_principal(&name, &jwk, &[role_name(a % roles)], now) {
            Ok(_) | Err(salsa_control::principals::AddError::Exists(_)) => {}
            Err(e) => bail!("seeding {name}: {e}"),
        }
    }
    Ok(())
}

/// The actor of ten of the seeded audit entries.
pub const AUDIT_FEW: &str = "u-5eedf000000000000000000a";
/// The action of every other seeded audit entry.
pub const AUDIT_ACTION: &str = "session.opened";
/// The entries the seed appends in one write.
const AUDIT_BATCH: usize = 20_000;

/// Seeded audit entry `i` of `n`, at Unix seconds `at`: by `actors` in turn, but for ten of the
/// opens, [`AUDIT_FEW`]'s. Its subject is its session's, `s-5eed` and the session's number.
pub fn audit_entry(i: usize, n: usize, actors: &[String], at: i64) -> NewEntry {
    let actor = if audit_few(i, n) {
        AUDIT_FEW.to_owned()
    } else {
        actors[i % actors.len()].clone()
    };
    let event = match (i % 2, i / 2 % 3) {
        (0, _) => Event::SessionOpened {
            kind: "terminal",
            target: format!("zz-{:04}", i / 2 % 5000),
            ssh_user: "seed".into(),
            handle: None,
            user: None,
        },
        (_, 0) => Event::SessionClosed {
            kind: "terminal",
            reason: "ended".into(),
        },
        (_, 1) => Event::RunMessage { chars: 42 },
        _ => Event::LoginSignedIn {
            method: "oidc",
            address: format!("192.0.2.{}", i % 250 + 1),
        },
    };
    (actor, audit_subject(i), event, at)
}

/// Whether seeded audit entry `i` of `n` is [`AUDIT_FEW`]'s: ten opens a tenth of the log apart.
fn audit_few(i: usize, n: usize) -> bool {
    let apart = ((n / 10) & !1).max(2);
    i.is_multiple_of(apart) && i / apart < 10
}

/// The subject of seeded audit entry `i`: its session's, `s-5eed` and 20 hex digits.
pub fn audit_subject(i: usize) -> String {
    format!("s-5eed{:020x}", i / 2)
}

/// Appends `n` audit entries, a second apart up to `now`, by `people` (fifty of the seed's own
/// when there are none), in writes of [`AUDIT_BATCH`]: what it appended, as JSON.
fn audit(store: &mut Store, n: usize, people: &[String], now: i64) -> Result<Value> {
    if n == 0 {
        return Ok(Value::Null);
    }
    let own: Vec<String>;
    let actors = if people.is_empty() {
        own = (0..50).map(|i| format!("u-5eed{i:020x}")).collect();
        &own
    } else {
        people
    };
    // A second apart up to now, but never before the log's newest entry: a log whose time goes
    // back is one whose clock went back, which the filters' time spans allow for by reading more
    // (`salsa_control::audit`'s keys). After it, they share the seconds since.
    let newest = store
        .audit_entries(1)?
        .pop()
        .and_then(|e| salsa_control::store::parse_rfc3339(&e.at));
    let first_at = newest.map_or(now - n as i64 + 1, |at| (now - n as i64 + 1).max(at));
    let width = i128::from((now - first_at + 1).max(1));
    let at_of = |i: usize| first_at + (i as i128 * width / n as i128) as i64;
    let from = store.audit_head()?.0 + 1;
    let mut head = 0;
    let mut entries = Vec::with_capacity(AUDIT_BATCH.min(n));
    for start in (0..n).step_by(AUDIT_BATCH) {
        entries.clear();
        entries.extend(
            (start..(start + AUDIT_BATCH).min(n)).map(|i| audit_entry(i, n, actors, at_of(i))),
        );
        head = store.audit_append_many(&entries)?;
    }
    let few = (0..n).filter(|&i| audit_few(i, n)).count();
    Ok(json!({
        "entries": n,
        "from": from,
        "head": head,
        "first_at": salsa_control::store::rfc3339(first_at),
        "last_at": salsa_control::store::rfc3339(at_of(n - 1)),
        "few": AUDIT_FEW,
        "few_entries": few,
        "action": AUDIT_ACTION,
        "action_entries": n.div_ceil(2),
        "subject": audit_subject(n / 2),
    }))
}

/// Seeded recording `i`'s id: `s-5eed` and 20 hex digits.
pub fn recording_id(i: usize) -> String {
    format!("s-5eed{i:020x}")
}

/// Writes `sizes.recordings` recordings in the spool, and their rows: how many rows it wrote (none
/// before the node's first start, whose start indexes the files).
fn recordings(store: &mut Store, sizes: &Sizes, people: &[String], now: i64) -> Result<usize> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let n = sizes.recordings;
    if n == 0 {
        return Ok(0);
    }
    let state = &sizes.state_dir;
    let spool = salsa_edge::spool_dir(state);
    let keys = salsa_keys::recording::path(state);
    for dir in [spool.as_path(), keys.parent().unwrap_or(state)] {
        if !dir.is_dir() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .with_context(|| format!("making {}", dir.display()))?;
        }
    }
    let (key, _) = salsa_keys::RecordingKey::open_or_create(state).map_err(anyhow::Error::msg)?;
    let node = salsa_edge::cluster::node_name(state);
    let mut rows = Vec::with_capacity(if node.is_some() { n } else { 0 });
    for i in 0..n {
        let id = recording_id(i);
        let principal = people
            .get(i % people.len().max(1))
            .map_or("dev", String::as_str);
        let target = if sizes.targets > 0 {
            target_name(i % sizes.targets, sizes.targets)
        } else {
            "dev-ssh".to_owned()
        };
        let (data_key, wrapped) = key.new_data_key(&id).map_err(anyhow::Error::msg)?;
        let header = salsa_rec::Header {
            recording: id.clone(),
            kind: "terminal".into(),
            target: target.clone(),
            ssh_user: "seed".into(),
            principal: principal.to_owned(),
            user: None,
            started_at: salsa_control::store::rfc3339(now - 60 * (n - i) as i64),
            cols: 80,
            rows: 24,
            mode: "best_effort".into(),
            input: false,
            freeze_after_s: 30,
            key: salsa_rec::HeaderKey {
                alg: salsa_rec::KEY_ALG.into(),
                kek: key.kek().to_owned(),
                wrapped: salsa_rec::encode_wrapped(&wrapped),
            },
        };
        let mut file = header.to_bytes();
        let data_key = salsa_rec::DataKey::from_bytes(data_key.as_ref()).context("a data key")?;
        let mut sealer = salsa_rec::Sealer::new(&data_key, salsa_rec::sha256(&file));
        let mut plain = Vec::new();
        let output = format!("seeded recording {i} of {target}\r\n");
        salsa_rec::encode_record(&mut plain, 1000, salsa_rec::kind::OUTPUT, output.as_bytes());
        salsa_rec::encode_record(
            &mut plain,
            2_000_000,
            salsa_rec::kind::EVENT,
            br#"{"event":"end","reason":"closed"}"#,
        );
        let meta = salsa_rec::SegmentMeta {
            t_first_us: 1000,
            t_last_us: 2_000_000,
            records: 2,
            last: true,
        };
        sealer.seal(&plain, meta, &mut file);
        let path = salsa_rec::recording_path(&spool, &id);
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, &file))
            .with_context(|| format!("writing {}", path.display()))?;
        if let Some(node) = &node {
            rows.push(salsa_control::recordings::RecordingRow {
                id,
                node: node.clone(),
                kind: header.kind,
                target,
                principal: header.principal,
                user: None,
                started_at: header.started_at,
                end: Some(salsa_control::recordings::RecordingEnd {
                    complete: true,
                    duration_ms: 2000,
                    bytes: file.len() as u64,
                }),
            });
        }
    }
    store.put_recordings(&rows)?;
    Ok(rows.len())
}

/// Seeded run recording `i`'s id: `s-4ec0` and 20 hex digits; its run's is `ru-` and the same.
pub fn run_recording_id(i: usize) -> String {
    format!("s-4ec0{i:020x}")
}

/// The run recordings the seed writes in one transaction: the store has a second writer, the
/// running server's, whose writes wait for each.
const RUN_RECORDINGS_BATCH: usize = 20_000;

/// Writes `sizes.run_recordings` rows of recordings by runs of their own, on [`SEEDED_NODE`].
fn run_recordings(store: &mut Store, sizes: &Sizes, people: &[String], now: i64) -> Result<()> {
    let n = sizes.run_recordings;
    let rows: Vec<_> = (0..n)
        .map(|i| {
            let id = run_recording_id(i);
            let user = people
                .get(i % people.len().max(1))
                .map_or("dev", String::as_str);
            salsa_control::recordings::RecordingRow {
                principal: format!("ru-{}/for:{user}", &id[2..]),
                id,
                node: SEEDED_NODE.to_owned(),
                kind: "agent".into(),
                target: if sizes.targets > 0 {
                    target_name(i % sizes.targets, sizes.targets)
                } else {
                    "dev-ssh".to_owned()
                },
                user: None,
                started_at: salsa_control::store::rfc3339(now - 60 * (n - i) as i64 - 30),
                end: Some(salsa_control::recordings::RecordingEnd {
                    complete: true,
                    duration_ms: 2000,
                    bytes: 0,
                }),
            }
        })
        .collect();
    for batch in rows.chunks(RUN_RECORDINGS_BATCH) {
        store
            .put_recordings(batch)
            .context("writing the run recordings")?;
    }
    Ok(())
}

/// Seeded live session `i`'s id: `s-11fe` and 20 hex digits.
pub fn live_id(i: usize) -> String {
    format!("s-11fe{i:020x}")
}

/// Writes `sizes.live` live sessions: each one's `session.opened`, in one transaction, through a
/// connection of its own, [`SEEDED_NODE`]'s, which places them there.
fn live(state_dir: &Path, sizes: &Sizes, people: &[String], now: i64) -> Result<()> {
    use salsa_control::audit::Event;
    let n = sizes.live;
    if n == 0 {
        return Ok(());
    }
    let entries: Vec<_> = (0..n)
        .map(|i| {
            let principal = people
                .get(i % people.len().max(1))
                .map_or("dev", String::as_str);
            let (target, desktop) = if sizes.targets > 0 {
                let t = i % sizes.targets;
                (target_name(t, sizes.targets), matches!(t % 10, 7 | 9))
            } else {
                ("dev-ssh".to_owned(), false)
            };
            let agent = i % 10 == 3;
            let event = Event::SessionOpened {
                kind: match (agent, desktop) {
                    (true, _) => "agent",
                    (false, true) => "desktop",
                    (false, false) => "terminal",
                },
                target,
                ssh_user: "seed".into(),
                handle: agent.then(|| format!("sh-11fe{i:020x}")),
                user: None,
            };
            (
                principal.to_owned(),
                live_id(i),
                event,
                now - (n - i) as i64,
            )
        })
        .collect();
    open(state_dir)?
        .on_node(SEEDED_NODE.to_owned())
        .audit_append_all(&entries)
        .context("writing the live sessions")
}

/// Seeded run `i`'s id: `ru-5eed` and 20 hex digits (an ended one's `ru-e2d0…`).
pub fn run_id(i: usize, ended: bool) -> String {
    format!("ru-{}{i:020x}", if ended { "e2d0" } else { "5eed" })
}

/// Writes `sizes.runs` runs going and `sizes.ended_runs` ended ones, through a connection of
/// [`SEEDED_NODE`]'s, which places them there: each its row and its card (the API's `Run`, which a
/// list on any node shows), and no events. A run going sleeps, waiting for a change; nothing
/// drives it, as no node is named so, and a command to it is answered that its node didn't.
fn runs(state_dir: &Path, sizes: &Sizes, people: &[String], now: i64) -> Result<()> {
    if sizes.runs == 0 && sizes.ended_runs == 0 {
        return Ok(());
    }
    let mut store = open(state_dir)?.on_node(SEEDED_NODE.to_owned());
    let target = |i: usize| {
        if sizes.targets > 0 {
            target_name(i % sizes.targets, sizes.targets)
        } else {
            "dev-ssh".to_owned()
        }
    };
    let going = (0..sizes.runs).map(|i| {
        let owner = people
            .get(i % people.len().max(1))
            .map_or("dev", String::as_str);
        (
            run_id(i, false),
            owner.to_owned(),
            target(i),
            now - 60 * (sizes.runs - i) as i64,
            false,
        )
    });
    let ended = (0..sizes.ended_runs).map(|i| {
        (
            run_id(i, true),
            "dev".to_owned(),
            target(i),
            now - 60 * (sizes.ended_runs - i) as i64,
            true,
        )
    });
    for (id, owner, target, at, ended) in going.chain(ended) {
        let rfc = salsa_control::store::rfc3339;
        let task = format!("Watch {target} until its disk has room");
        let spec = json!({"task": task, "target": target, "desktop": false, "provider": "seed",
            "kind": "anthropic", "model": "seed", "budget": 2_000_000});
        let wait = (!ended).then(|| {
            json!({"what": "room on the disk", "check_every": 60,
            "until": rfc(now + 86_400), "next_check": rfc(now + 60), "checks": 0})
        });
        let card = json!({
            "id": id, "task": task, "target": target, "kind": "terminal", "provider": "seed",
            "model": "seed", "targets": [target], "state": if ended { "done" } else { "sleeping" },
            "session": null, "sessions": [], "waiting": null, "wait": wait, "tokens": 1560,
            "budget": 2_000_000, "skill": null, "created_at": rfc(at),
            "ended_at": ended.then(|| rfc(at + 30)), "since": (!ended).then(|| rfc(at + 30)),
            "step": null, "answer": null, "summary": ended.then_some("Done."),
            "ended_reason": null, "failed_step": null,
        });
        let row = salsa_control::runs::RunRow {
            id,
            owner,
            spec: spec.to_string(),
            state: if ended { "done" } else { "sleeping" }.into(),
            tokens: 1560,
            created_at: at,
            ended_at: ended.then_some(at + 30),
            stopped_by: None,
            unread: "[]".into(),
            wait: None,
            card: Some(card.to_string()),
        };
        store.put_run(&row, &[], 0).context("writing the runs")?;
    }
    Ok(())
}

/// Appends each of `principals` that `file` doesn't list yet, a line each.
fn list_principals(file: &Path, principals: &[String]) -> Result<()> {
    use std::io::Write as _;
    let listed =
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let mut out = std::fs::OpenOptions::new()
        .append(true)
        .open(file)
        .with_context(|| format!("opening {}", file.display()))?;
    let mut text = String::new();
    if !listed.is_empty() && !listed.ends_with('\n') {
        text.push('\n');
    }
    for p in principals {
        if !listed.lines().any(|l| l.trim() == p) {
            text.push_str(p);
            text.push('\n');
        }
    }
    out.write_all(text.as_bytes())
        .with_context(|| format!("writing {}", file.display()))
}

fn open(state_dir: &Path) -> Result<Store> {
    Store::open(state_dir).with_context(|| format!("opening {}'s store", state_dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use salsa_control::Principal;
    use salsa_control::inventory::TargetQuery;

    /// As many real ones as asked for, each once, when a few targets in several roles would put
    /// two at one place (10 targets in 3 roles: the second and the third at zz-0005).
    #[test]
    fn seed_places_each_real_one_apart() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let mut store = Store::open(&state).unwrap();
        let mut dev = unreachable("dev-ssh", 0, "ops".into());
        dev.host = Some("127.0.0.1".into());
        store.add_target(&dev.check().unwrap(), false, 1).unwrap();
        drop(store);
        let sizes = Sizes {
            principals: None,
            state_dir: state,
            targets: 10,
            roles: 3,
            people: 0,
            agents: 0,
            real: 5,
            usable: Vec::new(),
            folders: 0,
            recordings: 0,
            run_recordings: 0,
            live: 0,
            audit: 0,
            runs: 0,
            ended_runs: 0,
        };
        let said = seed(&sizes).unwrap();
        let mut names: Vec<&str> = said["real"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        assert_eq!(names.len(), 5, "{said}");
        names.dedup();
        assert_eq!(names.len(), 5, "{said}");
        assert_eq!(said["principals"].as_array().unwrap().len(), 5, "{said}");
    }

    /// The recordings, each in the spool, which verifies under the state
    /// directory's recording key, and in the index as the state directory's node's, newest first.
    #[test]
    fn seed_makes_recordings_that_play_and_are_indexed() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        drop(Store::open(&state).unwrap());
        std::fs::write(state.join("node"), r#"{"name":"n1","id":"x"}"#).unwrap();
        let sizes = Sizes {
            principals: None,
            state_dir: state.clone(),
            targets: 10,
            roles: 2,
            people: 3,
            agents: 0,
            real: 0,
            usable: Vec::new(),
            folders: 0,
            recordings: 20,
            run_recordings: 0,
            live: 0,
            audit: 0,
            runs: 0,
            ended_runs: 0,
        };
        let said = seed(&sizes).unwrap();
        assert_eq!(said["recordings"], 20);
        let store = Store::open(&state).unwrap();
        let page = store
            .recording_page(&salsa_control::recordings::RecordingQuery {
                limit: 3,
                ..Default::default()
            })
            .unwrap();
        let ids: Vec<&str> = page.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, [recording_id(19), recording_id(18), recording_id(17)]);
        assert_eq!(page[0].node, "n1");
        assert_eq!(page[0].target, "zz-0009");
        let key = salsa_keys::RecordingKey::open(&state).unwrap();
        let id = recording_id(19);
        let data = std::fs::read(salsa_rec::recording_path(
            &salsa_edge::spool_dir(&state),
            &id,
        ))
        .unwrap();
        assert_eq!(page[0].end.unwrap().bytes, data.len() as u64);
        let mut output = Vec::new();
        let verified = salsa_rec::verify(
            &data,
            &id,
            |h| {
                let opened = key
                    .open_data_key(&id, &h.key.kek, &h.wrapped_key().unwrap())
                    .map_err(salsa_rec::ReadError::Key)?;
                Ok(salsa_rec::DataKey::from_bytes(opened.as_slice()).unwrap())
            },
            |r| {
                if r.kind == salsa_rec::kind::OUTPUT {
                    output.extend_from_slice(r.payload);
                }
            },
        )
        .unwrap();
        assert_eq!(verified.state(), "complete");
        assert_eq!(output, b"seeded recording 19 of zz-0009\r\n");
        // Again: the same rows, the files rewritten.
        assert_eq!(seed(&sizes).unwrap(), said);
        assert_eq!(store.recordings().unwrap().len(), 20);
    }

    /// The run recordings, each by a run of its own for
    /// a seeded person, rows on the seed's node with no file; listed among the others, and a run's
    /// id finds its recording.
    #[test]
    fn seed_makes_recordings_by_runs_of_their_own() {
        use salsa_control::recordings::RecordingQuery;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        drop(Store::open(&state).unwrap());
        let sizes = Sizes {
            principals: None,
            state_dir: state.clone(),
            targets: 10,
            roles: 2,
            people: 3,
            agents: 0,
            real: 0,
            usable: Vec::new(),
            folders: 0,
            recordings: 0,
            run_recordings: 30,
            live: 0,
            audit: 0,
            runs: 0,
            ended_runs: 0,
        };
        let said = seed(&sizes).unwrap();
        assert_eq!(said["run_recordings"], 30);
        let store = Store::open(&state).unwrap();
        let all = store.recordings().unwrap();
        assert_eq!(all.len(), 30);
        assert_eq!(all[0].id, run_recording_id(29));
        let people: std::collections::BTreeSet<&str> = all
            .iter()
            .map(|r| r.principal.split_once("/for:").unwrap().1)
            .collect();
        assert_eq!(people.len(), 3);
        assert!(people.iter().all(|p| p.starts_with("u-")), "{people:?}");
        for r in &all {
            assert_eq!(r.node, SEEDED_NODE);
            assert_eq!(
                r.principal,
                format!(
                    "ru-{}/for:{}",
                    &r.id[2..],
                    r.principal.split_once("/for:").unwrap().1
                )
            );
            assert!(!salsa_rec::recording_path(&salsa_edge::spool_dir(&state), &r.id).exists());
        }
        let run = format!("ru-{}", &run_recording_id(7)[2..]);
        let found = store
            .recording_page(&RecordingQuery {
                q: Some(&run),
                limit: 10,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, run_recording_id(7));
        // Again: the same rows, dated from the second seed's now (a second later, if one has
        // passed between them).
        assert_eq!(seed(&sizes).unwrap(), said);
        let again = store.recordings().unwrap();
        assert_eq!(again.len(), all.len());
        for (again, first) in again.into_iter().zip(&all) {
            assert!(again.started_at >= first.started_at, "{again:?} {first:?}");
            let again = salsa_control::recordings::RecordingRow {
                started_at: first.started_at.clone(),
                ..again
            };
            assert_eq!(&again, first);
        }
    }

    /// The instance the item names: 5,000 targets, 50 roles, 500 people, alice able to use 3,000
    /// (zz-4999 among them), and a real target copied among them when the store has one.
    #[test]
    fn seed_makes_an_instance_of_thousands() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let mut store = Store::open(&state).unwrap();
        let mut dev = unreachable("dev-ssh", 0, "ops".into());
        dev.host = Some("127.0.0.1".into());
        store.add_target(&dev.check().unwrap(), false, 1).unwrap();
        drop(store);
        let principals = dir.path().join("principals");
        std::fs::write(&principals, "dev-ssh/seed").unwrap();
        let sizes = Sizes {
            principals: Some(principals.clone()),
            state_dir: state.clone(),
            targets: 5_000,
            roles: 50,
            people: 500,
            agents: 120,
            real: 5,
            usable: vec!["Alice@example.test=3000".into()],
            folders: 0,
            recordings: 0,
            run_recordings: 0,
            live: 0,
            audit: 0,
            runs: 0,
            ended_runs: 0,
        };
        let said = seed(&sizes).unwrap();
        assert_eq!(said["usable"]["alice@example.test"]["targets"], 3_000);
        assert_eq!(said["real"].as_array().unwrap().len(), 5);
        assert_eq!(said["real"][0]["name"], "zz-0549");
        assert_eq!(said["real"][0]["copy_of"], "dev-ssh");
        assert_eq!(said["principals"][0], "zz-0549/seed");
        // Again: the same instance, nothing added twice.
        assert_eq!(seed(&sizes).unwrap(), said);
        let listed = std::fs::read_to_string(&principals).unwrap();
        assert_eq!(listed.lines().count(), 6, "{listed}");
        assert!(
            listed.starts_with("dev-ssh/seed\nzz-0549/seed\n"),
            "{listed}"
        );

        let mut store = Store::open(&state).unwrap();
        let alice = store
            .upsert_user(
                &Identity {
                    issuer: "https://idp.example".into(),
                    subject: "alice".into(),
                    email: Some("alice@example.test".into()),
                    email_verified: true,
                    name: None,
                },
                1,
            )
            .unwrap();
        let alice = Principal::User(alice);
        let mut seen = 0;
        let mut after: Option<String> = None;
        loop {
            let page = store
                .usable_targets_page(
                    &alice,
                    &TargetQuery {
                        after: after.as_deref(),
                        limit: 500,
                        ..TargetQuery::default()
                    },
                )
                .unwrap();
            let Some(last) = page.last() else { break };
            after = Some(last.name.clone());
            seen += page.len();
        }
        assert_eq!(seen, 3_000);
        let found = store
            .usable_targets_page(
                &alice,
                &TargetQuery {
                    q: Some("zz-4999"),
                    limit: 51,
                    ..TargetQuery::default()
                },
            )
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, TargetKind::Rdp);
        let real = store.target("zz-0549").unwrap().unwrap();
        assert_eq!(real.ssh.host, "127.0.0.1");
        let all = store
            .usable_targets_page(
                &Principal::Dev,
                &TargetQuery {
                    q: Some("zz-"),
                    after: Some("zz-4998"),
                    limit: 51,
                    ..TargetQuery::default()
                },
            )
            .unwrap();
        assert_eq!(all.len(), 1);
        // The people and the agents hold the roles: team-07 has people 7, 57… and agents 7, 57
        // and 107, once each though seeded twice.
        let roles = store.role_holders(Some("team-06"), 1).unwrap();
        assert_eq!(roles[0].role, "team-07");
        assert_eq!(roles[0].emails.count, 10);
        assert_eq!(roles[0].emails.first[0], "person-0007@seed.test");
        assert_eq!(
            roles[0].principals.first,
            ["agent-0007", "agent-0057", "agent-0107"]
        );
        assert_eq!(roles[0].targets.count, 100);
    }

    /// `--audit` appends a chain that verifies, after the entries there, with
    /// the keys the filters read: ten entries of the few's, half of them opens, a subject's two.
    #[test]
    fn seed_appends_an_audit_log_that_verifies() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let mut store = Store::open(&state).unwrap();
        store
            .audit_append("u-0", "s-0", &Event::RunMessage { chars: 1 }, 1)
            .unwrap();
        let before = store.audit_head().unwrap().0;
        drop(store);
        let sizes = Sizes {
            principals: None,
            state_dir: state.clone(),
            targets: 0,
            roles: 1,
            people: 0,
            agents: 0,
            real: 0,
            usable: vec![],
            folders: 0,
            recordings: 0,
            run_recordings: 0,
            live: 0,
            audit: 45_000,
            runs: 0,
            ended_runs: 0,
        };
        let said = seed(&sizes).unwrap();
        let audit = &said["audit"];
        assert_eq!(audit["entries"], 45_000);
        assert_eq!(audit["from"], before + 1);
        assert_eq!(audit["head"], before + 45_000);
        assert_eq!(audit["few_entries"], 10);
        let store = Store::open(&state).unwrap();
        let chain = store.audit_verify().unwrap().unwrap();
        assert_eq!(chain.last_seq(), before + 45_000);
        let filter = |action: Option<&str>, actor: Option<&str>, subject: Option<&str>| {
            salsa_control::audit::AuditFilter {
                action: action.map(str::to_owned),
                actors: actor.map(|a| vec![a.to_owned()]).unwrap_or_default(),
                subject: subject.map(str::to_owned),
                ..Default::default()
            }
        };
        let count = |f| store.audit_count(&f).unwrap();
        assert_eq!(count(filter(None, Some(AUDIT_FEW), None)), 10);
        assert_eq!(count(filter(Some(AUDIT_ACTION), Some(AUDIT_FEW), None)), 10);
        assert_eq!(count(filter(Some(AUDIT_ACTION), None, None)), 22_500);
        let subject = audit["subject"].as_str().unwrap();
        assert_eq!(count(filter(None, None, Some(subject))), 2);
        let last = store.audit_entries(1).unwrap().pop().unwrap();
        assert_eq!(last.at, audit["last_at"]);
        let at = |k: &str| salsa_control::store::parse_rfc3339(audit[k].as_str().unwrap()).unwrap();
        assert_eq!(at("last_at") - at("first_at"), 45_000 - 1, "a second apart");
        // Again, after an entry of now: never before it.
        let now = salsa_control::store::now();
        drop(store);
        let mut store = Store::open(&state).unwrap();
        store
            .audit_append("u-0", "s-0", &Event::RunMessage { chars: 1 }, now)
            .unwrap();
        drop(store);
        let again = seed(&Sizes {
            audit: 1_000,
            ..sizes
        })
        .unwrap();
        let first = again["audit"]["first_at"].as_str().unwrap();
        assert!(
            salsa_control::store::parse_rfc3339(first).unwrap() >= now,
            "{first}"
        );
        let store = Store::open(&state).unwrap();
        assert!(store.audit_verify().unwrap().is_ok());
    }

    /// 5,000 targets in 200 folders four deep, each folder's page of its own
    /// targets read by its index, and a folder's name for each of a person's targets.
    #[test]
    fn seed_puts_the_targets_in_folders_four_deep() {
        assert_eq!(
            folder_path(0, 200),
            "site-0/floor-0-0/wing-0-0-0/room-0-0-0-0"
        );
        assert_eq!(
            folder_path(199, 200),
            "site-3/floor-3-0/wing-3-0-1/room-3-0-1-3"
        );
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let sizes = Sizes {
            principals: None,
            state_dir: state.clone(),
            targets: 5_000,
            roles: 50,
            people: 0,
            agents: 0,
            real: 0,
            usable: vec!["alice@example.test=3000".into()],
            folders: 200,
            recordings: 0,
            run_recordings: 0,
            live: 0,
            audit: 0,
            runs: 0,
            ended_runs: 0,
        };
        let said = seed(&sizes).unwrap();
        assert_eq!(said["folders"], 200);
        let store = Store::open(&state).unwrap();
        let sites: Vec<String> = store
            .admin_groups_page("", None, 50)
            .unwrap()
            .into_iter()
            .map(|g| g.path)
            .collect();
        assert_eq!(sites, ["site-0", "site-1", "site-2", "site-3"]);
        // Every room holds 25 targets, a folder's page of them read alone.
        let room = folder_path(41, 200);
        let page = store
            .admin_targets_page(&TargetQuery {
                group: Some(&room),
                limit: 51,
                ..TargetQuery::default()
            })
            .unwrap();
        assert_eq!(page.len(), 25);
        assert_eq!(page[0].entry.target.name, "zz-0041");
        assert!(
            page.iter()
                .all(|a| a.entry.group.as_deref() == Some(room.as_str()))
        );
        let leaves = store
            .admin_groups_page(salsa_control::groups::parent(&room), None, 50)
            .unwrap();
        assert!(leaves.iter().all(|g| g.targets == 25 && g.groups == 0));
    }

    /// The live sessions, each open in the store, placed on the seeded node, of
    /// the seeded people and targets, a desktop on a vnc or rdp target, each tenth an agent's.
    #[test]
    fn seed_makes_live_sessions_on_the_seeded_node() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let sizes = Sizes {
            principals: None,
            state_dir: state.clone(),
            targets: 20,
            roles: 2,
            people: 3,
            agents: 0,
            real: 0,
            usable: Vec::new(),
            folders: 0,
            recordings: 0,
            run_recordings: 0,
            live: 30,
            audit: 0,
            runs: 0,
            ended_runs: 0,
        };
        let said = seed(&sizes).unwrap();
        assert_eq!(said["live"], 30);
        let store = Store::open(&state).unwrap();
        let placed = store.sessions_elsewhere("n1").unwrap();
        assert_eq!(placed.len(), 30);
        assert!(placed.iter().all(|p| p.node == SEEDED_NODE));
        // Oldest open first: session 0, 29 s before session 29.
        assert_eq!(placed[0].session, live_id(0));
        assert!(placed[0].started < placed[29].started);
        let kinds: Vec<&str> = placed.iter().map(|p| p.kind.as_str()).collect();
        assert_eq!(
            &kinds[..10],
            [
                "terminal", "terminal", "terminal", "agent", "terminal", "terminal", "terminal",
                "desktop", "terminal", "desktop"
            ]
        );
        assert_eq!(
            placed[3].handle.as_deref(),
            Some("sh-11fe00000000000000000003")
        );
        assert_eq!(placed[1].target, "zz-0001");
        assert!(placed[1].actor.starts_with("u-"), "{}", placed[1].actor);
        // Seeded again, the same thirty are open.
        seed(&sizes).unwrap();
        let store = Store::open(&state).unwrap();
        assert_eq!(store.sessions_elsewhere("n1").unwrap().len(), 30);
    }

    /// The runs going, each a seeded person's, asleep and placed on the seeded
    /// node, which no node's start takes as its own; and `dev`'s ended ones, newest first a page
    /// at a time.
    #[test]
    fn seed_makes_runs_going_on_the_seeded_node() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let sizes = Sizes {
            principals: None,
            state_dir: state.clone(),
            targets: 20,
            roles: 2,
            people: 3,
            agents: 0,
            real: 0,
            usable: Vec::new(),
            folders: 0,
            recordings: 0,
            run_recordings: 0,
            live: 0,
            audit: 0,
            runs: 30,
            ended_runs: 12,
        };
        let said = seed(&sizes).unwrap();
        assert_eq!(
            (said["runs"].clone(), said["ended_runs"].clone()),
            (json!(30), json!(12))
        );
        let store = Store::open(&state).unwrap();
        let first = store.list_users().unwrap();
        let person = first
            .iter()
            .find(|(u, _)| u.email.as_deref() == Some("person-0000@seed.test"))
            .map(|(u, _)| u.id.clone())
            .unwrap();
        let going = store
            .run_page(&person, salsa_control::runs::Which::Going, None, 50)
            .unwrap();
        assert_eq!(going.len(), 10);
        assert!(
            going
                .iter()
                .all(|r| r.state == "sleeping" && r.node.as_deref() == Some(SEEDED_NODE))
        );
        let card: Value = serde_json::from_str(going[0].card.as_deref().unwrap()).unwrap();
        assert_eq!(
            (card["id"].as_str(), card["state"].as_str()),
            (Some(going[0].id.as_str()), Some("sleeping"))
        );
        let mine = store
            .run_page("dev", salsa_control::runs::Which::All, None, 5)
            .unwrap();
        let ids: Vec<&str> = mine.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                run_id(11, true),
                run_id(10, true),
                run_id(9, true),
                run_id(8, true),
                run_id(7, true)
            ]
        );
        assert!(mine.iter().all(|r| r.ended()));
        // A node's start goes on with the runs it drives: none of these.
        let node = Store::open(&state).unwrap().on_node("n1".into());
        assert!(node.going_runs().unwrap().is_empty());
        // Seeded again, the same runs.
        seed(&sizes).unwrap();
        let store = Store::open(&state).unwrap();
        assert_eq!(
            store
                .run_page(&person, salsa_control::runs::Which::Going, None, 50)
                .unwrap()
                .len(),
            10
        );
    }
}
