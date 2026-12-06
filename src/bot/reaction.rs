use super::{
    engine::{Engine, is_member},
    lang,
    permission::Permission,
};
use crate::{
    content::delivery,
    model::{Effect, Message, Update, User},
    moderation::reaction,
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

fn tr<'a>(language: &str, text: [&'a str; 3]) -> &'a str {
    lang::choose(language, text[0], text[1], text[2])
}
fn menu(chat: i64, text: String, rows: Vec<Vec<Value>>) -> Effect {
    Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":text,"parse_mode":"HTML","_ui":true,"reply_markup":{"inline_keyboard":rows}}),
    )
}
pub(crate) fn status<'a>(language: &str, value: &str) -> &'a str {
    tr(
        language,
        match value {
            "queued" | "pending" => ["等待執行", "等待执行", "Pending"],
            "active" => ["答題中", "答题中", "Open"],
            "closed" => ["已結束", "已结束", "Closed"],
            "done" => ["完成", "完成", "Done"],
            "running" => ["執行中", "执行中", "Running"],
            "delivered" => ["平台已確認", "平台已确认", "Platform confirmed"],
            "cancelled" => [
                "已取消或權限不符",
                "已取消或权限不符",
                "Cancelled or permission denied",
            ],
            "uncertain" => [
                "結果不明，需核對",
                "结果不明，需要核对",
                "Unknown outcome; review required",
            ],
            "failed" | "delivery_failed" => {
                ["失敗，需核對", "失败，需要核对", "Failed; review required"]
            }
            "confirmed" => ["已確認處理名單", "已确认处理名单", "Targets confirmed"],
            "removed" => ["已刪除", "已删除", "Deleted"],
            _ => ["等待確認", "等待确认", "Awaiting confirmation"],
        },
    )
}
impl Engine {
    pub(crate) async fn create_reaction(
        &self,
        chat: i64,
        user: &User,
        language: &str,
        request: &str,
        at: i64,
    ) -> Result<reaction::Test> {
        if user.is_bot {
            bail!("機器人不能發起測試。");
        }
        // Starting a test posts in the group: asked live, all at once, judged
        // in the original order.
        let (manage, pair, info) = tokio::join!(
            self.require_manage(chat, user.id),
            self.require_bot_as(chat, Permission::Manage, true),
            self.chat_as(chat, true)
        );
        manage?;
        pair?;
        let info = info?;
        if !matches!(info["type"].as_str(), Some("group" | "supergroup")) {
            bail!("反應測試只適用群組。");
        }
        reaction::start(&self.db, &self.scope(chat), user.id, language, request, at).await
    }
    pub(super) async fn start_reaction(
        &self,
        update: &Update,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = message.from.as_ref().context("找不到發起者。");
        let user = user?;
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        self.create_reaction(
            message.chat.id,
            user,
            &language,
            &format!("update:{}", update.update_id),
            at,
        )
        .await?;
        Ok(vec![])
    }
    pub(super) async fn reaction_callback(&self, update: &Update, at: i64) -> Result<Vec<Effect>> {
        let cb = update.callback_query.as_ref().context("缺少按鈕事件。");
        let cb = cb?;
        // Management views open privately even from the public result message.
        let destination = cb.from.id;
        self.db.save_user(&self.tenant, &cb.from).await?;
        let (language, _) = self.db.preferences(&self.tenant, cb.from.id).await?;
        let parts: Vec<&str> = cb.data.split(':').collect();
        let part = |index| parts.get(index).copied().context("按鈕資料無效。");
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":cb.id}),
        )];
        match part(0)? {
            "rxnew" => {
                self.create_reaction(
                    part(1)?.parse()?,
                    &cb.from,
                    &language,
                    &format!("callback:{}", cb.id),
                    at,
                )
                .await?;
                effects.push(menu(destination,tr(&language,["已安排群組反應測試，發送確認後開始計時。","已安排群组反应测试，发送确认后开始计时。","The group reaction test is queued. Timing starts after delivery is confirmed."]).into(),vec![vec![super::ui::button(tr(&language,["返回測試列表","返回测试列表","Back to tests"]), format!("rxlist:{}:0", part(1)?))]]));
            }
            "rxlist" => {
                let chat = part(1)?.parse()?;
                let page: usize = part(2)?.parse()?;
                self.require_manage_as(chat, cb.from.id, false).await?;
                let records = reaction::list(&self.db, &self.scope(chat), page).await?;
                let mut rows = vec![vec![
                    json!({"text":tr(&language,["在本群發起測試","在本群发起测试","Start a test in this group"]),"callback_data":format!("rxnew:{chat}")}),
                ]];
                for r in &records {
                    rows.push(vec![json!({"text":format!("{} · {}",&r.id[..8],status(&language,&r.state)),"callback_data":format!("rx:{}:view:0",r.id)})]);
                }
                let mut nav = vec![];
                if page > 0 {
                    nav.push(
                        json!({"text":"←","callback_data":format!("rxlist:{chat}:{}",page-1)}),
                    );
                }
                if records.len() == 10 {
                    nav.push(
                        json!({"text":"→","callback_data":format!("rxlist:{chat}:{}",page+1)}),
                    );
                }
                if !nav.is_empty() {
                    rows.push(nav);
                }
                rows.push(vec![json!({"text":format!("« {}",super::ui::text(&language,"back")),"callback_data":format!("manage:{chat}")})]);
                effects.push(menu(
                    cb.from.id,
                    format!(
                        "{}\n{chat}",
                        tr(
                            &language,
                            ["反應測試紀錄", "反应测试记录", "Reaction test records"]
                        )
                    ),
                    rows,
                ));
            }
            "rxconfirm" | "rxcancel" | "rxstatus" => {
                let action = reaction::action(&self.db, &self.tenant, part(1)?).await?;
                self.require_scope(action.test.scope.chat).await?;
                if action.actor != cb.from.id {
                    bail!("請由發起確認的管理員操作。");
                }
                if part(0)? == "rxstatus" {
                    // rxstatus only shows the action.
                    self.require_manage_as(action.test.scope.chat, cb.from.id, false)
                        .await?;
                } else {
                    self.reaction_decide(&action, cb.from.id, part(0)? == "rxcancel", at)
                        .await?;
                }
                let action = reaction::action(&self.db, &self.tenant, &action.id).await?;
                effects.push(self.reaction_status(&action, &language).await?);
            }
            "rx" => {
                let mut test = reaction::get(&self.db, &self.tenant, part(1)?).await?;
                self.require_scope(test.scope.chat).await?;
                match part(2)? {
                    "a" => {
                        let received = self
                            .db
                            .received_millis(&self.tenant, update.update_id, at * 1000)
                            .await?;
                        if test.state == "queued" {
                            delivery::finish(
                                &self.db,
                                &self.tenant,
                                &format!("rx-publish:{}", test.id),
                                at,
                            )
                            .await?;
                            test = reaction::get(&self.db, &self.tenant, &test.id).await?;
                        }
                        let message = cb.message.as_ref().context("請使用原群組題目的按鈕。");
                        let message = message?;
                        // The answer's time is taken at receipt; membership
                        // comes from the short-lived cache.
                        if !is_member(&self.member_as(test.scope.chat, cb.from.id, false).await?) {
                            bail!("請在所屬群組參加測試。");
                        }
                        let added = reaction::answer(
                            &self.db,
                            &self.tenant,
                            &test.id,
                            &cb.from,
                            message.chat.id,
                            message.message_id,
                            part(3)?.parse()?,
                            update.update_id,
                            received,
                            at,
                        )
                        .await?;
                        effects[0].body["text"] = json!(tr(
                            &language,
                            if added {
                                [
                                    "已記錄首次回答。",
                                    "已记录首次回答。",
                                    "Your first answer was recorded.",
                                ]
                            } else {
                                [
                                    "已參加，保留首次回答。",
                                    "已参加，保留首次回答。",
                                    "Already answered; your first answer is retained.",
                                ]
                            }
                        ));
                    }
                    "view" => {
                        self.require_manage_as(test.scope.chat, cb.from.id, false)
                            .await?;
                        if test.state == "removed" {
                            bail!("這筆反應測試紀錄已刪除。");
                        }
                        let answers = reaction::answers(&self.db, &test).await?;
                        let mut panel =
                            reaction::result(&test, &answers, cb.from.id, part(3)?.parse()?)?;
                        panel.body["_ui"] = json!(true);
                        let actions:Vec<String>=sqlx::query_scalar(&self.db.sql("SELECT id FROM reaction_actions WHERE tenant=? AND test_id=? AND actor=? ORDER BY expires_at DESC LIMIT 5"))
                            .bind(&self.tenant).bind(&test.id).bind(cb.from.id).fetch_all(&self.db.pool).await?;
                        for id in actions {
                            panel.body["reply_markup"]["inline_keyboard"].as_array_mut().unwrap().push(json!([{"text":tr(&language,["查看處理狀態","查看处理状态","View action status"]),"callback_data":format!("rxstatus:{id}")}]));
                        }
                        effects.push(panel);
                    }
                    // 10-01: delete a finished record from the private view.
                    // Asking shows the record from the cache; confirming
                    // changes data, so it asks the platform live.
                    "del" => {
                        let chat = test.scope.chat;
                        if part(3).ok() != Some("yes") {
                            self.require_manage_as(chat, cb.from.id, false).await?;
                            if !reaction::removable(&test) {
                                bail!("測試還沒結束，結束後才能刪除。");
                            }
                            let text = format!(
                                "{}\n{}",
                                tr(
                                    &language,
                                    [
                                        "確定刪除這筆反應測試紀錄？",
                                        "确定删除这条反应测试记录？",
                                        "Delete this reaction test record?"
                                    ]
                                ),
                                tr(
                                    &language,
                                    [
                                        "會從列表移除，群裡的題目訊息也一併刪除；答題與處置紀錄仍保留在資料庫。",
                                        "会从列表移除，群里的题目消息也一并删除；答题与处置记录仍保留在数据库。",
                                        "It leaves the list and the question message in the group is deleted; answers and actions stay on record."
                                    ]
                                )
                            );
                            effects.push(menu(
                                destination,
                                text,
                                vec![vec![
                                    super::ui::button(
                                        tr(&language, ["確認刪除", "确认删除", "Delete"]),
                                        format!("rx:{}:del:yes", test.id),
                                    ),
                                    super::ui::button(
                                        format!("« {}", super::ui::text(&language, "back")),
                                        format!("rx:{}:view:0", test.id),
                                    ),
                                ]],
                            ));
                        } else {
                            self.reaction_remove(&test, cb.from.id, at).await?;
                            effects.push(menu(
                                destination,
                                tr(
                                    &language,
                                    [
                                        "已刪除這筆反應測試紀錄。",
                                        "已删除这条反应测试记录。",
                                        "The reaction test record was deleted.",
                                    ],
                                )
                                .into(),
                                vec![
                                    vec![
                                        super::ui::button(
                                            tr(
                                                &language,
                                                ["返回測試列表", "返回测试列表", "Back to tests"],
                                            ),
                                            format!("rxlist:{chat}:0"),
                                        ),
                                        super::ui::group_back(&language, chat),
                                    ],
                                    vec![super::ui::home_back(&language)],
                                ],
                            ));
                        }
                    }
                    "ban" | "blacklist" => {
                        let action = self
                            .reaction_propose(&test, cb.from.id, part(2)?, part(3)?, &cb.id, at)
                            .await?;
                        let answers = reaction::answers(&self.db, &test).await?;
                        let label = tr(
                            &language,
                            if action.kind == "ban" {
                                ["封禁所列帳號", "封禁所列帐号", "Ban listed accounts"]
                            } else {
                                [
                                    "加入共享黑名單",
                                    "加入共享黑名单",
                                    "Add to the shared blacklist",
                                ]
                            },
                        );
                        for chunk in action.targets.chunks(20) {
                            let mut lines = vec![format!(
                                "{} · {} {}",
                                lang::escape_html(label),
                                action.targets.len(),
                                tr(&language, ["人", "人", "accounts"])
                            )];
                            for id in chunk {
                                let answer = answers
                                    .iter()
                                    .find(|a| a.user == *id)
                                    .context("缺少答題紀錄。");
                                let answer = answer?;
                                lines.push(format!(
                                    "{} · {} · {} ms",
                                    id,
                                    lang::escape_html(
                                        &answer.name.chars().take(32).collect::<String>()
                                    ),
                                    answer.elapsed_ms
                                ));
                            }
                            // Detailed evidence is a report, not another navigation menu.
                            effects.push(Effect::new("sendMessage", json!({"chat_id":destination,"text":lines.join("\n"),"parse_mode":"HTML"})));
                        }
                        let text = format!(
                            "{}\n{}\n{}",
                            label,
                            tr(
                                &language,
                                [
                                    "請先核對名單。執行時會再次檢查權限，並跳過自己與管理員。",
                                    "请先核对名单。执行时会再次检查权限，并跳过自己与管理员。",
                                    "Review the targets. Permissions will be checked again; yourself and administrators will be skipped."
                                ]
                            ),
                            tr(
                                &language,
                                [
                                    "確認五分鐘內有效。",
                                    "确认五分钟内有效。",
                                    "Confirmation expires in five minutes."
                                ]
                            )
                        );
                        effects.push(menu(cb.from.id,text,vec![vec![json!({"text":tr(&language,["確認處理以上名單","确认处理以上名单","Confirm these targets"]),"callback_data":format!("rxconfirm:{}",action.id)}),json!({"text":tr(&language,["取消","取消","Cancel"]),"callback_data":format!("rxcancel:{}",action.id)})]]));
                    }
                    _ => bail!("按鈕資料無效。"),
                }
            }
            _ => bail!("按鈕資料無效。"),
        }
        Ok(effects)
    }
    /// A ban or shared-blacklist proposal for a finished test's suspects
    /// (`target` "all" or one member's number), awaiting its proposer's
    /// confirmation: rights from the cache, recorded once per `request`.
    pub(crate) async fn reaction_propose(
        &self,
        test: &reaction::Test,
        actor: i64,
        kind: &str,
        target: &str,
        request: &str,
        at: i64,
    ) -> Result<reaction::Action> {
        // A proposal: rxconfirm asks the platform live.
        let chat = test.scope.chat;
        let (manage, pair) = tokio::join!(
            self.require_manage_as(chat, actor, false),
            self.require_bot_as(chat, Permission::Restrict, false)
        );
        manage?;
        pair?;
        reaction::prepare(&self.db, test, actor, kind, target, request, at).await
    }
    /// A proposal confirmed (its bans or blacklist entries queued; rights
    /// asked live) or cancelled, by whoever proposed it only.
    pub(crate) async fn reaction_decide(
        &self,
        action: &reaction::Action,
        actor: i64,
        cancel: bool,
        at: i64,
    ) -> Result<()> {
        if action.actor != actor {
            bail!("請由發起確認的管理員操作。");
        }
        if cancel {
            return reaction::confirm(&self.db, action, actor, true, at).await;
        }
        // Confirming acts on members: asked live, at once.
        let chat = action.test.scope.chat;
        let (manage, pair) = tokio::join!(
            self.require_manage(chat, actor),
            self.require_bot_as(chat, Permission::Restrict, true)
        );
        manage?;
        pair?;
        reaction::confirm(&self.db, action, actor, false, at).await
    }
    /// A finished test's record deleted (10-01; asked live): off the list,
    /// its question in the group deleted; answers and actions stay on record.
    pub(crate) async fn reaction_remove(
        &self,
        test: &reaction::Test,
        actor: i64,
        at: i64,
    ) -> Result<()> {
        let chat = test.scope.chat;
        self.require_manage(chat, actor).await?;
        let message = reaction::remove(&self.db, test, actor, at).await?;
        if message > 0 {
            delivery::delete_later(&self.db, &self.scope(chat), message, at).await?;
        }
        Ok(())
    }
    async fn reaction_status(&self, action: &reaction::Action, language: &str) -> Result<Effect> {
        let states = reaction::action_status(&self.db, action).await?;
        let mut lines = vec![format!(
            "{} · {}",
            tr(language, ["處理狀態", "处理状态", "Action status"]),
            status(language, &action.state)
        )];
        for value in [
            "pending",
            "running",
            "delivered",
            "done",
            "failed",
            "uncertain",
            "cancelled",
        ] {
            let count = states.iter().filter(|(_, state, _)| state == value).count();
            if count > 0 {
                lines.push(format!("{}：{count}", status(language, value)));
            }
        }
        for (id, state, _) in states
            .iter()
            .filter(|(_, s, _)| matches!(s.as_str(), "failed" | "uncertain" | "cancelled"))
            .take(20)
        {
            lines.push(format!("{id} · {}", status(language, state)));
        }
        Ok(menu(
            action.actor,
            lines.join("\n"),
            vec![vec![
                json!({"text":tr(language,["更新處理狀態","更新处理状态","Refresh status"]),"callback_data":format!("rxstatus:{}",action.id)}),
                json!({"text":tr(language,["返回測試紀錄","返回测试记录","Back to test"]),"callback_data":format!("rx:{}:view:0",action.test.id)}),
            ]],
        ))
    }
}
