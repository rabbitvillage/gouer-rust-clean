"""Functional checks for administrator-managed deployment access."""
import fcntl
import hashlib
from pathlib import Path
import stat
import sys
import tempfile
import unittest

DEPLOY = Path(__file__).resolve().parents[2] / "deploy"
sys.path.insert(0, str(DEPLOY))
from access import enable_managed  # noqa: E402
from mode import change_mode  # noqa: E402
from prepare import InvalidConfiguration, prepare, read_env  # noqa: E402
from validate import validate  # noqa: E402


class ManagedAccess(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp(prefix="gouer-managed-test-")).resolve()
        self.source = self.root / "source.env"
        self.source.write_text("GOUER_MODE=standby\nGOUER_ACCESS=restricted\n"
                               "GOUER_ALLOWED_CHATS=-100900001\nGOUER_ALLOWED_USERS=900000001\n"
                               "BOT_TOKEN=900000001:" + "A" * 30 + "\n"
                               "IDENTITY_API_BASE=https://identity.example.org\n"
                               "IDENTITY_API_TOKEN='literal-$VALUE#retained'\n")
        self.source.chmod(0o600)
        self.config = self.root / "config"
        self.revision = "a" * 40
        prepare(self.source, self.config, str(self.root), self.revision)
        self.app = self.config / "app.env"
        self.original = self.app.read_bytes()
        self.digest = hashlib.sha256(self.original).hexdigest()

    def test_only_access_fields_change_with_private_backup_and_idempotent_retry(self):
        protected = {name: (self.config / name).read_bytes()
                     for name in ("postgres.env", "deployment.env")}
        result = enable_managed(self.config, self.revision, self.digest)
        self.assertEqual(result["access"], "managed")
        self.assertEqual((result["chat_count"], result["private_user_count"]), (0, 0))
        self.assertEqual((self.config / result["previous_file"]).read_bytes(), self.original)
        expected = self.original.replace(b"GOUER_ACCESS=restricted", b"GOUER_ACCESS=managed")
        expected = expected.replace(b"GOUER_ALLOWED_CHATS=-100900001", b"GOUER_ALLOWED_CHATS=")
        expected = expected.replace(b"GOUER_ALLOWED_USERS=900000001", b"GOUER_ALLOWED_USERS=")
        self.assertEqual(self.app.read_bytes(), expected)
        self.assertEqual(read_env(self.app, raw=True)["IDENTITY_API_TOKEN"], "literal-$VALUE#retained")
        self.assertFalse(enable_managed(self.config, self.revision, result["current_sha256"])["changed"])
        for name, content in protected.items():
            self.assertEqual((self.config / name).read_bytes(), content)
        for name in (result["previous_file"], "app.env", ".mode.lock"):
            self.assertEqual(stat.S_IMODE((self.config / name).stat().st_mode), 0o600)
        self.assertEqual(change_mode(self.config, "standby", "polling", self.revision)["access"], "managed")
        self.assertEqual(change_mode(self.config, "polling", "standby", self.revision)["access"], "managed")

    def test_stale_revision_digest_and_unsafe_profiles_do_not_replace_configuration(self):
        for revision, digest in (("b" * 40, self.digest), (self.revision, "b" * 64)):
            with self.assertRaises(InvalidConfiguration):
                enable_managed(self.config, revision, digest)
            self.assertEqual(self.app.read_bytes(), self.original)
        for mode in (b"managed", b"all"):
            content = self.original.replace(b"GOUER_ACCESS=restricted", b"GOUER_ACCESS=" + mode)
            self.app.write_bytes(content)
            with self.assertRaises(InvalidConfiguration):
                enable_managed(self.config, self.revision, hashlib.sha256(content).hexdigest())
            self.assertEqual(self.app.read_bytes(), content)
        self.assertEqual(list(self.config.glob("access-*.env")), [])

    def test_mode_changes_share_the_same_lock(self):
        path = self.config / ".mode.lock"
        with path.open("x+b") as lock:
            path.chmod(0o600)
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with self.assertRaisesRegex(InvalidConfiguration, "in progress"):
                enable_managed(self.config, self.revision, self.digest)
            self.assertEqual(self.app.read_bytes(), self.original)

    def test_new_managed_configuration_requires_empty_lists_and_keeps_standby(self):
        content = self.source.read_text().replace("GOUER_ACCESS=restricted", "GOUER_ACCESS=managed")
        content = content.replace("GOUER_ALLOWED_CHATS=-100900001", "GOUER_ALLOWED_CHATS=")
        content = content.replace("GOUER_ALLOWED_USERS=900000001", "GOUER_ALLOWED_USERS=")
        self.source.write_text(content)
        fresh = self.root / "managed"
        prepare(self.source, fresh, str(self.root / "remote"), self.revision)
        deployment = fresh / "deployment.env"
        deployment.write_text(deployment.read_text().replace(str(self.root / "remote/config"), str(fresh)))
        state = validate(fresh)
        self.assertEqual((state["mode"], state["access"], state["chat_count"]), ("standby", "managed", 0))


if __name__ == "__main__":
    unittest.main()
