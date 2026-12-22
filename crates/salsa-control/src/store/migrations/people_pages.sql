-- Pages of people and roles (`crate::people`): the users' list is read in
-- the order of (created_at, id) by an index, and a role's grants in the emails' order, so that a
-- page of either reads its rows and no more. The grants' index by role alone stays:
-- `11.store.migrate` names it.
CREATE INDEX IF NOT EXISTS users_created ON users(created_at, id);
CREATE INDEX IF NOT EXISTS role_grants_role_email ON role_grants(role, email);
