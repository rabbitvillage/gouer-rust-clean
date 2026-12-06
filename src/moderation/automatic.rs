//! Queued automatic moderation is bound to the policy revision and original event time.
use super::rules::{Penalty, SpamSettings, SpeakSettings, WarnPolicy, WordsSettings};
use crate::{
    bot::{
        engine::Engine,
        permission::{self, Permission},
    },
    db::Job,
    model::{Effect, Message},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Guard {
    module: String,
    revision: i64,
    user: i64,
    message: i64,
    penalty: Penalty,
    action: String,
    expires_at: i64,
    /// The module's configured penalty when the executed one differs: a warn
    /// policy deletes, or escalates to its action, while `Warn` stays set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    configured: Option<Penalty>,
    /// A removal alone for a sender the rules exempt (an administrator, the
    /// whitelist, the linked channel's forwards): 色情檢測 removes their
    /// explicit pictures without a penalty (09-30, the user: 「也要扫」).
    /// Their status is not asked, which refuses an administrator.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    exempt: bool,
    /// A mute with no end (AI 審核's 永久禁言, 10-05): sent without an
    /// `until_date`, which the platform keeps for good.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    forever: bool,
}

/// Automatic actions on a message are sent within this many seconds of it
/// (or of its last edit); later ones are cancelled (`prepare`).
const ACT_WITHIN: i64 = 300;
/// When automatic actions on `message` can no longer be sent.
pub fn deadline(message: &Message) -> i64 {
    message
        .edit_date
        .unwrap_or(message.date)
        .saturating_add(ACT_WITHIN)
}

pub fn effects(
    message: &Message,
    at: i64,
    module: &str,
    revision: i64,
    penalty: &Penalty,
    seconds: i64,
) -> Result<Vec<Effect>> {
    effects_with(message, at, module, revision, penalty, seconds, None, false)
}
/// The removal of an exempt sender's message, without a penalty (see
/// `Guard::exempt`); the module's configured penalty still guards it.
pub fn exempt_removal(
    message: &Message,
    at: i64,
    module: &str,
    revision: i64,
    configured: &Penalty,
) -> Result<Vec<Effect>> {
    effects_with(
        message,
        at,
        module,
        revision,
        &Penalty::Delete,
        0,
        Some(configured.clone()),
        true,
    )
}
/// The removal alone of `message`, under a rule whose `configured` penalty
/// was already made for the post it belongs to (刷屏's album, 1.1
/// 補六十二: one album, one warning); the penalty still guards it.
pub fn removal(
    message: &Message,
    at: i64,
    module: &str,
    revision: i64,
    configured: &Penalty,
) -> Result<Vec<Effect>> {
    effects_with(
        message,
        at,
        module,
        revision,
        &Penalty::Delete,
        0,
        Some(configured.clone()),
        false,
    )
}
/// The removal of `message` and a mute with no end (AI 審核's 永久禁言,
/// 10-05, the user's choice for a score the group holds sure): `effects`'
/// mute sent without an `until_date`, which the platform keeps for good. On
/// the moderation log its length is 0, as a ban for good is.
pub fn effects_for_good(
    message: &Message,
    at: i64,
    module: &str,
    revision: i64,
) -> Result<Vec<Effect>> {
    // The length is only a valid placeholder: the mute carries none.
    let mut effects = effects(message, at, module, revision, &Penalty::Mute, 60)?;
    for effect in &mut effects {
        if effect.method != "restrictChatMember" {
            continue;
        }
        let mut guard: Guard =
            serde_json::from_value(effect.body["_automatic_moderation"].clone())?;
        guard.forever = true;
        super::modlog::Entry::new(0, guard.user, "mute", module).attach(effect)?;
        effect.body["_automatic_moderation"] = serde_json::to_value(guard)?;
        if let Some(body) = effect.body.as_object_mut() {
            body.remove("until_date");
        }
    }
    Ok(effects)
}
/// Let the guarded actions among `effects` be sent `seconds` later than
/// `ACT_WITHIN` allows (色情檢測's 延後刪除, 10-03): they were decided in
/// time and only wait for the group's own delay.
pub fn extend(effects: &mut [Effect], seconds: i64) -> Result<()> {
    if seconds <= 0 {
        return Ok(());
    }
    for effect in effects {
        if let Some(stored) = effect.body.get_mut("_automatic_moderation") {
            let mut guard: Guard = serde_json::from_value(stored.clone())?;
            guard.expires_at = guard.expires_at.saturating_add(seconds);
            *stored = serde_json::to_value(guard)?;
        }
    }
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn effects_with(
    message: &Message,
    at: i64,
    module: &str,
    revision: i64,
    penalty: &Penalty,
    seconds: i64,
    configured: Option<Penalty>,
    exempt: bool,
) -> Result<Vec<Effect>> {
    ensure!(
        *penalty != Penalty::Warn,
        "a warn policy acts through violation()"
    );
    ensure!(
        matches!(module, "words" | "spam" | "speak" | "ai" | "nsfw"),
        "invalid automatic policy"
    );
    if *penalty == Penalty::Mute {
        ensure!(
            (60..=365 * 86400).contains(&seconds),
            "invalid automatic mute duration"
        );
        at.checked_add(seconds)
            .context("automatic mute deadline overflow")?;
    }
    let user = message
        .from
        .as_ref()
        .context("missing automatic target")?
        .id;
    let expires_at = message
        .edit_date
        .unwrap_or(message.date)
        .checked_add(ACT_WITHIN)
        .context("invalid moderation event time")?;
    let mut effects = penalty.effects(message, at, seconds);
    for (index, effect) in effects.iter_mut().enumerate() {
        let action = if index == 0 {
            "delete"
        } else {
            match penalty {
                Penalty::Delete | Penalty::Warn => unreachable!(),
                Penalty::Mute => "mute",
                Penalty::Ban => "ban",
                Penalty::Kick if index == 1 => "kick",
                Penalty::Kick => "kick_release",
            }
        };
        effect.body["_automatic_moderation"] = serde_json::to_value(Guard {
            module: module.into(),
            revision,
            user,
            message: message.message_id,
            penalty: penalty.clone(),
            action: action.into(),
            expires_at,
            configured: configured.clone(),
            exempt,
            forever: false,
        })?;
        // The mute, ban or kick goes on the moderation log once sent (09-28);
        // a removal alone does not.
        if matches!(action, "mute" | "ban" | "kick") {
            let entry = super::modlog::Entry::new(0, user, action, module);
            if action == "mute" {
                entry.lasting(seconds.max(60))
            } else {
                entry
            }
            .attach(effect)?;
        }
    }
    Ok(effects)
}
/// The rule whose removal of a message `effect` is (訪客機器人全群封禁,
/// 10-08), unless the sender is one the rules exempt.
pub fn removal_rule(effect: &Effect) -> Option<String> {
    let guard: Guard =
        serde_json::from_value(effect.body.get("_automatic_moderation")?.clone()).ok()?;
    (effect.method == "deleteMessage" && guard.action == "delete" && !guard.exempt)
        .then_some(guard.module)
}
/// Whether `effect` is a rule's penalty on `user` themselves: the mute, the
/// kick and its release, or the ban that comes with a removal.
pub fn penalty_on(effect: &Effect, user: i64) -> bool {
    effect
        .body
        .get("_automatic_moderation")
        .and_then(|guard| serde_json::from_value::<Guard>(guard.clone()).ok())
        .is_some_and(|guard| guard.user == user && guard.action != "delete")
}
/// The automatic rules about something that is no message of the member's
/// (表情回應上限, 10-04): their penalty removes nothing, so the bot's right
/// to delete messages is not asked for it (`prepare_inner`).
const MEMBER_RULES: [&str; 1] = [super::reactlimit::MODULE];
/// A rule's penalty on the member alone, with no message of theirs to
/// remove: the mute, kick or ban of [`effects`], bound to the policy's
/// revision and checked when sent as a message's penalty is. `message` is
/// what the member acted on and `event_at` when: the actions are sent within
/// `ACT_WITHIN` seconds of it. `configured` as in `Guard`.
#[allow(clippy::too_many_arguments)]
pub fn member_effects(
    chat: i64,
    user: i64,
    message: i64,
    event_at: i64,
    at: i64,
    module: &str,
    revision: i64,
    penalty: &Penalty,
    seconds: i64,
    configured: Option<Penalty>,
) -> Result<Vec<Effect>> {
    ensure!(MEMBER_RULES.contains(&module), "invalid automatic policy");
    ensure!(
        matches!(penalty, Penalty::Mute | Penalty::Kick | Penalty::Ban),
        "a member's penalty is a mute, a kick or a ban"
    );
    if *penalty == Penalty::Mute {
        ensure!(
            (60..=365 * 86400).contains(&seconds),
            "invalid automatic mute duration"
        );
        at.checked_add(seconds)
            .context("automatic mute deadline overflow")?;
    }
    let expires_at = event_at
        .checked_add(ACT_WITHIN)
        .context("invalid moderation event time")?;
    let mut effects = penalty.on_member(chat, user, at, seconds);
    for (index, effect) in effects.iter_mut().enumerate() {
        let action = match penalty {
            Penalty::Mute => "mute",
            Penalty::Ban => "ban",
            Penalty::Kick if index == 0 => "kick",
            Penalty::Kick => "kick_release",
            Penalty::Delete | Penalty::Warn => unreachable!(),
        };
        effect.body["_automatic_moderation"] = serde_json::to_value(Guard {
            module: module.into(),
            revision,
            user,
            message,
            penalty: penalty.clone(),
            action: action.into(),
            expires_at,
            configured: configured.clone(),
            exempt: false,
            forever: false,
        })?;
        // On the moderation log once sent, as a message's penalty is.
        if action != "kick_release" {
            let entry = super::modlog::Entry::new(0, user, action, module);
            if action == "mute" {
                entry.lasting(seconds.max(60))
            } else {
                entry
            }
            .attach(effect)?;
        }
    }
    Ok(effects)
}
/// A violation of an automatic module. A `Warn` policy deletes the message,
/// counts a warning (the same per-member count reply warnings use, with the
/// same lifetime) and posts a notice; at the limit it applies the policy's
/// action instead and resets the count. Other penalties act as before.
#[allow(clippy::too_many_arguments)]
pub async fn violation(
    engine: &Engine,
    message: &Message,
    at: i64,
    module: &str,
    revision: i64,
    penalty: &Penalty,
    seconds: i64,
    warn: &WarnPolicy,
) -> Result<Vec<Effect>> {
    // A basic group cannot mute (09-29, as 色情檢測 since 09-28): a mute, the
    // rule's or a warning's at the limit, is only a removal there, instead of
    // being cancelled when sent (at the limit taking along the notice that
    // depends on it, with the count already cleared).
    let basic = message.chat.kind != "supergroup";
    let user = message.from.as_ref().context("missing automatic target")?;
    // 保護名單 (10-26): the bot's owners and its 授權名單 are never banned,
    // removed or muted. Their message goes as anyone's, and a warning counts;
    // whatever would follow is a removal alone, as a mute where a basic
    // group cannot mute.
    let shielded = engine.protects(user.id).await?;
    if *penalty != Penalty::Warn {
        use super::warnings::Outcome;
        // A basic group's mute, or anything but a removal of theirs.
        let removal_only =
            (*penalty == Penalty::Mute && basic) || (shielded && *penalty != Penalty::Delete);
        let (mut out, outcome) = if removal_only {
            (
                effects_with(
                    message,
                    at,
                    module,
                    revision,
                    &Penalty::Delete,
                    seconds,
                    Some(penalty.clone()),
                    false,
                )?,
                Outcome::Removed,
            )
        } else {
            (
                effects(message, at, module, revision, penalty, seconds)?,
                match penalty {
                    Penalty::Mute => Outcome::Mute(seconds),
                    Penalty::Kick => Outcome::Kick,
                    Penalty::Ban => Outcome::KickBan,
                    _ => Outcome::Removed,
                },
            )
        };
        // 違禁詞 tells the member privately whatever the penalty (10-02: a
        // muted member heard nothing); last, as the warning's below.
        if warn.private {
            out.push(super::warnings::punished_privately(
                user.id,
                &message.chat.title,
                outcome,
            ));
        }
        return Ok(out);
    }
    let scope = engine.scope(message.chat.id);
    let limit = warn.limit.clamp(1, 20);
    // Counted once per violating message, in the group's warning lifetime.
    let count =
        super::warnings::increment(engine, &scope, user.id, message.message_id, 0, module, at)
            .await?;
    let who = super::warnings::mention(user);
    let mut reached = None;
    let (mut out, mut notice) = if count >= limit {
        use super::warnings::Outcome;
        let applied = match warn.action {
            _ if shielded => Penalty::Delete,
            Penalty::Kick | Penalty::Ban | Penalty::Delete => warn.action.clone(),
            _ if basic => Penalty::Delete,
            _ => Penalty::Mute,
        };
        let outcome = match applied {
            Penalty::Kick => Outcome::Kick,
            Penalty::Ban => Outcome::KickBan,
            Penalty::Delete => Outcome::Removed,
            _ => Outcome::Mute(seconds),
        };
        // The penalty first: the count is cleared only once it is made.
        let effects = effects_with(
            message,
            at,
            module,
            revision,
            &applied,
            seconds,
            Some(Penalty::Warn),
            false,
        )?;
        super::warnings::reset(engine, &scope, user.id, at).await?;
        reached = Some(outcome);
        (
            effects,
            super::warnings::warned(message.chat.id, &who, count, limit, Some(outcome)),
        )
    } else {
        (
            effects_with(
                message,
                at,
                module,
                revision,
                &Penalty::Delete,
                seconds,
                Some(Penalty::Warn),
                false,
            )?,
            super::warnings::warned(message.chat.id, &who, count, limit, None),
        )
    };
    // 發言檢查's 未訂閱頻道 says why and links the channel (10-03).
    if let Some(reason) = &warn.reason {
        super::warnings::explain(&mut notice, reason);
    }
    if warn.notice_after > 0 {
        crate::content::delivery::AfterSend {
            delete_after: warn
                .notice_after
                .min(crate::content::delivery::MAX_DELETE_DELAY),
            ..Default::default()
        }
        .attach(&mut notice)?;
    }
    out.push(notice);
    // Last, so that nothing waits on it: a private chat that refuses the bot
    // (never opened, or blocked) fails this job alone and is not retried.
    if warn.private {
        out.push(super::warnings::warned_privately(
            user.id,
            &message.chat.title,
            count,
            limit,
            reached,
        ));
    }
    Ok(out)
}

async fn policy_current(engine: &Engine, job: &Job, guard: &Guard) -> Result<()> {
    let (body, revision): (Value, i64) = engine
        .db
        .settings_snapshot(&engine.scope(job.chat), &guard.module)
        .await?;
    let (enabled, penalty) = match guard.module.as_str() {
        "words" => {
            let value: WordsSettings = serde_json::from_value(body)?;
            (value.enabled, value.penalty)
        }
        "spam" => {
            let value: SpamSettings = serde_json::from_value(body)?;
            (value.enabled, value.penalty)
        }
        "speak" => {
            let value: SpeakSettings = serde_json::from_value(body)?;
            (value.enabled, value.penalty)
        }
        // The AI review's penalty follows each verdict's score, not a setting:
        // only the switch and the revision bind it.
        "ai" => {
            let value: super::ai::Settings = serde_json::from_value(body)?;
            (value.enabled, guard.penalty.clone())
        }
        // 色情檢測 (09-28) mutes only in a supergroup and removes elsewhere,
        // so its penalty may differ from the setting: the switch and the
        // revision (which any change of the setting moves) bind it.
        "nsfw" => {
            let value: super::nsfw::Settings = serde_json::from_value(body)?;
            (
                value.enabled,
                guard
                    .configured
                    .clone()
                    .unwrap_or_else(|| guard.penalty.clone()),
            )
        }
        // 表情回應上限 (10-04).
        super::reactlimit::MODULE => {
            let value: super::reactlimit::Settings = serde_json::from_value(body)?;
            (value.enabled, value.penalty)
        }
        _ => anyhow::bail!("invalid automatic module"),
    };
    let expected = guard
        .configured
        .clone()
        .unwrap_or_else(|| guard.penalty.clone());
    ensure!(
        enabled && revision == guard.revision && penalty == expected,
        "automatic policy changed"
    );
    Ok(())
}

pub async fn prepare(
    engine: &Engine,
    job: &Job,
    effect: &Effect,
    at: i64,
    real_time: bool,
) -> Result<Option<Effect>> {
    match prepare_inner(engine, job, effect, at, real_time).await {
        Ok(prepared) => Ok(Some(prepared)),
        Err(_) => {
            engine
                .db
                .finish_job(
                    &job.id,
                    "cancelled",
                    "automatic policy expired or preflight denied; no action sent",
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
    let guard: Guard = serde_json::from_value(effect.body["_automatic_moderation"].clone())?;
    ensure!(
        job.chat < 0
            && effect.body["chat_id"] == job.chat
            && guard.user > 0
            && guard.user != engine.bot_id
            && guard.message > 0,
        "invalid automatic scope"
    );
    let method = match (guard.action.as_str(), &guard.penalty) {
        ("delete", _) => "deleteMessage",
        ("mute", Penalty::Mute) => "restrictChatMember",
        ("kick", Penalty::Kick) | ("ban", Penalty::Ban) => "banChatMember",
        ("kick_release", Penalty::Kick) => "unbanChatMember",
        _ => anyhow::bail!("invalid automatic action"),
    };
    ensure!(effect.method == method, "automatic method mismatch");
    if guard.action == "delete" {
        ensure!(
            effect.body["message_id"] == guard.message,
            "automatic message mismatch"
        );
    } else {
        ensure!(
            effect.body["user_id"] == guard.user,
            "automatic target mismatch"
        );
    }
    let release = guard.action == "kick_release";
    let release_deadline = if release {
        let row: Option<(String, String)> = sqlx::query_as(&engine.db.sql("SELECT p.body,p.result FROM jobs child JOIN jobs p ON p.id=child.depends_on AND p.tenant=child.tenant WHERE child.tenant=? AND child.id=? AND p.state='done' AND p.chat_id=?"))
            .bind(&job.tenant).bind(&job.id).bind(job.chat).fetch_optional(&engine.db.pool).await?;
        let (body, result) = row.context("missing confirmed automatic kick")?;
        let parent: Effect = serde_json::from_str(&body)?;
        let previous: Guard = serde_json::from_value(parent.body["_automatic_moderation"].clone())?;
        let mut expected = guard.clone();
        expected.action = "kick".into();
        let result: Value = serde_json::from_str(&result)?;
        let received = result["received_at"]
            .as_i64()
            .context("missing kick receipt time")?;
        ensure!(
            previous == expected
                && parent.method == "banChatMember"
                && parent.body["chat_id"] == job.chat
                && parent.body["user_id"] == guard.user
                && result["response"] == true
                && effect.body["only_if_banned"] == true
                && received <= at
                && at <= received.saturating_add(300),
            "automatic kick receipt mismatch"
        );
        received.saturating_add(300)
    } else {
        ensure!(
            guard.expires_at > at && guard.expires_at <= at.saturating_add(360),
            "automatic action expired"
        );
        policy_current(engine, job, &guard).await?;
        guard.expires_at
    };
    // Check all rights required by this policy before deleting its triggering message.
    // A rule about no message of the member's deletes nothing.
    if !release && !MEMBER_RULES.contains(&guard.module.as_str()) {
        permission::require(
            engine.api.as_ref(),
            job.chat,
            engine.bot_id,
            Permission::Delete,
        )
        .await?;
    }
    if guard.penalty != Penalty::Delete {
        permission::require(
            engine.api.as_ref(),
            job.chat,
            engine.bot_id,
            Permission::Restrict,
        )
        .await?;
    }
    // An exempt sender's picture goes, whoever they are, and nothing else.
    if guard.exempt {
        ensure!(
            guard.action == "delete" && guard.penalty == Penalty::Delete,
            "an exempt sender is not punished"
        );
        let final_at = at.saturating_add(if real_time {
            began.elapsed().as_secs() as i64
        } else {
            0
        });
        ensure!(
            final_at < release_deadline,
            "automatic action expired during preflight"
        );
        return Ok(effect.clone());
    }
    let member = engine
        .api
        .call(
            "getChatMember",
            json!({"chat_id":job.chat,"user_id":guard.user}),
        )
        .await?;
    ensure!(
        matches!(
            member["status"].as_str(),
            Some("member" | "restricted" | "left" | "kicked")
        ),
        "target status unavailable or protected"
    );
    if guard.action == "kick" {
        ensure!(
            member["status"] != "kicked",
            "must not release an existing ban"
        );
    }
    let mut timed_kick = false;
    if matches!(guard.action.as_str(), "mute" | "kick") {
        let chat = engine
            .api
            .call("getChat", json!({"chat_id":job.chat}))
            .await?;
        if guard.action == "mute" {
            ensure!(
                chat["type"] == "supergroup",
                "automatic mute requires a supergroup"
            );
        } else {
            ensure!(
                matches!(chat["type"].as_str(), Some("group" | "supergroup")),
                "invalid kick chat type"
            );
            timed_kick = chat["type"] == "supergroup";
        }
    }
    // API reads may have taken time or settings may have changed while they were in flight.
    if !release {
        policy_current(engine, job, &guard).await?;
    }
    let final_at = at.saturating_add(if real_time {
        began.elapsed().as_secs() as i64
    } else {
        0
    });
    ensure!(
        final_at < release_deadline,
        "automatic action expired during preflight"
    );
    if guard.action == "mute" && guard.forever {
        // A mute for good carries no end, and shortens no restriction.
        ensure!(
            effect.body.get("until_date").is_none(),
            "a mute for good carries no end"
        );
    } else if guard.action == "mute" {
        let until = effect.body["until_date"]
            .as_i64()
            .context("missing automatic mute deadline")?;
        ensure!(
            (40..=366 * 86400).contains(&until.saturating_sub(final_at)),
            "automatic mute deadline too close"
        );
        ensure!(
            !(member["status"] == "restricted"
                && member["can_send_messages"] == false
                && member["until_date"]
                    .as_i64()
                    .is_none_or(|old| old == 0 || old >= until)),
            "automatic mute must not shorten an existing restriction"
        );
    }
    if guard.action == "mute" {
        // A rule about no message of the member's does not mute again whom
        // the platform says is muted now (表情回應上限, 10-04: a muted
        // member can go on reacting, and each reaction would lengthen the
        // mute and post its notice). Asked here, live, whatever the record
        // the rule saw when it queued this.
        ensure!(
            !(MEMBER_RULES.contains(&guard.module.as_str())
                && super::reactlimit::muted(&member, final_at)),
            "the member is muted already"
        );
    }
    let mut prepared = effect.clone();
    if timed_kick {
        // A confirmed kick can lose its cleanup permission afterward; let the initial
        // temporary ban expire even if that cleanup cannot be sent.
        prepared.body["until_date"] =
            json!(final_at.checked_add(60).context("kick deadline overflow")?);
    }
    Ok(prepared)
}
