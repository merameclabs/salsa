-- An rdp target's session hosts: where an RDS broker's redirect may send the
-- target's sessions, one row for each target that has any (none is no redirect followed). `hosts`
-- is a JSON array of {"host", "port", "cert_sha256"}: each host's FQDN, its port and its own TLS
-- certificate's pin, as 64 lowercase hex digits. A table of its own, as target_rdp_class is.
CREATE TABLE IF NOT EXISTS target_rdp_session_hosts (
  target TEXT PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  hosts TEXT NOT NULL
);
