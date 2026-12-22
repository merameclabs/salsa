//! A Guacamole database's dump, as `pg_dump` writes it (its `COPY` blocks, or `INSERT`s with
//! `--inserts`) and as `mysqldump` does: the rows of its `guacamole_*` tables, read without a
//! database, then made an [`Export`].
//!
//! Only the statements that hold rows are read: `CREATE TABLE` (for its columns' order),
//! `INSERT INTO` and `COPY … FROM stdin`. Everything else (`SET`, `ALTER`, `LOCK TABLES`, psql's
//! `\restrict`, MySQL's `/*!…*/` comments) is passed over. An `INSERT` without its columns takes
//! the order of the dump's own `CREATE TABLE`, else Guacamole 1.6's.

use std::collections::{BTreeMap, BTreeSet};

use super::{Connection, ConnectionGroup, Export, Group, Note, Source, User};

/// Whose quoting the dump's strings follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// `standard_conforming_strings`: a backslash is itself, except in `E'…'`.
    Postgres,
    /// A backslash escapes the next character.
    Mysql,
}

/// One table's rows, each value `None` for SQL's NULL.
#[derive(Debug, Default)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
}

impl Table {
    /// The rows as maps from column to value.
    fn records(&self) -> impl Iterator<Item = BTreeMap<&str, Option<&str>>> {
        self.rows.iter().map(|row| {
            self.columns
                .iter()
                .map(String::as_str)
                .zip(row.iter().map(Option::as_deref))
                .collect()
        })
    }
}

/// The `guacamole_*` tables of a dump, by name.
#[derive(Debug)]
pub struct Dump {
    pub dialect: Dialect,
    pub tables: BTreeMap<String, Table>,
}

/// Guacamole 1.6's columns, in its schema's order: what an `INSERT` without its columns, in a dump
/// without its `CREATE TABLE`s, holds. `guacamole_connection`'s differ between its two schemas.
fn schema_columns(dialect: Dialect, table: &str) -> Option<&'static [&'static str]> {
    Some(match table {
        "guacamole_connection" if dialect == Dialect::Mysql => &[
            "connection_id",
            "connection_name",
            "parent_id",
            "protocol",
            "proxy_port",
            "proxy_hostname",
            "proxy_encryption_method",
            "max_connections",
            "max_connections_per_user",
            "connection_weight",
            "failover_only",
        ],
        "guacamole_connection" => &[
            "connection_id",
            "connection_name",
            "parent_id",
            "protocol",
            "max_connections",
            "max_connections_per_user",
            "connection_weight",
            "failover_only",
            "proxy_port",
            "proxy_hostname",
            "proxy_encryption_method",
        ],
        "guacamole_connection_group" => &[
            "connection_group_id",
            "parent_id",
            "connection_group_name",
            "type",
            "max_connections",
            "max_connections_per_user",
            "enable_session_affinity",
        ],
        "guacamole_entity" => &["entity_id", "name", "type"],
        "guacamole_user" => &[
            "user_id",
            "entity_id",
            "password_hash",
            "password_salt",
            "password_date",
            "disabled",
            "expired",
            "access_window_start",
            "access_window_end",
            "valid_from",
            "valid_until",
            "timezone",
            "full_name",
            "email_address",
            "organization",
            "organizational_role",
        ],
        "guacamole_user_group" => &["user_group_id", "entity_id", "disabled"],
        "guacamole_user_group_member" => &["user_group_id", "member_entity_id"],
        "guacamole_sharing_profile" => &[
            "sharing_profile_id",
            "sharing_profile_name",
            "primary_connection_id",
        ],
        "guacamole_connection_parameter" => &["connection_id", "parameter_name", "parameter_value"],
        "guacamole_connection_attribute" => &["connection_id", "attribute_name", "attribute_value"],
        "guacamole_connection_permission" => &["entity_id", "connection_id", "permission"],
        "guacamole_connection_group_permission" => {
            &["entity_id", "connection_group_id", "permission"]
        }
        "guacamole_system_permission" => &["entity_id", "permission"],
        "guacamole_user_permission" => &["entity_id", "affected_user_id", "permission"],
        _ => return None,
    })
}

/// The tables [`to_export`] reads: rows of others are passed over.
const READ: [&str; 13] = [
    "guacamole_connection",
    "guacamole_connection_group",
    "guacamole_entity",
    "guacamole_user",
    "guacamole_user_group",
    "guacamole_user_group_member",
    "guacamole_sharing_profile",
    "guacamole_connection_parameter",
    "guacamole_connection_attribute",
    "guacamole_connection_permission",
    "guacamole_connection_group_permission",
    "guacamole_system_permission",
    "guacamole_user_permission",
];

/// Which quoting a dump uses, from what each dumper writes at its top.
pub fn dialect_of(dump: &[u8]) -> Dialect {
    let has = |needle: &[u8]| dump.windows(needle.len()).any(|w| w == needle);
    if has(b"PostgreSQL database dump") || has(b"standard_conforming_strings") {
        Dialect::Postgres
    } else if has(b"MySQL dump") || has(b"MariaDB dump") || dump.contains(&b'`') {
        Dialect::Mysql
    } else {
        Dialect::Postgres
    }
}

/// Reads a dump's `guacamole_*` rows.
pub fn parse(dump: &[u8]) -> Result<Dump, String> {
    let dialect = dialect_of(dump);
    let mut declared: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut tables: BTreeMap<String, Table> = BTreeMap::new();
    let mut s = Scanner { b: dump, i: 0 };
    while let Some(statement) = s.statement(dialect)? {
        // A COPY's rows follow it: they are read, or passed over, whatever its table.
        let head = tokens(statement, dialect, HEAD)?;
        let mut h = Toks { t: &head, i: 0 };
        if !h.keyword("COPY") && !mentions_read_table(&head) {
            // Not a statement whose rows are read (another table's INSERT can be megabytes).
            continue;
        }
        let toks = tokens(statement, dialect, usize::MAX)?;
        let mut t = Toks { t: &toks, i: 0 };
        if t.keyword("CREATE") {
            while t.keyword("UNLOGGED") || t.keyword("TEMPORARY") || t.keyword("TEMP") {}
            if t.keyword("TABLE") {
                if t.keyword("IF") {
                    t.keyword("NOT");
                    t.keyword("EXISTS");
                }
                let name = t.qualified_name()?;
                if READ.contains(&name.as_str()) {
                    declared.insert(name, t.declared_columns()?);
                }
            }
        } else if t.keyword("INSERT") {
            t.keyword("IGNORE");
            if !t.keyword("INTO") {
                continue;
            }
            let name = t.qualified_name()?;
            if !READ.contains(&name.as_str()) {
                continue;
            }
            let given = t.column_list()?;
            let columns = match given {
                Some(c) => c,
                None => match declared.get(&name) {
                    Some(c) => c.clone(),
                    None => schema_columns(dialect, &name)
                        .ok_or_else(|| format!("an INSERT into {name} names no columns"))?
                        .iter()
                        .map(|c| (*c).to_owned())
                        .collect(),
                },
            };
            if !t.keyword("VALUES") {
                return Err(format!("an INSERT into {name} has no VALUES"));
            }
            let table = table_for(&mut tables, &name, &columns)?;
            while let Some(row) = t.row()? {
                if row.len() != columns.len() {
                    return Err(format!(
                        "an INSERT into {name} has a row of {} values for {} columns: a dump from \
                         another version of Guacamole's schema, without its CREATE TABLEs",
                        row.len(),
                        columns.len()
                    ));
                }
                table.rows.push(row);
                if !t.punct(b',') {
                    break;
                }
            }
        } else if t.keyword("COPY") {
            let name = t.qualified_name()?;
            let columns = t.column_list()?;
            if !(t.keyword("FROM") && t.keyword("STDIN")) {
                continue;
            }
            let read = READ.contains(&name.as_str());
            let rows = s.copy_rows(read)?;
            if !read {
                continue;
            }
            let columns = columns.ok_or_else(|| format!("a COPY into {name} names no columns"))?;
            let table = table_for(&mut tables, &name, &columns)?;
            for row in rows {
                if row.len() != columns.len() {
                    return Err(format!(
                        "a COPY into {name} has a row of {} values for {} columns",
                        row.len(),
                        columns.len()
                    ));
                }
                table.rows.push(row);
            }
        }
    }
    Ok(Dump { dialect, tables })
}

/// The table `name` with `columns`: rows given in another order are put in the first's.
fn table_for<'a>(
    tables: &'a mut BTreeMap<String, Table>,
    name: &str,
    columns: &[String],
) -> Result<&'a mut Table, String> {
    let table = tables.entry(name.to_owned()).or_insert_with(|| Table {
        columns: columns.to_vec(),
        rows: Vec::new(),
    });
    if table.columns != columns {
        return Err(format!(
            "the rows of {name} are given with two lists of columns"
        ));
    }
    Ok(table)
}

/// Splits a dump into statements.
struct Scanner<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Scanner<'a> {
    fn at(&self, s: &[u8]) -> bool {
        self.b[self.i..].starts_with(s)
    }

    fn skip_line(&mut self) {
        while self.i < self.b.len() && self.b[self.i] != b'\n' {
            self.i += 1;
        }
    }

    /// The next statement, without its `;`, or `None` at the end.
    fn statement(&mut self, dialect: Dialect) -> Result<Option<&'a [u8]>, String> {
        loop {
            while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            if self.i >= self.b.len() {
                return Ok(None);
            }
            if self.at(b"--") || self.at(b"#") {
                self.skip_line();
            } else if self.at(b"/*") {
                self.i = find(self.b, self.i + 2, b"*/").ok_or("a comment that never ends")? + 2;
                // MySQL's /*!40101 SET … */; is a statement of its own: its ; goes with it.
                let mut j = self.i;
                while j < self.b.len() && self.b[j] == b' ' {
                    j += 1;
                }
                if self.b.get(j) == Some(&b';') {
                    self.i = j + 1;
                }
            } else if self.b[self.i] == b'\\' {
                // A psql meta-command, such as pg_dump 17's \restrict, is one line.
                self.skip_line();
            } else {
                break;
            }
        }
        let start = self.i;
        let b = self.b;
        while self.i < b.len() {
            match b[self.i] {
                b';' => {
                    self.i += 1;
                    return Ok(Some(&b[start..self.i - 1]));
                }
                b'\'' => self.i = end_of_string(b, self.i, dialect, self.escapes_at(start))?,
                b'"' | b'`' => {
                    let q = b[self.i];
                    self.i = find(b, self.i + 1, &[q]).ok_or("a quoted name that never ends")? + 1;
                }
                b'-' if self.at(b"--") => self.skip_line(),
                b'/' if self.at(b"/*") => {
                    self.i = find(b, self.i + 2, b"*/").ok_or("a comment that never ends")? + 2;
                }
                b'$' if dialect == Dialect::Postgres => {
                    let tag_end = b[self.i + 1..]
                        .iter()
                        .position(|&c| !(c.is_ascii_alphanumeric() || c == b'_'))
                        .map(|n| self.i + 1 + n);
                    match tag_end {
                        Some(e) if b[e] == b'$' => {
                            let tag = &b[self.i..=e];
                            self.i = find(b, e + 1, tag)
                                .ok_or("a $-quoted string that never ends")?
                                + tag.len();
                        }
                        _ => self.i += 1,
                    }
                }
                _ => self.i += 1,
            }
        }
        Ok(Some(&b[start..]))
    }

    /// Whether the string at `self.i` is `E'…'` (Postgres's escape string).
    fn escapes_at(&self, start: usize) -> bool {
        self.i > start
            && matches!(self.b[self.i - 1], b'E' | b'e')
            && (self.i - 1 == start || !is_word(self.b[self.i - 2]))
    }

    /// The rows of a `COPY … FROM stdin`, up to its `\.` line; none kept unless `keep`.
    fn copy_rows(&mut self, keep: bool) -> Result<Vec<Vec<Option<String>>>, String> {
        // The rest of the COPY statement's line.
        self.skip_line();
        self.i += 1;
        let mut rows = Vec::new();
        loop {
            if self.i >= self.b.len() {
                return Err("a COPY whose rows never end (no \\. line)".to_owned());
            }
            let end = find(self.b, self.i, b"\n").unwrap_or(self.b.len());
            let mut line = &self.b[self.i..end];
            self.i = (end + 1).min(self.b.len());
            if let Some(l) = line.strip_suffix(b"\r") {
                line = l;
            }
            if line == b"\\." {
                return Ok(rows);
            }
            if !keep {
                continue;
            }
            rows.push(line.split(|&c| c == b'\t').map(copy_field).collect());
        }
    }
}

/// One field of a `COPY` row: `\N` is NULL, and backslash escapes are undone.
fn copy_field(field: &[u8]) -> Option<String> {
    if field == b"\\N" {
        return None;
    }
    let mut out = Vec::with_capacity(field.len());
    let mut i = 0;
    while i < field.len() {
        let c = field[i];
        if c != b'\\' || i + 1 == field.len() {
            out.push(c);
            i += 1;
            continue;
        }
        let e = field[i + 1];
        i += 2;
        match e {
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'v' => out.push(11),
            b'0'..=b'7' => {
                let mut v = u32::from(e - b'0');
                for _ in 0..2 {
                    match field.get(i) {
                        Some(d @ b'0'..=b'7') => {
                            v = v * 8 + u32::from(d - b'0');
                            i += 1;
                        }
                        _ => break,
                    }
                }
                out.push(v as u8);
            }
            b'x' => {
                let mut v = 0u8;
                let mut n = 0;
                while n < 2 {
                    match field.get(i).and_then(|d| (*d as char).to_digit(16)) {
                        Some(d) => {
                            v = v * 16 + d as u8;
                            i += 1;
                            n += 1;
                        }
                        None => break,
                    }
                }
                if n == 0 {
                    out.push(b'x');
                } else {
                    out.push(v);
                }
            }
            other => out.push(other),
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

fn find(b: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    b.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| from + p)
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

/// Where the string that opens at `at` ends (after its closing quote).
fn end_of_string(b: &[u8], at: usize, dialect: Dialect, escapes: bool) -> Result<usize, String> {
    let backslash = escapes || dialect == Dialect::Mysql;
    let mut i = at + 1;
    while i < b.len() {
        match b[i] {
            b'\\' if backslash => i += 2,
            b'\'' if b.get(i + 1) == Some(&b'\'') => i += 2,
            b'\'' => return Ok(i + 1),
            _ => i += 1,
        }
    }
    Err("a string that never ends".to_owned())
}

/// A string's value, between its quotes.
fn unquote(body: &[u8], backslash: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len());
    let mut i = 0;
    while i < body.len() {
        let c = body[i];
        if c == b'\'' && body.get(i + 1) == Some(&b'\'') {
            out.push(b'\'');
            i += 2;
        } else if c == b'\\' && backslash && i + 1 < body.len() {
            let e = body[i + 1];
            i += 2;
            match e {
                b'0' => out.push(0),
                b'b' => out.push(8),
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'Z' => out.push(0x1a),
                // MySQL keeps the backslash of \% and \_, which only LIKE reads.
                b'%' | b'_' => out.extend_from_slice(&[b'\\', e]),
                other => out.push(other),
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    /// A bare word: a keyword, a name or a number.
    Word(String),
    /// A quoted name.
    Name(String),
    Str(Vec<u8>),
    Punct(u8),
}

/// The tokens a statement's head is read from: enough for `INSERT INTO schema.table`.
const HEAD: usize = 12;

/// Whether a statement's head names a table whose rows are read.
fn mentions_read_table(head: &[Tok]) -> bool {
    head.iter().any(|t| match t {
        Tok::Word(w) => READ.iter().any(|r| w.eq_ignore_ascii_case(r)),
        Tok::Name(n) => READ.contains(&n.as_str()),
        _ => false,
    })
}

/// A statement's first `limit` tokens.
fn tokens(s: &[u8], dialect: Dialect, limit: usize) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() && out.len() < limit {
        let c = s[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if s[i..].starts_with(b"--") {
            i = find(s, i, b"\n").unwrap_or(s.len());
        } else if s[i..].starts_with(b"/*") {
            i = find(s, i + 2, b"*/").map_or(s.len(), |e| e + 2);
        } else if c == b'\'' {
            let escapes = matches!(out.last(), Some(Tok::Word(w)) if w.eq_ignore_ascii_case("e"))
                && i > 0
                && matches!(s[i - 1], b'E' | b'e');
            if escapes {
                out.pop();
            }
            let end = end_of_string(s, i, dialect, escapes)?;
            out.push(Tok::Str(unquote(
                &s[i + 1..end - 1],
                escapes || dialect == Dialect::Mysql,
            )));
            i = end;
        } else if c == b'"' || c == b'`' {
            let end = find(s, i + 1, &[c]).ok_or("a quoted name that never ends")?;
            out.push(Tok::Name(
                String::from_utf8_lossy(&s[i + 1..end]).to_ascii_lowercase(),
            ));
            i = end + 1;
        } else if is_word(c) {
            let start = i;
            while i < s.len() && (is_word(s[i]) || (s[i] == b'.' && s[start].is_ascii_digit())) {
                i += 1;
            }
            out.push(Tok::Word(
                String::from_utf8_lossy(&s[start..i]).into_owned(),
            ));
        } else {
            out.push(Tok::Punct(c));
            i += 1;
        }
    }
    Ok(out)
}

struct Toks<'a> {
    t: &'a [Tok],
    i: usize,
}

impl Toks<'_> {
    fn keyword(&mut self, k: &str) -> bool {
        match self.t.get(self.i) {
            Some(Tok::Word(w)) if w.eq_ignore_ascii_case(k) => {
                self.i += 1;
                true
            }
            _ => false,
        }
    }

    fn punct(&mut self, p: u8) -> bool {
        if self.t.get(self.i) == Some(&Tok::Punct(p)) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn name(&mut self) -> Option<String> {
        let name = match self.t.get(self.i)? {
            Tok::Word(w) => w.to_ascii_lowercase(),
            Tok::Name(n) => n.clone(),
            _ => return None,
        };
        self.i += 1;
        Some(name)
    }

    /// `schema.table` or `table`: the table's name.
    fn qualified_name(&mut self) -> Result<String, String> {
        let mut name = self.name().ok_or("a statement without its table's name")?;
        while self.punct(b'.') {
            name = self.name().ok_or("a statement without its table's name")?;
        }
        Ok(name)
    }

    /// `(a, b, c)`, if one is next.
    fn column_list(&mut self) -> Result<Option<Vec<String>>, String> {
        if !self.punct(b'(') {
            return Ok(None);
        }
        let mut columns = Vec::new();
        loop {
            columns.push(
                self.name()
                    .ok_or("a list of columns with something else in it")?,
            );
            if self.punct(b')') {
                return Ok(Some(columns));
            }
            if !self.punct(b',') {
                return Err("a list of columns with something else in it".to_owned());
            }
        }
    }

    /// The columns a `CREATE TABLE`'s parentheses declare, in order.
    fn declared_columns(&mut self) -> Result<Vec<String>, String> {
        const NOT_COLUMNS: [&str; 11] = [
            "CONSTRAINT",
            "PRIMARY",
            "UNIQUE",
            "KEY",
            "INDEX",
            "FOREIGN",
            "CHECK",
            "FULLTEXT",
            "SPATIAL",
            "EXCLUDE",
            "LIKE",
        ];
        if !self.punct(b'(') {
            return Err("a CREATE TABLE without its columns".to_owned());
        }
        let mut columns = Vec::new();
        let mut first = true;
        let mut depth = 1;
        while let Some(tok) = self.t.get(self.i) {
            self.i += 1;
            if first && depth == 1 {
                first = false;
                match tok {
                    Tok::Word(w) if NOT_COLUMNS.iter().any(|k| w.eq_ignore_ascii_case(k)) => {}
                    Tok::Word(w) => columns.push(w.to_ascii_lowercase()),
                    Tok::Name(n) => columns.push(n.clone()),
                    _ => {}
                }
                if matches!(tok, Tok::Word(_) | Tok::Name(_)) {
                    continue;
                }
            }
            match tok {
                Tok::Punct(b'(') => depth += 1,
                Tok::Punct(b')') => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(columns);
                    }
                }
                Tok::Punct(b',') if depth == 1 => first = true,
                _ => {}
            }
        }
        Err("a CREATE TABLE whose columns never end".to_owned())
    }

    /// One `(…)` of an INSERT's VALUES, or `None` at its end.
    fn row(&mut self) -> Result<Option<Vec<Option<String>>>, String> {
        if !self.punct(b'(') {
            return Ok(None);
        }
        let mut row = Vec::new();
        loop {
            row.push(self.value());
            // Whatever follows a value (a cast such as ::bytea) up to its comma.
            let mut depth = 0;
            loop {
                match self.t.get(self.i) {
                    None => return Err("an INSERT whose values never end".to_owned()),
                    Some(Tok::Punct(b'(')) => depth += 1,
                    Some(Tok::Punct(b')')) if depth == 0 => {
                        self.i += 1;
                        return Ok(Some(row));
                    }
                    Some(Tok::Punct(b')')) => depth -= 1,
                    Some(Tok::Punct(b',')) if depth == 0 => {
                        self.i += 1;
                        break;
                    }
                    _ => {}
                }
                self.i += 1;
            }
        }
    }

    /// A value's text: a string, a number, a boolean, or `None` for NULL.
    fn value(&mut self) -> Option<String> {
        match self.t.get(self.i) {
            Some(Tok::Str(s)) => {
                self.i += 1;
                Some(String::from_utf8_lossy(s).into_owned())
            }
            // A character set's introducer, such as mysqldump's _binary '…'.
            Some(Tok::Word(w)) if w.starts_with('_') => {
                self.i += 1;
                self.value()
            }
            Some(Tok::Word(w)) if w.eq_ignore_ascii_case("NULL") => {
                self.i += 1;
                None
            }
            Some(Tok::Word(w)) => {
                self.i += 1;
                Some(w.clone())
            }
            Some(Tok::Punct(b'-')) => {
                self.i += 1;
                self.value().map(|v| format!("-{v}"))
            }
            _ => Some(String::new()),
        }
    }
}

/// A boolean column: `t`/`f` from `COPY`, `true`/`false` from `INSERT`, `1`/`0` from MySQL.
fn truthy(v: Option<&str>) -> bool {
    matches!(
        v.map(str::to_ascii_lowercase).as_deref(),
        Some("t" | "true" | "1" | "y" | "yes")
    )
}

fn label(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// The export a dump's tables hold.
pub fn to_export(dump: &Dump) -> Result<Export, String> {
    let empty = Table::default();
    let table = |name: &str| dump.tables.get(name).unwrap_or(&empty);
    if !dump.tables.contains_key("guacamole_connection") {
        return Err(
            "no rows of guacamole_connection: not a dump of a Guacamole database (pg_dump's or \
             mysqldump's)"
                .to_owned(),
        );
    }
    if !dump.tables.contains_key("guacamole_entity") {
        return Err(
            "no guacamole_entity table: a dump from Guacamole 0.9, whose schema Salsa doesn't \
             read. Upgrade the database to Guacamole 1.x's schema (its upgrade scripts), then \
             dump it again"
                .to_owned(),
        );
    }
    let mut notes = Vec::new();

    // Entities: users and groups, by entity id.
    let mut entities: BTreeMap<String, (String, bool)> = BTreeMap::new();
    for r in table("guacamole_entity").records() {
        let (Some(Some(id)), Some(Some(name))) = (r.get("entity_id"), r.get("name")) else {
            continue;
        };
        let group = r.get("type").copied().flatten() == Some("USER_GROUP");
        entities.insert((*id).to_owned(), ((*name).to_owned(), group));
    }
    let mut users: BTreeMap<String, User> = BTreeMap::new();
    for r in table("guacamole_user").records() {
        let Some((name, false)) = r
            .get("entity_id")
            .copied()
            .flatten()
            .and_then(|id| entities.get(id))
        else {
            continue;
        };
        let mut user = User {
            name: name.clone(),
            email: r
                .get("email_address")
                .copied()
                .flatten()
                .filter(|e| !e.trim().is_empty())
                .map(|e| e.trim().to_owned()),
            disabled: truthy(r.get("disabled").copied().flatten()),
            valid_until: r
                .get("valid_until")
                .copied()
                .flatten()
                .filter(|v| !v.trim().is_empty())
                .map(|v| v.trim().to_owned()),
            ..User::default()
        };
        let restrictions: Vec<&str> = [
            "access_window_start",
            "access_window_end",
            "valid_from",
            "valid_until",
        ]
        .into_iter()
        .filter(|c| r.get(c).copied().flatten().is_some_and(|v| !v.is_empty()))
        .collect();
        if !restrictions.is_empty() {
            user.restrictions = restrictions.join(", ");
        }
        users.insert(name.clone(), user);
    }
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    let mut group_ids: BTreeMap<String, String> = BTreeMap::new();
    for r in table("guacamole_user_group").records() {
        let Some((name, true)) = r
            .get("entity_id")
            .copied()
            .flatten()
            .and_then(|id| entities.get(id))
        else {
            continue;
        };
        if let Some(Some(id)) = r.get("user_group_id") {
            group_ids.insert((*id).to_owned(), name.clone());
        }
        groups.insert(
            name.clone(),
            Group {
                name: name.clone(),
                disabled: truthy(r.get("disabled").copied().flatten()),
                ..Group::default()
            },
        );
    }
    for r in table("guacamole_user_group_member").records() {
        let parent = r
            .get("user_group_id")
            .copied()
            .flatten()
            .and_then(|id| group_ids.get(id));
        let member = r
            .get("member_entity_id")
            .copied()
            .flatten()
            .and_then(|id| entities.get(id));
        let (Some(parent), Some((member, is_group))) = (parent, member) else {
            continue;
        };
        if *is_group {
            if let Some(g) = groups.get_mut(member) {
                g.groups.insert(parent.clone());
            }
        } else if let Some(u) = users.get_mut(member) {
            u.groups.insert(parent.clone());
        }
    }

    // Connection groups: folders, and balancing groups.
    struct Folder {
        name: String,
        parent: Option<String>,
        balancing: bool,
    }
    let mut folders: BTreeMap<String, Folder> = BTreeMap::new();
    for r in table("guacamole_connection_group").records() {
        let (Some(Some(id)), Some(Some(name))) =
            (r.get("connection_group_id"), r.get("connection_group_name"))
        else {
            continue;
        };
        folders.insert(
            (*id).to_owned(),
            Folder {
                name: (*name).to_owned(),
                parent: r.get("parent_id").copied().flatten().map(str::to_owned),
                balancing: r.get("type").copied().flatten() == Some("BALANCING"),
            },
        );
    }
    let path_of = |id: &str| -> String {
        let mut parts = Vec::new();
        let mut at = Some(id.to_owned());
        let mut seen = BTreeSet::new();
        while let Some(id) = at {
            if !seen.insert(id.clone()) {
                break;
            }
            match folders.get(&id) {
                Some(f) => {
                    parts.push(f.name.clone());
                    at = f.parent.clone();
                }
                None => break,
            }
        }
        parts.reverse();
        parts.join("/")
    };

    let mut connections: BTreeMap<String, Connection> = BTreeMap::new();
    for r in table("guacamole_connection").records() {
        let (Some(Some(id)), Some(Some(name))) = (r.get("connection_id"), r.get("connection_name"))
        else {
            continue;
        };
        let parent = r.get("parent_id").copied().flatten();
        let mut settings = Vec::new();
        for (column, what) in [
            ("max_connections", "max-connections"),
            ("max_connections_per_user", "max-connections-per-user"),
            ("connection_weight", "weight"),
            ("proxy_hostname", "guacd-hostname"),
            ("proxy_port", "guacd-port"),
            ("proxy_encryption_method", "guacd-encryption"),
        ] {
            if let Some(Some(v)) = r.get(column)
                && !v.is_empty()
            {
                settings.push((what.to_owned(), (*v).to_owned()));
            }
        }
        if truthy(r.get("failover_only").copied().flatten()) {
            settings.push(("failover-only".to_owned(), "true".to_owned()));
        }
        connections.insert(
            (*id).to_owned(),
            Connection {
                key: (*id).to_owned(),
                name: (*name).to_owned(),
                folder: parent.map(path_of).filter(|p| !p.is_empty()),
                group: parent
                    .filter(|p| folders.contains_key(*p))
                    .map(str::to_owned),
                balancing: parent
                    .and_then(|p| folders.get(p))
                    .is_some_and(|f| f.balancing),
                protocol: r
                    .get("protocol")
                    .copied()
                    .flatten()
                    .unwrap_or_default()
                    .to_owned(),
                params: BTreeMap::new(),
                settings,
            },
        );
    }
    for r in table("guacamole_connection_parameter").records() {
        let (Some(Some(id)), Some(Some(name))) = (r.get("connection_id"), r.get("parameter_name"))
        else {
            continue;
        };
        if let Some(c) = connections.get_mut(*id) {
            let value = r.get("parameter_value").copied().flatten().unwrap_or("");
            c.params.insert((*name).to_owned(), value.to_owned());
        }
    }
    for r in table("guacamole_connection_attribute").records() {
        let (Some(Some(id)), Some(Some(name))) = (r.get("connection_id"), r.get("attribute_name"))
        else {
            continue;
        };
        if let Some(c) = connections.get_mut(*id) {
            let value = r.get("attribute_value").copied().flatten().unwrap_or("");
            c.settings.push(((*name).to_owned(), value.to_owned()));
        }
    }

    // Who may use which connection.
    let mut other_permissions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for r in table("guacamole_connection_permission").records() {
        let who = r
            .get("entity_id")
            .copied()
            .flatten()
            .and_then(|id| entities.get(id));
        let conn = r
            .get("connection_id")
            .copied()
            .flatten()
            .and_then(|id| connections.get(id));
        let (Some((who, is_group)), Some(conn)) = (who, conn) else {
            continue;
        };
        let permission = r.get("permission").copied().flatten().unwrap_or("");
        if permission != "READ" {
            other_permissions
                .entry(entity_label(who, *is_group))
                .or_default()
                .insert(format!("{permission} on connection \"{}\"", conn.name));
            continue;
        }
        let key = conn.key.clone();
        if *is_group {
            if let Some(g) = groups.get_mut(who) {
                g.connections.insert(key);
            }
        } else if let Some(u) = users.get_mut(who) {
            u.connections.insert(key);
        }
    }
    for r in table("guacamole_connection_group_permission").records() {
        let who = r
            .get("entity_id")
            .copied()
            .flatten()
            .and_then(|id| entities.get(id));
        let id = r.get("connection_group_id").copied().flatten();
        let folder = id.and_then(|id| folders.get(id).map(|f| (id, f)));
        let (Some((who, is_group)), Some((id, folder))) = (who, folder) else {
            continue;
        };
        let permission = r.get("permission").copied().flatten().unwrap_or("");
        // READ on an organizational group shows it (its connections each have their own), and
        // on a balancing group lets it use its connections: the plan weighs each.
        if permission == "READ" {
            if *is_group {
                if let Some(g) = groups.get_mut(who) {
                    g.connection_groups.insert(id.to_owned());
                }
            } else if let Some(u) = users.get_mut(who) {
                u.connection_groups.insert(id.to_owned());
            }
            continue;
        }
        other_permissions
            .entry(entity_label(who, *is_group))
            .or_default()
            .insert(format!(
                "{permission} on {} \"{}\"",
                if folder.balancing {
                    "balancing group"
                } else {
                    "connection group"
                },
                folder.name
            ));
    }
    for r in table("guacamole_system_permission").records() {
        let Some((who, is_group)) = r
            .get("entity_id")
            .copied()
            .flatten()
            .and_then(|id| entities.get(id))
        else {
            continue;
        };
        let permission = r.get("permission").copied().flatten().unwrap_or("");
        if *is_group {
            if let Some(g) = groups.get_mut(who) {
                g.system.insert(permission.to_owned());
            }
        } else if let Some(u) = users.get_mut(who) {
            u.system.insert(permission.to_owned());
        }
    }
    for r in table("guacamole_user_permission").records() {
        let Some((who, is_group)) = r
            .get("entity_id")
            .copied()
            .flatten()
            .and_then(|id| entities.get(id))
        else {
            continue;
        };
        let permission = r.get("permission").copied().flatten().unwrap_or("");
        // Every user may READ themselves; the rest is administration.
        if permission != "READ" {
            other_permissions
                .entry(entity_label(who, *is_group))
                .or_default()
                .insert(format!("{permission} on users"));
        }
    }
    for (who, what) in other_permissions {
        notes.push(Note::left_out(
            who,
            format!(
                "{}: Salsa's admin roles administer targets and people, so nothing is granted \
                 for it",
                what.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ));
    }

    // Sharing profiles.
    let mut profiles: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for r in table("guacamole_sharing_profile").records() {
        let conn = r
            .get("primary_connection_id")
            .copied()
            .flatten()
            .and_then(|id| connections.get(id));
        if let (Some(conn), Some(Some(name))) = (conn, r.get("sharing_profile_name")) {
            profiles
                .entry(conn.name.clone())
                .or_default()
                .push(format!("\"{name}\""));
        }
    }
    for (conn, names) in profiles {
        notes.push(Note::changed(
            format!("connection \"{conn}\""),
            format!(
                "its sharing {} ({}): Salsa offers a join link on every session, read-only, to a \
                 person who signs in",
                if names.len() == 1 {
                    "profile"
                } else {
                    "profiles"
                },
                names.join(", ")
            ),
        ));
    }

    let mut summary = format!(
        "{}, {}, {}",
        label(connections.len(), "connection"),
        label(users.len(), "user"),
        label(groups.len(), "group")
    );
    if !folders.is_empty() {
        summary.push_str(&format!(", {}", label(folders.len(), "connection group")));
    }
    Ok(Export {
        source: match dump.dialect {
            Dialect::Postgres => Source::Postgres,
            Dialect::Mysql => Source::Mysql,
        },
        summary,
        connections: connections.into_values().collect(),
        users: users.into_values().collect(),
        groups: groups.into_values().collect(),
        connection_groups: folders
            .into_iter()
            .map(|(key, f)| ConnectionGroup {
                key,
                name: f.name,
                parent: f.parent,
                balancing: f.balancing,
            })
            .collect(),
        notes,
    })
}

fn entity_label(name: &str, group: bool) -> String {
    if group {
        format!("group \"{name}\"")
    } else {
        format!("user \"{name}\"")
    }
}
