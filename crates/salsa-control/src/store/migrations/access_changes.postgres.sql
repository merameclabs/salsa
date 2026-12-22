-- Which targets a principal may use changes: access_changes.sql's, for Postgres, a trigger a
-- statement. Each made again when it is run again.
CREATE TABLE IF NOT EXISTS access_changes (
  id BIGINT PRIMARY KEY CHECK (id = 1),
  n BIGINT NOT NULL
);
INSERT INTO access_changes (id, n) VALUES (1, 0) ON CONFLICT DO NOTHING;
CREATE OR REPLACE FUNCTION access_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE access_changes SET n = n + 1 WHERE id = 1;
  RETURN NULL;
END
$$;
DROP TRIGGER IF EXISTS access_changes ON targets;
CREATE TRIGGER access_changes AFTER INSERT OR UPDATE OF name, owner OR DELETE ON targets
  FOR EACH STATEMENT EXECUTE FUNCTION access_changed();
DROP TRIGGER IF EXISTS access_changes ON target_roles;
CREATE TRIGGER access_changes AFTER INSERT OR UPDATE OR DELETE ON target_roles
  FOR EACH STATEMENT EXECUTE FUNCTION access_changed();
DROP TRIGGER IF EXISTS access_changes ON target_group_members;
CREATE TRIGGER access_changes AFTER INSERT OR UPDATE OR DELETE ON target_group_members
  FOR EACH STATEMENT EXECUTE FUNCTION access_changed();
DROP TRIGGER IF EXISTS access_changes ON target_group_roles;
CREATE TRIGGER access_changes AFTER INSERT OR UPDATE OR DELETE ON target_group_roles
  FOR EACH STATEMENT EXECUTE FUNCTION access_changed();
DROP TRIGGER IF EXISTS access_changes ON role_grants;
CREATE TRIGGER access_changes AFTER INSERT OR UPDATE OR DELETE ON role_grants
  FOR EACH STATEMENT EXECUTE FUNCTION access_changed();
DROP TRIGGER IF EXISTS access_changes ON users;
CREATE TRIGGER access_changes AFTER INSERT OR UPDATE OF email, email_verified OR DELETE ON users
  FOR EACH STATEMENT EXECUTE FUNCTION access_changed();
DROP TRIGGER IF EXISTS access_changes ON disabled_users;
CREATE TRIGGER access_changes AFTER INSERT OR UPDATE OR DELETE ON disabled_users
  FOR EACH STATEMENT EXECUTE FUNCTION access_changed();
DROP TRIGGER IF EXISTS access_changes ON principal_roles;
CREATE TRIGGER access_changes AFTER INSERT OR UPDATE OR DELETE ON principal_roles
  FOR EACH STATEMENT EXECUTE FUNCTION access_changed();
DROP TRIGGER IF EXISTS access_changes ON providers;
CREATE TRIGGER access_changes AFTER INSERT OR UPDATE OR DELETE ON providers
  FOR EACH STATEMENT EXECUTE FUNCTION access_changed();
DROP TRIGGER IF EXISTS access_changes ON provider_roles;
CREATE TRIGGER access_changes AFTER INSERT OR UPDATE OR DELETE ON provider_roles
  FOR EACH STATEMENT EXECUTE FUNCTION access_changed();
