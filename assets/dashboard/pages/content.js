// 網頁後台「內容」區 (1.1 補五十五, 10-21): 關鍵詞回覆、定時訊息（批量建立、
// 批次修改、套用到其他群組）、抽獎、我的素材。Each list is drawn here from
// /api/g/{chat}/content/… (a person's materials from /api/p/content/…), and
// every change goes to an endpoint that calls the bot's own function for it
// (the same checks, revisions and refusals as in Telegram). A record is
// changed one request at a time, each with the revision the last one left;
// a page older than the record is reloaded and said so. Settings of a page
// (關鍵詞回覆、抽獎設定…) are /pages/settings.js's sections.
import { renderSections } from '/pages/settings.js';

const TEXTS = {
  'zh-TW': {
    kw_desc: '有人發的訊息符合關鍵詞時，機器人自動回覆；第一則符合的規則生效，排在前面的優先。',
    kw_desc_channel: '頻道訊息符合關鍵詞時，機器人自動回覆。',
    ann_desc: '每隔一段時間、每週固定時間或指定時間，機器人自動發到群裡的訊息。建好的訊息預設關閉。',
    lot_desc: '在群裡舉辦抽獎：先建草稿，填好再發布；開獎、取消都在這裡。',
    mat_desc: '自己的發布素材：在任何聊天輸入 @{bot} 加上搜尋詞，就能把素材發出去。只有你看得到自己的素材。',
    kw_list: '回覆清單', ann_list: '訊息清單', lot_list: '抽獎活動', mat_list: '素材清單',
    kw_new: '新增回覆', ann_new: '新增訊息', lot_new: '新建抽獎', mat_new: '新增素材',
    kw_empty: '還沒有關鍵詞回覆', kw_empty_text: '新增一則，設定觸發的關鍵詞和要回覆的內容。',
    ann_empty: '還沒有定時訊息', ann_empty_text: '新增一則，設定內容和發送時間，再把它開啟。',
    lot_empty: '還沒有抽獎', lot_empty_text: '新建一個抽獎草稿，選好類型、填好獎品和開獎時間就能發布。',
    mat_empty: '還沒有素材', mat_empty_text: '新增一則素材，設定搜尋詞和內容，開啟後就能在 Telegram 用 @{bot} 發出。',
    search_kw: '搜尋名稱或關鍵詞…', search_ann: '搜尋名稱或內容…', search_lot: '搜尋抽獎…', search_mat: '搜尋名稱或搜尋詞…',
    no_match: '沒有符合「{q}」的項目。',
    col_no: '#', col_name: '名稱', col_keywords: '關鍵詞', col_match: '比對', col_content: '內容', col_state: '狀態',
    col_schedule: '發送', col_next: '下次發送', col_type: '類型', col_draw: '開獎／截止', col_entries: '參加', col_words: '搜尋詞',
    reply_n: '回覆 {n}', post_n: '訊息 {n}', unnamed: '未命名',
    exact: '完全相符', contains: '包含就算', has_text: '文字', has_media: '媒體', has_buttons: '按鈕', nothing: '空白',
    on: '開啟', off: '關閉', draft: '草稿', active: '已開啟',
    turn_on: '開啟', turn_off: '關閉', delete: '刪除', export: '匯出 CSV',
    batch_on_done: '已開啟 {n} 則。', batch_off_done: '已關閉 {n} 則。', batch_some_failed: '{n} 則沒有成功：{reason}',
    delete_title: '刪除這 {n} 則？', delete_text: '刪除後不再使用，也不會出現在清單裡（資料仍保留紀錄）。',
    delete_one_title: '刪除「{name}」？', delete_one_text: '刪除後不再使用；已經發到群裡的訊息不會被刪除。',
    deleted: '已刪除。', deleted_n: '已刪除 {n} 則。',
    switch_failed: '沒有切換成功：{reason}',
    // editor
    f_name: '名稱', f_name_help_kw: '只在清單裡顯示，方便你辨認。', f_name_help_ann: '可以留空；只在清單裡顯示。',
    f_state: '狀態', f_state_help_kw: '開啟後，符合關鍵詞的訊息就會收到這則回覆。', f_state_help_ann: '開啟後照下面的時間發送。',
    f_state_help_mat: '開啟後才會出現在 @{bot} 的搜尋結果裡。',
    f_keywords: '關鍵詞', f_keywords_help: '最多 50 個，每個最多 100 字；符合任一個就回覆。',
    f_words: '搜尋詞', f_words_help: '在 Telegram 輸入 @{bot} 加上這些詞，就能找到這則素材。最多 50 個。',
    f_match: '比對方式', f_match_help: '完全相符：整則訊息等於關鍵詞；包含就算：訊息裡有關鍵詞就回覆。',
    f_case: '區分大小寫', f_case_help: '開啟時，英文字母大小寫要一致才算符合。',
    f_content: '回覆內容', f_content_ann: '訊息內容', f_content_mat: '素材內容',
    f_content_help: '文字、媒體與按鈕；右邊是在 Telegram 裡的樣子。配圖片或影片時，文字最多 1024 字。',
    f_content_help_ann: '定時訊息不會替換 {NAME} 這類變數，會照原字發出。配圖片或影片時，文字最多 1024 字。',
    section_basic: '基本', section_reply: '回覆', section_time: '發送時間', section_send: '發送方式',
    save: '儲存', revert: '還原', saved: '已儲存。', unsaved_title: '有修改還沒儲存', unsaved_text: '關閉後，還沒儲存的修改會遺失。', discard: '放棄修改',
    stale_reloaded: '這一則剛在別處被修改，已載入最新的內容。',
    preview_tg: '傳到我的 Telegram', preview_sent: '已排入，幾秒內會出現在你和機器人的私聊。',
    send_now: '立即發送', send_now_title: '現在就發一次？', send_now_text: '會照目前的內容發到群裡一次（關閉中也可以），原本的排程不變。', send_now_done: '已排入發送，幾秒內會出現在群裡。',
    copy_one: '套用到其他群組', done: '完成', wait_upload: '檔案還在上傳，請稍候。', invalid_buttons: '有按鈕缺少文字或網址不正確，請先修正。', too_long: '文字超過上限，請先縮短。',
    // schedule
    repeat: '重複方式', repeat_interval: '每隔一段時間', repeat_weekly: '每週固定時間', repeat_once: '只發一次',
    every: '間隔', every_help: '改間隔會從現在重新起算下一次發送。',
    weekdays: '星期', time_of_day: '時間', date: '日期', zone_note: '時區：{zone}',
    day_1: '一', day_2: '二', day_3: '三', day_4: '四', day_5: '五', day_6: '六', day_7: '日',
    weekly_need_day: '至少選一天。', once_need: '請選日期和時間。', apply: '套用',
    window: '發送時段', window_all: '全天', window_some: '指定時段', window_help: '只在這段時間內發送；結束比開始早代表跨午夜。',
    window_from: '從', window_to: '到',
    starts: '開始日期', ends: '結束日期', starts_help: '從這天 00:00 起才發送。', ends_help: '到這天 23:59 為止。', clear: '清除', no_date: '不限',
    next_run: '下次發送', next_run_none: '目前沒有下次發送的時間', next_run_off: '開啟後：{at}', last_run: '上次發送：{at}',
    delete_previous: '刪除上一條', delete_previous_help: '新的一則發出後，刪掉這則訊息的上一則。',
    delay: '延後刪除上一條', delay_help: '新的一則發出後，上一則再留多久才刪（最長 24 小時）。Telegram 不讓機器人刪除超過 48 小時的訊息。', delay_zero: '立即',
    pin: '置頂', pin_help: '每次發出就置頂（不通知）；機器人要有置頂權限。',
    // batch
    batch_tools: '批量工具', batch_tools_help: '批量建立、批次修改、套用到其他群組。開啟後才能使用；建好或複製出來的訊息都是關閉狀態。',
    batch_off_title: '批量工具還沒開啟', batch_off_text: '要先開啟這個群的批量工具，才能批量建立、批次修改或套用到其他群組。', batch_enable: '開啟批量工具', batch_enabled: '批量工具已開啟。',
    batch_create: '批量建立', batch_edit: '批次修改…', batch_copy: '套用到其他群組…',
    bc_title: '批量建立定時訊息', bc_desc: '一次建好多則訊息，建好都是關閉狀態，再到清單裡開啟或批次修改。',
    bc_text: '文字', bc_text_help: '每一段用一整行 ---（三個以上的 - 或 =）隔開，一段就是一則；格式會跟著段落。',
    bc_files: '媒體', bc_files_help: '每個檔案各成一則，說明文字就是這則的內容（最多 1024 字）。', bc_add_file: '加一個檔案', bc_caption: '說明文字（可留空）',
    bc_count: '將建立 {n} 則', bc_go: '建立 {n} 則', bc_none: '先輸入文字或加入檔案。', bc_done: '已建立 {n} 則，都是關閉狀態。', bc_limit: '這個群最多 {max} 則定時訊息，目前已有 {n} 則。',
    be_title: '批次修改', be_desc: '已選 {n} 則：{list}', be_state: '狀態', be_yes: '是', be_no: '否',
    be_result_changed: '已修改 {n} 則', be_result_unchanged: '{n} 則原本就是這個設定', be_result_failed: '訊息 {n}：{reason}',
    copy_title: '套用到其他群組', copy_desc: '把已選的 {n} 則複製到你管理的其他群組或頻道；複製出來的訊息都是關閉狀態。',
    copy_search: '搜尋群組…', copy_all: '全選', copy_none: '清除', copy_tags: '依標籤選', copy_empty: '沒有其他可以複製到的群組。',
    copy_count: '已選 {groups} 個群組，將建立 {total} 則', copy_go: '複製到 {n} 個群組', copy_confirm: '把 {posts} 則複製到 {groups} 個群組，共建立 {total} 則？',
    copy_limit: '一次最多 {groups} 個群組、{copies} 則。', copy_ok: '{group}：已建立 {n} 則', copy_pin_off: '（機器人在那裡不能置頂，已關閉置頂）', copy_fail: '{group}：{reason}',
    copy_open: '打開', copy_results: '複製結果', kind_channel: '頻道', kind_group: '群組',
    // lottery
    lot_settings: '抽獎設定', lot_all: '建立的抽獎次數', lot_active: '進行中', lot_drawn: '已開獎', lot_cancelled: '已取消',
    lot_pick_type: '選擇抽獎類型', lot_pick_type_desc: '先選類型，之後只需要填這一類用得到的項目。', lot_create: '建立草稿',
    st_draft: '草稿', st_active: '進行中', st_open: '接受報名', st_drawing: '開獎中', st_drawn: '已開獎', st_cancelled: '已取消', st_unknown: '狀態不明',
    lot_entries_n: '{n} 人參加', lot_manual: '手動或依人數開獎', lot_no_deadline: '還沒設定截止時間',
    lot_fields: '活動內容', lot_conditions: '參加條件', lot_preview: '公告預覽', lot_preview_help: '發布後群裡看到的公告；「參加抽獎」按鈕會跟著公告出現。',
    lot_closes_help: '用你的時區（{zone}）；排名型抽獎必填，其他類型不填就手動或依人數開獎。', lot_clear_time: '清除時間',
    lot_prizes_help: '每行一項；第 1 名拿第 1 項，以此類推。', lot_chats_help: '每行一個群組／頻道編號或 @帳號，最多 20 個。機器人要是那裡的管理員才查得到成員；查不到的不會存檔。',
    lot_publish: '發布抽獎', lot_draw: '提前開獎', lot_cancel: '取消活動', lot_cancel_refund: '取消活動並退還積分', lot_remove: '刪除',
    lot_publish_title: '發布這個抽獎？', lot_publish_text: '發布後會在群裡發公告並開始接受報名，活動條件就不能再改。',
    lot_publish_text_talk: '發布後開始統計成員在本群的發言數，截止時依發言數排名開獎。',
    lot_publish_text_invite: '發布後開始統計成員的成功邀請，截止時依人數排名開獎；本群的邀請連結會自動開啟。',
    lot_draw_title: '現在就開獎？', lot_draw_text: '立刻結束報名並抽出得獎者，結果會發到群裡。', lot_draw_text_ranked: '立刻結束，依目前的排名開獎，結果會發到群裡。',
    lot_cancel_title: '取消這個抽獎？', lot_cancel_text: '取消後不會開獎；已收取的參加積分會退還一次。', lot_cancel_text_ranked: '取消後不會開獎。',
    lot_remove_title: '刪除這個已完成的抽獎？', lot_remove_text: '會從抽獎清單移除，得獎紀錄仍保留。',
    lot_draft_remove_title: '刪除這個草稿？', lot_draft_remove_text: '草稿會封存，不再出現在清單裡。',
    lot_published_done: '已發布，公告幾秒內會出現在群裡。', lot_drawn_done: '已開獎，結果幾秒內會出現在群裡。', lot_cancelled_done: '已取消，通知幾秒內會出現在群裡。',
    lot_status: '活動狀態', lot_standings: '目前排名', lot_standings_talk: '目前排名（發言數）', lot_standings_invite: '目前排名（成功邀請人數）', lot_no_standings: '還沒有人上榜。',
    lot_winners: '得獎者', lot_no_winners: '沒有得獎者。', lot_deadline: '截止', lot_draw_at: '開獎時間', lot_count_unit_talk: '{n} 則', lot_count_unit_invite: '{n} 人',
    lot_locked: '已發布的抽獎不能再修改內容。',
    // materials
    mat_hint: '在任何聊天輸入 @{bot} 加上搜尋詞', mat_video_note: '圓形影片在 @ 搜尋結果裡只會發出文字。',
    // settings
    settings: '設定', kw_settings: '回覆設定',
  },
  'zh-CN': {
    kw_desc: '有人发的消息符合关键词时，机器人自动回复；第一条符合的规则生效，排在前面的优先。',
    kw_desc_channel: '频道消息符合关键词时，机器人自动回复。',
    ann_desc: '每隔一段时间、每周固定时间或指定时间，机器人自动发到群里的消息。建好的消息默认关闭。',
    lot_desc: '在群里举办抽奖：先创建草稿，填好再发布；开奖、取消都在这里。',
    mat_desc: '自己的发布素材：在任何聊天输入 @{bot} 加上搜索词，就能把素材发出去。只有你看得到自己的素材。',
    kw_list: '回复列表', ann_list: '消息列表', lot_list: '抽奖活动', mat_list: '素材列表',
    kw_new: '新增回复', ann_new: '新增消息', lot_new: '新建抽奖', mat_new: '新增素材',
    kw_empty: '还没有关键词回复', kw_empty_text: '新增一条，设置触发的关键词和要回复的内容。',
    ann_empty: '还没有定时消息', ann_empty_text: '新增一条，设置内容和发送时间，再把它开启。',
    lot_empty: '还没有抽奖', lot_empty_text: '新建一个抽奖草稿，选好类型、填好奖品和开奖时间就能发布。',
    mat_empty: '还没有素材', mat_empty_text: '新增一条素材，设置搜索词和内容，开启后就能在 Telegram 用 @{bot} 发出。',
    search_kw: '搜索名称或关键词…', search_ann: '搜索名称或内容…', search_lot: '搜索抽奖…', search_mat: '搜索名称或搜索词…',
    no_match: '没有符合「{q}」的项目。',
    col_no: '#', col_name: '名称', col_keywords: '关键词', col_match: '匹配', col_content: '内容', col_state: '状态',
    col_schedule: '发送', col_next: '下次发送', col_type: '类型', col_draw: '开奖／截止', col_entries: '参加', col_words: '搜索词',
    reply_n: '回复 {n}', post_n: '消息 {n}', unnamed: '未命名',
    exact: '完全匹配', contains: '包含即可', has_text: '文字', has_media: '媒体', has_buttons: '按钮', nothing: '空白',
    on: '开启', off: '关闭', draft: '草稿', active: '已开启',
    turn_on: '开启', turn_off: '关闭', delete: '删除', export: '导出 CSV',
    batch_on_done: '已开启 {n} 条。', batch_off_done: '已关闭 {n} 条。', batch_some_failed: '{n} 条没有成功：{reason}',
    delete_title: '删除这 {n} 条？', delete_text: '删除后不再使用，也不会出现在列表里（数据仍保留记录）。',
    delete_one_title: '删除「{name}」？', delete_one_text: '删除后不再使用；已经发到群里的消息不会被删除。',
    deleted: '已删除。', deleted_n: '已删除 {n} 条。',
    switch_failed: '没有切换成功：{reason}',
    f_name: '名称', f_name_help_kw: '只在列表里显示，方便你辨认。', f_name_help_ann: '可以留空；只在列表里显示。',
    f_state: '状态', f_state_help_kw: '开启后，符合关键词的消息就会收到这条回复。', f_state_help_ann: '开启后按下面的时间发送。',
    f_state_help_mat: '开启后才会出现在 @{bot} 的搜索结果里。',
    f_keywords: '关键词', f_keywords_help: '最多 50 个，每个最多 100 字；符合任意一个就回复。',
    f_words: '搜索词', f_words_help: '在 Telegram 输入 @{bot} 加上这些词，就能找到这条素材。最多 50 个。',
    f_match: '匹配方式', f_match_help: '完全匹配：整条消息等于关键词；包含即可：消息里有关键词就回复。',
    f_case: '区分大小写', f_case_help: '开启时，英文字母大小写要一致才算符合。',
    f_content: '回复内容', f_content_ann: '消息内容', f_content_mat: '素材内容',
    f_content_help: '文字、媒体与按钮；右边是在 Telegram 里的样子。配图片或视频时，文字最多 1024 字。',
    f_content_help_ann: '定时消息不会替换 {NAME} 这类变量，会照原字发出。配图片或视频时，文字最多 1024 字。',
    section_basic: '基本', section_reply: '回复', section_time: '发送时间', section_send: '发送方式',
    save: '保存', revert: '还原', saved: '已保存。', unsaved_title: '有修改还没保存', unsaved_text: '关闭后，还没保存的修改会丢失。', discard: '放弃修改',
    stale_reloaded: '这一条刚在别处被修改，已加载最新的内容。',
    preview_tg: '发到我的 Telegram', preview_sent: '已加入发送队列，几秒内会出现在你和机器人的私聊里。',
    send_now: '立即发送', send_now_title: '现在就发一次？', send_now_text: '会按目前的内容发到群里一次（关闭时也可以），原来的发送计划不变。', send_now_done: '已加入发送队列，几秒内会出现在群里。',
    copy_one: '应用到其他群组', done: '完成', wait_upload: '文件还在上传，请稍候。', invalid_buttons: '有按钮缺少文字或网址不正确，请先修正。', too_long: '文字超过上限，请先缩短。',
    repeat: '重复方式', repeat_interval: '每隔一段时间', repeat_weekly: '每周固定时间', repeat_once: '只发一次',
    every: '间隔', every_help: '改间隔会从现在重新计算下一次发送。',
    weekdays: '星期', time_of_day: '时间', date: '日期', zone_note: '时区：{zone}',
    day_1: '一', day_2: '二', day_3: '三', day_4: '四', day_5: '五', day_6: '六', day_7: '日',
    weekly_need_day: '至少选一天。', once_need: '请选日期和时间。', apply: '应用',
    window: '发送时段', window_all: '全天', window_some: '指定时段', window_help: '只在这段时间内发送；结束比开始早代表跨午夜。',
    window_from: '从', window_to: '到',
    starts: '开始日期', ends: '结束日期', starts_help: '从这天 00:00 起才发送。', ends_help: '到这天 23:59 为止。', clear: '清除', no_date: '不限',
    next_run: '下次发送', next_run_none: '目前没有下次发送的时间', next_run_off: '开启后：{at}', last_run: '上次发送：{at}',
    delete_previous: '删除上一条', delete_previous_help: '新的一条发出后，删掉这条消息的上一条。',
    delay: '延后删除上一条', delay_help: '新的一条发出后，上一条再留多久才删（最长 24 小时）。Telegram 不让机器人删除超过 48 小时的消息。', delay_zero: '立即',
    pin: '置顶', pin_help: '每次发出就置顶（不通知）；机器人要有置顶权限。',
    batch_tools: '批量工具', batch_tools_help: '批量创建、批量修改、应用到其他群组。开启后才能使用；新建或复制出来的消息都是关闭状态。',
    batch_off_title: '批量工具还没开启', batch_off_text: '要先开启这个群的批量工具，才能批量创建、批量修改或应用到其他群组。', batch_enable: '开启批量工具', batch_enabled: '批量工具已开启。',
    batch_create: '批量创建', batch_edit: '批量修改…', batch_copy: '应用到其他群组…',
    bc_title: '批量创建定时消息', bc_desc: '一次创建多条消息，创建后都是关闭状态，再到列表里开启或批量修改。',
    bc_text: '文字', bc_text_help: '每一段用一整行 ---（三个以上的 - 或 =）隔开，一段就是一条；格式会跟着段落。',
    bc_files: '媒体', bc_files_help: '每个文件各成一条，说明文字就是这条的内容（最多 1024 字）。', bc_add_file: '添加文件', bc_caption: '说明文字（可留空）',
    bc_count: '将创建 {n} 条', bc_go: '创建 {n} 条', bc_none: '先输入文字或加入文件。', bc_done: '已创建 {n} 条，都是关闭状态。', bc_limit: '这个群最多 {max} 条定时消息，目前已有 {n} 条。',
    be_title: '批量修改', be_desc: '已选 {n} 条：{list}', be_state: '状态', be_yes: '是', be_no: '否',
    be_result_changed: '已修改 {n} 条', be_result_unchanged: '{n} 条原本就是这个设置', be_result_failed: '消息 {n}：{reason}',
    copy_title: '应用到其他群组', copy_desc: '把已选的 {n} 条复制到你管理的其他群组或频道；复制出来的消息都是关闭状态。',
    copy_search: '搜索群组…', copy_all: '全选', copy_none: '清除', copy_tags: '按标签选', copy_empty: '没有其他可以复制到的群组。',
    copy_count: '已选 {groups} 个群组，将创建 {total} 条', copy_go: '复制到 {n} 个群组', copy_confirm: '把 {posts} 条复制到 {groups} 个群组，共创建 {total} 条？',
    copy_limit: '一次最多 {groups} 个群组、{copies} 条。', copy_ok: '{group}：已创建 {n} 条', copy_pin_off: '（机器人在那里不能置顶，已关闭置顶）', copy_fail: '{group}：{reason}',
    copy_open: '打开', copy_results: '复制结果', kind_channel: '频道', kind_group: '群组',
    lot_settings: '抽奖设置', lot_all: '创建的抽奖次数', lot_active: '进行中', lot_drawn: '已开奖', lot_cancelled: '已取消',
    lot_pick_type: '选择抽奖类型', lot_pick_type_desc: '先选类型，之后只需要填这一类用得到的项目。', lot_create: '创建草稿',
    st_draft: '草稿', st_active: '进行中', st_open: '接受报名', st_drawing: '开奖中', st_drawn: '已开奖', st_cancelled: '已取消', st_unknown: '状态不明',
    lot_entries_n: '{n} 人参加', lot_manual: '手动或按人数开奖', lot_no_deadline: '还没设置截止时间',
    lot_fields: '活动内容', lot_conditions: '参加条件', lot_preview: '公告预览', lot_preview_help: '发布后群里看到的公告；「参加抽奖」按钮会跟着公告出现。',
    lot_closes_help: '用你的时区（{zone}）；排名型抽奖必填，其他类型不填就手动或按人数开奖。', lot_clear_time: '清除时间',
    lot_prizes_help: '每行一项；第 1 名拿第 1 项，以此类推。', lot_chats_help: '每行一个群组／频道编号或 @用户名，最多 20 个。机器人要是那里的管理员才查得到成员；查不到的不会保存。',
    lot_publish: '发布抽奖', lot_draw: '提前开奖', lot_cancel: '取消活动', lot_cancel_refund: '取消活动并退还积分', lot_remove: '删除',
    lot_publish_title: '发布这个抽奖？', lot_publish_text: '发布后会在群里发公告并开始接受报名，活动条件就不能再改。',
    lot_publish_text_talk: '发布后开始统计成员在本群的发言条数，截止时按发言条数排名开奖。',
    lot_publish_text_invite: '发布后开始统计成员的成功邀请，截止时按人数排名开奖；本群的邀请链接会自动开启。',
    lot_draw_title: '现在就开奖？', lot_draw_text: '立刻结束报名并抽出中奖者，结果会发到群里。', lot_draw_text_ranked: '立刻结束，按目前的排名开奖，结果会发到群里。',
    lot_cancel_title: '取消这个抽奖？', lot_cancel_text: '取消后不会开奖；已收取的参加积分会退还一次。', lot_cancel_text_ranked: '取消后不会开奖。',
    lot_remove_title: '删除这个已完成的抽奖？', lot_remove_text: '会从抽奖列表移除，中奖记录仍保留。',
    lot_draft_remove_title: '删除这个草稿？', lot_draft_remove_text: '草稿会归档，不再出现在列表里。',
    lot_published_done: '已发布，公告几秒内会出现在群里。', lot_drawn_done: '已开奖，结果几秒内会出现在群里。', lot_cancelled_done: '已取消，通知几秒内会出现在群里。',
    lot_status: '活动状态', lot_standings: '目前排名', lot_standings_talk: '目前排名（发言条数）', lot_standings_invite: '目前排名（成功邀请人数）', lot_no_standings: '还没有人上榜。',
    lot_winners: '中奖者', lot_no_winners: '没有中奖者。', lot_deadline: '截止', lot_draw_at: '开奖时间', lot_count_unit_talk: '{n} 条', lot_count_unit_invite: '{n} 人',
    lot_locked: '已发布的抽奖不能再修改内容。',
    mat_hint: '在任何聊天输入 @{bot} 加上搜索词', mat_video_note: '圆形视频在 @ 搜索结果里只会发出文字。',
    settings: '设置', kw_settings: '回复设置',
  },
  en: {
    kw_desc: 'When a message matches a keyword, the bot replies. The first matching rule wins; those higher up come first.',
    kw_desc_channel: 'When a channel post matches a keyword, the bot replies.',
    ann_desc: 'Messages the bot posts by itself: every so often, at set times each week, or once. New ones start switched off.',
    lot_desc: 'Run lotteries in the group: draft one, fill it in, publish; draw or cancel it here.',
    mat_desc: 'Your own publishing materials: type @{bot} and a search word in any chat to send one. Only you see your materials.',
    kw_list: 'Replies', ann_list: 'Messages', lot_list: 'Lotteries', mat_list: 'Materials',
    kw_new: 'New reply', ann_new: 'New message', lot_new: 'New lottery', mat_new: 'New material',
    kw_empty: 'No keyword replies yet', kw_empty_text: 'Add one: the keywords that trigger it and what the bot replies.',
    ann_empty: 'No scheduled messages yet', ann_empty_text: 'Add one, set what it says and when, then switch it on.',
    lot_empty: 'No lotteries yet', lot_empty_text: 'Draft a lottery: pick its type, add prizes and a draw time, then publish it.',
    mat_empty: 'No materials yet', mat_empty_text: 'Add a material with search words and content; once on, send it in Telegram with @{bot}.',
    search_kw: 'Search names or keywords…', search_ann: 'Search names or text…', search_lot: 'Search lotteries…', search_mat: 'Search names or words…',
    no_match: 'Nothing matches "{q}".',
    col_no: '#', col_name: 'Name', col_keywords: 'Keywords', col_match: 'Match', col_content: 'Content', col_state: 'Status',
    col_schedule: 'Sends', col_next: 'Next', col_type: 'Type', col_draw: 'Draw / deadline', col_entries: 'Entries', col_words: 'Search words',
    reply_n: 'Reply {n}', post_n: 'Message {n}', unnamed: 'Untitled',
    exact: 'Exact', contains: 'Contains', has_text: 'Text', has_media: 'Media', has_buttons: 'Buttons', nothing: 'Empty',
    on: 'On', off: 'Off', draft: 'Draft', active: 'On',
    turn_on: 'Switch on', turn_off: 'Switch off', delete: 'Delete', export: 'Export CSV',
    batch_on_done: '{n} switched on.', batch_off_done: '{n} switched off.', batch_some_failed: '{n} did not go through: {reason}',
    delete_title: 'Delete these {n}?', delete_text: 'They stop and leave the list (kept on record).',
    delete_one_title: 'Delete "{name}"?', delete_one_text: 'It stops being used; messages already posted stay in the group.',
    deleted: 'Deleted.', deleted_n: '{n} deleted.',
    switch_failed: 'That did not switch: {reason}',
    f_name: 'Name', f_name_help_kw: 'Shown in the list only, to tell them apart.', f_name_help_ann: 'Optional; shown in the list only.',
    f_state: 'Status', f_state_help_kw: 'Once on, matching messages get this reply.', f_state_help_ann: 'Once on, it is sent as set below.',
    f_state_help_mat: 'Once on, it shows in @{bot} search results.',
    f_keywords: 'Keywords', f_keywords_help: 'Up to 50, 100 characters each; any one of them triggers the reply.',
    f_words: 'Search words', f_words_help: 'Type @{bot} and one of these in Telegram to find this material. Up to 50.',
    f_match: 'Matching', f_match_help: 'Exact: the whole message equals a keyword. Contains: the message includes one.',
    f_case: 'Case sensitive', f_case_help: 'When on, letters must match in upper and lower case.',
    f_content: 'Reply', f_content_ann: 'Message', f_content_mat: 'Content',
    f_content_help: 'Text, media and buttons; the preview shows it as Telegram will. With a photo or video the text holds 1024 characters.',
    f_content_help_ann: 'Scheduled messages do not fill in variables like {NAME}. With a photo or video the text holds 1024 characters.',
    section_basic: 'Basics', section_reply: 'Reply', section_time: 'When', section_send: 'Sending',
    save: 'Save', revert: 'Revert', saved: 'Saved.', unsaved_title: 'Unsaved changes', unsaved_text: 'Closing loses the changes not saved.', discard: 'Discard',
    stale_reloaded: 'This was just changed elsewhere; the latest version is loaded.',
    preview_tg: 'Send to my Telegram', preview_sent: 'Queued; it appears in your private chat with the bot within seconds.',
    send_now: 'Send now', send_now_title: 'Send it once now?', send_now_text: 'It goes to the group once as it is now (even while off); its schedule stays.', send_now_done: 'Queued; it appears in the group within seconds.',
    copy_one: 'Copy to other chats', done: 'Done', wait_upload: 'The file is still uploading.', invalid_buttons: 'A button lacks text or has a wrong link; fix it first.', too_long: 'The text is over the limit; shorten it first.',
    repeat: 'Repeat', repeat_interval: 'Every so often', repeat_weekly: 'Weekly', repeat_once: 'Once',
    every: 'Every', every_help: 'Changing it restarts the countdown to the next send from now.',
    weekdays: 'Days', time_of_day: 'Time', date: 'Date', zone_note: 'Time zone: {zone}',
    day_1: 'Mon', day_2: 'Tue', day_3: 'Wed', day_4: 'Thu', day_5: 'Fri', day_6: 'Sat', day_7: 'Sun',
    weekly_need_day: 'Pick at least one day.', once_need: 'Pick a date and a time.', apply: 'Apply',
    window: 'Sending hours', window_all: 'All day', window_some: 'Set hours', window_help: 'Sent only within these hours; an end before the start crosses midnight.',
    window_from: 'From', window_to: 'to',
    starts: 'Start date', ends: 'End date', starts_help: 'Sending begins at 00:00 that day.', ends_help: 'Sending ends at 23:59 that day.', clear: 'Clear', no_date: 'None',
    next_run: 'Next send', next_run_none: 'No send ahead', next_run_off: 'Once on: {at}', last_run: 'Last sent: {at}',
    delete_previous: 'Delete previous', delete_previous_help: 'Each new post deletes the one before it.',
    delay: 'Delete previous after', delay_help: 'How long the one before stays once the new one is out (24 hours at most). Telegram does not let bots delete messages older than 48 hours.', delay_zero: 'At once',
    pin: 'Pin', pin_help: 'Pinned silently each time it is sent; the bot needs permission to pin.',
    batch_tools: 'Batch tools', batch_tools_help: 'Bulk create, bulk edit and copy to other chats. Off until switched on; anything they create starts switched off.',
    batch_off_title: 'Batch tools are off', batch_off_text: 'Switch on this group\'s batch tools to bulk create, bulk edit or copy to other chats.', batch_enable: 'Switch on batch tools', batch_enabled: 'Batch tools are on.',
    batch_create: 'Bulk create', batch_edit: 'Bulk edit…', batch_copy: 'Copy to other chats…',
    bc_title: 'Bulk create scheduled messages', bc_desc: 'Make several at once; they start switched off, to switch on or change together in the list.',
    bc_text: 'Text', bc_text_help: 'Separate them with a line of --- (three or more - or =); each part is one message, formatting kept.',
    bc_files: 'Media', bc_files_help: 'Each file is a message of its own, its caption the text (1024 characters at most).', bc_add_file: 'Add a file', bc_caption: 'Caption (optional)',
    bc_count: '{n} to create', bc_go: 'Create {n}', bc_none: 'Type some text or add a file first.', bc_done: '{n} created, all switched off.', bc_limit: 'A group keeps {max} scheduled messages at most; this one has {n}.',
    be_title: 'Bulk edit', be_desc: '{n} selected: {list}', be_state: 'Status', be_yes: 'Yes', be_no: 'No',
    be_result_changed: '{n} changed', be_result_unchanged: '{n} already had this setting', be_result_failed: 'Message {n}: {reason}',
    copy_title: 'Copy to other chats', copy_desc: 'Copy the {n} selected to other groups or channels you run; the copies start switched off.',
    copy_search: 'Search groups…', copy_all: 'All', copy_none: 'None', copy_tags: 'By tag', copy_empty: 'No other group to copy to.',
    copy_count: '{groups} groups chosen, {total} to create', copy_go: 'Copy to {n} groups', copy_confirm: 'Copy {posts} to {groups} groups, {total} in all?',
    copy_limit: 'At most {groups} groups and {copies} copies at once.', copy_ok: '{group}: {n} created', copy_pin_off: ' (the bot cannot pin there; pinning is off)', copy_fail: '{group}: {reason}',
    copy_open: 'Open', copy_results: 'Copied', kind_channel: 'Channel', kind_group: 'Group',
    lot_settings: 'Lottery settings', lot_all: 'Lotteries created', lot_active: 'Under way', lot_drawn: 'Drawn', lot_cancelled: 'Cancelled',
    lot_pick_type: 'Lottery type', lot_pick_type_desc: 'Choose the type first; its page then asks only for what it needs.', lot_create: 'Create draft',
    st_draft: 'Draft', st_active: 'Under way', st_open: 'Open', st_drawing: 'Drawing', st_drawn: 'Drawn', st_cancelled: 'Cancelled', st_unknown: 'Unknown',
    lot_entries_n: '{n} entries', lot_manual: 'Manual or by entry count', lot_no_deadline: 'No deadline set yet',
    lot_fields: 'The lottery', lot_conditions: 'Who may enter', lot_preview: 'Announcement', lot_preview_help: 'What the group sees once it is published; the entry button comes with it.',
    lot_closes_help: 'In your time zone ({zone}); required for ranked types, otherwise empty means manual or by entry count.', lot_clear_time: 'Clear time',
    lot_prizes_help: 'One per line; first place gets the first, and so on.', lot_chats_help: 'One group/channel ID or @username per line, 20 at most. The bot must administer it to check members; one it cannot check is not saved.',
    lot_publish: 'Publish', lot_draw: 'Draw now', lot_cancel: 'Cancel', lot_cancel_refund: 'Cancel and refund points', lot_remove: 'Delete',
    lot_publish_title: 'Publish this lottery?', lot_publish_text: 'The announcement goes to the group and entries open; its conditions are then locked.',
    lot_publish_text_talk: 'Messages in the group count from now; the top talkers win at the deadline.',
    lot_publish_text_invite: 'Successful invites count from now; the top inviters win at the deadline. The group\'s invite links are turned on.',
    lot_draw_title: 'Draw now?', lot_draw_text: 'Entries close and winners are drawn; the results go to the group.', lot_draw_text_ranked: 'It ends now and ranks by the counts so far; the results go to the group.',
    lot_cancel_title: 'Cancel this lottery?', lot_cancel_text: 'Nobody wins; charged entry points are refunded once.', lot_cancel_text_ranked: 'Nobody wins.',
    lot_remove_title: 'Delete this finished lottery?', lot_remove_text: 'It leaves the list; the results stay on record.',
    lot_draft_remove_title: 'Delete this draft?', lot_draft_remove_text: 'The draft is archived and leaves the list.',
    lot_published_done: 'Published; the announcement appears in the group within seconds.', lot_drawn_done: 'Drawn; the results appear in the group within seconds.', lot_cancelled_done: 'Cancelled; the notice appears in the group within seconds.',
    lot_status: 'Status', lot_standings: 'Standing so far', lot_standings_talk: 'Standing so far (messages)', lot_standings_invite: 'Standing so far (invites)', lot_no_standings: 'Nobody yet.',
    lot_winners: 'Winners', lot_no_winners: 'No winners.', lot_deadline: 'Ends', lot_draw_at: 'Draw time', lot_count_unit_talk: '{n} messages', lot_count_unit_invite: '{n} people',
    lot_locked: 'A published lottery can no longer be edited.',
    mat_hint: 'Type @{bot} and a search word in any chat', mat_video_note: 'A round video sends only its text from @ search results.',
    settings: 'Settings', kw_settings: 'Reply settings',
  },
};

// Settings used when /layout.json has no section for this page yet.
const zh = (tw, cn, en) => ({ 'zh-TW': tw, 'zh-CN': cn, en });
const FALLBACK = {
  'keywords-settings': {
    toggle: { module: 'kwreply', field: 'enabled' },
    sections: [{
      title: zh('回覆設定', '回复设置', 'Reply settings'),
      rows: [
        { module: 'kwreply', field: 'delete_after', control: 'duration', presets: [0, 60, 300, 600], units: ['s', 'm', 'h'], zero_label: zh('不刪除', '不删除', 'Keep'), label: zh('回覆自動刪除', '回复自动删除', 'Delete the reply after') },
        { module: 'kwreply', field: 'delete_previous', label: zh('刪除上一則回覆', '删除上一条回复', 'Delete the previous reply'), help: zh('任何一則關鍵詞回覆發出後，刪掉上一則（全群共用）。', '任何一条关键词回复发出后，删掉上一条（全群共用）。', 'Each keyword reply deletes the one before (any keyword).') },
      ],
    }],
  },
  'announcements-settings': null,
  'lottery-settings': {
    sections: [
      {
        title: zh('公告與通知', '公告与通知', 'Announcements & notices'),
        rows: [
          { module: 'lottery', field: 'pin_lottery' },
          { module: 'lottery', field: 'pin_result' },
          { module: 'lottery', field: 'notify_winners' },
        ],
      },
      {
        title: zh('清理', '清理', 'Clean-up'),
        rows: [
          { module: 'lottery', field: 'delete_entry', control: 'duration', presets: [0, 60, 300, 600], units: ['s', 'm', 'h'], zero_label: zh('不刪除', '不删除', 'Keep') },
          { module: 'lottery', field: 'status_delete_after', control: 'duration', presets: [0, 60, 300, 600], units: ['s', 'm', 'h'], zero_label: zh('不刪除', '不删除', 'Keep') },
        ],
      },
      {
        title: zh('推播到頻道', '推送到频道', 'Push to a channel'),
        rows: [
          { module: 'lottery', field: 'push_chat' },
          { module: 'lottery', field: 'push_enabled' },
          { module: 'lottery', field: 'group_link' },
        ],
      },
    ],
  },
};

const VARIABLES = [
  { token: '{AT}', label: zh('@ 發訊息的人', '@ 发消息的人', '@ the sender') },
  { token: '{MENTION}', label: zh('發訊息的人的名字（可點）', '发消息的人的名字（可点）', 'The sender\'s name, linked') },
  { token: '{NAME}', label: zh('發訊息的人的名字', '发消息的人的名字', 'The sender\'s name') },
  { token: '{USER}', label: zh('發訊息的人的名（不含姓）', '发消息的人的名（不含姓）', 'The sender\'s first name') },
  { token: '{USERNAME}', label: zh('發訊息的人的使用者名稱', '发消息的人的用户名', 'The sender\'s username') },
  { token: '{ID}', label: zh('發訊息的人的 ID', '发消息的人的 ID', 'The sender\'s ID') },
  { token: '{GROUPNAME}', label: zh('群名', '群名', 'The group\'s name') },
];
const INTERVALS = [600, 1800, 3600, 7200, 10800, 21600, 43200, 86400];
const DELAYS = [0, 60, 300, 600, 1800, 3600, 10800, 21600, 43200, 86400];
const SEPARATOR = /^[\s]*[-—–=－＝]{3,}[\s]*$/;

export default {
  pages: {
    keywords: { render: (ctx) => listPage(ctx, 'kw') },
    announcements: { render: (ctx) => listPage(ctx, 'ann') },
    lottery: { render: (ctx) => lotteryPage(ctx) },
    materials: { render: (ctx) => listPage(ctx, 'mat') },
  },
};

// ------------------------------------------------------------------ basics ---
function base(ctx, kind) {
  return kind === 'mat' ? '/api/p/content/materials' : '/api/g/' + encodeURIComponent(ctx.chat) + '/content';
}
function listUrl(ctx, kind) { return kind === 'mat' ? base(ctx, kind) : base(ctx, kind) + '/list/' + kind; }
function newUrl(ctx, kind) { return kind === 'mat' ? base(ctx, kind) : base(ctx, kind) + '/new/' + kind; }
function itemUrl(ctx, kind, id) { return (kind === 'mat' ? base(ctx, kind) : base(ctx, kind) + '/item') + '/' + encodeURIComponent(id); }
function botName(ctx) { return (ctx.me && ctx.me.bot && ctx.me.bot.username) || 'bot'; }
function texts(ctx) {
  const T = ctx.ui.translator(TEXTS);
  return (key, vars) => T(key, Object.assign({ bot: botName(ctx) }, vars || {}));
}
/** A click's own request id, kept while it is retried after a dropped connection. */
function clickId(ctx) {
  let id = null;
  return {
    get() { if (!id) id = ctx.api.requestId(); return id; },
    settle(error) { if (!error || error.code !== 'network') id = null; },
  };
}
const nameOf = (T, record) => {
  const title = String(record.title || '').trim();
  if (title) return title;
  if (record.number) return T(record.kind === 'ann' ? 'post_n' : 'reply_n', { n: record.number });
  return T('unnamed');
};
function hasContent(record) {
  const c = record.content || {};
  return { text: !!String(c.text || '').trim(), media: !!c.media, buttons: (c.buttons || []).some((r) => r && r.length) };
}
function contentBadges(ctx, T, record) {
  const { ui, el } = ctx;
  const has = hasContent(record);
  const box = el('span', { class: 'ct-badges' });
  if (has.text) box.append(el('span', { class: 'ct-badge', title: T('has_text') }, ui.icon('message', 'icon-xs')));
  if (has.media) box.append(el('span', { class: 'ct-badge', title: T('has_media') }, ui.icon('image', 'icon-xs')));
  if (has.buttons) box.append(el('span', { class: 'ct-badge', title: T('has_buttons') }, ui.icon('buttons', 'icon-xs')));
  if (!box.children.length) box.append(el('span', { class: 'muted', text: T('nothing') }));
  return box;
}
function pad(n) { return String(n).padStart(2, '0'); }
function zoneParts(ctx, epoch) {
  const zone = (ctx.me && ctx.me.timezone) || undefined;
  try {
    const parts = new Intl.DateTimeFormat('en-CA', { timeZone: zone, year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false }).formatToParts(new Date(epoch * 1000));
    const get = (type) => (parts.find((p) => p.type === type) || {}).value || '';
    return { date: get('year') + '-' + get('month') + '-' + get('day'), time: (get('hour') === '24' ? '00' : get('hour')) + ':' + get('minute') };
  } catch (_) { return { date: '', time: '' }; }
}
function viewerZone(ctx) { return (ctx.me && ctx.me.timezone) || 'UTC'; }
function errorText(ctx, error) { return (error && error.message) || ctx.t('err_failed'); }

/**
 * One record's changes, one request at a time: each carries the revision the
 * one before left; the answer's record replaces the one held. A record changed
 * elsewhere meanwhile is fetched again (and said so) instead of overwritten.
 */
function recordStore(ctx, kind, record, T) {
  let current = record;
  let chain = Promise.resolve();
  const listeners = new Set();
  const opts = { quiet: true, allowStale: true };
  const self = {
    get: () => current,
    set(next) { current = next; for (const fn of Array.from(listeners)) fn(current); },
    on(fn) { listeners.add(fn); return () => listeners.delete(fn); },
    url: (tail) => itemUrl(ctx, kind, current.id) + (tail ? '/' + tail : ''),
    field(field, value) {
      return run(() => ctx.api.post(self.url('field'), { revision: current.revision, field, value, request: ctx.api.requestId() }, opts));
    },
    action(action, request, value) {
      return run(() => ctx.api.post(self.url('action'), { revision: current.revision, action, value, request }, opts));
    },
    async reload() {
      const fresh = await ctx.api.get(self.url(), { quiet: true });
      self.reloaded = true;
      self.set(fresh);
      return fresh;
    },
    gone: false,
    /** The record held was fetched again (not this page's own change). */
    reloaded: false,
  };
  function run(send) {
    const next = chain.then(async () => {
      try {
        const data = await send();
        if (data && data.record) self.set(data.record);
        else if (data && data.record === null) { self.gone = true; self.set(Object.assign({}, current, { state: 'archived' })); }
        return data;
      } catch (error) {
        if (error && error.code === 'stale') {
          try { await self.reload(); ctx.ui.toast(T('stale_reloaded'), { tone: 'warn' }); } catch (_) { /* shown below */ }
        }
        throw error;
      }
    });
    chain = next.catch(() => {});
    return next;
  }
  return self;
}

/** A settings row in a drawer card: label, help, control; errors under it. */
function row(ctx, { label, help, control, wide, inline }) {
  return ctx.ui.field({ label, help, control, wide, inline });
}
/** Save `value` for `field` through `store`, the row showing its progress. */
async function saveField(ctx, store, fieldUi, field, value) {
  fieldUi.setError(null);
  fieldUi.setSaving(true);
  try {
    await store.field(field, value);
    fieldUi.setSaved();
    return true;
  } catch (error) {
    if (error.status !== 401) fieldUi.setError(errorText(ctx, error));
    return false;
  } finally {
    fieldUi.setSaving(false);
  }
}

// ---------------------------------------------------------------- settings ---
async function embedSettings(ctx, code, mount, opts = {}) {
  const def = (ctx.layout && ctx.layout.pages && ctx.layout.pages[code]) || FALLBACK[code];
  if (!def) return null;
  const holder = ctx.el('div', { class: 'ct-settings' });
  mount.append(holder);
  try {
    return { def, view: await renderSections(ctx, def, holder, { toggle: opts.toggle !== false }) };
  } catch (error) {
    if (error && error.status === 401) throw error;
    holder.append(ctx.ui.callout({ tone: 'warn', text: errorText(ctx, error) }));
    return { def, view: null };
  }
}
function defHas(def, module) {
  if (!def || !Array.isArray(def.sections)) return false;
  return def.sections.some((s) => (s.rows || []).some((r) => r.module === module)) || (def.toggle && def.toggle.module === module);
}

// --------------------------------------------------------------- the lists ---
async function listPage(ctx, kind) {
  const { ui, el } = ctx;
  const T = texts(ctx);
  const channel = !!(ctx.group && ctx.group.kind === 'channel');
  if (kind !== 'mat' && !ctx.chat) { ctx.route('/p/groups'); return; }
  ctx.setDescription(kind === 'kw' ? T(channel ? 'kw_desc_channel' : 'kw_desc') : T(kind + '_desc'));
  const page = el('div', { class: 'ct-page' });
  ctx.mount.append(page);
  let embedded = null;
  if (kind === 'kw' && !channel) embedded = await embedSettings(ctx, 'keywords-settings', page);
  if (kind === 'ann') embedded = await embedSettings(ctx, 'announcements-settings', page);
  if (!ctx.alive()) return;
  if (kind === 'mat') page.append(ui.callout({ tone: 'info', icon: 'at', title: T('mat_hint'), text: T('mat_video_note') }));

  const state = { records: [], q: '', data: null };
  const batchCard = kind === 'ann' && !defHas(embedded && embedded.def, 'postbatch') ? el('div') : null;
  // 批量工具 is on: as the embedded settings hold it now, else as listed.
  const batchOn = () => {
    const held = embedded && embedded.view && embedded.view.modules && embedded.view.modules.get('postbatch');
    if (held && held.value) return !!held.value.enabled;
    return !!(state.data && state.data.batch);
  };
  if (batchCard) page.append(batchCard);
  const listHolder = el('div');
  page.append(listHolder);
  listHolder.append(ui.skeleton({ kind: 'rows', count: 4 }));

  const search = ui.text({ placeholder: T('search_' + kind), icon: 'search', onInput: (v) => { state.q = v.trim().toLowerCase(); draw(); } });
  const addBtn = ui.button({ label: T(kind + '_new'), icon: 'plus', kind: 'primary', onClick: () => create() });
  const count = el('span', { class: 'ct-count num' });
  const extra = [];
  if (kind === 'kw') extra.push(ui.button({ label: T('export'), icon: 'download', kind: 'ghost', size: 'sm', onClick: () => exportCsv(ctx, T, state.records) }));
  let bulkBtn = null;
  if (kind === 'ann') {
    bulkBtn = ui.button({ label: T('batch_create'), icon: 'copy', kind: 'secondary', onClick: () => withBatch(() => batchCreateDrawer(ctx, T, state, () => load())) });
    extra.push(bulkBtn);
  }
  const toolbar = el('div', { class: 'ct-toolbar' }, search.el, count, el('span', { class: 'ct-spacer' }), extra, addBtn);
  const creating = clickId(ctx);

  const columns = [];
  if (kind === 'kw' || kind === 'ann') columns.push({ key: 'number', label: T('col_no'), align: 'num', width: '56px', sortable: true });
  columns.push({ key: 'title', label: T('col_name'), sortable: true, sort: (r) => nameOf(T, r), render: (r) => nameCell(ctx, T, r) });
  if (kind === 'kw') columns.push({ key: 'exact', label: T('col_match'), render: (r) => ui.pill(r.exact ? T('exact') : T('contains'), { tone: 'outline' }) });
  if (kind === 'ann') columns.push({ key: 'next', label: T('col_next'), sortable: true, sort: (r) => (r.post && r.post.next_run) || 0, render: (r) => nextCell(ctx, T, r) });
  columns.push({ key: 'content', label: T('col_content'), render: (r) => contentBadges(ctx, T, r) });
  columns.push({ key: 'state', label: T('col_state'), align: 'center', width: '88px', sortable: true, sort: (r) => (r.state === 'active' ? 1 : 0), render: (r) => stateSwitch(r) });

  const batch = [
    { label: T('turn_on'), icon: 'toggle', onClick: (keys) => setMany(keys, true) },
    { label: T('turn_off'), icon: 'eye-off', onClick: (keys) => setMany(keys, false) },
  ];
  if (kind === 'ann') {
    batch.push({ label: T('batch_edit'), icon: 'sliders', onClick: (keys) => withBatch(() => batchEditDrawer(ctx, T, state, keys, () => load())) });
    batch.push({ label: T('batch_copy'), icon: 'copy', onClick: (keys) => withBatch(() => copyDrawer(ctx, T, state, keys)) });
  }
  batch.push({ label: T('delete'), icon: 'trash', tone: 'danger', onClick: (keys) => removeMany(keys) });

  const table = ui.table({
    columns, rows: [], rowKey: 'id', pageSize: 25, selectable: true, batch, toolbar,
    empty: { icon: kind === 'ann' ? 'clock' : kind === 'mat' ? 'folder' : 'message', title: T(kind + '_empty'), text: T(kind + '_empty_text'), action: { label: T(kind + '_new'), icon: 'plus', onClick: () => create() } },
    onRowClick: (r) => open(r),
  });

  function nameCell(ctx2, T2, r) {
    const parts = [el('strong', { class: 'ct-name', text: nameOf(T2, r) })];
    if (kind === 'kw' || kind === 'mat') {
      const words = r.keywords || [];
      if (words.length) parts.push(el('span', { class: 'ct-words' }, words.slice(0, 6).map((w) => el('span', { class: 'ct-word', text: w })), words.length > 6 ? el('span', { class: 'muted', text: '+' + (words.length - 6) }) : null));
    }
    if (kind === 'ann' && r.post) parts.push(el('span', { class: 'ct-sub', text: r.post.frequency || '' }));
    return el('div', { class: 'ct-cell' }, parts);
  }
  function nextCell(ctx2, T2, r) {
    const next = r.post && r.post.next_run;
    if (!next) return el('span', { class: 'muted', text: '—' });
    return el('span', { class: 'num' + (r.state === 'active' ? '' : ' muted'), text: ui.fmt.time(next), title: ui.fmt.date(next) });
  }
  function stateSwitch(r) {
    const sw = ui.switch({ checked: r.state === 'active', label: T('col_state'), onChange: async (on) => {
      sw.setBusy(true);
      try {
        const data = await ctx.api.post(itemUrl(ctx, kind, r.id) + '/action', { revision: r.revision, action: on ? 'on' : 'off', request: ctx.api.requestId() }, { quiet: true, allowStale: true });
        replace(data.record);
      } catch (error) {
        sw.set(!on);
        if (error.status !== 401) ui.toast(T('switch_failed', { reason: errorText(ctx, error) }), { tone: 'error' });
        if (error.code === 'stale') load();
      } finally { sw.setBusy(false); }
    } });
    return sw.el;
  }
  function filtered() {
    if (!state.q) return state.records;
    return state.records.filter((r) => {
      const hay = [nameOf(T, r), (r.keywords || []).join(' '), (r.content && r.content.text) || '', (r.post && r.post.frequency) || ''].join(' ').toLowerCase();
      return hay.includes(state.q);
    });
  }
  function draw() {
    const rows = filtered();
    table.setRows(rows);
    count.textContent = kind === 'ann' && state.data ? state.records.length + ' / ' + state.data.max : String(state.records.length || '');
  }
  function replace(record) {
    if (!record) return;
    const i = state.records.findIndex((x) => x.id === record.id);
    if (record.state === 'archived') { if (i >= 0) state.records.splice(i, 1); }
    else if (i >= 0) state.records[i] = Object.assign({}, state.records[i], record);
    else state.records.push(record);
    draw();
  }
  async function load() {
    const data = await ctx.api.get(listUrl(ctx, kind), { quiet: true });
    if (!ctx.alive()) return;
    state.data = data;
    state.records = data.items || [];
    if (batchCard) drawBatchCard();
    draw();
  }
  function drawBatchCard() {
    batchCard.textContent = '';
    const on = !!(state.data && state.data.batch);
    const sw = ui.switch({ checked: on, label: T('batch_tools'), onChange: async (v) => {
      sw.setBusy(true);
      try { await ctx.api.post(base(ctx, kind) + '/batch/switch', { on: v }, { quiet: true }); state.data.batch = v; }
      catch (error) { sw.set(!v); if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error' }); }
      finally { sw.setBusy(false); }
    } });
    const f = row(ctx, { label: T('batch_tools'), help: T('batch_tools_help'), control: sw, inline: true });
    batchCard.append(ui.card({ body: f.el }));
  }
  async function withBatch(fn) {
    if (batchOn()) return fn();
    const ok = await ui.confirm({ title: T('batch_off_title'), text: T('batch_off_text'), confirm: T('batch_enable') });
    if (!ok) return null;
    try {
      await ctx.api.post(base(ctx, kind) + '/batch/switch', { on: true }, { quiet: true });
      state.data.batch = true;
      if (batchCard) drawBatchCard();
      if (embedded && embedded.view) await embedded.view.reload().catch(() => {});
      ui.toast(T('batch_enabled'), { tone: 'ok' });
    } catch (error) { if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error' }); return null; }
    return fn();
  }
  async function create() {
    addBtn.disabled = true;
    try {
      const data = await ctx.api.post(newUrl(ctx, kind), { request: creating.get() }, { quiet: true });
      creating.settle(null);
      replace(data.record);
      open(data.record);
    } catch (error) {
      creating.settle(error);
      if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error' });
    } finally { addBtn.disabled = false; }
  }
  async function setMany(keys, on) {
    let done = 0;
    const failed = [];
    for (const id of keys) {
      const r = state.records.find((x) => x.id === id);
      if (!r || (r.state === 'active') === on) continue;
      try {
        const data = await ctx.api.post(itemUrl(ctx, kind, id) + '/action', { revision: r.revision, action: on ? 'on' : 'off', request: ctx.api.requestId() }, { quiet: true, allowStale: true });
        replace(data.record);
        done += 1;
      } catch (error) {
        if (error.status === 401) return;
        failed.push(nameOf(T, r) + '：' + errorText(ctx, error));
      }
    }
    ui.toast(T(on ? 'batch_on_done' : 'batch_off_done', { n: done }), { tone: 'ok' });
    if (failed.length) ui.toast(T('batch_some_failed', { n: failed.length, reason: failed.slice(0, 3).join('；') }), { tone: 'warn', duration: 9000 });
    table.clearSelection();
  }
  async function removeMany(keys) {
    const ok = await ui.confirm({ title: T('delete_title', { n: keys.length }), text: T('delete_text'), confirm: T('delete'), tone: 'danger' });
    if (!ok) return;
    if (kind === 'ann' && batchOn()) {
      try {
        const data = await ctx.api.post(base(ctx, kind) + '/batch/delete', { ids: keys, request: ctx.api.requestId() }, { quiet: true });
        ui.toast(T('deleted_n', { n: data.deleted }), { tone: 'ok' });
        if (data.failed && data.failed.length) ui.toast(data.failed.map((f) => T('be_result_failed', { n: f.number, reason: f.message })).join('\n'), { tone: 'warn', duration: 9000 });
      } catch (error) { if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error' }); }
      table.clearSelection();
      await load();
      return;
    }
    let done = 0;
    const failed = [];
    for (const id of keys) {
      const r = state.records.find((x) => x.id === id);
      if (!r) continue;
      try {
        await ctx.api.post(itemUrl(ctx, kind, id) + '/action', { revision: r.revision, action: 'archive', request: ctx.api.requestId() }, { quiet: true, allowStale: true });
        done += 1;
      } catch (error) {
        if (error.status === 401) return;
        failed.push(nameOf(T, r) + '：' + errorText(ctx, error));
      }
    }
    ui.toast(T('deleted_n', { n: done }), { tone: 'ok' });
    if (failed.length) ui.toast(T('batch_some_failed', { n: failed.length, reason: failed.slice(0, 3).join('；') }), { tone: 'warn', duration: 9000 });
    table.clearSelection();
    await load();
  }
  function open(record) {
    editorDrawer(ctx, T, kind, record, {
      onChange: (r) => replace(r),
      batch: batchOn,
      copy: (id) => withBatch(() => copyDrawer(ctx, T, state, [id])),
    });
  }

  try { await load(); } catch (error) { if (error.status === 401 || !ctx.alive()) return; listHolder.textContent = ''; listHolder.append(ui.callout({ tone: 'danger', text: errorText(ctx, error), action: { label: ctx.t('retry'), onClick: () => ctx.reload() } })); return; }
  if (!ctx.alive()) return;
  listHolder.textContent = '';
  listHolder.append(ui.card({ title: T(kind + '_list'), body: table.el, className: 'ct-list-card' }));
  draw();
  // A record named in the address (…?open=<id>) opens at once.
  const wanted = ctx.query.get('open');
  if (wanted) { const r = state.records.find((x) => x.id === wanted); if (r) open(r); }
}

function exportCsv(ctx, T, records) {
  const quote = (v) => '"' + String(v ?? '').replace(/"/g, '""') + '"';
  const lines = [[T('col_no'), T('col_name'), T('col_keywords'), T('col_match'), T('col_state'), T('has_text')].map(quote).join(',')];
  for (const r of records) {
    lines.push([r.number || '', r.title || '', (r.keywords || []).join(' / '), r.exact ? T('exact') : T('contains'), r.state === 'active' ? T('on') : T('off'), (r.content && r.content.text) || ''].map(quote).join(','));
  }
  const blob = new Blob(['﻿' + lines.join('\r\n')], { type: 'text/csv;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = ctx.el('a', { href: url, download: 'keywords-' + (ctx.chat || 'me') + '.csv' });
  document.body.append(a);
  a.click();
  setTimeout(() => { a.remove(); URL.revokeObjectURL(url); }, 0);
}

// ----------------------------------------------------- one record's drawer ---
function editorDrawer(ctx, T, kind, record, hooks = {}) {
  const { ui, el } = ctx;
  const store = recordStore(ctx, kind, record, T);
  const dirty = new Set();
  const body = el('div', { class: 'ct-editor' });
  const syncs = [];
  const panel = ui.drawer({
    title: nameOf(T, record), wide: true, body,
    beforeClose: async () => {
      if (!dirty.size) return true;
      return ui.confirm({ title: T('unsaved_title'), text: T('unsaved_text'), confirm: T('discard'), tone: 'danger' });
    },
  });
  store.on((r) => {
    panel.setTitle(nameOf(T, r));
    if (hooks.onChange) hooks.onChange(r);
    for (const fn of syncs) fn(r);
  });
  const markDirty = (key, on) => { if (on) dirty.add(key); else dirty.delete(key); };

  // ---- basics
  const basics = ui.card({ title: T('section_basic') });
  const nameInput = ui.text({ value: record.title || '', maxlength: 100, placeholder: kind === 'ann' ? '-' : '', onChange: async (v) => {
    if (!(await saveField(ctx, store, nameRow, 'title', v ?? ''))) nameInput.set(store.get().title || '');
  } });
  const nameRow = row(ctx, { label: T('f_name'), help: T(kind === 'ann' ? 'f_name_help_ann' : 'f_name_help_kw'), control: nameInput });
  const stateSw = ui.switch({ checked: record.state === 'active', label: T('f_state'), onChange: async (on) => {
    stateRow.setError(null);
    stateSw.setBusy(true);
    try { await store.action(on ? 'on' : 'off', ctx.api.requestId()); stateRow.setSaved(); }
    catch (error) { stateSw.set(store.get().state === 'active'); if (error.status !== 401) stateRow.setError(errorText(ctx, error)); }
    finally { stateSw.setBusy(false); }
  } });
  const stateRow = row(ctx, { label: T('f_state'), help: T(kind === 'ann' ? 'f_state_help_ann' : kind === 'mat' ? 'f_state_help_mat' : 'f_state_help_kw'), control: stateSw, inline: true });
  basics.body.append(nameRow.el, stateRow.el);
  syncs.push((r) => { if (document.activeElement !== nameInput.input) nameInput.set(r.title || ''); stateSw.set(r.state === 'active'); });
  body.append(basics);

  // ---- keywords and matching
  if (kind === 'kw' || kind === 'mat') {
    const words = ui.card({ title: kind === 'kw' ? T('section_reply') : null });
    let savedWords = (record.keywords || []).slice();
    const lines = ui.lines({ value: savedWords, maxItems: 50, onChange: () => wordsDirty() });
    const wordsRow = row(ctx, { label: T(kind === 'kw' ? 'f_keywords' : 'f_words'), help: T(kind === 'kw' ? 'f_keywords_help' : 'f_words_help'), control: lines, wide: true });
    const revert = ui.button({ label: T('revert'), kind: 'ghost', size: 'sm', onClick: () => { lines.set(savedWords); wordsRow.setError(null); wordsDirty(); } });
    const save = ui.button({ label: T('save'), kind: 'primary', size: 'sm', onClick: async () => {
      const ok = await ui.busy(save, saveField(ctx, store, wordsRow, 'keywords', lines.get()));
      if (ok) { savedWords = (store.get().keywords || []).slice(); lines.set(savedWords); }
      wordsDirty();
    } });
    function wordsDirty() {
      const changed = JSON.stringify(lines.get()) !== JSON.stringify(savedWords);
      wordsRow.setActions(changed ? [revert, save] : null);
      markDirty('keywords', changed);
    }
    words.body.append(wordsRow.el);
    syncs.push((r) => { if (!dirty.has('keywords')) { savedWords = (r.keywords || []).slice(); lines.set(savedWords); } });
    if (kind === 'kw') {
      const match = ui.segmented({ options: [{ value: true, label: T('exact') }, { value: false, label: T('contains') }], value: !!record.exact, label: T('f_match'), onChange: async (v) => { if (!(await saveField(ctx, store, matchRow, 'exact', v))) match.set(!!store.get().exact); } });
      const matchRow = row(ctx, { label: T('f_match'), help: T('f_match_help'), control: match });
      const caseSw = ui.switch({ checked: !!record.case_sensitive, label: T('f_case'), onChange: async (v) => { if (!(await saveField(ctx, store, caseRow, 'case_sensitive', v))) caseSw.set(!!store.get().case_sensitive); } });
      const caseRow = row(ctx, { label: T('f_case'), help: T('f_case_help'), control: caseSw, inline: true });
      words.body.append(matchRow.el, caseRow.el);
      syncs.push((r) => { match.set(!!r.exact); caseSw.set(!!r.case_sensitive); });
    }
    body.append(words);
  }

  // ---- the message
  const msgCard = ui.card();
  const message = messageEditor(ctx, T, store, {
    label: T(kind === 'ann' ? 'f_content_ann' : kind === 'mat' ? 'f_content_mat' : 'f_content'),
    help: T(kind === 'ann' ? 'f_content_help_ann' : 'f_content_help'),
    variables: kind === 'kw' ? VARIABLES : [],
    sample: kind === 'kw' ? sampleValues(ctx) : {},
    onDirty: (on) => markDirty('message', on),
  });
  msgCard.body.append(message.el);
  syncs.push((r) => message.sync(r));
  body.append(msgCard);

  // ---- a scheduled post's timing
  if (kind === 'ann') {
    const timing = postTiming(ctx, T, store, { onDirty: markDirty });
    body.append(timing.time, timing.send);
    syncs.push((r) => timing.sync(r));
  }

  // ---- footer
  const preview = clickId(ctx);
  const previewBtn = ui.button({ label: T('preview_tg'), icon: 'send', kind: 'ghost', onClick: async () => {
    try {
      await ui.busy(previewBtn, ctx.api.post(store.url('preview'), { request: preview.get() }, { quiet: true }));
      preview.settle(null);
      ui.toast(T('preview_sent'), { tone: 'ok' });
    } catch (error) { preview.settle(error); if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error' }); }
  } });
  const removeBtn = ui.button({ label: T('delete'), icon: 'trash', kind: 'danger-ghost', onClick: async () => {
    const ok = await ui.confirm({ title: T('delete_one_title', { name: nameOf(T, store.get()) }), text: T('delete_one_text'), confirm: T('delete'), tone: 'danger' });
    if (!ok) return;
    try {
      await ui.busy(removeBtn, store.action('archive', ctx.api.requestId()));
      ui.toast(T('deleted'), { tone: 'ok' });
      dirty.clear();
      panel.close(true);
    } catch (error) { if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error' }); }
  } });
  const foot = [removeBtn, el('span', { class: 'ct-spacer' })];
  if (kind === 'ann') {
    const now = clickId(ctx);
    const sendBtn = ui.button({ label: T('send_now'), icon: 'send', kind: 'secondary', onClick: async () => {
      const ok = await ui.confirm({ title: T('send_now_title'), text: T('send_now_text'), confirm: T('send_now') });
      if (!ok) return;
      try {
        await ui.busy(sendBtn, store.action('send_now', now.get()));
        now.settle(null);
        ui.toast(T('send_now_done'), { tone: 'ok' });
      } catch (error) { now.settle(error); if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error' }); }
    } });
    if (hooks.copy && ctx.chat) foot.push(ui.button({ label: T('copy_one'), icon: 'copy', kind: 'ghost', onClick: () => hooks.copy(store.get().id) }));
    foot.push(previewBtn, sendBtn);
  } else {
    foot.push(previewBtn);
  }
  foot.push(ui.button({ label: T('done'), kind: 'primary', onClick: () => panel.close(false) }));
  panel.foot.append(...foot);
  return panel;
}

function sampleValues(ctx) {
  const base = ctx.sample();
  const me = (ctx.me && ctx.me.user) || {};
  return Object.assign({}, base, { '{USER}': base['{NAME}'], '{USERNAME}': me.username || '', '{ID}': String(me.id || '') });
}
function normEntities(list) {
  return (Array.isArray(list) ? list : []).map((e) => { const out = {}; for (const k of Object.keys(e).sort()) out[k] = e[k]; return out; })
    .sort((a, b) => a.offset - b.offset || b.length - a.length || String(a.type).localeCompare(String(b.type)));
}
function wireButtons(rows) {
  return (rows || []).map((r) => r.map((b) => { const out = { text: b.text, url: b.url }; if (b.style) out.style = b.style; if (b.icon_custom_emoji_id) out.icon_custom_emoji_id = b.icon_custom_emoji_id; return out; })).filter((r) => r.length);
}

/**
 * A record's message (text, media, buttons) in the shared editor beside its
 * Telegram preview; saved with one button, part by part, and only the parts
 * changed (an untouched text keeps formats the page cannot make).
 */
function messageEditor(ctx, T, store, { label, help, variables, sample, onDirty }) {
  const { ui, el } = ctx;
  const read = (r) => {
    const c = r.content || {};
    return { text: c.text || '', entities: c.entities || [], html: !!c.html, media: c.media ? { kind: c.media.kind, url: c.media.url } : null, buttons: c.buttons || [] };
  };
  let saved = read(store.get());
  const comp = ui.message({ value: saved, parts: { text: true, media: true, buttons: true }, variables, sample, onChange: () => check() });
  let baseline = comp.get();
  const f = row(ctx, { label, help, control: comp, wide: true });
  const revert = ui.button({ label: T('revert'), kind: 'ghost', size: 'sm', onClick: () => { comp.set(saved); baseline = comp.get(); f.setError(null); check(); } });
  const save = ui.button({ label: T('save'), kind: 'primary', size: 'sm' });
  function changes() {
    const now = comp.get();
    return {
      now,
      text: now.text !== baseline.text || JSON.stringify(normEntities(now.entities)) !== JSON.stringify(normEntities(baseline.entities)),
      media: now.media ? !!now.media.upload : !!saved.media,
      buttons: JSON.stringify(wireButtons(now.buttons)) !== JSON.stringify(wireButtons(saved.buttons)),
    };
  }
  function check() {
    const c = changes();
    const on = c.text || c.media || c.buttons;
    f.setActions(on ? [revert, save] : null);
    if (onDirty) onDirty(on);
  }
  save.addEventListener('click', async () => {
    f.setError(null);
    const problem = comp.problem();
    if (problem) { f.setError(T({ busy: 'wait_upload', buttons: 'invalid_buttons', length: 'too_long' }[problem])); return; }
    const c = changes();
    const steps = [];
    const textStep = () => store.field('text', { text: c.now.text || '', entities: normEntities(c.now.entities) });
    const mediaStep = () => store.field('media', c.now.media && c.now.media.upload ? { upload: c.now.media.upload } : null);
    // A caption has a shorter limit: shorten the text before adding media,
    // and remove media before lengthening the text.
    if (c.now.media && c.now.media.upload) { if (c.text) steps.push(['text', textStep]); if (c.media) steps.push(['media', mediaStep]); }
    else { if (c.media) steps.push(['media', mediaStep]); if (c.text) steps.push(['text', textStep]); }
    if (c.buttons) steps.push(['buttons', () => store.field('buttons', wireButtons(c.now.buttons))]);
    f.setSaving(true);
    let failed = null;
    const done = new Set();
    await ui.busy(save, (async () => {
      for (const [name, run] of steps) {
        try { await run(); done.add(name); } catch (error) { failed = error; break; }
      }
    })());
    f.setSaving(false);
    const keep = comp.get();
    saved = read(store.get());
    if (failed) {
      if (failed.status !== 401) f.setError(errorText(ctx, failed));
      if (done.has('text')) baseline = { text: keep.text, entities: keep.entities };
      if (done.has('media')) keep.media = saved.media;
      if (done.has('buttons')) keep.buttons = saved.buttons;
      comp.set(keep);
    } else {
      comp.set(saved);
      baseline = comp.get();
      f.setSaved();
    }
    check();
  });
  return {
    el: f.el,
    sync(r) {
      saved = read(r);
      const c = changes();
      if (!(c.text || c.media || c.buttons)) { comp.set(saved); baseline = comp.get(); }
    },
  };
}

// --------------------------------------------------- a scheduled post's time ---
function postTiming(ctx, T, store, { onDirty }) {
  const { ui, el } = ctx;
  const zone = viewerZone(ctx);
  const post = () => store.get().post || {};
  const time = ui.card({ title: T('section_time') });
  const send = ui.card({ title: T('section_send') });

  // Repeat: every so often, weekly, once.
  const kindOf = () => (post().schedule && post().schedule.kind) || 'interval';
  let mode = kindOf();
  const modeSeg = ui.segmented({ options: [{ value: 'interval', label: T('repeat_interval') }, { value: 'weekly', label: T('repeat_weekly') }, { value: 'once', label: T('repeat_once') }], value: mode, label: T('repeat'), onChange: (v) => { mode = v; drawMode(); } });
  const modeRow = row(ctx, { label: T('repeat'), control: modeSeg });
  const every = ui.duration({ value: (post().schedule && post().schedule.seconds) || 3600, min: 60, max: 31536000, presets: INTERVALS, units: ['m', 'h', 'd'], onChange: async (v) => {
    if (!(await saveField(ctx, store, everyRow, 'schedule', { kind: 'interval', seconds: v }))) every.set((post().schedule && post().schedule.seconds) || 3600);
  }, onInvalid: (m) => everyRow.setError(m) });
  const everyRow = row(ctx, { label: T('every'), help: T('every_help'), control: every, wide: true });

  // Weekly: days and a time.
  const days = new Set();
  const dayChips = el('div', { class: 'chips ct-days', role: 'group', 'aria-label': T('weekdays') });
  const dayButtons = [1, 2, 3, 4, 5, 6, 7].map((d) => {
    const b = el('button', { type: 'button', class: 'chip', 'aria-pressed': 'false', text: T('day_' + d) });
    b.addEventListener('click', () => { if (days.has(d)) days.delete(d); else days.add(d); syncDays(); weeklyDirty(); });
    dayChips.append(b);
    return b;
  });
  const syncDays = () => dayButtons.forEach((b, i) => b.setAttribute('aria-pressed', String(days.has(i + 1))));
  const weeklyClock = ui.clock({ value: '09:00', onChange: () => weeklyDirty() });
  const weeklyZone = el('p', { class: 'ct-zone' });
  const weeklySave = ui.button({ label: T('save'), kind: 'primary', size: 'sm', onClick: async () => {
    if (!days.size) { weeklyRow.setError(T('weekly_need_day')); return; }
    const ok = await ui.busy(weeklySave, saveField(ctx, store, weeklyRow, 'schedule', { kind: 'weekly', days: Array.from(days).sort(), time: weeklyClock.get(), timezone: weeklyZoneValue() }));
    if (ok) weeklyDirty();
  } });
  const weeklyRow = row(ctx, { label: T('weekdays'), control: el('div', { class: 'ct-inline' }, dayChips, weeklyClock.el, weeklyZone), wide: true });
  const weeklyZoneValue = () => { const s = post().schedule || {}; return s.kind === 'weekly' && s.timezone ? s.timezone : zone; };
  function weeklyDirty() {
    const s = post().schedule || {};
    const same = s.kind === 'weekly' && JSON.stringify((s.days || []).slice().sort()) === JSON.stringify(Array.from(days).sort()) && s.time === weeklyClock.get();
    weeklyRow.setActions(same ? null : [weeklySave]);
    onDirty('weekly', !same && mode === 'weekly');
  }

  // Once: a date and a time.
  const onceDate = el('input', { class: 'input ct-date', type: 'date', 'aria-label': T('date') });
  const onceClock = ui.clock({ value: '09:00', onChange: () => onceDirty() });
  onceDate.addEventListener('input', () => onceDirty());
  const onceSave = ui.button({ label: T('save'), kind: 'primary', size: 'sm', onClick: async () => {
    if (!onceDate.value || !onceClock.get()) { onceRow.setError(T('once_need')); return; }
    const ok = await ui.busy(onceSave, saveField(ctx, store, onceRow, 'schedule', { kind: 'once', date: onceDate.value, time: onceClock.get() }));
    if (ok) onceDirty();
  } });
  const onceRow = row(ctx, { label: T('date'), help: T('zone_note', { zone }), control: el('div', { class: 'ct-inline' }, onceDate, onceClock.el), wide: true });
  function onceDirty() {
    const s = post().schedule || {};
    const same = s.kind === 'once' && s.date === onceDate.value && s.time === onceClock.get();
    onceRow.setActions(same ? null : [onceSave]);
    onDirty('once', !same && mode === 'once');
  }
  function drawMode() {
    everyRow.el.hidden = mode !== 'interval';
    weeklyRow.el.hidden = mode !== 'weekly';
    onceRow.el.hidden = mode !== 'once';
    weeklyDirty();
    onceDirty();
  }

  // Sending hours.
  const hasWindow = () => !!post().window;
  let windowMode = hasWindow() ? 'some' : 'all';
  const windowSeg = ui.segmented({ options: [{ value: 'all', label: T('window_all') }, { value: 'some', label: T('window_some') }], value: windowMode, label: T('window'), onChange: async (v) => {
    windowMode = v;
    drawWindow();
    if (v === 'all' && hasWindow()) {
      if (!(await saveField(ctx, store, windowRow, 'window', null))) { windowMode = 'some'; windowSeg.set('some'); drawWindow(); }
    }
  } });
  const fromClock = ui.clock({ value: '09:00', onChange: () => windowDirty() });
  const toClock = ui.clock({ value: '22:00', onChange: () => windowDirty() });
  const windowZone = el('p', { class: 'ct-zone' });
  const windowInputs = el('div', { class: 'ct-inline' }, el('span', { class: 'ct-label', text: T('window_from') }), fromClock.el, el('span', { class: 'ct-label', text: T('window_to') }), toClock.el, windowZone);
  const windowSave = ui.button({ label: T('save'), kind: 'primary', size: 'sm', onClick: async () => {
    const w = post().window;
    const ok = await ui.busy(windowSave, saveField(ctx, store, windowRow, 'window', { start: fromClock.get(), end: toClock.get(), timezone: w && w.timezone ? w.timezone : zone }));
    if (ok) windowDirty();
  } });
  const windowRow = row(ctx, { label: T('window'), help: T('window_help'), control: el('div', { class: 'ct-stack' }, windowSeg.el, windowInputs), wide: true });
  function windowDirty() {
    const w = post().window;
    const same = windowMode === 'all' || (w && w.start === fromClock.get() && w.end === toClock.get());
    windowRow.setActions(same ? null : [windowSave]);
    onDirty('window', !same);
  }
  function drawWindow() { windowInputs.hidden = windowMode !== 'some'; windowDirty(); }

  // Start and end dates.
  const dateRow = (key) => {
    const input = el('input', { class: 'input ct-date', type: 'date', 'aria-label': T(key === 'starts_at' ? 'starts' : 'ends') });
    const clear = ui.button({ label: T('clear'), kind: 'ghost', size: 'sm' });
    const f = row(ctx, { label: T(key === 'starts_at' ? 'starts' : 'ends'), help: T(key === 'starts_at' ? 'starts_help' : 'ends_help'), control: el('div', { class: 'ct-inline' }, input, clear) });
    const current = () => post()[key === 'starts_at' ? 'starts_day' : 'ends_day'] || '';
    input.addEventListener('change', async () => {
      if (input.value === current()) return;
      if (!(await saveField(ctx, store, f, key, input.value || null))) input.value = current();
    });
    clear.addEventListener('click', async () => {
      if (!current()) { input.value = ''; return; }
      if (await saveField(ctx, store, f, key, null)) input.value = '';
    });
    return { f, sync() { input.value = current(); clear.hidden = !current(); } };
  };
  const starts = dateRow('starts_at');
  const ends = dateRow('ends_at');
  const nextEl = el('p', { class: 'ct-next num' });
  const nextRow = row(ctx, { label: T('next_run'), control: nextEl });
  time.body.append(modeRow.el, everyRow.el, weeklyRow.el, onceRow.el, windowRow.el, starts.f.el, ends.f.el, nextRow.el);

  // Sending: delete the previous, its delay, pin.
  const prevSw = ui.switch({ checked: !!post().delete_previous, label: T('delete_previous'), onChange: async (v) => { if (!(await saveField(ctx, store, prevRow, 'delete_previous', v))) prevSw.set(!!post().delete_previous); } });
  const prevRow = row(ctx, { label: T('delete_previous'), help: T('delete_previous_help'), control: prevSw, inline: true });
  const delay = ui.duration({ value: post().delete_previous_delay || 0, min: 0, max: 86400, presets: DELAYS, zeroLabel: { 'zh-TW': TEXTS['zh-TW'].delay_zero, 'zh-CN': TEXTS['zh-CN'].delay_zero, en: TEXTS.en.delay_zero }, units: ['m', 'h'], onChange: async (v) => {
    if (!(await saveField(ctx, store, delayRow, 'delete_previous_delay', v))) delay.set(post().delete_previous_delay || 0);
  }, onInvalid: (m) => delayRow.setError(m) });
  const delayRow = row(ctx, { label: T('delay'), help: T('delay_help'), control: delay, wide: true });
  const pinSw = ui.switch({ checked: !!post().pin, label: T('pin'), onChange: async (v) => { if (!(await saveField(ctx, store, pinRow, 'pin', v))) pinSw.set(!!post().pin); } });
  const pinRow = row(ctx, { label: T('pin'), help: T('pin_help'), control: pinSw, inline: true });
  send.body.append(prevRow.el, delayRow.el, pinRow.el);

  function sync() {
    const p = post();
    const s = p.schedule || {};
    if (s.kind === 'interval') every.set(s.seconds || 3600);
    if (s.kind === 'weekly') {
      days.clear();
      for (const d of s.days || []) days.add(Number(d));
      syncDays();
      weeklyClock.set(s.time || '09:00');
      weeklyZone.textContent = s.timezone && s.timezone !== zone ? T('zone_note', { zone: s.timezone }) : '';
    } else { weeklyZone.textContent = ''; }
    if (s.kind === 'once') { onceDate.value = s.date || ''; onceClock.set(s.time || '09:00'); }
    if (p.window) {
      fromClock.set(p.window.start); toClock.set(p.window.end);
      windowZone.textContent = p.window.timezone && p.window.timezone !== zone ? T('zone_note', { zone: p.window.timezone }) : '';
      windowMode = 'some';
    }
    windowSeg.set(windowMode);
    drawWindow();
    starts.sync();
    ends.sync();
    const record = store.get();
    nextEl.textContent = p.next_run
      ? (record.state === 'active' ? ctx.ui.fmt.date(p.next_run) : T('next_run_off', { at: ctx.ui.fmt.date(p.next_run) }))
      : T('next_run_none');
    if (p.last_run) nextEl.textContent += '　' + T('last_run', { at: ctx.ui.fmt.date(p.last_run) });
    prevSw.set(!!p.delete_previous);
    delayRow.el.hidden = !p.delete_previous;
    delay.set(p.delete_previous_delay || 0);
    pinSw.set(!!p.pin);
    drawMode();
  }
  mode = kindOf();
  modeSeg.set(mode);
  sync();
  return {
    time, send,
    sync() {
      const fresh = kindOf();
      if (fresh !== mode && !time.contains(document.activeElement)) { mode = fresh; modeSeg.set(mode); }
      sync();
    },
  };
}

// --------------------------------------------------------- 批量工具 drawers ---
/** The posts named by `ids`, as 消息 N, for a drawer's summary. */
function picked(T, state, ids) {
  const list = state.records.filter((r) => ids.includes(r.id));
  const names = list.map((r) => (r.title ? r.title : T('post_n', { n: r.number })));
  const shown = names.slice(0, 6).join('、') + (names.length > 6 ? '…' : '');
  return { list, shown };
}
function countBlocks(text) {
  if (!String(text || '').trim()) return 0;
  let n = 0;
  let current = '';
  for (const line of String(text).split('\n')) {
    if (SEPARATOR.test(line)) { if (current.trim()) n += 1; current = ''; } else current += line + '\n';
  }
  if (current.trim()) n += 1;
  return n;
}
function batchCreateDrawer(ctx, T, state, done) {
  const { ui, el } = ctx;
  const body = el('div', { class: 'ct-editor' });
  const rt = ui.richtext({ maxLength: 20 * 4096, onInput: () => recount() });
  const textRow = row(ctx, { label: T('bc_text'), help: T('bc_text_help'), control: rt, wide: true });
  const files = [];
  const filesBox = el('div', { class: 'ct-files' });
  const addFile = ui.button({ label: T('bc_add_file'), icon: 'plus', kind: 'ghost', size: 'sm', onClick: () => addFileRow() });
  const filesRow = row(ctx, { label: T('bc_files'), help: T('bc_files_help'), control: el('div', {}, filesBox, addFile), wide: true });
  const summary = el('p', { class: 'ct-summary' });
  const card = ui.card({ title: T('bc_title'), description: T('bc_desc') });
  card.body.append(textRow.el, filesRow.el);
  body.append(card, summary);
  const go = ui.button({ label: T('bc_go', { n: 0 }), kind: 'primary', disabled: true });
  const cancel = ui.button({ label: ctx.t('cancel'), kind: 'secondary' });
  const panel = ui.drawer({ title: T('batch_create'), body, wide: true, footer: [cancel, go] });
  cancel.addEventListener('click', () => panel.close(true));
  function addFileRow() {
    if (files.length >= 20) return;
    const media = ui.media({ kinds: ['photo', 'video', 'animation', 'document'], onChange: () => recount() });
    const caption = ui.textarea({ rows: 2, maxlength: 1024, placeholder: T('bc_caption') });
    const entry = { media, caption };
    const remove = ui.iconButton({ icon: 'x', label: ctx.t('remove'), size: 'sm', onClick: () => { files.splice(files.indexOf(entry), 1); node.remove(); recount(); } });
    const node = el('div', { class: 'ct-file' }, el('div', { class: 'ct-file-main' }, media.el, caption.el), remove);
    filesBox.append(node);
    files.push(entry);
    recount();
  }
  function total() { return countBlocks(rt.get().text) + files.filter((f) => f.media.get()).length; }
  function recount() {
    const n = total();
    const max = (state.data && state.data.max) || 100;
    summary.textContent = n ? T('bc_count', { n }) : T('bc_none');
    if (n && state.records.length + n > max) summary.textContent += '　' + T('bc_limit', { max, n: state.records.length });
    go.disabled = !n;
    go.querySelector('span').textContent = T('bc_go', { n });
  }
  const click = clickId(ctx);
  go.addEventListener('click', async () => {
    if (files.some((f) => f.media.isBusy())) { ui.toast(T('wait_upload'), { tone: 'warn' }); return; }
    const value = rt.get();
    const payload = {
      request: click.get(), text: value.text, entities: normEntities(value.entities),
      files: files.filter((f) => f.media.get() && f.media.get().upload).map((f) => ({ upload: f.media.get().upload, caption: f.caption.get() })),
    };
    try {
      const data = await ui.busy(go, ctx.api.post(base(ctx, 'ann') + '/batch/create', payload, { quiet: true }));
      click.settle(null);
      ui.toast(T('bc_done', { n: data.created }), { tone: 'ok' });
      panel.close(true);
      done();
    } catch (error) { click.settle(error); if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error', duration: 9000 }); }
  });
  recount();
}

function batchEditDrawer(ctx, T, state, ids, done) {
  const { ui, el } = ctx;
  const zone = viewerZone(ctx);
  const { list, shown } = picked(T, state, ids);
  const body = el('div', { class: 'ct-editor' });
  const results = el('div', { class: 'ct-results', 'aria-live': 'polite' });
  const panel = ui.drawer({ title: T('be_title'), description: T('be_desc', { n: list.length, list: shown }), body, wide: true, footer: [ui.button({ label: T('done'), kind: 'primary', onClick: () => panel.close(true) })] });
  const apply = async (button, field, value) => {
    results.textContent = '';
    try {
      const data = await ui.busy(button, ctx.api.post(base(ctx, 'ann') + '/batch/apply', { ids, change: { field, value }, request: ctx.api.requestId() }, { quiet: true }));
      const lines = [T('be_result_changed', { n: data.changed })];
      if (data.unchanged) lines.push(T('be_result_unchanged', { n: data.unchanged }));
      for (const f of data.failed || []) lines.push(T('be_result_failed', { n: f.number, reason: f.message }));
      results.append(ui.callout({ tone: (data.failed || []).length ? 'warn' : 'ok', text: lines.join('\n') }));
      done();
    } catch (error) { if (error.status !== 401) results.append(ui.callout({ tone: 'danger', text: errorText(ctx, error) })); }
  };
  const pair = (field, yes, no) => {
    const a = ui.button({ label: yes, kind: 'secondary', size: 'sm' });
    const b = ui.button({ label: no, kind: 'secondary', size: 'sm' });
    a.addEventListener('click', () => apply(a, field, true));
    b.addEventListener('click', () => apply(b, field, false));
    return el('div', { class: 'ct-inline' }, a, b);
  };
  const card = ui.card();
  card.body.append(
    row(ctx, { label: T('be_state'), control: pair('state', T('turn_on'), T('turn_off')) }).el,
    row(ctx, { label: T('delete_previous'), help: T('delete_previous_help'), control: pair('delete_previous', T('be_yes'), T('be_no')) }).el,
    row(ctx, { label: T('pin'), help: T('pin_help'), control: pair('pin', T('be_yes'), T('be_no')) }).el,
  );
  // The delay.
  const delay = ui.duration({ value: 0, min: 0, max: 86400, presets: DELAYS, units: ['m', 'h'], zeroLabel: { 'zh-TW': TEXTS['zh-TW'].delay_zero, 'zh-CN': TEXTS['zh-CN'].delay_zero, en: TEXTS.en.delay_zero } });
  const delayGo = ui.button({ label: T('apply'), kind: 'secondary', size: 'sm' });
  delayGo.addEventListener('click', () => apply(delayGo, 'delete_previous_delay', delay.get()));
  card.body.append(row(ctx, { label: T('delay'), help: T('delay_help'), control: el('div', { class: 'ct-stack' }, delay.el, delayGo), wide: true }).el);
  // The schedule.
  let mode = 'interval';
  const every = ui.duration({ value: 3600, min: 60, max: 31536000, presets: INTERVALS, units: ['m', 'h', 'd'] });
  const days = new Set([1, 2, 3, 4, 5]);
  const dayChips = el('div', { class: 'chips ct-days', role: 'group' });
  for (const d of [1, 2, 3, 4, 5, 6, 7]) {
    const b = el('button', { type: 'button', class: 'chip', 'aria-pressed': String(days.has(d)), text: T('day_' + d) });
    b.addEventListener('click', () => { if (days.has(d)) days.delete(d); else days.add(d); b.setAttribute('aria-pressed', String(days.has(d))); });
    dayChips.append(b);
  }
  const weeklyClock = ui.clock({ value: '09:00' });
  const onceDate = el('input', { class: 'input ct-date', type: 'date', 'aria-label': T('date') });
  const onceClock = ui.clock({ value: '09:00' });
  const parts = {
    interval: every.el,
    weekly: el('div', { class: 'ct-inline' }, dayChips, weeklyClock.el),
    once: el('div', { class: 'ct-inline' }, onceDate, onceClock.el),
  };
  const seg = ui.segmented({ options: [{ value: 'interval', label: T('repeat_interval') }, { value: 'weekly', label: T('repeat_weekly') }, { value: 'once', label: T('repeat_once') }], value: mode, onChange: (v) => { mode = v; for (const [k, n] of Object.entries(parts)) n.hidden = k !== mode; } });
  for (const [k, n] of Object.entries(parts)) n.hidden = k !== mode;
  const scheduleGo = ui.button({ label: T('apply'), kind: 'secondary', size: 'sm' });
  scheduleGo.addEventListener('click', () => {
    if (mode === 'interval') return apply(scheduleGo, 'schedule', { kind: 'interval', seconds: every.get() });
    if (mode === 'weekly') { if (!days.size) { ui.toast(T('weekly_need_day'), { tone: 'warn' }); return null; } return apply(scheduleGo, 'schedule', { kind: 'weekly', days: Array.from(days).sort(), time: weeklyClock.get(), timezone: zone }); }
    if (!onceDate.value) { ui.toast(T('once_need'), { tone: 'warn' }); return null; }
    return apply(scheduleGo, 'schedule', { kind: 'once', date: onceDate.value, time: onceClock.get(), timezone: zone });
  });
  card.body.append(row(ctx, { label: T('repeat'), help: T('every_help') + ' ' + T('zone_note', { zone }), control: el('div', { class: 'ct-stack' }, seg.el, parts.interval, parts.weekly, parts.once, scheduleGo), wide: true }).el);
  // Hours.
  const fromClock = ui.clock({ value: '09:00' });
  const toClock = ui.clock({ value: '22:00' });
  const windowGo = ui.button({ label: T('apply'), kind: 'secondary', size: 'sm' });
  const windowAll = ui.button({ label: T('window_all'), kind: 'ghost', size: 'sm' });
  windowGo.addEventListener('click', () => apply(windowGo, 'window', { start: fromClock.get(), end: toClock.get(), timezone: zone }));
  windowAll.addEventListener('click', () => apply(windowAll, 'window', null));
  card.body.append(row(ctx, { label: T('window'), help: T('window_help'), control: el('div', { class: 'ct-inline' }, el('span', { class: 'ct-label', text: T('window_from') }), fromClock.el, el('span', { class: 'ct-label', text: T('window_to') }), toClock.el, windowGo, windowAll), wide: true }).el);
  // Dates.
  for (const key of ['starts_at', 'ends_at']) {
    const input = el('input', { class: 'input ct-date', type: 'date', 'aria-label': T(key === 'starts_at' ? 'starts' : 'ends') });
    const go = ui.button({ label: T('apply'), kind: 'secondary', size: 'sm' });
    const clear = ui.button({ label: T('clear'), kind: 'ghost', size: 'sm' });
    go.addEventListener('click', () => { if (input.value) apply(go, key, input.value); });
    clear.addEventListener('click', () => apply(clear, key, null));
    card.body.append(row(ctx, { label: T(key === 'starts_at' ? 'starts' : 'ends'), help: T(key === 'starts_at' ? 'starts_help' : 'ends_help'), control: el('div', { class: 'ct-inline' }, input, go, clear) }).el);
  }
  body.append(results, card);
}

async function copyDrawer(ctx, T, state, ids) {
  const { ui, el } = ctx;
  const { list, shown } = picked(T, state, ids);
  const body = el('div', { class: 'ct-editor' });
  body.append(ui.skeleton({ kind: 'rows', count: 4 }));
  const go = ui.button({ label: T('copy_go', { n: 0 }), kind: 'primary', disabled: true });
  const cancel = ui.button({ label: ctx.t('cancel'), kind: 'secondary' });
  const panel = ui.drawer({ title: T('copy_title'), description: T('copy_desc', { n: list.length }) + '\n' + shown, body, wide: true, footer: [cancel, go] });
  cancel.addEventListener('click', () => panel.close(true));
  let data;
  try { data = await ctx.api.get(base(ctx, 'ann') + '/batch/targets', { quiet: true }); }
  catch (error) { body.textContent = ''; if (error.status !== 401) body.append(ui.callout({ tone: 'danger', text: errorText(ctx, error) })); return; }
  body.textContent = '';
  const targets = data.targets || [];
  if (!targets.length) { body.append(ui.empty({ icon: 'grid', title: T('copy_empty'), compact: true })); return; }
  const chosen = new Set();
  let q = '';
  const searchBox = ui.text({ placeholder: T('copy_search'), icon: 'search', onInput: (v) => { q = v.trim().toLowerCase(); draw(); } });
  const tags = el('div', { class: 'chips ct-tags' });
  for (const tag of data.tags || []) {
    const b = el('button', { type: 'button', class: 'chip' }, ui.icon('tag', 'icon-xs'), ' ' + tag.name);
    b.addEventListener('click', () => { for (const id of tag.chats) chosen.add(id); draw(); });
    tags.append(b);
  }
  const all = ui.button({ label: T('copy_all'), kind: 'ghost', size: 'sm', onClick: () => { for (const t of visible()) chosen.add(t.id); draw(); } });
  const none = ui.button({ label: T('copy_none'), kind: 'ghost', size: 'sm', onClick: () => { chosen.clear(); draw(); } });
  const listEl = el('ul', { class: 'ct-targets' });
  const summary = el('p', { class: 'ct-summary' });
  const visible = () => targets.filter((t) => !q || String(t.title).toLowerCase().includes(q) || String(t.id).includes(q));
  function draw() {
    listEl.textContent = '';
    for (const t of visible()) {
      const box = el('input', { type: 'checkbox', class: 'check', checked: chosen.has(t.id) });
      box.addEventListener('change', () => { if (box.checked) chosen.add(t.id); else chosen.delete(t.id); draw(); });
      listEl.append(el('li', {}, el('label', { class: 'ct-target' }, box, ui.avatar(t.title, t.id, 'sm'), el('span', { class: 'ct-target-name', text: t.title }), el('span', { class: 'muted', text: T(t.kind === 'channel' ? 'kind_channel' : 'kind_group') }))));
    }
    const total = chosen.size * list.length;
    summary.textContent = T('copy_count', { groups: chosen.size, total });
    const over = chosen.size > (data.max_targets || 20) || total > (data.max_copies || 200);
    if (over) summary.textContent += '　' + T('copy_limit', { groups: data.max_targets || 20, copies: data.max_copies || 200 });
    summary.classList.toggle('is-warn', over);
    go.disabled = !chosen.size || over;
    go.querySelector('span').textContent = T('copy_go', { n: chosen.size });
  }
  const tools = el('div', { class: 'ct-toolbar' }, searchBox.el, el('span', { class: 'ct-spacer' }), all, none);
  body.append(tools);
  if ((data.tags || []).length) body.append(el('div', { class: 'ct-tag-row' }, el('span', { class: 'ct-label', text: T('copy_tags') }), tags));
  body.append(ui.card({ body: listEl, className: 'ct-target-card' }), summary);
  const click = clickId(ctx);
  go.addEventListener('click', async () => {
    const ok = await ui.confirm({ title: T('copy_title'), text: T('copy_confirm', { posts: list.length, groups: chosen.size, total: list.length * chosen.size }), confirm: T('copy_go', { n: chosen.size }) });
    if (!ok) return;
    try {
      const answer = await ui.busy(go, ctx.api.post(base(ctx, 'ann') + '/batch/copy', { ids, targets: Array.from(chosen), request: click.get() }, { quiet: true }));
      click.settle(null);
      body.textContent = '';
      const out = el('ul', { class: 'ct-copy-results' });
      for (const r of answer.results || []) {
        out.append(el('li', { class: r.ok ? 'is-ok' : 'is-fail' }, ui.icon(r.ok ? 'check' : 'alert-circle', 'icon-sm'),
          el('span', { text: r.ok ? T('copy_ok', { group: r.title, n: r.created }) + (r.pin_kept ? '' : T('copy_pin_off')) : T('copy_fail', { group: r.title, reason: r.message || '' }) }),
          r.ok ? ui.button({ label: T('copy_open'), kind: 'link', size: 'sm', href: '/g/' + encodeURIComponent(r.target) + '/announcements' }) : null));
      }
      body.append(ui.card({ title: T('copy_results'), body: out }));
      go.hidden = true;
      cancel.querySelector('span').textContent = T('done');
    } catch (error) { click.settle(error); if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error', duration: 9000 }); }
  });
  draw();
}

// ----------------------------------------------------------------- lottery ---
const STATE_TONE = { draft: 'neutral', active: 'accent', drawing: 'warn', drawn: 'ok', cancelled: 'outline', unknown: 'outline' };
function lotteryState(T, r) {
  const s = (r.status && r.status.state) || 'draft';
  if (s === 'active') return { key: s, label: T(r.lottery && r.lottery.ranked ? 'st_active' : 'st_open') };
  return { key: s, label: T('st_' + (STATE_TONE[s] ? s : 'unknown')) };
}
async function lotteryPage(ctx) {
  const { ui, el } = ctx;
  const T = texts(ctx);
  if (!ctx.chat) { ctx.route('/p/groups'); return; }
  ctx.setDescription(T('lot_desc'));
  const page = el('div', { class: 'ct-page' });
  ctx.mount.append(page);
  const kpis = el('div', { class: 'kpis' });
  const tabs = ui.tabs({ items: [{ value: 'list', label: T('lot_list'), icon: 'gift' }, { value: 'settings', label: T('lot_settings'), icon: 'sliders' }], value: 'list', onChange: (v) => show(v) });
  const listPane = el('div', { class: 'ct-pane' });
  const settingsPane = el('div', { class: 'ct-pane', hidden: true });
  page.append(kpis, tabs.el, listPane, settingsPane);
  let settingsLoaded = false;
  async function show(v) {
    listPane.hidden = v !== 'list';
    settingsPane.hidden = v !== 'settings';
    if (v === 'settings' && !settingsLoaded) {
      settingsLoaded = true;
      await embedSettings(ctx, 'lottery-settings', settingsPane, { toggle: false });
    }
  }
  const state = { records: [], q: '', data: null };
  const search = ui.text({ placeholder: T('search_lot'), icon: 'search', onInput: (v) => { state.q = v.trim().toLowerCase(); draw(); } });
  const addBtn = ui.button({ label: T('lot_new'), icon: 'plus', kind: 'primary', onClick: () => pickType() });
  const toolbar = el('div', { class: 'ct-toolbar' }, search.el, el('span', { class: 'ct-spacer' }), addBtn);
  const typeName = (r) => {
    const t = ((state.data && state.data.types) || []).find((x) => x.value === (r.lottery && r.lottery.type));
    return t ? t.label : (r.lottery && r.lottery.type) || '';
  };
  const table = ui.table({
    rows: [], rowKey: 'id', pageSize: 20, toolbar,
    columns: [
      { key: 'title', label: T('col_name'), sortable: true, sort: (r) => nameOf(T, r), render: (r) => el('strong', { class: 'ct-name', text: nameOf(T, r) }) },
      { key: 'type', label: T('col_type'), render: (r) => typeName(r) },
      { key: 'state', label: T('col_state'), render: (r) => { const s = lotteryState(T, r); return ui.pill(s.label, { tone: STATE_TONE[s.key] || 'outline', dot: s.key === 'active' }); } },
      { key: 'closes', label: T('col_draw'), sortable: true, sort: (r) => (r.lottery && r.lottery.closes_at) || 0, render: (r) => { const at = r.lottery && r.lottery.closes_at; return at ? el('span', { class: 'num', text: ui.fmt.date(at) }) : el('span', { class: 'muted', text: T(r.lottery && r.lottery.ranked ? 'lot_no_deadline' : 'lot_manual') }); } },
      { key: 'entries', label: T('col_entries'), align: 'num', render: (r) => (r.status && typeof r.status.entries === 'number' && !(r.lottery && r.lottery.ranked) ? ui.fmt.number(r.status.entries) : '—') },
    ],
    empty: { icon: 'gift', title: T('lot_empty'), text: T('lot_empty_text'), action: { label: T('lot_new'), icon: 'plus', onClick: () => pickType() } },
    onRowClick: (r) => open(r),
  });
  listPane.append(ui.skeleton({ kind: 'rows', count: 3 }));
  function drawKpis() {
    const c = (state.data && state.data.counts) || {};
    kpis.textContent = '';
    for (const [key, glyph, label] of [['total', 'gift', 'lot_all'], ['active', 'activity', 'lot_active'], ['drawn', 'star', 'lot_drawn'], ['cancelled', 'x', 'lot_cancelled']]) {
      kpis.append(el('div', { class: 'card kpi' }, el('p', { class: 'kpi-label' }, ui.icon(glyph), T(label)), el('p', { class: 'kpi-value', text: ui.fmt.number(c[key] ?? 0) })));
    }
  }
  function draw() {
    const rows = state.q ? state.records.filter((r) => nameOf(T, r).toLowerCase().includes(state.q) || typeName(r).toLowerCase().includes(state.q)) : state.records;
    table.setRows(rows);
  }
  function replace(record) {
    if (!record) return;
    const i = state.records.findIndex((x) => x.id === record.id);
    if (record.state === 'archived') { if (i >= 0) state.records.splice(i, 1); }
    else if (i >= 0) state.records[i] = record;
    else state.records.unshift(record);
    draw();
  }
  async function load() {
    const data = await ctx.api.get(listUrl(ctx, 'lot'), { quiet: true });
    if (!ctx.alive()) return;
    state.data = data;
    state.records = data.items || [];
    drawKpis();
    draw();
  }
  const creating = clickId(ctx);
  function pickType() {
    const types = (state.data && state.data.types) || [];
    let chosen = types.length ? types[0].value : 'general';
    const cards = ui.radioCards({ options: types.map((t) => ({ value: t.value, label: t.label, description: t.note })), value: chosen, label: T('lot_pick_type'), onChange: (v) => { chosen = v; } });
    const go = ui.button({ label: T('lot_create'), kind: 'primary' });
    const cancel = ui.button({ label: ctx.t('cancel'), kind: 'secondary' });
    const panel = ui.drawer({ title: T('lot_pick_type'), description: T('lot_pick_type_desc'), body: cards.el, footer: [cancel, go] });
    cancel.addEventListener('click', () => panel.close(true));
    go.addEventListener('click', async () => {
      try {
        const data = await ui.busy(go, ctx.api.post(newUrl(ctx, 'lot'), { request: creating.get(), type: chosen }, { quiet: true }));
        creating.settle(null);
        panel.close(true);
        replace(data.record);
        open(data.record);
        load().catch(() => {});
      } catch (error) { creating.settle(error); if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error' }); }
    });
  }
  // A listed lottery lacks its form's fields: its editor opens on the
  // record as the server shows one (GET item/{id}).
  async function open(record) {
    let full = record;
    if (!Array.isArray(record.fields)) {
      try { full = await ctx.api.get(itemUrl(ctx, 'lot', record.id), { quiet: true }); }
      catch (error) { if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error' }); return; }
      if (!ctx.alive()) return;
    }
    lotteryDrawer(ctx, T, full, state, { onChange: (r) => { replace(r); }, reload: () => load().catch(() => {}) });
  }
  try { await load(); } catch (error) { if (error.status === 401 || !ctx.alive()) return; listPane.textContent = ''; listPane.append(ui.callout({ tone: 'danger', text: errorText(ctx, error), action: { label: ctx.t('retry'), onClick: () => ctx.reload() } })); return; }
  if (!ctx.alive()) return;
  listPane.textContent = '';
  listPane.append(table.el);
  draw();
  const wanted = ctx.query.get('open');
  if (wanted) { const r = state.records.find((x) => x.id === wanted); if (r) open(r); }
}

function lotteryDrawer(ctx, T, record, state, hooks) {
  const { ui, el } = ctx;
  const store = recordStore(ctx, 'lot', record, T);
  const body = el('div', { class: 'ct-editor' });
  const dirty = new Set();
  const panel = ui.drawer({
    title: nameOf(T, record), wide: true, body,
    beforeClose: async () => {
      if (!dirty.size) return true;
      return ui.confirm({ title: T('unsaved_title'), text: T('unsaved_text'), confirm: T('discard'), tone: 'danger' });
    },
  });
  // A draft's own field saved: its inputs stay (the one typed into next
  // keeps its focus) and its announcement is drawn again; a new type, a
  // new state or a record fetched again redraws the page.
  let shape = '';
  const shapeOf = (r) => r.state + ':' + ((r.lottery && r.lottery.type) || '') + ':' + ((r.status && r.status.state) || '');
  store.on((r) => {
    panel.setTitle(nameOf(T, r));
    if (hooks.onChange) hooks.onChange(r);
    if (shapeOf(r) !== shape || store.reloaded) { store.reloaded = false; draw(); } else redrawPreview(r);
  });
  let previewHolder = null;
  function redrawPreview(r) {
    if (!previewHolder) return;
    const fresh = announcement(r);
    previewHolder.replaceWith(fresh);
    previewHolder = fresh;
  }
  const preview = clickId(ctx);
  const actionClick = { publish: clickId(ctx), draw: clickId(ctx), cancel: clickId(ctx) };
  async function act(button, action, title, text, doneText, tone) {
    const ok = await ui.confirm({ title, text, confirm: button.textContent, tone: tone || 'primary' });
    if (!ok) return;
    const click = actionClick[action] || clickId(ctx);
    try {
      await ui.busy(button, store.action(action, click.get()));
      click.settle(null);
      if (doneText) ui.toast(doneText, { tone: 'ok' });
      if (hooks.reload) hooks.reload();
      if (action === 'archive') panel.close(true);
    } catch (error) { click.settle(error); if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error', duration: 9000 }); }
  }
  function draw() {
    const r = store.get();
    shape = shapeOf(r);
    body.textContent = '';
    panel.foot.textContent = '';
    dirty.clear();
    const s = lotteryState(T, r);
    const lot = r.lottery || {};
    const ranked = !!lot.ranked;
    const head = el('div', { class: 'ct-lot-head' }, ui.pill(s.label, { tone: STATE_TONE[s.key] || 'outline', dot: s.key === 'active' }), el('span', { class: 'muted', text: ((state.data && state.data.types) || []).find((t) => t.value === lot.type)?.label || '' }));
    body.append(head);
    if (r.state === 'published') drawPublished(r, lot, ranked);
    else drawDraft(r, lot, ranked);
  }
  function drawPublished(r, lot, ranked) {
    const st = r.status || {};
    const info = ui.card({ title: T('lot_status') });
    const lines = el('dl', { class: 'ct-facts' });
    const fact = (k, v) => lines.append(el('dt', { text: k }), el('dd', { class: 'num', text: v }));
    if (lot.closes_at) fact(ranked ? T('lot_deadline') : T('lot_draw_at'), ui.fmt.date(lot.closes_at));
    if (!ranked) fact(T('col_entries'), T('lot_entries_n', { n: ui.fmt.number(st.entries || 0) }));
    info.body.append(el('div', { class: 'ct-pad' }, lines));
    body.append(info);
    if (ranked && st.state === 'active') {
      const standings = ui.card({ title: T(lot.type === 'talk' ? 'lot_standings_talk' : 'lot_standings_invite') });
      const ol = el('ol', { class: 'ct-rank' });
      for (const s of st.standings || []) ol.append(el('li', {}, el('span', { text: s.name }), el('span', { class: 'num muted', text: T(lot.type === 'talk' ? 'lot_count_unit_talk' : 'lot_count_unit_invite', { n: s.count }) })));
      standings.body.append((st.standings || []).length ? ol : ui.empty({ icon: 'chart', title: T('lot_no_standings'), compact: true }));
      body.append(standings);
    }
    if (st.state === 'drawn') {
      const winners = ui.card({ title: T('lot_winners') });
      const ol = el('ol', { class: 'ct-rank' });
      (st.winners || []).forEach((w, i) => ol.append(el('li', {}, el('span', { text: w.name }), el('span', { class: 'muted', text: (lot.prizes || [])[i] || (lot.prizes || []).slice(-1)[0] || '' }))));
      winners.body.append((st.winners || []).length ? ol : ui.empty({ icon: 'gift', title: T('lot_no_winners'), compact: true }));
      body.append(winners);
    }
    // The announcement as the group has it, while entries are open.
    previewHolder = null;
    if (st.state === 'active') {
      previewHolder = announcement(r);
      body.append(previewHolder);
    }
    const foot = [];
    if (st.state === 'active') {
      const drawBtn = ui.button({ label: T('lot_draw'), icon: 'gift', kind: 'primary' });
      drawBtn.addEventListener('click', () => act(drawBtn, 'draw', T('lot_draw_title'), T(ranked ? 'lot_draw_text_ranked' : 'lot_draw_text'), T('lot_drawn_done')));
      const cancelBtn = ui.button({ label: T(ranked || lot.type !== 'points' ? 'lot_cancel' : 'lot_cancel_refund'), kind: 'danger-ghost' });
      cancelBtn.addEventListener('click', () => act(cancelBtn, 'cancel', T('lot_cancel_title'), T(ranked ? 'lot_cancel_text_ranked' : 'lot_cancel_text'), T('lot_cancelled_done'), 'danger'));
      foot.push(cancelBtn, el('span', { class: 'ct-spacer' }), drawBtn);
    } else if (st.state === 'drawn' || st.state === 'cancelled') {
      const removeBtn = ui.button({ label: T('lot_remove'), icon: 'trash', kind: 'danger-ghost' });
      removeBtn.addEventListener('click', () => act(removeBtn, 'archive', T('lot_remove_title'), T('lot_remove_text'), T('deleted'), 'danger'));
      foot.push(removeBtn, el('span', { class: 'ct-spacer' }), ui.button({ label: T('done'), kind: 'primary', onClick: () => panel.close(true) }));
    } else {
      foot.push(el('span', { class: 'ct-spacer' }), ui.button({ label: T('done'), kind: 'primary', onClick: () => panel.close(true) }));
    }
    panel.foot.append(...foot);
  }
  function announcement(r) {
    const a = (r.lottery && r.lottery.announcement) || {};
    const card = ui.card({ title: T('lot_preview'), description: r.state === 'published' ? '' : T('lot_preview_help') });
    const chat = el('div', { class: 'tg-chat ct-tg' });
    const bubble = el('div', { class: 'tg-bubble' }, ui.telegramText(el('div', { class: 'tg-text' }), a.text || '', []));
    const msg = el('div', { class: 'tg-msg' }, bubble);
    if ((a.buttons || []).length) {
      const keys = el('div', { class: 'tg-keys' });
      for (const rowButtons of a.buttons) keys.append(el('div', { class: 'tg-keys-row' }, rowButtons.map((b) => el('span', { class: 'tg-key' }, b.text, b.url ? ui.icon('external') : null))));
      msg.append(keys);
    }
    chat.append(msg);
    card.body.append(el('div', { class: 'ct-pad' }, chat));
    return card;
  }
  function drawDraft(r, lot) {
    const fields = r.fields || [];
    const get = (key) => (key === 'title' ? r.title : lot[key === 'kind' ? 'type' : key]);
    const main = ui.card({ title: T('lot_fields') });
    const conditions = ui.card({ title: T('lot_conditions') });
    const conditionKeys = new Set(['min_messages', 'required_chats', 'name_contains', 'bio_contains', 'need_photo']);
    for (const spec of fields) {
      const target = conditionKeys.has(spec.key) ? conditions : main;
      const built = draftField(spec, get(spec.key));
      if (built) target.body.append(built.el);
    }
    body.append(main);
    if (conditions.body.children.length) body.append(conditions);
    previewHolder = announcement(r);
    body.append(previewHolder);
    const previewBtn = ui.button({ label: T('preview_tg'), icon: 'send', kind: 'ghost', onClick: async () => {
      try { await ui.busy(previewBtn, ctx.api.post(store.url('preview'), { request: preview.get() }, { quiet: true })); preview.settle(null); ui.toast(T('preview_sent'), { tone: 'ok' }); }
      catch (error) { preview.settle(error); if (error.status !== 401) ui.toast(errorText(ctx, error), { tone: 'error' }); }
    } });
    const removeBtn = ui.button({ label: T('delete'), icon: 'trash', kind: 'danger-ghost' });
    removeBtn.addEventListener('click', () => act(removeBtn, 'archive', T('lot_draft_remove_title'), T('lot_draft_remove_text'), T('deleted'), 'danger'));
    const publishBtn = ui.button({ label: T('lot_publish'), icon: 'megaphone', kind: 'primary' });
    publishBtn.addEventListener('click', () => {
      if (dirty.size) { ui.toast(T('unsaved_title'), { tone: 'warn' }); return; }
      act(publishBtn, 'publish', T('lot_publish_title'), T(lot.type === 'talk' ? 'lot_publish_text_talk' : lot.type === 'invite' ? 'lot_publish_text_invite' : 'lot_publish_text'), T('lot_published_done'));
    });
    panel.foot.append(removeBtn, el('span', { class: 'ct-spacer' }), previewBtn, publishBtn);
  }
  function draftField(spec, value) {
    const label = spec.label;
    // The value as stored now (each save brings the record back).
    const current = () => {
      const r = store.get();
      const lot = r.lottery || {};
      return spec.key === 'title' ? r.title : lot[spec.key === 'kind' ? 'type' : spec.key];
    };
    switch (spec.input) {
      case 'text': {
        const input = ui.text({ value: value ?? '', maxlength: 100, clearable: spec.key !== 'title', onChange: async (v) => {
          if (!(await saveField(ctx, store, f, spec.key, v ?? ''))) input.set(current() ?? '');
        } });
        const f = row(ctx, { label, control: input });
        return f;
      }
      case 'integer': {
        const n = ui.number({ value: value ?? null, min: spec.min ?? undefined, max: spec.max ?? undefined, onChange: async (v) => {
          if (!(await saveField(ctx, store, f, spec.key, v))) n.set(current() ?? null);
        }, onInvalid: (m) => f.setError(m) });
        const f = row(ctx, { label, control: n });
        return f;
      }
      case 'bool': {
        const sw = ui.switch({ checked: !!value, label, onChange: async (v) => {
          if (!(await saveField(ctx, store, f, spec.key, v))) sw.set(!!current());
        } });
        const f = row(ctx, { label, control: sw, inline: true });
        return f;
      }
      case 'choice': {
        const types = (state.data && state.data.types) || [];
        const options = spec.choices.map((c) => ({ value: c.value, label: c.label, hint: (types.find((t) => t.value === c.value) || {}).note || '' }));
        const sel = ui.select({ options, value, label, onChange: async (v) => {
          if (!(await saveField(ctx, store, f, spec.key, v))) sel.set(current());
        } });
        const f = row(ctx, { label, help: (types.find((t) => t.value === value) || {}).note || '', control: sel });
        return f;
      }
      case 'lines': case 'chats': {
        let saved = (Array.isArray(value) ? value : []).map(String);
        const lines = ui.lines({ value: saved, maxItems: spec.input === 'chats' ? 20 : 100, onChange: () => check() });
        const f = row(ctx, { label, help: spec.input === 'chats' ? T('lot_chats_help') : T('lot_prizes_help'), control: lines, wide: true });
        const revert = ui.button({ label: T('revert'), kind: 'ghost', size: 'sm', onClick: () => { lines.set(saved); f.setError(null); check(); } });
        const save = ui.button({ label: T('save'), kind: 'primary', size: 'sm', onClick: async () => {
          if (await ui.busy(save, saveField(ctx, store, f, spec.key, lines.get()))) {
            saved = (current() || []).map(String);
            lines.set(saved);
          }
          check();
        } });
        function check() { const on = JSON.stringify(lines.get()) !== JSON.stringify(saved); f.setActions(on ? [revert, save] : null); if (on) dirty.add(spec.key); else dirty.delete(spec.key); }
        return f;
      }
      case 'date': {
        let parts = value ? zoneParts(ctx, value) : { date: '', time: '' };
        const date = el('input', { class: 'input ct-date', type: 'date', value: parts.date, 'aria-label': label });
        const time = ui.clock({ value: parts.time || '20:00', onChange: () => check() });
        date.addEventListener('input', () => check());
        const settle = () => {
          const at = current();
          parts = at ? zoneParts(ctx, at) : { date: '', time: '' };
          date.value = parts.date;
          if (parts.time) time.set(parts.time);
          clear.hidden = !at;
          check();
        };
        const save = ui.button({ label: T('save'), kind: 'primary', size: 'sm', onClick: async () => {
          if (!date.value) { f.setError(T('once_need')); return; }
          if (await ui.busy(save, saveField(ctx, store, f, spec.key, date.value + ' ' + time.get()))) settle();
        } });
        const clear = ui.button({ label: T('lot_clear_time'), kind: 'ghost', size: 'sm', onClick: async () => {
          if (await saveField(ctx, store, f, spec.key, null)) settle();
        } });
        clear.hidden = !value;
        const f = row(ctx, { label, help: T('lot_closes_help', { zone: viewerZone(ctx) }), control: el('div', { class: 'ct-inline' }, date, time.el, clear), wide: true });
        function check() { const on = !!date.value && (date.value !== parts.date || time.get() !== parts.time); f.setActions(on ? [save] : null); if (on) dirty.add(spec.key); else dirty.delete(spec.key); }
        return f;
      }
      default:
        return null;
    }
  }
  draw();
  return panel;
}
