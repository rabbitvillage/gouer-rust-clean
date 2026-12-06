use super::points;
use crate::{
    bot::api::BotApi,
    content::delivery::AfterSend,
    db::Database,
    model::{Effect, Scope, User},
};
use anyhow::{Result, bail};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub pin_lottery: bool,
    pub pin_result: bool,
    pub notify_winners: bool,
    pub delete_entry: i64,
    pub push_enabled: bool,
    pub push_chat: i64,
    pub group_link: String,
    /// Seconds after which /lottery's answer, and the command, are deleted
    /// (09-30, the user: 1, 5 or 10 minutes); 0 keeps them.
    pub status_delete_after: i64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            pin_lottery: true,
            pin_result: true,
            notify_winners: true,
            delete_entry: 0,
            push_enabled: false,
            push_chat: 0,
            group_link: String::new(),
            status_delete_after: 60,
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        if !(0..=crate::content::delivery::MAX_DELETE_DELAY).contains(&self.delete_entry) {
            bail!("抽獎參加訊息的清理時間超出範圍。");
        }
        if !(0..=crate::content::delivery::MAX_DELETE_DELAY).contains(&self.status_delete_after) {
            bail!("抽獎查詢回覆的刪除時間超出範圍。");
        }
        if self.push_enabled && self.push_chat >= 0 {
            bail!("請先設定推播頻道。");
        }
        if !self.group_link.is_empty() {
            let url = url::Url::parse(&self.group_link)?;
            if url.scheme() != "https"
                || url.host_str() != Some("t.me")
                || !url.username().is_empty()
                || url.password().is_some()
            {
                bail!("請使用平台的群組連結。");
            }
        }
        Ok(())
    }
}
fn guard(effect: &mut Effect, id: &str, state: &str) {
    effect.body["_lottery_state"] = json!({"id":id,"state":state});
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    General,
    Points,
    Activity,
    Dice,
    Report,
    /// 邀請抽獎 (09-30): nobody enters. Members bring people in through their
    /// own /link, and at the deadline the ones with the most successful
    /// invites win (a ranking, not a random draw).
    Invite,
    /// 發言排名抽獎 (10-19, the 业主: 「这个发言抽奖能不能加上排名」, 乙):
    /// nobody enters. From publication to the deadline each member's
    /// accepted messages in the group are counted, and the ones with the
    /// most win (a ranking, not a random draw), as 邀請抽獎 ranks invites.
    Talk,
}
impl Kind {
    /// Whether this kind ranks its members at the deadline instead of
    /// drawing entries at random: no entry button, no entry conditions,
    /// no entry points and nothing to refund.
    pub fn ranked(&self) -> bool {
        matches!(self, Kind::Invite | Kind::Talk)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Lottery {
    pub id: String,
    pub title: String,
    pub prizes: Vec<String>,
    pub kind: Kind,
    pub winners: usize,
    pub cost: i64,
    pub closes_at: i64,
    /// When it was published (0 in a draft, and in bodies published before
    /// 09-30). 邀請抽獎 counts invites from here to the deadline.
    pub published_at: i64,
    pub draw_count: usize,
    pub dice_target: i64,
    pub report_chat: i64,
    pub report_keyword: String,
    pub min_messages: i64,
    pub required_chats: Vec<i64>,
    pub name_contains: String,
    pub bio_contains: String,
    pub need_photo: bool,
    pub language: String,
    pub timezone: String,
}
impl Default for Lottery {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            title: "群組抽獎".into(),
            prizes: vec![],
            kind: Kind::General,
            winners: 1,
            cost: 0,
            closes_at: 0,
            published_at: 0,
            draw_count: 0,
            dice_target: 6,
            report_chat: 0,
            report_keyword: String::new(),
            min_messages: 0,
            required_chats: vec![],
            name_contains: String::new(),
            bio_contains: String::new(),
            need_photo: false,
            language: "zh-TW".into(),
            // The deployment's (09-29); a saved one stays.
            timezone: crate::bot::lang::default_timezone(),
        }
    }
}
impl Lottery {
    pub fn validate(&self) -> Result<()> {
        if self.id.len() > 48
            || self.id.is_empty()
            || self.title.is_empty()
            || self.winners == 0
            || self.winners > 100
            || self.cost < 0
            || self.cost > 1_000_000
            || self.draw_count > 100_000
            || self.min_messages < 0
            || self.required_chats.len() > 20
        {
            bail!("抽獎設定超出範圍。");
        }
        let _: chrono_tz::Tz = self.timezone.parse()?;
        if self.title.chars().count() > 100
            || self.prizes.len() > 100
            || self
                .prizes
                .iter()
                .map(|v| v.encode_utf16().count())
                .sum::<usize>()
                > 2000
            || self.name_contains.chars().count() > 100
            || self.bio_contains.chars().count() > 100
            || self.report_keyword.chars().count() > 100
        {
            bail!("抽獎文字或獎品數量超出範圍。");
        }
        if self.kind == Kind::Dice && !(1..=6).contains(&self.dice_target) {
            bail!("骰子目標需介於 1 至 6。");
        }
        if self.kind == Kind::Report && (self.report_chat == 0 || self.report_keyword.is_empty()) {
            bail!("報到抽獎需要群組及關鍵字。");
        }
        // The draw time is the contest's deadline. Entry points, the entry
        // count and the entry conditions do not apply: nobody enters.
        if self.kind == Kind::Invite && self.closes_at == 0 {
            bail!("邀請抽獎需要設定開獎時間（即截止時間）。");
        }
        if self.kind == Kind::Talk && self.closes_at == 0 {
            bail!("發言排名抽獎需要設定開獎時間（即截止時間）。");
        }
        Ok(())
    }
    /// The announcement in `chat`, as a draft previews it: no link to the
    /// bot (see [`Lottery::announcement_via`]).
    pub fn announcement(&self, chat: i64) -> Effect {
        self.announcement_via(chat, chat, "")
    }
    /// When the contest ends, in its time zone (the number when it cannot
    /// be written so).
    pub fn deadline_text(&self) -> String {
        use chrono::TimeZone;
        self.timezone
            .parse::<chrono_tz::Tz>()
            .ok()
            .and_then(|tz| tz.timestamp_opt(self.closes_at, 0).single())
            .map(|v| v.format("%Y-%m-%d %H:%M %Z").to_string())
            .unwrap_or_else(|| self.closes_at.to_string())
    }
    /// The announcement in `chat` of the lottery held in `group`. With the
    /// bot's @name (`bot`), 邀請抽獎's carries a button that opens the bot
    /// with the member's own link for `group` (09-30: the 业主 missed how to
    /// get one).
    pub fn announcement_via(&self, chat: i64, group: i64, bot: &str) -> Effect {
        let prizes = self
            .prizes
            .iter()
            .enumerate()
            .map(|(i, p)| format!("{}. {p}", i + 1))
            .collect::<Vec<_>>()
            .join("\n");
        let l = |tw, cn, en| crate::bot::lang::choose(&self.language, tw, cn, en);
        let mut lines = vec![
            self.title.clone(),
            prizes,
            format!("{}：{}", l("得獎人數", "中奖人数", "Winners"), self.winners),
        ];
        if self.closes_at > 0 {
            let date = self.deadline_text();
            let label = if self.kind.ranked() {
                l("截止時間", "截止时间", "Deadline")
            } else {
                l("開獎時間", "开奖时间", "Draw time")
            };
            lines.push(format!("{label}：{date}"));
        }
        if self.kind == Kind::Invite {
            let n = self.winners;
            lines.push(
                if bot.is_empty() {
                    l(
                        "🔗 在群組內傳送 /link 取得你的專屬邀請連結，邀請好友入群。",
                        "🔗 在群组内发送 /link 获取你的专属邀请链接，邀请好友入群。",
                        "🔗 Send /link in the group to get your own invite link, then invite your friends.",
                    )
                } else {
                    l(
                        "🔗 點下方「取得我的邀請連結」（或在群組內傳送 /link）領取你的專屬邀請連結，邀請好友入群。",
                        "🔗 点下方「获取我的邀请链接」（或在群组内发送 /link）领取你的专属邀请链接，邀请好友入群。",
                        "🔗 Tap \"Get my invite link\" below (or send /link in the group) for your own invite link, then invite your friends.",
                    )
                }
                .into(),
            );
            lines.push(
                crate::bot::lang::choose(
                    &self.language,
                    &format!("📊 截止後統計每位成員在活動期間成功邀請的人數，前 {n} 名得獎；人數相同時，先達到該人數者優先。"),
                    &format!("📊 截止后统计每位成员在活动期间成功邀请的人数，前 {n} 名中奖；人数相同时，先达到该人数者优先。"),
                    &format!("📊 After the deadline, each member's successful invites during the contest are counted and the top {n} win. On a tie, whoever reached that count first ranks higher."),
                )
                .to_owned(),
            );
            lines.push(
                l(
                    "✅ 成功邀請：新成員第一次透過你的連結加入本群，且截止前沒有退群。",
                    "✅ 成功邀请：新成员第一次通过你的链接加入本群，且截止前没有退群。",
                    "✅ A successful invite: someone joins this group for the first time through your link and has not left by the deadline.",
                )
                .into(),
            );
            // 09-30: the count so far is there to see (the 业主「没有统计邀请」).
            lines.push(
                l(
                    "📈 活動期間傳送 /link，可以看到自己目前成功邀請幾人。",
                    "📈 活动期间发送 /link，可以看到自己目前成功邀请几人。",
                    "📈 During the contest, /link shows how many you have brought in so far.",
                )
                .into(),
            );
            // No entry button: members take part by inviting.
            let mut effect = Effect::message(chat, lines.join("\n"));
            if !bot.is_empty() {
                effect.body["reply_markup"] = json!({"inline_keyboard":[[{
                    "text":l("🔗 取得我的邀請連結","🔗 获取我的邀请链接","🔗 Get my invite link"),
                    "url":format!("https://t.me/{bot}?start=link_{group}"),
                }]]});
            }
            return effect;
        }
        if self.kind == Kind::Talk {
            let n = self.winners;
            lines.push(
                crate::bot::lang::choose(
                    &self.language,
                    &format!("📊 從發布到截止統計每位成員在本群的發言數（通過審核、沒被刪除的才算），前 {n} 名得獎；數量相同時，先達到該數量者優先。"),
                    &format!("📊 从发布到截止统计每位成员在本群的发言条数（通过审核、没被删除的才算），前 {n} 名中奖；条数相同时，先达到该条数者优先。"),
                    &format!("📊 From publication to the deadline each member's accepted messages in this group are counted and the top {n} win. On a tie, whoever reached that count first ranks higher."),
                )
                .to_owned(),
            );
            lines.push(
                l(
                    "💬 不用報名，在本群發言就算。",
                    "💬 不用报名，在本群发言就算。",
                    "💬 No entry needed: talking in this group counts.",
                )
                .into(),
            );
            // No entry button: members take part by talking.
            return Effect::message(chat, lines.join("\n"));
        }
        if self.draw_count > 0 {
            lines.push(format!(
                "{}：{}",
                l(
                    "達到參加人數即開獎",
                    "达到参加人数即开奖",
                    "Draw at entry count"
                ),
                self.draw_count
            ));
        }
        match self.kind {
            Kind::Points => lines.push(format!(
                "{}：{}",
                l("參加所需積分", "参加所需积分", "Entry points"),
                self.cost
            )),
            Kind::Dice => lines.push(format!(
                "{} 🎲 {}",
                l(
                    "在本群投出骰子點數",
                    "在本群投出骰子点数",
                    "Roll this dice value in this group:"
                ),
                self.dice_target
            )),
            Kind::Report => lines.push(format!(
                "{}：{} / {}",
                l(
                    "報到群組與關鍵字",
                    "报到群组和关键词",
                    "Check-in group and keyword"
                ),
                self.report_chat,
                self.report_keyword
            )),
            _ => {}
        }
        if self.kind == Kind::Activity || self.min_messages > 0 {
            lines.push(format!(
                "{}：{}",
                l(
                    "最低合格發言數",
                    "最低合格发言数",
                    "Minimum accepted messages"
                ),
                self.min_messages.max(1)
            ));
        }
        if !self.required_chats.is_empty() {
            lines.push(format!(
                "{}：{}",
                l("必須加入", "必须加入", "Join required chats"),
                self.required_chats
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.name_contains.is_empty() {
            lines.push(format!(
                "{}：{}",
                l("名字必須包含", "名字必须包含", "Required name text"),
                self.name_contains
            ));
        }
        if !self.bio_contains.is_empty() {
            lines.push(format!(
                "{}：{}",
                l("簡介必須包含", "简介必须包含", "Required bio text"),
                self.bio_contains
            ));
        }
        if self.need_photo {
            lines.push(l("必須設定頭像", "必须设置头像", "Profile photo required").into());
        }
        Effect::new(
            "sendMessage",
            json!({"chat_id":chat,"text":lines.join("\n"),"reply_markup":{"inline_keyboard":[[{"text":l("參加抽獎","参加抽奖","Join lottery"),"callback_data":format!("lottery:{}",self.id)}]]}}),
        )
    }
}
pub async fn create(db: &Database, scope: &Scope, lottery: &Lottery, at: i64) -> Result<()> {
    let mut tx = db.pool.begin().await?;
    create_tx(db, &mut tx, scope, lottery, "", at).await?;
    tx.commit().await?;
    Ok(())
}
/// Publish `lottery` in `scope`'s group; `bot` is the bot's @name, for the
/// button of 邀請抽獎's announcement (empty: none).
pub async fn create_tx(
    db: &Database,
    tx: &mut sqlx::Transaction<'_, sqlx::Any>,
    scope: &Scope,
    lottery: &Lottery,
    bot: &str,
    at: i64,
) -> Result<()> {
    lottery.validate()?;
    if lottery.closes_at != 0 && lottery.closes_at <= at {
        bail!("開獎時間必須晚於現在。");
    }
    if lottery.kind == Kind::Invite {
        // Members invite through their own links, which answer only while
        // 邀請連結 is on: publishing turns it on (09-30; until then it was
        // refused, and the 业主 found the two steps 「太过于繁琐」). The
        // publisher's page checked the bot may make links.
        let invite: super::invites::Settings = db.settings_tx(tx, scope, "invite").await?;
        if !invite.enabled {
            db.edit_settings_tx(tx, scope, "invite", |stored| {
                let mut invite: super::invites::Settings = serde_json::from_value(stored)?;
                invite.enabled = true;
                Ok(serde_json::to_value(invite)?)
            })
            .await?;
        }
    }
    let lottery = &Lottery {
        published_at: at,
        ..lottery.clone()
    };
    let inserted=sqlx::query(&db.sql("INSERT OR IGNORE INTO lotteries (id,tenant,chat_id,body,state,closes_at,result) VALUES (?,?,?,?,'active',?,'[]')"))
        .bind(&lottery.id).bind(&scope.tenant).bind(scope.chat).bind(serde_json::to_string(lottery)?).bind(lottery.closes_at).execute(&mut **tx).await?;
    if inserted.rows_affected() != 1 {
        bail!("抽獎識別碼已存在。");
    }
    if lottery.closes_at > 0 {
        db.enqueue_tx(
            tx,
            &format!("lottery-draw:{}", lottery.id),
            &scope.tenant,
            scope.chat,
            "lottery_draw",
            &json!({"id":lottery.id}),
            lottery.closes_at,
        )
        .await?;
    }
    let settings: Settings = db.settings_tx(tx, scope, "lottery").await?;
    settings.validate()?;
    let mut effect = lottery.announcement_via(scope.chat, scope.chat, bot);
    guard(&mut effect, &lottery.id, "active");
    AfterSend {
        pin: settings.pin_lottery,
        record_slot: format!("lottery:{}", lottery.id),
        ..Default::default()
    }
    .attach(&mut effect)?;
    let publish_id = format!("lottery-publish:{}", lottery.id);
    db.enqueue_tx(
        tx,
        &publish_id,
        &scope.tenant,
        scope.chat,
        "telegram",
        &serde_json::to_value(effect)?,
        at,
    )
    .await?;
    if lottery.kind == Kind::Dice {
        let mut dice = Effect::new("sendDice", json!({"chat_id":scope.chat,"emoji":"🎲"}));
        guard(&mut dice, &lottery.id, "active");
        let id = format!("lottery-demo:{}", lottery.id);
        db.enqueue_tx(
            tx,
            &id,
            &scope.tenant,
            scope.chat,
            "telegram",
            &serde_json::to_value(dice)?,
            at,
        )
        .await?;
        sqlx::query(&db.sql("UPDATE jobs SET depends_on=? WHERE id=?"))
            .bind(&publish_id)
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    if settings.push_enabled {
        let mut push = lottery.announcement_via(settings.push_chat, scope.chat, bot);
        // Membership checks still apply when entering from the channel announcement.
        if !settings.group_link.is_empty() {
            push.body["text"] = json!(format!(
                "{}\n{}",
                push.body["text"].as_str().unwrap_or(""),
                settings.group_link
            ));
        }
        guard(&mut push, &lottery.id, "active");
        let id = format!("lottery-push:{}", lottery.id);
        db.enqueue_tx(
            tx,
            &id,
            &scope.tenant,
            settings.push_chat,
            "telegram",
            &serde_json::to_value(push)?,
            at,
        )
        .await?;
        sqlx::query(&db.sql("UPDATE jobs SET depends_on=? WHERE id=?"))
            .bind(&publish_id)
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}
pub async fn get(db: &Database, tenant: &str, id: &str) -> Result<(Scope, Lottery, String)> {
    let row: Option<(i64, String, String)> =
        sqlx::query_as(&db.sql("SELECT chat_id,body,state FROM lotteries WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(id)
            .fetch_optional(&db.pool)
            .await?;
    let Some((chat, body, state)) = row else {
        bail!("抽獎不存在。");
    };
    Ok((
        Scope {
            tenant: tenant.into(),
            chat,
        },
        serde_json::from_str(&body)?,
        state,
    ))
}
pub async fn check_requirements(
    db: &Database,
    api: &dyn BotApi,
    scope: &Scope,
    lottery: &Lottery,
    user: &User,
) -> Result<()> {
    // Refused before any platform lookup (a stale or forged entry button).
    if lottery.kind == Kind::Invite {
        bail!("邀請抽獎不用報名：在群組內傳送 /link 取得你的邀請連結。");
    }
    if lottery.kind == Kind::Talk {
        bail!("發言排名抽獎不用報名：在群組內發言就算。");
    }
    if user.is_bot {
        bail!("機器人不能參加抽獎。");
    }
    let member = api
        .call(
            "getChatMember",
            json!({"chat_id":scope.chat,"user_id":user.id}),
        )
        .await?;
    if !crate::bot::engine::is_member(&member) {
        bail!("請先加入本抽獎的群組。");
    }
    if !lottery.name_contains.is_empty()
        && !format!("{} {}", user.first_name, user.last_name).contains(&lottery.name_contains)
    {
        bail!("名字不符合抽獎條件。");
    }
    for chat in &lottery.required_chats {
        match api
            .call("getChatMember", json!({"chat_id":chat,"user_id":user.id}))
            .await
        {
            Ok(member) if crate::bot::engine::is_member(&member) => {}
            Ok(_) => bail!("請先加入指定群組或頻道。"),
            // A chat the platform will not answer for (the bot is not its
            // administrator, or was removed from it) cannot be passed over
            // here as 發言檢查 passes it (10-03): whoever had not joined would
            // enter too. The member is told so at once, where the platform's
            // own error was tried three times and ended as 「操作未完成」,
            // and the log says it once in a while, not once an entry. A rate
            // limit or a lost connection is still tried again.
            Err(error) if error.refused() => {
                if crate::lograte::due("lottery chat", (scope.chat, *chat)) {
                    tracing::warn!(
                        chat = scope.chat,
                        required = *chat,
                        lottery = %lottery.id,
                        error = %error,
                        "lottery required chat cannot be checked; entries are refused"
                    );
                }
                bail!("暫時無法確認你是否已加入指定群組或頻道，請聯絡管理員。");
            }
            Err(error) => return Err(error.into()),
        }
    }
    if lottery.need_photo {
        let photos = api
            .call("getUserProfilePhotos", json!({"user_id":user.id,"limit":1}))
            .await?;
        if photos["total_count"].as_i64().unwrap_or(0) == 0 {
            bail!("需要設定頭像才能參加。");
        }
    }
    if !lottery.bio_contains.is_empty() {
        let chat = api.call("getChat", json!({"chat_id":user.id})).await?;
        if !chat["bio"]
            .as_str()
            .unwrap_or("")
            .contains(&lottery.bio_contains)
        {
            bail!("個人簡介不符合條件。");
        }
    }
    if lottery.kind == Kind::Activity || lottery.min_messages > 0 {
        let count = db.message_count(scope, user.id, true, None).await?;
        if count < lottery.min_messages.max(1) {
            bail!("群組活躍度不足。");
        }
    }
    Ok(())
}
pub async fn join(
    db: &Database,
    scope: &Scope,
    lottery: &Lottery,
    user: i64,
    evidence: &Value,
    at: i64,
) -> Result<(bool, bool)> {
    // 邀請抽獎 has no entries: inviters take part by inviting; 發言排名抽獎
    // neither: talkers take part by talking.
    if lottery.kind == Kind::Invite {
        bail!("邀請抽獎不用報名：在群組內傳送 /link 取得你的邀請連結。");
    }
    if lottery.kind == Kind::Talk {
        bail!("發言排名抽獎不用報名：在群組內發言就算。");
    }
    let mut tx = db.pool.begin().await?;
    // Lock the parent first; joining and drawing cannot race past one another.
    sqlx::query(
        &db.sql("UPDATE lotteries SET closes_at=closes_at WHERE id=? AND tenant=? AND chat_id=?"),
    )
    .bind(&lottery.id)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .execute(&mut *tx)
    .await?;
    let row: Option<(String, i64)> = sqlx::query_as(
        &db.sql("SELECT state,closes_at FROM lotteries WHERE id=? AND tenant=? AND chat_id=?"),
    )
    .bind(&lottery.id)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((state, closes)) = row else {
        bail!("抽獎不存在。");
    };
    if state != "active" || (closes > 0 && at >= closes) {
        bail!("抽獎已結束。");
    }
    if lottery.kind == Kind::Dice && evidence["dice"].as_i64() != Some(lottery.dice_target) {
        bail!("請在群組投出指定骰子點數。");
    }
    if lottery.kind == Kind::Report
        && (evidence["chat"].as_i64() != Some(lottery.report_chat)
            || evidence["text"].as_str() != Some(&lottery.report_keyword))
    {
        bail!("請至指定群組完成報到。");
    }
    let inserted=sqlx::query(&db.sql("INSERT OR IGNORE INTO lottery_entries (lottery_id,user_id,body,joined_at) VALUES (?,?,?,?)")).bind(&lottery.id).bind(user).bind(serde_json::to_string(evidence)?).bind(at).execute(&mut *tx).await?;
    if inserted.rows_affected() == 0 {
        return Ok((false, false));
    }
    if lottery.kind == Kind::Points && lottery.cost > 0 {
        points::adjust_tx(
            db,
            &mut tx,
            scope,
            user,
            -lottery.cost,
            &format!("lottery:{}", lottery.id),
            "lottery",
        )
        .await?;
    }
    let count: i64 =
        sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM lottery_entries WHERE lottery_id=?"))
            .bind(&lottery.id)
            .fetch_one(&mut *tx)
            .await?;
    let should_draw = lottery.draw_count > 0 && count >= lottery.draw_count as i64;
    if should_draw {
        db.enqueue_tx(
            &mut tx,
            &format!("lottery-count:{}", lottery.id),
            &scope.tenant,
            scope.chat,
            "lottery_draw",
            &json!({"id":lottery.id}),
            at,
        )
        .await?;
    }
    tx.commit().await?;
    Ok((true, should_draw))
}
/// 邀請抽獎's count: each inviter's successful invites, most first; on a
/// tie, whoever reached that count first. Counted from publication to the
/// deadline, or to `at` before it (提前開獎, or the count so far): joins
/// through a member's link that invites.rs counted (the newcomer's first
/// join of this group), whose newcomer had not left by then. Service
/// accounts and bots count on neither side. Binds: tenant, chat, from, to,
/// [the inviter, with `one`], to, limit.
fn ranking_sql(one: bool) -> String {
    let service = super::invites::SERVICE_ACCOUNTS
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "SELECT e.inviter,COUNT(*) AS n,MAX(e.at) AS reached FROM member_events e WHERE e.tenant=? AND e.chat_id=? AND e.kind='join' AND e.counted=1 AND e.at>=? AND e.at<? AND e.inviter NOT IN ({service}) AND e.user_id NOT IN ({service}){} AND NOT EXISTS (SELECT 1 FROM member_events l WHERE l.tenant=e.tenant AND l.chat_id=e.chat_id AND l.user_id=e.user_id AND l.cycle=e.cycle AND l.kind='leave' AND l.at<?) AND NOT EXISTS (SELECT 1 FROM users u WHERE u.tenant=e.tenant AND u.user_id IN (e.inviter,e.user_id) AND u.body LIKE '%\"is_bot\":true%') GROUP BY e.inviter ORDER BY n DESC,reached,e.inviter LIMIT ?",
        if one { " AND e.inviter=?" } else { "" }
    )
}
/// Where 邀請抽獎's count stops: the deadline, or `at` before it.
fn counted_until(lottery: &Lottery, at: i64) -> i64 {
    if lottery.closes_at > 0 {
        lottery.closes_at.min(at)
    } else {
        at
    }
}
/// 邀請抽獎's winners with their successful invites (see [`ranking_sql`]).
async fn invite_ranking(
    db: &Database,
    tx: &mut sqlx::Transaction<'_, sqlx::Any>,
    scope: &Scope,
    lottery: &Lottery,
    at: i64,
) -> Result<Vec<(i64, i64)>> {
    let end = counted_until(lottery, at);
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(&db.sql(&ranking_sql(false)))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(lottery.published_at)
        .bind(end)
        .bind(end)
        .bind(lottery.winners as i64)
        .fetch_all(&mut **tx)
        .await?;
    Ok(rows.into_iter().map(|(user, n, _)| (user, n)).collect())
}
/// 邀請抽獎's standing so far (09-30, the 业主「没有统计邀请」): the first
/// `limit` inviters with their successful invites, as the draw would rank
/// them now.
pub async fn invite_standings(
    db: &Database,
    scope: &Scope,
    lottery: &Lottery,
    limit: i64,
    at: i64,
) -> Result<Vec<(i64, i64)>> {
    let end = counted_until(lottery, at);
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(&db.sql(&ranking_sql(false)))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(lottery.published_at)
        .bind(end)
        .bind(end)
        .bind(limit)
        .fetch_all(&db.pool)
        .await?;
    Ok(rows.into_iter().map(|(user, n, _)| (user, n)).collect())
}
/// One member's successful invites in 邀請抽獎 so far.
pub async fn invite_count(
    db: &Database,
    scope: &Scope,
    lottery: &Lottery,
    user: i64,
    at: i64,
) -> Result<i64> {
    let end = counted_until(lottery, at);
    let row: Option<(i64, i64, i64)> = sqlx::query_as(&db.sql(&ranking_sql(true)))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(lottery.published_at)
        .bind(end)
        .bind(user)
        .bind(end)
        .bind(1_i64)
        .fetch_optional(&db.pool)
        .await?;
    Ok(row.map_or(0, |(_, n, _)| n))
}
/// 發言排名抽獎's ranking (10-19): each member's accepted messages in the
/// group between `from` and `to` (the publication and the deadline, or now),
/// most first; on a tie, whoever reached that count first. Service accounts
/// (anonymous administrators, channel posts) and bots are left out, as the
/// 統計 ranking leaves them out. Binds: tenant, chat, from, to, limit.
fn talk_ranking_sql() -> String {
    let service = super::invites::SERVICE_ACCOUNTS
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "SELECT h.user_id,COUNT(*) AS n,MAX(h.sent_at) AS reached FROM message_history h WHERE h.tenant=? AND h.chat_id=? AND h.accepted=1 AND h.sent_at>=? AND h.sent_at<? AND h.user_id NOT IN ({service}) AND NOT EXISTS (SELECT 1 FROM users u WHERE u.tenant=h.tenant AND u.user_id=h.user_id AND u.body LIKE '%\"is_bot\":true%') GROUP BY h.user_id ORDER BY n DESC,reached,h.user_id LIMIT ?"
    )
}
/// 發言排名抽獎's winners with their message counts (see [`talk_ranking_sql`]).
async fn talk_ranking(
    db: &Database,
    tx: &mut sqlx::Transaction<'_, sqlx::Any>,
    scope: &Scope,
    lottery: &Lottery,
    at: i64,
) -> Result<Vec<(i64, i64)>> {
    let end = counted_until(lottery, at);
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(&db.sql(&talk_ranking_sql()))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(lottery.published_at)
        .bind(end)
        .bind(lottery.winners as i64)
        .fetch_all(&mut **tx)
        .await?;
    Ok(rows.into_iter().map(|(user, n, _)| (user, n)).collect())
}
/// 發言排名抽獎's standing so far: the first `limit` talkers with their
/// accepted messages, as the draw would rank them now (/lottery and the
/// contest's page).
pub async fn talk_standings(
    db: &Database,
    scope: &Scope,
    lottery: &Lottery,
    limit: i64,
    at: i64,
) -> Result<Vec<(i64, i64)>> {
    let end = counted_until(lottery, at);
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(&db.sql(&talk_ranking_sql()))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(lottery.published_at)
        .bind(end)
        .bind(limit)
        .fetch_all(&db.pool)
        .await?;
    Ok(rows.into_iter().map(|(user, n, _)| (user, n)).collect())
}
/// The group's lotteries under way, the one ending first first, each with
/// its entries so far (/lottery, 09-30).
pub async fn under_way(db: &Database, scope: &Scope) -> Result<Vec<(Lottery, i64)>> {
    let rows: Vec<(String, String)> = sqlx::query_as(&db.sql(
        "SELECT id,body FROM lotteries WHERE tenant=? AND chat_id=? AND state='active' ORDER BY closes_at,id",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_all(&db.pool)
    .await?;
    let mut found = vec![];
    for (id, body) in rows {
        let Ok(lottery) = serde_json::from_str::<Lottery>(&body) else {
            continue;
        };
        let entries: i64 =
            sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM lottery_entries WHERE lottery_id=?"))
                .bind(&id)
                .fetch_one(&db.pool)
                .await?;
        found.push((lottery, entries));
    }
    // One without a draw time (drawn at an entry count) comes last.
    found.sort_by_key(|(lottery, _)| (lottery.closes_at == 0, lottery.closes_at));
    Ok(found)
}
/// The group's 邀請抽獎 under way that ends first, with `user`'s successful
/// invites in it so far (for /link, 09-30); `None` when there is none.
pub async fn invite_progress(
    db: &Database,
    scope: &Scope,
    user: i64,
    at: i64,
) -> Result<Option<(Lottery, i64)>> {
    let bodies: Vec<String> = sqlx::query_scalar(&db.sql(
        "SELECT body FROM lotteries WHERE tenant=? AND chat_id=? AND state='active' ORDER BY closes_at,id",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_all(&db.pool)
    .await?;
    let Some(contest) = bodies
        .iter()
        .filter_map(|body| serde_json::from_str::<Lottery>(body).ok())
        .find(|lottery| lottery.kind == Kind::Invite)
    else {
        return Ok(None);
    };
    let count = invite_count(db, scope, &contest, user, at).await?;
    Ok(Some((contest, count)))
}
pub async fn draw(db: &Database, scope: &Scope, id: &str, at: i64) -> Result<Vec<i64>> {
    let mut tx = db.pool.begin().await?;
    let changed=sqlx::query(&db.sql("UPDATE lotteries SET state='drawing' WHERE id=? AND tenant=? AND chat_id=? AND state='active'")).bind(id).bind(&scope.tenant).bind(scope.chat).execute(&mut *tx).await?;
    let row: Option<(String, String, String)> = sqlx::query_as(
        &db.sql("SELECT body,state,result FROM lotteries WHERE id=? AND tenant=? AND chat_id=?"),
    )
    .bind(id)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((body, state, result)) = row else {
        bail!("抽獎不存在。");
    };
    if changed.rows_affected() == 0 {
        if state == "drawn" {
            return Ok(serde_json::from_str(&result)?);
        }
        bail!("抽獎目前無法開獎。");
    }
    let lottery: Lottery = serde_json::from_str(&body)?;
    // 邀請抽獎 ranks its inviters and 發言排名抽獎 its talkers (their counts
    // go into the results); the other kinds draw their entries at random.
    let (users, invited): (Vec<i64>, Vec<i64>) = if lottery.kind == Kind::Invite {
        invite_ranking(db, &mut tx, scope, &lottery, at)
            .await?
            .into_iter()
            .unzip()
    } else if lottery.kind == Kind::Talk {
        talk_ranking(db, &mut tx, scope, &lottery, at)
            .await?
            .into_iter()
            .unzip()
    } else {
        let mut users: Vec<i64> = sqlx::query_scalar(
            &db.sql("SELECT user_id FROM lottery_entries WHERE lottery_id=? ORDER BY user_id"),
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        users.shuffle(&mut rand::rngs::OsRng);
        users.truncate(lottery.winners);
        (users, vec![])
    };
    sqlx::query(&db.sql("UPDATE lotteries SET state='drawn',result=? WHERE id=?"))
        .bind(serde_json::to_string(&users)?)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let settings: Settings = db.settings_tx(&mut tx, scope, "lottery").await?;
    let l = |tw, cn, en| crate::bot::lang::choose(&lottery.language, tw, cn, en);
    let mut lines = vec![];
    for (index, user) in users.iter().enumerate() {
        let invites = invited
            .get(index)
            .map(|n| {
                if lottery.kind == Kind::Talk {
                    format!(
                        " — {} {n}{}",
                        l("發言", "发言", "talked"),
                        l(" 則", " 条", "")
                    )
                } else {
                    format!(
                        " — {} {n}{}",
                        l("邀請", "邀请", "invited"),
                        l(" 人", " 人", "")
                    )
                }
            })
            .unwrap_or_default();
        lines.push(format!(
            "{}. <a href=\"tg://user?id={user}\">{user}</a>{invites}",
            index + 1
        ));
        if settings.notify_winners {
            let prize = lottery
                .prizes
                .get(index)
                .or(lottery.prizes.last())
                .map(String::as_str)
                .unwrap_or(l(
                    "請聯絡管理員領取",
                    "请联系管理员领取",
                    "Contact a group administrator",
                ));
            let effect = Effect::message(
                *user,
                format!(
                    "{}\n{}\n{}：{}\n{}",
                    l("恭喜得獎！", "恭喜中奖！", "You won!"),
                    lottery.title,
                    l("群組", "群组", "Group"),
                    scope.chat,
                    prize
                ),
            );
            db.enqueue_tx(
                &mut tx,
                &format!("lottery-winner:{id}:{user}"),
                &scope.tenant,
                *user,
                "telegram",
                &serde_json::to_value(effect)?,
                at,
            )
            .await?;
        }
    }
    if lines.is_empty() {
        lines.push(
            l(
                "沒有符合條件的參加者。",
                "没有符合条件的参加者。",
                "No eligible participants.",
            )
            .into(),
        );
    }
    let heading = if lottery.kind == Kind::Invite {
        l(
            "開獎結果（依成功邀請人數）",
            "开奖结果（按成功邀请人数）",
            "Results (by successful invites)",
        )
    } else if lottery.kind == Kind::Talk {
        l(
            "開獎結果（依發言數）",
            "开奖结果（按发言条数）",
            "Results (by messages)",
        )
    } else {
        l("開獎結果", "开奖结果", "Lottery results")
    };
    for (index, chunk) in lines.chunks(20).enumerate() {
        let mut result = Effect::new(
            "sendMessage",
            json!({"chat_id":scope.chat,"text":format!("{}\n{heading}\n{}",crate::bot::lang::escape_html(&lottery.title),chunk.join("\n")),"parse_mode":"HTML"}),
        );
        result = crate::bot::ui::with_back(
            result,
            crate::bot::ui::button(
                l("返回抽獎列表", "返回抽奖列表", "Back to lotteries"),
                format!("lib:lot:{}:0", scope.chat),
            ),
        );
        result = crate::bot::ui::with_back(result, crate::bot::ui::home_back(&lottery.language));
        guard(&mut result, id, "drawn");
        if index == 0 {
            AfterSend {
                pin: settings.pin_result,
                unpin_slot: format!("lottery:{id}"),
                record_slot: format!("lottery-result:{id}"),
                ..Default::default()
            }
            .attach(&mut result)?;
        }
        let key = if index == 0 {
            format!("lottery-result:{id}")
        } else {
            format!("lottery-result:{id}:{index}")
        };
        db.enqueue_tx(
            &mut tx,
            &key,
            &scope.tenant,
            scope.chat,
            "telegram",
            &serde_json::to_value(result)?,
            at,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(users)
}
pub async fn cancel(db: &Database, scope: &Scope, id: &str) -> Result<bool> {
    let mut tx = db.pool.begin().await?;
    let changed=sqlx::query(&db.sql("UPDATE lotteries SET state='cancelled' WHERE id=? AND tenant=? AND chat_id=? AND state='active'")).bind(id).bind(&scope.tenant).bind(scope.chat).execute(&mut *tx).await?;
    if changed.rows_affected() == 0 {
        return Ok(false);
    }
    let body: String = sqlx::query_scalar(&db.sql("SELECT body FROM lotteries WHERE id=?"))
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    let lottery: Lottery = serde_json::from_str(&body)?;
    if lottery.kind == Kind::Points && lottery.cost > 0 {
        let users: Vec<i64> = sqlx::query_scalar(
            &db.sql("SELECT user_id FROM lottery_entries WHERE lottery_id=? ORDER BY user_id"),
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        for user in users {
            points::adjust_tx(
                db,
                &mut tx,
                scope,
                user,
                lottery.cost,
                &format!("lottery-refund:{id}"),
                "lottery_refund",
            )
            .await?;
        }
    }
    let mut notice = Effect::message(
        scope.chat,
        format!(
            "{}\n{}",
            lottery.title,
            if lottery.kind.ranked() {
                // Nobody paid to enter: there is no refund to mention.
                crate::bot::lang::choose(
                    &lottery.language,
                    "活動已取消。",
                    "活动已取消。",
                    "This contest was cancelled.",
                )
            } else {
                crate::bot::lang::choose(
                    &lottery.language,
                    "活動已取消，已收取的參加積分已退還。",
                    "活动已取消，已收取的参加积分已退还。",
                    "This lottery was cancelled. Charged entry points were refunded.",
                )
            }
        ),
    );
    notice = crate::bot::ui::with_back(
        notice,
        crate::bot::ui::button(
            crate::bot::lang::choose(
                &lottery.language,
                "返回抽獎列表",
                "返回抽奖列表",
                "Back to lotteries",
            ),
            format!("lib:lot:{}:0", scope.chat),
        ),
    );
    notice = crate::bot::ui::with_back(notice, crate::bot::ui::home_back(&lottery.language));
    guard(&mut notice, id, "cancelled");
    AfterSend {
        unpin_slot: format!("lottery:{id}"),
        ..Default::default()
    }
    .attach(&mut notice)?;
    db.enqueue_tx(
        &mut tx,
        &format!("lottery-cancel:{id}"),
        &scope.tenant,
        scope.chat,
        "telegram",
        &serde_json::to_value(notice)?,
        crate::db::now(),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}
