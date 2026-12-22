//! The folders of targets through the router, in login mode with `[admin] roles
//! = ["admin"]`: carol (admin) makes folders, grants a role on one and puts targets in them;
//! alice (floor) browses them and lists their targets; a target moved out of the folder ends her
//! session on it, as a revoked role does; a folder that holds anything is removed only when asked
//! to remove what it holds.

use std::sync::Arc;

use salsa_control::Principal;
use salsa_proto::control::CloseReason;
use serde_json::{Value, json};

use crate::admin_api::tests::admin_state;
use crate::app_api::tests::{
    Answer, LOGIN_HOST, PIN, SO, call, h, header, problem, signed_in, with,
};
use crate::hub::{Cmd, Hub};

fn ssh_doc(name: &str) -> Value {
    json!({"name": name, "kind": "ssh",
           "address": {"type": "tcp", "host": "192.0.2.10", "port": 22}, "user": "u",
           "host_trust": {"type": "pin", "sha256": PIN}, "password_ref": null,
           "max_sessions": 10, "sudo_path": "/usr/bin/sudo", "osc52": "deny",
           "osc8_schemes": ["http", "https"], "files": "both", "roles": [], "tags": []})
}

fn ok(a: &Answer, status: u16) -> String {
    assert_eq!(a.status.as_u16(), status, "{a:?}");
    a.etag.clone().unwrap_or_default()
}

fn names(a: &Answer) -> Vec<(String, Value)> {
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    a.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["name"].as_str().unwrap().to_owned(), i["group"].clone()))
        .collect()
}

fn paths(a: &Answer) -> Vec<String> {
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    a.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["path"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_folder_s_grant_reaches_its_targets_until_one_moves_out() {
    let (state, _root, _ci, _boss) = admin_state().await;
    let (carol, carol_id) = signed_in(&state, "carol", &["admin"]).await;
    let (alice, alice_id) = signed_in(&state, "alice", &["floor"]).await;
    let app = crate::http::router(state.clone());
    let as_who = |cookie: &(&'static str, String), more: &[(&'static str, String)]| {
        with(
            &with(
                &h(&[("host", LOGIN_HOST), SO]),
                std::slice::from_ref(cookie),
            ),
            more,
        )
    };
    let carol_put = |path: String, body: Value, more: Vec<(&'static str, String)>| {
        let headers = as_who(&carol, &more);
        let app = app.clone();
        async move { call(&app, "PUT", &path, &headers, Some(body.to_string())).await }
    };
    let carol_post = |path: String, body: Value| {
        let headers = as_who(&carol, &[]);
        let app = app.clone();
        async move { call(&app, "POST", &path, &headers, Some(body.to_string())).await }
    };

    // Targets put in folders, made with their parents; their settings and tags don't change.
    for (name, group) in [
        ("t-a", Some("floor-3")),
        ("t-b", Some("floor-3/east")),
        ("t-c", Some("floor-30")),
        ("t-d", None),
    ] {
        let a = carol_put(
            format!("/api/v1/admin/targets/{name}"),
            ssh_doc(name),
            vec![header("if-none-match", "*")],
        )
        .await;
        let tag = ok(&a, 201);
        assert_eq!(a.json["group"], Value::Null, "{a:?}");
        let a = carol_post(
            format!("/api/v1/admin/targets/{name}/group"),
            json!({ "group": group }),
        )
        .await;
        ok(&a, 200);
        assert_eq!(a.json["group"], json!(group), "{a:?}");
        assert_eq!(a.json["etag"], tag.as_str());
    }
    // A folder no target could have is refused where it is typed.
    let a = carol_post(
        "/api/v1/admin/targets/t-d/group".into(),
        json!({"group": "Floor 3"}),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("body", "/group")]);
    // An edit of a target's settings keeps its folder.
    let a = call(
        &app,
        "GET",
        "/api/v1/admin/targets/t-a",
        &as_who(&carol, &[]),
        None,
    )
    .await;
    let tag = ok(&a, 200);
    let a = carol_put(
        "/api/v1/admin/targets/t-a".into(),
        ssh_doc("t-a"),
        vec![header("if-match", &tag)],
    )
    .await;
    ok(&a, 200);
    assert_eq!(a.json["group"], "floor-3");

    let top = call(
        &app,
        "GET",
        "/api/v1/admin/target-groups",
        &as_who(&carol, &[]),
        None,
    )
    .await;
    assert_eq!(paths(&top), ["floor-3", "floor-30"]);
    assert_eq!(top.json["items"][0]["groups"], 1);
    assert_eq!(top.json["items"][0]["targets"], 1);
    // alice may use none of them yet.
    let list = |cookie: &(&'static str, String), uri: &str| {
        let headers = as_who(cookie, &[]);
        let (app, uri) = (app.clone(), uri.to_owned());
        async move { call(&app, "GET", &uri, &headers, None).await }
    };
    assert!(names(&list(&alice, "/api/v1/targets").await).is_empty());
    assert!(paths(&list(&alice, "/api/v1/target-groups").await).is_empty());
    // A folder below the top is named by its whole path, its `/` percent-encoded.
    let east = list(&carol, "/api/v1/admin/target-groups/floor-3%2Feast").await;
    ok(&east, 200);
    assert_eq!(east.json["path"], "floor-3/east");
    assert_eq!(east.json["name"], "east");
    assert_eq!(east.json["parent"], "floor-3");
    assert_eq!(east.json["targets"], 1);

    // floor granted on floor-3: its targets and its subfolder's are alice's, floor-30's isn't.
    let folder = list(&carol, "/api/v1/admin/target-groups/floor-3").await;
    let tag = ok(&folder, 200);
    let a = carol_put(
        "/api/v1/admin/target-groups/floor-3".into(),
        json!({"roles": ["floor"]}),
        vec![header("if-match", &tag)],
    )
    .await;
    ok(&a, 200);
    assert_eq!(a.json["roles"], json!(["floor"]));
    assert_eq!(
        names(&list(&alice, "/api/v1/targets").await),
        [
            ("t-a".to_owned(), json!("floor-3")),
            ("t-b".to_owned(), json!("floor-3/east"))
        ]
    );
    assert_eq!(
        paths(&list(&alice, "/api/v1/target-groups").await),
        ["floor-3"]
    );
    assert_eq!(
        paths(&list(&alice, "/api/v1/target-groups?parent=floor-3").await),
        ["floor-3/east"]
    );
    let own = list(&alice, "/api/v1/targets?group=floor-3").await;
    assert_eq!(names(&own), [("t-a".to_owned(), json!("floor-3"))]);
    let deep = list(&alice, "/api/v1/targets?group=floor-3&deep=true&limit=1").await;
    assert_eq!(names(&deep).len(), 1);
    let cursor = deep.json["next_cursor"].as_str().unwrap().to_owned();
    let rest = list(
        &alice,
        &format!("/api/v1/targets?group=floor-3&deep=true&limit=1&cursor={cursor}"),
    )
    .await;
    assert_eq!(names(&rest), [("t-b".to_owned(), json!("floor-3/east"))]);
    // A cursor of the folder's is refused for another query.
    let other = list(&alice, &format!("/api/v1/targets?cursor={cursor}")).await;
    problem(&other, 400, "invalid_request", &[("query", "cursor")]);
    let bad = list(&alice, "/api/v1/targets?deep=true").await;
    problem(&bad, 400, "invalid_request", &[("query", "deep")]);

    // alice's session on t-b: t-b moved out of floor-3, the sweep ends it as a revoked role's.
    let opener = Principal::User(alice_id.clone());
    let mut rx = Hub::register_live(&state.sessions, "s-alice", &alice_id, "t-b", 1, Vec::new());
    state
        .sessions
        .lock()
        .unwrap()
        .get_mut("s-alice")
        .unwrap()
        .opener = Some(Arc::new(opener));
    assert_eq!(
        crate::access::sweep_once(&state).await,
        crate::access::Ended::default()
    );
    let a = carol_post(
        "/api/v1/admin/targets/t-b/group".into(),
        json!({"group": "floor-4"}),
    )
    .await;
    ok(&a, 200);
    let ended = crate::access::sweep_once(&state).await;
    assert_eq!(ended.sessions, ["s-alice"]);
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::End(CloseReason::AccessRevoked))
    ));
    state.sessions.lock().unwrap().remove("s-alice");
    assert_eq!(
        names(&list(&alice, "/api/v1/targets").await),
        [("t-a".to_owned(), json!("floor-3"))]
    );

    // floor-3 moved under a site: its grant and its target go with it.
    let a = call(
        &app,
        "POST",
        "/api/v1/admin/target-groups/floor-3/move",
        &as_who(&carol, &[]),
        Some(json!({"to": "site-1/floor-3"}).to_string()),
    )
    .await;
    ok(&a, 200);
    assert_eq!(a.json["parent"], "site-1");
    assert_eq!(
        names(&list(&alice, "/api/v1/targets").await),
        [("t-a".to_owned(), json!("site-1/floor-3"))]
    );
    // Removing site-1 is refused, saying what it holds; asked to, its target goes to no folder.
    let site = list(&carol, "/api/v1/admin/target-groups/site-1").await;
    let site_tag = ok(&site, 200);
    let a = call(
        &app,
        "DELETE",
        "/api/v1/admin/target-groups/site-1",
        &as_who(&carol, &[header("if-match", &site_tag)]),
        None,
    )
    .await;
    problem(&a, 409, "precondition_failed", &[]);
    let detail = a.json["detail"].as_str().unwrap();
    assert!(detail.contains("1 target and 2 folders"), "{detail}");
    let a = call(
        &app,
        "DELETE",
        "/api/v1/admin/target-groups/site-1?contents=true",
        &as_who(&carol, &[header("if-match", &site_tag)]),
        None,
    )
    .await;
    ok(&a, 204);
    let t_a = list(&carol, "/api/v1/admin/targets/t-a").await;
    assert_eq!(t_a.json["group"], Value::Null);
    assert!(names(&list(&alice, "/api/v1/targets").await).is_empty());

    // A person isn't an admin: the folders' admin operations are refused.
    let a = list(&alice, "/api/v1/admin/target-groups").await;
    problem(&a, 403, "forbidden", &[]);

    // Each folder change is audited as carol, the folder its subject.
    let actions: Vec<(String, String, String)> = state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .iter()
        .map(|e| {
            let v = e.to_value();
            let field = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
            (field("actor"), field("action"), field("subject"))
        })
        .filter(|(_, action, _)| action.starts_with("target_group.") || action == "target.moved")
        .collect();
    let shown: Vec<(&str, &str, &str)> = actions
        .iter()
        .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            (carol_id.as_str(), "target.moved", "t-a"),
            (carol_id.as_str(), "target.moved", "t-b"),
            (carol_id.as_str(), "target.moved", "t-c"),
            (carol_id.as_str(), "target.moved", "t-d"),
            (carol_id.as_str(), "target_group.set", "floor-3"),
            (carol_id.as_str(), "target.moved", "t-b"),
            (carol_id.as_str(), "target_group.moved", "floor-3"),
            (carol_id.as_str(), "target_group.removed", "site-1"),
        ]
    );
}
