//! The participant-list tests: numbers, names, roles and when `Watchers` goes out. The hubs
//! are real; their adapter and display processes are played ([`super::testing`]).

use salsa_control::Principal;
use salsa_control::users::User;
use salsa_proto::control::{Egress, Role, Watchers};

use super::passthrough_tests::dev_state;
use super::testing::{Conn, settle, vnc_desktop};
use super::watchers::{clean_name, name_of, watchers_for};
use super::*;

/// The `Watchers` among a connection's events so far.
fn listed(conn: &mut Conn) -> Vec<Watchers> {
    conn.take()
        .into_iter()
        .filter_map(|e| match e {
            ConnEvent::Watchers(w) => Some(*w),
            _ => None,
        })
        .collect()
}

fn user(name: Option<&str>, email: Option<&str>) -> User {
    User {
        id: "u-000000000000000000000001".into(),
        issuer: "https://idp".into(),
        subject: "s".into(),
        email: email.map(Into::into),
        email_verified: true,
        name: name.map(Into::into),
        created_at: 0,
        last_login_at: 0,
    }
}

#[tokio::test]
async fn watchers_lists_attached_slots_with_names_roles_and_numbers() {
    // Names: in login mode the user's name, else email, else id; dev in --dev; controls as
    // spaces, cut to 64 characters.
    let u = Principal::User("u-000000000000000000000001".into());
    assert_eq!(
        name_of(&u, Some(user(Some("Ann Lee"), Some("ann@x")))),
        "Ann Lee"
    );
    assert_eq!(name_of(&u, Some(user(Some("  "), Some("ann@x")))), "ann@x");
    assert_eq!(
        name_of(&u, Some(user(None, None))),
        "u-000000000000000000000001"
    );
    assert_eq!(name_of(&u, None), "u-000000000000000000000001");
    assert_eq!(name_of(&Principal::Dev, None), "dev");
    assert_eq!(clean_name("a\tb\u{7}c\nd", "x"), "a b c d");
    let long: String = "é".repeat(100);
    assert_eq!(clean_name(&long, "x").chars().count(), 64);
    assert_eq!(clean_name("\u{1b}", "u-1"), "u-1", "a blank name is the id");
    // At most 64 listed, the receiver among them, and count the total.
    let list: Vec<_> = (1..=70)
        .map(|n| (n, Role::Viewer, format!("p{n}")))
        .collect();
    let w = watchers_for(&list, 70);
    assert_eq!(w.count, 70);
    assert_eq!(w.numbers.len(), 64);
    assert_eq!(w.numbers[..63], (1..=63).collect::<Vec<_>>()[..]);
    assert_eq!(*w.numbers.last().unwrap(), 70);
    assert_eq!(w.names[63], "p70");
    assert!(w.valid());
    let w = watchers_for(&list, 5);
    assert_eq!(w.numbers, (1..=64).collect::<Vec<_>>());
    assert!(w.valid());

    // A person's desktop: numbers from 1 in the order the slots were made, kept across resume.
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    let (mut ann, link) = Conn::named("Ann");
    let a = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .unwrap();
    settle(&played.hub).await;
    let got = listed(&mut ann);
    assert_eq!(got.len(), 1);
    assert_eq!(
        (
            got[0].count,
            &got[0].numbers,
            &got[0].names,
            &got[0].roles,
            got[0].you
        ),
        (
            2,
            &vec![1, 2],
            &vec!["dev".to_owned(), "Ann".to_owned()],
            &vec![Role::Controller, Role::Viewer],
            2
        )
    );
    assert_eq!(listed(&mut opener).last().map(|w| w.you), Some(1));
    // Ann drops and resumes: number 2 still.
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: a.viewer_id.clone(),
            generation: a.generation,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(listed(&mut opener).last().map(|w| w.count), Some(1));
    let (mut ann, link) = Conn::named("Ann");
    played
        .hub
        .resume(a.viewer_id.clone(), "jkt".into(), 0, Egress::V, None, link)
        .await
        .unwrap();
    settle(&played.hub).await;
    let got = listed(&mut ann);
    assert_eq!((got[0].numbers.clone(), got[0].you), (vec![1, 2], 2));
    // A third participant is number 3.
    let (mut bo, link) = Conn::named("Bo");
    played
        .hub
        .join("jkt".into(), link, Egress::Stills)
        .await
        .unwrap();
    settle(&played.hub).await;
    let got = listed(&mut bo);
    assert_eq!((got[0].count, got[0].you), (3, 3));
    assert_eq!(listed(&mut opener).last().map(|w| w.count), Some(3));

    // An agent's desktop: its watchers, viewers; a take-over makes one the controller, in a new
    // Watchers after its Lease.
    let (agent, played) = state.agents.insert_watched_desk("dev", "desk");
    let (mut ca, link) = Conn::named("Ann");
    let a = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .unwrap();
    let (mut cb, link) = Conn::named("Bo");
    let _b = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .unwrap();
    settle(&played.hub).await;
    let got = listed(&mut cb);
    assert_eq!(
        (got[0].roles.clone(), got[0].names.clone()),
        (
            vec![Role::Viewer, Role::Viewer],
            vec!["Ann".to_owned(), "Bo".to_owned()]
        )
    );
    ca.take();
    agent.lease.take_over("dev", &a.viewer_id).await.unwrap();
    settle(&played.hub).await;
    let events = ca.take();
    let lease = events
        .iter()
        .position(|e| matches!(e, ConnEvent::Lease { .. }))
        .expect("a Lease");
    let watchers = events
        .iter()
        .position(|e| matches!(e, ConnEvent::Watchers(_)))
        .expect("a Watchers");
    assert!(lease < watchers, "Watchers after the Lease");
    let ConnEvent::Watchers(w) = &events[watchers] else {
        unreachable!()
    };
    assert_eq!(w.roles, [Role::Controller, Role::Viewer]);
    assert_eq!(
        listed(&mut cb).last().map(|w| w.roles.clone()),
        Some(vec![Role::Controller, Role::Viewer])
    );
}

#[tokio::test]
async fn a_lone_session_gets_no_watchers_message() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (played, controller) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    settle(&played.hub).await;
    assert!(listed(&mut opener).is_empty(), "alone: none");
    // A second: both get one; when it leaves, the last gets count 1, and nothing more after.
    let (mut b, link) = Conn::new();
    let attach = played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .unwrap();
    settle(&played.hub).await;
    assert_eq!(
        listed(&mut b).iter().map(|w| w.count).collect::<Vec<_>>(),
        [2]
    );
    assert_eq!(
        listed(&mut opener)
            .iter()
            .map(|w| w.count)
            .collect::<Vec<_>>(),
        [2]
    );
    played
        .hub
        .send(Cmd::Close {
            viewer_id: attach.viewer_id.clone(),
            generation: attach.generation,
        })
        .await;
    settle(&played.hub).await;
    assert_eq!(
        listed(&mut opener)
            .iter()
            .map(|w| w.count)
            .collect::<Vec<_>>(),
        [1]
    );
    // Alone again: a drop and a resume of the opener send none.
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: controller.clone(),
            generation: 1,
        })
        .await;
    settle(&played.hub).await;
    let (mut again, link) = Conn::new();
    played
        .hub
        .resume(controller.clone(), "key".into(), 0, Egress::V, None, link)
        .await
        .unwrap();
    settle(&played.hub).await;
    assert!(listed(&mut again).is_empty());
    assert!(listed(&mut opener).is_empty());
}

/// Invisible monitoring: an admin's unlisted watch is in no one's participant list but its own
/// (so no one is told of it, toasts included), nor in Live sessions'; it keeps that across a
/// resume, whose link says nothing of it. It sees the others and itself.
#[tokio::test]
async fn an_unlisted_watch_is_listed_to_no_one_but_itself() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut opener, link) = Conn::new();
    let (played, _) = vnc_desktop(state.audit.clone(), Egress::V, link).await;
    settle(&played.hub).await;
    let names = |w: &Watchers| (w.count, w.names.clone(), w.you);
    let shown = || -> Vec<String> {
        played
            .hub
            .info
            .participants()
            .into_iter()
            .map(|(_, name)| name)
            .collect()
    };

    // Eve watches unlisted: the opener hears nothing; Eve sees the opener and herself.
    let (mut eve, link) = Conn::named("Eve");
    let e = played
        .hub
        .join(
            "jkt-eve".into(),
            Link {
                unlisted: true,
                ..link
            },
            Egress::V,
        )
        .await
        .unwrap();
    settle(&played.hub).await;
    assert!(listed(&mut opener).is_empty(), "no one is told of Eve");
    assert_eq!(
        listed(&mut eve).iter().map(names).collect::<Vec<_>>(),
        [(2, vec!["dev".to_owned(), "Eve".to_owned()], 2)]
    );
    assert_eq!(shown(), ["dev"], "Live sessions doesn't list Eve");

    // Ann joins as anyone does: she and the opener see the two of them, Eve all three.
    let (mut ann, link) = Conn::named("Ann");
    played
        .hub
        .join("jkt".into(), link, Egress::V)
        .await
        .unwrap();
    settle(&played.hub).await;
    let two = (2, vec!["dev".to_owned(), "Ann".to_owned()]);
    for conn in [&mut opener, &mut ann] {
        let got = listed(conn);
        let last = got.last().expect("a Watchers");
        assert_eq!((last.count, last.names.clone()), two);
    }
    assert_eq!(
        listed(&mut eve).last().map(names),
        Some((
            3,
            vec!["dev".to_owned(), "Eve".to_owned(), "Ann".to_owned()],
            2
        ))
    );
    assert_eq!(shown(), ["dev", "Ann"]);

    // Eve drops and resumes on a new link, which says nothing of it: she is still unlisted.
    played
        .hub
        .send(Cmd::Detach {
            viewer_id: e.viewer_id.clone(),
            generation: e.generation,
        })
        .await;
    settle(&played.hub).await;
    let (mut eve, link) = Conn::named("Eve");
    played
        .hub
        .resume(
            e.viewer_id.clone(),
            "jkt-eve".into(),
            0,
            Egress::V,
            None,
            link,
        )
        .await
        .unwrap();
    settle(&played.hub).await;
    for conn in [&mut opener, &mut ann] {
        assert!(
            listed(conn)
                .iter()
                .all(|w| !w.names.contains(&"Eve".to_owned())),
            "no one is told of Eve's resume"
        );
    }
    assert_eq!(listed(&mut eve).last().map(|w| w.count), Some(3));
    assert_eq!(shown(), ["dev", "Ann"]);
}
