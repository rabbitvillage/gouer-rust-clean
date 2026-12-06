#!/usr/bin/env python3
"""入群洪水壓力測試（join flood simulation）。

在本機起一個假的 Telegram（照官方限制回應，超過就回 429），模擬一群新人同時
入群（申請入群或直接進群），驅動真正的 gouer 程式（serve），量出：

- 其他群與業主私聊的回應延遲（每幾秒送一次 /id 當探針）
- 沒看到題目或提示就被踢、被拒的人數，特別是「會回應的真人」
- 看到題目後，不到驗證時限就被判失敗的人數
- 被 Telegram 限流（429）的次數
- 程式的日誌行數、有沒有自己重啟

只連本機隔離測試庫（artifacts/postgres-test-url-v2 指的那個，另開一個臨時資料庫）
與本機假 Telegram；不碰正式主機、不發任何真的 Telegram 訊息。
用法見 Docs/custom-queries/開發與部署檢查.md「入群洪水壓力測試」。
"""
from __future__ import annotations

import argparse
import heapq
import http.server
import itertools
import json
import math
import os
import random
import re
import signal
import socket
import subprocess
import sys
import threading
import time
import urllib.parse
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PG = Path("/opt/homebrew/opt/postgresql@16/bin")
TENANT = "floodsim"
BOT_ID = 7_700_000_001
BOT_USERNAME = "floodsim_bot"
BOT_TOKEN = f"{BOT_ID}:floodsim_local_only_not_a_real_token"
OWNER = 7_700_000_100
CONTROL_MEMBER = 7_700_000_200
FLOOD_CHAT = -1_007_700_000_001
CONTROL_CHAT = -1_007_700_000_002
USER_BASE = 7_710_000_000
TITLES = {FLOOD_CHAT: "洪水测试群", CONTROL_CHAT: "对照群"}

# Telegram's documented limits (core.telegram.org/bots/faq and the Bot API's
# ChatJoinRequest.user_chat_id, checked 2026-10-01).
GLOBAL_PER_SECOND = 30
GROUP_PER_MINUTE = 20
PRIVATE_PER_SECOND = 1
JOIN_REQUEST_DM_WINDOW = 300

SEND_METHODS = {
    "sendMessage", "sendPhoto", "sendVoice", "sendDocument", "sendAnimation",
    "sendVideo", "sendAudio", "sendSticker", "sendDice", "sendPoll",
    "sendMediaGroup", "copyMessage", "copyMessages", "forwardMessage",
    "forwardMessages", "sendLocation", "sendContact", "sendVideoNote",
}
EDIT_METHODS = {
    "editMessageText", "editMessageCaption", "editMessageReplyMarkup", "editMessageMedia",
}
ALL_PERMISSIONS = {
    key: True
    for key in (
        "can_send_messages", "can_send_audios", "can_send_documents", "can_send_photos",
        "can_send_videos", "can_send_video_notes", "can_send_voice_notes", "can_send_polls",
        "can_send_other_messages", "can_add_web_page_previews", "can_change_info",
        "can_invite_users", "can_pin_messages", "can_manage_topics",
    )
}
ADMIN_RIGHTS = {
    "can_be_edited": False, "is_anonymous": False, "can_manage_chat": True,
    "can_delete_messages": True, "can_manage_video_chats": True,
    "can_restrict_members": True, "can_promote_members": True, "can_change_info": True,
    "can_invite_users": True, "can_pin_messages": True, "can_post_stories": False,
    "can_edit_stories": False, "can_delete_stories": False, "can_manage_topics": False,
}


def to_int(value) -> int:
    try:
        return int(value)
    except (TypeError, ValueError):
        return 0


def parse_json(value):
    if isinstance(value, str):
        try:
            return json.loads(value)
        except ValueError:
            return None
    return value


def user_obj(uid: int, name: str | None = None) -> dict:
    return {
        "id": uid, "is_bot": False, "language_code": "zh-hans",
        "first_name": name or f"新人{uid % 100000}",
    }


def bot_user() -> dict:
    return {
        "id": BOT_ID, "is_bot": True, "first_name": "FloodSim", "username": BOT_USERNAME,
        "can_join_groups": True, "can_read_all_group_messages": True,
        "supports_inline_queries": False,
    }


def chat_obj(chat: int) -> dict:
    if chat > 0:
        return {"id": chat, "type": "private", "first_name": f"用户{chat % 100000}"}
    return {"id": chat, "type": "supergroup", "title": TITLES.get(chat, "测试群")}


def command(text: str) -> list:
    word = text.split(" ", 1)[0]
    return [{"type": "bot_command", "offset": 0, "length": len(word)}]


def percentiles(values: list[float]) -> dict:
    if not values:
        return {"n": 0}
    ordered = sorted(values)

    def pick(q: float) -> float:
        return round(ordered[min(len(ordered) - 1, int(q * len(ordered)))], 2)

    return {"n": len(ordered), "p50": pick(0.5), "p90": pick(0.9), "max": round(ordered[-1], 2)}


def parse_multipart(raw: bytes, ctype: str) -> dict:
    found = re.search(r'boundary="?([^";]+)"?', ctype)
    if not found:
        return {}
    fields = {}
    for part in raw.split(b"--" + found.group(1).encode()):
        head, sep, value = part.partition(b"\r\n\r\n")
        name = re.search(rb'name="([^"]+)"', head)
        if not sep or not name or b"filename=" in head:
            continue
        fields[name.group(1).decode()] = value.rstrip(b"\r\n").decode("utf-8", "replace")
    return fields


class Bucket:
    """Token bucket: `capacity` sends at once, refilled at `rate` per second."""

    def __init__(self, capacity: float, rate: float):
        self.capacity, self.rate = capacity, rate
        self.tokens, self.at = float(capacity), time.monotonic()

    def wait(self, now: float) -> float:
        self.tokens = min(self.capacity, self.tokens + (now - self.at) * self.rate)
        self.at = now
        return 0.0 if self.tokens >= 1 else (1 - self.tokens) / self.rate

    def take(self) -> None:
        self.tokens -= 1


class Scheduler(threading.Thread):
    """Runs simulated people's actions (clicks, opening the bot) at their time."""

    def __init__(self):
        super().__init__(daemon=True)
        self.heap: list = []
        self.cond = threading.Condition()
        self.seq = itertools.count()
        self.stopped = False

    def at(self, when: float, action) -> None:
        with self.cond:
            heapq.heappush(self.heap, (when, next(self.seq), action))
            self.cond.notify()

    def stop(self) -> None:
        with self.cond:
            self.stopped = True
            self.cond.notify()

    def run(self) -> None:
        while True:
            with self.cond:
                while not self.stopped:
                    if self.heap and self.heap[0][0] <= time.monotonic():
                        break
                    wait = self.heap[0][0] - time.monotonic() if self.heap else None
                    self.cond.wait(wait)
                if self.stopped:
                    return
                _, _, action = heapq.heappop(self.heap)
            try:
                action()
            except Exception as error:  # a broken action must not stop the others
                print(f"scheduler: {error!r}", file=sys.stderr)


@dataclass
class Person:
    id: int
    kind: str  # "request" (申請入群) or "direct" (直接進群)
    responsive: bool
    arrived: float = 0.0
    request_open: bool = False
    member: bool = False
    muted: bool = False
    was_muted: bool = False
    started: bool = False
    first_contact: float | None = None  # any message to them, or naming them
    actionable: float | None = None  # a question, or a group notice naming them with a link
    approved_at: float | None = None
    declined_at: float | None = None
    banned_at: float | None = None
    unmuted_at: float | None = None
    answered: float | None = None  # first click on a question
    clicked: set = field(default_factory=set)
    opened: set = field(default_factory=set)
    notice_decided: bool = False

    def outcome(self) -> tuple[str, float | None]:
        if self.banned_at is not None:
            return "kicked", self.banned_at
        if self.declined_at is not None:
            return "declined", self.declined_at
        if self.kind == "request":
            if self.approved_at is not None and not self.muted:
                return "passed", max(self.approved_at, self.unmuted_at or 0.0)
        elif self.was_muted and not self.muted:
            return "passed", self.unmuted_at
        return "pending", None


class Sim:
    def __init__(self, args):
        self.args = args
        self.rng = random.Random(args.seed)
        self.lock = threading.RLock()
        self.cond = threading.Condition(self.lock)
        self.updates: list[dict] = []
        self.update_ids = itertools.count(1)
        self.callback_ids = itertools.count(1)
        self.message_ids: dict[int, itertools.count] = {}
        self.global_bucket = Bucket(GLOBAL_PER_SECOND, GLOBAL_PER_SECOND)
        self.buckets: dict[int, Bucket] = {}
        self.people: dict[int, Person] = {}
        self.calls: Counter = Counter()
        self.limited: Counter = Counter()
        self.forbidden: Counter = Counter()
        self.group_sends: Counter = Counter()
        self.probes: dict[str, list[float]] = {"private": [], "group": []}
        self.latency: dict[str, list[float]] = {"private": [], "group": []}
        # (sent at, seconds) of each answered probe, for when the slow ones were.
        self.timeline: dict[str, list[tuple[float, float]]] = {"private": [], "group": []}
        self.polled = threading.Event()
        self.scheduler = Scheduler()
        self.scheduler.start()
        self.t0 = time.monotonic()

    # -- platform side -------------------------------------------------

    def next_message(self, chat: int) -> int:
        return next(self.message_ids.setdefault(chat, itertools.count(1000)))

    def inject(self, update: dict) -> None:
        with self.cond:
            update["update_id"] = next(self.update_ids)
            self.updates.append(update)
            self.cond.notify_all()

    def get_updates(self, body: dict) -> tuple[int, dict]:
        self.polled.set()
        offset = to_int(body.get("offset"))
        deadline = time.monotonic() + min(to_int(body.get("timeout")), 25)
        with self.cond:
            self.updates = [u for u in self.updates if u["update_id"] >= offset]
            while not self.updates and time.monotonic() < deadline:
                self.cond.wait(max(0.0, deadline - time.monotonic()))
            return 200, {"ok": True, "result": self.updates[:100]}

    def bucket(self, chat: int) -> Bucket:
        if chat not in self.buckets:
            self.buckets[chat] = (
                Bucket(GROUP_PER_MINUTE, GROUP_PER_MINUTE / 60)
                if chat < 0
                else Bucket(2, PRIVATE_PER_SECOND)
            )
        return self.buckets[chat]

    def rate_wait(self, method: str, chat: int, now: float) -> float:
        buckets = [self.global_bucket]
        if method in SEND_METHODS and chat:
            buckets.append(self.bucket(chat))
        wait = max(b.wait(now) for b in buckets)
        if wait <= 0:
            for b in buckets:
                b.take()
        return wait

    def may_message(self, chat: int, now: float) -> bool:
        person = self.people.get(chat)
        if person is None or person.started:
            return True
        return (
            person.kind == "request"
            and person.request_open
            and now - person.arrived <= JOIN_REQUEST_DM_WINDOW
        )

    def call(self, method: str, body: dict) -> tuple[int, dict]:
        if method == "getUpdates":
            return self.get_updates(body)
        with self.lock:
            now = time.monotonic()
            self.calls[method] += 1
            chat = to_int(body.get("chat_id"))
            if method in SEND_METHODS or method in EDIT_METHODS:
                wait = self.rate_wait(method, chat, now)
                if wait > 0:
                    self.limited[method] += 1
                    retry = max(1, math.ceil(wait))
                    return 429, {
                        "ok": False, "error_code": 429,
                        "description": f"Too Many Requests: retry after {retry}",
                        "parameters": {"retry_after": retry},
                    }
            if method in SEND_METHODS and chat > 0 and not self.may_message(chat, now):
                self.forbidden[method] += 1
                return 403, {
                    "ok": False, "error_code": 403,
                    "description": "Forbidden: bot can't initiate conversation with a user",
                }
            handler = getattr(self, f"m_{method}", None)
            if handler is not None:
                return 200, {"ok": True, "result": handler(body, now)}
            if method in SEND_METHODS:
                return 200, {"ok": True, "result": self.sent(chat, body, now)}
            if method in EDIT_METHODS:
                return 200, {"ok": True, "result": self.edited(chat, body, now)}
            return 200, {"ok": True, "result": True}

    def sent(self, chat: int, body: dict, now: float) -> dict:
        message = {
            "message_id": self.next_message(chat), "date": int(time.time()),
            "chat": chat_obj(chat), "from": bot_user(),
        }
        text = body.get("text") or body.get("caption") or ""
        message["text" if "text" in body else "caption"] = text
        markup = parse_json(body.get("reply_markup"))
        if isinstance(markup, dict):
            message["reply_markup"] = markup
        if chat < 0:
            self.group_sends[chat] += 1
        self.observe(chat, message["message_id"], text, markup, now)
        self.match_probe(chat, text, now)
        return message

    def edited(self, chat: int, body: dict, now: float):
        text = body.get("text") or body.get("caption") or ""
        message_id = to_int(body.get("message_id"))
        if not chat:
            return True
        self.observe(chat, message_id, text, parse_json(body.get("reply_markup")), now)
        return {"message_id": message_id, "date": int(time.time()), "chat": chat_obj(chat), "text": text}

    # -- what people see and do -----------------------------------------

    def contact(self, person: Person, now: float) -> None:
        if person.first_contact is None:
            person.first_contact = now

    def observe(self, chat: int, message_id: int, text: str, markup, now: float) -> None:
        buttons = [
            b for row in (markup or {}).get("inline_keyboard", []) if isinstance(row, list)
            for b in row if isinstance(b, dict)
        ] if isinstance(markup, dict) else []
        named = {int(x) for x in re.findall(r"tg://user\?id=(\d+)", text or "")}
        if chat > 0 and chat in self.people:
            self.contact(self.people[chat], now)
        for uid in named:
            if uid in self.people:
                self.contact(self.people[uid], now)
        for button in buttons:
            data = button.get("callback_data") or ""
            if data.startswith("v:"):
                parts = data.split(":")
                target = self.people.get(to_int(parts[2])) if len(parts) >= 5 else None
                if target is not None:
                    self.question(target, chat, message_id, data, now)
            url = button.get("url") or ""
            if "start=" not in url:
                continue
            payload = urllib.parse.parse_qs(urllib.parse.urlsplit(url).query).get("start", [""])[0]
            if chat > 0 and chat in self.people:
                # A private link (e.g. keeping one's place in the queue) is not
                # a question yet.
                self.link(self.people[chat], payload, now)
            for uid in named:
                if uid in self.people:
                    person = self.people[uid]
                    if person.actionable is None:
                        person.actionable = now
                    self.link(person, payload, now)
            if chat < 0 and payload.startswith("fq"):
                # A queue notice addressed to everyone waiting in the group:
                # about half of those who read it open the bot right away.
                for person in self.people.values():
                    if (
                        person.member and person.responsive and not person.started
                        and not person.notice_decided and person.outcome()[0] == "pending"
                    ):
                        person.notice_decided = True
                        if self.rng.random() < 0.5:
                            self.link(person, payload, now)

    def question(self, person: Person, chat: int, message_id: int, data: str, now: float) -> None:
        if person.actionable is None:
            person.actionable = now
        self.contact(person, now)
        if person.responsive and data not in person.clicked:
            person.clicked.add(data)
            delay = self.rng.uniform(*self.args.answer_delay)
            self.scheduler.at(now + delay, lambda: self.click(person, chat, message_id, data))

    def link(self, person: Person, payload: str, now: float) -> None:
        if person.responsive and payload not in person.opened:
            person.opened.add(payload)
            delay = self.rng.uniform(*self.args.open_delay)
            self.scheduler.at(now + delay, lambda: self.open_bot(person, payload))

    def click(self, person: Person, chat: int, message_id: int, data: str) -> None:
        with self.lock:
            if person.answered is None:
                person.answered = time.monotonic()
        self.inject({"callback_query": {
            "id": f"cb{next(self.callback_ids)}", "from": user_obj(person.id),
            "chat_instance": "floodsim", "data": data,
            "message": {
                "message_id": message_id, "date": int(time.time()),
                "chat": chat_obj(chat), "from": bot_user(),
            },
        }})

    def open_bot(self, person: Person, payload: str) -> None:
        with self.lock:
            person.started = True
        text = f"/start {payload}"
        self.inject({"message": {
            "message_id": self.next_message(person.id), "from": user_obj(person.id),
            "chat": chat_obj(person.id), "date": int(time.time()),
            "text": text, "entities": command(text),
        }})

    def member_update(self, person: Person, old: str, new: str, actor: dict) -> dict:
        user = user_obj(person.id)
        joined = {"user": user, "status": new}
        if new == "restricted":
            joined.update({"is_member": True, "until_date": 0, **ALL_PERMISSIONS, "can_send_messages": False})
        return {"chat_member": {
            "chat": chat_obj(FLOOD_CHAT), "from": actor, "date": int(time.time()),
            "old_chat_member": {"user": user, "status": old}, "new_chat_member": joined,
        }}

    def service_join(self, person: Person) -> dict:
        user = user_obj(person.id)
        return {"message": {
            "message_id": self.next_message(FLOOD_CHAT), "from": user,
            "chat": chat_obj(FLOOD_CHAT), "date": int(time.time()), "new_chat_members": [user],
        }}

    def arrive(self, person: Person) -> None:
        with self.lock:
            person.arrived = time.monotonic()
            person.request_open = person.kind == "request"
            person.member = person.kind == "direct"
        user = user_obj(person.id)
        if person.kind == "request":
            self.inject({"chat_join_request": {
                "chat": chat_obj(FLOOD_CHAT), "from": user, "user_chat_id": person.id,
                "date": int(time.time()),
                "invite_link": {
                    "invite_link": "https://t.me/+floodsim", "creator": user_obj(OWNER, "群主"),
                    "creates_join_request": True, "is_primary": False, "is_revoked": False,
                },
            }})
        else:
            self.inject(self.member_update(person, "left", "member", user))
            self.inject(self.service_join(person))

    def probe(self) -> None:
        now = time.monotonic()
        with self.lock:
            self.probes["private"].append(now)
            self.probes["group"].append(now)
        self.inject({"message": {
            "message_id": self.next_message(OWNER), "from": user_obj(OWNER, "群主"),
            "chat": chat_obj(OWNER), "date": int(time.time()), "text": "/id", "entities": command("/id"),
        }})
        self.inject({"message": {
            "message_id": self.next_message(CONTROL_CHAT), "from": user_obj(CONTROL_MEMBER, "老成员"),
            "chat": chat_obj(CONTROL_CHAT), "date": int(time.time()), "text": "/id",
            "entities": command("/id"),
        }})

    def match_probe(self, chat: int, text: str, now: float) -> None:
        key, who = {OWNER: ("private", OWNER), CONTROL_CHAT: ("group", CONTROL_MEMBER)}.get(chat, (None, 0))
        if key and self.probes[key] and str(who) in (text or ""):
            sent = self.probes[key].pop(0)
            self.latency[key].append(now - sent)
            self.timeline[key].append((sent, now - sent))

    # -- platform methods with state ------------------------------------

    def m_getMe(self, body, now):
        return bot_user()

    def m_getWebhookInfo(self, body, now):
        return {"url": "", "has_custom_certificate": False, "pending_update_count": 0}

    def m_getChat(self, body, now):
        chat = to_int(body.get("chat_id"))
        if chat > 0:
            return chat_obj(chat)
        return {**chat_obj(chat), "permissions": dict(ALL_PERMISSIONS), "accent_color_id": 0, "max_reaction_count": 11}

    def m_getChatMemberCount(self, body, now):
        return 2 + sum(1 for p in self.people.values() if p.member)

    def m_getChatAdministrators(self, body, now):
        return [
            {"status": "creator", "user": user_obj(OWNER, "群主"), "is_anonymous": False},
            {"status": "administrator", "user": bot_user(), **ADMIN_RIGHTS},
        ]

    def m_getChatMember(self, body, now):
        uid = to_int(body.get("user_id"))
        if uid == BOT_ID:
            return {"status": "administrator", "user": bot_user(), **ADMIN_RIGHTS}
        if uid == OWNER:
            return {"status": "creator", "user": user_obj(OWNER, "群主"), "is_anonymous": False}
        person = self.people.get(uid)
        if person is None:
            return {"status": "member", "user": user_obj(uid)}
        if not person.member:
            return {"status": "left", "user": user_obj(uid)}
        if person.muted:
            return {
                "status": "restricted", "user": user_obj(uid), "is_member": True, "until_date": 0,
                **ALL_PERMISSIONS, "can_send_messages": False,
            }
        return {"status": "member", "user": user_obj(uid)}

    def m_approveChatJoinRequest(self, body, now):
        person = self.people.get(to_int(body.get("user_id")))
        if person is None or not person.request_open:
            return True
        person.request_open = False
        person.member = True
        person.approved_at = now
        update = self.member_update(person, "left", "restricted" if person.muted else "member", bot_user())
        self.scheduler.at(now + 0.2, lambda: self.inject(update))
        self.scheduler.at(now + 0.2, lambda: self.inject(self.service_join(person)))
        return True

    def m_declineChatJoinRequest(self, body, now):
        person = self.people.get(to_int(body.get("user_id")))
        if person is not None and person.request_open:
            person.request_open = False
            person.declined_at = now
        return True

    def m_restrictChatMember(self, body, now):
        person = self.people.get(to_int(body.get("user_id")))
        permissions = parse_json(body.get("permissions")) or {}
        if person is not None:
            if permissions.get("can_send_messages") is False:
                person.muted = person.was_muted = True
            elif permissions.get("can_send_messages") is True and person.muted:
                person.muted = False
                person.unmuted_at = now
        return True

    def m_banChatMember(self, body, now):
        person = self.people.get(to_int(body.get("user_id")))
        if person is not None and person.banned_at is None:
            person.banned_at = now
            person.member = False
        return True


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def reply(self, status: int, payload: dict) -> None:
        data = json.dumps(payload, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.reply(404, {"ok": False, "error_code": 404, "description": "Not Found"})

    def do_POST(self):
        sim: Sim = self.server.sim
        raw = self.rfile.read(to_int(self.headers.get("Content-Length")))
        found = re.match(r"^/bot[^/]+/([A-Za-z]+)$", self.path)
        if not found:
            return self.reply(404, {"ok": False, "error_code": 404, "description": "Not Found"})
        method = found.group(1)
        ctype = self.headers.get("Content-Type", "")
        if ctype.startswith("multipart/form-data"):
            body = parse_multipart(raw, ctype)
        else:
            body = parse_json(raw.decode("utf-8", "replace") or "{}") or {}
        if method != "getUpdates":
            low, high = sim.args.latency
            time.sleep(sim.rng.uniform(low, high))
        status, payload = sim.call(method, body)
        self.reply(status, payload)


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Database:
    """A throwaway database in the isolated local test cluster. The connection
    details come from the private file and are never printed."""

    def __init__(self):
        url = urllib.parse.urlsplit((ROOT / "artifacts/postgres-test-url-v2").read_text().strip())
        self.user = url.username
        self.host = urllib.parse.parse_qs(url.query)["host"][0]
        self.port = str(url.port)
        self.name = f"gouer_flood_{int(time.time())}"
        subprocess.run(
            [PG / "createdb", "-h", self.host, "-p", self.port, "-U", self.user, self.name],
            check=True,
        )
        self.url = url._replace(path=f"/{self.name}").geturl()

    def sql(self, statement: str) -> str:
        done = subprocess.run(
            [PG / "psql", "-h", self.host, "-p", self.port, "-U", self.user, "-d", self.name,
             "-v", "ON_ERROR_STOP=1", "-qAt", "-c", statement],
            check=True, capture_output=True, text=True,
        )
        return done.stdout.strip()

    def drop(self) -> None:
        subprocess.run(
            [PG / "dropdb", "-h", self.host, "-p", self.port, "-U", self.user, self.name],
            check=False,
        )


class Bot:
    """The real service, restarted like the container is (restart: unless-stopped)."""

    def __init__(self, binary: Path, env: dict, workdir: Path):
        self.binary, self.env, self.workdir = binary, env, workdir
        self.log = open(workdir / "bot.log", "w", encoding="utf-8")
        self.proc: subprocess.Popen | None = None
        self.stopping = False
        self.exits: list[tuple[float, int]] = []
        self.lines = 0
        self.per_minute: Counter = Counter()
        self.messages: Counter = Counter()
        self.levels: Counter = Counter()
        self.lock = threading.Lock()

    def start(self) -> None:
        self.proc = subprocess.Popen(
            [str(self.binary), "serve"], env=self.env, cwd=self.workdir,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8",
        )
        threading.Thread(target=self.pump, args=(self.proc,), daemon=True).start()

    def pump(self, proc: subprocess.Popen) -> None:
        for line in proc.stdout:
            self.log.write(line)
            with self.lock:
                self.lines += 1
                self.per_minute[int(time.monotonic() // 60)] += 1
                try:
                    record = json.loads(line)
                    self.messages[record.get("fields", {}).get("message", "")] += 1
                    self.levels[record.get("level", "")] += 1
                except ValueError:
                    self.messages["(not json)"] += 1
        code = proc.wait()
        if not self.stopping:
            self.exits.append((time.monotonic(), code))
            time.sleep(2)
            if not self.stopping:
                self.start()

    def stop(self) -> None:
        self.stopping = True
        if self.proc and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGTERM)
            try:
                self.proc.wait(timeout=70)
            except subprocess.TimeoutExpired:
                self.proc.kill()
        self.log.flush()


def main() -> int:
    parser = argparse.ArgumentParser(description="入群洪水壓力測試（只用本機假 Telegram 與測試庫）")
    parser.add_argument("--binary", required=True, type=Path, help="要測的 gouer 執行檔")
    parser.add_argument("--kind", choices=["request", "direct"], default="request",
                        help="request＝申請入群，direct＝直接進群")
    parser.add_argument("--count", type=int, default=1000, help="新人數")
    parser.add_argument("--spread", type=float, default=60.0, help="新人在幾秒內全部到達")
    parser.add_argument("--responsive", type=float, default=0.7, help="會回應的比例")
    parser.add_argument("--timeout", type=int, default=120, help="群的驗證時限（秒）")
    parser.add_argument("--place", choices=["private", "group"], default="private",
                        help="驗證位置：私聊或群內")
    parser.add_argument("--latency", type=float, nargs=2, default=[0.2, 0.4],
                        help="每次呼叫 Telegram 的來回秒數範圍（正式主機實測約 0.3–0.45）")
    parser.add_argument("--answer-delay", type=float, nargs=2, default=[3.0, 30.0],
                        help="真人看到題目後幾秒作答")
    parser.add_argument("--open-delay", type=float, nargs=2, default=[3.0, 20.0],
                        help="真人看到連結後幾秒打開機器人")
    parser.add_argument("--probe-every", type=float, default=5.0, help="探針間隔秒數")
    parser.add_argument("--max-minutes", type=float, default=40.0, help="最長跑幾分鐘")
    parser.add_argument("--seed", type=int, default=20261001)
    parser.add_argument("--workdir", type=Path, required=True, help="日誌與報告放哪裡（不要放在 repo 裡）")
    parser.add_argument("--keep-db", action="store_true", help="跑完保留臨時資料庫")
    args = parser.parse_args()

    args.workdir.mkdir(parents=True, exist_ok=True)
    sim = Sim(args)
    rng = random.Random(args.seed + 1)
    for n in range(args.count):
        uid = USER_BASE + n + 1
        sim.people[uid] = Person(uid, args.kind, rng.random() < args.responsive)

    server = Server(("127.0.0.1", free_port()), Handler)
    server.sim = sim
    threading.Thread(target=server.serve_forever, daemon=True).start()

    db = Database()
    env = {
        "PATH": os.environ.get("PATH", ""), "HOME": os.environ.get("HOME", ""),
        "DATABASE_URL": db.url, "GOUER_MODE": "polling", "BOT_TOKEN": BOT_TOKEN,
        "TENANT_ID": TENANT, "HEALTH_BIND": f"127.0.0.1:{free_port()}",
        "TELEGRAM_API_BASE": f"http://127.0.0.1:{server.server_address[1]}",
        "GOUER_ACCESS": "all", "GOUER_OWNER_USERS": str(OWNER),
        # As deploy/compose.yaml sets it.
        "GOUER_WATCHDOG_EXIT_SECONDS": "600",
        "RUST_LOG": "gouer=info",
    }
    bot = Bot(args.binary, env, args.workdir)
    started = time.monotonic()
    report: dict = {}
    try:
        bot.start()
        if not sim.polled.wait(120):
            raise SystemExit("機器人兩分鐘內沒有開始收訊息，看 bot.log")
        # The owner makes the bot an administrator of both groups: it binds them.
        for chat in (FLOOD_CHAT, CONTROL_CHAT):
            sim.inject({"my_chat_member": {
                "chat": chat_obj(chat), "from": user_obj(OWNER, "群主"), "date": int(time.time()),
                "old_chat_member": {"user": bot_user(), "status": "left"},
                "new_chat_member": {"user": bot_user(), "status": "administrator", **ADMIN_RIGHTS},
            }})
        for _ in range(60):
            if db.sql(f"SELECT COUNT(*) FROM chats WHERE tenant='{TENANT}' AND active=1") == "2":
                break
            time.sleep(1)
        else:
            raise SystemExit("兩個群沒有綁定成功，看 bot.log")
        verification = {
            "enabled": True, "mode": "button", "place": args.place,
            "timeout_seconds": args.timeout, "auto_pass": False, "timeout_ban": False,
            "block_blacklist": False, "request_fallback": "challenge",
        }
        db.sql(
            "INSERT INTO settings (tenant,chat_id,module,body) VALUES "
            f"('{TENANT}',{FLOOD_CHAT},'verification','{json.dumps(verification)}') "
            "ON CONFLICT (tenant,chat_id,module) DO UPDATE SET body=EXCLUDED.body"
        )
        # Warm-up probes, then the flood with probes all along.
        for _ in range(3):
            sim.probe()
            time.sleep(args.probe_every)
        flood_start = time.monotonic()
        order = list(sim.people.values())
        for index, person in enumerate(order):
            when = flood_start + args.spread * index / max(1, len(order))
            sim.scheduler.at(when, lambda p=person: sim.arrive(p))
        next_probe = flood_start
        next_print = flood_start + 15
        deadline = flood_start + args.max_minutes * 60
        finished_at = None
        while time.monotonic() < deadline:
            now = time.monotonic()
            if now >= next_probe:
                sim.probe()
                next_probe = now + args.probe_every
            with sim.lock:
                outcomes = Counter(p.outcome()[0] for p in sim.people.values())
            if now >= next_print:
                with bot.lock:
                    lines = bot.lines
                print(
                    f"[{now - flood_start:6.0f}s] 結果 {dict(outcomes)} ｜ 429 {sum(sim.limited.values())} "
                    f"｜ 私聊探針 p90 {percentiles(sim.latency['private']).get('p90')}s "
                    f"｜ 群探針 p90 {percentiles(sim.latency['group']).get('p90')}s ｜ 日誌 {lines} 行 "
                    f"｜ 重啟 {len(bot.exits)}",
                    flush=True,
                )
                next_print = now + 15
            if outcomes.get("pending", 0) == 0 and now > flood_start + args.spread + 5:
                finished_at = now
                # A few more probes after the last person is settled.
                time.sleep(args.probe_every * 2)
                break
            time.sleep(0.5)
        end = time.monotonic()
        report = summarize(sim, bot, args, flood_start, finished_at, end)
    finally:
        sim.scheduler.stop()
        bot.stop()
        server.shutdown()
        if report:
            (args.workdir / "report.json").write_text(json.dumps(report, ensure_ascii=False, indent=2))
            print_report(report)
        if args.keep_db:
            print(f"保留臨時資料庫：{db.name}")
        else:
            db.drop()
        print(f"總耗時 {time.monotonic() - started:.0f} 秒；日誌 {args.workdir / 'bot.log'}")
    return 0


def summarize(sim: Sim, bot: Bot, args, flood_start: float, finished_at, end: float) -> dict:
    people = list(sim.people.values())
    rows = []
    for p in people:
        outcome, at = p.outcome()
        rows.append((p, outcome, at))
    failed = [(p, at) for p, o, at in rows if o in ("kicked", "declined")]
    unseen = [p for p, at in failed if p.actionable is None or p.actionable > at]
    # Seen, but given less than the group's time limit (5 seconds' slack).
    short = [
        p for p, at in failed
        if p.actionable is not None and p.actionable <= at and at - p.actionable < args.timeout - 5
    ]
    lost_humans = [p for p, at in failed if p.responsive]
    # Answered within the time limit of seeing the question, failed anyway:
    # the answer waited in the bot's queue past the deadline.
    answered_in_time = [
        p for p, at in failed
        if p.answered is not None and p.actionable is not None
        and p.answered - p.actionable <= args.timeout
    ]
    with sim.lock:
        pending_private = [end - t for t in sim.probes["private"]]
        pending_group = [end - t for t in sim.probes["group"]]
    return {
        "scenario": {
            "kind": args.kind, "count": args.count, "spread_s": args.spread,
            "responsive": args.responsive, "timeout_s": args.timeout, "place": args.place,
            "latency_s": args.latency, "binary": str(args.binary),
        },
        "outcomes": dict(Counter(o for _, o, _ in rows)),
        "responsive": sum(1 for p in people if p.responsive),
        "responsive_lost": len(lost_humans),
        "failed_before_seeing_anything": len(unseen),
        "failed_with_less_than_the_time_limit": len(short),
        "failed_after_answering_in_time": len(answered_in_time),
        "arrival_to_first_contact_s": percentiles(
            [p.first_contact - p.arrived for p in people if p.first_contact is not None]
        ),
        "arrival_to_question_or_notice_s": percentiles(
            [p.actionable - p.arrived for p in people if p.actionable is not None]
        ),
        "arrival_to_pass_s": percentiles(
            [at - p.arrived for p, o, at in rows if o == "passed" and at is not None]
        ),
        "probe_private_s": percentiles(sim.latency["private"]),
        "probe_group_s": percentiles(sim.latency["group"]),
        "probes_unanswered": {"private": len(pending_private), "group": len(pending_group)},
        # Probes over 2 seconds: [seconds into the flood, seconds waited].
        "probes_slow": {
            key: [
                [round(sent - flood_start, 1), round(waited, 2)]
                for sent, waited in sim.timeline[key] if waited > 2
            ][:60]
            for key in ("private", "group")
        },
        "telegram_calls": dict(sim.calls.most_common()),
        "rate_limited_429": dict(sim.limited),
        "forbidden_403": dict(sim.forbidden),
        "group_messages_in_flood_group": sim.group_sends.get(FLOOD_CHAT, 0),
        "bot_log_lines": bot.lines,
        "bot_log_lines_peak_minute": max(bot.per_minute.values()) if bot.per_minute else 0,
        "bot_log_top_messages": dict(bot.messages.most_common(8)),
        "bot_log_levels": dict(bot.levels),
        "bot_restarts": len(bot.exits),
        "all_settled_after_s": round(finished_at - flood_start, 1) if finished_at else None,
        "run_s": round(end - flood_start, 1),
    }


def print_report(r: dict) -> None:
    s = r["scenario"]
    print("\n==== 入群洪水壓力測試結果 ====")
    print(f"情境：{s['count']} 人在 {s['spread_s']:.0f} 秒內{'申請入群' if s['kind'] == 'request' else '直接進群'}；"
          f"驗證位置 {s['place']}、時限 {s['timeout_s']} 秒；會回應 {r['responsive']} 人")
    print(f"結果：{r['outcomes']}")
    print(f"會回應的真人被拒或被踢：{r['responsive_lost']}")
    print(f"還沒看到題目或提示就被判失敗：{r['failed_before_seeing_anything']}")
    print(f"看到後不到時限就被判失敗：{r['failed_with_less_than_the_time_limit']}")
    print(f"在時限內答了題卻被判失敗：{r['failed_after_answering_in_time']}")
    print(f"到達→看到題目或提示（秒）：{r['arrival_to_question_or_notice_s']}")
    print(f"到達→通過（秒）：{r['arrival_to_pass_s']}")
    print(f"業主私聊 /id 延遲（秒）：{r['probe_private_s']}；沒回：{r['probes_unanswered']['private']}")
    print(f"其他群 /id 延遲（秒）：{r['probe_group_s']}；沒回：{r['probes_unanswered']['group']}")
    print(f"429 限流：{r['rate_limited_429']}；403 私訊被拒：{r['forbidden_403']}")
    print(f"洪水群裡的機器人訊息：{r['group_messages_in_flood_group']} 則")
    print(f"日誌：{r['bot_log_lines']} 行（最多一分鐘 {r['bot_log_lines_peak_minute']} 行）；重啟 {r['bot_restarts']} 次")
    print(f"全部結束：{r['all_settled_after_s']} 秒（整場 {r['run_s']} 秒）")


if __name__ == "__main__":
    sys.exit(main())
