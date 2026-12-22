-- A node's own public URL: node_urls.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS node_urls (
  name TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  url TEXT COLLATE "C" NOT NULL,
  webtransport TEXT COLLATE "C"
);
