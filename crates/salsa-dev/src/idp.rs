//! `salsa-dev testenv idp`: a throwaway OIDC provider, Dex, on 127.0.0.1.
//!
//! - HTTPS from a fresh test CA (its certificate is `ca_file`), covering `127.0.0.1` and
//!   `localhost`; in-memory storage.
//! - A password database of thirty-eight users, alice, bob, carol, dave, erin, frank, grace,
//!   henry, iris, jack, kate, liam, mona, nina, omar, pia, quinn, ruth, seth, tara, uma, vic, wes,
//!   xena, yuri, zoe, gus, hal, ivy, otto, pam, rex, abe, bea, cal, dot, eli and fay
//!   `@example.test` (abe to fay for the command palette, whose test opens a target as one per
//!   worker, so that the target opened last is its own; otto, pam and rex for folders in
//!   the app, whose test gives one per repeat a folder's role, so that home's folders are its own;
//!   gus, hal and ivy for the Guacamole importer, whose test imports one per repeat as a Guacamole
//!   user and signs in as them; xena, yuri and zoe for the sign-out of an expired or revoked
//!   session, whose test gives one a role of its own per repeat and takes it away; uma, vic and
//!   wes for the preference that turns the command palette's Ctrl+K off, whose test turns one's
//!   Ctrl+K off per repeat; ruth, seth and tara for the app's recent targets, whose test opens
//!   targets as one of them per repeat, so that its recent targets are its own; frank is an admin;
//!   henry to mona are for the preferences tests, which each change one user's preferences, one
//!   per test per repeat; nina, omar and pia for the users test, which changes one user's roles
//!   and turns them off, one per repeat: tests that need a user of their own; and quinn is an
//!   auditor), each with the password `password` and a fixed user id.
//! - One static client, `salsa`, with a random secret (in `client_secret_file`, mode 0600) and
//!   one redirect URI; no approval screen, and the code flow only.
//!
//! Dex comes from `PATH`, and its web templates from `$SALSA_DEX_WEB`, else the `share/web` next
//! to the dex binary's real path.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::cert::write_private;

/// How long Dex may take to answer discovery.
const START_TIMEOUT: Duration = Duration::from_secs(10);

/// The client id salsa signs in with.
pub const CLIENT_ID: &str = "salsa";

/// Every user's password.
pub const PASSWORD: &str = "password";

/// `password`, bcrypt-hashed (Dex's own example).
const PASSWORD_HASH: &str = "$2a$10$2b2cU8CPhOTaGrs1HRQuAueS7JTT5ZHsHSzYiFPm1leZck7Mc8T4W";

/// The users: email, Dex username, and a fixed user id (which Dex puts in `sub`).
pub const USERS: [(&str, &str, &str); 38] = [
    (
        "alice@example.test",
        "alice",
        "4a1c3e2d-0b7f-4e51-9d6a-a11ce0000001",
    ),
    (
        "bob@example.test",
        "bob",
        "4a1c3e2d-0b7f-4e51-9d6a-b0b000000002",
    ),
    (
        "carol@example.test",
        "carol",
        "4a1c3e2d-0b7f-4e51-9d6a-ca2010000003",
    ),
    (
        "dave@example.test",
        "dave",
        "4a1c3e2d-0b7f-4e51-9d6a-da7e00000004",
    ),
    (
        "erin@example.test",
        "erin",
        "4a1c3e2d-0b7f-4e51-9d6a-e21400000005",
    ),
    (
        "frank@example.test",
        "frank",
        "4a1c3e2d-0b7f-4e51-9d6a-f2a4c0000006",
    ),
    (
        "grace@example.test",
        "grace",
        "4a1c3e2d-0b7f-4e51-9d6a-62ace0000007",
    ),
    (
        "henry@example.test",
        "henry",
        "4a1c3e2d-0b7f-4e51-9d6a-4e2e40000008",
    ),
    (
        "iris@example.test",
        "iris",
        "4a1c3e2d-0b7f-4e51-9d6a-1215a0000009",
    ),
    (
        "jack@example.test",
        "jack",
        "4a1c3e2d-0b7f-4e51-9d6a-1acc00000010",
    ),
    (
        "kate@example.test",
        "kate",
        "4a1c3e2d-0b7f-4e51-9d6a-ca7e00000011",
    ),
    (
        "liam@example.test",
        "liam",
        "4a1c3e2d-0b7f-4e51-9d6a-11a400000012",
    ),
    (
        "mona@example.test",
        "mona",
        "4a1c3e2d-0b7f-4e51-9d6a-302a00000013",
    ),
    (
        "nina@example.test",
        "nina",
        "4a1c3e2d-0b7f-4e51-9d6a-0141a0000014",
    ),
    (
        "omar@example.test",
        "omar",
        "4a1c3e2d-0b7f-4e51-9d6a-0a2a00000015",
    ),
    (
        "pia@example.test",
        "pia",
        "4a1c3e2d-0b7f-4e51-9d6a-01a000000016",
    ),
    (
        "quinn@example.test",
        "quinn",
        "4a1c3e2d-0b7f-4e51-9d6a-0a1170000017",
    ),
    (
        "ruth@example.test",
        "ruth",
        "4a1c3e2d-0b7f-4e51-9d6a-0e7700000018",
    ),
    (
        "seth@example.test",
        "seth",
        "4a1c3e2d-0b7f-4e51-9d6a-5e7000000019",
    ),
    (
        "tara@example.test",
        "tara",
        "4a1c3e2d-0b7f-4e51-9d6a-7a2a00000020",
    ),
    (
        "uma@example.test",
        "uma",
        "4a1c3e2d-0b7f-4e51-9d6a-0a1a00000021",
    ),
    (
        "vic@example.test",
        "vic",
        "4a1c3e2d-0b7f-4e51-9d6a-01c000000022",
    ),
    (
        "wes@example.test",
        "wes",
        "4a1c3e2d-0b7f-4e51-9d6a-0e5000000023",
    ),
    (
        "xena@example.test",
        "xena",
        "4a1c3e2d-0b7f-4e51-9d6a-0ae000000024",
    ),
    (
        "yuri@example.test",
        "yuri",
        "4a1c3e2d-0b7f-4e51-9d6a-0f1700000025",
    ),
    (
        "zoe@example.test",
        "zoe",
        "4a1c3e2d-0b7f-4e51-9d6a-02e000000026",
    ),
    (
        "gus@example.test",
        "gus",
        "4a1c3e2d-0b7f-4e51-9d6a-905000000027",
    ),
    (
        "hal@example.test",
        "hal",
        "4a1c3e2d-0b7f-4e51-9d6a-4a1000000028",
    ),
    (
        "ivy@example.test",
        "ivy",
        "4a1c3e2d-0b7f-4e51-9d6a-1e7000000029",
    ),
    (
        "otto@example.test",
        "otto",
        "4a1c3e2d-0b7f-4e51-9d6a-0770000000a0",
    ),
    (
        "pam@example.test",
        "pam",
        "4a1c3e2d-0b7f-4e51-9d6a-9a00000000a1",
    ),
    (
        "rex@example.test",
        "rex",
        "4a1c3e2d-0b7f-4e51-9d6a-2e00000000a2",
    ),
    (
        "abe@example.test",
        "abe",
        "4a1c3e2d-0b7f-4e51-9d6a-0000000000b1",
    ),
    (
        "bea@example.test",
        "bea",
        "4a1c3e2d-0b7f-4e51-9d6a-0000000000b2",
    ),
    (
        "cal@example.test",
        "cal",
        "4a1c3e2d-0b7f-4e51-9d6a-0000000000b3",
    ),
    (
        "dot@example.test",
        "dot",
        "4a1c3e2d-0b7f-4e51-9d6a-0000000000b4",
    ),
    (
        "eli@example.test",
        "eli",
        "4a1c3e2d-0b7f-4e51-9d6a-0000000000b5",
    ),
    (
        "fay@example.test",
        "fay",
        "4a1c3e2d-0b7f-4e51-9d6a-0000000000b6",
    ),
];

/// A running test IdP. Dropping it stops Dex and deletes its directory.
pub struct Idp {
    child: Child,
    info: Value,
    _dir: tempfile::TempDir,
}

impl Idp {
    /// Starts Dex for `redirect_uri` on `port`, and waits until its discovery document answers.
    /// With no port, on one it picks: Dex is told its port by number, so when another process
    /// took it after the pick, Dex is started again on another, which stderr and `ports_in_use`
    /// in [`Idp::info`] say. A port that was asked for is the only one tried.
    pub async fn start(redirect_uri: &str, port: Option<u16>) -> Result<Self> {
        match port {
            Some(port) => Self::start_on(redirect_uri, port).await,
            None => Self::start_picked(redirect_uri, crate::testenv::free_port).await,
        }
    }

    /// [`Idp::start`] on ports from `pick`, until Dex finds one free (up to
    /// [`PICKS`](crate::testenv::PICKS)).
    pub async fn start_picked(
        redirect_uri: &str,
        mut pick: impl FnMut() -> Result<u16>,
    ) -> Result<Self> {
        let mut in_use = Vec::new();
        loop {
            let port = pick()?;
            match Self::start_on(redirect_uri, port).await {
                Ok(mut idp) => {
                    idp.info["ports_in_use"] = json!(in_use);
                    return Ok(idp);
                }
                Err(e) if crate::testenv::start_again(&e, port, &mut in_use) => {}
                Err(e) => return Err(e),
            }
        }
    }

    async fn start_on(redirect_uri: &str, port: u16) -> Result<Self> {
        let dex = crate::testenv::which("dex")
            .context("the dev shell provides Dex (nixpkgs dex-oidc)")?;
        let web = match std::env::var_os("SALSA_DEX_WEB").filter(|v| !v.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => std::fs::canonicalize(&dex)?
                .parent()
                .and_then(Path::parent)
                .context("dex's directory")?
                .join("share/web"),
        };
        if !web.join("templates").is_dir() {
            bail!(
                "{} has no templates/: set SALSA_DEX_WEB to Dex's web directory",
                web.display()
            );
        }
        let tmp = tempfile::Builder::new().prefix("salsa-idp-").tempdir()?;
        let dir = tmp.path().to_path_buf();

        // A test CA, and Dex's certificate from it.
        let ca = crate::cert::TestCa::new("salsa-dev test IdP CA", None)?;
        let (cert, key) = ca.server_cert(
            &["localhost".to_owned()],
            &[std::net::IpAddr::from([127, 0, 0, 1])],
            None,
        )?;
        let ca_file = dir.join("ca.pem");
        std::fs::write(&ca_file, ca.cert.pem())?;
        std::fs::write(dir.join("tls.crt"), cert.pem())?;
        write_private(&dir.join("tls.key"), key.serialize_pem().as_bytes())?;

        // The client secret.
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes)?;
        let secret: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let secret_file = dir.join("client-secret");
        write_private(&secret_file, format!("{secret}\n").as_bytes())?;

        // Dex's config: JSON is YAML.
        let issuer_url = format!("https://127.0.0.1:{port}/dex");
        let config = json!({
            "issuer": issuer_url,
            "storage": {"type": "memory"},
            "web": {
                "https": format!("127.0.0.1:{port}"),
                "tlsCert": dir.join("tls.crt"),
                "tlsKey": dir.join("tls.key"),
            },
            "frontend": {"dir": web, "issuer": "Salsa test IdP"},
            "oauth2": {"skipApprovalScreen": true, "responseTypes": ["code"]},
            "enablePasswordDB": true,
            "staticPasswords": USERS.iter().map(|(email, name, id)| json!({
                "email": email, "hash": PASSWORD_HASH, "username": name, "userID": id,
            })).collect::<Vec<_>>(),
            "staticClients": [{
                "id": CLIENT_ID,
                "secret": secret,
                "name": "Salsa",
                "redirectURIs": [redirect_uri],
            }],
            "logger": {"level": "info"},
        });
        let config_file = dir.join("config.yaml");
        write_private(
            &config_file,
            serde_json::to_string_pretty(&config)?.as_bytes(),
        )?;

        let log_file = dir.join("dex.log");
        let log = std::fs::File::create(&log_file)?;
        let child = Command::new(&dex)
            .arg("serve")
            .arg(&config_file)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .with_context(|| format!("starting {}", dex.display()))?;
        let pid = child.id();
        let mut idp = Self {
            child,
            info: json!({
                "issuer": issuer_url,
                "client_id": CLIENT_ID,
                "client_secret_file": secret_file,
                "ca_file": ca_file,
                "users": USERS.iter().map(|(email, ..)| json!({"email": email, "password": PASSWORD})).collect::<Vec<_>>(),
                "port": port,
                "ports_in_use": [],
                "pid": pid,
                "dir": dir,
                "log_file": log_file,
            }),
            _dir: tmp,
        };
        idp.wait_discovery(port, &log_file).await?;
        Ok(idp)
    }

    /// `{"issuer","client_id","client_secret_file","ca_file","users":[{"email","password"}],
    /// "port","ports_in_use","pid","dir","log_file"}`: `ports_in_use` are the ports picked
    /// before `port` that another process had taken.
    pub fn info(&self) -> &Value {
        &self.info
    }

    /// Whether Dex has exited, and how.
    pub fn try_wait(&mut self) -> Result<Option<std::process::ExitStatus>> {
        Ok(self.child.try_wait()?)
    }

    /// Stops Dex (SIGTERM, then SIGKILL after 2 s) and deletes the directory.
    pub fn stop(mut self) {
        self.terminate();
    }

    fn terminate(&mut self) {
        crate::testenv::terminate_child(&mut self.child);
    }

    /// Waits until Dex itself listens on `port` (another process's listener there doesn't count)
    /// and its discovery document answers. A [`PortInUse`](crate::testenv::PortInUse) when
    /// another process holds the port. Dropping the `Idp` on an error stops Dex.
    async fn wait_discovery(&mut self, port: u16, log_file: &Path) -> Result<()> {
        use crate::testenv::{PortInUse, in_use_after_exit, listening_by, listening_tcp};
        let base = format!("https://127.0.0.1:{port}");
        let pid = self.child.id();
        let deadline = Instant::now() + START_TIMEOUT;
        let mut ours = false;
        loop {
            if !ours {
                ours = listening_by(pid, port);
                // Read after the check of ours: Dex may have bound the port in between.
                if !ours && listening_tcp(port).is_some() && !listening_by(pid, port) {
                    return Err(PortInUse {
                        what: "dex".into(),
                        port,
                    }
                    .into());
                }
            }
            if ours {
                let answered =
                    crate::client::http_get(&base, "/dex/.well-known/openid-configuration", true)
                        .await;
                if matches!(answered, Ok((200, _))) {
                    return Ok(());
                }
            }
            if let Some(status) = self.child.try_wait()? {
                let log = std::fs::read_to_string(log_file).unwrap_or_default();
                if let Some(taken) = in_use_after_exit("dex", port, &log) {
                    return Err(taken.into());
                }
                bail!("dex exited ({status}) before serving discovery. Its log:\n{log}");
            }
            if Instant::now() > deadline {
                let log = std::fs::read_to_string(log_file).unwrap_or_default();
                bail!("dex didn't serve discovery within {START_TIMEOUT:?}. Its log:\n{log}");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl Drop for Idp {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A port another process took between the pick and Dex's bind: Dex comes up on the next
    /// pick, and says which port it found in use.
    #[tokio::test]
    async fn a_picked_port_another_process_holds_starts_dex_on_another() {
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let taken = held.local_addr().unwrap().port();
        let mut picks = 0;
        let idp = Idp::start_picked("https://localhost:1/auth/oidc/callback", || {
            picks += 1;
            if picks == 1 {
                Ok(taken)
            } else {
                crate::testenv::free_port()
            }
        })
        .await
        .unwrap();
        let info = idp.info().clone();
        let port = info["port"].as_u64().unwrap() as u16;
        assert_ne!(port, taken, "{info}");
        assert_eq!(info["ports_in_use"], json!([taken]), "{info}");
        assert_eq!(
            info["issuer"],
            json!(format!("https://127.0.0.1:{port}/dex")),
            "{info}"
        );
        assert!(crate::testenv::listening_by(
            info["pid"].as_u64().unwrap() as u32,
            port
        ));
        // The held port is still the other process's.
        assert!(!crate::testenv::listening_by(
            info["pid"].as_u64().unwrap() as u32,
            taken
        ));
        idp.stop();
        drop(held);
    }

    /// A port asked for is the only one tried: in use, the start fails and says why.
    #[tokio::test]
    async fn a_port_asked_for_that_is_in_use_fails() {
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let taken = held.local_addr().unwrap().port();
        let Err(e) = Idp::start("https://localhost:1/auth/oidc/callback", Some(taken)).await else {
            panic!("dex started on a port in use");
        };
        assert!(
            e.downcast_ref::<crate::testenv::PortInUse>()
                .is_some_and(|t| t.port == taken),
            "{e:#}"
        );
        assert!(
            format!("{e:#}").contains(&format!("127.0.0.1:{taken}: the address is in use")),
            "{e:#}"
        );
        drop(held);
    }
}
