-- An rdp or vnc target's files connection: `via`, the ssh target of the inventory whose SFTP moves
-- its files. A target without a row has none. It follows both targets' renames and goes with
-- either: the server refuses to remove an ssh target that one names, and an older node, which
-- doesn't know of them, takes the connection away with it.
CREATE TABLE IF NOT EXISTS target_files_via (
  target TEXT PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  via TEXT NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE
);
CREATE INDEX IF NOT EXISTS target_files_via_via ON target_files_via (via);
