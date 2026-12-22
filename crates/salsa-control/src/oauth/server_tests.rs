//! The authorization server's pieces: the store's clients, grants and refresh tokens,
//! CIMD rules, redirect URIs, codes and client tokens.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use crate::db::Connection;
use serde_json::{Value, json};

use super::cimd::{self, Document};
use super::client_token::{self, ClientTokens, Reason, Subject};
use super::clients::{Assurance, ClientKind, Revocation};
use super::code::{self, Binding, Codes, Redemption};
use super::refresh::{self, REFRESH_TOKEN_TTL_S};
use super::*;
use crate::Store;
use crate::store::DB_FILE;
use crate::users::Identity;

pub(super) const T0: i64 = 1_793_744_100;
pub(super) const RES: &str = "https://salsa.example/mcp";

pub(super) struct FakeClock(AtomicI64);

impl Clock for FakeClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl FakeClock {
    pub(super) fn at(now: i64) -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(now)))
    }

    pub(super) fn set(&self, now: i64) {
        self.0.store(now, Ordering::SeqCst);
    }
}

pub(super) fn user(store: &mut Store, sub: &str) -> String {
    store
        .upsert_user(
            &Identity {
                issuer: "https://idp.example".into(),
                subject: sub.into(),
                email: Some(format!("{sub}@example.test")),
                email_verified: true,
                name: None,
            },
            T0,
        )
        .unwrap()
}

pub(super) fn count(store: &Store, table: &str) -> i64 {
    store
        .conn
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

pub(super) fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn oauth_store_holds_clients_grants_and_refresh_tokens() {
    let dir = tempfile::tempdir().unwrap();

    // An empty database becomes version 11 with the three tables, empty.
    let state = dir.path().join("state");
    let mut store = Store::open(&state).unwrap().audited_as("cli:1000".into());
    assert_eq!(store.version().unwrap(), crate::store::SCHEMA_VERSION);
    for table in ["oauth_clients", "oauth_grants", "oauth_refresh_tokens"] {
        assert_eq!(count(&store, table), 0, "{table}");
    }

    // A version 6 database with a user, a target and an audit entry becomes version 11, its rows
    // kept.
    let v6 = dir.path().join("v6");
    {
        std::fs::create_dir_all(&v6).unwrap();
        let conn = Connection::open(v6.join(DB_FILE)).unwrap();
        crate::store::sqlite_at(&conn, 6);
        conn.execute_batch(
            "INSERT INTO users (id, issuer, subject, email, email_verified, name, created_at, \
               last_login_at) VALUES ('u-1', 'https://idp.example', 's', 'old@example.test', 1, \
               NULL, 1, 1);
             INSERT INTO audit VALUES (1, '{}', zeroblob(32));",
        )
        .unwrap();
    }
    assert_version_and_rows(&v6);

    // Clients: add, list sorted by client_id with their grants, the redirect URIs in order.
    let uris = strings(&["https://app-a.example/cb", "http://127.0.0.1/callback"]);
    let a = store.add_client("app-a", "App A", &uris, T0).unwrap();
    assert!(crate::is_id(&a, "mc-"), "{a}");
    let b = store
        .add_client(
            "app-b",
            "app-b",
            &strings(&["https://b.example/cb"]),
            T0 + 1,
        )
        .unwrap();
    assert_ne!(a, b);
    let e = store.add_client("app-a", "Again", &uris, T0).unwrap_err();
    assert_eq!(e.to_string(), "a client app-a exists; remove it first");
    let listed = store.list_clients().unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|(c, g)| (c.client_id.as_str(), c.id.as_str(), *g))
            .collect::<Vec<_>>(),
        [("app-a", a.as_str(), 0), ("app-b", b.as_str(), 0)]
    );
    let app_a = store.client("app-a").unwrap().unwrap();
    assert_eq!(
        (
            app_a.kind,
            app_a.name.as_str(),
            &app_a.redirect_uris,
            app_a.refresh,
            app_a.created_at
        ),
        (ClientKind::Registered, "App A", &uris, true, T0)
    );
    assert_eq!(store.client("nobody").unwrap(), None);

    // A CIMD client's row: made at its first consent, its name and refresh flag updated later.
    let url = "https://claude.ai/oauth/claude-code-client-metadata";
    let c = store
        .upsert_cimd_client(url, "Claude Code", false, T0)
        .unwrap();
    let again = store
        .upsert_cimd_client(url, "Claude Code 2", true, T0 + 5)
        .unwrap();
    assert_eq!(c, again);
    let cimd = store.client(url).unwrap().unwrap();
    assert_eq!(
        (
            cimd.kind,
            cimd.name.as_str(),
            cimd.redirect_uris.len(),
            cimd.refresh,
            cimd.created_at,
            cimd.updated_at
        ),
        (ClientKind::Cimd, "Claude Code 2", 0, true, T0, T0 + 5)
    );

    // One grant per (user, client): a second allow keeps it, with the latest assurance.
    let alice = user(&mut store, "alice");
    let bob = user(&mut store, "bob");
    let (g1, new) = store
        .consent(&alice, &a, Assurance::Loopback, None, T0 + 10)
        .unwrap();
    assert!(new);
    assert!(crate::is_id(&g1.id, "g-"), "{}", g1.id);
    assert_eq!(g1.principal(), format!("{a}/for:{alice}"));
    let (g1b, new) = store
        .consent(&alice, &a, Assurance::Registered, None, T0 + 11)
        .unwrap();
    assert!(!new);
    assert_eq!(g1b.id, g1.id);
    assert_eq!(g1b.assurance, Assurance::Registered);
    let (g2, _) = store
        .consent(&alice, &c, Assurance::Cimd, None, T0 + 12)
        .unwrap();
    let (g3, _) = store
        .consent(&bob, &a, Assurance::Loopback, None, T0 + 13)
        .unwrap();
    assert_eq!(count(&store, "oauth_grants"), 3);
    // The grants API's list: the caller's, newest first.
    let mine = store.user_grants(&alice).unwrap();
    assert_eq!(
        mine.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
        [g2.id.as_str(), g1.id.as_str()]
    );
    assert_eq!(
        (
            mine[0].client_id.as_str(),
            mine[0].kind,
            mine[0].last_used_at
        ),
        (url, ClientKind::Cimd, None)
    );
    store
        .touch_grant(&g1.id, Assurance::Loopback, T0 + 20)
        .unwrap();
    let g = store.grant_of(&alice, &a).unwrap().unwrap();
    assert_eq!(
        (g.last_used_at, g.assurance),
        (Some(T0 + 20), Assurance::Loopback)
    );
    // A grant is live only for its user and client.
    assert!(store.live_grant(&g1.id, &alice, &a).unwrap().is_some());
    assert!(store.live_grant(&g1.id, &bob, &a).unwrap().is_none());
    assert!(store.live_grant(&g1.id, &alice, &c).unwrap().is_none());
    assert_eq!(store.list_clients().unwrap()[0].1, 2);

    // Refresh tokens are stored only as their SHA-256.
    let r1 = store
        .issue_refresh_token(&g1.id, Assurance::Loopback, T0 + 20)
        .unwrap();
    let r3 = store
        .issue_refresh_token(&g3.id, Assurance::Loopback, T0 + 20)
        .unwrap();
    let r2 = store
        .issue_refresh_token(&g2.id, Assurance::Cimd, T0 + 20)
        .unwrap();
    assert_eq!(r1.len(), 43);
    let stored: Vec<Vec<u8>> = store
        .conn
        .prepare("SELECT token_sha256 FROM oauth_refresh_tokens")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<crate::db::Result<_>>()
        .unwrap();
    assert_eq!(stored.len(), 3);
    assert!(stored.iter().all(|h| h.len() == 32));
    use sha2::Digest;
    assert!(stored.contains(&sha2::Sha256::digest(r1.as_bytes()).to_vec()));
    let dump = match store.backend() {
        crate::db::Backend::Sqlite => format!("{:?}", std::fs::read(state.join(DB_FILE)).unwrap()),
        // No file to read: every row of the tables a token could be in, as text.
        crate::db::Backend::Postgres => [
            "oauth_refresh_tokens",
            "oauth_grants",
            "oauth_clients",
            "audit",
        ]
        .iter()
        .flat_map(|table| {
            store
                .conn
                .prepare(&format!("SELECT CAST(t AS TEXT) FROM {table} t"))
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<crate::db::Result<Vec<_>>>()
                .unwrap()
        })
        .collect(),
    };
    for token in [&r1, &r2, &r3] {
        assert!(!dump.contains(token.as_str()));
    }

    // Revoking a grant by its user: theirs only, its refresh tokens go, and it is audited.
    assert_eq!(
        store
            .revoke_grant(&g1.id, Some(&bob), Revocation::User, T0 + 30)
            .unwrap(),
        None
    );
    let revoked = store
        .revoke_grant(&g2.id, Some(&alice), Revocation::User, T0 + 30)
        .unwrap()
        .unwrap();
    assert_eq!(revoked.client_id, url);
    assert_eq!(count(&store, "oauth_refresh_tokens"), 2);
    let entries = store.audit_entries(0).unwrap();
    let last = entries.last().unwrap();
    assert_eq!(
        (
            last.action.as_str(),
            last.actor.as_str(),
            last.subject.as_str()
        ),
        ("consent.revoked", alice.as_str(), g2.id.as_str())
    );
    assert_eq!(
        last.detail,
        json!({"client": c, "client_id": url, "reason": "user"})
    );

    // Removing a client cascades to its grants and their refresh tokens.
    assert_eq!(store.remove_client("app-a", T0 + 40).unwrap(), Some(2));
    assert_eq!(store.remove_client("app-a", T0 + 40).unwrap(), None);
    assert_eq!(count(&store, "oauth_grants"), 0);
    assert_eq!(count(&store, "oauth_refresh_tokens"), 0);
    let actions: Vec<(String, String, Value)> = store
        .audit_entries(0)
        .unwrap()
        .into_iter()
        .map(|e| (e.action, e.actor, e.detail))
        .collect();
    assert!(actions.contains(&(
        "client.added".into(),
        "cli:1000".into(),
        json!({"client_id": "app-a", "name": "App A", "redirect_uris": uris})
    )));
    assert!(actions.contains(&(
        "client.removed".into(),
        "cli:1000".into(),
        json!({"client_id": "app-a", "grants": 2})
    )));
    assert!(actions.contains(&(
        "consent.granted".into(),
        alice.clone(),
        json!({"client": a, "client_id": "app-a", "assurance": "loopback"})
    )));

    // Removing a user cascades too.
    let (g4, _) = store
        .consent(&bob, &b, Assurance::Registered, None, T0 + 50)
        .unwrap();
    store
        .issue_refresh_token(&g4.id, Assurance::Registered, T0 + 50)
        .unwrap();
    store
        .conn
        .execute("DELETE FROM users WHERE id = ?1", [&bob])
        .unwrap();
    assert_eq!(count(&store, "oauth_grants"), 0);
    assert_eq!(count(&store, "oauth_refresh_tokens"), 0);
    assert_eq!(store.list_clients().unwrap().len(), 2);
}

fn assert_version_and_rows(dir: &Path) {
    let store = Store::open(dir).unwrap();
    assert_eq!(store.version().unwrap(), crate::store::SCHEMA_VERSION);
    assert_eq!(
        (count(&store, "users"), count(&store, "audit")),
        (1, 1),
        "the rows are kept"
    );
    assert_eq!(count(&store, "oauth_clients"), 0);
}

/// Claude Code's and claude.ai's documents.
fn claude_code() -> Value {
    json!({"client_id": "https://claude.ai/oauth/claude-code-client-metadata",
        "client_name": "Claude Code", "client_uri": "https://claude.ai",
        "redirect_uris": ["http://localhost/callback", "http://127.0.0.1/callback"],
        "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
        "token_endpoint_auth_method": "none"})
}

fn claude_ai() -> Value {
    json!({"client_id": "https://claude.ai/oauth/mcp-oauth-client-metadata", "client_name": "Claude",
        "redirect_uris": ["https://claude.ai/api/mcp/auth_callback"],
        "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
        "token_endpoint_auth_method": "none"})
}

#[test]
fn client_metadata_documents_are_checked() {
    // The client IDs.
    for good in [
        "https://claude.ai/oauth/claude-code-client-metadata",
        "https://claude.ai/oauth/mcp-oauth-client-metadata",
        "https://good.test:8446/good.json",
        "https://11.0.0.1:8446/c.json",
        "https://[2001:db8::5]:8446/c.json",
        "https://doc.test/a/b/",
    ] {
        assert!(cimd::check_client_id(good).is_ok(), "{good}");
    }
    let long = format!("https://doc.test/{}", "a".repeat(496));
    assert_eq!(long.len(), 513);
    for (bad, why) in [
        ("http://doc.test/c.json", "isn't an https URL"),
        ("https://doc.test", "isn't in its normal form"),
        ("https://doc.test/", "has no path"),
        ("https://doc.test/c.json#f", "has a query or a fragment"),
        ("https://doc.test/c.json?x=1", "has a query or a fragment"),
        ("https://u:p@doc.test/c.json", "has userinfo"),
        ("https://u@doc.test/c.json", "has userinfo"),
        ("https://doc.test/a/../c.json", "isn't in its normal form"),
        ("https://doc.test/a/./c.json", "isn't in its normal form"),
        (
            "https://doc.test/a/%2e%2e/c.json",
            "isn't in its normal form",
        ),
        ("https://doc.test/a/%2E/c.json", "isn't in its normal form"),
        ("https://doc.test/a/.%2E/c.json", "isn't in its normal form"),
        ("https://DOC.test/c.json", "isn't in its normal form"),
        ("HTTPS://doc.test/c.json", "isn't in its normal form"),
        ("https://doc.test:443/c.json", "isn't in its normal form"),
        ("not a url", "isn't a URL"),
        ("app-a", "isn't a URL"),
        (long.as_str(), "is longer than 512 bytes"),
    ] {
        let e = cimd::check_client_id(bad).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }

    // The documents: Claude Code's and claude.ai's are accepted.
    let check = |doc: &Value| {
        cimd::check_document(
            doc["client_id"]
                .as_str()
                .unwrap_or("https://doc.test/c.json"),
            doc.to_string().as_bytes(),
        )
    };
    assert_eq!(
        check(&claude_code()),
        Ok(Document {
            client_name: "Claude Code".into(),
            redirect_uris: strings(&["http://localhost/callback", "http://127.0.0.1/callback"]),
            refresh: true,
        })
    );
    assert_eq!(check(&claude_ai()).unwrap().client_name, "Claude");
    // The least document: no grant_types means no refresh tokens. Unknown members are ignored.
    let least = json!({"client_id": "https://doc.test/c.json", "client_name": "X",
        "redirect_uris": ["https://app.doc.test/cb"], "logo_uri": "https://doc.test/logo.png",
        "jwks_uri": "https://doc.test/jwks.json"});
    assert!(!check(&least).unwrap().refresh);

    let with = |key: &str, value: Value| {
        let mut doc = claude_code();
        doc[key] = value;
        doc
    };
    let without = |key: &str| {
        let mut doc = claude_code();
        doc.as_object_mut().unwrap().remove(key);
        doc
    };
    let url = "https://claude.ai/oauth/claude-code-client-metadata";
    for (doc, why) in [
        (
            with("client_id", json!("https://claude.ai/other")),
            "client_id",
        ),
        (without("client_id"), "client_id"),
        (without("client_name"), "client_name"),
        (with("client_name", json!("")), "client_name"),
        (with("client_name", json!("a".repeat(101))), "client_name"),
        (with("client_name", json!("Bad\u{7}Name")), "client_name"),
        (with("client_name", json!(7)), "client_name"),
        (with("redirect_uris", json!([])), "redirect_uris"),
        (without("redirect_uris"), "redirect_uris"),
        (
            with(
                "redirect_uris",
                json!(
                    (0..11)
                        .map(|i| format!("https://a.example/{i}"))
                        .collect::<Vec<_>>()
                ),
            ),
            "redirect_uris",
        ),
        (
            with("redirect_uris", json!(["http://example.com/cb"])),
            "redirect_uris",
        ),
        (with("redirect_uris", json!([7])), "redirect_uris"),
        (
            with("token_endpoint_auth_method", json!("private_key_jwt")),
            "token_endpoint_auth_method",
        ),
        (
            with("token_endpoint_auth_method", json!("client_secret_basic")),
            "token_endpoint_auth_method",
        ),
        (with("client_secret", json!("s")), "client_secret"),
        (with("client_secret_expires_at", json!(0)), "client_secret"),
        (
            with("grant_types", json!(["client_credentials"])),
            "grant_types",
        ),
        (
            with("grant_types", json!("authorization_code")),
            "grant_types",
        ),
        (with("response_types", json!(["token"])), "response_types"),
        (with("response_types", json!([1])), "response_types"),
    ] {
        let e = cimd::check_document(url, doc.to_string().as_bytes()).unwrap_err();
        assert!(e.contains(why), "{why}: {e}");
    }
    for body in [&b"[]"[..], b"not json", b"", b"\"x\""] {
        assert_eq!(
            cimd::check_document(url, body).unwrap_err(),
            "the document isn't one JSON object"
        );
    }
}

#[test]
fn redirect_uris_match_exactly_or_by_loopback_port() {
    // The shapes.
    for good in [
        "https://claude.ai/api/mcp/auth_callback",
        "https://app.example:8443/cb?x=1",
        "http://localhost/callback",
        "http://127.0.0.1:60074/callback",
        "http://[::1]:9/cb",
    ] {
        assert!(cimd::check_redirect_uri(good, 512).is_ok(), "{good}");
    }
    for bad in [
        "http://example.com/cb",
        "http://127.0.0.2/cb",
        "ftp://example.com/cb",
        "https://example.com/cb#f",
        "https://example.com/cb#",
        "https://u@example.com/cb",
        "https://u:p@example.com/cb",
        "/relative/cb",
        "javascript:alert(1)",
        "",
    ] {
        assert!(cimd::check_redirect_uri(bad, 512).is_err(), "{bad}");
    }
    let long = format!("https://example.com/{}", "a".repeat(493));
    assert_eq!(long.len(), 513);
    assert!(cimd::check_redirect_uri(&long, 512).is_err());
    assert!(cimd::check_redirect_uri(&long, 1024).is_ok());

    // Exact matching.
    let m = cimd::redirect_matches;
    assert!(m(
        "https://claude.ai/api/mcp/auth_callback",
        "https://claude.ai/api/mcp/auth_callback"
    ));
    assert!(m(
        "http://127.0.0.1:9/callback",
        "http://127.0.0.1:9/callback"
    ));
    // A loopback one matches with any port in the request, whether or not it has one.
    assert!(m(
        "http://localhost/callback",
        "http://localhost:60074/callback"
    ));
    assert!(m(
        "http://127.0.0.1/callback",
        "http://127.0.0.1:43210/callback"
    ));
    assert!(m(
        "http://127.0.0.1:9/callback",
        "http://127.0.0.1:43210/callback"
    ));
    assert!(m("http://[::1]/cb", "http://[::1]:5/cb"));
    assert!(m("http://localhost/cb?x=1", "http://localhost:5/cb?x=1"));
    // https never matches by port.
    assert!(!m("https://app.example/cb", "https://app.example:8443/cb"));
    assert!(!m("https://localhost/cb", "https://localhost:5/cb"));
    // Another path, query, host or scheme doesn't match.
    for other in [
        "http://localhost:5/other",
        "http://localhost:5/callback/",
        "http://localhost:5/callback?x=1",
        "http://127.0.0.1:5/callback",
        "https://localhost:5/callback",
        "http://localhost.evil:5/callback",
        "http://localhost:5/callback#f",
        "http://u@localhost:5/callback",
    ] {
        assert!(!m("http://localhost/callback", other), "{other}");
    }
    assert!(!m("http://localhost/cb?x=1", "http://localhost:5/cb?x=2"));
    assert!(!m("https://app.example/cb", "https://app.example/cb/"));
    assert!(!m("https://app.example/cb", "https://evil.example/cb"));

    // What the consent page shows, and the resource.
    let host = |u: &str| cimd::redirect_host(&url::Url::parse(u).unwrap());
    assert_eq!(host("http://127.0.0.1:43210/callback"), "127.0.0.1:43210");
    assert_eq!(host("https://app-b.example/cb"), "app-b.example");
    assert_eq!(host("https://app-b.example:8443/cb"), "app-b.example:8443");
    assert_eq!(host("http://[::1]:9/cb"), "[::1]:9");
    assert!(cimd::same_resource(RES, RES));
    assert!(cimd::same_resource("HTTPS://SALSA.EXAMPLE/mcp", RES));
    assert!(cimd::same_resource("https://salsa.example:443/mcp", RES));
    assert!(!cimd::same_resource("https://salsa.example/mcp/", RES));
    assert!(!cimd::same_resource("https://salsa.example/MCP", RES));
    assert!(!cimd::same_resource("https://other.example/mcp", RES));
    assert!(!cimd::same_resource("not a url", RES));
}

/// RFC 7636 Appendix B's verifier and challenge.
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

fn binding() -> Binding {
    Binding {
        subject: Subject {
            user: "u-0123456789abcdef01234567".into(),
            client_id: "app-a".into(),
            client: "mc-0123456789abcdef01234567".into(),
            grant: "g-0123456789abcdef01234567".into(),
            assurance: Assurance::Loopback,
        },
        redirect_uri: "http://127.0.0.1:43210/callback".into(),
        challenge: CHALLENGE.into(),
        resource: RES.into(),
        refresh: true,
    }
}

fn sent<'a>() -> Redemption<'a> {
    Redemption {
        client_id: "app-a",
        redirect_uri: "http://127.0.0.1:43210/callback",
        verifier: VERIFIER,
        resource: Some(RES),
    }
}

#[test]
fn authorization_codes_are_single_use_and_bound() {
    assert_eq!(crate::oidc::pkce_challenge(VERIFIER), CHALLENGE);
    assert!(code::valid_pkce(VERIFIER));
    for bad in ["short", &"a".repeat(129), &format!("{}+", &VERIFIER[..43])] {
        assert!(!code::valid_pkce(bad), "{bad}");
    }
    assert!(code::valid_pkce(&"a".repeat(128)));

    let clock = FakeClock::at(T0);
    let codes = Codes::new(clock.clone());

    // A code: 43 characters, works once; a second use is a replay naming its grant.
    let c = codes.issue(binding()).unwrap();
    assert_eq!(c.len(), 43);
    let redeemed = codes.redeem(&c, &sent()).ok().unwrap();
    assert_eq!(redeemed.subject.grant, binding().subject.grant);
    assert_eq!(
        codes.redeem(&c, &sent()).err(),
        Some(code::Refused::Replayed {
            grant: binding().subject.grant
        })
    );
    // An absent resource means the cell's; an uppercase host matches.
    let c = codes.issue(binding()).unwrap();
    let no_resource = Redemption {
        resource: None,
        ..sent()
    };
    assert!(codes.redeem(&c, &no_resource).is_ok());
    let c = codes.issue(binding()).unwrap();
    let upper = Redemption {
        resource: Some("HTTPS://SALSA.EXAMPLE/mcp"),
        ..sent()
    };
    assert!(codes.redeem(&c, &upper).is_ok());

    // Unknown codes.
    assert_eq!(
        codes
            .redeem("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", &sent())
            .err(),
        Some(code::Refused::Unknown)
    );

    // It expires at 60 s: 59 s works, 60 s is unknown.
    let c = codes.issue(binding()).unwrap();
    clock.set(T0 + 59);
    assert!(codes.redeem(&c, &sent()).is_ok());
    let c = codes.issue(binding()).unwrap();
    clock.set(T0 + 59 + 60);
    assert_eq!(
        codes.redeem(&c, &sent()).err(),
        Some(code::Refused::Unknown)
    );

    // Each binding refused when it differs, in order, and the code is spent by the refusal.
    let refusals: [(Redemption<'_>, code::Refused); 5] = [
        (
            Redemption {
                client_id: "app-b",
                ..sent()
            },
            code::Refused::Client,
        ),
        (
            Redemption {
                redirect_uri: "http://127.0.0.1:43211/callback",
                ..sent()
            },
            code::Refused::RedirectUri,
        ),
        (
            Redemption {
                verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXK",
                ..sent()
            },
            code::Refused::Pkce,
        ),
        (
            Redemption {
                verifier: "short",
                ..sent()
            },
            code::Refused::Pkce,
        ),
        (
            Redemption {
                resource: Some("https://salsa.example/mcp/"),
                ..sent()
            },
            code::Refused::Resource,
        ),
    ];
    for (redemption, want) in refusals {
        let c = codes.issue(binding()).unwrap();
        assert_eq!(codes.redeem(&c, &redemption).err(), Some(want.clone()));
        assert!(
            matches!(
                codes.redeem(&c, &sent()),
                Err(code::Refused::Replayed { .. })
            ),
            "{want:?}: taken whatever followed"
        );
    }
    // The client is checked before the redirect URI.
    let c = codes.issue(binding()).unwrap();
    let both = Redemption {
        client_id: "app-b",
        redirect_uri: "http://x/",
        ..sent()
    };
    assert_eq!(codes.redeem(&c, &both).err(), Some(code::Refused::Client));

    // A spent code is remembered until it would have expired, then forgotten.
    let now = T0 + 59 + 60;
    let c = codes.issue(binding()).unwrap();
    assert!(codes.redeem(&c, &sent()).is_ok());
    clock.set(now + 59);
    assert!(matches!(
        codes.redeem(&c, &sent()),
        Err(code::Refused::Replayed { .. })
    ));
    clock.set(now + 60);
    codes.tidy();
    assert_eq!(
        codes.redeem(&c, &sent()).err(),
        Some(code::Refused::Unknown)
    );
}

#[test]
fn refresh_tokens_rotate_and_a_replay_revokes_the_grant() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let alice = user(&mut store, "alice");
    let a = store
        .add_client("app-a", "App A", &strings(&["https://a.example/cb"]), T0)
        .unwrap();
    let (grant, _) = store
        .consent(&alice, &a, Assurance::Registered, None, T0)
        .unwrap();

    // Each use gives a new token on the same grant, with the authorization's assurance.
    let r0 = store
        .issue_refresh_token(&grant.id, Assurance::Registered, T0)
        .unwrap();
    let rotated = store
        .rotate_refresh_token(&r0, "app-a", true, T0 + 1)
        .unwrap()
        .ok()
        .unwrap();
    assert_ne!(*rotated.token, *r0);
    assert_eq!(rotated.token.len(), 43);
    assert_eq!(
        (rotated.grant.id.as_str(), rotated.assurance),
        (grant.id.as_str(), Assurance::Registered)
    );
    assert_eq!(
        store.grant_of(&alice, &a).unwrap().unwrap().last_used_at,
        Some(T0 + 1)
    );
    let r1 = rotated.token;
    let r2 = store
        .rotate_refresh_token(&r1, "app-a", true, T0 + 2)
        .unwrap()
        .ok()
        .unwrap()
        .token;

    // The checks, in order; a refusal after the lookup doesn't use the token.
    let refused = |store: &mut Store, token: &str, client: &str, resource_ok: bool, at: i64| {
        store
            .rotate_refresh_token(token, client, resource_ok, at)
            .unwrap()
            .err()
            .map(|r| r.reason())
    };
    assert_eq!(
        refused(
            &mut store,
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "app-a",
            true,
            T0 + 3
        ),
        Some("unknown")
    );
    assert_eq!(
        refused(&mut store, &r2, "app-b", true, T0 + 3),
        Some("client")
    );
    assert_eq!(
        refused(&mut store, &r2, "app-a", false, T0 + 3),
        Some("resource")
    );
    // Expiry at 30 days from its own issue.
    assert_eq!(
        refused(&mut store, &r2, "app-b", true, T0 + 2 + REFRESH_TOKEN_TTL_S),
        Some("expired")
    );
    assert_eq!(
        refused(
            &mut store,
            &r2,
            "app-a",
            true,
            T0 + 2 + REFRESH_TOKEN_TTL_S + 1
        ),
        Some("expired")
    );
    let r3 = store
        .rotate_refresh_token(&r2, "app-a", true, T0 + 1 + REFRESH_TOKEN_TTL_S)
        .unwrap()
        .ok()
        .unwrap()
        .token;

    // The used one is a replay: the grant and every token of it go, and the audit says why.
    match store
        .rotate_refresh_token(&r1, "app-a", true, T0 + 10)
        .unwrap()
    {
        Err(refresh::Refused::Replayed(g)) => assert_eq!(g.id, grant.id),
        other => panic!("{:?}", other.err()),
    }
    assert!(store.grant_of(&alice, &a).unwrap().is_none());
    assert_eq!(count(&store, "oauth_refresh_tokens"), 0);
    assert_eq!(
        refused(&mut store, &r3, "app-a", true, T0 + 11),
        Some("unknown")
    );
    let last = store.audit_entries(0).unwrap().pop().unwrap();
    assert_eq!(
        (
            last.action.as_str(),
            last.actor,
            last.subject.as_str(),
            last.detail
        ),
        (
            "consent.revoked",
            format!("{a}/for:{alice}"),
            grant.id.as_str(),
            json!({"client": a, "client_id": "app-a", "reason": "replay"})
        )
    );

    // Expired rows go at the tidy tick.
    let (grant, _) = store
        .consent(&alice, &a, Assurance::Registered, None, T0)
        .unwrap();
    store
        .issue_refresh_token(&grant.id, Assurance::Registered, T0)
        .unwrap();
    assert_eq!(
        store
            .purge_refresh_tokens(T0 + REFRESH_TOKEN_TTL_S - 1)
            .unwrap(),
        0
    );
    assert_eq!(
        store
            .purge_refresh_tokens(T0 + REFRESH_TOKEN_TTL_S)
            .unwrap(),
        1
    );
}

fn subject() -> Subject {
    Subject {
        user: "u-0123456789abcdef01234567".into(),
        client_id: "https://claude.ai/oauth/claude-code-client-metadata".into(),
        client: "mc-0123456789abcdef01234567".into(),
        grant: "g-0123456789abcdef01234567".into(),
        assurance: Assurance::Loopback,
    }
}

fn claims(iat: i64) -> Value {
    json!({
        "aud": RES,
        "sub": "u-0123456789abcdef01234567",
        "act": {"sub": "https://claude.ai/oauth/claude-code-client-metadata"},
        "client": "mc-0123456789abcdef01234567",
        "grant": "g-0123456789abcdef01234567",
        "assurance": "loopback",
        "scope": "mcp",
        "jti": "AAAAAAAAAAAAAAAAAAAAAA",
        "iat": crate::store::rfc3339(iat),
        "exp": crate::store::rfc3339(iat + 600),
    })
}

#[test]
fn client_tokens_are_checked() {
    let clock = FakeClock::at(T0);
    let oauth = Oauth::new(clock.clone(), "e-1", false);
    let tokens = &ClientTokens::new(clock.clone(), oauth.tokens.ring(), RES);
    let bearer = |t: &str| format!("Bearer {t}");
    let check = |t: &ClientTokens, value: &str| t.check(&[value.as_bytes()]);

    // Minting and checking: exactly a client token's claims.
    let minted = tokens.mint(&subject());
    assert_eq!(minted.expires_at, T0 + 600);
    assert!(minted.token.starts_with("v4.public."));
    let c = super::access::claims_unverified(&minted.token);
    let keys: Vec<&str> = c.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "aud",
            "sub",
            "act",
            "client",
            "grant",
            "assurance",
            "scope",
            "jti",
            "iat",
            "exp"
        ]
    );
    assert_eq!(c["aud"], RES);
    assert_eq!(c["act"], json!({"sub": subject().client_id}));
    let checked = check(tokens, &bearer(&minted.token)).unwrap();
    assert_eq!(checked.subject, subject());
    assert_eq!(checked.expires_at, T0 + 600);
    assert_eq!(checked.jti.len(), 22);
    // The scheme in any case.
    assert!(check(tokens, &format!("bEARER {}", *minted.token)).is_ok());

    // Every reason but grant, in order.
    assert_eq!(tokens.check(&[]).err(), Some(Reason::Missing));
    let two = bearer(&minted.token);
    assert_eq!(
        tokens.check(&[two.as_bytes(), two.as_bytes()]).err(),
        Some(Reason::Missing)
    );
    for scheme in [
        format!("DPoP {}", *minted.token),
        format!("Bearer\t{}", *minted.token),
        format!("Bearer{}", *minted.token),
        minted.token.to_string(),
        format!("Basic {}", *minted.token),
        "Bearer".to_owned(),
    ] {
        assert_eq!(
            check(tokens, &scheme).err(),
            Some(Reason::Scheme),
            "{scheme}"
        );
    }
    for malformed in [
        "Bearer x".to_owned(),
        format!("Bearer  {}", *minted.token),
        bearer(&format!("{}.Zm9v", *minted.token)),
        bearer(&format!("v4.local.{}", &minted.token[10..])),
        bearer(&format!("v4.public.{}", "A".repeat(4096))),
    ] {
        assert_eq!(check(tokens, &malformed).err(), Some(Reason::Malformed));
    }
    let mut flipped = minted.token.to_string();
    let at = flipped.len() / 2;
    let ch = if &flipped[at..=at] == "A" { "B" } else { "A" };
    flipped.replace_range(at..=at, ch);
    assert_eq!(
        check(tokens, &bearer(&flipped)).err(),
        Some(Reason::Signature)
    );
    // Another cell's keys: signature.
    let other = Oauth::new(clock.clone(), "e-2", false);
    let foreign = ClientTokens::new(clock.clone(), other.tokens.ring(), RES).mint(&subject());
    assert_eq!(
        check(tokens, &bearer(&foreign.token)).err(),
        Some(Reason::Signature)
    );

    // The claims: exactly these, each with its shape.
    let signed = |claims: &Value| bearer(&tokens.sign_claims(claims));
    assert!(check(tokens, &signed(&claims(T0))).is_ok());
    let mut bad_claims: Vec<Value> = Vec::new();
    for key in claims(T0).as_object().unwrap().keys() {
        let mut c = claims(T0);
        c.as_object_mut().unwrap().remove(key);
        bad_claims.push(c);
    }
    for (key, value) in [
        ("extra", json!(1)),
        ("sub", json!("sp-0123456789abcdef01234567")),
        ("sub", json!("dev")),
        ("act", json!("app-a")),
        ("act", json!({"sub": ""})),
        ("act", json!({"sub": "a".repeat(513)})),
        ("act", json!({"sub": "app-a", "act": {"sub": "x"}})),
        ("client", json!("sp-0123456789abcdef01234567")),
        ("grant", json!("g-0123")),
        ("assurance", json!("high")),
        ("scope", json!("mcp offline_access")),
        ("jti", json!("short")),
        ("iat", json!(T0)),
        ("exp", json!(crate::store::rfc3339(T0 + 601))),
        ("exp", json!(crate::store::rfc3339(T0))),
        ("iat", json!(crate::store::rfc3339(T0 + 6))),
        ("aud", json!(7)),
    ] {
        let mut c = claims(T0);
        c[key] = value;
        bad_claims.push(c);
    }
    for c in &bad_claims {
        assert_eq!(check(tokens, &signed(c)).err(), Some(Reason::Claims), "{c}");
    }
    // iat at most 5 s ahead.
    assert!(check(tokens, &signed(&claims(T0 + 5))).is_ok());

    // Another audience: refused, byte for byte.
    for aud in [
        "https://other.example/mcp",
        "https://salsa.example/mcp/",
        "HTTPS://SALSA.EXAMPLE/mcp",
        "e-1",
    ] {
        let mut c = claims(T0);
        c["aud"] = json!(aud);
        assert_eq!(
            check(tokens, &signed(&c)).err(),
            Some(Reason::Audience),
            "{aud}"
        );
    }

    // An access token as a client token, and the reverse: signature.
    let access = oauth
        .tokens
        .mint("sp-0123456789abcdef01234567", &"A".repeat(43));
    assert_eq!(
        check(tokens, &bearer(&access.token)).err(),
        Some(Reason::Signature)
    );
    assert_eq!(
        oauth
            .tokens
            .check(&[format!("DPoP {}", *minted.token).as_bytes()])
            .err()
            .map(|r| r.reason),
        Some(super::access::Reason::Signature)
    );

    // Expiry: a token is good until exp.
    clock.set(T0 + 599);
    assert!(check(tokens, &bearer(&minted.token)).is_ok());
    clock.set(T0 + 600);
    assert_eq!(
        check(tokens, &bearer(&minted.token)).err(),
        Some(Reason::Expired)
    );

    // The key ring's rotation: a token minted before it verifies for the overlap.
    clock.set(T0 + 3500);
    let before = tokens.mint(&subject());
    clock.set(T0 + 3700);
    oauth.tidy();
    assert!(check(tokens, &bearer(&before.token)).is_ok());
    let after = tokens.mint(&subject());
    assert!(check(tokens, &bearer(&after.token)).is_ok());
    clock.set(T0 + 4200);
    assert_eq!(
        check(tokens, &bearer(&before.token)).err(),
        Some(Reason::Signature)
    );
    assert_eq!(tokens.resource(), RES);
    assert_eq!(client_token::bearer(b"Bearer abc"), Some("abc"));
}

/// An admin's put and delete of a client refuse, and write nothing, for
/// each precondition that fails: a CIMD client's settings are its document's, a delete needs
/// `If-Match`, and a stale tag or a missing client is refused. A delete takes the client's grants
/// with it and answers them, for the caller to close their sessions.
#[test]
fn an_admin_s_client_put_and_delete_refuse_what_they_must() {
    use super::clients::{ClientPut, ClientRefusal, Precondition, client_etag};
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("state")).unwrap();
    let uris = strings(&["https://app.example/cb"]);
    let url = "https://claude.ai/oauth/claude-code-client-metadata";
    let c = store
        .upsert_cimd_client(url, "Claude Code", true, T0)
        .unwrap();
    let alice = user(&mut store, "alice");
    let (grant, _) = store
        .consent(&alice, &c, Assurance::Cimd, None, T0 + 1)
        .unwrap();
    let cimd = store.client(url).unwrap().unwrap();
    let entries = store.audit_entries(0).unwrap().len();

    // A CIMD client isn't replaced, by `*` or by its own tag.
    for p in [Precondition::Exists, Precondition::Etag(client_etag(&cimd))] {
        let put = store.put_client(url, "Renamed", &uris, &p, "u-admin", T0 + 2);
        assert!(matches!(put.unwrap(), Err(ClientRefusal::Cimd)), "{p:?}");
    }
    // A delete needs If-Match, its tag current, and the client.
    let refused = [
        (url, Precondition::Absent, ClientRefusal::Exists),
        (
            url,
            Precondition::Etag("\"0\"".into()),
            ClientRefusal::Stale,
        ),
        ("no-such-app", Precondition::Exists, ClientRefusal::NotFound),
    ];
    for (id, p, why) in refused {
        let deleted = store.delete_client(id, &p, "u-admin", T0 + 3).unwrap();
        assert_eq!(deleted.err(), Some(why), "{id} {p:?}");
    }
    // A replace of a client that isn't there, and a create of one that is.
    let put = store.put_client(
        "no-such-app",
        "A",
        &uris,
        &Precondition::Exists,
        "u-admin",
        T0,
    );
    assert!(matches!(put.unwrap(), Err(ClientRefusal::NotFound)));
    let put = store.put_client(url, "A", &uris, &Precondition::Absent, "u-admin", T0);
    assert!(matches!(put.unwrap(), Err(ClientRefusal::Exists)));
    // Nothing was written.
    assert_eq!(store.client(url).unwrap().unwrap(), cimd);
    assert_eq!(store.audit_entries(0).unwrap().len(), entries);

    // The CIMD client deleted by its tag, its grant with it.
    let tag = Precondition::Etag(client_etag(&cimd));
    let (gone, grants) = store
        .delete_client(url, &tag, "u-admin", T0 + 4)
        .unwrap()
        .unwrap();
    assert_eq!(gone.id, c);
    assert_eq!(
        grants.iter().map(|g| &g.id).collect::<Vec<_>>(),
        [&grant.id]
    );
    assert_eq!(store.client(url).unwrap(), None);
    assert_eq!(count(&store, "oauth_grants"), 0);

    // A registered client pre-registered, then replaced by its tag, its id kept.
    let put = store.put_client(
        "app-a",
        "A",
        &uris,
        &Precondition::Absent,
        "u-admin",
        T0 + 5,
    );
    let Ok(ClientPut::Created(made)) = put.unwrap() else {
        panic!("not created")
    };
    let tag = Precondition::Etag(client_etag(&made));
    let put = store.put_client("app-a", "A two", &uris, &tag, "u-admin", T0 + 6);
    let Ok(ClientPut::Replaced(replaced)) = put.unwrap() else {
        panic!("not replaced")
    };
    assert_eq!(
        (replaced.id.as_str(), replaced.name.as_str()),
        (made.id.as_str(), "A two")
    );
}

/// node B checks a token node A signed, with a key B
/// never read. While the store is away, B can't read it: the access token and the client token
/// are refused `store_away`, never `signature`. A store that failed otherwise stays `signature`,
/// and B's own tokens and a key it has read once still verify with no store. Back: A's verify.
#[test]
fn another_node_s_token_while_the_store_is_away_is_store_away_not_a_bad_signature() {
    use crate::shared::{Fault, Faulty};
    let clock = FakeClock::at(T0);
    let shared = Arc::new(Faulty::default());
    let a = Oauth::on(shared.clone(), clock.clone(), "e-a", false);
    let b = Oauth::on(shared.clone(), clock.clone(), "e-b", false);
    let (a_clients, b_clients) = (
        ClientTokens::new(clock.clone(), a.tokens.ring(), RES),
        ClientTokens::new(clock.clone(), b.tokens.ring(), RES),
    );
    let sp = "sp-0123456789abcdef01234567";
    let jkt = "A".repeat(43);
    let access = |minter: &Oauth| format!("DPoP {}", *minter.tokens.mint(sp, &jkt).token);
    let client = |minter: &ClientTokens| format!("Bearer {}", *minter.mint(&subject()).token);
    let check_access = |node: &Oauth, value: &str| {
        node.tokens
            .check(&[value.as_bytes()])
            .map(|c| c.sub)
            .map_err(|r| r.reason)
    };
    let check_client =
        |node: &ClientTokens, value: &str| node.check(&[value.as_bytes()]).map(|c| c.subject.user);
    let (a_access, a_client) = (access(&a), client(&a_clients));
    let (b_access, b_client) = (access(&b), client(&b_clients));

    shared.fail(Some(Fault::Away));
    assert_eq!(
        check_access(&b, &a_access),
        Err(super::access::Reason::StoreAway)
    );
    assert_eq!(check_client(&b_clients, &a_client), Err(Reason::StoreAway));
    assert_eq!(
        (
            super::access::Reason::StoreAway.as_str(),
            Reason::StoreAway.as_str()
        ),
        ("store_away", "store_away")
    );
    // Its own: no store read.
    assert_eq!(check_access(&b, &b_access), Ok(sp.to_owned()));
    assert!(check_client(&b_clients, &b_client).is_ok());
    // A malformed token is that, whatever the store.
    assert_eq!(
        check_access(&b, "DPoP v4.public.AAAA"),
        Err(super::access::Reason::Malformed)
    );
    // A store that failed otherwise: still the signature, failing closed.
    shared.fail(Some(Fault::Other));
    assert_eq!(
        check_access(&b, &a_access),
        Err(super::access::Reason::Signature)
    );
    assert_eq!(check_client(&b_clients, &a_client), Err(Reason::Signature));

    // Back: A's tokens verify on B, which keeps A's key.
    shared.fail(None);
    assert_eq!(check_access(&b, &a_access), Ok(sp.to_owned()));
    assert!(check_client(&b_clients, &a_client).is_ok());
    shared.fail(Some(Fault::Away));
    assert_eq!(check_access(&b, &a_access), Ok(sp.to_owned()));
    assert!(check_client(&b_clients, &a_client).is_ok());
}
