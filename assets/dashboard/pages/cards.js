// 網頁後台「E 名片」(1.1 補五十五, 10-21): 名片呼叫名單 card-callers、尊貴用戶
// card-vip、普通用戶 card-regular、美術素材與內建底圖庫 card-art，以及名片即時
// 預覽。資料與每個動作都走 /api/g/{chat}/cards/…（機器人原本的名片函式：權限
// 每次即時問、紀錄與 Telegram 相同、標記為網頁）；預覽是伺服器當場畫的 JPEG，
// 只顯示在這裡，不排工作、不送 Telegram。
//
// 別的頁面可以嵌入預覽：import { cardPreview } from '/pages/cards.js';
// mount.append(cardPreview(ctx, { vip: false }))。

const TEXTS = {
  'zh-TW': {
    title_callers: '名片呼叫名單', title_vip: '尊貴用戶', title_regular: '普通用戶', title_art: '名片美術素材',
    desc_callers: '誰 @ 別人時，機器人會出被 @ 那個人的名片。', desc_vip: '名單裡的人出尊貴名片；每個人可以有自己的頭銜。',
    desc_regular: '設為普通的人和他們的普通頭銜。', desc_art: '每個版式各自的底圖與前景框，以及內建底圖庫；換了整群一起生效。',
    tab_callers: '呼叫名單', tab_vip: '尊貴用戶', tab_regular: '普通用戶', tab_art: '美術素材', subnav: '群名片子頁',
    card_settings: '群名片設定', no_group: '先選一個群組。',
    card_off_title: '群名片目前關閉', card_off_text: '名單和素材都會保留；到「群名片設定」開啟後才會出名片。', open_settings: '打開群名片設定',
    member: '成員', id: '使用者編號', search_members: '搜尋名字、@用戶名或編號…', count_of: '{n} / {max} 人',
    no_match: '沒有符合「{q}」的成員。', copy_id: '複製編號', more: '更多',
    preview: '預覽', preview_of: '{name} 的名片', preview_note: '預覽只顯示在這裡，不會送到 Telegram。頭像和群內標記會向 Telegram 查詢，可能要幾秒。',
    preview_again: '重新產生', preview_failed: '預覽沒有產生成功', preview_mine_normal: '我的普通名片', preview_mine_vip: '我的尊貴名片',
    drawing: '正在畫名片…', apply: '套用', apply_hint: '一次最多 {n} 行；頭銜 1 到 {max} 字。',
    lines_ph: '@someone\n123456789 老闆\n@another -', username_note: '用 @用戶名 時，對方要先在有機器人的群裡發過言；機器人沒見過的用戶名一次最多查 5 個，找不到時請改用使用者編號。',
    type_first: '先填至少一行。', result_title: '套用結果', line_n: '第 {n} 行',
    st_premium: '已設為尊貴', st_already: '原本就是', st_set: '頭銜已設定', st_cleared: '頭銜已清除', st_untitled: '沒有變更',
    st_failed: '沒有套用', st_changed: '已更新', st_unchanged: '沒有變更', st_full: '名單已滿',
    who_calls: '誰能叫出名片', who_calls_help: '「所有人」時這份名單不起作用；「只有呼叫名單」時，只有名單裡的人和能操作機器人的人（業主、授權名單）@ 別人才會出名片。',
    who_everyone: '所有人', who_list: '只有呼叫名單',
    everyone_on: '現在群裡任何人 @ 別人都會出名片，這份名單暫時不起作用；改成「只有呼叫名單」才照名單。',
    list_rules: '只有名單裡的人 @ 別人，才會出被 @ 那個人的名片（管理員也要在名單裡）。能操作機器人的人（業主、授權名單）一律可以。',
    add_title: '加入呼叫名單', add_help: '填使用者編號或 @用戶名，可以一次填多個（空白、逗號或換行隔開）。有任何一個找不到，這次就不會加入任何人。',
    add_ph: '123456789\n@someone', add_btn: '加入名單', added: '已加入 {n} 人。', added_none: '他們本來就在名單上。',
    empty_callers_title: '名單是空的', empty_callers_text: '現在只有能操作機器人的人（業主、授權名單）能叫出名片。', add_first: '加入第一位',
    remove_caller_title: '把 {name} 移出呼叫名單？', remove_callers_title: '把選取的 {n} 人移出呼叫名單？',
    remove_caller_text: '移出後他 @ 別人就不會出名片（「所有人」都能叫的時候除外）。', removed: '已移出 {n} 人。', access_link: '控制權限',
    vip_rules_listed: '名單裡的人被呼叫時出尊貴名片（尊貴版式），膠囊顯示頭銜並帶金色勾勾，沒設頭銜的顯示「尊貴」。普通名單裡的人出普通名片，兩份名單都沒有的人不出名片。名單和頭銜只在本群有效。',
    vip_rules_open: '名單裡的人被呼叫時出尊貴名片（尊貴版式），膠囊顯示頭銜並帶金色勾勾，沒設頭銜的顯示「尊貴」。不在名單裡的人都是普通，出普通版式，膠囊顯示「普通」。名單和頭銜只在本群有效。',
    layout_vip: '尊貴版式：{style}', layout_normal: '普通版式：{style}', edit_art: '調整素材',
    set_vip_title: '設為尊貴／設定頭銜',
    vip_help: '每行一筆：「@用戶名」設為尊貴（已有的頭銜不變）、「@用戶名 頭銜」設為尊貴並設定頭銜、「@用戶名 -」清除頭銜（仍是尊貴）。用戶名可以換成使用者編號。設為尊貴的人會移出普通名單。',
    title_col: '頭銜', set_at: '設定時間', no_title: '（無頭銜）', edit_title: '改頭銜',
    edit_title_title: '{name} 的頭銜', edit_title_vip: '1 到 20 字；留空就是清除頭銜（仍是尊貴）。', edit_title_regular: '1 到 20 字；留空就是清除頭銜（仍是普通）。',
    title_label: '頭銜', title_too_long: '頭銜最多 20 字。',
    make_regular: '設為普通', make_regular_title: '把 {name} 設為普通？', make_regular_many: '把選取的 {n} 人設為普通？',
    make_regular_text: '頭銜會一併清除，他們會加進普通名單、出普通名片。', made_regular: '已設為普通 {n} 人。',
    some_skipped: '有 {n} 人剛被改過或已不在名單上，這次沒有變更他們。',
    empty_vip_title: '還沒有尊貴用戶', empty_vip_text: '在上面填「@用戶名」或「@用戶名 頭銜」，一次可以設定很多人。',
    go_regular: '普通用戶（{n}）', go_vip: '尊貴用戶（{n}）',
    reg_rules_listed: '名單裡的人被呼叫時出普通名片（普通版式），膠囊顯示自己的頭銜，沒設頭銜的顯示「普通」；兩份名單都沒有的人不出名片（群名片設定可以改成也出普通名片）。設為普通會移出尊貴名單（頭銜一併清除），設為尊貴會移出這份名單。名單只在本群有效。',
    reg_rules_open: '名單裡的人被呼叫時出普通名片（普通版式），膠囊顯示自己的頭銜，沒設頭銜的顯示「普通」。沒設尊貴的人本來就出普通名片，這份名單記下你設為普通的人和他們的頭銜。設為普通會移出尊貴名單（頭銜一併清除），設為尊貴會移出這份名單。名單只在本群有效。',
    set_regular_title: '設為普通／頭銜',
    regular_help: '每行一筆：「@用戶名」設為普通（已有的普通頭銜不變）、「@用戶名 頭銜」設為普通並設定頭銜、「@用戶名 -」清除頭銜（仍是普通）。用戶名可以換成使用者編號。設為普通會移出尊貴名單（尊貴頭銜一併清除）。',
    regular_title_col: '普通頭銜', remove_regular_title: '把 {name} 移出普通名單？', remove_regular_many: '把選取的 {n} 人移出普通名單？',
    remove_regular_text: '只是移出這份名單（普通頭銜一併移除）；他仍是普通。', remove_regular_listed: '只是移出這份名單（普通頭銜一併移除）。「只有名單裡的人出名片」開著，所以之後他被 @ 不會出名片。',
    empty_regular_title: '普通名單是空的', empty_regular_text: '在上面填「@用戶名」或「@用戶名 頭銜」，把成員設為普通。',
    remove_from_list: '移出名單',
    used_normal: '普通在用', used_vip: '尊貴在用', layout: '版式', art_preview: '預覽',
    preview_normal: '普通名片', preview_vip: '尊貴名片', preview_hint: '用你自己的資料，套這個版式和本群的素材畫出來。',
    bg_hint: '建議 {w}×{h}，至少 1040×540；PNG 或 JPEG，2MB 以內。上傳後自動裁成版式的尺寸。',
    fg_hint: '疊在資訊上面的圖，請用帶透明的 PNG；2MB 以內。', upload: '上傳', replace: '更換', uploading: '上傳中…', updated: '已更新。',
    builtin: '內建', fg_none: '沒有前景框', remove_bg_title: '移除本群的底圖？', remove_bg_text: '這個版式會換回內建預設的底圖，整群一起生效。',
    remove_fg_title: '移除前景框？', remove_fg_text: '這個版式不再疊前景框，整群一起生效。', removed_art: '已移除。',
    gallery_desc: '挑一張給本群的這個版式用，整群一起換（每個群各自挑）。用上面「上傳」傳的底圖會自動加進這裡，所有群共用（每個版式最多 {max} 張，滿了刪掉最舊的）。', in_use: '使用中',
    upload_delete: '從底圖庫刪除', upload_delete_title: '把「{name}」從底圖庫刪除？', upload_delete_text: '所有群的底圖庫都看不到它；正在用這張圖的群照常顯示。',
    upload_deleted: '已從底圖庫刪除。', upload_gone: '這張圖已不在底圖庫。',
    pick_title: '換成「{name}」？', pick_text: '本群所有用「{style}」版式的名片都會換成這張底圖。', picked: '已套用「{name}」。', use_this: '使用這張',
    too_big: '檔案超過 2MB，請先壓縮再上傳。', not_image: '請選 PNG 或 JPEG 圖片。', open_full: '在新分頁打開',
  },
  'zh-CN': {
    title_callers: '名片呼叫名单', title_vip: '尊贵用户', title_regular: '普通用户', title_art: '名片美术素材',
    desc_callers: '谁 @ 别人时，机器人会出被 @ 那个人的名片。', desc_vip: '名单里的人出尊贵名片；每个人可以有自己的头衔。',
    desc_regular: '设为普通的人和他们的普通头衔。', desc_art: '每个版式各自的底图与前景框，以及内建底图库；换了整群一起生效。',
    tab_callers: '呼叫名单', tab_vip: '尊贵用户', tab_regular: '普通用户', tab_art: '美术素材', subnav: '群名片子页',
    card_settings: '群名片设置', no_group: '先选一个群组。',
    card_off_title: '群名片当前关闭', card_off_text: '名单和素材都会保留；到「群名片设置」开启后才会出名片。', open_settings: '打开群名片设置',
    member: '成员', id: '用户编号', search_members: '搜索名字、@用户名或编号…', count_of: '{n} / {max} 人',
    no_match: '没有符合「{q}」的成员。', copy_id: '复制编号', more: '更多',
    preview: '预览', preview_of: '{name} 的名片', preview_note: '预览只显示在这里，不会发到 Telegram。头像和群内标记会向 Telegram 查询，可能要几秒。',
    preview_again: '重新生成', preview_failed: '预览没有生成成功', preview_mine_normal: '我的普通名片', preview_mine_vip: '我的尊贵名片',
    drawing: '正在画名片…', apply: '应用', apply_hint: '一次最多 {n} 行；头衔 1 到 {max} 个字。',
    lines_ph: '@someone\n123456789 老板\n@another -', username_note: '用 @用户名 时，对方要先在有机器人的群里发过言；机器人没见过的用户名一次最多查 5 个，找不到时请改用用户编号。',
    type_first: '先填至少一行。', result_title: '应用结果', line_n: '第 {n} 行',
    st_premium: '已设为尊贵', st_already: '原本就是', st_set: '头衔已设置', st_cleared: '头衔已清除', st_untitled: '没有变更',
    st_failed: '没有应用', st_changed: '已更新', st_unchanged: '没有变更', st_full: '名单已满',
    who_calls: '谁能叫出名片', who_calls_help: '「所有人」时这份名单不起作用；「只有呼叫名单」时，只有名单里的人和能操作机器人的人（业主、授权名单）@ 别人才会出名片。',
    who_everyone: '所有人', who_list: '只有呼叫名单',
    everyone_on: '现在群里任何人 @ 别人都会出名片，这份名单暂时不起作用；改成「只有呼叫名单」才照名单。',
    list_rules: '只有名单里的人 @ 别人，才会出被 @ 那个人的名片（管理员也要在名单里）。能操作机器人的人（业主、授权名单）一律可以。',
    add_title: '加入呼叫名单', add_help: '填用户编号或 @用户名，可以一次填多个（空格、逗号或换行隔开）。有任何一个找不到，这次就不会加入任何人。',
    add_ph: '123456789\n@someone', add_btn: '加入名单', added: '已加入 {n} 人。', added_none: '他们本来就在名单上。',
    empty_callers_title: '名单是空的', empty_callers_text: '现在只有能操作机器人的人（业主、授权名单）能叫出名片。', add_first: '加入第一位',
    remove_caller_title: '把 {name} 移出呼叫名单？', remove_callers_title: '把选中的 {n} 人移出呼叫名单？',
    remove_caller_text: '移出后他 @ 别人就不会出名片（「所有人」都能叫的时候除外）。', removed: '已移出 {n} 人。', access_link: '控制权限',
    vip_rules_listed: '名单里的人被呼叫时出尊贵名片（尊贵版式），胶囊显示头衔并带金色勾勾，没设头衔的显示“尊贵”。普通名单里的人出普通名片，两份名单都没有的人不出名片。名单和头衔只在本群有效。',
    vip_rules_open: '名单里的人被呼叫时出尊贵名片（尊贵版式），胶囊显示头衔并带金色勾勾，没设头衔的显示“尊贵”。不在名单里的人都是普通，出普通版式，胶囊显示“普通”。名单和头衔只在本群有效。',
    layout_vip: '尊贵版式：{style}', layout_normal: '普通版式：{style}', edit_art: '调整素材',
    set_vip_title: '设为尊贵／设置头衔',
    vip_help: '每行一笔：“@用户名”设为尊贵（已有的头衔不变）、“@用户名 头衔”设为尊贵并设置头衔、“@用户名 -”清除头衔（仍是尊贵）。用户名可以换成用户编号。设为尊贵的人会移出普通名单。',
    title_col: '头衔', set_at: '设置时间', no_title: '（无头衔）', edit_title: '改头衔',
    edit_title_title: '{name} 的头衔', edit_title_vip: '1 到 20 个字；留空就是清除头衔（仍是尊贵）。', edit_title_regular: '1 到 20 个字；留空就是清除头衔（仍是普通）。',
    title_label: '头衔', title_too_long: '头衔最多 20 个字。',
    make_regular: '设为普通', make_regular_title: '把 {name} 设为普通？', make_regular_many: '把选中的 {n} 人设为普通？',
    make_regular_text: '头衔会一并清除，他们会加进普通名单、出普通名片。', made_regular: '已设为普通 {n} 人。',
    some_skipped: '有 {n} 人刚被改过或已不在名单上，这次没有变更他们。',
    empty_vip_title: '还没有尊贵用户', empty_vip_text: '在上面填“@用户名”或“@用户名 头衔”，一次可以设置很多人。',
    go_regular: '普通用户（{n}）', go_vip: '尊贵用户（{n}）',
    reg_rules_listed: '名单里的人被呼叫时出普通名片（普通版式），胶囊显示自己的头衔，没设头衔的显示“普通”；两份名单都没有的人不出名片（群名片设置可以改成也出普通名片）。设为普通会移出尊贵名单（头衔一并清除），设为尊贵会移出这份名单。名单只在本群有效。',
    reg_rules_open: '名单里的人被呼叫时出普通名片（普通版式），胶囊显示自己的头衔，没设头衔的显示“普通”。没设尊贵的人本来就出普通名片，这份名单记下你设为普通的人和他们的头衔。设为普通会移出尊贵名单（头衔一并清除），设为尊贵会移出这份名单。名单只在本群有效。',
    set_regular_title: '设为普通／头衔',
    regular_help: '每行一笔：“@用户名”设为普通（已有的普通头衔不变）、“@用户名 头衔”设为普通并设置头衔、“@用户名 -”清除头衔（仍是普通）。用户名可以换成用户编号。设为普通会移出尊贵名单（尊贵头衔一并清除）。',
    regular_title_col: '普通头衔', remove_regular_title: '把 {name} 移出普通名单？', remove_regular_many: '把选中的 {n} 人移出普通名单？',
    remove_regular_text: '只是移出这份名单（普通头衔一并移除）；他仍是普通。', remove_regular_listed: '只是移出这份名单（普通头衔一并移除）。“只有名单里的人出名片”开着，所以之后他被 @ 不会出名片。',
    empty_regular_title: '普通名单是空的', empty_regular_text: '在上面填“@用户名”或“@用户名 头衔”，把成员设为普通。',
    remove_from_list: '移出名单',
    used_normal: '普通在用', used_vip: '尊贵在用', layout: '版式', art_preview: '预览',
    preview_normal: '普通名片', preview_vip: '尊贵名片', preview_hint: '用你自己的资料，套这个版式和本群的素材画出来。',
    bg_hint: '建议 {w}×{h}，至少 1040×540；PNG 或 JPEG，2MB 以内。上传后自动裁成版式的尺寸。',
    fg_hint: '叠在信息上面的图，请用带透明的 PNG；2MB 以内。', upload: '上传', replace: '更换', uploading: '上传中…', updated: '已更新。',
    builtin: '内建', fg_none: '没有前景框', remove_bg_title: '移除本群的底图？', remove_bg_text: '这个版式会换回内建预设的底图，整群一起生效。',
    remove_fg_title: '移除前景框？', remove_fg_text: '这个版式不再叠前景框，整群一起生效。', removed_art: '已移除。',
    gallery_desc: '挑一张给本群的这个版式用，整群一起换（每个群各自挑）。用上面「上传」传的底图会自动加进这里，所有群共用（每个版式最多 {max} 张，满了删掉最旧的）。', in_use: '使用中',
    upload_delete: '从底图库删除', upload_delete_title: '把「{name}」从底图库删除？', upload_delete_text: '所有群的底图库都看不到它；正在用这张图的群照常显示。',
    upload_deleted: '已从底图库删除。', upload_gone: '这张图已不在底图库。',
    pick_title: '换成「{name}」？', pick_text: '本群所有用「{style}」版式的名片都会换成这张底图。', picked: '已套用「{name}」。', use_this: '使用这张',
    too_big: '文件超过 2MB，请先压缩再上传。', not_image: '请选 PNG 或 JPEG 图片。', open_full: '在新标签页打开',
  },
  en: {
    title_callers: 'Card callers', title_vip: 'VIP members', title_regular: 'Regular members', title_art: 'Card artwork',
    desc_callers: 'Who gets a card drawn for the person they @mention.', desc_vip: 'Listed members get the VIP card, each with a title of their own if you like.',
    desc_regular: 'The members you set to regular, and their regular titles.', desc_art: 'Each layout’s background and overlay, and the built-in gallery; a change applies to the whole group.',
    tab_callers: 'Callers', tab_vip: 'VIP', tab_regular: 'Regular', tab_art: 'Artwork', subnav: 'Card pages',
    card_settings: 'Card settings', no_group: 'Choose a group first.',
    card_off_title: 'Cards are off', card_off_text: 'The lists and the artwork are kept; cards go out once they are on in Card settings.', open_settings: 'Open card settings',
    member: 'Member', id: 'User ID', search_members: 'Search names, @usernames or IDs…', count_of: '{n} / {max}',
    no_match: 'Nobody matches “{q}”.', copy_id: 'Copy ID', more: 'More',
    preview: 'Preview', preview_of: '{name}’s card', preview_note: 'The preview shows here only; nothing is sent to Telegram. The photo and group tag are asked of Telegram, which may take a few seconds.',
    preview_again: 'Draw again', preview_failed: 'The preview could not be drawn', preview_mine_normal: 'My regular card', preview_mine_vip: 'My VIP card',
    drawing: 'Drawing the card…', apply: 'Apply', apply_hint: 'Up to {n} lines at once; a title is 1 to {max} characters.',
    lines_ph: '@someone\n123456789 Boss\n@another -', username_note: 'An @username works once that member has posted in a group with the bot; at most 5 usernames the bot has not seen are looked up at a time. Otherwise use the user ID.',
    type_first: 'Enter at least one line.', result_title: 'Result', line_n: 'Line {n}',
    st_premium: 'Now VIP', st_already: 'Already', st_set: 'Title set', st_cleared: 'Title cleared', st_untitled: 'No change',
    st_failed: 'Not applied', st_changed: 'Updated', st_unchanged: 'No change', st_full: 'List full',
    who_calls: 'Who calls cards up', who_calls_help: 'With “Everyone”, this list does nothing; with “The list only”, only listed members and whoever operates the bot (its owners, the authorized list) get a card by @mentioning someone.',
    who_everyone: 'Everyone', who_list: 'The list only',
    everyone_on: 'Anyone in the group gets a card by @mentioning someone, so this list does nothing for now; switch to “The list only” to use it.',
    list_rules: 'Only listed members get the card of whoever they @mention (administrators too need to be listed). Whoever operates the bot (its owners, the authorized list) always may.',
    add_title: 'Add callers', add_help: 'Enter user IDs or @usernames, several at once (separated by spaces, commas or lines). If any one is not found, nobody is added.',
    add_ph: '123456789\n@someone', add_btn: 'Add', added: 'Added {n}.', added_none: 'They were on the list already.',
    empty_callers_title: 'Nobody on the list', empty_callers_text: 'Only whoever operates the bot (its owners, the authorized list) calls cards up now.', add_first: 'Add the first one',
    remove_caller_title: 'Remove {name} from the callers?', remove_callers_title: 'Remove the {n} selected from the callers?',
    remove_caller_text: 'Their @mentions will no longer bring up cards (unless everyone may call them up).', removed: 'Removed {n}.', access_link: 'Permissions',
    vip_rules_listed: 'Listed members get the VIP card (the VIP layout), their title in the capsule with a gold tick, or “VIP” without one. The regular list’s members get the regular card; anyone on neither list gets none. The lists and the titles apply in this group only.',
    vip_rules_open: 'Listed members get the VIP card (the VIP layout), their title in the capsule with a gold tick, or “VIP” without one. Everyone else is regular: the regular layout and “Regular”. The list and the titles apply in this group only.',
    layout_vip: 'VIP layout: {style}', layout_normal: 'Regular layout: {style}', edit_art: 'Artwork',
    set_vip_title: 'Make VIP / set titles',
    vip_help: 'One per line: “@username” makes them VIP (a title they have stays), “@username title” makes them VIP with this title, “@username -” clears the title (still VIP). A user ID works in place of the username. Members made VIP leave the regular list.',
    title_col: 'Title', set_at: 'Set at', no_title: '(no title)', edit_title: 'Edit title',
    edit_title_title: '{name}’s title', edit_title_vip: '1 to 20 characters; leave it empty to clear the title (still VIP).', edit_title_regular: '1 to 20 characters; leave it empty to clear the title (still regular).',
    title_label: 'Title', title_too_long: 'A title is at most 20 characters.',
    make_regular: 'Make regular', make_regular_title: 'Make {name} regular?', make_regular_many: 'Make the {n} selected regular?',
    make_regular_text: 'Their titles go too; they join the regular list and get the regular card.', made_regular: 'Made {n} regular.',
    some_skipped: '{n} were just changed or are gone, so they were left as they are.',
    empty_vip_title: 'No VIP members yet', empty_vip_text: 'Enter “@username” or “@username title” above, as many at once as you like.',
    go_regular: 'Regular members ({n})', go_vip: 'VIP members ({n})',
    reg_rules_listed: 'Listed members get the regular card (the regular layout) with their own title in the capsule, or “Regular” without one; anyone on neither list gets none (Card settings can give them the regular card). Making someone regular takes them off the VIP list (their title too), and making them VIP takes them off this one. The list applies in this group only.',
    reg_rules_open: 'Listed members get the regular card (the regular layout) with their own title in the capsule, or “Regular” without one. Anyone not VIP gets it anyway; this list keeps whom you made regular, and their titles. Making someone regular takes them off the VIP list (their title too), and making them VIP takes them off this one. The list applies in this group only.',
    set_regular_title: 'Make regular / titles',
    regular_help: 'One per line: “@username” makes them regular (a regular title they have stays), “@username title” makes them regular with this title, “@username -” clears the title (still regular). A user ID works in place of the username. Members made regular leave the VIP list (their VIP title too).',
    regular_title_col: 'Regular title', remove_regular_title: 'Take {name} off the regular list?', remove_regular_many: 'Take the {n} selected off the regular list?',
    remove_regular_text: 'Only off this list (with their regular title); they stay regular.', remove_regular_listed: 'Only off this list (with their regular title). “Cards for listed members only” is on, so their @mentions get no card afterwards.',
    empty_regular_title: 'The regular list is empty', empty_regular_text: 'Enter “@username” or “@username title” above to make members regular.',
    remove_from_list: 'Take off the list',
    used_normal: 'Used: regular', used_vip: 'Used: VIP', layout: 'Layout', art_preview: 'Preview',
    preview_normal: 'Regular card', preview_vip: 'VIP card', preview_hint: 'Your own card, drawn with this layout and this group’s artwork.',
    bg_hint: '{w}×{h} recommended, at least 1040×540; PNG or JPEG up to 2MB. It is cut to the layout’s size.',
    fg_hint: 'Drawn above the information: use a PNG with transparency, up to 2MB.', upload: 'Upload', replace: 'Replace', uploading: 'Uploading…', updated: 'Updated.',
    builtin: 'Built-in', fg_none: 'No overlay', remove_bg_title: 'Remove this group’s background?', remove_bg_text: 'This layout goes back to the built-in background for the whole group.',
    remove_fg_title: 'Remove the overlay?', remove_fg_text: 'This layout no longer draws an overlay, for the whole group.', removed_art: 'Removed.',
    gallery_desc: 'Pick one for this layout in this group; it changes for the whole group (each group picks its own). Backgrounds sent with Upload above join this gallery, shared by all groups (up to {max} a layout; the oldest goes when it is full).', in_use: 'In use',
    upload_delete: 'Delete from the gallery', upload_delete_title: 'Delete “{name}” from the gallery?', upload_delete_text: 'No group’s gallery shows it any more; groups using it keep showing it.',
    upload_deleted: 'Deleted from the gallery.', upload_gone: 'That picture is no longer in the gallery.',
    pick_title: 'Use “{name}”?', pick_text: 'Every card in this group with the “{style}” layout gets this background.', picked: 'Applied “{name}”.', use_this: 'Use this',
    too_big: 'The file is over 2MB; compress it first.', not_image: 'Choose a PNG or JPEG image.', open_full: 'Open in a new tab',
  },
};

const ORDER = ['card-callers', 'card-vip', 'card-regular', 'card-art'];
const TAB = { 'card-callers': ['tab_callers', 'megaphone'], 'card-vip': ['tab_vip', 'crown'], 'card-regular': ['tab_regular', 'user'], 'card-art': ['tab_art', 'palette'] };
const STYLES = ['black_gold', 'glass', 'terminal', 'gold_ring', 'blur'];
const ART_MAX = 2 * 1024 * 1024;

const base = (ctx) => '/api/g/' + encodeURIComponent(ctx.chat) + '/cards';
const T_of = (ctx) => ctx.ui.translator(TEXTS);
/** A member's name as the page shows it. */
function nameOf(row) {
  if (!row) return '';
  return row.name || (row.username ? '@' + row.username : String(row.id));
}
/** Telegram's text box words on one line (titles, names). */
function oneLine(text) { return String(text || '').replace(/[\r\n]+/g, ' ').trim(); }

// -------------------------------------------------------------- shared ---

/** The page head: title, one line of description, and the way back to 群名片設定. */
function head(ctx, T, page) {
  const key = { 'card-callers': 'callers', 'card-vip': 'vip', 'card-regular': 'regular', 'card-art': 'art' }[page];
  ctx.setTitle(T('title_' + key));
  ctx.setDescription(T('desc_' + key));
  document.title = T('title_' + key) + (ctx.group && ctx.group.title ? ' · ' + ctx.group.title : '');
  const slot = ctx.header.actions;
  if (slot) slot.append(ctx.ui.button({ label: T('card_settings'), icon: 'id-card', kind: 'secondary', size: 'sm', href: ctx.href('card') }));
}
/** The four card pages, one click apart. */
function subnav(ctx, T, current, counts = {}) {
  const { el, icon } = ctx;
  const nav = el('nav', { class: 'cards-subnav', 'aria-label': T('subnav') });
  for (const page of ORDER) {
    const [label, glyph] = TAB[page];
    const count = counts[page];
    nav.append(el('a', { class: 'cards-subnav-item' + (page === current ? ' is-current' : ''), href: ctx.href(page), 'aria-current': page === current ? 'page' : null },
      icon(glyph), el('span', { text: T(label) }), count === undefined || count === null ? null : el('span', { class: 'cards-subnav-count num', text: String(count) })));
  }
  return nav;
}
function noGroup(ctx, T) {
  ctx.mount.append(ctx.ui.card({ body: ctx.ui.empty({ icon: 'grid', title: T('no_group'), action: { label: ctx.t('all_groups'), icon: 'grid', href: '/p/groups' } }) }));
}
/** Cards switched off: the lists still work, nothing goes out. */
function offNotice(ctx, T, view) {
  if (!view || view.enabled !== false) return null;
  return ctx.ui.callout({ tone: 'warn', title: T('card_off_title'), text: T('card_off_text'), action: { label: T('open_settings'), href: ctx.href('card') } });
}
/** A member in a table cell: avatar, name, @username or ID. */
function memberCell(ctx, row) {
  const { el, ui } = ctx;
  const name = nameOf(row);
  const sub = row.username && row.name ? '@' + row.username : row.name || row.username ? String(row.id) : '';
  return el('div', { class: 'cards-member' }, ui.avatar(name, row.id, 'sm'),
    el('div', { class: 'cards-member-text' }, el('strong', { text: name, title: name }), sub ? el('span', { text: sub }) : null));
}
function idCell(ctx, T, row) {
  const { el, icon, ui } = ctx;
  const chip = el('button', { type: 'button', class: 'code-chip cards-id', title: T('copy_id'), 'aria-label': T('copy_id') + ' ' + row.id }, String(row.id), icon('copy'));
  chip.addEventListener('click', () => ui.copy(String(row.id)));
  return chip;
}
/** Rows matching the search box. */
function matches(row, q) {
  if (!q) return true;
  const needle = q.toLowerCase().replace(/^@/, '');
  return String(row.id).includes(needle) || String(row.name || '').toLowerCase().includes(needle)
    || String(row.username || '').toLowerCase().includes(needle) || String(row.title || '').toLowerCase().includes(needle);
}
/** A search box and a count, for a table's toolbar. */
function toolbar(ctx, T, onSearch, extra) {
  const { el, ui } = ctx;
  const search = ui.text({ placeholder: T('search_members'), icon: 'search', type: 'search', onInput: ui.debounce((v) => onSearch(v.trim()), 120) });
  const count = el('span', { class: 'cards-count num' });
  return { el: el('div', { class: 'cards-toolbar' }, search.el, el('span', { class: 'spacer' }), count, extra || null), count, search };
}
/** A picture from the API: a blob URL for an <img>, or an Error with the server's own words. */
async function fetchPicture(ctx, path) {
  let response;
  try { response = await fetch(path, { credentials: 'same-origin', headers: { accept: 'image/*, application/json' } }); }
  catch (_) { throw new Error(ctx.t('err_network')); }
  if (response.ok) return URL.createObjectURL(await response.blob());
  let message = '';
  try { const data = await response.json(); message = data && typeof data.message === 'string' ? data.message : ''; } catch (_) { /* not JSON */ }
  // Signed out: let the app's own request take the person to the sign-in page.
  if (response.status === 401) ctx.api.get('/api/me').catch(() => {});
  const error = new Error(message || ctx.t('err_failed'));
  error.status = response.status;
  throw error;
}
/** A file sent as the request's body (the artwork upload); the JSON answer. */
async function sendFile(ctx, T, path, file) {
  let response;
  try {
    response = await fetch(path, { method: 'POST', credentials: 'same-origin', body: file,
      headers: { accept: 'application/json', 'x-dashboard': '1', 'content-type': file.type || 'application/octet-stream' } });
  } catch (_) { throw new Error(ctx.t('err_network')); }
  let data = null;
  try { data = await response.json(); } catch (_) { data = null; }
  if (response.ok) return data || {};
  if (response.status === 401) ctx.api.get('/api/me').catch(() => {});
  const error = new Error((data && typeof data.message === 'string' && data.message) || (response.status === 413 ? T('too_big') : ctx.t('err_failed')));
  error.status = response.status;
  throw error;
}

/**
 * 名片即時預覽: a card drawn by the server for this group, shown in place.
 * opts: { vip, style, member, label } → node with .refresh(next opts).
 * Other page modules may embed it (the 群名片 settings page).
 */
export function cardPreview(ctx, opts = {}) {
  const { el, ui } = ctx;
  const T = T_of(ctx);
  let current = Object.assign({}, opts);
  let url = null;
  let seq = 0;
  const frame = el('div', { class: 'cards-preview-frame' });
  const status = el('p', { class: 'cards-preview-status', role: 'status' });
  const again = ui.button({ label: T('preview_again'), icon: 'refresh', kind: 'ghost', size: 'sm' });
  const node = el('div', { class: 'cards-preview' }, frame, el('div', { class: 'cards-preview-foot' }, status, again));
  const ratio = (size) => { if (Array.isArray(size) && size[0] && size[1]) frame.style.aspectRatio = size[0] + ' / ' + size[1]; };
  ratio(current.size || [1280, 650]);
  async function draw() {
    const mine = ++seq;
    frame.textContent = '';
    frame.classList.add('is-loading');
    frame.append(el('div', { class: 'sk cards-preview-sk' }));
    status.textContent = T('drawing');
    again.disabled = true;
    const query = new URLSearchParams();
    if (current.vip) query.set('vip', 'true');
    if (current.style) query.set('style', current.style);
    if (current.member) query.set('member', String(current.member));
    try {
      const next = await fetchPicture(ctx, base(ctx) + '/preview?' + query);
      if (mine !== seq || !ctx.alive()) { URL.revokeObjectURL(next); return; }
      if (url) URL.revokeObjectURL(url);
      url = next;
      frame.textContent = '';
      frame.classList.remove('is-loading');
      const img = el('img', { class: 'cards-preview-img', src: url, alt: current.label || T('preview') });
      frame.append(img);
      status.textContent = T('preview_note');
    } catch (error) {
      if (mine !== seq) return;
      frame.textContent = '';
      frame.classList.remove('is-loading');
      frame.append(ui.empty({ icon: 'alert-circle', title: T('preview_failed'), text: error.message, compact: true }));
      status.textContent = '';
    } finally {
      if (mine === seq) again.disabled = false;
    }
  }
  again.addEventListener('click', () => draw());
  ctx.onLeave(() => { seq += 1; if (url) URL.revokeObjectURL(url); url = null; });
  node.refresh = (next) => { if (next) { current = Object.assign({}, current, next); ratio(current.size); } return draw(); };
  draw();
  return node;
}
/** A listed member's card, in a drawer. */
function previewDrawer(ctx, T, row) {
  const preview = cardPreview(ctx, { member: row.id, label: T('preview_of', { name: nameOf(row) }) });
  ctx.ui.drawer({ title: T('preview_of', { name: nameOf(row) }), description: String(row.id), body: preview, wide: true });
}

/** A 设为尊贵／设为普通 result, line by line, as the bot reports it. */
function reportView(ctx, T, report) {
  const { el, ui } = ctx;
  const tone = { premium: 'ok', set: 'ok', cleared: 'ok', changed: 'ok', already: 'neutral', untitled: 'neutral', unchanged: 'neutral', failed: 'danger', full: 'danger' };
  const list = el('ol', { class: 'cards-report' });
  for (const line of report.lines || []) {
    const failed = line.status === 'failed' || line.status === 'full';
    list.append(el('li', { class: 'cards-report-line' + (failed ? ' is-failed' : '') },
      ui.pill(T('st_' + line.status), { tone: tone[line.status] || 'neutral' }),
      el('div', { class: 'cards-report-text' },
        el('strong', { text: failed && line.status === 'failed' ? T('line_n', { n: line.number }) + '「' + oneLine(line.line).slice(0, 40) + '」' : line.name || oneLine(line.line) }),
        el('span', { text: line.message || '' }))));
  }
  return el('div', { class: 'cards-result' }, el('p', { class: 'cards-result-summary', text: report.summary || '' }), list);
}
/** The typed-lines card (设为尊贵 or 设为普通): a box, its help, Apply, and the result under it. */
function linesCard(ctx, T, { title, help, path, maxLines, maxTitle, onApplied }) {
  const { el, ui } = ctx;
  const box = ui.textarea({ rows: 4, placeholder: T('lines_ph'), mono: true });
  const f = ui.field({ label: title, help: help + '\n' + T('username_note'), control: box, wide: true });
  const result = el('div', { class: 'cards-result-slot' });
  const go = ui.button({ label: T('apply'), icon: 'check', kind: 'primary' });
  const hint = el('span', { class: 'muted cards-apply-hint', text: T('apply_hint', { n: maxLines || 50, max: maxTitle || 20 }) });
  f.setActions([hint, go]);
  go.addEventListener('click', async () => {
    const text = box.get();
    f.setError('');
    if (!text.trim()) { f.setError(T('type_first')); box.focus(); return; }
    let report;
    try {
      report = await ui.busy(go, ctx.api.post(path, { text, request: ctx.api.requestId() }, { quiet: true }));
    } catch (error) {
      if (error.status === 401) return;
      f.setError(error.message);
      return;
    }
    result.textContent = '';
    result.append(reportView(ctx, T, report));
    const failed = (report.counts && report.counts.failed) || 0;
    if (!failed) box.set('');
    else box.set((report.lines || []).filter((l) => l.status === 'failed' || l.status === 'full').map((l) => l.line).join('\n'));
    f.setSaved();
    if (onApplied) onApplied(report);
  });
  return el('div', {}, ui.card({ body: [f.el] }), result);
}
/** A table of members with a search box; `columns` after the member. */
function memberTable(ctx, T, { columns, batch, empty, max, extra, onRowClick }) {
  const { ui } = ctx;
  let all = [];
  let q = '';
  let most = max;
  // The table reads this when it draws an empty page: the list's own words,
  // or (a search that found nobody) the search's.
  const emptyState = Object.assign({}, empty);
  const bar = toolbar(ctx, T, (value) => { q = value; draw(); }, extra);
  const table = ui.table({
    rowKey: 'id', selectable: !!batch, batch, pageSize: 20, toolbar: bar.el, onRowClick,
    columns: [{ key: 'member', label: T('member'), render: (row) => memberCell(ctx, row), sortable: true, sort: (row) => nameOf(row).toLowerCase() }].concat(columns),
    rows: [], empty: emptyState,
  });
  function draw() {
    const rows = all.filter((row) => matches(row, q));
    bar.count.textContent = most ? T('count_of', { n: all.length, max: most }) : String(all.length);
    if (q && !rows.length) Object.assign(emptyState, { icon: 'search', title: T('no_match', { q }), text: '', action: null });
    else Object.assign(emptyState, empty);
    table.setRows(rows);
  }
  return {
    el: table.el,
    set(rows, limit) { all = rows || []; if (limit) most = limit; draw(); },
    clearSelection: () => table.clearSelection(),
  };
}
/** Row actions as small icon buttons. */
function rowActions(ctx, actions) {
  const { el, ui } = ctx;
  return el('div', { class: 'cards-row-actions' }, actions.filter(Boolean).map((a) => ui.iconButton({ icon: a.icon, label: a.label, size: 'sm', className: a.danger ? 'is-danger' : '', onClick: a.onClick })));
}

// ------------------------------------------------------------- callers ---

async function callersPage(ctx) {
  const { el, ui, mount } = ctx;
  const T = T_of(ctx);
  if (!ctx.chat) { noGroup(ctx, T); return; }
  head(ctx, T, 'card-callers');
  const path = base(ctx) + '/callers';
  const nav = subnav(ctx, T, 'card-callers');
  const notices = el('div', { class: 'cards-notices' });
  const who = ui.segmented({ options: [{ value: true, label: T('who_everyone') }, { value: false, label: T('who_list') }], label: T('who_calls'), onChange: (value) => setWho(value) });
  const whoField = ui.field({ label: T('who_calls'), help: T('who_calls_help'), control: who });
  const box = ui.textarea({ rows: 2, placeholder: T('add_ph'), mono: true });
  const addField = ui.field({ label: T('add_title'), help: T('add_help') + '\n' + T('username_note'), control: box, wide: true });
  const addBtn = ui.button({ label: T('add_btn'), icon: 'user-plus', kind: 'primary' });
  addField.setActions([addBtn]);
  let view = null;
  const remove = async (rows) => {
    const title = rows.length === 1 ? T('remove_caller_title', { name: nameOf(rows[0]) }) : T('remove_callers_title', { n: rows.length });
    if (!(await ui.confirm({ title, text: T('remove_caller_text'), confirm: ctx.t('remove'), tone: 'danger' }))) return;
    try {
      await ctx.api.post(path + '/remove', { users: rows.map((r) => r.id), request: ctx.api.requestId() });
      ui.toast(T('removed', { n: rows.length }), { tone: 'ok' });
      table.clearSelection();
      await load();
    } catch (_) { /* the toast said why */ }
  };
  const table = memberTable(ctx, T, {
    max: 100,
    columns: [
      { key: 'id', label: T('id'), render: (row) => idCell(ctx, T, row), width: '180px' },
      { key: 'actions', label: '', align: 'num', width: '64px', render: (row) => rowActions(ctx, [{ icon: 'user-minus', label: ctx.t('remove'), danger: true, onClick: () => remove([row]) }]) },
    ],
    batch: [{ label: ctx.t('remove'), icon: 'user-minus', tone: 'danger', onClick: (_, rows) => remove(rows) }],
    empty: { icon: 'users', title: T('empty_callers_title'), text: T('empty_callers_text'), action: { label: T('add_first'), icon: 'plus', onClick: () => box.focus() } },
    extra: ui.button({ label: T('access_link'), icon: 'lock', kind: 'ghost', size: 'sm', href: ctx.href('access') }),
  });
  mount.append(nav, notices, ui.card({ body: [whoField.el, addField.el] }), table.el);

  let switching = false;
  async function setWho(value) {
    if (switching || !view || value === view.everyone_calls) return;
    switching = true;
    whoField.setError('');
    whoField.setSaving(true);
    try {
      await ctx.api.post('/api/g/' + encodeURIComponent(ctx.chat) + '/s/card', { field: 'everyone_calls', value, request: ctx.api.requestId() }, { quiet: true });
      whoField.setSaved();
      view.everyone_calls = value;
      drawNotices();
    } catch (error) {
      who.set(view.everyone_calls);
      if (error.status !== 401) whoField.setError(error.message);
    } finally {
      whoField.setSaving(false);
      switching = false;
    }
  }
  who.setDisabled(true);

  addBtn.addEventListener('click', async () => {
    const text = box.get();
    addField.setError('');
    if (!text.trim()) { addField.setError(T('type_first')); box.focus(); return; }
    try {
      const answer = await ui.busy(addBtn, ctx.api.post(path + '/add', { text, request: ctx.api.requestId() }, { quiet: true }));
      const n = (answer.added || []).length;
      ui.toast(n ? T('added', { n }) : T('added_none'), { tone: 'ok' });
      box.set('');
      addField.setSaved();
      await load();
    } catch (error) {
      if (error.status !== 401) addField.setError(error.message);
    }
  });

  function drawNotices() {
    notices.textContent = '';
    const off = offNotice(ctx, T, view);
    if (off) notices.append(off);
    notices.append(view.everyone_calls
      ? ui.callout({ tone: 'warn', text: T('everyone_on') })
      : ui.callout({ tone: 'info', text: T('list_rules') }));
  }
  async function load() {
    try {
      view = await ctx.api.get(path);
    } catch (error) {
      if (error.status === 401 || !ctx.alive()) return;
      throw error;
    }
    if (!ctx.alive()) return;
    who.set(!!view.everyone_calls);
    who.setDisabled(false);
    drawNotices();
    table.set(view.users || [], view.max);
  }
  await load();
}

// ----------------------------------------------------------------- VIP ---

async function vipPage(ctx) {
  const { el, ui, mount } = ctx;
  const T = T_of(ctx);
  if (!ctx.chat) { noGroup(ctx, T); return; }
  head(ctx, T, 'card-vip');
  const path = base(ctx) + '/vip';
  const nav = subnav(ctx, T, 'card-vip');
  const notices = el('div', { class: 'cards-notices' });
  const goRegular = ui.button({ label: T('go_regular', { n: '…' }), icon: 'user', kind: 'ghost', size: 'sm', href: ctx.href('card-regular') });
  let view = null;
  const applyTitle = async (row) => {
    const value = await ui.prompt({ title: T('edit_title_title', { name: nameOf(row) }), text: T('edit_title_vip'), label: T('title_label'), value: row.title || '',
      validate: (v) => (Array.from(v).length > 20 ? T('title_too_long') : null), confirm: ctx.t('save') });
    if (value === null) return;
    const line = row.id + ' ' + (oneLine(value) || '-');
    try {
      const report = await ctx.api.post(path + '/apply', { text: line, request: ctx.api.requestId() });
      const first = (report.lines || [])[0] || {};
      ui.toast(first.message || report.summary, { tone: first.status === 'failed' ? 'error' : 'ok' });
      await load();
    } catch (_) { /* the toast said why */ }
  };
  const makeRegular = async (rows) => {
    const title = rows.length === 1 ? T('make_regular_title', { name: nameOf(rows[0]) }) : T('make_regular_many', { n: rows.length });
    if (!(await ui.confirm({ title, text: T('make_regular_text'), confirm: T('make_regular'), tone: 'danger' }))) return;
    try {
      const answer = await ctx.api.post(path + '/remove', { members: rows.map((r) => ({ user: r.id, revision: r.revision })), request: ctx.api.requestId() });
      ui.toast(T('made_regular', { n: (answer.done || []).length }), { tone: 'ok' });
      if ((answer.skipped || []).length) ui.toast(T('some_skipped', { n: answer.skipped.length }), { tone: 'warn' });
      table.clearSelection();
    } catch (_) { /* the toast said why (a stale list offers a reload) */ }
    await load();
  };
  const table = memberTable(ctx, T, {
    max: 1000,
    columns: [
      { key: 'title', label: T('title_col'), sortable: true, render: (row) => (row.title ? el('span', { class: 'cards-title', text: row.title }) : el('span', { class: 'muted', text: T('no_title') })) },
      { key: 'revision', label: T('set_at'), sortable: true, render: (row) => el('span', { class: 'num muted', text: ctx.ui.fmt.date(row.revision) }) },
      { key: 'actions', label: '', align: 'num', width: '128px', render: (row) => rowActions(ctx, [
        { icon: 'eye', label: T('preview'), onClick: () => previewDrawer(ctx, T, row) },
        { icon: 'edit', label: T('edit_title'), onClick: () => applyTitle(row) },
        { icon: 'user-minus', label: T('make_regular'), danger: true, onClick: () => makeRegular([row]) },
      ]) },
    ],
    batch: [{ label: T('make_regular'), icon: 'user-minus', tone: 'danger', onClick: (_, rows) => makeRegular(rows) }],
    empty: { icon: 'crown', title: T('empty_vip_title'), text: T('empty_vip_text') },
    extra: goRegular,
  });
  const lines = linesCard(ctx, T, { title: T('set_vip_title'), help: T('vip_help'), path: path + '/apply', onApplied: () => load() });
  mount.append(nav, notices, lines, table.el);

  async function load() {
    try {
      view = await ctx.api.get(path);
    } catch (error) {
      if (error.status === 401 || !ctx.alive()) return;
      throw error;
    }
    if (!ctx.alive()) return;
    notices.textContent = '';
    const off = offNotice(ctx, T, view);
    if (off) notices.append(off);
    notices.append(ui.callout({ tone: 'info', title: T('layout_vip', { style: view.style_label }), text: view.listed_only ? T('vip_rules_listed') : T('vip_rules_open'),
      action: { label: T('edit_art'), icon: 'palette', href: ctx.href('card-art') + '?style=' + encodeURIComponent(view.style) } }));
    goRegular.querySelector('span').textContent = T('go_regular', { n: view.regular_count ?? 0 });
    table.set(view.users || [], view.max);
  }
  await load();
}

// ------------------------------------------------------------- regular ---

async function regularPage(ctx) {
  const { el, ui, mount } = ctx;
  const T = T_of(ctx);
  if (!ctx.chat) { noGroup(ctx, T); return; }
  head(ctx, T, 'card-regular');
  const path = base(ctx) + '/regular';
  const nav = subnav(ctx, T, 'card-regular');
  const notices = el('div', { class: 'cards-notices' });
  const goVip = ui.button({ label: T('go_vip', { n: '…' }), icon: 'crown', kind: 'ghost', size: 'sm', href: ctx.href('card-vip') });
  let view = null;
  const applyTitle = async (row) => {
    const value = await ui.prompt({ title: T('edit_title_title', { name: nameOf(row) }), text: T('edit_title_regular'), label: T('title_label'), value: row.title || '',
      validate: (v) => (Array.from(v).length > 20 ? T('title_too_long') : null), confirm: ctx.t('save') });
    if (value === null) return;
    const line = row.id + ' ' + (oneLine(value) || '-');
    try {
      const report = await ctx.api.post(path + '/apply', { text: line, request: ctx.api.requestId() });
      const first = (report.lines || [])[0] || {};
      ui.toast(first.message || report.summary, { tone: first.status === 'failed' || first.status === 'full' ? 'error' : 'ok' });
      await load();
    } catch (_) { /* the toast said why */ }
  };
  const removeRows = async (rows) => {
    const title = rows.length === 1 ? T('remove_regular_title', { name: nameOf(rows[0]) }) : T('remove_regular_many', { n: rows.length });
    const text = view && view.listed_only ? T('remove_regular_listed') : T('remove_regular_text');
    if (!(await ui.confirm({ title, text, confirm: T('remove_from_list'), tone: 'danger' }))) return;
    try {
      const answer = await ctx.api.post(path + '/remove', { users: rows.map((r) => r.id), request: ctx.api.requestId() });
      ui.toast(T('removed', { n: (answer.done || []).length }), { tone: 'ok' });
      if ((answer.skipped || []).length) ui.toast(T('some_skipped', { n: answer.skipped.length }), { tone: 'warn' });
      table.clearSelection();
    } catch (_) { /* the toast said why */ }
    await load();
  };
  const table = memberTable(ctx, T, {
    max: 1000,
    columns: [
      { key: 'title', label: T('regular_title_col'), sortable: true, render: (row) => (row.title ? el('span', { class: 'cards-title', text: row.title }) : el('span', { class: 'muted', text: '—' })) },
      { key: 'actions', label: '', align: 'num', width: '128px', render: (row) => rowActions(ctx, [
        { icon: 'eye', label: T('preview'), onClick: () => previewDrawer(ctx, T, row) },
        { icon: 'edit', label: T('edit_title'), onClick: () => applyTitle(row) },
        { icon: 'user-minus', label: T('remove_from_list'), danger: true, onClick: () => removeRows([row]) },
      ]) },
    ],
    batch: [{ label: T('remove_from_list'), icon: 'user-minus', tone: 'danger', onClick: (_, rows) => removeRows(rows) }],
    empty: { icon: 'user', title: T('empty_regular_title'), text: T('empty_regular_text') },
    extra: goVip,
  });
  const lines = linesCard(ctx, T, { title: T('set_regular_title'), help: T('regular_help'), path: path + '/apply', onApplied: () => load() });
  mount.append(nav, notices, lines, table.el);

  async function load() {
    try {
      view = await ctx.api.get(path);
    } catch (error) {
      if (error.status === 401 || !ctx.alive()) return;
      throw error;
    }
    if (!ctx.alive()) return;
    notices.textContent = '';
    const off = offNotice(ctx, T, view);
    if (off) notices.append(off);
    notices.append(ui.callout({ tone: 'info', title: T('layout_normal', { style: view.style_label }), text: view.listed_only ? T('reg_rules_listed') : T('reg_rules_open'),
      action: { label: T('edit_art'), icon: 'palette', href: ctx.href('card-art') + '?style=' + encodeURIComponent(view.style) } }));
    goVip.querySelector('span').textContent = T('go_vip', { n: view.vip_count ?? 0 });
    table.set(view.users || [], view.max);
  }
  await load();
}

// ------------------------------------------------------------- artwork ---

async function artPage(ctx) {
  const { el, ui, mount } = ctx;
  const T = T_of(ctx);
  if (!ctx.chat) { noGroup(ctx, T); return; }
  head(ctx, T, 'card-art');
  const asked = ctx.query.get('style');
  let style = STYLES.includes(asked) ? asked : 'black_gold';
  let view = null;
  let previewVip = true;
  const nav = subnav(ctx, T, 'card-art');
  const picker = el('div', { class: 'cards-styles', role: 'radiogroup', 'aria-label': T('layout') });
  const body = el('div', { class: 'cards-art-body' });
  mount.append(nav, picker, body);
  body.append(ui.skeleton({ kind: 'rows', count: 3 }));
  let preview = null;
  let previewSwitch = null;

  async function load(next, opts = {}) {
    let answer;
    try {
      answer = opts.view || await ctx.api.get(base(ctx) + '/art/' + encodeURIComponent(next));
    } catch (error) {
      if (error.status === 401 || !ctx.alive()) return;
      throw error;
    }
    if (!ctx.alive()) return;
    // No layout asked for: the one the group's VIP card uses (as Telegram's 素材 button).
    if (!asked && !opts.chosen && !opts.view) {
      const vip = (answer.styles || []).find((s) => s.vip);
      if (vip && vip.key !== answer.style) { style = vip.key; return load(style, { chosen: true }); }
    }
    view = answer;
    style = view.style;
    const url = new URL(location.href);
    if (url.searchParams.get('style') !== style) { url.searchParams.set('style', style); history.replaceState(null, '', url.pathname + url.search); }
    drawPicker();
    drawBody(opts.keepPreview);
  }
  function drawPicker() {
    picker.textContent = '';
    for (const s of view.styles || []) {
      const on = s.key === style;
      const b = el('button', { type: 'button', role: 'radio', class: 'cards-style' + (on ? ' is-current' : ''), 'aria-checked': String(on) },
        el('strong', { text: s.label }),
        el('span', { class: 'cards-style-uses' }, s.normal ? ui.pill(T('used_normal'), { tone: 'outline' }) : null, s.vip ? ui.pill(T('used_vip'), { tone: 'accent' }) : null));
      b.addEventListener('click', () => { if (s.key !== style) { previewVip = s.vip || !s.normal; load(s.key, { chosen: true }); } });
      picker.append(b);
    }
  }
  const words = () => (view && view.words) || {};
  function styleLabel() { const s = (view.styles || []).find((x) => x.key === style); return s ? s.label : style; }

  function drawBody(keepPreview) {
    body.textContent = '';
    const w = words();
    const [width, height] = view.size || [1280, 650];
    // Preview: the viewer's own card in this layout, with this group's artwork.
    if (!keepPreview || !preview) {
      preview = cardPreview(ctx, { vip: previewVip, style, size: view.size });
      previewSwitch = ui.segmented({ options: [{ value: false, label: T('preview_normal') }, { value: true, label: T('preview_vip') }], value: previewVip, label: T('art_preview'),
        onChange: (v) => { previewVip = v; preview.refresh({ vip: v }); } });
    } else {
      preview.refresh({ style, size: view.size });
    }
    body.append(ui.card({ title: T('art_preview'), description: T('preview_hint'), actions: [previewSwitch.el], body: el('div', { class: 'cards-pad' }, preview) }));

    // Background and overlay.
    const assets = ui.card({ title: w.assets || T('title_art'), description: w.assets_hint || '' });
    assets.body.append(assetRow('background', w.background || 'Background', T('bg_hint', { w: width, h: height }), view.background));
    assets.body.append(assetRow('overlay', w.overlay || 'Overlay', T('fg_hint'), view.overlay));
    body.append(assets);

    // 內建底圖庫.
    const grid = el('div', { class: 'cards-gallery' });
    for (const tile of view.gallery || []) grid.append(galleryTile(tile));
    body.append(ui.card({ title: w.gallery || '', description: T('gallery_desc', { max: view.uploads_max || 20 }), body: el('div', { class: 'cards-pad' }, grid) }));
  }

  function assetRow(kind, label, hint, state) {
    const thumb = el('div', { class: 'cards-asset-thumb' + (kind === 'overlay' ? ' is-overlay' : '') });
    const [width, height] = view.size || [1280, 650];
    thumb.style.aspectRatio = width + ' / ' + height;
    let src = state && state.url;
    if (!src && kind === 'background') {
      const tile = (view.gallery || []).find((g) => g.index === 0);
      src = tile && tile.url;
    }
    if (src) thumb.append(el('img', { src, alt: label, loading: 'lazy' }));
    else thumb.append(el('span', { class: 'muted', text: T('fg_none') }));
    let sourceText = '';
    if (kind === 'background') {
      const source = (state && state.source) || {};
      sourceText = (words().gallery_source || '') + '：' + (source.name || '');
    } else if (!state || !state.set) {
      sourceText = T('fg_none');
    }
    const input = el('input', { type: 'file', hidden: true, accept: kind === 'overlay' ? 'image/png' : 'image/png,image/jpeg' });
    const up = ui.button({ label: state && state.set ? T('replace') : T('upload'), icon: 'upload', kind: 'secondary', size: 'sm', onClick: () => input.click() });
    const rm = state && state.set ? ui.button({ label: ctx.t('remove'), icon: 'trash', kind: 'danger-ghost', size: 'sm', onClick: () => removeAsset(kind, rm) }) : null;
    const errorEl = el('p', { class: 'field-error', role: 'alert', hidden: true });
    input.addEventListener('change', () => { const file = input.files && input.files[0]; input.value = ''; if (file) upload(kind, file, up, errorEl); });
    const row = el('div', { class: 'cards-asset' }, thumb,
      el('div', { class: 'cards-asset-text' }, el('strong', { text: label }), sourceText ? el('span', { class: 'cards-asset-source', text: sourceText }) : null, el('p', { class: 'field-help', text: hint }), errorEl,
        el('div', { class: 'cards-asset-actions' }, up, rm, input)));
    // Drop a picture on the row.
    row.addEventListener('dragover', (e) => { e.preventDefault(); row.classList.add('is-over'); });
    row.addEventListener('dragleave', () => row.classList.remove('is-over'));
    row.addEventListener('drop', (e) => { e.preventDefault(); row.classList.remove('is-over'); const file = e.dataTransfer.files && e.dataTransfer.files[0]; if (file) upload(kind, file, up, errorEl); });
    return row;
  }
  async function upload(kind, file, button, errorEl) {
    errorEl.hidden = true;
    const fail = (message) => { errorEl.textContent = message; errorEl.hidden = false; };
    if (!/^image\/(png|jpeg)$/.test(file.type || '') && !/\.(png|jpe?g)$/i.test(file.name || '')) { fail(T('not_image')); return; }
    if (file.size > ((view && view.max_bytes) || ART_MAX)) { fail(T('too_big')); return; }
    try {
      const answer = await ui.busy(button, sendFile(ctx, T, base(ctx) + '/art/' + encodeURIComponent(style) + '/file/' + kind, file));
      ui.toast(T('updated'), { tone: 'ok' });
      await load(style, { view: answer, keepPreview: true });
    } catch (error) {
      if (error.status !== 401) fail(error.message);
    }
  }
  async function removeAsset(kind, button) {
    const yes = await ui.confirm({ title: T(kind === 'background' ? 'remove_bg_title' : 'remove_fg_title'), text: T(kind === 'background' ? 'remove_bg_text' : 'remove_fg_text'), confirm: ctx.t('remove'), tone: 'danger' });
    if (!yes) return;
    try {
      const answer = await ui.busy(button, ctx.api.post(base(ctx) + '/art/' + encodeURIComponent(style) + '/remove', { kind, request: ctx.api.requestId() }));
      ui.toast(T('removed_art'), { tone: 'ok' });
      await load(style, { view: answer, keepPreview: true });
    } catch (_) { /* the toast said why */ }
  }
  function galleryTile(tile) {
    const img = el('img', { src: tile.url, alt: tile.name, loading: 'lazy' });
    const b = el('button', { type: 'button', class: 'cards-tile' + (tile.current ? ' is-current' : ''), 'aria-pressed': String(!!tile.current), title: tile.current ? T('in_use') : T('use_this') },
      el('span', { class: 'cards-tile-img' }, img),
      el('span', { class: 'cards-tile-text' }, el('span', { class: 'num cards-tile-n', text: String(tile.index + 1) }), el('span', { class: 'cards-tile-name', text: tile.name }),
        tile.current ? ui.pill(T('in_use'), { tone: 'accent', icon: 'check' }) : null));
    b.addEventListener('click', async () => {
      if (tile.current) return;
      if (!(await ui.confirm({ title: T('pick_title', { name: tile.name }), text: T('pick_text', { style: styleLabel() }), confirm: T('use_this') }))) return;
      // A shared upload (1.1 補六十) is picked by its id, the rest by number.
      const pick = tile.upload ? { upload: tile.upload } : { index: tile.index };
      try {
        const answer = await ui.busy(b, ctx.api.post(base(ctx) + '/art/' + encodeURIComponent(style) + '/preset', Object.assign(pick, { request: ctx.api.requestId() })));
        ui.toast(T('picked', { name: answer.applied || tile.name }), { tone: 'ok' });
        await load(style, { view: answer, keepPreview: true });
      } catch (_) { /* the toast said why */ }
    });
    if (!tile.removable) return b;
    // Its uploader (or the bot's owners) may take it out of the gallery.
    const del = ui.iconButton({ icon: 'trash', label: T('upload_delete'), size: 'sm', className: 'cards-tile-del', onClick: async () => {
      if (!(await ui.confirm({ title: T('upload_delete_title', { name: tile.name }), text: T('upload_delete_text'), confirm: T('upload_delete'), tone: 'danger' }))) return;
      try {
        const answer = await ui.busy(del, ctx.api.post(base(ctx) + '/art/' + encodeURIComponent(style) + '/upload/' + encodeURIComponent(tile.upload) + '/remove', { request: ctx.api.requestId() }));
        ui.toast(T(answer.removed ? 'upload_deleted' : 'upload_gone'), { tone: answer.removed ? 'ok' : 'warn' });
        await load(style, { view: answer, keepPreview: true });
      } catch (_) { /* the toast said why */ }
    } });
    return el('div', { class: 'cards-tile-wrap' }, b, del);
  }
  await load(style);
}

export default {
  pages: {
    'card-callers': { render: callersPage },
    'card-vip': { render: vipPage },
    'card-regular': { render: regularPage },
    'card-art': { render: artPage },
  },
};
