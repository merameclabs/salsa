//! The Salsa client's updates, the edge's side: which build each linked
//! client is offered, and when.
//!
//! - **What a client says** as its link opens, in its upgrade's headers ([`said`]):
//!   `Salsa-Client-Version`, `Salsa-Client-Build` (its program's SHA-256), `Salsa-Client-Platform`
//!   (`linux-x86_64`, as its download's name says it) and, after a build it couldn't take,
//!   `Salsa-Client-Failed: SHA256 WHY`. The link's own store call records them
//!   ([`salsa_control::client_updates`]); a client before this sends none, and is offered nothing.
//! - **The builds** are `[client] downloads`' files (`salsa-client-PLATFORM`, `.exe` on Windows),
//!   each with its signature beside it (`NAME.sig`, which `salsa target updates sign` writes),
//!   read again each [`ROLLOUT_EVERY`] (a file's SHA-256 is computed again only when its size or
//!   its time changed). A build whose signature holds is offered at once; one whose signature
//!   doesn't ([`settled`]) only once it read the same a [`ROLLOUT_EVERY`] before, so that a build
//!   copied in after its `.sig` (or before it), or still being copied, isn't offered in between.
//! - **The builds that came with this salsa** have no `.sig`: the keys process, which read them at
//!   its start, signs those alone ([`sign_shipped`]), and the public key is kept in the store as
//!   `salsa target updates sign` keeps it.
//! - **The rollout** ([`Rollout`]), which each node works out again each [`ROLLOUT_EVERY`] from
//!   the admin's choice and what the fleet's clients said: one store call for the node, whatever
//!   its links. Off offers nothing. On, or a share, offers a system's build first to
//!   [`CANARIES`] of that system's computers alone, and to the rest once one of them linked on it;
//!   a share offers it to no more than that share of the system's fleet, counting those on it
//!   already. Which computers come first is the order of SHA-256(build, target): the same on
//!   every node, and another for each build. A build a client couldn't take is offered to none
//!   from then on: the node that hears of it stops at once, and the others at their next read.
//! - **An offer** is a text message on the link, `{"update": {"build", "file", "signature",
//!   "key"}}`, sent as the link opens and whenever the rollout changes what it would say. The
//!   client fetches `/download/FILE`, checks the SHA-256 and the signature against the key, and
//!   replaces itself once no session of its is open. A build with no signature is offered too, with
//!   `"signature": null`: the client refuses it and says so, which halts it. An offer taken back
//!   (updates off, the build halted, a smaller share) is `{"update": null}`: a client that holds
//!   the build until its session ends drops it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::http::HeaderMap;
use salsa_control::client_updates::{ClientSaid, Mode, is_platform, is_sha256, signature_holds};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::salsa_client::DOWNLOAD_PREFIX;

/// How often a node reads the builds and the admin's choice again.
pub const ROLLOUT_EVERY: Duration = Duration::from_secs(10);
/// How many computers of a system are offered a build before any has linked on it.
pub const CANARIES: usize = 2;
/// The client's headers.
pub const VERSION_HEADER: &str = "salsa-client-version";
pub const BUILD_HEADER: &str = "salsa-client-build";
pub const PLATFORM_HEADER: &str = "salsa-client-platform";
pub const FAILED_HEADER: &str = "salsa-client-failed";
/// A signature file's suffix.
const SIG_SUFFIX: &str = ".sig";

/// What a client said of itself in its link's headers: none from an older client, or one whose
/// words aren't a build and a system.
pub(crate) fn said(headers: &HeaderMap) -> Option<ClientSaid> {
    let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let build = get(BUILD_HEADER)?.to_ascii_lowercase();
    let platform = get(PLATFORM_HEADER)?.to_owned();
    if !is_sha256(&build) || !is_platform(&platform) {
        return None;
    }
    let failed = get(FAILED_HEADER).and_then(|v| {
        let (sha, why) = v.split_once(' ').unwrap_or((v, ""));
        is_sha256(sha).then(|| (sha.to_owned(), why.trim().to_owned()))
    });
    Some(ClientSaid {
        version: get(VERSION_HEADER).unwrap_or_default().to_owned(),
        build,
        platform,
        failed,
    })
}

/// The system and architecture a download's name is for: `salsa-client-linux-x86_64` →
/// `linux-x86_64`, `salsa-client-windows-x86_64.exe` → `windows-x86_64`.
fn platform_of(file: &str) -> Option<&str> {
    let rest = file.strip_prefix(DOWNLOAD_PREFIX)?;
    let platform = rest.strip_suffix(".exe").unwrap_or(rest);
    is_platform(platform).then_some(platform)
}

/// A build a server offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Build {
    pub file: String,
    pub sha256: String,
    /// Its `.sig`, if it has one.
    pub signature: Option<String>,
}

/// What a node offers, worked out again each [`ROLLOUT_EVERY`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Rollout {
    /// The client build key's public key.
    key: Option<String>,
    /// The halted build.
    halted: Option<String>,
    /// Each system's build.
    builds: HashMap<String, Build>,
    /// Each system's computers it is offered to: all of them, or those named.
    offered_to: HashMap<String, Offered>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Offered {
    All,
    These(HashSet<String>),
}

impl Rollout {
    /// The offer for `target`, whose client said `said`: none when it is on the build already.
    pub(crate) fn offer(&self, target: &str, said: &ClientSaid) -> Option<serde_json::Value> {
        let build = self.builds.get(&said.platform)?;
        if build.sha256 == said.build || self.halted.as_deref() == Some(&build.sha256) {
            return None;
        }
        match self.offered_to.get(&said.platform)? {
            Offered::All => {}
            Offered::These(targets) if targets.contains(target) => {}
            Offered::These(_) => return None,
        }
        Some(json!({ "update": {
            "build": build.sha256,
            "file": build.file,
            "signature": build.signature,
            "key": self.key,
        }}))
    }

    /// The build `sha256` halted, on this node at once.
    pub(crate) fn halt(&mut self, sha256: &str) {
        self.halted = Some(sha256.to_owned());
    }
}

/// The order a build goes to a system's computers in: SHA-256(build, NUL, target).
fn rank(build: &str, target: &str) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(build.as_bytes());
    hash.update([0]);
    hash.update(target.as_bytes());
    hash.finalize().into()
}

/// Which of a system's `fleet` (each computer's target and build) `build` is offered to, under
/// `mode`.
fn offered_to(mode: Mode, build: &str, fleet: &[(&str, &str)]) -> Offered {
    let on_it = fleet.iter().filter(|(_, b)| *b == build).count();
    let allowed = mode.allowed(fleet.len());
    if mode == Mode::On && on_it > 0 {
        return Offered::All;
    }
    let mut room = allowed.saturating_sub(on_it);
    if on_it == 0 {
        room = room.min(CANARIES);
    }
    let mut others: Vec<&str> = fleet
        .iter()
        .filter(|(_, b)| *b != build)
        .map(|(t, _)| *t)
        .collect();
    others.sort_by_cached_key(|t| rank(build, t));
    Offered::These(others.into_iter().take(room).map(str::to_owned).collect())
}

/// The rollout from the admin's choice, the builds and the fleet's clients.
pub(crate) fn rollout(
    updates: &salsa_control::client_updates::Updates,
    builds: &[Build],
    fleet: &[salsa_control::client_updates::ClientBuild],
) -> Rollout {
    let mut rollout = Rollout {
        key: updates.build_key.clone(),
        halted: updates.halted.as_ref().map(|h| h.build.clone()),
        ..Rollout::default()
    };
    if updates.mode == Mode::Off {
        return rollout;
    }
    for build in builds {
        let Some(platform) = platform_of(&build.file) else {
            continue;
        };
        let of_it: Vec<(&str, &str)> = fleet
            .iter()
            .filter(|c| c.platform == platform)
            .map(|c| (c.target.as_str(), c.build.as_str()))
            .collect();
        rollout.offered_to.insert(
            platform.to_owned(),
            offered_to(updates.mode, &build.sha256, &of_it),
        );
        rollout.builds.insert(platform.to_owned(), build.clone());
    }
    rollout
}

/// The builds in `dir`, each file's SHA-256 kept in `seen` by its size and time.
fn builds(
    dir: &Path,
    files: &[String],
    seen: &mut HashMap<String, (u64, SystemTime, String)>,
) -> Vec<Build> {
    let mut out = Vec::new();
    for file in files {
        if file.ends_with(SIG_SUFFIX) || platform_of(file).is_none() {
            continue;
        }
        let path = dir.join(file);
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        let stamp = (
            meta.len(),
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        );
        let sha256 = match seen.get(file) {
            Some((len, at, sha)) if (*len, *at) == stamp => sha.clone(),
            _ => match sha256_of(&path) {
                Ok(sha) => {
                    seen.insert(file.clone(), (stamp.0, stamp.1, sha.clone()));
                    sha
                }
                Err(e) => {
                    tracing::warn!(file, error = %e, "reading a client build");
                    continue;
                }
            },
        };
        let signature = std::fs::read_to_string(dir.join(format!("{file}{SIG_SUFFIX}")))
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        out.push(Build {
            file: file.clone(),
            sha256,
            signature,
        });
    }
    out
}

fn sha256_of(path: &PathBuf) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match file.read(&mut buf)? {
            0 => return Ok(hex(&hash.finalize())),
            n => hash.update(&buf[..n]),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The builds of `found` to offer, with `key` the client build key: one whose signature holds
/// under it at once; one whose signature doesn't (none, an old `.sig`, another server's, a file
/// still being copied) only once the read before found it the same (its SHA-256 and `.sig`), in
/// `unsigned`, which keeps this read's for the next. A build that stays unsigned is offered, a
/// read later, for its clients to refuse.
fn settled(
    found: Vec<Build>,
    key: Option<&str>,
    unsigned: &mut HashMap<String, (String, Option<String>)>,
) -> Vec<Build> {
    let last = std::mem::take(unsigned);
    found
        .into_iter()
        .filter(|b| {
            let holds = key
                .zip(b.signature.as_deref())
                .is_some_and(|(key, sig)| signature_holds(key, &b.file, &b.sha256, sig));
            if holds {
                return true;
            }
            let now = (b.sha256.clone(), b.signature.clone());
            let same = last.get(&b.file) == Some(&now);
            unsigned.insert(b.file.clone(), now);
            same
        })
        .collect()
}

/// Signs each of `found` that has no signature and came with this salsa, by the keys process, which
/// refuses any other; `signed` keeps what it signed, by file and SHA-256. A signature beside a build
/// is the admin's own and is left as it is, whether or not it holds. The key they are signed with,
/// when there is one.
async fn sign_shipped(
    state: &AppState,
    found: &mut [Build],
    signed: &mut HashMap<(String, String), (String, String)>,
) -> Option<String> {
    let mut with = None;
    for build in found.iter_mut().filter(|b| b.signature.is_none()) {
        let id = (build.file.clone(), build.sha256.clone());
        if !signed.contains_key(&id) {
            match state.keys.sign_client_build(&id.0, &id.1).await {
                Ok(answer) => {
                    signed.insert(id.clone(), answer);
                }
                Err(why) => {
                    tracing::debug!(file = build.file, why, "a client build stays unsigned");
                }
            }
        }
        if let Some((key, signature)) = signed.get(&id) {
            build.signature = Some(signature.clone());
            with = Some(key.clone());
        }
    }
    with
}

/// The node's rollout, which each link watches.
pub(crate) struct Updates {
    rollout: tokio::sync::watch::Sender<Arc<Rollout>>,
    /// Each build file's size, time and SHA-256.
    seen: Mutex<HashMap<String, (u64, SystemTime, String)>>,
    /// The builds whose signature didn't hold at the last read ([`settled`]).
    unsigned: Mutex<HashMap<String, (String, Option<String>)>>,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            rollout: tokio::sync::watch::Sender::new(Arc::default()),
            seen: Mutex::default(),
            unsigned: Mutex::default(),
        }
    }
}

impl Updates {
    pub(crate) fn watch(&self) -> tokio::sync::watch::Receiver<Arc<Rollout>> {
        self.rollout.subscribe()
    }

    /// A client of this node couldn't take `sha256`: no link here offers it from now on.
    pub(crate) fn halt(&self, sha256: &str) {
        self.rollout.send_if_modified(|r| {
            if r.halted.as_deref() == Some(sha256) {
                return false;
            }
            Arc::make_mut(r).halt(sha256);
            true
        });
    }

    pub(crate) fn set(&self, rollout: Rollout) {
        self.rollout.send_if_modified(|r| {
            if **r == rollout {
                return false;
            }
            *r = Arc::new(rollout);
            true
        });
    }
}

/// Works out the node's rollout each [`ROLLOUT_EVERY`] until shutdown: the builds, then the
/// admin's choice and the fleet, in one store call.
pub(crate) async fn run(state: AppState) {
    let mut tick = tokio::time::interval(ROLLOUT_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut signed = HashMap::new();
    let mut key_kept = None;
    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => return,
            _ = tick.tick() => {}
        }
        let updates = &state.salsa_clients.updates;
        let mut found = match &state.config.targets.client_downloads {
            Some(dir) => {
                let files = crate::salsa_client::downloads(&state.config.targets);
                let dir = dir.clone();
                let mut seen = std::mem::take(&mut *updates.seen.lock().expect("seen"));
                let (found, seen) = tokio::task::spawn_blocking(move || {
                    let found = builds(&dir, &files, &mut seen);
                    (found, seen)
                })
                .await
                .unwrap_or_default();
                *updates.seen.lock().expect("seen") = seen;
                found
            }
            None => Vec::new(),
        };
        let signed_with = sign_shipped(&state, &mut found, &mut signed).await;
        // Written once: it is the instance's, and doesn't change.
        let to_keep = signed_with.filter(|k| key_kept.as_ref() != Some(k));
        let keeping = to_keep.clone();
        let read = state
            .db
            .run(move |s| {
                if let Some(key) = to_keep {
                    s.client_build_key_set(&key)?;
                }
                let updates = s.client_updates()?;
                let fleet = if updates.mode == Mode::Off {
                    Vec::new()
                } else {
                    s.client_builds()?
                };
                Ok((updates, fleet))
            })
            .await;
        match read {
            Ok((choice, fleet)) => {
                key_kept = keeping.or(key_kept);
                let found = settled(
                    found,
                    choice.build_key.as_deref(),
                    &mut updates.unsigned.lock().expect("unsigned"),
                );
                updates.set(rollout(&choice, &found, &fleet));
            }
            // The store is busy: read it again next time.
            Err(e) => tracing::debug!(error = %format!("{e:#}"), "the client updates"),
        }
    }
}

/// `GET /admin/client-updates` (`admin_client_updates_get`): the admin's choice, the halted build
/// and why, the builds this node offers (and whether each is signed), and the fleet's builds by
/// system, version and count, as `salsa target updates show`.
pub(crate) async fn admin_get(
    state: &AppState,
    uri: &axum::http::Uri,
) -> Result<axum::response::Response, crate::api::ApiError> {
    use axum::response::IntoResponse;
    use salsa_control::store::rfc3339;
    crate::app_api::no_query(uri, "admin_client_updates_get")?;
    let (choice, fleet) = state
        .db
        .run(|s| Ok((s.client_updates()?, s.client_builds()?)))
        .await
        .map_err(crate::api::ApiError::store_failed)?;
    let mut counts: std::collections::BTreeMap<(String, String, String), usize> =
        std::collections::BTreeMap::new();
    for c in fleet {
        *counts.entry((c.platform, c.version, c.build)).or_default() += 1;
    }
    let rollout = state.salsa_clients.updates.watch().borrow().clone();
    let mut offered: Vec<&Build> = rollout.builds.values().collect();
    offered.sort_by(|a, b| a.file.cmp(&b.file));
    let answer = json!({
        "mode": choice.mode.as_string(),
        "halted": choice.halted.as_ref().map(|h| json!({
            "build": h.build,
            "target": h.target,
            "message": h.message,
            "at": rfc3339(h.at),
        })),
        "offered": offered.iter().map(|b| json!({
            "file": b.file,
            "build": b.sha256,
            "signed": b.signature.is_some(),
        })).collect::<Vec<_>>(),
        "fleet": counts.into_iter().map(|((platform, version, build), count)| json!({
            "platform": platform,
            "version": version,
            "build": build,
            "count": count,
        })).collect::<Vec<_>>(),
    });
    Ok(axum::Json(answer).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use salsa_control::client_updates::{ClientBuild, Halted, Updates as Choice};

    fn sha(c: char) -> String {
        c.to_string().repeat(64)
    }

    fn fleet(n: usize, build: char) -> Vec<ClientBuild> {
        (0..n)
            .map(|i| ClientBuild {
                target: format!("box-{i}"),
                version: "0.1.0".into(),
                build: sha(build),
                platform: "linux-x86_64".into(),
                seen_at: 1,
            })
            .collect()
    }

    fn new_build() -> Build {
        Build {
            file: "salsa-client-linux-x86_64".into(),
            sha256: sha('b'),
            signature: Some("SIG".into()),
        }
    }

    fn said_of(c: &ClientBuild) -> ClientSaid {
        ClientSaid {
            version: c.version.clone(),
            build: c.build.clone(),
            platform: c.platform.clone(),
            failed: None,
        }
    }

    fn offered(rollout: &Rollout, fleet: &[ClientBuild]) -> usize {
        fleet
            .iter()
            .filter(|c| rollout.offer(&c.target, &said_of(c)).is_some())
            .count()
    }

    fn choice(mode: Mode) -> Choice {
        Choice {
            mode,
            build_key: Some("KEY".into()),
            ..Choice::default()
        }
    }

    /// A build whose signature holds is offered at once; one whose signature doesn't only once
    /// a read found it the same before: a `.sig` copied in before its build (or after it), or a
    /// build being copied, isn't offered in between, and one left unsigned is, a read later.
    #[test]
    fn a_build_whose_signature_doesn_t_hold_is_offered_once_it_settled() {
        use salsa_keys::client_build::BuildKey;
        let key = BuildKey::of(&salsa_keys::InstanceKey::from_key(zeroize::Zeroizing::new(
            [7; 32],
        )));
        let file = "salsa-client-linux-x86_64";
        let build = |c: char, signed_for: Option<char>| Build {
            file: file.into(),
            sha256: sha(c),
            signature: signed_for.map(|s| key.sign(file, &sha(s))),
        };
        let public = key.public();
        let mut unsigned = HashMap::new();
        let mut read = |b: Build| settled(vec![b], Some(&public), &mut unsigned).len();
        // The old build with the new one's .sig, copied first: held, then the new build is
        // offered at once.
        assert_eq!(read(build('a', Some('b'))), 0);
        assert_eq!(read(build('b', Some('b'))), 1);
        // The new build copied before its .sig, and the .sig in the next read: never offered
        // unsigned.
        assert_eq!(read(build('c', Some('b'))), 0);
        assert_eq!(read(build('c', None)), 0);
        assert_eq!(read(build('c', Some('c'))), 1);
        // Left unsigned: offered a read later, for its clients to refuse.
        assert_eq!(read(build('d', None)), 0);
        assert_eq!(read(build('d', None)), 1);
        // No key kept yet (nothing signed): the same.
        let mut none = HashMap::new();
        assert!(settled(vec![build('e', Some('e'))], None, &mut none).is_empty());
        assert_eq!(
            settled(vec![build('e', Some('e'))], None, &mut none).len(),
            1
        );
    }

    #[test]
    fn a_new_build_goes_to_the_canaries_then_to_all() {
        let mut fleet = fleet(50, 'a');
        assert_eq!(
            offered(&rollout(&choice(Mode::Off), &[new_build()], &fleet), &fleet),
            0
        );
        let first = rollout(&choice(Mode::On), &[new_build()], &fleet);
        assert_eq!(offered(&first, &fleet), CANARIES);
        // The offer names the build, its file, its signature and the key.
        let canary = fleet
            .iter()
            .find(|c| first.offer(&c.target, &said_of(c)).is_some())
            .unwrap();
        assert_eq!(
            first.offer(&canary.target, &said_of(canary)).unwrap(),
            json!({"update": {"build": sha('b'), "file": "salsa-client-linux-x86_64",
                "signature": "SIG", "key": "KEY"}})
        );
        // Another system's computer is offered nothing.
        let mut windows = said_of(canary);
        windows.platform = "windows-x86_64".into();
        assert_eq!(first.offer(&canary.target, &windows), None);
        // One linked on it: every other computer is offered it, and none on it.
        let name = canary.target.clone();
        fleet.iter_mut().find(|c| c.target == name).unwrap().build = sha('b');
        let all = rollout(&choice(Mode::On), &[new_build()], &fleet);
        assert_eq!(offered(&all, &fleet), 49);
    }

    #[test]
    fn a_share_holds_the_fleet_on_the_new_build_to_it() {
        let mut fleet = fleet(50, 'a');
        let mut on_it = 0;
        // As each round's computers take it, the next round's are offered it, up to 10%.
        for _ in 0..10 {
            let rollout = rollout(&choice(Mode::Share(10)), &[new_build()], &fleet);
            let chosen: Vec<String> = fleet
                .iter()
                .filter(|c| rollout.offer(&c.target, &said_of(c)).is_some())
                .map(|c| c.target.clone())
                .collect();
            for c in fleet.iter_mut().filter(|c| chosen.contains(&c.target)) {
                c.build = sha('b');
            }
            on_it = fleet.iter().filter(|c| c.build == sha('b')).count();
            assert!(on_it <= 5, "{on_it} of 50 at 10%");
        }
        assert_eq!(on_it, 5);
        // Moved on to 30%: 15.
        let rollout = rollout(&choice(Mode::Share(30)), &[new_build()], &fleet);
        assert_eq!(offered(&rollout, &fleet), 10);
    }

    #[test]
    fn a_halted_build_is_offered_to_none() {
        let fleet = fleet(50, 'a');
        let mut halted = choice(Mode::On);
        halted.halted = Some(Halted {
            build: sha('b'),
            target: "box-1".into(),
            message: "it exited".into(),
            at: 1,
        });
        assert_eq!(
            offered(&rollout(&halted, &[new_build()], &fleet), &fleet),
            0
        );
        // Halted on this node at once, before the next read.
        let mut on = rollout(&choice(Mode::On), &[new_build()], &fleet);
        assert_eq!(offered(&on, &fleet), CANARIES);
        on.halt(&sha('b'));
        assert_eq!(offered(&on, &fleet), 0);
    }

    #[test]
    fn a_link_s_headers_say_its_build() {
        let mut headers = HeaderMap::new();
        assert_eq!(said(&headers), None);
        headers.insert(BUILD_HEADER, sha('A').parse().unwrap());
        headers.insert(PLATFORM_HEADER, "linux-aarch64".parse().unwrap());
        headers.insert(VERSION_HEADER, "0.1.0".parse().unwrap());
        let got = said(&headers).unwrap();
        assert_eq!((got.build, got.failed), (sha('a'), None));
        headers.insert(
            FAILED_HEADER,
            format!("{} it exited (1)", sha('c')).parse().unwrap(),
        );
        assert_eq!(
            said(&headers).unwrap().failed,
            Some((sha('c'), "it exited (1)".to_owned()))
        );
        headers.insert(PLATFORM_HEADER, "../etc".parse().unwrap());
        assert_eq!(said(&headers), None);
    }

    #[test]
    fn a_build_s_system_is_its_name_s() {
        assert_eq!(
            platform_of("salsa-client-linux-x86_64"),
            Some("linux-x86_64")
        );
        assert_eq!(
            platform_of("salsa-client-windows-x86_64.exe"),
            Some("windows-x86_64")
        );
        assert_eq!(platform_of("salsa-client-linux-x86_64.sig"), None);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("salsa-client-linux-x86_64"), b"abc").unwrap();
        std::fs::write(dir.path().join("salsa-client-linux-x86_64.sig"), b"SIG\n").unwrap();
        std::fs::write(dir.path().join("salsa-client-windows-x86_64.exe"), b"").unwrap();
        let files = [
            "salsa-client-linux-x86_64".to_owned(),
            "salsa-client-linux-x86_64.sig".to_owned(),
            "salsa-client-windows-x86_64.exe".to_owned(),
        ];
        let mut seen = HashMap::new();
        let found = builds(dir.path(), &files, &mut seen);
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[0].sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(found[0].signature.as_deref(), Some("SIG"));
        assert_eq!(found[1].signature, None);
    }
}
