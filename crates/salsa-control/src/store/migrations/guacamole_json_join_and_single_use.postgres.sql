-- Guacamole's JSON `id`, `join` and `singleUse`: guacamole_json_join_and_single_use.sql's, for
-- Postgres.
CREATE TABLE IF NOT EXISTS guacamole_json_target_uses (
  target TEXT COLLATE "C" PRIMARY KEY,
  sign_in TEXT COLLATE "C" NOT NULL REFERENCES guacamole_json_sign_ins(id) ON DELETE CASCADE,
  join_id TEXT COLLATE "C",
  single_use BIGINT NOT NULL,
  spent_at BIGINT,
  session TEXT COLLATE "C"
);
CREATE INDEX IF NOT EXISTS guacamole_json_target_uses_join ON guacamole_json_target_uses(join_id);
CREATE INDEX IF NOT EXISTS guacamole_json_target_uses_sign_in ON guacamole_json_target_uses(sign_in);
CREATE TABLE IF NOT EXISTS guacamole_json_blobs (
  sign_in TEXT COLLATE "C" PRIMARY KEY REFERENCES guacamole_json_sign_ins(id) ON DELETE CASCADE,
  blob_sha256 BYTEA NOT NULL,
  expires_at BIGINT
);
CREATE TABLE IF NOT EXISTS guacamole_json_joins (
  sign_in TEXT COLLATE "C" NOT NULL REFERENCES guacamole_json_sign_ins(id) ON DELETE CASCADE,
  connection TEXT COLLATE "C" NOT NULL,
  join_id TEXT COLLATE "C" NOT NULL,
  read_only BIGINT NOT NULL,
  PRIMARY KEY (sign_in, connection)
);
CREATE TABLE IF NOT EXISTS guacamole_json_spent (
  blob_sha256 BYTEA PRIMARY KEY,
  expires_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS guacamole_json_spent_expires ON guacamole_json_spent(expires_at);
