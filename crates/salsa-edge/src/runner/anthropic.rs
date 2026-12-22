//! Claude through the Messages API (Agents in the app), as the SDK's `ClaudeComputer` does it,
//! in the runner: the loop every run's is. Its conversation is in the Messages API's
//! shape, and a [`Wire`] carries it to the provider: as it is to Anthropic, translated to another
//! vendor's API and back ([`super::openai`]). So what follows holds for every vendor's run.
//!
//! - **A desktop:** the computer toolset (`computer_toolset_20260801`): its members are the calls'
//!   names, and each call and result carries `"toolset_name": "computer"`. A turn's calls become
//!   one `act` (its `call_id` the first call's id), at the newest step, returning the screen; the
//!   results answer each call in order: `OK`, the screen for `screenshot`, a region for `zoom`,
//!   the pointer for `cursor_position`, and the act's screen as an extra image on the last result
//!   when the turn didn't end with a screenshot. A call the runner can't translate fails (the
//!   calls before it run), and every call after it gets [`HALT`]. Nothing that didn't run says
//!   `OK`: a stale screen or a person's take-over answers each call "Not run", with the screen now.
//!   That screen is on the turn's last result, an error or not, in the loop's conversation; the
//!   Messages API takes no image in an errored result, so its wire sends it after the turn's
//!   results ([`super::screens::out_of_errors`]).
//!   Old screenshots are left out of what is sent, in batches ([`super::screens`]); the loop's
//!   conversation keeps them all.
//! - **A terminal:** three tools of the runner's own: `shell` (`shell_run`, waiting for its end),
//!   `read_file` (`fs_read`) and `write_file` (`fs_write`, over the file's current content).
//! - **A held call** (`approval_required`) waits for the person (`wait_event`) and is sent again,
//!   once: confirmed, it runs; declined, the model hears that the person declined it.
//! - **A paused session** (`paused`, `control_revoked`) waits for the hand-back, and the model
//!   hears "Not run" with the screen then.
//! - **A step only the person can do** (a sign-in, a second factor, a CAPTCHA): on a desktop,
//!   `ask_person` {kind, reason, wait_seconds}, a tool of the runner's own beside the toolset, is
//!   `request_human` on the run's session (the lease pauses; the panel shows the request), then
//!   `wait_event`'s lease form until the session is the agent's again. The model hears how it
//!   ended, with the screen then: the person took over and handed back (their presses counted),
//!   handed back without taking over, or no one came before the wait ran out. A turn's calls run
//!   in the model's order: those before the ask, then the ask; those after it don't run, since
//!   the person may have changed the screen they were meant for.
//! - **The same on a terminal**: the runner's `shell` commands aren't a
//!   tty job a person can watch, so `ask_person` first opens one, a login shell on the host's
//!   terminal (`shell_run` with `tty`), or reuses the one it opened before while its shell runs.
//!   The person watches it (`HANDLE/JOB`), takes over, does the step in it and
//!   hands back; the model hears how it ended, with the job's screen as text. The calls after
//!   the ask don't run, as on a desktop: the person may have changed what they were meant for.
//! - **The conversation**: the person's messages join it at each turn,
//!   as text blocks of theirs after the turn's results. An answer in words with no tool call
//!   waits for their reply, which is the next turn's; the run ends when the model calls
//!   [`DONE_TOOL`] alone (or answers with no words and no call). A message that came meanwhile
//!   keeps it going.
//! - **Marks on the person's view**: a run with a desktop has
//!   [`SHOW_TOOL`], a tool of the runner's own, which is `annotate` on the session of the desktop
//!   in use, in the coordinates the model's computer actions use (the image's pixels; Gemini's
//!   0–999 grid). A turn's marks are drawn before its other calls, so a circle comes before the
//!   `ask_person` it shows the place of. They last until the run's computer acts again in a later
//!   turn (the runner clears them first; a look leaves them), a `clear`, ten minutes, or the
//!   session's end, which the run's end is: so a `task_done` while they are up, before the run
//!   has waited for the person (its words, its `ask_person`), is answered [`DONE_MARKED`] once,
//!   and the model tells the person in words and waits for their reply with the marks still there. A terminal has no screen: a run with no desktop isn't offered it.
//! - **The person's skills**: a run that wasn't started from a skill is told
//!   the skills its owner may use on its targets (`Start::skills`), at the system prompt's end,
//!   and has [`SKILL_TOOL`]: the model picks one, with its inputs filled from what the person
//!   said, and the edge answers with its instructions (`Head::Skill`), or why not (an input the
//!   person hasn't given, which the model asks for in words). Its calls run after the turn's
//!   others.

use salsa_ipc::runner::{Outcome, Start};
use serde_json::{Map, Value, json};

use super::keys::{chord, salsa_key, split_chord};
use super::{Broken, Link, ToolOut, Wire, screens};

pub(crate) const TOOLSET: &str = "computer_toolset_20260801";
/// The Messages API's path, after the base URL: every request of a run goes there, with no beta.
pub(crate) const PATH: &str = "/v1/messages";
/// The desktops' image: the toolset's models take up to 2,576 px and 4,784 visual tokens.
pub(crate) const IMAGE: (u32, u32) = (1366, 768);
/// A model answer's largest size, in tokens: its thinking counts in it. Anthropic's guidance for
/// a request that isn't streamed (each of a run's is whole) is about 16,000; more risks an answer
/// that outlasts the provider's timeout ([`crate::runs::provider::PROVIDER_TIMEOUT`]).
pub(crate) const MAX_TOKENS: u32 = 16_000;
/// An act's most actions.
const MAX_ACTIONS: usize = 32;
/// Salsa holds keys for at most this long: an act releases what it holds.
const MAX_HOLD_S: f64 = 25.0;
/// How long one `wait_event` waits.
const WAIT_MS: u64 = 25_000;
/// How long a shell command may run before Salsa stops it.
const SHELL_TIMEOUT_MS: u64 = 600_000;
/// The most characters of a tool's text the model gets.
const MAX_TEXT: usize = 20_000;

pub(crate) const HALT: &str = "Not executed: an earlier computer action in this turn failed.";
const NOT_RUN_STALE: &str =
    "Not run: the screen changed since your last screenshot. This is the screen now.";
const NOT_RUN_LEASE: &str = "Not run: a person took control of the desktop or paused it, and has \
     handed it back. This is the screen now.";
const MOUSE_DOWN_NOTE: &str =
    "OK (Salsa releases the button at the end of this turn: send left_mouse_up in the same turn)";
/// [`MOUSE_DOWN_NOTE`] in Gemini's words.
const GEMINI_MOUSE_DOWN_NOTE: &str =
    "OK (Salsa releases the button at the end of this turn: send mouse_up in the same turn)";

/// The tool the model ends the run with.
pub(crate) const DONE_TOOL: &str = "task_done";
/// What the model hears when it calls [`DONE_TOOL`] beside other calls.
const DONE_NOT_ALONE: &str =
    "Not done: call task_done alone, once you have seen this turn's results.";
/// What the model hears when the person said something before the run could end.
const DONE_BUT_SAID: &str = "Not done yet: the person sent you a message, which follows. Go on with it, then call task_done again.";
/// What the model hears when it calls [`DONE_TOOL`] while its marks ([`SHOW_TOOL`]) are on the
/// person's view: they go when the task ends, before the person has seen them (a real model drew
/// where something was and ended two seconds later). Said once for the marks there now.
const DONE_MARKED: &str = "Not done yet: your marks leave the person's view when the task ends, before they have looked. Tell them in words what you showed them, and end your turn with no tool call: their reply comes as your next message. Then call task_done.";

/// How every run's system prompt says the task ends: a real
/// model ended two plain tasks of three with an answer in words, which waits for the person as a
/// question does, so the prompt says plainly that only `task_done` ends the task.
macro_rules! end_rule {
    () => {
        "When the task is done, call task_done alone, with what you did and what you found (the \
         answer, when the person asked for something) as its summary: only task_done ends the \
         task. Don't end with an answer in words and no tool call: words wait for the person's \
         reply, as a question does."
    };
}
/// What a person learns once on a desktop and a model has to be told.
/// Chromium 146 and later, drawing GTK's file chooser
/// itself (no portal: XFCE, a bare X session, Salsa's desktops), answers Enter and a double-click
/// on a file with Cancel, as Firefox 152 does: a real model spent its 50 turns there. And a form a
/// model filled again after it seemed to fail had already saved a record: a stray draft.
macro_rules! desktop_know_how {
    () => {
        "In a file chooser, type the file's path, then press Alt+O or click Open: on Linux, \
         Enter or a double-click there can cancel it. Before you create a record again, check \
         whether your last attempt already created one. "
    };
}
/// What a run with a desktop is told of [`SHOW_TOOL`]: when to mark the screen, and that a mark
/// is no substitute for asking.
macro_rules! show_rule {
    () => {
        "When you need the person to act on the screen, circle where with show_on_screen before \
         you call ask_person. When they ask where something is or what you are about to do, \
         show them on the screen as well as in words. Before an act they would want to see \
         coming, you may mark its place first. A mark is no substitute for asking or for an \
         answer in words, and it goes when the task ends: after you show them something, wait \
         for their reply before you call task_done. "
    };
}
/// [`desktop_know_how!`], for the tests.
#[cfg(test)]
pub(crate) const DESKTOP_KNOW_HOW: &str = desktop_know_how!();
/// [`end_rule!`], for the tests.
#[cfg(test)]
pub(crate) const END_RULE: &str = end_rule!();

const DESKTOP_SYSTEM: &str = concat!(
    "You operate a computer for a person, through Salsa, with the \
    computer tool. The person watches the screen, and may confirm an action Salsa holds for them, \
    pause you, or take over and hand back. Do the task they give you. When a step needs the person \
    on the computer (a sign-in, a second factor, a CAPTCHA), call ask_person: they take over, do \
    it and hand back, and you go on. Never ask for a password or a code in words. When you need \
    something else from them to go on (a choice, a detail, a decision), ask in words and end your \
    turn with no tool call: their reply comes as your next message. They may also write to you \
    while you work: their words come after your tools' results. When the task needs something to \
    come that takes a while (a page to load, an approval, a reply), call wait_for alone: Salsa \
    watches the screen for you, for hours if need be. When the task says to tell someone else \
    something (a colleague who must approve, someone who waits for a result), call \
    message_person: Salsa sends it to their chat once the person confirms it. ",
    show_rule!(),
    desktop_know_how!(),
    end_rule!()
);
const TERMINAL_SYSTEM: &str = concat!(
    "You operate a computer for a person, through Salsa: a shell on an \
    SSH host, with the shell, read_file and write_file tools. The person watches what you do, and \
    may confirm a command Salsa holds for them. Do the task they give you. When a step needs the \
    person at the terminal (a password, a second factor), call ask_person: Salsa opens a terminal \
    on the host for them, they take over, do it there and hand back, and you go on. Never ask for \
    a password or a code in words. When you need something else from them to go on (a choice, a \
    detail, a decision), ask in words and end your turn with no tool call: their reply comes as \
    your next message. They may also write to you while you work: their words come after your \
    tools' results. When the task needs something to come that takes a while (a file, a process's \
    end, an approval), call wait_for alone, with a command that exits 0 once it has: Salsa checks \
    for you, for hours if need be. When the task says to tell someone else something (a \
    colleague who must approve, someone who waits for a result), call message_person: Salsa \
    sends it to their chat once the person confirms it. ",
    end_rule!()
);

/// Runs `start`'s task to its end: the outcome and its text. A runner that resumes the run
/// (`start.resume`) loads its conversation and goes on from the model's last answer: a wait is
/// waited again (the edge kept it), words wait for the reply, and the calls of a turn the restart
/// cut are answered [`INTERRUPTED`], with the screen now.
pub(crate) async fn run(
    link: &mut Link,
    start: &Start,
    wire: Wire,
) -> Result<(Outcome, String), Broken> {
    let lane = format!("{}/main", start.run);
    // A run over several targets has a session on each, in the
    // person's order; the first is the run's own, as when it has one.
    let several = !start.also.is_empty();
    let mut sessions: Vec<Session> = std::iter::once((start.target.clone(), start.desktop))
        .chain(start.also.iter().map(|t| (t.name.clone(), t.desktop)))
        .map(|(target, desktop)| Session::new(start, &lane, &target, desktop))
        .collect();
    // The desktop the computer tool acts on: the first desktop's.
    let mut on = sessions.iter().position(|s| s.desktop).unwrap_or(0);
    let (mut messages, mut pending) = match resumed(link, start).await? {
        Some((mut messages, mut last)) => {
            if wire == Wire::Messages {
                forget_stale_thinking(&mut messages, &mut last);
            }
            (messages, Some(last))
        }
        None => (Vec::new(), None),
    };
    // A run resumed in its wait waits again with no session (the wait opens them at its end): one
    // opened here would only be closed by the wait, and shown open while the run sleeps.
    if !pending.as_ref().is_some_and(lone_wait) {
        for session in &mut sessions {
            // The target refused it: its owner's to mend, not the model's.
            if let Err(why) = session.open(link).await? {
                return Ok((Outcome::Target, why));
            }
        }
    }
    if messages.is_empty() && pending.is_none() {
        let session = &sessions[on];
        let first: Value = match (&session.png, session.desktop) {
            (Some(png), true) if several => json!([
                {"type": "text", "text": start.task},
                {"type": "text", "text": format!("The computer tool acts on {} now: this is its screen.", session.target)},
                image_block(png),
            ]),
            (Some(png), true) => json!([{"type": "text", "text": start.task}, image_block(png)]),
            _ => json!([{"type": "text", "text": start.task}]),
        };
        messages.push(json!({"role": "user", "content": first}));
    }
    let (system, tools) = prefix(start);
    let skills = !start.skills.is_empty();
    let desktop = has_desktop(start);
    // The space of the model's coordinates: Gemini's 0–999 grid, every other vendor's the image's
    // pixels, as its computer actions' ([`computer_turn`]).
    let space = if wire == Wire::Interactions {
        super::gemini::SPACE
    } else {
        "image"
    };
    // Turns are counted per waking: a wait's end starts the count again.
    let mut turns = 0;
    // Whether the person has had the marks on their view now before them while the run waited
    // for them (its words, its ask_person), or its end was held once for them ([`DONE_MARKED`]):
    // then task_done ends the run. New marks hold its end again.
    let mut seen = false;
    loop {
        let (next, resumed) = match pending.take() {
            // The model's last answer before the restart: read as an answer is, by its content.
            Some(last) => (
                next(&json!({"content": last, "stop_reason": "end_turn"})),
                true,
            ),
            None => {
                if turns >= start.max_turns {
                    return Ok((
                        Outcome::Turns,
                        format!(
                            "The run reached its limit of {} model turns",
                            start.max_turns
                        ),
                    ));
                }
                turns += 1;
                // What the person said since the last turn joins the conversation as their words.
                let said = link.hear(false).await?;
                if let Some(last) = messages.last_mut() {
                    add_words(last, &said);
                }
                let body = json!({
                    "model": start.model,
                    "max_tokens": MAX_TOKENS,
                    "system": system,
                    "messages": messages,
                    "tools": tools,
                });
                // The wire leaves old screenshots out of it and (the Messages wire) marks it for
                // the prompt cache: this body, never `messages`.
                let (status, answer) = match wire.ask(link, &start.run, body).await? {
                    Ok(answered) => answered,
                    Err(why) => return Ok((Outcome::Failed, why)),
                };
                if status != 200 {
                    let message = answer
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("no message");
                    return Ok((
                        Outcome::Failed,
                        format!("the provider answered {status}: {message}"),
                    ));
                }
                (next(&answer), false)
            }
        };
        let content = match next {
            Next::Act(content) | Next::Ask(content) if !resumed => {
                messages.push(json!({"role": "assistant", "content": content}));
                link.save(&saved(&messages)).await?;
                content
            }
            Next::Act(content) | Next::Ask(content) => {
                messages.push(json!({"role": "assistant", "content": content}));
                content
            }
            Next::End(outcome, text) => return Ok((outcome, text)),
        };
        let calls = content
            .as_array()
            .into_iter()
            .flatten()
            .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"));
        if !calls {
            // The model asked in words: the person's reply is the next turn's.
            let reply = link.hear(true).await?;
            seen = true;
            let mut user = json!({"role": "user", "content": []});
            add_words(&mut user, &reply);
            messages.push(user);
            continue;
        }
        let (done, _) = done_calls(&content);
        let waits = wait_calls(&content);
        let alone = calls_in(&content) == 1;
        let results = match (done.as_slice(), waits.as_slice()) {
            ([(id, summary)], []) if alone => {
                let said = link.hear(false).await?;
                if said.is_empty() && !seen && sessions.iter().any(|s| s.marked) {
                    // Its marks would go with the run's sessions, before the person had seen
                    // them: the model tells them in words first, and waits for their reply.
                    seen = true;
                    vec![result(id, false, vec![text_block(DONE_MARKED)], true)]
                } else if said.is_empty() {
                    let text = if summary.trim().is_empty() {
                        match said_of(&content) {
                            last if last.trim().is_empty() => NO_LAST_WORD.to_owned(),
                            last => last,
                        }
                    } else {
                        summary.clone()
                    };
                    return Ok((Outcome::Done, text));
                } else {
                    let mut user = json!({"role": "user", "content": [result(id, false, vec![text_block(DONE_BUT_SAID)], true)]});
                    add_words(&mut user, &said);
                    messages.push(user);
                    continue;
                }
            }
            // A wait alone: the edge holds it; the run's next turn is the first of a new waking.
            ([], [(id, input)]) if alone => {
                let (content, error) = wait_for(link, &mut sessions, &mut on, start, input).await?;
                turns = 0;
                vec![result(id, false, content, error)]
            }
            _ if resumed => interrupted(&content, &sessions[on]),
            // Each call of task_done or wait_for beside others (or again) is answered, as every
            // call must be.
            (done, waits) => {
                // A turn's messages to people go first, each on the run's first
                // session; then its other calls, as a turn's are.
                let mut results = Vec::new();
                for call in content
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|b| is_message(b))
                {
                    results.push(message_person(link, &sessions[0], call).await?);
                }
                // Its marks, before its other calls: a circle shows
                // where the person is asked to act before the ask. Those of an earlier turn go
                // before the computer acts again ([`computer_turn`]).
                let shows = if desktop {
                    calls_of(&content, is_show)
                } else {
                    Vec::new()
                };
                let rest = without_own(&content, skills, desktop);
                for session in &mut sessions {
                    session.drawn_now = false;
                }
                for (id, input) in shows {
                    let (text, error) = show(link, &mut sessions[on], space, &input).await?;
                    // New marks hold the run's end again; a refused draw left the old ones.
                    seen &= error || !sessions[on].marked;
                    results.push(result(&id, false, vec![text_block(&text)], error));
                }
                // An ask for the person waits for them, with the marks before them.
                seen |= content
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|b| b.get("name").and_then(Value::as_str) == Some(ASK_TOOL));
                if calls_in(&rest) > 0 {
                    results.extend(if several {
                        several_turn(link, &mut sessions, &mut on, &rest).await?
                    } else if start.desktop {
                        desktop_turn(link, &mut sessions[0], &rest).await?
                    } else {
                        terminal_turn(link, &mut sessions[0], &rest).await?
                    });
                }
                results.extend(
                    done.iter()
                        .map(|(id, _)| result(id, false, vec![text_block(DONE_NOT_ALONE)], true)),
                );
                results.extend(
                    waits
                        .iter()
                        .map(|(id, ..)| result(id, false, vec![text_block(WAIT_NOT_ALONE)], true)),
                );
                let picked = if skills {
                    skill_calls(&content)
                } else {
                    Vec::new()
                };
                for (id, input) in picked {
                    let (text, error) = link.skill(&Value::Object(input)).await?;
                    results.push(result(&id, false, vec![text_block(&text)], error));
                }
                after_turn(link, &mut sessions, &mut results).await?;
                results
            }
        };
        messages.push(json!({"role": "user", "content": results}));
    }
}

/// What every request of `start`'s run begins with: its system prompt and its tools. The provider
/// reads them from its prompt cache from the run's second request on ([`super::cache`]), which
/// needs each request's to be the one before's, byte for byte: so they are made from the run's
/// targets, limits and skills alone, the tools in one order, with no time, id or counter in them.
/// A run asks with no beta: the toolset needs none, and nothing is asked of the API but an answer.
pub(crate) fn prefix(start: &Start) -> (String, Value) {
    let (system, mut tools): (String, Value) = if !start.also.is_empty() {
        (several_system_of(start), several_tools(start))
    } else if start.desktop {
        (
            DESKTOP_SYSTEM.to_owned(),
            json!([{"type": TOOLSET}, ask_tool(true), show_tool(), wait_tool(true, start.max_wait_s), message_tool(), done_tool()]),
        )
    } else {
        (TERMINAL_SYSTEM.to_owned(), terminal_tools(start.max_wait_s))
    };
    let system = system + &skills_system(start);
    if !start.skills.is_empty()
        && let Some(list) = tools.as_array_mut()
    {
        // Before task_done, which is last.
        list.insert(list.len().saturating_sub(1), skill_tool(start));
    }
    (system, tools)
}

/// What a resumed runner goes on from: the conversation before the model's last answer, and that
/// answer's content; `None` for a run that saved none (or a runner that doesn't resume).
async fn resumed(link: &mut Link, start: &Start) -> Result<Option<(Vec<Value>, Value)>, Broken> {
    if !start.resume {
        return Ok(None);
    }
    let Some(saved) = link.load().await? else {
        return Ok(None);
    };
    let mut messages: Vec<Value> = saved
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    match messages.pop() {
        Some(last) if last.get("role").and_then(Value::as_str) == Some("assistant") => {
            let content = last.get("content").cloned().unwrap_or(json!([]));
            Ok(Some((messages, content)))
        }
        _ => Ok(None),
    }
}

/// What a resumed run's conversation, on the Messages wire, may still hold of the model's thinking.
/// The kept conversation says each screenshot in words
/// ([`saved`]), which Claude's check of an edited history reads as a change to what the model
/// thought on: every thinking block after the first of them is invalid, and a request that sent
/// one back would be refused. So a conversation that held a screenshot goes on with none of its
/// thinking, the last answer's too, as after a batch of old screenshots leaves
/// ([`screens::leave_old_out`]); its words and tool calls stay. A terminal's, which is kept as it
/// was sent, keeps all of it.
fn forget_stale_thinking(messages: &mut [Value], last: &mut Value) {
    fn held_a_screenshot(v: &Value) -> bool {
        match v {
            Value::Object(map) => {
                map.get("text").and_then(Value::as_str) == Some(IMAGE_LEFT_OUT)
                    || map.values().any(held_a_screenshot)
            }
            Value::Array(items) => items.iter().any(held_a_screenshot),
            _ => false,
        }
    }
    if !messages.iter().any(held_a_screenshot) {
        return;
    }
    for message in messages {
        if message.get("role").and_then(Value::as_str) == Some("assistant") {
            screens::forget_thinking(message.get_mut("content"));
        }
    }
    screens::forget_thinking(Some(last));
}

/// The conversation as the run keeps it: its images left out (each said in words), since a
/// resumed runner gives the model the screen as it is then, and the store keeps text.
pub(crate) fn saved(messages: &[Value]) -> Value {
    fn without_images(v: &Value) -> Value {
        match v {
            Value::Object(map) if map.get("type").and_then(Value::as_str) == Some("image") => {
                text_block(IMAGE_LEFT_OUT)
            }
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(k, v)| (k.clone(), without_images(v)))
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.iter().map(without_images).collect()),
            other => other.clone(),
        }
    }
    json!({"messages": messages.iter().map(without_images).collect::<Vec<_>>()})
}

/// What a kept conversation says in place of a screenshot.
pub(crate) const IMAGE_LEFT_OUT: &str =
    "(A screenshot was here: Salsa doesn't keep screenshots when it saves a run.)";

/// What each call of a turn a restart cut hears.
pub(crate) const INTERRUPTED: &str = "Not known: Salsa restarted while this turn ran, so this \
     call may or may not have run. Look before you go on.";

/// Whether a call is the computer toolset's (a desktop's), not one of the runner's own tools.
fn of_toolset(block: &Value) -> bool {
    block.get("toolset_name").and_then(Value::as_str) == Some("computer")
}

/// At a turn's end, each session a call of the turn found ended under the run
/// is opened again, as a resumed run opens its own,
/// rather than left for the model to call at every turn: the model hears it after the turn's last
/// result, with a desktop's screen now. One that an act or a screenshot found was opened again
/// there, and its result said so.
async fn after_turn(
    link: &mut Link,
    sessions: &mut [Session],
    results: &mut [Value],
) -> Result<(), Broken> {
    for session in sessions.iter_mut() {
        let mut shown = None;
        if link.take_expired(&session.handle) {
            match session.reopen(link).await? {
                Ok(()) => {
                    shown = session.png.clone().filter(|_| session.desktop);
                    session.said = Some(session.reopened(false));
                }
                Err(why) => session.said = Some(why),
            }
        }
        let Some(text) = session.said.take() else {
            continue;
        };
        if let Some(Value::Array(last)) = results.last_mut().and_then(|r| r.get_mut("content")) {
            last.push(text_block(&text));
            if let Some(png) = shown {
                last.push(image_block(&png));
            }
        }
    }
    Ok(())
}

/// The answers to a turn's calls that a restart of Salsa cut: [`INTERRUPTED`] for each, the
/// screen now on the last on a desktop.
fn interrupted(content: &Value, session: &Session) -> Vec<Value> {
    let mut results: Vec<Value> = content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .map(|b| {
            let id = b.get("id").and_then(Value::as_str).unwrap_or_default();
            result(id, of_toolset(b), vec![text_block(INTERRUPTED)], true)
        })
        .collect();
    if let (Some(png), Some(Value::Array(last))) = (
        &session.png,
        results.last_mut().and_then(|r| r.get_mut("content")),
    ) {
        last.push(image_block(png));
    }
    results
}

/// The person's messages, each a text block at the end of the user message `user`.
fn add_words(user: &mut Value, said: &[String]) {
    if let Some(content) = user.get_mut("content").and_then(Value::as_array_mut) {
        content.extend(said.iter().map(|t| text_block(t)));
    }
}

/// Whether `block` is a call of [`DONE_TOOL`] (a computer toolset's member of the name isn't).
fn is_done(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("tool_use")
        && block.get("name").and_then(Value::as_str) == Some(DONE_TOOL)
        && block.get("toolset_name").is_none()
}

/// The [`DONE_TOOL`] calls in an answer's content (each one's id and summary), and whether it has
/// other tool calls.
fn done_calls(content: &Value) -> (Vec<(String, String)>, bool) {
    let mut done = Vec::new();
    let mut others = false;
    for block in content.as_array().into_iter().flatten() {
        if is_done(block) {
            let of = |p: &str| block.pointer(p).and_then(Value::as_str).unwrap_or_default();
            done.push((of("/id").to_owned(), of("/input/summary").to_owned()));
        } else if block.get("type").and_then(Value::as_str) == Some("tool_use") {
            others = true;
        }
    }
    (done, others)
}

/// An answer's content without its calls of the runner's own tools that the loop answers itself:
/// [`DONE_TOOL`], [`WAIT_TOOL`], [`MESSAGE_TOOL`], with `skills` (the run was told of some)
/// [`SKILL_TOOL`], and with `desktop` (the run has one) [`SHOW_TOOL`].
fn without_own(content: &Value, skills: bool, desktop: bool) -> Value {
    Value::Array(
        content
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| {
                !is_done(b)
                    && !is_wait(b)
                    && !is_message(b)
                    && !(skills && is_skill(b))
                    && !(desktop && is_show(b))
            })
            .cloned()
            .collect(),
    )
}

/// The tool the model picks one of the person's skills with.
pub(crate) const SKILL_TOOL: &str = "use_skill";

/// What the system prompt says of the person's skills, at its end: nothing when it has none.
pub(crate) fn skills_system(start: &Start) -> String {
    if start.skills.is_empty() {
        return String::new();
    }
    let mut text = String::from(
        "\n\nThe person has taught Salsa skills: tasks written down with their instructions, \
         each listed below by its name, what it is for, and its inputs. When what they ask of you \
         is one of these, call use_skill with its name and each of its inputs, filled from what \
         they said, and then follow the instructions it gives you. When they haven't said an \
         input, ask them for it in words, with no tool call, before you call use_skill: never \
         make one up. Their skills:",
    );
    for skill in &start.skills {
        text.push_str(&format!("\n- {}: {}", skill.name, skill.description));
        if !skill.inputs.is_empty() {
            text.push_str(&format!(" (inputs: {})", skill.inputs.join(", ")));
        }
    }
    text
}

/// [`SKILL_TOOL`]'s definition: its `name` one of the run's skills'.
pub(crate) fn skill_tool(start: &Start) -> Value {
    let names: Vec<&str> = start.skills.iter().map(|k| k.name.as_str()).collect();
    json!({
        "name": SKILL_TOOL,
        "description": "Use one of the person's skills (the system prompt lists them): Salsa gives you its instructions, which you then follow. Fill each of its inputs from what the person said; ask them in words first for one they haven't said.",
        "input_schema": {"type": "object", "properties": {
            "name": {"type": "string", "enum": names, "description": "The skill's name."},
            "inputs": {"type": "object", "additionalProperties": {"type": "string"}, "description": "Each of the skill's inputs, by its name, as the person said it."},
        }, "required": ["name", "inputs"]},
    })
}

/// Whether `block` is a call of [`SKILL_TOOL`].
fn is_skill(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("tool_use")
        && block.get("name").and_then(Value::as_str) == Some(SKILL_TOOL)
        && block.get("toolset_name").is_none()
}

/// The [`SKILL_TOOL`] calls in an answer's content: each one's id and input.
fn skill_calls(content: &Value) -> Vec<(String, Map<String, Value>)> {
    calls_of(content, is_skill)
}

fn done_tool() -> Value {
    json!({
        "name": DONE_TOOL,
        "description": "End the task: call it alone, once the task is done, with what you did and what you found as its summary. Only this ends the task: an answer in words with no tool call waits for the person's reply. Don't call it to ask the person something: ask in words, with no tool call.",
        "input_schema": {"type": "object", "properties": {"summary": {"type": "string", "description": "What you did, and the answer when the person asked for something, in a few sentences, for the person."}}, "required": ["summary"]},
    })
}

/// What an answer asks of the loop.
#[derive(Debug, PartialEq)]
pub(super) enum Next {
    /// Its content has tool calls to run.
    Act(Value),
    /// It said something with no tool call: the person's reply comes next.
    Ask(Value),
    /// The run ends: how, and its last words.
    End(Outcome, String),
}

/// What the run says at its end when the model ended its turn with no words.
pub(crate) const NO_LAST_WORD: &str = "The model ended its turn without saying anything.";

/// Reads an answer by its `stop_reason` first, then its content. A turn the model didn't end
/// itself runs none of its tool calls: a call cut off at the token limit, or by a refusal, may
/// parse as a whole one with half its input.
pub(super) fn next(answer: &Value) -> Next {
    let content = answer.get("content").cloned().unwrap_or(json!([]));
    let calls = content
        .as_array()
        .into_iter()
        .flatten()
        .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"));
    let reason = answer
        .get("stop_reason")
        .and_then(Value::as_str)
        .unwrap_or("");
    // What it had said is a step already: the edge makes one of every answer's text. The model
    // gave up (declined, cut off, out of context): its own end, which another try may not meet.
    let failed = |why: String| Next::End(Outcome::Model, why);
    match reason {
        "tool_use" | "end_turn" | "stop_sequence" if calls => Next::Act(content),
        "end_turn" | "stop_sequence" | "tool_use" => {
            if said_of(&content).trim().is_empty() {
                Next::End(Outcome::Done, NO_LAST_WORD.to_owned())
            } else {
                Next::Ask(content)
            }
        }
        "max_tokens" => failed(format!(
            "The model's answer was cut off at its limit of {MAX_TOKENS} tokens, before it \
             finished: nothing of that turn was run."
        )),
        "refusal" => {
            let detail = |name: &str| {
                answer
                    .pointer(&format!("/stop_details/{name}"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            };
            let mut why = "The model declined to go on with the task".to_owned();
            if let Some(category) = detail("category") {
                why.push_str(&format!(" ({category})"));
            }
            match detail("explanation") {
                Some(explanation) => why.push_str(&format!(": {explanation}")),
                None => why.push('.'),
            }
            failed(why)
        }
        "model_context_window_exceeded" => failed(
            "The task outgrew the model's context window: nothing of that turn was run.".into(),
        ),
        // Salsa's runs don't handle it: not the model giving up.
        other => Next::End(
            Outcome::Failed,
            format!(
                "The model's answer stopped for a reason Salsa's runs don't handle ({other}): \
                 nothing of that turn was run."
            ),
        ),
    }
}

/// The text blocks of an answer, joined.
fn said_of(content: &Value) -> String {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

fn terminal_tools(max_wait_s: u64) -> Value {
    json!([
        {
            "name": "shell",
            "description": "Run a command with /bin/sh -c on the SSH host, in the account's home, and get its output and exit status. It may run for up to 10 minutes.",
            "input_schema": {"type": "object", "properties": {"command": {"type": "string", "description": "The command."}}, "required": ["command"]},
        },
        {
            "name": "read_file",
            "description": "Read a file on the SSH host, by its absolute path.",
            "input_schema": {"type": "object", "properties": {"path": {"type": "string", "description": "The file's absolute path."}}, "required": ["path"]},
        },
        {
            "name": "write_file",
            "description": "Write a whole file on the SSH host, by its absolute path, replacing what it held.",
            "input_schema": {"type": "object", "properties": {"path": {"type": "string", "description": "The file's absolute path."}, "content": {"type": "string", "description": "The whole new content."}}, "required": ["path", "content"]},
        },
        ask_tool(false),
        wait_tool(false, max_wait_s),
        message_tool(),
        done_tool(),
    ])
}

/// The runner's tool for a message to a person: `message_person` on the edge,
/// which the policy decides (the built-in holds it for the person), sent to the chat they linked
/// (Microsoft Teams, Slack or Discord).
pub(crate) const MESSAGE_TOOL: &str = "message_person";
const MESSAGE_ABOUT: &str = "Send a message to someone other than the person you work for, in \
     their chat (Microsoft Teams, Slack or Discord): a colleague who must approve something, someone who waits for a result. Name \
     them by their email: a Salsa user's, or an address Salsa's admin allowed. Salsa holds the \
     message until the person you work for confirms it, then sends it; the result says whether it \
     went. Put what they need in text, and a page they should open (a request, a record) in link. \
     Send it once: don't send it again while it waits.";
/// What the model hears when the person declined a message.
const MESSAGE_DECLINED: &str = "Not sent: the person you work for declined this message.";

fn message_tool() -> Value {
    json!({
        "name": MESSAGE_TOOL,
        "description": MESSAGE_ABOUT,
        "input_schema": {"type": "object", "properties": {
            "to": {"type": "string", "description": "The person's email: a Salsa user's, or an address Salsa's admin allowed."},
            "text": {"type": "string", "description": "The message, for them: what it is about and what they should do, in plain words (up to 2,000 characters)."},
            "link": {"type": "string", "description": "An https link for them to open, if there is one."},
        }, "required": ["to", "text"]},
    })
}

/// Whether `block` is a call of [`MESSAGE_TOOL`].
fn is_message(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("tool_use")
        && block.get("name").and_then(Value::as_str) == Some(MESSAGE_TOOL)
        && block.get("toolset_name").is_none()
}

/// Carries out a `message_person` call on `session` (the run's first): its result, held for the
/// person as an acting call is.
async fn message_person(link: &mut Link, session: &Session, call: &Value) -> Result<Value, Broken> {
    let id = call.get("id").and_then(Value::as_str).unwrap_or_default();
    let input = call.get("input").cloned().unwrap_or(json!({}));
    let mut args = json!({});
    for key in ["to", "text", "link"] {
        if let Some(v) = input.get(key).filter(|v| !v.is_null()) {
            args[key] = v.clone();
        }
    }
    let (text, error) = match acting(link, session, MESSAGE_TOOL, session.args(args)).await? {
        Acted::Declined => (MESSAGE_DECLINED.to_owned(), true),
        Acted::Done(out) if out.is_error => {
            (format!("Not sent: {}: {}", out.code(), out.message()), true)
        }
        Acted::Done(out) => (
            format!(
                "Sent to {} in {}.",
                out.sc.get("to").and_then(Value::as_str).unwrap_or("them"),
                out.sc
                    .get("chat")
                    .and_then(Value::as_str)
                    .and_then(crate::chat::Chat::parse)
                    .map_or("their chat", crate::chat::Chat::name)
            ),
            false,
        ),
        Acted::LeaseReturned(_) => (
            "Not sent: a person had the session meanwhile. Send it again if it is still needed."
                .to_owned(),
            true,
        ),
    };
    Ok(result(id, false, vec![text_block(&text)], error))
}

/// The runner's tool that draws on the person's view of the run's desktop:
/// `annotate` on its session, never in the desktop's pixels.
pub(crate) const SHOW_TOOL: &str = "show_on_screen";
/// How long a run's marks last at most: annotate's longest. The runner clears them sooner, at its
/// next turn's computer actions.
const SHOW_TTL_MS: u64 = crate::marks::MAX_TTL_MS;
/// [`SHOW_TOOL`]'s description, of the person's view of `$view`.
macro_rules! show_about {
    ($view:literal) => {
        concat!(
            "Draw on the person's view of ",
            $view,
            " (never on the computer itself, and your screenshots don't show it): circle or box \
             what you mean, point at it, or leave a short note beside it, in the coordinates your \
             computer actions use. Use it to show where they must act before you call \
             ask_person, where something is when they ask, or what you are about to do. A mark \
             is no substitute for asking or for an answer in words. Your marks stay until your \
             computer acts in a later turn, until clear, until the task ends, or for ten minutes."
        )
    };
}
const SHOW_ABOUT: &str = show_about!("the screen");
/// [`SHOW_ABOUT`], in a run over several targets.
const SHOW_SEVERAL: &str = show_about!("the desktop the computer tool acts on");

fn show_tool() -> Value {
    show_tool_about(SHOW_ABOUT)
}

/// [`SHOW_TOOL`], its description `about`.
pub(super) fn show_tool_about(about: &str) -> Value {
    let point = json!({"type": "object", "properties": {"x": {"type": "integer"}, "y": {"type": "integer"}}, "required": ["x", "y"]});
    json!({
        "name": SHOW_TOOL,
        "description": about,
        "input_schema": {"type": "object", "properties": {
            "marks": {"type": "array", "maxItems": crate::marks::MAX_MARKS, "items": {"type": "object", "properties": {
                "type": {"type": "string", "enum": ["circle", "box", "point", "note"], "description": "circle or box take rect; point and note take at."},
                "rect": {"type": "object", "properties": {"x": {"type": "integer"}, "y": {"type": "integer"}, "width": {"type": "integer"}, "height": {"type": "integer"}}, "required": ["x", "y", "width", "height"], "description": "The top-left corner and size of what you circle or box."},
                "at": point,
                "text": {"type": "string", "description": "A note's words, for the person (up to 280 characters)."},
                "label": {"type": "string", "description": "A few words beside the mark (up to 64 characters): what it is."},
            }, "required": ["type"]}},
            "clear": {"type": "boolean", "description": "Remove your earlier marks first; alone, it only removes them."},
        }},
    })
}

/// Whether `block` is a call of [`SHOW_TOOL`].
fn is_show(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("tool_use")
        && block.get("name").and_then(Value::as_str) == Some(SHOW_TOOL)
        && block.get("toolset_name").is_none()
}

/// Whether `start`'s run has a desktop: only then is it offered [`SHOW_TOOL`].
fn has_desktop(start: &Start) -> bool {
    start.desktop || start.also.iter().any(|t| t.desktop)
}

/// Carries out a [`SHOW_TOOL`] call on `session` (the desktop in use), its coordinates in `space`
/// (the computer actions'): its result's text, and whether it is an error.
async fn show(
    link: &mut Link,
    session: &mut Session,
    space: &str,
    input: &Map<String, Value>,
) -> Result<(String, bool), Broken> {
    let mut args = json!({"space": space, "ttl_ms": SHOW_TTL_MS});
    for key in ["marks", "clear"] {
        if let Some(v) = input.get(key).filter(|v| !v.is_null()) {
            args[key] = v.clone();
        }
    }
    let out = link.call("annotate", session.args(args)).await?;
    if out.is_error {
        return Ok((
            format!("Not shown: {}: {}", out.code(), out.message()),
            true,
        ));
    }
    let count = out.sc.get("count").and_then(Value::as_u64).unwrap_or(0);
    session.marked = count > 0;
    session.drawn_now = true;
    Ok((
        match count {
            0 => "Your marks are gone from the person's view.".to_owned(),
            1 => "The person sees your mark, over the screen.".to_owned(),
            n => format!("The person sees your {n} marks, over the screen."),
        },
        false,
    ))
}

/// Clears the marks the run drew on `session` in an earlier turn, before its computer acts again
/// there: what they pointed at may move. A look (a screenshot, a zoom) leaves them. What the edge
/// answers is no matter to the model: the marks end with their time or the session in any case.
async fn clear_marks(link: &mut Link, session: &mut Session) -> Result<(), Broken> {
    if session.marked && !session.drawn_now {
        session.marked = false;
        link.call("annotate", session.args(json!({"clear": true})))
            .await?;
    }
    Ok(())
}

/// The runner's tool for a long wait: the edge holds it, closing the run's
/// session, and checks for the model at each `check_every` with no model call: on a desktop the
/// screen (a change from the wait's first look), on a terminal a command (its exit 0).
pub(crate) const WAIT_TOOL: &str = "wait_for";
/// `wait_for`'s `check_every`: its least, its largest and its default, in seconds.
pub(crate) const CHECK_EVERY_S: (u64, u64, u64) = (2, 86_400, 60);
/// The longest `what` and `command`, in characters.
pub(crate) const MAX_WHAT: usize = 200;
pub(crate) const MAX_COMMAND: usize = 4000;
const WAIT_NOT_ALONE: &str =
    "Not run: call wait_for alone, once you have seen this turn's results.";
const WAIT_DESKTOP: &str = "Wait for something that takes a while to come on the computer: a \
     window, a page, an approval, a reply. Salsa closes your session and looks at the screen for \
     you every check_every seconds, without you; it gives you the computer back once the screen \
     differs from its first look, when the wait runs out (until), or when the person wakes you or \
     writes to you. Then look, and go on or call wait_for again. Make the screen show what you \
     wait for first (a page that reloads itself, a window in front), since Salsa only looks. Call \
     it alone, as your turn's only call. A wait may last hours or days, and survives Salsa's \
     restart.";
const WAIT_TERMINAL: &str = "Wait for something that takes a while to come on the host: a file, \
     a process's end, a service's answer. Salsa closes your session and runs command for you every \
     check_every seconds (/bin/sh -c, in the account's home, for at most a minute each time), \
     without you; it gives you the session back once command exits 0, when the wait runs out \
     (until), or when the person wakes you or writes to you, with command's output then. Then go \
     on, or call wait_for again. Call it alone, as your turn's only call. A wait may last hours or \
     days, and survives Salsa's restart.";

pub(crate) fn wait_tool(desktop: bool, max_wait_s: u64) -> Value {
    let (least, most, default) = CHECK_EVERY_S;
    let mut properties = json!({
        "what": {"type": "string", "description": "What you wait for, in a few words: the person sees it while you wait."},
        "check_every": {"type": "integer", "minimum": least, "maximum": most, "description": format!("Seconds between checks: {least} to {most}, {default} by default.")},
        "until": {"type": "integer", "minimum": 1, "maximum": max_wait_s, "description": format!("The longest wait, in seconds: at most {max_wait_s}, which is also the default.")},
    });
    let mut required = vec!["what"];
    if !desktop {
        properties["command"] = json!({"type": "string", "description": "A shell command that exits 0 once what you wait for has come, such as test -e /path/to/file."});
        required.push("command");
    }
    json!({
        "name": WAIT_TOOL,
        "description": if desktop { WAIT_DESKTOP } else { WAIT_TERMINAL },
        "input_schema": {"type": "object", "properties": properties, "required": required},
    })
}

/// Whether `block` is a call of [`WAIT_TOOL`].
fn is_wait(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("tool_use")
        && block.get("name").and_then(Value::as_str) == Some(WAIT_TOOL)
        && block.get("toolset_name").is_none()
}

/// The [`WAIT_TOOL`] calls in an answer's content: each one's id and input.
/// How many tool calls an answer's content makes.
fn calls_in(content: &Value) -> usize {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .count()
}

/// Whether an answer's content is a `wait_for` called alone: the wait the edge holds.
fn lone_wait(content: &Value) -> bool {
    calls_in(content) == 1 && content.as_array().into_iter().flatten().any(is_wait)
}

fn wait_calls(content: &Value) -> Vec<(String, Map<String, Value>)> {
    calls_of(content, is_wait)
}

/// The calls in an answer's content that `which` picks: each one's id and input.
fn calls_of(content: &Value, which: fn(&Value) -> bool) -> Vec<(String, Map<String, Value>)> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| which(b))
        .map(|b| {
            (
                b.get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                b.get("input")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// `wait_for`'s input as the edge's wait (`{what, check_every, until, command}`), or why it isn't
/// one, for the model. `what` is one line.
pub(crate) fn wait_args(
    input: &Map<String, Value>,
    desktop: bool,
    max_wait_s: u64,
) -> Result<Value, String> {
    let what = match input.get("what") {
        Some(Value::String(what)) => what.split_whitespace().collect::<Vec<_>>().join(" "),
        _ => return Err("wait_for needs what, a string: what you wait for".into()),
    };
    if what.is_empty() || what.chars().count() > MAX_WHAT {
        return Err(format!("what must be 1 to {MAX_WHAT} characters"));
    }
    let (least, most, default) = CHECK_EVERY_S;
    let whole = |name: &str, least: u64, most: u64, default: u64| match input.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_u64()
            .filter(|n| (least..=most).contains(n))
            .ok_or_else(|| {
                format!("{name} must be a whole number of seconds from {least} to {most}")
            }),
    };
    let check_every = whole("check_every", least, most, default)?;
    let until = whole("until", 1, max_wait_s, max_wait_s)?;
    let command = match (input.get("command"), desktop) {
        (None | Some(Value::Null), true) => None,
        (Some(_), true) => {
            return Err("command is a terminal's: on a desktop Salsa looks at the screen".into());
        }
        (Some(Value::String(c)), false)
            if !c.trim().is_empty() && c.chars().count() <= MAX_COMMAND =>
        {
            Some(c.clone())
        }
        (_, false) => {
            return Err(format!(
                "wait_for needs command, 1 to {MAX_COMMAND} characters: a shell command that exits 0 once what you wait for has come"
            ));
        }
    };
    Ok(json!({"what": what, "check_every": check_every, "until": until, "command": command}))
}

/// A duration in words: `45 s`, `3 min`, `2 h 5 min`, `3 d 4 h`.
pub(crate) fn span(seconds: u64) -> String {
    match seconds {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 86_400 => match (s / 3600, s % 3600 / 60) {
            (h, 0) => format!("{h} h"),
            (h, m) => format!("{h} h {m} min"),
        },
        s => match (s / 86_400, s % 86_400 / 3600) {
            (d, 0) => format!("{d} d"),
            (d, h) => format!("{d} d {h} h"),
        },
    }
}

/// What the model hears of a wait's end (the edge's answer to [`Link::wait`]).
pub(crate) fn wait_words(answer: &Map<String, Value>, desktop: bool) -> (String, bool) {
    let n = |k: &str| answer.get(k).and_then(Value::as_u64).unwrap_or(0);
    let s = |k: &str| answer.get(k).and_then(Value::as_str).unwrap_or_default();
    if let Some(error) = answer.get("error").and_then(Value::as_str) {
        return (format!("Salsa couldn't wait: {error}"), true);
    }
    let (checks, waited) = (n("checks"), span(n("waited_s")));
    let after = format!(
        "after {waited} and {checks} check{}",
        if checks == 1 { "" } else { "s" }
    );
    let mut text = match s("why") {
        "came" if desktop => format!("The screen changed, {after}. This is the screen now."),
        "came" => format!("It came: the command exited 0, {after}."),
        "over" => format!("The wait ran out with no change, {after}."),
        "refused" => format!(
            "Salsa can't check for you: the person's policy holds or denies your command, so no check runs it unattended ({after}). Wait with another command, or go on."
        ),
        "woken" => format!("The person woke you, {after}: look now."),
        "message" => format!("The person wrote to you, {after}: their words follow."),
        other => format!("The wait ended ({other}), {after}."),
    };
    if !desktop {
        match answer.get("exit_code").and_then(Value::as_i64) {
            Some(code) => text.push_str(&format!(" The command's last check exited {code}.")),
            None if !s("check").is_empty() => {
                text.push_str(&format!(" The command's last check: {}.", s("check")))
            }
            None => {}
        }
        let output = s("output").trim_end();
        if !output.is_empty() {
            text.push_str(&format!(" Its output:\n{}", clip(output)));
        }
    }
    (text, false)
}

/// Carries out `wait_for`: the edge holds the wait ([`Link::wait`]), with every session of the run
/// closed; then they all open again. In a run over several targets the wait names the target its
/// check is on (`target`), and the model hears its end with the screen of the desktop in use: the
/// waited one, when the wait was on a desktop, which the computer tool moves to (`on`). Its
/// result's content, and whether it is an error.
async fn wait_for(
    link: &mut Link,
    sessions: &mut [Session],
    on: &mut usize,
    start: &Start,
    input: &Map<String, Value>,
) -> Result<(Vec<Value>, bool), Broken> {
    let several = sessions.len() > 1;
    // The session its check is on: the run's one, or the one its target names.
    let waited = if several {
        input
            .get("target")
            .and_then(Value::as_str)
            .and_then(|name| sessions.iter().position(|s| s.target == name))
            .ok_or_else(|| {
                let names: Vec<&str> = sessions.iter().map(|s| s.target.as_str()).collect();
                format!(
                    "wait_for needs target, one of {}: the target Salsa checks",
                    names.join(", ")
                )
            })
    } else {
        Ok(0)
    };
    let parsed = waited.and_then(|n| {
        let mut args = wait_args(input, sessions[n].desktop, start.max_wait_s)?;
        if several {
            args["target"] = sessions[n].target.clone().into();
        }
        Ok((n, args))
    });
    let (text, error, waited) = match parsed {
        Ok((n, args)) => {
            let (text, error) = wait_words(&link.wait(&args).await?, sessions[n].desktop);
            (text, error, Some(n))
        }
        Err(why) => (why, true, None),
    };
    // A wait refused leaves the sessions as they were: open, or not yet for a run resumed in its
    // wait, which opens them now as an ended wait does.
    if error && sessions.iter().all(|s| !s.handle.is_empty()) {
        return Ok((vec![text_block(&text)], true));
    }
    let mut failed = Vec::new();
    for session in sessions.iter_mut() {
        if let Err(why) = session.open(link).await? {
            failed.push(why);
        }
    }
    if !failed.is_empty() {
        return Ok((
            vec![text_block(&format!("{text} {}.", failed.join(". ")))],
            true,
        ));
    }
    if let Some(n) = waited.filter(|n| sessions[*n].desktop) {
        *on = n;
    }
    let mut content = vec![text_block(&text)];
    let shown = sessions.get(*on).filter(|s| s.desktop);
    if let Some((session, png)) = shown.and_then(|s| Some((s, s.png.as_ref()?))) {
        if several {
            content.push(text_block(&format!(
                "The computer tool acts on {}: this is its screen.",
                session.target
            )));
        }
        content.push(image_block(png));
    }
    Ok((content, error))
}

/// What the model is told of a run over several targets, before the
/// list of its targets.
const SEVERAL_SYSTEM: &str = concat!(
    "You operate computers for a person, through Salsa: this task spans \
    several targets, each a session of its own, listed below. On a desktop, use the computer tool: \
    it acts on one desktop at a time, the one named in your first message (use_desktop moves it to \
    another, and shows that one's screen). On an SSH host, use the shell, read_file and write_file \
    tools, naming the target in each call. The person watches what you do, may confirm an action \
    Salsa holds for them, pause you, or take over a session and hand it back. Do the task they \
    give you. When a step needs the person (a sign-in, a password, a second factor, a CAPTCHA), \
    call ask_person with the target it is on: they take over, do it and hand back, and you go on. \
    Never ask for a password or a code in words. When you need something else from them to go on \
    (a choice, a detail, a decision), ask in words and end your turn with no tool call: their reply \
    comes as your next message. They may also write to you while you work: their words come after \
    your tools' results. When the task needs something to come that takes a while (an approval, a \
    reply, a file, a page), call wait_for alone, naming the target to check: Salsa checks for you, \
    for hours if need be. When the task says to tell someone else something (a colleague who must \
    approve, someone who waits for a result), call message_person: Salsa sends it to their \
    chat once the person confirms it. ",
    desktop_know_how!(),
    end_rule!()
);

/// The tool that moves the computer tool to another of a run's desktops.
pub(crate) const USE_DESKTOP: &str = "use_desktop";

/// The system prompt of a run over several targets: [`SEVERAL_SYSTEM`] and its targets, each
/// with what it is.
pub(crate) fn several_system_of(start: &Start) -> String {
    let mut text = SEVERAL_SYSTEM.to_owned();
    if has_desktop(start) {
        text.push_str(show_rule!());
    }
    text.push_str("\n\nYour targets:");
    text.push_str(&format!(
        "\n- {}: {}",
        start.target,
        about_of(start.desktop, &start.about)
    ));
    for t in &start.also {
        text.push_str(&format!(
            "\n- {}: {}",
            t.name,
            about_of(t.desktop, &t.about)
        ));
    }
    text
}

fn about_of(desktop: bool, about: &str) -> String {
    match (about.is_empty(), desktop) {
        (false, _) => about.to_owned(),
        (true, true) => "a desktop".to_owned(),
        (true, false) => "a shell on an SSH host".to_owned(),
    }
}

/// The tools of a run over several targets: the computer toolset when it has a desktop (and
/// [`USE_DESKTOP`] when it has more than one), the terminal tools with a `target` when it has an
/// SSH host, `ask_person` and `wait_for` with a `target`, and `task_done`.
pub(crate) fn several_tools(start: &Start) -> Value {
    let all: Vec<(&str, bool)> = std::iter::once((start.target.as_str(), start.desktop))
        .chain(start.also.iter().map(|t| (t.name.as_str(), t.desktop)))
        .collect();
    let names = |desktop: Option<bool>| -> Vec<&str> {
        all.iter()
            .filter(|(_, d)| desktop.is_none_or(|want| *d == want))
            .map(|(n, _)| *n)
            .collect()
    };
    let (desktops, hosts) = (names(Some(true)), names(Some(false)));
    let mut tools = Vec::new();
    if !desktops.is_empty() {
        tools.push(json!({"type": TOOLSET}));
    }
    if desktops.len() > 1 {
        tools.push(json!({
            "name": USE_DESKTOP,
            "description": "Move the computer tool to another of your desktops: its calls act on that one from now on. The result is its screen.",
            "input_schema": {"type": "object", "properties": {
                "target": {"type": "string", "enum": desktops, "description": "The desktop's target."},
            }, "required": ["target"]},
        }));
    }
    if !hosts.is_empty() {
        let target =
            json!({"type": "string", "enum": hosts, "description": "The SSH host's target."});
        for mut tool in terminal_tools(0)
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|t| {
                matches!(
                    t["name"].as_str(),
                    Some("shell" | "read_file" | "write_file")
                )
            })
        {
            tool["input_schema"]["properties"]["target"] = target.clone();
            if let Some(required) = tool["input_schema"]["required"].as_array_mut() {
                required.insert(0, json!("target"));
            }
            tools.push(tool);
        }
    }
    let mut ask = ask_tool(!desktops.is_empty());
    ask["description"] = json!(ASK_SEVERAL);
    ask["input_schema"]["properties"]["target"] =
        json!({"type": "string", "enum": names(None), "description": "The target the step is on."});
    if let Some(required) = ask["input_schema"]["required"].as_array_mut() {
        required.insert(0, json!("target"));
    }
    tools.push(ask);
    if !desktops.is_empty() {
        let mut show = show_tool();
        show["description"] = json!(SHOW_SEVERAL);
        tools.push(show);
    }
    // wait_for on the target its check is on: a command on an SSH host, the screen on a desktop.
    let mut wait = wait_tool(hosts.is_empty(), start.max_wait_s);
    wait["description"] = json!(WAIT_SEVERAL);
    wait["input_schema"]["properties"]["target"] = json!({"type": "string", "enum": names(None), "description": "The target Salsa checks for you."});
    if !hosts.is_empty() {
        wait["input_schema"]["properties"]["command"]["description"] = json!(
            "On an SSH host, and only there: a shell command that exits 0 once what you wait for has come, such as test -e /path/to/file."
        );
    }
    wait["input_schema"]["required"] = json!(["target", "what"]);
    tools.push(wait);
    tools.push(message_tool());
    tools.push(done_tool());
    Value::Array(tools)
}

const WAIT_SEVERAL: &str = "Wait for something that takes a while to come on one of your targets: a file, a process's end, a window, a page, an approval, a reply. Name the target Salsa checks. On an SSH host, Salsa runs command for you every check_every seconds (/bin/sh -c, in the account's home, for at most a minute each time) until it exits 0; on a desktop it looks at the screen every check_every seconds until it differs from its first look (make the screen show what you wait for first: a page that reloads itself, a window in front), and takes no command. Every session of the task closes while you wait, without you; Salsa gives them all back once the change comes, when the wait runs out (until), or when the person wakes you or writes to you, with the command's output, or the screen of the desktop in use (the waited one, if it is a desktop). Then go on, or call wait_for again. Call it alone, as your turn's only call. A wait may last hours or days, and survives Salsa's restart.";

const ASK_SEVERAL: &str = "Ask the person you work for to do a step only they can, on one of your targets: sign in, type a password, enter a second factor, solve a CAPTCHA, approve or decide something. Salsa shows them your reason and pauses you on that target; they take over, do it, and hand it back (on an SSH host, in a terminal Salsa opens for them: a login shell your shell commands don't run in, so say in reason what to run or type). The result then says what came of it: what they did, or that no one came before the wait ran out. Ask only when you can't go on without them, and make it your turn's last call: Salsa runs your calls before it, then asks, and runs none after it. Wait for the result: don't ask again while it waits.";

/// What a call after a failed or unrun one hears, in a run over several targets.
const SEVERAL_HALT: &str = "Not run: an earlier call in this turn failed or didn't run. Look at \
     its result first.";
const SEVERAL_AFTER_ASK: &str = "Not run: it came after ask_person in this turn, and the person \
     may have changed what it was meant for. Look at ask_person's result, and send it again if it \
     is still needed.";

/// Whether `block` is a call of the computer tool (a toolset member's, or the one tool's).
fn is_computer(block: &Value) -> bool {
    computer_calls(&json!([block])).0.len() == 1
}

/// The results of a turn of a run over several targets, in the model's order: each run of
/// computer calls one act on the desktop in use (`on`, an index of `sessions`); `use_desktop`
/// moves it; a terminal tool runs on the host its `target` names; `ask_person` asks on the target
/// it names, and the calls after it don't run. After a call that failed on a desktop (its state
/// is no longer what the model saw), none of the rest runs.
async fn several_turn(
    link: &mut Link,
    sessions: &mut [Session],
    on: &mut usize,
    content: &Value,
) -> Result<Vec<Value>, Broken> {
    let blocks: Vec<&Value> = content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .collect();
    let mut out = Vec::new();
    let mut stop: Option<&str> = None;
    let mut i = 0;
    while i < blocks.len() {
        let block = blocks[i];
        let id = block.get("id").and_then(Value::as_str).unwrap_or_default();
        let name = block
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let computer = is_computer(block);
        if let Some(text) = stop {
            let text = if name == ASK_TOOL && text == SEVERAL_AFTER_ASK {
                ONE_ASK
            } else {
                text
            };
            out.push(result(id, computer, vec![text_block(text)], true));
            i += 1;
            continue;
        }
        if computer {
            // The run of computer calls from here: one act.
            let mut end = i;
            while end < blocks.len() && is_computer(blocks[end]) {
                end += 1;
            }
            let group = Value::Array(blocks[i..end].iter().map(|b| (*b).clone()).collect());
            i = end;
            let (calls, _) = computer_calls(&group);
            let results = match sessions.get_mut(*on).filter(|s| s.desktop) {
                Some(session) => computer_turn(link, session, calls, &[]).await?,
                None => calls
                    .iter()
                    .map(|c| {
                        result(
                            &c.id,
                            c.toolset,
                            vec![text_block("Not run: this task has no desktop")],
                            true,
                        )
                    })
                    .collect(),
            };
            if results
                .iter()
                .any(|r| r.get("is_error") == Some(&json!(true)))
            {
                stop = Some(SEVERAL_HALT);
            }
            out.extend(results);
            continue;
        }
        i += 1;
        let input = block.get("input").cloned().unwrap_or(json!({}));
        let target = input
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let found = sessions.iter().position(|s| s.target == target);
        let named = |desktop: Option<bool>| {
            let names: Vec<&str> = sessions
                .iter()
                .filter(|s| desktop.is_none_or(|d| s.desktop == d))
                .map(|s| s.target.as_str())
                .collect();
            format!("target must name one of {}", names.join(", "))
        };
        match name {
            USE_DESKTOP => match found.filter(|n| sessions[*n].desktop) {
                Some(n) => {
                    *on = n;
                    let session = &mut sessions[n];
                    let mut content = vec![text_block(&format!(
                        "The computer tool acts on {} now. This is its screen.",
                        session.target
                    ))];
                    if let Some(png) = observe(link, session, None).await?.or(session.png.clone()) {
                        content.push(image_block(&png));
                    }
                    out.push(result(id, false, content, false));
                }
                None => out.push(result(
                    id,
                    false,
                    vec![text_block(&named(Some(true)))],
                    true,
                )),
            },
            ASK_TOOL => {
                stop = Some(SEVERAL_AFTER_ASK);
                let Some(n) = found else {
                    out.push(result(id, false, vec![text_block(&named(None))], true));
                    continue;
                };
                let session = &mut sessions[n];
                if session.desktop {
                    let input = input.as_object().cloned().unwrap_or_default();
                    let (content, error) = ask_person(link, session, &input).await?;
                    out.push(result(id, false, content, error));
                } else {
                    let (text, error) = terminal_call(link, session, name, &input, id).await?;
                    out.push(result(id, false, vec![text_block(&clip(&text))], error));
                }
            }
            "shell" | "read_file" | "write_file" => match found.filter(|n| !sessions[*n].desktop) {
                Some(n) => {
                    let (text, error) =
                        terminal_call(link, &mut sessions[n], name, &input, id).await?;
                    out.push(result(id, false, vec![text_block(&clip(&text))], error));
                }
                None => out.push(result(
                    id,
                    false,
                    vec![text_block(&named(Some(false)))],
                    true,
                )),
            },
            _ => out.push(result(
                id,
                false,
                vec![text_block(&format!("Salsa has no tool named {name}"))],
                true,
            )),
        }
    }
    Ok(out)
}

/// The runner's tool for a step only the person can do: `request_human` on the run's session (on
/// a terminal, in a tty job of its own that the person drives).
pub(crate) const ASK_TOOL: &str = "ask_person";
/// `ask_person`'s kinds: `request_human`'s.
const ASK_KINDS: [&str; 5] = ["login", "2fa", "captcha", "approval", "other"];
/// How long `ask_person` waits for a person by default, and at least and at most, in seconds:
/// `request_human`'s `timeout_ms`.
const ASK_WAIT_S: (u64, u64, u64) = {
    use crate::mcp::tools::{DEFAULT_REQUEST_MS, MAX_REQUEST_MS, MIN_REQUEST_MS};
    (
        DEFAULT_REQUEST_MS / 1000,
        MIN_REQUEST_MS / 1000,
        MAX_REQUEST_MS / 1000,
    )
};

/// The command of the terminal `ask_person` opens for the person on an SSH host: the account's
/// login shell.
pub(crate) const PERSON_SHELL: &str = "exec \"${SHELL:-/bin/sh}\" -l";
/// The size of that terminal.
const PERSON_TTY: (u32, u32) = (100, 30);

const ASK_DESKTOP: &str = "Ask the person you work for to do a step only they can: sign in, enter a second factor, solve a CAPTCHA, approve or decide something. Salsa shows them your reason and pauses you; they take over, do it, and hand the computer back. The result then says what came of it: what they did, or that no one came before the wait ran out and the computer is yours again. Ask only when you can't go on without them, and make it your turn's last call: Salsa runs your calls before it, then asks, and runs none after it (the person may change the screen). Wait for the result: don't ask again while it waits.";
const ASK_TERMINAL: &str = "Ask the person you work for to do a step only they can: type a password (sudo's, say), enter a second factor, approve or decide something. Salsa opens a terminal on the host for them, a login shell of the account's (your shell commands don't run in it), shows them your reason and pauses you; they take over, do it there, and hand the session back. Say in reason what to run or type. The result then says what came of it, with the terminal's screen: what they did, or that no one came before the wait ran out and the session is yours again. Ask only when you can't go on without them, and make it your turn's last call: Salsa runs none of your calls after it. Wait for the result: don't ask again while it waits.";

/// `ask_person`'s definition, for a desktop's run or a terminal's.
pub(crate) fn ask_tool(desktop: bool) -> Value {
    json!({
        "name": ASK_TOOL,
        "description": if desktop { ASK_DESKTOP } else { ASK_TERMINAL },
        "input_schema": {"type": "object", "properties": {
            "kind": {"type": "string", "enum": ASK_KINDS, "description": "What you need: login (sign in), 2fa (a second factor), captcha, approval (they approve or decide something), or other."},
            "reason": {"type": "string", "description": "What you need them to do and why, in a sentence or two the person reads (at most 500 bytes)."},
            "wait_seconds": {"type": "integer", "minimum": ASK_WAIT_S.1, "maximum": ASK_WAIT_S.2, "description": "How long to wait for them before you may act again: 600 if left out."},
        }, "required": ["kind", "reason"]},
    })
}

/// `ask_person`'s input as `request_human`'s arguments, or why it isn't one. Line breaks and
/// other control characters in the reason become spaces: the person reads it on one line.
pub(crate) fn ask_args(input: &Map<String, Value>) -> Result<Value, String> {
    let kind = input
        .get("kind")
        .and_then(Value::as_str)
        .filter(|k| ASK_KINDS.contains(k))
        .ok_or("kind must be login, 2fa, captcha, approval or other")?;
    let reason: String = input
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("reason must say what you need the person to do".into());
    }
    let most = salsa_proto::control::MAX_REQUEST_REASON_BYTES;
    if reason.len() > most {
        return Err(format!(
            "reason is {} bytes; it must be at most {most}: say it shorter",
            reason.len()
        ));
    }
    let (default, least, longest) = ASK_WAIT_S;
    let wait_s = match input.get("wait_seconds") {
        None | Some(Value::Null) => default,
        Some(v) => v
            .as_u64()
            .filter(|s| (least..=longest).contains(s))
            .ok_or_else(|| {
                format!("wait_seconds must be a whole number of seconds from {least} to {longest}")
            })?,
    };
    Ok(json!({"kind": kind, "reason": reason, "timeout_ms": wait_s * 1000}))
}

/// What the model hears once a desktop's session is back with it after `ask_person`
/// ([`ask_words`]), before the screen.
pub(crate) fn ask_answer(sc: &Map<String, Value>, asked: Option<&str>) -> String {
    let mut text = ask_words(sc, asked, "computer");
    text.push_str(" This is the screen now.");
    text
}

/// How the request ended, from the lease wait's result (`request`, `human_activity`), for its
/// request `asked` (its id; `None` when a person already held the session, and nothing was
/// asked); `what` is what the person was given: the computer, or a terminal's session.
pub(crate) fn ask_words(sc: &Map<String, Value>, asked: Option<&str>, what: &str) -> String {
    let request = sc
        .get("request")
        .filter(|r| asked.is_some() && r.get("id").and_then(Value::as_str) == asked);
    let state = request
        .and_then(|r| r.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let activity = sc.get("human_activity").and_then(Value::as_object);
    let count = |k: &str| {
        activity
            .and_then(|a| a.get(k))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let took = activity
        .and_then(|a| a.get("took_control"))
        .and_then(Value::as_bool)
        == Some(true);
    let did = format!(
        "{} key presses, {} pointer presses and {} pastes",
        count("key_presses"),
        count("pointer_presses"),
        count("pastes")
    );
    match (asked, state) {
        (Some(_), "expired") => format!(
            "No one came before your request ran out: nothing was done for you, and the {what} \
             is yours again."
        ),
        (Some(_), "declined") => format!(
            "The person handed the {what} back without taking over: they didn't do what you \
             asked."
        ),
        (Some(_), "closed") => "The session ended before anyone came.".to_owned(),
        _ if took => format!(
            "The person took over and has handed the {what} back ({did}). See for yourself what \
             they did before you go on."
        ),
        (None, _) => format!(
            "A person already had the {what}, and has handed it back: Salsa didn't ask for \
             anything more."
        ),
        _ => format!("The person has handed the {what} back without taking over."),
    }
}

/// Carries out a desktop's `ask_person` ([`ask_and_wait`]): its result's content, with the
/// screen then, and whether it is an error.
async fn ask_person(
    link: &mut Link,
    session: &mut Session,
    input: &Map<String, Value>,
) -> Result<(Vec<Value>, bool), Broken> {
    let args = match ask_args(input) {
        Ok(args) => args,
        Err(why) => return Ok((vec![text_block(&why)], true)),
    };
    let (id, back) = match ask_and_wait(link, session, args).await? {
        Ok(asked) => asked,
        Err(why) => return Ok((vec![text_block(&why)], true)),
    };
    let mut content = vec![text_block(&ask_answer(&back.sc, id.as_deref()))];
    session.saw(&back);
    if back.png.is_none() {
        observe(link, session, None).await?;
    }
    if let Some(png) = &session.png {
        content.push(image_block(png));
    }
    Ok((content, false))
}

/// `request_human` on the run's session with `args`, then the lease's wait until the session is
/// the agent's again (the hand-back, or the request's expiry): the request's id (`None` when a
/// person already held the session) and the wait's result; or why it couldn't, for the model.
async fn ask_and_wait(
    link: &mut Link,
    session: &Session,
    args: Value,
) -> Result<Result<(Option<String>, ToolOut), String>, Broken> {
    let asked = link.call("request_human", session.args(args)).await?;
    // A person holds the session already: they are there, and the wait is for their hand-back.
    if asked.is_error && asked.code() != "control_revoked" {
        return Ok(Err(format!(
            "Salsa couldn't ask for a person: {}: {}",
            asked.code(),
            asked.message()
        )));
    }
    let id = asked
        .sc
        .get("request")
        .and_then(|r| r.get("id"))
        .and_then(Value::as_str)
        .filter(|_| !asked.is_error)
        .map(str::to_owned);
    let back = loop {
        let waited = link
            .call("wait_event", session.args(json!({"timeout_ms": WAIT_MS})))
            .await?;
        if waited.is_error && waited.code() != "timeout" {
            return Ok(Err(format!(
                "Salsa couldn't wait for the person: {}: {}",
                waited.code(),
                waited.message()
            )));
        }
        if waited.sc.get("event").and_then(Value::as_str) == Some("lease_returned") {
            break waited;
        }
    };
    Ok(Ok((id, back)))
}

/// Carries out a terminal's `ask_person`: the person's terminal ([`person_terminal`]), then
/// [`ask_and_wait`]; what the model hears ([`ask_words`], and the terminal's screen then), and
/// whether it is an error.
async fn terminal_ask(
    link: &mut Link,
    session: &mut Session,
    input: &Map<String, Value>,
    id: &str,
) -> Result<(String, bool), Broken> {
    let args = match ask_args(input) {
        Ok(args) => args,
        Err(why) => return Ok((why, true)),
    };
    let job = match person_terminal(link, session, id).await? {
        Ok(job) => job,
        Err(said) => return Ok(said),
    };
    let (asked, back) = match ask_and_wait(link, session, args).await? {
        Ok(asked) => asked,
        Err(why) => return Ok((why, true)),
    };
    let mut text = ask_words(&back.sc, asked.as_deref(), "session");
    text.push_str(&format!(
        " They had a terminal of their own on the host (job {job}): a login shell your shell \
         commands don't run in, which your next ask_person uses again while it runs."
    ));
    match job_screen(link, session, &job).await? {
        Some((true, screen)) => text.push_str(&format!(" Its screen now:\n{screen}")),
        Some((false, screen)) => {
            session.tty = None;
            text.push_str(&format!(" Its shell has ended. Its last screen:\n{screen}"));
        }
        None => text.push_str(" Salsa couldn't read its screen."),
    }
    Ok((text, false))
}

/// The tty job the person drives for a terminal's `ask_person`: the one opened before, while its
/// shell runs, or a new one ([`PERSON_SHELL`]); or what the model hears when it couldn't be.
async fn person_terminal(
    link: &mut Link,
    session: &mut Session,
    id: &str,
) -> Result<Result<String, (String, bool)>, Broken> {
    if let Some(job) = session.tty.clone() {
        if let Some((true, _)) = job_screen(link, session, &job).await? {
            return Ok(Ok(job));
        }
        session.tty = None;
    }
    let args = session.args(json!({
        "cmd": PERSON_SHELL,
        "tty": true,
        "cols": PERSON_TTY.0,
        "rows": PERSON_TTY.1,
        "yield_ms": 0,
        "call_id": call_id(id),
    }));
    let out = match acted_text(acting(link, session, "shell_run", args).await?) {
        Ok(out) => out,
        Err(said) => return Ok(Err(said)),
    };
    if out.is_error {
        return Ok(Err((
            format!(
                "Salsa couldn't open a terminal for the person: {}: {}",
                out.code(),
                out.message()
            ),
            true,
        )));
    }
    let status = out.sc.get("status").and_then(Value::as_str);
    match out.sc.get("job").and_then(Value::as_str) {
        Some(job) if matches!(status, Some("running" | "queued")) => {
            session.tty = Some(job.to_owned());
            Ok(Ok(job.to_owned()))
        }
        _ => Ok(Err((
            format!(
                "Salsa couldn't open a terminal for the person: its shell ended at once ({}): {}",
                status.unwrap_or("no status"),
                clip(&out.text)
            ),
            true,
        ))),
    }
}

/// A tty job's screen as text, its lines up to the last that isn't blank, and whether it still
/// runs; `None` when Salsa couldn't read it.
async fn job_screen(
    link: &mut Link,
    session: &Session,
    job: &str,
) -> Result<Option<(bool, String)>, Broken> {
    let seen = link
        .call(
            "wait_event",
            session.args(json!({"job": job, "view": "screen", "timeout_ms": 0})),
        )
        .await?;
    if seen.is_error {
        return Ok(None);
    }
    let running = matches!(
        seen.sc.get("status").and_then(Value::as_str),
        Some("running" | "queued")
    );
    Ok(Some((running, screen_text(&seen.sc))))
}

/// A tty job's screen (`screen.lines`) as text: its lines up to the last that isn't blank.
pub(crate) fn screen_text(sc: &Map<String, Value>) -> String {
    let lines: Vec<&str> = sc
        .get("screen")
        .and_then(|s| s.get("lines"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim_end)
        .collect();
    let used = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(0, |n| n + 1);
    clip(&lines[..used].join("\n"))
}

/// An image block: its media type is the image's own, PNG or JPEG.
pub(crate) fn image_block(b64: &str) -> Value {
    json!({"type": "image", "source": {"type": "base64", "media_type": super::media_type(b64), "data": b64}})
}

pub(super) fn text_block(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

/// The run's session as the runner last saw it.
struct Session {
    /// Its target's name, and whether it is a desktop.
    target: String,
    desktop: bool,
    handle: String,
    lane: String,
    /// The newest step, which every act names.
    step: Option<String>,
    /// The whole-screen image's size.
    size: (u32, u32),
    /// The newest whole-screen image.
    png: Option<String>,
    cursor: Option<(i64, i64)>,
    /// A terminal's tty job for the person, once `ask_person` opened one.
    tty: Option<String>,
    /// `session_open`'s arguments: the run opens its session again after a wait, and when it
    /// ended under the run.
    open: Value,
    /// What the model hears at the end of the turn of the session's end under the run
    /// ([`after_turn`]), when no result of the turn said it.
    said: Option<String>,
    /// Whether the run's marks are on the person's view of it ([`SHOW_TOOL`]).
    marked: bool,
    /// Whether they were drawn in the turn the loop is in: they stay through its acts.
    drawn_now: bool,
}

impl Session {
    /// The run's session on `target`, not yet open.
    fn new(start: &Start, lane: &str, target: &str, desktop: bool) -> Self {
        let mut open = json!({"target": target, "open_key": start.run, "run_id": lane});
        if desktop {
            open["image"] = json!({"width": IMAGE.0, "height": IMAGE.1});
        }
        Self {
            target: target.to_owned(),
            desktop,
            handle: String::new(),
            lane: lane.to_owned(),
            step: None,
            size: IMAGE,
            png: None,
            cursor: None,
            tty: None,
            open,
            said: None,
            marked: false,
            drawn_now: false,
        }
    }

    /// Opens again the session that ended under the run
    /// (its node restarted, its computer's link was lost), as a resumed run opens its own: `Ok`
    /// once it is open (a desktop's screen now in [`Self::png`]), else what the model hears, its
    /// handle then the old one, which the next call finds ended again.
    async fn reopen(&mut self, link: &mut Link) -> Result<Result<(), String>, Broken> {
        link.take_expired(&self.handle);
        Ok(self.open(link).await?.map_err(|why| {
            format!(
                "The session on {} ended under the run, and Salsa couldn't open it again: {why}. \
                 Your next action on it tries again.",
                self.target
            )
        }))
    }

    /// What the model hears of the session opened again under the run: by the result of the act
    /// that found it ended (`act`), or after the turn's results.
    fn reopened(&self, act: bool) -> String {
        let what = format!(
            "session on {} ended under the run, and Salsa opened it again",
            self.target
        );
        match (act, self.desktop) {
            (true, _) => format!("Not run: the {what}. This is the screen now."),
            (false, true) => format!(
                "The {what}: what answered session_expired didn't run. This is the screen now."
            ),
            (false, false) => format!(
                "The {what}: what answered session_expired didn't run. Send it again if it is \
                 still needed."
            ),
        }
    }

    /// Opens the run's session (again, after a wait): or why it couldn't, in words.
    async fn open(&mut self, link: &mut Link) -> Result<Result<(), String>, Broken> {
        let opened = link.call("session_open", self.open.clone()).await?;
        if opened.is_error {
            return Ok(Err(format!(
                "Salsa couldn't open {}: {}: {}",
                self.target,
                opened.code(),
                opened.message()
            )));
        }
        let Some(handle) = opened.sc.get("handle").and_then(Value::as_str) else {
            return Ok(Err("session_open named no handle".into()));
        };
        self.handle = handle.to_owned();
        self.step = None;
        self.tty = None;
        self.marked = false;
        if self.desktop {
            self.png = None;
            self.saw(&opened);
            if self.png.is_none() {
                return Ok(Err(format!(
                    "{} isn't a desktop: its session has no screen",
                    self.target
                )));
            }
        }
        Ok(Ok(()))
    }

    fn args(&self, more: Value) -> Value {
        let mut args = json!({"handle": self.handle, "run_id": self.lane});
        if let (Some(map), Value::Object(more)) = (args.as_object_mut(), more) {
            map.extend(more);
        }
        args
    }

    /// Takes a result's step, and its observation's image, size and pointer when it has a
    /// whole-screen one. An `observe` result's observation is its `structuredContent` itself.
    fn saw(&mut self, out: &ToolOut) {
        if let Some(step) = out.sc.get("step").and_then(Value::as_str) {
            self.step = Some(step.to_owned());
        }
        let observation = out
            .sc
            .get("observation")
            .and_then(Value::as_object)
            .unwrap_or(&out.sc);
        if observation.get("region").is_some_and(|r| !r.is_null()) {
            return;
        }
        if let Some(image) = observation.get("image").and_then(Value::as_object) {
            let side = |k: &str| image.get(k).and_then(Value::as_u64).unwrap_or(0) as u32;
            if side("width") > 0 && side("height") > 0 {
                self.size = (side("width"), side("height"));
            }
        }
        if let Some(cursor) = observation.get("cursor").and_then(Value::as_object)
            && let (Some(x), Some(y)) = (
                cursor.get("x").and_then(Value::as_i64),
                cursor.get("y").and_then(Value::as_i64),
            )
        {
            self.cursor = Some((x, y));
        }
        if let Some(png) = &out.png {
            self.png = Some(png.clone());
        }
    }
}

/// What a held or paused call came to.
enum Acted {
    /// It ran, or failed with the result's error.
    Done(ToolOut),
    /// A person had the session; this is the hand-back's result, with the screen then.
    LeaseReturned(ToolOut),
    /// A person declined it.
    Declined,
}

/// Calls an acting tool: a held call waits for the person and is sent again once; a paused
/// session waits for the hand-back. An act whose step is from before the lease changed (a person
/// took the desktop over and handed it back since the runner last saw it) is the hand-back's
/// too: the lease's wait gives its summary, the screen now and the new step.
async fn acting(
    link: &mut Link,
    session: &Session,
    tool: &str,
    args: Value,
) -> Result<Acted, Broken> {
    let stepped = args.get("step").is_some();
    let mut out = link.call(tool, args.clone()).await?;
    if out.code() == "approval_required" {
        let Some(id) = out
            .sc
            .get("approval")
            .and_then(|a| a.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return Ok(Acted::Done(out));
        };
        loop {
            let waited = link
                .call(
                    "wait_event",
                    session.args(json!({"approval_id": id, "timeout_ms": WAIT_MS})),
                )
                .await?;
            if waited.is_error {
                return Ok(Acted::Done(waited));
            }
            if waited.sc.get("event").and_then(Value::as_str) == Some("approval_decided") {
                break;
            }
        }
        out = link.call(tool, args).await?;
        if out.code() == "policy_denied" {
            return Ok(Acted::Declined);
        }
    }
    if matches!(out.code(), "paused" | "control_revoked")
        || (stepped && out.code() == "precondition_failed")
    {
        loop {
            let waited = link
                .call("wait_event", session.args(json!({"timeout_ms": WAIT_MS})))
                .await?;
            if waited.is_error && !matches!(waited.code(), "timeout") {
                return Ok(Acted::Done(waited));
            }
            if waited.sc.get("event").and_then(Value::as_str) == Some("lease_returned") {
                return Ok(Acted::LeaseReturned(waited));
            }
        }
    }
    Ok(Acted::Done(out))
}

/// A computer call: its id, its member, its input, and what to answer after the act.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Call {
    pub(crate) id: String,
    pub(crate) member: String,
    pub(crate) input: Map<String, Value>,
    pub(crate) toolset: bool,
    pub(crate) actions: Vec<Value>,
    pub(crate) after: After,
    pub(crate) note: Option<&'static str>,
    /// The vendor's safety checks on the call (OpenAI's), as the act's `model_safety` items.
    pub(crate) safety: Vec<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum After {
    Ok,
    Screenshot,
    /// A region of the image: x, y, width, height.
    Zoom(u32, u32, u32, u32),
    Cursor,
}

/// The computer calls in an answer's content, in order; and the other tool calls' ids and
/// names, which no tool of this runner's answers.
pub(crate) fn computer_calls(content: &Value) -> (Vec<Call>, Vec<(String, String)>) {
    let mut calls = Vec::new();
    let mut others = Vec::new();
    for block in content.as_array().into_iter().flatten() {
        if block.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let id = block
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let name = block
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let input = block
            .get("input")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if of_toolset(block) {
            calls.push(Call {
                id,
                member: name,
                input,
                toolset: true,
                actions: Vec::new(),
                after: After::Ok,
                note: None,
                safety: block
                    .get("safety_checks")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            });
        } else if name == "computer" {
            let member = input
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let mut input = input;
            input.remove("action");
            calls.push(Call {
                id,
                member,
                input,
                toolset: false,
                actions: Vec::new(),
                after: After::Ok,
                note: None,
                safety: Vec::new(),
            });
        } else {
            others.push((id, name));
        }
    }
    (calls, others)
}

fn point(value: Option<&Value>, what: &str) -> Result<(i64, i64), String> {
    match value.and_then(Value::as_array).map(Vec::as_slice) {
        Some([x, y]) if x.is_number() && y.is_number() => Ok((
            x.as_f64().unwrap_or(0.0) as i64,
            y.as_f64().unwrap_or(0.0) as i64,
        )),
        _ => Err(format!("{what} must be [x, y] in the screenshot's pixels")),
    }
}

fn modifiers(text: Option<&Value>) -> Result<Vec<String>, String> {
    match text {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(s)) if s.is_empty() => Ok(Vec::new()),
        Some(Value::String(s)) => Ok(split_chord(s).iter().map(|k| salsa_key(k)).collect()),
        Some(_) => Err("text must name the modifier keys, such as shift or ctrl+shift".into()),
    }
}

pub(crate) fn seconds(value: Option<&Value>, what: &str, default: f64) -> Result<f64, String> {
    let s = match value {
        None | Some(Value::Null) => default,
        Some(v) => v
            .as_f64()
            .filter(|s| *s >= 0.0)
            .ok_or_else(|| format!("{what} must be a number of seconds"))?,
    };
    if s > 300.0 {
        return Err(format!("{what} is over 300 s"));
    }
    Ok(s)
}

/// `actions` with `keys` held: each pressed before, released after in reverse.
pub(crate) fn held(keys: &[String], actions: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = keys
        .iter()
        .map(|k| json!({"type": "key_down", "key": k}))
        .collect();
    out.extend(actions);
    out.extend(
        keys.iter()
            .rev()
            .map(|k| json!({"type": "key_up", "key": k})),
    );
    out
}

/// Fills `call.actions` and `call.after` from its member and input, or says why it can't.
pub(crate) fn translate(call: &mut Call, image: (u32, u32)) -> Result<(), String> {
    if let Some(member) = call.member.strip_prefix(super::openai::MEMBER) {
        let member = member.to_owned();
        return super::openai::translate(&member, call);
    }
    if let Some(member) = call.member.strip_prefix(super::gemini::MEMBER) {
        let member = member.to_owned();
        return super::gemini::translate(&member, call);
    }
    let i = &call.input;
    let clicks = |m: &str| match m {
        "left_click" => Some(("left", 1)),
        "right_click" => Some(("right", 1)),
        "middle_click" => Some(("middle", 1)),
        "double_click" => Some(("left", 2)),
        "triple_click" => Some(("left", 3)),
        _ => None,
    };
    let member = call.member.as_str();
    if let Some((button, count)) = clicks(member) {
        let mut click = json!({"type": "click", "button": button});
        if count > 1 {
            click["count"] = count.into();
        }
        if i.get("coordinate").is_some_and(|c| !c.is_null()) {
            let (x, y) = point(i.get("coordinate"), "coordinate")?;
            click["x"] = x.into();
            click["y"] = y.into();
        }
        call.actions = held(&modifiers(i.get("text"))?, vec![click]);
        return Ok(());
    }
    match member {
        "left_click_drag" => {
            let (sx, sy) = point(i.get("start_coordinate"), "start_coordinate")?;
            let (ex, ey) = point(i.get("coordinate"), "coordinate")?;
            let drag = json!({"type": "drag", "path": [{"x": sx, "y": sy}, {"x": ex, "y": ey}]});
            call.actions = held(&modifiers(i.get("text"))?, vec![drag]);
        }
        "mouse_move" => {
            let (x, y) = point(i.get("coordinate"), "coordinate")?;
            call.actions = vec![json!({"type": "move", "x": x, "y": y})];
        }
        "left_mouse_down" => call.actions = vec![json!({"type": "down", "button": "left"})],
        "left_mouse_up" => call.actions = vec![json!({"type": "up", "button": "left"})],
        "scroll" => {
            let (sx, sy) = match i.get("scroll_direction").and_then(Value::as_str) {
                Some("up") => (0, -1),
                Some("down") => (0, 1),
                Some("left") => (-1, 0),
                Some("right") => (1, 0),
                _ => return Err("scroll_direction must be up, down, left or right".into()),
            };
            let amount = match i.get("scroll_amount") {
                None | Some(Value::Null) => 3.0,
                Some(v) => v
                    .as_f64()
                    .ok_or("scroll_amount must be a number of wheel clicks")?,
            };
            let n = (amount as i64).clamp(1, 20);
            let mut scroll = json!({"type": "scroll", "dx": sx * n, "dy": sy * n});
            if i.get("coordinate").is_some_and(|c| !c.is_null()) {
                let (x, y) = point(i.get("coordinate"), "coordinate")?;
                scroll["x"] = x.into();
                scroll["y"] = y.into();
            }
            call.actions = held(&modifiers(i.get("text"))?, vec![scroll]);
        }
        "type" => {
            let text = i
                .get("text")
                .and_then(Value::as_str)
                .ok_or("text must be the text to type")?;
            call.actions = if text.is_empty() {
                Vec::new()
            } else {
                vec![json!({"type": "type", "text": text})]
            };
        }
        "key" => {
            let text = i
                .get("text")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
                .ok_or("text must name a key or a chord, such as Return or ctrl+s")?;
            let repeat = match i.get("repeat") {
                None | Some(Value::Null) => 1,
                Some(v) => v
                    .as_u64()
                    .filter(|r| (1..=100).contains(r))
                    .ok_or("repeat must be 1 to 100")?,
            };
            let keys = chord(&split_chord(text));
            call.actions = (0..repeat)
                .map(|_| json!({"type": "key", "keys": keys}))
                .collect();
        }
        "hold_key" => {
            let text = i
                .get("text")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
                .ok_or("text must name the keys to hold")?;
            let s = seconds(i.get("duration"), "duration", 1.0)?;
            if s > MAX_HOLD_S {
                return Err(format!(
                    "Salsa holds keys for at most {MAX_HOLD_S} s: an act releases what it holds"
                ));
            }
            let down: Vec<String> = split_chord(text).iter().map(|k| salsa_key(k)).collect();
            call.actions = held(
                &down,
                vec![json!({"type": "wait", "ms": (s * 1000.0).round() as u64})],
            );
        }
        "wait" => {
            let s = seconds(i.get("duration"), "duration", 1.0)?;
            call.actions = vec![json!({"type": "wait", "ms": (s * 1000.0).round() as u64})];
        }
        "screenshot" => call.after = After::Screenshot,
        "zoom" => {
            let region: Vec<i64> = i
                .get("region")
                .and_then(Value::as_array)
                .map(|r| {
                    r.iter()
                        .filter_map(Value::as_f64)
                        .map(|v| v as i64)
                        .collect()
                })
                .unwrap_or_default();
            let [x0, y0, x1, y1] = region[..] else {
                return Err("region must be [x0, y0, x1, y1] in the screenshot's pixels".into());
            };
            let (w, h) = (i64::from(image.0), i64::from(image.1));
            if !(0 <= x0 && x0 < x1 && x1 <= w && 0 <= y0 && y0 < y1 && y1 <= h) {
                return Err(format!(
                    "region must lie within the screenshot's {w}x{h} pixels, with x0 < x1 and y0 < y1"
                ));
            }
            call.after = After::Zoom(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32);
        }
        "cursor_position" => call.after = After::Cursor,
        other => return Err(format!("Salsa's desktop has no computer action {other:?}")),
    }
    Ok(())
}

/// A call id as Salsa's `call_id`: characters outside `[A-Za-z0-9._:-]` as `-`, at most 120.
fn call_id(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._:-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .take(120)
        .collect()
}

pub(super) fn result(call_id: &str, toolset: bool, content: Vec<Value>, error: bool) -> Value {
    let mut r = json!({"type": "tool_result", "tool_use_id": call_id, "content": content});
    if error {
        r["is_error"] = true.into();
    }
    if toolset {
        r["toolset_name"] = "computer".into();
    }
    r
}

/// A desktop turn's tool calls, cut at its first `ask_person`: the calls before it (an answer's
/// content), the ask's id and input, and the answer to each call after it, which doesn't run
/// (id, whether it is the toolset's, text). `None` for a turn with no ask.
pub(crate) type AtAsk = (
    Value,
    (String, Map<String, Value>),
    Vec<(String, bool, String)>,
);

pub(crate) fn at_ask(content: &Value) -> Option<AtAsk> {
    let uses: Vec<&Value> = content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .collect();
    let text_of = |b: &Value, k: &str| {
        b.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let is_ask = |b: &Value| text_of(b, "name") == ASK_TOOL && b.get("toolset_name").is_none();
    let at = uses.iter().position(|b| is_ask(b))?;
    let before = Value::Array(uses[..at].iter().map(|b| (*b).clone()).collect());
    let input = uses[at]
        .get("input")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let after = uses[at + 1..]
        .iter()
        .map(|b| {
            let toolset = text_of(b, "toolset_name") == "computer";
            let text = if is_ask(b) {
                ONE_ASK.to_owned()
            } else if toolset || text_of(b, "name") == "computer" {
                AFTER_ASK.to_owned()
            } else {
                format!("Salsa has no tool named {}", text_of(b, "name"))
            };
            (text_of(b, "id"), toolset, text)
        })
        .collect();
    Some((before, (text_of(uses[at], "id"), input), after))
}

/// The results of a desktop turn's tool calls, run in the model's order ([`at_ask`]): with an
/// `ask_person` among them, the calls before it, then the ask, unless one of those calls didn't
/// run ([`ASK_HALTED`]); the calls after it don't run.
async fn desktop_turn(
    link: &mut Link,
    session: &mut Session,
    content: &Value,
) -> Result<Vec<Value>, Broken> {
    let Some((before, (id, input), after)) = at_ask(content) else {
        let (calls, others) = computer_calls(content);
        return computer_turn(link, session, calls, &others).await;
    };
    let (calls, others) = computer_calls(&before);
    let ran = calls.len();
    let mut results = computer_turn(link, session, calls, &others).await?;
    let failed = results[..ran]
        .iter()
        .any(|r| r.get("is_error") == Some(&json!(true)));
    let (content, error) = if failed {
        (vec![text_block(ASK_HALTED)], true)
    } else {
        ask_person(link, session, &input).await?
    };
    results.push(result(&id, false, content, error));
    for (id, toolset, text) in after {
        results.push(result(&id, toolset, vec![text_block(&text)], true));
    }
    Ok(results)
}

const ONE_ASK: &str = "Not run: ask the person once a turn, and wait for that request's result.";
const TERMINAL_AFTER_ASK: &str = "Not run: it came after ask_person in this turn, and the person \
     may have changed what it was meant for. Look at ask_person's result, and send it again if it \
     is still needed.";
const AFTER_ASK: &str = "Not run: it came after ask_person in this turn, and the person may have \
     changed the screen it was meant for. Look at the screen in ask_person's result, and send it \
     again if it is still needed.";
const ASK_HALTED: &str = "Not run: an earlier computer action in this turn didn't run, so Salsa \
     didn't ask the person. Look at that action's result first.";

/// The results of a desktop turn's computer calls, in order, then an error for each of `others`.
async fn computer_turn(
    link: &mut Link,
    session: &mut Session,
    mut calls: Vec<Call>,
    others: &[(String, String)],
) -> Result<Vec<Value>, Broken> {
    let mut out = Vec::new();
    let mut failed: Option<(usize, String)> = None;
    let mut total = 0;
    for (n, call) in calls.iter_mut().enumerate() {
        match translate(call, session.size) {
            Ok(()) if total + call.actions.len() > MAX_ACTIONS => {
                failed = Some((
                    n,
                    format!("Salsa runs at most {MAX_ACTIONS} actions in one turn: send fewer"),
                ));
                break;
            }
            Ok(()) => total += call.actions.len(),
            Err(why) => {
                failed = Some((n, why));
                break;
            }
        }
    }
    let ran_count = failed.as_ref().map_or(calls.len(), |(n, _)| *n);
    // A button held at the act's end is released: say so, as Salsa's act does it.
    let down = |m: &str| m == "left_mouse_down" || m == "gemini:mouse_down";
    let up = |m: &str| m == "left_mouse_up" || m == "gemini:mouse_up";
    for n in 0..ran_count {
        if down(&calls[n].member) && !calls[n + 1..ran_count].iter().any(|c| up(&c.member)) {
            calls[n].note = Some(if calls[n].member.starts_with(super::gemini::MEMBER) {
                GEMINI_MOUSE_DOWN_NOTE
            } else {
                MOUSE_DOWN_NOTE
            });
        }
    }
    let mut actions: Vec<Value> = calls[..ran_count]
        .iter()
        .flat_map(|c| c.actions.clone())
        .collect();
    let checks = super::openai::model_safety(&calls[..ran_count]);
    // A flagged call with no action (a screenshot alone) is held for the person too.
    if actions.is_empty() && checks.is_some() {
        actions.push(json!({"type": "wait", "ms": 0}));
    }
    let mut screen: Option<String> = None;
    let mut halted: Option<(usize, String, String)> = None;
    if !actions.is_empty() {
        clear_marks(link, session).await?;
        // Gemini's functions are in its 0–999 grid; every other vendor's in the image's pixels.
        let space = if calls[0].member.starts_with(super::gemini::MEMBER) {
            super::gemini::SPACE
        } else {
            "image"
        };
        let mut args = json!({"actions": actions, "space": space, "return": "screenshot", "call_id": call_id(&calls[0].id)});
        if let Some(step) = &session.step {
            args["step"] = step.clone().into();
        }
        if let Some(checks) = checks {
            args["model_safety"] = checks;
        }
        let stopped = |text: &str, session: &Session, calls: &[Call]| -> Vec<Value> {
            let mut results: Vec<Value> = calls
                .iter()
                .map(|c| result(&c.id, c.toolset, vec![text_block(text)], true))
                .collect();
            if let (Some(last), Some(png)) = (results.last_mut(), &session.png)
                && let Some(items) = last["content"].as_array_mut()
            {
                items.push(image_block(png));
            }
            results
        };
        // None of the turn's calls ran: `why` answers the first, [`HALT`] the others.
        let refused = |why: &str, calls: &[Call]| -> Vec<Value> {
            calls
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let text = if i == 0 { why } else { HALT };
                    result(&c.id, c.toolset, vec![text_block(text)], true)
                })
                .collect()
        };
        match acting(link, session, "act", session.args(args)).await? {
            Acted::Declined => {
                return Ok(with_others(
                    refused("Not run: the person declined this turn's actions.", &calls),
                    others,
                ));
            }
            Acted::LeaseReturned(waited) => {
                session.saw(&waited);
                return Ok(with_others(stopped(NOT_RUN_LEASE, session, &calls), others));
            }
            Acted::Done(ran) if ran.code() == "session_expired" => {
                return Ok(with_others(
                    match session.reopen(link).await? {
                        Ok(()) => stopped(&session.reopened(true), session, &calls),
                        Err(why) => refused(&why, &calls),
                    },
                    others,
                ));
            }
            Acted::Done(ran) if ran.code() == "stale_observation" => {
                session.saw(&ran);
                if ran.png.is_none() {
                    observe(link, session, None).await?;
                }
                return Ok(with_others(stopped(NOT_RUN_STALE, session, &calls), others));
            }
            Acted::Done(ran) if ran.is_error => {
                let why = format!(
                    "Salsa refused this turn's actions: {}: {}",
                    ran.code(),
                    ran.message()
                );
                return Ok(with_others(refused(&why, &calls), others));
            }
            Acted::Done(ran) => {
                session.saw(&ran);
                screen = ran.png.clone();
                halted = halted_at(&ran, &calls[..ran_count]);
            }
        }
    }
    let done = halted.as_ref().map_or(ran_count, |(n, _, _)| *n);
    for call in &calls[..done] {
        let content = match call.after {
            After::Screenshot => {
                let png = match &screen {
                    Some(png) => png.clone(),
                    None => match observe(link, session, None).await? {
                        Some(shot) => {
                            screen = Some(shot.clone());
                            shot
                        }
                        None => {
                            out.push(result(
                                &call.id,
                                call.toolset,
                                vec![text_block("Salsa returned no screenshot")],
                                true,
                            ));
                            continue;
                        }
                    },
                };
                vec![image_block(&png)]
            }
            After::Zoom(x, y, w, h) => match observe(link, session, Some((x, y, w, h))).await? {
                Some(png) => vec![image_block(&png)],
                None => vec![text_block("Salsa returned no image of that region")],
            },
            After::Cursor => vec![text_block(&match session.cursor {
                Some((x, y)) => format!("X={x}, Y={y}"),
                None => "The pointer's position is unknown: nothing has moved it yet".to_owned(),
            })],
            After::Ok => vec![text_block(call.note.unwrap_or("OK"))],
        };
        out.push(result(&call.id, call.toolset, content, false));
    }
    if let Some((n, first, rest)) = &halted {
        for (i, c) in calls[*n..].iter().enumerate() {
            let text = if i == 0 { first } else { rest };
            out.push(result(&c.id, c.toolset, vec![text_block(text)], true));
        }
    } else if let Some((n, why)) = &failed {
        out.push(result(
            &calls[*n].id,
            calls[*n].toolset,
            vec![text_block(why)],
            true,
        ));
        for c in &calls[n + 1..] {
            out.push(result(&c.id, c.toolset, vec![text_block(HALT)], true));
        }
    }
    let last_is_screenshot = failed.is_none()
        && halted.is_none()
        && calls.last().is_some_and(|c| c.after == After::Screenshot);
    if let (Some(png), false) = (&screen, last_is_screenshot)
        && let Some(items) = out.last_mut().and_then(|r| r["content"].as_array_mut())
    {
        items.push(image_block(png));
    }
    Ok(with_others(out, others))
}

/// Where an act that stopped part-way (its `stopped`)
/// left `calls`, whose actions it ran: the first call not run in full, what it answers, and what
/// each after it does.
fn halted_at(ran: &ToolOut, calls: &[Call]) -> Option<(usize, String, String)> {
    let why = ran.sc.get("stopped").and_then(Value::as_str)?;
    let done = ran.sc.get("actions").and_then(Value::as_u64).unwrap_or(0) as usize;
    let mut before = 0;
    for (n, call) in calls.iter().enumerate() {
        if before + call.actions.len() > done {
            let not_run = format!("Not run: {why}.");
            let first = if before < done {
                format!("Only part of it ran: {why}.")
            } else {
                not_run.clone()
            };
            return Some((n, first, not_run));
        }
        before += call.actions.len();
    }
    None
}

/// `results`, then an error for each tool call no tool of the runner's answers.
fn with_others(mut results: Vec<Value>, others: &[(String, String)]) -> Vec<Value> {
    for (id, name) in others {
        results.push(result(
            id,
            false,
            vec![text_block(&format!("Salsa has no tool named {name}"))],
            true,
        ));
    }
    results
}

/// The screen now, or a region of it: its base64 PNG.
async fn observe(
    link: &mut Link,
    session: &mut Session,
    region: Option<(u32, u32, u32, u32)>,
) -> Result<Option<String>, Broken> {
    let mut args = json!({"space": "image"});
    if let Some((x, y, width, height)) = region {
        args["region"] = json!({"x": x, "y": y, "width": width, "height": height});
    }
    let mut seen = link.call("observe", session.args(args.clone())).await?;
    if seen.code() == "session_expired" {
        // The session ended under the run: opened again, its screen is the one asked for.
        match session.reopen(link).await? {
            Ok(()) => {
                session.said = Some(format!(
                    "The session on {} ended under the run, and Salsa opened it again.",
                    session.target
                ));
                if region.is_none() {
                    return Ok(session.png.clone());
                }
                seen = link.call("observe", session.args(args)).await?;
            }
            Err(why) => {
                session.said = Some(why);
                return Ok(None);
            }
        }
    }
    if seen.is_error {
        return Ok(None);
    }
    if region.is_none() {
        session.saw(&seen);
    }
    Ok(seen.png)
}

/// At most [`MAX_TEXT`] characters of `text`: its head and tail.
fn clip(text: &str) -> String {
    let n = text.chars().count();
    if n <= MAX_TEXT {
        return text.to_owned();
    }
    let head: String = text.chars().take(MAX_TEXT / 2).collect();
    let tail: String = text.chars().skip(n - MAX_TEXT / 2).collect();
    format!("{head}\n… ({} characters left out) …\n{tail}", n - MAX_TEXT)
}

/// The results of a terminal turn's tool calls, in the model's order. The calls after its first
/// `ask_person` don't run ([`TERMINAL_AFTER_ASK`], a second ask [`ONE_ASK`]).
async fn terminal_turn(
    link: &mut Link,
    session: &mut Session,
    content: &Value,
) -> Result<Vec<Value>, Broken> {
    let mut out = Vec::new();
    let mut asked = false;
    for block in content.as_array().into_iter().flatten() {
        if block.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let id = block.get("id").and_then(Value::as_str).unwrap_or_default();
        let name = block
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if asked {
            let text = match name {
                ASK_TOOL => ONE_ASK.to_owned(),
                "shell" | "read_file" | "write_file" => TERMINAL_AFTER_ASK.to_owned(),
                _ => format!("Salsa has no tool named {name}"),
            };
            out.push(result(id, false, vec![text_block(&text)], true));
            continue;
        }
        let input = block.get("input").cloned().unwrap_or(json!({}));
        if name == ASK_TOOL {
            asked = true;
        }
        let (text, error) = terminal_call(link, session, name, &input, id).await?;
        out.push(result(id, false, vec![text_block(&clip(&text))], error));
    }
    Ok(out)
}

/// One terminal tool's call (`shell`, `read_file`, `write_file` or `ask_person`) on `session`:
/// what the model hears, and whether it is an error.
async fn terminal_call(
    link: &mut Link,
    session: &mut Session,
    name: &str,
    input: &Value,
    id: &str,
) -> Result<(String, bool), Broken> {
    let text_of = |k: &str| input.get(k).and_then(Value::as_str).map(str::to_owned);
    Ok(match (name, text_of("command"), text_of("path")) {
        (ASK_TOOL, _, _) => {
            let input = input.as_object().cloned().unwrap_or_default();
            terminal_ask(link, session, &input, id).await?
        }
        ("shell", Some(command), _) if !command.is_empty() => {
            shell(link, session, &command, id).await?
        }
        ("read_file", _, Some(path)) => {
            let read = link
                .call("fs_read", session.args(json!({"path": path})))
                .await?;
            (read.text.clone(), read.is_error)
        }
        ("write_file", _, Some(path)) => match text_of("content") {
            Some(content) => write_file(link, session, &path, &content, id).await?,
            None => ("content must be the file's whole new content".into(), true),
        },
        ("shell" | "read_file" | "write_file", _, _) => {
            (format!("{name}'s input is missing what it needs"), true)
        }
        _ => (format!("Salsa has no tool named {name}"), true),
    })
}

/// Words for an acting call that a person declined, or that came back after a hand-back.
fn acted_text(acted: Acted) -> Result<ToolOut, (String, bool)> {
    match acted {
        Acted::Done(out) => Ok(out),
        Acted::Declined => Err(("Not run: the person declined it.".into(), true)),
        Acted::LeaseReturned(_) => Err((
            "Not run: a person took control of the session, and has handed it back.".into(),
            true,
        )),
    }
}

async fn shell(
    link: &mut Link,
    session: &Session,
    command: &str,
    id: &str,
) -> Result<(String, bool), Broken> {
    let args = session.args(json!({
        "cmd": command,
        "yield_ms": WAIT_MS,
        "timeout_ms": SHELL_TIMEOUT_MS,
        "call_id": call_id(id),
    }));
    let mut out = match acted_text(acting(link, session, "shell_run", args).await?) {
        Ok(out) => out,
        Err(said) => return Ok(said),
    };
    while !out.is_error && out.sc.get("status").and_then(Value::as_str) == Some("running") {
        let Some(job) = out.sc.get("job").and_then(Value::as_str).map(str::to_owned) else {
            break;
        };
        out = link
            .call(
                "wait_event",
                session.args(json!({"job": job, "timeout_ms": WAIT_MS})),
            )
            .await?;
    }
    Ok((out.text.clone(), out.is_error))
}

async fn write_file(
    link: &mut Link,
    session: &Session,
    path: &str,
    content: &str,
    id: &str,
) -> Result<(String, bool), Broken> {
    let read = link
        .call("fs_read", session.args(json!({"path": path, "limit": 0})))
        .await?;
    let if_match = match (read.is_error, read.code()) {
        (false, _) => match read.sc.get("sha256").and_then(Value::as_str) {
            Some(sha) => sha.to_owned(),
            None => return Ok(("Salsa didn't say the file's current sha256".into(), true)),
        },
        (true, "not_found") => "absent".to_owned(),
        (true, _) => return Ok((read.text.clone(), true)),
    };
    let args = session.args(json!({
        "path": path,
        "if_match": if_match,
        "content": content,
        "call_id": call_id(id),
    }));
    match acted_text(acting(link, session, "fs_write", args).await?) {
        Ok(out) => Ok((out.text.clone(), out.is_error)),
        Err(said) => Ok(said),
    }
}

#[cfg(test)]
#[path = "error_screens_tests.rs"]
pub(super) mod error_screens_tests;
#[cfg(test)]
#[path = "show_tests.rs"]
mod show_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn one(member: &str, input: Value) -> Result<Call, String> {
        let mut call = Call {
            id: "toolu_1".into(),
            member: member.into(),
            input: input.as_object().cloned().unwrap_or_default(),
            toolset: true,
            actions: Vec::new(),
            after: After::Ok,
            note: None,
            safety: Vec::new(),
        };
        translate(&mut call, (1024, 768)).map(|()| call)
    }

    #[test]
    fn a_jpeg_screenshot_is_sent_as_a_jpeg() {
        // An observation whose PNG was over max_bytes comes as a JPEG: the block that carries it
        // to Claude names its type, as a PNG's does.
        for (data, mime_type) in [
            ("/9j/4AAQSkZJRgABAQ", "image/jpeg"),
            ("iVBORw0KGgoAAAANSUhEUg", "image/png"),
        ] {
            let out = ToolOut::of(&json!({"content": [
                {"type": "image", "data": data, "mimeType": mime_type},
                {"type": "text", "text": "ok"}]}));
            assert_eq!(
                image_block(out.png.as_deref().unwrap()),
                json!({"type": "image", "source": {"type": "base64", "media_type": mime_type,
                    "data": data}})
            );
        }
    }

    #[test]
    fn an_act_that_stopped_part_way_answers_the_calls_it_didn_t_run() {
        // A click, a wait and a key, one call each, and
        // a shift+click, which is three actions in one call.
        let calls = [
            one("left_click", json!({"coordinate": [10, 10]})).unwrap(),
            one("wait", json!({"duration": 1})).unwrap(),
            one("key", json!({"text": "ctrl+Return"})).unwrap(),
            one(
                "left_click",
                json!({"coordinate": [20, 20], "text": "shift"}),
            )
            .unwrap(),
        ];
        assert_eq!(
            calls.iter().map(|c| c.actions.len()).collect::<Vec<_>>(),
            [1, 1, 1, 3]
        );
        let ran = |actions: usize, stopped: Value| ToolOut {
            sc: json!({"actions": actions, "stopped": stopped})
                .as_object()
                .cloned()
                .unwrap(),
            ..ToolOut::default()
        };
        let why = "the window changed to \"Submit\", where Salsa's policy holds it";
        assert_eq!(halted_at(&ran(6, Value::Null), &calls), None);
        assert_eq!(
            halted_at(&ran(2, why.into()), &calls),
            Some((2, format!("Not run: {why}."), format!("Not run: {why}.")))
        );
        // Stopped inside a call: that one ran in part.
        assert_eq!(
            halted_at(&ran(4, why.into()), &calls).unwrap().1,
            format!("Only part of it ran: {why}.")
        );
    }

    fn answer(reason: &str, content: Value) -> Value {
        json!({"type": "message", "role": "assistant", "stop_reason": reason, "content": content})
    }

    #[test]
    fn an_answer_is_read_by_its_stop_reason_before_its_content() {
        let text = json!({"type": "text", "text": "Listing the files."});
        let call = json!({"type": "tool_use", "id": "toolu_1", "name": "shell", "input": {"command": "ls"}});
        // A turn the model ended with calls is run; one with none ends the run with its words.
        assert_eq!(
            next(&answer("tool_use", json!([text, call]))),
            Next::Act(json!([text, call]))
        );
        // One in words with no call asks the person: their reply is the next turn's.
        assert_eq!(
            next(&answer("end_turn", json!([text]))),
            Next::Ask(json!([text]))
        );
        // No words and no call: the run ends, and says so, where it said nothing.
        for content in [
            json!([]),
            json!([{"type": "text", "text": " \n"}]),
            json!([{"type": "thinking", "thinking": "", "signature": "s"}]),
        ] {
            assert_eq!(
                next(&answer("end_turn", content)),
                Next::End(Outcome::Done, NO_LAST_WORD.into())
            );
        }
        // Cut off at the token limit: the model's end (Model), and its call, which may have half
        // its input, isn't run.
        let cut = json!({"type": "tool_use", "id": "toolu_2", "name": "shell", "input": {"command": "rm -rf /tmp/x"}});
        for content in [json!([text, cut]), json!([text]), json!([])] {
            assert_eq!(
                next(&answer("max_tokens", content)),
                Next::End(
                    Outcome::Model,
                    "The model's answer was cut off at its limit of 16000 tokens, before it \
                     finished: nothing of that turn was run."
                        .into()
                )
            );
        }
        // A refusal: the model's, with the category and explanation the API gives, and no call run.
        let mut refused = answer("refusal", json!([cut]));
        assert_eq!(
            next(&refused),
            Next::End(
                Outcome::Model,
                "The model declined to go on with the task.".into()
            )
        );
        refused["stop_details"] = json!({"type": "refusal", "category": "cyber", "explanation": "It can't help with this."});
        assert_eq!(
            next(&refused),
            Next::End(
                Outcome::Model,
                "The model declined to go on with the task (cyber): It can't help with this."
                    .into()
            )
        );
        refused["stop_details"] = json!({"type": "refusal", "category": null, "explanation": null});
        assert_eq!(
            next(&refused),
            Next::End(
                Outcome::Model,
                "The model declined to go on with the task.".into()
            )
        );
        // The context window: the model's too. A reason this runner has no use for: Salsa's (Failed).
        assert_eq!(
            next(&answer("model_context_window_exceeded", json!([]))),
            Next::End(
                Outcome::Model,
                "The task outgrew the model's context window: nothing of that turn was run.".into()
            )
        );
        assert_eq!(
            next(&answer("pause_turn", json!([call]))),
            Next::End(
                Outcome::Failed,
                "The model's answer stopped for a reason Salsa's runs don't handle (pause_turn): \
                 nothing of that turn was run."
                    .into()
            )
        );
    }

    #[test]
    fn task_done_alone_ends_the_run_and_is_answered_by_the_loop() {
        let text = json!({"type": "text", "text": "All done."});
        let done = json!({"type": "tool_use", "id": "toolu_D", "name": "task_done", "input": {"summary": "Printed it."}});
        let shell = json!({"type": "tool_use", "id": "toolu_S", "name": "shell", "input": {"command": "ls"}});
        let d = || ("toolu_D".to_owned(), "Printed it.".to_owned());
        assert_eq!(done_calls(&json!([text, done])), (vec![d()], false));
        assert_eq!(done_calls(&json!([shell, done])), (vec![d()], true));
        assert_eq!(done_calls(&json!([text, shell])), (vec![], true));
        // Called twice, each call is one the loop answers: every tool_use needs its result.
        assert_eq!(done_calls(&json!([done, done])), (vec![d(), d()], false));
        assert_eq!(
            without_own(&json!([done, text, done]), false, false),
            json!([text])
        );
        // The turns run its other calls, without it.
        assert_eq!(
            without_own(&json!([text, shell, done]), false, false),
            json!([text, shell])
        );
        // wait_for is the loop's too.
        let wait = json!({"type": "tool_use", "id": "toolu_W", "name": WAIT_TOOL, "input": {}});
        assert_eq!(without_own(&json!([wait, done]), false, false), json!([]));
        // A computer toolset's member of the same name isn't it.
        let member = json!({"type": "tool_use", "id": "toolu_M", "name": "task_done", "toolset_name": "computer", "input": {}});
        assert_eq!(done_calls(&json!([member])), (vec![], true));
        // The person's words are text blocks after what the user message holds.
        let mut user = json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_S", "content": []}]});
        add_words(&mut user, &["Use /tmp instead.".to_owned()]);
        assert_eq!(
            user["content"][1],
            json!({"type": "text", "text": "Use /tmp instead."})
        );
        assert_eq!(terminal_tools(3600)[6]["name"], DONE_TOOL);
        // message_person is the loop's to answer too.
        let message =
            json!({"type": "tool_use", "id": "toolu_P", "name": MESSAGE_TOOL, "input": {}});
        assert_eq!(without_own(&json!([message]), false, false), json!([]));
    }

    /// A run told of skills lists them at the system prompt's end and has
    /// use_skill, before task_done; one told of none has neither, and its use_skill is no tool
    /// the loop answers.
    #[test]
    fn a_run_told_of_skills_lists_them_and_answers_use_skill_itself() {
        let brief =
            |name: &str, description: &str, inputs: &[&str]| salsa_ipc::runner::SkillBrief {
                name: name.into(),
                description: description.into(),
                inputs: inputs.iter().map(|i| (*i).to_owned()).collect(),
            };
        let mut start = Start {
            run: "ru-1".into(),
            task: "Restart nginx on web-1".into(),
            target: "dev-ssh".into(),
            desktop: false,
            about: String::new(),
            also: Vec::new(),
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            max_turns: 5,
            resume: false,
            max_wait_s: 60,
            skills: Vec::new(),
            guide: None,
        };
        assert_eq!(skills_system(&start), "");
        start.skills = vec![
            brief("restart", "Restart a service", &["service", "host"]),
            brief("tidy", "Tidy /tmp", &[]),
        ];
        let system = skills_system(&start);
        assert!(
            system.starts_with("\n\nThe person has taught Salsa skills"),
            "{system}"
        );
        assert!(system.contains("call use_skill with its name and each of its inputs"));
        assert!(system.contains("ask them for it in words, with no tool call"));
        assert!(system.ends_with(
            "Their skills:\n- restart: Restart a service (inputs: service, host)\n- tidy: Tidy /tmp"
        ));
        let tool = skill_tool(&start);
        assert_eq!(tool["name"], SKILL_TOOL);
        assert_eq!(
            tool["input_schema"]["properties"]["name"]["enum"],
            json!(["restart", "tidy"])
        );
        assert_eq!(tool["input_schema"]["required"], json!(["name", "inputs"]));

        let text = json!({"type": "text", "text": "I restart it."});
        let shell = json!({"type": "tool_use", "id": "toolu_S", "name": "shell", "input": {"command": "ls"}});
        let skill = json!({"type": "tool_use", "id": "toolu_K", "name": SKILL_TOOL, "input": {"name": "restart", "inputs": {"service": "nginx"}}});
        let content = json!([text, skill, shell]);
        // Told of skills, the loop answers use_skill; the turn runs the rest.
        assert_eq!(without_own(&content, true, false), json!([text, shell]));
        assert_eq!(
            skill_calls(&content),
            [(
                "toolu_K".to_owned(),
                json!({"name": "restart", "inputs": {"service": "nginx"}})
                    .as_object()
                    .unwrap()
                    .clone()
            )]
        );
        // Told of none, it is a call like any other, which the turn says Salsa has no tool for.
        assert_eq!(without_own(&content, false, false), content);
        // A computer toolset's member of the same name isn't it.
        let member = json!({"type": "tool_use", "id": "toolu_M", "name": SKILL_TOOL, "toolset_name": "computer", "input": {}});
        assert!(skill_calls(&json!([member])).is_empty());
    }

    #[test]
    fn claude_s_members_become_salsa_s_actions() {
        let c = one("left_click", json!({"coordinate": [200, 150]})).unwrap();
        assert_eq!(
            c.actions,
            vec![json!({"type": "click", "button": "left", "x": 200, "y": 150})]
        );
        let c = one(
            "double_click",
            json!({"coordinate": [1, 2], "text": "shift"}),
        )
        .unwrap();
        assert_eq!(
            c.actions,
            vec![
                json!({"type": "key_down", "key": "shift"}),
                json!({"type": "click", "button": "left", "count": 2, "x": 1, "y": 2}),
                json!({"type": "key_up", "key": "shift"}),
            ]
        );
        let c = one("type", json!({"text": "echo salsa"})).unwrap();
        assert_eq!(
            c.actions,
            vec![json!({"type": "type", "text": "echo salsa"})]
        );
        let c = one("key", json!({"text": "ctrl+s", "repeat": 2})).unwrap();
        assert_eq!(c.actions.len(), 2);
        assert_eq!(c.actions[0], json!({"type": "key", "keys": "ctrl+s"}));
        let c = one(
            "scroll",
            json!({"scroll_direction": "down", "scroll_amount": 5}),
        )
        .unwrap();
        assert_eq!(c.actions, vec![json!({"type": "scroll", "dx": 0, "dy": 5})]);
        let c = one(
            "left_click_drag",
            json!({"start_coordinate": [1, 2], "coordinate": [3, 4]}),
        )
        .unwrap();
        assert_eq!(
            c.actions[0]["path"],
            json!([{"x": 1, "y": 2}, {"x": 3, "y": 4}])
        );
        let c = one("wait", json!({"duration": 1.5})).unwrap();
        assert_eq!(c.actions, vec![json!({"type": "wait", "ms": 1500})]);
        assert_eq!(
            one("screenshot", json!({})).unwrap().after,
            After::Screenshot
        );
        assert_eq!(
            one("zoom", json!({"region": [10, 20, 110, 70]}))
                .unwrap()
                .after,
            After::Zoom(10, 20, 100, 50)
        );
        assert_eq!(
            one("cursor_position", json!({})).unwrap().after,
            After::Cursor
        );
    }

    #[test]
    fn calls_salsa_can_t_run_say_why() {
        assert!(one("left_click", json!({"coordinate": [1]})).is_err());
        assert!(one("scroll", json!({"scroll_direction": "sideways"})).is_err());
        assert!(one("key", json!({"text": ""})).is_err());
        assert!(one("hold_key", json!({"text": "shift", "duration": 30})).is_err());
        assert!(one("zoom", json!({"region": [0, 0, 2000, 10]})).is_err());
        assert!(
            one("triple_kick", json!({}))
                .unwrap_err()
                .contains("triple_kick")
        );
    }

    #[test]
    fn the_toolset_s_and_the_old_tool_s_calls_are_read() {
        let content = json!([
            {"type": "text", "text": "Clicking."},
            {"type": "tool_use", "id": "a", "name": "left_click", "toolset_name": "computer", "input": {"coordinate": [1, 2]}},
            {"type": "tool_use", "id": "b", "name": "computer", "input": {"action": "type", "text": "x"}},
            {"type": "tool_use", "id": "c", "name": "web_search", "input": {}},
        ]);
        let (calls, others) = computer_calls(&content);
        assert_eq!(
            calls
                .iter()
                .map(|c| (c.id.as_str(), c.member.as_str(), c.toolset))
                .collect::<Vec<_>>(),
            vec![("a", "left_click", true), ("b", "type", false)]
        );
        assert_eq!(calls[1].input.get("action"), None);
        assert_eq!(others, vec![("c".to_owned(), "web_search".to_owned())]);
        assert_eq!(said_of(&content), "Clicking.");
        assert_eq!(call_id("toolu_01A1a/x"), "toolu_01A1a-x");
    }

    /// `ask_person` is a desktop run's tool, and
    /// a terminal run's, whose prompt says the person takes over a terminal of their own; its
    /// input becomes `request_human`'s arguments or says what is wrong with it, and the model
    /// hears how its request ended.
    #[test]
    fn a_run_s_model_asks_for_a_person_and_hears_how_it_ended() {
        let named = |tools: &Value| {
            tools
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_owned))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            named(&terminal_tools(3600)),
            [
                "shell",
                "read_file",
                "write_file",
                ASK_TOOL,
                WAIT_TOOL,
                MESSAGE_TOOL,
                DONE_TOOL
            ]
        );
        assert!(TERMINAL_SYSTEM.contains(ASK_TOOL) && TERMINAL_SYSTEM.contains("take over"));
        // Every prompt says when to message a person.
        for system in [DESKTOP_SYSTEM, TERMINAL_SYSTEM, SEVERAL_SYSTEM] {
            assert!(system.contains("call message_person"), "{system}");
        }
        assert!(DESKTOP_SYSTEM.contains(ASK_TOOL));
        // Each system prompt says that only task_done ends the task.
        for system in [DESKTOP_SYSTEM, TERMINAL_SYSTEM, SEVERAL_SYSTEM] {
            assert!(system.ends_with(END_RULE), "{system}");
        }
        assert!(END_RULE.contains("only task_done ends the task"));
        // A desktop's prompt says how a file chooser accepts a file, and to look for a record before
        // creating it again; a shell's needs neither.
        for system in [DESKTOP_SYSTEM, SEVERAL_SYSTEM] {
            assert!(system.contains(DESKTOP_KNOW_HOW), "{system}");
        }
        assert!(!TERMINAL_SYSTEM.contains(DESKTOP_KNOW_HOW));
        assert!(DESKTOP_KNOW_HOW.contains("file chooser"));
        assert!(DESKTOP_KNOW_HOW.contains("press Alt+O or click Open"));
        assert!(DESKTOP_KNOW_HOW.contains("Enter or a double-click there can cancel it"));
        assert!(DESKTOP_KNOW_HOW.contains("check whether your last attempt already created one"));
        assert_eq!(terminal_tools(3600)[3], ask_tool(false));
        assert_eq!(
            ask_tool(true)["input_schema"],
            ask_tool(false)["input_schema"]
        );
        assert_eq!(
            ask_tool(true)["input_schema"]["properties"]["kind"]["enum"],
            json!(["login", "2fa", "captcha", "approval", "other"])
        );
        // Every kind is one request_human takes.
        for kind in ASK_KINDS {
            assert!(
                salsa_proto::control::RequestKind::parse(kind).is_some(),
                "{kind}"
            );
        }
        let input = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(
            ask_args(&input(
                json!({"kind": "login", "reason": "Sign in\nto the mail, please.\t"})
            )),
            Ok(
                json!({"kind": "login", "reason": "Sign in to the mail, please.", "timeout_ms": 600_000})
            )
        );
        assert_eq!(
            ask_args(&input(
                json!({"kind": "2fa", "reason": "The code", "wait_seconds": 10})
            ))
            .unwrap()["timeout_ms"],
            10_000
        );
        let refused = |v: Value| ask_args(&input(v)).unwrap_err();
        assert!(refused(json!({"kind": "help", "reason": "x"})).starts_with("kind must be"));
        assert!(refused(json!({"kind": "other"})).starts_with("reason must say"));
        assert!(refused(json!({"kind": "other", "reason": " \n "})).starts_with("reason must say"));
        assert!(
            refused(json!({"kind": "other", "reason": "é".repeat(251)}))
                .contains("502 bytes; it must be at most 500")
        );
        for wait in [json!(9), json!(3601), json!(30.5), json!("60")] {
            assert!(
                refused(json!({"kind": "other", "reason": "x", "wait_seconds": wait}))
                    .starts_with("wait_seconds must be"),
                "{wait}"
            );
        }

        let back = |state: &str, took: bool| {
            input(json!({
                "event": "lease_returned",
                "request": {"id": "hr-1", "kind": "login", "state": state},
                "human_activity": {"by": "dev", "took_control": took, "key_presses": 12, "pointer_presses": 3, "pastes": 0},
            }))
        };
        assert_eq!(
            ask_answer(&back("done", true), Some("hr-1")),
            "The person took over and has handed the computer back (12 key presses, 3 pointer \
             presses and 0 pastes). See for yourself what they did before you go on. This is the \
             screen now."
        );
        assert_eq!(
            ask_answer(&back("declined", false), Some("hr-1")),
            "The person handed the computer back without taking over: they didn't do what you \
             asked. This is the screen now."
        );
        assert!(
            ask_answer(&back("expired", false), Some("hr-1"))
                .starts_with("No one came before your request ran out")
        );
        // Another request's state isn't this one's: a person held the session, and nothing was asked.
        assert!(
            ask_answer(&back("expired", true), None)
                .starts_with("The person took over and has handed the computer back")
        );
        assert!(
            ask_answer(&back("done", false), None).starts_with("A person already had the computer")
        );
    }

    /// A desktop turn's calls run in the model's
    /// order. Those before its ask run first; the ask's own and the calls after it are answered
    /// without running: a second ask once a turn, a computer call as planned on a screen the
    /// person may have changed, another tool as unknown.
    #[test]
    fn a_turn_s_calls_after_its_ask_for_a_person_don_t_run() {
        let ask = |id: &str| json!({"type": "tool_use", "id": id, "name": ASK_TOOL, "input": {"kind": "login", "reason": "Sign in"}});
        let click = |id: &str| json!({"type": "tool_use", "id": id, "name": "left_click", "toolset_name": "computer", "input": {"coordinate": [1, 2]}});
        let content = json!([
            {"type": "text", "text": "Typing, then asking."},
            click("a"),
            {"type": "tool_use", "id": "b", "name": "computer", "input": {"action": "type", "text": "x"}},
            ask("c"),
            {"type": "tool_use", "id": "d", "name": "key", "toolset_name": "computer", "input": {"text": "Return"}},
            ask("e"),
            {"type": "tool_use", "id": "f", "name": "computer", "input": {"action": "screenshot"}},
            {"type": "tool_use", "id": "g", "name": "web_search", "input": {}},
        ]);
        let (before, (id, input), after) = at_ask(&content).unwrap();
        let (calls, others) = computer_calls(&before);
        assert_eq!(
            calls.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(others.is_empty());
        assert_eq!(
            (id.as_str(), input.get("kind")),
            ("c", Some(&json!("login")))
        );
        assert_eq!(
            after,
            vec![
                ("d".to_owned(), true, AFTER_ASK.to_owned()),
                ("e".to_owned(), false, ONE_ASK.to_owned()),
                ("f".to_owned(), false, AFTER_ASK.to_owned()),
                (
                    "g".to_owned(),
                    false,
                    "Salsa has no tool named web_search".to_owned()
                ),
            ]
        );
        // The ask first: nothing runs before it, and every call after it is answered.
        let (before, (id, _), after) = at_ask(&json!([ask("x"), click("y")])).unwrap();
        assert_eq!((before, id.as_str(), after.len()), (json!([]), "x", 1));
        // An ask in the toolset's name isn't the runner's; a turn with no ask runs as it did.
        let theirs = json!([{"type": "tool_use", "id": "z", "name": ASK_TOOL, "toolset_name": "computer", "input": {}}]);
        assert_eq!(at_ask(&theirs), None);
        assert_eq!(at_ask(&json!([click("a")])), None);
        assert!(
            ask_tool(true)["description"]
                .as_str()
                .unwrap()
                .contains("runs none after it")
        );
    }

    /// A terminal run's ask gives the person a terminal of their own (the
    /// account's login shell), which the tool's description says, with what to put in the reason;
    /// the model hears how the request ended in a terminal's words, and its screen as text.
    #[test]
    fn a_terminal_run_s_ask_gives_the_person_a_terminal() {
        let said = ask_tool(false)["description"].as_str().unwrap().to_owned();
        for words in [
            "opens a terminal on the host for them",
            "your shell commands don't run in it",
            "Say in reason what to run or type",
            "runs none of your calls after it",
        ] {
            assert!(said.contains(words), "{words}");
        }
        assert!(!said.contains("screen)") && !said.contains("computer"));
        assert_eq!(PERSON_SHELL, "exec \"${SHELL:-/bin/sh}\" -l");
        let input = |v: Value| v.as_object().cloned().unwrap();
        let back = |state: &str, took: bool| {
            input(json!({
                "event": "lease_returned",
                "request": {"id": "hr-1", "kind": "approval", "state": state},
                "human_activity": {"by": "dev", "took_control": took, "key_presses": 9, "pointer_presses": 0, "pastes": 1, "job": "j-1"},
            }))
        };
        assert_eq!(
            ask_words(&back("done", true), Some("hr-1"), "session"),
            "The person took over and has handed the session back (9 key presses, 0 pointer \
             presses and 1 pastes). See for yourself what they did before you go on."
        );
        assert_eq!(
            ask_words(&back("expired", false), Some("hr-1"), "session"),
            "No one came before your request ran out: nothing was done for you, and the session \
             is yours again."
        );
        // The desktop's words are the same with its computer, and the screen after them.
        assert_eq!(
            ask_answer(&back("declined", false), Some("hr-1")),
            format!(
                "{} This is the screen now.",
                ask_words(&back("declined", false), Some("hr-1"), "computer")
            )
        );
        // The screen: its lines, their trailing blanks cut, up to the last that isn't blank.
        let screen = |lines: Value| {
            screen_text(&input(
                json!({"screen": {"cols": 100, "rows": 30, "lines": lines}}),
            ))
        };
        assert_eq!(
            screen(json!([
                "$ sudo true   ",
                "[sudo] password for dev: ",
                "$ ",
                "",
                "  "
            ])),
            "$ sudo true\n[sudo] password for dev:\n$"
        );
        assert_eq!(screen(json!(["", ""])), "");
        assert_eq!(screen_text(&Map::new()), "");
        // The calls after the ask, in words of a terminal's.
        assert!(TERMINAL_AFTER_ASK.starts_with("Not run: it came after ask_person"));
        assert!(!TERMINAL_AFTER_ASK.contains("screen it was"));
    }

    /// `wait_for`'s input becomes the edge's wait or says what is wrong; the
    /// model hears how it ended; the conversation is kept without its screenshots; and a turn a
    /// restart cut is answered, call by call, with the screen now.
    #[test]
    fn a_run_waits_for_a_change_and_is_kept_without_its_screenshots() {
        let input = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(
            wait_args(
                &input(json!({"what": " the\n file ", "command": "test -e /tmp/x"})),
                false,
                3600
            ),
            Ok(
                json!({"what": "the file", "check_every": 60, "until": 3600, "command": "test -e /tmp/x"})
            )
        );
        assert_eq!(
            wait_args(
                &input(json!({"what": "a window", "check_every": 5, "until": 120})),
                true,
                3600
            ),
            Ok(json!({"what": "a window", "check_every": 5, "until": 120, "command": null}))
        );
        for (bad, desktop, why) in [
            (json!({}), true, "wait_for needs what"),
            (json!({"what": ""}), true, "what must be"),
            (
                json!({"what": "x", "check_every": 1}),
                true,
                "check_every must be",
            ),
            (json!({"what": "x", "until": 3601}), true, "until must be"),
            (
                json!({"what": "x", "command": "true"}),
                true,
                "command is a terminal's",
            ),
            (json!({"what": "x"}), false, "wait_for needs command"),
        ] {
            let said = wait_args(&input(bad.clone()), desktop, 3600).unwrap_err();
            assert!(said.starts_with(why), "{bad}: {said}");
        }
        assert_eq!(
            wait_tool(false, 3600)["input_schema"]["required"],
            json!(["what", "command"])
        );
        assert_eq!(
            wait_tool(true, 3600)["input_schema"]["required"],
            json!(["what"])
        );
        assert!(
            wait_tool(true, 3600)["input_schema"]["properties"]
                .get("command")
                .is_none()
        );
        assert_eq!(terminal_tools(3600)[4], wait_tool(false, 3600));
        assert!(DESKTOP_SYSTEM.contains(WAIT_TOOL) && TERMINAL_SYSTEM.contains(WAIT_TOOL));

        let answer = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(
            wait_words(&answer(json!({"why": "came", "checks": 3, "waited_s": 125, "exit_code": 0, "output": "yes\n"})), false),
            ("It came: the command exited 0, after 2 min and 3 checks. The command's last check exited 0. Its output:\nyes".into(), false)
        );
        assert_eq!(
            wait_words(
                &answer(json!({"why": "came", "checks": 1, "waited_s": 4})),
                true
            )
            .0,
            "The screen changed, after 4 s and 1 check. This is the screen now."
        );
        assert_eq!(
            wait_words(&answer(json!({"why": "woken", "checks": 2, "waited_s": 7300, "check": "target_unreachable: down"})), false).0,
            "The person woke you, after 2 h 1 min and 2 checks: look now. The command's last check: target_unreachable: down."
        );
        assert_eq!(
            wait_words(
                &answer(json!({"error": "until must be at least 1 second"})),
                false
            ),
            (
                "Salsa couldn't wait: until must be at least 1 second".into(),
                true
            )
        );
        let (refused, error) = wait_words(
            &answer(
                json!({"why": "refused", "checks": 1, "waited_s": 0, "check": "approval_required: Confirm: …"}),
            ),
            false,
        );
        assert!(!error);
        assert!(
            refused.starts_with(
                "Salsa can't check for you: the person's policy holds or denies your command"
            ) && refused.ends_with("The command's last check: approval_required: Confirm: ….")
                && refused.contains("Wait with another command"),
            "{refused}"
        );
        assert_eq!(span(90_000), "1 d 1 h");

        // Kept: every image, at any depth, as words.
        let messages = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "Do it"}, image_block("png:1")]}),
            json!({"role": "assistant", "content": [{"type": "tool_use", "id": "toolu_A", "name": "computer", "toolset_name": "computer", "input": {"action": "screenshot"}}]}),
            json!({"role": "user", "content": [result("toolu_A", true, vec![image_block("png:2")], false)]}),
        ];
        let kept = saved(&messages);
        assert!(!kept.to_string().contains("png:"), "{kept}");
        assert_eq!(
            kept["messages"][0]["content"][1],
            text_block(IMAGE_LEFT_OUT)
        );
        assert_eq!(
            kept["messages"][2]["content"][0]["content"][0],
            text_block(IMAGE_LEFT_OUT)
        );
        assert_eq!(kept["messages"][1], messages[1]);

        // A cut turn: each call hears it may not have run, the screen now on the last.
        let session = Session {
            target: "box".into(),
            desktop: true,
            handle: "sh-1".into(),
            lane: "ru-1/main".into(),
            step: None,
            size: IMAGE,
            png: Some("png:now".into()),
            cursor: None,
            tty: None,
            open: json!({}),
            said: None,
            marked: false,
            drawn_now: false,
        };
        let cut = json!([
            {"type": "text", "text": "Clicking."},
            {"type": "tool_use", "id": "toolu_1", "name": "left_click", "toolset_name": "computer", "input": {}},
            {"type": "tool_use", "id": "toolu_2", "name": "ask_person", "input": {}},
        ]);
        let results = interrupted(&cut, &session);
        assert_eq!(results.len(), 2);
        assert_eq!(
            results[0],
            result("toolu_1", true, vec![text_block(INTERRUPTED)], true)
        );
        assert_eq!(
            results[1],
            result(
                "toolu_2",
                false,
                vec![text_block(INTERRUPTED), image_block("png:now")],
                true
            )
        );
    }

    /// A run over an SSH host and two desktops has the toolset, a way
    /// to move it between the desktops, the terminal tools naming their host, ask_person and
    /// wait_for naming their target; the model is told each target and what it is.
    #[test]
    fn a_run_over_several_targets_has_tools_that_name_them() {
        let target = |name: &str, desktop: bool| salsa_ipc::runner::Target {
            name: name.into(),
            desktop,
            about: String::new(),
        };
        let start = Start {
            run: "ru-1".into(),
            task: "Copy the code".into(),
            target: "dev-ssh".into(),
            desktop: false,
            about: "a shell on an SSH host (tags: dev)".into(),
            also: vec![target("dev-vnc", true), target("ops-vnc", true)],
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            max_turns: 5,
            resume: false,
            max_wait_s: 60,
            skills: Vec::new(),
            guide: None,
        };
        let tools = several_tools(&start);
        let names: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().or(t["type"].as_str()).unwrap())
            .collect();
        assert_eq!(
            names,
            [
                TOOLSET,
                USE_DESKTOP,
                "shell",
                "read_file",
                "write_file",
                ASK_TOOL,
                SHOW_TOOL,
                WAIT_TOOL,
                MESSAGE_TOOL,
                DONE_TOOL
            ]
        );
        // wait_for names the target it checks: any of them, a command on an SSH host.
        let wait = &tools[7]["input_schema"];
        assert_eq!(
            wait["properties"]["target"]["enum"],
            json!(["dev-ssh", "dev-vnc", "ops-vnc"])
        );
        assert_eq!(wait["required"], json!(["target", "what"]));
        assert_eq!(wait["properties"]["until"]["maximum"], 60);
        assert!(wait["properties"]["command"].is_object());
        assert!(several_system_of(&start).contains("call wait_for alone, naming the target"));
        assert_eq!(
            tools[1]["input_schema"]["properties"]["target"]["enum"],
            json!(["dev-vnc", "ops-vnc"])
        );
        assert_eq!(
            tools[2]["input_schema"]["properties"]["target"]["enum"],
            json!(["dev-ssh"])
        );
        assert_eq!(
            tools[2]["input_schema"]["required"],
            json!(["target", "command"])
        );
        assert_eq!(
            tools[5]["input_schema"]["properties"]["target"]["enum"],
            json!(["dev-ssh", "dev-vnc", "ops-vnc"])
        );
        let system = several_system_of(&start);
        assert!(system.ends_with(
            "Your targets:\n- dev-ssh: a shell on an SSH host (tags: dev)\n- dev-vnc: a desktop\n- ops-vnc: a desktop"
        ), "{system}");
        // One desktop alone: no use_desktop.
        let start = Start {
            target: "dev-vnc".into(),
            desktop: true,
            also: vec![target("ops-vnc", false)],
            ..start
        };
        let names: Vec<String> = several_tools(&start)
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                t["name"]
                    .as_str()
                    .or(t["type"].as_str())
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            names,
            [
                TOOLSET,
                "shell",
                "read_file",
                "write_file",
                ASK_TOOL,
                SHOW_TOOL,
                WAIT_TOOL,
                MESSAGE_TOOL,
                DONE_TOOL
            ]
        );
        // Desktops alone: a wait there has no command.
        let start = Start {
            also: vec![target("ops-vnc", true)],
            ..start
        };
        let tools = several_tools(&start);
        let wait = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == WAIT_TOOL)
            .unwrap();
        assert!(wait["input_schema"]["properties"].get("command").is_none());
    }

    /// A kept conversation says its screenshots in words, which
    /// is an edit to what the model thought on, so a desktop's goes on with none of its thinking
    /// (Claude refuses a request that sends such a block back); a terminal's keeps it all.
    #[test]
    fn a_resumed_run_that_held_a_screenshot_goes_on_without_its_thinking() {
        let thinking =
            |n: u8| json!({"type": "thinking", "thinking": "", "signature": format!("sig{n}")});
        let desktop = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "Type it"}, image_block("png0")]}),
            json!({"role": "assistant", "content": [
                thinking(0), {"type": "text", "text": "I click."},
                {"type": "tool_use", "id": "t0", "name": "left_click", "toolset_name": "computer", "input": {"coordinate": [1, 2]}}]}),
            json!({"role": "user", "content": [result("t0", true, vec![text_block("OK"), image_block("png1")], false)]}),
            json!({"role": "assistant", "content": [
                thinking(1), {"type": "redacted_thinking", "data": "r"},
                {"type": "tool_use", "id": "t1", "name": "screenshot", "toolset_name": "computer", "input": {}}]}),
        ];
        let resumed = |conversation: &[Value]| {
            let mut messages = saved(conversation)["messages"].as_array().unwrap().clone();
            let mut last = messages.pop().unwrap()["content"].take();
            forget_stale_thinking(&mut messages, &mut last);
            (messages, last)
        };
        let (messages, last) = resumed(&desktop);
        assert_eq!(
            messages,
            [
                json!({"role": "user", "content": [{"type": "text", "text": "Type it"}, {"type": "text", "text": IMAGE_LEFT_OUT}]}),
                json!({"role": "assistant", "content": [desktop[1]["content"][1], desktop[1]["content"][2]]}),
                json!({"role": "user", "content": [result("t0", true, vec![text_block("OK"), text_block(IMAGE_LEFT_OUT)], false)]}),
            ]
        );
        // The answer the restart cut: its call is still there to be answered.
        assert_eq!(last, json!([desktop[3]["content"][2]]));
        // A terminal's conversation is kept as it was sent: nothing the model thought on changed.
        let terminal = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "Print it"}]}),
            json!({"role": "assistant", "content": [
                thinking(0), {"type": "tool_use", "id": "t0", "name": "shell", "input": {"command": "date"}}]}),
            json!({"role": "user", "content": [result("t0", false, vec![text_block("now")], false)]}),
            json!({"role": "assistant", "content": [thinking(1), {"type": "text", "text": "Which one?"}]}),
        ];
        let (messages, last) = resumed(&terminal);
        assert_eq!(messages, terminal[..3]);
        assert_eq!(last, terminal[3]["content"]);
    }

    /// A run's requests all begin with one system prompt and one list
    /// of tools, byte for byte, which is what lets its provider read them from its cache. They
    /// are made from the run's targets, limits and skills: nothing of this run alone (its id,
    /// its task, whether it resumed), and nothing that differs from one call to the next.
    #[test]
    fn a_run_s_system_prompt_and_tools_are_the_same_at_every_request() {
        let target = |name: &str, desktop: bool| salsa_ipc::runner::Target {
            name: name.into(),
            desktop,
            about: String::new(),
        };
        let terminal = Start {
            run: "ru-7f3a".into(),
            task: "Print the kernel version at 10:42".into(),
            target: "dev-ssh".into(),
            desktop: false,
            about: String::new(),
            also: Vec::new(),
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            max_turns: 50,
            resume: false,
            max_wait_s: 3600,
            skills: Vec::new(),
            guide: None,
        };
        let desktop = Start {
            target: "dev-vnc".into(),
            desktop: true,
            ..terminal.clone()
        };
        let several = Start {
            also: vec![target("dev-vnc", true), target("ops-vnc", true)],
            ..terminal.clone()
        };
        let skilled = Start {
            skills: vec![salsa_ipc::runner::SkillBrief {
                name: "restart".into(),
                description: "Restart a service".into(),
                inputs: vec!["service".into()],
            }],
            ..desktop.clone()
        };
        let text = |start: &Start| {
            let (system, tools) = prefix(start);
            (system, tools.to_string())
        };
        for start in [&terminal, &desktop, &several, &skilled] {
            let first = text(start);
            // Another run of the same kind, later, resumed: the same bytes.
            let other = Start {
                run: "ru-0b91".into(),
                task: "Something else entirely".into(),
                resume: true,
                max_turns: 7,
                ..start.clone()
            };
            assert_eq!(text(&other), first);
            assert_eq!(text(start), first);
            for of_the_run in ["ru-7f3a", "10:42", "Print the kernel"] {
                assert!(!first.0.contains(of_the_run) && !first.1.contains(of_the_run));
            }
        }
        // The tools in one order: a desktop's, a terminal's, and a skill's before task_done.
        let names = |start: &Start| -> Vec<String> {
            prefix(start)
                .1
                .as_array()
                .unwrap()
                .iter()
                .map(|t| {
                    t.get("name")
                        .unwrap_or(&t["type"])
                        .as_str()
                        .unwrap()
                        .to_owned()
                })
                .collect()
        };
        assert_eq!(
            names(&desktop),
            [
                TOOLSET,
                ASK_TOOL,
                SHOW_TOOL,
                WAIT_TOOL,
                MESSAGE_TOOL,
                DONE_TOOL
            ]
        );
        assert_eq!(
            names(&terminal),
            [
                "shell",
                "read_file",
                "write_file",
                ASK_TOOL,
                WAIT_TOOL,
                MESSAGE_TOOL,
                DONE_TOOL
            ]
        );
        assert_eq!(
            names(&skilled),
            [
                TOOLSET,
                ASK_TOOL,
                SHOW_TOOL,
                WAIT_TOOL,
                MESSAGE_TOOL,
                SKILL_TOOL,
                DONE_TOOL
            ]
        );
        // The skills end the system prompt.
        assert_eq!(prefix(&desktop).0, DESKTOP_SYSTEM);
        assert_eq!(prefix(&terminal).0, TERMINAL_SYSTEM);
        assert!(
            prefix(&skilled)
                .0
                .ends_with("- restart: Restart a service (inputs: service)")
        );
    }
}
