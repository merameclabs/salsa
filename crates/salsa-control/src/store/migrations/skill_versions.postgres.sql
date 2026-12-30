-- What a skill said before each change of it: skill_versions.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS skill_versions (
  skill TEXT COLLATE "C" NOT NULL REFERENCES skills(name) ON DELETE CASCADE,
  version BIGINT NOT NULL,
  description TEXT COLLATE "C" NOT NULL,
  instructions TEXT COLLATE "C" NOT NULL,
  targets TEXT COLLATE "C" NOT NULL,
  inputs TEXT COLLATE "C" NOT NULL,
  written_at BIGINT NOT NULL,
  PRIMARY KEY (skill, version)
);
