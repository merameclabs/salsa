-- Speech to text: speech.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS speech (
  id BIGINT PRIMARY KEY CHECK (id = 1),
  provider TEXT COLLATE "C" NOT NULL REFERENCES providers(name) ON DELETE CASCADE,
  model TEXT COLLATE "C" NOT NULL,
  updated_at BIGINT NOT NULL
);
