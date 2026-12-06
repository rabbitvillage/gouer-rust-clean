// 網頁後台「G 群組設定」頁面模組 (1.1 補五十五第二階段, 10-21): 控制權限、
// 白名單、處置權限名單、群組指令、導入配置、群組標籤、群組資訊。
// Every page reads /api/g/{chat}/admin/… (the bot's own data, a view's
// check) and every change calls the bot's own function behind it, so who
// may do what, the checks and their words are Telegram's. Settings fields
// (誰能開門, 加白／移白口令, 白名單不罰的規則) are drawn by the settings
// generator (renderSections) and saved through POST /api/g/{chat}/s/{module}.
import { renderSections } from '/pages/settings.js';

const TEXTS = {
  'zh-TW': {
    back_access: '控制權限',
    access_desc: '這個群誰能操作機器人、誰能做什麼，都在這裡。授權名單整台機器人共用一份，其他名單每個群各自一份。',
    access_desc_channel: '誰能在這個頻道操作機器人。頻道沒有處置權限名單與白名單。',
    who_title: '誰能做什麼', who_desc: '由上到下，權限由大到小。點一列打開它的名單。',
    owners: '業主', owners_text: '全部；授權名單也只有業主能改。', group_owner: '群主',
    group_owner_text: '全部。這台機器人沒有設定業主，每個群由群主自己管；要授權別人，得先設定業主。',
    you_are_owner: '你是業主', you_are_manager: '你在授權名單上',
    operators: '授權名單', operators_text: '業主授權的管理員，整台機器人一份。業主建的群可以操作機器人；別人建的群，要先被那個群設為管理員。',
    operators_manage: '管理授權名單', operators_view_only: '只有業主能修改授權名單。', operators_empty: '名單是空的。',
    admins: 'Telegram 管理員', admins_text: '不能操作機器人；群裡的規則不罰他，別人也不能處置他。',
    moderators: '處置權限名單', moderators_text: '只能用回覆口令處置普通成員。',
    whitelist: '白名單', whitelist_text: '沒有操作權；{rules} 條規則裡有 {n} 條不罰他。',
    card_callers: '名片呼叫名單', card_everyone: '所有人都能叫出名片。', card_list: '能操作機器人的人和呼叫名單（{n} 人）。',
    door: '開門口令', door_owner: '僅業主', door_group_owner: '僅群主', door_control: '能操作機器人的人',
    door_owner_desc: '只有業主能在群裡用開門口令暫時放行連結。', door_group_owner_desc: '只有群主能在群裡用開門口令暫時放行連結。',
    door_control_desc: '業主和授權名單上的人都能開門。',
    door_section_desc: '連結封鎖開著時，誰能在群裡用開門口令暫時放行連結。',
    changers_title: '誰能改這些名單',
    changers_owned: '授權名單只有業主能改（網頁「授權名單」、私聊 /admins，或在群裡回覆對方發 /addadmin）；處置權限名單、白名單、名片呼叫名單由業主和授權名單修改。',
    changers_unowned: '處置權限名單、白名單、名片呼叫名單由群主修改。',
    people_n: '{n} 人', people_of: '{n} / {max} 人', more_people: '另外 {n} 人',
    unknown_person: '沒見過的使用者', copy_id: '複製編號', id: '編號', member: '成員', added_by: '加入者', added_at: '加入時間',
    // 白名單
    wl_title: '白名單', wl_desc: '白名單上的人沒有操作權，只是下面勾選的規則不罰他。',
    wl_note: '管理員不用加白：其他規則本來就放過管理員；只有媒體定時刪除連管理員和群主的媒體也刪，要留就把他加白。白名單只收成員；頻道身分、匿名管理員與 Telegram 系統帳號不能加白。',
    wl_people: '白名單成員', wl_people_desc: '在群裡回覆某人發加白口令，也會加到這裡。',
    wl_search: '搜尋編號、名字或 @用戶名', wl_add: '加入白名單', wl_export: '匯出 CSV', wl_clear: '清空白名單',
    wl_empty_title: '白名單是空的', wl_empty_text: '把常發連結或媒體的自己人加進來，勾選的規則就不會罰他們。',
    wl_no_match: '沒有符合的成員。', wl_remove: '移出白名單', wl_remove_n: '移出 {n} 人',
    wl_remove_title: '把 {name} 移出白名單？', wl_remove_text: '之後下面勾選的規則會照常處理他。',
    wl_remove_many_title: '移出選取的 {n} 人？', wl_clear_title: '清空整份白名單？', wl_clear_text: '共 {n} 人會移出白名單，這個動作不能復原。',
    wl_add_title: '加入白名單', wl_add_desc: '每行一個使用者編號或 @用戶名（@用戶名要對方先在有機器人的群裡發過言）。也可以整段貼上或匯入 CSV。',
    wl_add_ph: '123456789\n@someone', wl_import_csv: '匯入 CSV 檔', wl_count: '共 {n} 項',
    wl_added: '已加入 {n} 人。', wl_nothing: '這些人都已經在白名單上。', wl_removed: '已移出 {n} 人。', wl_cleared: '白名單已清空。',
    wl_unknown: '找不到這些人，沒有加入：{list}', wl_csv_none: '檔案裡沒有使用者編號。', wl_csv_bad: '讀不了這個檔案，請用 CSV 或純文字。',
    wl_words_title: '加白／移白口令', wl_words_desc: '能操作機器人的人在群裡回覆某人發這兩個詞，就能把他加入或移出白名單。',
    wl_rules_title: '白名單不罰哪些規則', wl_rules_desc: '媒體與連結清理包含屏蔽媒體、貼紙、表情、刪除連結與內置連結、連結封鎖、媒體定時刪除。色情檢測沒勾時，他的圖照掃，違規只刪不罰。',
    // 處置權限名單
    mod_title: '處置權限名單',
    mod_desc: '名單裡的成員不必是管理員，也能在本群回覆訊息使用「警告、封、解、咬他、撤銷警告」（機器人要有封禁權限）。他們不能處置管理員，也不能處置名單裡的其他人。',
    mod_note: '加白、移白、開關群、指令與設定只限能操作機器人的人（業主、授權名單）。能操作機器人的人可以增刪這份名單，最多 {max} 人。',
    mod_add: '新增成員', mod_add_title: '編輯處置權限名單',
    mod_add_desc: '每行一個：@用戶名 或 用戶ID 加入名單，前面加 - 表示移出。@用戶名要對方先在有機器人的群裡發過言；找不到時請改用用戶ID。',
    mod_add_ph: '@someone\n123456789\n-@someone',
    mod_empty_title: '名單是空的', mod_empty_text: '把協助管理的成員加進來，他們就能用回覆口令處置普通成員。',
    mod_remove_title: '把 {name} 移出處置權限名單？', mod_remove_text: '他之後不能再用回覆口令處置成員。', mod_remove_many_title: '移出選取的 {n} 人？',
    mod_done: '已加入 {added} 人、移出 {removed} 人。', mod_unknown: '找不到（@用戶名要對方先在有機器人的群裡發過言；也可以改填用戶ID）：{list}',
    mod_full: '名單已滿 {max} 人，沒有加入：{list}', mod_gone: '這位成員已經不在名單裡了。', mod_removed: '已移出名單：{name}',
    // 群組指令
    cmd_desc: '設定群組中的「/」指令選單和指令別名。勾選後要按「更新選單」才會套用到 Telegram。',
    cmd_publish: '更新選單', cmd_list: '指令', cmd_list_desc: '開著的指令會出現在本群的「/」選單。別名：群裡有人整句只打這個詞，或以它開頭，就等於打了這個指令。',
    cmd_shown: '顯示', cmd_command: '指令', cmd_alias: '別名', cmd_management: '管理指令',
    cmd_management_hint: '本群自己的選單所有成員都看得到，包括管理指令。', cmd_no_alias: '不能設別名',
    cmd_set_alias: '設定別名', cmd_alias_title: '/{command} 的別名', cmd_alias_text: '一個詞，最多 {max} 字，不含空白、不以 / 開頭，例如：统计。',
    cmd_alias_bad: '別名要是一個詞（不含空白、不以 / 開頭），最多 {max} 字。', cmd_alias_clear: '清除別名',
    cmd_alias_saved: '別名已儲存。', cmd_alias_cleared: '別名已清除。',
    cmd_publish_title: '更新 Telegram 指令選單？',
    cmd_publish_text: '本群的「/」選單會改成目前勾選的 {n} 個指令，所有成員都看得到（包括勾選的管理指令）。約半分鐘後生效，可能要重開 Telegram 才看得到。',
    cmd_publish_none: '目前一個指令都沒勾：本群自己的選單會被移除，改回機器人的預設選單。約半分鐘後生效。',
    cmd_pending: '有變更還沒更新到 Telegram', cmd_pending_text: '按「更新選單」後，本群的「/」選單才會改變。',
    cmd_last: '上次更新選單：{when}（{who}，{n} 個指令）', cmd_never: '這個群還沒有用機器人更新過自己的選單，目前用的是機器人的預設選單。',
    // 導入配置
    imp_desc: '從你管理的另一個群複製設定到這個群。',
    imp_rules: '複製後將覆蓋本群現有配置（不影響用戶積分餘額和已有抽獎活動；定時訊息與授權名單不複製；本群清理白名單、加白／移白關鍵詞與開門設定保留；來源群沒設定過的項目不變；含名片版式與素材，不含名片的呼叫名單、尊貴名單與頭銜）。',
    imp_source: '來源群', imp_source_help: '要從哪個群複製設定。', imp_choose: '選擇來源群…',
    imp_none_title: '沒有其他群可以導入', imp_none_text: '你目前只管理這一個群。把機器人加進別的群並綁定後，就能從那裡複製設定。',
    imp_preview: '會覆蓋的設定', imp_preview_desc: '「{from}」→「{to}」。下面列出每個功能會改變的欄位。',
    imp_same: '和本群相同', imp_whole: '整份覆蓋', imp_more: '另外 {n} 項', imp_needs_delete: '需要刪除權限',
    imp_nothing: '來源群沒有設定過任何可以導入的項目。',
    imp_idle_title: '機器人在本群沒有「刪除訊息」權限', imp_idle_text: '導入後這些功能不會生效：{list}。請先給機器人刪除訊息權限。',
    imp_checks: '導入沒有復原，而且不會逐項檢查機器人在本群的權限（例如夜間禁言、開關群需要限制成員權限）；導入後請到各功能頁確認。',
    imp_run: '確定導入', imp_confirm_title: '從「{from}」導入設定？', imp_confirm_text: '{n} 個功能的設定會覆蓋本群的，不能復原。',
    imp_done: '已導入 {n} 項設定。', imp_done_idle: '已導入 {n} 項設定。機器人在本群沒有刪除訊息權限，{list} 暫不生效。',
    // 群組標籤
    tag_desc: '給群組貼上自己的標籤，在「我的標籤」裡分類查看。標籤只有你自己看得到。',
    tag_title: '這個群組的標籤', tag_title_desc: '點標籤加上或拿掉。', tag_groups: '{n} 個群',
    tag_empty_title: '還沒有標籤', tag_empty_text: '建一個來給群組分類，例如：客戶群、測試。',
    tag_new: '新建標籤', tag_new_help: '最多 {len} 字；建好會自動加到這個群。最多 {max} 個標籤。', tag_new_ph: '例如：客戶群',
    tag_create: '新建並加上', tag_full: '標籤已達 {max} 個上限，先到「我的標籤」刪掉不用的。', tag_bad: '標籤名稱要 1～{len} 個字。',
    tag_added: '已加上「{name}」。', tag_removed: '已拿掉「{name}」。', tag_created: '已新建「{name}」並加到這個群。',
    tag_manage: '管理我的標籤',
    // 群組資訊
    info_desc: 'Telegram 上這個群組的資料，打開時即時查詢。', info_desc_channel: 'Telegram 上這個頻道的資料，打開時即時查詢。',
    info_title: '基本資料', name: '名稱', chat_id: '編號', kind: '類型', members: '成員數', admins_count: '管理員數',
    username: '公開帳號', description: '簡介', unset: '未設定', unknown: '暫時無法取得', status: '狀態', bound: '已啟用', unbound: '尚未綁定',
    kind_group: '群組', kind_supergroup: '超級群組', kind_channel: '頻道', open_link: '打開',
    refresh: '重新查詢', act_title: '啟用紀錄', act_desc: '誰把機器人加進來、設為管理員、綁定，以及群主。',
    act_empty: '還沒有紀錄（10-19 以後的才有）。', role_added: '加入機器人', role_promoted: '設為管理員', role_bound: '綁定', role_creator: '群主',
    bind_title: '這個群組還沒啟用', bind_text: '綁定後機器人才會開始管理這個群。',
    bind_step1: '把機器人設為群組管理員（刪除訊息、限制成員、邀請、置頂）。',
    bind_step2: '由業主或業主授權的人按下面的「綁定此群組」，或在群裡傳送 /bind。',
    bind_step2_unowned: '由群主按下面的「綁定此群組」，或在群裡傳送 /bind。',
    bind_button: '綁定此群組', bound_done: '已綁定，機器人開始管理這個群。',
  },
  'zh-CN': {
    back_access: '控制权限',
    access_desc: '这个群谁能操作机器人、谁能做什么，都在这里。授权名单整台机器人共用一份，其他名单每个群各自一份。',
    access_desc_channel: '谁能在这个频道操作机器人。频道没有处置权限名单与白名单。',
    who_title: '谁能做什么', who_desc: '由上到下，权限由大到小。点一行打开它的名单。',
    owners: '业主', owners_text: '全部；授权名单也只有业主能改。', group_owner: '群主',
    group_owner_text: '全部。这台机器人没有设置业主，每个群由群主自己管；要授权别人，得先设置业主。',
    you_are_owner: '你是业主', you_are_manager: '你在授权名单上',
    operators: '授权名单', operators_text: '业主授权的管理员，整台机器人一份。业主建的群可以操作机器人；别人建的群，要先被那个群设为管理员。',
    operators_manage: '管理授权名单', operators_view_only: '只有业主能修改授权名单。', operators_empty: '名单是空的。',
    admins: 'Telegram 管理员', admins_text: '不能操作机器人；群里的规则不罚他，别人也不能处置他。',
    moderators: '处置权限名单', moderators_text: '只能用回复口令处置普通成员。',
    whitelist: '白名单', whitelist_text: '没有操作权；{rules} 条规则里有 {n} 条不罚他。',
    card_callers: '名片呼叫名单', card_everyone: '所有人都能叫出名片。', card_list: '能操作机器人的人和呼叫名单（{n} 人）。',
    door: '开门口令', door_owner: '仅业主', door_group_owner: '仅群主', door_control: '能操作机器人的人',
    door_owner_desc: '只有业主能在群里用开门口令暂时放行链接。', door_group_owner_desc: '只有群主能在群里用开门口令暂时放行链接。',
    door_control_desc: '业主和授权名单上的人都能开门。',
    door_section_desc: '链接封锁开着时，谁能在群里用开门口令暂时放行链接。',
    changers_title: '谁能改这些名单',
    changers_owned: '授权名单只有业主能改（网页「授权名单」、私聊 /admins，或在群里回复对方发 /addadmin）；处置权限名单、白名单、名片呼叫名单由业主和授权名单修改。',
    changers_unowned: '处置权限名单、白名单、名片呼叫名单由群主修改。',
    people_n: '{n} 人', people_of: '{n} / {max} 人', more_people: '另外 {n} 人',
    unknown_person: '没见过的用户', copy_id: '复制编号', id: '编号', member: '成员', added_by: '加入者', added_at: '加入时间',
    wl_title: '白名单', wl_desc: '白名单上的人没有操作权，只是下面勾选的规则不罚他。',
    wl_note: '管理员不用加白：其他规则本来就放过管理员；只有媒体定时删除连管理员和群主的媒体也删，要留就把他加白。白名单只收成员；频道身份、匿名管理员与 Telegram 系统账号不能加白。',
    wl_people: '白名单成员', wl_people_desc: '在群里回复某人发加白口令，也会加到这里。',
    wl_search: '搜索编号、名字或 @用户名', wl_add: '加入白名单', wl_export: '导出 CSV', wl_clear: '清空白名单',
    wl_empty_title: '白名单是空的', wl_empty_text: '把常发链接或媒体的自己人加进来，勾选的规则就不会罚他们。',
    wl_no_match: '没有符合的成员。', wl_remove: '移出白名单', wl_remove_n: '移出 {n} 人',
    wl_remove_title: '把 {name} 移出白名单？', wl_remove_text: '之后下面勾选的规则会照常处理他。',
    wl_remove_many_title: '移出选中的 {n} 人？', wl_clear_title: '清空整份白名单？', wl_clear_text: '共 {n} 人会移出白名单，这个操作不能恢复。',
    wl_add_title: '加入白名单', wl_add_desc: '每行一个用户编号或 @用户名（@用户名要对方先在有机器人的群里发过言）。也可以整段粘贴或导入 CSV。',
    wl_add_ph: '123456789\n@someone', wl_import_csv: '导入 CSV 文件', wl_count: '共 {n} 项',
    wl_added: '已加入 {n} 人。', wl_nothing: '这些人都已经在白名单上。', wl_removed: '已移出 {n} 人。', wl_cleared: '白名单已清空。',
    wl_unknown: '找不到这些人，没有加入：{list}', wl_csv_none: '文件里没有用户编号。', wl_csv_bad: '读不了这个文件，请用 CSV 或纯文本。',
    wl_words_title: '加白／移白口令', wl_words_desc: '能操作机器人的人在群里回复某人发这两个词，就能把他加入或移出白名单。',
    wl_rules_title: '白名单不罚哪些规则', wl_rules_desc: '媒体与链接清理包含屏蔽媒体、贴纸、表情、删除链接与内置链接、链接封锁、媒体定时删除。色情检测没勾时，他的图照扫，违规只删不罚。',
    mod_title: '处置权限名单',
    mod_desc: '名单里的成员不必是管理员，也能在本群回复消息使用「警告、封、解、咬他、撤销警告」（机器人要有封禁权限）。他们不能处置管理员，也不能处置名单里的其他人。',
    mod_note: '加白、移白、开关群、指令与设置只限能操作机器人的人（业主、授权名单）。能操作机器人的人可以增删这份名单，最多 {max} 人。',
    mod_add: '新增成员', mod_add_title: '编辑处置权限名单',
    mod_add_desc: '每行一个：@用户名 或 用户ID 加入名单，前面加 - 表示移出。@用户名要对方先在有机器人的群里发过言；找不到时请改用用户ID。',
    mod_add_ph: '@someone\n123456789\n-@someone',
    mod_empty_title: '名单是空的', mod_empty_text: '把协助管理的成员加进来，他们就能用回复口令处置普通成员。',
    mod_remove_title: '把 {name} 移出处置权限名单？', mod_remove_text: '他之后不能再用回复口令处置成员。', mod_remove_many_title: '移出选中的 {n} 人？',
    mod_done: '已加入 {added} 人、移出 {removed} 人。', mod_unknown: '找不到（@用户名要对方先在有机器人的群里发过言；也可以改填用户ID）：{list}',
    mod_full: '名单已满 {max} 人，没有加入：{list}', mod_gone: '这位成员已经不在名单里了。', mod_removed: '已移出名单：{name}',
    cmd_desc: '设置群组中的「/」指令菜单和指令别名。勾选后要按「更新菜单」才会应用到 Telegram。',
    cmd_publish: '更新菜单', cmd_list: '指令', cmd_list_desc: '开着的指令会出现在本群的「/」菜单。别名：群里有人整句只打这个词，或以它开头，就等于打了这个指令。',
    cmd_shown: '显示', cmd_command: '指令', cmd_alias: '别名', cmd_management: '管理指令',
    cmd_management_hint: '本群自己的菜单所有成员都看得到，包括管理指令。', cmd_no_alias: '不能设别名',
    cmd_set_alias: '设置别名', cmd_alias_title: '/{command} 的别名', cmd_alias_text: '一个词，最多 {max} 字，不含空白、不以 / 开头，例如：统计。',
    cmd_alias_bad: '别名要是一个词（不含空白、不以 / 开头），最多 {max} 字。', cmd_alias_clear: '清除别名',
    cmd_alias_saved: '别名已保存。', cmd_alias_cleared: '别名已清除。',
    cmd_publish_title: '更新 Telegram 指令菜单？',
    cmd_publish_text: '本群的「/」菜单会改成目前勾选的 {n} 个指令，所有成员都看得到（包括勾选的管理指令）。约半分钟后生效，可能要重开 Telegram 才看得到。',
    cmd_publish_none: '目前一个指令都没勾：本群自己的菜单会被移除，改回机器人的默认菜单。约半分钟后生效。',
    cmd_pending: '有变更还没更新到 Telegram', cmd_pending_text: '按「更新菜单」后，本群的「/」菜单才会改变。',
    cmd_last: '上次更新菜单：{when}（{who}，{n} 个指令）', cmd_never: '这个群还没有用机器人更新过自己的菜单，目前用的是机器人的默认菜单。',
    imp_desc: '从你管理的另一个群复制设置到这个群。',
    imp_rules: '复制后将覆盖本群现有配置（不影响用户积分余额和已有抽奖活动；定时消息与授权名单不复制；本群清理白名单、加白／移白关键词与开门设置保留；来源群没设置过的项目不变；含名片版式与素材，不含名片的呼叫名单、尊贵名单与头衔）。',
    imp_source: '来源群', imp_source_help: '要从哪个群复制设置。', imp_choose: '选择来源群…',
    imp_none_title: '没有其他群可以导入', imp_none_text: '你目前只管理这一个群。把机器人加进别的群并绑定后，就能从那里复制设置。',
    imp_preview: '会覆盖的设置', imp_preview_desc: '「{from}」→「{to}」。下面列出每个功能会改变的字段。',
    imp_same: '和本群相同', imp_whole: '整份覆盖', imp_more: '另外 {n} 项', imp_needs_delete: '需要删除权限',
    imp_nothing: '来源群没有设置过任何可以导入的项目。',
    imp_idle_title: '机器人在本群没有「删除消息」权限', imp_idle_text: '导入后这些功能不会生效：{list}。请先给机器人删除消息权限。',
    imp_checks: '导入没有恢复，而且不会逐项检查机器人在本群的权限（例如夜间禁言、开关群需要限制成员权限）；导入后请到各功能页确认。',
    imp_run: '确定导入', imp_confirm_title: '从「{from}」导入设置？', imp_confirm_text: '{n} 个功能的设置会覆盖本群的，不能恢复。',
    imp_done: '已导入 {n} 项设置。', imp_done_idle: '已导入 {n} 项设置。机器人在本群没有删除消息权限，{list} 暂不生效。',
    tag_desc: '给群组贴上自己的标签，在「我的标签」里分类查看。标签只有你自己看得到。',
    tag_title: '这个群组的标签', tag_title_desc: '点标签加上或拿掉。', tag_groups: '{n} 个群',
    tag_empty_title: '还没有标签', tag_empty_text: '建一个来给群组分类，例如：客户群、测试。',
    tag_new: '新建标签', tag_new_help: '最多 {len} 字；建好会自动加到这个群。最多 {max} 个标签。', tag_new_ph: '例如：客户群',
    tag_create: '新建并加上', tag_full: '标签已达 {max} 个上限，先到「我的标签」删掉不用的。', tag_bad: '标签名称要 1～{len} 个字。',
    tag_added: '已加上「{name}」。', tag_removed: '已拿掉「{name}」。', tag_created: '已新建「{name}」并加到这个群。',
    tag_manage: '管理我的标签',
    info_desc: 'Telegram 上这个群组的资料，打开时实时查询。', info_desc_channel: 'Telegram 上这个频道的资料，打开时实时查询。',
    info_title: '基本资料', name: '名称', chat_id: '编号', kind: '类型', members: '成员数', admins_count: '管理员数',
    username: '公开账号', description: '简介', unset: '未设置', unknown: '暂时无法获取', status: '状态', bound: '已启用', unbound: '尚未绑定',
    kind_group: '群组', kind_supergroup: '超级群组', kind_channel: '频道', open_link: '打开',
    refresh: '重新查询', act_title: '启用记录', act_desc: '谁把机器人加进来、设为管理员、绑定，以及群主。',
    act_empty: '还没有记录（10-19 以后的才有）。', role_added: '加入机器人', role_promoted: '设为管理员', role_bound: '绑定', role_creator: '群主',
    bind_title: '这个群组还没启用', bind_text: '绑定后机器人才会开始管理这个群。',
    bind_step1: '把机器人设为群组管理员（删除消息、限制成员、邀请、置顶）。',
    bind_step2: '由业主或业主授权的人按下面的「绑定此群组」，或在群里发送 /bind。',
    bind_step2_unowned: '由群主按下面的「绑定此群组」，或在群里发送 /bind。',
    bind_button: '绑定此群组', bound_done: '已绑定，机器人开始管理这个群。',
  },
  en: {
    back_access: 'Access control',
    access_desc: 'Who operates the bot in this group and who may do what. The authorized list is one for the whole bot; the other lists are each group\'s own.',
    access_desc_channel: 'Who operates the bot in this channel. A channel has no moderator list or whitelist.',
    who_title: 'Who may do what', who_desc: 'From the most rights to the fewest. Open a row for its list.',
    owners: 'Bot owners', owners_text: 'Everything; the authorized list is theirs alone to change.', group_owner: 'Group owner',
    group_owner_text: 'Everything. This bot names no owner, so each group is its creator\'s; listing others needs an owner.',
    you_are_owner: 'You are an owner', you_are_manager: 'You are on the authorized list',
    operators: 'Authorized list', operators_text: 'The people the owners authorized, one list for the whole bot. They operate it in the owners\' groups; in anyone else\'s group once it made them an administrator.',
    operators_manage: 'Manage the authorized list', operators_view_only: 'Only the owners change the authorized list.', operators_empty: 'The list is empty.',
    admins: 'Telegram administrators', admins_text: 'No right to operate the bot; the rules spare them, and nobody may act on them.',
    moderators: 'Moderator list', moderators_text: 'The reply words only, on ordinary members.',
    whitelist: 'Whitelist', whitelist_text: 'No right to operate; {n} of {rules} rules pass them by.',
    card_callers: 'Card callers', card_everyone: 'Everyone may call up cards.', card_list: 'Whoever operates the bot, and the callers list ({n}).',
    door: 'Opening the door', door_owner: 'The bot\'s owners only', door_group_owner: 'The group\'s owner only', door_control: 'Whoever operates the bot',
    door_owner_desc: 'Only the owners may say the open word to let links through for a while.', door_group_owner_desc: 'Only the group\'s owner may say the open word to let links through for a while.',
    door_control_desc: 'The owners and the authorized list may open the door.',
    door_section_desc: 'While the link lockdown is on, who may say the open word in the group to let links through for a while.',
    changers_title: 'Who changes these lists',
    changers_owned: 'The authorized list, the bot\'s owners alone (Authorized list here, /admins in private chat, or /addadmin in reply to someone in a group); the moderator list, the whitelist and the card callers, the owners and the authorized list.',
    changers_unowned: 'The moderator list, the whitelist and the card callers: the group\'s owner.',
    people_n: '{n}', people_of: '{n} / {max}', more_people: '{n} more',
    unknown_person: 'Not seen yet', copy_id: 'Copy ID', id: 'ID', member: 'Member', added_by: 'Added by', added_at: 'Added',
    wl_title: 'Whitelist', wl_desc: 'Whitelisted members have no right to operate the bot: the rules ticked below pass them by, and nothing else.',
    wl_note: 'Administrators need no entry: the other rules spare them already. Only the timed media deletion removes administrators\' and the owner\'s media too; list them to keep theirs. The whitelist takes members only; channel identities, anonymous administrators and Telegram\'s system accounts can\'t be added.',
    wl_people: 'Whitelisted members', wl_people_desc: 'Someone added with the whitelist word in the group shows here too.',
    wl_search: 'Search ID, name or @username', wl_add: 'Add to whitelist', wl_export: 'Export CSV', wl_clear: 'Clear whitelist',
    wl_empty_title: 'The whitelist is empty', wl_empty_text: 'Add your own people who post links or media often; the ticked rules then leave them alone.',
    wl_no_match: 'No member matches.', wl_remove: 'Remove from whitelist', wl_remove_n: 'Remove {n}',
    wl_remove_title: 'Remove {name} from the whitelist?', wl_remove_text: 'The ticked rules apply to them again.',
    wl_remove_many_title: 'Remove the {n} selected?', wl_clear_title: 'Clear the whole whitelist?', wl_clear_text: '{n} people leave the whitelist. This cannot be undone.',
    wl_add_title: 'Add to whitelist', wl_add_desc: 'One user ID or @username per line (an @username works once the bot has seen them post). Paste a block or import a CSV.',
    wl_add_ph: '123456789\n@someone', wl_import_csv: 'Import a CSV file', wl_count: '{n} entries',
    wl_added: '{n} added.', wl_nothing: 'They are all on the whitelist already.', wl_removed: '{n} removed.', wl_cleared: 'The whitelist is empty now.',
    wl_unknown: 'Nobody found for these; not added: {list}', wl_csv_none: 'The file holds no user IDs.', wl_csv_bad: 'That file cannot be read; use CSV or plain text.',
    wl_words_title: 'Whitelist words', wl_words_desc: 'Whoever operates the bot replies to someone in the group with one of these words to add or remove them.',
    wl_rules_title: 'Rules the whitelist passes by', wl_rules_desc: 'Media and link cleanup covers media, stickers, emoji, links and hidden links, the link lockdown and the timed media deletion. With the NSFW check unticked their pictures are still looked at, and an explicit one is removed without a penalty.',
    mod_title: 'Moderator list',
    mod_desc: 'Listed members, administrators or not, may reply with the words to warn, ban, unmute, bite and take a warning back here (the bot needs the right to ban). They cannot act on administrators or on one another.',
    mod_note: 'The whitelist words, opening and closing the group, commands and settings stay with whoever operates the bot (its owners, the authorized list). Whoever operates the bot changes this list; it holds at most {max}.',
    mod_add: 'Add members', mod_add_title: 'Edit the moderator list',
    mod_add_desc: 'One per line: an @username or user ID adds, a leading - removes. An @username works once the bot has seen them post; otherwise use the user ID.',
    mod_add_ph: '@someone\n123456789\n-@someone',
    mod_empty_title: 'The list is empty', mod_empty_text: 'Add the members who help you; they may then act on ordinary members with the reply words.',
    mod_remove_title: 'Remove {name} from the moderator list?', mod_remove_text: 'They can no longer act with the reply words.', mod_remove_many_title: 'Remove the {n} selected?',
    mod_done: '{added} added, {removed} removed.', mod_unknown: 'Not found (an @username needs them to have posted where the bot is; or use the user ID): {list}',
    mod_full: 'The list is full ({max}); not added: {list}', mod_gone: 'This member is not on the list any more.', mod_removed: 'Removed: {name}',
    cmd_desc: 'The group\'s "/" command menu and the commands\' aliases. Changes reach Telegram once you press Update menu.',
    cmd_publish: 'Update menu', cmd_list: 'Commands', cmd_list_desc: 'The commands switched on are in the group\'s "/" menu. An alias: a message that is that word alone, or starts with it, works as the command.',
    cmd_shown: 'Shown', cmd_command: 'Command', cmd_alias: 'Alias', cmd_management: 'Management',
    cmd_management_hint: 'The group\'s own menu is shown to every member, management commands included.', cmd_no_alias: 'No alias',
    cmd_set_alias: 'Set alias', cmd_alias_title: 'Alias of /{command}', cmd_alias_text: 'One word, up to {max} characters, no blank, not starting with /.',
    cmd_alias_bad: 'An alias is one word (no blank, not starting with /), up to {max} characters.', cmd_alias_clear: 'Remove alias',
    cmd_alias_saved: 'Alias saved.', cmd_alias_cleared: 'Alias removed.',
    cmd_publish_title: 'Update the Telegram command menu?',
    cmd_publish_text: 'The group\'s "/" menu becomes the {n} commands switched on, for every member to see (management commands switched on included). It shows in about half a minute; Telegram may need a restart.',
    cmd_publish_none: 'No command is switched on: the group\'s own menu is removed and the bot\'s default menu shows again. In about half a minute.',
    cmd_pending: 'Changes not yet on Telegram', cmd_pending_text: 'The group\'s "/" menu changes once you press Update menu.',
    cmd_last: 'Menu last updated: {when} ({who}, {n} commands)', cmd_never: 'This group\'s own menu was never published with the bot; the bot\'s default menu shows.',
    imp_desc: 'Copy the settings of another group you manage into this one.',
    imp_rules: 'Copying replaces this group\'s settings (members\' points, running lotteries, scheduled posts and the authorized list stay; this group\'s cleanup whitelist, its add/remove words and its door settings stay; whatever the source never set stays as it is; card layouts and artwork come along, the card callers, VIP list and titles do not).',
    imp_source: 'Source group', imp_source_help: 'The group to copy the settings from.', imp_choose: 'Choose a group…',
    imp_none_title: 'No other group to import from', imp_none_text: 'You manage this group only. Add the bot to another group and bind it to copy from there.',
    imp_preview: 'Settings to be replaced', imp_preview_desc: '"{from}" → "{to}". What changes in each feature.',
    imp_same: 'Same as here', imp_whole: 'Replaced whole', imp_more: '{n} more', imp_needs_delete: 'Needs the delete right',
    imp_nothing: 'The source group set nothing that can be imported.',
    imp_idle_title: 'The bot can\'t delete messages in this group', imp_idle_text: 'After the import these won\'t work: {list}. Give the bot the right to delete messages first.',
    imp_checks: 'There is no undo, and the import does not check the bot\'s rights here feature by feature (night mode and opening/closing need the right to restrict members, for one); look over the features afterwards.',
    imp_run: 'Import', imp_confirm_title: 'Import the settings of "{from}"?', imp_confirm_text: 'The settings of {n} features replace this group\'s. There is no undo.',
    imp_done: 'Imported {n} settings.', imp_done_idle: 'Imported {n} settings. The bot can\'t delete messages in this group, so {list} won\'t work yet.',
    tag_desc: 'Your own labels for sorting your groups (see My tags). Only you see your tags.',
    tag_title: 'This group\'s tags', tag_title_desc: 'Click a tag to add or remove it.', tag_groups: '{n} groups',
    tag_empty_title: 'No tags yet', tag_empty_text: 'Make one to sort your groups, e.g. Clients.',
    tag_new: 'New tag', tag_new_help: 'Up to {len} characters; it is added to this group. At most {max} tags.', tag_new_ph: 'e.g. Clients',
    tag_create: 'Create and add', tag_full: 'You have {max} tags, the most there may be; delete one in My tags first.', tag_bad: 'A tag\'s name is 1 to {len} characters.',
    tag_added: 'Added "{name}".', tag_removed: 'Removed "{name}".', tag_created: 'Made "{name}" and added it to this group.',
    tag_manage: 'Manage my tags',
    info_desc: 'This group as Telegram has it, asked as the page opens.', info_desc_channel: 'This channel as Telegram has it, asked as the page opens.',
    info_title: 'Details', name: 'Name', chat_id: 'ID', kind: 'Kind', members: 'Members', admins_count: 'Administrators',
    username: 'Public username', description: 'Description', unset: 'Not set', unknown: 'Not available now', status: 'Status', bound: 'Enabled', unbound: 'Not bound',
    kind_group: 'Group', kind_supergroup: 'Supergroup', kind_channel: 'Channel', open_link: 'Open',
    refresh: 'Ask again', act_title: 'Activation record', act_desc: 'Who added the bot, made it an administrator, bound it, and the group\'s owner.',
    act_empty: 'Nothing on record yet (kept since 10-19).', role_added: 'Added the bot', role_promoted: 'Made it an admin', role_bound: 'Bound', role_creator: 'Owner',
    bind_title: 'This group is not enabled yet', bind_text: 'The bot manages the group once it is bound.',
    bind_step1: 'Make the bot an administrator of the group (delete messages, restrict members, invite, pin).',
    bind_step2: 'One of the owners, or someone they authorized, presses Bind this group below, or sends /bind in the group.',
    bind_step2_unowned: 'The group\'s owner presses Bind this group below, or sends /bind in the group.',
    bind_button: 'Bind this group', bound_done: 'Bound; the bot manages this group now.',
  },
};

// ------------------------------------------------------------- helpers ----
/** The settings generator's stylesheet, for the sections drawn with it here. */
function ensureStyle(name, el) {
  if (document.querySelector('link[data-module="' + name + '"]')) return;
  document.head.append(el('link', { rel: 'stylesheet', href: '/pages/' + name + '.css', dataset: { module: name } }));
}
const base = (ctx) => '/api/g/' + encodeURIComponent(ctx.chat) + '/admin';
/** One click's id (`web:<uuid>`), the same while it is retried, a new one once it went through. */
function clickId(ctx) {
  let id = null;
  return { get: () => (id = id || ctx.api.requestId()), done: () => { id = null; } };
}
/** A person's name as listed: their name, else @username, else the words for someone never seen. */
function personName(T, p) {
  if (!p) return '';
  return p.name || (p.username ? '@' + p.username : T('unknown_person'));
}
function personCell(ctx, T, p) {
  const { el } = ctx;
  return el('div', { class: 'adm-person' },
    ctx.ui.avatar(personName(T, p), p.id, 'sm'),
    el('div', { class: 'adm-person-text' },
      el('strong', { class: p.name || p.username ? null : 'muted', text: personName(T, p) }),
      p.name && p.username ? el('small', { text: '@' + p.username }) : null));
}
function idCell(ctx, T, id) {
  const { el } = ctx;
  return el('span', { class: 'adm-id' }, el('code', { class: 'num', text: String(id) }),
    ctx.ui.iconButton({ icon: 'copy', label: T('copy_id'), size: 'sm', onClick: () => ctx.ui.copy(String(id)) }));
}
/** Pasted text as entries: split at blanks, commas, semicolons and 、. */
function splitEntries(text) {
  return String(text || '').split(/[\s,;，、；]+/u).map((s) => s.trim()).filter(Boolean);
}
function listText(ctx, list) {
  return (list || []).join(ctx.lang === 'en' ? ', ' : '、');
}
function backLink(ctx, T) {
  return ctx.el('a', { class: 'adm-back', href: ctx.href('access') }, ctx.icon('arrow-left'), ctx.el('span', { text: T('back_access') }));
}
function setPageTitle(ctx, text) {
  ctx.setTitle(text);
  const group = ctx.group && ctx.group.title;
  document.title = text + (group ? ' · ' + group : '');
}
/** A page's skeleton while it loads; cleared by the caller. */
function loading(ctx, count = 3) {
  ctx.mount.append(ctx.ui.skeleton({ kind: 'rows', count }));
}
function download(ctx, name, text) {
  const blob = new Blob(['﻿' + text], { type: 'text/csv;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = ctx.el('a', { href: url, download: name, hidden: true });
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
function csvCell(value) {
  const text = String(value ?? '');
  return /[",\n\r]/.test(text) ? '"' + text.replace(/"/g, '""') + '"' : text;
}
/** A link row of a card: icon, title, one line, and a count or a chevron. */
function linkRow(ctx, { icon, title, text, href, meta, onClick }) {
  const { el } = ctx;
  const inner = [
    el('span', { class: 'link-icon' }, ctx.icon(icon)),
    el('span', { class: 'link-text' }, el('strong', { text: title }), text ? el('span', { text }) : null),
    meta || null,
    href || onClick ? ctx.icon('chevron-right') : null,
  ];
  if (href) return el('a', { class: 'link-row', href }, inner);
  if (onClick) return el('button', { type: 'button', class: 'link-row', on: { click: onClick } }, inner);
  return el('div', { class: 'link-row adm-static' }, inner);
}

// ------------------------------------------------------------ 控制權限 ----
async function accessPage(ctx) {
  const { ui, el } = ctx;
  const T = ui.translator(TEXTS);
  ensureStyle('settings', el);
  loading(ctx, 4);
  const data = await ctx.api.get(base(ctx) + '/access', { quiet: true });
  if (!ctx.alive()) return;
  ctx.mount.textContent = '';
  ctx.setDescription(T(data.channel ? 'access_desc_channel' : 'access_desc'));
  const owned = !!data.owned;
  const ops = data.operators || { count: 0, people: [] };

  const tree = ui.card({ title: T('who_title'), description: T('who_desc') });
  tree.classList.add('adm-tree');
  tree.body.append(linkRow(ctx, {
    icon: 'crown', title: T(owned ? 'owners' : 'group_owner'), text: T(owned ? 'owners_text' : 'group_owner_text'),
    meta: data.viewer === 'owner' ? ui.pill(T('you_are_owner'), { tone: 'accent' }) : null,
  }));
  if (owned) {
    const names = el('div', { class: 'adm-names' });
    const shown = (ops.people || []).slice(0, 8);
    for (const p of shown) names.append(ui.pill(personName(T, p), { tone: 'outline' }));
    if ((ops.people || []).length > shown.length) names.append(el('span', { class: 'muted', text: T('more_people', { n: ops.people.length - shown.length }) }));
    if (!shown.length) names.append(el('span', { class: 'muted', text: T('operators_empty') }));
    const row = linkRow(ctx, {
      icon: 'user-plus', title: T('operators'), text: T('operators_text'),
      href: ops.editable ? '/p/operators' : null,
      meta: el('span', { class: 'adm-count num', text: T('people_n', { n: ops.count }) }),
    });
    tree.body.append(row);
    const extra = el('div', { class: 'adm-row-extra' }, names);
    if (!ops.editable) extra.append(el('p', { class: 'adm-hint', text: T('operators_view_only') }));
    tree.body.append(extra);
  }
  if (!data.channel) {
    tree.body.append(linkRow(ctx, { icon: 'shield', title: T('admins'), text: T('admins_text') }));
    const m = data.moderators || {};
    tree.body.append(linkRow(ctx, {
      icon: 'shield-check', title: T('moderators'), text: T('moderators_text'), href: ctx.href('moderators'),
      meta: el('span', { class: 'adm-count num', text: T('people_of', { n: m.count || 0, max: m.max || 50 }) }),
    }));
    const w = data.whitelist || {};
    tree.body.append(linkRow(ctx, {
      icon: 'star', title: T('whitelist'), text: T('whitelist_text', { n: w.exempted || 0, rules: w.rules || 8 }), href: ctx.href('whitelist'),
      meta: el('span', { class: 'adm-count num', text: T('people_n', { n: w.count || 0 }) }),
    }));
    const c = data.card || {};
    tree.body.append(linkRow(ctx, {
      icon: 'id-card', title: T('card_callers'), text: c.everyone ? T('card_everyone') : T('card_list', { n: c.callers || 0 }), href: ctx.href('card-callers'),
      meta: c.everyone ? null : el('span', { class: 'adm-count num', text: T('people_n', { n: c.callers || 0 }) }),
    }));
    const doorWho = data.door === 'control' ? T('door_control') : T(owned ? 'door_owner' : 'door_group_owner');
    tree.body.append(linkRow(ctx, { icon: 'door', title: T('door'), text: doorWho }));
  }
  ctx.mount.append(tree);

  if (!data.channel) {
    const holder = el('div', { class: 'adm-door' });
    ctx.mount.append(holder);
    const def = {
      sections: [{
        title: T('door'),
        description: T('door_section_desc'),
        rows: [{
          module: 'linkblock', field: 'door_who', control: 'cards',
          options: [
            { value: 'owner', label: T(owned ? 'door_owner' : 'door_group_owner'), description: T(owned ? 'door_owner_desc' : 'door_group_owner_desc') },
            { value: 'control', label: T('door_control'), description: T('door_control_desc') },
          ],
        }],
      }],
    };
    try {
      await renderSections(ctx, def, holder);
    } catch (error) {
      if (!ctx.alive()) return;
      holder.append(ui.callout({ tone: 'danger', text: error.message }));
    }
    if (!ctx.alive()) return;
  }
  ctx.mount.append(ui.card({ title: T('changers_title'), body: el('p', { class: 'adm-prose', text: T(owned ? 'changers_owned' : 'changers_unowned') }), pad: true }));
}

// -------------------------------------------------------------- 白名單 ----
async function whitelistPage(ctx) {
  const { ui, el } = ctx;
  const T = ui.translator(TEXTS);
  ensureStyle('settings', el);
  setPageTitle(ctx, T('wl_title'));
  ctx.setDescription(T('wl_desc'));
  loading(ctx, 4);
  const data = await ctx.api.get(base(ctx) + '/whitelist', { quiet: true });
  if (!ctx.alive()) return;
  ctx.mount.textContent = '';
  ctx.mount.append(backLink(ctx, T));
  ctx.mount.append(ui.callout({ tone: 'info', text: T('wl_note') }));

  let people = data.people || [];
  let query = '';
  const search = ui.text({ placeholder: T('wl_search'), icon: 'search', clearable: true, onInput: (v) => { query = v; draw(); }, onChange: (v) => { query = v || ''; draw(); } });
  const addBtn = ui.button({ label: T('wl_add'), icon: 'plus', kind: 'primary', size: 'sm', onClick: () => openAdd() });
  const exportBtn = ui.button({ label: T('wl_export'), icon: 'download', kind: 'ghost', size: 'sm', onClick: () => exportCsv() });
  const clearBtn = ui.button({ label: T('wl_clear'), icon: 'eraser', kind: 'danger-ghost', size: 'sm', onClick: () => clearAll() });
  const countEl = el('span', { class: 'adm-count num' });
  const options = {
    rowKey: 'id', pageSize: 25, selectable: true,
    toolbar: [search.el, el('span', { class: 'spacer' }), countEl, exportBtn, clearBtn, addBtn],
    columns: [
      { key: 'name', label: T('member'), sortable: true, sort: (p) => personName(T, p), render: (p) => personCell(ctx, T, p) },
      { key: 'id', label: T('id'), sortable: true, align: 'num', render: (p) => idCell(ctx, T, p.id) },
      { key: 'actions', label: '', align: 'center', width: '56px', render: (p) => ui.iconButton({ icon: 'trash', label: T('wl_remove'), size: 'sm', onClick: () => removeSome([p]) }) },
    ],
    batch: [{ label: T('wl_remove'), icon: 'trash', tone: 'danger', onClick: (keys, rows) => removeSome(rows) }],
    empty: null,
  };
  const table = ui.table(options);
  table.el.classList.add('adm-table');
  ctx.mount.append(el('div', { class: 'adm-section-head' }, el('h2', { text: T('wl_people') }), el('p', { text: T('wl_people_desc') })), table.el);

  function draw() {
    const q = query.trim().toLowerCase().replace(/^@/, '');
    const shown = q ? people.filter((p) => String(p.id).includes(q) || String(p.name || '').toLowerCase().includes(q) || String(p.username || '').toLowerCase().includes(q)) : people;
    options.empty = q
      ? { icon: 'search', title: T('wl_no_match') }
      : { icon: 'star', title: T('wl_empty_title'), text: T('wl_empty_text'), action: { label: T('wl_add'), icon: 'plus', onClick: () => openAdd() } };
    table.setRows(shown);
    countEl.textContent = T('people_n', { n: people.length });
    clearBtn.hidden = !people.length;
    exportBtn.disabled = !people.length;
  }
  draw();

  const change = clickId(ctx);
  async function send(body) {
    const answer = await ctx.api.post(base(ctx) + '/whitelist', Object.assign({ request: change.get() }, body), { quiet: true });
    change.done();
    people = answer.people || [];
    table.clearSelection();
    draw();
    return answer;
  }
  async function removeSome(rows) {
    if (!rows.length) return;
    const ok = await ui.confirm(rows.length === 1
      ? { title: T('wl_remove_title', { name: personName(T, rows[0]) + ' (' + rows[0].id + ')' }), text: T('wl_remove_text'), confirm: T('wl_remove'), tone: 'danger' }
      : { title: T('wl_remove_many_title', { n: rows.length }), text: T('wl_remove_text'), confirm: T('wl_remove_n', { n: rows.length }), tone: 'danger' });
    if (!ok) return;
    try {
      const answer = await send({ remove: rows.map((p) => p.id) });
      ui.toast(T('wl_removed', { n: (answer.removed || []).length }), { tone: 'ok' });
    } catch (error) {
      if (error.status !== 401 && error.status !== 409) ui.toast(error.message, { tone: 'error' });
    }
  }
  async function clearAll() {
    const ok = await ui.confirm({ title: T('wl_clear_title'), text: T('wl_clear_text', { n: people.length }), confirm: T('wl_clear'), tone: 'danger' });
    if (!ok) return;
    try {
      await send({ clear: true });
      ui.toast(T('wl_cleared'), { tone: 'ok' });
    } catch (error) {
      if (error.status !== 401 && error.status !== 409) ui.toast(error.message, { tone: 'error' });
    }
  }
  function exportCsv() {
    const lines = ['user_id,name,username'].concat(people.map((p) => [p.id, p.name || '', p.username ? '@' + p.username : ''].map(csvCell).join(',')));
    download(ctx, 'whitelist-' + ctx.chat + '.csv', lines.join('\r\n') + '\r\n');
  }
  function openAdd() {
    const area = ui.textarea({ rows: 6, placeholder: T('wl_add_ph'), mono: true, onInput: () => sync() });
    const count = el('span', { class: 'adm-hint num' });
    const problem = el('div', { class: 'adm-problem' });
    const file = el('input', { type: 'file', accept: '.csv,.txt,text/csv,text/plain', class: 'sr-only' });
    const pick = ui.button({ label: T('wl_import_csv'), icon: 'upload', kind: 'ghost', size: 'sm', onClick: () => file.click() });
    file.addEventListener('change', () => {
      const chosen = file.files && file.files[0];
      file.value = '';
      if (!chosen) return;
      if (chosen.size > 256 * 1024) { ui.toast(T('wl_csv_bad'), { tone: 'error' }); return; }
      const reader = new FileReader();
      reader.onload = () => {
        const ids = splitEntries(String(reader.result || '')).filter((s) => /^\d+$/.test(s));
        if (!ids.length) { ui.toast(T('wl_csv_none'), { tone: 'warn' }); return; }
        const now = area.get().trim();
        area.set((now ? now + '\n' : '') + ids.join('\n'));
        sync();
      };
      reader.onerror = () => ui.toast(T('wl_csv_bad'), { tone: 'error' });
      reader.readAsText(chosen);
    });
    const submit = ui.button({ label: T('wl_add'), icon: 'plus', kind: 'primary' });
    const cancel = ui.button({ label: ctx.t('cancel'), kind: 'secondary' });
    const body = el('div', { class: 'adm-drawer' }, el('p', { class: 'adm-prose', text: T('wl_add_desc') }), area.el, el('div', { class: 'adm-drawer-tools' }, pick, file, count), problem);
    const drawer = ui.drawer({ title: T('wl_add_title'), body, footer: [cancel, submit] });
    cancel.addEventListener('click', () => drawer.close());
    function sync() {
      const n = splitEntries(area.get()).length;
      count.textContent = n ? T('wl_count', { n }) : '';
      submit.disabled = !n;
    }
    sync();
    const adding = clickId(ctx);
    submit.addEventListener('click', async () => {
      const entries = splitEntries(area.get());
      if (!entries.length) return;
      problem.textContent = '';
      try {
        const answer = await ui.busy(submit, ctx.api.post(base(ctx) + '/whitelist', { add: entries, request: adding.get() }, { quiet: true }));
        adding.done();
        people = answer.people || [];
        draw();
        const added = (answer.added || []).length;
        ui.toast(added ? T('wl_added', { n: added }) : T('wl_nothing'), { tone: added ? 'ok' : 'info' });
        if ((answer.unknown || []).length) {
          area.set(answer.unknown.join('\n'));
          sync();
          problem.append(ui.callout({ tone: 'warn', text: T('wl_unknown', { list: listText(ctx, answer.unknown) }) }));
        } else drawer.close();
      } catch (error) {
        if (error.status === 401 || error.status === 409) return;
        problem.append(ui.callout({ tone: 'danger', text: error.message }));
      }
    });
  }

  // The list's words and the rules it passes its members by: the settings
  // generator, saved through the bot's change_setting.
  const holder = el('div', { class: 'adm-settings' });
  ctx.mount.append(holder);
  const rules = (data.rules || []).map((r) => ({ module: 'cleanup', field: r.field }));
  const def = {
    sections: [
      { title: T('wl_words_title'), description: T('wl_words_desc'), rows: [{ module: 'cleanup', field: 'whitelist_word' }, { module: 'cleanup', field: 'unwhitelist_word' }] },
      { title: T('wl_rules_title'), description: T('wl_rules_desc'), rows: rules },
    ],
  };
  try {
    await renderSections(ctx, def, holder);
  } catch (error) {
    if (!ctx.alive()) return;
    holder.append(ui.callout({ tone: 'danger', text: error.message }));
  }
}

// -------------------------------------------------------- 處置權限名單 ----
async function moderatorsPage(ctx) {
  const { ui, el } = ctx;
  const fmt = ui.fmt;
  const T = ui.translator(TEXTS);
  setPageTitle(ctx, T('mod_title'));
  ctx.setDescription(T('mod_desc'));
  loading(ctx, 3);
  const data = await ctx.api.get(base(ctx) + '/moderators', { quiet: true });
  if (!ctx.alive()) return;
  ctx.mount.textContent = '';
  ctx.mount.append(backLink(ctx, T));
  let people = data.people || [];
  const max = data.max || 50;
  ctx.mount.append(ui.callout({ tone: 'info', text: T('mod_note', { max }) }));
  const addBtn = ui.button({ label: T('mod_add'), icon: 'user-plus', kind: 'primary', size: 'sm', onClick: () => openAdd() });
  const options = {
    rowKey: 'id', pageSize: 50, selectable: true,
    toolbar: [el('span', { class: 'adm-count num' }), el('span', { class: 'spacer' }), addBtn],
    columns: [
      { key: 'name', label: T('member'), sortable: true, sort: (p) => personName(T, p), render: (p) => personCell(ctx, T, p) },
      { key: 'id', label: T('id'), align: 'num', render: (p) => idCell(ctx, T, p.id) },
      { key: 'added_at', label: T('added_at'), sortable: true, render: (p) => el('span', { class: 'adm-when', title: fmt.date(p.added_at) }, el('span', { text: fmt.time(p.added_at) }), p.added_by ? el('small', { text: personName(T, p.added_by) }) : null) },
      { key: 'actions', label: '', align: 'center', width: '56px', render: (p) => ui.iconButton({ icon: 'trash', label: T('mod_remove_title', { name: personName(T, p) }), size: 'sm', onClick: () => removeOne(p) }) },
    ],
    batch: [{ label: ctx.t('remove'), icon: 'trash', tone: 'danger', onClick: (keys, rows) => removeMany(rows) }],
    empty: { icon: 'shield-check', title: T('mod_empty_title'), text: T('mod_empty_text'), action: { label: T('mod_add'), icon: 'user-plus', onClick: () => openAdd() } },
  };
  const table = ui.table(options);
  table.el.classList.add('adm-table');
  ctx.mount.append(table.el);
  const countEl = table.el.querySelector('.adm-count');
  function draw() {
    table.setRows(people);
    countEl.textContent = T('people_of', { n: people.length, max });
    addBtn.disabled = false;
  }
  draw();
  const removing = clickId(ctx);
  async function removeOne(p) {
    const ok = await ui.confirm({ title: T('mod_remove_title', { name: personName(T, p) + ' (' + p.id + ')' }), text: T('mod_remove_text'), confirm: ctx.t('remove'), tone: 'danger' });
    if (!ok) return;
    try {
      const answer = await ctx.api.post(base(ctx) + '/moderators/remove', { user: p.id, request: removing.get() }, { quiet: true });
      removing.done();
      people = answer.people || [];
      draw();
      ui.toast(answer.removed ? T('mod_removed', { name: personName(T, p) }) : T('mod_gone'), { tone: answer.removed ? 'ok' : 'warn' });
    } catch (error) {
      if (error.status !== 401 && error.status !== 409) ui.toast(error.message, { tone: 'error' });
    }
  }
  const batch = clickId(ctx);
  async function removeMany(rows) {
    if (!rows.length) return;
    const ok = await ui.confirm({ title: T('mod_remove_many_title', { n: rows.length }), text: T('mod_remove_text'), confirm: ctx.t('remove'), tone: 'danger' });
    if (!ok) return;
    await apply(rows.map((p) => '-' + p.id), batch);
  }
  async function apply(entries, click, problem) {
    try {
      const answer = await ctx.api.post(base(ctx) + '/moderators', { entries, request: click.get() }, { quiet: true });
      click.done();
      people = answer.people || [];
      table.clearSelection();
      draw();
      ui.toast(T('mod_done', { added: (answer.added || []).length, removed: (answer.removed || []).length }), { tone: 'ok' });
      const notes = [];
      if ((answer.unknown || []).length) notes.push(T('mod_unknown', { list: listText(ctx, answer.unknown) }));
      if ((answer.full || []).length) notes.push(T('mod_full', { max, list: listText(ctx, answer.full) }));
      if (notes.length && problem) for (const text of notes) problem.append(ui.callout({ tone: 'warn', text }));
      else for (const text of notes) ui.toast(text, { tone: 'warn', duration: 9000 });
      return answer;
    } catch (error) {
      if (error.status === 401 || error.status === 409) return null;
      if (problem) problem.append(ui.callout({ tone: 'danger', text: error.message }));
      else ui.toast(error.message, { tone: 'error' });
      return null;
    }
  }
  function openAdd() {
    const area = ui.textarea({ rows: 6, placeholder: T('mod_add_ph'), mono: true, onInput: () => sync() });
    const problem = el('div', { class: 'adm-problem' });
    const submit = ui.button({ label: ctx.t('save'), icon: 'check', kind: 'primary' });
    const cancel = ui.button({ label: ctx.t('cancel'), kind: 'secondary' });
    const drawer = ui.drawer({ title: T('mod_add_title'), body: el('div', { class: 'adm-drawer' }, el('p', { class: 'adm-prose', text: T('mod_add_desc') }), area.el, problem), footer: [cancel, submit] });
    cancel.addEventListener('click', () => drawer.close());
    const sync = () => { submit.disabled = !area.get().trim(); };
    sync();
    const click = clickId(ctx);
    submit.addEventListener('click', async () => {
      const lines = area.get().split(/\n/).map((s) => s.trim()).filter(Boolean);
      if (!lines.length) return;
      problem.textContent = '';
      const answer = await ui.busy(submit, apply(lines, click, problem));
      if (answer && !(answer.unknown || []).length && !(answer.full || []).length) drawer.close();
    });
  }
}

// ------------------------------------------------------------ 群組指令 ----
async function commandsPage(ctx) {
  const { ui, el } = ctx;
  const T = ui.translator(TEXTS);
  ctx.setDescription(T('cmd_desc'));
  loading(ctx, 4);
  let data = await ctx.api.get(base(ctx) + '/commands', { quiet: true });
  if (!ctx.alive()) return;
  ctx.mount.textContent = '';
  let pending = false;
  const maxAlias = data.max_alias || 16;
  const publishBtn = ui.button({ label: T('cmd_publish'), icon: 'refresh', kind: 'primary', size: 'sm', onClick: () => publish() });
  if (ctx.header.actions) ctx.header.actions.append(publishBtn);
  const status = el('div', { class: 'adm-status' });
  ctx.mount.append(status);
  function drawStatus() {
    status.textContent = '';
    if (pending) status.append(ui.callout({ tone: 'warn', title: T('cmd_pending'), text: T('cmd_pending_text'), action: { label: T('cmd_publish'), icon: 'refresh', onClick: () => publish() } }));
    const p = data.published;
    status.append(ui.callout({ tone: 'info', icon: 'clock', text: p ? T('cmd_last', { when: ui.fmt.date(p.at), who: personName(T, p.by), n: p.commands ?? '—' }) : T('cmd_never') }));
  }
  const rows = new Map();
  const list = ui.card({ title: T('cmd_list'), description: T('cmd_list_desc') });
  list.classList.add('adm-commands');
  const head = el('div', { class: 'adm-cmd-head', 'aria-hidden': 'true' }, el('span', { text: T('cmd_command') }), el('span', { text: T('cmd_alias') }), el('span', { text: T('cmd_shown') }));
  list.body.append(head);
  for (const c of data.commands || []) {
    const row = el('div', { class: 'adm-cmd' });
    list.body.append(row);
    rows.set(c.command, row);
  }
  ctx.mount.append(list);
  function drawRow(c) {
    const row = rows.get(c.command);
    if (!row) return;
    row.textContent = '';
    row.classList.toggle('is-off', !c.shown);
    const sw = ui.switch({ checked: !!c.shown, label: '/' + c.command, onChange: (on) => toggle(c, on, sw) });
    const name = el('div', { class: 'adm-cmd-name' },
      el('code', { text: '/' + c.command }),
      el('span', { class: 'adm-cmd-desc', text: c.description }),
      c.management ? ui.pill(T('cmd_management'), { tone: 'warn' }) : null);
    if (c.management) name.title = T('cmd_management_hint');
    let alias;
    if (!c.aliasable) alias = el('span', { class: 'muted adm-cmd-noalias', text: T('cmd_no_alias') });
    else if (c.alias) {
      alias = el('div', { class: 'adm-cmd-alias' },
        el('button', { type: 'button', class: 'code-chip', title: T('cmd_set_alias'), on: { click: () => editAlias(c) } }, el('span', { text: c.alias }), ctx.icon('edit')),
        ui.iconButton({ icon: 'x', label: T('cmd_alias_clear'), size: 'sm', onClick: () => clearAlias(c) }));
    } else alias = ui.button({ label: T('cmd_set_alias'), icon: 'tag', kind: 'ghost', size: 'sm', onClick: () => editAlias(c) });
    row.append(name, el('div', { class: 'adm-cmd-aliascell' }, alias), el('div', { class: 'adm-cmd-switch' }, sw.el));
  }
  function drawAll() { for (const c of data.commands || []) drawRow(c); drawStatus(); }
  drawAll();
  function take(answer) {
    if (answer && Array.isArray(answer.commands)) data.commands = answer.commands;
    drawAll();
  }
  let busy = false;
  async function toggle(c, on, sw) {
    if (busy) { sw.set(!on); return; }
    busy = true;
    sw.setBusy(true);
    try {
      const answer = await ctx.api.post(base(ctx) + '/commands/shown', { command: c.command, shown: on }, { quiet: true });
      pending = true;
      take(answer);
    } catch (error) {
      sw.set(!on);
      if (error.status !== 401 && error.status !== 409) ui.toast(error.message, { tone: 'error' });
    } finally {
      busy = false;
      sw.setBusy(false);
    }
  }
  async function editAlias(c) {
    const word = await ui.prompt({
      title: T('cmd_alias_title', { command: c.command }), text: T('cmd_alias_text', { max: maxAlias }), label: T('cmd_alias'),
      value: c.alias || '', confirm: ctx.t('save'),
      validate: (v) => (!v || Array.from(v).length > maxAlias || /\s/.test(v) || v.startsWith('/') ? T('cmd_alias_bad', { max: maxAlias }) : null),
    });
    if (word === null || word === (c.alias || '')) return;
    try {
      take(await ctx.api.post(base(ctx) + '/commands/alias', { command: c.command, alias: word }, { quiet: true }));
      ui.toast(T('cmd_alias_saved'), { tone: 'ok' });
    } catch (error) {
      if (error.status !== 401 && error.status !== 409) ui.toast(error.message, { tone: 'error' });
    }
  }
  async function clearAlias(c) {
    try {
      take(await ctx.api.post(base(ctx) + '/commands/alias', { command: c.command, alias: null }, { quiet: true }));
      ui.toast(T('cmd_alias_cleared'), { tone: 'ok' });
    } catch (error) {
      if (error.status !== 401 && error.status !== 409) ui.toast(error.message, { tone: 'error' });
    }
  }
  const click = clickId(ctx);
  async function publish() {
    const n = (data.commands || []).filter((c) => c.shown).length;
    const ok = await ui.confirm({ title: T('cmd_publish_title'), text: n ? T('cmd_publish_text', { n }) : T('cmd_publish_none'), confirm: T('cmd_publish') });
    if (!ok) return;
    try {
      const answer = await ui.busy(publishBtn, ctx.api.post(base(ctx) + '/commands/publish', { request: click.get() }, { quiet: true }));
      click.done();
      data = Object.assign(data, answer);
      pending = false;
      drawAll();
      ui.toast(answer.message || T('cmd_publish'), { tone: 'ok' });
    } catch (error) {
      if (error.status !== 401 && error.status !== 409) ui.toast(error.message, { tone: 'error' });
    }
  }
}

// ------------------------------------------------------------ 導入配置 ----
async function importPage(ctx) {
  const { ui, el } = ctx;
  const T = ui.translator(TEXTS);
  ctx.setDescription(T('imp_desc'));
  loading(ctx, 2);
  const data = await ctx.api.get(base(ctx) + '/import', { quiet: true });
  if (!ctx.alive()) return;
  ctx.mount.textContent = '';
  ctx.mount.append(ui.callout({ tone: 'info', text: T('imp_rules') }));
  const sources = data.sources || [];
  if (!sources.length) {
    ctx.mount.append(ui.card({ body: ui.empty({ icon: 'import', title: T('imp_none_title'), text: T('imp_none_text'), action: { label: ctx.t('all_groups'), icon: 'grid', href: '/p/groups', kind: 'secondary' } }) }));
    return;
  }
  const picker = ui.select({
    options: sources.map((s) => ({ value: String(s.id), label: s.title || String(s.id), hint: String(s.id) })),
    value: null, placeholder: T('imp_choose'), searchable: sources.length > 6, label: T('imp_source'),
    onChange: (v) => preview(v),
  });
  const choose = ui.card({});
  choose.body.append(ui.field({ label: T('imp_source'), help: T('imp_source_help'), control: picker }).el);
  ctx.mount.append(choose);
  const result = el('div', { class: 'adm-import' });
  ctx.mount.append(result);
  let seq = 0;
  async function preview(source) {
    const mine = ++seq;
    result.textContent = '';
    if (!source) return;
    result.append(ui.skeleton({ kind: 'rows', count: 4 }));
    let plan;
    try {
      plan = await ctx.api.get(base(ctx) + '/import/' + encodeURIComponent(source), { quiet: true });
    } catch (error) {
      if (mine !== seq || !ctx.alive()) return;
      result.textContent = '';
      if (error.status !== 401) result.append(ui.callout({ tone: 'danger', text: error.message }));
      return;
    }
    if (mine !== seq || !ctx.alive()) return;
    result.textContent = '';
    const modules = (plan.modules || []).slice().sort((a, b) => (b.fields.length + b.more) - (a.fields.length + a.more));
    if ((plan.idle || []).length) result.append(ui.callout({ tone: 'danger', title: T('imp_idle_title'), text: T('imp_idle_text', { list: listText(ctx, plan.idle) }) }));
    const card = ui.card({ title: T('imp_preview'), description: T('imp_preview_desc', { from: (plan.source && plan.source.title) || source, to: (plan.target && plan.target.title) || (ctx.group && ctx.group.title) || '' }) });
    if (!modules.length) card.body.append(el('p', { class: 'adm-prose adm-pad', text: T('imp_nothing') }));
    for (const m of modules) {
      const chips = el('div', { class: 'adm-chips' });
      if (m.known && !m.fields.length && !m.more) chips.append(el('span', { class: 'muted', text: T('imp_same') }));
      else if (!m.known) chips.append(ui.pill(T('imp_whole'), { tone: 'outline' }));
      for (const f of m.fields.slice(0, 8)) chips.append(ui.pill(f, { tone: 'neutral' }));
      const rest = Math.max(0, m.fields.length - 8) + (m.more || 0);
      if (rest) chips.append(el('span', { class: 'muted', text: T('imp_more', { n: rest }) }));
      const row = el('div', { class: 'adm-import-row' + (m.idle ? ' is-idle' : '') },
        el('div', { class: 'adm-import-name' }, el('strong', { text: m.name }), m.idle ? ui.pill(T('imp_needs_delete'), { tone: 'danger' }) : null),
        chips);
      card.body.append(row);
    }
    result.append(card);
    result.append(ui.callout({ tone: 'warn', text: T('imp_checks') }));
    const run = ui.button({ label: T('imp_run'), icon: 'import', kind: 'primary', disabled: !modules.length });
    result.append(el('div', { class: 'adm-actions' }, run));
    const click = clickId(ctx);
    run.addEventListener('click', async () => {
      const from = (plan.source && plan.source.title) || source;
      const ok = await ui.confirm({ title: T('imp_confirm_title', { from }), text: T('imp_confirm_text', { n: modules.length }), confirm: T('imp_run'), tone: 'danger' });
      if (!ok) return;
      try {
        const answer = await ui.busy(run, ctx.api.post(base(ctx) + '/import/' + encodeURIComponent(source), { request: click.get() }, { quiet: true }));
        click.done();
        const idle = answer.idle || [];
        ui.toast(idle.length ? T('imp_done_idle', { n: answer.copied, list: listText(ctx, idle) }) : T('imp_done', { n: answer.copied }), { tone: idle.length ? 'warn' : 'ok', duration: idle.length ? 9000 : undefined });
        try { await ctx.refreshGroup(); } catch (_) { /* the sidebar's dots wait for the next load */ }
        if (ctx.alive()) preview(source);
      } catch (error) {
        if (error.status !== 401 && error.status !== 409) ui.toast(error.message, { tone: 'error' });
      }
    });
  }
}

// ------------------------------------------------------------ 群組標籤 ----
async function tagsPage(ctx) {
  const { ui, el } = ctx;
  const T = ui.translator(TEXTS);
  ctx.setDescription(T('tag_desc'));
  loading(ctx, 2);
  let data = await ctx.api.get(base(ctx) + '/tags', { quiet: true });
  if (!ctx.alive()) return;
  ctx.mount.textContent = '';
  const maxLen = data.max_name || 16;
  const maxTags = data.max || 20;
  const chips = el('div', { class: 'adm-tags', role: 'group', 'aria-label': T('tag_title') });
  const card = ui.card({ title: T('tag_title'), description: T('tag_title_desc'), actions: [ui.button({ label: T('tag_manage'), icon: 'tag', kind: 'ghost', size: 'sm', href: '/p/my-tags' })], body: chips, pad: true });
  ctx.mount.append(card);
  const name = ui.text({ placeholder: T('tag_new_ph'), maxlength: maxLen });
  const create = ui.button({ label: T('tag_create'), icon: 'plus', kind: 'primary', size: 'sm' });
  const form = ui.field({ label: T('tag_new'), help: T('tag_new_help', { len: maxLen, max: maxTags }), control: el('div', { class: 'adm-inline' }, name.el, create) });
  const newCard = ui.card({ body: form.el });
  ctx.mount.append(newCard);
  function draw() {
    chips.textContent = '';
    const tags = data.tags || [];
    if (!tags.length) chips.append(ui.empty({ icon: 'tag', title: T('tag_empty_title'), text: T('tag_empty_text'), compact: true }));
    for (const tag of tags) {
      const b = el('button', { type: 'button', class: 'chip adm-tag', 'aria-pressed': String(!!tag.on), title: T('tag_groups', { n: tag.groups }) },
        tag.on ? ctx.icon('check', 'icon-xs') : null, el('span', { text: tag.name }), el('small', { class: 'num', text: String(tag.groups) }));
      b.addEventListener('click', () => toggle(tag, b));
      chips.append(b);
    }
    const full = tags.length >= maxTags;
    create.disabled = full;
    name.input.disabled = full;
    form.setHelp(full ? T('tag_full', { max: maxTags }) : T('tag_new_help', { len: maxLen, max: maxTags }));
  }
  draw();
  async function toggle(tag, b) {
    if (b.disabled) return;
    b.disabled = true;
    try {
      data = await ctx.api.post(base(ctx) + '/tags/' + encodeURIComponent(tag.id), { on: !tag.on }, { quiet: true });
      draw();
      ui.toast(T(tag.on ? 'tag_removed' : 'tag_added', { name: tag.name }), { tone: 'ok', duration: 1800 });
    } catch (error) {
      b.disabled = false;
      if (error.status !== 401 && error.status !== 409) ui.toast(error.message, { tone: 'error' });
    }
  }
  async function submit() {
    const value = name.get().trim();
    form.setError('');
    if (!value || Array.from(value).length > maxLen) { form.setError(T('tag_bad', { len: maxLen })); return; }
    try {
      data = await ui.busy(create, ctx.api.post(base(ctx) + '/tags', { name: value }, { quiet: true }));
      name.set('');
      draw();
      ui.toast(T('tag_created', { name: value }), { tone: 'ok' });
    } catch (error) {
      if (error.status !== 401 && error.status !== 409) form.setError(error.message);
    }
  }
  create.addEventListener('click', submit);
  name.input.addEventListener('keydown', (e) => { if (e.key === 'Enter' && !e.isComposing) { e.preventDefault(); submit(); } });
}

// ------------------------------------------------------------ 群組資訊 ----
async function infoPage(ctx) {
  const { ui, el } = ctx;
  const T = ui.translator(TEXTS);
  const refresh = ui.button({ label: T('refresh'), icon: 'refresh', kind: 'secondary', size: 'sm', onClick: () => load(true) });
  if (ctx.header.actions) ctx.header.actions.append(refresh);
  async function load(again) {
    ctx.mount.textContent = '';
    loading(ctx, 4);
    let info;
    try {
      info = await (again ? ui.busy(refresh, ctx.api.get(base(ctx) + '/info', { quiet: true })) : ctx.api.get(base(ctx) + '/info', { quiet: true }));
    } catch (error) {
      if (!ctx.alive() || error.status === 401) return;
      ctx.mount.textContent = '';
      ctx.mount.append(ui.card({ body: ui.empty({ icon: 'alert-circle', title: ctx.t('load_failed'), text: error.message, action: { label: ctx.t('retry'), icon: 'refresh', onClick: () => load(true) } }) }));
      return;
    }
    if (!ctx.alive()) return;
    draw(info);
  }
  function draw(info) {
    ctx.mount.textContent = '';
    const channel = info.kind === 'channel';
    ctx.setDescription(T(channel ? 'info_desc_channel' : 'info_desc'));
    if (!info.bound) ctx.mount.append(bindCard(info));
    const card = ui.card({ title: T('info_title') });
    const row = (label, value, wide) => card.body.append(ui.field({ label, control: value, wide }).el);
    const quiet = (text) => el('span', { class: 'muted', text });
    row(T('name'), el('strong', { class: 'adm-value', text: info.title || '—' }));
    row(T('chat_id'), idCell(ctx, T, info.id));
    row(T('kind'), el('span', { class: 'adm-value', text: T('kind_' + (channel ? 'channel' : info.kind === 'group' ? 'group' : 'supergroup')) }));
    row(T('status'), ui.pill(T(info.bound ? 'bound' : 'unbound'), { tone: info.bound ? 'ok' : 'warn', dot: true }));
    row(T('members'), info.members === null || info.members === undefined ? quiet(T('unknown')) : el('span', { class: 'adm-value num', text: ui.fmt.number(info.members) }));
    row(T('admins_count'), info.admins === null || info.admins === undefined ? quiet(T('unknown')) : el('span', { class: 'adm-value num', text: ui.fmt.number(info.admins) }));
    row(T('username'), info.username
      ? el('a', { class: 'adm-link', href: 'https://t.me/' + encodeURIComponent(info.username), target: '_blank', rel: 'noopener noreferrer' }, el('span', { text: '@' + info.username }), ctx.icon('external', 'icon-xs'))
      : quiet(T('unset')));
    if (info.description) row(T('description'), el('p', { class: 'adm-desc', text: info.description }), true);
    else row(T('description'), quiet(T('unset')));
    ctx.mount.append(card);
    const acts = ui.card({ title: T('act_title'), description: T('act_desc') });
    const list = el('ul', { class: 'adm-acts' });
    for (const a of info.activators || []) {
      const role = ['added', 'promoted', 'bound', 'creator'].includes(a.role) ? T('role_' + a.role) : a.role;
      list.append(el('li', {}, personCell(ctx, T, a), ui.pill(role, { tone: a.role === 'creator' ? 'accent' : 'outline' }), idCell(ctx, T, a.id)));
    }
    acts.body.append(list.children.length ? list : ui.empty({ icon: 'list', text: T('act_empty'), compact: true }));
    ctx.mount.append(acts);
  }
  function bindCard(info) {
    const steps = el('ol', { class: 'steps-inline' }, el('li', { text: T('bind_step1') }), el('li', { text: T(info.owned === false ? 'bind_step2_unowned' : 'bind_step2') }));
    const go = ui.button({ label: T('bind_button'), icon: 'link', kind: 'primary' });
    const click = clickId(ctx);
    go.addEventListener('click', async () => {
      try {
        const answer = await ui.busy(go, ctx.api.post(base(ctx) + '/bind', { request: click.get() }, { quiet: true }));
        click.done();
        ui.toast(T('bound_done'), { tone: 'ok' });
        try { await ctx.refreshGroup(); } catch (_) { /* the overview catches up on the next load */ }
        if (ctx.alive()) draw(answer);
      } catch (error) {
        if (error.status !== 401 && error.status !== 409) ui.toast(error.message, { tone: 'error', duration: 9000 });
      }
    });
    return ui.card({ title: T('bind_title'), description: T('bind_text'), body: el('div', { class: 'adm-bind' }, steps, el('div', { class: 'adm-actions' }, go)), pad: true });
  }
  await load(false);
}

export default {
  pages: {
    access: { render: accessPage },
    whitelist: { render: whitelistPage },
    moderators: { render: moderatorsPage },
    commands: { render: commandsPage },
    import: { render: importPage },
    tags: { render: tagsPage },
    info: { render: infoPage },
  },
};
