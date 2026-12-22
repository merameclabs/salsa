-- A person's Slack or Discord account, linked to their principal: one a chat
-- each way (a principal links one account of a chat, an account one principal). `user_id` is the
-- chat's id of them (Slack's U…, Discord's snowflake), `workspace` Slack's team id (empty on
-- Discord), `channel` the bot's direct-message channel with them, where Salsa sends what it tells
-- them. Times are Unix seconds.
CREATE TABLE IF NOT EXISTS chat_links (
  principal TEXT NOT NULL,
  chat TEXT NOT NULL,
  user_id TEXT NOT NULL,
  workspace TEXT NOT NULL,
  name TEXT NOT NULL,
  channel TEXT NOT NULL,
  linked_at INTEGER NOT NULL,
  PRIMARY KEY (principal, chat),
  UNIQUE (chat, user_id)
);
