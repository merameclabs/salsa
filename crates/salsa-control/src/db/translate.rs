//! A statement written for SQLite, as Postgres takes it. The modules write one dialect, SQLite's,
//! kept to what both stores mean alike; this spells the rest:
//!
//! - `?1` is `$1` (and a bare `?` the next number).
//! - `INSERT OR IGNORE` ends `ON CONFLICT DO NOTHING`. (`INSERT OR REPLACE` is refused: write the
//!   `ON CONFLICT (…) DO UPDATE` both stores take.)
//! - `user`, a column of `targets` and a reserved word of Postgres, is `"user"`.
//! - `INTEGER` is `BIGINT` and `BLOB` is `BYTEA` (in a `CAST`, in a test's table), `x'00ff'` is a
//!   `bytea`, and SQLite's null-safe `a IS b` is `IS NOT DISTINCT FROM`.
//! - `LIKE` is `ILIKE` (SQLite's takes ASCII letters of either case as the same), and a `LIMIT ?1`
//!   that is negative is no limit, as SQLite reads it.
//! - The functions of [`rewrite_call`]: `json_extract`, `json_group_array`, `group_concat`, `hex`,
//!   `unhex`, `zeroblob`, `ifnull`, and `max` and `min` of several values.
//!
//! What it can't spell it refuses, by name (a `PRAGMA`, a JSON path that isn't a literal).
//! Everything else goes through as written, and Postgres says what it won't take: every test of
//! a store module runs on both stores, so a statement only SQLite takes fails there.

/// A statement for Postgres.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Translated {
    pub sql: String,
    /// Whether it may change the store: all but a `SELECT` or `VALUES` (or a `WITH` that names no
    /// `INSERT`, `UPDATE` or `DELETE`).
    pub write: bool,
    /// The parameters it takes, by number from 1: whether the statement reads each. SQLite takes
    /// a value for a number the statement skips; Postgres must be told a type for one.
    pub params: Vec<bool>,
}

/// `sql` (one statement, or several split by `;`) for Postgres.
pub(super) fn translate(sql: &str) -> Result<Translated, String> {
    let mut out = String::with_capacity(sql.len() + 16);
    let mut write = false;
    let mut next_param = 0;
    let mut read = Vec::new();
    for statement in split_statements(sql) {
        let tokens = tokenize(statement);
        let first = tokens.iter().find_map(|t| match t {
            Token::Word(w) => Some(w.to_ascii_uppercase()),
            _ => None,
        });
        let Some(first) = first else {
            continue;
        };
        let words = |names: &[&str]| {
            tokens.iter().any(
                |t| matches!(t, Token::Word(w) if names.iter().any(|n| w.eq_ignore_ascii_case(n))),
            )
        };
        write |= match first.as_str() {
            "SELECT" | "VALUES" => false,
            "WITH" => words(&["INSERT", "UPDATE", "DELETE"]),
            "PRAGMA" => return Err(format!("a PRAGMA is SQLite's alone: {}", statement.trim())),
            _ => true,
        };
        let mut tokens = tokens;
        let mut ignore = false;
        if first == "INSERT" {
            let mut heads = tokens.iter().enumerate().filter_map(|(i, t)| match t {
                Token::Word(w) => Some((i, w.to_ascii_uppercase())),
                _ => None,
            });
            let _insert = heads.next();
            if let (Some((or, a)), Some((what, b))) = (heads.next(), heads.next())
                && a == "OR"
            {
                match b.as_str() {
                    "IGNORE" => {
                        ignore = true;
                        // With the white space after it: `INSERT OR IGNORE INTO` is `INSERT INTO`.
                        let end = next_code(&tokens, what + 1);
                        tokens.drain(or..end);
                    }
                    other => {
                        return Err(format!(
                            "INSERT OR {other} is SQLite's alone: write ON CONFLICT (…) DO UPDATE"
                        ));
                    }
                }
            }
        }
        let mut body = String::new();
        let mut params = Params {
            next: next_param,
            read: std::mem::take(&mut read),
        };
        emit(&tokens, &mut body, &mut params)?;
        next_param = params.next;
        read = params.read;
        let body = body.trim();
        if ignore {
            // Before a RETURNING, which ends the statement.
            let at = top_level_word(body, "RETURNING").unwrap_or(body.len());
            out.push_str(body[..at].trim_end());
            out.push_str(" ON CONFLICT DO NOTHING");
            if at < body.len() {
                out.push(' ');
                out.push_str(&body[at..]);
            }
        } else {
            out.push_str(body);
        }
        out.push_str(";\n");
    }
    // One statement goes as one (the extended protocol takes no `;`-separated list).
    let trimmed = out.trim_end().trim_end_matches(';').trim_end();
    let sql = if split_statements(trimmed).count() <= 1 {
        trimmed.to_owned()
    } else {
        out
    };
    Ok(Translated {
        sql,
        write,
        params: read,
    })
}

/// The parameters met so far: the highest number, and which numbers.
struct Params {
    next: u32,
    read: Vec<bool>,
}

impl Params {
    /// The number of the parameter `?N` (or of a bare `?`, the next), noted as read.
    fn number(&mut self, n: Option<u32>) -> u32 {
        let n = n.unwrap_or(self.next + 1).max(1);
        self.next = self.next.max(n);
        if self.read.len() < n as usize {
            self.read.resize(n as usize, false);
        }
        self.read[n as usize - 1] = true;
        n
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token<'a> {
    /// An identifier or a keyword.
    Word(&'a str),
    /// `?` or `?N`.
    Param(Option<u32>),
    /// A string literal, a quoted identifier or a comment, as written.
    Quoted(&'a str),
    /// `x'…'`: the hex digits.
    Hex(&'a str),
    /// Anything else, a character at a time (white space as runs).
    Other(&'a str),
}

fn tokenize(sql: &str) -> Vec<Token<'_>> {
    let bytes = sql.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        let start = i;
        match c {
            b'\'' | b'"' => {
                i = quoted_end(bytes, i);
                tokens.push(Token::Quoted(&sql[start..i]));
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                tokens.push(Token::Quoted(&sql[start..i]));
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = sql[i + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |n| i + 2 + n + 2);
                tokens.push(Token::Quoted(&sql[start..i]));
            }
            b'?' => {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                tokens.push(Token::Param(sql[start + 1..i].parse().ok()));
            }
            b'x' | b'X' if bytes.get(i + 1) == Some(&b'\'') => {
                i = quoted_end(bytes, i + 1);
                tokens.push(Token::Hex(&sql[start + 2..i - 1]));
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                tokens.push(Token::Word(&sql[start..i]));
            }
            c if c.is_ascii_digit() => {
                // A number, with any letters that follow it (1e3), is not a word.
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.') {
                    i += 1;
                }
                tokens.push(Token::Other(&sql[start..i]));
            }
            c if c.is_ascii_whitespace() => {
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                tokens.push(Token::Other(&sql[start..i]));
            }
            _ => {
                // One character, whole (a statement may hold any UTF-8 outside its quotes).
                i += sql[i..].chars().next().map_or(1, char::len_utf8);
                tokens.push(Token::Other(&sql[start..i]));
            }
        }
    }
    tokens
}

/// The index after the quoted run that starts at `start` (`''` and `""` are escapes).
fn quoted_end(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == quote {
            if bytes.get(i + 1) == Some(&quote) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

/// `sql`'s statements: split at each `;` outside quotes and comments.
fn split_statements(sql: &str) -> impl Iterator<Item = &str> {
    let bytes = sql.as_bytes();
    let mut cuts = vec![0];
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' | b'"' => i = quoted_end(bytes, i),
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = sql[i + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |n| i + 2 + n + 2);
            }
            b';' => {
                i += 1;
                cuts.push(i);
            }
            _ => i += 1,
        }
    }
    cuts.push(bytes.len() + 1);
    cuts.windows(2)
        .map(move |w| &sql[w[0]..(w[1] - 1).min(sql.len())])
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .into_iter()
}

/// Where the keyword `word` starts in `sql`, outside quotes and parentheses.
fn top_level_word(sql: &str, word: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut at = 0;
    for token in tokenize(sql) {
        let len = match token {
            Token::Word(w) => {
                if depth == 0 && w.eq_ignore_ascii_case(word) {
                    return Some(at);
                }
                w.len()
            }
            Token::Other(o) => {
                match o {
                    "(" => depth += 1,
                    ")" => depth -= 1,
                    _ => {}
                }
                o.len()
            }
            Token::Quoted(q) => q.len(),
            Token::Hex(h) => h.len() + 3,
            Token::Param(n) => 1 + n.map_or(0, |n| n.to_string().len()),
        };
        at += len;
    }
    None
}

/// Writes `tokens` for Postgres.
fn emit(tokens: &[Token<'_>], out: &mut String, params: &mut Params) -> Result<(), String> {
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            Token::Quoted(q) => out.push_str(q),
            Token::Other(o) => out.push_str(o),
            Token::Hex(h) => {
                out.push_str("'\\x");
                out.push_str(h);
                out.push_str("'::bytea");
            }
            Token::Param(n) => {
                out.push('$');
                out.push_str(&params.number(*n).to_string());
            }
            Token::Word(w) => {
                let after = next_code(tokens, i + 1);
                let call = matches!(tokens.get(after), Some(Token::Other("(")));
                let upper = w.to_ascii_uppercase();
                if call
                    && REWRITTEN.contains(&upper.as_str())
                    && let Some(close) = closing(tokens, after)
                {
                    let mut args = Vec::new();
                    for arg in split_args(&tokens[after + 1..close]) {
                        let mut text = String::new();
                        emit(arg, &mut text, params)?;
                        args.push(text.trim().to_owned());
                    }
                    match rewrite_call(&upper, &args)? {
                        Some(rewritten) => out.push_str(&rewritten),
                        None => {
                            out.push_str(w);
                            out.push('(');
                            out.push_str(&args.join(", "));
                            out.push(')');
                        }
                    }
                    i = close + 1;
                    continue;
                }
                match upper.as_str() {
                    "USER" if !call => out.push_str("\"user\""),
                    "INTEGER" => out.push_str("BIGINT"),
                    "BLOB" => out.push_str("BYTEA"),
                    // SQLite's LIKE takes ASCII letters of either case as the same. So does
                    // ILIKE over text that is COLLATE "C", which every text column is.
                    // A pattern that is a parameter is text (with an ESCAPE Postgres can't tell).
                    "LIKE" => match tokens.get(after) {
                        Some(Token::Param(n)) => {
                            out.push_str(&format!("ILIKE CAST(${} AS TEXT)", params.number(*n)));
                            i = after + 1;
                            continue;
                        }
                        _ => out.push_str("ILIKE"),
                    },
                    // SQLite reads a negative LIMIT as none; Postgres refuses one, and reads
                    // NULL as none.
                    "LIMIT" if matches!(tokens.get(after), Some(Token::Param(_))) => {
                        let mut param = String::new();
                        emit(&tokens[after..=after], &mut param, params)?;
                        out.push_str(w);
                        out.push_str(&format!(
                            " (CASE WHEN CAST({param} AS BIGINT) < 0 THEN NULL ELSE CAST({param} AS BIGINT) END)"
                        ));
                        i = after + 1;
                        continue;
                    }
                    "IS" => {
                        // SQLite's `a IS b` and `a IS NOT b` compare any two values, NULLs too.
                        let (not, operand) = match tokens.get(after) {
                            Some(Token::Word(n)) if n.eq_ignore_ascii_case("NOT") => {
                                (true, next_code(tokens, after + 1))
                            }
                            _ => (false, after),
                        };
                        let plain = matches!(
                            tokens.get(operand),
                            Some(Token::Word(o)) if ["NULL", "TRUE", "FALSE", "DISTINCT", "UNKNOWN"]
                                .iter()
                                .any(|k| o.eq_ignore_ascii_case(k))
                        );
                        if plain {
                            out.push_str(w);
                        } else {
                            out.push_str(if not {
                                "IS DISTINCT FROM"
                            } else {
                                "IS NOT DISTINCT FROM"
                            });
                            i = if not { operand } else { i + 1 };
                            if not {
                                out.push(' ');
                            }
                            continue;
                        }
                    }
                    _ => out.push_str(w),
                }
            }
        }
        i += 1;
    }
    Ok(())
}

/// The index of the first token at or after `i` that isn't white space or a comment.
fn next_code(tokens: &[Token<'_>], mut i: usize) -> usize {
    while let Some(token) = tokens.get(i) {
        match token {
            Token::Other(o) if o.trim().is_empty() => i += 1,
            Token::Quoted(q) if q.starts_with("--") || q.starts_with("/*") => i += 1,
            _ => break,
        }
    }
    i
}

/// The index of the `)` that closes the `(` at `open`.
fn closing(tokens: &[Token<'_>], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (i, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Other("(") => depth += 1,
            Token::Other(")") => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// A call's arguments: `tokens` split at each `,` outside parentheses. None for `f()`.
fn split_args<'a, 'b>(tokens: &'b [Token<'a>]) -> Vec<&'b [Token<'a>]> {
    if next_code(tokens, 0) == tokens.len() {
        return Vec::new();
    }
    let mut args = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (i, token) in tokens.iter().enumerate() {
        match token {
            Token::Other("(") => depth += 1,
            Token::Other(")") => depth -= 1,
            Token::Other(",") if depth == 0 => {
                args.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    args.push(&tokens[start..]);
    args
}

/// The functions [`rewrite_call`] spells for Postgres.
const REWRITTEN: [&str; 9] = [
    "JSON_EXTRACT",
    "JSON_GROUP_ARRAY",
    "GROUP_CONCAT",
    "HEX",
    "UNHEX",
    "ZEROBLOB",
    "IFNULL",
    "MAX",
    "MIN",
];

/// The call `name(args)` (its arguments already translated) for Postgres: `None` for a call
/// both stores take as written (`max` of one column).
fn rewrite_call(name: &str, args: &[String]) -> Result<Option<String>, String> {
    Ok(Some(match (name, args) {
        // A JSON document's member as text: a string as it is, a number in digits, null as NULL.
        ("JSON_EXTRACT", [document, path]) => {
            let members = path
                .strip_prefix("'$.")
                .and_then(|p| p.strip_suffix('\''))
                .filter(|p| {
                    !p.is_empty()
                        && p.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
                })
                .ok_or_else(|| format!("json_extract's path must be a literal '$.a.b': {path}"))?;
            // COLLATE "C": it compares and sorts by its bytes, as the columns do.
            format!(
                "((CAST({document} AS jsonb) #>> '{{{}}}') COLLATE \"C\")",
                members.replace('.', ",")
            )
        }
        // A JSON array of a column, `[]` of no rows.
        ("JSON_GROUP_ARRAY", [value]) => {
            format!("COALESCE(CAST(json_agg({value}) AS TEXT), '[]')")
        }
        ("GROUP_CONCAT", [value]) => format!("string_agg({value}, ',')"),
        ("GROUP_CONCAT", [value, separator]) => format!("string_agg({value}, {separator})"),
        ("HEX", [bytes]) => format!("upper(encode({bytes}, 'hex'))"),
        ("UNHEX", [text]) => format!("decode({text}, 'hex')"),
        ("ZEROBLOB", [n]) => format!("decode(repeat('00', {n}), 'hex')"),
        ("IFNULL", [a, b]) => format!("COALESCE({a}, {b})"),
        ("MAX", [_, _, ..]) => format!("GREATEST({})", args.join(", ")),
        ("MIN", [_, _, ..]) => format!("LEAST({})", args.join(", ")),
        _ => return Ok(None),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pg(sql: &str) -> String {
        translate(sql).unwrap().sql
    }

    #[test]
    fn translate_spells_a_statement_for_postgres() {
        // Parameters, numbered and bare; not inside a string, an identifier or a comment.
        assert_eq!(
            pg("SELECT a FROM t WHERE b = ?1 AND c = ?2 AND d = ?1"),
            "SELECT a FROM t WHERE b = $1 AND c = $2 AND d = $1"
        );
        assert_eq!(pg("SELECT ?, ?"), "SELECT $1, $2");
        // Which numbers it reads: SQLite takes a value for one it skips.
        assert_eq!(
            translate("SELECT ?3, ?1").unwrap().params,
            [true, false, true]
        );
        assert_eq!(translate("SELECT 1").unwrap().params, [false; 0]);
        assert_eq!(
            pg("SELECT '?1 it''s', \"?2\" FROM t -- ?3\n WHERE a = ?1 /* ?4 */"),
            "SELECT '?1 it''s', \"?2\" FROM t -- ?3\n WHERE a = $1 /* ?4 */"
        );
        // A read, and what may write.
        assert!(!translate("SELECT 1").unwrap().write);
        assert!(
            !translate("  with a AS (SELECT 1) SELECT * FROM a")
                .unwrap()
                .write
        );
        assert!(
            translate("WITH a AS (SELECT 1) INSERT INTO t SELECT * FROM a")
                .unwrap()
                .write
        );
        assert!(translate("UPDATE t SET a = 1").unwrap().write);
        assert!(
            translate("INSERT INTO t VALUES (1) RETURNING a")
                .unwrap()
                .write
        );
        // INSERT OR IGNORE, before a RETURNING; OR REPLACE and a PRAGMA are refused by name.
        assert_eq!(
            pg("INSERT OR IGNORE INTO t (a) VALUES (?1)"),
            "INSERT INTO t (a) VALUES ($1) ON CONFLICT DO NOTHING"
        );
        assert_eq!(
            pg("INSERT OR IGNORE INTO t (a) SELECT (b) FROM u RETURNING a"),
            "INSERT INTO t (a) SELECT (b) FROM u ON CONFLICT DO NOTHING RETURNING a"
        );
        assert!(
            translate("INSERT OR REPLACE INTO t VALUES (1)")
                .unwrap_err()
                .contains("ON CONFLICT")
        );
        assert!(
            translate("PRAGMA user_version")
                .unwrap_err()
                .contains("PRAGMA")
        );
        // targets.user, and not a word that only holds it.
        assert_eq!(
            pg("SELECT t.user, user_id, 'user' FROM targets t WHERE user = ?1"),
            "SELECT t.\"user\", user_id, 'user' FROM targets t WHERE \"user\" = $1"
        );
        // Types and blobs.
        assert_eq!(
            pg("SELECT CAST(a AS INTEGER), x'00ff', zeroblob(32) FROM t"),
            "SELECT CAST(a AS BIGINT), '\\x00ff'::bytea, decode(repeat('00', 32), 'hex') FROM t"
        );
        // Functions, nested and with parameters inside.
        assert_eq!(
            pg(
                "SELECT json_extract(entry, '$.detail.kind') FROM audit WHERE json_extract(entry, '$.actor') = ?1"
            ),
            "SELECT ((CAST(entry AS jsonb) #>> '{detail,kind}') COLLATE \"C\") FROM audit WHERE ((CAST(entry AS jsonb) #>> '{actor}') COLLATE \"C\") = $1"
        );
        assert!(translate("SELECT json_extract(entry, ?1) FROM audit").is_err());
        assert_eq!(
            pg(
                "SELECT (SELECT json_group_array(role) FROM (SELECT role FROM r ORDER BY role)), hex(h) FROM t"
            ),
            "SELECT (SELECT COALESCE(CAST(json_agg(role) AS TEXT), '[]') FROM (SELECT role FROM r ORDER BY role)), upper(encode(h, 'hex')) FROM t"
        );
        assert_eq!(
            pg("SELECT max(a), max(a, ?1), min(ifnull(b, 0), 3), count(*), group_concat(c) FROM t"),
            "SELECT max(a), GREATEST(a, $1), LEAST(COALESCE(b, 0), 3), count(*), string_agg(c, ',') FROM t"
        );
        // The null-safe comparison; IS NULL and IS NOT NULL stay.
        assert_eq!(
            pg("SELECT 1 FROM t WHERE a IS ?1 AND b IS NOT ?2 AND c IS NULL AND d IS NOT NULL"),
            "SELECT 1 FROM t WHERE a IS NOT DISTINCT FROM $1 AND b IS DISTINCT FROM $2 AND c IS NULL AND d IS NOT NULL"
        );
        // LIKE, and a LIMIT that may be negative.
        assert_eq!(
            pg(
                "SELECT a FROM t WHERE a LIKE ?1 ESCAPE '\\' AND b NOT LIKE 'x%' ORDER BY a LIMIT ?2"
            ),
            "SELECT a FROM t WHERE a ILIKE CAST($1 AS TEXT) ESCAPE '\\' AND b NOT ILIKE 'x%' ORDER BY a LIMIT \
             (CASE WHEN CAST($2 AS BIGINT) < 0 THEN NULL ELSE CAST($2 AS BIGINT) END)"
        );
        assert_eq!(pg("SELECT a FROM t LIMIT 1"), "SELECT a FROM t LIMIT 1");
        // Several statements stay several, each its own; one loses its `;`.
        assert_eq!(
            pg("UPDATE t SET a = 'x;y'; INSERT OR IGNORE INTO t VALUES (1);"),
            "UPDATE t SET a = 'x;y';\nINSERT INTO t VALUES (1) ON CONFLICT DO NOTHING;\n"
        );
        assert_eq!(pg("DELETE FROM t;"), "DELETE FROM t");
    }
}
