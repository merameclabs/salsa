-- A target's earlier names: target_renames.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS target_renames (
  name TEXT COLLATE "C" NOT NULL,
  renamed_to TEXT COLLATE "C" NOT NULL,
  at BIGINT NOT NULL,
  PRIMARY KEY (renamed_to, name)
);
