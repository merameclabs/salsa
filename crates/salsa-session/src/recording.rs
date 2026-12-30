//! A session's recording as it starts and ends: the file its adapter appends to ([`Plan::make`]) and
//! its row in the store's index ([`Index`]). The adapter seals what is in between.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use salsa_ipc::RecordingSetup;

use crate::certs::CertPlan;

/// What a session's recording is made from, fixed when it opens, besides its certificates' plan
/// (the keys, the target, its SSH user and the owner) and its [`Kind`].
#[derive(Debug, Clone)]
pub struct Plan {
    pub spool: PathBuf,
    /// `[recording]` as it holds now.
    pub policy: salsa_config::config::Recording,
    /// An embed session's user, for the header's `user`.
    pub embed_user: Option<String>,
    /// The recordings' index, which the recording's row is written to as it starts and as it
    /// ends; `None` in the tests that make a recording alone.
    pub index: Option<Index>,
}

/// Which session a recording is of: a terminal's, at `Open`'s size, or an agent's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Terminal {
        cols: u16,
        rows: u16,
    },
    /// 120 × 40, the transcript cast's size; the input isn't a terminal's.
    Agent,
    /// A desktop's display stream: its size is in the stream, and its
    /// keystrokes are never recorded.
    Desktop,
}

/// A recording, made: the fd its adapter appends to, and what `Open` tells the adapter.
pub struct Made {
    pub fd: OwnedFd,
    pub setup: RecordingSetup,
}

impl Plan {
    /// Makes the recording of session `id`. On an error nothing is left behind but
    /// the keys process's log line, and the edge logs `recording unavailable`.
    pub async fn make(&self, id: &str, certs: &CertPlan, kind: Kind) -> Result<Made, String> {
        let made = self.try_make(id, certs, kind).await;
        match &made {
            Ok(m) => tracing::info!(
                recording = %id,
                target = %certs.target,
                mode = %self.policy.mode.as_str(),
                input = m.setup.input,
                "recording started"
            ),
            Err(reason) => {
                tracing::warn!(target = %certs.target, %reason, "recording unavailable")
            }
        }
        made
    }

    async fn try_make(&self, id: &str, certs: &CertPlan, kind: Kind) -> Result<Made, String> {
        let (key, kek, wrapped) = certs.keys.new_recording_key(id).await?;
        let (name, cols, rows, input) = match kind {
            Kind::Terminal { cols, rows } => ("terminal", cols, rows, self.policy.input),
            Kind::Agent => (
                salsa_rec::AGENT_KIND,
                salsa_rec::AGENT_COLS,
                salsa_rec::AGENT_ROWS,
                false,
            ),
            Kind::Desktop => (salsa_rec::DESKTOP_KIND, 0, 0, false),
        };
        let header = salsa_rec::Header {
            recording: id.to_owned(),
            kind: name.into(),
            target: certs.target.clone(),
            ssh_user: certs.user.clone(),
            principal: certs.principal.clone(),
            user: self.embed_user.clone(),
            started_at: salsa_ipc::time::rfc3339(salsa_control::store::now()),
            cols,
            rows,
            mode: self.policy.mode.as_str().into(),
            input,
            freeze_after_s: self.policy.freeze_after_s,
            key: salsa_rec::HeaderKey {
                alg: salsa_rec::KEY_ALG.into(),
                kek,
                wrapped: salsa_rec::encode_wrapped(&wrapped),
            },
        };
        let bytes = header.to_bytes();
        let header_sha256 = salsa_rec::sha256(&bytes);
        let spool = self.spool.clone();
        let name = id.to_owned();
        let fd = tokio::task::spawn_blocking(move || write_header(&spool, &name, &bytes))
            .await
            .map_err(|e| format!("writing the header: {e}"))??;
        if let Some(index) = &self.index {
            index.started(&header).await;
        }
        Ok(Made {
            fd,
            setup: RecordingSetup {
                key,
                header_sha256,
                mode: self.policy.mode,
                input,
                freeze_after_s: self.policy.freeze_after_s,
            },
        })
    }
}

/// Writes the header as `.ID.rec.tmp`, syncs it, renames it to `ID.rec` and syncs the directory,
/// then opens `ID.rec` for appending. No temporary file is left on an error.
fn write_header(spool: &Path, id: &str, header: &[u8]) -> Result<OwnedFd, String> {
    let tmp = spool.join(format!(".{id}.rec.tmp"));
    let path = salsa_rec::recording_path(spool, id);
    let written = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(header)?;
        file.sync_data()?;
        std::fs::rename(&tmp, &path)?;
        std::fs::File::open(spool)?.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("writing {}: {e}", path.display()));
    }
    // O_WRONLY | O_APPEND | O_CLOEXEC: the adapter can only add to the end.
    OpenOptions::new()
        .append(true)
        .open(&path)
        .map(OwnedFd::from)
        .map_err(|e| format!("opening {}: {e}", path.display()))
}

// ---------------------------------------------------------------------------------------------
// The index

/// The recordings' index in the store, as this node writes it ([`salsa_control::recordings`]): a
/// recording's row as it starts ([`Plan::make`]), whole as its adapter exits ([`Index::ended`]),
/// and at the edge's start for what the spool holds that has no row of this node's, or whose row
/// hasn't ended though its session isn't running (`recording::catch_up_at_start` in the edge): a state directory from before the
/// index, and a recording a crash cut short.
#[derive(Clone, Debug)]
pub struct Index {
    pub db: salsa_ledger::db::Db,
    pub spool: PathBuf,
    /// The edge's tracker of what its shutdown waits for: a recording's end written as its
    /// session closes at the shutdown is its node's last word on it, which a node removed after
    /// never writes again.
    pub tracker: tokio_util::task::TaskTracker,
}

/// How often, and how many times, the row of a recording that ended is tried again while the
/// store is away or busy: ten minutes. What is still unwritten then, the next start writes.
pub const ENDED_RETRY: std::time::Duration = std::time::Duration::from_secs(1);
pub const ENDED_TRIES: u32 = 600;

/// The row of the recording whose header is `h`, as node `node`'s.
pub fn row_of(
    node: &str,
    h: &salsa_rec::Header,
    end: Option<salsa_control::recordings::RecordingEnd>,
) -> salsa_control::recordings::RecordingRow {
    salsa_control::recordings::RecordingRow {
        id: h.recording.clone(),
        node: node.to_owned(),
        kind: h.kind.clone(),
        target: h.target.clone(),
        principal: h.principal.clone(),
        user: h.user.clone(),
        started_at: h.started_at.clone(),
        end,
    }
}

/// What a scan says of a recording's end: whether its last whole segment is its last, its length
/// and its size.
pub fn end_of(s: &salsa_rec::Summary) -> salsa_control::recordings::RecordingEnd {
    salsa_control::recordings::RecordingEnd {
        complete: s.complete,
        duration_ms: s.t_last_us / 1000,
        bytes: s.bytes,
    }
}

/// Opens a recording's file in the spool: every read of one at the edge starts here, so that a
/// test counts them (the list opens none).
pub fn open_recording(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(any(test, feature = "test-support"))]
    OPENED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::fs::File::open(path)
}

/// The spool's files opened through [`open_recording`], for the tests that count them.
#[cfg(any(test, feature = "test-support"))]
pub static OPENED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The recording `id`'s file, scanned ([`salsa_rec::scan`]): `None` when there is none, or it
/// can't be read (logged as `recording unreadable`).
pub fn scan_file(path: &Path, id: &str) -> Option<salsa_rec::Summary> {
    let scanned = open_recording(path)
        .map_err(|e| (e.kind(), e.to_string()))
        .and_then(|mut f| {
            salsa_rec::scan(&mut f, id)
                .map_err(|e| (e.kind(), e.to_string()))?
                .map_err(|e| (std::io::ErrorKind::InvalidData, e))
        });
    match scanned {
        Ok(summary) => Some(summary),
        Err((std::io::ErrorKind::NotFound, _)) => None,
        Err((_, reason)) => {
            tracing::warn!(path = %path.display(), %reason, "recording unreadable");
            None
        }
    }
}

impl Index {
    /// Writes the row of a recording that has just started. A failure is logged, and its end
    /// writes it whole.
    async fn started(&self, header: &salsa_rec::Header) {
        let row = row_of(self.db.node(), header, None);
        let id = row.id.clone();
        if let Err(e) = self.db.run(move |s| s.recording_started(&row)).await {
            tracing::warn!(recording = %id, error = %format!("{e:#}"), "recording not indexed yet");
        }
    }

    /// The recording `id` has ended (its adapter exited): its file is read and its row written
    /// whole, in a task of its own, tried again while the store is away, which the edge's
    /// shutdown waits for.
    pub fn ended(&self, id: String) {
        let index = self.clone();
        self.tracker.spawn(async move {
            for try_ in 0..ENDED_TRIES {
                match index.index(&id).await {
                    Ok(_) => return,
                    Err(e) if try_ == 0 => {
                        tracing::warn!(recording = %id, error = %format!("{e:#}"), "recording not indexed yet");
                    }
                    Err(_) => {}
                }
                tokio::time::sleep(ENDED_RETRY).await;
            }
        });
    }

    /// Reads the recording `id`'s file now and writes its row whole, as this node's: whether there
    /// was one to read.
    pub async fn index(&self, id: &str) -> anyhow::Result<bool> {
        let (path, rid) = (salsa_rec::recording_path(&self.spool, id), id.to_owned());
        let scanned = tokio::task::spawn_blocking(move || scan_file(&path, &rid)).await?;
        let Some(summary) = scanned else {
            return Ok(false);
        };
        let row = row_of(self.db.node(), &summary.header, Some(end_of(&summary)));
        self.db.run(move |s| s.put_recording(&row)).await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use salsa_ipc::keys::{CertKind, FromKeys, ToKeys};
    use salsa_ipc::{Channel, IpcSocket, ToAdapter};

    use salsa_ledger::spool::prepare_spool;

    use super::*;
    use crate::session::Session;
    use salsa_ledger::keys::Keys;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// A stand-in adapter: it reports what fd 5 is, with the file's size then, and logs every
    /// datagram it receives, in hex.
    fn stand_in(dir: &Path) -> PathBuf {
        let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
        let script = dir.join("stand-in");
        std::fs::write(
            &script,
            format!(
                "#!{python} -I\n\
                 import fcntl, json, os, socket, sys\n\
                 d = {dir:?}\n\
                 def fd5():\n\
                 \x20   try:\n\
                 \x20       return {{'path': os.readlink('/proc/self/fd/5'), 'size': os.fstat(5).st_size,\n\
                 \x20               'append': bool(fcntl.fcntl(5, fcntl.F_GETFL) & os.O_APPEND)}}\n\
                 \x20   except OSError:\n\
                 \x20       return None\n\
                 with open(os.path.join(d, 'report.json'), 'w') as f:\n\
                 \x20   json.dump({{'argv': sys.argv[1:], 'fd5': fd5()}}, f)\n\
                 ipc = socket.socket(fileno=3)\n\
                 ipc.send(bytes([0, {version}]))\n\
                 while True:\n\
                 \x20   datagram = ipc.recv(65536)\n\
                 \x20   if not datagram:\n\
                 \x20       break\n\
                 \x20   with open(os.path.join(d, 'received.log'), 'a') as f:\n\
                 \x20       f.write(datagram.hex() + '\\n')\n",
                python = python.display(),
                dir = dir.display().to_string(),
                version = salsa_ipc::IPC_VERSION,
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    /// The first message the stand-in received after the hello: `Open` or `OpenExec`.
    async fn first_message(dir: &Path) -> ToAdapter {
        for _ in 0..500 {
            let text = std::fs::read_to_string(dir.join("received.log")).unwrap_or_default();
            if let Some(line) = text.lines().find(|l| l.len() > 4) {
                let bytes: Vec<u8> = (0..line.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
                    .collect();
                let (ours, theirs) = IpcSocket::pair().unwrap();
                let theirs = IpcSocket::from_owned(theirs).unwrap();
                ours.send_datagram(&bytes).await.unwrap();
                return theirs.recv::<ToAdapter>().await.unwrap().unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("the stand-in received no Open");
    }

    fn open_exec() -> ToAdapter {
        ToAdapter::OpenExec {
            websocket: None,
            target: salsa_ipc::SshTarget {
                host: "127.0.0.1".into(),
                port: 1,
                user: "u".into(),
                host_trust: salsa_ipc::HostTrust::Pin("SHA256:x".into()),
            },
            job_ttl_s: 60,
            max_sessions: 10,
            sudo_path: "/usr/bin/sudo".into(),
            secrets: Vec::new(),
            password: None,
            recording: None,
        }
    }

    /// The stand-in's report, once it has made one.
    async fn stand_in_report(dir: &Path) -> serde_json::Value {
        for _ in 0..500 {
            if let Ok(text) = std::fs::read_to_string(dir.join("report.json"))
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
            {
                return v;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the stand-in never reported");
    }

    /// A keys process that refuses every recording key.
    async fn refusing_keys() -> Keys {
        let (edge, theirs) = IpcSocket::pair().unwrap();
        let theirs = IpcSocket::from_owned(theirs).unwrap();
        tokio::spawn(async move {
            theirs.hello(Channel::Keys).await.unwrap();
            while let Ok(Some(request)) = theirs.recv::<ToKeys>().await {
                let answer = match request {
                    ToKeys::UserCa { id } => FromKeys::UserCa {
                        id,
                        public_key: "ssh-ed25519 AAAA".into(),
                    },
                    ToKeys::NewRecordingKey { id, .. } => FromKeys::Refused {
                        id,
                        reason: "no recording key today".into(),
                    },
                    other => panic!("{other:?}"),
                };
                theirs.send(&answer).await.unwrap();
            }
        });
        Keys::connect(edge).await.unwrap()
    }

    fn open() -> ToAdapter {
        ToAdapter::Open {
            websocket: None,
            target: salsa_ipc::SshTarget {
                host: "127.0.0.1".into(),
                port: 1,
                user: "u".into(),
                host_trust: salsa_ipc::HostTrust::Pin("SHA256:x".into()),
            },
            cols: 100,
            rows: 30,
            viewer_id: "v-1".into(),
            appearance: salsa_ipc::Appearance {
                theme: [0; 19],
                cell_px: [9, 18],
            },
            policy: Default::default(),
            password: None,
            prompt_timeout_s: 60,
            recording: None,
            watch: None,
        }
    }

    fn plans(keys: &Keys, spool: &Path) -> (CertPlan, Plan) {
        let certs = CertPlan {
            keys: keys.clone(),
            target: "dev-ssh".into(),
            target_owner: String::new(),
            user: "u".into(),
            kind: CertKind::Terminal,
            principal: "dev".into(),
            ttl_s: 60,
        };
        let recording = Plan {
            spool: spool.to_owned(),
            policy: salsa_config::config::Recording {
                mode: salsa_ipc::RecordingMode::FailClosed,
                input: true,
                freeze_after_s: 7,
                auditor_role: "auditor".into(),
                agent_rate: salsa_config::config::AgentRate::FullRate,
                audit_track: false,
                checkpoints: true,
            },
            embed_user: None,
            index: None,
        };
        (certs, recording)
    }

    #[tokio::test]
    async fn recordings_are_created_before_the_adapter() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let program = stand_in(dir.path());
        let supervisor = crate::supervisor::in_process(program).await;
        let keys = salsa_ledger::keys::in_process_at(&state).await;

        // The spool: made 0700; one open to others refuses to start, naming the fix.
        let spool = prepare_spool(&state).unwrap();
        assert_eq!(mode(&spool), 0o700);
        std::fs::set_permissions(&spool, std::fs::Permissions::from_mode(0o750)).unwrap();
        let err = format!("{:#}", prepare_spool(&state).unwrap_err());
        let shown = spool.display();
        assert_eq!(
            err,
            format!("{shown} is readable or writable by others (mode 750); run chmod 700 {shown}")
        );
        std::fs::set_permissions(&spool, std::fs::Permissions::from_mode(0o700)).unwrap();
        prepare_spool(&state).unwrap();

        let (certs, plan) = plans(&keys, &spool);
        let session = Session::spawn(&supervisor, certs, open(), Some(plan))
            .await
            .unwrap();
        let id = session.id.clone();
        let file = spool.join(format!("{id}.rec"));

        // The file: 0600, its header, and nothing left behind.
        assert_eq!(mode(&file), 0o600);
        let names: Vec<String> = std::fs::read_dir(&spool)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, [format!("{id}.rec")]);
        let bytes = std::fs::read(&file).unwrap();
        let summary = salsa_rec::scan(&mut std::io::Cursor::new(&bytes), &id)
            .unwrap()
            .unwrap();
        let h = &summary.header;
        assert_eq!(summary.segments, 0);
        assert_eq!(summary.bytes as usize, bytes.len());
        assert_eq!(
            (
                h.kind.as_str(),
                h.target.as_str(),
                h.ssh_user.as_str(),
                h.principal.as_str()
            ),
            ("terminal", "dev-ssh", "u", "dev")
        );
        assert_eq!((h.cols, h.rows), (100, 30));
        assert_eq!(
            (h.mode.as_str(), h.input, h.freeze_after_s),
            ("fail_closed", true, 7)
        );
        let started = h.started_unix().unwrap();
        assert!(
            (salsa_control::store::now() - started).abs() < 60,
            "{}",
            h.started_at
        );
        let recording_key = salsa_keys::RecordingKey::open(&state).unwrap();
        assert_eq!(h.key.kek, recording_key.kek());

        // The adapter: --recording, and fd 5 that file, open for appending, its header already
        // written when it started.
        let mut report = None;
        for _ in 0..500 {
            if let Ok(text) = std::fs::read_to_string(dir.path().join("report.json"))
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
            {
                report = Some(v);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let report = report.expect("the stand-in reported");
        assert_eq!(
            report["argv"].as_array().unwrap().last().unwrap(),
            "--recording"
        );
        assert_eq!(report["fd5"]["path"], file.display().to_string());
        assert_eq!(report["fd5"]["append"], true);
        assert_eq!(report["fd5"]["size"], bytes.len());

        // Open carries the recording: the data key the header wraps, and the header's hash.
        let ToAdapter::Open {
            recording: Some(setup),
            ..
        } = first_message(dir.path()).await
        else {
            panic!("Open without a recording");
        };
        assert_eq!(setup.header_sha256, salsa_rec::sha256(&bytes));
        assert_eq!(
            (setup.mode, setup.input, setup.freeze_after_s),
            (salsa_ipc::RecordingMode::FailClosed, true, 7)
        );
        let wrapped = h.wrapped_key().unwrap();
        let opened = recording_key
            .open_data_key(&id, &h.key.kek, &wrapped)
            .unwrap();
        assert_eq!(setup.key.expose(), opened.as_slice());
        drop(session);

        // An agent session's recording is made the same way, before its adapter.
        std::fs::remove_file(dir.path().join("report.json")).unwrap();
        let (certs, plan) = plans(&keys, &spool);
        let agent = Session::spawn(&supervisor, certs, open_exec(), Some(plan))
            .await
            .unwrap();
        let agent_file = spool.join(format!("{}.rec", agent.id));
        let report = stand_in_report(dir.path()).await;
        assert_eq!(report["fd5"]["path"], agent_file.display().to_string());
        let summary = salsa_rec::scan(&mut std::fs::File::open(&agent_file).unwrap(), &agent.id)
            .unwrap()
            .unwrap();
        assert_eq!(summary.header.kind, "agent");
        drop(agent);

        // A keys process that refuses the data key: the open fails, with no adapter and no file.
        let refusing = refusing_keys().await;
        let spool2 = dir.path().join("spool2");
        std::fs::create_dir(&spool2).unwrap();
        std::fs::remove_file(dir.path().join("report.json")).unwrap();
        let (certs, plan) = plans(&refusing, &spool2);
        let err = Session::spawn(&supervisor, certs, open(), Some(plan))
            .await
            .err()
            .expect("a refused key fails the open");
        assert_eq!(err, "no recording key today");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(
            !dir.path().join("report.json").exists(),
            "an adapter started"
        );
        assert_eq!(std::fs::read_dir(&spool2).unwrap().count(), 0);

        // A spool that can't be written: the same, and no temporary file.
        std::fs::set_permissions(&spool2, std::fs::Permissions::from_mode(0o500)).unwrap();
        let (certs, plan) = plans(&keys, &spool2);
        let err = Session::spawn(&supervisor, certs, open(), Some(plan))
            .await
            .err()
            .expect("an unwritable spool fails the open");
        assert!(err.contains("spool2"), "{err}");
        std::fs::set_permissions(&spool2, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(std::fs::read_dir(&spool2).unwrap().count(), 0);
        assert!(
            !dir.path().join("report.json").exists(),
            "an adapter started"
        );
    }

    #[tokio::test]
    async fn agent_sessions_are_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let program = stand_in(dir.path());
        let supervisor = crate::supervisor::in_process(program).await;
        let keys = salsa_ledger::keys::in_process_at(&state).await;
        let spool = prepare_spool(&state).unwrap();

        let (mut certs, plan) = plans(&keys, &spool);
        certs.kind = CertKind::Agent;
        certs.principal = "sp-0123456789abcdef".into();
        let session = Session::spawn(&supervisor, certs, open_exec(), Some(plan))
            .await
            .unwrap();
        let id = session.id.clone();
        let file = spool.join(format!("{id}.rec"));

        // The header: kind agent, 120 × 40, input false whatever `[recording] input` says, the
        // policy's mode and N, and the owner.
        assert_eq!(mode(&file), 0o600);
        let bytes = std::fs::read(&file).unwrap();
        let summary = salsa_rec::scan(&mut std::io::Cursor::new(&bytes), &id)
            .unwrap()
            .unwrap();
        let h = &summary.header;
        assert_eq!(summary.segments, 0);
        assert_eq!(
            (h.kind.as_str(), h.target.as_str(), h.ssh_user.as_str()),
            ("agent", "dev-ssh", "u")
        );
        assert_eq!(h.principal, "sp-0123456789abcdef");
        assert_eq!((h.cols, h.rows), (120, 40));
        assert_eq!(
            (h.mode.as_str(), h.input, h.freeze_after_s),
            ("fail_closed", false, 7)
        );

        // The adapter: --recording, and fd 5 that file, open for appending, its header written.
        let report = stand_in_report(dir.path()).await;
        assert_eq!(
            report["argv"].as_array().unwrap().last().unwrap(),
            "--recording"
        );
        assert_eq!(report["fd5"]["path"], file.display().to_string());
        assert_eq!(report["fd5"]["append"], true);
        assert_eq!(report["fd5"]["size"], bytes.len());

        // OpenExec carries the recording: the data key the header wraps, and the header's hash.
        let ToAdapter::OpenExec {
            recording: Some(setup),
            ..
        } = first_message(dir.path()).await
        else {
            panic!("OpenExec without a recording");
        };
        assert_eq!(setup.header_sha256, salsa_rec::sha256(&bytes));
        assert_eq!(
            (setup.mode, setup.input, setup.freeze_after_s),
            (salsa_ipc::RecordingMode::FailClosed, false, 7)
        );
        let recording_key = salsa_keys::RecordingKey::open(&state).unwrap();
        let opened = recording_key
            .open_data_key(&id, &h.key.kek, &h.wrapped_key().unwrap())
            .unwrap();
        assert_eq!(setup.key.expose(), opened.as_slice());
        drop(session);

        // A refused key fails the open, with no adapter and no file.
        let spool2 = dir.path().join("spool2");
        std::fs::create_dir(&spool2).unwrap();
        std::fs::remove_file(dir.path().join("report.json")).unwrap();
        let refusing = refusing_keys().await;
        let (certs, plan) = plans(&refusing, &spool2);
        let err = Session::spawn(&supervisor, certs, open_exec(), Some(plan))
            .await
            .err()
            .expect("a refused key fails the open");
        assert_eq!(err, "no recording key today");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(
            !dir.path().join("report.json").exists(),
            "an adapter started"
        );
        assert_eq!(std::fs::read_dir(&spool2).unwrap().count(), 0);
    }
}
