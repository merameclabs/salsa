//! `salsa-dev testenv s3`: salsa-devkit's [`FakeS3`] (one bucket with Object Lock, in memory,
//! over HTTPS with a test CA, checking each request's SigV4) served for `just dev-ssh`'s
//! `[storage]`; and `salsa-dev testenv s3-fault`, which changes its faults while it runs.
//!
//! Its directory (0700) holds `ca.pem` (the test CA: `[storage] ca_file`), `secret` (the secret
//! access key, 0600), `storage.toml` (the `[storage]` table, for `SALSA_DEV_TOML=FILE`) and
//! `control.sock`: a Unix socket that takes one [`Fault`] line per connection and answers one
//! JSON line, [`status`]. A socket in the user's own directory rather than a path on the bucket's
//! port: no one else on the machine reaches it, and the bucket answers nothing a real one wouldn't.
//!
//! A socket's path is at most 107 bytes. Under a `TMPDIR` too deep for that (a check's scratch
//! inside a session's), the socket is in a directory of its own under `/tmp` (0700, gone with the
//! testenv) and `control.sock` is a link to it, which [`send`] follows.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use salsa_devkit::s3::{self, FakeS3};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// `[storage] retain` in the table it writes: any of `[storage]`'s range does, the bucket being
/// in memory.
pub const RETAIN: &str = "1h";

/// A fault to set, or `status`: `salsa-dev testenv s3-fault`'s commands and the control socket's
/// lines (`down`, `up`, `delay MS`, `lose N`, `lock on|off`, `status`).
#[derive(Clone, Debug, PartialEq, Eq, clap::Subcommand)]
pub enum Fault {
    /// Every request is answered 503 ServiceUnavailable, as a bucket in an outage.
    Down,
    /// Requests are answered again.
    Up,
    /// Every PUT waits MS milliseconds before it is taken, as on a slow link (0: no wait).
    Delay { ms: u64 },
    /// The next N PUTs are taken and kept, and each answered 500 InternalError: the writer can't
    /// tell its object is there (0: none).
    Lose { n: u64 },
    /// The bucket's Object Lock on or off (off: a put with a lock is refused, as on a bucket
    /// made without it).
    Lock {
        #[arg(value_enum)]
        state: OnOff,
    },
    /// Changes nothing.
    Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum OnOff {
    On,
    Off,
}

impl Fault {
    /// Its line on the control socket.
    pub fn line(&self) -> String {
        match self {
            Self::Down => "down".into(),
            Self::Up => "up".into(),
            Self::Delay { ms } => format!("delay {ms}"),
            Self::Lose { n } => format!("lose {n}"),
            Self::Lock { state: OnOff::On } => "lock on".into(),
            Self::Lock { state: OnOff::Off } => "lock off".into(),
            Self::Status => "status".into(),
        }
    }

    /// A control line, as [`Fault::line`] writes it.
    pub fn parse(line: &str) -> Result<Self, String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let number = |w: &str| {
            w.parse::<u64>()
                .map_err(|_| format!("{line:?}: {w:?} isn't a whole number"))
        };
        Ok(match words.as_slice() {
            ["down"] => Self::Down,
            ["up"] => Self::Up,
            ["delay", ms] => Self::Delay { ms: number(ms)? },
            ["lose", n] => Self::Lose { n: number(n)? },
            ["lock", "on"] => Self::Lock { state: OnOff::On },
            ["lock", "off"] => Self::Lock { state: OnOff::Off },
            ["status"] => Self::Status,
            _ => {
                return Err(format!(
                    "{line:?} isn't down, up, delay MS, lose N, lock on|off or status"
                ));
            }
        })
    }
}

/// Sets `fault` on `bucket`.
pub fn apply(bucket: &FakeS3, fault: &Fault) {
    match *fault {
        Fault::Down => bucket.set_down(true),
        Fault::Up => bucket.set_down(false),
        Fault::Delay { ms } => bucket.set_put_delay(Duration::from_millis(ms)),
        Fault::Lose { n } => bucket.lose_put_answers(n),
        Fault::Lock { state } => bucket.set_object_lock(state == OnOff::On),
        Fault::Status => {}
    }
}

/// `{"down", "object_lock", "put_delay_ms", "lose_puts", "puts", "objects"}`: the faults in force,
/// the PUTs taken, and each key with its count of versions and its newest one's size (a delete
/// marker's is 0), in key order.
pub fn status(bucket: &FakeS3) -> Value {
    let faults = bucket.faults();
    let objects: Vec<Value> = bucket
        .versions()
        .iter()
        .map(|(key, versions)| {
            json!({
                "key": key,
                "versions": versions.len(),
                "bytes": versions.last().map_or(0, |v| v.data.len()),
            })
        })
        .collect();
    json!({
        "down": faults.down,
        "object_lock": faults.object_lock,
        "put_delay_ms": faults.put_delay.as_millis() as u64,
        "lose_puts": faults.lose_puts,
        "puts": bucket.puts(),
        "objects": objects,
    })
}

/// The longest path a Unix socket takes: `sun_path` is 108 bytes, with its NUL.
const SOCKET_PATH_MAX: usize = 107;

/// Where a socket is put when its own directory is too deep for one.
const SHORT_ROOT: &str = "/tmp";

/// A served bucket: it stops, and its directory goes, when this is dropped.
pub struct S3Env {
    pub bucket: Arc<FakeS3>,
    pub ca_file: PathBuf,
    pub secret_file: PathBuf,
    pub storage_toml: PathBuf,
    /// The control socket: `control.sock` in `dir`, or what that links to.
    pub control: PathBuf,
    pub dir: tempfile::TempDir,
    /// The socket's own directory, when `dir` is too deep for a socket.
    _socket_dir: Option<tempfile::TempDir>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for S3Env {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl S3Env {
    /// The `[storage]` table that points `salsa serve` at the bucket.
    pub fn storage_table(&self) -> String {
        let quoted = |p: &Path| toml_string(&p.display().to_string());
        format!(
            "[storage]\nbucket_url = {}\nregion = {}\naccess_key_id = {}\n\
             secret_access_key_file = {}\nretain = {}\nca_file = {}\n",
            toml_string(&self.bucket.url),
            toml_string(s3::REGION),
            toml_string(s3::ACCESS_KEY_ID),
            quoted(&self.secret_file),
            toml_string(RETAIN),
            quoted(&self.ca_file),
        )
    }

    /// `{"port", "url", "bucket", "region", "access_key_id", "secret", "secret_access_key_file",
    /// "ca_file", "storage_toml", "control", "pid", "dir"}`.
    pub fn info_json(&self) -> Value {
        json!({
            "port": self.bucket.addr.port(),
            "url": self.bucket.url,
            "bucket": s3::BUCKET,
            "region": s3::REGION,
            "access_key_id": s3::ACCESS_KEY_ID,
            "secret": s3::SECRET,
            "secret_access_key_file": self.secret_file,
            "ca_file": self.ca_file,
            "storage_toml": self.storage_toml,
            "control": self.control,
            "pid": std::process::id(),
            "dir": self.dir.path(),
        })
    }
}

/// A TOML basic string.
fn toml_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A new directory in `parent` that only this user enters.
fn private_dir(parent: &Path) -> std::io::Result<tempfile::TempDir> {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .prefix("salsa-s3-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
}

/// Serves a new, empty bucket with Object Lock on 127.0.0.1 and a free port, writes its files and
/// listens on its control socket. Each fault set there is said on stderr.
pub async fn start() -> Result<S3Env> {
    start_in(&std::env::temp_dir()).await
}

/// [`start`], with the testenv's directory made in `parent`.
async fn start_in(parent: &Path) -> Result<S3Env> {
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;

    let bucket = Arc::new(FakeS3::start().await?);
    let dir = private_dir(parent).context("its directory")?;
    let ca_file = dir.path().join("ca.pem");
    std::fs::write(&ca_file, &bucket.ca_pem).context("writing ca.pem")?;
    let secret_file = dir.path().join("secret");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&secret_file)
        .and_then(|mut f| writeln!(f, "{}", s3::SECRET))
        .context("writing secret")?;
    let named = dir.path().join("control.sock");
    let (control, socket_dir) = if named.as_os_str().as_bytes().len() <= SOCKET_PATH_MAX {
        (named, None)
    } else {
        let short = private_dir(Path::new(SHORT_ROOT))
            .with_context(|| format!("a directory in {SHORT_ROOT} for control.sock"))?;
        let control = short.path().join("control.sock");
        std::os::unix::fs::symlink(&control, &named).context("linking control.sock")?;
        (control, Some(short))
    };
    let listener = UnixListener::bind(&control)
        .with_context(|| format!("listening on {}", control.display()))?;
    let b = bucket.clone();
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let b = b.clone();
            tokio::spawn(async move {
                let _ = serve_control(stream, &b).await;
            });
        }
    });
    let env = S3Env {
        bucket,
        ca_file,
        secret_file,
        storage_toml: dir.path().join("storage.toml"),
        control,
        dir,
        _socket_dir: socket_dir,
        task,
    };
    std::fs::write(&env.storage_toml, env.storage_table()).context("writing storage.toml")?;
    Ok(env)
}

/// One control connection: a line in, the status (or `{"error"}`) out.
async fn serve_control(stream: UnixStream, bucket: &FakeS3) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    BufReader::new(read.take(256)).read_line(&mut line).await?;
    let answer = match Fault::parse(line.trim()) {
        Ok(fault) => {
            apply(bucket, &fault);
            if fault != Fault::Status {
                eprintln!("salsa-dev testenv s3: {}", fault.line());
            }
            status(bucket)
        }
        Err(e) => json!({ "error": e }),
    };
    write.write_all(format!("{answer}\n").as_bytes()).await?;
    write.shutdown().await
}

/// Sends `fault` to the testenv whose directory is `dir` and gives its answer: the status after it.
pub async fn send(dir: &Path, fault: &Fault) -> Result<Value> {
    let socket = dir.join("control.sock");
    // A link from a directory too deep for a socket: a path that long can't be connected to.
    let socket = std::fs::read_link(&socket).unwrap_or(socket);
    let exchange = async {
        let mut stream = UnixStream::connect(&socket).await.with_context(|| {
            format!(
                "no salsa-dev testenv s3 answers at {}: --dir is the dir its --json prints",
                socket.display()
            )
        })?;
        stream
            .write_all(format!("{}\n", fault.line()).as_bytes())
            .await?;
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer).await?;
        anyhow::Ok(answer)
    };
    let answer = tokio::time::timeout(Duration::from_secs(10), exchange)
        .await
        .with_context(|| format!("{} didn't answer in 10 s", socket.display()))??;
    let value: Value = serde_json::from_str(answer.trim())
        .with_context(|| format!("{} answered {answer:?}", socket.display()))?;
    if let Some(e) = value.get("error").and_then(Value::as_str) {
        anyhow::bail!("{}: {e}", socket.display());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use salsa_edge::s3::{Bucket, Error};

    #[test]
    fn fault_lines_round_trip() {
        for fault in [
            Fault::Down,
            Fault::Up,
            Fault::Delay { ms: 1500 },
            Fault::Lose { n: 2 },
            Fault::Lock { state: OnOff::On },
            Fault::Lock { state: OnOff::Off },
            Fault::Status,
        ] {
            assert_eq!(Fault::parse(&fault.line()), Ok(fault));
        }
        assert!(Fault::parse("delay soon").is_err());
        assert!(Fault::parse("sideways").is_err());
    }

    /// The bucket as its `storage.toml` names it, read by the server's own `[storage]` parse and
    /// reached through the uploader's S3 client.
    fn client(env: &S3Env) -> Bucket {
        let config = salsa_edge::config::load_storage(&env.storage_toml)
            .unwrap()
            .expect("storage.toml has a [storage]");
        assert_eq!(config.bucket_url.as_str(), env.bucket.url);
        salsa_edge::storage::bucket(&config, "test").unwrap()
    }

    #[tokio::test]
    async fn a_put_and_a_list_then_down_and_up_from_the_control_socket() {
        let env = start().await.unwrap();
        let bucket = client(&env);
        let until = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 3600;
        assert!(bucket.object_lock().await.unwrap());
        bucket
            .put_locked("a/1", b"one".to_vec(), until)
            .await
            .unwrap();
        let listed = bucket.versions("a/").await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].key.as_str(), listed[0].size), ("a/1", 3));

        let down = send(env.dir.path(), &Fault::Down).await.unwrap();
        assert_eq!(down["down"], true);
        match bucket.put_locked("a/2", b"two".to_vec(), until).await {
            Err(Error::Status { status: 503, .. }) => {}
            other => panic!("a put while down: {other:?}"),
        }
        let up = send(env.dir.path(), &Fault::Up).await.unwrap();
        assert_eq!(up["down"], false);
        bucket
            .put_locked("a/2", b"two".to_vec(), until)
            .await
            .unwrap();

        send(env.dir.path(), &Fault::Lock { state: OnOff::Off })
            .await
            .unwrap();
        assert!(!bucket.object_lock().await.unwrap());
        let status = send(env.dir.path(), &Fault::Status).await.unwrap();
        assert_eq!(status["puts"], 2);
        assert_eq!(
            status["objects"][1],
            json!({"key": "a/2", "versions": 1, "bytes": 3})
        );

        // Only this user reaches the control socket and reads the secret; and it all goes with it.
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(env.dir.path()), 0o700);
        assert_eq!(mode(&env.secret_file), 0o600);
        let dir = env.dir.path().to_owned();
        drop(env);
        assert!(!dir.exists(), "{} outlived the testenv", dir.display());
    }

    /// Under a directory too deep for a socket's path (a check's scratch inside a session's
    /// `TMPDIR`), the socket is in a short directory of its own, and the testenv's directory
    /// still names it.
    #[tokio::test]
    async fn a_deep_directory_s_control_socket_is_in_a_short_one() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let deep = root.path().join("d".repeat(60)).join("e".repeat(60));
        std::fs::create_dir_all(&deep).unwrap();
        let env = start_in(&deep).await.unwrap();
        assert!(env.dir.path().starts_with(&deep));
        let named = env.dir.path().join("control.sock");
        assert!(named.as_os_str().len() > SOCKET_PATH_MAX);
        assert!(env.control.as_os_str().len() <= SOCKET_PATH_MAX);
        assert_eq!(std::fs::read_link(&named).unwrap(), env.control);
        assert_eq!(env.info_json()["control"], json!(env.control));
        let short = env.control.parent().unwrap().to_owned();
        let mode = std::fs::metadata(&short).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        // The faults are set by the testenv's directory, as from a shallow one.
        let down = send(env.dir.path(), &Fault::Down).await.unwrap();
        assert_eq!(down["down"], true);
        let up = send(env.dir.path(), &Fault::Up).await.unwrap();
        assert_eq!(up["down"], false);

        // The socket's directory goes with the testenv.
        let dir = env.dir.path().to_owned();
        drop(env);
        assert!(!short.exists(), "{} outlived the testenv", short.display());
        assert!(!dir.exists(), "{} outlived the testenv", dir.display());
    }

    #[tokio::test]
    async fn a_dir_with_no_testenv_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let e = send(dir.path(), &Fault::Down).await.unwrap_err();
        assert!(
            format!("{e:#}").contains("no salsa-dev testenv s3 answers"),
            "{e:#}"
        );
    }
}
