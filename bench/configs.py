"""The benchmark's pure half: where everything lives (ports, paths), and the text of every
configuration file and script `bench/run up` writes, for both of Guacamole's modes. Nothing here
touches a file or starts a process, so test_configs.py tests it as it is.

settings.toml holds every choice made for a like-for-like picture; `connections` turns it into
each product's connections.
"""
from __future__ import annotations

import json
import re
import shlex
import tomllib
from pathlib import Path
from xml.sax.saxutils import escape, quoteattr

HERE = Path(__file__).resolve().parent
SETTINGS = HERE / "settings.toml"

# The link's two ends: the products answer the browser on the first, and the browser has the
# second. A documentation-sized private subnet that nothing else here uses.
SERVER_ADDR = "10.77.0.1"
BROWSER_ADDR = "10.77.0.2"
PREFIX = 24
SERVER_DEV = "salsab0"
BROWSER_DEV = "salsab1"
SUDO_NETNS = "salsa-bench"

GUACAMOLE_VERSION = "1.6.0"
# Apache's own images of the release, each by its digest (the multi-architecture image's, as
# docs/reports/guacamole-measures.md recorded them): a tag can be moved, a digest can't.
DOCKER_IMAGES = {
    "guacd": f"guacamole/guacd:{GUACAMOLE_VERSION}@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f",
    "guacamole": f"guacamole/guacamole:{GUACAMOLE_VERSION}@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40",
}
# Apache's images listen where they listen: guacd on 4822, Tomcat on 8080.
DOCKER_GUACD_PORT = 4822
DOCKER_TOMCAT_PORT = 8080

TARGETS = {"ssh": "bench-ssh", "vnc": "bench-vnc", "rdp": "bench-rdp"}
ROLE = "bench"
SALSA_USER = "alice@example.test"
GUACAMOLE_USER = "bench"
# Dex's own example hash of `password` (its config.yaml.dist): the identity provider's one user.
DEX_PASSWORD = "password"
DEX_PASSWORD_HASH = "$2a$10$2b2cU8CPhOTaGrs1HRQuAueS7JTT5ZHsHSzYiFPm1leZck7Mc8T4W"
DEX_CLIENT_ID = "salsa"
RDP_USER = "bench"


def load_settings(path: Path = SETTINGS) -> dict:
    return tomllib.loads(path.read_text())


def layout(state: Path, slot: int = 0, guacamole: str = "nix") -> dict:
    """Every port and path of a bench in `state`. SALSA_SLOT moves the ports 100 × slot up, as it
    does the repository's other tools'."""
    if guacamole not in ("nix", "docker"):
        raise ValueError(f"guacamole mode {guacamole!r}: nix or docker")
    base = 18400 + 100 * slot
    state = Path(state)
    ports = {
        "sshd": base + 1,
        "vnc": base + 2,
        "rdp": base + 3,
        "rdp_vnc": base + 4,
        "probe": base + 5,
        "guacd": DOCKER_GUACD_PORT if guacamole == "docker" else base + 22,
        "salsa": base + 43,
        "guacamole": base + 44,
        "dex": base + 45,
        "tomcat": DOCKER_TOMCAT_PORT if guacamole == "docker" else base + 80,
    }
    return {
        "state": str(state),
        "slot": slot,
        "guacamole_mode": guacamole,
        "ports": ports,
        "displays": {"vnc": 71 + 10 * slot, "rdp": 72 + 10 * slot},
        "server_addr": SERVER_ADDR,
        "browser_addr": BROWSER_ADDR,
        "urls": {
            "salsa": f"https://localhost:{ports['salsa']}",
            "guacamole": f"https://localhost:{ports['guacamole']}/guacamole/",
            # By address: Salsa fetches it too, where no resolver may answer for a name.
            "dex": f"https://{SERVER_ADDR}:{ports['dex']}/dex",
        },
        "dirs": {name: str(state / name) for name in
                 ("logs", "net", "ssh", "vnc", "rdp", "dex", "salsa", "guacamole", "nginx", "shots")},
    }


# --- The targets ------------------------------------------------------------------------------------

def sshd_config(lay: dict, sshd_dir: str) -> str:
    """An unprivileged sshd on loopback for both products: Salsa's certificates (its user CA, for
    the principal bench-ssh/USER) and Guacamole's key. Every session is session.sh's shell."""
    d = sshd_dir
    return "\n".join([
        f"Port {lay['ports']['sshd']}",
        "ListenAddress 127.0.0.1",
        f"HostKey {d}/host_key",
        "PidFile none",
        f"AuthorizedKeysFile {d}/authorized_keys",
        f"TrustedUserCAKeys {d}/user_ca.pub",
        f"AuthorizedPrincipalsFile {d}/principals",
        "PasswordAuthentication no",
        "KbdInteractiveAuthentication no",
        "UsePAM no",
        "StrictModes no",
        "PrintMotd no",
        "PrintLastLog no",
        "AllowTcpForwarding no",
        "X11Forwarding no",
        f"ForceCommand {d}/session.sh",
        # Both products come from one address, as fast as the benchmark opens sessions.
        "PerSourcePenalties no",
        "MaxStartups 100",
        "LogLevel VERBOSE",
        "",
    ])


def session_sh(home: str, bash: str) -> str:
    """Every SSH session's shell: bash with no profile, one prompt and a home of its own, so that
    both products draw the same terminal whatever the machine's account has set up."""
    return f"""#!{bash}
# The benchmark's SSH sessions (bench/configs.py): a clean bash, the same for both products.
cd {shlex.quote(home)}
exec env -i HOME={shlex.quote(home)} PATH="$PATH" TERM="${{TERM:-xterm-256color}}" LANG=C.UTF-8 \\
  PS1='bench$ ' {shlex.quote(bash)} --noprofile --norc ${{SSH_ORIGINAL_COMMAND:+-c "$SSH_ORIGINAL_COMMAND"}}
"""


# Where the desktops' scenes are, on the 1280 × 800 screen: the terminal the work is done in, and
# the motion scene's window (motion.py's 480 × 360).
TERMINAL_GEOMETRY = "90x24+160+120"
MOTION = {"x": 400, "y": 220, "width": 480, "height": 360}
SCROLL_LINE = "line $i: the quick brown fox jumps over the lazy dog 0123456789"


def terminal_argv(mode: str, screen: dict, text_file: str = "") -> list[str]:
    """The desktops' terminal window: xfce4-terminal's arguments for a scene. `type` is a shell,
    where the keys and the drag are done; `scroll` prints a line every 20 ms; `text` is a larger
    window of small type showing `text_file`, for reading how sharp a picture is."""
    geometry, font = TERMINAL_GEOMETRY, "Monospace 12"
    if mode == "type":
        command = ["bash", "--norc", "--noprofile"]
    elif mode == "scroll":
        command = ["bash", "-c", f'for i in $(seq 1 100000); do echo "{SCROLL_LINE}"; sleep 0.02; done']
    elif mode == "text":
        geometry, font = "170x44+30+40", "Monospace 8"
        command = ["bash", "-c", 'cat "$0"; exec sleep infinity', text_file]
    else:
        raise ValueError(f"scene {mode!r}: type, scroll or text")
    return ["xfce4-terminal", "--disable-server", "--hide-menubar", "--hide-toolbar", "--hide-scrollbar",
            "--geometry", geometry, "--font", font, "--title", "bench", "-x", *command]


def scene_text(lines: int = 43, width: int = 168) -> str:
    """The `text` scene's text: dense lines of prose, numbers and code in the terminal's colours,
    the same every time."""
    words = ("the quick brown fox jumps over the lazy dog pack my box with five dozen liquor jugs "
             "0123456789 fn main() { let x = [1, 2, 3]; } #include <stdio.h> if (a != b && c <= d) return -1; "
             "SELECT name FROM targets WHERE kind = 'rdp'; https://example.test/path?q=1&r=2 ").split()
    out = []
    n = 0
    for i in range(lines):
        colour = (31, 32, 33, 34, 35, 36, 37, 0)[i % 8]
        line = f"{i + 1:3d} "
        while len(line) + len(words[n % len(words)]) + 1 <= width:
            line += words[n % len(words)] + " "
            n += 1
        out.append(f"\x1b[{colour}m{line.rstrip()}\x1b[0m")
    return "\n".join(out) + "\n"


def motion_sh(python: str, ffplay: str, script: str, zero_ms: float | None = None) -> str:
    """The motion scene: motion.py's frames into ffplay, shown as they come, in a window with no
    border at MOTION's place, above the others. Its stopwatch counts from `zero_ms` (a wall
    clock's time), or from its first frame."""
    q = shlex.quote
    m = MOTION
    zero = "" if zero_ms is None else f" --zero {zero_ms:.0f}"
    return (f"{q(python)} -I {q(script)}{zero} | SDL_VIDEODRIVER=x11 SDL_AUDIODRIVER=dummy {q(ffplay)} -loglevel error "
            f"-f rawvideo -pixel_format rgb24 -video_size {m['width']}x{m['height']} -framerate 30 "
            "-fflags nobuffer -flags low_delay -probesize 32 -analyzeduration 0 -sync ext -an "
            f"-noborder -alwaysontop -left {m['x']} -top {m['y']} -window_title bench-motion -i -")


def parse_xwd(data: bytes) -> tuple[int, int, bytes]:
    """An `xwd -root` dump of a 24-bit screen as (width, height, RGB bytes, rows top to bottom)."""
    import struct
    head = struct.unpack(">25I", data[:100])
    header_size, version, fmt, depth, width, height = head[:6]
    byte_order, bpp, bytes_per_line, ncolors = head[7], head[11], head[12], head[19]
    if version != 7 or fmt != 2 or bpp not in (24, 32):
        raise ValueError(f"an xwd dump of version {version}, format {fmt}, {bpp} bits a pixel: not a ZPixmap of 24 or 32")
    start = header_size + ncolors * 12
    step = bpp // 8
    # The masks are 0xff0000, 0xff00, 0xff: least significant byte first, that is B, G, R.
    order = (2, 1, 0) if byte_order == 0 else (step - 3, step - 2, step - 1)
    out = bytearray(width * height * 3)
    for y in range(height):
        row = data[start + y * bytes_per_line:start + y * bytes_per_line + width * step]
        for c in range(3):
            out[y * width * 3 + c:(y + 1) * width * 3:3] = row[order[c]::step]
    return width, height, bytes(out)


def desktop_sh(d: str, display: int, port: int, screen: dict, dbus_conf: str, resize: bool,
               xdg_config_dirs: str = "") -> str:
    """A desktop's script: TigerVNC's Xvnc at the screen's size on loopback, its password in
    `d`/passwd, and on it Xfce's window manager (compositing off), desktop and panel, with the
    `type` scene's terminal. It runs until its process group is stopped. Its settings and caches
    are in `d`. `resize` lets a client change the screen's size (xrdp does, for its own clients);
    `xdg_config_dirs` is where Xfce's menu is."""
    q = shlex.quote
    term = " ".join(q(a) for a in terminal_argv("type", screen))
    return f"""#!/usr/bin/env bash
# A desktop of the benchmark (bench/configs.py).
set -euo pipefail
D={q(d)}
if [[ ${{1:-}} == session ]]; then
  # Inside the session's D-Bus: Xfce, then the terminal.
  xfwm4 --compositor=off >"$D/xfwm4.log" 2>&1 &
  xfdesktop >"$D/xfdesktop.log" 2>&1 &
  xfce4-panel >"$D/xfce4-panel.log" 2>&1 &
  sleep 2
  setsid {term} >>"$D/terminal.log" 2>&1 </dev/null &
  echo $! >"$D/terminal.pid"
  echo "desktop ready"
  wait
  exit 0
fi
export HOME="$D/home" XDG_CONFIG_HOME="$D/xdg/config" XDG_CACHE_HOME="$D/xdg/cache" \\
  XDG_DATA_HOME="$D/xdg/data" XDG_RUNTIME_DIR="$D/xdg/runtime" DISPLAY=:{display}
# Xfce's own menu and settings, whatever desktop this machine's account runs.
export XDG_MENU_PREFIX=xfce- XDG_CURRENT_DESKTOP=XFCE XDG_CONFIG_DIRS={q(xdg_config_dirs)}
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS XAUTHORITY SESSION_MANAGER DESKTOP_SESSION XDG_SESSION_TYPE
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
cd "$HOME"
Xvnc :{display} -rfbport {port} -localhost -SecurityTypes VncAuth -PasswordFile "$D/passwd" \\
  -geometry {screen['width']}x{screen['height']} -depth {screen['depth']} -AlwaysShared \\
  -AcceptSetDesktopSize={1 if resize else 0} >"$D/xvnc.log" 2>&1 &
for _ in $(seq 100); do [[ -S /tmp/.X11-unix/X{display} ]] && break; sleep 0.1; done
[[ -S /tmp/.X11-unix/X{display} ]] || {{ echo "desktop: Xvnc :{display} didn't start ($D/xvnc.log)" >&2; exit 1; }}
exec dbus-run-session --config-file={q(dbus_conf)} -- bash "$0" session
"""


def xrdp_ini(lay: dict, d: str, vnc_password: str, xrdp: str) -> str:
    """xrdp in front of the RDP desktop's Xvnc, with no session manager: every connection goes
    straight to that one desktop (`autorun`), whatever account the client names. TLS, no NLA
    (xrdp has none). Everything else is xrdp's default, its graphics pipeline included."""
    return f"""; The benchmark's RDP host (bench/configs.py): xrdp {Path(xrdp).name} in front of Xvnc.
[Globals]
ini_version=1
fork=false
port=tcp://127.0.0.1:{lay['ports']['rdp']}
runtime_user=
runtime_group=
tcp_nodelay=true
tcp_keepalive=true
security_layer=tls
crypt_level=high
certificate={d}/cert.pem
key_file={d}/key.pem
ssl_protocols=TLSv1.2, TLSv1.3
autorun=bench
allow_channels=true
allow_multimon=false
bitmap_cache=true
bitmap_compression=true
bulk_compression=true
max_bpp=32
new_cursors=true
use_fastpath=both
enable_token_login=false

[Logging]
LogFile={d}/xrdp.log
LogLevel=INFO
EnableSyslog=false
EnableConsole=true
ConsoleLevel=INFO

[Channels]
rdpdr=false
rdpsnd=false
drdynvc=true
cliprdr=true
rail=false
xrdpvr=false

[bench]
name=bench
lib=libvnc.so
ip=127.0.0.1
port={lay['ports']['rdp_vnc']}
username=na
password={vnc_password}
"""


# --- Salsa ---------------------------------------------------------------------------------------------

def dex_config(lay: dict, web_dir: str, client_secret: str) -> str:
    """Dex, Salsa's identity provider here: one person, in memory. JSON is YAML."""
    d = lay["dirs"]["dex"]
    return json.dumps({
        "issuer": lay["urls"]["dex"],
        "storage": {"type": "memory"},
        "web": {"https": f"{lay['server_addr']}:{lay['ports']['dex']}", "tlsCert": f"{d}/tls.crt", "tlsKey": f"{d}/tls.key"},
        "frontend": {"dir": web_dir, "issuer": "Benchmark IdP"},
        "oauth2": {"skipApprovalScreen": True, "responseTypes": ["code"]},
        "enablePasswordDB": True,
        "staticPasswords": [{"email": SALSA_USER, "hash": DEX_PASSWORD_HASH, "username": "alice",
                             "userID": "08a8684b-db88-4b73-90a9-3cd1661f5466"}],
        "staticClients": [{"id": DEX_CLIENT_ID, "secret": client_secret, "name": "Salsa",
                           "redirectURIs": [lay["urls"]["salsa"] + "/auth/oidc/callback"]}],
        "logger": {"level": "info"},
    }, indent=1) + "\n"


def salsa_toml(lay: dict) -> str:
    """Salsa's config, as an operator's: its identity provider, and leave to reach targets on
    loopback (where the bench's are). Everything else is Salsa's default: its own certificate,
    WebTransport on, its codecs, every session recorded."""
    d = lay["dirs"]["dex"]
    return f"""# The benchmark's Salsa (bench/configs.py).
[oidc]
issuer = {json.dumps(lay['urls']['dex'])}
client_id = {json.dumps(DEX_CLIENT_ID)}
client_secret_file = {json.dumps(d + '/client-secret')}
ca_file = {json.dumps(d + '/ca.crt')}

[dialer]
allow_loopback = true
"""


def salsa_serve_argv(lay: dict, salsa: str) -> list[str]:
    d = lay["dirs"]["salsa"]
    return [salsa, "serve", "--listen", f"{lay['server_addr']}:{lay['ports']['salsa']}",
            "--public-url", lay["urls"]["salsa"], "--state-dir", f"{d}/state", "--config", f"{d}/salsa.toml"]


def salsa_targets(lay: dict, settings: dict, facts: dict) -> list[list[str]]:
    """`salsa target add`'s arguments for the three targets (after the state directory's).
    `facts` is what the targets said of themselves: the account, the SSH host key's pin and the
    RDP certificate's."""
    p = lay["ports"]

    def extra(kind: str) -> list[str]:
        out: list[str] = []
        for key, value in settings.get("salsa", {}).get(kind, {}).items():
            out += [f"--{key}", str(value)]
        return out

    return [
        [TARGETS["ssh"], "--host", "127.0.0.1", "--port", str(p["sshd"]), "--user", facts["ssh_user"],
         "--host-key", facts["ssh_host_key_sha256"], "--role", ROLE, *extra("ssh")],
        [TARGETS["vnc"], "--kind", "vnc", "--host", "127.0.0.1", "--port", str(p["vnc"]),
         "--password-ref", "bench-vnc-password", "--role", ROLE, *extra("vnc")],
        [TARGETS["rdp"], "--kind", "rdp", "--host", "127.0.0.1", "--port", str(p["rdp"]), "--user", RDP_USER,
         "--password-ref", "bench-rdp-password", "--cert-sha256", facts["rdp_cert_sha256"], "--role", ROLE,
         *extra("rdp")],
    ]


# --- Guacamole ---------------------------------------------------------------------------------------

def guacamole_connections(lay: dict, settings: dict, facts: dict, secrets: dict) -> dict[str, dict]:
    """Guacamole's three connections: {name: {"protocol", "params"}}. The address and the
    credentials, settings.toml's parameters, and a recording of each session."""
    p = lay["ports"]
    g = settings.get("guacamole", {})
    rec_dir = lay["dirs"]["guacamole"] + "/recordings"

    def recording(name: str) -> dict:
        return {"recording-path": rec_dir, "recording-name": "${GUAC_DATE}-${GUAC_TIME}-" + name,
                **g.get("recording", {})}

    return {
        TARGETS["ssh"]: {"protocol": "ssh", "params": {
            "hostname": "127.0.0.1", "port": str(p["sshd"]), "username": facts["ssh_user"],
            "private-key": secrets["guacamole_ssh_key"], "host-key": facts["ssh_known_hosts"],
            **g.get("ssh", {}), **recording(TARGETS["ssh"])}},
        TARGETS["vnc"]: {"protocol": "vnc", "params": {
            "hostname": "127.0.0.1", "port": str(p["vnc"]), "password": secrets["vnc_password"],
            **g.get("vnc", {}), **recording(TARGETS["vnc"])}},
        TARGETS["rdp"]: {"protocol": "rdp", "params": {
            "hostname": "127.0.0.1", "port": str(p["rdp"]), "username": RDP_USER,
            "password": secrets["rdp_password"],
            **g.get("rdp", {}), **recording(TARGETS["rdp"])}},
    }


def user_mapping_xml(connections: dict[str, dict], password: str) -> str:
    """Guacamole's file authentication (its manual's user-mapping.xml): one user, the three
    connections. The same file in both modes."""
    out = ["<user-mapping>", f"  <authorize username={quoteattr(GUACAMOLE_USER)} password={quoteattr(password)}>"]
    for name, c in connections.items():
        out.append(f"    <connection name={quoteattr(name)}>")
        out.append(f"      <protocol>{escape(c['protocol'])}</protocol>")
        for key, value in c["params"].items():
            out.append(f"      <param name={quoteattr(key)}>{escape(str(value))}</param>")
        out.append("    </connection>")
    out += ["  </authorize>", "</user-mapping>", ""]
    return "\n".join(out)


def guacamole_properties(lay: dict) -> str:
    return f"guacd-hostname: 127.0.0.1\nguacd-port: {lay['ports']['guacd']}\n"


def tomcat_server_xml(lay: dict) -> str:
    """Tomcat for nix mode: one HTTP connector on loopback, and the RemoteIpValve the manual
    asks for behind a proxy. Apache's image sets up the same (REMOTE_IP_VALVE_ENABLED)."""
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<!-- The benchmark's Tomcat (bench/configs.py). -->
<Server port="-1" shutdown="SHUTDOWN">
  <Service name="Catalina">
    <Connector port="{lay['ports']['tomcat']}" address="127.0.0.1" protocol="HTTP/1.1"
               connectionTimeout="20000" URIEncoding="UTF-8" />
    <Engine name="Catalina" defaultHost="localhost">
      <Host name="localhost" appBase="webapps" unpackWARs="true" autoDeploy="false">
        <Valve className="org.apache.catalina.valves.RemoteIpValve" internalProxies="127\\.0\\.0\\.1"
               remoteIpHeader="x-forwarded-for" remoteIpProtocolHeader="x-forwarded-proto" />
      </Host>
    </Engine>
  </Service>
</Server>
"""


def nginx_conf(lay: dict) -> str:
    """nginx in front of Guacamole, as its manual's "Proxying Guacamole" has it, with TLS and
    HTTP/2. A whole configuration, under the state directory, run as this user in both modes."""
    d = lay["dirs"]["nginx"]
    return f"""# The benchmark's nginx (bench/configs.py).
daemon off;
pid {d}/nginx.pid;
error_log {d}/error.log warn;
worker_processes 2;
events {{ worker_connections 1024; }}
http {{
  access_log off;
  client_body_temp_path {d}/tmp/body;
  proxy_temp_path {d}/tmp/proxy;
  fastcgi_temp_path {d}/tmp/fastcgi;
  uwsgi_temp_path {d}/tmp/uwsgi;
  scgi_temp_path {d}/tmp/scgi;
  server {{
    listen {lay['server_addr']}:{lay['ports']['guacamole']} ssl;
    http2 on;
    server_name localhost;
    ssl_certificate {d}/tls.crt;
    ssl_certificate_key {d}/tls.key;
    location = / {{ return 302 /guacamole/; }}
    location /guacamole/ {{
      proxy_pass http://127.0.0.1:{lay['ports']['tomcat']};
      proxy_buffering off;
      proxy_http_version 1.1;
      proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
      proxy_set_header Upgrade $http_upgrade;
      proxy_set_header Connection $http_connection;
      client_max_body_size 1g;
    }}
  }}
}}
"""


def docker_runs(lay: dict) -> dict[str, list[str]]:
    """Docker mode's two containers, Apache's guacd and web application: `docker run`'s
    arguments, by name. Each is on the host's network, so that guacd reaches the targets on
    loopback and every address in the generated files is the one nix mode uses. nginx is the
    dev shell's in both modes, on the same file."""
    g = lay["dirs"]["guacamole"]
    slot = lay["slot"]
    name = lambda s: f"salsa-bench{slot}-{s}"  # noqa: E731
    common = ["--rm", "--network", "host", "--label", f"salsa-bench={lay['state']}"]
    return {
        "guacd": ["--name", name("guacd"), *common, "-v", f"{g}/recordings:{g}/recordings",
                  DOCKER_IMAGES["guacd"]],
        "guacamole": ["--name", name("guacamole"), *common,
                      "-e", "GUACD_HOSTNAME=127.0.0.1", "-e", f"GUACD_PORT={lay['ports']['guacd']}",
                      "-e", "GUACAMOLE_HOME=/bench-guacamole-home", "-e", "REMOTE_IP_VALVE_ENABLED=true",
                      "-v", f"{g}/home:/bench-guacamole-home:ro", DOCKER_IMAGES["guacamole"]],
    }


# --- The link's namespaces ----------------------------------------------------------------------------

def netns_unshare_sh(lay: dict, uid: int, gid: int, tools: dict) -> str:
    """The unprivileged link: a script that `unshare --user --map-root-user --net` runs. It is
    in the products' namespace; it makes the browser's, joins the two with a veth pair, and
    keeps four holders alive, whose pids it writes to the net directory: for each namespace one
    as the namespace's root (for tc) and one as this user (for everything else). `tools` has
    the paths of ip, unshare, nsenter and ethtool."""
    net = shlex.quote(lay["dirs"]["net"])
    ip, unshare, nsenter, ethtool = (shlex.quote(tools[k]) for k in ("ip", "unshare", "nsenter", "ethtool"))
    as_user = f"{unshare} --user --map-user={uid} --map-group={gid}"
    return f"""#!/usr/bin/env bash
# The benchmark's two network namespaces and the link between them (bench/configs.py).
set -euo pipefail
NET={net}
{ip} link set lo up
{unshare} --net sleep infinity &
echo $! >"$NET/browser-root.pid"
B=$!
for _ in $(seq 50); do [[ $(readlink /proc/$B/ns/net) != $(readlink /proc/self/ns/net) ]] && break; sleep 0.1; done
{ip} link add {SERVER_DEV} type veth peer name {BROWSER_DEV}
{ip} link set {BROWSER_DEV} netns $B
{ip} addr add {lay['server_addr']}/{PREFIX} dev {SERVER_DEV}
{ip} link set {SERVER_DEV} up
{nsenter} -t $B -n {ip} link set lo up
{nsenter} -t $B -n {ip} addr add {lay['browser_addr']}/{PREFIX} dev {BROWSER_DEV}
{nsenter} -t $B -n {ip} link set {BROWSER_DEV} up
# No segmentation offload: netem then delays, drops and paces packets of the link's MTU, as a
# real link carries them, not the 64 kB bundles the kernel would hand it.
{ethtool} -K {SERVER_DEV} tso off gso off gro off >/dev/null
{nsenter} -t $B -n {ethtool} -K {BROWSER_DEV} tso off gso off gro off >/dev/null
{as_user} sleep infinity &
echo $! >"$NET/server-user.pid"
{nsenter} -t $B -n {as_user} sleep infinity &
echo $! >"$NET/browser-user.pid"
echo $$ >"$NET/server-root.pid"
echo ready >"$NET/ready"
wait
"""


def netns_sudo_commands(lay: dict, tools: dict) -> dict[str, list[list[str]]]:
    """The link made with sudo (a CI runner, where Guacamole's containers are on the host's
    network): the same pair, its products' end in the host's namespace and the browser's in a
    named one. {"up": [...], "down": [...]}, each a list of commands."""
    ip, ethtool = tools["ip"], tools["ethtool"]
    ns = SUDO_NETNS
    in_ns = ["sudo", ip, "netns", "exec", ns]
    return {
        "up": [
            ["sudo", ip, "netns", "add", ns],
            ["sudo", ip, "link", "add", SERVER_DEV, "type", "veth", "peer", "name", BROWSER_DEV, "netns", ns],
            ["sudo", ip, "addr", "add", f"{lay['server_addr']}/{PREFIX}", "dev", SERVER_DEV],
            ["sudo", ip, "link", "set", SERVER_DEV, "up"],
            [*in_ns, ip, "link", "set", "lo", "up"],
            [*in_ns, ip, "addr", "add", f"{lay['browser_addr']}/{PREFIX}", "dev", BROWSER_DEV],
            [*in_ns, ip, "link", "set", BROWSER_DEV, "up"],
            ["sudo", ethtool, "-K", SERVER_DEV, "tso", "off", "gso", "off", "gro", "off"],
            [*in_ns, ethtool, "-K", BROWSER_DEV, "tso", "off", "gso", "off", "gro", "off"],
        ],
        "down": [
            ["sudo", ip, "link", "del", SERVER_DEV],
            ["sudo", ip, "netns", "del", ns],
        ],
    }


# --- Reading Salsa's log ------------------------------------------------------------------------------

def video_streams(log: str) -> dict[str, list[dict]]:
    """The video streams Salsa's log says it started, by session: each line `video stream` of
    a session's adapter, with its fields (codec, width, height, bitrate, rung) as the log has
    them. It is what the gateway encoded a desktop's picture with, whatever codec that is; a
    session with none was sent no video (a terminal, or a desktop sent as it came)."""

    out: dict[str, list[dict]] = {}
    for line in log.splitlines():
        if " video stream " not in line:
            continue
        session = re.search(r"session=(s-[0-9a-f]+)", line)
        if not session:
            continue
        fields = {}
        for key, quoted, bare in re.findall(r'(\w+)=(?:"([^"]*)"|(\S+))', line.split(" video stream ", 1)[1]):
            value = quoted or bare
            fields[key] = int(value) if value.isdigit() else value
        out.setdefault(session.group(1), []).append(fields)
    return out


# --- The measures' plan ---------------------------------------------------------------------------------

ALL_PROFILES = ["lan", "broadband", "transcontinental", "lossy-wifi", "mobile", "constrained"]
PROTOCOLS = ["ssh", "vnc", "rdp"]


INDICATORS = ["servers", "link", "first", "cold", "input", "workloads", "motion", "clarity", "outages"]


def measure_plan(quick: bool, profiles: list[str] | None = None, protocols: list[str] | None = None,
                 indicators: list[str] | None = None, products: list[str] | None = None) -> dict:
    """How much `bench/run measure` does: the whole matrix, or `quick`'s (two profiles and fewer
    of everything, for a pull request; of the workloads, those `seconds` names). An indicator that is measured on named profiles only is
    measured on those of them the run has. `indicators` keeps only the named parts of the run
    (INDICATORS), and `products` one product: for measuring one thing alone, in a minute or two."""
    if quick:
        plan = {
            "mode": "quick", "profiles": ["lan", "mobile"], "opens": 2, "keys": 5, "keys_slow_desktop": 5,
            "bandwidth_profiles": ["lan"], "workload_repeats": 1,
            "seconds": {"idle": 4, "typing": 3, "video": 4}, "idle_repeats": 1, "motion_seconds": 4,
            "clarity_profiles": ["lan"], "clarity_repeats": 1, "sharp_wait": {"fast": 3, "slow": 8},
            "cold_profiles": ["lan"], "cold_opens": {"lan": 1},
            "resilience_profile": "lan", "drops": {"vnc": {"5": 1}},
            "memory_profile": "lan", "starts": 1, "idle_seconds": 3,
        }
    else:
        plan = {
            "mode": "full", "profiles": list(ALL_PROFILES), "opens": 5, "keys": 20, "keys_slow_desktop": 10,
            # Each workload three times, each time in a session of its own: one sample of a rate
            # or of a CPU share decides nothing, and a row's lead needs three (report.py).
            "bandwidth_profiles": ["lan", "broadband"], "workload_repeats": 3,
            # An idle session uses a few thousandths of a core: ten seconds, twice in each session.
            "seconds": {"idle": 10, "typing": 5, "scroll": 5, "drag": 5, "video": 6}, "idle_repeats": 2, "motion_seconds": 6,
            "clarity_profiles": ["lan", "constrained"], "clarity_repeats": 3, "sharp_wait": {"fast": 6, "slow": 15},
            "cold_profiles": ["lan", "mobile"], "cold_opens": {"lan": 3, "mobile": 2},
            # A desktop's outages three times each; an SSH shell's 20 s once, for whether the
            # same shell is there after it (its time is the desktop's, the same transport).
            "resilience_profile": "broadband", "drops": {"vnc": {"5": 3, "20": 3}, "ssh": {"20": 1}},
            "memory_profile": "lan", "starts": 3, "idle_seconds": 8,
        }
    if profiles:
        unknown = [p for p in profiles if p not in ALL_PROFILES]
        if unknown:
            raise ValueError(f"no profile {unknown[0]!r}")
        plan["profiles"] = list(profiles)
    plan["protocols"] = list(protocols or PROTOCOLS)
    unknown = [p for p in plan["protocols"] if p not in PROTOCOLS]
    if unknown:
        raise ValueError(f"no protocol {unknown[0]!r}")
    plan["products"] = list(products or ["salsa", "guacamole"])
    unknown = [p for p in plan["products"] if p not in ("salsa", "guacamole")]
    if unknown or not plan["products"]:
        raise ValueError(f"no product {unknown[0] if unknown else ''!r}")
    unknown = [i for i in indicators or [] if i not in INDICATORS]
    if unknown:
        raise ValueError(f"no indicator {unknown[0]!r}: {', '.join(INDICATORS)}")
    plan["skip"] = [i for i in INDICATORS if i not in indicators] if indicators else []
    have = plan["profiles"]
    for key in ("bandwidth_profiles", "clarity_profiles", "cold_profiles"):
        plan[key] = [p for p in plan[key] if p in have]
    if indicators:
        # One thing alone is measured on whatever profiles the run names.
        for key, part in (("bandwidth_profiles", "workloads"), ("clarity_profiles", "clarity"), ("cold_profiles", "cold")):
            if part in indicators and profiles:
                plan[key] = list(have)
    for key in ("resilience_profile", "memory_profile"):
        if plan[key] not in have:
            plan[key] = have[0]
    # Every profile the workloads are measured on, as many times.
    repeats = plan.pop("workload_repeats")
    plan["bandwidth_repeats"] = {p: repeats for p in plan["bandwidth_profiles"]}
    return plan


def parse_proc_stat(text: str) -> dict:
    """A /proc/PID/stat line: the parent, the command's name and the CPU ticks the process and
    the children it has waited for have used (user and system)."""
    head, tail = text.rsplit(")", 1)
    fields = tail.split()
    return {"comm": head.split("(", 1)[1], "ppid": int(fields[1]),
            "ticks": int(fields[11]) + int(fields[12]) + int(fields[13]) + int(fields[14])}


def parse_thread_stat(text: str) -> dict:
    """A /proc/PID/task/TID/stat line: the thread's own CPU ticks (user and system) and when it
    started (ticks since boot), which with its ids names it for good: a thread id is used again."""
    fields = text.rsplit(")", 1)[1].split()
    return {"ticks": int(fields[11]) + int(fields[12]), "start": int(fields[19])}


def cpu_between(a: dict, b: dict, ticks_per_s: int) -> dict:
    """The CPU seconds a process tree used between two readings of it (`tree_stats`), `a` then `b`.

    Each reading has every thread's run time from its `schedstat` (nanoseconds the scheduler gave
    it, exact) and its ticks, by the thread's name for good, and `cpu_s`, the tree's ticks as
    seconds (its live processes' and those they waited for). The time used is:
    - a thread in both readings: what its run time grew by;
    - a thread that started in between: all its run time;
    - threads that ended in between: their run time went with them, so theirs is what the tree's
      ticks grew by beyond the ticks of the threads still there (ticks: a hundredth of a second
      each, the only count the kernel keeps of an ended thread). Nothing is added when none ended.

    `precise` is false when a thread's `schedstat` couldn't be read in either reading: then the
    answer is the ticks' alone, as it was before run times were read."""
    ticks_s = b["cpu_s"] - a["cpu_s"]
    ta, tb = a.get("threads"), b.get("threads")
    if not ta or not tb or any(v[0] is None for v in ta.values()) or any(v[0] is None for v in tb.values()):
        return {"cpu_s": ticks_s, "precise": False, "started": 0, "ended": 0, "ended_s": 0.0}
    run_ns = sum(run - ta[key][0] if key in ta else run for key, (run, _) in tb.items())
    started = sum(1 for key in tb if key not in ta)
    ended = sum(1 for key in ta if key not in tb)
    ended_s = 0.0
    if ended:
        still_s = sum(ticks - (ta[key][1] if key in ta else 0) for key, (_, ticks) in tb.items()) / ticks_per_s
        ended_s = max(0.0, ticks_s - still_s)
    return {"cpu_s": run_ns / 1e9 + ended_s, "precise": True, "started": started, "ended": ended, "ended_s": ended_s}


def descendants(parents: dict[int, int], roots: list[int]) -> list[int]:
    """The roots that live and everything under them, from a map of pid to parent."""
    children: dict[int, list[int]] = {}
    for pid, ppid in parents.items():
        children.setdefault(ppid, []).append(pid)
    out, todo = [], [r for r in roots if r in parents]
    while todo:
        pid = todo.pop()
        out.append(pid)
        todo += children.get(pid, [])
    return sorted(set(out))


def session_failures(log: str) -> dict[str, str]:
    """Why Salsa's log says each failed session failed, by session: the code and the words of its
    `session failed` line."""
    out: dict[str, str] = {}
    for line in log.splitlines():
        m = re.search(r'session=(s-[0-9a-f]+)\}: \S+ session failed code="([^"]*)" ?(.*)$', line)
        if m:
            out[m.group(1)] = f"{m.group(2)}: {m.group(3)}".rstrip(": ")
    return out
