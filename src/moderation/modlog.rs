//! 處置紀錄 (09-28 使用者逐項核對): who did what to whom in a group. A
//! warning and its revocation, a mute and its lifting, a ban and its lifting,
//! a kick and a bite, whether from a reply word, a moderation command, the
//! member menu, an automatic rule or the AI review. An action Telegram
//! carries out is recorded once the platform accepted it (the job runner,
//! see [`from_effect`]); a warning, a revocation and a bite as they are
//! stored. Records go after [`KEEP_SECONDS`]; the administrators' private
//! panel shows them [`PAGE`] to a page (bot::modlog).
use crate::{
    db::Database,
    model::{Effect, Scope},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Any, Transaction};
use std::{collections::HashMap, sync::Mutex};

/// How long a record is kept: 90 days (09-28).
pub const KEEP_SECONDS: i64 = 90 * 86400;
/// Records on one page of the panel.
pub const PAGE: i64 = 10;
/// The actions on record.
pub const ACTIONS: [&str; 8] = [
    "warn", "revoke", "mute", "unmute", "ban", "unban", "kick", "bite",
];
/// Where an effect carries its entry until it is sent.
const KEY: &str = "_moderation_log";

/// One action on record.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Who acted; 0 is the bot on its own (an automatic rule, the AI review).
    pub actor: i64,
    pub target: i64,
    /// One of [`ACTIONS`].
    pub action: String,
    /// A mute's, a timed ban's or a bite's length; 0: none, or for good.
    #[serde(default)]
    pub seconds: i64,
    /// What it came from: `reply` (a reply word, or its @mention form),
    /// `command`, `menu` (the member menu), `web` (the member page of the
    /// web dashboard, 補五十五), `ai` (the AI review, or an administrator's
    /// button on its notice), `appeal` (the AI review's self-service
    /// unmute), `admit` (/入群), `amnesty` (解除, the owners' amnesty in
    /// every group, 10-26), or the automatic rule (`words`, `spam`,
    /// `speak`, `nsfw`, `reactlimit`, `quickleave`), or `guest` (a guest
    /// bot banned from the groups, 10-08).
    #[serde(default)]
    pub source: String,
}
impl Entry {
    pub fn new(actor: i64, target: i64, action: &str, source: &str) -> Self {
        Self {
            actor,
            target,
            action: action.into(),
            seconds: 0,
            source: source.into(),
        }
    }
    pub fn lasting(mut self, seconds: i64) -> Self {
        self.seconds = seconds.max(0);
        self
    }
    /// Carried by `effect`, and recorded once the platform accepted it.
    pub fn attach(&self, effect: &mut Effect) -> Result<()> {
        effect.body[KEY] = serde_json::to_value(self)?;
        Ok(())
    }
}
/// What `effect`, just accepted by the platform, puts on record: the entry
/// it carries, or, for a member-menu action (whose effects are compared with
/// their confirmation when sent, so they carry none) and a moderation
/// command queued before the records began, what its manual guard says.
pub fn from_effect(effect: &Effect) -> Option<Entry> {
    if let Some(entry) = effect.body.get(KEY) {
        return serde_json::from_value(entry.clone()).ok();
    }
    let guard = effect.body.get("_manual_moderation")?;
    let action = guard["action"].as_str()?;
    // A kick's release is the kick's second half.
    if !ACTIONS.contains(&action) {
        return None;
    }
    // Confirmed at `expires_at` minus 300 seconds, and restricted until
    // that time plus the length (a kick's until_date is its own release).
    let seconds = match (
        effect.body["until_date"].as_i64(),
        guard["expires_at"].as_i64(),
    ) {
        (Some(until), Some(expires)) if action != "kick" => until - (expires - 300),
        _ => 0,
    };
    let menu = guard["request"].as_str().is_some_and(|r| !r.is_empty());
    Some(
        Entry::new(
            guard["actor"].as_i64()?,
            effect.body["user_id"].as_i64()?,
            action,
            if menu { "menu" } else { "command" },
        )
        .lasting(seconds),
    )
}
/// Put `entry` on record under `id`, once: a retried job or update adds
/// nothing. Whether it is new.
pub async fn record(
    db: &Database,
    scope: &Scope,
    id: &str,
    entry: &Entry,
    at: i64,
) -> Result<bool> {
    let mut tx = db.pool.begin().await?;
    let new = record_tx(db, &mut tx, scope, id, entry, at).await?;
    tx.commit().await?;
    Ok(new)
}
/// `record` within `tx`: on record only if what it records is.
pub async fn record_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    id: &str,
    entry: &Entry,
    at: i64,
) -> Result<bool> {
    let done = sqlx::query(&db.sql(
        "INSERT OR IGNORE INTO moderation_log (tenant,id,chat_id,actor,target,action,detail,created_at) VALUES (?,?,?,?,?,?,?,?)",
    ))
    .bind(&scope.tenant)
    .bind(id)
    .bind(scope.chat)
    .bind(entry.actor)
    .bind(entry.target)
    .bind(&entry.action)
    .bind(json!({"seconds":entry.seconds,"source":entry.source}).to_string())
    .bind(at)
    .execute(&mut **tx)
    .await?;
    Ok(done.rows_affected() == 1)
}
/// One action on record, as the panel lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub entry: Entry,
    pub at: i64,
}
/// One page of this group's records within the last [`KEEP_SECONDS`],
/// newest first, and how many there are; with `member`, only those by or on
/// that member.
pub async fn page(
    db: &Database,
    scope: &Scope,
    member: Option<i64>,
    page: i64,
    at: i64,
) -> Result<(Vec<Record>, i64)> {
    let filter = Filter {
        member,
        ..Filter::default()
    };
    page_filtered(db, scope, &filter, page, PAGE, at).await
}
/// Where a record can come from (see [`Entry::source`]).
pub const SOURCES: [&str; 15] = [
    "reply",
    "command",
    "menu",
    "web",
    "admit",
    "amnesty",
    "ai",
    "appeal",
    "words",
    "spam",
    "speak",
    "nsfw",
    "reactlimit",
    "quickleave",
    "guest",
];
/// The records a page narrows to (網頁後台 處置紀錄, 補五十五): by or on one
/// member, some actions only (of [`ACTIONS`]), some sources only (of
/// [`SOURCES`]), and a time from `since` until before `until`. Empty
/// lists and `None`: no narrowing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub member: Option<i64>,
    pub actions: Vec<String>,
    pub sources: Vec<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
}
/// One page of `size` of this group's records within the last
/// [`KEEP_SECONDS`] that `filter` keeps, newest first, and how many it
/// keeps. An action or a source not on record is refused.
pub async fn page_filtered(
    db: &Database,
    scope: &Scope,
    filter: &Filter,
    page: i64,
    size: i64,
    at: i64,
) -> Result<(Vec<Record>, i64)> {
    anyhow::ensure!(
        filter.actions.iter().all(|a| ACTIONS.contains(&a.as_str()))
            && filter.sources.iter().all(|s| SOURCES.contains(&s.as_str()))
            && (1..=200).contains(&size),
        "invalid moderation log filter"
    );
    let mut clause = String::new();
    if filter.member.is_some() {
        clause.push_str(" AND (actor=? OR target=?)");
    }
    if !filter.actions.is_empty() {
        clause.push_str(&format!(
            " AND action IN ({})",
            vec!["?"; filter.actions.len()].join(",")
        ));
    }
    // The source is in the record's detail (`{"seconds":…,"source":"…"}`);
    // the sources are plain words, so a pattern says them exactly.
    if !filter.sources.is_empty() {
        clause.push_str(&format!(
            " AND ({})",
            vec!["detail LIKE ?"; filter.sources.len()].join(" OR ")
        ));
    }
    if filter.until.is_some() {
        clause.push_str(" AND created_at<?");
    }
    let since = filter
        .since
        .map_or(at - KEEP_SECONDS, |since| since.max(at - KEEP_SECONDS));
    let patterns: Vec<String> = filter
        .sources
        .iter()
        .map(|source| format!("%\"source\":\"{source}\"%"))
        .collect();
    let sql = db.sql(&format!(
        "SELECT actor,target,action,detail,created_at FROM moderation_log WHERE tenant=? AND chat_id=? AND created_at>=?{clause} ORDER BY created_at DESC,id DESC LIMIT ? OFFSET ?"
    ));
    let mut rows = sqlx::query_as::<_, (i64, i64, String, String, i64)>(&sql)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(since);
    if let Some(member) = filter.member {
        rows = rows.bind(member).bind(member);
    }
    for action in &filter.actions {
        rows = rows.bind(action);
    }
    for pattern in &patterns {
        rows = rows.bind(pattern);
    }
    if let Some(until) = filter.until {
        rows = rows.bind(until);
    }
    let rows = rows
        .bind(size)
        .bind(page.max(0).saturating_mul(size))
        .fetch_all(&db.pool)
        .await?;
    let sql = db.sql(&format!(
        "SELECT COUNT(*) FROM moderation_log WHERE tenant=? AND chat_id=? AND created_at>=?{clause}"
    ));
    let mut total = sqlx::query_scalar::<_, i64>(&sql)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(since);
    if let Some(member) = filter.member {
        total = total.bind(member).bind(member);
    }
    for action in &filter.actions {
        total = total.bind(action);
    }
    for pattern in &patterns {
        total = total.bind(pattern);
    }
    if let Some(until) = filter.until {
        total = total.bind(until);
    }
    let total = total.fetch_one(&db.pool).await?;
    Ok((rows.into_iter().map(decode).collect(), total))
}
fn decode((actor, target, action, detail, at): (i64, i64, String, String, i64)) -> Record {
    let detail: Value = serde_json::from_str(&detail).unwrap_or_default();
    Record {
        entry: Entry {
            actor,
            target,
            action,
            seconds: detail["seconds"].as_i64().unwrap_or(0),
            source: detail["source"].as_str().unwrap_or_default().into(),
        },
        at,
    }
}
/// The most records [`banned`] reads.
const BANS_READ: i64 = 20_000;
/// Who the records say is banned here now (網頁後台 封禁中, 補五十五): each
/// member whose latest ban, unban or kick on record (within
/// [`KEEP_SECONDS`]) is a ban that has not run out, newest first, with
/// that ban. A guess, as the page says: Telegram tells a bot no list of the
/// banned, a ban made in Telegram itself or before the records is not
/// known, and one lifted there still shows.
pub async fn banned(db: &Database, scope: &Scope, at: i64) -> Result<Vec<Record>> {
    let rows = sqlx::query_as::<_, (i64, i64, String, String, i64)>(&db.sql(
        "SELECT actor,target,action,detail,created_at FROM moderation_log WHERE tenant=? AND chat_id=? AND created_at>=? AND action IN ('ban','unban','kick') ORDER BY created_at DESC,id DESC LIMIT ?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(at - KEEP_SECONDS)
    .bind(BANS_READ)
    .fetch_all(&db.pool)
    .await?;
    let mut decided = std::collections::HashSet::new();
    Ok(rows
        .into_iter()
        .map(decode)
        .filter(|record| decided.insert(record.entry.target))
        .filter(|record| {
            record.entry.action == "ban"
                && (record.entry.seconds == 0 || record.at + record.entry.seconds > at)
        })
        .collect())
}
/// Clear the records past [`KEEP_SECONDS`]; how many went.
pub async fn prune(db: &Database, tenant: &str, at: i64) -> Result<u64> {
    Ok(
        sqlx::query(&db.sql("DELETE FROM moderation_log WHERE tenant=? AND created_at<?"))
            .bind(tenant)
            .bind(at - KEEP_SECONDS)
            .execute(&db.pool)
            .await?
            .rows_affected(),
    )
}
/// Whether this deployment's daily clearing is due (the scheduler comes by
/// every half minute; the old records go once a day, and once after a
/// start).
pub fn prune_due(tenant: &str, at: i64) -> bool {
    static NEXT: Mutex<Option<HashMap<String, i64>>> = Mutex::new(None);
    let mut next = NEXT.lock().unwrap_or_else(|e| e.into_inner());
    let next = next.get_or_insert_with(HashMap::new);
    if next.get(tenant).is_some_and(|due| at < *due) {
        return false;
    }
    next.insert(tenant.to_owned(), at + 86400);
    true
}
