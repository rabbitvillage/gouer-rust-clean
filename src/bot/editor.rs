//! Private chat editors for group content and owner-scoped publishing materials.
use super::{
    engine::Engine,
    lang::choose,
    permission::{self, Permission},
    settings,
};
use crate::{
    content::{
        library::{self, Record},
        message::{Content, parse_buttons_message},
        schedule::{Announcement, MAX_PREVIOUS_DELAY, Schedule, Window},
    },
    engagement::lottery,
    model::{Callback, Effect, Message, User},
};
use anyhow::{Context, Result, bail};
use chrono::{NaiveDateTime, TimeZone};
use serde_json::{Value, json};

type Label = [&'static str; 3];
fn tr<'a>(language: &str, label: [&'a str; 3]) -> &'a str {
    choose(language, label[0], label[1], label[2])
}
fn kind_label(kind: &str) -> Label {
    match kind {
        "kw" => ["關鍵字回覆", "关键词回复", "Keyword replies"],
        "ann" => ["定時消息", "定时消息", "Scheduled posts"],
        "mat" => ["我的發布素材", "我的发布素材", "My publishing materials"],
        _ => ["抽獎活動", "抽奖活动", "Lotteries"],
    }
}
#[derive(Clone, Copy)]
enum Input {
    Text,
    Lines,
    Integer(i64, i64),
    Bool,
    Content,
    Buttons,
    Choice(&'static [&'static str]),
    Schedule,
    Date,
    Chats,
    /// Scheduled posts: the text alone, keeping media and buttons.
    ContentText,
    /// Scheduled posts: the media alone (a caption also becomes the text).
    Media,
    /// Daily sending hours.
    Window,
    /// A calendar day (start or end date).
    Day,
}
struct Field {
    key: &'static str,
    label: Label,
    input: Input,
}
fn f(key: &'static str, label: Label, input: Input) -> Field {
    Field { key, label, input }
}
fn fields(kind: &str) -> Vec<Field> {
    use Input::*;
    let mut fields = vec![f("title", ["名稱", "名称", "Name"], Text)];
    if kind == "lot" {
        fields.extend([
            f(
                "kind",
                ["抽獎類型", "抽奖类型", "Lottery type"],
                Choice(&[
                    "general", "points", "activity", "dice", "report", "invite", "talk",
                ]),
            ),
            f(
                "prizes",
                ["獎品，每行一項", "奖品，每行一项", "Prizes, one per line"],
                Lines,
            ),
            f(
                "winners",
                ["得獎人數", "中奖人数", "Winners"],
                Integer(1, 100),
            ),
            f(
                "cost",
                ["參加所需積分", "参加所需积分", "Entry points"],
                Integer(0, 1_000_000),
            ),
            f("closes_at", ["開獎時間", "开奖时间", "Draw time"], Date),
            f(
                "draw_count",
                [
                    "達到人數自動開獎，零為停用",
                    "达到人数自动开奖，零为停用",
                    "Draw at entry count; 0 disables",
                ],
                Integer(0, 100_000),
            ),
            f(
                "dice_target",
                ["骰子目標點數", "骰子目标点数", "Required dice value"],
                Integer(1, 6),
            ),
            f(
                "report_chat",
                ["報到群組識別碼", "报到群组识别码", "Check-in group ID"],
                Integer(i64::MIN, -1),
            ),
            f(
                "report_keyword",
                ["報到關鍵字", "报到关键词", "Check-in keyword"],
                Text,
            ),
            f(
                "min_messages",
                [
                    "最低合格發言數",
                    "最低合格发言数",
                    "Minimum accepted messages",
                ],
                Integer(0, 1_000_000),
            ),
            f(
                "required_chats",
                [
                    "必須加入的群組或頻道",
                    "必须加入的群组或频道",
                    "Required groups or channels",
                ],
                Chats,
            ),
            f(
                "name_contains",
                ["名字必須包含", "名字必须包含", "Required name text"],
                Text,
            ),
            f(
                "bio_contains",
                ["簡介必須包含", "简介必须包含", "Required bio text"],
                Text,
            ),
            f(
                "need_photo",
                ["必須設定頭像", "必须设置头像", "Require profile photo"],
                Bool,
            ),
        ]);
    } else {
        let text = || f("text", ["修改文本", "修改文本", "Edit text"], ContentText);
        let media = || f("media", ["修改媒體", "修改媒体", "Edit media"], Media);
        // Kept for a menu opened before 10-03; no page offers it any more.
        fields.push(f(
            "content",
            ["文字或媒體", "文字或媒体", "Text or media"],
            Content,
        ));
        // 10-03 (the owner: 關鍵詞回覆的文字和圖片也要分開上傳，方便單獨修改):
        // the text and the media each on their own here too, as a scheduled
        // post's are (its page places their keys itself, below).
        if kind != "ann" {
            fields.extend([text(), media()]);
        }
        fields.push(f(
            "buttons",
            ["自訂按鈕", "自定义按钮", "Message buttons"],
            Buttons,
        ));
        if matches!(kind, "kw" | "mat") {
            fields.push(f(
                "keywords",
                [
                    "搜尋或比對詞，每行一個",
                    "搜索或匹配词，每行一个",
                    "Keywords, one per line",
                ],
                Lines,
            ));
        }
        if kind == "kw" {
            fields.extend([
                f(
                    "exact",
                    [
                        "完全相符，關閉則比對包含",
                        "完全匹配，关闭则匹配包含",
                        "Exact match; off for contains",
                    ],
                    Bool,
                ),
                f(
                    "case_sensitive",
                    ["區分英文字母大小寫", "区分英文字母大小写", "Case sensitive"],
                    Bool,
                ),
            ]);
        }
        if kind == "ann" {
            fields.extend([
                f(
                    "schedule",
                    ["發送時間與週期", "发送时间与周期", "Schedule"],
                    Schedule,
                ),
                text(),
                media(),
                f("window", ["設定時段", "设置时段", "Sending hours"], Window),
                f("starts_at", ["開始日期", "开始日期", "Start date"], Day),
                f("ends_at", ["結束日期", "结束日期", "End date"], Day),
                f(
                    "delete_previous",
                    ["刪除上一條", "删除上一条", "Delete previous"],
                    Bool,
                ),
                f("pin", ["置頂", "置顶", "Pin"], Bool),
            ]);
        }
    }
    fields
}
fn choice_label(value: &str) -> Label {
    match value {
        "general" => ["通用", "通用", "General"],
        "points" => ["積分", "积分", "Points"],
        "activity" => ["活躍", "活跃", "Activity"],
        "dice" => ["骰子", "骰子", "Dice"],
        "report" => ["報到", "报到", "Check-in"],
        "invite" => ["邀請", "邀请", "Invite"],
        "talk" => ["發言排名", "发言排名", "Top talkers"],
        _ => ["未知", "未知", "Unknown"],
    }
}
/// The lottery types a new draft is made as (09-30: the type first).
const LOTTERY_TYPES: [&str; 7] = [
    "general", "points", "activity", "dice", "report", "invite", "talk",
];
/// What a lottery type is, one line each (the type menu and the draft's page).
fn lottery_type_note(kind: &str) -> Label {
    match kind {
        "points" => [
            "花積分報名，時間到隨機抽出得獎者。",
            "花积分报名，时间到随机抽出中奖者。",
            "Members pay points to enter; winners are drawn at random.",
        ],
        "activity" => [
            "發言數達門檻的人才能報名，時間到隨機抽出得獎者。",
            "发言数达门槛的人才能报名，时间到随机抽出中奖者。",
            "Members with enough messages may enter; winners are drawn at random.",
        ],
        "dice" => [
            "在群裡投出指定骰子點數就算報名，時間到隨機抽出得獎者。",
            "在群里投出指定骰子点数就算报名，时间到随机抽出中奖者。",
            "Rolling the set dice value in the group enters; winners are drawn at random.",
        ],
        "report" => [
            "在指定群組發報到關鍵字就算報名，時間到隨機抽出得獎者。",
            "在指定群组发报到关键词就算报名，时间到随机抽出中奖者。",
            "Sending the check-in word in the set group enters; winners are drawn at random.",
        ],
        "invite" => [
            "成員用自己的邀請連結拉人，截止後依成功邀請人數排名，前幾名得獎；發布時會自動開啟本群的邀請連結。",
            "成员用自己的邀请链接拉人，截止后按成功邀请人数排名，前几名中奖；发布时会自动开启本群的邀请链接。",
            "Members bring people in through their own links; at the deadline the top inviters win. Publishing turns on the group's invite links.",
        ],
        "talk" => [
            "不用報名，從發布到截止統計每位成員在本群的發言數，截止後依發言數排名，前幾名得獎。",
            "不用报名，从发布到截止统计每位成员在本群的发言条数，截止后按发言条数排名，前几名中奖。",
            "No entry: from publication to the deadline each member's messages here are counted, and the top talkers win.",
        ],
        _ => [
            "成員點按鈕報名，時間到隨機抽出得獎者。",
            "成员点按钮报名，时间到随机抽出中奖者。",
            "Members enter with a button; winners are drawn at random.",
        ],
    }
}
/// A new draft's name for its type, in its creator's language.
fn lottery_type_title(kind: &str) -> Label {
    match kind {
        "points" => ["積分抽獎", "积分抽奖", "Points lottery"],
        "activity" => ["活躍抽獎", "活跃抽奖", "Activity lottery"],
        "dice" => ["骰子抽獎", "骰子抽奖", "Dice lottery"],
        "report" => ["報到抽獎", "报到抽奖", "Check-in lottery"],
        "invite" => ["邀請抽獎", "邀请抽奖", "Invite contest"],
        "talk" => ["發言排名抽獎", "发言排名抽奖", "Talk contest"],
        _ => ["群組抽獎", "群组抽奖", "Group lottery"],
    }
}
/// Whether a lottery of type `kind` uses `field`: its page lists these
/// alone (09-30, the 业主 found the one long form 「太过于繁琐」). 邀請抽獎
/// and 發言排名抽獎 have no entries, so no entry conditions.
fn lottery_uses(kind: &str, field: &str) -> bool {
    match field {
        "cost" => kind == "points",
        "dice_target" => kind == "dice",
        "report_chat" | "report_keyword" => kind == "report",
        "draw_count" | "min_messages" | "required_chats" | "name_contains" | "bio_contains"
        | "need_photo" => !ranked_type(kind),
        _ => true,
    }
}
/// Whether a lottery of type `kind` ranks its members at the deadline (邀請,
/// 發言排名) instead of drawing entries: its draw time is a deadline, its
/// page shows a standing, and nothing is refunded when it is cancelled.
fn ranked_type(kind: &str) -> bool {
    matches!(kind, "invite" | "talk")
}
/// A record's field as the web page draws it (網頁後台原生改版, 10-21): its
/// key, its name in the reader's language (the Telegram page's words), how
/// it is entered and, for a number or a choice, what it takes.
#[derive(Clone, Debug)]
pub(crate) struct FieldSpec {
    pub key: &'static str,
    pub label: String,
    /// `text`, `lines`, `integer`, `bool`, `choice`, `content_text`,
    /// `media`, `buttons`, `schedule`, `date`, `chats`, `window` or `day`.
    pub input: &'static str,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub choices: Vec<(&'static str, String)>,
}
/// The fields of a record of `kind` the web page offers, in its page's
/// order; a lottery's only those its type (`lottery_type`) uses, as its
/// Telegram page lists them. (The old combined `content` is not offered.)
pub(crate) fn field_specs(kind: &str, lottery_type: &str, language: &str) -> Vec<FieldSpec> {
    fields(kind)
        .into_iter()
        .filter(|f| f.key != "content")
        .filter(|f| kind != "lot" || lottery_uses(lottery_type, f.key))
        .map(|f| {
            let label = if kind == "lot" && ranked_type(lottery_type) && f.key == "closes_at" {
                ["截止時間（開獎）", "截止时间（开奖）", "Deadline (draw)"]
            } else {
                f.label
            };
            let (input, min, max, choices) = match f.input {
                Input::Text => ("text", None, None, vec![]),
                Input::Lines => ("lines", None, None, vec![]),
                Input::Integer(min, max) => (
                    "integer",
                    (min != i64::MIN).then_some(min),
                    Some(max),
                    vec![],
                ),
                Input::Bool => ("bool", None, None, vec![]),
                Input::Content => ("content", None, None, vec![]),
                Input::Buttons => ("buttons", None, None, vec![]),
                Input::Choice(values) => (
                    "choice",
                    None,
                    None,
                    values
                        .iter()
                        .map(|v| (*v, tr(language, choice_label(v)).to_owned()))
                        .collect(),
                ),
                Input::Schedule => ("schedule", None, None, vec![]),
                Input::Date => ("date", None, None, vec![]),
                Input::Chats => ("chats", None, None, vec![]),
                Input::ContentText => ("content_text", None, None, vec![]),
                Input::Media => ("media", None, None, vec![]),
                Input::Window => ("window", None, None, vec![]),
                Input::Day => ("day", None, None, vec![]),
            };
            FieldSpec {
                key: f.key,
                label: tr(language, label).to_owned(),
                input,
                min,
                max,
                choices,
            }
        })
        .collect()
}
/// The lottery types a new draft may be made as, each with its name and
/// what it is (新建抽獎's menu), in the reader's language.
pub(crate) fn lottery_types(language: &str) -> Vec<(&'static str, String, String)> {
    LOTTERY_TYPES
        .iter()
        .map(|kind| {
            (
                *kind,
                tr(language, choice_label(kind)).to_owned(),
                tr(language, lottery_type_note(kind)).to_owned(),
            )
        })
        .collect()
}
/// Whether a new lottery draft may be made as type `kind`.
pub(crate) fn lottery_type_known(kind: &str) -> bool {
    LOTTERY_TYPES.contains(&kind)
}
/// A new lottery draft's name for its type, in `language` (新建抽獎's).
pub(crate) fn lottery_title(kind: &str, language: &str) -> String {
    tr(language, lottery_type_title(kind)).to_owned()
}
/// What a kind of record is called (關鍵字回覆, 定時消息…), in `language`.
pub(crate) fn kind_name(kind: &str, language: &str) -> String {
    tr(language, kind_label(kind)).to_owned()
}
/// Whether a lottery of type `kind` ranks members at its deadline (邀請,
/// 發言排名) rather than drawing entries.
pub(crate) fn ranked_lottery(kind: &str) -> bool {
    ranked_type(kind)
}

/// A change a click makes to one record (its page's buttons in Telegram and
/// the web page's controls, 10-21: one function for both).
#[derive(Clone, Debug)]
pub(crate) enum LibraryAction {
    /// The list's on/off key: active and draft swap.
    Toggle,
    /// 開啟／關閉 (nothing saved when it already is).
    State(bool),
    /// A yes-or-no field (`exact`, `case_sensitive`, `pin`,
    /// `delete_previous`, `need_photo`).
    Flag(String, bool),
    /// A choice field (a lottery's type).
    Choice(String, String),
    /// 間隔時間: every so many seconds, counted from now.
    Interval(i64),
    /// 全天發送／清除日期: `window`, `starts_at` or `ends_at` back to none.
    Clear(String),
    /// 延後刪除上一條: set to, or moved by, so many seconds.
    DelaySet(i64),
    DelayAdd(i64),
    /// ⚡立即發送.
    SendNow,
    /// 封存 (a finished lottery: off the list).
    Archive,
    /// 發布抽獎.
    Publish,
    /// 提前開獎.
    Draw,
    /// 取消活動.
    Cancel,
}
/// What an action no record of this kind has is refused with, as a field
/// it does not have is (a record that may not change says so first).
fn unknown_action(record: &Record) -> anyhow::Error {
    if matches!(record.state.as_str(), "archived" | "published") {
        anyhow::anyhow!("此項目不能修改。")
    } else {
        anyhow::anyhow!("未知欄位。")
    }
}
/// 新建抽獎 (09-30): the type first, each with what it is.
fn lottery_type_menu(destination: i64, chat: i64, language: &str) -> Effect {
    let mut text = format!(
        "{}\n\n{}",
        tr(language, ["新建抽獎", "新建抽奖", "New lottery"]),
        tr(
            language,
            [
                "先選抽獎類型，之後只需要填這一類用得到的項目：",
                "先选抽奖类型，之后只需要填这一类用得到的项目：",
                "Choose the type first; its page then asks only for what it needs:",
            ]
        )
    );
    for kind in LOTTERY_TYPES {
        text.push_str(&format!(
            "\n• {}：{}",
            tr(language, choice_label(kind)),
            tr(language, lottery_type_note(kind))
        ));
    }
    let mut rows: Vec<Vec<Value>> = LOTTERY_TYPES
        .chunks(2)
        .map(|pair| {
            pair.iter()
                .map(|kind| {
                    button(
                        tr(language, choice_label(kind)),
                        format!("new:lot:{chat}:{kind}"),
                    )
                })
                .collect()
        })
        .collect();
    rows.push(vec![button(
        tr(language, ["返回列表", "返回列表", "Back to list"]),
        format!("lib:lot:{chat}:0"),
    )]);
    menu(destination, text, rows)
}
fn button(text: impl Into<String>, data: impl Into<String>) -> Value {
    json!({"text":text.into(),"callback_data":data.into()})
}
fn menu(destination: i64, text: impl Into<String>, rows: Vec<Vec<Value>>) -> Effect {
    Effect::new(
        "sendMessage",
        json!({"chat_id":destination,"text":text.into(),"_ui":true,"reply_markup":{"inline_keyboard":rows}}),
    )
}
fn format_time(at: i64, timezone: &str) -> String {
    if at == 0 {
        return "—".into();
    }
    timezone
        .parse::<chrono_tz::Tz>()
        .ok()
        .and_then(|tz| tz.timestamp_opt(at, 0).single())
        .map(|v| v.format("%Y-%m-%d %H:%M %Z").to_string())
        .unwrap_or_else(|| at.to_string())
}
fn schedule_label(value: &Value, language: &str) -> String {
    match serde_json::from_value::<Schedule>(value.clone()) {
        Ok(Schedule::Interval { seconds, .. }) => format!(
            "{} {} {}",
            tr(language, ["每", "每", "Every"]),
            seconds / 60,
            tr(language, ["分鐘", "分钟", "minutes"])
        ),
        Ok(Schedule::Weekly {
            hour,
            minute,
            days,
            timezone,
        }) => format!("{days:?} {hour:02}:{minute:02} {timezone}"),
        Ok(Schedule::Once { at }) => format_time(at, "Asia/Taipei"),
        Err(_) => "—".into(),
    }
}
/// `1 小時`, `30 分鐘`, `2 天`: an interval as the reference page writes it.
pub(crate) fn span(seconds: i64, language: &str) -> String {
    let (count, unit) = if seconds > 0 && seconds % 86_400 == 0 {
        (seconds / 86_400, ["天", "天", "d"])
    } else if seconds > 0 && seconds % 3600 == 0 {
        (seconds / 3600, ["小時", "小时", "h"])
    } else {
        (seconds / 60, ["分鐘", "分钟", "min"])
    };
    format!("{count} {}", tr(language, unit))
}
/// 延後刪除上一條 as shown: 立即 for none, else minutes, hours or both.
pub(crate) fn delay_text(seconds: i64, language: &str) -> String {
    if seconds <= 0 {
        return tr(language, ["立即", "立即", "At once"]).to_owned();
    }
    let (hours, minutes) = (seconds / 3600, seconds % 3600 / 60);
    if hours > 0 && minutes > 0 {
        format!(
            "{hours} {} {minutes} {}",
            tr(language, ["小時", "小时", "h"]),
            tr(language, ["分鐘", "分钟", "min"])
        )
    } else {
        span(seconds, language)
    }
}
/// 重複間隔 on the post page: the interval, or a weekly or one-off time
/// (every day of the week reads 每天).
pub(crate) fn repeat_text(schedule: &Schedule, language: &str, timezone: &str) -> String {
    match schedule {
        Schedule::Interval { seconds, .. } => span(*seconds, language),
        Schedule::Weekly {
            hour,
            minute,
            days,
            timezone: zone,
        } => format!(
            "{} {hour:02}:{minute:02}{}",
            if (1..=7).all(|d| days.contains(&d)) {
                tr(language, ["每天", "每天", "Daily"]).to_owned()
            } else {
                format!(
                    "{} {}",
                    tr(language, ["每週", "每周", "Weekly"]),
                    days.iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                )
            },
            if zone == timezone {
                String::new()
            } else {
                format!(" {zone}")
            }
        ),
        Schedule::Once { at } => format!(
            "{} {}",
            tr(language, ["單次", "单次", "Once"]),
            format_time(*at, timezone)
        ),
    }
}
/// The list's tree line: `1 小時 發送一次`.
pub(crate) fn frequency(schedule: &Schedule, language: &str, timezone: &str) -> String {
    let repeat = repeat_text(schedule, language, timezone);
    if !matches!(schedule, Schedule::Interval { .. }) {
        return repeat;
    }
    match language {
        "en" => format!("every {repeat}"),
        "zh-CN" => format!("{repeat} 发送一次"),
        _ => format!("{repeat} 發送一次"),
    }
}
fn window_text(window: Option<&Window>, timezone: &str) -> String {
    match window {
        None => "-".into(),
        Some(w) => format!(
            "{:02}:{:02}-{:02}:{:02}{}",
            w.start / 60,
            w.start % 60,
            w.end / 60,
            w.end % 60,
            if w.timezone == timezone {
                String::new()
            } else {
                format!(" {}", w.timezone)
            }
        ),
    }
}
fn local(at: i64, timezone: &str, pattern: &str) -> String {
    if at <= 0 {
        return "-".into();
    }
    timezone
        .parse::<chrono_tz::Tz>()
        .ok()
        .and_then(|tz| tz.timestamp_opt(at, 0).single())
        .map(|v| v.format(pattern).to_string())
        .unwrap_or_else(|| "-".into())
}
pub(super) fn on_off(on: bool, language: &str) -> String {
    if on {
        format!("✅ {}", tr(language, ["開啟", "开启", "On"]))
    } else {
        format!("❌ {}", tr(language, ["關閉", "关闭", "Off"]))
    }
}
pub(super) fn name_or_dash(title: &str) -> &str {
    if title.trim().is_empty() { "-" } else { title }
}
/// What to type for a scheduled post's `schedule`, `window` (sending hours)
/// or `day` (start or end date): one post's page and 批次修改 ask alike.
pub(super) fn input_hint_text(key: &str, language: &str) -> &'static str {
    tr(
        language,
        match key {
            "schedule" => [
                "輸入：每 30 分鐘；或 每週 1,3,5 09:00 Asia/Taipei；或 單次 2026-12-31 18:00 Asia/Taipei。星期一是 1，星期日是 7。",
                "输入：每 30 分钟；或 每周 1,3,5 09:00 Asia/Taipei；或 单次 2026-12-31 18:00 Asia/Taipei。星期一是 1，星期日是 7。",
                "Enter: every 30 minutes; or weekly 1,3,5 09:00 Asia/Taipei; or once 2026-12-31 18:00 Asia/Taipei. Monday=1, Sunday=7.",
            ],
            "window" => [
                "輸入每天可以發送的時段，例如 09:00-22:00；可跨午夜，例如 22:00-02:00。預設用你的時區，也可以在最後加上時區。傳送 - 改回全天。",
                "输入每天可以发送的时段，例如 09:00-22:00；可跨午夜，例如 22:00-02:00。默认用你的时区，也可以在最后加上时区。发送 - 改回全天。",
                "Enter the daily sending hours, e.g. 09:00-22:00; they may cross midnight, e.g. 22:00-02:00. Your time zone is used unless you add one at the end. Send - for all day.",
            ],
            _ => [
                "輸入日期，例如 2026-10-01；傳送 - 清除。開始日期從當天 00:00 起算，結束日期到當天 23:59 為止。",
                "输入日期，例如 2026-10-01；发送 - 清除。开始日期从当天 00:00 起算，结束日期到当天 23:59 为止。",
                "Enter a date, e.g. 2026-10-01; send - to clear. A start date begins at 00:00, an end date lasts until 23:59.",
            ],
        },
    )
}
/// Limits a draft must keep; an empty post is refused only when it is on.
fn check_draft(content: &Content) -> Result<()> {
    if content.text.is_empty() && content.file_id.is_none() {
        return Ok(());
    }
    content.validate()
}

impl Engine {
    /// `view` opens a record with the cached member record; every change asks live.
    pub(crate) async fn editor_permission(
        &self,
        record: &Record,
        actor: i64,
        view: bool,
    ) -> Result<()> {
        self.require_scope(record.scope.chat).await?;
        if record.kind == "mat" {
            if record.owner != actor || record.scope.chat != actor {
                bail!("這不是你的素材。");
            }
        } else {
            self.post_permission(record.scope.chat, actor, view).await?;
        }
        Ok(())
    }
    /// A chat's content (scheduled posts, keyword replies, lotteries): its
    /// management rights, from the cache for a `view`, and in a channel the
    /// bot's right to post, asked live.
    pub(super) async fn post_permission(&self, chat: i64, actor: i64, view: bool) -> Result<()> {
        if view {
            self.require_manage_view(chat, actor, crate::db::now())
                .await?;
        } else {
            self.require_manage(chat, actor).await?;
        }
        let kind: Option<String> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT kind FROM chats WHERE tenant=? AND chat_id=?"),
        )
        .bind(&self.tenant)
        .bind(chat)
        .fetch_optional(&self.db.pool)
        .await?;
        if kind.as_deref() == Some("channel") {
            permission::require_bot(self.api.as_ref(), chat, self.bot_id, Permission::Post).await?;
        }
        Ok(())
    }
    pub(super) async fn library_list(
        &self,
        kind: &str,
        chat: i64,
        actor: i64,
        page: usize,
        language: &str,
        timezone: &str,
    ) -> Result<Effect> {
        let records = library::list(&self.db, &self.scope(chat), kind, actor, page).await?;
        let mut rows = vec![];
        let mut summary = vec![];
        if kind == "ann" {
            // Reference layout (定時消息): each post on one row — name, on/off,
            // delete — with a tree summary of every post in the text.
            for (index, record) in records.iter().take(10).enumerate() {
                let number = page * 10 + index + 1;
                let on = record.state == "active";
                let item: Option<Announcement> = serde_json::from_value(record.body.clone()).ok();
                let content = item.as_ref().map(|i| &i.content);
                let mark = |b: bool| if b { "✅" } else { "❌" };
                summary.push(format!(
                    "{} {number} {}:{}\n ├{}: {}\n ├{}\n ├{}: {}\n ├{}: {}\n └{}: {}",
                    tr(language, ["消息", "消息", "Post"]),
                    tr(language, ["名稱", "名称", "name"]),
                    super::lang::escape_html(name_or_dash(record.title())),
                    tr(language, ["狀態", "状态", "Status"]),
                    on_off(on, language),
                    item.as_ref()
                        .map(|i| frequency(&i.schedule, language, timezone))
                        .unwrap_or_else(|| "-".into()),
                    tr(language, ["媒體圖片", "媒体图片", "Media"]),
                    mark(content.is_some_and(|c| c.file_id.is_some())),
                    tr(language, ["連結按鈕", "链接按钮", "Buttons"]),
                    mark(content.is_some_and(|c| c.buttons.iter().any(|r| !r.is_empty()))),
                    tr(language, ["文本內容", "文本内容", "Text"]),
                    mark(content.is_some_and(|c| !c.text.is_empty())),
                ));
                rows.push(vec![
                    button(
                        format!("💬 {}{number}", tr(language, ["消息", "消息", "Post"])),
                        format!("ed:{}:0:view", record.id),
                    ),
                    // The list's on/off key keeps the list (and its page).
                    button(
                        on_off(on, language),
                        format!("ed:{}:{}:toggle:{page}", record.id, record.revision),
                    ),
                    button(
                        format!("🗑 {}", tr(language, ["刪除", "删除", "Delete"])),
                        format!("ed:{}:{}:archive", record.id, record.revision),
                    ),
                ]);
            }
            // 批量工具 (09-28): locked until the chat switches it on.
            let batch: super::postbatch::PostBatch =
                self.db.settings(&self.scope(chat), "postbatch").await?;
            rows.push(vec![
                button(
                    format!("⊕ {}", tr(language, ["新增", "新增", "New"])),
                    format!("new:{kind}:{chat}"),
                ),
                button(
                    format!(
                        "{} {}",
                        if batch.enabled { "📦" } else { "🔒" },
                        super::ui::text(language, "pb.create")
                    ),
                    format!("pb:{chat}:mk"),
                ),
            ]);
            if batch.enabled && !records.is_empty() {
                rows.push(vec![button(
                    format!("✏️ {}", super::ui::text(language, "pb.edit")),
                    format!("pb:{chat}"),
                )]);
            }
        } else if kind == "kw" {
            // 10-04 (the 業主: 關鍵詞的清單要像定時消息那樣管理): each reply
            // on one row — its page, on/off, delete — with a tree summary of
            // every reply in the text, and 新增 that adds a row.
            for (index, record) in records.iter().take(10).enumerate() {
                let number = page * 10 + index + 1;
                let on = record.state == "active";
                let (body, content) = (&record.body, &record.body["content"]);
                let keywords: Vec<&str> = body["keywords"]
                    .as_array()
                    .map(|words| words.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let mark = |b: bool| if b { "✅" } else { "❌" };
                summary.push(format!(
                    "{} {number} {}:{}\n ├{}: {}\n ├{}: {}\n ├{}: {}\n ├{}: {}\n ├{}: {}\n └{}: {}",
                    tr(language, ["回覆", "回复", "Reply"]),
                    tr(language, ["名稱", "名称", "name"]),
                    super::lang::escape_html(name_or_dash(record.title())),
                    tr(language, ["狀態", "状态", "Status"]),
                    on_off(on, language),
                    tr(language, ["關鍵詞", "关键词", "Keywords"]),
                    if keywords.is_empty() {
                        "-".to_owned()
                    } else {
                        super::lang::escape_html(&super::ui::short(&keywords.join("、"), 60))
                    },
                    tr(language, ["比對方式", "匹配方式", "Match"]),
                    if body["exact"] == true {
                        tr(language, ["完全相符", "完全匹配", "Exact"])
                    } else {
                        tr(language, ["包含就算", "包含即可", "Contains"])
                    },
                    tr(language, ["媒體圖片", "媒体图片", "Media"]),
                    mark(content["file_id"].is_string()),
                    tr(language, ["連結按鈕", "链接按钮", "Buttons"]),
                    mark(content["buttons"].as_array().is_some_and(|rows| {
                        rows.iter()
                            .any(|r| r.as_array().is_some_and(|r| !r.is_empty()))
                    })),
                    tr(language, ["文本內容", "文本内容", "Text"]),
                    mark(!content["text"].as_str().unwrap_or("").is_empty()),
                ));
                rows.push(vec![
                    button(
                        format!("💬 {}{number}", tr(language, ["回覆", "回复", "Reply"])),
                        format!("ed:{}:0:view", record.id),
                    ),
                    // The list's on/off key keeps the list (and its page).
                    button(
                        on_off(on, language),
                        format!("ed:{}:{}:toggle:{page}", record.id, record.revision),
                    ),
                    button(
                        format!("🗑 {}", tr(language, ["刪除", "删除", "Delete"])),
                        format!("ed:{}:{}:archive", record.id, record.revision),
                    ),
                ]);
            }
            rows.push(vec![button(
                format!("⊕ {}", tr(language, ["新增", "新增", "New"])),
                format!("new:{kind}:{chat}"),
            )]);
        } else {
            rows.push(vec![button(
                format!("⊕ {}", tr(language, ["新增草稿", "新建草稿", "New draft"])),
                format!("new:{kind}:{chat}"),
            )]);
            for record in records.iter().take(10) {
                // A published lottery says where it is (09-30), and a
                // finished one can go from the list (the user: 「已经完成的
                // 抽奖」可以删掉，不要一直累积).
                let lottery_state = if record.kind == "lot" && record.state == "published" {
                    lottery::get(&self.db, &self.tenant, &record.id)
                        .await
                        .ok()
                        .map(|(_, _, state)| state)
                } else {
                    None
                };
                let state = match (record.state.as_str(), lottery_state.as_deref()) {
                    ("published", Some("active" | "drawing")) => {
                        tr(language, ["進行中", "进行中", "Under way"])
                    }
                    ("published", Some("drawn")) => tr(language, ["已開獎", "已开奖", "Drawn"]),
                    ("published", Some("cancelled")) => {
                        tr(language, ["已取消", "已取消", "Cancelled"])
                    }
                    ("active", _) => tr(language, ["啟用", "启用", "Enabled"]),
                    ("published", _) => tr(language, ["已發布", "已发布", "Published"]),
                    _ => tr(language, ["草稿", "草稿", "Draft"]),
                };
                let mut row = vec![button(
                    format!("{} · {state}", record.title()),
                    format!("ed:{}:0:view", record.id),
                )];
                if matches!(lottery_state.as_deref(), Some("drawn" | "cancelled")) {
                    row.push(button(
                        format!("🗑 {}", tr(language, ["刪除", "删除", "Delete"])),
                        format!("ed:{}:{}:archive", record.id, record.revision),
                    ));
                }
                rows.push(row);
            }
        }
        let mut nav = vec![];
        if page > 0 {
            nav.push(button("◀", format!("lib:{kind}:{chat}:{}", page - 1)));
        }
        if records.len() > 10 {
            nav.push(button("▶", format!("lib:{kind}:{chat}:{}", page + 1)));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        if kind != "mat" {
            rows.push(vec![button(
                tr(language, ["« 返回", "« 返回", "« Back"]),
                format!("manage:{chat}"),
            )]);
        } else {
            rows.push(vec![super::ui::home_back(language)]);
        }
        let mut text = format!("<b>{}</b>", tr(language, kind_label(kind)));
        if library::numbered(kind) {
            let title: Option<String> = sqlx::query_scalar(
                &self
                    .db
                    .sql("SELECT title FROM chats WHERE tenant=? AND chat_id=?"),
            )
            .bind(&self.tenant)
            .bind(chat)
            .fetch_optional(&self.db.pool)
            .await?;
            let (icon, lead, what, none) = if kind == "ann" {
                (
                    "⏱",
                    ["設定", "设置", "Posts for"],
                    [
                        "每隔幾分鐘/小時重複發送的消息",
                        "每隔几分钟/小时重复发送的消息",
                        "repeated every few minutes or hours",
                    ],
                    ["尚未建立消息", "尚未创建消息", "No posts yet"],
                )
            } else {
                (
                    "💬",
                    ["設定", "设置", "Replies for"],
                    [
                        "有人發的消息符合關鍵詞時自動回覆的消息",
                        "有人发的消息符合关键词时自动回复的消息",
                        "sent when a message matches a keyword",
                    ],
                    ["尚未建立回覆", "尚未创建回复", "No replies yet"],
                )
            };
            text = format!(
                "{icon} {text}\n\n{} <b>{}</b> {}\n\n{}",
                tr(language, lead),
                super::lang::escape_html(&title.unwrap_or_default()),
                tr(language, what),
                if summary.is_empty() {
                    tr(language, none).to_owned()
                } else {
                    summary.join("\n\n")
                }
            );
        }
        // The list text is HTML (bold label, escaped titles).
        let mut effect = menu(actor, text, rows);
        effect.body["parse_mode"] = json!("HTML");
        Ok(effect)
    }
    /// One keyword reply's page, or one publishing material's (10-03, the
    /// 業主: laid out as a scheduled post's is): the name, on or off, each
    /// yes-or-no choice a row of its own with the one in force ticked, then
    /// what to edit two to a row. A material has words to be found by, and
    /// no way of matching to choose.
    fn reply_panel(&self, record: &Record, actor: i64, language: &str) -> Effect {
        let t = |label: Label| tr(language, label);
        let prefix = format!("ed:{}:{}", record.id, record.revision);
        let keyword = record.kind == "kw";
        let on = record.state == "active";
        let mark = |b: bool| if b { "✅" } else { "❌" };
        let (body, content) = (&record.body, &record.body["content"]);
        let keywords: Vec<&str> = body["keywords"]
            .as_array()
            .map(|words| words.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let (exact, case) = (body["exact"] == true, body["case_sensitive"] == true);
        let buttons = content["buttons"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|r| r.as_array().is_some_and(|r| !r.is_empty()))
        });
        let words = if keyword {
            t(["關鍵詞", "关键词", "Keywords"])
        } else {
            t(["搜尋詞", "搜索词", "Search words"])
        };
        let mut text = format!(
            "{} <b>{}</b>\n\n{}\n\n🏷 {}: {}\n🔴 {}: {}\n🔑 {words}: {}",
            if keyword { "💬" } else { "📦" },
            t(kind_label(&record.kind)),
            if keyword {
                t([
                    "透過此選單，你可以配置這則關鍵詞回覆",
                    "通过此菜单，你可以配置这条关键词回复",
                    "Set how this keyword reply works.",
                ])
            } else {
                t([
                    "透過此選單，你可以配置這則發布素材",
                    "通过此菜单，你可以配置这条发布素材",
                    "Set what this publishing material holds.",
                ])
            },
            t(["名稱", "名称", "Name"]),
            super::lang::escape_html(name_or_dash(record.title())),
            t(["狀態", "状态", "Status"]),
            on_off(on, language),
            if keywords.is_empty() {
                "-".to_owned()
            } else {
                super::lang::escape_html(&super::ui::short(&keywords.join("、"), 120))
            },
        );
        if keyword {
            text.push_str(&format!(
                "\n🎯 {}: {}\n🔠 {}: {}",
                t(["比對方式", "匹配方式", "Match"]),
                if exact {
                    t(["完全相符", "完全匹配", "Exact"])
                } else {
                    t(["包含就算", "包含即可", "Contains"])
                },
                t(["區分大小寫", "区分大小写", "Case sensitive"]),
                if case {
                    t(["是", "是", "Yes"])
                } else {
                    t(["否", "否", "No"])
                },
            ));
        }
        text.push_str(&format!(
            "\n\n🖼 {}: {}\n🔗 {}: {}\n📝 {}: {}",
            t(["媒體圖片", "媒体图片", "Media"]),
            mark(content["file_id"].is_string()),
            t(["連結按鈕", "链接按钮", "Buttons"]),
            mark(buttons),
            t(["文本內容", "文本内容", "Text"]),
            mark(!content["text"].as_str().unwrap_or("").is_empty()),
        ));
        let pick = |label: &str, selected: bool, data: String| {
            button(
                if selected {
                    format!("✅ {label}")
                } else {
                    label.to_owned()
                },
                data,
            )
        };
        let choice = |label: Label, key: &str, value: bool| {
            vec![
                button(format!("{}:", t(label)), "noop"),
                pick(t(["是", "是", "Yes"]), value, format!("{prefix}:{key}:yes")),
                pick(t(["否", "否", "No"]), !value, format!("{prefix}:{key}:no")),
            ]
        };
        let mut rows = vec![
            vec![button(
                format!("✏️ {}", t(["編輯名稱", "编辑名称", "Edit name"])),
                format!("{prefix}:title"),
            )],
            vec![button(
                format!(
                    "🔑 {}（{}）",
                    if keyword {
                        t(["修改關鍵詞", "修改关键词", "Edit keywords"])
                    } else {
                        t(["修改搜尋詞", "修改搜索词", "Edit search words"])
                    },
                    keywords.len()
                ),
                format!("{prefix}:keywords"),
            )],
            vec![
                button(format!("{}:", t(["狀態", "状态", "Status"])), "noop"),
                pick(t(["開啟", "开启", "On"]), on, format!("{prefix}:on")),
                pick(t(["關閉", "关闭", "Off"]), !on, format!("{prefix}:off")),
            ],
        ];
        if keyword {
            rows.extend([
                choice(["完全相符", "完全匹配", "Exact match"], "exact", exact),
                choice(
                    ["區分大小寫", "区分大小写", "Case sensitive"],
                    "case_sensitive",
                    case,
                ),
            ]);
        }
        rows.extend([
            vec![
                button(
                    format!("📝 {}", t(["修改文本", "修改文本", "Edit text"])),
                    format!("{prefix}:text"),
                ),
                button(
                    format!("📷 {}", t(["修改媒體", "修改媒体", "Edit media"])),
                    format!("{prefix}:media"),
                ),
            ],
            vec![
                button(
                    format!("🔘 {}", t(["修改按鈕", "修改按钮", "Edit buttons"])),
                    format!("{prefix}:buttons"),
                ),
                button(
                    format!("👁 {}", t(["預覽消息", "预览消息", "Preview"])),
                    format!("{prefix}:preview"),
                ),
            ],
            vec![button(
                format!("🗑 {}", t(["封存項目", "归档项目", "Archive item"])),
                format!("{prefix}:archive"),
            )],
            vec![button(
                t(["« 返回", "« 返回", "« Back"]),
                format!("lib:{}:{}:0", record.kind, record.scope.chat),
            )],
        ]);
        let mut effect = menu(actor, text, rows);
        effect.body["parse_mode"] = json!("HTML");
        effect
    }
    /// The reference bot's page for one scheduled post (定時消息 → 消息 N);
    /// with the chat's `batch` tools on, it also copies the post to other
    /// chats and opens it in 批次修改.
    fn post_panel(
        &self,
        record: &Record,
        actor: i64,
        language: &str,
        timezone: &str,
        at: i64,
        batch: bool,
    ) -> Result<Effect> {
        let item: Announcement = serde_json::from_value(record.body.clone())?;
        let t = |label: Label| tr(language, label);
        let prefix = format!("ed:{}:{}", record.id, record.revision);
        let on = record.state == "active";
        // Switched off, it shows when the post would go out once switched on.
        let next = if on {
            record.next_due
        } else {
            item.next_after(at).ok().flatten().unwrap_or(0)
        };
        let mark = |b: bool| if b { "✅" } else { "❌" };
        let content = &item.content;
        let text = format!(
            "⏱ <b>{}</b>\n\n{}\n\n🏷 {}: {}\n🔴 {}: {}\n🔁 {}: {}\n🕘 {}: {}\n↪️ {}: {}\n📅 {}: {}\n📅 {}: {}\n\n🖼 {}: {}\n🔗 {}: {}\n📝 {}: {}",
            t(["定時消息", "定时消息", "Scheduled post"]),
            t([
                "透過此選單，你可以配置消息的發送參數",
                "通过此菜单，你可以配置消息的发送参数",
                "Set how this post is sent.",
            ]),
            t(["名稱", "名称", "Name"]),
            super::lang::escape_html(name_or_dash(record.title())),
            t(["狀態", "状态", "Status"]),
            on_off(on, language),
            t(["重複間隔", "重复间隔", "Repeat"]),
            repeat_text(&item.schedule, language, timezone),
            t(["時段", "时段", "Hours"]),
            window_text(item.window.as_ref(), timezone),
            t(["下次運行", "下次运行", "Next run"]),
            local(next, timezone, "%m-%d %H:%M"),
            t(["開始日期", "开始日期", "Start date"]),
            local(item.starts_at, timezone, "%Y-%m-%d"),
            t(["結束日期", "结束日期", "End date"]),
            local(item.ends_at, timezone, "%Y-%m-%d"),
            t(["媒體圖片", "媒体图片", "Media"]),
            mark(content.file_id.is_some()),
            t(["連結按鈕", "链接按钮", "Buttons"]),
            mark(content.buttons.iter().any(|r| !r.is_empty())),
            t(["文本內容", "文本内容", "Text"]),
            mark(!content.text.is_empty()),
        );
        let pick = |label: &str, selected: bool, data: String| {
            button(
                if selected {
                    format!("✅ {label}")
                } else {
                    label.to_owned()
                },
                data,
            )
        };
        let mut rows = vec![
            vec![button(
                format!("✏️ {}", t(["編輯消息名稱", "编辑消息名称", "Edit name"])),
                format!("{prefix}:title"),
            )],
            vec![button(
                format!("⚡{}", t(["立即發送", "立即发送", " Send now"])),
                format!("{prefix}:send_now"),
            )],
            vec![
                button(format!("{}:", t(["狀態", "状态", "Status"])), "noop"),
                pick(t(["開啟", "开启", "On"]), on, format!("{prefix}:on")),
                pick(t(["關閉", "关闭", "Off"]), !on, format!("{prefix}:off")),
            ],
            vec![
                button(t(["刪除上一條", "删除上一条", "Delete previous"]), "noop"),
                pick(
                    t(["是", "是", "Yes"]),
                    item.delete_previous,
                    format!("{prefix}:delete_previous:yes"),
                ),
                pick(
                    t(["否", "否", "No"]),
                    !item.delete_previous,
                    format!("{prefix}:delete_previous:no"),
                ),
            ],
        ];
        // 刪除上一條的延後 (10-03): how long the one before stays once this
        // one is out, offered while 刪除上一條 is on.
        if item.delete_previous {
            rows.push(vec![button(
                format!(
                    "⏳ {}: {}",
                    t(["延後刪除上一條", "延后删除上一条", "Delete previous after"]),
                    delay_text(item.delete_previous_delay, language)
                ),
                format!("{prefix}:delay"),
            )]);
        }
        rows.extend([
            vec![
                button(format!("📌 {}:", t(["置頂", "置顶", "Pin"])), "noop"),
                pick(
                    t(["是", "是", "Yes"]),
                    item.pin,
                    format!("{prefix}:pin:yes"),
                ),
                pick(t(["否", "否", "No"]), !item.pin, format!("{prefix}:pin:no")),
            ],
            vec![
                button(
                    format!("📝 {}", t(["修改文本", "修改文本", "Edit text"])),
                    format!("{prefix}:text"),
                ),
                button(
                    format!("📷 {}", t(["修改媒體", "修改媒体", "Edit media"])),
                    format!("{prefix}:media"),
                ),
            ],
            vec![
                button(
                    format!("🔘 {}", t(["修改按鈕", "修改按钮", "Edit buttons"])),
                    format!("{prefix}:buttons"),
                ),
                button(
                    format!("👁 {}", t(["預覽消息", "预览消息", "Preview"])),
                    format!("{prefix}:preview"),
                ),
            ],
            vec![
                button(
                    format!("🔁 {}", t(["間隔時間", "间隔时间", "Interval"])),
                    format!("{prefix}:schedule"),
                ),
                button(
                    format!("🕘 {}", t(["設定時段", "设置时段", "Sending hours"])),
                    format!("{prefix}:window"),
                ),
            ],
            vec![
                button(
                    format!("📅 {}", t(["開始日期", "开始日期", "Start date"])),
                    format!("{prefix}:starts_at"),
                ),
                button(
                    format!("📅 {}", t(["結束日期", "结束日期", "End date"])),
                    format!("{prefix}:ends_at"),
                ),
            ],
        ]);
        let chat = record.scope.chat;
        let back = button(
            t(["« 返回", "« 返回", "« Back"]),
            format!("lib:ann:{chat}:0"),
        );
        if batch {
            rows.push(vec![button(
                format!("📋 {}", super::ui::text(language, "pb.copy")),
                format!("pb:{chat}:cp:{}", record.id),
            )]);
            rows.push(vec![
                back,
                button(
                    format!("✏️ {}", super::ui::text(language, "pb.edit")),
                    format!("pb:{chat}:o:{}", record.id),
                ),
            ]);
        } else {
            rows.push(vec![back]);
        }
        let mut effect = menu(actor, text, rows);
        effect.body["parse_mode"] = json!("HTML");
        Ok(effect)
    }
    /// 間隔時間: preset intervals, or the typed weekly / one-off format.
    /// 延後刪除上一條 (10-03): how long after a post lands the one before it
    /// is deleted, picked by buttons (set times, then finer steps).
    fn delay_page(&self, record: &Record, actor: i64, language: &str) -> Result<Effect> {
        let item: Announcement = serde_json::from_value(record.body.clone())?;
        let prefix = format!("ed:{}:{}", record.id, record.revision);
        let current = item.delete_previous_delay;
        let preset = |seconds: i64| {
            let label = delay_text(seconds, language);
            button(
                if seconds == current {
                    format!("✅ {label}")
                } else {
                    label
                },
                format!("{prefix}:delay:set:{seconds}"),
            )
        };
        let step = |seconds: i64| {
            button(
                format!(
                    "{}{}",
                    if seconds < 0 { "−" } else { "+" },
                    span(seconds.abs(), language)
                ),
                format!("{prefix}:delay:add:{seconds}"),
            )
        };
        let rows = vec![
            vec![preset(0), preset(60), preset(300)],
            vec![preset(600), preset(1800), preset(3600)],
            vec![preset(10_800), preset(21_600), preset(43_200)],
            vec![preset(MAX_PREVIOUS_DELAY)],
            vec![step(-600), step(-60), step(60), step(600)],
            vec![step(-3600), step(3600)],
            vec![button(
                tr(language, ["« 返回", "« 返回", "« Back"]),
                format!("{prefix}:view"),
            )],
        ];
        let text = format!(
            "⏳ <b>{}</b>\n\n{}: {}\n\n{}",
            tr(
                language,
                ["延後刪除上一條", "延后删除上一条", "Delete previous after"]
            ),
            tr(language, ["目前", "当前", "Current"]),
            delay_text(current, language),
            tr(
                language,
                [
                    "新的一則發出後，上一則再留多久才刪除。點上面的時間直接選，或用加減按鈕微調（最長 24 小時）。「立即」是新的一則發出就刪。上一則發出超過 48 小時後 Telegram 不讓機器人刪除，間隔很長的消息請把這裡設短一點。",
                    "新的一条发出后，上一条再留多久才删除。点上面的时间直接选，或用加减按钮微调（最长 24 小时）。“立即”是新的一条发出就删。上一条发出超过 48 小时后 Telegram 不让机器人删除，间隔很长的消息请把这里设短一点。",
                    "How long the post before stays once the new one is out. Pick a time above, or adjust it with the plus and minus buttons (24 hours at most). \"At once\" deletes it as the new one lands. Telegram lets a bot delete nothing older than 48 hours, so keep this short for posts sent far apart.",
                ]
            ),
        );
        let mut effect = menu(actor, text, rows);
        effect.body["parse_mode"] = json!("HTML");
        Ok(effect)
    }
    fn interval_page(
        &self,
        record: &Record,
        actor: i64,
        language: &str,
        timezone: &str,
    ) -> Result<Effect> {
        let item: Announcement = serde_json::from_value(record.body.clone())?;
        let prefix = format!("ed:{}:{}", record.id, record.revision);
        let current = match item.schedule {
            Schedule::Interval { seconds, .. } => seconds,
            _ => 0,
        };
        let preset = |seconds: i64| {
            let label = span(seconds, language);
            button(
                if seconds == current {
                    format!("✅ {label}")
                } else {
                    label
                },
                format!("{prefix}:schedule:{seconds}"),
            )
        };
        let rows = vec![
            vec![preset(600), preset(1800), preset(3600)],
            vec![preset(7200), preset(10_800), preset(21_600)],
            vec![preset(43_200), preset(86_400)],
            vec![button(
                format!(
                    "✏️ {}",
                    tr(
                        language,
                        [
                            "自訂（每週固定時間或單次）",
                            "自定义（每周固定时间或单次）",
                            "Custom (weekly or once)",
                        ]
                    )
                ),
                format!("{prefix}:schedule:custom"),
            )],
            vec![button(
                tr(language, ["« 返回", "« 返回", "« Back"]),
                format!("{prefix}:view"),
            )],
        ];
        let text = format!(
            "🔁 <b>{}</b>\n\n{}: {}\n\n{}",
            tr(language, ["間隔時間", "间隔时间", "Interval"]),
            tr(language, ["目前", "当前", "Current"]),
            repeat_text(&item.schedule, language, timezone),
            tr(
                language,
                [
                    "選擇多久發送一次；時段與起訖日期在上一頁另外設定。",
                    "选择多久发送一次；时段与起止日期在上一页另外设置。",
                    "Choose how often it is sent; hours and dates are set on the previous page.",
                ]
            ),
        );
        let mut effect = menu(actor, text, rows);
        effect.body["parse_mode"] = json!("HTML");
        Ok(effect)
    }
    /// 置頂 needs the bot's pin right (the edit right in a channel).
    pub(super) async fn require_bot_pin(&self, chat: i64) -> Result<()> {
        let kind: Option<String> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT kind FROM chats WHERE tenant=? AND chat_id=?"),
        )
        .bind(&self.tenant)
        .bind(chat)
        .fetch_optional(&self.db.pool)
        .await?;
        let needed = if kind.as_deref() == Some("channel") {
            Permission::Edit
        } else {
            Permission::Pin
        };
        let member = self
            .api
            .call(
                "getChatMember",
                json!({"chat_id":chat,"user_id":self.bot_id}),
            )
            .await?;
        if !permission::allowed(&member, needed) {
            bail!("機器人需要置頂訊息權限，才能開啟置頂。");
        }
        Ok(())
    }
    /// One change a click makes to `record` (see [`LibraryAction`]), once the
    /// record is open to `actor` for a change and its revision is checked:
    /// the record as stored now (as it was when it already is so).
    /// `request` names the click, so a repeated delivery sends 立即發送 once.
    pub(crate) async fn library_apply(
        &self,
        record: &Record,
        action: &LibraryAction,
        actor: i64,
        request: &str,
        at: i64,
    ) -> Result<Record> {
        // A field's own change: the field, while the record may change.
        let field = |key: &str| -> Result<Field> {
            if matches!(record.state.as_str(), "archived" | "published") {
                bail!("此項目不能修改。");
            }
            fields(&record.kind)
                .into_iter()
                .find(|f| f.key == key)
                .context("未知欄位。")
        };
        match action {
            LibraryAction::Toggle => {
                let state = if record.state == "active" {
                    "draft"
                } else {
                    "active"
                };
                library::save(&self.db, record, record.body.clone(), state, actor, at).await
            }
            LibraryAction::State(on) => {
                if !matches!(record.kind.as_str(), "ann" | "kw" | "mat") {
                    return Err(unknown_action(record));
                }
                if (record.state == "active") == *on {
                    return Ok(record.clone());
                }
                let state = if *on { "active" } else { "draft" };
                library::save(&self.db, record, record.body.clone(), state, actor, at).await
            }
            LibraryAction::Flag(key, value) => {
                let field = field(key)?;
                if !matches!(field.input, Input::Bool) {
                    bail!("未知欄位。");
                }
                if record.kind == "ann" && field.key == "pin" && *value {
                    self.require_bot_pin(record.scope.chat).await?;
                }
                let mut body = record.body.clone();
                body[field.key] = json!(value);
                if body == record.body {
                    return Ok(record.clone());
                }
                library::save(&self.db, record, body, &record.state, actor, at).await
            }
            LibraryAction::Choice(key, value) => {
                let field = field(key)?;
                let Input::Choice(choices) = field.input else {
                    bail!("未知欄位。");
                };
                if !choices.contains(&value.as_str()) {
                    bail!("無效選項。");
                }
                let mut body = record.body.clone();
                body[field.key] = json!(value);
                library::save(&self.db, record, body, &record.state, actor, at).await
            }
            LibraryAction::Interval(seconds) => {
                let field = field("schedule")?;
                if record.kind != "ann" || !matches!(field.input, Input::Schedule) {
                    bail!("未知欄位。");
                }
                let same = matches!(
                    serde_json::from_value::<Schedule>(record.body["schedule"].clone()),
                    Ok(Schedule::Interval { seconds: current, .. }) if current == *seconds
                );
                if same {
                    return Ok(record.clone());
                }
                let mut body = record.body.clone();
                body["schedule"] = serde_json::to_value(Schedule::Interval {
                    seconds: *seconds,
                    origin: at.checked_add(*seconds).context("時間超出範圍。")?,
                })?;
                library::save(&self.db, record, body, &record.state, actor, at).await
            }
            LibraryAction::Clear(key) => {
                let field = field(key)?;
                if !matches!(field.input, Input::Window | Input::Day) {
                    bail!("未知欄位。");
                }
                settings::cancel(&self.db, &self.tenant, actor).await?;
                let mut body = record.body.clone();
                if field.key == "window" {
                    if let Some(object) = body.as_object_mut() {
                        object.remove("window");
                    }
                } else {
                    body[field.key] = json!(0);
                }
                if body == record.body {
                    return Ok(record.clone());
                }
                library::save(&self.db, record, body, &record.state, actor, at).await
            }
            LibraryAction::DelaySet(_) | LibraryAction::DelayAdd(_) => {
                if record.kind != "ann" {
                    return Err(unknown_action(record));
                }
                let item: Announcement = serde_json::from_value(record.body.clone())?;
                let current = item.delete_previous_delay;
                let wanted = match action {
                    LibraryAction::DelaySet(seconds) => *seconds,
                    LibraryAction::DelayAdd(seconds) => current.saturating_add(*seconds),
                    _ => current,
                }
                .clamp(0, MAX_PREVIOUS_DELAY);
                if wanted == current {
                    return Ok(record.clone());
                }
                if record.state == "archived" {
                    bail!("此項目不能修改。");
                }
                let mut body = record.body.clone();
                body["delete_previous_delay"] = json!(wanted);
                library::save(&self.db, record, body, &record.state, actor, at).await
            }
            LibraryAction::SendNow => {
                if record.kind != "ann" {
                    return Err(unknown_action(record));
                }
                library::send_now(&self.db, record, request, at).await?;
                Ok(record.clone())
            }
            LibraryAction::Archive => {
                if record.kind == "lot" && record.state == "published" {
                    // A finished lottery leaves the list (09-30).
                    library::remove_finished_lottery(&self.db, record, actor, at).await?;
                } else {
                    library::save(&self.db, record, record.body.clone(), "archived", actor, at)
                        .await?;
                }
                library::get(&self.db, &self.tenant, &record.id).await
            }
            LibraryAction::Publish => {
                let item: lottery::Lottery = serde_json::from_value(record.body.clone())?;
                let approved = self
                    .lottery_publication_permissions(&record.scope, &item, actor)
                    .await?;
                library::publish_lottery_checked(
                    &self.db,
                    record,
                    actor,
                    at,
                    &approved,
                    &self.username,
                )
                .await?;
                library::get(&self.db, &self.tenant, &record.id).await
            }
            LibraryAction::Draw | LibraryAction::Cancel => {
                if record.kind != "lot" || record.state != "published" {
                    bail!("此抽獎尚未發布。");
                }
                if matches!(action, LibraryAction::Draw) {
                    lottery::draw(&self.db, &record.scope, &record.id, at).await?;
                } else {
                    lottery::cancel(&self.db, &record.scope, &record.id).await?;
                }
                Ok(record.clone())
            }
        }
    }
    /// A value entered for one of record `id`'s fields (`key`), as the
    /// person's own message (`message`, from them): a typed reply in
    /// Telegram, or the web page's form (10-21, one function for both). The
    /// record must still be at `revision`; a change is asked live. The
    /// record as stored now.
    pub(crate) async fn library_set_field(
        &self,
        id: &str,
        revision: i64,
        key: &str,
        message: &Message,
        at: i64,
    ) -> Result<Record> {
        let user = message.from.as_ref().context("缺少使用者。")?;
        let record = library::get(&self.db, &self.tenant, id).await?;
        self.editor_permission(&record, user.id, false).await?;
        if record.revision != revision {
            bail!("內容已更新，請從列表重新開啟。");
        }
        let field = fields(&record.kind)
            .into_iter()
            .find(|f| f.key == key)
            .context("未知欄位。")?;
        let (_, timezone) = self.db.preferences(&self.tenant, user.id).await?;
        let text = message.text();
        let text = text.trim();
        let mut body = record.body.clone();
        let parsed = match field.input {
            Input::Text => json!(if text == "-" { "" } else { text }),
            Input::Lines => json!(if text == "-" {
                vec![]
            } else {
                text.lines()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
            }),
            Input::Integer(min, max) => {
                let n = text.parse::<i64>()?;
                if !(min..=max).contains(&n) {
                    bail!("數字超出範圍。");
                }
                json!(n)
            }
            Input::Content => {
                let mut content = Content::from_message(message);
                // Replacing text/media does not silently erase separately edited buttons.
                content.buttons =
                    serde_json::from_value(body["content"]["buttons"].clone()).unwrap_or_default();
                content.validate()?;
                serde_json::to_value(content)?
            }
            Input::Buttons => json!(if text == "-" {
                vec![]
            } else {
                parse_buttons_message(message)?
            }),
            Input::Schedule => serde_json::to_value(parse_schedule(text, &timezone, at)?)?,
            Input::ContentText => {
                if message.media().is_some() || (text != "-" && text.is_empty()) {
                    bail!("請傳送文字；媒體請用「修改媒體」。");
                }
                let mut content: Content =
                    serde_json::from_value(body["content"].clone()).unwrap_or_default();
                if text == "-" {
                    content.text.clear();
                    content.entities.clear();
                } else {
                    // Untrimmed, so the formatting offsets still match.
                    content.text = message.text();
                    content.entities = message.entities.clone();
                }
                content.html = false;
                check_draft(&content)?;
                serde_json::to_value(content)?
            }
            Input::Media => {
                let mut content: Content =
                    serde_json::from_value(body["content"].clone()).unwrap_or_default();
                match message.media() {
                    Some((kind, file_id)) => {
                        content.media_kind = Some(kind.into());
                        content.file_id = Some(file_id);
                        content.animation_mime = Content::from_message(message).animation_mime;
                        let caption = message.caption.clone().unwrap_or_default();
                        if !caption.trim().is_empty() {
                            content.text = caption;
                            content.entities = message.caption_entities.clone();
                            content.html = false;
                        }
                    }
                    None if text == "-" => {
                        content.media_kind = None;
                        content.file_id = None;
                        content.animation_mime.clear();
                    }
                    None => bail!("請傳送圖片、影片、動圖或檔案；傳送 - 移除媒體。"),
                }
                check_draft(&content)?;
                serde_json::to_value(content)?
            }
            Input::Window => {
                if text == "-" {
                    Value::Null
                } else {
                    serde_json::to_value(parse_window(text, &timezone)?)?
                }
            }
            Input::Day => json!(if text == "-" {
                0
            } else {
                parse_day(text, &timezone, field.key == "ends_at")?
            }),
            Input::Date => json!(if text == "0" {
                0
            } else {
                parse_date(text, &timezone, at)?
            }),
            Input::Chats => {
                let mut ids = vec![];
                if text != "-" {
                    let lines: Vec<&str> = text
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect();
                    // Too many are refused before any is asked about.
                    if lines.len() > 20 {
                        bail!("最多 20 個群組或頻道。");
                    }
                    for line in lines {
                        // Each line is asked about before the list is kept
                        // (10-03): a chat the platform does not know, or one
                        // the bot does not administer, is refused here with
                        // the line it is on, rather than met by every member
                        // who enters. No chat's number or @name is longer
                        // than what is quoted.
                        let named =
                            |error| Named::wrap(line.chars().take(40).collect::<String>(), error);
                        let target = if let Ok(id) = line.parse::<i64>() {
                            json!(id)
                        } else if line.starts_with('@') {
                            json!(line)
                        } else {
                            return Err(named(anyhow::anyhow!("請輸入群組識別碼或 @帳號。")));
                        };
                        let id =
                            permission::require_joinable(self.api.as_ref(), &target, self.bot_id)
                                .await
                                .map_err(named)?;
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                    }
                }
                json!(ids)
            }
            _ => bail!("請使用選單按鈕。"),
        };
        if field.key == "buttons" {
            body["content"]["buttons"] = parsed;
        } else if matches!(field.input, Input::ContentText | Input::Media) {
            body["content"] = parsed;
        } else if field.key == "window" && parsed.is_null() {
            if let Some(object) = body.as_object_mut() {
                object.remove("window");
            }
        } else {
            body[field.key] = parsed;
        }
        library::save(&self.db, &record, body, &record.state, user.id, at).await
    }
    /// 預覽: the record as it would go out, into `user`'s private chat, with
    /// a way back to its page (Telegram's 預覽 and the web page's 「傳到我的
    /// Telegram」 alike).
    pub(crate) fn library_preview(
        &self,
        record: &Record,
        user: &User,
        language: &str,
    ) -> Result<Effect> {
        let destination = user.id;
        // 邀請抽獎's shows its link button too (09-30): a link, not an entry.
        let invite = record.body["kind"] == "invite";
        let mut effect = if record.kind == "lot" {
            serde_json::from_value::<lottery::Lottery>(record.body.clone())?.announcement_via(
                destination,
                record.scope.chat,
                &self.username,
            )
        } else {
            serde_json::from_value::<Content>(record.body["content"].clone())?.render(
                destination,
                Some(user),
                tr(language, ["預覽", "预览", "Preview"]),
            )?
        };
        if record.kind == "lot" && !invite {
            effect
                .body
                .as_object_mut()
                .expect("message body")
                .remove("reply_markup");
        }
        Ok(super::ui::with_back(
            effect,
            button(
                tr(language, ["返回編輯頁", "返回编辑页", "Back to editor"]),
                format!("ed:{}:{}:view", record.id, record.revision),
            ),
        ))
    }
    pub async fn editor_panel(
        &self,
        record: &Record,
        actor: i64,
        language: &str,
        timezone: &str,
        at: i64,
    ) -> Result<Effect> {
        if record.kind == "ann" && record.state != "archived" {
            let batch: super::postbatch::PostBatch =
                self.db.settings(&record.scope, "postbatch").await?;
            return self.post_panel(record, actor, language, timezone, at, batch.enabled);
        }
        if matches!(record.kind.as_str(), "kw" | "mat") && record.state != "archived" {
            return Ok(self.reply_panel(record, actor, language));
        }
        let prefix = format!("ed:{}:{}", record.id, record.revision);
        let mut rows = vec![];
        let mut text = format!(
            "{}\n{}",
            tr(language, kind_label(&record.kind)),
            record.title()
        );
        // A lottery's type, and what it is (09-30).
        let lottery_type = record.body["kind"].as_str().unwrap_or("general");
        let invite = record.kind == "lot" && lottery_type == "invite";
        let talk = record.kind == "lot" && lottery_type == "talk";
        let ranked = invite || talk;
        if record.kind == "lot" && record.state == "draft" {
            text.push_str(&format!(
                "\n{}：{}",
                tr(language, choice_label(lottery_type)),
                tr(language, lottery_type_note(lottery_type))
            ));
        }
        if record.state == "published" {
            let (scope, published, state) =
                lottery::get(&self.db, &self.tenant, &record.id).await?;
            let state_label = match state.as_str() {
                "active" if ranked => tr(language, ["進行中", "进行中", "Under way"]),
                "active" => tr(language, ["接受報名", "接受报名", "Open"]),
                "drawn" => tr(language, ["已開獎", "已开奖", "Drawn"]),
                _ => tr(language, ["已取消", "已取消", "Cancelled"]),
            };
            if ranked {
                // 邀請抽獎 and 發言排名抽獎 have no entries: the standing so
                // far, as the draw would rank it now (09-30, the 业主「没有
                // 统计邀请」; 10-19 「看不到实际的发言排名」).
                text.push_str(&format!(
                    "\n{state_label} · {} {}",
                    tr(language, ["截止", "截止", "ends"]),
                    published.deadline_text()
                ));
                if state == "active" {
                    let shown = published.winners.min(10) as i64;
                    let standings = if talk {
                        lottery::talk_standings(&self.db, &scope, &published, shown, at).await?
                    } else {
                        lottery::invite_standings(&self.db, &scope, &published, shown, at).await?
                    };
                    text.push_str(&format!(
                        "\n\n{}",
                        tr(
                            language,
                            if talk {
                                [
                                    "目前排名（發言數）",
                                    "目前排名（发言条数）",
                                    "Standing so far (messages)",
                                ]
                            } else {
                                [
                                    "目前排名（成功邀請人數）",
                                    "目前排名（成功邀请人数）",
                                    "Standing so far (successful invites)",
                                ]
                            }
                        )
                    ));
                    if standings.is_empty() {
                        text.push_str(&format!(
                            "\n{}",
                            tr(
                                language,
                                if talk {
                                    ["還沒有人發言。", "还没有人发言。", "Nobody has spoken yet."]
                                } else {
                                    [
                                        "還沒有人成功邀請。",
                                        "还没有人成功邀请。",
                                        "Nobody has brought anyone in yet.",
                                    ]
                                }
                            )
                        ));
                    }
                    for (index, (inviter, count)) in standings.iter().enumerate() {
                        let name = match self.db.user(&self.tenant, *inviter).await? {
                            Some(u) if !u.username.is_empty() => format!("@{}", u.username),
                            Some(u) => format!("{} {}", u.first_name, u.last_name)
                                .trim()
                                .to_owned(),
                            None => inviter.to_string(),
                        };
                        text.push_str(&format!(
                            "\n{}. {} — {count} {}",
                            index + 1,
                            super::ui::short(&name, 24),
                            tr(
                                language,
                                if talk {
                                    ["則", "条", ""]
                                } else {
                                    ["人", "人", ""]
                                }
                            )
                        ));
                    }
                }
            } else {
                let count: i64 = sqlx::query_scalar(
                    &self
                        .db
                        .sql("SELECT COUNT(*) FROM lottery_entries WHERE lottery_id=?"),
                )
                .bind(&record.id)
                .fetch_one(&self.db.pool)
                .await?;
                text.push_str(&format!(
                    "\n{state_label} · {count} {}",
                    tr(language, ["人參加", "人参加", "entries"])
                ));
            }
            if state == "active" {
                rows.push(vec![
                    button(
                        tr(language, ["提前開獎", "提前开奖", "Draw now"]),
                        format!("{prefix}:draw"),
                    ),
                    button(
                        tr(
                            language,
                            if invite {
                                ["取消活動", "取消活动", "Cancel"]
                            } else {
                                [
                                    "取消活動並退還積分",
                                    "取消活动并退还积分",
                                    "Cancel and refund points",
                                ]
                            },
                        ),
                        format!("{prefix}:cancel"),
                    ),
                ]);
            }
            rows.push(vec![button(
                tr(language, ["得獎紀錄", "中奖记录", "Winner records"]),
                format!("{prefix}:results"),
            )]);
            // Finished: it can go from the list (09-30).
            if matches!(state.as_str(), "drawn" | "cancelled") {
                rows.push(vec![button(
                    format!("🗑 {}", tr(language, ["刪除", "删除", "Delete"])),
                    format!("{prefix}:archive"),
                )]);
            }
        } else if record.state != "archived" {
            for field in fields(&record.kind)
                .into_iter()
                .filter(|f| record.kind != "lot" || lottery_uses(lottery_type, f.key))
                // The text and the media have a row each since 10-03.
                .filter(|f| f.key != "content")
            {
                let value = &record.body[field.key];
                let content = &record.body["content"];
                let set = |set: bool| {
                    tr(
                        language,
                        if set {
                            ["已設定", "已设置", "Set"]
                        } else {
                            ["尚未設定", "尚未设置", "Not set"]
                        },
                    )
                };
                let display = match field.input {
                    Input::Bool => tr(
                        language,
                        if value == true {
                            ["開啟", "开启", "On"]
                        } else {
                            ["關閉", "关闭", "Off"]
                        },
                    )
                    .into(),
                    Input::ContentText => {
                        set(!content["text"].as_str().unwrap_or("").is_empty()).into()
                    }
                    Input::Media => set(content["file_id"].is_string()).into(),
                    Input::Buttons => record.body["content"]["buttons"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .map(|v| v.as_array().map(Vec::len).unwrap_or(0))
                                .sum::<usize>()
                        })
                        .unwrap_or(0)
                        .to_string(),
                    Input::Lines | Input::Chats => {
                        format!("{}", value.as_array().map(Vec::len).unwrap_or(0))
                    }
                    Input::Choice(_) => {
                        tr(language, choice_label(value.as_str().unwrap_or(""))).into()
                    }
                    Input::Date => format_time(value.as_i64().unwrap_or(0), timezone),
                    Input::Schedule => schedule_label(value, language),
                    _ => value
                        .as_str()
                        .map(|s| s.chars().take(36).collect())
                        .unwrap_or_else(|| value.to_string()),
                };
                // 邀請抽獎's and 發言排名抽獎's draw time is its deadline.
                let label = if ranked_type(lottery_type) && field.key == "closes_at" {
                    ["截止時間（開獎）", "截止时间（开奖）", "Deadline (draw)"]
                } else {
                    field.label
                };
                rows.push(vec![button(
                    format!("{}：{display}", tr(language, label)),
                    format!("{prefix}:{}", field.key),
                )]);
            }
            rows.push(vec![button(
                tr(language, ["預覽", "预览", "Preview"]),
                format!("{prefix}:preview"),
            )]);
            if record.kind == "lot" {
                rows.push(vec![button(
                    tr(language, ["發布抽獎", "发布抽奖", "Publish lottery"]),
                    format!("{prefix}:publish"),
                )]);
            } else {
                rows.push(vec![button(
                    tr(
                        language,
                        if record.state == "active" {
                            ["停用", "停用", "Disable"]
                        } else {
                            ["啟用", "启用", "Enable"]
                        },
                    ),
                    format!("{prefix}:toggle"),
                )]);
            }
            rows.push(vec![button(
                tr(language, ["封存項目", "归档项目", "Archive item"]),
                format!("{prefix}:archive"),
            )]);
        }
        if record.kind == "ann" {
            text.push_str(&format!(
                "\n{}：{}\n{}：{}",
                tr(language, ["下一次發送", "下次发送", "Next send"]),
                format_time(record.next_due, timezone),
                tr(language, ["最近排入發送", "最近安排发送", "Last queued"]),
                format_time(record.last_run, timezone)
            ));
        }
        rows.push(vec![button(
            tr(language, ["返回列表", "返回列表", "Back to list"]),
            format!("lib:{}:{}:0", record.kind, record.scope.chat),
        )]);
        Ok(menu(actor, text, rows))
    }
    pub async fn editor_callback(&self, callback: &Callback, at: i64) -> Result<Vec<Effect>> {
        let user = &callback.from;
        // Editor menus and previews live in the actor's private chat.
        let destination = user.id;
        let (language, timezone) = self.db.preferences(&self.tenant, user.id).await?;
        let parts: Vec<&str> = callback.data.split(':').collect();
        let p = |i: usize| parts.get(i).copied().context("無效的編輯按鈕。");
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        match p(0)? {
            "lib" | "new" => {
                let kind = p(1)?;
                if !matches!(kind, "kw" | "ann" | "mat" | "lot") {
                    bail!("未知種類。");
                }
                let chat = p(2)?.parse::<i64>()?;
                self.require_scope(chat).await?;
                if kind == "mat" {
                    if chat != user.id {
                        bail!("這不是你的素材。");
                    }
                } else if p(0)? == "lib" {
                    // Listing is a view; creating a draft asks the platform live.
                    self.require_manage_view(chat, user.id, at).await?;
                } else {
                    self.require_manage(chat, user.id).await?;
                }
                settings::cancel(&self.db, &self.tenant, user.id).await?;
                // 新建抽獎 asks for the type first (09-30).
                let lottery_type = parts.get(3).copied();
                if p(0)? == "new" && kind == "lot" && lottery_type.is_none() {
                    effects.push(lottery_type_menu(user.id, chat, &language));
                } else if p(0)? == "new" {
                    let lottery_type = lottery_type.filter(|_| kind == "lot");
                    if lottery_type.is_some_and(|t| !LOTTERY_TYPES.contains(&t)) {
                        bail!("無效選項。");
                    }
                    let mut record = library::create_capped(
                        &self.db,
                        &self.scope(chat),
                        kind,
                        user.id,
                        &callback.id,
                        at,
                    )
                    .await?;
                    if let Some(lottery_type) = lottery_type
                        && record.body["kind"] != lottery_type
                    {
                        let mut body = record.body.clone();
                        body["kind"] = json!(lottery_type);
                        body["title"] = json!(tr(&language, lottery_type_title(lottery_type)));
                        record = library::save(&self.db, &record, body, &record.state, user.id, at)
                            .await?;
                    }
                    if library::numbered(kind) {
                        // Like the reference bot, 新增 adds a row to the list and
                        // shows the page it lands on (a keyword reply's too,
                        // 10-04).
                        let count: i64 = sqlx::query_scalar(&self.db.sql(
                            "SELECT COUNT(*) FROM content_library WHERE tenant=? AND chat_id=? AND kind=? AND state<>'archived'",
                        ))
                        .bind(&self.tenant)
                        .bind(chat)
                        .bind(kind)
                        .fetch_one(&self.db.pool)
                        .await?;
                        effects.push(
                            self.library_list(
                                kind,
                                chat,
                                user.id,
                                ((count.max(1) - 1) / 10) as usize,
                                &language,
                                &timezone,
                            )
                            .await?,
                        );
                    } else {
                        effects.push(
                            self.editor_panel(&record, user.id, &language, &timezone, at)
                                .await?,
                        );
                    }
                } else {
                    effects.push(
                        self.library_list(
                            kind,
                            chat,
                            user.id,
                            p(3)?.parse()?,
                            &language,
                            &timezone,
                        )
                        .await?,
                    );
                }
            }
            "ed" => {
                let record = library::get(&self.db, &self.tenant, p(1)?).await?;
                let action = p(3)?;
                self.editor_permission(&record, user.id, action == "view")
                    .await?;
                if action != "view" && record.revision != p(2)?.parse::<i64>()? {
                    bail!("內容已更新，請從列表重新開啟。");
                }
                let prefix = format!("ed:{}:{}", record.id, record.revision);
                match action {
                    "view" => {
                        settings::cancel(&self.db, &self.tenant, user.id).await?;
                        effects.push(
                            self.editor_panel(&record, user.id, &language, &timezone, at)
                                .await?,
                        );
                    }
                    "preview" => {
                        effects.push(self.library_preview(&record, user, &language)?);
                    }
                    "toggle" => {
                        let saved = self
                            .library_apply(
                                &record,
                                &LibraryAction::Toggle,
                                user.id,
                                &callback.id,
                                at,
                            )
                            .await?;
                        // The list's on/off key carries its page and keeps
                        // the list: a scheduled post's, and a keyword reply's
                        // (10-04).
                        let listed = parts.get(4).and_then(|v| v.parse::<usize>().ok());
                        if record.kind == "ann" || (record.kind == "kw" && listed.is_some()) {
                            let page = listed.unwrap_or(0);
                            effects.push(
                                self.library_list(
                                    &record.kind,
                                    record.scope.chat,
                                    user.id,
                                    page,
                                    &language,
                                    &timezone,
                                )
                                .await?,
                            );
                        } else {
                            effects.push(
                                self.editor_panel(&saved, user.id, &language, &timezone, at)
                                    .await?,
                            );
                        }
                    }
                    "on" | "off" if matches!(record.kind.as_str(), "ann" | "kw" | "mat") => {
                        let saved = self
                            .library_apply(
                                &record,
                                &LibraryAction::State(action == "on"),
                                user.id,
                                &callback.id,
                                at,
                            )
                            .await?;
                        effects.push(
                            self.editor_panel(&saved, user.id, &language, &timezone, at)
                                .await?,
                        );
                    }
                    "delay" if record.kind == "ann" => {
                        // 延後刪除上一條 (10-03): its page, a set time
                        // (`set:<seconds>`) or a step (`add:<seconds>`).
                        let amount = || -> Result<i64> { Ok(p(5)?.parse()?) };
                        let change = match parts.get(4).copied() {
                            Some("set") => Some(LibraryAction::DelaySet(amount()?)),
                            Some("add") => Some(LibraryAction::DelayAdd(amount()?)),
                            _ => None,
                        };
                        let saved = match change {
                            Some(change) => {
                                self.library_apply(&record, &change, user.id, &callback.id, at)
                                    .await?
                            }
                            None => record.clone(),
                        };
                        effects.push(self.delay_page(&saved, user.id, &language)?);
                    }
                    "send_now" if record.kind == "ann" => {
                        // ⚡立即發送: one post now; the schedule stays as it is.
                        self.library_apply(
                            &record,
                            &LibraryAction::SendNow,
                            user.id,
                            &callback.id,
                            at,
                        )
                        .await?;
                        effects[0].body["text"] = json!(tr(
                            &language,
                            [
                                "⚡ 已排入發送，幾秒內會出現在群組。",
                                "⚡ 已排入发送，几秒内会出现在群组。",
                                "⚡ Queued; it appears in the chat within seconds.",
                            ]
                        ));
                    }
                    "publish" | "archive" | "draw" | "cancel" => {
                        // 邀請抽獎 has no entries and nothing to refund (09-30);
                        // 發言排名抽獎 neither (10-19).
                        let invite = record.kind == "lot" && record.body["kind"] == "invite";
                        let talk = record.kind == "lot" && record.body["kind"] == "talk";
                        effects.push(menu(user.id,tr(&language,match action {
                            "publish" if talk=>["確認發布？發布後開始統計成員在本群的發言數，截止時依發言數排名開獎。","确认发布？发布后开始统计成员在本群的发言条数，截止时按发言条数排名开奖。","Publish? Messages count from now, and the top talkers win at the deadline."],
                            "draw" if talk=>["確認現在就結束並依目前的發言數開獎？","确认现在就结束并按目前的发言条数开奖？","End now and rank by the messages so far?"],
                            "cancel" if talk=>["確認取消發言排名抽獎？取消後不會開獎。","确认取消发言排名抽奖？取消后不会开奖。","Cancel the contest? Nobody will win."],
                            "publish" if invite=>["確認發布？發布後開始統計成員的成功邀請，截止時依人數排名開獎；本群的邀請連結會自動開啟。","确认发布？发布后开始统计成员的成功邀请，截止时按人数排名开奖；本群的邀请链接会自动开启。","Publish? Successful invites count from now, and the top inviters win at the deadline; the group's invite links are turned on."],
                            "publish"=>["確認發布？發布後開始接受報名，活動條件將鎖定。","确认发布？发布后开始报名，活动条件将锁定。","Publish and open entries? Lottery conditions will be locked."],
                            "draw" if invite=>["確認現在就結束並依目前的成功邀請人數開獎？","确认现在就结束并按目前的成功邀请人数开奖？","End now and rank by the invites so far?"],
                            "draw"=>["確認立即結束報名並開獎？","确认立即结束报名并开奖？","Close entries and draw now?"],
                            "cancel" if invite=>["確認取消邀請抽獎？取消後不會開獎。","确认取消邀请抽奖？取消后不会开奖。","Cancel the contest? Nobody will win."],
                            "cancel"=>["確認取消？已收取的參加積分會退還一次。","确认取消？已收取的参加积分会退还一次。","Cancel? Charged entry points will be refunded once."],
                            "archive" if record.kind == "lot" && record.state == "published"=>["確認刪除這個已完成的抽獎？會從抽獎列表移除，得獎紀錄仍保留在資料庫。","确认删除这个已完成的抽奖？会从抽奖列表移除，中奖记录仍保留在数据库。","Delete this finished lottery? It leaves the list; its results stay on record."],
                            _=>["確認封存？內容保留，但不再使用。","确认归档？保留内容但停止使用。","Archive? Content will be retained and disabled."],
                        }),vec![vec![button(tr(&language,["確認","确认","Confirm"]),format!("{prefix}:yes_{action}")),button(tr(&language,["返回","返回","Back"]),format!("{prefix}:view"))]]));
                    }
                    "yes_publish" => {
                        let saved = self
                            .library_apply(
                                &record,
                                &LibraryAction::Publish,
                                user.id,
                                &callback.id,
                                at,
                            )
                            .await?;
                        effects.push(
                            self.editor_panel(&saved, user.id, &language, &timezone, at)
                                .await?,
                        );
                    }
                    "yes_archive" => {
                        self.library_apply(
                            &record,
                            &LibraryAction::Archive,
                            user.id,
                            &callback.id,
                            at,
                        )
                        .await?;
                        effects.push(
                            self.library_list(
                                &record.kind,
                                record.scope.chat,
                                user.id,
                                0,
                                &language,
                                &timezone,
                            )
                            .await?,
                        );
                    }
                    "yes_draw" | "yes_cancel" => {
                        let change = if action == "yes_draw" {
                            LibraryAction::Draw
                        } else {
                            LibraryAction::Cancel
                        };
                        self.library_apply(&record, &change, user.id, &callback.id, at)
                            .await?;
                        effects.push(
                            self.editor_panel(&record, user.id, &language, &timezone, at)
                                .await?,
                        );
                    }
                    "results" => {
                        if record.kind != "lot" || record.state != "published" {
                            bail!("尚無紀錄。");
                        }
                        let result: String = sqlx::query_scalar(&self.db.sql(
                            "SELECT result FROM lotteries WHERE tenant=? AND id=? AND chat_id=?",
                        ))
                        .bind(&self.tenant)
                        .bind(&record.id)
                        .bind(record.scope.chat)
                        .fetch_one(&self.db.pool)
                        .await?;
                        let ids: Vec<i64> = serde_json::from_str(&result)?;
                        effects.push(menu(
                            user.id,
                            format!(
                                "{}\n{}",
                                tr(&language, ["得獎紀錄", "中奖记录", "Winners"]),
                                if ids.is_empty() {
                                    tr(
                                        &language,
                                        ["目前沒有得獎者。", "目前没有中奖者。", "No winners yet."],
                                    )
                                    .into()
                                } else {
                                    ids.iter()
                                        .map(i64::to_string)
                                        .collect::<Vec<_>>()
                                        .join("\n")
                                }
                            ),
                            vec![vec![button(
                                tr(&language, ["返回", "返回", "Back"]),
                                format!("{prefix}:view"),
                            )]],
                        ));
                    }
                    _ => {
                        if matches!(record.state.as_str(), "archived" | "published") {
                            bail!("此項目不能修改。");
                        }
                        let field = fields(&record.kind)
                            .into_iter()
                            .find(|f| f.key == action)
                            .context("未知欄位。")?;
                        match field.input {
                            Input::Bool => {
                                let value = match parts.get(4).copied() {
                                    Some("yes") => true,
                                    Some("no") => false,
                                    _ => record.body[field.key] != true,
                                };
                                let saved = self
                                    .library_apply(
                                        &record,
                                        &LibraryAction::Flag(field.key.into(), value),
                                        user.id,
                                        &callback.id,
                                        at,
                                    )
                                    .await?;
                                effects.push(
                                    self.editor_panel(&saved, user.id, &language, &timezone, at)
                                        .await?,
                                );
                            }
                            Input::Choice(choices) => {
                                if let Some(value) = parts.get(4) {
                                    let saved = self
                                        .library_apply(
                                            &record,
                                            &LibraryAction::Choice(
                                                field.key.into(),
                                                (*value).into(),
                                            ),
                                            user.id,
                                            &callback.id,
                                            at,
                                        )
                                        .await?;
                                    effects.push(
                                        self.editor_panel(
                                            &saved, user.id, &language, &timezone, at,
                                        )
                                        .await?,
                                    );
                                } else {
                                    effects.push(menu(
                                        user.id,
                                        tr(&language, field.label),
                                        choices
                                            .iter()
                                            .map(|c| {
                                                vec![button(
                                                    tr(&language, choice_label(c)),
                                                    format!("{prefix}:{action}:{c}"),
                                                )]
                                            })
                                            .chain(std::iter::once(vec![button(
                                                tr(&language, ["返回", "返回", "Back"]),
                                                format!("{prefix}:view"),
                                            )]))
                                            .collect(),
                                    ));
                                }
                            }
                            Input::Schedule
                                if record.kind == "ann" && parts.get(4) != Some(&"custom") =>
                            {
                                if let Some(value) = parts.get(4) {
                                    let seconds: i64 = value.parse()?;
                                    let saved = self
                                        .library_apply(
                                            &record,
                                            &LibraryAction::Interval(seconds),
                                            user.id,
                                            &callback.id,
                                            at,
                                        )
                                        .await?;
                                    effects.push(
                                        self.editor_panel(
                                            &saved, user.id, &language, &timezone, at,
                                        )
                                        .await?,
                                    );
                                } else {
                                    effects.push(
                                        self.interval_page(&record, user.id, &language, &timezone)?,
                                    );
                                }
                            }
                            Input::Window | Input::Day if parts.get(4) == Some(&"clear") => {
                                let saved = self
                                    .library_apply(
                                        &record,
                                        &LibraryAction::Clear(field.key.into()),
                                        user.id,
                                        &callback.id,
                                        at,
                                    )
                                    .await?;
                                effects.push(
                                    self.editor_panel(&saved, user.id, &language, &timezone, at)
                                        .await?,
                                );
                            }
                            _ => {
                                settings::save_session(
                                    &self.db,
                                    &self.tenant,
                                    user.id,
                                    &settings::Session {
                                        origin: super::ui::callback_origin(callback, self.bot_id),
                                        chat: record.scope.chat,
                                        module: format!(
                                            "library/{}/{}",
                                            record.id, record.revision
                                        ),
                                        field: field.key.into(),
                                        sub: None,
                                    },
                                    at,
                                )
                                .await?;
                                let hint = match field.input {
                                    Input::Schedule => input_hint_text("schedule", &language),
                                    Input::Date => tr(
                                        &language,
                                        [
                                            "輸入日期與時間，例如 2026-12-31 18:00 Asia/Taipei；零表示手動或依人數開獎。",
                                            "输入日期和时间，例如 2026-12-31 18:00 Asia/Taipei；零表示手动或按人数开奖。",
                                            "Enter date and time, e.g. 2026-12-31 18:00 Asia/Taipei; 0 means manual or entry-count draw.",
                                        ],
                                    ),
                                    Input::Buttons => tr(
                                        &language,
                                        [
                                            "格式：標題 - https://網址；同列用 | 分隔，多列換行。輸入 - 清空。\n要指定顏色就在標題前加 紅色-、綠色-、藍色- 或 無色-，例如：紅色-立即報名 - https://t.me/xxx",
                                            "格式：标题 - https://网址；同排用 | 分隔，多排换行。输入 - 清空。\n要指定颜色就在标题前加 红色-、绿色-、蓝色- 或 无色-，例如：红色-立即报名 - https://t.me/xxx",
                                            "Format: Title - https://url. Separate buttons with | and rows with newlines. Enter - to clear.\nFor a color put red-, green-, blue- or plain- before the title, e.g. red-Join now - https://t.me/xxx",
                                        ],
                                    ),
                                    // 10-03: what the bot needs there is
                                    // said before the list is typed.
                                    Input::Chats => tr(
                                        &language,
                                        [
                                            "每行輸入一個群組／頻道識別碼或 @帳號。輸入 - 清空。\n機器人要先是該群組或頻道的管理員，才查得到成員有沒有加入；查不到的不會存檔。",
                                            "每行输入一个群组／频道编号或 @用户名。输入 - 清空。\n机器人要先是该群组或频道的管理员，才查得到成员有没有加入；查不到的不会保存。",
                                            "One group/channel ID or @username per line. Enter - to clear.\nThe bot must be an administrator of the group or channel to tell who has joined; one it cannot check is not saved.",
                                        ],
                                    ),
                                    Input::ContentText => tr(
                                        &language,
                                        [
                                            "請傳送新的文字內容（粗體、連結等格式會保留）；傳送 - 清空文字。圖片或影片請用「修改媒體」。",
                                            "请发送新的文字内容（粗体、链接等格式会保留）；发送 - 清空文字。图片或视频请用「修改媒体」。",
                                            "Send the new text (formatting is kept). Send - to clear it. Use Edit media for photos or videos.",
                                        ],
                                    ),
                                    Input::Media => tr(
                                        &language,
                                        [
                                            "請傳送一張圖片、影片、動圖或檔案；附上的文字會一併成為文本內容。傳送 - 移除媒體。",
                                            "请发送一张图片、视频、动图或文件；附带的文字会一并成为文本内容。发送 - 移除媒体。",
                                            "Send a photo, video, GIF or file; its caption also becomes the text. Send - to remove the media.",
                                        ],
                                    ),
                                    Input::Window => input_hint_text("window", &language),
                                    Input::Day => input_hint_text("day", &language),
                                    _ => tr(
                                        &language,
                                        [
                                            "請傳送文字或媒體；可選文字欄位輸入 - 清空。",
                                            "请发送文字或媒体；可选文字字段输入 - 清空。",
                                            "Send text or media. Enter - to clear optional text fields.",
                                        ],
                                    ),
                                };
                                effects.push(menu(
                                    user.id,
                                    format!(
                                        "{}\n{hint}\n{}{}",
                                        tr(&language, field.label),
                                        tr(
                                            &language,
                                            [
                                                "十分鐘內回覆，或 /cancel 取消。",
                                                "十分钟内回复，或 /cancel 取消。",
                                                "Reply within 10 minutes, or /cancel."
                                            ]
                                        ),
                                        super::ui::input_hint(&language, destination)
                                    ),
                                    {
                                        let mut rows = vec![];
                                        if matches!(field.input, Input::Window | Input::Day) {
                                            rows.push(vec![button(
                                                tr(
                                                    &language,
                                                    if field.key == "window" {
                                                        ["全天發送", "全天发送", "Send all day"]
                                                    } else {
                                                        ["清除日期", "清除日期", "Clear date"]
                                                    },
                                                ),
                                                format!("{prefix}:{}:clear", field.key),
                                            )]);
                                        }
                                        rows.push(vec![button(
                                            tr(
                                                &language,
                                                [
                                                    "取消輸入並返回",
                                                    "取消输入并返回",
                                                    "Cancel input and return",
                                                ],
                                            ),
                                            format!("{prefix}:view"),
                                        )]);
                                        rows
                                    },
                                ));
                            }
                        }
                    }
                }
            }
            _ => bail!("未知編輯操作。"),
        }
        Ok(effects)
    }
    pub async fn editor_input(
        &self,
        session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = message.from.as_ref().context("缺少使用者。")?;
        let parts: Vec<&str> = session.module.split('/').collect();
        let id = parts.get(1).context("無效輸入狀態。")?;
        let revision = parts.get(2).context("無效版本。")?.parse::<i64>()?;
        let (language, timezone) = self.db.preferences(&self.tenant, user.id).await?;
        let saved = self
            .library_set_field(id, revision, &session.field, message, at)
            .await?;
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        Ok(vec![
            self.editor_panel(&saved, user.id, &language, &timezone, at)
                .await?,
        ])
    }
}

pub fn parse_date(text: &str, default_timezone: &str, at: i64) -> Result<i64> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if !(2..=3).contains(&words.len()) {
        bail!("時間格式：2026-12-31 18:00 Asia/Taipei。");
    }
    let tz: chrono_tz::Tz = words.get(2).copied().unwrap_or(default_timezone).parse()?;
    let date =
        NaiveDateTime::parse_from_str(&format!("{} {}", words[0], words[1]), "%Y-%m-%d %H:%M")?;
    let date = tz
        .from_local_datetime(&date)
        .single()
        .context("此時間因日光節約不存在或重複，請選擇其他時間。")?
        .timestamp();
    if date <= at {
        bail!("請設定未來時間。");
    }
    Ok(date)
}
/// `09:00-22:00` (also `~`, `到`, `至` or a space between), optionally followed
/// by a time zone; the default is the editor's own.
pub fn parse_window(text: &str, default_timezone: &str) -> Result<Window> {
    const FORMAT: &str = "時段格式：09:00-22:00。";
    let normalized = text
        .replace(['~', '～', '－', '—', '–', '到', '至'], "-")
        .replace('：', ":");
    let mut words: Vec<&str> = normalized.split_whitespace().collect();
    let timezone = match words.last() {
        Some(last) if last.contains('/') || last.eq_ignore_ascii_case("utc") => {
            let zone = last.to_string();
            words.pop();
            zone
        }
        _ => default_timezone.to_owned(),
    };
    let joined = words.join(" ");
    let times: Vec<&str> = joined
        .split(|c: char| c == '-' || c.is_whitespace())
        .filter(|v| !v.is_empty())
        .collect();
    if times.len() != 2 {
        bail!(FORMAT);
    }
    let minute = |value: &str| -> Result<u32> {
        let (hour, minute) = value.split_once(':').context(FORMAT)?;
        let (hour, minute): (u32, u32) = (
            hour.parse().ok().context(FORMAT)?,
            minute.parse().ok().context(FORMAT)?,
        );
        if hour > 23 || minute > 59 {
            bail!(FORMAT);
        }
        Ok(hour * 60 + minute)
    };
    let window = Window {
        start: minute(times[0])?,
        end: minute(times[1])?,
        timezone: timezone
            .parse::<chrono_tz::Tz>()
            .ok()
            .context(FORMAT)?
            .name()
            .to_owned(),
    };
    window.validate()?;
    Ok(window)
}
/// `2026-10-01` (optionally with a time zone): the start of that day, or its
/// last second for an end date.
pub fn parse_day(text: &str, default_timezone: &str, end: bool) -> Result<i64> {
    const FORMAT: &str = "日期格式：2026-10-01。";
    let words: Vec<&str> = text.split_whitespace().collect();
    if !(1..=2).contains(&words.len()) {
        bail!(FORMAT);
    }
    let tz: chrono_tz::Tz = words
        .get(1)
        .copied()
        .unwrap_or(default_timezone)
        .parse()
        .ok()
        .context(FORMAT)?;
    let day = chrono::NaiveDate::parse_from_str(&words[0].replace('/', "-"), "%Y-%m-%d")
        .ok()
        .context(FORMAT)?;
    let day = if end {
        day.succ_opt().context(FORMAT)?
    } else {
        day
    };
    let midnight = day.and_hms_opt(0, 0, 0).context(FORMAT)?;
    // Midnight can be skipped by a clock change; the first valid moment counts.
    let at = tz
        .from_local_datetime(&midnight)
        .earliest()
        .or_else(|| {
            tz.from_local_datetime(&(midnight + chrono::Duration::hours(1)))
                .earliest()
        })
        .context(FORMAT)?
        .timestamp();
    Ok(if end { at - 1 } else { at })
}
pub fn parse_schedule(text: &str, default_timezone: &str, at: i64) -> Result<Schedule> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let first = words.first().copied().unwrap_or("");
    let schedule = match first {
        "每" | "every" => {
            if !(2..=3).contains(&words.len())
                || (words.len() == 3 && !matches!(words[2], "分鐘" | "分钟" | "minutes"))
            {
                bail!("格式：每 30 分鐘。");
            }
            let seconds = words[1]
                .parse::<i64>()?
                .checked_mul(60)
                .context("間隔超出範圍。")?;
            Schedule::Interval {
                seconds,
                origin: at.checked_add(seconds).context("時間超出範圍。")?,
            }
        }
        "每週" | "每周" | "weekly" => {
            if !(3..=4).contains(&words.len()) {
                bail!("格式：每週 1,3,5 09:00 Asia/Taipei。");
            }
            let days = words[1]
                .split(',')
                .map(str::parse)
                .collect::<std::result::Result<Vec<u32>, _>>()?;
            let (hour, minute) = words[2].split_once(':').context("時間格式：09:00。")?;
            Schedule::Weekly {
                hour: hour.parse()?,
                minute: minute.parse()?,
                days,
                timezone: words.get(3).copied().unwrap_or(default_timezone).into(),
            }
        }
        "單次" | "单次" | "once" => Schedule::Once {
            at: parse_date(&words[1..].join(" "), default_timezone, at)?,
        },
        _ => bail!("請使用每分鐘、每週或單次排程格式。"),
    };
    schedule.validate()?;
    Ok(schedule)
}

/// An error about one of several things entered (one line of a list):
/// `error_text` words the error itself as it would alone and names the
/// thing in front, so whoever typed the list sees which line to correct.
#[derive(Debug)]
pub struct Named {
    name: String,
    error: anyhow::Error,
}
impl Named {
    pub fn wrap(name: impl Into<String>, error: anyhow::Error) -> anyhow::Error {
        anyhow::Error::new(Self {
            name: name.into(),
            error,
        })
    }
}
impl std::fmt::Display for Named {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.name, self.error)
    }
}
impl std::error::Error for Named {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.error.as_ref())
    }
}

/// Only curated UI errors are returned to users; database and network details stay private.
pub fn error_text(error: &anyhow::Error, language: &str) -> Option<String> {
    let text = error_text_inner(error, language)?;
    // Only an untranslated (Traditional) message is converted: phrase
    // conversion would rewrite a translation's mainland words (09-29).
    Some(if text == error.to_string() {
        super::lang::localize(language, &text)
    } else {
        text
    })
}
fn error_text_inner(error: &anyhow::Error, language: &str) -> Option<String> {
    // What is wrong with one named line: nothing to show when the error
    // itself is not one for the user (a lost connection is still retried).
    if let Some(named) = error.downcast_ref::<Named>() {
        let text = error_text(&named.error, language)?;
        return Some(format!(
            "{}{}{text}",
            named.name,
            choose(language, "：", "：", ": ")
        ));
    }
    let text = error.to_string();
    let ui_error = super::ui::text(language, &format!("error.{text}"));
    if ui_error != "…" {
        return Some(ui_error);
    }
    let label = match text.as_str() {
        "內容已更新，請從列表重新開啟。"
        | "內容已被修改，請重新開啟項目後再編輯。"
        | "草稿已修改或已發布，請重新開啟項目。" => [
            "內容已被修改，請從列表重新開啟後再編輯。",
            "内容已修改，请从列表重新打开后再编辑。",
            "This item changed. Reopen it from the list before editing.",
        ],
        "這不是你的素材。" => [
            "這不是你的素材。",
            "这不是你的素材。",
            "This material belongs to another user.",
        ],
        "你沒有此群組的操作權限。" => [
            "你沒有此群組的操作權限。",
            "你没有此群组的操作权限。",
            "You do not have permission in this group.",
        ],
        "你需要刪除訊息權限，才能啟用或修改運作中的自動群管。" => [
            "你需要刪除訊息權限，才能啟用或修改運作中的自動群管。",
            "你需要删除消息权限，才能启用或修改运行中的自动群管。",
            "You need permission to delete messages before enabling or changing active automatic moderation.",
        ],
        "機器人需要刪除訊息權限，才能啟用或修改運作中的自動群管。" => [
            "機器人需要刪除訊息權限，才能啟用或修改運作中的自動群管。",
            "机器人需要删除消息权限，才能启用或修改运行中的自动群管。",
            "The bot needs permission to delete messages before enabling or changing active automatic moderation.",
        ],
        "你需要限制成員權限，才能設定自動禁言、踢出或封禁。" => [
            "你需要限制成員權限，才能設定自動禁言、踢出或封禁。",
            "你需要限制成员权限，才能设置自动禁言、踢出或封禁。",
            "You need permission to restrict members before configuring automatic muting, removal, or banning.",
        ],
        "機器人需要限制成員權限，才能設定自動禁言、踢出或封禁。" => [
            "機器人需要限制成員權限，才能設定自動禁言、踢出或封禁。",
            "机器人需要限制成员权限，才能设置自动禁言、踢出或封禁。",
            "The bot needs permission to restrict members before configuring automatic muting, removal, or banning.",
        ],
        "自動群管只能在群組啟用。" => [
            "自動群管只能在群組啟用。",
            "自动群管只能在群组启用。",
            "Automatic moderation can only be enabled in groups.",
        ],
        "自動禁言需要超級群組；請先升級群組或改用其他處置。" => [
            "自動禁言需要超級群組；請先升級群組或改用其他處置。",
            "自动禁言需要超级群组；请先升级群组或改用其他处理方式。",
            "Automatic muting requires a supergroup. Upgrade the group or choose another action.",
        ],
        "無法確認目前的群管權限，設定尚未變更。" => [
            "無法確認目前的群管權限，設定尚未變更。",
            "无法确认目前的群管权限，设置尚未变更。",
            "Current moderation permissions could not be verified. Settings were not changed.",
        ],
        "禁言時間必須介於六十秒與三百六十五天之間。" => [
            "禁言時間必須介於六十秒與三百六十五天之間。",
            "禁言时间必须介于六十秒与三百六十五天之间。",
            "Mute duration must be between 60 seconds and 365 days.",
        ],
        "請先設定關鍵字。" => [
            "請先設定關鍵字，再啟用回覆。",
            "请先设置关键词，再启用回复。",
            "Set keywords before enabling this reply.",
        ],
        "請填入訊息或媒體。" => [
            "請先設定文字或媒體。",
            "请先设置文字或媒体。",
            "Set the text or media first.",
        ],
        "公告時間已過，請設定未來時間。" | "請設定未來時間。" | "開獎時間必須晚於現在。" => {
            [
                "時間已過，請重新設定未來時間。",
                "时间已过，请重新设置未来时间。",
                "Set a time in the future.",
            ]
        }
        "此指令只限業主使用。" => [
            "此指令只限業主使用。",
            "此指令只限业主使用。",
            "This command is for the bot's owners only.",
        ],
        "這一項只有業主可以操作。" => [
            "這一項只有業主可以操作。",
            "这一项只有业主可以操作。",
            "Only the bot's owners can do this.",
        ],
        "測試關鍵字不能有空白。要測試請到群裡發「测 文字」，或回覆一則訊息發「测」。" => {
            [
                "測試關鍵字不能有空白。要測試請到群裡發「测 文字」，或回覆一則訊息發「测」。",
                "测试关键词不能有空白。要测试请到群里发「测 文字」，或回复一条消息发「测」。",
                "The test word cannot contain spaces. To test, send the word and the text in the group, or reply to a message with the word.",
            ]
        }
        "廣告內容已更新，請重新開啟 /ads。" => [
            "廣告內容剛被修改，請重新開啟 /ads 再操作。",
            "广告内容刚被修改，请重新打开 /ads 再操作。",
            "The ads just changed. Open /ads again.",
        ],
        "贊助商最多 5 則。" => [
            "贊助商最多 5 則，請先刪除一則。",
            "赞助商最多 5 则，请先删除一则。",
            "Up to 5 sponsors; delete one first.",
        ],
        "請輸入 1 分鐘至 30 天之間的時間，例如 30分、2小時、1小時30分，或直接輸入秒數。" => {
            [
                "請輸入 1 分鐘至 30 天之間的時間，例如 30分、2小時、1小時30分，或直接輸入秒數。",
                "请输入 1 分钟至 30 天之间的时间，例如 30分、2小时、1小时30分，或直接输入秒数。",
                "Enter a time between 1 minute and 30 days, e.g. 30m, 2h, 1h30m, or a number of seconds.",
            ]
        }
        "贊助商格式：文字 | https://網址。" => [
            "格式：文字 | https://網址，例如：某某交易所 | https://example.com",
            "格式：文字 | https://网址，例如：某某交易所 | https://example.com",
            "Format: text | https://link, e.g. Example Exchange | https://example.com",
        ],
        "贊助商文字需為 1 至 60 字的一行。" => [
            "贊助商文字需為 1 至 60 字的一行。",
            "赞助商文字需为 1 至 60 字的一行。",
            "The sponsor text must be one line of 1 to 60 characters.",
        ],
        "網址需以 https:// 或 tg:// 開頭，且不能有空白。" => [
            "網址需以 https:// 或 tg:// 開頭，且不能有空白。",
            "网址需以 https:// 或 tg:// 开头，且不能有空格。",
            "Links must start with https:// or tg:// and contain no spaces.",
        ],
        "設定的時段或起訖日期內沒有可發送的時間。" => [
            "設定的時段或起訖日期內沒有可發送的時間，請調整後再開啟。",
            "设置的时段或起止日期内没有可发送的时间，请调整后再开启。",
            "No send time falls within the sending hours and dates. Adjust them before switching on.",
        ],
        "結束日期不能早於開始日期。" => [
            "結束日期不能早於開始日期。",
            "结束日期不能早于开始日期。",
            "The end date cannot be before the start date.",
        ],
        "時段格式：09:00-22:00。" => [
            "時段格式：09:00-22:00（可跨午夜，例如 22:00-02:00）。",
            "时段格式：09:00-22:00（可跨午夜，例如 22:00-02:00）。",
            "Hours format: 09:00-22:00 (may cross midnight, e.g. 22:00-02:00).",
        ],
        "時段的開始與結束不能相同。" => [
            "時段的開始與結束不能相同；要全天發送請傳送 -。",
            "时段的开始与结束不能相同；要全天发送请发送 -。",
            "The hours must start and end at different times; send - for all day.",
        ],
        "日期格式：2026-10-01。" => [
            "日期格式：2026-10-01。",
            "日期格式：2026-10-01。",
            "Date format: 2026-10-01.",
        ],
        "請傳送文字；媒體請用「修改媒體」。" => [
            "請傳送文字；圖片或影片請用「修改媒體」。",
            "请发送文字；图片或视频请用「修改媒体」。",
            "Send text; use Edit media for photos or videos.",
        ],
        "請傳送圖片、影片、動圖或檔案；傳送 - 移除媒體。" => [
            "請傳送圖片、影片、動圖或檔案；傳送 - 移除媒體。",
            "请发送图片、视频、动图或文件；发送 - 移除媒体。",
            "Send a photo, video, GIF or file; send - to remove the media.",
        ],
        "機器人需要置頂訊息權限，才能開啟置頂。" => [
            "機器人需要「置頂訊息」管理權限，才能開啟置頂。",
            "机器人需要「置顶消息」管理权限，才能开启置顶。",
            "The bot needs the admin right to pin messages before pinning is turned on.",
        ],
        "公告間隔需介於一分鐘至一年。" => [
            "間隔需介於一分鐘至一年。",
            "间隔需介于一分钟至一年。",
            "The interval must be between one minute and one year.",
        ],
        "此時間因日光節約不存在或重複，請選擇其他時間。" => [
            "此時間因日光節約不存在或重複，請選擇其他時間。",
            "此时间因夏令时不存在或重复，请选择其他时间。",
            "This local time is missing or ambiguous due to daylight saving. Choose another time.",
        ],
        "數字超出範圍。" | "抽獎設定超出範圍。" | "抽獎文字或獎品數量超出範圍。" => {
            [
                "設定超出允許範圍，請檢查欄位說明。",
                "设置超出允许范围，请检查字段说明。",
                "The value is outside the allowed range. Check the field instructions.",
            ]
        }
        "此項目不能再修改。" | "此項目不能修改。" => [
            "此項目已發布或封存，無法修改。",
            "此项目已发布或归档，无法修改。",
            "Published or archived items cannot be edited.",
        ],
        "報到抽獎需要群組及關鍵字。" => [
            "請先設定報到群組及關鍵字。",
            "请先设置报到群组和关键词。",
            "Set the check-in group and keyword first.",
        ],
        "名稱需介於 1 至 100 字。" => [
            "名稱需介於 1 至 100 字。",
            "名称需介于 1 至 100 字。",
            "Names must contain 1 to 100 characters.",
        ],
        "最多 50 個關鍵字，每個最多 100 字。" | "素材關鍵字超出範圍。" => [
            "最多 50 個關鍵字，每個最多 100 字。",
            "最多 50 个关键词，每个最多 100 字。",
            "Use up to 50 keywords, each at most 100 characters.",
        ],
        "訊息長度超出平台限制。" | "替換名稱後訊息超出平台長度限制。" => {
            [
                "訊息太長，請縮短文字後重試。",
                "消息太长，请缩短文字后重试。",
                "The message is too long. Shorten it and try again.",
            ]
        }
        _ if error.downcast_ref::<std::num::ParseIntError>().is_some() => {
            ["請輸入整數。", "请输入整数。", "Enter a whole number."]
        }
        // A message written in Chinese is meant for the user (platform and
        // database errors are in English): shown rather than dropped, even
        // before it has its three-language entry in the UI table.
        _ if text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) => return Some(text),
        _ => return None,
    };
    Some(tr(language, label).into())
}
