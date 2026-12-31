# Salsa developer recipes. Run them inside the dev shell (`direnv allow` or `nix develop`).

set shell := ["bash", "-euo", "pipefail", "-c"]

# The ports the recipes listen on. To work in several checkouts of the repository at once, set
# SALSA_SLOT to a number of its own in each (1, 2, …): a checkout's recipes then listen 100 times
# that number above the usual ports (SALSA_SLOT=1: 8543 and up), so that two checkouts never want
# the same one. Each recipe prints the URL it serves: use that, not a number from memory.
# Such a checkout's recipes keep their state apart too: the directories they name below, in
# ${XDG_STATE_HOME:-$HOME/.local/state}, get the suffix -slotN there (SALSA_SLOT=1: salsa-slot1,
# salsa-witness-slot1, salsa-login-slot1, salsa-login-witness-slot1, salsa-lan-slot1,
# salsa-demo-slot1, salsa-demo-local-slot1), so that two checkouts' servers never write one salsa.db
# or one witness file. Each recipe prints the directory it uses. With SALSA_SLOT unset they are the
# directories named below.
port_dev := `echo $((8443 + ${SALSA_SLOT:-0} * 100))`
port_login := `echo $((8444 + ${SALSA_SLOT:-0} * 100))`
port_lan := `echo $((8445 + ${SALSA_SLOT:-0} * 100))`
port_demo := `echo $((8446 + ${SALSA_SLOT:-0} * 100))`
port_demo_local := `echo $((8447 + ${SALSA_SLOT:-0} * 100))`
port_idp := `echo $((5556 + ${SALSA_SLOT:-0} * 100))`
port_idp_lan := `echo $((5557 + ${SALSA_SLOT:-0} * 100))`
# `just dev-embed`'s example hosts: the plain, React and iframe examples (web/examples).
port_embed_plain := `echo $((8453 + ${SALSA_SLOT:-0} * 100))`
port_embed_react := `echo $((8454 + ${SALSA_SLOT:-0} * 100))`
port_embed_iframe := `echo $((8463 + ${SALSA_SLOT:-0} * 100))`
# The origin `just dev-embed` lists with no host on it: tools/harness/embed-page serves a page there.
port_embed_page := `echo $((8473 + ${SALSA_SLOT:-0} * 100))`
# `just dev-cluster`'s fronts (dev, then --login), and its nodes after the first: dev's on 8482–8489,
# --login's on 8492–8499 (node I on BASE + I).
port_front := `echo $((8448 + ${SALSA_SLOT:-0} * 100))`
port_front_login := `echo $((8449 + ${SALSA_SLOT:-0} * 100))`
port_nodes := `echo $((8480 + ${SALSA_SLOT:-0} * 100))`
port_nodes_login := `echo $((8490 + ${SALSA_SLOT:-0} * 100))`
# The Windows client's build (`just client-windows`).
client_windows := "target/x86_64-pc-windows-gnu/release/salsa-client.exe"
# The x86 server's CPU baseline for `just release`: AVX2, FMA, BMI2 and MOVBE, which
# every x86 server CPU since Intel's Haswell (2013) and AMD's Excavator (2015) has.
# tools/quick-start/quick-start.sh refuses a CPU without AVX2. `just release_x86_cpu=x86-64 release`
# builds for the baseline instead (for an old against new measure).
release_x86_cpu := "x86-64-v3"

# List the recipes.
default:
    @just --list

# Build the web client, then serve it with `salsa serve --dev` on https://127.0.0.1:8443, from the
# state directory ${XDG_STATE_HOME:-$HOME/.local/state}/salsa (`salsa serve`'s default).
# `SALSA_DEV_WEBTRANSPORT=off|blackhole just dev` passes `--webtransport`: off serves
# WSS alone, and blackhole binds the UDP socket and never reads it, as behind a firewall that
# drops UDP.
# On a terminal the server runs as its own foreground job (`set -m`), so Ctrl-C reaches only the
# server and jq, never just (which reports any SIGINT it catches as an error). jq ignores SIGINT
# and exits when the server closes the pipe, so a clean shutdown exits 0.
# Build the web client and run `salsa serve --dev` on https://127.0.0.1:8443: no sign-in, no targets.
dev: web-build
    if [[ -t 0 ]]; then set -m; fi; \
    state=${XDG_STATE_HOME:-$HOME/.local/state}/salsa${SALSA_SLOT:+-slot$SALSA_SLOT}; \
    echo "State directory: $state (the CLIs: SALSA_STATE_DIR=$state)"; \
    cargo run -p salsa -- serve --dev --listen 127.0.0.1:{{ port_dev }} --state-dir "$state" --web-root web/dist \
      --webtransport "${SALSA_DEV_WEBTRANSPORT:-on}" | \
      (trap '' INT; exec jq --unbuffered -r '"Open " + .url + " (SWP at " + .swp + ", WebTransport " + (if .webtransport then "at " + .webtransport else "off" end) + ")"')

# Like `dev`, with a throwaway sshd (`salsa-dev testenv sshd`) configured as the target `dev-ssh`.
# The sshd trusts only Salsa's user CA (`salsa ca show`, from the state directory, `dev`'s) and the
# principal dev-ssh/USER: sessions log in with certificates. dev-ssh trusts the sshd's
# host key by its pin. What each host here accepts, and how to add a target of your own that works
# on them: tools/harness/README.md, "The test hosts", which the line after the sshd's points at.
# On a terminal the server is the foreground job, so Ctrl-C reaches only the server and jq (see
# `dev`); once the server exits, the script stops sshd and removes its temporary directory.
# `SALSA_DEV_HOST_CA=1 just dev-ssh` makes dev-ssh trust the sshd's host CA instead of its pin.
# `SALSA_DEV_WRONG_HOST=1 just dev-ssh` adds the target `wrong-host`, with dev-ssh's host, port,
# user and pin; the sshd doesn't list its principal, so its certificates are refused.
# Any setting of the server's, with no knob of its own (dev-ssh, dev-embed and dev-login):
# `SALSA_DEV_SERVE_ARGS='--lease-idle 30000'` adds those words to `salsa serve`'s command line, and
# `SALSA_DEV_TOML=FILE` merges FILE into the config the recipe writes (a table both write merged key
# by key, the file's value winning; its [[target]] and other arrays of tables added after the
# recipe's). Each recipe prints both when set, and refuses a flag it writes itself, or a FILE that
# isn't TOML, before anything builds (tools/harness/dev-config; tools/harness/README.md, "Any
# setting of the server's"). `just dev-restart` restarts the same command line, with FILE merged
# again: edit it, then restart.
# `SALSA_DEV_STORE=postgres just dev-ssh` (dev-embed, dev-login and dev-cluster too) runs the server
# on a throwaway Postgres of the state directory's own (`[store] url`) in place of salsa.db: the
# CLIs given the state directory reach it (tools/harness/dev-store; tools/harness/README.md, "The
# store on Postgres"). `SALSA_DEV_STORE=postgres-tls`: that Postgres over TCP with TLS, verified
# (`[store] ca_file`).
# `SALSA_DEV_OSC52=allow-write just dev-ssh` lets the remote program write the clipboard.
# `SALSA_DEV_LIMITS=KEY=N[,KEY=N…] just dev-ssh` writes those keys into a `[limits]` table:
# each agent's calls_per_minute, sessions and jobs, such as `calls_per_minute=6,sessions=2`.
# `SALSA_DEV_PUSH_SERVICE=URL just dev-ssh` lists a Web Push service in `[notify] push_services`:
# the harness's stand-in, whose URL `tools/harness/browser start --firefox --push`
# prints, so that a browser's notifications reach the harness's Firefox.
# `SALSA_DEV_TEAMS=URL SALSA_DEV_TEAMS_SECRET=FILE just dev-ssh` writes a `[teams]` table:
# a Teams bot whose Bot Framework is the harness's stand-in at URL
# (`tools/harness/teams-service`, app id `salsa-stand-in-bot`), its client secret in FILE.
# `SALSA_DEV_TEAMS_OTHERS=ENTRY[,ENTRY…]` (beside it) lists `[teams] other_recipients`, addresses
# or domains a run may message besides Salsa's users, with the tenant
# `stand-in-tenant`.
# `SALSA_DEV_BUDGET=KEY=N[,KEY=N…] just dev-ssh` writes those keys into a `[budget]` table:
# the server's desktops and encode_units, such as `desktops=1,encode_units=4`.
# `SALSA_DEV_CGROUPS=CLASS.KEY=N[,CLASS.KEY=N…] just dev-ssh` writes those keys into
# `[cgroups.CLASS]` tables: each session class's (terminal, agent) memory_max_mib,
# pids_max and cpu_percent, such as `terminal.cpu_percent=20`.
# `SALSA_DEV_GPU=software|nvenc just dev-ssh` writes a `[gpu]` table: the GPU encode
# broker encodes people's desktops; `software` is its stand-in (libaom at BT.601 limited range),
# which runs here, and `nvenc` needs an NVIDIA GPU and driver (without them its log says `gpu broker
# unavailable`, and desktops encode in software). `SALSA_DEV_GPU_DRIVER_DIR`, `SALSA_DEV_GPU_PRESET`
# and `SALSA_DEV_GPU_SESSIONS` write its driver_dir, preset and sessions.
# `SALSA_DEV_RDP_CLASS=lean|full just dev-ssh` writes `class` into the rdp targets' tables
# (each target's own): with `lean`, a page in desktop mode opens dev-rdp and
# dev-rdp-progressive over passthrough with no salsa frame and no salsa encode (the session's adapter
# alone, which only its opener views); `full`, the default, runs both.
# A target's sessions take the Video profile, and forced Epochs, from what `salsa rdp
# probe` stored of its host. Once salsa serve has the config's targets, dev-ssh probes those it can
# (vaulted NTLM: not dev-rdp under Kerberos, which the probe doesn't speak yet) in the background, and
# prints a `rdp readiness: NAME: …` line for each: `--epoch` while forced Epochs are on, and dev-rdp-avc
# `--profile video` with the Video profile.
# `SALSA_DEV_CGROUP=1 just dev-ssh` starts salsa serve alone in a new cgroup, made under the nearest
# writable ancestor of this shell's cgroup whose cgroup.subtree_control has memory and pids
# (preferring one with cpu too), as a systemd service with Delegate=yes runs it: each session's
# adapter then gets a cgroup of its own with its class's limits. It prints `cgroup: DIR`, and
# removes DIR when the server stops.
# `SALSA_DEV_TAGS=TAG[,TAG…] just dev-ssh` gives dev-ssh, dev-vnc and the RDP desktops (dev-rdp,
# dev-rdp-you, dev-rdp-progressive, dev-rdp-avc) those tags, which the agent policy reads: with `prod`, the built-in policy holds
# the dev agent's commands and file writes there, and its pointer and keyboard on the desktops,
# until the page confirms them. A server's tags are fixed when it starts, so there is always a
# second target on the sshd, prod-ssh, tagged prod (and only prod): what the tag does to an agent's
# call or run shows there beside the untagged dev-ssh, with no restart.
# Every session is recorded in the state directory's spool/; `[recording]` comes from:
# `SALSA_DEV_RECORDING=fail_closed` (input freezes, then the session ends, when the spool falls
# behind), `SALSA_DEV_RECORDING_INPUT=1` (record what the controller types, redacting what the
# target doesn't echo) and `SALSA_DEV_FREEZE_AFTER_S=N` (fail_closed's N, 5–300).
# `SALSA_DEV_SUDO=PATH just dev-ssh` makes PATH (such as the fake sudo,
# checks/07-files-and-sudo/fake-sudo.sh) dev-ssh's sudo_path, and sets the vault
# secret dev-sudo, bound to dev-ssh (`salsa secret set dev-sudo --target dev-ssh --replace`):
# $SALSA_DEV_SUDO_SECRET, by default fake-sudo-password, the fake's default password.
# `SALSA_DEV_DENIED_TARGETS=1 just dev-ssh` adds two targets the dialer refuses, with dev-ssh's
# user and pin: `metadata` (169.254.169.254, port 22) and `salsa-self` (the server's own port).
# `SALSA_DEV_AUTH=1 just dev-ssh` also starts a russh test server (`salsa-dev testenv authsshd`)
# with two accounts, and the targets for them, pinned to its host key:
# - dev-otp (user otp): the certificate, then keyboard-interactive, which asks for a random
#   6-digit code (echoed) and a 4-digit PIN (masked), printed below;
# - dev-password (user pw): a random 24-character password, which only the vault's dev-password
#   (`salsa secret set dev-password --target dev-password --replace`) and the server know; it is
#   never printed.
# Anchors always go to a file witness, local-file, at
# ${XDG_STATE_HOME:-$HOME/.local/state}/salsa-witness/anchors.jsonl (salsa-witness-slotN with SALSA_SLOT). `SALSA_DEV_WITNESS_URL=URL`
# adds a webhook witness, webhook, trusting `SALSA_DEV_WITNESS_CA=FILE` when it is set (such as
# checks/17-anchoring-and-the-audit-log/witness.py's receiver).
# It also serves a desktop, dev-vnc: `salsa-dev testenv vnc`, an Xvfb display with an
# xterm and x11vnc with VNC authentication, whose random 8-character password only the vault's
# dev-vnc-password and x11vnc know. And a second, dev-vnc-tiger: TigerVNC's Xvnc with an
# xterm, with VNC authentication and the vault's dev-vnc-tiger-password. And a third, dev-vnc-x509:
# TigerVNC over VeNCrypt X509Vnc, pinned to the testenv's fresh self-signed certificate, with the
# vault's dev-vnc-x509-password.
# And an RDP desktop, dev-rdp: `salsa-dev testenv rdp`, an X display with an xterm and
# FreeRDP's shadow server, for the user salsa with NLA and a random 24-character password that only
# the vault's dev-rdp-password and the testenv know, pinned to the testenv's certificate. Its line
# ends with the shadow server's log, which has a line for each Unicode and synchronize
# event the server ignores.
# And a second one, dev-rdp-progressive: the same, with `--codec progressive`, so that
# the shadow server sends RemoteFX Progressive, as a Windows host does for images; its own
# password is the vault's dev-rdp-progressive-password.
# And WebSocket targets: dev-vnc-ws, a second vnc testenv without VNC authentication (the
# sandbox desktop) through websockify, and dev-ssh-ws, the sshd through websocat --binary, each
# behind `salsa-dev testenv wsproxy`, an HTTPS front that wants e2b-traffic-access-token with the
# vault's random dev-ws-token, both pinned to their wsproxy's certificate. Two more wsproxies,
# without the header, are sandboxes for session_open{ephemeral}: after the Open line it prints
# `sandbox vnc: URL cert_sha256=HEX` and `sandbox ssh: URL cert_sha256=HEX user=U
# host_key_sha256=… name=sbx-demo` (the sshd accepts sbx-demo/USER). Its config's [sandboxes]
# allows localhost (127.0.0.1/32 and ::1/128).
# `SALSA_DEV_CLIPBOARD=both|to-remote|from-remote|off just dev-ssh` is the clipboard policy of the
# desktops: which directions carry text. The default is both.
# Both RDP desktops run the dev shell's patched shadow server (`testenv rdp --gfx-reset`),
# which resets its graphics pipeline in-channel when Salsa re-advertises. Windows doesn't
# (Server 2016 doesn't answer, and 2019 to 2025 confirm with no reset, which breaks the session),
# so forced Epochs are off by default (a target no probe found resetting), and a Windows page sent
# to V stays on V; dev-ssh turns them on for its resetting hosts (it probes them with `--epoch`),
# and a page sent to V comes back to passthrough at a forced Epoch.
# `SALSA_DEV_RDP_RESET=0 just dev-ssh` runs the stock server instead, a host that doesn't reset,
# and probes none with `--epoch` (its primary stays on V). `SALSA_DEV_RDP_EPOCHS=off|in-channel`
# overrides the choice; it prints `rdp epochs: off` or `rdp epochs: in-channel`.
# dev-rdp plays sound: its testenv has `--audio`, a FIFO whose PCM the patched server
# plays to the session's RDPSND. Its line names the FIFO, and the `dev-rdp's sound:` line says how to play a
# tone into it (`salsa-dev tone`). `SALSA_DEV_RDP_RESET=0` leaves it without sound. Its server offers
# PCM alone (the page gets Opus); `SALSA_DEV_RDP_AAC=1 just dev-ssh` makes it offer AAC as Windows
# does (`--aac`), which a page that decodes AAC gets passed through.
# dev-rdp follows the page's size: its testenv has `--resize`, TigerVNC's Xvnc in place
# of Xvfb with the patched server's Display Control, so the desktop takes the panel's size in
# device pixels and follows the window. Its line doesn't change. `SALSA_DEV_RDP_RESET=0` leaves it
# stock: Xvfb, no sound, no resize.
# dev-rdp logs in with Kerberos: `salsa-dev testenv kdc` serves the realm SALSA.TEST
# (MIT's KDC, patched as AD's, with salsa and alice) and a KDC proxy, and dev-rdp's testenv has
# `--kerberos`. dev-rdp reaches the KDC through the proxy, with Restricted Admin; a second target,
# dev-rdp-you, on the same desktop, asks the person who opens it for an account (alice, whose
# password file the second line after dev-rdp's names). dev-rdp-progressive and dev-rdp-avc opt
# in to NTLM. `SALSA_DEV_RDP_RESET=0` starts no KDC: dev-rdp opts in to NTLM, and there is no
# dev-rdp-you.
# SIGTERM to its pid (just's) stops the server too, and everything else it started. `just
# dev-restart` (--kill: SIGKILL) restarts the server alone, on the same state, the rest kept.
# `dev` with a test sshd, desktops (VNC, RDP) and WebSocket targets: dev-ssh, prod-ssh (tagged prod), dev-vnc, dev-rdp….
dev-ssh: (_dev-ssh "")

# `dev-ssh` with the embed kit's three example hosts (web/examples), for building and verifying
# embed work: its config's `[embed]` lists their origins and the dev principal, and once the server
# listens the hosts start as that principal (its dev-agent.json), for the targets dev-*, embed-* and
# prod-ssh (tagged prod: a run there is held, which the pages' confirmations show):
# the plain example on http://localhost:8453, the React example (built first) on :8454 and the
# iframe example's site on :8463 (100 × SALSA_SLOT above). Each host's line gives its URL,
# pid and log (its ticket lines, kept in the state directory after it stops). It takes dev-ssh's
# SALSA_DEV_* settings, and its state directory.
# `[embed]` lists one origin more, http://localhost:8473 (with SALSA_SLOT, as above), with no host on it:
# `tools/harness/embed-page DIR` serves a page of your own there, with the plain example's backend
# (the origin is in the state directory's dev-embed-page while the recipe runs).
# web/tests/e2e/embed-hosts.ts starts them, as it does for the e2e suite. Ctrl-C, or SIGTERM to its
# pid, stops the server, the hosts and the testenvs; a host that fails stops everything too.
# `dev-ssh` with the embed kit's plain, React and iframe example hosts, on origins [embed] lists.
dev-embed: (_dev-ssh "embed")

# dev-ssh's and dev-embed's ports are free, before anything builds (a second run in the same checkout
# would rebuild web/dist under the first one's server): MODE is "" or "embed".
_dev-ports-free mode:
    #!/usr/bin/env bash
    set -euo pipefail
    ports=({{ port_dev }})
    if [[ -n "{{ mode }}" ]]; then ports+=({{ port_embed_plain }} {{ port_embed_react }} {{ port_embed_iframe }}); fi
    for port in "${ports[@]}"; do
      if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
        echo "port $port is in use: is just dev-ssh or dev-embed running in this checkout already? (ss -ltnp 'sport = :$port' names who)" >&2
        exit 1
      fi
    done

# SALSA_DEV_SERVE_ARGS and SALSA_DEV_TOML are ones RECIPE can take, before anything builds.
_dev-settings recipe:
    @cd {{ quote(invocation_directory()) }} && python3 -I {{ quote(justfile_directory()) }}/tools/harness/dev-config check {{ recipe }} && python3 -I {{ quote(justfile_directory()) }}/tools/harness/dev-store check

# dev-ssh's and dev-embed's script: MODE is "" or "embed".
_dev-ssh mode: (_dev-settings if mode == "embed" { "dev-embed" } else { "dev-ssh" }) (_dev-ports-free mode) web-build client-windows
    #!/usr/bin/env bash
    set -euo pipefail
    embed={{ mode }}
    # SALSA_DEV_H264=1: salsa with its own H.264 built in (the cargo feature `h264`, OpenH264 from
    # source, which the build that ships doesn't have), for `[rdp] h264_decoder`, below.
    case ${SALSA_DEV_H264:-} in
      "") h264=() ;;
      1) h264=(--features salsa/h264) ;;
      *) echo "SALSA_DEV_H264: $SALSA_DEV_H264 isn't 1" >&2; exit 1 ;;
    esac
    cargo build -p salsa -p salsa-dev -p salsa-client --locked "${h264[@]}"
    embed_ports=(--plain {{ port_embed_plain }} --react {{ port_embed_react }} --iframe {{ port_embed_iframe }})
    if [[ -n $embed ]]; then
      echo "Building the React example (web/examples/react/dist)"
      node web/tests/e2e/embed-hosts.ts build
    fi
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/salsa-dev-ssh.XXXXXX")
    if [[ -t 0 ]]; then set -m; fi
    # The state directory: `salsa serve`'s default, or SALSA_SLOT's own (the header). salsa serve gets
    # it as --state-dir, and the CLIs below as SALSA_STATE_DIR.
    state=${XDG_STATE_HOME:-$HOME/.local/state}/salsa${SALSA_SLOT:+-slot$SALSA_SLOT}
    export SALSA_STATE_DIR=$state
    echo "State directory: $state (the CLIs: SALSA_STATE_DIR=$state)"
    # SALSA_DEV_SERVE_ARGS's words go after the recipe's own flags, and SALSA_DEV_TOML is merged
    # into the config at each start (_dev-settings has refused what they can't be). dev-restart
    # finds the file in the state directory, and refuses it before it stops the server.
    mapfile -d '' serve_args < <(python3 -I tools/harness/dev-config args {{ if mode == "embed" { "dev-embed" } else { "dev-ssh" } }})
    if (( ${#serve_args[@]} )); then echo "serve args: ${serve_args[*]} (SALSA_DEV_SERVE_ARGS)"; fi
    dev_toml=${SALSA_DEV_TOML:-}
    if [[ -n $dev_toml ]]; then
      [[ $dev_toml == /* ]] || dev_toml={{ quote(invocation_directory()) }}/$dev_toml
      echo "config file: $dev_toml, merged into the recipe's at each start, dev-restart's too (SALSA_DEV_TOML)"
    fi
    # The store first, before any CLI reads the state directory: salsa.db, or with
    # SALSA_DEV_STORE=postgres a throwaway Postgres of the state directory's own, which the CLIs
    # below reach through it too (tools/harness/dev-store). A run on Postgres leaves store-path
    # naming it, and a later run on either store sets it (or removes it) here.
    tools/harness/dev-store start "$state" --owner $$ >"$tmp/salsa.toml"
    # The user CA, made in the state directory when it's missing: the sshd trusts it.
    target/debug/salsa ca show >"$tmp/user-ca.pub"
    target/debug/salsa-dev testenv sshd --json --user-ca "$tmp/user-ca.pub" --target dev-ssh --target prod-ssh --target dev-ssh-ws --target sbx-demo >"$tmp/sshd.json" &
    sshd=$!
    authsshd=""
    vnc=""
    tiger=""
    x509=""
    ws=""
    rdp=""
    rdpp=""
    rdpa=""
    kdc=""
    cg=""
    hosts=""
    # The server first, when it is still running (SIGTERM to this script, or a host that failed);
    # then the rest. The session cgroups go with their adapters; then the supervisor's, then DIR.
    # salsa serve's pid, and the request `just dev-restart` leaves: in the state directory, where
    # dev-restart finds them.
    pidfile=$state/dev-serve.pid
    restart=$state/dev-restart
    # dev-embed: dev-restart waits for the example hosts too.
    rm -f "$state/dev-embed-hosts" "$state/dev-embed-page" "$state/dev-toml" "$state/dev-restart.bin"
    if [[ -n $embed ]]; then : >"$state/dev-embed-hosts"; fi
    if [[ -n $dev_toml ]]; then printf '%s\n' "$dev_toml" >"$state/dev-toml"; fi
    stop_server() {
      local p
      [[ -s $pidfile ]] || return 0
      p=$(<"$pidfile")
      kill -TERM "$p" 2>/dev/null || return 0
      for _ in $(seq 1000); do kill -0 "$p" 2>/dev/null || return 0; sleep 0.01; done
      echo "salsa serve (pid $p) didn't stop within 10 s of SIGTERM: SIGKILL" >&2
      kill -KILL "$p" 2>/dev/null || true
    }
    trap 'stop_server; tools/harness/dev-store stop "$state" || true; rm -f "$pidfile" "$restart" "$state/dev-embed-hosts" "$state/dev-embed-page" "$state/dev-toml" "$state/dev-restart.bin"; kill -TERM "$sshd" $hosts $authsshd $vnc $tiger $x509 $ws $rdp $rdpp $rdpa $kdc 2>/dev/null || true; wait "$sshd" $hosts $authsshd $vnc $tiger $x509 $ws $rdp $rdpp $rdpa $kdc 2>/dev/null || true; rm -rf "$tmp"; if [[ -n $cg ]]; then for d in "$cg"/*/; do rmdir "$d" 2>/dev/null || true; done; rmdir "$cg" 2>/dev/null || echo "couldn'"'"'t remove $cg" >&2; fi' EXIT
    # wait_port NAME FILE PID: waits until FILE has a port, or fails if PID exits.
    wait_port() {
      for _ in $(seq 1000); do
        if jq -e .port "$2" >/dev/null 2>&1; then return 0; fi
        kill -0 "$3" 2>/dev/null || { echo "salsa-dev testenv $1 failed" >&2; exit 1; }
        sleep 0.01
      done
    }
    wait_port sshd "$tmp/sshd.json" "$sshd"
    # [recording] first, then [terminal]: tables before the [[target]] tables.
    if [[ -n ${SALSA_DEV_RECORDING:-}${SALSA_DEV_RECORDING_INPUT:-}${SALSA_DEV_FREEZE_AFTER_S:-} ]]; then
      echo '[recording]' >>"$tmp/salsa.toml"
      if [[ -n ${SALSA_DEV_RECORDING:-} ]]; then
        jq -rn --arg v "$SALSA_DEV_RECORDING" '"mode = \($v | tojson)"' >>"$tmp/salsa.toml"
      fi
      if [[ -n ${SALSA_DEV_RECORDING_INPUT:-} ]]; then echo 'input = true' >>"$tmp/salsa.toml"; fi
      if [[ -n ${SALSA_DEV_FREEZE_AFTER_S:-} ]]; then
        printf 'freeze_after_s = %s\n' "$SALSA_DEV_FREEZE_AFTER_S" >>"$tmp/salsa.toml"
      fi
      echo >>"$tmp/salsa.toml"
    fi
    # Then the witnesses: a file off the spool, and a webhook when asked.
    witness=${XDG_STATE_HOME:-$HOME/.local/state}/salsa-witness${SALSA_SLOT:+-slot$SALSA_SLOT}/anchors.jsonl
    mkdir -p -m 0700 "$(dirname "$witness")"
    jq -rn --arg p "$witness" '"[[witness]]\nname = \"local-file\"\nkind = \"file\"\npath = \($p | tojson)\n"' >>"$tmp/salsa.toml"
    if [[ -n ${SALSA_DEV_WITNESS_URL:-} ]]; then
      jq -rn --arg u "$SALSA_DEV_WITNESS_URL" '"[[witness]]\nname = \"webhook\"\nkind = \"webhook\"\nurl = \($u | tojson)"' >>"$tmp/salsa.toml"
      if [[ -n ${SALSA_DEV_WITNESS_CA:-} ]]; then
        ca=$SALSA_DEV_WITNESS_CA
        [[ $ca == /* ]] || ca=$PWD/$ca
        jq -rn --arg c "$ca" '"ca_file = \($c | tojson)"' >>"$tmp/salsa.toml"
      fi
      echo >>"$tmp/salsa.toml"
      echo "witness webhook: $SALSA_DEV_WITNESS_URL"
    fi
    echo "witness: $witness (target/debug/salsa anchor verify --state-dir $state --witness $witness)"
    # The Salsa client's downloads, which a client target's enrolment links to:
    # this machine's and Windows'.
    tools/client/bundle.sh --bin target/debug/salsa-client --out "$tmp/downloads" >/dev/null
    tools/client/bundle.sh --bin {{ client_windows }} --out "$tmp/downloads" >/dev/null
    jq -rn --arg d "$tmp/downloads" '"[client]\ndownloads = \($d | tojson)\n"' >>"$tmp/salsa.toml"
    echo "client downloads: $(cd "$tmp/downloads" && echo salsa-client-*) at /download/"
    if [[ -n ${SALSA_DEV_OSC52:-} ]]; then
      jq -rn --arg v "$SALSA_DEV_OSC52" '"[terminal]\nosc52 = \($v | tojson)\n"' >>"$tmp/salsa.toml"
    fi
    if [[ -n $embed ]]; then
      # The hosts' origins, and one with no host on it, for a page of the session's own: embed-page
      # reads it from the state directory, so it serves only beside this recipe.
      node web/tests/e2e/embed-hosts.ts toml "${embed_ports[@]}" >"$tmp/embed.toml"
      tools/harness/embed-page --list-origin {{ port_embed_page }} <"$tmp/embed.toml" >>"$tmp/salsa.toml"
      echo >>"$tmp/salsa.toml"
      echo "http://localhost:{{ port_embed_page }}" >"$state/dev-embed-page"
      echo "embed: origins http://localhost:{{ port_embed_plain }}, :{{ port_embed_react }} and :{{ port_embed_iframe }}, principal dev"
      echo "embed: a page of your own: http://localhost:{{ port_embed_page }} (tools/harness/embed-page DIR serves it there)"
    fi
    # The RDP hosts reset in-channel, unless SALSA_DEV_RDP_RESET=0.
    case ${SALSA_DEV_RDP_RESET:-1} in
      1) rdp_reset=(--gfx-reset); rdp_audio=(--audio --resize); echo "rdp hosts: reset in-channel (the patched shadow server)" ;;
      0) rdp_reset=(); rdp_audio=(); echo "rdp hosts: stock (no in-channel reset, and no sound on dev-rdp)" ;;
      *) echo "SALSA_DEV_RDP_RESET: $SALSA_DEV_RDP_RESET isn't 0 or 1" >&2; exit 1 ;;
    esac
    # AAC passthrough: dev-rdp's server offers AAC as Windows does, with SALSA_DEV_RDP_AAC=1.
    if [[ ${SALSA_DEV_RDP_AAC:-0} == 1 && ${#rdp_audio[@]} -gt 0 ]]; then
      rdp_audio=(--aac --resize); echo "dev-rdp's sound: AAC, one access unit a block, as Windows sends it"
    fi
    if [[ -n ${SALSA_DEV_RDP_CLASS:-} ]]; then
      [[ $SALSA_DEV_RDP_CLASS == lean || $SALSA_DEV_RDP_CLASS == full ]] ||
        { echo "SALSA_DEV_RDP_CLASS: $SALSA_DEV_RDP_CLASS isn't lean or full" >&2; exit 1; }
    fi
    # The Video profile: the default. A lean session takes it where its host resets as Video
    # (the gateway relays the host's H.264 to the browser, and decodes none of it); a full
    # session's needs salsa frame's H.264 decoder, which is SALSA_DEV_H264=1's build's.
    # SALSA_DEV_RDP_PROFILE=text keeps the Text profile.
    case ${SALSA_DEV_RDP_PROFILE:-video} in
      video) rdp_profile=video ;;
      text) rdp_profile=text ;;
      *) echo "SALSA_DEV_RDP_PROFILE: $SALSA_DEV_RDP_PROFILE isn't video or text" >&2; exit 1 ;;
    esac
    # dev-rdp-avc's codec: AVC420, or AVC444 with SALSA_DEV_RDP_AVC=444.
    case ${SALSA_DEV_RDP_AVC:-420} in
      420) rdp_avc=avc420 ;;
      444) rdp_avc=avc444 ;;
      *) echo "SALSA_DEV_RDP_AVC: $SALSA_DEV_RDP_AVC isn't 420 or 444" >&2; exit 1 ;;
    esac
    # Forced Epochs: on while the hosts reset in-channel, unless SALSA_DEV_RDP_EPOCHS says.
    case ${SALSA_DEV_RDP_EPOCHS:-} in
      "") if [[ ${SALSA_DEV_RDP_RESET:-1} == 1 ]]; then rdp_epochs=in-channel; else rdp_epochs=""; fi ;;
      off|in-channel) rdp_epochs=$SALSA_DEV_RDP_EPOCHS ;;
      *) echo "SALSA_DEV_RDP_EPOCHS: $SALSA_DEV_RDP_EPOCHS isn't off or in-channel" >&2; exit 1 ;;
    esac
    # The decoder alone in [rdp]: the class goes in each rdp target's table, and the
    # profile and forced Epochs follow the probes, below.
    if [[ $rdp_profile == video && ${#h264[@]} -gt 0 ]]; then printf '[rdp]\nh264_decoder = "openh264"\n\n' >>"$tmp/salsa.toml"; fi
    if [[ $rdp_epochs == in-channel ]]; then rdp_epoch=(--epoch); else rdp_epoch=(); fi
    echo "rdp epochs: ${rdp_epochs:-off}"
    if [[ -n ${SALSA_DEV_RDP_CLASS:-} ]]; then echo "rdp class: $SALSA_DEV_RDP_CLASS"; fi
    if [[ $rdp_profile == video && ${#h264[@]} -gt 0 ]]; then
      echo "rdp profile: video (salsa frame decodes H.264 with OpenH264)"
    elif [[ $rdp_profile == video ]]; then
      echo "rdp profile: video for a lean session, which the browser alone decodes (SALSA_DEV_H264=1 builds salsa frame's H.264 decoder in, for a full one)"
    else
      echo "rdp profile: text"
    fi
    if [[ -n ${SALSA_DEV_LIMITS:-} ]]; then
      echo '[limits]' >>"$tmp/salsa.toml"
      IFS=, read -ra limits <<<"$SALSA_DEV_LIMITS"
      for limit in "${limits[@]}"; do
        [[ $limit =~ ^([a-z_]+)=([0-9]+)$ ]] || { echo "SALSA_DEV_LIMITS: $limit isn't KEY=N" >&2; exit 1; }
        printf '%s = %s\n' "${BASH_REMATCH[1]}" "${BASH_REMATCH[2]}" >>"$tmp/salsa.toml"
      done
      echo >>"$tmp/salsa.toml"
      echo "limits: $SALSA_DEV_LIMITS"
    fi
    # A push service the config lists (`[notify] push_services`), such as the
    # harness's stand-in (`tools/harness/browser start --firefox --push` prints its URL).
    if [[ -n ${SALSA_DEV_PUSH_SERVICE:-} ]]; then
      [[ $SALSA_DEV_PUSH_SERVICE =~ ^https?://[^/]+$ ]] || { echo "SALSA_DEV_PUSH_SERVICE: $SALSA_DEV_PUSH_SERVICE isn't http(s)://HOST[:PORT]" >&2; exit 1; }
      printf '[notify]\npush_services = ["%s"]\n\n' "$SALSA_DEV_PUSH_SERVICE" >>"$tmp/salsa.toml"
      echo "push service: $SALSA_DEV_PUSH_SERVICE"
    fi
    # A Teams bot on the harness's stand-in (tools/harness/teams-service).
    if [[ -n ${SALSA_DEV_TEAMS:-} ]]; then
      [[ $SALSA_DEV_TEAMS =~ ^https?://[^/]+$ ]] || { echo "SALSA_DEV_TEAMS: $SALSA_DEV_TEAMS isn't http(s)://HOST[:PORT]" >&2; exit 1; }
      [[ -n ${SALSA_DEV_TEAMS_SECRET:-} ]] || { echo "SALSA_DEV_TEAMS needs SALSA_DEV_TEAMS_SECRET, the stand-in's --app-password-file" >&2; exit 1; }
      printf '[teams]\napp_id = "salsa-stand-in-bot"\napp_password_file = "%s"\nbot_framework = "%s"\n' "$SALSA_DEV_TEAMS_SECRET" "$SALSA_DEV_TEAMS" >>"$tmp/salsa.toml"
      if [[ -n ${SALSA_DEV_TEAMS_OTHERS:-} ]]; then
        printf 'tenant = "stand-in-tenant"\nother_recipients = %s\n' "$(jq -cn --arg o "$SALSA_DEV_TEAMS_OTHERS" '$o | split(",")')" >>"$tmp/salsa.toml"
        echo "teams other recipients: $SALSA_DEV_TEAMS_OTHERS"
      fi
      echo >>"$tmp/salsa.toml"
      echo "teams bot: $SALSA_DEV_TEAMS"
    fi
    if [[ -n ${SALSA_DEV_BUDGET:-} ]]; then
      echo '[budget]' >>"$tmp/salsa.toml"
      IFS=, read -ra budget <<<"$SALSA_DEV_BUDGET"
      for key in "${budget[@]}"; do
        [[ $key =~ ^([a-z_]+)=([0-9]+)$ ]] || { echo "SALSA_DEV_BUDGET: $key isn't KEY=N" >&2; exit 1; }
        printf '%s = %s\n' "${BASH_REMATCH[1]}" "${BASH_REMATCH[2]}" >>"$tmp/salsa.toml"
      done
      echo >>"$tmp/salsa.toml"
      echo "budget: $SALSA_DEV_BUDGET"
    fi
    if [[ -n ${SALSA_DEV_CGROUPS:-} ]]; then
      IFS=, read -ra keys <<<"$SALSA_DEV_CGROUPS"
      declare -A rows=()
      for key in "${keys[@]}"; do
        [[ $key =~ ^(terminal|agent)\.([a-z_]+)=([0-9]+)$ ]] ||
          { echo "SALSA_DEV_CGROUPS: $key isn't CLASS.KEY=N, with CLASS terminal or agent" >&2; exit 1; }
        rows[${BASH_REMATCH[1]}]+="${BASH_REMATCH[2]} = ${BASH_REMATCH[3]}"$'\n'
      done
      for class in terminal agent; do
        if [[ -n ${rows[$class]:-} ]]; then
          printf '[cgroups.%s]\n%s\n' "$class" "${rows[$class]}" >>"$tmp/salsa.toml"
        fi
      done
      echo "cgroups: $SALSA_DEV_CGROUPS"
    fi
    if [[ -n ${SALSA_DEV_GPU:-} ]]; then
      [[ $SALSA_DEV_GPU == software || $SALSA_DEV_GPU == nvenc ]] ||
        { echo "SALSA_DEV_GPU: $SALSA_DEV_GPU isn't software or nvenc" >&2; exit 1; }
      jq -rn --arg b "$SALSA_DEV_GPU" '"[gpu]\nbackend = \($b | tojson)"' >>"$tmp/salsa.toml"
      if [[ -n ${SALSA_DEV_GPU_DRIVER_DIR:-} ]]; then
        jq -rn --arg d "$SALSA_DEV_GPU_DRIVER_DIR" '"driver_dir = \($d | tojson)"' >>"$tmp/salsa.toml"
      fi
      if [[ -n ${SALSA_DEV_GPU_PRESET:-} ]]; then
        jq -rn --arg p "$SALSA_DEV_GPU_PRESET" '"preset = \($p | tojson)"' >>"$tmp/salsa.toml"
      fi
      if [[ -n ${SALSA_DEV_GPU_SESSIONS:-} ]]; then
        [[ $SALSA_DEV_GPU_SESSIONS =~ ^[0-9]+$ ]] ||
          { echo "SALSA_DEV_GPU_SESSIONS: $SALSA_DEV_GPU_SESSIONS isn't a number" >&2; exit 1; }
        printf 'sessions = %s\n' "$SALSA_DEV_GPU_SESSIONS" >>"$tmp/salsa.toml"
      fi
      echo >>"$tmp/salsa.toml"
      echo "gpu: $SALSA_DEV_GPU"
    fi
    if [[ -n ${SALSA_DEV_HOST_CA:-} ]]; then
      trust='host_ca = \(.host_ca | tojson)'
      echo "dev-ssh trusts the sshd's host CA ($(jq -r .dir "$tmp/sshd.json")/host_ca.pub), not its pin"
    else
      trust='host_key_sha256 = \(.host_key_sha256 | tojson)'
    fi
    jq -r '"[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = \(.port)\nuser = \(.user | tojson)\n'"$trust"'"' \
      "$tmp/sshd.json" >>"$tmp/salsa.toml"
    if [[ -n ${SALSA_DEV_TAGS:-} ]]; then
      jq -rn --arg t "$SALSA_DEV_TAGS" '"tags = \($t | split(",") | tojson)"' >>"$tmp/salsa.toml"
      echo "dev-ssh's, dev-vnc's and the RDP desktops' tags: $SALSA_DEV_TAGS"
    fi
    if [[ -n ${SALSA_DEV_SUDO:-} ]]; then
      sudo_path=$SALSA_DEV_SUDO
      [[ $sudo_path == /* ]] || sudo_path=$PWD/$sudo_path
      jq -rn --arg v "$sudo_path" '"sudo_path = \($v | tojson)\n"' >>"$tmp/salsa.toml"
      # The secret goes to the vault on stdin, through printf, a builtin: never a process's
      # argument.
      printf '%s\n' "${SALSA_DEV_SUDO_SECRET:-fake-sudo-password}" |
        target/debug/salsa secret set dev-sudo --target dev-ssh --replace >/dev/null
      echo "dev-ssh's sudo is $sudo_path, with the vault's secret dev-sudo"
    fi
    # prod-ssh: dev-ssh's sshd again, always tagged prod, whatever SALSA_DEV_TAGS says. After
    # sudo_path: a key after a [[target]] table belongs to it, and sudo_path above is dev-ssh's.
    jq -r '"\n[[target]]\nname = \"prod-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = \(.port)\nuser = \(.user | tojson)\n'"$trust"'\ntags = [\"prod\"]"' \
      "$tmp/sshd.json" >>"$tmp/salsa.toml"
    echo "prod-ssh: dev-ssh's sshd again, tagged prod: the built-in policy holds an agent's commands and file writes there until a person confirms them"
    if [[ -n ${SALSA_DEV_DENIED_TARGETS:-} ]]; then
      for denied in "metadata 169.254.169.254 22" "salsa-self 127.0.0.1 {{ port_dev }}"; do
        read -r name host port <<<"$denied"
        jq -r --arg name "$name" --arg host "$host" --argjson port "$port" \
          '"\n[[target]]\nname = \($name | tojson)\nkind = \"ssh\"\nhost = \($host | tojson)\nport = \($port)\nuser = \(.user | tojson)\nhost_key_sha256 = \(.host_key_sha256 | tojson)"' \
          "$tmp/sshd.json" >>"$tmp/salsa.toml"
      done
      echo "the targets metadata and salsa-self are there for the dialer to refuse"
    fi
    if [[ -n ${SALSA_DEV_WRONG_HOST:-} ]]; then
      jq -r '"\n[[target]]\nname = \"wrong-host\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = \(.port)\nuser = \(.user | tojson)\nhost_key_sha256 = \(.host_key_sha256 | tojson)"' \
        "$tmp/sshd.json" >>"$tmp/salsa.toml"
      echo "the target wrong-host points at dev-ssh's sshd, which doesn't list its principal"
    fi
    if [[ -n ${SALSA_DEV_AUTH:-} ]]; then
      # The answers and the password come from /dev/urandom through pipes, and reach files only
      # through printf, a builtin: none is ever a process's argument.
      random=$(od -An -tu4 -N4 /dev/urandom)
      code=$(printf '%06d' $((random % 1000000)))
      random=$(od -An -tu4 -N4 /dev/urandom)
      pin=$(printf '%04d' $((random % 10000)))
      password=$(head -c 18 /dev/urandom | base64 | tr '+/' 'xy')
      (umask 077; printf '{"accounts": [\n  {"user": "otp", "methods": ["publickey", "keyboard-interactive"],\n   "rounds": [{"name": "", "instruction": "Salsa'"'"'s test server asks for a code and a PIN.", "prompts": [\n     {"prompt": "Verification code: ", "echo": true, "answer": "%s"},\n     {"prompt": "PIN: ", "echo": false, "answer": "%s"}]}]},\n  {"user": "pw", "methods": ["password"], "password": "%s"}\n]}\n' \
        "$code" "$pin" "$password" >"$tmp/accounts.json")
      target/debug/salsa-dev testenv authsshd --json --config "$tmp/accounts.json" >"$tmp/authsshd.json" &
      authsshd=$!
      wait_port authsshd "$tmp/authsshd.json" "$authsshd"
      cat "$tmp/user-ca.pub" >>"$(jq -r .user_ca_keys "$tmp/authsshd.json")"
      echo dev-otp/otp >>"$(jq -r .principals "$tmp/authsshd.json")"
      printf '%s\n' "$password" | target/debug/salsa secret set dev-password --target dev-password --replace >/dev/null
      unset password
      for t in "dev-otp otp" "dev-password pw"; do
        read -r name user <<<"$t"
        jq -r --arg name "$name" --arg user "$user" \
          '"\n[[target]]\nname = \($name | tojson)\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = \(.port)\nuser = \($user | tojson)\nhost_key_sha256 = \(.host_key_sha256 | tojson)"' \
          "$tmp/authsshd.json" >>"$tmp/salsa.toml"
      done
      # dev-password's table is the last: the key belongs to it.
      printf 'password_ref = "dev-password"\n' >>"$tmp/salsa.toml"
      jq -r '"authsshd on 127.0.0.1:\(.port) (directory \(.dir)); auth log \(.auth_log)"' "$tmp/authsshd.json"
      echo "dev-otp asks for the code $code and the PIN $pin; dev-password logs in with the vault's dev-password"
    fi
    # The desktops' clipboard policy: `salsa serve` checks the value.
    clipboard=${SALSA_DEV_CLIPBOARD:-both}
    # dev-vnc: an X desktop with an xterm, over VNC with an 8-character
    # random password. It reaches files only through printf, a builtin, and the vault through
    # stdin: never a process's argument.
    vnc_pw=$(head -c 64 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 8)
    (umask 077; printf '%s\n' "$vnc_pw" >"$tmp/vnc-password")
    printf '%s\n' "$vnc_pw" | target/debug/salsa secret set dev-vnc-password --target dev-vnc --replace >/dev/null
    unset vnc_pw
    target/debug/salsa-dev testenv vnc --password-file "$tmp/vnc-password" --json >"$tmp/vnc.json" &
    vnc=$!
    wait_port vnc "$tmp/vnc.json" "$vnc"
    jq -r --arg c "$clipboard" '"\n[[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = \(.port)\npassword_ref = \"dev-vnc-password\"\nclipboard = \($c | tojson)"' \
      "$tmp/vnc.json" >>"$tmp/salsa.toml"
    # SALSA_DEV_TAGS tags the desktops too: a held act on a prod desktop.
    if [[ -n ${SALSA_DEV_TAGS:-} ]]; then
      jq -rn --arg t "$SALSA_DEV_TAGS" '"tags = \($t | split(",") | tojson)"' >>"$tmp/salsa.toml"
    fi
    jq -r '"dev-vnc: Xvfb \(.display) (\(.width)x\(.height)) with an xterm; x11vnc on 127.0.0.1:\(.port) with VNC authentication (the vault'"'"'s dev-vnc-password)"' \
      "$tmp/vnc.json"
    # dev-vnc-tiger: a second desktop, served by TigerVNC's Xvnc (the X server and the
    # VNC server in one) with VNC authentication and its own random password, in ZRLE.
    tiger_pw=$(head -c 64 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 8)
    (umask 077; printf '%s\n' "$tiger_pw" >"$tmp/tiger-password")
    printf '%s\n' "$tiger_pw" | target/debug/salsa secret set dev-vnc-tiger-password --target dev-vnc-tiger --replace >/dev/null
    unset tiger_pw
    target/debug/salsa-dev testenv vnc --server tigervnc --password-file "$tmp/tiger-password" --json >"$tmp/tiger.json" &
    tiger=$!
    wait_port vnc "$tmp/tiger.json" "$tiger"
    jq -r --arg c "$clipboard" '"\n[[target]]\nname = \"dev-vnc-tiger\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = \(.port)\npassword_ref = \"dev-vnc-tiger-password\"\nclipboard = \($c | tojson)"' \
      "$tmp/tiger.json" >>"$tmp/salsa.toml"
    jq -r '"dev-vnc-tiger: Xvnc \(.display) (\(.width)x\(.height)) with an xterm; TigerVNC on 127.0.0.1:\(.port) with VNC authentication (the vault'"'"'s dev-vnc-tiger-password)"' \
      "$tmp/tiger.json"
    # dev-vnc-x509: TigerVNC over VeNCrypt X509Vnc, the target pinned to the testenv's certificate.
    x509_pw=$(head -c 64 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 8)
    (umask 077; printf '%s\n' "$x509_pw" >"$tmp/x509-password")
    printf '%s\n' "$x509_pw" | target/debug/salsa secret set dev-vnc-x509-password --target dev-vnc-x509 --replace >/dev/null
    unset x509_pw
    target/debug/salsa-dev testenv vnc --server tigervnc --security x509vnc --password-file "$tmp/x509-password" --json >"$tmp/x509.json" &
    x509=$!
    wait_port vnc "$tmp/x509.json" "$x509"
    jq -r --arg c "$clipboard" '"\n[[target]]\nname = \"dev-vnc-x509\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = \(.port)\npassword_ref = \"dev-vnc-x509-password\"\ncert_sha256 = \"\(.cert_sha256)\"\nclipboard = \($c | tojson)"' \
      "$tmp/x509.json" >>"$tmp/salsa.toml"
    jq -r '"dev-vnc-x509: Xvnc \(.display) (\(.width)x\(.height)) with an xterm; TigerVNC on 127.0.0.1:\(.port) over VeNCrypt X509Vnc, pinned to \(.cert_sha256) (the vault'"'"'s dev-vnc-x509-password)"' \
      "$tmp/x509.json"
    # WebSocket targets and sandboxes: a second vnc testenv without VNC authentication,
    # the sandbox desktop, as E2B's desktop stream serves without requireAuth; websockify on it
    # (E2B's desktop relay) and websocat on the sshd (E2B's SSH recipe), each behind a `testenv
    # wsproxy` (an HTTPS front) that wants the header e2b-traffic-access-token with the vault's
    # dev-ws-token: the targets dev-vnc-ws and dev-ssh-ws. Two more wsproxies, without the header,
    # are the sandboxes an agent opens with session_open{ephemeral}, printed after the Open line.
    free_port() { python3 -I -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
    # wait_tcp NAME PORT PID: waits until 127.0.0.1:PORT accepts, or fails if PID exits.
    wait_tcp() {
      for _ in $(seq 1500); do
        if (exec 3<>"/dev/tcp/127.0.0.1/$2") 2>/dev/null; then return 0; fi
        kill -0 "$3" 2>/dev/null || { echo "$1 failed" >&2; exit 1; }
        sleep 0.01
      done
      echo "$1 isn't listening on $2" >&2
      exit 1
    }
    for tool in websockify websocat; do
      command -v "$tool" >/dev/null || { echo "$tool isn't on PATH: run just dev-ssh in the dev shell (nix develop, or direnv reload after a flake change)" >&2; exit 1; }
    done
    target/debug/salsa-dev testenv vnc --json >"$tmp/sbx-vnc.json" &
    ws="$ws $!"
    wait_port vnc "$tmp/sbx-vnc.json" "$!"
    wsk_port=$(free_port)
    websockify "127.0.0.1:$wsk_port" "127.0.0.1:$(jq -r .port "$tmp/sbx-vnc.json")" >"$tmp/websockify.log" 2>&1 &
    ws="$ws $!"
    wait_tcp websockify "$wsk_port" "$!"
    wsc_port=$(free_port)
    websocat --binary --exit-on-eof "ws-l:127.0.0.1:$wsc_port" "tcp:127.0.0.1:$(jq -r .port "$tmp/sshd.json")" >"$tmp/websocat.log" 2>&1 &
    ws="$ws $!"
    wait_tcp websocat "$wsc_port" "$!"
    ws_token=$(head -c 64 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 32)
    (umask 077; printf 'e2b-traffic-access-token=%s\n' "$ws_token" >"$tmp/ws-header")
    printf '%s' "$ws_token" | target/debug/salsa secret set dev-ws-token --target dev-vnc-ws --target dev-ssh-ws --replace >/dev/null
    unset ws_token
    # wsproxy NAME TO [HEADER]: a wsproxy in front of 127.0.0.1:TO, its JSON in $tmp/NAME.json;
    # with HEADER, it wants the header $tmp/ws-header holds (the stand-in takes it as an argument,
    # as its --require-header does; the vault got it through stdin).
    wsproxy() {
      local args=(--to "127.0.0.1:$2")
      if [[ -n ${3:-} ]]; then local h; read -r h <"$tmp/ws-header"; args+=(--require-header "$h"); fi
      target/debug/salsa-dev testenv wsproxy --json "${args[@]}" >"$tmp/$1.json" &
      ws="$ws $!"
      wait_port wsproxy "$tmp/$1.json" "$!"
    }
    wsproxy vnc-ws "$wsk_port" header
    wsproxy ssh-ws "$wsc_port" header
    wsproxy sbx-vnc-ws "$wsk_port"
    wsproxy sbx-ssh-ws "$wsc_port"
    jq -r '"\n[[target]]\nname = \"dev-vnc-ws\"\nkind = \"vnc\"\nurl = \"wss://localhost:\(.port)/websockify\"\ncert_sha256 = \(.cert_sha256 | tojson)\nheaders = { \"e2b-traffic-access-token\" = \"dev-ws-token\" }"' \
      "$tmp/vnc-ws.json" >>"$tmp/salsa.toml"
    jq -r --slurpfile s "$tmp/sshd.json" '"\n[[target]]\nname = \"dev-ssh-ws\"\nkind = \"ssh\"\nurl = \"wss://localhost:\(.port)/\"\nuser = \($s[0].user | tojson)\nhost_key_sha256 = \($s[0].host_key_sha256 | tojson)\ncert_sha256 = \(.cert_sha256 | tojson)\nheaders = { \"e2b-traffic-access-token\" = \"dev-ws-token\" }"' \
      "$tmp/ssh-ws.json" >>"$tmp/salsa.toml"
    jq -r '"dev-vnc-ws: Xvfb \(.display) (\(.width)x\(.height)) with an xterm, no VNC authentication; websockify behind wsproxy (which wants e2b-traffic-access-token: the vault'"'"'s dev-ws-token)"' "$tmp/sbx-vnc.json"
    echo "dev-ssh-ws: the sshd through websocat --binary, behind wsproxy (the same header); wsproxy logs $(jq -r .log_file "$tmp/vnc-ws.json") and $(jq -r .log_file "$tmp/ssh-ws.json")"
    sandboxes=$(jq -rn --slurpfile v "$tmp/sbx-vnc-ws.json" --slurpfile s "$tmp/sbx-ssh-ws.json" --slurpfile d "$tmp/sshd.json" \
      '"sandbox vnc: wss://localhost:\($v[0].port)/websockify cert_sha256=\($v[0].cert_sha256)\nsandbox ssh: wss://localhost:\($s[0].port)/ cert_sha256=\($s[0].cert_sha256) user=\($d[0].user) host_key_sha256=\($d[0].host_key_sha256) name=sbx-demo"')
    # dev-rdp: an X desktop with an xterm, over RDP with NLA. Its random password, too,
    # reaches files only through printf and the vault only through stdin.
    rdp_pw=$(head -c 64 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 24)
    (umask 077; printf '%s\n' "$rdp_pw" >"$tmp/rdp-password")
    printf '%s\n' "$rdp_pw" | target/debug/salsa secret set dev-rdp-password --target dev-rdp --replace >/dev/null
    unset rdp_pw
    # dev-rdp logs in with Kerberos: the test realm, SALSA.TEST (`testenv kdc`, with
    # salsa and alice), through its KDC proxy, which the dialer reaches as it reaches the host. The
    # patched server accepts Kerberos (`--kerberos`); the stock one (SALSA_DEV_RDP_RESET=0) can't,
    # so then dev-rdp opts in to NTLM and there is no dev-rdp-you.
    rdp_kerberos=()
    if [[ ${#rdp_reset[@]} -gt 0 ]]; then
      alice_pw=$(head -c 64 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 16)
      (umask 077; printf '%s\n' "$alice_pw" >"$tmp/alice-password")
      unset alice_pw
      target/debug/salsa-dev testenv kdc --account "salsa=$tmp/rdp-password" --account "alice=$tmp/alice-password" --json >"$tmp/kdc.json" &
      kdc=$!
      for _ in $(seq 1000); do
        if jq -e .proxy "$tmp/kdc.json" >/dev/null 2>&1; then break; fi
        if ! kill -0 "$kdc" 2>/dev/null; then echo "testenv kdc exited" >&2; exit 1; fi
        sleep 0.02
      done
      jq -e .proxy "$tmp/kdc.json" >/dev/null || { echo "testenv kdc didn't start" >&2; exit 1; }
      rdp_kerberos=(--kerberos "$tmp/kdc.json")
    fi
    # dev-rdp's sound and its resize come with the patched server.
    target/debug/salsa-dev testenv rdp "${rdp_reset[@]}" "${rdp_audio[@]}" "${rdp_kerberos[@]}" --password-file "$tmp/rdp-password" --json >"$tmp/rdp.json" &
    rdp=$!
    wait_port rdp "$tmp/rdp.json" "$rdp"
    rdp_tags() {
      if [[ -n ${SALSA_DEV_TAGS:-} ]]; then
        jq -rn --arg t "$SALSA_DEV_TAGS" '"tags = \($t | split(",") | tojson)"' >>"$tmp/salsa.toml"
      fi
      if [[ -n ${SALSA_DEV_RDP_CLASS:-} ]]; then printf 'class = "%s"\n' "$SALSA_DEV_RDP_CLASS" >>"$tmp/salsa.toml"; fi
    }
    if [[ -n $kdc ]]; then
      # dev-rdp's vaulted salsa logs on with Restricted Admin; dev-rdp-you, on the same host, asks
      # the person who opens it (delegate).
      for t in dev-rdp dev-rdp-you; do
        jq -r --arg c "$clipboard" --arg t "$t" --slurpfile k "$tmp/kdc.json" '"\n[[target]]\nname = \($t | tojson)\nkind = \"rdp\"\nhost = \"localhost\"\nport = \(.port)\ncert_sha256 = \(.cert_sha256 | tojson)\nauth = \"kerberos\"\nrealm = \($k[0].realm | tojson)\nkdc = \($k[0].proxy | tojson)\nkdc_cert_sha256 = \($k[0].proxy_cert_sha256 | tojson)\n" + (if $t == "dev-rdp" then "user = \(.user | tojson)\npassword_ref = \"dev-rdp-password\"\n" else "credentials = \"prompt\"\n" end) + "clipboard = \($c | tojson)"' \
          "$tmp/rdp.json" >>"$tmp/salsa.toml"
        rdp_tags
      done
    else
      jq -r --arg c "$clipboard" '"\n[[target]]\nname = \"dev-rdp\"\nkind = \"rdp\"\nhost = \"127.0.0.1\"\nport = \(.port)\nuser = \(.user | tojson)\npassword_ref = \"dev-rdp-password\"\nauth = \"ntlm\"\ncert_sha256 = \(.cert_sha256 | tojson)\nclipboard = \($c | tojson)"' \
        "$tmp/rdp.json" >>"$tmp/salsa.toml"
      rdp_tags
    fi
    jq -r '"dev-rdp: Xvfb \(.display) (\(.width)x\(.height)) with an xterm; FreeRDP'"'"'s shadow server on 127.0.0.1:\(.port) (user \(.user), the vault'"'"'s dev-rdp-password); log \(.log_file)\(if .audio_fifo then "; audio \(.audio_fifo)" else "" end)"' \
      "$tmp/rdp.json"
    if [[ -n $kdc ]]; then
      jq -r --arg j "$tmp/kdc.json" '"kerberos: realm \(.realm); KDC 127.0.0.1:\(.kdc_port) (log \(.log_file)); the shadow server'"'"'s own KDC 127.0.0.1:\(.host_kdc_port); KDC proxy \(.proxy) (log \(.proxy_log)); testenv kdc JSON \($j)"' "$tmp/kdc.json"
      echo "dev-rdp-you: dev-rdp's desktop, signing in as yourself: alice@SALSA.TEST, the password in $tmp/alice-password"
    fi
    jq -r 'select(.audio_fifo) | "dev-rdp'"'"'s sound: target/debug/salsa-dev tone --out \(.audio_fifo) --hz 440 --ms 30000 plays a 440 Hz tone for 30 s"' \
      "$tmp/rdp.json"
    # dev-rdp-progressive: a second desktop, whose shadow server sends Progressive.
    rdpp_pw=$(head -c 64 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 24)
    (umask 077; printf '%s\n' "$rdpp_pw" >"$tmp/rdp-progressive-password")
    printf '%s\n' "$rdpp_pw" | target/debug/salsa secret set dev-rdp-progressive-password --target dev-rdp-progressive --replace >/dev/null
    unset rdpp_pw
    target/debug/salsa-dev testenv rdp --codec progressive "${rdp_reset[@]}" --password-file "$tmp/rdp-progressive-password" --json >"$tmp/rdp-progressive.json" &
    rdpp=$!
    wait_port rdp "$tmp/rdp-progressive.json" "$rdpp"
    jq -r --arg c "$clipboard" '"\n[[target]]\nname = \"dev-rdp-progressive\"\nkind = \"rdp\"\nhost = \"127.0.0.1\"\nport = \(.port)\nuser = \(.user | tojson)\npassword_ref = \"dev-rdp-progressive-password\"\nauth = \"ntlm\"\ncert_sha256 = \(.cert_sha256 | tojson)\nclipboard = \($c | tojson)"' \
      "$tmp/rdp-progressive.json" >>"$tmp/salsa.toml"
    rdp_tags
    jq -r '"dev-rdp-progressive: Xvfb \(.display) (\(.width)x\(.height)) with an xterm; FreeRDP'"'"'s shadow server on 127.0.0.1:\(.port), sending Progressive (user \(.user), the vault'"'"'s dev-rdp-progressive-password)"' \
      "$tmp/rdp-progressive.json"
    # dev-rdp-avc: a third desktop, whose shadow server sends H.264 to a client that allows
    # it (the Video profile), and Planar otherwise. Always the patched server: only it sends AVC420
    # to a GFX 10 client, and restarts its stream with an IDR after a reset.
    rdpa_pw=$(head -c 64 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 24)
    (umask 077; printf '%s\n' "$rdpa_pw" >"$tmp/rdp-avc-password")
    printf '%s\n' "$rdpa_pw" | target/debug/salsa secret set dev-rdp-avc-password --target dev-rdp-avc --replace >/dev/null
    unset rdpa_pw
    target/debug/salsa-dev testenv rdp --codec "$rdp_avc" --gfx-reset --password-file "$tmp/rdp-avc-password" --json >"$tmp/rdp-avc.json" &
    rdpa=$!
    wait_port rdp "$tmp/rdp-avc.json" "$rdpa"
    jq -r --arg c "$clipboard" '"\n[[target]]\nname = \"dev-rdp-avc\"\nkind = \"rdp\"\nhost = \"127.0.0.1\"\nport = \(.port)\nuser = \(.user | tojson)\npassword_ref = \"dev-rdp-avc-password\"\nauth = \"ntlm\"\ncert_sha256 = \(.cert_sha256 | tojson)\nclipboard = \($c | tojson)"' \
      "$tmp/rdp-avc.json" >>"$tmp/salsa.toml"
    rdp_tags
    jq -r --arg avc "${rdp_avc^^}" '"dev-rdp-avc: Xvfb \(.display) (\(.width)x\(.height)) with an xterm; FreeRDP'"'"'s shadow server sending \($avc) on 127.0.0.1:\(.port) (patched, in-channel reset; user \(.user), the vault'"'"'s dev-rdp-avc-password)"' \
      "$tmp/rdp-avc.json"
    if [[ $clipboard != both ]]; then echo "the desktops' clipboard: $clipboard"; fi
    jq -r '"sshd on 127.0.0.1:\(.port) (pid \(.pid), directory \(.dir)); log \(.log_file); certificates \(.auth_log)"' "$tmp/sshd.json"
    jq -r '"targets of your own: an ssh one on this sshd (port \(.port), user \(.user), pin \(.host_key_sha256)) needs NAME/\(.user) in \(.principals), an rdp one a testenv and a secret of its own: tools/harness/README.md, \"The test hosts\""' "$tmp/sshd.json"
    echo "recordings: $state/spool (target/debug/salsa recording list --state-dir $state)"
    # The probes that store what each rdp host allows (the header), each target with
    # its flags, run once salsa serve has the config's targets in its store. dev-rdp only over NTLM.
    rdp_probes=()
    if [[ -z $kdc && ${#rdp_epoch[@]} -gt 0 ]]; then rdp_probes+=("dev-rdp ${rdp_epoch[*]}"); fi
    if [[ ${#rdp_epoch[@]} -gt 0 ]]; then rdp_probes+=("dev-rdp-progressive ${rdp_epoch[*]}"); fi
    if [[ $rdp_profile == video || ${#rdp_epoch[@]} -gt 0 ]]; then
      rdp_probes+=("dev-rdp-avc ${rdp_epoch[*]} $(if [[ $rdp_profile == video ]]; then echo --profile video; fi)")
    fi
    if [[ ${#rdp_probes[@]} -gt 0 ]]; then
      (
        # This run's targets: dev-rdp-avc at this run's port (the state's may be an earlier run's).
        port=$(jq .port "$tmp/rdp-avc.json")
        for ((i = 0; i < 600; i++)); do
          target/debug/salsa target list --json --state-dir "$state" 2>/dev/null |
            jq -e --argjson p "$port" 'any(.targets[]; .name == "dev-rdp-avc" and .port == $p)' >/dev/null 2>&1 && break
          sleep 0.1
        done
        for p in "${rdp_probes[@]}"; do
          read -ra words <<<"$p"
          t=${words[0]}
          if target/debug/salsa rdp probe "$t" "${words[@]:1}" --seconds 2 --out "$tmp/probe-$t" --state-dir "$state" \
            >"$tmp/probe-$t.out" 2>"$tmp/probe-$t.err" </dev/null; then
            sed -n "s/^stored for $t: /rdp readiness: $t: /p" "$tmp/probe-$t.out"
          else
            echo "rdp readiness: $t: the probe failed ($tmp/probe-$t.err)"
          fi
        done
      ) &
    fi
    # What runs salsa serve's binary (the loop below names it): nothing, or the cgroup's wrapper.
    serve=()
    if [[ -n ${SALSA_DEV_CGROUP:-} ]]; then
      own=$(awk -F: '$1 == "0" { print $3 }' /proc/self/cgroup)
      parent=""
      for want in "cpu memory pids" "memory pids"; do
        cand=$(dirname "/sys/fs/cgroup$own")
        while [[ -z $parent && $cand == /sys/fs/cgroup/* ]]; do
          ok=1
          for c in $want; do grep -qw "$c" "$cand/cgroup.subtree_control" 2>/dev/null || ok=0; done
          if ((ok == 1)) && [[ -w $cand && -w $cand/cgroup.procs ]]; then parent=$cand; fi
          cand=$(dirname "$cand")
        done
        if [[ -n $parent ]]; then break; fi
      done
      if [[ -z $parent ]]; then
        echo "SALSA_DEV_CGROUP: no writable cgroup above /sys/fs/cgroup$own has memory and pids in its cgroup.subtree_control; run it from a shell under user@$(id -u).service, where systemd delegates them" >&2
        exit 1
      fi
      cg=$parent/salsa-dev-ssh-$$
      mkdir "$cg"
      echo "cgroup: $cg"
      # salsa serve alone in it: the wrapper moves itself in, then becomes salsa serve.
      serve=(sh -c 'echo $$ >"$0/cgroup.procs" && exec "$@"' "$cg")
    fi
    # Agents' sandboxes: the stand-ins at localhost, whose name may resolve to ::1 too.
    printf '\n[sandboxes]\ndomains = ["localhost"]\ncidrs = ["127.0.0.1/32", "::1/128"]\n' >>"$tmp/salsa.toml"
    # salsa serve writes its pid first, for the trap and dev-restart: on a terminal it is the
    # foreground job, and SIGTERM to this script reaches only this script.
    serve=(sh -c 'echo $$ >"$0" && exec "$@"' "$pidfile" "${serve[@]}")
    if [[ -n $dev_toml ]]; then mv "$tmp/salsa.toml" "$tmp/salsa.recipe.toml"; fi
    # `just dev-cluster`: N nodes of one instance in place of the one server, and a front
    # (tools/harness/cluster). Node 1 is this state directory's, on this port.
    if [[ -n ${SALSA_DEV_NODES:-} ]]; then
      if [[ -n $embed || -n ${SALSA_DEV_CGROUP:-} ]]; then
        echo "dev-cluster: not with dev-embed's hosts or SALSA_DEV_CGROUP" >&2
        exit 1
      fi
      config=(--config "$tmp/salsa.toml")
      if [[ -n $dev_toml ]]; then config=(--config "$tmp/salsa.recipe.toml" --merge "$dev_toml"); fi
      printf '%s\n' "$sandboxes"
      status=0
      urls=()
      if [[ -n ${SALSA_DEV_NODE_URLS:-} ]]; then urls=(--urls); fi
      python3 -I tools/harness/cluster serve --nodes "$SALSA_DEV_NODES" --state "$state" \
        --ports "$SALSA_DEV_NODE_PORTS" --front "$SALSA_DEV_FRONT" "${config[@]}" --dev "${urls[@]}" \
        --web-root web/dist -- --webtransport "${SALSA_DEV_WEBTRANSPORT:-off}" "${serve_args[@]}" || status=$?
      exit "$status"
    fi
    # `just dev-restart` stops salsa serve and leaves $restart: the server starts again on the same
    # state, its testenvs (and their ports and displays) kept. The embed hosts start again with it,
    # as the new server's dev principal has a new key. Otherwise the server's end is the script's.
    # `dev-restart --bin DIR` leaves DIR in $state/dev-restart.bin: the server starts on DIR/salsa,
    # with DIR/dist as its web root when DIR has one (tools/harness/at's); without it, on the checkout's.
    while :; do
      rm -f "$restart"
      if [[ -n $dev_toml ]]; then
        python3 -I tools/harness/dev-config merge "$tmp/salsa.recipe.toml" "$dev_toml" >"$tmp/salsa.toml.new"
        mv "$tmp/salsa.toml.new" "$tmp/salsa.toml"
      fi
      bin=target/debug/salsa
      web_root=web/dist
      if [[ -s $state/dev-restart.bin ]]; then
        bindir=$(<"$state/dev-restart.bin")
        bin=$bindir/salsa
        if [[ -e $bindir/dist/app/index.html ]]; then web_root=$bindir/dist; fi
        echo "salsa serve: $bin, web root $web_root (just dev-restart --bin $bindir)"
      fi
      if [[ -n $embed ]]; then
        # The hosts start once this run's server has written dev-agent.json (newer than the marker)
        # and listens. A host that fails sends this script SIGTERM, and the trap stops everything.
        : >"$tmp/embed-since"
        node web/tests/e2e/embed-hosts.ts serve "${embed_ports[@]}" --agent-file "$state/dev-agent.json" \
          --since "$tmp/embed-since" --server-port {{ port_dev }} --log-dir "$state" \
          --target 'dev-*' --target 'embed-*' --target prod-ssh --stop-on-fail $$ &
        hosts=$!
      fi
      status=0
      "${serve[@]}" "$bin" serve --dev --listen 127.0.0.1:{{ port_dev }} --state-dir "$state" --web-root "$web_root" --config "$tmp/salsa.toml" \
        --webtransport "${SALSA_DEV_WEBTRANSPORT:-on}" "${serve_args[@]}" | \
        (trap '' INT; exec jq --unbuffered -r --arg sbx "$sandboxes" '"Open " + .url + " and click dev-ssh (SWP at " + .swp + ", WebTransport " + (if .webtransport then "at " + .webtransport else "off" end) + "; pid " + (.pid | tostring) + ")\n" + $sbx') || status=$?
      [[ -e $restart ]] || exit "$status"
      echo "salsa serve stopped ($(<"$restart"), exit $status): starting it again on $state, the testenvs kept"
      if [[ -n $hosts ]]; then
        kill -TERM "$hosts" 2>/dev/null || true
        wait "$hosts" 2>/dev/null || true
        hosts=""
      fi
    done

# N nodes of one instance on this checkout (N is 2 to 9, by default 2): `just dev-ssh`
# (or with --login `just dev-login`, frank its admin), its test hosts and settings, with N salsa serve
# on one store in place of its one, and a front that sends each new connection to the next node in
# turn, as a load balancer does. Node 1 is the recipe's own: its state directory and port (8443,
# --login 8444); node I has a state directory of its own (salsa-nodeI, salsa-login-nodeI; -slotN after
# it with SALSA_SLOT) and port 8480 + I (--login 8490 + I). The front is on 8448 (--login 8449: the public
# URL, https://localhost:8449), each 100 × SALSA_SLOT above. It prints each node's URL and
# state directory, and the front's. `salsa node list --state-dir DIR` lists them; `just dev-restart
# --node I` restarts one; the harness takes a node by number or the front (`--node I|front`):
# tools/harness/README.md, "A cluster: just dev-cluster". WebTransport is off unless
# SALSA_DEV_WEBTRANSPORT says otherwise (the front carries TCP alone). `--urls` gives each node a URL of
# its own (`[node] url = "https://nI.localhost:PORT"`), where a session's page goes
# straight to its node.
# N nodes of dev-ssh (--login: of dev-login) on one store, behind a round-robin front.
[positional-arguments]
dev-cluster *args:
    #!/usr/bin/env bash
    set -euo pipefail
    n=2
    login=""
    urls=""
    for a in "$@"; do
      case $a in
        --login) login=1 ;;
        --urls) urls=1 ;;
        [2-9]) n=$a ;;
        *) echo "dev-cluster: takes N (2 to 9), --login and --urls, not $a" >&2; exit 2 ;;
      esac
    done
    if [[ -n $login ]]; then
      first={{ port_login }} base={{ port_nodes_login }} front={{ port_front_login }} recipe=dev-login
    else
      first={{ port_dev }} base={{ port_nodes }} front={{ port_front }} recipe=dev-ssh
    fi
    ports=$first
    for i in $(seq 2 "$n"); do ports+=",$((base + i))"; done
    for port in ${ports//,/ } $front; do
      if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
        echo "port $port is in use: is just $recipe or dev-cluster running in this checkout already? (ss -ltnp 'sport = :$port' names who)" >&2
        exit 1
      fi
    done
    export SALSA_DEV_NODES=$n SALSA_DEV_NODE_PORTS=$ports SALSA_DEV_FRONT=$front SALSA_DEV_NODE_URLS=$urls
    exec {{ quote(just_executable()) }} --justfile {{ quote(justfile()) }} "$recipe"

# Restart `just dev-ssh`'s (or dev-embed's) salsa serve on the same state directory, with its
# testenvs, their ports and their X displays kept: SIGTERM to the server (with --kill, SIGKILL, as a
# crash), then the recipe starts it again. Waits until the new server listens and has written its
# dev-agent.json (dev-embed: and its example hosts, started again on the new server's key, listen;
# at most 120 s), and prints its pid and binary; fails when no dev-ssh runs in this checkout,
# or when the server doesn't stop or start. The server starts with the same command line
# (SALSA_DEV_SERVE_ARGS kept) and with SALSA_DEV_TOML's file merged again, so an edit of the file
# takes effect; a file that isn't TOML now is refused before the server stops. Runs and sessions see what a restart of the server
# does: tools/harness/README.md, "An agent's LLM: the fake provider".
# `--bin DIR` starts it on DIR/salsa instead (and serves DIR/dist when DIR has one), until a
# restart without it, which goes back to the checkout's target/debug/salsa: a before/after measure
# is old, new, old, new with no copies (tools/harness/at builds a revision's DIR; README.md there,
# "Before and after"). `--bin target/release` runs this checkout's release build.
# `--node I` restarts node I of `just dev-cluster` (or `dev-cluster --login`), on its state
# directory and port, the other nodes kept; node 1 is dev-ssh's own, as without it.
# Restart dev-ssh's (or dev-embed's) salsa serve on its state, its testenvs kept; --kill for SIGKILL, --bin DIR for DIR/salsa, --node I for dev-cluster's node I.
[positional-arguments]
dev-restart *flags:
    #!/usr/bin/env bash
    set -euo pipefail
    sig=TERM
    bindir=""
    node=""
    while (($#)); do
      case $1 in
        --kill) sig=KILL; shift ;;
        --node)
          [[ $# -ge 2 && $2 =~ ^[1-9]$ ]] || { echo "dev-restart: --node needs a node's number, 1 to 9" >&2; exit 2; }
          node=$2; shift 2 ;;
        --bin)
          [[ $# -ge 2 ]] || { echo "dev-restart: --bin needs a directory that holds salsa (tools/harness/at's --into)" >&2; exit 2; }
          bindir=$2; shift 2 ;;
        *) echo "dev-restart: no flag $1 (--kill sends SIGKILL instead of SIGTERM; --bin DIR starts DIR/salsa; --node I restarts dev-cluster's node I)" >&2; exit 2 ;;
      esac
    done
    if [[ -n $bindir ]]; then
      if [[ ! -f $bindir/salsa || ! -x $bindir/salsa ]]; then
        echo "dev-restart: --bin $bindir: no executable salsa there (tools/harness/at REV --into DIR builds one)" >&2
        exit 2
      fi
      bindir=$(realpath -- "$bindir")
    fi
    state=${XDG_STATE_HOME:-$HOME/.local/state}/salsa${SALSA_SLOT:+-slot$SALSA_SLOT}
    port={{ port_dev }}
    # dev-cluster's node I: its state directory and port, from the cluster's description.
    if [[ -n $node ]]; then
      where=$(python3 -I tools/harness/cluster where "$node" 2>/dev/null || python3 -I tools/harness/cluster where --login "$node") ||
        { echo "dev-restart: --node $node: no just dev-cluster runs in this checkout" >&2; exit 1; }
      state=$(jq -r .state_dir <<<"$where")
      port=$(jq -r .port <<<"$where")
    fi
    pidfile=$state/dev-serve.pid
    # A node an admin removed has no server to stop: dev-cluster joins it again
    # with a new token, on a new state directory at the same path.
    if [[ -n $node && -e $state/dev-removed ]]; then
      echo "rejoin by just dev-restart" >"$state/dev-rejoin"
      for _ in $(seq 1200); do
        new=$(cat "$pidfile" 2>/dev/null || true)
        # Listed running (serving, draining or drained): its start wrote its row (the listener takes
        # connections before that).
        if [[ -n $new && ! -e $state/dev-removed ]] && kill -0 "$new" 2>/dev/null &&
          SALSA_BIN=target/debug/salsa python3 -I tools/harness/cluster listed "n$node" --state-dir "$state"; then
          echo "joined again: node $node, with a new join token, on a new state directory $state (salsa serve pid $new on https://127.0.0.1:$port)"
          exit 0
        fi
        sleep 0.1
      done
      echo "dev-restart: node $node didn't join the instance again within 120 s: just dev-cluster's output says why" >&2
      exit 1
    fi
    # The binary the recipe starts next: DIR's, or (no file) the checkout's. A rename, so the
    # recipe never reads half a path.
    next_bin() {
      if [[ -n $bindir ]]; then
        printf '%s\n' "$bindir" >"$state/dev-restart.bin.new"
        mv -f "$state/dev-restart.bin.new" "$state/dev-restart.bin"
      else
        rm -f "$state/dev-restart.bin"
      fi
    }
    # A node that ended unasked (kill -9) has no server to stop: dev-cluster
    # starts it again on its state directory.
    if [[ -n $node && -e $state/dev-down ]]; then
      next_bin
      echo "start by just dev-restart" >"$state/dev-start"
      for _ in $(seq 1200); do
        new=$(cat "$pidfile" 2>/dev/null || true)
        if [[ -n $new && ! -e $state/dev-down ]] && kill -0 "$new" 2>/dev/null &&
          SALSA_BIN=${bindir:-target/debug}/salsa python3 -I tools/harness/cluster listed "n$node" --state-dir "$state"; then
          echo "started again: node $node on $state (salsa serve pid $new on https://127.0.0.1:$port)"
          exit 0
        fi
        sleep 0.1
      done
      echo "dev-restart: node $node didn't start again within 120 s: just dev-cluster's output says why" >&2
      exit 1
    fi
    old=$(cat "$pidfile" 2>/dev/null || true)
    # The pid is salsa serve's on this state directory, not a pid reused since. A login node's has
    # --public-url between them, and no --dev.
    cmdline=$(tr '\0' ' ' <"/proc/$old/cmdline" 2>/dev/null || true)
    if [[ -z $old || $cmdline != *" serve "* || $cmdline != *" --listen 127.0.0.1:$port "* || $cmdline != *" --state-dir $state "* ]]; then
      echo "dev-restart: no salsa serve of just dev-ssh's, dev-embed's or dev-cluster's on $state (port $port): start one first" >&2
      exit 1
    fi
    dev=""
    if [[ $cmdline == *" serve --dev "* ]]; then dev=1; fi
    # The recipe merges SALSA_DEV_TOML's file again as the server starts: one that no longer reads
    # as TOML is refused here, with the server still running.
    if [[ -s $state/dev-toml ]]; then
      SALSA_DEV_SERVE_ARGS= SALSA_DEV_TOML=$(<"$state/dev-toml") python3 -I tools/harness/dev-config check dev-ssh ||
        { echo "dev-restart: nothing restarted: fix the file, then restart" >&2; exit 1; }
    fi
    next_bin
    echo "SIG$sig by just dev-restart" >"$state/dev-restart"
    : >"$state/dev-restart.since"
    kill "-$sig" "$old"
    for _ in $(seq 1500); do kill -0 "$old" 2>/dev/null || break; sleep 0.01; done
    if kill -0 "$old" 2>/dev/null; then
      echo "dev-restart: salsa serve (pid $old) didn't stop within 15 s of SIG$sig (dev-restart --kill sends SIGKILL)" >&2
      exit 1
    fi
    for _ in $(seq 1200); do
      new=$(cat "$pidfile" 2>/dev/null || true)
      if [[ -z $new ]]; then
        echo "dev-restart: just dev-ssh ended instead of starting salsa serve again: its output says why" >&2
        exit 1
      fi
      if [[ $new != "$old" ]] && { [[ -z $dev ]] || [[ "$state/dev-agent.json" -nt "$state/dev-restart.since" ]]; } &&
        kill -0 "$new" 2>/dev/null && (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
        # dev-embed's hosts, started again on the new server's key: the old ones stopped before it started.
        hosts=""
        if [[ -e $state/dev-embed-hosts ]]; then
          hosts=" and the embed hosts on :{{ port_embed_plain }} :{{ port_embed_react }} :{{ port_embed_iframe }}"
          for port in {{ port_embed_plain }} {{ port_embed_react }} {{ port_embed_iframe }}; do
            (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null || { sleep 0.1; continue 2; }
          done
        fi
        rm -f "$state/dev-restart.since"
        echo "restarted: salsa serve pid $new ($(readlink "/proc/$new/exe" || echo '?')) on https://127.0.0.1:$port$hosts (was pid $old, stopped by SIG$sig; state $state)"
        exit 0
      fi
      sleep 0.1
    done
    echo "dev-restart: salsa serve didn't start again within 120 s of SIG$sig: just dev-ssh's output says why" >&2
    exit 1

# A throwaway sshd, a test IdP (Dex, on 127.0.0.1:5556) and `salsa serve` without --dev. The
# inventory has dev-ssh (role ops), lab-ssh (role lab) and prod-ssh (role ops, tagged prod, so the
# built-in agent policy holds commands there for the user's confirmation) on the sshd;
# alice@example.test has ops
# and bob@example.test lab, and carol@example.test has audit, `[recording] auditor_role`, and no
# target: carol may list and play every recording. frank@example.test has admin, `[admin]
# roles`, as on the e2e suite's login server: the admin's pages, and the LLM provider
# `tools/harness/agent-run --as USER` sets up for a run as a person. Every
# password is `password`. The state directory is ${XDG_STATE_HOME:-$HOME/.local/state}/salsa-login
# (salsa-login-slotN with SALSA_SLOT):
# each run starts from a fresh salsa.db, and keeps tls/ (and with it the browser's certificate
# exception). A fresh audit log needs fresh anchors, so each run also deletes anchors/ and the
# file witness local-file, ${XDG_STATE_HOME:-$HOME/.local/state}/salsa-login-witness/anchors.jsonl
# (salsa-login-witness-slotN with SALSA_SLOT), which would otherwise read as a fork. Ctrl-C stops everything, as in `dev-ssh`.
# `SALSA_DEV_KEEP_DB=1 just dev-login` keeps salsa.db, anchors/ and the witness from the last run
# instead: its users, grants, runs and sessions (a browser stays signed in), the targets updated
# to this run's sshd. It takes SALSA_DEV_SERVE_ARGS and SALSA_DEV_TOML, as `dev-ssh` does (the
# header), and has no dev-restart: stop it and start it again with SALSA_DEV_KEEP_DB=1.
# `SALSA_DEV_PUSH_SERVICE=URL just dev-login` lists a Web Push service, as for `dev-ssh`.
# `SALSA_DEV_TEAMS=URL SALSA_DEV_TEAMS_SECRET=FILE just dev-login` sets up a Teams bot on the
# stand-in, as for `dev-ssh`, and `SALSA_DEV_TEAMS_OTHERS` its other recipients.
# `SALSA_DEV_SMTP=HOST:PORT just dev-login` names a plain SMTP server (tools/harness/smtp-service) in
# `[smtp]`: a person with no browser subscribed is e-mailed their runs' news.
# Login mode (sign-in through OIDC, roles) at https://localhost:8444.
dev-login: (_dev-settings "dev-login") web-build client-windows
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build -p salsa -p salsa-dev -p salsa-client --locked
    state=${XDG_STATE_HOME:-$HOME/.local/state}/salsa-login${SALSA_SLOT:+-slot$SALSA_SLOT}
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/salsa-dev-login.XXXXXX")
    if [[ -t 0 ]]; then set -m; fi
    pids=()
    trap 'for p in "${pids[@]}"; do kill -TERM "$p" 2>/dev/null || true; done; for p in "${pids[@]}"; do wait "$p" 2>/dev/null || true; done; tools/harness/dev-store stop "$state" || true; rm -rf "$tmp"' EXIT
    # wait_json NAME FILE PID: waits until FILE holds JSON, or fails if PID exits.
    wait_json() {
      for _ in $(seq 1500); do
        if jq -e . "$2" >/dev/null 2>&1; then return 0; fi
        kill -0 "$3" 2>/dev/null || { echo "salsa-dev testenv $1 failed" >&2; exit 1; }
        sleep 0.01
      done
      echo "salsa-dev testenv $1 printed nothing" >&2
      exit 1
    }
    mkdir -p "$state"
    witness=${XDG_STATE_HOME:-$HOME/.local/state}/salsa-login-witness${SALSA_SLOT:+-slot$SALSA_SLOT}/anchors.jsonl
    case ${SALSA_DEV_KEEP_DB:-0} in
      0)
        rm -f "$state"/salsa.db "$state"/salsa.db-wal "$state"/salsa.db-shm "$witness"
        rm -rf "$state"/anchors ;;
      1) echo "salsa.db, anchors/ and the witness kept from the last run (SALSA_DEV_KEEP_DB=1)" ;;
      *) echo "SALSA_DEV_KEEP_DB: $SALSA_DEV_KEEP_DB isn't 0 or 1" >&2; exit 1 ;;
    esac
    mkdir -p -m 0700 "$(dirname "$witness")"
    # The store, before any CLI reads the state directory: salsa.db, or with
    # SALSA_DEV_STORE=postgres a throwaway Postgres of the state directory's own, emptied as
    # salsa.db is unless SALSA_DEV_KEEP_DB=1 (tools/harness/dev-store).
    store_toml=$(tools/harness/dev-store start "$state" --owner $$ $([[ ${SALSA_DEV_KEEP_DB:-0} == 1 ]] || echo --fresh))
    # The server's user CA, made when it's missing: the sshd trusts it, for its three targets.
    target/debug/salsa ca show --state-dir "$state" >"$tmp/user-ca.pub"
    target/debug/salsa-dev testenv sshd --json --user-ca "$tmp/user-ca.pub" --target dev-ssh --target lab-ssh --target prod-ssh >"$tmp/sshd.json" &
    pids+=($!)
    wait_json sshd "$tmp/sshd.json" "${pids[-1]}"
    jq -r '"sshd on 127.0.0.1:\(.port) (pid \(.pid), directory \(.dir)); log \(.log_file); certificates \(.auth_log)"' "$tmp/sshd.json"
    jq -r '"targets of your own: an ssh one on this sshd (port \(.port), user \(.user), pin \(.host_key_sha256)) needs NAME/\(.user) in \(.principals), an rdp one a testenv and a secret of its own: tools/harness/README.md, \"The test hosts\""' "$tmp/sshd.json"
    # The public URL: the server's, or `just dev-cluster --login`'s front's.
    public=https://localhost:{{ port_login }}
    if [[ -n ${SALSA_DEV_NODES:-} ]]; then public=https://localhost:$SALSA_DEV_FRONT; fi
    target/debug/salsa-dev testenv idp --json --port {{ port_idp }} \
      --redirect-uri "$public/auth/oidc/callback" >"$tmp/idp.json" &
    pids+=($!)
    wait_json idp "$tmp/idp.json" "${pids[-1]}"
    for t in "dev-ssh ops" "lab-ssh lab" "prod-ssh ops prod"; do
      read -r name role tag <<<"$t"
      target/debug/salsa target add "$name" --replace --state-dir "$state" --role "$role" ${tag:+--tag "$tag"} \
        --host 127.0.0.1 --port "$(jq -r .port "$tmp/sshd.json")" --user "$(jq -r .user "$tmp/sshd.json")" \
        --host-key "$(jq -r .host_key_sha256 "$tmp/sshd.json")" >/dev/null
    done
    target/debug/salsa user grant alice@example.test ops --state-dir "$state" >/dev/null
    target/debug/salsa user grant bob@example.test lab --state-dir "$state" >/dev/null
    target/debug/salsa user grant carol@example.test audit --state-dir "$state" >/dev/null
    target/debug/salsa user grant frank@example.test admin --state-dir "$state" >/dev/null
    jq -r '"[recording]\nauditor_role = \"audit\"\n\n[admin]\nroles = [\"admin\"]\nstep_up = false\n\n[oidc]\nissuer = \(.issuer | tojson)\nclient_id = \(.client_id | tojson)\nclient_secret_file = \(.client_secret_file | tojson)\nca_file = \(.ca_file | tojson)\n\n[dialer]\nallow_loopback = true"' \
      "$tmp/idp.json" >"$tmp/salsa.toml"
    jq -rn --arg p "$witness" '"\n[[witness]]\nname = \"local-file\"\nkind = \"file\"\npath = \($p | tojson)"' >>"$tmp/salsa.toml"
    if [[ -n $store_toml ]]; then printf '\n%s\n' "$store_toml" >>"$tmp/salsa.toml"; fi
    echo "witness: $witness (target/debug/salsa anchor verify --state-dir $state --witness $witness)"
    # The Salsa client's downloads, as `dev-ssh`'s.
    tools/client/bundle.sh --bin target/debug/salsa-client --out "$tmp/downloads" >/dev/null
    tools/client/bundle.sh --bin {{ client_windows }} --out "$tmp/downloads" >/dev/null
    jq -rn --arg d "$tmp/downloads" '"\n[client]\ndownloads = \($d | tojson)"' >>"$tmp/salsa.toml"
    echo "client downloads: $(cd "$tmp/downloads" && echo salsa-client-*) at /download/"
    # A push service the config lists, as `dev-ssh`'s SALSA_DEV_PUSH_SERVICE.
    if [[ -n ${SALSA_DEV_PUSH_SERVICE:-} ]]; then
      [[ $SALSA_DEV_PUSH_SERVICE =~ ^https?://[^/]+$ ]] || { echo "SALSA_DEV_PUSH_SERVICE: $SALSA_DEV_PUSH_SERVICE isn't http(s)://HOST[:PORT]" >&2; exit 1; }
      printf '\n[notify]\npush_services = ["%s"]\n' "$SALSA_DEV_PUSH_SERVICE" >>"$tmp/salsa.toml"
      echo "push service: $SALSA_DEV_PUSH_SERVICE"
    fi
    # A plain SMTP server, the harness's smtp-service.
    if [[ -n ${SALSA_DEV_SMTP:-} ]]; then
      [[ $SALSA_DEV_SMTP =~ ^([A-Za-z0-9.-]+):([0-9]+)$ ]] || { echo "SALSA_DEV_SMTP: $SALSA_DEV_SMTP isn't HOST:PORT" >&2; exit 1; }
      printf '\n[smtp]\nhost = "%s"\nport = %s\nsecurity = "none"\nfrom = "salsa@localhost"\n' "${BASH_REMATCH[1]}" "${BASH_REMATCH[2]}" >>"$tmp/salsa.toml"
      echo "mail server: $SALSA_DEV_SMTP (plain SMTP)"
    fi
    # A Teams bot on the stand-in, as `dev-ssh`'s SALSA_DEV_TEAMS.
    if [[ -n ${SALSA_DEV_TEAMS:-} ]]; then
      [[ $SALSA_DEV_TEAMS =~ ^https?://[^/]+$ ]] || { echo "SALSA_DEV_TEAMS: $SALSA_DEV_TEAMS isn't http(s)://HOST[:PORT]" >&2; exit 1; }
      [[ -n ${SALSA_DEV_TEAMS_SECRET:-} ]] || { echo "SALSA_DEV_TEAMS needs SALSA_DEV_TEAMS_SECRET, the stand-in's --app-password-file" >&2; exit 1; }
      printf '\n[teams]\napp_id = "salsa-stand-in-bot"\napp_password_file = "%s"\nbot_framework = "%s"\n' "$SALSA_DEV_TEAMS_SECRET" "$SALSA_DEV_TEAMS" >>"$tmp/salsa.toml"
      if [[ -n ${SALSA_DEV_TEAMS_OTHERS:-} ]]; then
        printf 'tenant = "stand-in-tenant"\nother_recipients = %s\n' "$(jq -cn --arg o "$SALSA_DEV_TEAMS_OTHERS" '$o | split(",")')" >>"$tmp/salsa.toml"
        echo "teams other recipients: $SALSA_DEV_TEAMS_OTHERS"
      fi
      echo "teams bot: $SALSA_DEV_TEAMS"
    fi
    echo "Users: $(jq -r '[.users[].email] | join(", ")' "$tmp/idp.json"), each with the password $(jq -r '.users[0].password' "$tmp/idp.json")"
    echo "Roles: alice ops (dev-ssh, prod-ssh), bob lab (lab-ssh), carol audit (every recording), frank admin (the admin's pages); the rest none"
    echo "State directory: $state"
    # SALSA_DEV_SERVE_ARGS and SALSA_DEV_TOML, as dev-ssh's (_dev-settings has refused what they can't be).
    mapfile -d '' serve_args < <(python3 -I tools/harness/dev-config args dev-login)
    if (( ${#serve_args[@]} )); then echo "serve args: ${serve_args[*]} (SALSA_DEV_SERVE_ARGS)"; fi
    if [[ -n ${SALSA_DEV_TOML:-} ]]; then
      dev_toml=$SALSA_DEV_TOML
      [[ $dev_toml == /* ]] || dev_toml={{ quote(invocation_directory()) }}/$dev_toml
      mv "$tmp/salsa.toml" "$tmp/salsa.recipe.toml"
      python3 -I tools/harness/dev-config merge "$tmp/salsa.recipe.toml" "$dev_toml" >"$tmp/salsa.toml"
      echo "config file: $dev_toml, merged into the recipe's (SALSA_DEV_TOML)"
    fi
    # `just dev-cluster --login`: N nodes behind a front, whose URL is the public one.
    if [[ -n ${SALSA_DEV_NODES:-} ]]; then
      echo "Open $public (the front; SWP at wss://localhost:$SALSA_DEV_FRONT/swp)"
      python3 -I tools/harness/cluster serve --nodes "$SALSA_DEV_NODES" --state "$state" \
        --ports "$SALSA_DEV_NODE_PORTS" --front "$SALSA_DEV_FRONT" --config "$tmp/salsa.toml" \
        --public-url "$public" --web-root web/dist ${SALSA_DEV_NODE_URLS:+--urls} -- \
        ${SALSA_DEV_WEBTRANSPORT:+--webtransport "$SALSA_DEV_WEBTRANSPORT"} "${serve_args[@]}"
      exit
    fi
    target/debug/salsa serve --listen 127.0.0.1:{{ port_login }} --public-url https://localhost:{{ port_login }} \
      --state-dir "$state" --web-root web/dist --config "$tmp/salsa.toml" "${serve_args[@]}" | \
      (trap '' INT; exec jq --unbuffered -r '"Open https://localhost:{{ port_login }} (SWP at wss://localhost:{{ port_login }}/swp)"')

# Login mode beyond loopback: `salsa serve` on 0.0.0.0:8445 as https://salsa.test:8445,
# with its own certificate for salsa.test from a test CA ([tls]), a throwaway sshd and a test IdP
# (Dex, on 127.0.0.1:5557, so no other machine can sign in through it). The inventory has dev-ssh
# (role ops, on the sshd) and salsa-self (role ops, at the box's LAN address and port 8445, which
# the dialer refuses); alice@example.test has ops, and every password is `password`. The LAN
# address is $SALSA_LAN_ADDR, else the default route's source address. Map salsa.test to it in the
# browser (harness: `browser start --resolve salsa.test=ADDR`) or in /etc/hosts, and trust the
# printed CA. The state directory is ${XDG_STATE_HOME:-$HOME/.local/state}/salsa-lan (salsa-lan-slotN
# with SALSA_SLOT): each run
# starts from a fresh salsa.db and anchors/, and keeps cert/ (the CA and the certificate). Ctrl-C stops
# everything, as in `dev-login`.
# Login mode on 0.0.0.0, with its own certificate and passkeys, at https://salsa.test:8445.
dev-lan: web-build
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build -p salsa -p salsa-dev --locked
    addr=${SALSA_LAN_ADDR:-}
    if [[ -z $addr ]]; then
      addr=$(ip -j route get 1.1.1.1 2>/dev/null | jq -r '.[0].prefsrc // empty' || true)
    fi
    if [[ -z $addr ]]; then
      echo "dev-lan: no default route to take the LAN address from; set SALSA_LAN_ADDR to the box's address" >&2
      exit 1
    fi
    state=${XDG_STATE_HOME:-$HOME/.local/state}/salsa-lan${SALSA_SLOT:+-slot$SALSA_SLOT}
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/salsa-dev-lan.XXXXXX")
    if [[ -t 0 ]]; then set -m; fi
    pids=()
    trap 'for p in "${pids[@]}"; do kill -TERM "$p" 2>/dev/null || true; done; for p in "${pids[@]}"; do wait "$p" 2>/dev/null || true; done; rm -rf "$tmp"' EXIT
    # wait_json NAME FILE PID: waits until FILE holds JSON, or fails if PID exits.
    wait_json() {
      for _ in $(seq 1500); do
        if jq -e . "$2" >/dev/null 2>&1; then return 0; fi
        kill -0 "$3" 2>/dev/null || { echo "salsa-dev testenv $1 failed" >&2; exit 1; }
        sleep 0.01
      done
      echo "salsa-dev testenv $1 printed nothing" >&2
      exit 1
    }
    mkdir -p "$state"
    # A fresh audit log needs fresh anchors: the old ones would hold entries it lacks.
    rm -f "$state"/salsa.db "$state"/salsa.db-wal "$state"/salsa.db-shm
    rm -rf "$state"/anchors
    if [[ ! -f $state/cert/ca.pem ]]; then
      rm -f "$state"/cert/cert.pem "$state"/cert/key.pem
      target/debug/salsa-dev testenv cert --dir "$state/cert" --name salsa.test >/dev/null
    fi
    # The server's user CA, made when it's missing: the sshd trusts it, for its two targets.
    target/debug/salsa ca show --state-dir "$state" >"$tmp/user-ca.pub"
    target/debug/salsa-dev testenv sshd --json --user-ca "$tmp/user-ca.pub" --target dev-ssh --target salsa-self >"$tmp/sshd.json" &
    pids+=($!)
    wait_json sshd "$tmp/sshd.json" "${pids[-1]}"
    jq -r '"sshd on 127.0.0.1:\(.port) (pid \(.pid), directory \(.dir)); log \(.log_file); certificates \(.auth_log)"' "$tmp/sshd.json"
    jq -r '"targets of your own: an ssh one on this sshd (port \(.port), user \(.user), pin \(.host_key_sha256)) needs NAME/\(.user) in \(.principals), an rdp one a testenv and a secret of its own: tools/harness/README.md, \"The test hosts\""' "$tmp/sshd.json"
    target/debug/salsa-dev testenv idp --json --port {{ port_idp_lan }} --redirect-uri https://salsa.test:{{ port_lan }}/auth/oidc/callback >"$tmp/idp.json" &
    pids+=($!)
    wait_json idp "$tmp/idp.json" "${pids[-1]}"
    for t in "dev-ssh 127.0.0.1 $(jq -r .port "$tmp/sshd.json")" "salsa-self $addr {{ port_lan }}"; do
      read -r name host port <<<"$t"
      target/debug/salsa target add "$name" --replace --state-dir "$state" --role ops \
        --host "$host" --port "$port" --user "$(jq -r .user "$tmp/sshd.json")" \
        --host-key "$(jq -r .host_key_sha256 "$tmp/sshd.json")" >/dev/null
    done
    target/debug/salsa user grant alice@example.test ops --state-dir "$state" >/dev/null
    # [dialer] allow_loopback: the test sshd is on 127.0.0.1.
    jq -r --arg cert "$state/cert/cert.pem" --arg key "$state/cert/key.pem" \
      '"[oidc]\nissuer = \(.issuer | tojson)\nclient_id = \(.client_id | tojson)\nclient_secret_file = \(.client_secret_file | tojson)\nca_file = \(.ca_file | tojson)\n\n[dialer]\nallow_loopback = true\n\n[tls]\ncert_file = \($cert | tojson)\nkey_file = \($key | tojson)"' \
      "$tmp/idp.json" >"$tmp/salsa.toml"
    echo "salsa.test is $addr: map it to $addr in the browser (harness: browser start --resolve salsa.test=$addr) or in /etc/hosts"
    echo "The certificate's CA: $state/cert/ca.pem"
    echo "Users: $(jq -r '[.users[].email] | join(", ")' "$tmp/idp.json"), each with the password $(jq -r '.users[0].password' "$tmp/idp.json"); alice@example.test has the role ops"
    echo "State directory: $state"
    target/debug/salsa serve --listen 0.0.0.0:{{ port_lan }} --public-url https://salsa.test:{{ port_lan }} \
      --state-dir "$state" --web-root web/dist --config "$tmp/salsa.toml" | \
      (trap '' INT; exec jq --unbuffered -r '"Open https://salsa.test:{{ port_lan }} (listening on " + .url + ")"')

# The release binary: the web client, then `salsa` built with it inside. One file,
# target/release/salsa, which runs with only --config and --state-dir (docs/guides/operator.md).
# It fails unless `salsa version` says the web client is built in.
# On x86_64 it is built for release_x86_cpu, so that salsa frame's Progressive
# decode (the inverse DWT, the colour conversion) can use AVX2. The server binary only: the Salsa
# client's builds (client-downloads) keep the x86-64 baseline, for any laptop.
# Build the web client, then the one-file release binary that carries it.
release: web-build
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ {{ arch() }} == x86_64 ]]; then
      export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="${CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS:-} -C target-cpu={{ release_x86_cpu }}"
    fi
    cargo build --release --locked -p salsa
    web=$(target/release/salsa version | sed -n 2p)
    if [[ $web != "web client: built in"* ]]; then
      echo "just release: target/release/salsa has no web client built in ($web)" >&2
      exit 1
    fi
    echo "target/release/salsa: $(du -h target/release/salsa | cut -f1); one file, run with --config and --state-dir (docs/guides/operator.md)"

# The salsa binary's link order (crates/salsa/link/idle-order.txt; tools/idle-order says when): the
# functions the idle server runs, read from an instrumented build of its own in target/idle-profile.
# Write the salsa binary's link order again (tools/idle-order).
[positional-arguments]
idle-order *args:
    tools/idle-order "$@"

# THIRD-PARTY-NOTICES, which every artifact carries: the copyright notices and licence texts of every
# work the server, the web client and salsa-client are built from, written from Cargo.lock,
# web/package-lock.json and the packages' own licence files (tools/notices/generate.py). Run it
# after a change to either lockfile, and commit the file: crates.notices fails while it is stale.
# Write THIRD-PARTY-NOTICES again from the lockfiles.
notices: web-install
    python3 -I tools/notices/generate.py

# The quick start's files (README.md, "Quick start"; tools/quick-start/bundle.sh): the release binary
# made to run beyond the Nix store, as target/quick-start/salsa-linux-ARCH.tar.gz, with SHA256SUMS and
# quick-start.sh, which downloads from URL (default: the repository's newest GitHub release).
# The quick start's files, from the release binary, in target/quick-start/.
bundle url="https://github.com/merameclabs/salsa/releases/latest/download": release (client-downloads "target/clients")
    tools/quick-start/bundle.sh --bin target/release/salsa --clients target/clients --out target/quick-start --url "{{ url }}"

# The container image (docs/guides/operator.md, "Build from source"; tools/container/image.py): the
# release binary and the Nix store paths it links, as target/image/salsa-VERSION-linux-ARCH.tar.gz,
# which `docker load` takes as merameclabs/salsa:VERSION and :latest, for this machine's architecture.
# The container image, from the release binary, in target/image/.
image: release (client-downloads "target/clients")
    tools/container/image --bin target/release/salsa --clients target/clients --out target/image

# The vision demo on the release binary, in login mode, from a fresh state directory:
# tools/demo-env.sh starts an sshd (dev-ssh, prod-ssh tagged prod), a VNC and an RDP desktop
# (dev-vnc, dev-rdp), Dex (alice@example.test, password `password`) and `salsa serve` on
# https://localhost:8446, with no --web-root. Its directory is
# ${XDG_STATE_HOME:-$HOME/.local/state}/salsa-demo (salsa-demo-slotN with SALSA_SLOT); each run empties it first. Ctrl-C stops
# everything. checks/32-vision-milestone-one-binary-end/agent.py is a scripted agent
# for it, and docs/guides/agents.md connects Claude Code.
# The vision demo on the release binary: https://localhost:8446, login mode, alice@example.test.
demo: release
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release --locked -p salsa-dev
    # On a terminal the script runs as its own foreground job, so Ctrl-C reaches it (and stops
    # everything it started) rather than just.
    if [[ -t 0 ]]; then set -m; fi
    tools/demo-env.sh --bin target/release/salsa --dev-bin target/release/salsa-dev \
      --dir "${XDG_STATE_HOME:-$HOME/.local/state}/salsa-demo${SALSA_SLOT:+-slot$SALSA_SLOT}" --port {{ port_demo }} --fresh

# The local demo of computer use (README.md, "Development"; tools/demo-local/demo-local.sh): Salsa
# on the release binary with three targets that are this machine, self-ssh (a shell as you, through
# a throwaway sshd), self-vnc and self-rdp (one desktop of the demo's own, with a window manager, a
# terminal and a browser), on https://127.0.0.1:8447 in --dev mode: no sign-in, you are an admin.
# `--confirm` tags the three prod, so that an agent's actions wait for your Confirm. Its directory
# is ${XDG_STATE_HOME:-$HOME/.local/state}/salsa-demo-local (salsa-demo-local-slotN with
# SALSA_SLOT), emptied at each start. Ctrl-C stops everything; a run while one is going says so (exit 3)
# before it builds, and leaves the first alone.
# The local demo of computer use: self-ssh, self-vnc and self-rdp on https://127.0.0.1:8447, no sign-in.
demo-local *flags: (_demo-local-free flags) release
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release --locked -p salsa-dev
    # On a terminal the script runs as its own foreground job, so Ctrl-C reaches it (and stops
    # everything it started) rather than just.
    if [[ -t 0 ]]; then set -m; fi
    tools/demo-local/demo-local.sh --bin target/release/salsa --dev-bin target/release/salsa-dev \
      --dir "${XDG_STATE_HOME:-$HOME/.local/state}/salsa-demo-local${SALSA_SLOT:+-slot$SALSA_SLOT}" \
      --port {{ port_demo_local }} {{ flags }}

# Before demo-local builds: its flags are known ones, and no run of it is going.
[private]
_demo-local-free flags:
    tools/demo-local/demo-local.sh --check --dir "${XDG_STATE_HOME:-$HOME/.local/state}/salsa-demo-local${SALSA_SLOT:+-slot$SALSA_SLOT}" {{ flags }}

# The vision demo with first run open: as `just demo`, but nobody is granted a role, so the
# first-run link salsa serve prints (shown before the last line) makes the first admin in the app.
# `demo` with nobody granted a role: the first-run link makes the first admin.
demo-first-run: release
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release --locked -p salsa-dev
    if [[ -t 0 ]]; then set -m; fi
    tools/demo-env.sh --bin target/release/salsa --dev-bin target/release/salsa-dev \
      --dir "${XDG_STATE_HOME:-$HOME/.local/state}/salsa-demo${SALSA_SLOT:+-slot$SALSA_SLOT}" --port {{ port_demo }} --fresh --first-run

# Formatting, clippy and the web typecheck, with what the typecheck reads made first where it is
# missing or old (a fresh checkout has none of it).
# cargo fmt --check, clippy with -D warnings, and the TypeScript typecheck.
check: web-install
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    node web/scripts/needs.mjs types
    npm --prefix web run typecheck

# `just gate` runs the checks that the change's paths affect (the working tree against main);
# `--all` every check, `--only NAME…` the named ones, `--list` names them, and `--plan` says what
# a run would run. checks/README.md says what the checks are and where a run's files go.
# Salsa's checks (tools/checks/run).
[positional-arguments]
gate *args:
    @tools/checks/run "$@"

# The Rust tests (nextest, no retries) and the web unit tests, with what these read made first, as
# for `check`. The Rust tests' temporary files go where the gate's do, in RAM when 2000 MB of it are
# free (tools/checks/scratch.py): all the Rust tests at once were seen to hold 951 MB.
# The Rust tests (cargo-nextest, no retries) and the web unit tests.
test: web-install
    tools/checks/scratch.py 2000 cargo nextest run --workspace --locked --retries 0
    node web/scripts/needs.mjs tests
    npm --prefix web test

# All of it runs under the machine's lock, when the machine has one (GATE_TURN: tools/checks/turn):
# while a `just gate` or another browser run on this machine has it, this waits. The arguments reach Playwright as they were
# given, each one word (`-g 'a name with spaces'`, `-g 'a|b'`): the recipes that take `*args` take
# them as positional arguments ("$@"), never spliced into the line.
# Its servers serve a copy of web/dist that global-setup.ts takes as the run starts, so a `just
# web-build` or a dev recipe's build meanwhile (which changes and removes web/dist's files) can't 404 its pages.
# Each run is kept in a directory of its own, web/e2e-runs/STAMP/, that the next run doesn't touch
# (tools/e2e-run): its output with the servers' logs, Playwright's test-results/ and the host's
# pauses while it ran. A failure's lines name each failed try's trace beside the pauses that
# overlapped it, and the last line names the directory. The newest 5 runs are kept.
# Build the server and the web client, then run Playwright (extra arguments go to it), in turn.
[positional-arguments]
e2e *args:
    tools/checks/turn --why "just e2e in {{ justfile_directory() }}" -- {{ just_executable() }} _e2e "$@"

[private]
[positional-arguments]
_e2e *args: web-build
    cargo build -p salsa -p salsa-dev -p salsa-client --locked
    tools/e2e-run/e2e-run "$@"

# `just e2e`, with the tests' `video` server too: a salsa built with its own H.264 (the cargo
# feature `h264`, OpenH264 from source, which the build that ships doesn't have), into target/h264.
# The tests of an RDP host's AVC decoded by salsa frame run on it (desktop-h264.spec.ts), and
# with its salsa-dev (desktop-interop.spec.ts's H.264 fixtures).
# `e2e` with a second server built with Salsa's own H.264 (the cargo feature `h264`).
[positional-arguments]
e2e-h264 *args:
    tools/checks/turn --why "just e2e-h264 in {{ justfile_directory() }}" -- {{ just_executable() }} _e2e-h264 "$@"

[private]
[positional-arguments]
_e2e-h264 *args: web-build
    cargo build -p salsa -p salsa-dev -p salsa-client --locked
    cargo build -p salsa -p salsa-dev --features salsa/h264,salsa-dev/h264 --locked --target-dir target/h264
    SALSA_H264_BIN={{ justfile_directory() }}/target/h264/debug/salsa \
      SALSA_H264_DEV_BIN={{ justfile_directory() }}/target/h264/debug/salsa-dev tools/e2e-run/e2e-run "$@"

# `--browser chromium`, `--steps sign_in,ssh,agent` (the check browsers.walk's) and `--out DIR` narrow
# it; a step that fails leaves a screenshot beside its record, and exits 1. It starts a signed-in
# Salsa of its own on free ports, with its own hosts, so it runs beside `just dev-login`. Its two
# browsers, server and hosts are a browser run's load: it runs in the machine's lock, as `just e2e`
# does, waiting while a `just gate` or another browser run has it.
# The browser walk on this machine, in the harness's Chromium and Firefox (tools/walk/README.md).
[positional-arguments]
walk *args:
    tools/checks/turn --why "just walk in {{ justfile_directory() }}" -- {{ just_executable() }} _walk "$@"

[private]
[positional-arguments]
_walk *args: web-build
    cargo build -p salsa -p salsa-dev --locked
    tools/walk/local "$@"

# The scale report (tools/harness/README.md, "The scale report: just scale"): three
# release nodes on a throwaway Postgres behind a front, the bar's instance seeded (`salsa-dev seed`:
# 5,000 targets in 200 folders, 500 people, 50,000 recordings, 2,000,000 audit entries, 2,000 live
# sessions, 1,000 runs going), 4,000 simulated computers linked (`salsa-dev fleet`), each list's
# first page, people's and agents' terminals, desktops and fake-provider runs open, a waiting run,
# the relay, and the capacity of one, two and three nodes (checks/scale/bar.py). It writes
# docs/reports/scale.json and the measured part of docs/reports/scale.md. About 20 minutes, with the
# machine to itself (`tools/checks/turn --alone`: with GATE_TURN, every other run waits). Its scratch is target/scale/.
# Arguments go to bar.py (`--clients N`, `--terminals N`, `--window S`…; `--keep DIR` for the logs).
# `just scale waiting` measures the waiting runs' part alone (about 6 minutes: a waiting run's
# check, and a crowd of them against the instance's checks a second) and writes that part; `just
# scale turns` a running run's turn (about 10 minutes: its statements, by Postgres's count).
# Measure the scale report (docs/reports/scale.md) on three release nodes: about 20 minutes.
[positional-arguments]
scale *args:
    tools/checks/turn --alone --why "just scale in {{ justfile_directory() }}" -- {{ just_executable() }} _scale "$@"

[private]
[positional-arguments]
_scale *args:
    env CARGO_PROFILE_RELEASE_INCREMENTAL=true CARGO_PROFILE_RELEASE_LTO=off cargo build --release --locked --config 'profile.release.package.salsa-config.codegen-units=256' --config 'profile.release.package.salsa-dialer.codegen-units=256' --config 'profile.release.package.salsa-ledger.codegen-units=256' --config 'profile.release.package.salsa-session.codegen-units=256' --config 'profile.release.package.salsa-edge.codegen-units=256' -p salsa -p salsa-dev
    mkdir -p target/scale
    part=bar; if [[ ${1:-} == waiting || ${1:-} == turns ]]; then part=$1; shift; fi; GATE_TMP="$PWD/target/scale" python3 -I checks/scale/bar.py "$part" --write "$@"

# Take the guides' pictures again (web/tests/e2e/embed-shots.ts): the tests that take them, once each,
# writing into docs/guides/images/ each picture that is missing or stale there, to be committed, and
# leaving the others byte for byte (checks/embed/shots.py holds the guides to them). It ends with the
# list of what it wrote.
# Take the guides' pictures that are missing or stale again, into docs/guides/images/.
guide-shots:
    #!/usr/bin/env bash
    set -uo pipefail
    log=$(mktemp)
    trap 'rm -f "$log"' EXIT
    SALSA_GUIDE_SHOTS="{{ justfile_directory() }}/docs/guides/images" SALSA_GUIDE_SHOTS_LOG="$log" \
      {{ just_executable() }} e2e $(grep -l guideShot web/tests/e2e/*.spec.ts | xargs -n1 basename) \
      --repeat-each=1 --workers=1
    status=$?
    echo
    if [ -s "$log" ]; then
      echo "guide-shots: wrote $(wc -l <"$log") picture(s) into docs/guides/images/:"
      sed 's/^/  /' "$log"
    elif [ "$status" = 0 ]; then
      echo "guide-shots: wrote no picture: each one in docs/guides/images/ is what the app shows"
    else
      echo "guide-shots: wrote no picture"
    fi
    [ "$status" = 0 ] || echo "guide-shots: the run failed (exit $status): a picture after the failure was not taken"
    exit "$status"

# Each scene of tools/clips/scenes (NAME.mjs), or the ones named, is recorded on a Salsa of its own
# (tools/clips/stage, on the release binary): target/clips/NAME.webm, the full clip, NAME.webp, the
# animation a README shows, and review/NAME-sheet.png. SALSA_SLOT moves its port and its
# directories, as it does the dev recipes'.
# Record product clips of the real app (tools/clips/README.md): every scene, or the ones named.
clips *names: release
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release --locked -p salsa-dev
    names=({{ names }})
    if ((${#names[@]} == 0)); then
      for f in tools/clips/scenes/*.mjs; do names+=("$(basename "$f" .mjs)"); done
    fi
    for name in "${names[@]}"; do node tools/clips/record.mjs "$name"; done

# A release build of the Salsa client, stripped and made to run on any glibc
# distribution by tools/client/bundle.sh, into DIR, which a server's `[client] downloads` names,
# and the Windows build beside it.
# The Salsa client's downloads into DIR: this machine's architecture's, and Windows'.
client-downloads dir: client-windows
    cargo build --release -p salsa-client --locked
    tools/client/bundle.sh --bin target/release/salsa-client --out {{ dir }}
    tools/client/bundle.sh --bin {{ client_windows }} --out {{ dir }}

# x86_64-pc-windows-gnu with Zig as its linker (cargo-zigbuild), against the
# UCRT, with no debug info or symbols, into target/x86_64-pc-windows-gnu/release/salsa-client.exe.
# Cross-build the Windows client.
client-windows:
    CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=symbols \
      cargo zigbuild --release --target x86_64-pc-windows-gnu -p salsa-client --locked

# The Python SDK's client (sdk/python/src/salsa_sdk/api.py) and @salsa/api's
# (web/packages/api/src/api.ts), and @salsa/api's version, which is the API's
# (checks/embed/stability.py holds it there).
# Regenerate the REST clients from api/openapi.json.
sdk-gen:
    python3 -I sdk/python/gen.py api/openapi.json sdk/python/src/salsa_sdk/api.py
    python3 -I sdk/python/gen.py --lang typescript api/openapi.json web/packages/api/src/api.ts
    python3 -I checks/embed/stability.py api-version

# The Python SDK's checks: the generated client is current, ruff, mypy (strict) and pytest.
sdk-test:
    python3 -I sdk/python/gen.py --check api/openapi.json sdk/python/src/salsa_sdk/api.py
    cd sdk/python && ruff check . && ruff format --check . && mypy
    cd sdk/python && PYTEST_DISABLE_PLUGIN_AUTOLOAD=1 python3 -m pytest -q -p no:cacheprovider

# Fuzz one target (swp, vt, rfb or gfx) with libFuzzer for SECONDS (default an hour), after the
# cargo fuzz build: it reads crates/salsa-fuzz/corpus/TARGET and regressions/TARGET, writes
# new inputs to target/fuzz/corpus/TARGET, and a finding to crates/salsa-fuzz/artifacts/TARGET/.
# crates/salsa-fuzz/README.md has the rest.
# Fuzz one parser (swp, vt, rfb or gfx) for SECONDS.
fuzz target seconds="3600":
    crates/salsa-fuzz/fuzz.sh run {{ target }} {{ seconds }}

# Merge target/fuzz/corpus/TARGET and the committed corpus into a minimized
# crates/salsa-fuzz/corpus/TARGET (libFuzzer's -merge=1 into a fresh directory).
# Minimize a fuzz target's corpus into crates/salsa-fuzz/corpus/TARGET.
fuzz-cmin target:
    crates/salsa-fuzz/fuzz.sh cmin {{ target }}

# Format the Rust code.
fmt:
    cargo fmt --all

# Install the web dependencies from the lockfile (when it changed), never running install scripts.
web-install:
    if [[ ! web/node_modules/.package-lock.json -nt web/package-lock.json ]]; then \
      npm --prefix web ci --ignore-scripts --no-audit --no-fund; fi

# Build the web client into web/dist.
web-build: web-install
    npm --prefix web run build

# The embed packages as tarballs (web/scripts/pack-packages.mjs; docs/guides/embedding.md,
# "Installing the packages"): target/packages/salsa-client-VERSION.tgz and
# salsa-elements-VERSION.tgz for a host's page, and salsa-api-VERSION.tgz (the API's version) for its
# backend, made offline from the web build, each with its types, its licence and the licences of
# what it bundles; and salsa-sdk-VERSION.tgz, the TypeScript SDK for an agent's own code on Node
# (web/packages/sdk/README.md), which installs beside salsa-api. A maintainer publishes
# them (api/released/README.md). And salsa_sdk-VERSION-py3-none-any.whl, the Python SDK, built
# offline too. A release has all five (tools/container/publish).
# The page's packages and both SDKs, as npm tarballs and a Python wheel, in target/packages/.
packages: web-build
    rm -rf target/packages
    node web/scripts/pack-packages.mjs target/packages
    python3 -I sdk/python/wheel.py target/packages

# Every bundle budget a merge is held to (53.bundle's, the app's; 52.bundle's, the packages' and the
# WebAssembly), in seconds and before a check run: each one's room (NEAR under 2% of its limit:
# 53.bundle.room tells the change that takes one of the app's there), the files it counts and
# their largest modules, and each module that is in two chunks (web/scripts/bundle-size.mjs; --all
# lists every module, --json all of it). `--against REV` (`--against origin/main`) says where a
# change's bytes went instead: per budget, the files and modules that grew or shrank since the
# merge base with REV, which it builds in its own directory too. Exits 1 when a size is over its
# limit. The build's output is shown only when it fails. It builds the app into a directory of
# its own, not web/dist, so it runs beside a `just e2e` or `just dev-ssh` serving that: the codecs
# and the packages (web/package.json's `build`, less its web/dist steps; each package's dist/ is
# swapped in whole, and measured where it is), then the app.
# Where each bundle budget stands; --against REV says where a change's bytes went.
[positional-arguments]
bundle-size *args: web-install
    #!/usr/bin/env bash
    set -euo pipefail
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/salsa-bundle-size.XXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    log=$tmp/build.log
    if ! { npm --prefix web run codecs && npm --prefix web -w @salsa/client run build && npm --prefix web -w @salsa/elements run build &&
      (cd web && node_modules/.bin/vite build --config vite.app.config.ts --outDir "$tmp/web/dist/app"); } >"$log" 2>&1; then
      cat "$log" >&2; echo "just bundle-size: the web build failed" >&2; exit 1
    fi
    mkdir -p "$tmp/web" && ln -s "$PWD/web/packages" "$tmp/web/packages"
    BUNDLE_SIZE_ROOT=$tmp node web/scripts/bundle-size.mjs "$@"

# The documentation site (site/: VitePress over docs/), as you edit, on http://localhost:5173/salsa/.
docs: docs-install
    npm --prefix site run dev

# Build the documentation site into site/.vitepress/dist; fails on a dead link or anchor.
docs-build: docs-install
    npm --prefix site run build

[private]
docs-install:
    if [[ ! site/node_modules/.package-lock.json -nt site/package-lock.json ]]; then \
      npm --prefix site ci --ignore-scripts --no-audit --no-fund; fi
