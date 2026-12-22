-- A target's field templates: the fields an agent's
-- type_secret may type into without a person's confirmation, where a policy allows it, one row
-- per target and name. `body` is sealed by the edge: the field, the screen's size and the hashes
-- of the tiles that must be as they were. Times are Unix seconds.
CREATE TABLE IF NOT EXISTS field_templates (
  target TEXT NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  name TEXT NOT NULL,
  body BLOB NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (target, name)
);
