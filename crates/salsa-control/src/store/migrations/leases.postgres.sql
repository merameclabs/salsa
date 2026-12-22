-- What one node does for the instance: leases.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS leases (
  name TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  node TEXT COLLATE "C" NOT NULL,
  until_ms BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS siem_cursor (
  address TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  delivered BIGINT NOT NULL
);
