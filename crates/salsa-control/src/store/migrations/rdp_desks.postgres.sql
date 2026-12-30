-- The Windows session an rdp target's account was last seen in: rdp_desks.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS rdp_desks (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  host TEXT COLLATE "C" NOT NULL,
  port BIGINT NOT NULL,
  logon BIGINT NOT NULL,
  keyboard TEXT COLLATE "C" NOT NULL
);
