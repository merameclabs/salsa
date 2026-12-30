//! Slack and Discord in the edge, against a stand-in of each platform's API.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{post, put};
use ring::signature::KeyPair as _;
use tokio::sync::mpsc;

use super::*;
use crate::config::{Discord, Secret, Slack};
use crate::oauth::cimd::Dialing;

#[test]
fn a_slack_request_is_checked_by_its_signature() {
    let body = br#"{"type":"event_callback"}"#;
    let sign = |secret: &[u8], ts: &str, body: &[u8]| {
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
        let mut signed = format!("v0:{ts}:").into_bytes();
        signed.extend_from_slice(body);
        format!(
            "v0={}",
            salsa_ipc::hex(ring::hmac::sign(&key, &signed).as_ref())
        )
    };
    let good = sign(b"secret", "1000", body);
    assert_eq!(
        slack::verify(b"secret", Some("1000"), Some(&good), body, 1100),
        Ok(())
    );
    for (ts, sig, body, now) in [
        // Another secret, another body, an old time, no prefix, none at all.
        ("1000", sign(b"other", "1000", body), &body[..], 1000),
        ("1000", good.clone(), &b"{}"[..], 1000),
        ("1000", good.clone(), &body[..], 1000 + 301),
        (
            "1000",
            good.trim_start_matches("v0=").to_owned(),
            &body[..],
            1000,
        ),
        ("x", good.clone(), &body[..], 1000),
    ] {
        assert!(
            slack::verify(b"secret", Some(ts), Some(&sig), body, now).is_err(),
            "{ts} {sig} {now}"
        );
    }
    assert!(slack::verify(b"secret", None, Some(&good), body, 1000).is_err());
    assert!(slack::verify(b"secret", Some("1000"), None, body, 1000).is_err());
}

/// What a held confirmation's message offers.
fn holding(approval: &str, what: &str) -> Offer {
    Offer {
        decides: Some(approval.into()),
        held: Some(what.into()),
        ..Offer::default()
    }
}

/// An Ed25519 key pair, as a Discord application's.
fn key_pair() -> ring::signature::Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap()
}

fn public(pair: &ring::signature::Ed25519KeyPair) -> [u8; 32] {
    pair.public_key().as_ref().try_into().unwrap()
}

/// Discord's two headers for `body`, signed at `ts`.
fn signed(pair: &ring::signature::Ed25519KeyPair, ts: &str, body: &[u8]) -> String {
    let mut message = ts.as_bytes().to_vec();
    message.extend_from_slice(body);
    salsa_ipc::hex(pair.sign(&message).as_ref())
}

#[test]
fn a_discord_interaction_is_checked_by_its_signature() {
    let pair = key_pair();
    let key = public(&pair);
    let body = br#"{"type":1}"#;
    let good = signed(&pair, "1000", body);
    assert_eq!(
        discord::verify(&key, Some("1000"), Some(&good), body, 1000),
        Ok(())
    );
    let other = signed(&key_pair(), "1000", body);
    for (ts, sig, body, now) in [
        ("1000", other.as_str(), &body[..], 1000),
        ("1000", good.as_str(), &b"{\"type\":2}"[..], 1000),
        ("1001", good.as_str(), &body[..], 1001),
        ("1000", good.as_str(), &body[..], 1000 - 301),
        ("1000", &good[..64], &body[..], 1000),
    ] {
        assert!(
            discord::verify(&key, Some(ts), Some(sig), body, now).is_err(),
            "{ts} {sig} {now}"
        );
    }
}

#[test]
fn untrusted_words_are_text_in_each_chat() {
    // Discord: Markdown escaped in Salsa's words, the agent's in a code block it can't leave.
    assert_eq!(
        discord::escape("[Click](https://evil) @everyone **x**"),
        r"\[Click\]\(https\://evil\) \@everyone \*\*x\*\*"
    );
    let block = discord::code_block("a\n```\n[x](https://evil)");
    assert!(block.starts_with("```\n") && block.ends_with("\n```"));
    assert_eq!(block.matches("```").count(), 2, "{block}");
    let note = Note {
        kind: "confirm",
        title: "A confirmation waits for you".into(),
        body: "Look *here*, on dev-ssh: confirm or deny the agent's action.".into(),
        url: "/app/confirmations/ap-1".into(),
        tag: String::new(),
    };
    let m = discord::note_message(
        &note,
        "https://salsa.example",
        &holding("ap-1", "rm -rf ``` /"),
    );
    assert_eq!(m["allowed_mentions"], json!({"parse": []}));
    let buttons = &m["components"][0]["components"];
    assert_eq!(buttons[0]["custom_id"], "salsa:confirm:ap-1");
    assert_eq!(buttons[1]["custom_id"], "salsa:decline:ap-1");
    assert_eq!(
        buttons[2]["url"],
        "https://salsa.example/app/confirmations/ap-1"
    );
    assert!(
        m["embeds"][0]["description"]
            .as_str()
            .unwrap()
            .contains(r"\*here\*")
    );
    // A link too long for a button is a line of the message.
    let long = format!("https://sn.example/{}", "a".repeat(600));
    let m = discord::message_message("alice@example.test", "hi", Some(&long));
    assert!(m.get("components").is_none());
    assert!(
        m["embeds"][0]["description"]
            .as_str()
            .unwrap()
            .ends_with(&long)
    );
    // Slack: plain_text and a preformatted rich_text, never mrkdwn; the fallback escaped.
    let blocks = slack::note_blocks(
        &note,
        "https://salsa.example",
        &holding("ap-1", "<!channel> *x*"),
    );
    assert_eq!(blocks[1]["text"]["type"], "plain_text");
    assert_eq!(
        blocks[2]["elements"][0]["elements"][0],
        json!({"type": "text", "text": "<!channel> *x*"})
    );
    let actions = &blocks[3]["elements"];
    assert_eq!(
        (
            actions[0]["action_id"].as_str(),
            actions[0]["value"].as_str()
        ),
        (Some(slack::CONFIRM), Some("ap-1"))
    );
    assert_eq!(
        slack::escape("<@U1> & <!here>"),
        "&lt;@U1&gt; &amp; &lt;!here&gt;"
    );
    assert!(!serde_json::to_string(&blocks).unwrap().contains("mrkdwn"));
}

/// What the stand-in was sent: each request's path, its `Authorization` and its body.
type Sent = mpsc::UnboundedReceiver<(String, String, Value)>;

/// A stand-in of Slack's Web API and Discord's API, on loopback.
async fn platforms() -> (SocketAddr, Sent) {
    let (tx, rx) = mpsc::unbounded_channel();
    let auth = |h: &HeaderMap| {
        h.get(hyper::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    let (posted, info, discord, commands) = (tx.clone(), tx.clone(), tx.clone(), tx);
    let app = Router::new()
        .route(
            "/api/chat.postMessage",
            post(move |h: HeaderMap, body: axum::Json<Value>| {
                let tx = posted.clone();
                async move {
                    let _ = tx.send(("/api/chat.postMessage".into(), auth(&h), body.0));
                    axum::Json(json!({"ok": true, "ts": "1.1"}))
                }
            }),
        )
        .route(
            "/api/users.info",
            axum::routing::get(move |h: HeaderMap, uri: axum::http::Uri| {
                let tx = info.clone();
                async move {
                    let _ = tx.send(("/api/users.info".into(), auth(&h), json!(uri.query())));
                    axum::Json(json!({"ok": true, "user": {"name": "dev", "real_name": "Dev Person", "profile": {"display_name": ""}}}))
                }
            }),
        )
        .route(
            "/api/v10/channels/{id}/messages",
            post(move |Path(id): Path<String>, h: HeaderMap, body: axum::Json<Value>| {
                let tx = discord.clone();
                async move {
                    let _ = tx.send((format!("/channels/{id}/messages"), auth(&h), body.0));
                    axum::Json(json!({"id": "m1"}))
                }
            }),
        )
        .route(
            "/api/v10/applications/{id}/commands",
            put(move |Path(id): Path<String>, h: HeaderMap, body: axum::Json<Value>| {
                let tx = commands.clone();
                async move {
                    let _ = tx.send((format!("/applications/{id}/commands"), auth(&h), body.0));
                    axum::Json(json!([]))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    (addr, rx)
}

/// An egress that dials every chat host at the stand-in.
struct ToStandIn(SocketAddr);

impl Egress for ToStandIn {
    fn dial<'a>(&'a self, _host: &'a str, _port: u16) -> Dialing<'a> {
        Box::pin(async { Err(crate::oauth::cimd::refused_for_tests("not here")) })
    }

    fn chat<'a>(&'a self, _host: &'a str, _port: u16) -> Dialing<'a> {
        let at = self.0;
        Box::pin(async move {
            tokio::net::TcpStream::connect(at)
                .await
                .map_err(|e| crate::oauth::cimd::refused_for_tests(&e.to_string()))
        })
    }
}

fn secret(text: &str) -> Option<Secret> {
    Some(Secret(Arc::new(salsa_control::oidc::ClientSecret::new(
        text.as_bytes().to_vec(),
    ))))
}

/// A `--dev` state with `[slack]` and `[discord]` naming the stand-in, and its requests.
async fn with_bots(dir: &std::path::Path, key: [u8; 32]) -> (AppState, Sent) {
    let (addr, sent) = platforms().await;
    let mut state = crate::lease::tests::dev_state(dir).await;
    state.runs = Arc::new(crate::runs::Runs::new(
        Some(Arc::new(ToStandIn(addr))),
        crate::runs::Spawner::InProcess,
    ));
    let api = Some(PushService {
        tls: false,
        host: "127.0.0.1".into(),
        port: addr.port(),
    });
    let mut config = (*state.config).clone();
    config.targets.slack = Some(Slack {
        bot_token: secret("xoxb-1"),
        signing_secret: secret("signing"),
        agent_words: true,
        api: api.clone(),
    });
    config.targets.discord = Some(Discord {
        application_id: "42".into(),
        public_key: key,
        bot_token: secret("bot-1"),
        agent_words: true,
        api,
    });
    state.config = Arc::new(config);
    (state, sent)
}

/// A pending approval of `approver`'s, as a run's held call makes one.
fn held_by(state: &AppState, approver: &str) -> crate::approvals::Approval {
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

/// A Slack direct message from `user` to the bot.
fn slack_said(user: &str, text: &str) -> Value {
    json!({"type": "event_callback", "team_id": "T1", "event": {
        "type": "message", "channel_type": "im", "user": user, "channel": format!("D-{user}"), "text": text,
    }})
}

/// A Slack button `action_id` pressed by `user` on `approval`.
fn slack_pressed(user: &str, action: &str, approval: &str) -> Value {
    json!({"type": "block_actions", "user": {"id": user}, "team": {"id": "T1"},
        "channel": {"id": format!("D-{user}")},
        "actions": [{"action_id": action, "value": approval}]})
}

/// A pending confirmation of `owner`'s, told of: the note and its event.
fn told(state: &AppState, owner: &str) -> (crate::approvals::Approval, Note, Value) {
    let approval = held_by(state, owner);
    let event = json!({"kind": "confirmation", "text": "shell.run: uname -a on dev-ssh", "detail": {"approval": approval.id}});
    let note = crate::notify::note(Kind::Confirm, "ru-1", "Look at the host", "dev-ssh", &event);
    (approval, note, event)
}

/// Slack in the edge: a person links with `link CODE` in the bot's direct
/// messages (named by users.info); their held confirmation reaches that channel with Confirm and
/// Decline, which decide it (`via` slack); another's account decides nothing; a run's message
/// reaches them.
#[tokio::test]
async fn slack_links_tells_and_confirms() {
    let dir = tempfile::tempdir().unwrap();
    let (state, mut sent) = with_bots(dir.path(), [0; 32]).await;
    let say = |user: &str, text: &str| {
        let state = state.clone();
        let said = slack_said(user, text);
        async move { slack::answer(&state, &said).await }
    };

    let (_, hello) = say("U1", "hi").await.unwrap();
    assert!(hello.contains("Link Slack"), "{hello}");
    let (_, wrong) = say("U1", "link ABCDEFGH").await.unwrap();
    assert_eq!(wrong, NO_SUCH_CODE);
    // A bot's own message, or an edit, is no one's.
    let mut own = slack_said("U1", "hi");
    own["event"]["bot_id"] = json!("B1");
    assert_eq!(slack::answer(&state, &own).await, None);

    let code = state.chats.slack.code("dev");
    let (channel, linked) = say("U1", &format!("link {}", code.code.to_lowercase()))
        .await
        .unwrap();
    assert_eq!((channel.as_str(), linked.as_str()), ("D-U1", LINKED));
    let (path, auth, query) = sent.recv().await.unwrap();
    assert_eq!(
        (path.as_str(), auth.as_str()),
        ("/api/users.info", "Bearer xoxb-1")
    );
    assert_eq!(query, json!("user=U1"));
    let link = state
        .db
        .run(|s| s.chat_link("dev", "slack"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            link.user_id.as_str(),
            link.workspace.as_str(),
            link.name.as_str(),
            link.channel.as_str()
        ),
        ("U1", "T1", "Dev Person", "D-U1")
    );
    assert_eq!(state.chats.slack.redeem(&code.code), None, "used once");
    let (_, again) = say("U1", "hi").await.unwrap();
    assert!(again.contains("You're linked"), "{again}");

    // Told of a held confirmation: blocks in their direct messages, with the bot's token.
    let (approval, note, event) = told(&state, "dev");
    notify(&state, "dev", Kind::Confirm, &note, &event).await;
    let (path, auth, body) = sent.recv().await.unwrap();
    assert_eq!(
        (path.as_str(), auth.as_str()),
        ("/api/chat.postMessage", "Bearer xoxb-1")
    );
    assert_eq!(body["channel"], "D-U1");
    assert_eq!(body["text"], "A confirmation waits for you");
    assert_eq!(
        body["blocks"][2]["elements"][0]["elements"][0]["text"],
        "shell.run: uname -a on dev-ssh"
    );

    // Another Slack account's button decides nothing; theirs does, once.
    let stranger = slack::answer(&state, &slack_pressed("U9", slack::CONFIRM, &approval.id))
        .await
        .unwrap();
    assert!(stranger.1.contains("isn't linked"), "{stranger:?}");
    assert_eq!(
        state.approvals.get(&approval.id).unwrap().status.as_str(),
        "pending"
    );
    // The link's button is no decision, and nothing is said of it.
    assert_eq!(
        slack::answer(&state, &slack_pressed("U1", "salsa-open", "")).await,
        None
    );
    let (_, done) = slack::answer(&state, &slack_pressed("U1", slack::CONFIRM, &approval.id))
        .await
        .unwrap();
    assert_eq!(done, "Confirmed: the agent goes on.");
    assert_eq!(
        state.approvals.get(&approval.id).unwrap().status.as_str(),
        "confirmed"
    );
    let (_, twice) = slack::answer(&state, &slack_pressed("U1", slack::DECLINE, &approval.id))
        .await
        .unwrap();
    assert!(twice.contains("confirmed already"), "{twice}");
    let theirs = held_by(&state, "u-else");
    let (_, refused) = slack::answer(&state, &slack_pressed("U1", slack::DECLINE, &theirs.id))
        .await
        .unwrap();
    assert!(refused.contains("isn't one of yours"), "{refused}");

    // A run's message to them.
    message(
        &state,
        "u-boss",
        "ru-1",
        &Recipient::Linked(link),
        "Please approve CHG1",
        Some("https://sn.example/CHG1"),
    )
    .await
    .unwrap();
    let (_, _, body) = sent.recv().await.unwrap();
    assert_eq!(
        body["blocks"][0]["text"]["text"],
        "A message from u-boss's agent"
    );
    assert_eq!(
        body["blocks"][1]["text"],
        json!({"type": "plain_text", "text": "Please approve CHG1", "emoji": false})
    );
    assert_eq!(
        body["blocks"][3]["elements"][0]["url"],
        "https://sn.example/CHG1"
    );
}

/// Approver role: a call held for an approver reaches each approver's chat with Confirm and
/// Decline, which decide it; its user's chat gets no buttons for it, and theirs decide nothing.
#[tokio::test]
async fn an_approver_s_chat_decides_another_s_agent_s_call() {
    let dir = tempfile::tempdir().unwrap();
    let (state, mut sent) = with_bots(dir.path(), [0; 32]).await;
    let code = state.chats.slack.code("dev");
    slack::answer(&state, &slack_said("U1", &format!("link {}", code.code)))
        .await
        .unwrap();
    let _users_info = sent.recv().await.unwrap();

    // A grace hold held for an approver (a service principal's) asks no one: nothing is sent.
    let graced = crate::approvals::Approval {
        grace_ms: Some(12_000),
        ..held_by(&state, &salsa_control::approvals::for_approvers(""))
    };
    crate::notify::approvers(&state, &graced);
    // alice's agent's: the approvers are told, `--dev`'s person among them.
    let theirs = crate::approvals::Approval {
        user_label: Some("alice@example.test".into()),
        ..held_by(&state, &salsa_control::approvals::for_approvers("u-alice"))
    };
    crate::notify::approvers(&state, &theirs);
    let (path, _, body) = sent.recv().await.unwrap();
    assert_eq!(path, "/api/chat.postMessage");
    assert_eq!(body["text"], "An agent's action waits for an approver");
    assert_eq!(
        body["blocks"][3]["elements"][0]["value"],
        json!(theirs.id),
        "the grace hold's approvers were told of it: {body}"
    );
    assert_eq!(
        body["blocks"][2]["elements"][0]["elements"][0]["text"],
        "shell.run: uname -a on dev-ssh"
    );
    let (_, done) = slack::answer(&state, &slack_pressed("U1", slack::CONFIRM, &theirs.id))
        .await
        .unwrap();
    assert_eq!(done, "Confirmed: the agent goes on.");
    let decided = state.approvals.get(&theirs.id).unwrap();
    assert_eq!(decided.status.as_str(), "confirmed");

    // Their own agent's, held for an approver: no buttons, and theirs decide nothing.
    let own = held_by(&state, &salsa_control::approvals::for_approvers("dev"));
    assert_eq!(
        held(
            &state,
            "dev",
            Kind::Confirm,
            &json!({"detail": {"approval": own.id}})
        ),
        None
    );
    let (_, refused) = slack::answer(&state, &slack_pressed("U1", slack::CONFIRM, &own.id))
        .await
        .unwrap();
    assert!(refused.contains("isn't one of yours"), "{refused}");
    assert_eq!(
        state.approvals.get(&own.id).unwrap().status.as_str(),
        "pending"
    );
    assert!(
        sent.try_recv().is_err(),
        "a grace hold's approvers were told of it"
    );
}

/// A Discord interaction from `user`, in their direct messages with the bot unless `guild`.
fn interaction(kind: u64, user: &str, data: Value, guild: bool) -> Value {
    let mut i = json!({"type": kind, "channel_id": format!("DM-{user}"), "data": data});
    let who = json!({"id": user, "username": "dev", "global_name": "Dev Person"});
    if guild {
        i["guild_id"] = json!("G1");
        i["member"] = json!({"user": who});
    } else {
        i["user"] = who;
    }
    i
}

fn link_command(code: &str) -> Value {
    json!({"name": "link", "options": [{"name": "code", "type": 3, "value": code}]})
}

fn content(answer: &Value) -> &str {
    answer["data"]["content"].as_str().unwrap_or_default()
}

/// Discord in the edge: a code asked for registers `/link`; the command links
/// in a direct message and not in a server; a held confirmation's message has buttons that
/// decide it (`via` discord) for the linked person alone; and the endpoint takes signed
/// interactions alone, answering a PING.
#[tokio::test]
async fn discord_links_tells_and_confirms() {
    let dir = tempfile::tempdir().unwrap();
    let pair = key_pair();
    let (state, mut sent) = with_bots(dir.path(), public(&pair)).await;

    discord::register(&state).await;
    let (path, auth, commands) = sent.recv().await.unwrap();
    assert_eq!(
        (path.as_str(), auth.as_str()),
        ("/applications/42/commands", "Bot bot-1")
    );
    assert_eq!(commands[0]["name"], "link");
    // Once a process.
    discord::register(&state).await;

    let code = state.chats.discord.code("dev");
    let answer = |i: Value| {
        let state = state.clone();
        async move { discord::answer(&state, &i).await.unwrap() }
    };
    let in_server = answer(interaction(2, "1001", link_command(&code.code), true)).await;
    assert!(
        content(&in_server).contains("direct message"),
        "{in_server}"
    );
    assert_eq!(in_server["data"]["flags"], 64);
    let linked = answer(interaction(2, "1001", link_command(&code.code), false)).await;
    assert_eq!(content(&linked), LINKED);
    let link = state
        .db
        .run(|s| s.chat_link("dev", "discord"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            link.user_id.as_str(),
            link.name.as_str(),
            link.channel.as_str()
        ),
        ("1001", "Dev Person", "DM-1001")
    );
    let reused = answer(interaction(2, "1001", link_command(&code.code), false)).await;
    assert_eq!(content(&reused), NO_SUCH_CODE);

    let (approval, note, event) = told(&state, "dev");
    notify(&state, "dev", Kind::Confirm, &note, &event).await;
    let (path, auth, m) = sent.recv().await.unwrap();
    assert_eq!(
        (path.as_str(), auth.as_str()),
        ("/channels/DM-1001/messages", "Bot bot-1")
    );
    let confirm = m["components"][0]["components"][0]["custom_id"].clone();
    assert_eq!(confirm, json!(format!("salsa:confirm:{}", approval.id)));

    let pressed = |user: &str| {
        interaction(
            3,
            user,
            json!({"custom_id": confirm, "component_type": 2}),
            false,
        )
    };
    let stranger = answer(pressed("2002")).await;
    assert!(content(&stranger).contains("isn't linked"), "{stranger}");
    assert_eq!(
        state.approvals.get(&approval.id).unwrap().status.as_str(),
        "pending"
    );
    let done = answer(pressed("1001")).await;
    assert_eq!(content(&done), "Confirmed: the agent goes on.");
    assert_eq!(
        state.approvals.get(&approval.id).unwrap().status.as_str(),
        "confirmed"
    );

    // The endpoint: a signed PING is answered PONG; an unsigned one is 401.
    let now = salsa_control::store::now().to_string();
    let ping = br#"{"type":1}"#;
    let call = |sig: String| {
        let state = state.clone();
        let now = now.clone();
        async move {
            let mut headers = HeaderMap::new();
            headers.insert("x-signature-timestamp", now.parse().unwrap());
            headers.insert("x-signature-ed25519", sig.parse().unwrap());
            discord::interactions(
                axum::extract::State(state),
                headers,
                axum::body::Body::from(&ping[..]),
            )
            .await
        }
    };
    let pong = call(signed(&pair, &now, ping)).await;
    assert_eq!(pong.status(), StatusCode::OK);
    let pong = axum::body::to_bytes(pong.into_body(), 1024).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&pong).unwrap(),
        json!({"type": 1})
    );
    let refused = call(signed(&key_pair(), &now, ping)).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
}

/// Links `dev` to the account `user` of `chat`.
async fn link_dev(state: &AppState, chat: Chat, user: &str) {
    let link = ChatLink {
        principal: "dev".into(),
        chat: chat.as_str().into(),
        user_id: user.into(),
        workspace: String::new(),
        name: "Dev Person".into(),
        channel: format!("DM-{user}"),
        linked_at: 1,
    };
    assert_eq!(put_link(state, chat, link).await, LINKED);
}

/// A run of `owner`'s that asked `question` and waits for the reply, and that news.
fn asked(state: &AppState, owner: &str, question: &str) -> (Arc<crate::runs::Run>, Note, Value) {
    let run = state.runs.asking_for_test(owner, question);
    let event = json!({"kind": "asking", "text": "", "detail": {}});
    let note = crate::notify::note(Kind::Reply, &run.id, &run.spec.task, "dev-ssh", &event);
    (run, note, event)
}

/// The messages of its person's `run` has.
async fn heard(run: &crate::runs::Run) -> Vec<String> {
    let (events, _) = run.events_after(None, Duration::ZERO).await;
    events
        .iter()
        .filter(|e| e["kind"] == "message")
        .filter_map(|e| e["text"].as_str().map(str::to_owned))
        .collect()
}

/// A run's question reaches its person's Slack with its words, a field for the reply and Stop run;
/// what they write to the bot is the reply while one run alone waits.
#[tokio::test]
async fn slack_replies_to_a_run_and_stops_it() {
    let dir = tempfile::tempdir().unwrap();
    let (state, mut sent) = with_bots(dir.path(), [0; 32]).await;
    link_dev(&state, Chat::Slack, "U1").await;
    let (run, note, event) = asked(&state, "dev", "Which *one*?");
    notify(&state, "dev", Kind::Reply, &note, &event).await;
    let (_, _, body) = sent.recv().await.unwrap();
    let blocks = &body["blocks"];
    assert_eq!(
        blocks[2]["elements"][0]["elements"][0]["text"],
        "Which *one*?"
    );
    assert_eq!(blocks[3]["type"], "input");
    let titles: Vec<&str> = blocks[4]["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["text"]["text"].as_str())
        .collect();
    assert_eq!(titles, ["Send reply", "Open in Salsa", "Stop run"]);

    // The field's reply: a stranger's isn't sent, nor an empty one, nor one to another's run.
    let shown = blocks[4]["elements"][0]["value"].as_str().unwrap();
    let send = |user: &str, id: &str, text: &str| {
        let state = state.clone();
        let mut pressed = slack_pressed(user, slack::REPLY, id);
        pressed["state"]["values"][slack::REPLY][slack::REPLY_TEXT]["value"] = json!(text);
        async move { slack::answer(&state, &pressed).await.unwrap().1 }
    };
    assert!(send("U9", shown, "x").await.contains("isn't linked"));
    assert!(send("U1", shown, " ").await.contains("Write your reply"));
    let theirs = asked(&state, "u-else", "And you?").0;
    assert!(send("U1", &theirs.id, "x").await.contains("can't reach it"));
    assert!(heard(&run).await.is_empty() && heard(&theirs).await.is_empty());
    let said = send("U1", shown, "The blue one").await;
    assert!(said.starts_with("Sent to the agent of"), "{said}");
    assert_eq!(heard(&run).await, ["The blue one"]);

    // The message answers its own question alone: not while the run works on, nor the next one it
    // asks, nor from a message that names no question.
    let late = send("U1", shown, "The red one").await;
    assert!(late.contains("answered already"), "{late}");
    run.asks_for_test("Delete it?");
    for old in [shown, run.id.as_str()] {
        let late = send("U1", old, "Yes").await;
        assert!(late.contains("asks something else now"), "{late}");
    }
    assert_eq!(heard(&run).await, ["The blue one"]);
    notify(&state, "dev", Kind::Reply, &note, &event).await;
    let (_, _, body) = sent.recv().await.unwrap();
    let newest = body["blocks"][4]["elements"][0]["value"].as_str().unwrap();
    let said = send("U1", newest, "No").await;
    assert!(said.starts_with("Sent to the agent of"), "{said}");
    assert_eq!(heard(&run).await, ["The blue one", "No"]);

    // Written to the bot: no run waits, one does, and two do.
    let write = |text: &str| {
        let (state, said) = (state.clone(), slack_said("U1", text));
        async move { slack::answer(&state, &said).await.unwrap().1 }
    };
    assert!(write("hi").await.contains("You're linked"));
    let second = asked(&state, "dev", "Save it?").0;
    assert!(write("Yes, if x &lt; 3").await.starts_with("Sent to"));
    assert_eq!(heard(&second).await, ["Yes, if x < 3"]);
    let (a, b) = (asked(&state, "dev", "A?").0, asked(&state, "dev", "B?").0);
    let which = write("Yes").await;
    assert!(which.starts_with("2 runs wait for your reply"), "{which}");
    assert!(heard(&a).await.is_empty() && heard(&b).await.is_empty());

    // Stop run: theirs, once.
    let stop = |id: &str| {
        let (state, pressed) = (state.clone(), slack_pressed("U1", slack::STOP, id));
        async move { slack::answer(&state, &pressed).await.unwrap().1 }
    };
    assert!(stop(&theirs.id).await.contains("can't reach it"));
    assert_eq!(theirs.stop_asked_by(), None);
    assert!(stop(&run.id).await.starts_with("Stopping"));
    assert_eq!(run.stop_asked_by().as_deref(), Some("dev"));
}

/// Discord's Reply opens a form, whose answer is the reply; Stop run stops the run.
#[tokio::test]
async fn discord_replies_to_a_run_and_stops_it() {
    let dir = tempfile::tempdir().unwrap();
    let (state, mut sent) = with_bots(dir.path(), [0; 32]).await;
    link_dev(&state, Chat::Discord, "1001").await;
    let (run, note, event) = asked(&state, "dev", "Which one?");
    notify(&state, "dev", Kind::Reply, &note, &event).await;
    let (_, _, m) = sent.recv().await.unwrap();
    let words = m["embeds"][0]["description"].as_str().unwrap();
    assert!(words.contains("```\nWhich one?\n```"), "{words}");
    let buttons = m["components"][0]["components"].as_array().unwrap();
    let titles: Vec<&str> = buttons.iter().filter_map(|b| b["label"].as_str()).collect();
    assert_eq!(titles, ["Reply", "Open in Salsa", "Stop run"]);
    let act = |kind: u64, user: &str, data: Value| {
        let (state, i) = (state.clone(), interaction(kind, user, data, false));
        async move { discord::answer(&state, &i).await.unwrap() }
    };

    let form = act(3, "1001", json!({"custom_id": buttons[0]["custom_id"]})).await;
    assert_eq!(form["type"], 9);
    let sends = json!({"custom_id": form["data"]["custom_id"], "components": [
        {"type": 1, "components": [{"type": 4, "custom_id": "text", "value": "The blue one"}]}]});
    let stranger = act(5, "2002", sends.clone()).await;
    assert!(content(&stranger).contains("isn't linked"), "{stranger}");
    let said = act(5, "1001", sends).await;
    assert!(content(&said).starts_with("Sent to the agent of"), "{said}");
    assert_eq!(heard(&run).await, ["The blue one"]);
    // Pressed again: its person hears at once that the run has moved on, before they write.
    let late = act(3, "1001", json!({"custom_id": buttons[0]["custom_id"]})).await;
    assert_eq!(late["type"], 4, "{late}");
    assert!(content(&late).contains("answered already"), "{late}");
    let stopped = act(3, "1001", json!({"custom_id": buttons[2]["custom_id"]})).await;
    assert!(content(&stopped).starts_with("Stopping"), "{stopped}");
    assert_eq!(run.stop_asked_by().as_deref(), Some("dev"));
}

/// What the agent said is in the message of its request and of its result; a run that has ended
/// has no Stop, and another's run is offered nothing of.
#[tokio::test]
async fn a_message_says_what_the_agent_said() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _sent) = with_bots(dir.path(), [0; 32]).await;
    let (run, mut note, _) = asked(&state, "dev", "Which one?");
    let request =
        json!({"detail": {"request": {"kind": "takeover", "reason": "A captcha is up."}}});
    let offer = Offer::of(&state, Chat::Slack, "dev", Kind::Request, &note, &request);
    assert_eq!(offer.said.as_deref(), Some("A captcha is up."));
    assert_eq!(
        (offer.run.as_deref(), offer.reply),
        (Some(run.id.as_str()), None)
    );
    let other = Offer::of(
        &state,
        Chat::Slack,
        "u-else",
        Kind::Reply,
        &note,
        &json!({}),
    );
    assert_eq!(other, Offer::default());
    note.tag = "ru-gone".into();
    let done = json!({"text": "Freed 12 GB.", "detail": {"state": "done"}});
    let offer = Offer::of(&state, Chat::Slack, "dev", Kind::Ended, &note, &done);
    assert_eq!(
        offer,
        Offer {
            said: Some("Freed 12 GB.".into()),
            ..Offer::default()
        }
    );
}

/// With `agent_words = false` a chat's messages say neither what the agent said nor what is held,
/// and say so; a reply, Decline and Open in Salsa stay, Confirm doesn't, and another chat's are as they
/// were.
#[tokio::test]
async fn a_chat_can_keep_the_agent_s_words_out() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, mut sent) = with_bots(dir.path(), [0; 32]).await;
    let mut config = (*state.config).clone();
    config.targets.slack.as_mut().unwrap().agent_words = false;
    state.config = Arc::new(config);
    link_dev(&state, Chat::Slack, "U1").await;
    let (_run, note, event) = asked(&state, "dev", "Is hunter2 right?");
    notify(&state, "dev", Kind::Reply, &note, &event).await;
    let (_, _, body) = sent.recv().await.unwrap();
    assert!(!body.to_string().contains("hunter2"), "{body}");
    let blocks = &body["blocks"];
    assert_eq!(blocks[2]["text"]["text"], WITHHELD);
    assert_eq!(blocks[3]["type"], "input");
    let titles = |actions: &Value| -> Vec<String> {
        let buttons = actions["elements"].as_array().unwrap();
        let title = |b: &Value| b["text"]["text"].as_str().map(str::to_owned);
        buttons.iter().filter_map(title).collect()
    };
    assert_eq!(
        titles(&blocks[4]),
        ["Send reply", "Open in Salsa", "Stop run"]
    );
    let discord = Offer::of(&state, Chat::Discord, "dev", Kind::Reply, &note, &event);
    assert_eq!(discord.said.as_deref(), Some("Is hunter2 right?"));
    assert!(!discord.withheld);

    let (_, note, event) = told(&state, "dev");
    let what = event["text"].as_str().unwrap();
    notify(&state, "dev", Kind::Confirm, &note, &event).await;
    let (_, _, body) = sent.recv().await.unwrap();
    assert!(!body.to_string().contains(what), "{body}");
    assert_eq!(body["blocks"][2]["text"]["text"], WITHHELD);
    assert_eq!(
        titles(&body["blocks"][3])[..2],
        ["Decline", "Open in Salsa"],
        "Confirm goes with the words it confirms"
    );
}

/// A chat's Confirm goes with all of what is held, or not at all: a message whose last line turns
/// its meaning is there to its end, however it hides it, and one too long to show says that it is
/// cut and has Decline and the link to the whole.
#[tokio::test]
async fn a_chat_confirms_only_what_it_shows_whole() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _sent) = with_bots(dir.path(), [0; 32]).await;
    let told = |text: &str| {
        let approval = state
            .approvals
            .create(crate::approvals::Approval {
                action: salsa_control::policy::Action::PersonMessage,
                call: salsa_control::policy::Call {
                    command: format!("to bob@example.com: {text}"),
                    ..Default::default()
                },
                ..held_by(&state, "dev")
            })
            .unwrap();
        // The event's own text may be cut: the message is made from what is held.
        let event =
            json!({"kind": "confirmation", "text": "cut…", "detail": {"approval": approval.id}});
        let note = crate::notify::note(Kind::Confirm, "ru-1", "Tell bob", "dev-ssh", &event);
        // A push and an e-mail are the note alone: none of the words, and the page that has them.
        assert!(!note.body.contains("cut"), "{}", note.body);
        assert_eq!(note.url, format!("/app/confirmations/{}", approval.id));
        let shown = |chat: Chat| {
            // No Teams is set up here, whose words are kept out then: its card has Slack's offer.
            let of = if chat == Chat::Teams {
                Chat::Slack
            } else {
                chat
            };
            let offer = Offer::of(&state, of, "dev", Kind::Confirm, &note, &event);
            match chat {
                Chat::Slack => slack::note_blocks(&note, "https://s.example", &offer),
                Chat::Discord => discord::note_message(&note, "https://s.example", &offer),
                Chat::Teams => crate::teams::card_of(&note, "https://s.example", &offer),
            }
            .to_string()
        };
        [Chat::Slack, Chat::Discord, Chat::Teams].map(shown)
    };

    let turned = format!("Pay the invoice.{}Don't pay it yet.", "\n".repeat(60));
    for shown in told(&turned) {
        assert!(
            shown.contains("Pay the invoice.\\n[60 line breaks]\\nDon't pay it yet."),
            "{shown}"
        );
        assert!(shown.contains("\"Confirm\""), "{shown}");
        assert!(!shown.contains("too long"), "{shown}");
    }
    let long = format!("{}\nDon't pay it yet.", "Pay the invoice. ".repeat(200));
    for shown in told(&long) {
        assert!(!shown.contains("Don't pay"), "{shown}");
        assert!(shown.contains("too long to show whole here"), "{shown}");
        assert!(!shown.contains("\"Confirm\""), "{shown}");
        for button in ["\"Decline\"", "\"Open in Salsa\""] {
            assert!(shown.contains(button), "{button}: {shown}");
        }
        assert!(shown.contains("/app/confirmations/ap-"), "{shown}");
    }
}

/// `message_person` reaches a Salsa user in the chat they linked last; one who
/// linked none is told so, naming the chats this server has; an email no user has is refused.
#[tokio::test]
async fn a_message_goes_to_the_chat_linked_last() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _sent) = with_bots(dir.path(), [0; 32]).await;
    let boss = state
        .db
        .run(|s| {
            let identity = salsa_control::users::Identity {
                issuer: "https://idp.example".into(),
                subject: "b".into(),
                email: Some("boss@example.test".into()),
                email_verified: true,
                name: None,
            };
            s.upsert_user(&identity, 1)
        })
        .await
        .unwrap();
    let e = recipient(&state, "Boss@example.test").await.unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    assert!(
        e.message.contains("hasn't linked Slack or Discord"),
        "{}",
        e.message
    );
    let e = recipient(&state, "nobody@example.test").await.unwrap_err();
    assert_eq!(e.code, Code::Forbidden);
    let link = |chat: &str, at: i64| ChatLink {
        principal: boss.clone(),
        chat: chat.into(),
        user_id: format!("{chat}-boss"),
        workspace: String::new(),
        name: "Boss".into(),
        channel: format!("{chat}-dm"),
        linked_at: at,
    };
    let (slack, discord) = (link("slack", 10), link("discord", 20));
    state
        .db
        .run(move |s| {
            s.put_chat_link(&slack)?;
            s.put_chat_link(&discord)
        })
        .await
        .unwrap();
    let to = recipient(&state, "boss@example.test").await.unwrap();
    assert_eq!(to.chat(), Chat::Discord);
    let later = link("slack", 30);
    state
        .db
        .run(move |s| s.put_chat_link(&later))
        .await
        .unwrap();
    assert_eq!(
        recipient(&state, "boss@example.test").await.unwrap().chat(),
        Chat::Slack
    );
}

/// Slack's endpoint reads a request signed with the signing secret alone
/// (another's is 401, and nothing of it is done), answers a URL verification's challenge, and
/// drops a retry Slack sends because an answer was late.
#[tokio::test]
async fn the_slack_endpoint_answers_signed_requests_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _sent) = with_bots(dir.path(), [0; 32]).await;
    let call = |secret: &'static [u8], body: Value, retry: bool| {
        let state = state.clone();
        async move {
            let body = serde_json::to_vec(&body).unwrap();
            let now = salsa_control::store::now().to_string();
            let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
            let mut signed = format!("v0:{now}:").into_bytes();
            signed.extend_from_slice(&body);
            let sig = format!(
                "v0={}",
                salsa_ipc::hex(ring::hmac::sign(&key, &signed).as_ref())
            );
            let mut headers = HeaderMap::new();
            headers.insert("content-type", "application/json".parse().unwrap());
            headers.insert("x-slack-request-timestamp", now.parse().unwrap());
            headers.insert("x-slack-signature", sig.parse().unwrap());
            if retry {
                headers.insert("x-slack-retry-num", "1".parse().unwrap());
            }
            slack::events(
                axum::extract::State(state),
                headers,
                axum::body::Body::from(body),
            )
            .await
        }
    };
    let challenge = json!({"type": "url_verification", "challenge": "c-1"});
    let answered = call(b"signing", challenge.clone(), false).await;
    assert_eq!(answered.status(), StatusCode::OK);
    let answered = axum::body::to_bytes(answered.into_body(), 1024)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&answered).unwrap(),
        json!({"challenge": "c-1"})
    );
    let code = state.chats.slack.code("dev");
    let link = slack_said("U1", &format!("link {}", code.code));
    let refused = call(b"another", link.clone(), false).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        call(b"another", challenge, false).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let retried = call(b"signing", link, true).await;
    assert_eq!(retried.status(), StatusCode::OK);
    // Neither linked anyone: the code is still theirs to send.
    assert_eq!(state.chats.slack.redeem(&code.code).as_deref(), Some("dev"));
    assert_eq!(
        state.db.run(|s| s.chat_link("dev", "slack")).await.unwrap(),
        None
    );
}
