//! What a turn that looks several times is shown. Real models send a screenshot, or a zoom, in the middle of a turn's actions to check a
//! step; answered with the turn's last screen, they took the step for failed and did it again.

use std::collections::VecDeque;

use salsa_ipc::IpcSocket;
use salsa_ipc::runner::{Outcome, Start};
use serde_json::{Value, json};

use super::error_screens_tests::{Act, Does, Edge, answer_of};
use super::*;

/// Runs one turn of `calls`, then `task_done`, on `wire`.
async fn ran(wire: Wire, calls: &[Does], acts: Vec<Act>) -> Edge {
    let done = [Does::Tool(DONE_TOOL, json!({"summary": "Filed."}))];
    let edge = Edge {
        answers: VecDeque::from([answer_of(wire, 0, calls), answer_of(wire, 1, &done)]),
        acts: VecDeque::from(acts),
        ..Edge::default()
    };
    let start = Start {
        run: "ru-1".into(),
        task: "File the expense".into(),
        target: "desk".into(),
        desktop: true,
        about: String::new(),
        also: Vec::new(),
        kind: "anthropic".into(),
        model: "model-replay".into(),
        max_turns: 10,
        resume: false,
        max_wait_s: 3600,
        skills: Vec::new(),
        guide: None,
    };
    let (ours, theirs) = IpcSocket::pair().unwrap();
    let served = tokio::spawn(edge.serve(ours));
    let mut link = Link::new(IpcSocket::from_owned(theirs).unwrap());
    let ended = run(&mut link, &start, wire)
        .await
        .unwrap_or_else(|broken| panic!("{wire:?}: {broken:?}"));
    assert_eq!(ended, (Outcome::Done, "Filed.".to_owned()), "{wire:?}");
    drop(link);
    let edge = served.await.unwrap();
    assert!(edge.answers.is_empty() && edge.acts.is_empty(), "{wire:?}");
    edge
}

/// The runner's calls of `tool`: their arguments.
fn called<'a>(edge: &'a Edge, tool: &str) -> Vec<&'a Value> {
    let of_tool = edge.calls.iter().filter(|(t, _)| t == tool);
    of_tool.map(|(_, args)| args).collect()
}

/// The turn's results as the Messages API is sent them: each one's words and images.
fn results(edge: &Edge) -> Vec<(String, Vec<String>)> {
    let messages = edge.asked[1].1["messages"].as_array().unwrap();
    let blocks = messages.last().unwrap()["content"].as_array().unwrap();
    blocks
        .iter()
        .filter(|b| b["type"] == "tool_result")
        .map(|b| {
            let items = b["content"].as_array().unwrap();
            let words = items.iter().filter_map(|i| i["text"].as_str()).collect();
            let images = items
                .iter()
                .filter_map(|i| i["source"]["data"].as_str().map(str::to_owned));
            (words, images.collect())
        })
        .collect()
}

#[tokio::test]
async fn a_look_in_the_middle_of_a_turn_shows_that_moment() {
    use Does::{Click, Look, Type};
    let turn = [Click, Type, Look, Click, Look];
    let edge = ran(Wire::Messages, &turn, vec![Act::Ran, Act::Ran]).await;
    // Two acts, each at the step the screen before it named, under its own first call's id.
    let acts = called(&edge, "act");
    let counts: Vec<usize> = acts
        .iter()
        .map(|a| a["actions"].as_array().unwrap().len())
        .collect();
    assert_eq!(counts, [2, 1]);
    assert_eq!(
        (&acts[0]["step"], &acts[1]["step"]),
        (&json!("0.1.0"), &json!("0.2.0"))
    );
    assert_ne!(acts[0]["call_id"], acts[1]["call_id"]);
    // Each screenshot is its own moment's, and no screen is sent twice.
    let (first, last) = (edge.shown[1].clone(), edge.shown[2].clone());
    let ok = || ("OK".to_owned(), Vec::new());
    assert_eq!(
        results(&edge),
        [
            ok(),
            ok(),
            (String::new(), vec![first]),
            ok(),
            (String::new(), vec![last])
        ]
    );

    // A turn that ends in an action has the last screen beside its last result, as ever.
    let edge = ran(
        Wire::Messages,
        &[Click, Look, Type],
        vec![Act::Ran, Act::Ran],
    )
    .await;
    assert_eq!(
        results(&edge)[2],
        ("OK".to_owned(), vec![edge.shown[2].clone()])
    );

    // Gemini's calls run the same way; an OpenAI computer call's actions are one act, since its
    // output holds one screenshot.
    let edge = ran(Wire::Interactions, &turn, vec![Act::Ran, Act::Ran]).await;
    assert_eq!(called(&edge, "act").len(), 2);
    let edge = ran(Wire::Responses, &turn, vec![Act::Ran]).await;
    assert_eq!(called(&edge, "act").len(), 1);
}

#[tokio::test]
async fn a_part_that_did_not_run_ends_the_turn() {
    use Does::{Broken, Click, Look, Type};
    // The screen changed after the look: what follows it doesn't run, nor what follows that.
    let turn = [Click, Look, Click, Look, Type];
    let edge = ran(Wire::Messages, &turn, vec![Act::Ran, Act::Stale]).await;
    let told = results(&edge);
    assert_eq!(told[0].0, "OK");
    assert_eq!(told[1].1, [edge.shown[1].clone()]);
    assert_eq!(
        (told[2].0.as_str(), told[3].0.as_str()),
        (NOT_RUN_STALE, NOT_RUN_STALE)
    );
    assert_eq!(told[4].0, HALT);

    // The desktop went away under the act, and it is back: nothing says that it ran, nor
    // that it didn't, and the screen now is there.
    let turn = [Click, Type, Look];
    let edge = ran(Wire::Messages, &turn, vec![Act::Cut]).await;
    let told = results(&edge);
    assert!(
        told.iter().all(|(words, _)| words == MAY_HAVE_RUN),
        "{told:?}"
    );

    // Held for the person: until they decide, the kept conversation says that it hasn't run, and
    // no longer once it is sent again, which may run it.
    let edge = ran(Wire::Messages, &[Click, Type], vec![Act::Held, Act::Ran]).await;
    let held: Vec<_> = edge
        .calls
        .iter()
        .zip(&edge.held)
        .filter(|((tool, _), _)| matches!(tool.as_str(), "act" | "wait_event"))
        .map(|((tool, _), held)| (tool.as_str(), held.clone()))
        .collect();
    assert_eq!(
        held,
        [
            ("act", None),
            ("wait_event", Some(json!(["toolu_0_0", "toolu_0_1"]))),
            ("act", None)
        ]
    );

    // Nobody answers in time: it isn't sent again, which would hold it and ask them anew, on any
    // wire; the model hears that nobody answered, which is neither a no nor a yes.
    for wire in [Wire::Messages, Wire::Responses, Wire::Interactions] {
        let edge = ran(wire, &[Click, Type], vec![Act::Lapsed]).await;
        assert_eq!(called(&edge, "act").len(), 1, "{wire:?}");
        let next = edge.asked[1].1.to_string();
        assert!(next.contains(LAPSED), "{wire:?}: {next}");
        assert!(!next.contains("approval_required"), "{wire:?}: {next}");
    }

    // The person asks again: the same act is sent again, and held anew, and runs once confirmed.
    let acts = vec![Act::LapsedAskedAgain, Act::Held, Act::Ran];
    let edge = ran(Wire::Messages, &[Click, Type], acts).await;
    let sent = called(&edge, "act");
    assert_eq!(sent.len(), 3);
    assert_eq!((sent[0], sent[0]), (sent[1], sent[2]));

    // A call that can't be run: those before it did, each look its own.
    let turn = [Click, Look, Type, Broken, Click];
    let edge = ran(Wire::Messages, &turn, vec![Act::Ran, Act::Ran]).await;
    let told = results(&edge);
    assert_eq!(told[1].1, [edge.shown[1].clone()]);
    assert_eq!(told[2], ("OK".to_owned(), Vec::new()));
    assert_eq!(told[4].0, HALT);
}

#[test]
fn a_model_hears_which_characters_a_vnc_server_may_have_dropped() {
    let typed = |text: &str| {
        let content = json!([{"type": "tool_use", "id": "toolu_1", "name": "type", "toolset_name": "computer", "input": {"text": text}}]);
        let (mut calls, _) = computer_calls(&content);
        translate(&mut calls[0], IMAGE).unwrap();
        no_key_note(&calls[0])
    };
    let note = typed("62×29 × 5 €\n").unwrap();
    assert!(note.starts_with("OK, but"), "{note}");
    assert!(note.contains("(×€)"), "{note}");
    assert_eq!(typed("plain ASCII, ~\tand\n"), None);
}

/// The parts of a turn of the computer toolset's `members`, translated: each one's first call and its end.
fn parts(members: &[(&str, Value)]) -> Vec<(usize, usize)> {
    let content: Vec<Value> = members
        .iter()
        .map(|(name, input)| {
            json!({"type": "tool_use", "id": "toolu_1", "name": name, "toolset_name": "computer", "input": input})
        })
        .collect();
    let (mut calls, _) = computer_calls(&Value::Array(content));
    for call in &mut calls {
        translate(call, IMAGE).unwrap();
    }
    let parts = parts_of(&calls);
    parts.into_iter().map(|p| (p.start, p.end)).collect()
}

#[test]
fn a_turn_is_cut_after_its_looks_but_never_in_a_drag() {
    let at = |x: u32| json!({"coordinate": [x, 100]});
    let (click, shot) = (("left_click", at(5)), ("screenshot", json!({})));
    let zoom = ("zoom", json!({"region": [0, 0, 100, 100]}));
    assert_eq!(parts(&[click.clone(), click.clone()]), [(0, 2)]);
    // Looks one after another are of the same moment.
    let turn = [
        shot.clone(),
        zoom.clone(),
        click.clone(),
        shot.clone(),
        zoom.clone(),
    ];
    assert_eq!(parts(&turn), [(0, 2), (2, 5)]);
    // A button that is let go later in the turn: an act's end would release it at the look.
    let down = ("left_mouse_down", json!({}));
    let up = ("left_mouse_up", json!({}));
    let drag = [
        click.clone(),
        down,
        ("mouse_move", at(50)),
        shot.clone(),
        up,
        shot,
        click,
    ];
    assert_eq!(parts(&drag), [(0, 6), (6, 7)]);
}
