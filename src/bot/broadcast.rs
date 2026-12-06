//! 廣播 (10-19, the 業主: 要新增一個發送訊息給這些機器人使用者（加入群組的
//! 行為人）的廣播，為未來活躍人數打基礎): the bot's owners write one notice
//! to the people who enabled the bot, and the bot keeps who those people are.
//!
//! Two parts:
//!
//! * `bot_activations`: whoever brings the bot into a group (`added`), makes
//!   it an administrator (`promoted`), binds the group (`bound`), or is the
//!   group's creator on record (`creator`), each with first and last time
//!   and whether the bot could last reach them privately. Before, none of
//!   this was kept: `chats.owner_id` had the creator alone. The migration
//!   backfills the creators of the groups already bound.
//! * `/broadcast`: the owners (on a clone, its buyer) pick an audience (💎
//!   paid: clone buyers, on the deployment's own bot only; 🆓 free: the
//!   activators of the groups still enabled, or of every group ever), send
//!   the message as it should look (text with formatting, or a picture with
//!   a caption; link buttons apart), see a preview with the count, and
//!   confirm within a minute. Each person gets one copy, a second apart,
//!   behind everything else the bot sends (`pacer::Class::Background`); a
//!   report job counts what landed and tells the sender. Telegram lets a bot
//!   write only to people who have opened it: those it cannot reach are
//!   counted and remembered (`reachable = -1`), and tried again next time.
//!   One broadcast a day per bot unless GOUER_BROADCAST_DAILY says more.
//! * 💬 私聊過的人 (1.1 補六十五, 11-04, owner: 啟用過＝按過開始的人): a third
//!   audience, off unless ticked, of everyone who has written to the bot or
//!   pressed its buttons privately and has not blocked it
//!   (`private_contacts`, see `db::contacts`): thousands, most of whom met
//!   the bot through a group's join check. A 403 marks them blocked.
use super::{engine::Engine, lang, settings, standing, ui};
use crate::{
    content::message::{Content, parse_buttons_message},
    db::{Database, Job},
    model::{Callback, Effect, Message, Scope, User},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The bot-wide record (chat 0): what was sent, and how it went.
pub const MODULE: &str = "broadcast";
/// An owner's draft, under their own chat.
pub const DRAFT: &str = "broadcast_draft";
/// The input flow's session module.
pub const SESSION: &str = "bcast_ui";
/// The page's callback prefix.
pub const PREFIX: &str = "bc:";
/// The job that counts a batch and reports it.
pub const REPORT: &str = "broadcast_report";
/// How long a preview's confirmation stays valid.
pub const CONFIRM_SECONDS: i64 = 60;
/// Broadcasts a day per bot when GOUER_BROADCAST_DAILY is not set.
pub const DEFAULT_DAILY: i64 = 1;
/// Batches kept on the record.
pub const HISTORY: usize = 12;
/// The report waits this long between looks while sends are still out.
const REPORT_WAIT: i64 = 60;
/// …and gives up waiting after this many looks (two hours).
const REPORT_LOOKS: i64 = 120;
/// Longest text shown of the content on the page.
const SHOWN: usize = 60;
/// The activation roles on record.
pub const ROLES: [&str; 4] = ["added", "promoted", "bound", "creator"];

/// Broadcasts a day: GOUER_BROADCAST_DAILY, 0 for no limit; unset or not a
/// number is the default.
pub fn daily_limit() -> i64 {
    crate::config::optional("GOUER_BROADCAST_DAILY")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|v| *v >= 0)
        .unwrap_or(DEFAULT_DAILY)
}

/// `user` did `role` for `chat` at `at`: first time kept, last time moved.
pub async fn record_activation(
    db: &Database,
    tenant: &str,
    chat: i64,
    user: i64,
    role: &str,
    at: i64,
) -> Result<()> {
    if user <= 0 || chat >= 0 || !ROLES.contains(&role) {
        return Ok(());
    }
    sqlx::query(&db.sql(
        "INSERT OR IGNORE INTO bot_activations (tenant,chat_id,user_id,role,first_at,last_at,reachable) VALUES (?,?,?,?,?,?,0)",
    ))
    .bind(tenant)
    .bind(chat)
    .bind(user)
    .bind(role)
    .bind(at)
    .bind(at)
    .execute(&db.pool)
    .await?;
    sqlx::query(&db.sql(
        "UPDATE bot_activations SET last_at=? WHERE tenant=? AND chat_id=? AND user_id=? AND role=? AND last_at<?",
    ))
    .bind(at)
    .bind(tenant)
    .bind(chat)
    .bind(user)
    .bind(role)
    .bind(at)
    .execute(&db.pool)
    .await?;
    Ok(())
}
/// What the last private send to `user` came to: 1 landed, -1 refused.
pub async fn mark_reachable(db: &Database, tenant: &str, user: i64, reachable: i64) -> Result<()> {
    sqlx::query(&db.sql("UPDATE bot_activations SET reachable=? WHERE tenant=? AND user_id=?"))
        .bind(reachable)
        .bind(tenant)
        .bind(user)
        .execute(&db.pool)
        .await?;
    Ok(())
}
/// The activation rows of `chat`, as (user, role), for tests and queries.
pub async fn activations(db: &Database, tenant: &str, chat: i64) -> Result<Vec<(i64, String)>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT user_id,role FROM bot_activations WHERE tenant=? AND chat_id=? ORDER BY user_id,role",
    ))
    .bind(tenant)
    .bind(chat)
    .fetch_all(&db.pool)
    .await?)
}

/// An owner's broadcast in the making.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    /// 💎 clone buyers (the deployment's own bot only).
    pub paid: bool,
    /// 🆓 the activators of the enabled groups.
    pub free: bool,
    /// …and of the groups the bot has left or was never bound in.
    pub inactive: bool,
    /// 💬 everyone who has opened the bot privately and not blocked it
    /// (1.1 補六十五); off unless ticked.
    pub chatted: bool,
    /// The message, as sent to the bot; none yet is nothing to send.
    pub content: Option<Content>,
    /// Link buttons under it, set apart.
    pub buttons: Vec<Vec<Value>>,
    /// When the preview was last shown; the confirmation is good for
    /// `CONFIRM_SECONDS` after it.
    pub previewed_at: i64,
}
impl Default for Draft {
    fn default() -> Self {
        Self {
            paid: true,
            free: true,
            inactive: false,
            chatted: false,
            content: None,
            buttons: vec![],
            previewed_at: 0,
        }
    }
}
impl Draft {
    /// The message as it goes to `chat`, buttons included.
    pub fn render(&self, chat: i64) -> Result<Effect> {
        let mut content = self
            .content
            .clone()
            .context("還沒有設定廣播內容：先按「✏️ 內容」傳一則訊息。")?;
        content.buttons = self.buttons.clone();
        content.render(chat, None, "")
    }
}
/// One broadcast sent.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Batch {
    pub id: String,
    pub at: i64,
    pub by: i64,
    pub paid: bool,
    pub free: bool,
    pub inactive: bool,
    pub chatted: bool,
    pub recipients: i64,
    pub delivered: i64,
    pub failed: i64,
    pub uncertain: i64,
    /// The report has been made.
    pub done: bool,
    /// The text's first words, for the record.
    pub summary: String,
}
/// The bot-wide record.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub batches: Vec<Batch>,
}
impl Record {
    /// Batches sent in the day before `at`.
    pub fn sent_today(&self, at: i64) -> i64 {
        self.batches
            .iter()
            .filter(|b| b.at > at - 86_400 && b.at <= at)
            .count() as i64
    }
}
fn record_scope(tenant: &str) -> Scope {
    Scope {
        tenant: tenant.into(),
        chat: 0,
    }
}
pub async fn record(db: &Database, tenant: &str) -> Result<Record> {
    db.settings(&record_scope(tenant), MODULE).await
}

/// Who a draft reaches.
#[derive(Clone, Debug, Default)]
pub struct Audience {
    pub paid: BTreeSet<i64>,
    pub free: BTreeSet<i64>,
    /// 💬 who has opened the bot privately and not blocked it.
    pub chatted: BTreeSet<i64>,
    /// Everyone once (the sender is in none of the sets).
    pub all: BTreeSet<i64>,
    /// Of `all`, those the last send could not reach.
    pub unreachable: usize,
}
pub async fn audience(db: &Database, tenant: &str, draft: &Draft, sender: i64) -> Result<Audience> {
    let mut audience = Audience::default();
    // Clone buyers are the deployment's own bot's customers; a clone sells
    // no clones (`standing`).
    if draft.paid && db.clone_buyer(tenant).await?.is_none() {
        let buyers: Vec<i64> = sqlx::query_scalar(
            &db.sql("SELECT DISTINCT owner_id FROM child_bots WHERE owner_id>0"),
        )
        .fetch_all(&db.pool)
        .await?;
        audience.paid = buyers.into_iter().filter(|user| *user != sender).collect();
    }
    if draft.free {
        let people: Vec<i64> = sqlx::query_scalar(&db.sql(
            "SELECT DISTINCT a.user_id FROM bot_activations a LEFT JOIN chats c ON c.tenant=a.tenant AND c.chat_id=a.chat_id WHERE a.tenant=? AND a.user_id>0 AND (c.active=1 OR ?=1)",
        ))
        .bind(tenant)
        .bind(i64::from(draft.inactive))
        .fetch_all(&db.pool)
        .await?;
        audience.free = people.into_iter().filter(|user| *user != sender).collect();
    }
    if draft.chatted {
        audience.chatted = db
            .open_contacts(tenant)
            .await?
            .into_iter()
            .filter(|user| *user != sender)
            .collect();
    }
    audience.all = audience
        .paid
        .iter()
        .chain(&audience.free)
        .chain(&audience.chatted)
        .copied()
        .collect();
    if !audience.all.is_empty() {
        let refused: Vec<i64> = sqlx::query_scalar(
            &db.sql("SELECT DISTINCT user_id FROM bot_activations WHERE tenant=? AND reachable=-1"),
        )
        .bind(tenant)
        .fetch_all(&db.pool)
        .await?;
        audience.unreachable = refused
            .iter()
            .filter(|user| audience.all.contains(user))
            .count();
    }
    Ok(audience)
}

fn batch_prefix(tenant: &str, batch: &str) -> String {
    format!("{tenant}:bcast:{batch}:")
}
pub fn job_id(tenant: &str, batch: &str, user: i64) -> String {
    format!("{}{user}", batch_prefix(tenant, batch))
}
pub fn report_id(tenant: &str, batch: &str) -> String {
    format!("{}report", batch_prefix(tenant, batch))
}
/// Seconds the sends of `count` people take, a second apart; two hours and
/// more in hours, to a tenth (thousands of 💬 people, 1.1 補六十五).
pub fn duration_text(language: &str, count: usize) -> String {
    let seconds = count as i64;
    if seconds < 90 {
        format!("{seconds} {}", lang::choose(language, "秒", "秒", "s"))
    } else if seconds >= 7200 {
        format!(
            "{:.1} {}",
            seconds as f64 / 3600.0,
            lang::choose(language, "小時", "小时", "h")
        )
    } else {
        format!(
            "{} {}",
            (seconds + 59) / 60,
            lang::choose(language, "分鐘", "分钟", "min")
        )
    }
}

/// Queue `draft` to its audience as `actor`'s batch: one send a person, a
/// second apart, and the report after the last. The record and the audit
/// log note it. Refused when nobody is reached or today's limit is used up.
pub async fn send(engine: &Engine, actor: i64, draft: &Draft, at: i64) -> Result<Batch> {
    // Nothing to send is refused before anyone is counted.
    let _ = draft.render(actor)?;
    let audience = audience(&engine.db, &engine.tenant, draft, actor).await?;
    if audience.all.is_empty() {
        bail!("沒有可以寄的人：請勾選對象，或等有人啟用機器人。");
    }
    let mut record = record(&engine.db, &engine.tenant).await?;
    let limit = daily_limit();
    if limit > 0 && record.sent_today(at) >= limit {
        bail!(format!(
            "今天已經發過 {} 次（每天最多 {limit} 次），明天再發。",
            record.sent_today(at)
        ));
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let summary = draft
        .content
        .as_ref()
        .map(|c| ui::short(&c.text, SHOWN))
        .unwrap_or_default();
    let mut tx = engine.db.pool.begin().await?;
    let mut due = at;
    for user in &audience.all {
        let mut effect = draft.render(*user)?;
        effect.body["_broadcast"] = json!({"batch": id, "user": user});
        engine
            .db
            .enqueue_tx(
                &mut tx,
                &job_id(&engine.tenant, &id, *user),
                &engine.tenant,
                *user,
                "telegram",
                &serde_json::to_value(effect)?,
                due,
            )
            .await?;
        due += 1;
    }
    engine
        .db
        .enqueue_tx(
            &mut tx,
            &report_id(&engine.tenant, &id),
            &engine.tenant,
            actor,
            REPORT,
            &json!({"batch": id, "by": actor}),
            due + REPORT_WAIT / 2,
        )
        .await?;
    tx.commit().await?;
    let batch = Batch {
        id: id.clone(),
        at,
        by: actor,
        paid: draft.paid,
        free: draft.free,
        inactive: draft.inactive,
        chatted: draft.chatted,
        recipients: audience.all.len() as i64,
        summary: summary.clone(),
        ..Batch::default()
    };
    record.batches.push(batch.clone());
    while record.batches.len() > HISTORY {
        record.batches.remove(0);
    }
    engine
        .db
        .put_settings(&record_scope(&engine.tenant), MODULE, &record)
        .await?;
    engine
        .db
        .audit(
            &record_scope(&engine.tenant),
            actor,
            "broadcast_sent",
            &json!({
                "batch": id,
                "paid": draft.paid,
                "free": draft.free,
                "inactive": draft.inactive,
                "chatted": draft.chatted,
                "recipients": audience.all.len(),
                "paid_count": audience.paid.len(),
                "free_count": audience.free.len(),
                "chatted_count": audience.chatted.len(),
                "summary": summary,
            }),
        )
        .await?;
    Ok(batch)
}

/// The report job: once every send of the batch has an outcome (or two
/// hours have passed), count them, remember who could not be reached, note
/// the record and tell the sender; while sends are still out, look again in
/// a minute.
pub async fn run_report(engine: &Engine, job: &Job, at: i64) -> Result<()> {
    let batch = job.body["batch"].as_str().context("missing batch")?;
    let by = job.body["by"].as_i64().context("missing sender")?;
    let rows: Vec<(i64, String, String)> = sqlx::query_as(&engine.db.sql(
        "SELECT chat_id,state,last_error FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ?",
    ))
    .bind(&engine.tenant)
    .bind(format!("{}%", batch_prefix(&engine.tenant, batch)))
    .fetch_all(&engine.db.pool)
    .await?;
    let (mut delivered, mut failed, mut uncertain, mut open) = (0i64, 0i64, 0i64, 0i64);
    let mut landed = vec![];
    let mut refused = vec![];
    for (user, state, error) in &rows {
        match state.as_str() {
            "delivered" | "done" => {
                delivered += 1;
                landed.push(*user);
            }
            "failed" | "cancelled" => {
                failed += 1;
                if error.ends_with("403") {
                    refused.push(*user);
                }
            }
            "uncertain" | "quarantined" => uncertain += 1,
            _ => open += 1,
        }
    }
    if open > 0 && job.attempts < REPORT_LOOKS {
        engine
            .db
            .finish_job(
                &job.id,
                "pending",
                "broadcast still sending",
                at + REPORT_WAIT,
            )
            .await?;
        return Ok(());
    }
    // A send that landed is a private chat open (1.1 補六十五); a refusal
    // is a block, for those on record.
    for user in landed {
        mark_reachable(&engine.db, &engine.tenant, user, 1).await?;
        engine
            .db
            .note_contact(
                &engine.tenant,
                crate::db::contacts::Contact {
                    user,
                    blocked: false,
                },
                at,
            )
            .await?;
    }
    for user in refused {
        mark_reachable(&engine.db, &engine.tenant, user, -1).await?;
        engine.db.contact_refused(&engine.tenant, user, at).await?;
    }
    let mut record = record(&engine.db, &engine.tenant).await?;
    let recipients = rows.len() as i64;
    if let Some(entry) = record.batches.iter_mut().find(|b| b.id == batch) {
        entry.delivered = delivered;
        entry.failed = failed;
        entry.uncertain = uncertain + open;
        entry.done = true;
    }
    engine
        .db
        .put_settings(&record_scope(&engine.tenant), MODULE, &record)
        .await?;
    let (language, _) = engine.db.preferences(&engine.tenant, by).await?;
    let text = report_text(&language, recipients, delivered, failed, uncertain + open);
    engine
        .db
        .enqueue(
            &format!("{}:note", job.id),
            &engine.scope(by),
            "telegram",
            &serde_json::to_value(Effect::message(by, text))?,
            at,
        )
        .await?;
    engine.db.finish_job(&job.id, "done", "", at).await?;
    Ok(())
}
/// What the sender hears when a batch is counted.
pub fn report_text(
    language: &str,
    recipients: i64,
    delivered: i64,
    failed: i64,
    open: i64,
) -> String {
    let mut text = lang::choose(
        language,
        "📣 廣播已發完：寄給 {N} 人，送達 {D}、寄不到 {F}（沒跟機器人私聊過，或封鎖了機器人）",
        "📣 广播已发完：寄给 {N} 人，送达 {D}、寄不到 {F}（没跟机器人私聊过，或屏蔽了机器人）",
        "📣 Broadcast finished: {N} people, {D} delivered, {F} unreachable (never opened the bot, or blocked it)",
    )
    .replace("{N}", &recipients.to_string())
    .replace("{D}", &delivered.to_string())
    .replace("{F}", &failed.to_string());
    if open > 0 {
        text.push_str(
            &lang::choose(
                language,
                "、結果不明 {U}",
                "、结果不明 {U}",
                ", {U} unknown",
            )
            .replace("{U}", &open.to_string()),
        );
    }
    text.push('。');
    text
}

/// The broadcast's content from the message sent for it: `-` clears it;
/// text with its formatting, or a picture, video or GIF with a caption.
pub(crate) fn content_of(message: &Message) -> Result<Option<Content>> {
    if message.text.as_deref().map(str::trim) == Some("-") {
        return Ok(None);
    }
    let content = Content::from_message(message);
    if content.text.trim().is_empty() && content.file_id.is_none() {
        bail!("請傳送文字，或一張圖片／影片／動圖加說明。");
    }
    if content
        .media_kind
        .as_deref()
        .is_some_and(|kind| !matches!(kind, "photo" | "video" | "animation"))
    {
        bail!("廣播只能帶圖片、影片或動圖；貼紙、語音、檔案不行。");
    }
    content.validate()?;
    Ok(Some(content))
}
pub(crate) fn draft_scope(tenant: &str, user: i64) -> Scope {
    Scope {
        tenant: tenant.into(),
        chat: user,
    }
}
fn when(at: i64, timezone: &str) -> String {
    let zone: chrono_tz::Tz = timezone.parse().unwrap_or(chrono_tz::Asia::Taipei);
    chrono::DateTime::from_timestamp(at, 0)
        .map(|t| t.with_timezone(&zone).format("%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

impl Engine {
    pub(crate) async fn broadcast_allowed(&self, user: i64) -> Result<()> {
        if !standing::is_owner(&self.db, &self.tenant, user).await? {
            bail!("此指令只限業主使用。");
        }
        Ok(())
    }
    /// `/broadcast`: the owners' private page. Anyone else is told it is
    /// theirs only.
    pub(super) async fn broadcast_command(
        &self,
        message: &Message,
        user: &User,
        language: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        if message.chat.kind != "private" || message.chat.id != user.id {
            return Ok(vec![]);
        }
        self.broadcast_allowed(user.id).await?;
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        Ok(vec![self.broadcast_page(user.id, language, at).await?])
    }
    pub(crate) async fn broadcast_page(
        &self,
        user: i64,
        language: &str,
        at: i64,
    ) -> Result<Effect> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let (draft, revision): (Draft, i64) = self
            .db
            .settings_snapshot(&draft_scope(&self.tenant, user), DRAFT)
            .await?;
        let counted = Draft {
            paid: true,
            free: true,
            chatted: true,
            ..draft.clone()
        };
        let audience = audience(&self.db, &self.tenant, &counted, user).await?;
        let clone = self.db.clone_buyer(&self.tenant).await?.is_some();
        let record = record(&self.db, &self.tenant).await?;
        let (_, timezone) = self.db.preferences(&self.tenant, user).await?;
        let mark = |on: bool| if on { "✅" } else { "❌" };
        let content_shown = match &draft.content {
            None => t("（尚未設定）", "（尚未设置）", "(not set)").to_owned(),
            Some(content) => {
                let media = match content.media_kind.as_deref() {
                    Some("photo") => t("［圖片］", "［图片］", "[picture] "),
                    Some("video") => t("［影片］", "［视频］", "[video] "),
                    Some("animation") => t("［動圖］", "［动图］", "[GIF] "),
                    Some(_) => t("［檔案］", "［文件］", "[file] "),
                    None => "",
                };
                format!(
                    "{media}{}",
                    lang::escape_html(&ui::short(&content.text, SHOWN))
                )
            }
        };
        let limit = daily_limit();
        let today = record.sent_today(at);
        let last = record.batches.last().map(|b| {
            let state = if b.done {
                t(
                    "送達 {D}、寄不到 {F}",
                    "送达 {D}、寄不到 {F}",
                    "{D} delivered, {F} unreachable",
                )
                .replace("{D}", &b.delivered.to_string())
                .replace("{F}", &b.failed.to_string())
                    + &if b.uncertain > 0 {
                        t("、結果不明 {U}", "、结果不明 {U}", ", {U} unknown")
                            .replace("{U}", &b.uncertain.to_string())
                    } else {
                        String::new()
                    }
            } else {
                t(
                    "發送中，發完會私訊結果",
                    "发送中，发完会私信结果",
                    "sending; the result follows privately",
                )
                .to_owned()
            };
            format!(
                "{} {} {} {} — {state}",
                when(b.at, &timezone),
                t("寄給", "寄给", "to"),
                b.recipients,
                t("人", "人", "people")
            )
        });
        let paid_line = if clone {
            String::new()
        } else {
            format!(
                "{} 💎 {} ({} {})\n",
                mark(draft.paid),
                t(
                    "付費啟用（克隆買家）",
                    "付费启用（克隆买家）",
                    "Paid (clone buyers)"
                ),
                audience.paid.len(),
                t("人", "人", "people")
            )
        };
        let free_line = format!(
            "{} 🆓 {} ({} {})",
            mark(draft.free),
            if draft.inactive {
                t(
                    "免費啟用（加機器人進群、升管理員、綁定、群主；含已停用的群）",
                    "免费启用（加机器人进群、升管理员、绑定、群主；含已停用的群）",
                    "Free (brought the bot in, promoted it, bound it, group creators; groups left included)",
                )
            } else {
                t(
                    "免費啟用（加機器人進群、升管理員、綁定、群主；目前有效的群）",
                    "免费启用（加机器人进群、升管理员、绑定、群主；目前有效的群）",
                    "Free (brought the bot in, promoted it, bound it, group creators; enabled groups)",
                )
            },
            audience.free.len(),
            t("人", "人", "people")
        );
        let chatted_line = format!(
            "{} 💬 {} ({} {})",
            mark(draft.chatted),
            t(
                "私聊過機器人的人（不含已封鎖）",
                "私聊过机器人的人（不含已屏蔽）",
                "Opened the bot privately (blocked excluded)",
            ),
            audience.chatted.len(),
            t("人", "人", "people")
        );
        let text = format!(
            "📣 <b>{}</b>\n\n{}\n\n{}\n{}{}\n{}\n{}\n\n{}: {}\n{}: {}\n{}: {}{}\n{}: {}",
            t("廣播", "广播", "Broadcast"),
            t(
                "發一則訊息給啟用過這台機器人的人。每人只收一則，一秒寄一人，排在機器人其他訊息後面。Telegram 只讓機器人寄給跟它私聊過的人：寄不到的會算出來並告訴你，下次仍會再試。",
                "发一条消息给启用过这台机器人的人。每人只收一条，一秒寄一人，排在机器人其他消息后面。Telegram 只让机器人寄给跟它私聊过的人：寄不到的会算出来并告诉你，下次仍会再试。",
                "One message to the people who enabled this bot. Each gets one copy, one a second, behind the bot's other messages. Telegram lets a bot write only to people who have opened it: those it cannot reach are counted and reported, and tried again next time.",
            ),
            t("對象", "对象", "Audience"),
            paid_line,
            free_line,
            chatted_line,
            if audience.unreachable > 0 {
                t(
                    "其中上次寄不到 {U} 人",
                    "其中上次寄不到 {U} 人",
                    "{U} of them unreachable last time",
                )
                .replace("{U}", &audience.unreachable.to_string())
            } else {
                String::new()
            },
            t("內容", "内容", "Content"),
            content_shown,
            t("按鈕", "按钮", "Buttons"),
            draft.buttons.iter().flatten().count(),
            t("今天", "今天", "Today"),
            today,
            if limit > 0 {
                format!("／{limit}")
            } else {
                String::new()
            },
            t("上次", "上次", "Last"),
            last.unwrap_or_else(|| "-".into()),
        );
        let cb = |action: &str| format!("{PREFIX}{revision}:{action}");
        let mut rows = vec![];
        let mut targets = vec![];
        if !clone {
            targets.push(ui::button(
                format!(
                    "{} 💎 {}",
                    mark(draft.paid),
                    t("付費啟用", "付费启用", "Paid")
                ),
                cb("paid"),
            ));
        }
        targets.push(ui::button(
            format!(
                "{} 🆓 {}",
                mark(draft.free),
                t("免費啟用", "免费启用", "Free")
            ),
            cb("free"),
        ));
        rows.push(targets);
        rows.push(vec![ui::button(
            format!(
                "{} {}",
                mark(draft.inactive),
                t("含已停用的群", "含已停用的群", "Groups left included")
            ),
            cb("inactive"),
        )]);
        rows.push(vec![ui::button(
            format!(
                "{} 💬 {}",
                mark(draft.chatted),
                t("私聊過的人", "私聊过的人", "Opened the bot")
            ),
            cb("chatted"),
        )]);
        rows.push(vec![
            ui::button(format!("✏️ {}", t("內容", "内容", "Content")), cb("text")),
            ui::button(format!("🔗 {}", t("按鈕", "按钮", "Buttons")), cb("btn")),
        ]);
        if draft.content.is_some() {
            rows.push(vec![
                ui::button(
                    format!("👁 {}", t("預覽並發送", "预览并发送", "Preview and send")),
                    cb("preview"),
                ),
                ui::button(
                    format!("🗑 {}", t("清除內容", "清除内容", "Clear")),
                    cb("clear"),
                ),
            ]);
        }
        rows.push(vec![ui::home_back(language)]);
        Ok(ui::menu(user, text, rows))
    }
    pub(super) async fn broadcast_callback(
        &self,
        callback: &Callback,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = &callback.from;
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        let t =
            |a: &'static str, b: &'static str, c: &'static str| lang::choose(&language, a, b, c);
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        self.broadcast_allowed(user.id).await?;
        let parts: Vec<&str> = callback.data.split(':').collect();
        let (Some(revision), Some(action)) = (
            parts.get(1).and_then(|v| v.parse::<i64>().ok()),
            parts.get(2).copied(),
        ) else {
            bail!("按鈕資料無效。");
        };
        let place = draft_scope(&self.tenant, user.id);
        let (mut draft, current): (Draft, i64) = self.db.settings_snapshot(&place, DRAFT).await?;
        if action != "view" && current != revision {
            bail!("廣播內容已更新，請重新開啟 /broadcast。");
        }
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        match action {
            "view" => {}
            "paid" | "free" | "inactive" | "chatted" => {
                match action {
                    "paid" => draft.paid = !draft.paid,
                    "free" => draft.free = !draft.free,
                    "chatted" => draft.chatted = !draft.chatted,
                    _ => draft.inactive = !draft.inactive,
                }
                draft.previewed_at = 0;
                self.db.put_settings(&place, DRAFT, &draft).await?;
            }
            "clear" => {
                draft.content = None;
                draft.buttons.clear();
                draft.previewed_at = 0;
                self.db.put_settings(&place, DRAFT, &draft).await?;
            }
            "text" | "btn" => {
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    user.id,
                    &settings::Session {
                        origin: ui::callback_origin(callback, self.bot_id),
                        chat: user.id,
                        module: SESSION.into(),
                        field: format!("{action}:{current}"),
                        sub: None,
                    },
                    at,
                )
                .await?;
                let text = if action == "text" {
                    t(
                        "請傳送要廣播的訊息：一段文字（可帶粗體、連結等格式），或一張圖片／影片／動圖加說明。傳「-」清除。",
                        "请发送要广播的消息：一段文字（可带粗体、链接等格式），或一张图片／视频／动图加说明。发「-」清除。",
                        "Send the message to broadcast: text (with formatting), or a picture, video or GIF with a caption. Send \"-\" to clear.",
                    )
                } else {
                    t(
                        "請傳送按鈕，每行一個「文字 - https://網址」；同一行多顆用 | 隔開。傳「-」清除全部按鈕。",
                        "请发送按钮，每行一个「文字 - https://网址」；同一行多颗用 | 隔开。发「-」清除全部按钮。",
                        "Send the buttons, one a line as \"text - https://link\"; several on one line with |. Send \"-\" to clear them.",
                    )
                };
                effects.push(ui::menu(
                    user.id,
                    text,
                    vec![vec![ui::button(
                        t(
                            "取消輸入並返回",
                            "取消输入并返回",
                            "Cancel input and return",
                        ),
                        format!("{PREFIX}{current}:view"),
                    )]],
                ));
                return Ok(effects);
            }
            "preview" => {
                let (preview, audience, fresh) =
                    self.broadcast_preview(user.id, &mut draft, at).await?;
                effects.push(preview);
                let mut text = t(
                    "👆 廣播會像上面這樣送出。\n\n預計寄給 <b>{N}</b> 人（💎 {P}、🆓 {F}{C}）",
                    "👆 广播会像上面这样送出。\n\n预计寄给 <b>{N}</b> 人（💎 {P}、🆓 {F}{C}）",
                    "👆 The broadcast goes out as above.\n\nTo <b>{N}</b> people (💎 {P}, 🆓 {F}{C})",
                )
                .replace("{N}", &audience.all.len().to_string())
                .replace("{P}", &audience.paid.len().to_string())
                .replace("{F}", &audience.free.len().to_string())
                .replace(
                    "{C}",
                    &if draft.chatted {
                        format!(
                            "{}💬 {}",
                            t("、", "、", ", "),
                            audience.chatted.len()
                        )
                    } else {
                        String::new()
                    },
                );
                if audience.unreachable > 0 {
                    text.push_str(
                        &t(
                            "，其中 {U} 人上次寄不到、很可能還是寄不到",
                            "，其中 {U} 人上次寄不到、很可能还是寄不到",
                            ", {U} of them unreachable last time and likely still",
                        )
                        .replace("{U}", &audience.unreachable.to_string()),
                    );
                }
                text.push_str(
                    &t(
                        "。一秒寄一人，約 {T}。\n\n{S} 秒內按「確認發送」才會送出；過了就再按一次預覽。",
                        "。一秒寄一人，约 {T}。\n\n{S} 秒内点「确认发送」才会送出；过了就再点一次预览。",
                        ". One a second, about {T}.\n\nPress \"Confirm\" within {S} seconds, or preview again.",
                    )
                    .replace("{T}", &duration_text(&language, audience.all.len()))
                    .replace("{S}", &CONFIRM_SECONDS.to_string()),
                );
                effects.push(ui::menu(
                    user.id,
                    text,
                    vec![
                        vec![ui::button(
                            format!(
                                "🚀 {} ({} {})",
                                t("確認發送", "确认发送", "Confirm"),
                                audience.all.len(),
                                t("人", "人", "people")
                            ),
                            format!("{PREFIX}{fresh}:send"),
                        )],
                        vec![ui::button(
                            format!("« {}", t("返回", "返回", "Back")),
                            format!("{PREFIX}{fresh}:view"),
                        )],
                    ],
                ));
                return Ok(effects);
            }
            "send" => {
                let batch = self.broadcast_confirmed(user.id, &mut draft, at).await?;
                effects.push(ui::hint(
                    user.id,
                    &t(
                        "已排入 {N} 人，一秒寄一人；發完會私訊你結果。",
                        "已排入 {N} 人，一秒寄一人；发完会私信你结果。",
                        "Queued to {N} people, one a second; the result follows privately.",
                    )
                    .replace("{N}", &batch.recipients.to_string()),
                ));
            }
            _ => bail!("按鈕資料無效。"),
        }
        effects.push(self.broadcast_page(user.id, &language, at).await?);
        Ok(effects)
    }
    pub(super) async fn broadcast_input(
        &self,
        session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = message.from.as_ref().context("缺少使用者。")?;
        self.broadcast_allowed(user.id).await?;
        let (Some(action), Some(revision)) = (
            session.field.split(':').next(),
            session
                .field
                .split(':')
                .nth(1)
                .and_then(|v| v.parse::<i64>().ok()),
        ) else {
            bail!("無效輸入狀態。");
        };
        let place = draft_scope(&self.tenant, user.id);
        let (mut draft, current): (Draft, i64) = self.db.settings_snapshot(&place, DRAFT).await?;
        if current != revision {
            settings::cancel(&self.db, &self.tenant, user.id).await?;
            bail!("廣播內容已更新，請重新開啟 /broadcast。");
        }
        match action {
            "text" => draft.content = content_of(message)?,
            "btn" => draft.buttons = parse_buttons_message(message)?,
            _ => bail!("無效輸入狀態。"),
        }
        draft.previewed_at = 0;
        self.db.put_settings(&place, DRAFT, &draft).await?;
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        Ok(vec![self.broadcast_page(user.id, &language, at).await?])
    }
    /// The preview's checks (something to send, someone to send it to,
    /// today's broadcasts not used up), and the minute to confirm in from
    /// now: the message as it goes out (to `user`), who it reaches, and the
    /// draft's revision since. Shared by the Telegram page and the web
    /// dashboard (網頁後台, 10-21).
    pub(crate) async fn broadcast_preview(
        &self,
        user: i64,
        draft: &mut Draft,
        at: i64,
    ) -> Result<(Effect, Audience, i64)> {
        let place = draft_scope(&self.tenant, user);
        let preview = draft.render(user)?;
        let audience = audience(&self.db, &self.tenant, draft, user).await?;
        if audience.all.is_empty() {
            bail!("沒有可以寄的人：請勾選對象，或等有人啟用機器人。");
        }
        let limit = daily_limit();
        let record = record(&self.db, &self.tenant).await?;
        if limit > 0 && record.sent_today(at) >= limit {
            bail!(format!(
                "今天已經發過 {} 次（每天最多 {limit} 次），明天再發。",
                record.sent_today(at)
            ));
        }
        draft.previewed_at = at;
        self.db.put_settings(&place, DRAFT, &*draft).await?;
        let (_, fresh): (Draft, i64) = self.db.settings_snapshot(&place, DRAFT).await?;
        Ok((preview, audience, fresh))
    }
    /// The confirmed broadcast queued ([`send`]), within a minute of its
    /// preview; the draft waits for another preview after it.
    pub(crate) async fn broadcast_confirmed(
        &self,
        user: i64,
        draft: &mut Draft,
        at: i64,
    ) -> Result<Batch> {
        if draft.previewed_at == 0 || at - draft.previewed_at > CONFIRM_SECONDS {
            bail!("預覽已過期，請重新按「預覽並發送」。");
        }
        let batch = send(self, user, draft, at).await?;
        draft.previewed_at = 0;
        self.db
            .put_settings(&draft_scope(&self.tenant, user), DRAFT, &*draft)
            .await?;
        Ok(batch)
    }
}
