-- The audit log's keys: audit_keys.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS audit_keys (
  seq BIGINT PRIMARY KEY NOT NULL,
  at BIGINT NOT NULL,
  at_max BIGINT NOT NULL,
  late_max BIGINT NOT NULL,
  actor TEXT COLLATE "C" NOT NULL,
  who TEXT COLLATE "C" NOT NULL,
  action TEXT COLLATE "C" NOT NULL,
  family TEXT COLLATE "C" NOT NULL,
  subject TEXT COLLATE "C" NOT NULL
);
CREATE INDEX IF NOT EXISTS audit_keys_who ON audit_keys(who, seq);
CREATE INDEX IF NOT EXISTS audit_keys_action ON audit_keys(action, seq);
CREATE INDEX IF NOT EXISTS audit_keys_family ON audit_keys(family, seq);
CREATE INDEX IF NOT EXISTS audit_keys_subject ON audit_keys(subject, seq);
CREATE INDEX IF NOT EXISTS audit_keys_at_max ON audit_keys(at_max, seq);
