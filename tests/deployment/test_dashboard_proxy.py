"""網頁後台的 HTTPS 入口 (deploy/dashboard-proxy.py, 10-20): what it writes and
runs, checked without Docker or a network."""
import contextlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("dashboard_proxy", ROOT / "deploy" / "dashboard-proxy.py")
proxy = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(proxy)


class DashboardProxy(unittest.TestCase):
    def test_the_configuration_has_no_admin_endpoint_and_passes_the_page_on(self):
        text = proxy.caddyfile("dashboard.example.com", "127.0.0.1:18789")
        self.assertIn("admin off", text)
        self.assertIn("dashboard.example.com {", text)
        self.assertIn("reverse_proxy 127.0.0.1:18789", text)
        self.assertIn("max_size 25MB", text)
        self.assertNotIn("log", text.split("{", 1)[1].split("}", 1)[0])

    def test_names_and_addresses_are_checked(self):
        self.assertEqual(proxy.domain_of(" Dashboard.Example.com "), "dashboard.example.com")
        for bad in ("", "localhost", "a b.top", "x.top/admin", "-x.top", "https://x.top"):
            with self.assertRaises(proxy.Refused, msg=bad):
                proxy.domain_of(bad)
        self.assertEqual(proxy.upstream_of("127.0.0.1:18789"), "127.0.0.1:18789")
        for bad in ("0.0.0.0:18789", "127.0.0.1:18787", "127.0.0.1:99999", "18789", "10.0.0.1:80"):
            with self.assertRaises(proxy.Refused, msg=bad):
                proxy.upstream_of(bad)

    def test_the_container_is_confined(self):
        command = proxy.docker_command(Path("/opt/gouer"), "dashboard.example.com", "127.0.0.1:18789")
        joined = " ".join(command)
        for part in ("--read-only", "--cap-drop ALL", "--cap-add NET_BIND_SERVICE",
                     "no-new-privileges:true", "--restart unless-stopped", f"--name {proxy.NAME}",
                     "/opt/gouer/proxy/Caddyfile:/etc/caddy/Caddyfile:ro"):
            self.assertIn(part, joined)
        self.assertIn("@sha256:", proxy.IMAGE)

    def test_the_configuration_check_can_start_caddy(self):
        # 10-20 on the host: without NET_BIND_SERVICE in its bounding set the
        # image's caddy (file capabilities) is refused before it runs.
        command = proxy.validate_command(Path("/opt/gouer/proxy/Caddyfile"))
        joined = " ".join(command)
        for part in ("--rm", "--network none", "--read-only", "--cap-drop ALL",
                     "--cap-add NET_BIND_SERVICE", "caddy validate"):
            self.assertIn(part, joined)
        for both in (command, proxy.docker_command(Path("/opt/gouer"), "dashboard.example.com", "127.0.0.1:18789")):
            self.assertIn("NET_BIND_SERVICE", both)

    def test_a_dry_run_changes_nothing(self):
        with tempfile.TemporaryDirectory() as folder:
            proxy.container = lambda: None
            proxy.listening = lambda port: False
            proxy.resolved = lambda domain: ["198.51.100.10"]
            proxy.public_addresses = lambda: ["198.51.100.10"]
            ran = []
            proxy.run = lambda *a, **k: ran.append(a)
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                code = proxy.start(SimpleNamespace(root=folder, domain="dashboard.example.com",
                                                   upstream="127.0.0.1:18789", dry_run=True))
            self.assertEqual(code, 0)
            self.assertIn("預演", out.getvalue())
            self.assertEqual(ran, [])
            self.assertFalse((Path(folder) / "proxy").exists())
            # A domain that points elsewhere is refused before anything runs.
            proxy.resolved = lambda domain: ["203.0.113.9"]
            with contextlib.redirect_stdout(io.StringIO()):
                with self.assertRaises(proxy.Refused):
                    proxy.start(SimpleNamespace(root=folder, domain="dashboard.example.com",
                                                upstream="127.0.0.1:18789", dry_run=False))
            self.assertEqual(ran, [])


if __name__ == "__main__":
    unittest.main()
