-- Pages of people and roles: people_pages.sql's, for Postgres.
CREATE INDEX IF NOT EXISTS users_created ON users(created_at, id);
CREATE INDEX IF NOT EXISTS role_grants_role_email ON role_grants(role, email);
