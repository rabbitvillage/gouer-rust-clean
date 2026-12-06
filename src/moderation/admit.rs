//! 入群放行 (`/入群`, 10-03 使用者「給一個特殊指令，讓管理者，也就是白名單有
//! 權限的人，可以用 /入群 @username (ID) 可以被解除禁言跟其他任何限制，直接
//! 跳過入群驗證」; the 業主 had reported members an administrator approved by
//! hand being muted by 入群驗證 right after): whoever may operate the bot
//! lets someone in by hand.
//!
//! What holds them back goes: a challenge they are still answering passes
//! (a join request's is approved with it), a join request left to the
//! administrators is approved, a mute or any other restriction gives way to
//! the group's own permissions, a ban is lifted, and the flood queue lets
//! them go. They are on record as released by hand (`auth::release`, the
//! 手動解除 of 客製-20261003-0354, which this rests on), so 入群驗證 does not
//! challenge them when they join from now on, while 「管理员手动解除者免验证」
//! is on; this visit of theirs passes whether it is on or not.
use super::{
    auth, manual,
    sender::{self, Sender},
    warnings,
};
use crate::{
    bot::{
        engine::Engine,
        lang,
        mentions::{self, Target},
        permission::{self, Permission},
    },
    content::{delivery::AfterSend, welcome},
    model::{Effect, Message, Update, User},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

/// The command, as the group writes it (Telegram's own command list takes
/// Latin letters only, so it is not on the registered lists).
pub const COMMAND: &str = "/入群";

/// What `/入群` lifted.
#[derive(Default)]
struct Lifted {
    /// A challenge under way passed (`Some(true)`: a join request's, which
    /// its pass approves).
    passed: Option<bool>,
    approved: bool,
    unmuted: bool,
    unbanned: bool,
}

/// `/入群 @username`, `/入群 <user id>`, or `/入群` in reply to the member's
/// message, in the group, from whoever may operate the bot there
/// (`bot::standing`), as `/unmute` is. A refusal is said in a short notice that deletes itself.
pub async fn command(
    engine: &Engine,
    update: &Update,
    message: &Message,
    at: i64,
) -> Result<Vec<Effect>> {
    match admit(engine, update, message, at).await {
        Ok(effects) => Ok(effects),
        Err(error) => manual::refusal(engine, message, at, error).await,
    }
}
/// The one member this bot's own message names, when `/入群` replies to it:
/// 入群驗證's notice in the group (「…到私聊完成驗證」, which mentions the
/// member) or its question there (whose buttons carry the member's id). The
/// member may have no @username, and an administrator cannot read their id.
/// `None` for anyone else's message, and for one that names several (the
/// flood queue's notice).
fn noticed(message: &Message, bot: i64, chat: i64) -> Option<User> {
    let notice = message.reply_to_message.as_deref()?;
    if notice.from.as_ref()?.id != bot {
        return None;
    }
    let mut named: Vec<User> = notice
        .entities
        .iter()
        .chain(notice.caption_entities.iter())
        .filter(|e| e["type"] == "text_mention")
        .filter_map(|e| serde_json::from_value(e["user"].clone()).ok())
        .collect();
    // An answer button: `v:<chat>:<user>:<nonce>:<choice>`.
    named.extend(
        notice
            .extra
            .get("reply_markup")
            .and_then(|markup| markup["inline_keyboard"].as_array())
            .into_iter()
            .flatten()
            .filter_map(Value::as_array)
            .flatten()
            .filter_map(|button| button["callback_data"].as_str())
            .filter_map(|data| {
                let parts: Vec<&str> = data.split(':').collect();
                let id = (parts.len() == 5 && parts[0] == "v" && parts[1].parse() == Ok(chat))
                    .then(|| parts[2].parse::<i64>().ok())??;
                Some(User {
                    id,
                    ..Default::default()
                })
            }),
    );
    let user = named.first()?.clone();
    named
        .iter()
        .all(|other| other.id == user.id)
        .then_some(user)
}
/// A short answer in the group that deletes itself, as a refused command's.
/// The text is already in the reader's language, so names stay as written.
fn brief(chat: i64, text: &str) -> Result<Vec<Effect>> {
    let mut effect = Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":text,"parse_mode":"HTML"}),
    );
    AfterSend {
        delete_after: manual::REFUSAL_SECONDS,
        ..Default::default()
    }
    .attach(&mut effect)?;
    Ok(vec![effect])
}
async fn admit(
    engine: &Engine,
    update: &Update,
    message: &Message,
    at: i64,
) -> Result<Vec<Effect>> {
    let chat = message.chat.id;
    ensure!(message.chat.is_group(), "請在群組內使用群管指令。");
    let actor = message.from.as_ref().context("缺少操作者。")?.id;
    let scope = engine.scope(chat);
    let language = lang::default_language();
    let tr = |tw: &str, cn: &str, en: &str| lang::choose(&language, tw, cn, en).to_owned();
    // Whom it names: mentioned (after the command's own word, which may
    // carry this bot's @name), replied to, or by number. An @username the
    // platform marked no mention for is read as written.
    let replied = message.reply_to_message.as_deref().and_then(sender::of);
    let text = message.text();
    let mut words = text.split_whitespace();
    let own = words.next().map_or(0, |word| word.encode_utf16().count()) as u64;
    let word = words.next();
    let mentioned = message
        .entities
        .iter()
        .filter(|e| e["offset"].as_u64().is_some_and(|offset| offset >= own))
        .find(|e| matches!(e["type"].as_str(), Some("mention" | "text_mention")))
        .and_then(|entity| mentions::mention_of(entity, &text))
        .or_else(|| {
            let name = word?.strip_prefix('@')?;
            ((4..=32).contains(&name.len())
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .then(|| Target::Username(name.to_owned()))
        });
    let mentioned = mentioned.or_else(|| noticed(message, engine.bot_id, chat).map(Target::User));
    let number = word.map(str::parse::<i64>);
    // A channel identity, replied to or named by its id: left alone without
    // a word, as the moderation commands leave it.
    if mentioned.is_none()
        && (matches!(replied, Some(Sender::Channel))
            || (replied.is_none()
                && matches!(&number, Some(Ok(id)) if sender::is_channel_id(*id) || *id == sender::CHANNEL_BOT)))
    {
        return Ok(vec![]);
    }
    engine.require_manage(chat, actor).await?;
    permission::require_bot(
        engine.api.as_ref(),
        chat,
        engine.bot_id,
        Permission::Restrict,
    )
    .await?;
    let usage = || {
        brief(
            chat,
            &tr(
                "用法：/入群 @用戶名、/入群 用戶ID，或回覆對方的訊息（或機器人點名他的驗證提示）傳送 /入群。",
                "用法：/入群 @用户名、/入群 用户ID，或回复对方的消息（或机器人点名他的验证提示）发送 /入群。",
                "Usage: /入群 @username, /入群 <user id>, or send /入群 in reply to their message (or to the bot's verification notice that names them).",
            ),
        )
    };
    let target = match (mentioned, replied, number) {
        (Some(target), _, _) => {
            let unknown = match &target {
                Target::Username(name) => format!("@{name}"),
                Target::User(user) => user.id.to_string(),
            };
            match mentions::resolve(&engine.db, &engine.tenant, target).await? {
                Some(user) => user,
                None => {
                    return brief(
                        chat,
                        &match language.as_str() {
                            "en" => format!(
                                "{unknown} was not found: the bot must have seen them (a message here, a join, or a join request). Reply to their message or use the user id."
                            ),
                            "zh-CN" => format!(
                                "找不到 {unknown}：机器人要先看过他（在群里发言、进群或送出入群申请）。也可以回复他的消息或改用用户ID。"
                            ),
                            _ => format!(
                                "找不到 {unknown}：機器人要先看過他（在群裡發言、進群或送出入群申請）。也可以回覆他的訊息或改用用戶ID。"
                            ),
                        },
                    );
                }
            }
        }
        (None, Some(Sender::User(user)), _) => user,
        (None, Some(_), _) => {
            return brief(
                chat,
                &tr(
                    "只能放行成員本人，頻道身分、匿名管理員與系統帳號不行。",
                    "只能放行成员本人，频道身份、匿名管理员与系统账号不行。",
                    "Only a member can be let in, not a channel identity, an anonymous administrator or a system account.",
                ),
            );
        }
        (None, None, Some(Ok(id))) if id > 0 => User {
            id,
            ..Default::default()
        },
        (None, None, _) => return usage(),
    };
    // Known by number alone (typed, or a question's button): by name when
    // this bot has seen them.
    let target = if target.first_name.is_empty() {
        engine
            .db
            .user(&engine.tenant, target.id)
            .await?
            .unwrap_or(target)
    } else {
        target
    };
    // In reply to a notice of this bot's that names nobody, or names several.
    if target.id == engine.bot_id {
        return usage();
    }
    if sender::SERVICE_ACCOUNTS.contains(&target.id) {
        return brief(
            chat,
            &tr(
                "只能放行成員本人，頻道身分、匿名管理員與系統帳號不行。",
                "只能放行成员本人，频道身份、匿名管理员与系统账号不行。",
                "Only a member can be let in, not a channel identity, an anonymous administrator or a system account.",
            ),
        );
    }
    let expires_at = message.date.checked_add(300).context("指令日期無效。")?;
    ensure!(
        message.date <= at + 60 && expires_at > at,
        "指令已過期，請重新發送。"
    );
    let who = warnings::mention(&target);
    // The blacklist comes first, as when they arrive: let in, they would be
    // banned at the door.
    let settings: auth::Settings = engine.db.settings(&scope, "verification").await?;
    if super::reaction::listed(&engine.db, &scope, target.id, settings.block_blacklist).await? {
        return brief(
            chat,
            &tr(
                "{who} 在黑名單裡，進群會被機器人封禁，沒有放行。",
                "{who} 在黑名单里，进群会被机器人封禁，没有放行。",
                "{who} is on the blacklist and would be banned on arrival: not let in.",
            )
            .replace("{who}", &who),
        );
    }
    // Where they stand now, asked live. Someone the platform does not know
    // here (an id never seen) has nothing to lift: only the record is kept.
    let status = match engine
        .api
        .call("getChatMember", json!({"chat_id":chat,"user_id":target.id}))
        .await
    {
        Ok(member) => member["status"].as_str().unwrap_or_default().to_owned(),
        Err(error) if error.refused() => String::new(),
        Err(error) => return Err(error.into()),
    };
    let visit = welcome::present(&engine.db, &scope, target.id).await?;
    // A join request this bot saw and nobody answered yet: approving it
    // takes the bot's right to invite.
    let request = match &visit {
        Some((cycle, false)) if status == "left" => Some(cycle.clone()),
        _ => None,
    };
    if request.is_some() {
        permission::require_bot(engine.api.as_ref(), chat, engine.bot_id, Permission::Invite)
            .await?;
    }
    // On record as released by hand, for this group and for good.
    auth::release(&engine.db, &scope, target.id, actor, at).await?;
    let mut lifted = Lifted::default();
    // The flood queue lets them go before anything else could start their
    // turn; a challenge under way passes; this visit asks nothing more.
    let queued = crate::floodgate::release(&engine.db, &scope, target.id, at).await?;
    lifted.passed = auth::pass_pending(&engine.db, &scope, target.id, "join_command", at)
        .await?
        .map(|challenge| challenge.join_request);
    if let Some((cycle, _)) = &visit {
        auth::permit_visit(&engine.db, &scope, target.id, cycle, "join_command", at).await?;
    }
    let mut effects = vec![];
    if lifted.passed.is_none() {
        match status.as_str() {
            "restricted" => {
                effects.push(manual::admitted(
                    chat, actor, target.id, "unmute", expires_at,
                )?);
                lifted.unmuted = true;
            }
            "kicked" => {
                effects.push(manual::admitted(
                    chat, actor, target.id, "unban", expires_at,
                )?);
                lifted.unbanned = true;
            }
            _ => {
                if let Some(cycle) = &request {
                    effects.push(welcome::approve(&scope, target.id, cycle)?);
                    lifted.approved = true;
                }
            }
        }
    }
    engine
        .db
        .audit(
            &scope,
            target.id,
            "join_command",
            &json!({"by":actor,"status":status,"passed":lifted.passed.is_some(),
                "approved":lifted.approved || lifted.passed == Some(true),
                "unmuted":lifted.unmuted,"unbanned":lifted.unbanned,"queued":queued,
                "event":update.update_id}),
        )
        .await?;
    // Said once it is carried out (it waits on the action, so a refused one
    // says nothing), and gone with the other moderation notices.
    let warn: super::rules::WarnSettings = engine.db.settings(&scope, "warn").await?;
    effects.push(warnings::fading(
        Effect::new(
            "sendMessage",
            json!({"chat_id":chat,"parse_mode":"HTML",
                "text":confirmation(&language, &who, &lifted, settings.enabled && !settings.manual_release)}),
        ),
        warn.notice_after,
    )?);
    Ok(effects)
}
/// What `/入群` did, in the group's language: 「✅ 已放行 小魚：入群验证直接通过、
/// 已解除禁言与限制。之后入群不用验证。」 `challenged_again`: 入群驗證 is on
/// with 「管理员手动解除者免验证」 off, so their next arrival is asked again.
fn confirmation(language: &str, who: &str, lifted: &Lifted, challenged_again: bool) -> String {
    let tr =
        |tw: &'static str, cn: &'static str, en: &'static str| lang::choose(language, tw, cn, en);
    let mut done = vec![];
    if let Some(request) = lifted.passed {
        done.push(tr(
            "入群驗證直接通過",
            "入群验证直接通过",
            "verification passed",
        ));
        done.push(if request {
            tr("已批准入群申請", "已批准入群申请", "join request approved")
        } else {
            tr(
                "已解除禁言與限制",
                "已解除禁言与限制",
                "mute and restrictions lifted",
            )
        });
    }
    if lifted.approved {
        done.push(tr(
            "已批准入群申請",
            "已批准入群申请",
            "join request approved",
        ));
    }
    if lifted.unmuted {
        done.push(tr(
            "已解除禁言與限制",
            "已解除禁言与限制",
            "mute and restrictions lifted",
        ));
    }
    if lifted.unbanned {
        done.push(tr("已解除封禁", "已解除封禁", "ban lifted"));
    }
    let lead = tr("✅ 已放行 {who}", "✅ 已放行 {who}", "✅ {who} let in").replace("{who}", who);
    let done = if done.is_empty() {
        tr("。", "。", ".").to_owned()
    } else {
        format!(
            "{}{}{}",
            tr("：", "：", ": "),
            done.join(tr("、", "、", ", ")),
            tr("。", "。", ".")
        )
    };
    let after = if challenged_again {
        tr(
            "（入群驗證的「管理員手動解除者免驗證」已關閉，他之後再入群仍要驗證。）",
            "（入群验证的「管理员手动解除者免验证」已关闭，他之后再入群仍要验证。）",
            " (“No challenge once released by an admin” is off: they are asked again when they rejoin.)",
        )
    } else {
        tr(
            "之後入群不用驗證。",
            "之后入群不用验证。",
            " No verification when they join from now on.",
        )
    };
    format!("{lead}{done}{after}")
}
