//! Screenshot-faithful management pages (A8 換皮). A page is a title line, one
//! sentence of purpose, the current values as text (tree glyphs for sub-items),
//! then rows of label + option cells with ✅ on the selected value, preset value
//! rows, ❌/✅ checklists and iconised actions, ending with « 返回. Values come
//! from the existing settings modules; one page may show fields of several
//! modules (anti-spam also hosts cleanup, link blocking and reply moderation).
//! Fields the reference bot does not show live on each page's 「更多」 sub-page.
use super::{emoji, lang, settings, ui};
use crate::{
    db::Database,
    model::{Effect, Scope},
};
use anyhow::Result;
use chrono::Offset;
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Display};

const ON: &str = "✅";
const OFF: &str = "❌";
/// The rules a group's 白名單 may pass its members by (`standing::Rule`):
/// each one's field of the cleanup settings, and its name on the page.
const WHITELIST_RULES: [(&str, &str, &str, &str); 8] = [
    (
        "exempt_cleanup",
        "媒體與連結清理",
        "媒体与链接清理",
        "Media and link cleanup",
    ),
    (
        "exempt_reactions",
        "表情回應上限",
        "表情回应上限",
        "Reaction limit",
    ),
    (
        "exempt_closed",
        "關群時發言",
        "关群时发言",
        "Posting while closed",
    ),
    ("exempt_words", "違禁詞", "违禁词", "Banned words"),
    (
        "exempt_spam",
        "刷屏與垃圾訊息",
        "刷屏与垃圾消息",
        "Flooding and spam",
    ),
    ("exempt_speak", "發言檢查", "发言检查", "Speak checks"),
    ("exempt_nsfw", "色情檢測", "色情检测", "NSFW check"),
    ("exempt_ai", "AI 審核", "AI 审核", "AI review"),
];

/// Render the page for `key` (a settings module or one of the composite pages
/// `keywords`, `lottery`, `more`); `None` when `key` has no bespoke page and the
/// generic field list applies.
pub async fn render(
    db: &Database,
    scope: &Scope,
    key: &str,
    sub: Option<&str>,
    destination: i64,
    language: &str,
) -> Result<Option<Effect>> {
    render_with(db, scope, key, sub, destination, language, BTreeMap::new()).await
}
/// `render` with some modules' values supplied instead of read from storage: a
/// previewed change is drawn before it is stored.
pub async fn render_with(
    db: &Database,
    scope: &Scope,
    key: &str,
    sub: Option<&str>,
    destination: i64,
    language: &str,
    values: BTreeMap<&'static str, Value>,
) -> Result<Option<Effect>> {
    let mut page = Page {
        db,
        scope,
        key,
        sub,
        language,
        destination,
        values,
    };
    Ok(Some(match key {
        "welcome" => page.welcome().await?,
        "verification" => page.verification().await?,
        "spam" => page.spam().await?,
        "words" => page.words().await?,
        "keywords" | "kwreply" => page.keywords().await?,
        "speak" => page.speak().await?,
        "night" => page.night().await?,
        "toggle" => page.toggle().await?,
        "points" => page.points().await?,
        "lottery" => page.lottery().await?,
        "card" => page.card().await?,
        "delete" => page.delete().await?,
        // 入群審核 went into 入群驗證 on 09-30: an older button opens its
        // conditions there.
        "joinreview" => {
            page.key = "verification";
            page.sub = Some("more");
            page.verification().await?
        }
        // 表情回應上限 (10-04) lives on the anti-spam page.
        "reactlimit" => {
            page.key = "spam";
            page.sub = Some("react");
            page.spam().await?
        }
        "quickleave" => page.quickleave().await?,
        "floodgate" => page.floodgate().await?,
        "memberwatch" => page.memberwatch().await?,
        "invite" => page.invite().await?,
        "stats" => page.stats().await?,
        "ai" => page.ai().await?,
        "aichat" => page.aichat().await?,
        "nsfw" => page.nsfw().await?,
        "query" => page.query().await?,
        "postbatch" => page.postbatch().await?,
        "more" => page.more_page().await?,
        "access" => page.access().await?,
        _ => return Ok(None),
    }))
}

struct Page<'a> {
    db: &'a Database,
    scope: &'a Scope,
    key: &'a str,
    sub: Option<&'a str>,
    language: &'a str,
    destination: i64,
    values: BTreeMap<&'static str, Value>,
}

impl Page<'_> {
    fn t(&self, tw: &'static str, cn: &'static str, en: &'static str) -> &'static str {
        lang::choose(self.language, tw, cn, en)
    }
    async fn load(&mut self, modules: &[&'static str]) -> Result<()> {
        for module in modules {
            if !self.values.contains_key(module) {
                let value = settings::current(self.db, self.scope, module).await?;
                self.values.insert(module, value);
            }
        }
        Ok(())
    }
    fn v(&self, module: &str, field: &str) -> &Value {
        self.values
            .get(module)
            .map(|v| &v[field])
            .unwrap_or(&Value::Null)
    }
    fn flag(&self, module: &str, field: &str) -> bool {
        self.v(module, field) == true
    }
    fn int(&self, module: &str, field: &str) -> i64 {
        self.v(module, field).as_i64().unwrap_or(0)
    }
    fn string(&self, module: &str, field: &str) -> String {
        self.v(module, field).as_str().unwrap_or("").to_owned()
    }
    /// Where a click on `module`'s field returns: this page's sub-page, or, for
    /// a field hosted on another module's page, `@page[/sub]` (see
    /// `settings::page_target`).
    fn suffix(&self, module: &str) -> String {
        if module == self.key {
            self.sub.map(|s| format!(":{s}")).unwrap_or_default()
        } else {
            match self.sub {
                Some(sub) => format!(":@{}/{sub}", self.key),
                None => format!(":@{}", self.key),
            }
        }
    }
    fn cb_f(&self, module: &str, field: &str) -> String {
        format!(
            "f:{}:{module}:{field}{}",
            self.scope.chat,
            self.suffix(module)
        )
    }
    fn cb_s(&self, module: &str, field: &str, value: &str) -> String {
        format!(
            "s:{}:{module}:{field}:{value}{}",
            self.scope.chat,
            self.suffix(module)
        )
    }
    fn cb_p(&self, module: &str, field: &str, value: impl Display) -> String {
        format!(
            "p:{}:{module}:{field}:{value}{}",
            self.scope.chat,
            self.suffix(module)
        )
    }
    fn cb_m(&self, sub: Option<&str>) -> String {
        match sub {
            Some(sub) => format!("m:{}:{}:{sub}", self.scope.chat, self.key),
            None => format!("m:{}:{}", self.scope.chat, self.key),
        }
    }
    fn on_off(&self, on: bool) -> String {
        format!(
            "{} {}",
            if on { ON } else { OFF },
            if on {
                self.t("開啟", "开启", "On")
            } else {
                self.t("關閉", "关闭", "Off")
            }
        )
    }
    fn yes_no(on: bool) -> &'static str {
        if on { ON } else { OFF }
    }
    /// A label cell: looks like the reference bot's leading cell, does nothing.
    fn label(&self, text: &str) -> Value {
        ui::button(format!("{text}:"), "noop")
    }
    fn opt(&self, text: &str, selected: bool, callback: String) -> Value {
        ui::button(
            if selected {
                format!("{ON} {text}")
            } else {
                text.to_owned()
            },
            callback,
        )
    }
    /// `label: | 開啟 | 關閉` for a boolean field.
    fn switch(&self, label: &str, module: &str, field: &str) -> Vec<Value> {
        let on = self.flag(module, field);
        vec![
            self.label(label),
            self.opt(
                self.t("開啟", "开启", "On"),
                on,
                self.cb_s(module, field, "true"),
            ),
            self.opt(
                self.t("關閉", "关闭", "Off"),
                !on,
                self.cb_s(module, field, "false"),
            ),
        ]
    }
    /// A boolean field shown as two named outcomes: `label: | off_label | on_label`.
    fn bool_choice(
        &self,
        label: &str,
        module: &str,
        field: &str,
        off_label: &str,
        on_label: &str,
    ) -> Vec<Value> {
        let on = self.flag(module, field);
        vec![
            self.label(label),
            self.opt(off_label, !on, self.cb_s(module, field, "false")),
            self.opt(on_label, on, self.cb_s(module, field, "true")),
        ]
    }
    /// One row of choice options (optionally led by a label cell).
    fn choice(
        &self,
        label: Option<&str>,
        module: &str,
        field: &str,
        options: &[(&str, &str)],
    ) -> Vec<Value> {
        let current = self.string(module, field);
        let mut row = vec![];
        if let Some(label) = label {
            row.push(self.label(label));
        }
        for (value, text) in options {
            row.push(self.opt(text, current == *value, self.cb_s(module, field, value)));
        }
        row
    }
    /// One row of preset values for an integer field (optionally led by a label).
    fn presets(
        &self,
        label: Option<&str>,
        module: &str,
        field: &str,
        options: &[(i64, &str)],
    ) -> Vec<Value> {
        let current = self.int(module, field);
        let mut row = vec![];
        if let Some(label) = label {
            row.push(self.label(label));
        }
        for (value, text) in options {
            row.push(self.opt(text, current == *value, self.cb_p(module, field, value)));
        }
        row
    }
    /// A checklist item: ❌/✅ in front of the label, click toggles.
    fn check(&self, label: &str, module: &str, field: &str) -> Value {
        ui::button(
            format!("{} {label}", Self::yes_no(self.flag(module, field))),
            self.cb_f(module, field),
        )
    }
    /// An action button; its glyph becomes the matching premium emoji where
    /// there is one (09-29, `emoji::GLYPHS`).
    fn act(icon: &str, label: &str, callback: impl Into<String>) -> Value {
        emoji::glyph_button(icon, label, callback)
    }
    /// The group's check-in word, in the reader's script: the group's own
    /// word, so only its characters change (as it is matched, `lang::fold`).
    fn checkin_word(&self) -> String {
        let word = self.string("points", "checkin_keyword");
        lang::escape_html(&if self.language == "zh-CN" {
            lang::fold(&word)
        } else {
            word
        })
    }
    /// ` 或"alias"` after the built-in query word, when the group set one.
    fn alias(&self, field: &str) -> String {
        match self.string("points", field) {
            alias if alias.is_empty() => String::new(),
            alias => format!(
                "{}\"{}\"",
                self.t("或", "或", " or "),
                lang::escape_html(&alias)
            ),
        }
    }
    /// A points limit where 0 means none.
    fn limit(&self, field: &str, unit: &str) -> String {
        match self.int("points", field) {
            0 => self.t("無限制", "无限制", "none").to_owned(),
            n => format!("{n} {unit}").trim_end().to_owned(),
        }
    }
    fn more(&self) -> Value {
        Self::act("⋯", self.t("更多", "更多", "More"), self.cb_m(Some("more")))
    }
    fn back_button(&self) -> Value {
        ui::button(
            self.t("« 返回", "« 返回", "« Back"),
            if self.sub.is_some() {
                self.cb_m(None)
            } else {
                format!("manage:{}", self.scope.chat)
            },
        )
    }
    fn back(&self) -> Vec<Value> {
        vec![self.back_button()]
    }
    fn header(&self, icon: &str, title: &str, desc: Option<&str>, lines: &[String]) -> String {
        let glyph = emoji::text(icon);
        let mut text = format!(
            "{}<b>{}</b>",
            if glyph.is_empty() {
                format!("{icon} ")
            } else {
                format!("{glyph} ")
            },
            lang::escape_html(title)
        );
        if let Some(desc) = desc {
            text.push_str("\n\n");
            text.push_str(&lang::escape_html(desc));
        }
        if !lines.is_empty() {
            text.push_str("\n\n");
            text.push_str(&lines.join("\n"));
        }
        text
    }
    fn menu(&self, text: String, rows: Vec<Vec<Value>>) -> Effect {
        ui::menu(self.destination, text, rows)
    }
    async fn title(&self) -> Result<String> {
        let title: Option<String> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT title FROM chats WHERE tenant=? AND chat_id=?"),
        )
        .bind(&self.scope.tenant)
        .bind(self.scope.chat)
        .fetch_optional(&self.db.pool)
        .await?;
        Ok(title
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| ui::text(self.language, "untitled")))
    }
    fn minutes(&self, seconds: i64) -> String {
        if seconds <= 0 {
            self.t("否", "否", "No").to_owned()
        } else if seconds % 86400 == 0 {
            // Whole days (a 365-day mute is not 525600 minutes).
            format!("{} {}", seconds / 86400, self.t("天", "天", "d"))
        } else if seconds % 60 == 0 {
            format!("{} {}", seconds / 60, self.t("分鐘", "分钟", "min"))
        } else {
            format!("{seconds} {}", self.t("秒", "秒", "s"))
        }
    }
    /// A duration to the second: 「1 分 30 秒」, 「2 小時」, 「45 秒」.
    fn duration(&self, seconds: i64) -> String {
        if seconds <= 0 {
            return self.t("否", "否", "No").to_owned();
        }
        let (h, m, s) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
        let mut parts = vec![];
        if h > 0 {
            parts.push(format!("{h} {}", self.t("小時", "小时", "h")));
        }
        if m > 0 {
            parts.push(format!("{m} {}", self.t("分", "分", "m")));
        }
        if s > 0 {
            parts.push(format!("{s} {}", self.t("秒", "秒", "s")));
        }
        parts.join(" ")
    }
    fn penalty_name(&self, value: &str) -> &'static str {
        match value {
            "warn" => self.t("警告", "警告", "Warn"),
            "delete" => self.t("僅刪除", "仅删除", "Delete only"),
            "mute" => self.t("禁言", "禁言", "Mute"),
            "kick" => self.t("踢出", "踢出", "Kick"),
            "ban" => self.t("踢出＋封禁", "踢出＋封禁", "Kick and ban"),
            _ => "—",
        }
    }
    /// `警告3次後禁言 60 分鐘`, `禁言 10 分鐘`, `僅刪除`: a module's penalty.
    fn penalty_summary(&self, module: &str) -> String {
        let action = |penalty: &str| -> String {
            if penalty == "mute" {
                format!(
                    "{} {}",
                    self.penalty_name("mute"),
                    self.minutes(self.int(module, "mute_seconds"))
                )
            } else {
                self.penalty_name(penalty).to_owned()
            }
        };
        let penalty = self.string(module, "penalty");
        if penalty == "warn" {
            format!(
                "{}{}{}{}",
                self.t("警告", "警告", "Warn "),
                self.int(module, "warn_limit"),
                self.t("次後", "次后", " times, then "),
                action(&self.string(module, "warn_action"))
            )
        } else {
            action(&penalty)
        }
    }
    fn penalty_line(&self, module: &str) -> String {
        let label = if module == "words" {
            self.t("處罰", "处罚", "Penalty")
        } else {
            self.t("懲罰", "惩罚", "Penalty")
        };
        format!("{label}: {}", self.penalty_summary(module))
    }
    /// The reference bot's penalty page: how to punish, how many warnings,
    /// what happens after the last warning, and the mute length.
    fn penalty_rows(&self, module: &str) -> Vec<Vec<Value>> {
        self.penalty_rows_with(module, true)
    }
    /// `penalty_rows`, with 僅刪除 among the choices or without it: a rule
    /// about something that is no message of the member's has nothing to
    /// remove (表情回應上限, 10-04).
    fn penalty_rows_with(&self, module: &str, removal: bool) -> Vec<Vec<Value>> {
        let limit = self.int(module, "warn_limit");
        let named = |value: &'static str| (value, self.penalty_name(value));
        let choices: [&[(&str, &str)]; 2] = if removal {
            [
                &[named("warn"), named("mute"), named("kick")],
                &[named("ban"), named("delete")],
            ]
        } else {
            [
                &[named("warn"), named("mute")],
                &[named("kick"), named("ban")],
            ]
        };
        vec![
            self.choice(None, module, "penalty", choices[0]),
            self.choice(None, module, "penalty", choices[1]),
            vec![self.heading(self.t("警告次數", "警告次数", "Warnings"))],
            self.presets(
                None,
                module,
                "warn_limit",
                &[(1, "1"), (2, "2"), (3, "3"), (4, "4"), (5, "5")],
            ),
            vec![self.heading(&format!(
                "{}{limit}{}⬇",
                self.t("警告", "警告", "After "),
                self.t("次後", "次后", " warnings ")
            ))],
            self.choice(
                None,
                module,
                "warn_action",
                &[
                    ("mute", self.penalty_name("mute")),
                    ("kick", self.penalty_name("kick")),
                    ("ban", self.penalty_name("ban")),
                ],
            ),
            vec![Self::act(
                "🔇",
                self.t("設定禁言時長", "设置禁言时长", "Mute length"),
                self.cb_f(module, "mute_seconds"),
            )],
        ]
    }
    /// Seconds as the reference bot shows them: 否, 30秒, 1分鐘.
    /// The cleanup's delay: at once, or to the second.
    fn cleanup_delay(&self) -> String {
        match self.int("cleanup", "after") {
            0 => self.t("立刻", "立刻", "at once").to_owned(),
            after => self.duration(after),
        }
    }
    fn seconds_label(&self, seconds: i64) -> String {
        if seconds <= 0 {
            self.t("否", "否", "No").to_owned()
        } else if seconds < 60 || seconds % 60 != 0 {
            format!("{seconds}{}", self.t("秒", "秒", "s"))
        } else {
            format!("{}{}", seconds / 60, self.t("分鐘", "分钟", "min"))
        }
    }
    /// How long warning and reminder notices stay (刪除提醒).
    fn notice_page(&self, module: &str, title: &str) -> Result<Effect> {
        let current = self.seconds_label(self.int(module, "notice_after"));
        let text = self.header(
            module,
            self.t("刪除提醒", "删除提醒", "Delete notices"),
            Some(self.t(
                "警告與提醒訊息在群裡保留多久後自動刪除。",
                "警告与提醒消息在群里保留多久后自动删除。",
                "How long warning notices stay in the group before they are deleted.",
            )),
            &[format!(
                "{title} · {}: {current}",
                self.t("目前", "目前", "Now")
            )],
        );
        let rows = vec![
            self.presets(
                None,
                module,
                "notice_after",
                &[
                    (0, self.t("否", "否", "No")),
                    (10, self.t("10秒", "10秒", "10 s")),
                    (30, self.t("30秒", "30秒", "30 s")),
                ],
            ),
            self.presets(
                None,
                module,
                "notice_after",
                &[
                    (60, self.t("1分鐘", "1分钟", "1 min")),
                    (300, self.t("5分鐘", "5分钟", "5 min")),
                ],
            ),
            self.back_for(module),
        ];
        Ok(self.menu(text, rows))
    }
    /// A full-width caption row (does nothing when pressed).
    fn heading(&self, text: &str) -> Value {
        ui::button(text, "noop")
    }
    /// The reference bot's back key: ⏮ on the anti-spam and banned-word pages.
    fn back_for(&self, module: &str) -> Vec<Value> {
        if matches!(module, "spam" | "words") {
            let mut key = self.back_button();
            key["text"] = Value::String(self.t("⏮ 返回", "⏮ 返回", "⏮ Back").to_owned());
            vec![key]
        } else {
            self.back()
        }
    }
    fn state_line(&self, label: &str, on: bool) -> String {
        format!("{}: {}", lang::escape_html(label), self.on_off(on))
    }

    // ---- pages -------------------------------------------------------------

    async fn welcome(&mut self) -> Result<Effect> {
        self.load(&["welcome"]).await?;
        let content = self.v("welcome", "content").clone();
        let has_media = content["file_id"].as_str().is_some_and(|f| !f.is_empty());
        let has_buttons = content["buttons"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|r| r.as_array().is_some_and(|b| !b.is_empty()))
        });
        let has_text = content["text"]
            .as_str()
            .is_some_and(|t| !t.trim().is_empty());
        let after = self.int("welcome", "delete_after");
        let mut deletion = vec![];
        if after > 0 {
            deletion.push(self.minutes(after));
        }
        if self.flag("welcome", "delete_previous") {
            deletion.push(
                self.t("刪除上一條", "删除上一条", "delete previous")
                    .to_owned(),
            );
        }
        if deletion.is_empty() {
            deletion.push(self.t("否", "否", "No").to_owned());
        }
        let lines = vec![
            self.state_line(
                self.t("狀態", "状态", "Status"),
                self.flag("welcome", "enabled"),
            ),
            String::new(),
            format!(
                "{}: {}",
                self.t("刪除時間 (分鐘)", "删除时间 (分钟)", "Delete after (min)"),
                deletion.join("、")
            ),
            // 10-03: the welcome opens with the newcomer's @.
            format!(
                "{}: {}",
                self.t("@ 新成員", "@ 新成员", "@ newcomer"),
                Self::yes_no(self.flag("welcome", "mention"))
            ),
            String::new(),
            format!("{}:", self.t("自訂內容", "自定义内容", "Custom content")),
            format!(
                "├ 📷 {}: {}",
                self.t("媒體", "媒体", "Media"),
                Self::yes_no(has_media)
            ),
            format!(
                "├ 🔗 {}: {}",
                self.t("按鈕", "按钮", "Buttons"),
                Self::yes_no(has_buttons)
            ),
            format!(
                "└ ✏️ {}: {}",
                self.t("文字", "文字", "Text"),
                Self::yes_no(has_text)
            ),
        ];
        let text = self.header(
            "welcome",
            self.t("入群歡迎", "入群欢迎", "Welcome"),
            None,
            &lines,
        );
        let rows = vec![
            self.switch(self.t("狀態", "状态", "Status"), "welcome", "enabled"),
            vec![ui::button(
                format!(
                    "{}✨",
                    self.t("刪除時間 (分鐘)", "删除时间 (分钟)", "Delete after (min)")
                ),
                self.cb_f("welcome", "delete_after"),
            )],
            self.presets(
                None,
                "welcome",
                "delete_after",
                &[
                    (0, self.t("否", "否", "No")),
                    (60, "1"),
                    (300, "5"),
                    (600, "10"),
                ],
            ),
            vec![self.check(
                self.t("刪除上一條", "删除上一条", "Delete previous"),
                "welcome",
                "delete_previous",
            )],
            vec![self.check(
                self.t("@ 新成員", "@ 新成员", "@ newcomer"),
                "welcome",
                "mention",
            )],
            vec![Self::act(
                "👁",
                self.t("預覽", "预览", "Preview"),
                format!("preview:{}:welcome", self.scope.chat),
            )],
            // Each on its own (10-03): the text's key leaves the media as it
            // is, and the media's the text.
            vec![
                Self::act(
                    "✏️",
                    self.t("編輯文字", "编辑文字", "Edit text"),
                    self.cb_f("welcome", "text"),
                ),
                Self::act(
                    "📷",
                    self.t("編輯媒體", "编辑媒体", "Edit media"),
                    self.cb_f("welcome", "media"),
                ),
            ],
            vec![Self::act(
                "🔗",
                self.t("編輯按鈕", "编辑按钮", "Edit buttons"),
                self.cb_f("welcome", "buttons"),
            )],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }

    async fn verification(&mut self) -> Result<Effect> {
        self.load(&["verification"]).await?;
        if self.sub == Some("more") {
            // 09-30: 入群審核 went into this page (the 业主「把入群审核的几个介入
            // 入群验证里吧」). Its four conditions were these checks, now named
            // both ways; what becomes of a request meeting none is its
            // 「不满足时」.
            let checked = |f: &str| self.flag("verification", f);
            let fallback = self.string("verification", "request_fallback");
            let conditions = [
                "auto_premium",
                "auto_four_char",
                "auto_phone_888",
                "auto_phone_888_four",
                "auto_nft_name",
                "auto_nft_gift",
            ];
            let looked_up = checked("auto_pass") && conditions[2..].iter().any(|f| checked(f));
            let mut lines = vec![format!(
                "{}: {}",
                self.t(
                    "入群申請不滿足條件時",
                    "入群申请不满足条件时",
                    "Join requests meeting none"
                ),
                match fallback.as_str() {
                    "keep" => self.t(
                        "留在申請列表等管理員，不拒絕",
                        "留在申请列表等管理员，不拒绝",
                        "left in the request list for the admins",
                    ),
                    "decline" => self.t("直接拒絕", "直接拒绝", "declined"),
                    _ => self.t(
                        "私聊出題驗證，答對才批准",
                        "私聊出题验证，答对才批准",
                        "challenged in private, approved once answered",
                    ),
                }
            )];
            if fallback != "challenge"
                && !(checked("auto_pass") && conditions.iter().any(|f| checked(f)))
            {
                lines.push(format!(
                    "⚠️ {}",
                    if fallback == "decline" {
                        self.t(
                            "條件自動放行沒開或沒勾任何條件：入群申請會全部被拒絕",
                            "条件自动放行没开或没勾任何条件：入群申请会全部被拒绝",
                            "No condition is on: every join request is declined",
                        )
                    } else {
                        self.t(
                            "條件自動放行沒開或沒勾任何條件：入群申請會全部留給管理員",
                            "条件自动放行没开或没勾任何条件：入群申请会全部留给管理员",
                            "No condition is on: every join request is left to the admins",
                        )
                    }
                ));
            }
            if looked_up && crate::config::optional("IDENTITY_API_BASE").is_none() {
                lines.push(format!(
                    "⚠️ {}",
                    self.t(
                        "+888、Hold、Pepe 要靠外部身分服務查詢，目前未設定，這幾項不會放行任何人",
                        "+888、Hold、Pepe 要靠外部身份服务查询，目前未设置，这几项不会放行任何人",
                        "+888, Hold and Pepe need the identity service, which is not set up",
                    )
                ));
            }
            lines.push(String::new());
            lines.push(format!(
                "ℹ️ {}",
                self.t(
                    "入群申請要在群組設定開啟「加入需要管理員批准」（或用需要批准的邀請連結），機器人才收得到；申請人還沒進群，+888、Hold、Pepe 要他有 @用戶名才查得到。",
                    "入群申请要在群组设置开启「加入需要管理员批准」（或用需要批准的邀请链接），机器人才收得到；申请人还没进群，+888、Hold、Pepe 要他有 @用户名才查得到。",
                    "Join requests arrive once join approval is on in the group settings (or with an approval invite link); an applicant is not in the group yet, so +888, Hold and Pepe need their @username.",
                )
            ));
            let text = self.header(
                "verification",
                self.t("入群驗證 · 更多", "入群验证 · 更多", "Verification · More"),
                Some(self.t(
                    "符合條件的新成員自動放行，入群申請直接批准；+888、收藏帳號（Hold）與收藏禮物（Pepe）靠查號服務，新成員沒有 @用戶名也能用編號查。查號服務未能確認時，當作不滿足條件。",
                    "符合条件的新成员自动放行，入群申请直接批准；+888、收藏账号（Hold）与收藏礼物（Pepe）靠查号服务，新成员没有 @用户名也能用编号查。查号服务未能确认时，当作不满足条件。",
                    "Members meeting a condition pass, and such join requests are approved; +888 numbers and collectibles (Hold, Pepe) are looked up by the identity service, by user ID when a member has no @username. When it cannot confirm, the condition counts as unmet.",
                )),
                &lines,
            );
            let items: [(&str, &'static str); 7] = [
                (
                    "auto_pass",
                    self.t("條件自動放行", "条件自动放行", "Auto-pass on conditions"),
                ),
                (
                    "auto_premium",
                    self.t("會員自動放行", "会员自动放行", "Premium passes"),
                ),
                (
                    "auto_four_char",
                    self.t(
                        "四字帳號（四字用戶名）自動放行",
                        "四字账号（四字用户名）自动放行",
                        "4-char username passes",
                    ),
                ),
                (
                    "auto_phone_888",
                    self.t(
                        "特殊電話號碼（+888）自動放行",
                        "特殊电话号码（+888）自动放行",
                        "+888 number passes",
                    ),
                ),
                (
                    "auto_phone_888_four",
                    self.t(
                        "四碼特殊電話號碼自動放行",
                        "四码特殊电话号码自动放行",
                        "4-digit +888 passes",
                    ),
                ),
                (
                    "auto_nft_name",
                    self.t(
                        "收藏帳號（Hold 認證）自動放行",
                        "收藏账号（Hold 认证）自动放行",
                        "Collectible username (Hold) passes",
                    ),
                ),
                (
                    "auto_nft_gift",
                    self.t(
                        "收藏禮物（Pepe）自動放行",
                        "收藏礼物（Pepe）自动放行",
                        "Collectible gift (Pepe) passes",
                    ),
                ),
            ];
            let mut rows: Vec<Vec<Value>> = items
                .iter()
                .map(|(field, label)| vec![self.check(label, "verification", field)])
                .collect();
            rows.push(vec![self.heading(self.t(
                "入群申請不滿足條件時",
                "入群申请不满足条件时",
                "Join requests meeting none",
            ))]);
            rows.push(vec![
                self.opt(
                    self.t("出題驗證", "出题验证", "Challenge"),
                    fallback == "challenge",
                    self.cb_s("verification", "request_fallback", "challenge"),
                ),
                self.opt(
                    self.t("留給管理員", "留给管理员", "Leave to admins"),
                    fallback == "keep",
                    self.cb_s("verification", "request_fallback", "keep"),
                ),
                self.opt(
                    self.t("直接拒絕", "直接拒绝", "Decline"),
                    fallback == "decline",
                    self.cb_s("verification", "request_fallback", "decline"),
                ),
            ]);
            rows.push(vec![self.check(
                self.t(
                    "拒絕共享黑名單入群",
                    "拒绝共享黑名单入群",
                    "Reject shared blacklist",
                ),
                "verification",
                "block_blacklist",
            )]);
            // 10-03 業主: 手動解除者免驗證.
            rows.push(vec![self.check(
                self.t(
                    "管理員手動解除者免驗證",
                    "管理员手动解除者免验证",
                    "No challenge once released by an admin",
                ),
                "verification",
                "manual_release",
            )]);
            rows.push(vec![self.check(
                self.t(
                    "管理員拉進群的人免驗證",
                    "管理员拉进群的人免验证",
                    "No challenge for whom an admin adds",
                ),
                "verification",
                "admin_added",
            )]);
            rows.push(vec![self.check(
                self.t(
                    "管理員批准入群的人免驗證",
                    "管理员批准入群的人免验证",
                    "No challenge for whom an admin approves",
                ),
                "verification",
                "admin_approved",
            )]);
            rows.push(vec![self.check(
                self.t(
                    "逾時封禁（否則踢出）",
                    "超时封禁（否则踢出）",
                    "Ban on timeout (else kick)",
                ),
                "verification",
                "timeout_ban",
            )]);
            rows.push(self.back());
            return Ok(self.menu(text, rows));
        }
        let timeout = self.int("verification", "timeout_seconds");
        // The default 2 minutes is no preset, and nobody's custom time
        // either (整體審查 09-29: it showed ticked as 「自定义（2 分钟）」).
        let default_timeout =
            timeout == crate::moderation::auth::Settings::default().timeout_seconds;
        // Every mode is answered where the group chose (a new group's is the
        // private chat, 09-29) but 智慧 and WebApp, always in private; a
        // code typed in private (驗證碼, 語音) is picked among four buttons
        // in the group.
        let mode = self.string("verification", "mode");
        let locked = crate::moderation::auth::PRIVATE_ONLY.contains(&mode.as_str());
        let private = locked || self.string("verification", "place") != "group";
        let picked = crate::moderation::auth::Mode::from_key(&mode)
            .is_some_and(crate::moderation::auth::Mode::typed);
        // WebApp needs the deployment's public page (步驟 9), 智慧 the
        // owners' AI service (步驟 13).
        let webapp = crate::clonerun::webapp_available(&self.scope.tenant);
        let smart = crate::moderation::ai::service_config(self.db, &self.scope.tenant)
            .await?
            .0
            .ready();
        let mut lines = vec![
            self.state_line(
                self.t("狀態", "状态", "Status"),
                self.flag("verification", "enabled"),
            ),
            format!(
                "{}: {}{}",
                self.t("模式", "模式", "Mode"),
                self.mode_name(&mode),
                if private {
                    self.t("（私聊作答）", "（私聊作答）", " (answered in private)")
                } else if picked {
                    self.t(
                        "（群內選按鈕）",
                        "（群内选按钮）",
                        " (picked with buttons in the group)",
                    )
                } else {
                    self.t("（群內作答）", "（群内作答）", " (answered in the group)")
                }
            ),
        ];
        // Chosen before the page or the AI went away (or copied in by
        // 导入配置): newcomers get a sum meanwhile (`auth::plan`).
        if mode == "smart" && !smart {
            lines.push(format!(
                "⚠️ {}",
                self.t(
                    "智慧模式需要業主在 /ai 開啟 AI，目前改用數學題。",
                    "智慧模式需要业主在 /ai 开启 AI，目前改用数学题。",
                    "Smart needs the owners to switch AI on with /ai; newcomers get a sum meanwhile.",
                )
            ));
        }
        if mode == "webapp" && !webapp {
            lines.push(format!(
                "⚠️ {}",
                self.t(
                    "WebApp 模式需要部署者設定公開網址，目前改用數學題。",
                    "WebApp 模式需要部署者设置公开网址，目前改用数学题。",
                    "WebApp needs the operator to set up its public address; newcomers get a sum meanwhile.",
                )
            ));
        }
        lines.extend([
            format!(
                "{}: {}{}",
                self.t("驗證時間", "验证时间", "Time limit"),
                crate::moderation::auth::span(self.language, timeout),
                if default_timeout {
                    self.t("（預設）", "（默认）", " (default)")
                } else {
                    ""
                }
            ),
            format!(
                "{}: {}",
                self.t("逾時處理", "超时处理", "On timeout"),
                if self.flag("verification", "timeout_ban") {
                    self.t("封禁", "封禁", "Ban")
                } else {
                    self.t("踢出", "踢出", "Kick")
                }
            ),
        ]);
        let text = self.header(
            "verification",
            self.t("入群驗證", "入群验证", "Join verification"),
            Some(self.t(
                "啟用後，新用戶需要完成驗證，才能發送訊息。驗證位置選「私聊」時，群裡只發一則帶按鈕的短提示，通過或逾時就刪除，新用戶到私聊作答；選「群內」時題目直接發在群裡（驗證碼、語音改成看圖或聽語音選 4 個按鈕）。入群申請一律在私聊出題。智慧與 WebApp 一律私聊作答：智慧從題庫出常識題，回答對不上標準答案時由 AI 判斷，業主在 /ai 開啟 AI 後才能選；WebApp 打開頁面按住按鈕，部署者設定公開網址後才能選。",
                "启用后，新用户需要完成验证，才能发送消息。验证位置选「私聊」时，群里只发一条带按钮的短提示，通过或超时就删除，新用户到私聊作答；选「群内」时题目直接发在群里（验证码、语音改成看图或听语音选 4 个按钮）。入群申请一律在私聊出题。智慧与 WebApp 一律私聊作答：智慧从题库出常识题，回答对不上标准答案时由 AI 判断，业主在 /ai 开启 AI 后才能选；WebApp 打开页面按住按钮，部署者设置公开网址后才能选。",
                "New members must pass a challenge before they can post. Answered in private, the group gets only a short notice with a button, removed once passed or timed out, and the member answers in the private chat; in the group, the question is posted there (a captcha or voice challenge becomes four answers to pick from). Join requests are always asked in private. Smart and WebApp are always answered in private: Smart asks a common-knowledge question and has the AI judge answers that differ from the expected ones, and can be chosen once the owners switch AI on with /ai; WebApp opens a page where the member holds a button, and can be chosen once the operator sets up its public address.",
            )),
            &lines,
        );
        // NuoMi's order (A8): 按钮｜数学题｜验证码｜语音, then 智慧｜WebApp.
        let modes = [
            ("button", self.mode_name("button")),
            ("math", self.mode_name("math")),
            ("captcha", self.mode_name("captcha")),
            ("voice", self.mode_name("voice")),
        ];
        let presets = [60, 300, 600];
        let rows = vec![
            self.switch(self.t("狀態", "状态", "Status"), "verification", "enabled"),
            vec![self.label(self.t("模式", "模式", "Mode"))],
            self.choice(None, "verification", "mode", &modes),
            // Without the owners' AI 智慧 is locked (🔒), without the
            // deployment's page WebApp; a click says why (`change_setting`).
            [("smart", smart), ("webapp", webapp)]
                .into_iter()
                .map(|(key, open)| {
                    self.opt(
                        &if open {
                            self.mode_name(key).to_owned()
                        } else {
                            format!("🔒 {}", self.mode_name(key))
                        },
                        mode == key,
                        self.cb_s("verification", "mode", key),
                    )
                })
                .collect(),
            vec![
                self.label(self.t("驗證位置", "验证位置", "Answer in")),
                self.opt(
                    self.t("私聊", "私聊", "Private"),
                    private,
                    self.cb_s("verification", "place", "private"),
                ),
                // 智慧 and WebApp are answered in private: 群內 is locked
                // (the click says why).
                if locked {
                    ui::button(
                        format!("🔒 {}", self.t("群內", "群内", "Group")),
                        self.cb_s("verification", "place", "group"),
                    )
                } else {
                    self.opt(
                        self.t("群內", "群内", "Group"),
                        !private,
                        self.cb_s("verification", "place", "group"),
                    )
                },
            ],
            self.presets(
                Some(self.t("驗證時長", "验证时长", "Time limit")),
                "verification",
                "timeout_seconds",
                &[
                    (presets[0], self.t("1分鐘", "1分钟", "1 min")),
                    (presets[1], self.t("5分鐘", "5分钟", "5 min")),
                    (presets[2], self.t("10分鐘", "10分钟", "10 min")),
                ],
            ),
            // ✏️ 自訂 (09-28): 30 seconds to 24 hours, to the second; a
            // typed time shows here, ticked.
            vec![if !presets.contains(&timeout) && !default_timeout {
                self.opt(
                    &format!(
                        "✏️ {}（{}）",
                        self.t("自訂", "自定义", "Custom"),
                        crate::moderation::auth::span(self.language, timeout)
                    ),
                    true,
                    self.cb_f("verification", "timeout_seconds"),
                )
            } else {
                Self::act(
                    "✏️",
                    self.t("自訂驗證時長", "自定义验证时长", "Custom time limit"),
                    self.cb_f("verification", "timeout_seconds"),
                )
            }],
            self.bool_choice(
                self.t("逾時處理", "超时处理", "On timeout"),
                "verification",
                "timeout_ban",
                self.t("踢出", "踢出", "Kick"),
                self.t("封禁", "封禁", "Ban"),
            ),
            vec![
                self.more(),
                // 防洪排隊 (10-01): its own page.
                Self::act(
                    "🌊",
                    self.t("防洪排隊", "防洪排队", "Flood queue"),
                    format!("m:{}:floodgate", self.scope.chat),
                ),
            ],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }
    /// 防洪排隊 (10-01): whether a flood is on, the queue, and the settings:
    /// how many answer at once, and what starts it. Reached from 入群驗證.
    async fn floodgate(&mut self) -> Result<Effect> {
        self.load(&["floodgate", "verification"]).await?;
        let (on, waiting, answering, passed) =
            crate::floodgate::status(self.db, self.scope, crate::db::now()).await?;
        let count = self.int("floodgate", "trigger_count");
        let seconds = self.int("floodgate", "trigger_seconds");
        let mut lines = vec![format!(
            "{}: {}",
            self.t("狀態", "状态", "Status"),
            if on {
                format!("🌊 {}", self.t("防洪排隊中", "防洪排队中", "Queue on"))
            } else {
                format!("{ON} {}", self.t("一般模式", "一般模式", "Normal"))
            }
        )];
        if on {
            lines.push(format!(
                "{}: {waiting}　{}: {answering}　{}: {passed}",
                self.t("排隊中", "排队中", "Waiting"),
                self.t("驗證中", "验证中", "Answering"),
                self.t("近一分鐘通過", "近一分钟通过", "Passed in the last minute"),
            ));
        }
        lines.push(String::new());
        lines.push(
            self.t(
                "同一群 {s} 秒內有 {n} 人進群時自動啟動：新人照順序排隊，同時只讓固定人數驗證，前面的人驗證完才輪到下一位；排隊期間不看自動通過條件，一律驗證。排隊清空、進群人數降下來後，自動回到一般模式。",
                "同一群 {s} 秒内有 {n} 人进群时自动启动：新人照顺序排队，同时只让固定人数验证，前面的人验证完才轮到下一位；排队期间不看自动通过条件，一律验证。排队清空、进群人数降下来后，自动回到一般模式。",
                "Starts by itself when {n} join a group within {s} seconds: newcomers queue in order and only so many answer at once, the next when one finishes; no automatic pass while it is on. Back to normal once the queue is empty and arrivals slow down.",
            )
            .replace("{s}", &seconds.to_string())
            .replace("{n}", &count.to_string()),
        );
        if !self.flag("verification", "enabled") {
            lines.push(String::new());
            lines.push(
                self.t(
                    "⚠️ 入群驗證關閉時不排隊，只暫停每人一則的歡迎訊息。",
                    "⚠️ 入群验证关闭时不排队，只暂停每人一条的欢迎消息。",
                    "⚠️ With join verification off nothing queues; only the one-per-member welcomes pause.",
                )
                .to_owned(),
            );
        }
        let text = self.header(
            "floodgate",
            self.t("防洪排隊", "防洪排队", "Flood queue"),
            None,
            &lines,
        );
        // Each setting takes two rows (10-01, the user: the label cell of a
        // five-button row was cut to 「私聊...同时」): a full-width caption with
        // the name and the value now, then the presets and ✏️. A typed value
        // that is none of the presets shows in the ✏️ cell, ticked.
        let setting = |page: &Self, caption: &str, field: &str, options: &[(i64, &str)]| {
            let value = page.int("floodgate", field);
            let mut row = page.presets(None, "floodgate", field, options);
            row.push(if options.iter().any(|(preset, _)| *preset == value) {
                Self::act(
                    "✏️",
                    page.t("自訂", "自定义", "Custom"),
                    page.cb_f("floodgate", field),
                )
            } else {
                page.opt(&format!("✏️ {value}"), true, page.cb_f("floodgate", field))
            });
            [
                vec![page.heading(&caption.replace("{v}", &value.to_string()))],
                row,
            ]
        };
        let mut rows = vec![];
        rows.extend(setting(
            self,
            self.t(
                "私聊作答：同時驗證 {v} 人 ⬇️",
                "私聊作答：同时验证 {v} 人 ⬇️",
                "In private: {v} answer at once ⬇️",
            ),
            "slots_private",
            &[(20, "20"), (50, "50"), (100, "100")],
        ));
        rows.extend(setting(
            self,
            self.t(
                "群內作答：同時驗證 {v} 人 ⬇️",
                "群内作答：同时验证 {v} 人 ⬇️",
                "In the group: {v} answer at once ⬇️",
            ),
            "slots_group",
            &[(5, "5"), (10, "10"), (15, "15")],
        ));
        rows.extend(setting(
            self,
            self.t(
                "觸發人數：{v} 人 ⬇️",
                "触发人数：{v} 人 ⬇️",
                "Arrivals that start it: {v} ⬇️",
            ),
            "trigger_count",
            &[(10, "10"), (30, "30"), (100, "100")],
        ));
        rows.extend(setting(
            self,
            self.t(
                "觸發秒數：{v} 秒 ⬇️",
                "触发秒数：{v} 秒 ⬇️",
                "Within seconds: {v} ⬇️",
            ),
            "trigger_seconds",
            &[(30, "30"), (60, "60"), (300, "300")],
        ));
        rows.push(vec![ui::button(
            self.t("« 返回", "« 返回", "« Back"),
            format!("m:{}:verification", self.scope.chat),
        )]);
        Ok(self.menu(text, rows))
    }
    fn mode_name(&self, mode: &str) -> &'static str {
        match mode {
            "math" => self.t("數學題", "数学题", "Math"),
            "captcha" => self.t("驗證碼", "验证码", "Captcha"),
            "voice" => self.t("語音", "语音", "Voice"),
            "smart" => self.t("智慧", "智慧", "Smart"),
            "webapp" => "WebApp",
            _ => self.t("按鈕", "按钮", "Button"),
        }
    }

    async fn spam(&mut self) -> Result<Effect> {
        self.load(&["spam", "cleanup", "linkblock", "warn", "reactlimit"])
            .await?;
        match self.sub {
            Some("react") => return self.spam_reactions().await,
            Some("pen") => return self.spam_penalty(),
            Some("wl") => return self.spam_whitelist(),
            Some("more") => return self.spam_more(),
            Some("link") => return self.spam_links(),
            Some("notice") => {
                return self.notice_page("spam", self.t("反垃圾", "反垃圾", "Anti-spam"));
            }
            _ => {}
        }
        let lines = vec![
            self.state_line(
                self.t("狀態", "状态", "Status"),
                self.flag("spam", "enabled"),
            ),
            self.penalty_line("spam"),
            // The cleanup's master switch (09-28): off, the media, sticker,
            // emoji and link items below all rest, keeping their ticks.
            self.state_line(
                self.t("媒體清理總開關", "媒体清理总开关", "Cleanup master switch"),
                self.flag("cleanup", "enabled"),
            ),
            format!(
                "{}: {}",
                self.t("回覆式處置", "回复式处置", "Reply moderation"),
                if self.flag("warn", "enabled") {
                    format!(
                        "{ON} {} {} {}",
                        self.t("警告", "警告", "warn"),
                        self.int("warn", "limit"),
                        self.t("次後封禁", "次后封禁", "times then ban")
                    )
                } else {
                    self.on_off(false)
                }
            ),
            // 表情回應上限 (10-04).
            format!(
                "{}: {}",
                self.t("表情回應上限", "表情回应上限", "Reaction limit"),
                if self.flag("reactlimit", "enabled") {
                    format!(
                        "{ON} {}",
                        self.t(
                            "每人每日 {n} 次 · {p}",
                            "每人每日 {n} 次 · {p}",
                            "{n} a day each · {p}"
                        )
                        .replace("{n}", &self.int("reactlimit", "daily_limit").to_string())
                        .replace("{p}", &self.penalty_summary("reactlimit"))
                    )
                } else {
                    self.on_off(false)
                }
            ),
        ];
        let text = self.header(
            "spam",
            self.t("反垃圾", "反垃圾", "Anti-spam"),
            None,
            &lines,
        );
        let flood_on = self.int("spam", "flood_limit") > 0;
        let rows = vec![
            self.switch(self.t("狀態", "状态", "Status"), "spam", "enabled"),
            self.switch(
                self.t("清理總開關", "清理总开关", "Cleanup"),
                "cleanup",
                "enabled",
            ),
            vec![self.check(
                self.t("屏蔽頻道馬甲", "屏蔽频道马甲", "Block channel personas"),
                "spam",
                "channels",
            )],
            vec![
                self.check(
                    self.t("屏蔽轉發", "屏蔽转发", "Block forwards"),
                    "spam",
                    "forwards",
                ),
                self.check(
                    self.t("屏蔽外部引用", "屏蔽外部引用", "Block external quotes"),
                    "spam",
                    "external_replies",
                ),
            ],
            vec![
                self.check(
                    self.t("屏蔽連結", "屏蔽链接", "Block links"),
                    "spam",
                    "links",
                ),
                self.check(
                    self.t("屏蔽訪客 Bot", "屏蔽访客 Bot", "Block visiting bots"),
                    "spam",
                    "bots",
                ),
            ],
            // 屏蔽連結對管理員也適用 (10-19): removed without a penalty.
            vec![self.check(
                self.t(
                    "屏蔽連結對管理員也適用",
                    "屏蔽链接对管理员也适用",
                    "Block admins' links too",
                ),
                "spam",
                "admin_links",
            )],
            vec![
                self.check(
                    self.t("屏蔽自訂貼圖", "屏蔽自定义贴纸", "Block stickers"),
                    "cleanup",
                    "stickers",
                ),
                self.check(
                    self.t("屏蔽媒體", "屏蔽媒体", "Block media"),
                    "cleanup",
                    "photos",
                ),
            ],
            vec![
                self.check(
                    self.t("屏蔽檔案/文件", "屏蔽文件", "Block files"),
                    "spam",
                    "executables",
                ),
                self.check(
                    self.t("屏蔽表情", "屏蔽表情", "Block emoji"),
                    "cleanup",
                    "emoji",
                ),
            ],
            vec![
                self.check(
                    self.t("屏蔽聯絡人名片", "屏蔽联系人名片", "Block contacts"),
                    "spam",
                    "contacts",
                ),
                self.check(
                    self.t("屏蔽位置資訊", "屏蔽位置信息", "Block locations"),
                    "spam",
                    "locations",
                ),
            ],
            vec![
                self.check(
                    self.t("刪除連結", "删除链接", "Delete links"),
                    "cleanup",
                    "links",
                ),
                self.check(
                    self.t("刪除內置連結", "删除内置链接", "Delete hidden links"),
                    "cleanup",
                    "hidden_links",
                ),
            ],
            // 管理員的連結也刪除 (10-19): the two link items above take
            // administrators' links too.
            vec![self.check(
                self.t(
                    "管理員的連結也刪除",
                    "管理员的链接也删除",
                    "Admins' links too",
                ),
                "cleanup",
                "admin_links",
            )],
            vec![
                self.check(
                    self.t(
                        "連結封鎖（全部刪除）",
                        "链接封锁（全部删除）",
                        "Link lockdown",
                    ),
                    "linkblock",
                    "enabled",
                ),
                Self::act(
                    "⚙",
                    self.t("連結設定", "链接设置", "Link settings"),
                    self.cb_m(Some("link")),
                ),
            ],
            vec![
                ui::button(
                    format!(
                        "{} {}",
                        Self::yes_no(flood_on),
                        self.t("封鎖洗版", "封锁刷屏", "Block flooding")
                    ),
                    self.cb_p("spam", "flood_limit", if flood_on { 0 } else { 5 }),
                ),
                Self::act(
                    "⚙",
                    self.t("設定洗版閾值", "设置刷屏阈值", "Flood threshold"),
                    self.cb_m(Some("more")),
                ),
            ],
            // 表情回應上限 (10-04): its switch, and its own page.
            vec![
                self.check(
                    self.t("限制表情回應", "限制表情回应", "Limit reactions"),
                    "reactlimit",
                    "enabled",
                ),
                Self::act(
                    "⚙",
                    self.t("表情回應設定", "表情回应设置", "Reaction settings"),
                    self.cb_m(Some("react")),
                ),
            ],
            vec![Self::act(
                "⚙",
                self.t("懲罰", "惩罚", "Penalty"),
                self.cb_m(Some("pen")),
            )],
            vec![
                Self::act(
                    "🌟",
                    self.t("白名單", "白名单", "Whitelist"),
                    self.cb_m(Some("wl")),
                ),
                // The reference bot shows the notice lifetime on the key itself.
                Self::act(
                    "🗑",
                    &self.seconds_label(self.int("spam", "notice_after")),
                    self.cb_m(Some("notice")),
                ),
            ],
            vec![self.more()],
            self.back_for("spam"),
        ];
        Ok(self.menu(text, rows))
    }
    /// 表情回應上限 (10-04): its switch, the daily limit, the penalty (the
    /// other rules' choices without 僅刪除: a reaction is no message to
    /// remove) and how long its notices stay, with today's counts.
    async fn spam_reactions(&self) -> Result<Effect> {
        const M: &str = crate::moderation::reactlimit::MODULE;
        let limit = self.int(M, "daily_limit");
        let today =
            crate::moderation::reactlimit::today(self.db, self.scope, limit, crate::db::now())
                .await?;
        let mut lines = vec![
            self.state_line(self.t("狀態", "状态", "Status"), self.flag(M, "enabled")),
            self.t(
                "每人每日上限: {v} 次",
                "每人每日上限: {v} 次",
                "Daily limit per member: {v}",
            )
            .replace("{v}", &limit.to_string()),
            self.penalty_line(M),
        ];
        // The platform lets a muted member go on reacting: said beside the
        // penalty for as long as a mute is the most this one comes to, so
        // whoever sets it knows only a kick or a ban ends it.
        let policy: crate::moderation::reactlimit::Settings = self
            .values
            .get(M)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        if policy.ends_in_mute() {
            lines.push(
                self.t(
                    "⚠️ Telegram 允許被禁言的人繼續按表情：要擋住請選「踢出」或「踢出＋封禁」。",
                    "⚠️ Telegram 允许被禁言的人继续按表情：要挡住请选「踢出」或「踢出＋封禁」。",
                    "⚠️ Telegram lets a muted member go on reacting: choose Kick, or Kick and ban, to stop them.",
                )
                .to_owned(),
            );
        }
        lines.extend([
            format!(
                "{}: {}",
                self.t("提醒自動刪除", "提醒自动删除", "Notices deleted after"),
                self.seconds_label(self.int(M, "notice_after"))
            ),
            String::new(),
            self.t(
                "今日已計數 {m} 人，最多的一位 {x} 次，超過上限 {o} 人。",
                "今日已计数 {m} 人，最多的一位 {x} 次，超过上限 {o} 人。",
                "Today: {m} members counted, the most {x}, {o} past the limit.",
            )
            .replace("{m}", &today.members.to_string())
            .replace("{x}", &today.most.to_string())
            .replace("{o}", &today.over.to_string()),
        ]);
        let description = self
            .t(
                "同一位成員一天內對訊息按表情回應超過上限後，每再按一次就處罰一次。管理員與白名單用戶不計；每天 0 點（{tz}）重新計算；開啟前按的不算。",
                "同一位成员一天内对消息按表情回应超过上限后，每再按一次就处罚一次。管理员与白名单用户不计；每天 0 点（{tz}）重新计算；开启前按的不算。",
                "Once a member has put more reactions on messages in a day than the limit, each one more is punished. Administrators and whitelisted members are not counted; the count starts over at midnight ({tz}); reactions made before it was switched on do not count.",
            )
            .replace("{tz}", &lang::default_timezone());
        let text = self.header(
            "spam",
            self.t(
                "反垃圾 · 表情回應上限",
                "反垃圾 · 表情回应上限",
                "Anti-spam · Reaction limit",
            ),
            Some(&description),
            &lines,
        );
        // The limit: a caption with the value now, then the presets and ✏️
        // (as 防洪排隊's, four cells to the row: five were cut short on a
        // phone, 10-01); a typed value that is no preset shows there, ticked.
        let presets = [(10, "10"), (20, "20"), (50, "50")];
        let mut limits = self.presets(None, M, "daily_limit", &presets);
        limits.push(if presets.iter().any(|(preset, _)| *preset == limit) {
            Self::act(
                "✏️",
                self.t("自訂", "自定义", "Custom"),
                self.cb_f(M, "daily_limit"),
            )
        } else {
            self.opt(&format!("✏️ {limit}"), true, self.cb_f(M, "daily_limit"))
        });
        let mut rows = vec![
            self.switch(self.t("狀態", "状态", "Status"), M, "enabled"),
            vec![
                self.heading(
                    &self
                        .t(
                            "每人每日上限：{v} 次 ⬇️",
                            "每人每日上限：{v} 次 ⬇️",
                            "Daily limit per member: {v} ⬇️",
                        )
                        .replace("{v}", &limit.to_string()),
                ),
            ],
            limits,
            vec![self.heading(self.t(
                "超過上限後的懲罰 ⬇️",
                "超过上限后的惩罚 ⬇️",
                "Penalty past the limit ⬇️",
            ))],
        ];
        rows.extend(self.penalty_rows_with(M, false));
        rows.push(vec![self.heading(self.t(
            "提醒自動刪除 ⬇️",
            "提醒自动删除 ⬇️",
            "Delete notices after ⬇️",
        ))]);
        // Two rows, as 刪除提醒's page has them.
        rows.push(self.presets(
            None,
            M,
            "notice_after",
            &[
                (0, self.t("否", "否", "No")),
                (10, self.t("10秒", "10秒", "10 s")),
                (30, self.t("30秒", "30秒", "30 s")),
            ],
        ));
        rows.push(self.presets(
            None,
            M,
            "notice_after",
            &[
                (60, self.t("1分鐘", "1分钟", "1 min")),
                (300, self.t("5分鐘", "5分钟", "5 min")),
            ],
        ));
        rows.push(self.back_for("spam"));
        Ok(self.menu(text, rows))
    }
    fn spam_penalty(&self) -> Result<Effect> {
        let text = self.header(
            "spam",
            self.t("反垃圾", "反垃圾", "Anti-spam"),
            None,
            &[self.penalty_line("spam")],
        );
        let mut rows = self.penalty_rows("spam");
        rows.push(self.back_for("spam"));
        Ok(self.menu(text, rows))
    }
    /// Reply moderation (A4) lives on the anti-spam 「更多」 page.
    fn reply_moderation_lines(&self) -> Vec<String> {
        vec![
            format!(
                "{}: {}",
                self.t("回覆式處置", "回复式处置", "Reply moderation"),
                self.on_off(self.flag("warn", "enabled"))
            ),
            format!(
                "├ {}: {}",
                self.t("警告關鍵字", "警告关键词", "Warn keyword"),
                lang::escape_html(&self.string("warn", "warn_word"))
            ),
            format!(
                "├ {}: {}",
                self.t("封禁關鍵字", "封禁关键词", "Ban keyword"),
                lang::escape_html(&self.string("warn", "ban_word"))
            ),
            format!(
                "├ {}: {} {}",
                self.t("警告上限", "警告上限", "Warn limit"),
                self.int("warn", "limit"),
                self.t("次後封禁", "次后封禁", "then ban")
            ),
            format!(
                "├ {}: {}",
                self.t("警告有效期", "警告有效期", "Warnings count for"),
                match self.int("warn", "expire_days") {
                    days if days <= 0 => self.t("永不過期", "永不过期", "forever").to_owned(),
                    days => format!("{days} {}", self.t("天", "天", "days")),
                }
            ),
            format!(
                "├ {}: {}",
                self.t("解除禁言關鍵字", "解除禁言关键词", "Unmute keyword"),
                lang::escape_html(&self.string("warn", "unmute_word"))
            ),
            // 禁N (09-30): the word and then the minutes; 「-」 blanks it.
            match lang::escape_html(&self.string("warn", "mute_word")) {
                word if word.is_empty() => format!(
                    "├ {}: {}",
                    self.t("禁言關鍵字", "禁言关键词", "Mute keyword"),
                    self.t(
                        "未設定（禁N 已停用）",
                        "未设置（禁N 已停用）",
                        "not set (off)"
                    )
                ),
                word => format!(
                    "├ {}: {word}（{}）",
                    self.t("禁言關鍵字", "禁言关键词", "Mute keyword"),
                    lang::choose(
                        self.language,
                        &format!("回覆「{word}100」禁言 100 分鐘"),
                        &format!("回复「{word}100」禁言 100 分钟"),
                        &format!("reply 「{word}100」 to mute for 100 minutes"),
                    )
                ),
            },
            // 09-30: the notices of a moderator's action delete themselves.
            format!(
                "├ {}: {}",
                self.t(
                    "處置通知自動刪除",
                    "处置通知自动删除",
                    "Moderation notices deleted after"
                ),
                self.seconds_label(self.int("warn", "notice_after"))
            ),
            format!(
                "├ {}: {} · {} · {} {}",
                self.t("咬他", "咬他", "Bite"),
                self.on_off(self.flag("warn", "bite")),
                lang::escape_html(&self.string("warn", "bite_word")),
                self.int("warn", "bite_minutes"),
                self.t("分鐘", "分钟", "min")
            ),
            format!(
                "├ {}: {} · {}",
                self.t("撤銷警告", "撤销警告", "Take a warning back"),
                self.on_off(self.flag("warn", "revoke")),
                lang::escape_html(&self.string("warn", "revoke_word"))
            ),
            format!(
                "└ {}: {} · {}",
                self.t("警告次數", "警告次数", "Warning count"),
                self.on_off(self.flag("warn", "count")),
                lang::escape_html(&self.string("warn", "count_word"))
            ),
        ]
    }
    fn reply_moderation_rows(&self) -> Vec<Vec<Value>> {
        vec![
            self.switch(
                self.t("回覆式處置", "回复式处置", "Reply moderation"),
                "warn",
                "enabled",
            ),
            vec![
                Self::act(
                    "✏️",
                    self.t("警告關鍵字", "警告关键词", "Warn keyword"),
                    self.cb_f("warn", "warn_word"),
                ),
                Self::act(
                    "✏️",
                    self.t("封禁關鍵字", "封禁关键词", "Ban keyword"),
                    self.cb_f("warn", "ban_word"),
                ),
            ],
            self.presets(
                Some(self.t("警告上限", "警告上限", "Warn limit")),
                "warn",
                "limit",
                &[(1, "1"), (3, "3"), (5, "5"), (10, "10")],
            ),
            {
                // 09-28: warnings lapse after these days (0: never); ✏️ takes 0–365.
                let mut row = self.presets(
                    Some(self.t("有效天數", "有效天数", "Days")),
                    "warn",
                    "expire_days",
                    &[
                        (0, self.t("永久", "永久", "Forever")),
                        (7, "7"),
                        (30, "30"),
                        (90, "90"),
                    ],
                );
                row.push(ui::button("✏️", self.cb_f("warn", "expire_days")));
                row
            },
            vec![
                Self::act(
                    "✏️",
                    self.t("解除禁言關鍵字", "解除禁言关键词", "Unmute keyword"),
                    self.cb_f("warn", "unmute_word"),
                ),
                Self::act(
                    "✏️",
                    self.t("禁言關鍵字", "禁言关键词", "Mute keyword"),
                    self.cb_f("warn", "mute_word"),
                ),
            ],
            {
                // 09-30: how long the notices of a moderator's action stay;
                // ✏️ takes a time such as 3分 or 90.
                let mut row = self.presets(
                    Some(self.t("通知刪除", "通知删除", "Notices")),
                    "warn",
                    "notice_after",
                    &[
                        (0, self.t("否", "否", "No")),
                        (60, self.t("1分鐘", "1分钟", "1 min")),
                        (300, self.t("5分鐘", "5分钟", "5 min")),
                        (600, self.t("10分鐘", "10分钟", "10 min")),
                    ],
                );
                row.push(ui::button("✏️", self.cb_f("warn", "notice_after")));
                row
            },
            vec![
                self.check(self.t("咬他", "咬他", "Bite"), "warn", "bite"),
                Self::act(
                    "✏️",
                    self.t("咬他關鍵字", "咬他关键词", "Bite keyword"),
                    self.cb_f("warn", "bite_word"),
                ),
            ],
            self.presets(
                Some(self.t("咬他分鐘", "咬他分钟", "Bite minutes")),
                "warn",
                "bite_minutes",
                &[(1, "1"), (5, "5"), (10, "10"), (30, "30")],
            ),
            // 撤销警告 and 警告次数 (09-28), each off until switched on.
            vec![
                self.check(
                    self.t("撤銷警告", "撤销警告", "Take back"),
                    "warn",
                    "revoke",
                ),
                Self::act(
                    "✏️",
                    self.t("撤銷警告關鍵字", "撤销警告关键词", "Take-back keyword"),
                    self.cb_f("warn", "revoke_word"),
                ),
            ],
            vec![
                self.check(self.t("警告次數", "警告次数", "Count"), "warn", "count"),
                Self::act(
                    "✏️",
                    self.t("警告次數關鍵字", "警告次数关键词", "Count keyword"),
                    self.cb_f("warn", "count_word"),
                ),
            ],
            // 處置權限名單 (09-28): who else may use these words.
            vec![Self::act(
                "👥",
                self.t("處置權限名單", "处置权限名单", "Moderator list"),
                format!("mods:{}", self.scope.chat),
            )],
        ]
    }
    /// 連結設定 (09-27): the lockdown's notice, @username as a link, whether
    /// it takes administrators in (10-19), and the administrators' open-door
    /// words that let links through for a while.
    fn spam_links(&self) -> Result<Effect> {
        let remaining = self.int("linkblock", "open_until") - crate::db::now();
        let lines = vec![
            format!(
                "{}: {}",
                self.t("連結封鎖（全部刪除）", "链接封锁（全部删除）", "Link lockdown"),
                self.on_off(self.flag("linkblock", "enabled"))
            ),
            format!(
                "├ {}: {}",
                self.t("刪除時在群裡通知", "删除时在群里通知", "Notice on removal"),
                self.on_off(self.flag("linkblock", "notice"))
            ),
            format!(
                "├ {}: {}",
                self.t("@用戶名也算連結", "@用户名也算链接", "@username counts as a link"),
                self.on_off(self.flag("linkblock", "mentions"))
            ),
            // 管理員也適用 (10-19).
            format!(
                "└ {}: {}",
                self.t("管理員也適用", "管理员也适用", "Admins too"),
                self.on_off(self.flag("linkblock", "admins"))
            ),
            String::new(),
            format!(
                "{}: {}",
                self.t("開門狀態", "开门状态", "Door"),
                if remaining > 0 {
                    format!(
                        "🚪 {} {} {}",
                        self.t("開門中，還剩", "开门中，还剩", "open,"),
                        (remaining + 59) / 60,
                        self.t("分鐘", "分钟", "min left")
                    )
                } else {
                    format!("🔒 {}", self.t("關門", "关门", "closed"))
                }
            ),
            format!(
                "├ {}: {}",
                self.t("誰能開門", "谁能开门", "Who opens"),
                if self.string("linkblock", "door_who") == "control" {
                    self.t(
                        "群主與授權名單裡的人",
                        "群主与授权名单里的人",
                        "the owner and the people they authorized",
                    )
                } else {
                    self.t("僅群主", "仅群主", "the owner only")
                }
            ),
            match self.string("linkblock", "open_word") {
                word if word.is_empty() => format!(
                    "├ {}: {}",
                    self.t("開門關鍵字", "开门关键词", "Open word"),
                    self.t(
                        "未設定（開門已停用）",
                        "未设置（开门已停用）",
                        "not set (the door is off)"
                    )
                ),
                word => format!(
                    "├ {}: {} [{}]",
                    self.t("開門關鍵字", "开门关键词", "Open word"),
                    lang::escape_html(&word),
                    self.t("可接時間，例 30、2h、1d", "可接时间，例 30、2h、1d", "optional time: 30, 2h, 1d")
                ),
            },
            format!(
                "├ {}: {}",
                self.t("關門關鍵字", "关门关键词", "Close word"),
                match self.string("linkblock", "close_word") {
                    word if word.is_empty() => self.t("未設定", "未设置", "not set").to_owned(),
                    word => lang::escape_html(&word),
                }
            ),
            format!(
                "└ {}: {} {}",
                self.t("預設開門", "默认开门", "Default opening"),
                self.int("linkblock", "open_minutes"),
                self.t("分鐘", "分钟", "min")
            ),
            String::new(),
            self.t(
                "群主（或設定的管理員）發開門關鍵字後，所有連結規則暫停，最長 24 小時；開門關鍵字發「-」可停用。",
                "群主（或设置的管理员）发开门关键词后，所有链接规则暂停，最长 24 小时；开门关键词发「-」可停用。",
                "After the owner (or the admins they chose) sends the open word, no link rule removes links, for at most 24 hours; send \"-\" as the open word to turn the door off.",
            )
            .to_owned(),
        ];
        let text = self.header(
            "linkblock",
            self.t("連結設定", "链接设置", "Link settings"),
            None,
            &lines,
        );
        let rows = vec![
            vec![self.check(
                self.t(
                    "連結封鎖（全部刪除）",
                    "链接封锁（全部删除）",
                    "Link lockdown",
                ),
                "linkblock",
                "enabled",
            )],
            vec![
                self.check(
                    self.t("刪除時通知", "删除时通知", "Notice"),
                    "linkblock",
                    "notice",
                ),
                self.check(
                    self.t("@用戶名算連結", "@用户名算链接", "@username"),
                    "linkblock",
                    "mentions",
                ),
            ],
            vec![self.check(
                self.t("管理員也適用", "管理员也适用", "Admins too"),
                "linkblock",
                "admins",
            )],
            vec![
                Self::act(
                    "✏️",
                    self.t("開門關鍵字", "开门关键词", "Open word"),
                    self.cb_f("linkblock", "open_word"),
                ),
                Self::act(
                    "✏️",
                    self.t("關門關鍵字", "关门关键词", "Close word"),
                    self.cb_f("linkblock", "close_word"),
                ),
            ],
            self.presets(
                Some(self.t("預設分鐘", "默认分钟", "Minutes")),
                "linkblock",
                "open_minutes",
                &[(5, "5"), (10, "10"), (30, "30"), (60, "60")],
            ),
            // Only the owner changes these two (checked when saved).
            self.choice(
                Some(self.t("誰能開門", "谁能开门", "Who opens")),
                "linkblock",
                "door_who",
                &[
                    ("owner", self.t("僅群主", "仅群主", "Owner")),
                    ("control", self.t("授權名單", "授权名单", "Authorized")),
                ],
            ),
            self.back_for("spam"),
        ];
        Ok(self.menu(text, rows))
    }
    /// AI 審核 (D2, 09-27): newcomers' messages reviewed by the AI service.
    async fn ai(&mut self) -> Result<Effect> {
        self.load(&["ai"]).await?;
        let days = self.int("ai", "newbie_days");
        let messages = self.int("ai", "newbie_messages");
        // Every member is reviewed (10-02): the switch, or both newcomer
        // settings off (`ai::Settings::reviews_everyone`).
        let everyone = self.flag("ai", "everyone") || (days <= 0 && messages <= 0);
        let mute = self.int("ai", "mute_score");
        // 10-05: the score that mutes for good, and the sum's deadline.
        let forever = self.int("ai", "forever_score");
        let deadline = self.int("ai", "appeal_deadline");
        let mute_text = if mute > 100 {
            self.t("不禁言", "不禁言", "never").to_owned()
        } else {
            format!("{mute} {}", self.t("分", "分", "points"))
        };
        let forever_text = if forever > 100 {
            self.t("不啟用", "不启用", "off").to_owned()
        } else {
            format!("{forever} {}", self.t("分", "分", "points"))
        };
        let deadline_text = match deadline {
            0 => self.t("不限", "不限", "no limit").to_owned(),
            // Whole days past the first read as days: 「2 天」, not 48 hours.
            n if n > 86400 && n % 86400 == 0 => {
                format!("{} {}", n / 86400, self.t("天", "天", "d"))
            }
            n => self.duration(n),
        };
        let mut lines =
            vec![self.state_line(self.t("狀態", "状态", "Status"), self.flag("ai", "enabled"))];
        // The owners' AI service (09-28): this group's switch works only on it.
        let (service, _) =
            crate::moderation::ai::service_config(self.db, &self.scope.tenant).await?;
        lines.push(format!(
            "{}: {}",
            self.t(
                "AI 總開關（業主）",
                "AI 总开关（业主）",
                "AI switch (owners)"
            ),
            if service.ready() {
                self.on_off(true)
            } else if service.filled() {
                self.on_off(false)
            } else {
                format!(
                    "⚠️ {}",
                    self.t("尚未填入 API", "尚未填入 API", "no API filled in")
                )
            }
        ));
        if !service.ready() {
            lines.push(
                self.t(
                    "業主私聊發 /ai 填入 API（服務位址與金鑰）並開啟總開關後，這裡才能開啟；總開關關閉時本群的 AI 審核暫停。",
                    "业主私聊发 /ai 填入 API（服务地址与密钥）并开启总开关后，这里才能开启；总开关关闭时本群的 AI 审核暂停。",
                    "This switch works once the owner fills in the API (address and key) with /ai in private chat and switches AI on; while that is off, AI review pauses here.",
                )
                .to_owned(),
            );
        }
        lines.extend([
            String::new(),
            format!(
                "{}: {}",
                self.t("審核對象", "审核对象", "Reviewed"),
                if everyone {
                    self.t(
                        "所有成員（管理員除外）。每一則文字訊息都送 AI，費用算在業主的金鑰上；老成員被判成廣告時處置和新人一樣，擔心誤判可以把禁言門檻設成「不禁言」。",
                        "所有成员（管理员除外）。每一条文字消息都送 AI，费用算在业主的密钥上；老成员被判成广告时处置和新人一样，担心误判可以把禁言门槛设成「不禁言」。",
                        "every member (administrators aside). Every text message goes to the AI, on the owner's key; a long-standing member found advertising is treated as a newcomer is: set the mute score to \"Never\" if mistakes worry you.",
                    )
                    .to_owned()
                } else {
                    let mut who = vec![];
                    if days > 0 {
                        who.push(format!(
                            "{} {days} {}",
                            self.t("入群", "入群", "joined within"),
                            self.t("天內", "天内", "days")
                        ));
                    }
                    if messages > 0 {
                        who.push(format!(
                            "{} {messages} {}",
                            self.t("發言少於", "发言少于", "fewer than"),
                            self.t("則", "条", "messages")
                        ));
                    }
                    who.join(self.t("或", "或", " or "))
                }
            ),
            format!(
                "├ {}: {} {}",
                self.t("刪除門檻", "删除门槛", "Delete from"),
                self.int("ai", "delete_score"),
                self.t("分", "分", "points")
            ),
            format!(
                "├ {}: {}",
                self.t("禁言門檻", "禁言门槛", "Mute from"),
                if mute > 100 {
                    self.t("不禁言", "不禁言", "never").to_owned()
                } else {
                    format!(
                        "{mute} {} · {}",
                        self.t("分", "分", "points"),
                        self.minutes(self.int("ai", "mute_seconds"))
                    )
                }
            ),
            format!(
                "├ {}: {}",
                self.t("永久禁言門檻", "永久禁言门槛", "Mute for good from"),
                if forever > 100 {
                    forever_text.clone()
                } else {
                    format!(
                        "{forever_text} · {}",
                        if self.flag("ai", "forever_ban") {
                            // 10-06: the group has that score ban.
                            self.t(
                                "只看 AI 的分數，改為封禁出群（不能再進群）",
                                "只看 AI 的分数，改为封禁出群（不能再进群）",
                                "a model's score only; bans instead (no coming back)",
                            )
                        } else {
                            self.t(
                                "只看 AI 的分數，不能自助解封",
                                "只看 AI 的分数，不能自助解封",
                                "a model's score only; no self-service",
                            )
                        }
                    )
                }
            ),
            format!(
                "├ {}: {}",
                self.t("攔截通知", "拦截通知", "Notice"),
                self.on_off(self.flag("ai", "notice"))
            ),
            format!(
                "├ {}: {}",
                self.t("有頭銜不審核", "有头衔不审核", "Titled members skipped"),
                self.on_off(self.flag("ai", "skip_titled"))
            ),
            format!(
                "├ {}: {}",
                self.t("審判卡片", "审判卡片", "Card"),
                match self.int("ai", "card_seconds") {
                    0 => self.t("不自動刪除", "不自动删除", "kept").to_owned(),
                    n => self
                        .t("{n} 秒後自動刪除", "{n} 秒后自动删除", "deleted after {n} s")
                        .replace("{n}", &n.to_string()),
                }
            ),
            // 10-13: 「测」 in reply to a message acts when the AI agrees.
            format!(
                "├ {}: {}",
                self.t(
                    "測到廣告直接處置",
                    "测到广告直接处置",
                    "A test acts on an ad"
                ),
                self.on_off(self.flag("ai", "test_acts"))
            ),
            format!(
                "└ {}: {} · {} · {} · {}",
                self.t(
                    "私聊算術題自助解封",
                    "私聊算术题自助解封",
                    "Self-service unmute"
                ),
                self.on_off(self.flag("ai", "appeal")),
                self.t("每天最多 {n} 輪", "每天最多 {n} 轮", "{n} tries a day")
                    .replace("{n}", &self.int("ai", "appeal_rounds").to_string()),
                self.t(
                    "答錯後等 {m} 分鐘",
                    "答错后等 {m} 分钟",
                    "{m} min after a failed one"
                )
                .replace(
                    "{m}",
                    &self.int("ai", "appeal_cooldown_minutes").to_string()
                ),
                if deadline > 0 {
                    self.t(
                        "期限 {t}（逾期改為永久禁言）",
                        "期限 {t}（逾期改为永久禁言）",
                        "within {t} (after it the mute is for good)",
                    )
                    .replace("{t}", &deadline_text)
                } else {
                    self.t("期限不限", "期限不限", "no deadline").to_owned()
                },
            ),
            String::new(),
            // 10-05: what the three new settings do, said once.
            self.t(
                "永久禁言門檻：AI 模型自己的分數達到就直接永久禁言、不提供自助解封（本地記憶庫命中不算，照禁言門檻處理）；勾選「達門檻封禁出群」後改為刪除並封禁出群、不能再進群，誤判時由管理員按卡片上的「誤判解封」。自助解封期限：被禁言後要在期限內完成自助解封，逾期禁言改為永久、不能再自助解封（期限要比禁言時長短才有作用）。有頭銜不審核：有 Telegram 自帶頭銜（管理員頭銜或成員標籤）的人發的訊息不送審。",
                "永久禁言门槛：AI 模型自己的分数达到就直接永久禁言、不提供自助解封（本地记忆库命中不算，照禁言门槛处理）；勾选「达门槛封禁出群」后改为删除并封禁出群、不能再进群，误判时由管理员按卡片上的「误判解封」。自助解封期限：被禁言后要在期限内完成自助解封，逾期禁言改为永久、不能再自助解封（期限要比禁言时长短才有作用）。有头衔不审核：有 Telegram 自带头衔（管理员头衔或成员标签）的人发的消息不送审。",
                "Mute for good: a model's own score from there mutes with no end and no self-service (what the local memory knows mutes as the mute score does); with 「Ban at that score」 ticked the member is banned instead and cannot join again, and an administrator lifts a mistaken ban from the card. Deadline: a muted member has this long for the self-service sum; after it the mute is for good (it matters only when shorter than the mute). Titled members skipped: messages of members with Telegram's own title (an administrator's title or a member's tag) are not reviewed.",
            )
            .to_owned(),
            String::new(),
            format!(
                "{}「{} {}」{}「{}」",
                self.t(
                    "管理員測試：在群裡發",
                    "管理员测试：在群里发",
                    "Admins test by sending"
                ),
                lang::escape_html(&self.string("ai", "test_word")),
                self.t("文字", "文字", "text"),
                self.t(
                    "，或回覆一則訊息發",
                    "，或回复一条消息发",
                    ", or replying to a message with"
                ),
                lang::escape_html(&self.string("ai", "test_word")),
            ),
            // 10-13: what the reply form does to the sender.
            if self.flag("ai", "test_acts") {
                self.t(
                    "測到廣告直接處置（開啟）：回覆訊息測試時，AI 也判成廣告就刪除對方近 48 小時的訊息、封禁出群並記進本地記憶庫，卡片上的「↩️ 誤判解封」可以解除封禁並記為誤判（刪掉的訊息不能復原）；AI 判成正常就只回報，回報下面的「🚫 這是廣告」讓管理員自己決定。管理員、匿名管理員與頻道身分不處置。「測試關鍵字 文字」的測法只回報；本群的 AI 審核關閉時，回覆訊息的測法也只回報。卡片留多久看「卡片秒數」。",
                    "测到广告直接处置（开启）：回复消息测试时，AI 也判成广告就删除对方近 48 小时的消息、封禁出群并记进本地记忆库，卡片上的「↩️ 误判解封」可以解除封禁并记为误判（删掉的消息不能恢复）；AI 判成正常就只回报，回报下面的「🚫 这是广告」让管理员自己决定。管理员、匿名管理员与频道身份不处置。「测试关键词 文字」的测法只回报；本群的 AI 审核关闭时，回复消息的测法也只回报。卡片留多久看「卡片秒数」。",
                    "A test acts on an ad (on): when a test in reply to a message finds an ad, the member's messages of the last 48 hours go, the member is banned and the memory keeps the ad; \"↩️ Unban\" on the card lifts the ban and marks a mistake (deleted messages stay deleted). A verdict of no ad only reports, with \"🚫 It is an ad\" for an administrator to decide. Administrators, anonymous ones and channel identities are left alone. The test word followed by text only reports; so does a test in reply while this group's AI review is off. The card stays as long as \"Card s\" says.",
                )
                .to_owned()
            } else {
                self.t(
                    "測到廣告直接處置（關閉）：測試只回報判定與分數，不刪除、不封禁、不學習。",
                    "测到广告直接处置（关闭）：测试只回报判定与分数，不删除、不封禁、不学习。",
                    "A test acts on an ad (off): a test only reports the verdict and score; nothing is deleted, nobody banned, nothing learned.",
                )
                .to_owned()
            },
            {
                let (kept, exempt) =
                    crate::moderation::memory::size(self.db, &self.scope.tenant).await?;
                self.t(
                    "本地記憶庫（全機器人共用）：{k} 條廣告、{e} 條誤判。AI 確認或管理員按「✅ 判定正確」的廣告會記進來，之後送審的訊息只要相似就直接刪、不問 AI；按「↩️ 誤判解禁」會移出並記為誤判，之後相同的內容不再送審、不再攔截；按錯可以點卡片上的「↪️ 取消誤判」，卡片已經刪掉的話，用上面的測試方式測那段文字，回報下面也有這顆按鈕。",
                    "本地记忆库（全机器人共用）：{k} 条广告、{e} 条误判。AI 确认或管理员点「✅ 判定正确」的广告会记进来，之后送审的消息只要相似就直接删、不问 AI；点「↩️ 误判解禁」会移出并记为误判，之后相同的内容不再送审、不再拦截；点错可以点卡片上的「↪️ 取消误判」，卡片已经删掉的话，用上面的测试方式测那段文字，回报下面也有这个按钮。",
                    "Local memory (whole bot): {k} ads, {e} mistakes. Ads the AI is sure of, or an admin confirms, are kept; a like message under review goes at once without the AI; \"↩️ Unmute\" takes one out and marks it a mistake: the same text is no longer reviewed or removed. Marked by mistake? Tap \"↪️ Undo\" on the card; once the card is gone, test the text as above: the report has the same button.",
                )
                .replace("{k}", &kept.to_string())
                .replace("{e}", &exempt.to_string())
            },
            {
                // 10-02, the user: 「每日用量也順便顯示在頁面上」.
                let today = crate::moderation::ai::today(
                    self.db,
                    &self.scope.tenant,
                    Some(self.scope.chat),
                    crate::db::now(),
                )
                .await?;
                self.t(
                    "今日用量：送審 {n} 則（新訊息、編輯後重審、管理員測試都算），攔截 {k} 則。送審紀錄連同訊息文字保留一天後刪除。",
                    "今日用量：送审 {n} 条（新消息、编辑后重审、管理员测试都算），拦截 {k} 条。送审记录连同消息文字保留一天后删除。",
                    "Today: {n} reviewed (new messages, edits and administrators' trials), {k} removed. Reviews are deleted, with the message text, after a day.",
                )
                .replace("{n}", &today.reviewed.to_string())
                .replace("{k}", &today.removed.to_string())
            },
        ]);
        let text = self.header(
            "ai",
            self.t("AI 審核", "AI 审核", "AI review"),
            Some(self.t(
                "新成員（或選「所有成員」時每一位成員）的訊息交給 AI 判斷是否為廣告：達刪除門檻就刪除，達禁言門檻再禁言，達永久禁言門檻直接永久禁言。編輯後的訊息也會再審一次。",
                "新成员（或选「所有成员」时每一位成员）的消息交给 AI 判断是否为广告：达删除门槛就删除，达禁言门槛再禁言，达永久禁言门槛直接永久禁言。编辑后的消息也会再审一次。",
                "Newcomers' messages (every member's, when set so) are checked by AI for ads: deleted from the delete score, also muted from the mute score, muted for good from the highest one. An edited message is checked again.",
            )),
            &lines,
        );
        let mut rows = vec![
            self.switch(self.t("狀態", "状态", "Status"), "ai", "enabled"),
            // 10-02, the user: 「每一則都要測」「這個功能也是需要開關的」.
            // Shown as it works: both newcomer settings off is 所有成員 too,
            // and 僅新人 then puts their defaults back (settings::apply_field).
            vec![
                self.label(self.t("審核對象", "审核对象", "Reviewed")),
                self.opt(
                    self.t("僅新人", "仅新人", "Newcomers"),
                    !everyone,
                    self.cb_s("ai", "everyone", "false"),
                ),
                self.opt(
                    self.t("所有成員", "所有成员", "Everyone"),
                    everyone,
                    self.cb_s("ai", "everyone", "true"),
                ),
            ],
        ];
        // Who counts as a newcomer matters only while newcomers alone are
        // reviewed.
        if !everyone {
            rows.push(self.presets(
                Some(self.t("新人天數", "新人天数", "Days")),
                "ai",
                "newbie_days",
                &[
                    (0, self.t("不看", "不看", "Off")),
                    (1, "1"),
                    (3, "3"),
                    (7, "7"),
                ],
            ));
            rows.push(self.presets(
                Some(self.t("新人則數", "新人条数", "Messages")),
                "ai",
                "newbie_messages",
                &[
                    (0, self.t("不看", "不看", "Off")),
                    (5, "5"),
                    (10, "10"),
                    (20, "20"),
                ],
            ));
        }
        rows.extend([
            self.presets(
                Some(self.t("刪除門檻", "删除门槛", "Delete")),
                "ai",
                "delete_score",
                &[(50, "50"), (65, "65"), (80, "80")],
            ),
            // A caption with the value now, then the choices (as 防洪排隊's
            // rows: a label cell beside five choices is cut short on a
            // phone). 90 since 10-05, the owner's 「百分之90以上自助解封」.
            vec![
                self.heading(
                    &self
                        .t("禁言門檻：{v} ⬇️", "禁言门槛：{v} ⬇️", "Mute from: {v} ⬇️")
                        .replace("{v}", &mute_text),
                ),
            ],
            self.presets(
                None,
                "ai",
                "mute_score",
                &[
                    (75, "75"),
                    (85, "85"),
                    (90, "90"),
                    (95, "95"),
                    (101, self.t("不禁言", "不禁言", "Never")),
                ],
            ),
            vec![
                self.heading(
                    &self
                        .t(
                            "永久禁言門檻：{v} ⬇️",
                            "永久禁言门槛：{v} ⬇️",
                            "Mute for good from: {v} ⬇️",
                        )
                        .replace("{v}", &forever_text),
                ),
            ],
            {
                // A typed score that is no preset shows on ✏️, ticked.
                let presets = [
                    (101, self.t("不啟用", "不启用", "Off")),
                    (95, "95"),
                    (98, "98"),
                ];
                let mut row = self.presets(None, "ai", "forever_score", &presets);
                row.push(if presets.iter().any(|(preset, _)| *preset == forever) {
                    Self::act(
                        "✏️",
                        self.t("自訂", "自定义", "Custom"),
                        self.cb_f("ai", "forever_score"),
                    )
                } else {
                    self.opt(
                        &format!("✏️ {forever}"),
                        true,
                        self.cb_f("ai", "forever_score"),
                    )
                });
                row
            },
            // 10-06, the user: 「95 以上直接封禁出群，不能再進」.
            vec![self.check(
                self.t(
                    "達門檻封禁出群（不能再進群）",
                    "达门槛封禁出群（不能再进群）",
                    "Ban at that score (no coming back)",
                ),
                "ai",
                "forever_ban",
            )],
            self.presets(
                Some(self.t("禁言時長", "禁言时长", "Mute for")),
                "ai",
                "mute_seconds",
                &[
                    (3600, self.t("1小時", "1小时", "1h")),
                    (86400, self.t("1天", "1天", "1d")),
                    (7 * 86400, self.t("7天", "7天", "7d")),
                    (365 * 86400, self.t("365天", "365天", "365d")),
                ],
            ),
            vec![
                self.check(self.t("攔截通知", "拦截通知", "Notice"), "ai", "notice"),
                self.check(
                    self.t("自助解封", "自助解封", "Self-service"),
                    "ai",
                    "appeal",
                ),
            ],
            // 10-05 業主: 有頭銜的人不審核 (as 色情檢測's 有頭銜不處理).
            vec![self.check(
                self.t("有頭銜不審核", "有头衔不审核", "Skip titled members"),
                "ai",
                "skip_titled",
            )],
            // ✏️ takes any value in range: 1–10 rounds, 1–1440 minutes.
            {
                let mut row = self.presets(
                    Some(self.t("輪數", "轮数", "Tries")),
                    "ai",
                    "appeal_rounds",
                    &[(1, "1"), (3, "3"), (5, "5")],
                );
                row.push(ui::button("✏️", self.cb_f("ai", "appeal_rounds")));
                row
            },
            {
                let mut row = self.presets(
                    Some(self.t("冷卻分鐘", "冷却分钟", "Wait min")),
                    "ai",
                    "appeal_cooldown_minutes",
                    &[(5, "5"), (10, "10"), (30, "30"), (60, "60")],
                );
                row.push(ui::button("✏️", self.cb_f("ai", "appeal_cooldown_minutes")));
                row
            },
            // 自助解封期限 (10-05): no limit unless the group sets one.
            vec![
                self.heading(
                    &self
                        .t(
                            "自助解封期限：{v} ⬇️",
                            "自助解封期限：{v} ⬇️",
                            "Self-service within: {v} ⬇️",
                        )
                        .replace("{v}", &deadline_text),
                ),
            ],
            {
                let presets = [
                    (0, self.t("不限", "不限", "No limit")),
                    (3600, self.t("1小時", "1小时", "1h")),
                    (86400, self.t("24小時", "24小时", "24h")),
                ];
                let mut row = self.presets(None, "ai", "appeal_deadline", &presets);
                row.push(if presets.iter().any(|(preset, _)| *preset == deadline) {
                    Self::act(
                        "✏️",
                        self.t("自訂", "自定义", "Custom"),
                        self.cb_f("ai", "appeal_deadline"),
                    )
                } else {
                    self.opt(
                        &format!("✏️ {deadline_text}"),
                        true,
                        self.cb_f("ai", "appeal_deadline"),
                    )
                });
                row
            },
            {
                let mut row = self.presets(
                    Some(self.t("卡片秒數", "卡片秒数", "Card s")),
                    "ai",
                    "card_seconds",
                    &[(0, "0"), (30, "30"), (60, "60"), (300, "300")],
                );
                row.push(ui::button("✏️", self.cb_f("ai", "card_seconds")));
                row
            },
            vec![Self::act(
                "✏️",
                self.t("測試關鍵字", "测试关键词", "Test word"),
                self.cb_f("ai", "test_word"),
            )],
            // 10-13, the user: 「各群開關，預設開」.
            vec![self.check(
                self.t(
                    "測到廣告直接處置",
                    "测到广告直接处置",
                    "A test acts on an ad",
                ),
                "ai",
                "test_acts",
            )],
            self.back(),
        ]);
        Ok(self.menu(text, rows))
    }
    /// AI 助手 (09-28): members @mention the bot to ask. The page says the
    /// owners' AI chat it runs on, how members ask, the limits and the
    /// extras; 「更多」 has the rest and clearing the conversations.
    async fn aichat(&mut self) -> Result<Effect> {
        self.load(&["aichat"]).await?;
        if self.sub == Some("more") {
            return Ok(self.aichat_more());
        }
        let (service, _) =
            crate::moderation::ai::service_config(self.db, &self.scope.tenant).await?;
        let status = self.t("狀態", "状态", "Status");
        let mut lines = vec![self.state_line(status, self.flag("aichat", "enabled"))];
        lines.push(format!(
            "{}: {}",
            self.t(
                "AI 總開關（業主）",
                "AI 总开关（业主）",
                "AI switch (owners)"
            ),
            if service.ready() {
                self.on_off(true)
            } else if service.filled() {
                self.on_off(false)
            } else {
                format!(
                    "⚠️ {}",
                    self.t("尚未填入 API", "尚未填入 API", "no API filled in")
                )
            }
        ));
        lines.push(format!(
            "{}: {}",
            self.t("聊天模型", "聊天模型", "Chat model"),
            if service.chat_model.is_empty() {
                self.t("未設定", "未设置", "not set").to_owned()
            } else {
                lang::escape_html(&service.chat_model)
            }
        ));
        if !service.chat_ready() {
            lines.push(
                self.t(
                    "業主私聊發 /ai 填入 API（服務位址與金鑰）、設定聊天模型並開啟總開關後，這裡才能開啟；總開關關閉、聊天模型清空或聊天額度為 0 時，本群的 AI 助手暫停。",
                    "业主私聊发 /ai 填入 API（服务地址与密钥）、设置聊天模型并开启总开关后，这里才能开启；总开关关闭、聊天模型清空或聊天额度为 0 时，本群的 AI 助手暂停。",
                    "This switch works once the owner fills in the API (address and key) with /ai in private chat, sets a chat model and switches AI on; while that is off, the chat model is blank or the chat limit is 0, the AI assistant pauses here.",
                )
                .to_owned(),
            );
        }
        let per_day = match self.int("aichat", "user_daily") {
            0 => self
                .t("每人每天不限", "每人每天不限", "no daily limit")
                .to_owned(),
            n => self
                .t("每人每天 {n} 次", "每人每天 {n} 次", "{n} a day each")
                .replace("{n}", &n.to_string()),
        };
        let words: Vec<String> = self
            .v("aichat", "fortune_words")
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|w| format!("「{}」", lang::escape_html(w)))
                    .collect()
            })
            .unwrap_or_default();
        let stickers = self.v("aichat", "stickers").as_array().map_or(0, Vec::len);
        let prompt = self.string("aichat", "prompt");
        lines.extend([
            String::new(),
            format!(
                "{}: {}",
                self.t("@機器人時回答", "@机器人时回答", "Answer when @mentioned"),
                Self::yes_no(self.flag("aichat", "mention"))
            ),
            // 10-04 (the 業主): a reply to the AI's answer goes on from it.
            format!(
                "├ {}: {}",
                self.t(
                    "回覆 AI 的回答時接著回答（不用再 @）",
                    "回复 AI 的回答时接着回答（不用再 @）",
                    "Answer a reply to the AI's answer (no @ needed)"
                ),
                Self::yes_no(self.flag("aichat", "reply"))
            ),
            format!(
                "├ {}: {}",
                self.t("誰能用", "谁能用", "Who"),
                if self.string("aichat", "who") == "admins" {
                    self.t("僅管理員", "仅管理员", "administrators")
                } else {
                    self.t("所有人", "所有人", "everyone")
                }
            ),
            format!(
                "├ {}: {} · {} · {per_day}",
                self.t("頻率", "频率", "Limits"),
                self.t(
                    "每人每分鐘 {n} 次",
                    "每人每分钟 {n} 次",
                    "{n} a minute each"
                )
                .replace("{n}", &self.int("aichat", "user_limit").to_string()),
                self.t(
                    "全群每分鐘 {n} 次",
                    "全群每分钟 {n} 次",
                    "{n} a minute in all"
                )
                .replace("{n}", &self.int("aichat", "group_limit").to_string()),
            ),
            format!(
                "├ {}: {}",
                self.t("串流顯示", "串流显示", "Streaming"),
                Self::yes_no(self.flag("aichat", "stream"))
            ),
            format!(
                "├ {}: {}（{}）",
                self.t("貼紙與骰子", "贴纸与骰子", "Stickers and dice"),
                Self::yes_no(self.flag("aichat", "interactions")),
                self.t("貼紙庫 {n} 張", "贴纸库 {n} 张", "{n} stickers")
                    .replace("{n}", &stickers.to_string())
            ),
            format!(
                "└ {}: {}（{}{} {}）",
                self.t("每日抽籤", "每日抽签", "Daily fortune"),
                Self::yes_no(self.flag("aichat", "fortune")),
                self.t("發", "发", "send "),
                words.join(""),
                self.t("或 /cq", "或 /cq", "or /cq")
            ),
            format!(
                "{}: {}",
                self.t("提示詞", "提示词", "Prompt"),
                if prompt.trim().is_empty() {
                    self.t("預設（中性）", "默认（中性）", "default (neutral)")
                        .to_owned()
                } else {
                    let head: String = prompt.chars().take(40).collect();
                    format!(
                        "「{}」{}",
                        lang::escape_html(&head),
                        if prompt.chars().count() > 40 {
                            "⋯"
                        } else {
                            ""
                        }
                    )
                }
            ),
            String::new(),
            self.t(
                "和其他功能的口令相同時，以其他功能為準。",
                "和其他功能的口令相同时，以其他功能为准。",
                "Where another feature's words match, that feature answers.",
            )
            .to_owned(),
        ]);
        let text = self.header(
            "aichat",
            self.t("AI 助手", "AI 助手", "AI assistant"),
            Some(self.t(
                "群友 @機器人 提問，AI 在群裡用文字回答；回覆 AI 的回答可以接著問，不用再 @。也可以開每日抽籤。",
                "群友 @机器人 提问，AI 在群里用文字回答；回复 AI 的回答可以接着问，不用再 @。也可以开每日抽签。",
                "Members @mention the bot to ask; the AI answers in the group, and a reply to its answer goes on without another @. A daily fortune can be switched on too.",
            )),
            &lines,
        );
        let chat = self.scope.chat;
        let rows = vec![
            self.switch(status, "aichat", "enabled"),
            self.choice(
                Some(self.t("誰能用", "谁能用", "Who")),
                "aichat",
                "who",
                &[
                    ("all", self.t("所有人", "所有人", "Everyone")),
                    ("admins", self.t("僅管理員", "仅管理员", "Admins")),
                ],
            ),
            vec![
                self.check(
                    self.t("@機器人", "@机器人", "@mention"),
                    "aichat",
                    "mention",
                ),
                Self::act(
                    "✏️",
                    self.t("提示詞", "提示词", "Prompt"),
                    self.cb_f("aichat", "prompt"),
                ),
            ],
            // 10-04: on unless the group turns it off.
            vec![self.check(
                self.t("回覆 AI 接著問", "回复 AI 接着问", "Reply to go on"),
                "aichat",
                "reply",
            )],
            vec![
                self.check(
                    self.t("串流顯示", "串流显示", "Streaming"),
                    "aichat",
                    "stream",
                ),
                self.check(
                    self.t("貼紙與骰子", "贴纸与骰子", "Stickers, dice"),
                    "aichat",
                    "interactions",
                ),
            ],
            vec![
                self.check(
                    self.t("每日抽籤", "每日抽签", "Fortune"),
                    "aichat",
                    "fortune",
                ),
                Self::act(
                    "✏️",
                    self.t("抽籤關鍵詞", "抽签关键词", "Fortune words"),
                    self.cb_f("aichat", "fortune_words"),
                ),
            ],
            self.presets(
                Some(self.t("每人/分", "每人/分", "Each/min")),
                "aichat",
                "user_limit",
                &[(1, "1"), (3, "3"), (5, "5"), (10, "10")],
            ),
            self.presets(
                Some(self.t("全群/分", "全群/分", "Group/min")),
                "aichat",
                "group_limit",
                &[(5, "5"), (8, "8"), (15, "15"), (30, "30")],
            ),
            vec![
                Self::act(
                    "🖼",
                    self.t("貼紙庫", "贴纸库", "Stickers"),
                    format!("aic:{chat}:stk"),
                ),
                self.more(),
            ],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }
    /// AI 助手 · 更多: the daily limit, the memory, the answer's length and
    /// deletion, and clearing the group's conversations.
    fn aichat_more(&self) -> Effect {
        let after = self.int("aichat", "delete_after");
        let presets = [60, 300, 600];
        let lines = vec![
            format!(
                "{}: {}",
                self.t("每人每天", "每人每天", "Each a day"),
                match self.int("aichat", "user_daily") {
                    0 => self.t("不限", "不限", "no limit").to_owned(),
                    n => format!("{n} {}", self.t("次", "次", "questions")),
                }
            ),
            format!(
                "{}: {}",
                self.t("對話記憶", "对话记忆", "Memory"),
                match self.int("aichat", "context_turns") {
                    0 => self.t("不記", "不记", "none").to_owned(),
                    n => self
                        .t(
                            "最近 {n} 輪 · {m} 分鐘內",
                            "最近 {n} 轮 · {m} 分钟内",
                            "last {n} rounds · within {m} min",
                        )
                        .replace("{n}", &n.to_string())
                        .replace("{m}", &self.int("aichat", "context_minutes").to_string()),
                }
            ),
            format!(
                "{}: {}",
                self.t("回答字數", "回答字数", "Answer length"),
                self.t("{n} 字以內", "{n} 字以内", "up to {n} characters")
                    .replace("{n}", &self.int("aichat", "max_chars").to_string())
            ),
            format!(
                "{}: {}",
                self.t("自動刪除", "自动删除", "Delete answers"),
                match after {
                    0 => self.t("否", "否", "No").to_owned(),
                    after => format!(
                        "{} {}",
                        self.t("發出後", "发出后", "after"),
                        self.duration(after)
                    ),
                }
            ),
        ];
        let text = self.header(
            "aichat",
            self.t("AI 助手 · 更多", "AI 助手 · 更多", "AI assistant · More"),
            Some(self.t(
                "AI 對話記憶最多保存 24 小時（到期自動清除，關掉也一樣），只用於上下文和頻率計算。",
                "AI 对话记忆最多保存 24 小时（到期自动清除，关掉也一样），只用于上下文和频率计算。",
                "The AI's memory of conversations is kept 24 hours at most (cleared when due, on or off), only for context and the limits.",
            )),
            &lines,
        );
        let rows = vec![
            self.presets(
                Some(self.t("每人每天", "每人每天", "Each/day")),
                "aichat",
                "user_daily",
                &[
                    (0, self.t("不限", "不限", "Any")),
                    (10, "10"),
                    (20, "20"),
                    (50, "50"),
                ],
            ),
            self.presets(
                Some(self.t("記憶輪數", "记忆轮数", "Rounds")),
                "aichat",
                "context_turns",
                &[
                    (0, self.t("不記", "不记", "None")),
                    (3, "3"),
                    (5, "5"),
                    (10, "10"),
                ],
            ),
            self.presets(
                Some(self.t("記憶時長", "记忆时长", "Memory")),
                "aichat",
                "context_minutes",
                &[
                    (10, self.t("10分", "10分", "10m")),
                    (30, self.t("30分", "30分", "30m")),
                    (60, self.t("1小時", "1小时", "1h")),
                    (1440, self.t("1天", "1天", "1d")),
                ],
            ),
            self.presets(
                Some(self.t("回答字數", "回答字数", "Length")),
                "aichat",
                "max_chars",
                &[(100, "100"), (300, "300"), (800, "800")],
            ),
            self.presets(
                Some(self.t("自動刪除", "自动删除", "Delete")),
                "aichat",
                "delete_after",
                &[
                    (0, self.t("否", "否", "No")),
                    (presets[0], self.t("1分", "1分", "1m")),
                    (presets[1], self.t("5分", "5分", "5m")),
                    (presets[2], self.t("10分", "10分", "10m")),
                ],
            ),
            // A typed time (to the second) shows here, ticked.
            vec![if after > 0 && !presets.contains(&after) {
                self.opt(
                    &format!(
                        "✏️ {}（{}）",
                        self.t("自訂", "自定义", "Custom"),
                        self.duration(after)
                    ),
                    true,
                    self.cb_f("aichat", "delete_after"),
                )
            } else {
                Self::act(
                    "✏️",
                    self.t("自訂刪除時間", "自定义删除时间", "Custom delete time"),
                    self.cb_f("aichat", "delete_after"),
                )
            }],
            vec![Self::act(
                "🧹",
                self.t("清空對話記憶", "清空对话记忆", "Clear conversations"),
                format!("aic:{}:forget", self.scope.chat),
            )],
            self.back(),
        ];
        self.menu(text, rows)
    }
    /// 色情檢測 (09-28): the owners' AI looks at pictures, stickers and video
    /// covers. The page says whether the owners' vision works, the
    /// sensitivity, the penalty, what is looked at and today's counts; the
    /// penalty and the notice's lifetime have their sub-pages (as anti-spam).
    async fn nsfw(&mut self) -> Result<Effect> {
        use crate::moderation::{ai, nsfw};
        self.load(&["nsfw"]).await?;
        let title = self.t("色情檢測", "色情检测", "NSFW check");
        match self.sub {
            Some("pen") => {
                let text = self.header("nsfw", title, None, &[self.penalty_line("nsfw")]);
                let mut rows = self.penalty_rows("nsfw");
                rows.push(self.back());
                return Ok(self.menu(text, rows));
            }
            Some("notice") => return self.notice_page("nsfw", title),
            _ => {}
        }
        let (service, _) = ai::service_config(self.db, &self.scope.tenant).await?;
        let usage = nsfw::usage_today(self.db, self.scope, crate::db::now()).await?;
        let status = self.t("狀態", "状态", "Status");
        let mut lines = vec![self.state_line(status, self.flag("nsfw", "enabled"))];
        lines.push(format!(
            "{}: {}",
            self.t("AI 看圖（業主）", "AI 看图（业主）", "AI vision (owners)"),
            if service.vision_ready() {
                format!(
                    "{} · {}",
                    self.on_off(true),
                    lang::escape_html(&service.vision_model)
                )
            } else if !service.filled() {
                format!(
                    "⚠️ {}",
                    self.t("尚未填入 API", "尚未填入 API", "no API filled in")
                )
            } else if service.vision_model.is_empty() {
                format!(
                    "⚠️ {}",
                    self.t("未設定看圖模型", "未设置看图模型", "no vision model")
                )
            } else if service.vision_daily_limit <= 0 {
                format!(
                    "⚠️ {}",
                    self.t(
                        "看圖已暫停（/ai 填了 0）",
                        "看图已暂停（/ai 填了 0）",
                        "vision is paused (0 in /ai)"
                    )
                )
            } else {
                self.on_off(false)
            }
        ));
        if !service.vision_ready() {
            lines.push(
                self.t(
                    "業主私聊發 /ai 填入 API（服務位址與金鑰）、設定看圖模型並開啟總開關後，這裡才能開啟；總開關關閉、看圖模型清空或看圖額度為 0 時，本群的色情檢測暫停。",
                    "业主私聊发 /ai 填入 API（服务地址与密钥）、设置看图模型并开启总开关后，这里才能开启；总开关关闭、看图模型清空或看图额度为 0 时，本群的色情检测暂停。",
                    "This switch works once the owner fills in the API (address and key) with /ai in private chat, sets a vision model and switches AI on; while that is off, the vision model is blank or its limit is 0, the check pauses here.",
                )
                .to_owned(),
            );
        }
        let threshold = self.int("nsfw", "threshold");
        lines.extend([
            String::new(),
            format!(
                "{}: {}（{}）",
                self.t("靈敏度", "灵敏度", "Sensitivity"),
                self.sensitivity(threshold),
                self.t(
                    "分數達 {n}% 即處置",
                    "分数达 {n}% 即处置",
                    "acts from a score of {n}%"
                )
                .replace("{n}", &threshold.to_string())
            ),
            self.penalty_line("nsfw"),
            format!(
                "{}: {}",
                self.t("刪除提醒", "删除提醒", "Delete notices"),
                self.seconds_label(self.int("nsfw", "notice_after"))
            ),
            format!(
                "{}: {}",
                self.t("攔截通知", "拦截通知", "Notice"),
                self.on_off(self.flag("nsfw", "notice"))
            ),
            format!(
                "{}: {}",
                self.t("延後刪除", "延后删除", "Removal delay"),
                match self.int("nsfw", "delete_after") {
                    0 => self.t("立刻", "立刻", "at once").to_owned(),
                    after => self.duration(after),
                }
            ),
            format!(
                "{}: {}",
                self.t("有頭銜不處理", "有头衔不处理", "Titled members skipped"),
                self.on_off(self.flag("nsfw", "skip_titled"))
            ),
            format!("{}:", self.t("檢查範圍", "检查范围", "Looked at")),
            format!(
                "├ {} {}",
                self.t("圖片", "图片", "Pictures"),
                Self::yes_no(self.flag("nsfw", "photos"))
            ),
            format!(
                "├ {} {}",
                self.t("貼紙", "贴纸", "Stickers"),
                Self::yes_no(self.flag("nsfw", "stickers"))
            ),
            format!(
                "└ {} {}",
                self.t(
                    "影片與 GIF（封面）",
                    "视频与 GIF（封面）",
                    "Videos and GIFs (cover)"
                ),
                Self::yes_no(self.flag("nsfw", "videos"))
            ),
            format!(
                "{}: {}",
                self.t("今日", "今日", "Today"),
                self.t(
                    "已檢查 {c} 張 · 攔截 {b} · 略過 {s} · 失敗 {f}（不限張數）",
                    "已检查 {c} 张 · 拦截 {b} · 略过 {s} · 失败 {f}（不限张数）",
                    "{c} checked · {b} removed · {s} skipped · {f} failed (no daily limit)"
                )
                .replace("{c}", &usage.checks.to_string())
                .replace("{b}", &usage.blocked.to_string())
                .replace("{s}", &usage.skipped.to_string())
                .replace("{f}", &usage.failed.to_string())
            ),
            String::new(),
            // 09-30: every picture, the exempt ones too; failures tried again.
            self.t(
                "管理員、白名單和頻道轉發的圖也檢查：判定色情只刪除、不處罰。「有頭銜不處理」開啟時，有 Telegram 自帶頭銜（管理員頭銜或成員標籤）的人發的圖完全不檢查。「延後刪除」設了時間，色情內容會等到時間才刪，警告、處罰和通知也在那時一起做。AI 沒回應時會再試（最多 3 次）。群主和授權名單裡的人回覆圖片發「測圖」可測試判讀。",
                "管理员、白名单和频道转发的图也检查：判定色情只删除、不处罚。「有头衔不处理」开启时，有 Telegram 自带头衔（管理员头衔或成员标签）的人发的图完全不检查。「延后删除」设了时间，色情内容会等到时间才删，警告、处罚和通知也在那时一起做。AI 没回应时会再试（最多 3 次）。群主和授权名单里的人回复图片发「测图」可测试判读。",
                "Administrators', whitelisted members' and the channel's pictures are checked too: explicit ones are removed, nobody punished. With 'Titled members skipped' on, pictures from anyone with Telegram's own title (an administrator's title or a member's tag) are not checked at all. With a removal delay, explicit content goes once the time is up, and the warning, penalty and notice come then too. A failed look is tried again (three tries). The owner and authorized people reply 测图 to a picture to test it.",
            )
            .to_owned(),
        ]);
        let text = self.header(
            "nsfw",
            title,
            Some(self.t(
                "AI 看群裡的圖片、貼紙和影片封面，判定為色情就刪除並處罰。圖片會送到業主設定的 AI 服務判讀。",
                "AI 看群里的图片、贴纸和视频封面，判定为色情就删除并处罚。图片会送到业主设置的 AI 服务判读。",
                "AI looks at the group's pictures, stickers and video covers and removes and punishes explicit ones. Pictures go to the owners' AI service to be judged.",
            )),
            &lines,
        );
        let rows = vec![
            self.switch(status, "nsfw", "enabled"),
            self.presets(
                Some(self.t("靈敏度", "灵敏度", "Level")),
                "nsfw",
                "threshold",
                &[
                    (60, self.sensitivity(60)),
                    (70, self.sensitivity(70)),
                    (80, self.sensitivity(80)),
                    (90, self.sensitivity(90)),
                ],
            ),
            vec![
                self.check(self.t("圖片", "图片", "Pictures"), "nsfw", "photos"),
                self.check(self.t("貼紙", "贴纸", "Stickers"), "nsfw", "stickers"),
                self.check(
                    self.t("影片/GIF", "视频/GIF", "Video/GIF"),
                    "nsfw",
                    "videos",
                ),
            ],
            vec![
                Self::act(
                    "⚙",
                    self.t("懲罰", "惩罚", "Penalty"),
                    self.cb_m(Some("pen")),
                ),
                Self::act(
                    "🗑",
                    self.t("刪除提醒", "删除提醒", "Delete notices"),
                    self.cb_m(Some("notice")),
                ),
            ],
            vec![self.check(self.t("攔截通知", "拦截通知", "Notice"), "nsfw", "notice")],
            // 10-03 業主: 延後刪除 (any number of seconds, typed) and 有頭銜不處理.
            vec![Self::act(
                "⏱",
                self.t("延後刪除時間", "延后删除时间", "Removal delay"),
                self.cb_f("nsfw", "delete_after"),
            )],
            vec![self.check(
                self.t("有頭銜不處理", "有头衔不处理", "Skip titled members"),
                "nsfw",
                "skip_titled",
            )],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }
    /// 色情檢測's threshold by name: 60 高, 70 較高, 80 標準, 90 寬鬆.
    fn sensitivity(&self, threshold: i64) -> &'static str {
        match threshold {
            60 => self.t("高", "高", "High"),
            70 => self.t("較高", "较高", "Raised"),
            80 => self.t("標準", "标准", "Standard"),
            90 => self.t("寬鬆", "宽松", "Lenient"),
            _ => self.t("自訂", "自定义", "Custom"),
        }
    }
    fn spam_whitelist(&self) -> Result<Effect> {
        let ids: Vec<String> = self
            .v("cleanup", "whitelist")
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_i64())
                    .map(|v| v.to_string())
                    .collect()
            })
            .unwrap_or_default();
        let mut lines = vec![];
        if ids.is_empty() {
            lines.push(
                self.t(
                    "暫無白名單用戶",
                    "暂无白名单用户",
                    "No whitelisted users yet",
                )
                .to_owned(),
            );
        } else {
            lines.push(format!(
                "{}: {}",
                self.t("白名單用戶", "白名单用户", "Whitelisted"),
                ids.len()
            ));
            lines.push(format!(
                "<code>{}</code>",
                ids.iter().take(50).cloned().collect::<Vec<_>>().join("\n")
            ));
        }
        lines.push(String::new());
        lines.push(format!(
            "{}: {}／{}: {}",
            self.t("群內加白關鍵字", "群内加白关键词", "Whitelist keyword"),
            lang::escape_html(&self.string("cleanup", "whitelist_word")),
            self.t("移白關鍵字", "移白关键词", "Remove keyword"),
            lang::escape_html(&self.string("cleanup", "unwhitelist_word"))
        ));
        lines.push(
            self.t(
                "白名單只收成員；頻道身分、匿名管理員與 Telegram 系統帳號不能加白。",
                "白名单只收成员；频道身份、匿名管理员与 Telegram 系统账号不能加白。",
                "The whitelist takes members only; channel identities, anonymous administrators and Telegram's system accounts can't be added.",
            )
            .to_owned(),
        );
        let text = self.header(
            "star",
            self.t("白名單", "白名单", "Whitelist"),
            // What the list passes its members by is the group's to say,
            // rule by rule (10-10, 第三組: 「可以根據設定，豁免一些或全部的
            // 規矩規範」). Until then it was the cleanup and, since 10-04,
            // the daily limit on reactions: those two start on.
            Some(self.t(
                "白名單上的人沒有操作權，只是下面打勾的規則不罰他。媒體與連結清理包含屏蔽媒體、貼紙、表情、刪除連結與內置連結、連結封鎖、媒體定時刪除。色情檢測沒打勾時，他的圖照掃，違規只刪不罰。\n管理員不用加白：其他規則本來就放過管理員；只有媒體定時刪除連管理員和群主的媒體也刪，要留就把他加白。",
                "白名单上的人没有操作权，只是下面打勾的规则不罚他。媒体与链接清理包含屏蔽媒体、贴纸、表情、删除链接与内置链接、链接封锁、媒体定时删除。色情检测没打勾时，他的图照扫，违规只删不罚。\n管理员不用加白：其他规则本来就放过管理员；只有媒体定时删除连管理员和群主的媒体也删，要留就把他加白。",
                "Whitelisted members have no right to operate the bot: the rules ticked below pass them by, and nothing else. Media and link cleanup covers media, stickers, emoji, links and hidden links, the link lockdown and the timed media deletion. With the NSFW check unticked their pictures are still looked at, and an explicit one is removed without a penalty.\nAdministrators need no entry: the other rules spare them already. Only the timed media deletion removes administrators' and the owner's media too; list them to keep theirs.",
            )),
            &lines,
        );
        let mut rows = vec![
            vec![
                Self::act(
                    "✏️",
                    self.t("編輯白名單", "编辑白名单", "Edit whitelist"),
                    self.cb_f("cleanup", "whitelist"),
                ),
                Self::act(
                    "🗑",
                    self.t("清空", "清空", "Clear"),
                    self.cb_p("cleanup", "whitelist", "-"),
                ),
            ],
            vec![
                Self::act(
                    "✏️",
                    self.t("加白關鍵字", "加白关键词", "Whitelist keyword"),
                    self.cb_f("cleanup", "whitelist_word"),
                ),
                Self::act(
                    "✏️",
                    self.t("移白關鍵字", "移白关键词", "Remove keyword"),
                    self.cb_f("cleanup", "unwhitelist_word"),
                ),
            ],
        ];
        // The rules the list passes by, two a row; a click switches one.
        let checks: Vec<Value> = WHITELIST_RULES
            .iter()
            .map(|(field, tw, cn, en)| self.check(self.t(tw, cn, en), "cleanup", field))
            .collect();
        rows.extend(checks.chunks(2).map(<[Value]>::to_vec));
        // Back to the page it was opened from: 反垃圾, or 控制權限 (10-08).
        rows.push(self.back_for(self.key));
        Ok(self.menu(text, rows))
    }
    /// 控制權限 (10-08; the 业主's screenshot of the reference bot's 控制权限
    /// button, and the user: 「把各種不同複雜的羣組權限管理功能統一集成到這個
    /// 按鈕裡頭來」): who may do what in this group, top to bottom, with each
    /// list a button away. Since 10-10 it reads as 人群權限分組 has it
    /// (`standing`): the right to operate the bot comes from its owners
    /// alone, through one 授權名單 for the whole bot; the group's own are
    /// 處置權限名單, 白名單 and the card callers.
    async fn access(&mut self) -> Result<Effect> {
        self.load(&["cleanup", "linkblock", "card"]).await?;
        if self.sub == Some("wl") {
            return self.spam_whitelist();
        }
        let chat = self.scope.chat;
        let tenant = self.scope.tenant.as_str();
        // A bot nobody owns is each group's creator's (`standing`).
        let owned = !super::standing::owners(self.db, tenant).await?.is_empty();
        let operators = super::operators::list(self.db, tenant).await?.len();
        let moderators = crate::moderation::moderators::list(self.db, self.scope)
            .await?
            .len();
        let whitelist = self
            .v("cleanup", "whitelist")
            .as_array()
            .map_or(0, Vec::len);
        let callers = self
            .v("card", "trigger_users")
            .as_array()
            .map_or(0, Vec::len);
        let exempted = WHITELIST_RULES
            .iter()
            .filter(|(field, ..)| self.flag("cleanup", field))
            .count();
        let people = self.t("人", "人", "listed");
        let mut lines = vec![];
        if owned {
            lines.push(format!(
                "👑 <b>{}</b>：{}",
                self.t("業主", "业主", "Bot owners"),
                self.t(
                    "全部；授權名單也只有業主能改",
                    "全部；授权名单也只有业主能改",
                    "everything; the authorized list is theirs alone to change",
                )
            ));
            lines.push(format!(
                "👥 <b>{}</b>（{operators} {people}）：{}",
                self.t("授權名單", "授权名单", "Authorized list"),
                self.t(
                    "業主授權的管理員，整台機器人一份。業主建的群可以操作機器人（設定面板、指令、口令、下面的名單）；別人建的群，要先被那個群設為管理員",
                    "业主授权的管理员，整台机器人一份。业主建的群可以操作机器人（设置面板、指令、口令、下面的名单）；别人建的群，要先被那个群设为管理员",
                    "the people the owners authorized, one list for the whole bot. They operate it in the owners' groups (the panel, the commands and words, the lists below); in anyone else's group once it made them an administrator",
                )
            ));
        } else {
            lines.push(format!(
                "👑 <b>{}</b>：{}",
                self.t("群主", "群主", "Group owner"),
                self.t(
                    "全部（這台機器人沒有設定業主，每個群由群主自己管；要授權別人，得先設定業主）",
                    "全部（这台机器人没有设置业主，每个群由群主自己管；要授权别人，得先设置业主）",
                    "everything (this bot names no owner, so each group is its creator's; listing others needs an owner)",
                )
            ));
        }
        lines.push(format!(
            "🛡 <b>{}</b>：{}",
            self.t(
                "Telegram 管理員",
                "Telegram 管理员",
                "Telegram administrators"
            ),
            self.t(
                "不能操作機器人；群裡的規則不罰他，別人也不能處置他",
                "不能操作机器人；群里的规则不罚他，别人也不能处置他",
                "no right to operate the bot; the rules spare them, and nobody may act on them",
            )
        ));
        lines.push(format!(
            "⚖️ <b>{}</b>（{moderators} {people}）：{}",
            self.t("處置權限名單", "处置权限名单", "Moderator list"),
            self.t(
                "只能用回覆口令處置普通成員",
                "只能用回复口令处置普通成员",
                "the reply words only, on ordinary members",
            )
        ));
        lines.push(format!(
            "⭐ <b>{}</b>（{whitelist} {people}）：{}",
            self.t("白名單", "白名单", "Whitelist"),
            match self.language {
                "en" => format!("no right to operate; {exempted} of 8 rules pass them by"),
                "zh-CN" => format!("没有操作权；8 条规则里有 {exempted} 条不罚他"),
                _ => format!("沒有操作權；8 條規則裡有 {exempted} 條不罰他"),
            }
        ));
        lines.push(format!(
            "📣 <b>{}</b>：{}",
            self.t("名片呼叫", "名片呼叫", "Card callers"),
            if self.flag("card", "everyone_calls") {
                self.t("所有人都能叫", "所有人都能叫", "everyone")
                    .to_owned()
            } else {
                format!(
                    "{}（{callers} {people}）",
                    self.t(
                        "能操作機器人的人和呼叫名單",
                        "能操作机器人的人和呼叫名单",
                        "whoever operates the bot, and the callers list",
                    )
                )
            }
        ));
        lines.push(format!(
            "🚪 <b>{}</b>：{}",
            self.t("開門口令", "开门口令", "Opening the door"),
            if self.string("linkblock", "door_who") == "control" {
                self.t(
                    "能操作機器人的人",
                    "能操作机器人的人",
                    "whoever operates the bot",
                )
            } else if owned {
                self.t("僅業主", "仅业主", "the bot's owners only")
            } else {
                self.t("僅群主", "仅群主", "the group's owner only")
            }
        ));
        lines.push(String::new());
        lines.push(
            if owned {
                self.t(
                    "誰能改：授權名單只有業主（私聊 /admins，或在群裡回覆對方發 /addadmin）；處置權限名單、白名單、名片呼叫名單由業主和授權名單修改。",
                    "谁能改：授权名单只有业主（私聊 /admins，或在群里回复对方发 /addadmin）；处置权限名单、白名单、名片呼叫名单由业主和授权名单修改。",
                    "Who changes them: the authorized list, the bot's owners alone (/admins in private chat, or /addadmin in reply to someone in a group); the moderator list, the whitelist and the card callers, the owners and the authorized list.",
                )
            } else {
                self.t(
                    "誰能改：處置權限名單、白名單、名片呼叫名單由群主修改。",
                    "谁能改：处置权限名单、白名单、名片呼叫名单由群主修改。",
                    "Who changes them: the moderator list, the whitelist and the card callers, the group's owner.",
                )
            }
            .to_owned(),
        );
        let text = self.header(
            "permissions",
            self.t("控制權限", "控制权限", "Access control"),
            Some(self.t(
                "這個群誰能管機器人、誰能做什麼，都在這裡。授權名單整台機器人共用一份，其他名單每個群各自一份。",
                "这个群谁能管机器人、谁能做什么，都在这里。授权名单整台机器人共用一份，其他名单每个群各自一份。",
                "Who manages the bot in this group and who may do what. The authorized list is one for the whole bot; the other lists are each group's own.",
            )),
            &lines,
        );
        let mut rows = vec![];
        let moderators_button = Self::act(
            "⚖️",
            &format!(
                "{}（{moderators}）",
                self.t("處置權限名單", "处置权限名单", "Moderators")
            ),
            format!("mods:{chat}"),
        );
        if owned {
            rows.push(vec![
                Self::act(
                    "👥",
                    &format!(
                        "{}（{operators}）",
                        self.t("授權名單", "授权名单", "Authorized")
                    ),
                    format!("ops:{chat}"),
                ),
                moderators_button,
            ]);
        } else {
            rows.push(vec![moderators_button]);
        }
        rows.push(vec![
            Self::act(
                "⭐",
                &format!("{}（{whitelist}）", self.t("白名單", "白名单", "Whitelist")),
                self.cb_m(Some("wl")),
            ),
            Self::act(
                "📣",
                &format!(
                    "{}（{callers}）",
                    self.t("名片呼叫名單", "名片呼叫名单", "Card callers")
                ),
                format!("cardu:{chat}"),
            ),
        ]);
        rows.push(self.choice(
            Some(self.t("誰能開門", "谁能开门", "Who opens")),
            "linkblock",
            "door_who",
            &[
                (
                    "owner",
                    if owned {
                        self.t("僅業主", "仅业主", "Owners")
                    } else {
                        self.t("僅群主", "仅群主", "Owner")
                    },
                ),
                (
                    "control",
                    self.t("能操作的人", "能操作的人", "Whoever operates"),
                ),
            ],
        ));
        rows.push(self.back());
        Ok(self.menu(text, rows))
    }
    fn spam_more(&self) -> Result<Effect> {
        let domains: Vec<String> = self
            .v("spam", "allowed_domains")
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let lines = vec![
            format!(
                "{}: {}",
                self.t("洗版閾值", "刷屏阈值", "Flood threshold"),
                self.int("spam", "flood_limit")
            ),
            format!(
                "{}: {} {}",
                self.t("洗版計算秒數", "刷屏计算秒数", "Flood window"),
                self.int("spam", "flood_window"),
                self.t("秒", "秒", "s")
            ),
            format!(
                "{}: {}",
                self.t("提及人數上限", "提及人数上限", "Mention limit"),
                self.int("spam", "mentions_limit")
            ),
            format!(
                "{}: {}",
                self.t("清理延遲", "清理延迟", "Cleanup delay"),
                self.cleanup_delay()
            ),
            format!(
                "{}: {}",
                self.t("允許的網域", "允许的域名", "Allowed domains"),
                if domains.is_empty() {
                    self.t("無", "无", "none").to_owned()
                } else {
                    lang::escape_html(&domains.join(", "))
                }
            ),
        ];
        let mut lines = lines;
        lines.push(String::new());
        lines.extend(self.reply_moderation_lines());
        let text = self.header(
            "spam",
            self.t("反垃圾 · 更多", "反垃圾 · 更多", "Anti-spam · More"),
            None,
            &lines,
        );
        let rows = vec![
            self.presets(
                Some(self.t("洗版閾值", "刷屏阈值", "Flood")),
                "spam",
                "flood_limit",
                &[
                    (0, self.t("關", "关", "Off")),
                    (3, "3"),
                    (5, "5"),
                    (10, "10"),
                ],
            ),
            self.presets(
                Some(self.t("計算秒數", "计算秒数", "Window")),
                "spam",
                "flood_window",
                &[(10, "10"), (30, "30"), (60, "60")],
            ),
            self.presets(
                Some(self.t("提及上限", "提及上限", "Mentions")),
                "spam",
                "mentions_limit",
                &[
                    (0, self.t("關", "关", "Off")),
                    (3, "3"),
                    (5, "5"),
                    (10, "10"),
                ],
            ),
            self.presets(
                Some(self.t("清理延遲", "清理延迟", "Delay")),
                "cleanup",
                "after",
                &[
                    (0, self.t("立刻", "立刻", "Now")),
                    (15, "15s"),
                    (60, "1m"),
                    (300, "5m"),
                ],
            ),
            // Any delay to the second (09-29), as 自動刪除 takes it.
            vec![
                Self::act(
                    "✏️",
                    self.t("自訂清理延遲", "自定义清理延迟", "Custom delay"),
                    self.cb_f("cleanup", "after"),
                ),
                Self::act(
                    "✏️",
                    self.t("允許的網域", "允许的域名", "Allowed domains"),
                    self.cb_f("spam", "allowed_domains"),
                ),
            ],
        ];
        let mut rows = rows;
        rows.extend(self.reply_moderation_rows());
        rows.push(self.back_for("spam"));

        Ok(self.menu(text, rows))
    }

    async fn words(&mut self) -> Result<Effect> {
        self.load(&["words"]).await?;
        let list: Vec<String> = self
            .v("words", "words")
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        match self.sub {
            Some("pen") => {
                let text = self.header(
                    "words",
                    self.t("違禁詞", "违禁词", "Banned words"),
                    None,
                    &[self.penalty_line("words")],
                );
                let mut rows = self.penalty_rows("words");
                rows.push(self.back_for("words"));
                return Ok(self.menu(text, rows));
            }
            Some("notice") => {
                return self.notice_page("words", self.t("違禁詞", "违禁词", "Banned words"));
            }
            Some("list") => {
                let lines = if list.is_empty() {
                    vec![self.t("暫無詞條", "暂无词条", "No entries yet").to_owned()]
                } else {
                    vec![
                        format!("{}: {}", self.t("詞條", "词条", "Entries"), list.len()),
                        lang::escape_html(
                            &list
                                .iter()
                                .take(100)
                                .cloned()
                                .collect::<Vec<_>>()
                                .join("、"),
                        ),
                    ]
                };
                let text = self.header(
                    "words",
                    self.t("違禁詞列表", "违禁词列表", "Banned words"),
                    None,
                    &lines,
                );
                let rows = vec![
                    vec![
                        Self::act(
                            "✏️",
                            self.t("編輯全部", "编辑全部", "Edit all"),
                            self.cb_f("words", "words"),
                        ),
                        Self::act(
                            "🗑",
                            self.t("清空", "清空", "Clear"),
                            self.cb_p("words", "words", "-"),
                        ),
                    ],
                    vec![self.check(
                        self.t("區分英文字母大小寫", "区分英文字母大小写", "Case sensitive"),
                        "words",
                        "case_sensitive",
                    )],
                    self.back_for("words"),
                ];
                return Ok(self.menu(text, rows));
            }
            _ => {}
        }
        let lines = vec![
            self.state_line(
                self.t("狀態", "状态", "Status"),
                self.flag("words", "enabled"),
            ),
            self.penalty_line("words"),
            format!("{}: {}", self.t("詞條", "词条", "Entries"), list.len()),
            self.t(
                "私信通知：觸發違禁詞的人會收到私訊，說明訊息被刪除與處罰（警告、禁言、踢出等）；私訊不了就略過。",
                "私信通知：触发违禁词的人会收到私信，说明消息被删除与处罚（警告、禁言、踢出等）；私信不了就略过。",
                "Private notice: whoever trips a banned word is told privately that the message was removed and what followed (warning, mute, kick and so on); skipped when they cannot be messaged.",
            )
            .to_owned(),
        ];
        let text = self.header(
            "words",
            self.t("違禁詞", "违禁词", "Banned words"),
            None,
            &lines,
        );
        let rows = vec![
            self.switch(self.t("模式", "模式", "Mode"), "words", "enabled"),
            vec![Self::act(
                "⊕",
                self.t("新增", "新增", "Add"),
                self.cb_f("words", "words_add"),
            )],
            vec![Self::act(
                "📋",
                self.t("列表", "列表", "List"),
                self.cb_m(Some("list")),
            )],
            vec![
                Self::act(
                    "⚙",
                    self.t("懲罰", "惩罚", "Penalty"),
                    self.cb_m(Some("pen")),
                ),
                Self::act(
                    "🗑",
                    self.t("刪除提醒", "删除提醒", "Notices"),
                    self.cb_m(Some("notice")),
                ),
            ],
            vec![self.check(
                self.t("私信通知", "私信通知", "Private notice"),
                "words",
                "notify_private",
            )],
            self.back_for("words"),
        ];
        Ok(self.menu(text, rows))
    }

    async fn keywords(&mut self) -> Result<Effect> {
        self.load(&["kwreply"]).await?;
        let count: i64 = sqlx::query_scalar(&self.db.sql(
            "SELECT COUNT(*) FROM content_library WHERE tenant=? AND chat_id=? AND kind='kw' AND state<>'archived'",
        ))
        .bind(&self.scope.tenant)
        .bind(self.scope.chat)
        .fetch_one(&self.db.pool)
        .await?;
        let lines = vec![format!(
            "{}: {} {}",
            self.t("已設置", "已设置", "Configured"),
            count,
            self.t("條", "条", "replies")
        )];
        let text = self.header(
            "keywords",
            self.t("關鍵詞回覆", "关键词回复", "Keyword replies"),
            None,
            &lines,
        );
        let on = self.flag("kwreply", "enabled");
        let rows = vec![
            vec![self.heading(self.t("狀態:", "状态:", "Status:"))],
            vec![
                self.opt(
                    self.t("開啟", "开启", "On"),
                    on,
                    self.cb_s("kwreply", "enabled", "true"),
                ),
                self.opt(
                    self.t("關閉", "关闭", "Off"),
                    !on,
                    self.cb_s("kwreply", "enabled", "false"),
                ),
            ],
            vec![self.heading(self.t(
                "刪除訊息 (分鐘) ⬇️",
                "删除消息 (分钟) ⬇️",
                "Delete replies (min) ⬇️",
            ))],
            self.presets(
                None,
                "kwreply",
                "delete_after",
                &[
                    (0, self.t("否", "否", "No")),
                    (60, "1"),
                    (300, "5"),
                    (600, "10"),
                ],
            ),
            vec![self.check(
                self.t("刪除上一條", "删除上一条", "Delete previous"),
                "kwreply",
                "delete_previous",
            )],
            vec![Self::act(
                "✏️",
                self.t("關鍵詞列表", "关键词列表", "Keyword list"),
                format!("lib:kw:{}:0", self.scope.chat),
            )],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }

    async fn speak(&mut self) -> Result<Effect> {
        self.load(&["speak"]).await?;
        match self.sub {
            Some("pen") => {
                let text = self.header(
                    "speak",
                    self.t("發言檢查", "发言检查", "Posting checks"),
                    None,
                    &[self.penalty_line("speak")],
                );
                let mut rows = self.penalty_rows("speak");
                rows.push(self.back());
                return Ok(self.menu(text, rows));
            }
            Some("notice") => {
                return self.notice_page("speak", self.t("發言檢查", "发言检查", "Posting checks"));
            }
            _ => {}
        }
        let channels = self
            .v("speak", "required_channels")
            .as_array()
            .map(Vec::len)
            .unwrap_or(0);
        let lines = vec![
            self.state_line(
                self.t("狀態", "状态", "Status"),
                self.flag("speak", "enabled"),
            ),
            self.penalty_line("speak"),
            format!(
                "{}: {}",
                self.t("刪除提醒", "删除提醒", "Delete notices"),
                self.seconds_label(self.int("speak", "notice_after"))
            ),
            format!(
                "{}: {} {}",
                self.t("必須訂閱頻道", "必须订阅频道", "Required channels"),
                channels,
                self.t("個", "个", "")
            ),
        ];
        let text = self.header(
            "speak",
            self.t("發言檢查", "发言检查", "Posting checks"),
            Some(self.t(
                "檢查用戶是否滿足條件，不滿足則刪除訊息並懲罰",
                "检查用户是否满足条件，不满足则删除消息并惩罚",
                "Members failing a condition have the message removed and are penalised.",
            )),
            &lines,
        );
        let rows = vec![
            self.switch(self.t("狀態", "状态", "Status"), "speak", "enabled"),
            vec![self.check(
                self.t("必須設定姓氏", "必须设置姓氏", "Must set a last name"),
                "speak",
                "require_last_name",
            )],
            vec![self.check(
                self.t("必須設定用戶名", "必须设置用户名", "Must set a username"),
                "speak",
                "require_username",
            )],
            vec![self.check(
                self.t("必須設定頭像", "必须设置头像", "Must set a photo"),
                "speak",
                "require_photo",
            )],
            vec![self.check(
                self.t("必須是 Premium", "必须是 Premium", "Must be Premium"),
                "speak",
                "require_premium",
            )],
            vec![Self::act(
                "📢",
                self.t("必須訂閱頻道", "必须订阅频道", "Required channels"),
                self.cb_f("speak", "required_channels"),
            )],
            vec![
                Self::act(
                    "🛡",
                    self.t("懲罰", "惩罚", "Penalty"),
                    self.cb_m(Some("pen")),
                ),
                Self::act(
                    "🗑",
                    self.t("刪除提醒", "删除提醒", "Notices"),
                    self.cb_m(Some("notice")),
                ),
            ],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }

    async fn night(&mut self) -> Result<Effect> {
        self.load(&["night"]).await?;
        let title = self.title().await?;
        match self.sub {
            Some("time") => {
                let lines = vec![self.night_window()];
                let text = self.header(
                    "night",
                    self.t("設置時段", "设置时段", "Set window"),
                    Some(self.t(
                        "時間可以精確到分鐘，例如 23:30 到 07:15：點「自訂」輸入。",
                        "时间可以精确到分钟，例如 23:30 到 07:15：点「自定义」输入。",
                        "Times go to the minute, e.g. 23:30 to 07:15: tap Custom to type one.",
                    )),
                    &lines,
                );
                let rows = vec![
                    self.clock_presets(
                        self.t("開始", "开始", "Start"),
                        "start_hour",
                        "start_minute",
                        &[22, 23, 0, 1],
                    ),
                    self.clock_presets(
                        self.t("結束", "结束", "End"),
                        "end_hour",
                        "end_minute",
                        &[6, 7, 8, 9],
                    ),
                    vec![
                        Self::act(
                            "✏️",
                            self.t("自訂開始", "自定义开始", "Custom start"),
                            self.cb_f("night", "start_hour"),
                        ),
                        Self::act(
                            "✏️",
                            self.t("自訂結束", "自定义结束", "Custom end"),
                            self.cb_f("night", "end_hour"),
                        ),
                    ],
                    self.back(),
                ];
                return Ok(self.menu(text, rows));
            }
            Some("more") => return self.group_more("night").await,
            _ => {}
        }
        let zone = self.string("night", "timezone");
        let tz: chrono_tz::Tz = zone.parse().unwrap_or(chrono_tz::Asia::Taipei);
        let now = chrono::Utc::now().with_timezone(&tz);
        let offset = utc_offset(now.offset().fix().local_minus_utc());
        let media_only = self.string("night", "mode") == "media";
        let lines = vec![
            self.state_line(
                self.t("狀態", "状态", "Status"),
                self.flag("night", "enabled"),
            ),
            if media_only {
                format!(
                    "{}: {} 🖼",
                    self.t("模式", "模式", "Mode"),
                    self.t("禁止媒體", "禁止媒体", "No media")
                )
            } else {
                format!(
                    "{}: {} 🔕",
                    self.t("模式", "模式", "Mode"),
                    self.t("全員禁言", "全员禁言", "Mute everyone")
                )
            },
            self.night_window(),
            self.state_line(
                self.t("開始和結束通知", "开始和结束通知", "Start/end notices"),
                self.flag("night", "notify"),
            ),
            format!(
                "{}: {} UTC{offset}",
                self.t("當前時間", "当前时间", "Now"),
                now.format("%Y-%m-%d %H:%M:%S")
            ),
        ];
        // The window and timezone apply within half a minute of a change
        // (09-29: the reference bot's hint to switch it off and on again
        // did not hold here).
        let desc = format!(
            "{} {} {}\n\nℹ️ {}",
            self.t("限制", "限制", "Restricts posting in"),
            title,
            self.t(
                "內用戶在指定時間段的發言",
                "内用户在指定时间段的发言",
                "during the window below"
            ),
            self.t(
                "修改時間段或時區後約半分鐘內自動生效，不用重新開啟。",
                "修改时间段或时区后约半分钟内自动生效，不用重新开启。",
                "A new window or timezone applies within about half a minute; no need to switch it off and on.",
            )
        );
        let text = self.header(
            "night",
            self.t("夜間模式", "夜间模式", "Night mode"),
            Some(&desc),
            &lines,
        );
        let rows = vec![
            self.switch(self.t("狀態", "状态", "Status"), "night", "enabled"),
            vec![
                self.label(self.t("模式", "模式", "Mode")),
                self.opt(
                    self.t("全員禁言", "全员禁言", "Mute everyone"),
                    !media_only,
                    self.cb_s("night", "mode", "all"),
                ),
                self.opt(
                    self.t("禁止媒體", "禁止媒体", "No media"),
                    media_only,
                    self.cb_s("night", "mode", "media"),
                ),
            ],
            vec![Self::act(
                "⏱",
                self.t("設置時段", "设置时段", "Set window"),
                self.cb_m(Some("time")),
            )],
            vec![self.check(
                self.t("開始和結束通知", "开始和结束通知", "Start/end notices"),
                "night",
                "notify",
            )],
            vec![
                self.back_button(),
                Self::act(
                    "🌐",
                    self.t("設置時區", "设置时区", "Timezone"),
                    self.cb_f("night", "timezone"),
                ),
            ],
            vec![self.more()],
        ];
        Ok(self.menu(text, rows))
    }
    /// 「时间段: 23:30 到 07:15」.
    fn night_window(&self) -> String {
        format!(
            "{}: {:02}:{:02} {} {:02}:{:02}",
            self.t("時間段", "时间段", "Window"),
            self.int("night", "start_hour"),
            self.int("night", "start_minute"),
            self.t("到", "到", "to"),
            self.int("night", "end_hour"),
            self.int("night", "end_minute")
        )
    }
    /// A row of whole hours for a night's start or end (`label: | 22:00 |
    /// …`), ✅ on the one set when it is on the hour (09-29: a time may
    /// have minutes).
    fn clock_presets(
        &self,
        label: &str,
        hour_field: &str,
        minute_field: &str,
        hours: &[i64],
    ) -> Vec<Value> {
        let (hour, minute) = (
            self.int("night", hour_field),
            self.int("night", minute_field),
        );
        let mut row = vec![self.label(label)];
        for h in hours {
            row.push(self.opt(
                &format!("{h:02}:00"),
                hour == *h && minute == 0,
                self.cb_p("night", hour_field, h),
            ));
        }
        row
    }
    /// Shared 「更多」 of night mode and manual close: permission re-check and
    /// the platform-side state text.
    async fn group_more(&self, key: &str) -> Result<Effect> {
        let status = crate::content::group::status(self.db, self.scope, self.language).await?;
        let text = self.header(
            key,
            self.t("更多", "更多", "More"),
            None,
            &[lang::escape_html(&status)],
        );
        let rows = vec![
            vec![Self::act(
                "↻",
                self.t(
                    "重新查驗群組權限",
                    "重新查验群组权限",
                    "Re-check permissions",
                ),
                format!("gpcheck:{}", self.scope.chat),
            )],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }

    /// 閃退屏蔽 (reference screenshot 01.09.37).
    async fn quickleave(&mut self) -> Result<Effect> {
        self.load(&["quickleave"]).await?;
        let on = self.flag("quickleave", "enabled");
        let minutes = self.int("quickleave", "minutes");
        let lines = vec![
            format!(
                "{}: {}",
                self.t("狀態", "状态", "Status"),
                if on {
                    format!("{ON} {}", self.t("開啟", "开启", "On"))
                } else {
                    format!("{OFF} {}", self.t("已暫停", "已暂停", "Paused"))
                }
            ),
            String::new(),
            format!(
                "{} {minutes} {}",
                self.t("進群後", "进群后", "Members leaving within"),
                self.t(
                    "分鐘內主動退群，將自動封禁並加入本群黑名單。",
                    "分钟内主动退群，将自动封禁并加入本群黑名单。",
                    "minutes of joining are banned from this group.",
                )
            ),
        ];
        let text = self.header(
            "quickleave",
            self.t("閃退屏蔽", "闪退屏蔽", "Quick-leave ban"),
            None,
            &lines,
        );
        let rows = vec![
            vec![self.check(
                self.t("開啟屏蔽", "开启屏蔽", "Ban quick leavers"),
                "quickleave",
                "enabled",
            )],
            self.presets(
                None,
                "quickleave",
                "minutes",
                &[
                    (1, "1"),
                    (3, "3"),
                    (5, "5"),
                    (10, "10"),
                    (15, "15"),
                    (30, "30"),
                ],
            ),
            vec![self.check(
                self.t(
                    "同步扣回邀請積分",
                    "同步扣回邀请积分",
                    "Take back invite points",
                ),
                "quickleave",
                "deduct_invites",
            )],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }
    /// 群組&成員 (reference screenshot 01.12.44), with our member list.
    async fn memberwatch(&mut self) -> Result<Effect> {
        self.load(&["memberwatch"]).await?;
        // 10-05: how long a change's notice stays (60 seconds unless set).
        let after = self.int("memberwatch", "notice_after");
        let presets = [60, 300, 600];
        let lines = vec![
            format!(
                "{}: {}",
                self.t("監聽暱稱變更", "监听昵称变更", "Name changes"),
                Self::yes_no(self.flag("memberwatch", "watch_name"))
            ),
            format!(
                "{}: {}",
                self.t("監聽用戶名變更", "监听用户名变更", "Username changes"),
                Self::yes_no(self.flag("memberwatch", "watch_username"))
            ),
            format!(
                "{}: {}",
                self.t(
                    "取消綁定頻道訊息置頂",
                    "取消绑定频道消息置顶",
                    "Unpin linked channel posts"
                ),
                Self::yes_no(self.flag("memberwatch", "unpin_channel"))
            ),
            format!(
                "{}: {}",
                self.t(
                    "變更提醒自動刪除",
                    "变更提醒自动删除",
                    "Change notices deleted"
                ),
                match after {
                    0 => self.t("否", "否", "No").to_owned(),
                    after => format!(
                        "{} {}",
                        self.t("發出後", "发出后", "after"),
                        self.duration(after)
                    ),
                }
            ),
        ];
        let text = self.header(
            "memberwatch",
            self.t("群組&成員", "群组&成员", "Group & members"),
            Some(self.t(
                "監聽群組成員資訊變更，自動通知並記錄日誌；通知在設定的時間後自動刪除。",
                "监听群组成员资讯变更，自动通知并记录日志；通知在设定的时间后自动删除。",
                "Announce and log members' profile changes; the notice is deleted after the set time.",
            )),
            &lines,
        );
        let rows = vec![
            self.switch(
                self.t("監聽暱稱", "监听昵称", "Names"),
                "memberwatch",
                "watch_name",
            ),
            self.switch(
                self.t("監聽用戶名", "监听用户名", "Usernames"),
                "memberwatch",
                "watch_username",
            ),
            self.switch(
                self.t("取消頻道置頂", "取消频道置顶", "Unpin channel"),
                "memberwatch",
                "unpin_channel",
            ),
            // 變更提醒自動刪除 (10-05), as the other pages' timed deletion:
            // the usual times, and any time typed to the second.
            self.presets(
                Some(self.t("提醒刪除", "提醒删除", "Delete")),
                "memberwatch",
                "notice_after",
                &[
                    (0, self.t("否", "否", "No")),
                    (presets[0], self.t("1分", "1分", "1m")),
                    (presets[1], self.t("5分", "5分", "5m")),
                    (presets[2], self.t("10分", "10分", "10m")),
                ],
            ),
            // A typed time (to the second) shows here, ticked.
            vec![if after > 0 && !presets.contains(&after) {
                self.opt(
                    &format!(
                        "✏️ {}（{}）",
                        self.t("自訂", "自定义", "Custom"),
                        self.duration(after)
                    ),
                    true,
                    self.cb_f("memberwatch", "notice_after"),
                )
            } else {
                Self::act(
                    "✏️",
                    self.t("自訂刪除時間", "自定义删除时间", "Custom delete time"),
                    self.cb_f("memberwatch", "notice_after"),
                )
            }],
            // 處置紀錄 (09-28) beside the member list: what was done to members.
            vec![
                Self::act(
                    "👥",
                    &ui::text(self.language, "member_list"),
                    format!("members:{}:0", self.scope.chat),
                ),
                Self::act(
                    "📋",
                    self.t("處置紀錄", "处置记录", "Moderation log"),
                    format!("mlog:{}:0", self.scope.chat),
                ),
            ],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }
    /// 邀請連結 (reference screenshot 01.13.12).
    async fn invite(&mut self) -> Result<Effect> {
        self.load(&["invite"]).await?;
        let title = self.title().await?;
        let days = self.int("invite", "expire_days");
        let limit = self.int("invite", "member_limit");
        let unlimited = self.t("無限制", "无限制", "no limit");
        let expiry = if days > 0 {
            format!("{days} {}", self.t("天", "天", "days"))
        } else {
            unlimited.to_owned()
        };
        let most = if limit > 0 {
            format!("{limit} {}", self.t("人", "人", ""))
        } else {
            unlimited.to_owned()
        };
        match self.sub {
            Some("expire") => {
                let text = self.header(
                    "invite",
                    self.t("連結過期時間", "链接过期时间", "Link expiry"),
                    Some(self.t(
                        "新產生的專屬連結多久後失效；已產生的連結不受影響，要全部換新請用「重置連結」。",
                        "新生成的专属链接多久后失效；已生成的链接不受影响，要全部换新请用「重置链接」。",
                        "How long a new personal link lasts; existing links keep theirs until reset.",
                    )),
                    &[format!("{}: {expiry}", self.t("目前", "当前", "Now"))],
                );
                let rows = vec![
                    self.presets(
                        None,
                        "invite",
                        "expire_days",
                        &[
                            (0, unlimited),
                            (1, self.t("1天", "1天", "1d")),
                            (7, self.t("7天", "7天", "7d")),
                            (30, self.t("30天", "30天", "30d")),
                        ],
                    ),
                    self.back(),
                ];
                return Ok(self.menu(text, rows));
            }
            Some("limit") => {
                let text = self.header(
                    "invite",
                    self.t("最大邀請人數", "最大邀请人数", "Members per link"),
                    Some(self.t(
                        "每條新連結最多能讓幾個人加入，滿了自動失效。",
                        "每条新链接最多能让几个人加入，满了自动失效。",
                        "How many people one new link can bring in before it stops working.",
                    )),
                    &[format!("{}: {most}", self.t("目前", "当前", "Now"))],
                );
                let rows = vec![
                    self.presets(
                        None,
                        "invite",
                        "member_limit",
                        &[
                            (0, unlimited),
                            (10, "10"),
                            (50, "50"),
                            (100, "100"),
                            (1000, "1000"),
                        ],
                    ),
                    self.back(),
                ];
                return Ok(self.menu(text, rows));
            }
            _ => {}
        }
        let (links, counted) = crate::engagement::invites::summary(self.db, self.scope).await?;
        let on = self.flag("invite", "enabled");
        let lines = vec![
            format!(
                "{}\n └ {}",
                self.t("防作弊:", "防作弊:", "Anti-cheat:"),
                self.t(
                    "只有第一次進群視為有效邀請數，退群再用其他人的連結加群不計算邀請數",
                    "只有第一次进群视为有效邀请数，退群再用其他人的链接加群不计算邀请数",
                    "Only a member's first join counts; rejoining through another link does not",
                )
            ),
            String::new(),
            format!("{}: {}", self.t("狀態", "状态", "Status"), self.on_off(on)),
            format!(
                " ├ {}: {expiry}",
                self.t("連結過期時間", "链接过期时间", "Link expiry")
            ),
            format!(
                " └ {}: {most}",
                self.t("最大邀請人數", "最大邀请人数", "Members per link")
            ),
            String::new(),
            self.t("統計:", "统计:", "Totals:").to_owned(),
            format!(
                " ├ {}: {links}",
                self.t("已生成連結數", "已生成链接数", "Links made")
            ),
            format!(
                " └ {}: {counted}",
                self.t("總邀請人數", "总邀请人数", "Members brought in")
            ),
        ];
        let text = self.header(
            "invite",
            &format!(
                "[{title}] {}",
                self.t("邀請連結", "邀请链接", "Invite links")
            ),
            Some(self.t(
                "開啟後群組成員使用 /link 指令自動生成連結和查詢邀請統計",
                "开启后群组成员使用 /link 指令自动生成链接和查询邀请统计",
                "Members send /link for their own invite link and count",
            )),
            &lines,
        );
        let chat = self.scope.chat;
        let rows = vec![
            self.switch(self.t("狀態", "状态", "Status"), "invite", "enabled"),
            self.switch(
                self.t("邀請提醒", "邀请提醒", "Announce"),
                "invite",
                "notify",
            ),
            vec![Self::act(
                "🔗",
                self.t("連結過期時間", "链接过期时间", "Link expiry"),
                self.cb_m(Some("expire")),
            )],
            vec![Self::act(
                "👥",
                self.t("最大邀請人數", "最大邀请人数", "Members per link"),
                self.cb_m(Some("limit")),
            )],
            vec![
                Self::act(
                    "📤",
                    self.t("匯出", "导出", "Export"),
                    format!("invexp:{chat}"),
                ),
                Self::act(
                    "🗑",
                    self.t("清空資料", "清空数据", "Clear data"),
                    format!("invclr:{chat}"),
                ),
            ],
            vec![Self::act(
                "🧹",
                self.t("重置連結", "重置链接", "Reset links"),
                format!("invrst:{chat}"),
            )],
            vec![Self::act(
                "🏠",
                self.t("返回首頁", "返回首页", "Back to home"),
                format!("manage:{chat}"),
            )],
        ];
        Ok(self.menu(text, rows))
    }
    /// 統計設定, reached from the 統計 page (`st:`), which it returns to.
    async fn stats(&mut self) -> Result<Effect> {
        self.load(&["stats"]).await?;
        let title = self.title().await?;
        let lines = vec![
            format!(
                "{}: {}",
                self.t("統計時區", "统计时区", "Time zone"),
                lang::escape_html(&self.string("stats", "timezone"))
            ),
            self.state_line(
                self.t(
                    "成員可用統計指令",
                    "成员可用统计指令",
                    "Members may use the commands",
                ),
                self.flag("stats", "members_query"),
            ),
            String::new(),
            self.t("群內指令:", "群内指令:", "Group commands:")
                .to_owned(),
            format!(
                " ├ /stats {}",
                self.t("今日發言排名", "今日发言排名", "today's top talkers")
            ),
            format!(
                " ├ /stat {}",
                self.t("我的統計", "我的统计", "your numbers")
            ),
            format!(
                " ├ /stat_week {}",
                self.t("7日發言排名", "7日发言排名", "7-day top talkers")
            ),
            format!(
                " ├ /invite_rank {}",
                self.t("邀請排名", "邀请排名", "top inviters")
            ),
            format!(
                " └ /link {}",
                self.t("專屬邀請連結", "专属邀请链接", "your invite link")
            ),
        ];
        let text = self.header(
            "stats",
            &format!("[{title}] {}", self.t("統計設定", "统计设置", "Statistics settings")),
            Some(self.t(
                "統計從機器人看到的訊息與進退群計算；進退群與邀請從 2026-09-26 起記錄。",
                "统计从机器人看到的消息与进退群计算；进退群与邀请从 2026-09-26 起记录。",
                "Counted from what the bot sees; joins, leaves and invites are recorded from 2026-09-26.",
            )),
            &lines,
        );
        let zone = |value: &str, label: &str| {
            self.opt(
                label,
                self.string("stats", "timezone") == value,
                self.cb_p("stats", "timezone", value),
            )
        };
        let rows = vec![
            vec![
                zone("Asia/Shanghai", self.t("北京", "北京", "Beijing")),
                zone("Asia/Taipei", self.t("台北", "台北", "Taipei")),
                zone("Asia/Hong_Kong", self.t("香港", "香港", "Hong Kong")),
                zone("UTC", "UTC"),
            ],
            vec![Self::act(
                "🌐",
                self.t("其他時區", "其他时区", "Other time zone"),
                self.cb_f("stats", "timezone"),
            )],
            self.switch(
                self.t("成員可查詢", "成员可查询", "Members"),
                "stats",
                "members_query",
            ),
            vec![ui::button(
                self.t("« 返回", "« 返回", "« Back"),
                format!("st:{}", self.scope.chat),
            )],
        ];
        Ok(self.menu(text, rows))
    }
    async fn toggle(&mut self) -> Result<Effect> {
        self.load(&["toggle"]).await?;
        if self.sub == Some("more") {
            return self.group_more("toggle").await;
        }
        let title = self.title().await?;
        let state: Value = self.db.settings(self.scope, "group_state").await?;
        let closed = state["manual_closed"] == true;
        let notice = |value: &Value| -> String {
            match value["text"].as_str().filter(|t| !t.trim().is_empty()) {
                Some(text) => lang::escape_html(&ui::short(text, 40)),
                None if value["file_id"].as_str().is_some_and(|f| !f.is_empty()) => "📷".into(),
                None => self.t("未設定", "未设置", "not set").to_owned(),
            }
        };
        let lines = vec![
            self.state_line(
                self.t("狀態", "状态", "Status"),
                self.flag("toggle", "enabled"),
            ),
            format!(
                "{}: {}",
                self.t("目前", "目前", "Now"),
                if closed {
                    format!("🔒 {}", self.t("已關閉", "已关闭", "closed"))
                } else {
                    format!("{ON} {}", self.t("已開放", "已开放", "open"))
                }
            ),
            String::new(),
            format!(
                "<b>{}:</b> {}",
                self.t("開群關鍵詞", "开群关键词", "Open keyword"),
                lang::escape_html(&self.string("toggle", "open_word"))
            ),
            format!(
                "<b>{}:</b> {}",
                self.t("開群提示", "开群提示", "Open notice"),
                notice(self.v("toggle", "open_notice"))
            ),
            String::new(),
            format!(
                "<b>{}:</b> {}",
                self.t("關群關鍵詞", "关群关键词", "Close keyword"),
                lang::escape_html(&self.string("toggle", "close_word"))
            ),
            format!(
                "<b>{}:</b> {}",
                self.t("關群提示", "关群提示", "Close notice"),
                notice(self.v("toggle", "close_notice"))
            ),
        ];
        let desc = format!(
            "{} {} {}",
            self.t("手動開啟或關閉", "手动开启或关闭", "Manually open or close"),
            title,
            self.t(
                "全員禁言，並設定自訂提示語",
                "全员禁言，并设置自定义提示语",
                "for everyone, with custom notices"
            )
        );
        let text = self.header(
            "toggle",
            self.t("開關群", "开关群", "Open/close group"),
            Some(&desc),
            &lines,
        );
        let rows = vec![
            self.switch(self.t("狀態", "状态", "Status"), "toggle", "enabled"),
            vec![
                Self::act(
                    "✏️",
                    self.t("開群關鍵詞", "开群关键词", "Open keyword"),
                    self.cb_f("toggle", "open_word"),
                ),
                Self::act(
                    "✏️",
                    self.t("關群關鍵詞", "关群关键词", "Close keyword"),
                    self.cb_f("toggle", "close_word"),
                ),
            ],
            vec![
                Self::act(
                    "💬",
                    self.t("開群提示", "开群提示", "Open notice"),
                    self.cb_f("toggle", "open_notice"),
                ),
                Self::act(
                    "💬",
                    self.t("關群提示", "关群提示", "Close notice"),
                    self.cb_f("toggle", "close_notice"),
                ),
            ],
            vec![self.more()],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }

    async fn points(&mut self) -> Result<Effect> {
        self.load(&["points"]).await?;
        let unit = self.t("積分", "积分", "points");
        match self.sub {
            Some("checkin") => {
                let lines = vec![
                    format!(
                        "{}: <b>{}</b> {unit}",
                        self.t("簽到獎勵", "签到奖励", "Check-in reward"),
                        self.int("points", "checkin_points")
                    ),
                    format!(
                        "{}: <b>{}</b>",
                        self.t("簽到關鍵詞", "签到关键词", "Check-in keyword"),
                        self.checkin_word()
                    ),
                ];
                let text = self.header(
                    "points",
                    self.t("簽到規則", "签到规则", "Check-in rules"),
                    None,
                    &lines,
                );
                let rows = vec![
                    self.presets(
                        None,
                        "points",
                        "checkin_points",
                        &[(1, "1"), (5, "5"), (10, "10"), (20, "20")],
                    ),
                    vec![
                        Self::act(
                            "✏️",
                            self.t("設定獎勵", "设置奖励", "Set reward"),
                            self.cb_f("points", "checkin_points"),
                        ),
                        Self::act(
                            "✏️",
                            self.t("設定關鍵詞", "设置关键词", "Set keyword"),
                            self.cb_f("points", "checkin_keyword"),
                        ),
                    ],
                    self.back(),
                ];
                return Ok(self.menu(text, rows));
            }
            Some("message") => {
                let lines = vec![
                    format!(
                        "{}: <b>{}</b> {unit}",
                        self.t("發言獎勵", "发言奖励", "Message reward"),
                        self.int("points", "message_points")
                    ),
                    format!(
                        "{}: {}",
                        self.t("每日獲取上限", "每日获取上限", "Daily cap"),
                        self.limit("message_daily_cap", unit)
                    ),
                    format!(
                        "{}: {}",
                        self.t("最小字數限制", "最小字数限制", "Minimum length"),
                        self.limit("min_length", "")
                    ),
                ];
                let text = self.header(
                    "points",
                    self.t("發言規則", "发言规则", "Message rules"),
                    None,
                    &lines,
                );
                let rows = vec![
                    self.presets(
                        None,
                        "points",
                        "message_points",
                        &[(0, "0"), (1, "1"), (2, "2"), (5, "5")],
                    ),
                    vec![Self::act(
                        "✏️",
                        self.t("設定獎勵", "设置奖励", "Set reward"),
                        self.cb_f("points", "message_points"),
                    )],
                    vec![
                        Self::act(
                            "✏️",
                            self.t("每日上限", "每日上限", "Daily cap"),
                            self.cb_f("points", "message_daily_cap"),
                        ),
                        Self::act(
                            "✏️",
                            self.t("最小字數", "最小字数", "Minimum length"),
                            self.cb_f("points", "min_length"),
                        ),
                    ],
                    self.back(),
                ];
                return Ok(self.menu(text, rows));
            }
            Some("invite") => {
                let per = self.int("points", "invite_points");
                let cap = self.int("points", "invite_daily_limit");
                let lines = vec![
                    format!(
                        "{}: <b>{per}</b> {unit}",
                        self.t("每邀請一人", "每邀请一人", "Per member brought in")
                    ),
                    format!(
                        "{}: {}",
                        self.t("每日上限", "每日上限", "Daily cap"),
                        if cap > 0 {
                            format!("{cap} {}", self.t("人", "人", "members"))
                        } else {
                            self.t("不限", "不限", "none").to_owned()
                        }
                    ),
                ];
                let text = self.header(
                    "points",
                    self.t("邀請規則", "邀请规则", "Invite rules"),
                    Some(self.t(
                        "成員用 /link 專屬連結拉人進群（第一次進群才算）就獲得積分；閃退屏蔽可設定同步扣回。",
                        "成员用 /link 专属链接拉人进群（第一次进群才算）就获得积分；闪退屏蔽可设置同步扣回。",
                        "Members earn points for each first-time member their /link brings in; the quick-leave ban can take them back.",
                    )),
                    &lines,
                );
                let rows = vec![
                    self.presets(
                        Some(self.t("每人", "每人", "Each")),
                        "points",
                        "invite_points",
                        &[(0, "0"), (1, "1"), (5, "5"), (10, "10")],
                    ),
                    self.presets(
                        Some(self.t("每日上限", "每日上限", "Daily cap")),
                        "points",
                        "invite_daily_limit",
                        &[
                            (0, self.t("不限", "不限", "none")),
                            (5, "5"),
                            (10, "10"),
                            (50, "50"),
                        ],
                    ),
                    vec![Self::act(
                        "✏️",
                        self.t("設定獎勵", "设置奖励", "Set reward"),
                        self.cb_f("points", "invite_points"),
                    )],
                    self.back(),
                ];
                return Ok(self.menu(text, rows));
            }
            Some("more") => {
                let lines = vec![
                    format!(
                        "{}: {} {unit}",
                        self.t(
                            "連續簽到每日加分",
                            "连续签到每日加分",
                            "Streak bonus per day"
                        ),
                        self.int("points", "streak_bonus")
                    ),
                    format!(
                        "{}: {} {}",
                        self.t("連續獎勵上限", "连续奖励上限", "Streak cap"),
                        self.int("points", "streak_cap"),
                        self.t("天", "天", "days")
                    ),
                    self.state_line(
                        self.t("貼圖不加分", "贴纸不加分", "Stickers earn nothing"),
                        self.flag("points", "ignore_stickers"),
                    ),
                    format!(
                        "{}: {}",
                        self.t("群組時區", "群组时区", "Timezone"),
                        lang::escape_html(&self.string("points", "timezone"))
                    ),
                ];
                let text = self.header(
                    "points",
                    self.t("積分 · 更多", "积分 · 更多", "Points · More"),
                    None,
                    &lines,
                );
                let rows = vec![
                    self.presets(
                        Some(self.t("連續加分", "连续加分", "Streak")),
                        "points",
                        "streak_bonus",
                        &[(0, "0"), (1, "1"), (2, "2"), (5, "5")],
                    ),
                    self.presets(
                        Some(self.t("連續上限", "连续上限", "Cap")),
                        "points",
                        "streak_cap",
                        &[(0, self.t("無", "无", "none")), (7, "7"), (30, "30")],
                    ),
                    vec![self.check(
                        self.t("貼圖不加分", "贴纸不加分", "Stickers earn nothing"),
                        "points",
                        "ignore_stickers",
                    )],
                    vec![Self::act(
                        "🌐",
                        self.t("群組時區", "群组时区", "Timezone"),
                        self.cb_f("points", "timezone"),
                    )],
                    self.back(),
                ];
                return Ok(self.menu(text, rows));
            }
            _ => {}
        }
        let delete_after = self.int("points", "delete_after");
        let mut lines = vec![
            self.state_line(
                self.t("狀態", "状态", "Status"),
                self.flag("points", "enabled"),
            ),
            format!(
                "{}: {}{}",
                self.t("刪除查詢訊息", "删除查询消息", "Delete query replies"),
                self.on_off(delete_after > 0),
                if delete_after > 0 {
                    format!(" ({delete_after}s{})", self.t("後刪除", "后删除", " later"))
                } else {
                    String::new()
                }
            ),
            format!("{}:", self.t("簽到規則", "签到规则", "Check-in")),
            format!(
                " └ {}\"{}\"{} {} {unit}",
                self.t("發送", "发送", "Send "),
                self.checkin_word(),
                self.t("，每日簽到獲得", "，每日签到获得", " once a day for"),
                self.int("points", "checkin_points")
            ),
            format!("{}:", self.t("發言規則", "发言规则", "Messages")),
            format!(
                " └ {} {} {unit}",
                self.t("發言1次，獲得", "发言1次，获得", "Each message earns"),
                self.int("points", "message_points")
            ),
            format!(
                " └ {}: {}",
                self.t("每日獲取上限", "每日获取上限", "Daily cap"),
                self.limit("message_daily_cap", unit)
            ),
            format!(
                " └ {}: {}",
                self.t("最小字數限制", "最小字数限制", "Minimum length"),
                self.limit("min_length", "")
            ),
            format!("{}:", self.t("邀請規則", "邀请规则", "Invites")),
            format!(
                " └ {}",
                if self.int("points", "invite_points") > 0 {
                    format!(
                        "{} {} {unit}",
                        self.t(
                            "每邀請1人，獲得",
                            "每邀请1人，获得",
                            "Each member brought in earns"
                        ),
                        self.int("points", "invite_points")
                    )
                } else {
                    self.t("未開啟", "未开启", "off").to_owned()
                }
            ),
        ];
        if self.int("points", "invite_points") > 0 {
            let cap = self.int("points", "invite_daily_limit");
            lines.push(format!(
                " └ {}: {}",
                self.t("每日上限", "每日上限", "Daily cap"),
                if cap > 0 {
                    format!("{cap} {}", self.t("人", "人", "members"))
                } else {
                    self.t("無限制", "无限制", "none").to_owned()
                }
            ));
        }
        lines.extend([
            format!("{}:", self.t("積分別名", "积分别名", "Balance query")),
            format!(
                " └ {}\"{}\"{}{}",
                self.t("群組中發送", "群组中发送", "Send "),
                self.t("积分", "积分", "积分"),
                self.alias("points_alias"),
                self.t(
                    "查詢自己的積分",
                    "查询自己的积分",
                    " in the group to see your balance"
                )
            ),
            format!("{}:", self.t("排名別名", "排名别名", "Ranking query")),
            format!(
                " └ {}\"{}\"{}{}",
                self.t("群組中發送", "群组中发送", "Send "),
                self.t("积分排名", "积分排名", "积分排名"),
                self.alias("rank_alias"),
                self.t(
                    "查詢積分排名",
                    "查询积分排名",
                    " in the group for the ranking"
                )
            ),
        ]);
        let text = self.header(
            "points",
            self.t("積分", "积分", "Points"),
            Some(self.t(
                "設定群組成員簽到或發言獲得積分，消耗積分抽獎或管理員手動扣除積分。",
                "设置群组成员签到或发言获得积分，消耗积分抽奖或管理员手动扣除积分。",
                "Members earn points by checking in or posting; points feed lotteries and admins can adjust them.",
            )),
            &lines,
        );
        let rows = vec![
            self.switch(self.t("狀態", "状态", "Status"), "points", "enabled"),
            vec![
                self.label(self.t("刪除查詢訊息", "删除查询消息", "Delete replies")),
                self.opt(
                    self.t("開啟", "开启", "On"),
                    delete_after > 0,
                    self.cb_p("points", "delete_after", 60),
                ),
                self.opt(
                    self.t("關閉", "关闭", "Off"),
                    delete_after == 0,
                    self.cb_p("points", "delete_after", 0),
                ),
            ],
            vec![
                Self::act(
                    "⚙",
                    self.t("簽到規則", "签到规则", "Check-in rules"),
                    self.cb_m(Some("checkin")),
                ),
                Self::act(
                    "⚙",
                    self.t("發言規則", "发言规则", "Message rules"),
                    self.cb_m(Some("message")),
                ),
            ],
            vec![Self::act(
                "⚙",
                self.t("邀請規則", "邀请规则", "Invite rules"),
                self.cb_m(Some("invite")),
            )],
            vec![
                ui::button(
                    self.t("積分別名", "积分别名", "Balance alias"),
                    self.cb_f("points", "points_alias"),
                ),
                ui::button(
                    self.t("排名別名", "排名别名", "Ranking alias"),
                    self.cb_f("points", "rank_alias"),
                ),
            ],
            vec![Self::act(
                "+ -",
                self.t("增減積分", "增减积分", "Adjust points"),
                format!("pt:{}", self.scope.chat),
            )],
            vec![
                Self::act(
                    "🎁",
                    self.t("積分抽獎", "积分抽奖", "Lottery"),
                    format!("m:{}:lottery", self.scope.chat),
                ),
                Self::act(
                    "🗑",
                    self.t("清空資料", "清空数据", "Clear data"),
                    format!("ptclear:{}", self.scope.chat),
                ),
            ],
            vec![self.more()],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }

    async fn lottery(&mut self) -> Result<Effect> {
        if self.sub == Some("set") {
            self.load(&["lottery"]).await?;
            let push = self.int("lottery", "push_chat");
            let lines = vec![
                self.state_line(
                    self.t("置頂活動公告", "置顶活动公告", "Pin announcement"),
                    self.flag("lottery", "pin_lottery"),
                ),
                self.state_line(
                    self.t("置頂開獎結果", "置顶开奖结果", "Pin result"),
                    self.flag("lottery", "pin_result"),
                ),
                self.state_line(
                    self.t("私訊通知得獎者", "私信通知得奖者", "Message winners"),
                    self.flag("lottery", "notify_winners"),
                ),
                format!(
                    "{}: {}",
                    self.t("參加訊息刪除", "参加消息删除", "Delete entries after"),
                    self.minutes(self.int("lottery", "delete_entry"))
                ),
                // 09-30: /lottery (the lotteries under way).
                format!(
                    "{}: {}",
                    self.t(
                        "抽獎查詢 /lottery 刪除",
                        "抽奖查询 /lottery 删除",
                        "Delete /lottery answers after"
                    ),
                    self.minutes(self.int("lottery", "status_delete_after"))
                ),
                format!(
                    "{}: {}{}",
                    self.t("推播至頻道", "推送至频道", "Push to channel"),
                    self.on_off(self.flag("lottery", "push_enabled")),
                    if push < 0 {
                        format!(" (<code>{push}</code>)")
                    } else {
                        String::new()
                    }
                ),
                format!(
                    "{}: {}",
                    self.t("群組連結", "群组链接", "Group link"),
                    if self.string("lottery", "group_link").is_empty() {
                        self.t("未設定", "未设置", "not set").to_owned()
                    } else {
                        lang::escape_html(&self.string("lottery", "group_link"))
                    }
                ),
            ];
            let text = self.header(
                "lottery",
                self.t("抽獎設定", "抽奖设置", "Lottery settings"),
                None,
                &lines,
            );
            let rows = vec![
                self.switch(
                    self.t("置頂活動公告", "置顶活动公告", "Pin announcement"),
                    "lottery",
                    "pin_lottery",
                ),
                self.switch(
                    self.t("置頂開獎結果", "置顶开奖结果", "Pin result"),
                    "lottery",
                    "pin_result",
                ),
                self.switch(
                    self.t("私訊通知得獎者", "私信通知得奖者", "Message winners"),
                    "lottery",
                    "notify_winners",
                ),
                self.presets(
                    Some(self.t("參加訊息刪除", "参加消息删除", "Delete entries")),
                    "lottery",
                    "delete_entry",
                    &[
                        (0, self.t("否", "否", "No")),
                        (60, "1m"),
                        (300, "5m"),
                        (600, "10m"),
                    ],
                ),
                self.presets(
                    Some(self.t("查詢刪除", "查询删除", "/lottery")),
                    "lottery",
                    "status_delete_after",
                    &[
                        (0, self.t("否", "否", "No")),
                        (60, self.t("1分鐘", "1分钟", "1 min")),
                        (300, self.t("5分鐘", "5分钟", "5 min")),
                        (600, self.t("10分鐘", "10分钟", "10 min")),
                    ],
                ),
                self.switch(
                    self.t("推播至頻道", "推送至频道", "Push to channel"),
                    "lottery",
                    "push_enabled",
                ),
                vec![
                    Self::act(
                        "📢",
                        self.t("推播頻道", "推送频道", "Push channel"),
                        self.cb_f("lottery", "push_chat"),
                    ),
                    Self::act(
                        "🔗",
                        self.t("群組連結", "群组链接", "Group link"),
                        self.cb_f("lottery", "group_link"),
                    ),
                ],
                self.back(),
            ];
            return Ok(self.menu(text, rows));
        }
        let title = self.title().await?;
        let counts: Vec<(String, i64)> = sqlx::query_as(&self.db.sql(
            "SELECT state, COUNT(*) FROM lotteries WHERE tenant=? AND chat_id=? GROUP BY state",
        ))
        .bind(&self.scope.tenant)
        .bind(self.scope.chat)
        .fetch_all(&self.db.pool)
        .await?;
        let count = |states: &[&str]| -> i64 {
            counts
                .iter()
                .filter(|(s, _)| states.contains(&s.as_str()))
                .map(|(_, n)| *n)
                .sum()
        };
        let total: i64 = counts.iter().map(|(_, n)| *n).sum();
        let lines = vec![
            format!(
                "{}: {total}",
                self.t("建立的抽獎次數", "创建的抽奖次数", "Lotteries created")
            ),
            String::new(),
            format!(
                "{}: {}",
                self.t("已開獎", "已开奖", "Drawn"),
                count(&["drawn"])
            ),
            format!(
                "{}: {}",
                self.t("未開獎", "未开奖", "Pending"),
                count(&["active", "drawing"])
            ),
            format!(
                "{}: {}",
                self.t("取消", "取消", "Cancelled"),
                count(&["cancelled"])
            ),
        ];
        let text = self.header(
            "lottery",
            &format!("[{title}] {}", self.t("抽獎", "抽奖", "Lottery")),
            None,
            &lines,
        );
        let rows = vec![
            vec![
                Self::act(
                    "⊕",
                    self.t("發起抽獎", "发起抽奖", "New lottery"),
                    format!("new:lot:{}", self.scope.chat),
                ),
                Self::act(
                    "🔖",
                    self.t("建立的抽獎記錄", "创建的抽奖记录", "Lottery records"),
                    format!("lib:lot:{}:0", self.scope.chat),
                ),
            ],
            vec![Self::act(
                "⚙",
                self.t("抽獎設定", "抽奖设置", "Lottery settings"),
                self.cb_m(Some("set")),
            )],
            vec![ui::button(
                format!("🏠 {}", ui::text(self.language, "back_home")),
                format!("manage:{}", self.scope.chat),
            )],
        ];
        Ok(self.menu(text, rows))
    }

    /// 群名片 (1.1, 09-30 使用者核對): the switch, 名片呼叫名單 (who may call
    /// cards up), the 尊贵 list (who gets the VIP card) and the 普通 one, the
    /// layouts, auto-delete and the previews; 「更多」 holds the cooldown,
    /// the phone number, the label and the artwork.
    async fn card(&mut self) -> Result<Effect> {
        self.load(&["card"]).await?;
        let (normal, vip) = (
            self.string("card", "style_normal"),
            self.string("card", "style_vip"),
        );
        if self.sub == Some("more") {
            let lines = vec![
                format!(
                    "{}: {} {}",
                    self.t("冷卻", "冷却", "Cooldown"),
                    self.int("card", "cooldown"),
                    self.t("秒", "秒", "s")
                ),
                self.state_line(
                    self.t("顯示手機號", "显示手机号", "Phone number"),
                    self.flag("card", "show_phone"),
                ),
                format!(
                    " └ {}",
                    self.t(
                        "自動識別成員公開的手機號，照國碼分段印出；沒有 @用戶名也能查，隱藏號碼的不顯示",
                        "自动识别成员公开的手机号，照国码分段印出；没有 @用户名也能查，隐藏号码的不显示",
                        "Prints a member's public number, grouped after the country code (no @username needed)",
                    )
                ),
                format!(
                    "{}: {}",
                    self.t(
                        "名片標識文字（終端、金環）",
                        "名片标识文字（终端、金环）",
                        "Card label (terminal, gold ring)"
                    ),
                    if self.string("card", "label").is_empty() {
                        self.t("未設定", "未设置", "not set").to_owned()
                    } else {
                        lang::escape_html(&self.string("card", "label"))
                    }
                ),
            ];
            let text = self.header(
                "card",
                self.t("群名片 · 更多", "群名片 · 更多", "Cards · More"),
                None,
                &lines,
            );
            let rows = vec![
                self.presets(
                    Some(self.t("冷卻秒數", "冷却秒数", "Cooldown")),
                    "card",
                    "cooldown",
                    &[(0, "0"), (10, "10"), (30, "30"), (60, "60")],
                ),
                self.switch(
                    self.t("顯示手機號", "显示手机号", "Phone"),
                    "card",
                    "show_phone",
                ),
                vec![Self::act(
                    "✏️",
                    self.t("名片標識文字", "名片标识文字", "Card label"),
                    self.cb_f("card", "label"),
                )],
                vec![Self::act(
                    "🎨",
                    self.t("素材", "素材", "Art"),
                    format!("carda:{}:{vip}", self.scope.chat),
                )],
                self.back(),
            ];
            return Ok(self.menu(text, rows));
        }
        // 1.1 (09-30): who may call cards up is the group's 呼叫名單; who is
        // 尊贵 is its list; everyone else is 普通.
        let premium = super::cards::titles(self.db, self.scope, 0).await?.1;
        let callers = self
            .v("card", "trigger_users")
            .as_array()
            .map_or(0, Vec::len);
        // 普通名單 (09-30): whom the group set to regular.
        let regulars = self
            .v("card", "regular_users")
            .as_array()
            .map_or(0, Vec::len);
        let enabled = self.flag("card", "enabled");
        // 09-30: whom nobody added gets no card, unless switched off.
        let listed_only = self.flag("card", "listed_only");
        let everyone_calls = self.flag("card", "everyone_calls");
        // Its own setting (09-27): the card in the group goes after this long.
        let delete_after = self.int("card", "delete_after");
        let presets = [60, 300, 600];
        let style_label = |s: &str| -> String {
            let icon = match s {
                "glass" => "🧊",
                "terminal" => "💻",
                "gold_ring" => "💍",
                // 頭像虛化 (1.1 補六十四).
                "blur" => "🌁",
                _ => "🥇",
            };
            format!("{icon} {}", ui::text(self.language, &format!("choice.{s}")))
        };
        let lines = vec![
            format!(
                "{}： {}",
                self.t("狀態", "状态", "Status"),
                if enabled {
                    format!("{ON} {}", self.t("已開啟", "已开启", "on"))
                } else {
                    format!("☐ {}", self.t("已關閉", "已关闭", "off"))
                }
            ),
            format!(
                "{}： {callers} {}",
                self.t("呼叫名單", "呼叫名单", "Callers"),
                self.t("人", "人", "")
            ),
            format!(
                " └ {}",
                if everyone_calls {
                    self.t(
                        "目前所有人 @ 人都會出名片（名單不起作用）",
                        "目前所有人 @ 人都会出名片（名单不起作用）",
                        "Everyone's @mentions bring up cards now (the list is not in use)",
                    )
                } else if callers == 0 {
                    self.t(
                        "名單是空的：只有能操作機器人的人 @ 人會出名片",
                        "名单是空的：只有能操作机器人的人 @ 人会出名片",
                        "Empty: only the @mentions of whoever operates the bot bring up cards",
                    )
                } else {
                    self.t(
                        "只有名單裡的人和群主 @ 人會出名片",
                        "只有名单里的人和群主 @ 人会出名片",
                        "Only the listed people's and the owner's @mentions bring up cards",
                    )
                }
            ),
            format!(
                "{}： {premium} {}（{}）",
                self.t("尊貴用戶", "尊贵用户", "VIP members"),
                self.t("人", "人", ""),
                style_label(&vip)
            ),
            format!(
                "{}： {regulars} {}（{}）",
                self.t("普通用戶", "普通用户", "Regular members"),
                self.t("人", "人", ""),
                style_label(&normal)
            ),
            format!(
                "{}： {}",
                self.t("沒加進名單的人", "没加进名单的人", "Anyone on neither list"),
                if listed_only {
                    self.t("不出名片", "不出名片", "no card")
                } else {
                    self.t("出普通名片", "出普通名片", "the regular card")
                }
            ),
            format!(
                " └ {}",
                self.t(
                    "尊貴的膠囊顯示頭銜（沒設頭銜顯示「尊貴」），普通的膠囊也顯示頭銜（沒設頭銜顯示「普通」，不帶金色勾勾）；名單綁用戶 ID（換了用戶名也認得），名單與頭銜只在本群有效",
                    "尊贵的胶囊显示头衔（没设头衔显示“尊贵”），普通的胶囊也显示头衔（没设头衔显示“普通”，不带金色勾勾）；名单绑用户 ID（换了用户名也认得），名单与头衔只在本群有效",
                    "A VIP's capsule shows their title (\"VIP\" without one), a regular member's theirs without the tick (\"Regular\" without one); the lists hold user IDs (a new @username changes nothing), and they and the titles apply in this group only",
                )
            ),
            format!(
                "{}： {}",
                self.t("自動刪除", "自动删除", "Auto-delete"),
                match delete_after {
                    0 => self.t("否", "否", "no").to_owned(),
                    after => format!(
                        "{} {}",
                        self.t("發出後", "发出后", "after"),
                        self.duration(after)
                    ),
                }
            ),
        ];
        let text = self.header(
            "card",
            self.t("群名片設定", "群名片设置", "Group cards"),
            Some(self.t(
                "呼叫名單裡的人在群裡 @ 某人時，自動產生一張那個人的名片圖。",
                "呼叫名单里的人在群里 @ 某人时，自动生成一张那个人的名片图。",
                "When someone on the callers list mentions a member in the group, the member's card image comes up.",
            )),
            &lines,
        );
        let tick = |on: bool| if on { ON } else { "☐" };
        let rows = vec![
            vec![ui::button(
                format!(
                    "{} {}",
                    tick(enabled),
                    self.t("開啟名片功能", "开启名片功能", "Enable cards")
                ),
                self.cb_f("card", "enabled"),
            )],
            vec![Self::act(
                "📣",
                &format!("{}（{callers}）", self.t("呼叫名單", "呼叫名单", "Callers")),
                format!("cardu:{}", self.scope.chat),
            )],
            // 业主 09-29: 普通、尊贵 each an add button of their own.
            vec![
                Self::act(
                    "👑",
                    &format!(
                        "{}（{premium}）",
                        self.t("尊貴用戶", "尊贵用户", "VIP members")
                    ),
                    format!("cardn:{}:0", self.scope.chat),
                ),
                Self::act(
                    "👤",
                    &format!(
                        "{}（{regulars}）",
                        self.t("普通用戶", "普通用户", "Regular members")
                    ),
                    format!("cardn:{}:reg:0", self.scope.chat),
                ),
            ],
            // 10-01: whose @mentions bring a card up.
            vec![
                self.label(self.t("誰能叫名片", "谁能叫名片", "Who calls")),
                self.opt(
                    self.t("所有人", "所有人", "Everyone"),
                    everyone_calls,
                    self.cb_s("card", "everyone_calls", "true"),
                ),
                self.opt(
                    self.t("只有呼叫名單", "只有呼叫名单", "Callers only"),
                    !everyone_calls,
                    self.cb_s("card", "everyone_calls", "false"),
                ),
            ],
            // 09-30: whom nobody added (the 业主: 「都是统一添加才会有」).
            vec![
                self.label(self.t("沒加名單", "没加名单", "Unlisted")),
                self.opt(
                    self.t("不出名片", "不出名片", "No card"),
                    listed_only,
                    self.cb_s("card", "listed_only", "true"),
                ),
                self.opt(
                    self.t("出普通名片", "出普通名片", "Regular card"),
                    !listed_only,
                    self.cb_s("card", "listed_only", "false"),
                ),
            ],
            vec![
                ui::button(
                    format!(
                        "{}：{}",
                        self.t("普通", "普通", "Normal"),
                        style_label(&normal)
                    ),
                    self.cb_f("card", "style_normal"),
                ),
                ui::button(
                    format!("{}：{}", self.t("尊貴", "尊贵", "VIP"), style_label(&vip)),
                    self.cb_f("card", "style_vip"),
                ),
            ],
            self.presets(
                Some(self.t("自動刪除", "自动删除", "Auto-delete")),
                "card",
                "delete_after",
                &[
                    (presets[0], self.t("1分鐘", "1分钟", "1 min")),
                    (presets[1], self.t("5分鐘", "5分钟", "5 min")),
                    (presets[2], self.t("10分鐘", "10分钟", "10 min")),
                ],
            ),
            vec![
                // A typed time (to the second) shows here, ticked.
                if delete_after > 0 && !presets.contains(&delete_after) {
                    self.opt(
                        &format!(
                            "⏱ {}（{}）",
                            self.t("自訂", "自定义", "Custom"),
                            self.duration(delete_after)
                        ),
                        true,
                        self.cb_f("card", "delete_after"),
                    )
                } else {
                    Self::act(
                        "⏱",
                        self.t("自訂時間", "自定义时间", "Custom time"),
                        self.cb_f("card", "delete_after"),
                    )
                },
                self.opt(
                    self.t("不刪除", "不删除", "Keep"),
                    delete_after == 0,
                    self.cb_p("card", "delete_after", 0),
                ),
            ],
            vec![
                Self::act(
                    "👁",
                    self.t("普通預覽", "普通预览", "Regular preview"),
                    format!("cardp:{}:n", self.scope.chat),
                ),
                Self::act(
                    "👁",
                    self.t("尊貴預覽", "尊贵预览", "VIP preview"),
                    format!("cardp:{}:v", self.scope.chat),
                ),
            ],
            vec![self.more()],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }

    /// 查詢功能 (09-28, the reference bot's menu): the five lookups, each
    /// marked on or off, leading to its own page; above them (1.1 補十二)
    /// one button saying where answers go, group or private, click flips;
    /// below them (1.1 補四十三) the address privacy switch, click flips.
    async fn query(&mut self) -> Result<Effect> {
        use crate::query::Kind;
        self.load(&["query"]).await?;
        if let Some(kind) = self.sub.and_then(Kind::from_key) {
            return Ok(self.query_page(kind));
        }
        let private = self.flag("query", "reply_private");
        let where_label = self.t("回覆位置", "回复位置", "Answers go");
        let where_now = if private {
            self.t(
                "私訊給發指令的人",
                "私信给发指令的人",
                "privately to the asker",
            )
        } else {
            self.t("群裡", "群里", "to the group")
        };
        let where_next = if private {
            self.t("點此改為群裡", "点此改为群里", "tap for the group")
        } else {
            self.t("點此改為私訊", "点此改为私信", "tap for private")
        };
        let entry = |kind: Kind| {
            emoji::button(
                kind.emoji(),
                format!(
                    "{} {}",
                    Self::yes_no(self.flag("query", &kind.enabled_field())),
                    kind.name(self.language)
                ),
                self.cb_m(Some(kind.key())),
            )
        };
        let hidden = self.flag("query", "address_private");
        let privacy_label = self.t("地址隱私", "地址隐私", "Address privacy");
        let privacy = if hidden {
            self.t(
                "開（發地址的訊息會刪除，點此關閉）",
                "开（发地址的消息会删除，点此关闭）",
                "on (the message posting an address is deleted; tap to turn off)",
            )
        } else {
            self.t(
                "關（發地址的訊息保留，點此開啟）",
                "关（发地址的消息保留，点此开启）",
                "off (the message posting an address stays; tap to turn on)",
            )
        };
        let text = self.header(
            "query",
            self.t("查詢功能", "查询功能", "Lookups"),
            Some(self.t(
                "選擇要配置的查詢模組：",
                "选择要配置的查询模块：",
                "Pick a lookup to set up:",
            )),
            &[],
        );
        let rows = vec![
            vec![Self::act(
                "💬",
                &format!("{where_label}：{where_now}（{where_next}）"),
                self.cb_f("query", "reply_private"),
            )],
            vec![entry(Kind::Rate), entry(Kind::Tron)],
            vec![entry(Kind::Trx), entry(Kind::Coin)],
            vec![entry(Kind::Ton)],
            vec![Self::act(
                "🔒",
                &format!("{privacy_label}：{privacy}"),
                self.cb_f("query", "address_private"),
            )],
            vec![ui::button(
                self.t("« 返回群組管理", "« 返回群组管理", "« Back to group"),
                format!("manage:{}", self.scope.chat),
            )],
        ];
        Ok(self.menu(text, rows))
    }
    /// One lookup's page (D6 single screen): what it answers and who may
    /// ask, its switch and how long its answers stay.
    fn query_page(&self, kind: crate::query::Kind) -> Effect {
        use crate::query::Kind;
        let (enabled, delete) = (kind.enabled_field(), kind.delete_field());
        let after = self.int("query", &delete);
        let presets = [60, 300, 600];
        let desc = match kind {
            Kind::Rate => self.t(
                "群裡發 z0，查歐易 OTC 支付寶即時賣價（最低十筆）。所有成員都能用。",
                "群里发 z0，查欧易 OTC 支付宝实时卖价（最低十笔）。所有成员都能用。",
                "Send z0 in the group for OKX OTC Alipay live offers (the lowest ten). Anyone can ask.",
            ),
            Kind::Tron => self.t(
                "管理員（含群主）在群裡發的訊息含波場地址（T 開頭）時，查 TRX 與 USDT 餘額和最近 5 筆 USDT 轉帳；一則最多查 3 個地址。只查公開資料，不能當作收款確認。「地址隱私」開著時，發地址的那則訊息會立刻刪除、結果不引用它，群裡看不出是誰發的；在查詢功能首頁切換。",
                "管理员（含群主）在群里发的消息含波场地址（T 开头）时，查 TRX 与 USDT 余额和最近 5 笔 USDT 转账；一条最多查 3 个地址。只查公开数据，不能作为收款确认。「地址隐私」开着时，发地址的那条消息会立刻删除、结果不引用它，群里看不出是谁发的；在查询功能首页切换。",
                "When an administrator (the owner included) posts a TRON address (starting with T), its TRX and USDT balances and last 5 USDT transfers are shown; up to 3 addresses a message. Public data only, not proof of payment. With address privacy on, the message that posted the address is deleted at once and the answer does not reply to it, so the group cannot tell who posted it; switch it on the lookups menu.",
            ),
            Kind::Trx => self.t(
                "群裡發 trx，查 TRX 現價、24 小時漲跌與最高最低（歐易），並按 z0 的支付寶最低賣價換算人民幣。所有成員都能用。",
                "群里发 trx，查 TRX 现价、24 小时涨跌与最高最低（欧易），并按 z0 的支付宝最低卖价换算人民币。所有成员都能用。",
                "Send trx in the group for TRX's price, 24h change, high and low (OKX), in yuan at the lowest z0 offer. Anyone can ask.",
            ),
            Kind::Coin => self.t(
                "群裡只發一個幣種代號（例如 btc），查它在歐易的 USDT 現價、24 小時漲跌與最高最低；歐易沒有的代號不回應。所有成員都能用。",
                "群里只发一个币种代号（例如 btc），查它在欧易的 USDT 现价、24 小时涨跌与最高最低；欧易没有的代号不回应。所有成员都能用。",
                "Send a coin code alone (e.g. btc) for its OKX price in USDT, 24h change, high and low; codes OKX doesn't list get no answer. Anyone can ask.",
            ),
            Kind::Ton => self.t(
                "管理員（含群主）在群裡發的訊息含 TON 地址時，查 TON 與 USDT 餘額和最近 5 筆 USDT 轉帳；一則最多查 3 個地址。只查公開資料，不能當作收款確認。「地址隱私」開著時，發地址的那則訊息會立刻刪除、結果不引用它，群裡看不出是誰發的；在查詢功能首頁切換。",
                "管理员（含群主）在群里发的消息含 TON 地址时，查 TON 与 USDT 余额和最近 5 笔 USDT 转账；一条最多查 3 个地址。只查公开数据，不能作为收款确认。「地址隐私」开着时，发地址的那条消息会立刻删除、结果不引用它，群里看不出是谁发的；在查询功能首页切换。",
                "When an administrator (the owner included) posts a TON address, its TON and USDT balances and last 5 USDT transfers are shown; up to 3 addresses a message. Public data only, not proof of payment. With address privacy on, the message that posted the address is deleted at once and the answer does not reply to it, so the group cannot tell who posted it; switch it on the lookups menu.",
            ),
        };
        let mut lines = vec![
            self.state_line(
                self.t("狀態", "状态", "Status"),
                self.flag("query", &enabled),
            ),
            format!(
                "{}: {}",
                self.t("刪除結果", "删除结果", "Delete results"),
                match after {
                    0 => self.t("否", "否", "No").to_owned(),
                    after => format!(
                        "{} {}",
                        self.t("發出後", "发出后", "after"),
                        self.duration(after)
                    ),
                }
            ),
        ];
        if kind.admins_only() {
            lines.push(self.state_line(
                self.t("地址隱私", "地址隐私", "Address privacy"),
                self.flag("query", "address_private"),
            ));
        }
        let text = self.header(kind.emoji(), kind.name(self.language), Some(desc), &lines);
        let rows = vec![
            self.switch(self.t("狀態", "状态", "Status"), "query", &enabled),
            vec![self.heading(self.t(
                "刪除結果 (分鐘) ⬇️",
                "删除结果 (分钟) ⬇️",
                "Delete results (min) ⬇️",
            ))],
            self.presets(
                None,
                "query",
                &delete,
                &[
                    (0, self.t("否", "否", "No")),
                    (presets[0], "1"),
                    (presets[1], "5"),
                    (presets[2], "10"),
                ],
            ),
            // A typed time (to the second) shows here, ticked.
            vec![if after > 0 && !presets.contains(&after) {
                self.opt(
                    &format!(
                        "✏️ {}（{}）",
                        self.t("自訂", "自定义", "Custom"),
                        self.duration(after)
                    ),
                    true,
                    self.cb_f("query", &delete),
                )
            } else {
                Self::act(
                    "✏️",
                    self.t("自訂刪除時間", "自定义删除时间", "Custom delete time"),
                    self.cb_f("query", &delete),
                )
            }],
            self.back(),
        ];
        self.menu(text, rows)
    }

    fn media_label(&self, kind: &str) -> &'static str {
        match kind {
            "video" => self.t("影片 MP4", "视频 MP4", "Video (MP4)"),
            "animation" => "GIF",
            "photo" => self.t("圖片", "图片", "Photo"),
            "sticker" => self.t("貼紙", "贴纸", "Sticker"),
            "document" => self.t("檔案", "文件", "File"),
            "voice" => self.t("語音", "语音", "Voice"),
            "video_note" => self.t("圓形影片", "圆形视频", "Video note"),
            _ => self.t("音樂", "音乐", "Audio"),
        }
    }

    /// 定時消息批量工具 (09-28): the chat's switch; the tools themselves are
    /// on the scheduled-post pages.
    async fn postbatch(&mut self) -> Result<Effect> {
        self.load(&["postbatch"]).await?;
        let status = self.t("狀態", "状态", "Status");
        let text = self.header(
            "postbatch",
            &ui::module_name(self.language, "postbatch"),
            Some(&ui::text(self.language, "pb.lock_body")),
            &[self.state_line(status, self.flag("postbatch", "enabled"))],
        );
        let rows = vec![
            self.switch(status, "postbatch", "enabled"),
            vec![Self::act(
                "⏱",
                self.t("定時消息", "定时消息", "Scheduled posts"),
                format!("lib:ann:{}:0", self.scope.chat),
            )],
            self.back(),
        ];
        Ok(self.menu(text, rows))
    }
    async fn delete(&mut self) -> Result<Effect> {
        use crate::content::message::{DeleteSettings, MEDIA_KINDS};
        self.load(&["delete"]).await?;
        let settings: DeleteSettings =
            serde_json::from_value(self.v("delete", "media_kinds").clone())
                .map(|media_kinds| DeleteSettings {
                    media_kinds,
                    ..Default::default()
                })
                .unwrap_or_default();
        let covered: Vec<&str> = MEDIA_KINDS
            .into_iter()
            .filter(|k| settings.covers(k))
            .collect();
        // Each kind as set, else as the old single switch was.
        let legacy = self.flag("delete", "service");
        let on = |field: &str| self.v("delete", field).as_bool().unwrap_or(legacy);
        let kinds = [
            ("join", self.t("入群訊息", "入群消息", "Joins")),
            ("leave", self.t("退群訊息", "退群消息", "Leaves")),
            ("boost", self.t("助推訊息", "助推消息", "Boosts")),
            ("pin", self.t("置頂訊息", "置顶消息", "Pins")),
            ("photo", self.t("修改頭像", "修改头像", "Photo changes")),
            ("title", self.t("修改名稱", "修改名称", "Title changes")),
        ];
        let mut lines: Vec<String> = kinds
            .iter()
            .map(|(field, label)| format!("{label}: {}", Self::yes_no(on(field))))
            .collect();
        // 邀請連結訊息 (10-01): /link's answer; on unless turned off.
        let invite_label = self.t("邀請連結訊息", "邀请链接消息", "Invite link replies");
        let invite_on = self.v("delete", "invite_link").as_bool().unwrap_or(true);
        let invite_after = match self.int("delete", "invite_link_after") {
            0 => crate::content::message::INVITE_LINK_SECONDS,
            after => after,
        };
        lines.push(if invite_on {
            format!(
                "{invite_label}: {}（{}{}）",
                Self::yes_no(true),
                self.duration(invite_after),
                self.t("後刪除", "后删除", " then deleted")
            )
        } else {
            format!("{invite_label}: {}", Self::yes_no(false))
        });
        // 刪除已編輯訊息 (1.1 補六十一, 10-28): off unless turned on.
        let edited_label = self.t("已編輯訊息", "已编辑消息", "Edited messages");
        let edited_on = self.flag("delete", "edited");
        lines.push(format!("{edited_label}: {}", Self::yes_no(edited_on)));
        lines.extend([
            format!(
                "{}: {}",
                self.t("媒體刪除", "媒体删除", "Delete media after"),
                match self.int("delete", "media_after") {
                    0 => self.t("否", "否", "No").to_owned(),
                    after => format!(
                        "{} {}",
                        self.t("發出後", "发出后", ""),
                        self.duration(after)
                    )
                    .trim()
                    .to_owned(),
                }
            ),
            format!(
                "{}: {}",
                self.t("刪除種類", "删除种类", "Media kinds"),
                if covered.len() == MEDIA_KINDS.len() {
                    self.t("全部", "全部", "all").to_owned()
                } else {
                    covered
                        .iter()
                        .map(|k| self.media_label(k))
                        .collect::<Vec<_>>()
                        .join(self.t("、", "、", ", "))
                }
            ),
        ]);
        let text = self.header(
            "delete",
            self.t(
                "自動刪除系統訊息",
                "自动删除系统消息",
                "Auto-delete service messages",
            ),
            Some(self.t(
                "啟用後，機器人會自動刪除相應的系統訊息；邀請連結訊息開啟時，群裡 /link 的回覆在設定時間後刪除（預設 5 分鐘）；已編輯訊息開啟時，成員改過內容的訊息立刻刪除、不通知，管理員和白名單不刪；媒體刪除開啟時，勾選種類的媒體會在設定時間後刪除，管理員和群主發的也刪，只有白名單上的人不刪。影片上傳後一律是 MP4、動圖一律是 GIF，不用分格式。",
                "启用后，机器人会自动删除相应的系统消息；邀请链接消息开启时，群里 /link 的回复在设定时间后删除（默认 5 分钟）；已编辑消息开启时，成员改过内容的消息立刻删除、不通知，管理员和白名单不删；媒体删除开启时，勾选种类的媒体会在设定时间后删除，管理员和群主发的也删，只有白名单上的人不删。视频上传后一律是 MP4、动图一律是 GIF，不用区分格式。",
                "When enabled the bot removes the matching service messages; with invite link replies on, /link's answer goes after the set time (5 minutes unless changed); with edited messages on, a member's message goes at once, without notice, once its content is changed (administrators' and whitelisted members' stay); with media deletion on, the checked kinds are removed after the set time, administrators' and the owner's too; only whitelisted members' stay. Videos always arrive as MP4 and GIFs as GIF, whatever was uploaded.",
            )),
            &lines,
        );
        let mut rows: Vec<Vec<Value>> = kinds
            .iter()
            .map(|(field, label)| {
                let set = on(field);
                vec![
                    self.label(label),
                    self.opt(
                        self.t("開啟", "开启", "On"),
                        set,
                        self.cb_s("delete", field, "true"),
                    ),
                    self.opt(
                        self.t("關閉", "关闭", "Off"),
                        !set,
                        self.cb_s("delete", field, "false"),
                    ),
                ]
            })
            .collect();
        rows.push(vec![
            self.label(invite_label),
            self.opt(
                self.t("開啟", "开启", "On"),
                invite_on,
                self.cb_s("delete", "invite_link", "true"),
            ),
            self.opt(
                self.t("關閉", "关闭", "Off"),
                !invite_on,
                self.cb_s("delete", "invite_link", "false"),
            ),
        ]);
        // How long it stays, typed to the second (10-01), while it goes.
        if invite_on {
            rows.push(vec![
                self.label(self.t("邀請連結刪除", "邀请链接删除", "Invite link replies")),
                Self::act(
                    "⏱",
                    self.t("自訂時間", "自定义时间", "Set time"),
                    self.cb_f("delete", "invite_link_after"),
                ),
            ]);
        }
        rows.push(vec![
            self.label(edited_label),
            self.opt(
                self.t("開啟", "开启", "On"),
                edited_on,
                self.cb_s("delete", "edited", "true"),
            ),
            self.opt(
                self.t("關閉", "关闭", "Off"),
                !edited_on,
                self.cb_s("delete", "edited", "false"),
            ),
        ]);
        // The time is typed to the second (09-26: no preset minutes).
        let mut timing = vec![
            self.label(self.t("媒體刪除", "媒体删除", "Media")),
            Self::act(
                "⏱",
                self.t("自訂時間", "自定义时间", "Set time"),
                self.cb_f("delete", "media_after"),
            ),
        ];
        if self.int("delete", "media_after") > 0 {
            timing.push(self.opt(
                self.t("不刪除", "不删除", "Off"),
                false,
                self.cb_p("delete", "media_after", 0),
            ));
        }
        rows.push(timing);
        // Tap to include or leave out a kind, three to a row.
        for chunk in MEDIA_KINDS.chunks(3) {
            rows.push(
                chunk
                    .iter()
                    .map(|kind| {
                        ui::button(
                            format!(
                                "{} {}",
                                Self::yes_no(covered.contains(kind)),
                                self.media_label(kind)
                            ),
                            self.cb_s("delete", "media_toggle", kind),
                        )
                    })
                    .collect(),
            );
        }
        rows.push(self.back());
        Ok(self.menu(text, rows))
    }

    /// Entries the reference panel has no place for.
    async fn more_page(&mut self) -> Result<Effect> {
        let bound: Option<i64> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT active FROM chats WHERE tenant=? AND chat_id=?"),
        )
        .bind(&self.scope.tenant)
        .bind(self.scope.chat)
        .fetch_optional(&self.db.pool)
        .await?;
        let chat = self.scope.chat;
        let text = self.header("⋯", self.t("更多", "更多", "More"), None, &[]);
        let mut rows = vec![vec![
            emoji::button(
                "autobutton",
                ui::module_name(self.language, "autobutton"),
                format!("m:{chat}:autobutton"),
            ),
            emoji::button(
                "reaction",
                ui::text(self.language, "reaction"),
                format!("rxlist:{chat}:0"),
            ),
        ]];
        if bound != Some(1) {
            rows.push(vec![emoji::button(
                "bind",
                ui::text(self.language, "bind"),
                format!("bindui:{chat}"),
            )]);
        }
        rows.push(vec![ui::button(
            self.t("« 返回", "« 返回", "« Back"),
            format!("manage:{chat}"),
        )]);
        Ok(self.menu(text, rows))
    }
}
/// A UTC offset as `+8`, `+5:30` or `-3:30` (09-29: half-hour zones read
/// as whole hours).
fn utc_offset(seconds: i32) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let minutes = seconds.unsigned_abs() / 60;
    match minutes % 60 {
        0 => format!("{sign}{}", minutes / 60),
        rest => format!("{sign}{}:{rest:02}", minutes / 60),
    }
}
