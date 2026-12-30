//! Whether a run at work does the same thing again and again and gets nowhere: the same act,
//! answered each time by the very same screen, or the same command by the same output.
//!
//! Its act alone tells nothing: a run reading a long list scrolls the same way 37 times over, and each
//! screen is another. Of 279 real runs one got one answer to one act more than three times in a
//! row, and it was stuck (docs/reports/yardstick.md, "Checking the result"). A screen that changes by
//! itself (a clock) hides a run that is stuck; it never makes one of a run that isn't.

use std::hash::{DefaultHasher, Hash, Hasher};

use serde_json::Value;

/// From how many times in a row a run's card says so.
const SAID_FROM: u32 = 5;

/// The run's newest act, in its event's words, what answered it, and how many times in a row.
#[derive(Debug)]
pub(super) struct Again {
    text: String,
    answer: u64,
    times: u32,
}

/// Counts the call `text` of `tool`, answered by `value`. A look between two acts counts for nothing.
pub(super) fn count(again: &mut Option<Again>, tool: &str, text: &str, value: &Value) {
    if is_look(tool) {
        return;
    }
    let before = again.take();
    let Some(answer) = answer_of(tool, value) else {
        return;
    };
    let times = before
        .filter(|b| b.text == text && b.answer == answer)
        .map_or(1, |b| b.times.saturating_add(1));
    *again = Some(Again {
        text: text.to_owned(),
        answer,
        times,
    });
}

/// The act the run did again and again to the same answer, and how many times in a row; none under
/// [`SAID_FROM`]. `text` is its newest step, by `tool`: another act, not answered yet, says none, and
/// a look leaves the act before it said.
pub(super) fn said<'a>(again: Option<&'a Again>, tool: &str, text: &str) -> Option<(&'a str, u32)> {
    again
        .filter(|a| a.times >= SAID_FROM && (a.text == text || is_look(tool)))
        .map(|a| (a.text.as_str(), a.times))
}

/// Whether `tool` only looks: it does nothing, so between two acts it counts for nothing.
fn is_look(tool: &str) -> bool {
    matches!(tool, "observe" | "wait_event")
}

/// What answered a call, as a number: an error, an act's screen or a command's output. None for what
/// says nothing of the kind (an act with no screen, a command still running, any other tool).
fn answer_of(tool: &str, value: &Value) -> Option<u64> {
    let sc = value.get("structuredContent")?;
    let mut hasher = DefaultHasher::new();
    let content = value.get("content").and_then(Value::as_array);
    if value.get("isError") == Some(&Value::Bool(true)) {
        (sc["code"].as_str()?, sc["message"].as_str()).hash(&mut hasher);
    } else if tool == "act" {
        let image = content?.iter().rev().find_map(|c| c["data"].as_str())?;
        image.hash(&mut hasher);
    } else if tool == "shell_run" && sc["exit_code"].is_i64() {
        super::result_text(tool, sc.as_object()?, value).hash(&mut hasher);
    } else {
        return None;
    }
    Some(hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn times(again: Option<&Again>, text: &str) -> Option<u32> {
        said(again, "act", text).map(|(_, times)| times)
    }

    fn screen(data: &str, step: &str) -> Value {
        json!({"content": [{"type": "text", "text": step}, {"type": "image", "data": data}], "structuredContent": {"step": step}})
    }

    #[test]
    fn the_same_act_with_the_same_screen_is_counted_and_nothing_else_is() {
        let mut again = None;
        for n in 1..=6 {
            // Each answer has a step of its own; its screen is what is compared.
            count(
                &mut again,
                "act",
                "click at (4, 3)",
                &screen("AAAA", &format!("s{n}")),
            );
            count(
                &mut again,
                "observe",
                "look at the screen",
                &screen("AAAA", "o"),
            );
            assert_eq!(
                times(again.as_ref(), "click at (4, 3)"),
                (n >= 5).then_some(n)
            );
        }
        // A look since hides nothing: the act before it is said.
        assert_eq!(
            said(again.as_ref(), "observe", "look at the screen"),
            Some(("click at (4, 3)", 6))
        );
        // Its next act isn't answered yet: nothing is said of it.
        assert_eq!(times(again.as_ref(), "press Return"), None);
        // Another screen, or another act, starts again.
        count(&mut again, "act", "click at (4, 3)", &screen("BBBB", "s7"));
        assert_eq!(times(again.as_ref(), "click at (4, 3)"), None);
        for n in 0..9 {
            count(
                &mut again,
                "act",
                "scroll down",
                &screen(&format!("A{n}"), "s"),
            );
        }
        assert_eq!(times(again.as_ref(), "scroll down"), None);
        // An act that shows no screen says nothing either way.
        for _ in 0..9 {
            count(
                &mut again,
                "act",
                "press F5",
                &json!({"content": [], "structuredContent": {}}),
            );
        }
        assert_eq!(times(again.as_ref(), "press F5"), None);
    }

    #[test]
    fn a_command_is_the_same_by_its_output_and_a_refusal_by_its_words() {
        let ran = |job: &str, output: &str, exit: Value| {
            json!({"content": [{"type": "text", "text": output}, {"type": "text", "text": format!("job={job}")}],
                "structuredContent": {"job": job, "status": "exited", "exit_code": exit}})
        };
        let mut again = None;
        for n in 0..5 {
            count(
                &mut again,
                "shell_run",
                "run make",
                &ran(&format!("j-{n}"), "no rule", json!(2)),
            );
        }
        assert_eq!(times(again.as_ref(), "run make"), Some(5));
        count(
            &mut again,
            "shell_run",
            "run make",
            &ran("j-6", "built", json!(0)),
        );
        assert_eq!(times(again.as_ref(), "run make"), None);
        for _ in 0..5 {
            count(
                &mut again,
                "shell_run",
                "run make",
                &ran("j-7", "", Value::Null),
            );
        }
        assert_eq!(times(again.as_ref(), "run make"), None);
        let refused = json!({"isError": true, "structuredContent": {"code": "policy_denied", "message": "no"}});
        for _ in 0..5 {
            count(&mut again, "act", "click at (1, 1)", &refused);
        }
        assert_eq!(times(again.as_ref(), "click at (1, 1)"), Some(5));
    }
}
