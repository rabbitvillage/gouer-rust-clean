//! 群組統計 (approved 09-26; reference screenshot 01.12.29): who speaks, who
//! brings members in, who comes and goes, per day in the group's time zone.
//! Counted from what the bot sees: messages (message_history) and the joins
//! and leaves recorded since 09-26 (member_events).
use super::invites::{self, SERVICE_ACCOUNTS};
use crate::{db::Database, model::Scope};
use anyhow::{Result, bail};
use chrono::{Datelike, TimeZone};
use serde::{Deserialize, Serialize};

/// Rows in a ranking.
pub const RANK_SIZE: i64 = 20;

/// 統計設定 (module `stats`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Where a day begins and ends.
    pub timezone: String,
    /// Members may use the group commands (/stats, /stat, /stat_week,
    /// /invite_rank); otherwise only administrators.
    pub members_query: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            // The deployment's (09-29); a group's saved one stays.
            timezone: crate::bot::lang::default_timezone(),
            members_query: true,
        }
    }
}
impl Settings {
    pub fn zone(&self) -> chrono_tz::Tz {
        self.timezone.parse().unwrap_or(chrono_tz::Asia::Shanghai)
    }
}

/// The reports on the statistics page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Report {
    /// 今日發言排名
    SpeechToday,
    /// 7日發言排名
    SpeechWeek,
    /// 7日發言統計 (messages per day)
    SpeechDays,
    /// 月發言排名
    SpeechMonth,
    /// 今日邀請排名
    InvitesToday,
    /// 7日邀請統計 (counted invites per day)
    InviteDays,
    /// 累計邀請排名 (since the invite data was last cleared)
    InvitesAll,
    /// 今日進退群資料
    MembersToday,
    /// 7日進退群統計
    MemberDays,
}
impl Report {
    pub const ALL: [Report; 9] = [
        Report::SpeechToday,
        Report::SpeechWeek,
        Report::SpeechDays,
        Report::SpeechMonth,
        Report::InvitesToday,
        Report::InviteDays,
        Report::InvitesAll,
        Report::MembersToday,
        Report::MemberDays,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Report::SpeechToday => "sd",
            Report::SpeechWeek => "sw",
            Report::SpeechDays => "sx",
            Report::SpeechMonth => "sm",
            Report::InvitesToday => "id",
            Report::InviteDays => "ix",
            Report::InvitesAll => "ia",
            Report::MembersToday => "md",
            Report::MemberDays => "mx",
        }
    }
    pub fn parse(key: &str) -> Result<Self> {
        match Report::ALL.into_iter().find(|r| r.key() == key) {
            Some(report) => Ok(report),
            None => bail!("未知的統計項目。"),
        }
    }
    /// The report's name: (繁, 简, English).
    pub fn names(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Report::SpeechToday => ("今日發言排名", "今日发言排名", "Today's top talkers"),
            Report::SpeechWeek => ("7日發言排名", "7日发言排名", "7-day top talkers"),
            Report::SpeechDays => ("7日發言統計", "7日发言统计", "Messages, last 7 days"),
            Report::SpeechMonth => ("月發言排名", "月发言排名", "This month's top talkers"),
            Report::InvitesToday => ("今日邀請排名", "今日邀请排名", "Today's top inviters"),
            Report::InviteDays => ("7日邀請統計", "7日邀请统计", "Invites, last 7 days"),
            Report::InvitesAll => (
                "邀請排名（累計）",
                "邀请排名（累计）",
                "Top inviters (total)",
            ),
            Report::MembersToday => (
                "今日進退群資料",
                "今日进退群资料",
                "Today's joins and leaves",
            ),
            Report::MemberDays => (
                "7日進退群統計",
                "7日进退群统计",
                "Joins and leaves, last 7 days",
            ),
        }
    }
}

/// Midnight `days` days before the day of `at`, in `zone`.
pub fn day_start(zone: chrono_tz::Tz, at: i64, days: i64) -> i64 {
    let date = zone
        .timestamp_opt(at, 0)
        .single()
        .map(|d| d.date_naive())
        .unwrap_or_default()
        - chrono::Days::new(days.max(0) as u64);
    date.and_hms_opt(0, 0, 0)
        .and_then(|d| zone.from_local_datetime(&d).earliest())
        .map_or(at - days * 86_400, |d| d.timestamp())
}
/// Midnight on the first of the month of `at`, in `zone`.
pub fn month_start(zone: chrono_tz::Tz, at: i64) -> i64 {
    let today = zone
        .timestamp_opt(at, 0)
        .single()
        .map(|d| d.date_naive())
        .unwrap_or_default();
    day_start(zone, at, i64::from(today.day()) - 1)
}
/// The last seven days, oldest first: (midnight, next midnight, "MM-DD").
pub fn week(zone: chrono_tz::Tz, at: i64) -> Vec<(i64, i64, String)> {
    (0..7)
        .rev()
        .map(|back| {
            let start = day_start(zone, at, back);
            let end = if back == 0 {
                at + 1
            } else {
                day_start(zone, at, back - 1)
            };
            let label = zone
                .timestamp_opt(start, 0)
                .single()
                .map(|d| d.format("%m-%d").to_string())
                .unwrap_or_default();
            (start, end, label)
        })
        .collect()
}

/// The ids left out of every count: the platform's service accounts, this bot
/// and other bots (as far as the bot has seen them).
fn excluded(bot: i64) -> String {
    let mut ids: Vec<String> = SERVICE_ACCOUNTS.iter().map(i64::to_string).collect();
    ids.push(bot.to_string());
    ids.join(",")
}
/// Messages per member between `from` and `to`, most first.
pub async fn speech_rank(
    db: &Database,
    scope: &Scope,
    bot: i64,
    (from, to): (i64, i64),
    limit: i64,
) -> Result<Vec<(i64, i64)>> {
    Ok(sqlx::query_as(&db.sql(&format!(
        "SELECT h.user_id,COUNT(*) AS n FROM message_history h WHERE h.tenant=? AND h.chat_id=? AND h.sent_at>=? AND h.sent_at<? AND h.user_id NOT IN ({}) AND NOT EXISTS (SELECT 1 FROM users u WHERE u.tenant=h.tenant AND u.user_id=h.user_id AND u.body LIKE '%\"is_bot\":true%') GROUP BY h.user_id ORDER BY n DESC,h.user_id LIMIT ?",
        excluded(bot)
    )))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(from)
    .bind(to)
    .bind(limit)
    .fetch_all(&db.pool)
    .await?)
}
/// Messages in the group between `from` and `to` (members only, as ranked).
pub async fn messages(
    db: &Database,
    scope: &Scope,
    bot: i64,
    (from, to): (i64, i64),
) -> Result<i64> {
    Ok(sqlx::query_scalar(&db.sql(&format!(
        "SELECT COUNT(*) FROM message_history h WHERE h.tenant=? AND h.chat_id=? AND h.sent_at>=? AND h.sent_at<? AND h.user_id NOT IN ({}) AND NOT EXISTS (SELECT 1 FROM users u WHERE u.tenant=h.tenant AND u.user_id=h.user_id AND u.body LIKE '%\"is_bot\":true%')",
        excluded(bot)
    )))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(from)
    .bind(to)
    .fetch_one(&db.pool)
    .await?)
}
/// One member's messages between `from` and `to`.
pub async fn member_messages(
    db: &Database,
    scope: &Scope,
    user: i64,
    (from, to): (i64, i64),
) -> Result<i64> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT COUNT(*) FROM message_history WHERE tenant=? AND chat_id=? AND user_id=? AND sent_at>=? AND sent_at<?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(from)
    .bind(to)
    .fetch_one(&db.pool)
    .await?)
}
/// Counted invites per inviter between `from` and `to`, most first.
pub async fn invite_rank(
    db: &Database,
    scope: &Scope,
    (from, to): (i64, i64),
    limit: i64,
) -> Result<Vec<(i64, i64)>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT inviter,COUNT(*) AS n FROM member_events WHERE tenant=? AND chat_id=? AND kind='join' AND counted=1 AND at>=? AND at<? GROUP BY inviter ORDER BY n DESC,inviter LIMIT ?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(from)
    .bind(to)
    .bind(limit)
    .fetch_all(&db.pool)
    .await?)
}
/// Joins, leaves and counted invites between `from` and `to`.
pub async fn movement(
    db: &Database,
    scope: &Scope,
    (from, to): (i64, i64),
) -> Result<(i64, i64, i64)> {
    let count = |kind: &'static str, counted: bool| {
        let sql = db.sql(&format!(
            "SELECT COUNT(*) FROM member_events WHERE tenant=? AND chat_id=? AND kind='{kind}' AND at>=? AND at<?{}",
            if counted { " AND counted=1" } else { "" }
        ));
        async move {
            sqlx::query_scalar::<_, i64>(&sql)
                .bind(&scope.tenant)
                .bind(scope.chat)
                .bind(from)
                .bind(to)
                .fetch_one(&db.pool)
                .await
        }
    };
    Ok((
        count("join", false).await?,
        count("leave", false).await?,
        count("join", true).await?,
    ))
}
/// Joins and leaves between `from` and `to`, newest first: (member, "join" or
/// "leave", when).
pub async fn movements(
    db: &Database,
    scope: &Scope,
    (from, to): (i64, i64),
    limit: i64,
) -> Result<Vec<(i64, String, i64)>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT user_id,kind,at FROM member_events WHERE tenant=? AND chat_id=? AND at>=? AND at<? ORDER BY at DESC,user_id LIMIT ?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(from)
    .bind(to)
    .bind(limit)
    .fetch_all(&db.pool)
    .await?)
}
/// Display names for members (their id when the bot has not seen them).
pub async fn names(db: &Database, tenant: &str, users: &[i64]) -> Result<Vec<String>> {
    let mut out = Vec::with_capacity(users.len());
    for user in users {
        let body: Option<String> =
            sqlx::query_scalar(&db.sql("SELECT body FROM users WHERE tenant=? AND user_id=?"))
                .bind(tenant)
                .bind(user)
                .fetch_optional(&db.pool)
                .await?;
        out.push(invites::display_name(body.as_deref(), *user));
    }
    Ok(out)
}

/// One member in a ranking: who, their name, their count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Ranked {
    pub user: i64,
    pub name: String,
    pub count: i64,
}
/// One day of a seven-day report ("MM-DD" in the group's time zone, from its
/// midnight): messages or counted invites (`count`), joins and leaves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Day {
    pub label: String,
    pub from: i64,
    pub count: i64,
    pub joined: i64,
    pub left: i64,
}
/// One join or leave: who, their name, `join` or `leave`, when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Moved {
    pub user: i64,
    pub name: String,
    pub kind: String,
    pub at: i64,
}
/// A report's figures (網頁後台統計報表, 10-21), which the bot's text
/// (`Engine::stats_report`) and the web page's table both show: the period
/// (from `from` to `to`, in `timezone`; `from` 0 for all time), the ranking,
/// the days, and the totals (`total`: messages or invites; `joined`, `left`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ReportData {
    pub key: String,
    pub timezone: String,
    pub from: i64,
    pub to: i64,
    pub ranking: Vec<Ranked>,
    pub days: Vec<Day>,
    pub total: i64,
    pub joined: i64,
    pub left: i64,
    pub moves: Vec<Moved>,
}
/// Joins and leaves the report lists at most.
pub const MOVES_SHOWN: i64 = 50;
/// `report` for the group at `at`, counted in its 統計設定 time zone.
pub async fn report_data(
    db: &Database,
    scope: &Scope,
    bot: i64,
    report: Report,
    at: i64,
) -> Result<ReportData> {
    let settings: Settings = db.settings(scope, "stats").await?;
    let zone = settings.zone();
    let today = day_start(zone, at, 0);
    let now = at + 1;
    let mut data = ReportData {
        key: report.key().to_owned(),
        timezone: settings.timezone.clone(),
        to: at,
        ..ReportData::default()
    };
    let ranked = |rows: Vec<(i64, i64)>, names: Vec<String>| {
        rows.into_iter()
            .zip(names)
            .map(|((user, count), name)| Ranked { user, name, count })
            .collect::<Vec<_>>()
    };
    match report {
        Report::SpeechToday | Report::SpeechWeek | Report::SpeechMonth => {
            data.from = match report {
                Report::SpeechToday => today,
                Report::SpeechWeek => day_start(zone, at, 6),
                _ => month_start(zone, at),
            };
            let rows = speech_rank(db, scope, bot, (data.from, now), RANK_SIZE).await?;
            let users: Vec<i64> = rows.iter().map(|(u, _)| *u).collect();
            let names = names(db, &scope.tenant, &users).await?;
            data.ranking = ranked(rows, names);
            data.total = messages(db, scope, bot, (data.from, now)).await?;
        }
        Report::InvitesToday | Report::InvitesAll => {
            data.from = if report == Report::InvitesToday {
                today
            } else {
                0
            };
            let rows = invite_rank(db, scope, (data.from, now), RANK_SIZE).await?;
            let users: Vec<i64> = rows.iter().map(|(u, _)| *u).collect();
            let names = names(db, &scope.tenant, &users).await?;
            data.total = rows.iter().map(|(_, n)| n).sum();
            data.ranking = ranked(rows, names);
        }
        Report::SpeechDays | Report::InviteDays | Report::MemberDays => {
            for (from, to, label) in week(zone, at) {
                let range = (from, to.min(now));
                let mut day = Day {
                    label,
                    from,
                    count: 0,
                    joined: 0,
                    left: 0,
                };
                if report == Report::SpeechDays {
                    day.count = messages(db, scope, bot, range).await?;
                } else {
                    let (joined, left, invited) = movement(db, scope, range).await?;
                    day.count = invited;
                    day.joined = joined;
                    day.left = left;
                }
                data.total += day.count;
                data.joined += day.joined;
                data.left += day.left;
                data.days.push(day);
            }
            data.from = data.days.first().map_or(today, |d| d.from);
        }
        Report::MembersToday => {
            data.from = today;
            let (joined, left, _) = movement(db, scope, (today, now)).await?;
            data.joined = joined;
            data.left = left;
            let rows = movements(db, scope, (today, now), MOVES_SHOWN).await?;
            let users: Vec<i64> = rows.iter().map(|(u, _, _)| *u).collect();
            let names = names(db, &scope.tenant, &users).await?;
            data.moves = rows
                .into_iter()
                .zip(names)
                .map(|((user, kind, at), name)| Moved {
                    user,
                    name,
                    kind,
                    at,
                })
                .collect();
        }
    }
    Ok(data)
}
