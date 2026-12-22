//! A small S3 client: what the recordings' upload and `salsa recording
//! fetch` ask of an S3-compatible bucket, signed with AWS Signature Version 4.
//!
//! - **The bucket** is named by its URL (`[storage] bucket_url`): virtual-hosted
//!   (`https://BUCKET.s3.REGION.amazonaws.com/`) or path-style (`https://HOST/BUCKET/`). An
//!   object's URL is the bucket's with its key appended. Keys and the URL's path hold only
//!   unreserved characters and `/`, so the canonical URI is the path as written.
//! - **Writes are WORM:** [`Bucket::put_locked`] puts an object under Object Lock in compliance
//!   mode, retained until a time it is given, with its SHA-256 checksum (S3 asks for an integrity
//!   header on any write that carries a retention).
//! - **And never over an object:** the put is conditional (`If-None-Match: *`), so a key that
//!   holds an object is refused with 412 ([`Error::exists`]) and gets no second version, whatever
//!   the writer believed the bucket held.
//! - **Reads take the oldest version:** under Object Lock a bucket is versioned, and a version
//!   can't be removed or changed while it is retained, but whoever holds the writer's credentials
//!   can put a newer one or a delete marker over it. [`Bucket::versions`] lists every version, so
//!   a reader takes each key's first.
//! - **The connection** is HTTPS (HTTP/1.1 over rustls with ring), trusting the web PKI's roots
//!   and `[storage] ca_file`, dialed directly as webhook witnesses are: the operator named the
//!   bucket. Each request has its own connection.

use std::time::Duration;

use base64::Engine as _;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use ring::hmac;
use rustls::pki_types::{CertificateDer, ServerName};
use salsa_rec::anchor::hex;
use tokio_rustls::TlsConnector;
use zeroize::Zeroizing;

/// The longest a small request (a list, a bucket's settings) may take, connecting included.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// An object's transfer gets this much more time per MiB.
pub const PER_MIB: Duration = Duration::from_secs(1);
/// The largest answer read: a whole part and some.
pub const MAX_BODY: usize = 128 * 1024 * 1024;
/// The SHA-256 of nothing, a GET's payload hash.
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// The access key that signs requests. The secret is never shown.
pub struct Credentials {
    pub access_key_id: String,
    pub secret: Zeroizing<Vec<u8>>,
}

/// A bucket: where it is, and how to reach and sign for it.
pub struct Bucket {
    /// `https`, the host (an IPv6 literal in brackets) and the port, for the connection.
    host: String,
    port: u16,
    server_name: ServerName<'static>,
    /// The `Host` header: the host, with the port when it isn't 443.
    authority: String,
    /// The bucket's path, ending in `/`.
    path: String,
    region: String,
    credentials: Credentials,
    tls: TlsConnector,
    user_agent: String,
}

/// One version of an object, as [`Bucket::versions`] lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub key: String,
    pub version_id: String,
    pub size: u64,
    /// A delete marker, not data.
    pub delete_marker: bool,
}

/// Why a request failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// No answer: the connection, TLS or a timeout.
    Transport(String),
    /// S3 answered with an error status, its code and message.
    Status {
        status: u16,
        code: String,
        message: String,
    },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(e) => f.write_str(e),
            Self::Status {
                status,
                code,
                message,
            } => {
                write!(f, "the bucket answered {status}")?;
                if !code.is_empty() {
                    write!(f, " {code}")?;
                }
                if !message.is_empty() {
                    write!(f, ": {message}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// A conditional put's refusal: the key already holds an object (412 `PreconditionFailed`).
    pub fn exists(&self) -> bool {
        matches!(self, Self::Status { status: 412, .. })
    }
}

/// Whether `text` holds only what a key or a bucket path may: unreserved characters and `/`.
pub fn plain_path(text: &str) -> bool {
    text.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._~/".contains(&b))
}

/// RFC 3986 percent-encoding as SigV4 asks: everything but unreserved characters, and `/` too.
pub fn uri_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A query string in SigV4's canonical form: each name and value encoded, sorted by name.
pub fn canonical_query(params: &[(&str, &str)]) -> String {
    let mut pairs: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| (uri_encode(k), uri_encode(v)))
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// SHA-256 of `bytes`, in lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&salsa_rec::sha256(bytes))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data)
        .as_ref()
        .to_vec()
}

/// What SigV4 signs of a request.
pub struct ToSign<'a> {
    pub method: &'a str,
    /// The canonical URI: the path, as sent.
    pub path: &'a str,
    /// The canonical query string, as sent.
    pub query: &'a str,
    /// Every header signed, names in lowercase: `host`, `x-amz-content-sha256`, `x-amz-date` and
    /// the rest.
    pub headers: &'a [(String, String)],
    /// The payload's SHA-256, in hex.
    pub payload_sha256: &'a str,
    /// `YYYYMMDDTHHMMSSZ`.
    pub amz_date: &'a str,
    pub region: &'a str,
}

/// The `Authorization` header that signs `req` with `credentials` (AWS Signature Version 4, for
/// the service `s3`).
pub fn authorization(req: &ToSign<'_>, credentials: &Credentials) -> String {
    let mut headers: Vec<(String, String)> = req
        .headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    headers.sort();
    let canonical_headers: String = headers.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed_headers = headers
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let canonical_request = format!(
        "{}\n{}\n{}\n{canonical_headers}\n{signed_headers}\n{}",
        req.method, req.path, req.query, req.payload_sha256
    );
    let date = &req.amz_date[..8];
    let scope = format!("{date}/{}/s3/aws4_request", req.region);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{scope}\n{}",
        req.amz_date,
        sha256_hex(canonical_request.as_bytes())
    );
    let mut secret = Zeroizing::new(b"AWS4".to_vec());
    secret.extend_from_slice(&credentials.secret);
    let mut key = Zeroizing::new(hmac_sha256(&secret, date.as_bytes()));
    for part in [req.region.as_bytes(), b"s3", b"aws4_request"] {
        key = Zeroizing::new(hmac_sha256(&key, part));
    }
    let signature = hex(&hmac_sha256(&key, string_to_sign.as_bytes()));
    format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, \
         Signature={signature}",
        credentials.access_key_id
    )
}

/// Unix seconds as SigV4's `x-amz-date`: `YYYYMMDDTHHMMSSZ`.
pub fn amz_date(unix_s: i64) -> String {
    salsa_ipc::time::rfc3339(unix_s).replace(['-', ':'], "")
}

/// The text of the first `<name>…</name>` in `xml`, its entities undone.
pub fn xml_text(xml: &str, name: &str) -> Option<String> {
    xml_blocks(xml, name).next().map(unescape)
}

/// The inside of each `<name>…</name>` in `xml`, in order.
pub fn xml_blocks<'a>(xml: &'a str, name: &str) -> impl Iterator<Item = &'a str> + 'a {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    let mut rest = xml;
    std::iter::from_fn(move || {
        let start = rest.find(&open)? + open.len();
        let len = rest[start..].find(&close)?;
        let inner = &rest[start..start + len];
        rest = &rest[start + len + close.len()..];
        Some(inner)
    })
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

impl Bucket {
    /// The bucket at `url` (`https`, with a path of unreserved characters), in `region`, trusting
    /// the web PKI's roots and `extra_roots`.
    pub fn new(
        url: &url::Url,
        region: &str,
        credentials: Credentials,
        extra_roots: &[CertificateDer<'static>],
        version: &str,
    ) -> anyhow::Result<Self> {
        if url.scheme() != "https" {
            anyhow::bail!("{url} isn't an https URL");
        }
        let (host, server_name) = match url.host() {
            Some(url::Host::Domain(d)) => (d.to_owned(), ServerName::try_from(d.to_owned())?),
            Some(url::Host::Ipv4(ip)) => {
                (ip.to_string(), ServerName::from(std::net::IpAddr::V4(ip)))
            }
            Some(url::Host::Ipv6(ip)) => {
                (ip.to_string(), ServerName::from(std::net::IpAddr::V6(ip)))
            }
            None => anyhow::bail!("{url} has no host"),
        };
        let port = url.port_or_known_default().unwrap_or(443);
        let authority = match url.port() {
            Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        let mut path = url.path().to_owned();
        if !path.ends_with('/') {
            path.push('/');
        }
        if !plain_path(&path) {
            anyhow::bail!("{url}'s path may hold only letters, digits, -._~ and /");
        }
        Ok(Self {
            host,
            port,
            server_name,
            authority,
            path,
            region: region.to_owned(),
            credentials,
            tls: salsa_control::oidc::http::tls_connector(extra_roots)?,
            user_agent: format!("salsa/{version}"),
        })
    }

    /// Puts `body` as `key`, under Object Lock in compliance mode until Unix second
    /// `retain_until`, unless the key already holds an object ([`Error::exists`]).
    pub async fn put_locked(
        &self,
        key: &str,
        body: Vec<u8>,
        retain_until: i64,
    ) -> Result<(), Error> {
        let digest = salsa_rec::sha256(&body);
        let headers = vec![
            ("if-none-match".to_owned(), "*".to_owned()),
            (
                "x-amz-checksum-sha256".to_owned(),
                base64::engine::general_purpose::STANDARD.encode(digest),
            ),
            ("x-amz-object-lock-mode".to_owned(), "COMPLIANCE".to_owned()),
            (
                "x-amz-object-lock-retain-until-date".to_owned(),
                salsa_ipc::time::rfc3339(retain_until),
            ),
            (
                "x-amz-sdk-checksum-algorithm".to_owned(),
                "SHA256".to_owned(),
            ),
        ];
        let timeout = REQUEST_TIMEOUT + PER_MIB * (body.len() / (1024 * 1024)) as u32;
        self.send("PUT", key, &[], headers, body, &hex(&digest), timeout)
            .await
            .map(drop)
    }

    /// The object `key`: its version `version_id`, or its newest.
    pub async fn get(&self, key: &str, version_id: Option<&str>) -> Result<Vec<u8>, Error> {
        let query: Vec<(&str, &str)> = version_id.map(|v| ("versionId", v)).into_iter().collect();
        let timeout = REQUEST_TIMEOUT + PER_MIB * 128;
        self.send(
            "GET",
            key,
            &query,
            Vec::new(),
            Vec::new(),
            EMPTY_SHA256,
            timeout,
        )
        .await
    }

    /// Every version of every object whose key starts with `prefix` (delete markers too), in the
    /// bucket's order: by key, and each key's newest first.
    pub async fn versions(&self, prefix: &str) -> Result<Vec<Version>, Error> {
        let mut out = Vec::new();
        let (mut key_marker, mut version_marker) = (None::<String>, None::<String>);
        loop {
            let mut query = vec![("versions", ""), ("prefix", prefix)];
            if let Some(k) = &key_marker {
                query.push(("key-marker", k));
            }
            if let Some(v) = &version_marker {
                query.push(("version-id-marker", v));
            }
            let body = self
                .send(
                    "GET",
                    "",
                    &query,
                    Vec::new(),
                    Vec::new(),
                    EMPTY_SHA256,
                    REQUEST_TIMEOUT,
                )
                .await?;
            let xml = String::from_utf8_lossy(&body);
            out.extend(parse_versions(&xml));
            if xml_text(&xml, "IsTruncated").as_deref() != Some("true") {
                return Ok(out);
            }
            key_marker = xml_text(&xml, "NextKeyMarker");
            version_marker = xml_text(&xml, "NextVersionIdMarker");
            if key_marker.is_none() {
                return Err(Error::Transport(
                    "the bucket's list of versions is cut short with no marker to go on from"
                        .into(),
                ));
            }
        }
    }

    /// Whether the bucket has Object Lock enabled.
    pub async fn object_lock(&self) -> Result<bool, Error> {
        match self
            .send(
                "GET",
                "",
                &[("object-lock", "")],
                Vec::new(),
                Vec::new(),
                EMPTY_SHA256,
                REQUEST_TIMEOUT,
            )
            .await
        {
            Ok(body) => Ok(
                xml_text(&String::from_utf8_lossy(&body), "ObjectLockEnabled").as_deref()
                    == Some("Enabled"),
            ),
            Err(Error::Status { code, .. }) if code == "ObjectLockConfigurationNotFoundError" => {
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn send(
        &self,
        method: &str,
        key: &str,
        query: &[(&str, &str)],
        mut headers: Vec<(String, String)>,
        body: Vec<u8>,
        payload_sha256: &str,
        timeout: Duration,
    ) -> Result<Vec<u8>, Error> {
        debug_assert!(plain_path(key));
        let path = format!("{}{key}", self.path);
        let query = canonical_query(query);
        let date = amz_date(salsa_control::store::now());
        headers.push(("host".to_owned(), self.authority.clone()));
        headers.push(("x-amz-content-sha256".to_owned(), payload_sha256.to_owned()));
        headers.push(("x-amz-date".to_owned(), date.clone()));
        let auth = authorization(
            &ToSign {
                method,
                path: &path,
                query: &query,
                headers: &headers,
                payload_sha256,
                amz_date: &date,
                region: &self.region,
            },
            &self.credentials,
        );
        headers.push(("authorization".to_owned(), auth));
        let uri = if query.is_empty() {
            path
        } else {
            format!("{path}?{query}")
        };
        let exchange = self.exchange(method, uri, headers, body);
        let (status, body) = match tokio::time::timeout(timeout, exchange).await {
            Ok(result) => result?,
            Err(_) => {
                return Err(Error::Transport(format!(
                    "no answer from {}:{} within {} s",
                    self.host,
                    self.port,
                    timeout.as_secs()
                )));
            }
        };
        if (200..300).contains(&status) {
            return Ok(body);
        }
        let xml = String::from_utf8_lossy(&body);
        Err(Error::Status {
            status,
            code: xml_text(&xml, "Code").unwrap_or_default(),
            message: xml_text(&xml, "Message").unwrap_or_default(),
        })
    }

    async fn exchange(
        &self,
        method: &str,
        uri: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Result<(u16, Vec<u8>), Error> {
        let (host, port) = (&self.host, self.port);
        let t = |e: String| Error::Transport(e);
        let tcp = tokio::net::TcpStream::connect((host.as_str(), port))
            .await
            .map_err(|e| t(format!("connecting to {host}:{port}: {e}")))?;
        let _ = tcp.set_nodelay(true);
        let tls = self
            .tls
            .connect(self.server_name.clone(), tcp)
            .await
            .map_err(|e| t(format!("TLS with {host}:{port}: {e}")))?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|e| t(format!("HTTP with {host}:{port}: {e}")))?;
        let conn = tokio::spawn(async move {
            let _ = conn.await;
        });
        let mut builder = hyper::Request::builder()
            .method(method)
            .uri(uri)
            .header(hyper::header::USER_AGENT, &self.user_agent);
        for (k, v) in &headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        let req = builder
            .body(Full::new(Bytes::from(body)))
            .map_err(|e| t(e.to_string()))?;
        let response = sender
            .send_request(req)
            .await
            .map_err(|e| t(format!("HTTP with {host}:{port}: {e}")))?;
        let status = response.status().as_u16();
        let body = Limited::new(response.into_body(), MAX_BODY)
            .collect()
            .await
            .map_err(|e| t(format!("reading the answer from {host}:{port}: {e}")))?
            .to_bytes();
        conn.abort();
        Ok((status, body.to_vec()))
    }
}

/// The versions and delete markers of a `ListVersionsResult`, in its order.
pub fn parse_versions(xml: &str) -> Vec<Version> {
    // Versions and delete markers interleave in key order: walk the document, taking each block
    // where it starts.
    let mut out = Vec::new();
    let mut rest = xml;
    loop {
        let v = rest.find("<Version>");
        let d = rest.find("<DeleteMarker>");
        let (at, name, marker) = match (v, d) {
            (Some(v), Some(d)) if d < v => (d, "DeleteMarker", true),
            (Some(v), _) => (v, "Version", false),
            (None, Some(d)) => (d, "DeleteMarker", true),
            (None, None) => return out,
        };
        let Some(inner) = xml_blocks(&rest[at..], name).next() else {
            return out;
        };
        out.push(Version {
            key: xml_text(inner, "Key").unwrap_or_default(),
            version_id: xml_text(inner, "VersionId").unwrap_or_default(),
            size: xml_text(inner, "Size")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
            delete_marker: marker,
        });
        let end = at + name.len() + 2 + inner.len() + name.len() + 3;
        rest = &rest[end..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Credentials {
        Credentials {
            access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
            secret: Zeroizing::new(b"wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".to_vec()),
        }
    }

    /// AWS's published examples of Signature Version 4 for S3 ("Signature Calculations for the
    /// Authorization Header"): a GET of an object with a range, and a GET of a bucket's list.
    #[test]
    fn signatures_match_aws_examples() {
        let get = authorization(
            &ToSign {
                method: "GET",
                path: "/test.txt",
                query: "",
                headers: &[
                    ("Host".into(), "examplebucket.s3.amazonaws.com".into()),
                    ("Range".into(), "bytes=0-9".into()),
                    ("x-amz-content-sha256".into(), EMPTY_SHA256.into()),
                    ("x-amz-date".into(), "20130524T000000Z".into()),
                ],
                payload_sha256: EMPTY_SHA256,
                amz_date: "20130524T000000Z",
                region: "us-east-1",
            },
            &example(),
        );
        assert_eq!(
            get,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
        let list = authorization(
            &ToSign {
                method: "GET",
                path: "/",
                query: &canonical_query(&[("prefix", "J"), ("max-keys", "2")]),
                headers: &[
                    ("host".into(), "examplebucket.s3.amazonaws.com".into()),
                    ("x-amz-content-sha256".into(), EMPTY_SHA256.into()),
                    ("x-amz-date".into(), "20130524T000000Z".into()),
                ],
                payload_sha256: EMPTY_SHA256,
                amz_date: "20130524T000000Z",
                region: "us-east-1",
            },
            &example(),
        );
        assert!(
            list.ends_with(
                "Signature=34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"
            ),
            "{list}"
        );
    }

    #[test]
    fn queries_and_dates_are_canonical() {
        assert_eq!(
            canonical_query(&[("versions", ""), ("prefix", "a/b c"), ("key-marker", "x")]),
            "key-marker=x&prefix=a%2Fb%20c&versions="
        );
        assert_eq!(amz_date(1_369_353_600), "20130524T000000Z");
        assert!(plain_path("salsa/recordings/s-0a/00000000000000000000"));
        assert!(!plain_path("a b") && !plain_path("a?b") && !plain_path("a%2F"));
    }

    #[test]
    fn version_lists_parse_in_order() {
        let xml = "<?xml version=\"1.0\"?><ListVersionsResult><IsTruncated>false</IsTruncated>\
            <Version><Key>r/a</Key><VersionId>v2</VersionId><IsLatest>true</IsLatest>\
            <Size>10</Size></Version>\
            <DeleteMarker><Key>r/b</Key><VersionId>m1</VersionId></DeleteMarker>\
            <Version><Key>r/b</Key><VersionId>v&amp;1</VersionId><Size>7</Size></Version>\
            </ListVersionsResult>";
        let v = parse_versions(xml);
        let short: Vec<_> = v
            .iter()
            .map(|v| {
                (
                    v.key.as_str(),
                    v.version_id.as_str(),
                    v.size,
                    v.delete_marker,
                )
            })
            .collect();
        assert_eq!(
            short,
            [
                ("r/a", "v2", 10, false),
                ("r/b", "m1", 0, true),
                ("r/b", "v&1", 7, false)
            ]
        );
        assert_eq!(xml_text(xml, "IsTruncated").as_deref(), Some("false"));
    }
}
