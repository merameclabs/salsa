// The link way through the router: a computer that is nobody Salsa knows comes with a code, and
// the person's page is played. Included in `files_transfers_tests`.

use std::net::SocketAddr;

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Request};
use http_body_util::BodyExt;
use tower::ServiceExt;

use super::*;
use crate::Peer;

/// A computer with no sign-in, at an address of its own.
#[derive(Clone)]
struct Remote {
    app: Router,
    peer: SocketAddr,
    headers: Vec<(&'static str, String)>,
}

impl Remote {
    fn at(rig: &Rig, ip: &str) -> Self {
        Self {
            app: rig.app.clone(),
            peer: SocketAddr::new(ip.parse().unwrap(), 4000),
            headers: vec![("accept", "*/*".into())],
        }
    }

    fn browser(rig: &Rig, ip: &str) -> Self {
        let mut remote = Self::at(rig, ip);
        remote.headers = vec![("accept", "text/html,*/*;q=0.8".into())];
        remote
    }

    async fn start(&self, method: &str, path: &str, more: &[(&str, &str)], body: Body) -> axum::response::Response {
        let mut request = Request::builder().method(method).uri(path).header("host", LOGIN_HOST);
        for (k, v) in &self.headers {
            request = request.header(*k, v);
        }
        for (k, v) in more {
            request = request.header(*k, *v);
        }
        let answer = self.app.clone().oneshot(request.body(body).unwrap());
        crate::PEER.scope(Peer(self.peer), answer).await.unwrap()
    }

    async fn ask(&self, method: &str, path: &str, more: &[(&str, &str)], body: Vec<u8>) -> Got {
        let answer = self.start(method, path, more, body.into()).await;
        let (status, headers) = (answer.status(), answer.headers().clone());
        let body = answer.into_body().collect().await.unwrap().to_bytes().to_vec();
        Got { status, headers, body }
    }

    async fn get(&self, path: &str) -> Got {
        self.ask("GET", path, &[], Vec::new()).await
    }

    /// Opens the page, and keeps its cookie as a browser does.
    async fn open(&mut self, path: &str) -> Got {
        let got = self.get(path).await;
        if let Some(cookie) = cookie(&got.headers) {
            self.headers.push(("cookie", cookie));
        }
        got
    }
}

fn cookie(headers: &HeaderMap) -> Option<String> {
    let value = headers.get("set-cookie")?.to_str().unwrap();
    Some(value.split(';').next().unwrap().to_owned())
}

impl Got {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// A plain VNC target's session, whose person is known to the link's requests.
async fn vnc() -> Rig {
    let rig = rig(Kind::Vnc).await;
    let who = salsa_control::Principal::User(rig.alice_id.clone());
    (rig.state.sessions.lock().unwrap().get_mut(S).unwrap()).opener = Some(Arc::new(who));
    rig
}

impl Rig {
    /// A new address: its path.
    async fn link(&self) -> String {
        let got = self.send("POST", "link", &[], Vec::new()).await;
        assert_eq!(got.status, StatusCode::CREATED, "{}", got.json());
        let url = got.json()["url"].as_str().unwrap().to_owned();
        let path = url.strip_prefix("https://localhost:8444").unwrap_or_else(|| {
            url.strip_prefix("http://localhost:8444").expect(&url)
        });
        assert_eq!(path.len(), "/f/01234-56789".len(), "{url}");
        path.to_owned()
    }

    /// Offers `files`, and waits until the link has them.
    async fn offer(&self, files: &[(&str, usize)]) -> Value {
        let hub = self.state.sessions.lock().unwrap()[S].clone();
        let of_link = hub.files.as_ref().unwrap();
        let seen = of_link.link_offers().map_or(1, |offers| *offers.borrow());
        let files: Vec<_> = (files.iter())
            .map(|(name, size)| json!({"name": name, "size": size}))
            .collect();
        let made = self.created(json!({"direction": "upload", "way": "link", "files": files})).await;
        of_link.link_offers().unwrap().wait_for(|now| *now > seen).await.unwrap();
        made
    }

    async fn set_files(&self, files: salsa_control::inventory::Files) {
        let set = self.state.db.run(move |s| {
            let mut input = crate::app_api::tests::target_input("ops-vnc", "vnc", &["ops"]);
            input.files = Some(files.mode().to_owned());
            let entry = input.check().map_err(|e| anyhow::anyhow!(e))?;
            s.add_target(&entry, true, 2)?;
            Ok(())
        });
        set.await.unwrap();
    }

    async fn entries(&self, action: &'static str) -> Vec<Value> {
        self.state.audit.written().await;
        let entries = self.state.db.run(|s| s.audit_entries(0)).await.unwrap();
        (entries.into_iter())
            .filter(|e| e.action == action)
            .map(|e| e.detail)
            .collect()
    }
}

/// The person's page: sends the bytes of `files` of transfer `t` as they are wanted, until
/// `until` is ready.
async fn page_sends<T>(rig: &mut Rig, t: &Value, files: &[&[u8]], until: impl Future<Output = T>) -> T {
    tokio::pin!(until);
    loop {
        let wanted = tokio::select! {
            out = &mut until => return out,
            message = rig.page.recv() => super::wanted(&message.unwrap()),
        };
        let Some((file, mut from, mut to)) = wanted else { continue };
        let data = files[file as usize];
        while from < to {
            let end = to.min(from + 300_000);
            let got = rig.put(t, file as usize, from, &data[from as usize..end as usize]).await;
            if got.status != StatusCode::OK {
                break;
            }
            (from, to) = (end, got.json()["until"].as_u64().unwrap());
        }
    }
}

fn copied(m: &FilesMessage) -> Option<String> {
    match m {
        FilesMessage::Copied { offer, way, .. } if way == "link" => Some(offer.clone()),
        _ => None,
    }
}

#[tokio::test]
async fn files_a_link_is_held_by_the_first_that_opens_it() {
    let mut rig = vnc().await;
    assert_eq!(rig.way("link").await["ready"], true);
    assert_eq!(rig.get("files").await["link"], Value::Null);
    rig.offer(&[("<b>\u{202e}ünï 名 \"q\".txt", 5)]).await;
    let path = rig.link().await;
    let link = rig.get("files").await["link"].clone();
    assert_eq!(link["opened"], Value::Null, "{link}");

    // A look ahead takes nothing.
    let mut pc = Remote::browser(&rig, "192.0.2.7");
    assert_eq!(pc.ask("HEAD", &path, &[], vec![]).await.status, StatusCode::OK);
    let ahead = pc.ask("GET", &path, &[("sec-purpose", "prefetch;prerender")], vec![]).await;
    assert_eq!(ahead.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(cookie(&ahead.headers).is_none());
    // As it may be typed: on to the address as it is shown.
    let typed = path.to_uppercase().replace('-', "").replace("/F/", "/f/");
    let moved = pc.get(&typed).await;
    assert_eq!((moved.status, moved.headers["location"].to_str().unwrap()), (StatusCode::SEE_OTHER, &path[..]));

    let page = pc.open(&path).await;
    assert_eq!(page.status, StatusCode::OK);
    let set = page.headers["set-cookie"].to_str().unwrap();
    assert!(set.contains(&format!("; Path={path}; HttpOnly; SameSite=Strict")), "{set}");
    for (name, want) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        ("x-robots-tag", "noindex"),
    ] {
        assert_eq!(page.headers[name], want, "{name}");
    }
    let policy = page.headers["content-security-policy"].to_str().unwrap();
    assert!(policy.starts_with("default-src 'none';") && policy.contains("frame-ancestors 'none'"));
    let html = page.text();
    assert!(html.contains("&lt;b&gt;_ünï 名 &quot;q&quot;.txt</a> <span>5 bytes"), "{html}");
    for private in ["alice", "ops-vnc", S] {
        assert!(!html.contains(private), "{private} is on the page");
    }
    let opened = rig.get("files").await["link"]["opened"].clone();
    assert_eq!((&opened["address"], &opened["by"]), (&json!("192.0.2.7"), &json!("browser")));

    // The same browser again, and nobody else: not from its own address either.
    assert_eq!(pc.get(&path).await.status, StatusCode::OK);
    for other in [Remote::browser(&rig, "192.0.2.7"), Remote::at(&rig, "192.0.2.7"), Remote::at(&rig, "192.0.2.8")] {
        for what in ["", "/get", "/list"] {
            let got = other.get(&format!("{path}{what}")).await;
            assert_eq!(got.status, StatusCode::FORBIDDEN, "{what}");
            assert!(!got.text().contains("txt"));
        }
        let put = other.ask("PUT", &format!("{path}/x"), &[], vec![1]).await;
        assert_eq!(put.status, StatusCode::FORBIDDEN);
    }
    let told = rig.paged(|m| match m {
        FilesMessage::Notice { name, .. } => name.clone(),
        _ => None,
    });
    assert_eq!(told.await, "192.0.2.7");

    // A new one ends it, and is a command's now, by its address.
    let second = rig.link().await;
    let gone = pc.get(&path).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let shell = Remote::at(&rig, "192.0.2.9");
    let text = shell.get(&second).await.text();
    assert!(text.contains(&format!("curl -fOJ https://localhost:8444{second}/get/1-0")), "{text}");
    assert!(text.contains(&format!("curl -fT FILE https://localhost:8444{second}/\n")), "{text}");
    assert!(text.ends_with("\nOn Windows, write curl.exe in place of curl.\n"), "{text}");
    // Windows PowerShell says where it runs, and its own `curl` is another command.
    let agent = "Mozilla/5.0 (Windows NT; Windows NT 10.0; en-US) WindowsPowerShell/5.1.26100.1";
    let text = shell.ask("GET", &second, &[("user-agent", agent)], vec![]).await.text();
    assert_eq!(text.matches("curl.exe -f").count(), 2, "{text}");
    assert!(!text.contains("curl -") && !text.contains("On Windows"), "{text}");
    assert_eq!(shell.get(&second).await.status, StatusCode::OK);
    assert_eq!(pc.get(&second).await.status, StatusCode::FORBIDDEN);

    // Closed, wrong and never made look alike.
    let closed = rig.send("POST", "link/close", &[], Vec::new()).await;
    assert_eq!(closed.status, StatusCode::NO_CONTENT);
    let after = shell.get(&second).await;
    let wrong = shell.get("/f/00000-00000").await;
    assert_eq!(after.status, StatusCode::NOT_FOUND);
    assert_eq!((after.status, after.body), (wrong.status, wrong.body));
    assert_eq!(rig.get("files").await["link"], Value::Null);

    assert_eq!(rig.entries("file.link_made").await.len(), 2);
    let opened = rig.entries("file.link_opened").await;
    assert_eq!(opened[1], json!({"address": "192.0.2.9", "by": "command"}));
}

#[tokio::test]
async fn files_a_link_gives_what_the_person_offers() {
    let mut rig = vnc().await;
    let (a, b) = (noise(5 * 1024 * 1024 + 1, 3), noise(700_000, 9));
    let t = rig.offer(&[("dir/ünï 名.bin", a.len()), ("b.txt", b.len()), ("empty", 0)]).await;
    let path = rig.link().await;
    let pc = Remote::at(&rig, "192.0.2.7");
    let all = [&a[..], &b, &[]];

    let one = format!("{path}/get/1-0");
    let got = page_sends(&mut rig, &t, &all, pc.get(&one)).await;
    assert_eq!(got.status, StatusCode::OK);
    assert_eq!(got.headers["content-length"], a.len().to_string());
    let name = got.headers["content-disposition"].to_str().unwrap();
    assert!(name.ends_with("filename*=UTF-8''%C3%BCn%C3%AF%20%E5%90%8D.bin"), "{name}");
    assert!(got.body == a);
    // What broke off goes on, if it is the same file.
    let tag = got.headers["etag"].to_str().unwrap().to_owned();
    let (range, size) = (format!("bytes={}-", a.len() - 400_000), a.len());
    let asks = [("range", &range[..]), ("if-range", &tag[..])];
    let rest = page_sends(&mut rig, &t, &all, pc.ask("GET", &one, &asks, vec![])).await;
    assert_eq!(rest.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(rest.headers["content-range"], format!("bytes {}-{}/{size}", size - 400_000, size - 1));
    assert!(rest.body == a[size - 400_000..]);
    let past = pc.ask("GET", &one, &[("range", "bytes=99999999-")], vec![]).await;
    assert_eq!(past.status, StatusCode::RANGE_NOT_SATISFIABLE);
    let empty = pc.get(&format!("{path}/get/1-2")).await;
    assert_eq!((empty.status, empty.body.len()), (StatusCode::OK, 0));

    // All of them.
    let zip = page_sends(&mut rig, &t, &all, pc.get(&format!("{path}/get"))).await;
    assert_eq!(zip.headers["content-type"], "application/zip");
    for (name, data) in [("dir/ünï 名.bin", &a), ("b.txt", &b)] {
        let at = zip.body.windows(name.len()).position(|w| w == name.as_bytes()).unwrap();
        assert!(zip.body[at..].windows(data.len()).any(|w| w == &data[..]), "{name}");
    }
    assert_eq!(rig.transfer(&t).await["state"], "done");
    let done = rig.audited().await;
    assert!(done.iter().all(|d| d["way"] == "link" && d["direction"] == "upload"), "{done:?}");
    assert_eq!(done[0]["sha256"], sha(&a));

    // Nothing but what is offered, and nothing of it once it isn't.
    for what in ["get/1-3", "get/2-0", "get/../../etc/passwd", "x"] {
        assert_eq!(pc.get(&format!("{path}/{what}")).await.status, StatusCode::NOT_FOUND, "{what}");
    }
    let id = t["id"].as_str().unwrap();
    rig.send("POST", &format!("transfers/{id}/cancel"), &[], vec![]).await;
    // Asked with HEAD: a download that the end of the offer catches breaks off.
    for _ in 0..1000 {
        if pc.ask("HEAD", &one, &[], vec![]).await.status == StatusCode::NOT_FOUND {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("a withdrawn file is still given");
}

#[tokio::test]
async fn files_a_link_takes_a_file_as_fast_as_the_person_does() {
    let mut rig = vnc().await;
    let path = rig.link().await;
    let pc = Remote::at(&rig, "192.0.2.7");
    // 64 MiB from a remote that counts what was taken of them.
    let piece = noise(256 * 1024, 5);
    let size = 256 * piece.len();
    let taken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let body = {
        let (taken, piece) = (taken.clone(), Bytes::from(piece.clone()));
        Body::from_stream(futures_util::stream::iter((0..256).map(move |_| {
            taken.fetch_add(piece.len(), std::sync::atomic::Ordering::SeqCst);
            Ok::<_, std::io::Error>(piece.clone())
        })))
    };
    let put = tokio::spawn({
        let (pc, path) = (pc.clone(), format!("{path}/..%2F..%2Fco%01n.txt%20"));
        async move {
            let length = size.to_string();
            let answer = pc.start("PUT", &path, &[("content-length", &length)], body).await;
            let status = answer.status();
            (status, answer.into_body().collect().await.unwrap().to_bytes())
        }
    });
    let offer = rig.paged(copied).await;
    let about = rig.get("files").await["copied"][0].clone();
    assert_eq!((&about["offer"], &about["files"][0]["size"]), (&json!(offer), &json!(size)));
    assert_eq!(about["files"][0]["name"], "co_n.txt_");
    // Nobody takes it yet: no more than one piece is held.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(taken.load(std::sync::atomic::Ordering::SeqCst) <= 2 * piece.len());

    let t = rig.created(json!({"direction": "download", "way": "link", "offer": offer})).await;
    let answer = rig.start("GET", t["url"].as_str().unwrap(), &[], Body::empty()).await;
    assert_eq!(answer.headers()["content-length"], size.to_string());
    let mut body = answer.into_body();
    let (mut hash, mut got, mut most) = (Sha256::new(), 0, 0);
    while let Some(frame) = body.frame().await {
        let data = frame.unwrap().into_data().unwrap();
        hash.update(&data);
        got += data.len();
        most = most.max(taken.load(std::sync::atomic::Ordering::SeqCst) - got);
    }
    let mut want = Sha256::new();
    (0..256).for_each(|_| want.update(&piece));
    let want = salsa_ipc::hex(&want.finalize());
    assert_eq!((got, salsa_ipc::hex(&hash.finalize())), (size, want.clone()));
    // What is between the two: what the link holds, and a window of pieces to the download.
    assert!(most <= 5 * 1024 * 1024, "{most} bytes were on their way");
    let (status, text) = put.await.unwrap();
    assert_eq!((status, &text[..]), (StatusCode::OK, format!("Taken: {size} bytes.\n").as_bytes()));
    assert_eq!(rig.audited().await[0]["sha256"], want);

    // A remote that breaks off fails the download.
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(1);
    let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|piece| (piece, rx))
    }));
    let put = tokio::spawn({
        let (pc, path) = (pc.clone(), format!("{path}/short"));
        async move { pc.start("PUT", &path, &[("content-length", "100")], body).await.status() }
    });
    let offer = rig.paged(copied).await;
    let t = rig.created(json!({"direction": "download", "way": "link", "offer": offer})).await;
    let answer = rig.start("GET", t["url"].as_str().unwrap(), &[], Body::empty()).await;
    tx.send(Ok(Bytes::from_static(b"some"))).await.unwrap();
    drop(tx);
    assert!(answer.into_body().collect().await.is_err());
    assert_eq!(put.await.unwrap(), StatusCode::CONFLICT);
    assert_eq!(rig.transfer(&t).await["state"], "failed");
}

#[tokio::test]
async fn files_a_links_page_sends_in_parts_and_a_broken_download_goes_on() {
    let mut rig = vnc().await;
    let path = rig.link().await;
    let mut pc = Remote::browser(&rig, "192.0.2.7");
    pc.open(&path).await;
    pc.headers[0].1 = "*/*".into();
    let files = [noise(3_000_001, 3), Vec::new(), noise(40_000, 4)];
    let list: Vec<_> = (files.iter().zip(["a.bin", "none", "f/b.bin"]))
        .map(|(f, name)| json!({"name": name, "size": f.len(), "modified": 1_700_000_000}))
        .collect();
    let send = async |list: &[Value]| {
        let body = json!({ "files": list }).to_string().into_bytes();
        let got = pc.ask("POST", &format!("{path}/send"), &[], body).await;
        assert_eq!(got.status, StatusCode::OK, "{}", got.text());
        format!("{path}/send/{}", got.json()["id"])
    };
    // The page's script: sends what is wanted, in parts of a million bytes.
    let script = |at: String, files: Vec<Vec<u8>>| {
        let pc = pc.clone();
        async move {
            let mut now = pc.get(&at).await.json();
            loop {
                now = match now["state"].as_str().unwrap() {
                    "waiting" => pc.get(&at).await.json(),
                    "send" => {
                        let file = now["file"].as_u64().unwrap() as usize;
                        let from = now["offset"].as_u64().unwrap() as usize;
                        let end = files[file].len().min(from + 1_000_000);
                        let to = format!("{at}?file={file}&offset={from}");
                        pc.ask("POST", &to, &[], files[file][from..end].to_vec()).await.json()
                    }
                    _ => return now,
                }
            }
        }
    };

    // One file, whose download breaks off in the middle and goes on.
    let at = send(&list[..1]).await;
    let sends = tokio::spawn(script(at, files.to_vec()));
    let offer = rig.paged(copied).await;
    let t = rig.created(json!({"direction": "download", "way": "link", "offer": offer})).await;
    let url = t["url"].as_str().unwrap();
    let answer = rig.start("GET", url, &[], Body::empty()).await;
    let tag = answer.headers()["etag"].to_str().unwrap().to_owned();
    let mut body = answer.into_body();
    let mut got = Vec::new();
    while got.len() < 600_000 {
        got.extend(body.frame().await.unwrap().unwrap().into_data().unwrap());
    }
    drop(body);
    let goes_on = [("range", format!("bytes={}-", got.len())), ("if-range", tag)];
    let rest = rig.send("GET", url, &goes_on, Vec::new()).await;
    assert_eq!(rest.status, StatusCode::PARTIAL_CONTENT);
    got.extend(rest.body);
    assert!(got == files[0]);
    assert_eq!(sends.await.unwrap(), json!({"state": "done"}));
    assert_eq!(rig.transfer(&t).await["state"], "done");

    // Several at once: one ZIP.
    let at = send(&list).await;
    let sends = tokio::spawn(script(at, files.to_vec()));
    let offer = rig.paged(copied).await;
    let t = rig.created(json!({"direction": "download", "way": "link", "offer": offer})).await;
    let zip = rig.send("GET", t["url"].as_str().unwrap(), &[], Vec::new()).await;
    assert_eq!(zip.status, StatusCode::OK);
    for data in [&files[0], &files[2]] {
        assert!(zip.body.windows(data.len()).any(|w| w == &data[..]));
    }
    assert_eq!(sends.await.unwrap(), json!({"state": "done"}));
    let went = rig.audited().await;
    assert_eq!(went.last().unwrap()["path"], "f/b.bin");
    assert!(went.iter().all(|d| d["outcome"] == "done"), "{went:?}");

    // A form without the script.
    let form = "--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"old.txt\"\r\n\r\n\
                hello\r\n--b--\r\n";
    let kind = ("content-type", "multipart/form-data; boundary=b");
    let posts = tokio::spawn({
        let (mut pc, path) = (pc.clone(), path.clone());
        pc.headers[0].1 = "text/html".into();
        async move { pc.ask("POST", &path, &[kind], form.into()).await }
    });
    let offer = rig.paged(copied).await;
    let t = rig.created(json!({"direction": "download", "way": "link", "offer": offer})).await;
    let got = rig.send("GET", t["url"].as_str().unwrap(), &[], Vec::new()).await;
    assert_eq!(got.body, b"hello");
    assert!(posts.await.unwrap().text().contains("The file was taken"));

    // What is going ends with the address.
    let at = send(&list[..1]).await;
    let sends = tokio::spawn(script(at, files.to_vec()));
    rig.paged(copied).await;
    rig.send("POST", "link/close", &[], Vec::new()).await;
    assert!(sends.await.is_err() || rig.get("files").await["copied"] == json!([]));
}

#[tokio::test]
async fn files_a_link_goes_only_where_the_target_and_the_server_let_it() {
    use salsa_control::inventory::Files;
    let mut rig = vnc().await;
    rig.offer(&[("a", 1)]).await;
    let path = rig.link().await;
    let pc = Remote::at(&rig, "192.0.2.7");
    rig.set_files(Files::Upload).await;
    let put = format!("{path}/x");
    assert_eq!(pc.ask("PUT", &put, &[], vec![1]).await.status, StatusCode::FORBIDDEN);
    assert!(!pc.get(&path).await.text().contains("curl -fT"));
    assert_eq!(pc.ask("HEAD", &format!("{path}/get"), &[], vec![]).await.status, StatusCode::OK);
    rig.set_files(Files::Download).await;
    assert_eq!(pc.get(&format!("{path}/get")).await.status, StatusCode::FORBIDDEN);
    let text = pc.get(&path).await.text();
    assert!(!text.contains("/get") && text.contains("curl -fT"), "{text}");
    rig.set_files(Files::Off).await;
    assert_eq!(pc.get(&path).await.status, StatusCode::NOT_FOUND);
    assert_eq!(rig.send("POST", "link", &[], vec![]).await.status, StatusCode::FORBIDDEN);
    rig.set_files(Files::Both).await;
    assert_eq!(pc.get(&path).await.status, StatusCode::OK);

    // The person who opened the session may no longer use its target.
    let email = "alice@example.test";
    rig.state.db.run(move |s| s.revoke(email, "ops")).await.unwrap();
    assert_eq!(pc.get(&path).await.status, StatusCode::NOT_FOUND);

    // The server's own setting.
    let mut config = (*rig.state.config).clone();
    config.targets.files.links = false;
    rig.state.config = Arc::new(config);
    rig.app = crate::http::router(rig.state.clone());
    let off = Remote::at(&rig, "192.0.2.7");
    assert_eq!(off.get(&path).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn files_a_links_code_cant_be_guessed_at_speed() {
    let rig = vnc().await;
    let path = rig.link().await;
    let holder = Remote::at(&rig, "192.0.2.7");
    assert_eq!(holder.get(&path).await.status, StatusCode::OK);
    let thief = Remote::at(&rig, "192.0.2.66");
    for n in 0..20 {
        assert_eq!(thief.get(&format!("/f/zzzzz-{n:05}")).await.status, StatusCode::NOT_FOUND, "{n}");
    }
    // A right code says nothing more than a wrong one then.
    let wrong = thief.get("/f/zzzzz-zzzzz").await;
    let right = thief.get(&path).await;
    assert_eq!(wrong.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!((right.status, right.body), (wrong.status, wrong.body));
    // The holder isn't kept from its own, were it its network that guesses.
    for n in 0..20 {
        holder.get(&format!("/f/yyyyy-{n:05}")).await;
    }
    assert_eq!(holder.get("/f/yyyyy-zzzzz").await.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(holder.get(&path).await.status, StatusCode::OK);
}

#[tokio::test]
async fn files_a_link_lives_a_short_while_and_ends_with_its_session() {
    let rig = vnc().await;
    let path = rig.link().await;
    let pc = Remote::at(&rig, "192.0.2.7");
    let pass = async |minutes: u64| {
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(60 * minutes)).await;
        tokio::time::resume();
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    // Nobody opened it.
    pass(16).await;
    assert_eq!(pc.get(&path).await.status, StatusCode::NOT_FOUND);
    assert_eq!(rig.get("files").await["link"], Value::Null);
    // Opened, it lives while it is used.
    let path = rig.link().await;
    for _ in 0..3 {
        assert_eq!(pc.get(&path).await.status, StatusCode::OK);
        pass(20).await;
    }
    pass(11).await;
    assert_eq!(pc.get(&path).await.status, StatusCode::NOT_FOUND);

    let path = rig.link().await;
    assert_eq!(pc.get(&path).await.status, StatusCode::OK);
    let Rig { state, app: _, page, says, files, .. } = rig;
    drop((page, says, files));
    for _ in 0..1000 {
        if pc.get(&path).await.status == StatusCode::NOT_FOUND {
            drop(state);
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the address outlived its session");
}

#[tokio::test]
async fn files_a_link_bounds_what_its_holder_costs() {
    let rig = vnc().await;
    let path = rig.link().await;
    let pc = Remote::at(&rig, "192.0.2.7");
    assert_eq!(pc.get(&path).await.status, StatusCode::OK);
    // Sends that break off: after the first 20, one a second; and the last 20 can be asked about.
    tokio::time::pause();
    let began = tokio::time::Instant::now();
    for n in 1..=45 {
        let broken = futures_util::stream::iter([Err::<Bytes, _>(std::io::Error::other("gone"))]);
        let put = format!("{path}/file-{n}");
        let got = pc.start("PUT", &put, &[], Body::from_stream(broken)).await;
        assert_eq!(got.status(), StatusCode::CONFLICT);
    }
    let took = began.elapsed().as_secs();
    assert!((25..30).contains(&took), "{took} s");
    tokio::time::resume();
    let send = async |n: u32| pc.get(&format!("{path}/send/{n}")).await;
    assert_eq!(send(1).await.status, StatusCode::NOT_FOUND);
    assert_eq!(send(45).await.json()["state"], "ended");

    // Requests that wait.
    let waits: Vec<_> = (0..64)
        .map(|_| {
            let (pc, list) = (pc.clone(), format!("{path}/list?seen=1"));
            tokio::spawn(async move { pc.get(&list).await.status })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let got = pc.get(&path).await;
    assert_eq!(got.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(got.headers.contains_key("retry-after"));
    waits.iter().for_each(tokio::task::JoinHandle::abort);

    // Requests that bring a body: six at once. The next is refused, and its body dropped.
    let unread = || {
        let (held, dropped) = tokio::sync::oneshot::channel::<()>();
        let stream = futures_util::stream::poll_fn(move |_| {
            let _held = &held;
            std::task::Poll::<Option<Result<Bytes, std::io::Error>>>::Pending
        });
        (Body::from_stream(stream), dropped)
    };
    let mut going: Vec<_> = (0..6)
        .map(|n| {
            let (pc, put) = (pc.clone(), format!("{path}/held-{n}"));
            tokio::spawn(async move { pc.start("PUT", &put, &[], unread().0).await.status() })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(300)).await;
    for (method, at) in [("PUT", format!("{path}/more")), ("POST", format!("{path}/send")), ("POST", path.clone())] {
        let (body, dropped) = unread();
        let got = pc.start(method, &at, &[], body).await;
        assert_eq!(got.status(), StatusCode::SERVICE_UNAVAILABLE, "{method} {at}");
        assert!(got.headers().contains_key("retry-after"));
        assert!(dropped.await.is_err());
    }
    // What brings none goes on, and holds nothing it was sent all the same.
    assert_eq!(pc.get(&path).await.status, StatusCode::OK);
    let (sent, dropped) = unread();
    let (waiter, list) = (pc.clone(), format!("{path}/list?seen=1"));
    let wait = tokio::spawn(async move { waiter.start("GET", &list, &[], sent).await.status() });
    let gone = tokio::time::timeout(Duration::from_secs(5), dropped).await;
    assert!(gone.expect("a request that waits holds its body").is_err());
    assert!(!wait.is_finished());
    wait.abort();
    // One that ends makes room.
    going.pop().unwrap().abort();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let got = pc.ask("POST", &format!("{path}/send"), &[], b"{}".to_vec()).await;
    assert_eq!(got.status, StatusCode::BAD_REQUEST);
    going.iter().for_each(tokio::task::JoinHandle::abort);

    // A file grant lends a page the session's files, and makes no address.
    let grant = ("authorization", format!("Files {}", "A".repeat(43)));
    let got = rig.send("POST", "link", &[grant], vec![]).await;
    assert_eq!(got.status, StatusCode::UNAUTHORIZED);
    assert!(got.json()["detail"].as_str().unwrap().contains("takes no file grant"), "{}", got.json());
}
