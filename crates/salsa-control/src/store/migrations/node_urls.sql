-- A node's own public URL: one row for each node whose `[node] url` names one, by
-- the node's name, which its start writes (and a start without one deletes). A ticket for a session
-- that node holds names this URL, so that the page connects straight to it, with no second hop.
-- `webtransport` is the SHA-256 (lowercase hex) of the certificate its QUIC serves now, which the
-- ticket offers to pin: NULL when it serves no WebTransport. The node writes it again when the
-- certificate is replaced. A table of its own, not a column of `nodes`, so that a store lowered by
-- hand (which keeps its tables) runs this again.
CREATE TABLE IF NOT EXISTS node_urls (
  name TEXT PRIMARY KEY NOT NULL,
  url TEXT NOT NULL,
  webtransport TEXT
);
