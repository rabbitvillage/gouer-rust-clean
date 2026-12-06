# AI 多組連線查詢（10-26，1.1 補五十六）

用途：看 `/ai` 現在有哪幾組連線、各是什麼格式、哪個功能用哪一組、初篩怎麼問、誰什麼時候改的，以及日誌裡哪一組連線出錯。全部唯讀，**查不到、也不會印出任何金鑰**（資料庫裡的金鑰是加密過的，這裡的查詢連加密後的字串都不選）。

主機連線：SQL 整段貼給正式主機上的 `psql`（`ssh "$GOUER_SSH_HOST"`，再 `docker exec -i --user postgres gouer-rust-db-1 sh -c 'export PGPASSWORD="$GOUER_DB_PASSWORD"; exec psql -X -U gouer -d gouer -tA'`），每段都包在唯讀交易裡。密碼管理器 擋 SSH 時先單獨送一行 `ssh "$GOUER_SSH_HOST" 'echo 已連線'`，按允許後再跑。

## 先知道程式怎麼記

- 設定存在 `settings`『設定表』的 `chat_id=0`、`module='ai_service'`，`body` 是 JSON。
- `connections`『連線清單』：一組連線一筆，`id`『編號 1～9』、`name`『業主取的名字』、`format`『格式：`openai` OpenAI 相容、`anthropic` Claude、`gemini` Gemini、`custom` 自訂模板』、`base`『位址；自訂模板是請求網址』、`key`『加密後的金鑰』、`key_hint`『末四碼』、`extra`『額外參數 JSON』、`headers`／`body`／`answer`『自訂模板的標頭、請求內容、回答位置』。
- `screen_conn`／`review_conn`／`chat_conn`／`vision_conn`『初篩、複審、聊天、看圖各用哪一組的編號』：空白或指到已刪的編號＝用第一組。`screen_by`『初篩方式』：空白＝OpenCode 的打分介面 systemone，`chat`＝對話模型打分；非 OpenAI 相容的格式一律用對話模型打分。`screen_model` 空白＝初篩關閉，全部交給複審。
- **舊版設定**（補五十六以前存的）沒有 `connections`：程式把舊的 `base`、`key` 當成連線 1（OpenAI 相容）。第一次在新版改設定時才寫出 `connections`。之後每次存檔，連線 1 的位址與金鑰都會同步回舊欄位 `base`、`key`、`key_hint`，所以退回舊版本時舊版讀得到連線 1。
- 位址怎麼接路徑：OpenAI 相容的位址已經以版本結尾（`…/v1`、`…/v1beta/openai`）就只接 `/chat/completions`，否則接 `/v1/chat/completions`（`https://opencode.ai/zen` 照舊）；貼了完整端點（`…/chat/completions`、`…/models`）會先去掉。Claude 接 `/v1/messages`（API 版本 2026-10-21，不送 temperature）；Gemini 接 `/v1beta/models/<模型>:generateContent`。
- 稽核 `audit_log`：`chat_id=0`、`action LIKE 'ai_service%'`；補五十六起內容多了 `connections`（每組的編號、名稱、格式、位址、`key_set` 有沒有金鑰、`extra`／`template` 有沒有設定）與 `routes`（各功能用的編號與 `screen_by`）。
- 程式日誌：`ai service refused` 帶 `status`『HTTP 狀態』、`part`『screen 初篩／review 複審／chat 聊天／vision 看圖／judge 智慧驗證判卷』、`format`；`ai service unreachable` 帶 `part`、`format`、`timeout`；`ai connection key unreadable` 帶 `connection`（主機的 ENCRYPTION_KEY 換過，這組的金鑰打不開，要重填）。補五十六以前的日誌是 `path`（`/v1/chat/completions`、`/v1/systemone`），沒有 `part`、`format`。

## 一、現在有哪些連線、各功能用哪一組

```sql
BEGIN TRANSACTION READ ONLY;
SELECT c->>'id' AS 編號, c->>'name' AS 名稱, coalesce(nullif(c->>'format',''),'openai') AS 格式,
       c->>'base' AS 位址, (coalesce(c->>'key','') <> '') AS 有金鑰, c->>'key_hint' AS 末四碼,
       (coalesce(c->>'extra','') <> '') AS 有額外參數, (coalesce(c->>'body','') <> '') AS 有模板
FROM settings s, jsonb_array_elements(coalesce(s.body::jsonb->'connections','[]'::jsonb)) c
WHERE s.tenant='main' AND s.chat_id=0 AND s.module='ai_service';
SELECT body::jsonb->>'enabled' AS 總開關,
       jsonb_array_length(coalesce(body::jsonb->'connections','[]'::jsonb)) AS 連線數,
       body::jsonb->>'base' AS 舊欄位位址,
       coalesce(nullif(body::jsonb->>'screen_conn',''),'第一組') AS 初篩連線, body::jsonb->>'screen_model' AS 初篩模型,
       coalesce(nullif(body::jsonb->>'screen_by',''),'systemone') AS 初篩方式,
       coalesce(nullif(body::jsonb->>'review_conn',''),'第一組') AS 複審連線, body::jsonb->>'review_models' AS 複審模型,
       coalesce(nullif(body::jsonb->>'chat_conn',''),'第一組') AS 聊天連線, body::jsonb->>'chat_model' AS 聊天模型,
       coalesce(nullif(body::jsonb->>'vision_conn',''),'第一組') AS 看圖連線, body::jsonb->>'vision_model' AS 看圖模型
FROM settings WHERE tenant='main' AND chat_id=0 AND module='ai_service';
ROLLBACK;
```

- 第一段沒有任何列＝還是舊版設定（只有一組，看第二段的「舊欄位位址」）。
- 「有金鑰」是 false 的連線不會被呼叫；用它的功能在測試連線會顯示「這組連線還沒填好」。複審用的那組沒填好時總開關打不開。
- 克隆機器人的設定在各自的 `tenant`，把 `'main'` 換成克隆的代號。

## 二、誰什麼時候改了連線

```sql
BEGIN TRANSACTION READ ONLY;
SELECT to_timestamp(created_at) AT TIME ZONE 'Asia/Taipei' AS 時間, right(user_id::text,4) AS 誰末四碼, action AS 動作,
       body::jsonb->'routes' AS 各功能連線,
       (SELECT string_agg((c->>'id') || ':' || coalesce(nullif(c->>'format',''),'openai') || ':' || (c->>'key_set'), ', ')
          FROM jsonb_array_elements(coalesce(body::jsonb->'connections','[]'::jsonb)) c) AS 連線摘要
FROM audit_log WHERE tenant='main' AND chat_id=0 AND action LIKE 'ai_service%' AND action <> 'ai_service_test'
  AND created_at > extract(epoch from now()) - 14*86400
ORDER BY created_at DESC LIMIT 20;
SELECT to_timestamp(created_at) AT TIME ZONE 'Asia/Taipei' AS 時間, right(user_id::text,4) AS 誰末四碼,
       body::jsonb->>'answered' AS 通過, body::jsonb->>'asked' AS 共問, body::jsonb->'failed' AS 失敗
FROM audit_log WHERE tenant='main' AND chat_id=0 AND action='ai_service_test'
  AND created_at > extract(epoch from now()) - 14*86400
ORDER BY created_at DESC LIMIT 10;
ROLLBACK;
```

- 「連線摘要」每組寫成 `編號:格式:有沒有金鑰`；補五十六以前的紀錄沒有這兩欄（顯示空白）。
- 測試連線的「失敗」寫成 `模型: 原因`，原因的意思：`refused (404)`＝位址或模型名稱錯、`refused (401)`＝金鑰錯、`refused (400)`＝格式或參數不被接受、`busy (429)`＝對方忙或額度用完、`connection not filled in`＝這組連線沒填好。10-25 業主助理把位址換成 `…/compatible-mode/v1` 後四個模型都 `refused (404)`，就是舊版又多接了一次 `/v1` 的情形。

## 三、哪一組連線在出錯（日誌）

```bash
ssh "$GOUER_SSH_HOST" 'docker logs --since 6h gouer-rust-app-1 2>&1 | grep -E "ai service (refused|unreachable)|ai connection key unreadable" | tail -20'
ssh "$GOUER_SSH_HOST" 'docker logs --since 24h gouer-rust-app-1 2>&1 | grep -E "ai service (refused|unreachable)" | grep -oE "\"(part|format|status)\":[^,}]*" | sort | uniq -c | sort -rn | head -20'
```

- 第二行把過去一天的錯誤依功能、格式、狀態碼數量排好。某個 `part` 的錯誤特別多，就去第一段看那個功能用哪一組連線。
- 初篩用 systemone、但服務沒有這個介面時，每則訊息都會有一行 `part: screen`、`status: 404`（不影響判定，會直接交給複審，但每則多花一次請求）：請在 `/ai` →「初篩模型」頁改成「對話模型打分」，或把初篩模型設成 `-` 關閉初篩。

## 四、模型實測腳本的限制

`Docs/custom-queries/ai-model-probe.py`（[AI 模型候選實測](AI模型候選實測.md)）是補五十六以前寫的：只讀舊欄位 `base`、`key`（也就是連線 1），一律照 OpenAI 相容格式、固定接 `/v1/chat/completions` 與 `/v1/systemone`。所以它**測不了第二組以後的連線、Claude／Gemini／自訂模板，位址已經寫到 `/v1` 的也會多接一次**。這些情況請業主在 `/ai` 或網頁按「🧪 測試連線」（走機器人自己的程式，結果寫在稽核 `ai_service_test`，見第二段）。用正式機金鑰跑腳本前一樣要先問使用者。

## 五、什麼情況不能拿結果去動手

- 這些查詢只讀不寫。要改連線、格式、金鑰、各功能用哪一組，一律由業主（或他開放的授權名單）在 Telegram `/ai` 或網頁後台「AI 服務」頁操作；**不要直接改資料庫**：設定有版本號，直接改會讓開著的設定頁失效、不會留稽核，金鑰也要經主機加密才能用。
- 「有金鑰」只代表存了一把，不代表那把金鑰有效、有餘額或能用那個模型；要知道能不能用，請業主按「🧪 測試連線」（會花對方服務的額度）。
- 位址、模型名稱是業主的服務資訊，結果只在對話裡講彙總，不要整段貼到公開的地方。
- 這裡沒有任何下單、交易或金流的內容，結果不能當成下單依據。
