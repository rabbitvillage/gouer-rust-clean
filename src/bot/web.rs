//! 網頁後台原生改版 (10-21, 1.1 補五十五; 使用者要參考機器人那種「選群後左側功能選單、
//! 右側設定頁」，網頁另寫原生表單): what the web dashboard asks of the bot. The
//! page is another face, not another logic: a field saved on the page goes
//! through `change_setting`, the same checks, transaction and refusals as a
//! value typed in Telegram; a group's overview is read from what the bot
//! already keeps. Later areas add their own `web_<area>.rs`.
use super::{
    engine::Engine,
    lang,
    permission::{self, Permission},
    settings,
};
use crate::{
    db::now,
    engagement::stats,
    model::{Message, Scope},
    moderation::modlog,
};
use anyhow::Result;
use serde_json::{Map, Value, json};

/// Records the overview lists as the group's latest actions.
pub const RECENT: usize = 5;

impl Engine {
    /// One field of a group's module set from the web page: the bot's own
    /// change (live management check, the module's own checks, its
    /// transaction), noted as the web's (`source: web`), and the same
    /// field's input still awaited in Telegram let go, as a quick value
    /// chosen there does. The module as stored now.
    pub async fn set_setting_from_web(
        &self,
        scope: &Scope,
        module: &str,
        field: &str,
        message: &Message,
        actor: i64,
    ) -> Result<Value> {
        // Not while a group's upgrade moves its data (as an update would).
        let _guard = self.gate.read().await;
        self.change_setting(scope, module, field, message, actor)
            .await?;
        self.db
            .audit(
                scope,
                actor,
                "setting_changed",
                &json!({"module":module,"field":field,"source":"web"}),
            )
            .await?;
        let at = now();
        if let Some(session) = settings::session(&self.db, &self.tenant, actor, at).await?
            && session.chat == scope.chat
            && session.module == module
            && session.field == field
        {
            settings::cancel(&self.db, &self.tenant, actor).await?;
        }
        settings::current(&self.db, scope, module).await
    }

    /// What a settings page shows beside a module's fields, as the Telegram
    /// page shows it (read-only, nothing asked of Telegram): whether the
    /// owners' AI service lets 智慧 verification, AI review, the NSFW check
    /// and the assistant run, whether the deployment serves WebApp
    /// verification, the flood queue now, the group's open or closed state
    /// (night mode, open and close by keyword), and today's counts of the
    /// reaction limit, the AI review and the NSFW check. Whatever cannot be
    /// read is left out; an empty object for the other modules.
    pub async fn setting_status(
        &self,
        scope: &Scope,
        module: &str,
        value: &Value,
        language: &str,
        at: i64,
    ) -> Value {
        use crate::moderation::{ai, nsfw, reactlimit};
        let service = || async {
            ai::service_config(&self.db, &self.tenant)
                .await
                .map(|(service, _)| service)
                .ok()
        };
        let mut status = Map::new();
        match module {
            "verification" => {
                if let Some(service) = service().await {
                    status.insert("smart".into(), json!(service.ready()));
                }
                status.insert(
                    "webapp".into(),
                    json!(crate::clonerun::webapp_available(&self.tenant)),
                );
            }
            "ai" => {
                if let Some(service) = service().await {
                    status.insert(
                        "service".into(),
                        json!({"filled": service.filled(), "ready": service.ready()}),
                    );
                }
                if let Ok(today) = ai::today(&self.db, &self.tenant, Some(scope.chat), at).await {
                    status.insert(
                        "today".into(),
                        json!({"reviewed": today.reviewed, "removed": today.removed}),
                    );
                }
            }
            "nsfw" => {
                if let Some(service) = service().await {
                    status.insert(
                        "service".into(),
                        json!({"ready": service.ready(), "vision": service.vision_ready()}),
                    );
                }
                if let Ok(usage) = nsfw::usage_today(&self.db, scope, at).await {
                    status.insert(
                        "today".into(),
                        json!({"checks": usage.checks, "blocked": usage.blocked, "skipped": usage.skipped, "failed": usage.failed}),
                    );
                }
            }
            "aichat" => {
                if let Some(service) = service().await {
                    status.insert(
                        "service".into(),
                        json!({"ready": service.ready(), "chat": service.chat_ready()}),
                    );
                }
            }
            "reactlimit" => {
                let limit = value["daily_limit"].as_i64().unwrap_or(0);
                if let Ok(today) = reactlimit::today(&self.db, scope, limit, at).await {
                    status.insert(
                        "today".into(),
                        json!({"members": today.members, "most": today.most, "over": today.over}),
                    );
                }
            }
            "floodgate" => {
                if let Ok((on, waiting, answering, passed)) =
                    crate::floodgate::status(&self.db, scope, at).await
                {
                    status.insert(
                        "queue".into(),
                        json!({"on": on, "waiting": waiting, "answering": answering, "passed": passed}),
                    );
                }
            }
            "night" | "toggle" => {
                if let Ok(text) = crate::content::group::status(&self.db, scope, language).await {
                    status.insert("group_state".into(), json!(text));
                }
            }
            _ => {}
        }
        Value::Object(status)
    }

    /// 重新查驗群組權限 from the web page (night mode's and open and close by
    /// keyword's): the bot's own check (`group::verify_current`, the live
    /// management check and the bot's right to restrict members), while no
    /// group's upgrade moves its data. Its answer, in the reader's language.
    pub async fn check_group_state_from_web(
        &self,
        scope: &Scope,
        actor: i64,
        language: &str,
    ) -> Result<String> {
        let _guard = self.gate.read().await;
        crate::content::group::verify_current(self, scope, actor, language, now()).await
    }

    /// 自動刪除's media kind `kind` covered (`on`) or not, from the web page:
    /// the bot's own flip (`media_toggle`) when the kind is not so already,
    /// so a click sent twice, or on a page behind the times, flips nothing
    /// back (only whoever may change it hears so: the live management
    /// check). The module as stored now.
    pub async fn set_media_kind_from_web(
        &self,
        scope: &Scope,
        kind: &str,
        on: bool,
        message: &Message,
        actor: i64,
    ) -> Result<Value> {
        let current = settings::current(&self.db, scope, "delete").await?;
        let covered =
            serde_json::from_value::<crate::content::message::DeleteSettings>(current.clone())
                .map(|delete| delete.covers(kind))
                .unwrap_or(false);
        if covered == on {
            self.require_manage(scope.chat, actor).await?;
            return Ok(current);
        }
        self.set_setting_from_web(scope, "delete", "media_toggle", message, actor)
            .await
    }

    /// A group's (or channel's) overview for the web page: its name, kind
    /// and size (the panel's cached lookup), whether it is bound, this bot's
    /// rights there, which modules are on, today's and yesterday's numbers
    /// and the latest actions on record. Opening it is a view
    /// (`require_manage_view`). Whatever cannot be read is `null` (or left
    /// out), never a failure of the whole page. The actions on record are
    /// in `language`, the page's own (網頁語言) when it has one.
    pub async fn group_overview(&self, chat: i64, actor: i64, language: &str) -> Result<Value> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        let scope = self.scope(chat);
        let stored: Option<(String, String, i64)> = sqlx::query_as(
            &self
                .db
                .sql("SELECT kind,title,active FROM chats WHERE tenant=? AND chat_id=?"),
        )
        .bind(&self.tenant)
        .bind(chat)
        .fetch_optional(&self.db.pool)
        .await?;
        let (info, members) = match self.chat_overview(chat).await {
            Ok(overview) => overview,
            Err(error) => {
                tracing::warn!(chat, error = %error, "dashboard overview: the chat could not be looked up");
                (json!({}), None)
            }
        };
        let title = info["title"]
            .as_str()
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .or_else(|| stored.as_ref().map(|s| s.1.clone()))
            .unwrap_or_default();
        let kind = info["type"]
            .as_str()
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .or_else(|| stored.as_ref().map(|s| s.0.clone()))
            .unwrap_or_else(|| "supergroup".into());
        let username = info["username"].as_str().filter(|u| !u.is_empty());
        let rights = match self.cached_member(chat, self.bot_id, at).await {
            Ok(bot) => json!({
                "admin": permission::allowed(&bot, Permission::Manage),
                "delete": permission::allowed(&bot, Permission::Delete),
                "restrict": permission::allowed(&bot, Permission::Restrict),
                "pin": permission::allowed(&bot, Permission::Pin),
                "invite": permission::allowed(&bot, Permission::Invite),
            }),
            Err(error) => {
                tracing::warn!(chat, error = %error, "dashboard overview: the bot's rights could not be looked up");
                json!({"admin":false,"delete":false,"restrict":false,"pin":false,"invite":false})
            }
        };
        let mut enabled = Map::new();
        for module in settings::modules() {
            let on = if module.fields.iter().any(|f| f.key == "enabled") {
                settings::current(&self.db, &scope, module.key)
                    .await
                    .ok()
                    .and_then(|v| v["enabled"].as_bool())
                    .map(Value::Bool)
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            enabled.insert(module.key.to_owned(), on);
        }
        // The group's own day (統計設定's time zone), as /stats counts it.
        let zone = self
            .db
            .settings::<stats::Settings>(&scope, "stats")
            .await
            .map(|s| s.zone())
            .unwrap_or(chrono_tz::Asia::Shanghai);
        let midnight = stats::day_start(zone, at, 0);
        let today = self.day_numbers(&scope, (midnight, at + 1)).await;
        let yesterday = self
            .day_numbers(&scope, (stats::day_start(zone, at, 1), midnight))
            .await;
        let recent = self.recent_actions(&scope, language, at).await;
        Ok(json!({
            "id": chat,
            "title": title,
            "kind": kind,
            "members": members,
            "bound": stored.as_ref().is_some_and(|s| s.2 == 1),
            "username": username,
            "rights": rights,
            "enabled": enabled,
            "today": today,
            "yesterday": yesterday,
            "recent": recent,
        }))
    }

    /// Joins, leaves, members' messages and actions on record between
    /// `from` and `to`; each `null` when it cannot be read.
    async fn day_numbers(&self, scope: &Scope, range: (i64, i64)) -> Value {
        let movement = stats::movement(&self.db, scope, range).await.ok();
        let messages = stats::messages(&self.db, scope, self.bot_id, range)
            .await
            .ok();
        let actions: Option<i64> = sqlx::query_scalar(&self.db.sql(
            "SELECT COUNT(*) FROM moderation_log WHERE tenant=? AND chat_id=? AND created_at>=? AND created_at<?",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(range.0)
        .bind(range.1)
        .fetch_one(&self.db.pool)
        .await
        .ok();
        json!({
            "joined": movement.map(|m| m.0),
            "left": movement.map(|m| m.1),
            "messages": messages,
            "actions": actions,
        })
    }

    /// The latest actions on record (處置紀錄), newest first, each in a line
    /// of plain text: what was done, to whom, by whom or by which rule.
    async fn recent_actions(&self, scope: &Scope, language: &str, at: i64) -> Vec<Value> {
        let Ok((records, _)) = modlog::page(&self.db, scope, None, 0, at).await else {
            return vec![];
        };
        let records: Vec<modlog::Record> = records.into_iter().take(RECENT).collect();
        let people: Vec<i64> = records
            .iter()
            .flat_map(|r| [r.entry.target, r.entry.actor])
            .collect();
        let names = stats::names(&self.db, &self.tenant, &people)
            .await
            .unwrap_or_else(|_| people.iter().map(i64::to_string).collect());
        records
            .iter()
            .enumerate()
            .map(|(index, record)| {
                let entry = &record.entry;
                let by = if entry.actor == 0 {
                    rule_word(language, &entry.source).to_owned()
                } else {
                    names[index * 2 + 1].clone()
                };
                json!({
                    "at": record.at,
                    "text": format!(
                        "{} · {} · {by}",
                        action_word(language, &entry.action),
                        names[index * 2]
                    ),
                })
            })
            .collect()
    }
}

/// What was done, as the overview names it.
fn action_word<'a>(language: &str, action: &'a str) -> &'a str {
    let tr = |tw: &'a str, cn: &'a str, en: &'a str| lang::choose(language, tw, cn, en);
    match action {
        "warn" => tr("警告", "警告", "Warned"),
        "revoke" => tr("撤銷警告", "撤销警告", "Warning taken back"),
        "mute" => tr("禁言", "禁言", "Muted"),
        "unmute" => tr("解除禁言", "解除禁言", "Unmuted"),
        "ban" => tr("封禁", "封禁", "Banned"),
        "unban" => tr("解封", "解封", "Unbanned"),
        "kick" => tr("踢出", "踢出", "Kicked"),
        "bite" => tr("咬他", "咬他", "Bitten"),
        other => other,
    }
}
/// The rule that acted on its own (actor 0).
fn rule_word(language: &str, source: &str) -> &'static str {
    let tr =
        |tw: &'static str, cn: &'static str, en: &'static str| lang::choose(language, tw, cn, en);
    match source {
        "words" => tr("違禁詞", "违禁词", "Banned words"),
        "spam" => tr("反垃圾", "反垃圾", "Anti-spam"),
        "speak" => tr("發言檢查", "发言检查", "Member checks"),
        "ai" => tr("AI 審核", "AI 审核", "AI review"),
        "nsfw" => tr("色情檢測", "色情检测", "NSFW check"),
        "reactlimit" => tr("表情回應上限", "表情回应上限", "Reaction limit"),
        "quickleave" => tr("閃退屏蔽", "闪退屏蔽", "Quick-leave ban"),
        "guest" => tr("訪客機器人封禁", "访客机器人封禁", "Guest bot ban"),
        "appeal" => tr("自助解封", "自助解封", "Self-service unmute"),
        _ => tr("機器人", "机器人", "The bot"),
    }
}

/// A field's help on the web page: the range it takes and what its special
/// values mean, in the reader's language; `None` when its name says it all.
/// (The Telegram prompts say how to type a value; the page has controls.)
pub fn field_help(language: &str, module: &str, field: &str) -> Option<String> {
    use settings::Input;
    let tr =
        |tw: &'static str, cn: &'static str, en: &'static str| lang::choose(language, tw, cn, en);
    let spec = settings::module(module).ok()?;
    let input = spec.fields.iter().find(|f| f.key == field)?.input;
    let keeps = |min: i64| {
        if min == 0
            && (field.ends_with("after") || field == "delete_entry" || field == "card_seconds")
        {
            tr("0＝不刪除。", "0＝不删除。", " 0 = keep.")
        } else {
            ""
        }
    };
    Some(match input {
        Input::Integer(..)
            if settings::CLOCK_FIELDS
                .iter()
                .any(|(k, f, _)| *k == module && *f == field) =>
        {
            tr(
                "時間精確到分鐘，例如 23:30。",
                "时间精确到分钟，例如 23:30。",
                "A time of day to the minute, e.g. 23:30.",
            )
            .to_owned()
        }
        Input::Integer(min, max) if settings::DURATION_FIELDS.contains(&(module, field)) => {
            let unlimited = (module, field) == ("ai", "appeal_deadline");
            format!(
                "{}{min}–{max}{}{}",
                tr("以秒計：", "以秒计：", "In seconds: "),
                tr(" 秒。", " 秒。", "."),
                if unlimited {
                    tr("0＝不限。", "0＝不限。", " 0 = no limit.")
                } else {
                    keeps(min)
                }
            )
        }
        Input::Integer(..) if field == "push_chat" => {
            tr(
                "頻道編號（-100 開頭的負數）；0＝不推播。",
                "频道编号（-100 开头的负数）；0＝不推送。",
                "The channel's ID (a negative number starting with -100); 0 = none.",
            )
            .to_owned()
        }
        Input::Integer(min, max) => {
            let zero = match (module, field) {
                ("points", "message_daily_cap" | "min_length" | "invite_daily_limit") => {
                    tr("0＝不限。", "0＝不限。", " 0 = no limit.")
                }
                ("warn" | "invite", "expire_days") => {
                    tr("0＝永不過期。", "0＝永不过期。", " 0 = never.")
                }
                _ => keeps(min),
            };
            format!(
                "{}{min}–{max}{}{zero}",
                tr("範圍 ", "范围 ", "From "),
                tr("。", "。", "."),
            )
            .replace("–", if language == "en" { " to " } else { "–" })
        }
        Input::Text if field == "timezone" => tr(
            "時區名稱，例如 Asia/Taipei。",
            "时区名称，例如 Asia/Taipei。",
            "A time zone, e.g. Asia/Taipei.",
        )
        .to_owned(),
        Input::Text if settings::CLEARABLE_FIELDS.contains(&(module, field)) => tr(
            "可以留空。",
            "可以留空。",
            "May be left empty.",
        )
        .to_owned(),
        Input::Lines if field == "required_channels" => tr(
            "每行一個頻道編號（-100 開頭）。機器人要是該頻道的管理員，查不到的頻道不會存檔。",
            "每行一个频道编号（-100 开头）。机器人要是该频道的管理员，查不到的频道不会保存。",
            "One channel ID per line (starting with -100). The bot must administer the channel; one it cannot check is not saved.",
        )
        .to_owned(),
        Input::Lines if field == "whitelist" => tr(
            "每行一個使用者編號。",
            "每行一个用户编号。",
            "One user ID per line.",
        )
        .to_owned(),
        Input::Lines if module == "aichat" => tr(
            "最多 5 個，每個 1 到 20 字。",
            "最多 5 个，每个 1 到 20 字。",
            "Up to 5, 1 to 20 characters each.",
        )
        .to_owned(),
        Input::Lines => tr("每行一個。", "每行一个。", "One per line.").to_owned(),
        Input::ContentText if module == "welcome" => tr(
            "可用變數：{AT} @ 新成員、{MENTION} 新成員的名字（可點）、{NAME} 新成員的名字、{GROUPNAME} 群名。",
            "可用变量：{AT} @ 新成员、{MENTION} 新成员的名字（可点）、{NAME} 新成员的名字、{GROUPNAME} 群名。",
            "Variables: {AT} @ the newcomer, {MENTION} their name, linked, {NAME} their name, {GROUPNAME} the group's name.",
        )
        .to_owned(),
        Input::Bool if (module, field) == ("delete", "edited") => tr(
            "成員改過內容的訊息立刻刪除、不通知；管理員和白名單不刪。",
            "成员改过内容的消息立刻删除、不通知；管理员和白名单不删。",
            "A member's message goes at once, without notice, once its content is changed; administrators' and whitelisted members' stay.",
        )
        .to_owned(),
        Input::Media => tr(
            "圖片、影片、動圖或檔案；配媒體時文字最多 1024 字。",
            "图片、视频、动图或文件；配媒体时文字最多 1024 字。",
            "A photo, video, GIF or file; with media the text is at most 1024 characters.",
        )
        .to_owned(),
        _ => return None,
    })
}
