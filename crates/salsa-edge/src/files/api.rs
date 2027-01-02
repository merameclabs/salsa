//! The operations on a session's files, folders and transfers: `session_files`,
//! `session_folder…` and `session_transfer…`, under `/api/v1/live-sessions/{id}`.

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::inventory::Target;
use salsa_control::store::{parse_rfc3339, rfc3339};
use salsa_ipc::{
    FileAnswer, FileKind, FileSource, FileStep, FileWay, IfExists, JobErrorCode, MAX_FILES,
    OfferedFile, ToAdapter,
};
use salsa_proto::files::size_of_all;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::download::Download;
use super::lane::Lane;
use super::link::Link;
use super::pull::Pull;
use super::push::Push;
use super::session::{Copied, Kind, SessionFiles};
use super::transfer::{Body as Kinds, FileState, Made, Stage, State, Transfer, Why};
use super::{Direction, MAX_PATH, forbidden, refuse, step_error, too_large, unexpected};
use crate::AppState;
use crate::api::{ApiError, Code, json_object};
use crate::app_api;
use crate::hub::Hub;

/// One of the operations, and the session it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FilesOp {
    /// The path's `{id}`, still percent-encoded.
    pub(crate) session: String,
    pub(crate) call: Call,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Call {
    Files,
    Dismiss(String),
    Folder,
    FolderCreate,
    Transfers,
    TransferCreate,
    Transfer(String),
    TransferCancel(String),
    TransferPart { transfer: String, file: u32 },
    TransferData(String),
    LinkCreate,
    LinkClose,
}

/// A route below `/live-sessions/{id}/`, whatever the method.
enum Route<'a> {
    Files,
    Dismiss(&'a str),
    Folder,
    Transfers,
    Transfer(&'a str),
    Cancel(&'a str),
    Part(&'a str, u32),
    Data(&'a str),
    Link,
    LinkClose,
}

fn route(rest: &str) -> Option<Route<'_>> {
    let parts: Vec<&str> = rest.split('/').collect();
    Some(match parts[..] {
        ["files"] => Route::Files,
        ["files", offer, "dismiss"] if !offer.is_empty() => Route::Dismiss(offer),
        ["folder"] => Route::Folder,
        ["transfers"] => Route::Transfers,
        ["link"] => Route::Link,
        ["link", "close"] => Route::LinkClose,
        ["transfers", t] if !t.is_empty() => Route::Transfer(t),
        ["transfers", t, "cancel"] if !t.is_empty() => Route::Cancel(t),
        ["transfers", t, "data"] if !t.is_empty() => Route::Data(t),
        ["transfers", t, "files", file] if !t.is_empty() => Route::Part(t, file.parse().ok()?),
        _ => return None,
    })
}

/// The methods of the route `rest`, the path after `/live-sessions/{id}/`, when it is one.
pub(crate) fn methods(rest: &str) -> Option<&'static str> {
    Some(match route(rest)? {
        Route::Files | Route::Transfer(_) | Route::Data(_) => "GET",
        Route::Folder | Route::Transfers => "GET, POST",
        Route::Dismiss(_) | Route::Cancel(_) | Route::Part(..) | Route::Link | Route::LinkClose => {
            "POST"
        }
    })
}

impl FilesOp {
    /// The operation `method` names on `rest`, the path after `live-sessions/`.
    pub(crate) fn find(method: &Method, rest: &str) -> Option<Self> {
        let (session, rest) = rest.split_once('/')?;
        if session.is_empty() {
            return None;
        }
        let call = match (method, route(rest)?) {
            (&Method::GET, Route::Files) => Call::Files,
            (&Method::POST, Route::Dismiss(offer)) => Call::Dismiss(offer.to_owned()),
            (&Method::GET, Route::Folder) => Call::Folder,
            (&Method::POST, Route::Folder) => Call::FolderCreate,
            (&Method::GET, Route::Transfers) => Call::Transfers,
            (&Method::POST, Route::Transfers) => Call::TransferCreate,
            (&Method::GET, Route::Transfer(t)) => Call::Transfer(t.to_owned()),
            (&Method::POST, Route::Cancel(t)) => Call::TransferCancel(t.to_owned()),
            (&Method::POST, Route::Part(t, file)) => Call::TransferPart {
                transfer: t.to_owned(),
                file,
            },
            (&Method::POST, Route::Link) => Call::LinkCreate,
            (&Method::POST, Route::LinkClose) => Call::LinkClose,
            (&Method::GET, Route::Data(t)) => Call::TransferData(t.to_owned()),
            _ => return None,
        };
        Some(Self {
            session: session.to_owned(),
            call,
        })
    }

    /// Whether a file grant reaches it: an embedder's page moves files, and lets no third computer
    /// in.
    pub(crate) fn is_lent(&self) -> bool {
        !matches!(self.call, Call::LinkCreate | Call::LinkClose)
    }

    pub(crate) fn id(&self) -> &'static str {
        match self.call {
            Call::Files => "session_files",
            Call::Dismiss(_) => "session_files_dismiss",
            Call::Folder => "session_folder",
            Call::FolderCreate => "session_folder_create",
            Call::Transfers => "session_transfers",
            Call::TransferCreate => "session_transfer_create",
            Call::Transfer(_) => "session_transfer",
            Call::TransferCancel(_) => "session_transfer_cancel",
            Call::TransferPart { .. } => "session_transfer_part",
            Call::TransferData(_) => "session_transfer_data",
            Call::LinkCreate => "session_link_create",
            Call::LinkClose => "session_link_close",
        }
    }
}

/// The largest body of a transfer's start: the names of [`MAX_FILES`] files, as long as most are.
const MAX_BODY: usize = 4 * 1024 * 1024;
/// The entries of a folder's page.
const FOLDER_PAGE: u32 = 1000;

/// The key a download's address carries.
pub(crate) fn key_of(op: &FilesOp, uri: &Uri) -> Option<String> {
    matches!(op.call, Call::TransferData(_)).then_some(())?;
    url::form_urlencoded::parse(uri.query()?.as_bytes())
        .find(|(name, _)| name == "key")
        .map(|(_, key)| key.into_owned())
}

/// The person whose download `key` reads.
pub(crate) async fn by_key(
    state: &AppState,
    op: &FilesOp,
    key: &str,
) -> Result<Principal, ApiError> {
    let found = || {
        let Call::TransferData(transfer) = &op.call else {
            return None;
        };
        let session = app_api::percent_decode(&op.session)?;
        let hub = crate::hub::lookup(&state.sessions, &session)?;
        let transfer = hub.files.as_ref()?.transfer(transfer).ok()?;
        let hash = Sha256::digest(key.as_bytes());
        (transfer.key.as_ref()?[..] == hash[..] && !transfer.key_over()).then_some(())?;
        hub.opener.as_deref().cloned()
    };
    // Its principal is still an embedder, as for the grant it was asked with.
    if let Some(principal) = found()
        && crate::embed::enabled(state, &principal).await?
    {
        return Ok(principal);
    }
    Err(ApiError::new(
        Code::Unauthenticated,
        "the address is no longer good: start the download again",
    ))
}

/// The caller's session, and its target as they may use it now.
struct Access {
    hub: Hub,
    files: Arc<SessionFiles>,
    target: Target,
    /// The caller has a file grant.
    embed: bool,
    /// The ssh target a desktop's folders are reached over.
    via: Option<Target>,
}

async fn access(
    state: &AppState,
    principal: &Principal,
    embed: bool,
    raw: &str,
) -> Result<Access, ApiError> {
    let missing = || ApiError::new(Code::NotFound, "no open session of yours has that id");
    let session = app_api::percent_decode(raw).ok_or_else(missing)?;
    let hub = crate::hub::lookup_owned(&state.sessions, &session, principal)
        .filter(|h| !h.is_closed())
        .ok_or_else(missing)?;
    let files = hub.files.clone().ok_or_else(missing)?;
    let (who, name) = (principal.clone(), files.whose.target.clone());
    let read = state.db.run(move |s| {
        let Some(target) = s.usable_target(&who, &name)? else {
            return Ok(None);
        };
        let via = crate::files_via::named(s, &target)?;
        Ok(Some((target, via)))
    });
    let (target, via) = (read.await)
        .map_err(ApiError::store_failed)?
        .ok_or_else(missing)?;
    Ok(Access {
        hub,
        files,
        target,
        embed,
        via,
    })
}

impl Access {
    /// Refuses `direction` by `way` where a `files` setting does ([`forbidden`]).
    fn allow(&self, way: FileWay, direction: Direction) -> Result<(), ApiError> {
        match forbidden(&self.target, self.via.as_ref(), way, direction) {
            Some(why) => Err(ApiError::new(Code::Forbidden, why)),
            None => Ok(()),
        }
    }

    /// The link way, started if it wasn't.
    fn link(&self, state: &AppState) -> Arc<Link> {
        (self.files.link)
            .get_or_init(|| Link::start(&self.files, state.db.clone()))
            .clone()
    }

    /// What is behind the `folder` way, connected if it wasn't.
    async fn folder(&self, state: &AppState) -> Result<Arc<Lane>, ApiError> {
        if self.files.whose.kind == Kind::Terminal {
            return Ok(self.files.own.clone());
        }
        crate::files_via::open(state, &self.target, &self.hub).await
    }

    /// A step that belongs to no transfer, on the target's folders.
    async fn ask(&self, state: &AppState, step: FileStep) -> Result<FileAnswer, ApiError> {
        let lane = self.folder(state).await?;
        lane.step(0, step).await.map_err(|e| {
            if e.code == JobErrorCode::Unsupported {
                self.files.no_folder();
            }
            step_error(e)
        })
    }

    /// The ways this session has, the ready ones first.
    async fn ways(&self, state: &AppState) -> Result<Vec<Value>, ApiError> {
        let ways = match self.files.whose.kind {
            Kind::Terminal | Kind::Vnc => &[FileWay::Folder, FileWay::Link][..],
            Kind::Rdp => &[
                FileWay::Folder,
                FileWay::Clipboard,
                FileWay::Drive,
                FileWay::Link,
            ][..],
        };
        let (up, down) = (self.target.files.uploads(), self.target.files.downloads());
        let mut out = Vec::new();
        for way in ways {
            let said = self.files.table().ready.get(way).cloned();
            let (upload, download, why) = match (way, said) {
                (_, Some(r)) => (r.upload, r.download, r.why),
                (FileWay::Link, None) => (state.config.targets.files.links, true, None),
                (FileWay::Folder, None) if self.files.whose.kind == Kind::Terminal => {
                    (true, true, None)
                }
                (FileWay::Folder, None) => {
                    let why = match &self.via {
                        Some(_) => (self.files.login_refused()).then_some("login_refused"),
                        None => crate::files_via::why_not(state, &self.target).await?,
                    };
                    (true, true, why.map(str::to_owned))
                }
                (_, None) => (true, true, Some("connecting".to_owned())),
            };
            let allowed = |direction| self.allow(*way, direction).is_ok();
            let (over_up, over_down) = (allowed(Direction::Upload), allowed(Direction::Download));
            let (upload, download) = (upload && over_up, download && over_down);
            let why = match why {
                _ if !up && !down => Some("off".to_owned()),
                // The ssh target its files go over allows none of what it does.
                _ if !over_up && !over_down => Some("via_off".to_owned()),
                // It takes part in what the setting doesn't allow alone.
                None if !upload && !download => Some("off".to_owned()),
                why => why,
            };
            out.push((
                why.is_none(),
                json!({
                    "way": way.as_str(), "upload": upload, "download": download,
                    "ready": why.is_none(), "why_not": why,
                }),
            ));
        }
        // The link is for a session with no other way, unless it is in use; and for the person,
        // not for the page of an embedder they lent the session's files to.
        let used = self.files.link.get().is_some_and(|l| l.is_live())
            || self.files.table().ready.contains_key(&FileWay::Link);
        let other = (out.iter())
            .any(|(ready, w)| w["way"] != "link" && (*ready || w["why_not"] == "connecting"));
        if self.embed || (!used && (other || !state.config.targets.files.links)) {
            out.retain(|(_, w)| w["way"] != "link");
        }
        out.sort_by_key(|(ready, _)| !ready);
        Ok(out.into_iter().map(|(_, way)| way).collect())
    }
}

fn kind_name(kind: FileKind) -> &'static str {
    match kind {
        FileKind::File => "file",
        FileKind::Folder => "folder",
        FileKind::Other => "other",
    }
}

fn time(unix: Option<i64>) -> Value {
    // The years RFC 3339 has: a target may say any number.
    unix.filter(|t| (-62_167_219_200..253_402_300_800).contains(t))
        .map_or(Value::Null, |t| json!(rfc3339(t)))
}

/// The folder `path` is in: `None` at the top, `/` or `C:/`.
fn parent(path: &str) -> Option<String> {
    let path = path.trim_end_matches('/');
    let (up, name) = path.rsplit_once('/')?;
    if name.is_empty() {
        return None;
    }
    // `/C:` is a Windows server's name for a drive, at whose top there is `/`.
    Some(if up.is_empty() || up.ends_with(':') && !up.contains('/') {
        format!("{up}/")
    } else {
        up.to_owned()
    })
}

/// `session_files`.
async fn files(state: &AppState, a: &Access) -> Result<Value, ApiError> {
    let ways = a.ways(state).await?;
    let limits = a.files.setup.limits;
    let copied: Vec<Value> = if a.target.files.downloads() {
        (a.files.table().copies.iter().rev())
            .map(|c| {
                let files: Vec<Value> = (c.files.iter())
                    .map(|f| {
                        json!({
                            "name": super::zip::safe_path(&f.path),
                            "kind": if f.folder { "folder" } else { "file" },
                            "size": f.size,
                            "modified_at": time(f.modified_at),
                        })
                    })
                    .collect();
                json!({"offer": c.id, "way": c.way.as_str(), "files": files, "left_out": c.left_out})
            })
            .collect()
    } else {
        Vec::new()
    };
    let link = a.files.link.get().map_or(Value::Null, |l| l.json());
    Ok(json!({
        "ways": ways, "copied": copied, "link": link, "part_bytes": limits.part_bytes,
        "max_bytes": limits.max_bytes,
    }))
}

/// A query's or a body's path.
fn check_path(path: &str) -> Result<(), ApiError> {
    if path.is_empty() || path.len() > MAX_PATH || path.contains('\0') {
        return Err(ApiError::invalid(format!(
            "a path is 1 to {MAX_PATH} bytes, with no NUL"
        )));
    }
    Ok(())
}

/// `session_folder`.
async fn folder(
    state: &AppState,
    a: &Access,
    params: &[(&str, String)],
) -> Result<Value, ApiError> {
    let param = |name| (params.iter().find(|(n, _)| *n == name)).map(|(_, v)| v.clone());
    let (path, after) = (param("path"), param("after"));
    for value in [&path, &after].into_iter().flatten() {
        check_path(value)?;
    }
    if a.allow(FileWay::Folder, Direction::Upload).is_err() {
        a.allow(FileWay::Folder, Direction::Download)?;
    }
    let step = FileStep::List {
        path: path.unwrap_or_default(),
        after,
        limit: FOLDER_PAGE,
    };
    match a.ask(state, step).await? {
        FileAnswer::Listing {
            path,
            entries,
            next,
            cut,
        } => {
            let entries: Vec<Value> = (entries.iter())
                .map(|e| {
                    json!({
                        "name": e.name, "kind": kind_name(e.kind), "size": e.size,
                        "modified_at": time(e.modified_at), "usable": e.usable,
                    })
                })
                .collect();
            Ok(json!({
                "path": path, "parent": parent(&path), "entries": entries, "next": next,
                "cut": cut,
            }))
        }
        other => Err(unexpected(&other)),
    }
}

/// `session_folder_create`.
async fn folder_create(
    state: &AppState,
    a: &Access,
    headers: &HeaderMap,
    body: Body,
) -> Result<Value, ApiError> {
    let fields = json_object(headers, body, 2 * MAX_PATH).await?;
    let path = match (fields.len(), fields.get("path")) {
        (1, Some(Value::String(path))) => path.clone(),
        _ => {
            return Err(ApiError::invalid(
                "the body must be exactly {\"path\": PATH}",
            ));
        }
    };
    check_path(&path)?;
    a.allow(FileWay::Folder, Direction::Upload)?;
    match a.ask(state, FileStep::MakeFolder { path }).await? {
        FileAnswer::Made { path } => Ok(json!({ "path": path })),
        other => Err(unexpected(&other)),
    }
}

/// `TransferCreate`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    direction: Direction,
    way: String,
    path: Option<String>,
    files: Option<Vec<UploadFile>>,
    if_exists: Option<String>,
    paths: Option<Vec<String>>,
    offer: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UploadFile {
    name: String,
    size: u64,
    modified_at: Option<String>,
    kind: Option<String>,
}

/// A name below an upload's folder: no way out of it.
fn check_name(name: &str) -> Result<(), ApiError> {
    check_path(name)?;
    if (name.split('/')).any(|p| matches!(p, "" | "." | "..")) || name.chars().any(char::is_control)
    {
        return Err(ApiError::invalid(format!(
            "{name:?} isn't a name below a folder"
        )));
    }
    Ok(())
}

impl UploadFile {
    fn state(self) -> Result<FileState, ApiError> {
        check_name(&self.name)?;
        let folder = match self.kind.as_deref() {
            None | Some("file") => false,
            Some("folder") if self.size == 0 => true,
            _ => {
                return Err(ApiError::invalid(
                    "a file's kind is file, or folder of size 0",
                ));
            }
        };
        let modified =
            match self.modified_at {
                None => None,
                Some(t) => Some(unix_time(&t).ok_or_else(|| {
                    ApiError::invalid("modified_at isn't a time as RFC 3339 has it")
                })?),
            };
        Ok(FileState::new(self.name, folder, Some(self.size), modified))
    }
}

/// An RFC 3339 time in unix seconds, with a fraction (dropped) and any offset, as
/// `toISOString()` and others write it.
fn unix_time(text: &str) -> Option<i64> {
    let (at, rest) = text.split_at_checked(19)?;
    let rest = match rest.strip_prefix('.') {
        None => rest,
        Some(fraction) => {
            let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
            (digits > 0).then(|| &fraction[digits..])?
        }
    };
    let at = parse_rfc3339(&format!("{at}Z"))?;
    if matches!(rest, "Z" | "z") {
        return Some(at);
    }
    let (sign, offset) = match rest.split_at_checked(1)? {
        ("+", offset) => (1, offset),
        ("-", offset) => (-1, offset),
        _ => return None,
    };
    let (hours, minutes) = offset.split_once(':')?;
    let number = |v: &str, most: i64| {
        (v.len() == 2 && v.bytes().all(|b| b.is_ascii_digit()))
            .then(|| v.parse::<i64>().ok())
            .flatten()
            .filter(|n| *n <= most)
    };
    Some(at - sign * (number(hours, 23)? * 3600 + number(minutes, 59)? * 60))
}

/// `session_transfer_create`.
async fn create(
    state: &AppState,
    a: &Access,
    embed: bool,
    headers: &HeaderMap,
    body: Body,
) -> Result<Value, ApiError> {
    let fields = json_object(headers, body, MAX_BODY).await?;
    let create: Create = serde_json::from_value(Value::Object(fields))
        .map_err(|e| ApiError::invalid(format!("the body isn't a transfer's: {e}")))?;
    let way = FileWay::from_name(&create.way)
        .ok_or_else(|| ApiError::invalid("way is folder, clipboard, drive or link"))?;
    let direction = create.direction;
    // What a refusal's audit entry names.
    let first = match (&create.files, &create.paths) {
        (Some(files), _) => files.first().map(|f| (f.name.clone(), f.size)),
        (_, Some(paths)) => paths.first().map(|p| (p.clone(), 0)),
        _ => create.offer.clone().map(|o| (o, 0)),
    };
    let made = match direction {
        Direction::Upload => upload(state, a, way, create).await,
        Direction::Download => download(state, a, way, embed, headers, create).await,
    };
    match made {
        Ok(transfer) => Ok(transfer.json(true)),
        Err(e) => {
            let reason = match e.code {
                Code::Forbidden => "forbidden",
                Code::TooLarge => "too_large",
                Code::Busy => "busy",
                _ => return Err(e),
            };
            let (path, bytes) = first.unwrap_or_default();
            let what = (direction, Some(way));
            Err(refuse(&a.files, what, (&path, bytes), reason, e))
        }
    }
}

/// Checks that the session has `way` for `direction`, and that it is ready.
async fn check_way(
    state: &AppState,
    a: &Access,
    way: FileWay,
    direction: Direction,
) -> Result<(), ApiError> {
    a.allow(way, direction)?;
    let ways = a.ways(state).await?;
    let Some(found) = ways.iter().find(|w| w["way"] == way.as_str()) else {
        return Err(ApiError::new(
            Code::PreconditionFailed,
            format!("this session has no {} way", way.as_str()),
        ));
    };
    if found[direction.as_str()] != true || (found["ready"] != true && way != FileWay::Folder) {
        return Err(ApiError::new(
            Code::PreconditionFailed,
            format!(
                "the {} way isn't ready: {}",
                way.as_str(),
                match found["why_not"].as_str() {
                    Some(why) => why,
                    None if way == FileWay::Clipboard => "the clipboard is in use by a download",
                    None => "the remote takes no part",
                }
            ),
        ));
    }
    Ok(())
}

async fn upload(
    state: &AppState,
    a: &Access,
    way: FileWay,
    create: Create,
) -> Result<Arc<Transfer>, ApiError> {
    let limits = a.files.setup.limits;
    let folder_way = way == FileWay::Folder;
    let list = create.files.unwrap_or_default();
    if create.paths.is_some()
        || create.offer.is_some()
        || (!folder_way && (create.path.is_some() || create.if_exists.is_some()))
        || !(1..=MAX_FILES).contains(&list.len())
    {
        return Err(ApiError::invalid(format!(
            "an upload has 1 to {MAX_FILES} files, and in the folder way alone a path and if_exists"
        )));
    }
    if let Some(path) = &create.path {
        check_path(path)?;
    }
    let if_exists = match create.if_exists.as_deref() {
        None | Some("fail") => IfExists::Fail,
        Some("replace") => IfExists::Replace,
        Some("keep_both") => IfExists::KeepBoth,
        Some(_) => return Err(ApiError::invalid("if_exists is fail, replace or keep_both")),
    };
    let list = (list.into_iter().map(UploadFile::state)).collect::<Result<Vec<_>, _>>()?;
    let mut names = std::collections::HashSet::new();
    if let Some(twice) = list.iter().find(|f| !names.insert(&f.name)) {
        return Err(ApiError::invalid(format!(
            "{:?} is there twice",
            twice.name
        )));
    }
    let sizes = list.iter().map(|f| f.size.unwrap_or_default());
    if size_of_all(sizes.clone().map(Some)).is_none() {
        return Err(ApiError::invalid("the files' sizes are past any number"));
    }
    check_way(state, a, way, Direction::Upload).await?;
    if let Some(max) = limits.max_bytes
        && let Some(size) = sizes.clone().find(|s| *s > max)
    {
        return Err(too_large(size, max));
    }
    let about: Vec<_> = list.iter().map(|f| (f.name.clone(), f.size)).collect();
    a.files.ask_dlp(Direction::Upload, way, &about).await?;
    let first = (list.iter().position(|f| !f.folder)).unwrap_or(0);
    let name = list[first].name.rsplit('/').next().unwrap_or_default();
    let lane = match folder_way {
        true => a.folder(state).await?,
        false => {
            if way == FileWay::Link && a.files.attached(way).is_none() {
                a.link(state);
            }
            a.files.lane(way)
        }
    };
    let folder = match create.path {
        // Where browsing starts, which for a Salsa client's computer isn't the home folder.
        None if folder_way && a.files.whose.kind != Kind::Terminal => {
            let start = FileStep::Stat {
                path: String::new(),
            };
            match lane.step(0, start).await.map_err(step_error)? {
                FileAnswer::Stat { path, .. } => Some(path),
                other => return Err(unexpected(&other)),
            }
        }
        path => path,
    };
    let mut made = Made {
        direction: Direction::Upload,
        way,
        name: name.to_owned(),
        folder,
        part_bytes: limits.part_bytes,
        body: Kinds::Push(Push::new(if_exists)),
        files: list,
        lane,
    };
    if !folder_way {
        return offer(a, made).await;
    }
    made.files
        .iter_mut()
        .for_each(|f| f.until = f.size.unwrap_or_default());
    let several = made.files.iter().filter(|f| !f.folder).count() > 1;
    let any = made.files.iter().any(|f| !f.folder);
    let t = Transfer::new(made, |_| None);
    a.files.list(&t)?;
    // The first file says whether the folder is there and takes files.
    if any && let Err(e) = t.open(&a.files, first as u32).await {
        // One of several whose name is taken is that file's matter alone.
        if !(several && e.code == Code::Exists) {
            // Its own end is audited already.
            a.files.forget(&t.id);
            t.stop.cancel();
            return Err(e);
        }
    }
    tokio::spawn(t.clone().make_folders(a.files.clone()));
    Ok(t)
}

/// Offers files to the remote, which asks for their bytes as it reads them.
async fn offer(a: &Access, mut made: Made) -> Result<Arc<Transfer>, ApiError> {
    let number = made.lane.number();
    let offered: Vec<OfferedFile> = (made.files.iter())
        .map(|f| OfferedFile {
            path: f.name.clone(),
            folder: f.folder,
            size: f.size.unwrap_or_default(),
            modified_at: f.modified,
        })
        .collect();
    for f in &mut made.files {
        // There is nothing of these to ask for.
        if f.folder || f.size == Some(0) {
            f.stage = Stage::Done;
        }
    }
    let sizes = made.files.iter().map(|f| f.size.unwrap_or_default());
    made.body = Kinds::Pull(Pull::new(number, sizes));
    made.part_bytes = made.part_bytes.min(super::pull::PART);
    let clipboard = made.way == FileWay::Clipboard;
    // The clipboard holds one offer: one before it that nothing reads now is over.
    let before: Vec<_> = (a.files.table().transfers.iter())
        .filter(|t| clipboard && t.way == made.way && matches!(t.body, Kinds::Pull(_)))
        .cloned()
        .collect();
    for old in &before {
        if let Kinds::Pull(pull) = &old.body
            && old.standing().state != State::Going
        {
            pull.follow();
        }
    }
    let t = Transfer::new(made, |_| None);
    a.files.list(&t)?;
    let message = ToAdapter::FileOffer {
        offer: number,
        clipboard,
        files: offered,
    };
    if !t.lane.tell(message).await {
        a.files.forget(&t.id);
        return Err(ApiError::new(
            Code::TargetUnavailable,
            "the session is ending",
        ));
    }
    for old in before {
        let idle = old.standing().state != State::Going;
        if idle {
            a.files.end(&old, State::Cancelled, &Why::ended()).await;
        }
    }
    Ok(t)
}

async fn download(
    state: &AppState,
    a: &Access,
    way: FileWay,
    embed: bool,
    headers: &HeaderMap,
    create: Create,
) -> Result<Arc<Transfer>, ApiError> {
    let limits = a.files.setup.limits;
    if create.files.is_some() || create.path.is_some() || create.if_exists.is_some() {
        return Err(ApiError::invalid(
            "a download has paths (the folder way), or an offer",
        ));
    }
    let (lane, name, body, files) = match (way, create.paths, create.offer) {
        (FileWay::Folder, Some(paths), None) => {
            if !(1..=MAX_FILES).contains(&paths.len()) {
                return Err(ApiError::invalid(format!("paths are 1 to {MAX_FILES}")));
            }
            paths.iter().try_for_each(|p| check_path(p))?;
            check_way(state, a, way, Direction::Download).await?;
            let lane = a.folder(state).await?;
            of_paths(a, &lane, paths).await?
        }
        (FileWay::Clipboard | FileWay::Drive | FileWay::Link, None, Some(offer)) => {
            check_way(state, a, way, Direction::Download).await?;
            let copied = (a.files.table().copies.iter())
                .find(|c| c.id == offer && c.way == way)
                .cloned()
                .ok_or_else(|| {
                    ApiError::new(Code::NotFound, "those files are no longer there to copy")
                })?;
            of_offer(a, copied)
        }
        _ => {
            return Err(ApiError::invalid(
                "a download has paths (the folder way), or an offer (the others)",
            ));
        }
    };
    if let (Some(max), Some(size)) = (limits.max_bytes, files.first().and_then(|f| f.size))
        && size > max
    {
        return Err(too_large(size, max));
    }
    let about: Vec<(String, Option<u64>)> = match &body {
        Download::One(_) => files.iter().map(|f| (f.name.clone(), f.size)).collect(),
        Download::Many { paths } => paths.iter().map(|p| (p.clone(), None)).collect(),
        Download::Copied { files, .. } => files.iter().map(|f| (f.path.clone(), f.size)).collect(),
    };
    a.files.ask_dlp(Direction::Download, way, &about).await?;
    let size = match &body {
        Download::Copied { files, .. } => {
            size_of_all(files.iter().map(super::session::size_or_folder))
        }
        _ => files.first().and_then(|f| f.size),
    };
    let made = Made {
        direction: Direction::Download,
        way,
        name,
        folder: None,
        part_bytes: limits.part_bytes,
        lane,
        body: Kinds::Download(body),
        files,
    };
    let base = embed.then(|| {
        format!(
            "{}://{}",
            state.http_scheme(),
            crate::mcp::apps::authority(state, headers)
        )
    });
    let t = Transfer::new(made, |id| {
        let path = format!(
            "/api/v1/live-sessions/{}/transfers/{id}/data",
            a.files.whose.session
        );
        Some(match base {
            None => (path, None),
            Some(base) => {
                let key = salsa_ipc::random_id::<32>("");
                let hash = Sha256::digest(key.as_bytes()).into();
                (format!("{base}{path}?key={key}"), Some(hash))
            }
        })
    });
    t.standing().size = size;
    a.files.list(&t)?;
    Ok(t)
}

type Found = (Arc<Lane>, String, Download, Vec<FileState>);

fn last_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

/// A file's name for the browser, and an archive's.
fn file_name(name: &str, zip: bool) -> String {
    let name = super::zip::safe_path(name);
    match (name.is_empty(), zip) {
        (true, true) => "files.zip".into(),
        (true, false) => "file".into(),
        (false, true) => format!("{name}.zip"),
        (false, false) => name,
    }
}

async fn of_paths(a: &Access, lane: &Arc<Lane>, paths: Vec<String>) -> Result<Found, ApiError> {
    let stat = |path: &String| FileStep::Stat { path: path.clone() };
    // One is looked at first: a file goes as it is. Of several, each is looked at as it is read.
    if let [path] = &paths[..] {
        let (path, entry) = match lane.step(0, stat(path)).await.map_err(|e| {
            if e.code == JobErrorCode::Unsupported {
                a.files.no_folder();
            }
            step_error(e)
        })? {
            FileAnswer::Stat { path, entry } => (path, entry),
            other => return Err(unexpected(&other)),
        };
        return Ok(match entry.kind {
            FileKind::File => {
                let name = last_name(&path).to_owned();
                let mut f = FileState::new(name.clone(), false, entry.size, entry.modified_at);
                f.path = Some(path.clone());
                let body = Download::One(FileSource::Path(path));
                (lane.clone(), file_name(&name, false), body, vec![f])
            }
            FileKind::Folder => {
                let name = file_name(last_name(&path), true);
                (lane.clone(), name, Download::Many { paths }, Vec::new())
            }
            FileKind::Other => {
                return Err(ApiError::new(
                    Code::PreconditionFailed,
                    format!("{path} is neither a file nor a folder"),
                ));
            }
        });
    }
    // After the folder they are all in, if they are.
    let folder = |p: &str| p.rsplit_once('/').map(|(f, _)| f.to_owned());
    let first = folder(&paths[0]);
    let same = paths.iter().all(|p| folder(p) == first);
    let name = first.filter(|_| same).unwrap_or_default();
    let name = file_name(last_name(&name), true);
    Ok((lane.clone(), name, Download::Many { paths }, Vec::new()))
}

fn of_offer(a: &Access, copied: Copied) -> Found {
    let lane = a.files.lane(copied.way);
    if let [f] = &copied.files[..]
        && !f.folder
    {
        let name = file_name(last_name(&f.path), false);
        let state = FileState::new(f.path.clone(), false, f.size, f.modified_at);
        let from = FileSource::Copied {
            offer: copied.offer,
            file: 0,
        };
        return (lane, name, Download::One(from), vec![state]);
    }
    // After the one thing at its top, if there is one.
    let top = |p: &str| p.split('/').next().unwrap_or_default().to_owned();
    let first = top(&copied.files[0].path);
    let same = copied.files.iter().all(|f| top(&f.path) == first);
    let name = file_name(if same { &first } else { "" }, true);
    let body = Download::Copied {
        offer: copied.offer,
        files: copied.files,
    };
    (lane, name, body, Vec::new())
}

/// `session_transfer_part`. It goes on to its end when its request is dropped.
async fn part(
    state: &AppState,
    a: &Access,
    (transfer, index): (&str, u32),
    params: &[(&str, String)],
    headers: &HeaderMap,
    body: Body,
) -> Result<Value, ApiError> {
    let t = a.files.transfer(transfer)?;
    let (t, files, shutdown) = (t, a.files.clone(), state.shutdown.clone());
    let what = (|| {
        a.allow(t.way, Direction::Upload)?;
        let offset = (params.first())
            .and_then(|(_, v)| v.parse::<u64>().ok())
            .ok_or_else(|| ApiError::invalid("offset is required, a number"))?;
        let len = super::upload_size(headers, Some(t.part_bytes)).map_err(|(e, _)| e)?;
        if t.direction == Direction::Download {
            return Err(ApiError::new(
                Code::PreconditionFailed,
                "the transfer is a download",
            ));
        }
        t.part_fits(index, offset, len)?;
        Ok((offset, len))
    })();
    let headers = headers.clone();
    let state = state.clone();
    let task = tokio::spawn(async move {
        let mut body = body.into_data_stream();
        let out = match what {
            Err(e) => Err(e),
            Ok((offset, len)) => {
                let what = (index, offset, len);
                let taken = async {
                    match &t.body {
                        Kinds::Pull(_) => t.part_pulled(&files, what, &mut body).await,
                        _ => t.part_pushed(&files, what, &mut body).await,
                    }
                };
                tokio::select! {
                    taken = taken => taken,
                    () = shutdown.cancelled() => Err(super::shutting_down()),
                }
            }
        };
        match out {
            Ok(()) => Ok(t.part_taken(index)),
            Err(e) => {
                super::drain(&state, &headers, &mut body).await;
                Err(e)
            }
        }
    });
    task.await
        .map_err(|e| ApiError::new(Code::Internal, format!("a part's task ended: {e}")))?
}

/// `session_link_create`.
async fn link_create(state: &AppState, a: &Access, headers: &HeaderMap) -> Result<Value, ApiError> {
    if !state.config.targets.files.links {
        return Err(ApiError::new(
            Code::Forbidden,
            "file links are off on this server",
        ));
    }
    if !a.target.files.uploads() && !a.target.files.downloads() {
        a.allow(FileWay::Link, Direction::Upload)?;
    }
    let (code, ends_at) = a.link(state).make()?;
    let authority = crate::mcp::apps::authority(state, headers);
    let pin = super::link::self_signed(state);
    Ok(json!({
        "url": format!("{}://{authority}/f/{code}", state.http_scheme()),
        "expires_at": rfc3339(ends_at),
        "certificate": if pin.is_some() { "self_signed" } else { "trusted" },
        "certificate_sha256": pin,
    }))
}

/// `session_transfer_cancel`.
async fn cancel(a: &Access, transfer: &str) -> Result<Response, ApiError> {
    let t = a.files.transfer(transfer)?;
    let ended = t.standing().state.ended();
    if !ended || matches!(t.body, Kinds::Pull(_)) {
        let why = Why::new("cancelled", "cancelled");
        a.files.end(&t, State::Cancelled, &why).await;
    }
    if ended {
        t.cut.cancel();
        a.files.forget(&t.id);
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// An operation, for its caller: `embed` when it came with a file grant.
pub(crate) async fn serve(
    state: &AppState,
    op: &FilesOp,
    principal: &Principal,
    embed: bool,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let allowed: &[&str] = match &op.call {
        Call::Folder => &["path", "after"],
        Call::TransferPart { .. } => &["offset"],
        Call::TransferData(_) => &["key"],
        _ => &[],
    };
    let mut errors = Vec::new();
    let query = app_api::query_params(uri, op.id(), allowed, &mut errors);
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let a = access(state, principal, embed, &op.session).await?;
    let transfer = |id: &str| a.files.transfer(id);
    let answer = match &op.call {
        Call::Files => files(state, &a).await?,
        Call::Dismiss(offer) => {
            a.files.dismiss(offer).await?;
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        Call::Folder => folder(state, &a, &query).await?,
        Call::FolderCreate => folder_create(state, &a, headers, body).await?,
        Call::Transfers => {
            let transfers = a.files.table().transfers.clone();
            let items: Vec<Value> = transfers.iter().rev().map(|t| t.json(false)).collect();
            json!({ "items": items })
        }
        Call::TransferCreate => {
            let made = create(state, &a, embed, headers, body).await?;
            return Ok((StatusCode::CREATED, Json(made)).into_response());
        }
        Call::Transfer(id) => transfer(id)?.json(true),
        Call::TransferCancel(id) => return cancel(&a, id).await,
        Call::TransferPart { transfer, file } => {
            part(state, &a, (transfer, *file), &query, headers, body).await?
        }
        Call::LinkCreate => {
            let made = link_create(state, &a, headers).await?;
            return Ok((StatusCode::CREATED, Json(made)).into_response());
        }
        Call::LinkClose => {
            if let Some(link) = a.files.link.get() {
                link.close("the person closed the address");
            }
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        Call::TransferData(id) => {
            let t = transfer(id)?;
            a.allow(t.way, Direction::Download)?;
            return t.data(&a.files, headers).await;
        }
    };
    Ok(Json(answer).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_times_have_fractions_and_offsets() {
        let at = parse_rfc3339("2027-01-01T19:26:07Z");
        assert!(at.is_some());
        for text in [
            "2027-01-01T19:26:07Z",
            "2027-01-01T19:26:07.657Z",
            "2027-01-01T21:26:07+02:00",
            "2027-01-01T13:56:07.1-05:30",
        ] {
            assert_eq!(unix_time(text), at, "{text}");
        }
        for text in [
            "",
            "2027-01-01",
            "2027-01-01T19:26:07",
            "2027-01-01T19:26:07.Z",
            "2027-01-01T19:26:07+2:00",
            "2027-01-01T19:26:07+99:00",
            "2027-01-01T19:26:07é",
        ] {
            assert_eq!(unix_time(text), None, "{text}");
        }
    }

    #[test]
    fn files_a_folders_parent_stops_at_the_top() {
        for (path, want) in [
            ("/", None),
            ("/home", Some("/")),
            ("/home/alice", Some("/home")),
            ("C:/", None),
            ("C:/Users", Some("C:/")),
            ("C:/Users/alice", Some("C:/Users")),
            ("/C:/Users", Some("/C:")),
            ("/C:", Some("/")),
        ] {
            assert_eq!(parent(path).as_deref(), want, "{path}");
        }
    }
}
