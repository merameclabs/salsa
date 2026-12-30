//! The certificates this server served before the one it serves now, kept for the Salsa clients
//! that pinned one of them (`docs/design/security.md`, "The Salsa client's trust in its server").
//!
//! - **Why:** a client trusts the certificate it pinned and no other, so the server can tell it
//!   of the next one only over a connection the pinned one authenticates. An operator's new
//!   certificate is first seen once it is already in the old one's place, so one served from their
//!   files is copied, with its key, to `<state-dir>/tls/clients/SHA256.pem` (0600) at the start
//!   that first serves it. Salsa's own is copied as Salsa replaces it, or as an operator's takes
//!   its place, so a state directory where nothing was replaced holds its key once ([`Source`]).
//!   One that a public authority vouches for is not copied: clients trust its successor as
//!   browsers do.
//! - **When another takes its place,** the copy is renamed `SHA256.until-UNIX.pem`: it is shown
//!   until then to a client that asks for it by its pin ([`PIN_ALPN`]) and to nobody else, and
//!   deleted at a start after that. That is [`KEEP_DAYS`] from the start that found it replaced,
//!   and no later than [`PAST_END_DAYS`] past its own end, when clients stop trusting it.

use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use zeroize::Zeroizing;

use crate::tls::{CertInfo, DAY_S, DevCertPaths, chain_and_key, leaf_info, write_atomically};

/// What a client offers in its handshake's ALPN beside `http/1.1`, with the SHA-256 it pinned
/// after it: a certificate kept for it is shown to it alone. It is never the protocol agreed on.
pub const PIN_ALPN: &[u8] = b"salsa-pin/";
/// How long a replaced certificate is kept for clients that were off when it was replaced.
pub const KEEP_DAYS: i64 = 90;
/// How long past its end a client goes on trusting the certificate it pinned, so that an operator
/// who replaces one a little late loses no computer (`salsa-client`'s `trust.rs` has the same).
pub const PAST_END_DAYS: i64 = 30;

/// A certificate served before, shown to the clients that ask for it.
#[derive(Clone)]
pub struct Kept {
    pub(crate) sha256: String,
    pub(crate) key: Arc<rustls::sign::CertifiedKey>,
    /// Unix seconds: it is shown to nobody from then on.
    pub(crate) until: i64,
}

/// Until when a certificate replaced at `now` is kept.
pub(crate) fn until(info: &CertInfo, now: i64) -> i64 {
    (now + KEEP_DAYS * DAY_S).min(info.not_after + PAST_END_DAYS * DAY_S)
}

/// A copy's file name: `SHA256.pem`, or `SHA256.until-UNIX.pem` once it was replaced.
fn parse_name(name: &str) -> Option<(&str, Option<i64>)> {
    let stem = name.strip_suffix(".pem")?;
    let (sha256, until) = match stem.split_once(".until-") {
        Some((sha256, until)) => (sha256, Some(until.parse().ok()?)),
        None => (stem, None),
    };
    (sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit())).then_some((sha256, until))
}

/// Where the certificate served comes from, which says when it is copied.
#[derive(Clone, Copy)]
pub enum Source<'a> {
    /// The self-signed one in `tls/`: [`copy_own`] copies it before it is replaced. Here only once
    /// others were kept.
    Own,
    /// An operator's: its chain's and its key's files.
    Files(&'a Path, &'a Path),
    /// One a public authority vouches for: never copied.
    Public,
}

/// Copies Salsa's own certificate in `paths`, about to be replaced, if there is one.
pub(crate) fn copy_own(paths: &DevCertPaths) -> Result<()> {
    if !paths.cert.exists() || !paths.key.exists() {
        return Ok(());
    }
    let info = crate::tls::read_cert_info(&paths.cert)?;
    let dir = paths.cert.with_file_name("clients");
    make_dir(&dir)?;
    write_copy(&dir, &info.sha256, &paths.cert, &paths.key)
}

fn make_dir(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))
}

fn write_copy(dir: &Path, sha256: &str, cert: &Path, key: &Path) -> Result<()> {
    let mut pem =
        Zeroizing::new(fs::read(cert).with_context(|| format!("reading {}", cert.display()))?);
    if !pem.ends_with(b"\n") {
        pem.push(b'\n');
    }
    let key = Zeroizing::new(fs::read(key).with_context(|| format!("reading {}", key.display()))?);
    pem.extend_from_slice(&key);
    write_atomically(&dir.join(format!("{sha256}.pem")), &pem, 0o600)
}

/// Keeps the certificate `info`, from `source`, that is served from `now` on, and returns those
/// served before it that clients may still ask for.
pub fn keep(state_dir: &Path, info: &CertInfo, source: Source<'_>, now: i64) -> Result<Vec<Kept>> {
    let dir = state_dir.join("tls").join("clients");
    let own = DevCertPaths::new(state_dir);
    if !dir.exists() {
        let Source::Files(..) = source else {
            return Ok(Vec::new());
        };
        make_dir(&dir)?;
        // An operator's first certificate, in the place of Salsa's own.
        if let Err(e) = copy_own(&own) {
            tracing::warn!(error = %format!("{e:#}"), "Salsa's own certificate isn't kept for clients");
        }
    }
    let copy = match source {
        Source::Own => Some((&*own.cert, &*own.key)),
        Source::Files(cert, key) => Some((cert, key)),
        Source::Public => None,
    };
    let mut kept = Vec::new();
    let mut copied = false;
    for entry in fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        let Some((sha256, replaced)) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(parse_name)
            .map(|(sha256, until)| (sha256.to_owned(), until))
        else {
            continue;
        };
        if sha256 == info.sha256 {
            // Served again after another (its files put back): not a replaced one now.
            if replaced.is_some() {
                rename(&path, &dir.join(format!("{sha256}.pem")))?;
            }
            copied = true;
            continue;
        }
        match read(&path, &sha256) {
            Ok((key, its)) => {
                let ends = match replaced {
                    Some(ends) => ends,
                    None => {
                        let ends = until(&its, now);
                        rename(&path, &dir.join(format!("{sha256}.until-{ends}.pem")))?;
                        ends
                    }
                };
                if ends > now {
                    kept.push(Kept {
                        sha256,
                        key,
                        until: ends,
                    });
                } else {
                    let ended = dir.join(format!("{sha256}.until-{ends}.pem"));
                    fs::remove_file(&ended)
                        .with_context(|| format!("removing {}", ended.display()))?;
                }
            }
            Err(e) => tracing::warn!(
                file = %path.display(),
                error = %format!("{e:#}"),
                "a certificate kept for Salsa clients doesn't load"
            ),
        }
    }
    if let (Some((cert, key)), false) = (copy, copied) {
        write_copy(&dir, &info.sha256, cert, key)?;
    }
    if !kept.is_empty() {
        tracing::info!(
            count = kept.len(),
            "certificates served before are kept for the Salsa clients that pinned them"
        );
    }
    Ok(kept)
}

fn rename(from: &PathBuf, to: &PathBuf) -> Result<()> {
    fs::rename(from, to).with_context(|| format!("renaming {}", from.display()))
}

/// The copy at `path`, whose name says `sha256`.
fn read(path: &Path, sha256: &str) -> Result<(Arc<rustls::sign::CertifiedKey>, CertInfo)> {
    let pem = Zeroizing::new(fs::read(path)?);
    let (certs, key) = chain_and_key(&pem, &pem)?;
    let info = leaf_info(certs.first().context("no certificate")?)?;
    anyhow::ensure!(
        info.sha256 == sha256,
        "it holds {}, not what its name says",
        info.sha256
    );
    let signing = rustls::crypto::ring::sign::any_supported_type(&key)?;
    Ok((
        Arc::new(rustls::sign::CertifiedKey::new(certs, signing)),
        info,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tls::{private_cert, read_cert_info};

    const NOW: i64 = 1_795_219_200;

    fn names(state: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(state.join("tls/clients"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// Each certificate served is copied (0600), one replaced is kept for 90 days or until 30 days
    /// past its end, and one put back is the served one again.
    #[test]
    fn a_replaced_certificate_is_kept_for_a_while() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let made = |name: &str, at: i64| {
            let out = dir.path().join(name);
            private_cert(&out, "salsa.home.example", at).unwrap();
            let info = read_cert_info(&out.join("cert.pem")).unwrap();
            (out.join("cert.pem"), out.join("key.pem"), info)
        };
        let serve = |(cert, key, info): &(PathBuf, PathBuf, CertInfo), now: i64| {
            let kept = keep(&state, info, Source::Files(cert, key), now).unwrap();
            let mut all: Vec<_> = kept.into_iter().map(|k| (k.sha256, k.until)).collect();
            all.sort();
            all
        };
        let one = made("one", NOW);
        let two = made("two", NOW);
        assert!(serve(&one, NOW).is_empty());
        let file = state.join(format!("tls/clients/{}.pem", one.2.sha256));
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(serve(&one, NOW + 1).is_empty(), "a restart");

        // Replaced: kept for 90 days from the start that found it so, whatever starts follow.
        let later = NOW + 100 * DAY_S;
        let kept = vec![(one.2.sha256.clone(), later + KEEP_DAYS * DAY_S)];
        assert_eq!(serve(&two, later), kept);
        assert_eq!(serve(&two, later + 5 * DAY_S), kept);
        // One that isn't copied (a public authority's) keeps those before it all the same.
        let public = made("public", NOW);
        let still = keep(&state, &public.2, Source::Public, later + 6 * DAY_S).unwrap();
        assert_eq!(still.len(), 2);
        assert!(
            !names(&state)
                .iter()
                .any(|n| n.starts_with(&public.2.sha256))
        );

        // The first put back: it is served, and the second is the one replaced.
        let back = serve(&one, later + 7 * DAY_S);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].0, two.2.sha256);
        assert!(names(&state).contains(&format!("{}.pem", one.2.sha256)));

        // Past its time it is deleted.
        assert!(serve(&one, later + 200 * DAY_S).is_empty());
        assert_eq!(names(&state), [format!("{}.pem", one.2.sha256)]);

        // Replaced near its end: 30 days past it, and no longer.
        let end = one.2.not_after;
        let three = made("three", end - DAY_S);
        let kept = serve(&three, end - DAY_S);
        assert_eq!(kept, [(one.2.sha256.clone(), end + PAST_END_DAYS * DAY_S)]);
    }

    /// Salsa's own certificate is copied only as it is replaced: by its renewal, by one an operator
    /// brings, and by the next after either.
    #[test]
    fn salsas_own_certificate_is_copied_as_it_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("made");
        let now = salsa_control::store::now();
        private_cert(&out, "salsa.home.example", now).unwrap();
        let theirs = read_cert_info(&out.join("cert.pem")).unwrap();
        let (cert, key) = (out.join("cert.pem"), out.join("key.pem"));
        let shas = |kept: Vec<Kept>| kept.into_iter().map(|k| k.sha256).collect::<Vec<_>>();
        for renewed in [false, true] {
            let state = dir.path().join(format!("state-{renewed}"));
            let own = DevCertPaths::new(&state);
            crate::tls::load_or_create_dev_cert(&state).unwrap();
            let mut info = read_cert_info(&own.cert).unwrap();
            assert!(keep(&state, &info, Source::Own, now).unwrap().is_empty());
            assert!(!state.join("tls/clients").exists(), "nothing was replaced");
            let mut before = Vec::new();
            if renewed {
                before.push(info.sha256.clone());
                crate::tls::renew_dev_cert(&state, &info.sha256).unwrap();
                info = read_cert_info(&own.cert).unwrap();
                assert_eq!(
                    shas(keep(&state, &info, Source::Own, now).unwrap()),
                    before,
                    "renewed"
                );
            }
            before.push(info.sha256);
            before.sort();
            let mut kept = shas(keep(&state, &theirs, Source::Files(&cert, &key), now).unwrap());
            kept.sort();
            assert_eq!(kept, before, "an operator's in its place");
        }
    }

    /// A copy whose name isn't its certificate's is never shown.
    #[test]
    fn a_copy_that_isnt_what_it_says_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("made");
        private_cert(&out, "salsa.home.example", NOW).unwrap();
        let info = read_cert_info(&out.join("cert.pem")).unwrap();
        let (cert, key) = (out.join("cert.pem"), out.join("key.pem"));
        keep(dir.path(), &info, Source::Files(&cert, &key), NOW).unwrap();
        let clients = dir.path().join("tls/clients");
        let other = "0".repeat(64);
        fs::rename(
            clients.join(format!("{}.pem", info.sha256)),
            clients.join(format!("{other}.pem")),
        )
        .unwrap();
        let kept = keep(dir.path(), &info, Source::Files(&cert, &key), NOW).unwrap();
        assert!(kept.is_empty());
    }
}
