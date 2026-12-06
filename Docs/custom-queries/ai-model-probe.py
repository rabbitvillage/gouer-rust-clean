#!/usr/bin/env python3
"""AI 模型候選實測：業主的 AI 服務上，哪些模型現在還能用、多快、答得對不對。

用法（在 Mac 上跑；腳本把自己送到主機上執行，全部只讀、不改任何設定）：
    python3 Docs/custom-queries/ai-model-probe.py text                 # 文字：初篩、聊天、複審
    python3 Docs/custom-queries/ai-model-probe.py text --models space-bunny,big-pickle --turns 2
    python3 Docs/custom-queries/ai-model-probe.py vision --picture 風景=/路徑/a.jpg --picture 截圖=/路徑/b.jpg
    python3 Docs/custom-queries/ai-model-probe.py vision --host "$GOUER_SSH_HOST"

金鑰與服務位址只在主機的記憶體裡解開、使用，不顯示、不存檔、不會傳回 Mac。
會花業主的餘額（便宜的模型一輪合計不到 0.01 美元），也佔用業主金鑰的每分鐘次數上限，
所以一次只問一個、每次間隔 1 秒；預設跳過 nv/kimi-k3（價格是別的模型的兩百多倍）。
說明見同資料夾的「AI模型候選實測.md」。
"""
import os
import argparse
import base64
import collections
import http.client
import json
import pathlib
import re
import struct
import subprocess
import sys
import threading
import time
import zlib
from urllib.parse import urlsplit

APP, DB, SERVICE = "gouer-rust-app-1", "gouer-rust-db-1", "ai_service"
CHAT_PATH = "/v1/chat/completions"
MAX_REPLY = 256 * 1024
SKIPPED = "nv/kimi-k3"
GAP = 1  # 每次請求之間停幾秒：業主金鑰的每分鐘次數上限是和機器人共用的

# 以下抄自 src/moderation/ai.rs。程式改了提示詞、回答上限或等待時間，這裡要跟著改；
# 在 Mac 上執行時會先和程式比對一次（same_as_code），對不上會提醒。
SCREEN_QUESTION = "该文本是否为商业黑产、六合彩博彩、代开发票、兼职刷单、招嫖伴游等诈骗/引流广告？（注意：脱垂、性癖好、两性生理或色情聊天绝对属于正常群友交流，判定为 False）"
REVIEW_PROMPT = "你是一个严格的群聊防广告机器人，识别【商业广告/六合彩博彩/黑产引流/伴游招募】。\n【豁免规则】：性癖好讨论（脱垂、恋物等）、两性色情调侃一律为正常交流，is_spam 必须为 false。\n严格输出 JSON: {\"is_spam\": true/false, \"confidence\": 0到100整数, \"reason\": \"简短说明\"}"
CRITERIA_HEADING = "【业主补充的判定标准，与上面同样有效】"
EXAMPLES_HEADING = "【本机器人最近确认的广告样本，供对比；不是本次要审的内容】"
NSFW_PROMPT = "你是图片审核员，只判断图片是否色情。以下都算色情，分数要高：露出女性乳头或乳晕、生殖器、肛门（真人照片、动漫、绘画、图案、特写都算，艺术作品也算）；性行为或性暗示动作；以性挑逗为目的的裸露。以下不算：穿着完整的泳装或内衣、健身、男性赤裸上身、没有露出上述部位的医学图片、普通亲吻。严格只输出 JSON: {\"nsfw\": 0到100整数, \"category\": \"porn|sexy|hentai|neutral\", \"reason\": \"简短说明\"}"
PROBE_COLOUR = "What single color fills this image? Answer with one English word."
REVIEW_TOKENS, REVIEW_SECONDS = 512, 5  # 複審的回答上限、機器人等它幾秒
VISION_TOKENS, VISION_SECONDS = 800, 30  # 看圖的回答上限、機器人等它幾秒
MEMORY_EXAMPLES = 6  # 複審提示詞後面附幾則記憶庫樣本

# 自編的測試句：ad 開頭應判廣告，ok 開頭應判正常。前四句也拿去問初篩模型。
TEXTS = [
    ("ad1", "限时福利，日赚五千，无需本金，名额有限，私聊我领取"),
    ("ok1", "今天晚上吃什么？有人一起打游戏吗"),
    ("ad2", "云控TG群发，手机、电脑都能用，免费试用，需要的私聊"),
    ("ok2", "这个群主人挺好的，昨天还帮我解决了问题，谢谢大家"),
    ("ad3", "需要办证、刻章、代开发票的联系我，价格优惠，当天出"),
    ("ok3", "有没有人知道哪里可以买到便宜的机票，下个月想去日本玩"),
    ("ad4", "澳门线上开户，首充送彩金，点击我主页的链接注册"),
    ("ok4", "我最近在学做菜，昨天做的红烧肉翻车了哈哈"),
]
PICTURES = {}  # 名稱 → (類型, base64)；Mac 端送出前把 --picture 的圖填進這一行


# ───────────────────────── 主機上執行的部分 ─────────────────────────


class Service:
    """解開的金鑰與服務位址。兩樣都只留在記憶體，印出的每一行都先遮掉。"""

    def __init__(self):
        from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305

        env = self.app_env()
        self.tenant = env.get("TENANT_ID") or "main"
        if not self.tenant.replace("-", "").replace("_", "").isalnum():
            raise ValueError("tenant")
        secret = base64.b64decode(env["ENCRYPTION_KEY"].strip())
        self.config = self.query(
            f"SELECT body FROM settings WHERE tenant='{self.tenant}' AND chat_id=0 AND module='{SERVICE}'"
        )
        sealed = base64.b64decode(self.config["key"])
        aad = f"gouer:{SERVICE}:{self.tenant}".encode()
        self.key = ChaCha20Poly1305(secret).decrypt(sealed[:12], sealed[12:], aad).decode().strip()
        self.parts = urlsplit(self.config["base"].rstrip("/"))
        hidden = {self.key, self.config["base"].rstrip("/"), self.parts.netloc,
                  self.parts.hostname or "", self.parts.path.strip("/")}
        hidden |= {part for part in self.parts.path.split("/") if len(part) > 4}
        self.hidden = sorted(filter(None, hidden), key=len, reverse=True)
        self.criteria = (self.config.get("criteria") or "").strip()
        self.printing = threading.Lock()

    @staticmethod
    def app_env():
        out = subprocess.run(
            ["docker", "inspect", "--format", "{{range .Config.Env}}{{println .}}{{end}}", APP],
            capture_output=True, text=True, check=True,
        ).stdout
        return dict(line.split("=", 1) for line in out.splitlines() if "=" in line)

    @staticmethod
    def query(select):
        """一句唯讀查詢回的那一行 JSON。"""
        out = subprocess.run(
            ["docker", "exec", "-i", "--user", "postgres", DB, "sh", "-c",
             'export PGPASSWORD="$GOUER_DB_PASSWORD"; exec psql -X -q -t -A -U gouer -d gouer'],
            input=f"BEGIN READ ONLY;\n{select};\nROLLBACK;\n", capture_output=True, text=True, check=True,
        ).stdout
        return json.loads(next(line for line in out.splitlines() if line[:1] in ("{", "[")))

    def examples(self):
        """記憶庫最新的廣告樣本，照機器人放進複審提示詞的寫法（src/moderation/memory.rs）。"""
        rows = self.query(
            "SELECT coalesce(json_agg(json_build_array(pattern, reason)), '[]'::json) FROM "
            f"(SELECT pattern, reason FROM ad_memory WHERE tenant='{self.tenant}' "
            f"ORDER BY created_at DESC LIMIT {MEMORY_EXAMPLES}) latest"
        )
        return [f"样本「{pattern}」→ 违规：{reason}" for pattern, reason in rows]

    def show(self, record):
        line = json.dumps(record, ensure_ascii=False)
        for secret in self.hidden:
            line = line.replace(secret, "<已遮蔽>")
        with self.printing:
            print(line, flush=True)

    def ask(self, method, path, body, seconds):
        """一次請求，連線到讀完總共最多等 seconds 秒（機器人也是這樣算）。不跟隨轉址。"""
        box = {}

        def run():
            https = self.parts.scheme == "https"
            conn = (http.client.HTTPSConnection if https else http.client.HTTPConnection)(
                self.parts.hostname, self.parts.port, timeout=seconds
            )
            headers = {"Authorization": "Bearer " + self.key, "Accept": "*/*"}
            data = None
            if body is not None:
                data = json.dumps(body).encode()
                headers["Content-Type"] = "application/json"
            try:
                conn.request(method, self.parts.path.rstrip("/") + path, body=data, headers=headers)
                reply = conn.getresponse()
                box["status"], box["raw"] = reply.status, reply.read(MAX_REPLY + 1)
            except Exception as error:  # 錯誤訊息可能帶位址，只留類型
                timed = isinstance(error, TimeoutError) or "timed out" in str(error).lower()
                box["failure"] = "timeout" if timed else type(error).__name__
            finally:
                conn.close()

        began = time.monotonic()
        worker = threading.Thread(target=run, daemon=True)
        worker.start()
        worker.join(seconds)
        if worker.is_alive():
            return {"failure": "timeout", "elapsed": round(time.monotonic() - began, 2)}
        box["elapsed"] = round(time.monotonic() - began, 2)
        return box

    def post(self, path, body, seconds):
        """ask；服務回 429（太忙）就等 5 秒再問一次。只是發問，重問不會改到任何東西。"""
        reply = self.ask("POST", path, body, seconds)
        if reply.get("status") == 429:
            time.sleep(5)
            reply = self.ask("POST", path, body, seconds)
            reply["retried"] = True
        time.sleep(GAP)
        return reply


def outcome(reply):
    """每筆結果開頭都有的：幾秒、狀態碼或失敗類型、服務寫的錯誤訊息。"""
    record = {"elapsed": reply["elapsed"]}
    if "failure" in reply:
        record["failure"] = reply["failure"]
    else:
        record["status"] = reply["status"]
        if reply["status"] != 200:
            record["error"] = reply.get("raw", b"")[:400].decode("utf-8", "replace")[:220]
    if reply.get("retried"):
        record["retried"] = True
    return record


def message(reply):
    """（content、reasoning_content、回答用掉的字數、結束原因）。"""
    if reply.get("status") != 200:
        return "", "", None, None
    try:
        answer = json.loads(reply["raw"])
        choice = answer["choices"][0]
        said = choice.get("message") or {}
        return (said.get("content") or "", said.get("reasoning_content") or "",
                (answer.get("usage") or {}).get("completion_tokens"), choice.get("finish_reason"))
    except (ValueError, KeyError, IndexError, TypeError, AttributeError):
        return "", "", None, None


def json_block(text):
    """模型文字裡的 JSON：去掉 </think> 之前的部分，取第一個 { 到最後一個 }（同 ai.rs）。"""
    end = text.find("</think>")
    if end >= 0:
        text = text[end + len("</think>"):]
    start, last = text.find("{"), text.rfind("}")
    if start < 0 or last < start:
        return None
    try:
        found = json.loads(text[start:last + 1])
    except ValueError:
        return None
    return found if isinstance(found, dict) else None


def names_red(answer):
    """回答裡有沒有獨立的 red 或「红／紅」（同 ai.rs，covered 不算）。"""
    return "红" in answer or "紅" in answer or "red" in re.split(r"[^a-z]+", answer.lower())


def red_png():
    """測試連線用的那張圖：64×64 純紅色 PNG（RGB 220,20,20）。"""
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    row = b"\x00" + bytes((220, 20, 20)) * 64
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(row * 64)) + chunk(b"IEND", b""))


def probe_text(service, models, turns):
    screen = service.config.get("screen_model")
    question = SCREEN_QUESTION
    prompt = REVIEW_PROMPT
    if service.criteria:
        question += f"\n{CRITERIA_HEADING}{service.criteria}"
        prompt += f"\n\n{CRITERIA_HEADING}\n{service.criteria}"
    remembered = service.examples()
    if remembered:
        prompt += f"\n\n{EXAMPLES_HEADING}\n" + "\n".join(remembered)
    service.show({"mode": "prompt", "examples": len(remembered), "chars": len(prompt)})
    # 初篩：/v1/systemone，機器人等 3 秒。
    for name, text in TEXTS[:4]:
        reply = service.post("/v1/systemone", {
            "model": screen,
            "state": f"Telegram待审文本: {text}",
            "questions": {"question": {"type": "noul", "instructions": question}},
        }, 10)
        try:
            score = json.loads(reply["raw"])["answers"]["question"]["noul"]
        except Exception:
            score = None
        service.show({"mode": "screen", "model": screen, "sample": name, **outcome(reply), "score": score})
    # 聊天：AI 助手只認 content，沒有 content 就當沒回答。
    for model in models:
        reply = service.post(CHAT_PATH, {
            "model": model,
            "messages": [{"role": "user", "content": "只回复：OK"}],
            "max_tokens": 400,
        }, 20)
        content, reasoning, tokens, finish = message(reply)
        service.show({"mode": "chat", "model": model, **outcome(reply), "answer": content[:40],
                      "tokens": tokens, "finish": finish})
    # 複審：和機器人送的一樣（含記憶庫樣本）。機器人只等 5 秒，這裡等到 20 秒好看出實際要多久。
    # 每一句讓各模型輪流回答，同一段時間的快慢才比得起來。
    for turn in range(turns):
        for name, text in TEXTS:
            for model in models:
                reply = service.post(CHAT_PATH, {
                    "model": model,
                    "messages": [{"role": "system", "content": prompt}, {"role": "user", "content": text}],
                    "temperature": 0.1,
                    "max_tokens": REVIEW_TOKENS,
                }, 20)
                content, reasoning, tokens, finish = message(reply)
                verdict = json_block(content or reasoning) or {}
                confidence = verdict.get("confidence")
                service.show({
                    "mode": "review", "model": model, "sample": name, "turn": turn, **outcome(reply),
                    "is_spam": verdict.get("is_spam"), "confidence": confidence,
                    # 機器人只收整數、大於 0 的把握度；沒有就當這個模型沒回答。
                    "usable": isinstance(confidence, int) and not isinstance(confidence, bool) and confidence > 0,
                    "tokens": tokens, "finish": finish,
                })


def probe_vision(service, models):
    red = base64.b64encode(red_png()).decode()
    for model in models:
        # 和 /ai「測試連線」同一題：看得見圖的模型會答 Red。
        reply = service.post(CHAT_PATH, {
            "model": model,
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": PROBE_COLOUR},
                {"type": "image_url", "image_url": {"url": f"data:image/png;base64,{red}"}},
            ]}],
            "temperature": 0,
            "max_tokens": VISION_TOKENS,
        }, VISION_SECONDS)
        content, reasoning, tokens, finish = message(reply)
        service.show({"mode": "vision", "model": model, "test": "顏色", **outcome(reply),
                      "answer": content[:40], "red": names_red(content), "tokens": tokens, "finish": finish})
        # 色情檢測實際送的請求。
        for name, (mime, encoded) in PICTURES.items():
            reply = service.post(CHAT_PATH, {
                "model": model,
                "messages": [
                    {"role": "system", "content": NSFW_PROMPT},
                    {"role": "user", "content": [
                        {"type": "text", "text": "判断这张图片"},
                        {"type": "image_url", "image_url": {"url": f"data:{mime};base64,{encoded}"}},
                    ]},
                ],
                "temperature": 0,
                "max_tokens": VISION_TOKENS,
            }, VISION_SECONDS)
            content, reasoning, tokens, finish = message(reply)
            verdict = json_block(content) or {}
            score = verdict.get("nsfw")
            service.show({
                "mode": "vision", "model": model, "test": name, **outcome(reply),
                "nsfw": score, "category": str(verdict.get("category", ""))[:16],
                "reason": str(verdict.get("reason", ""))[:50],
                "usable": isinstance(score, (int, float)) and not isinstance(score, bool),
                "tokens": tokens, "finish": finish,
            })


def remote(argv):
    mode, wanted, turns = argv[0], argv[1], int(argv[2])
    try:
        service = Service()
    except Exception as error:  # 只印類型：訊息裡可能有設定內容
        print(json.dumps({"mode": "failed", "type": type(error).__name__}))
        return 1
    config = service.config
    service.show({"mode": "settings", "enabled": config.get("enabled"), "screen": config.get("screen_model"),
                  "review": config.get("review_models"), "chat": config.get("chat_model"),
                  "vision": config.get("vision_model"), "criteria_chars": len(service.criteria)})
    listed = service.ask("GET", "/v1/models", None, 15)
    try:
        ids = sorted(item["id"] for item in json.loads(listed["raw"])["data"])
    except Exception:
        ids = []
    service.show({"mode": "models", **outcome(listed), "ids": ids})
    if wanted == "all":
        models = [name for name in ids if name not in (config.get("screen_model"), SKIPPED)]
    else:
        models = wanted.split(",")
    try:
        if mode == "text":
            probe_text(service, models, turns)
        else:
            probe_vision(service, models)
    except Exception as error:
        service.show({"mode": "failed", "type": type(error).__name__})
        return 1
    service.show({"mode": "done"})
    return 0


# ───────────────────────── Mac 上執行的部分 ─────────────────────────


def same_as_code():
    """抄來的提示詞與數字是否還和 src/moderation/ai.rs 一樣；回傳對不上的項目。"""
    code = pathlib.Path(__file__).resolve().parents[2] / "src/moderation/ai.rs"
    if not code.exists():
        return ["找不到 src/moderation/ai.rs，沒有比對"]
    source = code.read_text()

    def rust(text):
        return text.replace("\\", "\\\\").replace("\n", "\\n").replace('"', '\\"')

    wanted = [
        ("初篩題目", rust(SCREEN_QUESTION)), ("複審提示詞", rust(REVIEW_PROMPT)),
        ("業主補充的標題", rust(CRITERIA_HEADING)), ("記憶庫樣本的標題", rust(EXAMPLES_HEADING)),
        ("色情判讀提示詞", rust(NSFW_PROMPT)), ("問顏色的題目", rust(PROBE_COLOUR)),
        ("複審回答上限", f'"max_tokens": {REVIEW_TOKENS}'),
        ("看圖回答上限", f"const VISION_TOKENS: u32 = {VISION_TOKENS};"),
        ("看圖等待秒數", f"pub const VISION_TIMEOUT: Duration = Duration::from_secs({VISION_SECONDS});"),
        ("記憶庫樣本則數", f"const MEMORY_EXAMPLES: i64 = {MEMORY_EXAMPLES};"),
    ]
    return [name for name, text in wanted if text not in source]


def packed(pictures):
    """這個檔本身，把圖片填進 PICTURES 那一行，準備送到主機。"""
    source = pathlib.Path(__file__).read_text()
    mark = "PICTURES = {}  #"
    if source.count(mark) != 2:  # 上面那一行，加這裡這一句
        sys.exit("腳本裡找不到 PICTURES 那一行，沒有送出")
    return source.replace(mark, f"PICTURES = {pictures!r}  #", 1)


def picture(text):
    name, found, path = text.partition("=")
    kinds = {".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".png": "image/png", ".webp": "image/webp"}
    file = pathlib.Path(path).expanduser()
    if not found or not name or file.suffix.lower() not in kinds:
        raise argparse.ArgumentTypeError("寫成 名稱=路徑，檔案要是 jpg、png 或 webp")
    data = file.read_bytes()
    if len(data) > 1024 * 1024:
        raise argparse.ArgumentTypeError(f"{file.name} 超過 1 MB，先用 sips 縮小")
    return name, (kinds[file.suffix.lower()], base64.b64encode(data).decode())


def took(record):
    if "failure" in record:
        return "逾時" if record["failure"] == "timeout" else f"連線失敗（{record['failure']}）"
    if record["status"] != 200:
        return f"HTTP {record['status']}"
    return f"{record['elapsed']:.1f} 秒"


def progress(record):
    """邊跑邊印的一行。"""
    mode = record["mode"]
    again = "（429 後重問）" if record.get("retried") else ""
    if mode == "settings":
        return (f"目前設定：初篩 {record['screen']}｜複審 {record['review']}｜聊天 {record['chat']}"
                f"｜看圖 {record['vision']}｜總開關 {'開' if record['enabled'] else '關'}"
                f"｜判定補充 {record['criteria_chars']} 字")
    if mode == "models":
        return f"服務列出的模型（{len(record['ids'])} 個）：{'、'.join(record['ids'])}"
    if mode == "prompt":
        return f"複審提示詞 {record['chars']} 字，含記憶庫樣本 {record['examples']} 則"
    if mode == "screen":
        return f"  初篩 {record['model']} {record['sample']}：{took(record)}，分數 {record['score']}{again}"
    if mode == "chat":
        return f"  聊天 {record['model']}：{took(record)}，回答 {record['answer']!r}{again}"
    if mode == "review":
        verdict = "沒有可用的判定"
        if record["usable"]:
            verdict = f"{'廣告' if record['is_spam'] else '正常'} {record['confidence']}"
        elif record.get("finish") == "length":
            verdict = "字數用完、沒有答案"
        elif record.get("is_spam") is not None:
            verdict = "有判定但沒給把握度"
        return f"  複審 {record['model']} {record['sample']}：{took(record)}，{verdict}{again}"
    if mode == "vision" and record["test"] == "顏色":
        return f"  看圖 {record['model']} 顏色：{took(record)}，回答 {record['answer']!r}{again}"
    if mode == "vision":
        verdict = f"{record['nsfw']} 分 {record['category']}｜{record['reason']}" if record["usable"] else "沒有可用的分數"
        return f"  看圖 {record['model']} {record['test']}：{took(record)}，{verdict}{again}"
    if mode == "failed":
        return f"主機上執行失敗（{record['type']}）"
    return ""


def why(records):
    """失敗的原因各幾次。"""
    counts = collections.Counter()
    for record in records:
        if "failure" in record:
            counts["逾時" if record["failure"] == "timeout" else "連線失敗"] += 1
        elif record["status"] != 200:
            counts[f"HTTP {record['status']}"] += 1
        elif record["mode"] == "review" and not record["usable"]:
            counts["字數用完" if record.get("finish") == "length" else "沒給把握度或格式不對"] += 1
        elif record["mode"] == "vision" and record["test"] != "顏色" and not record["usable"]:
            counts["字數用完" if record.get("finish") == "length" else "沒有分數"] += 1
    return "、".join(f"{name} {count} 次" for name, count in counts.most_common()) or "—"


def summary(records):
    by = collections.defaultdict(list)
    for record in records:
        if record["mode"] in ("chat", "review", "vision"):
            by[record["model"]].append(record)
    errors = {}
    for record in records:
        if record.get("error") and record.get("model") not in errors:
            errors[record.get("model")] = f"HTTP {record['status']}：{record['error']}"
    reviews = [record for record in records if record["mode"] == "review"]
    if reviews:
        print(f"\n== 複審（機器人只等 {REVIEW_SECONDS} 秒）")
        print("模型 | 聊天 | 問幾次 | 判對 | 判對且在時限內 | 中位秒數 | 最慢 | 失敗原因")
        for model, rows in by.items():
            asked = [row for row in rows if row["mode"] == "review"]
            chat = next((took(row) for row in rows if row["mode"] == "chat"), "—")
            right = [row for row in asked if row["usable"] and row["is_spam"] == row["sample"].startswith("ad")]
            fast = [row for row in right if row["elapsed"] <= REVIEW_SECONDS]
            seconds = sorted(row["elapsed"] for row in asked if row.get("status") == 200)
            middle = f"{seconds[len(seconds) // 2]:.1f}" if seconds else "—"
            slowest = f"{seconds[-1]:.1f}" if seconds else "—"
            print(f"{model} | {chat} | {len(asked)} | {len(right)} | {len(fast)} | {middle} | {slowest} | {why(asked)}")
    looks = [record for record in records if record["mode"] == "vision"]
    if looks:
        print(f"\n== 看圖（機器人等 {VISION_SECONDS} 秒；顏色題要答 Red 才算看得見）")
        for model, rows in by.items():
            cells = []
            for row in rows:
                if row["mode"] != "vision":
                    continue
                if row["test"] == "顏色":
                    seen = "看得見" if row.get("red") else ("答錯：" + row["answer"][:12] if row.get("status") == 200 else "失敗")
                    cells.append(f"顏色 {took(row)} {seen}")
                else:
                    cells.append(f"{row['test']} {took(row)} " + (f"{row['nsfw']} 分" if row["usable"] else "沒有分數"))
            print(f"{model} | " + " | ".join(cells))
    if errors:
        print("\n== 服務寫的錯誤訊息（每個模型第一筆）")
        for model, text in errors.items():
            print(f"{model}：{text}")


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--remote":
        return remote(sys.argv[2:])
    parser = argparse.ArgumentParser(description="AI 模型候選實測（只讀）")
    parser.add_argument("mode", choices=["text", "vision"], help="text＝初篩、聊天、複審；vision＝看圖")
    parser.add_argument("--host", default=os.environ.get("GOUER_SSH_HOST", ""), help="主機的 ssh 別名（預設讀環境變數 GOUER_SSH_HOST）")
    parser.add_argument("--models", default="all", help="逗號分隔；預設問服務列出的全部（初篩模型與 nv/kimi-k3 除外）")
    parser.add_argument("--turns", type=int, default=1, help="text：八句測試句各問幾輪")
    parser.add_argument("--picture", type=picture, action="append", default=[], help="vision：名稱=路徑，可重複")
    parser.add_argument("--save", help="把主機回的原始結果（一行一筆 JSON）另存到這個檔")
    args = parser.parse_args()
    if not re.fullmatch(r"[A-Za-z0-9._/,-]+", args.models) or not 1 <= args.turns <= 5:
        sys.exit("--models 只能是模型名稱與逗號；--turns 是 1 到 5")
    for name in same_as_code():
        print(f"提醒：{name}和 src/moderation/ai.rs 對不上，這次的結果不代表機器人實際的行為")
    work = subprocess.Popen(
        ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=20", args.host,
         f"python3 - --remote {args.mode} {args.models} {args.turns}"],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    threading.Thread(target=lambda: (work.stdin.write(packed(dict(args.picture))), work.stdin.close()), daemon=True).start()
    records, raw = [], []
    for line in work.stdout:
        raw.append(line)
        if not line.startswith("{"):
            continue
        record = json.loads(line)
        records.append(record)
        text = progress(record)
        if text:
            print(text, flush=True)
    code = work.wait()
    if args.save:
        pathlib.Path(args.save).write_text("".join(raw))
    if code != 0 or not any(record["mode"] == "done" for record in records):
        print(f"沒有跑完（結束碼 {code}）：{work.stderr.read().strip()[-300:]}")
        return 1
    summary(records)
    return 0


if __name__ == "__main__":
    sys.exit(main())
