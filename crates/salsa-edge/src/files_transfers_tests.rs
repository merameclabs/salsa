// A session's transfers through the router: uploads in parts, offers the remote reads, downloads
// with ranges and as archives. The adapter is played. Included in the router tests (`http.rs`).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use salsa_ipc::{
    CopiedFile, FILE_PIECE, FILE_WINDOW, FileAnswer, FileEntry, FileKind, FileSource, FileStep,
    FileWay, FromAdapter, HeldPut, IfExists, JobError, JobErrorCode, LeftWhy, ManyItem,
    ToAdapter,
};
use salsa_proto::files::FilesMessage;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use super::*;
use crate::app_api::tests::{LOGIN_HOST, SO, h, login_state, signed_in, with};
use crate::files::session::{Kind, Played, SessionFiles, Setup, Whose};
use crate::hub::{Cmd, Hub};

const S: &str = "s-0000000000000000000000f9";

/// A target's files, and what the adapter that reaches them saw.
#[derive(Default)]
struct Disk {
    files: BTreeMap<String, Vec<u8>>,
    folders: Vec<String>,
    /// The uploads open there, by transfer.
    puts: HashMap<u64, (String, u64, Vec<u8>)>,
    /// What each `Put` said of its file.
    asked: HashMap<u64, (Option<i64>, IfExists)>,
    /// An upload's `Finish` is answered once this lets it.
    finish: Option<Arc<tokio::sync::Semaphore>>,
    /// The most `Write`s and `Read`s that waited unanswered.
    most_waiting: usize,
    steps: Vec<String>,
}

type SharedDisk = Arc<Mutex<Disk>>;

fn refuse(code: JobErrorCode, message: &str) -> Result<FileAnswer, JobError> {
    Err(JobError {
        code,
        message: message.into(),
    })
}

/// A read open there.
enum Get {
    One { data: Vec<u8>, at: usize },
    Many { items: Vec<(ManyItem, Vec<u8>)>, next: usize, at: usize },
}

fn answer(
    disk: &mut Disk,
    gets: &mut HashMap<u64, Get>,
    transfer: u64,
    step: FileStep,
) -> Result<FileAnswer, JobError> {
    let abs = |p: &str| match p {
        "" => "/home/u".to_owned(),
        p if p.starts_with('/') => p.to_owned(),
        p => format!("/home/u/{p}"),
    };
    match step {
        FileStep::Put {
            path,
            size,
            if_exists,
            modified_at,
        } => {
            let mut path = abs(&path);
            if path.starts_with("/locked/") {
                return refuse(JobErrorCode::PermissionDenied, "you may not write there");
            }
            if disk.files.contains_key(&path) {
                match if_exists {
                    IfExists::Fail => return refuse(JobErrorCode::Exists, "it is there already"),
                    IfExists::KeepBoth => path.push_str(" (1)"),
                    IfExists::Replace => {}
                }
            }
            disk.asked.insert(transfer, (modified_at, if_exists));
            disk.puts.insert(transfer, (path.clone(), size, Vec::new()));
            Ok(FileAnswer::Opened {
                path,
                size: None,
                modified_at: None,
                replaces: false,
            })
        }
        FileStep::Write(data) => {
            let Some((_, _, bytes)) = disk.puts.get_mut(&transfer) else {
                return refuse(JobErrorCode::NotFound, "no such upload");
            };
            bytes.extend(data);
            Ok(FileAnswer::Written {
                offset: bytes.len() as u64,
            })
        }
        FileStep::Finish => match disk.puts.remove(&transfer) {
            Some((path, size, bytes)) => {
                assert_eq!(size, bytes.len() as u64);
                let sha256 = Some(Sha256::digest(&bytes).into());
                disk.files.insert(path.clone(), bytes);
                Ok(FileAnswer::Done { path, size, sha256 })
            }
            None => {
                let sha256 = match gets.remove(&transfer) {
                    Some(Get::One { data, .. }) => Some(Sha256::digest(&data).into()),
                    _ => None,
                };
                Ok(FileAnswer::Done {
                    path: String::new(),
                    size: 0,
                    sha256,
                })
            }
        },
        FileStep::Cancel => {
            disk.puts.remove(&transfer);
            gets.remove(&transfer);
            Ok(FileAnswer::Cancelled)
        }
        FileStep::MakeFolder { path } => {
            let path = abs(&path);
            disk.folders.push(path.clone());
            Ok(FileAnswer::Made { path })
        }
        FileStep::Stat { path } => {
            let path = abs(&path);
            let inside = format!("{path}/");
            let (kind, size) = match disk.files.get(&path) {
                Some(f) => (FileKind::File, Some(f.len() as u64)),
                None if disk.files.keys().any(|k| k.starts_with(&inside)) => (FileKind::Folder, None),
                None => return refuse(JobErrorCode::NotFound, "nothing is there"),
            };
            let entry = FileEntry {
                name: path.rsplit('/').next().unwrap().into(),
                kind,
                size,
                modified_at: Some(1_700_000_000),
                usable: true,
            };
            Ok(FileAnswer::Stat { path, entry })
        }
        FileStep::Get { from, offset, .. } => {
            let path = match from {
                FileSource::Path(path) => path,
                FileSource::Copied { offer, file } => format!("/copied/{offer}/{file}"),
            };
            let Some(data) = disk.files.get(&path).cloned() else {
                return refuse(JobErrorCode::NotFound, "nothing is there");
            };
            let size = Some(data.len() as u64);
            let at = offset as usize;
            gets.insert(transfer, Get::One { data, at });
            Ok(FileAnswer::Opened {
                path,
                size,
                modified_at: Some(1_700_000_000),
                replaces: false,
            })
        }
        FileStep::GetMany { paths } => {
            let mut items = Vec::new();
            for root in paths.iter().map(|p| abs(p)) {
                let up = root.rsplit_once('/').unwrap().0.len() + 1;
                for (path, data) in &disk.files {
                    if *path == root || path.starts_with(&format!("{root}/")) {
                        let skipped = path.ends_with("secret").then(|| "permission denied".into());
                        let item = ManyItem {
                            name: path[up..].into(),
                            folder: false,
                            size: Some(data.len() as u64),
                            modified_at: Some(1_700_000_000),
                            skipped,
                        };
                        items.push((item, data.clone()));
                    }
                }
            }
            gets.insert(transfer, Get::Many { items, next: 0, at: 0 });
            Ok(FileAnswer::Opened {
                path: String::new(),
                size: None,
                modified_at: None,
                replaces: false,
            })
        }
        FileStep::Next => match gets.get_mut(&transfer) {
            Some(Get::Many { items, next, at }) => {
                *at = 0;
                *next += 1;
                Ok(FileAnswer::Item(items.get(*next - 1).map(|i| i.0.clone())))
            }
            _ => refuse(JobErrorCode::NotFound, "no such download"),
        },
        FileStep::Read => {
            let (data, at) = match gets.get_mut(&transfer) {
                Some(Get::One { data, at }) => (&data[..], at),
                Some(Get::Many { items, next, at }) => (&items[*next - 1].1[..], at),
                None => return refuse(JobErrorCode::NotFound, "no such download"),
            };
            let end = (*at + FILE_PIECE).min(data.len());
            let piece = data[*at..end].to_vec();
            *at = end;
            Ok(FileAnswer::Data(piece))
        }
        FileStep::List { path, after, limit } => {
            assert_eq!((after, limit), (None, 1000));
            Ok(FileAnswer::Listing {
                path: abs(&path),
                entries: vec![FileEntry {
                    name: "notes.txt".into(),
                    kind: FileKind::File,
                    size: Some(3),
                    modified_at: Some(0),
                    usable: true,
                }],
                next: None,
                cut: false,
            })
        }
        FileStep::Held => Ok(FileAnswer::Held(
            (disk.puts.iter())
                .map(|(t, (path, size, bytes))| HeldPut {
                    transfer: *t,
                    asked: path.clone(),
                    path: path.clone(),
                    size: *size,
                    modified_at: disk.asked[t].0,
                    if_exists: disk.asked[t].1,
                    offset: bytes.len() as u64,
                })
                .collect(),
        )),
    }
}

/// Plays the folders' adapter over `disk`; what isn't a step goes to the receiver.
fn serve(
    disk: SharedDisk,
    mut adapter: mpsc::Receiver<ToAdapter>,
    says: mpsc::UnboundedSender<FromAdapter>,
) -> mpsc::UnboundedReceiver<ToAdapter> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut gets = HashMap::new();
        while let Some(message) = adapter.recv().await {
            // What came meanwhile waits behind it.
            tokio::task::yield_now().await;
            match message {
                ToAdapter::File { id, transfer, step } => {
                    let gate = disk.lock().unwrap().finish.clone();
                    if let (Some(gate), FileStep::Finish) = (gate, &step) {
                        let (disk, says) = (disk.clone(), says.clone());
                        tokio::spawn(async move {
                            gate.acquire().await.unwrap().forget();
                            let answer = answer(&mut disk.lock().unwrap(), &mut HashMap::new(), transfer, step);
                            let _ = says.send(FromAdapter::File { id, answer });
                        });
                        continue;
                    }
                    let mut disk = disk.lock().unwrap();
                    disk.most_waiting = disk.most_waiting.max(adapter.len() + 1);
                    disk.steps.push(format!("{step:?}"));
                    let answer = answer(&mut disk, &mut gets, transfer, step);
                    let _ = says.send(FromAdapter::File { id, answer });
                }
                other => {
                    let _ = tx.send(other);
                }
            }
        }
    });
    rx
}

/// A signed-in person's session, its adapter played.
struct Rig {
    state: AppState,
    app: Router,
    alice: (&'static str, String),
    alice_id: String,
    files: Arc<SessionFiles>,
    disk: SharedDisk,
    /// What the adapter is sent but steps.
    sent: mpsc::UnboundedReceiver<ToAdapter>,
    says: mpsc::UnboundedSender<FromAdapter>,
    page: mpsc::UnboundedReceiver<FilesMessage>,
    _hub: mpsc::Receiver<Cmd>,
    _root: tempfile::TempDir,
}

async fn rig(kind: Kind) -> Rig {
    rig_on(kind, SharedDisk::default(), false).await
}

async fn rig_on(kind: Kind, disk: SharedDisk, adopted: bool) -> Rig {
    rig_with(kind, disk, adopted, |_, _| {}).await
}

async fn rig_with(
    kind: Kind,
    disk: SharedDisk,
    adopted: bool,
    change: impl FnOnce(&AppState, &mut Setup),
) -> Rig {
    let (state, root, _) = login_state().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let target = match kind {
        Kind::Terminal => "dev-ssh",
        _ => "ops-vnc",
    };
    let hub = Hub::register_live(&state.sessions, S, &alice_id, target, 1_000, Vec::new());
    let whose = Whose {
        actor: alice_id.clone(),
        session: S.into(),
        user: None,
        target: target.into(),
        kind,
    };
    let mut setup = state.files_setup();
    change(&state, &mut setup);
    let (files, played) = SessionFiles::played(setup, whose, adopted);
    state.sessions.lock().unwrap().get_mut(S).unwrap().files = Some(files.clone());
    let Played {
        adapter,
        says,
        page,
    } = played;
    let sent = serve(disk.clone(), adapter, says.clone());
    Rig {
        app: crate::http::router(state.clone()),
        state,
        alice,
        alice_id,
        files,
        disk,
        sent,
        says,
        page,
        _hub: hub,
        _root: root,
    }
}

struct Got {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

impl Got {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_default()
    }
}

impl Rig {
    async fn start(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, String)],
        body: axum::body::Body,
    ) -> axum::response::Response {
        use tower::ServiceExt;
        let uri = match path.strip_prefix("/api/") {
            Some(_) => path.to_owned(),
            None => format!("/api/v1/live-sessions/{S}/{path}"),
        };
        let mut request = axum::http::Request::builder().method(method).uri(uri);
        let cookie = std::slice::from_ref(&self.alice);
        for (k, v) in with(&h(&[("host", LOGIN_HOST), SO]), cookie) {
            request = request.header(k, v);
        }
        for (k, v) in headers {
            request = request.header(*k, v);
        }
        let request = request.body(body).unwrap();
        self.app.clone().oneshot(request).await.unwrap()
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Got {
        use http_body_util::BodyExt;
        let mut headers = headers.to_vec();
        if method == "POST" {
            headers.push(("content-length", body.len().to_string()));
        }
        if method == "POST" {
            headers.push(("content-type", "application/json".into()));
        }
        let response = self.start(method, path, &headers, body.into()).await;
        let (status, headers) = (response.status(), response.headers().clone());
        let body = response.into_body().collect().await.unwrap().to_bytes().to_vec();
        Got {
            status,
            headers,
            body,
        }
    }

    async fn get(&self, path: &str) -> Value {
        let got = self.send("GET", path, &[], Vec::new()).await;
        assert_eq!(got.status, StatusCode::OK, "{path}: {}", got.json());
        got.json()
    }

    async fn create(&self, body: Value) -> Got {
        let body = body.to_string().into_bytes();
        self.send("POST", "transfers", &[], body).await
    }

    async fn created(&self, body: Value) -> Value {
        let got = self.create(body).await;
        assert_eq!(got.status, StatusCode::CREATED, "{}", got.json());
        got.json()
    }

    async fn put(&self, t: &Value, file: usize, offset: u64, data: &[u8]) -> Got {
        let id = t["id"].as_str().unwrap();
        let path = format!("transfers/{id}/files/{file}?offset={offset}");
        self.send("POST", &path, &[], data.to_vec()).await
    }

    async fn transfer(&self, t: &Value) -> Value {
        self.get(&format!("transfers/{}", t["id"].as_str().unwrap()))
            .await
    }

    /// The `file.transferred` details, oldest first.
    async fn audited(&self) -> Vec<Value> {
        self.state.audit.written().await;
        let entries = self.state.db.run(|s| s.audit_entries(0)).await.unwrap();
        (entries.into_iter())
            .filter(|e| e.action == "file.transferred")
            .inspect(|e| assert_eq!((&e.actor, &e.subject[..]), (&self.alice_id, S)))
            .map(|e| e.detail)
            .collect()
    }

    /// What the adapter is sent next, but steps and recording marks.
    async fn told(&mut self) -> ToAdapter {
        loop {
            let next = tokio::time::timeout(Duration::from_secs(60), self.sent.recv());
            match next.await.expect("the adapter is told").unwrap() {
                ToAdapter::FileMark { .. } => {}
                other => return other,
            }
        }
    }

    /// The next message for the page that `which` takes.
    async fn paged<T>(&mut self, which: impl Fn(&FilesMessage) -> Option<T>) -> T {
        loop {
            let next = tokio::time::timeout(Duration::from_secs(10), self.page.recv());
            if let Some(found) = which(&next.await.expect("the page is told").unwrap()) {
                return found;
            }
        }
    }
}

fn noise(len: usize, seed: u32) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

fn sha(data: &[u8]) -> String {
    salsa_ipc::hex(&Sha256::digest(data))
}

#[tokio::test]
async fn files_an_upload_goes_in_parts_and_a_broken_one_loses_nothing() {
    let rig = rig(Kind::Terminal).await;
    let part = 8 * 1024 * 1024;
    let data = noise(part + 2 * FILE_PIECE + 1, 7);
    let t = rig
        .created(json!({"direction": "upload", "way": "folder", "path": "/srv/in",
            "files": [{"name": "a.bin", "size": data.len()}, {"name": "deep/er/b", "size": 0}]}))
        .await;
    assert_eq!(t["part_bytes"], part);
    assert_eq!((&t["state"], &t["path"], &t["name"]), (&json!("waiting"), &json!("/srv/in"), &json!("a.bin")));
    assert_eq!((&t["size"], &t["count"]), (&json!(data.len()), &json!(2)));
    assert_eq!(t["files"][0]["until"], data.len());

    // The second part comes first, and waits its turn.
    let (first, second) = tokio::join!(rig.put(&t, 0, 0, &data[..part]), async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        rig.put(&t, 0, part as u64, &data[part..part + FILE_PIECE + 1]).await
    });
    assert_eq!(first.status, StatusCode::OK, "{}", first.json());
    assert_eq!(second.status, StatusCode::OK, "{}", second.json());
    let at = (part + FILE_PIECE + 1) as u64;
    assert_eq!(second.json(), json!({"offset": at, "until": data.len(), "state": "going"}));

    // A part cut short: what came is kept.
    let id = t["id"].as_str().unwrap();
    let uri = format!("transfers/{id}/files/0?offset={at}");
    let broken = futures_util::stream::iter([
        Ok(axum::body::Bytes::copy_from_slice(&data[at as usize..at as usize + 100])),
        Err(std::io::Error::other("the connection broke")),
    ]);
    let length = [("content-length", (data.len() as u64 - at).to_string())];
    let got = rig.start("POST", &uri, &length, axum::body::Body::from_stream(broken)).await;
    assert_eq!(got.status(), StatusCode::BAD_REQUEST);
    let now = rig.transfer(&t).await;
    assert_eq!(now["files"][0]["offset"], at + 100);
    assert_eq!((&now["state"], &now["bytes"]), (&json!("going"), &json!(at + 100)));

    // A part that was taken already, one too far ahead and one past the end are refused.
    let taken = rig.put(&t, 0, 0, &data[..10]).await;
    assert_eq!(taken.status, StatusCode::CONFLICT);
    assert_eq!(rig.put(&t, 0, data.len() as u64, &[1]).await.status, StatusCode::BAD_REQUEST);
    let over = rig.put(&t, 0, 0, &vec![0; part + 1]).await;
    assert_eq!(over.status, StatusCode::PAYLOAD_TOO_LARGE);

    // It goes on from there to its end.
    let last = rig.put(&t, 0, at + 100, &data[at as usize + 100..]).await;
    assert_eq!(last.json()["state"], "done", "{}", last.json());
    let empty = rig.put(&t, 1, 0, &[]).await;
    assert_eq!(empty.json(), json!({"offset": 0, "until": 0, "state": "done"}));
    let end = rig.transfer(&t).await;
    assert_eq!((&end["state"], &end["bytes"]), (&json!("done"), &json!(data.len())));
    assert_eq!(end["files"][0]["sha256"], sha(&data));
    assert_eq!(end["files"][1]["path"], "/srv/in/deep/er/b");
    {
        let disk = rig.disk.lock().unwrap();
        assert!(disk.files["/srv/in/a.bin"] == data);
        assert_eq!(disk.files["/srv/in/deep/er/b"], b"");
        assert_eq!(disk.folders, ["/srv/in/deep/er"]);
        assert!((2..=FILE_WINDOW).contains(&disk.most_waiting), "{}", disk.most_waiting);
    }
    let row = |path: &str, data: &[u8]| json!({"direction": "upload", "way": "folder", "path": path,
        "bytes": data.len(), "outcome": "done", "reason": null, "sha256": sha(data)});
    assert_eq!(rig.audited().await, [row("/srv/in/a.bin", &data), row("/srv/in/deep/er/b", b"")]);
}

#[tokio::test]
async fn files_an_uploads_taken_name_and_a_locked_folder_are_said_at_once() {
    let rig = rig(Kind::Terminal).await;
    rig.disk.lock().unwrap().files.insert("/home/u/a".into(), b"old".to_vec());
    let up = |name: &str, more: Value| {
        let mut body = json!({"direction": "upload", "way": "folder",
            "files": [{"name": name, "size": 1}]});
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        body
    };
    let got = rig.create(up("a", json!({}))).await;
    assert_eq!((got.status, &got.json()["code"]), (StatusCode::PRECONDITION_FAILED, &json!("exists")));
    let got = rig.create(up("x", json!({"path": "/locked"}))).await;
    assert_eq!((got.status, &got.json()["code"]), (StatusCode::FORBIDDEN, &json!("permission_denied")));
    assert_eq!(rig.get("transfers").await["items"], json!([]));

    let both = rig.created(up("a", json!({"if_exists": "keep_both"}))).await;
    rig.put(&both, 0, 0, b"n").await;
    let over = rig.created(up("a", json!({"if_exists": "replace"}))).await;
    rig.put(&over, 0, 0, b"m").await;
    {
        let disk = rig.disk.lock().unwrap();
        assert_eq!((&disk.files["/home/u/a (1)"][..], &disk.files["/home/u/a"][..]), (&b"n"[..], &b"m"[..]));
    }
    // Of several, the one whose name is taken fails alone.
    let several = json!({"direction": "upload", "way": "folder",
        "files": [{"name": "a", "size": 1}, {"name": "b", "size": 1}]});
    let t = rig.created(several).await;
    assert_eq!(t["files"][0]["error"]["code"], "exists");
    assert_eq!(rig.put(&t, 1, 0, b"b").await.json()["state"], "done");
    let end = rig.transfer(&t).await;
    assert_eq!((&end["state"], &end["error"]["code"]), (&json!("failed"), &json!("exists")));

    // Names that leave the folder, or that are there twice.
    for names in [&["../a"][..], &["/etc/x"], &["a//b"], &["a/.."], &[""], &["a\nb"], &["c", "c"]] {
        let files: Vec<Value> = names.iter().map(|n| json!({"name": n, "size": 1})).collect();
        let got = rig.create(json!({"direction": "upload", "way": "folder", "files": files})).await;
        assert_eq!(got.status, StatusCode::BAD_REQUEST, "{names:?}");
    }
}

#[tokio::test]
async fn files_a_cancelled_upload_leaves_nothing_on_the_target() {
    let rig = rig(Kind::Terminal).await;
    let t = rig
        .created(json!({"direction": "upload", "way": "folder",
            "files": [{"name": "a", "size": 10}, {"name": "b", "size": 1}]}))
        .await;
    rig.put(&t, 1, 0, b"b").await;
    rig.put(&t, 0, 0, b"12345").await;
    let path = format!("transfers/{}/cancel", t["id"].as_str().unwrap());
    let got = rig.send("POST", &path, &[], Vec::new()).await;
    assert_eq!(got.status, StatusCode::NO_CONTENT);
    {
        let disk = rig.disk.lock().unwrap();
        assert!(disk.puts.is_empty());
        assert_eq!(disk.files.keys().collect::<Vec<_>>(), ["/home/u/b"]);
    }
    assert_eq!(rig.transfer(&t).await["state"], "cancelled");
    assert_eq!(rig.put(&t, 0, 5, b"67890").await.status, StatusCode::CONFLICT);
    let outcomes: Vec<Value> = rig.audited().await.iter().map(|d| json!([d["path"], d["outcome"], d["bytes"]])).collect();
    assert_eq!(outcomes, [json!(["/home/u/b", "done", 1]), json!(["/home/u/a", "cancelled", 5])]);
    // Once more, it is forgotten.
    rig.send("POST", &path, &[], Vec::new()).await;
    assert_eq!(rig.get("transfers").await["items"], json!([]));
}

#[tokio::test(start_paused = true)]
async fn files_a_transfer_that_stands_still_is_paused_goes_on_and_is_cleaned_up() {
    let rig = rig(Kind::Terminal).await;
    let t = rig
        .created(json!({"direction": "upload", "way": "folder", "files": [{"name": "a", "size": 10}]}))
        .await;
    rig.put(&t, 0, 0, b"12345").await;
    assert!(rig.files.holds_session());
    tokio::time::sleep(Duration::from_secs(70)).await;
    assert_eq!(rig.transfer(&t).await["state"], "paused");
    // Its place is free for others, and it goes on when its page does.
    drop(rig.files.hold_all());
    assert_eq!(rig.put(&t, 0, 5, b"678").await.status, StatusCode::OK);
    assert_eq!(rig.transfer(&t).await["state"], "going");
    tokio::time::sleep(Duration::from_secs(700)).await;
    assert!(!rig.files.holds_session(), "a page that left doesn't hold the session");
    assert_eq!(rig.transfer(&t).await["state"], "paused");
    tokio::time::sleep(Duration::from_secs(3600)).await;
    assert_eq!(rig.transfer(&t).await["state"], "cancelled");
    assert!(rig.disk.lock().unwrap().puts.is_empty(), "removed from the target");
    tokio::time::sleep(Duration::from_secs(3700)).await;
    assert_eq!(rig.get("transfers").await["items"], json!([]));
}

#[tokio::test]
async fn files_the_sessions_end_fails_what_is_going_and_removes_it() {
    let mut rig = rig(Kind::Terminal).await;
    let t = rig
        .created(json!({"direction": "upload", "way": "folder", "files": [{"name": "a", "size": 10}]}))
        .await;
    rig.put(&t, 0, 0, b"12345").await;
    // The hub, which reads what the page is told, is gone.
    rig.page.close();
    for _ in 0..1000 {
        if rig.disk.lock().unwrap().puts.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(rig.disk.lock().unwrap().puts.is_empty());
    let audited = rig.audited().await;
    assert_eq!((&audited[0]["outcome"], &audited[0]["reason"]), (&json!("failed"), &json!("ended")));
}

#[tokio::test]
async fn files_an_upload_goes_on_past_its_edge() {
    let disk = SharedDisk::default();
    // An earlier edge's upload: half of it is there.
    let data = noise(2000, 3);
    let when = 1_700_000_000;
    for (number, name) in [(41, "/srv/a"), (42, "/srv/b"), (43, "/srv/c"), (44, "/srv/d")] {
        let mut disk = disk.lock().unwrap();
        disk.puts.insert(number, (name.into(), 2000, data[..900].to_vec()));
        disk.asked.insert(number, (Some(when), IfExists::Fail));
    }
    let rig = rig_on(Kind::Terminal, disk, true).await;
    assert_eq!(rig.get("transfers").await["items"], json!([]));
    let body = json!({"direction": "upload", "way": "folder", "path": "/srv",
        "files": [{"name": "a", "size": 2000, "modified_at": "2023-11-14T22:13:20Z"}]});
    let t = rig.created(body).await;
    assert_eq!(t["files"][0]["offset"], 900);
    // Another version of the same size, one that may be, and another wish for a taken name: anew.
    for (name, modified, if_exists) in [
        ("b", Some("2023-11-14T22:13:21Z"), "fail"),
        ("c", None, "fail"),
        ("d", Some("2023-11-14T22:13:20Z"), "replace"),
    ] {
        let mut file = json!({"name": name, "size": 2000});
        if let Some(modified) = modified {
            file["modified_at"] = modified.into();
        }
        let t = rig
            .created(json!({"direction": "upload", "way": "folder", "path": "/srv", "if_exists": if_exists,
                "files": [file]}))
            .await;
        assert_eq!(t["files"][0]["offset"], 0, "{name}");
    }
    let end = rig.put(&t, 0, 900, &data[900..]).await;
    assert_eq!(end.json()["state"], "done");
    assert!(rig.disk.lock().unwrap().files["/srv/a"] == data);
}

#[tokio::test]
async fn files_a_download_answers_ranges_and_resumes() {
    let rig = rig(Kind::Terminal).await;
    let data = noise(5 * FILE_PIECE + 17, 5);
    rig.disk.lock().unwrap().files.insert("/home/u/big file".into(), data.clone());
    let t = rig
        .created(json!({"direction": "download", "way": "folder", "paths": ["big file"]}))
        .await;
    assert_eq!((&t["name"], &t["size"]), (&json!("big file"), &json!(data.len())));
    let url = t["url"].as_str().unwrap().to_owned();
    assert!(!url.contains("key"), "a signed-in page's needs none");

    // A reader that goes part-way: the target's read is stopped, the transfer isn't.
    {
        use http_body_util::BodyExt;
        let response = rig.start("GET", &url, &[], axum::body::Body::empty()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let mut body = response.into_body();
        let piece = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert!(piece[..] == data[..FILE_PIECE]);
    }
    assert_eq!(rig.transfer(&t).await["state"], "going");

    let range = |r: &str| vec![("range", r.to_owned())];
    let some = rig.send("GET", &url, &range("bytes=10-19"), Vec::new()).await;
    assert_eq!(some.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(some.body, data[10..20]);
    assert_eq!(some.headers["content-range"], format!("bytes 10-19/{}", data.len()));
    assert_eq!(some.headers["content-length"], "10");
    let past = rig.send("GET", &url, &range("bytes=99999999-"), Vec::new()).await;
    assert_eq!(past.status, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(past.headers["content-range"], format!("bytes */{}", data.len()));
    // The end alone isn't the whole.
    let end = rig.send("GET", &url, &range("bytes=-5"), Vec::new()).await;
    assert_eq!(end.body, data[data.len() - 5..]);
    assert_eq!(rig.transfer(&t).await["state"], "going");

    // The rest, if the file is as it was; the whole if it isn't.
    let etag = some.headers["etag"].to_str().unwrap().to_owned();
    let mut rest = range(&format!("bytes={FILE_PIECE}-"));
    rest.push(("if-range", etag));
    let got = rig.send("GET", &url, &rest, Vec::new()).await;
    assert_eq!(got.status, StatusCode::PARTIAL_CONTENT);
    assert!(got.body == data[FILE_PIECE..]);
    assert_eq!(rig.transfer(&t).await["state"], "done");
    rest[1].1 = "\"old\"".into();
    let got = rig.send("GET", &url, &rest, Vec::new()).await;
    assert_eq!(got.status, StatusCode::OK);
    assert!(got.body == data);
    assert_eq!(got.headers["content-disposition"], "attachment; filename=\"big_file\"; filename*=UTF-8''big%20file");
    let disk = rig.disk.lock().unwrap();
    assert!(disk.most_waiting <= FILE_WINDOW + 1, "{}", disk.most_waiting);
}

/// The archive's files by name, as another program reads them.
fn unzip(zip: &[u8]) -> BTreeMap<String, String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.zip");
    std::fs::write(&path, zip).unwrap();
    let out = std::process::Command::new("python3")
        .args(["-I", "-c"])
        .arg(
            "import sys, zipfile, hashlib, json\n\
             z = zipfile.ZipFile(sys.argv[1])\n\
             print(json.dumps({n: hashlib.sha256(z.read(n)).hexdigest() for n in z.namelist()}))\n",
        )
        .arg(&path)
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)))
}

#[tokio::test]
async fn files_a_folder_downloads_as_an_archive_that_says_what_it_lacks() {
    let rig = rig(Kind::Terminal).await;
    let big = noise(3 * FILE_PIECE, 9);
    {
        let mut disk = rig.disk.lock().unwrap();
        for (name, data) in [("a.bin", &big[..]), ("empty", b""), ("in/b", b"b"), ("in/secret", b"s")] {
            disk.files.insert(format!("/home/u/photos/{name}"), data.to_vec());
        }
    }
    let t = rig
        .created(json!({"direction": "download", "way": "folder", "paths": ["/home/u/photos"]}))
        .await;
    assert_eq!((&t["name"], &t["size"]), (&json!("photos.zip"), &json!(null)));
    let got = rig.send("GET", t["url"].as_str().unwrap(), &[], Vec::new()).await;
    assert_eq!(got.status, StatusCode::OK);
    assert_eq!(got.headers["content-type"], "application/zip");
    let want: BTreeMap<String, String> = [
        ("photos/a.bin", &big[..]),
        ("photos/empty", b""),
        ("photos/in/b", b"b"),
        ("Files left out.txt", b"photos/in/secret: permission denied\r\n"),
    ]
    .map(|(n, d)| (n.to_owned(), sha(d)))
    .into();
    assert_eq!(unzip(&got.body), want);
    let end = rig.transfer(&t).await;
    assert_eq!((&end["state"], &end["count"], &end["bytes"]), (&json!("done"), &json!(3), &json!(big.len() + 1)));
    let paths: Vec<Value> = rig.audited().await.iter().map(|d| d["path"].clone()).collect();
    assert_eq!(paths, ["photos/a.bin", "photos/empty", "photos/in/b"]);
}

/// Says that the clipboard and the drive take part.
fn ready(rig: &Rig) {
    for way in [FileWay::Clipboard, FileWay::Drive] {
        rig.says
            .send(FromAdapter::FilesReady {
                way,
                upload: true,
                download: true,
                why: None,
            })
            .unwrap();
    }
}

fn wanted(m: &FilesMessage) -> Option<(u64, u64, u64)> {
    match m {
        FilesMessage::Wanted {
            file,
            offset,
            until,
            ..
        } => Some((*file, *offset, *until)),
        _ => None,
    }
}

impl Rig {
    async fn way(&self, name: &str) -> Value {
        let files = self.get("files").await;
        let ways = files["ways"].as_array().unwrap();
        ways.iter().find(|w| w["way"] == name).cloned().unwrap_or_default()
    }

    /// Reads as the remote does: the answer's bytes.
    async fn read(&mut self, offer: u64, (id, offset, len): (u64, u64, u32)) -> Option<Vec<u8>> {
        self.says
            .send(FromAdapter::FileWanted {
                id,
                offer,
                file: 0,
                offset,
                len,
            })
            .unwrap();
        self.answered(id).await
    }

    async fn answered(&mut self, id: u64) -> Option<Vec<u8>> {
        match self.told().await {
            ToAdapter::FileBytes { id: got, answer } => {
                assert_eq!(got, id);
                answer.ok().map(|b| b.0)
            }
            other => panic!("not an answer: {other:?}"),
        }
    }
}

#[tokio::test]
async fn files_an_offer_is_sent_as_the_remote_reads_it_seeks_and_pastes_again() {
    let mut rig = rig(Kind::Rdp).await;
    assert_eq!(rig.way("clipboard").await["why_not"], "connecting");
    ready(&rig);
    rig.paged(|m| matches!(m, FilesMessage::Changed).then_some(())).await;
    assert_eq!(rig.way("folder").await["why_not"], "needs_setup");
    let size = 12 * 1024 * 1024 + 5;
    let data = noise(size, 11);
    let t = rig
        .created(json!({"direction": "upload", "way": "clipboard",
            "files": [{"name": "a.bin", "size": size}, {"name": "none", "size": 0}]}))
        .await;
    assert_eq!((&t["state"], &t["part_bytes"]), (&json!("waiting"), &json!(1 << 20)));
    let ToAdapter::FileOffer {
        offer,
        clipboard: true,
        files,
    } = rig.told().await
    else {
        panic!("not an offer")
    };
    assert_eq!(files.len(), 2);
    // Nothing is sent before it is read.
    assert_eq!(rig.put(&t, 0, 0, &data[..10]).await.status, StatusCode::CONFLICT);

    // The remote reads on; the page sends ahead of it, by what each answer says.
    let piece = FILE_PIECE as u32;
    let mut until = 0u64;
    let mut sent = 0u64;
    let mut at = 0u64;
    let mut id = 1;
    let mut ahead = 0u64;
    while at < size as u64 {
        let len = piece.min((size as u64 - at) as u32);
        rig.says.send(FromAdapter::FileWanted { id, offer, file: 0, offset: at, len }).unwrap();
        while sent < at + u64::from(len) {
            if until <= sent {
                let (file, offset, to) = rig.paged(wanted).await;
                assert_eq!((file, offset), (0, sent));
                until = to;
            }
            let end = until.min(sent + (1 << 20));
            let got = rig.put(&t, 0, sent, &data[sent as usize..end as usize]).await;
            assert_eq!(got.status, StatusCode::OK, "{}", got.json());
            (sent, until) = (got.json()["offset"].as_u64().unwrap(), got.json()["until"].as_u64().unwrap());
            ahead = ahead.max(sent - at);
        }
        let got = rig.answered(id).await.unwrap();
        assert!(got == data[at as usize..at as usize + len as usize]);
        at += u64::from(len);
        id += 1;
    }
    assert!(ahead <= 5 * 1024 * 1024 + u64::from(piece), "{ahead}");
    let end = rig.transfer(&t).await;
    assert_eq!((&end["state"], &end["bytes"]), (&json!("done"), &json!(size)));
    assert_eq!(end["files"][0]["sha256"], sha(&data));

    // Pasted again, from its middle: the page is told where to go on.
    while rig.page.try_recv().is_ok() {}
    let middle = 9 * 1024 * 1024 + 3;
    rig.says.send(FromAdapter::FileWanted { id, offer, file: 0, offset: middle, len: 10 }).unwrap();
    let (_, offset, until) = rig.paged(wanted).await;
    assert_eq!(offset, middle);
    assert!(until > middle + 10);
    assert_eq!(rig.transfer(&t).await["state"], "going");
    let got = rig.put(&t, 0, middle, &data[middle as usize..middle as usize + 100]).await;
    assert_eq!(got.status, StatusCode::OK);
    assert!(rig.answered(id).await.unwrap() == data[middle as usize..middle as usize + 10]);
    // And back: what was sent for the old place is refused.
    rig.says.send(FromAdapter::FileWanted { id: id + 1, offer, file: 0, offset: 0, len: 4 }).unwrap();
    assert_eq!(rig.paged(wanted).await.1, 0);
    assert_eq!(rig.put(&t, 0, middle + 100, b"x").await.status, StatusCode::CONFLICT);
    rig.put(&t, 0, 0, &data[..1000]).await;
    assert_eq!(rig.answered(id + 1).await.unwrap(), data[..4]);

    // A new offer takes the clipboard; the drive keeps its own.
    let path = format!("transfers/{}/cancel", t["id"].as_str().unwrap());
    rig.send("POST", &path, &[], Vec::new()).await;
    assert_eq!(rig.told().await, ToAdapter::FileOfferEnd { offer });
    assert_eq!(rig.read(offer, (99, 0, 4)).await, None, "withdrawn");
    let audited = rig.audited().await;
    assert_eq!(audited[0]["way"], "clipboard");
    assert_eq!(audited.len(), 2, "the whole read, and the one cancelled: {audited:?}");
}

impl Rig {
    /// Offers `files` (name and size) for the clipboard: the transfer, and its offer's number.
    async fn offered(&mut self, files: &[(&str, u64)]) -> (Value, u64) {
        let files: Vec<Value> = files.iter().map(|(n, s)| json!({"name": n, "size": s})).collect();
        let t = self.created(json!({"direction": "upload", "way": "clipboard", "files": files})).await;
        loop {
            if let ToAdapter::FileOffer { offer, .. } = self.told().await {
                return (t, offer);
            }
        }
    }

    /// The remote reads the whole of file `file`, of ten bytes.
    async fn pasted(&mut self, t: &Value, offer: u64, file: u32) {
        let id = 1000 + u64::from(file);
        self.says.send(FromAdapter::FileWanted { id, offer, file, offset: 0, len: 10 }).unwrap();
        while self.paged(wanted).await.0 != u64::from(file) {}
        assert_eq!(self.put(t, file as usize, 0, b"0123456789").await.status, StatusCode::OK);
        loop {
            match self.told().await {
                ToAdapter::FileBytes { id: got, answer } if got == id => {
                    return assert_eq!(answer.unwrap().0, b"0123456789");
                }
                // (An offer before this one's.)
                ToAdapter::FileOfferEnd { offer: old } if old != offer => {}
                other => panic!("not an answer: {other:?}"),
            }
        }
    }

    async fn left(&self, offer: u64, files: &[u32], why: LeftWhy) {
        self.says.send(FromAdapter::OfferLeft { offer, files: files.to_vec(), why }).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A folder dropped on a desktop that pastes none: its files fail in words at once, the others go,
/// and the whole is over with them. What failed can be read from the drive still.
#[tokio::test(start_paused = true)]
async fn files_a_folder_the_desktop_cant_paste_is_said_and_ends() {
    let mut rig = rig(Kind::Rdp).await;
    ready(&rig);
    for _ in 0..2 {
        rig.paged(|m| matches!(m, FilesMessage::Changed).then_some(())).await;
    }
    let (t, offer) = rig.offered(&[("a", 10), ("in/b", 10)]).await;
    rig.left(offer, &[1], LeftWhy::Folders).await;
    let (name, text) = rig
        .paged(|m| match m {
            FilesMessage::Notice { name, text } => Some((name.clone(), text.clone())),
            _ => None,
        })
        .await;
    assert_eq!(name.as_deref(), Some("in/b"));
    assert_eq!(text, "this desktop can't paste folders. Open it in the Salsa drive there, or send a ZIP file of it");
    // A slow person pastes the other an hour later.
    assert_eq!(rig.transfer(&t).await["state"], "waiting");
    tokio::time::sleep(Duration::from_secs(4000)).await;
    assert_eq!(rig.transfer(&t).await["state"], "waiting");
    rig.pasted(&t, offer, 0).await;
    let end = rig.transfer(&t).await;
    assert_eq!((&end["state"], &end["files"][0]["state"]), (&json!("failed"), &json!("done")));
    assert_eq!(end["files"][1]["error"]["code"], "unsupported");
    assert!(!rig.files.holds_session());
    // From the drive, whenever that is, and then it is whole.
    tokio::time::sleep(Duration::from_secs(8000)).await;
    rig.pasted(&t, offer, 1).await;
    assert_eq!(rig.transfer(&t).await["state"], "done");

    // Nothing but a folder fails at once, an empty one too.
    let (t, offer) = rig.offered(&[("in/b", 10), ("in/none", 0)]).await;
    rig.left(offer, &[0, 1], LeftWhy::Folders).await;
    assert_eq!(rig.transfer(&t).await["state"], "failed");
}

/// What the clipboard lost before it was pasted ends then, in words; a file half read does once
/// nothing reads it; and a newer offer ends one that waits with no failure.
#[tokio::test(start_paused = true)]
async fn files_an_offer_the_clipboard_lost_ends() {
    let mut rig = rig(Kind::Rdp).await;
    rig.says
        .send(FromAdapter::FilesReady { way: FileWay::Clipboard, upload: true, download: true, why: None })
        .unwrap();
    rig.paged(|m| matches!(m, FilesMessage::Changed).then_some(())).await;
    let (t, offer) = rig.offered(&[("a", 10), ("b", 10)]).await;
    rig.pasted(&t, offer, 0).await;
    assert_eq!(rig.transfer(&t).await["state"], "going");
    assert!(!rig.files.holds_session(), "no file of it is half read");
    rig.left(offer, &[], LeftWhy::Replaced).await;
    let end = rig.transfer(&t).await;
    assert_eq!((&end["state"], &end["files"][0]["state"]), (&json!("failed"), &json!("done")));
    assert_eq!(
        end["files"][1]["error"]["detail"],
        "something else was put on that computer's clipboard. Send it again"
    );

    let (t, offer) = rig.offered(&[("a", 10)]).await;
    assert!(matches!(rig.told().await, ToAdapter::FileOfferEnd { .. }), "the one before");
    rig.says.send(FromAdapter::FileWanted { id: 1, offer, file: 0, offset: 0, len: 4 }).unwrap();
    rig.paged(wanted).await;
    rig.put(&t, 0, 0, b"0123456789").await;
    assert_eq!(rig.answered(1).await.unwrap(), b"0123");
    rig.left(offer, &[], LeftWhy::Replaced).await;
    assert_eq!(rig.transfer(&t).await["state"], "going");
    assert!(rig.files.holds_session());
    tokio::time::sleep(Duration::from_secs(70)).await;
    assert_eq!(rig.transfer(&t).await["state"], "failed");

    // One that was pasted whole stays so.
    let (t, offer) = rig.offered(&[("a", 10)]).await;
    rig.pasted(&t, offer, 0).await;
    rig.left(offer, &[], LeftWhy::Replaced).await;
    assert_eq!(rig.transfer(&t).await["state"], "done");

    let (old, offer) = rig.offered(&[("a", 10)]).await;
    let (new, _) = rig.offered(&[("b", 10)]).await;
    rig.left(offer, &[], LeftWhy::Replaced).await;
    assert_eq!(rig.transfer(&old).await["state"], "cancelled");
    assert_eq!(rig.transfer(&new).await["state"], "waiting");
}

#[tokio::test(start_paused = true)]
async fn files_reads_of_an_offer_fail_once_its_page_is_gone() {
    let mut rig = rig(Kind::Rdp).await;
    ready(&rig);
    rig.paged(|m| matches!(m, FilesMessage::Changed).then_some(())).await;
    rig.created(json!({"direction": "upload", "way": "drive", "files": [{"name": "a", "size": 10}]}))
        .await;
    let ToAdapter::FileOffer { offer, clipboard: false, .. } = rig.told().await else {
        panic!("not an offer")
    };
    rig.files.page(false);
    assert_eq!(rig.read(offer, (1, 0, 4)).await, None, "the read that waited");
    assert_eq!(rig.read(offer, (2, 0, 4)).await, None, "at once now");
    rig.files.page(true);
    rig.says.send(FromAdapter::FileWanted { id: 3, offer, file: 0, offset: 0, len: 4 }).unwrap();
    rig.paged(|m| wanted(m).filter(|w| w.1 == 0)).await;
}

#[tokio::test]
async fn files_copied_on_the_target_download_as_a_file_or_an_archive() {
    let mut rig = rig(Kind::Rdp).await;
    ready(&rig);
    let file = |path: &str, folder, size| CopiedFile {
        path: path.into(),
        folder,
        size,
        modified_at: None,
    };
    {
        let mut disk = rig.disk.lock().unwrap();
        disk.files.insert("/copied/7/0".into(), b"one".to_vec());
        disk.files.insert("/copied/8/1".into(), b"two".to_vec());
    }
    let copied = |offer, files| FromAdapter::FilesCopied {
        offer,
        way: FileWay::Clipboard,
        files,
        left_out: 0,
    };
    rig.says.send(copied(7, vec![file("..\u{7}/re:port.txt", false, Some(3))])).unwrap();
    let said = rig.paged(|m| match m {
        FilesMessage::Copied { offer, way, count, bytes, .. } => Some((offer.clone(), way.clone(), *count, *bytes)),
        _ => None,
    });
    assert_eq!(said.await, ("clipboard-7".into(), "clipboard".into(), 1, Some(3)));
    let t = rig
        .created(json!({"direction": "download", "way": "clipboard", "offer": "clipboard-7"}))
        .await;
    assert_eq!(t["name"], "re_port.txt");
    let got = rig.send("GET", t["url"].as_str().unwrap(), &[], Vec::new()).await;
    assert_eq!(got.body, b"one");

    rig.says.send(FromAdapter::FilesGone { offer: 7 }).unwrap();
    rig.paged(|m| matches!(m, FilesMessage::Gone { offer } if offer == "clipboard-7").then_some(())).await;
    let got = rig.create(json!({"direction": "download", "way": "clipboard", "offer": "clipboard-7"})).await;
    assert_eq!(got.status, StatusCode::NOT_FOUND);

    rig.says.send(copied(8, vec![file("docs", true, None), file("docs/b", false, Some(3))])).unwrap();
    let count = rig.paged(|m| match m {
        FilesMessage::Copied { count, .. } => Some(*count),
        _ => None,
    });
    assert_eq!(count.await, 1, "a folder is no file");
    let t = rig
        .created(json!({"direction": "download", "way": "clipboard", "offer": "clipboard-8"}))
        .await;
    assert_eq!((&t["name"], &t["size"]), (&json!("docs.zip"), &json!(3)));
    let got = rig.send("GET", t["url"].as_str().unwrap(), &[], Vec::new()).await;
    let want: BTreeMap<String, String> = [("docs/", &b""[..]), ("docs/b", b"two")]
        .map(|(n, d)| (n.to_owned(), sha(d)))
        .into();
    assert_eq!(unzip(&got.body), want);
}

/// Sizes no page holds are sizes nobody knows, and sums of them overflow nothing.
#[tokio::test]
async fn files_of_impossible_sizes_and_times_are_taken_as_unknown() {
    let mut rig = rig(Kind::Rdp).await;
    ready(&rig);
    let file = |path: &str, size| CopiedFile {
        path: path.into(),
        folder: false,
        size: Some(size),
        modified_at: Some(i64::MAX),
    };
    let files = vec![file("a", u64::MAX), file("b", 1 << 63), file("c", 1 << 53), file("d", 4)];
    let copied = FromAdapter::FilesCopied { offer: 3, way: FileWay::Clipboard, files, left_out: 0 };
    rig.says.send(copied).unwrap();
    rig.paged(|m| matches!(m, FilesMessage::Copied { bytes: None, .. }).then_some(())).await;
    let t = rig
        .created(json!({"direction": "download", "way": "clipboard", "offer": "clipboard-3"}))
        .await;
    assert_eq!(t["size"], Value::Null);
    let got = rig.send("GET", "files", &[], Vec::new()).await;
    let got: Value = serde_json::from_slice(&got.body).unwrap();
    let listed = &got["copied"][0]["files"];
    assert_eq!((&listed[0]["size"], &listed[2]["size"], &listed[3]["size"]), (&Value::Null, &Value::Null, &json!(4)));
    assert_eq!(listed[0]["modified_at"], Value::Null);

    // Nor does a person's own.
    for size in [u64::MAX, 1 << 53] {
        let files = json!([{"name": "a", "size": size}]);
        let refused = rig.create(json!({"direction": "upload", "way": "clipboard", "files": files})).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn files_folders_are_listed_and_made() {
    let rig = rig(Kind::Terminal).await;
    assert_eq!(
        rig.get("files").await,
        json!({"ways": [{"way": "folder", "upload": true, "download": true, "ready": true,
            "why_not": null}], "copied": [], "link": null, "part_bytes": 8 << 20, "max_bytes": null})
    );
    assert_eq!(
        rig.get("folder").await,
        json!({"path": "/home/u", "parent": "/home", "next": null, "cut": false, "entries": [
            {"name": "notes.txt", "kind": "file", "size": 3, "modified_at": "1970-01-01T00:00:00Z",
             "usable": true}]})
    );
    let made = rig.send("POST", "folder", &[], br#"{"path": "/srv/new"}"#.to_vec()).await;
    assert_eq!((made.status, made.json()), (StatusCode::OK, json!({"path": "/srv/new"})));
    assert_eq!(rig.files.whose.kind, Kind::Terminal);
}

/// A way needs no more than something that plays an adapter: [`SessionFiles::attach`].
#[tokio::test]
async fn files_a_way_of_its_own_is_attached_and_goes() {
    use crate::session::FileEnds;
    let mut rig = rig(Kind::Terminal).await;
    assert_eq!(rig.way("link").await, Value::Null);
    let (to, mut asked) = mpsc::channel(8);
    let (says, from) = mpsc::unbounded_channel();
    rig.files.attach(FileWay::Link, FileEnds { to, from });
    let way = |upload| FromAdapter::FilesReady {
        way: FileWay::Link,
        upload,
        download: true,
        why: None,
    };
    says.send(way(true)).unwrap();
    rig.paged(|m| matches!(m, FilesMessage::Changed).then_some(())).await;
    assert_eq!(rig.way("link").await["ready"], true);

    // An upload: its offer, a read, and the page's bytes.
    let t = rig
        .created(json!({"direction": "upload", "way": "link", "files": [{"name": "a", "size": 3}]}))
        .await;
    let Some(ToAdapter::FileOffer { offer, .. }) = asked.recv().await else {
        panic!("not an offer")
    };
    says.send(FromAdapter::FileWanted { id: 5, offer, file: 0, offset: 0, len: 3 }).unwrap();
    rig.paged(wanted).await;
    assert_eq!(rig.put(&t, 0, 0, b"abc").await.json()["state"], "done");
    let Some(ToAdapter::FileBytes { id: 5, answer: Ok(bytes) }) = asked.recv().await else {
        panic!("not the bytes")
    };
    assert_eq!(bytes.0, b"abc");

    // A file the remote sends, whose size it doesn't say.
    let file = CopiedFile { path: "back.txt".into(), folder: false, size: None, modified_at: None };
    says.send(FromAdapter::FilesCopied { offer: 1, way: FileWay::Link, files: vec![file], left_out: 0 })
        .unwrap();
    rig.paged(|m| matches!(m, FilesMessage::Copied { .. }).then_some(())).await;
    let t = rig.created(json!({"direction": "download", "way": "link", "offer": "link-1"})).await;
    let steps = tokio::spawn({
        let says = says.clone();
        async move {
            let mut pieces = vec![b"lo".to_vec(), b"hel".to_vec()];
            while let Some(ToAdapter::File { id, step, .. }) = asked.recv().await {
                let answer = match step {
                    FileStep::Get { .. } => FileAnswer::Opened {
                        path: "back.txt".into(),
                        size: None,
                        modified_at: None,
                        replaces: false,
                    },
                    FileStep::Read => FileAnswer::Data(pieces.pop().unwrap_or_default()),
                    FileStep::Finish => FileAnswer::Done { path: String::new(), size: 5, sha256: None },
                    _ => FileAnswer::Cancelled,
                };
                let _ = says.send(FromAdapter::File { id, answer: Ok(answer) });
            }
        }
    });
    let got = rig.send("GET", t["url"].as_str().unwrap(), &[], Vec::new()).await;
    assert_eq!((got.status, &got.body[..]), (StatusCode::OK, &b"hello"[..]));
    assert!(!got.headers.contains_key("content-length"));
    assert_eq!(rig.transfer(&t).await["state"], "done");
    // It drops its ends: the way is gone.
    drop(says);
    steps.abort();
    for _ in 0..1000 {
        if rig.way("link").await == Value::Null {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the way stayed");
}

/// The target's side hears that a copy is read no more: at once when it is gone there or the
/// person declined it, and after its going downloads when there are some.
#[tokio::test(start_paused = true)]
async fn files_a_copys_side_hears_when_nothing_more_of_it_is_read() {
    let mut rig = rig(Kind::Rdp).await;
    ready(&rig);
    let copied = |offer| FromAdapter::FilesCopied {
        offer,
        way: FileWay::Drive,
        files: vec![CopiedFile {
            path: format!("{offer}.txt"),
            folder: false,
            size: Some(3),
            modified_at: None,
        }],
        left_out: 0,
    };
    for offer in [1, 2, 3] {
        rig.says.send(copied(offer)).unwrap();
        rig.paged(|m| matches!(m, FilesMessage::Copied { .. }).then_some(())).await;
    }
    rig.disk.lock().unwrap().files.insert("/copied/3/0".into(), b"abc".to_vec());

    // Declined: gone from the list, and its program there told.
    let got = rig.send("POST", "files/drive-1/dismiss", &[], Vec::new()).await;
    assert_eq!(got.status, StatusCode::NO_CONTENT);
    assert!(matches!(rig.told().await, ToAdapter::CopiedEnd { offer: 1 }));
    rig.paged(|m| matches!(m, FilesMessage::Gone { offer } if offer == "drive-1").then_some(())).await;
    let again = rig.send("POST", "files/drive-1/dismiss", &[], Vec::new()).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);

    // Gone there.
    rig.says.send(FromAdapter::FilesGone { offer: 2 }).unwrap();
    assert!(matches!(rig.told().await, ToAdapter::CopiedEnd { offer: 2 }));

    // Gone with a download of it begun: that one is read to its end first.
    let t = rig.created(json!({"direction": "download", "way": "drive", "offer": "drive-3"})).await;
    rig.says.send(FromAdapter::FilesGone { offer: 3 }).unwrap();
    rig.paged(|m| matches!(m, FilesMessage::Gone { offer } if offer == "drive-3").then_some(())).await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(rig.sent.try_recv().is_err(), "told before its download ended");
    let got = rig.send("GET", t["url"].as_str().unwrap(), &[], Vec::new()).await;
    assert_eq!(got.body, b"abc");
    assert!(matches!(rig.told().await, ToAdapter::CopiedEnd { offer: 3 }));
}

/// `[files] max_bytes` holds for each file, whichever way it goes.
#[tokio::test]
async fn files_over_the_servers_limit_dont_start() {
    let rig = rig_with(Kind::Terminal, SharedDisk::default(), false, |_, setup| {
        setup.limits.max_bytes = Some(10);
    })
    .await;
    assert_eq!(rig.get("files").await["max_bytes"], 10);
    let up = |size: u64| json!({"direction": "upload", "way": "folder", "files": [{"name": "a", "size": size}]});
    let over = rig.create(up(11)).await;
    assert_eq!(over.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", over.json());
    rig.created(up(10)).await;
    {
        let mut disk = rig.disk.lock().unwrap();
        disk.files.insert("/home/u/big".into(), vec![0; 11]);
        disk.files.insert("/home/u/fits".into(), vec![0; 10]);
    }
    let down = |path: &str| json!({"direction": "download", "way": "folder", "paths": [path]});
    assert_eq!(rig.create(down("big")).await.status, StatusCode::PAYLOAD_TOO_LARGE);
    rig.created(down("fits")).await;
}

/// The `[dlp]` webhook, over HTTPS with a test CA: it refuses what names `secret`, keeps what it
/// was sent, and never answers about `slow`.
async fn dlp(dir: &std::path::Path) -> (crate::config::Dlp, Arc<Mutex<Vec<Value>>>) {
    use hyper_util::rt::TokioIo;
    use hyper_util::service::TowerToHyperService;
    use rustls::pki_types::pem::PemObject as _;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let names = ["localhost".to_owned()];
    let addresses = ["127.0.0.1".parse().unwrap()];
    let info = salsa_devkit::cert::write_test_cert(&dir.join("dlp"), &names, &addresses).unwrap();
    let path = |k: &str| std::path::PathBuf::from(info[k].as_str().unwrap());
    let certs = CertificateDer::pem_file_iter(path("cert_file")).unwrap();
    let certs = certs.collect::<Result<Vec<_>, _>>().unwrap();
    let key = PrivateKeyDer::from_pem_file(path("key_file")).unwrap();
    let tls = tokio_rustls::TlsAcceptor::from(crate::tls::server_config(certs, key).unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = asked.clone();
    let hook = axum::routing::post(move |body: String| async move {
        kept.lock().unwrap().push(serde_json::from_str(&body).unwrap());
        if body.contains("slow") {
            std::future::pending::<()>().await;
        }
        format!("{{\"allow\": {}}}", !body.contains("secret"))
    });
    let app = Router::new().route("/dlp", hook);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let (tls, app) = (tls.clone(), app.clone());
            tokio::spawn(async move {
                let Ok(stream) = tls.accept(tcp).await else { return };
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
                    .await;
            });
        }
    });
    let config = crate::config::Dlp {
        url: url::Url::parse(&format!("https://127.0.0.1:{port}/dlp")).unwrap(),
        ca_file: Some(path("ca_file")),
        timeout_ms: 1000,
        send: crate::config::DlpSend::Content,
    };
    (config, asked)
}

/// With `[dlp]`, a desktop's transfers are asked about first, by name and size, both ways; a no or
/// no answer refuses them. A terminal's aren't.
#[tokio::test]
async fn files_a_desktops_transfers_ask_the_dlp_webhook_first() {
    let dir = tempfile::tempdir().unwrap();
    let (config, asked) = dlp(dir.path()).await;
    let with_hook = |state: &AppState, setup: &mut Setup| {
        let audit = crate::audit::Audit::start(state.db.clone(), state.events.clone());
        audit.set_clipboard(crate::clipboard::Checks {
            sealer: None,
            dlp: Some(crate::dlp::Webhook::open(&config, "test").unwrap()),
        });
        setup.audit = audit;
    };
    let mut desk = rig_with(Kind::Rdp, SharedDisk::default(), false, with_hook).await;
    ready(&desk);
    desk.paged(|m| matches!(m, FilesMessage::Changed).then_some(())).await;
    let up = |name: &str| json!({"direction": "upload", "way": "clipboard", "files": [{"name": name, "size": 3}]});
    desk.created(up("plan.txt")).await;
    let sent = asked.lock().unwrap().remove(0);
    assert_eq!(
        sent,
        json!({"version": 1, "kind": "files", "direction": "to_remote", "way": "clipboard",
            "session": S, "target": "ops-vnc", "person": desk.alice_id, "count": 1,
            "files": [{"name": "plan.txt", "bytes": 3}]})
    );
    for name in ["secret.txt", "slow.txt"] {
        let got = desk.create(up(name)).await;
        assert_eq!((got.status, &got.json()["code"]), (StatusCode::FORBIDDEN, &json!("forbidden")), "{name}");
    }
    let file = CopiedFile { path: "secret.doc".into(), folder: false, size: Some(5), modified_at: None };
    desk.says
        .send(FromAdapter::FilesCopied { offer: 1, way: FileWay::Clipboard, files: vec![file], left_out: 0 })
        .unwrap();
    desk.paged(|m| matches!(m, FilesMessage::Copied { .. }).then_some(())).await;
    let got = desk.create(json!({"direction": "download", "way": "clipboard", "offer": "clipboard-1"})).await;
    assert_eq!(got.status, StatusCode::FORBIDDEN);
    assert_eq!(asked.lock().unwrap().pop().unwrap()["direction"], "from_remote");

    asked.lock().unwrap().clear();
    let term = rig_with(Kind::Terminal, SharedDisk::default(), false, with_hook).await;
    term.created(json!({"direction": "upload", "way": "folder", "files": [{"name": "secret", "size": 3}]}))
        .await;
    assert!(asked.lock().unwrap().is_empty());
}

/// An embed desktop's page moves files with a file grant, and the browser opens the address of a
/// download it started with nothing but that address, whose key reads that download alone.
#[tokio::test]
async fn files_an_embed_desktops_download_has_an_address_of_its_own() {
    use crate::app_api::tests::{DEV_HOST, call, dev_state, dpop, ok};
    use tower::ServiceExt;
    const LISTED: &str = "http://localhost:8453";
    let (mut state, _dir, agent) = dev_state(&[]).await;
    let mut config = (*state.config).clone();
    config.targets.embed = Some(crate::config::Embed {
        origins: vec![LISTED.into()],
        principals: vec!["dev".into()],
    });
    state.config = Arc::new(config);
    let _hub = Hub::register_embed_session(&state.sessions, S, "dev", "u1", ("dev-ssh", true));
    let whose = Whose {
        actor: "dev".into(),
        session: S.into(),
        user: Some("u1".into()),
        target: "dev-ssh".into(),
        kind: Kind::Rdp,
    };
    let (files, played) = SessionFiles::played(state.files_setup(), whose, false);
    {
        let mut hubs = state.sessions.lock().unwrap();
        let hub = hubs.get_mut(S).unwrap();
        hub.files = Some(files);
        hub.opener = Some(Arc::new(salsa_control::Principal::Dev));
    }
    let Played { adapter, says, mut page } = played;
    let disk = SharedDisk::default();
    for offer in [1, 2] {
        disk.lock().unwrap().files.insert(format!("/copied/{offer}/0"), format!("copy {offer}").into());
    }
    let _sent = serve(disk, adapter, says.clone());
    says.send(FromAdapter::FilesReady { way: FileWay::Clipboard, upload: true, download: true, why: None })
        .unwrap();
    for offer in [1, 2] {
        let file = CopiedFile { path: "a.txt".into(), folder: false, size: Some(6), modified_at: None };
        says.send(FromAdapter::FilesCopied { offer, way: FileWay::Clipboard, files: vec![file], left_out: 0 })
            .unwrap();
        while !matches!(page.recv().await.unwrap(), FilesMessage::Copied { .. }) {}
    }
    let app = crate::http::router(state.clone());
    let asked = json!({"session": S, "user": "u1"}).to_string();
    let headers = dpop(&agent, "POST", DEV_HOST, "/api/v1/embed/files");
    let minted = call(&app, "POST", "/api/v1/embed/files", &headers, Some(asked)).await;
    let grant = ok(&minted)["grant"].as_str().unwrap().to_owned();

    let mut started = Vec::new();
    for offer in [1, 2] {
        let body = json!({"direction": "download", "way": "clipboard", "offer": format!("clipboard-{offer}")});
        let body = body.to_string();
        let request = axum::http::Request::post(format!("/api/v1/live-sessions/{S}/transfers"))
            .header("host", DEV_HOST)
            .header("origin", LISTED)
            .header("sec-fetch-site", "cross-site")
            .header("authorization", format!("Files {grant}"))
            .header("content-type", "application/json")
            .header("content-length", body.len())
            .body(axum::body::Body::from(body))
            .unwrap();
        let answer = app.clone().oneshot(request).await.unwrap();
        assert_eq!(answer.status(), StatusCode::CREATED);
        let bytes = axum::body::to_bytes(answer.into_body(), 1 << 20).await.unwrap();
        let t: Value = serde_json::from_slice(&bytes).unwrap();
        let url = t["url"].as_str().unwrap();
        let path = url.strip_prefix(&format!("https://{DEV_HOST}")).expect("an absolute address");
        let (path, key) = path.split_once("?key=").unwrap();
        started.push((path.to_owned(), key.to_owned()));
    }
    // As a browser's own download asks: no header of the page's.
    let open = |path: &str, query: String| {
        let request = axum::http::Request::get(format!("{path}{query}"))
            .header("host", DEV_HOST)
            .header("sec-fetch-site", "cross-site")
            .header("sec-fetch-mode", "navigate")
            .body(axum::body::Body::empty())
            .unwrap();
        let app = app.clone();
        async move {
            let answer = app.oneshot(request).await.unwrap();
            let status = answer.status();
            let bytes = axum::body::to_bytes(answer.into_body(), 1 << 20).await.unwrap();
            (status, bytes.to_vec())
        }
    };
    let (first, second) = (&started[0], &started[1]);
    let (status, body) = open(&first.0, format!("?key={}", second.1)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{}", String::from_utf8_lossy(&body));
    let (status, body) = open(&first.0, format!("?key={}", first.1)).await;
    assert_eq!((status, &body[..]), (StatusCode::OK, &b"copy 1"[..]));
    // Done: a browser that lost the last of it may ask again, and nobody later.
    assert_eq!(open(&first.0, format!("?key={}", first.1)).await.0, StatusCode::OK);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(61)).await;
    tokio::time::resume();
    assert_eq!(open(&first.0, format!("?key={}", first.1)).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(open(&second.0, format!("?key={}", second.1)).await.0, StatusCode::OK);
    let (status, _) = open(&first.0, String::new()).await;
    assert_ne!(status, StatusCode::OK);
}

/// Sets `target`'s file transfers to `mode`.
async fn files_mode(state: &AppState, target: &'static str, kind: &'static str, mode: &'static str) {
    let set = move |s: &mut salsa_control::store::Store| {
        let mut input = crate::app_api::tests::target_input(target, kind, &["ops"]);
        input.files = Some(mode.into());
        let entry = input.check().map_err(|e| anyhow::anyhow!(e))?;
        s.add_target(&entry, true, 2)?;
        Ok(())
    };
    state.db.run(set).await.unwrap();
}

/// An hour after an edge took a session over, what the earlier one left open is cleaned up, and
/// the session's files still answer.
#[tokio::test(start_paused = true)]
async fn files_go_on_after_what_an_earlier_edge_left_is_cleaned_up() {
    let disk = SharedDisk::default();
    {
        let mut disk = disk.lock().unwrap();
        disk.puts.insert(41, ("/srv/a".into(), 2000, vec![1; 900]));
        disk.asked.insert(41, (None, IfExists::Fail));
    }
    let rig = rig_on(Kind::Terminal, disk, true).await;
    tokio::time::sleep(Duration::from_secs(3610)).await;
    assert!(rig.disk.lock().unwrap().puts.is_empty());
    let listed = tokio::time::timeout(Duration::from_secs(5), rig.get("folder")).await;
    assert_eq!(listed.expect("the folders answer")["path"], "/home/u");
}

/// A reader that stops reading holds neither the session nor, for long, a place; a cancel frees it
/// at once.
#[tokio::test(start_paused = true)]
async fn files_a_reader_that_stops_reading_is_cut_off() {
    use futures_util::StreamExt;
    let rig = rig(Kind::Terminal).await;
    rig.disk.lock().unwrap().files.insert("/home/u/big".into(), vec![7; 8 * FILE_PIECE]);
    let down = json!({"direction": "download", "way": "folder", "paths": ["big"]});
    for cancel in [false, true] {
        let t = rig.created(down.clone()).await;
        let url = t["url"].as_str().unwrap();
        let answer = rig.start("GET", url, &[], axum::body::Body::empty()).await;
        let mut body = answer.into_body().into_data_stream();
        body.next().await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_secs(70)).await;
        assert_eq!(rig.transfer(&t).await["state"], "paused");
        assert_eq!(rig.files.places(), 3);
        if cancel {
            let path = format!("transfers/{}/cancel", t["id"].as_str().unwrap());
            assert_eq!(rig.send("POST", &path, &[], Vec::new()).await.status, StatusCode::NO_CONTENT);
            tokio::time::sleep(Duration::from_secs(1)).await;
        } else {
            tokio::time::sleep(Duration::from_secs(700)).await;
            assert!(!rig.files.holds_session());
        }
        assert_eq!(rig.files.places(), 4);
        // The reader sees that it isn't whole.
        let mut got = 1;
        while let Some(Ok(_)) = body.next().await {
            got += 1;
        }
        assert!(got < 8, "{got} pieces");
        if !cancel {
            let got = rig.send("GET", url, &[("range", "bytes=10-".into())], Vec::new()).await;
            assert_eq!((got.status, got.body.len()), (StatusCode::PARTIAL_CONTENT, 8 * FILE_PIECE - 10));
        }
    }
}

/// A cancel that comes while the target gives a file its name is too late: what is said is what
/// became of it.
#[tokio::test]
async fn files_a_cancel_too_late_says_that_the_file_is_there() {
    let rig = rig(Kind::Terminal).await;
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    rig.disk.lock().unwrap().finish = Some(gate.clone());
    let t = rig
        .created(json!({"direction": "upload", "way": "folder",
            "files": [{"name": "a", "size": 3}, {"name": "b", "size": 3}]}))
        .await;
    let cancel = format!("transfers/{}/cancel", t["id"].as_str().unwrap());
    let (part, cancelled, ()) = tokio::join!(
        rig.put(&t, 0, 0, b"abc"),
        async {
            while !rig.disk.lock().unwrap().steps.iter().any(|s| s.starts_with("Write")) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            rig.send("POST", &cancel, &[], Vec::new()).await
        },
        async {
            tokio::time::sleep(Duration::from_millis(400)).await;
            gate.add_permits(1);
        }
    );
    assert_eq!((part.status, cancelled.status), (StatusCode::OK, StatusCode::NO_CONTENT));
    let end = rig.transfer(&t).await;
    assert_eq!(end["state"], "cancelled");
    assert_eq!((&end["files"][0]["state"], &end["files"][1]["state"]), (&json!("done"), &json!("cancelled")));
    assert_eq!(rig.disk.lock().unwrap().files["/home/u/a"], b"abc");
    let audited = rig.audited().await;
    assert_eq!((audited.len(), &audited[0]["outcome"]), (1, &json!("done")), "{audited:?}");
}

/// A target that never says whether a file has its name: a cancel ends the transfer all the same.
#[tokio::test(start_paused = true)]
async fn files_a_finish_never_answered_ends_with_a_cancel() {
    let rig = rig(Kind::Terminal).await;
    rig.disk.lock().unwrap().finish = Some(Arc::new(tokio::sync::Semaphore::new(0)));
    let t = rig
        .created(json!({"direction": "upload", "way": "folder", "files": [{"name": "a", "size": 3}]}))
        .await;
    let cancel = format!("transfers/{}/cancel", t["id"].as_str().unwrap());
    let finish = tokio::time::timeout(Duration::from_secs(60), rig.put(&t, 0, 0, b"abc"));
    let (_, cancelled) = tokio::join!(finish, async {
        while !rig.disk.lock().unwrap().steps.iter().any(|s| s.starts_with("Write")) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        rig.send("POST", &cancel, &[], Vec::new()).await
    });
    assert_eq!(cancelled.status, StatusCode::NO_CONTENT);
    let end = rig.transfer(&t).await;
    assert_eq!((&end["state"], &end["error"]["code"]), (&json!("failed"), &json!("failed")));
    assert!(rig.disk.lock().unwrap().steps.iter().any(|s| s == "Cancel"));
    assert_eq!(rig.files.places(), 4);
}

/// A target whose files are off shows nobody its folders.
#[tokio::test]
async fn files_folders_are_closed_where_files_are_off() {
    let rig = rig(Kind::Terminal).await;
    for (mode, status) in [("upload", 200), ("download", 200), ("off", 403)] {
        files_mode(&rig.state, "dev-ssh", "ssh", mode).await;
        assert_eq!(rig.send("GET", "folder", &[], Vec::new()).await.status, status, "{mode}");
    }
}

/// An admin who turns files off stops what goes, a download too.
#[tokio::test(start_paused = true)]
async fn files_turned_off_stop_what_is_going() {
    use futures_util::StreamExt;
    let rig = rig(Kind::Terminal).await;
    rig.disk.lock().unwrap().files.insert("/home/u/big".into(), vec![7; 8 * FILE_PIECE]);
    let up = rig
        .created(json!({"direction": "upload", "way": "folder", "files": [{"name": "a", "size": 10}]}))
        .await;
    rig.put(&up, 0, 0, b"12345").await;
    let down = rig.created(json!({"direction": "download", "way": "folder", "paths": ["big"]})).await;
    let url = down["url"].as_str().unwrap();
    let answer = rig.start("GET", url, &[], axum::body::Body::empty()).await;
    let mut body = answer.into_body().into_data_stream();
    body.next().await.unwrap().unwrap();
    files_mode(&rig.state, "dev-ssh", "ssh", "upload").await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    let end = rig.transfer(&down).await;
    assert_eq!((&end["state"], &end["error"]["code"]), (&json!("failed"), &json!("policy_refused")));
    assert_eq!(rig.transfer(&up).await["state"], "going");
    files_mode(&rig.state, "dev-ssh", "ssh", "off").await;
    rig.disk.lock().unwrap().steps.clear();
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(rig.transfer(&up).await["error"]["code"], "policy_refused");
    assert!(rig.disk.lock().unwrap().puts.is_empty(), "removed from the target");
}

/// A desktop's files over an ssh target go as both targets' settings allow, before a transfer and
/// while it goes, and a login refused there is said.
#[tokio::test(start_paused = true)]
async fn files_over_an_ssh_target_go_as_both_settings_allow() {
    use crate::session::FileEnds;
    let rig = rig(Kind::Vnc).await;
    let desk = |mode: &'static str| {
        rig.state.db.run(move |s| {
            let mut input = crate::app_api::tests::target_input("ops-vnc", "vnc", &["ops"]);
            input.files = Some(mode.into());
            input.files_via = Some("dev-ssh".into());
            let entry = input.check().map_err(|e| anyhow::anyhow!(e))?;
            s.add_target(&entry, true, 2)?;
            Ok(())
        })
    };
    files_mode(&rig.state, "dev-ssh", "ssh", "both").await;
    desk("both").await.unwrap();
    let way = |ready: bool, up: bool, down: bool, why: Option<&str>| {
        json!({"way": "folder", "ready": ready, "upload": up, "download": down, "why_not": why})
    };
    assert_eq!(rig.way("folder").await, way(true, true, true, None));
    rig.files.logged_in(true);
    assert_eq!(rig.way("folder").await, way(false, true, true, Some("login_refused")));
    tokio::time::sleep(Duration::from_secs(31)).await;
    assert_eq!(rig.way("folder").await, way(true, true, true, None), "it may be tried again");

    rig.disk.lock().unwrap().files.insert("/home/u/a.txt".into(), Vec::new());
    let (to, asked) = mpsc::channel(8);
    let (says, from) = mpsc::unbounded_channel();
    let _asked = serve(rig.disk.clone(), asked, says);
    rig.files.attach(FileWay::Folder, FileEnds { to, from });
    let up = json!({"direction": "upload", "way": "folder", "files": [{"name": "a", "size": 10}]});
    let down = json!({"direction": "download", "way": "folder", "paths": ["a"]});
    files_mode(&rig.state, "dev-ssh", "ssh", "upload").await;
    assert_eq!(rig.way("folder").await, way(true, true, false, None));
    let refused = rig.create(down).await;
    assert_eq!(refused.status, 403);
    let said = refused.json()["detail"].as_str().unwrap().to_owned();
    assert!(said.contains("dev-ssh") && said.contains("ops-vnc"), "{said}");
    let going = rig.created(up.clone()).await;
    rig.put(&going, 0, 0, b"12345").await;

    // Turned off at the ssh target alone, and the desktop's says nothing else.
    files_mode(&rig.state, "dev-ssh", "ssh", "download").await;
    assert_eq!(rig.put(&going, 0, 5, b"67890").await.status, 403);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(rig.transfer(&going).await["error"]["code"], "policy_refused");
    assert!(rig.disk.lock().unwrap().puts.is_empty(), "removed from the target");
    assert_eq!(rig.create(up).await.status, 403);
    assert_eq!(rig.send("GET", "folder", &[], Vec::new()).await.status, 200);

    // Neither direction is allowed by both.
    desk("upload").await.unwrap();
    assert_eq!(rig.way("folder").await, way(false, false, false, Some("via_off")));
    assert_eq!(rig.send("GET", "folder", &[], Vec::new()).await.status, 403);
    desk("off").await.unwrap();
    assert_eq!(rig.way("folder").await["why_not"], "off");
}

/// Files the remote saved that nobody took yet aren't dropped for new ones: a new one is refused.
#[tokio::test]
async fn files_saved_there_wait_until_they_are_taken() {
    let mut rig = rig(Kind::Rdp).await;
    ready(&rig);
    let copied = |offer: u64| FromAdapter::FilesCopied {
        offer,
        way: FileWay::Drive,
        files: vec![CopiedFile {
            path: format!("{offer}.txt"),
            folder: false,
            size: Some(3),
            modified_at: None,
        }],
        left_out: 0,
    };
    rig.disk.lock().unwrap().files.insert("/copied/5/0".into(), b"abc".to_vec());
    for offer in 1..=4097 {
        rig.says.send(copied(offer)).unwrap();
    }
    assert!(matches!(rig.told().await, ToAdapter::CopiedEnd { offer: 4097 }));
    let name = rig.paged(|m| match m {
        FilesMessage::Gone { offer } => panic!("{offer} is gone"),
        FilesMessage::Notice { name, .. } => name.clone(),
        _ => None,
    });
    assert_eq!(name.await, "4097.txt");
    // One that was taken makes place.
    let t = rig.created(json!({"direction": "download", "way": "drive", "offer": "drive-5"})).await;
    assert_eq!(rig.send("GET", t["url"].as_str().unwrap(), &[], Vec::new()).await.body, b"abc");
    rig.says.send(copied(4098)).unwrap();
    assert!(matches!(rig.told().await, ToAdapter::CopiedEnd { offer: 5 }));
    assert_eq!(rig.get("files").await["copied"].as_array().unwrap().len(), 4096);
}

/// What a session's offers hold in the node is bounded however many they are, and goes once they
/// stand still.
#[tokio::test(start_paused = true)]
async fn files_offers_hold_little_however_many() {
    let mut rig = rig(Kind::Rdp).await;
    ready(&rig);
    rig.paged(|m| matches!(m, FilesMessage::Changed).then_some(())).await;
    let mut most = 0;
    for n in 0..20u64 {
        let t = rig
            .created(json!({"direction": "upload", "way": "drive",
                "files": [{"name": format!("{n}"), "size": 4 << 20}]}))
            .await;
        let ToAdapter::FileOffer { offer, .. } = rig.told().await else { panic!("not an offer") };
        rig.says.send(FromAdapter::FileWanted { id: n, offer, file: 0, offset: 0, len: 10 }).unwrap();
        rig.paged(wanted).await;
        assert_eq!(rig.put(&t, 0, 0, &vec![1; 1 << 20]).await.status, StatusCode::OK);
        assert!(rig.answered(n).await.is_some());
        most = most.max(rig.files.offered_bytes());
    }
    assert!(most <= 8 << 20, "{most}");
    tokio::time::sleep(Duration::from_secs(70)).await;
    assert_eq!(rig.files.offered_bytes(), 0);
}
