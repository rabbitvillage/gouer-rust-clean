//! Manual moderation retains the requesting actor and rechecks live authority before sending.
//! A command aimed at a channel identity, by reply or by a channel's id, does
//! nothing and says nothing (09-28 使用者逐項核對). Since 09-28 a member of the
//! group's moderator list may ban and unmute by reply word, checked against
//! the list instead of administrator rights (see `moderators`), and every
//! action goes on the moderation log once sent (see `modlog`).
use super::{
    moderators::{self, Authority},
    modlog::Entry,
    sender::{self, Sender},
};
use crate::{
    bot::{
        command_error::InputError,
        engine::Engine,
        lang,
        permission::{self, Permission},
    },
    content::delivery::AfterSend,
    db::Job,
    model::{Effect, Message, Update},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Clone, Serialize, Deserialize)]
struct Guard {
    actor: i64,
    action: String,
    expires_at: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    request: String,
    /// Asked by a member of the moderator list (09-28): the list, not
    /// administrator rights, is checked again before sending.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    listed: bool,
}

/// Original command units: bare numbers/minutes, hours, days and weeks.
/// Reject invalid durations instead of silently turning a timed ban permanent.
pub fn duration_seconds(input: &str) -> Result<i64> {
    let (digits, multiplier) = match input.as_bytes().last() {
        Some(b'm' | b'M') => (&input[..input.len() - 1], 60),
        Some(b'h' | b'H') => (&input[..input.len() - 1], 3600),
        Some(b'd' | b'D') => (&input[..input.len() - 1], 86400),
        Some(b'w' | b'W') => (&input[..input.len() - 1], 604800),
        _ => (input, 60),
    };
    ensure!(
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()),
        "時間請用分鐘數，或數字加 m（分鐘）、h（小時）、d（日）、w（週）。"
    );
    let seconds = digits
        .parse::<i64>()?
        .checked_mul(multiplier)
        .context("時間超出範圍。")?;
    ensure!(
        (60..=365 * 86400).contains(&seconds),
        "時間須介於一分鐘與三百六十五日之間。"
    );
    Ok(seconds)
}
/// A moderation command (/mute, /unmute, /ban, /unban, /kick), for whoever
/// may operate the bot (`bot::standing`: its owners and the people they
/// authorized), with the bot's rights. A refusal to an administrator or to someone listed (the
/// owner's authorization or the bot's right missing, a target that
/// cannot be acted on, a basic group asked to mute) is said in a short
/// notice that deletes itself, never left unanswered (09-29 R52: the 09-24
/// 「/mute 没反应」), as reply words do; anyone else gets nothing, as
/// before. Mistakes in the command keep their own hint, and a platform or
/// database failure is retried as before.
pub async fn command(
    engine: &Engine,
    update: &Update,
    message: &Message,
    at: i64,
    command: &str,
    args: std::str::SplitWhitespace<'_>,
) -> Result<Vec<Effect>> {
    match command_by(engine, update, message, at, command, args, None).await {
        Ok(effects) => Ok(effects),
        Err(error) => refusal(engine, message, at, error).await,
    }
}
/// Why a moderation command was refused, said to an administrator or to
/// whoever may operate the bot in a short notice that deletes itself (see
/// `command`; `/入群` says its refusals the same way). A mistake in the
/// command, or a refusal to anyone else, is `error` again.
pub(crate) async fn refusal(
    engine: &Engine,
    message: &Message,
    at: i64,
    error: anyhow::Error,
) -> Result<Vec<Effect>> {
    if error.downcast_ref::<InputError>().is_some() {
        return Err(error);
    }
    let actor = message.from.as_ref().map_or(0, |u| u.id);
    // Told: an administrator, or whoever may operate the bot (1.1).
    if !message.chat.is_group()
        || !(engine.sender_is_admin(message.chat.id, actor, at).await?
            || engine.authorized(message.chat.id, actor, at).await?)
    {
        return Err(error);
    }
    let (language, _) = engine.db.preferences(&engine.tenant, actor).await?;
    // A message meant for people is in Chinese (platform and database
    // errors are in English, see `editor::error_text`).
    let Some(text) = crate::bot::editor::error_text(&error, &language) else {
        return Err(error);
    };
    let mut hint = Effect::message(message.chat.id, text);
    AfterSend {
        delete_after: REFUSAL_SECONDS,
        ..Default::default()
    }
    .attach(&mut hint)?;
    Ok(vec![hint])
}
/// How long a refused command's explanation stays in the group.
pub const REFUSAL_SECONDS: i64 = 15;
/// A duration as the command gave it, spelt out when it counts minutes or
/// hours past a larger unit: 「5000 分钟（约 3 天 11 小时）」 (09-29 R52: a
/// number written after a reply is a time, and the notice says how long).
pub fn spelled(language: &str, seconds: i64) -> String {
    #[derive(Clone, Copy, PartialEq)]
    enum Unit {
        Week,
        Day,
        Hour,
        Minute,
    }
    let say = |n: i64, unit: Unit| {
        let (tw, cn, one, many) = match unit {
            Unit::Week => ("週", "周", "week", "weeks"),
            Unit::Day => ("天", "天", "day", "days"),
            Unit::Hour => ("小時", "小时", "hour", "hours"),
            Unit::Minute => ("分鐘", "分钟", "minute", "minutes"),
        };
        format!(
            "{n} {}",
            lang::choose(language, tw, cn, if n == 1 { one } else { many })
        )
    };
    let (count, unit) = if seconds % 604_800 == 0 {
        (seconds / 604_800, Unit::Week)
    } else if seconds % 86_400 == 0 {
        (seconds / 86_400, Unit::Day)
    } else if seconds % 3600 == 0 {
        (seconds / 3600, Unit::Hour)
    } else {
        (seconds / 60, Unit::Minute)
    };
    let mut text = say(count, unit);
    // Roughly, in days and hours, or hours and minutes.
    let (days, hours, minutes) = (
        seconds / 86_400,
        seconds % 86_400 / 3600,
        seconds % 3600 / 60,
    );
    let about = if unit == Unit::Minute && days == 0 && hours > 0 {
        Some(match minutes {
            0 => say(hours, Unit::Hour),
            _ => format!("{} {}", say(hours, Unit::Hour), say(minutes, Unit::Minute)),
        })
    } else if matches!(unit, Unit::Minute | Unit::Hour) && days > 0 {
        Some(match hours {
            0 => say(days, Unit::Day),
            _ => format!("{} {}", say(days, Unit::Day), say(hours, Unit::Hour)),
        })
    } else {
        None
    };
    if let Some(about) = about {
        text.push_str(lang::choose(language, "（約 ", "（约 ", " (about "));
        text.push_str(&about);
        text.push_str(lang::choose(language, "）", "）", ")"));
    }
    text
}
/// What a command did, said in the group once it is carried out (09-29):
/// who, and for how long. 禁N says it too (09-30).
pub(crate) fn confirmation(chat: i64, action: &str, who: &str, seconds: Option<i64>) -> Effect {
    let language = lang::default_language();
    let tr = |a: &str, b: &str, c: &str| lang::choose(&language, a, b, c).to_owned();
    let long = seconds.map(|s| spelled(&language, s)).unwrap_or_default();
    let text = match (action, seconds) {
        ("mute", _) => tr(
            &format!("🔇 已禁言 {{who}} {long}。"),
            &format!("🔇 已禁言 {{who}} {long}。"),
            &format!("🔇 {{who}} muted for {long}."),
        ),
        ("unmute", _) => tr(
            "🔊 已解除 {who} 的禁言。",
            "🔊 已解除 {who} 的禁言。",
            "🔊 {who} may speak again.",
        ),
        ("ban", Some(_)) => tr(
            &format!("⛔ 已封禁 {{who}} {long}。"),
            &format!("⛔ 已封禁 {{who}} {long}。"),
            &format!("⛔ {{who}} banned for {long}."),
        ),
        ("ban", None) => tr("⛔ 已封禁 {who}。", "⛔ 已封禁 {who}。", "⛔ {who} banned."),
        ("unban", _) => tr(
            "✅ 已解除 {who} 的封禁。",
            "✅ 已解除 {who} 的封禁。",
            "✅ {who} is no longer banned.",
        ),
        _ => tr(
            "👢 已踢出 {who}。",
            "👢 已踢出 {who}。",
            "👢 {who} removed.",
        ),
    };
    Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":text.replace("{who}", who),"parse_mode":"HTML"}),
    )
}
/// The member a command names, as a mention: the one replied to, or one
/// seen before by their id (their stored name), else the id alone.
async fn named(engine: &Engine, replied: Option<&Sender>, target: i64) -> Result<String> {
    if let Some(Sender::User(user)) = replied {
        return Ok(super::warnings::mention(user));
    }
    let user = engine
        .db
        .user(&engine.tenant, target)
        .await?
        .unwrap_or(crate::model::User {
            id: target,
            ..Default::default()
        });
    Ok(super::warnings::mention(&user))
}
/// `command`, for a reply word (`reply`, whose authority it rests on) or a
/// command (`None`): the moderation log tells them apart.
pub async fn command_by(
    engine: &Engine,
    update: &Update,
    message: &Message,
    at: i64,
    command: &str,
    mut args: std::str::SplitWhitespace<'_>,
    reply: Option<Authority>,
) -> Result<Vec<Effect>> {
    let actor = message.from.as_ref().context("缺少操作者。")?.id;
    let chat = message.chat.id;
    ensure!(message.chat.is_group(), "請在群組內使用群管指令。");
    // A channel identity, replied to or named by its id (-100…, or
    // Channel_Bot, every channel identity's account): left alone without a
    // word, before any check (the group's people deal with it).
    let replied = message.reply_to_message.as_deref().and_then(sender::of);
    let named_channel = || {
        args.clone()
            .next()
            .and_then(|id| id.parse::<i64>().ok())
            .is_some_and(|id| sender::is_channel_id(id) || id == sender::CHANNEL_BOT)
    };
    if matches!(replied, Some(Sender::Channel)) || (replied.is_none() && named_channel()) {
        return Ok(vec![]);
    }
    let listed = reply == Some(Authority::Listed);
    if !listed {
        engine.require_manage(chat, actor).await?;
        permission::require_bot(
            engine.api.as_ref(),
            chat,
            engine.bot_id,
            Permission::Restrict,
        )
        .await?;
    }
    let target = match &replied {
        Some(Sender::User(user)) => user.id,
        Some(Sender::Anonymous) => bail!("不能對匿名管理員執行此操作。"),
        Some(Sender::Service) => bail!("不能對 Telegram 系統帳號執行此操作。"),
        Some(Sender::Channel) => return Ok(vec![]),
        // By number, the shared accounts are refused as when replied to.
        None => match args
            .next()
            .ok_or(InputError::MissingTarget)?
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or(InputError::Target)?
        {
            sender::ANONYMOUS_ADMIN => bail!("不能對匿名管理員執行此操作。"),
            sender::TELEGRAM => bail!("不能對 Telegram 系統帳號執行此操作。"),
            id => id,
        },
    };
    if listed {
        moderators::authorize(engine, chat, actor, target, true).await?;
    }
    permission::ensure_target(engine.api.as_ref(), chat, actor, target, engine.bot_id).await?;
    let expires_at = message.date.checked_add(300).context("指令日期無效。")?;
    ensure!(
        message.date <= at + 60 && expires_at > at,
        "指令已過期，請重新發送。"
    );
    let action = command.trim_start_matches('/');
    // 保護名單 (10-26): the bot's owners and its 授權名單 are never banned,
    // removed or muted; lifting goes on as for anyone.
    if matches!(action, "mute" | "ban" | "kick") {
        engine.ensure_unprotected(target).await?;
    }
    let mut lasting = None;
    let mut entry = Entry::new(
        actor,
        target,
        action,
        if reply.is_some() { "reply" } else { "command" },
    );
    let mut effects = match action {
        "mute" => {
            ensure!(message.chat.kind == "supergroup", "禁言功能需要超級群組。");
            let seconds =
                duration_seconds(args.next().unwrap_or("1m")).map_err(|_| InputError::Duration)?;
            entry = entry.lasting(seconds);
            lasting = Some(seconds);
            let until = at.checked_add(seconds).context("禁言日期超出範圍。")?;
            vec![Effect::new(
                "restrictChatMember",
                json!({"chat_id":chat,"user_id":target,"permissions":{"can_send_messages":false},"until_date":until,"use_independent_chat_permissions":true}),
            )]
        }
        "unmute" => {
            ensure!(
                message.chat.kind == "supergroup",
                "解除禁言功能需要超級群組。"
            );
            // Replaced by fresh group defaults immediately before the request.
            vec![Effect::new(
                "restrictChatMember",
                json!({"chat_id":chat,"user_id":target,"permissions":{},"use_independent_chat_permissions":true}),
            )]
        }
        "ban" => {
            let mut body = json!({"chat_id":chat,"user_id":target});
            if let Some(duration) = args.next() {
                ensure!(message.chat.kind == "supergroup", "限時封禁需要超級群組。");
                let seconds = duration_seconds(duration).map_err(|_| InputError::Duration)?;
                entry = entry.lasting(seconds);
                lasting = Some(seconds);
                body["until_date"] = json!(at.checked_add(seconds).context("封禁日期超出範圍。")?);
            }
            vec![Effect::new("banChatMember", body)]
        }
        "unban" => vec![Effect::new(
            "unbanChatMember",
            json!({"chat_id":chat,"user_id":target,"only_if_banned":true}),
        )],
        "kick" => vec![
            Effect::new("banChatMember", json!({"chat_id":chat,"user_id":target})),
            Effect::new(
                "unbanChatMember",
                json!({"chat_id":chat,"user_id":target,"only_if_banned":true}),
            ),
        ],
        _ => anyhow::bail!("未知群管指令。"),
    };
    if args.next().is_some() {
        return Err(InputError::ExtraArguments.into());
    }
    for (i, effect) in effects.iter_mut().enumerate() {
        effect.body["_manual_moderation"] = serde_json::to_value(Guard {
            actor,
            action: if action == "kick" && i == 1 {
                "kick_release".into()
            } else {
                action.into()
            },
            expires_at,
            request: String::new(),
            listed,
        })?;
    }
    // On record once the platform carried it out (a kick with its first half).
    entry.attach(&mut effects[0])?;
    // A command's result, said once it is carried out (it waits on the
    // action, so a refused one says nothing); a reply word says its own.
    // It deletes itself as the reply words' notices do (09-30).
    if reply.is_none() {
        let who = named(engine, replied.as_ref(), target).await?;
        let warn: super::rules::WarnSettings =
            engine.db.settings(&engine.scope(chat), "warn").await?;
        effects.push(super::warnings::fading(
            confirmation(chat, action, &who, lasting),
            warn.notice_after,
        )?);
    }
    engine
        .db
        .audit(
            &engine.scope(chat),
            actor,
            "moderation_command",
            &json!({"command":command,"target":target,"update":update.update_id,"listed":listed}),
        )
        .await?;
    Ok(effects)
}

/// An administrator's unmute or ban from a button (the AI review notice):
/// checked again, live, just before it is sent, as the commands are.
pub(super) fn guarded(
    chat: i64,
    actor: i64,
    target: i64,
    action: &str,
    expires_at: i64,
) -> Result<Vec<Effect>> {
    let mut effect = match action {
        // Replaced by fresh group defaults immediately before the request.
        "unmute" => Effect::new(
            "restrictChatMember",
            json!({"chat_id":chat,"user_id":target,"permissions":{},"use_independent_chat_permissions":true}),
        ),
        "ban" => Effect::new("banChatMember", json!({"chat_id":chat,"user_id":target})),
        // The card's 「↩️ 誤判解封」 under an automatic ban (10-06).
        "unban" => Effect::new(
            "unbanChatMember",
            json!({"chat_id":chat,"user_id":target,"only_if_banned":true}),
        ),
        _ => anyhow::bail!("invalid manual action"),
    };
    effect.body["_manual_moderation"] = serde_json::to_value(Guard {
        actor,
        action: action.into(),
        expires_at,
        request: String::new(),
        listed: false,
    })?;
    Entry::new(actor, target, action, "ai").attach(&mut effect)?;
    Ok(vec![effect])
}
/// `/入群`'s unmute or unban (`admit`): checked again, live, just before it
/// is sent, as the commands are, and on the moderation log once carried out.
pub(super) fn admitted(
    chat: i64,
    actor: i64,
    target: i64,
    action: &str,
    expires_at: i64,
) -> Result<Effect> {
    let mut effect = match action {
        // Replaced by fresh group defaults immediately before the request.
        "unmute" => Effect::new(
            "restrictChatMember",
            json!({"chat_id":chat,"user_id":target,"permissions":{},"use_independent_chat_permissions":true}),
        ),
        "unban" => Effect::new(
            "unbanChatMember",
            json!({"chat_id":chat,"user_id":target,"only_if_banned":true}),
        ),
        _ => anyhow::bail!("invalid admit action"),
    };
    effect.body["_manual_moderation"] = serde_json::to_value(Guard {
        actor,
        action: action.into(),
        expires_at,
        request: String::new(),
        listed: false,
    })?;
    Entry::new(actor, target, action, "admit").attach(&mut effect)?;
    Ok(effect)
}
/// A confirmed member action's effects, as confirmed from `source`: the
/// member menu's carry no entry (their guard says it once sent, as
/// `menu`), the web page's (補五十五) carry theirs as the web's, so the
/// moderation log tells where it came from.
pub(super) fn confirmed_effects_from(
    item: &super::member_actions::Action,
    source: &str,
) -> Result<Vec<Effect>> {
    super::member_actions::validate_duration(&item.kind, item.seconds)?;
    ensure!(
        item.state == "confirmed" && item.confirmed_at > 0,
        "unconfirmed action"
    );
    let chat = item.scope.chat;
    let target = item.target;
    let mut effects = match item.kind.as_str() {
        "mute" | "unmute" => vec![Effect::new(
            "restrictChatMember",
            json!({"chat_id":chat,"user_id":target,"permissions":if item.kind=="mute"{json!({"can_send_messages":false})}else{json!({})},"use_independent_chat_permissions":true}),
        )],
        "ban" => vec![Effect::new(
            "banChatMember",
            json!({"chat_id":chat,"user_id":target}),
        )],
        "unban" => vec![Effect::new(
            "unbanChatMember",
            json!({"chat_id":chat,"user_id":target,"only_if_banned":true}),
        )],
        "kick" => vec![
            Effect::new("banChatMember", json!({"chat_id":chat,"user_id":target})),
            Effect::new(
                "unbanChatMember",
                json!({"chat_id":chat,"user_id":target,"only_if_banned":true}),
            ),
        ],
        _ => anyhow::bail!("invalid member action"),
    };
    if item.seconds > 0 {
        effects[0].body["until_date"] = json!(
            item.confirmed_at
                .checked_add(item.seconds)
                .context("invalid action deadline")?
        );
    }
    for (i, effect) in effects.iter_mut().enumerate() {
        effect.body["_manual_moderation"] = serde_json::to_value(Guard {
            actor: item.actor,
            action: if item.kind == "kick" && i == 1 {
                "kick_release".into()
            } else {
                item.kind.clone()
            },
            expires_at: item
                .confirmed_at
                .checked_add(300)
                .context("invalid command deadline")?,
            request: item.id.clone(),
            listed: false,
        })?;
    }
    if source != "menu" {
        // On record with its first half, as a command's (a kick's release is
        // not an action of its own).
        Entry::new(item.actor, item.target, &item.kind, source)
            .lasting(item.seconds)
            .attach(&mut effects[0])?;
    }
    Ok(effects)
}

pub async fn prepare(
    engine: &Engine,
    job: &Job,
    effect: &Effect,
    at: i64,
    real_time: bool,
) -> Result<Option<Effect>> {
    match prepare_inner(engine, job, effect, at, real_time).await {
        Ok(effect) => Ok(Some(effect)),
        Err(_) => {
            // No mutation was sent. A new explicit command can retry after permissions recover.
            engine
                .db
                .finish_job(
                    &job.id,
                    "cancelled",
                    "manual command expired or preflight denied; no action sent",
                    at,
                )
                .await?;
            Ok(None)
        }
    }
}
async fn prepare_inner(
    engine: &Engine,
    job: &Job,
    effect: &Effect,
    at: i64,
    real_time: bool,
) -> Result<Effect> {
    let began = std::time::Instant::now();
    let guard: Guard = serde_json::from_value(effect.body["_manual_moderation"].clone())?;
    let confirmed = if guard.request.is_empty() {
        None
    } else {
        Some(super::member_actions::check_job(engine, job, effect, &guard.request).await?)
    };
    let target = effect.body["user_id"].as_i64().context("missing target")?;
    ensure!(
        effect.body["chat_id"].as_i64() == Some(job.chat) && job.chat < 0 && guard.actor > 0,
        "invalid manual scope"
    );
    let method = match guard.action.as_str() {
        "mute" | "unmute" => "restrictChatMember",
        "ban" | "kick" => "banChatMember",
        "unban" | "kick_release" => "unbanChatMember",
        _ => anyhow::bail!("invalid manual action"),
    };
    ensure!(effect.method == method, "manual method mismatch");
    if guard.action == "kick_release" {
        // Cleanup follows only this exact confirmed kick. Revoking its actor must not
        // turn a completed kick into a permanent ban, but never release an uncertain ban.
        let parent: Option<(String, String)> = sqlx::query_as(&engine.db.sql("SELECT p.body,p.result FROM jobs child JOIN jobs p ON p.id=child.depends_on AND p.tenant=child.tenant WHERE child.tenant=? AND child.id=? AND p.state='done' AND p.chat_id=?"))
            .bind(&job.tenant).bind(&job.id).bind(job.chat).fetch_optional(&engine.db.pool).await?;
        let (body, result) = parent.context("missing confirmed kick")?;
        let parent: Effect = serde_json::from_str(&body)?;
        let previous: Guard = serde_json::from_value(parent.body["_manual_moderation"].clone())?;
        let result: serde_json::Value = serde_json::from_str(&result)?;
        ensure!(
            parent.method == "banChatMember"
                && parent.body["user_id"] == target
                && parent.body["chat_id"] == job.chat
                && previous.action == "kick"
                && previous.actor == guard.actor
                && previous.expires_at == guard.expires_at
                && result["response"] == true
                && result["received_at"]
                    .as_i64()
                    .is_some_and(|t| at >= t && at <= t.saturating_add(300)),
            "kick receipt mismatch or too old"
        );
        permission::require(
            engine.api.as_ref(),
            job.chat,
            engine.bot_id,
            Permission::Restrict,
        )
        .await?;
    } else {
        ensure!(
            guard.expires_at > at && guard.expires_at <= at + 360,
            "manual command expired"
        );
        if let Some(item) = confirmed {
            super::member_actions::authorize(
                engine,
                job.chat,
                guard.actor,
                target,
                &item.kind,
                item.seconds,
            )
            .await?;
        } else if guard.listed {
            moderators::authorize(engine, job.chat, guard.actor, target, true).await?;
        } else {
            engine.require_manage(job.chat, guard.actor).await?;
            permission::require_bot(
                engine.api.as_ref(),
                job.chat,
                engine.bot_id,
                Permission::Restrict,
            )
            .await?;
        }
    }
    permission::ensure_target(
        engine.api.as_ref(),
        job.chat,
        guard.actor,
        target,
        engine.bot_id,
    )
    .await?;
    let mut prepared = effect.clone();
    let timed_ban = guard.action == "ban" && effect.body.get("until_date").is_some();
    if timed_ban {
        let chat = engine
            .api
            .call("getChat", json!({"chat_id":job.chat}))
            .await?;
        ensure!(
            chat["type"] == "supergroup",
            "timed bans require a supergroup"
        );
        let remaining = effect.body["until_date"]
            .as_i64()
            .context("missing ban deadline")?
            .saturating_sub(at);
        ensure!(
            (40..=366 * 86400).contains(&remaining),
            "ban deadline too close or out of range"
        );
    }
    if guard.action == "kick" {
        let member = engine
            .api
            .call(
                "getChatMember",
                json!({"chat_id":job.chat,"user_id":target}),
            )
            .await?;
        ensure!(
            member["status"] != "kicked",
            "a kick must not unban an already banned user"
        );
        // Bound a delayed/failed release on supergroups; basic groups remove directly.
        prepared.body["until_date"] = json!(at + 60);
    }
    if matches!(guard.action.as_str(), "unban" | "kick_release") {
        prepared.body["only_if_banned"] = json!(true);
    }
    if matches!(guard.action.as_str(), "mute" | "unmute") {
        let chat = engine
            .api
            .call("getChat", json!({"chat_id":job.chat}))
            .await?;
        ensure!(
            chat["type"] == "supergroup",
            "restrictions require a supergroup"
        );
        prepared.body["use_independent_chat_permissions"] = json!(true);
        if guard.action == "mute" {
            // The platform treats less than 30 seconds as permanent. Keep a delivery margin.
            let remaining = effect.body["until_date"]
                .as_i64()
                .context("missing mute deadline")?
                .saturating_sub(at);
            ensure!(
                (40..=366 * 86400).contains(&remaining),
                "mute deadline too close or out of range"
            );
            prepared.body["permissions"] = json!({"can_send_messages":false});
        } else {
            prepared.body["permissions"] =
                crate::content::group::normalized_permissions(&chat["permissions"])?;
        }
    }
    let checked_at = if real_time {
        at + began.elapsed().as_secs() as i64
    } else {
        at
    };
    if guard.action != "kick_release" {
        ensure!(
            guard.expires_at > checked_at,
            "command expired during preflight"
        );
    }
    if guard.action == "mute" || timed_ban {
        ensure!(
            prepared.body["until_date"]
                .as_i64()
                .unwrap_or(0)
                .saturating_sub(checked_at)
                >= 40,
            "restriction deadline elapsed during preflight"
        );
    }
    if guard.action == "kick" {
        prepared.body["until_date"] = json!(checked_at + 60);
    }
    Ok(prepared)
}
