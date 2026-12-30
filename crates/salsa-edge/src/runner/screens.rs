//! Which of a run's screenshots a request sends: the runner leaves the old ones out itself, on
//! every wire. The OpenAI wire's ([`super::openai`]) and the Gemini wire's ([`super::gemini`])
//! APIs clear none, and Anthropic's own clearing of results that
//! hold screenshots breaks its prompt cache ([`leave_old_out`]).
//!
//! - **Why in batches:** every vendor reads a prompt's prefix from its cache only for a request
//!   that begins with an earlier one. A window of the newest few that moves at every turn rewrites
//!   the request three turns back, at every turn: nothing after that point is ever read from the
//!   cache. So a request keeps sending a screenshot it has sent, until [`MAX_SCREENS`] are held;
//!   the next one leaves the oldest [`LEAVE_SCREENS`] out in one step, down to the newest
//!   [`KEEP_SCREENS`]. Between two steps each request begins with the whole of the one before it.
//! - **Why eight** on the translated wires: a step writes the last eleven turns to the cache
//!   again, so not often; a kept screenshot is read from the cache at every turn until it leaves,
//!   so not too many. At the vendors' prices of 2026-12 (a cached token a tenth or a twentieth of
//!   an input token, OpenAI's write a quarter more), what a turn pays for its newest turns is
//!   within 3% of its least for any batch of 8 to 12, and a little over half of what the moving
//!   window paid. Eight, the least of those, because OpenAI looks for an earlier entry of its
//!   cache only 20 message endings behind a request's end: a step's is eleven behind, one for
//!   each turn, and one more for each of those turns in which the person or a note spoke.
//! - **Why sixteen on the Messages wire** ([`LEAVE_IMAGES`]): [`leave_old_out`]'s words.
//! - **Counted as sent:** a translated wire asks [`Screens::keep`] for every image it would send,
//!   in the request's order, a copy of an earlier screen too. So the bound is on the request,
//!   whatever the conversation holds.
//! - **Where a screenshot is sent:** on the Messages wire, the screen of a call that didn't run
//!   follows the turn's results ([`out_of_errors`]): the API takes no image in an errored result.
//! - **Nothing kept between requests:** what is left out is worked out from how many the
//!   conversation holds ([`left_out`]), the same at every request, and after a restart (a resumed
//!   run's kept conversation has no screenshots, and counts from the screen then).

use serde_json::{Value, json};

use super::openai::SCREEN_LEFT_OUT;

/// How many of the newest screenshots every request sends.
pub(crate) const KEEP_SCREENS: usize = 3;
/// How many old screenshots leave in one step.
pub(crate) const LEAVE_SCREENS: usize = 8;
/// The most screenshots a request sends: one more, and a batch leaves.
pub(crate) const MAX_SCREENS: usize = KEEP_SCREENS + LEAVE_SCREENS - 1;

/// How many of `held` screenshots, the oldest, a request leaves out: none until more than
/// [`MAX_SCREENS`] are held, then whole batches of [`LEAVE_SCREENS`].
pub(crate) fn left_out(held: usize) -> usize {
    left_in_batches(held, LEAVE_SCREENS, MAX_SCREENS)
}

/// [`left_out`], for batches of `leave` and a request of at most `most`.
fn left_in_batches(held: usize, leave: usize, most: usize) -> usize {
    if held <= most {
        return 0;
    }
    (held - KEEP_SCREENS) / leave * leave
}

/// How many old images leave a Messages API request in one step ([`leave_old_out`]).
pub(crate) const LEAVE_IMAGES: usize = 16;
/// The most images a Messages API request sends: one more, and a batch leaves.
pub(crate) const MAX_IMAGES: usize = KEEP_SCREENS + LEAVE_IMAGES - 1;

/// Leaves the old screenshots out of the Messages API request `body`, in batches, and with each
/// batch the thinking the model did before it. The request
/// asks the API for no clearing (`context_management`), and the conversation the runner keeps and
/// saves is untouched: this is done to what is sent, as the cache's markers are
/// ([`super::cache`]).
///
/// - **Why not the API's clearing** (`clear_tool_uses_20250919`), which a desktop run asked for
///   until 2026-12: measured on the API, it clears results that hold images differently from one
///   request to the next (one result fewer at each), so past its trigger the prompt changed in
///   its middle at most turns and only the system prompt and the tools were read from the cache
///   (37% of a real run's tokens past the trigger, against 96% before it). No setting of it held.
/// - **What leaves:** every image of the conversation counts, in its order (the first message's
///   screen, a result's, a zoom's). Until [`MAX_IMAGES`] are held all are sent; the next request
///   says [`SCREEN_LEFT_OUT`] in place of the oldest [`LEAVE_IMAGES`], and the newest
///   [`KEEP_SCREENS`] are in every request, as is every image the model hasn't seen yet, however
///   many its last turn asked for ([`left_by_message`]). Worked out from the conversation alone,
///   so the same at every request and after a restart.
/// - **The thinking goes with it.** Claude checks an edited history (preserved thinking: every
///   account on Fable 5.2 and Mythos 5.2, new accounts on Opus 5.5, Sonnet 5.5 and Haiku 5.5): a
///   thinking block is bound to all that came before it, so a screenshot that leaves makes every
///   later block invalid, and a request that sends one back is refused (a 400, "bound to a
///   different conversation"). The form the API takes is a prune after which the client drops
///   those blocks itself: so the request at which a batch leaves, and every one after it, sends
///   no thinking block of an answer that came before that request. Their words and tool calls
///   stay; the model's reasoning of those turns is lost to it, once a batch. What it thinks
///   after the step is bound to the conversation as sent then, and is sent back until the next.
///   Which answers those are is read from the conversation: the step came at the request that
///   ended with the message that brought the count over the most.
/// - **Why sixteen:** a step writes the conversation to the cache again (a quarter over the input
///   price) where a turn between two steps reads it (a tenth, a twentieth on Opus 5.5 and Sonnet
///   5.5, a fortieth on Fable 5.2), and costs the reasoning besides, so not often; a kept image
///   is read at every turn until it leaves. For a turn of 400 tokens of words and a 1,300-token
///   screenshot the two are least at a batch of 10, 14 or 20 by those three prices: sixteen is
///   within a tenth of each. A turn that zooms holds two images, so its run steps every eight
///   turns. Eighteen images are under the twenty past which the API holds each image of a
///   request to a smaller size, and far under the most it takes (a hundred, or six hundred on a
///   model with a context of a million tokens).
/// - **Measured** (claude-sonnet-5-5, a desktop run of 45 turns, a screenshot a turn, the check
///   of an edited history forced): the batches left at the 19th and the 35th request, which read
///   52% and 44% of their tokens from the cache (the system prompt and the tools: nothing marks
///   the place before a batch, so a step writes the words before it again too); every other
///   request from the second on read 86% to 96%, and none was refused.
pub(crate) fn leave_old_out(body: &mut Value) {
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    let images: Vec<usize> = messages
        .iter_mut()
        .map(|message| {
            let mut n = 0;
            each_image(message, &mut |_| n += 1);
            n
        })
        .collect();
    // The request at which the last batch left ended with the message `step`: the answers before
    // it were thought on the conversation as it was.
    let (left, step) = left_by_message(&images);
    if left == 0 {
        return;
    }
    let mut seen = 0;
    for (at, message) in messages.iter_mut().enumerate() {
        if seen < left {
            each_image(message, &mut |image| {
                if seen < left {
                    *image = json!({"type": "text", "text": SCREEN_LEFT_OUT});
                }
                seen += 1;
            });
        }
        if at < step && message.get("role").and_then(Value::as_str) == Some("assistant") {
            forget_thinking(message.get_mut("content"));
        }
    }
}

/// How many of the oldest images [`leave_old_out`] leaves out of a conversation whose messages
/// hold `images` each, and the message at which the last batch left. Worked out message by
/// message, as the requests were sent: a batch never takes an image of the message it leaves at,
/// which the model hasn't seen yet (a turn that zooms on eleven rows is answered with eleven).
fn left_by_message(images: &[usize]) -> (usize, usize) {
    let (mut held, mut left, mut step) = (0, 0, 0);
    for (at, new) in images.iter().enumerate() {
        held += new;
        let sent = held - left;
        let batch = left_in_batches(sent, LEAVE_IMAGES, MAX_IMAGES).min(sent - new);
        if batch > 0 {
            left += batch;
            step = at;
        }
    }
    (left, step)
}

/// Whether a content block is of the type `kind`.
fn is(block: &Value, kind: &str) -> bool {
    block.get("type").and_then(Value::as_str) == Some(kind)
}

/// Moves the screens of the calls that didn't run out of their results, in the Messages API
/// request `body`: the API takes text alone in a
/// `tool_result` whose `is_error` is true ("all content must be type `text` if `is_error` is
/// true", a 400 that failed the run), and takes text and image blocks after a user message's tool
/// results.
///
/// - **What the loop writes:** a call that didn't run is answered as an error, and the turn's
///   last result holds the screen now, which the model has to see to go on: a stale screen, a
///   person's take-over, an act that failed or stopped part-way, a wait that couldn't be held,
///   the calls of a turn a restart cut ([`super::anthropic`]). The other wires send that as it
///   is: OpenAI's computer output must hold a screenshot whatever came of the call, and Gemini's
///   function result takes one beside its error.
/// - **What is sent here:** each errored result keeps its words, and whatever else it held
///   follows the message's last tool result, in the results' order, before the person's words.
///   Why not a result that isn't an error: the flag is what tells the model that its call did
///   nothing, and the vendors' own tools answer a failed action this way.
/// - **On the request, never the conversation,** as [`leave_old_out`] and the cache's markers
///   are: a message is sent the same at every request (what it becomes depends on it alone), so
///   each request still begins with the one before it, and the thinking the model did on it
///   stays bound to what it saw. Before [`leave_old_out`], which counts the images where they
///   are sent.
pub(crate) fn out_of_errors(body: &mut Value) {
    let messages = body.get_mut("messages").and_then(Value::as_array_mut);
    for message in messages.into_iter().flatten() {
        let Some(blocks) = message.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        let mut moved = Vec::new();
        let mut last_result = None;
        for (at, block) in blocks.iter_mut().enumerate() {
            if !is(block, "tool_result") {
                continue;
            }
            last_result = Some(at);
            if block.get("is_error") != Some(&json!(true)) {
                continue;
            }
            if let Some(inner) = block.get_mut("content").and_then(Value::as_array_mut) {
                let (words, rest): (Vec<Value>, Vec<Value>) =
                    inner.drain(..).partition(|b| is(b, "text"));
                *inner = words;
                moved.extend(rest);
            }
        }
        if let Some(at) = last_result {
            blocks.splice(at + 1..at + 1, moved);
        }
    }
}

/// Takes the thinking blocks out of an answer's `content`: its words and its tool calls stay.
pub(crate) fn forget_thinking(content: Option<&mut Value>) {
    if let Some(blocks) = content.and_then(Value::as_array_mut) {
        blocks.retain(|block| {
            !matches!(
                block.get("type").and_then(Value::as_str),
                Some("thinking" | "redacted_thinking")
            )
        });
    }
}

/// Calls `f` with each image block of a Messages API `message`, in its order: those of its
/// content, and those inside its tool results.
fn each_image(message: &mut Value, f: &mut dyn FnMut(&mut Value)) {
    let blocks = message.get_mut("content").and_then(Value::as_array_mut);
    for block in blocks.into_iter().flatten() {
        if is(block, "image") {
            f(block);
        } else if is(block, "tool_result") {
            let inner = block.get_mut("content").and_then(Value::as_array_mut);
            for block in inner.into_iter().flatten().filter(|b| is(b, "image")) {
                f(block);
            }
        }
    }
}

/// Which of a request's screenshots are sent, asked for each as it comes.
pub(crate) struct Screens {
    /// How many come before the first that is sent.
    skip: usize,
    seen: usize,
}

impl Screens {
    /// Sends none, and counts them.
    fn counting() -> Self {
        Self {
            skip: usize::MAX,
            seen: 0,
        }
    }

    /// Whether the next screenshot is sent.
    pub(crate) fn keep(&mut self) -> bool {
        self.seen += 1;
        self.seen > self.skip
    }
}

/// A request that `translate` writes, with its old screenshots left out in batches. It is written
/// twice: once to count the screenshots it would send, which copies none of them, and once with
/// those that stay. `translate` asks [`Screens::keep`] for the same images both times.
pub(crate) fn batched<T>(
    mut translate: impl FnMut(&mut Screens) -> Result<T, String>,
) -> Result<T, String> {
    let mut count = Screens::counting();
    translate(&mut count)?;
    translate(&mut Screens {
        skip: left_out(count.seen),
        seen: 0,
    })
}

/// A request that `translate` writes with every screenshot it holds: for one that is sent once,
/// as a skill's draft is ([`crate::skills_draft`]), so that no cache's prefix is at stake.
pub(crate) fn every<T>(
    translate: impl FnOnce(&mut Screens) -> Result<T, String>,
) -> Result<T, String> {
    translate(&mut Screens { skip: 0, seen: 0 })
}

/// What both wires' tests hold a run's requests to.
#[cfg(test)]
pub(crate) mod testing {
    use serde_json::Value;

    use super::{KEEP_SCREENS, LEAVE_SCREENS, MAX_SCREENS, left_out};

    /// The screenshot of turn `n`.
    pub(crate) fn shot_of(n: usize) -> String {
        format!("iVBORw0KGgo{n:03}")
    }

    /// `v` as it is sent: two that are equal here are the same bytes, their members in the
    /// same order.
    fn bytes(v: &Value) -> String {
        v.to_string()
    }

    /// Holds a run's `requests` to what a vendor's cache needs: each, with the screenshots its
    /// conversation held (the oldest first), begins with the one before it, except where a batch
    /// of old screenshots left. `shots` are the screenshots a request sends, in its order, and
    /// `named` what names an item of its `input` and places it. The turns at which a batch left.
    pub(crate) fn each_begins_with_the_one_before(
        requests: impl Iterator<Item = (Value, Vec<String>)>,
        shots: fn(&Value) -> Vec<String>,
        named: fn(&Value) -> [&str; 4],
    ) -> Vec<usize> {
        // The request before, and how many screenshots it left out.
        let mut before: Option<(Value, usize)> = None;
        let mut steps = Vec::new();
        for (turn, (sent, held)) in requests.enumerate() {
            // What it sends: all it holds but whole batches of the oldest. Never more than the
            // bound, and always the newest three.
            let left = left_out(held.len());
            assert_eq!(shots(&sent), held[left..], "turn {turn}");
            assert!(shots(&sent).len() <= MAX_SCREENS, "turn {turn}");
            assert!(
                shots(&sent).len() >= KEEP_SCREENS.min(held.len()),
                "turn {turn}"
            );
            let input = sent["input"].as_array().unwrap();
            if let Some((was, left_before)) = &before {
                // All of it but `input` is what the request before sent, byte for byte (the
                // tools and the system prompt, where a vendor reads them before the
                // conversation).
                assert_eq!(
                    sent.as_object().unwrap().keys().collect::<Vec<_>>(),
                    was.as_object().unwrap().keys().collect::<Vec<_>>()
                );
                for (k, v) in was.as_object().unwrap() {
                    assert!(
                        k == "input" || bytes(v) == bytes(&sent[k]),
                        "turn {turn}: {k}"
                    );
                }
                // Its items are that request's and then more: their ids, in their order.
                let old = was["input"].as_array().unwrap();
                assert!(input.len() > old.len(), "turn {turn}");
                for (a, b) in old.iter().zip(input) {
                    assert_eq!(named(a), named(b), "turn {turn}");
                }
                let same = old
                    .iter()
                    .zip(input)
                    .take_while(|(a, b)| bytes(a) == bytes(b))
                    .count();
                if left == *left_before {
                    assert_eq!(
                        same,
                        old.len(),
                        "turn {turn} doesn't begin with the request before it"
                    );
                } else {
                    // A batch left: it begins with the request before it as far as the oldest
                    // screenshot of the batch, and what changed after that are the items that
                    // held one.
                    assert_eq!(left - left_before, LEAVE_SCREENS, "turn {turn}");
                    let oldest = held[*left_before].as_str();
                    assert!(old[same].to_string().contains(oldest), "turn {turn}");
                    assert!(!input[same].to_string().contains(oldest), "turn {turn}");
                    let changed = old
                        .iter()
                        .zip(input)
                        .filter(|(a, b)| bytes(a) != bytes(b))
                        .count();
                    assert_eq!(changed, LEAVE_SCREENS, "turn {turn}");
                    steps.push(turn);
                }
            }
            before = Some((sent, left));
        }
        // A batch leaves at most once in as many turns as it has screenshots.
        assert!(
            steps.windows(2).all(|w| w[1] - w[0] >= LEAVE_SCREENS),
            "{steps:?}"
        );
        steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A desktop run's conversation on the Messages wire after `turns` answers: the task and the
    /// screen, then at each turn the model's thinking, words and calls, and their results. Every
    /// result ends with the screen; a turn of `zooms` holds a zoom's image before it; every fifth
    /// turn is in words alone, answered by the person, and every seventh has the person's words
    /// after its results.
    fn conversation(turns: usize, zooms: fn(usize) -> bool) -> Vec<Value> {
        conversation_with(turns, zooms, |_| false)
    }

    /// [`conversation`], in which the calls of a turn of `fails` didn't run: each is answered as
    /// an error, the last with the screen then.
    fn conversation_with(
        turns: usize,
        zooms: fn(usize) -> bool,
        fails: fn(usize) -> bool,
    ) -> Vec<Value> {
        let image = |name: String| json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": name}});
        let mut messages = vec![json!({"role": "user", "content": [
            {"type": "text", "text": "Type salsa in the window"}, image("first".into())]})];
        for n in 0..turns {
            let thinking =
                json!({"type": "thinking", "thinking": "", "signature": format!("sig{n}")});
            if n % 5 == 4 {
                messages.push(json!({"role": "assistant", "content": [
                    thinking, {"type": "text", "text": format!("Which one, {n}?")}]}));
                messages.push(json!({"role": "user", "content": [{"type": "text", "text": format!("This one, {n}.")}]}));
                continue;
            }
            messages.push(json!({"role": "assistant", "content": [
                thinking,
                {"type": "redacted_thinking", "data": format!("red{n}")},
                {"type": "text", "text": format!("Step {n}.")},
                {"type": "tool_use", "id": format!("t{n}a"), "name": "zoom", "toolset_name": "computer", "input": {"region": [0, 0, 10, 10]}},
                {"type": "tool_use", "id": format!("t{n}b"), "name": "left_click", "toolset_name": "computer", "input": {"coordinate": [1, 2]}},
            ]}));
            let zoom = if zooms(n) {
                json!([image(format!("zoom{n:03}"))])
            } else {
                json!([{"type": "text", "text": "Not run"}])
            };
            let mut results = vec![
                json!({"type": "tool_result", "tool_use_id": format!("t{n}a"), "toolset_name": "computer", "content": zoom}),
                json!({"type": "tool_result", "tool_use_id": format!("t{n}b"), "toolset_name": "computer", "content": [
                    {"type": "text", "text": "OK"}, image(format!("shot{n:03}"))]}),
            ];
            if fails(n) {
                for result in &mut results {
                    result["is_error"] = true.into();
                }
            }
            if n % 7 == 6 {
                results.push(json!({"type": "text", "text": format!("And then {n}.")}));
            }
            messages.push(json!({"role": "user", "content": results}));
        }
        messages
    }

    /// The request of `messages`, as the Messages wire sends it before it is marked.
    fn sent(messages: &[Value]) -> Vec<Value> {
        let mut body = json!({"model": "claude-replay", "system": "Operate the computer.", "messages": messages, "tools": []});
        let rest = body.clone();
        out_of_errors(&mut body);
        leave_old_out(&mut body);
        // Nothing but the conversation is touched.
        for (k, v) in rest.as_object().unwrap() {
            assert!(k == "messages" || *v == body[k], "{k}");
        }
        body["messages"].as_array().unwrap().clone()
    }

    /// The images `v` holds (their data) and how many it says were left out, in its order.
    fn images(v: &Value, out: &mut (Vec<String>, usize)) {
        match v {
            Value::Object(map) if map.get("type") == Some(&json!("image")) => {
                out.0
                    .push(map["source"]["data"].as_str().unwrap().to_owned());
            }
            Value::Object(map) if map.get("text") == Some(&json!(SCREEN_LEFT_OUT)) => {
                assert_eq!(v, &json!({"type": "text", "text": SCREEN_LEFT_OUT}));
                out.1 += 1;
            }
            Value::Object(map) => map.values().for_each(|v| images(v, out)),
            Value::Array(items) => items.iter().for_each(|v| images(v, out)),
            _ => {}
        }
    }

    /// Whether an answer holds a thinking block.
    fn thinks(message: &Value) -> bool {
        message["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking")))
    }

    /// `v` with neither its images (nor the words in their place) nor its thinking: what a
    /// request must have left of the conversation as it was.
    fn bare(v: &Value) -> Value {
        match v {
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .filter(|b| {
                        !matches!(
                            b.get("type").and_then(Value::as_str),
                            Some("image" | "thinking" | "redacted_thinking")
                        ) && b.get("text") != Some(&json!(SCREEN_LEFT_OUT))
                    })
                    .map(bare)
                    .collect(),
            ),
            Value::Object(map) => {
                Value::Object(map.iter().map(|(k, v)| (k.clone(), bare(v))).collect())
            }
            other => other.clone(),
        }
    }

    /// Holds a run's requests on the Messages wire, turn by turn, to what the cache and Claude's
    /// check of an edited history need. The turns at which a batch left.
    fn held_to_the_rules(turns: usize, zooms: fn(usize) -> bool) -> Vec<usize> {
        held_to_the_rules_with(turns, zooms, |_| false)
    }

    /// [`held_to_the_rules`], for a run in which the calls of a turn of `fails` didn't run.
    fn held_to_the_rules_with(
        turns: usize,
        zooms: fn(usize) -> bool,
        fails: fn(usize) -> bool,
    ) -> Vec<usize> {
        // The request before, how many images it left out, and how many messages it had.
        let mut before: Option<(Vec<Value>, usize)> = None;
        let mut steps = Vec::new();
        // The messages a request that left a batch out ended with: the latest.
        let mut stepped_at = 0;
        for turn in 0..=turns {
            let messages = conversation_with(turn, zooms, fails);
            let request = sent(&messages);
            // No errored result of it holds an image: the API refuses one.
            for result in request
                .iter()
                .flat_map(|m| m["content"].as_array().unwrap())
                .filter(|b| b["is_error"] == true)
            {
                let mut held = (Vec::new(), 0);
                images(result, &mut held);
                assert_eq!(held, (Vec::new(), 0), "turn {turn}: {result}");
            }
            let (mut held, mut now) = ((Vec::new(), 0), (Vec::new(), 0));
            images(&json!(messages), &mut held);
            images(&json!(request), &mut now);
            let left = now.1;
            // It sends all the conversation holds but whole batches of the oldest: never more
            // than the bound, always the newest three.
            assert_eq!(
                left,
                left_in_batches(held.0.len(), LEAVE_IMAGES, MAX_IMAGES),
                "turn {turn}"
            );
            assert_eq!(left % LEAVE_IMAGES, 0, "turn {turn}");
            assert_eq!(now.0, held.0[left..], "turn {turn}");
            assert!(now.0.len() <= MAX_IMAGES, "turn {turn}: {}", now.0.len());
            assert!(now.0.len() >= KEEP_SCREENS.min(held.0.len()), "turn {turn}");
            // Nothing else of the conversation is changed: every message, its words, its calls
            // and their results, in their order.
            assert_eq!(bare(&json!(request)), bare(&json!(messages)), "turn {turn}");
            if let Some((was, left_before)) = &before {
                let same = was.iter().zip(&request).take_while(|(a, b)| a == b).count();
                if left == *left_before {
                    assert_eq!(
                        same,
                        was.len(),
                        "turn {turn} doesn't begin with the request before it"
                    );
                } else {
                    // A batch left: the request begins with the one before it as far as the
                    // message that held the batch's oldest image.
                    assert_eq!(left - left_before, LEAVE_IMAGES, "turn {turn}");
                    let oldest = held.0[*left_before].as_str();
                    assert!(was[same].to_string().contains(oldest), "turn {turn}");
                    assert!(!request[same].to_string().contains(oldest), "turn {turn}");
                    steps.push(turn);
                    stepped_at = request.len();
                }
            }
            // The thinking: none of an answer that came before the request that left the latest
            // batch out, in that request and in every one after it; all of each answer since.
            for (at, message) in request.iter().enumerate() {
                if message["role"] == "assistant" {
                    assert_eq!(
                        thinks(message),
                        at >= stepped_at,
                        "turn {turn}, message {at}"
                    );
                    assert!(thinks(&messages[at]));
                }
            }
            before = Some((request, left));
        }
        steps
    }

    #[test]
    fn a_messages_request_leaves_old_screenshots_and_the_thinking_before_them_out_in_batches() {
        // One screenshot a turn (four turns in five: the fifth is in words): a batch leaves when
        // the nineteenth image is held, and then at most once in sixteen turns.
        let steps = held_to_the_rules(120, |_| false);
        assert_eq!(steps[0], 22, "{steps:?}");
        assert!(steps.len() >= 5, "{steps:?}");
        assert!(
            steps.windows(2).all(|w| w[1] - w[0] >= LEAVE_IMAGES),
            "{steps:?}"
        );
        // A zoom is an image too: a run that zooms at every turn steps twice as often, and no
        // oftener; one that zooms now and then, between the two.
        let steps = held_to_the_rules(120, |_| true);
        assert!(
            steps.len() >= 10 && steps.windows(2).all(|w| w[1] - w[0] >= LEAVE_IMAGES / 2),
            "{steps:?}"
        );
        let steps = held_to_the_rules(120, |n| n % 3 == 0);
        assert!(
            steps.windows(2).all(|w| w[1] - w[0] >= LEAVE_IMAGES / 2),
            "{steps:?}"
        );
    }

    #[test]
    fn a_messages_request_with_few_screenshots_or_none_is_sent_as_it_is() {
        // Up to the bound nothing leaves, and the thinking stays: a short run, a terminal's.
        for turn in [0, 1, 10, 21] {
            let messages = conversation(turn, |_| false);
            assert_eq!(sent(&messages), messages, "turn {turn}");
        }
        let terminal = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "Print it"}]}),
            json!({"role": "assistant", "content": [
                {"type": "thinking", "thinking": "", "signature": "s"},
                {"type": "tool_use", "id": "t", "name": "shell", "input": {"command": "date"}}]}),
            json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": [{"type": "text", "text": "now"}]}]}),
        ];
        assert_eq!(sent(&terminal), terminal);
        // A body with none of the loop's shape is left as it is.
        for odd in [
            json!({}),
            json!({"messages": "none"}),
            json!({"messages": [1, {"content": "words"}]}),
        ] {
            let mut body = odd.clone();
            leave_old_out(&mut body);
            assert_eq!(body, odd);
        }
        // An image is one in a message's content or in a tool result's: a call's input that
        // looks like one is the model's, and stays.
        let mut messages = conversation(30, |_| false);
        messages[1]["content"][3]["input"] =
            json!({"type": "image", "source": {"data": "not one"}});
        let request = sent(&messages);
        assert_eq!(
            request[1]["content"][1]["input"],
            messages[1]["content"][3]["input"]
        );
    }

    #[test]
    fn the_screen_of_a_call_that_didn_t_run_follows_the_turn_s_results() {
        let image = |name: &str| json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": name}});
        let text = |t: &str| json!({"type": "text", "text": t});
        let result = |id: &str, content: Value, error: bool| {
            let mut r = json!({"type": "tool_result", "tool_use_id": id, "content": content});
            if error {
                r["is_error"] = true.into();
            }
            r
        };
        let sent = |messages: Value| {
            let mut body = json!({"model": "claude-replay", "messages": messages});
            out_of_errors(&mut body);
            // Twice is once: a request is written from the conversation at every turn.
            let once = body.clone();
            out_of_errors(&mut body);
            assert_eq!(body, once);
            body["messages"].clone()
        };
        // An errored result keeps its words, and its screen follows the message's last result,
        // before the person's words: a stale screen over several targets, where the call after
        // the act is halted.
        let first = json!({"role": "user", "content": [text("Type it"), image("first")]});
        let calls = json!({"role": "assistant", "content": [
            {"type": "tool_use", "id": "a", "name": "left_click", "toolset_name": "computer", "input": {"coordinate": [1, 2]}},
            {"type": "tool_use", "id": "b", "name": "type", "toolset_name": "computer", "input": {"text": "x"}},
            {"type": "tool_use", "id": "c", "name": "shell", "input": {"target": "box", "command": "date"}}]});
        let stale = json!({"role": "user", "content": [
            result("a", json!([text("Not run: the screen changed.")]), true),
            result("b", json!([text("Not run: the screen changed."), image("now")]), true),
            result("c", json!([text("Not run: an earlier call didn't run.")]), true),
            text("And then stop.")]});
        assert_eq!(
            sent(json!([first, calls, stale])),
            json!([first, calls, {"role": "user", "content": [
                result("a", json!([text("Not run: the screen changed.")]), true),
                result("b", json!([text("Not run: the screen changed.")]), true),
                result("c", json!([text("Not run: an earlier call didn't run.")]), true),
                image("now"),
                text("And then stop.")]}])
        );
        // Each errored result's, in the results' order; a result that isn't an error keeps its
        // image where it is.
        let mixed = json!({"role": "user", "content": [
            result("a", json!([image("zoom")]), false),
            result("b", json!([text("Not known"), image("one")]), true),
            result("c", json!([text("Not known"), image("two")]), true)]});
        assert_eq!(
            sent(json!([first, calls, mixed])),
            json!([first, calls, {"role": "user", "content": [
                result("a", json!([image("zoom")]), false),
                result("b", json!([text("Not known")]), true),
                result("c", json!([text("Not known")]), true),
                image("one"),
                image("two")]}])
        );
        // What holds none is sent as it is: a turn that ran, a terminal's error, a result whose
        // content is words alone, and a body with none of the loop's shape.
        let ran = json!({"role": "user", "content": [
            result("a", json!([text("OK")]), false),
            result("b", json!([text("OK"), image("after")]), false),
            result("c", json!("exit 1"), true)]});
        assert_eq!(sent(json!([first, calls, ran])), json!([first, calls, ran]));
        for odd in [
            json!({}),
            json!({"messages": "none"}),
            json!({"messages": [1, {"content": "words"}, {"content": [{"type": "tool_result", "is_error": true}]}]}),
        ] {
            let mut body = odd.clone();
            out_of_errors(&mut body);
            assert_eq!(body, odd);
        }
    }

    #[test]
    fn a_run_whose_calls_often_don_t_run_still_begins_each_request_with_the_one_before() {
        // Every third turn's calls didn't run: its screen is sent after its results, the same at
        // every request, so the cache and the thinking hold as in a run with none; it counts as
        // a screenshot of the conversation, and leaves with its batch.
        let steps = held_to_the_rules_with(120, |_| false, |n| n % 3 == 0);
        assert_eq!(steps[0], 22, "{steps:?}");
        assert!(
            steps.len() >= 5 && steps.windows(2).all(|w| w[1] - w[0] >= LEAVE_IMAGES),
            "{steps:?}"
        );
        let steps = held_to_the_rules_with(120, |n| n % 2 == 0, |n| n % 3 == 0);
        assert!(
            steps.windows(2).all(|w| w[1] - w[0] >= LEAVE_IMAGES / 2),
            "{steps:?}"
        );
        // The request of such a turn holds its screen after its results.
        let request = sent(&conversation_with(1, |_| false, |_| true));
        let kinds: Vec<&str> = request[2]["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["type"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["tool_result", "tool_result", "image"]);
    }

    #[test]
    fn images_the_model_has_not_seen_never_leave() {
        // One a message, as most turns: batches of sixteen, down to the newest three.
        assert_eq!(left_by_message(&[1; 18]), (0, 0));
        assert_eq!(left_by_message(&[1; 19]), (LEAVE_IMAGES, 18));
        assert_eq!(left_by_message(&[1; 34]), (LEAVE_IMAGES, 18));
        assert_eq!(left_by_message(&[1; 35]), (2 * LEAVE_IMAGES, 34));
        // A turn that zooms on eleven rows brings the count over the most: all eleven are sent.
        let mut images = vec![1; 10];
        images.push(11);
        assert_eq!(left_by_message(&images), (10, 10));
        // More in one turn than a request otherwise holds: sent once, then left out.
        assert_eq!(left_by_message(&[1, 30]), (1, 1));
        assert_eq!(left_by_message(&[1, 30, 1]), (17, 2));
    }

    /// Which of `held` screenshots are sent, the oldest first.
    fn which_sent(held: usize) -> Vec<bool> {
        batched(|screens| Ok((0..held).map(|_| screens.keep()).collect())).unwrap()
    }

    #[test]
    fn old_screenshots_leave_in_batches_and_the_newest_three_never() {
        // Every one is sent until more are held than a request takes.
        for held in 0..=MAX_SCREENS {
            assert_eq!(left_out(held), 0, "{held} held");
            assert!(which_sent(held).iter().all(|kept| *kept), "{held} held");
        }
        // One more, and a batch leaves: the newest three stay.
        assert_eq!(left_out(MAX_SCREENS + 1), LEAVE_SCREENS);
        let after = which_sent(MAX_SCREENS + 1);
        assert_eq!(after.iter().filter(|kept| **kept).count(), KEEP_SCREENS);
        assert!(after[LEAVE_SCREENS..].iter().all(|kept| *kept));
        let mut steps = Vec::new();
        for held in 1..=200 {
            let (was, now) = (left_out(held - 1), left_out(held));
            let kept = held - now;
            // The newest three are in every request, and never more than the bound.
            assert!(
                (KEEP_SCREENS.min(held)..=MAX_SCREENS).contains(&kept),
                "{held} held: {kept} sent"
            );
            // What has left stays out, the oldest first: a request's beginning changes only at a
            // step.
            assert!(now >= was);
            let which = which_sent(held);
            assert!(which[..now].iter().all(|kept| !*kept), "{held} held");
            assert!(which[now..].iter().all(|kept| *kept), "{held} held");
            if now != was {
                assert_eq!(now - was, LEAVE_SCREENS);
                steps.push(held);
            }
        }
        // A step for every batch of screenshots, and none between.
        assert!(steps.windows(2).all(|w| w[1] - w[0] == LEAVE_SCREENS));
        assert_eq!(steps[0], MAX_SCREENS + 1);
    }

    #[test]
    fn a_request_is_counted_without_its_screenshots_then_written_with_them() {
        // The first writing sends none (it copies no image), the second those that stay; a
        // failure of either is the request's.
        let mut passes = Vec::new();
        let got = batched(|screens| {
            let kept: Vec<bool> = (0..MAX_SCREENS + 1).map(|_| screens.keep()).collect();
            passes.push(kept.iter().filter(|kept| **kept).count());
            Ok(kept.len())
        });
        assert_eq!(got, Ok(MAX_SCREENS + 1));
        assert_eq!(passes, [0, KEEP_SCREENS]);
        assert_eq!(
            batched::<()>(|_| Err("no messages".into())),
            Err("no messages".into())
        );
    }
}
