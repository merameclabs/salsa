-- Speech to text: the LLM provider an admin chose to transcribe what
-- a person says aloud, and the model it does so with, one row at most (`id` 1); none is off.
-- Removing the provider removes the row. Times are Unix seconds.
CREATE TABLE IF NOT EXISTS speech (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  provider TEXT NOT NULL REFERENCES providers(name) ON DELETE CASCADE,
  model TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
