// 網頁後台「私聊層級」頁面模組 (1.1 補五十五 區 H, 10-21): the pages beside
// the groups, each the bot's own private page on the web — 語言與時區 (prefs),
// 我的標籤 (my-tags), 授權名單 (operators), 業主與權限 (standing), AI 服務
// (ai-service), AI 記憶庫 (memory), 按鈕顏色 (styles), 廣播 (broadcast) — and,
// for what is still done in Telegram, a card that opens the bot there
// (clone, trc20, ads). Every change goes to /api/p/private/… (or the 10-20
// /api/memory and /api/style*), which calls the bot's own functions: who may
// do what, the checks and the words of a refusal are the bot's.

const TEXTS = {
  'zh-TW': {
    no_access_title: '你沒有這一頁的權限', save: '儲存', saved_toast: '已儲存。', create: '建立', export: '匯出 CSV',
    copy_command: '複製指令', open_in_tg: '在 Telegram 打開機器人', reload_page: '重新整理', refresh_now: '重新查詢',
    prefs_title: '語言與時區', prefs_desc: '機器人在 Telegram 對你說話用的語言，以及顯示時間用的時區。',
    prefs_web_title: '網頁顯示語言請用右上角的地球按鈕', prefs_web: '這裡改的是機器人在 Telegram 私聊對你用的語言。網頁有自己的語言切換（右上角地球按鈕）；網頁選「跟隨我在 Telegram 的語言」時，這裡一改，網頁也跟著換。',
    prefs_web_now: '網頁目前固定用 {lang}，不會跟著這裡改。',
    language: '機器人語言', language_help: '機器人在 Telegram 的按鈕、說明與錯誤訊息都用這個語言。', language_saved: '機器人在 Telegram 的語言已更新。',
    timezone: '時區', timezone_help: '紀錄與排程的時間都依這個時區顯示。', zones_common: '常用（機器人選單）', zones_all: '所有時區',
    now_in_zone: '這個時區現在是 {time}', language_reload: '語言已更新，頁面重新載入中…',
    tags_desc: '你自己的群組分類。標籤只有你看得到，用來在「我的群組」快速找到同類的群。', tag_new: '新建標籤', tag_name: '標籤名稱',
    tag_name_ph: '例如：客戶群', tag_name_empty: '請輸入標籤名稱。', tag_name_long: '標籤名稱最多 {n} 個字。', tag_created: '已建立標籤。',
    tag_delete: '刪除標籤', tag_delete_title: '刪除標籤「{name}」？', tag_delete_text: '群組不受影響，只是拿掉這個標籤。', tag_deleted: '已刪除標籤。',
    tag_count: '{n} 個群', tag_no_groups: '還沒有群組用這個標籤。', tag_hidden: '另有 {n} 個群你目前不能管理，所以沒有列出。',
    tags_title_n: '我的標籤（{n}／{max}）', tags_empty_title: '還沒有標籤', tags_empty_text: '建一個標籤來給群組分類，例如「客戶群」「測試」。',
    tags_where: '要把標籤加到群組上，請到那個群組的「群組標籤」頁勾選。',
    ops_desc: '業主授權可以操作機器人的人。整台機器人只有這一份名單。', ops_edit: '編輯名單', ops_search: '搜尋名字、@用戶名或 ID…',
    col_member: '成員', col_id: '用戶 ID', ops_seats: '各群狀態', ops_remove: '移出名單', ops_remove_selected: '移出所選',
    ops_empty_title: '名單是空的', ops_empty_text: '現在只有業主能操作機器人。加入名單的人可以在業主建的群裡操作機器人。', ops_empty_text_ro: '目前只有業主能操作機器人。',
    ops_how_title: '加入之後，請到每個群手動把他設為 Telegram 管理員',
    ops_how: '在業主自己建的群，名單上的人可以操作機器人（私聊面板、群裡的指令與口令、白名單與處置權限名單）；在別人建的群，要那個群先把他設為管理員。規則只放過管理員：沒設的話，違禁詞、AI 審核照樣會罰他。只有業主可以增刪名單，移出後立刻在所有群失效。',
    ops_owner_only: '只有業主可以修改這份名單。', ops_count: '{n}／{max} 人',
    ops_edit_title: '編輯授權名單', ops_edit_desc: '跟在 Telegram 私聊 /admins 編輯一樣。',
    ops_edit_help: '每行一個：@用戶名 或 用戶 ID 加入名單，前面加 - 移出名單。用 @用戶名 時，對方要先在有機器人的群裡發過言；找不到時請改用用戶 ID。名單最多 {max} 人，一次最多 {lines} 行。',
    ops_edit_ph: '@someone\n123456789\n-@someone', ops_apply: '套用', ops_nothing: '請至少輸入一個 @用戶名 或用戶 ID。',
    ops_done: '已加入 {added} 人、移出 {removed} 人。', ops_done_hint: '請到每個群手動把新加入的人設為管理員；按「各群狀態」可以看還差哪些群。',
    ops_unknown: '找不到（@用戶名要對方先在有機器人的群裡發過言；也可以改填用戶 ID）：{list}', ops_full: '名單已滿，沒有加入：{list}',
    ops_remove_title: '把 {name} 移出名單？', ops_remove_text: '他會立刻不能操作機器人。他在各群的 Telegram 管理員身分不會跟著取消，要的話請到群裡手動取消。',
    ops_remove_many_title: '把 {n} 人移出名單？', ops_removed: '已移出名單。', ops_not_listed: '這位成員已經不在名單裡了。',
    seats_title: '{name} 在各群的狀態', seats_desc: '照 Telegram 現在的管理員名單查的；一分鐘內再開會用剛才的結果。',
    seat_admin: '已是管理員', seat_owners: '業主的群，還不是管理員', seat_owners_note: '他在這些群可以操作機器人，但規則不會放過他（照樣刪訊息、記警告；封禁、踢出、禁言不會發生）。請到群裡手動把他設為管理員。',
    seat_outside: '別人建的群，還不是管理員', seat_outside_note: '要那個群的群主把他設為管理員，他才能在那裡操作機器人。',
    seat_unknown: '查不到', seat_unknown_note: '機器人在這些群不是管理員，或已經不在群裡。', seats_none: '機器人目前沒有服務中的群。', seats_more: '群太多，只列出前 40 個。',
    seats_asked: '查詢時間 {time}',
    standing_desc: '誰能操作這台機器人。業主與原委者在主機設定，網頁和機器人都不能改；這一頁只能看。',
    st_me: '你的身分', st_owner: '業主', st_principal: '原委者', st_listed: '授權名單', st_none: '沒有特別身分', st_commands: '你在私聊能用的指令',
    st_no_commands: '沒有業主專用的私聊指令。', st_tree: '權限分組',
    st_owners: '第一組 業主', st_owners_desc: '在這台機器人服務的每個群都能操作機器人，不管群是誰建的、他在不在群裡。',
    st_owners_clone: '這台是克隆機器人：業主是買下它的人。', st_nobody: '這台機器人沒有設定業主：每個群由那個群的群主各自管理。',
    st_principals: '原委者', st_principals_desc: '管理所有機器人的廣告（/ads）與付費克隆的收款（/trc20）；在買家的群裡沒有任何權限。', st_same_as_owners: '主機沒有另外指定，等於業主。',
    st_operators: '第二組 業主授權的管理員（授權名單）', st_operators_desc: '在業主建的群可以像業主一樣操作機器人（但不能改這份名單）。', st_open_ops: '打開授權名單',
    st_whitelist: '第三組 白名單', st_whitelist_desc: '每個群各自設定，在群組的「控制權限」頁。不能操作機器人，只是群裡選定的規則會放過他們。',
    st_fourth: '第四組 別人群裡的授權名單成員', st_fourth_desc: '在不是業主建的群，名單上的人要先被那個群設為管理員，才能在那裡操作機器人。',
    st_groups: '機器人服務中的群：{n} 個', st_readonly: '業主、原委者由主機設定（app.env），要改請聯絡管理主機的人。',
    ai_desc: '各群的 AI 審核、AI 助手、色情檢測與入群驗證「智慧」模式都靠這裡的服務運作。',
    ai_switch: '總開關', ai_on: '運作中', ai_off: '已關閉', ai_unfilled: '要先填服務位址與金鑰', ai_switch_help: '關閉時，所有群的 AI 功能都暫停。',
    ai_listed_note: '你在授權名單上：可以改模型、額度、判定補充與總開關，也可以測試連線，改動對所有群生效。服務位址與金鑰只有業主能改。',
    ai_connection: '服務連線', ai_connection_desc: '金鑰會用主機的加密金鑰加密後才保存，頁面只顯示末四碼。', ai_base: '服務位址',
    ai_base_help: 'https:// 開頭、不含帳號密碼與查詢參數，例如 https://opencode.ai/zen。', ai_key: '金鑰', ai_key_set: '已設定 ……{hint}（已加密）',
    ai_key_unset: '未設定', ai_key_filled: '已填', ai_key_new: '設定金鑰', ai_key_replace: '更換金鑰', ai_key_clear: '清除金鑰',
    ai_key_title: '設定 API 金鑰', ai_key_text: '金鑰在主機加密後才存進資料庫，不會出現在任何紀錄或畫面上。', ai_key_bad: '金鑰要 8 到 512 個英數符號、不能有空白。',
    ai_key_saved: '金鑰已加密保存。', ai_key_clear_title: '清除金鑰？', ai_key_clear_text: '清除後總開關會關閉，所有群的 AI 功能暫停。',
    ai_no_seal: '主機缺少 ENCRYPTION_KEY，無法安全保存金鑰；請管理主機的人補上後再填。',
    ai_models: '審核模型', ai_models_desc: 'AI 審核先用初篩模型看每則訊息，可疑的再交給複審模型。', ai_screen: '初篩模型', ai_screen_help: '英數與 ._:/-，最多 64 字，例如 jev-1.13；留空＝關閉初篩，全部交給複審。',
    ai_review: '複審模型', ai_review_help: '1 到 5 個，用逗號隔開，例如 big-pickle,mimo-v2.6-flash-free。',
    ai_criteria: '判定補充', ai_criteria_help: '用一段話寫出在你的群裡還有哪些也算廣告；所有群一起生效，最多 300 字。寫得太寬會把正常聊天判成廣告，存好後到群裡用「测 文字」試試。',
    ai_criteria_ph: '例如：云控、群发软件、协议号、引流工具的推广也算广告', ai_clear: '清除',
    ai_chat: 'AI 助手（聊天）', ai_chat_model: '聊天模型', ai_chat_model_help: '留空＝關閉 AI 助手。', ai_chat_limit: '每日額度',
    ai_chat_limit_help: '全機器人每 24 小時最多回答幾次；0＝暫停。已用 {n} 次。', ai_times: '次',
    ai_vision: '色情檢測（看圖）', ai_vision_model: '看圖模型', ai_vision_model_help: '要能看圖的模型，例如 ling-3.0-flash-fin；留空＝關閉看圖。',
    ai_vision_on: '看圖', ai_vision_on_help: '關閉＝暫停看圖（色情檢測跟著暫停）；開啟時不限張數。今日已看 {n} 張。',
    ai_usage: '今日 AI 審核', ai_reviewed: '送審', ai_removed: '攔截', ai_usage_note: '所有群合計；送審紀錄保留一天。',
    ai_listed: '授權名單可操作', ai_listed_help: '開啟後，授權名單上的人也能打開這一頁，改模型、額度、判定補充與總開關（服務位址與金鑰仍只有業主能改）。',
    ai_listed_title: '開放給授權名單？', ai_listed_text: '開放後，授權名單（業主 /admins 那一份）上的人，都能在私聊發 /ai 或打開這一頁：可以改各個模型、額度、判定補充與總開關，也能測試連線，改動對所有群生效。服務位址與金鑰仍只有業主能改。把人移出授權名單，或在這裡關閉，就立刻收回。',
    ai_conns: '連線與格式', ai_conns_desc: '每組連線是一個 AI 服務，有自己的格式、位址與金鑰；初篩、複審、聊天、看圖各自選用哪一組。金鑰加密後才保存，頁面只顯示末四碼。', ai_conns_desc_listed: '各功能用的 AI 服務；位址與金鑰只有業主能看、能改。',
    ai_conn_add: '新增連線', ai_conn_add_title: '新增哪一種連線？', ai_conn_none: '還沒有連線。', ai_conn_edit: '編輯', ai_conn_remove: '刪除連線', ai_conn_remove_title: '刪除這組連線？', ai_conn_remove_text: '還有功能在用的連線不能刪，請先把那些功能改到別的連線。',
    ai_conn_ready: '可用', ai_conn_unfilled: '未填好', ai_conn_used: '用在', ai_conn_unused: '沒有功能在用', ai_conn_of: '連線', ai_conn_saved: '連線已儲存。', ai_conn_title: '連線 {n}',
    ai_conn_key_none: '金鑰未填', ai_conn_key_set: '金鑰 ……{hint}（已加密）', ai_conn_key_filled: '金鑰已填', ai_conn_key_free: '不需要金鑰', ai_conn_clear_text: '用這組連線的功能會停下；複審用的連線清掉時總開關會關閉。',
    ai_conn_name: '名稱', ai_conn_name_help: '自己看得懂就好，例如「Claude」「DeepSeek」；留空就顯示位址。', ai_conn_format: '格式',
    fmt_openai: 'OpenAI 相容', fmt_anthropic: 'Claude', fmt_gemini: 'Gemini', fmt_custom: '自訂模板',
    ai_fmt_openai_help: 'OpenCode、OpenAI、DeepSeek、通義（compatible-mode）、OpenRouter 等。程式會接上 /v1/chat/completions；位址已經寫到版本（例如 …/compatible-mode/v1）的只接上 /chat/completions。',
    ai_fmt_anthropic_help: 'Anthropic 的 Messages API，官方位址 https://api.anthropic.com，程式會接上 /v1/messages（API 版本 2026-10-21，不送 temperature）。',
    ai_fmt_gemini_help: 'Google 的 generateContent，官方位址 https://generativelanguage.googleapis.com，程式會接上 /v1beta/models/模型:generateContent。',
    ai_fmt_custom_help: '請求網址：可以用 {{model}}、{{key}}，也可以帶查詢參數。自訂模板一次回完整答案，不會串流。',
    ai_conn_extra: '額外參數', ai_conn_extra_help: '一個 JSON 物件，會合併進每次請求，例如 {"reasoning_effort":"low"}（OpenAI 相容）或 {"output_config":{"effort":"low"}}（Claude）。金鑰不要寫在這裡。',
    ai_conn_preset: '從範本開始', ai_conn_preset_help: '選一個範本填入下面四欄，再改成你的服務；Claude、Gemini、OpenAI 相容的服務直接選上面的格式就好。',
    preset_openai: 'OpenAI 格式範例', preset_ollama: 'Ollama', preset_azure: 'Azure OpenAI', preset_workers: 'Cloudflare Workers AI',
    ai_conn_headers: '標頭', ai_conn_headers_help: '一行一個「名稱: 內容」，金鑰的地方寫 {{key}}，例如 Authorization: Bearer {{key}}。最多 10 行。',
    ai_conn_body: '請求內容模板', ai_conn_body_help: 'JSON。佔位符放在引號裡，例如 "{{messages}}"；整個值只有一個佔位符時，會換成原本的型別（陣列、數字）。最多 4000 字。',
    ai_conn_answer: '回答位置', ai_conn_answer_help: '回覆 JSON 裡回答文字的位置，用點隔開，例如 choices.0.message.content。',
    ai_conn_vars: '可用的佔位符', ai_conn_vars_text: '{{model}} 模型、{{system}} 系統提示、{{prompt}} 最後一句使用者訊息、{{messages}} 含系統提示的對話（OpenAI 格式）、{{history}} 不含系統提示的對話、{{max_tokens}}、{{temperature}}、{{image}} 圖片 base64、{{image_type}} 圖片類型、{{image_url}} 圖片 data URI、{{key}} 金鑰（只能放在網址或標頭）。',
    ai_sby: '初篩方式', ai_sby_one: '打分介面（systemone）', ai_sby_chat: '對話模型打分', ai_sby_help: '打分介面只有 OpenCode 一類的服務有；DeepSeek、通義等其他服務請選「對話模型打分」。', ai_sby_forced: '這個格式沒有打分介面，初篩用對話模型打分。',
    ai_listed_confirm: '確認開放', ai_required: '這一欄不能留空。', ai_test: '測試連線', ai_test_desc: '逐一問每個模型，約 20 秒內回報；看圖模型會看一張紅色小圖、答對顏色才算通過。',
    ai_test_title: '開始測試連線？', ai_test_text: '會實際呼叫每個模型，花用服務的額度，約 20 秒。', ai_test_run: '開始測試', ai_testing: '測試中…約 20 秒',
    ai_test_none: '還沒有測試結果。', ai_kind_screen: '初篩', ai_kind_review: '複審', ai_kind_chat: '聊天', ai_kind_vision: '看圖', ai_test_at: '測試時間 {time}',
    mem_desc: 'AI 審核的本地記憶：對上廣告樣式的訊息直接處理、不再問 AI；標成誤判的內容一律放行。整台機器人共用，改了立刻影響所有群。',
    mem_add: '新增樣式', mem_test: '測試一段訊息', mem_ads: '廣告樣式', mem_freed: '誤判', mem_search: '搜尋內容或原因…', mem_all: '全部',
    mem_taught: '人工加入', mem_learned: 'AI 學的', col_pattern: '樣式', col_reason: '原因', col_source: '來源', col_hits: '命中', col_time: '時間', col_text: '內容',
    kind_words: '關鍵詞組合', kind_text: '原文片段', src_ai: 'AI 學的', src_admin: '群裡人工判定', src_manual: '網頁手動加入',
    mem_empty_ads: '沒有符合的廣告樣式', mem_empty_freed: '沒有標成誤判的內容', mem_delete: '刪除', mem_delete_title: '刪除這條廣告樣式？',
    mem_delete_text: '之後同類訊息會改交給 AI 判斷。', mem_deleted: '已刪除。', mem_unfree: '取消誤判', mem_unfree_title: '取消這條誤判？',
    mem_unfree_text: '之後同類訊息會照常審核。', mem_unfreed: '已取消誤判。', mem_gone: '這一條已經不在了。',
    mem_content: '內容', mem_hand: '新增方式', mem_hand_text: '貼上廣告原文', mem_hand_words: '關鍵詞組合', mem_text_ph: '把整則廣告貼在這裡…', mem_words_ph: '用空白或逗號隔開，例如：代收 跑分',
    mem_text_rule: '會從原文取兩個以上的特徵詞記成關鍵詞組合；取不到就記前 25 個字。至少 6 個字。',
    mem_words_rule: '1 到 6 個詞，每個至少 2 個字；只有一個詞時至少 4 個字。訊息裡這些詞全部出現才算對上。',
    mem_will: '將記住：', mem_already: '記憶庫已經有這一條：加入會更新原因與時間。', mem_short: '內容太短，至少 6 個字。',
    mem_words_bad: '關鍵詞不符合規則：1 到 6 個詞，每個至少 2 個字；只有一個詞時至少 4 個字。', mem_long: '內容太長。',
    mem_freed_conflict: '這段內容被標成誤判過，先在「誤判」分頁取消誤判才能加入。', mem_reason: '原因（選填）', mem_reason_ph: '例如：跑分廣告',
    mem_save: '加入記憶庫', mem_added: '已加入記憶庫。', mem_renewed: '已更新這一條的原因與時間。',
    mem_test_desc: '看記憶庫現在會怎麼處理一段訊息；不會算進命中次數。', mem_test_ph: '貼上一段訊息…', mem_test_run: '測試',
    mem_result_ad: '會被攔下：對上「{pattern}」', mem_result_reason: '原因：{reason}', mem_result_freed: '標成誤判，不會攔。',
    mem_result_nothing: '沒有對上，會交給 AI 判斷。',
    styles_desc: '逐顆設定機器人在 Telegram 送出的按鈕顏色，所有群一起變。', styles_note_title: '只影響 Telegram 裡的按鈕',
    styles_note: '這裡的顏色只改機器人在 Telegram 送出的按鈕，不會改這個網頁本身；已經送出的舊訊息不會變色。管理員在自訂按鈕自己寫的顏色（紅-標題 - 網址）仍然優先。',
    styles_group: '群組', styles_group_none: '只看私聊頁面', styles_pages: '頁面', styles_search: '搜尋按鈕文字…',
    styles_pick: '點一顆按鈕選顏色', styles_default: '預設顏色：{color}（主機設定）', styles_kept: '已自訂的按鈕', styles_kept_empty: '還沒有自訂顏色的按鈕。',
    styles_reset: '重設', styles_reset_all: '全部重設', styles_reset_all_title: '把所有按鈕改回預設顏色？', styles_reset_all_text: '這台機器人所有自訂的按鈕顏色都會清掉。',
    styles_reset_done: '已改回預設顏色。', styles_set: '已改顏色。', styles_fixed: '這顆按鈕的顏色寫在按鈕本身，不能在這裡改。', styles_no_match: '沒有符合的按鈕。',
    styles_page_group: '群組頁面', styles_page_private: '私聊頁面', styles_loading_group: '正在產生這個群的按鈕…',
    styles_follow_list: '跟隨整份清單（{color}）', styles_list_default: '整份清單的預設顏色', styles_list_default_help: '沒有自己顏色的群都用這個；點下面任一個群可以單獨改。',
    styles_send: '送到我的私聊預覽', styles_sent: '已送到你的私聊：{colored} 顆有顏色，Telegram 都收到了。', styles_sent_lost: '已送到你的私聊，但 Telegram 只留下 {kept}／{colored} 顆按鈕的顏色。', styles_sent_plain: '已送到你的私聊（這一頁的按鈕都沒有顏色）。', styles_sent_unknown: '已送到你的私聊。',
    color_follow: '跟隨預設（{color}）', color_success: '綠色', color_primary: '藍色', color_danger: '紅色', color_none: '無色',
    col_color: '顏色', col_button: '按鈕', col_key: '按鈕代號', col_updated: '更新',
    bc_desc: '發一則訊息給啟用過這台機器人的人：每人只收一則，一秒寄一人，排在機器人其他訊息後面。',
    bc_audience: '對象', bc_audience_desc: 'Telegram 只讓機器人寄給跟它私聊過的人：寄不到的會算出來告訴你，下次仍會再試。',
    bc_paid: '付費啟用（克隆買家）', bc_free: '免費啟用', bc_free_help: '把機器人加進群、升為管理員、綁定群組的人，以及群主。', bc_inactive: '含已停用的群',
    bc_inactive_help: '連機器人已經離開或沒有綁定的群的啟用人也算進去。', bc_people: '{n} 人',
    bc_chatted: '私聊過的人', bc_chatted_help: '私聊過機器人、沒封鎖它的人；多數是做過入群驗證的群成員。', bc_confirm_chatted: '、💬 私聊過 {n} 人',
    bc_content: '內容', bc_content_desc: '一段文字（可帶格式），或一張圖片／影片／動圖加說明；下面可以加連結按鈕。', bc_save: '儲存內容', bc_clear: '清除內容',
    bc_clear_title: '清除廣播內容？', bc_clear_text: '內容和按鈕都會清掉。', bc_saved: '內容已儲存。', bc_unsaved: '內容還沒儲存',
    bc_send: '發送', bc_send_desc: '先預覽，再在 60 秒內確認才會送出。', bc_to_me: '同時把預覽傳到我的 Telegram 私聊', bc_preview_send: '預覽並發送',
    bc_limit: '每天最多 {n} 次（主機設定），今天已發 {today} 次。', bc_no_limit: '不限次數，今天已發 {today} 次。',
    bc_confirm_title: '確認發送給 {n} 人？', bc_confirm_text: '💎 付費 {paid} 人、🆓 免費 {free} 人{chatted}。一秒寄一人，約 {duration}。按下後無法收回；發完會在 Telegram 私訊你結果。',
    bc_confirm_unreachable: '其中 {n} 人上次寄不到，很可能還是寄不到。', bc_confirm_go: '確認發送', bc_expired: '預覽已過期，請再按一次「預覽並發送」。',
    bc_queued: '已排入 {n} 人，一秒寄一人；發完會在 Telegram 私訊你結果。', bc_preview_sent: '預覽已排入你的 Telegram 私聊。',
    bc_kpi_audience: '對象人數', bc_kpi_unreachable: '上次寄不到 {n} 人', bc_kpi_today: '今天已發', bc_kpi_last: '上次結果', bc_none: '還沒發過',
    bc_history: '最近廣播', bc_history_empty: '還沒有廣播紀錄。', col_sent: '時間', col_recipients: '寄給', col_delivered: '送達', col_failed: '寄不到',
    col_uncertain: '結果不明', col_state: '狀態', col_summary: '內容', bc_done: '已完成', bc_sending: '發送中',
    tg_title: '這項目前請在 Telegram 操作', tg_text: '網頁版之後會補上。現在請打開機器人的私聊，傳送下面的指令。',
    tg_steps1: '在 Telegram 打開 @{bot}', tg_steps2: '傳送 {command}', tg_steps3: '照機器人回覆的選單操作',
    tg_clone: '克隆機器人', tg_clone_desc: '建立一台屬於你的機器人（需要 @BotFather 給的 token），或管理已經建立的。',
    tg_trc20: '付費克隆收款', tg_trc20_desc: '收款地址（USDT TRC-20）與各時長的價格。修改會私訊通知所有主機指定的人。',
    tg_ads: '廣告管理', tg_ads_desc: '贊助商、幫助頻道、首頁文字與圖片、群內廣告。',
    tg_clone_open: '在機器人私聊按「克隆機器人」', tg_no_clone: '克隆機器人不能再建立克隆。', tg_no_right: '這一項只有原委者可以操作。',
  },
  'zh-CN': {
    no_access_title: '你没有这一页的权限', save: '保存', saved_toast: '已保存。', create: '创建', export: '导出 CSV',
    copy_command: '复制指令', open_in_tg: '在 Telegram 打开机器人', reload_page: '刷新', refresh_now: '重新查询',
    prefs_title: '语言与时区', prefs_desc: '机器人在 Telegram 对你说话用的语言，以及显示时间用的时区。',
    prefs_web_title: '网页显示语言请用右上角的地球按钮', prefs_web: '这里改的是机器人在 Telegram 私聊对你用的语言。网页有自己的语言切换（右上角地球按钮）；网页选「跟随我在 Telegram 的语言」时，这里一改，网页也跟着换。',
    prefs_web_now: '网页目前固定用 {lang}，不会跟着这里改。',
    language: '机器人语言', language_help: '机器人在 Telegram 的按钮、说明与错误消息都用这个语言。', language_saved: '机器人在 Telegram 的语言已更新。',
    timezone: '时区', timezone_help: '记录与排程的时间都依这个时区显示。', zones_common: '常用（机器人菜单）', zones_all: '所有时区',
    now_in_zone: '这个时区现在是 {time}', language_reload: '语言已更新，页面重新加载中…',
    tags_desc: '你自己的群组分类。标签只有你看得到，用来在「我的群组」快速找到同类的群。', tag_new: '新建标签', tag_name: '标签名称',
    tag_name_ph: '例如：客户群', tag_name_empty: '请输入标签名称。', tag_name_long: '标签名称最多 {n} 个字。', tag_created: '已创建标签。',
    tag_delete: '删除标签', tag_delete_title: '删除标签「{name}」？', tag_delete_text: '群组不受影响，只是拿掉这个标签。', tag_deleted: '已删除标签。',
    tag_count: '{n} 个群', tag_no_groups: '还没有群组用这个标签。', tag_hidden: '另有 {n} 个群你当前不能管理，所以没有列出。',
    tags_title_n: '我的标签（{n}／{max}）', tags_empty_title: '还没有标签', tags_empty_text: '建一个标签来给群组分类，例如「客户群」「测试」。',
    tags_where: '要把标签加到群组上，请到那个群组的「群组标签」页勾选。',
    ops_desc: '业主授权可以操作机器人的人。整台机器人只有这一份名单。', ops_edit: '编辑名单', ops_search: '搜索名字、@用户名或 ID…',
    col_member: '成员', col_id: '用户 ID', ops_seats: '各群状态', ops_remove: '移出名单', ops_remove_selected: '移出所选',
    ops_empty_title: '名单是空的', ops_empty_text: '现在只有业主能操作机器人。加入名单的人可以在业主建的群里操作机器人。', ops_empty_text_ro: '当前只有业主能操作机器人。',
    ops_how_title: '加入之后，请到每个群手动把他设为 Telegram 管理员',
    ops_how: '在业主自己建的群，名单上的人可以操作机器人（私聊面板、群里的指令与口令、白名单与处置权限名单）；在别人建的群，要那个群先把他设为管理员。规则只放过管理员：没设的话，违禁词、AI 审核照样会罚他。只有业主可以增删名单，移出后立刻在所有群失效。',
    ops_owner_only: '只有业主可以修改这份名单。', ops_count: '{n}／{max} 人',
    ops_edit_title: '编辑授权名单', ops_edit_desc: '跟在 Telegram 私聊 /admins 编辑一样。',
    ops_edit_help: '每行一个：@用户名 或 用户 ID 加入名单，前面加 - 移出名单。用 @用户名 时，对方要先在有机器人的群里发过言；找不到时请改用用户 ID。名单最多 {max} 人，一次最多 {lines} 行。',
    ops_edit_ph: '@someone\n123456789\n-@someone', ops_apply: '套用', ops_nothing: '请至少输入一个 @用户名 或用户 ID。',
    ops_done: '已加入 {added} 人、移出 {removed} 人。', ops_done_hint: '请到每个群手动把新加入的人设为管理员；点「各群状态」可以看还差哪些群。',
    ops_unknown: '找不到（@用户名要对方先在有机器人的群里发过言；也可以改填用户 ID）：{list}', ops_full: '名单已满，没有加入：{list}',
    ops_remove_title: '把 {name} 移出名单？', ops_remove_text: '他会立刻不能操作机器人。他在各群的 Telegram 管理员身份不会跟着取消，要的话请到群里手动取消。',
    ops_remove_many_title: '把 {n} 人移出名单？', ops_removed: '已移出名单。', ops_not_listed: '这位成员已经不在名单里了。',
    seats_title: '{name} 在各群的状态', seats_desc: '照 Telegram 现在的管理员名单查的；一分钟内再开会用刚才的结果。',
    seat_admin: '已是管理员', seat_owners: '业主的群，还不是管理员', seat_owners_note: '他在这些群可以操作机器人，但规则不会放过他（照样删消息、记警告；封禁、踢出、禁言不会发生）。请到群里手动把他设为管理员。',
    seat_outside: '别人建的群，还不是管理员', seat_outside_note: '要那个群的群主把他设为管理员，他才能在那里操作机器人。',
    seat_unknown: '查不到', seat_unknown_note: '机器人在这些群不是管理员，或已经不在群里。', seats_none: '机器人当前没有服务中的群。', seats_more: '群太多，只列出前 40 个。',
    seats_asked: '查询时间 {time}',
    standing_desc: '谁能操作这台机器人。业主与原委者在主机设置，网页和机器人都不能改；这一页只能看。',
    st_me: '你的身份', st_owner: '业主', st_principal: '原委者', st_listed: '授权名单', st_none: '没有特别身份', st_commands: '你在私聊能用的指令',
    st_no_commands: '没有业主专用的私聊指令。', st_tree: '权限分组',
    st_owners: '第一组 业主', st_owners_desc: '在这台机器人服务的每个群都能操作机器人，不管群是谁建的、他在不在群里。',
    st_owners_clone: '这台是克隆机器人：业主是买下它的人。', st_nobody: '这台机器人没有设置业主：每个群由那个群的群主各自管理。',
    st_principals: '原委者', st_principals_desc: '管理所有机器人的广告（/ads）与付费克隆的收款（/trc20）；在买家的群里没有任何权限。', st_same_as_owners: '主机没有另外指定，等于业主。',
    st_operators: '第二组 业主授权的管理员（授权名单）', st_operators_desc: '在业主建的群可以像业主一样操作机器人（但不能改这份名单）。', st_open_ops: '打开授权名单',
    st_whitelist: '第三组 白名单', st_whitelist_desc: '每个群各自设置，在群组的「控制权限」页。不能操作机器人，只是群里选定的规则会放过他们。',
    st_fourth: '第四组 别人群里的授权名单成员', st_fourth_desc: '在不是业主建的群，名单上的人要先被那个群设为管理员，才能在那里操作机器人。',
    st_groups: '机器人服务中的群：{n} 个', st_readonly: '业主、原委者由主机设置（app.env），要改请联系管理主机的人。',
    ai_desc: '各群的 AI 审核、AI 助手、色情检测与入群验证「智慧」模式都靠这里的服务运作。',
    ai_switch: '总开关', ai_on: '运作中', ai_off: '已关闭', ai_unfilled: '要先填服务地址与密钥', ai_switch_help: '关闭时，所有群的 AI 功能都暂停。',
    ai_listed_note: '你在授权名单上：可以改模型、额度、判定补充与总开关，也可以测试连线，改动对所有群生效。服务地址与密钥只有业主能改。',
    ai_connection: '服务连线', ai_connection_desc: '密钥会用主机的加密密钥加密后才保存，页面只显示末四码。', ai_base: '服务地址',
    ai_base_help: 'https:// 开头、不含账号密码与查询参数，例如 https://opencode.ai/zen。', ai_key: '密钥', ai_key_set: '已设置 ……{hint}（已加密）',
    ai_key_unset: '未设置', ai_key_filled: '已填', ai_key_new: '设置密钥', ai_key_replace: '更换密钥', ai_key_clear: '清除密钥',
    ai_key_title: '设置 API 密钥', ai_key_text: '密钥在主机加密后才存进数据库，不会出现在任何记录或画面上。', ai_key_bad: '密钥要 8 到 512 个英数符号、不能有空白。',
    ai_key_saved: '密钥已加密保存。', ai_key_clear_title: '清除密钥？', ai_key_clear_text: '清除后总开关会关闭，所有群的 AI 功能暂停。',
    ai_no_seal: '主机缺少 ENCRYPTION_KEY，无法安全保存密钥；请管理主机的人补上后再填。',
    ai_models: '审核模型', ai_models_desc: 'AI 审核先用初筛模型看每条消息，可疑的再交给复审模型。', ai_screen: '初筛模型', ai_screen_help: '英数与 ._:/-，最多 64 字，例如 jev-1.13；留空＝关闭初筛，全部交给复审。',
    ai_review: '复审模型', ai_review_help: '1 到 5 个，用逗号隔开，例如 big-pickle,mimo-v2.6-flash-free。',
    ai_criteria: '判定补充', ai_criteria_help: '用一段话写出在你的群里还有哪些也算广告；所有群一起生效，最多 300 字。写得太宽会把正常聊天判成广告，存好后到群里用「测 文字」试试。',
    ai_criteria_ph: '例如：云控、群发软件、协议号、引流工具的推广也算广告', ai_clear: '清除',
    ai_chat: 'AI 助手（聊天）', ai_chat_model: '聊天模型', ai_chat_model_help: '留空＝关闭 AI 助手。', ai_chat_limit: '每日额度',
    ai_chat_limit_help: '全机器人每 24 小时最多回答几次；0＝暂停。已用 {n} 次。', ai_times: '次',
    ai_vision: '色情检测（看图）', ai_vision_model: '看图模型', ai_vision_model_help: '要能看图的模型，例如 ling-3.0-flash-fin；留空＝关闭看图。',
    ai_vision_on: '看图', ai_vision_on_help: '关闭＝暂停看图（色情检测跟着暂停）；开启时不限张数。今日已看 {n} 张。',
    ai_usage: '今日 AI 审核', ai_reviewed: '送审', ai_removed: '拦截', ai_usage_note: '所有群合计；送审记录保留一天。',
    ai_listed: '授权名单可操作', ai_listed_help: '开启后，授权名单上的人也能打开这一页，改模型、额度、判定补充与总开关（服务地址与密钥仍只有业主能改）。',
    ai_listed_title: '开放给授权名单？', ai_listed_text: '开放后，授权名单（业主 /admins 那一份）上的人，都能在私聊发 /ai 或打开这一页：可以改各个模型、额度、判定补充与总开关，也能测试连线，改动对所有群生效。服务地址与密钥仍只有业主能改。把人移出授权名单，或在这里关闭，就立刻收回。',
    ai_conns: '连线与格式', ai_conns_desc: '每组连线是一个 AI 服务，有自己的格式、地址与密钥；初筛、复审、聊天、看图各自选用哪一组。密钥加密后才保存，页面只显示末四码。', ai_conns_desc_listed: '各功能用的 AI 服务；地址与密钥只有业主能看、能改。',
    ai_conn_add: '新增连线', ai_conn_add_title: '新增哪一种连线？', ai_conn_none: '还没有连线。', ai_conn_edit: '编辑', ai_conn_remove: '删除连线', ai_conn_remove_title: '删除这组连线？', ai_conn_remove_text: '还有功能在用的连线不能删，请先把那些功能改到别的连线。',
    ai_conn_ready: '可用', ai_conn_unfilled: '未填好', ai_conn_used: '用在', ai_conn_unused: '没有功能在用', ai_conn_of: '连线', ai_conn_saved: '连线已保存。', ai_conn_title: '连线 {n}',
    ai_conn_key_none: '密钥未填', ai_conn_key_set: '密钥 ……{hint}（已加密）', ai_conn_key_filled: '密钥已填', ai_conn_key_free: '不需要密钥', ai_conn_clear_text: '用这组连线的功能会停下；复审用的连线清掉时总开关会关闭。',
    ai_conn_name: '名称', ai_conn_name_help: '自己看得懂就好，例如「Claude」「DeepSeek」；留空就显示地址。', ai_conn_format: '格式',
    fmt_openai: 'OpenAI 兼容', fmt_anthropic: 'Claude', fmt_gemini: 'Gemini', fmt_custom: '自定义模板',
    ai_fmt_openai_help: 'OpenCode、OpenAI、DeepSeek、通义（compatible-mode）、OpenRouter 等。程序会接上 /v1/chat/completions；地址已经写到版本（例如 …/compatible-mode/v1）的只接上 /chat/completions。',
    ai_fmt_anthropic_help: 'Anthropic 的 Messages API，官方地址 https://api.anthropic.com，程序会接上 /v1/messages（API 版本 2026-10-21，不送 temperature）。',
    ai_fmt_gemini_help: 'Google 的 generateContent，官方地址 https://generativelanguage.googleapis.com，程序会接上 /v1beta/models/模型:generateContent。',
    ai_fmt_custom_help: '请求网址：可以用 {{model}}、{{key}}，也可以带查询参数。自定义模板一次回完整答案，不会流式输出。',
    ai_conn_extra: '额外参数', ai_conn_extra_help: '一个 JSON 对象，会合并进每次请求，例如 {"reasoning_effort":"low"}（OpenAI 兼容）或 {"output_config":{"effort":"low"}}（Claude）。密钥不要写在这里。',
    ai_conn_preset: '从模板开始', ai_conn_preset_help: '选一个模板填入下面四栏，再改成你的服务；Claude、Gemini、OpenAI 兼容的服务直接选上面的格式就好。',
    preset_openai: 'OpenAI 格式示例', preset_ollama: 'Ollama', preset_azure: 'Azure OpenAI', preset_workers: 'Cloudflare Workers AI',
    ai_conn_headers: '标头', ai_conn_headers_help: '一行一个「名称: 内容」，密钥的地方写 {{key}}，例如 Authorization: Bearer {{key}}。最多 10 行。',
    ai_conn_body: '请求内容模板', ai_conn_body_help: 'JSON。占位符放在引号里，例如 "{{messages}}"；整个值只有一个占位符时，会换成原本的类型（数组、数字）。最多 4000 字。',
    ai_conn_answer: '回答位置', ai_conn_answer_help: '回复 JSON 里回答文字的位置，用点隔开，例如 choices.0.message.content。',
    ai_conn_vars: '可用的占位符', ai_conn_vars_text: '{{model}} 模型、{{system}} 系统提示、{{prompt}} 最后一句用户消息、{{messages}} 含系统提示的对话（OpenAI 格式）、{{history}} 不含系统提示的对话、{{max_tokens}}、{{temperature}}、{{image}} 图片 base64、{{image_type}} 图片类型、{{image_url}} 图片 data URI、{{key}} 密钥（只能放在网址或标头）。',
    ai_sby: '初筛方式', ai_sby_one: '打分接口（systemone）', ai_sby_chat: '对话模型打分', ai_sby_help: '打分接口只有 OpenCode 一类的服务有；DeepSeek、通义等其他服务请选「对话模型打分」。', ai_sby_forced: '这个格式没有打分接口，初筛用对话模型打分。',
    ai_listed_confirm: '确认开放', ai_required: '这一栏不能留空。', ai_test: '测试连线', ai_test_desc: '逐一问每个模型，约 20 秒内回报；看图模型会看一张红色小图、答对颜色才算通过。',
    ai_test_title: '开始测试连线？', ai_test_text: '会实际调用每个模型，花用服务的额度，约 20 秒。', ai_test_run: '开始测试', ai_testing: '测试中…约 20 秒',
    ai_test_none: '还没有测试结果。', ai_kind_screen: '初筛', ai_kind_review: '复审', ai_kind_chat: '聊天', ai_kind_vision: '看图', ai_test_at: '测试时间 {time}',
    mem_desc: 'AI 审核的本地记忆：对上广告样式的消息直接处理、不再问 AI；标成误判的内容一律放行。整台机器人共用，改了立刻影响所有群。',
    mem_add: '新增样式', mem_test: '测试一段消息', mem_ads: '广告样式', mem_freed: '误判', mem_search: '搜索内容或原因…', mem_all: '全部',
    mem_taught: '人工加入', mem_learned: 'AI 学的', col_pattern: '样式', col_reason: '原因', col_source: '来源', col_hits: '命中', col_time: '时间', col_text: '内容',
    kind_words: '关键词组合', kind_text: '原文片段', src_ai: 'AI 学的', src_admin: '群里人工判定', src_manual: '网页手动加入',
    mem_empty_ads: '没有符合的广告样式', mem_empty_freed: '没有标成误判的内容', mem_delete: '删除', mem_delete_title: '删除这条广告样式？',
    mem_delete_text: '之后同类消息会改交给 AI 判断。', mem_deleted: '已删除。', mem_unfree: '取消误判', mem_unfree_title: '取消这条误判？',
    mem_unfree_text: '之后同类消息会照常审核。', mem_unfreed: '已取消误判。', mem_gone: '这一条已经不在了。',
    mem_content: '内容', mem_hand: '新增方式', mem_hand_text: '粘贴广告原文', mem_hand_words: '关键词组合', mem_text_ph: '把整条广告粘贴在这里…', mem_words_ph: '用空格或逗号隔开，例如：代收 跑分',
    mem_text_rule: '会从原文取两个以上的特征词记成关键词组合；取不到就记前 25 个字。至少 6 个字。',
    mem_words_rule: '1 到 6 个词，每个至少 2 个字；只有一个词时至少 4 个字。消息里这些词全部出现才算对上。',
    mem_will: '将记住：', mem_already: '记忆库已经有这一条：加入会更新原因与时间。', mem_short: '内容太短，至少 6 个字。',
    mem_words_bad: '关键词不符合规则：1 到 6 个词，每个至少 2 个字；只有一个词时至少 4 个字。', mem_long: '内容太长。',
    mem_freed_conflict: '这段内容被标成误判过，先在「误判」标签页取消误判才能加入。', mem_reason: '原因（选填）', mem_reason_ph: '例如：跑分广告',
    mem_save: '加入记忆库', mem_added: '已加入记忆库。', mem_renewed: '已更新这一条的原因与时间。',
    mem_test_desc: '看记忆库现在会怎么处理一段消息；不会算进命中次数。', mem_test_ph: '粘贴一段消息…', mem_test_run: '测试',
    mem_result_ad: '会被拦下：对上「{pattern}」', mem_result_reason: '原因：{reason}', mem_result_freed: '标成误判，不会拦。',
    mem_result_nothing: '没有对上，会交给 AI 判断。',
    styles_desc: '逐个设置机器人在 Telegram 发出的按钮颜色，所有群一起变。', styles_note_title: '只影响 Telegram 里的按钮',
    styles_note: '这里的颜色只改机器人在 Telegram 发出的按钮，不会改这个网页本身；已经发出的旧消息不会变色。管理员在自定义按钮自己写的颜色（红-标题 - 网址）仍然优先。',
    styles_group: '群组', styles_group_none: '只看私聊页面', styles_pages: '页面', styles_search: '搜索按钮文字…',
    styles_pick: '点一个按钮选颜色', styles_default: '默认颜色：{color}（主机设置）', styles_kept: '已自定义的按钮', styles_kept_empty: '还没有自定义颜色的按钮。',
    styles_reset: '重设', styles_reset_all: '全部重设', styles_reset_all_title: '把所有按钮改回默认颜色？', styles_reset_all_text: '这台机器人所有自定义的按钮颜色都会清掉。',
    styles_reset_done: '已改回默认颜色。', styles_set: '已改颜色。', styles_fixed: '这个按钮的颜色写在按钮本身，不能在这里改。', styles_no_match: '没有符合的按钮。',
    styles_page_group: '群组页面', styles_page_private: '私聊页面', styles_loading_group: '正在生成这个群的按钮…',
    styles_follow_list: '跟随整份列表（{color}）', styles_list_default: '整份列表的默认颜色', styles_list_default_help: '没有自己颜色的群都用这个；点下面任一个群可以单独改。',
    styles_send: '发到我的私聊预览', styles_sent: '已发到你的私聊：{colored} 个有颜色，Telegram 都收到了。', styles_sent_lost: '已发到你的私聊，但 Telegram 只留下 {kept}／{colored} 个按钮的颜色。', styles_sent_plain: '已发到你的私聊（这一页的按钮都没有颜色）。', styles_sent_unknown: '已发到你的私聊。',
    color_follow: '跟随默认（{color}）', color_success: '绿色', color_primary: '蓝色', color_danger: '红色', color_none: '无色',
    col_color: '颜色', col_button: '按钮', col_key: '按钮代号', col_updated: '更新',
    bc_desc: '发一条消息给启用过这台机器人的人：每人只收一条，一秒寄一人，排在机器人其他消息后面。',
    bc_audience: '对象', bc_audience_desc: 'Telegram 只让机器人寄给跟它私聊过的人：寄不到的会算出来告诉你，下次仍会再试。',
    bc_paid: '付费启用（克隆买家）', bc_free: '免费启用', bc_free_help: '把机器人加进群、升为管理员、绑定群组的人，以及群主。', bc_inactive: '含已停用的群',
    bc_inactive_help: '连机器人已经离开或没有绑定的群的启用人也算进去。', bc_people: '{n} 人',
    bc_chatted: '私聊过的人', bc_chatted_help: '私聊过机器人、没屏蔽它的人；多数是做过入群验证的群成员。', bc_confirm_chatted: '、💬 私聊过 {n} 人',
    bc_content: '内容', bc_content_desc: '一段文字（可带格式），或一张图片／视频／动图加说明；下面可以加链接按钮。', bc_save: '保存内容', bc_clear: '清除内容',
    bc_clear_title: '清除广播内容？', bc_clear_text: '内容和按钮都会清掉。', bc_saved: '内容已保存。', bc_unsaved: '内容还没保存',
    bc_send: '发送', bc_send_desc: '先预览，再在 60 秒内确认才会发出。', bc_to_me: '同时把预览发到我的 Telegram 私聊', bc_preview_send: '预览并发送',
    bc_limit: '每天最多 {n} 次（主机设置），今天已发 {today} 次。', bc_no_limit: '不限次数，今天已发 {today} 次。',
    bc_confirm_title: '确认发送给 {n} 人？', bc_confirm_text: '💎 付费 {paid} 人、🆓 免费 {free} 人{chatted}。一秒寄一人，约 {duration}。按下后无法收回；发完会在 Telegram 私信你结果。',
    bc_confirm_unreachable: '其中 {n} 人上次寄不到，很可能还是寄不到。', bc_confirm_go: '确认发送', bc_expired: '预览已过期，请再点一次「预览并发送」。',
    bc_queued: '已排入 {n} 人，一秒寄一人；发完会在 Telegram 私信你结果。', bc_preview_sent: '预览已排入你的 Telegram 私聊。',
    bc_kpi_audience: '对象人数', bc_kpi_unreachable: '上次寄不到 {n} 人', bc_kpi_today: '今天已发', bc_kpi_last: '上次结果', bc_none: '还没发过',
    bc_history: '最近广播', bc_history_empty: '还没有广播记录。', col_sent: '时间', col_recipients: '寄给', col_delivered: '送达', col_failed: '寄不到',
    col_uncertain: '结果不明', col_state: '状态', col_summary: '内容', bc_done: '已完成', bc_sending: '发送中',
    tg_title: '这项当前请在 Telegram 操作', tg_text: '网页版之后会补上。现在请打开机器人的私聊，发送下面的指令。',
    tg_steps1: '在 Telegram 打开 @{bot}', tg_steps2: '发送 {command}', tg_steps3: '照机器人回复的菜单操作',
    tg_clone: '克隆机器人', tg_clone_desc: '创建一台属于你的机器人（需要 @BotFather 给的 token），或管理已经创建的。',
    tg_trc20: '付费克隆收款', tg_trc20_desc: '收款地址（USDT TRC-20）与各时长的价格。修改会私信通知所有主机指定的人。',
    tg_ads: '广告管理', tg_ads_desc: '赞助商、帮助频道、首页文字与图片、群内广告。',
    tg_clone_open: '在机器人私聊点「克隆机器人」', tg_no_clone: '克隆机器人不能再创建克隆。', tg_no_right: '这一项只有原委者可以操作。',
  },
  en: {
    no_access_title: 'You cannot open this page', save: 'Save', saved_toast: 'Saved.', create: 'Create', export: 'Export CSV',
    copy_command: 'Copy command', open_in_tg: 'Open the bot in Telegram', reload_page: 'Reload', refresh_now: 'Ask again',
    prefs_title: 'Language & time zone', prefs_desc: 'The language the bot speaks to you in Telegram, and the time zone times are shown in.',
    prefs_web_title: "For this page's language, use the globe button at the top right", prefs_web: 'This sets the language the bot uses with you in your Telegram private chat. The page has its own language switch (the globe at the top right); when it is set to "Same as my Telegram language", the page changes along with this.',
    prefs_web_now: 'The page is set to {lang} and stays so whatever you choose here.',
    language: "Bot's language", language_help: "The bot's buttons, help and error messages in Telegram use it.", language_saved: "The bot's language in Telegram is updated.",
    timezone: 'Time zone', timezone_help: 'Records and schedules are shown in this time zone.', zones_common: "Common (the bot's menu)", zones_all: 'All time zones',
    now_in_zone: 'It is {time} there now', language_reload: 'Language changed; reloading…',
    tags_desc: 'Your own way of sorting groups. Only you see your tags.', tag_new: 'New tag', tag_name: 'Tag name',
    tag_name_ph: 'e.g. Clients', tag_name_empty: 'Enter a name.', tag_name_long: 'A tag name has at most {n} characters.', tag_created: 'Tag created.',
    tag_delete: 'Delete tag', tag_delete_title: 'Delete the tag "{name}"?', tag_delete_text: 'The groups stay; they only lose the tag.', tag_deleted: 'Tag deleted.',
    tag_count: '{n} groups', tag_no_groups: 'No group has this tag yet.', tag_hidden: '{n} more you cannot manage now are not listed.',
    tags_title_n: 'My tags ({n}/{max})', tags_empty_title: 'No tags yet', tags_empty_text: 'Make a tag to sort your groups, e.g. "Clients" or "Tests".',
    tags_where: "To tag a group, tick the tag on that group's Group tags page.",
    ops_desc: 'The people the owners authorized to operate the bot. One list for the whole bot.', ops_edit: 'Edit the list', ops_search: 'Search names, @usernames or IDs…',
    col_member: 'Member', col_id: 'User ID', ops_seats: 'Per group', ops_remove: 'Remove from the list', ops_remove_selected: 'Remove selected',
    ops_empty_title: 'The list is empty', ops_empty_text: 'Only the owners operate the bot now. Listed people operate it in the groups the owners created.', ops_empty_text_ro: 'Only the owners operate the bot now.',
    ops_how_title: 'Once listed, make them a Telegram administrator in each group yourself',
    ops_how: "In a group an owner created, listed people operate the bot (the private panel, the group's commands and words, its whitelist and moderator list); in anyone else's group, that group must make them an administrator first. The rules spare administrators only: otherwise banned words and the AI review still punish them. Only the owners change the list; off it, someone operates nothing anywhere, at once.",
    ops_owner_only: 'Only the owners change this list.', ops_count: '{n}/{max}',
    ops_edit_title: 'Edit the authorized list', ops_edit_desc: 'The same as editing it with /admins in Telegram.',
    ops_edit_help: 'One per line: @username or user ID adds, a leading - removes. An @username works once the bot has seen them post in a group; otherwise use the user ID. At most {max} people, {lines} lines at a time.',
    ops_edit_ph: '@someone\n123456789\n-@someone', ops_apply: 'Apply', ops_nothing: 'Enter at least one @username or user ID.',
    ops_done: '{added} added, {removed} removed.', ops_done_hint: 'Make the people you added administrators in each group yourself; "Per group" shows where that is still to do.',
    ops_unknown: 'Not found (an @username needs them to have posted where the bot is; or use the user ID): {list}', ops_full: 'The list is full; not added: {list}',
    ops_remove_title: 'Remove {name} from the list?', ops_remove_text: 'They stop operating the bot at once. Being a Telegram administrator of a group is not taken with it; remove that in the group if you mean to.',
    ops_remove_many_title: 'Remove {n} people from the list?', ops_removed: 'Removed from the list.', ops_not_listed: 'This member is not on the list any more.',
    seats_title: '{name} in each group', seats_desc: "Asked of Telegram's administrator lists now; opened again within a minute, the same answer is shown.",
    seat_admin: 'An administrator', seat_owners: "An owner's group, not an administrator yet", seat_owners_note: 'They operate the bot here, but the rules still take them for a member (their messages removed, warnings counted; never banned, removed or muted). Make them an administrator in the group yourself.',
    seat_outside: "Someone else's group, not an administrator", seat_outside_note: "That group's owner must make them an administrator before they operate the bot there.",
    seat_unknown: 'Not known', seat_unknown_note: 'The bot is no administrator there, or is out of the group.', seats_none: 'The bot serves no group yet.', seats_more: 'Too many chats: the first 40 are shown.',
    seats_asked: 'Asked at {time}',
    standing_desc: "Who may operate this bot. The owners and principals are set on the host; neither the bot nor this page changes them. Read only.",
    st_me: 'You', st_owner: 'Owner', st_principal: 'Principal', st_listed: 'Authorized list', st_none: 'No special standing', st_commands: 'Your private commands',
    st_no_commands: 'No owners-only private commands.', st_tree: 'Who is who',
    st_owners: 'Group 1 · Owners', st_owners_desc: 'Operate the bot in every group it serves, whoever created the group and whether they are in it or not.',
    st_owners_clone: 'This is a clone: its owner is whoever bought it.', st_nobody: "This bot names no owner: each group is its creator's.",
    st_principals: 'Principals', st_principals_desc: "Run every bot's advertising (/ads) and what clones cost (/trc20); nothing in a buyer's groups.", st_same_as_owners: 'The host names none apart: the owners.',
    st_operators: 'Group 2 · Authorized by the owners', st_operators_desc: 'Operate the bot as the owners do in the groups an owner created (but cannot change this list).', st_open_ops: 'Open the list',
    st_whitelist: 'Group 3 · Whitelist', st_whitelist_desc: "Set group by group, on the group's Control page. No right to operate the bot; the rules the group chose pass them by.",
    st_fourth: "Group 4 · Listed people in others' groups", st_fourth_desc: "In a group no owner created, a listed person operates the bot once that group makes them an administrator.",
    st_groups: 'Groups the bot serves: {n}', st_readonly: 'The owners and principals are set on the host (app.env); ask whoever runs it to change them.',
    ai_desc: "Every group's AI review, AI assistant, NSFW check and smart join verification run on this service.",
    ai_switch: 'Switch', ai_on: 'Running', ai_off: 'Off', ai_unfilled: 'Fill in the address and key first', ai_switch_help: 'While it is off, AI pauses in every group.',
    ai_listed_note: 'You are on the authorized list: you set the models, the limits, the criteria and the switch, and run the test, for every group. The address and the key are the owners\' to set.',
    ai_connection: 'Connection', ai_connection_desc: "The key is sealed with the host's encryption key before it is stored; the page shows its last four characters only.", ai_base: 'Address',
    ai_base_help: 'Starting with https://, no credentials or query, e.g. https://opencode.ai/zen.', ai_key: 'Key', ai_key_set: 'Set …{hint} (sealed)',
    ai_key_unset: 'Not set', ai_key_filled: 'Set', ai_key_new: 'Set the key', ai_key_replace: 'Replace the key', ai_key_clear: 'Clear the key',
    ai_key_title: 'Set the API key', ai_key_text: 'The key is sealed on the host before it is stored, and shows in no record or page.', ai_key_bad: 'A key is 8 to 512 characters, no spaces.',
    ai_key_saved: 'The key is sealed and saved.', ai_key_clear_title: 'Clear the key?', ai_key_clear_text: 'The switch turns off and AI pauses in every group.',
    ai_no_seal: 'The host has no ENCRYPTION_KEY, so no key can be kept safely; ask whoever runs the host to add it.',
    ai_models: 'Review models', ai_models_desc: 'The AI review screens each message with the screening model and passes doubtful ones to the review models.', ai_screen: 'Screening model', ai_screen_help: 'Letters, digits and ._:/-, up to 64, e.g. jev-1.13; empty switches screening off (the review decides alone).',
    ai_review: 'Review models', ai_review_help: '1 to 5, comma-separated, e.g. big-pickle,mimo-v2.6-flash-free.',
    ai_criteria: 'Own criteria', ai_criteria_help: 'A passage saying what else counts as an ad in your groups; every group, at most 300 characters. Too broad a wording makes ordinary chat an ad: try it in a group with the test word.',
    ai_criteria_ph: 'e.g. promoting mass-messaging tools counts as an ad', ai_clear: 'Clear',
    ai_chat: 'AI assistant (chat)', ai_chat_model: 'Chat model', ai_chat_model_help: 'Empty switches the assistant off.', ai_chat_limit: 'Daily limit',
    ai_chat_limit_help: 'Answers per 24 hours across the bot; 0 pauses it. {n} used.', ai_times: 'answers',
    ai_vision: 'NSFW check (vision)', ai_vision_model: 'Vision model', ai_vision_model_help: 'A model that reads pictures, e.g. ling-3.0-flash-fin; empty switches pictures off.',
    ai_vision_on: 'Pictures', ai_vision_on_help: 'Off pauses pictures (and the NSFW check); on has no daily limit. {n} looked at today.',
    ai_usage: "Today's AI review", ai_reviewed: 'Reviewed', ai_removed: 'Removed', ai_usage_note: 'All groups; reviews are kept a day.',
    ai_listed: 'Open to the authorized list', ai_listed_help: 'Once on, the authorized list opens this page too and sets the models, the limits, the criteria and the switch (the address and key stay the owners\').',
    ai_listed_title: 'Open /ai to the authorized list?', ai_listed_text: "Whoever is on the authorized list (the owners' /admins) may then send /ai or open this page: they set the models, the limits, the criteria and the switch, and run the test, for every group. The address and the key stay the owners' to set. Taking someone off the list, or closing it here, ends it at once.",
    ai_conns: 'Connections & format', ai_conns_desc: 'Each connection is one AI service with its own format, address and key; screening, review, chat and vision each choose one. Keys are sealed before they are stored; the page shows their last four characters only.', ai_conns_desc_listed: "The AI services the parts use; their addresses and keys are the owners' to see and set.",
    ai_conn_add: 'Add a connection', ai_conn_add_title: 'Which kind of connection?', ai_conn_none: 'No connection yet.', ai_conn_edit: 'Edit', ai_conn_remove: 'Remove', ai_conn_remove_title: 'Remove this connection?', ai_conn_remove_text: 'One a part still uses cannot be removed: move those parts to another connection first.',
    ai_conn_ready: 'Ready', ai_conn_unfilled: 'Not filled in', ai_conn_used: 'Used by', ai_conn_unused: 'No part uses it', ai_conn_of: 'Connection', ai_conn_saved: 'Connection saved.', ai_conn_title: 'Connection {n}',
    ai_conn_key_none: 'key not set', ai_conn_key_set: 'key …{hint} (sealed)', ai_conn_key_filled: 'key set', ai_conn_key_free: 'no key needed', ai_conn_clear_text: "The parts using this connection stop; clearing the review's switches AI off.",
    ai_conn_name: 'Name', ai_conn_name_help: 'Any name you recognize, e.g. Claude or DeepSeek; empty shows the address.', ai_conn_format: 'Format',
    fmt_openai: 'OpenAI-compatible', fmt_anthropic: 'Claude', fmt_gemini: 'Gemini', fmt_custom: 'Custom template',
    ai_fmt_openai_help: 'OpenCode, OpenAI, DeepSeek, Qwen compatible mode, OpenRouter… /v1/chat/completions is added; an address that already ends in a version (…/compatible-mode/v1) only gets /chat/completions.',
    ai_fmt_anthropic_help: "Anthropic's Messages API, https://api.anthropic.com; /v1/messages is added (API version 2026-10-21, no temperature sent).",
    ai_fmt_gemini_help: "Google's generateContent, https://generativelanguage.googleapis.com; /v1beta/models/<model>:generateContent is added.",
    ai_fmt_custom_help: 'The request address: {{model}} and {{key}} may be used, and a query too. A custom template answers in one piece, never streamed.',
    ai_conn_extra: 'Extra fields', ai_conn_extra_help: 'A JSON object merged into every request, e.g. {"reasoning_effort":"low"} (OpenAI-compatible) or {"output_config":{"effort":"low"}} (Claude). Never put a key here.',
    ai_conn_preset: 'Start from a template', ai_conn_preset_help: 'Pick one to fill the four fields below, then change it to your service; for Claude, Gemini or an OpenAI-compatible service, choose that format above instead.',
    preset_openai: 'OpenAI-style example', preset_ollama: 'Ollama', preset_azure: 'Azure OpenAI', preset_workers: 'Cloudflare Workers AI',
    ai_conn_headers: 'Headers', ai_conn_headers_help: 'One "Name: value" a line; write {{key}} where the key goes, e.g. Authorization: Bearer {{key}}. At most 10.',
    ai_conn_body: 'Request body template', ai_conn_body_help: 'JSON. Placeholders go inside quotes, e.g. "{{messages}}"; a value that is one placeholder alone takes its own type (an array, a number). At most 4000 characters.',
    ai_conn_answer: 'Answer path', ai_conn_answer_help: "Where the answer's text is in the reply, dot-separated, e.g. choices.0.message.content.",
    ai_conn_vars: 'Placeholders', ai_conn_vars_text: '{{model}} the model, {{system}} the system prompt, {{prompt}} the last user message, {{messages}} the conversation with the system prompt (OpenAI style), {{history}} without it, {{max_tokens}}, {{temperature}}, {{image}} the picture in base64, {{image_type}} its type, {{image_url}} its data URI, {{key}} the key (address or headers only).',
    ai_sby: 'Screening asked by', ai_sby_one: 'systemone', ai_sby_chat: 'Chat question', ai_sby_help: 'Only OpenCode-like services have systemone; for DeepSeek, Qwen and the like, choose a chat question.', ai_sby_forced: 'This format has no systemone: screening is asked as a chat question.',
    ai_listed_confirm: 'Open it', ai_required: 'This cannot be left empty.', ai_test: 'Test', ai_test_desc: 'Asks each model in turn and reports within about 20 seconds; the vision model must name the colour of a small red picture.',
    ai_test_title: 'Run the test?', ai_test_text: "It calls every model for real and spends the service's quota; about 20 seconds.", ai_test_run: 'Run the test', ai_testing: 'Testing… about 20 seconds',
    ai_test_none: 'No test yet.', ai_kind_screen: 'Screening', ai_kind_review: 'Review', ai_kind_chat: 'Chat', ai_kind_vision: 'Vision', ai_test_at: 'Tested at {time}',
    mem_desc: "The AI review's own memory: a message matching an ad pattern is dealt with at once, without asking the AI; a text freed as mistaken always passes. Shared by the whole bot: a change applies to every group at once.",
    mem_add: 'Add a pattern', mem_test: 'Test a message', mem_ads: 'Ad patterns', mem_freed: 'Mistaken', mem_search: 'Search text or reason…', mem_all: 'All',
    mem_taught: 'By people', mem_learned: 'By the AI', col_pattern: 'Pattern', col_reason: 'Reason', col_source: 'Source', col_hits: 'Hits', col_time: 'Time', col_text: 'Text',
    kind_words: 'Words', kind_text: 'Text', src_ai: 'Learned by the AI', src_admin: 'Judged in a group', src_manual: 'Added on the web',
    mem_empty_ads: 'No ad pattern matches', mem_empty_freed: 'Nothing freed as mistaken', mem_delete: 'Delete', mem_delete_title: 'Delete this ad pattern?',
    mem_delete_text: 'Messages like it go to the AI again.', mem_deleted: 'Deleted.', mem_unfree: 'Take back', mem_unfree_title: 'Take this back?',
    mem_unfree_text: 'Messages like it are reviewed as usual again.', mem_unfreed: 'Taken back.', mem_gone: 'This one is gone already.',
    mem_content: 'Content', mem_hand: 'How', mem_hand_text: 'Paste an ad', mem_hand_words: 'Combine words', mem_text_ph: 'Paste the whole ad here…', mem_words_ph: 'Separated by spaces or commas, e.g. 代收 跑分',
    mem_text_rule: 'Two or more telltale words of the text are kept as words; failing that, its first 25 characters. At least 6 characters.',
    mem_words_rule: '1 to 6 words of 2 characters or more; a single word needs 4. A message matches when all of them are in it.',
    mem_will: 'Will keep:', mem_already: 'Already kept: adding renews its reason and time.', mem_short: 'Too short: at least 6 characters.',
    mem_words_bad: 'The words do not fit: 1 to 6 words of 2 characters or more; a single word needs 4.', mem_long: 'Too long.',
    mem_freed_conflict: 'This text was freed as mistaken; take that back on the Mistaken tab first.', mem_reason: 'Reason (optional)', mem_reason_ph: 'e.g. scoring ad',
    mem_save: 'Add to the memory', mem_added: 'Added to the memory.', mem_renewed: 'Its reason and time were renewed.',
    mem_test_desc: 'How the memory would treat a message now; no hit is counted.', mem_test_ph: 'Paste a message…', mem_test_run: 'Test',
    mem_result_ad: 'Removed: matches "{pattern}"', mem_result_reason: 'Reason: {reason}', mem_result_freed: 'Freed as mistaken: passes.',
    mem_result_nothing: 'No match: the AI decides.',
    styles_desc: 'The color of each button the bot sends in Telegram, the same in every group.', styles_note_title: 'Telegram buttons only',
    styles_note: "These colors change the buttons the bot sends in Telegram, not this page; messages already sent keep their colors. A color an administrator wrote into a custom button still comes first.",
    styles_group: 'Group', styles_group_none: 'Private pages only', styles_pages: 'Pages', styles_search: 'Search button text…',
    styles_pick: 'Tap a button to choose its color', styles_default: 'Default: {color} (set on the host)', styles_kept: 'Buttons with their own color', styles_kept_empty: 'No button has its own color yet.',
    styles_reset: 'Reset', styles_reset_all: 'Reset all', styles_reset_all_title: 'Every button back to the default color?', styles_reset_all_text: "Every color chosen for this bot's buttons is cleared.",
    styles_reset_done: 'Back to the default color.', styles_set: 'Color changed.', styles_fixed: 'This button carries its own color; it cannot be changed here.', styles_no_match: 'No button matches.',
    styles_page_group: 'Group pages', styles_page_private: 'Private pages', styles_loading_group: "Drawing this group's buttons…",
    styles_follow_list: "Follow the whole list ({color})", styles_list_default: "The whole list's color", styles_list_default_help: 'Every chat without a color of its own takes this; tap any chat below to give it its own.',
    styles_send: 'Preview in my private chat', styles_sent: 'Sent to your private chat: {colored} colored, all kept by Telegram.', styles_sent_lost: 'Sent to your private chat, but Telegram kept the color of only {kept} of {colored} buttons.', styles_sent_plain: 'Sent to your private chat (no button on this page has a color).', styles_sent_unknown: 'Sent to your private chat.',
    color_follow: 'Default ({color})', color_success: 'Green', color_primary: 'Blue', color_danger: 'Red', color_none: 'None',
    col_color: 'Color', col_button: 'Button', col_key: 'Key', col_updated: 'Updated',
    bc_desc: 'One message to the people who enabled this bot: one copy each, one a second, behind the bot\'s other messages.',
    bc_audience: 'Audience', bc_audience_desc: 'Telegram lets a bot write only to people who have opened it: those it cannot reach are counted and reported, and tried again next time.',
    bc_paid: 'Paid (clone buyers)', bc_free: 'Free', bc_free_help: 'Whoever brought the bot into a group, promoted it or bound it, and group creators.', bc_inactive: 'Groups left included',
    bc_inactive_help: 'Counts the people of groups the bot has left or never bound too.', bc_people: '{n} people',
    bc_chatted: 'Opened the bot', bc_chatted_help: 'Wrote to the bot privately and did not block it; mostly members who passed a join check.', bc_confirm_chatted: ', 💬 {n} who opened the bot',
    bc_content: 'Content', bc_content_desc: 'Text with formatting, or a picture, video or GIF with a caption; link buttons below.', bc_save: 'Save the content', bc_clear: 'Clear',
    bc_clear_title: 'Clear the broadcast?', bc_clear_text: 'The content and its buttons are cleared.', bc_saved: 'Content saved.', bc_unsaved: 'Unsaved changes',
    bc_send: 'Send', bc_send_desc: 'Preview first, then confirm within 60 seconds.', bc_to_me: 'Also put the preview into my Telegram chat', bc_preview_send: 'Preview and send',
    bc_limit: 'At most {n} a day (set on the host); {today} sent today.', bc_no_limit: 'No daily limit; {today} sent today.',
    bc_confirm_title: 'Send to {n} people?', bc_confirm_text: '💎 {paid} paid, 🆓 {free} free{chatted}. One a second, about {duration}. It cannot be taken back; the result follows in Telegram.',
    bc_confirm_unreachable: '{n} of them were unreachable last time and likely still are.', bc_confirm_go: 'Send', bc_expired: 'The preview expired; press "Preview and send" again.',
    bc_queued: 'Queued to {n} people, one a second; the result follows in Telegram.', bc_preview_sent: 'The preview is on its way to your Telegram chat.',
    bc_kpi_audience: 'Audience', bc_kpi_unreachable: '{n} unreachable last time', bc_kpi_today: 'Sent today', bc_kpi_last: 'Last result', bc_none: 'None yet',
    bc_history: 'Recent broadcasts', bc_history_empty: 'No broadcast yet.', col_sent: 'Time', col_recipients: 'To', col_delivered: 'Delivered', col_failed: 'Unreachable',
    col_uncertain: 'Unknown', col_state: 'State', col_summary: 'Content', bc_done: 'Done', bc_sending: 'Sending',
    tg_title: 'For now, this is done in Telegram', tg_text: 'The web gets it later. Open the bot\'s private chat and send the command below.',
    tg_steps1: 'Open @{bot} in Telegram', tg_steps2: 'Send {command}', tg_steps3: "Follow the bot's menu",
    tg_clone: 'Clone the bot', tg_clone_desc: 'Make a bot of your own (with a token from @BotFather), or manage the one you made.',
    tg_trc20: 'Paid cloning', tg_trc20_desc: 'The receiving address (USDT TRC-20) and the prices. A change is told to everyone the host names.',
    tg_ads: 'Advertising', tg_ads_desc: 'Sponsors, the help channel, the home text and picture, the ads in groups.',
    tg_clone_open: 'Press "Clone" in the bot\'s private chat', tg_no_clone: 'A clone cannot make clones.', tg_no_right: 'Only the principals can do this.',
  },
};

const BASE = '/api/p/private';
const COLORS = ['success', 'primary', 'danger', 'none'];
let T = (key) => key;

// ------------------------------------------------------------ helpers ----
function begin(ctx) {
  T = ctx.ui.translator(TEXTS);
  // This area's spacing applies while its page is shown, and no longer.
  ctx.mount.classList.add('pv-root');
  ctx.onLeave(() => ctx.mount.classList.remove('pv-root'));
  return T;
}
/** GET `path` for the page: its JSON, or null when the page is gone or the person may not see it (a card says so). */
async function fetchPage(ctx, path) {
  const { ui, el } = ctx;
  ctx.mount.textContent = '';
  ctx.mount.append(ui.skeleton({ kind: 'rows', count: 3 }));
  try {
    const data = await ctx.api.get(path, { quiet: true });
    if (!ctx.alive()) return null;
    ctx.mount.textContent = '';
    return data;
  } catch (error) {
    if (!ctx.alive() || error.status === 401) return null;
    if (error.status === 403) {
      ctx.mount.textContent = '';
      ctx.mount.append(el('div', { class: 'card' }, ui.empty({ icon: 'lock', title: T('no_access_title'), text: error.message,
        action: { label: ctx.t('go_groups'), icon: 'grid', href: '/p/groups', kind: 'secondary' } })));
      return null;
    }
    throw error;
  }
}
/** Save one field: its "saving…" and tick, or its error under it (and `revert`). The answer, or null. */
async function saving(field, work, revert) {
  field.setError(null);
  field.setSaving(true);
  try {
    const out = await work();
    field.setSaving(false);
    field.setSaved();
    return out;
  } catch (error) {
    field.setSaving(false);
    if (error.status !== 401 && error.status !== 409) field.setError(error.message);
    if (revert) revert();
    return null;
  }
}
/** A person as the page names them. */
function nameOf(p) {
  return (p && (p.name || (p.username ? '@' + p.username : ''))) || String((p && p.id) || '');
}
function personCell(ctx, p) {
  const { el, ui } = ctx;
  return el('div', { class: 'pv-person' }, ui.avatar(nameOf(p), p.id, 'sm'),
    el('div', { class: 'pv-person-text' }, el('strong', { text: nameOf(p) }), p.username && p.name ? el('small', { text: '@' + p.username }) : null));
}
function personChip(ctx, p) {
  const { el, ui } = ctx;
  return el('span', { class: 'pv-chip', title: String(p.id) }, ui.avatar(nameOf(p), p.id, 'sm'), el('span', { text: nameOf(p) }));
}
function groupLink(ctx, g) {
  const { el, ui } = ctx;
  return el('a', { class: 'pv-chip is-link', href: '/g/' + encodeURIComponent(g.id) + '/overview' }, ui.avatar(g.title, g.id, 'sm'), el('span', { text: g.title || String(g.id) }));
}
function download(name, text) {
  const blob = new Blob(['﻿' + text], { type: 'text/csv;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
const csvCell = (v) => '"' + String(v ?? '').replace(/"/g, '""') + '"';
/** The page's own language when one is chosen with the globe (it is then sent as x-dashboard-lang), else null: the page follows Telegram. */
function chosenPageLanguage() {
  try {
    const v = localStorage.getItem('gouer.dashboard.lang');
    return v === 'zh-TW' || v === 'zh-CN' || v === 'en' ? v : null;
  } catch (_) { return null; }
}
/** The time of day in `zone`, now. */
function clockIn(zone, lang) {
  const tag = lang === 'en' ? 'en' : lang === 'zh-TW' ? 'zh-Hant-TW' : 'zh-Hans-CN';
  try {
    const now = new Date();
    const day = new Intl.DateTimeFormat(tag, { timeZone: zone, weekday: 'short' }).format(now);
    const time = new Intl.DateTimeFormat(tag, { timeZone: zone, hour: '2-digit', minute: '2-digit', hour12: false }).format(now);
    return day + ' ' + time;
  } catch (_) { return ''; }
}

// -------------------------------------------------- 語言與時區 (prefs) ----
async function prefsPage(ctx) {
  const { ui, el } = ctx;
  begin(ctx);
  ctx.setTitle(T('prefs_title'));
  ctx.setDescription(T('prefs_desc'));
  const data = await fetchPage(ctx, BASE + '/prefs');
  if (!data) return;
  let current = { language: data.language, timezone: data.timezone };
  const common = data.common || [];
  const zones = common.map((z) => ({ value: z, label: z, group: T('zones_common') }))
    .concat((data.timezones || []).filter((z) => !common.includes(z)).map((z) => ({ value: z, label: z, group: T('zones_all') })));
  if (!zones.some((z) => z.value === data.timezone)) zones.unshift({ value: data.timezone, label: data.timezone });
  const language = ui.segmented({ options: (data.languages || []).map((l) => ({ value: l.value, label: l.label })), value: data.language, label: T('language'),
    onChange: (v) => save({ language: v }, languageField, () => language.set(current.language)) });
  const zone = ui.select({ options: zones, value: data.timezone, searchable: true, label: T('timezone'),
    onChange: (v) => save({ timezone: v }, zoneField, () => zone.set(current.timezone)) });
  const languageField = ui.field({ label: T('language'), help: T('language_help'), control: language });
  const zoneField = ui.field({ label: T('timezone'), help: T('timezone_help'), control: zone });
  const now = el('p', { class: 'pv-note' });
  const drawClock = () => { now.textContent = T('now_in_zone', { time: clockIn(current.timezone, ctx.lang) }); };
  drawClock();
  zoneField.setActions([now]);
  const timer = setInterval(drawClock, 30000);
  ctx.onLeave(() => clearInterval(timer));
  // The page's own language (the globe at the top right) is not this one:
  // it follows this only while it is set to follow Telegram.
  const pageLanguage = chosenPageLanguage();
  const pageLabel = pageLanguage && ((data.languages || []).find((l) => l.value === pageLanguage) || {}).label;
  ctx.mount.append(
    ui.callout({ tone: 'info', icon: 'globe', title: T('prefs_web_title'), text: T('prefs_web') + (pageLabel ? ' ' + T('prefs_web_now', { lang: pageLabel }) : '') }),
    ui.card({ body: [languageField.el, zoneField.el] }));
  async function save(body, field, revert) {
    const out = await saving(field, () => ctx.api.post(BASE + '/prefs', body, { quiet: true }), revert);
    if (!out) return;
    const languageChanged = out.language !== current.language;
    current = { language: out.language, timezone: out.timezone };
    drawClock();
    if (!languageChanged) return;
    if (chosenPageLanguage()) { ui.toast(T('language_saved'), { tone: 'ok' }); return; }
    ui.toast(T('language_reload'), { tone: 'ok' });
    setTimeout(() => location.reload(), 700);
  }
}

// --------------------------------------------------- 我的標籤 (my-tags) ----
async function tagsPage(ctx) {
  const { ui, el } = ctx;
  begin(ctx);
  ctx.setDescription(T('tags_desc'));
  const data = await fetchPage(ctx, BASE + '/tags');
  if (!data) return;
  let tags = data.tags || [];
  ctx.header.actions.append(ui.button({ label: T('tag_new'), icon: 'plus', kind: 'primary', onClick: () => create() }));
  const box = el('div', { class: 'stack' });
  ctx.mount.append(box);
  draw();
  function draw() {
    box.textContent = '';
    if (!tags.length) {
      box.append(el('div', { class: 'card' }, ui.empty({ icon: 'tag', title: T('tags_empty_title'), text: T('tags_empty_text'), action: { label: T('tag_new'), icon: 'plus', onClick: () => create() } })));
      return;
    }
    const list = el('ul', { class: 'pv-list' });
    for (const tag of tags) {
      const groups = tag.groups || [];
      const hidden = Math.max(0, (tag.count || 0) - groups.length);
      list.append(el('li', { class: 'pv-row' },
        el('div', { class: 'pv-row-main' },
          el('div', { class: 'pv-row-title' }, ctx.icon('tag'), el('strong', { text: tag.name }), ui.pill(T('tag_count', { n: ui.fmt.number(tag.count || 0) }), { tone: 'outline' })),
          groups.length ? el('div', { class: 'pv-chips' }, groups.map((g) => groupLink(ctx, g))) : el('p', { class: 'pv-note', text: T('tag_no_groups') }),
          hidden ? el('p', { class: 'pv-note', text: T('tag_hidden', { n: hidden }) }) : null),
        ui.iconButton({ icon: 'trash', label: T('tag_delete'), onClick: () => remove(tag) })));
    }
    box.append(ui.card({ title: T('tags_title_n', { n: tags.length, max: data.max }), body: list }), ui.callout({ tone: 'info', text: T('tags_where') }));
  }
  async function create() {
    const name = await ui.prompt({ title: T('tag_new'), label: T('tag_name'), placeholder: T('tag_name_ph'), confirm: T('create'),
      validate: (v) => (!v ? T('tag_name_empty') : Array.from(v).length > data.name_max ? T('tag_name_long', { n: data.name_max }) : null) });
    if (name === null) return;
    try {
      const out = await ctx.api.post(BASE + '/tags', { name });
      tags = out.tags || [];
      draw();
      ui.toast(T('tag_created'), { tone: 'ok', duration: 1800 });
    } catch (_) { /* the toast said why */ }
  }
  async function remove(tag) {
    if (!(await ui.confirm({ title: T('tag_delete_title', { name: tag.name }), text: T('tag_delete_text'), confirm: ctx.t('delete'), tone: 'danger' }))) return;
    try {
      const out = await ctx.api.post(BASE + '/tags/delete', { id: tag.id });
      tags = out.tags || [];
      draw();
      ui.toast(T('tag_deleted'), { tone: 'ok', duration: 1800 });
    } catch (_) { /* the toast said why */ }
  }
}

// ------------------------------------------------ 授權名單 (operators) ----
async function operatorsPage(ctx) {
  const { ui, el } = ctx;
  begin(ctx);
  ctx.setDescription(T('ops_desc'));
  const back = Number(ctx.query.get('back') || 0) || 0;
  const data = await fetchPage(ctx, BASE + '/operators' + (back ? '?back=' + encodeURIComponent(back) : ''));
  if (!data) return;
  let view = data;
  const owner = !!view.owner;
  if (owner) ctx.header.actions.append(ui.button({ label: T('ops_edit'), icon: 'user-plus', kind: 'primary', onClick: () => editDrawer() }));
  const search = ui.text({ placeholder: T('ops_search'), icon: 'search', type: 'search', onInput: () => table.setRows(rows()) });
  const count = el('span', { class: 'pv-count num' });
  const exportButton = ui.button({ label: T('export'), icon: 'download', kind: 'ghost', size: 'sm', onClick: () => {
    download('authorized-list.csv', ['id,name,username'].concat(view.list.map((p) => [p.id, p.name || '', p.username || ''].map(csvCell).join(','))).join('\n'));
  } });
  const columns = [
    { key: 'name', label: T('col_member'), sortable: true, sort: (p) => nameOf(p), render: (p) => personCell(ctx, p) },
    { key: 'id', label: T('col_id'), sortable: true, sort: (p) => p.id, render: (p) => el('code', { class: 'pv-mono', text: String(p.id) }) },
  ];
  if (owner) {
    columns.push({ key: 'actions', label: '', align: 'num', render: (p) => el('div', { class: 'pv-actions' },
      ui.button({ label: T('ops_seats'), icon: 'grid', kind: 'ghost', size: 'sm', onClick: () => seatsDrawer(p) }),
      ui.iconButton({ icon: 'user-minus', label: T('ops_remove'), size: 'sm', onClick: () => removeOne(p) })) });
  }
  const table = ui.table({
    columns, rows: rows(), rowKey: 'id', pageSize: 20, selectable: owner,
    batch: owner ? [{ label: T('ops_remove_selected'), icon: 'user-minus', tone: 'danger', onClick: (keys) => removeMany(keys) }] : null,
    empty: { icon: 'users', title: T('ops_empty_title'), text: owner ? T('ops_empty_text') : T('ops_empty_text_ro'),
      action: owner ? { label: T('ops_edit'), icon: 'user-plus', onClick: () => editDrawer() } : null },
    toolbar: el('div', { class: 'toolbar' }, search.el, el('span', { class: 'spacer' }), count, exportButton),
  });
  const notice = el('div', { class: 'pv-notice' });
  ctx.mount.append(notice, table.el, owner ? ui.callout({ tone: 'warn', title: T('ops_how_title'), text: T('ops_how') }) : ui.callout({ tone: 'info', text: T('ops_owner_only') }));
  syncCount();
  function rows() {
    const q = search ? search.get().trim().toLowerCase() : '';
    return (view.list || []).filter((p) => !q || nameOf(p).toLowerCase().includes(q) || String(p.username || '').toLowerCase().includes(q.replace(/^@/, '')) || String(p.id).includes(q));
  }
  function syncCount() { count.textContent = T('ops_count', { n: (view.list || []).length, max: view.max }); }
  function update(out) {
    view = out;
    table.clearSelection();
    table.setRows(rows());
    syncCount();
  }
  function showDone(done) {
    notice.textContent = '';
    if (!done || done.added === undefined) return;
    const lines = [T('ops_done', { added: done.added.length, removed: done.removed.length })];
    if (done.added.length) lines.push(T('ops_done_hint'));
    notice.append(ui.callout({ tone: 'ok', text: lines.join(' ') }));
    if (done.unknown && done.unknown.length) notice.append(ui.callout({ tone: 'warn', text: T('ops_unknown', { list: done.unknown.join('、') }) }));
    if (done.full && done.full.length) notice.append(ui.callout({ tone: 'warn', text: T('ops_full', { list: done.full.join('、') }) }));
  }
  async function apply(body) {
    const out = await ctx.api.post(BASE + '/operators', Object.assign({ request: ctx.api.requestId() }, body));
    update(out);
    showDone(out.done);
    return out;
  }
  function editDrawer() {
    const area = ui.textarea({ rows: 8, placeholder: T('ops_edit_ph'), mono: true });
    const help = el('p', { class: 'field-help', text: T('ops_edit_help', { max: view.max, lines: view.lines_max }) });
    const submit = ui.button({ label: T('ops_apply'), icon: 'check', kind: 'primary' });
    const cancel = ui.button({ label: ctx.t('cancel'), kind: 'secondary' });
    const d = ui.drawer({ title: T('ops_edit_title'), description: T('ops_edit_desc'), body: el('div', { class: 'stack' }, help, area.el), footer: [cancel, submit] });
    cancel.addEventListener('click', () => d.close());
    submit.addEventListener('click', async () => {
      const text = area.get().trim();
      if (!text) { ui.toast(T('ops_nothing'), { tone: 'warn' }); area.focus(); return; }
      try { await ui.busy(submit, apply({ text })); d.close(); } catch (_) { /* the toast said why */ }
    });
    setTimeout(() => area.focus(), 60);
  }
  async function removeOne(p) {
    if (!(await ui.confirm({ title: T('ops_remove_title', { name: nameOf(p) }), text: T('ops_remove_text'), confirm: T('ops_remove'), tone: 'danger' }))) return;
    try {
      const out = await ctx.api.post(BASE + '/operators/remove', { user: p.id });
      update(out);
      notice.textContent = '';
      ui.toast(out.done && out.done.removed_one ? T('ops_removed') : T('ops_not_listed'), { tone: out.done && out.done.removed_one ? 'ok' : 'warn' });
    } catch (_) { /* the toast said why */ }
  }
  async function removeMany(keys) {
    if (!keys.length) return;
    if (!(await ui.confirm({ title: T('ops_remove_many_title', { n: keys.length }), text: T('ops_remove_text'), confirm: T('ops_remove'), tone: 'danger' }))) return;
    try { await apply({ entries: keys.map((id) => '-' + id) }); } catch (_) { /* the toast said why */ }
  }
  function seatsDrawer(p) {
    const body = el('div', { class: 'stack' });
    const refresh = ui.button({ label: T('refresh_now'), icon: 'refresh', kind: 'secondary', size: 'sm' });
    const d = ui.drawer({ title: T('seats_title', { name: nameOf(p) }), description: T('seats_desc'), body, footer: [refresh], wide: true });
    const load = async (fresh) => {
      body.textContent = '';
      body.append(ui.skeleton({ kind: 'text', count: 4 }));
      try {
        const seats = await ctx.api.get(BASE + '/operators/' + encodeURIComponent(p.id) + '/seats' + (fresh ? '?fresh=1' : ''), { quiet: true });
        body.textContent = '';
        const part = (list, glyph, tone, title, note) => {
          if (!list || !list.length) return;
          body.append(el('section', { class: 'pv-seat pv-tone-' + tone },
            el('h3', { class: 'pv-seat-title' }, ctx.icon(glyph), el('span', { text: title }), ui.pill(String(list.length), { tone })),
            note ? el('p', { class: 'pv-note', text: note }) : null,
            el('div', { class: 'pv-chips' }, list.map((g) => groupLink(ctx, g)))));
        };
        part(seats.administers, 'shield-check', 'ok', T('seat_admin'), '');
        part(seats.owners_only, 'warning', 'warn', T('seat_owners'), T('seat_owners_note'));
        part(seats.outside, 'ban', 'danger', T('seat_outside'), T('seat_outside_note'));
        part(seats.unknown, 'help', 'neutral', T('seat_unknown'), T('seat_unknown_note'));
        if (seats.none) body.append(ui.empty({ icon: 'users', text: T('seats_none'), compact: true }));
        if (seats.more) body.append(ui.callout({ tone: 'info', text: T('seats_more') }));
        body.append(el('p', { class: 'pv-note', text: T('seats_asked', { time: ui.fmt.date(seats.asked_at) }) }));
      } catch (error) {
        body.textContent = '';
        if (error.status !== 401) body.append(ui.callout({ tone: 'danger', text: error.message }));
      }
    };
    refresh.addEventListener('click', () => ui.busy(refresh, load(true)));
    void d;
    load(false);
  }
}

// ------------------------------------------------- 業主與權限 (standing) ----
async function standingPage(ctx) {
  const { ui, el } = ctx;
  begin(ctx);
  ctx.setDescription(T('standing_desc'));
  const data = await fetchPage(ctx, BASE + '/standing');
  if (!data) return;
  const me = data.me || {};
  const roles = [];
  if (me.owner) roles.push(ui.pill(T('st_owner'), { tone: 'accent', icon: 'crown' }));
  if (me.principal && !data.clone) roles.push(ui.pill(T('st_principal'), { tone: 'outline', icon: 'megaphone' }));
  if (me.listed) roles.push(ui.pill(T('st_listed'), { tone: 'outline', icon: 'user-plus' }));
  if (!roles.length) roles.push(ui.pill(T('st_none'), { tone: 'outline' }));
  const commands = (me.commands || []).map((c) => el('code', { class: 'pv-command', text: '/' + c }));
  ctx.mount.append(ui.card({ title: T('st_me'), pad: true, body: [
    el('div', { class: 'pv-chips' }, roles),
    el('p', { class: 'pv-label', text: T('st_commands') }),
    commands.length ? el('div', { class: 'pv-chips' }, commands) : el('p', { class: 'pv-note', text: T('st_no_commands') }),
  ] }));
  const people = (list) => (list && list.length ? el('div', { class: 'pv-chips' }, list.map((p) => personChip(ctx, p))) : null);
  const node = (glyph, title, text, extra) => el('li', { class: 'pv-node' },
    el('span', { class: 'pv-node-icon' }, ctx.icon(glyph)),
    el('div', { class: 'pv-node-body' }, el('strong', { class: 'pv-node-title', text: title }), el('p', { class: 'pv-note', text }), extra || null));
  const tree = el('ol', { class: 'pv-tree' });
  tree.append(node('crown', T('st_owners'),
    data.nobody_owns ? T('st_nobody') : (data.clone ? T('st_owners_clone') + ' ' : '') + T('st_owners_desc'),
    people(data.owners)));
  if (data.principals) {
    tree.append(node('megaphone', T('st_principals'), T('st_principals_desc'),
      data.principals.same_as_owners ? el('p', { class: 'pv-note', text: T('st_same_as_owners') }) : people(data.principals.people)));
  }
  tree.append(node('user-plus', T('st_operators') + ' · ' + T('ops_count', { n: (data.operators || []).length, max: data.operators_max }), T('st_operators_desc'),
    el('div', {}, people(data.operators), ui.button({ label: T('st_open_ops'), icon: 'arrow-right', kind: 'link', href: '/p/operators' }))));
  tree.append(node('shield', T('st_whitelist'), T('st_whitelist_desc')));
  tree.append(node('users', T('st_fourth'), T('st_fourth_desc')));
  ctx.mount.append(ui.card({ title: T('st_tree'), description: T('st_groups', { n: data.groups }), pad: true, body: tree }), ui.callout({ tone: 'info', icon: 'lock', text: T('st_readonly') }));
}

// ------------------------------------------------- AI 服務 (ai-service) ----
// 1.1 補五十六: several connections, each with its own format (OpenAI-
// compatible, Claude, Gemini or the owners' template), address and key; each
// part (screening, review, chat, vision) asks the one chosen for it.
const FORMATS = ['openai', 'anthropic', 'gemini', 'custom'];
const FORMAT_BASE = { openai: 'https://opencode.ai/zen', anthropic: 'https://api.anthropic.com', gemini: 'https://generativelanguage.googleapis.com', custom: '' };
/** Templates to start a custom connection from. */
const PRESETS = {
  openai: {
    base: 'https://api.example.com/v1/chat/completions',
    headers: 'Authorization: Bearer {{key}}',
    body: '{\n  "model": "{{model}}",\n  "messages": "{{messages}}",\n  "max_tokens": "{{max_tokens}}",\n  "temperature": "{{temperature}}"\n}',
    answer: 'choices.0.message.content',
  },
  ollama: {
    base: 'http://127.0.0.1:11434/api/chat',
    headers: '',
    body: '{\n  "model": "{{model}}",\n  "messages": "{{messages}}",\n  "stream": false,\n  "options": { "num_predict": "{{max_tokens}}", "temperature": "{{temperature}}" }\n}',
    answer: 'message.content',
  },
  azure: {
    base: 'https://YOUR-RESOURCE.openai.azure.com/openai/deployments/{{model}}/chat/completions?api-version=2024-10-21',
    headers: 'api-key: {{key}}',
    body: '{\n  "messages": "{{messages}}",\n  "max_tokens": "{{max_tokens}}",\n  "temperature": "{{temperature}}"\n}',
    answer: 'choices.0.message.content',
  },
  workers: {
    base: 'https://api.cloudflare.com/client/v4/accounts/YOUR-ACCOUNT-ID/ai/run/{{model}}',
    headers: 'Authorization: Bearer {{key}}',
    body: '{\n  "messages": "{{messages}}",\n  "max_tokens": "{{max_tokens}}"\n}',
    answer: 'result.response',
  },
};
/** A connection's number as the pages show it (①…⑨). */
const badge = (id) => (/^[1-9]$/.test(String(id)) ? String.fromCharCode(0x2460 + Number(id) - 1) : '#' + id);

async function aiPage(ctx) {
  const { ui, el } = ctx;
  begin(ctx);
  ctx.setDescription(T('ai_desc'));
  const data = await fetchPage(ctx, BASE + '/ai');
  if (!data) return;
  let view = data;
  const full = view.access === 'full';
  // The page head: the switch and what state it is in.
  const status = el('span', { class: 'pv-status' });
  const master = ui.switch({ checked: view.enabled, label: T('ai_switch'), onChange: (on) => change({ action: on ? 'on' : 'off' }, null, () => master.set(view.enabled)) });
  ctx.header.actions.append(el('div', { class: 'pv-master' }, status, master.el));

  /** One change; the page as it stands after it. */
  async function change(body, field, revert) {
    const run = () => ctx.api.post(BASE + '/ai', Object.assign({ revision: view.revision, request: ctx.api.requestId() }, body), { quiet: true });
    let out = null;
    if (field) out = await saving(field, run, revert);
    else {
      try { out = await run(); } catch (error) {
        if (error.status !== 401 && error.status !== 409) ui.toast(error.message, { tone: 'error' });
        if (revert) revert();
      }
    }
    if (out) { view = out; sync(); }
    return out;
  }
  if (!full) ctx.mount.append(ui.callout({ tone: 'info', icon: 'users', text: T('ai_listed_note') }));
  const sealWarn = ui.callout({ tone: 'warn', text: T('ai_no_seal') });
  const formatName = (f) => T('fmt_' + (FORMATS.includes(f) ? f : 'openai'));
  const conns = () => view.connections || [];
  const connOf = (role) => conns().find((c) => c.id === (view.routes || {})[role]) || conns()[0] || null;

  // 連線與格式.
  const connList = el('div', { class: 'pv-conns' });
  const addButton = full ? ui.button({ label: T('ai_conn_add'), icon: 'plus', kind: 'secondary', size: 'sm', onClick: () => addConnection() }) : null;
  ctx.mount.append(ui.card({ title: T('ai_conns'), description: T(full ? 'ai_conns_desc' : 'ai_conns_desc_listed'), actions: addButton ? [addButton] : null, pad: true, body: connList }));
  if (full && !view.can_seal) ctx.mount.append(sealWarn);

  /** A part's connection (shown with more than one). */
  function connPick(role) {
    let field = null;
    const pick = ui.select({ options: [], value: null, label: T('ai_conn_of'), onChange: (v) => changeField(field, 'use-' + role, v, () => pick.set((view.routes || {})[role])) });
    field = ui.field({ label: T('ai_conn_of'), control: pick });
    return { pick, field };
  }
  const picks = { screen: connPick('screen'), review: connPick('review'), chat: connPick('chat'), vision: connPick('vision') };

  // Models.
  const screen = ui.text({ value: view.screen_model, clearable: true, placeholder: 'jev-1.13', onChange: (v) => changeField(screenField, 'screen', v || '', () => screen.set(view.screen_model)) });
  const screenField = ui.field({ label: T('ai_screen'), help: T('ai_screen_help'), control: screen });
  const sby = ui.segmented({ options: [{ value: 'one', label: T('ai_sby_one') }, { value: 'chat', label: T('ai_sby_chat') }], value: view.screens_by_chat ? 'chat' : 'one', label: T('ai_sby'),
    onChange: (v) => changeField(sbyField, 'sby', v, () => sby.set(view.screens_by_chat ? 'chat' : 'one')) });
  const sbyField = ui.field({ label: T('ai_sby'), help: T('ai_sby_help'), control: sby, wide: true });
  const review = ui.text({ value: (view.review_models || []).join(', '), placeholder: 'big-pickle, mimo-v2.6-flash-free', onChange: (v) => changeField(reviewField, 'review', v, () => review.set((view.review_models || []).join(', ')), true) });
  const reviewField = ui.field({ label: T('ai_review'), help: T('ai_review_help'), control: review, wide: true });
  const criteria = ui.textarea({ value: view.criteria, rows: 3, maxlength: 300, placeholder: T('ai_criteria_ph') });
  const criteriaField = ui.field({ label: T('ai_criteria'), help: T('ai_criteria_help'), control: criteria, wide: true });
  const criteriaSave = ui.button({ label: T('save'), kind: 'primary', size: 'sm', onClick: () => ui.busy(criteriaSave, changeField(criteriaField, 'criteria', criteria.get().trim(), null)) });
  const criteriaClear = ui.button({ label: T('ai_clear'), kind: 'ghost', size: 'sm', onClick: () => ui.busy(criteriaClear, changeField(criteriaField, 'criteria', '', null)) });
  criteriaField.setActions([criteriaClear, criteriaSave]);
  ctx.mount.append(ui.card({ title: T('ai_models'), description: T('ai_models_desc'), body: [picks.screen.field.el, screenField.el, sbyField.el, picks.review.field.el, reviewField.el, criteriaField.el] }));

  // AI 助手.
  const chatModel = ui.text({ value: view.chat_model, clearable: true, placeholder: 'big-pickle', onChange: (v) => changeField(chatModelField, 'chat', v || '', () => chatModel.set(view.chat_model)) });
  const chatModelField = ui.field({ label: T('ai_chat_model'), help: T('ai_chat_model_help'), control: chatModel });
  const chatLimit = ui.number({ value: view.chat_daily_limit, min: 0, max: view.max_daily_limit, unit: T('ai_times'), presets: [0, 100, 500, 1000],
    onChange: (n) => changeField(chatLimitField, 'climit', n, () => chatLimit.set(view.chat_daily_limit)), onInvalid: (m) => chatLimitField.setError(m) });
  const chatLimitField = ui.field({ label: T('ai_chat_limit'), control: chatLimit });
  ctx.mount.append(ui.card({ title: T('ai_chat'), body: [picks.chat.field.el, chatModelField.el, chatLimitField.el] }));

  // 色情檢測.
  const visionModel = ui.text({ value: view.vision_model, clearable: true, placeholder: 'ling-3.0-flash-fin', onChange: (v) => changeField(visionModelField, 'vision', v || '', () => visionModel.set(view.vision_model)) });
  const visionModelField = ui.field({ label: T('ai_vision_model'), help: T('ai_vision_model_help'), control: visionModel });
  const vision = ui.switch({ checked: view.vision_daily_limit > 0, label: T('ai_vision_on'), onChange: (on) => changeField(visionField, 'vlimit', on ? 1 : 0, () => vision.set(view.vision_daily_limit > 0)) });
  const visionField = ui.field({ label: T('ai_vision_on'), control: vision, inline: true });
  ctx.mount.append(ui.card({ title: T('ai_vision'), body: [picks.vision.field.el, visionModelField.el, visionField.el] }));

  // Today's use.
  const usage = el('div', { class: 'kpis pv-kpis-2' });
  ctx.mount.append(ui.card({ title: T('ai_usage'), description: T('ai_usage_note'), pad: true, body: usage }));

  // 授權名單可操作 (the owners').
  let listed = null;
  let listedField = null;
  if (full) {
    listed = ui.switch({ checked: !!view.listed_access, label: T('ai_listed'), onChange: async (on) => {
      if (on && !(await ui.confirm({ title: T('ai_listed_title'), text: T('ai_listed_text'), confirm: T('ai_listed_confirm') }))) { listed.set(false); return; }
      const out = await saving(listedField, () => ctx.api.post(BASE + '/ai', { revision: view.revision, action: on ? 'listed_on' : 'listed_off', request: ctx.api.requestId() }, { quiet: true }), () => listed.set(!!view.listed_access));
      if (out) { view = out; sync(); }
    } });
    listedField = ui.field({ label: T('ai_listed'), help: T('ai_listed_help'), control: listed, inline: true });
    ctx.mount.append(ui.card({ body: listedField.el }));
  }

  // 測試連線.
  const results = el('div', { class: 'pv-results' }, el('p', { class: 'pv-note', text: T('ai_test_none') }));
  const testButton = ui.button({ label: T('ai_test'), icon: 'flask', kind: 'secondary', onClick: () => test() });
  ctx.mount.append(ui.card({ title: T('ai_test'), description: T('ai_test_desc'), actions: [testButton], pad: true, body: results }));

  sync();

  /** One field, through the bot's own check; `required` keeps an emptied field as it was. */
  async function changeField(field, name, value, revert, required) {
    if (required && !String(value ?? '').trim()) { if (revert) revert(); field.setError(T('ai_required')); return null; }
    const out = await saving(field, async () => {
      const answer = await ctx.api.post(BASE + '/ai', { revision: view.revision, action: 'field', field: name, value, request: ctx.api.requestId() }, { quiet: true });
      return answer;
    }, revert);
    if (out) { view = out; sync(); }
    return out;
  }
  function keyText(c) {
    if (!c.key_set) return c.key_needed ? T('ai_conn_key_none') : T('ai_conn_key_free');
    return full && c.key_hint ? T('ai_conn_key_set', { hint: c.key_hint }) : T('ai_conn_key_filled');
  }
  function drawConnections() {
    connList.textContent = '';
    const list = conns();
    if (!list.length) connList.append(el('p', { class: 'pv-note', text: T('ai_conn_none') }));
    for (const c of list) {
      const used = (c.used_by || []).map((r) => ui.pill(T('ai_kind_' + r), { tone: 'outline' }));
      const actions = el('div', { class: 'pv-actions' });
      if (full) {
        actions.append(ui.button({ label: T('ai_conn_edit'), icon: 'edit', kind: 'secondary', size: 'sm', onClick: () => editConnection(c.id) }));
        if (c.key_needed || c.key_set) actions.append(ui.button({ label: c.key_set ? T('ai_key_replace') : T('ai_key_new'), icon: 'key', kind: 'ghost', size: 'sm', disabled: !view.can_seal, onClick: () => setKey(c) }));
        if (c.key_set) actions.append(ui.button({ label: T('ai_key_clear'), icon: 'eraser', kind: 'ghost', size: 'sm', onClick: () => clearKey(c) }));
        if (list.length > 1) actions.append(ui.iconButton({ icon: 'trash', label: T('ai_conn_remove'), size: 'sm', onClick: () => removeConnection(c) }));
      }
      connList.append(el('div', { class: 'pv-conn' + (c.usable ? '' : ' is-unfilled') },
        el('div', { class: 'pv-conn-head' },
          el('span', { class: 'pv-conn-badge', text: badge(c.id) }),
          el('strong', { class: 'pv-conn-name', text: c.label }),
          ui.pill(formatName(c.format), { tone: 'outline' }),
          c.usable ? ui.pill(T('ai_conn_ready'), { tone: 'ok', dot: true }) : ui.pill(T('ai_conn_unfilled'), { tone: 'warn', dot: true })),
        el('p', { class: 'pv-conn-meta' }, full && c.base ? el('code', { class: 'pv-mono', text: c.base }) : null, full && c.base ? ' · ' : '', keyText(c)),
        el('div', { class: 'pv-conn-foot' },
          el('div', { class: 'pv-conn-used' }, el('span', { class: 'pv-label', text: T('ai_conn_used') }), used.length ? used : el('span', { class: 'pv-note', text: T('ai_conn_unused') })),
          actions)));
    }
    if (addButton) addButton.disabled = list.length >= (view.max_connections || 9);
  }
  function sync() {
    master.set(view.enabled);
    master.setDisabled(!view.filled && !view.enabled);
    status.textContent = '';
    status.append(view.ready ? ui.pill(T('ai_on'), { tone: 'ok', dot: true }) : view.filled ? ui.pill(T('ai_off'), { tone: 'outline', dot: true }) : ui.pill(T('ai_unfilled'), { tone: 'warn', dot: true }));
    drawConnections();
    const several = conns().length > 1;
    const options = conns().map((c) => ({ value: c.id, label: badge(c.id) + ' ' + c.label, hint: formatName(c.format) }));
    for (const [role, p] of Object.entries(picks)) {
      p.pick.setOptions(options);
      p.pick.set((view.routes || {})[role]);
      p.field.el.hidden = !several;
    }
    // Only an OpenAI-compatible connection may screen through systemone.
    const screenConn = connOf('screen');
    const openai = !screenConn || screenConn.format === 'openai';
    sby.set(view.screens_by_chat ? 'chat' : 'one');
    sby.setDisabled(!openai);
    sbyField.setHelp(openai ? T('ai_sby_help') : T('ai_sby_forced'));
    if (document.activeElement !== screen.input) screen.set(view.screen_model);
    if (document.activeElement !== review.input) review.set((view.review_models || []).join(', '));
    if (document.activeElement !== criteria.input) criteria.set(view.criteria);
    if (document.activeElement !== chatModel.input) chatModel.set(view.chat_model);
    chatLimit.set(view.chat_daily_limit);
    chatLimitField.setHelp(T('ai_chat_limit_help', { n: ui.fmt.number(view.usage.chat_used) }));
    if (document.activeElement !== visionModel.input) visionModel.set(view.vision_model);
    vision.set(view.vision_daily_limit > 0);
    visionField.setHelp(T('ai_vision_on_help', { n: ui.fmt.number(view.usage.vision_today) }));
    if (listed) listed.set(!!view.listed_access);
    usage.textContent = '';
    for (const [glyph, label, n] of [['shield', T('ai_reviewed'), view.usage.reviewed], ['ban', T('ai_removed'), view.usage.removed]]) {
      usage.append(el('div', { class: 'card kpi' }, el('p', { class: 'kpi-label' }, ctx.icon(glyph), label), el('p', { class: 'kpi-value', text: ui.fmt.number(n) })));
    }
    testButton.disabled = !view.filled;
  }
  async function setKey(c) {
    const key = await ui.prompt({ title: T('ai_key_title') + ' · ' + badge(c.id) + ' ' + c.label, text: T('ai_key_text'), label: T('ai_key'), type: 'password', confirm: T('save'),
      validate: (v) => (v.length < 8 || v.length > 512 || /\s/.test(v) ? T('ai_key_bad') : null) });
    if (key === null) return;
    const out = await change({ action: 'key', conn: c.id, value: key });
    if (out) ui.toast(T('ai_key_saved'), { tone: 'ok' });
  }
  async function clearKey(c) {
    if (!(await ui.confirm({ title: T('ai_key_clear_title'), text: T('ai_conn_clear_text'), confirm: T('ai_key_clear'), tone: 'danger' }))) return;
    await change({ action: 'clear_key', conn: c.id });
  }
  async function removeConnection(c) {
    if (!(await ui.confirm({ title: T('ai_conn_remove_title'), text: T('ai_conn_remove_text'), confirm: T('ai_conn_remove'), tone: 'danger' }))) return;
    await change({ action: 'conn_remove', conn: c.id });
  }
  function addConnection() {
    ui.menu(addButton, FORMATS.map((f) => ({ label: formatName(f), onClick: async () => {
      const out = await change({ action: 'conn_add', value: f });
      if (out && out.added) editConnection(out.added);
    } })), { placement: 'bottom-end', head: el('div', { class: 'menu-head' }, el('strong', { text: T('ai_conn_add_title') })) });
  }
  /** One connection's fields, saved one by one through the bot's own checks. */
  function editConnection(id) {
    const c = conns().find((x) => x.id === id);
    if (!c) return;
    let format = c.format;
    const name = ui.text({ value: c.name || '', maxlength: 24, placeholder: c.label });
    const formatPick = ui.segmented({ options: FORMATS.map((f) => ({ value: f, label: formatName(f) })), value: format, label: T('ai_conn_format'), onChange: (v) => {
      // An address still the old format's own becomes the new one's.
      if (!base.get().trim() || base.get().trim() === FORMAT_BASE[format]) base.set(FORMAT_BASE[v]);
      format = v; shape();
    } });
    const base = ui.text({ value: c.base || '', placeholder: 'https://…' });
    const extra = ui.textarea({ value: c.extra || '', rows: 3, mono: true, placeholder: '{"reasoning_effort":"low"}' });
    const headers = ui.textarea({ value: c.headers || '', rows: 3, mono: true, placeholder: 'Authorization: Bearer {{key}}' });
    const body = ui.textarea({ value: c.body || '', rows: 10, mono: true, placeholder: '{"model":"{{model}}","messages":"{{messages}}"}' });
    const answer = ui.text({ value: c.answer || '', placeholder: 'choices.0.message.content' });
    const preset = ui.select({ options: Object.keys(PRESETS).map((k) => ({ value: k, label: T('preset_' + k) })), value: null, placeholder: T('ai_conn_preset'), label: T('ai_conn_preset'), onChange: (k) => {
      const p = PRESETS[k];
      if (!p) return;
      base.set(p.base); headers.set(p.headers); body.set(p.body); answer.set(p.answer);
    } });
    const fields = {
      name: ui.field({ label: T('ai_conn_name'), help: T('ai_conn_name_help'), control: name, wide: true }),
      format: ui.field({ label: T('ai_conn_format'), control: formatPick, wide: true }),
      base: ui.field({ label: T('ai_base'), control: base, wide: true }),
      extra: ui.field({ label: T('ai_conn_extra'), help: T('ai_conn_extra_help'), control: extra, wide: true }),
      preset: ui.field({ label: T('ai_conn_preset'), help: T('ai_conn_preset_help'), control: preset, wide: true }),
      headers: ui.field({ label: T('ai_conn_headers'), help: T('ai_conn_headers_help'), control: headers, wide: true }),
      body: ui.field({ label: T('ai_conn_body'), help: T('ai_conn_body_help'), control: body, wide: true }),
      answer: ui.field({ label: T('ai_conn_answer'), help: T('ai_conn_answer_help'), control: answer, wide: true }),
    };
    const vars = ui.callout({ tone: 'info', title: T('ai_conn_vars'), text: T('ai_conn_vars_text') });
    const problem = el('div', { 'aria-live': 'polite' });
    function shape() {
      const custom = format === 'custom';
      for (const k of ['preset', 'headers', 'body', 'answer']) fields[k].el.hidden = !custom;
      vars.hidden = !custom;
      fields.extra.el.hidden = custom;
      fields.base.setHelp(T('ai_fmt_' + format + '_help'));
    }
    shape();
    const submit = ui.button({ label: T('save'), kind: 'primary' });
    const cancel = ui.button({ label: ctx.t('cancel'), kind: 'secondary' });
    const d = ui.drawer({ title: T('ai_conn_title', { n: badge(id) }), body: el('div', { class: 'stack pv-form' }, problem, fields.name.el, fields.format.el, fields.base.el, fields.extra.el, fields.preset.el, fields.headers.el, fields.body.el, fields.answer.el, vars), footer: [cancel, submit], wide: true });
    cancel.addEventListener('click', () => d.close());
    submit.addEventListener('click', () => ui.busy(submit, (async () => {
      problem.textContent = '';
      const custom = format === 'custom';
      // The format first: it may set the address the others are checked by.
      const steps = [['cfmt', format, c.format, fields.format], ['cname', name.get().trim(), c.name || '', fields.name], ['cbase', base.get().trim(), c.base || '', fields.base]];
      if (custom) steps.push(['cheaders', headers.get().trim(), c.headers || '', fields.headers], ['cbody', body.get().trim(), c.body || '', fields.body], ['canswer', answer.get().trim(), c.answer || '', fields.answer]);
      else steps.push(['cextra', extra.get().trim(), c.extra || '', fields.extra]);
      for (const [what, value, before, field] of steps) {
        if (value === before.trim()) continue;
        field.setError(null);
        try {
          const out = await ctx.api.post(BASE + '/ai', { revision: view.revision, action: 'field', field: what + '-' + id, value, request: ctx.api.requestId() }, { quiet: true });
          view = out; sync();
        } catch (error) {
          if (error.status === 401) return;
          field.setError(error.message);
          problem.append(ui.callout({ tone: 'danger', text: error.message }));
          return;
        }
      }
      ui.toast(T('ai_conn_saved'), { tone: 'ok' });
      d.close();
    })()));
  }
  async function test() {
    if (!(await ui.confirm({ title: T('ai_test_title'), text: T('ai_test_text'), confirm: T('ai_test_run') }))) return;
    results.textContent = '';
    results.append(el('p', { class: 'pv-note', text: T('ai_testing') }), ui.skeleton({ kind: 'text', count: 3 }));
    try {
      const out = await ui.busy(testButton, ctx.api.post(BASE + '/ai/test', { request: ctx.api.requestId() }, { quiet: true }));
      if (!ctx.alive()) return;
      results.textContent = '';
      const list = el('ul', { class: 'pv-probe' });
      for (const r of out.results || []) {
        list.append(el('li', { class: r.ok ? 'is-ok' : 'is-bad' },
          el('span', { class: 'pv-probe-icon' }, ctx.icon(r.ok ? 'check' : 'x')),
          el('div', { class: 'pv-probe-text' },
            el('strong', {}, el('code', { class: 'pv-mono', text: r.model }), ' ', ui.pill(T('ai_kind_' + r.kind), { tone: 'outline' }), r.connection ? ' ' : null, r.connection ? ui.pill(r.connection, { tone: 'neutral' }) : null),
            el('span', { text: r.ok ? r.seconds.toFixed(1) + ' s' : r.reason || '' }))));
      }
      results.append(list, el('p', { class: 'pv-note', text: T('ai_test_at', { time: ui.fmt.date(out.at) }) }));
    } catch (error) {
      results.textContent = '';
      if (error.status !== 401) results.append(ui.callout({ tone: 'danger', text: error.message }));
    }
  }
}

// --------------------------------------------------- AI 記憶庫 (memory) ----
async function memoryPage(ctx) {
  const { ui, el } = ctx;
  begin(ctx);
  ctx.setDescription(T('mem_desc'));
  const first = await fetchPage(ctx, '/api/memory?tab=ads');
  if (!first) return;
  let tab = 'ads';
  let q = '';
  let kept = 'all';
  ctx.header.actions.append(
    ui.button({ label: T('mem_test'), icon: 'flask', kind: 'secondary', onClick: () => testDrawer() }),
    ui.button({ label: T('mem_add'), icon: 'plus', kind: 'primary', onClick: () => addDrawer() }));
  const tabs = ui.tabs({ items: [
    { value: 'ads', label: T('mem_ads'), icon: 'shield', count: first.counts.ads },
    { value: 'freed', label: T('mem_freed'), icon: 'check', count: first.counts.freed },
  ], value: tab, onChange: (v) => { tab = v; source.el.hidden = tab !== 'ads'; rebuild(); } });
  const search = ui.text({ placeholder: T('mem_search'), icon: 'search', type: 'search', maxlength: 100,
    onInput: ui.debounce((v) => { q = v.trim(); table.reload(); }, 300) });
  const source = ui.segmented({ options: [{ value: 'all', label: T('mem_all') }, { value: 'taught', label: T('mem_taught') }, { value: 'learned', label: T('mem_learned') }],
    value: 'all', label: T('col_source'), onChange: (v) => { kept = v; table.reload(); } });
  const holder = el('div');
  ctx.mount.append(tabs.el, holder);
  let table = null;
  rebuild();

  const sourceName = (s) => T('src_' + (['ai', 'admin', 'manual'].includes(s) ? s : 'ai'));
  function patternCell(row) {
    if (row.kind === 'words') return el('div', { class: 'pv-words' }, String(row.pattern).split('+').map((w) => el('span', { class: 'pv-word', text: w })));
    return el('span', { class: 'pv-pattern', text: row.pattern });
  }
  function rebuild() {
    const columns = tab === 'ads' ? [
      { key: 'pattern', label: T('col_pattern'), render: (r) => el('div', { class: 'pv-cell-pattern' }, patternCell(r), ui.pill(T(r.kind === 'words' ? 'kind_words' : 'kind_text'), { tone: 'outline' })) },
      { key: 'reason', label: T('col_reason'), render: (r) => el('span', { class: 'pv-reason', text: r.reason || '—' }) },
      { key: 'source', label: T('col_source'), render: (r) => ui.pill(sourceName(r.source), { tone: r.source === 'ai' ? 'neutral' : 'accent' }) },
      { key: 'hits', label: T('col_hits'), align: 'num', render: (r) => ui.fmt.number(r.hits) },
      { key: 'created_at', label: T('col_time'), render: (r) => el('time', { class: 'pv-time', text: ui.fmt.time(r.created_at), title: ui.fmt.date(r.created_at) }) },
      { key: 'x', label: '', align: 'num', render: (r) => ui.iconButton({ icon: 'trash', label: T('mem_delete'), size: 'sm', onClick: () => forget(r) }) },
    ] : [
      { key: 'pattern', label: T('col_text'), render: (r) => el('span', { class: 'pv-pattern', text: r.pattern }) },
      { key: 'created_at', label: T('col_time'), render: (r) => el('time', { class: 'pv-time', text: ui.fmt.time(r.created_at), title: ui.fmt.date(r.created_at) }) },
      { key: 'x', label: '', align: 'num', render: (r) => ui.button({ label: T('mem_unfree'), icon: 'refresh', kind: 'ghost', size: 'sm', onClick: () => unfree(r) }) },
    ];
    table = ui.table({
      columns, rowKey: 'pattern', pageSize: 30,
      load: async ({ page }) => {
        const query = new URLSearchParams({ tab, q, kept, offset: String(page * 30) });
        const out = await ctx.api.get('/api/memory?' + query, { quiet: true });
        tabs.setCount('ads', out.counts.ads);
        tabs.setCount('freed', out.counts.freed);
        return { rows: out.items || [], total: out.total || 0 };
      },
      empty: { icon: tab === 'ads' ? 'brain' : 'check', title: T(tab === 'ads' ? 'mem_empty_ads' : 'mem_empty_freed') },
      toolbar: el('div', { class: 'toolbar' }, search.el, el('span', { class: 'spacer' }), tab === 'ads' ? source.el : null),
    });
    holder.textContent = '';
    holder.append(table.el);
  }
  async function act(body, title, text, confirmLabel, done) {
    if (!(await ui.confirm({ title, text, confirm: confirmLabel, tone: 'danger' }))) return;
    try {
      const out = await ctx.api.post('/api/memory', body);
      ui.toast(out.ok ? done : T('mem_gone'), { tone: out.ok ? 'ok' : 'warn', duration: 1800 });
      table.reload();
    } catch (_) { /* the toast said why */ }
  }
  const forget = (r) => act({ action: 'delete', pattern: r.pattern }, T('mem_delete_title'), T('mem_delete_text'), T('mem_delete'), T('mem_deleted'));
  const unfree = (r) => act({ action: 'unfree', pattern: r.pattern }, T('mem_unfree_title'), T('mem_unfree_text'), T('mem_unfree'), T('mem_unfreed'));
  const why = (code) => ({ short: T('mem_short'), words: T('mem_words_bad'), long: T('mem_long'), freed: T('mem_freed_conflict') }[code] || ctx.t('err_invalid'));

  function addDrawer() {
    let hand = 'text';
    const handPick = ui.segmented({ options: [{ value: 'text', label: T('mem_hand_text') }, { value: 'words', label: T('mem_hand_words') }], value: hand, label: T('mem_hand'),
      onChange: (v) => { hand = v; area.input.placeholder = T(v === 'words' ? 'mem_words_ph' : 'mem_text_ph'); areaField.setHelp(T(v === 'words' ? 'mem_words_rule' : 'mem_text_rule')); preview(); } });
    const area = ui.textarea({ rows: 5, maxlength: 4096, placeholder: T('mem_text_ph'), onInput: () => previewSoon() });
    const shown = el('div', { class: 'pv-preview', 'aria-live': 'polite' });
    const reason = ui.text({ placeholder: T('mem_reason_ph'), maxlength: 200 });
    const submit = ui.button({ label: T('mem_save'), icon: 'plus', kind: 'primary', disabled: true });
    const cancel = ui.button({ label: ctx.t('cancel'), kind: 'secondary' });
    const areaField = ui.field({ label: T('mem_content'), help: T('mem_text_rule'), control: area, wide: true });
    const body = el('div', { class: 'stack pv-form' },
      ui.field({ label: T('mem_hand'), control: handPick, wide: true }).el,
      areaField.el, shown,
      ui.field({ label: T('mem_reason'), control: reason, wide: true }).el);
    const d = ui.drawer({ title: T('mem_add'), body, footer: [cancel, submit], wide: true });
    cancel.addEventListener('click', () => d.close());
    let seq = 0;
    const previewSoon = ui.debounce(() => preview(), 250);
    async function preview() {
      const text = area.get();
      const mine = ++seq;
      shown.textContent = '';
      submit.disabled = true;
      if (!text.trim()) return;
      try {
        const out = await ctx.api.post('/api/memory', { action: 'preview', hand, text }, { quiet: true });
        if (mine !== seq) return;
        if (!out.ok) { shown.append(ui.callout({ tone: 'warn', text: why(out.code) })); return; }
        shown.append(el('div', { class: 'pv-will' }, el('span', { class: 'pv-label', text: T('mem_will') }),
          patternCell({ pattern: out.pattern, kind: out.kind }), ui.pill(T(out.kind === 'words' ? 'kind_words' : 'kind_text'), { tone: 'outline' })));
        if (out.kept) shown.append(ui.callout({ tone: 'info', text: T('mem_already') }));
        submit.disabled = false;
      } catch (error) {
        if (mine === seq && error.status !== 401) shown.append(ui.callout({ tone: 'danger', text: error.message }));
      }
    }
    submit.addEventListener('click', async () => {
      try {
        const out = await ui.busy(submit, ctx.api.post('/api/memory', { action: 'add', hand, text: area.get(), reason: reason.get().trim() }));
        if (!out.ok) { shown.textContent = ''; shown.append(ui.callout({ tone: 'warn', text: why(out.code) })); return; }
        ui.toast(out.renewed ? T('mem_renewed') : T('mem_added'), { tone: 'ok' });
        d.close();
        if (tab !== 'ads') { tab = 'ads'; tabs.set('ads'); source.el.hidden = false; rebuild(); } else table.reload();
      } catch (_) { /* the toast said why */ }
    });
  }
  function testDrawer() {
    const area = ui.textarea({ rows: 6, maxlength: 4096, placeholder: T('mem_test_ph') });
    const result = el('div', { class: 'pv-preview', 'aria-live': 'polite' });
    const run = ui.button({ label: T('mem_test_run'), icon: 'flask', kind: 'primary' });
    const close = ui.button({ label: ctx.t('close'), kind: 'secondary' });
    const d = ui.drawer({ title: T('mem_test'), description: T('mem_test_desc'), body: el('div', { class: 'stack pv-form' }, area.el, result), footer: [close, run], wide: true });
    close.addEventListener('click', () => d.close());
    run.addEventListener('click', async () => {
      const text = area.get();
      if (!text.trim()) { area.focus(); return; }
      try {
        const out = await ui.busy(run, ctx.api.post('/api/memory', { action: 'test', text }));
        result.textContent = '';
        if (!out.ok) { result.append(ui.callout({ tone: 'warn', text: why(out.code) })); return; }
        if (out.result === 'ad') result.append(ui.callout({ tone: 'danger', icon: 'ban', title: T('mem_result_ad', { pattern: out.pattern }), text: out.reason ? T('mem_result_reason', { reason: out.reason }) : '' }));
        else if (out.result === 'freed') result.append(ui.callout({ tone: 'ok', text: T('mem_result_freed') }));
        else result.append(ui.callout({ tone: 'info', icon: 'sparkles', text: T('mem_result_nothing') }));
      } catch (_) { /* the toast said why */ }
    });
  }
}

// ------------------------------------------------- 按鈕顏色 (styles) ----
async function stylesPage(ctx) {
  const { ui, el } = ctx;
  begin(ctx);
  ctx.setDescription(T('styles_desc'));
  // Which group's pages: the one last open, else none (private pages only).
  let groups = [];
  try { groups = (await ctx.api.get('/api/groups', { quiet: true })).groups || []; } catch (error) { if (!ctx.alive() || error.status === 401) return; }
  let chat = '';
  try { const last = localStorage.getItem('gouer.dashboard.last'); if (last && groups.some((g) => String(g.id) === last)) chat = last; } catch (_) { /* private mode */ }
  if (!chat && groups.length) chat = String(groups[0].id);
  const data = await fetchPage(ctx, BASE + '/styles/catalog' + (chat ? '?chat=' + encodeURIComponent(chat) : ''));
  if (!data) return;
  let catalog = data;
  let chosen = new Map((catalog.styles || []).map((s) => [s.key, s.style]));
  let pageId = (catalog.pages.find((p) => p.id === 'manage') || catalog.pages[0] || {}).id;
  const colorName = (c) => T('color_' + (COLORS.includes(c) ? c : 'none'));
  const defaultName = () => colorName(catalog.default || 'none');
  ctx.header.actions.append(ui.button({ label: T('styles_reset_all'), icon: 'eraser', kind: 'danger-ghost', onClick: () => resetAll() }));

  const groupPick = ui.select({ options: [{ value: '', label: T('styles_group_none') }].concat(groups.map((g) => ({ value: String(g.id), label: g.title || String(g.id), hint: g.kind === 'channel' ? ctx.t('kind_channel') : '' }))),
    value: chat, searchable: groups.length > 8, label: T('styles_group'), onChange: (v) => { chat = v; reload(); } });
  const search = ui.text({ placeholder: T('styles_search'), icon: 'search', type: 'search', onInput: () => drawPages() });
  const pageList = el('nav', { class: 'pv-pages', 'aria-label': T('styles_pages') });
  const preview = el('div', { class: 'pv-tg' });
  const previewTitle = el('h3', { class: 'pv-tg-title' });
  const sendButton = ui.button({ label: T('styles_send'), icon: 'send', kind: 'secondary', size: 'sm', onClick: () => sendPreview() });
  const defaultLine = el('p', { class: 'pv-note' });
  const keptHolder = el('div');
  ctx.mount.append(
    ui.callout({ tone: 'info', title: T('styles_note_title'), text: T('styles_note') }),
    ui.card({ pad: true, body: [
      el('div', { class: 'toolbar pv-styles-bar' }, el('div', { class: 'pv-group-pick' }, groupPick.el), search.el),
      el('div', { class: 'pv-styles' }, pageList, el('div', { class: 'pv-styles-main' }, el('div', { class: 'pv-tg-head' }, previewTitle, sendButton), el('p', { class: 'pv-note', text: T('styles_pick') }), preview, defaultLine)),
    ] }),
    keptHolder);
  draw();

  /** A button's color as Telegram shows it; a chat on a list without its own takes the list's. */
  function effective(button, page) {
    if (button.fixed) return button.fixed;
    let c = chosen.get(button.key);
    if (!c && page && page.list_key && String(button.key).startsWith('dir:') && button.key !== page.list_key) c = chosen.get(page.list_key);
    if (c) return c === 'none' ? null : c;
    return catalog.default || null;
  }
  function draw() { drawPages(); drawPreview(); drawKept(); defaultLine.textContent = T('styles_default', { color: defaultName() }); }
  function matches(p, q) { return !q || p.title.toLowerCase().includes(q) || p.rows.some((row) => row.some((b) => String(b.text).toLowerCase().includes(q))); }
  function drawPages() {
    const q = search.get().trim().toLowerCase();
    pageList.textContent = '';
    let last = null;
    const shown = catalog.pages.filter((p) => matches(p, q));
    if (!shown.length) { pageList.append(el('p', { class: 'pv-note', text: T('styles_no_match') })); return; }
    if (!shown.some((p) => p.id === pageId)) { pageId = shown[0].id; drawPreview(); }
    for (const p of shown) {
      if (p.group !== last) { last = p.group; pageList.append(el('p', { class: 'pv-pages-head', text: T(p.group === 'group' ? 'styles_page_group' : 'styles_page_private') })); }
      const custom = p.rows.flat().filter((b) => chosen.has(b.key)).length;
      const item = el('button', { type: 'button', class: 'pv-page' + (p.id === pageId ? ' is-current' : ''), 'aria-current': p.id === pageId ? 'true' : null },
        el('span', { class: 'pv-page-name', text: p.title }), custom ? el('span', { class: 'pv-page-count', text: String(custom) }) : null);
      item.addEventListener('click', () => { pageId = p.id; drawPages(); drawPreview(); });
      pageList.append(item);
    }
  }
  function drawPreview() {
    const p = catalog.pages.find((x) => x.id === pageId);
    preview.textContent = '';
    previewTitle.textContent = p ? p.title : '';
    if (!p) return;
    const q = search.get().trim().toLowerCase();
    // 群組清單、頻道清單 (10-26): the whole list's color, for the chats without their own.
    if (p.list_key) {
      const all = { key: p.list_key, text: T('styles_list_default') };
      const color = effective(all, null);
      const node = el('button', { type: 'button', class: ['tg-key', 'pv-key', color || '', chosen.has(all.key) ? 'is-custom' : ''].filter(Boolean).join(' '),
        title: all.key, 'aria-label': all.text + ' · ' + colorName(color || 'none') }, el('span', { class: 'pv-key-text', text: colorName(color || 'none') }));
      node.addEventListener('click', () => choose(node, all));
      preview.append(el('div', { class: 'pv-list-default' }, el('div', {}, el('strong', { text: T('styles_list_default') }), el('p', { class: 'pv-note', text: T('styles_list_default_help') })), node));
    }
    const keys = el('div', { class: 'tg-keys' });
    for (const row of p.rows) {
      keys.append(el('div', { class: 'tg-keys-row' }, row.map((b) => {
        const color = effective(b, p);
        const hit = q && String(b.text).toLowerCase().includes(q);
        const node = el('button', { type: 'button', class: ['tg-key', 'pv-key', color || '', b.fixed ? 'is-fixed' : '', hit ? 'is-hit' : '', chosen.has(b.key) ? 'is-custom' : ''].filter(Boolean).join(' '),
          title: b.key, 'aria-label': b.text + ' · ' + (color ? colorName(color) : colorName('none')) },
        el('span', { class: 'pv-key-text', text: b.text }), b.link ? ctx.icon('external') : null, b.fixed ? ctx.icon('lock') : null);
        node.addEventListener('click', () => choose(node, b));
        return node;
      })));
    }
    preview.append(el('div', { class: 'tg-chat pv-tg-chat' }, el('div', { class: 'tg-msg' }, keys)));
  }
  function choose(anchor, b) {
    if (b.fixed) { ui.toast(T('styles_fixed'), { tone: 'info' }); return; }
    const current = chosen.get(b.key) || 'default';
    // A chat on a list without its own color follows the list's.
    const page = catalog.pages.find((x) => x.id === pageId);
    const onList = page && page.list_key && String(b.key).startsWith('dir:') && b.key !== page.list_key;
    const follow = onList ? T('styles_follow_list', { color: colorName(chosen.get(page.list_key) || catalog.default || 'none') }) : T('color_follow', { color: defaultName() });
    const items = [{ label: follow, icon: 'refresh', checked: current === 'default', onClick: () => set(b, 'default') }, 'separator']
      .concat(COLORS.map((c) => ({ label: colorName(c), icon: 'dot', checked: current === c, onClick: () => set(b, c) })));
    const handle = ui.menu(anchor, items, { placement: 'bottom-start', head: el('div', { class: 'menu-head pv-menu-head' }, el('strong', { text: b.text }), el('code', { class: 'pv-mono', text: b.key })) });
    // Each color's dot in its own color (the first item follows the default).
    if (handle) handle.el.querySelectorAll('.menu-item').forEach((item, i) => { if (i > 0) item.classList.add('pv-color-' + COLORS[i - 1]); });
  }
  /** The page as the bot would send it, to the owner's private chat; what Telegram kept. */
  async function sendPreview() {
    if (!pageId) return;
    try {
      const out = await ui.busy(sendButton, ctx.api.post('/api/style/preview', { page: pageId, chat: chat ? Number(chat) : null }));
      const n = { colored: out.colored, kept: out.kept };
      if (out.kept === null || out.kept === undefined) ui.toast(T('styles_sent_unknown'), { tone: 'ok' });
      else if (!out.colored) ui.toast(T('styles_sent_plain'), { tone: 'ok' });
      else if (out.kept < out.colored) ui.toast(T('styles_sent_lost', n), { tone: 'warn', duration: 6000 });
      else ui.toast(T('styles_sent', n), { tone: 'ok' });
    } catch (_) { /* the toast said why */ }
  }
  async function set(b, style) {
    try {
      const out = await ctx.api.post('/api/style', { key: b.key, style, label: b.text });
      chosen = new Map((out.styles || []).map((s) => [s.key, s.style]));
      catalog.styles = out.styles || [];
      ui.toast(T('styles_set'), { tone: 'ok', duration: 1400 });
      draw();
    } catch (_) { /* the toast said why */ }
  }
  function drawKept() {
    keptHolder.textContent = '';
    const kept = catalog.styles || [];
    const table = ui.table({
      columns: [
        { key: 'style', label: T('col_color'), render: (s) => el('span', { class: 'pv-swatch-cell' }, el('span', { class: 'pv-swatch ' + (s.style === 'none' ? 'is-none' : s.style) }), colorName(s.style)) },
        { key: 'label', label: T('col_button'), sortable: true, render: (s) => s.label || '—' },
        { key: 'key', label: T('col_key'), render: (s) => el('code', { class: 'pv-mono pv-small', text: s.key }) },
        { key: 'updated_at', label: T('col_updated'), sortable: true, render: (s) => el('time', { class: 'pv-time', text: ui.fmt.relative(s.updated_at), title: ui.fmt.date(s.updated_at) }) },
        { key: 'x', label: '', align: 'num', render: (s) => ui.button({ label: T('styles_reset'), kind: 'ghost', size: 'sm', onClick: () => set({ key: s.key, text: s.label }, 'default') }) },
      ],
      rows: kept, rowKey: 'key', pageSize: 20,
      empty: { icon: 'palette', title: T('styles_kept_empty') },
    });
    keptHolder.append(el('h2', { class: 'pv-section-title', text: T('styles_kept') }), table.el);
  }
  async function reload() {
    preview.textContent = '';
    preview.append(el('p', { class: 'pv-note', text: T('styles_loading_group') }), ui.skeleton({ kind: 'text', count: 3 }));
    try {
      catalog = await ctx.api.get(BASE + '/styles/catalog' + (chat ? '?chat=' + encodeURIComponent(chat) : ''));
      if (!ctx.alive()) return;
      chosen = new Map((catalog.styles || []).map((s) => [s.key, s.style]));
      if (!catalog.pages.some((p) => p.id === pageId)) pageId = (catalog.pages.find((p) => p.id === 'manage') || catalog.pages[0] || {}).id;
      draw();
    } catch (_) { drawPreview(); }
  }
  async function resetAll() {
    if (!(await ui.confirm({ title: T('styles_reset_all_title'), text: T('styles_reset_all_text'), confirm: T('styles_reset_all'), tone: 'danger' }))) return;
    try {
      const out = await ctx.api.post('/api/styles/reset', {});
      catalog.styles = out.styles || [];
      chosen = new Map(catalog.styles.map((s) => [s.key, s.style]));
      ui.toast(T('styles_reset_done'), { tone: 'ok' });
      draw();
    } catch (_) { /* the toast said why */ }
  }
}

// --------------------------------------------------- 廣播 (broadcast) ----
async function broadcastPage(ctx) {
  const { ui, el } = ctx;
  begin(ctx);
  ctx.setDescription(T('bc_desc'));
  const data = await fetchPage(ctx, BASE + '/broadcast');
  if (!data) return;
  let view = data;
  let dirty = false;
  const kpis = el('div', { class: 'kpis pv-kpis-3' });
  // 對象.
  const paid = ui.switch({ checked: view.paid, label: T('bc_paid'), onChange: (on) => audience({ paid: on }, paidField, () => paid.set(view.paid)) });
  const paidField = ui.field({ label: T('bc_paid'), control: paid, inline: true });
  const free = ui.switch({ checked: view.free, label: T('bc_free'), onChange: (on) => audience({ free: on }, freeField, () => free.set(view.free)) });
  const freeField = ui.field({ label: T('bc_free'), help: T('bc_free_help'), control: free, inline: true });
  const inactive = ui.switch({ checked: view.inactive, label: T('bc_inactive'), onChange: (on) => audience({ inactive: on }, inactiveField, () => inactive.set(view.inactive)) });
  const inactiveField = ui.field({ label: T('bc_inactive'), help: T('bc_inactive_help'), control: inactive, inline: true });
  // 💬 私聊過的人 (1.1 補六十五): off unless ticked.
  const chatted = ui.switch({ checked: view.chatted, label: T('bc_chatted'), onChange: (on) => audience({ chatted: on }, chattedField, () => chatted.set(view.chatted)) });
  const chattedField = ui.field({ label: T('bc_chatted'), help: T('bc_chatted_help'), control: chatted, inline: true });
  // 內容.
  const editor = ui.message({ value: valueOf(), parts: { text: true, media: true, buttons: true }, mediaKinds: ['photo', 'video', 'animation'], onChange: () => setDirty(true) });
  const unsaved = ui.pill(T('bc_unsaved'), { tone: 'warn', dot: true });
  const saveButton = ui.button({ label: T('bc_save'), icon: 'check', kind: 'primary', onClick: () => ui.busy(saveButton, saveContent()).catch(() => {}) });
  const clearButton = ui.button({ label: T('bc_clear'), icon: 'trash', kind: 'danger-ghost', onClick: () => clearContent() });
  // 發送.
  const toMe = el('input', { type: 'checkbox', class: 'check' });
  const limitLine = el('p', { class: 'pv-note' });
  const sendButton = ui.button({ label: T('bc_preview_send'), icon: 'send', kind: 'primary', onClick: () => ui.busy(sendButton, previewAndSend()).catch(() => {}) });
  const history = el('div');
  ctx.mount.append(kpis,
    ui.card({ title: T('bc_audience'), description: T('bc_audience_desc'), body: [view.clone ? null : paidField.el, freeField.el, inactiveField.el, chattedField.el] }),
    ui.card({ title: T('bc_content'), description: T('bc_content_desc'), actions: [unsaved], pad: true, body: [editor.el, el('div', { class: 'pv-bar' }, clearButton, el('span', { class: 'spacer' }), saveButton)] }),
    ui.card({ title: T('bc_send'), description: T('bc_send_desc'), pad: true, body: [
      el('label', { class: 'check-label' }, toMe, T('bc_to_me')), limitLine, el('div', { class: 'pv-bar' }, el('span', { class: 'spacer' }), sendButton)] }),
    history);
  setDirty(false);
  sync();
  // Leaving with unsaved content: the browser asks.
  const guard = (event) => { if (dirty) { event.preventDefault(); event.returnValue = ''; } };
  window.addEventListener('beforeunload', guard);
  ctx.onLeave(() => window.removeEventListener('beforeunload', guard));

  function valueOf() {
    const c = view.content;
    return {
      text: c ? c.text : '', entities: c ? c.entities || [] : [],
      media: c && c.media ? { kind: c.media.kind, url: c.media.url + '?v=' + view.revision } : null,
      buttons: (view.buttons || []).map((row) => row.map((b) => ({ text: b.text, url: b.url || '' }))),
    };
  }
  function setDirty(on) { dirty = on; unsaved.hidden = !on; }
  function sync() {
    paid.set(view.paid); free.set(view.free); inactive.set(view.inactive); chatted.set(view.chatted);
    paidField.setHelp(T('bc_people', { n: ui.fmt.number(view.counts.paid) }));
    freeField.setHelp(T('bc_free_help') + ' ' + T('bc_people', { n: ui.fmt.number(view.counts.free) }));
    chattedField.setHelp(T('bc_chatted_help') + ' ' + T('bc_people', { n: ui.fmt.number(view.counts.chatted || 0) }));
    limitLine.textContent = view.daily_limit > 0 ? T('bc_limit', { n: view.daily_limit, today: view.today }) : T('bc_no_limit', { today: view.today });
    clearButton.disabled = !view.content && !(view.buttons || []).length;
    kpis.textContent = '';
    const last = (view.batches || [])[0];
    const tile = (glyph, label, value, sub) => el('div', { class: 'card kpi' }, el('p', { class: 'kpi-label' }, ctx.icon(glyph), label),
      el('p', { class: 'kpi-value' + (value === null ? ' is-none' : ''), text: value === null ? '—' : String(value) }), el('span', { class: 'kpi-delta', text: sub || ' ' }));
    kpis.append(
      tile('users', T('bc_kpi_audience'), ui.fmt.number(view.counts.all), view.counts.unreachable ? T('bc_kpi_unreachable', { n: view.counts.unreachable }) : ''),
      tile('send', T('bc_kpi_today'), view.daily_limit > 0 ? view.today + ' / ' + view.daily_limit : String(view.today), ''),
      tile('chart', T('bc_kpi_last'), last ? (last.done ? ui.fmt.number(last.delivered) + ' / ' + ui.fmt.number(last.recipients) : T('bc_sending')) : null, last ? ui.fmt.date(last.at) : T('bc_none')));
    drawHistory();
  }
  function drawHistory() {
    history.textContent = '';
    const table = ui.table({
      columns: [
        { key: 'at', label: T('col_sent'), render: (b) => el('time', { class: 'pv-time', text: ui.fmt.time(b.at), title: ui.fmt.date(b.at) }) },
        { key: 'recipients', label: T('col_recipients'), align: 'num', render: (b) => ui.fmt.number(b.recipients) },
        { key: 'delivered', label: T('col_delivered'), align: 'num', render: (b) => (b.done ? ui.fmt.number(b.delivered) : '—') },
        { key: 'failed', label: T('col_failed'), align: 'num', render: (b) => (b.done ? ui.fmt.number(b.failed) : '—') },
        { key: 'uncertain', label: T('col_uncertain'), align: 'num', render: (b) => (b.done ? ui.fmt.number(b.uncertain) : '—') },
        { key: 'done', label: T('col_state'), render: (b) => ui.pill(b.done ? T('bc_done') : T('bc_sending'), { tone: b.done ? 'ok' : 'warn', dot: true }) },
        { key: 'summary', label: T('col_summary'), render: (b) => el('span', { class: 'pv-reason', text: b.summary || '—' }) },
      ],
      rows: view.batches || [], rowKey: 'id', pageSize: 12,
      empty: { icon: 'megaphone', title: T('bc_history_empty') },
    });
    history.append(el('h2', { class: 'pv-section-title', text: T('bc_history') }), table.el);
  }
  async function post(body, opts) {
    const out = await ctx.api.post(BASE + '/broadcast', Object.assign({ revision: view.revision }, body), opts);
    view = out;
    return out;
  }
  async function audience(body, field, revert) {
    const out = await saving(field, () => post(body, { quiet: true }), revert);
    if (out) sync();
  }
  function contentBody() {
    const v = editor.get();
    const content = { text: v.text || '', entities: v.entities || [] };
    if (v.media === null || v.media === undefined) content.media = null;
    else if (v.media.upload) content.upload = v.media.upload;
    return { content, buttons: v.buttons || [] };
  }
  async function saveContent() {
    const problem = editor.problem();
    if (problem) { ui.toast(problem === 'busy' ? ctx.t('media_uploading') : problem === 'buttons' ? ctx.t('kb_invalid') : ctx.t('err_invalid'), { tone: 'warn' }); throw new Error(problem); }
    await post(contentBody());
    setDirty(false);
    editor.set(valueOf());
    setDirty(false);
    sync();
    ui.toast(T('bc_saved'), { tone: 'ok', duration: 1600 });
  }
  async function clearContent() {
    if (!(await ui.confirm({ title: T('bc_clear_title'), text: T('bc_clear_text'), confirm: T('bc_clear'), tone: 'danger' }))) return;
    try { await post({ clear: true }); editor.set(valueOf()); setDirty(false); sync(); } catch (_) { /* the toast said why */ }
  }
  async function previewAndSend() {
    if (dirty) await saveContent();
    const preview = await ctx.api.post(BASE + '/broadcast/preview', { revision: view.revision, telegram: toMe.checked });
    view.revision = preview.revision;
    if (preview.queued_preview) ui.toast(T('bc_preview_sent'), { tone: 'info', duration: 2400 });
    const text = T('bc_confirm_text', { paid: preview.paid, free: preview.free, duration: preview.duration,
      chatted: view.chatted ? T('bc_confirm_chatted', { n: preview.chatted || 0 }) : '' })
      + (preview.unreachable ? ' ' + T('bc_confirm_unreachable', { n: preview.unreachable }) : '');
    const go = await ui.confirm({ title: T('bc_confirm_title', { n: preview.recipients }), text, confirm: T('bc_confirm_go'), tone: 'danger' });
    if (!go) return;
    if (Date.now() / 1000 > preview.expires_at) { ui.toast(T('bc_expired'), { tone: 'warn' }); return; }
    const out = await ctx.api.post(BASE + '/broadcast/send', { revision: view.revision, request: ctx.api.requestId() });
    ui.toast(T('bc_queued', { n: out.batch.recipients }), { tone: 'ok' });
    view = await ctx.api.get(BASE + '/broadcast', { quiet: true });
    if (!ctx.alive()) return;
    sync();
  }
}

// ------------------------------------- 在 Telegram 操作 (clone, trc20, ads) ----
function telegramPage(kind) {
  return {
    async render(ctx) {
      const { ui, el } = ctx;
      begin(ctx);
      const title = T('tg_' + kind);
      ctx.setTitle(title);
      ctx.setDescription(T('tg_' + kind + '_desc'));
      const me = await fetchPage(ctx, BASE + '/me');
      if (!me) return;
      const allowed = kind === 'clone' ? !me.clone : kind === 'trc20' ? me.principal && !me.clone : me.principal;
      if (!allowed) {
        ctx.mount.append(el('div', { class: 'card' }, ui.empty({ icon: 'lock', title: T('no_access_title'), text: kind === 'clone' || (kind === 'trc20' && me.clone) ? T('tg_no_clone') : T('tg_no_right') })));
        return;
      }
      const link = 'https://t.me/' + encodeURIComponent(me.bot);
      const command = kind === 'clone' ? null : '/' + kind;
      const steps = el('ol', { class: 'steps-inline' },
        el('li', { text: T('tg_steps1', { bot: me.bot }) }),
        el('li', { text: command ? T('tg_steps2', { command }) : T('tg_clone_open') }),
        el('li', { text: T('tg_steps3') }));
      const copy = command ? el('button', { type: 'button', class: 'code-chip', on: { click: () => ui.copy(command) } }, el('code', { text: command }), ctx.icon('copy')) : null;
      ctx.mount.append(el('div', { class: 'card' }, ui.empty({ icon: { clone: 'bot', trc20: 'coins', ads: 'megaphone' }[kind], title: T('tg_title'), text: T('tg_text'),
        body: el('div', { class: 'pv-tg-steps' }, steps, copy),
        action: { label: T('open_in_tg'), icon: 'external', href: link, external: true } })));
    },
  };
}

export default {
  pages: {
    prefs: { render: prefsPage },
    'my-tags': { render: tagsPage },
    operators: { render: operatorsPage },
    standing: { render: standingPage },
    'ai-service': { render: aiPage },
    memory: { render: memoryPage },
    styles: { render: stylesPage },
    broadcast: { render: broadcastPage },
    clone: telegramPage('clone'),
    trc20: telegramPage('trc20'),
    ads: telegramPage('ads'),
  },
};
