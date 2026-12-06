"""Functional tests for private configuration creation and validation."""
import base64
from pathlib import Path
import stat
import sys
import tempfile
import unittest

DEPLOY = Path(__file__).resolve().parents[2] / "deploy"
sys.path.insert(0, str(DEPLOY))
from prepare import InvalidConfiguration, prepare, read_env  # noqa: E402
from validate import validate  # noqa: E402


class PrivateDeployment(unittest.TestCase):
    def setUp(self):
        # Retain these isolated synthetic fixtures; never clean user directories.
        self.root = Path(tempfile.mkdtemp(prefix="gouer-deploy-test-")).resolve()
        self.source = self.root / "source.env"
        self.values = {"GOUER_MODE": "standby", "GOUER_ACCESS": "restricted",
                       "GOUER_ALLOWED_CHATS": "-100900001", "GOUER_ALLOWED_USERS": "900000001",
                       "BOT_TOKEN": "900000001:" + "A" * 30, "TENANT_ID": "test",
                       "TELEGRAM_API_BASE": "https://api.telegram.org"}
        self.write_source()

    def write_source(self):
        self.source.write_text("".join(f"{k}={v}\n" for k, v in self.values.items()))
        self.source.chmod(0o600)

    def create(self, output=None):
        return prepare(self.source, output or self.root / "config", str(self.root), "a" * 40)

    def test_private_standby_roundtrip_and_separate_database_roles(self):
        self.create()
        config = self.root / "config"
        self.assertEqual(stat.S_IMODE(config.stat().st_mode), 0o700)
        for file in config.iterdir():
            self.assertEqual(stat.S_IMODE(file.stat().st_mode), 0o600)
        app = read_env(config / "app.env", raw=True)
        db = read_env(config / "postgres.env", raw=True)
        self.assertEqual(app["DATABASE_URL"], "postgres://gouer:" + db["GOUER_DB_PASSWORD"]
                         + "@localhost/gouer?host=/run/postgresql")
        self.assertNotEqual(db["GOUER_DB_PASSWORD"], db["POSTGRES_PASSWORD"])
        self.assertEqual(len(base64.b64decode(app["ENCRYPTION_KEY"])), 32)
        self.assertEqual(validate(config)["mode"], "standby")

    def test_existing_configuration_is_never_overwritten(self):
        self.create()
        file = self.root / "config" / "app.env"
        before = file.read_bytes()
        with self.assertRaises(FileExistsError):
            self.create()
        self.assertEqual(file.read_bytes(), before)

    def test_insecure_source_and_symlink_are_rejected_without_output(self):
        self.source.chmod(0o644)
        with self.assertRaises(InvalidConfiguration):
            self.create()
        self.assertFalse((self.root / "config").exists())
        self.source.chmod(0o600)
        link = self.root / "linked.env"
        link.symlink_to(self.source)
        with self.assertRaises(OSError):
            prepare(link, self.root / "config", str(self.root), "a" * 40)

    def test_polling_unrestricted_empty_and_malformed_scopes_fail_closed(self):
        original = self.values.copy()
        for key, value in (("GOUER_MODE", "polling"), ("GOUER_ACCESS", "all"),
                           ("GOUER_ALLOWED_USERS", ""), ("GOUER_ALLOWED_CHATS", "12"),
                           ("GOUER_ALLOWED_USERS", "1,1"), ("BOT_TOKEN", "bad")):
            with self.subTest(key=key):
                self.values = original | {key: value}
                self.write_source()
                with self.assertRaises(InvalidConfiguration):
                    self.create()
                self.assertFalse((self.root / "config").exists())

    def test_quoted_credentials_are_literals_and_preserve_existing_encryption(self):
        key = base64.b64encode(bytes(range(32))).decode("ascii")
        self.values.update({"ENCRYPTION_KEY": key, "IDENTITY_API_BASE": "https://identity.example.org",
                            "IDENTITY_API_TOKEN": "'token-$UNEXPANDED#literal'"})
        self.write_source()
        self.create()
        app = read_env(self.root / "config" / "app.env", raw=True)
        self.assertEqual(app["IDENTITY_API_TOKEN"], "token-$UNEXPANDED#literal")
        self.assertEqual(app["ENCRYPTION_KEY"], key)
        self.assertTrue(validate(self.root / "config")["valid"])

    def test_untrusted_endpoints_multiline_values_and_path_expansion_are_rejected(self):
        self.values["IDENTITY_API_BASE"] = "https://identity.example.org/path?secret=hidden"
        self.write_source()
        with self.assertRaises(InvalidConfiguration):
            self.create()
        self.values["IDENTITY_API_BASE"] = ""
        self.values["IDENTITY_API_TOKEN"] = '"line1\\nline2"'
        self.write_source()
        with self.assertRaises(InvalidConfiguration):
            self.create()
        self.values["IDENTITY_API_TOKEN"] = "' has-boundary-space '"
        self.write_source()
        with self.assertRaises(InvalidConfiguration):
            self.create()
        self.values["IDENTITY_API_TOKEN"] = ""
        self.write_source()
        with self.assertRaises(InvalidConfiguration):
            prepare(self.source, self.root / "config", "/home/../root", "a" * 40)

    def test_wrong_destination_and_database_password_are_rejected(self):
        self.create()
        config = self.root / "config"
        app = config / "app.env"
        app.write_text(app.read_text().replace("postgres://gouer:", "postgres://postgres:"))
        with self.assertRaises(InvalidConfiguration):
            validate(config)
        elsewhere = self.root / "elsewhere"
        self.create(elsewhere)
        with self.assertRaises(InvalidConfiguration):
            validate(elsewhere)

    def test_private_socket_authentication_and_loopback_health_are_required(self):
        self.create()
        config = self.root / "config"
        postgres = config / "postgres.env"
        original = postgres.read_text()
        postgres.write_text(original.replace(" --auth-local=scram-sha-256", ""))
        with self.assertRaises(InvalidConfiguration):
            validate(config)
        postgres.write_text(original)
        app = config / "app.env"
        app.write_text(app.read_text().replace("127.0.0.1:18787", "0.0.0.0:18787"))
        with self.assertRaises(InvalidConfiguration):
            validate(config)


if __name__ == "__main__":
    unittest.main()
