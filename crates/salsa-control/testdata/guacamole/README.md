# A Guacamole 1.6 database, dumped

The Guacamole importer's fixtures (`salsa_control::guacamole`'s tests, `crates/salsa/tests/guacamole.rs`).

- `postgres.sql` is `pg_dump guacamole_db`, and `postgres-data-inserts.sql` `pg_dump --data-only
  --inserts guacamole_db`, of a scratch PostgreSQL 18 (`tools/pg-scratch start DIR`) that ran
  Guacamole 1.6.0's own schema, `001-create-schema.sql` and `002-create-admin-user.sql` from
  `extensions/guacamole-auth-jdbc/modules/guacamole-auth-jdbc-postgresql/schema/` of
  apache/guacamole-client at the tag 1.6.0, then `rows.sql`: users with and without an email, a
  turned-off user and group, nested groups, a connection group and a balancing group, a sharing
  profile, SSH, VNC, RDP and telnet connections with their parameters, and permissions.
- `nested.sql` is `pg_dump guacamole_db` of another such database, with `nested-rows.sql` in place
  of `rows.sql`: connection groups three deep, with READ on them (`salsa import guacamole`'s
  folders and their grants), two whose names make the same folder name, and a user with READ on
  a group alone.
- `mysql.sql` holds the same rows in mysqldump 8.0's format with `--hex-blob` (binary columns as `0x…`): its `CREATE TABLE`s are the MySQL
  schema's of the same tag, its rows read from that PostgreSQL, written by a script (no MySQL ran
  here; its first lines say so).
- `user-mapping.xml` is in the shape Guacamole's manual gives.

The SSH host key in them is `ssh-keygen -lf`'s `SHA256:3qdURrP+LhldSe0ovF0OWCdK4sY+2iwwrHdSh3co1bk`,
a key made for them. To change a fixture, make the scratch database again and dump it: a dump
edited by hand stops being what pg_dump writes.
