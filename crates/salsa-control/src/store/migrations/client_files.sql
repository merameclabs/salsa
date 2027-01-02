-- What a client target's Salsa client said of its computer's files as it made the link `link`
-- (`crate::salsa_client`): `on`, or `off` when it offers none. An older client says nothing, and an
-- older node writes no row, so the row counts only for the link it names: a target whose row is
-- missing, or names another link than `client_links` does, has a client too old for files. It goes
-- with its link's row.
CREATE TABLE IF NOT EXISTS client_link_files (
  target TEXT PRIMARY KEY NOT NULL REFERENCES client_links(target) ON DELETE CASCADE,
  link TEXT NOT NULL,
  files TEXT NOT NULL
);
