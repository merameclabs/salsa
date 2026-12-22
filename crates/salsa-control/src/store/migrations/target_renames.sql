-- A target's earlier names (`crate::inventory`): each rename a row, the name the
-- target had, the one it was given and when (Unix seconds), the latest of a rename made twice.
-- What was kept under an earlier name, its recordings and its audit entries, is found under the
-- name it has now through these.
CREATE TABLE IF NOT EXISTS target_renames (
  name TEXT NOT NULL,
  renamed_to TEXT NOT NULL,
  at INTEGER NOT NULL,
  PRIMARY KEY (renamed_to, name)
);
