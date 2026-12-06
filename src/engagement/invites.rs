//! Invite links (approved 09-26; reference screenshot 01.13.12). A member runs
//! /link for a personal invite link. Someone joining through it counts once
//! for its owner, and only on their first join of this group (anti-cheat);
//! the owner may earn points for it, and 閃退屏蔽 takes both back when the
//! newcomer leaves right away.
use super::points;
use crate::{
    bot::{
        engine::Engine,
        lang::{self, escape_html},
    },
    content::delivery::AfterSend,
    db::Database,
    model::{Effect, Scope, User},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use crate::moderation::sender::SERVICE_ACCOUNTS;

/// 邀請連結 (module `invite`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// Announce each counted invite in the group.
    pub notify: bool,
    /// Days a new personal link stays valid (0: no end).
    pub expire_days: i64,
    /// Members one link can bring in (0: no limit).
    pub member_limit: i64,
}

/// A member's display name from the users table (their id when unknown).
pub fn display_name(body: Option<&str>, user: i64) -> String {
    body.and_then(|b| serde_json::from_str::<Value>(b).ok())
        .map(|v| {
            format!(
                "{} {}",
                v["first_name"].as_str().unwrap_or(""),
                v["last_name"].as_str().unwrap_or("")
            )
            .trim()
            .to_owned()
        })
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| user.to_string())
}
async fn name_of(db: &Database, tenant: &str, user: i64) -> Result<String> {
    let body: Option<String> =
        sqlx::query_scalar(&db.sql("SELECT body FROM users WHERE tenant=? AND user_id=?"))
            .bind(tenant)
            .bind(user)
            .fetch_optional(&db.pool)
            .await?;
    Ok(display_name(body.as_deref(), user))
}

/// The member's personal link: kept while valid, otherwise created by the
/// platform (the bot needs the invite right) and remembered.
pub async fn personal_link(
    engine: &Engine,
    scope: &Scope,
    user: i64,
    settings: &Settings,
    at: i64,
) -> Result<String> {
    let db = &engine.db;
    let existing: Option<(String, i64, i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT link,expires_at,created_at,member_limit FROM invite_links WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    if let Some((link, expires, created, limit)) = existing
        && (expires == 0 || expires > at + 60)
    {
        // A link with a member limit fills up (the platform then stops it):
        // count who has joined through it since it was made.
        let joined: i64 = if limit > 0 {
            sqlx::query_scalar(&db.sql(
                "SELECT COUNT(*) FROM member_events WHERE tenant=? AND chat_id=? AND inviter=? AND kind='join' AND at>=?",
            ))
            .bind(&scope.tenant)
            .bind(scope.chat)
            .bind(user)
            .bind(created)
            .fetch_one(&db.pool)
            .await?
        } else {
            0
        };
        if limit == 0 || joined < limit {
            return Ok(link);
        }
    }
    let expires = if settings.expire_days > 0 {
        at + settings.expire_days * 86_400
    } else {
        0
    };
    let mut body = json!({"chat_id":scope.chat,"name":format!("u{user}")});
    if expires > 0 {
        body["expire_date"] = json!(expires);
    }
    if settings.member_limit > 0 {
        body["member_limit"] = json!(settings.member_limit);
    }
    let created = engine.api.call("createChatInviteLink", body).await?;
    let link = created["invite_link"]
        .as_str()
        .context("邀請連結建立失敗。")?
        .to_owned();
    sqlx::query(&db.sql("INSERT OR IGNORE INTO invite_links (tenant,chat_id,user_id,link,created_at,expires_at,member_limit) VALUES (?,?,?,?,?,?,?)"))
        .bind(&scope.tenant).bind(scope.chat).bind(user).bind(&link).bind(at).bind(expires).bind(settings.member_limit)
        .execute(&db.pool).await?;
    sqlx::query(&db.sql("UPDATE invite_links SET link=?,created_at=?,expires_at=?,member_limit=? WHERE tenant=? AND chat_id=? AND user_id=?"))
        .bind(&link).bind(at).bind(expires).bind(settings.member_limit).bind(&scope.tenant).bind(scope.chat).bind(user)
        .execute(&db.pool).await?;
    Ok(link)
}

/// Members `user` has brought in (counted invites).
pub async fn invited(db: &Database, scope: &Scope, user: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT COUNT(*) FROM member_events WHERE tenant=? AND chat_id=? AND inviter=? AND counted=1 AND kind='join'",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_one(&db.pool)
    .await?)
}
/// Links made and members counted in this group.
pub async fn summary(db: &Database, scope: &Scope) -> Result<(i64, i64)> {
    let links: i64 = sqlx::query_scalar(
        &db.sql("SELECT COUNT(*) FROM invite_links WHERE tenant=? AND chat_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_one(&db.pool)
    .await?;
    let counted: i64 = sqlx::query_scalar(&db.sql(
        "SELECT COUNT(*) FROM member_events WHERE tenant=? AND chat_id=? AND counted=1 AND kind='join'",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_one(&db.pool)
    .await?;
    Ok((links, counted))
}

/// A member joined through `link` (from the platform's join notice): credit
/// its owner once, on the member's first join of this group only.
pub async fn credit(
    engine: &Engine,
    scope: &Scope,
    member: &User,
    link: &str,
    at: i64,
) -> Result<()> {
    let db = &engine.db;
    let settings: Settings = db.settings(scope, "invite").await?;
    if !settings.enabled || link.is_empty() {
        return Ok(());
    }
    let inviter: Option<i64> = sqlx::query_scalar(
        &db.sql("SELECT user_id FROM invite_links WHERE tenant=? AND chat_id=? AND link=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(link)
    .fetch_optional(&db.pool)
    .await?;
    let Some(inviter) = inviter.filter(|i| *i != member.id) else {
        return Ok(());
    };
    let visit: Option<(String, i64)> = sqlx::query_as(&db.sql(
        "SELECT cycle,event_at FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=? AND present=1",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(member.id)
    .fetch_optional(&db.pool)
    .await?;
    let Some((cycle, joined)) = visit else {
        return Ok(());
    };
    // Anti-cheat: an earlier join, or anything posted here before, means this
    // member was here already and rejoining through a link does not count.
    let earlier: i64 = sqlx::query_scalar(&db.sql(
        "SELECT COUNT(*) FROM member_events WHERE tenant=? AND chat_id=? AND user_id=? AND kind='join' AND cycle<>?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(member.id)
    .bind(&cycle)
    .fetch_one(&db.pool)
    .await?;
    let posted: i64 = sqlx::query_scalar(&db.sql(
        "SELECT COUNT(*) FROM message_history WHERE tenant=? AND chat_id=? AND user_id=? AND sent_at<?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(member.id)
    .bind(joined)
    .fetch_one(&db.pool)
    .await?;
    let counted = earlier == 0 && posted == 0;
    let changed = sqlx::query(&db.sql("UPDATE member_events SET inviter=?,counted=? WHERE tenant=? AND chat_id=? AND user_id=? AND cycle=? AND kind='join' AND inviter=0"))
        .bind(inviter).bind(i64::from(counted)).bind(&scope.tenant).bind(scope.chat).bind(member.id).bind(&cycle)
        .execute(&db.pool).await?;
    if changed.rows_affected() == 0 || !counted {
        return Ok(());
    }
    // Points for the invite, within the daily limit (the group's own day).
    let rules: points::Settings = db.settings(scope, "points").await?;
    if rules.enabled && rules.invite_points > 0 {
        let today = points::day_start(&rules.timezone, at);
        let earned: i64 = sqlx::query_scalar(&db.sql(
            "SELECT COUNT(*) FROM point_entries WHERE tenant=? AND chat_id=? AND user_id=? AND reason='invite' AND created_at>=?",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(inviter)
        .bind(today)
        .fetch_one(&db.pool)
        .await?;
        if rules.invite_daily_limit == 0 || earned < rules.invite_daily_limit {
            points::adjust(
                db,
                scope,
                inviter,
                rules.invite_points,
                &format!("invite:{cycle}"),
                "invite",
            )
            .await?;
        }
    }
    if settings.notify {
        let language = lang::default_language();
        let total = invited(db, scope, inviter).await?;
        let inviter_name = name_of(db, &scope.tenant, inviter).await?;
        let member_name = format!("{} {}", member.first_name, member.last_name)
            .trim()
            .to_owned();
        let mut notice = Effect::new(
            "sendMessage",
            json!({
                "chat_id": scope.chat,
                "parse_mode": "HTML",
                "text": format!(
                    "🎉 <a href=\"tg://user?id={inviter}\">{}</a> {} {}（{} {total} {}）",
                    escape_html(&inviter_name),
                    lang::choose(&language, "邀請了", "邀请了", "invited"),
                    escape_html(&member_name),
                    lang::choose(&language, "累計", "累计", "total"),
                    lang::choose(&language, "人", "人", ""),
                ),
            }),
        );
        AfterSend {
            delete_after: 120,
            ..Default::default()
        }
        .attach(&mut notice)?;
        db.enqueue(
            &format!("{}:invited:{}:{cycle}", scope.tenant, scope.chat),
            scope,
            "telegram",
            &serde_json::to_value(notice)?,
            at,
        )
        .await?;
    }
    Ok(())
}

/// 閃退屏蔽 caught a quick leave: the invite of that visit stops counting and
/// its points go back (as much as the inviter still has).
pub async fn revoke(db: &Database, scope: &Scope, member: i64, cycle: &str) -> Result<()> {
    let inviter: Option<i64> = sqlx::query_scalar(&db.sql(
        "SELECT inviter FROM member_events WHERE tenant=? AND chat_id=? AND user_id=? AND cycle=? AND kind='join' AND counted=1",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(member)
    .bind(cycle)
    .fetch_optional(&db.pool)
    .await?;
    let Some(inviter) = inviter else {
        return Ok(());
    };
    sqlx::query(&db.sql("UPDATE member_events SET counted=0 WHERE tenant=? AND chat_id=? AND user_id=? AND cycle=? AND kind='join'"))
        .bind(&scope.tenant).bind(scope.chat).bind(member).bind(cycle)
        .execute(&db.pool).await?;
    let given: Option<i64> =
        sqlx::query_scalar(&db.sql("SELECT delta FROM point_entries WHERE id=?"))
            .bind(format!(
                "{}:{}:{inviter}:invite:{cycle}",
                scope.tenant, scope.chat
            ))
            .fetch_optional(&db.pool)
            .await?;
    let take = given
        .unwrap_or(0)
        .min(points::balance(db, scope, inviter).await?);
    if take > 0 {
        points::adjust(
            db,
            scope,
            inviter,
            -take,
            &format!("invite-revoke:{cycle}"),
            "invite_revoke",
        )
        .await?;
    }
    Ok(())
}

/// Invites per member as CSV (inviter id, name, username, members brought in).
pub async fn export(db: &Database, scope: &Scope) -> Result<String> {
    let rows: Vec<(i64, i64, Option<String>)> = sqlx::query_as(&db.sql(
        "SELECT e.inviter,COUNT(*) AS invites,MAX(u.body) FROM member_events e LEFT JOIN users u ON u.tenant=e.tenant AND u.user_id=e.inviter WHERE e.tenant=? AND e.chat_id=? AND e.kind='join' AND e.counted=1 GROUP BY e.inviter ORDER BY invites DESC,e.inviter",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_all(&db.pool)
    .await?;
    let mut csv = String::from("inviter_id,name,username,invites\n");
    for (inviter, invites, body) in rows {
        let username = body
            .as_deref()
            .and_then(|b| serde_json::from_str::<Value>(b).ok())
            .and_then(|v| v["username"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let name = display_name(body.as_deref(), inviter).replace(['"', '\n', '\r'], " ");
        // A name that a spreadsheet would read as a formula stays text.
        let name = if name.starts_with(['=', '+', '-', '@']) {
            format!("'{name}")
        } else {
            name
        };
        csv.push_str(&format!("{inviter},\"{name}\",{username},{invites}\n"));
    }
    Ok(csv)
}
/// 清空資料: invites stop counting (the joins stay for the statistics).
pub async fn clear(db: &Database, scope: &Scope) -> Result<()> {
    sqlx::query(&db.sql("UPDATE member_events SET inviter=0,counted=0 WHERE tenant=? AND chat_id=? AND kind='join' AND inviter<>0"))
        .bind(&scope.tenant).bind(scope.chat)
        .execute(&db.pool).await?;
    Ok(())
}
/// 重置連結: forget every personal link; returns them for revoking.
pub async fn reset(db: &Database, scope: &Scope) -> Result<Vec<String>> {
    let links: Vec<String> =
        sqlx::query_scalar(&db.sql("SELECT link FROM invite_links WHERE tenant=? AND chat_id=?"))
            .bind(&scope.tenant)
            .bind(scope.chat)
            .fetch_all(&db.pool)
            .await?;
    sqlx::query(&db.sql("DELETE FROM invite_links WHERE tenant=? AND chat_id=?"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .execute(&db.pool)
        .await?;
    Ok(links)
}

/// One member on the 邀請連結名單 (網頁後台, 10-21): their personal link (if
/// they still have one), when it was made and ends (0: never), how many it
/// may bring in (0: no limit), and the members they have brought in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Inviter {
    pub user: i64,
    pub name: String,
    pub username: String,
    pub link: Option<String>,
    pub created: i64,
    pub expires: i64,
    pub member_limit: i64,
    pub invites: i64,
}
/// Everyone with a personal link or a counted invite in the group, most
/// invites first; with `query`, those whose number, name or @username holds
/// it (either script, any case). The page from `offset`, and how many there
/// are.
pub async fn inviters(
    db: &Database,
    scope: &Scope,
    query: &str,
    offset: usize,
    limit: usize,
) -> Result<(Vec<Inviter>, usize)> {
    let links: Vec<(i64, String, i64, i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT user_id,link,created_at,expires_at,member_limit FROM invite_links WHERE tenant=? AND chat_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_all(&db.pool)
    .await?;
    let counts: Vec<(i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT inviter,COUNT(*) FROM member_events WHERE tenant=? AND chat_id=? AND kind='join' AND counted=1 AND inviter<>0 GROUP BY inviter",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_all(&db.pool)
    .await?;
    let bodies: std::collections::HashMap<i64, String> = sqlx::query_as::<_, (i64, String)>(&db.sql(
        "SELECT user_id,body FROM users WHERE tenant=? AND user_id IN (SELECT user_id FROM invite_links WHERE tenant=? AND chat_id=? UNION SELECT inviter FROM member_events WHERE tenant=? AND chat_id=? AND kind='join' AND counted=1)",
    ))
    .bind(&scope.tenant)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_all(&db.pool)
    .await?
    .into_iter()
    .collect();
    let fresh = |user: i64| {
        let body = bodies.get(&user).map(String::as_str);
        Inviter {
            user,
            name: display_name(body, user),
            username: body
                .and_then(|b| serde_json::from_str::<Value>(b).ok())
                .and_then(|v| v["username"].as_str().map(str::to_owned))
                .unwrap_or_default(),
            link: None,
            created: 0,
            expires: 0,
            member_limit: 0,
            invites: 0,
        }
    };
    let mut people: std::collections::BTreeMap<i64, Inviter> = std::collections::BTreeMap::new();
    for (user, link, created, expires, member_limit) in links {
        let person = people.entry(user).or_insert_with(|| fresh(user));
        person.link = Some(link);
        person.created = created;
        person.expires = expires;
        person.member_limit = member_limit;
    }
    for (user, invites) in counts {
        people.entry(user).or_insert_with(|| fresh(user)).invites = invites;
    }
    let query = query.trim();
    let fold = |s: &str| lang::fold(s).to_lowercase();
    let wanted = fold(query.trim_start_matches('@'));
    let mut found: Vec<Inviter> = people
        .into_values()
        .filter(|p| {
            query.is_empty()
                || p.user.to_string().contains(query)
                || fold(&p.name).contains(&wanted)
                || (!p.username.is_empty() && fold(&p.username).contains(&wanted))
        })
        .collect();
    found.sort_by(|a, b| b.invites.cmp(&a.invites).then(a.user.cmp(&b.user)));
    let total = found.len();
    Ok((found.into_iter().skip(offset).take(limit).collect(), total))
}
