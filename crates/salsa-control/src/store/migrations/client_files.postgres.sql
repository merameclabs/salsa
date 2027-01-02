-- What a client target's Salsa client said of its computer's files: client_files.sql's, for
-- Postgres.
CREATE TABLE IF NOT EXISTS client_link_files (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES client_links(target) ON DELETE CASCADE,
  link TEXT COLLATE "C" NOT NULL,
  files TEXT COLLATE "C" NOT NULL
);
