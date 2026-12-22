//! A stand-in for an S3 bucket with Object Lock, for tests: one bucket, in
//! memory, over HTTPS with a test CA's certificate for 127.0.0.1, that checks each request's
//! Signature Version 4 with an implementation of its own and keeps Object Lock's rules.
//!
//! - **Requests:** `PUT KEY` (with `x-amz-checksum-sha256`, checked, and Object Lock's mode and
//!   retain-until date, kept; with `If-None-Match: *`, 412 `PreconditionFailed` when the key's
//!   newest version is an object), `GET KEY[?versionId=]`, `DELETE KEY[?versionId=]` (no version: a
//!   delete marker; a version in compliance mode before its date: 403 `AccessDenied`),
//!   `GET ?versions&prefix=[&key-marker=[&version-id-marker=]]` (every version, a page of 1000 at
//!   a time, or of [`FakeS3::set_page`]'s) and `GET ?object-lock`. Anything else is 501.
//! - **Faults:** [`FakeS3::set_down`] answers every request 503 `ServiceUnavailable`, as a
//!   bucket in an outage; [`FakeS3::set_object_lock`] turns the bucket's Object Lock off;
//!   [`FakeS3::set_put_delay`] makes every PUT take that long, as a slow link does;
//!   [`FakeS3::lose_put_answers`] takes the next PUTs and answers each 500, as a bucket whose
//!   answer never reached the writer.
//!   [`FakeS3::faults`] says which are in force.
//! - **What it holds:** [`FakeS3::versions`] gives each key's versions, oldest first.
//!
//! `salsa-dev testenv s3` serves one for `just dev-ssh`, its faults changed from a shell.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use base64::Engine as _;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use ring::hmac;
use salsa_rec::anchor::hex;
use sha2::{Digest, Sha256};

/// The bucket's name, its access key and secret, and its region.
pub const BUCKET: &str = "salsa-test";
pub const ACCESS_KEY_ID: &str = "AKIDSALSATEST";
pub const SECRET: &str = "salsa-test-secret/0123456789";
pub const REGION: &str = "test-1";

/// One version of an object.
#[derive(Clone, Debug)]
pub struct Version {
    pub id: String,
    pub data: Vec<u8>,
    pub delete_marker: bool,
    /// `x-amz-object-lock-mode`, as put.
    pub lock_mode: Option<String>,
    /// `x-amz-object-lock-retain-until-date`, as Unix seconds.
    pub retain_until: Option<i64>,
}

/// The faults in force: [`FakeS3::faults`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Faults {
    pub down: bool,
    pub object_lock: bool,
    pub put_delay: Duration,
    /// The PUTs still to be taken and answered 500.
    pub lose_puts: u64,
}

#[derive(Default)]
struct State {
    object_lock: bool,
    down: bool,
    /// Each key's versions, oldest first.
    objects: BTreeMap<String, Vec<Version>>,
    next: u64,
    puts: u64,
    /// The most versions one list answers with.
    page: usize,
    put_delay: Duration,
    /// The PUTs still to be taken and answered 500.
    lose_puts: u64,
}

/// The bucket: [`FakeS3::start`] serves it until it is dropped.
pub struct FakeS3 {
    /// `https://127.0.0.1:PORT/BUCKET/`.
    pub url: String,
    /// The test CA's certificate, PEM: `[storage] ca_file`'s.
    pub ca_pem: String,
    pub addr: SocketAddr,
    state: Arc<Mutex<State>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeS3 {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl FakeS3 {
    /// Serves a new, empty bucket with Object Lock on 127.0.0.1, on a port the system picks.
    pub async fn start() -> Result<Self> {
        let ca = crate::cert::TestCa::new("Salsa test S3 CA", None)?;
        let (cert, key) = ca.server_cert(&[], &["127.0.0.1".parse()?], None)?;
        let acceptor = crate::kdc::acceptor(
            rustls::pki_types::CertificateDer::from(cert.der().to_vec()),
            rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
        )?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let state = Arc::new(Mutex::new(State {
            object_lock: true,
            page: 1000,
            ..State::default()
        }));
        let s = state.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    continue;
                };
                let (acceptor, state) = (acceptor.clone(), s.clone());
                tokio::spawn(async move {
                    let Ok(Ok(tls)) =
                        tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await
                    else {
                        return;
                    };
                    let service = hyper::service::service_fn(move |req| {
                        let state = state.clone();
                        async move { Ok::<_, hyper::Error>(handle(&state, req).await) }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(tls), service)
                        .await;
                });
            }
        });
        Ok(Self {
            url: format!("https://{addr}/{BUCKET}/"),
            ca_pem: ca.cert.pem(),
            addr,
            state,
            task,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Every request answered 503 while `down`.
    pub fn set_down(&self, down: bool) {
        self.lock().down = down;
    }

    /// Turns the bucket's Object Lock on or off.
    pub fn set_object_lock(&self, on: bool) {
        self.lock().object_lock = on;
    }

    /// A list of versions answers with at most `page` of them, and says where to go on from.
    pub fn set_page(&self, page: usize) {
        self.lock().page = page.max(1);
    }

    /// Every PUT waits `delay` before it is taken.
    pub fn set_put_delay(&self, delay: Duration) {
        self.lock().put_delay = delay;
    }

    /// The next `n` PUTs are taken and kept, and each answered 500 `InternalError`: the writer
    /// can't tell that its object is there.
    pub fn lose_put_answers(&self, n: u64) {
        self.lock().lose_puts = n;
    }

    /// Each key's versions, oldest first.
    pub fn versions(&self) -> BTreeMap<String, Vec<Version>> {
        self.lock().objects.clone()
    }

    /// The faults in force now, as the setters left them.
    pub fn faults(&self) -> Faults {
        let s = self.lock();
        Faults {
            down: s.down,
            object_lock: s.object_lock,
            put_delay: s.put_delay,
            lose_puts: s.lose_puts,
        }
    }

    /// The PUTs it has taken.
    pub fn puts(&self) -> u64 {
        self.lock().puts
    }

    /// Each key's newest data (a delete marker's key left out), as a plain list shows them.
    pub fn latest(&self) -> BTreeMap<String, Vec<u8>> {
        self.lock()
            .objects
            .iter()
            .filter_map(|(k, v)| {
                let last = v.last()?;
                (!last.delete_marker).then(|| (k.clone(), last.data.clone()))
            })
            .collect()
    }

    /// Writes `data` over `key` as a new version, as whoever holds the writer's key could.
    pub fn overwrite(&self, key: &str, data: &[u8]) {
        let mut s = self.lock();
        s.next += 1;
        let id = format!("v{}", s.next);
        s.objects.entry(key.to_owned()).or_default().push(Version {
            id,
            data: data.to_vec(),
            delete_marker: false,
            lock_mode: None,
            retain_until: None,
        });
    }

    /// Puts a delete marker over `key`, as `DELETE KEY` does.
    pub fn delete_marker(&self, key: &str) {
        let _ = delete(&mut self.lock(), key, None);
    }

    /// Deletes a version as `DELETE KEY?versionId=` does: refused while it is retained.
    pub fn delete_version(&self, key: &str, version: &str) -> Result<(), String> {
        delete(&mut self.lock(), key, Some(version))
    }
}

fn delete(s: &mut State, key: &str, version: Option<&str>) -> Result<(), String> {
    match version {
        None => {
            s.next += 1;
            let id = format!("v{}", s.next);
            s.objects.entry(key.to_owned()).or_default().push(Version {
                id,
                data: Vec::new(),
                delete_marker: true,
                lock_mode: None,
                retain_until: None,
            });
            Ok(())
        }
        Some(version) => {
            let versions = s.objects.get_mut(key).ok_or("NoSuchKey")?;
            let at = versions
                .iter()
                .position(|v| v.id == version)
                .ok_or("NoSuchVersion")?;
            let v = &versions[at];
            if v.lock_mode.as_deref() == Some("COMPLIANCE")
                && v.retain_until.is_some_and(|t| t > now())
            {
                return Err("AccessDenied".into());
            }
            versions.remove(at);
            Ok(())
        }
    }
}

fn answer(status: StatusCode, body: impl Into<Bytes>) -> Response<Full<Bytes>> {
    let mut r = Response::new(Full::new(body.into()));
    *r.status_mut() = status;
    r
}

fn error(status: StatusCode, code: &str, message: &str) -> Response<Full<Bytes>> {
    answer(
        status,
        format!(
            "<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>{message}</Message></Error>"
        ),
    )
}

fn mac(key: &[u8], data: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data)
        .as_ref()
        .to_vec()
}

/// Checks the request's SigV4 signature against [`SECRET`]: `None` when it holds.
fn check_signature(req: &hyper::http::request::Parts, body: &[u8]) -> Option<String> {
    let header = |name: &str| {
        req.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    let auth = header("authorization");
    let rest = auth.strip_prefix("AWS4-HMAC-SHA256 ")?;
    let mut credential = "";
    let mut signed = "";
    let mut signature = "";
    for part in rest.split(", ") {
        if let Some(v) = part.strip_prefix("Credential=") {
            credential = v;
        } else if let Some(v) = part.strip_prefix("SignedHeaders=") {
            signed = v;
        } else if let Some(v) = part.strip_prefix("Signature=") {
            signature = v;
        }
    }
    let scope: Vec<&str> = credential.split('/').collect();
    if scope.len() != 5 || scope[0] != ACCESS_KEY_ID || scope[2] != REGION || scope[3] != "s3" {
        return Some(format!("bad credential {credential}"));
    }
    let payload = header("x-amz-content-sha256");
    if payload != hex(&Sha256::digest(body)) {
        return Some("x-amz-content-sha256 isn't the body's".into());
    }
    for needed in ["host", "x-amz-date", "x-amz-content-sha256"] {
        if !signed.split(';').any(|h| h == needed) {
            return Some(format!("{needed} isn't signed"));
        }
    }
    let mut query: Vec<&str> = req
        .uri
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
        .collect();
    query.sort();
    let query: Vec<String> = query
        .iter()
        .map(|p| {
            if p.contains('=') {
                (*p).to_owned()
            } else {
                format!("{p}=")
            }
        })
        .collect();
    let headers: String = signed
        .split(';')
        .map(|h| format!("{h}:{}\n", header(h).trim()))
        .collect();
    let canonical = format!(
        "{}\n{}\n{}\n{headers}\n{signed}\n{payload}",
        req.method,
        req.uri.path(),
        query.join("&")
    );
    let date = header("x-amz-date");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{date}\n{}\n{}",
        scope[1..].join("/"),
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let mut key = mac(format!("AWS4{SECRET}").as_bytes(), scope[1].as_bytes());
    for part in &scope[2..] {
        key = mac(&key, part.as_bytes());
    }
    if hex(&mac(&key, to_sign.as_bytes())) != signature {
        return Some("the signature doesn't match".into());
    }
    None
}

/// Undoes `%XX`.
fn decode(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(n) = text
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(n);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

async fn handle(state: &Mutex<State>, req: Request<Incoming>) -> Response<Full<Bytes>> {
    let (parts, body) = req.into_parts();
    let body = match body.collect().await {
        Ok(b) => b.to_bytes().to_vec(),
        Err(_) => return error(StatusCode::BAD_REQUEST, "IncompleteBody", "the body broke"),
    };
    let bad = check_signature(&parts, &body);
    let req = Request::from_parts(parts, ());
    let delay = state.lock().unwrap_or_else(|e| e.into_inner()).put_delay;
    if req.method() == hyper::Method::PUT && !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    if s.down {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "ServiceUnavailable",
            "the test bucket is down",
        );
    }
    if let Some(why) = bad {
        return error(StatusCode::FORBIDDEN, "SignatureDoesNotMatch", &why);
    }
    let Some(key) = req.uri().path().strip_prefix(&format!("/{BUCKET}/")) else {
        return error(StatusCode::NOT_FOUND, "NoSuchBucket", "no such bucket");
    };
    let key = decode(key);
    let params: BTreeMap<String, String> = req
        .uri()
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect();
    let header = |name: &str| {
        req.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let s = &mut *s;
    match (req.method().as_str(), key.is_empty()) {
        ("GET", true) if params.contains_key("object-lock") => {
            if s.object_lock {
                answer(
                    StatusCode::OK,
                    "<?xml version=\"1.0\"?><ObjectLockConfiguration><ObjectLockEnabled>Enabled\
                     </ObjectLockEnabled></ObjectLockConfiguration>",
                )
            } else {
                error(
                    StatusCode::NOT_FOUND,
                    "ObjectLockConfigurationNotFoundError",
                    "Object Lock configuration does not exist for this bucket",
                )
            }
        }
        ("GET", true) if params.contains_key("versions") => {
            let prefix = params.get("prefix").cloned().unwrap_or_default();
            // Every version in the list's order: by key, and each key's newest first.
            let mut all = Vec::new();
            for (k, versions) in s.objects.range(prefix.clone()..) {
                if !k.starts_with(&prefix) {
                    break;
                }
                for (i, v) in versions.iter().enumerate().rev() {
                    all.push((k, v, i + 1 == versions.len()));
                }
            }
            // A page starts after the markers' version, or after the whole of `key-marker`'s key.
            let start = match (params.get("key-marker"), params.get("version-id-marker")) {
                (None, _) => 0,
                (Some(key), Some(version)) => all
                    .iter()
                    .position(|(k, v, _)| *k == key && v.id == *version)
                    .map_or(all.len(), |i| i + 1),
                (Some(key), None) => all.iter().position(|(k, ..)| *k > key).unwrap_or(all.len()),
            };
            let page = &all[start..all.len().min(start + s.page)];
            let truncated = start + page.len() < all.len();
            let mut xml = format!(
                "<?xml version=\"1.0\"?><ListVersionsResult><IsTruncated>{truncated}</IsTruncated>"
            );
            if let (true, Some((k, v, _))) = (truncated, page.last()) {
                xml.push_str(&format!(
                    "<NextKeyMarker>{}</NextKeyMarker><NextVersionIdMarker>{}\
                     </NextVersionIdMarker>",
                    esc(k),
                    esc(&v.id)
                ));
            }
            for (k, v, latest) in page {
                let tag = if v.delete_marker {
                    "DeleteMarker"
                } else {
                    "Version"
                };
                xml.push_str(&format!(
                    "<{tag}><Key>{}</Key><VersionId>{}</VersionId><IsLatest>{latest}\
                     </IsLatest><Size>{}</Size></{tag}>",
                    esc(k),
                    esc(&v.id),
                    v.data.len()
                ));
            }
            xml.push_str("</ListVersionsResult>");
            answer(StatusCode::OK, xml)
        }
        ("PUT", false) => {
            let Some(sum) = header("x-amz-checksum-sha256") else {
                return error(
                    StatusCode::BAD_REQUEST,
                    "InvalidRequest",
                    "Content-MD5 or x-amz-checksum-* is required with Object Lock parameters",
                );
            };
            if sum != base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&body)) {
                return error(StatusCode::BAD_REQUEST, "BadDigest", "the checksum differs");
            }
            let lock_mode = header("x-amz-object-lock-mode");
            let retain_until = header("x-amz-object-lock-retain-until-date")
                .map(|t| salsa_rec::parse_rfc3339(&t).unwrap_or(-1));
            if (lock_mode.is_some() || retain_until.is_some()) && !s.object_lock {
                return error(
                    StatusCode::BAD_REQUEST,
                    "InvalidRequest",
                    "Bucket is missing Object Lock Configuration",
                );
            }
            if retain_until.is_some_and(|t| t <= now()) {
                return error(
                    StatusCode::BAD_REQUEST,
                    "InvalidArgument",
                    "The retain until date must be in the future!",
                );
            }
            if header("if-none-match").as_deref() == Some("*")
                && s.objects
                    .get(&key)
                    .and_then(|v| v.last())
                    .is_some_and(|v| !v.delete_marker)
            {
                return error(
                    StatusCode::PRECONDITION_FAILED,
                    "PreconditionFailed",
                    "At least one of the pre-conditions you specified did not hold",
                );
            }
            s.next += 1;
            s.puts += 1;
            let id = format!("v{}", s.next);
            s.objects.entry(key).or_default().push(Version {
                id: id.clone(),
                data: body,
                delete_marker: false,
                lock_mode,
                retain_until,
            });
            if s.lose_puts > 0 {
                s.lose_puts -= 1;
                return error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "InternalError",
                    "We encountered an internal error. Please try again.",
                );
            }
            let mut r = answer(StatusCode::OK, "");
            if let Ok(v) = id.parse() {
                r.headers_mut().insert("x-amz-version-id", v);
            }
            r
        }
        ("GET", false) => {
            let Some(versions) = s.objects.get(&key) else {
                return error(StatusCode::NOT_FOUND, "NoSuchKey", "no such key");
            };
            let v = match params.get("versionId") {
                Some(id) => versions.iter().find(|v| &v.id == id),
                None => versions.last().filter(|v| !v.delete_marker),
            };
            match v {
                Some(v) if !v.delete_marker => answer(StatusCode::OK, v.data.clone()),
                _ => error(StatusCode::NOT_FOUND, "NoSuchKey", "no such key"),
            }
        }
        ("DELETE", false) => match delete(s, &key, params.get("versionId").map(String::as_str)) {
            Ok(()) => answer(StatusCode::NO_CONTENT, ""),
            Err(code) if code == "AccessDenied" => error(
                StatusCode::FORBIDDEN,
                "AccessDenied",
                "Access Denied because object protected by object lock.",
            ),
            Err(code) => error(StatusCode::NOT_FOUND, &code, "not found"),
        },
        _ => error(StatusCode::NOT_IMPLEMENTED, "NotImplemented", "not here"),
    }
}
