-- Sign-ins by Guacamole's encrypted JSON: guacamole_json.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS guacamole_json_sign_ins (
  id TEXT COLLATE "C" PRIMARY KEY,
  username TEXT COLLATE "C" NOT NULL,
  key_id TEXT COLLATE "C" NOT NULL,
  address TEXT COLLATE "C" NOT NULL,
  token_sha256 BYTEA UNIQUE,
  session_sha256 BYTEA UNIQUE,
  created_at BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  token_spent_at BIGINT,
  ended_at BIGINT
);
CREATE INDEX IF NOT EXISTS guacamole_json_sign_ins_expires ON guacamole_json_sign_ins(expires_at);
CREATE TABLE IF NOT EXISTS guacamole_json_targets (
  target TEXT COLLATE "C" PRIMARY KEY,
  sign_in TEXT COLLATE "C" NOT NULL REFERENCES guacamole_json_sign_ins(id) ON DELETE CASCADE,
  connection TEXT COLLATE "C" NOT NULL
);
CREATE INDEX IF NOT EXISTS guacamole_json_targets_sign_in ON guacamole_json_targets(sign_in);
