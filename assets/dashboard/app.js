// 網頁後台 (1.1 補五十五, 10-21): the dashboard's frame and design system.
// Native forms in place of the chat mirror: a top bar, a sidebar of the
// chosen group's pages (from /layout.json), and a content column where each
// page is drawn by a page module (/pages/<module>.js), imported on demand.
// Every write goes to an endpoint that calls the bot's own functions, so
// permissions and checks are those of Telegram; nothing here decides them.
//
// Page modules: `export default { pages: { "<page>": { render(ctx) } } }`.
// `ctx` carries chat, group, api, ui, t, pick, lang, route, el, icon, mount
// and the header hooks (see `makeContext`). The components are exported as
// `ui` below; each returns `{ el, get, set, … }` or a DOM node, as noted.

const TEXTS = {
  'zh-TW': {
    title: '網頁後台', login_title: '用 Telegram 登入', login_lede: '登入後，就能在這裡管理你在 Telegram 能管理的群組。',
    step1: '在 Telegram 打開機器人的私聊', step2: '傳送', step3: '按機器人回覆的「打開網頁後台」',
    link_note: '登入連結 10 分鐘內有效、只能用一次。網頁上能做的事，權限和你在 Telegram 裡完全相同。',
    widget_or: '或直接用 Telegram 帳號登入', signing_in: '正在登入…', open_bot: '在 Telegram 打開 {bot}',
    expired: '這個登入連結已失效（過期或已用過）。請在 Telegram 重新傳送 /web。', signed_out: '登入已結束，請重新登入。',
    copy: '複製', copied: '已複製。', open_menu: '打開選單', close: '關閉', sidebar: '側邊選單', pins: '釘選',
    group_menu: '群組功能', account: '我的帳號', my_account: '我的帳號', jump: '跳到…', jump_label: '搜尋頁面與群組',
    notifications: '通知', language: '語言', lang_follow: '跟隨我在 Telegram 的語言', theme: '外觀', theme_system: '跟隨系統', theme_light: '淺色', theme_dark: '深色',
    prefs: '語言與時區', logout: '登出', logout_all: '登出所有裝置',
    logout_all_title: '登出所有裝置？', logout_all_text: '手機、電腦上所有的網頁後台登入都會結束，要重新在 Telegram 傳送 /web 登入。',
    pins_title: '釘選', pins_hint: '按頁面標題旁的圖釘，常用的頁面會釘在這裡。', pin_add: '釘選這一頁', pin_remove: '取消釘選',
    pins_full: '最多釘選 {n} 個頁面，先移除一個再加入。', pinned: '已釘選。', unpinned: '已取消釘選。',
    pin_need_group: '先選一個群組。', pin_unavailable: '這個頁面不適用於目前的群組或頻道。',
    choose_group: '選擇群組', choose_group_hint: '先選一個群組，它的功能選單會出現在這裡。', all_groups: '所有群組',
    search_groups: '搜尋群組或頻道…', section_groups: '群組', section_channels: '頻道', no_match: '沒有符合的項目。',
    members_n: '{n} 位成員', kind_group: '群組', kind_supergroup: '超級群組', kind_channel: '頻道', not_bound: '未啟用', current: '目前',
    page_soon_title: '這一頁還在準備中', page_soon_text: '網頁版很快就會有這一頁；現在可以先在 Telegram 裡設定。',
    page_missing_title: '找不到這一頁', page_missing_text: '網址可能打錯了，或這一頁已經移除。',
    back_overview: '回到數據看板', go_groups: '回到我的群組',
    forbidden_title: '無法管理這個群組', forbidden_text: '你在這個群組沒有管理權，或機器人已不在群裡。',
    load_failed: '沒有載入成功', retry: '重試', reload: '重新載入',
    err_network: '連線中斷，請檢查網路後再試。', err_invalid: '內容不正確，請檢查後再試。', err_forbidden: '你沒有權限做這件事。',
    err_stale: '資料已在別處更新，請重新載入後再改。', err_busy: '操作太快了，請稍等一下。', err_upstream: 'Telegram 暫時沒有回應，請稍後再試。',
    err_origin: '請從網頁後台本身操作。', err_signed_out: '登入已結束，請重新登入。', err_failed: '沒有完成，請稍後再試。',
    err_missing: '找不到這個項目。', err_too_large: '檔案太大（上限 20 MB）。',
    saved: '已儲存', saving: '儲存中…', save: '儲存', revert: '還原', cancel: '取消', confirm: '確定', done: '完成',
    delete: '刪除', remove: '移除', edit: '編輯', add: '新增', ok: '好', choose: '請選擇', search: '搜尋…',
    on: '開啟', off: '關閉', state_on: '已開啟', state_off: '已關閉', range: '請輸入 {min}～{max} 之間的數字。', range_time: '請輸入 {min}～{max} 之間的時間。', clock_bad: '請輸入 00:00～23:59 的時間，例如 23:30。', not_number: '請輸入數字。',
    palette_ph: '搜尋頁面或群組…', palette_pages: '這個群組', palette_groups: '群組與頻道', palette_nav: '選擇', palette_open: '打開', palette_close: '關閉',
    notes_title: '通知', notes_desc: '機器人私訊你的訊息也會出現在這裡。', notes_empty_title: '還沒有通知',
    notes_empty_text: '機器人在 Telegram 私訊你的訊息（例如預覽、測試結果）會出現在這裡。', notes_more: '展開全文',
    just_now: '剛剛', minutes_ago: '{n} 分鐘前', hours_ago: '{n} 小時前', days_ago: '{n} 天前',
    dur_s: '{n} 秒', dur_m: '{n} 分鐘', dur_h: '{n} 小時', dur_d: '{n} 天', unit_s: '秒', unit_m: '分鐘', unit_h: '小時', unit_d: '天',
    table_selected: '已選 {n} 項', table_clear: '取消選取', table_range: '第 {from}–{to} 筆，共 {total} 筆', table_empty: '沒有資料',
    prev_page: '上一頁', next_page: '下一頁', select_all: '全選', select_row: '選取這一列',
    lines_ph: '輸入後按 Enter；可以整段貼上，一行一項', lines_count: '共 {n} 項', lines_clear: '清空', lines_text_mode: '以文字編輯',
    lines_tag_mode: '以標籤檢視', lines_clear_title: '清空整份清單？', lines_clear_text: '按「儲存」之前都還能還原。',
    rt_bold: '粗體', rt_italic: '斜體', rt_underline: '底線', rt_strike: '刪除線', rt_code: '等寬', rt_spoiler: '隱藏',
    rt_link: '連結', rt_quote: '引用', rt_clear: '清除格式', rt_vars: '插入變數', rt_link_title: '加入連結', rt_link_label: '網址',
    rt_link_bad: '只接受 http、https 或 tg 開頭的網址。', rt_ph: '輸入文字…', rt_select_first: '先選取要加格式的文字。', rt_over: '超過上限 {n} 字',
    media_drop: '上傳圖片、影片或檔案', media_drop_hint: '拖放到這裡，或按一下選擇檔案；上限 20 MB。', media_replace: '更換', media_remove: '移除',
    media_uploading: '上傳中…', media_as_file: '以檔案傳送（不壓縮）', media_set: '已設定', media_new: '尚未儲存',
    media_remove_title: '移除媒體？', media_remove_text: '移除後要按「儲存」才會生效。', media_kind_bad: '這裡不能用這種檔案。',
    kind_photo: '圖片', kind_video: '影片', kind_animation: '動圖', kind_document: '檔案', kind_audio: '音訊', kind_voice: '語音', kind_sticker: '貼圖', kind_text: '文字', kind_video_note: '圓形影片', kind_album: '相簿', kind_other: '其他訊息',
    kb_add_row: '新增一列', kb_add: '加一顆按鈕', kb_hint: '拖動按鈕可以換位置或換列；點一下編輯文字和網址。', kb_hint_touch: '點一下按鈕，可以編輯文字、網址或移動位置。', kb_text: '按鈕文字', kb_url: '網址', kb_color: '顏色', kb_color_default: '預設', kb_color_success: '綠', kb_color_primary: '藍', kb_color_danger: '紅', kb_color_none: '無色', kb_color_default_hint: '跟其他按鈕一樣（全部按鈕顏色或逐顆設定）',
    kb_text_ph: '例如：官方頻道', kb_url_ph: 'https://…', kb_need_text: '請填按鈕文字。', kb_bad_url: '網址要以 https://、http:// 或 tg:// 開頭。',
    kb_row_full: '一列最多 {n} 顆按鈕。', kb_empty: '還沒有按鈕。', kb_new: '新按鈕', kb_move_left: '往左', kb_move_right: '往右',
    kb_move_up: '移到上一列', kb_move_down: '移到下一列', kb_invalid: '有按鈕缺少文字或網址不正確。',
    msg_text: '文字', msg_media: '媒體', msg_buttons: '按鈕', msg_preview: '預覽', msg_preview_empty: '內容會顯示在這裡。',
    msg_caption_limit: '配圖片或影片時，文字最多 {n} 字。', sample_name: '小明', sample_group: '我的群組',
    ov_desc: '今天群組的動態、機器人權限，以及各功能的開關狀態。', ov_desc_channel: '頻道的動態、機器人權限，以及各功能的開關狀態。',
    ov_joined: '今日進群', ov_left: '今日退群', ov_messages: '今日發言', ov_actions: '今日處置', ov_yesterday: '昨日 {n}',
    ov_modules: '功能開關', ov_modules_desc: '點一項直接打開它的設定。', ov_rights: '機器人權限', ov_rights_desc: '缺少的權限會讓相關功能無法運作。',
    ov_recent: '最近處置', ov_recent_empty: '最近沒有處置紀錄。',
    right_admin: '管理員', right_admin_help: '機器人要是群組管理員，才能替你管理。', right_delete: '刪除訊息',
    right_delete_help: '反垃圾、違禁詞、自動刪除需要。', right_restrict: '限制成員', right_restrict_help: '入群驗證、禁言、夜間禁言、閃退屏蔽需要。',
    right_pin: '置頂訊息', right_pin_help: '置頂公告、抽獎需要。', right_invite: '邀請成員', right_invite_help: '邀請連結需要。',
    ov_unbound_title: '這個群組還沒啟用', ov_unbound_text: '請由業主或業主授權的人在群裡傳送 /bind，機器人才會開始管理。',
    ov_not_admin_title: '機器人不是管理員', ov_not_admin_text: '把機器人設為管理員，並開啟下面列出的權限。',
    groups_title: '我的群組', groups_desc: '你能管理的群組與頻道。選一個進入它的設定。', filter_all: '全部',
    add_group: '把機器人加進群組', add_channel: '加進頻道', groups_empty_title: '還沒有可以管理的群組',
    groups_empty_text: '照下面三步，把機器人加進你的群組。', groups_step1: '按「把機器人加進群組」，在 Telegram 選一個群組',
    groups_step2: '把機器人設為管理員（刪除訊息、限制成員、邀請、置頂）', groups_step3: '在群裡傳送 /bind 啟用，回到這裡重新整理',
    groups_no_match: '沒有符合「{q}」的群組或頻道。', refresh: '重新整理',
  },
  'zh-CN': {
    title: '网页后台', login_title: '用 Telegram 登录', login_lede: '登录后，就能在这里管理你在 Telegram 能管理的群组。',
    step1: '在 Telegram 打开机器人的私聊', step2: '发送', step3: '按机器人回复的「打开网页后台」',
    link_note: '登录链接 10 分钟内有效、只能用一次。网页上能做的事，权限和你在 Telegram 里完全相同。',
    widget_or: '或直接用 Telegram 账号登录', signing_in: '正在登录…', open_bot: '在 Telegram 打开 {bot}',
    expired: '这个登录链接已失效（过期或已用过）。请在 Telegram 重新发送 /web。', signed_out: '登录已结束，请重新登录。',
    copy: '复制', copied: '已复制。', open_menu: '打开菜单', close: '关闭', sidebar: '侧边菜单', pins: '置顶',
    group_menu: '群组功能', account: '我的账号', my_account: '我的账号', jump: '跳到…', jump_label: '搜索页面与群组',
    notifications: '通知', language: '语言', lang_follow: '跟随我在 Telegram 的语言', theme: '外观', theme_system: '跟随系统', theme_light: '浅色', theme_dark: '深色',
    prefs: '语言与时区', logout: '退出登录', logout_all: '退出所有设备',
    logout_all_title: '退出所有设备的登录？', logout_all_text: '手机、电脑上所有的网页后台登录都会结束，要重新在 Telegram 发送 /web 登录。',
    pins_title: '固定', pins_hint: '按页面标题旁的图钉，常用的页面会固定在这里。', pin_add: '固定这一页', pin_remove: '取消固定',
    pins_full: '最多固定 {n} 个页面，先移除一个再加入。', pinned: '已固定。', unpinned: '已取消固定。',
    pin_need_group: '先选一个群组。', pin_unavailable: '这个页面不适用于当前的群组或频道。',
    choose_group: '选择群组', choose_group_hint: '先选一个群组，它的功能菜单会出现在这里。', all_groups: '所有群组',
    search_groups: '搜索群组或频道…', section_groups: '群组', section_channels: '频道', no_match: '没有符合的项目。',
    members_n: '{n} 位成员', kind_group: '群组', kind_supergroup: '超级群组', kind_channel: '频道', not_bound: '未启用', current: '当前',
    page_soon_title: '这一页还在准备中', page_soon_text: '网页版很快就会有这一页；现在可以先在 Telegram 里设置。',
    page_missing_title: '找不到这一页', page_missing_text: '网址可能打错了，或这一页已经移除。',
    back_overview: '回到数据看板', go_groups: '回到我的群组',
    forbidden_title: '无法管理这个群组', forbidden_text: '你在这个群组没有管理权，或机器人已不在群里。',
    load_failed: '没有加载成功', retry: '重试', reload: '重新加载',
    err_network: '连接中断，请检查网络后再试。', err_invalid: '内容不正确，请检查后再试。', err_forbidden: '你没有权限做这件事。',
    err_stale: '数据已在别处更新，请重新加载后再改。', err_busy: '操作太快了，请稍等一下。', err_upstream: 'Telegram 暂时没有响应，请稍后再试。',
    err_origin: '请从网页后台本身操作。', err_signed_out: '登录已结束，请重新登录。', err_failed: '没有完成，请稍后再试。',
    err_missing: '找不到这个项目。', err_too_large: '文件太大（上限 20 MB）。',
    saved: '已保存', saving: '保存中…', save: '保存', revert: '还原', cancel: '取消', confirm: '确定', done: '完成',
    delete: '删除', remove: '移除', edit: '编辑', add: '新增', ok: '好', choose: '请选择', search: '搜索…',
    on: '开启', off: '关闭', state_on: '已开启', state_off: '已关闭', range: '请输入 {min}～{max} 之间的数字。', range_time: '请输入 {min}～{max} 之间的时间。', clock_bad: '请输入 00:00～23:59 的时间，例如 23:30。', not_number: '请输入数字。',
    palette_ph: '搜索页面或群组…', palette_pages: '这个群组', palette_groups: '群组与频道', palette_nav: '选择', palette_open: '打开', palette_close: '关闭',
    notes_title: '通知', notes_desc: '机器人私信你的消息也会出现在这里。', notes_empty_title: '还没有通知',
    notes_empty_text: '机器人在 Telegram 私信你的消息（例如预览、测试结果）会出现在这里。', notes_more: '展开全文',
    just_now: '刚刚', minutes_ago: '{n} 分钟前', hours_ago: '{n} 小时前', days_ago: '{n} 天前',
    dur_s: '{n} 秒', dur_m: '{n} 分钟', dur_h: '{n} 小时', dur_d: '{n} 天', unit_s: '秒', unit_m: '分钟', unit_h: '小时', unit_d: '天',
    table_selected: '已选 {n} 项', table_clear: '取消选择', table_range: '第 {from}–{to} 条，共 {total} 条', table_empty: '没有数据',
    prev_page: '上一页', next_page: '下一页', select_all: '全选', select_row: '选择这一行',
    lines_ph: '输入后按 Enter；可以整段粘贴，一行一项', lines_count: '共 {n} 项', lines_clear: '清空', lines_text_mode: '以文字编辑',
    lines_tag_mode: '以标签查看', lines_clear_title: '清空整份清单？', lines_clear_text: '按「保存」之前都还能还原。',
    rt_bold: '粗体', rt_italic: '斜体', rt_underline: '下划线', rt_strike: '删除线', rt_code: '等宽', rt_spoiler: '隐藏',
    rt_link: '链接', rt_quote: '引用', rt_clear: '清除格式', rt_vars: '插入变量', rt_link_title: '加入链接', rt_link_label: '网址',
    rt_link_bad: '只接受 http、https 或 tg 开头的网址。', rt_ph: '输入文字…', rt_select_first: '先选取要加格式的文字。', rt_over: '超过上限 {n} 字',
    media_drop: '上传图片、视频或文件', media_drop_hint: '拖放到这里，或点一下选择文件；上限 20 MB。', media_replace: '更换', media_remove: '移除',
    media_uploading: '上传中…', media_as_file: '以文件发送（不压缩）', media_set: '已设置', media_new: '尚未保存',
    media_remove_title: '移除媒体？', media_remove_text: '移除后要按「保存」才会生效。', media_kind_bad: '这里不能用这种文件。',
    kind_photo: '图片', kind_video: '视频', kind_animation: '动图', kind_document: '文件', kind_audio: '音频', kind_voice: '语音', kind_sticker: '贴纸', kind_text: '文字', kind_video_note: '圆形视频', kind_album: '相册', kind_other: '其他消息',
    kb_add_row: '新增一行', kb_add: '加一个按钮', kb_hint: '拖动按钮可以换位置或换行；点一下编辑文字和网址。', kb_hint_touch: '点一下按钮，可以编辑文字、网址或移动位置。', kb_text: '按钮文字', kb_url: '网址', kb_color: '颜色', kb_color_default: '默认', kb_color_success: '绿', kb_color_primary: '蓝', kb_color_danger: '红', kb_color_none: '无色', kb_color_default_hint: '跟其他按钮一样（全部按钮颜色或逐个设置）',
    kb_text_ph: '例如：官方频道', kb_url_ph: 'https://…', kb_need_text: '请填按钮文字。', kb_bad_url: '网址要以 https://、http:// 或 tg:// 开头。',
    kb_row_full: '一行最多 {n} 个按钮。', kb_empty: '还没有按钮。', kb_new: '新按钮', kb_move_left: '往左', kb_move_right: '往右',
    kb_move_up: '移到上一行', kb_move_down: '移到下一行', kb_invalid: '有按钮缺少文字或网址不正确。',
    msg_text: '文字', msg_media: '媒体', msg_buttons: '按钮', msg_preview: '预览', msg_preview_empty: '内容会显示在这里。',
    msg_caption_limit: '配图片或视频时，文字最多 {n} 字。', sample_name: '小明', sample_group: '我的群组',
    ov_desc: '今天群组的动态、机器人权限，以及各功能的开关状态。', ov_desc_channel: '频道的动态、机器人权限，以及各功能的开关状态。',
    ov_joined: '今日进群', ov_left: '今日退群', ov_messages: '今日发言', ov_actions: '今日处置', ov_yesterday: '昨日 {n}',
    ov_modules: '功能开关', ov_modules_desc: '点一项直接打开它的设置。', ov_rights: '机器人权限', ov_rights_desc: '缺少的权限会让相关功能无法运作。',
    ov_recent: '最近处置', ov_recent_empty: '最近没有处置记录。',
    right_admin: '管理员', right_admin_help: '机器人要是群组管理员，才能替你管理。', right_delete: '删除消息',
    right_delete_help: '反垃圾、违禁词、自动删除需要。', right_restrict: '限制成员', right_restrict_help: '入群验证、禁言、夜间禁言、闪退屏蔽需要。',
    right_pin: '置顶消息', right_pin_help: '置顶公告、抽奖需要。', right_invite: '邀请成员', right_invite_help: '邀请链接需要。',
    ov_unbound_title: '这个群组还没启用', ov_unbound_text: '请由业主或业主授权的人在群里发送 /bind，机器人才会开始管理。',
    ov_not_admin_title: '机器人不是管理员', ov_not_admin_text: '把机器人设为管理员，并开启下面列出的权限。',
    groups_title: '我的群组', groups_desc: '你能管理的群组与频道。选一个进入它的设置。', filter_all: '全部',
    add_group: '把机器人加进群组', add_channel: '加进频道', groups_empty_title: '还没有可以管理的群组',
    groups_empty_text: '照下面三步，把机器人加进你的群组。', groups_step1: '按「把机器人加进群组」，在 Telegram 选一个群组',
    groups_step2: '把机器人设为管理员（删除消息、限制成员、邀请、置顶）', groups_step3: '在群里发送 /bind 启用，回到这里刷新',
    groups_no_match: '没有符合「{q}」的群组或频道。', refresh: '刷新',
  },
  en: {
    title: 'Dashboard', login_title: 'Sign in with Telegram', login_lede: 'Once signed in, manage here the groups you manage in Telegram.',
    step1: 'Open the bot\'s private chat in Telegram', step2: 'Send', step3: 'Tap "Open the dashboard" in the bot\'s answer',
    link_note: 'The link works once, within 10 minutes. On the web you have exactly the permissions you have in Telegram.',
    widget_or: 'Or sign in with your Telegram account', signing_in: 'Signing in…', open_bot: 'Open {bot} in Telegram',
    expired: 'This sign-in link no longer works (expired or used). Send /web in Telegram again.', signed_out: 'Your session ended; sign in again.',
    copy: 'Copy', copied: 'Copied.', open_menu: 'Open the menu', close: 'Close', sidebar: 'Sidebar', pins: 'Pinned',
    group_menu: 'Group pages', account: 'My account', my_account: 'My account', jump: 'Jump to…', jump_label: 'Search pages and groups',
    notifications: 'Notifications', language: 'Language', lang_follow: 'Same as my Telegram language', theme: 'Appearance', theme_system: 'System', theme_light: 'Light', theme_dark: 'Dark',
    prefs: 'Language & time zone', logout: 'Sign out', logout_all: 'Sign out everywhere',
    logout_all_title: 'Sign out everywhere?', logout_all_text: 'Every dashboard session, on phones and computers, ends; send /web in Telegram to sign in again.',
    pins_title: 'Pinned', pins_hint: 'Pin a page with the pin beside its title; it shows here.', pin_add: 'Pin this page', pin_remove: 'Unpin',
    pins_full: 'Pin {n} pages at most; remove one first.', pinned: 'Pinned.', unpinned: 'Unpinned.',
    pin_need_group: 'Choose a group first.', pin_unavailable: 'That page is not for this group or channel.',
    choose_group: 'Choose a group', choose_group_hint: 'Choose a group; its pages show here.', all_groups: 'All groups',
    search_groups: 'Search groups or channels…', section_groups: 'Groups', section_channels: 'Channels', no_match: 'Nothing matches.',
    members_n: '{n} members', kind_group: 'Group', kind_supergroup: 'Supergroup', kind_channel: 'Channel', not_bound: 'Not enabled', current: 'Current',
    page_soon_title: 'This page is on its way', page_soon_text: 'The web will have it soon; meanwhile it can be set in Telegram.',
    page_missing_title: 'No such page', page_missing_text: 'The address may be wrong, or the page was removed.',
    back_overview: 'Back to the dashboard', go_groups: 'Back to my groups',
    forbidden_title: 'You cannot manage this group', forbidden_text: 'You do not manage this group, or the bot is no longer in it.',
    load_failed: 'This did not load', retry: 'Retry', reload: 'Reload',
    err_network: 'The connection dropped; check it and try again.', err_invalid: 'Something is not right; check and try again.', err_forbidden: 'You may not do that.',
    err_stale: 'This changed elsewhere; reload before changing it.', err_busy: 'Too fast; wait a moment.', err_upstream: 'Telegram did not answer; try again shortly.',
    err_origin: 'Use the dashboard itself for this.', err_signed_out: 'Your session ended; sign in again.', err_failed: 'That did not go through; try again.',
    err_missing: 'Not found.', err_too_large: 'The file is too large (20 MB at most).',
    saved: 'Saved', saving: 'Saving…', save: 'Save', revert: 'Revert', cancel: 'Cancel', confirm: 'OK', done: 'Done',
    delete: 'Delete', remove: 'Remove', edit: 'Edit', add: 'Add', ok: 'OK', choose: 'Choose', search: 'Search…',
    on: 'On', off: 'Off', state_on: 'On', state_off: 'Off', range: 'Enter a number from {min} to {max}.', range_time: 'Enter a time from {min} to {max}.', clock_bad: 'Enter a time from 00:00 to 23:59, e.g. 23:30.', not_number: 'Enter a number.',
    palette_ph: 'Search pages or groups…', palette_pages: 'This group', palette_groups: 'Groups & channels', palette_nav: 'move', palette_open: 'open', palette_close: 'close',
    notes_title: 'Notifications', notes_desc: 'What the bot sends you in private shows here too.', notes_empty_title: 'Nothing yet',
    notes_empty_text: 'Messages the bot sends you in Telegram (previews, test results) show here.', notes_more: 'Show all',
    just_now: 'just now', minutes_ago: '{n} min ago', hours_ago: '{n} h ago', days_ago: '{n} d ago',
    dur_s: '{n} s', dur_m: '{n} min', dur_h: '{n} h', dur_d: '{n} d', unit_s: 'sec', unit_m: 'min', unit_h: 'hours', unit_d: 'days',
    table_selected: '{n} selected', table_clear: 'Clear', table_range: '{from}–{to} of {total}', table_empty: 'Nothing here',
    prev_page: 'Previous page', next_page: 'Next page', select_all: 'Select all', select_row: 'Select this row',
    lines_ph: 'Type and press Enter; paste many, one per line', lines_count: '{n} items', lines_clear: 'Clear', lines_text_mode: 'Edit as text',
    lines_tag_mode: 'Show as tags', lines_clear_title: 'Clear the whole list?', lines_clear_text: 'It can be reverted until you save.',
    rt_bold: 'Bold', rt_italic: 'Italic', rt_underline: 'Underline', rt_strike: 'Strikethrough', rt_code: 'Monospace', rt_spoiler: 'Spoiler',
    rt_link: 'Link', rt_quote: 'Quote', rt_clear: 'Clear formatting', rt_vars: 'Insert a variable', rt_link_title: 'Add a link', rt_link_label: 'Address',
    rt_link_bad: 'Only http, https or tg addresses.', rt_ph: 'Type here…', rt_select_first: 'Select the text to format first.', rt_over: 'over the {n}-character limit',
    media_drop: 'Upload a photo, video or file', media_drop_hint: 'Drop it here or click to choose; 20 MB at most.', media_replace: 'Replace', media_remove: 'Remove',
    media_uploading: 'Uploading…', media_as_file: 'Send as a file (uncompressed)', media_set: 'Set', media_new: 'Not saved yet',
    media_remove_title: 'Remove the media?', media_remove_text: 'It goes once you save.', media_kind_bad: 'This kind of file cannot be used here.',
    kind_photo: 'Photo', kind_video: 'Video', kind_animation: 'GIF', kind_document: 'File', kind_audio: 'Audio', kind_voice: 'Voice', kind_sticker: 'Sticker', kind_text: 'Text', kind_video_note: 'Video message', kind_album: 'Album', kind_other: 'Other message',
    kb_add_row: 'Add a row', kb_add: 'Add a button', kb_hint: 'Drag a button to move it, also to another row; click it to edit.', kb_hint_touch: 'Tap a button to edit its text and link, or to move it.', kb_text: 'Button text', kb_url: 'Link', kb_color: 'Color', kb_color_default: 'Default', kb_color_success: 'Green', kb_color_primary: 'Blue', kb_color_danger: 'Red', kb_color_none: 'None', kb_color_default_hint: 'As the other buttons (the bot-wide or per-button color)',
    kb_text_ph: 'e.g. Our channel', kb_url_ph: 'https://…', kb_need_text: 'Enter the button text.', kb_bad_url: 'The link starts with https://, http:// or tg://.',
    kb_row_full: '{n} buttons per row at most.', kb_empty: 'No buttons yet.', kb_new: 'New button', kb_move_left: 'Left', kb_move_right: 'Right',
    kb_move_up: 'Row above', kb_move_down: 'Row below', kb_invalid: 'A button lacks text or has a wrong link.',
    msg_text: 'Text', msg_media: 'Media', msg_buttons: 'Buttons', msg_preview: 'Preview', msg_preview_empty: 'The message shows here.',
    msg_caption_limit: 'With a photo or video, the text holds {n} characters at most.', sample_name: 'Alex', sample_group: 'My group',
    ov_desc: 'Today in the group, the bot\'s permissions, and which features are on.', ov_desc_channel: 'The channel today, the bot\'s permissions, and which features are on.',
    ov_joined: 'Joined today', ov_left: 'Left today', ov_messages: 'Messages today', ov_actions: 'Actions today', ov_yesterday: 'Yesterday {n}',
    ov_modules: 'Features', ov_modules_desc: 'Click one to open its settings.', ov_rights: 'Bot permissions', ov_rights_desc: 'A missing permission stops the features that need it.',
    ov_recent: 'Recent actions', ov_recent_empty: 'No recent actions.',
    right_admin: 'Administrator', right_admin_help: 'The bot manages the group only as an administrator.', right_delete: 'Delete messages',
    right_delete_help: 'For anti-spam, banned words, auto-delete.', right_restrict: 'Restrict members', right_restrict_help: 'For verification, mutes, night mode, quick-leave bans.',
    right_pin: 'Pin messages', right_pin_help: 'For pinned posts and lotteries.', right_invite: 'Invite users', right_invite_help: 'For invite links.',
    ov_unbound_title: 'This group is not enabled yet', ov_unbound_text: 'An owner, or someone they authorized, sends /bind in the group; then the bot starts managing it.',
    ov_not_admin_title: 'The bot is not an administrator', ov_not_admin_text: 'Make the bot an administrator with the permissions below.',
    groups_title: 'My groups', groups_desc: 'The groups and channels you manage. Choose one to open its settings.', filter_all: 'All',
    add_group: 'Add the bot to a group', add_channel: 'Add to a channel', groups_empty_title: 'No group to manage yet',
    groups_empty_text: 'Three steps to add the bot to your group.', groups_step1: 'Tap "Add the bot to a group" and pick a group in Telegram',
    groups_step2: 'Make the bot an administrator (delete, restrict, invite, pin)', groups_step3: 'Send /bind in the group, then refresh here',
    groups_no_match: 'No group or channel matches "{q}".', refresh: 'Refresh',
  },
};
const LANG_NAMES = { 'zh-TW': '繁體中文', 'zh-CN': '简体中文', en: 'English' };
const MODULES = ['settings', 'content', 'engage', 'cards', 'members', 'admin', 'private'];
const UPLOAD_MAX = 20 * 1024 * 1024;
const KEYS = { lang: 'gouer.dashboard.lang', theme: 'gouer.dashboard.theme', last: 'gouer.dashboard.last', after: 'gouer.dashboard.after' };
const SAFE_LINK = /^(https?:\/\/|tg:\/\/)\S+$/i;
const isMac = /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent || '');
const reduceMotion = () => window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;

const state = {
  me: null, layout: null, lang: 'zh-CN', theme: 'system',
  groups: null, groupsAt: 0, chat: null, group: null,
  pins: [], pinsMax: 12, route: null, view: null, seq: 0,
  notes: { unread: 0, items: [], timer: 0 },
};

// ---------------------------------------------------------------- DOM ----
const $ = (id) => document.getElementById(id);
const PROPS = new Set(['value', 'checked', 'disabled', 'hidden', 'selected', 'indeterminate', 'readOnly', 'tabIndex', 'draggable', 'contentEditable', 'spellcheck', 'multiple', 'htmlFor']);
/** el('div', { class, text, on: { click }, dataset, style, …attributes }, ...children) */
export function el(tag, props, ...children) {
  const node = document.createElement(tag);
  if (props) {
    for (const [key, value] of Object.entries(props)) {
      if (value === undefined || value === null || value === false) continue;
      if (key === 'class') node.className = Array.isArray(value) ? value.filter(Boolean).join(' ') : value;
      else if (key === 'text') node.textContent = String(value);
      else if (key === 'on') { for (const [name, fn] of Object.entries(value)) if (fn) node.addEventListener(name, fn); }
      else if (key === 'dataset') Object.assign(node.dataset, value);
      else if (key === 'style') Object.assign(node.style, value);
      else if (PROPS.has(key)) node[key] = value;
      else node.setAttribute(key, value === true ? '' : String(value));
    }
  }
  appendAll(node, children);
  return node;
}
function appendAll(node, children) {
  for (const child of children.flat(Infinity)) {
    if (child === null || child === undefined || child === false || child === '') continue;
    node.append(child instanceof Node ? child : String(child));
  }
  return node;
}
const SVG = 'http://www.w3.org/2000/svg';
/** icon('bell', 'icon-sm') → <svg class="icon"><use href="/icons.svg#i-bell"></svg> */
export function icon(name, cls) {
  const svg = document.createElementNS(SVG, 'svg');
  svg.setAttribute('class', 'icon' + (cls ? ' ' + cls : ''));
  svg.setAttribute('aria-hidden', 'true');
  svg.setAttribute('focusable', 'false');
  const use = document.createElementNS(SVG, 'use');
  use.setAttribute('href', '/icons.svg#i-' + name);
  svg.appendChild(use);
  return svg;
}
const same = (a, b) => a === b || (a !== null && a !== undefined && b !== null && b !== undefined && String(a) === String(b));
const clone = (v) => (v === undefined ? undefined : JSON.parse(JSON.stringify(v)));
let uid = 0;
const nextId = (p) => (p || 'u') + '-' + (++uid);
function debounce(fn, ms) {
  let timer = 0;
  return (...args) => { clearTimeout(timer); timer = setTimeout(() => fn(...args), ms); };
}

// ---------------------------------------------------------------- text ---
function pickLanguage(code) {
  if (TEXTS[code]) return code;
  const c = String(code || navigator.language || '').toLowerCase();
  if (/^zh-(tw|hk|mo|hant)/.test(c)) return 'zh-TW';
  if (c.startsWith('zh')) return 'zh-CN';
  if (c.startsWith('en')) return 'en';
  return 'zh-CN';
}
/** translator({ 'zh-TW': {...}, 'zh-CN': {...}, en: {...} }) → t(key, vars) */
export function translator(table) {
  return (key, vars) => {
    let s = table[state.lang]?.[key] ?? table['zh-TW']?.[key] ?? table['zh-CN']?.[key] ?? table.en?.[key] ?? key;
    if (vars) s = String(s).replace(/\{(\w+)\}/g, (m, k) => (vars[k] !== undefined && vars[k] !== null ? String(vars[k]) : m));
    return s;
  };
}
export const t = translator(TEXTS);
/** pick({ 'zh-TW': '…', 'zh-CN': '…', en: '…' }) → the viewer's language */
export function pick(value) {
  if (value === null || value === undefined) return '';
  if (typeof value !== 'object') return String(value);
  return value[state.lang] ?? value['zh-TW'] ?? value['zh-CN'] ?? value.en ?? '';
}
function localeTag() { return state.lang === 'en' ? 'en' : state.lang === 'zh-TW' ? 'zh-Hant-TW' : 'zh-Hans-CN'; }
function applyStatic() {
  document.documentElement.lang = { 'zh-TW': 'zh-Hant', 'zh-CN': 'zh-Hans', en: 'en' }[state.lang];
  for (const node of document.querySelectorAll('[data-t]')) node.textContent = t(node.dataset.t);
  for (const node of document.querySelectorAll('[data-t-label]')) node.setAttribute('aria-label', t(node.dataset.tLabel));
  for (const node of document.querySelectorAll('[data-t-title]')) node.title = t(node.dataset.tTitle);
  $('jump-kbd').textContent = isMac ? '⌘K' : 'Ctrl K';
  syncThemeButtons();
}

// ------------------------------------------------------------ storage ----
const local = {
  get(key) { try { return localStorage.getItem(key); } catch (_) { return null; } },
  set(key, value) { try { if (value === null || value === undefined) localStorage.removeItem(key); else localStorage.setItem(key, String(value)); } catch (_) { /* private mode */ } },
};
const session = {
  get(key) { try { return sessionStorage.getItem(key); } catch (_) { return null; } },
  set(key, value) { try { if (value === null || value === undefined) sessionStorage.removeItem(key); else sessionStorage.setItem(key, String(value)); } catch (_) { /* private mode */ } },
};

// ---------------------------------------------------------------- API ----
export class ApiError extends Error {
  constructor(status, code, message, data) {
    super(message);
    this.status = status;
    this.code = code;
    this.data = data || null;
  }
}
function codeOf(status) {
  return { 400: 'invalid', 401: 'signed_out', 403: 'forbidden', 404: 'missing', 409: 'stale', 413: 'too_large', 429: 'busy', 502: 'upstream', 503: 'upstream', 504: 'upstream' }[status] || 'failed';
}
async function request(method, path, body, opts = {}) {
  const init = { method, credentials: 'same-origin', headers: { accept: 'application/json' } };
  // The page's own language switch (10-21): sent only once chosen, so the
  // bot's language for the person stays the default otherwise.
  const chosen = chosenLanguage();
  if (chosen) init.headers['x-dashboard-lang'] = chosen;
  if (method !== 'GET') {
    init.headers['x-dashboard'] = '1';
    if (opts.raw) {
      init.body = body;
      init.headers['content-type'] = opts.type || 'application/octet-stream';
    } else if (body !== undefined) {
      init.headers['content-type'] = 'application/json';
      init.body = JSON.stringify(body);
    }
  }
  let response;
  try {
    response = await fetch(path, init);
  } catch (_) {
    const error = new ApiError(0, 'network', t('err_network'));
    if (!opts.quiet) toast(error.message, { tone: 'error' });
    throw error;
  }
  let data = null;
  try { data = await response.json(); } catch (_) { data = null; }
  if (response.ok) return data || {};
  const code = (data && typeof data.error === 'string' && data.error) || codeOf(response.status);
  const fallback = TEXTS['zh-TW']['err_' + code] ? t('err_' + code) : t('err_failed');
  const message = (data && typeof data.message === 'string' && data.message) || fallback;
  const error = new ApiError(response.status, code, message, data);
  if (response.status === 401 && !opts.allowSignedOut) {
    signedOut();
    throw error;
  }
  if (response.status === 409 && !opts.allowStale) {
    toast(message, { tone: 'warn', duration: 9000, action: { label: t('reload'), onClick: () => render() } });
    throw error;
  }
  if (!opts.quiet) toast(message, { tone: 'error' });
  throw error;
}
function requestId() {
  try { if (crypto.randomUUID) return 'web:' + crypto.randomUUID(); } catch (_) { /* not a secure context */ }
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return 'web:' + Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}
/**
 * api.get(path, { quiet }) / api.post(path, body, { quiet }) → the JSON body;
 * failures throw ApiError { status, code, message } (the server's own
 * translated message). 401 returns to the sign-in page, 409 offers a reload;
 * other failures show a toast unless `quiet`. api.upload(file, kind) →
 * { token, kind }. api.requestId() → "web:<uuid>" (reuse it on a retry).
 */
export const api = {
  get: (path, opts) => request('GET', path, undefined, opts),
  post: (path, body, opts) => request('POST', path, body, opts),
  async upload(file, kind) {
    if (file.size > UPLOAD_MAX) throw new ApiError(413, 'too_large', t('err_too_large'));
    const query = new URLSearchParams({ kind, name: file.name || '' });
    return request('POST', '/api/upload?' + query, file, { raw: true, type: 'application/octet-stream', quiet: true });
  },
  requestId,
};

// ------------------------------------------------------------ formats ----
const fmt = {
  number(n) {
    if (n === null || n === undefined || Number.isNaN(Number(n))) return '—';
    try { return new Intl.NumberFormat(localeTag()).format(n); } catch (_) { return String(n); }
  },
  duration(seconds) {
    const total = Math.max(0, Math.round(Number(seconds) || 0));
    if (total === 0) return t('dur_s', { n: 0 });
    const parts = [];
    let rest = total;
    for (const [key, size] of [['dur_d', 86400], ['dur_h', 3600], ['dur_m', 60], ['dur_s', 1]]) {
      if (rest >= size) {
        parts.push(t(key, { n: Math.floor(rest / size) }));
        rest %= size;
      }
      if (parts.length === 2) break;
    }
    return parts.join(' ');
  },
  date(epoch, opts) {
    if (!epoch) return '';
    const options = Object.assign({ year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false }, opts || {});
    try { if (state.me && state.me.timezone) options.timeZone = state.me.timezone; return new Date(epoch * 1000).toLocaleString(localeTag(), options); } catch (_) { return new Date(epoch * 1000).toLocaleString(); }
  },
  time(epoch) { return fmt.date(epoch, { year: undefined, month: 'numeric', day: 'numeric' }); },
  relative(epoch) {
    if (!epoch) return '';
    const diff = Date.now() / 1000 - epoch;
    if (diff < 60) return t('just_now');
    if (diff < 3600) return t('minutes_ago', { n: Math.floor(diff / 60) });
    if (diff < 86400) return t('hours_ago', { n: Math.floor(diff / 3600) });
    if (diff < 7 * 86400) return t('days_ago', { n: Math.floor(diff / 86400) });
    return fmt.time(epoch);
  },
};

// ---------------------------------------------- Telegram text, both ways ----
/**
 * Draw `text` with Telegram `entities` (UTF-16 offsets, as JavaScript counts)
 * into `target`. mode 'preview' draws as Telegram shows it; 'editor' draws
 * the editable form that `serialize` reads back.
 */
function drawEntities(target, text, entities, mode) {
  text = String(text || '');
  const list = (Array.isArray(entities) ? entities : [])
    .filter((e) => e && Number.isInteger(e.offset) && Number.isInteger(e.length) && e.length > 0 && e.offset >= 0 && e.offset < text.length)
    .sort((a, b) => a.offset - b.offset || b.length - a.length);
  const build = (parent, items, start, end) => {
    let at = start;
    for (const e of items) {
      if (e.offset < at) continue;
      if (e.offset > at) plainInto(parent, text.slice(at, e.offset), mode);
      const stop = Math.min(e.offset + e.length, end);
      const node = entityNode(e, text.slice(e.offset, stop), mode);
      build(node, items.filter((x) => x !== e && x.offset >= e.offset && x.offset + x.length <= stop), e.offset, stop);
      parent.appendChild(node);
      at = stop;
    }
    if (at < end) plainInto(parent, text.slice(at, end), mode);
  };
  build(target, list, 0, text.length);
}
function plainInto(parent, text, mode) {
  if (mode !== 'editor') { parent.appendChild(document.createTextNode(text)); return; }
  const parts = text.split('\n');
  parts.forEach((part, i) => {
    if (i > 0) parent.appendChild(document.createElement('br'));
    if (part) parent.appendChild(document.createTextNode(part));
  });
}
function entityNode(e, piece, mode) {
  const editor = mode === 'editor';
  switch (e.type) {
    case 'bold': return document.createElement('b');
    case 'italic': return document.createElement('i');
    case 'underline': return document.createElement('u');
    case 'strikethrough': return document.createElement('s');
    case 'code': return document.createElement('code');
    case 'pre': { const pre = document.createElement('pre'); if (e.language) pre.dataset.language = String(e.language); return pre; }
    case 'spoiler': {
      const span = document.createElement('span');
      span.className = editor ? 'tg-spoiler' : 'spoiler';
      if (!editor) span.addEventListener('click', () => span.classList.add('open'));
      return span;
    }
    case 'blockquote': case 'expandable_blockquote': {
      const q = document.createElement('blockquote');
      if (e.type === 'expandable_blockquote') q.dataset.expandable = '1';
      return q;
    }
    case 'text_link': {
      if (!SAFE_LINK.test(e.url || '')) return document.createElement('span');
      const a = document.createElement('a');
      a.setAttribute('href', e.url);
      if (!editor) { a.target = '_blank'; a.rel = 'noopener noreferrer'; }
      return a;
    }
    case 'url': {
      if (editor) return document.createElement('span');
      const href = /^https?:\/\//i.test(piece) ? piece : 'https://' + piece;
      const a = document.createElement('a');
      a.setAttribute('href', href);
      a.target = '_blank';
      a.rel = 'noopener noreferrer';
      return a;
    }
    default: {
      // What the toolbar cannot make (custom emoji, mentions of a user) is
      // kept as it was, so saving does not drop it.
      const span = document.createElement('span');
      if (editor && ['custom_emoji', 'text_mention'].includes(e.type)) {
        const kept = Object.assign({}, e);
        delete kept.offset;
        delete kept.length;
        span.dataset.entity = JSON.stringify(kept);
      }
      return span;
    }
  }
}
/** Old content kept as Telegram HTML: only Telegram's own tags are rebuilt. */
function drawHtml(target, html, mode) {
  const doc = new DOMParser().parseFromString('<body>' + String(html || '') + '</body>', 'text/html');
  const walk = (source, parent) => {
    for (const node of source.childNodes) {
      if (node.nodeType === Node.TEXT_NODE) { plainInto(parent, node.nodeValue, mode); continue; }
      if (node.nodeType !== Node.ELEMENT_NODE) continue;
      const tag = node.tagName.toLowerCase();
      let out;
      if (tag === 'b' || tag === 'strong') out = entityNode({ type: 'bold' }, '', mode);
      else if (tag === 'i' || tag === 'em') out = entityNode({ type: 'italic' }, '', mode);
      else if (tag === 'u' || tag === 'ins') out = entityNode({ type: 'underline' }, '', mode);
      else if (tag === 's' || tag === 'strike' || tag === 'del') out = entityNode({ type: 'strikethrough' }, '', mode);
      else if (tag === 'code') out = entityNode({ type: 'code' }, '', mode);
      else if (tag === 'pre') out = entityNode({ type: 'pre' }, '', mode);
      else if (tag === 'blockquote') out = entityNode({ type: node.hasAttribute('expandable') ? 'expandable_blockquote' : 'blockquote' }, '', mode);
      else if (tag === 'tg-spoiler' || (tag === 'span' && node.classList.contains('tg-spoiler'))) out = entityNode({ type: 'spoiler' }, '', mode);
      else if (tag === 'a') out = entityNode({ type: 'text_link', url: node.getAttribute('href') || '' }, '', mode);
      else if (tag === 'br') { plainInto(parent, '\n', mode); continue; }
      else out = document.createElement('span');
      walk(node, out);
      parent.appendChild(out);
    }
  };
  walk(doc.body, target);
}
/** The editable content as Telegram sends it: { text, entities }. */
function serialize(root) {
  let text = '';
  const entities = [];
  const walk = (node) => {
    if (node.nodeType === Node.TEXT_NODE) { text += node.nodeValue.replace(/ /g, ' '); return; }
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    const tag = node.tagName;
    if (tag === 'BR') { text += '\n'; return; }
    const block = tag === 'DIV' || tag === 'P' || tag === 'BLOCKQUOTE' || tag === 'PRE' || tag === 'LI';
    if (block && text.length && !text.endsWith('\n')) text += '\n';
    const kinds = [];
    const style = node.style || {};
    const weight = style.fontWeight;
    const decoration = String(style.textDecorationLine || style.textDecoration || '');
    if (tag === 'B' || tag === 'STRONG' || weight === 'bold' || Number(weight) >= 600) kinds.push({ type: 'bold' });
    if (tag === 'I' || tag === 'EM' || style.fontStyle === 'italic') kinds.push({ type: 'italic' });
    if (tag === 'U' || tag === 'INS' || decoration.includes('underline')) kinds.push({ type: 'underline' });
    if (tag === 'S' || tag === 'STRIKE' || tag === 'DEL' || decoration.includes('line-through')) kinds.push({ type: 'strikethrough' });
    if (tag === 'CODE' && !(node.parentElement && node.parentElement.tagName === 'PRE')) kinds.push({ type: 'code' });
    if (tag === 'PRE') kinds.push(node.dataset.language ? { type: 'pre', language: node.dataset.language } : { type: 'pre' });
    if (node.classList.contains('tg-spoiler')) kinds.push({ type: 'spoiler' });
    if (tag === 'BLOCKQUOTE') kinds.push({ type: node.dataset.expandable ? 'expandable_blockquote' : 'blockquote' });
    if (tag === 'A') { const href = node.getAttribute('href') || ''; if (SAFE_LINK.test(href)) kinds.push({ type: 'text_link', url: href }); }
    if (node.dataset.entity) { try { const kept = JSON.parse(node.dataset.entity); if (kept && kept.type) kinds.push(kept); } catch (_) { /* not ours */ } }
    const start = text.length;
    for (const child of node.childNodes) walk(child);
    let end = text.length;
    while (end > start && text[end - 1] === '\n' && block) end -= 1;
    if (end > start) for (const kind of kinds) entities.push(Object.assign({}, kind, { offset: start, length: end - start }));
    if (block && text.length && !text.endsWith('\n')) text += '\n';
  };
  for (const child of root.childNodes) walk(child);
  const trimmed = text.replace(/\s+$/, '');
  const kept = entities
    .map((e) => Object.assign({}, e, { length: Math.min(e.length, trimmed.length - e.offset) }))
    .filter((e) => e.length > 0 && e.offset < trimmed.length)
    .sort((a, b) => a.offset - b.offset || b.length - a.length);
  // Adjacent pieces of one format (two <b> side by side) become one entity.
  const merged = [];
  for (const e of kept) {
    const twin = merged.find((m) => m.type === e.type && m.url === e.url && m.offset + m.length === e.offset);
    if (twin && e.type !== 'custom_emoji') twin.length += e.length;
    else merged.push(e);
  }
  return { text: trimmed, entities: merged.sort((a, b) => a.offset - b.offset || b.length - a.length || String(a.type).localeCompare(String(b.type))) };
}
/** Replace sample variables ({NAME}…) and move the entities with the text. */
function substitute(text, entities, values) {
  const keys = Object.keys(values || {});
  if (!keys.length) return { text, entities };
  const pattern = new RegExp(keys.map((k) => k.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('|'), 'g');
  const shifts = [];
  let out = '';
  let last = 0;
  let match;
  while ((match = pattern.exec(text))) {
    out += text.slice(last, match.index) + values[match[0]];
    shifts.push({ at: match.index, end: match.index + match[0].length, delta: values[match[0]].length - match[0].length });
    last = match.index + match[0].length;
  }
  out += text.slice(last);
  const map = (p, isEnd) => {
    let delta = 0;
    for (const s of shifts) {
      if (s.end <= p) delta += s.delta;
      else if (s.at < p) return (isEnd ? s.end + s.delta : s.at) + delta;
      else break;
    }
    return p + delta;
  };
  const moved = (entities || []).map((e) => {
    const start = map(e.offset, false);
    const end = map(e.offset + e.length, true);
    return Object.assign({}, e, { offset: start, length: Math.max(0, end - start) });
  }).filter((e) => e.length > 0);
  return { text: out, entities: moved };
}
/** Draw a message's text as Telegram shows it. */
function telegramText(target, text, entities, opts = {}) {
  target.textContent = '';
  if (opts.html) drawHtml(target, text, 'preview');
  else drawEntities(target, text, entities, 'preview');
  return target;
}

// ------------------------------------------------------- escape stack ----
const escapes = [];
function onEscape(fn) {
  escapes.push(fn);
  return () => { const i = escapes.lastIndexOf(fn); if (i >= 0) escapes.splice(i, 1); };
}
document.addEventListener('keydown', (event) => {
  if (event.key !== 'Escape' || !escapes.length || event.isComposing) return;
  event.preventDefault();
  escapes[escapes.length - 1]();
}, true);
const transient = new Set();
function closeTransient() { for (const close of Array.from(transient)) close(); }
function trapFocus(container) {
  const handler = (event) => {
    if (event.key !== 'Tab') return;
    const items = Array.from(container.querySelectorAll('a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), [contenteditable="true"], [tabindex]:not([tabindex="-1"])'))
      .filter((n) => n.offsetParent !== null || n === document.activeElement);
    if (!items.length) return;
    const first = items[0];
    const last = items[items.length - 1];
    if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last.focus(); }
    else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); }
  };
  container.addEventListener('keydown', handler);
  return () => container.removeEventListener('keydown', handler);
}

// ------------------------------------------------------------ popover ----
/**
 * popover(anchor, content, { placement: 'bottom-start'|'bottom-end'|'top-start'|'top-end',
 *   className, width: 'anchor'|px, onClose, keep }) → { el, close, place }
 * Closes on Escape, a click outside, and a page change (unless keep).
 */
function popover(anchor, content, opts = {}) {
  const box = el('div', { class: 'popover ' + (opts.className || '') });
  box.append(content);
  if (anchor.__popover) anchor.__popover.close();
  $('layer').append(box);
  if (opts.width === 'anchor') box.style.minWidth = Math.round(anchor.getBoundingClientRect().width) + 'px';
  else if (opts.width) box.style.width = opts.width + 'px';
  let closed = false;
  const place = () => {
    const r = anchor.getBoundingClientRect();
    const w = box.offsetWidth;
    const h = box.offsetHeight;
    const vw = document.documentElement.clientWidth;
    const vh = window.innerHeight;
    const [side, align] = (opts.placement || 'bottom-start').split('-');
    const below = r.bottom + 6;
    const above = r.top - 6 - h;
    let up = side === 'top';
    if (!up && below + h > vh - 8 && above >= 8) up = true;
    if (up && above < 8 && below + h <= vh - 8) up = false;
    const top = Math.max(8, Math.min(up ? above : below, vh - h - 8));
    const left = Math.max(8, Math.min(align === 'end' ? r.right - w : r.left, vw - w - 8));
    box.style.left = Math.round(left) + 'px';
    box.style.top = Math.round(top) + 'px';
    box.style.transformOrigin = (up ? 'bottom ' : 'top ') + (align === 'end' ? 'right' : 'left');
  };
  place();
  requestAnimationFrame(() => box.classList.add('is-open'));
  const outside = (event) => {
    const path = event.composedPath ? event.composedPath() : [];
    if (path.includes(box) || path.includes(anchor)) return;
    close();
  };
  const reposition = () => { if (!closed) place(); };
  setTimeout(() => { if (!closed) document.addEventListener('pointerdown', outside, true); }, 0);
  window.addEventListener('resize', reposition);
  window.addEventListener('scroll', reposition, true);
  const dropEscape = onEscape(() => { close(); if (anchor.focus) anchor.focus(); });
  if (!opts.keep) transient.add(close);
  const handle = { el: box, close, place };
  anchor.__popover = handle;
  function close() {
    if (closed) return;
    closed = true;
    if (anchor.__popover === handle) delete anchor.__popover;
    dropEscape();
    transient.delete(close);
    document.removeEventListener('pointerdown', outside, true);
    window.removeEventListener('resize', reposition);
    window.removeEventListener('scroll', reposition, true);
    box.classList.remove('is-open');
    box.classList.add('is-closing');
    setTimeout(() => box.remove(), reduceMotion() ? 0 : 110);
    if (opts.onClose) opts.onClose();
  }
  return handle;
}
/**
 * menu(anchor, [{ label, icon, hint, checked, danger, onClick } | 'separator' | { heading }],
 *   { placement, head }) → popover handle
 */
function menu(anchor, items, opts = {}) {
  if (anchor.__popover) { anchor.__popover.close(); return null; }
  const box = el('div', { class: 'menu', role: 'menu' });
  if (opts.head) box.append(opts.head);
  let handle = null;
  for (const item of items) {
    if (item === 'separator') { box.append(el('div', { class: 'menu-sep', role: 'separator' })); continue; }
    if (item.heading) { box.append(el('div', { class: 'menu-label', text: item.heading })); continue; }
    const b = el('button', { type: 'button', role: item.checked === undefined ? 'menuitem' : 'menuitemradio', 'aria-checked': item.checked === undefined ? null : String(!!item.checked), class: 'menu-item' + (item.danger ? ' is-danger' : ''), disabled: item.disabled },
      item.icon ? icon(item.icon) : null,
      el('span', { class: 'menu-text', text: item.label }),
      item.hint ? el('span', { class: 'menu-hint', text: item.hint }) : null,
      item.checked ? icon('check', 'menu-check') : null);
    b.addEventListener('click', () => { handle.close(); if (item.onClick) item.onClick(); });
    box.append(b);
  }
  box.addEventListener('keydown', (event) => {
    const buttons = Array.from(box.querySelectorAll('.menu-item:not(:disabled)'));
    const i = buttons.indexOf(document.activeElement);
    if (event.key === 'ArrowDown') { event.preventDefault(); buttons[(i + 1) % buttons.length].focus(); }
    else if (event.key === 'ArrowUp') { event.preventDefault(); buttons[(i - 1 + buttons.length) % buttons.length].focus(); }
    else if (event.key === 'Home') { event.preventDefault(); buttons[0].focus(); }
    else if (event.key === 'End') { event.preventDefault(); buttons[buttons.length - 1].focus(); }
    else if (event.key === 'Tab') handle.close();
  });
  anchor.setAttribute('aria-expanded', 'true');
  handle = popover(anchor, box, { placement: opts.placement || 'bottom-end', onClose: () => anchor.setAttribute('aria-expanded', 'false') });
  const first = box.querySelector('.menu-item:not(:disabled)');
  if (first) first.focus({ preventScroll: true });
  return handle;
}

// ------------------------------------------------------------- dialogs ----
function dialogShell({ title, text, body, role = 'dialog' }) {
  const titleId = nextId('dlg');
  const box = el('div', { class: 'dialog', role, 'aria-modal': 'true', 'aria-labelledby': titleId },
    el('h2', { id: titleId, text: title || '' }),
    text ? el('p', { text }) : null,
    body || null);
  const scrim = el('div', { class: 'scrim is-open' });
  const wrap = el('div', { class: 'dialog-wrap' }, scrim, box);
  const opener = document.activeElement;
  $('layer').append(wrap);
  requestAnimationFrame(() => box.classList.add('is-open'));
  const untrap = trapFocus(box);
  let closed = false;
  const close = () => {
    if (closed) return;
    closed = true;
    untrap();
    dropEscape();
    transient.delete(viaRoute);
    box.classList.remove('is-open');
    setTimeout(() => wrap.remove(), reduceMotion() ? 0 : 140);
    if (opener && opener.focus && document.contains(opener)) opener.focus({ preventScroll: true });
  };
  let cancel = close;
  const viaRoute = () => cancel();
  const dropEscape = onEscape(viaRoute);
  transient.add(viaRoute);
  scrim.addEventListener('click', viaRoute);
  return { wrap, box, close, onCancel(fn) { cancel = fn; } };
}
/** confirm({ title, text, confirm, cancel, tone: 'danger'|'primary' }) → Promise<boolean> */
function confirmDialog({ title, text, confirm, cancel, tone = 'primary' } = {}) {
  return new Promise((resolve) => {
    const no = button({ label: cancel || t('cancel'), kind: 'secondary' });
    const yes = button({ label: confirm || t('confirm'), kind: tone === 'danger' ? 'danger' : 'primary' });
    const shell = dialogShell({ title, text, role: 'alertdialog', body: el('div', { class: 'dialog-actions' }, no, yes) });
    const finish = (value) => { shell.close(); resolve(value); };
    shell.onCancel(() => finish(false));
    no.addEventListener('click', () => finish(false));
    yes.addEventListener('click', () => finish(true));
    (tone === 'danger' ? no : yes).focus();
  });
}
/** prompt({ title, text, label, value, placeholder, validate(v) → message|null, confirm, type }) → Promise<string|null> */
function promptDialog({ title, text, label, value = '', placeholder, validate, confirm, type = 'text' } = {}) {
  return new Promise((resolve) => {
    const input = el('input', { class: 'input', type, value, placeholder: placeholder || '', 'aria-label': label || title || '', autocomplete: 'off', spellcheck: false });
    const error = el('p', { class: 'dialog-error', role: 'alert', hidden: true });
    const no = button({ label: t('cancel'), kind: 'secondary' });
    const yes = button({ label: confirm || t('confirm'), kind: 'primary' });
    const shell = dialogShell({ title, text, body: el('div', {}, input, error, el('div', { class: 'dialog-actions' }, no, yes)) });
    const finish = (v) => { shell.close(); resolve(v); };
    const submit = () => {
      const v = input.value.trim();
      const problem = validate ? validate(v) : null;
      if (problem) { error.textContent = problem; error.hidden = false; input.classList.add('is-invalid'); input.focus(); return; }
      finish(v);
    };
    shell.onCancel(() => finish(null));
    no.addEventListener('click', () => finish(null));
    yes.addEventListener('click', submit);
    input.addEventListener('keydown', (e) => { if (e.key === 'Enter' && !e.isComposing) { e.preventDefault(); submit(); } });
    input.addEventListener('input', () => { error.hidden = true; input.classList.remove('is-invalid'); });
    input.focus();
    input.select();
  });
}
/**
 * drawer({ title, description, body, footer: [nodes], wide, onClose, beforeClose() → bool|Promise<bool> })
 *   → { el, body, foot, close(force), setTitle, setDescription }
 */
function drawer({ title, description, body, footer, wide, onClose, beforeClose } = {}) {
  const titleId = nextId('drw');
  const titleEl = el('h2', { class: 'drawer-title', id: titleId, text: title || '' });
  const descEl = el('p', { class: 'drawer-desc', text: description || '', hidden: !description });
  const closeBtn = el('button', { type: 'button', class: 'icon-btn', 'aria-label': t('close') }, icon('x'));
  const bodyEl = el('div', { class: 'drawer-body' });
  if (body) bodyEl.append(body);
  const foot = el('div', { class: 'drawer-foot' });
  if (footer) appendAll(foot, [footer]);
  const panel = el('aside', { class: 'drawer' + (wide ? ' is-wide' : ''), role: 'dialog', 'aria-modal': 'true', 'aria-labelledby': titleId },
    el('div', { class: 'drawer-head' }, el('div', { class: 'drawer-head-text' }, titleEl, descEl), closeBtn), bodyEl, foot);
  const scrim = el('div', { class: 'scrim' });
  const wrap = el('div', { class: 'drawer-wrap' }, scrim, panel);
  const opener = document.activeElement;
  $('layer').append(wrap);
  requestAnimationFrame(() => { scrim.classList.add('is-open'); panel.classList.add('is-open'); });
  const untrap = trapFocus(panel);
  let closed = false;
  const attempt = async () => {
    if (beforeClose) { const ok = await beforeClose(); if (ok === false) return; }
    close(true);
  };
  const dropEscape = onEscape(attempt);
  const forced = () => close(true);
  const close = (force) => {
    if (closed) return;
    if (!force && beforeClose) { attempt(); return; }
    closed = true;
    untrap();
    dropEscape();
    transient.delete(forced);
    scrim.classList.remove('is-open');
    panel.classList.remove('is-open');
    setTimeout(() => wrap.remove(), reduceMotion() ? 0 : 260);
    if (opener && opener.focus && document.contains(opener)) opener.focus({ preventScroll: true });
    if (onClose) onClose();
  };
  transient.add(forced);
  scrim.addEventListener('click', attempt);
  closeBtn.addEventListener('click', attempt);
  setTimeout(() => { const first = bodyEl.querySelector('input, textarea, [contenteditable="true"], select, button') || closeBtn; first.focus({ preventScroll: true }); }, 30);
  return {
    el: panel, body: bodyEl, foot, close: (force = true) => close(force),
    setTitle(text) { titleEl.textContent = text; },
    setDescription(text) { descEl.textContent = text || ''; descEl.hidden = !text; },
  };
}
/** toast(text, { tone: 'info'|'ok'|'warn'|'error', action: { label, onClick }, duration }) → { close } */
function toast(text, opts = {}) {
  const box = $('toasts');
  const tone = opts.tone || 'info';
  const glyph = { info: 'info', ok: 'check', warn: 'warning', error: 'alert-circle' }[tone] || 'info';
  let closed = false;
  const node = el('div', { class: 'toast toast-' + tone, role: tone === 'error' ? 'alert' : 'status' },
    icon(glyph), el('div', { class: 'toast-text', text: String(text || '') }),
    opts.action ? el('button', { type: 'button', class: 'toast-action', text: opts.action.label, on: { click: () => { close(); opts.action.onClick(); } } }) : null,
    el('button', { type: 'button', class: 'toast-close', 'aria-label': t('close'), on: { click: () => close() } }, icon('x')));
  box.append(node);
  while (box.children.length > 3) box.firstElementChild.remove();
  requestAnimationFrame(() => node.classList.add('is-open'));
  let remaining = opts.duration || Math.min(9000, 3200 + String(text || '').length * 45);
  let started = Date.now();
  let timer = setTimeout(close, remaining);
  const pause = () => { clearTimeout(timer); remaining -= Date.now() - started; };
  const resume = () => { started = Date.now(); clearTimeout(timer); timer = setTimeout(close, Math.max(1500, remaining)); };
  const visibility = () => (document.visibilityState === 'hidden' ? pause() : resume());
  node.addEventListener('pointerenter', pause);
  node.addEventListener('pointerleave', resume);
  document.addEventListener('visibilitychange', visibility);
  function close() {
    if (closed) return;
    closed = true;
    clearTimeout(timer);
    document.removeEventListener('visibilitychange', visibility);
    node.classList.remove('is-open');
    node.classList.add('is-closing');
    setTimeout(() => node.remove(), reduceMotion() ? 0 : 160);
  }
  return { close };
}

// ------------------------------------------------------- components ----
/** button({ label, icon, kind: 'primary'|'secondary'|'ghost'|'danger'|'danger-ghost'|'link', size: 'sm'|'lg', href, external, onClick, title, disabled, type, block }) → <button>|<a> */
function button(opts = {}) {
  const cls = ['btn', 'btn-' + (opts.kind || 'secondary'), opts.size ? 'btn-' + opts.size : '', opts.block ? 'btn-block' : '', opts.className || ''].filter(Boolean).join(' ');
  const inner = [opts.icon ? icon(opts.icon) : null, opts.label ? el('span', { text: opts.label }) : null, opts.iconRight ? icon(opts.iconRight) : null];
  if (opts.href) {
    return el('a', { class: cls, href: opts.href, target: opts.external ? '_blank' : null, rel: opts.external ? 'noopener noreferrer' : null, title: opts.title, 'aria-label': opts.ariaLabel, on: { click: opts.onClick } }, inner);
  }
  return el('button', { type: opts.type || 'button', class: cls, title: opts.title, disabled: opts.disabled, 'aria-label': opts.ariaLabel, on: { click: opts.onClick } }, inner);
}
/** iconButton({ icon, label, onClick, size: 'sm', pressed }) → <button> */
function iconButton(opts = {}) {
  return el('button', { type: 'button', class: 'icon-btn' + (opts.size ? ' icon-btn-' + opts.size : '') + (opts.className ? ' ' + opts.className : ''), 'aria-label': opts.label, title: opts.title === false ? null : opts.label, 'aria-pressed': opts.pressed === undefined ? null : String(!!opts.pressed), disabled: opts.disabled, on: { click: opts.onClick } }, icon(opts.icon));
}
/** busy(buttonEl, promise) → the promise; the button waits meanwhile. */
async function busy(node, promise) {
  node.classList.add('is-busy');
  node.disabled = true;
  try { return await promise; } finally { node.classList.remove('is-busy'); node.disabled = false; }
}
/** switch({ checked, onChange(v), label, disabled }) → { el, get, set, setDisabled, setBusy, focus } */
function switchControl({ checked = false, onChange, label, labelledby, disabled } = {}) {
  let value = !!checked;
  const node = el('button', { type: 'button', role: 'switch', class: 'switch', 'aria-checked': String(value), 'aria-label': label || null, 'aria-labelledby': labelledby || null, disabled });
  const self = {
    el: node,
    get: () => value,
    set(v) { value = !!v; node.setAttribute('aria-checked', String(value)); },
    setDisabled(d) { node.disabled = !!d; },
    setBusy(b) { node.classList.toggle('is-busy', !!b); node.setAttribute('aria-busy', String(!!b)); },
    focus: () => node.focus(),
  };
  node.addEventListener('click', () => { self.set(!value); if (onChange) onChange(value); });
  return self;
}
/** segmented({ options: [{ value, label, icon, disabled }], value, onChange(v), label }) → { el, get, set, setDisabled } */
function segmented({ options = [], value, onChange, label, disabled } = {}) {
  let current = value;
  const box = el('div', { class: 'segmented', role: 'radiogroup', 'aria-label': label || null });
  const buttons = options.map((option, index) => {
    const b = el('button', { type: 'button', role: 'radio', 'aria-checked': 'false', tabIndex: -1, disabled: option.disabled || disabled, title: option.title || null },
      option.icon ? icon(option.icon) : null, el('span', { text: option.label }));
    b.addEventListener('click', () => choose(index, true));
    b.addEventListener('keydown', (event) => {
      const step = event.key === 'ArrowRight' || event.key === 'ArrowDown' ? 1 : event.key === 'ArrowLeft' || event.key === 'ArrowUp' ? -1 : 0;
      if (!step) return;
      event.preventDefault();
      for (let k = 1; k <= options.length; k += 1) {
        const j = (index + step * k + options.length * k) % options.length;
        if (!buttons[j].disabled) { choose(j, true); buttons[j].focus(); break; }
      }
    });
    box.append(b);
    return b;
  });
  function sync() {
    let focusable = false;
    buttons.forEach((b, i) => {
      const on = same(options[i].value, current);
      b.setAttribute('aria-checked', String(on));
      b.tabIndex = on ? 0 : -1;
      focusable = focusable || on;
    });
    if (!focusable && buttons[0]) buttons[0].tabIndex = 0;
  }
  function choose(index, fire) {
    const v = options[index].value;
    if (same(v, current)) return;
    current = v;
    sync();
    if (fire && onChange) onChange(v);
  }
  sync();
  return {
    el: box, get: () => current,
    set(v) { current = v; sync(); },
    setDisabled(d) { box.classList.toggle('is-disabled', !!d); buttons.forEach((b, i) => { b.disabled = !!d || !!options[i].disabled; }); },
  };
}
/** radioCards({ options: [{ value, label, description, disabled }], value, onChange(v), label }) → { el, get, set, setDisabled } */
function radioCards({ options = [], value, onChange, label } = {}) {
  let current = value;
  const box = el('div', { class: 'radio-cards', role: 'radiogroup', 'aria-label': label || null });
  const cards = options.map((option, index) => {
    const b = el('button', { type: 'button', role: 'radio', class: 'radio-card', disabled: option.disabled },
      el('strong', { text: option.label }), option.description ? el('span', { text: option.description }) : null);
    b.addEventListener('click', () => { if (same(option.value, current)) return; current = option.value; sync(); if (onChange) onChange(current); });
    b.addEventListener('keydown', (event) => {
      const step = event.key === 'ArrowRight' || event.key === 'ArrowDown' ? 1 : event.key === 'ArrowLeft' || event.key === 'ArrowUp' ? -1 : 0;
      if (!step) return;
      event.preventDefault();
      const next = cards[(index + step + cards.length) % cards.length];
      next.focus();
      next.click();
    });
    box.append(b);
    return b;
  });
  function sync() { cards.forEach((b, i) => { const on = same(options[i].value, current); b.setAttribute('aria-checked', String(on)); b.tabIndex = on ? 0 : -1; }); if (!cards.some((b) => b.tabIndex === 0) && cards[0]) cards[0].tabIndex = 0; }
  sync();
  return { el: box, get: () => current, set(v) { current = v; sync(); }, setDisabled(d) { cards.forEach((b, i) => { b.disabled = !!d || !!options[i].disabled; }); } };
}
/**
 * select({ options: [{ value, label, hint, group, disabled }], value, onChange(v), placeholder,
 *   searchable (default: more than 8 options), label }) → { el, get, set, setOptions, setDisabled, focus }
 */
function select({ options = [], value = null, onChange, placeholder, searchable, label, disabled } = {}) {
  let list = options;
  let current = value;
  let pop = null;
  const valueEl = el('span', { class: 'select-value' });
  const trigger = el('button', { type: 'button', class: 'select-trigger', 'aria-haspopup': 'listbox', 'aria-expanded': 'false', 'aria-label': label || null, disabled }, valueEl, icon('chevrons-up-down'));
  const wrap = el('div', { class: 'select' }, trigger);
  function sync() {
    const chosen = list.find((o) => same(o.value, current));
    valueEl.textContent = chosen ? chosen.label : (placeholder || t('choose'));
    valueEl.classList.toggle('is-placeholder', !chosen);
  }
  function open() {
    if (pop) { pop.close(); return; }
    const search = searchable === undefined ? list.length > 8 : searchable;
    const input = search ? el('input', { class: 'input', type: 'search', placeholder: t('search'), autocomplete: 'off', spellcheck: false, 'aria-label': t('search') }) : null;
    const box = el('div', { class: 'listbox-options', role: 'listbox' });
    const content = el('div', { class: 'listbox' }, input ? el('div', { class: 'listbox-search' }, input) : null, box);
    let shown = [];
    let active = -1;
    const setActive = (i, focus) => {
      active = i;
      for (const b of box.querySelectorAll('.option')) b.classList.toggle('is-active', Number(b.dataset.i) === i);
      const b = box.querySelector('.option[data-i="' + i + '"]');
      if (b) { b.scrollIntoView({ block: 'nearest' }); if (focus) b.focus({ preventScroll: true }); }
    };
    const choose = (option) => {
      if (!option || option.disabled) return;
      pop.close();
      trigger.focus();
      if (same(option.value, current)) return;
      current = option.value;
      sync();
      if (onChange) onChange(option.value);
    };
    const draw = () => {
      const q = input ? input.value.trim().toLowerCase() : '';
      box.textContent = '';
      shown = list.filter((o) => !q || String(o.label).toLowerCase().includes(q) || String(o.value).toLowerCase().includes(q) || String(o.hint || '').toLowerCase().includes(q));
      let group = null;
      shown.forEach((option, i) => {
        if (option.group && option.group !== group) { group = option.group; box.append(el('div', { class: 'listbox-group', text: group })); }
        const b = el('button', { type: 'button', class: 'option', role: 'option', 'aria-selected': String(same(option.value, current)), disabled: option.disabled, tabIndex: -1, dataset: { i: String(i) } },
          icon('check', 'option-check'), el('span', { class: 'option-text', text: option.label }), option.hint ? el('span', { class: 'option-hint', text: option.hint }) : null);
        b.addEventListener('click', () => choose(option));
        b.addEventListener('pointermove', () => { if (active !== i) setActive(i, false); });
        box.append(b);
      });
      if (!shown.length) box.append(el('div', { class: 'listbox-empty', text: t('no_match') }));
      const at = shown.findIndex((o) => same(o.value, current));
      setActive(at >= 0 ? at : 0, false);
    };
    content.addEventListener('keydown', (event) => {
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault();
        if (!shown.length) return;
        const step = event.key === 'ArrowDown' ? 1 : -1;
        let i = active;
        for (let k = 0; k < shown.length; k += 1) { i = (i + step + shown.length) % shown.length; if (!shown[i].disabled) break; }
        setActive(i, !input);
      } else if (event.key === 'Enter' && !event.isComposing) {
        event.preventDefault();
        choose(shown[active]);
      } else if (event.key === 'Tab') {
        pop.close();
      }
    });
    trigger.setAttribute('aria-expanded', 'true');
    pop = popover(trigger, content, { width: 'anchor', onClose: () => { pop = null; trigger.setAttribute('aria-expanded', 'false'); } });
    draw();
    pop.place();
    if (input) { input.addEventListener('input', draw); input.focus({ preventScroll: true }); }
    else { const b = box.querySelector('.option.is-active'); if (b) b.focus({ preventScroll: true }); }
  }
  trigger.addEventListener('click', open);
  trigger.addEventListener('keydown', (event) => { if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && !pop) { event.preventDefault(); open(); } });
  sync();
  return {
    el: wrap, get: () => current,
    set(v) { current = v; sync(); },
    setOptions(next) { list = next || []; sync(); },
    setDisabled(d) { trigger.disabled = !!d; },
    focus: () => trigger.focus(),
  };
}
function presetsOf(presets, label) {
  return (presets || []).map((p) => (p !== null && typeof p === 'object' ? { value: p.value, label: pick(p.label) } : { value: p, label: label(p) }));
}
function chipRow(items, onPick) {
  const row = el('div', { class: 'chips', role: 'group' });
  const chips = items.map((item) => {
    const b = el('button', { type: 'button', class: 'chip', 'aria-pressed': 'false', text: item.label });
    b.addEventListener('click', () => onPick(item.value));
    row.append(b);
    return b;
  });
  return { el: row, sync(value) { chips.forEach((b, i) => b.setAttribute('aria-pressed', String(same(items[i].value, value)))); } };
}
/**
 * number({ value, min, max, unit, presets: [n | { value, label }], placeholder, onChange(n), onInvalid(message) })
 *   → { el, get, set, focus } — commits on blur, Enter, or a preset.
 */
function number({ value = null, min, max, unit, presets, placeholder, onChange, onInvalid } = {}) {
  let current = value;
  const input = el('input', { class: 'input', type: 'text', inputmode: 'numeric', autocomplete: 'off', placeholder: placeholder || '', 'aria-label': unit || null });
  const box = el('div', { class: 'input-affix' }, input, unit ? el('span', { class: 'affix', text: unit }) : null);
  const items = presetsOf(presets, (p) => (unit ? p + ' ' + unit : String(p)));
  const chips = items.length ? chipRow(items, (v) => { current = Number(v); show(); if (onChange) onChange(current); }) : null;
  const wrap = el('div', { class: 'number' }, box, chips ? chips.el : null);
  const invalid = (message) => { box.classList.add('is-invalid'); if (onInvalid) onInvalid(message); else toast(message, { tone: 'warn' }); };
  function show() {
    input.value = current === null || current === undefined ? '' : String(current);
    box.classList.remove('is-invalid');
    if (chips) chips.sync(current);
  }
  function commit() {
    const raw = input.value.trim().replace(/[,\s]/g, '');
    if (raw === '') { show(); return; }
    const n = Number(raw);
    if (!Number.isFinite(n) || !Number.isInteger(n)) { invalid(t('not_number')); return; }
    if ((min !== undefined && min !== null && n < min) || (max !== undefined && max !== null && n > max)) { invalid(t('range', { min: fmt.number(min ?? 0), max: fmt.number(max ?? n) })); return; }
    if (onInvalid) onInvalid(null);
    if (same(n, current)) { show(); return; }
    current = n;
    show();
    if (onChange) onChange(n);
  }
  input.addEventListener('blur', commit);
  input.addEventListener('input', () => box.classList.remove('is-invalid'));
  input.addEventListener('keydown', (event) => {
    if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); commit(); }
    else if (event.key === 'Escape' && input.value !== String(current ?? '')) { event.stopPropagation(); show(); }
  });
  show();
  return { el: wrap, get: () => current, set(v) { current = v; show(); }, focus: () => input.focus() };
}
const DURATION_UNITS = [['d', 86400], ['h', 3600], ['m', 60], ['s', 1]];
/**
 * duration({ value: seconds, min, max, presets: [seconds], zeroLabel, units: ['s','m','h','d'], onChange(seconds), onInvalid })
 *   → { el, get, set, focus }
 */
function duration({ value = 0, min = 0, max, presets, zeroLabel, units = ['s', 'm', 'h', 'd'], onChange, onInvalid } = {}) {
  let current = Number(value) || 0;
  const allowed = DURATION_UNITS.filter(([u]) => units.includes(u));
  const unitOf = (seconds) => {
    if (!seconds) return allowed.find(([u]) => u === 'm') || allowed[allowed.length - 1];
    return allowed.find(([, size]) => seconds % size === 0) || allowed[allowed.length - 1];
  };
  let unit = unitOf(current);
  const input = el('input', { class: 'input', type: 'text', inputmode: 'numeric', autocomplete: 'off' });
  const unitSelect = el('select', { class: 'affix', 'aria-label': t('unit_m') });
  for (const [u] of allowed.slice().reverse()) unitSelect.append(el('option', { value: u, text: t('unit_' + u) }));
  const box = el('div', { class: 'input-affix' }, input, el('span', { class: 'affix-select' }, unitSelect, icon('chevron-down')));
  const items = presetsOf(presets, (p) => (Number(p) === 0 && zeroLabel ? pick(zeroLabel) : fmt.duration(p)));
  const chips = items.length ? chipRow(items, (v) => { current = Number(v); unit = unitOf(current); show(); if (onChange) onChange(current); }) : null;
  const wrap = el('div', { class: 'number' }, box, chips ? chips.el : null);
  const invalid = (message) => { box.classList.add('is-invalid'); if (onInvalid) onInvalid(message); else toast(message, { tone: 'warn' }); };
  function show() {
    input.value = String(Math.round(current / unit[1] * 100) / 100);
    unitSelect.value = unit[0];
    box.classList.remove('is-invalid');
    if (chips) chips.sync(current);
  }
  function commit() {
    const raw = input.value.trim().replace(/[,\s]/g, '');
    if (raw === '') { show(); return; }
    const n = Number(raw);
    if (!Number.isFinite(n) || n < 0) { invalid(t('not_number')); return; }
    const seconds = Math.round(n * unit[1]);
    if (seconds < min || (max !== undefined && max !== null && seconds > max)) {
      invalid(t('range_time', { min: fmt.duration(min), max: fmt.duration(max ?? seconds) }));
      return;
    }
    if (onInvalid) onInvalid(null);
    if (seconds === current) { show(); return; }
    current = seconds;
    show();
    if (onChange) onChange(seconds);
  }
  input.addEventListener('blur', commit);
  input.addEventListener('input', () => box.classList.remove('is-invalid'));
  input.addEventListener('keydown', (event) => { if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); commit(); } });
  unitSelect.addEventListener('change', () => { unit = allowed.find(([u]) => u === unitSelect.value) || unit; commit(); });
  show();
  return { el: wrap, get: () => current, set(v) { current = Number(v) || 0; unit = unitOf(current); show(); }, focus: () => input.focus() };
}
/** clock({ value: 'HH:MM', presets: ['22:00'], onChange('HH:MM'), onInvalid }) → { el, get, set, focus } — 24-hour, typed as 2330 or 23:30. */
function clock({ value = '', presets, onChange, onInvalid } = {}) {
  let current = value || '';
  const input = el('input', { class: 'input clock-input', type: 'text', inputmode: 'numeric', autocomplete: 'off', placeholder: 'HH:MM', maxlength: 5, spellcheck: false, 'aria-label': 'HH:MM' });
  const box = el('div', { class: 'input-wrap' }, icon('clock'), input);
  const items = presetsOf(presets, (p) => String(p));
  const chips = items.length ? chipRow(items, (v) => { set(String(v)); if (onChange) onChange(current); }) : null;
  const wrap = el('div', { class: 'clock' }, box, chips ? chips.el : null);
  function set(v) { current = v || ''; input.value = current; input.classList.remove('is-invalid'); if (chips) chips.sync(current); }
  function parse(raw) {
    const digits = String(raw).replace(/[^0-9]/g, '');
    if (!digits) return null;
    let h;
    let m;
    if (/:/.test(raw)) { const [a, b = '0'] = String(raw).split(':'); h = Number(a.replace(/\D/g, '')); m = Number(b.replace(/\D/g, '') || 0); }
    else if (digits.length <= 2) { h = Number(digits); m = 0; }
    else { h = Number(digits.slice(0, digits.length - 2)); m = Number(digits.slice(-2)); }
    if (!(h >= 0 && h <= 23 && m >= 0 && m <= 59)) return null;
    return String(h).padStart(2, '0') + ':' + String(m).padStart(2, '0');
  }
  function commit() {
    if (input.value.trim() === '') { set(current); return; }
    const v = parse(input.value);
    if (!v) { input.classList.add('is-invalid'); if (onInvalid) onInvalid(t('clock_bad')); else toast(t('clock_bad'), { tone: 'warn' }); return; }
    if (onInvalid) onInvalid(null);
    if (v === current) { set(current); return; }
    set(v);
    if (onChange) onChange(current);
  }
  input.addEventListener('blur', commit);
  input.addEventListener('input', () => input.classList.remove('is-invalid'));
  input.addEventListener('keydown', (event) => {
    if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); commit(); }
    else if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
      event.preventDefault();
      const v = parse(input.value) || current || '00:00';
      let [h, m] = v.split(':').map(Number);
      h = (h + (event.key === 'ArrowUp' ? 1 : 23)) % 24;
      input.value = String(h).padStart(2, '0') + ':' + String(m).padStart(2, '0');
    }
  });
  set(current);
  return { el: wrap, get: () => current, set, focus: () => input.focus() };
}
/** text({ value, placeholder, maxlength, clearable, icon, type, onChange(v|null) }) → { el, input, get, set, focus } — commits on blur or Enter; the clear button sends null. */
function textInput({ value = '', placeholder, maxlength, clearable, icon: glyph, type = 'text', onChange, onInput, width } = {}) {
  let current = value ?? '';
  const input = el('input', { class: 'input', type, value: current, placeholder: placeholder || '', maxlength: maxlength || null, autocomplete: 'off', spellcheck: false });
  const clear = clearable ? iconButton({ icon: 'x', label: t('remove'), size: 'sm', className: 'input-clear', onClick: () => { input.value = ''; current = ''; sync(); if (onChange) onChange(null); } }) : null;
  const wrap = el('div', { class: 'input-wrap' }, glyph ? icon(glyph) : null, input, clear);
  if (width) wrap.style.width = width;
  function sync() { if (clear) clear.hidden = !input.value; }
  function commit() { if (input.value === current) return; current = input.value; sync(); if (onChange) onChange(current); }
  input.addEventListener('blur', commit);
  input.addEventListener('input', () => { sync(); if (onInput) onInput(input.value); });
  input.addEventListener('keydown', (event) => {
    if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); commit(); }
    else if (event.key === 'Escape' && input.value !== current) { event.stopPropagation(); input.value = current; sync(); }
  });
  sync();
  return { el: wrap, input, get: () => input.value, set(v) { current = v ?? ''; input.value = current; sync(); }, focus: () => input.focus() };
}
/** textarea({ value, rows, placeholder, maxlength, onInput(v), onChange(v) }) → { el, input, get, set, focus } — grows with its text. */
function textarea({ value = '', rows = 4, placeholder, maxlength, onInput, onChange, mono } = {}) {
  let current = value ?? '';
  const area = el('textarea', { class: 'textarea', rows, placeholder: placeholder || '', maxlength: maxlength || null });
  if (mono) area.style.fontFamily = 'var(--mono)';
  area.value = current;
  const counter = maxlength ? el('span', { class: 'counter' }) : null;
  const wrap = el('div', {}, area, counter ? el('div', { class: 'field-actions' }, counter) : null);
  const grow = () => { area.style.height = 'auto'; area.style.height = Math.min(area.scrollHeight + 2, 640) + 'px'; };
  const count = () => { if (counter) { counter.textContent = area.value.length + ' / ' + maxlength; counter.classList.toggle('is-over', area.value.length > maxlength); } };
  area.addEventListener('input', () => { grow(); count(); if (onInput) onInput(area.value); });
  area.addEventListener('blur', () => { if (area.value !== current) { current = area.value; if (onChange) onChange(current); } });
  requestAnimationFrame(grow);
  count();
  return { el: wrap, input: area, get: () => area.value, set(v) { current = v ?? ''; area.value = current; grow(); count(); }, focus: () => area.focus() };
}
/** lines({ value: [strings], placeholder, onChange([strings]) }) → { el, get, set } — tags; a pasted block becomes one item per line. */
function lines({ value = [], placeholder, onChange, maxItems } = {}) {
  let items = Array.isArray(value) ? value.map(String) : [];
  let textMode = false;
  const input = el('input', { class: 'lines-input', placeholder: placeholder || t('lines_ph'), autocomplete: 'off', spellcheck: false, 'aria-label': placeholder || t('lines_ph') });
  const box = el('div', { class: 'lines-box' });
  const area = el('textarea', { class: 'textarea lines-textarea', hidden: true, spellcheck: false });
  const count = el('span', { class: 'counter' });
  const modeBtn = el('button', { type: 'button', class: 'btn btn-link' });
  const clearBtn = el('button', { type: 'button', class: 'btn btn-link' , text: t('lines_clear') });
  const wrap = el('div', { class: 'lines' }, box, area, el('div', { class: 'lines-foot' }, count, el('span', { class: 'spacer' }), modeBtn, clearBtn));
  const emit = () => { count.textContent = t('lines_count', { n: items.length }); clearBtn.hidden = !items.length; if (onChange) onChange(items.slice()); };
  const parse = (text) => {
    const seen = new Set();
    const out = [];
    for (const raw of String(text).split(/\r?\n/)) { const v = raw.trim(); if (v && !seen.has(v)) { seen.add(v); out.push(v); } }
    return out;
  };
  function add(text) {
    let changed = false;
    for (const v of parse(text)) {
      if (items.includes(v)) continue;
      if (maxItems && items.length >= maxItems) break;
      items.push(v);
      changed = true;
    }
    if (changed) { draw(); emit(); }
  }
  function draw() {
    // Redrawing takes the input out of the box: give it its focus back.
    const focused = document.activeElement === input;
    box.textContent = '';
    items.forEach((item, index) => {
      const word = el('span', { class: 'lines-word', text: item, title: item });
      word.addEventListener('click', () => { items.splice(index, 1); draw(); emit(); input.value = item; input.focus(); });
      box.append(el('span', { class: 'lines-tag' }, word, el('button', { type: 'button', 'aria-label': t('remove') + '：' + item, on: { click: () => { items.splice(index, 1); draw(); emit(); input.focus(); } } }, icon('x'))));
    });
    box.append(input);
    if (focused) input.focus();
    count.textContent = t('lines_count', { n: items.length });
    clearBtn.hidden = !items.length;
    modeBtn.textContent = textMode ? t('lines_tag_mode') : t('lines_text_mode');
  }
  input.addEventListener('keydown', (event) => {
    if (event.isComposing) return;
    if (event.key === 'Enter') { event.preventDefault(); add(input.value); input.value = ''; }
    else if (event.key === 'Backspace' && !input.value && items.length) { event.preventDefault(); input.value = items.pop(); draw(); emit(); input.focus(); }
  });
  input.addEventListener('paste', (event) => {
    const text = (event.clipboardData || window.clipboardData).getData('text');
    if (!/\r?\n/.test(text)) return;
    event.preventDefault();
    add(input.value + text);
    input.value = '';
  });
  input.addEventListener('blur', () => { if (input.value.trim()) { add(input.value); input.value = ''; } });
  box.addEventListener('click', (event) => { if (event.target === box) input.focus(); });
  area.addEventListener('input', () => { items = parse(area.value); count.textContent = t('lines_count', { n: items.length }); if (onChange) onChange(items.slice()); });
  modeBtn.addEventListener('click', () => {
    textMode = !textMode;
    if (textMode) { area.value = items.join('\n'); area.hidden = false; box.hidden = true; area.focus(); }
    else { area.hidden = true; box.hidden = false; draw(); }
    modeBtn.textContent = textMode ? t('lines_tag_mode') : t('lines_text_mode');
  });
  clearBtn.addEventListener('click', async () => {
    if (!(await confirmDialog({ title: t('lines_clear_title'), text: t('lines_clear_text'), confirm: t('lines_clear'), tone: 'danger' }))) return;
    items = [];
    area.value = '';
    draw();
    emit();
  });
  draw();
  return { el: wrap, get: () => items.slice(), set(v) { items = Array.isArray(v) ? v.map(String) : []; area.value = items.join('\n'); draw(); } };
}
/**
 * richtext({ value: { text, entities, html }, placeholder, maxLength, variables: [{ token, label }],
 *   onInput({ text, entities }) }) → { el, editor, get, set, setMax, focus, insert(text) }
 * Bold, italic, underline, strikethrough, monospace, spoiler, link, quote;
 * offsets in UTF-16 units, as Telegram counts.
 */
function richtext({ value = {}, placeholder, maxLength = 4096, variables = [], onInput } = {}) {
  let limit = maxLength;
  const editor = el('div', { class: 'rt-editor', contentEditable: 'true', role: 'textbox', 'aria-multiline': 'true', spellcheck: true, 'data-placeholder': placeholder || t('rt_ph') });
  const toolbar = el('div', { class: 'rt-toolbar', role: 'toolbar' });
  const counter = el('span', { class: 'counter' });
  const hint = el('span', {});
  const foot = el('div', { class: 'rt-foot' }, hint, el('span', { class: 'spacer' }), counter);
  const wrap = el('div', { class: 'rt' }, toolbar, editor, foot);
  let saved = null;
  const tools = [
    ['bold', 'bold', 'rt_bold', isMac ? '⌘B' : 'Ctrl+B'], ['italic', 'italic', 'rt_italic', isMac ? '⌘I' : 'Ctrl+I'],
    ['underline', 'underline', 'rt_underline', isMac ? '⌘U' : 'Ctrl+U'], ['strike', 'strike', 'rt_strike'], '|',
    ['code', 'code', 'rt_code'], ['spoiler', 'spoiler', 'rt_spoiler'], ['link', 'link', 'rt_link', isMac ? '⌘K' : 'Ctrl+K'], ['quote', 'quote', 'rt_quote'], '|',
    ['clear', 'clear-format', 'rt_clear'],
  ];
  for (const tool of tools) {
    if (tool === '|') { toolbar.append(el('span', { class: 'sep', 'aria-hidden': 'true' })); continue; }
    const [cmd, glyph, key, keys] = tool;
    const label = t(key) + (keys ? '  ' + keys : '');
    toolbar.append(el('button', { type: 'button', class: 'icon-btn', title: label, 'aria-label': t(key), dataset: { cmd } }, icon(glyph)));
  }
  if (variables && variables.length) {
    const varsBtn = el('button', { type: 'button', class: 'btn btn-ghost btn-sm rt-vars', 'aria-haspopup': 'menu' }, icon('at'), el('span', { text: t('rt_vars') }));
    varsBtn.addEventListener('click', () => {
      menu(varsBtn, variables.map((v) => ({ label: v.token, hint: pick(v.label), onClick: () => insert(v.token) })), { placement: 'bottom-end' });
    });
    toolbar.append(varsBtn);
  }
  toolbar.addEventListener('mousedown', (event) => { if (event.target.closest('[data-cmd]')) event.preventDefault(); });
  toolbar.addEventListener('click', (event) => {
    const b = event.target.closest('[data-cmd]');
    if (b) run(b.dataset.cmd);
  });
  function within(range) { return range && editor.contains(range.commonAncestorContainer); }
  function currentRange() {
    const selection = getSelection();
    if (!selection.rangeCount) return null;
    const range = selection.getRangeAt(0);
    return within(range) ? range : null;
  }
  function restore() {
    if (!saved) return false;
    editor.focus({ preventScroll: true });
    const selection = getSelection();
    selection.removeAllRanges();
    selection.addRange(saved);
    return true;
  }
  let attached = false;
  const onSelection = () => {
    if (!editor.isConnected) { if (attached) document.removeEventListener('selectionchange', onSelection); return; }
    attached = true;
    const r = currentRange();
    if (r) saved = r.cloneRange();
  };
  document.addEventListener('selectionchange', onSelection);
  function enclosing(range, test) {
    let node = range.commonAncestorContainer;
    while (node && node !== editor) { if (node.nodeType === 1 && test(node)) return node; node = node.parentNode; }
    return null;
  }
  function unwrap(node) {
    const parent = node.parentNode;
    while (node.firstChild) parent.insertBefore(node.firstChild, node);
    parent.removeChild(node);
  }
  function toggleWrap(tag, className) {
    const range = currentRange();
    if (!range || range.collapsed) { toast(t('rt_select_first'), { tone: 'info' }); return; }
    const found = enclosing(range, (n) => n.tagName === tag.toUpperCase() && (!className || n.classList.contains(className)));
    if (found) { unwrap(found); changed(); return; }
    const node = document.createElement(tag);
    if (className) node.className = className;
    node.appendChild(range.extractContents());
    range.insertNode(node);
    const selection = getSelection();
    selection.removeAllRanges();
    const fresh = document.createRange();
    fresh.selectNodeContents(node);
    selection.addRange(fresh);
    changed();
  }
  async function link() {
    const range = currentRange() || saved;
    if (!range || range.collapsed) { toast(t('rt_select_first'), { tone: 'info' }); return; }
    const kept = range.cloneRange();
    const existing = enclosing(kept, (n) => n.tagName === 'A');
    const url = await promptDialog({ title: t('rt_link_title'), label: t('rt_link_label'), value: existing ? existing.getAttribute('href') : 'https://', placeholder: 'https://', type: 'url',
      validate: (v) => (!v || SAFE_LINK.test(v) ? null : t('rt_link_bad')) });
    if (url === null) return;
    saved = kept;
    restore();
    if (!url) { if (existing) unwrap(existing); else document.execCommand('unlink'); }
    else document.execCommand('createLink', false, url);
    changed();
  }
  function run(cmd) {
    if (cmd !== 'link' && !currentRange()) restore();
    if (cmd === 'bold' || cmd === 'italic' || cmd === 'underline') document.execCommand(cmd);
    else if (cmd === 'strike') document.execCommand('strikeThrough');
    else if (cmd === 'code') toggleWrap('code');
    else if (cmd === 'spoiler') toggleWrap('span', 'tg-spoiler');
    else if (cmd === 'quote') toggleWrap('blockquote');
    else if (cmd === 'link') { link(); return; }
    else if (cmd === 'clear') { const { text } = serialize(editor); editor.textContent = ''; drawEntities(editor, text, [], 'editor'); }
    changed();
  }
  function insert(text) {
    if (!currentRange()) { if (!restore()) { editor.focus(); const r = document.createRange(); r.selectNodeContents(editor); r.collapse(false); const s = getSelection(); s.removeAllRanges(); s.addRange(r); } }
    document.execCommand('insertText', false, text);
    changed();
  }
  function measure() {
    const value = serialize(editor);
    editor.classList.toggle('is-empty', !value.text);
    counter.textContent = value.text.length + ' / ' + limit;
    const over = value.text.length > limit;
    counter.classList.toggle('is-over', over);
    wrap.classList.toggle('is-invalid', over);
    hint.textContent = over ? t('rt_over', { n: limit }) : '';
    return value;
  }
  function changed() {
    const value = measure();
    if (onInput) onInput(value);
    return value;
  }
  editor.addEventListener('input', changed);
  editor.addEventListener('keydown', (event) => {
    const mod = isMac ? event.metaKey : event.ctrlKey;
    if (event.key === 'Enter' && !event.isComposing && !mod) { event.preventDefault(); document.execCommand('insertLineBreak'); }
    else if (mod && event.key.toLowerCase() === 'k') { event.preventDefault(); link(); }
    else if (mod && event.shiftKey && event.key.toLowerCase() === 'x') { event.preventDefault(); run('strike'); }
  });
  editor.addEventListener('paste', (event) => {
    event.preventDefault();
    const text = (event.clipboardData || window.clipboardData).getData('text/plain');
    document.execCommand('insertText', false, text);
  });
  editor.addEventListener('drop', (event) => {
    const text = event.dataTransfer && event.dataTransfer.getData('text/plain');
    if (!text) return;
    event.preventDefault();
    document.execCommand('insertText', false, text);
  });
  function set(v) {
    editor.textContent = '';
    const val = v || {};
    if (val.html) drawHtml(editor, val.text || '', 'editor');
    else drawEntities(editor, val.text || '', val.entities || [], 'editor');
    measure();
  }
  set(value);
  return {
    el: wrap, editor,
    get: () => serialize(editor),
    set,
    setMax(n) { if (n !== limit) { limit = n; measure(); } },
    focus: () => editor.focus(),
    insert,
  };
}
const KIND_ICON = { photo: 'image', video: 'video', animation: 'video', video_note: 'video', document: 'file', audio: 'music', voice: 'music', sticker: 'smile', text: 'message', album: 'image', other: 'message' };
function fileKind(file) {
  const type = file.type || '';
  if (type === 'image/gif') return 'animation';
  if (type.startsWith('image/')) return 'photo';
  if (type.startsWith('video/')) return 'video';
  if (type.startsWith('audio/')) return 'audio';
  return 'document';
}
function acceptFor(kinds) {
  if (kinds.includes('document')) return null;
  const parts = [];
  if (kinds.includes('photo')) parts.push('image/*');
  if (kinds.includes('video')) parts.push('video/*');
  if (kinds.includes('animation')) parts.push('image/gif', 'video/mp4');
  if (kinds.includes('audio') || kinds.includes('voice')) parts.push('audio/*');
  return parts.join(',') || null;
}
function sizeText(bytes) {
  if (!bytes) return '';
  if (bytes < 1024 * 1024) return Math.max(1, Math.round(bytes / 1024)) + ' KB';
  return (bytes / 1024 / 1024).toFixed(1) + ' MB';
}
/**
 * media({ value: { kind, url, name } | null, kinds: ['photo','video','animation','document','audio'], onChange(v), onBusy(b) })
 *   → { el, get, set, isBusy } — get() is null, { keep: true, kind } for what is saved,
 *   or { upload: token, kind } for a new file (already uploaded to /api/upload).
 */
function media({ value = null, kinds = ['photo', 'video', 'animation', 'document'], onChange, onBusy } = {}) {
  let current = value ? Object.assign({ keep: true }, value) : null;
  let asFile = false;
  let busyNow = false;
  const accept = acceptFor(kinds);
  const input = el('input', { type: 'file', hidden: true, accept, tabIndex: -1 });
  const wrap = el('div', { class: 'media-field' });
  input.addEventListener('change', () => { const file = input.files && input.files[0]; input.value = ''; if (file) choose(file); });
  async function choose(file) {
    let kind = asFile ? 'document' : fileKind(file);
    if (!kinds.includes(kind)) {
      if (kinds.includes('document')) kind = 'document';
      else { toast(t('media_kind_bad'), { tone: 'warn' }); return; }
    }
    if (file.size > UPLOAD_MAX) { toast(t('err_too_large'), { tone: 'error' }); return; }
    const previous = current;
    const preview = URL.createObjectURL(file);
    current = { kind, url: preview, name: file.name, size: file.size, local: true };
    busyNow = true;
    if (onBusy) onBusy(true);
    draw();
    try {
      const answer = await api.upload(file, kind);
      current = { kind: answer.kind || kind, upload: answer.token, url: preview, name: file.name, size: file.size, local: true };
      busyNow = false;
      draw();
      if (onChange) onChange(self.get());
    } catch (error) {
      URL.revokeObjectURL(preview);
      current = previous;
      busyNow = false;
      draw();
      toast(error.message || t('err_failed'), { tone: 'error' });
    } finally {
      if (onBusy) onBusy(false);
    }
  }
  function thumb() {
    const box = el('div', { class: 'media-thumb' });
    if (current.url && (current.kind === 'photo' || current.kind === 'sticker')) box.append(el('img', { src: current.url, alt: '', loading: 'lazy' }));
    else if (current.url && (current.kind === 'video' || current.kind === 'animation')) {
      const video = el('video', { src: current.url, muted: true, playsinline: true, preload: 'metadata', loop: true });
      video.muted = true;
      box.append(video);
    } else box.append(icon(KIND_ICON[current.kind] || 'file', 'icon-lg'));
    return box;
  }
  function draw() {
    wrap.textContent = '';
    wrap.append(input);
    if (!current) {
      const zone = el('button', { type: 'button', class: 'dropzone' }, el('span', { class: 'dz-icon' }, icon('upload')),
        el('span', {}, el('strong', { text: t('media_drop') }), el('span', { text: t('media_drop_hint') })));
      zone.addEventListener('click', () => input.click());
      zone.addEventListener('dragover', (event) => { event.preventDefault(); zone.classList.add('is-over'); });
      zone.addEventListener('dragleave', () => zone.classList.remove('is-over'));
      zone.addEventListener('drop', (event) => { event.preventDefault(); zone.classList.remove('is-over'); const file = event.dataTransfer.files && event.dataTransfer.files[0]; if (file) choose(file); });
      wrap.append(zone);
      if (kinds.includes('document') && kinds.length > 1) {
        const box = el('input', { type: 'checkbox', class: 'check', checked: asFile });
        box.addEventListener('change', () => { asFile = box.checked; });
        wrap.append(el('div', { class: 'media-options' }, el('label', { class: 'check-label' }, box, t('media_as_file'))));
      }
      return;
    }
    const status = busyNow ? t('media_uploading') : current.upload ? t('media_new') : t('media_set');
    const name = current.name || t('kind_' + current.kind);
    const replace = iconButton({ icon: 'upload', label: t('media_replace'), onClick: () => input.click(), disabled: busyNow });
    const remove = iconButton({ icon: 'trash', label: t('media_remove'), disabled: busyNow, onClick: () => {
      if (current && current.local && current.url) URL.revokeObjectURL(current.url);
      current = null;
      draw();
      if (onChange) onChange(null);
    } });
    wrap.append(el('div', { class: 'media-preview' + (busyNow ? ' is-busy' : '') }, thumb(),
      el('div', { class: 'media-info' }, el('strong', { text: name, title: name }), el('span', { text: [current.name ? t('kind_' + current.kind) : null, sizeText(current.size), status].filter(Boolean).join(' · ') })),
      el('div', { class: 'media-actions' }, replace, remove)));
  }
  const self = {
    el: wrap,
    get() { if (!current) return null; if (current.upload) return { upload: current.upload, kind: current.kind, url: current.url }; return { keep: true, kind: current.kind, url: current.url }; },
    set(v) { current = v ? Object.assign({ keep: true }, v) : null; draw(); },
    isBusy: () => busyNow,
  };
  draw();
  return self;
}
const BUTTON_LINK = /^(https?:\/\/|tg:\/\/)\S+$/i;
/** Telegram's three button colors; 'none' is a button given no color on purpose. */
const BUTTON_COLORS = ['success', 'primary', 'danger'];
/**
 * buttons({ value: [[{ text, url }]], maxPerRow, maxRows, onChange(rows) }) → { el, get, set, isValid }
 * Rows of link buttons as Telegram draws them; drag (mouse) to reorder, or
 * use the arrows in a button's editor (touch, keyboard). A button's color
 * (`style`: green, blue, red, or 'none' for no color) is picked in its
 * editor; without one it takes the other buttons' color. Other keys a
 * button holds (a custom emoji) are kept.
 */
function buttons({ value = [], maxPerRow = 8, maxRows = 20, onChange } = {}) {
  let rows = (Array.isArray(value) ? value : []).map((row) => (Array.isArray(row) ? row.map((b) => Object.assign({}, b)) : [])).filter((r) => r.length);
  const rowsEl = el('div', { class: 'kb-rows' });
  const addRow = button({ label: t('kb_add_row'), icon: 'plus', kind: 'ghost', size: 'sm' });
  const coarse = window.matchMedia && window.matchMedia('(pointer: coarse)').matches;
  const wrap = el('div', { class: 'kb' }, rowsEl, el('div', { class: 'kb-foot' }, addRow, el('p', { class: 'kb-hint', text: t(coarse ? 'kb_hint_touch' : 'kb_hint') })));
  const valid = (b) => !!String(b.text || '').trim() && BUTTON_LINK.test(String(b.url || '').trim());
  const emit = () => { if (onChange) onChange(self.get()); };
  function draw() {
    rowsEl.textContent = '';
    rows.forEach((row, r) => {
      const rowEl = el('div', { class: 'kb-row', dataset: { row: String(r) } });
      row.forEach((b, i) => {
        const chip = el('button', { type: 'button', class: 'kb-btn' + (BUTTON_COLORS.includes(b.style) ? ' ' + b.style : '') + (valid(b) ? '' : ' is-invalid') + (b.text ? '' : ' is-placeholder-label'), dataset: { row: String(r), i: String(i) }, title: b.url || '' },
          el('span', { class: 'kb-label', text: b.text || t('kb_new') }), b.url ? icon('external') : null);
        chip.addEventListener('click', () => edit(r, i, chip, false));
        rowEl.append(chip);
      });
      if (row.length < maxPerRow) {
        const plus = el('button', { type: 'button', class: 'kb-add', 'aria-label': t('kb_add'), title: t('kb_add') }, icon('plus'));
        plus.addEventListener('click', () => add(r));
        rowEl.append(plus);
      }
      rowsEl.append(rowEl);
    });
    if (!rows.length) rowsEl.append(el('p', { class: 'kb-hint', text: t('kb_empty') }));
    addRow.disabled = rows.length >= maxRows;
  }
  function add(r) {
    if (rows[r].length >= maxPerRow) { toast(t('kb_row_full', { n: maxPerRow }), { tone: 'warn' }); return; }
    rows[r].push({ text: '', url: '' });
    draw();
    const chip = rowsEl.querySelector('.kb-btn[data-row="' + r + '"][data-i="' + (rows[r].length - 1) + '"]');
    edit(r, rows[r].length - 1, chip, true);
  }
  function move(r, i, dr, di) {
    const b = rows[r][i];
    if (dr === 0) {
      const j = i + di;
      if (j < 0 || j >= rows[r].length) return [r, i];
      rows[r].splice(i, 1);
      rows[r].splice(j, 0, b);
      return [r, j];
    }
    let target = r + dr;
    if (target < 0) { rows.unshift([]); target = 0; r += 1; }
    if (target >= rows.length) rows.push([]);
    if (rows[target].length >= maxPerRow) { toast(t('kb_row_full', { n: maxPerRow }), { tone: 'warn' }); return [r, i]; }
    rows[r].splice(i, 1);
    rows[target].push(b);
    const at = rows[target].length - 1;
    const emptyBefore = rows.slice(0, target).filter((row) => !row.length).length;
    rows = rows.filter((row) => row.length);
    return [target - emptyBefore, at];
  }
  function edit(r, i, anchor, fresh) {
    if (anchor.__popover) { anchor.__popover.close(); return; }
    const b = rows[r][i];
    const textIn = el('input', { class: 'input', value: b.text || '', placeholder: t('kb_text_ph'), maxlength: 64, autocomplete: 'off' });
    const urlIn = el('input', { class: 'input', type: 'url', value: b.url || '', placeholder: t('kb_url_ph'), autocomplete: 'off', spellcheck: false });
    const colorIn = segmented({
      label: t('kb_color'),
      value: BUTTON_COLORS.includes(b.style) || b.style === 'none' ? b.style : '',
      options: [
        { value: '', label: t('kb_color_default'), title: t('kb_color_default_hint') },
        ...BUTTON_COLORS.map((c) => ({ value: c, label: t('kb_color_' + c) })),
        { value: 'none', label: t('kb_color_none') },
      ],
    });
    const error = el('p', { class: 'kb-edit-error', role: 'alert', hidden: true });
    const del = button({ label: t('delete'), icon: 'trash', kind: 'danger-ghost', size: 'sm' });
    const ok = button({ label: t('done'), kind: 'primary', size: 'sm' });
    const arrows = el('div', { class: 'chips' },
      iconButton({ icon: 'arrow-left', label: t('kb_move_left'), size: 'sm', disabled: i === 0, onClick: () => shift(0, -1) }),
      iconButton({ icon: 'arrow-right', label: t('kb_move_right'), size: 'sm', disabled: i === rows[r].length - 1, onClick: () => shift(0, 1) }),
      iconButton({ icon: 'arrow-up', label: t('kb_move_up'), size: 'sm', onClick: () => shift(-1, 0) }),
      iconButton({ icon: 'arrow-down', label: t('kb_move_down'), size: 'sm', onClick: () => shift(1, 0) }));
    const box = el('div', { class: 'kb-edit' },
      el('label', {}, t('kb_text'), textIn), el('label', {}, t('kb_url'), urlIn),
      el('div', { class: 'kb-edit-color' }, el('span', { text: t('kb_color') }), colorIn.el), error,
      el('div', { class: 'kb-edit-actions' }, del, arrows, ok));
    let done = false;
    const withColor = (fields) => {
      const next = Object.assign({}, b, fields);
      const color = colorIn.get();
      if (color) next.style = color; else delete next.style;
      return next;
    };
    const finish = () => {
      const text = textIn.value.trim();
      const url = urlIn.value.trim();
      if (!text) { error.textContent = t('kb_need_text'); error.hidden = false; textIn.focus(); return; }
      if (!BUTTON_LINK.test(url)) { error.textContent = t('kb_bad_url'); error.hidden = false; urlIn.focus(); return; }
      done = true;
      rows[r][i] = withColor({ text, url });
      pop.close();
      draw();
      emit();
    };
    function shift(dr, di) {
      const text = textIn.value.trim();
      const url = urlIn.value.trim();
      rows[r][i] = withColor({ text, url });
      done = true;
      pop.close();
      const [nr, ni] = move(r, i, dr, di);
      draw();
      emit();
      const chip = rowsEl.querySelector('.kb-btn[data-row="' + nr + '"][data-i="' + ni + '"]');
      if (chip) { chip.focus(); edit(nr, ni, chip, false); }
    }
    del.addEventListener('click', () => { done = true; rows[r].splice(i, 1); rows = rows.filter((row) => row.length); pop.close(); draw(); emit(); });
    ok.addEventListener('click', finish);
    box.addEventListener('keydown', (event) => { if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); finish(); } });
    const pop = popover(anchor, box, { placement: 'bottom-start', onClose: () => {
      if (done) return;
      if (fresh && !String(b.text || '').trim() && !textIn.value.trim()) { rows[r].splice(i, 1); rows = rows.filter((row) => row.length); draw(); }
    } });
    textIn.focus();
  }
  addRow.addEventListener('click', () => {
    if (rows.length >= maxRows) return;
    rows.push([]);
    add(rows.length - 1);
  });
  sortable(rowsEl, { item: '.kb-btn', containers: '.kb-row', axis: 'both', onEnd() {
    const next = [];
    for (const rowEl of rowsEl.querySelectorAll('.kb-row')) {
      const row = [];
      for (const chip of rowEl.querySelectorAll('.kb-btn')) row.push(rows[Number(chip.dataset.row)][Number(chip.dataset.i)]);
      if (row.length) next.push(row.slice(0, maxPerRow));
    }
    rows = next;
    draw();
    emit();
  } });
  const self = {
    el: wrap,
    get: () => rows.filter((row) => row.length).map((row) => row.map((b) => Object.assign({}, b, { text: String(b.text || '').trim(), url: String(b.url || '').trim() }))),
    set(v) { rows = (Array.isArray(v) ? v : []).map((row) => (Array.isArray(row) ? row.map((b) => Object.assign({}, b)) : [])).filter((r) => r.length); draw(); },
    isValid: () => rows.every((row) => row.every(valid)),
  };
  draw();
  return self;
}
/**
 * message({ value: { text, entities, html, media: { kind, url } | null, buttons },
 *   parts: { text, media, buttons }, variables, sample: { '{NAME}': '…' }, maxText, captionMax, mediaKinds,
 *   placeholder, onChange(v) }) → { el, get, set, isValid, isBusy }
 * The editor beside a Telegram-style preview of the message.
 */
function message({ value = {}, parts = { text: true, media: true, buttons: true }, variables, sample, maxText = 4096, captionMax = 1024, mediaKinds, placeholder, onChange } = {}) {
  const editCol = el('div', { class: 'msg-edit' });
  const chat = el('div', { class: 'tg-chat' });
  const previewCol = el('div', { class: 'msg-preview', 'aria-label': t('msg_preview') }, el('p', { class: 'msg-preview-label' }, icon('eye', 'icon-xs'), t('msg_preview')), chat);
  const wrap = el('div', { class: 'msg' }, el('div', { class: 'msg-grid' }, editCol, previewCol));
  const label = (glyph, text) => el('p', { class: 'msg-part-label' }, icon(glyph), text);
  let rt = null;
  let md = null;
  let kb = null;
  const limit = () => (md && md.get() ? captionMax : maxText);
  const changed = () => { if (rt) rt.setMax(limit()); drawPreview(); if (onChange) onChange(self.get()); };
  if (parts.text !== false) {
    rt = richtext({ value, variables, placeholder, maxLength: maxText, onInput: changed });
    editCol.append(el('div', {}, label('message', t('msg_text')), rt.el));
  }
  if (parts.media) {
    md = media({ value: value.media || null, kinds: mediaKinds, onChange: changed });
    editCol.append(el('div', {}, label('image', t('msg_media')), md.el));
  }
  if (parts.buttons) {
    kb = buttons({ value: value.buttons || [], onChange: changed });
    editCol.append(el('div', {}, label('buttons', t('msg_buttons')), kb.el));
  }
  function drawPreview() {
    chat.textContent = '';
    const v = self.get();
    const shown = substitute(v.text || '', v.entities || [], sample || {});
    const bubble = el('div', { class: 'tg-bubble' });
    const m = v.media;
    if (m && m.url && (m.kind === 'photo' || m.kind === 'sticker')) bubble.append(el('div', { class: 'tg-media' }, el('img', { src: m.url, alt: '' })));
    else if (m && m.url && (m.kind === 'video' || m.kind === 'animation')) {
      const video = el('video', { src: m.url, autoplay: true, loop: true, playsinline: true });
      video.muted = true;
      bubble.append(el('div', { class: 'tg-media' }, video));
    } else if (m) bubble.append(el('div', { class: 'tg-media is-file' }, icon(KIND_ICON[m.kind] || 'file'), t('kind_' + m.kind)));
    const textEl = el('div', { class: 'tg-text' });
    telegramText(textEl, shown.text, shown.entities);
    bubble.append(textEl);
    const now = new Date();
    bubble.append(el('span', { class: 'tg-time', text: String(now.getHours()).padStart(2, '0') + ':' + String(now.getMinutes()).padStart(2, '0') }));
    const rows = v.buttons || [];
    const keys = el('div', { class: 'tg-keys' });
    for (const row of rows) {
      keys.append(el('div', { class: 'tg-keys-row' }, row.map((b) => el('span', { class: 'tg-key' + (BUTTON_COLORS.includes(b.style) ? ' ' + b.style : '') }, b.text || t('kb_new'), b.url ? icon('external') : null))));
    }
    if (!shown.text && !m && !rows.length) { chat.append(el('p', { class: 'tg-empty', text: t('msg_preview_empty') })); return; }
    chat.append(el('div', { class: 'tg-msg' }, (shown.text || m) ? bubble : null, rows.length ? keys : null));
  }
  const self = {
    el: wrap,
    get() {
      const out = rt ? rt.get() : { text: '', entities: [] };
      if (md) out.media = md.get();
      if (kb) out.buttons = kb.get();
      return out;
    },
    set(v) {
      const val = v || {};
      if (rt) rt.set(val);
      if (md) md.set(val.media || null);
      if (kb) kb.set(val.buttons || []);
      if (rt) rt.setMax(limit());
      drawPreview();
    },
    /** null, or what stops a save: 'busy' (uploading), 'buttons', 'length'. */
    problem() {
      if (md && md.isBusy()) return 'busy';
      if (kb && !kb.isValid()) return 'buttons';
      if (rt && rt.get().text.length > limit()) return 'length';
      return null;
    },
    isValid: () => !self.problem(),
    isBusy: () => !!(md && md.isBusy()),
  };
  if (rt) rt.setMax(limit());
  drawPreview();
  return self;
}
/**
 * table({ columns: [{ key, label, align: 'num'|'center', width, sortable, sort(row), render(row) → node|text }],
 *   rows | load({ page, pageSize, sort, dir }) → { rows, total }, rowKey: 'id' | fn, pageSize: 20,
 *   selectable, batch: [{ label, icon, tone, onClick(keys, rows) }], empty: { icon, title, text, action },
 *   onRowClick(row), toolbar: node }) → { el, reload, setRows, selected, clearSelection }
 */
function table(opts = {}) {
  const columns = opts.columns || [];
  const pageSize = opts.pageSize || 20;
  const keyOf = typeof opts.rowKey === 'function' ? opts.rowKey : (row) => row[opts.rowKey || 'id'];
  let rows = opts.rows || [];
  let total = rows.length;
  let page = 0;
  let sort = null;
  let dir = 'asc';
  let selection = new Set();
  let loading = false;
  const head = el('thead');
  const body = el('tbody');
  const tableEl = el('table', { class: 'table' }, head, body);
  const batchBar = el('div', { class: 'table-batch', hidden: true });
  const foot = el('div', { class: 'table-foot' });
  const wrap = el('div', { class: 'card table-card' }, opts.toolbar ? el('div', { class: 'table-toolbar' }, opts.toolbar) : null, batchBar, el('div', { class: 'table-scroll' }, tableEl), foot);
  const visible = () => {
    if (opts.load) return rows;
    let list = rows.slice();
    if (sort) {
      const col = columns.find((c) => c.key === sort);
      const val = (row) => (col && col.sort ? col.sort(row) : row[sort]);
      list.sort((a, b) => {
        const x = val(a); const y = val(b);
        const r = typeof x === 'number' && typeof y === 'number' ? x - y : String(x ?? '').localeCompare(String(y ?? ''), localeTag(), { numeric: true });
        return dir === 'asc' ? r : -r;
      });
    }
    return list.slice(page * pageSize, page * pageSize + pageSize);
  };
  function drawHead() {
    head.textContent = '';
    const tr = el('tr');
    if (opts.selectable) {
      const all = el('input', { type: 'checkbox', class: 'check', 'aria-label': t('select_all') });
      const shown = visible();
      const picked = shown.filter((row) => selection.has(keyOf(row))).length;
      all.checked = shown.length > 0 && picked === shown.length;
      all.indeterminate = picked > 0 && picked < shown.length;
      all.addEventListener('change', () => { for (const row of shown) { if (all.checked) selection.add(keyOf(row)); else selection.delete(keyOf(row)); } drawBody(); drawHead(); drawBatch(); });
      tr.append(el('th', { class: 'col-check' }, all));
    }
    for (const col of columns) {
      const th = el('th', { class: col.align === 'num' ? 'is-num' : col.align === 'center' ? 'is-center' : null, 'aria-sort': sort === col.key ? (dir === 'asc' ? 'ascending' : 'descending') : null });
      if (col.width) th.style.width = col.width;
      if (col.sortable) {
        const b = el('button', { type: 'button', class: 'sort-btn' }, col.label, icon(sort === col.key ? (dir === 'asc' ? 'chevron-up' : 'chevron-down') : 'chevrons-up-down'));
        b.addEventListener('click', () => { if (sort === col.key) dir = dir === 'asc' ? 'desc' : 'asc'; else { sort = col.key; dir = 'asc'; } page = 0; refresh(); });
        th.append(b);
      } else th.textContent = col.label;
      tr.append(th);
    }
    head.append(tr);
  }
  function drawBody() {
    body.textContent = '';
    const span = columns.length + (opts.selectable ? 1 : 0);
    if (loading) {
      for (let i = 0; i < Math.min(pageSize, 6); i += 1) body.append(el('tr', {}, el('td', { colspan: span }, el('div', { class: 'sk sk-line' }))));
      return;
    }
    const shown = visible();
    if (!shown.length) {
      const e = opts.empty || {};
      body.append(el('tr', {}, el('td', { colspan: span }, empty({ icon: e.icon || 'inbox', title: e.title || t('table_empty'), text: e.text, action: e.action, compact: true }))));
      return;
    }
    for (const row of shown) {
      const key = keyOf(row);
      const tr = el('tr', { class: [opts.onRowClick ? 'is-clickable' : '', selection.has(key) ? 'is-selected' : ''].filter(Boolean).join(' ') });
      if (opts.selectable) {
        const box = el('input', { type: 'checkbox', class: 'check', checked: selection.has(key), 'aria-label': t('select_row') });
        box.addEventListener('click', (event) => event.stopPropagation());
        box.addEventListener('change', () => { if (box.checked) selection.add(key); else selection.delete(key); tr.classList.toggle('is-selected', box.checked); drawHead(); drawBatch(); });
        tr.append(el('td', { class: 'col-check' }, box));
      }
      for (const col of columns) {
        const td = el('td', { class: col.align === 'num' ? 'is-num' : col.align === 'center' ? 'is-center' : null });
        const out = col.render ? col.render(row) : row[col.key];
        if (out instanceof Node) td.append(out); else td.textContent = out === null || out === undefined ? '' : String(out);
        tr.append(td);
      }
      if (opts.onRowClick) tr.addEventListener('click', (event) => { if (!event.target.closest('button, a, input, label')) opts.onRowClick(row); });
      body.append(tr);
    }
  }
  function drawBatch() {
    batchBar.textContent = '';
    if (!opts.batch || !selection.size) { batchBar.hidden = true; return; }
    batchBar.hidden = false;
    batchBar.append(el('span', { class: 'batch-count', text: t('table_selected', { n: selection.size }) }));
    for (const action of opts.batch) {
      const b = button({ label: action.label, icon: action.icon, kind: action.tone === 'danger' ? 'danger-ghost' : 'ghost', size: 'sm' });
      b.addEventListener('click', () => {
        const keys = Array.from(selection);
        const picked = rows.filter((row) => selection.has(keyOf(row)));
        Promise.resolve(action.onClick(keys, picked)).catch(() => {});
      });
      batchBar.append(b);
    }
    batchBar.append(button({ label: t('table_clear'), kind: 'ghost', size: 'sm', onClick: () => self.clearSelection() }));
  }
  function drawFoot() {
    foot.textContent = '';
    const count = opts.load ? total : rows.length;
    if (!count) { foot.hidden = true; return; }
    foot.hidden = false;
    const pages = Math.max(1, Math.ceil(count / pageSize));
    const from = page * pageSize + 1;
    const to = Math.min(count, (page + 1) * pageSize);
    foot.append(el('span', { class: 'num', text: t('table_range', { from: fmt.number(from), to: fmt.number(to), total: fmt.number(count) }) }));
    if (pages > 1) {
      foot.append(el('div', { class: 'table-pager' },
        iconButton({ icon: 'chevron-left', label: t('prev_page'), size: 'sm', disabled: page === 0, onClick: () => { page -= 1; refresh(); } }),
        el('span', { class: 'page-no', text: (page + 1) + ' / ' + pages }),
        iconButton({ icon: 'chevron-right', label: t('next_page'), size: 'sm', disabled: page >= pages - 1, onClick: () => { page += 1; refresh(); } })));
    }
  }
  async function refresh() {
    if (opts.load) {
      loading = true;
      drawBody();
      try {
        const answer = await opts.load({ page, pageSize, sort, dir });
        rows = answer.rows || [];
        total = answer.total ?? rows.length;
      } catch (_) { rows = []; total = 0; }
      loading = false;
    }
    drawHead();
    drawBody();
    drawBatch();
    drawFoot();
  }
  const self = {
    el: wrap,
    reload: () => refresh(),
    setRows(next) { rows = next || []; page = Math.min(page, Math.max(0, Math.ceil(rows.length / pageSize) - 1)); selection = new Set(Array.from(selection).filter((k) => rows.some((r) => keyOf(r) === k))); refresh(); },
    selected: () => Array.from(selection),
    clearSelection() { selection.clear(); drawHead(); drawBody(); drawBatch(); },
  };
  refresh();
  return self;
}
/** tabs({ items: [{ value, label, count, icon }], value, onChange(v) }) → { el, get, set, setCount } */
function tabs({ items = [], value, onChange, label } = {}) {
  let current = value ?? (items[0] && items[0].value);
  const box = el('div', { class: 'tabs', role: 'tablist', 'aria-label': label || null });
  const counts = new Map();
  const nodes = items.map((item, index) => {
    const count = el('span', { class: 'count', text: item.count === undefined || item.count === null ? '' : fmt.number(item.count) });
    counts.set(String(item.value), count);
    const b = el('button', { type: 'button', role: 'tab' }, item.icon ? icon(item.icon) : null, el('span', { text: item.label }), count);
    b.addEventListener('click', () => { if (same(item.value, current)) return; current = item.value; sync(); if (onChange) onChange(current); });
    b.addEventListener('keydown', (event) => {
      const step = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : 0;
      if (!step) return;
      event.preventDefault();
      const next = nodes[(index + step + nodes.length) % nodes.length];
      next.focus();
      next.click();
    });
    box.append(b);
    return b;
  });
  function sync() { nodes.forEach((b, i) => { const on = same(items[i].value, current); b.setAttribute('aria-selected', String(on)); b.tabIndex = on ? 0 : -1; }); }
  sync();
  return { el: box, get: () => current, set(v) { current = v; sync(); }, setCount(v, n) { const c = counts.get(String(v)); if (c) c.textContent = n === null || n === undefined ? '' : fmt.number(n); } };
}
/** pill(text, { tone: 'neutral'|'ok'|'warn'|'danger'|'accent'|'outline', dot, icon }) → <span> */
function pill(text, opts = {}) {
  return el('span', { class: 'pill' + (opts.tone && opts.tone !== 'neutral' ? ' pill-' + opts.tone : '') }, opts.dot ? el('span', { class: 'dot' }) : null, opts.icon ? icon(opts.icon) : null, text);
}
/** callout({ tone: 'info'|'warn'|'danger'|'ok'|'accent', title, text, icon, action: { label, onClick, href } }) → <div> */
function callout(opts = {}) {
  const tone = opts.tone || 'info';
  const glyph = opts.icon || { info: 'info', warn: 'warning', danger: 'alert-circle', ok: 'check', accent: 'sparkles' }[tone];
  return el('div', { class: 'callout callout-' + tone, role: tone === 'danger' ? 'alert' : null },
    icon(glyph), el('div', { class: 'callout-body' }, opts.title ? el('strong', { class: 'callout-title', text: opts.title }) : null, opts.text ? el('p', { class: 'callout-text', text: opts.text }) : null),
    opts.action ? el('div', { class: 'callout-action' }, button({ label: opts.action.label, icon: opts.action.icon, href: opts.action.href, external: opts.action.external, kind: 'secondary', size: 'sm', onClick: opts.action.onClick })) : null);
}
/** skeleton({ kind: 'rows'|'cards'|'kpis'|'text', count }) → node (loading blocks, no spinner) */
function skeleton({ kind = 'rows', count = 3 } = {}) {
  const line = (width) => { const n = el('div', { class: 'sk sk-line' }); n.style.width = width; return n; };
  if (kind === 'cards') { const grid = el('div', { class: 'sk-grid' }); for (let i = 0; i < count; i += 1) grid.append(el('div', { class: 'sk sk-card' })); return grid; }
  if (kind === 'kpis') { const grid = el('div', { class: 'kpis' }); for (let i = 0; i < 4; i += 1) grid.append(el('div', { class: 'card kpi' }, line('50%'), el('div', { class: 'sk sk-title' }), line('35%'))); for (const n of grid.querySelectorAll('.sk-title')) { n.style.margin = '12px 0 10px'; n.style.height = '26px'; } return grid; }
  if (kind === 'text') { const box = el('div', { class: 'skeleton' }); for (let i = 0; i < count; i += 1) { const n = line(i === count - 1 ? '60%' : '100%'); n.style.marginTop = i ? '10px' : '0'; box.append(n); } return box; }
  const box = el('div', { class: 'card skeleton', 'aria-busy': 'true' });
  for (let i = 0; i < count; i += 1) box.append(el('div', { class: 'sk-row' }, el('div', {}, line(28 + (i * 13) % 30 + '%'), line(44 + (i * 17) % 30 + '%')), el('div', { class: 'sk sk-ctl' })));
  return box;
}
/** empty({ icon, title, text, action: { label, icon, onClick, href, external, kind }, secondary, compact }) → node */
function empty(opts = {}) {
  const actions = [opts.action, opts.secondary].filter(Boolean).map((a, i) => button({ label: a.label, icon: a.icon, href: a.href, external: a.external, onClick: a.onClick, kind: a.kind || (i === 0 ? 'primary' : 'secondary') }));
  return el('div', { class: 'empty' + (opts.compact ? ' is-compact' : '') },
    el('div', { class: 'empty-icon' }, icon(opts.icon || 'inbox')),
    opts.title ? el('p', { class: 'empty-title', text: opts.title }) : null,
    opts.text ? el('p', { class: 'empty-text', text: opts.text }) : null,
    opts.body || null,
    actions.length ? el('div', { class: 'empty-actions' }, actions) : null);
}
/**
 * field({ label, help, control: node|{ el }, wide, inline }) → { el, setError(message, retry),
 *   setSaved(), setSaving(b), setBusy(b), setDisabled(b), setHelp(text), setActions(nodes) }
 * A settings row: the name and one line of help on the left, the control on the right.
 */
function field({ label, help, control, wide = false, inline = false } = {}) {
  const labelText = el('span', { text: label || '' });
  const saved = el('span', { class: 'saved', 'aria-live': 'polite' }, icon('check'), el('span', { text: t('saved') }));
  const saving = el('span', { class: 'saving', text: t('saving'), hidden: true });
  const labelEl = el('div', { class: 'field-label' }, labelText, saved, saving);
  const helpEl = el('p', { class: 'field-help', text: help || '', hidden: !help });
  const controlEl = el('div', { class: 'field-control' });
  if (control) controlEl.append(control.el || control);
  const errorEl = el('p', { class: 'field-error', role: 'alert', hidden: true });
  const actionsEl = el('div', { class: 'field-actions', hidden: true });
  const node = el('div', { class: 'field' + (wide ? ' is-wide' : '') + (inline ? ' is-inline' : '') }, el('div', { class: 'field-text' }, labelEl, helpEl), controlEl, errorEl, actionsEl);
  let timer = 0;
  let savingTimer = 0;
  return {
    el: node, labelEl, controlEl,
    setLabel(text) { labelText.textContent = text; },
    setHelp(text) { helpEl.textContent = text || ''; helpEl.hidden = !text; },
    setError(text, retry) {
      errorEl.textContent = '';
      if (!text) { errorEl.hidden = true; return; }
      errorEl.append(icon('alert-circle'), el('span', { text }));
      if (retry) errorEl.append(el('button', { type: 'button', class: 'btn btn-link', text: t('retry'), on: { click: retry } }));
      errorEl.hidden = false;
    },
    setSaved() { clearTimeout(timer); saving.hidden = true; saved.classList.add('is-on'); timer = setTimeout(() => saved.classList.remove('is-on'), 1200); },
    setSaving(b) {
      clearTimeout(savingTimer);
      // Only a slow save says so; a quick one goes straight to its tick.
      if (b) savingTimer = setTimeout(() => { saving.hidden = false; saved.classList.remove('is-on'); }, 400);
      else saving.hidden = true;
    },
    setBusy(b) { node.setAttribute('aria-busy', String(!!b)); },
    setDisabled(b) { node.classList.toggle('is-disabled', !!b); },
    setActions(nodes) { actionsEl.textContent = ''; if (nodes && nodes.length) { appendAll(actionsEl, nodes); actionsEl.hidden = false; } else actionsEl.hidden = true; },
  };
}
/** card({ title, description, actions: [nodes], body: [nodes], pad, className }) → <section> with .body (append rows to it) */
function card({ title, description, actions, body, pad = false, className } = {}) {
  const bodyEl = el('div', { class: 'card-body' + (pad ? ' pad' : '') });
  if (body) appendAll(bodyEl, [body]);
  const head = title || description || actions
    ? el('div', { class: 'card-head' }, el('div', {}, title ? el('h2', { class: 'card-title', text: title }) : null, description ? el('p', { class: 'card-desc', text: description }) : null), actions ? el('div', { class: 'card-actions' }, actions) : null)
    : null;
  const node = el('section', { class: 'card' + (className ? ' ' + className : '') }, head, bodyEl);
  node.body = bodyEl;
  return node;
}
/** avatar(title, id, size: 'sm'|'md'|'lg') → <span> (first character on a soft color chosen by id) */
function hue(seed) {
  let hash = 0;
  const text = String(seed ?? '');
  for (let i = 0; i < text.length; i += 1) hash = (hash * 31 + text.charCodeAt(i)) >>> 0;
  return hash % 8;
}
function initial(title) {
  const chars = Array.from(String(title || '?').trim().replace(/^[^\p{L}\p{N}]+/u, '') || String(title || '?'));
  return (chars[0] || '?').toUpperCase();
}
function avatar(title, id, size) {
  return el('span', { class: 'avatar is-square h' + hue(id ?? title) + (size ? ' avatar-' + size : ''), text: initial(title), 'aria-hidden': 'true' });
}
async function copyText(text) {
  try { await navigator.clipboard.writeText(String(text)); toast(t('copied'), { tone: 'ok', duration: 1800 }); return true; }
  catch (_) { toast(t('err_failed'), { tone: 'error' }); return false; }
}
/**
 * sortable(root, { item: selector, handle: selector, containers: selector (default: root), axis: 'y'|'x'|'both', onEnd({ item }) })
 *   → { destroy } — pointer dragging for mouse and pen; touch drags only by a handle.
 */
function sortable(root, { item, handle, containers, axis = 'y', onEnd } = {}) {
  const down = (event) => {
    if (event.button !== 0) return;
    const target = event.target.closest(item);
    if (!target || !root.contains(target)) return;
    if (handle && !event.target.closest(handle)) return;
    if (!handle && event.pointerType === 'touch') return;
    if (!handle && event.target.closest('input, textarea, select, [contenteditable="true"]')) return;
    const start = { x: event.clientX, y: event.clientY };
    const id = event.pointerId;
    let dragging = false;
    let placeholder = null;
    let origin = null;
    let offset = null;
    const pool = () => (containers ? Array.from(root.querySelectorAll(containers)) : [root]);
    const begin = () => {
      dragging = true;
      const box = target.getBoundingClientRect();
      offset = { x: start.x - box.left, y: start.y - box.top };
      origin = { parent: target.parentNode, next: target.nextSibling };
      placeholder = target.cloneNode(false);
      placeholder.className = 'sort-placeholder';
      placeholder.removeAttribute('data-row');
      placeholder.style.width = box.width + 'px';
      placeholder.style.height = box.height + 'px';
      placeholder.style.flex = 'none';
      target.parentNode.insertBefore(placeholder, target);
      target.style.width = box.width + 'px';
      target.style.height = box.height + 'px';
      target.style.left = box.left + 'px';
      target.style.top = box.top + 'px';
      target.classList.add('is-dragging');
      document.body.appendChild(target);
      document.body.classList.add('is-sorting');
    };
    const move = (ev) => {
      if (ev.pointerId !== id) return;
      if (!dragging) {
        if (Math.hypot(ev.clientX - start.x, ev.clientY - start.y) < 5) return;
        begin();
      }
      ev.preventDefault();
      target.style.transform = 'translate(' + (ev.clientX - start.x) + 'px,' + (ev.clientY - start.y) + 'px)';
      const lists = pool();
      let list = lists.find((c) => { const r = c.getBoundingClientRect(); return ev.clientX >= r.left - 8 && ev.clientX <= r.right + 8 && ev.clientY >= r.top - 6 && ev.clientY <= r.bottom + 6; });
      if (!list) {
        let best = Infinity;
        for (const c of lists) { const r = c.getBoundingClientRect(); const d = Math.abs(ev.clientY - (r.top + r.height / 2)); if (d < best) { best = d; list = c; } }
      }
      if (!list) return;
      for (const c of lists) c.classList.toggle('is-target', c === list && lists.length > 1);
      const siblings = Array.from(list.children).filter((n) => n !== placeholder && n.matches(item));
      let before = null;
      for (const n of siblings) {
        const r = n.getBoundingClientRect();
        if (axis === 'y' ? ev.clientY < r.top + r.height / 2 : axis === 'x' ? ev.clientX < r.left + r.width / 2 : (ev.clientY < r.bottom && ev.clientX < r.left + r.width / 2) || ev.clientY < r.top) { before = n; break; }
      }
      if (before) { if (placeholder.nextSibling !== before) list.insertBefore(placeholder, before); }
      else {
        const last = siblings[siblings.length - 1];
        const anchor = last ? last.nextSibling : list.firstChild;
        if (anchor !== placeholder && placeholder.previousSibling !== last) list.insertBefore(placeholder, anchor === placeholder ? placeholder.nextSibling : anchor);
        else if (!last && placeholder.parentNode !== list) list.insertBefore(placeholder, list.firstChild);
      }
    };
    const finish = (cancel) => {
      document.removeEventListener('pointermove', move, true);
      document.removeEventListener('pointerup', up, true);
      document.removeEventListener('pointercancel', cancelled, true);
      dropEscape();
      if (!dragging) return;
      target.classList.remove('is-dragging');
      for (const k of ['width', 'height', 'left', 'top', 'transform']) target.style[k] = '';
      document.body.classList.remove('is-sorting');
      for (const c of pool()) c.classList.remove('is-target');
      if (cancel) origin.parent.insertBefore(target, origin.next && origin.next.parentNode === origin.parent ? origin.next : null);
      else placeholder.parentNode.insertBefore(target, placeholder);
      placeholder.remove();
      // The click that ends a drag opens nothing.
      const swallow = (e) => { e.stopPropagation(); e.preventDefault(); };
      window.addEventListener('click', swallow, { capture: true, once: true });
      setTimeout(() => window.removeEventListener('click', swallow, { capture: true }), 0);
      if (!cancel && onEnd) onEnd({ item: target });
    };
    const up = (ev) => { if (ev.pointerId === id) finish(false); };
    const cancelled = (ev) => { if (ev.pointerId === id) finish(true); };
    const dropEscape = onEscape(() => finish(true));
    document.addEventListener('pointermove', move, true);
    document.addEventListener('pointerup', up, true);
    document.addEventListener('pointercancel', cancelled, true);
  };
  root.addEventListener('pointerdown', down);
  return { destroy: () => root.removeEventListener('pointerdown', down) };
}

/** Components shared with the page modules. */
export const ui = {
  el, icon, t, pick, translator, fmt, api,
  button, iconButton, busy, switch: switchControl, segmented, radioCards, select, number, duration, clock,
  text: textInput, textarea, lines, richtext, media, buttons, message, table, tabs, pill, callout, skeleton, empty,
  field, card, avatar, sortable, popover, menu, drawer, confirm: confirmDialog, prompt: promptDialog, toast,
  copy: copyText, telegramText, serialize, debounce, requestId,
};

// ------------------------------------------------------------ language ----
function chosenLanguage() { const v = local.get(KEYS.lang); return LANG_NAMES[v] ? v : null; }
function setLanguage(code) {
  local.set(KEYS.lang, code);
  if (!$('shell').hidden) { location.reload(); return; }
  state.lang = pickLanguage(code || undefined);
  applyStatic();
  applyTheme(state.theme);
}
function langMenu(anchor) {
  const chosen = chosenLanguage();
  menu(anchor, [
    ...['zh-CN', 'en', 'zh-TW'].map((code) => ({ label: LANG_NAMES[code], icon: 'globe', checked: chosen === code, onClick: () => setLanguage(code) })),
    'separator',
    { label: t('lang_follow'), icon: 'refresh', checked: !chosen, onClick: () => setLanguage(null) },
  ]);
}
// --------------------------------------------------------------- theme ----
function readTheme() { const v = local.get(KEYS.theme); return v === 'light' || v === 'dark' ? v : 'system'; }
function applyTheme(choice) {
  state.theme = choice;
  if (choice === 'system') delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = choice;
  syncThemeButtons();
}
function syncThemeButtons() {
  const glyph = { system: 'monitor', light: 'sun', dark: 'moon' }[state.theme] || 'monitor';
  const use = $('theme-icon');
  if (use) use.setAttribute('href', '/icons.svg#i-' + glyph);
  const loginText = $('login-theme-text');
  if (loginText) loginText.textContent = t('theme') + '：' + t('theme_' + state.theme);
  const loginBtn = $('login-theme');
  if (loginBtn) { const u = loginBtn.querySelector('use'); if (u) u.setAttribute('href', '/icons.svg#i-' + glyph); }
}
function setTheme(choice) { local.set(KEYS.theme, choice === 'system' ? null : choice); applyTheme(choice); }
function themeMenu(anchor) {
  menu(anchor, ['system', 'light', 'dark'].map((v) => ({ label: t('theme_' + v), icon: { system: 'monitor', light: 'sun', dark: 'moon' }[v], checked: state.theme === v, onClick: () => setTheme(v) })));
}

// --------------------------------------------------------------- router ---
function parseRoute(pathname) {
  const parts = pathname.split('/').filter(Boolean).map((p) => { try { return decodeURIComponent(p); } catch (_) { return p; } });
  if (!parts.length) return { name: 'home' };
  if (parts[0] === 'login') return { name: 'login' };
  if (parts[0] === 'g' && parts[1]) return { name: 'group', chat: parts[1], page: parts[2] || 'overview', rest: parts.slice(3) };
  if (parts[0] === 'p' && parts[1]) return { name: 'account', page: parts[1], rest: parts.slice(2) };
  return { name: 'missing' };
}
function go(path, opts = {}) {
  const now = location.pathname + location.search;
  if (path !== now) history[opts.replace ? 'replaceState' : 'pushState'](null, '', path);
  render();
}
function pagePath(scope, page, chat) {
  if (scope === 'account') return '/p/' + encodeURIComponent(page);
  return '/g/' + encodeURIComponent(chat) + '/' + encodeURIComponent(page);
}
window.addEventListener('popstate', () => { if (state.me) render(); });
document.addEventListener('click', (event) => {
  if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  const a = event.target.closest('a[href]');
  if (!a || a.target || a.hasAttribute('download') || a.getAttribute('aria-disabled') === 'true') return;
  const href = a.getAttribute('href');
  if (!href || !href.startsWith('/') || href.startsWith('//') || href.startsWith('/api/')) return;
  event.preventDefault();
  if (!state.me) return;
  go(href);
});

function navFor(kind) {
  const nav = (state.layout && state.layout.nav) || {};
  return (kind === 'channel' ? nav.channel : nav.group) || [];
}
function accountItems() {
  const flags = (state.me && state.me.flags) || {};
  const list = ((state.layout && state.layout.nav && state.layout.nav.account) || []).flatMap((entry) => (entry.items ? entry.items : [entry]));
  return list.filter((item) => !item.needs || flags[item.needs]);
}
function findItem(scope, page) {
  if (scope === 'account') {
    const item = accountItems().find((i) => i.page === page);
    return item ? { item, section: null } : null;
  }
  for (const section of navFor(state.group && state.group.kind)) {
    const item = (section.items || []).find((i) => i.page === page);
    if (item) return { item, section };
  }
  return null;
}
function anyItem(page) {
  const nav = (state.layout && state.layout.nav) || {};
  for (const key of ['group', 'channel']) {
    for (const section of nav[key] || []) {
      const item = (section.items || []).find((i) => i.page === page);
      if (item) return { item, section, scope: 'group' };
    }
  }
  const account = (nav.account || []).flatMap((entry) => (entry.items ? entry.items : [entry])).find((i) => i.page === page);
  return account ? { item: account, section: null, scope: 'account' } : null;
}

async function render() {
  const seq = ++state.seq;
  if (state.view) { for (const fn of state.view.leave.splice(0)) { try { fn(); } catch (_) { /* a page's cleanup */ } } }
  closeTransient();
  closeNav();
  if (!state.me) return;
  const route = parseRoute(location.pathname);
  state.route = route;
  if (route.name === 'login') { go(takeAfter() || '/', { replace: true }); return; }
  if (route.name === 'home') {
    const last = local.get(KEYS.last);
    go(last ? pagePath('group', 'overview', last) : '/p/groups', { replace: true });
    return;
  }
  if (route.name === 'missing') { renderSidebar(); showMessagePage(seq, t('page_missing_title'), t('page_missing_text'), 'help'); return; }
  if (route.name === 'group' && (state.chat !== route.chat || !state.group)) {
    state.chat = route.chat;
    state.group = null;
    renderSidebar();
    setHeader({ eyebrow: '', title: '', description: '' });
    $('page').textContent = '';
    $('page').append(skeleton({ kind: 'rows', count: 4 }));
    try {
      state.group = await api.get('/api/g/' + encodeURIComponent(route.chat), { quiet: true });
    } catch (error) {
      if (seq !== state.seq || error.status === 401) return;
      state.chat = null;
      if (local.get(KEYS.last) === route.chat) local.set(KEYS.last, null);
      renderSidebar();
      if (error.status === 403 || error.status === 404) showMessagePage(seq, t('forbidden_title'), error.message && error.code !== 'forbidden' ? error.message : t('forbidden_text'), 'lock');
      else showMessagePage(seq, t('load_failed'), error.message, 'alert-circle', { label: t('retry'), icon: 'refresh', onClick: () => render() });
      return;
    }
    if (seq !== state.seq) return;
    local.set(KEYS.last, String(state.group.id ?? route.chat));
  }
  renderSidebar();
  await showPage(route, seq);
}
function showMessagePage(seq, title, text, glyph, action) {
  if (seq !== state.seq) return;
  setHeader({ eyebrow: '', title: '', description: '', pinnable: false });
  const mount = $('page');
  mount.textContent = '';
  mount.append(el('div', { class: 'card' }, empty({ icon: glyph, title, text, action: action || { label: t('go_groups'), icon: 'grid', href: '/p/groups' } })));
  document.title = title + ' · ' + brandName();
}
function brandName() { const bot = state.me && state.me.bot; return (bot && (bot.name || (bot.username ? '@' + bot.username : ''))) || t('title'); }

// --------------------------------------------------------------- header ---
function setHeader({ eyebrow, title, description, pinnable = false, page, scope } = {}) {
  const eyebrowEl = $('page-eyebrow');
  eyebrowEl.textContent = '';
  if (Array.isArray(eyebrow)) eyebrow.filter(Boolean).forEach((part, i) => { if (i) eyebrowEl.append(el('span', { class: 'sep', text: '/' })); eyebrowEl.append(el('span', { text: part })); });
  else if (eyebrow) eyebrowEl.textContent = eyebrow;
  eyebrowEl.hidden = !eyebrowEl.textContent;
  $('page-title').textContent = title || '';
  $('page-title').hidden = !title;
  $('page-desc').textContent = description || '';
  const actions = $('page-actions');
  actions.textContent = '';
  actions.append(el('div', { class: 'page-slot', id: 'page-slot' }));
  const head = $('page-head');
  for (const old of head.querySelectorAll(':scope > .pin-btn')) old.remove();
  if (pinnable && page) {
    const pinned = state.pins.includes(page);
    const pin = iconButton({ icon: pinned ? 'pin-filled' : 'pin', label: pinned ? t('pin_remove') : t('pin_add'), pressed: pinned, className: 'pin-btn' + (pinned ? ' is-pinned' : ''), onClick: () => togglePin(page) });
    pin.dataset.page = page;
    head.append(pin);
  }
}
function syncPinButton() {
  const pin = document.querySelector('#page-head > .pin-btn');
  if (!pin) return;
  const pinned = state.pins.includes(pin.dataset.page);
  pin.classList.toggle('is-pinned', pinned);
  pin.setAttribute('aria-pressed', String(pinned));
  pin.setAttribute('aria-label', pinned ? t('pin_remove') : t('pin_add'));
  pin.title = pinned ? t('pin_remove') : t('pin_add');
  pin.querySelector('use').setAttribute('href', '/icons.svg#i-' + (pinned ? 'pin-filled' : 'pin'));
}

// ---------------------------------------------------------------- pages ---
const loadedModules = new Map();
function ensureStyle(name) {
  if (document.querySelector('link[data-module="' + name + '"]')) return;
  document.head.append(el('link', { rel: 'stylesheet', href: '/pages/' + name + '.css', dataset: { module: name } }));
}
function loadModule(name) {
  if (!MODULES.includes(name)) return Promise.resolve(null);
  if (!loadedModules.has(name)) {
    ensureStyle(name);
    const loading = import('/pages/' + name + '.js').then((mod) => mod.default || mod).catch((error) => { loadedModules.delete(name); throw error; });
    loadedModules.set(name, loading);
  }
  return loadedModules.get(name);
}
async function resolvePage(page, found) {
  const def = state.layout.pages && state.layout.pages[page];
  const extra = routeOf(page);
  const tried = new Set();
  const order = [];
  if (found && found.item.module && found.item.module !== 'core') order.push(found.item.module);
  if (def && def.module) order.push(def.module);
  if (def && def.kind === 'settings') order.push('settings');
  if (extra && extra.module) order.push(extra.module);
  for (const name of order) {
    if (tried.has(name)) continue;
    tried.add(name);
    const mod = await loadModule(name);
    const entry = mod && mod.pages && mod.pages[page];
    if (entry && typeof entry.render === 'function') return entry;
  }
  // A page a colleague has made but not yet listed: look in the other
  // modules. The settings module answers every page, so it is not searched.
  for (const name of MODULES) {
    if (name === 'settings' || tried.has(name)) continue;
    tried.add(name);
    try {
      const mod = await loadModule(name);
      const entry = mod && mod.pages && mod.pages[page];
      if (entry && typeof entry.render === 'function') return entry;
    } catch (_) { /* a module that does not load is skipped */ }
  }
  return null;
}
const BUILTIN = { group: { overview: overviewPage }, account: { groups: groupsPage } };
/** layout.json `routes`: pages outside the menus — "code": "module" or { module, title }. */
function routeOf(page) {
  const entry = state.layout && state.layout.routes ? state.layout.routes[page] : null;
  if (!entry) return null;
  return typeof entry === 'string' ? { module: entry, title: null } : { module: entry.module, title: entry.title || null };
}
async function showPage(route, seq) {
  const scope = route.name === 'group' ? 'group' : 'account';
  const page = route.page;
  const found = findItem(scope, page);
  const def = state.layout.pages && state.layout.pages[page];
  const builtin = BUILTIN[scope][page];
  const extra = routeOf(page);
  const title = found ? pick(found.item.title) : def && def.title ? pick(def.title) : builtin ? t(page + '_title') : anyItem(page) ? pick(anyItem(page).item.title) : extra && extra.title ? pick(extra.title) : page;
  const eyebrow = scope === 'group'
    ? [state.group && state.group.title, found && found.section ? pick(found.section.title) : null]
    : [t('my_account')];
  setHeader({ eyebrow, title, description: def && def.description ? pick(def.description) : '', pinnable: !!anyItem(page), page, scope });
  document.title = title + ' · ' + (scope === 'group' && state.group ? state.group.title : brandName());
  const mount = $('page');
  mount.textContent = '';
  mount.classList.remove('page-enter');
  void mount.offsetWidth;
  mount.classList.add('page-enter');
  const view = { seq, leave: [], alive: () => state.seq === seq };
  state.view = view;
  const ctx = makeContext(route, scope, page, mount, view);
  try {
    if (builtin) { await builtin(ctx); return; }
    mount.append(skeleton({ kind: 'rows', count: 3 }));
    const entry = await resolvePage(page, found);
    if (!view.alive()) return;
    mount.textContent = '';
    if (!entry) {
      const known = !!(anyItem(page) || def || extra);
      mount.append(el('div', { class: 'card' }, empty({ icon: known ? 'clock' : 'help', title: t(known ? 'page_soon_title' : 'page_missing_title'), text: t(known ? 'page_soon_text' : 'page_missing_text'),
        action: scope === 'group' ? { label: t('back_overview'), icon: 'gauge', href: pagePath('group', 'overview', ctx.chat), kind: 'secondary' } : { label: t('go_groups'), icon: 'grid', href: '/p/groups', kind: 'secondary' } })));
      return;
    }
    await entry.render(ctx);
  } catch (error) {
    if (!view.alive() || (error instanceof ApiError && error.status === 401)) return;
    console.error(error);
    mount.textContent = '';
    mount.append(el('div', { class: 'card' }, empty({ icon: 'alert-circle', title: t('load_failed'), text: error instanceof ApiError ? error.message : t('err_failed'), action: { label: t('retry'), icon: 'refresh', onClick: () => render() } })));
  }
}
/**
 * The page context. chat: the group's id (string; null on account pages);
 * group: GET /api/g/{chat}; route(target): '/path' or a page code of this
 * scope; setTitle / setDescription / header.actions: the page head;
 * setEnabled(module, on): the sidebar's dot; refreshGroup(); onLeave(fn);
 * alive(): still the page shown.
 */
function makeContext(route, scope, page, mount, view) {
  const chat = scope === 'group' && state.group ? String(state.group.id ?? route.chat) : null;
  const ctx = {
    scope, page, chat, group: state.group, me: state.me, layout: state.layout, lang: state.lang,
    params: route.rest || [], query: new URLSearchParams(location.search),
    api, ui, t, pick, el, icon, mount,
    def: state.layout.pages ? state.layout.pages[page] || null : null,
    header: { get actions() { return $('page-slot'); } },
    route(target, opts) { go(target.startsWith('/') ? target : pagePath(scope, target, chat), opts); },
    href(target) { return pagePath(scope, target, chat); },
    setTitle(text) { $('page-title').textContent = text || ''; $('page-title').hidden = !text; },
    setDescription(text) { $('page-desc').textContent = text || ''; },
    setEnabled(module, on) {
      if (!state.group) return;
      state.group.enabled = Object.assign({}, state.group.enabled, { [module]: !!on });
      for (const dot of document.querySelectorAll('.status-dot[data-module="' + module + '"]')) {
        dot.classList.toggle('is-on', !!on);
        dot.title = on ? t('state_on') : t('state_off');
      }
    },
    async refreshGroup() {
      if (!chat) return null;
      const fresh = await api.get('/api/g/' + encodeURIComponent(chat), { quiet: true });
      if (state.chat === route.chat) { state.group = fresh; ctx.group = fresh; renderSidebar(); }
      return fresh;
    },
    onLeave(fn) { view.leave.push(fn); },
    alive: view.alive,
    reload: () => render(),
    sample() {
      const name = (state.me && state.me.user && state.me.user.name) || t('sample_name');
      return { '{AT}': '@' + name, '{MENTION}': name, '{NAME}': name, '{GROUPNAME}': (state.group && state.group.title) || t('sample_group') };
    },
  };
  return ctx;
}

// -------------------------------------------------------------- sidebar ---
function kindText(kind) { return t('kind_' + (kind === 'channel' ? 'channel' : kind === 'supergroup' ? 'supergroup' : 'group')); }
function groupMeta(g) {
  const parts = [kindText(g.kind)];
  if (g.members !== null && g.members !== undefined) parts.push(t('members_n', { n: fmt.number(g.members) }));
  return parts.join(' · ');
}
function renderSidebar() {
  renderGroupSwitch();
  renderPins();
  renderNav();
  renderAccountNav();
}
function renderGroupSwitch() {
  const slot = $('group-slot');
  slot.textContent = '';
  const g = state.group;
  let node;
  if (g) {
    node = el('button', { type: 'button', class: 'group-switch', 'aria-haspopup': 'listbox' },
      avatar(g.title, g.id, 'md'), el('span', { class: 'gs-text' }, el('strong', { text: g.title || String(g.id) }), el('small', { text: groupMeta(g) })), icon('chevrons-up-down'));
  } else if (state.chat) {
    node = el('div', { class: 'group-switch' }, el('span', { class: 'avatar avatar-md is-square sk' }), el('span', { class: 'gs-text' }, el('div', { class: 'sk sk-line' }), el('div', { class: 'sk sk-line' })));
    for (const line of node.querySelectorAll('.sk-line')) line.style.margin = '4px 0';
    slot.append(node);
    return;
  } else {
    node = el('button', { type: 'button', class: 'group-switch is-empty', 'aria-haspopup': 'listbox' },
      el('span', { class: 'avatar avatar-md is-square' }, icon('grid', 'icon-sm')), el('span', { class: 'gs-text' }, el('strong', { text: t('choose_group') }), el('small', { text: t('all_groups') })), icon('chevrons-up-down'));
    node.querySelector('.avatar').style.background = 'var(--surface-3)';
    node.querySelector('.avatar').style.color = 'var(--ink-2)';
  }
  node.addEventListener('click', () => openGroupPicker(node));
  slot.append(node);
}
async function loadGroups(force) {
  if (!force && state.groups && Date.now() - state.groupsAt < 60000) return state.groups;
  const answer = await api.get('/api/groups', { quiet: true });
  state.groups = Array.isArray(answer.groups) ? answer.groups : [];
  state.groupsAt = Date.now();
  return state.groups;
}
function samePage(kind) {
  const page = state.route && state.route.name === 'group' ? state.route.page : 'overview';
  const items = navFor(kind).flatMap((s) => s.items || []);
  return items.some((i) => i.page === page) ? page : 'overview';
}
function openGroupPicker(anchor) {
  if (anchor.__popover) { anchor.__popover.close(); return; }
  const input = el('input', { class: 'input', type: 'search', placeholder: t('search_groups'), autocomplete: 'off', spellcheck: false, 'aria-label': t('search_groups') });
  const list = el('div', { class: 'listbox-options', role: 'listbox' });
  const content = el('div', { class: 'listbox group-picker' },
    el('div', { class: 'listbox-search' }, el('div', { class: 'input-wrap' }, icon('search'), input)), list,
    el('div', { class: 'group-picker-foot' }, button({ label: t('all_groups'), icon: 'grid', kind: 'ghost', size: 'sm', href: '/p/groups' })));
  const pop = popover(anchor, content, { width: 'anchor' });
  list.append(skeleton({ kind: 'text', count: 4 }));
  list.firstChild.style.padding = '10px';
  let shown = [];
  let active = 0;
  const choose = (g) => { pop.close(); go(pagePath('group', samePage(g.kind), String(g.id))); };
  const setActive = (i) => { active = i; for (const b of list.querySelectorAll('.option')) b.classList.toggle('is-active', Number(b.dataset.i) === i); const b = list.querySelector('.option[data-i="' + i + '"]'); if (b) b.scrollIntoView({ block: 'nearest' }); };
  const draw = () => {
    const q = input.value.trim().toLowerCase();
    const all = state.groups || [];
    const match = all.filter((g) => !q || String(g.title || '').toLowerCase().includes(q) || String(g.id).includes(q));
    const groups = match.filter((g) => g.kind !== 'channel');
    const channels = match.filter((g) => g.kind === 'channel');
    shown = groups.concat(channels);
    list.textContent = '';
    let i = 0;
    const section = (title, items) => {
      if (!items.length) return;
      list.append(el('div', { class: 'listbox-group', text: title }));
      for (const g of items) {
        const index = i;
        const current = state.group && String(state.group.id) === String(g.id);
        const b = el('button', { type: 'button', class: 'option', role: 'option', 'aria-selected': String(current), dataset: { i: String(index) } },
          avatar(g.title, g.id, 'sm'), el('span', { class: 'option-text' }, g.title || String(g.id), el('small', { text: groupMeta(g) })), icon('check', 'option-check'));
        b.addEventListener('click', () => choose(g));
        b.addEventListener('pointermove', () => { if (active !== index) setActive(index); });
        list.append(b);
        i += 1;
      }
    };
    section(t('section_groups'), groups);
    section(t('section_channels'), channels);
    if (!shown.length) list.append(el('div', { class: 'listbox-empty', text: all.length ? t('no_match') : t('groups_empty_title') }));
    setActive(Math.max(0, shown.findIndex((g) => state.group && String(g.id) === String(state.group.id))));
  };
  input.addEventListener('input', () => { draw(); setActive(0); });
  input.addEventListener('keydown', (event) => {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); if (shown.length) setActive((active + (event.key === 'ArrowDown' ? 1 : -1) + shown.length) % shown.length); }
    else if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); if (shown[active]) choose(shown[active]); }
  });
  loadGroups().then(() => { draw(); pop.place(); }).catch((error) => { list.textContent = ''; list.append(el('div', { class: 'listbox-empty', text: error.message })); });
  input.focus({ preventScroll: true });
}
function navLink(item, scope, chat, extra) {
  const href = pagePath(scope, item.page, chat);
  const current = state.route && ((scope === 'group' && state.route.name === 'group') || (scope === 'account' && state.route.name === 'account')) && state.route.page === item.page;
  const node = el('a', { class: 'nav-item' + (extra ? ' ' + extra : ''), href, 'aria-current': current ? 'page' : null, dataset: { page: item.page } },
    icon(item.icon || 'dot', 'nav-icon'), el('span', { class: 'nav-text', text: pick(item.title) }));
  if (item.status && state.group && state.group.enabled && typeof state.group.enabled[item.status] === 'boolean') {
    const on = !!state.group.enabled[item.status];
    node.append(el('span', { class: 'status-dot' + (on ? ' is-on' : ''), dataset: { module: item.status }, title: on ? t('state_on') : t('state_off'), 'aria-label': on ? t('state_on') : t('state_off') }));
  }
  return node;
}
function renderNav() {
  const box = $('nav');
  box.textContent = '';
  const g = state.group;
  if (!g) {
    if (!state.chat) box.append(el('div', { class: 'nav-empty' }, el('p', { text: t('choose_group_hint') }), button({ label: t('all_groups'), icon: 'grid', kind: 'secondary', size: 'sm', href: '/p/groups' })));
    return;
  }
  for (const section of navFor(g.kind)) {
    const list = el('ul', { class: 'nav-list' });
    for (const item of section.items || []) list.append(el('li', {}, navLink(item, 'group', String(g.id))));
    box.append(el('div', { class: 'nav-section' }, el('p', { class: 'nav-heading', text: pick(section.title) }), list));
  }
}
function renderAccountNav() {
  const box = $('nav-account');
  box.textContent = '';
  const items = accountItems();
  if (!items.length) return;
  const list = el('ul', { class: 'nav-list' });
  for (const item of items) list.append(el('li', {}, navLink(item, 'account', null)));
  box.append(el('div', { class: 'nav-section' }, el('p', { class: 'nav-heading', text: t('my_account') }), list));
}
function pinInfo(page) {
  const found = anyItem(page);
  if (!found) return null;
  if (found.scope === 'account') {
    const allowed = accountItems().some((i) => i.page === page);
    return { item: found.item, href: pagePath('account', page), available: allowed, scope: 'account' };
  }
  if (!state.group) return { item: found.item, href: '/p/groups', available: true, needsGroup: true, scope: 'group' };
  const here = navFor(state.group.kind).some((s) => (s.items || []).some((i) => i.page === page));
  return { item: found.item, href: pagePath('group', page, String(state.group.id)), available: here, scope: 'group' };
}
function renderPins() {
  const box = $('pins');
  box.textContent = '';
  const section = el('div', { class: 'nav-section' }, el('p', { class: 'nav-heading', text: t('pins_title') }));
  const pins = state.pins.filter((p) => pinInfo(p));
  if (!pins.length) {
    section.append(el('p', { class: 'nav-hint', text: t('pins_hint') }));
    box.append(section);
    return;
  }
  const list = el('ul', { class: 'nav-list' });
  pins.forEach((page, index) => {
    const info = pinInfo(page);
    const current = state.route && state.route.page === page && ((info.scope === 'group' && state.route.name === 'group') || (info.scope === 'account' && state.route.name === 'account'));
    const remove = el('button', { type: 'button', class: 'pin-remove', 'aria-label': t('pin_remove') + '：' + pick(info.item.title), title: t('pin_remove') }, icon('x'));
    const link = el('a', { class: 'nav-item pin-item' + (info.available ? '' : ' is-unavailable'), href: info.href, 'aria-current': current ? 'page' : null, 'aria-disabled': info.available ? null : 'true', dataset: { page } },
      el('span', { class: 'pin-grip', 'aria-hidden': 'true' }, icon('grip')), icon(info.item.icon || 'dot', 'nav-icon'), el('span', { class: 'nav-text', text: pick(info.item.title) }), remove);
    remove.addEventListener('click', (event) => { event.preventDefault(); event.stopPropagation(); togglePin(page); });
    link.addEventListener('click', (event) => {
      if (event.defaultPrevented) return;
      if (!info.available) { event.preventDefault(); toast(t('pin_unavailable'), { tone: 'info' }); return; }
      if (info.needsGroup) { event.preventDefault(); toast(t('pin_need_group'), { tone: 'info' }); go('/p/groups'); }
    });
    link.addEventListener('keydown', (event) => {
      if (!event.altKey || (event.key !== 'ArrowUp' && event.key !== 'ArrowDown')) return;
      event.preventDefault();
      const to = index + (event.key === 'ArrowUp' ? -1 : 1);
      if (to < 0 || to >= pins.length) return;
      const next = pins.slice();
      next.splice(to, 0, next.splice(index, 1)[0]);
      savePins(next).then(() => { const again = $('pins').querySelector('.nav-item[data-page="' + page + '"]'); if (again) again.focus(); });
    });
    list.append(el('li', { dataset: { page } }, link));
  });
  sortable(list, { item: 'li', handle: '.pin-grip', axis: 'y', onEnd: () => savePins(Array.from(list.children).map((li) => li.dataset.page)) });
  section.append(list);
  box.append(section);
}
async function savePins(next) {
  const previous = state.pins;
  state.pins = next;
  renderPins();
  syncPinButton();
  try {
    const answer = await api.post('/api/pins', { pins: next }, { quiet: true });
    state.pins = Array.isArray(answer.pins) ? answer.pins : next;
  } catch (error) {
    state.pins = previous;
    if (error.status !== 401) toast(error.message, { tone: 'error' });
  }
  renderPins();
  syncPinButton();
}
function togglePin(page) {
  if (state.pins.includes(page)) { savePins(state.pins.filter((p) => p !== page)).then(() => toast(t('unpinned'), { duration: 1800 })); return; }
  if (state.pins.length >= state.pinsMax) { toast(t('pins_full', { n: state.pinsMax }), { tone: 'warn' }); return; }
  savePins(state.pins.concat(page)).then(() => { if (state.pins.includes(page)) toast(t('pinned'), { tone: 'ok', duration: 1800 }); });
}
function openNav() {
  const sidebar = $('sidebar');
  const scrim = $('scrim');
  sidebar.classList.add('is-open');
  scrim.hidden = false;
  requestAnimationFrame(() => scrim.classList.add('is-open'));
  $('nav-open').setAttribute('aria-expanded', 'true');
  document.body.style.overflow = 'hidden';
  state.navEscape = onEscape(closeNav);
  setTimeout(() => { const first = sidebar.querySelector('[aria-current="page"]') || sidebar.querySelector('.group-switch'); if (first) first.focus({ preventScroll: true }); }, 50);
}
function closeNav() {
  const sidebar = $('sidebar');
  if (!sidebar.classList.contains('is-open')) return;
  sidebar.classList.remove('is-open');
  const scrim = $('scrim');
  scrim.classList.remove('is-open');
  setTimeout(() => { if (!sidebar.classList.contains('is-open')) scrim.hidden = true; }, reduceMotion() ? 0 : 240);
  $('nav-open').setAttribute('aria-expanded', 'false');
  document.body.style.overflow = '';
  if (state.navEscape) { state.navEscape(); state.navEscape = null; }
}

// --------------------------------------------------------------- palette ---
let paletteOpen = false;
function paletteEntries() {
  const out = [];
  const g = state.group;
  if (g) {
    for (const section of navFor(g.kind)) {
      for (const item of section.items || []) out.push({ group: t('palette_pages'), title: pick(item.title), hint: pick(section.title), icon: item.icon, href: pagePath('group', item.page, String(g.id)), words: Object.values(item.title || {}).concat(item.page) });
    }
  }
  for (const item of accountItems()) out.push({ group: t('my_account'), title: pick(item.title), hint: '', icon: item.icon, href: pagePath('account', item.page), words: Object.values(item.title || {}).concat(item.page) });
  for (const c of state.groups || []) out.push({ group: t('palette_groups'), title: c.title || String(c.id), hint: groupMeta(c), icon: c.kind === 'channel' ? 'megaphone' : 'users', href: pagePath('group', 'overview', String(c.id)), words: [String(c.id)] });
  return out;
}
function openPalette() {
  if (paletteOpen || !state.me) return;
  paletteOpen = true;
  closeNav();
  const input = el('input', { type: 'text', placeholder: t('palette_ph'), 'aria-label': t('jump_label'), autocomplete: 'off', spellcheck: false, role: 'combobox', 'aria-expanded': 'true' });
  const list = el('div', { class: 'palette-list', role: 'listbox' });
  const foot = el('div', { class: 'palette-foot' },
    el('span', {}, el('kbd', { text: '↑' }), el('kbd', { text: '↓' }), t('palette_nav')),
    el('span', {}, el('kbd', { text: '↵' }), t('palette_open')),
    el('span', {}, el('kbd', { text: 'esc' }), t('palette_close')));
  const box = el('div', { class: 'palette', role: 'dialog', 'aria-modal': 'true', 'aria-label': t('jump_label') }, el('div', { class: 'palette-input' }, icon('search'), input), list, foot);
  const scrim = el('div', { class: 'scrim' });
  const wrap = el('div', { class: 'palette-wrap' }, scrim, box);
  const opener = document.activeElement;
  $('layer').append(wrap);
  let shown = [];
  let active = 0;
  const close = () => {
    if (!paletteOpen) return;
    paletteOpen = false;
    dropEscape();
    untrap();
    transient.delete(close);
    wrap.remove();
    if (opener && opener.focus && document.contains(opener)) opener.focus({ preventScroll: true });
  };
  const dropEscape = onEscape(close);
  const untrap = trapFocus(box);
  transient.add(close);
  scrim.addEventListener('click', close);
  const setActive = (i) => { active = i; for (const b of list.querySelectorAll('.palette-item')) b.classList.toggle('is-active', Number(b.dataset.i) === i); const b = list.querySelector('.palette-item[data-i="' + i + '"]'); if (b) b.scrollIntoView({ block: 'nearest' }); };
  const open = (entry) => { close(); go(entry.href); };
  const draw = () => {
    const q = input.value.trim().toLowerCase();
    const all = paletteEntries();
    if (q) {
      const score = (e) => {
        const title = e.title.toLowerCase();
        if (title.startsWith(q)) return 0;
        if (title.includes(q)) return 1;
        if (e.words.some((w) => String(w).toLowerCase().includes(q))) return 2;
        if ((e.hint || '').toLowerCase().includes(q)) return 3;
        return -1;
      };
      shown = all.map((e) => [score(e), e]).filter(([s]) => s >= 0).sort((a, b) => a[0] - b[0]).map(([, e]) => e).slice(0, 40);
    } else {
      const groups = all.filter((e) => e.group === t('palette_groups')).slice(0, 6);
      shown = all.filter((e) => e.group !== t('palette_groups')).concat(groups);
    }
    list.textContent = '';
    let group = null;
    shown.forEach((entry, i) => {
      if (!q && entry.group !== group) { group = entry.group; list.append(el('div', { class: 'palette-group', text: group })); }
      const b = el('button', { type: 'button', class: 'palette-item', role: 'option', tabIndex: -1, dataset: { i: String(i) } }, icon(entry.icon || 'dot'), el('span', { class: 'pi-text', text: entry.title }), entry.hint ? el('span', { class: 'pi-hint', text: entry.hint }) : null);
      b.addEventListener('click', () => open(entry));
      b.addEventListener('pointermove', () => { if (active !== i) setActive(i); });
      list.append(b);
    });
    if (!shown.length) list.append(el('div', { class: 'listbox-empty', text: t('no_match') }));
    setActive(0);
  };
  input.addEventListener('input', draw);
  input.addEventListener('keydown', (event) => {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); if (shown.length) setActive((active + (event.key === 'ArrowDown' ? 1 : -1) + shown.length) % shown.length); }
    else if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); if (shown[active]) open(shown[active]); }
  });
  draw();
  input.focus();
  if (!state.groups) loadGroups().then(() => { if (paletteOpen) draw(); }).catch(() => {});
}

// --------------------------------------------------------- notifications ---
function setUnread(n) {
  state.notes.unread = Number(n) || 0;
  $('bell-dot').hidden = !state.notes.unread;
}
async function pollNotes() {
  if (!state.me || document.visibilityState !== 'visible') return;
  try {
    const answer = await api.get('/api/notifications', { quiet: true });
    state.notes.items = Array.isArray(answer.items) ? answer.items : [];
    setUnread(answer.unread);
  } catch (_) { /* the next poll asks again */ }
}
function startNotes() {
  stopNotes();
  pollNotes();
  state.notes.timer = setInterval(pollNotes, 60000);
}
function stopNotes() { clearInterval(state.notes.timer); state.notes.timer = 0; }
document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'visible' && state.notes.timer) pollNotes(); });
async function openNotes() {
  const list = el('ul', { class: 'notes' });
  const panel = drawer({ title: t('notes_title'), description: t('notes_desc'), body: list });
  list.append(skeleton({ kind: 'text', count: 4 }));
  const unread = state.notes.unread;
  try {
    const answer = await api.get('/api/notifications', { quiet: true });
    state.notes.items = Array.isArray(answer.items) ? answer.items : [];
  } catch (error) {
    list.textContent = '';
    list.append(empty({ icon: 'alert-circle', title: t('load_failed'), text: error.message, compact: true }));
    return;
  }
  list.textContent = '';
  if (!state.notes.items.length) {
    panel.body.textContent = '';
    panel.body.append(empty({ icon: 'bell', title: t('notes_empty_title'), text: t('notes_empty_text') }));
  }
  state.notes.items.forEach((item, index) => {
    const text = el('p', { class: 'note-text', text: item.text || t('kind_' + (item.kind || 'text')) });
    const node = el('li', { class: 'note-item' + (index < unread ? ' is-unread' : '') },
      el('span', { class: 'note-icon' }, icon(KIND_ICON[item.kind] || 'message')),
      el('div', { class: 'note-body' }, text, el('time', { class: 'note-time', text: fmt.relative(item.at), title: fmt.date(item.at), datetime: item.at ? new Date(item.at * 1000).toISOString() : null })));
    text.addEventListener('click', () => node.classList.toggle('is-open'));
    list.append(node);
  });
  if (unread) {
    try { await api.post('/api/notifications/read', {}, { quiet: true }); setUnread(0); } catch (_) { /* stays unread */ }
  }
}

// -------------------------------------------------------- built-in pages ---
async function overviewPage(ctx) {
  const mount = ctx.mount;
  mount.append(skeleton({ kind: 'kpis' }), skeleton({ kind: 'rows', count: 3 }));
  let g;
  try { g = await ctx.refreshGroup(); } catch (error) { if (!ctx.alive() || error.status === 401) return; throw error; }
  if (!ctx.alive() || !g) return;
  mount.textContent = '';
  const channel = g.kind === 'channel';
  ctx.setDescription(t(channel ? 'ov_desc_channel' : 'ov_desc'));
  const rights = g.rights || {};
  if (g.bound === false) mount.append(callout({ tone: 'warn', title: t('ov_unbound_title'), text: t('ov_unbound_text') }));
  if (rights.admin === false) mount.append(callout({ tone: 'danger', title: t('ov_not_admin_title'), text: t('ov_not_admin_text') }));
  const today = g.today || {};
  const yesterday = g.yesterday || {};
  const kpis = el('div', { class: 'kpis' });
  for (const [key, glyph, label] of [['joined', 'user-plus', 'ov_joined'], ['left', 'user-minus', 'ov_left'], ['messages', 'message', 'ov_messages'], ['actions', 'shield', 'ov_actions']]) {
    const v = today[key];
    const y = yesterday[key];
    const delta = (v !== null && v !== undefined && y !== null && y !== undefined) ? v - y : null;
    kpis.append(el('div', { class: 'card kpi' },
      el('p', { class: 'kpi-label' }, icon(glyph), t(label)),
      el('p', { class: 'kpi-value' + (v === null || v === undefined ? ' is-none' : ''), text: fmt.number(v) }),
      y === null || y === undefined ? el('span', { class: 'kpi-delta', text: ' ' }) : el('span', { class: 'kpi-delta' + (delta > 0 ? ' is-up' : delta < 0 ? ' is-down' : '') }, delta ? icon(delta > 0 ? 'arrow-up' : 'arrow-down') : null, t('ov_yesterday', { n: fmt.number(y) }))));
  }
  mount.append(kpis);
  const tiles = el('div', { class: 'modgrid' });
  for (const section of navFor(g.kind)) {
    for (const item of section.items || []) {
      if (!item.status || !g.enabled || typeof g.enabled[item.status] !== 'boolean') continue;
      const on = !!g.enabled[item.status];
      tiles.append(el('a', { class: 'modtile' + (on ? ' is-on' : ''), href: pagePath('group', item.page, String(g.id)) },
        icon(item.icon || 'dot'), el('span', { class: 'mt-text', text: pick(item.title) }), el('span', { class: 'status-dot' + (on ? ' is-on' : ''), dataset: { module: item.status }, title: on ? t('state_on') : t('state_off') })));
    }
  }
  if (tiles.children.length) mount.append(card({ title: t('ov_modules'), description: t('ov_modules_desc'), body: tiles }));
  const rightList = el('ul', { class: 'rights' });
  for (const key of ['admin', 'delete', 'restrict', 'pin', 'invite']) {
    if (!(key in rights)) continue;
    const yes = !!rights[key];
    rightList.append(el('li', { class: yes ? 'is-yes' : 'is-no' }, el('span', { class: 'r-icon' }, icon(yes ? 'check' : 'x')),
      el('div', {}, el('strong', { text: t('right_' + key) }), el('span', { text: t('right_' + key + '_help') }))));
  }
  const recentList = el('ul', { class: 'recent' });
  for (const entry of (g.recent || []).slice(0, 8)) {
    recentList.append(el('li', {}, el('time', { text: fmt.time(entry.at), title: fmt.date(entry.at) }), el('span', { text: entry.text })));
  }
  const cols = el('div', { class: 'ov-cols' });
  if (rightList.children.length) cols.append(card({ title: t('ov_rights'), description: t('ov_rights_desc'), body: rightList }));
  cols.append(card({ title: t('ov_recent'), body: recentList.children.length ? recentList : empty({ icon: 'list', text: t('ov_recent_empty'), compact: true }) }));
  mount.append(cols);
}
function addLinks() {
  const bot = state.me && state.me.bot && state.me.bot.username;
  if (!bot) return null;
  return {
    group: 'https://t.me/' + bot + '?startgroup=true&admin=change_info+delete_messages+restrict_members+invite_users+pin_messages+manage_chat',
    channel: 'https://t.me/' + bot + '?startchannel=true&admin=post_messages+edit_messages+delete_messages+invite_users',
  };
}
async function groupsPage(ctx) {
  const mount = ctx.mount;
  ctx.setDescription(t('groups_desc'));
  const links = addLinks();
  if (links) ctx.header.actions.append(button({ label: t('add_group'), icon: 'plus', kind: 'primary', href: links.group, external: true }));
  mount.append(skeleton({ kind: 'cards', count: 6 }));
  let all;
  try { all = await loadGroups(true); } catch (error) { if (!ctx.alive() || error.status === 401) return; throw error; }
  if (!ctx.alive()) return;
  mount.textContent = '';
  if (!all.length) {
    const steps = el('ol', { class: 'steps-inline' }, el('li', { text: t('groups_step1') }), el('li', { text: t('groups_step2') }), el('li', { text: t('groups_step3') }));
    mount.append(el('div', { class: 'card' }, empty({ icon: 'users', title: t('groups_empty_title'), text: t('groups_empty_text'), body: steps,
      action: links ? { label: t('add_group'), icon: 'plus', href: links.group, external: true } : null,
      secondary: links ? { label: t('add_channel'), icon: 'megaphone', href: links.channel, external: true } : { label: t('refresh'), icon: 'refresh', onClick: () => render() } })));
    return;
  }
  const search = textInput({ placeholder: t('search_groups'), icon: 'search', type: 'search', onInput: () => draw() });
  const hasChannels = all.some((g) => g.kind === 'channel');
  const filter = hasChannels ? segmented({ options: [{ value: 'all', label: t('filter_all') }, { value: 'groups', label: t('section_groups') }, { value: 'channels', label: t('section_channels') }], value: 'all', onChange: () => draw() }) : null;
  const grid = el('div', { class: 'groups-grid' });
  mount.append(el('div', { class: 'toolbar' }, search.el, filter ? filter.el : null), grid);
  const last = local.get(KEYS.last);
  function draw() {
    const q = search.get().trim().toLowerCase();
    const mode = filter ? filter.get() : 'all';
    const list = all.filter((g) => (!q || String(g.title || '').toLowerCase().includes(q) || String(g.id).includes(q))
      && (mode === 'all' || (mode === 'channels' ? g.kind === 'channel' : g.kind !== 'channel')));
    grid.textContent = '';
    if (!list.length) { grid.append(el('div', { class: 'card' }, empty({ icon: 'search', text: t('groups_no_match', { q: search.get().trim() }), compact: true }))); return; }
    for (const g of list) {
      const meta = el('div', { class: 'gc-meta' }, pill(kindText(g.kind), { tone: 'outline' }));
      if (g.bound === false) meta.append(pill(t('not_bound'), { tone: 'warn', dot: true }));
      if (String(g.id) === last) meta.append(pill(t('current'), { tone: 'accent' }));
      meta.append(el('span', { class: 'gc-go' }, icon('arrow-right')));
      grid.append(el('a', { class: 'card group-card', href: pagePath('group', 'overview', String(g.id)) },
        el('div', { class: 'gc-top' }, avatar(g.title, g.id, 'lg'), el('div', { class: 'gc-title' }, el('strong', { text: g.title || String(g.id) }), el('small', { text: g.members !== null && g.members !== undefined ? t('members_n', { n: fmt.number(g.members) }) : String(g.id) }))),
        meta));
    }
  }
  draw();
}

// ----------------------------------------------------------------- login ---
function rememberAfter(path) { if (path && path !== '/' && path !== '/login') session.set(KEYS.after, path); }
function takeAfter() { const v = session.get(KEYS.after); session.set(KEYS.after, null); return v && v.startsWith('/') && !v.startsWith('//') ? v : null; }
function showLogin(info, status, bad) {
  $('boot').hidden = true;
  $('shell').hidden = true;
  $('login').hidden = false;
  closeTransient();
  const data = info || {};
  if (data.language) { state.lang = pickLanguage(data.language); applyStatic(); }
  document.title = t('login_title') + ' · ' + t('title');
  const bot = data.bot || {};
  const handle = bot.username ? '@' + bot.username : '';
  $('login-bot').textContent = bot.name || handle;
  const open = $('login-open');
  if (bot.username) {
    open.href = 'https://t.me/' + encodeURIComponent(bot.username);
    $('login-open-text').textContent = t('open_bot', { bot: handle });
    open.hidden = false;
  } else open.hidden = true;
  const line = $('login-status');
  line.textContent = '';
  if (status) {
    line.append(icon(bad ? 'alert-circle' : 'info'), el('span', { text: status }));
    line.hidden = false;
    line.classList.toggle('is-bad', !!bad);
  } else line.hidden = true;
  const widget = data.widget;
  const name = typeof widget === 'string' ? widget : widget && typeof widget === 'object' ? (widget.bot || widget.username || bot.username) : null;
  if (name && !$('widget-slot').firstChild) {
    // Telegram's own sign-in button: once the account is confirmed,
    // Telegram sends the browser back to /login with the signed account.
    const script = document.createElement('script');
    script.async = true;
    script.src = 'https://telegram.org/js/telegram-widget.js?22';
    script.setAttribute('data-telegram-login', name);
    script.setAttribute('data-size', 'large');
    script.setAttribute('data-radius', '10');
    script.setAttribute('data-userpic', 'false');
    script.setAttribute('data-request-access', 'write');
    script.setAttribute('data-auth-url', location.origin + '/login');
    $('widget-slot').appendChild(script);
    $('widget').hidden = false;
  }
}
async function fetchMe() {
  try {
    const data = await api.get('/api/me', { quiet: true, allowSignedOut: true });
    return { signedIn: true, data };
  } catch (error) {
    return { signedIn: false, data: (error && error.data) || {}, error };
  }
}
function signedOut() {
  if (!state.me) return;
  rememberAfter(location.pathname + location.search);
  state.me = null;
  state.group = null;
  state.chat = null;
  stopNotes();
  closeTransient();
  history.replaceState(null, '', '/login');
  fetchMe().then((info) => showLogin(info.data, t('signed_out'), true));
}
async function logout(all) {
  if (all && !(await confirmDialog({ title: t('logout_all_title'), text: t('logout_all_text'), confirm: t('logout_all'), tone: 'danger' }))) return;
  try { await api.post('/api/logout', { all: !!all }, { quiet: true, allowSignedOut: true }); } catch (_) { /* signed out either way */ }
  location.replace('/login');
}
function whoMenu(anchor) {
  const me = state.me || {};
  const user = me.user || {};
  const head = el('div', { class: 'menu-head' }, el('strong', { text: user.name || (user.username ? '@' + user.username : String(user.id || '')) }), user.username ? el('small', { text: '@' + user.username }) : null);
  menu(anchor, [
    { label: t('prefs'), icon: 'globe', hint: [LANG_NAMES[state.lang], me.timezone].filter(Boolean).join(' · '), onClick: () => go('/p/prefs') },
    'separator',
    { label: t('logout'), icon: 'logout', onClick: () => logout(false) },
    { label: t('logout_all'), icon: 'logout', danger: true, onClick: () => logout(true) },
  ], { head });
}

// ------------------------------------------------------------------ boot ---
function showShell() {
  $('boot').hidden = true;
  $('login').hidden = true;
  $('shell').hidden = false;
  const me = state.me;
  const name = brandName();
  $('brand-name').textContent = name;
  $('sidebar-brand').textContent = name;
  const user = me.user || {};
  const display = user.name || (user.username ? '@' + user.username : String(user.id || ''));
  $('who-name').textContent = display;
  const who = $('who-avatar');
  who.className = 'avatar h' + hue(user.id ?? display);
  who.textContent = initial(display);
  $('who').setAttribute('aria-label', display);
}
let wired = false;
function wire() {
  if (wired) return;
  wired = true;
  $('nav-open').addEventListener('click', openNav);
  $('nav-close').addEventListener('click', closeNav);
  $('scrim').addEventListener('click', closeNav);
  $('jump').addEventListener('click', openPalette);
  $('bell').addEventListener('click', openNotes);
  $('lang').addEventListener('click', () => langMenu($('lang')));
  $('login-lang').addEventListener('click', () => langMenu($('login-lang')));
  $('theme').addEventListener('click', () => themeMenu($('theme')));
  $('who').addEventListener('click', () => whoMenu($('who')));
  $('copy-web').addEventListener('click', () => copyText('/web'));
  $('login-theme').addEventListener('click', () => setTheme({ system: 'light', light: 'dark', dark: 'system' }[state.theme] || 'system'));
  document.addEventListener('keydown', (event) => {
    if ((isMac ? event.metaKey : event.ctrlKey) && !event.shiftKey && !event.altKey && event.key.toLowerCase() === 'k') {
      if (event.target.closest && event.target.closest('.rt-editor')) return;
      event.preventDefault();
      openPalette();
    }
  });
  // ↑ ↓ walk the sidebar's links without the mouse.
  $('sidebar-inner').addEventListener('keydown', (event) => {
    if ((event.key !== 'ArrowDown' && event.key !== 'ArrowUp') || event.altKey) return;
    const items = Array.from($('sidebar-inner').querySelectorAll('.group-switch, .nav-item'));
    const i = items.indexOf(document.activeElement);
    if (i < 0) return;
    event.preventDefault();
    const next = items[(i + (event.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length];
    next.focus();
  });
  window.matchMedia('(max-width: 860px)').addEventListener('change', (event) => { if (!event.matches) closeNav(); });
}
async function fetchLayout() {
  const response = await fetch('/layout.json', { credentials: 'same-origin', headers: { accept: 'application/json' } });
  if (!response.ok) throw new ApiError(response.status, codeOf(response.status), t('err_failed'));
  return response.json();
}
async function start(me) {
  state.me = me;
  state.lang = pickLanguage(chosenLanguage() || me.language);
  applyStatic();
  state.pins = Array.isArray(me.pins) ? me.pins.slice() : [];
  state.pinsMax = Number(me.pins_max) || 12;
  try {
    state.layout = await fetchLayout();
  } catch (error) {
    $('boot').hidden = true;
    $('login').hidden = true;
    $('shell').hidden = false;
    $('page').textContent = '';
    $('page').append(el('div', { class: 'card' }, empty({ icon: 'alert-circle', title: t('load_failed'), text: error.message || t('err_network'), action: { label: t('reload'), icon: 'refresh', onClick: () => location.reload() } })));
    return;
  }
  showShell();
  startNotes();
  render();
}
async function boot() {
  state.lang = pickLanguage(chosenLanguage() || undefined);
  applyTheme(readTheme());
  applyStatic();
  wire();
  const hash = new URLSearchParams(location.hash.slice(1));
  const token = hash.get('t');
  const query = new URLSearchParams(location.search);
  if (token || (query.get('hash') && query.get('id'))) {
    history.replaceState(null, '', '/login');
    showLogin(null, t('signing_in'));
    try {
      if (token) await api.post('/api/login', { token }, { quiet: true, allowSignedOut: true });
      else {
        const fields = {};
        for (const [key, value] of query) fields[key] = value;
        await api.post('/api/login/widget', fields, { quiet: true, allowSignedOut: true });
      }
      history.replaceState(null, '', takeAfter() || '/');
    } catch (error) {
      const info = await fetchMe();
      if (info.signedIn) { history.replaceState(null, '', '/'); start(info.data); return; }
      showLogin(info.data, error.status === 429 ? t('err_busy') : error.status === 0 ? t('err_network') : t('expired'), true);
      return;
    }
  }
  const me = await fetchMe();
  if (!me.signedIn) {
    if (location.pathname !== '/login') { rememberAfter(location.pathname + location.search); history.replaceState(null, '', '/login'); }
    showLogin(me.data, me.error && me.error.status === 0 ? t('err_network') : '', me.error && me.error.status === 0);
    return;
  }
  start(me.data);
}

boot();
