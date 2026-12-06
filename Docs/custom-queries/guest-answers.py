#!/usr/bin/env python3
"""訪客機器人廣告查詢：誰點名了機器人、回覆到了幾則、哪些編號沒送到機器人、補刪了什麼。

用法（全部只讀，放在唯讀交易裡）：
    python3 Docs/custom-queries/guest-answers.py                # 正式主機、最近 2 天
    python3 Docs/custom-queries/guest-answers.py --days 5
    python3 Docs/custom-queries/guest-answers.py --host "$GOUER_SSH_HOST" --days 1
    python3 Docs/custom-queries/guest-answers.py --at "2026-10-06 12:44" # 只看這個北京時間前後 3 分鐘

輸出有群編號、成員編號與機器人帳號：只在對話裡講彙總，不要整段貼到公開的地方。
說明見同資料夾的「訪客機器人廣告查詢.md」。
"""
import os
import argparse
import collections
import datetime
import json
import re
import subprocess
import sys

CALLED = 3  # 一則訊息最多叫出三個訪客機器人（Telegram 的規定）
CN = datetime.timezone(datetime.timedelta(hours=8))


def psql(host, sql):
    remote = (
        "docker exec -i --user postgres gouer-rust-db-1 sh -c "
        "'export PGPASSWORD=\"$GOUER_DB_PASSWORD\"; exec psql -X -U gouer -d gouer -tA'"
    )
    done = subprocess.run(
        ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=20", host, remote],
        input=f"BEGIN READ ONLY;\n{sql}\nROLLBACK;\n",
        capture_output=True,
        text=True,
        timeout=300,
    )
    if done.returncode != 0:
        sys.exit(f"查詢失敗：{done.stderr.strip()[:300]}")
    return [json.loads(line) for line in done.stdout.splitlines() if line.startswith("{")]


def when(seconds):
    return datetime.datetime.fromtimestamp(seconds, CN).strftime("%m-%d %H:%M:%S")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--host", default=os.environ.get("GOUER_SSH_HOST", ""), help="主機的 ssh 別名（預設讀環境變數 GOUER_SSH_HOST）")
    parser.add_argument("--days", type=float, default=2, help="往回看幾天")
    parser.add_argument("--at", help="只看這個北京時間前後 3 分鐘，例如 '2026-10-06 12:44'")
    args = parser.parse_args()
    now = datetime.datetime.now(CN)
    since = now - datetime.timedelta(days=args.days)
    until = now
    if args.at:
        middle = datetime.datetime.strptime(args.at, "%Y-%m-%d %H:%M").replace(tzinfo=CN)
        since, until = middle - datetime.timedelta(minutes=3), middle + datetime.timedelta(minutes=3)
    lo, hi = int(since.timestamp() * 1000), int(until.timestamp() * 1000)
    window = f"received_at_ms BETWEEN {lo} AND {hi}"

    # 這段時間每一則群訊息：編號、時間、誰發的、是不是訪客機器人的回覆、點名了哪些機器人
    rows = psql(
        args.host,
        f"""
SELECT jsonb_build_object(
  'chat', (b #>> '{{message,chat,id}}')::bigint, 'title', b #>> '{{message,chat,title}}',
  'kind', b #>> '{{message,chat,type}}', 'id', (b #>> '{{message,message_id}}')::bigint,
  'date', (b #>> '{{message,date}}')::bigint, 'from', (b #>> '{{message,from,id}}')::bigint,
  'bot', COALESCE(b #>> '{{message,from,is_bot}}','false') = 'true',
  'name', b #>> '{{message,from,username}}',
  'caller', COALESCE(b #>> '{{message,guest_bot_caller_user,id}}', b #>> '{{message,guest_bot_caller_chat,id}}'),
  'text', left(COALESCE(b #>> '{{message,text}}', b #>> '{{message,caption}}', ''), 200))::text
FROM (SELECT body::jsonb AS b FROM update_archive WHERE {window} AND body LIKE '{{"message"%') u
WHERE b ? 'message' AND (b #>> '{{message,chat,type}}') = 'supergroup';""",
    )
    chats = collections.defaultdict(dict)
    titles = {}
    for row in rows:
        chats[row["chat"]][row["id"]] = row
        titles[row["chat"]] = row["title"]
    busy = [chat for chat, seen in chats.items() if any(m["caller"] for m in seen.values())]
    if not busy:
        print("這段時間沒有收到訪客機器人的回覆。")
        return
    listed = ",".join(str(chat) for chat in busy)
    # 機器人自己發出去的訊息編號（才分得出「沒送到」和「自己發的」）
    own = collections.defaultdict(set)
    for row in psql(
        args.host,
        f"""
SELECT jsonb_build_object('chat', chat_id, 'id', (result::jsonb #>> '{{response,message_id}}')::bigint)::text
FROM jobs WHERE kind='telegram' AND chat_id IN ({listed}) AND due_at >= {lo // 1000 - 172800}
  AND state IN ('done','delivered') AND result LIKE '%"message_id"%'
  AND (result::jsonb #>> '{{response,message_id}}') IS NOT NULL;""",
    ):
        own[row["chat"]].add(row["id"])
    # 機器人被封禁或禁言的紀錄（誰做的）
    bans = psql(
        args.host,
        f"""
SELECT jsonb_build_object('at', received_at_ms/1000, 'chat', (b #>> '{{chat_member,chat,id}}')::bigint,
  'by', b #>> '{{chat_member,from,first_name}}', 'by_bot', COALESCE(b #>> '{{chat_member,from,is_bot}}','false')='true',
  'bot', b #>> '{{chat_member,new_chat_member,user,username}}', 'status', b #>> '{{chat_member,new_chat_member,status}}')::text
FROM (SELECT received_at_ms, body::jsonb AS b FROM update_archive WHERE {window} AND body LIKE '%chat_member%') u
WHERE b ? 'chat_member' AND (b #>> '{{chat_member,new_chat_member,user,is_bot}}')='true'
  AND (b #>> '{{chat_member,new_chat_member,status}}') IN ('kicked','restricted') ORDER BY received_at_ms;""",
    )
    # 補刪紀錄（1.1 補三十二部署後才有）
    swept = psql(
        args.host,
        f"""
SELECT jsonb_build_object('at', created_at, 'chat', chat_id, 'body', body::jsonb)::text FROM audit_log
WHERE action='guest_swept' AND created_at BETWEEN {lo // 1000} AND {hi // 1000} ORDER BY created_at;""",
    )

    print(f"查詢範圍（北京時間）：{when(lo // 1000)} ～ {when(hi // 1000)}，主機 {args.host}\n")
    print("一、各群的訪客機器人回覆")
    for chat in busy:
        seen = chats[chat]
        answers = [m for m in seen.values() if m["caller"]]
        bots = {m["name"] for m in answers}
        print(f"  {titles[chat]}（{chat}）：{len(answers)} 則回覆、{len(bots)} 個機器人")

    print("\n二、點名了機器人、回覆卻沒到齊的事件（「沒送到」＝有這個編號，但機器人沒收到、也不是它自己發的）")
    found = 0
    for chat in busy:
        seen = chats[chat]
        top = max(seen)
        for call in sorted(seen.values(), key=lambda m: m["id"]):
            if call["bot"] or call["caller"]:
                continue
            named = sorted({n.lower() for n in re.findall(r"@([A-Za-z0-9_]{2,}bot)\b", call["text"], re.I)})
            if not named:
                continue
            answers = [
                m for m in seen.values()
                if m["caller"] and int(m["caller"]) == call["from"] and call["id"] < m["id"] and 0 <= m["date"] - call["date"] <= 20
            ]
            shown = {(m["name"] or "").lower() for m in answers}
            missing = min(len(named), CALLED) - len(shown)
            if missing <= 0:
                continue
            last = max([m["id"] for m in answers] + [call["id"]])
            never = [
                n for n in range(call["id"] + 1, min(last + CALLED, top) + 1)
                if n not in seen and n not in own[chat]
            ]
            if not answers and not never:
                continue  # 點名的機器人都沒出聲（多半已被封禁）
            found += 1
            print(
                f"  {when(call['date'])} {titles[chat]} 觸發訊息 {call['id']}：點名 {len(named)} 個、"
                f"收到 {len(shown)} 個；沒送到的編號 {never or '無'}；沒出現的機器人 {[n for n in named if n not in shown]}"
            )
    if not found:
        print("  沒有。")

    print("\n三、機器人被封禁（kicked）或禁言（restricted）的紀錄")
    for row in bans:
        who = "機器人" if row["by_bot"] else "管理員"
        print(f"  {when(row['at'])} {titles.get(row['chat'], row['chat'])}：{who}「{row['by']}」→ @{row['bot']} {row['status']}")
    if not bans:
        print("  沒有。")

    print("\n四、補刪紀錄（機器人事後補刪的「沒送到」訊息）")
    for row in swept:
        print(f"  {when(row['at'])} {titles.get(row['chat'], row['chat'])}：補刪 {row['body'].get('messages')}（這一波的第一則回覆 {row['body'].get('burst')}）")
    if not swept:
        print("  沒有（1.1 補三十二部署前不會有）。")


if __name__ == "__main__":
    main()
