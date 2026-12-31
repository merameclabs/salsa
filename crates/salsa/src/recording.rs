//! `salsa recording`: the spool's recordings, listed, verified and
//! exported. It reads `STATE/spool/` and, to open a recording's data key, `STATE/keys/
//! recording.key`, as the keys process does; `list` reads the recordings' index in the store too,
//! so it lists every node's. It works while `salsa serve` runs: a recording
//! being written reads as incomplete.
//!
//! `verify` and `export` check a recording against its anchors too, after
//! the format's checks pass: one that contradicts them is invalid. `export` appends
//! `recording.exported` to the audit log before it prints.
//!
//! `uploads` says how far the upload to `[storage]`'s bucket has got, from
//! the state the server keeps; `fetch` reads a recording back from the bucket, each part's first
//! version, which Object Lock keeps as it was put, and checks the spool's copy against it or puts
//! it back in the spool. What someone with the uploader's key wrote there later (a newer version,
//! a delete marker, a key that is no part of the run from byte 0) is named on stderr and not read.
//!
//! - **The state directory:** `--state-dir`, else `$SALSA_STATE_DIR`, else `salsa serve`'s
//!   default, as for `salsa target`.
//! - **Errors** print `salsa recording: MESSAGE` and exit 1; a recording that fails verification
//!   prints `salsa recording: ID: MESSAGE`. Usage errors keep clap's exit 2.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use salsa_control::recordings::{RecordingRow, Removals};
use salsa_rec::anchor::Anchored;
use salsa_rec::{DataKey, Header, ReadError, Verified};
use serde_json::{Value, json};

use crate::admin::StateArgs;

#[derive(clap::Args, Debug)]
pub struct RecordingArgs {
    #[command(subcommand)]
    command: RecordingCommand,
}

#[derive(clap::Subcommand, Debug)]
enum RecordingCommand {
    /// List the recordings, newest first: every node's, from the recordings' index in the store,
    /// and those in this state directory's spool that it doesn't hold yet, from their headers.
    ///
    /// No recording key needed, and nothing is verified. STATE is complete or incomplete (one being
    /// written here reads as incomplete), live (being written on another node), removed (its node
    /// was removed with salsa node remove, and its file with it), missing (this node's, its file
    /// gone from the spool) or invalid (its header can't be read).
    List {
        /// Print JSON: {"recordings":[{"id","kind","target","principal","started_at",
        /// "duration_ms","state","bytes","error"}]}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Verify a recording: its header, every segment's seal and its place in the hash chain, then
    /// its anchors.
    ///
    /// Prints whether it is complete or incomplete (still being written, or its writer died) and
    /// how many of its segments are anchored, and exits 1 naming the segment if it was changed:
    /// anchored segments catch a recording cut at a segment boundary, and one rewritten with this
    /// node's keys.
    Verify {
        /// The recording's id: its session's id, ^s-[0-9a-f]{24}$.
        id: String,
        /// Print JSON: {"id","ok","state","segments","records","output_bytes","input_bytes",
        /// "redacted_bytes","duration_ms","torn_tail_bytes","anchored_segments","anchor",
        /// "proofs","error"}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Export a recording to stdout, after verifying it and its anchors: asciicast v2 (the
    /// default), which players such as asciinema play; JSONL, every record byte for byte, for
    /// audits; an agent session's trajectory, a line per call and per approval; or a desktop
    /// recording's video, an MP4 that any player seeks, decoded again from its records in a
    /// sandbox.
    ///
    /// A recording that fails verification exports nothing. The export is audited.
    Export {
        /// The recording's id: its session's id, ^s-[0-9a-f]{24}$.
        id: String,
        #[arg(long, value_enum, default_value_t = Format::Cast)]
        format: Format,
        /// With --format trajectory: write each image of the recording (every image a reply
        /// carried, and every approval's screen) once, as DIR/SHA256.png, or DIR/SHA256.jpg for
        /// a JPEG (an observation whose PNG was over max_bytes). DIR is made when
        /// missing; a file already there is left alone.
        #[arg(long, value_name = "DIR")]
        images: Option<PathBuf>,
        #[command(flatten)]
        state: StateArgs,
    },
    /// How far the upload to the config's [storage] bucket has got: the bucket, whether it has
    /// Object Lock, the latest failure, and each recording not yet whole in the bucket with the
    /// bytes it holds of it.
    Uploads {
        /// Print the server's upload state as JSON: {"bucket","prefix","object_lock",
        /// "anchors_uploaded","recordings":{ID:{"uploaded","whole","error"}},"done","error",
        /// "failing_since_ms","last_upload_ms"}.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Read a recording back from the config's [storage] bucket: each part's first version, which
    /// Object Lock keeps as it was put whatever was written over it later.
    ///
    /// With the recording in the spool, check that the spool's copy starts with the bucket's (exit
    /// 1 when they differ); without it, put the bucket's copy in the spool, where verify and export
    /// read it.
    Fetch {
        /// The recording's id: its session's id, ^s-[0-9a-f]{24}$.
        id: String,
        /// Write the bucket's copy to FILE (made new) instead, and compare nothing.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        #[command(flatten)]
        state: StateArgs,
    },
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    /// asciicast v2.
    Cast,
    /// One JSON object per record, the header first.
    Jsonl,
    /// An agent session's calls, approvals and images: a line per call and per
    /// approval event, between a header line and an end line.
    Trajectory,
    /// A desktop recording's video: AV1 at two pictures a second, with a key frame
    /// at least each minute, and the session's sound as Opus, in an MP4.
    Mp4,
}

/// `salsa recording`.
pub fn recording(args: RecordingArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    // A usage error, as clap's are.
    if let RecordingCommand::Export {
        format,
        images: Some(_),
        ..
    } = &args.command
        && *format != Format::Trajectory
    {
        eprintln!("salsa recording: --images goes only with --format trajectory");
        return ExitCode::from(2);
    }
    let mut stdout = std::io::stdout().lock();
    match run(args, default) {
        Ok(Done { out, ok }) => {
            if stdout.write_all(&out).is_err() {
                return ExitCode::FAILURE;
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("salsa recording: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// What a command prints on stdout, and whether it succeeded (an invalid recording prints its
/// own message on stderr).
struct Done {
    out: Vec<u8>,
    ok: bool,
}

fn run(args: RecordingArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<Done> {
    match args.command {
        RecordingCommand::List { json, state } => {
            let state = state.resolve(default)?;
            let out = list(&state, json)?;
            Ok(Done {
                out: out.into_bytes(),
                ok: true,
            })
        }
        RecordingCommand::Verify { id, json, state } => {
            let state = state.resolve(default)?;
            let checked = check(&state, &id, None)?;
            let (out, ok) = match checked {
                Ok(Checked { v, anchored, .. }) => (
                    if json {
                        format!("{}\n", verify_json(&id, Ok((&v, &anchored))))
                    } else {
                        format!(
                            "{}\n{}\n",
                            verify_line(&id, &v),
                            anchored_line(&id, &v, &anchored)
                        )
                    },
                    true,
                ),
                Err(message) => {
                    eprintln!("salsa recording: {id}: {message}");
                    let out = if json {
                        format!("{}\n", verify_json(&id, Err(&message)))
                    } else {
                        String::new()
                    };
                    (out, false)
                }
            };
            Ok(Done {
                out: out.into_bytes(),
                ok,
            })
        }
        RecordingCommand::Uploads { json, state } => {
            let state = state.resolve(default)?;
            Ok(Done {
                out: uploads(&state, json)?.into_bytes(),
                ok: true,
            })
        }
        RecordingCommand::Fetch { id, out, state } => {
            // --config (StateArgs'): the server's config file, whose [storage] names the bucket.
            let Some(config) = state.config.clone() else {
                bail!(
                    "--config is needed: the server's config file, whose [storage] names the bucket"
                );
            };
            let state = state.resolve(default)?;
            fetch(&state, &id, &config, out.as_deref())
        }
        RecordingCommand::Export {
            id,
            format,
            images,
            state,
        } => {
            let state = state.resolve(default)?;
            let out = match check(&state, &id, Some(format))? {
                Ok(Checked { v, data, .. }) if format == Format::Mp4 => {
                    if v.header.kind != salsa_rec::DESKTOP_KIND {
                        bail!(
                            "{id} is a {} recording: only a desktop's has a video",
                            v.header.kind
                        );
                    }
                    mp4(&state, &id, &data, v.t_last_us)?
                }
                Ok(Checked {
                    export,
                    images: found,
                    ..
                }) => {
                    if let Some(dir) = &images {
                        salsa_rec::write_images(dir, &found)?;
                    }
                    export
                }
                Err(message) => {
                    eprintln!("salsa recording: {id}: {message}");
                    return Ok(Done {
                        out: Vec::new(),
                        ok: false,
                    });
                }
            };
            let format_name = match format {
                Format::Cast => "cast",
                Format::Jsonl => "jsonl",
                Format::Trajectory => "trajectory",
                Format::Mp4 => "mp4",
            };
            crate::admin::audit_now(
                &state,
                &id,
                &salsa_control::audit::Event::RecordingExported {
                    format: format_name,
                },
            )?;
            Ok(Done { out, ok: true })
        }
    }
}

/// `salsa recording uploads`: `anchors/storage.json`, as JSON or in lines.
fn uploads(state: &Path, json: bool) -> Result<String> {
    let path = state.join("anchors").join(salsa_edge::storage::STATE_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(
            "no upload state in {}: the config has no [storage], or salsa serve hasn't run \
             with it",
            path.display()
        ),
        Err(e) => bail!("reading {}: {e}", path.display()),
    };
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| anyhow!("{} isn't the upload state: {e}", path.display()))?;
    if json {
        return Ok(format!("{v}\n"));
    }
    Ok(salsa_edge::storage::describe(&v))
}

/// `salsa recording fetch`.
fn fetch(state: &Path, id: &str, config: &Path, out: Option<&Path>) -> Result<Done> {
    if !salsa_rec::valid_id(id) {
        bail!("{id:?} isn't a recording id: ^s-[0-9a-f]{{24}}$");
    }
    let storage = salsa_edge::config::load_storage(config)?
        .ok_or_else(|| anyhow!("{} has no [storage]", config.display()))?;
    let bucket = salsa_edge::storage::bucket(&storage, env!("CARGO_PKG_VERSION"))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let fetched = runtime.block_on(salsa_edge::storage::fetch(
        &bucket,
        &storage.prefix,
        Some(id),
    ))?;
    for key in &fetched.overwritten {
        eprintln!(
            "salsa recording: {id}: {key} was written over or deleted after it was put; its \
             first version is read"
        );
    }
    for key in &fetched.stray {
        eprintln!(
            "salsa recording: {id}: {key} isn't one of the parts that run on from byte 0 to \
             the recording's end; it is left out"
        );
    }
    if fetched.bytes.is_empty() {
        bail!("the bucket has nothing of {id}");
    }
    let n = fetched.bytes.len();
    let write_new = |path: &Path| -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| anyhow!("creating {}: {e}", path.display()))?;
        file.write_all(&fetched.bytes)?;
        file.sync_all()?;
        Ok(())
    };
    if let Some(path) = out {
        write_new(path)?;
        return Ok(Done {
            out: format!("{id}: {n} bytes from the bucket in {}\n", path.display()).into_bytes(),
            ok: true,
        });
    }
    let spool = state.join("spool");
    let path = salsa_rec::recording_path(&spool, id);
    match std::fs::read(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            write_new(&path)?;
            Ok(Done {
                out: format!("{id}: {n} bytes from the bucket put in the spool\n").into_bytes(),
                ok: true,
            })
        }
        Err(e) => bail!("reading {}: {e}", path.display()),
        Ok(local) => {
            let same = local.iter().zip(&fetched.bytes).position(|(a, b)| a != b);
            match same {
                None if local.len() >= n => Ok(Done {
                    out: format!(
                        "{id}: the spool's copy holds the bucket's {n} bytes{}\n",
                        if local.len() > n {
                            format!(", and {} more not uploaded yet", local.len() - n)
                        } else {
                            String::new()
                        }
                    )
                    .into_bytes(),
                    ok: true,
                }),
                None => {
                    eprintln!(
                        "salsa recording: {id}: the spool's copy is {} bytes, shorter than the \
                         bucket's {n}: it was cut",
                        local.len()
                    );
                    Ok(Done {
                        out: Vec::new(),
                        ok: false,
                    })
                }
                Some(at) => {
                    eprintln!(
                        "salsa recording: {id}: the spool's copy differs from the bucket's at \
                         byte {at}"
                    );
                    Ok(Done {
                        out: Vec::new(),
                        ok: false,
                    })
                }
            }
        }
    }
}

/// A recording that verified and agrees with its anchors.
struct Checked {
    /// The recording's file, as it was read.
    data: Vec<u8>,
    /// Its export, as verifying it made it; empty without one.
    export: Vec<u8>,
    /// A trajectory export's images.
    images: Vec<([u8; 32], Vec<u8>)>,
    v: Verified,
    anchored: Anchored,
}

/// Verifies the recording `id` by the format's rules, exporting it in `format` as it does, then
/// against its anchors. The inner error is why it is invalid, a damaged
/// anchor log included, so that the format's message comes first; a recording that isn't there but
/// that an anchor holds is named as such.
fn check(state: &Path, id: &str, format: Option<Format>) -> Result<Result<Checked, String>> {
    let (data, there) = match find(state, id)? {
        Some(found) => found,
        None => {
            let held = match crate::anchors::load(state) {
                Ok(Some(Ok(log))) => salsa_rec::anchor::held_of(&log, id).last().copied(),
                _ => None,
            };
            match held {
                Some(h) => bail!(
                    "no recording named {id}, but anchor {} holds its segment {}",
                    h.anchor,
                    h.index
                ),
                None => bail!("no recording named {id}"),
            }
        }
    };
    let key = |h: &Header| data_key(state, id, h);
    let mut images = Vec::new();
    let exported = match format {
        None | Some(Format::Mp4) => {
            salsa_rec::verify(&data, id, key, |_| {}).map(|v| (Vec::new(), v))
        }
        Some(Format::Cast) => salsa_rec::export_cast(&data, id, key),
        Some(Format::Jsonl) => salsa_rec::export_jsonl(&data, id, key),
        Some(Format::Trajectory) => salsa_rec::export_trajectory(&data, id, key).map(|(t, v)| {
            images = t.images;
            (t.lines, v)
        }),
    };
    let (export, verified) = match exported {
        Ok(exported) => exported,
        Err(ReadError::Invalid(message)) => return Ok(Err(message)),
        Err(ReadError::Key(message) | ReadError::Io(message)) => bail!(message),
        Err(ReadError::NoExport(message)) => bail!("{message}; export it with --format jsonl"),
    };
    let log = match &there {
        None => crate::anchors::load(state)?,
        Some(There { log, public, .. }) => crate::anchors::checked(log, || Ok(*public))?,
    };
    let anchored = match log {
        None => Anchored::default(),
        Some(Err(e)) => return Ok(Err(format!("the anchor log: {}", e.located()))),
        Some(Ok(log)) => {
            match salsa_rec::anchor::check_recording(&log, id, &verified.segment_hashes) {
                Ok(anchored) => anchored,
                Err(message) => return Ok(Err(message)),
            }
        }
    };
    Ok(Ok(Checked {
        data,
        export,
        images,
        v: verified,
        anchored,
    }))
}

/// Another node's recording, read over a link: that node's anchor log with
/// its anchor key's public key, which check it there.
struct There {
    log: Vec<u8>,
    public: [u8; 32],
}

/// The recording `id`'s file: this state directory's spool's; or, when the recordings' index says
/// another node's spool has it, that node's, read over a link with its anchor log,
/// so that it is verified and exported here as that node would. `None` when
/// no node has it; an error naming the node when an admin removed it since the recording started.
fn find(state: &Path, id: &str) -> Result<Option<(Vec<u8>, Option<There>)>> {
    if let Some(data) = read(state, id)? {
        return Ok(Some((data, None)));
    }
    let location = salsa_control::store::store_location(state)?;
    if location.file().is_some_and(|f| !f.exists()) {
        return Ok(None);
    }
    let store = crate::opened::to_read(state)?;
    let Some(row) = store.recording(id)? else {
        return Ok(None);
    };
    if store.node_removals()?.took(&row) {
        bail!(
            "{id} was on node {}, which was removed (salsa node remove): its file went with that \
             node's spool",
            row.node
        );
    }
    if salsa_edge::cluster::node_name(state).as_deref() == Some(row.node.as_str()) {
        return Ok(None);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (data, there) = runtime
        .block_on(from_node(state, &store, &row.node, id))
        .with_context(|| format!("{id} is on node {}", row.node))?;
    Ok(Some((data, Some(there))))
}

/// The recording `id`'s file and the anchor log of `node`, whose spool has it, over a link.
async fn from_node(
    state: &Path,
    store: &salsa_control::store::Store,
    node: &str,
    id: &str,
) -> Result<(Vec<u8>, There)> {
    let mut link = crate::link::connect(state, store, node).await?;
    let (status, _, file) = link
        .post(
            "/cluster/recording",
            &json!({"recording": id, "part": "file"}),
            usize::MAX,
        )
        .await?;
    if status == hyper::StatusCode::NOT_FOUND {
        bail!("{node}'s spool has no file of it");
    }
    if status != hyper::StatusCode::OK {
        bail!(
            "{node} didn't give its file ({status}): {}",
            String::from_utf8_lossy(&file)
        );
    }
    let (log, public) = link.anchors(Some(id)).await?;
    Ok((
        file.to_vec(),
        There {
            log: log.to_vec(),
            public,
        },
    ))
}

/// A verified desktop recording's video: muxed from its audit track when it has a whole one
/// (`salsa_edge::audit_push`), else made by a replay ([`replayed`]).
fn mp4(state: &Path, id: &str, data: &[u8], end_us: u64) -> Result<Vec<u8>> {
    let mut track = salsa_rec::mp4::AuditTrack::new(tempfile::tempfile()?);
    let mut why = None;
    let verified = salsa_rec::verify(
        data,
        id,
        |h| data_key(state, id, h),
        |r| {
            if why.is_none() {
                why = salsa_edge::audit_push(&mut track, r.t_us, r.kind, r.payload).err();
            }
        },
    );
    if let Err(e) = verified {
        bail!("{id}: {e}");
    }
    let started = track.started();
    let why = match why {
        Some(why) => why,
        None => {
            let mut out = Vec::new();
            match track.finish(end_us, &mut out) {
                Ok(_) => {
                    eprintln!("salsa recording: {id}: its video is muxed from its audit track");
                    return Ok(out);
                }
                Err(why) => why,
            }
        }
    };
    if started {
        eprintln!("salsa recording: {id}: its audit track isn't whole ({why}): replaying it");
    }
    replayed(state, id, data, end_us)
}

/// A verified desktop recording's video made by a replay: `salsa replay`, started from
/// this binary with one end of a socket pair as its fd 3, gets the recording's records, verified
/// again as they are read, and sends the video's samples back, which are muxed into the MP4 here.
fn replayed(state: &Path, id: &str, data: &[u8], end_us: u64) -> Result<Vec<u8>> {
    use command_fds::{CommandFdExt, FdMapping};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;

    let (ours, theirs) = UnixStream::pair()?;
    let program = std::env::current_exe()?;
    let mut command = std::process::Command::new(program);
    command
        .arg0("salsa")
        .args(["replay", "--recording", id, "--parent"])
        .arg(std::process::id().to_string())
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null());
    if let Some(filter) = std::env::var_os("RUST_LOG") {
        command.env("RUST_LOG", filter);
    }
    command.fd_mappings(vec![FdMapping {
        parent_fd: OwnedFd::from(theirs),
        child_fd: 3,
    }])?;
    let mut child = command
        .spawn()
        .map_err(|e| anyhow!("starting salsa replay: {e}"))?;
    drop(command);
    let mut writer = ours.try_clone()?;
    let mut reader = std::io::BufReader::with_capacity(256 * 1024, ours);
    let mut out = Vec::new();
    let made = std::thread::scope(|scope| {
        let feeder = scope.spawn(move || {
            let mut w = std::io::BufWriter::with_capacity(256 * 1024, &mut writer);
            let mut failed = None;
            let verified = salsa_rec::verify(
                data,
                id,
                |h| data_key(state, id, h),
                |r| {
                    if failed.is_none() {
                        let mut record =
                            Vec::with_capacity(salsa_rec::RECORD_HEAD + r.payload.len());
                        salsa_rec::encode_record(&mut record, r.t_us, r.kind, r.payload);
                        if let Err(e) = w.write_all(&record) {
                            failed = Some(e);
                        }
                    }
                },
            );
            if failed.is_none() && verified.is_ok() {
                let _ = w.write_all(&[0; salsa_rec::RECORD_HEAD]);
            }
            let _ = w.flush();
            drop(w);
            let _ = writer.shutdown(std::net::Shutdown::Write);
        });
        let made =
            salsa_rec::mp4::from_replay(&mut reader, tempfile::tempfile()?, &mut out, end_us);
        let _ = feeder.join();
        anyhow::Ok(made)
    })?;
    let status = child.wait()?;
    match made {
        Ok(_) if status.success() => Ok(out),
        Ok(_) => bail!("salsa replay exited with {status}"),
        Err(e) if status.success() => bail!("{id}'s video: {e}"),
        Err(e) => bail!("{id}'s video: {e} (salsa replay exited with {status})"),
    }
}

/// The recording's file in the spool.
fn recording_path(state: &Path, id: &str) -> PathBuf {
    salsa_rec::recording_path(&salsa_edge::spool_dir(state), id)
}

/// The recording file's bytes, `None` when there is no such file.
fn read(state: &Path, id: &str) -> Result<Option<Vec<u8>>> {
    if !salsa_rec::valid_id(id) {
        bail!("the recording id must match ^s-[0-9a-f]{{24}}$");
    }
    let path = recording_path(state, id);
    match std::fs::read(&path) {
        Ok(data) => Ok(Some(data)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(anyhow!("reading {}: {e}", path.display())),
    }
}

/// Opens the recording's data key with the node's recording key. A wrap that doesn't open under
/// the key the header names was changed: the header is invalid.
fn data_key(state: &Path, id: &str, header: &Header) -> Result<DataKey, ReadError> {
    let key = salsa_keys::RecordingKey::open(state).map_err(ReadError::Key)?;
    if header.key.kek != key.kek() {
        return Err(ReadError::Key(format!(
            "{id} is sealed under the recording key {}, not this node's {}",
            header.key.kek,
            key.kek()
        )));
    }
    let wrapped = header.wrapped_key().unwrap_or_default();
    let opened = key
        .open_data_key(id, &header.key.kek, &wrapped)
        .map_err(|e| ReadError::Invalid(format!("the header: {e}")))?;
    Ok(DataKey::from_bytes(opened.as_slice()).expect("a 32-byte key"))
}

/// `ID: complete: N segments, M records, D s`, and the torn tail of an incomplete one.
fn verify_line(id: &str, v: &Verified) -> String {
    let mut line = format!(
        "{id}: {}: {} segments, {} records, {} s",
        v.state(),
        v.segments,
        v.records,
        seconds(v.t_last_us / 1000)
    );
    if v.torn_tail_bytes > 0 {
        line.push_str(&format!(
            "; a torn final segment of {} bytes",
            v.torn_tail_bytes
        ));
    }
    line
}

/// `ID: anchored: K of N segments, by anchor A`, or `ID: not anchored yet`.
fn anchored_line(id: &str, v: &Verified, a: &Anchored) -> String {
    match a.anchor {
        Some(anchor) => format!(
            "{id}: anchored: {} of {} segments, by anchor {anchor}",
            a.anchored_segments, v.segments
        ),
        None => format!("{id}: not anchored yet"),
    }
}

fn verify_json(id: &str, v: Result<(&Verified, &Anchored), &str>) -> Value {
    match v {
        Ok((v, a)) => json!({
            "id": id,
            "ok": true,
            "state": v.state(),
            "segments": v.segments,
            "records": v.records,
            "output_bytes": v.output_bytes,
            "input_bytes": v.input_bytes,
            "redacted_bytes": v.redacted_bytes,
            "duration_ms": v.t_last_us / 1000,
            "torn_tail_bytes": v.torn_tail_bytes,
            "anchored_segments": a.anchored_segments,
            "anchor": a.anchor,
            "proofs": a.proofs.iter().map(|p| p.to_value()).collect::<Vec<_>>(),
            "error": null,
        }),
        Err(message) => json!({
            "id": id,
            "ok": false,
            "state": "invalid",
            "segments": null,
            "records": null,
            "output_bytes": null,
            "input_bytes": null,
            "redacted_bytes": null,
            "duration_ms": null,
            "torn_tail_bytes": null,
            "anchored_segments": null,
            "anchor": null,
            "proofs": null,
            "error": message,
        }),
    }
}

/// Milliseconds as seconds, to a tenth.
fn seconds(ms: u64) -> String {
    format!("{}.{}", ms / 1000, ms % 1000 / 100)
}

/// A line of the list.
struct Line {
    id: String,
    /// The header's: `None` when it can't be read.
    head: Option<Head>,
    duration_ms: Option<u64>,
    state: &'static str,
    bytes: u64,
    error: Option<String>,
}

/// A recording's kind, target, principal and start.
struct Head {
    kind: String,
    target: String,
    principal: String,
    started_at: String,
}

impl Line {
    /// A recording in the spool, scanned now.
    fn scanned(id: &str, path: &Path) -> Self {
        let summary = std::fs::File::open(path)
            .map_err(|e| e.to_string())
            .and_then(|mut f| salsa_rec::scan(&mut f, id).unwrap_or_else(|e| Err(e.to_string())));
        match summary {
            Ok(s) => Self {
                id: id.to_owned(),
                head: Some(Head {
                    kind: s.header.kind.clone(),
                    target: s.header.target.clone(),
                    principal: s.header.principal.clone(),
                    started_at: s.header.started_at.clone(),
                }),
                duration_ms: Some(s.t_last_us / 1000),
                state: s.state(),
                bytes: s.bytes,
                error: None,
            },
            // Its size even when its header can't be read.
            Err(error) => Self {
                id: id.to_owned(),
                head: None,
                duration_ms: None,
                state: "invalid",
                bytes: std::fs::metadata(path).map_or(0, |m| m.len()),
                error: Some(error),
            },
        }
    }

    /// A recording as its row in the index has it, in `state`.
    fn indexed(r: &RecordingRow, state: &'static str) -> Self {
        Self {
            id: r.id.clone(),
            head: Some(Head {
                kind: r.kind.clone(),
                target: r.target.clone(),
                principal: r.principal.clone(),
                started_at: r.started_at.clone(),
            }),
            duration_ms: Some(r.end.map_or(0, |e| e.duration_ms)),
            state,
            bytes: r.end.map_or(0, |e| e.bytes),
            error: None,
        }
    }
}

/// The recordings' index, newest first, and the nodes removed: none when the
/// state directory has no store yet.
fn indexed(state: &Path) -> Result<(Vec<RecordingRow>, Removals)> {
    let location = salsa_control::store::store_location(state)?;
    if location.file().is_some_and(|f| !f.exists()) {
        return Ok(Default::default());
    }
    let store = crate::opened::to_read(state)?;
    Ok((store.recordings()?, store.node_removals()?))
}

/// The ids of the recordings in `spool` ([`salsa_rec::ids`]): none when there is no spool yet.
fn in_spool(spool: &Path) -> Result<std::collections::BTreeSet<String>> {
    match salsa_rec::ids(spool) {
        Ok(ids) => Ok(ids.into_iter().collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => bail!("reading {}: {e}", spool.display()),
    }
}

/// Every node's recordings, from the index, and those of this state directory's spool that it
/// doesn't hold yet, newest first (those whose header can't be read last). One of this spool's
/// that hasn't ended is read now (complete or incomplete, as its file is); one whose node an admin
/// removed since it started is `removed`; one of this
/// node's whose file is gone is `missing`; another node's that hasn't ended is `live`.
fn list(state: &Path, json: bool) -> Result<String> {
    let spool = salsa_edge::spool_dir(state);
    let mut local = in_spool(&spool)?;
    let here = salsa_edge::cluster::node_name(state);
    let (rows, removals) = indexed(state)?;
    let mut lines: Vec<Line> = rows
        .iter()
        .map(|r| {
            let path = salsa_rec::recording_path(&spool, &r.id);
            match (local.remove(&r.id), r.end) {
                (true, None) => Line::scanned(&r.id, &path),
                (true, Some(e)) => {
                    Line::indexed(r, if e.complete { "complete" } else { "incomplete" })
                }
                (false, _) if removals.took(r) => Line::indexed(r, "removed"),
                (false, _) if here.as_deref() == Some(r.node.as_str()) => {
                    Line::indexed(r, "missing")
                }
                (false, None) => Line::indexed(r, "live"),
                (false, Some(e)) => {
                    Line::indexed(r, if e.complete { "complete" } else { "incomplete" })
                }
            }
        })
        .collect();
    lines.extend(
        local
            .iter()
            .map(|id| Line::scanned(id, &salsa_rec::recording_path(&spool, id))),
    );
    // Newest first: by started_at, then id; those whose header can't be read last.
    lines.sort_by(|a, b| {
        let started = |l: &Line| l.head.as_ref().map(|h| h.started_at.clone());
        started(b).cmp(&started(a)).then_with(|| b.id.cmp(&a.id))
    });
    if json {
        let recordings: Vec<Value> = lines
            .iter()
            .map(|l| match &l.head {
                Some(h) => json!({
                    "id": l.id,
                    "kind": h.kind,
                    "target": h.target,
                    "principal": h.principal,
                    "started_at": h.started_at,
                    "duration_ms": l.duration_ms,
                    "state": l.state,
                    "bytes": l.bytes,
                    "error": null,
                }),
                None => json!({
                    "id": l.id,
                    "kind": null,
                    "target": null,
                    "principal": null,
                    "started_at": null,
                    "duration_ms": null,
                    "state": l.state,
                    "bytes": l.bytes,
                    "error": l.error,
                }),
            })
            .collect();
        return Ok(format!("{}\n", json!({ "recordings": recordings })));
    }
    let rows: Vec<[String; 8]> = lines
        .iter()
        .map(|l| match &l.head {
            Some(h) => [
                l.id.clone(),
                h.kind.clone(),
                h.target.clone(),
                h.principal.clone(),
                h.started_at.clone(),
                format!("{} s", seconds(l.duration_ms.unwrap_or(0))),
                l.state.into(),
                size(l.bytes),
            ],
            None => [
                l.id.clone(),
                "-".into(),
                "-".into(),
                "-".into(),
                "-".into(),
                "-".into(),
                l.state.into(),
                size(l.bytes),
            ],
        })
        .collect();
    Ok(crate::admin::table(
        [
            "ID",
            "KIND",
            "TARGET",
            "PRINCIPAL",
            "STARTED",
            "DURATION",
            "STATE",
            "SIZE",
        ],
        &rows,
    ))
}

/// A file size: bytes, KiB or MiB.
fn size(bytes: u64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{:.1} KiB", b as f64 / 1024.0),
        b => format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0)),
    }
}
