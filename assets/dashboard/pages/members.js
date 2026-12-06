// 網頁後台「成員與紀錄」頁面模組 (1.1 補五十五, F 成員): 成員 (members),
// 處置紀錄 (modlog) and 警告紀錄 (warnings). Every number and every action is
// the bot's: the list is the people the bot has seen in the group (Telegram
// gives a bot no full roster), a member's card is the member panel's, and an
// action is proposed, confirmed in a dialog, queued and followed as the
// member panel does it (/api/g/{chat}/members/{user}/action, then
// /api/g/{chat}/member-actions/{id}); the platform is asked again just before
// anything is sent. The records say which actions came from this page.
// 加減積分 uses the 積分管理 endpoints (/api/g/{chat}/engage/points/…).

const TEXTS = {
  'zh-TW': {
    members_desc: '機器人在本群看過的成員。點一位成員，查看身分、警告、積分與處置紀錄，並可禁言、封禁或踢出。',
    tab_recent: '近期成員', tab_banned: '封禁中', tab_blacklist: '黑名單', tab_history: '我的操作',
    search_ph: '搜尋名稱、@用戶名或帳號編號…', col_member: '成員', col_status: '目前身分', col_warnings: '警告', col_seen: '最後出現',
    status_unknown: '未查詢', status_hint: '點開成員才會向 Telegram 查詢目前身分。',
    exact_open: '打開', exact_title: '找到這位成員', exact_unseen: '機器人還沒在本群看過他，但可以直接查詢。',
    recent_empty_title: '還沒有成員紀錄', recent_empty_text: '機器人在群裡看到有人發言、進群或退群後，他們就會出現在這裡。也可以直接輸入帳號編號查詢。',
    no_match_title: '沒有符合的成員', no_match_text: '試試 @用戶名或完整的帳號編號；只有機器人在本群看過的人會列出。',
    channel_title: '頻道沒有成員頁', channel_text: '成員管理只適用於群組。',
    member_title: '成員詳情', copy_id: '複製帳號編號', refresh: '重新整理', close: '關閉',
    you: '你自己', facts_warnings: '目前警告', facts_points: '積分', points_off: '未開啟', warn_forever: '永不過期', warn_days: '有效 {n} 天',
    sec_actions: '處置', sec_warnings: '警告', sec_points: '積分', sec_records: '最近處置紀錄',
    act_mute: '禁言', act_unmute: '解除禁言', act_ban: '封禁', act_unban: '解除封禁', act_kick: '踢出群組',
    how_long_mute: '禁言多久？', how_long_ban: '封禁多久？', permanent: '持續封禁', custom: '自訂時間', next: '下一步', back: '返回',
    custom_range: '請輸入 1 分鐘到 365 天之間的時間。',
    confirm_title: '{action}：{name}', confirm_go: '確認執行', confirm_lede: '對象：{name}（{id}）。', confirm_long: '時間：{duration}。',
    confirm_tail: '確認後立即排入佇列，送出前機器人會再向 Telegram 確認一次權限與身分。',
    cancelled: '已取消，沒有排程。', queued: '已排入佇列。', result_title: '執行結果', result_done: '已完成。',
    result_failed: '沒有成功：Telegram 拒絕或權限不足。', result_wait: '等待執行中…', result_slow: '還在等待執行；稍後可在「我的操作」查看結果。',
    revoke_one: '撤銷一次', revoke_title: '撤銷 {name} 的一次警告？', revoke_text: '撤銷最近一次仍有效的警告，處置紀錄會記為網頁後台。不會在群裡發通知。',
    revoked: '已撤銷，目前 {count}/{limit}。', nothing_revoked: '他目前沒有有效的警告。', see_warnings: '查看警告紀錄',
    points_adjust: '增減積分', points_custom: '自訂', points_confirm_title: '{sign}{n} 積分：{name}', points_confirm_text: '目前 {balance}。確認時以最新餘額計算，五分鐘內有效。',
    points_done: '已調整，現在 {result}。', points_bad: '請輸入不為零的整數，例如 25 或 -10。', points_open_settings: '前往積分設定', points_ledger: '積分管理',
    see_all_records: '查看全部紀錄', no_records: '最近 90 天沒有處置紀錄。',
    banned_note: '依處置紀錄推算：最近 90 天內最後一筆是封禁、而且還沒到期的成員。管理員在 Telegram 裡自己封的、或早於紀錄的封禁不會列出；在 Telegram 解封的仍可能出現。',
    col_banned_at: '封禁時間', col_until: '期限', col_by: '操作者', col_source: '來源', until_forever: '持續',
    batch_unban: '解除封禁', batch_title: '解除 {n} 位成員的封禁？', batch_text: '每一位都會先檢查目前身分，再排入佇列。', batch_done: '已排入 {ok} 位；{fail} 位沒有執行。',
    banned_empty_title: '紀錄裡沒有封禁中的成員', banned_empty_text: '機器人或管理員透過機器人封禁的成員會出現在這裡。',
    bl_title: '共享黑名單', bl_note: '共享黑名單由反應測試的「加入共享黑名單」加入，所有使用這個機器人的群組共用；這裡只列出從本群加入的成員。整份名單共 {n} 人。',
    bl_setting: '入群時擋下共享黑名單', col_reason: '原因', col_added: '加入時間', reason_reaction_review: '反應測試', bl_empty_title: '本群沒有加入過黑名單',
    bl_empty_text: '在「反應測試」結束後選「加入共享黑名單」，成員就會出現在這裡。',
    history_note: '只顯示你在本群發起的處置；點一列查看確認與結果。', col_time: '時間', col_action: '動作', col_target: '對象', col_state: '狀態',
    history_empty: '你還沒有在本群發起過處置。', state_pending: '待確認', state_expired: '已逾時', state_cancelled: '已取消', state_confirmed: '已確認',
    action_title: '處置確認與結果', confirm_now: '確認執行', cancel_now: '取消這次操作', target_back: '打開此成員',
    modlog_desc: '本群最近 90 天的處置：誰、在什麼時候、對誰做了什麼，以及來自哪裡。',
    filter_member: '篩選成員：@用戶名或帳號編號', filter_clear: '清除篩選', filter_any_action: '全部動作', filter_any_source: '全部來源',
    src_people: '管理員操作', src_rules: '自動規則與 AI', range_day: '24 小時', range_week: '7 天', range_month: '30 天', range_all: '90 天',
    modlog_empty_title: '沒有符合的紀錄', modlog_empty_text: '換個篩選條件試試；紀錄保留 90 天。', export_csv: '匯出 CSV', exporting: '匯出中…', exported: '已匯出 {n} 筆。',
    by_member: '只看 {name}',
    act_warn: '警告', act_revoke: '撤銷警告', act_unban_log: '解封', act_bite: '咬他', act_kick_log: '踢出', for_good: '永久',
    source_reply: '回覆字', source_command: '指令', source_menu: '成員選單（Telegram）', source_web: '網頁後台', source_admit: '/入群', source_amnesty: '解除（特赦）', source_ai: 'AI 審核',
    source_appeal: '自助解封', source_words: '違禁詞', source_spam: '反垃圾', source_speak: '發言資格', source_nsfw: '色情檢測', source_reactlimit: '表情回應上限',
    source_quickleave: '閃退屏蔽', source_guest: '訪客機器人封禁', source_legacy: '舊資料', source_unknown: '其他',
    warnings_desc: '目前仍有效的警告。達到上限的成員會被封禁，警告同時清空。', warn_limit: '警告上限', warn_limit_text: '{n} 次即封禁', warn_life: '每次警告有效',
    warn_life_days: '{n} 天', warn_reply: '回覆式處置', warn_rules: '調整規則', col_count: '目前警告', col_latest: '最近一次',
    warnings_empty_title: '目前沒有有效的警告', warnings_empty_text: '管理員回覆「警告」或自動規則先警告時，會出現在這裡。',
    warn_detail_title: '警告紀錄', col_weight: '次數', counted: '計入', lapsed: '已過期', by_rule: '自動規則', open_member: '打開成員',
    warn_count_now: '目前 {count}/{limit}', events_empty: '沒有警告紀錄。', on: '已開啟', off: '已關閉',
  },
  'zh-CN': {
    members_desc: '机器人在本群见过的成员。点一位成员，查看身份、警告、积分与处置记录，并可禁言、封禁或踢出。',
    tab_recent: '近期成员', tab_banned: '封禁中', tab_blacklist: '黑名单', tab_history: '我的操作',
    search_ph: '搜索名称、@用户名或账号编号…', col_member: '成员', col_status: '目前身份', col_warnings: '警告', col_seen: '最后出现',
    status_unknown: '未查询', status_hint: '点开成员才会向 Telegram 查询目前身份。',
    exact_open: '打开', exact_title: '找到这位成员', exact_unseen: '机器人还没在本群见过他，但可以直接查询。',
    recent_empty_title: '还没有成员记录', recent_empty_text: '机器人在群里看到有人发言、进群或退群后，他们就会出现在这里。也可以直接输入账号编号查询。',
    no_match_title: '没有符合的成员', no_match_text: '试试 @用户名或完整的账号编号；只有机器人在本群见过的人会列出。',
    channel_title: '频道没有成员页', channel_text: '成员管理只适用于群组。',
    member_title: '成员详情', copy_id: '复制账号编号', refresh: '刷新', close: '关闭',
    you: '你自己', facts_warnings: '目前警告', facts_points: '积分', points_off: '未开启', warn_forever: '永不过期', warn_days: '有效 {n} 天',
    sec_actions: '处置', sec_warnings: '警告', sec_points: '积分', sec_records: '最近处置记录',
    act_mute: '禁言', act_unmute: '解除禁言', act_ban: '封禁', act_unban: '解除封禁', act_kick: '移出群组',
    how_long_mute: '禁言多久？', how_long_ban: '封禁多久？', permanent: '持续封禁', custom: '自定义时间', next: '下一步', back: '返回',
    custom_range: '请输入 1 分钟到 365 天之间的时间。',
    confirm_title: '{action}：{name}', confirm_go: '确认执行', confirm_lede: '对象：{name}（{id}）。', confirm_long: '时间：{duration}。',
    confirm_tail: '确认后立即排入队列，发送前机器人会再向 Telegram 确认一次权限与身份。',
    cancelled: '已取消，没有排程。', queued: '已排入队列。', result_title: '执行结果', result_done: '已完成。',
    result_failed: '没有成功：Telegram 拒绝或权限不足。', result_wait: '等待执行中…', result_slow: '还在等待执行；稍后可在「我的操作」查看结果。',
    revoke_one: '撤销一次', revoke_title: '撤销 {name} 的一次警告？', revoke_text: '撤销最近一次仍有效的警告，处置记录会记为网页后台。不会在群里发通知。',
    revoked: '已撤销，目前 {count}/{limit}。', nothing_revoked: '他目前没有有效的警告。', see_warnings: '查看警告记录',
    points_adjust: '增减积分', points_custom: '自定义', points_confirm_title: '{sign}{n} 积分：{name}', points_confirm_text: '目前 {balance}。确认时以最新余额计算，五分钟内有效。',
    points_done: '已调整，现在 {result}。', points_bad: '请输入不为零的整数，例如 25 或 -10。', points_open_settings: '前往积分设置', points_ledger: '积分管理',
    see_all_records: '查看全部记录', no_records: '最近 90 天没有处置记录。',
    banned_note: '依处置记录推算：最近 90 天内最后一条是封禁、而且还没到期的成员。管理员在 Telegram 里自己封的、或早于记录的封禁不会列出；在 Telegram 解封的仍可能出现。',
    col_banned_at: '封禁时间', col_until: '期限', col_by: '操作者', col_source: '来源', until_forever: '持续',
    batch_unban: '解除封禁', batch_title: '解除 {n} 位成员的封禁？', batch_text: '每一位都会先检查目前身份，再排入队列。', batch_done: '已排入 {ok} 位；{fail} 位没有执行。',
    banned_empty_title: '记录里没有封禁中的成员', banned_empty_text: '机器人或管理员通过机器人封禁的成员会出现在这里。',
    bl_title: '共享黑名单', bl_note: '共享黑名单由反应测试的「加入共享黑名单」加入，所有使用这个机器人的群组共用；这里只列出从本群加入的成员。整份名单共 {n} 人。',
    bl_setting: '入群时拦下共享黑名单', col_reason: '原因', col_added: '加入时间', reason_reaction_review: '反应测试', bl_empty_title: '本群没有加入过黑名单',
    bl_empty_text: '在「反应测试」结束后选「加入共享黑名单」，成员就会出现在这里。',
    history_note: '只显示你在本群发起的处置；点一行查看确认与结果。', col_time: '时间', col_action: '操作', col_target: '对象', col_state: '状态',
    history_empty: '你还没有在本群发起过处置。', state_pending: '待确认', state_expired: '已超时', state_cancelled: '已取消', state_confirmed: '已确认',
    action_title: '处置确认与结果', confirm_now: '确认执行', cancel_now: '取消本次操作', target_back: '打开此成员',
    modlog_desc: '本群最近 90 天的处置：谁、在什么时候、对谁做了什么，以及来自哪里。',
    filter_member: '筛选成员：@用户名或账号编号', filter_clear: '清除筛选', filter_any_action: '全部操作', filter_any_source: '全部来源',
    src_people: '管理员操作', src_rules: '自动规则与 AI', range_day: '24 小时', range_week: '7 天', range_month: '30 天', range_all: '90 天',
    modlog_empty_title: '没有符合的记录', modlog_empty_text: '换个筛选条件试试；记录保留 90 天。', export_csv: '导出 CSV', exporting: '导出中…', exported: '已导出 {n} 条。',
    by_member: '只看 {name}',
    act_warn: '警告', act_revoke: '撤销警告', act_unban_log: '解封', act_bite: '咬他', act_kick_log: '踢出', for_good: '永久',
    source_reply: '回复字', source_command: '指令', source_menu: '成员菜单（Telegram）', source_web: '网页后台', source_admit: '/入群', source_amnesty: '解除（特赦）', source_ai: 'AI 审核',
    source_appeal: '自助解封', source_words: '违禁词', source_spam: '反垃圾', source_speak: '发言资格', source_nsfw: '色情检测', source_reactlimit: '表情回应上限',
    source_quickleave: '闪退屏蔽', source_guest: '访客机器人封禁', source_legacy: '旧数据', source_unknown: '其他',
    warnings_desc: '目前仍有效的警告。达到上限的成员会被封禁，警告同时清空。', warn_limit: '警告上限', warn_limit_text: '{n} 次即封禁', warn_life: '每次警告有效',
    warn_life_days: '{n} 天', warn_reply: '回复式处置', warn_rules: '调整规则', col_count: '目前警告', col_latest: '最近一次',
    warnings_empty_title: '目前没有有效的警告', warnings_empty_text: '管理员回复「警告」或自动规则先警告时，会出现在这里。',
    warn_detail_title: '警告记录', col_weight: '次数', counted: '计入', lapsed: '已过期', by_rule: '自动规则', open_member: '打开成员',
    warn_count_now: '目前 {count}/{limit}', events_empty: '没有警告记录。', on: '已开启', off: '已关闭',
  },
  en: {
    members_desc: 'People the bot has seen in this group. Open one to see their status, warnings, points and records, and to mute, ban or remove them.',
    tab_recent: 'Recent members', tab_banned: 'Banned', tab_blacklist: 'Blacklist', tab_history: 'My actions',
    search_ph: 'Search a name, @username or user ID…', col_member: 'Member', col_status: 'Status', col_warnings: 'Warnings', col_seen: 'Last seen',
    status_unknown: 'Not checked', status_hint: 'Telegram is asked for the current status when you open a member.',
    exact_open: 'Open', exact_title: 'Member found', exact_unseen: 'The bot has not seen them here yet, but you can look them up.',
    recent_empty_title: 'No members on record yet', recent_empty_text: 'People show here once the bot sees them post, join or leave. You can also look someone up by their user ID.',
    no_match_title: 'No matching members', no_match_text: 'Try an @username or the full user ID; only people the bot has seen here are listed.',
    channel_title: 'Channels have no member page', channel_text: 'Member management is for groups only.',
    member_title: 'Member', copy_id: 'Copy user ID', refresh: 'Refresh', close: 'Close',
    you: 'You', facts_warnings: 'Warnings', facts_points: 'Points', points_off: 'Off', warn_forever: 'never lapse', warn_days: 'count {n} days',
    sec_actions: 'Actions', sec_warnings: 'Warnings', sec_points: 'Points', sec_records: 'Latest records',
    act_mute: 'Mute', act_unmute: 'Unmute', act_ban: 'Ban', act_unban: 'Unban', act_kick: 'Remove',
    how_long_mute: 'Mute for how long?', how_long_ban: 'Ban for how long?', permanent: 'Until unbanned', custom: 'Custom', next: 'Next', back: 'Back',
    custom_range: 'Enter a time from 1 minute to 365 days.',
    confirm_title: '{action}: {name}', confirm_go: 'Confirm', confirm_lede: 'Person: {name} ({id}).', confirm_long: 'For: {duration}.',
    confirm_tail: 'It is queued at once; the bot checks the rights and the member with Telegram again just before sending.',
    cancelled: 'Cancelled. Nothing was queued.', queued: 'Queued.', result_title: 'Result', result_done: 'Done.',
    result_failed: 'It did not go through: Telegram refused, or a right is missing.', result_wait: 'Waiting to run…', result_slow: 'Still waiting; see the result later under My actions.',
    revoke_one: 'Take one back', revoke_title: 'Take back one warning of {name}?', revoke_text: 'The latest warning that counts is taken back and recorded as the web dashboard’s. Nothing is posted in the group.',
    revoked: 'Taken back; now {count}/{limit}.', nothing_revoked: 'They have no warnings that count.', see_warnings: 'See warnings',
    points_adjust: 'Adjust points', points_custom: 'Custom', points_confirm_title: '{sign}{n} points: {name}', points_confirm_text: 'Now {balance}. Applied to the balance at confirmation; valid for five minutes.',
    points_done: 'Adjusted; now {result}.', points_bad: 'Enter a non-zero whole number, e.g. 25 or -10.', points_open_settings: 'Point settings', points_ledger: 'Points ledger',
    see_all_records: 'See all records', no_records: 'No records in the last 90 days.',
    banned_note: 'Worked out from the records: members whose latest record within 90 days is a ban that has not run out. Bans made in Telegram itself or before the records are not listed; one lifted in Telegram may still show.',
    col_banned_at: 'Banned at', col_until: 'Until', col_by: 'By', col_source: 'Source', until_forever: 'Lasting',
    batch_unban: 'Unban', batch_title: 'Unban {n} members?', batch_text: 'Each one’s status is checked before it is queued.', batch_done: '{ok} queued; {fail} not done.',
    banned_empty_title: 'No one banned on record', banned_empty_text: 'Members banned by the bot, or through it, show here.',
    bl_title: 'Shared blacklist', bl_note: 'The shared blacklist is filled from reaction tests (Add to the shared blacklist) and is used by every group of this bot; only the members added from this group are listed. It holds {n} in all.',
    bl_setting: 'Turn away the shared blacklist', col_reason: 'Reason', col_added: 'Added', reason_reaction_review: 'Reaction test', bl_empty_title: 'Nobody added from this group',
    bl_empty_text: 'After a reaction test, choose “Add to the shared blacklist” and the member shows here.',
    history_note: 'Only the actions you started here. Open one to see its confirmation and result.', col_time: 'Time', col_action: 'Action', col_target: 'Person', col_state: 'State',
    history_empty: 'You have not started any action here yet.', state_pending: 'To confirm', state_expired: 'Expired', state_cancelled: 'Cancelled', state_confirmed: 'Confirmed',
    action_title: 'Action and result', confirm_now: 'Confirm', cancel_now: 'Cancel this action', target_back: 'Open this member',
    modlog_desc: 'What was done here in the last 90 days: who did what, to whom, when, and from where.',
    filter_member: 'Filter: @username or user ID', filter_clear: 'Clear filter', filter_any_action: 'All actions', filter_any_source: 'All sources',
    src_people: 'By people', src_rules: 'Rules and AI', range_day: '24 hours', range_week: '7 days', range_month: '30 days', range_all: '90 days',
    modlog_empty_title: 'No matching records', modlog_empty_text: 'Try other filters; records are kept for 90 days.', export_csv: 'Export CSV', exporting: 'Exporting…', exported: '{n} exported.',
    by_member: 'Only {name}',
    act_warn: 'Warned', act_revoke: 'Warning taken back', act_unban_log: 'Unbanned', act_bite: 'Bitten', act_kick_log: 'Removed', for_good: 'for good',
    source_reply: 'Reply word', source_command: 'Command', source_menu: 'Member menu (Telegram)', source_web: 'Web dashboard', source_admit: '/入群', source_amnesty: 'Amnesty', source_ai: 'AI review',
    source_appeal: 'Self-service unmute', source_words: 'Banned words', source_spam: 'Anti-spam', source_speak: 'Who may speak', source_nsfw: 'NSFW check', source_reactlimit: 'Reaction limit',
    source_quickleave: 'Quick-leave ban', source_guest: 'Guest bot ban', source_legacy: 'Carried over', source_unknown: 'Other',
    warnings_desc: 'Warnings that count now. A member who reaches the limit is banned and their warnings cleared.', warn_limit: 'Limit', warn_limit_text: 'ban at {n}', warn_life: 'Each warning counts',
    warn_life_days: '{n} days', warn_reply: 'Reply moderation', warn_rules: 'Adjust the rules', col_count: 'Warnings', col_latest: 'Latest',
    warnings_empty_title: 'No warnings count now', warnings_empty_text: 'Warnings from a reply word, or a rule that warns first, show here.',
    warn_detail_title: 'Warnings', col_weight: 'Count', counted: 'Counts', lapsed: 'Lapsed', by_rule: 'A rule', open_member: 'Open member',
    warn_count_now: 'Now {count}/{limit}', events_empty: 'No warnings on record.', on: 'On', off: 'Off',
  },
};

const ACTION_ICONS = { mute: 'lock', unmute: 'message-check', ban: 'ban', unban: 'check', kick: 'door' };
const LOG_ACTIONS = ['warn', 'revoke', 'mute', 'unmute', 'ban', 'unban', 'kick', 'bite'];
const PEOPLE_SOURCES = ['reply', 'command', 'menu', 'web', 'admit', 'amnesty'];
const RULE_SOURCES = ['ai', 'appeal', 'words', 'spam', 'speak', 'nsfw', 'reactlimit', 'quickleave', 'guest'];
const DURATIONS = [300, 3600, 86400, 604800];
const POINT_STEPS = [10, 50, 100, -10, -50, -100];
const SETTLED = new Set(['done', 'failed', 'cancelled', 'quarantined', 'uncertain']);
const MIN_SECONDS = 60;
const MAX_SECONDS = 365 * 86400;

export default {
  pages: {
    members: { render: renderMembers },
    modlog: { render: renderModlog },
    warnings: { render: renderWarnings },
  },
};

// ------------------------------------------------------------ helpers ---
function base(ctx) { return '/api/g/' + encodeURIComponent(ctx.chat); }
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
function tr(ctx) { return ctx.ui.translator(TEXTS); }
function nameOf(person) { return (person && (person.name || (person.id !== undefined ? String(person.id) : ''))) || ''; }
/** A person: their initial on a soft color, their name, and a quiet line under it. */
function personCell(ctx, person, sub) {
  const { el, ui } = ctx;
  const name = nameOf(person);
  const line = sub !== undefined ? sub : [person.username ? '@' + person.username : null, person.id].filter(Boolean).join(' · ');
  return el('div', { class: 'mb-person' }, ui.avatar(name, person.id, 'sm'),
    el('div', { class: 'mb-person-text' }, el('span', { class: 'mb-name', text: name }), line ? el('span', { class: 'mb-sub num', text: String(line) }) : null));
}
function actionLabel(T, action) {
  const key = { unban: 'act_unban_log', kick: 'act_kick_log' }[action] || 'act_' + action;
  return T(key);
}
function actionTone(action) {
  return { warn: 'warn', revoke: 'outline', mute: 'accent', unmute: 'ok', ban: 'danger', unban: 'ok', kick: 'danger', bite: 'neutral' }[action] || 'neutral';
}
/** What was done, and for how long where it lasts, as a pill. */
function actionPill(ctx, T, action, seconds) {
  let text = actionLabel(T, action);
  if (seconds > 0 && ['mute', 'ban', 'bite'].includes(action)) text += ' · ' + ctx.ui.fmt.duration(seconds);
  else if (action === 'mute') text += ' · ' + T('for_good');
  return ctx.ui.pill(text, { tone: actionTone(action) });
}
function sourceLabel(T, source) {
  const text = T('source_' + (source || 'unknown'));
  return text === 'source_' + source ? T('source_unknown') : text;
}
/** Who acted: a person, or (alone) the rule or review. */
function actorCell(ctx, T, row) {
  const { el, icon } = ctx;
  if (row.automatic || !row.actor) return el('span', { class: 'mb-rule' }, icon('bot', 'icon-sm'), el('span', { text: sourceLabel(T, row.source) }));
  return personCell(ctx, row.actor, String(row.actor.id));
}
function statusTone(status) {
  return { creator: 'accent', administrator: 'accent', member: 'ok', restricted: 'warn', left: 'outline', kicked: 'danger' }[status] || 'outline';
}
function durationText(ctx, T, kind, seconds) {
  if (!seconds) return kind === 'ban' ? T('permanent') : '';
  return ctx.ui.fmt.duration(seconds);
}
/** Sets the page's query (?tab=…, ?member=…) without drawing the page again. */
function setQuery(changes) {
  try {
    const params = new URLSearchParams(location.search);
    for (const [key, value] of Object.entries(changes)) {
      if (value === null || value === undefined || value === '') params.delete(key); else params.set(key, String(value));
    }
    const search = params.toString();
    history.replaceState(history.state, '', location.pathname + (search ? '?' + search : ''));
  } catch (_) { /* an old browser keeps its address */ }
}
function channelPage(ctx, T) {
  if (!ctx.group || ctx.group.kind !== 'channel') return false;
  ctx.mount.append(ctx.ui.card({ body: ctx.ui.empty({ icon: 'users', title: T('channel_title'), text: T('channel_text') }) }));
  return true;
}

// ------------------------------------------------------------ 成員 ------
async function renderMembers(ctx) {
  const { ui, el } = ctx;
  const T = tr(ctx);
  ctx.setDescription(T('members_desc'));
  if (channelPage(ctx, T)) return;
  const tabNames = ['recent', 'banned', 'blacklist', 'history'];
  let current = tabNames.includes(ctx.query.get('tab')) ? ctx.query.get('tab') : 'recent';
  const panel = el('div', { class: 'mb-panel stack' });
  const tabs = ui.tabs({
    items: tabNames.map((value) => ({ value, label: T('tab_' + value) })),
    value: current,
    label: T('tab_recent'),
    onChange(value) { current = value; setQuery({ tab: value === 'recent' ? null : value }); show(); },
  });
  ctx.mount.append(tabs.el, panel);
  function show() {
    panel.textContent = '';
    const draw = { recent: recentTab, banned: bannedTab, blacklist: blacklistTab, history: historyTab }[current];
    draw(ctx, T, panel).catch((error) => {
      if (!ctx.alive()) return;
      panel.textContent = '';
      panel.append(ui.card({ body: ui.empty({ icon: 'alert-circle', title: ctx.t('load_failed'), text: error && error.message, action: { label: ctx.t('retry'), icon: 'refresh', onClick: show } }) }));
    });
  }
  show();
  const opened = Number(ctx.query.get('member'));
  if (opened > 0) openMember(ctx, opened);
}

async function recentTab(ctx, T, panel) {
  const { ui, el } = ctx;
  let search = '';
  let lastLimit = null;
  let table = null;
  const exactBox = el('div', { class: 'mb-exact-slot' });
  const hint = el('p', { class: 'mb-note', text: T('status_hint') });
  const holder = el('div');
  const changed = (value) => {
    const next = (value || '').trim();
    if (next === search) return;
    search = next;
    build();
  };
  // The search stays where it is (and keeps the focus) while the list
  // below it is drawn again.
  const input = ui.text({ placeholder: T('search_ph'), icon: 'search', type: 'search', onInput: ui.debounce(changed, 300), onChange: changed });
  panel.append(el('div', { class: 'toolbar mb-toolbar' }, input.el), exactBox, holder, hint);
  function drawExact(exact, rows) {
    exactBox.textContent = '';
    if (!exact || rows.some((r) => r.id === exact.id)) return;
    exactBox.append(el('div', { class: 'card mb-exact' },
      personCell(ctx, exact, String(exact.id)),
      el('span', { class: 'mb-exact-note', text: T('exact_unseen') }),
      ui.button({ label: T('exact_open'), kind: 'primary', size: 'sm', iconRight: 'arrow-right', onClick: () => openMember(ctx, exact.id, { onChange: () => table.reload() }) })));
  }
  function build() {
    holder.textContent = '';
    table = ui.table({
      columns: [
        { key: 'name', label: T('col_member'), render: (row) => personCell(ctx, row) },
        { key: 'status', label: T('col_status'), render: (row) => (row.status ? ui.pill(row.status_label || row.status, { tone: statusTone(row.status) }) : el('span', { class: 'muted', text: T('status_unknown') })) },
        { key: 'warnings', label: T('col_warnings'), align: 'num', render: (row) => (row.warnings > 0 ? ui.pill(row.warnings + ' / ' + (lastLimit || '–'), { tone: 'warn' }) : el('span', { class: 'muted num', text: '0' })) },
        { key: 'latest', label: T('col_seen'), render: (row) => el('time', { class: 'muted num', text: ui.fmt.relative(row.latest), title: ui.fmt.date(row.latest) }) },
      ],
      pageSize: 20,
      rowKey: 'id',
      async load({ page }) {
        const query = new URLSearchParams({ page: String(page) });
        if (search) query.set('q', search);
        const data = await ctx.api.get(base(ctx) + '/members?' + query);
        lastLimit = data.limit;
        if (data.hint) hint.textContent = data.hint;
        drawExact(data.exact, data.rows || []);
        return { rows: data.rows || [], total: data.total || 0 };
      },
      empty: search ? { icon: 'search', title: T('no_match_title'), text: T('no_match_text') } : { icon: 'users', title: T('recent_empty_title'), text: T('recent_empty_text') },
      onRowClick: (row) => openMember(ctx, row.id, { onChange: () => table.reload() }),
    });
    holder.append(table.el);
  }
  build();
}

async function bannedTab(ctx, T, panel) {
  const { ui, el } = ctx;
  panel.append(ui.callout({ tone: 'info', text: T('banned_note') }));
  const table = ui.table({
    columns: [
      { key: 'target', label: T('col_member'), render: (row) => personCell(ctx, row.target, String(row.target.id)) },
      { key: 'at', label: T('col_banned_at'), render: (row) => el('time', { class: 'num', text: ui.fmt.date(row.at), title: ui.fmt.relative(row.at) }) },
      { key: 'until', label: T('col_until'), render: (row) => (row.seconds > 0 ? el('time', { class: 'num', text: ui.fmt.date(row.at + row.seconds) }) : ui.pill(T('until_forever'), { tone: 'danger' })) },
      { key: 'by', label: T('col_by'), render: (row) => actorCell(ctx, T, row) },
      { key: 'source', label: T('col_source'), render: (row) => el('span', { class: 'muted', text: sourceLabel(T, row.source) }) },
    ],
    pageSize: 20,
    rowKey: (row) => row.target.id,
    selectable: true,
    batch: [{ label: T('batch_unban'), icon: 'check', onClick: (keys) => batchUnban(ctx, T, keys, () => table.reload()) }],
    async load({ page }) {
      const data = await ctx.api.get(base(ctx) + '/member-bans?page=' + page);
      return { rows: data.rows || [], total: data.total || 0 };
    },
    empty: { icon: 'ban', title: T('banned_empty_title'), text: T('banned_empty_text') },
    onRowClick: (row) => openMember(ctx, row.target.id, { onChange: () => table.reload() }),
  });
  panel.append(table.el);
}
/** Unban each chosen member, each as its own action: proposed (the bot's
 *  checks), then confirmed once for all. */
async function batchUnban(ctx, T, ids, done) {
  const { ui } = ctx;
  const yes = await ui.confirm({ title: T('batch_title', { n: ids.length }), text: T('batch_text'), confirm: T('confirm_go') });
  if (!yes) return;
  let ok = 0;
  let fail = 0;
  const problems = [];
  for (const id of ids) {
    try {
      const item = await ctx.api.post(base(ctx) + '/members/' + encodeURIComponent(id) + '/action', { kind: 'unban', seconds: 0, request: ui.requestId() }, { quiet: true });
      const decided = await ctx.api.post(base(ctx) + '/member-actions/' + encodeURIComponent(item.id), { cancel: false }, { quiet: true });
      if (decided.state === 'confirmed') ok += 1; else fail += 1;
    } catch (error) {
      fail += 1;
      if (error && error.message && problems.length < 3) problems.push(id + '：' + error.message);
    }
  }
  ui.toast(T('batch_done', { ok, fail }) + (problems.length ? '\n' + problems.join('\n') : ''), { tone: fail ? 'warn' : 'ok', duration: fail ? 9000 : 4000 });
  if (done) done();
}

async function blacklistTab(ctx, T, panel) {
  const { ui, el } = ctx;
  const settingsSlot = el('div');
  const note = el('div');
  panel.append(settingsSlot, note);
  // 拒絕共享黑名單入群 is 入群驗證's field: drawn as the settings pages draw it.
  try {
    const settings = await import('/pages/settings.js');
    await settings.renderSections(ctx, { sections: [{ title: { 'zh-TW': TEXTS['zh-TW'].bl_setting, 'zh-CN': TEXTS['zh-CN'].bl_setting, en: TEXTS.en.bl_setting }, rows: [{ module: 'verification', field: 'block_blacklist' }] }] }, settingsSlot);
  } catch (_) { settingsSlot.textContent = ''; }
  const table = ui.table({
    columns: [
      { key: 'user', label: T('col_member'), render: (row) => personCell(ctx, row.user, String(row.user.id)) },
      { key: 'reason', label: T('col_reason'), render: (row) => el('span', { text: T('reason_' + row.reason) === 'reason_' + row.reason ? row.reason : T('reason_' + row.reason) }) },
      { key: 'at', label: T('col_added'), render: (row) => el('time', { class: 'num muted', text: ui.fmt.date(row.at) }) },
    ],
    pageSize: 20,
    rowKey: (row) => row.user.id,
    async load({ page }) {
      const data = await ctx.api.get(base(ctx) + '/member-blacklist?page=' + page);
      note.textContent = '';
      note.append(ui.callout({ tone: 'info', title: T('bl_title'), text: T('bl_note', { n: ui.fmt.number(data.shared || 0) }) }));
      return { rows: data.rows || [], total: data.total || 0 };
    },
    empty: { icon: 'shield', title: T('bl_empty_title'), text: T('bl_empty_text') },
    onRowClick: (row) => openMember(ctx, row.user.id),
  });
  panel.append(table.el);
}

async function historyTab(ctx, T, panel) {
  const { ui, el } = ctx;
  panel.append(el('p', { class: 'mb-note', text: T('history_note') }));
  const table = ui.table({
    columns: [
      { key: 'state', label: T('col_state'), render: (row) => statePill(ctx, T, row) },
      { key: 'created_at', label: T('col_time'), render: (row) => el('time', { class: 'num', text: ui.fmt.date(row.created_at) }) },
      { key: 'kind', label: T('col_action'), render: (row) => el('span', { text: [row.kind_label, durationText(ctx, T, row.kind, row.seconds)].filter(Boolean).join(' · ') }) },
      { key: 'target', label: T('col_target'), render: (row) => personCell(ctx, { id: row.target, name: row.target_label }, String(row.target)) },
    ],
    pageSize: 8,
    rowKey: 'id',
    async load({ page }) {
      const data = await ctx.api.get(base(ctx) + '/member-actions?page=' + page);
      return { rows: data.rows || [], total: data.total || 0 };
    },
    empty: { icon: 'list', title: T('history_empty') },
    onRowClick: (row) => openAction(ctx, row, () => table.reload()),
  });
  panel.append(table.el);
}
function statePill(ctx, T, item) {
  if (item.state === 'confirmed') {
    const jobs = item.jobs || [];
    if (jobs.some((j) => j.state === 'failed' || j.state === 'uncertain' || j.state === 'cancelled' || j.state === 'quarantined')) return ctx.ui.pill(jobs.map((j) => j.label).join(' / '), { tone: 'danger', dot: true });
    if (jobs.length && jobs.every((j) => j.state === 'done')) return ctx.ui.pill(T('result_done'), { tone: 'ok', dot: true });
    return ctx.ui.pill(T('result_wait'), { tone: 'accent', dot: true });
  }
  const tone = { pending: 'warn', expired: 'outline', cancelled: 'outline' }[item.state] || 'outline';
  return ctx.ui.pill(T('state_' + item.state), { tone });
}

// ------------------------------------------------- one member (drawer) ---
/**
 * The member's card in a drawer: who, status, warnings, points, the actions
 * that apply (each proposed, confirmed in a dialog, followed until done),
 * and their latest records. onChange: something was done.
 */
function openMember(ctx, id, opts = {}) {
  const { ui, el } = ctx;
  const T = tr(ctx);
  const body = el('div', { class: 'mb-drawer' }, ui.skeleton({ kind: 'text', count: 4 }));
  let closed = false;
  const reloadBtn = ui.button({ label: T('refresh'), icon: 'refresh', kind: 'secondary', onClick: () => load() });
  const sheet = ui.drawer({ title: T('member_title'), body, footer: [reloadBtn], onClose: () => { closed = true; if (opts.onChange && changed) opts.onChange(); } });
  let changed = false;
  let card = null;
  // The latest action's result stays shown while the card is drawn again.
  const resultBox = el('div', { class: 'mb-result', hidden: true });
  async function load() {
    try {
      card = await ui.busy(reloadBtn, ctx.api.get(base(ctx) + '/members/' + encodeURIComponent(id), { quiet: true }));
    } catch (error) {
      if (closed) return;
      body.textContent = '';
      body.append(ui.empty({ icon: 'alert-circle', title: ctx.t('load_failed'), text: error.message, action: { label: ctx.t('retry'), icon: 'refresh', onClick: load } }));
      return;
    }
    if (closed) return;
    draw();
  }
  function draw() {
    body.textContent = '';
    sheet.setTitle(card.name || String(card.id));
    sheet.setDescription(card.username ? '@' + card.username : '');
    const head = el('div', { class: 'mb-head' },
      ui.avatar(card.name, card.id, 'lg'),
      el('div', { class: 'mb-head-text' },
        el('div', { class: 'mb-head-line' }, ui.pill(card.status_label || card.status, { tone: statusTone(card.status), dot: true }), card.self ? ui.pill(T('you'), { tone: 'outline' }) : null),
        el('div', { class: 'mb-id' }, el('code', { class: 'num', text: String(card.id) }), ui.iconButton({ icon: 'copy', label: T('copy_id'), size: 'sm', onClick: () => ui.copy(String(card.id)) }))));
    const w = card.warnings || {};
    const p = card.points || {};
    const facts = el('div', { class: 'mb-facts' },
      factTile(ctx, 'warning', T('facts_warnings'), (w.count || 0) + ' / ' + (w.limit || '–'), w.expire_days > 0 ? T('warn_days', { n: w.expire_days }) : T('warn_forever'), w.count > 0 ? 'warn' : null),
      factTile(ctx, 'coins', T('facts_points'), p.enabled ? ui.fmt.number(p.balance) : T('points_off'), p.enabled ? null : ''));
    body.append(head, facts, actionsSection(), warningsSection(), pointsSection(), recordsSection());
  }
  function actionsSection() {
    const box = el('div', { class: 'mb-section' }, el('h3', { class: 'mb-section-title', text: T('sec_actions') }));
    if (!card.actions || !card.actions.length) {
      box.append(ui.callout({ tone: 'info', text: card.notice }), resultBox);
      return box;
    }
    const chooser = el('div', { class: 'mb-chooser', hidden: true });
    const grid = el('div', { class: 'mb-actions' });
    for (const kind of card.actions) {
      const danger = kind === 'ban' || kind === 'kick';
      const b = ui.button({ label: T('act_' + kind), icon: ACTION_ICONS[kind], kind: 'secondary', className: danger ? 'mb-danger' : '', onClick: () => {
        if ((card.timed || []).includes(kind)) choose(kind, b);
        else run(kind, 0, b);
      } });
      grid.append(b);
    }
    box.append(grid, chooser, el('p', { class: 'mb-note', text: card.notice }), resultBox);
    function choose(kind, anchor) {
      chooser.textContent = '';
      chooser.hidden = false;
      const picks = el('div', { class: 'chips mb-chips' });
      for (const seconds of DURATIONS) picks.append(el('button', { type: 'button', class: 'chip', text: ui.fmt.duration(seconds), on: { click: (e) => run(kind, seconds, e.currentTarget) } }));
      if (kind === 'ban') picks.append(el('button', { type: 'button', class: 'chip', text: T('permanent'), on: { click: (e) => run(kind, 0, e.currentTarget) } }));
      const custom = ui.duration({ value: 3600, min: MIN_SECONDS, max: MAX_SECONDS, units: ['m', 'h', 'd'], onInvalid: (message) => { error.textContent = message || ''; error.hidden = !message; } });
      const error = el('p', { class: 'field-error', role: 'alert', hidden: true });
      const go = ui.button({ label: T('next'), kind: 'primary', size: 'sm', iconRight: 'arrow-right', onClick: () => {
        const seconds = custom.get();
        if (!(seconds >= MIN_SECONDS && seconds <= MAX_SECONDS)) { error.textContent = T('custom_range'); error.hidden = false; return; }
        run(kind, seconds, go);
      } });
      chooser.append(
        el('div', { class: 'mb-chooser-head' }, el('strong', { text: T(kind === 'ban' ? 'how_long_ban' : 'how_long_mute') }), ui.button({ label: T('back'), kind: 'ghost', size: 'sm', onClick: () => { chooser.hidden = true; anchor.focus(); } })),
        picks,
        el('div', { class: 'mb-custom' }, el('span', { class: 'mb-custom-label', text: T('custom') }), custom.el, go),
        error);
      const first = picks.querySelector('button');
      if (first) first.focus({ preventScroll: true });
    }
    async function run(kind, seconds, anchor) {
      let item;
      try {
        item = await ui.busy(anchor, ctx.api.post(base(ctx) + '/members/' + encodeURIComponent(card.id) + '/action', { kind, seconds, request: ui.requestId() }));
      } catch (_) { return; }
      const name = card.name || String(card.id);
      const long = durationText(ctx, T, kind, seconds);
      const text = [T('confirm_lede', { name, id: card.id }), long ? T('confirm_long', { duration: long }) : '', item.hint || '', T('confirm_tail')].filter(Boolean).join(' ');
      const yes = await ui.confirm({ title: T('confirm_title', { action: T('act_' + kind), name }), text, confirm: T('confirm_go'), tone: kind === 'ban' || kind === 'kick' ? 'danger' : 'primary' });
      if (!yes) {
        ctx.api.post(base(ctx) + '/member-actions/' + encodeURIComponent(item.id), { cancel: true }, { quiet: true }).catch(() => {});
        ui.toast(T('cancelled'));
        return;
      }
      let decided;
      try { decided = await ctx.api.post(base(ctx) + '/member-actions/' + encodeURIComponent(item.id), { cancel: false }); } catch (_) { return; }
      changed = true;
      chooser.hidden = true;
      resultBox.hidden = false;
      await follow(ctx, T, decided, resultBox, () => closed);
      if (!closed) load();
    }
    return box;
  }
  function warningsSection() {
    const w = card.warnings || {};
    const box = el('div', { class: 'mb-section' }, el('h3', { class: 'mb-section-title', text: T('sec_warnings') }));
    const row = el('div', { class: 'mb-row' }, el('span', { class: 'mb-row-text', text: T('warn_count_now', { count: w.count || 0, limit: w.limit || '–' }) }));
    const buttons = el('div', { class: 'mb-row-actions' });
    if (w.count > 0) {
      const revoke = ui.button({ label: T('revoke_one'), icon: 'arrow-left', kind: 'secondary', size: 'sm', onClick: async () => {
        if (await revokeOne(ctx, T, card.id, card.name, revoke)) { changed = true; load(); }
      } });
      buttons.append(revoke);
    }
    buttons.append(ui.button({ label: T('see_warnings'), kind: 'ghost', size: 'sm', onClick: () => openWarnings(ctx, card.id, { onChange: () => { changed = true; load(); } }) }));
    row.append(buttons);
    box.append(row);
    return box;
  }
  function pointsSection() {
    const p = card.points || {};
    const box = el('div', { class: 'mb-section' }, el('h3', { class: 'mb-section-title', text: T('sec_points') }));
    if (!p.enabled) {
      box.append(el('div', { class: 'mb-row' }, el('span', { class: 'mb-row-text muted', text: T('points_off') }),
        el('div', { class: 'mb-row-actions' }, ui.button({ label: T('points_open_settings'), kind: 'ghost', size: 'sm', href: ctx.href('points') }))));
      return box;
    }
    const picks = el('div', { class: 'chips mb-chips' });
    for (const n of POINT_STEPS) picks.append(el('button', { type: 'button', class: 'chip num', text: (n > 0 ? '+' : '') + n, on: { click: (e) => adjust(n, e.currentTarget) } }));
    const custom = ui.text({ placeholder: '+25 / -10', width: '120px' });
    custom.input.setAttribute('inputmode', 'numeric');
    const go = ui.button({ label: T('next'), kind: 'secondary', size: 'sm', onClick: () => {
      const n = Number(String(custom.get()).replace(/[\s,+]/g, '') || 'x');
      if (!Number.isInteger(n) || n === 0 || Math.abs(n) > 1e9) { ui.toast(T('points_bad'), { tone: 'warn' }); return; }
      adjust(n, go);
    } });
    custom.input.addEventListener('keydown', (e) => { if (e.key === 'Enter' && !e.isComposing) { e.preventDefault(); go.click(); } });
    box.append(el('div', { class: 'mb-row' }, el('span', { class: 'mb-row-text', text: T('points_adjust') }),
      el('div', { class: 'mb-row-actions' }, ui.button({ label: T('points_ledger'), kind: 'ghost', size: 'sm', href: ctx.href('points-ledger') }))),
      picks, el('div', { class: 'mb-custom' }, el('span', { class: 'mb-custom-label', text: T('points_custom') }), custom.el, go));
    async function adjust(n, anchor) {
      const engage = base(ctx) + '/engage/points';
      let proposal;
      try {
        proposal = await ui.busy(anchor, ctx.api.post(engage + '/propose', { user: card.id, delta: n, request: ui.requestId() }));
      } catch (_) { return; }
      const item = (proposal && proposal.adjustment) || {};
      const name = card.name || String(card.id);
      const yes = await ui.confirm({
        title: T('points_confirm_title', { sign: n > 0 ? '+' : '−', n: ui.fmt.number(Math.abs(n)), name }),
        text: T('points_confirm_text', { balance: ui.fmt.number(item.before ?? p.balance) }),
        confirm: T('confirm_go'),
      });
      const path = engage + '/adjustments/' + encodeURIComponent(item.id);
      if (!yes) { ctx.api.post(path, { cancel: true }, { quiet: true }).catch(() => {}); ui.toast(T('cancelled')); return; }
      try {
        const done = await ctx.api.post(path, { cancel: false });
        const result = done && done.adjustment ? done.adjustment.result : null;
        ui.toast(T('points_done', { result: ui.fmt.number(result) }), { tone: 'ok' });
        changed = true;
        load();
      } catch (_) { /* the toast said why */ }
    }
    return box;
  }
  function recordsSection() {
    const box = el('div', { class: 'mb-section' }, el('h3', { class: 'mb-section-title', text: T('sec_records') }));
    const rows = card.records || [];
    if (!rows.length) { box.append(el('p', { class: 'mb-note', text: T('no_records') })); return box; }
    const list = el('ul', { class: 'mb-records' });
    for (const row of rows) {
      const on = row.target && row.target.id === card.id;
      list.append(el('li', {},
        el('time', { class: 'num', text: ui.fmt.time(row.at), title: ui.fmt.date(row.at) }),
        actionPill(ctx, T, row.action, row.seconds),
        el('span', { class: 'mb-records-who', text: on ? (row.automatic || !row.actor ? sourceLabel(T, row.source) : nameOf(row.actor)) : '→ ' + nameOf(row.target) }),
        el('span', { class: 'mb-records-src muted', text: sourceLabel(T, row.source) })));
    }
    box.append(list);
    if (card.records_total > rows.length || rows.length) {
      box.append(ui.button({ label: T('see_all_records'), kind: 'link', href: ctx.href('modlog') + '?member=' + encodeURIComponent(card.id), onClick: () => sheet.close() }));
    }
    return box;
  }
  load();
  return sheet;
}
function factTile(ctx, glyph, label, value, sub, tone) {
  const { el, icon } = ctx;
  return el('div', { class: 'mb-fact' + (tone ? ' is-' + tone : '') },
    el('span', { class: 'mb-fact-label' }, icon(glyph, 'icon-sm'), label),
    el('span', { class: 'mb-fact-value num', text: String(value) }),
    sub ? el('span', { class: 'mb-fact-sub', text: sub }) : null);
}
/**
 * Follow a confirmed action's jobs until they settle (or a minute passes),
 * drawing their states into `box`.
 */
async function follow(ctx, T, item, box, gone) {
  const { el, ui } = ctx;
  const draw = (current) => {
    box.textContent = '';
    const list = el('ul', { class: 'mb-jobs' });
    for (const job of current.jobs || []) {
      const tone = job.state === 'done' ? 'ok' : SETTLED.has(job.state) ? 'danger' : 'accent';
      list.append(el('li', {}, el('span', { text: job.step_label }), ui.pill(job.label, { tone, dot: true })));
    }
    const failed = (current.jobs || []).some((j) => SETTLED.has(j.state) && j.state !== 'done');
    const done = current.settled && !failed && (current.jobs || []).length > 0;
    box.append(el('div', { class: 'mb-result-head' }, el('strong', { text: T('result_title') }), el('span', { class: 'muted', text: current.state_label })), list);
    if (current.uncertain_hint) box.append(ui.callout({ tone: 'warn', text: current.uncertain_hint }));
    else if (done) box.append(el('p', { class: 'mb-note is-ok', text: T('result_done') }));
    else if (failed) box.append(el('p', { class: 'mb-note is-danger', text: T('result_failed') }));
  };
  draw(item);
  let current = item;
  const started = Date.now();
  while (!current.settled && !gone() && Date.now() - started < 60000) {
    await sleep(1500);
    if (gone()) return current;
    try { current = await ctx.api.get(base(ctx) + '/member-actions/' + encodeURIComponent(current.id), { quiet: true }); } catch (_) { break; }
    draw(current);
  }
  if (!current.settled && !gone()) box.append(el('p', { class: 'mb-note', text: T('result_slow') }));
  return current;
}
/** One of the person's actions: confirm or cancel a pending one, else its result. */
function openAction(ctx, item, done) {
  const { ui, el } = ctx;
  const T = tr(ctx);
  const body = el('div', { class: 'mb-drawer' });
  let closed = false;
  const sheet = ui.drawer({ title: T('action_title'), body, onClose: () => { closed = true; if (done) done(); } });
  function draw(current) {
    body.textContent = '';
    sheet.setDescription([current.kind_label, durationText(ctx, T, current.kind, current.seconds)].filter(Boolean).join(' · '));
    body.append(el('div', { class: 'mb-head' }, personCell(ctx, { id: current.target, name: current.target_label }, String(current.target))),
      el('dl', { class: 'mb-dl' },
        el('dt', { text: T('col_time') }), el('dd', { class: 'num', text: ui.fmt.date(current.created_at) }),
        el('dt', { text: T('col_state') }), el('dd', {}, statePill(ctx, T, current)),
        el('dt', { text: T('col_action') }), el('dd', { text: [current.kind_label, durationText(ctx, T, current.kind, current.seconds)].filter(Boolean).join(' · ') })),
      el('p', { class: 'mb-note', text: current.state_label }),
      current.hint ? el('p', { class: 'mb-note', text: current.hint }) : null);
    const result = el('div', { class: 'mb-result' });
    if (current.state === 'pending') {
      const yes = ui.button({ label: T('confirm_now'), kind: 'primary', icon: 'check', onClick: () => decide(false, yes) });
      const no = ui.button({ label: T('cancel_now'), kind: 'secondary', icon: 'x', onClick: () => decide(true, no) });
      body.append(el('div', { class: 'mb-row-actions is-start' }, yes, no));
    } else if (current.state === 'confirmed') {
      body.append(result);
      follow(ctx, T, current, result, () => closed);
    }
    body.append(ui.button({ label: T('target_back'), kind: 'link', onClick: () => { sheet.close(); openMember(ctx, current.target); } }));
  }
  async function decide(cancel, anchor) {
    try {
      const next = await ui.busy(anchor, ctx.api.post(base(ctx) + '/member-actions/' + encodeURIComponent(item.id), { cancel }));
      if (!closed) draw(next);
    } catch (_) { /* the toast said why */ }
  }
  draw(item);
  return sheet;
}
/** 撤銷一次, after asking; whether one was taken back. */
async function revokeOne(ctx, T, user, name, anchor) {
  const { ui } = ctx;
  const yes = await ui.confirm({ title: T('revoke_title', { name: name || user }), text: T('revoke_text'), confirm: T('revoke_one') });
  if (!yes) return false;
  try {
    const result = await ui.busy(anchor, ctx.api.post(base(ctx) + '/warnings/' + encodeURIComponent(user) + '/revoke', { request: ui.requestId() }));
    if (result.revoked) ui.toast(T('revoked', { count: result.count, limit: result.limit }), { tone: 'ok' });
    else ui.toast(T('nothing_revoked'));
    return !!result.revoked;
  } catch (_) { return false; }
}

// ------------------------------------------------------------ 處置紀錄 ---
async function renderModlog(ctx) {
  const { ui, el } = ctx;
  const T = tr(ctx);
  ctx.setDescription(T('modlog_desc'));
  if (channelPage(ctx, T)) return;
  const filter = { member: ctx.query.get('member') || '', actions: [], sources: '', range: 'all' };
  const memberInput = ui.text({
    value: filter.member, placeholder: T('filter_member'), icon: 'search', clearable: true, type: 'search',
    onChange: (value) => { filter.member = (value || '').trim(); setQuery({ member: filter.member || null }); build(); },
  });
  const range = ui.segmented({
    options: ['day', 'week', 'month', 'all'].map((value) => ({ value, label: T('range_' + value) })),
    value: filter.range, label: T('col_time'),
    onChange: (value) => { filter.range = value; build(); },
  });
  const sources = ui.select({
    options: [
      { value: '', label: T('filter_any_source') },
      { value: 'people', label: T('src_people') },
      { value: 'rules', label: T('src_rules') },
      ...PEOPLE_SOURCES.map((s) => ({ value: s, label: sourceLabel(T, s), group: T('src_people') })),
      ...RULE_SOURCES.map((s) => ({ value: s, label: sourceLabel(T, s), group: T('src_rules') })),
    ],
    value: '', label: T('col_source'), searchable: false,
    onChange: (value) => { filter.sources = value; build(); },
  });
  const chips = el('div', { class: 'chips mb-action-chips', role: 'group', 'aria-label': T('col_action') });
  const chipFor = new Map();
  for (const action of LOG_ACTIONS) {
    const chip = el('button', { type: 'button', class: 'chip', 'aria-pressed': 'false', text: actionLabel(T, action) });
    chip.addEventListener('click', () => {
      const on = !filter.actions.includes(action);
      filter.actions = on ? filter.actions.concat(action) : filter.actions.filter((a) => a !== action);
      chip.setAttribute('aria-pressed', String(on));
      build();
    });
    chipFor.set(action, chip);
    chips.append(chip);
  }
  const exportBtn = ui.button({ label: T('export_csv'), icon: 'download', kind: 'secondary', onClick: () => exportCsv() });
  ctx.header.actions.append(exportBtn);
  const memberNote = el('div', { class: 'mb-filter-note' });
  const filters = el('div', { class: 'mb-filters' },
    el('div', { class: 'mb-filters-row' }, memberInput.el, range.el, sources.el),
    chips, memberNote);
  const holder = el('div');
  ctx.mount.append(filters, holder);

  function query(page, size) {
    const params = new URLSearchParams({ page: String(page), size: String(size) });
    if (filter.member) params.set('member', filter.member);
    if (filter.actions.length) params.set('actions', filter.actions.join(','));
    const list = filter.sources === 'people' ? PEOPLE_SOURCES : filter.sources === 'rules' ? RULE_SOURCES : filter.sources ? [filter.sources] : [];
    if (list.length) params.set('sources', list.join(','));
    const span = { day: 86400, week: 7 * 86400, month: 30 * 86400 }[filter.range];
    if (span) params.set('since', String(Math.floor(Date.now() / 1000) - span));
    return base(ctx) + '/modlog?' + params;
  }
  function drawMember(member) {
    memberNote.textContent = '';
    if (!member) return;
    memberNote.append(ui.pill(T('by_member', { name: member.name || member.id }), { tone: 'accent', icon: 'user' }),
      ui.button({ label: T('filter_clear'), kind: 'link', size: 'sm', onClick: () => { filter.member = ''; memberInput.set(''); setQuery({ member: null }); build(); } }));
  }
  let table = null;
  function build() {
    holder.textContent = '';
    table = ui.table({
      columns: [
        { key: 'at', label: T('col_time'), render: (row) => el('time', { class: 'num', text: ui.fmt.date(row.at), title: ui.fmt.relative(row.at) }) },
        { key: 'actor', label: T('col_by'), render: (row) => actorCell(ctx, T, row) },
        { key: 'action', label: T('col_action'), render: (row) => actionPill(ctx, T, row.action, row.seconds) },
        { key: 'target', label: T('col_target'), render: (row) => personCell(ctx, row.target, String(row.target.id)) },
        { key: 'source', label: T('col_source'), render: (row) => el('span', { class: 'mb-source' + (row.source === 'web' ? ' is-web' : ''), text: sourceLabel(T, row.source) }) },
      ],
      pageSize: 20,
      rowKey: (row) => row.at + ':' + row.action + ':' + row.target.id + ':' + (row.actor ? row.actor.id : 0),
      async load({ page }) {
        try {
          const data = await ctx.api.get(query(page, 20), { quiet: true });
          drawMember(data.member);
          return { rows: data.rows || [], total: data.total || 0 };
        } catch (error) {
          drawMember(null);
          if (error && error.message) memberNote.append(ui.callout({ tone: 'warn', text: error.message }));
          throw error;
        }
      },
      empty: { icon: 'list', title: T('modlog_empty_title'), text: T('modlog_empty_text') },
      onRowClick: (row) => openMember(ctx, row.target.id, { onChange: () => table.reload() }),
    });
    holder.append(table.el);
  }
  async function exportCsv() {
    const rows = [];
    exportBtn.disabled = true;
    try {
      for (let page = 0; page < 20; page += 1) {
        const data = await ctx.api.get(query(page, 100), { quiet: true });
        rows.push(...(data.rows || []));
        if ((page + 1) * 100 >= (data.total || 0)) break;
      }
    } catch (error) {
      ui.toast(error.message || ctx.t('err_failed'), { tone: 'error' });
      exportBtn.disabled = false;
      return;
    }
    exportBtn.disabled = false;
    const cell = (v) => { const s = String(v ?? ''); return /[",\n]/.test(s) ? '"' + s.replace(/"/g, '""') + '"' : s; };
    const lines = [[T('col_time'), T('col_by'), T('col_action'), 'seconds', T('col_target'), 'target_id', T('col_source')].map(cell).join(',')];
    for (const row of rows) {
      lines.push([
        ui.fmt.date(row.at),
        row.automatic || !row.actor ? sourceLabel(T, row.source) : nameOf(row.actor) + ' (' + row.actor.id + ')',
        actionLabel(T, row.action), row.seconds || 0, nameOf(row.target), row.target.id, sourceLabel(T, row.source),
      ].map(cell).join(','));
    }
    const blob = new Blob(['﻿' + lines.join('\n')], { type: 'text/csv;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = el('a', { href: url, download: 'modlog-' + ctx.chat + '.csv', hidden: true });
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    ui.toast(T('exported', { n: rows.length }), { tone: 'ok' });
  }
  build();
}

// ------------------------------------------------------------ 警告紀錄 ---
async function renderWarnings(ctx) {
  const { ui, el } = ctx;
  const T = tr(ctx);
  ctx.setDescription(T('warnings_desc'));
  if (channelPage(ctx, T)) return;
  const summary = el('div', { class: 'mb-summary' });
  const holder = el('div');
  ctx.mount.append(summary, holder);
  let info = null;
  const table = ui.table({
    columns: [
      { key: 'user', label: T('col_member'), render: (row) => personCell(ctx, row.user, String(row.user.id)) },
      { key: 'count', label: T('col_count'), render: (row) => countBar(ctx, row.count, info ? info.limit : row.count) },
      { key: 'latest', label: T('col_latest'), render: (row) => el('time', { class: 'num muted', text: ui.fmt.relative(row.latest), title: ui.fmt.date(row.latest) }) },
    ],
    pageSize: 20,
    rowKey: (row) => row.user.id,
    async load({ page }) {
      const data = await ctx.api.get(base(ctx) + '/warnings?page=' + page);
      info = data;
      drawSummary(data);
      return { rows: data.rows || [], total: data.total || 0 };
    },
    empty: { icon: 'warning', title: T('warnings_empty_title'), text: T('warnings_empty_text') },
    onRowClick: (row) => openWarnings(ctx, row.user.id, { onChange: () => table.reload() }),
  });
  holder.append(table.el);
  function drawSummary(data) {
    summary.textContent = '';
    summary.append(el('div', { class: 'mb-facts is-wide' },
      factTile(ctx, 'warning', T('warn_limit'), String(data.limit), T('warn_limit_text', { n: data.limit })),
      factTile(ctx, 'clock', T('warn_life'), data.expire_days > 0 ? T('warn_life_days', { n: data.expire_days }) : T('warn_forever')),
      factTile(ctx, 'shield', T('warn_reply'), data.enabled ? T('on') : T('off'), null, data.enabled ? 'ok' : null)),
    el('div', { class: 'mb-summary-actions' }, ui.button({ label: T('warn_rules'), icon: 'sliders', kind: 'ghost', size: 'sm', href: ctx.href('spam') })));
  }
  const opened = Number(ctx.query.get('member'));
  if (opened > 0) openWarnings(ctx, opened, { onChange: () => table.reload() });
}
function countBar(ctx, count, limit) {
  const { el } = ctx;
  const bar = el('span', { class: 'mb-bar' }, el('span', { class: 'mb-bar-fill' }));
  const ratio = limit > 0 ? Math.min(1, count / limit) : 0;
  bar.firstChild.style.width = Math.round(ratio * 100) + '%';
  if (ratio >= 1) bar.classList.add('is-full');
  return el('span', { class: 'mb-count' }, el('span', { class: 'num', text: count + ' / ' + (limit || '–') }), bar);
}
/** One member's warnings in a drawer, with 撤銷一次. */
function openWarnings(ctx, user, opts = {}) {
  const { ui, el } = ctx;
  const T = tr(ctx);
  const body = el('div', { class: 'mb-drawer' }, ui.skeleton({ kind: 'text', count: 4 }));
  let closed = false;
  let changed = false;
  const sheet = ui.drawer({ title: T('warn_detail_title'), body, onClose: () => { closed = true; if (changed && opts.onChange) opts.onChange(); } });
  async function load() {
    let data;
    try { data = await ctx.api.get(base(ctx) + '/warnings/' + encodeURIComponent(user), { quiet: true }); } catch (error) {
      if (closed) return;
      body.textContent = '';
      body.append(ui.empty({ icon: 'alert-circle', title: ctx.t('load_failed'), text: error.message, action: { label: ctx.t('retry'), icon: 'refresh', onClick: load } }));
      return;
    }
    if (closed) return;
    body.textContent = '';
    sheet.setTitle(nameOf(data.user));
    sheet.setDescription(T('warn_count_now', { count: data.count, limit: data.limit }));
    const head = el('div', { class: 'mb-head' }, personCell(ctx, data.user, String(data.user.id)), countBar(ctx, data.count, data.limit));
    const actions = el('div', { class: 'mb-row-actions is-start' });
    if (data.count > 0) {
      const revoke = ui.button({ label: T('revoke_one'), icon: 'arrow-left', kind: 'secondary', onClick: async () => {
        if (await revokeOne(ctx, T, data.user.id, nameOf(data.user), revoke)) { changed = true; load(); }
      } });
      actions.append(revoke);
    }
    actions.append(ui.button({ label: T('open_member'), kind: 'ghost', icon: 'user', onClick: () => openMember(ctx, data.user.id, { onChange: () => { changed = true; load(); } }) }));
    const list = el('ul', { class: 'mb-records' });
    for (const event of data.events || []) {
      list.append(el('li', { class: event.counts ? '' : 'is-lapsed' },
        el('time', { class: 'num', text: ui.fmt.time(event.at), title: ui.fmt.date(event.at) }),
        ui.pill(event.counts ? T('counted') : T('lapsed'), { tone: event.counts ? 'warn' : 'outline' }),
        el('span', { class: 'mb-records-who', text: event.actor ? nameOf(event.actor) : T('by_rule') }),
        el('span', { class: 'mb-records-src muted', text: sourceLabel(T, event.source) + (event.weight > 1 ? ' ×' + event.weight : '') })));
    }
    body.append(head, actions, list.children.length ? list : el('p', { class: 'mb-note', text: T('events_empty') }));
  }
  load();
  return sheet;
}
