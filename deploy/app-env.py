#!/usr/bin/env python3
"""Change one setting in the host's private app.env from this Mac.

    python3 deploy/app-env.py list                   # setting names only, never values
    python3 deploy/app-env.py set GOUER_OWNER_USERS  # asks for the value
    python3 deploy/app-env.py unset GOUER_SPONSORS   # removes a setting

The value is typed at a prompt (hidden for credentials) and travels over ssh
standard input, so it never appears on a command line, in shell history or in
any output. On the host the tool keeps a 0600 backup, replaces app.env
atomically with its 0600 mode, checks it with the running release's
validate.py and puts the backup back if the check fails.

A running container keeps its old settings until the next upgrade (or
restart). If a release has been staged but not upgraded, the stage snapshot
no longer matches; the tool offers to set that snapshot aside so the stage
step can be run again.
"""
import argparse
import getpass
import json
import os
import re
import shlex
import subprocess
import sys

KEY = re.compile(r"[A-Z][A-Z0-9_]{0,63}")
# Kept by the deployment procedures (prepare.py, mode.py, access changes);
# a wrong value here stops the bot or points it elsewhere.
MANAGED = {
    "DATABASE_URL", "ENCRYPTION_KEY", "GOUER_MODE", "GOUER_ACCESS", "GOUER_ALLOWED_CHATS",
    "GOUER_ALLOWED_USERS", "TELEGRAM_API_BASE", "HEALTH_BIND", "TENANT_ID",
    "POSTGRES_PASSWORD", "GOUER_DB_PASSWORD",
}
# Settings an operator changes, with what they are for.
KNOWN = {
    "GOUER_OWNER_USERS": "業主的 Telegram 使用者編號，多位用英文逗號隔開（在機器人服務的每個群都能操作；/ai、/admins 授權名單；付費克隆免付費）",
    "GOUER_PRINCIPAL_USERS": "原委者的使用者編號，多位用英文逗號隔開（/ads 廣告管理、/trc20 收款，含每台克隆的廣告位）；沒設時就是業主名單",
    "GOUER_ENGINEER_USERS": "工程師的使用者編號，多位用英文逗號隔開（查修用：本機器人與每台克隆的全部功能）；沒設就沒有",
    "TRC20_RECEIVE_ADDRESS": "付費克隆的 USDT（TRC-20）收款地址，T 開頭 34 字",
    "CLONE_PRICES_USDT": "付費克隆價格：月數（1～12）=USDT，逗號隔開，例 1=10,3=27,6=50,12=90",
    "TRON_API_KEY": "TronGrid 金鑰（選填；付費克隆與群內波場地址查詢共用）",
    "TRC20_CONTRACT": "USDT 合約地址（選填，預設主網 USDT）",
    "TRON_API_BASE": "TronGrid 位址（選填，預設 https://api.trongrid.io；付費克隆與群內波場地址查詢共用）",
    "QUOTE_API_BASE": "群內查詢的歐易位址（選填，預設 https://www.okx.com；z0 匯率、TRX 與幣種價格）",
    "TON_API_BASE": "群內 TON 地址查詢的 toncenter 位址（選填，預設 https://toncenter.com）",
    "TON_API_KEY": "toncenter 金鑰（選填；沒填時約每秒只能查一次）",
    "GOUER_PREMIUM_EMOJI": "會員表情開關：on 或 off",
    "GOUER_BUTTON_STYLE": "按鈕顏色：success（綠，未設定時就是綠）、primary（藍）、danger（紅）或 off（Telegram 原本的樣子）",
    "BOT_TOKEN": "機器人憑證（只有在 BotFather 重新產生後才需要改）",
    "IDENTITY_API_BASE": "外部身分服務位址（選填）",
    "IDENTITY_API_TOKEN": "外部身分服務憑證（選填）",
    "GOUER_STALL_SECONDS": "看門狗：處理迴圈多久沒進展算卡住（60～3600 秒，預設 300；排程為三倍）",
    "GOUER_READY_MAX_BACKLOG": "看門狗：收件匣待處理超過幾筆算未就緒（0～1000000，預設 5000，0 為不檢查）",
    "GOUER_READY_MAX_BACKLOG_AGE": "看門狗：最舊一筆待處理等超過幾秒算未就緒（0～86400，預設 300，0 為不檢查）",
    "WEBAPP_BIND": "入群驗證 WebApp 頁面的本機監聽位址，只能 127.0.0.1:埠（不能用 18787），例 127.0.0.1:18788；要先設這個再設 WEBAPP_URL",
    "WEBAPP_URL": "入群驗證 WebApp 的公開 https 網址（反向代理或 Cloudflare Tunnel 指到 WEBAPP_BIND），例 https://verify.example.com；沒設時 WebApp 模式鎖住",
    "WEBAPP_SHORT_NAME": "BotFather /newapp 註冊的 Mini App 短名（選填，3～30 個英數字或底線）；設了群內按鈕直接開驗證頁",
    "DASHBOARD_BIND": "網頁後台的本機監聽位址，只能 127.0.0.1:埠（不能用 18787，也不能和 WEBAPP_BIND 同一個），例 127.0.0.1:18789；要先設這個再設 DASHBOARD_URL",
    "DASHBOARD_URL": "網頁後台的公開 https 網址（只有主機名、不帶路徑；反向代理指到 DASHBOARD_BIND），例 https://dashboard.example.com；沒設時網頁後台關閉、/web 回「沒有開網頁後台」",
    "DASHBOARD_LOGIN_WIDGET": "網頁登入頁的 Telegram 官方登入鈕：on 或 off（預設 off；要先由機器人的擁有者在 @BotFather 用 /setdomain 設定網頁網域）",
    "DASHBOARD_SESSION_DAYS": "網頁後台登入一次保持幾天（1～30，預設 7）",
}
# Watchdog tuning (R73): the ranges the application accepts, and the refusal.
# GOUER_WATCHDOG_EXIT_SECONDS is fixed in deploy/compose.yaml, which overrides
# app.env, so it is not offered here.
RANGES = {
    "GOUER_STALL_SECONDS": (60, 3600, "請填 60～3600 的整數秒。"),
    "GOUER_READY_MAX_BACKLOG": (0, 1000000, "請填 0～1000000 的整數。"),
    "GOUER_READY_MAX_BACKLOG_AGE": (0, 86400, "請填 0～86400 的整數秒。"),
    "DASHBOARD_SESSION_DAYS": (1, 30, "請填 1～30 的整數天。"),
}
SECRET_WORDS = ("TOKEN", "KEY", "SECRET", "PASSWORD")


def secret(key):
    return any(word in key for word in SECRET_WORDS)


def check_value(key, value):
    """Refuse values the host parser or the application would reject."""
    if not value:
        raise ValueError("值不能是空的；要移除請用 unset。")
    if value != value.strip():
        raise ValueError("值的前後不能有空白。")
    if any(ord(c) < 32 or ord(c) == 127 for c in value) or len(value) > 4096:
        raise ValueError("值必須是一行文字（最多 4096 字）。")
    if key in ("GOUER_OWNER_USERS", "GOUER_PRINCIPAL_USERS", "GOUER_ENGINEER_USERS"):
        parts = [p.strip() for p in value.split(",")]
        if not parts or len(parts) > 20 or not all(re.fullmatch(r"[1-9][0-9]{0,15}", p) for p in parts):
            raise ValueError("格式：數字編號，多位用英文逗號隔開，例如 123456789,987654321。")
        if len(set(parts)) != len(parts):
            raise ValueError("編號重複了。")
        return ",".join(parts)
    if key == "TRC20_RECEIVE_ADDRESS" and not re.fullmatch(r"T[1-9A-HJ-NP-Za-km-z]{33}", value):
        raise ValueError("收款地址需為 T 開頭、34 字的 TRC-20 地址。")
    if key == "CLONE_PRICES_USDT":
        pairs = [p.strip() for p in value.split(",")]
        months = []
        for pair in pairs:
            match = re.fullmatch(r"(1[0-2]|[1-9])=([0-9]+(?:\.[0-9]{1,2})?)", pair)
            if not match or float(match.group(2)) <= 0:
                raise ValueError("格式：月數=USDT（月數 1～12），逗號隔開，最多兩位小數，例如 1=10,3=27。")
            months.append(match.group(1))
        if len(set(months)) != len(months):
            raise ValueError("月數重複了。")
        return ",".join(pairs)
    # The lookup services' addresses (09-28): what the application accepts
    # (http or https, no credentials, query or fragment).
    if key in ("QUOTE_API_BASE", "TRON_API_BASE", "TON_API_BASE") and not re.fullmatch(
            r"https?://[A-Za-z0-9.-]+(:[0-9]{1,5})?(/[^\s?#@]*)?", value):
        raise ValueError("位址格式：http(s)://主機（可帶路徑），不能有帳號密碼、查詢字串或 #。")
    # 入群驗證 WebApp (步驟 9): the public page, served host-local behind a
    # reverse proxy or tunnel, never on the health server's port. Its path
    # becomes the page's route: plain segments only (審查 09-29).
    if key == "WEBAPP_URL" and not re.fullmatch(r"https://[A-Za-z0-9.-]+(:[0-9]{1,5})?(/[A-Za-z0-9._~-]+)*/?", value):
        raise ValueError("網址格式：https://主機（可帶路徑，路徑只能用英數字與 . _ ~ -），不能有帳號密碼、查詢字串或 #。")
    if key == "WEBAPP_BIND":
        match = re.fullmatch(r"127\.0\.0\.1:([1-9][0-9]{0,4})", value)
        if not match or int(match.group(1)) > 65535:
            raise ValueError("格式：127.0.0.1:埠（只能綁本機），例如 127.0.0.1:18788。")
        if match.group(1) == "18787":
            raise ValueError("18787 是健康檢查的埠，請換一個，例如 127.0.0.1:18788。")
    # 網頁後台 (10-20): the public address is a host alone (the page and its
    # API are at its root), served host-local behind a reverse proxy.
    if key == "DASHBOARD_URL" and not re.fullmatch(r"https://[A-Za-z0-9.-]+(:[0-9]{1,5})?/?", value):
        raise ValueError("網址格式：https://主機（不帶路徑），例如 https://dashboard.example.com。")
    if key == "DASHBOARD_BIND":
        match = re.fullmatch(r"127\.0\.0\.1:([1-9][0-9]{0,4})", value)
        if not match or int(match.group(1)) > 65535:
            raise ValueError("格式：127.0.0.1:埠（只能綁本機），例如 127.0.0.1:18789。")
        if match.group(1) == "18787":
            raise ValueError("18787 是健康檢查的埠，請換一個，例如 127.0.0.1:18789。")
    if key == "DASHBOARD_LOGIN_WIDGET" and value not in ("on", "off"):
        raise ValueError("請填 on 或 off。")
    if key == "WEBAPP_SHORT_NAME" and not re.fullmatch(r"[A-Za-z0-9_]{3,30}", value):
        raise ValueError("短名是 BotFather 註冊的 3～30 個英文字母、數字或底線。")
    if key == "GOUER_PREMIUM_EMOJI" and value not in ("on", "off", "0", "1", "true", "false"):
        raise ValueError("請填 on 或 off。")
    if key == "GOUER_BUTTON_STYLE" and value not in ("success", "primary", "danger", "off"):
        raise ValueError("請填 success（綠）、primary（藍）、danger（紅）或 off。")
    if key == "BOT_TOKEN" and not re.fullmatch(r"[1-9][0-9]*:[A-Za-z0-9_-]{20,}", value):
        raise ValueError("機器人憑證格式不對（應為 數字:英數字串）。")
    if key in RANGES:
        low, high, message = RANGES[key]
        if not re.fullmatch(r"(0|[1-9][0-9]{0,6})", value) or not low <= int(value) <= high:
            raise ValueError(message)
    return value


# Runs on the host from ssh standard input with REQUEST set. It never prints a
# setting's value; errors are fixed texts.
REMOTE = r'''
import json, os, re, stat, subprocess, sys, time
from pathlib import Path

def reply(result):
    print(json.dumps(result, ensure_ascii=False))
    sys.exit(0 if result.get("ok") else 1)

def private_dir(path):
    info = os.lstat(path)
    return stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == 0o700

def read_private(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(fd, encoding="utf-8") as source:
        info = os.fstat(source.fileno())
        if not (stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
                and stat.S_IMODE(info.st_mode) == 0o600 and info.st_size <= 65536):
            reply({"ok": False, "error": "app.env 必須是本帳號擁有、權限 0600 的一般檔案。"})
        return source.read()

def write_private(path, text):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as out:
        out.write(text)
        out.flush()
        os.fsync(out.fileno())

def replace_private(config, target, text):
    temporary = config / (".app.env.next-%d-%d" % (os.getpid(), time.time_ns()))
    write_private(temporary, text)
    os.replace(temporary, target)
    directory = os.open(config, os.O_RDONLY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)

def key_of(line):
    if not line.strip() or line.lstrip().startswith("#") or "=" not in line:
        return None
    return line.partition("=")[0]

def pending(root):
    # Stages taken against the image running now and not upgraded yet: their
    # snapshot of the private settings no longer matches after a change.
    # Older leftovers (staged against an image since replaced) are ignored.
    found = []
    logs = root / "logs"
    current = re.search(r"^GOUER_IMAGE=(gouer-rust:[0-9a-f]{40})$",
                        read_private(root / "config" / "deployment.env"), re.M)
    if logs.is_dir() and current:
        for path in sorted(logs.iterdir()):
            match = re.fullmatch(r"(.+)-([0-9a-f]{40})-before\.json", path.name)
            if not match or (logs / ("%s-%s-verified.json" % match.groups())).exists():
                continue
            try:
                image = json.loads(path.read_text())["app"]["image"]
            except (ValueError, KeyError, TypeError, OSError):
                continue
            if image == current.group(1):
                found.append({"prefix": match.group(1), "revision": match.group(2)})
    return found

def validate(root, config):
    deployment = read_private(config / "deployment.env")
    image = re.search(r"^GOUER_IMAGE=gouer-rust:([0-9a-f]{40})$", deployment, re.M)
    if not image:
        return {"ran": False, "reason": "deployment.env 裡找不到現行版本"}
    script = root / "releases" / image.group(1) / "deploy" / "validate.py"
    if not script.is_file():
        return {"ran": False, "reason": "現行版本的 validate.py 不在主機上"}
    result = subprocess.run([sys.executable, str(script), "--config-dir", str(config), "--mode", "current"],
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=60)
    if result.returncode == 0:
        return {"ran": True, "valid": True, "result": json.loads(result.stdout.decode())}
    return {"ran": True, "valid": False, "reason": result.stderr.decode(errors="replace").strip()[-300:]}

try:
    request = REQUEST
    root = Path(request["root"])
    if not root.is_absolute() or ".." in root.parts:
        reply({"ok": False, "error": "部署目錄必須是絕對路徑。"})
    config = root / "config"
    target = config / "app.env"
    if not private_dir(config):
        reply({"ok": False, "error": "設定目錄必須是本帳號擁有、權限 0700 的目錄。"})
    action = request["action"]
    if action == "list":
        content = read_private(target)
        names = [key_of(line) for line in content.splitlines()]
        reply({"ok": True, "keys": [name for name in names if name], "pending_stage": pending(root)})
    if action == "restage":
        logs = root / "logs"
        prefix, revision = request["prefix"], request["revision"]
        if not (re.fullmatch(r"[a-z0-9-]{1,32}", prefix) and re.fullmatch(r"[0-9a-f]{40}", revision)):
            reply({"ok": False, "error": "快照名稱無效。"})
        snapshot = logs / ("%s-%s-before.json" % (prefix, revision))
        kept = logs / ("%s-%s-before.superseded-%d.json" % (prefix, revision, time.time_ns()))
        if not snapshot.is_file():
            reply({"ok": False, "error": "找不到這個版本的 stage 快照。"})
        os.rename(snapshot, kept)
        reply({"ok": True, "kept": str(kept)})
    key, value = request["key"], request.get("value")
    if not re.fullmatch(r"[A-Z][A-Z0-9_]{0,63}", key):
        reply({"ok": False, "error": "設定名稱無效。"})
    if action == "set" and (not isinstance(value, str) or not value or value != value.strip()
                            or any(ord(c) < 32 or ord(c) == 127 for c in value)):
        reply({"ok": False, "error": "值必須是一行、前後沒有空白的文字。"})
    content = read_private(target)
    lines, written, present = [], False, False
    for line in content.splitlines():
        if key_of(line) == key:
            present = True
            if action == "set" and not written:
                lines.append("%s=%s" % (key, value))
                written = True
            continue
        lines.append(line)
    if action == "set" and not written:
        lines.append("%s=%s" % (key, value))
    updated = "\n".join(lines) + "\n"
    if updated == content or (action == "unset" and not present):
        reply({"ok": True, "changed": False, "present": present, "pending_stage": pending(root)})
    backups = root / "env-backups"
    if not backups.exists():
        os.mkdir(backups, 0o700)
    if not private_dir(backups):
        reply({"ok": False, "error": "備份目錄必須是本帳號擁有、權限 0700 的目錄。"})
    backup = backups / ("app.env.%s-%d" % (time.strftime("%Y%m%dT%H%M%S"), time.time_ns()))
    write_private(backup, content)
    replace_private(config, target, updated)
    checked = validate(root, config)
    if checked.get("ran") and not checked.get("valid"):
        replace_private(config, target, content)
        reply({"ok": False, "error": "設定檢查沒通過，已還原成修改前。", "validate": checked, "backup": str(backup)})
    reply({"ok": True, "changed": True, "present": present, "backup": str(backup),
           "validate": checked, "pending_stage": pending(root)})
except SystemExit:
    raise
except Exception as error:
    reply({"ok": False, "error": "主機端處理失敗（%s），設定值沒有被印出。" % type(error).__name__})
'''

BOOTSTRAP = ("import sys,json;d=json.load(sys.stdin);"
             "exec(compile(d['program'],'app-env','exec'),{'REQUEST':d['request'],'__name__':'app_env'})")


def remote(host, request):
    """Run the host side with the request on standard input (never argv)."""
    payload = json.dumps({"program": REMOTE, "request": request})
    if os.environ.get("GOUER_APP_ENV_TRANSPORT") == "local":
        command = [sys.executable, "-c", BOOTSTRAP]  # tests: the "host" is this machine
    else:
        command = ["ssh", host, "python3 -c " + shlex.quote(BOOTSTRAP)]
    try:
        result = subprocess.run(command, input=payload, capture_output=True, text=True, timeout=180)
    except subprocess.TimeoutExpired:
        return {"ok": False, "error": "連線逾時。"}
    try:
        return json.loads(result.stdout.strip().splitlines()[-1])
    except (ValueError, IndexError):
        detail = result.stderr.strip().splitlines()[-1:] if result.stderr else []
        return {"ok": False, "error": "沒有收到主機回應（ssh 連不上或主機沒有 python3）。" + (" " + detail[0] if detail else "")}


def ask(question, assume_yes):
    if assume_yes:
        return True
    return input(question + " [y/N] ").strip().lower() in ("y", "yes")


def read_value(key):
    label = KNOWN.get(key, "")
    if label:
        print(f"{key}：{label}")
    # Spaces typed around the value by accident are dropped; the host parser
    # refuses boundary whitespace anyway.
    if not sys.stdin.isatty():
        return sys.stdin.readline().strip()
    if secret(key):
        return getpass.getpass("請輸入值（不會顯示在畫面上）：").strip()
    return input("請輸入值：").strip()


def offer_restage(host, root, stages, assume_yes):
    for stage in stages:
        name = f"{stage['prefix']}-{stage['revision']}"
        print(f"\n注意：{stage['revision'][:7]} 已經 stage 但還沒 upgrade。stage 記下的是修改前的設定，"
              "不重新 stage 的話 upgrade 會停在第一個檢查。")
        if ask(f"要把舊的 stage 快照（{name}-before.json）改名保留，讓你重新 stage 嗎？", assume_yes):
            result = remote(host, {"action": "restage", "root": root, **stage})
            if result.get("ok"):
                print(f"已改名保留：{result['kept']}")
                print("下一步：重新執行一次 stage（跟上次同一行指令），再等建置完成後 upgrade。")
            else:
                print("沒有改名：" + result.get("error", "未知錯誤"))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("action", choices=("list", "set", "unset"))
    parser.add_argument("key", nargs="?")
    parser.add_argument("--host", default=os.environ.get("GOUER_SSH_HOST", ""),
                        help="ssh 主機別名（預設讀環境變數 GOUER_SSH_HOST）")
    parser.add_argument("--root", default="/srv/gouer", help="主機上的部署目錄")
    parser.add_argument("--yes", action="store_true", help="不再詢問確認（測試用）")
    args = parser.parse_args()
    if not args.host and os.environ.get("GOUER_APP_ENV_TRANSPORT") != "local":
        parser.error("請用 --host 或環境變數 GOUER_SSH_HOST 指定 ssh 主機別名。")
    if args.action == "list":
        result = remote(args.host, {"action": "list", "root": args.root})
        if not result.get("ok"):
            print("失敗：" + result.get("error", "未知錯誤"))
            return 1
        print(f"{args.host} 的 app.env 目前有這些設定（只列名稱）：")
        for key in result["keys"]:
            note = KNOWN.get(key, "部署流程管理" if key in MANAGED else "")
            print(f"  {key}" + (f"　— {note}" if note else ""))
        missing = [key for key in KNOWN if key not in result["keys"]]
        if missing:
            print("尚未設定：" + "、".join(missing))
        for stage in result.get("pending_stage", []):
            print(f"注意：{stage['revision'][:7]} 已 stage、尚未 upgrade。")
        return 0
    key = (args.key or "").strip()
    if not KEY.fullmatch(key):
        print("設定名稱必須是大寫英文、數字與底線，例如 GOUER_OWNER_USERS。")
        return 2
    if key in MANAGED:
        print(f"{key} 由部署流程管理（prepare.py／mode.py），這個工具不改，避免機器人停擺。")
        return 2
    request = {"action": args.action, "root": args.root, "key": key}
    if args.action == "set":
        try:
            value = check_value(key, read_value(key))
        except ValueError as error:
            print(f"沒有修改：{error}")
            return 2
        shown = "（已隱藏）" if secret(key) else value
        if not ask(f"將在 {args.host} 的 app.env 設定 {key} = {shown}，確定？", args.yes):
            print("已取消，沒有修改。")
            return 1
        request["value"] = value
    elif not ask(f"將從 {args.host} 的 app.env 移除 {key}，確定？", args.yes):
        print("已取消，沒有修改。")
        return 1
    result = remote(args.host, request)
    if not result.get("ok"):
        print("失敗：" + result.get("error", "未知錯誤"))
        checked = result.get("validate") or {}
        if checked.get("reason"):
            print("設定檢查的說明：" + checked["reason"])
        return 1
    if not result.get("changed"):
        print("內容本來就是這樣，沒有修改。" if args.action == "set" or result.get("present")
              else f"{key} 本來就沒有設定。")
    else:
        if args.action == "unset":
            verb = "已移除"
        else:
            verb = "已更新" if result.get("present") else "已新增"
        print(f"{verb} {key}。修改前的檔案備份在主機：{result['backup']}")
        checked = result.get("validate") or {}
        if checked.get("valid"):
            print("設定檢查通過（模式：%s）。" % checked["result"].get("mode"))
        elif not checked.get("ran"):
            print("注意：沒有跑設定檢查（" + checked.get("reason", "原因不明") + "）。")
        print("運行中的程式要等下一次 upgrade（或重新啟動）才會讀到新設定。")
    offer_restage(args.host, args.root, result.get("pending_stage", []), args.yes)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
