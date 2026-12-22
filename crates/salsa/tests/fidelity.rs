//! Integration tests for terminal fidelity: mouse input through a real session, and
//! the side-effect policy's clipboard routing and dev endpoint.

use std::time::{Duration, Instant};

use salsa_dev::term::{Received, Term};
use salsa_proto::terminal::{Mouse, MouseAction, MouseButton, NoticeAction};

mod common;
use common::{Env, STEP};

/// Applies diffs until the screen has been still for 300 ms.
async fn settle(term: &mut Term) {
    term.settle(Duration::from_millis(300), STEP).await.unwrap();
}

/// Reads diffs and other messages for `d`.
async fn pump(term: &mut Term, d: Duration) {
    term.pump(d).await.unwrap();
}

/// Base64, for OSC 52 payloads.
fn b64(data: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(A[(n >> (18 - 6 * i) & 63) as usize])
            } else {
                '='
            });
        }
    }
    out
}

#[tokio::test]
async fn term_mouse_reaches_program() {
    let env = Env::start();
    let mut term = env.shell().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("mouse.bin");
    // A program in SGR mouse mode, in raw mode, recording what it reads for 2 s.
    term.type_text(&format!(
        "printf '\\e[?1000h\\e[?1006h'; stty raw -echo; echo READY-$((40+2)); timeout 2 cat > {}; \
         stty sane; printf '\\e[?1000l\\e[?1006l'\r",
        out.display()
    ))
    .await
    .unwrap();
    term.wait_text("READY-42", STEP).await.unwrap();
    // The browser learns the program wants clicks.
    term.wait_for(STEP, |t| t.modes().mouse == 2).await.unwrap();
    // A click on cell (col 10, row 5), 0-based, with 9 × 18 px cells.
    for action in [MouseAction::Press, MouseAction::Release] {
        term.mouse(Mouse {
            action,
            button: MouseButton::Left,
            mods: 0,
            x: 94,
            y: 99,
        })
        .await
        .unwrap();
    }
    term.wait_for(Duration::from_secs(5), Term::at_prompt)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&std::fs::read(&out).unwrap()),
        "\x1b[<0;11;6M\x1b[<0;11;6m"
    );
    settle(&mut term).await;
    assert_eq!(term.modes().mouse, 0, "the program turned the mouse off");
}

#[tokio::test]
async fn term_clipboard_reaches_controller_only() {
    let env = Env::start_with_terminal("osc52 = \"allow-write\"");
    let mut a = env.shell().await;
    let mut b = Term::join(&env.swp, true, &a.session_id).await.unwrap();
    settle(&mut b).await;
    let secret = "salsa-clipboard-secret";
    a.type_text(&format!(
        "printf '\\e]52;c;{}\\a'; echo CLIP-$((1+1))\r",
        b64(secret.as_bytes())
    ))
    .await
    .unwrap();
    a.wait_text("\nCLIP-2\n", STEP).await.unwrap();
    // The notice goes out when its second is up.
    let start = Instant::now();
    a.wait_for(STEP, |t| {
        t.received
            .iter()
            .any(|r| matches!(r, Received::Notice(n) if n.kind == "clipboard_write"))
    })
    .await
    .unwrap();
    assert!(start.elapsed() < Duration::from_secs(3));
    pump(&mut b, Duration::from_millis(500)).await;
    let clips: Vec<&String> = a
        .received
        .iter()
        .filter_map(|r| match r {
            Received::Clipboard(t) => Some(t),
            _ => None,
        })
        .collect();
    assert_eq!(clips, [secret]);
    let notice = a
        .received
        .iter()
        .find_map(|r| match r {
            Received::Notice(n) if n.kind == "clipboard_write" => Some(n.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(notice.action, NoticeAction::Allowed);
    assert_eq!(notice.count, 1);
    // The viewer got neither the text nor its notice.
    assert!(
        b.received.iter().all(|r| match r {
            Received::Clipboard(_) => false,
            Received::Notice(n) => n.kind != "clipboard_write",
            Received::Modes(_) => true,
        }),
        "{:?}",
        b.received
    );
    // A read is still blocked, and its notice reaches both.
    a.type_text("printf '\\e]52;c;?\\a'; echo READ-$((1+1))\r")
        .await
        .unwrap();
    a.wait_text("\nREAD-2\n", STEP).await.unwrap();
    for t in [&mut a, &mut b] {
        t.wait_for(STEP, |t| {
            t.received.iter().any(|r| {
                matches!(r, Received::Notice(n) if n.kind == "clipboard_read" && n.action == NoticeAction::Blocked)
            })
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn term_policy_events_endpoint() {
    let env = Env::start();
    let mut term = env.shell().await;
    let secret = b64(b"never-logged");
    term.type_text(&format!(
        "printf '\\e]52;c;{secret}\\a\\e]8;;javascript:alert(1)\\e\\\\x\\e]8;;\\e\\\\\\e_Gi=1;AAAA\\e\\\\'; \
         for i in $(seq 300); do printf '\\e]52;c;?\\a'; done; echo POL-$((1+1))\r"
    ))
    .await
    .unwrap();
    // The link's text, `x`, and the marker share a line.
    term.wait_text("xPOL-2\n", STEP).await.unwrap();
    settle(&mut term).await;
    let policy = env.policy(&term.session_id).await;
    let events = policy["events"].as_array().unwrap();
    // The newest 256, oldest first: the first three kinds have aged out behind 300 reads.
    assert_eq!(events.len(), 256);
    assert!(events.iter().all(|e| e["kind"] == "clipboard_read"
        && e["action"] == "blocked"
        && e["detail"] == "clipboard"
        && e["bytes"] == 9));
    let totals = &policy["totals"];
    assert_eq!(totals["clipboard_read"]["blocked"], 300);
    assert_eq!(totals["clipboard_write"]["blocked"], 1);
    assert_eq!(totals["hyperlink"]["blocked"], 1);
    assert_eq!(totals["graphics"]["blocked"], 1);
    assert_eq!(
        totals["file_transfer"],
        serde_json::json!({"blocked": 0, "allowed": 0})
    );
    assert!(!policy.to_string().contains(&secret));
    assert!(!policy.to_string().contains("alert"));

    // A fresh session lists them in order, with their details and sizes.
    let mut term = env.shell().await;
    term.type_text(&format!(
        "printf '\\e]52;c;{secret}\\a\\e]8;;javascript:alert(1)\\e\\\\x\\e]8;;\\e\\\\\\e_Gi=1;AAAA\\e\\\\'; echo POL-$((2+1))\r"
    ))
    .await
    .unwrap();
    term.wait_text("xPOL-3\n", STEP).await.unwrap();
    settle(&mut term).await;
    let policy = env.policy(&term.session_id).await;
    let got: Vec<(String, String, String, u64)> = policy["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["kind"].as_str().unwrap().to_owned(),
                e["action"].as_str().unwrap().to_owned(),
                e["detail"].as_str().unwrap().to_owned(),
                e["bytes"].as_u64().unwrap(),
            )
        })
        .collect();
    let s = |x: &str| x.to_owned();
    assert_eq!(
        got,
        [
            (s("clipboard_write"), s("blocked"), s("clipboard"), 12),
            (s("hyperlink"), s("blocked"), s("javascript"), 26),
            (s("graphics"), s("blocked"), s("kitty"), 13),
        ]
    );
    // An unknown session: 404.
    let (status, _) =
        salsa_dev::client::http_get(&env.url, "/api/dev/sessions/s-none/policy", true)
            .await
            .unwrap();
    assert_eq!(status, 404);
}
