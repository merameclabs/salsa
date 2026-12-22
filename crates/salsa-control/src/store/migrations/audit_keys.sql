-- The audit log's keys: one row for each entry of `audit`, by its `seq`, with
-- what the audit log's filters ask of it, in columns with an index each, so that a filter reads its
-- entries from an index rather than every entry's text. `audit` (the chain) is as it was.
--
-- `at` is the entry's time in Unix seconds, and `at_max` the newest `at` of the entries up to it:
-- it never goes back as `seq` goes on, so a time span is a span of `seq`. `late_max` is the most
-- any entry up to it was behind the newest before it (a clock that went back, a node behind
-- another). `who` is the actor in ASCII lower case, or what follows its last `/for:` (the user a
-- hosted client or a connector token acts for), and `family` the action up to its first dot, in
-- ASCII lower case: each a key that the filter's exact condition then narrows.
--
-- An entry appended once the table holds every entry before it gets its row in its own
-- transaction; until then, the edge fills it from the log, a batch at a time (`crate::audit`).
CREATE TABLE IF NOT EXISTS audit_keys (
  seq INTEGER PRIMARY KEY NOT NULL,
  at INTEGER NOT NULL,
  at_max INTEGER NOT NULL,
  late_max INTEGER NOT NULL,
  actor TEXT NOT NULL,
  who TEXT NOT NULL,
  action TEXT NOT NULL,
  family TEXT NOT NULL,
  subject TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS audit_keys_who ON audit_keys(who, seq);
CREATE INDEX IF NOT EXISTS audit_keys_action ON audit_keys(action, seq);
CREATE INDEX IF NOT EXISTS audit_keys_family ON audit_keys(family, seq);
CREATE INDEX IF NOT EXISTS audit_keys_subject ON audit_keys(subject, seq);
CREATE INDEX IF NOT EXISTS audit_keys_at_max ON audit_keys(at_max, seq);
