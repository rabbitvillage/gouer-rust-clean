//! 人群權限分組 (10-10, the user: 「目前的架構混雜了大量的特例與不統一，這很
//! 危險」; Docs/design/人群權限分組-模型-20261010.md): who someone is to this
//! bot is answered here, for every module. Three questions, each with its
//! own source:
//!
//! - 操作權 (may they operate the bot here: the panel, the commands and
//!   words, the lists) comes from the bot's owners ([`standing`]), and
//!   (11-11) from having created the group: 「每個人都可以是自己的群主，
//!   但是業主比群主更高一階」. A group's creator operates it as the 授權名單
//!   does; its other administrators get nothing from the platform's record.
//!   (10-10 to 11-11: 「外人群主一率不允許操作，除非他被加進第二群名單」.)
//! - 豁免權 (do the member rules spare them) is the platform's record, any
//!   administrator of the group, and the group's 白名單 rule by rule
//!   ([`spared`]).
//! - 保護權 (may a word or command act on them) is the platform's record
//!   too (`permission::ensure_target`), as it was; and since 10-26 the
//!   owners and the 授權名單 are never banned, removed or muted, in any
//!   group, by hand or by rule (`moderation::protection`).
//!
//! Who is who:
//! - 工程師 (GOUER_ENGINEER_USERS): everything, on this bot and on every
//!   clone, to find and reproduce what goes wrong. Named in no page.
//! - 原委者 (GOUER_PRINCIPAL_USERS; the deployment's owners where it names
//!   none): the advertising of every bot here (/ads) and what clones cost
//!   (/trc20). Nothing in a buyer's groups.
//! - 第一組 業主 ([`owners`]): on the deployment's own bot its owners
//!   (GOUER_OWNER_USERS); on a clone its buyer. In every group their bot
//!   serves they operate it, whoever created the group and whether they
//!   are in it or not (the panel reaches a group from the private chat).
//! - 第二組 業主授權的管理員 (授權名單, `operators`): one list for the whole
//!   bot, the owners' alone to change. In a group an owner created they
//!   operate the bot as the owners do, but for that list.
//! - 第四組: the same people in a group nobody of the owners created, once
//!   that group made them an administrator. The group's consent is that,
//!   and the bot's own rights there.
//! - 群主 (11-11): whoever created a group, in that group alone, as 第二組
//!   (everything but the owners' own). The owners stay a step above.
//! - 第三組 白名單: no right to operate; the rules the group chose pass
//!   them by.
//!
//! Rules spare an owner or someone listed only as the platform has them: an
//! administrator is spared, a plain member is not (「不是自己的地盤不撒野」):
//! their messages go and their warnings count, though they are never banned,
//! removed or muted (10-26).
//! So the owners make their people administrators themselves, group by
//! group; the bot only says where that is still to do (`operators`).
//!
//! A bot nobody owns (a deployment that names no owner) is each group's
//! creator's, group by group: they stand as its owner there, and nobody is
//! listed.
use super::{
    api::BotApi,
    engine::Engine,
    operators,
    permission::{self, LookupCache, Permission},
};
use crate::{db::Database, moderation::rules::CleanupSettings};
use anyhow::Result;
use serde_json::{Value, json};

/// Where someone stands in a group, as far as operating the bot goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// 第一組 (or an engineer): everything here, the owners' own included.
    Owner,
    /// 第二組 in a group an owner created, 第四組 in any other: everything
    /// but what is the owners' own (授權名單, and the door where the group
    /// keeps it to them).
    Manager,
}

/// A list of user ids from the environment: comma-separated, and none at
/// all when any entry is not one, so a typo never hands a page to someone
/// else. Read at each use: a changed setting needs no restart of the check.
fn ids(name: &str) -> Option<Vec<i64>> {
    crate::config::optional(name).map(|text| super::ads::parse_owners(&text))
}
/// The owners of the deployment's own bot (GOUER_OWNER_USERS).
pub fn main_owners() -> Vec<i64> {
    ids("GOUER_OWNER_USERS").unwrap_or_default()
}
/// 工程師 (GOUER_ENGINEER_USERS).
pub fn engineers() -> Vec<i64> {
    ids("GOUER_ENGINEER_USERS").unwrap_or_default()
}
pub fn is_engineer(user: i64) -> bool {
    engineers().contains(&user)
}
/// 原委者 (GOUER_PRINCIPAL_USERS). A deployment that names none is its
/// owners'; one that names them wrongly is nobody's.
pub fn principals() -> Vec<i64> {
    ids("GOUER_PRINCIPAL_USERS").unwrap_or_else(main_owners)
}
/// 原委者, or an engineer: the advertising and what clones cost.
pub fn is_principal(user: i64) -> bool {
    is_engineer(user) || principals().contains(&user)
}
/// Everyone the deployment itself names, each once: who hears what all of
/// them should (the receiving address changed).
pub fn deployment_people() -> Vec<i64> {
    let mut people = main_owners();
    for user in principals().into_iter().chain(engineers()) {
        if !people.contains(&user) {
            people.push(user);
        }
    }
    people
}
/// Whether `user` has a clone of their own without paying: the people the
/// deployment names.
pub fn clones_freely(user: i64) -> bool {
    deployment_people().contains(&user)
}
/// 第一組 of `tenant`: a clone's buyer; on the deployment's own bot, its
/// owners. A clone is its buyer's alone: the deployment's owners are nobody
/// there.
pub async fn owners(db: &Database, tenant: &str) -> Result<Vec<i64>> {
    Ok(match db.clone_buyer(tenant).await? {
        Some(buyer) => vec![buyer],
        None => main_owners(),
    })
}
/// One of `tenant`'s owners, or an engineer: the bot-wide pages of an owner
/// (/ai, /admins).
pub async fn is_owner(db: &Database, tenant: &str, user: i64) -> Result<bool> {
    Ok(is_engineer(user) || owners(db, tenant).await?.contains(&user))
}

/// The private commands that are `user`'s on `tenant`'s bot, in the order
/// the menu and /help show them: /ads is 原委者's on every bot; /trc20 too,
/// on the deployment's own (a clone sells no clones); /ai and /admins are
/// the bot's owners'. An engineer has them all.
pub async fn private_commands(db: &Database, tenant: &str, user: i64) -> Result<Vec<&'static str>> {
    let principal = is_principal(user);
    let owner = is_owner(db, tenant, user).await?;
    let mut commands = vec![];
    if principal {
        commands.push("ads");
    }
    if owner {
        commands.push("ai");
    }
    if principal && db.clone_buyer(tenant).await?.is_none() {
        commands.push("trc20");
    }
    if owner {
        commands.push("admins");
        // 廣播 (10-19): the bot's owners write to the people who enabled
        // it; on a clone, its buyer to their own.
        commands.push("broadcast");
        // 解除 (10-26): one member's bans and mutes lifted in every group.
        commands.push("amnesty");
    }
    // 網頁後台 (10-20): where this bot has one. Anyone may send /web; the
    // owners have it in their menu.
    if owner && crate::dashboard::serves(tenant) {
        commands.push("web");
    }
    Ok(commands)
}

/// The /help line of [`private_commands`], in the reader's language.
pub fn private_help(language: &str, commands: &[&str]) -> String {
    let t = |tw, cn, en| super::lang::choose(language, tw, cn, en);
    let items: Vec<&str> = commands
        .iter()
        .map(|command| match *command {
            "ads" => t("/ads 廣告管理", "/ads 广告管理", "/ads advertising"),
            "ai" => t("/ai AI 服務", "/ai AI 服务", "/ai AI service"),
            "trc20" => t(
                "/trc20 付費克隆收款",
                "/trc20 付费克隆收款",
                "/trc20 paid cloning",
            ),
            "broadcast" => t(
                "/broadcast 廣播給啟用人",
                "/broadcast 广播给启用人",
                "/broadcast broadcast to activators",
            ),
            "web" => t("/web 網頁後台", "/web 网页后台", "/web web dashboard"),
            "amnesty" => t(
                "/amnesty 解除（特赦）",
                "/amnesty 解除（特赦）",
                "/amnesty amnesty",
            ),
            _ => t(
                "/admins 授權名單",
                "/admins 授权名单",
                "/admins authorized list",
            ),
        })
        .collect();
    format!(
        "{}{}{}",
        t("【業主】", "【业主】", "[Owners] "),
        items.join(t("、", "、", ", ")),
        t("（私聊）", "（私聊）", " (private chat)")
    )
}

/// `user`'s record in `chat`: the one `cache` holds while a view opens,
/// else asked live. `None` when the platform will not say (the bot is out
/// of that group); a rate limit or a lost connection still fails, to be
/// tried again.
async fn record(
    api: &dyn BotApi,
    cache: Option<(&LookupCache, i64)>,
    chat: i64,
    user: i64,
) -> Result<Option<Value>> {
    if let Some((cache, at)) = cache
        && let Some(member) = cache.member(chat, user, at)
    {
        return Ok(Some(member));
    }
    match api
        .call("getChatMember", json!({"chat_id":chat,"user_id":user}))
        .await
    {
        Ok(member) => {
            if let Some((cache, at)) = cache {
                cache.put_member(chat, user, member.clone(), at);
            }
            Ok(Some(member))
        }
        Err(error) if error.refused() => Ok(None),
        Err(error) => Err(error.into()),
    }
}
/// Whether one of `owners` created `chat`. Who created a group is the
/// platform's to say: stored owner IDs are never authority.
async fn created_by_one_of(
    api: &dyn BotApi,
    cache: Option<(&LookupCache, i64)>,
    chat: i64,
    owners: &[i64],
) -> Result<bool> {
    for owner in owners {
        if record(api, cache, chat, *owner)
            .await?
            .is_some_and(|member| member["status"] == "creator")
        {
            return Ok(true);
        }
    }
    Ok(false)
}
/// Where `user` stands in `chat` of `tenant`'s bot; `None` for anyone the
/// owners gave nothing. Asked live unless `cache` is given (a view opening,
/// a word said). Most members are on no list: they cost two small
/// questions of the database, and one of the platform (are they the
/// group's creator; the cache answers it where given).
pub async fn standing(
    db: &Database,
    api: &dyn BotApi,
    cache: Option<(&LookupCache, i64)>,
    tenant: &str,
    chat: i64,
    user: i64,
) -> Result<Option<Standing>> {
    if user <= 0 || chat >= 0 {
        return Ok(None);
    }
    if is_engineer(user) {
        return Ok(Some(Standing::Owner));
    }
    let owners = owners(db, tenant).await?;
    if owners.contains(&user) {
        return Ok(Some(Standing::Owner));
    }
    if owners.is_empty() {
        // Nobody owns this bot: the group is its creator's.
        return Ok(record(api, cache, chat, user)
            .await?
            .is_some_and(|member| member["status"] == "creator")
            .then_some(Standing::Owner));
    }
    if !operators::listed(db, tenant, user).await? {
        // 群主 (11-11, the user: 「每個人都可以是自己的群主，但是業主比群主
        // 更高一階」): whoever created the group stands there as the 授權名單
        // does, and binds it; the owners stay above them. Its creator only,
        // not the administrators they make.
        return Ok(record(api, cache, chat, user)
            .await?
            .is_some_and(|member| member["status"] == "creator")
            .then_some(Standing::Manager));
    }
    // An administrator here: 第四組 where nobody of the owners created the
    // group, and 第二組 where one did, the same either way. Otherwise only
    // an owner's own group takes them.
    let administers = record(api, cache, chat, user)
        .await?
        .is_some_and(|member| permission::allowed(&member, Permission::Manage));
    Ok(
        (administers || created_by_one_of(api, cache, chat, &owners).await?)
            .then_some(Standing::Manager),
    )
}

/// A member rule the group's 白名單 may pass its members by (第三組).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// 媒體與連結清理, 連結封鎖 and the timed media deletion (the last
    /// looks at the 白名單 only: administrators' media goes too, 10-16).
    Cleanup,
    /// 表情回應上限.
    Reactions,
    /// 關群: posts while the group is closed.
    Closed,
    /// 違禁詞.
    Words,
    /// 刷屏與垃圾訊息.
    Spam,
    /// 發言檢查: the picture, the name, the channels to follow.
    Speak,
    /// 色情檢測: not looked at, at all.
    Nsfw,
    /// AI 審核.
    Ai,
}
/// Whether `rule` passes a sender by: an administrator (the group's own
/// anonymous ones included) every rule (「管理員…理論上就是該豁免一切預設
/// 限制」), someone on the group's 白名單 the rules the group chose for it.
/// 色情檢測 is the one rule that still looks at an administrator's
/// pictures, removing an explicit one without a penalty (09-30, the user:
/// 「要每张图都扫描」): only the list's own switch passes it by. 自動刪除's
/// timed media deletion asks this with no administrator (10-16).
pub fn spared(admin: bool, whitelisted: bool, cleanup: &CleanupSettings, rule: Rule) -> bool {
    (admin && rule != Rule::Nsfw) || (whitelisted && cleanup.exempts(rule))
}

impl Engine {
    /// [`standing`] of `user` in `chat`: from the short-lived member cache
    /// when `view` gives the time (a view opening, a word said), else live.
    pub async fn standing(
        &self,
        chat: i64,
        user: i64,
        view: Option<i64>,
    ) -> Result<Option<Standing>> {
        standing(
            &self.db,
            self.api.as_ref(),
            view.map(|at| (self.lookups.as_ref(), at)),
            &self.tenant,
            chat,
            user,
        )
        .await
    }
    /// Whether `user` may operate the bot in `chat`, asked live.
    pub async fn controls(&self, chat: i64, user: i64) -> Result<bool> {
        Ok(self.standing(chat, user, None).await?.is_some())
    }
    /// One of this bot's owners, or an engineer.
    pub async fn owned_by(&self, user: i64) -> Result<bool> {
        is_owner(&self.db, &self.tenant, user).await
    }
}
