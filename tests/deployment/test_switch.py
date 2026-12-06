"""Functional checks for deploy/remote-switch.py (試跑切換, 10-13): the new
version in a second application container beside the one that runs, the way
over, the way back, the way back taken by itself when the new one does not
serve, and the new version made the regular one. Docker, Compose and the
readiness endpoint are stand-ins; the private settings and the release tools
(validate.py, mode.py, backup.py, compose.sh) are real."""
import contextlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest

DEPLOY = Path(__file__).resolve().parents[2] / "deploy"
# meta-tests/risk/ runs these against a copy with one safeguard taken out.
TOOL = Path(os.environ.get("GOUER_SWITCH_TOOL") or DEPLOY / "remote-switch.py")
sys.path.insert(0, str(DEPLOY))
from mode import change_mode  # noqa: E402
from prepare import prepare  # noqa: E402

OLD = "a" * 40
NEW = "b" * 40
TOKEN = "900000001:" + "A" * 30
FIRST = "gouer-rust-app-1"
SECOND = "gouer-rust-next-app-1"
DB = "gouer-rust-db-1"
COMPOSE_ENVIRONMENT = ["GOUER_DEFAULT_LANGUAGE=zh-CN", "GOUER_WATCHDOG_EXIT_SECONDS=600"]

FAKE_DOCKER = r'''#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
path = os.environ["FAKE_STATE"]
state = json.load(open(path))
with open(os.environ["FAKE_LOG"], "a") as log:
    log.write(json.dumps(["docker"] + args) + "\n")
def save():
    json.dump(state, open(path, "w"))
boxes = state["containers"]
def serving():
    return [n for n, c in boxes.items() if n != "gouer-rust-db-1" and c["State"]["Running"]]
if args[0] == "inspect":
    box = boxes.get(args[-1])
    if box is None:
        sys.exit(1)
    print(json.dumps([box]))
elif args[0] == "stop":
    if args[-1] in state.get("stop_fails", []):
        sys.exit(1)
    box = boxes[args[-1]]
    if box["State"]["Running"]:
        box["State"]["Running"] = False
        if not state.get("lease_stuck"):
            state["leases"] = 0
        state["behaviour"].update(state.pop("behaviour_once_stopped", {}))
    save()
elif args[0] == "start":
    name = args[-1]
    box = boxes[name]
    how = state["behaviour"].get(box["Config"]["Image"], "serves")
    box["State"]["Running"] = how != "crashes"
    box["State"]["Health"] = {"Status": {"serves": "healthy", "unhealthy": "unhealthy"}.get(how, "starting")}
    if how == "serves" and not state.get("lease_stuck"):
        state["leases"] = 1
    state["started"].append(name)
    save()
elif args[0] == "rm":
    if boxes[args[-1]]["State"]["Running"]:
        sys.exit(1)
    del boxes[args[-1]]
    save()
elif args[0] == "logs":
    print("output of " + args[-1])
elif args[:2] == ["image", "inspect"]:
    revision = state["images"].get(args[-1])
    if revision is None:
        sys.exit(1)
    print(revision)
elif args[0] == "ps":
    kind, wanted = [a for a in args if a.startswith(("label=", "volume="))][0].split("=", 1)
    if kind == "volume":
        print("\n".join(state["volume_users"].get(wanted, [])))
    else:
        wanted = wanted.split("=", 1)[1]
        print("\n".join(sorted(n for n, c in boxes.items()
                               if c["Config"]["Labels"].get("com.docker.compose.project") == wanted)))
elif args[0] == "network":
    print("\n".join(state["networks"]))
elif args[:2] == ["volume", "ls"]:
    print("\n".join(state["volumes"]))
elif args[:2] == ["volume", "inspect"]:
    print(json.dumps([state["volume_info"][args[-1]]]))
elif args[:2] == ["volume", "rm"]:
    state["volumes"].remove(args[-1])
    save()
elif args[0] == "exec":
    command = args[-1]
    if "FROM leases" in command:
        if state.get("lease_stuck"):
            state["lease_stuck"] -= 1
            if not state["lease_stuck"] and not serving():
                state["leases"] = 0
            save()
        print(state["leases"])
    elif "schema_versions" in command:
        print(state["versions"])
    else:
        sys.exit(3)
else:
    sys.exit(4)
'''

FAKE_COMPOSE = r'''#!/usr/bin/env python3
import copy, json, os, sys
args = sys.argv[1:]
path = os.environ["FAKE_STATE"]
state = json.load(open(path))
with open(os.environ["FAKE_LOG"], "a") as log:
    log.write(json.dumps(["compose"] + args) + "\n")
def option(name):
    return args[args.index(name) + 1]
def named(file):
    return dict(line.split("=", 1) for line in open(file).read().split())
project = option("--project-name")
boxes = state["containers"]
if "exec" in args:
    if "pg_dump" in args[-1]:
        sys.stdout.buffer.write(b"PGDMP-stand-in")
elif "up" in args and project == "gouer-rust-next":
    assert "--no-start" in args and "--no-deps" in args and args[-1] == "app", args
    files = [args[i + 1] for i, a in enumerate(args) if a == "--file"]
    assert len(files) == 2 and "name: gouer-rust_pgsocket" in open(files[1]).read(), files
    assert os.environ.get("COMPOSE_DISABLE_ENV_FILE") == "true" and "GOUER_IMAGE" not in os.environ
    if state.get("create_fails"):
        sys.exit(1)
    box = copy.deepcopy(boxes["gouer-rust-app-1"])
    box["Id"] = "second-id"
    box["Config"]["Image"] = named(option("--env-file"))["GOUER_IMAGE"]
    box["Config"]["Labels"] = {"com.docker.compose.project": project}
    private = os.path.join(os.path.dirname(option("--env-file")), "app.env")
    box["Config"]["Env"] = sorted(open(private).read().split()) + state["compose_environment"]
    box["State"] = {"Running": False, "Health": {"Status": "starting"}, "StartedAt": ""}
    box["RestartCount"] = 0
    for part, changes in state.get("second_differs", {}).items():
        box[part].update(changes)
    boxes["gouer-rust-next-app-1"] = box
    if state.get("creates_database_too"):
        other = copy.deepcopy(boxes["gouer-rust-db-1"])
        other["Id"] = "stray-database"
        other["State"]["Running"] = False
        other["Config"]["Labels"] = {"com.docker.compose.project": project}
        boxes["gouer-rust-next-db-1"] = other
    state["volumes"] += state.get("stray_volumes", [])
elif "up" in args and project == "gouer-rust":
    assert "--no-deps" in args and "--detach" in args and args[-1] == "app", args
    if state.get("recreate_fails"):
        sys.exit(1)
    image = named(option("--env-file"))["GOUER_IMAGE"]
    box = boxes["gouer-rust-app-1"]
    if box["Config"]["Image"] != image:
        box["Id"] = "first-recreated"
        box["Config"]["Image"] = image
        box["RestartCount"] = 0
    how = state["behaviour"].get(image, "serves")
    box["State"] = {"Running": how != "crashes", "Health": {"Status": "healthy" if how == "serves" else "starting"},
                    "StartedAt": "now"}
    if how == "serves":
        state["leases"] = 1
    state["started"].append("gouer-rust-app-1")
else:
    sys.exit(5)
json.dump(state, open(path, "w"))
'''


class Readiness(BaseHTTPRequestHandler):
    """Ready when exactly one application container runs and its version serves."""
    state = None

    def do_GET(self):
        state = json.loads(self.state.read_text())
        up = [c for n, c in state["containers"].items() if n != DB and c["State"]["Running"]]
        good = len(up) == 1 and state["behaviour"].get(up[0]["Config"]["Image"], "serves") in ("serves", "unhealthy")
        data = json.dumps({"ready": good, "polling": good, "database": True, "mode": "polling"}).encode()
        self.send_response(200 if good else 503)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_):
        pass


class Clock:
    def __init__(self):
        self.at = 0.0

    def tick(self, seconds=1):
        self.at += seconds

    def now(self):
        return self.at


def container(image, project, env):
    return {
        "Id": "first-id" if project == "gouer-rust" else "other", "RestartCount": 2,
        "Config": {"Image": image, "User": "10001:10001", "Env": env,
                   "Healthcheck": {"Test": ["CMD", "/usr/local/bin/gouer", "probe"], "Interval": 15000000000},
                   "Labels": {"com.docker.compose.project": project}},
        "HostConfig": {"NetworkMode": "host", "ReadonlyRootfs": True, "CapAdd": None, "CapDrop": ["ALL"],
                       "SecurityOpt": ["no-new-privileges:true"], "PidsLimit": 128, "Memory": 0, "NanoCpus": 0,
                       "RestartPolicy": {"Name": "unless-stopped", "MaximumRetryCount": 0}, "Init": True,
                       "Tmpfs": {"/tmp": "rw,noexec"}, "LogConfig": {"Type": "json-file", "Config": {"max-size": "10m"}},
                       "Privileged": False, "PidMode": "", "UsernsMode": "", "ShmSize": 67108864,
                       "Binds": ["gouer-rust_pgsocket:/run/postgresql:ro"], "Mounts": None},
        "State": {"Running": True, "Health": {"Status": "healthy"}, "StartedAt": "before"},
    }


class Switch(unittest.TestCase):
    def setUp(self):
        self.base = Path(tempfile.mkdtemp(prefix="gouer-switch-test-")).resolve()
        self.root = self.base / "site"
        self.root.mkdir(mode=0o700)
        source = self.base / "source.env"
        source.write_text("GOUER_MODE=standby\nGOUER_ACCESS=managed\nGOUER_ALLOWED_CHATS=\n"
                          "GOUER_ALLOWED_USERS=\nBOT_TOKEN=" + TOKEN + "\n")
        source.chmod(0o600)
        self.config = self.root / "config"
        prepare(source, self.config, str(self.root), OLD)
        change_mode(self.config, "standby", "polling", OLD)
        for stale in self.config.glob("mode-*"):
            stale.unlink()
        for name in ("logs", "bin"):
            (self.root / name).mkdir(mode=0o700)
        for revision in (OLD, NEW):
            release = self.root / "releases" / revision
            shutil.copytree(DEPLOY, release / "deploy", ignore=shutil.ignore_patterns("__pycache__"))
            (release / "REVISION").write_text(revision + "\n")
            (release / "migrations").mkdir()
            for number in range(1, 35):
                (release / "migrations" / ("%04d_x.sql" % number)).write_text("-- stand-in\n")
        tools = self.base / "tools"
        tools.mkdir()
        for path, text in ((tools / "docker", FAKE_DOCKER), (self.root / "bin/docker-compose-v5.5.1", FAKE_COMPOSE)):
            path.write_text(text)
            path.chmod(0o755)
        self.placed = self.root / "bin" / "remote-switch-test.py"
        shutil.copy(TOOL, self.placed)
        self.state = self.base / "state.json"
        self.log = self.base / "calls.log"
        self.log.write_text("")
        env = sorted((self.config / "app.env").read_text().split()) + COMPOSE_ENVIRONMENT
        database = container("postgres:16", "gouer-rust", [])
        database["Id"] = "database-id"
        self.put({
            "containers": {FIRST: container("gouer-rust:" + OLD, "gouer-rust", env), DB: database},
            "images": {"gouer-rust:" + OLD: OLD, "gouer-rust:" + NEW: NEW},
            "volumes": ["gouer-rust_pgdata", "gouer-rust_pgsocket"], "networks": ["bridge", "host", "none"],
            "volume_info": {name: self.volume(name, "gouer-rust", holds="PG_VERSION")
                            for name in ("gouer-rust_pgdata", "gouer-rust_pgsocket")},
            "volume_users": {"gouer-rust_pgdata": [DB], "gouer-rust_pgsocket": [DB, FIRST]},
            "leases": 1, "lease_stuck": 0, "versions": 34, "behaviour": {}, "started": [],
            "compose_environment": COMPOSE_ENVIRONMENT,
        })
        Readiness.state = self.state
        self.server = HTTPServer(("127.0.0.1", 0), Readiness)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.kept = dict(os.environ)
        self.mask = os.umask(0o022)
        os.umask(self.mask)
        os.environ.update({"PATH": str(tools) + os.pathsep + os.environ["PATH"], "FAKE_STATE": str(self.state),
                           "FAKE_LOG": str(self.log),
                           "GOUER_HEALTH_URL": "http://127.0.0.1:%d/readyz" % self.server.server_port})
        spec = importlib.util.spec_from_file_location("remote_switch_under_test", self.placed)
        self.tool = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.tool)
        self.tool.HOSTS = (str(self.root),)
        self.clock = Clock()
        self.tool.tick, self.tool.clock = self.clock.tick, self.clock.now
        self.tool.READY_SECONDS = self.tool.HEALTHY_SECONDS = 4
        self.tool.LEASE_SECONDS = 6
        self.printed = ""

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        os.environ.clear()
        os.environ.update(self.kept)
        os.umask(self.mask)
        shutil.rmtree(self.base)

    # ---- helpers

    def volume(self, name, project, holds=None):
        """What Docker says of a volume; its folder is real, with a file in it or empty."""
        folder = self.base / "volumes" / name
        folder.mkdir(parents=True)
        if holds:
            (folder / holds).write_text("16\n")
        return {"Name": name, "Labels": {"com.docker.compose.project": project} if project else None,
                "Mountpoint": str(folder)}

    def strays(self, **described):
        """Volumes Compose will make beside the second container."""
        state = self.now()
        state["stray_volumes"] = list(described)
        state["volume_info"].update(described)
        self.put(state)

    def put(self, state):
        self.state.write_text(json.dumps(state))

    def now(self):
        return json.loads(self.state.read_text())

    def change(self, **changes):
        state = self.now()
        state.update(changes)
        self.put(state)

    def do(self, *arguments):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
            code = self.tool.main(list(arguments))
        self.printed += out.getvalue()
        return code, json.loads(out.getvalue().strip().splitlines()[-1]) if out.getvalue().strip() else None

    def calls(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()]

    def position(self, *wanted):
        """Index of the first call that starts with `wanted`."""
        for index, call in enumerate(self.calls()):
            if tuple(call[:len(wanted)]) == wanted:
                return index
        self.fail("no call " + " ".join(wanted))

    def box(self, name):
        return self.now()["containers"].get(name)

    def deployment(self):
        return (self.config / "deployment.env").read_text()

    def over(self):
        self.assertEqual(self.do("prepare", NEW)[0], 0)
        code, result = self.do("switch", NEW)
        self.assertEqual((code, result["switched"], result["serving"]), (0, NEW, SECOND))
        return result

    # ---- prepare

    def test_prepare_makes_the_second_container_beside_the_first_and_starts_nothing(self):
        before = self.deployment()
        with (self.config / "app.env").open("a") as out:
            out.write("GOUER_PRINCIPAL_USERS=900000009\n")
        code, result = self.do("prepare", NEW)
        self.assertEqual(code, 0)
        self.assertEqual((result["prepared"], result["second"], result["rehearsal"]), (NEW, SECOND, False))
        # What app.env gained since the first container was made, by name only.
        self.assertEqual((result["env_added"], result["env_removed"], result["env_changed"]),
                         (["GOUER_PRINCIPAL_USERS"], [], []))
        second = self.box(SECOND)
        self.assertEqual((second["Config"]["Image"], second["State"]["Running"]), ("gouer-rust:" + NEW, False))
        first = self.box(FIRST)
        self.assertEqual((first["Id"], first["State"]["Running"], first["Config"]["Image"]),
                         ("first-id", True, "gouer-rust:" + OLD))
        self.assertEqual(self.now()["started"], [])
        self.assertEqual(self.deployment(), before)
        self.assertEqual((self.config / "deployment.next.env").read_text(),
                         "GOUER_CONFIG_DIR=%s\nGOUER_IMAGE=gouer-rust:%s\n" % (self.config, NEW))
        self.assertEqual((self.config / "deployment.next.env").stat().st_mode & 0o777, 0o600)
        created = [c for c in self.calls() if c[0] == "compose" and "up" in c]
        self.assertEqual(len(created), 1)
        self.assertEqual(created[0][created[0].index("--project-name") + 1], "gouer-rust-next")
        self.assertEqual(created[0][-5:], ["up", "--no-start", "--no-deps", "--no-build", "app"])
        self.assertEqual(len(list((self.root / "logs").glob("sw-%s-prepared-*.json" % NEW))), 1)
        # A second prepare finds the first one's work and leaves it.
        code, again = self.do("prepare", NEW)
        self.assertEqual(code, 1)
        self.assertIn("second container", again["refused"])
        self.assertEqual(self.box(SECOND)["Id"], "second-id")

    def test_prepare_refuses_and_removes_a_second_container_not_set_up_as_the_first(self):
        self.change(second_differs={"HostConfig": {"ReadonlyRootfs": False, "Binds": ["other:/run/postgresql:ro"]}})
        code, result = self.do("prepare", NEW)
        self.assertEqual(code, 1)
        self.assertIn("HostConfig.ReadonlyRootfs", result["refused"])
        self.assertIn("Mounts", result["refused"])
        self.assertIsNone(self.box(SECOND))
        self.assertFalse((self.config / "deployment.next.env").exists())
        self.assertEqual((self.box(FIRST)["Id"], self.box(FIRST)["State"]["Running"], self.now()["started"]),
                         ("first-id", True, []))
        self.assertFalse(list((self.root / "logs").glob("sw-*-prepared-*.json")))

    def test_prepare_refuses_another_bot_or_database_by_name_without_the_value(self):
        text = (self.config / "app.env").read_text()
        other = "900000002:" + "B" * 30
        (self.config / "app.env").write_text(text.replace(TOKEN, other))
        code, result = self.do("prepare", NEW)
        self.assertEqual(code, 1)
        self.assertIn("BOT_TOKEN", result["refused"])
        self.assertNotIn(other, self.printed)
        self.assertNotIn(TOKEN, self.printed)
        self.assertIsNone(self.box(SECOND))

    def test_prepare_removes_everything_when_the_second_project_holds_more_than_the_application(self):
        self.change(creates_database_too=True)
        code, result = self.do("prepare", NEW)
        self.assertEqual(code, 1)
        self.assertIn("more than the application", result["refused"])
        self.assertEqual(sorted(self.now()["containers"]), [FIRST, DB])
        self.assertEqual(self.now()["started"], [])

    def test_prepare_refuses_a_version_that_changes_the_schema_before_creating_anything(self):
        (self.root / "releases" / NEW / "migrations" / "0035_x.sql").write_text("-- one more\n")
        code, result = self.do("prepare", NEW)
        self.assertEqual(code, 1)
        self.assertIn("schema", result["refused"])
        self.assertFalse([c for c in self.calls() if c[0] == "compose"])
        self.assertFalse((self.config / "deployment.next.env").exists())

    def test_prepare_refuses_the_version_that_runs_an_image_built_elsewhere_and_an_idle_first(self):
        self.assertIn("already runs", self.do("prepare", OLD)[1]["refused"])
        self.change(images={"gouer-rust:" + OLD: OLD, "gouer-rust:" + NEW: OLD})
        self.assertIn("not built from this revision", self.do("prepare", NEW)[1]["refused"])
        self.change(images={"gouer-rust:" + OLD: OLD, "gouer-rust:" + NEW: NEW}, behaviour={"gouer-rust:" + OLD: "never"})
        self.assertIn("not serving", self.do("prepare", NEW)[1]["refused"])
        self.assertFalse([c for c in self.calls() if c[0] == "compose"])

    def test_prepare_reports_what_compose_left_beside_the_container(self):
        self.strays(**{"gouer-rust-next_pgdata": self.volume("gouer-rust-next_pgdata", "gouer-rust-next")})
        code, result = self.do("prepare", NEW)
        self.assertEqual((code, result["new_volumes"], result["new_networks"]), (0, ["gouer-rust-next_pgdata"], []))

    def test_discard_removes_only_empty_unused_volumes_of_the_second_project(self):
        project = "gouer-rust-next"
        self.strays(**{
            "gouer-rust-next_pgdata": self.volume("gouer-rust-next_pgdata", project),
            "gouer-rust-next_holds": self.volume("gouer-rust-next_holds", project, holds="something"),
            "gouer-rust-next_mounted": self.volume("gouer-rust-next_mounted", project),
            "gouer-rust-next_other": self.volume("gouer-rust-next_other", "someone-else"),
            "gouer-rust-next_plain": self.volume("gouer-rust-next_plain", None),
        })
        state = self.now()
        state["volume_users"]["gouer-rust-next_mounted"] = ["some-container"]
        self.put(state)
        self.assertEqual(self.do("prepare", NEW)[0], 0)
        code, result = self.do("discard", NEW)
        self.assertEqual(code, 0)
        self.assertEqual(result["discarded"], [SECOND, "deployment.next.env", "gouer-rust-next_pgdata"])
        kept = ["gouer-rust-next_holds", "gouer-rust-next_mounted", "gouer-rust-next_other", "gouer-rust-next_plain"]
        self.assertEqual(result["left_volumes"], kept)
        self.assertEqual(sorted(self.now()["volumes"]), sorted(kept + ["gouer-rust_pgdata", "gouer-rust_pgsocket"]))
        # The database's own volumes are never as much as looked at.
        touched = [c for c in self.calls() if c[:2] == ["docker", "volume"] and c[2] != "ls"]
        self.assertFalse([c for c in touched if c[-1] in ("gouer-rust_pgdata", "gouer-rust_pgsocket")])
        self.assertEqual([c[-1] for c in touched if c[2] == "rm"], ["gouer-rust-next_pgdata"])

    # ---- switch and back

    def test_switch_backs_up_stops_the_first_waits_for_the_lease_and_starts_the_second(self):
        before = self.deployment()
        result = self.over()
        self.assertEqual(result["kept"], FIRST)
        # When the other container was started, and when it answered ready.
        self.assertLessEqual(result["seconds_until_started"], result["seconds_until_ready"])
        self.assertEqual(result["unchanged"], {"database_container": True, "app_and_database_settings": True})
        first, second = self.box(FIRST), self.box(SECOND)
        self.assertEqual((first["Id"], first["State"]["Running"]), ("first-id", False))
        self.assertEqual((second["State"]["Running"], second["Config"]["Image"]), (True, "gouer-rust:" + NEW))
        self.assertEqual(self.now()["started"], [SECOND])
        self.assertEqual(self.deployment(), before)
        dump = next(i for i, c in enumerate(self.calls()) if c[0] == "compose" and "pg_dump" in c[-1])
        stop = self.position("docker", "stop", "-t", "60", FIRST)
        lease = next(i for i, c in enumerate(self.calls()) if i > stop and c[:2] == ["docker", "exec"] and "FROM leases" in c[-1])
        start = self.position("docker", "start", SECOND)
        self.assertLess(dump, stop)
        self.assertLess(stop, lease)
        self.assertLess(lease, start)
        self.assertTrue((self.root / "backups" / result["backup"]).is_file())
        # Nothing of the second project is ever started through Compose.
        self.assertFalse([c for c in self.calls() if c[0] == "compose" and "gouer-rust-next" in c and "--no-start" not in c])

    def test_back_starts_the_very_container_that_ran_before(self):
        self.over()
        code, result = self.do("back", NEW)
        self.assertEqual((code, result["back"], result["serving"]), (0, True, FIRST))
        self.assertLessEqual(result["seconds_until_started"], result["seconds_until_ready"])
        first, second = self.box(FIRST), self.box(SECOND)
        self.assertEqual((first["Id"], first["State"]["Running"], first["Config"]["Image"]),
                         ("first-id", True, "gouer-rust:" + OLD))
        self.assertEqual((second["Id"], second["State"]["Running"]), ("second-id", False))
        self.assertLess(self.position("docker", "stop", "-t", "60", SECOND), self.position("docker", "start", FIRST))
        # Nothing was recreated or edited on the way back.
        self.assertFalse([c for c in self.calls() if c[0] == "compose" and "--detach" in c])
        self.assertIn("gouer-rust:" + OLD, self.deployment())
        # And over again, with what was prepared.
        code, again = self.do("switch", NEW)
        self.assertEqual((code, again["switched"]), (0, NEW))

    def test_a_lease_that_was_not_given_up_is_waited_for_before_anything_starts(self):
        self.assertEqual(self.do("prepare", NEW)[0], 0)
        self.change(lease_stuck=3)
        code, result = self.do("switch", NEW)
        self.assertEqual((code, result["switched"]), (0, NEW))
        self.assertGreaterEqual(result["lease_wait_seconds"], 2)
        stop, start = self.position("docker", "stop", "-t", "60", FIRST), self.position("docker", "start", SECOND)
        asked = [i for i, c in enumerate(self.calls()) if stop < i < start and c[:2] == ["docker", "exec"] and "FROM leases" in c[-1]]
        self.assertEqual(len(asked), 3)

    def left_by_itself(self, how, why):
        self.assertEqual(self.do("prepare", NEW)[0], 0)
        self.change(behaviour={"gouer-rust:" + NEW: how})
        code, result = self.do("switch", NEW)
        self.assertEqual(code, 2)
        self.assertEqual((result["switched"], result["why"], result["came_back"], result["serving"]),
                         (False, why, True, FIRST))
        first, second = self.box(FIRST), self.box(SECOND)
        self.assertEqual((first["Id"], first["State"]["Running"]), ("first-id", True))
        self.assertEqual((second["Id"], second["State"]["Running"]), ("second-id", False))
        self.assertEqual(self.now()["started"], [SECOND, FIRST])
        self.assertIn("gouer-rust:" + OLD, self.deployment())
        self.assertEqual(len(list((self.root / "logs").glob("sw-%s-came-back-*.json" % NEW))), 1)
        self.assertGreaterEqual(result["seconds_trying_new"], 0)
        self.assertLessEqual(result["seconds_back_until_started"], result["seconds_back_until_ready"])
        # The second container is kept for another try, or to be discarded.
        self.assertEqual(self.do("status")[1]["serving"], "first")

    def test_a_second_container_that_never_gets_ready_is_left_by_itself(self):
        self.left_by_itself("never", "not ready in time")

    def test_a_second_container_that_exits_is_left_by_itself(self):
        self.left_by_itself("crashes", "it stopped or was restarted")

    def test_a_second_container_that_turns_unhealthy_is_left_by_itself(self):
        self.left_by_itself("unhealthy", "not healthy in time")

    def test_when_neither_serves_it_says_so(self):
        self.assertEqual(self.do("prepare", NEW)[0], 0)
        self.change(behaviour={"gouer-rust:" + NEW: "crashes"}, behaviour_once_stopped={"gouer-rust:" + OLD: "never"})
        code, result = self.do("switch", NEW)
        self.assertEqual(code, 3)
        self.assertEqual((result["switched"], result["came_back"], result["serving"]), (False, False, "none"))
        self.assertEqual(self.now()["started"], [SECOND, FIRST])

    def test_someone_else_holding_the_lease_starts_nothing_new_and_the_first_comes_back(self):
        self.assertEqual(self.do("prepare", NEW)[0], 0)
        self.change(lease_stuck=10 ** 6)
        code, result = self.do("switch", NEW)
        self.assertEqual(code, 2)
        self.assertEqual((result["switched"], result["serving"]), (False, FIRST))
        self.assertIn("lease is still held", result["why"])
        # The new one was never started; the one that ran before was, lease or not.
        self.assertEqual(self.now()["started"], [FIRST])

    def test_switch_refuses_settings_changed_since_prepare_and_an_unprepared_revision(self):
        self.assertIn("Prepare this revision first", self.do("switch", NEW)[1]["refused"])
        self.assertEqual(self.do("prepare", NEW)[0], 0)
        with (self.config / "app.env").open("a") as out:
            out.write("GOUER_ENGINEER_USERS=900000010\n")
        code, result = self.do("switch", NEW)
        self.assertEqual(code, 1)
        self.assertIn("changed since prepare", result["refused"])
        self.assertFalse([c for c in self.calls() if c[:2] == ["docker", "stop"]])
        self.assertTrue(self.box(FIRST)["State"]["Running"])

    def test_back_also_starts_the_first_when_nothing_runs(self):
        self.over()
        state = self.now()
        state["containers"][SECOND]["State"]["Running"] = False
        state["leases"] = 0
        self.put(state)
        code, result = self.do("back", NEW)
        self.assertEqual((code, result["back"], result["serving"]), (0, True, FIRST))
        self.assertEqual(self.do("back", NEW)[1]["refused"], "The first container already runs.")

    # ---- promote and discard

    def test_promote_recreates_the_first_from_the_new_version_and_removes_the_second(self):
        before = self.deployment()
        self.strays(**{"gouer-rust-next_pgdata": self.volume("gouer-rust-next_pgdata", "gouer-rust-next")})
        self.over()
        code, result = self.do("promote", NEW)
        self.assertEqual((code, result["promoted"], result["serving"], result["schema_version"]), (0, NEW, FIRST, 34))
        self.assertEqual(result["unchanged"], {"database_container": True, "app_and_database_settings": True})
        first = self.box(FIRST)
        self.assertEqual((first["Id"], first["Config"]["Image"], first["State"]["Running"]),
                         ("first-recreated", "gouer-rust:" + NEW, True))
        self.assertIsNone(self.box(SECOND))
        self.assertFalse((self.config / "deployment.next.env").exists())
        self.assertEqual(self.now()["volumes"], ["gouer-rust_pgdata", "gouer-rust_pgsocket"])
        self.assertEqual(self.deployment(), before.replace(OLD, NEW))
        self.assertEqual((self.root / "logs" / result["deployment_before"]).read_text(), before)
        for name in (result["before_backup"], result["after_backup"]):
            self.assertTrue((self.root / "backups" / name).is_file())
        stop = self.position("docker", "stop", "-t", "60", SECOND)
        recreate = next(i for i, c in enumerate(self.calls()) if c[0] == "compose" and "--detach" in c)
        self.assertLess(stop, recreate)
        self.assertEqual(self.calls()[recreate][-8:],
                         ["up", "--detach", "--no-deps", "--no-build", "--wait", "--wait-timeout", "180", "app"])
        self.assertLess(recreate, self.position("docker", "rm", SECOND))
        # From here it is the plain layout again: one container, named in deployment.env.
        self.assertEqual(self.do("status")[1]["serving"], "first")

    def test_promote_that_cannot_recreate_the_first_serves_from_the_second_again(self):
        self.over()
        self.change(recreate_fails=True)
        code, result = self.do("promote", NEW)
        self.assertEqual(code, 2)
        self.assertEqual((result["promoted"], result["serving"], result["deployment_env_names"]),
                         (False, SECOND, "gouer-rust:" + NEW))
        self.assertTrue(self.box(SECOND)["State"]["Running"])
        self.assertFalse(self.box(FIRST)["State"]["Running"])

    def test_promote_needs_the_second_container_serving(self):
        self.assertEqual(self.do("prepare", NEW)[0], 0)
        code, result = self.do("promote", NEW)
        self.assertEqual((code, result["refused"]), (1, "The second container is not serving."))
        self.assertIn("gouer-rust:" + OLD, self.deployment())

    def test_discard_removes_a_second_container_that_does_not_run_and_never_one_that_does(self):
        self.over()
        code, result = self.do("discard", NEW)
        self.assertEqual((code, result["refused"]), (1, "The second container runs; go back first."))
        self.assertEqual(self.do("back", NEW)[0], 0)
        code, result = self.do("discard", NEW)
        self.assertEqual((code, result["discarded"]), (0, [SECOND, "deployment.next.env"]))
        self.assertIsNone(self.box(SECOND))
        self.assertTrue(self.box(FIRST)["State"]["Running"])

    # ---- rehearsal, status, what is printed

    def test_a_rehearsal_tries_the_way_with_the_version_that_runs_and_is_never_promoted(self):
        code, result = self.do("rehearse")
        self.assertEqual((code, result["prepared"], result["rehearsal"]), (0, OLD, True))
        self.assertEqual(self.box(SECOND)["Config"]["Image"], "gouer-rust:" + OLD)
        code, result = self.do("switch", OLD)
        self.assertEqual((code, result["serving"]), (0, SECOND))
        code, result = self.do("promote", OLD)
        self.assertEqual((code, result["refused"]), (1, "A rehearsal is not promoted; go back and discard it."))
        self.assertEqual(self.do("back", OLD)[0], 0)
        self.assertEqual(self.do("discard", OLD)[0], 0)
        self.assertEqual(sorted(self.now()["containers"]), [FIRST, DB])
        self.assertEqual(self.box(FIRST)["Id"], "first-id")

    def test_status_reads_and_writes_nothing(self):
        code, result = self.do("status")
        self.assertEqual((code, result["serving"], result["ready"], result["second"]), (0, "first", True, None))
        self.assertEqual((result["deployment_image"], result["leases_held"], result["schema_version"]),
                         ("gouer-rust:" + OLD, 1, 34))
        self.assertEqual(list((self.root / "logs").iterdir()), [])
        self.assertEqual({tuple(c[:2]) for c in self.calls()}, {("docker", "inspect"), ("docker", "exec")})
        self.over()
        self.assertEqual(self.do("status")[1]["serving"], "second")

    def test_nothing_printed_or_noted_holds_a_credential(self):
        self.over()
        self.assertEqual(self.do("back", NEW)[0], 0)
        self.assertEqual(self.do("switch", NEW)[0], 0)
        self.assertEqual(self.do("promote", NEW)[0], 0)
        secrets = [TOKEN] + [line.split("=", 1)[1] for line in (self.config / "app.env").read_text().split()
                             if line.startswith(("DATABASE_URL=", "ENCRYPTION_KEY="))]
        secrets += [line.split("=", 1)[1] for line in (self.config / "postgres.env").read_text().split()
                    if line.startswith(("POSTGRES_PASSWORD=", "GOUER_DB_PASSWORD="))]
        notes = "".join(path.read_text() for path in (self.root / "logs").glob("sw-*") if path.suffix in (".json", ".yaml"))
        for secret in secrets:
            self.assertNotIn(secret, self.printed)
            self.assertNotIn(secret, notes)
        self.assertTrue(all(path.stat().st_mode & 0o077 == 0 for path in (self.root / "logs").iterdir()))

    def test_a_command_that_fails_before_anything_stops_leaves_the_first_serving(self):
        self.assertEqual(self.do("prepare", NEW)[0], 0)
        self.change(stop_fails=[FIRST])
        code, result = self.do("switch", NEW)
        self.assertEqual(code, 1)
        self.assertIn("Command failed", result["failed"])
        self.assertEqual((result["now"]["serving"], result["now"]["ready"]), ("first", True))


class SwitchScript(unittest.TestCase):
    def test_a_root_that_is_not_listed_is_refused_before_anything_else(self):
        root = Path(tempfile.mkdtemp(prefix="gouer-switch-host-test-")).resolve()
        try:
            (root / "bin").mkdir()
            placed = root / "bin" / "remote-switch-test.py"
            shutil.copy(TOOL, placed)
            for arguments in (["status"], ["rehearse"], ["switch", "a" * 40], ["promote", "a" * 40]):
                result = subprocess.run([sys.executable, str(placed), *arguments], capture_output=True, text=True, timeout=30)
                self.assertNotEqual(result.returncode, 0, arguments)
                self.assertIn("Unknown deployment root", result.stderr, arguments)
            self.assertEqual(sorted(path.name for path in root.iterdir()), ["bin"])
        finally:
            shutil.rmtree(root)

    def test_only_the_owner_host_and_the_second_container_only_created_through_compose(self):
        script = TOOL.read_text()
        compile(script, "remote-switch.py", "exec")
        self.assertIn("HOSTS = ('/opt/gouer',)", script)
        self.assertNotIn("/srv/gouer", script)
        # One Compose call names the second project, and it does not start anything.
        self.assertEqual(script.count("'--project-name', PROJECT"), 1)
        created = script[script.index("'--project-name', PROJECT"):]
        self.assertIn("'up', '--no-start', '--no-deps', '--no-build', 'app'", created[:400])
        # The stop outlasts the service's own grace for its loops (SIGNAL_GRACE).
        runtime = (DEPLOY.parent / "src/runtime.rs").read_text()
        grace = int(re.search(r"const SIGNAL_GRACE: Duration = Duration::from_secs\((\d+)\)", runtime).group(1))
        self.assertGreater(int(re.search(r"^STOP_SECONDS = (\d+)$", script, re.M).group(1)), grace)
        # And the wait for a lease outlasts the lease itself.
        self.assertIn("acquire_lease(&lease_name, &owner, now(), 90)", runtime)
        self.assertGreater(int(re.search(r"^LEASE_SECONDS = (\d+)$", script, re.M).group(1)), 90)

if __name__ == "__main__":
    unittest.main()
