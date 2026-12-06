//! 授權名單 (第二組, 10-10; Docs/design/人群權限分組-模型-20261010.md): the
//! people the bot's owners authorized to operate it, one list for the whole
//! bot. In a group an owner created they operate the bot as the owners do:
//! its commands and words (ban, mute, warn, the door, opening and closing
//! the group…), its private panel, its 白名單 and 處置權限名單. In any other
//! group they do once that group made them an administrator (第四組):
//! whose group it is decides who is let in. Only the owners change the
//! list, in the private chat with `/admins`, or in a group with
//! `/addadmin @someone` and `/deladmin @someone`; off the list, someone
//! operates nothing anywhere, at once.
//!
//! The list gives the right to operate, and (保護名單, 10-26,
//! `moderation::protection`) keeps them from being banned, removed or muted
//! in any group. The rules spare administrators only: a listed member who
//! is not one still has their messages removed and warnings counted. So
//! an owner makes the people they list administrators themselves, group by
//! group (the user: 「第三點要群組手動」); the bot only says where that is
//! still to do (the page of each listed member).
//!
//! Before 10-10 each group had a list of its own, which its creator and its
//! 全權限管理員 changed. Those rows stay where they were (chat by chat);
//! the bot's list sits beside them under chat 0, started once from what the
//! owners themselves had listed ([`seed`]).
//!
//! What members use for themselves (check-in, points, lotteries, lookups,
//! AI 助手) is not affected. 處置權限名單 (`moderation::moderators`) stays a
//! list of its own, group by group, for the reply words only.
use super::{
    emoji,
    engine::Engine,
    lang::{self, escape_html},
    mentions::{self, Target},
    permission::{self, Permission},
    settings, standing, ui,
};
use crate::{
    content::delivery::AfterSend,
    db::Database,
    model::{Callback, Effect, Message, Scope, User},
    moderation::{manual::REFUSAL_SECONDS, sender},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Members the bot may list.
pub const MAX_OPERATORS: i64 = 100;
/// The session module of the list's typed lines.
pub const SESSION: &str = "ops_ui";
/// Lines one edit of the list takes.
pub(crate) const MAX_LIST_LINES: usize = 100;
/// Chats one listed member's page looks at: each costs the platform a
/// question.
const MAX_CHECKED_CHATS: i64 = 40;
/// The bot-wide settings module that says the list was started.
const MODULE: &str = "operators";
/// A new member refused: the bot already lists [`MAX_OPERATORS`].
#[derive(Debug, thiserror::Error)]
#[error("授權名單最多 100 人。")]
pub struct ListFull;

/// Whether the bot's list was started from the groups' older ones.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Started {
    seeded: bool,
}

/// Where the bot's own list is kept: under chat 0, which no group or
/// private chat uses.
fn place(tenant: &str) -> Scope {
    Scope {
        tenant: tenant.into(),
        chat: 0,
    }
}
/// Whether `user` is on `tenant`'s list.
pub async fn listed(db: &Database, tenant: &str, user: i64) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar(
        &db.sql("SELECT user_id FROM operators WHERE tenant=? AND chat_id=0 AND user_id=?"),
    )
    .bind(tenant)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    Ok(found.is_some())
}
/// `tenant`'s list, in the order they were added.
pub async fn list(db: &Database, tenant: &str) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT user_id FROM operators WHERE tenant=? AND chat_id=0 ORDER BY created_at,user_id",
    ))
    .bind(tenant)
    .fetch_all(&db.pool)
    .await?)
}
/// Add `user`; false when already listed. A list already holding
/// [`MAX_OPERATORS`] takes nobody new ([`ListFull`]).
pub async fn add(db: &Database, tenant: &str, user: i64, actor: i64, at: i64) -> Result<bool> {
    ensure!(
        user > 0 && !sender::SERVICE_ACCOUNTS.contains(&user),
        "授權名單只能放成員的使用者編號。"
    );
    let mut tx = db.pool.begin().await?;
    let held: i64 =
        sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM operators WHERE tenant=? AND chat_id=0"))
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await?;
    let done = sqlx::query(&db.sql(
        "INSERT OR IGNORE INTO operators (tenant,chat_id,user_id,added_by,created_at) VALUES (?,0,?,?,?)",
    ))
    .bind(tenant)
    .bind(user)
    .bind(actor)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    if held >= MAX_OPERATORS {
        tx.rollback().await?;
        return Err(ListFull.into());
    }
    tx.commit().await?;
    Ok(true)
}
/// Take `user` off the list; false when not listed.
pub async fn remove(db: &Database, tenant: &str, user: i64) -> Result<bool> {
    Ok(
        sqlx::query(&db.sql("DELETE FROM operators WHERE tenant=? AND chat_id=0 AND user_id=?"))
            .bind(tenant)
            .bind(user)
            .execute(&db.pool)
            .await?
            .rows_affected()
            == 1,
    )
}
/// Start `tenant`'s list from the lists its groups had before 10-10: once,
/// whoever one of the bot's owners had listed in any group, each as first
/// added there. Rows other people added (a group's own creator, someone
/// listed) are not the owners' choice and are left out; all of them stay
/// where they were. Nothing while the bot has no owner: its list starts
/// when it gets one. How many it took.
pub async fn seed(db: &Database, tenant: &str) -> Result<usize> {
    let owners = standing::owners(db, tenant).await?;
    if owners.is_empty() {
        return Ok(0);
    }
    let place = place(tenant);
    let started: Started = db.settings(&place, MODULE).await?;
    if started.seeded {
        return Ok(0);
    }
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(&db.sql(
        "SELECT user_id,added_by,created_at FROM operators WHERE tenant=? AND chat_id<>0 ORDER BY created_at,chat_id,user_id",
    ))
    .bind(tenant)
    .fetch_all(&db.pool)
    .await?;
    let mut taken = 0;
    for (user, by, at) in rows {
        if !owners.contains(&by) || user <= 0 {
            continue;
        }
        match add(db, tenant, user, by, at).await {
            Ok(true) => taken += 1,
            Ok(false) => {}
            Err(error) if error.is::<ListFull>() => break,
            Err(error) => return Err(error),
        }
    }
    db.put_settings(&place, MODULE, &Started { seeded: true })
        .await?;
    Ok(taken)
}
/// One of the bot's owners (or an engineer): only they change the list.
pub async fn require_owner(engine: &Engine, actor: i64) -> Result<()> {
    ensure!(engine.owned_by(actor).await?, "只有業主可以修改授權名單。");
    Ok(())
}
/// The list's own buttons, and those of 跨群管理's page (10-07 to 10-10,
/// whose switch is no longer read): pressed on an old message, they open
/// the list.
pub fn handles(data: &str) -> bool {
    matches!(data.split(':').next(), Some("ops" | "osd"))
}
/// A short answer in the group that deletes itself, as a refused command's.
/// The text is already in the reader's language, so names stay as written.
fn brief(chat: i64, text: &str) -> Result<Effect> {
    let mut effect = Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":text,"parse_mode":"HTML"}),
    );
    AfterSend {
        delete_after: REFUSAL_SECONDS,
        ..Default::default()
    }
    .attach(&mut effect)?;
    Ok(effect)
}
/// A member as the list shows them: plain text (nobody is pinged), their
/// name and @username as last seen, else their id.
pub(crate) async fn known_name(engine: &Engine, user: i64) -> Result<String> {
    let body: Option<String> = sqlx::query_scalar(
        &engine
            .db
            .sql("SELECT body FROM users WHERE tenant=? AND user_id=?"),
    )
    .bind(&engine.tenant)
    .bind(user)
    .fetch_optional(&engine.db.pool)
    .await?;
    let Some(known) = body.and_then(|b| serde_json::from_str::<User>(&b).ok()) else {
        return Ok(user.to_string());
    };
    let name = format!("{} {}", known.first_name, known.last_name)
        .trim()
        .to_owned();
    Ok(match (name.is_empty(), known.username.is_empty()) {
        (true, true) => user.to_string(),
        (true, false) => format!("@{}", known.username),
        (false, true) => name,
        (false, false) => format!("{name} @{}", known.username),
    })
}

/// Where the bot's chats stand for one listed member (their page), each a
/// chat and its title as stored, as the platform says now. Shared by the
/// Telegram page and the web dashboard (網頁後台, 10-21).
#[derive(Clone, Debug, Default)]
pub(crate) struct Seats {
    /// They administer it: the rules spare them there, and in a group
    /// nobody of the owners created they operate the bot.
    pub administers: Vec<(i64, String)>,
    /// An owner's own group, where they are no administrator: they operate
    /// the bot, and the rules still take them for a member.
    pub owners_only: Vec<(i64, String)>,
    /// Someone else's group, where they are no administrator: nothing.
    pub outside: Vec<(i64, String)>,
    /// The platform will not say (the bot is no administrator there, or out).
    pub unknown: Vec<(i64, String)>,
    /// More chats than [`MAX_CHECKED_CHATS`]: the first ones only.
    pub more: bool,
}
impl Seats {
    pub fn is_empty(&self) -> bool {
        self.administers.is_empty()
            && self.owners_only.is_empty()
            && self.outside.is_empty()
            && self.unknown.is_empty()
    }
}
/// What one edit of the list did: who went on, who came off, the entries
/// nobody was found for, and those the full list did not take.
#[derive(Clone, Debug, Default)]
pub(crate) struct Applied {
    pub added: Vec<i64>,
    pub removed: Vec<i64>,
    pub unknown: Vec<String>,
    pub full: Vec<String>,
}
/// Typed words as entries of the list: one a word (lines, spaces and
/// commas apart), a `-` standing alone joined to the word after it.
pub(crate) fn entries_of(text: &str) -> Vec<String> {
    let mut words = text
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、'))
        .filter(|e| !e.is_empty());
    // A "-" standing alone (`- @someone`) removes the one after it:
    // split apart, the name would otherwise be added.
    let mut entries: Vec<String> = vec![];
    while let Some(word) = words.next() {
        entries.push(match word {
            "-" => words
                .next()
                .map_or(word.to_owned(), |next| format!("-{next}")),
            _ => word.to_owned(),
        });
    }
    entries
}

impl Engine {
    /// Whether `user` may operate the bot in `chat` (`standing`, from the
    /// short-lived member cache). Words and commands ask it only once one
    /// was said; whatever then acts asks live.
    pub async fn authorized(&self, chat: i64, user: i64, at: i64) -> Result<bool> {
        Ok(self.standing(chat, user, Some(at)).await?.is_some())
    }
    /// A management command in a group from someone who may not operate
    /// the bot (10-01, the owner's questionnaire: 「在群里回一句没有权限」):
    /// a short answer that deletes itself. An anonymous administrator is
    /// nobody in particular, so they are sent to the private panel. `None`
    /// when the command is not a management one, or the sender may use it.
    pub(super) async fn refuse_command(
        &self,
        message: &Message,
        command: &str,
        language: &str,
        at: i64,
    ) -> Result<Option<Vec<Effect>>> {
        const MANAGEMENT: [&str; 9] = [
            "/mute",
            "/unmute",
            "/ban",
            "/unban",
            "/kick",
            "/addadmin",
            "/deladmin",
            "/manage",
            crate::moderation::admit::COMMAND,
        ];
        if !message.chat.is_group() || !MANAGEMENT.contains(&command) {
            return Ok(None);
        }
        // Aimed at a channel identity (replied to, or named by its id): left
        // without a word whoever sends it, as the command itself does.
        let replied = message.reply_to_message.as_deref().and_then(sender::of);
        let named_channel = message
            .text()
            .split_whitespace()
            .nth(1)
            .and_then(|id| id.parse::<i64>().ok())
            .is_some_and(|id| sender::is_channel_id(id) || id == sender::CHANNEL_BOT);
        if matches!(replied, Some(sender::Sender::Channel)) || (replied.is_none() && named_channel)
        {
            return Ok(None);
        }
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let text = match sender::of(message) {
            Some(sender::Sender::Anonymous) => tr(
                "匿名管理員無法在群裡使用指令，請私聊機器人，從管理面板操作。",
                "匿名管理员无法在群里使用指令，请私聊机器人，从管理面板操作。",
                "Anonymous administrators can't use commands in the group. Message the bot privately and use the management panel.",
            ),
            Some(sender::Sender::User(user)) => {
                if self.authorized(message.chat.id, user.id, at).await? {
                    return Ok(None);
                }
                tr(
                    "你沒有權限使用這個指令。",
                    "你没有权限使用这个指令。",
                    "You don't have permission to use this command.",
                )
            }
            // A channel identity or a platform account: left without a word.
            _ => return Ok(Some(vec![])),
        };
        Ok(Some(vec![brief(message.chat.id, text)?]))
    }
    /// `/admins`: the owners' private page, the bot's 授權名單. Anyone else
    /// is told it is theirs only.
    pub(super) async fn operators_private_command(
        &self,
        message: &Message,
        user: &User,
        language: &str,
    ) -> Result<Vec<Effect>> {
        if message.chat.kind != "private" || message.chat.id != user.id {
            return Ok(vec![]);
        }
        if !self.owned_by(user.id).await? {
            bail!("此指令只限業主使用。");
        }
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        Ok(vec![
            self.operators_page(0, user.id, user.id, language, None)
                .await?,
        ])
    }
    /// Whether `viewer` may open the list from `back`: an owner from
    /// anywhere, anyone else from a group they operate the bot in (0: the
    /// owners' own way in, `/admins`).
    pub(crate) async fn views_operators(&self, back: i64, viewer: i64, at: i64) -> Result<bool> {
        if self.owned_by(viewer).await? {
            return Ok(true);
        }
        Ok(back != 0 && self.require_manage_view(back, viewer, at).await.is_ok())
    }
    /// 授權名單, `notice` heading the page: what an edit did, or why a click
    /// changed nothing (the click was acknowledged at pickup, so an alert
    /// would never show; see `ui::early_ack`). `back` is the group whose
    /// 控制權限 it was opened from (0: from `/admins`). An owner gets each
    /// member's page and the edit; anyone else reads the names.
    pub(super) async fn operators_page(
        &self,
        back: i64,
        viewer: i64,
        destination: i64,
        language: &str,
        notice: Option<&str>,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let owner = self.owned_by(viewer).await?;
        let listed = list(&self.db, &self.tenant).await?;
        let mut text = format!(
            "{}{} <b>{}</b>\n\n{}\n\n{} ({}/{MAX_OPERATORS}):",
            notice.map_or(String::new(), |n| format!("{n}\n\n")),
            emoji::text("permissions"),
            ui::text(language, "operators"),
            tr(
                "名單上的人是業主授權的管理員，整台機器人只有這一份：\n• 在業主自己建的群，他們可以操作機器人：私聊的設定面板、群裡的指令與口令（封、禁言、警告、開關群…）、白名單和處置權限名單。\n• 在別人建的群，要那個群先把他設為管理員，他才能在那裡操作。\n• 只有業主可以增刪這份名單；移出名單，立刻在所有群失效。\n\n<b>加入之後，請到每個群手動把他設為 Telegram 管理員。</b>機器人在所有群都不會封禁、踢出或禁言名單上的人；但規則只放過管理員：沒設的話，違禁詞、AI 審核照樣會刪他的訊息、記警告。點名字可以看他在哪些群還不是管理員。\n\n增刪：在群裡回覆對方的訊息發 <code>/addadmin</code>（移出用 <code>/deladmin</code>，也可以寫 <code>/addadmin @用戶名</code>），或在這裡編輯。簽到、查積分、抽獎、查詢、AI 助手這些成員功能不受影響。",
                "名单上的人是业主授权的管理员，整台机器人只有这一份：\n• 在业主自己建的群，他们可以操作机器人：私聊的设置面板、群里的指令与口令（封、禁言、警告、开关群…）、白名单和处置权限名单。\n• 在别人建的群，要那个群先把他设为管理员，他才能在那里操作。\n• 只有业主可以增删这份名单；移出名单，立刻在所有群失效。\n\n<b>加入之后，请到每个群手动把他设为 Telegram 管理员。</b>机器人在所有群都不会封禁、踢出或禁言名单上的人；但规则只放过管理员：没设的话，违禁词、AI 审核照样会删他的消息、记警告。点名字可以看他在哪些群还不是管理员。\n\n增删：在群里回复对方的消息发 <code>/addadmin</code>（移出用 <code>/deladmin</code>，也可以写 <code>/addadmin @用户名</code>），或在这里编辑。签到、查积分、抽奖、查询、AI 助手这些成员功能不受影响。",
                "The people on this list are the ones the bot's owners authorized, one list for the whole bot:\n• In a group an owner created they operate the bot: the private settings panel, the group's commands and words (ban, mute, warn, opening and closing the group…), its whitelist and moderator list.\n• In anyone else's group, that group must make them an administrator first.\n• Only the owners change the list; off it, someone operates nothing anywhere, at once.\n\n<b>Once listed, make them a Telegram administrator in each group yourself.</b> The bot never bans, removes or mutes anyone on the list, in any group; but the rules spare administrators only: otherwise banned words and the AI review still remove their messages and warn them. Tap a name to see where they are not an administrator yet.\n\nTo add or remove: reply to their message in a group with <code>/addadmin</code> (<code>/deladmin</code> removes; <code>/addadmin @username</code> works too), or edit the list here. What members use for themselves (check-in, points, lotteries, lookups, the AI assistant) is not affected.",
            ),
            tr("名單", "名单", "List"),
            listed.len()
        );
        if listed.is_empty() {
            text.push_str(&format!(
                "\n{}",
                tr(
                    "（空：只有業主能操作）",
                    "（空：只有业主能操作）",
                    "(empty: the owners only)",
                )
            ));
        }
        let mut buttons = vec![];
        for user in &listed {
            let name = known_name(self, *user).await?;
            // Shortened, so a hundred of the longest names still fit one
            // message; the id tells them apart.
            text.push_str(&format!(
                "\n• {} <code>{user}</code>",
                escape_html(&ui::short(&name, 20))
            ));
            if owner {
                buttons.push(ui::button(
                    format!("👤 {}", ui::short(&name, 16)),
                    format!("ops:{back}:who:{user}"),
                ));
            }
        }
        let mut rows: Vec<Vec<serde_json::Value>> =
            buttons.chunks(2).map(|pair| pair.to_vec()).collect();
        if owner {
            rows.push(vec![emoji::button(
                "edit",
                tr("編輯名單", "编辑名单", "Edit the list"),
                format!("ops:{back}:set"),
            )]);
            // 解除 (10-26): the owners' amnesty, beside the people they list.
            rows.push(vec![super::amnesty::button(language)]);
        } else {
            text.push_str(&format!(
                "\n\n{}",
                tr(
                    "只有業主可以修改這份名單。",
                    "只有业主可以修改这份名单。",
                    "Only the bot's owners change this list.",
                )
            ));
        }
        // Back to the group's 控制權限 it was opened from; a channel has no
        // such page, and goes back to its panel. From `/admins`, nowhere.
        if back != 0 {
            let channel = self.chat_overview(back).await?.0["type"] == "channel";
            rows.push(vec![if channel {
                ui::group_back(language, back)
            } else {
                ui::button(
                    format!("« {}", ui::text(language, "back")),
                    format!("perm:{back}"),
                )
            }]);
        }
        Ok(ui::menu(destination, text, rows))
    }
    /// Where each chat of the bot stands for listed member `user`, asked
    /// of the platform now (one question a chat, at most
    /// [`MAX_CHECKED_CHATS`]). A chat the platform will not say about is
    /// `unknown`; a rate limit or a lost connection fails, to be tried again.
    pub(crate) async fn operator_seats(&self, user: i64) -> Result<Seats> {
        let owners = standing::owners(&self.db, &self.tenant).await?;
        let chats: Vec<(i64, String)> = sqlx::query_as(&self.db.sql(
            "SELECT chat_id,title FROM chats WHERE tenant=? AND active=1 ORDER BY title,chat_id LIMIT ?",
        ))
        .bind(&self.tenant)
        .bind(MAX_CHECKED_CHATS + 1)
        .fetch_all(&self.db.pool)
        .await?;
        let mut seats = Seats {
            more: chats.len() as i64 > MAX_CHECKED_CHATS,
            ..Seats::default()
        };
        let chats: Vec<(i64, String)> = chats
            .into_iter()
            .take(MAX_CHECKED_CHATS as usize)
            .filter(|(chat, _)| self.access.chat(*chat))
            .collect();
        // One question a chat: its administrators name its creator too.
        let asked = futures_util::future::join_all(chats.iter().map(|(chat, _)| {
            self.api
                .call("getChatAdministrators", json!({"chat_id":chat}))
        }))
        .await;
        for (chat, answer) in chats.into_iter().zip(asked) {
            let list = match answer {
                Ok(admins) => {
                    let admins = admins.as_array().cloned().unwrap_or_default();
                    let is = |who: i64| {
                        admins.iter().any(|a| {
                            a["user"]["id"].as_i64() == Some(who)
                                && permission::allowed(a, Permission::Manage)
                        })
                    };
                    let owned = admins.iter().any(|a| {
                        a["status"] == "creator"
                            && a["user"]["id"]
                                .as_i64()
                                .is_some_and(|id| owners.contains(&id))
                    });
                    if is(user) {
                        &mut seats.administers
                    } else if owned {
                        &mut seats.owners_only
                    } else {
                        &mut seats.outside
                    }
                }
                Err(error) if error.refused() => &mut seats.unknown,
                Err(error) => return Err(error.into()),
            };
            list.push(chat);
        }
        Ok(seats)
    }
    /// One listed member's page, the owners' own: where they administer and
    /// where that is still to do, group by group, as the platform says now.
    /// The bot makes nobody an administrator: this is what the owner goes
    /// by when they do.
    async fn operator_page(
        &self,
        back: i64,
        user: i64,
        destination: i64,
        language: &str,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let seats = self.operator_seats(user).await?;
        let titles = |chats: &[(i64, String)]| -> Vec<String> {
            chats
                .iter()
                .map(|(_, title)| escape_html(&ui::short(title, 16)))
                .collect()
        };
        let (administers, owners_only, outside, unknown) = (
            titles(&seats.administers),
            titles(&seats.owners_only),
            titles(&seats.outside),
            titles(&seats.unknown),
        );
        let more = seats.more;
        let name = known_name(self, user).await?;
        let mut text = format!(
            "👤 <b>{}</b> <code>{user}</code>",
            escape_html(&ui::short(&name, 30))
        );
        let comma = tr("、", "、", ", ");
        let mut part = |icon: &str, heading: &str, titles: &[String], note: &str| {
            if titles.is_empty() {
                return;
            }
            text.push_str(&format!(
                "\n\n{icon} <b>{heading}</b>（{}）：{}",
                titles.len(),
                titles.join(comma)
            ));
            if !note.is_empty() {
                text.push_str(&format!("\n{note}"));
            }
        };
        part(
            "✅",
            tr("已是管理員", "已是管理员", "An administrator"),
            &administers,
            "",
        );
        part(
            "⚠️",
            tr(
                "業主的群，還不是管理員",
                "业主的群，还不是管理员",
                "An owner's group, not an administrator yet",
            ),
            &owners_only,
            tr(
                "他在這些群可以操作機器人，但規則不會放過他（違禁詞、AI 審核照樣刪訊息、記警告；封禁、踢出、禁言不會發生）。請到群裡手動把他設為管理員。",
                "他在这些群可以操作机器人，但规则不会放过他（违禁词、AI 审核照样删消息、记警告；封禁、踢出、禁言不会发生）。请到群里手动把他设为管理员。",
                "They operate the bot here, but the rules still take them for a member (their messages removed, warnings counted; never banned, removed or muted). Make them an administrator in the group yourself.",
            ),
        );
        part(
            "⛔",
            tr(
                "別人建的群，還不是管理員",
                "别人建的群，还不是管理员",
                "Someone else's group, not an administrator",
            ),
            &outside,
            tr(
                "要那個群的群主把他設為管理員，他才能在那裡操作機器人。",
                "要那个群的群主把他设为管理员，他才能在那里操作机器人。",
                "That group's owner must make them an administrator before they operate the bot there.",
            ),
        );
        part(
            "❔",
            tr("查不到", "查不到", "Not known"),
            &unknown,
            tr(
                "機器人在這些群不是管理員，或已經不在群裡。",
                "机器人在这些群不是管理员，或已经不在群里。",
                "The bot is no administrator there, or is out of the group.",
            ),
        );
        if administers.is_empty()
            && owners_only.is_empty()
            && outside.is_empty()
            && unknown.is_empty()
        {
            text.push_str(&format!(
                "\n\n{}",
                tr(
                    "機器人目前沒有服務中的群。",
                    "机器人目前没有服务中的群。",
                    "The bot serves no group yet.",
                )
            ));
        }
        if more {
            text.push_str(&format!(
                "\n\n{}",
                tr(
                    "群太多，只列出前 40 個。",
                    "群太多，只列出前 40 个。",
                    "Too many chats: the first 40 are shown.",
                )
            ));
        }
        Ok(ui::menu(
            destination,
            text,
            vec![
                vec![ui::button(
                    format!("🗑 {}", tr("移出名單", "移出名单", "Remove from the list")),
                    format!("ops:{back}:rm:{user}"),
                )],
                vec![ui::button(
                    format!("« {}", ui::text(language, "back")),
                    format!("ops:{back}"),
                )],
            ],
        ))
    }
    pub(super) async fn operators_callback(
        &self,
        callback: &Callback,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let actor = callback.from.id;
        self.db.save_user(&self.tenant, &callback.from).await?;
        let (language, _) = self.db.preferences(&self.tenant, actor).await?;
        let tr = |tw, cn, en| lang::choose(&language, tw, cn, en);
        // The page lives in the actor's private chat.
        let destination = actor;
        let parts: Vec<&str> = callback.data.split(':').collect();
        let part = |i: usize| parts.get(i).copied().context("按鈕資料無效。");
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        // A button of 跨群管理's page (before 10-10): the list, which is what
        // that page pointed at.
        if parts.first() == Some(&"osd") {
            require_owner(self, actor).await?;
            settings::cancel(&self.db, &self.tenant, actor).await?;
            effects.push(
                self.operators_page(0, actor, destination, &language, None)
                    .await?,
            );
            return Ok(effects);
        }
        // ops:<back> | set | who:<user> | rm:<user>
        let back: i64 = part(1)?.parse()?;
        match parts.get(2).copied() {
            None => {
                ensure!(
                    self.views_operators(back, actor, at).await?,
                    "只有業主和業主授權的人可以操作機器人。"
                );
                settings::cancel(&self.db, &self.tenant, actor).await?;
                effects.push(
                    self.operators_page(back, actor, destination, &language, None)
                        .await?,
                );
            }
            Some("who") => {
                require_owner(self, actor).await?;
                let user: i64 = part(3)?.parse().context("按鈕資料無效。")?;
                settings::cancel(&self.db, &self.tenant, actor).await?;
                effects.push(
                    self.operator_page(back, user, destination, &language)
                        .await?,
                );
            }
            Some("set") => {
                require_owner(self, actor).await?;
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    actor,
                    &settings::Session {
                        chat: back,
                        module: SESSION.into(),
                        field: "list".into(),
                        origin: None,
                        sub: None,
                    },
                    at,
                )
                .await?;
                effects.push(ui::menu(
                    destination,
                    format!(
                        "{} <b>{}</b>\n\n{}",
                        emoji::text("edit"),
                        tr("編輯授權名單", "编辑授权名单", "Edit the list"),
                        tr(
                            "每行一個：<code>@用戶名</code> 或 <code>用戶ID</code> 加入名單，前面加 <code>-</code> 移出名單，例如：\n<code>@someone</code>\n<code>123456789</code>\n<code>-@someone</code>\n\n用 @用戶名 時，對方要先在有機器人的群裡發過言；找不到時請改用用戶ID。名單最多 100 人。",
                            "每行一个：<code>@用户名</code> 或 <code>用户ID</code> 加入名单，前面加 <code>-</code> 移出名单，例如：\n<code>@someone</code>\n<code>123456789</code>\n<code>-@someone</code>\n\n用 @用户名 时，对方要先在有机器人的群里发过言；找不到时请改用用户ID。名单最多 100 人。",
                            "One per line: <code>@username</code> or <code>user_id</code> adds to the list, a leading <code>-</code> removes, e.g.:\n<code>@someone</code>\n<code>123456789</code>\n<code>-@someone</code>\n\nAn @username works once the bot has seen them post; otherwise use the user id. The list holds at most 100.",
                        )
                    ),
                    vec![vec![ui::button(
                        format!("« {}", ui::text(&language, "back")),
                        format!("ops:{back}"),
                    )]],
                ));
            }
            Some("rm") => {
                require_owner(self, actor).await?;
                let user: i64 = part(3)?.parse().context("按鈕資料無效。")?;
                let removed = self.remove_operator(actor, user).await?;
                settings::cancel(&self.db, &self.tenant, actor).await?;
                let notice = if removed {
                    format!(
                        "✅ {} {}\n{}",
                        tr("已移出名單：", "已移出名单：", "Removed from the list:"),
                        escape_html(&known_name(self, user).await?),
                        tr(
                            "他已經不能操作機器人。他在各群的 Telegram 管理員身份不會跟著取消，要的話請到群裡手動取消。",
                            "他已经不能操作机器人。他在各群的 Telegram 管理员身份不会跟着取消，要的话请到群里手动取消。",
                            "They no longer operate the bot. Being a Telegram administrator of a group is not taken with it: remove that in the group yourself if you mean to.",
                        )
                    )
                } else {
                    format!(
                        "⚠️ {}",
                        tr(
                            "這位成員已經不在名單裡了。",
                            "这位成员已经不在名单里了。",
                            "This member is not on the list any more.",
                        )
                    )
                };
                effects.push(
                    self.operators_page(back, actor, destination, &language, Some(&notice))
                        .await?,
                );
            }
            _ => bail!("按鈕資料無效。"),
        }
        Ok(effects)
    }
    /// The list's typed lines: `@name` or an id adds, a leading `-` removes.
    pub(super) async fn operators_input(
        &self,
        session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let actor = message.from.as_ref().context("缺少操作者。")?.id;
        let back = session.chat;
        let (language, _) = self.db.preferences(&self.tenant, actor).await?;
        let destination = message.chat.id;
        // Asked at every change: the owners only.
        require_owner(self, actor).await?;
        let entries = entries_of(&message.text());
        if entries.is_empty() {
            return Ok(vec![Effect::message(
                destination,
                lang::choose(
                    &language,
                    "請發送 @用戶名 或用戶ID，每行一個；前面加 - 表示移出。",
                    "请发送 @用户名 或用户ID，每行一个；前面加 - 表示移出。",
                    "Send @usernames or user ids, one per line; a leading - removes.",
                ),
            )]);
        }
        ensure!(entries.len() <= MAX_LIST_LINES, "一次最多處理 100 個。");
        let panel = self
            .apply_operators(back, destination, &language, actor, &entries, at)
            .await?;
        settings::cancel(&self.db, &self.tenant, actor).await?;
        Ok(vec![panel])
    }
    /// Apply entries of the list one by one (`@name` or an id adds, a
    /// leading `-` removes), on record as one change; what they did. The
    /// owners' alone: the caller asks (`require_owner`).
    pub(crate) async fn apply_operator_entries(
        &self,
        actor: i64,
        entries: &[String],
        at: i64,
    ) -> Result<Applied> {
        let mut applied = Applied::default();
        for entry in entries {
            let (remove_it, who) = match entry.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, entry.as_str()),
            };
            let id = match who.strip_prefix('@') {
                Some(name) if !name.is_empty() => {
                    mentions::resolve(&self.db, &self.tenant, Target::Username(name.into()))
                        .await?
                        .map(|u| u.id)
                }
                Some(_) => None,
                None => who.parse::<i64>().ok(),
            }
            .filter(|id| *id > 0 && !sender::SERVICE_ACCOUNTS.contains(id) && *id != self.bot_id);
            let Some(id) = id else {
                applied.unknown.push(entry.clone());
                continue;
            };
            if remove_it {
                if remove(&self.db, &self.tenant, id).await? {
                    applied.removed.push(id);
                }
            } else {
                match add(&self.db, &self.tenant, id, actor, at).await {
                    Ok(true) => applied.added.push(id),
                    Ok(false) => {}
                    Err(error) if error.is::<ListFull>() => applied.full.push(entry.clone()),
                    Err(error) => return Err(error),
                }
            }
        }
        if !applied.added.is_empty() || !applied.removed.is_empty() {
            self.db
                .audit(
                    &place(&self.tenant),
                    actor,
                    "operators_changed",
                    &json!({"added":applied.added,"removed":applied.removed}),
                )
                .await?;
        }
        Ok(applied)
    }
    /// Take `user` off the list, on record; false when not listed. The
    /// owners' alone: the caller asks (`require_owner`).
    pub(crate) async fn remove_operator(&self, actor: i64, user: i64) -> Result<bool> {
        let removed = remove(&self.db, &self.tenant, user).await?;
        if removed {
            self.db
                .audit(
                    &place(&self.tenant),
                    actor,
                    "operators_changed",
                    &json!({"added":[],"removed":[user]}),
                )
                .await?;
        }
        Ok(removed)
    }
    /// Apply typed entries one by one and show the list headed by what they did.
    async fn apply_operators(
        &self,
        back: i64,
        destination: i64,
        language: &str,
        actor: i64,
        entries: &[String],
        at: i64,
    ) -> Result<Effect> {
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let Applied {
            added,
            removed,
            unknown,
            full,
        } = self.apply_operator_entries(actor, entries, at).await?;
        let mut notice = match language {
            "en" => format!("✅ {} added, {} removed", added.len(), removed.len()),
            _ => format!("✅ 已加入 {} 人、移出 {} 人", added.len(), removed.len()),
        };
        if !added.is_empty() {
            notice.push_str(&format!(
                "\n{}",
                tr(
                    "請到每個群手動把新加入的人設為管理員；點名字可以看還差哪些群。",
                    "请到每个群手动把新加入的人设为管理员；点名字可以看还差哪些群。",
                    "Make the people you added administrators in each group yourself; tap a name to see where that is still to do.",
                )
            ));
        }
        if !unknown.is_empty() {
            notice.push_str(&format!(
                "\n⚠️ {}{}",
                tr(
                    "找不到（@用戶名要對方先在有機器人的群裡發過言；也可以改填用戶ID）：",
                    "找不到（@用户名要对方先在有机器人的群里发过言；也可以改填用户ID）：",
                    "Not found (an @username needs them to have posted where the bot is; or use the user id): ",
                ),
                escape_html(&ui::short(&unknown.join("、"), 200))
            ));
        }
        if !full.is_empty() {
            notice.push_str(&format!(
                "\n⚠️ {}{}",
                tr(
                    "名單已滿 100 人，沒有加入：",
                    "名单已满 100 人，没有加入：",
                    "The list is full (100); not added: ",
                ),
                escape_html(&ui::short(&full.join("、"), 200))
            ));
        }
        self.operators_page(back, actor, destination, language, Some(&notice))
            .await
    }
    /// `/addadmin` and `/deladmin` in a group: the member replied to, or the
    /// one named (`@name`, a text mention, or an id), onto or off the bot's
    /// list. Only an owner; a refusal is explained, briefly, to whoever
    /// could otherwise act here (an administrator or someone listed), and
    /// anyone else gets nothing, as for the other commands.
    pub(super) async fn operators_command(
        &self,
        message: &Message,
        command: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        ensure!(message.chat.is_group(), "請在群組內使用這個指令。");
        let actor = message.from.as_ref().context("缺少操作者。")?.id;
        let chat = message.chat.id;
        self.require_scope(chat).await?;
        let language = lang::default_language();
        let tr = |tw, cn, en| lang::choose(&language, tw, cn, en);
        let explain = |text: &str| brief(chat, text).map(|effect| vec![effect]);
        if !self.owned_by(actor).await? {
            let answered = self.sender_is_admin(chat, actor, at).await?
                || listed(&self.db, &self.tenant, actor).await?;
            return if answered {
                explain(tr(
                    "只有業主可以增刪授權名單。",
                    "只有业主可以增删授权名单。",
                    "Only the bot's owners change the authorized list.",
                ))
            } else {
                Ok(vec![])
            };
        }
        let add_it = command == "/addadmin";
        // Replied to, or named in the command.
        let replied = message.reply_to_message.as_deref().and_then(sender::of);
        let named = message
            .entities
            .iter()
            .find(|e| matches!(e["type"].as_str(), Some("mention" | "text_mention")))
            .and_then(|entity| mentions::mention_of(entity, &message.text()));
        let target = match (named, replied) {
            (Some(target), _) => {
                let unknown = match &target {
                    Target::Username(name) => format!("@{name}"),
                    Target::User(user) => user.id.to_string(),
                };
                match mentions::resolve(&self.db, &self.tenant, target).await? {
                    Some(user) => Some(user),
                    None => {
                        return explain(&match language.as_str() {
                            "en" => format!(
                                "{unknown} was not found: the bot must have seen them post here. Reply to their message or use the user id."
                            ),
                            "zh-CN" => format!(
                                "找不到 {unknown}：机器人要先看过他在群里发言。也可以回复他的消息或改用用户ID。"
                            ),
                            _ => format!(
                                "找不到 {unknown}：機器人要先看過他在群裡發言。也可以回覆他的訊息或改用用戶ID。"
                            ),
                        });
                    }
                }
            }
            (None, Some(sender::Sender::User(user))) => Some(user),
            (None, Some(_)) => {
                return explain(tr(
                    "只能授權成員本人，頻道身分、匿名管理員與系統帳號不行。",
                    "只能授权成员本人，频道身份、匿名管理员与系统账号不行。",
                    "Only a member can be listed, not a channel identity, an anonymous administrator or a system account.",
                ));
            }
            (None, None) => None,
        };
        let target = match target {
            Some(user) => user,
            None => {
                // By number: `/addadmin 123456789`.
                let id = message
                    .text()
                    .split_whitespace()
                    .nth(1)
                    .and_then(|id| id.parse::<i64>().ok())
                    .filter(|id| *id > 0);
                let Some(id) = id else {
                    return explain(tr(
                        "請回覆對方的訊息，或寫 /addadmin @用戶名（/deladmin 同樣用法）。",
                        "请回复对方的消息，或写 /addadmin @用户名（/deladmin 同样用法）。",
                        "Reply to their message, or write /addadmin @username (the same for /deladmin).",
                    ));
                };
                User {
                    id,
                    first_name: id.to_string(),
                    ..Default::default()
                }
            }
        };
        if target.is_bot
            || target.id == self.bot_id
            || sender::SERVICE_ACCOUNTS.contains(&target.id)
        {
            return explain(tr(
                "只能授權成員本人，機器人與系統帳號不行。",
                "只能授权成员本人，机器人与系统账号不行。",
                "Only a member can be listed, not a bot or a system account.",
            ));
        }
        if target.id == actor {
            return explain(tr(
                "業主本來就可以操作機器人，不用加入名單。",
                "业主本来就可以操作机器人，不用加入名单。",
                "An owner may always operate the bot; no need to list them.",
            ));
        }
        let name = known_name(self, target.id).await?;
        let home = place(&self.tenant);
        let mut text = if add_it {
            match add(&self.db, &self.tenant, target.id, actor, at).await {
                Ok(true) => {
                    self.db
                        .audit(
                            &home,
                            actor,
                            "operators_changed",
                            &json!({"added":[target.id],"removed":[],"in":chat}),
                        )
                        .await?;
                    match language.as_str() {
                        "en" => format!(
                            "✅ {name} is on the authorized list: they operate the bot in the owners' groups."
                        ),
                        "zh-CN" => {
                            format!("✅ 已把 {name} 加入授权名单：业主建的每个群他都能操作机器人。")
                        }
                        _ => {
                            format!("✅ 已把 {name} 加入授權名單：業主建的每個群他都能操作機器人。")
                        }
                    }
                }
                Ok(false) => match language.as_str() {
                    "en" => format!("{name} is already on the list."),
                    "zh-CN" => format!("{name} 已经在授权名单里。"),
                    _ => format!("{name} 已經在授權名單裡。"),
                },
                Err(error) if error.is::<ListFull>() => tr(
                    "授權名單已滿 100 人，沒有加入。",
                    "授权名单已满 100 人，没有加入。",
                    "The list is full (100); nobody was added.",
                )
                .to_owned(),
                Err(error) => return Err(error),
            }
        } else if remove(&self.db, &self.tenant, target.id).await? {
            self.db
                .audit(
                    &home,
                    actor,
                    "operators_changed",
                    &json!({"added":[],"removed":[target.id],"in":chat}),
                )
                .await?;
            match language.as_str() {
                "en" => format!(
                    "✅ {name} is off the authorized list and operates the bot nowhere. Being an administrator here is not taken with it."
                ),
                "zh-CN" => format!(
                    "✅ 已把 {name} 移出授权名单，他在所有群都不能再操作机器人。Telegram 管理员身份不会跟着取消，要的话请手动取消。"
                ),
                _ => format!(
                    "✅ 已把 {name} 移出授權名單，他在所有群都不能再操作機器人。Telegram 管理員身份不會跟著取消，要的話請手動取消。"
                ),
            }
        } else {
            match language.as_str() {
                "en" => format!("{name} is not on the list."),
                "zh-CN" => format!("{name} 不在授权名单里。"),
                _ => format!("{name} 不在授權名單裡。"),
            }
        };
        // Listed, and no administrator of this group: the rules still take
        // them for a member here. Said where the owner is looking; someone
        // the platform does not know here is no administrator either.
        if add_it
            && listed(&self.db, &self.tenant, target.id).await?
            && !self
                .sender_is_admin(chat, target.id, at)
                .await
                .unwrap_or(false)
        {
            text.push_str(tr(
                "\n他在本群還不是管理員：請手動把他設為管理員，規則才不會刪他的訊息、記他警告（封禁、踢出、禁言本來就不會）。",
                "\n他在本群还不是管理员：请手动把他设为管理员，规则才不会删他的消息、记他警告（封禁、踢出、禁言本来就不会）。",
                "\nThey are not an administrator of this group yet: make them one yourself, or the rules still remove their messages and warn them (they are never banned, removed or muted).",
            ));
        }
        explain(&escape_html(&text))
    }
}
/// Whether a group message's sender may operate the bot
/// ([`Engine::authorized`]), asked at most once per message and only once a
/// word or command needs it: most messages never ask.
pub struct Authorization<'a> {
    engine: &'a Engine,
    chat: i64,
    user: i64,
    at: i64,
    known: Option<bool>,
}
impl<'a> Authorization<'a> {
    pub fn new(engine: &'a Engine, chat: i64, user: i64, at: i64) -> Self {
        Self {
            engine,
            chat,
            user,
            at,
            known: None,
        }
    }
    pub async fn get(&mut self) -> Result<bool> {
        if let Some(known) = self.known {
            return Ok(known);
        }
        let known = self
            .engine
            .authorized(self.chat, self.user, self.at)
            .await?;
        self.known = Some(known);
        Ok(known)
    }
}
