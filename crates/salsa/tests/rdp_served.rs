//! Files of a real RDP host through a whole `salsa serve`, by its API as a page calls it: what the
//! drive's checks (`rdp_drive.rs`) do with the adapter alone, here with the edge between them.

mod common;
mod rdp_host;

use std::time::{Duration, Instant};

use common::{Launch, serve_dev};
use rdp_host::{Hash, Made, STEP, at_host, sha256_of};
use salsa_dev::client::{Client, Event, http_request};
use salsa_dev::xrdp::XrdpEnv;
use salsa_proto::control::{ControlMessage, Open};
use serde_json::{Value, json};

/// The server, ended with the test.
struct Server(std::process::Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(self.0.id().cast_signed()),
            nix::sys::signal::Signal::SIGTERM,
        );
        let _ = self.0.wait();
    }
}

/// A session's file API, as its page calls it.
struct Page {
    url: String,
    base: String,
}

impl Page {
    async fn raw(&self, method: &str, path: &str, kind: &str, body: &[u8]) -> Vec<u8> {
        let path = format!("{}{path}", self.base);
        let headers = [("Content-Type", kind)];
        let body = (method != "GET").then_some(body);
        let (status, answer) = http_request(&self.url, method, &path, &headers, body, true)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&answer[..answer.len().min(500)]);
        assert!(
            (200..300).contains(&status),
            "{method} {path}: {status} {text}"
        );
        answer
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> Value {
        let body = serde_json::to_vec(&body).unwrap();
        let answer = self.raw(method, path, "application/json", &body).await;
        serde_json::from_slice(&answer).unwrap()
    }

    /// What `found` finds at `path`, once it does.
    async fn until<T>(&self, path: &str, found: impl Fn(&Value) -> Option<T>) -> T {
        let started = Instant::now();
        loop {
            let answer = self.call("GET", path, Value::Null).await;
            if let Some(found) = found(&answer) {
                return found;
            }
            assert!(started.elapsed() < STEP, "{path} is still {answer:#}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Sends the one file of upload `id` as far as the host asks for it, to its end.
    async fn send(&self, id: &str, made: Made) {
        let transfer = format!("/transfers/{id}");
        let mut at = 0;
        while at < made.size {
            let (offset, until) = self
                .until(&transfer, |t| {
                    let file = &t["files"][0];
                    let n = |k: &str| file[k].as_u64().unwrap();
                    (n("until") > n("offset")).then(|| (n("offset"), n("until")))
                })
                .await;
            let part = made.read(offset, (until - offset).min(1 << 20) as usize);
            at = offset + part.len() as u64;
            let path = format!("{transfer}/files/0?offset={offset}");
            self.raw("POST", &path, "application/octet-stream", &part)
                .await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_drives_files_go_through_the_server() {
    let host = XrdpEnv::start((1024, 768)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("salsa.toml");
    let (port, pin) = (host.port, &host.cert_sha256);
    std::fs::write(
        &config,
        format!(
            "[[target]]\nname = \"desk\"\nkind = \"rdp\"\nhost = \"127.0.0.1\"\nport = {port}\n\
             user = \"alice\"\npassword_ref = \"desk\"\ncert_sha256 = \"{pin}\"\nauth = \"tls\"\n"
        ),
    )
    .unwrap();
    let (server, _stdout, startup) = serve_dev(dir.path(), &config, |_| {});
    let _server = Server(server);
    let secret = std::process::Command::new("sh")
        .args([
            "-c",
            "echo unused | \"$SALSA\" secret set desk --target desk --state-dir \"$STATE\"",
        ])
        .env("SALSA", env!("CARGO_BIN_EXE_salsa"))
        .env("STATE", dir.path().join("state"))
        .status()
        .unwrap();
    assert!(secret.success());

    let swp = startup["swp"].as_str().unwrap();
    let mut client = Client::attach(swp, true, &Launch::Open("desk".into()))
        .await
        .unwrap();
    let open = Open {
        target: "desk".into(),
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        size: Some([1024, 768]),
        ..Open::default()
    };
    client.send(&ControlMessage::Open(open)).await.unwrap();
    let session = loop {
        match client.recv().await.unwrap() {
            Event::Message(ControlMessage::Opened { session_id, .. }) => break session_id,
            Event::Message(ControlMessage::Error { code, message, .. }) => {
                panic!("{code}: {message:?}")
            }
            _ => {}
        }
    };
    // The page goes on reading its session.
    tokio::spawn(async move {
        while let Ok(event) = client.recv().await {
            if let Event::Message(ControlMessage::Ping { nonce }) = event {
                let _ = client.send(&ControlMessage::Pong { nonce }).await;
            }
        }
    });
    let page = Page {
        url: startup["url"].as_str().unwrap().to_owned(),
        base: format!("/api/v1/live-sessions/{session}"),
    };
    page.until("/files", |f| {
        let ways = f["ways"].as_array()?;
        let drive = ways.iter().find(|w| w["way"] == "drive")?;
        (drive["ready"] == true)
            .then(|| assert!(drive["upload"] == true && drive["download"] == true))
    })
    .await;

    // To the host: its program reads, and the page's parts follow what it asks for.
    let up = Made {
        seed: 1,
        size: 9_000_001,
    };
    let name = "ünï 名 it's.bin";
    let body = json!({
        "direction": "upload",
        "way": "drive",
        "files": [{"name": name, "size": up.size}],
    });
    let started = page.call("POST", "/transfers", body).await;
    let path = host.mount().join("Salsa").join(name);
    let read = at_host(move || {
        let started = Instant::now();
        while !path.exists() && started.elapsed() < STEP {
            std::thread::sleep(Duration::from_millis(50));
        }
        sha256_of(&path).unwrap()
    });
    let (read, ()) = tokio::join!(read, page.send(started["id"].as_str().unwrap(), up));
    assert_eq!(read, (up.sha256(), up.size));

    // And back: a file over what is held, so that its program waits for the page.
    let down = Made {
        seed: 2,
        size: 9_000_001,
    };
    let to = host.mount().join("Salsa/back.bin");
    let write = at_host(move || std::fs::write(to, down.read(0, down.size as usize)));
    let download = async {
        let offer = page
            .until("/files", |f| {
                let copied = f["copied"].as_array()?;
                let ours = |c: &&Value| c["way"] == "drive" && c["files"][0]["name"] == "back.bin";
                let offer = copied.iter().find(ours)?;
                Some(offer["offer"].as_str()?.to_owned())
            })
            .await;
        let body = json!({"direction": "download", "way": "drive", "offer": offer});
        let transfer = page.call("POST", "/transfers", body).await;
        let data = format!("/transfers/{}/data", transfer["id"].as_str().unwrap());
        let bytes = page.raw("GET", &data, "", &[]).await;
        // Its size wasn't known when it began, so its bytes come in HTTP's chunks.
        let (mut hash, mut size, mut rest) = (Hash::default(), 0, &bytes[..]);
        loop {
            let end = rest.windows(2).position(|w| w == b"\r\n").unwrap();
            let len = std::str::from_utf8(&rest[..end]).unwrap();
            let len = usize::from_str_radix(len, 16).unwrap();
            if len == 0 {
                break (hash.hex(), size);
            }
            let data = &rest[end + 2..][..len];
            hash.update(data);
            size += len as u64;
            rest = &rest[end + 2 + len + 2..];
        }
    };
    let (wrote, got) = tokio::join!(write, download);
    wrote.unwrap();
    assert_eq!(got, (down.sha256(), down.size));
}
