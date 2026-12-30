//! The Teams chat's tests: the Bot Framework's token checks, link codes, cards, and the bot's
//! round trips against a stand-in of the Bot Framework on loopback.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::Path;
use axum::routing::post;
use tokio::sync::mpsc;

use super::*;
use crate::config::PushService;
use crate::oauth::cimd::{Dialing, Egress};

/// The fixture: an RSA key's JWK and a token it signed for the bot `app-1`, at the service URL
/// `https://smba.trafficmanager.net/amer/`, until 2033 (made once with Python's `cryptography`).
fn fixture() -> (Value, String) {
    let f: Value = serde_json::from_str(include_str!("test-token.json")).unwrap();
    (f["jwk"].clone(), f["token"].as_str().unwrap().to_owned())
}

const SERVICE: &str = "https://smba.trafficmanager.net/amer/";

fn activity(service: &str) -> Value {
    json!({"type": "message", "channelId": "msteams", "serviceUrl": service})
}

/// The Bot Framework's tokens are taken only as the Bot Framework says: signed by its key,
/// endorsed for the channel, from its issuer, for this bot, in time, for the activity's service.
#[test]
fn a_bot_framework_token_is_checked_as_the_bot_framework_says() {
    let (key, token) = fixture();
    let now = 1_800_000_000;
    let ok = |token: &str, key: &Value, app: &str, activity: &Value, now| {
        check_token(token, key, app, activity, now)
    };
    ok(&token, &key, "app-1", &activity(SERVICE), now).unwrap();
    // Another bot's, another service URL's, or a channel the key isn't endorsed for.
    assert!(
        ok(&token, &key, "app-2", &activity(SERVICE), now)
            .unwrap_err()
            .contains("this bot")
    );
    assert!(
        ok(
            &token,
            &key,
            "app-1",
            &activity("https://evil.example/"),
            now
        )
        .unwrap_err()
        .contains("service URL")
    );
    let mut slack = activity(SERVICE);
    slack["channelId"] = json!("slack");
    assert!(
        ok(&token, &key, "app-1", &slack, now)
            .unwrap_err()
            .contains("endorsed")
    );
    // Nor an activity that names no channel, while the key lists endorsements.
    let mut unnamed = activity(SERVICE);
    unnamed.as_object_mut().unwrap().remove("channelId");
    assert!(
        ok(&token, &key, "app-1", &unnamed, now)
            .unwrap_err()
            .contains("endorsed")
    );
    // Out of its time, beyond the skew; within it, still taken.
    assert!(
        ok(
            &token,
            &key,
            "app-1",
            &activity(SERVICE),
            2_000_000_000 + 301
        )
        .unwrap_err()
        .contains("expired")
    );
    ok(
        &token,
        &key,
        "app-1",
        &activity(SERVICE),
        2_000_000_000 + 299,
    )
    .unwrap();
    assert!(
        ok(
            &token,
            &key,
            "app-1",
            &activity(SERVICE),
            1_700_000_000 - 301
        )
        .unwrap_err()
        .contains("valid yet")
    );
    // A changed claim breaks the signature; so does another key.
    let mut parts: Vec<&str> = token.split('.').collect();
    let claims = URL_SAFE_NO_PAD.encode(
        br#"{"iss":"https://api.botframework.com","aud":"app-2","exp":2000000000,"nbf":1700000000,"serviceurl":"https://smba.trafficmanager.net/amer/"}"#,
    );
    parts[1] = &claims;
    let forged = parts.join(".");
    assert!(
        ok(&forged, &key, "app-2", &activity(SERVICE), now)
            .unwrap_err()
            .contains("signature")
    );
    let mut other = key.clone();
    other["e"] = json!("AQAD");
    assert!(
        ok(&token, &other, "app-1", &activity(SERVICE), now)
            .unwrap_err()
            .contains("signature")
    );
    // Not a JWT, or not RS256.
    assert!(ok("a.b", &key, "app-1", &activity(SERVICE), now).is_err());
    let mut ec = key.clone();
    ec["kty"] = json!("EC");
    assert!(
        ok(&token, &ec, "app-1", &activity(SERVICE), now)
            .unwrap_err()
            .contains("RS256")
    );
}

/// A link code is the person's alone, used once, in any case; a new one replaces theirs.
#[test]
fn a_link_code_is_used_once_and_replaced_by_the_next() {
    let teams = Teams::default();
    let first = teams.codes.code("u-a");
    assert_eq!(first.code.len(), crate::chat::CODE_LEN);
    assert!(
        first
            .code
            .bytes()
            .all(|b| crate::chat::CODE_LETTERS.contains(&b))
    );
    assert_eq!(teams.codes.waiting("u-a"), Some(first.clone()));
    let second = teams.codes.code("u-a");
    assert_eq!(teams.codes.redeem(&first.code), None, "replaced");
    let bob = teams.codes.code("u-b");
    let typed = format!(" {}-{} ", &second.code[..4], &second.code[4..]).to_lowercase();
    assert_eq!(teams.codes.redeem(&typed), Some("u-a".into()));
    assert_eq!(teams.codes.redeem(&second.code), None, "used");
    assert_eq!(teams.codes.waiting("u-a"), None);
    teams.codes.forget("u-b");
    assert_eq!(teams.codes.redeem(&bob.code), None, "forgotten");
}

/// A held confirmation's card says what is held as text that is never markup, and has Confirm,
/// Decline and the link to it; another note's has the link alone.
#[test]
fn a_confirmation_s_card_can_be_decided_and_its_words_are_text() {
    let held = json!({"detail": {"approval": "ap-1"}});
    let note = crate::notify::note(Kind::Confirm, "ru-1", "Deploy", "prod-ssh", &held);
    let card = card_of(
        &note,
        "https://salsa.test",
        &Offer {
            decides: Some("ap-1".into()),
            held: Some("shell.run: [x](https://evil.test) on prod-ssh".into()),
            ..Offer::default()
        },
    );
    let content = &card["attachments"][0]["content"];
    assert_eq!(card["summary"], "A confirmation waits for you");
    assert_eq!(content["type"], "AdaptiveCard");
    let held_text = &content["body"][2];
    assert_eq!(held_text["type"], "RichTextBlock");
    assert_eq!(
        held_text["inlines"][0]["text"],
        "shell.run: [x](https://evil.test) on prod-ssh"
    );
    let actions = content["actions"].as_array().unwrap();
    assert_eq!(
        actions[0]["data"],
        json!({"salsa": "decide", "approval": "ap-1", "decision": "confirm"})
    );
    assert_eq!(actions[1]["data"]["decision"], "decline");
    assert_eq!(actions[2]["url"], format!("https://salsa.test{}", note.url));
    let ended = crate::notify::note(
        Kind::Ended,
        "ru-1",
        "Deploy",
        "prod-ssh",
        &json!({"detail": {"state": "done"}}),
    );
    let card = card_of(&ended, "https://salsa.test", &Offer::default());
    assert_eq!(
        card["attachments"][0]["content"]["actions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // One that waits for a reply: the agent's words, a field, and Stop run.
    let asks = Offer {
        said: Some("Which **one**?".into()),
        run: Some("ru-1".into()),
        reply: Some("ru-1:7".into()),
        ..Offer::default()
    };
    let card = card_of(&ended, "https://salsa.test", &asks);
    let content = &card["attachments"][0]["content"];
    assert_eq!(content["body"][2]["inlines"][0]["text"], "Which **one**?");
    assert_eq!(content["body"][3]["type"], "Input.Text");
    assert_eq!(
        content["actions"][0]["data"],
        json!({"salsa": "reply", "question": "ru-1:7"})
    );
    assert_eq!(
        content["actions"][2]["data"],
        json!({"salsa": "stop", "run": "ru-1"})
    );
    // A run's message: the agent's words as text, its link a button.
    let card = message_card(
        "alice@example.test",
        "**Approve** CHG1",
        Some("https://sn.example/CHG1"),
    );
    let content = &card["attachments"][0]["content"];
    assert_eq!(
        content["body"][0]["text"],
        "A message from alice@example.test's agent"
    );
    assert_eq!(content["body"][1]["inlines"][0]["text"], "**Approve** CHG1");
    assert_eq!(content["actions"][0]["url"], "https://sn.example/CHG1");
}

/// What the stand-in was sent: each request's path, its `Authorization` and its body.
type Sent = mpsc::UnboundedReceiver<(String, String, Value)>;

/// A stand-in of Entra's token endpoint and the connector, on loopback.
async fn bot_framework() -> (SocketAddr, Sent) {
    let (tx, rx) = mpsc::unbounded_channel();
    let tokens = tx.clone();
    let graph = tx.clone();
    let open = tx.clone();
    let auth_of = |headers: &HeaderMap| {
        headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    let app = Router::new()
        // Graph: the boss at partner.example is one person; twins@ is two; anyone else, no one.
        .route(
            "/v1.0/users",
            axum::routing::get(move |uri: axum::http::Uri, headers: HeaderMap| {
                let tx = graph.clone();
                async move {
                    let query = uri.query().unwrap_or_default().to_owned();
                    // Graph compares mail and userPrincipalName in any case.
                    let lower = query.to_ascii_lowercase();
                    let _ = tx.send(("/v1.0/users".into(), auth_of(&headers), json!(query)));
                    let people = if lower.contains("boss%40partner.example") {
                        json!([{"id": "aad-boss", "mail": "boss@partner.example"}])
                    } else if lower.contains("twins%40partner.example") {
                        json!([{"id": "aad-1"}, {"id": "aad-2"}])
                    } else {
                        json!([])
                    };
                    axum::Json(json!({"value": people}))
                }
            }),
        )
        .route(
            "/v3/conversations",
            post(move |headers: HeaderMap, body: axum::Json<Value>| {
                let tx = open.clone();
                async move {
                    let _ = tx.send(("/v3/conversations".into(), auth_of(&headers), body.0));
                    (
                        StatusCode::CREATED,
                        axum::Json(json!({"id": "a:chat-with-boss"})),
                    )
                }
            }),
        )
        .route(
            "/{tenant}/oauth2/v2.0/token",
            post(move |Path(tenant): Path<String>, body: String| {
                let tx = tokens.clone();
                async move {
                    let token = if body.contains("graph.microsoft.com") {
                        "graph-token"
                    } else {
                        "the-token"
                    };
                    let _ = tx.send((format!("/{tenant}/token"), String::new(), json!(body)));
                    axum::Json(json!({"access_token": token, "expires_in": 3600}))
                }
            }),
        )
        .route(
            "/v3/conversations/{id}/activities",
            post(
                move |Path(id): Path<String>, headers: HeaderMap, body: axum::Json<Value>| {
                    let tx = tx.clone();
                    async move {
                        let auth = headers
                            .get(AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or_default()
                            .to_owned();
                        let _ =
                            tx.send((format!("/v3/conversations/{id}/activities"), auth, body.0));
                        axum::Json(json!({"id": "1"}))
                    }
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    (addr, rx)
}

/// An egress that dials every chat host at the stand-in, and keeps what it was asked for.
struct ToStandIn {
    at: SocketAddr,
    asked: std::sync::Mutex<Vec<(String, u16)>>,
}

impl Egress for ToStandIn {
    fn dial<'a>(&'a self, _host: &'a str, _port: u16) -> Dialing<'a> {
        Box::pin(async { Err(crate::oauth::cimd::refused_for_tests("not here")) })
    }

    fn chat<'a>(&'a self, host: &'a str, port: u16) -> Dialing<'a> {
        self.asked.lock().unwrap().push((host.to_owned(), port));
        let at = self.at;
        Box::pin(async move {
            tokio::net::TcpStream::connect(at)
                .await
                .map_err(|e| crate::oauth::cimd::refused_for_tests(&e.to_string()))
        })
    }
}

/// A `--dev` state whose `[teams]` names the stand-in, and the stand-in's requests.
async fn with_bot(dir: &std::path::Path) -> (AppState, Arc<ToStandIn>, SocketAddr, Sent) {
    let (addr, sent) = bot_framework().await;
    let mut state = crate::lease::tests::dev_state(dir).await;
    let egress = Arc::new(ToStandIn {
        at: addr,
        asked: std::sync::Mutex::default(),
    });
    state.runs = Arc::new(crate::runs::Runs::new(
        Some(egress.clone()),
        crate::runs::Spawner::InProcess,
    ));
    let mut config = (*state.config).clone();
    config.targets.teams = Some(Config {
        app_id: "app-1".into(),
        password: Some(Arc::new(salsa_control::oidc::ClientSecret::new(
            b"s3cret &=".to_vec(),
        ))),
        tenant: "botframework.com".into(),
        other_recipients: Vec::new(),
        agent_words: true,
        bot_framework: Some(PushService {
            tls: false,
            host: "127.0.0.1".into(),
            port: addr.port(),
        }),
    });
    state.config = Arc::new(config);
    (state, egress, addr, sent)
}

/// A pending approval of `approver`'s, as a run's held call makes one.
fn held(state: &AppState, approver: &str) -> crate::approvals::Approval {
    use crate::approvals::{Approval, Binding, Status};
    state
        .approvals
        .create(Approval {
            id: String::new(),
            approver: approver.into(),
            user_label: None,
            binding: Binding {
                principal: "dev".into(),
                run: String::new(),
                handle: "sh-000000000000000000000000".into(),
                tool: "shell_run",
                args: "00".into(),
            },
            agent_kind: "dev",
            agent_name: "dev".into(),
            target: "dev-ssh".into(),
            tags: vec!["prod".into()],
            action: salsa_control::policy::Action::ShellRun,
            call: salsa_control::policy::Call {
                command: "uname -a".into(),
                ..Default::default()
            },
            setup: crate::policy::Setup::default(),
            justification: None,
            policies: vec!["allow".into(), "confirm-prod".into()],
            policy: "0".repeat(64),
            screen: None,
            safety_checks: None,
            based_on: None,
            grace_ms: None,
            status: Status::Pending,
            created_ms: 0,
            expires_ms: 0,
            decided_ms: None,
        })
        .unwrap()
}

/// A personal chat's message from the Teams user `user`, through the stand-in.
fn from(addr: SocketAddr, user: &str, text: &str, value: Option<Value>) -> Value {
    let mut a = json!({
        "type": "message",
        "channelId": "msteams",
        "serviceUrl": format!("http://127.0.0.1:{}/", addr.port()),
        "from": {"id": user, "aadObjectId": "aad-1", "name": "Dev Person"},
        "recipient": {"id": "28:app-1", "name": "Salsa"},
        "conversation": {"id": format!("a:chat-{user}"), "conversationType": "personal", "tenantId": "t-1"},
        "text": text,
    });
    if let Some(value) = value {
        a["value"] = value;
    }
    a
}

/// The words of a plain message.
fn said(v: &Value) -> &str {
    v["text"].as_str().unwrap_or_default()
}

/// Teams, end to end in the edge: a person links Teams with a code from Preferences; a
/// held confirmation of theirs reaches their chat as a card, with the bot's token; its Confirm
/// decides it (`via` teams); another's Teams account decides nothing; and a run's message reaches
/// a linked person's chat.
#[tokio::test]
async fn a_linked_person_is_told_there_and_confirms_there() {
    let dir = tempfile::tempdir().unwrap();
    let (state, egress, addr, mut sent) = with_bot(dir.path()).await;

    // Unlinked, the bot says how to link; a wrong code links no one.
    let hello = answer(&state, &from(addr, "29:dev", "hi", None))
        .await
        .unwrap();
    assert!(said(&hello).contains("Link Microsoft Teams"), "{hello}");
    let wrong = answer(&state, &from(addr, "29:dev", "link ABCDEFGH", None))
        .await
        .unwrap();
    assert!(said(&wrong).contains("isn't one Salsa gave"), "{wrong}");
    // A group chat isn't where it links.
    let mut group = from(addr, "29:dev", "link X", None);
    group["conversation"]["conversationType"] = json!("groupChat");
    assert!(said(&answer(&state, &group).await.unwrap()).contains("a chat of our own"));

    // The code Preferences gives, sent from Teams: linked.
    let code = state.teams.codes.code("dev");
    let linked = answer(
        &state,
        &from(
            addr,
            "29:dev",
            &format!("link {}", code.code.to_lowercase()),
            None,
        ),
    )
    .await
    .unwrap();
    assert!(said(&linked).starts_with("Linked"), "{linked}");
    let link = state
        .db
        .run(|s| s.teams_link("dev"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            link.user_id.as_str(),
            link.name.as_str(),
            link.tenant.as_str(),
            link.conversation.as_str()
        ),
        ("29:dev", "Dev Person", "t-1", "a:chat-29:dev")
    );
    let again = answer(&state, &from(addr, "29:dev", "hi", None))
        .await
        .unwrap();
    assert!(said(&again).contains("You're linked"), "{again}");

    // A held confirmation of theirs: a card in their chat, sent with the bot's token, which the
    // stand-in's token endpoint gave for its client secret.
    let approval = held(&state, "dev");
    let event = json!({"kind": "confirmation", "text": "shell.run: uname -a on dev-ssh", "detail": {"approval": approval.id}});
    let note = crate::notify::note(Kind::Confirm, "ru-1", "Look at the host", "dev-ssh", &event);
    notify(&state, "dev", Kind::Confirm, &note, &event).await;
    let (path, _, form) = sent.recv().await.unwrap();
    assert_eq!(path, "/botframework.com/token");
    let form = form.as_str().unwrap();
    for pair in [
        "grant_type=client_credentials",
        "client_id=app-1",
        "client_secret=s3cret+%26%3D",
        "scope=https%3A%2F%2Fapi.botframework.com%2F.default",
    ] {
        assert!(form.contains(pair), "{pair}: {form}");
    }
    let (path, auth, card) = sent.recv().await.unwrap();
    assert_eq!(path, "/v3/conversations/a:chat-29:dev/activities");
    assert_eq!(auth, "Bearer the-token");
    let content = &card["attachments"][0]["content"];
    assert_eq!(
        content["body"][2]["inlines"][0]["text"],
        "shell.run: uname -a on dev-ssh"
    );
    let confirm = content["actions"][0]["data"].clone();
    assert!(
        egress
            .asked
            .lock()
            .unwrap()
            .iter()
            .all(|(h, p)| h == "127.0.0.1" && *p == addr.port())
    );

    // Someone else's Teams account decides nothing; the person's own Confirm decides it.
    let stranger = answer(&state, &from(addr, "29:mallory", "", Some(confirm.clone())))
        .await
        .unwrap();
    assert!(said(&stranger).contains("isn't linked"), "{stranger}");
    assert_eq!(
        state.approvals.get(&approval.id).unwrap().status.as_str(),
        "pending"
    );
    let done = answer(&state, &from(addr, "29:dev", "", Some(confirm.clone())))
        .await
        .unwrap();
    assert_eq!(said(&done), "Confirmed: the agent goes on.");
    assert_eq!(
        state.approvals.get(&approval.id).unwrap().status.as_str(),
        "confirmed"
    );
    let twice = answer(&state, &from(addr, "29:dev", "", Some(confirm)))
        .await
        .unwrap();
    assert!(said(&twice).contains("confirmed already"), "{twice}");
    // Another person's confirmation isn't the linked person's to decide.
    let theirs = held(&state, "u-someone-else");
    let decline = json!({"salsa": "decide", "approval": theirs.id, "decision": "decline"});
    let refused = answer(&state, &from(addr, "29:dev", "", Some(decline)))
        .await
        .unwrap();
    assert!(said(&refused).contains("isn't one of yours"), "{refused}");
    assert_eq!(
        state.approvals.get(&theirs.id).unwrap().status.as_str(),
        "pending"
    );

    // A run's message to a linked person: a card in their chat (the token kept).
    let to = state
        .db
        .run(|s| s.teams_link("dev"))
        .await
        .unwrap()
        .unwrap();
    message(
        &state,
        "dev",
        "dev",
        &Recipient::Linked(to),
        "Please approve CHG1",
        Some("https://sn.example/CHG1"),
    )
    .await
    .unwrap();
    let (path, auth, card) = sent.recv().await.unwrap();
    assert_eq!(
        (path.as_str(), auth.as_str()),
        (
            "/v3/conversations/a:chat-29:dev/activities",
            "Bearer the-token"
        )
    );
    assert_eq!(
        card["attachments"][0]["content"]["body"][1]["inlines"][0]["text"],
        "Please approve CHG1"
    );
    // A recipient no one at Salsa is, and no admin allowed, is refused before anything.
    let e = recipient(&state, "nobody@example.test").await.unwrap_err();
    assert_eq!(e.code, Code::Forbidden);
    assert!(
        e.message.contains("isn't a Salsa user's email") && e.message.contains("other_recipients"),
        "{}",
        e.message
    );
}

/// Someone who isn't a Salsa user, at an address `[teams]
/// other_recipients` allows, is found in the directory by Graph (with a Graph token) before
/// anything is held; their message opens the bot's chat with them (createConversation, their
/// Entra object id) and goes there. An address no entry allows asks Graph nothing.
#[tokio::test]
async fn an_allowed_address_is_found_in_the_directory_and_messaged() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, _egress, _addr, mut sent) = with_bot(dir.path()).await;
    let mut config = (*state.config).clone();
    let teams = config.targets.teams.as_mut().unwrap();
    teams.tenant = "t-1".into();
    teams.other_recipients = vec![crate::config::Recipient::Domain("partner.example".into())];
    state.config = Arc::new(config);

    // Not allowed: refused, and nothing asked of anyone.
    let e = recipient(&state, "boss@elsewhere.example")
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::Forbidden, "{}", e.message);
    assert!(sent.try_recv().is_err());

    // Allowed, and in the directory: found by mail or sign-in name, with a Graph token.
    let to = recipient(&state, "Boss@Partner.example").await.unwrap();
    assert_eq!(
        to,
        Recipient::Other {
            email: "boss@partner.example".into(),
            aad_object_id: "aad-boss".into()
        }
    );
    let (path, _, form) = sent.recv().await.unwrap();
    assert_eq!(path, "/t-1/token");
    assert!(
        form.as_str()
            .unwrap()
            .contains("scope=https%3A%2F%2Fgraph.microsoft.com%2F.default"),
        "{form}"
    );
    let (path, auth, query) = sent.recv().await.unwrap();
    assert_eq!(
        (path.as_str(), auth.as_str()),
        ("/v1.0/users", "Bearer graph-token")
    );
    assert_eq!(
        query,
        json!(users_query("Boss@Partner.example")),
        "the query names the address as it was written"
    );
    assert_eq!(
        users_query("o'neil@partner.example"),
        "%24filter=mail%20eq%20%27o%27%27neil%40partner.example%27%20or%20userPrincipalName%20eq%20%27o%27%27neil%40partner.example%27&%24select=id%2Cmail%2CuserPrincipalName"
    );
    // Allowed, but no one there, or two: refused before anything is held.
    let e = recipient(&state, "ghost@partner.example")
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    assert!(
        e.message.contains("no one in your organisation"),
        "{}",
        e.message
    );
    let e = recipient(&state, "twins@partner.example")
        .await
        .unwrap_err();
    assert!(e.message.contains("more than one"), "{}", e.message);
    while sent.try_recv().is_ok() {}

    // Sent: the bot opens its chat with them, then the card goes there, with the bot's token.
    message(&state, "dev", "dev", &to, "Please approve CHG1", None)
        .await
        .unwrap();
    let (path, _, _) = sent.recv().await.unwrap();
    assert_eq!(path, "/t-1/token");
    let (path, auth, opened) = sent.recv().await.unwrap();
    assert_eq!(
        (path.as_str(), auth.as_str()),
        ("/v3/conversations", "Bearer the-token")
    );
    assert_eq!(opened["bot"]["id"], "28:app-1");
    assert_eq!(opened["members"], json!([{"id": "aad-boss"}]));
    assert_eq!(opened["channelData"]["tenant"]["id"], "t-1");
    assert_eq!(opened["isGroup"], false);
    let (path, auth, card) = sent.recv().await.unwrap();
    assert_eq!(
        (path.as_str(), auth.as_str()),
        (
            "/v3/conversations/a:chat-with-boss/activities",
            "Bearer the-token"
        )
    );
    assert_eq!(
        card["attachments"][0]["content"]["body"][1]["inlines"][0]["text"],
        "Please approve CHG1"
    );
}

/// A call held on node 1 is confirmed by the person's Confirm in Teams,
/// delivered to node 2 (another edge on the one store, the instance's key): the call parked on
/// node 1 wakes, confirmed, `via` teams.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_teams_confirm_at_another_node_reaches_the_call_parked_on_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let (one, _egress, addr, mut sent) = with_bot(dir.path()).await;
    let code = one.teams.codes.code("dev");
    let linked = answer(
        &one,
        &from(addr, "29:dev", &format!("link {}", code.code), None),
    )
    .await
    .unwrap();
    assert!(said(&linked).starts_with("Linked"), "{linked}");

    // Node 2: an edge of its own on the same store, with the instance's sealing key.
    let db = crate::db::Db::open(
        salsa_control::store::Location::File(
            one.config.state_dir.join(salsa_control::store::DB_FILE),
        ),
        "n2".into(),
        4,
    )
    .unwrap();
    let key = one.keys.edge_key().await.unwrap();
    assert!(db.sealer().set_key(key.expose()));
    let mut two = one.clone();
    two.approvals = Arc::new(crate::approvals::Approvals::on(
        db.clone(),
        one.config.targets.confirm_ttl_s,
    ));
    two.db = db;
    tokio::spawn(one.approvals.clone().watch(one.shutdown.clone()));

    let approval = held(&one, "dev");
    let waiter = {
        let (one, id) = (one.clone(), approval.id.clone());
        tokio::spawn(async move {
            one.approvals
                .wait(
                    &id,
                    tokio::time::Instant::now() + std::time::Duration::from_secs(20),
                )
                .await
        })
    };
    let event = json!({"kind": "confirmation", "text": "shell.run: uname -a on dev-ssh", "detail": {"approval": approval.id}});
    let note = crate::notify::note(Kind::Confirm, "ru-1", "Look at the host", "dev-ssh", &event);
    notify(&one, "dev", Kind::Confirm, &note, &event).await;
    let _token = sent.recv().await.unwrap();
    let (_, _, card) = sent.recv().await.unwrap();
    let confirm = card["attachments"][0]["content"]["actions"][0]["data"].clone();

    let start = tokio::time::Instant::now();
    let done = answer(&two, &from(addr, "29:dev", "", Some(confirm.clone())))
        .await
        .unwrap();
    assert_eq!(said(&done), "Confirmed: the agent goes on.");
    let woke = waiter.await.unwrap().unwrap();
    assert_eq!(woke.status.as_str(), "confirmed");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    // Told at node 1 that it is decided, as a second tab is.
    let twice = answer(&one, &from(addr, "29:dev", "", Some(confirm)))
        .await
        .unwrap();
    assert!(said(&twice).contains("confirmed already"), "{twice}");
    one.shutdown.cancel();
}
