-- An rdp target's sound turned off: rdp_audio_off.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS target_rdp_audio_off (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE
);
