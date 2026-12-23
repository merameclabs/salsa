"""Tests of configs.py, the benchmark's configuration files as text (the check bench.unit): the
ports, each product's connections from settings.toml, Guacamole's files the same in both modes,
and the link's namespaces."""
from __future__ import annotations

import json
import subprocess
import sys
import tomllib
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import configs  # noqa: E402

FACTS = {"ssh_user": "pat", "ssh_host_key_sha256": "SHA256:abc", "ssh_known_hosts": "[127.0.0.1]:18401 ssh-ed25519 AAAA",
         "rdp_cert_sha256": "ab" * 32}
SECRETS = {"guacamole_ssh_key": "-----BEGIN RSA PRIVATE KEY-----\nMII<&>\n-----END RSA PRIVATE KEY-----\n",
           "vnc_password": "vncpw", "rdp_password": "rdp&pw", "guacamole_password": 'p"w<'}
TOOLS = {"ip": "/t/ip", "unshare": "/t/unshare", "nsenter": "/t/nsenter", "ethtool": "/t/ethtool"}


class Layout(unittest.TestCase):
    def test_ports_are_distinct_and_a_slot_moves_them(self):
        lay = configs.layout(Path("/s"))
        ports = lay["ports"]
        self.assertEqual(len(set(ports.values())), len(ports))
        self.assertEqual((ports["salsa"], ports["guacamole"], ports["sshd"]), (18443, 18444, 18401))
        two = configs.layout(Path("/s"), slot=2)
        self.assertEqual({k: two["ports"][k] - v for k, v in ports.items()}, {k: 200 for k in ports})
        self.assertNotEqual(two["displays"], lay["displays"])

    def test_docker_mode_differs_only_where_apaches_images_listen(self):
        nix, docker = configs.layout(Path("/s")), configs.layout(Path("/s"), guacamole="docker")
        differ = {k for k in nix["ports"] if nix["ports"][k] != docker["ports"][k]}
        self.assertEqual(differ, {"guacd", "tomcat"})
        self.assertEqual((docker["ports"]["guacd"], docker["ports"]["tomcat"]), (4822, 8080))
        self.assertEqual(nix["urls"], docker["urls"])
        with self.assertRaises(ValueError):
            configs.layout(Path("/s"), guacamole="podman")

    def test_the_browser_reaches_the_products_by_name_and_the_idp_by_address(self):
        urls = configs.layout(Path("/s"))["urls"]
        self.assertEqual(urls["salsa"], "https://localhost:18443")
        self.assertEqual(urls["guacamole"], "https://localhost:18444/guacamole/")
        self.assertEqual(urls["dex"], "https://10.77.0.1:18445/dex")


class Settings(unittest.TestCase):
    def setUp(self):
        self.settings = configs.load_settings()
        self.lay = configs.layout(Path("/s"))

    def test_one_screen_for_everything(self):
        self.assertEqual(self.settings["screen"], {"width": 1280, "height": 800, "depth": 24})
        rdp = self.settings["guacamole"]["rdp"]
        self.assertEqual((rdp["width"], rdp["height"]), ("1280", "800"))
        script = configs.desktop_sh("/s/vnc", 71, 18402, self.settings["screen"], "/dbus/session.conf", resize=False)
        self.assertIn("-geometry 1280x800 -depth 24", script)
        self.assertIn("-AcceptSetDesktopSize=0", script)
        self.assertIn("-AcceptSetDesktopSize=1", configs.desktop_sh("/s/rdp", 72, 18404, self.settings["screen"], "/c", resize=True))

    def test_guacamoles_connections_are_the_targets_with_the_settings_parameters(self):
        c = configs.guacamole_connections(self.lay, self.settings, FACTS, SECRETS)
        self.assertEqual(list(c), ["bench-ssh", "bench-vnc", "bench-rdp"])
        self.assertEqual([v["protocol"] for v in c.values()], ["ssh", "vnc", "rdp"])
        ssh, vnc, rdp = (v["params"] for v in c.values())
        self.assertEqual((ssh["hostname"], ssh["port"], ssh["username"]), ("127.0.0.1", "18401", "pat"))
        self.assertEqual(ssh["host-key"], FACTS["ssh_known_hosts"])
        self.assertEqual((vnc["port"], vnc["password"]), ("18402", "vncpw"))
        self.assertEqual((rdp["port"], rdp["username"], rdp["password"]), ("18403", "bench", "rdp&pw"))
        # settings.toml's choices for RDP, and nothing of them on the others.
        for key, value in self.settings["guacamole"]["rdp"].items():
            self.assertEqual(rdp[key], value)
        self.assertEqual((rdp["enable-wallpaper"], rdp["enable-theming"], rdp["ignore-cert"]), ("true", "true", "true"))
        self.assertNotIn("enable-wallpaper", vnc)
        # Every session recorded, each to a file of its own name.
        for name, v in c.items():
            self.assertEqual(v["params"]["recording-path"], "/s/guacamole/recordings")
            self.assertEqual(v["params"]["create-recording-path"], "true")
            self.assertTrue(v["params"]["recording-name"].endswith(name))

    def test_a_parameter_added_to_settings_reaches_the_connection(self):
        settings = json.loads(json.dumps(self.settings))
        settings["guacamole"]["vnc"]["color-depth"] = "24"
        c = configs.guacamole_connections(self.lay, settings, FACTS, SECRETS)
        self.assertEqual(c["bench-vnc"]["params"]["color-depth"], "24")
        self.assertNotIn("color-depth", c["bench-ssh"]["params"])

    def test_salsas_targets(self):
        ssh, vnc, rdp = configs.salsa_targets(self.lay, self.settings, FACTS)
        self.assertEqual(ssh, ["bench-ssh", "--host", "127.0.0.1", "--port", "18401", "--user", "pat",
                               "--host-key", "SHA256:abc", "--role", "bench"])
        self.assertEqual(vnc[:6], ["bench-vnc", "--kind", "vnc", "--host", "127.0.0.1", "--port"])
        self.assertIn("--password-ref", vnc)
        self.assertEqual(rdp[rdp.index("--cert-sha256") + 1], "ab" * 32)
        self.assertEqual(rdp[-2:], ["--auth", "tls"])
        # No secret is ever an argument.
        for args in (ssh, vnc, rdp):
            for secret in SECRETS.values():
                self.assertNotIn(secret, args)


class Guacamole(unittest.TestCase):
    def setUp(self):
        self.settings = configs.load_settings()

    def test_user_mapping_is_xml_whatever_the_values_hold(self):
        lay = configs.layout(Path("/s"))
        connections = configs.guacamole_connections(lay, self.settings, FACTS, SECRETS)
        root = ET.fromstring(configs.user_mapping_xml(connections, SECRETS["guacamole_password"]))
        auth = root.find("authorize")
        self.assertEqual((auth.get("username"), auth.get("password")), ("bench", 'p"w<'))
        found = {c.get("name"): c for c in auth.findall("connection")}
        self.assertEqual(list(found), ["bench-ssh", "bench-vnc", "bench-rdp"])
        params = {p.get("name"): p.text for p in found["bench-ssh"].findall("param")}
        self.assertEqual(params["private-key"], SECRETS["guacamole_ssh_key"])
        self.assertEqual(found["bench-rdp"].find("protocol").text, "rdp")
        rdp = {p.get("name"): p.text for p in found["bench-rdp"].findall("param")}
        self.assertEqual(rdp["password"], "rdp&pw")

    def test_both_modes_get_the_same_files(self):
        nix, docker = configs.layout(Path("/s")), configs.layout(Path("/s"), guacamole="docker")
        a = configs.guacamole_connections(nix, self.settings, FACTS, SECRETS)
        b = configs.guacamole_connections(docker, self.settings, FACTS, SECRETS)
        self.assertEqual(configs.user_mapping_xml(a, "pw"), configs.user_mapping_xml(b, "pw"))
        # nginx's file differs in Tomcat's port alone, guacamole.properties in guacd's.
        self.assertEqual(configs.nginx_conf(nix).replace(":18480;", ":8080;"), configs.nginx_conf(docker))
        self.assertEqual(configs.guacamole_properties(nix), "guacd-hostname: 127.0.0.1\nguacd-port: 18422\n")
        self.assertEqual(configs.guacamole_properties(docker), "guacd-hostname: 127.0.0.1\nguacd-port: 4822\n")

    def test_nginx_terminates_tls_with_http2_on_the_links_address(self):
        conf = configs.nginx_conf(configs.layout(Path("/s")))
        for line in ("listen 10.77.0.1:18444 ssl;", "http2 on;", "proxy_pass http://127.0.0.1:18480;", "proxy_buffering off;",
                     "proxy_set_header Upgrade $http_upgrade;", "ssl_certificate /s/nginx/tls.crt;", "daemon off;"):
            self.assertIn(line, conf)
        self.assertEqual(conf.count("{"), conf.count("}"))

    def test_tomcat_listens_on_loopback_behind_the_proxy(self):
        root = ET.fromstring(configs.tomcat_server_xml(configs.layout(Path("/s"))))
        connector = root.find("Service/Connector")
        self.assertEqual((connector.get("port"), connector.get("address")), ("18480", "127.0.0.1"))
        valve = root.find("Service/Engine/Host/Valve")
        self.assertTrue(valve.get("className").endswith("RemoteIpValve"))

    def test_docker_runs_apaches_images_on_the_hosts_network(self):
        lay = configs.layout(Path("/s"), guacamole="docker")
        runs = configs.docker_runs(lay, 1000, 1000)
        self.assertEqual(list(runs), ["guacd", "guacamole", "nginx"])
        self.assertIn("guacamole/guacd:1.6.0", runs["guacd"])
        self.assertIn("guacamole/guacamole:1.6.0", runs["guacamole"])
        for args in runs.values():
            self.assertEqual(args[args.index("--network") + 1], "host")
            self.assertIn("salsa-bench=/s", args)
        web = runs["guacamole"]
        self.assertIn("GUACD_PORT=4822", web)
        self.assertIn("/s/guacamole/home:/bench-guacamole-home:ro", web)
        self.assertIn("/s/guacamole/recordings:/s/guacamole/recordings", runs["guacd"])
        # nginx runs nix mode's file where it is.
        self.assertEqual(runs["nginx"][-5:], ["nginx", "-e", "/s/nginx/error.log", "-c", "/s/nginx/nginx.conf"])
        self.assertIn("/s/nginx:/s/nginx", runs["nginx"])


class Targets(unittest.TestCase):
    def test_sshd_takes_salsas_certificates_and_guacamoles_key_and_no_password(self):
        conf = configs.sshd_config(configs.layout(Path("/s")), "/s/ssh")
        for line in ("Port 18401", "ListenAddress 127.0.0.1", "TrustedUserCAKeys /s/ssh/user_ca.pub",
                     "AuthorizedPrincipalsFile /s/ssh/principals", "AuthorizedKeysFile /s/ssh/authorized_keys",
                     "PasswordAuthentication no", "ForceCommand /s/ssh/session.sh", "PerSourcePenalties no"):
            self.assertIn(line, conf.splitlines())

    def test_the_session_script_and_the_desktop_script_are_bash(self):
        screen = {"width": 1280, "height": 800, "depth": 24}
        for text in (configs.session_sh("/s/ssh/home", "/bin/bash"),
                     configs.desktop_sh("/s/it's here", 71, 18402, screen, "/dbus/session.conf", resize=False)):
            p = subprocess.run(["bash", "-n"], input=text, capture_output=True, text=True)
            self.assertEqual(p.returncode, 0, p.stderr)

    def test_the_scenes(self):
        screen = {"width": 1280, "height": 800, "depth": 24}
        self.assertEqual(configs.terminal_argv("type", screen)[-3:], ["bash", "--norc", "--noprofile"])
        self.assertIn("sleep 0.02", configs.terminal_argv("scroll", screen)[-1])
        with self.assertRaises(ValueError):
            configs.terminal_argv("dance", screen)

    def test_xrdp_goes_straight_to_the_one_desktop_over_tls(self):
        ini = configs.xrdp_ini(configs.layout(Path("/s")), "/s/rdp", "vncpw", "/nix/store/x-xrdp-0.10")
        for line in ("port=tcp://127.0.0.1:18403", "security_layer=tls", "autorun=bench", "certificate=/s/rdp/cert.pem",
                     "lib=libvnc.so", "port=18404", "password=vncpw"):
            self.assertIn(line, ini.splitlines())


class Salsa(unittest.TestCase):
    def test_salsa_toml_names_the_idp_and_loopback_and_nothing_else(self):
        lay = configs.layout(Path("/s"))
        conf = tomllib.loads(configs.salsa_toml(lay))
        self.assertEqual(set(conf), {"oidc", "dialer"})
        self.assertEqual(conf["oidc"]["issuer"], lay["urls"]["dex"])
        self.assertEqual(conf["dialer"], {"allow_loopback": True})
        argv = configs.salsa_serve_argv(lay, "/bin/salsa")
        self.assertEqual(argv[:4], ["/bin/salsa", "serve", "--listen", "10.77.0.1:18443"])
        self.assertEqual(argv[argv.index("--public-url") + 1], "https://localhost:18443")
        # Its defaults for the rest: WebTransport stays on, no codec is chosen for it.
        self.assertNotIn("--webtransport", argv)

    def test_dex_has_the_one_person_and_salsas_callback(self):
        lay = configs.layout(Path("/s"))
        conf = json.loads(configs.dex_config(lay, "/web", "s3"))
        self.assertEqual(conf["issuer"], "https://10.77.0.1:18445/dex")
        self.assertEqual(conf["web"]["https"], "10.77.0.1:18445")
        self.assertEqual([p["email"] for p in conf["staticPasswords"]], ["alice@example.test"])
        self.assertEqual(conf["staticClients"][0]["redirectURIs"], ["https://localhost:18443/auth/oidc/callback"])


class SalsaLog(unittest.TestCase):
    def test_the_video_streams_are_read_by_session(self):
        log = "\n".join([
            '2026-01-01T00:00:00Z  INFO swp{conn=c-1}: salsa_edge::swp: SWP connection open version=1 video_received=true transport="webtransport"',
            '2026-01-01T00:00:01Z  INFO swp{conn=c-1}:session{session=s-4e72387f}: salsa::adapter: video stream rung="native" width=1280 height=800 picture_width=1280 picture_height=800 codec="avc1.42c020" bitrate=3950617 layers=1',
            '2026-01-01T00:00:02Z  INFO swp{conn=c-2}:session{session=s-00ff}: salsa::adapter: video stream rung="native" width=640 height=400 codec="av01.0.04M.08" bitrate=900000',
            '2026-01-01T00:00:03Z  INFO swp{conn=c-1}:session{session=s-4e72387f}: salsa::adapter: video stream rung="half" width=640 height=400 codec="avc1.42c01e" bitrate=500000 layers=1',
            '2026-01-01T00:00:04Z  INFO swp{conn=c-1}:hub{session=s-4e72387f}: salsa_edge::hub::video: a rung unwanted for 10 s stops rung="native"',
        ])
        got = configs.video_streams(log)
        self.assertEqual(set(got), {"s-4e72387f", "s-00ff"})
        self.assertEqual(got["s-4e72387f"][0], {"rung": "native", "width": 1280, "height": 800, "picture_width": 1280,
                                                "picture_height": 800, "codec": "avc1.42c020", "bitrate": 3950617, "layers": 1})
        self.assertEqual([v["codec"] for v in got["s-4e72387f"]], ["avc1.42c020", "avc1.42c01e"])
        # Whatever the codec: nothing here knows one.
        self.assertEqual(got["s-00ff"][0]["codec"], "av01.0.04M.08")
        self.assertEqual(configs.video_streams("nothing of the kind"), {})


class Namespaces(unittest.TestCase):
    def test_the_unprivileged_link_is_a_veth_pair_between_two_namespaces(self):
        text = configs.netns_unshare_sh(configs.layout(Path("/s")), 1000, 1000, TOOLS)
        self.assertEqual(subprocess.run(["bash", "-n"], input=text, capture_output=True, text=True).returncode, 0)
        for line in ("/t/ip link add salsab0 type veth peer name salsab1",
                     "/t/ip addr add 10.77.0.1/24 dev salsab0",
                     "/t/nsenter -t $B -n /t/ip addr add 10.77.0.2/24 dev salsab1",
                     "/t/ethtool -K salsab0 tso off gso off gro off >/dev/null",
                     "/t/nsenter -t $B -n /t/ethtool -K salsab1 tso off gso off gro off >/dev/null"):
            self.assertIn(line, text.splitlines())
        for holder in ("server-root", "server-user", "browser-root", "browser-user"):
            self.assertIn(f'"$NET/{holder}.pid"', text)

    def test_sudos_link_is_the_same_pair_with_the_same_addresses(self):
        c = configs.netns_sudo_commands(configs.layout(Path("/s")), TOOLS)
        flat = [" ".join(argv) for argv in c["up"]]
        self.assertIn("sudo /t/ip link add salsab0 type veth peer name salsab1 netns salsa-bench", flat)
        self.assertIn("sudo /t/ip addr add 10.77.0.1/24 dev salsab0", flat)
        self.assertIn("sudo /t/ip netns exec salsa-bench /t/ip addr add 10.77.0.2/24 dev salsab1", flat)
        self.assertIn("sudo /t/ethtool -K salsab0 tso off gso off gro off", flat)
        self.assertTrue(all(argv[0] == "sudo" for argv in c["up"] + c["down"]))
        self.assertEqual(c["down"][-1], ["sudo", "/t/ip", "netns", "del", "salsa-bench"])


if __name__ == "__main__":
    unittest.main()
