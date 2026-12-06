"""Functional checks for deploy/app-env.py: one app.env setting changed from
the Mac, values never on a command line, backups, validation and rollback."""
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest

DEPLOY = Path(__file__).resolve().parents[2] / "deploy"
TOOL = DEPLOY / "app-env.py"
sys.path.insert(0, str(DEPLOY))
from prepare import InvalidConfiguration, prepare  # noqa: E402
from validate import validate  # noqa: E402

REVISION = "b" * 40
STAGED = "c" * 40


class AppEnv(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp(prefix="gouer-app-env-test-")).resolve()
        source = self.root / "source.env"
        source.write_text("GOUER_MODE=standby\nGOUER_ACCESS=restricted\n"
                          "GOUER_ALLOWED_CHATS=-100900001\nGOUER_ALLOWED_USERS=900000001\n"
                          "BOT_TOKEN=900000001:" + "A" * 30 + "\n")
        source.chmod(0o600)
        self.config = self.root / "config"
        prepare(source, self.config, str(self.root), REVISION)
        self.app = self.config / "app.env"
        release = self.root / "releases" / REVISION / "deploy"
        release.mkdir(parents=True)
        for name in ("validate.py", "prepare.py"):
            shutil.copy(DEPLOY / name, release / name)
        self.validator = release / "validate.py"
        self.logs = self.root / "logs"
        self.logs.mkdir(mode=0o700)
        # Staged against the running image (pending), and an older leftover
        # staged against an image replaced since (ignored).
        (self.logs / f"a8b-{STAGED}-before.json").write_text(
            json.dumps({"app": {"image": f"gouer-rust:{REVISION}"}}))
        (self.logs / f"trc20-{'e' * 40}-before.json").write_text(
            json.dumps({"app": {"image": f"gouer-rust:{'f' * 40}"}}))

    def tearDown(self):
        shutil.rmtree(self.root)

    def run_tool(self, *arguments, value=None, env=None):
        environment = dict(os.environ)
        environment["GOUER_APP_ENV_TRANSPORT"] = "local"
        environment.update(env or {})
        return subprocess.run([sys.executable, str(TOOL), *arguments, "--root", str(self.root), "--yes"],
                              input=(value + "\n") if value is not None else "", capture_output=True,
                              text=True, timeout=60, env=environment)

    def settings(self):
        return [line.partition("=")[0] for line in self.app.read_text().splitlines() if "=" in line]

    def test_set_normalizes_backs_up_validates_and_sets_the_stage_snapshot_aside(self):
        before = self.app.read_bytes()
        result = self.run_tool("set", "GOUER_OWNER_USERS", value=" 1000000001, 123456789 ")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("GOUER_OWNER_USERS=1000000001,123456789\n", self.app.read_text())
        self.assertEqual(stat.S_IMODE(self.app.stat().st_mode), 0o600)
        self.assertIn("設定檢查通過", result.stdout)
        backups = list((self.root / "env-backups").iterdir())
        self.assertEqual(len(backups), 1)
        self.assertEqual(backups[0].read_bytes(), before)
        self.assertEqual(stat.S_IMODE(backups[0].stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE((self.root / "env-backups").stat().st_mode), 0o700)
        # The staged-but-not-upgraded snapshot is kept under a new name.
        self.assertFalse((self.logs / f"a8b-{STAGED}-before.json").exists())
        self.assertEqual(len(list(self.logs.glob(f"a8b-{STAGED}-before.superseded-*.json"))), 1)
        self.assertTrue((self.logs / f"trc20-{'e' * 40}-before.json").exists())
        self.assertNotIn("eeeeeee", result.stdout)
        # Setting it again to the same value changes nothing; replacing keeps one line.
        again = self.run_tool("set", "GOUER_OWNER_USERS", value="1000000001,123456789")
        self.assertIn("沒有修改", again.stdout)
        self.run_tool("set", "GOUER_OWNER_USERS", value="1000000001")
        self.assertEqual(self.settings().count("GOUER_OWNER_USERS"), 1)
        self.assertIn("GOUER_OWNER_USERS=1000000001\n", self.app.read_text())

    def test_the_principal_and_the_engineers_are_lists_of_people_as_the_owners_are(self):
        # 人群權限分組 (10-10): 原委者 and 工程師, named beside the owners.
        for key in ("GOUER_PRINCIPAL_USERS", "GOUER_ENGINEER_USERS"):
            result = self.run_tool("set", key, value=" 1000000001, 123456789 ")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn(key + "=1000000001,123456789\n", self.app.read_text())
            before = self.app.read_bytes()
            for value, reason in [("abc", "數字編號"), ("1,1", "重複")]:
                refused = self.run_tool("set", key, value=value)
                self.assertNotEqual(refused.returncode, 0, key + " " + value)
                self.assertIn(reason, refused.stdout, key + " " + value)
            self.assertEqual(self.app.read_bytes(), before)
        listed = self.run_tool("list")
        for word in ("原委者", "工程師"):
            self.assertIn(word, listed.stdout)

    def test_watchdog_tuning_within_range_is_written(self):
        for key, value in [("GOUER_STALL_SECONDS", "600"), ("GOUER_READY_MAX_BACKLOG", "0"),
                           ("GOUER_READY_MAX_BACKLOG_AGE", "86400")]:
            result = self.run_tool("set", key, value=value)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn(f"{key}={value}\n", self.app.read_text())

    def test_button_color_is_one_of_telegrams_three_or_off(self):
        # 客製-20261016-1911: every button's color (unset is green).
        for value in ("success", "primary", "danger", "off"):
            result = self.run_tool("set", "GOUER_BUTTON_STYLE", value=value)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn(f"GOUER_BUTTON_STYLE={value}\n", self.app.read_text())
        listed = self.run_tool("list")
        self.assertIn("GOUER_BUTTON_STYLE", listed.stdout)
        before = self.app.read_bytes()
        for value in ("green", "#5d894d", "SUCCESS"):
            result = self.run_tool("set", "GOUER_BUTTON_STYLE", value=value)
            self.assertNotEqual(result.returncode, 0, value)
            self.assertIn("success（綠）", result.stdout, value)
        self.assertEqual(self.app.read_bytes(), before)

    def test_lookup_service_addresses_are_written(self):
        for key, value in [("QUOTE_API_BASE", "https://www.okx.com"),
                           ("TON_API_BASE", "http://127.0.0.1:9000/toncenter"),
                           ("TRON_API_BASE", "https://api.trongrid.io")]:
            result = self.run_tool("set", key, value=value)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn(f"{key}={value}\n", self.app.read_text())

    def test_webapp_settings_are_known_and_written_listener_first(self):
        # 入群驗證 WebApp (步驟 9): the listener, then the public address, then
        # the optional short name; each passes the host's check.
        for key, value in [("WEBAPP_BIND", "127.0.0.1:18788"),
                           ("WEBAPP_URL", "https://verify.example.com/gouer"),
                           ("WEBAPP_SHORT_NAME", "verify")]:
            result = self.run_tool("set", key, value=value)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn(f"{key}={value}\n", self.app.read_text())
            self.assertIn("設定檢查通過", result.stdout)
        listed = self.run_tool("list")
        for key in ("WEBAPP_BIND", "WEBAPP_URL", "WEBAPP_SHORT_NAME"):
            self.assertIn(key, listed.stdout)
        self.assertIn("反向代理或 Cloudflare Tunnel", listed.stdout)
        # The listener goes only after the address that needs it.
        refused = self.run_tool("unset", "WEBAPP_BIND")
        self.assertEqual(refused.returncode, 1)
        self.assertIn("已還原成修改前", refused.stdout)
        self.assertIn("WEBAPP_BIND", self.settings())

    def test_a_webapp_address_without_its_listener_is_rolled_back(self):
        before = self.app.read_bytes()
        result = self.run_tool("set", "WEBAPP_URL", value="https://verify.example.com")
        self.assertEqual(result.returncode, 1)
        self.assertIn("已還原成修改前", result.stdout)
        self.assertIn("WebApp address requires its host-local listener.", result.stdout)
        self.assertEqual(self.app.read_bytes(), before)

    def test_validate_checks_webapp_settings_only_when_set(self):
        self.assertTrue(validate(self.config)["valid"])
        base = self.app.read_text()
        for lines, fine in [
            ("WEBAPP_BIND=127.0.0.1:18788\n", True),
            ("WEBAPP_BIND=127.0.0.1:18788\nWEBAPP_URL=https://verify.example.com\n", True),
            ("WEBAPP_BIND=127.0.0.1:18788\nWEBAPP_URL=https://verify.example.com\nWEBAPP_SHORT_NAME=verify\n", True),
            ("WEBAPP_URL=https://verify.example.com\n", False),
            ("WEBAPP_BIND=127.0.0.1:18788\nWEBAPP_URL=http://verify.example.com\n", False),
            ("WEBAPP_BIND=127.0.0.1:18788\nWEBAPP_URL=https://verify.example.com/?x=1\n", False),
            # The path becomes the page's route: plain segments only (審查 09-29).
            ("WEBAPP_BIND=127.0.0.1:18788\nWEBAPP_URL=https://verify.example.com/gouer/\n", True),
            ("WEBAPP_BIND=127.0.0.1:18788\nWEBAPP_URL=https://verify.example.com/:v\n", False),
            ("WEBAPP_BIND=127.0.0.1:18788\nWEBAPP_URL=https://verify.example.com/gouer/*x\n", False),
            ("WEBAPP_BIND=0.0.0.0:18788\n", False),
            ("WEBAPP_BIND=127.0.0.1:18787\n", False),
            ("WEBAPP_BIND=127.0.0.1:99999\n", False),
            ("WEBAPP_SHORT_NAME=no-dash\n", False),
        ]:
            self.app.write_text(base + lines)
            if fine:
                self.assertTrue(validate(self.config)["valid"], lines)
            else:
                with self.assertRaises(InvalidConfiguration, msg=lines):
                    validate(self.config)
        self.app.write_text(base)

    def test_dashboard_settings_are_known_and_written_listener_first(self):
        # 網頁後台 (10-20): the listener, then the public address, then the
        # optional login widget and session length; each passes the host's check.
        for key, value in [("DASHBOARD_BIND", "127.0.0.1:18789"),
                           ("DASHBOARD_URL", "https://dashboard.example.com"),
                           ("DASHBOARD_LOGIN_WIDGET", "off"),
                           ("DASHBOARD_SESSION_DAYS", "14")]:
            result = self.run_tool("set", key, value=value)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn(f"{key}={value}\n", self.app.read_text())
            self.assertIn("設定檢查通過", result.stdout)
        listed = self.run_tool("list")
        for key in ("DASHBOARD_BIND", "DASHBOARD_URL", "DASHBOARD_LOGIN_WIDGET", "DASHBOARD_SESSION_DAYS"):
            self.assertIn(key, listed.stdout)
        self.assertIn("@BotFather 用 /setdomain", listed.stdout)
        refused = self.run_tool("unset", "DASHBOARD_BIND")
        self.assertEqual(refused.returncode, 1)
        self.assertIn("已還原成修改前", refused.stdout)
        for key, value in [("DASHBOARD_URL", "https://dashboard.example.com/admin"),
                           ("DASHBOARD_BIND", "127.0.0.1:18787"),
                           ("DASHBOARD_LOGIN_WIDGET", "maybe"),
                           ("DASHBOARD_SESSION_DAYS", "31")]:
            result = self.run_tool("set", key, value=value)
            self.assertNotEqual(result.returncode, 0, value)

    def test_validate_checks_dashboard_settings_only_when_set(self):
        self.assertTrue(validate(self.config)["valid"])
        base = self.app.read_text()
        for lines, fine in [
            ("DASHBOARD_BIND=127.0.0.1:18789\n", True),
            ("DASHBOARD_BIND=127.0.0.1:18789\nDASHBOARD_URL=https://dashboard.example.com\n", True),
            ("DASHBOARD_BIND=127.0.0.1:18789\nDASHBOARD_URL=https://dashboard.example.com/\nDASHBOARD_LOGIN_WIDGET=on\nDASHBOARD_SESSION_DAYS=30\n", True),
            ("DASHBOARD_URL=https://dashboard.example.com\n", False),
            ("DASHBOARD_BIND=127.0.0.1:18789\nDASHBOARD_URL=http://dashboard.example.com\n", False),
            ("DASHBOARD_BIND=127.0.0.1:18789\nDASHBOARD_URL=https://dashboard.example.com/admin\n", False),
            ("DASHBOARD_BIND=0.0.0.0:18789\n", False),
            ("DASHBOARD_BIND=127.0.0.1:18787\n", False),
            ("DASHBOARD_BIND=127.0.0.1:18788\nWEBAPP_BIND=127.0.0.1:18788\n", False),
            ("DASHBOARD_LOGIN_WIDGET=yes\n", False),
            ("DASHBOARD_SESSION_DAYS=0\n", False),
            ("DASHBOARD_SESSION_DAYS=31\n", False),
        ]:
            self.app.write_text(base + lines)
            if fine:
                self.assertTrue(validate(self.config)["valid"], lines)
            else:
                with self.assertRaises(InvalidConfiguration, msg=lines):
                    validate(self.config)
        self.app.write_text(base)

    def test_values_are_never_printed_and_unset_removes(self):
        token = "900000001:" + "B" * 30
        result = self.run_tool("set", "BOT_TOKEN", value=token)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertNotIn(token, result.stdout + result.stderr)
        self.assertIn(f"BOT_TOKEN={token}\n", self.app.read_text())
        listed = self.run_tool("list")
        self.assertNotIn(token, listed.stdout)
        self.assertIn("BOT_TOKEN", listed.stdout)
        self.run_tool("set", "GOUER_PREMIUM_EMOJI", value="off")
        removed = self.run_tool("unset", "GOUER_PREMIUM_EMOJI")
        self.assertIn("已移除", removed.stdout)
        self.assertNotIn("GOUER_PREMIUM_EMOJI", self.settings())
        missing = self.run_tool("unset", "GOUER_PREMIUM_EMOJI")
        self.assertIn("本來就沒有設定", missing.stdout)

    def test_a_failed_check_restores_the_previous_file(self):
        before = self.app.read_bytes()
        self.validator.write_text("import sys\nprint('Invalid bot credential.', file=sys.stderr)\nsys.exit(1)\n")
        result = self.run_tool("set", "GOUER_OWNER_USERS", value="1000000001")
        self.assertEqual(result.returncode, 1)
        self.assertIn("已還原成修改前", result.stdout)
        self.assertIn("Invalid bot credential.", result.stdout)
        self.assertEqual(self.app.read_bytes(), before)

    def test_managed_settings_and_bad_values_are_refused_before_anything_is_sent(self):
        before = self.app.read_bytes()
        for key, value, reason in [
            ("DATABASE_URL", "postgres://x", "部署流程管理"),
            ("GOUER_OWNER_USERS", "abc", "數字編號"),
            ("GOUER_OWNER_USERS", "1,1", "重複"),
            ("TRC20_RECEIVE_ADDRESS", "0x1234", "T 開頭"),
            ("CLONE_PRICES_USDT", "1=10,1=12", "重複"),
            ("CLONE_PRICES_USDT", "month=10", "月數=USDT"),
            # A clone lasts months × 30 days and a product at most 366 days.
            ("CLONE_PRICES_USDT", "24=150", "1～12"),
            ("CLONE_PRICES_USDT", "1=10,13=100", "1～12"),
            ("BOT_TOKEN", "not-a-token", "格式不對"),
            # Watchdog tuning outside what the application accepts (R73).
            ("GOUER_STALL_SECONDS", "5", "60～3600"),
            ("GOUER_STALL_SECONDS", "300s", "60～3600"),
            ("GOUER_READY_MAX_BACKLOG", "-1", "0～1000000"),
            ("GOUER_READY_MAX_BACKLOG_AGE", "90000", "0～86400"),
            # The lookup services' addresses (09-28).
            ("QUOTE_API_BASE", "ftp://www.okx.com", "http(s)://"),
            ("TON_API_BASE", "https://user:" + "secret@toncenter.com", "http(s)://"),
            ("TRON_API_BASE", "https://api.trongrid.io/?x=1", "http(s)://"),
            # 入群驗證 WebApp (步驟 9): https only, host-local, not 18787.
            ("WEBAPP_URL", "http://verify.example.com", "https://"),
            ("WEBAPP_URL", "https://user:pw@verify.example.com", "https://"),
            ("WEBAPP_URL", "https://verify.example.com/#x", "https://"),
            ("WEBAPP_URL", "https://verify.example.com/:v", "路徑只能用英數字"),
            ("WEBAPP_URL", "https://verify.example.com/a%20b", "路徑只能用英數字"),
            ("WEBAPP_BIND", "0.0.0.0:18788", "127.0.0.1"),
            ("WEBAPP_BIND", "18788", "127.0.0.1"),
            ("WEBAPP_BIND", "127.0.0.1:18787", "18787"),
            ("WEBAPP_SHORT_NAME", "no-dash", "3～30"),
            ("lowercase", "x", "大寫"),
        ]:
            result = self.run_tool("set", key, value=value)
            self.assertNotEqual(result.returncode, 0, key)
            self.assertIn(reason, result.stdout, key)
        self.assertEqual(self.app.read_bytes(), before)
        self.assertFalse((self.root / "env-backups").exists())

    def test_the_value_goes_over_ssh_standard_input_not_the_command_line(self):
        bin_dir = self.root / "bin"
        bin_dir.mkdir()
        record = self.root / "ssh-call.json"
        fake = bin_dir / "ssh"
        # Records what ssh would receive; then runs the host side here.
        fake.write_text("#!/usr/bin/env python3\n"
                        "import json, subprocess, sys\n"
                        "data = sys.stdin.read()\n"
                        f"open({str(record)!r}, 'a').write(json.dumps({{'argv': sys.argv[1:], 'stdin': data}}) + '\\n')\n"
                        "remote = sys.argv[2]\n"
                        "sys.exit(subprocess.run(['/bin/sh', '-c', remote.replace('python3', sys.executable, 1)],"
                        " input=data, text=True).returncode)\n")
        fake.chmod(0o700)
        environment = {"PATH": f"{bin_dir}:{os.environ['PATH']}", "GOUER_APP_ENV_TRANSPORT": "ssh",
                       "GOUER_SSH_HOST": "gouer-host"}
        result = self.run_tool("set", "GOUER_OWNER_USERS", value="1000000001", env=environment)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        calls = [json.loads(line) for line in record.read_text().splitlines()]
        # The change, then setting the stale stage snapshot aside.
        self.assertEqual([c["argv"][0] for c in calls], ["gouer-host", "gouer-host"])
        for call in calls:
            self.assertNotIn("1000000001", " ".join(call["argv"]))
        self.assertIn("1000000001", calls[0]["stdin"])
        self.assertIn("GOUER_OWNER_USERS=1000000001\n", self.app.read_text())


if __name__ == "__main__":
    unittest.main()
