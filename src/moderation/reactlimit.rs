//! 表情回應上限 (10-04, the user: 「如果有一個賬號，它今天按了超過20次以上的
//! 表情符號、禁言、加警告，一樣做成統一可選項，有開關的模式」): a member's
//! reactions to messages are counted by the day, in this group, and each one
//! past the group's daily limit is punished as the group chose: a warning
//! first, a mute, a kick or a ban, the automatic rules' penalties without
//! 僅刪除 (a reaction is no message of the member's to remove). Part of
//! anti-spam, on its page.
//!
//! Counted from when the group switches it on (the user: 「既往不咎」):
//! nothing is counted while it is off, and the platform tells of no reaction
//! made before this bot asked for them. Administrators, the owner's
//! whitelist, bots and anonymous reactions are neither counted nor punished.
//! A reaction put on counts one, whether the first, one more, or another in
//! the place of the last; taking one back counts nothing. The day is the
//! host's (`lang::default_timezone`), as 色情檢測's daily counts.
//!
//! A mute does not stop reactions (the platform lets a muted member go on
//! reacting; only a kick or a ban ends it). Someone muted already is
//! therefore not muted or warned again for each further reaction, which
//! would only have the bot fill the group with notices (`reacted`,
//! `automatic::prepare`); the count goes on.
use super::{
    automatic, nsfw,
    rules::{CleanupSettings, Penalty, Reason},
    warnings::{self, Outcome},
};
use crate::{
    bot::{
        engine::Engine,
        lang,
        permission::{self, Permission},
    },
    content::delivery::{AfterSend, MAX_DELETE_DELAY},
    db::Database,
    model::{Effect, Scope, User},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The settings module, and the rule's name on a warning and on the
/// moderation log.
pub const MODULE: &str = "reactlimit";
/// Days a member's daily counts are kept.
pub const KEEP_DAYS: i64 = 31;
/// The most a group may allow in a day.
pub const MAX_DAILY_LIMIT: i64 = 1000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// Reactions a member may put on in a day; each one more is punished.
    pub daily_limit: i64,
    /// `Warn`, `Mute`, `Kick` or `Ban`; never `Delete`.
    pub penalty: Penalty,
    pub mute_seconds: i64,
    pub warn_limit: i64,
    pub warn_action: Penalty,
    /// Seconds before the group's notice is deleted; 0 keeps it.
    pub notice_after: i64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            daily_limit: 20,
            penalty: Penalty::Warn,
            mute_seconds: 3600,
            warn_limit: 3,
            warn_action: Penalty::Mute,
            notice_after: 30,
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=MAX_DAILY_LIMIT).contains(&self.daily_limit),
            "每日上限必須介於 1 與 1000 之間。"
        );
        ensure!(
            self.penalty != Penalty::Delete,
            "表情回應沒有訊息可以刪除，請選警告、禁言、踢出或封禁。"
        );
        ensure!(
            matches!(
                self.warn_action,
                Penalty::Mute | Penalty::Kick | Penalty::Ban
            ),
            "無效的選項。"
        );
        ensure!((1..=20).contains(&self.warn_limit), "數字超出範圍。");
        ensure!(
            (60..=365 * 86400).contains(&self.mute_seconds),
            "禁言時間必須介於六十秒與三百六十五天之間。"
        );
        Ok(())
    }
    /// Whether the heaviest thing this policy does to a member is a mute: a
    /// mute itself, or warnings that end in one (anything but a kick or a
    /// ban at the limit).
    pub fn ends_in_mute(&self) -> bool {
        match self.penalty {
            Penalty::Mute => true,
            Penalty::Warn => !matches!(self.warn_action, Penalty::Kick | Penalty::Ban),
            _ => false,
        }
    }
}

/// One change of a member's reactions to a message, as the platform tells it.
#[derive(Clone, Debug)]
pub struct Reaction {
    pub chat: i64,
    /// Only a supergroup can mute.
    pub supergroup: bool,
    /// The message reacted to.
    pub message: i64,
    pub user: User,
    pub date: i64,
    /// Reactions put on that were not there before.
    pub added: i64,
}
impl Reaction {
    /// `event` (the body of a `message_reaction` update) when it is a
    /// member's in a group: a channel's, a private chat's, an anonymous
    /// administrator's (told by `actor_chat`, with no user) and a bot's are
    /// none.
    pub fn parse(event: &Value) -> Option<Self> {
        let chat = event["chat"]["id"].as_i64().filter(|id| *id < 0)?;
        let supergroup = match event["chat"]["type"].as_str()? {
            "supergroup" => true,
            "group" => false,
            _ => return None,
        };
        let user: User = serde_json::from_value(event.get("user")?.clone()).ok()?;
        if user.id <= 0 || user.is_bot {
            return None;
        }
        let list = |key: &str| event[key].as_array().cloned().unwrap_or_default();
        let (old, new) = (list("old_reaction"), list("new_reaction"));
        Some(Self {
            chat,
            supergroup,
            message: event["message_id"].as_i64().filter(|id| *id > 0)?,
            user,
            date: event["date"].as_i64().filter(|date| *date > 0)?,
            added: new.iter().filter(|kind| !old.contains(kind)).count() as i64,
        })
    }
}

/// Add `added` to the member's count of `day` (`nsfw::day_key`) and return
/// it, with whether this is the member's first count of that day here. An
/// update is counted once: one handled again (a retry) adds nothing.
pub async fn count(
    db: &Database,
    scope: &Scope,
    user: i64,
    day: i64,
    added: i64,
    update: i64,
    at: i64,
) -> Result<(i64, bool)> {
    let mut tx = db.pool.begin().await?;
    let fresh = sqlx::query(&db.sql(
        "INSERT OR IGNORE INTO emoji_reaction_counts (tenant,chat_id,user_id,day,reactions,last_update,updated_at) VALUES (?,?,?,?,0,-1,?)",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(day)
    .bind(at)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    sqlx::query(&db.sql(
        "UPDATE emoji_reaction_counts SET reactions=reactions+?,last_update=?,updated_at=? WHERE tenant=? AND chat_id=? AND user_id=? AND day=? AND last_update<?",
    ))
    .bind(added)
    .bind(update)
    .bind(at)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(day)
    .bind(update)
    .execute(&mut *tx)
    .await?;
    let total: i64 = sqlx::query_scalar(&db.sql(
        "SELECT reactions FROM emoji_reaction_counts WHERE tenant=? AND chat_id=? AND user_id=? AND day=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(day)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((total, fresh))
}
/// The group's counts on the day of `at`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Today {
    /// Members counted.
    pub members: i64,
    /// The most one of them put on.
    pub most: i64,
    /// Members past `limit`.
    pub over: i64,
}
/// Today's counts in this group, for its page.
pub async fn today(db: &Database, scope: &Scope, limit: i64, at: i64) -> Result<Today> {
    let (members, most, over): (i64, i64, i64) = sqlx::query_as(&db.sql(
        "SELECT COUNT(*),CAST(COALESCE(MAX(reactions),0) AS BIGINT),CAST(COALESCE(SUM(CASE WHEN reactions>? THEN 1 ELSE 0 END),0) AS BIGINT) FROM emoji_reaction_counts WHERE tenant=? AND chat_id=? AND day=?",
    ))
    .bind(limit)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(nsfw::day_key(at))
    .fetch_one(&db.pool)
    .await?;
    Ok(Today {
        members,
        most,
        over,
    })
}
/// Clear the daily counts older than [`KEEP_DAYS`]; how many went.
pub async fn prune(db: &Database, tenant: &str, at: i64) -> Result<u64> {
    Ok(
        sqlx::query(&db.sql("DELETE FROM emoji_reaction_counts WHERE tenant=? AND day<?"))
            .bind(tenant)
            .bind(nsfw::day_key(at - KEEP_DAYS * 86400))
            .execute(&db.pool)
            .await?
            .rows_affected(),
    )
}

/// What the member did, as the notices say it.
fn over(language: &str, limit: i64) -> String {
    lang::choose(
        language,
        &format!("今日表情回應超過 {limit} 次"),
        &format!("今日表情回应超过 {limit} 次"),
        &format!("reacted more than {limit} times today"),
    )
    .to_owned()
}
/// How a notice says what `penalty` did.
fn outcome(penalty: &Penalty, seconds: i64) -> Outcome {
    match penalty {
        Penalty::Kick => Outcome::Kick,
        Penalty::Ban => Outcome::KickBan,
        _ => Outcome::Mute(seconds),
    }
}

/// A `message_reaction` update: count what the member put on and, past the
/// group's daily limit, punish it. Nothing while the group has the rule off.
pub async fn reacted(engine: &Engine, event: &Value, update: i64, at: i64) -> Result<Vec<Effect>> {
    let Some(reaction) = Reaction::parse(event) else {
        return Ok(vec![]);
    };
    if reaction.added == 0 {
        return Ok(vec![]);
    }
    let scope = engine.scope(reaction.chat);
    let (settings, revision): (Settings, i64) = engine.db.settings_snapshot(&scope, MODULE).await?;
    if !settings.enabled {
        return Ok(vec![]);
    }
    // The administrators are left alone, uncounted, and the group's 白名單
    // where the group has it pass this rule by (10-10; always before).
    let cleanup: CleanupSettings = engine.db.settings(&scope, "cleanup").await?;
    if cleanup.whitelist.contains(&reaction.user.id)
        && cleanup.exempts(crate::bot::standing::Rule::Reactions)
    {
        return Ok(vec![]);
    }
    let member = engine
        .cached_member(reaction.chat, reaction.user.id, at)
        .await?;
    if permission::allowed(&member, Permission::Manage) {
        return Ok(vec![]);
    }
    let (total, fresh) = count(
        &engine.db,
        &scope,
        reaction.user.id,
        nsfw::day_key(reaction.date),
        reaction.added,
        update,
        at,
    )
    .await?;
    // Someone who only reacts was never seen posting: on record once a day,
    // so that the counts and the moderation log can name them.
    if fresh {
        engine.db.save_user(&engine.tenant, &reaction.user).await?;
    }
    if total <= settings.daily_limit {
        return Ok(vec![]);
    }
    // A mute does not stop reactions: the platform lets a muted member go on
    // reacting (bugs.telegram.org/c/14220, c/30993; read there, not tried).
    // Muting again, or warning towards a mute, someone who is muted already
    // changes nothing for them and would have the bot post a notice for
    // every reaction: nothing more is done, and the count goes on. A kick or
    // a ban, which does stop them, is made all the same.
    if muted(&member, at) && settings.ends_in_mute() {
        return Ok(vec![]);
    }
    punish(engine, &scope, &reaction, update, &settings, revision, at).await
}
/// Whether the platform's `member` record says they cannot post now: muted,
/// by this rule or otherwise.
pub fn muted(member: &Value, at: i64) -> bool {
    member["status"] == "restricted"
        && member["can_send_messages"] == false
        && member["until_date"]
            .as_i64()
            .is_none_or(|until| until == 0 || until > at)
}

/// The penalty for one reaction past the limit, and the group's notice of it
/// (after the penalty, so that one not made says nothing).
async fn punish(
    engine: &Engine,
    scope: &Scope,
    reaction: &Reaction,
    update: i64,
    settings: &Settings,
    revision: i64,
    at: i64,
) -> Result<Vec<Effect>> {
    let user = &reaction.user;
    let who = warnings::mention(user);
    let language = lang::default_language();
    let why = over(&language, settings.daily_limit);
    // 保護名單 (10-26): the bot's owners and its 授權名單 are never banned,
    // removed or muted; there is no message of theirs to remove, so a
    // warning is all there is (counted as anyone's), and a penalty nothing.
    let shielded = engine.protects(user.id).await?;
    if shielded && settings.penalty != Penalty::Warn {
        return Ok(vec![]);
    }
    // A basic group cannot mute (as the other rules, 09-29).
    let cannot =
        |penalty: &Penalty| shielded || (*penalty == Penalty::Mute && !reaction.supergroup);
    let act = |penalty: &Penalty, configured: Option<Penalty>| {
        automatic::member_effects(
            reaction.chat,
            user.id,
            reaction.message,
            reaction.date,
            at,
            MODULE,
            revision,
            penalty,
            settings.mute_seconds,
            configured,
        )
    };
    let (mut out, mut notice) = if settings.penalty == Penalty::Warn {
        let limit = settings.warn_limit.clamp(1, 20);
        // Counted once per update, under a number no message has: the same
        // message may be reacted to past the limit more than once.
        let count = warnings::increment(engine, scope, user.id, -update, 0, MODULE, at).await?;
        let applied = match settings.warn_action {
            Penalty::Kick | Penalty::Ban => settings.warn_action.clone(),
            _ => Penalty::Mute,
        };
        let (out, reached) = if count < limit {
            (vec![], None)
        } else if cannot(&applied) {
            // The warning is all there is there; the count starts over.
            warnings::reset(engine, scope, user.id, at).await?;
            (vec![], None)
        } else {
            // The penalty first: the count is cleared only once it is made.
            let out = act(&applied, Some(Penalty::Warn))?;
            warnings::reset(engine, scope, user.id, at).await?;
            (out, Some(outcome(&applied, settings.mute_seconds)))
        };
        let mut notice = warnings::warned(reaction.chat, &who, count, limit, reached);
        warnings::explain(
            &mut notice,
            &Reason {
                text: lang::choose(
                    &language,
                    &format!("原因：{why}。"),
                    &format!("原因：{why}。"),
                    &format!("Reason: {why}."),
                )
                .to_owned(),
                buttons: vec![],
            },
        );
        (out, notice)
    } else {
        if cannot(&settings.penalty) {
            if crate::lograte::due("reaction limit cannot mute", (reaction.chat, 0)) {
                tracing::warn!(
                    chat = reaction.chat,
                    "reaction limit: a basic group cannot mute; nothing done"
                );
            }
            return Ok(vec![]);
        }
        (
            act(&settings.penalty, None)?,
            warnings::punished(
                reaction.chat,
                &language,
                &who,
                &why,
                outcome(&settings.penalty, settings.mute_seconds),
            ),
        )
    };
    if settings.notice_after > 0 {
        AfterSend {
            delete_after: settings.notice_after.min(MAX_DELETE_DELAY),
            ..Default::default()
        }
        .attach(&mut notice)?;
    }
    out.push(notice);
    Ok(out)
}
