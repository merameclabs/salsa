-- A person's ended runs, the last to end first (`Store::run_page`): a page of them reads its rows
-- by this index and no more, however many runs they have.
CREATE INDEX IF NOT EXISTS runs_ended ON runs(owner, ended_at);
