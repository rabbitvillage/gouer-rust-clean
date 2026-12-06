"""Functional checks for deploy/migration.py: the whole environment packed
into one private folder, a new deployment installed from it for a new owner
and a new bot, the owner changed on a running deployment, and that undone.
Docker, Compose and Telegram are stand-ins; the private settings, the release
tools (validate.py, mode.py, backup.py, compose.sh) and the files are real."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
import threading
import unittest

DEPLOY = Path(__file__).resolve().parents[2] / "deploy"
TOOL = DEPLOY / "migration.py"
sys.path.insert(0, str(DEPLOY))
from prepare import prepare, read_env  # noqa: E402

REVISION = "d" * 40
OLD_TOKEN = "900000001:" + "A" * 30
NEW_TOKEN = "900000002:" + "B" * 30
OLD_ADDRESS = "T" + "9" * 33
AI_ROW = {"tenant": "main", "module": "ai_service", "body": '{"base":"https://ai.example","key":"sealed$$x"}',
          "revision": 4}

FAKE_DOCKER = r'''#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
state_path = os.environ["FAKE_STATE"]
state = json.load(open(state_path))
data = b"" if sys.stdin.isatty() or args[:1] not in (["exec"], ["load"]) else sys.stdin.buffer.read()
with open(os.environ["FAKE_LOG"], "a") as log:
    log.write(json.dumps({"tool": "docker", "args": args, "stdin": data.decode("utf-8", "replace")[:4000]}) + "\n")
def save():
    json.dump(state, open(state_path, "w"))
if args[0] == "info":
    print("x86_64")
elif args[:2] == ["image", "inspect"]:
    sys.exit(0 if args[-1] in state["images"] else 1)
elif args[0] == "save":
    sys.stdout.buffer.write(b"IMAGE:" + args[1].encode())
elif args[0] == "load":
    state["images"].append(data.decode().split("IMAGE:", 1)[1]); save()
elif args[0] == "ps":
    print("\n".join(state["containers"]))
elif args[0] == "volume":
    pass
elif args[0] == "inspect":
    name = args[-1]
    if name not in state["running"]:
        sys.exit(1)
    print("true" if state["running"][name] else "false")
elif args[0] == "exec":
    command = args[-1]
    if "pg_restore" in command:
        state["restored"] = len(data); save()
    else:
        text = data.decode()
        tag = text.split("\n", 1)[0]
        if tag == "-- gouer:version": print("32")
        elif tag == "-- gouer:tables": print("70")
        elif tag == "-- gouer:kept-export": print(json.dumps(state["kept"]))
        elif tag == "-- gouer:wipe": state["wiped"] = True; save()
        elif tag == "-- gouer:leftover": print(state.get("leftover", 0))
        elif tag == "-- gouer:kept-import": state["imported"] = text; save()
        else: sys.exit(3)
elif args[0] == "run":
    state["running"]["gouer-rust-identity"] = True; save()
else:
    sys.exit(4)
'''

FAKE_COMPOSE = r'''#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
state_path = os.environ["FAKE_STATE"]
state = json.load(open(state_path))
with open(os.environ["FAKE_LOG"], "a") as log:
    log.write(json.dumps({"tool": "compose", "args": args}) + "\n")
if "exec" in args:
    if "pg_dump" in args[-1]:
        sys.stdout.buffer.write(b"PGDMP-stand-in")
elif "stop" in args:
    if state.get("stop_fails"):
        sys.exit(1)
    state["running"]["gouer-rust-app-1"] = False
elif "up" in args:
    state["running"]["gouer-rust-db-1" if args[-1] == "db" else "gouer-rust-app-1"] = True
elif "run" in args:
    state["migrated"] = True
json.dump(state, open(state_path, "w"))
'''


class Telegram(BaseHTTPRequestHandler):
    bots = {NEW_TOKEN: {"id": 900000002, "is_bot": True, "username": "new_owner_bot"}}
    webhook = ""

    def do_GET(self):
        if self.path in ("/readyz", "/"):
            return self.answer(200, {"ready": True})
        _, bot, method = self.path.split("/")
        token = bot[3:]
        if token not in self.bots:
            return self.answer(401, {"ok": False})
        result = self.bots[token] if method == "getMe" else {"url": self.webhook}
        self.answer(200, {"ok": True, "result": result})

    def answer(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_):
        pass


class Migration(unittest.TestCase):
    def setUp(self):
        self.base = Path(tempfile.mkdtemp(prefix="gouer-migration-test-")).resolve()
        self.root = self.base / "old"
        self.root.mkdir(mode=0o700)
        source = self.base / "source.env"
        source.write_text("GOUER_MODE=standby\nGOUER_ACCESS=managed\nGOUER_ALLOWED_CHATS=\n"
                          "GOUER_ALLOWED_USERS=\nBOT_TOKEN=" + OLD_TOKEN + "\n")
        source.chmod(0o600)
        self.config = self.root / "config"
        prepare(source, self.config, str(self.root), REVISION)
        self.app = self.config / "app.env"
        with self.app.open("a") as out:
            out.write("GOUER_OWNER_USERS=900000009\nTRC20_RECEIVE_ADDRESS=" + OLD_ADDRESS + "\n"
                      # 人群權限分組 (10-10): the people named beside the owners.
                      "GOUER_PRINCIPAL_USERS=900000009\nGOUER_ENGINEER_USERS=900000010\n"
                      "IDENTITY_API_BASE=http://127.0.0.1:18790\n")
        self.app.write_text(self.app.read_text().replace("GOUER_MODE=standby", "GOUER_MODE=polling")
                            .replace("IDENTITY_API_BASE=\n", ""))
        release = self.root / "releases" / REVISION
        (release / "deploy").mkdir(parents=True)
        for name in ("validate.py", "prepare.py", "backup.py", "mode.py", "compose.sh"):
            shutil.copy(DEPLOY / name, release / "deploy" / name)
        (release / "REVISION").write_text(REVISION + "\n")
        tools = self.root / "bin"
        tools.mkdir(mode=0o700)
        (tools / "docker-compose-v5.5.1").write_text(FAKE_COMPOSE)
        (tools / "docker-compose-v5.5.1").chmod(0o700)
        for name in ("backups", "logs"):
            (self.root / name).mkdir(mode=0o700)
        service = self.root / "identity-service"
        (service / "data").mkdir(parents=True, mode=0o700)
        (service / "identity.py").write_text("# lookup service\n")
        (service / "Dockerfile").write_text("FROM scratch\n")
        (service / "data" / "config.json").write_text('{"api_id":1,"api_hash":"h"}')
        session = sqlite3.connect(service / "data" / "identity.session")
        session.execute("CREATE TABLE sessions (auth_key TEXT)")
        session.execute("INSERT INTO sessions VALUES ('login-of-the-lookup-account')")
        session.commit()
        session.close()
        self.path = self.base / "path"
        self.path.mkdir()
        (self.path / "docker").write_text(FAKE_DOCKER)
        (self.path / "docker").chmod(0o700)
        self.state = self.base / "state.json"
        self.log = self.base / "calls.jsonl"
        self.log.write_text("")
        self.set_state({"images": ["gouer-rust:" + REVISION, "gouer-rust-identity:1"], "containers": [],
                        "running": {"gouer-rust-app-1": True, "gouer-rust-db-1": True}, "kept": [AI_ROW]})
        self.server = HTTPServer(("127.0.0.1", 0), Telegram)
        Telegram.webhook = ""
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        address = f"http://127.0.0.1:{self.server.server_port}"
        self.env = dict(os.environ, PATH=f"{self.path}:{os.environ['PATH']}", FAKE_STATE=str(self.state),
                        FAKE_LOG=str(self.log), GOUER_TELEGRAM_API_BASE=address,
                        GOUER_HEALTH_URL=address + "/readyz", GOUER_REGISTRY_URL=address + "/")

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        shutil.rmtree(self.base)

    def set_state(self, value):
        self.state.write_text(json.dumps(value))

    def get_state(self):
        return json.loads(self.state.read_text())

    def calls(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()]

    def tool(self, *arguments, typed=""):
        return subprocess.run([sys.executable, str(TOOL), *map(str, arguments)], input=typed, text=True,
                              capture_output=True, env=self.env, timeout=120)

    def assert_no_secret(self, result):
        settings = read_env(self.app, raw=True)
        for text in (result.stdout, result.stderr, self.log.read_text().replace("\\n", "\n")):
            for secret in (OLD_TOKEN, NEW_TOKEN, settings["ENCRYPTION_KEY"]):
                self.assertNotIn(secret, text)

    def pack(self):
        result = self.tool("pack", "--root", self.root)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        bundles = list((self.root / "migration").iterdir())
        self.assertEqual(len(bundles), 1)
        return bundles[0], result

    def test_pack_gathers_the_whole_environment_privately(self):
        bundle, result = self.pack()
        manifest = json.loads((bundle / "MANIFEST.json").read_text())
        self.assertEqual(manifest["revision"], REVISION)
        self.assertEqual((manifest["schema_version"], manifest["tables"]), (32, 70))
        self.assertEqual(manifest["kept_settings"], ["ai_service"])
        for name in ("release/gouer-" + REVISION + ".tar", "image/app.tar.gz", "image/identity.tar.gz",
                     "config/app.env", "config/postgres.env", "config/deployment.env", "db/ai-settings.json",
                     "identity-service/identity.py", "identity-service/data/config.json",
                     "identity-service/data/identity.session", "bin/docker-compose-v5.5.1", "migration.py",
                     "README.md", "db/" + manifest["backup"]):
            self.assertIn(name, manifest["files"], name)
        self.assertEqual((bundle / "config" / "app.env").read_bytes(), self.app.read_bytes())
        self.assertEqual(json.loads((bundle / "db" / "ai-settings.json").read_text()), [AI_ROW])
        copy = sqlite3.connect(bundle / "identity-service" / "data" / "identity.session")
        self.assertEqual(copy.execute("SELECT auth_key FROM sessions").fetchone()[0], "login-of-the-lookup-account")
        copy.close()
        for path in [bundle, bundle / "config", bundle / "db"]:
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o700)
        for name in ("config/app.env", "identity-service/data/identity.session", "db/ai-settings.json",
                     "image/app.tar.gz", "MANIFEST.json"):
            self.assertEqual(stat.S_IMODE((bundle / name).stat().st_mode), 0o600, name)
        self.assert_no_secret(result)
        # Nothing on the running deployment was stopped or changed.
        self.assertFalse([c for c in self.calls() if c["tool"] == "compose" and ({"stop", "up", "run"} & set(c["args"]))])
        self.assertTrue(self.get_state()["running"]["gouer-rust-app-1"])

    def test_install_is_a_new_deployment_for_the_new_owner(self):
        bundle, _ = self.pack()
        self.log.write_text("")
        state = self.get_state()
        state.update(images=[], running={})
        self.set_state(state)
        new = self.base / "new"
        result = self.tool("install", "--bundle", bundle, "--root", new,
                           typed="900000777\n" + NEW_TOKEN + "\nnew_owner_bot\n")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        old, app = read_env(self.app, raw=True), read_env(new / "config" / "app.env", raw=True)
        self.assertEqual(app["BOT_TOKEN"], NEW_TOKEN)
        self.assertEqual(app["GOUER_OWNER_USERS"], "900000777")
        self.assertEqual(app["GOUER_MODE"], "polling")
        self.assertNotIn("TRC20_RECEIVE_ADDRESS", app)
        # The AI key stays readable (same key, same tenant); the lookup service stays configured.
        for key in ("ENCRYPTION_KEY", "TENANT_ID", "IDENTITY_API_BASE", "GOUER_ACCESS"):
            self.assertEqual(app[key], old[key], key)
        # A new database gets its own passwords.
        self.assertNotEqual(app["DATABASE_URL"], old["DATABASE_URL"])
        postgres = read_env(new / "config" / "postgres.env", raw=True)
        self.assertIn(postgres["GOUER_DB_PASSWORD"], app["DATABASE_URL"])
        self.assertNotEqual(postgres["POSTGRES_PASSWORD"], read_env(self.config / "postgres.env", raw=True)["POSTGRES_PASSWORD"])
        deployment = read_env(new / "config" / "deployment.env", raw=True)
        self.assertEqual(deployment, {"GOUER_CONFIG_DIR": str(new / "config"), "GOUER_IMAGE": "gouer-rust:" + REVISION})
        state = self.get_state()
        self.assertIn("gouer-rust:" + REVISION, state["images"])
        self.assertTrue(state["migrated"])
        self.assertIn(json.dumps([AI_ROW], ensure_ascii=False), state["imported"])
        self.assertNotIn("restored", state)  # the old database is not brought over
        self.assertTrue(state["running"]["gouer-rust-app-1"])
        self.assertNotIn("gouer-rust-identity", state["running"])  # the lookup service waits for its own step
        order = [c["args"] for c in self.calls() if c["tool"] == "compose"]
        steps = [next(i for i, a in enumerate(order) if needle in a) for needle in ("db", "migrate")]
        serve = next(i for i, a in enumerate(order) if a[-1] == "app" and "up" in a)
        self.assertLess(steps[0], steps[1])
        self.assertLess(steps[1], serve)
        self.assertTrue((new / "bin" / "migration.py").is_file())
        self.assertTrue((new / "releases" / REVISION / "deploy" / "compose.sh").is_file())
        self.assert_no_secret(result)
        self.assertNotIn(NEW_TOKEN, json.dumps([c["args"] for c in self.calls()]))

    def test_install_refuses_a_damaged_bundle_an_occupied_host_and_a_wrong_credential(self):
        bundle, _ = self.pack()
        new = self.base / "new"
        typed = "900000777\n" + NEW_TOKEN + "\nnew_owner_bot\n"
        state = self.get_state()
        state["containers"] = ["gouer-rust-app-1"]
        self.set_state(state)
        result = self.tool("install", "--bundle", bundle, "--root", new, typed=typed)
        self.assertEqual(result.returncode, 1)
        self.assertIn("已經有 gouer-rust 的容器", result.stdout)
        state["containers"] = []
        self.set_state(state)
        result = self.tool("install", "--bundle", bundle, "--root", new,
                           typed="900000777\n900000003:" + "C" * 30 + "\nnew_owner_bot\n")
        self.assertEqual(result.returncode, 1)
        self.assertIn("不接受這個機器人憑證", result.stdout)
        result = self.tool("install", "--bundle", bundle, "--root", new, typed="900000777\n" + NEW_TOKEN + "\nno\n")
        self.assertEqual(result.returncode, 1)
        self.assertIn("已取消", result.stdout)
        self.assertFalse(new.exists())
        with (bundle / "db" / "ai-settings.json").open("a") as out:
            out.write(" ")
        result = self.tool("install", "--bundle", bundle, "--root", new, typed=typed)
        self.assertEqual(result.returncode, 1)
        self.assertIn("檔案與清單不符", result.stdout)
        self.assertFalse(new.exists())

    def test_check_reads_only_and_names_what_blocks_an_installation(self):
        state = self.get_state()
        state.update(running={})
        self.set_state(state)
        new = self.base / "fresh"
        result = self.tool("check", "--root", new)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("可以安裝", result.stdout)
        self.assertNotIn("✗", result.stdout)
        self.assertFalse(new.exists())
        self.assertFalse([c for c in self.calls() if c["tool"] == "compose"])
        self.assertTrue(all(c["args"][0] in ("info", "ps", "volume") for c in self.calls()))
        state["containers"] = ["gouer-rust-db-1"]
        self.set_state(state)
        self.env["GOUER_REGISTRY_URL"] = "http://127.0.0.1:9/"
        result = self.tool("check", "--root", new)
        self.assertEqual(result.returncode, 1)
        self.assertIn("✗ 已經有 gouer-rust 的容器：gouer-rust-db-1", result.stdout)
        self.assertIn("✗ 連得到 Docker Hub", result.stdout)
        self.assertIn("有 2 項沒過", result.stdout)

    def handover(self, bundle, *flags):
        result = self.tool("handover", "--bundle", bundle, *flags)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        made = sorted(path for path in (self.root / "migration").iterdir() if path.name.startswith("gouer-handover-"))
        return made[-1], result

    def test_handover_leaves_behind_what_a_host_run_by_someone_else_does_not_need(self):
        bundle, _ = self.pack()
        old = read_env(self.app, raw=True)
        old_database = read_env(self.config / "postgres.env", raw=True)
        slim, result = self.handover(bundle)
        manifest = json.loads((slim / "MANIFEST.json").read_text())
        self.assertTrue(manifest["handover"])
        self.assertEqual(manifest["revision"], REVISION)
        names = set(manifest["files"])
        for name in ("release/gouer-" + REVISION + ".tar", "image/app.tar.gz", "image/identity.tar.gz",
                     "db/ai-settings.json", "config/app.env", "config/postgres.env",
                     "identity-service/identity.py", "bin/docker-compose-v5.5.1", "migration.py", "README.md"):
            self.assertIn(name, names, name)
        self.assertFalse([name for name in names if name.endswith((".dump", ".stderr"))])
        self.assertFalse([name for name in names if name.startswith("identity-service/data/")])
        self.assertEqual([path.name for path in (slim / "db").iterdir()], ["ai-settings.json"])
        app = read_env(slim / "config" / "app.env", raw=True)
        dropped = {"BOT_TOKEN", "DATABASE_URL", "GOUER_OWNER_USERS", "TRC20_RECEIVE_ADDRESS",
                   # The previous owner's 原委者 and engineers go with them.
                   "GOUER_PRINCIPAL_USERS", "GOUER_ENGINEER_USERS"}
        self.assertFalse(dropped & set(app))
        self.assertEqual(app, {key: value for key, value in old.items() if key not in dropped})
        database = read_env(slim / "config" / "postgres.env", raw=True)
        self.assertEqual(database, {key: value for key, value in old_database.items()
                                    if key not in ("POSTGRES_PASSWORD", "GOUER_DB_PASSWORD")})
        # Nothing of the previous bot, database or lookup account is anywhere in the folder.
        gone = [OLD_TOKEN, old_database["POSTGRES_PASSWORD"], old_database["GOUER_DB_PASSWORD"], OLD_ADDRESS,
                "PGDMP-stand-in", "login-of-the-lookup-account"]
        for path in slim.rglob("*"):
            if path.is_file():
                content = path.read_bytes()
                for secret in gone:
                    # (This test's stand-in for the Compose tool spells the stand-in dump itself.)
                    if path.parent.name == "bin" and secret == "PGDMP-stand-in":
                        continue
                    self.assertNotIn(secret.encode(), content, f"{secret[:12]} in {path.name}")
                self.assertEqual(stat.S_IMODE(path.stat().st_mode) & 0o077, 0, path.name)
        self.assertEqual(stat.S_IMODE(slim.stat().st_mode), 0o700)
        self.assertIn("沒有帶：舊資料庫備份、舊機器人憑證、舊資料庫密碼、舊業主編號與收款地址、查號帳號的登入檔", result.stdout)
        self.assert_no_secret(result)
        # The full bundle is left as it was; a handover folder is not handed over again.
        self.assertIn("db/" + json.loads((bundle / "MANIFEST.json").read_text())["backup"],
                      json.loads((bundle / "MANIFEST.json").read_text())["files"])
        again = self.tool("handover", "--bundle", slim)
        self.assertEqual(again.returncode, 1)
        self.assertIn("已經是交付包", again.stdout)
        # Only when asked does the lookup account's login go along.
        with_login, said = self.handover(bundle, "--with-identity-login")
        self.assertNotEqual(with_login, slim)
        self.assertTrue((with_login / "identity-service" / "data" / "identity.session").is_file())
        self.assertIn("查號帳號的登入檔", said.stdout.split("仍含機密")[1])

    def test_a_handover_bundle_installs_and_the_lookup_account_is_logged_in_there(self):
        bundle, _ = self.pack()
        slim, _ = self.handover(bundle)
        old = read_env(self.app, raw=True)
        state = self.get_state()
        state.update(images=[], running={})
        self.set_state(state)
        self.log.write_text("")
        new = self.base / "new"
        result = self.tool("install", "--bundle", slim, "--root", new,
                           typed="900000777\n" + NEW_TOKEN + "\nnew_owner_bot\n")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        app = read_env(new / "config" / "app.env", raw=True)
        self.assertEqual(app["BOT_TOKEN"], NEW_TOKEN)
        self.assertEqual(app["GOUER_OWNER_USERS"], "900000777")
        self.assertEqual(app["GOUER_MODE"], "polling")
        for key in ("ENCRYPTION_KEY", "TENANT_ID", "IDENTITY_API_BASE"):
            self.assertEqual(app[key], old[key], key)
        postgres = read_env(new / "config" / "postgres.env", raw=True)
        self.assertIn(postgres["GOUER_DB_PASSWORD"], app["DATABASE_URL"])
        self.assertIn(json.dumps([AI_ROW], ensure_ascii=False), self.get_state()["imported"])
        self.assertIn("查號帳號的登入檔沒有帶過來", result.stdout)
        self.assertNotIn("先停舊主機的查號容器", result.stdout)
        self.assertNotIn(OLD_TOKEN, (new / "config" / "app.env").read_text())
        for flags in ((), ("--start",)):
            lookup = self.tool("identity", "--bundle", slim, "--root", new, *flags)
            self.assertEqual(lookup.returncode, 0, lookup.stdout + lookup.stderr)
            self.assertIn("gouer-rust-identity:1 login", lookup.stdout)
            self.assertIn("gouer-rust-identity:1 check", lookup.stdout)
            self.assertIn("--cap-drop ALL", lookup.stdout)
            self.assertNotIn("gouer-rust-identity", self.get_state()["running"])
        self.assertFalse([c for c in self.calls() if c["tool"] == "docker" and c["args"][0] == "run"])
        # Logged in on this host (not the bundle's login): it starts without asking about the old host.
        (new / "identity-service" / "data" / "identity.session").write_text("login made here")
        started = self.tool("identity", "--bundle", slim, "--root", new, "--start")
        self.assertEqual(started.returncode, 0, started.stdout + started.stderr)
        self.assertTrue(self.get_state()["running"]["gouer-rust-identity"])
        self.assertNotIn("舊主機", started.stdout)

    def test_restart_recreates_only_the_bot_and_leaves_the_settings_and_the_data(self):
        before = {name: (self.config / name).read_bytes() for name in ("app.env", "postgres.env", "deployment.env")}
        result = self.tool("restart", "--root", self.root)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        calls = [c["args"] for c in self.calls() if c["tool"] == "compose"]
        acts = [a for a in calls if {"stop", "up"} & set(a)]
        self.assertEqual(["stop" if "stop" in a else "up" for a in acts], ["stop", "up"])
        for act in acts:
            self.assertEqual(act[-1], "app")
        self.assertIn("--no-deps", acts[1])
        self.assertIn("--force-recreate", acts[1])
        # No backup, no database statement, no file of the settings touched.
        self.assertFalse([c for c in self.calls() if c["tool"] == "docker" and c["args"][0] == "exec"])
        self.assertFalse([a for a in calls if "exec" in a or "run" in a])
        self.assertEqual({name: (self.config / name).read_bytes() for name in before}, before)
        self.assertTrue(self.get_state()["running"]["gouer-rust-app-1"])
        self.assertNotIn("wiped", self.get_state())
        self.assert_no_secret(result)
        # A stop that fails starts nothing.
        state = self.get_state()
        state["stop_fails"] = True
        self.set_state(state)
        self.log.write_text("")
        failed = self.tool("restart", "--root", self.root)
        self.assertEqual(failed.returncode, 1)
        self.assertFalse([c for c in self.calls() if c["tool"] == "compose" and "up" in c["args"]])

    def change(self, typed="900000777,900000778\n" + NEW_TOKEN + "\nnew_owner_bot\n"):
        return self.tool("change-owner", "--root", self.root, typed=typed)

    def test_change_owner_backs_up_stops_empties_rewrites_and_starts(self):
        before = self.app.read_bytes()
        old = read_env(self.app, raw=True)
        result = self.change()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        app = read_env(self.app, raw=True)
        self.assertEqual(app["BOT_TOKEN"], NEW_TOKEN)
        self.assertEqual(app["GOUER_OWNER_USERS"], "900000777,900000778")
        self.assertNotIn("TRC20_RECEIVE_ADDRESS", app)
        # The previous owner's 原委者 and engineers are not the new owner's.
        self.assertNotIn("GOUER_PRINCIPAL_USERS", app)
        self.assertNotIn("GOUER_ENGINEER_USERS", app)
        changed = {"BOT_TOKEN", "GOUER_OWNER_USERS", "TRC20_RECEIVE_ADDRESS", "GOUER_PRINCIPAL_USERS",
                   "GOUER_ENGINEER_USERS"}
        self.assertEqual({k: v for k, v in app.items() if k not in changed},
                         {k: v for k, v in old.items() if k not in changed})
        self.assertEqual(stat.S_IMODE(self.app.stat().st_mode), 0o600)
        saved = list((self.root / "env-backups").iterdir())
        self.assertEqual([path.read_bytes() for path in saved], [before])
        state = self.get_state()
        self.assertTrue(state["wiped"] and state["running"]["gouer-rust-app-1"])
        calls = self.calls()
        def at(predicate):
            return next(i for i, c in enumerate(calls) if predicate(c))
        dump = at(lambda c: c["tool"] == "compose" and "pg_dump" in c["args"][-1])
        stop = at(lambda c: c["tool"] == "compose" and "stop" in c["args"])
        wipe = at(lambda c: c["tool"] == "docker" and c["stdin"].startswith("-- gouer:wipe"))
        start = at(lambda c: c["tool"] == "compose" and "up" in c["args"])
        self.assertLess(dump, stop)
        self.assertLess(stop, wipe)
        self.assertLess(wipe, start)
        self.assertIn("'ai_service'", calls[wipe]["stdin"])
        self.assertIn("schema_versions", calls[wipe]["stdin"])
        # Only this project's app container is stopped and started.
        for call in calls:
            if call["tool"] == "compose" and ({"stop", "up"} & set(call["args"])):
                self.assertEqual(call["args"][-1], "app")
                self.assertIn("gouer-rust", call["args"])
        records = sorted((self.root / "logs").glob("change-owner-*.json"))
        self.assertEqual(len(records), 2)
        done = [path for path in records if path.name.endswith("-done.json")]
        self.assertEqual(len(done), 1)
        self.assertTrue(json.loads(done[0].read_text())["completed"])
        self.assert_no_secret(result)
        self.assertNotIn(NEW_TOKEN, "".join(path.read_text() for path in records))

    def test_change_owner_changes_nothing_when_refused(self):
        before = self.app.read_bytes()
        Telegram.webhook = "https://elsewhere.example/hook"
        result = self.change()
        self.assertEqual(result.returncode, 1)
        self.assertIn("webhook", result.stdout)
        Telegram.webhook = ""
        for typed, said in (("abc\n", "業主編號格式"), ("900000777\nnot-a-token\n", "憑證格式不對"),
                            ("900000777\n" + NEW_TOKEN + "\nwrong\n", "已取消")):
            result = self.change(typed)
            self.assertEqual(result.returncode, 1)
            self.assertIn(said, result.stdout)
        self.assertEqual(self.app.read_bytes(), before)
        self.assertNotIn("wiped", self.get_state())
        self.assertFalse([c for c in self.calls() if c["tool"] == "compose"])

    def test_a_stop_that_fails_leaves_the_data_and_settings_and_names_the_way_back(self):
        before = self.app.read_bytes()
        state = self.get_state()
        state["stop_fails"] = True
        self.set_state(state)
        result = self.change()
        self.assertEqual(result.returncode, 1)
        self.assertIn("rollback --root", result.stdout)
        self.assertEqual(self.app.read_bytes(), before)
        self.assertNotIn("wiped", self.get_state())

    def test_leftover_rows_stop_before_the_new_credential_is_written(self):
        before = self.app.read_bytes()
        state = self.get_state()
        state["leftover"] = 3
        self.set_state(state)
        result = self.change()
        self.assertEqual(result.returncode, 1)
        self.assertIn("清空後仍有資料", result.stdout)
        self.assertEqual(self.app.read_bytes(), before)

    def test_rollback_restores_the_backup_and_the_previous_settings(self):
        before = self.app.read_bytes()
        self.assertEqual(self.change().returncode, 0)
        record = [path for path in (self.root / "logs").glob("change-owner-*.json")
                  if not path.name.endswith("-done.json")][0]
        refused = self.tool("rollback", "--root", self.root, "--record", record, typed="no\n")
        self.assertEqual(refused.returncode, 1)
        self.assertEqual(read_env(self.app, raw=True)["BOT_TOKEN"], NEW_TOKEN)
        result = self.tool("rollback", "--root", self.root, "--record", record, typed="rollback\n")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.app.read_bytes(), before)
        state = self.get_state()
        self.assertEqual(state["restored"], len(b"PGDMP-stand-in"))
        self.assertTrue(state["running"]["gouer-rust-app-1"])
        self.assert_no_secret(result)

    def test_the_lookup_service_starts_only_when_asked_and_confirmed(self):
        bundle, _ = self.pack()
        new = self.base / "site"
        new.mkdir(mode=0o700)
        state = self.get_state()
        state.update(images=[], running={})
        self.set_state(state)
        result = self.tool("identity", "--bundle", bundle, "--root", new)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("gouer-rust-identity:1", self.get_state()["images"])
        session = new / "identity-service" / "data" / "identity.session"
        self.assertEqual(stat.S_IMODE(session.stat().st_mode), 0o600)
        self.assertNotIn("gouer-rust-identity", self.get_state()["running"])
        refused = self.tool("identity", "--bundle", bundle, "--root", new, "--start", typed="no\n")
        self.assertEqual(refused.returncode, 1)
        self.assertNotIn("gouer-rust-identity", self.get_state()["running"])
        started = self.tool("identity", "--bundle", bundle, "--root", new, "--start", typed="yes\n")
        self.assertEqual(started.returncode, 0, started.stdout + started.stderr)
        run = [c["args"] for c in self.calls() if c["tool"] == "docker" and c["args"][0] == "run"][0]
        for part in ("--network", "host", "--read-only", f"{new / 'identity-service' / 'data'}:/data", "serve",
                     "--cap-drop", "ALL", "no-new-privileges:true", f"{os.getuid()}:{os.getgid()}"):
            self.assertIn(part, run)


if __name__ == "__main__":
    unittest.main()
