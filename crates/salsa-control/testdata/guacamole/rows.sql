-- Guacamole 1.6 data, as its web application writes it.
INSERT INTO guacamole_entity (name, type) VALUES
  ('alice', 'USER'), ('bob', 'USER'), ('carol@example.com', 'USER'), ('dave', 'USER'), ('erin', 'USER'),
  ('Ops', 'USER_GROUP'), ('Developers', 'USER_GROUP'), ('Engineering', 'USER_GROUP'), ('Retired', 'USER_GROUP');
INSERT INTO guacamole_user (entity_id, password_hash, password_salt, password_date, disabled, email_address, full_name, valid_until)
SELECT entity_id, decode('00112233', 'hex'), decode('aabb', 'hex'), now(),
       name = 'dave',
       CASE name WHEN 'alice' THEN 'Alice@Example.com' ELSE NULL END,
       initcap(name),
       CASE name WHEN 'erin' THEN DATE '2027-01-31' ELSE NULL END
FROM guacamole_entity WHERE type = 'USER' AND name <> 'guacadmin';
INSERT INTO guacamole_user_group (entity_id, disabled)
SELECT entity_id, name = 'Retired' FROM guacamole_entity WHERE type = 'USER_GROUP';
INSERT INTO guacamole_user_group_member (user_group_id, member_entity_id)
SELECT g.user_group_id, m.entity_id FROM guacamole_user_group g JOIN guacamole_entity ge ON ge.entity_id = g.entity_id,
  guacamole_entity m
WHERE (ge.name, m.name) IN (('Ops','alice'), ('Developers','bob'), ('Developers','erin'), ('Engineering','Developers'), ('Retired','alice'));
INSERT INTO guacamole_connection_group (connection_group_name, type) VALUES ('Production', 'ORGANIZATIONAL'), ('Pool', 'BALANCING');
INSERT INTO guacamole_connection (connection_name, parent_id, protocol, max_connections) VALUES
  ('Web 1', (SELECT connection_group_id FROM guacamole_connection_group WHERE connection_group_name = 'Production'), 'ssh', 2),
  ('DB (primary)', (SELECT connection_group_id FROM guacamole_connection_group WHERE connection_group_name = 'Production'), 'ssh', NULL),
  ('Win desktop', NULL, 'rdp', NULL),
  ('Café Mac', NULL, 'vnc', NULL),
  ('Router', NULL, 'telnet', NULL),
  ('Kiosk', NULL, 'rdp', NULL),
  ('Pool member', (SELECT connection_group_id FROM guacamole_connection_group WHERE connection_group_name = 'Pool'), 'ssh', NULL);
INSERT INTO guacamole_connection_parameter (connection_id, parameter_name, parameter_value)
SELECT c.connection_id, p.n, p.v FROM guacamole_connection c JOIN (VALUES
  ('Web 1', 'hostname', 'web1.internal'), ('Web 1', 'port', '22'), ('Web 1', 'username', 'deploy'),
  ('Web 1', 'host-key', 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEaeeM/ilTcbn/RLr9b16yN9PvSW/DW3C0w0m7aBxJS/'),
  ('Web 1', 'color-scheme', 'green-black'), ('Web 1', 'font-size', '12'), ('Web 1', 'enable-sftp', 'true'),
  ('Web 1', 'sftp-disable-upload', 'true'), ('Web 1', 'recording-path', '${HISTORY_PATH}/${HISTORY_UUID}'),
  ('DB (primary)', 'hostname', '10.0.0.5'), ('DB (primary)', 'username', 'postgres'),
  ('DB (primary)', 'password', 'it''s "a" \back\slash'),
  ('Win desktop', 'hostname', 'win.internal'), ('Win desktop', 'port', '3389'), ('Win desktop', 'username', 'Administrator'),
  ('Win desktop', 'domain', 'CORP'), ('Win desktop', 'password', 'P@ss	word!'), ('Win desktop', 'security', 'nla'),
  ('Win desktop', 'cert-fingerprints', 'sha256:27091f7b53350caae222ce7d71628b33ba94d89c427852cc4d0ae7475c1c0f76'),
  ('Win desktop', 'disable-paste', 'true'), ('Win desktop', 'enable-wallpaper', 'true'), ('Win desktop', 'disable-audio', 'true'),
  ('Café Mac', 'hostname', 'mac.internal'), ('Café Mac', 'port', '5900'), ('Café Mac', 'password', 'vncpass'),
  ('Café Mac', 'disable-copy', 'true'), ('Café Mac', 'color-depth', '24'),
  ('Router', 'hostname', 'router.internal'), ('Router', 'port', '23'),
  ('Kiosk', 'hostname', 'kiosk.internal'), ('Kiosk', 'ignore-cert', 'true'),
  ('Pool member', 'hostname', 'pool1.internal'), ('Pool member', 'username', 'ops')
) AS p(c, n, v) ON p.c = c.connection_name;
INSERT INTO guacamole_connection_permission (entity_id, connection_id, permission)
SELECT e.entity_id, c.connection_id, p.perm::guacamole_object_permission_type FROM (VALUES
  ('Ops', 'Web 1', 'READ'), ('Ops', 'DB (primary)', 'READ'), ('alice', 'Web 1', 'UPDATE'),
  ('carol@example.com', 'Win desktop', 'READ'), ('bob', 'Café Mac', 'READ'),
  ('Engineering', 'Café Mac', 'READ'), ('Engineering', 'Kiosk', 'READ'), ('Engineering', 'Router', 'READ'),
  ('Retired', 'Win desktop', 'READ'), ('dave', 'Web 1', 'READ'), ('erin', 'Web 1', 'READ')
) AS p(who, conn, perm) JOIN guacamole_entity e ON e.name = p.who JOIN guacamole_connection c ON c.connection_name = p.conn;
INSERT INTO guacamole_connection_group_permission (entity_id, connection_group_id, permission)
SELECT e.entity_id, g.connection_group_id, 'READ' FROM guacamole_entity e, guacamole_connection_group g
WHERE e.name = 'alice' AND g.connection_group_name = 'Pool';
INSERT INTO guacamole_system_permission (entity_id, permission)
SELECT entity_id, 'AUDIT' FROM guacamole_entity WHERE name = 'carol@example.com';
INSERT INTO guacamole_sharing_profile (sharing_profile_name, primary_connection_id)
SELECT 'Watch', connection_id FROM guacamole_connection WHERE connection_name = 'Win desktop';
