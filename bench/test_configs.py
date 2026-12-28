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

    def test_docker_runs_apaches_images_by_digest_on_the_hosts_network(self):
        lay = configs.layout(Path("/s"), guacamole="docker")
        runs = configs.docker_runs(lay)
        self.assertEqual(list(runs), ["guacd", "guacamole"])
        for name, args in runs.items():
            self.assertEqual(args[args.index("--network") + 1], "host")
            self.assertIn("salsa-bench=/s", args)
            self.assertRegex(args[-1], rf"^guacamole/{name}:1\.6\.0@sha256:[0-9a-f]{{64}}$")
        web = runs["guacamole"]
        self.assertIn("GUACD_PORT=4822", web)
        self.assertIn("/s/guacamole/home:/bench-guacamole-home:ro", web)
        self.assertIn("/s/guacamole/recordings:/s/guacamole/recordings", runs["guacd"])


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


    def test_why_a_session_failed_is_read_by_session(self):
        log = ('2026-01-01T00:00:00Z  INFO swp{conn=c-1}:hub{session=s-0b55}: salsa_edge::hub: session failed code="target_protocol" '
               'the VNC server broke the protocol: a Tight JPEG of 480 × 3 in 9381 bytes\n'
               '2026-01-01T00:00:01Z  INFO swp{conn=c-2}:hub{session=s-11aa}: salsa_edge::hub: session failed code="adapter_failed"\n')
        self.assertEqual(configs.session_failures(log), {
            "s-0b55": "target_protocol: the VNC server broke the protocol: a Tight JPEG of 480 × 3 in 9381 bytes",
            "s-11aa": "adapter_failed"})


class Plan(unittest.TestCase):
    def test_quick_is_two_profiles_and_less_of_everything(self):
        full, quick = configs.measure_plan(False), configs.measure_plan(True)
        self.assertEqual(full["profiles"], ["lan", "broadband", "transcontinental", "lossy-wifi", "mobile", "constrained"])
        self.assertEqual(quick["profiles"], ["lan", "mobile"])
        for key in ("opens", "keys", "clarity_repeats", "starts"):
            self.assertLess(quick[key], full[key], key)
        # The whole matrix's floors: five opens, twenty keys, three of each clarity and outage row.
        self.assertGreaterEqual(full["opens"], 5)
        self.assertGreaterEqual(full["keys"], 20)
        self.assertGreaterEqual(full["clarity_repeats"], 3)
        self.assertTrue(all(n >= 3 for n in full["drops"]["vnc"].values()))
        self.assertEqual((full["bandwidth_profiles"], full["cold_profiles"], full["clarity_profiles"], full["resilience_profile"]),
                         (["lan", "broadband"], ["lan", "mobile"], ["lan", "constrained"], "broadband"))
        self.assertEqual((full["skip"], full["products"]), ([], ["salsa", "guacamole"]))

    def test_what_is_measured_on_named_profiles_follows_the_runs_own(self):
        plan = configs.measure_plan(False, ["mobile", "constrained"], ["vnc"])
        self.assertEqual((plan["bandwidth_profiles"], plan["cold_profiles"], plan["clarity_profiles"]), ([], ["mobile"], ["constrained"]))
        self.assertEqual((plan["resilience_profile"], plan["memory_profile"], plan["protocols"]), ("mobile", "mobile", ["vnc"]))
        for bad in ((["wan"], None), (None, ["telnet"]), (None, None, ["speed"]), (None, None, None, ["vnc"])):
            with self.assertRaises(ValueError):
                configs.measure_plan(True, *bad)

    def test_one_indicator_alone(self):
        plan = configs.measure_plan(True, ["mobile"], ["rdp"], ["first"], ["salsa"])
        self.assertEqual(plan["skip"], ["servers", "link", "cold", "input", "workloads", "motion", "clarity", "outages"])
        self.assertEqual((plan["profiles"], plan["protocols"], plan["products"]), (["mobile"], ["rdp"], ["salsa"]))
        # Named with a profile, an indicator is measured there, whatever the matrix would do.
        plan = configs.measure_plan(False, ["mobile"], ["vnc"], ["clarity", "workloads"])
        self.assertEqual((plan["clarity_profiles"], plan["bandwidth_profiles"], plan["cold_profiles"]), (["mobile"], ["mobile"], ["mobile"]))


class Processes(unittest.TestCase):
    def test_a_stat_line_is_read_past_a_name_with_spaces_and_brackets(self):
        line = "4242 (tmux: server (1)) S 17 4242 4242 0 -1 4194560 100 200 0 0 30 12 5 3 20 0 1 0 100 1000 50"
        self.assertEqual(configs.parse_proc_stat(line), {"comm": "tmux: server (1)", "ppid": 17, "ticks": 50})

    def test_a_thread_s_stat_line_gives_its_own_ticks_and_its_start(self):
        line = "4243 (tokio (rt) w) S 17 4242 4242 0 -1 4194560 100 200 0 0 30 12 5 3 20 0 9 0 777 1000 50"
        self.assertEqual(configs.parse_thread_stat(line), {"ticks": 42, "start": 777})

    def test_cpu_between_two_readings_is_the_threads_run_time(self):
        # Two threads that ran 3 ms and 0.4 ms: far under a tick, which shows nothing.
        a = {"cpu_s": 1.00, "threads": {"1/1/5": [10_000_000, 60], "1/2/6": [5_000_000, 40]}}
        b = {"cpu_s": 1.00, "threads": {"1/1/5": [13_000_000, 60], "1/2/6": [5_400_000, 40]}}
        got = configs.cpu_between(a, b, 100)
        self.assertAlmostEqual(got["cpu_s"], 0.0034)
        self.assertEqual((got["precise"], got["started"], got["ended"], got["ended_s"]), (True, 0, 0, 0.0))

    def test_a_thread_that_started_in_between_counts_whole_and_a_reused_id_is_another_thread(self):
        a = {"cpu_s": 0.5, "threads": {"1/1/5": [10_000_000, 50], "1/2/6": [7_000_000, 0]}}
        # Thread 2 ended and its id was used again by a thread that started later; thread 3 is new.
        b = {"cpu_s": 0.5, "threads": {"1/1/5": [11_000_000, 50], "1/2/90": [2_000_000, 0], "1/3/91": [500_000, 0]}}
        got = configs.cpu_between(a, b, 100)
        self.assertAlmostEqual(got["cpu_s"], 0.0035)
        self.assertEqual((got["started"], got["ended"]), (2, 1))

    def test_threads_that_ended_in_between_are_counted_from_the_tree_s_ticks(self):
        # The tree's ticks grew by 0.30 s; the thread still there has 0.10 s of that (10 ticks).
        a = {"cpu_s": 2.00, "threads": {"1/1/5": [1_000_000_000, 100], "1/2/6": [500_000_000, 50]}}
        b = {"cpu_s": 2.30, "threads": {"1/1/5": [1_104_000_000, 110]}}
        got = configs.cpu_between(a, b, 100)
        self.assertAlmostEqual(got["ended_s"], 0.20)
        self.assertAlmostEqual(got["cpu_s"], 0.104 + 0.20)
        self.assertEqual((got["precise"], got["ended"]), (True, 1))
        # Never less than nothing, whatever the ticks' rounding.
        b["cpu_s"] = 2.05
        self.assertEqual(configs.cpu_between(a, b, 100)["ended_s"], 0.0)

    def test_without_schedstat_the_cpu_is_the_ticks_and_says_so(self):
        a = {"cpu_s": 2.00, "threads": {"1/1/5": [None, 100]}}
        b = {"cpu_s": 2.03, "threads": {"1/1/5": [None, 103]}}
        got = configs.cpu_between(a, b, 100)
        self.assertAlmostEqual(got["cpu_s"], 0.03)
        self.assertFalse(got["precise"])
        # One thread unread in either reading, or no thread listed at all: the same.
        ok = {"cpu_s": 2.03, "threads": {"1/1/5": [5, 103]}}
        self.assertFalse(configs.cpu_between(a, ok, 100)["precise"])
        self.assertFalse(configs.cpu_between({"cpu_s": 0.0, "threads": {}}, ok, 100)["precise"])

    def test_the_full_plan_measures_every_workload_three_times_and_quick_once(self):
        plan = configs.measure_plan(False)
        # Three sessions on each profile the workloads are measured on, idle twice in each.
        self.assertEqual(plan["bandwidth_repeats"], {"lan": 3, "broadband": 3})
        self.assertEqual((plan["seconds"]["idle"], plan["idle_repeats"]), (10, 2))
        quick = configs.measure_plan(True)
        self.assertEqual((quick["bandwidth_repeats"], quick["idle_repeats"]), ({"lan": 1}, 1))
        # Named with a profile, the workloads are measured there as many times.
        named = configs.measure_plan(False, ["mobile"], ["ssh"], ["workloads"])
        self.assertEqual(named["bandwidth_repeats"], {"mobile": 3})
        # No profile of theirs in the run: none.
        self.assertEqual(configs.measure_plan(False, ["mobile"])["bandwidth_repeats"], {})
        self.assertNotIn("workload_repeats", plan)

    def test_a_tree_is_its_roots_that_live_and_all_under_them(self):
        parents = {10: 1, 11: 10, 12: 11, 13: 10, 20: 1, 21: 20}
        self.assertEqual(configs.descendants(parents, [10]), [10, 11, 12, 13])
        self.assertEqual(configs.descendants(parents, [11, 20, 99]), [11, 12, 20, 21])
        self.assertEqual(configs.descendants(parents, []), [])


class Framebuffer(unittest.TestCase):
    def test_an_xwd_dump_is_read_as_rgb(self):
        import struct
        head = struct.pack(">25I", 104, 7, 2, 24, 2, 2, 0, 0, 32, 0, 32, 32, 12, 4, 0xFF0000, 0xFF00, 0xFF, 8, 256, 1, 2, 2, 0, 0, 0) + b"ab\0\0"
        colours = bytes(12)
        # Rows of 12 bytes for 2 pixels of 4: the last 4 are padding.
        rows = bytes([1, 2, 3, 0, 4, 5, 6, 0, 9, 9, 9, 9]) + bytes([7, 8, 9, 0, 10, 11, 12, 0, 9, 9, 9, 9])
        self.assertEqual(configs.parse_xwd(head + colours + rows), (2, 2, bytes([3, 2, 1, 6, 5, 4, 9, 8, 7, 12, 11, 10])))
        with self.assertRaises(ValueError):
            configs.parse_xwd(struct.pack(">25I", 100, 7, 1, 1, 2, 2, 0, 0, 8, 0, 8, 1, 1, 0, 0, 0, 0, 1, 2, 0, 2, 2, 0, 0, 0))


class Motion(unittest.TestCase):
    def test_a_frames_time_goes_into_its_strip_and_comes_out_of_a_screen(self):
        import motion
        for ms in (0, 1, 0xABCD, 65535, 1798050353595):
            strip = motion.strip(ms)
            self.assertEqual(len(strip), 480 * 40 * 3)
            # A 600-wide screen with the window at (60, 5).
            screen = bytearray(600 * 60 * 3)
            for y in range(40):
                screen[((y + 5) * 600 + 60) * 3:((y + 5) * 600 + 60 + 480) * 3] = strip[y * 1440:(y + 1) * 1440]
            self.assertEqual(motion.read_code(bytes(screen), 600, 60, 5), ms & 0xFFFF)
        self.assertIsNone(motion.read_code(bytes([128]) * (600 * 60 * 3), 600, 60, 5))
        self.assertIsNone(motion.read_code(bytes(600 * 60 * 3), 600, 400, 5))
        self.assertEqual(motion.code_bits(0xABCD)[16:], [0, 0, 1, 1])  # a + b + c + d + 5 = 51, 3 modulo 16
        self.assertIsNone(motion.read_code(bytes([255]) * (600 * 60 * 3), 600, 60, 5))
        self.assertEqual(len(motion.body(motion.texture(), 7)), 480 * 320 * 3)

    def test_the_motion_scene_says_its_time_to_a_person_too(self):
        import motion
        self.assertEqual([motion.stopwatch_text(ms) for ms in (-5, 0, 9, 10, 7430, 99999, 100000)],
                         ["00.00", "00.00", "00.00", "00.01", "07.43", "99.99", "00.00"])
        glyphs = {c: motion.glyph(c) for c in "0123456789."}
        # Every digit is its own picture, DIGIT's size; an 8 lights more than a 1.
        self.assertEqual(len({b"".join(glyphs[c]) for c in "0123456789"}), 10)
        lit = lambda c: b"".join(glyphs[c]).count(bytes(motion.LIGHT))  # noqa: E731
        self.assertGreater(lit("8"), lit("0"))
        self.assertGreater(lit("0"), lit("1"))
        rows = motion.panel_rows(glyphs, "07.43")
        self.assertEqual((len(rows), {len(r) for r in rows}), (motion.PANEL["height"], {motion.PANEL["width"] * 3}))
        # The block is as far across its track as the time is through the period.
        width, block = motion.WIDTH, motion.SWEEP["block"]
        at = lambda ms: motion.sweep_row(ms).index(bytes(motion.LIGHT)) // 3  # noqa: E731
        self.assertEqual((at(0), at(750), at(1500), at(2250)), (0, (width - block) // 2, 0, (width - block) // 2))
        self.assertEqual(len(motion.sweep_row(1499)), width * 3)
        # With them the picture is the same size, the strip's blocks are where they were, and
        # two moments a hundredth apart are two pictures.
        a, b = (motion.body(motion.texture(), 7, glyphs, ms) for ms in (7430, 7440))
        self.assertEqual(len(a), 480 * 320 * 3)
        self.assertNotEqual(a, b)
        self.assertNotEqual(a, motion.body(motion.texture(), 7))

    def test_a_frames_age_wraps_with_the_code(self):
        import motion
        self.assertEqual(motion.age(1000, 900), 100)
        self.assertEqual(motion.age(65536 + 20, 65530), 26)
        self.assertEqual(motion.age(1000, 1003), -3)

    def test_the_scenes(self):
        screen = {"width": 1280, "height": 800, "depth": 24}
        text = configs.terminal_argv("text", screen, "/s/vnc/scene-text.txt")
        self.assertEqual(text[text.index("--font") + 1], "Monospace 8")
        self.assertEqual(text[-1], "/s/vnc/scene-text.txt")
        lines = configs.scene_text().splitlines()
        self.assertEqual(len(lines), 43)
        self.assertTrue(all(len(line) <= 168 + 9 for line in lines))
        self.assertEqual(configs.scene_text(), configs.scene_text())
        sh = configs.motion_sh("/bin/python3", "/bin/ffplay", "/repo/bench/motion.py")
        for part in ("/bin/python3 -I /repo/bench/motion.py | ", "-video_size 480x360", "-framerate 30", "-left 400 -top 220", "-noborder"):
            self.assertIn(part, sh)
        # The scene's stopwatch is given its zero when whoever starts the scene knows it.
        self.assertIn("/repo/bench/motion.py --zero 1700000000123 | ", configs.motion_sh("/bin/python3", "/bin/ffplay", "/repo/bench/motion.py", 1700000000123.4))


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
