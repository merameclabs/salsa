//! The edge's sandbox. `salsa edge` applies it on its main thread before
//! it builds its runtime, once [`crate::Edge::prepare`] has made and read every file of its
//! start: the store (whose `-wal` and `-shm` then stay while the edge keeps a connection open),
//! `spool/`, `anchors/`, each file witness's file, the TLS certificate and the dev principal's
//! files. It stays dumpable, with no namespaces. Then:
//! - no capabilities;
//! - Landlock: every filesystem right handled, and TCP bind; no signals or abstract UNIX sockets
//!   outside its domain; and [`edge_profile`]'s rules. Nothing beneath `<state>/keys/` or
//!   `<state>/tls/`, and no new file in `<state>` itself;
//! - seccomp kills starting a program or a process, `unshare`, `pidfd_getfd` and `listen`. It
//!   keeps `socket`, `connect`, `bind` and `accept4`: the edge connects to the OIDC provider and
//!   to webhook witnesses, and accepts on its inherited listener; its resolver binds route
//!   netlink, and the handled TCP bind still refuses any TCP port.

use std::path::{Path, PathBuf};

use salsa_sandbox::seccomp::{self, Arch};
use salsa_sandbox::{
    AccessFs, AccessNet, BitFlags, Capabilities, Landlock, Process, Profile, Scope, all_fs,
};

use crate::config::{Config, WitnessKind};

/// The store's SQLite file and its `-wal` and `-shm`.
pub fn store_files(store_file: &Path) -> [PathBuf; 3] {
    let with = |suffix: &str| {
        let mut name = store_file.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    [store_file.to_path_buf(), with("-wal"), with("-shm")]
}

/// The file witnesses' files of `config`.
pub fn file_witnesses(config: &Config) -> Vec<PathBuf> {
    config
        .witnesses
        .iter()
        .filter_map(|w| match &w.kind {
            WitnessKind::File { path } => Some(path.clone()),
            WitnessKind::Webhook { .. } => None,
        })
        .collect()
}

/// The edge's profile, for the state directory `state_dir`, the store's file `store_file`
/// (`<state>/salsa.db`, or `[store] path`'s; `None` for a store on Postgres, which the edge
/// reaches by a socket, TCP or a Unix socket's path, as it connects to anything), the web root `web_root` (`--web-root`,
/// if given) and the file witnesses' files `witness_files`. Without a web root no rule names a
/// web directory: the built-in client is read from the binary's own memory.
/// Its rules:
///
/// | Path | Rights |
/// |---|---|
/// | the store's file (`<state>/salsa.db`, or `[store] path`), its `-wal` and `-shm` | read, write, truncate |
/// | `<state>/spool/`, beneath | read, list, write, create, remove, truncate |
/// | `<state>/anchors/`, beneath | read, list, write, create, remove, truncate |
/// | `<state>/video/`, beneath (recordings' videos) | read, list, write, create, remove, truncate |
/// | `<state>/flight/`, beneath (flight records) | read, list, write, create, remove, truncate |
/// | `<state>/acme/`, beneath (`--acme`'s keys and certificate) | read, list, write, create, remove, truncate |
/// | each file witness's file | write, truncate |
/// | the web root, if given, beneath | read, list |
/// | `[client] downloads`, if given, beneath | read, list |
/// | the resolver's files (`resolv.conf` by its resolver's directory beneath `/run`) | read |
pub fn edge_profile(
    state_dir: &Path,
    store_file: Option<&Path>,
    web_root: Option<&Path>,
    witness_files: &[PathBuf],
    downloads: Option<&Path>,
) -> Result<Profile, String> {
    let arch = Arch::required()?;
    let mut landlock = Landlock::new(
        all_fs(),
        AccessNet::BindTcp.into(),
        Scope::AbstractUnixSocket | Scope::Signal,
    );
    let store = AccessFs::ReadFile | AccessFs::WriteFile | AccessFs::Truncate;
    for file in store_file.into_iter().flat_map(store_files) {
        landlock.allow(&file, store);
    }
    let made_here: BitFlags<AccessFs> = AccessFs::ReadFile
        | AccessFs::ReadDir
        | AccessFs::WriteFile
        | AccessFs::MakeReg
        | AccessFs::RemoveFile
        | AccessFs::Truncate;
    landlock
        .allow(&crate::recording::spool_dir(state_dir), made_here)
        .allow(&crate::anchor::anchors_dir(state_dir), made_here)
        .allow(&crate::video::video_dir(state_dir), made_here)
        .allow(&state_dir.join(crate::flight::DIR), made_here)
        // The account's key, and the certificate and key it renews.
        .allow(&crate::acme::Paths::new(state_dir).dir, made_here);
    for file in witness_files {
        landlock.allow(file, AccessFs::WriteFile | AccessFs::Truncate);
    }
    if let Some(web_root) = web_root {
        landlock.allow(web_root, AccessFs::ReadFile | AccessFs::ReadDir);
    }
    // The client's builds, which `/download/` serves.
    if let Some(downloads) = downloads {
        landlock.allow(downloads, AccessFs::ReadFile | AccessFs::ReadDir);
    }
    landlock.allow_resolver();
    let mut table = seccomp::programs(arch);
    table.extend(seccomp::kill(&["unshare", "pidfd_getfd", "listen"]));
    table.push(seccomp::CLONE3);
    Ok(Profile {
        process: Process::Edge,
        dumpable: true,
        namespaces: false,
        capabilities: Capabilities::None,
        landlock,
        seccomp: table,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use salsa_control::store::DB_FILE;

    use super::*;

    /// A profile's Landlock rules, by path.
    fn rules_of(profile: &Profile) -> BTreeMap<PathBuf, BitFlags<AccessFs>> {
        profile
            .landlock
            .rules
            .iter()
            .map(|r| (r.path.clone(), r.access))
            .collect()
    }

    #[test]
    fn edge_profile_keeps_out_of_keys() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let state = root.join("state");
        for sub in [
            "keys/vault",
            "tls",
            "spool",
            "anchors",
            "video",
            "flight",
            "acme",
        ] {
            std::fs::create_dir_all(state.join(sub)).unwrap();
        }
        for file in [
            "salsa.db",
            "salsa.db-wal",
            "salsa.db-shm",
            "keys/ssh-user-ca",
            "keys/anchor.key",
            "keys/vault/s.json",
            "tls/key.pem",
            "dev-agent-key.pem",
        ] {
            std::fs::write(state.join(file), "").unwrap();
        }
        let web = root.join("web");
        std::fs::create_dir(&web).unwrap();
        let witness = root.join("witness.jsonl");
        std::fs::write(&witness, "").unwrap();
        // A witness given by a symlink is named by its file.
        let link = root.join("witness-link");
        std::os::unix::fs::symlink(&witness, &link).unwrap();

        let profile = edge_profile(
            &state,
            Some(&state.join(DB_FILE)),
            Some(&web),
            std::slice::from_ref(&link),
            None,
        )
        .unwrap();
        let rules = rules_of(&profile);
        let store = AccessFs::ReadFile | AccessFs::WriteFile | AccessFs::Truncate;
        let made_here = AccessFs::ReadFile
            | AccessFs::ReadDir
            | AccessFs::WriteFile
            | AccessFs::MakeReg
            | AccessFs::RemoveFile
            | AccessFs::Truncate;
        let mut want: BTreeMap<PathBuf, BitFlags<AccessFs>> = BTreeMap::from([
            (state.join("salsa.db"), store),
            (state.join("salsa.db-wal"), store),
            (state.join("salsa.db-shm"), store),
            (state.join("spool"), made_here),
            (state.join("anchors"), made_here),
            (state.join("video"), made_here),
            (state.join("flight"), made_here),
            (state.join("acme"), made_here),
            (witness.clone(), AccessFs::WriteFile | AccessFs::Truncate),
            (web.clone(), AccessFs::ReadFile | AccessFs::ReadDir),
        ]);
        for file in salsa_sandbox::RESOLVER_FILES {
            if let Some(path) = salsa_sandbox::resolver_rule(Path::new(file)) {
                want.insert(path, AccessFs::ReadFile.into());
            }
        }
        // Exactly the table of rules.
        assert_eq!(rules, want);
        assert_eq!(profile.landlock.rules.len(), want.len(), "no path twice");
        // Nothing beneath keys/ or tls/, and no rule on the state directory itself.
        for path in rules.keys() {
            assert!(!path.starts_with(state.join("keys")), "{}", path.display());
            assert!(!path.starts_with(state.join("tls")), "{}", path.display());
            assert_ne!(path, &state);
            assert!(
                !(state.starts_with(path) && path != &state),
                "{} holds the state directory",
                path.display()
            );
        }
        // Every right handled, so nothing else is reachable: keys/, tls/, the state directory's
        // own new files, /etc/passwd and /tmp.
        assert_eq!(profile.landlock.fs, salsa_sandbox::all_fs());
        assert_eq!(profile.landlock.net, AccessNet::BindTcp);
        assert_eq!(
            profile.landlock.scopes,
            Scope::AbstractUnixSocket | Scope::Signal
        );
        // Missing inputs get no rule: a witness or web root that isn't there, a store not made.
        std::fs::remove_file(state.join("salsa.db-wal")).unwrap();
        let fewer = edge_profile(
            &state,
            Some(&state.join(DB_FILE)),
            Some(&root.join("no-web")),
            &[root.join("none.jsonl")],
            Some(&root.join("no-downloads")),
        )
        .unwrap();
        assert_eq!(fewer.landlock.rules.len(), want.len() - 3);
        std::fs::write(state.join("salsa.db-wal"), "").unwrap();
        // Without a web root (the built-in client), the same rules but the web root's:
        // no rule names any web directory.
        let built_in = edge_profile(
            &state,
            Some(&state.join(DB_FILE)),
            None,
            std::slice::from_ref(&link),
            None,
        )
        .unwrap();
        let rules = rules_of(&built_in);
        want.remove(&web);
        assert_eq!(rules, want);
        // A store on Postgres: no file of it, so no rule names one.
        let on_postgres = edge_profile(&state, None, None, &[link], None).unwrap();
        for suffix in ["", "-wal", "-shm"] {
            want.remove(&state.join(format!("salsa.db{suffix}")));
        }
        assert_eq!(rules_of(&on_postgres), want);
        for path in rules.keys() {
            assert!(!path.starts_with(&web), "{}", path.display());
        }
        // The config's file witnesses, and not its webhooks.
        let config = Config::parse(
            &format!(
                "[[witness]]\nname = \"f\"\nkind = \"file\"\npath = {:?}\n\n[[witness]]\nname = \
                 \"w\"\nkind = \"webhook\"\nurl = \"https://example.test/a\"\n",
                witness.display().to_string()
            ),
            &root,
        )
        .unwrap();
        assert_eq!(file_witnesses(&config), vec![witness]);
    }
}
