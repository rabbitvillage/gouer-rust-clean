//! Reply-based moderation (A4): an authorized administrator replies to a member
//! with a configurable word to warn ("警告", counted, ban at the limit) or to ban
//! ("封"). The same works by mention, `警告 @someone` / `封 @someone` (09-26).
//! Members typing the words are treated as ordinary chat; an administrator who
//! cannot act is told which right is missing (09-26).
//!
//! Since 09-28 every warning is its own row (`warning_events`), so a group can
//! let warnings lapse after `warn.expire_days` (30 by default); a word
//! replying to a channel identity does nothing and says nothing; anonymous
//! administrators and service accounts cannot be targeted. Also since 09-28:
//! 撤销警告 takes one warning back, 警告次数 tells a count, the members on the
//! owner's moderator list use the words as administrators do (see
//! `moderators`), and every warning, revocation and bite goes on the
//! moderation log (see `modlog`).
use super::{
    manual,
    moderators::{self, Authority},
    modlog::{self, Entry},
    rules::{Door, LinkBlockSettings, Missing, Reason, WarnSettings},
    sender::{self, Sender},
};
use crate::{
    bot::{
        engine::Engine,
        lang::escape_html,
        mentions::{self, Target},
        permission::{self, Permission},
    },
    content::delivery::AfterSend,
    model::{Effect, Message, Scope, Update, User},
};
use anyhow::Result;
use serde_json::{Value, json};

/// Seconds a warning counts in this group (`warn.expire_days`); `None`: until
/// the count is cleared.
pub(crate) async fn lifetime(engine: &Engine, scope: &Scope) -> Result<Option<i64>> {
    let settings: WarnSettings = engine.db.settings(scope, "warn").await?;
    Ok((settings.expire_days > 0).then(|| settings.expire_days.min(365) * 86400))
}
/// Warnings created after this time count at `at`.
fn cutoff(lifetime: Option<i64>, at: i64) -> i64 {
    lifetime.map_or(i64::MIN, |seconds| at - seconds)
}
const ACTIVE: &str = "SELECT CAST(COALESCE(SUM(weight),0) AS BIGINT) FROM warning_events WHERE tenant=? AND chat_id=? AND user_id=? AND created_at>?";
/// The warnings of member `user` that count now.
pub async fn count(engine: &Engine, scope: &Scope, user: i64) -> Result<i64> {
    count_at(engine, scope, user, crate::db::now()).await
}
/// The warnings of `user` that count at `at`.
pub async fn count_at(engine: &Engine, scope: &Scope, user: i64, at: i64) -> Result<i64> {
    let cutoff = cutoff(lifetime(engine, scope).await?, at);
    Ok(sqlx::query_scalar(&engine.db.sql(ACTIVE))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user)
        .bind(cutoff)
        .fetch_one(&engine.db.pool)
        .await?)
}
/// Add one warning, given for `message` (the admin's word, or the violating
/// message), and return how many count now. The same message counts once, so
/// a retried update does not warn twice. Lapsed warnings are kept, only not
/// counted: a group that lengthens the lifetime (or sets 0, forever) gets
/// them back for every member alike, never for some only (30 days is the
/// default since 09-28). Members only: a channel identity is never counted
/// (09-28).
pub(crate) async fn increment(
    engine: &Engine,
    scope: &Scope,
    user: i64,
    message: i64,
    actor: i64,
    source: &str,
    at: i64,
) -> Result<i64> {
    anyhow::ensure!(user > 0, "warnings count members only");
    let lifetime = lifetime(engine, scope).await?;
    let mut tx = engine.db.pool.begin().await?;
    let counted = sqlx::query(&engine.db.sql(
        "INSERT OR IGNORE INTO warning_events (tenant,chat_id,user_id,message_id,weight,source,actor,created_at) VALUES (?,?,?,?,1,?,?,?)",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(message)
    .bind(source)
    .bind(actor)
    .bind(at)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    // On the moderation log with it (09-28): the administrator's, or the
    // rule's (actor 0).
    if counted {
        modlog::record_tx(
            &engine.db,
            &mut tx,
            scope,
            &format!("warn:{}:{user}:{message}", scope.chat),
            &Entry::new(actor, user, "warn", source),
            at,
        )
        .await?;
    }
    let count: i64 = sqlx::query_scalar(&engine.db.sql(ACTIVE))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user)
        .bind(cutoff(lifetime, at))
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(count)
}
/// 撤销警告 (09-28): take back the newest warning of `user` that counts now
/// (a count carried over from before 09-28 loses one). Recorded on the
/// moderation log under the word's `message`, so a retried update takes back
/// one only. The count left, or `None` when no warning counted.
pub(crate) async fn revoke(
    engine: &Engine,
    scope: &Scope,
    user: i64,
    message: i64,
    actor: i64,
    at: i64,
) -> Result<Option<i64>> {
    revoke_by(
        engine,
        scope,
        user,
        &message.to_string(),
        actor,
        "reply",
        at,
    )
    .await
}
/// `revoke`, recorded under `key` (the reply word's message, or the web
/// page's request) as coming from `source` (`reply`, or `web` for the web
/// dashboard's 警告紀錄, 補五十五).
pub(crate) async fn revoke_by(
    engine: &Engine,
    scope: &Scope,
    user: i64,
    key: &str,
    actor: i64,
    source: &str,
    at: i64,
) -> Result<Option<i64>> {
    let cutoff = cutoff(lifetime(engine, scope).await?, at);
    let mut tx = engine.db.pool.begin().await?;
    let first = modlog::record_tx(
        &engine.db,
        &mut tx,
        scope,
        &format!("revoke:{}:{key}", scope.chat),
        &Entry::new(actor, user, "revoke", source),
        at,
    )
    .await?;
    if first {
        let newest: Option<(i64, i64)> = sqlx::query_as(&engine.db.sql(
            "SELECT message_id,weight FROM warning_events WHERE tenant=? AND chat_id=? AND user_id=? AND created_at>? AND weight>0 ORDER BY created_at DESC,message_id DESC LIMIT 1",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user)
        .bind(cutoff)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((warned, weight)) = newest else {
            tx.rollback().await?;
            return Ok(None);
        };
        let sql = if weight > 1 {
            "UPDATE warning_events SET weight=weight-1 WHERE tenant=? AND chat_id=? AND user_id=? AND message_id=?"
        } else {
            "DELETE FROM warning_events WHERE tenant=? AND chat_id=? AND user_id=? AND message_id=?"
        };
        sqlx::query(&engine.db.sql(sql))
            .bind(&scope.tenant)
            .bind(scope.chat)
            .bind(user)
            .bind(warned)
            .execute(&mut *tx)
            .await?;
    }
    let count: i64 = sqlx::query_scalar(&engine.db.sql(ACTIVE))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user)
        .bind(cutoff)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(count))
}
/// One member's warnings that count now (網頁後台 警告紀錄, 補五十五): how
/// many, and when the latest was given.
#[derive(Clone, Debug, PartialEq)]
pub struct Warned {
    pub user: i64,
    pub count: i64,
    pub latest: i64,
}
/// The members of this group with warnings that count at `at`, the latest
/// warned first, `size` to a page; and how many there are.
pub async fn members_warned(
    engine: &Engine,
    scope: &Scope,
    at: i64,
    page: i64,
    size: i64,
) -> Result<(Vec<Warned>, i64)> {
    anyhow::ensure!(
        (1..=200).contains(&size) && (0..=10_000).contains(&page),
        "頁碼無效。"
    );
    let cutoff = cutoff(lifetime(engine, scope).await?, at);
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(&engine.db.sql(
        "SELECT user_id,CAST(SUM(weight) AS BIGINT),MAX(created_at) FROM warning_events WHERE tenant=? AND chat_id=? AND created_at>? GROUP BY user_id HAVING SUM(weight)>0 ORDER BY MAX(created_at) DESC,user_id LIMIT ? OFFSET ?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(cutoff)
    .bind(size)
    .bind(page * size)
    .fetch_all(&engine.db.pool)
    .await?;
    let total: i64 = sqlx::query_scalar(&engine.db.sql(
        "SELECT COUNT(*) FROM (SELECT user_id FROM warning_events WHERE tenant=? AND chat_id=? AND created_at>? GROUP BY user_id HAVING SUM(weight)>0) warned",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(cutoff)
    .fetch_one(&engine.db.pool)
    .await?;
    Ok((
        rows.into_iter()
            .map(|(user, count, latest)| Warned {
                user,
                count,
                latest,
            })
            .collect(),
        total,
    ))
}
/// The warnings that count at `at` of each of `users` (none: 0).
pub async fn counts(
    engine: &Engine,
    scope: &Scope,
    users: &[i64],
    at: i64,
) -> Result<std::collections::HashMap<i64, i64>> {
    let mut found = std::collections::HashMap::new();
    if users.is_empty() {
        return Ok(found);
    }
    let cutoff = cutoff(lifetime(engine, scope).await?, at);
    let sql = engine.db.sql(&format!(
        "SELECT user_id,CAST(SUM(weight) AS BIGINT) FROM warning_events WHERE tenant=? AND chat_id=? AND created_at>? AND user_id IN ({}) GROUP BY user_id",
        vec!["?"; users.len()].join(",")
    ));
    let mut query = sqlx::query_as::<_, (i64, i64)>(&sql)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(cutoff);
    for user in users {
        query = query.bind(*user);
    }
    for (user, count) in query.fetch_all(&engine.db.pool).await? {
        found.insert(user, count);
    }
    Ok(found)
}
/// One warning on record.
#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    /// The message it was given for (an administrator's word, a rule's
    /// violating message; a negative number for one without a message of
    /// its own, 0 for a count carried over from before 09-28).
    pub message: i64,
    /// How many it counts as (more than 1 for a carried-over count).
    pub weight: i64,
    /// `reply` (an administrator's word), a rule (`words`, `spam`, `speak`,
    /// `ai`, `nsfw`, `reactlimit`) or `legacy` (carried over).
    pub source: String,
    /// Who gave it; 0 is the bot on its own.
    pub actor: i64,
    pub at: i64,
    /// Whether it counts at the time asked (lapsed ones are kept).
    pub counts: bool,
}
/// Every warning of `user` on record here, the newest first (at most
/// [`LISTED`]), each saying whether it counts at `at`; and the lifetime of
/// one (`warn.expire_days`, `None`: until cleared).
pub async fn list(
    engine: &Engine,
    scope: &Scope,
    user: i64,
    at: i64,
) -> Result<(Vec<Warning>, Option<i64>)> {
    let lifetime = lifetime(engine, scope).await?;
    let cutoff = cutoff(lifetime, at);
    let rows: Vec<(i64, i64, String, i64, i64)> = sqlx::query_as(&engine.db.sql(
        "SELECT message_id,weight,source,actor,created_at FROM warning_events WHERE tenant=? AND chat_id=? AND user_id=? ORDER BY created_at DESC,message_id DESC LIMIT ?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(LISTED)
    .fetch_all(&engine.db.pool)
    .await?;
    Ok((
        rows.into_iter()
            .map(|(message, weight, source, actor, created)| Warning {
                message,
                weight,
                source,
                actor,
                at: created,
                counts: created > cutoff && weight > 0,
            })
            .collect(),
        lifetime,
    ))
}
/// The most warnings of one member [`list`] gives.
pub const LISTED: i64 = 200;
/// Clear every warning of `user` (after the ban or penalty at the limit).
pub async fn reset(engine: &Engine, scope: &Scope, user: i64, _at: i64) -> Result<()> {
    sqlx::query(
        &engine
            .db
            .sql("DELETE FROM warning_events WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .execute(&engine.db.pool)
    .await?;
    Ok(())
}
pub(crate) fn mention(user: &User) -> String {
    let name = if user.first_name.is_empty() {
        user.id.to_string()
    } else {
        user.first_name.clone()
    };
    format!(
        "<a href=\"tg://user?id={}\">{}</a>",
        user.id,
        escape_html(&name)
    )
}
fn notice(chat: i64, language: &str, text: String) -> Effect {
    Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":crate::bot::lang::localize(language, &text),"parse_mode":"HTML"}),
    )
}
/// A notice naming `who` at `{who}` in `text`: only the words around it are
/// converted for Simplified readers, so the name keeps its script.
fn notice_naming(chat: i64, language: &str, text: &str, who: &str) -> Effect {
    Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":crate::bot::lang::localize(language, text).replace("{who}", who),"parse_mode":"HTML"}),
    )
}
/// What followed a warning that reached the limit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Outcome {
    /// Banned (a reply warning's limit).
    Ban,
    /// An automatic rule's kick.
    Kick,
    /// An automatic rule's ban: removed and banned.
    KickBan,
    /// Only the message removed (a basic group cannot mute, 09-29).
    Removed,
    /// Muted for this many seconds.
    Mute(i64),
}
impl Outcome {
    fn text(self, language: &str) -> String {
        let tr = |a: &str, b: &str, c: &str| crate::bot::lang::choose(language, a, b, c).to_owned();
        match self {
            Self::Ban => tr("封禁", "封禁", "banned"),
            Self::Kick => tr("踢出", "踢出", "removed"),
            Self::KickBan => tr("踢出並封禁", "踢出并封禁", "removed and banned"),
            Self::Removed => tr("刪除訊息", "删除消息", "the message removed"),
            // Whole days as the settings pages say them (a 365-day mute is
            // not 525600 minutes).
            Self::Mute(seconds) if seconds >= 86400 && seconds % 86400 == 0 => {
                let days = seconds / 86400;
                tr(
                    &format!("禁言 {days} 天"),
                    &format!("禁言 {days} 天"),
                    &format!("muted for {days} days"),
                )
            }
            Self::Mute(seconds) => {
                let minutes = seconds.max(60) / 60;
                tr(
                    &format!("禁言 {minutes} 分鐘"),
                    &format!("禁言 {minutes} 分钟"),
                    &format!("muted for {minutes} minutes"),
                )
            }
        }
    }
}
/// The one warning notice (09-29 R47), for a reply word and the automatic
/// rules alike: 「⚠️ 用户 X 已被警告 (1/3)。」 as the reference bot writes it,
/// and at the limit what followed. In the deployment's language, as every
/// notice to the group; the name keeps its script.
pub(crate) fn warned(
    chat: i64,
    who: &str,
    count: i64,
    limit: i64,
    outcome: Option<Outcome>,
) -> Effect {
    let language = crate::bot::lang::default_language();
    let text = match outcome {
        None => crate::bot::lang::choose(
            &language,
            &format!("⚠️ 用戶 {{who}} 已被警告 ({count}/{limit})。"),
            &format!("⚠️ 用户 {{who}} 已被警告 ({count}/{limit})。"),
            &format!("⚠️ {{who}} has been warned ({count}/{limit})."),
        )
        .to_owned(),
        Some(outcome) => {
            let then = outcome.text(&language);
            crate::bot::lang::choose(
                &language,
                &format!("⚠️ 用戶 {{who}} 已被警告 ({count}/{limit})，達到上限，已{then}。"),
                &format!("⚠️ 用户 {{who}} 已被警告 ({count}/{limit})，达到上限，已{then}。"),
                &format!(
                    "⚠️ {{who}} has been warned ({count}/{limit}): the limit is reached, {then}."
                ),
            )
            .to_owned()
        }
    };
    Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":text.replace("{who}", who),"parse_mode":"HTML"}),
    )
}
/// A rule's penalty told to the group when nothing of the member's was
/// removed to show for it (表情回應上限, 10-04): 「🚫 用戶 X 今日表情回應超過
/// 20 次，已禁言 60 分鐘。」. `why` is the rule's words for what the member
/// did, in `language` (the deployment's, as every notice to the group); the
/// name keeps its script.
pub(crate) fn punished(
    chat: i64,
    language: &str,
    who: &str,
    why: &str,
    outcome: Outcome,
) -> Effect {
    let then = outcome.text(language);
    let text = crate::bot::lang::choose(
        language,
        &format!("🚫 用戶 {{who}} {why}，已{then}。"),
        &format!("🚫 用户 {{who}} {why}，已{then}。"),
        &format!("🚫 {{who}} {why}: {then}."),
    )
    .to_owned();
    Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":text.replace("{who}", who),"parse_mode":"HTML"}),
    )
}
/// 發言檢查's warning for a member not in a required channel (10-03, the
/// owner: 要提示他是因為沒訂閱，並給他訂閱的按鈕): the reason line, naming
/// each channel missed (`channels`: its title and its link, as far as the
/// platform told them) and whatever else the member lacks, with a button to
/// each channel that has a link, in `language` (the deployment's, as every
/// notice to the group). `None` while no channel is missed: those warnings
/// read as every rule's.
pub fn unsubscribed(
    language: &str,
    missing: &[Missing],
    channels: &[(Option<String>, Option<String>)],
) -> Option<Reason> {
    /// A channel's title, when the platform told one.
    fn named(title: &Option<String>) -> Option<&str> {
        title.as_deref().map(str::trim).filter(|t| !t.is_empty())
    }
    if channels.is_empty() {
        return None;
    }
    let tr = |a: &str, b: &str, c: &str| crate::bot::lang::choose(language, a, b, c).to_owned();
    let mut lacking: Vec<String> = channels
        .iter()
        .map(|(title, _)| match named(title) {
            Some(title) => {
                let title = escape_html(title);
                tr(
                    &format!("未訂閱頻道「{title}」"),
                    &format!("未订阅频道「{title}」"),
                    &format!("not subscribed to “{title}”"),
                )
            }
            None => tr(
                "未訂閱指定頻道",
                "未订阅指定频道",
                "not subscribed to the required channel",
            ),
        })
        .collect();
    lacking.extend(missing.iter().filter_map(|item| {
        Some(match item {
            Missing::LastName => tr("未設定姓氏", "未设置姓氏", "no last name set"),
            Missing::Username => tr("未設定用戶名", "未设置用户名", "no username set"),
            Missing::Photo => tr("未設定頭像", "未设置头像", "no profile photo set"),
            Missing::Premium => tr(
                "不是 Telegram Premium 會員",
                "不是 Telegram Premium 会员",
                "not a Telegram Premium member",
            ),
            Missing::Channel(_) => return None,
        })
    }));
    let linked: Vec<(Option<&str>, &str)> = channels
        .iter()
        .filter_map(|(title, link)| Some((named(title), link.as_deref()?)))
        .collect();
    let ask = if linked.is_empty() {
        tr(
            "請先訂閱後再發言。",
            "请先订阅后再发言。",
            "Subscribe first, then post again.",
        )
    } else {
        tr(
            "請點下方按鈕訂閱後再發言。",
            "请点下方按钮订阅后再发言。",
            "Tap the button below to subscribe, then post again.",
        )
    };
    let text = tr(
        &format!("原因：{}。{ask}", lacking.join("、")),
        &format!("原因：{}。{ask}", lacking.join("、")),
        &format!("Reason: {}. {ask}", lacking.join(", ")),
    );
    // One channel: 「訂閱頻道」; several are told apart by name.
    let buttons = linked
        .iter()
        .map(|(title, link)| {
            let label = match title.filter(|_| linked.len() > 1) {
                Some(title) => {
                    let title = crate::bot::ui::short(title, 24);
                    tr(
                        &format!("📢 訂閱「{title}」"),
                        &format!("📢 订阅「{title}」"),
                        &format!("📢 Subscribe to {title}"),
                    )
                }
                None => tr("📢 訂閱頻道", "📢 订阅频道", "📢 Subscribe"),
            };
            vec![json!({"text":label,"url":link})]
        })
        .collect();
    Some(Reason { text, buttons })
}
/// `reason` under the group's warning `notice`: its line, and its buttons.
pub(crate) fn explain(notice: &mut Effect, reason: &Reason) {
    let text = notice.body["text"].as_str().unwrap_or_default();
    notice.body["text"] = json!(format!("{text}\n{}", reason.text));
    if !reason.buttons.is_empty() {
        notice.body["reply_markup"] = json!({"inline_keyboard":reason.buttons});
    }
}
/// 違禁詞's warning, told to the member privately as well (10-01, the user:
/// 「私信告訴觸發者你被警告了，不能私信就自動放棄」): sent after the group's
/// notice, with no fallback.
pub(crate) fn warned_privately(
    user: i64,
    group: &str,
    count: i64,
    limit: i64,
    outcome: Option<Outcome>,
) -> Effect {
    let language = crate::bot::lang::default_language();
    let tr = |a: &str, b: &str, c: &str| crate::bot::lang::choose(&language, a, b, c).to_owned();
    let group = if group.trim().is_empty() {
        tr("群組", "群组", "the group")
    } else {
        escape_html(group)
    };
    let mut text = tr(
        &format!("⚠️ 你在「{group}」發送的訊息含有違禁詞，已被刪除，你被警告了 ({count}/{limit})"),
        &format!("⚠️ 你在「{group}」发送的消息含有违禁词，已被删除，你被警告了 ({count}/{limit})"),
        &format!(
            "⚠️ Your message in “{group}” held a banned word and was removed: you have been warned ({count}/{limit})"
        ),
    );
    text += &match outcome {
        None => tr("。", "。", "."),
        Some(outcome) => {
            let then = outcome.text(&language);
            tr(
                &format!("，達到上限，已{then}。"),
                &format!("，达到上限，已{then}。"),
                &format!(": the limit is reached, {then}."),
            )
        }
    };
    Effect::new(
        "sendMessage",
        json!({"chat_id":user,"text":text,"parse_mode":"HTML"}),
    )
}
/// 違禁詞's other penalties, told to the member privately (10-02): the group
/// gets no notice for these, as before.
pub(crate) fn punished_privately(user: i64, group: &str, outcome: Outcome) -> Effect {
    let language = crate::bot::lang::default_language();
    let tr = |a: &str, b: &str, c: &str| crate::bot::lang::choose(&language, a, b, c).to_owned();
    let group = if group.trim().is_empty() {
        tr("群組", "群组", "the group")
    } else {
        escape_html(group)
    };
    let text = if outcome == Outcome::Removed {
        tr(
            &format!("⚠️ 你在「{group}」發送的訊息含有違禁詞，已被刪除。"),
            &format!("⚠️ 你在「{group}」发送的消息含有违禁词，已被删除。"),
            &format!("⚠️ Your message in “{group}” held a banned word and was removed."),
        )
    } else {
        let then = outcome.text(&language);
        tr(
            &format!("⚠️ 你在「{group}」發送的訊息含有違禁詞，已被刪除，你已被{then}。"),
            &format!("⚠️ 你在「{group}」发送的消息含有违禁词，已被删除，你已被{then}。"),
            &format!(
                "⚠️ Your message in “{group}” held a banned word and was removed; you were {then}."
            ),
        )
    };
    Effect::new(
        "sendMessage",
        json!({"chat_id":user,"text":text,"parse_mode":"HTML"}),
    )
}
/// `警告 @someone`, `封 @someone 原因`: one of `words` (word, is ban) is all that
/// comes before the only mention; anything after it is a free-text reason.
pub fn mention_command(message: &Message, words: &[(&str, bool)]) -> Option<(bool, Target)> {
    let mentions: Vec<&Value> = message
        .entities
        .iter()
        .chain(message.caption_entities.iter())
        .filter(|e| matches!(e["type"].as_str(), Some("mention" | "text_mention")))
        .collect();
    let [entity] = mentions.as_slice() else {
        return None;
    };
    let text = message.text();
    let units: Vec<u16> = text.encode_utf16().collect();
    let offset = entity["offset"].as_u64()? as usize;
    let before = String::from_utf16(units.get(..offset)?).ok()?;
    let (_, ban) = words
        .iter()
        .find(|(word, _)| !word.is_empty() && before.trim() == *word)?;
    Some((*ban, mentions::mention_of(entity, &text)?))
}
/// `@name` could not be found among the members this bot has seen.
pub fn unknown_member(chat: i64, language: &str, target: &Target) -> Result<Effect> {
    let name = match target {
        Target::Username(name) => format!("@{name}"),
        Target::User(user) => user.first_name.clone(),
    };
    brief(
        chat,
        language,
        crate::bot::lang::choose(
            language,
            &format!("找不到 {name}：機器人要先看過他在群裡發言。也可以直接回覆他的訊息打指令。"),
            &format!("找不到 {name}：机器人要先看过他在群里发言。也可以直接回复他的消息打指令。"),
            &format!(
                "{name} was not found: the bot must have seen them post here. Reply to their message instead."
            ),
        ),
    )
}
/// A short explanation in the group that deletes itself after a few seconds.
pub(crate) fn brief(chat: i64, language: &str, text: &str) -> Result<Effect> {
    let mut effect = notice(chat, language, text.to_owned());
    AfterSend {
        delete_after: 15,
        ..Default::default()
    }
    .attach(&mut effect)?;
    Ok(effect)
}
/// A word said while reply moderation is off (補五十一, 10-19: the words
/// seemed broken in groups that never turned it on): whoever may use the
/// words here, operating the bot or on the group's list, is told so,
/// briefly; anyone else is just chatting, as before.
pub async fn off_notice(
    engine: &Engine,
    message: &Message,
    at: i64,
) -> Result<Option<Vec<Effect>>> {
    let Some(Sender::User(actor)) = sender::of(message) else {
        return Ok(None);
    };
    let scope = engine.scope(message.chat.id);
    if engine
        .standing(scope.chat, actor.id, Some(at))
        .await?
        .is_none()
        && !moderators::listed(&engine.db, &scope, actor.id).await?
    {
        return Ok(None);
    }
    let (language, _) = engine.db.preferences(&engine.tenant, actor.id).await?;
    let text = crate::bot::lang::choose(
        &language,
        "本群未開啟回覆式處置，指令未執行。能操作機器人的人可以在私聊面板「反垃圾 → 更多」打開。",
        "本群未开启回复式处置，指令未执行。能操作机器人的人可以在私聊面板「反垃圾 → 更多」打开。",
        "Reply moderation is off in this group; nothing was done. Whoever operates the bot can turn it on in the private panel (Anti-spam → More).",
    );
    Ok(Some(vec![brief(scope.chat, &language, text)?]))
}
/// A notice naming `who` that deletes itself after `seconds`.
fn brief_naming(chat: i64, language: &str, text: &str, who: &str, seconds: i64) -> Result<Effect> {
    let mut effect = notice_naming(chat, language, text, who);
    AfterSend {
        delete_after: seconds,
        ..Default::default()
    }
    .attach(&mut effect)?;
    Ok(effect)
}
/// `effect`, deleting itself `seconds` after it is sent; 0 keeps it (09-30:
/// the notices of a moderator's action, `WarnSettings::notice_after`).
pub(crate) fn fading(mut effect: Effect, seconds: i64) -> Result<Effect> {
    if seconds > 0 {
        AfterSend {
            delete_after: seconds.min(crate::content::delivery::MAX_DELETE_DELAY),
            ..Default::default()
        }
        .attach(&mut effect)?;
    }
    Ok(effect)
}
/// What a reply keyword does.
#[derive(Clone, Copy, PartialEq)]
pub enum Reply {
    Warn,
    Ban,
    /// 解 (09-27): lift a mute, and any pending self-service appeal.
    Unmute,
    /// 撤销警告 (09-28): take one warning back.
    Revoke,
    /// 禁N (09-30): mute for this many minutes.
    Mute(i64),
}
/// The longest 禁N, in minutes: a year, as `/mute` takes.
pub const LONGEST_MUTE_MINUTES: i64 = 365 * 24 * 60;
/// How long a 警告次数 answer stays (seconds; 09-28, provisional): it
/// concerns the asker only.
pub const COUNT_NOTICE_SECONDS: i64 = 30;
/// 警告次数 (09-28): the asker's own count, or, for an administrator replying
/// to a member, that member's (a member replying to someone still learns
/// their own). A channel identity's question is ordinary chat, and an
/// administrator asking about a channel identity, the anonymous
/// administrators or a service account gets no answer (09-28).
pub async fn count_reply(
    engine: &Engine,
    message: &Message,
    replied: Option<&Sender>,
    admin: bool,
    settings: &WarnSettings,
    at: i64,
) -> Result<Option<Vec<Effect>>> {
    let Some(Sender::User(asker)) = sender::of(message) else {
        return Ok(None);
    };
    let member = match replied {
        Some(Sender::User(user)) if admin => user.clone(),
        Some(_) if admin => return Ok(Some(vec![])),
        _ => asker.clone(),
    };
    let scope = engine.scope(message.chat.id);
    let count = count_at(engine, &scope, member.id, at).await?;
    let (language, _) = engine.db.preferences(&engine.tenant, asker.id).await?;
    let limit = settings.limit;
    let text = match settings.expire_days.min(365) {
        days if days > 0 => crate::bot::lang::choose(
            &language,
            &format!("{{who}} 目前警告 {count}/{limit}（有效期 {days} 天）"),
            &format!("{{who}} 目前警告 {count}/{limit}（有效期 {days} 天）"),
            &format!("{{who}} has {count}/{limit} warnings (each counts for {days} days)"),
        )
        .to_owned(),
        _ => crate::bot::lang::choose(
            &language,
            &format!("{{who}} 目前警告 {count}/{limit}（永不過期）"),
            &format!("{{who}} 目前警告 {count}/{limit}（永不过期）"),
            &format!("{{who}} has {count}/{limit} warnings (they never lapse)"),
        )
        .to_owned(),
    };
    let mut effect = brief_naming(
        scope.chat,
        &language,
        &text,
        &mention(&member),
        COUNT_NOTICE_SECONDS,
    )?;
    effect.body["reply_parameters"] =
        json!({"message_id":message.message_id,"allow_sending_without_reply":true});
    Ok(Some(vec![effect]))
}
/// Handle a reply keyword from an administrator, or from a member of the
/// owner's moderator list (`authority`, 09-28). `None` leaves the text to the
/// usual processing; a missing right is explained instead of ignored (09-26:
/// the silence looked like a fault). Anonymous administrators and service
/// accounts are refused (09-28); a channel identity is left alone, silently
/// and before any check, and nothing is counted (09-28 使用者逐項核對: one
/// channel identity may be several people, the group's people deal with
/// them). A listed member needs no right of their own, acts on neither an
/// administrator nor another listed member, and acts only from within the
/// group; an administrator short of the owner's control rules or of the
/// right to ban acts so too, when listed.
#[allow(clippy::too_many_arguments)]
pub async fn reply_action(
    engine: &Engine,
    update: &Update,
    message: &Message,
    target: &Sender,
    action: Reply,
    settings: &WarnSettings,
    authority: Authority,
    at: i64,
) -> Result<Option<Vec<Effect>>> {
    if matches!(target, Sender::Channel) {
        return Ok(Some(vec![]));
    }
    let Some(actor) = message.from.as_ref() else {
        return Ok(None);
    };
    let scope = engine.scope(message.chat.id);
    let (language, _) = engine.db.preferences(&engine.tenant, actor.id).await?;
    let choose = |a, b, c| crate::bot::lang::choose(&language, a, b, c);
    let member = |user: i64| {
        engine.api.call(
            "getChatMember",
            json!({"chat_id":scope.chat,"user_id":user}),
        )
    };
    let refuse = |text: &str| -> Result<Option<Vec<Effect>>> {
        Ok(Some(vec![brief(scope.chat, &language, text)?]))
    };
    // 撤销警告 changes no member: the bot needs no right for it.
    let restricts = action != Reply::Revoke;
    let mut authority = authority;
    if authority == Authority::Admin && engine.require_manage(scope.chat, actor.id).await.is_err() {
        // An administrator the owners gave nothing, or listed only for
        // the words, acts by the moderator list as any listed
        // member (09-28: the list is what grants the words).
        if !moderators::listed(&engine.db, &scope, actor.id).await? {
            return refuse(choose(
                "你沒有業主的授權，回覆式處置未執行。",
                "你没有业主的授权，回复式处置未执行。",
                "The bot's owners have not authorized you; nothing was done.",
            ));
        }
        authority = Authority::Listed;
    }
    // The actor's and the bot's member records, asked live once. Whoever
    // may operate the bot (`bot::standing`) acts with the bot's rights,
    // whatever their own.
    let (actor_record, bot_record) = tokio::try_join!(member(actor.id), member(engine.bot_id))?;
    // A listed member acts with the bot's rights alone, and only from within
    // the group: whoever left stays listed (a linked discussion group takes
    // comments from outside), whichever word they say.
    if authority == Authority::Listed && !moderators::present(&actor_record) {
        return refuse(choose(
            "處置權限名單的成員要在群裡才能處置。",
            "处置权限名单的成员要在群里才能处置。",
            "Members of the moderator list can act only while in the group.",
        ));
    }
    if restricts && !permission::allowed(&bot_record, Permission::Restrict) {
        return refuse(choose(
            "機器人需要「封鎖使用者」管理權限，請在群組管理員設定裡替機器人勾選後再試。",
            "机器人需要「封禁用户」管理权限，请在群组管理员设置里给机器人勾选后再试。",
            "The bot needs the admin right to ban users; enable it in the group's admin settings and try again.",
        ));
    }
    let user = match target {
        // Identities shared by many: nobody in particular to warn or ban.
        Sender::Anonymous => {
            return refuse(choose(
                "不能對匿名管理員執行此操作。",
                "不能对匿名管理员执行此操作。",
                "This cannot be done to an anonymous administrator.",
            ));
        }
        Sender::Service => {
            return refuse(choose(
                "不能對 Telegram 系統帳號執行此操作。",
                "不能对 Telegram 系统账号执行此操作。",
                "This cannot be done to a Telegram system account.",
            ));
        }
        Sender::Channel => return Ok(Some(vec![])),
        Sender::User(user) => user,
    };
    // Admins, the bot and the actor themselves cannot be targeted; say so briefly.
    if let Err(error) = permission::ensure_target(
        engine.api.as_ref(),
        scope.chat,
        actor.id,
        user.id,
        engine.bot_id,
    )
    .await
    {
        return Ok(Some(vec![notice(
            scope.chat,
            &language,
            escape_html(&error.to_string()),
        )]));
    }
    // Listed members do not act on one another (the administrators may).
    if authority == Authority::Listed && moderators::listed(&engine.db, &scope, user.id).await? {
        return refuse(choose(
            "不能對處置權限名單裡的成員執行此操作。",
            "不能对处置权限名单里的成员执行此操作。",
            "This cannot be done to a member of the moderator list.",
        ));
    }
    // 保護名單 (10-26): the bot's owners and its 授權名單 are never banned
    // or muted. A warning counts as anyone's; at the limit their messages
    // go and nothing more (as where a basic group cannot mute).
    let shielded = matches!(action, Reply::Warn | Reply::Ban | Reply::Mute(_))
        && engine.protects(user.id).await?;
    if shielded && action != Reply::Warn {
        return refuse(super::protection::refusal(&language));
    }
    let id = user.id;
    let who = mention(user);
    if action == Reply::Revoke {
        // The count's notices are the group's (09-29 R47): in the
        // deployment's language, as the warning's, not the actor's.
        let group = crate::bot::lang::default_language();
        let text = match revoke(engine, &scope, id, message.message_id, actor.id, at).await? {
            Some(count) => {
                engine
                    .db
                    .audit(
                        &scope,
                        actor.id,
                        "warning_revoked",
                        &json!({"target":id,"count":count,"limit":settings.limit,"update":update.update_id}),
                    )
                    .await?;
                crate::bot::lang::choose(
                    &group,
                    &format!(
                        "已撤銷 {{who}} 的一次警告，目前 {count}/{}。",
                        settings.limit
                    ),
                    &format!(
                        "已撤销 {{who}} 的一次警告，目前 {count}/{}。",
                        settings.limit
                    ),
                    &format!(
                        "One warning of {{who}} taken back; now {count}/{}.",
                        settings.limit
                    ),
                )
                .to_owned()
            }
            None => crate::bot::lang::choose(
                &group,
                "{who} 目前沒有警告。",
                "{who} 目前没有警告。",
                "{who} has no warnings.",
            )
            .to_owned(),
        };
        // As the warning notices: deleted after `notice_after` (09-30).
        return Ok(Some(vec![fading(
            notice_naming(scope.chat, &group, &text, &who),
            settings.notice_after,
        )?]));
    }
    // 警告 and 封 clean the group of the member's messages (09-30, the user:
    // 「要保護羣內訊息乾淨」, the two differ only in the ban): every message
    // of theirs the bot saw here within the time Telegram lets a bot delete
    // one, when the bot may delete.
    let clean = if matches!(action, Reply::Warn | Reply::Ban)
        && permission::allowed(&bot_record, Permission::Delete)
    {
        clean_up(engine, &scope, id, at).await?
    } else {
        vec![]
    };
    // The ban names its target, so `封 @B` sent as a reply to A still bans B.
    let mut direct = message.clone();
    direct.reply_to_message = None;
    let named = id.to_string();
    if action == Reply::Unmute {
        let mut effects = manual::command_by(
            engine,
            update,
            &direct,
            at,
            "/unmute",
            named.split_whitespace(),
            Some(authority),
        )
        .await?;
        super::ai::forget_appeal(engine, scope.chat, id).await?;
        effects.insert(
            0,
            fading(
                notice_naming(scope.chat, &language, "用戶 {who} 已解除禁言。", &who),
                settings.notice_after,
            )?,
        );
        return Ok(Some(effects));
    }
    if let Reply::Mute(minutes) = action {
        // 禁N (09-30): as `/mute <member> N`, and then, once the mute is
        // made, for how long, as the command says it.
        if !(1..=LONGEST_MUTE_MINUTES).contains(&minutes) {
            return refuse(choose(
                "禁言時間須介於 1 分鐘與 365 天（525600 分鐘）之間。",
                "禁言时间须介于 1 分钟与 365 天（525600 分钟）之间。",
                "A mute lasts from 1 minute to 365 days (525600 minutes).",
            ));
        }
        let args = format!("{id} {minutes}");
        let mut effects = manual::command_by(
            engine,
            update,
            &direct,
            at,
            "/mute",
            args.split_whitespace(),
            Some(authority),
        )
        .await?;
        effects.push(fading(
            manual::confirmation(scope.chat, "mute", &who, Some(minutes * 60)),
            settings.notice_after,
        )?);
        return Ok(Some(effects));
    }
    if action == Reply::Ban {
        let mut effects = manual::command_by(
            engine,
            update,
            &direct,
            at,
            "/ban",
            named.split_whitespace(),
            Some(authority),
        )
        .await?;
        reset(engine, &scope, id, at).await?;
        effects.insert(
            0,
            fading(
                notice_naming(scope.chat, &language, "用戶 {who} 已被封禁。", &who),
                settings.notice_after,
            )?,
        );
        effects.extend(clean);
        return Ok(Some(effects));
    }
    let count = increment(
        engine,
        &scope,
        id,
        message.message_id,
        actor.id,
        "reply",
        at,
    )
    .await?;
    engine
        .db
        .audit(
            &scope,
            actor.id,
            "warning",
            &json!({"target":id,"count":count,"limit":settings.limit,"update":update.update_id}),
        )
        .await?;
    if count >= settings.limit && shielded {
        reset(engine, &scope, id, at).await?;
        let mut effects = vec![fading(
            quoting(
                warned(
                    scope.chat,
                    &who,
                    count,
                    settings.limit,
                    Some(Outcome::Removed),
                ),
                message,
            ),
            settings.notice_after,
        )?];
        effects.extend(clean);
        return Ok(Some(effects));
    }
    if count >= settings.limit {
        // The ban first: only once it is made is the count cleared, so a
        // failure keeps the count and the retried update tries the ban again.
        let mut effects = manual::command_by(
            engine,
            update,
            &direct,
            at,
            "/ban",
            named.split_whitespace(),
            Some(authority),
        )
        .await?;
        reset(engine, &scope, id, at).await?;
        effects.insert(
            0,
            fading(
                quoting(
                    warned(scope.chat, &who, count, settings.limit, Some(Outcome::Ban)),
                    message,
                ),
                settings.notice_after,
            )?,
        );
        effects.extend(clean);
        return Ok(Some(effects));
    }
    // Quoting the administrator's word, as the reference bot does (09-29).
    let mut effects = vec![fading(
        quoting(
            warned(scope.chat, &who, count, settings.limit, None),
            message,
        ),
        settings.notice_after,
    )?];
    effects.extend(clean);
    Ok(Some(effects))
}
/// How long after it was sent a message can still be deleted by a bot
/// (Telegram: 48 hours), less a margin for the time the deletion waits.
pub const CLEAN_UP_SECONDS: i64 = 48 * 3600 - 600;
/// Deleting the member's messages in this group that the bot saw within
/// [`CLEAN_UP_SECONDS`], a hundred to a request (older ones a bot cannot
/// delete).
async fn clean_up(engine: &Engine, scope: &Scope, user: i64, at: i64) -> Result<Vec<Effect>> {
    Ok(deletions(
        scope.chat,
        &recent(engine, scope, user, at).await?,
    ))
}
/// The member's messages in this group that the bot saw within
/// [`CLEAN_UP_SECONDS`], oldest first.
pub(super) async fn recent(engine: &Engine, scope: &Scope, user: i64, at: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(&engine.db.sql(
        "SELECT message_id FROM message_history WHERE tenant=? AND chat_id=? AND user_id=? AND sent_at>=? ORDER BY message_id",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(at - CLEAN_UP_SECONDS)
    .fetch_all(&engine.db.pool)
    .await?)
}
/// Deleting the messages `ids` of `chat`, a hundred to a request.
pub(super) fn deletions(chat: i64, ids: &[i64]) -> Vec<Effect> {
    ids.chunks(100)
        .map(|chunk| {
            Effect::new(
                "deleteMessages",
                json!({"chat_id":chat,"message_ids":chunk}),
            )
        })
        .collect()
}
/// `effect` as a reply to `message` (sent anyway if it is gone).
fn quoting(mut effect: Effect, message: &Message) -> Effect {
    effect.body["reply_parameters"] =
        json!({"message_id":message.message_id,"allow_sending_without_reply":true});
    effect
}

/// Link rules that remove links: the lockdown, the cleanup and the anti-spam rule.
pub(crate) async fn link_rules_on(
    engine: &Engine,
    scope: &Scope,
    block: &LinkBlockSettings,
) -> Result<bool> {
    let cleanup: super::rules::CleanupSettings = engine.db.settings(scope, "cleanup").await?;
    let spam: super::rules::SpamSettings = engine.db.settings(scope, "spam").await?;
    Ok(block.enabled
        || (cleanup.enabled && (cleanup.links || cleanup.hidden_links))
        || (spam.enabled && spam.links))
}
fn duration_text(language: &str, seconds: i64) -> String {
    let (n, unit) = if seconds % 86400 == 0 {
        (
            seconds / 86400,
            crate::bot::lang::choose(language, "天", "天", " days"),
        )
    } else if seconds % 3600 == 0 {
        (
            seconds / 3600,
            crate::bot::lang::choose(language, "小時", "小时", " hours"),
        )
    } else {
        (
            seconds / 60,
            crate::bot::lang::choose(language, "分鐘", "分钟", " minutes"),
        )
    };
    format!("{n}{unit}")
}
impl Engine {
    /// 开门 / 关门 (09-27, from the 哈士奇 bot): every member may post links
    /// for a while, or link protection returns at once. Opening is the
    /// owners', or (when the group says so) that of whoever operates the
    /// bot here, asked live, for at most a day; closing is for whoever
    /// operates the bot. `None` when no link rule is on: the words are then
    /// ordinary chat.
    pub async fn link_door(
        &self,
        scope: &Scope,
        actor: i64,
        block: &mut LinkBlockSettings,
        door: Door,
        at: i64,
    ) -> Result<Option<Vec<Effect>>> {
        if !link_rules_on(self, scope, block).await? {
            return Ok(None);
        }
        let language = crate::bot::lang::default_language();
        let tr = |a, b, c| crate::bot::lang::choose(&language, a, b, c);
        let seconds = match door {
            // Closing is for whoever may operate the bot (1.1; any
            // administrator before), asked live.
            Door::Close => {
                if !self.controls(scope.chat, actor).await? {
                    return Ok(Some(vec![brief(
                        scope.chat,
                        &language,
                        tr(
                            "你沒有業主的授權，不能關門。",
                            "你没有业主的授权，不能关门。",
                            "The bot's owners have not authorized you, so you can't close the door.",
                        ),
                    )?]));
                }
                0
            }
            Door::Open(_) | Door::TooLong => {
                // 「授權名單」 (the choice's key is still `control`, from 控制權限):
                // whoever operates the bot here. Otherwise the owners alone
                // (10-10, `standing`; the group's creator before).
                let control = block.door_who == "control";
                let standing = self.standing(scope.chat, actor, None).await?;
                let allowed = if control {
                    standing.is_some()
                } else {
                    standing == Some(crate::bot::standing::Standing::Owner)
                };
                if !allowed {
                    return Ok(Some(vec![brief(
                        scope.chat,
                        &language,
                        if control {
                            tr(
                                "你沒有業主的授權，不能開門。",
                                "你没有业主的授权，不能开门。",
                                "The bot's owners have not authorized you, so you can't open the door.",
                            )
                        } else {
                            tr(
                                "只有業主可以開門。",
                                "只有业主可以开门。",
                                "Only the bot's owners can open the door.",
                            )
                        },
                    )?]));
                }
                let Door::Open(seconds) = door else {
                    let word = escape_html(&block.open_word);
                    return Ok(Some(vec![brief(
                        scope.chat,
                        &language,
                        tr(
                            &format!("開門最長 24 小時，例如「{word} 2h」「{word} 1d」。"),
                            &format!("开门最长 24 小时，例如「{word} 2h」「{word} 1d」。"),
                            &format!(
                                "The door opens for at most 24 hours, e.g. \"{word} 2h\" or \"{word} 1d\"."
                            ),
                        ),
                    )?]));
                };
                seconds
            }
        };
        // Only the deadline is written: the owner may have changed the door
        // settings meanwhile (in private chat, another lane), and the block
        // read for this message must not put them back.
        let until = if seconds > 0 { at + seconds } else { 0 };
        block.open_until = until;
        self.db
            .edit_settings(scope, "linkblock", move |mut value| {
                value["open_until"] = json!(until);
                Ok(value)
            })
            .await?;
        self.db
            .audit(
                scope,
                actor,
                "link_door",
                &json!({"actor":actor,"seconds":seconds}),
            )
            .await?;
        let text = if seconds > 0 {
            tr(
                &format!(
                    "🚪 已開門：{} 內所有成員都能發連結，時間到自動恢復連結防護。",
                    duration_text(&language, seconds)
                ),
                &format!(
                    "🚪 已开门：{} 内所有成员都能发链接，时间到自动恢复链接防护。",
                    duration_text(&language, seconds)
                ),
                &format!(
                    "🚪 Door open: for {} everyone may post links; link protection then returns.",
                    duration_text(&language, seconds)
                ),
            )
            .to_owned()
        } else {
            tr(
                "🔒 已關門：連結防護恢復。",
                "🔒 已关门：链接防护恢复。",
                "🔒 Door closed: link protection is back.",
            )
            .to_owned()
        };
        Ok(Some(vec![notice(scope.chat, &language, text)]))
    }
    /// The lockdown removed a link: say who, briefly (the notice deletes itself).
    pub async fn link_notice(
        &self,
        scope: &Scope,
        user: &User,
        message: i64,
        at: i64,
    ) -> Result<()> {
        let language = crate::bot::lang::default_language();
        let effect = brief(
            scope.chat,
            &language,
            &format!(
                "{} {}",
                mention(user),
                crate::bot::lang::choose(
                    &language,
                    "未經允許發送連結，已刪除。",
                    "未经允许发送链接，已删除。",
                    "posted a link without permission; it was removed.",
                )
            ),
        )?;
        self.db
            .enqueue(
                &format!("{}:linknotice:{}:{message}", self.tenant, scope.chat),
                scope,
                "telegram",
                &serde_json::to_value(effect)?,
                at,
            )
            .await
    }
    /// 咬他 (09-27, from the 哈士奇 bot): for a few minutes every message of the
    /// member replied to gets a teasing reply. Administrators cannot be bitten,
    /// nor, by a member of the moderator list, another listed member; a listed
    /// member (or a listed administrator the owner's control rules leave out)
    /// bites only from within the group (09-28).
    pub async fn bite(
        &self,
        message: &Message,
        target: &Sender,
        settings: &WarnSettings,
        authority: Authority,
        at: i64,
    ) -> Result<Option<Vec<Effect>>> {
        // A channel identity: left alone, without a word (09-28).
        if matches!(target, Sender::Channel) {
            return Ok(Some(vec![]));
        }
        let Some(actor) = message.from.as_ref() else {
            return Ok(None);
        };
        let scope = self.scope(message.chat.id);
        let language = crate::bot::lang::default_language();
        let mut authority = authority;
        if authority == Authority::Admin && self.require_manage(scope.chat, actor.id).await.is_err()
        {
            // An administrator the owner also listed bites by the list.
            if !moderators::listed(&self.db, &scope, actor.id).await? {
                return Ok(None);
            }
            authority = Authority::Listed;
        }
        // A listed member bites only from within the group.
        if authority == Authority::Listed {
            let record = self
                .api
                .call(
                    "getChatMember",
                    json!({"chat_id":scope.chat,"user_id":actor.id}),
                )
                .await?;
            if !moderators::present(&record) {
                return Ok(Some(vec![brief(
                    scope.chat,
                    &language,
                    crate::bot::lang::choose(
                        &language,
                        "處置權限名單的成員要在群裡才能處置。",
                        "处置权限名单的成员要在群里才能处置。",
                        "Members of the moderator list can act only while in the group.",
                    ),
                )?]));
            }
        }
        // The anonymous administrators, a service account: nobody whose next
        // messages could be answered (09-28).
        let Sender::User(target) = target else {
            return Ok(Some(vec![brief(
                scope.chat,
                &language,
                crate::bot::lang::choose(
                    &language,
                    "只能咬一般成員。",
                    "只能咬一般成员。",
                    "Only ordinary members can be bitten.",
                ),
            )?]));
        };
        if let Err(error) = permission::ensure_target(
            self.api.as_ref(),
            scope.chat,
            actor.id,
            target.id,
            self.bot_id,
        )
        .await
        {
            return Ok(Some(vec![brief(
                scope.chat,
                &language,
                &escape_html(&error.to_string()),
            )?]));
        }
        if authority == Authority::Listed && moderators::listed(&self.db, &scope, target.id).await?
        {
            return Ok(Some(vec![brief(
                scope.chat,
                &language,
                crate::bot::lang::choose(
                    &language,
                    "不能對處置權限名單裡的成員執行此操作。",
                    "不能对处置权限名单里的成员执行此操作。",
                    "This cannot be done to a member of the moderator list.",
                ),
            )?]));
        }
        let minutes = settings.bite_minutes.clamp(1, 60);
        sqlx::query(
            &self
                .db
                .sql("DELETE FROM bitten_members WHERE tenant=? AND chat_id=? AND user_id=?"),
        )
        .bind(&self.tenant)
        .bind(scope.chat)
        .bind(target.id)
        .execute(&self.db.pool)
        .await?;
        sqlx::query(&self.db.sql(
            "INSERT INTO bitten_members (tenant,chat_id,user_id,expires_at) VALUES (?,?,?,?)",
        ))
        .bind(&self.tenant)
        .bind(scope.chat)
        .bind(target.id)
        .bind(at + minutes * 60)
        .execute(&self.db.pool)
        .await?;
        self.db
            .audit(
                &scope,
                actor.id,
                "bite",
                &json!({"target":target.id,"minutes":minutes}),
            )
            .await?;
        modlog::record(
            &self.db,
            &scope,
            &format!("bite:{}:{}", scope.chat, message.message_id),
            &Entry::new(actor.id, target.id, "bite", "reply").lasting(minutes * 60),
            at,
        )
        .await?;
        Ok(Some(vec![notice(
            scope.chat,
            &language,
            format!(
                "{}\n{}",
                insult(&mention(target)),
                crate::bot::lang::choose(
                    &language,
                    &format!("接下來 {minutes} 分鐘他一說話就會被回嗆！"),
                    &format!("接下来 {minutes} 分钟他一说话就会被回呛！"),
                    &format!(
                        "For the next {minutes} minutes every message of theirs gets a comeback!"
                    ),
                )
            ),
        )]))
    }
    /// A bitten member spoke: the teasing reply, while the bite lasts.
    pub async fn bitten_reply(
        &self,
        message: &Message,
        user: &User,
        at: i64,
    ) -> Result<Option<Effect>> {
        let until: Option<i64> = sqlx::query_scalar(&self.db.sql(
            "SELECT expires_at FROM bitten_members WHERE tenant=? AND chat_id=? AND user_id=?",
        ))
        .bind(&self.tenant)
        .bind(message.chat.id)
        .bind(user.id)
        .fetch_optional(&self.db.pool)
        .await?;
        if until.is_none_or(|until| until <= at) {
            return Ok(None);
        }
        Ok(Some(Effect::new(
            "sendMessage",
            json!({"chat_id":message.chat.id,"text":insult(&mention(user)),"parse_mode":"HTML","reply_parameters":{"message_id":message.message_id,"allow_sending_without_reply":true}}),
        )))
    }
}
/// The 哈士奇 bot's teasing lines, kept as written (`{}` is the member).
const INSULTS: [&str; 4] = [
    "🐾 🛑 汪！死死咬住 {} 的裤腿狂甩！撕拉一声，底裤都给你露出来！让你乱叫！",
    "🐾 🦴 嗷呜——！！本哈一口咬住 {} 的屁股疯狂旋转撕扯，直接啃成拖把流苏！",
    "🐾 🔥 汪汪汪！{} 正在被本哈当成磨牙棒疯狂啃噬，脑壳上全是口水和牙印！",
    "🐾 💀 嗷呜！本哈一记飞狗在天，迎面一脚，直接咬住 {} 命运的咽喉！",
];
fn insult(who: &str) -> String {
    use rand::seq::SliceRandom;
    INSULTS
        .choose(&mut rand::rngs::OsRng)
        .unwrap_or(&INSULTS[0])
        .replace("{}", who)
}
