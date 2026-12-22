# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 08 helpers, on top of gate 05's (jobs_env, target_toml, api, wait_for, target_kill,
# jobs_cleanup, and W, SPOOL, TARGET_HOME):
#
#   mcp_env [TOML]   like jobs_env (a test sshd; targets dev-ssh, dev-ssh-badpin, closed-port),
#                    with TOML at the top of the config, and exports what mcp.py reads:
#                    SALSA_STATE SALSA_PID SALSA_BIN SPOOL W CONFIG REPO_ROOT
#   probe SUB...     runs `mcp.py SUB...`, the JSON-RPC probes
source "$REPO_ROOT/checks/05-shell-jobs/lib.sh"

C8=$REPO_ROOT/checks/08-mcp-server

mcp_env() { # [TOML]
  jobs_env "${1:-}"
  export SALSA_STATE SALSA_PID SALSA_BIN SPOOL W REPO_ROOT
  export CONFIG=$W/salsa.toml
}

probe() { # SUB...
  python3 -I "$C8/mcp.py" "$@"
}
