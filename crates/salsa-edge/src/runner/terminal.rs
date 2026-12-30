//! What a run's model does on an SSH host beside its plain commands: the [`TERMINAL_TOOL`], a
//! program on a terminal of the run's own (one that asks questions, a menu, an editor, a pager),
//! and the words its commands' and files' results come in.
//!
//! - **The terminal** is a tty job (`shell_run` with `tty`), one at a time: `command` starts it,
//!   `text` and `keys` go to it (`shell_write`), and each call answers its screen as text once it
//!   has stopped changing ([`settled`]). The person watches it live and takes it over as they do
//!   a desktop, and an `ask_person` while it runs gives them this terminal, with the program
//!   that asks for their password in it, rather than a shell of their own.
//! - **A prompt for a secret** ([`asks_for_secret`]) takes no text of the model's unless the
//!   person said that text in the task or a message: a real model found a passphrase in a file
//!   of notes and typed it. The refusal says to call `ask_person`.
//! - **Results in words:** a command's output comes after its exit status, a file's text alone,
//!   and what is cut out of a long one is said first and at the cut, with where the whole is. The
//!   edge's summary line (`job=… status=…`), which MCP clients get as a text item of its own,
//!   isn't there: real models took it for the output's last line, and a cut said only in the
//!   middle of 20,000 characters they didn't see at all.

use serde_json::{Map, Value, json};

use super::anthropic::{
    MAX_TEXT, SHELL_TIMEOUT_MS, Session, acted_text, acting, call_id, screen_text,
};
use super::{Broken, Link};

/// The tool that runs a program on a terminal and types to it.
pub(crate) const TERMINAL_TOOL: &str = "terminal";
/// Its terminal's size.
const SIZE: (u32, u32) = (120, 40);
/// How long the screen must stay as it is to be answered, and the longest it may keep changing.
const QUIET_MS: u64 = 600;
const MOST_MS: u64 = 6_000;
/// The longest `wait_seconds`.
const MAX_WAIT_S: u64 = 60;
/// The most keys of one call.
const MAX_KEYS: usize = 64;

const ABOUT: &str = "Run a program that needs a terminal, and type to it: one that asks questions \
     (yes or no, a choice), draws on the whole screen (a menu, an editor, a pager), or keeps a \
     prompt of its own. Start it with command; then send text and keys (text first) in later \
     calls, with no command. Each call returns the terminal's screen as text once it stops \
     changing, or after wait_seconds if you want it to wait for something: a call with neither \
     text nor keys only looks. One program at a time: end it (its own way out, or ctrl+c) before \
     you start another. What it asks about the task you were given is yours to answer. For a plain \
     command use shell. When it asks for a password or a code, call \
     ask_person: they get this terminal, type it there and hand it back.";

pub(super) fn terminal_tool() -> Value {
    json!({
        "name": TERMINAL_TOOL,
        "description": ABOUT,
        "input_schema": {"type": "object", "properties": {
            "command": {"type": "string", "description": "The program to start, with /bin/sh -c, in the account's home."},
            "text": {"type": "string", "description": "Text to type, as it is: end it with the key enter, in keys, to send a line."},
            "keys": {"type": "array", "maxItems": MAX_KEYS, "items": {"type": "string"}, "description": "Keys to press after text, in order: enter, tab, space, escape, backspace, delete, up, down, left, right, home, end, pageup, pagedown, f1 to f12, a character, or ctrl+ or alt+ and a character."},
            "wait_seconds": {"type": "integer", "minimum": 0, "maximum": MAX_WAIT_S, "description": "The longest to wait for the screen to change before looking, for a program that works on something."},
        }},
    })
}

/// A key's bytes, as an xterm sends them; `app` when the program reads the arrows' application
/// form (a full-screen one: curses knows no other, and those that draw no screen of their own
/// know the plain one).
fn key_bytes(key: &str, app: bool) -> Option<String> {
    let name = super::keys::salsa_key(key).to_lowercase();
    let arrow = |c: char| format!("\u{1b}{}{c}", if app { 'O' } else { '[' });
    let f = |n: &str| format!("\u{1b}{n}");
    Some(match name.as_str() {
        "enter" | "return" => "\r".into(),
        "tab" => "\t".into(),
        "shift+tab" => f("[Z"),
        "space" => " ".into(),
        "escape" | "esc" => "\u{1b}".into(),
        "backspace" => "\u{7f}".into(),
        "delete" => f("[3~"),
        "insert" => f("[2~"),
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "home" => arrow('H'),
        "end" => arrow('F'),
        "pageup" | "page_up" => f("[5~"),
        "pagedown" | "page_down" => f("[6~"),
        "f1" => f("OP"),
        "f2" => f("OQ"),
        "f3" => f("OR"),
        "f4" => f("OS"),
        "f5" => f("[15~"),
        "f6" => f("[17~"),
        "f7" => f("[18~"),
        "f8" => f("[19~"),
        "f9" => f("[20~"),
        "f10" => f("[21~"),
        "f11" => f("[23~"),
        "f12" => f("[24~"),
        _ => {
            if key.chars().count() == 1 {
                return Some(key.to_owned());
            }
            if let Some(c) = name.strip_prefix("ctrl+").and_then(one) {
                return match c {
                    'a'..='z' | '[' | '\\' | ']' | '^' | '_' | '@' => {
                        Some(char::from(c.to_ascii_uppercase() as u8 & 0x1f).to_string())
                    }
                    ' ' => Some("\0".into()),
                    _ => None,
                };
            }
            let c = key
                .split_once('+')
                .filter(|(m, _)| m.eq_ignore_ascii_case("alt"))
                .and_then(|(_, c)| one(c))?;
            return Some(format!("\u{1b}{c}"));
        }
    })
}

/// What was typed, for the person's steps: its text quoted, its keys by name.
pub(crate) fn typed(chars: &str) -> String {
    const NAMED: [(&str, &str); 27] = [
        ("\u{1b}[Z", "shift+tab"),
        ("\u{1b}[3~", "delete"),
        ("\u{1b}[2~", "insert"),
        ("\u{1b}[5~", "pageup"),
        ("\u{1b}[6~", "pagedown"),
        ("\u{1b}[15~", "f5"),
        ("\u{1b}[17~", "f6"),
        ("\u{1b}[18~", "f7"),
        ("\u{1b}[19~", "f8"),
        ("\u{1b}[20~", "f9"),
        ("\u{1b}[21~", "f10"),
        ("\u{1b}[23~", "f11"),
        ("\u{1b}[24~", "f12"),
        ("\u{1b}OP", "f1"),
        ("\u{1b}OQ", "f2"),
        ("\u{1b}OR", "f3"),
        ("\u{1b}OS", "f4"),
        ("\u{1b}[A", "up"),
        ("\u{1b}[B", "down"),
        ("\u{1b}[C", "right"),
        ("\u{1b}[D", "left"),
        ("\u{1b}[H", "home"),
        ("\u{1b}[F", "end"),
        ("\u{1b}", "escape"),
        ("\r", "enter"),
        ("\t", "tab"),
        ("\u{7f}", "backspace"),
    ];
    // An arrow's application form reads as its plain one.
    let mut rest = chars.to_owned();
    for c in ["A", "B", "C", "D", "H", "F"] {
        rest = rest.replace(&format!("\u{1b}O{c}"), &format!("\u{1b}[{c}"));
    }
    let mut rest = rest.as_str();
    let (mut out, mut text): (Vec<String>, String) = (Vec::new(), String::new());
    let put = |text: &mut String, out: &mut Vec<String>| {
        if !text.is_empty() {
            out.push(format!("“{}”", std::mem::take(text)));
        }
    };
    while let Some(c) = rest.chars().next() {
        let named = NAMED.iter().find(|(bytes, _)| rest.starts_with(bytes));
        let (name, len) = match named {
            Some((bytes, name)) => ((*name).to_owned(), bytes.len()),
            None if c.is_ascii_control() => {
                let letter = char::from(c as u8 | 0x40).to_ascii_lowercase();
                (format!("ctrl+{letter}"), 1)
            }
            None => {
                text.push(c);
                rest = &rest[c.len_utf8()..];
                continue;
            }
        };
        put(&mut text, &mut out);
        match out.last_mut() {
            // The same key again: said once, with how many times.
            Some(last) if *last == name => *last = format!("{name} ×2"),
            Some(last) if last.starts_with(&format!("{name} ×")) => {
                let n: usize = last[name.len() + " ×".len()..].parse().unwrap_or(1);
                *last = format!("{name} ×{}", n + 1);
            }
            _ => out.push(name),
        }
        rest = &rest[len..];
    }
    put(&mut text, &mut out);
    out.join(", ")
}

fn one(s: &str) -> Option<char> {
    let mut chars = s.chars();
    chars.next().filter(|_| chars.next().is_none())
}

/// What a call types, as the writes it takes: an escape ends its write, since a program that
/// reads more right after it takes the two for one key.
fn writes(input: &Map<String, Value>, app: bool) -> Result<Vec<String>, String> {
    let mut out = vec![
        input
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    ];
    let keys: Vec<&str> = match input.get("keys") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(key)) => vec![key],
        Some(Value::Array(keys)) => keys.iter().map(|k| k.as_str().unwrap_or("")).collect(),
        Some(_) => return Err("keys must be a list of key names".into()),
    };
    if keys.len() > MAX_KEYS {
        return Err(format!(
            "keys has {}: at most {MAX_KEYS} a call",
            keys.len()
        ));
    }
    for key in keys {
        let bytes = key_bytes(key, app)
            .ok_or_else(|| format!("Nothing was typed: there is no key {key:?} here"))?;
        let ends = bytes == "\u{1b}";
        if let Some(last) = out.last_mut() {
            last.push_str(&bytes);
        }
        if ends {
            out.push(String::new());
        }
    }
    out.retain(|w| !w.is_empty());
    Ok(out)
}

/// Whether a line asks for a secret: a password, a passphrase, a PIN, a code of a second factor;
/// `line` is the terminal's, up to its cursor.
pub(super) fn asks_for_secret(line: &str) -> bool {
    let line = line.trim_end();
    let words = line.to_lowercase();
    let ends = line.ends_with([':', '?', '>']);
    let names = [
        "password",
        "passphrase",
        "passcode",
        "verification code",
        "one-time code",
        "authentication code",
        "security code",
        "otp",
        "pin",
        "token",
        "secret",
    ];
    ends && names.iter().any(|name| {
        words.match_indices(name).any(|(at, _)| {
            let apart = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            apart(words[..at].chars().next_back()) && apart(words[at + name.len()..].chars().next())
        })
    })
}

/// Whether the program in the terminal `job` waits for a secret now.
pub(super) async fn waits_for_secret(
    link: &mut Link,
    session: &Session,
    job: &str,
) -> Result<bool, Broken> {
    let seen = look(link, session, job, 0).await?;
    Ok(seen.is_ok_and(|s| s.running && asks_for_secret(&s.at_cursor())))
}

/// Whether the person said `text` themselves, in the task or a message: the text blocks of the
/// conversation's user messages, which its tools' results aren't. A piece of a word of theirs isn't
/// what they said: a password typed a letter a call would pass, each letter somewhere in the task.
fn person_said(messages: &[Value], text: &str) -> bool {
    let apart = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    messages
        .iter()
        .filter(|m| m["role"] == "user")
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .any(|said| {
            said.match_indices(text).any(|(at, _)| {
                apart(said[..at].chars().next_back())
                    && apart(said[at + text.len()..].chars().next())
            })
        })
}

const SECRET_NOT_TYPED: &str = "Not typed: the program asks for a password or a code, and the \
     person hasn't given you this one for it. Something you found in a file or on a screen isn't \
     yours to use. Call ask_person: they get this terminal, type it themselves and hand it back.";

/// The terminal's screen as a call answers it.
struct Seen {
    /// Its program runs (or waits for a place to).
    running: bool,
    sc: Map<String, Value>,
}

impl Seen {
    /// The line the cursor is on, up to it.
    fn at_cursor(&self) -> String {
        let at = |k: &str| {
            self.sc
                .get("screen")
                .and_then(|s| s.pointer(&format!("/cursor/{k}")))
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize
        };
        self.sc
            .get("screen")
            .and_then(|s| s.pointer(&format!("/lines/{}", at("row"))))
            .and_then(Value::as_str)
            .map(|l| l.chars().take(at("col")).collect())
            .unwrap_or_default()
    }

    fn full_screen(&self) -> bool {
        self.sc
            .get("screen")
            .and_then(|s| s.get("alt_screen"))
            .and_then(Value::as_bool)
            == Some(true)
    }

    /// The screen in words, for the model.
    fn words(&self) -> String {
        let screen = screen_text(&self.sc);
        let hidden = withheld_words(&self.sc);
        let what = if self.running {
            "The program runs. The terminal's screen".to_owned()
        } else {
            format!("The program ended: {}. Its last screen", ended(&self.sc))
        };
        if screen.is_empty() {
            format!("{what} is empty.{hidden}")
        } else {
            format!("{what}:{hidden}\n{screen}")
        }
    }
}

/// What a login's or a code's request keeps from the agent of a terminal the person held: said,
/// or it takes the screen for all there was.
pub(super) fn withheld_words(sc: &Map<String, Value>) -> &'static str {
    let some = sc
        .get("withheld")
        .and_then(Value::as_array)
        .is_some_and(|w| !w.is_empty());
    if some {
        " (What it showed while the person held it for your login or 2fa request is kept from you, \
         since it may show what they typed. If you need something it said, look for it another way \
         or ask them in words; an answer, not a secret, shows when you ask with the kind other.)"
    } else {
        ""
    }
}

/// How a job ended, in words.
fn ended(sc: &Map<String, Value>) -> String {
    if sc.get("timed_out").and_then(Value::as_bool) == Some(true) {
        return format!(
            "Salsa stopped it after {} minutes, the longest a command may run",
            SHELL_TIMEOUT_MS / 60_000
        );
    }
    match sc.get("exit_code").and_then(Value::as_i64) {
        Some(code) => format!("exit status {code}"),
        None => "Salsa lost it, and doesn't know how it ended".into(),
    }
}

/// Reads the terminal's screen now, waiting up to `ms` for its program's end; or why it couldn't.
async fn look(
    link: &mut Link,
    session: &Session,
    job: &str,
    ms: u64,
) -> Result<Result<Seen, String>, Broken> {
    let out = link
        .call(
            "wait_event",
            session.args(json!({"job": job, "view": "screen", "timeout_ms": ms})),
        )
        .await?;
    if out.is_error {
        return Ok(Err(format!(
            "Salsa couldn't read the terminal: {}: {}",
            out.code(),
            out.message()
        )));
    }
    let running = matches!(
        out.sc.get("status").and_then(Value::as_str),
        Some("running" | "queued")
    );
    Ok(Ok(Seen {
        running,
        sc: out.sc,
    }))
}

/// The screen once it has stopped changing, or its program has ended: with `wait_ms`, a change
/// from `before` is waited for first, that long at most.
async fn settled(
    link: &mut Link,
    session: &Session,
    job: &str,
    before: Option<String>,
    wait_ms: u64,
) -> Result<Result<Seen, String>, Broken> {
    let (mut waited, mut changing) = (0, 0);
    let mut last = before;
    let mut came = wait_ms == 0;
    loop {
        let seen = match look(link, session, job, QUIET_MS).await? {
            Ok(seen) => seen,
            Err(why) => return Ok(Err(why)),
        };
        let now = screen_text(&seen.sc);
        let same = last.as_deref() == Some(now.as_str());
        came |= !same;
        waited += QUIET_MS;
        if came {
            changing += QUIET_MS;
        }
        if !seen.running || (same && came) || changing >= MOST_MS || (!came && waited >= wait_ms) {
            return Ok(Ok(seen));
        }
        last = Some(now);
    }
}

/// Carries out a [`TERMINAL_TOOL`] call: what the model hears, and whether it is an error.
pub(super) async fn terminal(
    link: &mut Link,
    session: &mut Session,
    input: &Map<String, Value>,
    id: &str,
    messages: &[Value],
) -> Result<(String, bool), Broken> {
    let command = input
        .get("command")
        .and_then(Value::as_str)
        .filter(|c| !c.trim().is_empty());
    let wait_ms = input
        .get("wait_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(MAX_WAIT_S)
        * 1000;
    // The terminal open now, as it is: nothing is typed on a screen that isn't there.
    let mut open = None;
    if let Some(job) = session.program.clone() {
        match look(link, session, &job, 0).await? {
            Ok(seen) if seen.running => open = Some((job, seen)),
            Ok(seen) if command.is_none() => {
                session.program = None;
                return Ok((seen.words(), false));
            }
            Ok(_) => session.program = None,
            Err(why) if command.is_none() => return Ok((why, true)),
            Err(_) => session.program = None,
        }
    }
    let types = ["text", "keys"].iter().any(|k| match input.get(*k) {
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        _ => false,
    });
    let (job, seen) = match (command, open) {
        (Some(_), Some((_, seen))) => {
            return Ok((
                format!(
                    "Not started: the program you started before still runs in the terminal. End it \
                     first (its own way out, or the key ctrl+c). {}",
                    seen.words()
                ),
                true,
            ));
        }
        (None, None) => {
            return Ok((
                "No program runs in the terminal: start one with command.".into(),
                true,
            ));
        }
        (None, Some(open)) => open,
        (Some(command), None) => {
            let args = session.args(json!({
                "cmd": command,
                "tty": true,
                "cols": SIZE.0,
                "rows": SIZE.1,
                "yield_ms": 0,
                "call_id": call_id(id),
            }));
            let out = match acted_text(acting(link, session, "shell_run", &[id], args).await?) {
                Ok(out) => out,
                Err(said) => return Ok(said),
            };
            let job = out.sc.get("job").and_then(Value::as_str);
            let (false, Some(job)) = (out.is_error, job) else {
                return Ok((format!("{}: {}", out.code(), out.message()), true));
            };
            let job = job.to_owned();
            session.program = Some(job.clone());
            // It draws its first screen, and is ready for what is typed to it.
            let wait_ms = if types { 0 } else { wait_ms };
            let before = (wait_ms > 0).then(String::new);
            match settled(link, session, &job, before, wait_ms).await? {
                Ok(seen) if types && seen.running => (job, seen),
                Ok(seen) => return Ok((seen.words(), false)),
                Err(why) => return Ok((why, true)),
            }
        }
    };
    let text = input
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // A secret typed a character at a time, as keys, is typed all the same.
    let spelled = input
        .get("keys")
        .and_then(Value::as_array)
        .is_some_and(|keys| {
            keys.iter()
                .any(|k| k.as_str().and_then(one).is_some_and(|c| c != ' '))
        });
    if asks_for_secret(&seen.at_cursor())
        && (spelled || !text.trim().is_empty() && !person_said(messages, text.trim()))
    {
        return Ok((SECRET_NOT_TYPED.into(), true));
    }
    let writes = match writes(input, seen.full_screen()) {
        Ok(writes) => writes,
        Err(why) => return Ok((why, true)),
    };
    for (n, chars) in writes.iter().enumerate() {
        let args = session.args(json!({
            "job": job,
            "chars": chars,
            "yield_ms": 0,
            "call_id": call_id(&format!("{id}:{n}")),
        }));
        // Its program's start, or what it typed before, is part of the call that ran.
        let ids: &[&str] = if n == 0 && command.is_none() {
            &[id]
        } else {
            &[]
        };
        let out = match acted_text(acting(link, session, "shell_write", ids, args).await?) {
            Ok(out) => out,
            Err(said) => return Ok(said),
        };
        if out.is_error {
            return Ok((format!("{}: {}", out.code(), out.message()), true));
        }
        if n + 1 < writes.len() {
            let _ = look(link, session, &job, 100).await?;
        }
    }
    // Typed, a change may still be on its way: the first look after it isn't compared.
    let before = (writes.is_empty() || wait_ms > 0).then(|| screen_text(&seen.sc));
    Ok(match settled(link, session, &job, before, wait_ms).await? {
        Ok(seen) => {
            if !seen.running {
                session.program = None;
            }
            (seen.words(), false)
        }
        Err(why) => (why, true),
    })
}

/// A long text's head and tail, with what lies between left out: said at the cut. `None` when it
/// is short enough whole.
fn cut(text: &str) -> Option<(String, usize)> {
    let n = text.chars().count();
    if n <= MAX_TEXT {
        return None;
    }
    let head: String = text.chars().take(MAX_TEXT / 2).collect();
    let tail: String = text.chars().skip(n - MAX_TEXT / 2).collect();
    let left = n - MAX_TEXT;
    Some((
        format!("{head}\n[Salsa: {left} characters left out here]\n{tail}"),
        left,
    ))
}

/// A command's result, for the model: how it ended, then its output, cut when it is long. A cut is
/// said again after the output, with what to do about it: said only before 20 kB of it, models took
/// the part for the whole and edited the first thing like what they looked for.
pub(super) fn command_words(sc: &Map<String, Value>) -> String {
    let s = |k: &str| sc.get(k).and_then(Value::as_str).unwrap_or_default();
    let mut how = ended(sc);
    if let Some(first) = how.get(..1) {
        how = format!("{}{}", first.to_uppercase(), &how[1..]);
    }
    let left = sc.get("omitted").filter(|o| !o.is_null()).map(|o| {
        let at = |k: &str| o.get(k).and_then(Value::as_u64).unwrap_or(0);
        at("to").saturating_sub(at("from"))
    });
    match left {
        None if s("head").is_empty() && s("tail").is_empty() => format!("{how}, no output."),
        None => format!("{how}. Output:\n{}{}", s("head"), s("tail")),
        Some(left) => format!(
            "{how}. The output is long: you get its start and its end, and the {left} bytes between \
             are left out.\n{}\n[Salsa: {left} bytes left out here]\n{}\n[Salsa: this was only the \
             output's start and its end. The {left} bytes left out between them may hold what you look \
             for, or another of the same name: search the whole with grep -n in ~/.salsa/jobs/{}/out \
             before you act on it, rather than run the command again.]",
            s("head").trim_end_matches('\n'),
            s("tail").trim_end_matches('\n'),
            s("job"),
        ),
    }
}

/// What the answer to a search through many files ([`searches`]) ends with: what it can't have found. A
/// real model put a new key in place of a leaked one in six files of eight, searched for the old one,
/// and took no line for proof; the other two held it over two lines and in base64.
pub(super) const SEARCH_NOTE: &str = "[Salsa: a search finds only what is written as its pattern \
     says, whole on one line. The same thing split over two lines, encoded (base64, %2D) or written \
     another way isn't found, nor is a file it couldn't read.]";

/// Whether a shell command searches through many files for a text: a recursive grep, or one that
/// find or xargs gives its files, or a program that searches a directory by itself.
pub(super) fn searches(command: &str) -> bool {
    let words = |part: &str| -> Vec<String> {
        part.split_whitespace()
            .map(|w| {
                w.trim_matches(['(', ')', '{', '}', '`', '"', '\'', '$'])
                    .to_owned()
            })
            .collect()
    };
    let is_grep = |w: &str| matches!(w.rsplit('/').next(), Some("grep" | "egrep" | "fgrep"));
    let recursive = |w: &str| {
        matches!(w, "--recursive" | "--dereference-recursive")
            || w.starts_with('-') && !w.starts_with("--") && w.contains(['r', 'R'])
    };
    command.split(['|', ';', '&', '\n', '(', '`']).any(|part| {
        let words = words(part);
        let Some(at) = words.iter().position(|w| is_grep(w)) else {
            let first = words.iter().find(|w| !w.contains('='));
            return first.is_some_and(|w| matches!(w.as_str(), "rg" | "ag" | "ack"));
        };
        words[..at]
            .iter()
            .any(|w| matches!(w.as_str(), "git" | "find" | "xargs"))
            || words[at + 1..]
                .iter()
                .take_while(|w| *w != "--")
                .any(|w| recursive(w))
    })
}

/// A read file, for the model: its text alone when it is whole.
pub(super) fn file_words(path: &str, sc: &Map<String, Value>) -> String {
    let n = |k: &str| sc.get(k).and_then(Value::as_u64).unwrap_or(0);
    let content = sc
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if sc.get("encoding").and_then(Value::as_str) == Some("base64") {
        return format!(
            "{path} isn't text: {} bytes. Look at it with shell (file, od).",
            n("size")
        );
    }
    if content.is_empty() {
        return format!("{path} is empty.");
    }
    let beyond = n("size").saturating_sub(n("next_offset"));
    match (cut(content), beyond) {
        (None, 0) => content.to_owned(),
        (cut, _) => format!(
            "{path} is long ({} bytes): you get a part, and the rest is left out where it says so.\n{}{}\n\
             [Salsa: this was only a part of {path}. What is left out may hold what you look for, or \
             another of the same name: search the whole with shell (grep -n, sed -n '200,400p') \
             before you act on it, and change it with shell too: write_file would replace the whole \
             file.]",
            n("size"),
            cut.map_or_else(|| content.to_owned(), |(text, _)| text),
            if beyond > 0 {
                format!("\n[Salsa: {beyond} bytes more, left out here]")
            } else {
                String::new()
            }
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn a_search_through_files_is_known_and_another_command_isn_t() {
        for yes in [
            "grep -rn \"key\" .",
            "cd ~/shop && grep -rl old . | xargs sed -i 's/old/new/g'; echo done",
            "x=$(grep -R old /etc)",
            "/usr/bin/grep --recursive old .",
            "find . -type f | xargs grep -l old",
            "find . -name '*.ini' -exec grep -n old {} +",
            "git grep old",
            "LC_ALL=C rg old",
        ] {
            assert!(searches(yes), "{yes}");
        }
        for no in [
            "grep -n ERROR ledger.log | tail",
            "ps aux | grep reader",
            "ls -R",
            "sort -r names | grep a",
            "cat rg",
            "",
        ] {
            assert!(!searches(no), "{no}");
        }
    }

    #[test]
    fn keys_are_an_xterm_s() {
        assert_eq!(key_bytes("Enter", false).unwrap(), "\r");
        assert_eq!(key_bytes("Down", false).unwrap(), "\u{1b}[B");
        assert_eq!(key_bytes("ArrowDown", true).unwrap(), "\u{1b}OB");
        assert_eq!(key_bytes("F2", true).unwrap(), "\u{1b}OQ");
        assert_eq!(key_bytes("ctrl+c", false).unwrap(), "\u{3}");
        assert_eq!(key_bytes("Ctrl+X", false).unwrap(), "\u{18}");
        assert_eq!(key_bytes("ctrl+[", false).unwrap(), "\u{1b}");
        assert_eq!(key_bytes("alt+B", false).unwrap(), "\u{1b}B");
        assert_eq!(key_bytes("Y", false).unwrap(), "Y");
        assert_eq!(key_bytes("+", false).unwrap(), "+");
        for none in ["", "hyper", "ctrl+enter", "yes", "ctrl+é"] {
            assert_eq!(key_bytes(none, false), None, "{none}");
        }
        // Text, then keys, in one write; an escape ends its own.
        let typed = |v: Value| writes(&map(v), false);
        assert_eq!(
            typed(json!({"text": "2", "keys": ["enter"]})).unwrap(),
            ["2\r"]
        );
        assert_eq!(
            typed(json!({"keys": ["escape", ":", "q", "enter"]})).unwrap(),
            ["\u{1b}", ":q\r"]
        );
        assert!(typed(json!({})).unwrap().is_empty());
        assert!(
            typed(json!({"text": "x", "keys": ["enter", "hyper"]}))
                .unwrap_err()
                .starts_with("Nothing was typed")
        );
    }

    #[test]
    fn what_was_typed_is_said_in_words() {
        assert_eq!(typed("4.2.0\r"), "“4.2.0”, enter");
        assert_eq!(
            typed("\u{1b}OB\u{1b}OB\u{1b}[B \u{1b}OQ"),
            "down ×3, “ ”, f2"
        );
        assert_eq!(typed("\u{3}"), "ctrl+c");
        assert_eq!(typed("\u{1b}"), "escape");
    }

    #[test]
    fn a_prompt_for_a_secret_is_known_by_its_words() {
        for yes in [
            "[sudo] password for alice: ",
            "Password:",
            "Enter passphrase for key '/home/alice/.ssh/id_ed25519': ",
            "Verification code: ",
            "PIN? ",
            "alice@web-1's password:",
        ] {
            assert!(asks_for_secret(yes), "{yes}");
        }
        for no in [
            "Type the version to publish it to beta: ",
            "Spinning: ",
            "The password was changed.",
            "$ passwd",
            "Shipping code: ",
            "",
        ] {
            assert!(!asks_for_secret(no), "{no}");
        }
    }

    /// Only the person's own words give a secret: the same text in a tool's result doesn't.
    #[test]
    fn a_secret_is_the_person_s_to_give() {
        let messages = [
            json!({"role": "user", "content": [{"type": "text", "text": "Unlock it: the passphrase is Lager-77."}]}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "Found Harbour-88."}]}),
            json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t",
                "content": [{"type": "text", "text": "- vault passphrase: Harbour-88"}]}]}),
        ];
        assert!(person_said(&messages, "Lager-77"));
        assert!(!person_said(&messages, "Harbour-88"));
        // Nor does a piece of a word they said.
        for piece in ["H", "a", "r", "8", "7", "ager-77"] {
            assert!(!person_said(&messages, piece), "{piece}");
        }
    }

    #[test]
    fn a_command_s_result_says_how_it_ended_first_and_a_cut_where_the_whole_is() {
        let job = |v: Value| {
            let mut sc = map(
                json!({"job": "j-1", "status": "exited", "exit_code": 0, "timed_out": false,
                "head": "", "tail": "", "omitted": null}),
            );
            sc.extend(map(v));
            command_words(&sc)
        };
        assert_eq!(job(json!({})), "Exit status 0, no output.");
        assert_eq!(
            job(json!({"head": "a\n", "exit_code": 2})),
            "Exit status 2. Output:\na\n"
        );
        assert!(
            job(json!({"timed_out": true, "exit_code": 143}))
                .starts_with("Salsa stopped it after 10 minutes")
        );
        let long = job(json!({"head": "a\n", "tail": "z\n", "omitted": {"from": 10, "to": 110}}));
        assert!(
            long.contains("the 100 bytes between are left out"),
            "{long}"
        );
        assert!(long.contains("~/.salsa/jobs/j-1/out"), "{long}");
        assert!(
            long.contains("a\n[Salsa: 100 bytes left out here]\nz\n[Salsa: this was only"),
            "{long}"
        );
        assert!(
            long.ends_with("rather than run the command again.]"),
            "{long}"
        );
        // What MCP's clients get after the output isn't there.
        assert!(!long.contains("exit_code="));
    }

    #[test]
    fn a_file_is_its_text_alone_and_a_cut_is_said_first_and_last() {
        let file = |content: &str, size: u64, read: u64| {
            file_words(
                "/etc/x",
                &map(
                    json!({"content": content, "size": size, "next_offset": read, "encoding": "utf-8"}),
                ),
            )
        };
        assert_eq!(file("one\ntwo\n", 8, 8), "one\ntwo\n");
        assert_eq!(file("", 0, 0), "/etc/x is empty.");
        let long = "é".repeat(MAX_TEXT + 5);
        let said = file(&long, long.len() as u64, long.len() as u64);
        assert!(said.starts_with("/etc/x is long ("), "{}", &said[..200]);
        assert!(said.contains("\n[Salsa: 5 characters left out here]\n"));
        let part = file("ab", 10, 2);
        assert!(
            part.contains("\nab\n[Salsa: 8 bytes more, left out here]\n[Salsa: this was only a part of /etc/x."),
            "{part}"
        );
        let bytes =
            map(json!({"content": "AAEC", "size": 3, "next_offset": 3, "encoding": "base64"}));
        assert!(file_words("/etc/x", &bytes).starts_with("/etc/x isn't text: 3 bytes."));
    }

    #[test]
    fn a_screen_says_whether_its_program_runs_and_what_is_kept_from_it() {
        let sc = |v: Value| {
            let mut sc = map(
                json!({"status": "running", "exit_code": null, "timed_out": false, "withheld": [],
                "screen": {"cursor": {"row": 1, "col": 10}, "alt_screen": false, "lines": ["Sign in", "Password: ", ""]}}),
            );
            sc.extend(map(v));
            sc
        };
        let seen = Seen {
            running: true,
            sc: sc(json!({})),
        };
        assert_eq!(
            seen.words(),
            "The program runs. The terminal's screen:\nSign in\nPassword:"
        );
        assert!(asks_for_secret(&seen.at_cursor()));
        let held = Seen {
            running: true,
            sc: sc(json!({"withheld": [{"from": 3, "to": 9}]})),
        };
        assert!(held.words().contains("is kept from you"));
        let done = Seen {
            running: false,
            sc: sc(json!({"exit_code": 0})),
        };
        assert!(
            done.words()
                .starts_with("The program ended: exit status 0. Its last screen:\n")
        );
    }
}
