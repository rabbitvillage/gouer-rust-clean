"""Functional checks for restricted mode changes and operational commands."""
import fcntl
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest

DEPLOY = Path(__file__).resolve().parents[2] / "deploy"
sys.path.insert(0, str(DEPLOY))
from mode import change_mode  # noqa: E402
from prepare import InvalidConfiguration, prepare, read_env  # noqa: E402


class RestrictedMode(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp(prefix="gouer-mode-test-")).resolve()
        source = self.root / "source.env"
        source.write_text("GOUER_MODE=standby\nGOUER_ACCESS=restricted\n"
                          "GOUER_ALLOWED_CHATS=-100900001\nGOUER_ALLOWED_USERS=900000001\n"
                          "BOT_TOKEN=900000001:" + "A" * 30 + "\n"
                          "IDENTITY_API_BASE=https://identity.example.org\n"
                          "IDENTITY_API_TOKEN='literal-$VALUE#retained'\n")
        source.chmod(0o600)
        self.config = self.root / "config"
        self.revision = "a" * 40
        prepare(source, self.config, str(self.root), self.revision)
        self.app = self.config / "app.env"
        self.original = self.app.read_bytes()
        self.calls = self.root / "compose-calls.jsonl"
        self.fake = self.root / "compose"
        # This executable records actual wrapper arguments and ambient settings;
        # it does not invoke Docker, open network connections or load credentials.
        self.fake.write_text("#!/usr/bin/env python3\n"
                             "import json, os, sys\n"
                             f"with open({str(self.calls)!r}, 'a') as out:\n"
                             "    out.write(json.dumps({'args':sys.argv[1:], 'environment':"
                             "{k:os.environ.get(k) for k in ['DOCKER_HOST','DOCKER_CONTEXT',"
                             "'GOUER_IMAGE','GOUER_CONFIG_DIR','COMPOSE_FILE','COMPOSE_ENV_FILES',"
                             "'COMPOSE_PROFILES','COMPOSE_DISABLE_ENV_FILE']}})+'\\n')\n"
                             "if 'pg_dump' in ' '.join(sys.argv):\n"
                             "    sys.stdout.buffer.write(b'PGDMP-synthetic-backup')\n")
        self.fake.chmod(0o700)

    def switch(self, expected="standby", target="polling"):
        return change_mode(self.config, expected, target, self.revision)

    def command(self, arguments, **kwargs):
        return subprocess.run(arguments, capture_output=True, text=True, timeout=20, **kwargs)

    def records(self):
        return [json.loads(line) for line in self.calls.read_text().splitlines()]

    def test_roundtrip_retains_literals_other_settings_and_private_previous_files(self):
        protected = {name: (self.config / name).read_bytes()
                     for name in ("postgres.env", "deployment.env")}
        result = self.switch()
        self.assertTrue(result["changed"])
        self.assertTrue(result["container_restart_required"])
        self.assertEqual((self.config / result["previous_file"]).read_bytes(), self.original)
        self.assertEqual(self.app.read_bytes(), self.original.replace(b"GOUER_MODE=standby", b"GOUER_MODE=polling"))
        self.assertEqual(read_env(self.app, raw=True)["IDENTITY_API_TOKEN"], "literal-$VALUE#retained")
        second = self.switch("polling", "standby")
        self.assertNotEqual(result["previous_file"], second["previous_file"])
        self.assertEqual(self.app.read_bytes(), self.original)
        for name, content in protected.items():
            self.assertEqual((self.config / name).read_bytes(), content)
        for name in (result["previous_file"], second["previous_file"], "app.env", ".mode.lock"):
            self.assertEqual(stat.S_IMODE((self.config / name).stat().st_mode), 0o600)

    def test_unchanged_mode_creates_no_backups_or_runtime_actions(self):
        result = self.switch("standby", "standby")
        self.assertFalse(result["changed"])
        self.assertEqual(list(self.config.glob("mode-*.env")), [])
        self.assertFalse(self.calls.exists())
        self.assertEqual(self.app.read_bytes(), self.original)

    def test_stale_revision_or_mode_cannot_replace_configuration(self):
        for expected, revision in (("polling", self.revision), ("standby", "b" * 40)):
            with self.subTest(expected=expected, revision=revision):
                with self.assertRaises(InvalidConfiguration):
                    change_mode(self.config, expected, "polling", revision)
                self.assertEqual(self.app.read_bytes(), self.original)
                self.assertEqual(list(self.config.glob("mode-*.env")), [])

    def test_invalid_scope_and_private_file_permissions_fail_before_replacement(self):
        for old, new in ((b"GOUER_ACCESS=restricted", b"GOUER_ACCESS=all"),
                         (b"GOUER_ALLOWED_CHATS=-100900001", b"GOUER_ALLOWED_CHATS="),
                         (b"GOUER_ALLOWED_USERS=900000001", b"GOUER_ALLOWED_USERS=")):
            with self.subTest(new=new):
                current = self.original.replace(old, new)
                self.app.write_bytes(current)
                with self.assertRaises(InvalidConfiguration):
                    self.switch()
                self.assertEqual(self.app.read_bytes(), current)
        self.app.write_bytes(self.original)
        self.app.chmod(0o644)
        with self.assertRaises(InvalidConfiguration):
            self.switch()
        self.assertEqual(list(self.config.glob("mode-*.env")), [])

    def test_concurrent_mode_change_is_rejected_and_does_not_touch_app(self):
        path = self.config / ".mode.lock"
        with path.open("x+b") as lock:
            path.chmod(0o600)
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with self.assertRaisesRegex(InvalidConfiguration, "in progress"):
                self.switch()
            self.assertEqual(self.app.read_bytes(), self.original)
        self.assertTrue(self.switch()["changed"])

    def test_linked_lock_cannot_modify_the_target(self):
        target = self.root / "unrelated"
        target.write_bytes(b"unrelated")
        (self.config / ".mode.lock").symlink_to(target)
        with self.assertRaises(OSError):
            self.switch()
        self.assertEqual(target.read_bytes(), b"unrelated")
        self.assertEqual(self.app.read_bytes(), self.original)

    def test_validator_and_wrapper_require_explicit_polling_mode(self):
        self.switch()
        base = [sys.executable, str(DEPLOY / "validate.py"), "--config-dir", str(self.config)]
        self.assertNotEqual(self.command(base).returncode, 0)
        for mode in ("polling", "current"):
            result = self.command(base + ["--mode", mode])
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)["mode"], "polling")
        wrapper = ["bash", str(DEPLOY / "compose.sh")]
        operands = [str(self.fake), str(self.config), "ps"]
        self.assertNotEqual(self.command(wrapper + operands).returncode, 0)
        self.assertFalse(self.calls.exists())
        env = os.environ.copy() | {"DOCKER_HOST": "tcp://unrelated.invalid", "DOCKER_CONTEXT": "elsewhere",
                                   "GOUER_IMAGE": "unrelated", "GOUER_CONFIG_DIR": "/unrelated",
                                   "COMPOSE_FILE": "/unrelated", "COMPOSE_ENV_FILES": "/unrelated",
                                   "COMPOSE_PROFILES": "all"}
        result = self.command(wrapper + ["--mode", "polling"] + operands, env=env)
        self.assertEqual(result.returncode, 0, result.stderr)
        call = self.records()[0]
        self.assertEqual(call["args"], ["--project-name", "gouer-rust", "--env-file",
                                        str(self.config / "deployment.env"), "--file",
                                        str(DEPLOY / "compose.yaml"), "ps"])
        self.assertEqual(call["environment"]["DOCKER_HOST"], "unix:///var/run/docker.sock")
        self.assertEqual(call["environment"]["COMPOSE_DISABLE_ENV_FILE"], "true")
        for key in ("DOCKER_CONTEXT", "GOUER_IMAGE", "GOUER_CONFIG_DIR", "COMPOSE_FILE",
                    "COMPOSE_ENV_FILES", "COMPOSE_PROFILES"):
            self.assertIsNone(call["environment"][key])

    def test_backup_works_in_both_modes_without_starting_or_reconfiguring_services(self):
        for mode in ("standby", "polling"):
            if mode == "polling":
                self.switch()
            before = self.app.read_bytes()
            out = self.root / ("backups-" + mode)
            result = self.command([sys.executable, str(DEPLOY / "backup.py"),
                                   "--compose-bin", str(self.fake), "--config-dir", str(self.config),
                                   "--output-dir", str(out)])
            self.assertEqual(result.returncode, 0, result.stderr)
            manifest = json.loads(result.stdout)
            self.assertTrue(manifest["archive_verified"])
            self.assertFalse(manifest["restore_verified"])
            self.assertEqual((out / manifest["file"]).read_bytes(), b"PGDMP-synthetic-backup")
            self.assertEqual(stat.S_IMODE((out / manifest["file"]).stat().st_mode), 0o600)
            self.assertEqual(self.app.read_bytes(), before)
        calls = self.records()
        self.assertEqual(len(calls), 4)
        for call in calls:
            self.assertEqual(call["args"][6:11], ["exec", "-T", "--user", "postgres", "db"])
            self.assertNotIn("up", call["args"])
            self.assertNotIn("restart", call["args"])

    def test_failed_mode_command_does_not_print_private_values(self):
        self.app.write_bytes(self.original.replace(b"GOUER_ACCESS=restricted", b"GOUER_ACCESS=all"))
        result = self.command([sys.executable, str(DEPLOY / "mode.py"), "--config-dir", str(self.config),
                               "--expected-mode", "standby", "--to", "polling", "--revision", self.revision])
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        for value in read_env(self.app, raw=True).values():
            if len(value) > 25:
                self.assertNotIn(value, result.stderr)


if __name__ == "__main__":
    unittest.main()
