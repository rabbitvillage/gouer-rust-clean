# AI 服務頁權限與測試關鍵字查詢

用途：兩種情況用這份文件。

1. 有人說「我打 `/ai`『AI 服務設定指令』被拒絕」或想知道「現在哪些人打得開 `/ai`」。
2. 有人說「在群裡回覆訊息打『測』沒有反應」。

10-06 用這些查詢查出：被拒絕的兩位在授權名單上、不在清理白名單上；「測」沒反應是因為那個群的測試關鍵字被誤存成一整句話。經過與修改見 [FR](../FR/ACTIVE.md)「1.1 版補三十四」。

所有指令都是唯讀，不改任何設定。主機別名 `$GOUER_SSH_HOST`『正式主機的 ssh 別名』；有多台主機時把別名換成該主機的 ssh 別名（容器名稱相同）。

## 一、誰打得開 /ai

### 1. 業主名單（只看末四碼）

```bash
ssh -o BatchMode=yes "$GOUER_SSH_HOST" 'docker exec gouer-rust-app-1 sh -c '"'"'printf "%s\n" "$GOUER_OWNER_USERS"'"'"' | tr "," "\n" | sed -E "s/^.*(....)$/\1/" | paste -sd, -'
```

結果是業主名單上每個帳號的編號末四碼。這些帳號永遠打得開 `/ai`，而且看得到全部內容。

### 2. 各群的群主、授權名單、清理白名單

```bash
ssh -o BatchMode=yes "$GOUER_SSH_HOST" 'docker exec -i --user postgres gouer-rust-db-1 sh -c '"'"'export PGPASSWORD="$GOUER_DB_PASSWORD"; exec psql -X -U gouer -d gouer -A -F " | "'"'"'' <<'SQL'
SELECT c.chat_id, left(c.title,14) AS title, c.active, right(c.owner_id::text,4) AS creator_tail,
       (SELECT count(*) FROM operators o WHERE o.chat_id=c.chat_id) AS listed_n,
       (SELECT string_agg(right(o.user_id::text,4), ',' ORDER BY o.created_at) FROM operators o WHERE o.chat_id=c.chat_id) AS listed_tails,
       coalesce(jsonb_array_length((SELECT s.body::jsonb->'whitelist' FROM settings s WHERE s.chat_id=c.chat_id AND s.module='cleanup')),0) AS white_n
FROM chats c WHERE c.chat_id < 0 ORDER BY c.active DESC, c.chat_id;
SQL
```

| 欄位 | 意思 | 怎麼看 |
| --- | --- | --- |
| active | 1＝機器人還在這個群 | 0 的群不用看 |
| creator_tail | 綁定時記下的群主編號末四碼 | 和第 1 項的業主名單對得上，這個群才算「業主的群」。**這是資料庫裡存的舊紀錄，只能當線索**：程式判斷時是即時問 Telegram，不看這一欄 |
| listed_n、listed_tails | 這個群的授權名單人數與各人末四碼 | 開關打開後，「業主的群」裡這些人打得開 `/ai`（人要還在群裡） |
| white_n | 清理白名單人數（「加白／移白」那一份） | **和 `/ai` 無關**，列出來只是避免再把兩份名單搞混 |

### 3. 開關有沒有開、誰改過 AI 服務設定

```bash
ssh -o BatchMode=yes "$GOUER_SSH_HOST" 'docker exec -i --user postgres gouer-rust-db-1 sh -c '"'"'export PGPASSWORD="$GOUER_DB_PASSWORD"; exec psql -X -U gouer -d gouer -A -F " | "'"'"'' <<'SQL'
SELECT coalesce(body::jsonb->>'listed_access','false') AS listed_access, body::jsonb->>'enabled' AS ai_on FROM settings WHERE chat_id=0 AND module='ai_service';
SELECT to_char(to_timestamp(created_at) AT TIME ZONE 'Asia/Taipei','MM-DD HH24:MI:SS') AS at_taipei,
       right(user_id::text,4) AS by_tail, action,
       body::jsonb->>'screen_model' AS screen, body::jsonb->>'review_models' AS review, body::jsonb->>'vision_model' AS vision,
       left(body::jsonb->>'criteria',70) AS criteria
FROM audit_log WHERE chat_id = 0 AND action LIKE 'ai_service%' AND action <> 'ai_service_test'
ORDER BY created_at DESC LIMIT 12;
SQL
```

| 欄位 | 意思 | 怎麼看 |
| --- | --- | --- |
| listed_access | `true`＝已開放給授權名單 | `false` 或沒有這一欄＝只有業主能用（預設） |
| by_tail | 改設定的人的編號末四碼 | 不在業主名單上的末四碼＝授權名單上的人改的 |
| action | `ai_service_changed`『改了模型、額度或判定補充』、`ai_service_on`／`ai_service_off`『總開關』、`ai_service_key_set`／`ai_service_key_cleared`『金鑰』、`ai_service_listed_on`／`ai_service_listed_off`『開放／關閉授權名單操作』 | 模型突然被換、判定補充被改，從這裡找是誰、什麼時候 |

### 判斷某個人為什麼打不開 /ai

照順序對：

1. 他在業主名單上嗎（第 1 項）？在就一定打得開。
2. 開關開了嗎（第 3 項 `listed_access`）？沒開，只有業主能用。
3. 他在哪些群的授權名單上（第 2 項 `listed_tails`）？那些群的群主是不是業主名單上的帳號？
4. 他人還在那個群裡嗎？退群或被踢就不算。
5. 以上都對還是被拒絕：群主可能換人了（第 2 項的群主是舊紀錄），請群主在群裡發一次 `/bind`『綁定』更新紀錄後再查。

要讓某人打得開：業主在自己的群裡回覆他的訊息發 `/addadmin`『加入授權名單』。要收回：`/deladmin`『移出授權名單』，或在 `/ai` 關掉「授權名單可操作」。

## 二、「測」沒有反應

### 1. 各群目前的測試關鍵字

```bash
ssh -o BatchMode=yes "$GOUER_SSH_HOST" 'docker exec -i --user postgres gouer-rust-db-1 sh -c '"'"'export PGPASSWORD="$GOUER_DB_PASSWORD"; exec psql -X -U gouer -d gouer -A -F " | "'"'"'' <<'SQL'
SELECT chat_id, left((SELECT title FROM chats c WHERE c.chat_id=s.chat_id LIMIT 1),20) AS title, body::jsonb->>'test_word' AS test_word, body::jsonb->>'enabled' AS ai_on
FROM settings s WHERE module='ai' AND chat_id<0 ORDER BY chat_id;
SQL
```

`test_word` 正常是一個詞（預設「测」，打「測」也算）。**中間有空白、或是一整句話，就是被誤存了**：之後只有打出一模一樣的那句話才會觸發，打「测」不會有反應。補三十四部署後，新存的口令不能有空白；已經存錯的仍要手動改回來。

### 2. 口令是誰、什麼時候改的

把 `-100…` 換成要查的群編號（-100 開頭的完整數字）。

```bash
ssh -o BatchMode=yes "$GOUER_SSH_HOST" 'docker exec -i --user postgres gouer-rust-db-1 sh -c '"'"'export PGPASSWORD="$GOUER_DB_PASSWORD"; exec psql -X -U gouer -d gouer -A -F " | "'"'"'' <<'SQL'
SELECT to_char(to_timestamp(created_at) AT TIME ZONE 'Asia/Taipei','MM-DD HH24:MI:SS') AS at_taipei,
       right(user_id::text,4) AS by_tail, action, left(body, 200) AS body
FROM audit_log
WHERE chat_id = -100… AND action LIKE 'setting%' AND body LIKE '%test_word%'
ORDER BY created_at DESC LIMIT 10;
SQL
```

### 3. 最近一天有誰打過「測」、機器人有沒有收到

```bash
ssh -o BatchMode=yes "$GOUER_SSH_HOST" 'docker exec -i --user postgres gouer-rust-db-1 sh -c '"'"'export PGPASSWORD="$GOUER_DB_PASSWORD"; exec psql -X -U gouer -d gouer -A -F " | "'"'"'' <<'SQL'
WITH m AS (
  SELECT update_id, state, attempts, received_at, body::jsonb->'message' AS msg
  FROM inbox WHERE received_at > extract(epoch from now())::bigint - 86400
)
SELECT to_char(to_timestamp(received_at) AT TIME ZONE 'Asia/Taipei','MM-DD HH24:MI:SS') AS at_taipei, state,
       (msg->'chat'->>'id') AS chat, right(msg->'from'->>'id', 4) AS from_tail,
       (msg ? 'sender_chat') AS anonymous, left(msg->>'text',20) AS said,
       (msg ? 'reply_to_message') AS reply, (msg->'reply_to_message' ? 'text') AS reply_has_text,
       EXISTS(SELECT 1 FROM operators o WHERE o.chat_id=(msg->'chat'->>'id')::bigint AND o.user_id=(msg->'from'->>'id')::bigint) AS listed
FROM m WHERE msg IS NOT NULL AND (msg->'chat'->>'id')::bigint < 0 AND btrim(msg->>'text') ~ '^[測测]'
ORDER BY received_at DESC LIMIT 30;
SQL
```

| 欄位 | 意思 | 怎麼看 |
| --- | --- | --- |
| state | `done`＝機器人收到並處理完 | 查不到那一則＝機器人根本沒收到（不在群裡、不是管理員、或 Telegram 沒送） |
| anonymous | `t`＝用匿名管理員身分發的 | 匿名發的口令不執行，群裡會出現 15 秒的提示「匿名身份无法使用这个口令」 |
| reply、reply_has_text | 有沒有回覆訊息、被回覆的那則有沒有文字 | 只打「测」而沒有回覆訊息＝當成普通聊天；回覆的是沒有文字的圖片＝會回「请回复有文字的消息」 |
| listed | 發的人在不在這個群的授權名單上 | `f` 而且他不是群主、不是全權限管理員＝沒有試判資格，機器人不出聲 |

### 4. 試判有沒有真的跑

```bash
ssh -o BatchMode=yes "$GOUER_SSH_HOST" 'docker logs --since 6h gouer-rust-app-1 2>&1 | grep "\"ai verdict\"" | grep "\"test\":true" | tail -15'
```

一行＝一次試判跑完（`score`『分數』、`engine`『哪個模型判的』、`elapsed_ms`『花了幾毫秒』）。第 3 項查得到訊息、這裡卻沒有對應的一行，就是口令沒對上或發的人沒有資格。日誌只留到上次升級（容器重建）之後。

### 5. 回覆的是已經刪掉的訊息（10-20 加，1.1 補五十二）

有人回覆一則畫面上還看得到、其實已經被刪掉的訊息發「测」（有些手機的 Telegram 會把已刪除的訊息留在畫面上，時間旁打紅色垃圾桶），Telegram 送來的「测」只帶 `message_thread_id`『所屬討論串編號』、不附原訊息。這一項列出最近這樣的訊息，以及被回覆的那則是不是機器人刪的。

```bash
ssh -o BatchMode=yes "$GOUER_SSH_HOST" 'docker exec -i --user postgres gouer-rust-db-1 sh -c '"'"'export PGPASSWORD="$GOUER_DB_PASSWORD"; exec psql -X -U gouer -d gouer -A -F " | "'"'"'' <<'SQL'
BEGIN TRANSACTION READ ONLY;
SET LOCAL statement_timeout = '120s';
SELECT max(update_id) - 40000 AS lo FROM update_archive WHERE tenant='main' \gset
WITH r AS (
  SELECT a.update_id, a.received_at_ms, a.body::jsonb->'message' AS m
  FROM update_archive a
  WHERE a.tenant='main' AND a.update_id > :lo
    AND a.body::jsonb->'message' ? 'message_thread_id'
    AND NOT (a.body::jsonb->'message' ? 'reply_to_message')
    AND coalesce((a.body::jsonb->'message'->>'is_topic_message')::boolean, false) = false
)
SELECT to_char(to_timestamp(r.received_at_ms/1000.0) AT TIME ZONE 'Asia/Taipei','MM-DD HH24:MI:SS') AS at_taipei,
       left(r.m->'chat'->>'title',8) AS chat, r.m->>'message_id' AS mid, r.m->>'message_thread_id' AS root,
       right(r.m->'from'->>'id',4) AS from_tail, left(replace(coalesce(r.m->>'text', r.m->>'caption',''),E'\n',' '),16) AS said,
       (SELECT to_char(to_timestamp(j.due_at) AT TIME ZONE 'Asia/Taipei','MM-DD HH24:MI:SS')||' '||j.state FROM jobs j
         WHERE j.tenant='main' AND j.chat_id=(r.m->'chat'->>'id')::bigint AND j.kind='telegram'
           AND ((j.body::jsonb->>'method'='deleteMessage' AND j.body::jsonb->'body'->>'message_id' = r.m->>'message_thread_id')
             OR (j.body::jsonb->>'method'='deleteMessages' AND j.body::jsonb->'body'->'message_ids' @> to_jsonb((r.m->>'message_thread_id')::bigint)))
         ORDER BY j.due_at LIMIT 1) AS root_deleted,
       (SELECT j.state FROM jobs j WHERE j.tenant='main' AND j.id = 'main:ai:' || (r.m->'chat'->>'id') || ':' || (r.m->>'message_id')) AS trial,
       (SELECT left(j.body::jsonb->'body'->>'text',12) FROM jobs j WHERE j.tenant='main' AND j.id LIKE 'main:update:' || r.update_id || ':%'
          AND j.body::jsonb->>'method'='sendMessage' LIMIT 1) AS answered
FROM r ORDER BY r.update_id DESC LIMIT 30;
ROLLBACK;
SQL
```

| 欄位 | 意思 | 怎麼看 |
| --- | --- | --- |
| said | 那則訊息的內容 | 只看「测」「測」那幾列；其他列多半是訪客機器人回覆被刪掉的召喚訊息，和這裡無關 |
| root | 被回覆的那則（討論串第一則）的編號 | 要再查那則的內容，照[訊息刪除時間線查詢](訊息刪除時間線查詢.md)用這個編號找 |
| root_deleted | 機器人刪那則的時間與狀態 | 有時間＝機器人刪過；空白＝不是機器人刪的（成員自己收回、別的機器人刪的），或刪除紀錄不在了 |
| trial | 這則「测」的試判工作 | 有值（`done`）＝補五十二部署後照常試判了；試判紀錄只留一天，過了就是空白 |
| answered | 機器人對這則「测」回的話 | 「被回复的消息已删除」＝對不上（見下表）；兩欄都空白＝補五十二部署前，機器人沒有回應 |

10-20 查到：10-18～10-20 共 3 次「测」是這種情況（示範群B兩次、示範群A一次），被回覆的廣告都是機器人在「测」之前 18 秒到 67 分鐘刪掉的。也有例外：10-19 示範群C刪除後 12 秒回覆，Telegram 還附了原訊息，那次照常試判封禁。

### 「測」沒反應的原因對照

| 現象 | 原因 | 怎麼辦 |
| --- | --- | --- |
| 第 1 項的口令不是一個詞 | 口令被誤存 | 照下面的操作步驟改回「测」 |
| 口令正常，發的人 `listed`＝f | 他不能操作這個群的機器人 | 群主在群裡回覆他發 `/addadmin`，或由群主、授權名單上的人來測 |
| `anonymous`＝t | 匿名管理員 | 關閉匿名後再發 |
| 只打「测」、`reply`＝f | 沒有回覆訊息 | 回覆要測的那一則再發「测」，或發「测 要測的文字」 |
| 群裡回「AI 功能尚未开启」 | `/ai` 的總開關沒開或沒填金鑰 | 業主到 `/ai` 處理 |
| 以上都正常、第 4 項也有那一行，但群裡沒看到回報 | 回報發不出去 | 查日誌裡同一時間的 `sendMessage` 失敗 |
| 第 5 項查得到那則「测」、`root_deleted` 有時間、`trial` 和 `answered` 都空白 | 回覆的是已被機器人刪掉的訊息，補五十二部署前不回應 | 補五十二部署後照常試判。部署前沒有回覆式的辦法：確定要封，在群裡發 `/ban 對方完整編號`（`/ban` 只封不刪；這份文件只印末四碼，完整編號要另外查） |
| 第 5 項 `answered`＝「被回复的消息已删除」 | 對不上：機器人沒看過、超過 48 小時、不是機器人刪的，或同一串回覆裡還有別則也被機器人刪了 | 不處置任何人是刻意的（分不清是哪一則時寧可不動，免得處置錯人） |

### 改回口令的操作步驟（簡體，可以直接轉給業主或他的管理員）

> 1. 私聊机器人，发 /start，点「设置群组」。
> 2. 选要改的群，点「AI 审核」。
> 3. 点最下面的「✏️ 测试关键词」。
> 4. 只发一个字：测
> 5. 回到群里，回复一条要测的消息，发「测」；或直接发「测 要测的文字」。
>
> 注意：「✏️ 测试关键词」是用来改口令的，不是用来测试的。在那里输入的内容会变成新的口令。

## 三、什麼情況不能拿結果去動手

- 第一段第 2 項的 `creator_tail`『群主末四碼』是綁定當時存的紀錄，群主換人後不會自動更新；**不能只憑這一欄判定某個群是不是業主的**，程式是即時問 Telegram。
- 結果裡有成員編號末四碼與群名。**只在對話裡講彙總數字，不要整段貼到公開的地方。**
- 這些查詢只讀不寫。要改授權名單、口令、`/ai` 的開關，都由業主或他授權的人在 Telegram 裡操作；**不要直接改資料庫**（設定有版本號，直接改會讓開著的設定頁全部失效，也不會留下稽核紀錄）。
- 業主的群只觀察、不替他改設定；要改先問使用者。
- 這裡沒有任何下單、交易或金流的內容，結果不能當成下單依據。
