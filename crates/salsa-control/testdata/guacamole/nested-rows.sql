-- Guacamole 1.6 data with nested connection groups, as its web application writes it.
--
-- Floor 3 (Facilities may use every connection in it, and READ on it), Floor 3/East (East team
-- may use two of its three, nina the one in Rack 1, with READ on Rack 1), Floor 3/West, Labs with
-- two groups whose names make the same folder name, a connection at the top, and otto, who has
-- READ on Floor 3 alone: in Guacamole that shows him the group, and none of its connections.
INSERT INTO guacamole_entity (name, type) VALUES
  ('frank', 'USER'), ('eve', 'USER'), ('nina', 'USER'), ('otto', 'USER'), ('lea', 'USER'),
  ('Facilities', 'USER_GROUP'), ('East team', 'USER_GROUP'), ('Lab users', 'USER_GROUP');
INSERT INTO guacamole_user (entity_id, password_hash, password_salt, password_date, email_address)
SELECT entity_id, decode('00112233', 'hex'), decode('aabb', 'hex'), now(), name || '@example.com'
FROM guacamole_entity WHERE type = 'USER' AND name <> 'guacadmin';
INSERT INTO guacamole_user_group (entity_id)
SELECT entity_id FROM guacamole_entity WHERE type = 'USER_GROUP';
INSERT INTO guacamole_user_group_member (user_group_id, member_entity_id)
SELECT g.user_group_id, m.entity_id FROM guacamole_user_group g JOIN guacamole_entity ge ON ge.entity_id = g.entity_id,
  guacamole_entity m
WHERE (ge.name, m.name) IN (('Facilities','frank'), ('East team','eve'), ('Lab users','lea'));
INSERT INTO guacamole_connection_group (connection_group_name, type) VALUES ('Floor 3', 'ORGANIZATIONAL'), ('Labs', 'ORGANIZATIONAL');
INSERT INTO guacamole_connection_group (connection_group_name, parent_id, type)
SELECT n, (SELECT connection_group_id FROM guacamole_connection_group WHERE connection_group_name = p), 'ORGANIZATIONAL'
FROM (VALUES ('East', 'Floor 3'), ('West', 'Floor 3'), ('Lab A', 'Labs'), ('Lab-A', 'Labs')) AS g(n, p);
INSERT INTO guacamole_connection_group (connection_group_name, parent_id, type)
SELECT 'Rack 1', connection_group_id, 'ORGANIZATIONAL' FROM guacamole_connection_group WHERE connection_group_name = 'East';
INSERT INTO guacamole_connection (connection_name, parent_id, protocol)
SELECT c, (SELECT connection_group_id FROM guacamole_connection_group WHERE connection_group_name = p), 'ssh'
FROM (VALUES ('Gateway', 'Floor 3'), ('East 1', 'East'), ('East 2', 'East'), ('Rack host', 'Rack 1'),
  ('West 1', 'West'), ('Bench', 'Lab A'), ('Bench', 'Lab-A'), ('Lobby', NULL)) AS c(c, p);
INSERT INTO guacamole_connection_parameter (connection_id, parameter_name, parameter_value)
SELECT c.connection_id, p.n, CASE p.n WHEN 'hostname' THEN lower(replace(c.connection_name, ' ', '')) || c.connection_id || '.internal' ELSE p.v END
FROM guacamole_connection c, (VALUES ('hostname', ''), ('username', 'ops'),
  ('host-key', 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEaeeM/ilTcbn/RLr9b16yN9PvSW/DW3C0w0m7aBxJS/')) AS p(n, v);
INSERT INTO guacamole_connection_permission (entity_id, connection_id, permission)
SELECT e.entity_id, c.connection_id, 'READ' FROM guacamole_entity e, guacamole_connection c
WHERE (e.name, c.connection_name) IN (('Facilities', 'Gateway'), ('Facilities', 'East 1'), ('Facilities', 'East 2'),
    ('Facilities', 'Rack host'), ('Facilities', 'West 1'), ('East team', 'East 1'), ('East team', 'East 2'),
    ('nina', 'Rack host'), ('Lab users', 'Bench'), ('lea', 'Lobby'));
INSERT INTO guacamole_connection_group_permission (entity_id, connection_group_id, permission)
SELECT e.entity_id, g.connection_group_id, 'READ' FROM guacamole_entity e, guacamole_connection_group g
WHERE (e.name, g.connection_group_name) IN (('Facilities', 'Floor 3'), ('Facilities', 'East'), ('East team', 'Floor 3'),
  ('East team', 'East'), ('nina', 'East'), ('nina', 'Rack 1'), ('otto', 'Floor 3'), ('Lab users', 'Labs'),
  ('Lab users', 'Lab A'), ('Lab users', 'Lab-A'));
