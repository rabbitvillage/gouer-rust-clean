use crate::{
    db::{Database, now},
    model::Scope,
};
use anyhow::{Result, bail};
use chrono::{Datelike, TimeZone};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub message_points: i64,
    pub checkin_points: i64,
    pub streak_bonus: i64,
    pub streak_cap: i64,
    pub ignore_stickers: bool,
    pub delete_after: i64,
    pub timezone: String,
    /// Points for each member brought in through one's invite link (0: none).
    pub invite_points: i64,
    /// Invites a day that earn points, per member (0: no limit).
    pub invite_daily_limit: i64,
    /// The word that checks in (either script counts: 簽到 is also 签到).
    pub checkin_keyword: String,
    /// Points a member may earn by posting in one day (0: no limit).
    pub message_daily_cap: i64,
    /// Characters a message needs to earn points (0: any).
    pub min_length: i64,
    /// One more word, beside 積分 and jf, that shows a member's balance.
    pub points_alias: String,
    /// One more word, beside 積分排名 and /points_rank, that shows the ranking.
    pub rank_alias: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            message_points: 1,
            checkin_points: 5,
            // Kept but off by default (09-27): the streak bonus and the
            // no-points-for-stickers rule are switched on per group under 更多.
            streak_bonus: 0,
            streak_cap: 7,
            ignore_stickers: false,
            delete_after: 0,
            // The deployment's (09-29); a group's saved one stays.
            timezone: crate::bot::lang::default_timezone(),
            invite_points: 0,
            invite_daily_limit: 0,
            checkin_keyword: "簽到".into(),
            message_daily_cap: 0,
            min_length: 0,
            points_alias: String::new(),
            rank_alias: String::new(),
        }
    }
}
/// Words a member types to check in or ask for points: at most this long.
pub const MAX_WORD: usize = 20;
/// Whether `text` is `word`: trimmed, ignoring case and Traditional or
/// Simplified forms (簽到 is 签到).
pub fn is_word(text: &str, word: &str) -> bool {
    let fold = |s: &str| crate::bot::lang::fold(s.trim()).to_lowercase();
    !word.trim().is_empty() && fold(text) == fold(word)
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        if self.message_points < 0
            || self.checkin_points < 0
            || self.streak_bonus < 0
            || self.streak_cap < 0
            || self.streak_cap > 365
            || !(0..=crate::content::delivery::MAX_DELETE_DELAY).contains(&self.delete_after)
            || !(0..=1000).contains(&self.invite_points)
            || !(0..=10_000).contains(&self.invite_daily_limit)
            || !(0..=500).contains(&self.message_daily_cap)
            || !(0..=500).contains(&self.min_length)
        {
            bail!("積分設定超出範圍。");
        }
        // A word starting with / is read as a command and never gets here.
        let word = |w: &str| {
            w.chars().count() <= MAX_WORD && !w.contains('\n') && !w.trim_start().starts_with('/')
        };
        if self.checkin_keyword.trim().is_empty()
            || !word(&self.checkin_keyword)
            || !word(&self.points_alias)
            || !word(&self.rank_alias)
        {
            bail!("關鍵詞要 1-20 個字、只能一行，也不能用 / 開頭（那是指令）。");
        }
        let _: chrono_tz::Tz = self.timezone.parse()?;
        Ok(())
    }
}

impl Settings {
    pub fn is_checkin(&self, text: &str) -> bool {
        is_word(text, &self.checkin_keyword)
    }
    pub fn is_balance_query(&self, text: &str) -> bool {
        ["積分", "jf", &self.points_alias]
            .iter()
            .any(|w| is_word(text, w))
    }
    pub fn is_rank_query(&self, text: &str) -> bool {
        ["積分排名", &self.rank_alias]
            .iter()
            .any(|w| is_word(text, w))
    }
}
/// When the group's day (in its points timezone) that holds `at` began.
pub fn day_start(timezone: &str, at: i64) -> i64 {
    let tz: chrono_tz::Tz = timezone.parse().unwrap_or(chrono_tz::Asia::Shanghai);
    tz.timestamp_opt(at, 0)
        .single()
        .and_then(|d| d.date_naive().and_hms_opt(0, 0, 0))
        .and_then(|d| tz.from_local_datetime(&d).earliest())
        .map_or(at - 86_400, |d| d.timestamp())
}
/// What one more message earns: the reward, cut to what the daily cap leaves
/// today; `None` once the cap is reached.
pub async fn message_reward(
    db: &Database,
    scope: &Scope,
    user: i64,
    at: i64,
    settings: &Settings,
) -> Result<Option<i64>> {
    if settings.message_daily_cap == 0 {
        return Ok(Some(settings.message_points));
    }
    let earned: i64 = sqlx::query_scalar(&db.sql(
        "SELECT CAST(COALESCE(SUM(delta),0) AS BIGINT) FROM point_entries WHERE tenant=? AND chat_id=? AND user_id=? AND reason='message' AND created_at>=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(day_start(&settings.timezone, at))
    .fetch_one(&db.pool)
    .await?;
    let left = settings.message_daily_cap - earned;
    Ok((left > 0).then(|| settings.message_points.min(left)))
}
/// Every member's balance and point history in the group, gone (the points
/// page's 清空資料): (balances, history entries) removed.
pub async fn clear(db: &Database, scope: &Scope) -> Result<(u64, u64)> {
    let mut tx = db.pool.begin().await?;
    let entries = sqlx::query(&db.sql("DELETE FROM point_entries WHERE tenant=? AND chat_id=?"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let balances = sqlx::query(&db.sql("DELETE FROM points WHERE tenant=? AND chat_id=?"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    Ok((balances, entries))
}
pub async fn balance(db: &Database, scope: &Scope, user: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &db.sql("SELECT balance FROM points WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?
    .unwrap_or(0))
}
pub async fn adjust(
    db: &Database,
    scope: &Scope,
    user: i64,
    delta: i64,
    key: &str,
    reason: &str,
) -> Result<bool> {
    let mut tx = db.pool.begin().await?;
    let added = adjust_tx(db, &mut tx, scope, user, delta, key, reason).await?;
    tx.commit().await?;
    Ok(added)
}
pub async fn adjust_tx(
    db: &Database,
    tx: &mut sqlx::Transaction<'_, sqlx::Any>,
    scope: &Scope,
    user: i64,
    delta: i64,
    key: &str,
    reason: &str,
) -> Result<bool> {
    let id = format!("{}:{}:{}:{}", scope.tenant, scope.chat, user, key);
    if id.len() > 160 || delta.unsigned_abs() > 1_000_000_000 {
        bail!("積分操作超出範圍。");
    }
    let inserted=sqlx::query(&db.sql(&format!("{} INTO point_entries (id,tenant,chat_id,user_id,delta,reason,created_at) VALUES (?,?,?,?,?,?,?)",db.insert_ignore())))
        .bind(id).bind(&scope.tenant).bind(scope.chat).bind(user).bind(delta).bind(reason).bind(now()).execute(&mut **tx).await?;
    if inserted.rows_affected() == 0 {
        return Ok(false);
    };
    sqlx::query(&db.sql(&format!(
        "{} INTO points (tenant,chat_id,user_id) VALUES (?,?,?)",
        db.insert_ignore()
    )))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .execute(&mut **tx)
    .await?;
    let changed=sqlx::query(&db.sql("UPDATE points SET balance=balance+? WHERE tenant=? AND chat_id=? AND user_id=? AND balance+?>=0 AND balance+?<=9000000000000000"))
        .bind(delta).bind(&scope.tenant).bind(scope.chat).bind(user).bind(delta).bind(delta).execute(&mut **tx).await?;
    if changed.rows_affected() != 1 {
        bail!("積分不足或超出上限。");
    }
    if reason == "message" {
        sqlx::query(&db.sql(
            "UPDATE points SET messages=messages+1 WHERE tenant=? AND chat_id=? AND user_id=?",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user)
        .execute(&mut **tx)
        .await?;
    }
    Ok(true)
}

#[derive(Debug, PartialEq)]
pub struct Checkin {
    pub added: bool,
    pub gained: i64,
    pub streak: i64,
    pub total: i64,
}
pub async fn checkin(
    db: &Database,
    scope: &Scope,
    user: i64,
    at: i64,
    settings: &Settings,
) -> Result<Checkin> {
    settings.validate()?;
    let tz: chrono_tz::Tz = settings.timezone.parse()?;
    let date = tz
        .timestamp_opt(at, 0)
        .single()
        .ok_or_else(|| anyhow::anyhow!("invalid timestamp"))?
        .date_naive();
    let previous:Vec<String>=sqlx::query_scalar(&db.sql("SELECT id FROM point_entries WHERE tenant=? AND chat_id=? AND user_id=? AND reason='checkin' ORDER BY created_at DESC LIMIT 366"))
        .bind(&scope.tenant).bind(scope.chat).bind(user).fetch_all(&db.pool).await?;
    let mut streak = 1i64;
    for offset in 1..=365 {
        let d = date - chrono::Duration::days(offset);
        if previous
            .iter()
            .any(|id| id.ends_with(&format!(":checkin:{d}")))
        {
            streak += 1;
        } else {
            break;
        }
    }
    let gained = settings
        .checkin_points
        .checked_add(
            settings
                .streak_bonus
                .checked_mul((streak - 1).min(settings.streak_cap))
                .ok_or_else(|| anyhow::anyhow!("points overflow"))?,
        )
        .ok_or_else(|| anyhow::anyhow!("points overflow"))?;
    let added = adjust(
        db,
        scope,
        user,
        gained,
        &format!("checkin:{date}"),
        "checkin",
    )
    .await?;
    let _ = date.year();
    Ok(Checkin {
        added,
        gained: if added { gained } else { 0 },
        streak,
        total: balance(db, scope, user).await?,
    })
}
/// The group's top twenty. The accounts many share (channel identities, the
/// linked channel's forwards, anonymous administrators) are nobody's and
/// stay out, points they earned before 整體審查 09-29 included.
pub async fn ranking(db: &Database, scope: &Scope) -> Result<Vec<(i64, i64)>> {
    let shared = crate::moderation::sender::SERVICE_ACCOUNTS
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    Ok(sqlx::query_as(&db.sql(&format!("SELECT user_id,balance FROM points WHERE tenant=? AND chat_id=? AND user_id NOT IN ({shared}) ORDER BY balance DESC,user_id LIMIT 20"))).bind(&scope.tenant).bind(scope.chat).fetch_all(&db.pool).await?)
}

/// One member's standing in the group's points (網頁後台積分管理, 10-21):
/// their place in the ranking, balance, rewarded messages, and the name and
/// @username the bot knows them by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Holder {
    pub rank: usize,
    pub user: i64,
    pub balance: i64,
    pub messages: i64,
    pub name: String,
    pub username: String,
}
/// Rows a search reads at most (a group's whole points table, as a rule).
pub const SEARCH_ROWS: i64 = 50_000;
fn holder(rank: usize, user: i64, balance: i64, messages: i64, body: Option<&str>) -> Holder {
    let known = body.and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok());
    let username = known
        .as_ref()
        .and_then(|v| v["username"].as_str())
        .unwrap_or_default()
        .to_owned();
    Holder {
        rank,
        user,
        balance,
        messages,
        name: super::invites::display_name(body, user),
        username,
    }
}
/// Every member with points in the group, most first, the shared accounts
/// left out as in [`ranking`] (whose top twenty these begin with); with
/// `query`, only those whose number, name or @username holds it (either
/// script, any case). The page from `offset`, and how many there are.
pub async fn list_balances(
    db: &Database,
    scope: &Scope,
    query: &str,
    offset: usize,
    limit: usize,
) -> Result<(Vec<Holder>, usize)> {
    let shared = crate::moderation::sender::SERVICE_ACCOUNTS
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let query = query.trim();
    let select = |tail: &str| {
        db.sql(&format!(
            "SELECT p.user_id,p.balance,p.messages,u.body FROM points p LEFT JOIN users u ON u.tenant=p.tenant AND u.user_id=p.user_id WHERE p.tenant=? AND p.chat_id=? AND p.user_id NOT IN ({shared}) ORDER BY p.balance DESC,p.user_id {tail}"
        ))
    };
    if query.is_empty() {
        let total: i64 = sqlx::query_scalar(&db.sql(&format!(
            "SELECT COUNT(*) FROM points WHERE tenant=? AND chat_id=? AND user_id NOT IN ({shared})"
        )))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .fetch_one(&db.pool)
        .await?;
        let rows: Vec<(i64, i64, i64, Option<String>)> =
            sqlx::query_as(&select("LIMIT ? OFFSET ?"))
                .bind(&scope.tenant)
                .bind(scope.chat)
                .bind(limit as i64)
                .bind(offset as i64)
                .fetch_all(&db.pool)
                .await?;
        let page = rows
            .into_iter()
            .enumerate()
            .map(|(i, (user, balance, messages, body))| {
                holder(offset + i + 1, user, balance, messages, body.as_deref())
            })
            .collect();
        return Ok((page, usize::try_from(total).unwrap_or(0)));
    }
    let rows: Vec<(i64, i64, i64, Option<String>)> = sqlx::query_as(&select("LIMIT ?"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(SEARCH_ROWS)
        .fetch_all(&db.pool)
        .await?;
    let fold = |s: &str| crate::bot::lang::fold(s).to_lowercase();
    let wanted = fold(query.trim_start_matches('@'));
    let found: Vec<Holder> = rows
        .into_iter()
        .enumerate()
        .map(|(i, (user, balance, messages, body))| {
            holder(i + 1, user, balance, messages, body.as_deref())
        })
        .filter(|h| {
            h.user.to_string().contains(query)
                || fold(&h.name).contains(&wanted)
                || (!h.username.is_empty() && fold(&h.username).contains(&wanted))
        })
        .collect();
    let total = found.len();
    Ok((found.into_iter().skip(offset).take(limit).collect(), total))
}
