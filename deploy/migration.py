#!/usr/bin/env python3
"""Move this bot to another host as a new deployment, and change its owner.

Run on the host itself (it reads the private settings there; nothing secret is
printed, put on a command line or sent anywhere but Telegram's own check of
the new bot credential):

    python3 migration.py pack         --root /srv/gouer
    python3 migration.py handover     --bundle <bundle folder> [--with-identity-login]
    python3 migration.py check        --root <new root>
    python3 migration.py install      --bundle <bundle folder> --root <new root>
    python3 migration.py identity     --bundle <bundle folder> --root <new root> [--start]
    python3 migration.py restart      --root <root>
    python3 migration.py change-owner --root <root>
    python3 migration.py rollback     --root <root> --record <logs/change-owner-….json>

pack          Everything a new host needs, in one private folder: the release
              source, the application and lookup-service images, the private
              settings, the lookup account's login, a database backup, the AI
              service settings on their own, the Compose tool and this script.
handover      From a packed folder, a smaller one for a host someone else
              administers: no database backup, no previous bot credential or
              database password, and the lookup account's login only when asked.
check         Read-only: whether a host can take a new deployment (Docker,
              architecture, disk, ports, Telegram and Docker Hub reachable).
install       A new deployment from that folder: an empty database, the AI
              service settings put back (the key stays readable: same
              ENCRYPTION_KEY and tenant), a new owner and a new bot.
identity      The lookup service's files and image; --start runs it (stop the
              old host's first: one login on two hosts ends the login).
restart       Stop and start the bot's own container, so that a changed
              app.env takes effect; the database and its data are left alone.
change-owner  On a running deployment: back up, stop the bot, empty the
              database but for the AI service settings, write the new owner
              and bot credential, start again.
rollback      Undo a change-owner from its backup.

Steps and what to check: see the usage above.
"""
import argparse
from datetime import datetime, timezone
import getpass
import gzip
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import secrets
import shutil
import socket
import sqlite3
import stat
import subprocess
import sys
import tarfile
import time
import urllib.error
import urllib.request
import uuid

APP = "gouer-rust-app-1"
DB = "gouer-rust-db-1"
IDENTITY = "gouer-rust-identity"
IDENTITY_IMAGE = "gouer-rust-identity:1"
COMPOSE = "docker-compose-v5.5.1"
ENV_FILES = ("app.env", "postgres.env", "deployment.env")
# Bot-wide settings (chat 0) a new owner keeps: the AI service (its address,
# models and sealed key). The previous owner's ads and receiving address go.
KEPT_MODULES = ("ai_service",)
# Removed from app.env with the previous owner: payments would reach them, and
# the Mini App short name belongs to the previous bot. So do the people the
# previous owner named beside the owners (10-10): 原委者 keeps the advertising
# of the bot and of every clone, an engineer everything.
OWNER_BOUND = ("TRC20_RECEIVE_ADDRESS", "WEBAPP_SHORT_NAME", "GOUER_PRINCIPAL_USERS",
               "GOUER_ENGINEER_USERS")
# Left out of a bundle handed to a host someone else administers: the previous
# bot's credential, the previous database's address and password, the previous
# owners. `install` writes its own.
HANDOVER_DROPPED = ("BOT_TOKEN", "DATABASE_URL", "GOUER_OWNER_USERS") + OWNER_BOUND
# The lookup service's account where this tool runs as root (the owner's
# host): the bot container's unprivileged one, never root itself.
SERVICE_ACCOUNT = 10001
TOKEN = re.compile(r"[1-9][0-9]*:[A-Za-z0-9_-]{20,}")
REVISION = re.compile(r"[a-f0-9]{40}")


class Refused(Exception):
    """A fixed, value-free explanation for the operator."""


def require(condition, message):
    if not condition:
        raise Refused(message)


def say(text=""):
    print(text, flush=True)


def stamp():
    return datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")


def this_script():
    """This file, to copy next to what it packs or to name in an instruction."""
    path = globals().get("__file__")
    require(path and Path(path).is_file(), "這個指令要從檔案執行（不能從標準輸入送進來）。")
    return Path(path).resolve()


def docker_environment():
    env = dict(os.environ)
    for name in ("DOCKER_CONTEXT", "DOCKER_TLS_VERIFY", "DOCKER_CERT_PATH", "DOCKER_TLS"):
        env.pop(name, None)
    env["DOCKER_HOST"] = "unix:///var/run/docker.sock"
    return env


def run(args, *, stdin=None, timeout=300, check=True, what="指令"):
    """Output of a command; its errors stay out of the terminal."""
    try:
        result = subprocess.run([str(a) for a in args], input=stdin, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, timeout=timeout, env=docker_environment())
    except subprocess.TimeoutExpired:
        raise Refused(f"{what}逾時。") from None
    except OSError:
        raise Refused(f"{what}無法執行（找不到程式）。") from None
    if check and result.returncode:
        raise Refused(f"{what}失敗（結束碼 {result.returncode}）。")
    return result


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def private_dir(path, create=False):
    path = Path(path)
    if create:
        path.mkdir(mode=0o700)
        os.chmod(path, 0o700)
    info = os.lstat(path)
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid()
            and stat.S_IMODE(info.st_mode) == 0o700, f"{path.name} 必須是本帳號擁有、權限 0700 的資料夾。")
    return path


def write_private(path, data, mode=0o600):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode)
    with os.fdopen(fd, "wb") as output:
        output.write(data if isinstance(data, bytes) else data.encode("utf-8"))
        output.flush()
        os.fsync(output.fileno())


def replace_private(path, text):
    temporary = path.with_name(f".{path.name}.next-{os.getpid()}-{time.time_ns()}")
    write_private(temporary, text)
    os.replace(temporary, path)


def copy_private(source, target, mode=0o600):
    with open(source, "rb") as data:
        write_private(target, data.read(), mode)


def read_private(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(fd, encoding="utf-8") as source:
        info = os.fstat(source.fileno())
        require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
                and stat.S_IMODE(info.st_mode) == 0o600 and info.st_size <= 65536,
                f"{Path(path).name} 必須是本帳號擁有、權限 0600 的一般檔案。")
        return source.read()


# ---- private settings files: lines kept as they are, values never shown ----

def env_key(line):
    if not line.strip() or line.lstrip().startswith("#") or "=" not in line:
        return None
    return line.partition("=")[0]


def env_get(text, key):
    for line in text.splitlines():
        if env_key(line) == key:
            return line.partition("=")[2]
    return None


def env_edit(text, changes):
    """`text` with each key set (a string) or removed (None); other lines untouched."""
    lines, written = [], set()
    for line in text.splitlines():
        key = env_key(line)
        if key in changes:
            if changes[key] is not None and key not in written:
                lines.append(f"{key}={changes[key]}")
                written.add(key)
            continue
        lines.append(line)
    for key, value in changes.items():
        if value is not None and key not in written:
            lines.append(f"{key}={value}")
    return "\n".join(lines) + "\n"


# ---- the deployment on this host ----

class Site:
    def __init__(self, root):
        require(Path(root).is_absolute() and ".." not in Path(root).parts, "部署目錄必須是絕對路徑。")
        self.root = Path(root).resolve()
        self.config = self.root / "config"
        self.compose_bin = self.root / "bin" / COMPOSE

    def revision(self):
        match = re.search(r"^GOUER_IMAGE=gouer-rust:([a-f0-9]{40})$",
                          read_private(self.config / "deployment.env"), re.M)
        require(match, "deployment.env 裡找不到現行版本。")
        return match.group(1)

    def deploy(self, revision):
        path = self.root / "releases" / revision / "deploy"
        require((path / "compose.sh").is_file(), "主機上沒有現行版本的部署工具（releases/<版本>/deploy）。")
        return path

    def validate(self, revision, mode="current"):
        result = run([sys.executable, self.deploy(revision) / "validate.py", "--config-dir", self.config,
                      "--mode", mode], what="私人設定檢查")
        return json.loads(result.stdout.decode())

    def compose(self, revision, mode, *args, timeout=300, what="容器操作", stdin=None):
        return run(["bash", self.deploy(revision) / "compose.sh", "--mode", mode, self.compose_bin,
                    self.config, *args], timeout=timeout, what=what, stdin=stdin)

    def backup(self, revision, output):
        result = run([sys.executable, self.deploy(revision) / "backup.py", "--compose-bin", self.compose_bin,
                      "--config-dir", self.config, "--output-dir", output], timeout=900, what="資料庫備份")
        manifest = json.loads(result.stdout.decode())
        require(manifest.get("archive_verified") and manifest.get("bytes", 0) > 0, "資料庫備份沒有通過核對。")
        return manifest

    def log(self, name, value):
        logs = self.root / "logs"
        if not logs.exists():
            private_dir(logs, create=True)
        path = logs / name
        write_private(path, json.dumps(value, indent=2, ensure_ascii=False) + "\n")
        return path


def sql(text, *, what="資料庫查詢", timeout=300):
    """Run SQL as the application's database role. The statement goes over
    standard input and the password is expanded only inside the container."""
    command = ('export PGPASSWORD="$GOUER_DB_PASSWORD"; '
               "exec psql -X -q -U gouer -d gouer -tA -v ON_ERROR_STOP=1 -f -")
    result = run(["docker", "exec", "-i", "--user", "postgres", DB, "sh", "-c", command],
                 stdin=text.encode("utf-8"), timeout=timeout, what=what)
    return result.stdout.decode().strip()


def schema():
    version = sql("-- gouer:version\nSELECT max(version) FROM schema_versions;")
    tables = sql("-- gouer:tables\nSELECT count(*) FROM pg_tables WHERE schemaname='public';")
    return int(version), int(tables)


def kept_list():
    return ",".join("'" + module + "'" for module in KEPT_MODULES)


def export_kept_sql():
    return ("-- gouer:kept-export\nSELECT coalesce(json_agg(json_build_object('tenant',tenant,'module',module,"
            "'body',body,'revision',revision) ORDER BY tenant,module),'[]'::json) FROM settings "
            f"WHERE chat_id=0 AND module IN ({kept_list()});")


def import_kept_sql(rows):
    """Insert the kept bot-wide settings; the payload is dollar-quoted with a
    tag that does not occur in it."""
    payload = json.dumps(rows, ensure_ascii=False)
    tag = "gouer" + uuid.uuid4().hex
    require("$" + tag + "$" not in payload, "設定內容無法安全寫入。")
    return ("-- gouer:kept-import\nINSERT INTO settings (tenant,chat_id,module,body,revision) "
            "SELECT tenant,0,module,body,revision FROM json_to_recordset("
            f"${tag}${payload}${tag}$::json) AS r(tenant text,module text,body text,revision bigint) "
            "ON CONFLICT (tenant,chat_id,module) DO UPDATE SET body=EXCLUDED.body,revision=EXCLUDED.revision;")


def wipe_sql():
    """Empty every table but the schema's own record, keeping the bot-wide
    settings a new owner inherits. One transaction: all or nothing."""
    return ("-- gouer:wipe\nBEGIN;\n"
            "CREATE TEMP TABLE gouer_kept ON COMMIT DROP AS SELECT * FROM settings "
            f"WHERE chat_id=0 AND module IN ({kept_list()});\n"
            "DO $wipe$ DECLARE t text; BEGIN FOR t IN SELECT tablename FROM pg_tables "
            "WHERE schemaname='public' AND tablename<>'schema_versions' LOOP "
            "EXECUTE format('TRUNCATE TABLE %I CASCADE', t); END LOOP; END $wipe$;\n"
            "INSERT INTO settings SELECT * FROM gouer_kept;\nCOMMIT;")


def leftover_sql():
    """Rows left outside schema_versions and the kept settings (expected 0)."""
    return ("-- gouer:leftover\nDO $count$ DECLARE t text; n bigint; total bigint := 0; BEGIN "
            "FOR t IN SELECT tablename FROM pg_tables WHERE schemaname='public' "
            "AND tablename NOT IN ('schema_versions','settings') LOOP "
            "EXECUTE format('SELECT count(*) FROM %I', t) INTO n; total := total + n; END LOOP; "
            "PERFORM set_config('gouer.leftover', total::text, false); END $count$;\n"
            "SELECT current_setting('gouer.leftover')::bigint + (SELECT count(*) FROM settings "
            f"WHERE NOT (chat_id=0 AND module IN ({kept_list()})));")


def running(name):
    result = run(["docker", "inspect", "--format", "{{json .State.Running}}", name], check=False,
                 what="容器狀態查詢")
    return result.returncode == 0 and result.stdout.strip() == b"true"


def image_exists(image):
    return run(["docker", "image", "inspect", "--format", "{{.Id}}", image], check=False,
               what="映像查詢").returncode == 0


def ready(seconds):
    """The readiness endpoint answers 200 within `seconds`."""
    url = os.environ.get("GOUER_HEALTH_URL", "http://127.0.0.1:18787/readyz")
    require(re.fullmatch(r"http://127\.0\.0\.1:[0-9]{1,5}/readyz", url), "健康檢查位址只能是本機。")
    deadline = time.time() + seconds
    while True:
        try:
            with urllib.request.urlopen(url, timeout=5) as response:
                if response.status == 200:
                    return True
        except (OSError, ValueError):
            pass
        if time.time() >= deadline:
            return False
        time.sleep(2)


# ---- the new owner and the new bot ----

def telegram(token, method):
    """Ask Telegram with the new credential. Errors never carry the address,
    which holds the credential."""
    base = os.environ.get("GOUER_TELEGRAM_API_BASE", "https://api.telegram.org")
    require(base == "https://api.telegram.org" or re.fullmatch(r"http://127\.0\.0\.1:[0-9]{1,5}", base),
            "Telegram 位址只能是官方位址。")
    try:
        with urllib.request.urlopen(f"{base}/bot{token}/{method}", timeout=20) as response:
            body = json.load(response)
    except urllib.error.HTTPError as error:
        require(error.code not in (401, 404), "Telegram 不接受這個機器人憑證（可能貼錯或已被重新產生）。")
        raise Refused(f"Telegram 回應錯誤（{error.code}），請稍後再試。") from None
    except (OSError, ValueError):
        raise Refused("連不上 Telegram，沒有做任何修改。") from None
    require(isinstance(body, dict) and body.get("ok") and isinstance(body.get("result"), dict),
            "Telegram 的回應無法辨識。")
    return body["result"]


def ask(question, hidden=False):
    if not sys.stdin.isatty():
        return sys.stdin.readline().strip()
    return (getpass.getpass(question) if hidden else input(question)).strip()


def owners_of(text):
    parts = [part.strip() for part in text.split(",")]
    require(parts and len(parts) <= 20 and all(re.fullmatch(r"[1-9][0-9]{0,15}", p) for p in parts),
            "業主編號格式：數字，多位用英文逗號隔開，例如 123456789,987654321。")
    require(len(set(parts)) == len(parts), "業主編號重複了。")
    return ",".join(parts)


def new_owner(previous_bot=None):
    """The new owner's ids and the new bot, checked with Telegram and confirmed
    by typing the bot's username."""
    say("新業主的 Telegram 使用者編號（純數字；請新業主私訊 @userinfobot 就會看到。多位用英文逗號隔開）")
    owners = owners_of(ask("業主編號："))
    say("新機器人的憑證（BotFather 給的那一串；輸入時不會顯示）")
    token = ask("機器人憑證：", hidden=True)
    require(TOKEN.fullmatch(token), "機器人憑證格式不對（應為 數字:英數字串）。沒有做任何修改。")
    bot = telegram(token, "getMe")
    require(bot.get("is_bot") and isinstance(bot.get("id"), int) and bot.get("username"),
            "這個憑證不是機器人帳號。")
    require(str(bot["id"]) == token.split(":")[0], "憑證與機器人編號對不起來。")
    webhook = telegram(token, "getWebhookInfo")
    require(not webhook.get("url"), "這個機器人設了 webhook『事件推送網址』，表示它正被別的程式使用；"
                                    "請先在那邊停用，或請業主另開一個機器人。")
    say()
    say(f"  新機器人：@{bot['username']}（編號 {bot['id']}）")
    say(f"  新業主編號：{owners}")
    if previous_bot is not None:
        say("  機器人編號與現在的" + ("相同（只是換憑證）" if previous_bot == bot["id"] else "不同（換機器人）"))
    return owners, token, bot


def confirm(bot, warning):
    say()
    say(warning)
    typed = ask(f"確定的話，請輸入新機器人的用戶名 {bot['username']} 再按 Enter（其他輸入＝取消）：")
    require(typed.lstrip("@") == bot["username"], "已取消，沒有做任何修改。")


# ---- pack ----

def save_image(image, target):
    """`docker save` of one image, gzip-compressed, at low priority."""
    fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "wb") as raw, gzip.GzipFile(fileobj=raw, mode="wb", compresslevel=6) as output:
        process = subprocess.Popen(["nice", "-n", "19", "docker", "save", image], stdout=subprocess.PIPE,
                                   stderr=subprocess.DEVNULL, env=docker_environment())
        for chunk in iter(lambda: process.stdout.read(1024 * 1024), b""):
            output.write(chunk)
        require(process.wait() == 0, f"映像 {image} 匯出失敗。")


def load_image(source):
    with gzip.open(source, "rb") as data:
        process = subprocess.Popen(["docker", "load"], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL, env=docker_environment())
        try:
            shutil.copyfileobj(data, process.stdin, 1024 * 1024)
            process.stdin.close()
        except OSError:
            process.kill()
        require(process.wait() == 0, "映像載入失敗。")


def release_archive(site, revision, target):
    """The uploaded release package when it is still there; otherwise the
    extracted release packed again."""
    uploaded = site.root / "uploads" / f"gouer-{revision}.tar"
    if uploaded.is_file():
        copy_private(uploaded, target)
        return "uploaded"
    release = site.root / "releases" / revision
    fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "wb") as output, tarfile.open(fileobj=output, mode="w") as package:
        for path in sorted(release.rglob("*")):
            if "__pycache__" in path.parts or path.is_symlink() or not path.is_file():
                continue
            package.add(path, arcname=str(path.relative_to(release)), recursive=False)
    return "repacked"


def copy_session(source, target):
    """A consistent copy of the lookup account's login while the service has
    it open (SQLite's own backup, read-only on the source)."""
    try:
        origin = sqlite3.connect(f"file:{source}?mode=ro", uri=True, timeout=30)
        try:
            copy = sqlite3.connect(target)
            try:
                origin.backup(copy)
            finally:
                copy.close()
        finally:
            origin.close()
        os.chmod(target, 0o600)
    except sqlite3.Error:
        raise Refused("查號登入檔複製失敗。") from None


README = """# 示範群管機器人：整包遷移檔

這個資料夾含**全部機密**（機器人憑證、資料庫密碼、加密金鑰、查號帳號登入檔）。
不要放到雲端硬碟、不要貼到聊天、不要進版本控管。

- 版本：{revision}
- 打包時間（世界標準時間）：{created}
- 資料結構：第 {schema_version} 版、{tables} 張表

## 內容

| 位置 | 是什麼 |
| --- | --- |
| release/ | 程式原始碼封裝（可在新主機重新建置） |
| image/app.tar.gz | 程式映像（linux/amd64），載入就能跑，不必重新編譯 |
| image/identity.tar.gz | 查號服務映像（有的話） |
| config/ | 三份私人設定（app.env、postgres.env、deployment.env） |
| db/ai-settings.json | AI 服務設定（位址、模型、加密過的金鑰）；新部署只帶這一份 |
| db/*.dump | 舊資料庫完整備份（新部署**不會**還原，只留底） |
| identity-service/ | 查號服務程式與登入資料 |
| bin/ | Compose 工具 |
| migration.py | 安裝與換業主的程式 |
| MANIFEST.json | 每個檔案的大小與核對值 |

## 在新主機上（需要 Docker、linux/amd64、能連外網）

```bash
python3 migration.py install --bundle . --root "$HOME/gouer-rust"
```

會問新業主的 Telegram 編號與新機器人憑證，建立空資料庫、放回 AI 服務設定、啟動。

查號服務（先停掉舊主機的查號容器再啟動，同一個登入不能兩邊同時連）：

```bash
python3 migration.py identity --bundle . --root "$HOME/gouer-rust" --start
```

之後要再換業主：

```bash
python3 "$HOME/gouer-rust/bin/migration.py" change-owner --root "$HOME/gouer-rust"
```
"""


def pack(args):
    site = Site(args.root)
    private_dir(site.root)
    revision = site.revision()
    state = site.validate(revision)
    require(running(DB), "資料庫容器沒有在執行，無法備份。")
    require(image_exists(f"gouer-rust:{revision}"), "找不到現行版本的程式映像。")
    parent = Path(args.output) if args.output else site.root / "migration"
    if not parent.exists():
        private_dir(parent, create=True)
    private_dir(parent)
    created = stamp()
    bundle = private_dir(parent / f"gouer-env-{created}", create=True)
    for name in ("release", "image", "config", "db", "identity-service", "bin"):
        private_dir(bundle / name, create=True)
    say(f"打包到 {bundle}")

    say("1/7 程式原始碼封裝…")
    source = release_archive(site, revision, bundle / "release" / f"gouer-{revision}.tar")
    say("2/7 程式映像（約一分鐘）…")
    save_image(f"gouer-rust:{revision}", bundle / "image" / "app.tar.gz")
    identity_image = image_exists(IDENTITY_IMAGE)
    if identity_image:
        say("3/7 查號服務映像…")
        save_image(IDENTITY_IMAGE, bundle / "image" / "identity.tar.gz")
    else:
        say("3/7 沒有查號服務映像，略過。")
    say("4/7 資料庫備份與 AI 服務設定…")
    backup = site.backup(revision, bundle / "db")
    kept = json.loads(sql(export_kept_sql(), what="AI 服務設定匯出") or "[]")
    write_private(bundle / "db" / "ai-settings.json", json.dumps(kept, ensure_ascii=False) + "\n")
    version, tables = schema()
    say("5/7 私人設定…")
    for name in ENV_FILES:
        read_private(site.config / name)
        copy_private(site.config / name, bundle / "config" / name)
    say("6/7 查號服務…")
    service = site.root / "identity-service"
    identity_files = []
    if service.is_dir():
        for name in ("identity.py", "Dockerfile"):
            if (service / name).is_file():
                copy_private(service / name, bundle / "identity-service" / name, 0o644)
                identity_files.append(name)
        data = private_dir(bundle / "identity-service" / "data", create=True)
        if (service / "data" / "config.json").is_file():
            copy_private(service / "data" / "config.json", data / "config.json")
            identity_files.append("data/config.json")
        if (service / "data" / "identity.session").is_file():
            copy_session(service / "data" / "identity.session", data / "identity.session")
            identity_files.append("data/identity.session")
    say("7/7 工具與清單…")
    copy_private(site.compose_bin, bundle / "bin" / COMPOSE, 0o700)
    copy_private(this_script(), bundle / "migration.py", 0o700)
    write_private(bundle / "README.md", README.format(revision=revision, created=created,
                                                      schema_version=version, tables=tables), 0o644)
    files = {}
    for path in sorted(bundle.rglob("*")):
        if path.is_file() and not path.is_symlink():
            files[str(path.relative_to(bundle))] = {"bytes": path.stat().st_size, "sha256": sha256(path)}
    manifest = {"format": 1, "revision": revision, "created": created, "schema_version": version,
                "tables": tables, "release_source": source, "backup": backup["file"],
                "kept_settings": [row["module"] for row in kept], "identity_image": identity_image,
                "identity_files": identity_files, "mode": state["mode"], "access": state["access"],
                "contains_credentials": True, "files": files}
    write_private(bundle / "MANIFEST.json", json.dumps(manifest, indent=2, ensure_ascii=False) + "\n")
    total = sum(item["bytes"] for item in files.values())
    say()
    say(f"完成：{len(files)} 個檔案、共 {total / 1024 / 1024:.0f} MB，版本 {revision[:7]}，"
        f"資料結構第 {version} 版、{tables} 張表。")
    say(f"AI 服務設定：{'已匯出' if kept else '資料庫裡沒有（新部署要請業主在 /ai 重填）'}；"
        f"查號登入檔：{'已複製' if 'data/identity.session' in identity_files else '沒有'}。")
    say(f"資料夾：{bundle}")
    say("這個資料夾含全部機密，請只用加密連線搬移。")
    return 0


# ---- handover: for a host someone else administers ----

HANDOVER_README = """# 示範群管機器人：交付包（放到別人管理的主機用）

從完整打包檔挑出**新部署需要的東西**。沒有帶：{left_out}。

仍然含機密（加密金鑰、加密過的 AI 服務金鑰{login}），只用加密連線搬移。

- 版本：{revision}
- 來源打包時間（世界標準時間）：{created}
- 資料結構：第 {schema_version} 版、{tables} 張表

用 root 解開時要加 --no-same-owner（否則檔案擁有者不對，安裝會拒絕）。

先檢查、再安裝：

```bash
python3 {name}/migration.py check --root "$HOME/gouer-rust"
```

```bash
python3 {name}/migration.py install --bundle {name} --root "$HOME/gouer-rust"
```
"""


def handover(args):
    bundle, manifest = verified_bundle(args.bundle)
    require(not manifest.get("handover"), "這已經是交付包了；請指定完整的打包資料夾。")
    revision = manifest["revision"]
    parent = Path(args.output).resolve() if args.output else bundle.parent
    require(parent.is_dir(), "放交付包的資料夾不存在。")
    script = this_script()
    made = stamp()
    name = f"gouer-handover-{made}"
    for again in range(2, 10):
        if not (parent / name).exists():
            break
        name = f"gouer-handover-{made}-{again}"
    target = private_dir(parent / name, create=True)
    for folder in ("release", "image", "config", "db", "identity-service", "bin"):
        private_dir(target / folder, create=True)
    say(f"交付包：{target}")
    required = [f"release/gouer-{revision}.tar", "image/app.tar.gz", "db/ai-settings.json", "config/app.env",
                "config/postgres.env", f"bin/{COMPOSE}"]
    require(all(item in manifest["files"] for item in required), "完整打包檔缺少必要的檔案。")
    for item in (required[0], required[1], required[2], "image/identity.tar.gz", "config/deployment.env"):
        if item in manifest["files"]:
            copy_private(bundle / item, target / item)
    # The lines `install` writes anew are taken out; every other line stays as it is.
    write_private(target / "config" / "app.env",
                  env_edit(read_private(bundle / "config" / "app.env"), {key: None for key in HANDOVER_DROPPED}))
    write_private(target / "config" / "postgres.env",
                  env_edit(read_private(bundle / "config" / "postgres.env"),
                           {"POSTGRES_PASSWORD": None, "GOUER_DB_PASSWORD": None}))
    identity_files = []
    for item in ("identity.py", "Dockerfile"):
        if f"identity-service/{item}" in manifest["files"]:
            copy_private(bundle / "identity-service" / item, target / "identity-service" / item, 0o644)
            identity_files.append(item)
    if args.with_identity_login:
        data = private_dir(target / "identity-service" / "data", create=True)
        for item in ("config.json", "identity.session"):
            if f"identity-service/data/{item}" in manifest["files"]:
                copy_private(bundle / "identity-service" / "data" / item, data / item)
                identity_files.append(f"data/{item}")
    login = "data/identity.session" in identity_files
    copy_private(bundle / "bin" / COMPOSE, target / "bin" / COMPOSE, 0o700)
    copy_private(script, target / "migration.py", 0o700)
    left_out = ["舊資料庫備份", "舊機器人憑證", "舊資料庫密碼", "舊業主編號與收款地址"]
    if not login:
        left_out.append("查號帳號的登入檔")
    write_private(target / "README.md", HANDOVER_README.format(
        left_out="、".join(left_out), login="、查號帳號的登入檔" if login else "", revision=revision,
        created=manifest["created"], schema_version=manifest["schema_version"], tables=manifest["tables"],
        name=name), 0o644)
    files = {}
    for path in sorted(target.rglob("*")):
        if path.is_file() and not path.is_symlink():
            files[str(path.relative_to(target))] = {"bytes": path.stat().st_size, "sha256": sha256(path)}
    result = {key: manifest[key] for key in ("format", "revision", "created", "schema_version", "tables",
                                             "release_source", "kept_settings", "mode", "access")}
    result.update(handover=True, handover_created=made, identity_image="image/identity.tar.gz" in files,
                  identity_files=identity_files, left_out=left_out, contains_credentials=True, files=files)
    write_private(target / "MANIFEST.json", json.dumps(result, indent=2, ensure_ascii=False) + "\n")
    total = sum(item["bytes"] for item in files.values())
    say()
    say(f"完成：{len(files)} 個檔案、共 {total / 1024 / 1024:.0f} MB，版本 {revision[:7]}。")
    say("沒有帶：" + "、".join(left_out) + "。")
    say("仍含機密：加密金鑰、加密過的 AI 服務金鑰" + ("、查號帳號的登入檔" if login else "") + "。只用加密連線搬移。")
    say(f"資料夾：{target}")
    return 0


# ---- install ----

def verified_bundle(path):
    bundle = Path(path).resolve()
    require((bundle / "MANIFEST.json").is_file(), "這不是打包資料夾（找不到 MANIFEST.json）。")
    manifest = json.loads((bundle / "MANIFEST.json").read_text(encoding="utf-8"))
    require(manifest.get("format") == 1 and REVISION.fullmatch(manifest.get("revision", "")),
            "打包清單的格式不認得。")
    for name, expected in manifest["files"].items():
        parts = PurePosixPath(name)
        require(not parts.is_absolute() and ".." not in parts.parts, "打包清單裡有不合法的路徑。")
        target = bundle / name
        require(target.is_file() and not target.is_symlink() and target.stat().st_size == expected["bytes"]
                and sha256(target) == expected["sha256"], f"檔案與清單不符：{name}（搬移過程可能損壞）。")
    return bundle, manifest


def extract_release(archive, target):
    private_dir(target, create=True)
    with tarfile.open(archive) as source:
        seen = set()
        for item in source:
            name = PurePosixPath(item.name)
            require(not name.is_absolute() and ".." not in name.parts and item.name not in seen,
                    "程式封裝裡有不合法的路徑。")
            seen.add(item.name)
            path = target.joinpath(*name.parts)
            if item.isdir():
                path.mkdir(mode=0o700, parents=True, exist_ok=True)
                continue
            require(item.isfile(), "程式封裝裡有不是一般檔案的項目。")
            path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with source.extractfile(item) as data, path.open("xb") as output:
                output.write(data.read())
            path.chmod(0o755 if item.mode & 0o111 else 0o644)


def port_free(port):
    probe = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        probe.bind(("127.0.0.1", port))
        return True
    except OSError:
        return False
    finally:
        probe.close()


def host_checks():
    architecture = run(["docker", "info", "--format", "{{.Architecture}}"], what="Docker 查詢").stdout.decode().strip()
    require(architecture in ("x86_64", "amd64"), "這包映像是 linux/amd64 的，這台主機的架構不同。")
    names = run(["docker", "ps", "-a", "--filter", "name=gouer-rust", "--format", "{{.Names}}"],
                what="容器查詢").stdout.decode().split()
    require(not names, "這台主機已經有 gouer-rust 的容器：" + "、".join(names) + "。請先確認，不覆蓋。")
    volumes = run(["docker", "volume", "ls", "--filter", "name=gouer-rust_", "--format", "{{.Name}}"],
                  what="資料卷查詢").stdout.decode().split()
    require(not volumes, "這台主機已經有 gouer-rust 的資料卷：" + "、".join(volumes) + "。請先確認，不覆蓋。")


def reachable(url):
    """Any answer from the server counts: only the route is checked."""
    try:
        urllib.request.urlopen(url, timeout=15).close()
        return True
    except urllib.error.HTTPError:
        return True
    except (OSError, ValueError):
        return False


def check(args):
    """Read-only: whether this host can take a new deployment. Changes nothing."""
    root = Path(args.root)
    registry = os.environ.get("GOUER_REGISTRY_URL", "https://registry-1.docker.io/v2/")
    require(registry == "https://registry-1.docker.io/v2/" or re.fullmatch(r"http://127\.0\.0\.1:[0-9]{1,5}/", registry),
            "映像倉庫位址只能是官方位址。")
    telegram_base = os.environ.get("GOUER_TELEGRAM_API_BASE", "https://api.telegram.org")
    require(telegram_base == "https://api.telegram.org" or re.fullmatch(r"http://127\.0\.0\.1:[0-9]{1,5}", telegram_base),
            "Telegram 位址只能是官方位址。")
    results = []

    def note(ok, text):
        results.append(ok)
        say(("  ✓ " if ok else "  ✗ ") + text)

    say(f"安裝前檢查（只讀，不改任何東西）：{root}")
    note(sys.version_info >= (3, 8), f"python3 版本 {sys.version_info.major}.{sys.version_info.minor}（需要 3.8 以上）")
    try:
        info = run(["docker", "info", "--format", "{{.Architecture}} {{.ServerVersion}}"], check=False,
                   timeout=30, what="Docker 查詢")
        docker_ok = info.returncode == 0
    except Refused:
        docker_ok = False
    note(docker_ok, "Docker 可用，而且這個帳號有權限操作" if docker_ok
         else "Docker 不能用（沒裝、沒啟動，或這個帳號不在 docker 群組）")
    if docker_ok:
        architecture, _, version = info.stdout.decode().strip().partition(" ")
        note(architecture in ("x86_64", "amd64"), f"主機架構 {architecture}（需要 x86_64）；Docker 版本 {version}")
        names = run(["docker", "ps", "-a", "--filter", "name=gouer-rust", "--format", "{{.Names}}"],
                    what="容器查詢").stdout.decode().split()
        note(not names, "沒有 gouer-rust 的舊容器" if not names else "已經有 gouer-rust 的容器：" + "、".join(names))
        volumes = run(["docker", "volume", "ls", "--filter", "name=gouer-rust_", "--format", "{{.Name}}"],
                      what="資料卷查詢").stdout.decode().split()
        note(not volumes, "沒有 gouer-rust 的舊資料卷" if not volumes else "已經有 gouer-rust 的資料卷：" + "、".join(volumes))
    note(not root.exists() or (root.is_dir() and not any(root.iterdir())),
         "部署目錄還不存在或是空的" if not root.exists() or root.is_dir() else "部署目錄的路徑被別的檔案占用")
    parent = next(path for path in [root, *root.parents] if path.exists())
    free = shutil.disk_usage(parent).free / 1024 ** 3
    note(free >= 5, f"磁碟剩餘 {free:.0f} GB（至少 5 GB）")
    note(os.access(parent, os.W_OK), f"這個帳號可以寫入 {parent}")
    for port, purpose in ((18787, "健康檢查"), (18790, "查號服務")):
        note(port_free(port), f"本機 {port} 埠沒被占用（{purpose}）")
    note(reachable(telegram_base), "連得到 Telegram（api.telegram.org）")
    note(reachable(registry), "連得到 Docker Hub（第一次啟動要下載資料庫映像）")
    if Path("/www/server/panel").exists():
        say("  ！這台主機裝了寶塔面板：不要用它的 Docker 頁面動 gouer-rust 的容器，也不要用它的清理功能。")
    if os.getuid() == 0:
        say("  ！目前是 root 帳號：可以安裝，機器人的私人設定會放在 root 底下。")
    say()
    say("可以安裝。" if all(results) else f"有 {results.count(False)} 項沒過，先處理再安裝。")
    return 0 if all(results) else 1


def install(args):
    bundle, manifest = verified_bundle(args.bundle)
    require(os.lstat(bundle / "config" / "app.env").st_uid == os.getuid(),
            "打包資料夾的檔案不屬於這個帳號（用 root 解開時要加 --no-same-owner）。")
    revision = manifest["revision"]
    site = Site(args.root)
    require(not site.root.exists() or (site.root.is_dir() and not any(site.root.iterdir())),
            "部署目錄已經存在而且不是空的；全新部署請用新的目錄。")
    require(site.root.parent.is_dir(), "部署目錄的上一層不存在。")
    host_checks()
    if not os.environ.get("GOUER_HEALTH_URL"):
        require(port_free(18787), "本機 18787 埠已被占用（健康檢查要用）。")
    say(f"全新部署：版本 {revision[:7]} → {site.root}")
    owners, token, bot = new_owner()
    confirm(bot, "即將在這台主機建立全新的部署（空資料庫，只帶 AI 服務設定）。")

    say("1/6 建立目錄與程式檔…")
    if not site.root.exists():
        private_dir(site.root, create=True)
    else:
        os.chmod(site.root, 0o700)
    for name in ("releases", "config", "bin", "backups", "logs", "uploads", "env-backups"):
        private_dir(site.root / name, create=True)
    copy_private(bundle / "release" / f"gouer-{revision}.tar", site.root / "uploads" / f"gouer-{revision}.tar")
    extract_release(bundle / "release" / f"gouer-{revision}.tar", site.root / "releases" / revision)
    require((site.root / "releases" / revision / "REVISION").read_text().strip() == revision,
            "程式封裝的版本與清單不符。")
    copy_private(bundle / "bin" / COMPOSE, site.compose_bin, 0o700)
    copy_private(bundle / "migration.py", site.root / "bin" / "migration.py", 0o700)

    say("2/6 私人設定（新的資料庫密碼、新業主、新機器人）…")
    app_password, postgres_password = secrets.token_hex(32), secrets.token_hex(32)
    app = env_edit(read_private(bundle / "config" / "app.env"), {
        "GOUER_MODE": "standby", "BOT_TOKEN": token, "GOUER_OWNER_USERS": owners,
        "DATABASE_URL": f"postgres://gouer:{app_password}@localhost/gouer?host=/run/postgresql",
        **{key: None for key in OWNER_BOUND}})
    postgres = env_edit(read_private(bundle / "config" / "postgres.env"),
                        {"POSTGRES_PASSWORD": postgres_password, "GOUER_DB_PASSWORD": app_password})
    deployment = f"GOUER_CONFIG_DIR={site.config}\nGOUER_IMAGE=gouer-rust:{revision}\n"
    for name, text in (("app.env", app), ("postgres.env", postgres), ("deployment.env", deployment)):
        write_private(site.config / name, text)
    site.validate(revision, "standby")

    say("3/6 載入程式映像…")
    load_image(bundle / "image" / "app.tar.gz")
    require(image_exists(f"gouer-rust:{revision}"), "程式映像載入後找不到。")

    say("4/6 建立空資料庫（第一次會下載資料庫映像）…")
    site.compose(revision, "standby", "up", "--detach", "--wait", "--wait-timeout", "300", "db",
                 timeout=900, what="資料庫啟動")
    site.compose(revision, "standby", "run", "-T", "--rm", "--no-deps", "app", "migrate",
                 timeout=300, what="資料結構建立")
    version, tables = schema()
    require((version, tables) == (manifest["schema_version"], manifest["tables"]),
            "新資料庫的資料結構與打包時不同。")

    say("5/6 放回 AI 服務設定…")
    kept = json.loads((bundle / "db" / "ai-settings.json").read_text(encoding="utf-8"))
    require(isinstance(kept, list) and all(row.get("module") in KEPT_MODULES for row in kept),
            "AI 服務設定檔的內容不認得。")
    if kept:
        sql(import_kept_sql(kept), what="AI 服務設定寫入")
    require(int(sql(leftover_sql(), what="資料核對")) == 0, "新資料庫裡有預期外的資料。")

    say("6/6 啟動機器人…")
    run([sys.executable, site.deploy(revision) / "mode.py", "--config-dir", site.config,
         "--expected-mode", "standby", "--to", "polling", "--revision", revision], what="切換為收訊模式")
    site.compose(revision, "polling", "up", "--detach", "--no-deps", "--no-build", "--wait",
                 "--wait-timeout", "180", "app", timeout=300, what="機器人啟動")
    healthy = ready(120)
    record = site.log(f"install-{stamp()}.json", {
        "revision": revision, "bundle_created": manifest["created"], "bot_id": bot["id"],
        "bot_username": bot["username"], "owner_count": len(owners.split(",")),
        "schema_version": version, "tables": tables, "kept_settings": [row["module"] for row in kept],
        "ready": healthy})
    say()
    say(f"{'完成' if healthy else '已啟動，但健康檢查還沒有回應正常'}：@{bot['username']} 在 {site.root}，"
        f"資料結構第 {version} 版、{tables} 張表。紀錄：{record}")
    after_owner_change(bot, kept, site,
                       "bundled" if "data/identity.session" in manifest.get("identity_files", []) else "absent")
    return 0 if healthy else 1


def after_owner_change(bot, kept, site, lookup=None):
    say()
    say("接下來：")
    say(f"  1. 請新業主私訊 @{bot['username']} 按 /start；/ads、/ai、/trc20 直接輸入就能用"
        "（這三個要等機器人下次重啟才會出現在他的指令選單）。")
    say("  2. AI 服務：" + ("設定與金鑰已帶過來，請業主開 /ai 看一眼狀態。" if kept
                          else "資料庫裡沒有設定，請業主在 /ai 重填。"))
    say("  3. 收款地址與廣告是空的，業主要用再自己在 /trc20、/ads 設定。")
    say("  4. 把新機器人加進群、設為管理員，在群裡綁定。")
    tool = f"python3 {site.root}/bin/migration.py identity --bundle <打包資料夾> --root {site.root}"
    if lookup == "bundled":
        say(f"  5. 查號服務還沒啟動：先停舊主機的查號容器，再執行 {tool} --start")
    elif lookup == "absent":
        say("  5. 查號帳號的登入檔沒有帶過來：機器人照常運作，只是查不到手機號與收藏資料。"
            f"拿到查號用的帳號後執行 {tool}，照畫面登入。")


# ---- lookup service ----

def lookup_account(data):
    """uid:gid the lookup container runs as. Run by root, this tool hands the
    data folder (and what is in it) to the unprivileged service account."""
    uid, gid = os.getuid(), os.getgid()
    if uid == 0:
        uid = gid = SERVICE_ACCOUNT
        for path in [data, *sorted(data.iterdir())]:
            os.chown(path, uid, gid, follow_symlinks=False)
    return f"{uid}:{gid}"


def identity(args):
    bundle, manifest = verified_bundle(args.bundle)
    site = Site(args.root)
    private_dir(site.root)
    service = site.root / "identity-service"
    bundled_login = "data/identity.session" in manifest.get("identity_files", [])
    if not service.exists():
        service.mkdir(mode=0o755)
        for name in ("identity.py", "Dockerfile"):
            if (bundle / "identity-service" / name).is_file():
                copy_private(bundle / "identity-service" / name, service / name, 0o644)
        data = private_dir(service / "data", create=True)
        for name in ("config.json", "identity.session"):
            if (bundle / "identity-service" / "data" / name).is_file():
                copy_private(bundle / "identity-service" / "data" / name, data / name)
        say(f"查號服務的檔案已放到 {service}")
    else:
        say(f"{service} 已經存在，沿用現有檔案。")
    if not image_exists(IDENTITY_IMAGE):
        require(manifest.get("identity_image"), "打包資料夾裡沒有查號服務映像；請先建置 deploy/identity-service 映像。")
        load_image(bundle / "image" / "identity.tar.gz")
        say("查號服務映像已載入。")
    account = lookup_account(service / "data")
    mount = f"{service / 'data'}:/data"
    # No capability and no way to gain one, as the bot's own container.
    confined = ["--user", account, "--cap-drop", "ALL", "--security-opt", "no-new-privileges:true",
                "--network", "host"]
    if not (service / "data" / "identity.session").is_file():
        # A handover bundle without the login: the account is logged in here.
        say("這裡沒有查號帳號的登入檔，查號服務還不能啟動（機器人照常運作，只是查不到手機號與收藏資料）。")
        say("拿到查號用的帳號後，在這台主機上登入一次（會問 api_id、api_hash、手機號、驗證碼）：")
        say(f"  docker run --rm -it {' '.join(confined)} -v {mount} {IDENTITY_IMAGE} login")
        say("登入後試查一次（只印遮罩過的結果）：")
        say(f"  docker run --rm {' '.join(confined)} -v {mount} {IDENTITY_IMAGE} check <某個用戶名>")
        say("登入完成後，再執行本指令並加上 --start。")
        return 0
    if not args.start:
        say("還沒啟動。" + ("確認舊主機的查號容器已停後，" if bundled_login else "") + "加上 --start 再執行一次。")
        return 0
    require(not running(IDENTITY), "查號容器已經在執行。")
    if bundled_login:
        say("同一個登入不能在兩台主機同時連線，否則 Telegram 會把這個登入作廢、要重新登入。")
        require(ask("舊主機的查號容器（gouer-rust-identity）已經停了嗎？輸入 yes 繼續：") == "yes",
                "已取消，沒有啟動。")
    run(["docker", "run", "-d", "--name", IDENTITY, "--restart", "unless-stopped", *confined,
         "--read-only", "--tmpfs", "/tmp", "-v", mount, IDENTITY_IMAGE, "serve"], what="查號服務啟動")
    say("查號服務已啟動（只聽本機 18790）。")
    return 0


# ---- restart ----

def restart(args):
    """Recreate only the bot's container (it reads app.env when it is created).
    The stop is a normal one: the bot gives its lease back, so the new
    container polls at once."""
    site = Site(args.root)
    private_dir(site.root)
    revision = site.revision()
    state = site.validate(revision)
    require(running(DB), "資料庫容器沒有在執行。")
    say(f"重新啟動機器人：{site.root}（版本 {revision[:7]}，模式 {state['mode']}）。約半分鐘沒有反應。")
    site.compose(revision, "current", "stop", "--timeout", "40", "app", timeout=120, what="停止機器人")
    require(not running(APP), "機器人沒有停下來。")
    # A new container whatever Compose makes of the change: it is the new
    # container that reads app.env.
    site.compose(revision, "current", "up", "--detach", "--no-deps", "--no-build", "--force-recreate", "--wait",
                 "--wait-timeout", "180", "app", timeout=300, what="機器人啟動")
    healthy = ready(120) if state["mode"] == "polling" else True
    site.log(f"restart-{stamp()}.json", {"revision": revision, "mode": state["mode"], "ready": healthy})
    say("已重新啟動，健康檢查正常。" if healthy else "已啟動，但健康檢查還沒有回應正常；請看容器日誌。")
    return 0 if healthy else 1


# ---- change owner ----

def change_owner(args):
    site = Site(args.root)
    private_dir(site.root)
    revision = site.revision()
    state = site.validate(revision)
    require(running(DB), "資料庫容器沒有在執行。")
    original = read_private(site.config / "app.env")
    previous = env_get(original, "BOT_TOKEN") or ""
    previous_bot = int(previous.split(":")[0]) if TOKEN.fullmatch(previous) else None
    say(f"更換業主：{site.root}（版本 {revision[:7]}，模式 {state['mode']}）")
    owners, token, bot = new_owner(previous_bot)
    confirm(bot, "即將：備份資料庫 → 停止機器人 → 清空所有群設定、成員、積分、廣告、收款地址"
                 "（只留 AI 服務設定）→ 換成新業主與新機器人 → 啟動。\n"
                 "機器人會停一到兩分鐘；舊資料只留在備份檔裡。")
    moment = stamp()

    say("1/5 備份資料庫與設定…")
    backup = site.backup(revision, private_dir(site.root / "backups"))
    saved = site.root / "env-backups"
    if not saved.exists():
        private_dir(saved, create=True)
    saved_env = private_dir(saved) / f"app.env.owner-{moment}-{time.time_ns()}"
    write_private(saved_env, original)
    record = {"at": moment, "revision": revision, "backup": backup["file"], "backup_sha256": backup["sha256"],
              "app_env_backup": saved_env.name, "previous_bot_id": previous_bot, "bot_id": bot["id"],
              "bot_username": bot["username"], "mode": state["mode"], "completed": False}
    record_path = site.log(f"change-owner-{moment}.json", record)
    undo = f"python3 {this_script()} rollback --root {site.root} --record {record_path}"

    try:
        say("2/5 停止機器人…")
        site.compose(revision, "current", "stop", "--timeout", "40", "app", timeout=120, what="停止機器人")
        require(not running(APP), "機器人沒有停下來。")

        say("3/5 清空舊業主的資料（保留 AI 服務設定）…")
        sql(wipe_sql(), what="清空資料", timeout=600)
        require(int(sql(leftover_sql(), what="資料核對")) == 0, "清空後仍有資料。")
        kept = json.loads(sql(export_kept_sql(), what="AI 服務設定核對") or "[]")

        say("4/5 寫入新業主與新機器人…")
        replace_private(site.config / "app.env", env_edit(original, {
            "BOT_TOKEN": token, "GOUER_OWNER_USERS": owners, **{key: None for key in OWNER_BOUND}}))
        site.validate(revision)

        say("5/5 啟動機器人…")
        site.compose(revision, "current", "up", "--detach", "--no-deps", "--no-build", "--wait",
                     "--wait-timeout", "180", "app", timeout=300, what="機器人啟動")
        healthy = ready(120) if state["mode"] == "polling" else True
    except Refused as error:
        say()
        say(f"中途停下：{error}")
        say("資料庫備份與原本的設定都還在。要回到更換前的狀態，執行：")
        say("  " + undo)
        return 1
    record_done = dict(record, completed=True, ready=healthy, kept_settings=[row["module"] for row in kept])
    done_path = site.log(f"change-owner-{moment}-done.json", record_done)
    say()
    say(f"{'完成' if healthy else '已啟動，但健康檢查還沒有回應正常'}：現在是 @{bot['username']}。紀錄：{done_path}")
    say(f"備份：{site.root / 'backups' / backup['file']}")
    say("要撤回（舊機器人憑證必須還有效）：")
    say("  " + undo)
    after_owner_change(bot, kept, site)
    return 0 if healthy else 1


def rollback(args):
    site = Site(args.root)
    private_dir(site.root)
    record = json.loads(Path(args.record).read_text(encoding="utf-8"))
    revision = site.revision()
    require(record.get("revision") == revision, "更換之後已經升級過版本，不能用這份備份直接還原。")
    dump = site.root / "backups" / record["backup"]
    saved_env = site.root / "env-backups" / record["app_env_backup"]
    require(dump.is_file() and sha256(dump) == record["backup_sha256"], "備份檔不在或與紀錄不符。")
    previous = read_private(saved_env)
    say(f"撤回更換業主：還原 {record['at']} 的資料庫備份與設定。這之後新業主產生的資料會消失。")
    require(ask("輸入 rollback 繼續（其他輸入＝取消）：") == "rollback", "已取消，沒有做任何修改。")
    site.validate(revision)
    current = read_private(site.config / "app.env")
    write_private(site.root / "env-backups" / f"app.env.rollback-{stamp()}-{time.time_ns()}", current)
    say("1/4 備份目前的資料庫…")
    site.backup(revision, private_dir(site.root / "backups"))
    say("2/4 停止機器人…")
    site.compose(revision, "current", "stop", "--timeout", "40", "app", timeout=120, what="停止機器人")
    require(not running(APP), "機器人沒有停下來。")
    say("3/4 還原資料庫…")
    command = ('export PGPASSWORD="$GOUER_DB_PASSWORD"; exec pg_restore -U gouer -d gouer --clean --if-exists '
               "--no-owner --no-acl --single-transaction")
    with open(dump, "rb") as archive:
        result = subprocess.run(["docker", "exec", "-i", "--user", "postgres", DB, "sh", "-c", command],
                                stdin=archive, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                timeout=900, env=docker_environment())
    require(result.returncode == 0, "資料庫還原失敗；資料庫維持還原前的內容（整批交易已取消）。")
    say("4/4 還原設定並啟動…")
    replace_private(site.config / "app.env", previous)
    state = site.validate(revision)
    site.compose(revision, "current", "up", "--detach", "--no-deps", "--no-build", "--wait",
                 "--wait-timeout", "180", "app", timeout=300, what="機器人啟動")
    healthy = ready(120) if state["mode"] == "polling" else True
    site.log(f"change-owner-{record['at']}-rolled-back-{stamp()}.json", {"record": record, "ready": healthy})
    say("已撤回。" if healthy else "已還原並啟動，但健康檢查還沒有回應正常（舊機器人憑證可能已失效）。")
    return 0 if healthy else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    packing = commands.add_parser("pack")
    packing.add_argument("--root", required=True)
    packing.add_argument("--output", help="放打包資料夾的地方（預設 <root>/migration）")
    handing = commands.add_parser("handover")
    handing.add_argument("--bundle", required=True)
    handing.add_argument("--output", help="放交付包的地方（預設與完整打包資料夾同一層）")
    handing.add_argument("--with-identity-login", action="store_true",
                         help="連查號帳號的登入檔一起帶（預設不帶）")
    installing = commands.add_parser("install")
    installing.add_argument("--bundle", required=True)
    installing.add_argument("--root", required=True)
    checking = commands.add_parser("check")
    checking.add_argument("--root", required=True)
    lookup = commands.add_parser("identity")
    lookup.add_argument("--bundle", required=True)
    lookup.add_argument("--root", required=True)
    lookup.add_argument("--start", action="store_true")
    restarting = commands.add_parser("restart")
    restarting.add_argument("--root", required=True)
    changing = commands.add_parser("change-owner")
    changing.add_argument("--root", required=True)
    undoing = commands.add_parser("rollback")
    undoing.add_argument("--root", required=True)
    undoing.add_argument("--record", required=True)
    args = parser.parse_args()
    os.umask(0o077)
    actions = {"check": check, "pack": pack, "handover": handover, "install": install, "identity": identity, "restart": restart,
               "change-owner": change_owner,
               "rollback": rollback}
    try:
        return actions[args.command](args)
    except Refused as error:
        say(f"沒有完成：{error}")
        return 1
    except (OSError, ValueError, KeyError, UnicodeError) as error:
        say(f"沒有完成（{type(error).__name__}）。設定值沒有被印出；已建立的檔案都保留著。")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
