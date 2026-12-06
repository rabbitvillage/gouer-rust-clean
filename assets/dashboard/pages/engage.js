// 網頁後台「互動」頁面模組 (1.1 補五十五第二階段, 10-21): 積分管理 (points-ledger),
// 邀請連結名單 (invite-links), 統計 (stats) and 反應測試 (reaction). Every figure
// comes from /api/g/{chat}/engage/… and every change goes through the bot's own
// function there (the proposal and its confirmation by the proposer only, 清空,
// 重置連結, a test started, a ban proposed and confirmed), so permissions,
// checks and their words are the bot's. What Telegram does next is queued:
// the page says "queued", never "done", for those.
//
// Interface: export default { pages: { "<page>": { render(ctx) } } }; ctx and
// the components (ctx.ui) are /app.js's. Styles: /pages/engage.css (eg-*).
import { renderSections } from '/pages/settings.js';

const TEXTS = {
  'zh-TW': {
    no_group: '先選一個群組。', refresh: '重新整理', search: '搜尋名字、@用戶名或編號…', no_match: '沒有符合「{q}」的成員。',
    member: '成員', you: '（我）', none: '—', queued_note: '已排入，Telegram 會依序處理。', close: '關閉', back: '返回',
    pl_desc: '查詢群組成員的積分、加減積分（建立後要再確認一次），以及所有管理員的調整紀錄。', pl_settings: '積分設定',
    pl_off_title: '積分功能目前關閉', pl_off_text: '可以查看餘額與紀錄，但開啟積分後才能加減積分。', pl_open_settings: '前往積分設定',
    pl_tab_balances: '成員餘額', pl_tab_history: '調整紀錄', pl_rank: '名次', pl_messages: '獲分發言', pl_balance: '餘額',
    pl_adjust: '加減積分', pl_adjust_one: '調整', pl_clear: '清空資料',
    pl_empty_title: '還沒有成員有積分', pl_empty_text: '成員簽到、發言或被邀請進群後就會出現在這裡；也可以直接替成員加積分。',
    pl_clear_title: '清空本群所有積分？',
    pl_clear_text: '此操作將清空本群所有成員的積分餘額與積分紀錄（含簽到連續天數），不可恢復！抽獎活動、邀請統計與積分設定不受影響。',
    pl_clear_confirm: '清空資料', pl_cleared: '已清空 {n} 位成員的積分。',
    h_time: '時間', h_target: '對象', h_delta: '增減', h_state: '狀態', h_change: '餘額', h_actor: '發起人',
    h_empty_title: '還沒有調整紀錄', h_empty_text: '用「加減積分」替成員調整後，所有管理員的紀錄都會列在這裡。',
    st_pending: '待確認', st_done: '已完成', st_cancelled: '已取消', st_expired: '已逾時',
    h_confirm: '確認', h_cancel: '取消', h_confirmed: '已確認：{before} → {after}', h_cancelled_one: '已取消這次調整。',
    adj_title: '加減積分', adj_desc: '先建立調整，再確認一次才會真的改積分；5 分鐘內沒確認會自動失效。',
    adj_who: '選擇成員', adj_id: '成員編號', adj_id_ph: '例如 123456789', adj_find: '查找', adj_id_bad: '請輸入成員的數字編號。',
    adj_recent: '最近發言或進出的成員', adj_recent_empty: '最近沒有成員發言或進出。', adj_more: '更多', adj_prev: '上一頁',
    adj_change_member: '更換成員', adj_balance: '目前餘額', adj_delta: '本次增減', adj_delta_help: '正數加分、負數扣分；單次最多十億點。',
    adj_delta_ph: '例如 50 或 -20', adj_after: '調整後：{before} → {after}', adj_negative: '扣完會小於 0：機器人會拒絕這次調整。',
    adj_submit: '建立調整', adj_need: '先選成員並填好增減的點數。', adj_off: '積分功能關閉時不能加減積分。',
    adj_confirm_title: '確認調整積分？', adj_confirm_text: '{name}（{id}）{delta} 點；目前 {before}，確認後 {after}。確認以當下的最新餘額計算。',
    adj_confirm: '確認調整', adj_cancel_it: '取消這次調整', adj_done: '已調整：{before} → {after}', adj_cancelled: '已取消這次調整。',
    inv_desc: '每位成員的專屬邀請連結與邀請人數；可以匯出、清空邀請數或重置所有連結。', inv_settings: '邀請連結設定',
    inv_off_title: '邀請連結目前關閉', inv_off_text: '成員現在不能用 /link 取得專屬連結；名單與統計仍會保留。',
    inv_links: '已生成連結', inv_invited: '總邀請人數', inv_expire: '連結期限', inv_limit: '每條上限', inv_never: '永不過期',
    inv_days: '{n} 天', inv_unlimited: '不限', inv_people: '{n} 人', inv_link: '專屬連結', inv_created: '建立時間', inv_expires: '到期',
    inv_count: '邀請數', inv_no_link: '連結已重置', inv_expired: '已過期', inv_copy: '複製連結',
    inv_since: '進群、退群與邀請從 2026-09-26 起才有紀錄。同一位成員只在第一次進群時算一次邀請。',
    inv_empty_title: '還沒有人領取邀請連結', inv_empty_text: '成員在群裡傳送 /link 就會拿到自己的專屬連結。',
    inv_export: '匯出 CSV', inv_exported: '已匯出 {n} 筆。', inv_reset: '重置連結', inv_clear: '清空邀請數',
    inv_reset_title: '重置所有專屬連結？',
    inv_reset_text: '{n} 條專屬連結會被撤銷，成員要重新傳送 /link 取得新連結（邀請人數保留）。撤銷會排入佇列，由 Telegram 依序處理。',
    inv_reset_done: '已排入：撤銷 {n} 條連結。', inv_reset_none: '目前沒有專屬連結需要撤銷。',
    inv_clear_title: '清空所有邀請數？', inv_clear_text: '所有成員的邀請人數歸零（連結照常可用，進退群紀錄保留），不可恢復。', inv_cleared: '已清空邀請數。',
    st_desc: '群組的發言、邀請與進退群統計，依統計時區計算；排名列前 20 名。', st_settings: '統計設定',
    st_g_speech: '發言', st_g_invites: '邀請', st_g_members: '進退群', st_total: '合計', st_total_7: '7 日合計',
    st_msgs: '{n} 條', st_people: '{n} 人', st_empty: '暫無資料', st_all_time: '累計（自上次清空邀請數起）',
    st_joined: '進群', st_left: '退群', st_since: '進群、退群與邀請從 2026-09-26 起才有紀錄。',
    st_moves_more: '只列最近 50 筆。', st_bar: '{label}：{value}', st_tz: '統計時區 {tz}',
    rx_desc: '在群裡發一題算術題，30 秒內記錄每個人第一次回答的速度；太快的回答列為待人工檢視，由你決定是否處置。',
    rx_start: '在本群發起測試', rx_start_title: '在本群發起反應測試？',
    rx_start_text: '機器人會在群裡發一題算術題（6 個選項、30 秒）；送達後開始計時。同一個群同時只能有一個進行中的測試。',
    rx_start_confirm: '發起測試', rx_started: '已安排群組反應測試，發送確認後開始計時。',
    rx_need_admin: '機器人不是這個群的管理員：要先把機器人設為管理員，才能發起測試與處置。',
    rx_note: '時間以伺服器收到事件計算，受網路影響；不會自動封禁。速度只作人工判讀線索。',
    rx_id: '編號', rx_state: '狀態', rx_started_at: '開始時間', rx_answers: '回答', rx_correct: '答對', rx_suspects: '待人工檢視',
    rx_empty_title: '還沒有反應測試', rx_empty_text: '按「在本群發起測試」，機器人會在群裡出一題算術題。',
    rx_title: '反應測試 · {id}', rx_question: '題目', rx_q: '{a} + {b} = {answer}', rx_rank: '名次', rx_time: '用時',
    rx_result: '結果', rx_flag: '標記', rx_ms: '{n} ms', rx_no_time: '時間無法判定', rx_right: '答對', rx_wrong: '答錯',
    rx_suspect: '待檢視', rx_no_answers: '還沒有人回答。', rx_review_ban: '檢視全部嫌疑後封禁', rx_review_bl: '檢視加入共享黑名單',
    rx_review_one: '檢視封禁', rx_mine: '我的處置提案', rx_kind_ban: '封禁所列帳號', rx_kind_blacklist: '加入共享黑名單',
    rx_targets: '{n} 人', rx_status: '處理狀態', rx_delete: '刪除紀錄', rx_delete_title: '刪除這筆反應測試紀錄？',
    rx_delete_text: '會從列表移除，群裡的題目訊息也一併刪除；答題與處置紀錄仍保留在資料庫。', rx_deleted: '已刪除這筆反應測試紀錄。',
    rx_review_hint: '請先核對名單。執行時會再次檢查權限，並跳過自己與管理員。', rx_expires: '確認五分鐘內有效（到 {time}）。',
    rx_shared_title: '共享黑名單會影響所有群組',
    rx_shared_text: '加入共享黑名單的帳號，在所有使用這套機器人、並開啟共享黑名單的群組都會被擋下，不只這個群。',
    rx_shared_confirm_title: '確定加入共享黑名單？', rx_shared_confirm_text: '{n} 個帳號會加入所有群組共用的黑名單。',
    rx_confirm: '確認處理以上名單', rx_cancel: '取消提案', rx_queued: '已確認處理名單，處置已排入佇列。', rx_cancelled: '已取消這個提案。',
    rx_job_state: '處理結果', rx_error: '原因', rx_refresh_status: '更新處理狀態', rx_back_test: '返回測試紀錄',
    rx_live: '測試進行中，畫面會自動更新。',
  },
  'zh-CN': {
    no_group: '先选一个群组。', refresh: '刷新', search: '搜索名字、@用户名或编号…', no_match: '没有符合「{q}」的成员。',
    member: '成员', you: '（我）', none: '—', queued_note: '已排入，Telegram 会按顺序处理。', close: '关闭', back: '返回',
    pl_desc: '查询群组成员的积分、加减积分（创建后要再确认一次），以及所有管理员的调整记录。', pl_settings: '积分设置',
    pl_off_title: '积分功能当前关闭', pl_off_text: '可以查看余额与记录，但开启积分后才能加减积分。', pl_open_settings: '前往积分设置',
    pl_tab_balances: '成员余额', pl_tab_history: '调整记录', pl_rank: '名次', pl_messages: '获分发言', pl_balance: '余额',
    pl_adjust: '加减积分', pl_adjust_one: '调整', pl_clear: '清空数据',
    pl_empty_title: '还没有成员有积分', pl_empty_text: '成员签到、发言或被邀请进群后就会出现在这里；也可以直接替成员加积分。',
    pl_clear_title: '清空本群所有积分？',
    pl_clear_text: '此操作将清空本群所有成员的积分余额与积分记录（含签到连续天数），不可恢复！抽奖活动、邀请统计与积分设置不受影响。',
    pl_clear_confirm: '清空数据', pl_cleared: '已清空 {n} 位成员的积分。',
    h_time: '时间', h_target: '对象', h_delta: '增减', h_state: '状态', h_change: '余额', h_actor: '发起人',
    h_empty_title: '还没有调整记录', h_empty_text: '用「加减积分」替成员调整后，所有管理员的记录都会列在这里。',
    st_pending: '待确认', st_done: '已完成', st_cancelled: '已取消', st_expired: '已超时',
    h_confirm: '确认', h_cancel: '取消', h_confirmed: '已确认：{before} → {after}', h_cancelled_one: '已取消这次调整。',
    adj_title: '加减积分', adj_desc: '先创建调整，再确认一次才会真的改积分；5 分钟内没确认会自动失效。',
    adj_who: '选择成员', adj_id: '成员编号', adj_id_ph: '例如 123456789', adj_find: '查找', adj_id_bad: '请输入成员的数字编号。',
    adj_recent: '最近发言或进出的成员', adj_recent_empty: '最近没有成员发言或进出。', adj_more: '更多', adj_prev: '上一页',
    adj_change_member: '更换成员', adj_balance: '当前余额', adj_delta: '本次增减', adj_delta_help: '正数加分、负数扣分；单次最多十亿点。',
    adj_delta_ph: '例如 50 或 -20', adj_after: '调整后：{before} → {after}', adj_negative: '扣完会小于 0：机器人会拒绝这次调整。',
    adj_submit: '创建调整', adj_need: '先选成员并填好增减的点数。', adj_off: '积分功能关闭时不能加减积分。',
    adj_confirm_title: '确认调整积分？', adj_confirm_text: '{name}（{id}）{delta} 点；当前 {before}，确认后 {after}。确认以当下的最新余额计算。',
    adj_confirm: '确认调整', adj_cancel_it: '取消这次调整', adj_done: '已调整：{before} → {after}', adj_cancelled: '已取消这次调整。',
    inv_desc: '每位成员的专属邀请链接与邀请人数；可以导出、清空邀请数或重置所有链接。', inv_settings: '邀请链接设置',
    inv_off_title: '邀请链接当前关闭', inv_off_text: '成员现在不能用 /link 获取专属链接；名单与统计仍会保留。',
    inv_links: '已生成链接', inv_invited: '总邀请人数', inv_expire: '链接期限', inv_limit: '每条上限', inv_never: '永不过期',
    inv_days: '{n} 天', inv_unlimited: '不限', inv_people: '{n} 人', inv_link: '专属链接', inv_created: '创建时间', inv_expires: '到期',
    inv_count: '邀请数', inv_no_link: '链接已重置', inv_expired: '已过期', inv_copy: '复制链接',
    inv_since: '进群、退群与邀请从 2026-09-26 起才有记录。同一位成员只在第一次进群时算一次邀请。',
    inv_empty_title: '还没有人领取邀请链接', inv_empty_text: '成员在群里发送 /link 就会拿到自己的专属链接。',
    inv_export: '导出 CSV', inv_exported: '已导出 {n} 条。', inv_reset: '重置链接', inv_clear: '清空邀请数',
    inv_reset_title: '重置所有专属链接？',
    inv_reset_text: '{n} 条专属链接会被撤销，成员要重新发送 /link 获取新链接（邀请人数保留）。撤销会排入队列，由 Telegram 按顺序处理。',
    inv_reset_done: '已排入：撤销 {n} 条链接。', inv_reset_none: '当前没有专属链接需要撤销。',
    inv_clear_title: '清空所有邀请数？', inv_clear_text: '所有成员的邀请人数归零（链接照常可用，进退群记录保留），不可恢复。', inv_cleared: '已清空邀请数。',
    st_desc: '群组的发言、邀请与进退群统计，按统计时区计算；排名列前 20 名。', st_settings: '统计设置',
    st_g_speech: '发言', st_g_invites: '邀请', st_g_members: '进退群', st_total: '合计', st_total_7: '7 日合计',
    st_msgs: '{n} 条', st_people: '{n} 人', st_empty: '暂无数据', st_all_time: '累计（自上次清空邀请数起）',
    st_joined: '进群', st_left: '退群', st_since: '进群、退群与邀请从 2026-09-26 起才有记录。',
    st_moves_more: '只列最近 50 条。', st_bar: '{label}：{value}', st_tz: '统计时区 {tz}',
    rx_desc: '在群里发一道算术题，30 秒内记录每个人第一次回答的速度；太快的回答列为待人工检查，由你决定是否处置。',
    rx_start: '在本群发起测试', rx_start_title: '在本群发起反应测试？',
    rx_start_text: '机器人会在群里发一道算术题（6 个选项、30 秒）；送达后开始计时。同一个群同时只能有一个进行中的测试。',
    rx_start_confirm: '发起测试', rx_started: '已安排群组反应测试，发送确认后开始计时。',
    rx_need_admin: '机器人不是这个群的管理员：要先把机器人设为管理员，才能发起测试与处置。',
    rx_note: '时间以服务器收到事件计算，受网络影响；不会自动封禁。速度只作人工判断线索。',
    rx_id: '编号', rx_state: '状态', rx_started_at: '开始时间', rx_answers: '回答', rx_correct: '答对', rx_suspects: '待人工检查',
    rx_empty_title: '还没有反应测试', rx_empty_text: '按「在本群发起测试」，机器人会在群里出一道算术题。',
    rx_title: '反应测试 · {id}', rx_question: '题目', rx_q: '{a} + {b} = {answer}', rx_rank: '名次', rx_time: '用时',
    rx_result: '结果', rx_flag: '标记', rx_ms: '{n} ms', rx_no_time: '时间无法判断', rx_right: '答对', rx_wrong: '答错',
    rx_suspect: '待检查', rx_no_answers: '还没有人回答。', rx_review_ban: '检查全部嫌疑后封禁', rx_review_bl: '检查加入共享黑名单',
    rx_review_one: '检查封禁', rx_mine: '我的处置提案', rx_kind_ban: '封禁所列账号', rx_kind_blacklist: '加入共享黑名单',
    rx_targets: '{n} 人', rx_status: '处理状态', rx_delete: '删除记录', rx_delete_title: '删除这条反应测试记录？',
    rx_delete_text: '会从列表移除，群里的题目消息也一并删除；答题与处置记录仍保留在数据库。', rx_deleted: '已删除这条反应测试记录。',
    rx_review_hint: '请先核对名单。执行时会再次检查权限，并跳过自己与管理员。', rx_expires: '确认五分钟内有效（到 {time}）。',
    rx_shared_title: '共享黑名单会影响所有群组',
    rx_shared_text: '加入共享黑名单的账号，在所有使用这套机器人、并开启共享黑名单的群组都会被拦下，不只这个群。',
    rx_shared_confirm_title: '确定加入共享黑名单？', rx_shared_confirm_text: '{n} 个账号会加入所有群组共享的黑名单。',
    rx_confirm: '确认处理以上名单', rx_cancel: '取消提案', rx_queued: '已确认处理名单，处置已排入队列。', rx_cancelled: '已取消这个提案。',
    rx_job_state: '处理结果', rx_error: '原因', rx_refresh_status: '更新处理状态', rx_back_test: '返回测试记录',
    rx_live: '测试进行中，页面会自动刷新。',
  },
  en: {
    no_group: 'Choose a group first.', refresh: 'Refresh', search: 'Search a name, @username or ID…', no_match: 'No member matches “{q}”.',
    member: 'Member', you: ' (me)', none: '—', queued_note: 'Queued; Telegram handles it in turn.', close: 'Close', back: 'Back',
    pl_desc: 'Members’ points, adjustments (made, then confirmed once more) and every manager’s adjustment record.', pl_settings: 'Points settings',
    pl_off_title: 'Points are off', pl_off_text: 'Balances and records can be viewed; points can be adjusted once points are on.', pl_open_settings: 'Open points settings',
    pl_tab_balances: 'Balances', pl_tab_history: 'Adjustments', pl_rank: 'Rank', pl_messages: 'Rewarded messages', pl_balance: 'Balance',
    pl_adjust: 'Adjust points', pl_adjust_one: 'Adjust', pl_clear: 'Clear data',
    pl_empty_title: 'Nobody has points yet', pl_empty_text: 'Members appear here once they check in, post or invite someone; you can also give points directly.',
    pl_clear_title: 'Clear all points in this group?',
    pl_clear_text: 'This clears every member’s balance and point history in this group (check-in streaks too) and cannot be undone. Lotteries, invite counts and the points settings stay.',
    pl_clear_confirm: 'Clear data', pl_cleared: 'Cleared {n} members’ points.',
    h_time: 'Time', h_target: 'Member', h_delta: 'Change', h_state: 'State', h_change: 'Balance', h_actor: 'By',
    h_empty_title: 'No adjustments yet', h_empty_text: 'Adjustments made with “Adjust points” by any manager are listed here.',
    st_pending: 'Awaiting confirmation', st_done: 'Done', st_cancelled: 'Cancelled', st_expired: 'Expired',
    h_confirm: 'Confirm', h_cancel: 'Cancel', h_confirmed: 'Confirmed: {before} → {after}', h_cancelled_one: 'Adjustment cancelled.',
    adj_title: 'Adjust points', adj_desc: 'An adjustment is made first and changes points only once confirmed; it lapses after 5 minutes.',
    adj_who: 'Choose a member', adj_id: 'Member ID', adj_id_ph: 'e.g. 123456789', adj_find: 'Find', adj_id_bad: 'Enter the member’s numeric ID.',
    adj_recent: 'Recently active members', adj_recent_empty: 'Nobody posted, joined or left lately.', adj_more: 'More', adj_prev: 'Previous',
    adj_change_member: 'Change member', adj_balance: 'Balance now', adj_delta: 'Change by', adj_delta_help: 'Positive adds, negative takes away; at most a billion at once.',
    adj_delta_ph: 'e.g. 50 or -20', adj_after: 'After: {before} → {after}', adj_negative: 'This would go below 0; the bot will refuse it.',
    adj_submit: 'Make adjustment', adj_need: 'Choose a member and enter the points first.', adj_off: 'Points cannot be adjusted while points are off.',
    adj_confirm_title: 'Confirm this adjustment?', adj_confirm_text: '{name} ({id}) {delta}; now {before}, then {after}. It is applied to the balance at the moment of confirming.',
    adj_confirm: 'Confirm', adj_cancel_it: 'Cancel it', adj_done: 'Adjusted: {before} → {after}', adj_cancelled: 'Adjustment cancelled.',
    inv_desc: 'Each member’s personal invite link and how many they brought in; export, clear the counts or reset every link.', inv_settings: 'Invite link settings',
    inv_off_title: 'Invite links are off', inv_off_text: 'Members cannot get a personal link with /link now; the list and counts are kept.',
    inv_links: 'Links made', inv_invited: 'Members invited', inv_expire: 'Link lifetime', inv_limit: 'Limit per link', inv_never: 'Never expires',
    inv_days: '{n} days', inv_unlimited: 'No limit', inv_people: '{n}', inv_link: 'Personal link', inv_created: 'Made', inv_expires: 'Expires',
    inv_count: 'Invites', inv_no_link: 'Link reset', inv_expired: 'Expired', inv_copy: 'Copy link',
    inv_since: 'Joins, leaves and invites are on record from 2026-09-26. A member counts as an invite only on their first join.',
    inv_empty_title: 'Nobody has an invite link yet', inv_empty_text: 'A member gets their own link by sending /link in the group.',
    inv_export: 'Export CSV', inv_exported: 'Exported {n} rows.', inv_reset: 'Reset links', inv_clear: 'Clear counts',
    inv_reset_title: 'Reset every personal link?',
    inv_reset_text: '{n} personal links will be revoked; members send /link for a new one (counts stay). The revoking is queued for Telegram.',
    inv_reset_done: 'Queued: revoking {n} links.', inv_reset_none: 'There are no personal links to revoke.',
    inv_clear_title: 'Clear every invite count?', inv_clear_text: 'Every member’s invite count goes back to zero (links keep working, joins and leaves stay on record). This cannot be undone.', inv_cleared: 'Invite counts cleared.',
    st_desc: 'Messages, invites, joins and leaves, counted in the statistics time zone; rankings show the top 20.', st_settings: 'Statistics settings',
    st_g_speech: 'Messages', st_g_invites: 'Invites', st_g_members: 'Joins & leaves', st_total: 'Total', st_total_7: '7-day total',
    st_msgs: '{n}', st_people: '{n}', st_empty: 'Nothing yet', st_all_time: 'All time (since invite counts were last cleared)',
    st_joined: 'Joined', st_left: 'Left', st_since: 'Joins, leaves and invites are on record from 2026-09-26.',
    st_moves_more: 'Only the latest 50 are listed.', st_bar: '{label}: {value}', st_tz: 'Time zone {tz}',
    rx_desc: 'A sum is posted in the group and each member’s first answer is timed for 30 seconds; answers that come too fast are flagged for you to review.',
    rx_start: 'Start a test here', rx_start_title: 'Start a reaction test in this group?',
    rx_start_text: 'The bot posts a sum in the group (6 choices, 30 seconds); timing starts once it is delivered. One test runs in a group at a time.',
    rx_start_confirm: 'Start test', rx_started: 'The group reaction test is queued. Timing starts after delivery is confirmed.',
    rx_need_admin: 'The bot is not an administrator here: make it one before starting a test or acting on one.',
    rx_note: 'Timing uses server receipt and is affected by the network. No automatic ban; speed is a clue for human review.',
    rx_id: 'ID', rx_state: 'State', rx_started_at: 'Started', rx_answers: 'Answers', rx_correct: 'Correct', rx_suspects: 'For review',
    rx_empty_title: 'No reaction tests yet', rx_empty_text: 'Press “Start a test here” and the bot posts a sum in the group.',
    rx_title: 'Reaction test · {id}', rx_question: 'Question', rx_q: '{a} + {b} = {answer}', rx_rank: 'Rank', rx_time: 'Time',
    rx_result: 'Result', rx_flag: 'Flag', rx_ms: '{n} ms', rx_no_time: 'Timing unavailable', rx_right: 'Correct', rx_wrong: 'Wrong',
    rx_suspect: 'For review', rx_no_answers: 'Nobody has answered.', rx_review_ban: 'Review all candidates for ban', rx_review_bl: 'Review shared blacklist',
    rx_review_one: 'Review ban', rx_mine: 'My proposals', rx_kind_ban: 'Ban listed accounts', rx_kind_blacklist: 'Add to the shared blacklist',
    rx_targets: '{n} accounts', rx_status: 'Action status', rx_delete: 'Delete record', rx_delete_title: 'Delete this reaction test record?',
    rx_delete_text: 'It leaves the list and the question message in the group is deleted; answers and actions stay on record.', rx_deleted: 'The reaction test record was deleted.',
    rx_review_hint: 'Review the targets. Permissions will be checked again; yourself and administrators will be skipped.', rx_expires: 'Confirmation expires in five minutes (at {time}).',
    rx_shared_title: 'The shared blacklist reaches every group',
    rx_shared_text: 'Accounts on the shared blacklist are stopped in every group that runs this bot system with the shared blacklist on, not only this one.',
    rx_shared_confirm_title: 'Add to the shared blacklist?', rx_shared_confirm_text: '{n} accounts will go on the blacklist every group shares.',
    rx_confirm: 'Confirm these targets', rx_cancel: 'Cancel proposal', rx_queued: 'Targets confirmed; the actions are queued.', rx_cancelled: 'Proposal cancelled.',
    rx_job_state: 'Outcome', rx_error: 'Reason', rx_refresh_status: 'Refresh status', rx_back_test: 'Back to test',
    rx_live: 'The test is running; this updates by itself.',
  },
};

/** 統計設定's fields, when layout.json has no `stats-settings` page. */
const STATS_SETTINGS = {
  sections: [{
    title: { 'zh-TW': '統計設定', 'zh-CN': '统计设置', en: 'Statistics settings' },
    rows: [{ module: 'stats', field: 'timezone' }, { module: 'stats', field: 'members_query' }],
  }],
};
const REPORT_KEY = 'gouer.engage.report';
const RANK_UNIT = { sd: 'msgs', sw: 'msgs', sm: 'msgs', id: 'people', ia: 'people' };

export default {
  pages: {
    'points-ledger': { render: pointsPage },
    'invite-links': { render: invitesPage },
    stats: { render: statsPage },
    reaction: { render: reactionPage },
  },
};

// ---------------------------------------------------------------- shared ---
function kit(ctx) {
  const ui = ctx.ui;
  const T = ui.translator(TEXTS);
  const base = '/api/g/' + encodeURIComponent(ctx.chat) + '/engage/';
  return { ui, el: ctx.el, T, base, api: ctx.api, fmt: ui.fmt };
}
function noGroup(ctx, k) {
  ctx.mount.append(k.ui.card({ body: k.ui.empty({ icon: 'grid', title: k.T('no_group'), action: { label: ctx.t('all_groups'), icon: 'grid', href: '/p/groups' } }) }));
}
const remember = {
  get(key) { try { return localStorage.getItem(key); } catch (_) { return null; } },
  set(key, value) { try { localStorage.setItem(key, value); } catch (_) { /* private mode */ } },
};
function signed(k, n) {
  const v = Number(n) || 0;
  return (v > 0 ? '+' : v < 0 ? '−' : '') + k.fmt.number(Math.abs(v));
}
/** A member as a cell: their initial on a soft color, name, @username · ID. */
function person(k, user, name, username, extra) {
  const shown = name && name !== String(user) ? name : null;
  const meta = [username ? '@' + username : null, shown ? String(user) : null].filter(Boolean).join(' · ');
  return k.el('div', { class: 'eg-person' }, k.ui.avatar(name || String(user), user, 'sm'),
    k.el('div', { class: 'eg-person-text' },
      k.el('span', { class: 'eg-person-name', text: (shown || String(user)) + (extra || '') }),
      meta ? k.el('span', { class: 'eg-person-meta num', text: meta }) : null));
}
/** A table swapped in place (a new search starts on its first page). */
function slot(k) {
  const holder = k.el('div', { class: 'eg-table' });
  let current = null;
  return {
    el: holder,
    put(table) { holder.textContent = ''; holder.append(table.el); current = table; return table; },
    reload() { if (current) current.reload(); },
  };
}
/** A poll that stops when the page goes or `stop()` is called. */
function poller(ctx, ms, tick) {
  let timer = 0;
  let stopped = false;
  const stop = () => { stopped = true; clearTimeout(timer); };
  ctx.onLeave(stop);
  const self = {
    stop,
    again() {
      clearTimeout(timer);
      if (stopped) return;
      // A tick that fails (the network, a refusal) is tried again later.
      timer = setTimeout(async () => { if (stopped || !ctx.alive()) return; try { await tick(); } catch (_) { self.again(); } }, ms);
    },
  };
  return self;
}
function download(k, name, text) {
  const blob = new Blob([text], { type: 'text/csv;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const link = k.el('a', { href: url, download: name, hidden: true });
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 4000);
}

// --------------------------------------------------------------- 積分管理 ---
async function pointsPage(ctx) {
  const k = kit(ctx);
  const { ui, el, T, base, api, fmt } = k;
  if (!ctx.chat) { noGroup(ctx, k); return; }
  ctx.setDescription(T('pl_desc'));
  if (ctx.header.actions) ctx.header.actions.append(ui.button({ label: T('pl_settings'), icon: 'sliders', kind: 'secondary', size: 'sm', href: ctx.href('points') }));
  const mount = ctx.mount;
  const state = { q: '', enabled: true, tab: 'balances' };
  const notice = el('div', { class: 'eg-notice' });
  const balanceSlot = slot(k);
  const historySlot = slot(k);
  const search = ui.text({
    placeholder: T('search'), icon: 'search', clearable: true,
    onInput: ui.debounce((v) => { const q = String(v || '').trim(); if (q !== state.q) { state.q = q; drawBalances(); } }, 300),
    onChange: (v) => { const q = String(v || '').trim(); if (q !== state.q) { state.q = q; drawBalances(); } },
  });
  const adjustBtn = ui.button({ label: T('pl_adjust'), icon: 'plus', kind: 'primary', size: 'sm', onClick: () => openAdjust(ctx, k, null, state, refresh) });
  const clearBtn = ui.button({ label: T('pl_clear'), icon: 'eraser', kind: 'danger-ghost', size: 'sm', onClick: clearAll });
  const balancesView = el('div', { class: 'eg-view' }, el('div', { class: 'toolbar eg-toolbar' }, search.el, el('span', { class: 'spacer' }), clearBtn, adjustBtn), balanceSlot.el);
  const historyView = el('div', { class: 'eg-view', hidden: true }, historySlot.el);
  const tabs = ui.tabs({
    items: [{ value: 'balances', label: T('pl_tab_balances'), icon: 'coins' }, { value: 'history', label: T('pl_tab_history'), icon: 'list' }],
    value: 'balances',
    onChange: (v) => { state.tab = v; balancesView.hidden = v !== 'balances'; historyView.hidden = v !== 'history'; if (v === 'history') historySlot.reload(); },
  });
  mount.append(notice, el('div', { class: 'eg-tabs' }, tabs.el), balancesView, historyView);

  function showNotice() {
    notice.textContent = '';
    if (!state.enabled) notice.append(ui.callout({ tone: 'warn', title: T('pl_off_title'), text: T('pl_off_text'), action: { label: T('pl_open_settings'), href: ctx.href('points') } }));
  }
  function drawBalances() {
    balanceSlot.put(ui.table({
      rowKey: 'user', pageSize: 20,
      columns: [
        { key: 'rank', label: T('pl_rank'), align: 'num', width: '64px', render: (r) => el('span', { class: 'eg-rank' + (r.rank <= 3 ? ' is-top' : ''), text: fmt.number(r.rank) }) },
        { key: 'user', label: T('member'), render: (r) => person(k, r.user, r.name, r.username) },
        { key: 'messages', label: T('pl_messages'), align: 'num', render: (r) => el('span', { class: 'muted num', text: fmt.number(r.messages) }) },
        { key: 'balance', label: T('pl_balance'), align: 'num', render: (r) => el('strong', { class: 'eg-amount num', text: fmt.number(r.balance) }) },
        { key: 'act', label: '', align: 'num', width: '92px', render: (r) => ui.button({ label: T('pl_adjust_one'), icon: 'edit', kind: 'ghost', size: 'sm', onClick: () => openAdjust(ctx, k, r, state, refresh) }) },
      ],
      load: async ({ page, pageSize }) => {
        const query = new URLSearchParams({ q: state.q, page: String(page), size: String(pageSize) });
        const data = await api.get(base + 'points?' + query);
        if (state.enabled !== !!data.enabled) { state.enabled = !!data.enabled; showNotice(); }
        return { rows: data.rows || [], total: data.total || 0 };
      },
      onRowClick: (r) => openAdjust(ctx, k, r, state, refresh),
      empty: state.q
        ? { icon: 'search', title: T('no_match', { q: state.q }) }
        : { icon: 'coins', title: T('pl_empty_title'), text: T('pl_empty_text'), action: { label: T('pl_adjust'), icon: 'plus', onClick: () => openAdjust(ctx, k, null, state, refresh) } },
    }));
  }
  function stateCell(row) {
    const tone = { pending: 'accent', done: 'ok', cancelled: 'neutral', expired: 'warn' }[row.state] || 'neutral';
    return ui.pill(T('st_' + row.state), { tone, dot: row.state === 'pending' });
  }
  async function decide(row, cancel, button) {
    try {
      const done = await ui.busy(button, api.post(base + 'points/adjustments/' + encodeURIComponent(row.id), { cancel }));
      const a = done.adjustment;
      if (cancel) ui.toast(T('h_cancelled_one'));
      else ui.toast(T('h_confirmed', { before: fmt.number(a.before), after: fmt.number(a.result) }), { tone: 'ok' });
    } catch (_) { /* the toast says why */ }
    refresh();
  }
  function drawHistory() {
    historySlot.put(ui.table({
      rowKey: 'id', pageSize: 20,
      columns: [
        { key: 'created', label: T('h_time'), width: '150px', render: (r) => el('time', { class: 'num muted eg-nowrap', text: fmt.date(r.created), title: fmt.date(r.created) }) },
        { key: 'target', label: T('h_target'), render: (r) => person(k, r.target, r.name) },
        { key: 'delta', label: T('h_delta'), align: 'num', render: (r) => el('strong', { class: 'num ' + (r.delta >= 0 ? 'eg-up' : 'eg-down'), text: signed(k, r.delta) }) },
        { key: 'change', label: T('h_change'), align: 'num', render: (r) => el('span', { class: 'num muted eg-nowrap', text: r.state === 'done' ? fmt.number(r.before) + ' → ' + fmt.number(r.result) : fmt.number(r.before) }) },
        { key: 'state', label: T('h_state'), render: stateCell },
        { key: 'actor', label: T('h_actor'), render: (r) => el('span', { class: 'eg-nowrap', text: (r.actor_name || String(r.actor)) + (r.mine ? T('you') : '') }) },
        {
          key: 'act', label: '', align: 'num', width: '150px',
          render: (r) => {
            if (!(r.state === 'pending' && r.mine)) return '';
            const yes = ui.button({ label: T('h_confirm'), kind: 'primary', size: 'sm' });
            const no = ui.button({ label: T('h_cancel'), kind: 'ghost', size: 'sm' });
            yes.addEventListener('click', () => decide(r, false, yes));
            no.addEventListener('click', () => decide(r, true, no));
            return el('div', { class: 'eg-row-actions' }, no, yes);
          },
        },
      ],
      load: async ({ page, pageSize }) => {
        const data = await api.get(base + 'points/adjustments?' + new URLSearchParams({ page: String(page), size: String(pageSize) }));
        return { rows: data.rows || [], total: data.total || 0 };
      },
      empty: { icon: 'list', title: T('h_empty_title'), text: T('h_empty_text') },
    }));
  }
  async function clearAll() {
    const ok = await ui.confirm({ title: T('pl_clear_title'), text: T('pl_clear_text'), confirm: T('pl_clear_confirm'), tone: 'danger' });
    if (!ok) return;
    try {
      const done = await ui.busy(clearBtn, api.post(base + 'points/clear', { request: ui.requestId() }));
      ui.toast(T('pl_cleared', { n: fmt.number(done.balances) }), { tone: 'ok' });
    } catch (_) { return; }
    refresh();
  }
  function refresh() { balanceSlot.reload(); historySlot.reload(); }
  drawBalances();
  drawHistory();
}

/** 加減積分: choose a member (or the one given), the points, make the proposal, then confirm it. */
function openAdjust(ctx, k, given, page, done) {
  const { ui, el, T, base, api, fmt } = k;
  let member = given ? { user: given.user, name: given.name, balance: given.balance } : null;
  let delta = null;
  let request = null;
  const body = el('div', { class: 'eg-adjust' });
  const submit = ui.button({ label: T('adj_submit'), kind: 'primary' });
  const cancel = ui.button({ label: T('h_cancel'), kind: 'secondary', onClick: () => drawer.close() });
  const drawer = ui.drawer({ title: T('adj_title'), description: T('adj_desc'), body, footer: [cancel, submit] });
  let recentPage = 0;

  function chooser() {
    body.textContent = '';
    if (!page.enabled) body.append(ui.callout({ tone: 'warn', text: T('adj_off') }));
    const id = ui.text({ placeholder: T('adj_id_ph'), icon: 'user' });
    const find = ui.button({ label: T('adj_find'), icon: 'search', kind: 'secondary' });
    const lookup = async () => {
      const value = id.get().trim();
      if (!/^\d{1,15}$/.test(value) || Number(value) <= 0) { ui.toast(T('adj_id_bad'), { tone: 'warn' }); return; }
      try { choose(await ui.busy(find, api.get(base + 'points/member/' + value))); } catch (_) { /* the toast says why */ }
    };
    find.addEventListener('click', lookup);
    id.input.addEventListener('keydown', (event) => { if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); lookup(); } });
    const list = el('ul', { class: 'eg-pick' });
    const nav = el('div', { class: 'eg-pick-nav' });
    body.append(
      el('section', { class: 'eg-block' }, el('h3', { class: 'eg-block-title', text: T('adj_id') }), el('div', { class: 'eg-inline' }, id.el, find)),
      el('section', { class: 'eg-block' }, el('h3', { class: 'eg-block-title', text: T('adj_recent') }), list, nav));
    const loadRecent = async () => {
      list.textContent = '';
      list.append(ui.skeleton({ kind: 'text', count: 3 }));
      let data;
      try { data = await api.get(base + 'points/recent?page=' + recentPage); } catch (_) { list.textContent = ''; return; }
      list.textContent = '';
      nav.textContent = '';
      if (!data.rows || !data.rows.length) { list.append(el('li', { class: 'eg-pick-empty muted', text: T('adj_recent_empty') })); return; }
      for (const row of data.rows) {
        const b = el('button', { type: 'button', class: 'eg-pick-item' }, person(k, row.user, row.name), ctx.icon('chevron-right'));
        b.addEventListener('click', async () => { try { choose(await ui.busy(b, api.get(base + 'points/member/' + row.user))); } catch (_) { /* the toast says why */ } });
        list.append(el('li', {}, b));
      }
      if (recentPage > 0) nav.append(ui.button({ label: T('adj_prev'), icon: 'chevron-left', kind: 'ghost', size: 'sm', onClick: () => { recentPage -= 1; loadRecent(); } }));
      if (data.more) nav.append(ui.button({ label: T('adj_more'), iconRight: 'chevron-right', kind: 'ghost', size: 'sm', onClick: () => { recentPage += 1; loadRecent(); } }));
    };
    loadRecent();
    setTimeout(() => id.focus(), 40);
    submit.disabled = true;
  }
  function choose(found) {
    member = { user: found.user, name: found.name, balance: found.balance };
    request = null;
    amount();
  }
  function amount() {
    body.textContent = '';
    submit.disabled = !page.enabled;
    if (!page.enabled) body.append(ui.callout({ tone: 'warn', text: T('adj_off') }));
    const preview = el('p', { class: 'eg-preview num', 'aria-live': 'polite' });
    const sync = () => {
      preview.textContent = '';
      preview.classList.remove('is-bad');
      if (!delta) return;
      const after = member.balance + delta;
      preview.textContent = T('adj_after', { before: fmt.number(member.balance), after: fmt.number(after) });
      if (after < 0) { preview.classList.add('is-bad'); preview.textContent += ' ' + T('adj_negative'); }
    };
    const presets = [10, 50, 100, -10, -50, -100].map((n) => ({ value: n, label: (n > 0 ? '+' : '−') + Math.abs(n) }));
    const input = ui.number({ value: delta, min: -1000000000, max: 1000000000, presets, placeholder: T('adj_delta_ph'), onChange: (n) => { delta = n === 0 ? null : n; request = null; sync(); } });
    const field = ui.field({ label: T('adj_delta'), help: T('adj_delta_help'), control: input, wide: true });
    body.append(
      el('section', { class: 'eg-member' },
        person(k, member.user, member.name),
        el('div', { class: 'eg-member-balance' }, el('span', { class: 'muted', text: T('adj_balance') }), el('strong', { class: 'num', text: fmt.number(member.balance) })),
        given ? null : ui.button({ label: T('adj_change_member'), kind: 'link', size: 'sm', onClick: () => { member = null; delta = null; chooser(); } })),
      el('div', { class: 'eg-field' }, field.el), preview);
    sync();
    setTimeout(() => input.focus(), 40);
  }
  submit.addEventListener('click', async () => {
    // A number still being typed is taken first (the field commits on blur).
    if (document.activeElement && body.contains(document.activeElement)) document.activeElement.blur();
    if (!member || !delta) { ui.toast(T('adj_need'), { tone: 'warn' }); return; }
    request = request || ui.requestId();
    let proposal;
    try {
      proposal = (await ui.busy(submit, api.post(base + 'points/propose', { user: member.user, delta, request }))).adjustment;
    } catch (_) { return; }
    const yes = await ui.confirm({
      title: T('adj_confirm_title'),
      text: T('adj_confirm_text', { name: proposal.name, id: proposal.target, delta: signed(k, proposal.delta), before: fmt.number(proposal.before), after: fmt.number(proposal.before + proposal.delta) }),
      confirm: T('adj_confirm'), cancel: T('adj_cancel_it'),
    });
    try {
      const result = (await ui.busy(submit, api.post(base + 'points/adjustments/' + encodeURIComponent(proposal.id), { cancel: !yes }))).adjustment;
      if (yes) ui.toast(T('adj_done', { before: fmt.number(result.before), after: fmt.number(result.result) }), { tone: 'ok' });
      else ui.toast(T('adj_cancelled'));
      request = null;
      drawer.close();
    } catch (_) { /* the toast says why; the proposal lapses by itself */ }
    done();
  });
  if (member) {
    // The balance as it is now, not as the list showed it.
    api.get(base + 'points/member/' + member.user, { quiet: true }).then((fresh) => { if (member && fresh.user === member.user) { member.balance = fresh.balance; member.name = fresh.name || member.name; amount(); } }).catch(() => {});
    amount();
  } else chooser();
}

// ---------------------------------------------------------- 邀請連結名單 ---
async function invitesPage(ctx) {
  const k = kit(ctx);
  const { ui, el, T, base, api, fmt } = k;
  if (!ctx.chat) { noGroup(ctx, k); return; }
  ctx.setDescription(T('inv_desc'));
  if (ctx.header.actions) ctx.header.actions.append(ui.button({ label: T('inv_settings'), icon: 'sliders', kind: 'secondary', size: 'sm', href: ctx.href('invite') }));
  const mount = ctx.mount;
  const state = { q: '', links: 0, summary: null };
  const notice = el('div', { class: 'eg-notice' });
  const kpis = el('div', { class: 'kpis eg-kpis' });
  const tableSlot = slot(k);
  const search = ui.text({
    placeholder: T('search'), icon: 'search', clearable: true,
    onInput: ui.debounce((v) => { const q = String(v || '').trim(); if (q !== state.q) { state.q = q; draw(); } }, 300),
    onChange: (v) => { const q = String(v || '').trim(); if (q !== state.q) { state.q = q; draw(); } },
  });
  const exportBtn = ui.button({ label: T('inv_export'), icon: 'download', kind: 'secondary', size: 'sm' });
  const resetBtn = ui.button({ label: T('inv_reset'), icon: 'refresh', kind: 'danger-ghost', size: 'sm' });
  const clearBtn = ui.button({ label: T('inv_clear'), icon: 'eraser', kind: 'danger-ghost', size: 'sm' });
  mount.append(notice, kpis, el('div', { class: 'toolbar eg-toolbar' }, search.el, el('span', { class: 'spacer' }), clearBtn, resetBtn, exportBtn), tableSlot.el,
    el('p', { class: 'eg-footnote', text: T('inv_since') }));
  kpis.append(ui.skeleton({ kind: 'kpis' }));

  function kpi(glyph, label, value) {
    return el('div', { class: 'card kpi' }, el('p', { class: 'kpi-label' }, ctx.icon(glyph), label), el('p', { class: 'kpi-value', text: value }));
  }
  function summarize(data) {
    state.links = data.links || 0;
    const key = JSON.stringify([data.enabled, data.links, data.invited, data.expire_days, data.member_limit]);
    if (state.summary === key) return;
    state.summary = key;
    kpis.textContent = '';
    kpis.append(
      kpi('link', T('inv_links'), fmt.number(data.links)),
      kpi('user-plus', T('inv_invited'), fmt.number(data.invited)),
      kpi('clock', T('inv_expire'), data.expire_days > 0 ? T('inv_days', { n: fmt.number(data.expire_days) }) : T('inv_never')),
      kpi('users', T('inv_limit'), data.member_limit > 0 ? T('inv_people', { n: fmt.number(data.member_limit) }) : T('inv_unlimited')));
    notice.textContent = '';
    if (!data.enabled) notice.append(ui.callout({ tone: 'warn', title: T('inv_off_title'), text: T('inv_off_text'), action: { label: T('inv_settings'), href: ctx.href('invite') } }));
  }
  function linkCell(r) {
    if (!r.link) return el('span', { class: 'muted', text: T('inv_no_link') });
    const shown = String(r.link).replace(/^https?:\/\//, '');
    return el('div', { class: 'eg-link' }, el('code', { class: 'eg-link-text', text: shown, title: r.link }),
      ui.iconButton({ icon: 'copy', label: T('inv_copy'), size: 'sm', onClick: () => ui.copy(r.link) }),
      r.expired ? ui.pill(T('inv_expired'), { tone: 'warn' }) : null);
  }
  function draw() {
    tableSlot.put(ui.table({
      rowKey: 'user', pageSize: 20,
      columns: [
        { key: 'user', label: T('member'), render: (r) => person(k, r.user, r.name, r.username) },
        { key: 'link', label: T('inv_link'), render: linkCell },
        { key: 'created', label: T('inv_created'), render: (r) => el('span', { class: 'num muted', text: r.link && r.created ? fmt.date(r.created) : T('none') }) },
        { key: 'expires', label: T('inv_expires'), render: (r) => el('span', { class: 'num muted', text: !r.link ? T('none') : r.expires ? fmt.date(r.expires) : T('inv_never') }) },
        { key: 'member_limit', label: T('inv_limit'), align: 'num', render: (r) => el('span', { class: 'num muted', text: !r.link ? T('none') : r.member_limit ? fmt.number(r.member_limit) : T('inv_unlimited') }) },
        { key: 'invites', label: T('inv_count'), align: 'num', render: (r) => el('strong', { class: 'eg-amount num', text: fmt.number(r.invites) }) },
      ],
      load: async ({ page, pageSize }) => {
        const data = await api.get(base + 'invites?' + new URLSearchParams({ q: state.q, page: String(page), size: String(pageSize) }));
        summarize(data);
        return { rows: data.rows || [], total: data.total || 0 };
      },
      empty: state.q ? { icon: 'search', title: T('no_match', { q: state.q }) } : { icon: 'link', title: T('inv_empty_title'), text: T('inv_empty_text') },
    }));
  }
  exportBtn.addEventListener('click', async () => {
    try {
      const data = await ui.busy(exportBtn, api.post(base + 'invites/export', {}));
      download(k, data.filename || 'invites.csv', data.csv || '');
      ui.toast(T('inv_exported', { n: fmt.number(data.rows) }), { tone: 'ok' });
    } catch (_) { /* the toast says why */ }
  });
  resetBtn.addEventListener('click', async () => {
    if (!state.links) { ui.toast(T('inv_reset_none')); return; }
    const ok = await ui.confirm({ title: T('inv_reset_title'), text: T('inv_reset_text', { n: fmt.number(state.links) }), confirm: T('inv_reset'), tone: 'danger' });
    if (!ok) return;
    try {
      const data = await ui.busy(resetBtn, api.post(base + 'invites/reset', { request: ui.requestId() }));
      ui.toast(data.links ? T('inv_reset_done', { n: fmt.number(data.links) }) : T('inv_reset_none'), { tone: data.links ? 'ok' : 'info' });
    } catch (_) { return; }
    tableSlot.reload();
  });
  clearBtn.addEventListener('click', async () => {
    const ok = await ui.confirm({ title: T('inv_clear_title'), text: T('inv_clear_text'), confirm: T('inv_clear'), tone: 'danger' });
    if (!ok) return;
    try {
      await ui.busy(clearBtn, api.post(base + 'invites/clear', {}));
      ui.toast(T('inv_cleared'), { tone: 'ok' });
    } catch (_) { return; }
    tableSlot.reload();
  });
  draw();
}

// ------------------------------------------------------------------ 統計 ---
async function statsPage(ctx) {
  const k = kit(ctx);
  const { ui, el, T, base, api, fmt } = k;
  if (!ctx.chat) { noGroup(ctx, k); return; }
  ctx.setDescription(T('st_desc'));
  const mount = ctx.mount;
  const settingsBox = el('div', { class: 'eg-stats-settings' });
  const reportBox = el('div', { class: 'eg-report' });
  mount.append(settingsBox, reportBox);
  const defined = ctx.layout && ctx.layout.pages ? ctx.layout.pages['stats-settings'] : null;
  const settingsDef = defined && Array.isArray(defined.sections) && defined.sections.length ? defined : STATS_SETTINGS;
  renderSections(ctx, settingsDef, settingsBox, { toggle: false }).catch(() => { settingsBox.textContent = ''; });

  reportBox.append(ui.skeleton({ kind: 'rows', count: 4 }));
  let index;
  try { index = await api.get(base + 'stats'); } catch (error) { reportBox.textContent = ''; throw error; }
  if (!ctx.alive()) return;
  reportBox.textContent = '';
  const reports = index.reports || [];
  const groups = ['speech', 'invites', 'members'].filter((g) => reports.some((r) => r.group === g));
  const saved = remember.get(REPORT_KEY);
  let current = reports.find((r) => r.key === saved) || reports[0];
  if (!current) return;
  const picker = el('div', { class: 'eg-report-picker' });
  const segmentSlot = el('div', { class: 'eg-report-segment' });
  const refreshBtn = ui.iconButton({ icon: 'refresh', label: T('refresh'), size: 'sm', onClick: () => show(current) });
  const card = ui.card({ title: current.name, description: T('st_tz', { tz: index.timezone }), actions: [refreshBtn], className: 'eg-report-card' });
  const tabs = ui.tabs({
    items: groups.map((g) => ({ value: g, label: T('st_g_' + g), icon: { speech: 'message', invites: 'user-plus', members: 'users' }[g] })),
    value: current.group,
    onChange: (g) => { const first = reports.find((r) => r.group === g); if (first) show(first); },
  });
  picker.append(tabs.el, segmentSlot);
  reportBox.append(picker, card);

  function segments() {
    segmentSlot.textContent = '';
    const inGroup = reports.filter((r) => r.group === current.group);
    if (inGroup.length < 2) return;
    segmentSlot.append(ui.segmented({ options: inGroup.map((r) => ({ value: r.key, label: r.name })), value: current.key, label: T('st_g_' + current.group), onChange: (key) => show(reports.find((r) => r.key === key)) }).el);
  }
  const zoned = (epoch, tz, opts) => {
    try {
      const locale = ctx.lang === 'en' ? 'en' : ctx.lang === 'zh-TW' ? 'zh-Hant-TW' : 'zh-Hans-CN';
      return new Intl.DateTimeFormat(locale, Object.assign({ timeZone: tz, hour12: false }, opts)).format(new Date(epoch * 1000));
    } catch (_) { return fmt.date(epoch); }
  };
  function period(data) {
    const day = { month: '2-digit', day: '2-digit' };
    if (data.key === 'ia') return T('st_all_time');
    if (data.days && data.days.length) return data.days[0].label + ' ~ ' + data.days[data.days.length - 1].label + ' · ' + T('st_tz', { tz: data.timezone });
    return zoned(data.from, data.timezone, day) + ' ~ ' + zoned(data.to, data.timezone, Object.assign({ hour: '2-digit', minute: '2-digit' }, day)) + ' · ' + T('st_tz', { tz: data.timezone });
  }
  let seq = 0;
  async function show(report) {
    if (!report) return;
    current = report;
    remember.set(REPORT_KEY, report.key);
    tabs.set(report.group);
    segments();
    const mine = ++seq;
    const head = card.querySelector('.card-title');
    if (head) head.textContent = report.name;
    card.body.textContent = '';
    card.body.append(ui.skeleton({ kind: 'text', count: 5 }));
    let data;
    try { data = await api.get(base + 'stats/' + encodeURIComponent(report.key)); } catch (_) { if (mine === seq) card.body.textContent = ''; return; }
    if (mine !== seq || !ctx.alive()) return;
    card.body.textContent = '';
    const desc = card.querySelector('.card-desc');
    if (desc) desc.textContent = period(data);
    card.body.append(drawReport(k, data, zoned));
    if (report.group !== 'speech') card.body.append(el('p', { class: 'eg-footnote eg-pad', text: T('st_since') }));
  }
  show(current);
}

/** One report: a ranking as bars, seven days as columns, today's joins and leaves as a list. */
function drawReport(k, data, zoned) {
  const { ui, el, T, fmt } = k;
  const unit = (n) => (RANK_UNIT[data.key] === 'people' || data.key === 'ix' ? T('st_people', { n: fmt.number(n) }) : T('st_msgs', { n: fmt.number(n) }));
  const box = el('div', { class: 'eg-chart' });
  if (data.ranking && RANK_UNIT[data.key]) {
    if (!data.ranking.length) { box.append(ui.empty({ icon: 'chart', title: T('st_empty'), compact: true })); return box; }
    const max = Math.max(1, ...data.ranking.map((r) => r.count));
    const list = el('ol', { class: 'eg-bars' });
    data.ranking.forEach((row, i) => {
      const fill = el('span', { class: 'eg-bar-fill' });
      fill.style.width = Math.max(2, (row.count / max) * 100) + '%';
      list.append(el('li', { class: 'eg-bar-row', title: T('st_bar', { label: row.name, value: unit(row.count) }) },
        el('span', { class: 'eg-rank' + (i < 3 ? ' is-top' : ''), text: String(i + 1) }),
        el('span', { class: 'eg-bar-name', text: row.name }),
        el('span', { class: 'eg-bar-track', 'aria-hidden': 'true' }, fill),
        el('span', { class: 'eg-bar-value num', text: unit(row.count) })));
    });
    box.append(list);
    box.append(el('p', { class: 'eg-total' }, el('span', { class: 'muted', text: T('st_total') }), el('strong', { class: 'num', text: unit(data.total) })));
    return box;
  }
  if (data.key === 'md') {
    box.append(el('div', { class: 'eg-pair' },
      el('div', { class: 'eg-pair-item' }, el('span', { class: 'muted', text: T('st_joined') }), el('strong', { class: 'num eg-up', text: '+' + fmt.number(data.joined) })),
      el('div', { class: 'eg-pair-item' }, el('span', { class: 'muted', text: T('st_left') }), el('strong', { class: 'num eg-down', text: '−' + fmt.number(data.left) }))));
    if (!data.moves || !data.moves.length) { box.append(ui.empty({ icon: 'users', title: T('st_empty'), compact: true })); return box; }
    const list = el('ul', { class: 'eg-moves' });
    for (const m of data.moves) {
      const join = m.kind === 'join';
      list.append(el('li', {}, el('time', { class: 'num muted', text: zoned(m.at, data.timezone, { hour: '2-digit', minute: '2-digit' }) }),
        ui.pill(join ? T('st_joined') : T('st_left'), { tone: join ? 'ok' : 'neutral', icon: join ? 'user-plus' : 'user-minus' }),
        el('span', { class: 'eg-move-name', text: m.name })));
    }
    box.append(list);
    if (data.moves.length >= 50) box.append(el('p', { class: 'eg-footnote eg-pad', text: T('st_moves_more') }));
    return box;
  }
  // Seven days: one column a day (two for joins and leaves), each labelled.
  const pair = data.key === 'mx';
  const values = data.days.flatMap((d) => (pair ? [d.joined, d.left] : [d.count]));
  const max = Math.max(1, ...values);
  const cols = el('div', { class: 'eg-cols' + (pair ? ' is-pair' : ''), role: 'list' });
  for (const day of data.days) {
    const bars = el('div', { class: 'eg-col-bars' });
    const series = pair ? [['joined', day.joined, T('st_joined')], ['left', day.left, T('st_left')]] : [['count', day.count, '']];
    for (const [kind, value, label] of series) {
      const bar = el('span', { class: 'eg-col-bar is-' + kind, title: T('st_bar', { label: day.label + (label ? ' ' + label : ''), value: pair ? fmt.number(value) : unit(value) }) });
      // The value's label sits above its bar, inside the same column.
      bar.style.height = (value ? Math.max(3, (value / max) * 82) : 0) + '%';
      bars.append(el('div', { class: 'eg-col-slot' }, el('span', { class: 'eg-col-value num', text: fmt.number(value) }), bar));
    }
    cols.append(el('div', { class: 'eg-col', role: 'listitem', 'aria-label': day.label + ' ' + series.map((s) => (s[2] ? s[2] + ' ' : '') + s[1]).join(', ') }, bars, el('span', { class: 'eg-col-label num', text: day.label })));
  }
  box.append(cols);
  if (pair) {
    box.append(el('div', { class: 'eg-legend' },
      el('span', {}, el('i', { class: 'eg-swatch is-joined' }), T('st_joined')),
      el('span', {}, el('i', { class: 'eg-swatch is-left' }), T('st_left'))));
    box.append(el('p', { class: 'eg-total' }, el('span', { class: 'muted', text: T('st_total_7') }),
      el('strong', { class: 'num' }, el('span', { class: 'eg-up', text: '+' + fmt.number(data.joined) }), ' ', el('span', { class: 'eg-down', text: '−' + fmt.number(data.left) }))));
  } else {
    box.append(el('p', { class: 'eg-total' }, el('span', { class: 'muted', text: T('st_total_7') }), el('strong', { class: 'num', text: unit(data.total) })));
  }
  return box;
}

// -------------------------------------------------------------- 反應測試 ---
const RX_TONE = { queued: 'neutral', pending: 'neutral', active: 'accent', closed: 'outline', done: 'ok', delivered: 'ok', confirmed: 'ok', running: 'accent', cancelled: 'neutral', uncertain: 'warn', failed: 'danger', delivery_failed: 'danger', removed: 'neutral' };
function rxPill(k, state, label) {
  return k.ui.pill(label || state, { tone: RX_TONE[state] || 'neutral', dot: state === 'active' || state === 'running' });
}
async function reactionPage(ctx) {
  const k = kit(ctx);
  const { ui, el, T, base, api, fmt } = k;
  if (!ctx.chat) { noGroup(ctx, k); return; }
  ctx.setDescription(T('rx_desc'));
  const startBtn = ui.button({ label: T('rx_start'), icon: 'flask', kind: 'primary', size: 'sm' });
  if (ctx.header.actions) ctx.header.actions.append(startBtn);
  const mount = ctx.mount;
  const rights = ctx.group && ctx.group.rights;
  if (rights && rights.admin === false) mount.append(ui.callout({ tone: 'warn', text: T('rx_need_admin') }));
  mount.append(ui.callout({ tone: 'info', text: T('rx_note') }));
  // While a test is queued or running, the list is asked quietly and redrawn
  // only when something on it changed (no loading rows every few seconds).
  let shownPage = 0;
  let shownRows = '';
  const signature = (rows) => JSON.stringify((rows || []).map((r) => [r.id, r.state, r.answers, r.correct, r.suspects]));
  const live = poller(ctx, 4000, async () => {
    const data = await api.get(base + 'reaction?page=' + shownPage, { quiet: true });
    if (signature(data.rows) !== shownRows) table.reload();
    else live.again();
  });
  const table = ui.table({
    rowKey: 'id', pageSize: 10,
    columns: [
      { key: 'short', label: T('rx_id'), render: (r) => el('code', { class: 'eg-code', text: r.short }) },
      { key: 'state', label: T('rx_state'), render: (r) => rxPill(k, r.state, r.label) },
      { key: 'started_ms', label: T('rx_started_at'), render: (r) => el('span', { class: 'num muted', text: r.started_ms ? fmt.date(Math.floor(r.started_ms / 1000)) : T('none') }) },
      { key: 'answers', label: T('rx_answers'), align: 'num', render: (r) => el('span', { class: 'num', text: fmt.number(r.answers) }) },
      { key: 'correct', label: T('rx_correct'), align: 'num', render: (r) => el('span', { class: 'num', text: fmt.number(r.correct) }) },
      { key: 'suspects', label: T('rx_suspects'), align: 'num', render: (r) => (r.suspects ? ui.pill(fmt.number(r.suspects), { tone: 'warn', icon: 'warning' }) : el('span', { class: 'num muted', text: '0' })) },
    ],
    load: async ({ page }) => {
      const data = await api.get(base + 'reaction?page=' + page);
      shownPage = page;
      shownRows = signature(data.rows);
      if ((data.rows || []).some((r) => r.state === 'queued' || r.state === 'active')) live.again();
      return { rows: data.rows || [], total: data.total || 0 };
    },
    onRowClick: (r) => openTest(ctx, k, r.id, () => table.reload()),
    empty: { icon: 'flask', title: T('rx_empty_title'), text: T('rx_empty_text'), action: { label: T('rx_start'), icon: 'flask', onClick: () => start() } },
  });
  mount.append(table.el);
  async function start() {
    const ok = await ui.confirm({ title: T('rx_start_title'), text: T('rx_start_text'), confirm: T('rx_start_confirm') });
    if (!ok) return;
    try {
      await ui.busy(startBtn, api.post(base + 'reaction', { request: ui.requestId() }));
      ui.toast(T('rx_started'), { tone: 'ok' });
    } catch (_) { return; }
    table.reload();
  }
  startBtn.addEventListener('click', start);
}

/** One test's record in a drawer: answers, proposals, their review and status. */
function openTest(ctx, k, id, changed) {
  const { ui, el, T, base, api, fmt } = k;
  const body = el('div', { class: 'eg-test' });
  const foot = el('div', { class: 'eg-test-foot' });
  const drawer = ui.drawer({ title: T('rx_title', { id: id.slice(0, 8) }), body, footer: [foot], wide: true, onClose: () => { view += 1; } });
  const path = base + 'reaction/' + encodeURIComponent(id);
  let view = 0;
  const later = (fn, ms) => { const mine = view; setTimeout(() => { if (mine === view && ctx.alive()) fn(); }, ms); };

  /** The record; `polling` while the test runs: asked quietly, tried again on a failure. */
  async function record(polling) {
    const mine = ++view;
    let data;
    try { data = await api.get(path, polling ? { quiet: true } : undefined); } catch (_) {
      if (mine !== view) return;
      if (polling) later(() => record(true), 3000); else drawer.close();
      return;
    }
    if (mine !== view) return;
    body.textContent = '';
    foot.textContent = '';
    drawer.setDescription(data.label);
    const s = data.summary || {};
    const q = data.question || {};
    body.append(el('div', { class: 'eg-test-stats' },
      stat(T('rx_question'), T('rx_q', { a: q.a, b: q.b, answer: q.answer })),
      stat(T('rx_answers'), fmt.number(s.answers)),
      stat(T('rx_correct'), fmt.number(s.correct)),
      stat(T('rx_suspects'), fmt.number(s.suspects))));
    body.append(el('div', { class: 'eg-test-meta' }, rxPill(k, data.state, data.label),
      data.started_ms ? el('span', { class: 'muted num', text: fmt.date(Math.floor(data.started_ms / 1000)) }) : null));
    if (data.state === 'active' || data.state === 'queued') { body.append(ui.callout({ tone: 'accent', text: T('rx_live') })); later(() => record(true), 3000); }
    if (data.proposable) {
      body.append(el('div', { class: 'eg-test-actions' },
        ui.button({ label: T('rx_review_ban'), icon: 'ban', kind: 'danger', size: 'sm', onClick: (e) => propose('ban', 'all', e.currentTarget) }),
        ui.button({ label: T('rx_review_bl'), icon: 'shield', kind: 'secondary', size: 'sm', onClick: (e) => propose('blacklist', 'all', e.currentTarget) })));
    }
    const answers = data.answers || [];
    if (!answers.length) body.append(ui.empty({ icon: 'inbox', title: T('rx_no_answers'), compact: true }));
    else {
      body.append(ui.table({
        rowKey: 'user', pageSize: 10, rows: answers,
        columns: [
          { key: 'rank', label: T('rx_rank'), align: 'num', width: '56px' },
          { key: 'user', label: T('member'), render: (r) => person(k, r.user, r.name) },
          { key: 'elapsed_ms', label: T('rx_time'), align: 'num', render: (r) => el('span', { class: 'num' + (r.suspect ? ' eg-down' : ''), text: r.elapsed_ms === null || r.elapsed_ms === undefined ? T('rx_no_time') : T('rx_ms', { n: fmt.number(r.elapsed_ms) }) }) },
          { key: 'correct', label: T('rx_result'), render: (r) => ui.pill(r.correct ? T('rx_right') : T('rx_wrong'), { tone: r.correct ? 'ok' : 'neutral', icon: r.correct ? 'check' : 'x' }) },
          {
            key: 'suspect', label: T('rx_flag'), align: 'num',
            render: (r) => {
              if (!r.suspect) return '';
              if (!data.proposable) return ui.pill(T('rx_suspect'), { tone: 'warn', icon: 'warning' });
              return ui.button({ label: T('rx_review_one'), kind: 'danger-ghost', size: 'sm', onClick: (e) => propose('ban', String(r.user), e.currentTarget) });
            },
          },
        ],
      }).el);
    }
    if ((data.actions || []).length) {
      const list = el('ul', { class: 'eg-actions' });
      for (const a of data.actions) {
        const row = el('li', {}, el('div', { class: 'eg-action-text' },
          el('strong', { text: T(a.kind === 'ban' ? 'rx_kind_ban' : 'rx_kind_blacklist') }),
          el('span', { class: 'muted', text: T('rx_targets', { n: fmt.number(a.targets) }) })), rxPill(k, a.open ? 'pending' : a.state, a.label));
        const buttons = el('div', { class: 'eg-row-actions' });
        if (a.open) {
          buttons.append(ui.button({ label: T('rx_cancel'), kind: 'ghost', size: 'sm', onClick: (e) => decide(a.id, true, e.currentTarget) }),
            ui.button({ label: T('h_confirm'), kind: 'danger', size: 'sm', onClick: (e) => confirmProposal({ id: a.id, kind: a.kind, targets: new Array(a.targets) }, e.currentTarget) }));
        } else if (a.state === 'confirmed') buttons.append(ui.button({ label: T('rx_status'), kind: 'secondary', size: 'sm', onClick: () => status(a.id) }));
        row.append(buttons);
        list.append(row);
      }
      body.append(el('section', { class: 'eg-block' }, el('h3', { class: 'eg-block-title', text: T('rx_mine') }), list));
    }
    if (data.removable) {
      const del = ui.button({ label: T('rx_delete'), icon: 'trash', kind: 'danger-ghost' });
      del.addEventListener('click', () => remove(del));
      foot.append(del);
    }
    foot.append(el('span', { class: 'spacer' }), ui.button({ label: T('close'), kind: 'secondary', onClick: () => drawer.close() }));
  }
  function stat(label, value) {
    return el('div', { class: 'eg-stat' }, el('span', { class: 'muted', text: label }), el('strong', { class: 'num', text: value }));
  }
  async function propose(kind, target, button) {
    let proposal;
    try { proposal = (await ui.busy(button, api.post(path + '/propose', { kind, target, request: ui.requestId() }))).proposal; } catch (_) { return; }
    review(proposal);
  }
  function review(p) {
    view += 1;
    body.textContent = '';
    foot.textContent = '';
    const shared = p.kind === 'blacklist';
    drawer.setDescription(T(shared ? 'rx_kind_blacklist' : 'rx_kind_ban') + ' · ' + T('rx_targets', { n: fmt.number(p.targets.length) }));
    body.append(ui.callout({ tone: 'warn', text: T('rx_review_hint') + ' ' + T('rx_expires', { time: fmt.date(p.expires, { year: undefined, month: undefined, day: undefined }) }) }));
    if (shared) body.append(ui.callout({ tone: 'danger', title: T('rx_shared_title'), text: T('rx_shared_text') }));
    body.append(ui.table({
      rowKey: 'user', pageSize: 20, rows: p.targets,
      columns: [
        { key: 'user', label: T('member'), render: (r) => person(k, r.user, r.name) },
        { key: 'elapsed_ms', label: T('rx_time'), align: 'num', render: (r) => el('span', { class: 'num eg-down', text: r.elapsed_ms === null || r.elapsed_ms === undefined ? T('rx_no_time') : T('rx_ms', { n: fmt.number(r.elapsed_ms) }) }) },
      ],
    }).el);
    const yes = ui.button({ label: T('rx_confirm'), icon: 'ban', kind: 'danger' });
    const no = ui.button({ label: T('rx_cancel'), kind: 'secondary' });
    yes.addEventListener('click', () => confirmProposal(p, yes));
    no.addEventListener('click', () => decide(p.id, true, no));
    foot.append(ui.button({ label: T('rx_back_test'), icon: 'arrow-left', kind: 'ghost', onClick: () => record() }), el('span', { class: 'spacer' }), no, yes);
  }
  async function confirmProposal(p, button) {
    if (p.kind === 'blacklist') {
      const ok = await ui.confirm({ title: T('rx_shared_confirm_title'), text: T('rx_shared_confirm_text', { n: fmt.number(p.targets.length) }), confirm: T('rx_confirm'), tone: 'danger' });
      if (!ok) return;
    }
    let done;
    try { done = await ui.busy(button, api.post(base + 'reaction/actions/' + encodeURIComponent(p.id), { cancel: false })); } catch (_) { return; }
    ui.toast(T('rx_queued'), { tone: 'ok' });
    changed();
    showStatus(done.status);
  }
  async function decide(action, cancel, button) {
    try { await ui.busy(button, api.post(base + 'reaction/actions/' + encodeURIComponent(action), { cancel })); } catch (_) { return; }
    if (cancel) ui.toast(T('rx_cancelled'));
    changed();
    record();
  }
  async function status(action, polling) {
    const mine = view;
    let data;
    try { data = await api.get(base + 'reaction/actions/' + encodeURIComponent(action), polling ? { quiet: true } : undefined); } catch (_) {
      if (polling && mine === view) later(() => status(action, true), 3000);
      return;
    }
    if (polling && mine !== view) return;
    showStatus(data);
  }
  function showStatus(data) {
    const mine = ++view;
    body.textContent = '';
    foot.textContent = '';
    drawer.setDescription(T('rx_status') + ' · ' + T(data.kind === 'ban' ? 'rx_kind_ban' : 'rx_kind_blacklist'));
    body.append(el('div', { class: 'eg-test-meta' }, rxPill(k, data.state, data.label)));
    const counts = el('div', { class: 'eg-test-stats' });
    for (const c of data.counts || []) counts.append(stat(c.label, fmt.number(c.count)));
    if (counts.children.length) body.append(counts);
    if (!data.finished) body.append(ui.callout({ tone: 'info', text: T('queued_note') }));
    body.append(ui.table({
      rowKey: 'user', pageSize: 20, rows: data.targets || [],
      columns: [
        { key: 'user', label: T('member'), render: (r) => person(k, r.user, r.name) },
        { key: 'state', label: T('rx_job_state'), render: (r) => rxPill(k, r.state, r.label) },
        { key: 'error', label: T('rx_error'), render: (r) => el('span', { class: 'muted eg-error', text: r.error || '' }) },
      ],
    }).el);
    foot.append(ui.button({ label: T('rx_back_test'), icon: 'arrow-left', kind: 'ghost', onClick: () => record() }), el('span', { class: 'spacer' }),
      ui.button({ label: T('rx_refresh_status'), icon: 'refresh', kind: 'secondary', onClick: () => status(data.id) }));
    if (!data.finished) later(() => { if (mine === view) status(data.id, true); }, 3000);
  }
  async function remove(button) {
    const ok = await ui.confirm({ title: T('rx_delete_title'), text: T('rx_delete_text'), confirm: T('rx_delete'), tone: 'danger' });
    if (!ok) return;
    try { await ui.busy(button, api.post(path + '/delete', {})); } catch (_) { return; }
    ui.toast(T('rx_deleted'), { tone: 'ok' });
    drawer.close();
    changed();
  }
  body.append(ui.skeleton({ kind: 'rows', count: 4 }));
  record();
}
