-- What a skill said before each change of it: its newest skills::MAX_VERSIONS earlier versions, so
-- that a person can read one and bring it back. Written as a change overwrites the version, never
-- changed after, and gone with its skill. Its roles aren't kept: who a skill is shared with is no
-- part of what it says.
CREATE TABLE IF NOT EXISTS skill_versions (
  skill TEXT NOT NULL REFERENCES skills(name) ON DELETE CASCADE,
  version INTEGER NOT NULL,
  description TEXT NOT NULL,
  instructions TEXT NOT NULL,
  targets TEXT NOT NULL,
  inputs TEXT NOT NULL,
  written_at INTEGER NOT NULL,
  PRIMARY KEY (skill, version)
);
