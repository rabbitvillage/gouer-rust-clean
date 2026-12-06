//! Replay a real group's history against that group's real settings (09-28
//! full test pass). The data is private and stays out of the repository:
//!
//! GOUER_REPLAY=<dir> cargo test --test replay_export -- --ignored --nocapture
//!
//! `<dir>/replay.json`: the chat export as a list of {id, from, date, text,
//! reply_to, media}; `<dir>/settings.json`: {settings: [{module, body}],
//! library: [content_library rows], chat: {chat_id, title, owner_id},
//! bot_username} read from the live database. `<dir>/members.json` maps sender names to user ids; the
//! sender named `bot` in it is this bot, whose recorded replies are printed
//! beside what the current version does.
use anyhow::{Context, Result};
use async_trait::async_trait;
use gouer::{
    access::Access,
    bot::{
        api::{ApiError, BotApi},
        engine::Engine,
    },
    db::Database,
    model::{Effect, Update},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

const BOT: i64 = 99;

struct Api {
    owner: i64,
    title: String,
    calls: Mutex<Vec<(String, Value)>>,
}
#[async_trait]
impl BotApi for Api {
    async fn call(&self, method: &str, body: Value) -> Result<Value, ApiError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), body.clone()));
        Ok(match method {
            "getChatMember" => {
                let user = body["user_id"].as_i64().unwrap_or(0);
                if user == self.owner {
                    json!({"status":"creator","user":{"id":user}})
                } else if user == BOT {
                    json!({"status":"administrator","can_restrict_members":true,"can_delete_messages":true,"can_pin_messages":true,"can_invite_users":true,"user":{"id":user}})
                } else {
                    json!({"status":"member","user":{"id":user,"first_name":"Member"}})
                }
            }
            "getChat" => {
                json!({"id":body["chat_id"],"type":"supergroup","title":self.title,"permissions":{"can_send_messages":true,"can_send_photos":true,"can_invite_users":true}})
            }
            "getUserProfilePhotos" => json!({"total_count":1,"photos":[]}),
            "getChatMemberCount" => json!(4),
            "sendMessage" | "sendPhoto" => {
                json!({"message_id":900000,"date":0,"chat":{"id":body["chat_id"]}})
            }
            _ => json!(true),
        })
    }
    async fn upload(
        &self,
        method: &str,
        _: &str,
        _: Vec<u8>,
        _: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        self.call(method, body).await
    }
}
/// UTF-16 entities for commands at the start and @mentions anywhere.
fn entities(text: &str) -> Vec<Value> {
    let mut out = vec![];
    let mut offset = 0usize;
    for (i, word) in text.split(' ').enumerate() {
        let units = word.encode_utf16().count();
        let token = word.trim_end_matches(['\n', ',', '，', '。']);
        let length = token.encode_utf16().count();
        if i == 0 && token.starts_with('/') && length > 1 {
            out.push(json!({"type":"bot_command","offset":offset,"length":length}));
        } else if token.starts_with('@')
            && length > 4
            && token[1..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            out.push(json!({"type":"mention","offset":offset,"length":length}));
        }
        offset += units + 1;
    }
    out
}

#[tokio::test]
#[ignore = "needs GOUER_REPLAY with private chat data"]
async fn a_real_groups_history_replays_cleanly_on_its_real_settings() -> Result<()> {
    let dir = PathBuf::from(std::env::var("GOUER_REPLAY").context("set GOUER_REPLAY")?);
    let history: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(dir.join("replay.json"))?)?;
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json"))?)?;
    // Sender name → user id, or → {"id", "username"} when members @mention them.
    let named: HashMap<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(dir.join("members.json"))?)?;
    let members: HashMap<String, (i64, String)> = named
        .into_iter()
        .map(|(name, v)| {
            let id = v.as_i64().or_else(|| v["id"].as_i64()).unwrap_or(0);
            (
                name,
                (id, v["username"].as_str().unwrap_or_default().to_owned()),
            )
        })
        .collect();
    let chat = saved["chat"]["chat_id"].as_i64().context("chat id")?;
    let owner = saved["chat"]["owner_id"].as_i64().context("owner")?;
    let title = saved["chat"]["title"]
        .as_str()
        .unwrap_or("group")
        .to_owned();
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await?;
    db.migrate().await?;
    let api = Arc::new(Api {
        owner,
        title: title.clone(),
        calls: Mutex::default(),
    });
    let e = Engine {
        db,
        api: api.clone(),
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        bot_id: BOT,
        // The live bot's username, so `/cmd@name` reaches it as it did.
        username: saved["bot_username"]
            .as_str()
            .unwrap_or("replay_bot")
            .into(),
        access: Access::all(),
        identity: None,
        gate: Arc::default(),
        lookups: Arc::default(),
        ai: Arc::default(),
    };
    e.bind(chat, owner).await?;
    let scope = e.scope(chat);
    for row in saved["settings"].as_array().context("settings")? {
        let module = row["module"].as_str().context("module")?;
        // Runtime state, not configuration: the replay starts open.
        if module != "group_state" {
            e.db.put_settings(&scope, module, &row["body"]).await?;
        }
    }
    for row in saved["library"].as_array().into_iter().flatten() {
        let number = |k: &str| {
            row[k]
                .as_i64()
                .or_else(|| row[k].as_str()?.parse().ok())
                .unwrap_or(0)
        };
        sqlx::query(&e.db.sql("INSERT INTO content_library (id,tenant,chat_id,owner_id,kind,body,revision,state,created_at,updated_at,next_due_at,last_run_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)"))
            .bind(row["id"].as_str().context("id")?).bind(&e.tenant).bind(chat).bind(number("owner_id"))
            .bind(row["kind"].as_str().context("kind")?).bind(row["body"].as_str().context("body")?)
            .bind(number("revision")).bind(row["state"].as_str().context("state")?)
            .bind(number("created_at")).bind(number("updated_at")).bind(number("next_due_at")).bind(number("last_run_at"))
            .execute(&e.db.pool).await?;
    }
    let bot_name = members
        .iter()
        .find(|(_, (id, _))| *id == BOT)
        .map(|(name, _)| name.clone())
        .unwrap_or_default();
    let mut senders: HashMap<i64, (i64, String)> = HashMap::new();
    let mut last_date = history
        .iter()
        .find_map(|m| m["date"].as_i64())
        .context("dates")?;
    let (mut replayed, mut replies, mut keyword_hits) = (0, 0, 0);
    let mut problems = vec![];
    let mut warnings = HashMap::<i64, i64>::new();
    for (index, message) in history.iter().enumerate() {
        let from = message["from"].as_str().unwrap_or_default().to_owned();
        let id = message["id"].as_i64().unwrap_or(index as i64 + 1);
        let date = message["date"].as_i64().unwrap_or(last_date);
        last_date = date;
        let (user, username) = members
            .get(&from)
            .cloned()
            .with_context(|| format!("no id for {from}"))?;
        senders.insert(id, (user, from.clone()));
        if user == BOT {
            continue;
        }
        let text = message["text"].as_str().unwrap_or_default();
        let mut body = json!({"message_id":id,"date":date,"chat":{"id":chat,"type":"supergroup","title":title},
            "from":{"id":user,"first_name":from.split_whitespace().next().unwrap_or("X"),"last_name":from.split_whitespace().nth(1).unwrap_or(""),"username":username}});
        if !text.is_empty() {
            body["text"] = json!(text);
            let found = entities(text);
            if !found.is_empty() {
                body["entities"] = json!(found);
            }
        }
        match message["media"].as_str() {
            Some("photo") => {
                body["photo"] = json!([{"file_id":format!("p{id}"),"file_unique_id":format!("u{id}"),"width":800,"height":600}])
            }
            Some("video") => {
                body["video"] = json!({"file_id":format!("v{id}"),"file_unique_id":format!("u{id}"),"width":1,"height":1,"duration":3,"mime_type":"video/mp4"})
            }
            Some("sticker") => {
                body["sticker"] = json!({"file_id":format!("s{id}"),"file_unique_id":format!("u{id}"),"width":1,"height":1,"is_animated":false,"is_video":false,"type":"regular"})
            }
            Some("document") => {
                body["document"] = json!({"file_id":format!("d{id}"),"file_unique_id":format!("u{id}"),"file_name":"file.zip"})
            }
            _ => {}
        }
        if text.is_empty() && message["media"].is_null() {
            continue;
        }
        let mut target = None;
        if let Some(reply) = message["reply_to"].as_i64()
            && let Some((author, name)) = senders.get(&reply)
        {
            target = Some(*author);
            body["reply_to_message"] = json!({"message_id":reply,"date":date,"chat":{"id":chat,"type":"supergroup"},
                "from":{"id":author,"first_name":name.split_whitespace().next().unwrap_or("X"),"is_bot":*author==BOT},"text":"…"});
        }
        let update: Update = serde_json::from_value(json!({"update_id":id,"message":body}))?;
        replayed += 1;
        // The production path: explained refusals become hints, and what is
        // to be sent is queued for this update.
        let cards_before = cards(&e).await?;
        let outcome = match e.process(&update, date).await {
            Ok(()) => sent(&e, id).await,
            Err(error) => Err(error),
        };
        // A card is its own job: count the ones this message queued.
        let carded = cards(&e).await? > cards_before;
        // What the live bot answered next, for the side-by-side report.
        let live = history[index + 1..]
            .iter()
            .take_while(|m| m["from"].as_str() == Some(bot_name.as_str()))
            .filter_map(|m| m["text"].as_str())
            .next()
            .unwrap_or("");
        let shown = match &outcome {
            Ok(effects) => {
                let texts: Vec<String> = effects
                    .iter()
                    .filter_map(|x| x.body["text"].as_str().or(x.body["caption"].as_str()))
                    .map(|t| t.chars().take(40).collect::<String>().replace('\n', " / "))
                    .collect();
                let methods: Vec<&str> = effects.iter().map(|x| x.method.as_str()).collect();
                if !texts.is_empty() || carded {
                    replies += 1;
                }
                format!(
                    "{methods:?} {texts:?}{}",
                    if carded { " +card" } else { "" }
                )
            }
            Err(error) => {
                problems.push(format!("#{id} {from}: {text} → {error:#}"));
                format!("ERROR {error:#}")
            }
        };
        println!(
            "#{id:<4} {:<8} {:<30} → {shown}\n{:>45} live: {}",
            from.chars().take(8).collect::<String>(),
            text.chars()
                .take(30)
                .collect::<String>()
                .replace('\n', " / "),
            "",
            live.chars()
                .take(50)
                .collect::<String>()
                .replace('\n', " / ")
        );
        // The group's keyword reply still fires for its exact word.
        if let Ok(effects) = &outcome {
            let keywords: Vec<(String, String)> = saved["library"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| {
                    let kw: Value = serde_json::from_str(row["body"].as_str()?).ok()?;
                    Some((
                        kw["keywords"][0].as_str()?.to_owned(),
                        kw["content"]["text"].as_str()?.to_owned(),
                    ))
                })
                .collect();
            for (word, answer) in &keywords {
                if text.trim() == word {
                    keyword_hits += 1;
                    assert!(
                        effects
                            .iter()
                            .any(|x| x.body["text"].as_str() == Some(answer.as_str())),
                        "#{id}: {word} should answer {answer}"
                    );
                }
            }
            // A reply warning counts up for its target.
            if text.trim() == "警告"
                && user == owner
                && let Some(target) = target
                && target != owner
                && target != BOT
            {
                let count = warnings.entry(target).or_default();
                *count += 1;
                let expected = format!("({}/3)", (*count - 1) % 3 + 1);
                assert!(
                    effects.iter().any(|x| x.body["text"]
                        .as_str()
                        .is_some_and(|t| t.contains(&expected))),
                    "#{id}: warning {expected}"
                );
            }
        }
    }
    println!(
        "\nreplayed {replayed} messages: {replies} answered, {keyword_hits} keyword replies, {} unexpected errors",
        problems.len()
    );
    assert!(
        problems.is_empty(),
        "unexpected errors:\n{}",
        problems.join("\n")
    );
    Ok(())
}
/// The effects the processing of update `id` queued, in order.
async fn sent(e: &Engine, id: i64) -> Result<Vec<Effect>> {
    let bodies: Vec<String> =
        sqlx::query_scalar(&e.db.sql(
            "SELECT body FROM jobs WHERE tenant=? AND kind='telegram' AND id LIKE ? ORDER BY id",
        ))
        .bind(&e.tenant)
        .bind(format!("{}:update:{id}:%", e.tenant))
        .fetch_all(&e.db.pool)
        .await?;
    bodies
        .iter()
        .map(|b| Ok(serde_json::from_str(b)?))
        .collect()
}
async fn cards(e: &Engine) -> Result<i64> {
    Ok(sqlx::query_scalar(
        &e.db
            .sql("SELECT COUNT(*) FROM jobs WHERE tenant=? AND id LIKE ?"),
    )
    .bind(&e.tenant)
    .bind(format!("{}:card:%", e.tenant))
    .fetch_one(&e.db.pool)
    .await?)
}
