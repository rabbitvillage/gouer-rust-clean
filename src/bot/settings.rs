use crate::{
    content::{
        message::{AutoButtons, Content, DeleteSettings, Toggle, Welcome, parse_buttons_message},
        schedule::Night,
    },
    db::Database,
    engagement::{lottery, points},
    model::{Effect, Message, Scope},
    moderation::{auth, rules},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub enum Input {
    Bool,
    Integer(i64, i64),
    Text,
    Lines,
    Choice(&'static [&'static str]),
    Content,
    Buttons,
    /// A content's text alone, keeping its media and buttons (歡迎, 10-03).
    ContentText,
    /// A content's media alone (a caption also becomes the text).
    Media,
}
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub input: Input,
}
pub struct Module {
    pub key: &'static str,
    pub label: &'static str,
    pub fields: Vec<Field>,
}
fn f(key: &'static str, label: &'static str, input: Input) -> Field {
    Field { key, label, input }
}
pub fn modules() -> Vec<Module> {
    use Input::*;
    vec![
        Module {
            key: "verification",
            label: "入群驗證",
            fields: vec![
                f("enabled", "啟用驗證", Bool),
                // 驗證碼 replaced 圖片 (09-28); stored "image" reads as it.
                // 語音 came with 步驟 8, WebApp with 步驟 9 (chosen only
                // once the deployment serves its page), 智慧 with 步驟 13
                // (only once the owners' AI service is ready); see
                // `change_setting`.
                f(
                    "mode",
                    "驗證方式",
                    Choice(&["button", "math", "captcha", "voice", "smart", "webapp"]),
                ),
                // 驗證位置 (09-28, 09-29): a new group's is the private
                // chat, one from before stays in the group.
                f("place", "驗證位置", Choice(&["private", "group"])),
                f(
                    "timeout_seconds",
                    "驗證秒數",
                    Integer(30, auth::MAX_TIMEOUT),
                ),
                f("auto_pass", "啟用條件自動放行", Bool),
                f("auto_premium", "會員自動放行", Bool),
                f("auto_four_char", "四字帳號自動放行", Bool),
                f("auto_phone_888", "特殊電話號碼自動放行", Bool),
                f("auto_phone_888_four", "四碼特殊電話號碼自動放行", Bool),
                f("auto_nft_name", "收藏帳號自動放行", Bool),
                f("auto_nft_gift", "指定收藏禮物自動放行", Bool),
                f("timeout_ban", "逾時封禁", Bool),
                f("block_blacklist", "拒絕共享黑名單入群", Bool),
                // 10-03 業主: whom an administrator unbanned or unmuted by
                // hand is not challenged again.
                f("manual_release", "管理員手動解除者免驗證", Bool),
                // 10-03 業主: whom an administrator adds themselves is not
                // challenged.
                f("admin_added", "管理員拉進群的人免驗證", Bool),
                f("admin_approved", "管理員批准入群的人免驗證", Bool),
                // 入群審核 merged in (09-30).
                f(
                    "request_fallback",
                    "入群申請不滿足條件時",
                    Choice(&["challenge", "keep", "decline"]),
                ),
            ],
        },
        Module {
            key: "spam",
            label: "反垃圾與刷屏",
            fields: vec![
                f("enabled", "啟用反垃圾", Bool),
                f("contacts", "攔截聯絡人", Bool),
                f("locations", "攔截位置", Bool),
                f("forwards", "攔截轉發", Bool),
                f("channels", "攔截頻道發言", Bool),
                f("links", "攔截連結", Bool),
                f("admin_links", "攔截連結對管理員也適用", Bool),
                f("external_replies", "攔截外部引用", Bool),
                f("executables", "攔截執行檔", Bool),
                f("bots", "攔截機器人", Bool),
                f("mentions_limit", "提及人數上限", Integer(0, 100)),
                f("flood_limit", "連續訊息上限", Integer(0, 100)),
                f("flood_window", "刷屏計算秒數", Integer(1, 600)),
                f("mute_seconds", "禁言秒數", Integer(60, 365 * 86400)),
                f("allowed_domains", "允許的網域，每行一個", Lines),
                f(
                    "penalty",
                    "處置方式",
                    Choice(&["warn", "mute", "kick", "ban", "delete"]),
                ),
                f("warn_limit", "警告次數", Integer(1, 20)),
                f(
                    "warn_action",
                    "警告達上限後",
                    Choice(&["mute", "kick", "ban"]),
                ),
                f(
                    "notice_after",
                    "提醒刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
            ],
        },
        Module {
            key: "words",
            label: "違禁詞",
            fields: vec![
                f("enabled", "啟用違禁詞", Bool),
                f("words", "詞條，每行一個", Lines),
                f("words_add", "新增詞條，每行一個", Lines),
                f("case_sensitive", "區分英文字母大小寫", Bool),
                f(
                    "penalty",
                    "處置方式",
                    Choice(&["warn", "mute", "kick", "ban", "delete"]),
                ),
                f("mute_seconds", "禁言秒數", Integer(60, 365 * 86400)),
                f("warn_limit", "警告次數", Integer(1, 20)),
                f(
                    "warn_action",
                    "警告達上限後",
                    Choice(&["mute", "kick", "ban"]),
                ),
                f(
                    "notice_after",
                    "提醒刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("notify_private", "處罰時私訊觸發者", Bool),
            ],
        },
        Module {
            key: "speak",
            label: "發言資格",
            fields: vec![
                f("enabled", "啟用資格檢查", Bool),
                f("require_last_name", "必須填寫姓氏", Bool),
                f("require_username", "必須設定帳號", Bool),
                f("require_photo", "必須設定頭像", Bool),
                f("require_premium", "必須是付費會員", Bool),
                f("required_channels", "必須加入的頻道識別碼，每行一個", Lines),
                f(
                    "penalty",
                    "處置方式",
                    Choice(&["warn", "mute", "kick", "ban", "delete"]),
                ),
                f("mute_seconds", "禁言秒數", Integer(60, 365 * 86400)),
                f("warn_limit", "警告次數", Integer(1, 20)),
                f(
                    "warn_action",
                    "警告達上限後",
                    Choice(&["mute", "kick", "ban"]),
                ),
                f(
                    "notice_after",
                    "提醒刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
            ],
        },
        // 表情回應上限 (10-04): how many reactions a member may put on in a
        // day and the penalty past it (moderation::reactlimit); on the
        // anti-spam page. No 僅刪除: a reaction is no message to remove.
        Module {
            key: "reactlimit",
            label: "表情回應上限",
            fields: vec![
                f("enabled", "啟用表情回應上限", Bool),
                f(
                    "daily_limit",
                    "每人每日表情回應上限",
                    Integer(1, crate::moderation::reactlimit::MAX_DAILY_LIMIT),
                ),
                f(
                    "penalty",
                    "處置方式",
                    Choice(&["warn", "mute", "kick", "ban"]),
                ),
                f("mute_seconds", "禁言秒數", Integer(60, 365 * 86400)),
                f("warn_limit", "警告次數", Integer(1, 20)),
                f(
                    "warn_action",
                    "警告達上限後",
                    Choice(&["mute", "kick", "ban"]),
                ),
                f(
                    "notice_after",
                    "提醒刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
            ],
        },
        // Stored as `kwreply`: the settings key `keywords` already holds the
        // legacy keyword list (see library::keywords).
        Module {
            key: "kwreply",
            label: "關鍵詞回覆",
            fields: vec![
                f("enabled", "啟用關鍵詞回覆", Bool),
                f(
                    "delete_after",
                    "回覆刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("delete_previous", "刪除上一條回覆", Bool),
            ],
        },
        Module {
            key: "welcome",
            label: "歡迎訊息",
            fields: vec![
                f("enabled", "啟用歡迎", Bool),
                // 10-03 (the owner: 文字要和圖片分開上傳，方便單獨修改): each
                // is sent on its own and leaves the other as it was, as a
                // scheduled post's are. Both are kept in `content`.
                f("text", "歡迎文字", ContentText),
                f("media", "歡迎媒體", Media),
                f("buttons", "歡迎按鈕", Buttons),
                f("delete_previous", "刪除上則歡迎", Bool),
                f(
                    "delete_after",
                    "延遲刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("mention", "歡迎時 @ 新成員", Bool),
            ],
        },
        Module {
            key: "points",
            label: "積分與簽到",
            fields: vec![
                f("enabled", "啟用積分", Bool),
                f("message_points", "每則發言積分", Integer(0, 1000)),
                f("checkin_points", "每日簽到積分", Integer(0, 10000)),
                f("streak_bonus", "連續簽到每日加分", Integer(0, 1000)),
                f("streak_cap", "連續獎勵上限天數", Integer(0, 365)),
                f("ignore_stickers", "貼圖不加分", Bool),
                f(
                    "delete_after",
                    "查詢訊息刪除秒數",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("timezone", "群組時區", Text),
                f("invite_points", "每邀請一人積分", Integer(0, 1000)),
                f(
                    "invite_daily_limit",
                    "每日邀請積分人數上限，零為不限",
                    Integer(0, 10_000),
                ),
                f("checkin_keyword", "簽到關鍵詞", Text),
                f(
                    "message_daily_cap",
                    "發言積分每日上限，零為不限",
                    Integer(0, 500),
                ),
                f("min_length", "發言最短字數，零為不限", Integer(0, 500)),
                f("points_alias", "積分查詢別名", Text),
                f("rank_alias", "排名查詢別名", Text),
            ],
        },
        Module {
            key: "lottery",
            label: "抽獎通知與清理",
            fields: vec![
                f("pin_lottery", "置頂活動公告", Bool),
                f("pin_result", "置頂開獎結果", Bool),
                f("notify_winners", "私訊通知得獎者", Bool),
                f(
                    "delete_entry",
                    "參加訊息刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("push_enabled", "推播至頻道", Bool),
                f(
                    "push_chat",
                    "推播頻道識別碼，零為清空",
                    Integer(i64::MIN, 0),
                ),
                f("group_link", "群組公開或邀請連結，短橫線清空", Text),
                // 09-30: /lottery's answer and the command.
                f(
                    "status_delete_after",
                    "抽獎查詢回覆刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
            ],
        },
        Module {
            key: "night",
            label: "夜間禁言",
            fields: vec![
                f("enabled", "啟用夜間禁言", Bool),
                f("notify", "開始與結束通知", Bool),
                // Typed as a time to the minute, 23:30 (CLOCK_FIELDS).
                f("start_hour", "開始時間", Integer(0, 23)),
                f("end_hour", "結束時間", Integer(0, 23)),
                f("timezone", "時區", Text),
                f("mode", "夜間模式", Choice(&["all", "media"])),
            ],
        },
        // 09-26 approved member features (see moderation::members). 入群審核
        // went into 入群驗證 on 09-30 (its conditions were the same checks).
        Module {
            key: "quickleave",
            label: "閃退屏蔽",
            fields: vec![
                f("enabled", "啟用閃退屏蔽", Bool),
                f("minutes", "進群幾分鐘內退群", Integer(1, 1440)),
                f("deduct_invites", "同步扣回邀請積分", Bool),
            ],
        },
        // 防洪排隊 (10-01): the flood queue's own settings (floodgate), on a
        // page of its own reached from 入群驗證's; always on.
        Module {
            key: "floodgate",
            label: "防洪排隊",
            fields: vec![
                f("slots_private", "私聊作答同時驗證人數", Integer(1, 500)),
                f("slots_group", "群內作答同時驗證人數", Integer(1, 50)),
                f("trigger_count", "觸發人數", Integer(2, 1000)),
                f("trigger_seconds", "觸發秒數", Integer(10, 3600)),
            ],
        },
        Module {
            key: "memberwatch",
            label: "群組&成員監聽",
            fields: vec![
                f("watch_name", "監聽暱稱變更", Bool),
                f("watch_username", "監聽用戶名變更", Bool),
                f("unpin_channel", "取消綁定頻道訊息置頂", Bool),
                // 10-05: the change's notice is deleted after a while.
                f(
                    "notice_after",
                    "資料變更提醒刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
            ],
        },
        Module {
            key: "invite",
            label: "邀請連結",
            fields: vec![
                f("enabled", "啟用邀請連結", Bool),
                f("notify", "邀請提醒", Bool),
                f("expire_days", "連結過期天數，零為無限制", Integer(0, 365)),
                f(
                    "member_limit",
                    "每條連結最多邀請人數，零為無限制",
                    Integer(0, 99_999),
                ),
            ],
        },
        Module {
            key: "stats",
            label: "群組統計",
            fields: vec![
                f("timezone", "統計時區", Text),
                f("members_query", "成員可用統計指令", Bool),
            ],
        },
        Module {
            key: "toggle",
            label: "關鍵字開關群",
            fields: vec![
                f("enabled", "啟用開關群", Bool),
                f("open_word", "開群關鍵字", Text),
                f("close_word", "關群關鍵字", Text),
                f("open_notice", "開群通知", Content),
                f("close_notice", "關群通知", Content),
            ],
        },
        Module {
            key: "delete",
            label: "訊息清理",
            fields: vec![
                f("join", "刪除入群訊息", Bool),
                f("leave", "刪除退群訊息", Bool),
                f("boost", "刪除助推訊息", Bool),
                f("pin", "刪除置頂訊息", Bool),
                f("photo", "刪除修改頭像訊息", Bool),
                f("title", "刪除修改名稱訊息", Bool),
                f("invite_link", "刪除邀請連結訊息", Bool),
                f(
                    "invite_link_after",
                    "邀請連結訊息刪除秒數",
                    Integer(1, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("edited", "刪除已編輯訊息", Bool),
                f(
                    "media_after",
                    "媒體刪除秒數，零為停用",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                // A tap on one kind on the page: flips it in the stored
                // media_kinds (kinds are picked, never typed).
                f(
                    "media_toggle",
                    "切換媒體種類",
                    Choice(&crate::content::message::MEDIA_KINDS),
                ),
            ],
        },
        Module {
            key: "cleanup",
            label: "媒體與連結清理",
            fields: vec![
                f("enabled", "清理總開關", Bool),
                f("photos", "媒體（圖片、影片、GIF）自動刪除", Bool),
                f("stickers", "貼紙自動刪除", Bool),
                f("links", "連結自動刪除", Bool),
                f("emoji", "表情自動刪除", Bool),
                f("hidden_links", "內置連結自動刪除", Bool),
                f("admin_links", "管理員的連結也刪除", Bool),
                f(
                    "after",
                    "延遲秒數，零為立刻",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("whitelist", "白名單使用者編號", Lines),
                f("whitelist_word", "加白關鍵字", Text),
                f("unwhitelist_word", "移白關鍵字", Text),
                f("exempt_cleanup", "白名單不受媒體與連結清理", Bool),
                f("exempt_reactions", "白名單不計表情回應上限", Bool),
                f("exempt_closed", "白名單在關群時可以發言", Bool),
                f("exempt_words", "白名單不受違禁詞處罰", Bool),
                f("exempt_spam", "白名單不受刷屏與垃圾訊息處罰", Bool),
                f("exempt_speak", "白名單不受發言檢查", Bool),
                f("exempt_nsfw", "白名單不受色情檢測", Bool),
                f("exempt_ai", "白名單不受 AI 審核", Bool),
            ],
        },
        Module {
            key: "warn",
            label: "回覆式處置",
            fields: vec![
                f("enabled", "啟用回覆式處置", Bool),
                f("warn_word", "警告關鍵字", Text),
                f("ban_word", "封禁關鍵字", Text),
                f("limit", "警告上限，達到即封禁", Integer(1, 20)),
                f("unmute_word", "解除禁言關鍵字", Text),
                f("mute_word", "禁言關鍵字，後面加分鐘數", Text),
                f("bite", "啟用咬他", Bool),
                f("bite_word", "咬他關鍵字", Text),
                f("bite_minutes", "咬他持續分鐘", Integer(1, 60)),
                f("expire_days", "警告有效天數，零為永不過期", Integer(0, 365)),
                f("revoke", "啟用撤銷警告", Bool),
                f("revoke_word", "撤銷警告關鍵字", Text),
                f("count", "啟用警告次數查詢", Bool),
                f("count_word", "警告次數關鍵字", Text),
                f(
                    "notice_after",
                    "處置通知刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
            ],
        },
        Module {
            key: "card",
            label: "群名片",
            fields: vec![
                f("enabled", "啟用名片", Bool),
                f("style_normal", "普通版式", Choice(&super::cards::STYLES)),
                f("style_vip", "尊貴版式", Choice(&super::cards::STYLES)),
                f("cooldown", "冷卻秒數", Integer(0, 3600)),
                f("label", "名片標識文字", Text),
                f("show_phone", "顯示手機號", Bool),
                // 09-30: only who is on a list gets a card.
                f("listed_only", "只有名單裡的人出名片", Bool),
                // 10-01: every member's @mention brings a card up.
                f("everyone_calls", "所有人都能叫出名片", Bool),
                f(
                    "delete_after",
                    "名片發出後刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
            ],
        },
        Module {
            key: "linkblock",
            label: "連結封鎖",
            fields: vec![
                f("enabled", "啟用連結封鎖", Bool),
                f("notice", "刪除時在群裡通知", Bool),
                f("mentions", "@用戶名也算連結", Bool),
                f("admins", "管理員也適用", Bool),
                f("open_word", "開門關鍵字", Text),
                f("close_word", "關門關鍵字", Text),
                f("open_minutes", "開門預設分鐘", Integer(1, 1440)),
                f("door_who", "誰能開門", Choice(&["owner", "control"])),
            ],
        },
        Module {
            key: "ai",
            label: "AI 審核",
            fields: vec![
                f("enabled", "啟用 AI 審核", Bool),
                f("newbie_days", "入群幾天內算新人，零為不看", Integer(0, 365)),
                f(
                    "newbie_messages",
                    "發言幾則內算新人，零為不看",
                    Integer(0, 1000),
                ),
                f("delete_score", "刪除門檻分數", Integer(1, 100)),
                f("mute_score", "禁言門檻分數，101 為不禁言", Integer(1, 101)),
                f("mute_seconds", "禁言秒數", Integer(60, 365 * 86400)),
                f("notice", "攔截後在群裡通知", Bool),
                f("appeal", "允許私聊算術題自助解封", Bool),
                f("test_word", "管理員測試關鍵字", Text),
                f("appeal_rounds", "自助解封每天最多幾輪", Integer(1, 10)),
                f(
                    "appeal_cooldown_minutes",
                    "答錯一輪後等幾分鐘",
                    Integer(1, 1440),
                ),
                f(
                    "card_seconds",
                    "審判卡片幾秒後刪除，零為不刪",
                    Integer(0, 3600),
                ),
                f("everyone", "審核所有成員的訊息，不只新人", Bool),
                // 10-05 業主: 有頭銜不審核, 永久禁言門檻 and 自助解封期限.
                f("skip_titled", "有 Telegram 頭銜的成員不審核", Bool),
                f(
                    "forever_score",
                    "永久禁言門檻分數，101 為不啟用",
                    Integer(1, 101),
                ),
                // 10-06: that score bans instead of muting for good.
                f("forever_ban", "達永久禁言門檻時改為封禁出群", Bool),
                f(
                    "appeal_deadline",
                    "自助解封期限，零為不限",
                    Integer(0, crate::moderation::ai::MAX_APPEAL_DEADLINE),
                ),
                // 10-13: an operator's 「测」 in reply to a message bans its
                // sender when the AI too finds an ad.
                f(
                    "test_acts",
                    "回覆訊息測試時，AI 也判成廣告就刪除並封禁",
                    Bool,
                ),
            ],
        },
        // 色情檢測 (09-28): the owners' AI looks at pictures, stickers and
        // video covers; the penalty fields are the anti-spam ones.
        Module {
            key: "nsfw",
            label: "色情檢測",
            fields: vec![
                f("enabled", "啟用色情檢測", Bool),
                f("threshold", "判定門檻（分數 50–95）", Integer(50, 95)),
                f("photos", "檢查圖片（含以檔案傳送的圖片）", Bool),
                f("stickers", "檢查貼紙（動態貼紙看縮圖）", Bool),
                f("videos", "檢查影片、GIF 與圓形影片（只看封面）", Bool),
                f(
                    "penalty",
                    "處置方式",
                    Choice(&["warn", "mute", "kick", "ban", "delete"]),
                ),
                f("mute_seconds", "禁言秒數", Integer(60, 365 * 86400)),
                f("warn_limit", "警告次數", Integer(1, 20)),
                f(
                    "warn_action",
                    "警告達上限後",
                    Choice(&["mute", "kick", "ban"]),
                ),
                f("notice", "攔截後在群裡通知", Bool),
                f(
                    "notice_after",
                    "提醒刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                // 10-03 業主: 延後刪除 and 有頭銜不處理.
                f(
                    "delete_after",
                    "色情內容延後刪除秒數，零為立刻刪除",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("skip_titled", "有 Telegram 頭銜的成員不檢查", Bool),
            ],
        },
        // AI 助手 (09-28): members @mention the bot; the sticker library is
        // kept here too, changed only from its own page (bot::aichat).
        Module {
            key: "aichat",
            label: "AI 助手",
            fields: vec![
                f("enabled", "啟用 AI 助手", Bool),
                f("mention", "@機器人時回答", Bool),
                // 10-04 業主: 回覆 AI 的回答就是接著問.
                f("reply", "回覆 AI 的回答時接著回答", Bool),
                f("who", "誰能使用", Choice(&["all", "admins"])),
                f("prompt", "提示詞（人設）", Text),
                f("stream", "邊生成邊顯示", Bool),
                f("interactions", "貼紙與骰子互動", Bool),
                f("fortune", "每日抽籤", Bool),
                f("fortune_words", "抽籤關鍵詞", Lines),
                f("user_limit", "每人每分鐘最多提問次數", Integer(1, 20)),
                f("group_limit", "全群每分鐘最多回答次數", Integer(1, 60)),
                f(
                    "user_daily",
                    "每人 24 小時最多提問次數，零為不限",
                    Integer(0, 1000),
                ),
                f(
                    "context_turns",
                    "記住最近幾輪對話，零為不記",
                    Integer(0, 10),
                ),
                f("context_minutes", "對話記憶保留分鐘數", Integer(1, 1440)),
                f("max_chars", "回答最長字數", Integer(50, 2000)),
                f(
                    "delete_after",
                    "回答發出後刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
            ],
        },
        Module {
            key: "autobutton",
            label: "頻道自動按鈕",
            fields: vec![
                f("enabled", "啟用自動按鈕", Bool),
                f("buttons", "按鈕內容", Buttons),
            ],
        },
        // 查詢功能 (09-28): each lookup its own switch and deletion time;
        // one switch (1.1 補十二) sends every answer privately instead.
        Module {
            key: "query",
            label: "查詢功能",
            fields: vec![
                f(
                    "reply_private",
                    "查詢結果私訊給發指令的人（關閉為回在群裡）",
                    Bool,
                ),
                // 1.1 補四十三: the message that posted an address is
                // deleted and the answer does not reply to it (default on).
                f(
                    "address_private",
                    "地址隱私：刪掉發地址的訊息、結果不引用它（關閉為保留）",
                    Bool,
                ),
                f("rate_enabled", "Z0 匯率報價", Bool),
                f(
                    "rate_delete_after",
                    "Z0 匯率報價刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("tron_enabled", "地址識別查詢", Bool),
                f(
                    "tron_delete_after",
                    "地址識別查詢刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("trx_enabled", "TRX 價格查詢", Bool),
                f(
                    "trx_delete_after",
                    "TRX 價格查詢刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("coin_enabled", "幣種價格查詢", Bool),
                f(
                    "coin_delete_after",
                    "幣種價格查詢刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
                f("ton_enabled", "TON 地址資產查詢", Bool),
                f(
                    "ton_delete_after",
                    "TON 地址資產查詢刪除秒數，零為保留",
                    Integer(0, crate::content::delivery::MAX_DELETE_DELAY),
                ),
            ],
        },
        // 定時消息批量工具 (09-28): the tools live on the scheduled-post pages.
        Module {
            key: "postbatch",
            label: "定時訊息批量工具",
            fields: vec![f("enabled", "啟用批量工具", Bool)],
        },
    ]
}
pub fn module(key: &str) -> Result<Module> {
    modules()
        .into_iter()
        .find(|m| m.key == key)
        .ok_or_else(|| anyhow::anyhow!("設定模組不存在。"))
}
pub fn defaults(key: &str) -> Result<Value> {
    Ok(match key {
        "verification" => serde_json::to_value(auth::Settings::default())?,
        "spam" => serde_json::to_value(rules::SpamSettings::default())?,
        "words" => serde_json::to_value(rules::WordsSettings::default())?,
        "speak" => serde_json::to_value(rules::SpeakSettings::default())?,
        "reactlimit" => serde_json::to_value(crate::moderation::reactlimit::Settings::default())?,
        "welcome" => serde_json::to_value(Welcome::default())?,
        "points" => serde_json::to_value(points::Settings::default())?,
        "lottery" => serde_json::to_value(lottery::Settings::default())?,
        "night" => serde_json::to_value(Night::default())?,
        "toggle" => serde_json::to_value(Toggle::default())?,
        "delete" => serde_json::to_value(DeleteSettings::default())?,
        "cleanup" => serde_json::to_value(rules::CleanupSettings::default())?,
        "linkblock" => serde_json::to_value(rules::LinkBlockSettings::default())?,
        "ai" => serde_json::to_value(crate::moderation::ai::Settings::default())?,
        "aichat" => serde_json::to_value(crate::engagement::aichat::Settings::default())?,
        "nsfw" => serde_json::to_value(crate::moderation::nsfw::Settings::default())?,
        "warn" => serde_json::to_value(rules::WarnSettings::default())?,
        "card" => serde_json::to_value(super::cards::CardSettings::default())?,
        "autobutton" => serde_json::to_value(AutoButtons::default())?,
        "kwreply" => serde_json::to_value(crate::content::message::KeywordReplies::default())?,
        "quickleave" => serde_json::to_value(crate::moderation::members::QuickLeave::default())?,
        "floodgate" => serde_json::to_value(crate::floodgate::settings::Floodgate::default())?,
        "memberwatch" => serde_json::to_value(crate::moderation::members::MemberWatch::default())?,
        "invite" => serde_json::to_value(crate::engagement::invites::Settings::default())?,
        "stats" => serde_json::to_value(crate::engagement::stats::Settings::default())?,
        "query" => serde_json::to_value(crate::query::Settings::default())?,
        "postbatch" => serde_json::to_value(super::postbatch::PostBatch::default())?,
        _ => bail!("未知模組。"),
    })
}
/// A stored module value as read today: settings saved before a change of
/// fields read as the new ones (the card's one layout became two, 09-28).
fn upgrade(key: &str, stored: &mut Value) {
    match key {
        "card" => super::cards::upgrade(stored),
        "verification" => auth::upgrade(stored),
        _ => {}
    }
}
pub async fn current(db: &Database, scope: &Scope, key: &str) -> Result<Value> {
    let mut value = defaults(key)?;
    let mut stored: Value = db.settings(scope, key).await?;
    upgrade(key, &mut stored);
    if let Some(stored) = stored.as_object() {
        for (k, v) in stored {
            value[k] = v.clone();
        }
    }
    Ok(value)
}
/// What a module's stored value means where the pages show something else
/// than the field holds (網頁後台原生改版, 10-21): 自動刪除's six system
/// messages left unset follow the old single switch (`removes_kind`), an
/// unset 邀請連結訊息 time is five minutes, and the media kinds deletion
/// covers (`covers`: none listed covers all); 入群驗證's 智慧 and WebApp are
/// always answered in private; AI 審核 reviews every member with both
/// newcomer settings off (`reviews_everyone`). Only those fields, by name;
/// an empty object for the other modules.
pub fn effective(key: &str, value: &Value) -> Value {
    match key {
        "delete" => {
            let Ok(delete) = serde_json::from_value::<DeleteSettings>(value.clone()) else {
                return json!({});
            };
            let mut shown = serde_json::Map::new();
            for (kind, _) in crate::content::message::SERVICE_KINDS {
                shown.insert(kind.to_owned(), json!(delete.removes_kind(kind)));
            }
            shown.insert(
                "invite_link_after".into(),
                json!(if delete.invite_link_after <= 0 {
                    crate::content::message::INVITE_LINK_SECONDS
                } else {
                    delete.invite_link_after
                }),
            );
            shown.insert(
                "media_kinds".into(),
                json!(
                    crate::content::message::MEDIA_KINDS
                        .iter()
                        .filter(|kind| delete.covers(kind))
                        .collect::<Vec<_>>()
                ),
            );
            Value::Object(shown)
        }
        "verification"
            if value["mode"]
                .as_str()
                .is_some_and(|mode| auth::PRIVATE_ONLY.contains(&mode)) =>
        {
            json!({"place": "private"})
        }
        "ai" => match serde_json::from_value::<crate::moderation::ai::Settings>(value.clone()) {
            Ok(ai) => json!({"everyone": ai.reviews_everyone()}),
            Err(_) => json!({}),
        },
        _ => json!({}),
    }
}
pub fn choice_label(value: &str) -> &str {
    match value {
        "button" => "按鈕",
        "math" => "算術",
        "captcha" => "驗證碼",
        "voice" => "語音",
        "smart" => "智慧",
        "webapp" => "WebApp",
        "private" => "私聊",
        "group" => "群內",
        "delete" => "刪除訊息",
        "mute" => "禁言",
        "kick" => "踢出",
        "ban" => "封禁",
        "owner" => "僅群主",
        "control" => "授權名單裡的人",
        // 入群申請不滿足條件時 (09-30).
        "challenge" => "出題驗證",
        "keep" => "留給管理員",
        "decline" => "直接拒絕",
        _ => value,
    }
}
pub async fn panel(db: &Database, scope: &Scope, key: &str, destination: i64) -> Result<Effect> {
    panel_in(db, scope, key, destination, "zh-TW").await
}
pub async fn panel_in(
    db: &Database,
    scope: &Scope,
    key: &str,
    destination: i64,
    language: &str,
) -> Result<Effect> {
    panel_in_sub(db, scope, key, None, destination, language).await
}
/// The screenshot-style page when the module has one (see `pages`), else the
/// generic field list; `sub` selects a sub-page such as 「更多」.
pub async fn panel_in_sub(
    db: &Database,
    scope: &Scope,
    key: &str,
    sub: Option<&str>,
    destination: i64,
    language: &str,
) -> Result<Effect> {
    let (key, sub) = page_target(key, sub);
    if let Some(page) = super::pages::render(db, scope, key, sub, destination, language).await? {
        return Ok(page);
    }
    generic_page(db, scope, key, destination, language).await
}
/// The page as it would look with `module` holding `value` (a previewed change);
/// `None` when the page has no screenshot-style layout.
pub async fn panel_preview(
    db: &Database,
    scope: &Scope,
    key: &str,
    sub: Option<&str>,
    destination: i64,
    language: &str,
    value: Value,
) -> Result<Option<Effect>> {
    let stored_as = module(key)?.key;
    let (page, sub) = page_target(key, sub);
    super::pages::render_with(
        db,
        scope,
        page,
        sub,
        destination,
        language,
        std::collections::BTreeMap::from([(stored_as, value)]),
    )
    .await
}
/// A field's button may live on another module's page (cleanup switches sit on
/// the anti-spam page): its callbacks then carry `@page` or `@page/sub` in the
/// sub-page slot so the click returns to the page it came from.
pub fn page_target<'a>(key: &'a str, sub: Option<&'a str>) -> (&'a str, Option<&'a str>) {
    match sub.and_then(|s| s.strip_prefix('@')) {
        Some(target) => match target.split_once('/') {
            Some((page, sub)) => (page, Some(sub)),
            None => (target, None),
        },
        None => (key, sub),
    }
}
async fn generic_page(
    db: &Database,
    scope: &Scope,
    key: &str,
    destination: i64,
    language: &str,
) -> Result<Effect> {
    use super::ui;
    let module = module(key)?;
    let value = current(db, scope, key).await?;
    let mut rows: Vec<Vec<Value>> = vec![];
    if key == "points" {
        rows.push(vec![ui::button(
            ui::text(language, "point.open"),
            format!("pt:{}", scope.chat),
        )]);
    }
    let mut switches = vec![];
    for field in &module.fields {
        let label = ui::field_name(language, key, field.key);
        let display = match field.input {
            Input::Bool => ui::state(language, value[field.key] == true),
            Input::Choice(_) => ui::text(
                language,
                &format!("choice.{}", value[field.key].as_str().unwrap_or("")),
            ),
            Input::Content | Input::ContentText | Input::Media => {
                ui::text(language, "edit_content")
            }
            Input::Buttons => ui::text(language, "edit_buttons"),
            Input::Lines => format!(
                "{} {}",
                value[field.key].as_array().map(Vec::len).unwrap_or(0),
                ui::text(language, "items")
            ),
            _ => {
                let content = value[field.key]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value[field.key].to_string());
                if content.is_empty() {
                    ui::text(language, "unset")
                } else {
                    ui::short(&content, 32)
                }
            }
        };
        let caption = format!("{label} · {display}");
        let button = ui::button(
            caption.clone(),
            format!("f:{}:{key}:{}", scope.chat, field.key),
        );
        if matches!(field.input, Input::Bool)
            && field.key != "enabled"
            && caption.chars().count() <= 24
        {
            switches.push(button);
            if switches.len() == 2 {
                rows.push(std::mem::take(&mut switches));
            }
        } else {
            if !switches.is_empty() {
                rows.push(std::mem::take(&mut switches));
            }
            rows.push(vec![button]);
        }
    }
    if !switches.is_empty() {
        rows.push(switches);
    }
    if key == "welcome" {
        rows.push(vec![super::emoji::glyph_button(
            "👁",
            &ui::text(language, "preview"),
            format!("preview:{}:welcome", scope.chat),
        )]);
    }
    let mut notes = String::new();
    if key == "verification" {
        notes = format!("\n\n{}", ui::text(language, "verification_note"));
    }
    if matches!(key, "night" | "toggle") {
        rows.push(vec![super::emoji::glyph_button(
            "↻",
            &ui::text(language, "verify_permissions"),
            format!("gpcheck:{}", scope.chat),
        )]);
        notes = format!(
            "\n\n{}",
            super::lang::escape_html(&crate::content::group::status(db, scope, language).await?)
        );
    }
    rows.push(vec![ui::button(
        format!("« {}", ui::text(language, "back")),
        format!("manage:{}", scope.chat),
    )]);
    let state = value["enabled"]
        .as_bool()
        .map(|v| format!("\n{}", ui::state(language, v)))
        .unwrap_or_default();
    Ok(ui::menu(
        destination,
        format!(
            "{} <b>{}</b>{state}{notes}",
            super::emoji::text(key),
            ui::module_name(language, key)
        ),
        rows,
    ))
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MenuOrigin {
    pub chat: i64,
    pub message: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub chat: i64,
    pub module: String,
    pub field: String,
    #[serde(default)]
    pub origin: Option<MenuOrigin>,
    /// Sub-page (「更多」, 懲罰…) to return to after the input.
    #[serde(default)]
    pub sub: Option<String>,
}
impl Session {
    pub fn accepts(&self, message: &Message, bot: i64) -> bool {
        let Some(actor) = message.from.as_ref() else {
            return false;
        };
        match &self.origin {
            Some(origin) if origin.chat == message.chat.id => {
                (message.chat.kind == "private" && message.chat.id == actor.id)
                    || (message.chat.is_group()
                        && message.reply_to_message.as_ref().is_some_and(|reply| {
                            reply.chat.id == origin.chat
                                && reply.message_id == origin.message
                                && reply.from.as_ref().is_some_and(|u| u.id == bot && u.is_bot)
                        }))
            }
            None => message.chat.kind == "private" && message.chat.id == actor.id,
            _ => false,
        }
    }
}
pub async fn save_session(
    db: &Database,
    tenant: &str,
    user: i64,
    session: &Session,
    at: i64,
) -> Result<()> {
    let body = serde_json::to_string(session)?;
    let mut tx = db.pool.begin().await?;
    sqlx::query(
        &db.sql("INSERT OR IGNORE INTO sessions (tenant,user_id,body,expires_at) VALUES (?,?,?,?)"),
    )
    .bind(tenant)
    .bind(user)
    .bind(&body)
    .bind(at + SESSION_SECONDS)
    .execute(&mut *tx)
    .await?;
    sqlx::query(&db.sql("UPDATE sessions SET body=?,expires_at=? WHERE tenant=? AND user_id=?"))
        .bind(body)
        .bind(at + SESSION_SECONDS)
        .bind(tenant)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
/// How long an input prompt waits for its answer, in seconds.
pub const SESSION_SECONDS: i64 = 600;
/// The open input and when its prompt was (last) opened.
pub async fn session_opened(
    db: &Database,
    tenant: &str,
    user: i64,
    at: i64,
) -> Result<Option<(Session, i64)>> {
    let row: Option<(String, i64)> =
        sqlx::query_as(&db.sql(
            "SELECT body,expires_at FROM sessions WHERE tenant=? AND user_id=? AND expires_at>?",
        ))
        .bind(tenant)
        .bind(user)
        .bind(at)
        .fetch_optional(&db.pool)
        .await?;
    row.map(|(body, expires)| Ok((serde_json::from_str(&body)?, expires - SESSION_SECONDS)))
        .transpose()
}
pub async fn session(db: &Database, tenant: &str, user: i64, at: i64) -> Result<Option<Session>> {
    let body: Option<String> = sqlx::query_scalar(
        &db.sql("SELECT body FROM sessions WHERE tenant=? AND user_id=? AND expires_at>?"),
    )
    .bind(tenant)
    .bind(user)
    .bind(at)
    .fetch_optional(&db.pool)
    .await?;
    body.map(|b| Ok(serde_json::from_str(&b)?)).transpose()
}
pub async fn cancel(db: &Database, tenant: &str, user: i64) -> Result<()> {
    sqlx::query(&db.sql("UPDATE sessions SET expires_at=0 WHERE tenant=? AND user_id=?"))
        .bind(tenant)
        .bind(user)
        .execute(&db.pool)
        .await?;
    Ok(())
}
pub async fn set_field(
    db: &Database,
    scope: &Scope,
    key: &str,
    field_key: &str,
    message: &Message,
) -> Result<()> {
    set_field_checked(db, scope, key, field_key, message, |_| Ok(())).await
}
/// A duration typed as seconds (`90`), or with units: `1分30秒`, `1m30s`,
/// `2分鐘`, `1h`, `1小時5分`, `2天` (days since 10-05, for times that run
/// to days). `None` for anything else.
pub fn parse_duration(text: &str) -> Option<i64> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if text.is_empty() {
        return None;
    }
    let mut total: i64 = 0;
    let mut number: Option<i64> = None;
    let mut rest = text.as_str();
    while let Some(c) = rest.chars().next() {
        if let Some(d) = c.to_digit(10) {
            number = Some(
                number
                    .unwrap_or(0)
                    .checked_mul(10)?
                    .checked_add(i64::from(d))?,
            );
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let units: [(&str, i64); 15] = [
            ("天", 86400),
            ("日", 86400),
            ("d", 86400),
            ("小時", 3600),
            ("小时", 3600),
            ("分鐘", 60),
            ("分钟", 60),
            ("時", 3600),
            ("时", 3600),
            ("h", 3600),
            ("分", 60),
            ("min", 60),
            ("m", 60),
            ("秒", 1),
            ("s", 1),
        ];
        let lower = rest.to_lowercase();
        let (unit, factor) = units.iter().find(|(u, _)| lower.starts_with(u))?;
        total = total.checked_add(number.take()?.checked_mul(*factor)?)?;
        rest = &rest[unit.len()..];
    }
    // A last number without a unit counts as seconds.
    total.checked_add(number.unwrap_or(0))
}
/// Integer fields typed as a time to the second (`parse_duration`): 90,
/// 1分30秒, 1m30s…
pub const DURATION_FIELDS: [(&str, &str); 14] = [
    ("delete", "media_after"),
    ("delete", "invite_link_after"),
    ("cleanup", "after"),
    ("verification", "timeout_seconds"),
    ("card", "delete_after"),
    ("query", "rate_delete_after"),
    ("query", "tron_delete_after"),
    ("query", "trx_delete_after"),
    ("query", "coin_delete_after"),
    ("query", "ton_delete_after"),
    ("aichat", "delete_after"),
    ("warn", "notice_after"),
    ("memberwatch", "notice_after"),
    ("ai", "appeal_deadline"),
];
/// Hour fields typed as a time of day to the minute (09-29: 23:30, or 23
/// for the hour), with the field their minutes go to.
pub const CLOCK_FIELDS: [(&str, &str, &str); 2] = [
    ("night", "start_hour", "start_minute"),
    ("night", "end_hour", "end_minute"),
];
/// A time of day as typed: `23:30`, `7:05`, `23：30` or the hour alone.
pub fn parse_clock(text: &str) -> Option<(u32, u32)> {
    let text = text.trim();
    let (hour, minute) = match text.split_once([':', '：']) {
        Some((hour, minute)) if minute.len() == 2 => (hour, minute),
        Some(_) => return None,
        None => (text, "0"),
    };
    let digits = |s: &str| !s.is_empty() && s.len() <= 2 && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(hour) || !digits(minute) {
        return None;
    }
    let (hour, minute) = (hour.parse().ok()?, minute.parse().ok()?);
    (hour <= 23 && minute <= 59).then_some((hour, minute))
}
/// Text fields that may be empty: 「-」 clears them. A blank open word turns
/// the door off (09-28), a blank 禁N word 禁N (09-30); a blank AI 助手 prompt
/// is the built-in persona.
pub const CLEARABLE_FIELDS: [(&str, &str); 7] = [
    ("lottery", "group_link"),
    ("points", "points_alias"),
    ("points", "rank_alias"),
    ("linkblock", "open_word"),
    ("linkblock", "close_word"),
    ("aichat", "prompt"),
    ("warn", "mute_word"),
];
/// Check the resulting policy while its read/modify/write transaction holds the row lock.
/// The parsed input for a field, before it is merged into the stored value.
fn parse_field(key: &str, field_key: &str, message: &Message) -> Result<(Input, Value)> {
    let module = module(key)?;
    let field = module
        .fields
        .iter()
        .find(|f| f.key == field_key)
        .ok_or_else(|| anyhow::anyhow!("未知設定欄位。"))?;
    let text = message.text();
    let text = text.trim();
    let parsed = match field.input {
        Input::Bool => match text {
            "true" => json!(true),
            "false" => json!(false),
            _ => bail!("請使用開關按鈕。"),
        },
        // A time of day, hour and minutes (see `apply_field`).
        Input::Integer(_, _)
            if CLOCK_FIELDS
                .iter()
                .any(|(k, f, _)| *k == key && *f == field_key) =>
        {
            let (hour, minute) = parse_clock(text).context("時間格式：23:30，或整點 23。")?;
            json!({"hour":hour,"minute":minute})
        }
        Input::Integer(min, max) => {
            // 媒體刪除 takes a time to the second: 90, 1分30秒, 1m30s…
            let n = if DURATION_FIELDS.contains(&(key, field_key)) {
                parse_duration(text).context("請輸入秒數，例如 90，或 1分30秒。")?
            } else {
                text.parse::<i64>()?
            };
            if n < min || n > max {
                bail!("數字超出範圍。");
            }
            json!(n)
        }
        Input::Text => {
            if text.is_empty() || text.len() > 4096 {
                bail!("請輸入有效文字。");
            }
            if field_key == "timezone" {
                let _: chrono_tz::Tz = text.parse()?;
            }
            // 「-」 clears a field that may be empty.
            json!(
                if CLEARABLE_FIELDS.contains(&(key, field_key)) && text == "-" {
                    ""
                } else {
                    text
                }
            )
        }
        Input::Lines => {
            if text == "-" {
                json!([])
            } else if matches!(field_key, "required_channels" | "whitelist") {
                json!(
                    text.lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(|l| l.trim().parse::<i64>())
                        .collect::<std::result::Result<Vec<_>, _>>()?
                )
            } else if key == "aichat" {
                // AI 助手's fortune words: also separated by commas, once each.
                let mut words: Vec<&str> = vec![];
                for word in text.split(['\n', ',', '，', '、']).map(str::trim) {
                    if !word.is_empty() && !words.contains(&word) {
                        words.push(word);
                    }
                }
                json!(words)
            } else {
                json!(
                    text.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .collect::<Vec<_>>()
                )
            }
        }
        Input::Choice(choices) => {
            if !choices.contains(&text) {
                bail!("無效的選項。");
            }
            json!(text)
        }
        Input::Content => {
            let content = Content::from_message(message);
            content.validate()?;
            serde_json::to_value(content)?
        }
        Input::Buttons => serde_json::to_value(parse_buttons_message(message)?)?,
        // The text alone (`apply_field` leaves the media): a media message
        // is refused, `-` clears.
        Input::ContentText => {
            if message.media().is_some() || text.is_empty() {
                bail!("請傳送文字；圖片或影片請用「編輯媒體」。");
            }
            if text == "-" {
                json!({"clear":true})
            } else {
                // Untrimmed, so the formatting offsets still match.
                json!({"text":message.text(),"entities":message.entities})
            }
        }
        // The media alone; a caption sent with it is the new text. `-`
        // removes the media.
        Input::Media => match message.media() {
            Some((kind, file_id)) => {
                let mut sent = json!({
                    "media_kind":kind,
                    "file_id":file_id,
                    "animation_mime":Content::from_message(message).animation_mime,
                });
                let caption = message.caption.clone().unwrap_or_default();
                if !caption.trim().is_empty() {
                    sent["text"] = json!(caption);
                    sent["entities"] = json!(message.caption_entities);
                }
                sent
            }
            None if text == "-" => json!({"clear":true}),
            None => bail!("請傳送圖片、影片、動圖或檔案；傳送 - 移除媒體。"),
        },
    };
    Ok((field.input, parsed))
}
/// The module value after applying a parsed field to the stored value, with the
/// local validation that needs no platform lookup.
fn apply_field(
    key: &str,
    field_key: &str,
    input: Input,
    stored: &Value,
    parsed: Value,
) -> Result<Value> {
    let mut value = defaults(key)?;
    let mut stored = stored.clone();
    upgrade(key, &mut stored);
    if let Some(stored) = stored.as_object() {
        for (k, v) in stored {
            value[k] = v.clone();
        }
    }
    if key == "welcome" && field_key == "buttons" {
        value["content"]["buttons"] = parsed;
    } else if key == "welcome" && matches!(input, Input::ContentText | Input::Media) {
        // 10-03: the text and the media are each set on their own; the
        // other, and the buttons, stay as they were.
        let mut content: Content =
            serde_json::from_value(value["content"].clone()).unwrap_or_default();
        if matches!(input, Input::Media) {
            if parsed["clear"] == true {
                content.media_kind = None;
                content.file_id = None;
                content.animation_mime.clear();
            } else {
                content.media_kind = parsed["media_kind"].as_str().map(str::to_owned);
                content.file_id = parsed["file_id"].as_str().map(str::to_owned);
                content.animation_mime = parsed["animation_mime"].as_str().unwrap_or("").into();
            }
        }
        if matches!(input, Input::ContentText) && parsed["clear"] == true {
            content.text.clear();
            content.entities.clear();
            content.html = false;
        } else if let Some(text) = parsed["text"].as_str() {
            content.text = text.into();
            content.entities = parsed["entities"].as_array().cloned().unwrap_or_default();
            content.html = false;
        }
        // A caption is shorter than a message: said here, as the two parts
        // meet, instead of when the welcome is switched on.
        if content.file_id.is_some() && content.text.encode_utf16().count() > 1024 {
            bail!("配圖片或影片時，歡迎文字最多 1024 字：請先把文字改短。");
        }
        value["content"] = serde_json::to_value(content)?;
    } else if key == "delete" && field_key == "media_toggle" {
        // One kind flips; the rest stay as covered now (empty covered all).
        let kind = parsed.as_str().unwrap_or_default();
        let current: DeleteSettings = serde_json::from_value(value.clone())?;
        let kinds: Vec<&str> = crate::content::message::MEDIA_KINDS
            .into_iter()
            .filter(|k| current.covers(k) != (*k == kind))
            .collect();
        if kinds.is_empty() {
            bail!("至少要保留一種媒體；不想刪媒體，請把「媒體刪除」選「否」。");
        }
        value["media_kinds"] = json!(kinds);
    } else if let Some((_, _, minute_key)) = CLOCK_FIELDS
        .iter()
        .find(|(k, f, _)| *k == key && *f == field_key)
    {
        value[field_key] = parsed["hour"].clone();
        value[*minute_key] = parsed["minute"].clone();
    } else if key == "words" && field_key == "words_add" {
        // 「新增」 appends; the full list is edited from the list page.
        let mut words: Vec<String> =
            serde_json::from_value(value["words"].clone()).unwrap_or_default();
        for word in parsed.as_array().into_iter().flatten() {
            if let Some(word) = word.as_str()
                && !words.iter().any(|w| w == word)
            {
                words.push(word.to_owned());
            }
        }
        value["words"] = json!(words);
    } else if key == "ai" && field_key == "everyone" {
        // 「僅新人」 needs a newcomer setting to mean something: both off
        // said "every member" before this switch (10-02), so choosing 僅新人
        // then puts their defaults back.
        if parsed == false
            && value["newbie_days"].as_i64().unwrap_or(0) <= 0
            && value["newbie_messages"].as_i64().unwrap_or(0) <= 0
        {
            let defaults = crate::moderation::ai::Settings::default();
            value["newbie_days"] = json!(defaults.newbie_days);
            value["newbie_messages"] = json!(defaults.newbie_messages);
        }
        value[field_key] = parsed;
    } else {
        value[field_key] = parsed;
    }
    match key {
        "spam" => {
            let settings: rules::SpamSettings = serde_json::from_value(value.clone())?;
            if settings.enabled
                && settings.penalty == rules::Penalty::Mute
                && !(60..=365 * 86400).contains(&settings.mute_seconds)
            {
                bail!("禁言時間必須介於六十秒與三百六十五天之間。");
            }
        }
        "points" => serde_json::from_value::<points::Settings>(value.clone())?.validate()?,
        "lottery" => serde_json::from_value::<lottery::Settings>(value.clone())?.validate()?,
        "verification" => {
            // Every mode can be answered in the group but 智慧 and WebApp
            // (09-29 業主訂正), known by their keys before they are built.
            if field_key == "place"
                && value["place"] == "group"
                && value["mode"]
                    .as_str()
                    .is_some_and(|mode| auth::PRIVATE_ONLY.contains(&mode))
            {
                bail!("此模式只能私聊作答。");
            }
            serde_json::from_value::<auth::Settings>(value.clone())?.validate()?;
        }
        "welcome" if value["enabled"] == true => serde_json::from_value::<Welcome>(value.clone())?
            .content
            .validate()?,
        "autobutton" if value["enabled"] == true => {
            let buttons: AutoButtons = serde_json::from_value(value.clone())?;
            if buttons.buttons.is_empty() {
                bail!("請先設定按鈕。");
            }
        }
        "warn"
            if value["enabled"] == true
                || value["bite"] == true
                || value["revoke"] == true
                || value["count"] == true =>
        {
            let warn: rules::WarnSettings = serde_json::from_value(value.clone())?;
            if warn.warn_word.is_empty()
                || warn.ban_word.is_empty()
                || warn.warn_word == warn.ban_word
            {
                bail!("警告與封禁關鍵字必須不同且不能空白。");
            }
            // 解, 禁 and 咬他 may be blank (off) but never repeat another
            // word, in either script (撤销警告 and 警告次数 are heard in
            // both, 09-28).
            let fold = |word: &str| super::lang::fold(word.trim());
            let words: Vec<String> = [
                &warn.warn_word,
                &warn.ban_word,
                &warn.unmute_word,
                &warn.mute_word,
                &warn.bite_word,
                &warn.revoke_word,
                &warn.count_word,
            ]
            .iter()
            .map(|word| fold(word))
            .collect();
            if words
                .iter()
                .enumerate()
                .any(|(i, a)| !a.is_empty() && words[i + 1..].contains(a))
            {
                bail!("回覆式處置的各個關鍵字不能重複。");
            }
        }
        // Either word may be blank (off), but never the same word in either
        // script (09-28).
        "linkblock" => {
            let block: rules::LinkBlockSettings = serde_json::from_value(value.clone())?;
            let fold = |word: &str| super::lang::fold(word.trim());
            if !block.open_word.is_empty() && fold(&block.open_word) == fold(&block.close_word) {
                bail!("開門與關門關鍵字不能相同。");
            }
        }
        "ai" => {
            // 10-06: 「测 ㄒㄑ歡迎」 typed at the word's prompt, meant as a
            // trial, became the group's word, and 「测」 answered nothing
            // from then on. A word is one word (blank still switches the
            // trial off); only this field's own edit is checked, so a group
            // holding such a word can still change its other settings.
            if field_key == "test_word"
                && value["test_word"]
                    .as_str()
                    .is_some_and(|word| word.trim().chars().any(char::is_whitespace))
            {
                bail!(
                    "測試關鍵字不能有空白。要測試請到群裡發「测 文字」，或回覆一則訊息發「测」。"
                );
            }
            serde_json::from_value::<crate::moderation::ai::Settings>(value.clone())?.validate()?
        }
        "aichat" => serde_json::from_value::<crate::engagement::aichat::Settings>(value.clone())?
            .validate()?,
        "nsfw" => serde_json::from_value::<crate::moderation::nsfw::Settings>(value.clone())?
            .validate()?,
        "reactlimit" => {
            serde_json::from_value::<crate::moderation::reactlimit::Settings>(value.clone())?
                .validate()?
        }
        "cleanup" => {
            let cleanup: rules::CleanupSettings = serde_json::from_value(value.clone())?;
            if cleanup.whitelist_word.is_empty()
                || cleanup.unwhitelist_word.is_empty()
                || cleanup.whitelist_word == cleanup.unwhitelist_word
            {
                bail!("加白與移白關鍵字必須不同且不能空白。");
            }
            if cleanup.whitelist.iter().any(|id| *id <= 0) {
                bail!("白名單只能放使用者編號。");
            }
            // Telegram's shared accounts name nobody (09-28); one listed
            // before may stay (777000 still exempts the linked channel's
            // automatic forwards).
            let listed = stored["whitelist"].as_array();
            let service = crate::moderation::sender::SERVICE_ACCOUNTS;
            if cleanup.whitelist.iter().any(|id| {
                service.contains(id) && !listed.is_some_and(|list| list.contains(&json!(id)))
            }) {
                bail!("Telegram 共用帳號（777000、1087968824、136817688）不能加白。");
            }
        }
        "toggle" if value["enabled"] == true => {
            let toggle: Toggle = serde_json::from_value(value.clone())?;
            if toggle.open_word.is_empty()
                || toggle.close_word.is_empty()
                || toggle.open_word == toggle.close_word
            {
                bail!("開群與關群關鍵字必須不同且不能空白。");
            }
        }
        _ => {}
    }
    Ok(value)
}
/// What a field change would store, without storing it: lets the page show the
/// result before the live permission check that gates the real change.
pub async fn preview_field(
    db: &Database,
    scope: &Scope,
    key: &str,
    field_key: &str,
    message: &Message,
) -> Result<Value> {
    let (input, parsed) = parse_field(key, field_key, message)?;
    let stored: Value = db.settings(scope, key).await?;
    apply_field(key, field_key, input, &stored, parsed)
}
pub async fn set_field_checked<F>(
    db: &Database,
    scope: &Scope,
    key: &str,
    field_key: &str,
    message: &Message,
    check: F,
) -> Result<()>
where
    F: FnOnce(&Value) -> Result<()> + Send,
{
    let (input, parsed) = parse_field(key, field_key, message)?;
    let key_owned = key.to_owned();
    let field_owned = field_key.to_owned();
    db.edit_settings(scope, key, move |stored| {
        let value = apply_field(&key_owned, &field_owned, input, &stored, parsed)?;
        check(&value)?;
        Ok(value)
    })
    .await
}
