"""The lookup service's login asks for the API application's two values until
both are usable, and saves nothing before that (10-02: Enter at the hidden
api_hash prompt with nothing pasted saved a blank value, the login failed, and
the next login reused the blank value without asking)."""
import builtins
import getpass
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import stat
import tempfile
import unittest
from contextlib import redirect_stdout

SOURCE = Path(__file__).resolve().parents[2] / "deploy" / "identity-service" / "identity.py"
HASH = "0123456789abcdef0123456789abcdef"


class IdentityConfig(unittest.TestCase):
    def setUp(self):
        self.data = Path(tempfile.mkdtemp(prefix="gouer-identity-test-"))
        self.previous = os.environ.get("IDENTITY_DATA")
        os.environ["IDENTITY_DATA"] = str(self.data)
        spec = importlib.util.spec_from_file_location("identity_under_test", SOURCE)
        self.module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.module)
        self.input, self.getpass = builtins.input, getpass.getpass

    def tearDown(self):
        builtins.input, getpass.getpass = self.input, self.getpass
        if self.previous is None:
            os.environ.pop("IDENTITY_DATA", None)
        else:
            os.environ["IDENTITY_DATA"] = self.previous
        shutil.rmtree(self.data)

    def answers(self, typed, hidden):
        typed, hidden = iter(typed), iter(hidden)
        builtins.input = lambda prompt="": next(typed)
        getpass.getpass = lambda prompt="": next(hidden)
        return typed, hidden

    def login(self):
        with redirect_stdout(io.StringIO()) as said:
            config = self.module.load_config(ask=True)
        return config, said.getvalue()

    def test_blank_or_mistyped_values_are_asked_again_and_nothing_is_saved_meanwhile(self):
        typed, hidden = self.answers(["", "abc", " 123456 "], ["", "too-short", HASH.upper(), " " + HASH + " "])
        config, said = self.login()
        self.assertEqual(config, {"api_id": 123456, "api_hash": HASH})
        self.assertEqual(json.loads((self.data / "config.json").read_text()), config)
        self.assertEqual(stat.S_IMODE((self.data / "config.json").stat().st_mode), 0o600)
        self.assertEqual(said.count("api_id 是一串數字"), 2)
        self.assertEqual(said.count("請重新貼上"), 3)
        self.assertIn("剛才收到 0 個字", said)
        self.assertNotIn(HASH, said)
        # Every answer was used: nothing was read beyond the valid ones.
        self.assertEqual(list(typed), [])
        self.assertEqual(list(hidden), [])

    def test_a_blank_value_saved_earlier_is_not_reused(self):
        (self.data / "config.json").write_text(json.dumps({"api_id": 123456, "api_hash": ""}))
        with self.assertRaises(SystemExit) as stopped:
            self.module.load_config(ask=False)
        self.assertIn("不完整", str(stopped.exception))
        self.answers(["123456"], [HASH])
        config, _ = self.login()
        self.assertEqual(config["api_hash"], HASH)
        self.assertEqual(json.loads((self.data / "config.json").read_text()), config)

    def test_usable_values_are_kept_and_not_asked_again(self):
        saved = {"api_id": 123456, "api_hash": HASH}
        (self.data / "config.json").write_text(json.dumps(saved))
        self.answers([], [])  # any prompt would raise StopIteration
        self.assertEqual(self.module.load_config(ask=True), saved)
        self.assertEqual(self.module.load_config(ask=False), saved)

    def test_nothing_saved_yet_and_not_logging_in_says_to_log_in(self):
        with self.assertRaises(SystemExit) as stopped:
            self.module.load_config(ask=False)
        self.assertIn("先執行 login", str(stopped.exception))
        self.assertFalse((self.data / "config.json").exists())


if __name__ == "__main__":
    unittest.main()
