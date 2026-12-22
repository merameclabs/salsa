-- Which targets a principal may use changes: `n` grows at
-- each change of a row that says so, in the same transaction, whatever made it (a node, the CLI):
-- a target, its owner or name, its roles, its folder or a folder's roles, a person's grants, email
-- or verified email, a person turned off, a service principal's roles; and a provider, its settings
-- or its roles. A node's access sweep reads this one row each second, and every running session's
-- access again only when it moved; a run its rights and its provider. One row (`id` 1); a store's
-- own, which `salsa store copy` doesn't carry.
CREATE TABLE IF NOT EXISTS access_changes (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  n INTEGER NOT NULL
);
INSERT OR IGNORE INTO access_changes (id, n) VALUES (1, 0);
CREATE TRIGGER IF NOT EXISTS access_changes_targets_insert AFTER INSERT ON targets BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_targets_update AFTER UPDATE OF name, owner ON targets BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_targets_delete AFTER DELETE ON targets BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_target_roles_insert AFTER INSERT ON target_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_target_roles_update AFTER UPDATE ON target_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_target_roles_delete AFTER DELETE ON target_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_target_group_members_insert AFTER INSERT ON target_group_members BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_target_group_members_update AFTER UPDATE ON target_group_members BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_target_group_members_delete AFTER DELETE ON target_group_members BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_target_group_roles_insert AFTER INSERT ON target_group_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_target_group_roles_update AFTER UPDATE ON target_group_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_target_group_roles_delete AFTER DELETE ON target_group_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_role_grants_insert AFTER INSERT ON role_grants BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_role_grants_update AFTER UPDATE ON role_grants BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_role_grants_delete AFTER DELETE ON role_grants BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_users_insert AFTER INSERT ON users BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_users_update AFTER UPDATE OF email, email_verified ON users BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_users_delete AFTER DELETE ON users BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_disabled_users_insert AFTER INSERT ON disabled_users BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_disabled_users_update AFTER UPDATE ON disabled_users BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_disabled_users_delete AFTER DELETE ON disabled_users BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_principal_roles_insert AFTER INSERT ON principal_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_principal_roles_update AFTER UPDATE ON principal_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_principal_roles_delete AFTER DELETE ON principal_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_providers_insert AFTER INSERT ON providers BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_providers_update AFTER UPDATE ON providers BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_providers_delete AFTER DELETE ON providers BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_provider_roles_insert AFTER INSERT ON provider_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_provider_roles_update AFTER UPDATE ON provider_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS access_changes_provider_roles_delete AFTER DELETE ON provider_roles BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
END;
