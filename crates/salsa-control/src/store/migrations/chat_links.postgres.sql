-- A person's Slack or Discord account: chat_links.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS chat_links (
  principal TEXT COLLATE "C" NOT NULL,
  chat TEXT COLLATE "C" NOT NULL,
  user_id TEXT COLLATE "C" NOT NULL,
  workspace TEXT COLLATE "C" NOT NULL,
  name TEXT COLLATE "C" NOT NULL,
  channel TEXT COLLATE "C" NOT NULL,
  linked_at BIGINT NOT NULL,
  PRIMARY KEY (principal, chat),
  UNIQUE (chat, user_id)
);
