//! 網頁後台「群組設定」區 (10-21, 1.1 補五十五第二階段 G): what the web page's
//! 控制權限, 白名單, 處置權限名單, 群組指令, 導入配置, 群組標籤 and 群組資訊
//! read from the bot, as data instead of a Telegram page. Every change goes
//! through the bot's own function (`set_command_shown`, `set_alias`,
//! `clear_alias`, `publish_commands`, `import_settings`, `moderators::apply`,
//! `groupcmds::set_tag`, `set_setting_from_web`, `bind_at`); opening a page
//! is a view (`require_manage_view`), as it is in Telegram.
use super::{
    broadcast,
    engine::Engine,
    groupcmds::{self, COMMANDS, GATED, GroupCommands, KEPT_FIELDS, MANAGEMENT, MODULE},
    lang,
    mentions::{self, Target},
    operators, settings,
    standing::{self, Standing},
};
use crate::{
    db::now,
    model::User,
    moderation::{ai, moderators, sender::SERVICE_ACCOUNTS},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// The most entries one request from the page names (a pasted list).
pub const MAX_ENTRIES: usize = 2000;

/// A person as the page lists them: their number, and their name and
/// @username as the bot last saw them (`null` when it never did).
pub fn person_entry(id: i64, user: Option<&User>) -> Value {
    let name = user
        .map(|u| {
            format!("{} {}", u.first_name, u.last_name)
                .trim()
                .to_owned()
        })
        .filter(|n| !n.is_empty());
    let username = user.map(|u| u.username.clone()).filter(|u| !u.is_empty());
    json!({"id": id, "name": name, "username": username})
}
/// The whitelist with `remove` taken off and then `add` put on, each
/// number once, in the order they came.
pub fn whitelist_after(current: &[i64], add: &[i64], remove: &[i64]) -> Vec<i64> {
    let removed: HashSet<i64> = remove.iter().copied().collect();
    let mut seen = HashSet::new();
    current
        .iter()
        .filter(|id| !removed.contains(id))
        .chain(add)
        .filter(|id| seen.insert(**id))
        .copied()
        .collect()
}
/// The cleanup fields a whitelist entry is passed by (`exempt_*`), as the
/// settings module lists them.
fn exempt_fields() -> Vec<&'static str> {
    settings::module("cleanup")
        .map(|m| {
            m.fields
                .iter()
                .map(|f| f.key)
                .filter(|k| k.starts_with("exempt_"))
                .collect()
        })
        .unwrap_or_default()
}

impl Engine {
    /// The people the bot has seen among `ids`, by number.
    pub(crate) async fn known_people(&self, ids: &[i64]) -> Result<HashMap<i64, User>> {
        let mut unique: Vec<i64> = ids.to_vec();
        unique.sort_unstable();
        unique.dedup();
        let mut found = HashMap::new();
        for chunk in unique.chunks(400) {
            let marks = vec!["?"; chunk.len()].join(",");
            let sql = self.db.sql(&format!(
                "SELECT user_id,body FROM users WHERE tenant=? AND user_id IN ({marks})"
            ));
            let mut query = sqlx::query_as::<_, (i64, String)>(&sql).bind(&self.tenant);
            for id in chunk {
                query = query.bind(*id);
            }
            for (id, body) in query.fetch_all(&self.db.pool).await? {
                if let Ok(user) = serde_json::from_str::<User>(&body) {
                    found.insert(id, user);
                }
            }
        }
        Ok(found)
    }
    /// `ids` as the page lists them ([`person_entry`]), in their order.
    pub(crate) async fn people_entries(&self, ids: &[i64]) -> Result<Vec<Value>> {
        let known = self.known_people(ids).await?;
        Ok(ids
            .iter()
            .map(|id| person_entry(*id, known.get(id)))
            .collect())
    }
    /// Typed people (a user number, or an @username the bot has seen
    /// posting), as numbers; the entries that name nobody it knows, and
    /// Telegram's shared accounts, apart.
    pub(crate) async fn resolve_people(
        &self,
        entries: &[String],
    ) -> Result<(Vec<i64>, Vec<String>)> {
        let mut found = vec![];
        let mut unknown = vec![];
        for entry in entries {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let id = match entry.strip_prefix('@') {
                Some(name) if !name.is_empty() => {
                    mentions::resolve(&self.db, &self.tenant, Target::Username(name.into()))
                        .await?
                        .map(|u| u.id)
                }
                Some(_) => None,
                None => entry.parse::<i64>().ok(),
            }
            .filter(|id| *id > 0 && !SERVICE_ACCOUNTS.contains(id));
            match id {
                Some(id) => found.push(id),
                None => unknown.push(entry.to_owned()),
            }
        }
        Ok((found, unknown))
    }
    /// Whether `chat` is a channel: the panel's cached lookup, else what
    /// the bot stored when it was bound.
    pub(crate) async fn is_channel(&self, chat: i64) -> bool {
        if let Ok((info, _)) = self.chat_overview(chat).await
            && let Some(kind) = info["type"].as_str()
        {
            return kind == "channel";
        }
        let stored: Option<String> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT kind FROM chats WHERE tenant=? AND chat_id=?"),
        )
        .bind(&self.tenant)
        .bind(chat)
        .fetch_optional(&self.db.pool)
        .await
        .ok()
        .flatten();
        stored.as_deref() == Some("channel")
    }

    /// 控制權限 (Page::access) as data: whether the bot has owners (a bot
    /// nobody owns is each group's creator's), where the viewer stands,
    /// the authorized list (its names, as anyone who operates the bot here
    /// may read them), and for a group its moderators, whitelist, card
    /// callers and who opens the door. A view.
    pub async fn access_overview(&self, chat: i64, actor: i64) -> Result<Value> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        let scope = self.scope(chat);
        let owned = !standing::owners(&self.db, &self.tenant).await?.is_empty();
        let viewer = match self.standing(chat, actor, Some(at)).await? {
            Some(Standing::Owner) => "owner",
            _ => "manager",
        };
        let listed = operators::list(&self.db, &self.tenant).await?;
        let operators = json!({
            "count": listed.len(),
            "max": operators::MAX_OPERATORS,
            "people": self.people_entries(&listed).await?,
            "editable": standing::is_owner(&self.db, &self.tenant, actor).await?,
        });
        let channel = self.is_channel(chat).await;
        if channel {
            return Ok(json!({
                "id": chat,
                "channel": true,
                "owned": owned,
                "viewer": viewer,
                "operators": operators,
            }));
        }
        let moderators = moderators::list(&self.db, &scope).await?;
        let cleanup = settings::current(&self.db, &scope, "cleanup").await?;
        let card = settings::current(&self.db, &scope, "card").await?;
        let linkblock = settings::current(&self.db, &scope, "linkblock").await?;
        let rules = exempt_fields();
        let exempted = rules.iter().filter(|f| cleanup[**f] == true).count();
        Ok(json!({
            "id": chat,
            "channel": false,
            "owned": owned,
            "viewer": viewer,
            "operators": operators,
            "moderators": {
                "count": moderators.len(),
                "max": moderators::MAX_MODERATORS,
            },
            "whitelist": {
                "count": cleanup["whitelist"].as_array().map_or(0, Vec::len),
                "exempted": exempted,
                "rules": rules.len(),
            },
            "card": {
                "everyone": card["everyone_calls"] == true,
                "callers": card["trigger_users"].as_array().map_or(0, Vec::len),
            },
            "door": linkblock["door_who"].as_str().unwrap_or("owner"),
        }))
    }

    /// 白名單 as data: who is on it (the number and the name the bot last
    /// saw), its two words and the rules it passes its members by. A view.
    pub async fn whitelist_view(&self, chat: i64, actor: i64) -> Result<Value> {
        self.require_manage_view(chat, actor, now()).await?;
        let cleanup = settings::current(&self.db, &self.scope(chat), "cleanup").await?;
        let ids: Vec<i64> = cleanup["whitelist"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        let rules: Vec<Value> = exempt_fields()
            .into_iter()
            .map(|f| json!({"field": f, "on": cleanup[f] == true}))
            .collect();
        Ok(json!({
            "people": self.people_entries(&ids).await?,
            "count": ids.len(),
            "words": {
                "whitelist_word": cleanup["whitelist_word"],
                "unwhitelist_word": cleanup["unwhitelist_word"],
            },
            "rules": rules,
        }))
    }
    /// The whitelist as kept now (numbers).
    pub(crate) async fn whitelist_ids(&self, chat: i64) -> Result<Vec<i64>> {
        let cleanup = settings::current(&self.db, &self.scope(chat), "cleanup").await?;
        Ok(cleanup["whitelist"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default())
    }

    /// 處置權限名單 as data: each member with who added them and when. A view.
    pub async fn moderators_view(&self, chat: i64, actor: i64) -> Result<Value> {
        self.require_manage_view(chat, actor, now()).await?;
        let entries = moderators::entries(&self.db, &self.scope(chat)).await?;
        let mut everyone: Vec<i64> = entries.iter().map(|e| e.0).collect();
        everyone.extend(entries.iter().map(|e| e.1));
        let known = self.known_people(&everyone).await?;
        let people: Vec<Value> = entries
            .iter()
            .map(|(user, by, at)| {
                let mut entry = person_entry(*user, known.get(user));
                entry["added_at"] = json!(at);
                entry["added_by"] = person_entry(*by, known.get(by));
                entry
            })
            .collect();
        Ok(json!({
            "people": people,
            "count": entries.len(),
            "max": moderators::MAX_MODERATORS,
        }))
    }

    /// 群組命令 as data: each command with its description in `language`,
    /// whether the group's menu shows it, its alias (the commands that take
    /// one), whether it is a management command, and when the menu was last
    /// published. A view.
    pub async fn commands_view(&self, chat: i64, actor: i64, language: &str) -> Result<Value> {
        self.require_manage_view(chat, actor, now()).await?;
        let scope = self.scope(chat);
        let settings: GroupCommands = self.db.settings(&scope, MODULE).await?;
        Ok(json!({
            "commands": commands_entries(&settings, language),
            "max_alias": groupcmds::MAX_ALIAS,
            "published": self.last_published(chat).await,
        }))
    }
    /// When the group's own menu was last published, and by whom (as on
    /// record); `null` when it never was or the record cannot be read.
    async fn last_published(&self, chat: i64) -> Value {
        let found: Option<(i64, i64, String)> = sqlx::query_as(&self.db.sql(
            "SELECT created_at,user_id,body FROM audit_log WHERE tenant=? AND chat_id=? AND action='group_commands_published' ORDER BY created_at DESC LIMIT 1",
        ))
        .bind(&self.tenant)
        .bind(chat)
        .fetch_optional(&self.db.pool)
        .await
        .ok()
        .flatten();
        let Some((at, user, body)) = found else {
            return Value::Null;
        };
        let by = self.db.user(&self.tenant, user).await.ok().flatten();
        let body: Value = serde_json::from_str(&body).unwrap_or_default();
        json!({
            "at": at,
            "by": person_entry(user, by.as_ref()),
            "commands": body["commands"],
        })
    }

    /// The groups 導入配置 may copy from into `chat`: the other groups (not
    /// channels) `actor` may manage, by title. A view.
    pub async fn import_sources(&self, chat: i64, actor: i64) -> Result<Vec<Value>> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        Ok(self
            .managed_groups(actor, at)
            .await?
            .into_iter()
            .filter(|(id, _)| *id != chat)
            .map(|(id, title)| json!({"id": id, "title": title}))
            .collect())
    }
    /// What 導入配置 from `source` would change in `chat`, module by module:
    /// the fields whose value would differ (the target's kept fields, and
    /// the switch of an AI module whose service is down, excepted), whether
    /// the module acts only with the delete right, and the names of the
    /// modules the bot could not run here for want of it. Both groups are
    /// views.
    pub async fn import_changes(
        &self,
        chat: i64,
        source: i64,
        actor: i64,
        language: &str,
    ) -> Result<Value> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        anyhow::ensure!(source != chat, "按鈕資料無效。");
        self.require_manage_view(source, actor, at).await?;
        let (planned, idle) = self.import_preview_for(chat, source, language).await?;
        let (service, _) = ai::service_config(&self.db, &self.tenant).await?;
        let (from, to) = (self.scope(source), self.scope(chat));
        let mut modules = vec![];
        for (module, body) in &planned {
            let kept: &[&str] = KEPT_FIELDS
                .iter()
                .find(|(m, _)| m == module)
                .map_or(&[], |(_, f)| *f);
            let gated = GATED
                .iter()
                .any(|(m, allowed)| m == module && !allowed(&service));
            let changed = match (
                settings::module(module),
                settings::current(&self.db, &from, module).await,
                settings::current(&self.db, &to, module).await,
            ) {
                (Ok(spec), Ok(after), Ok(before)) => {
                    let mut keys: Vec<String> =
                        spec.fields.iter().map(|f| f.key.to_owned()).collect();
                    for object in [&after, &before] {
                        for key in object.as_object().into_iter().flat_map(|o| o.keys()) {
                            if !keys.contains(key) {
                                keys.push(key.clone());
                            }
                        }
                    }
                    keys.into_iter()
                        .filter(|k| !(kept.contains(&k.as_str()) || (gated && k == "enabled")))
                        .filter(|k| after[k.as_str()] != before[k.as_str()])
                        .collect::<Vec<_>>()
                }
                // Not a settings module of the page's: the module as a whole.
                _ => vec![],
            };
            modules.push(json!({
                "module": module,
                "changed": changed,
                "known": settings::module(module).is_ok(),
                "needs_delete": groupcmds::needs_delete(module, body),
            }));
        }
        let title = |id: i64| {
            let db = &self.db;
            let tenant = &self.tenant;
            async move {
                let title: Option<String> = sqlx::query_scalar(
                    &db.sql("SELECT title FROM chats WHERE tenant=? AND chat_id=?"),
                )
                .bind(tenant)
                .bind(id)
                .fetch_optional(&db.pool)
                .await
                .ok()
                .flatten();
                title.unwrap_or_default()
            }
        };
        Ok(json!({
            "source": {"id": source, "title": title(source).await},
            "target": {"id": chat, "title": title(chat).await},
            "modules": modules,
            "idle": idle,
        }))
    }

    /// 群組標籤 of `chat` as data: the viewer's own tags, each with how many
    /// groups carry it and whether this one does. A view.
    pub async fn group_tags_view(&self, chat: i64, actor: i64) -> Result<Value> {
        self.require_manage_view(chat, actor, now()).await?;
        let all = groupcmds::tags(&self.db, &self.tenant, actor).await?;
        let on = groupcmds::chat_tag_ids(&self.db, &self.tenant, actor, chat).await?;
        let tags: Vec<Value> = all
            .into_iter()
            .map(|(id, name, groups)| {
                json!({"id": id, "name": name, "groups": groups, "on": on.contains(&id)})
            })
            .collect();
        Ok(json!({
            "tags": tags,
            "max": groupcmds::MAX_TAGS,
            "max_name": groupcmds::MAX_TAG,
        }))
    }
    /// Put the viewer's tag on `chat` or take it off (their own label, so a
    /// view's check, as in Telegram).
    pub async fn set_group_tag(&self, chat: i64, actor: i64, tag: i64, on: bool) -> Result<()> {
        self.require_manage_view(chat, actor, now()).await?;
        groupcmds::set_tag(&self.db, &self.tenant, actor, tag, chat, on).await
    }
    /// A new tag of the viewer's, put on `chat` at once (新建標籤 there); its
    /// id. Asked before it is made.
    pub async fn create_group_tag(&self, chat: i64, actor: i64, name: &str) -> Result<i64> {
        let at = now();
        self.require_manage_view(chat, actor, at).await?;
        let tag = groupcmds::create_tag(&self.db, &self.tenant, actor, name, at).await?;
        groupcmds::set_tag(&self.db, &self.tenant, actor, tag, chat, true).await?;
        Ok(tag)
    }

    /// 群組資訊 (group_info_panel) as data: its name, number, kind, members,
    /// administrators, public @name and description, asked of Telegram now;
    /// whether it is bound, and who activated the bot here (added it,
    /// made it an administrator, bound it, created the group). What
    /// Telegram does not say is `null`. A view.
    pub async fn group_info(&self, chat: i64, actor: i64) -> Result<Value> {
        self.require_manage_view(chat, actor, now()).await?;
        // Three independent lookups in one round trip's time.
        let (info, members, admins) = tokio::join!(
            self.api.call("getChat", json!({"chat_id":chat})),
            self.api.call("getChatMemberCount", json!({"chat_id":chat})),
            self.api
                .call("getChatAdministrators", json!({"chat_id":chat}))
        );
        let info = info?;
        let members = members.ok().and_then(|v| v.as_i64());
        let admins = admins.ok().and_then(|v| v.as_array().map(Vec::len));
        let bound: Option<i64> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT active FROM chats WHERE tenant=? AND chat_id=?"),
        )
        .bind(&self.tenant)
        .bind(chat)
        .fetch_optional(&self.db.pool)
        .await?;
        let activations = broadcast::activations(&self.db, &self.tenant, chat).await?;
        let ids: Vec<i64> = activations.iter().map(|(user, _)| *user).collect();
        let known = self.known_people(&ids).await?;
        let activators: Vec<Value> = activations
            .iter()
            .map(|(user, role)| {
                let mut entry = person_entry(*user, known.get(user));
                entry["role"] = json!(role);
                entry
            })
            .collect();
        let text = |key: &str| {
            info[key]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        Ok(json!({
            "id": chat,
            "title": text("title"),
            "kind": text("type").unwrap_or_else(|| "supergroup".into()),
            "username": text("username"),
            "description": text("description"),
            "members": members,
            "admins": admins,
            "bound": bound == Some(1),
            // Who binds it: the owners and their people, or (nobody owns
            // the bot) the group's creator.
            "owned": !standing::owners(&self.db, &self.tenant).await?.is_empty(),
            "activators": activators,
        }))
    }
}

/// The commands as the page lists them.
pub fn commands_entries(settings: &GroupCommands, language: &str) -> Vec<Value> {
    COMMANDS
        .iter()
        .map(|(command, (tw, cn, en), aliasable)| {
            let alias = settings
                .aliases
                .iter()
                .find(|(_, c)| c == command)
                .map(|(w, _)| w.clone());
            json!({
                "command": command,
                "description": lang::choose(language, tw, cn, en),
                "shown": !settings.hidden.iter().any(|h| h == command),
                "aliasable": aliasable,
                "alias": alias,
                "management": MANAGEMENT.contains(command),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::whitelist_after;

    #[test]
    fn the_whitelist_takes_its_changes_in_order_once_each() {
        assert_eq!(whitelist_after(&[1, 2, 3], &[4, 2], &[1]), vec![2, 3, 4]);
        assert_eq!(whitelist_after(&[1, 2], &[], &[1, 2]), Vec::<i64>::new());
        // Added and removed at once: the addition stands.
        assert_eq!(whitelist_after(&[1, 3], &[5, 1], &[5, 1]), vec![3, 5, 1]);
        assert_eq!(whitelist_after(&[7, 7], &[7], &[]), vec![7]);
    }
}
