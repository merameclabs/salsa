-- A target's field templates: field_templates.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS field_templates (
  target TEXT COLLATE "C" NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  name TEXT COLLATE "C" NOT NULL,
  body BYTEA NOT NULL,
  created_at BIGINT NOT NULL,
  PRIMARY KEY (target, name)
);
