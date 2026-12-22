-- An rdp target's session hosts: rdp_session_hosts.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS target_rdp_session_hosts (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  hosts TEXT COLLATE "C" NOT NULL
);
