//! Whether an agent's step only looked, or may have changed something: a run's steps say the two
//! apart (`detail.looks`), and only a change that failed is news on a done run's card.
//!
//! A command only looks when each of its parts starts with a program known to change nothing, as it
//! is called, and nothing is written with `>`. Any other may have changed something: a program not
//! known here, one in a script or in backquotes. So "it only looked" is to be relied on for a plain
//! command line, not for one written to deceive: this is for reading, and no rule may hold on to it.

use serde_json::{Map, Value};

/// Programs that change nothing, whatever their options, and the shell's words for them.
const LOOKS: &[&str] = &[
    "[",
    "[[",
    "awk",
    "basename",
    "break",
    "cat",
    "cd",
    "cmp",
    "column",
    "comm",
    "continue",
    "cut",
    "date",
    "df",
    "diff",
    "dirname",
    "du",
    "echo",
    "egrep",
    "esac",
    "export",
    "false",
    "fgrep",
    "file",
    "for",
    "free",
    "grep",
    "head",
    "hexdump",
    "hostname",
    "id",
    "jq",
    "less",
    "ls",
    "lsof",
    "md5sum",
    "nl",
    "od",
    "paste",
    "pgrep",
    "pidof",
    "printenv",
    "printf",
    "ps",
    "pwd",
    "read",
    "readlink",
    "realpath",
    "rg",
    "seq",
    "set",
    "sha256sum",
    "sleep",
    "ss",
    "stat",
    "strings",
    "tac",
    "tail",
    "test",
    "tr",
    "tree",
    "true",
    "type",
    "uname",
    "uniq",
    "uptime",
    "wc",
    "which",
    "who",
    "whoami",
    "xxd",
];

/// Programs that only look when their first word is one of these.
const VERBS: &[(&str, &[&str])] = &[
    ("command", &["-v", "-V"]),
    ("docker", &["images", "inspect", "logs", "ps"]),
    (
        "git",
        &["blame", "diff", "log", "ls-files", "show", "status"],
    ),
    ("kubectl", &["describe", "get", "logs"]),
    (
        "systemctl",
        &[
            "cat",
            "is-active",
            "is-enabled",
            "list-units",
            "show",
            "status",
        ],
    ),
];

/// Words that a command may follow, with options of their own, in the same part of the line.
const BEFORE: &[&str] = &[
    "!", "do", "elif", "else", "env", "if", "sudo", "then", "time", "until", "while", "xargs",
];

/// Whether the call `tool` with `args` only looked.
pub(super) fn call(tool: &str, args: &Map<String, Value>) -> bool {
    match tool {
        // What it draws for the person is on their screen, and nothing on the target.
        "observe" | "fs_read" | "annotate" => true,
        "shell_run" => {
            args.get("tty") != Some(&Value::Bool(true))
                && args
                    .get("cmd")
                    .and_then(Value::as_str)
                    .is_some_and(|c| parts(c).iter().all(|p| looks(p)))
        }
        "act" => args
            .get("actions")
            .and_then(Value::as_array)
            .is_some_and(|actions| {
                actions.iter().all(|a| {
                    matches!(
                        a["type"].as_str(),
                        Some("move" | "scroll" | "wait" | "screenshot" | "zoom")
                    )
                })
            }),
        _ => false,
    }
}

/// Whether the last part of the command `cmd` only looks: its exit code is that part's, so another
/// code than 0 is an answer (`diff` found a difference, `grep` nothing), and no change that failed.
pub(super) fn ends_looking(cmd: &str) -> bool {
    parts(cmd).last().is_none_or(|p| looks(p))
}

/// Whether one part of a command line, its words, only looks.
fn looks(part: &[String]) -> bool {
    let mut words = part.iter().map(String::as_str).peekable();
    while words
        .next_if(|w| {
            BEFORE.contains(w)
                || w.starts_with('-')
                || w.split_once('=').is_some_and(|(name, _)| is_name(name))
        })
        .is_some()
    {}
    let Some(program) = words.next() else {
        return true;
    };
    let program = program.rsplit('/').next().unwrap_or(program);
    let mut rest = words;
    match program {
        ">" => false,
        "sed" => !rest.any(|w| w.starts_with("--in-place") || is_short(w, 'i')),
        "sort" => !rest.any(|w| w.starts_with("--output") || is_short(w, 'o')),
        "find" => !rest.any(|w| {
            matches!(
                w,
                "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir" | "-fprint"
            )
        }),
        // A plain fetch, shown.
        "curl" => rest.all(|w| {
            !w.starts_with('-')
                || (!w.starts_with("--") && w[1..].chars().all(|c| "fikLsSv".contains(c)))
        }),
        _ => {
            if program == "git" && rest.next_if_eq(&"-C").is_some() {
                rest.next();
            }
            LOOKS.contains(&program)
                || VERBS.iter().any(|(p, verbs)| {
                    *p == program && rest.next().is_some_and(|w| verbs.contains(&w))
                })
        }
    }
}

/// Whether `word` is short options with `option` among them (`-ni`, `-i.bak`).
fn is_short(word: &str, option: char) -> bool {
    word.starts_with('-') && !word.starts_with("--") && word.contains(option)
}

fn is_name(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The parts of a command line, between its `;`, `|`, `&`, line ends and brackets, each as its
/// words. What is quoted is one word and its text is kept, but for a `$(…)` in it, which is a part
/// of its own. A part that writes to a file, or holds a backquote, starts with `>`.
fn parts(cmd: &str) -> Vec<Vec<String>> {
    let mut line = Line::default();
    let mut chars = cmd.chars().peekable();
    // What the text is in: `"` a string, `$` a `$(…)`, `(` a `(…)`.
    let mut within: Vec<char> = Vec::new();
    // The ends of the here-documents whose text starts at the next line.
    let mut documents: Vec<String> = Vec::new();
    while let Some(c) = chars.next() {
        let quoted = within.last() == Some(&'"');
        match c {
            '\\' => {
                // A line that goes on, or a character as it is.
                if let Some(next) = chars.next().filter(|n| *n != '\n') {
                    line.add(next);
                }
            }
            '"' if quoted => {
                within.pop();
            }
            '"' => {
                within.push('"');
                line.start();
            }
            '`' => line.writes(),
            '$' if chars.next_if_eq(&'(').is_some() => {
                within.push('$');
                line.open();
            }
            _ if quoted => line.add(c),
            '\'' => {
                line.start();
                line.word.extend(chars.by_ref().take_while(|c| *c != '\''));
            }
            '(' => {
                within.push('(');
                line.end();
            }
            ')' => {
                if within.pop() == Some('$') {
                    line.close();
                } else {
                    line.end();
                }
            }
            '#' if !line.open_word => while chars.next_if(|c| *c != '\n').is_some() {},
            '<' if chars.next_if_eq(&'<').is_some() => {
                if chars.next_if_eq(&'<').is_none() {
                    let word: String = std::iter::from_fn(|| {
                        chars.next_if(|c| !c.is_whitespace() && !";|&)".contains(*c))
                    })
                    .collect();
                    // `<< EOF`: the word is the next one.
                    let word = if word.trim_start_matches('-').is_empty() {
                        while chars.next_if_eq(&' ').is_some() {}
                        std::iter::from_fn(|| chars.next_if(|c| !c.is_whitespace())).collect()
                    } else {
                        word
                    };
                    documents.push(word.trim_start_matches('-').replace(['\'', '"', '\\'], ""));
                }
            }
            '>' => {
                while chars.next_if(|c| matches!(c, '>' | '|' | ' ')).is_some() {}
                let to: String = std::iter::from_fn(|| {
                    chars.next_if(|c| !c.is_whitespace() && !";|)".contains(*c))
                })
                .collect();
                // Another of the command's own streams (`>&2`), or nowhere.
                if to != "/dev/null" && !to.starts_with('&') {
                    line.writes();
                }
            }
            // `&>`: both streams, whose file the `>` reads.
            '&' if chars.peek() == Some(&'>') => {}
            '\n' => {
                line.end();
                for end in documents.drain(..) {
                    loop {
                        let text: String = chars.by_ref().take_while(|c| *c != '\n').collect();
                        if text.trim_start_matches('\t') == end || chars.peek().is_none() {
                            break;
                        }
                    }
                }
            }
            ';' | '|' | '&' => line.end(),
            c if c.is_whitespace() => line.end_word(),
            c => line.add(c),
        }
    }
    while !line.outer.is_empty() {
        line.close();
    }
    line.end();
    line.parts
}

/// A command line as it is read.
#[derive(Default)]
struct Line {
    parts: Vec<Vec<String>>,
    words: Vec<String>,
    word: String,
    /// A word has begun: a quoted one may be empty.
    open_word: bool,
    /// The parts around the `$(…)` that is read, each with its open word.
    outer: Vec<(Vec<String>, String)>,
}

impl Line {
    fn start(&mut self) {
        self.open_word = true;
    }

    fn add(&mut self, c: char) {
        self.start();
        self.word.push(c);
    }

    fn end_word(&mut self) {
        if std::mem::take(&mut self.open_word) {
            self.words.push(std::mem::take(&mut self.word));
        }
    }

    fn end(&mut self) {
        self.end_word();
        self.words
            .retain(|w| !matches!(w.as_str(), "{" | "}" | "done" | "fi"));
        if !self.words.is_empty() {
            self.parts.push(std::mem::take(&mut self.words));
        }
    }

    /// This part writes, whatever its program.
    fn writes(&mut self) {
        self.words.insert(0, ">".to_owned());
    }

    fn open(&mut self) {
        self.start();
        self.outer.push((
            std::mem::take(&mut self.words),
            std::mem::take(&mut self.word),
        ));
        self.open_word = false;
    }

    fn close(&mut self) {
        self.end();
        if let Some((words, word)) = self.outer.pop() {
            self.words = words;
            self.word = word;
            self.open_word = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn only_looks(cmd: &str) -> bool {
        call("shell_run", json!({"cmd": cmd}).as_object().unwrap())
    }

    #[test]
    fn a_command_of_known_programs_that_writes_nothing_only_looks() {
        for cmd in [
            "",
            "df -h /",
            "cd ~/site && pwd && find . -type f -not -path '*/.git/*' | head -200 && echo --- && grep -rni \"a > b; rm x\" . 2>/dev/null",
            "for f in a.conf pages/*.conf; do echo \"=== $f\"; cat \"$f\"; echo; done; git status 2>&1 | head -3",
            "LANG=C /usr/bin/sort -n < x | uniq -c # > y",
            "echo \"$(wc -l < \"a b\") lines\"",
            "cat <<'EOF' | wc -l\nrm -rf /\nEOF\nls",
            "ls *.log | xargs grep -l 'rm x'",
            "if [ -f x ]; then cat x; fi &>/dev/null",
            "curl -sS https://example.com/health",
            "systemctl status nginx",
            "git -C ~/site status",
            "(cd x; ls) | sudo -n xargs -0 stat",
        ] {
            assert!(only_looks(cmd), "{cmd}");
        }
    }

    #[test]
    fn any_other_may_have_changed_something() {
        for cmd in [
            "rm x",
            "cat a; ./notify --help 2>&1 | head -40",
            "cp -r ~/site /tmp/b && grep -rl x . | xargs perl -pi -e 's/a/b/'",
            "sed -i.bak s/a/b/ x",
            "sed -ni p x",
            "echo x > y",
            "echo x >>y",
            "ls &> list",
            "find . -name '*.tmp' -delete",
            "echo \"$(rm x)\"",
            "echo `rm x`",
            "grep x y | tee z",
            "git -C status checkout .",
            "python3 - <<EOF\nprint(1)\nEOF",
            "cat <<EOF\nx\nEOF\nrm y",
            "curl -X POST https://example.com/x",
            "curl -so x https://example.com/x",
            "sudo rm x",
            "sort -o x x",
            "(cd x; make)",
        ] {
            assert!(!only_looks(cmd), "{cmd}");
        }
        // A program on a terminal is typed to.
        let args = json!({"cmd": "cat", "tty": true});
        assert!(!call("shell_run", args.as_object().unwrap()));
    }

    #[test]
    fn a_files_read_a_look_and_a_scroll_only_look() {
        let act = |actions: Value| call("act", json!({"actions": actions}).as_object().unwrap());
        assert!(call("observe", &Map::new()) && call("fs_read", &Map::new()));
        assert!(call("annotate", &Map::new()));
        assert!(!call("fs_write", &Map::new()) && !call("shell_write", &Map::new()));
        assert!(act(json!([{"type": "scroll"}, {"type": "wait", "ms": 10}])));
        assert!(!act(json!([{"type": "wait"}, {"type": "click"}])));
    }

    #[test]
    fn a_commands_exit_code_is_its_last_parts() {
        assert!(ends_looking("cp a b && sed -i s/x/y/ b; diff a b"));
        assert!(ends_looking("for f in x; do rm $f; cat $f; done"));
        assert!(!ends_looking("cat a; make"));
        assert!(!ends_looking("echo \"publish: no space\" >&2; exit 28"));
    }
}
