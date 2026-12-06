#!/usr/bin/env python3
"""查號服務：用一個 Telegram 使用者帳號（MTProto）查成員的公開資料，給機器人的
外部身分服務（IDENTITY_API_BASE）用。只聽 127.0.0.1，機器人容器用主機網路連得到。

    login          互動登入（api_id、api_hash、手機號、驗證碼、兩步驟密碼都由你自己輸入）
    check 用戶名   用目前的登入查一次，只印遮罩後的結果（號碼只露末四碼）
    serve          開始服務：GET /getuserfull?username=…（沒有用戶名時 ?user_id=…&chat_id=…）
                   → {"user_id","phone","usernames","gifts"}

phone 只有對方把手機號設成公開（或是這個帳號自己、或對方存了這個帳號）才有；
usernames 只列收藏（不可編輯）的用戶名；gifts 列收藏禮物的名稱。
資料夾 /data 放 config.json（api_id、api_hash）與 identity.session（等於帳號的登入，勿外流）。
"""
import asyncio
import getpass
import json
import os
import re
import sys
import time
import urllib.parse
from pathlib import Path

DATA = Path(os.environ.get("IDENTITY_DATA", "/data"))
CONFIG = DATA / "config.json"
SESSION = str(DATA / "identity")
HOST = "127.0.0.1"
PORT = int(os.environ.get("IDENTITY_PORT", "18790"))
USERNAME = re.compile(r"^[A-Za-z0-9_]{4,32}$")
NUMBER = re.compile(r"^-?[0-9]{1,20}$")
# The logged-in account itself: always visible to itself.
me_id = 0
# Groups whose member list was read recently (to find members by id).
scanned: dict[int, float] = {}
# One answer serves repeated questions for a while (Telegram limits how often
# usernames may be resolved).
CACHE_SECONDS = 600
cache: dict[str, tuple[float, int, dict]] = {}
flood_until = 0.0


API_HASH = re.compile(r"^[0-9a-f]{32}$")


def usable(config) -> bool:
    """Both values of the API application are there and shaped as Telegram's."""
    return (isinstance(config, dict) and isinstance(config.get("api_id"), int) and config["api_id"] > 0
            and isinstance(config.get("api_hash"), str) and API_HASH.match(config["api_hash"]) is not None)


def load_config(ask: bool) -> dict:
    if CONFIG.exists():
        try:
            saved = json.loads(CONFIG.read_text())
        except ValueError:
            saved = None
        if usable(saved):
            return saved
        # A blank or mistyped value saved by an earlier login (10-02: Enter
        # at the hidden api_hash prompt with nothing pasted) is asked again,
        # not reused.
        if not ask:
            sys.exit("api_id／api_hash 的設定不完整：重新執行 login。")
    elif not ask:
        sys.exit("尚未登入：先執行 login。")
    print("到 https://my.telegram.org 用這個帳號登入 → API development tools，取得 api_id 與 api_hash。")
    while True:
        typed = input("api_id: ").strip()
        if typed.isdigit() and int(typed) > 0:
            api_id = int(typed)
            break
        print("api_id 是一串數字，請重新輸入。")
    while True:
        api_hash = getpass.getpass("api_hash（輸入時不會顯示）: ").strip()
        if API_HASH.match(api_hash):
            break
        print(f"api_hash 是 32 個字（0-9、a-f）；剛才收到 {len(api_hash)} 個字，請重新貼上。")
    DATA.mkdir(parents=True, exist_ok=True)
    CONFIG.write_text(json.dumps({"api_id": api_id, "api_hash": api_hash}))
    CONFIG.chmod(0o600)
    return {"api_id": api_id, "api_hash": api_hash}


def client_for(config: dict):
    from telethon import TelegramClient

    return TelegramClient(
        SESSION,
        config["api_id"],
        config["api_hash"],
        device_model="gouer-identity",
        app_version="1.0",
    )


async def gifts_of(client, entity) -> list[str]:
    """Names of the member's collectible gifts (for the Pepe check); none when
    this Telethon version or the member's settings do not allow it."""
    from telethon import functions

    names = []
    request = getattr(functions.payments, "GetSavedStarGiftsRequest", None)
    try:
        if request is not None:
            result = await client(request(peer=entity, offset="", limit=100))
        else:
            legacy = getattr(functions.payments, "GetUserStarGiftsRequest", None)
            if legacy is None:
                return []
            result = await client(legacy(user_id=entity, offset="", limit=100))
    except Exception:
        return []
    for saved in getattr(result, "gifts", []) or []:
        title = getattr(getattr(saved, "gift", None), "title", None)
        if isinstance(title, str) and title and len(names) < 100:
            names.append(title[:256])
    return names


async def by_id(client, user_id: int, chat: int | None):
    """A member without an @username: this account itself, one it has seen,
    or one found in the member list of `chat` (a group this account is in)."""
    from telethon import types

    if user_id == me_id:
        return await client.get_me()
    try:
        return await client.get_entity(types.PeerUser(user_id))
    except (ValueError, TypeError):
        pass
    if chat is None or time.time() - scanned.get(chat, 0) < CACHE_SECONDS:
        return None
    scanned[chat] = time.time()
    try:
        async for member in client.iter_participants(chat):
            if member.id == user_id:
                return member
    except Exception as error:
        print(f"member list of {chat} unreadable: {type(error).__name__}", flush=True)
    return None


async def lookup(client, username: str, user_id: int | None = None, chat: int | None = None) -> tuple[int, dict]:
    """(HTTP status, reply) for one @username, or a user id when there is none."""
    global flood_until
    from telethon import errors, functions, types

    key = username.lower() if username else f"id:{user_id}"
    now = time.time()
    hit = cache.get(key)
    if hit and now - hit[0] < CACHE_SECONDS:
        return hit[1], hit[2]
    if now < flood_until:
        return 503, {"error": "flood_wait", "seconds": int(flood_until - now)}
    try:
        entity = await client.get_entity(username) if username else await by_id(client, user_id, chat)
        if entity is None:
            reply = (404, {"error": "not_found"})
        elif not isinstance(entity, types.User):
            reply = (404, {"error": "not_a_user"})
        else:
            full = await client(functions.users.GetFullUserRequest(entity))
            user = next((u for u in full.users if u.id == entity.id), entity)
            collectible = [
                u.username
                for u in (getattr(user, "usernames", None) or [])
                if not u.editable and u.active and USERNAME.match(u.username or "")
            ]
            reply = (
                200,
                {
                    "user_id": user.id,
                    "phone": user.phone or None,
                    "usernames": collectible[:100],
                    "gifts": await gifts_of(client, entity),
                },
            )
    except errors.FloodWaitError as error:
        flood_until = now + error.seconds
        return 503, {"error": "flood_wait", "seconds": error.seconds}
    except (ValueError, errors.UsernameNotOccupiedError, errors.UsernameInvalidError):
        reply = (404, {"error": "not_found"})
    except Exception as error:  # a network hiccup: tell the bot to try later
        print(f"lookup failed: {type(error).__name__}", flush=True)
        return 503, {"error": "unavailable"}
    cache[key] = (now, reply[0], reply[1])
    if len(cache) > 5000:
        cache.clear()
    return reply


def respond(writer, status: int, body: dict) -> None:
    text = json.dumps(body, ensure_ascii=False).encode()
    reason = {200: "OK", 400: "Bad Request", 401: "Unauthorized", 404: "Not Found", 503: "Service Unavailable"}
    writer.write(
        f"HTTP/1.1 {status} {reason.get(status, 'Error')}\r\n"
        f"Content-Type: application/json\r\nContent-Length: {len(text)}\r\nConnection: close\r\n\r\n".encode()
        + text
    )


async def handle(reader, writer, answer, token: str | None) -> None:
    try:
        head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 5)
        line, *lines = head.decode("latin-1").split("\r\n")
        method, target, _ = line.split(" ", 2)
        headers = {k.strip().lower(): v.strip() for k, _, v in (h.partition(":") for h in lines if h)}
        parsed = urllib.parse.urlsplit(target)
        query = urllib.parse.parse_qs(parsed.query)
        username = query.get("username", [""])[0]
        user_id = query.get("user_id", [""])[0]
        chat = query.get("chat_id", [""])[0]
        if method != "GET" or parsed.path != "/getuserfull":
            respond(writer, 404, {"error": "not_found"})
        elif token and headers.get("authorization") != f"Bearer {token}":
            respond(writer, 401, {"error": "unauthorized"})
        elif username and not USERNAME.match(username):
            respond(writer, 400, {"error": "bad_username"})
        elif not username and not (NUMBER.match(user_id) and int(user_id) > 0):
            respond(writer, 400, {"error": "bad_username"})
        elif chat and not NUMBER.match(chat):
            respond(writer, 400, {"error": "bad_chat"})
        else:
            status, body = await answer(
                username, int(user_id) if not username else None, int(chat) if chat else None
            )
            respond(writer, status, body)
        await writer.drain()
    except Exception:
        pass
    finally:
        writer.close()


async def serve_with(answer, token: str | None) -> None:
    server = await asyncio.start_server(lambda r, w: handle(r, w, answer, token), HOST, PORT)
    print(f"查號服務在 http://{HOST}:{PORT}/getuserfull", flush=True)
    async with server:
        await server.serve_forever()


async def main(argv: list[str]) -> None:
    command = argv[1] if len(argv) > 1 else ""
    if command == "login":
        client = client_for(load_config(ask=True))
        await client.start()
        me = await client.get_me()
        print(f"已登入：{me.first_name}（編號 {me.id}）。工作階段存在 {DATA}，等於這個帳號的登入，請勿外流。")
        await client.disconnect()
        return
    if command in ("check", "serve"):
        client = client_for(load_config(ask=False))
        await client.connect()
        if not await client.is_user_authorized():
            sys.exit("登入已失效：重新執行 login。")
        global me_id
        me_id = (await client.get_me()).id
        lock = asyncio.Lock()

        async def answer(username: str, user_id: int | None = None, chat: int | None = None) -> tuple[int, dict]:
            async with lock:
                return await lookup(client, username, user_id, chat)

        if command == "check":
            target = argv[2].lstrip("@") if len(argv) > 2 else ""
            if USERNAME.match(target):
                status, body = await answer(target)
            elif NUMBER.match(target):
                chat = int(argv[3]) if len(argv) > 3 and NUMBER.match(argv[3]) else None
                status, body = await answer("", int(target), chat)
            else:
                sys.exit("用法：check 用戶名，或 check 使用者編號 [群組編號]")
            phone = body.get("phone")
            shown = f"有公開號碼（末四碼 {re.sub(r'[^0-9]', '', phone)[-4:]}）" if phone else "看不到號碼（隱藏或沒有）"
            print(f"HTTP {status}；編號 {body.get('user_id', '—')}；{shown}；收藏用戶名 {len(body.get('usernames', []))} 個；收藏禮物 {len(body.get('gifts', []))} 個")
            await client.disconnect()
            return
        await serve_with(answer, os.environ.get("IDENTITY_TOKEN") or None)
        return
    sys.exit(__doc__)


if __name__ == "__main__":
    asyncio.run(main(sys.argv))
