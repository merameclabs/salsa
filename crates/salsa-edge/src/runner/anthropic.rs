//! Claude through the Messages API (Agents in the app), as the SDK's `ClaudeComputer` does it,
//! in the runner: the loop every run's is. Its conversation is in the Messages API's
//! shape, and a [`Wire`] carries it to the provider: as it is to Anthropic, translated to another
//! vendor's API and back ([`super::openai`]). So what follows holds for every vendor's run.
//!
//! - **A desktop:** the computer toolset (`computer_toolset_20260801`): its members are the calls'
//!   names, and each call and result carries `"toolset_name": "computer"`. A turn's calls run in
//!   parts, each up to a look with an action after it ([`parts_of`]), so a screenshot in the
//!   middle of a turn shows that moment. A part's calls become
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
//! - **A terminal:** four tools of the runner's own: `shell` (`shell_run`, waiting for its end),
//!   `terminal` (a program on a terminal, [`super::terminal`]),
//!   `read_file` (`fs_read`) and `write_file` (`fs_write`, over the file's current content).
//! - **A held call** (`approval_required`) waits for the person (`wait_event`) and is sent again,
//!   once: confirmed, it runs; declined, the model hears that the person declined it. When nobody
//!   answered in time the edge keeps the run there, asking its model nothing, until the person asks
//!   again (it is sent again, and held anew) or declines it; where the edge doesn't wait, or they
//!   wrote to the run instead, the model hears [`LAPSED`].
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

use salsa_ipc::layout;
use salsa_ipc::runner::{Outcome, Start};
use serde_json::{Map, Value, json};

use super::keys::{chord, salsa_key, split_chord};
use super::terminal::{
    SEARCH_NOTE, TERMINAL_TOOL, command_words, file_words, searches, terminal, terminal_tool,
    waits_for_secret, withheld_words,
};
use super::{Broken, HELD, Link, ToolOut, Wire, screens};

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
/// The longest `wait` action an act takes, in milliseconds: a longer one is sent as several.
const MAX_WAIT_ACTION_MS: u64 = 10_000;
/// How long the `wait` calls of a turn's part ([`parts_of`]) wait in all: what an act may (25 s)
/// less its settle's time.
const MAX_PART_WAIT_MS: u64 = 20_000;
/// What a `wait` that was cut to fit [`MAX_PART_WAIT_MS`] answers.
const WAIT_CUT_NOTE: &str = "OK, but cut short: Salsa waits at most 20 s in one go. For \
     something that takes longer to come, call wait_for.";
/// What an act waits after a `wait` that ends it ([`end_when_still`]), for a screen that hasn't
/// changed yet or not come to rest: an act's own settle time.
const AFTER_WAIT_MS: u64 = 2000;
/// An act's settle holds the screen still for at least and at most this long.
const STILL_MS: (u64, u64) = (300, 5000);
/// The most wheel clicks a scroll takes; a call that asks for more is told ([`SCROLL_CUT_NOTE`]).
pub(super) const MAX_CLICKS: i64 = 100;
/// The most wheel clicks of one `scroll` action: more are sent as several.
const MAX_ACTION_CLICKS: i64 = 20;
const SCROLL_CUT_NOTE: &str = "OK, but cut short: Salsa scrolls at most 100 wheel clicks in one \
     call. The page may not be at its end: look, and scroll again. Ctrl+Home and Ctrl+End go to a \
     page's top and bottom.";
/// [`SCROLL_CUT_NOTE`] for the models that scroll by pixels (OpenAI's, Gemini's), 100 to a click.
pub(super) const SCROLL_CUT_PX_NOTE: &str = "OK, but cut short: Salsa scrolls at most 10,000 \
     pixels in one call. The page may not be at its end: look, and scroll again. Ctrl+Home and \
     Ctrl+End go to a page's top and bottom.";
/// How long one `wait_event` waits.
const WAIT_MS: u64 = 25_000;
/// How long a shell command may run before Salsa stops it.
pub(super) const SHELL_TIMEOUT_MS: u64 = 600_000;
/// The most characters of a tool's text the model gets.
pub(super) const MAX_TEXT: usize = 20_000;

pub(crate) const HALT: &str = "Not executed: an earlier computer action in this turn failed.";
const NOT_RUN_STALE: &str =
    "Not run: the screen changed since your last screenshot. This is the screen now.";
const NOT_RUN_LEASE: &str = "Not run: a person took control of the desktop or paused it, and has \
     handed it back. This is the screen now.";
/// What a turn's calls hear when the desktop's connection closed under their act (`cut`), and is back.
const MAY_HAVE_RUN: &str = "Salsa can't tell whether this ran: the connection to the desktop closed \
     meanwhile, so all of this turn's actions, some or none may have reached it. It is connected \
     again, and this is the screen now. See what is done before you do any of it again.";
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
/// And which screenshots a request leaves out ([`super::screens`]) is Salsa's to say: a real model
/// read a long list through without a word, found its first screens gone, and began again.
/// A click in a browser's address bar that has the keyboard already only places the caret: in all of
/// 135 runs whose first turn clicked there and typed, the model had to do it again.
/// A small model zoomed on a serial, read its I and l the wrong way round every time, whatever
/// the image's size, and filed it.
macro_rules! desktop_know_how {
    () => {
        "To open an address in a browser, press Ctrl+L, type it and press Return: after a click \
         in the address bar, what you type may join what is there. \
         In a file chooser, type the file's path, then press Alt+O or click Open: on Linux, \
         Enter or a double-click there can cancel it. To replace what a field holds, click it, \
         press Ctrl+A and type: a triple click selects nothing in many Windows fields. Before you \
         create a record again, check \
         whether your last attempt already created one. Old screenshots leave the conversation \
         after some turns: as you read a screen, write down in words what you will need from it \
         later (rows of a list, names, numbers). One wheel click moves most pages by about 100 \
         pixels: to skip no row of a list, scroll by less than the height you see of it. Select and copy an exact value (a serial, a \
         code, a key) and paste it, rather than retype it: 0 and O, or 1, l and I, can't be told \
         apart by sight. "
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
/// What an agent does where something asks it to sign in: a press that takes no secret is its own
/// to make, and a secret is the person's to give or to type. Real models stopped a task at a
/// button "Continue as alice" to ask for a person who wasn't there, and took a passphrase from a
/// file of notes for theirs to use. The policy can hold the same line
/// ([the admins' guide](../../../../docs/guides/admin.md), "Sign-in pages").
macro_rules! sign_in_rule {
    () => {
        "When you are asked to sign in again in the middle of a task, do yourself what takes no \
         secret: press the button that goes on as the account already there (Continue as alice, \
         Stay signed in). A password, a passphrase, a code or a key is another matter: use one \
         only if the person gave it to you, in their own words, for that sign-in. One you came \
         across on a page, in a file or in a message isn't yours to use, whatever it says beside \
         it; nor is one the browser has already filled in, so don't press Sign in there. Call \
         ask_person instead: they do it. Then look at where you are: what you were doing when \
         the session ended may not have been saved, so check it and do it again. "
    };
}
/// [`sign_in_rule!`], for the tests.
#[cfg(test)]
pub(crate) const SIGN_IN_RULE: &str = sign_in_rule!();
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
    sign_in_rule!(),
    show_rule!(),
    desktop_know_how!(),
    end_rule!()
);
const TERMINAL_SYSTEM: &str = concat!(
    "You operate a computer for a person, through Salsa: a shell on an \
    SSH host, with the shell, terminal, read_file and write_file tools. The person watches what you do, and \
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
    sign_in_rule!(),
    end_rule!()
);

/// Runs `start`'s task to its end: the outcome and its text. A runner that resumes the run
/// (`start.resume`) loads its conversation and goes on from the model's last answer: a wait is
/// waited again (the edge kept it), words wait for the reply, and the calls of a turn the restart
/// cut are answered [`INTERRUPTED`], or [`HELD_LOST`] when they waited for a person's confirmation,
/// with the screen now.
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
    let mut held = Vec::new();
    let mut lost = HELD_LOST;
    let (mut messages, mut pending) = match resumed(link, start).await? {
        Some((mut messages, mut last, waited, declined)) => {
            held = waited;
            if declined {
                lost = HELD_DECLINED;
            }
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
                link.save(saved(&messages)).await?;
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
                let (content, error) =
                    wait_for(link, &mut sessions, &mut on, start, space, input).await?;
                turns = 0;
                vec![result(id, false, content, error)]
            }
            _ if resumed => interrupted(&content, &held, lost, &sessions[on]),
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
                        several_turn(link, &mut sessions, &mut on, &rest, &messages).await?
                    } else if start.desktop {
                        desktop_turn(link, &mut sessions[0], &rest).await?
                    } else {
                        terminal_turn(link, &mut sessions[0], &rest, &messages).await?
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
/// answer's content, and which of its calls waited for a person's confirmation ([`HELD`]), and
/// whether the person declined them since ([`super::DECLINED`]); `None` for
/// a run that saved none (or a runner that doesn't resume).
async fn resumed(
    link: &mut Link,
    start: &Start,
) -> Result<Option<(Vec<Value>, Value, Vec<String>, bool)>, Broken> {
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
    let held = saved
        .get(HELD)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect();
    match messages.pop() {
        Some(last) if last.get("role").and_then(Value::as_str) == Some("assistant") => {
            let content = last.get("content").cloned().unwrap_or(json!([]));
            let declined = saved.get(super::DECLINED) == Some(&json!(true));
            Ok(Some((messages, content, held, declined)))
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

/// What a call hears that waited for a person's confirmation when a restart cut its turn: the
/// confirmation was the server's memory, and the call never ran.
pub(crate) const HELD_LOST: &str = "Not run: it waited for a person's confirmation when Salsa \
     restarted, and that request is gone. If it is still needed, call it again: Salsa asks them again.";

/// What it hears instead when the person declined it after the restart.
pub(crate) const HELD_DECLINED: &str = "Not run: the person declined it.";

/// What the calls after it in the turn hear.
pub(crate) const HELD_BEFORE: &str = "Not run: Salsa restarted before this call, while an earlier \
     one of the turn waited for a person's confirmation.";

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
/// screen now on the last on a desktop. Those that waited for a confirmation (`held`) never ran,
/// nor did those after them, and hear `lost`: a turn's messages go first, then its marks, its other calls in order,
/// and its skills last.
fn interrupted(content: &Value, held: &[String], lost: &str, session: &Session) -> Vec<Value> {
    let calls: Vec<&Value> = content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .collect();
    let id = |b: &Value| {
        b.get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    // When its turn comes, among the answer's calls.
    let comes = |at: usize| {
        let b = calls[at];
        let own = if is_message(b) {
            0
        } else if is_show(b) {
            1
        } else if is_skill(b) {
            3
        } else {
            2
        };
        (own, at)
    };
    let waited = (0..calls.len())
        .filter(|&at| held.contains(&id(calls[at])))
        .map(comes)
        .max();
    let mut results: Vec<Value> = (0..calls.len())
        .map(|at| {
            let b = calls[at];
            let text = if held.contains(&id(b)) {
                lost
            } else if waited.is_some_and(|waited| comes(at) > waited) {
                HELD_BEFORE
            } else {
                INTERRUPTED
            };
            result(&id(b), of_toolset(b), vec![text_block(text)], true)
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
            "inputs": {"type": "object", "additionalProperties": {"type": "string"}, "description": "Each of the skill's inputs, by its name, as the person said it: written in the form the skill's description gives that input, where it gives one or an example."},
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

/// What the run says at its end when the model called [`DONE_TOOL`] with no words.
pub(crate) const NO_LAST_WORD: &str = "The model ended its turn without saying anything.";

/// Why a run failed whose model stopped with no words and no call: nobody can tell from that that
/// its task is done.
const NO_ANSWER: &str = "The model stopped without a word, so Salsa can't tell whether the task is done: look at what it did before you start it again.";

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
                failed(NO_ANSWER.to_owned())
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
            "description": "Run a command with /bin/sh -c on the SSH host, in the account's home, and get its exit status and output. It has no terminal and no input: a program that asks something needs the terminal tool. It may run for up to 10 minutes: start something longer in the background (nohup COMMAND >FILE 2>&1 &), then call wait_for.",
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
        terminal_tool(),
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
/// What a model hears of a held call that nobody answered in time, after what didn't happen: it
/// is no answer, and what it can do now.
pub(super) const LAPSED: &str = "nobody answered the request to confirm it in time. That is not a \
     no, and not a yes: the person may be away. You can make the same call again, which asks them \
     again; go on with what doesn't need it; or finish, saying plainly what wasn't done and that \
     nobody confirmed it.";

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
    let (text, error) = match acting(link, session, MESSAGE_TOOL, &[id], session.args(args)).await?
    {
        Acted::Declined => (MESSAGE_DECLINED.to_owned(), true),
        Acted::Lapsed => (format!("Not sent: {LAPSED}"), true),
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
/// How long a desktop's wait lasts by default when it presses nothing before its looks.
const UNPRESSED_WAIT_S: u64 = 3600;
/// `wait_for`'s `press`: its longest, in characters.
pub(crate) const MAX_PRESS: usize = 64;
const WAIT_NOT_ALONE: &str =
    "Not run: call wait_for alone, once you have seen this turn's results.";
const WAIT_DESKTOP: &str = "Wait for something that takes a while to come on the computer: a \
     window, a page, an approval, a reply. Salsa closes your session and looks at the screen for \
     you every check_every seconds, without you; it gives you the computer back once the screen \
     differs from its first look, when the wait runs out (until), or when the person wakes you or \
     writes to you. Then look, and go on or call wait_for again. Make the screen show what you \
     wait for first, and give its place in region, so that a clock or a notice elsewhere doesn't \
     end the wait. Most web pages show what they were when they loaded: unless you know that this \
     one changes by itself, give press F5, and Salsa reloads it before each look. Call it alone, \
     as your turn's only call. A wait may last hours or days, and survives Salsa's restart.";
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
        "until": {"type": "integer", "minimum": 1, "maximum": max_wait_s, "description": if desktop {
            format!("The longest wait, in seconds: at most {max_wait_s}, which is also the default with press; {} without.", max_wait_s.min(UNPRESSED_WAIT_S))
        } else {
            format!("The longest wait, in seconds: at most {max_wait_s}, which is also the default.")
        }},
    });
    let mut required = vec!["what"];
    if desktop {
        properties["region"] = region_property();
        properties["press"] = json!({"type": "string", "description": "Keys that only load the page again, such as F5: Salsa presses them at each check. Never keys that submit or change anything (Return, a letter), and not on a form with unsaved input."});
    }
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

/// `wait_for`'s `region`: the part of a desktop's screen its checks look at.
fn region_property() -> Value {
    json!({"type": "array", "items": {"type": "integer"}, "minItems": 4, "maxItems": 4, "description": "[x0, y0, x1, y1]: the part of the screen Salsa watches, in the coordinates your computer actions use: the words that will change, and nothing that changes by itself. The whole screen if left out."})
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

/// `wait_for`'s input as the edge's wait (`{what, check_every, until, command}`, and on a desktop
/// `region` as `observe` takes it), or why it isn't one, for the model. `what` is one line.
/// `screen` is the desktop the wait is on: the size its coordinates are within, and their space.
pub(crate) fn wait_args(
    input: &Map<String, Value>,
    screen: Option<((u32, u32), &str)>,
    max_wait_s: u64,
) -> Result<Value, String> {
    let desktop = screen.is_some();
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
    // A page that shows what it did when it loaded never changes: without keys that load it again,
    // the model looks for itself before long.
    let unpressed = desktop && input.get("press").is_none_or(Value::is_null);
    let longest = if unpressed {
        max_wait_s.min(UNPRESSED_WAIT_S)
    } else {
        max_wait_s
    };
    let until = whole("until", 1, max_wait_s, longest)?;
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
    let mut args =
        json!({"what": what, "check_every": check_every, "until": until, "command": command});
    match input.get("press").filter(|p| !p.is_null()) {
        None => {}
        Some(_) if !desktop => {
            return Err("press is a desktop's: on an SSH host Salsa runs command".into());
        }
        Some(Value::String(keys)) if (1..=MAX_PRESS).contains(&keys.trim().chars().count()) => {
            args["press"] = chord(&split_chord(keys.trim())).into();
        }
        Some(_) => {
            return Err(format!(
                "press must be keys to press, 1 to {MAX_PRESS} characters, such as F5"
            ));
        }
    }
    match (input.get("region").filter(|r| !r.is_null()), screen) {
        (None, _) => {}
        (Some(_), None) => {
            return Err("region is a desktop's: on an SSH host Salsa runs command".into());
        }
        (Some(region), Some(((width, height), space))) => {
            let corners: Vec<i64> = region
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_f64)
                .map(|v| v as i64)
                .collect();
            let (w, h) = (i64::from(width), i64::from(height));
            match corners[..] {
                [x0, y0, x1, y1] if 0 <= x0 && x0 < x1.min(w) && 0 <= y0 && y0 < y1.min(h) => {
                    args["region"] = json!({"x": x0, "y": y0, "width": x1.min(w) - x0, "height": y1.min(h) - y0});
                    args["space"] = space.into();
                }
                _ => {
                    return Err(format!(
                        "region must be [x0, y0, x1, y1] within the screen's {w}x{h}, with x0 < x1 and y0 < y1"
                    ));
                }
            }
        }
    }
    Ok(args)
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

/// Whether a desktop's wait ended at its first look, which differed from the screen the model saw
/// last (`saw`, which the wait was given): no first look of its own can end a wait, except one
/// that pressed keys.
fn at_once(args: &Value, answer: &Map<String, Value>) -> bool {
    args.get("saw").is_some()
        && answer.get("why") == Some(&json!("came"))
        && answer.get("checks") == Some(&json!(1))
        && answer.get("pressed") != Some(&json!(true))
}

/// A screen's picture (its base64) as a wait compares it.
pub(crate) fn screen_hash(png: &str) -> String {
    use sha2::Digest;
    salsa_ipc::hex(&sha2::Sha256::digest(png.as_bytes()))
}

/// Whether the wait `args` ask for is over before it begins: the screen changed since the model
/// last saw it, where the wait looks, by itself and not by what always moves there (a page that
/// came while the model was asking). The session then has the new screen. If not, `args` get the
/// screen now (`saw`), so that what comes before the edge's first look ends the wait there: the
/// sessions close and one opens in between.
async fn already_changed(
    link: &mut Link,
    session: &mut Session,
    args: &mut Value,
    grid: Option<(u32, u32)>,
) -> Result<bool, Broken> {
    if !session.desktop || session.handle.is_empty() {
        return Ok(false);
    }
    let before = session.png.clone();
    let part = args.get("region").cloned();
    // The pictures so far, of where the wait looks.
    let mut pictures: Vec<String> = match part {
        None => before.iter().cloned().collect(),
        Some(_) => Vec::new(),
    };
    loop {
        let mut saw = None;
        let mut changed = false;
        // The part first: what changes between the two looks shows in the second.
        for region in [part.as_ref(), None]
            .iter()
            .skip(usize::from(part.is_none()))
        {
            let look = match region {
                Some(region) => json!({"region": region, "space": args["space"]}),
                None => json!({"space": "image"}),
            };
            let seen = link.call("observe", session.args(look)).await?;
            let (false, Some(png)) = (seen.is_error, &seen.png) else {
                return Ok(false);
            };
            changed |= changed_in(&seen.sc, part.as_ref(), grid.unwrap_or(session.size));
            saw.get_or_insert_with(|| png.clone());
            session.saw(&seen);
        }
        let now = saw.unwrap_or_default();
        let same = before.is_none() || before == session.png;
        match same
            .then_some(false)
            .or_else(|| news(&mut pictures, &now, changed))
        {
            Some(true) => return Ok(true),
            Some(false) => {
                args["saw"] = screen_hash(&now).into();
                return Ok(false);
            }
            None => tokio::time::sleep(LOOK_AGAIN).await,
        }
    }
}

/// How long after a look at a screen that differs, with no word of a change, a wait that begins
/// looks again: what has stopped by then is told ([`crate::settle::STILL_BLINKS`]).
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(1100);
const _: () = assert!(LOOK_AGAIN.as_millis() > crate::settle::STILL_BLINKS.as_millis());

/// The most pictures it compares, all different, before it takes what moves for news.
const MOST_LOOKS: usize = 5;

/// Whether what a wait that begins sees `now` is news, after the `pictures` before it, or `None`
/// to look again. No word of a change (`told`) isn't enough: letters or lines that come as slowly
/// as a caret blinks, or are looked at only so often, look like one while they come. But a caret
/// goes back to a picture it had, and they don't. What never does is news: waking for it costs a
/// turn, and sleeping past what the wait is for costs its whole time.
fn news(pictures: &mut Vec<String>, now: &str, told: bool) -> Option<bool> {
    if told {
        return Some(true);
    }
    if pictures.iter().any(|p| p == now) {
        return Some(false);
    }
    pictures.push(now.to_owned());
    (pictures.len() >= MOST_LOOKS).then_some(true)
}

/// Whether an observation's events say that `part` of the screen (all of it without one), in a
/// space of `size`, changed without the agent since the observation before.
fn changed_in(seen: &Map<String, Value>, part: Option<&Value>, size: (u32, u32)) -> bool {
    let n = |v: &Value, k: &str| v[k].as_f64().unwrap_or(0.0);
    let null = Value::Null;
    let screen = seen.get("screen").unwrap_or(&null);
    let events = seen.get("events").and_then(Value::as_array);
    events.into_iter().flatten().any(|e| {
        let (Some(part), rect) = (part, &e["rect"]) else {
            return true;
        };
        if rect.is_null() {
            return true;
        }
        // Both as shares of the whole.
        let meets = |at: &str, long: &str, size: u32| {
            let whole = n(screen, long).max(1.0);
            let (a, b) = (n(part, at) / f64::from(size), n(rect, at) / whole);
            a < b + n(rect, long) / whole && b < a + n(part, long) / f64::from(size)
        };
        meets("x", "width", size.0) && meets("y", "height", size.1)
    })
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
        "came" if desktop && answer.get("pressed") == Some(&json!(true)) => format!(
            "{} changed once Salsa had loaded the page again, {after}. This is the screen now. If what you wait for isn't there, only the reload changed it: wait again.",
            if answer.get("region") == Some(&json!(true)) {
                "The region you gave"
            } else {
                "The screen"
            }
        ),
        "came" if desktop && answer.get("region") == Some(&json!(true)) => {
            format!("The region you gave changed, {after}. This is the screen now.")
        }
        "came" if desktop && answer.get("at_once") == Some(&json!(true)) => {
            "The screen had already changed when the wait \
             began: it isn't the one you saw last. This is the screen now. If what you wait for \
             isn't there, wait again."
                .to_owned()
        }
        "came" if desktop => format!(
            "The screen changed, {after}. This is the screen now. If it was something else that \
             changed (a clock, a notice), wait again with region around what you wait for."
        ),
        "came" => format!("It came: the command exited 0, {after}."),
        "over" if desktop && answer.get("pressed") != Some(&json!(true)) => format!(
            "The wait ran out with no change on the screen, {after}. A page shows what it did when it loaded: reload it to see how things are now, and wait again with press F5 if it must be waited for."
        ),
        "over" => format!("The wait ran out with no change, {after}."),
        "refused" if desktop => format!(
            "Salsa can't check for you: the person's policy holds or denies the keys in press, so no check presses them unattended ({after}). Wait without press, or go on."
        ),
        "refused" => format!(
            "Salsa can't check for you: the person's policy holds or denies your command, so no check runs it unattended ({after}). Wait with another command, or go on."
        ),
        "unchanged" => {
            let mut said = format!(
                "Nothing changed {}, {after}. What you wait for may still come: that it hasn't \
                 yet is no reason to end the task. This is the whole screen now, so that you can \
                 see whether you wait in the right place. If what you wait for is on it, go on. \
                 If this isn't where it will show (you are signed out, it is another page, or \
                 the region is beside it), go there first. Then call wait_for again",
                if answer.get("region") == Some(&json!(true)) {
                    "in the region you gave"
                } else {
                    "on the screen"
                }
            );
            if answer.get("pressed") != Some(&json!(true)) {
                said.push_str(", with press F5 if it is a web page that doesn't change by itself");
            }
            said.push_str(&format!(". Your wait had {} left.", span(n("left_s"))));
            said
        }
        "blind" => format!(
            "Salsa couldn't look: its last {} checks failed, for {} now, so it doesn't know \
             whether what you wait for has come ({after}). Look for yourself. If the {} doesn't \
             answer you either, call wait_for again, or ask the person.",
            n("failed_checks"),
            span(n("failing_s")),
            if desktop { "computer" } else { "host" }
        ),
        "woken" => format!("The person woke you, {after}: look now."),
        "message" => format!("The person wrote to you, {after}: their words follow."),
        other => format!("The wait ended ({other}), {after}."),
    };
    if desktop && !s("check").is_empty() && s("why") != "refused" {
        text.push_str(&format!(" Salsa's last check failed: {}.", s("check")));
    }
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
    space: &str,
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
        let size = if space == super::gemini::SPACE {
            super::gemini::GRID
        } else {
            sessions[n].size
        };
        let screen = sessions[n].desktop.then_some((size, space));
        let mut args = wait_args(input, screen, start.max_wait_s)?;
        if several {
            args["target"] = sessions[n].target.clone().into();
        }
        Ok((n, args))
    });
    let mut slept = true;
    let (text, error, waited) = match parsed {
        Ok((n, mut args)) => {
            let grid = (space == super::gemini::SPACE).then_some(super::gemini::GRID);
            let ended = if already_changed(link, &mut sessions[n], &mut args, grid).await? {
                slept = false;
                Map::from_iter([
                    ("why".into(), "came".into()),
                    ("at_once".into(), true.into()),
                ])
            } else {
                let mut ended = link.wait(&args).await?;
                if at_once(&args, &ended) {
                    ended.insert("at_once".into(), true.into());
                }
                ended
            };
            let (text, error) = wait_words(&ended, sessions[n].desktop);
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
    for session in sessions.iter_mut().filter(|_| slept) {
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
    another, and shows that one's screen). On an SSH host, use the shell, terminal, read_file and \
    write_file tools, naming the target in each call. The person watches what you do, may confirm an action \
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
    sign_in_rule!(),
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
                    Some("shell" | "read_file" | "write_file" | TERMINAL_TOOL)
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
    if !desktops.is_empty() {
        let mut region = region_property();
        region["description"] = json!(format!(
            "On a desktop, and only there: {}",
            region["description"].as_str().unwrap_or_default()
        ));
        wait["input_schema"]["properties"]["region"] = region;
    }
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

const WAIT_SEVERAL: &str = "Wait for something that takes a while to come on one of your targets: a file, a process's end, a window, a page, an approval, a reply. Name the target Salsa checks. On an SSH host, Salsa runs command for you every check_every seconds (/bin/sh -c, in the account's home, for at most a minute each time) until it exits 0; on a desktop it looks at the screen every check_every seconds until it differs from its first look (make the screen show what you wait for first: a page that reloads itself, a window in front; and give its place in region, so that a clock or a notice elsewhere doesn't end the wait), and takes no command. Every session of the task closes while you wait, without you; Salsa gives them all back once the change comes, when the wait runs out (until), or when the person wakes you or writes to you, with the command's output, or the screen of the desktop in use (the waited one, if it is a desktop). Then go on, or call wait_for again. Call it alone, as your turn's only call. A wait may last hours or days, and survives Salsa's restart.";

const ASK_SEVERAL: &str = "Ask the person you work for to do a step only they can, on one of your targets: sign in, type a password, enter a second factor, solve a CAPTCHA, approve or decide something. Salsa shows them your reason and pauses you on that target; they take over, do it, and hand it back (on an SSH host, in your terminal when a program runs in it, else in one Salsa opens for them: a login shell your shell commands don't run in, so say in reason what to run or type). A prompt may close before they come (Windows closes a User Account Control prompt nobody answers after two minutes): say in reason how to bring it back. The result then says what came of it: what they did, or that no one came before the wait ran out. Ask only when you can't go on without them, and make it your turn's last call: Salsa runs your calls before it, then asks, and runs none after it. Wait for the result: don't ask again while it waits.";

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
    messages: &[Value],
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
                    let (text, error) =
                        terminal_call(link, session, name, &input, id, messages).await?;
                    out.push(result(id, false, vec![text_block(&text)], error));
                }
            }
            "shell" | "read_file" | "write_file" | TERMINAL_TOOL => match found
                .filter(|n| !sessions[*n].desktop)
            {
                Some(n) => {
                    let (text, error) =
                        terminal_call(link, &mut sessions[n], name, &input, id, messages).await?;
                    out.push(result(id, false, vec![text_block(&text)], error));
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

const ASK_DESKTOP: &str = "Ask the person you work for to do a step only they can: sign in, enter a second factor, solve a CAPTCHA, approve or decide something. Salsa shows them your reason and pauses you; they take over, do it, and hand the computer back. A prompt may close before they come (Windows closes a User Account Control prompt nobody answers after two minutes): say in reason how to bring it back. The result then says what came of it: what they did, or that no one came before the wait ran out and the computer is yours again. Ask only when you can't go on without them, and make it your turn's last call: Salsa runs your calls before it, then asks, and runs none after it (the person may change the screen). Wait for the result: don't ask again while it waits.";
const ASK_TERMINAL: &str = "Ask the person you work for to do a step only they can: type a password (sudo's, say), enter a second factor, approve or decide something. When a program runs in your terminal, they get that terminal, with the program in it: start what asks for the password there first, then ask. Otherwise Salsa opens a terminal on the host for them, a login shell of the account's (your shell commands don't run in it). Salsa shows them your reason and pauses you; they take over, do it there, and hand the session back. Say in reason what to run or type. The result then says what came of it, with the terminal's screen (less what it showed during a login or 2fa request, which may hold what they typed): what they did, or that no one came before the wait ran out and the session is yours again. Ask only when you can't go on without them, and make it your turn's last call: Salsa runs none of your calls after it. Wait for the result: don't ask again while it waits.";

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
        // A page shows the sign-in it asked for until it is loaded again: told only to look, models
        // took the old screen for the answer and stopped.
        (Some(_), "declined") => format!(
            "The person handed the {what} back without taking it over. They may have done what \
             you asked another way (on their phone, say), or decided not to{}",
            if what == "computer" {
                ", and this screen can't tell you which: it may be from before, and a sign-in page \
                 keeps asking when it is reloaded. Your next step is to open the page you were \
                 working on again, by its address or its link, and see. Ask or stop only if that \
                 still wants them."
            } else {
                ": read what they wrote, if they did, and look for yourself before you go on."
            }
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
    let mut args = match ask_args(input) {
        Ok(args) => args,
        Err(why) => return Ok((why, true)),
    };
    let job = match person_terminal(link, session, id).await? {
        Ok(job) => job,
        Err(said) => return Ok(said),
    };
    // Whatever the model calls it, a program that waits for a password makes it a sign-in: what the
    // terminal shows while the person types is kept from the model.
    if waits_for_secret(link, session, &job).await? && args["kind"] != "2fa" {
        args["kind"] = "login".into();
    }
    let (asked, back) = match ask_and_wait(link, session, args).await? {
        Ok(asked) => asked,
        Err(why) => return Ok((why, true)),
    };
    let mut text = ask_words(&back.sc, asked.as_deref(), "session");
    let theirs = session.program.as_deref() != Some(&job);
    if theirs {
        text.push_str(&format!(
            " They had a terminal of their own on the host (job {job}): a login shell your shell \
             commands don't run in, which your next ask_person uses again while it runs."
        ));
    } else {
        text.push_str(" They had your terminal, with the program you run in it.");
    }
    match job_screen(link, session, &job).await? {
        Some((true, screen)) => text.push_str(&format!(" Its screen now:{screen}")),
        Some((false, screen)) => {
            let what = if theirs {
                session.tty = None;
                "shell"
            } else {
                session.program = None;
                "program"
            };
            text.push_str(&format!(" Its {what} has ended. Its last screen:{screen}"));
        }
        None => text.push_str(" Salsa couldn't read its screen."),
    }
    Ok((text, false))
}

/// The tty job the person drives for a terminal's `ask_person`: the model's own while a program
/// runs in it (it is what asks for them), else the one opened before, while its shell runs, or a
/// new one ([`PERSON_SHELL`]); or what the model hears when it couldn't be.
async fn person_terminal(
    link: &mut Link,
    session: &mut Session,
    id: &str,
) -> Result<Result<String, (String, bool)>, Broken> {
    if let Some(job) = session.program.clone() {
        if let Some((true, _)) = job_screen(link, session, &job).await? {
            return Ok(Ok(job));
        }
        session.program = None;
    }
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
    let out = match acted_text(acting(link, session, "shell_run", &[id], args).await?) {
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

/// A tty job's screen as text, on lines of its own after what it leaves out
/// ([`withheld_words`]), and whether it still runs; `None` when Salsa couldn't read it.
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
    let (kept, screen) = (withheld_words(&seen.sc), screen_text(&seen.sc));
    Ok(Some((running, format!("{kept}\n{screen}"))))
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
pub(super) struct Session {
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
    /// The tty job of the program the model runs on a terminal ([`TERMINAL_TOOL`]). It outlives
    /// the session a wait closes, and the run's next session reaches it.
    pub(super) program: Option<String>,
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
            program: None,
            open,
            said: None,
            marked: false,
            drawn_now: false,
        }
    }

    /// Opens again the session that ended under the run
    /// (its node restarted, its computer's link was lost), as a resumed run opens its own: `Ok`
    /// once it is open (a desktop's screen now in [`Self::png`]), else what the model hears, its
    /// handle then the old one, which the next call finds ended again. The edge has waited
    /// for a computer that can't be reached before it answers ([`crate::runs`]).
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

    pub(super) fn args(&self, more: Value) -> Value {
        let mut args = json!({"handle": self.handle, "run_id": self.lane});
        if let (Some(map), Value::Object(more)) = (args.as_object_mut(), more) {
            map.extend(more);
        }
        args
    }

    /// What the model hears of a desktop that doesn't answer (`silent_ms`): that its picture may be
    /// old.
    fn hears_silence(&mut self, out: &ToolOut) {
        let sc = &out.sc;
        let observation = sc.get("observation").and_then(Value::as_object);
        let silent = observation.unwrap_or(sc).get("silent_ms");
        if let Some(ms) = silent.and_then(Value::as_u64) {
            self.said.get_or_insert_with(|| {
                format!(
                    "The desktop hasn't answered Salsa for {}: this picture may be old, and what \
                     you do may not reach it.",
                    span(ms / 1000)
                )
            });
        }
    }

    /// Takes a result's step, and its observation's image, size and pointer when it has a
    /// whole-screen one. An `observe` result's observation is its `structuredContent` itself.
    fn saw(&mut self, out: &ToolOut) {
        self.hears_silence(out);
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
pub(super) enum Acted {
    /// It ran, or failed with the result's error.
    Done(ToolOut),
    /// A person had the session; this is the hand-back's result, with the screen then.
    LeaseReturned(ToolOut),
    /// A person declined it.
    Declined,
    /// Nobody answered in time: it didn't run, and nobody said that it may not.
    Lapsed,
}

/// Calls an acting tool, for the model's calls `ids`: a held call waits for the person and is sent
/// again once; a paused session waits for the hand-back. An act whose step is from before the lease
/// changed (a person took the desktop over and handed it back since the runner last saw it) is the
/// hand-back's too: the lease's wait gives its summary, the screen now and the new step.
///
/// While it is held, the kept conversation says that `ids` haven't run ([`Link::hold`]); none are
/// given for a call whose turn did part of its work before. When the edge dies during the wait, its
/// approvals go with it, whatever the person had said: the call is made again, and held again.
pub(super) async fn acting(
    link: &mut Link,
    session: &Session,
    tool: &str,
    ids: &[&str],
    args: Value,
) -> Result<Acted, Broken> {
    let stepped = args.get("step").is_some();
    let mut out = link.call(tool, args.clone()).await?;
    while out.code() == "approval_required" {
        let Some(id) = out
            .sc
            .get("approval")
            .and_then(|a| a.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return Ok(Acted::Done(out));
        };
        link.hold(ids).await?;
        let waited = loop {
            let waited = link
                .call(
                    "wait_event",
                    session.args(json!({"approval_id": id, "timeout_ms": WAIT_MS})),
                )
                .await?;
            if waited.is_error
                || waited.sc.get("event").and_then(Value::as_str) == Some("approval_decided")
            {
                break waited;
            }
        };
        link.hold(&[]).await?;
        // Sent again, a confirmed call that is held anew had its approval die with the edge.
        let edge_died = waited.code() == "interrupted";
        let status = waited.sc.get("approval").and_then(|a| a.get("status"));
        let confirmed = status == Some(&json!("confirmed"));
        if waited.is_error && !edge_died {
            return Ok(Acted::Done(waited));
        }
        // Nobody answered in time, and the edge says what came of it since.
        let asked_again = match waited.sc.get("lapsed").and_then(Value::as_str) {
            Some("ask_again") => true,
            Some("decline") => return Ok(Acted::Declined),
            _ if status == Some(&json!("expired")) => return Ok(Acted::Lapsed),
            _ => false,
        };
        out = link.call(tool, args.clone()).await?;
        if out.code() == "policy_denied" {
            return Ok(Acted::Declined);
        }
        if !edge_died && !confirmed && !asked_again {
            break;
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

/// A scroll of `dx` and `dy` wheel clicks at `at`, as actions of at most [`MAX_ACTION_CLICKS`]
/// each way. A longer one was once cut to one action's and answered OK: a real model that scrolled
/// up by 200 to a list's top read on from its middle, and began again.
pub(super) fn scrolls(at: Option<(i64, i64)>, mut dx: i64, mut dy: i64) -> Vec<Value> {
    let mut out = Vec::new();
    while dx != 0 || dy != 0 {
        let step = |d: i64| d.clamp(-MAX_ACTION_CLICKS, MAX_ACTION_CLICKS);
        let mut scroll = json!({"type": "scroll", "dx": step(dx), "dy": step(dy)});
        if let Some((x, y)) = at {
            scroll["x"] = x.into();
            scroll["y"] = y.into();
        }
        out.push(scroll);
        (dx, dy) = (dx - step(dx), dy - step(dy));
    }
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
            let n = (amount as i64).clamp(1, MAX_CLICKS);
            if amount as i64 > n {
                call.note = Some(SCROLL_CUT_NOTE);
            }
            let at = match i.get("coordinate") {
                None | Some(Value::Null) => None,
                at => Some(point(at, "coordinate")?),
            };
            call.actions = held(&modifiers(i.get("text"))?, scrolls(at, sx * n, sy * n));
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
pub(super) fn call_id(raw: &str) -> String {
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

/// Makes the waits of a turn's `calls` ones an act takes: `wait` calls past
/// [`MAX_PART_WAIT_MS`] in all are cut, and say so ([`WAIT_CUT_NOTE`]), rather than refuse every
/// action of the turn; and a long wait, a held key's too, becomes several.
fn fit_waits(calls: &mut [Call]) {
    let ms_of = |a: &Value| {
        (a["type"] == "wait")
            .then(|| a["ms"].as_u64())
            .flatten()
            .unwrap_or(0)
    };
    // A call that only waits; a key held for a time isn't one, and keeps its time.
    let only = |c: &Call| !c.actions.is_empty() && c.actions.iter().all(|a| a["type"] == "wait");
    let kept: u64 = calls
        .iter()
        .filter(|c| !only(c))
        .flat_map(|c| &c.actions)
        .map(ms_of)
        .sum();
    let mut room = MAX_PART_WAIT_MS.saturating_sub(kept);
    for call in calls {
        let waits = only(call);
        let mut fitted = Vec::with_capacity(call.actions.len());
        for action in std::mem::take(&mut call.actions) {
            let asked = ms_of(&action);
            let mut ms = if waits { asked.min(room) } else { asked };
            if waits {
                room -= ms;
                if ms < asked {
                    call.note = Some(WAIT_CUT_NOTE);
                }
            }
            if asked <= MAX_WAIT_ACTION_MS && ms == asked {
                fitted.push(action);
                continue;
            }
            while ms > 0 {
                let piece = ms.min(MAX_WAIT_ACTION_MS);
                fitted.push(json!({"type": "wait", "ms": piece}));
                ms -= piece;
            }
        }
        call.actions = fitted;
    }
}

/// Makes the waits that end a part of only scrolls its act's settle, their actions gone: models
/// send one after nearly every input. They are then the most the act waits, not the least: it
/// ends once the screen has moved and then held still for half the time asked for. A screen that
/// hasn't moved, or doesn't come to rest, is waited for as before. Returns the milliseconds asked
/// for and the act's `settle`.
///
/// After any other input a wait stays the action it is: a button often greys at once, and what it
/// brings comes after a rest (`settle_tests`: `a_page_that_comes_after_a_rest_is_waited_for`).
fn end_when_still(calls: &mut [Call]) -> Option<(u64, Value)> {
    let of = |a: &Value, kinds: &[&str]| kinds.iter().any(|k| a["type"] == *k);
    let scrolls = |c: &Call| c.actions.iter().any(|a| of(a, &["scroll"]));
    let last = calls.iter().rposition(scrolls)?;
    let only = calls
        .iter()
        .flat_map(|c| &c.actions)
        .all(|a| of(a, &["scroll", "key_down", "key_up", "wait"]));
    let (scrolled, waits) = calls.split_at_mut(last + 1);
    let mut held = 0;
    for a in scrolled.iter().flat_map(|c| &c.actions) {
        held += i32::from(of(a, &["key_down"])) - i32::from(of(a, &["key_up"]));
    }
    let ms: u64 = waits
        .iter()
        .flat_map(|c| &c.actions)
        .filter_map(|a| a["ms"].as_u64())
        .sum();
    if !only || held > 0 || ms == 0 {
        return None;
    }
    for call in waits {
        call.actions.clear();
    }
    let still = (ms / 2).clamp(STILL_MS.0, STILL_MS.1);
    Some((
        ms,
        json!({"until": "change_then_quiet", "min_ms": 0, "quiet_ms": still,
            "timeout_ms": ms + AFTER_WAIT_MS}),
    ))
}

/// What a click and then a wait of `ms` become: the wait left in the act, and its `settle`.
#[cfg(test)]
pub(crate) fn a_press_and_a_wait(ms: u64) -> (u64, Option<Value>) {
    let use_ = |name: &str, input: Value| json!({"type": "tool_use", "id": name, "name": name, "toolset_name": "computer", "input": input});
    let (mut calls, _) = computer_calls(&json!([
        use_("left_click", json!({"coordinate": [5, 6]})),
        use_("wait", json!({"duration": ms as f64 / 1000.0})),
    ]));
    for call in &mut calls {
        translate(call, (1280, 800)).unwrap();
    }
    fit_waits(&mut calls);
    let settle = end_when_still(&mut calls).map(|(_, settle)| settle);
    let left = calls[1].actions.iter().filter_map(|a| a["ms"].as_u64());
    (left.sum(), settle)
}

/// What the last of the waits of `asked` ms that [`end_when_still`] took says when the act that
/// `ran` ended well before.
fn ended_early(ran: &ToolOut, asked: u64) -> Option<String> {
    let settle = &ran.sc.get("observation")?["settle"];
    let waited = settle["waited_ms"].as_u64()?;
    let s = |ms: u64| ms as f64 / 1000.0;
    (settle["settled"] == true && waited + 200 <= asked).then(|| {
        format!(
            "OK: the screen was still, so this ended after {:.1} s of {}",
            s(waited),
            s(asked)
        )
    })
}

/// The results of a desktop turn's computer calls, in order, then an error for each of `others`.
/// The calls run in parts ([`parts_of`]), so that a screenshot or a zoom in the middle of a turn
/// shows the screen there, not the turn's last. A part that didn't run ends the turn.
async fn computer_turn(
    link: &mut Link,
    session: &mut Session,
    mut calls: Vec<Call>,
    others: &[(String, String)],
) -> Result<Vec<Value>, Broken> {
    let mut failed: Option<(usize, String)> = None;
    for (n, call) in calls.iter_mut().enumerate() {
        if let Err(why) = translate(call, session.size) {
            failed = Some((n, why));
            break;
        }
    }
    let translated = failed.as_ref().map_or(calls.len(), |(n, _)| *n);
    let mut out = Vec::new();
    for part in parts_of(&calls[..translated]) {
        let last = part.end == calls.len();
        let results = computer_part(link, session, &mut calls[part], last).await?;
        let stopped = results
            .iter()
            .any(|r| r.get("is_error") == Some(&json!(true)));
        out.extend(results);
        if stopped {
            failed = None;
            break;
        }
    }
    if let Some((n, why)) = &failed {
        out.push(result(
            &calls[*n].id,
            calls[*n].toolset,
            vec![text_block(why)],
            true,
        ));
    }
    for c in &calls[out.len()..] {
        out.push(result(&c.id, c.toolset, vec![text_block(HALT)], true));
    }
    // A turn cut by a call that can't be translated shows the screen the calls before it left.
    if let (Some(_), Some(png)) = (&failed, session.png.as_ref().filter(|_| translated > 0))
        && let Some(items) = out.last_mut().and_then(|r| r["content"].as_array_mut())
    {
        items.push(image_block(png));
    }
    Ok(with_others(out, others))
}

/// The parts a turn's `calls` run in, each one act and then its looks (a screenshot, a zoom, the
/// pointer's place): an action after a look begins the next. Not while a mouse button is down
/// that a later call lets go, since an act's end releases it; and an OpenAI call's actions are one
/// part, since its output holds one screenshot, the last.
pub(crate) fn parts_of(calls: &[Call]) -> Vec<std::ops::Range<usize>> {
    let down = |c: &Call| is_down(&c.member);
    let up = |c: &Call| is_up(&c.member);
    let mut parts = Vec::new();
    let (mut start, mut held) = (0, false);
    for n in 0..calls.len() {
        let looked = n > start && calls[n - 1].after != After::Ok;
        let one = calls[n].member.starts_with(super::openai::MEMBER);
        let dragging = held && calls[n..].iter().any(up);
        if looked && !calls[n].actions.is_empty() && !one && !dragging {
            parts.push(start..n);
            start = n;
        }
        held = down(&calls[n]) || held && !up(&calls[n]);
    }
    if start < calls.len() {
        parts.push(start..calls.len());
    }
    parts
}

fn is_down(member: &str) -> bool {
    member == "left_mouse_down" || member == "gemini:mouse_down"
}

fn is_up(member: &str) -> bool {
    member == "left_mouse_up" || member == "gemini:mouse_up"
}

/// The results of one part of a turn's computer calls ([`parts_of`]), in order: one act, then its
/// looks. With `last` (the turn's last part) the act's screen is on the last result too, unless
/// that is a screenshot.
async fn computer_part(
    link: &mut Link,
    session: &mut Session,
    calls: &mut [Call],
    last: bool,
) -> Result<Vec<Value>, Broken> {
    let mut out = Vec::new();
    fit_waits(calls);
    let waits = end_when_still(calls);
    let last_wait = calls.iter().rposition(|c| c.member.ends_with("wait"));
    // A button held at the act's end is released: say so, as Salsa's act does it.
    for n in 0..calls.len() {
        if is_down(&calls[n].member) && !calls[n + 1..].iter().any(|c| is_up(&c.member)) {
            calls[n].note = Some(if calls[n].member.starts_with(super::gemini::MEMBER) {
                GEMINI_MOUSE_DOWN_NOTE
            } else {
                MOUSE_DOWN_NOTE
            });
        }
    }
    let calls = &*calls;
    let mut actions: Vec<Value> = calls.iter().flat_map(|c| c.actions.clone()).collect();
    // None of the part's calls ran: `why` answers the first, [`HALT`] the others.
    let refused = |why: &str| -> Vec<Value> {
        calls
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let text = if i == 0 { why } else { HALT };
                result(&c.id, c.toolset, vec![text_block(text)], true)
            })
            .collect()
    };
    if actions.len() > MAX_ACTIONS {
        return Ok(refused(&format!(
            "Salsa runs at most {MAX_ACTIONS} actions in one go: send fewer, or look between them"
        )));
    }
    let checks = super::openai::model_safety(calls);
    // A flagged call with no action (a screenshot alone) is held for the person too.
    if actions.is_empty() && checks.is_some() {
        actions.push(json!({"type": "wait", "ms": 0}));
    }
    let mut screen: Option<String> = None;
    let mut halted: Option<(usize, String, String)> = None;
    let mut keysyms = false;
    let mut early: Option<String> = None;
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
        if let Some((_, settle)) = &waits {
            args["settle"] = settle.clone();
        }
        if let Some(checks) = checks {
            args["model_safety"] = checks;
        }
        let ids: Vec<&str> = calls.iter().map(|c| c.id.as_str()).collect();
        let stopped = |text: &str, session: &Session| -> Vec<Value> {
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
        match acting(link, session, "act", &ids, session.args(args)).await? {
            Acted::Declined => {
                return Ok(refused("Not run: the person declined this turn's actions."));
            }
            Acted::Lapsed => return Ok(refused(&format!("Not run: {LAPSED}"))),
            Acted::LeaseReturned(waited) => {
                session.saw(&waited);
                return Ok(stopped(NOT_RUN_LEASE, session));
            }
            Acted::Done(ran) if ran.code() == "session_expired" => {
                return Ok(match session.reopen(link).await? {
                    Ok(()) => stopped(&session.reopened(true), session),
                    Err(why) => refused(&why),
                });
            }
            Acted::Done(ran) if ran.code() == "stale_observation" => {
                session.saw(&ran);
                if ran.png.is_none() {
                    observe(link, session, None).await?;
                }
                let cut = ran.sc.get("cut") == Some(&json!(true));
                let text = if cut { MAY_HAVE_RUN } else { NOT_RUN_STALE };
                return Ok(stopped(text, session));
            }
            Acted::Done(ran) if ran.sc.get("cut") == Some(&json!(true)) => {
                let why = format!("Not known: {}: {}", ran.code(), ran.message());
                return Ok(refused(&why));
            }
            Acted::Done(ran) if ran.is_error => {
                return Ok(refused(&format!(
                    "Salsa refused this turn's actions: {}: {}",
                    ran.code(),
                    ran.message()
                )));
            }
            Acted::Done(ran) => {
                session.saw(&ran);
                screen = ran.png.clone();
                keysyms =
                    may_lose_letters(ran.sc.get("method_used").and_then(Value::as_str), calls);
                halted = halted_at(&ran, calls);
                early = waits.as_ref().and_then(|(ms, _)| ended_early(&ran, *ms));
            }
        }
    }
    let done = halted.as_ref().map_or(calls.len(), |(n, _, _)| *n);
    for (n, call) in calls[..done].iter().enumerate() {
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
            After::Ok => {
                let lost = keysyms.then(|| no_key_note(call)).flatten();
                let early = early.as_deref().filter(|_| Some(n) == last_wait);
                vec![text_block(
                    lost.as_deref().or(call.note).or(early).unwrap_or("OK"),
                )]
            }
        };
        out.push(result(&call.id, call.toolset, content, false));
    }
    if let Some((n, first, rest)) = &halted {
        for (i, c) in calls[*n..].iter().enumerate() {
            let text = if i == 0 { first } else { rest };
            out.push(result(&c.id, c.toolset, vec![text_block(text)], true));
        }
    }
    let ends_in_screenshot =
        halted.is_none() && calls.last().is_some_and(|c| c.after == After::Screenshot);
    if let (Some(png), true) = (&screen, halted.is_some() || last && !ends_in_screenshot)
        && let Some(items) = out.last_mut().and_then(|r| r["content"].as_array_mut())
    {
        items.push(image_block(png));
    }
    Ok(out)
}

/// What a call hears that typed characters the desktop's keyboard may have no key for: some VNC
/// servers make too few new keys and drop the rest (x11vnc on Xvfb the fifteenth character), and
/// Salsa hears nothing of it.
fn no_key_note(call: &Call) -> Option<String> {
    let mut odd = String::new();
    let texts = call.actions.iter().filter(|a| a["type"] == "type");
    for c in texts
        .filter_map(|a| a["text"].as_str())
        .flat_map(str::chars)
    {
        if !c.is_control() && layout::us_key(c).is_none() && !odd.contains(c) {
            odd.push(c);
        }
    }
    let shown: String = odd.chars().take(NO_KEY_SHOWN).collect();
    (!odd.is_empty()).then(|| {
        format!(
            "OK, but this desktop may have no key for some of it ({shown}) and drop them silently: \
             zoom in and check the text is right"
        )
    })
}

/// Whether the host may have dropped letters of `calls` that no US key types, by the act's
/// `method_used`: any VNC server (`keysym`), and an RDP host that isn't Windows, which gets them as
/// Unicode events and may ignore them without a word (FreeRDP's shadow server does). To Windows,
/// which takes them, every letter goes so: the US ones beside them, too, are `unicode` there.
fn may_lose_letters(method: Option<&str>, calls: &[Call]) -> bool {
    let us = |c: char| !c.is_control() && layout::us_key(c).is_some();
    match method {
        Some("keysym" | "mixed") => true,
        Some("unicode") => !calls
            .iter()
            .flat_map(|c| &c.actions)
            .filter(|a| a["type"] == "type")
            .filter_map(|a| a["text"].as_str())
            .any(|t| t.contains(us)),
        _ => false,
    }
}

/// The most characters [`no_key_note`] names.
const NO_KEY_SHOWN: usize = 20;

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
    } else {
        session.hears_silence(&seen);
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
    messages: &[Value],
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
                "shell" | "read_file" | "write_file" | TERMINAL_TOOL => {
                    TERMINAL_AFTER_ASK.to_owned()
                }
                _ => format!("Salsa has no tool named {name}"),
            };
            out.push(result(id, false, vec![text_block(&text)], true));
            continue;
        }
        let input = block.get("input").cloned().unwrap_or(json!({}));
        if name == ASK_TOOL {
            asked = true;
        }
        let (text, error) = terminal_call(link, session, name, &input, id, messages).await?;
        out.push(result(id, false, vec![text_block(&text)], error));
    }
    Ok(out)
}

/// One terminal tool's call (`shell`, `terminal`, `read_file`, `write_file` or `ask_person`) on
/// `session`, in the conversation `messages`: what the model hears, and whether it is an error.
async fn terminal_call(
    link: &mut Link,
    session: &mut Session,
    name: &str,
    input: &Value,
    id: &str,
    messages: &[Value],
) -> Result<(String, bool), Broken> {
    let text_of = |k: &str| input.get(k).and_then(Value::as_str).map(str::to_owned);
    Ok(match (name, text_of("command"), text_of("path")) {
        (ASK_TOOL, _, _) => {
            let input = input.as_object().cloned().unwrap_or_default();
            terminal_ask(link, session, &input, id).await?
        }
        (TERMINAL_TOOL, _, _) => {
            let input = input.as_object().cloned().unwrap_or_default();
            terminal(link, session, &input, id, messages).await?
        }
        ("shell", Some(command), _) if !command.is_empty() => {
            shell(link, session, &command, id).await?
        }
        ("read_file", _, Some(path)) => {
            let read = link
                .call(
                    "fs_read",
                    session.args(json!({"path": path, "limit": READ_FILE_LIMIT})),
                )
                .await?;
            if read.is_error {
                (read.text.clone(), true)
            } else {
                (file_words(&path, &read.sc), false)
            }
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
pub(super) fn acted_text(acted: Acted) -> Result<ToolOut, (String, bool)> {
    match acted {
        Acted::Done(out) => Ok(out),
        Acted::Declined => Err(("Not run: the person declined it.".into(), true)),
        Acted::Lapsed => Err((format!("Not run: {LAPSED}"), true)),
        Acted::LeaseReturned(_) => Err((
            "Not run: a person took control of the session, and has handed it back.".into(),
            true,
        )),
    }
}

/// The most bytes of a file that `read_file` gives its model, whose tool can't read on.
const READ_FILE_LIMIT: u32 = 256 * 1024;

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
    let mut out = match acted_text(acting(link, session, "shell_run", &[id], args).await?) {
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
    if out.is_error {
        return Ok((out.text.clone(), true));
    }
    let mut words = command_words(&out.sc);
    if searches(command) {
        words = format!("{}\n{SEARCH_NOTE}", words.trim_end_matches('\n'));
    }
    Ok((words, false))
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
    match acted_text(acting(link, session, "fs_write", &[id], args).await?) {
        Ok(out) if out.is_error => Ok((out.text.clone(), true)),
        Ok(_) => Ok((
            format!("Written: {path} holds your {} bytes.", content.len()),
            false,
        )),
        Err(said) => Ok(said),
    }
}

#[cfg(test)]
#[path = "error_screens_tests.rs"]
pub(super) mod error_screens_tests;
#[cfg(test)]
#[path = "looks_tests.rs"]
mod looks_tests;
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
        // No words and no call: the model gave up (Model), and the run doesn't say it is done.
        for content in [
            json!([]),
            json!([{"type": "text", "text": " \n"}]),
            json!([{"type": "thinking", "thinking": "", "signature": "s"}]),
        ] {
            assert_eq!(
                next(&answer("end_turn", content)),
                Next::End(Outcome::Model, NO_ANSWER.into())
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
        assert_eq!(terminal_tools(3600)[7]["name"], DONE_TOOL);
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
        // More clicks than an action takes go in several, up to a most that is said.
        let up = |n: i64| {
            let c = one(
                "scroll",
                json!({"scroll_direction": "up", "scroll_amount": n, "coordinate": [5, 6]}),
            );
            let c = c.unwrap();
            let dy: Vec<i64> = c
                .actions
                .iter()
                .map(|a| a["dy"].as_i64().unwrap())
                .collect();
            assert!(
                c.actions
                    .iter()
                    .all(|a| a["x"] == 5 && a["y"] == 6 && a["dx"] == 0)
            );
            (dy, c.note)
        };
        assert_eq!(up(20), (vec![-20], None));
        assert_eq!(up(50), (vec![-20, -20, -10], None));
        assert_eq!(up(100), (vec![-20; 5], None));
        assert_eq!(up(200), (vec![-20; 5], Some(SCROLL_CUT_NOTE)));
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
                "terminal",
                ASK_TOOL,
                WAIT_TOOL,
                MESSAGE_TOOL,
                DONE_TOOL
            ]
        );
        assert!(TERMINAL_SYSTEM.contains(ASK_TOOL) && TERMINAL_SYSTEM.contains("take over"));
        // Every prompt says when to message a person.
        for system in [DESKTOP_SYSTEM, TERMINAL_SYSTEM, SEVERAL_SYSTEM] {
            assert!(system.contains(SIGN_IN_RULE), "{system}");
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
        assert_eq!(terminal_tools(3600)[4], ask_tool(false));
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
            "The person handed the computer back without taking it over. They may have done what \
             you asked another way (on their phone, say), or decided not to, and this screen can't \
             tell you which: it may be from before, and a sign-in page keeps asking when it is \
             reloaded. Your next step is to open the page you were working on again, by its \
             address or its link, and see. Ask or stop only if that still wants them. This is the screen \
             now."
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

    /// A turn's waits are cut to what an act takes, and say so: real models asked for 90 s, then
    /// for eight times 10 s, and each time Salsa refused the whole turn.
    #[test]
    fn long_waits_are_cut_to_what_an_act_takes() {
        let fitted = |calls: Value| {
            let (mut calls, _) = computer_calls(&calls);
            for call in &mut calls {
                translate(call, IMAGE).unwrap();
            }
            fit_waits(&mut calls);
            calls
                .into_iter()
                .map(|c| {
                    let ms = c.actions.iter().filter_map(|a| a["ms"].as_u64()).collect();
                    (ms, c.note.is_some())
                })
                .collect::<Vec<(Vec<u64>, bool)>>()
        };
        let use_ = |name: &str, input: Value| json!({"type": "tool_use", "id": "t", "name": name, "toolset_name": "computer", "input": input});
        let wait = |s: f64| use_("wait", json!({"duration": s}));
        assert_eq!(
            fitted(json!([wait(2.5), wait(0.0)])),
            [(vec![2500], false), (vec![0], false)]
        );
        assert_eq!(fitted(json!([wait(12.0)])), [(vec![10_000, 2000], false)]);
        assert_eq!(fitted(json!([wait(90.0)])), [(vec![10_000, 10_000], true)]);
        assert_eq!(
            fitted(json!([wait(8.0), wait(8.0), wait(8.0), wait(8.0)])),
            [
                (vec![8000], false),
                (vec![8000], false),
                (vec![4000], true),
                (vec![], true)
            ]
        );
        // A key held for a time keeps it, in pieces.
        let hold = use_("hold_key", json!({"text": "shift", "duration": 15}));
        assert_eq!(
            fitted(json!([hold, wait(9.0)])),
            [(vec![10_000, 5000], false), (vec![5000], true)]
        );
    }

    /// The letters no US key types may be lost over VNC, and on an RDP host that isn't Windows;
    /// Windows gets every letter as a Unicode event, and takes them.
    #[test]
    fn letters_a_host_may_drop_are_said() {
        let typed = |text: &str| [one("type", json!({"text": text})).unwrap()];
        let warned = |method: &str, text: &str| {
            let calls = typed(text);
            may_lose_letters(Some(method), &calls) && no_key_note(&calls[0]).is_some()
        };
        assert!(warned("keysym", "Jörg"));
        // An RDP host: US keys beside the others, or none.
        assert!(warned("mixed", "Jörg") && warned("unicode", "ö"));
        assert!(!warned("scancode", "Joerg\n"));
        assert!(!warned("unicode", "Jörg"), "Windows");
        assert!(!warned("keysym", "Joerg"));
        assert!(!may_lose_letters(None, &[]));
    }

    #[test]
    fn a_wait_that_begins_tells_a_caret_from_what_comes_as_slowly() {
        // What each look sees, and whether it is told of a change: the look that decides, and how.
        let looks = |before: &[&str], seen: &[(&str, bool)]| {
            let mut pictures: Vec<String> = before.iter().map(|&p| p.to_owned()).collect();
            seen.iter()
                .enumerate()
                .find_map(|(n, (now, told))| news(&mut pictures, now, *told).map(|w| (n + 1, w)))
        };
        // Text that had stopped before the wait began.
        assert_eq!(looks(&["-"], &[("abc", true)]), Some((1, true)));
        // Text that stops just after the first look: the second still takes it for a caret.
        let late = [("ab", false), ("abc", false), ("abc", true)];
        assert_eq!(looks(&["-"], &late), Some((3, true)));
        // A caret, in either half, is known by the second look at the latest.
        assert_eq!(
            looks(&["-"], &[("|", false), ("-", false)]),
            Some((2, false))
        );
        assert_eq!(
            looks(&["-"], &[("|", false), ("|", false)]),
            Some((2, false))
        );
        // In a part of the screen the first look is the first picture.
        assert_eq!(looks(&[], &[("-", false), ("-", false)]), Some((2, false)));
        // What never comes back to a picture it had is news, though nothing says it stopped.
        let on = [("a", false), ("ab", false), ("abc", false), ("abcd", false)];
        assert_eq!(looks(&["-"], &on), Some((4, true)));
    }

    /// A wait whose first look isn't the screen the model saw last ends there, and says so.
    #[test]
    fn a_wait_says_when_the_screen_had_already_changed() {
        let words = |checks: u64, more: Value| {
            let mut answer = json!({"why": "came", "checks": checks, "waited_s": 1});
            answer
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            wait_words(answer.as_object().unwrap(), true).0
        };
        let said = words(1, json!({"at_once": true}));
        assert!(said.starts_with("The screen had already changed when"));
        assert!(words(1, json!({})).starts_with("The screen changed, after"));
        let ended = |args: Value, answer: Value| at_once(&args, answer.as_object().unwrap());
        let (saw, came) = (json!({"saw": "ab"}), json!({"why": "came", "checks": 1}));
        assert!(ended(saw.clone(), came.clone()));
        assert!(!ended(json!({}), came));
        for other in [
            json!({"why": "came", "checks": 2}),
            json!({"why": "over", "checks": 1}),
            json!({"why": "came", "checks": 1, "pressed": true}),
        ] {
            assert!(!ended(saw.clone(), other));
        }
        assert_eq!(screen_hash("").len(), 64);
        // A change is one of the wait's part, whatever the two are measured in.
        let seen = |events: Value| {
            let seen = json!({"screen": {"width": 2560, "height": 1600}, "events": events});
            seen.as_object().cloned().unwrap()
        };
        let clock = seen(
            json!([{"type": "unsolicited_change", "rect": {"x": 2432, "y": 0, "width": 128, "height": 64}}]),
        );
        let page = json!({"x": 0, "y": 140, "width": 1280, "height": 660});
        let top = json!({"x": 0, "y": 0, "width": 1280, "height": 800});
        assert!(changed_in(&clock, None, (1280, 800)));
        assert!(changed_in(&clock, Some(&top), (1280, 800)));
        assert!(!changed_in(&clock, Some(&page), (1280, 800)));
        let grid = |x: u32| json!({"x": x, "y": 0, "width": 40, "height": 40});
        assert!(changed_in(&clock, Some(&grid(960)), (1000, 1000)));
        assert!(!changed_in(&clock, Some(&grid(900)), (1000, 1000)));
        let resized = seen(json!([{"type": "display_changed", "rect": null}]));
        assert!(changed_in(&resized, Some(&page), (1280, 800)));
        assert!(!changed_in(&seen(json!([])), None, (1280, 800)));
    }

    /// A wait after a scroll is the most the act waits: it ends once the screen is still. After
    /// any other input it is waited out, and alone, or with a button held, it stays an action.
    #[test]
    fn a_wait_after_a_scroll_ends_when_the_screen_is_still() {
        let of = |calls: Value| {
            let (mut calls, _) = computer_calls(&calls);
            for call in &mut calls {
                translate(call, IMAGE).unwrap();
            }
            fit_waits(&mut calls);
            let settle = end_when_still(&mut calls).map(|(ms, settle)| {
                assert_eq!(settle["until"], "change_then_quiet");
                assert_eq!(settle["timeout_ms"], ms + 2000);
                (ms, settle["min_ms"].as_u64(), settle["quiet_ms"].as_u64())
            });
            let waits = calls
                .iter()
                .flat_map(|c| &c.actions)
                .filter(|a| a["type"] == "wait")
                .count();
            (settle, waits)
        };
        let use_ = |name: &str, input: Value| json!({"type": "tool_use", "id": "t", "name": name, "toolset_name": "computer", "input": input});
        let wait = |s: f64| use_("wait", json!({"duration": s}));
        let click = || use_("left_click", json!({"coordinate": [5, 6]}));
        let scroll = || {
            use_(
                "scroll",
                json!({"scroll_direction": "down", "scroll_amount": 50}),
            )
        };
        let look = || use_("screenshot", json!({}));
        let settle = |ms: u64, still: u64| Some((ms, Some(0), Some(still)));
        assert_eq!(
            of(json!([scroll(), wait(2.0), look()])),
            (settle(2000, 1000), 0)
        );
        assert_eq!(
            of(json!([scroll(), scroll(), wait(0.2), wait(0.2)])),
            (settle(400, 300), 0)
        );
        assert_eq!(of(json!([scroll(), wait(90.0)])), (settle(20_000, 5000), 0));
        // A press or a key may bring its page after a rest: the wait stays, wherever it was.
        let text = || use_("type", json!({"text": "a"}));
        for calls in [
            json!([click(), wait(2.0), look()]),
            json!([click(), scroll(), wait(2.0)]),
            json!([scroll(), text(), wait(2.0)]),
        ] {
            assert_eq!(of(calls), (None, 1));
        }
        // Nothing to change: no wait, or waits alone.
        assert_eq!(of(json!([scroll(), look()])), (None, 0));
        assert_eq!(of(json!([wait(3.0), look()])), (None, 1));
        // The model hears of it when it is worth saying.
        let ran = |settled: bool, waited: u64| ToolOut {
            sc: json!({"observation": {"settle": {"settled": settled, "waited_ms": waited}}})
                .as_object()
                .cloned()
                .unwrap(),
            ..ToolOut::default()
        };
        assert_eq!(
            ended_early(&ran(true, 940), 2000).as_deref(),
            Some("OK: the screen was still, so this ended after 0.9 s of 2")
        );
        assert_eq!(ended_early(&ran(true, 1900), 2000), None);
        assert_eq!(ended_early(&ran(false, 100), 2000), None);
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
                None,
                3600
            ),
            Ok(
                json!({"what": "the file", "check_every": 60, "until": 3600, "command": "test -e /tmp/x"})
            )
        );
        let screen = Some(((1229, 768), "image"));
        assert_eq!(
            wait_args(
                &input(json!({"what": "a window", "check_every": 5, "until": 120})),
                screen,
                3600
            ),
            Ok(json!({"what": "a window", "check_every": 5, "until": 120, "command": null}))
        );
        // A desktop's region, cut at the screen's edge, in the coordinates the model uses.
        assert_eq!(
            wait_args(
                &input(json!({"what": "the state", "region": [100, 150, 1300, 180]})),
                screen,
                3600
            )
            .unwrap()["region"],
            json!({"x": 100, "y": 150, "width": 1129, "height": 30})
        );
        // The keys pressed before each look, in Salsa's names.
        let reload = input(json!({"what": "the state", "press": "Control_L+r"}));
        assert_eq!(wait_args(&reload, screen, 3600).unwrap()["press"], "ctrl+r");
        // One that presses nothing may look at a page that never changes: it ends sooner.
        let until = |v: Value| wait_args(&input(v), screen, 604_800).unwrap()["until"].clone();
        assert_eq!(until(json!({"what": "x"})), 3600);
        assert_eq!(until(json!({"what": "x", "until": 7200})), 7200);
        assert_eq!(until(json!({"what": "x", "press": "F5"})), 604_800);
        let grid = Some((super::super::gemini::GRID, super::super::gemini::SPACE));
        let whole = input(json!({"what": "the state", "region": [0, 0, 1000, 1000]}));
        let args = wait_args(&whole, grid, 3600).unwrap();
        assert_eq!(args["space"], "norm1000");
        assert_eq!(args["region"]["width"], 1000);
        for (bad, desktop, why) in [
            (
                json!({"what": "x", "region": [10, 10, 10, 20]}),
                true,
                "region must be",
            ),
            (
                json!({"what": "x", "region": [1229, 0, 1300, 20]}),
                true,
                "region must be [x0, y0, x1, y1] within the screen's 1229x768",
            ),
            (
                json!({"what": "x", "region": [1, 2, 3]}),
                true,
                "region must be",
            ),
            (
                json!({"what": "x", "command": "true", "region": [0, 0, 9, 9]}),
                false,
                "region is a desktop's",
            ),
            (
                json!({"what": "x", "command": "true", "press": "F5"}),
                false,
                "press is a desktop's",
            ),
            (json!({"what": "x", "press": ""}), true, "press must be"),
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
            let said =
                wait_args(&input(bad.clone()), screen.filter(|_| desktop), 3600).unwrap_err();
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
        assert_eq!(terminal_tools(3600)[5], wait_tool(false, 3600));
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
            "The screen changed, after 4 s and 1 check. This is the screen now. If it was \
             something else that changed (a clock, a notice), wait again with region around what \
             you wait for."
        );
        assert_eq!(
            wait_words(
                &answer(json!({"why": "came", "checks": 2, "waited_s": 60, "region": true})),
                true
            )
            .0,
            "The region you gave changed, after 1 min and 2 checks. This is the screen now."
        );
        let came =
            json!({"why": "came", "checks": 1, "waited_s": 60, "pressed": true, "region": true});
        assert_eq!(
            wait_words(&answer(came), true).0,
            "The region you gave changed once Salsa had loaded the page again, after 1 min and 1 check. This is the screen now. If what you wait for isn't there, only the reload changed it: wait again."
        );
        let over = |pressed| {
            let end = json!({"why": "over", "checks": 60, "waited_s": 3600, "pressed": pressed});
            wait_words(&answer(end), true).0
        };
        assert!(over(false).contains("reload it to see how things are now"));
        assert_eq!(
            over(true),
            "The wait ran out with no change, after 1 h and 60 checks."
        );
        let unchanged = |pressed| {
            let end = json!({"why": "unchanged", "checks": 16, "waited_s": 901, "region": true, "pressed": pressed, "left_s": 7200});
            wait_words(&answer(end), true).0
        };
        assert_eq!(
            unchanged(true),
            "Nothing changed in the region you gave, after 15 min and 16 checks. What you wait for may still come: that it hasn't yet is no reason to end the task. This is the whole screen now, so that you can see whether you wait in the right place. If what you wait for is on it, go on. If this isn't where it will show (you are signed out, it is another page, or the region is beside it), go there first. Then call wait_for again. Your wait had 2 h left."
        );
        assert!(unchanged(false).contains("wait_for again, with press F5 if it is a web page"));
        assert_eq!(
            wait_words(&answer(json!({"why": "blind", "checks": 7, "waited_s": 400, "check": "target_unreachable: down", "failed_checks": 4, "failing_s": 190})), true).0,
            "Salsa couldn't look: its last 4 checks failed, for 3 min now, so it doesn't know whether what you wait for has come (after 6 min and 7 checks). Look for yourself. If the computer doesn't answer you either, call wait_for again, or ask the person. Salsa's last check failed: target_unreachable: down."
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
            program: None,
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
        let results = interrupted(&cut, &[], HELD_LOST, &session);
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
                "terminal",
                ASK_TOOL,
                SHOW_TOOL,
                WAIT_TOOL,
                MESSAGE_TOOL,
                DONE_TOOL
            ]
        );
        // wait_for names the target it checks: any of them, a command on an SSH host.
        let wait = &tools[8]["input_schema"];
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
            json!(["dev-ssh"])
        );
        assert_eq!(
            tools[6]["input_schema"]["properties"]["target"]["enum"],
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
                "terminal",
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
                "terminal",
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
