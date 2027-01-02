//! The store's schema on Postgres.
//!
//! A Postgres store was never at a version before [`BASELINE_VERSION`]: a new one gets
//! [`BASELINE`], the whole schema as SQLite's migrations 1 to 28 leave it, in one step. From
//! there on a migration is written twice, for SQLite in `store.rs` and for Postgres in
//! [`MIGRATIONS`] (since `store.rs`'s `NUMBERED`, as `store/migrations/NAME.postgres.sql`), and
//! the two lists are one length by their types: a migration for one store only doesn't compile. `schema_is_the_same_on_both_stores` holds the result: the same tables,
//! columns, keys and indexes on both.
//!
//! How SQLite's schema reads here:
//!
//! - `INTEGER` is `BIGINT` (SQLite's integers are 64 bits wide) and `BLOB` is `BYTEA`.
//! - Every text column is `COLLATE "C"`: it sorts and compares by its bytes, as SQLite's does,
//!   whatever the database's own collation.
//! - `targets.user` is `"user"`, a reserved word here (the seam quotes it in every statement).
//! - `kills.seq`, a key SQLite assigns, is an identity column, as `approvals.seq` and
//!   `client_events.seq` are. Kills are written one at a
//!   time on both stores (the seam's writer lock), so a later kill has a higher `seq`.
//! - `rowid`, which SQLite gives every row and four modules order by (the order rows were
//!   written in, within one second), is an identity column of those tables here:
//!   `oauth_grants`, `connector_tokens`, `runs` and `push_subscriptions`.
//! - The version is the one row of `salsa_schema`, where SQLite has `PRAGMA user_version`.

use super::migration;

/// The schema version [`BASELINE`] makes.
pub(crate) const BASELINE_VERSION: usize = 28;

/// The table that holds a Postgres store's schema version, one row.
pub(crate) const VERSION_TABLE: &str = "salsa_schema";

/// The statements that bring a Postgres store from version `BASELINE_VERSION + N` to the next,
/// in order: the Postgres half of each of `store.rs`'s migrations after the baseline. A new one
/// is a line at the end, `migration!("NAME", postgres),`, in the order of `store.rs`'s list. None
/// writes the version: the runner does, once, at the end.
#[rustfmt::skip]
pub(crate) const MIGRATIONS: [&str; super::MIGRATIONS.len() - BASELINE_VERSION] = [
    SCHEMA_V29, SCHEMA_V30, SCHEMA_V31, SCHEMA_V32, SCHEMA_V33, SCHEMA_V34, SCHEMA_V35, SCHEMA_V36,
    SCHEMA_V37, SCHEMA_V38, SCHEMA_V39, SCHEMA_V40, SCHEMA_V41, SCHEMA_V42, SCHEMA_V43, SCHEMA_V44,
    SCHEMA_V45,
    // Named by what they add, one a line, in the order they were added:
    migration!("recordings", postgres),
    migration!("leases", postgres),
    migration!("client_keys", postgres),
    migration!("audit_keys", postgres),
    migration!("node_drains", postgres),
    migration!("recording_names", postgres),
    migration!("instance_files", postgres),
    migration!("chat_links", postgres),
    migration!("rdp_session_hosts", postgres),
    migration!("recording_names_without_runs", postgres),
    migration!("field_templates", postgres),
    migration!("speech", postgres),
    migration!("job_withheld", postgres),
    migration!("access_changes", postgres),
    migration!("run_heads", postgres),
    migration!("target_renames", postgres),
    migration!("guacamole_json", postgres),
    migration!("guacamole_json_join_and_single_use", postgres),
    migration!("rdp_audio_off", postgres),
    migration!("node_urls", postgres),
    migration!("two_versions", postgres),
    migration!("people_pages", postgres),
    migration!("client_updates", postgres),
    migration!("rdp_desks", postgres),
    migration!("skill_versions", postgres),
    migration!("run_keys", postgres),
    migration!("runs_ended", postgres),
    migration!("client_files", postgres),
    migration!("files_via", postgres),
];

/// Version 29's changes: `store.rs`'s `SCHEMA_V29`.
const SCHEMA_V29: &str = r#"
CREATE TABLE IF NOT EXISTS login_session_addresses (
  token_sha256 BYTEA PRIMARY KEY NOT NULL
    REFERENCES login_sessions(token_sha256) ON DELETE CASCADE,
  address TEXT COLLATE "C" NOT NULL
);"#;

/// Version 30's changes: `store.rs`'s `SCHEMA_V30`.
const SCHEMA_V30: &str = r#"
CREATE TABLE IF NOT EXISTS nodes (
  name TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  id TEXT COLLATE "C" NOT NULL,
  machine TEXT COLLATE "C" NOT NULL,
  address TEXT COLLATE "C" NOT NULL,
  version TEXT COLLATE "C" NOT NULL,
  schema_version BIGINT NOT NULL,
  started_at BIGINT NOT NULL,
  seen_at BIGINT NOT NULL,
  clock_offset_ms BIGINT NOT NULL,
  sessions BIGINT NOT NULL,
  desktops BIGINT NOT NULL,
  encode_units BIGINT NOT NULL,
  stopped_at BIGINT NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS session_nodes (
  session TEXT COLLATE "C" PRIMARY KEY NOT NULL
    REFERENCES open_sessions(session) ON DELETE CASCADE,
  node TEXT COLLATE "C" NOT NULL
);
CREATE TABLE IF NOT EXISTS run_nodes (
  run TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  node TEXT COLLATE "C" NOT NULL
);
CREATE TABLE IF NOT EXISTS sandbox_nodes (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  node TEXT COLLATE "C" NOT NULL
);"#;

/// Version 31's changes: `store.rs`'s `SCHEMA_V31`.
const SCHEMA_V31: &str = r#"
CREATE TABLE IF NOT EXISTS instance (
  one BIGINT PRIMARY KEY NOT NULL CHECK (one = 1),
  key_id TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS vault_entries (
  name TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  sealed BYTEA,
  seq BIGINT NOT NULL,
  node TEXT COLLATE "C" NOT NULL,
  updated_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS vault_entries_seq ON vault_entries(seq);
CREATE TABLE IF NOT EXISTS join_tokens (
  id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  bundle BYTEA,
  created_at BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  used_at BIGINT,
  used_by TEXT COLLATE "C"
);"#;

/// Version 32's changes: `store.rs`'s `SCHEMA_V32`.
const SCHEMA_V32: &str = r#"
CREATE TABLE IF NOT EXISTS target_clipboard (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  formats TEXT COLLATE "C" NOT NULL,
  max_image_bytes BIGINT NOT NULL
);"#;

/// Version 33's changes: `store.rs`'s `SCHEMA_V33`.
const SCHEMA_V33: &str = r#"
CREATE TABLE IF NOT EXISTS node_keys (
  name TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  id TEXT COLLATE "C" NOT NULL,
  kid TEXT COLLATE "C" NOT NULL,
  public_key BYTEA NOT NULL,
  added_at BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS removed_nodes (
  id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  name TEXT COLLATE "C" NOT NULL,
  kid TEXT COLLATE "C" NOT NULL,
  removed_at BIGINT NOT NULL
);"#;

/// Version 34's changes: `store.rs`'s `SCHEMA_V34`.
const SCHEMA_V34: &str = r#"
CREATE TABLE IF NOT EXISTS signing_keys (
  purpose TEXT COLLATE "C" NOT NULL,
  public_key BYTEA NOT NULL,
  owner TEXT COLLATE "C" NOT NULL,
  ends_at BIGINT NOT NULL,
  PRIMARY KEY (purpose, public_key)
);
CREATE TABLE IF NOT EXISTS spent_once (
  kind TEXT COLLATE "C" NOT NULL,
  id BYTEA NOT NULL,
  ends_at BIGINT NOT NULL,
  PRIMARY KEY (kind, id)
);
CREATE TABLE IF NOT EXISTS held (
  kind TEXT COLLATE "C" NOT NULL,
  id BYTEA NOT NULL,
  body BYTEA NOT NULL,
  ends_at BIGINT NOT NULL,
  PRIMARY KEY (kind, id)
);"#;

/// Version 35's changes: `store.rs`'s `SCHEMA_V35`.
const SCHEMA_V35: &str = r#"
CREATE TABLE IF NOT EXISTS agent_nodes (
  handle TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  node TEXT COLLATE "C" NOT NULL,
  principal TEXT COLLATE "C" NOT NULL,
  run TEXT COLLATE "C" NOT NULL,
  open_key TEXT COLLATE "C",
  target TEXT COLLATE "C" NOT NULL,
  idle_ttl_ms BIGINT NOT NULL,
  created BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS agent_nodes_open_key ON agent_nodes(open_key);
CREATE INDEX IF NOT EXISTS agent_nodes_principal ON agent_nodes(principal);"#;

/// Version 36's changes: `store.rs`'s `SCHEMA_V36`.
const SCHEMA_V36: &str = r#"
CREATE TABLE IF NOT EXISTS run_cards (
  run TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  card TEXT COLLATE "C" NOT NULL
);
CREATE INDEX IF NOT EXISTS runs_owner ON runs(owner, created_at);
CREATE INDEX IF NOT EXISTS runs_state ON runs(state, owner);"#;

/// Version 37's changes: `store.rs`'s `SCHEMA_V37`.
const SCHEMA_V37: &str = r#"
CREATE TABLE IF NOT EXISTS approvals (
  seq BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
  id TEXT COLLATE "C" NOT NULL UNIQUE,
  approver TEXT COLLATE "C" NOT NULL,
  principal TEXT COLLATE "C" NOT NULL,
  run TEXT COLLATE "C" NOT NULL,
  handle TEXT COLLATE "C" NOT NULL,
  tool TEXT COLLATE "C" NOT NULL,
  args TEXT COLLATE "C" NOT NULL,
  node TEXT COLLATE "C" NOT NULL,
  status TEXT COLLATE "C" NOT NULL,
  created_ms BIGINT NOT NULL,
  expires_ms BIGINT NOT NULL,
  decided_ms BIGINT,
  body BYTEA NOT NULL,
  screen BYTEA
);
CREATE INDEX IF NOT EXISTS approvals_approver ON approvals(approver, status);
CREATE INDEX IF NOT EXISTS approvals_principal ON approvals(principal, status);
CREATE INDEX IF NOT EXISTS approvals_node ON approvals(node, status);"#;

/// Version 38's changes: `store.rs`'s `SCHEMA_V38`.
const SCHEMA_V38: &str = r#"
CREATE TABLE IF NOT EXISTS embed_events (
  seq BIGINT PRIMARY KEY,
  owner TEXT COLLATE "C" NOT NULL,
  node TEXT COLLATE "C" NOT NULL,
  body BYTEA NOT NULL
);
CREATE INDEX IF NOT EXISTS embed_events_owner ON embed_events(owner, seq);
CREATE TABLE IF NOT EXISTS embed_sessions (
  session TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  owner TEXT COLLATE "C" NOT NULL,
  node TEXT COLLATE "C" NOT NULL,
  seq BIGINT NOT NULL,
  body BYTEA NOT NULL
);
CREATE INDEX IF NOT EXISTS embed_sessions_owner ON embed_sessions(owner, seq);
CREATE INDEX IF NOT EXISTS embed_sessions_node ON embed_sessions(node);
CREATE TABLE IF NOT EXISTS embed_marks (
  name TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  seq BIGINT NOT NULL
);"#;

/// Version 39's changes: `store.rs`'s `SCHEMA_V39`.
const SCHEMA_V39: &str = r#"
CREATE TABLE IF NOT EXISTS agent_cards (
  handle TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES agent_nodes(handle) ON DELETE CASCADE,
  person TEXT COLLATE "C" NOT NULL,
  card TEXT COLLATE "C" NOT NULL
);
CREATE INDEX IF NOT EXISTS agent_cards_person ON agent_cards(person);"#;

/// Version 40's changes: `store.rs`'s `SCHEMA_V40`.
const SCHEMA_V40: &str = r#"
CREATE TABLE IF NOT EXISTS client_links (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES clients(target) ON DELETE CASCADE,
  node TEXT COLLATE "C" NOT NULL,
  link TEXT COLLATE "C" NOT NULL,
  seq BIGINT NOT NULL,
  since BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS client_links_node ON client_links(node);
CREATE TABLE IF NOT EXISTS client_events (
  seq BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
  target TEXT COLLATE "C" NOT NULL,
  kind TEXT COLLATE "C" NOT NULL,
  node TEXT COLLATE "C" NOT NULL,
  link TEXT COLLATE "C" NOT NULL,
  at BIGINT NOT NULL
);"#;

/// Version 41's changes: `store.rs`'s `SCHEMA_V41`.
const SCHEMA_V41: &str = r#"
CREATE TABLE IF NOT EXISTS node_losses (
  name TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  started_at BIGINT NOT NULL,
  given_up_at BIGINT NOT NULL,
  by_node TEXT COLLATE "C" NOT NULL
);
CREATE TABLE IF NOT EXISTS lost_sessions (
  session TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  actor TEXT COLLATE "C" NOT NULL,
  node TEXT COLLATE "C" NOT NULL,
  lost_at BIGINT NOT NULL
);"#;

/// Version 42's changes: `store.rs`'s `SCHEMA_V42`.
const SCHEMA_V42: &str = r#"
CREATE TABLE IF NOT EXISTS recent_targets (
  actor TEXT COLLATE "C" NOT NULL,
  target TEXT COLLATE "C" NOT NULL,
  at TEXT COLLATE "C" NOT NULL,
  seq BIGINT NOT NULL,
  PRIMARY KEY (actor, target)
);
CREATE INDEX IF NOT EXISTS recent_targets_actor ON recent_targets(actor, seq);
CREATE INDEX IF NOT EXISTS targets_kind ON targets(kind, name);
INSERT INTO recent_targets (actor, target, at, seq)
SELECT DISTINCT ON (actor, target) actor, target, at, seq FROM (
  SELECT seq, e ->> 'actor' AS actor, e -> 'detail' ->> 'target' AS target, e ->> 'at' AS at
  FROM (SELECT seq, entry::jsonb AS e FROM audit) entries
  WHERE e ->> 'action' = 'session.opened' AND e -> 'detail' ->> 'kind' IN ('terminal', 'desktop')
) opened
WHERE actor IS NOT NULL AND target IS NOT NULL AND at IS NOT NULL
ORDER BY actor, target, seq DESC
ON CONFLICT DO NOTHING;"#;

/// Version 43's changes: `store.rs`'s `SCHEMA_V43`.
const SCHEMA_V43: &str = r#"
CREATE TABLE IF NOT EXISTS agent_claims (
  id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  principal TEXT COLLATE "C" NOT NULL,
  node TEXT COLLATE "C" NOT NULL,
  at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS agent_claims_principal ON agent_claims(principal);
CREATE TABLE IF NOT EXISTS agent_buckets (
  principal TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  left_milli BIGINT NOT NULL,
  at BIGINT NOT NULL
);"#;

/// Version 44's changes: `store.rs`'s `SCHEMA_V44`.
const SCHEMA_V44: &str = r#"
CREATE TABLE IF NOT EXISTS target_groups (
  path TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  parent TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS target_groups_parent ON target_groups(parent, path);
CREATE TABLE IF NOT EXISTS target_group_roles (
  path TEXT COLLATE "C" NOT NULL REFERENCES target_groups(path) ON DELETE CASCADE ON UPDATE CASCADE,
  role TEXT COLLATE "C" NOT NULL,
  PRIMARY KEY (path, role)
);
CREATE INDEX IF NOT EXISTS target_group_roles_role ON target_group_roles(role, path);
CREATE TABLE IF NOT EXISTS target_group_members (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  path TEXT COLLATE "C" NOT NULL REFERENCES target_groups(path) ON UPDATE CASCADE
);
CREATE INDEX IF NOT EXISTS target_group_members_path ON target_group_members(path, target);"#;

/// Version 45's changes: `store.rs`'s `SCHEMA_V45`.
const SCHEMA_V45: &str = r#"
CREATE TABLE IF NOT EXISTS rdp_legacy (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  host TEXT COLLATE "C" NOT NULL,
  port BIGINT NOT NULL,
  legacy BIGINT NOT NULL,
  seen_at BIGINT NOT NULL
);"#;

/// Version 28's schema, whole.
pub(crate) const BASELINE: &str = r#"
CREATE TABLE targets (
  name TEXT COLLATE "C" PRIMARY KEY,
  kind TEXT COLLATE "C" NOT NULL,
  host TEXT COLLATE "C" NOT NULL,
  port BIGINT NOT NULL,
  "user" TEXT COLLATE "C" NOT NULL,
  host_key_sha256 TEXT COLLATE "C" NOT NULL,
  max_sessions BIGINT NOT NULL,
  sudo_path TEXT COLLATE "C" NOT NULL,
  osc52 TEXT COLLATE "C" NOT NULL,
  osc8_schemes TEXT COLLATE "C" NOT NULL,
  source TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL,
  updated_at BIGINT NOT NULL,
  host_ca TEXT COLLATE "C" NOT NULL DEFAULT '',
  password_ref TEXT COLLATE "C" NOT NULL DEFAULT '',
  tags TEXT COLLATE "C" NOT NULL DEFAULT '[]',
  clipboard TEXT COLLATE "C" NOT NULL DEFAULT 'both',
  clipboard_max_bytes BIGINT NOT NULL DEFAULT 1048576,
  rdp_auth TEXT COLLATE "C" NOT NULL DEFAULT 'ntlm',
  rdp_kdc TEXT COLLATE "C" NOT NULL DEFAULT '',
  rdp_kdc_cert_sha256 TEXT COLLATE "C" NOT NULL DEFAULT '',
  rdp_realm TEXT COLLATE "C" NOT NULL DEFAULT '',
  rdp_spn_host TEXT COLLATE "C" NOT NULL DEFAULT '',
  rdp_credentials TEXT COLLATE "C" NOT NULL DEFAULT 'vault',
  rdp_logon TEXT COLLATE "C" NOT NULL DEFAULT 'delegate',
  ws_url TEXT COLLATE "C" NOT NULL DEFAULT '',
  ws_headers TEXT COLLATE "C" NOT NULL DEFAULT '[]',
  ws_cert_sha256 TEXT COLLATE "C" NOT NULL DEFAULT '',
  owner TEXT COLLATE "C" NOT NULL DEFAULT '',
  expires_at BIGINT NOT NULL DEFAULT 0);
CREATE TABLE target_roles (
  target TEXT COLLATE "C" NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  role TEXT COLLATE "C" NOT NULL,
  PRIMARY KEY (target, role));
CREATE TABLE users (
  id TEXT COLLATE "C" PRIMARY KEY,
  issuer TEXT COLLATE "C" NOT NULL,
  subject TEXT COLLATE "C" NOT NULL,
  email TEXT COLLATE "C",
  email_verified BIGINT NOT NULL,
  name TEXT COLLATE "C",
  created_at BIGINT NOT NULL,
  last_login_at BIGINT NOT NULL,
  passkey_handle BYTEA,
  UNIQUE (issuer, subject));
CREATE TABLE role_grants (
  email TEXT COLLATE "C" NOT NULL,
  role TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL,
  PRIMARY KEY (email, role));
CREATE TABLE login_sessions (
  token_sha256 BYTEA PRIMARY KEY,
  user_id TEXT COLLATE "C" NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  method TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL,
  expires_at BIGINT NOT NULL);
CREATE TABLE passkeys (
  id TEXT COLLATE "C" PRIMARY KEY,
  user_id TEXT COLLATE "C" NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  credential_id BYTEA NOT NULL UNIQUE,
  passkey TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL,
  last_used_at BIGINT);
CREATE TABLE service_principals (
  id TEXT COLLATE "C" PRIMARY KEY,
  name TEXT COLLATE "C" NOT NULL UNIQUE,
  jwk TEXT COLLATE "C" NOT NULL,
  jkt TEXT COLLATE "C" NOT NULL UNIQUE,
  created_at BIGINT NOT NULL);
CREATE TABLE principal_roles (
  principal TEXT COLLATE "C" NOT NULL REFERENCES service_principals(id) ON DELETE CASCADE,
  role TEXT COLLATE "C" NOT NULL,
  PRIMARY KEY (principal, role));
CREATE TABLE audit (
  seq BIGINT PRIMARY KEY,
  entry TEXT COLLATE "C" NOT NULL,
  hash BYTEA NOT NULL);
CREATE TABLE oauth_clients (
  id TEXT COLLATE "C" PRIMARY KEY,
  client_id TEXT COLLATE "C" NOT NULL UNIQUE,
  kind TEXT COLLATE "C" NOT NULL,
  name TEXT COLLATE "C" NOT NULL,
  redirect_uris TEXT COLLATE "C" NOT NULL,
  refresh BIGINT NOT NULL,
  created_at BIGINT NOT NULL,
  updated_at BIGINT NOT NULL);
CREATE TABLE oauth_grants (
  id TEXT COLLATE "C" PRIMARY KEY,
  user_id TEXT COLLATE "C" NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  client TEXT COLLATE "C" NOT NULL REFERENCES oauth_clients(id) ON DELETE CASCADE,
  assurance TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL,
  last_used_at BIGINT,
  targets TEXT COLLATE "C",
  rowid BIGINT GENERATED ALWAYS AS IDENTITY,
  UNIQUE (user_id, client));
CREATE TABLE oauth_refresh_tokens (
  token_sha256 BYTEA PRIMARY KEY,
  grant_id TEXT COLLATE "C" NOT NULL REFERENCES oauth_grants(id) ON DELETE CASCADE,
  assurance TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  used_at BIGINT);
CREATE TABLE connector_tokens (
  id TEXT COLLATE "C" PRIMARY KEY,
  token_sha256 BYTEA NOT NULL UNIQUE,
  user_id TEXT COLLATE "C" NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  name TEXT COLLATE "C" NOT NULL,
  audience TEXT COLLATE "C" NOT NULL,
  tools TEXT COLLATE "C" NOT NULL,
  targets TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  last_used_at BIGINT,
  rowid BIGINT GENERATED ALWAYS AS IDENTITY);
CREATE TABLE jobs (
  job TEXT COLLATE "C" PRIMARY KEY,
  target TEXT COLLATE "C" NOT NULL,
  owner TEXT COLLATE "C" NOT NULL,
  run TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL);
CREATE TABLE policies (
  version BIGINT PRIMARY KEY,
  sha256 TEXT COLLATE "C" NOT NULL,
  text TEXT COLLATE "C" NOT NULL,
  set_at BIGINT NOT NULL,
  set_by TEXT COLLATE "C" NOT NULL);
CREATE TABLE kills (
  seq BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
  principal TEXT COLLATE "C" NOT NULL,
  action TEXT COLLATE "C" NOT NULL,
  at BIGINT NOT NULL,
  by TEXT COLLATE "C" NOT NULL,
  reason TEXT COLLATE "C" NOT NULL,
  done_at BIGINT,
  outcome TEXT COLLATE "C");
CREATE TABLE open_sessions (
  session TEXT COLLATE "C" PRIMARY KEY,
  actor TEXT COLLATE "C" NOT NULL,
  kind TEXT COLLATE "C" NOT NULL,
  opened_seq BIGINT NOT NULL);
CREATE TABLE preferences (
  principal TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  document TEXT COLLATE "C" NOT NULL,
  updated_at BIGINT NOT NULL);
CREATE TABLE disabled_users (
  user_id TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  disabled_at BIGINT NOT NULL,
  disabled_by TEXT COLLATE "C" NOT NULL);
CREATE TABLE first_run (
  id BIGINT PRIMARY KEY CHECK (id = 1),
  user_id TEXT COLLATE "C" NOT NULL,
  done_at BIGINT NOT NULL);
CREATE TABLE providers (
  name TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  kind TEXT COLLATE "C" NOT NULL,
  model TEXT COLLATE "C" NOT NULL,
  base_url TEXT COLLATE "C" NOT NULL,
  run_tokens BIGINT NOT NULL,
  key_updated_at BIGINT NOT NULL,
  updated_at BIGINT NOT NULL);
CREATE TABLE provider_roles (
  provider TEXT COLLATE "C" NOT NULL REFERENCES providers(name) ON DELETE CASCADE,
  role TEXT COLLATE "C" NOT NULL,
  PRIMARY KEY (provider, role));
CREATE TABLE invitations (
  id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  code_sha256 BYTEA NOT NULL UNIQUE,
  email TEXT COLLATE "C" NOT NULL,
  name TEXT COLLATE "C" NOT NULL,
  roles TEXT COLLATE "C" NOT NULL,
  created_by TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  used_at BIGINT,
  user_id TEXT COLLATE "C",
  withdrawn_at BIGINT,
  withdrawn_by TEXT COLLATE "C");
CREATE TABLE runs (
  id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  owner TEXT COLLATE "C" NOT NULL,
  spec TEXT COLLATE "C" NOT NULL,
  state TEXT COLLATE "C" NOT NULL,
  tokens BIGINT NOT NULL,
  created_at BIGINT NOT NULL,
  ended_at BIGINT,
  stopped_by TEXT COLLATE "C",
  unread TEXT COLLATE "C" NOT NULL,
  wait TEXT COLLATE "C",
  saved BYTEA,
  rowid BIGINT GENERATED ALWAYS AS IDENTITY);
CREATE TABLE run_events (
  run TEXT COLLATE "C" NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  seq BIGINT NOT NULL,
  event TEXT COLLATE "C" NOT NULL,
  PRIMARY KEY (run, seq));
CREATE TABLE skills (
  name TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  owner TEXT COLLATE "C" NOT NULL,
  description TEXT COLLATE "C" NOT NULL,
  instructions TEXT COLLATE "C" NOT NULL,
  targets TEXT COLLATE "C" NOT NULL,
  inputs TEXT COLLATE "C" NOT NULL,
  version BIGINT NOT NULL,
  created_at BIGINT NOT NULL,
  updated_at BIGINT NOT NULL);
CREATE TABLE skill_roles (
  skill TEXT COLLATE "C" NOT NULL REFERENCES skills(name) ON DELETE CASCADE,
  role TEXT COLLATE "C" NOT NULL,
  PRIMARY KEY (skill, role));
CREATE TABLE push_subscriptions (
  id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  principal TEXT COLLATE "C" NOT NULL,
  endpoint TEXT COLLATE "C" NOT NULL UNIQUE,
  p256dh BYTEA NOT NULL,
  auth BYTEA NOT NULL,
  user_agent TEXT COLLATE "C" NOT NULL,
  created_at BIGINT NOT NULL,
  rowid BIGINT GENERATED ALWAYS AS IDENTITY);
CREATE TABLE teams_links (
  principal TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  user_id TEXT COLLATE "C" NOT NULL UNIQUE,
  aad_object_id TEXT COLLATE "C" NOT NULL,
  name TEXT COLLATE "C" NOT NULL,
  tenant TEXT COLLATE "C" NOT NULL,
  service_url TEXT COLLATE "C" NOT NULL,
  conversation TEXT COLLATE "C" NOT NULL,
  linked_at BIGINT NOT NULL);
CREATE TABLE provider_cas (
  provider TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES providers(name) ON DELETE CASCADE,
  certificates TEXT COLLATE "C" NOT NULL);
CREATE TABLE clients (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES targets(name) ON DELETE CASCADE,
  code_sha256 BYTEA,
  code_expires_at BIGINT NOT NULL DEFAULT 0,
  token_sha256 BYTEA UNIQUE,
  hostname TEXT COLLATE "C" NOT NULL DEFAULT '',
  enrolled_at BIGINT NOT NULL DEFAULT 0);
CREATE TABLE target_files (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  mode TEXT COLLATE "C" NOT NULL);
CREATE TABLE client_shells (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE);
CREATE TABLE mail_server (
  id BIGINT PRIMARY KEY CHECK (id = 1),
  host TEXT COLLATE "C" NOT NULL,
  port BIGINT NOT NULL,
  security TEXT COLLATE "C" NOT NULL,
  user_name TEXT COLLATE "C" NOT NULL DEFAULT '',
  from_address TEXT COLLATE "C" NOT NULL,
  password_updated_at BIGINT NOT NULL DEFAULT 0,
  updated_at BIGINT NOT NULL);
CREATE TABLE target_rdp_class (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  class TEXT COLLATE "C" NOT NULL);
CREATE TABLE rdp_readiness (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  host TEXT COLLATE "C" NOT NULL,
  port BIGINT NOT NULL,
  avc BIGINT,
  h264 BIGINT,
  reset_text BIGINT,
  reset_video BIGINT,
  probed_at BIGINT NOT NULL);
CREATE INDEX target_roles_role ON target_roles(role);
CREATE INDEX role_grants_role ON role_grants(role);
CREATE UNIQUE INDEX users_passkey_handle ON users(passkey_handle);
CREATE INDEX passkeys_user ON passkeys(user_id);
CREATE INDEX principal_roles_role ON principal_roles(role);
CREATE INDEX oauth_refresh_tokens_grant ON oauth_refresh_tokens(grant_id);
CREATE INDEX connector_tokens_user ON connector_tokens(user_id);
CREATE INDEX jobs_created ON jobs(created_at);
CREATE INDEX kills_principal ON kills(principal, seq);
CREATE INDEX jobs_owner ON jobs(owner);
CREATE INDEX push_subscriptions_principal ON push_subscriptions (principal);
"#;
