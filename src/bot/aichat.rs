//! AI 助手's private pages beside its settings (09-28): the group's sticker
//! library, which an answer's `{tz:表情}` marker picks from, and clearing the
//! group's conversations. Callbacks `aic:<chat>:<action>[:<revision>[:<i>]]`;
//! stickers are added by sending them in the private chat while the library
//! waits for them (session `aichat_ui`). Viewing uses the cached member
//! record, every change asks the platform live; a change made from a page
//! whose library has changed since is refused (the settings' revision).
use super::{engine::Engine, lang, settings, ui};
use crate::{
    engagement::aichat::{self, MAX_STICKERS, MODULE, Settings, Sticker},
    model::{Callback, Effect, Message, Scope},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

pub fn handles(data: &str) -> bool {
    data.split(':').next() == Some("aic")
}
/// The session module of the sticker input.
const SESSION: &str = "aichat_ui";

impl Engine {
    pub(super) async fn aichat_callback(
        &self,
        callback: &Callback,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = callback.from.id;
        let (language, _) = self.db.preferences(&self.tenant, user).await?;
        let tr = |a, b, c| lang::choose(&language, a, b, c);
        let parts: Vec<&str> = callback.data.split(':').collect();
        let part = |i: usize| parts.get(i).copied().context("按鈕資料無效。");
        let chat: i64 = part(1)?.parse().context("按鈕資料無效。")?;
        let revision = || -> Result<i64> { part(3)?.parse().context("按鈕資料無效。") };
        let scope = self.scope(chat);
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        settings::cancel(&self.db, &self.tenant, user).await?;
        let page = match part(2)? {
            "stk" => {
                self.require_manage_view(chat, user, at).await?;
                self.sticker_page(chat, user, &language, false).await?
            }
            // Stickers sent in this private chat go to the library until ✅.
            "stkadd" => {
                self.require_manage_view(chat, user, at).await?;
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    user,
                    &settings::Session {
                        chat,
                        module: SESSION.into(),
                        field: "sticker".into(),
                        origin: ui::callback_origin(callback, self.bot_id),
                        sub: None,
                    },
                    at,
                )
                .await?;
                self.sticker_page(chat, user, &language, true).await?
            }
            "stkdel" => {
                self.require_manage(chat, user).await?;
                let index: usize = part(4)?.parse().context("按鈕資料無效。")?;
                self.edit_stickers(&scope, Some(revision()?), |stickers| {
                    ensure!(index < stickers.len(), "貼圖庫已更新，請重新開啟。");
                    stickers.remove(index);
                    Ok(())
                })
                .await?;
                self.db
                    .audit(
                        &scope,
                        user,
                        "aichat_sticker",
                        &json!({"action":"remove","index":index}),
                    )
                    .await?;
                self.sticker_page(chat, user, &language, false).await?
            }
            "stkclr" => {
                self.require_manage_view(chat, user, at).await?;
                ui::menu(
                    user,
                    format!(
                        "🖼 <b>{}</b>\n\n{}",
                        tr("清空貼紙庫", "清空贴纸库", "Clear the sticker library"),
                        tr(
                            "確定清空本群的貼紙庫？",
                            "确定清空本群的贴纸库？",
                            "Remove every sticker of this group's library?",
                        )
                    ),
                    vec![
                        vec![ui::button(
                            tr("🗑 確認清空", "🗑 确认清空", "🗑 Clear"),
                            format!("aic:{chat}:stkclryes:{}", revision()?),
                        )],
                        vec![ui::button(
                            tr("« 返回", "« 返回", "« Back"),
                            format!("aic:{chat}:stk"),
                        )],
                    ],
                )
            }
            "stkclryes" => {
                self.require_manage(chat, user).await?;
                self.edit_stickers(&scope, Some(revision()?), |stickers| {
                    stickers.clear();
                    Ok(())
                })
                .await?;
                self.db
                    .audit(&scope, user, "aichat_sticker", &json!({"action":"clear"}))
                    .await?;
                effects[0].body["text"] = json!(tr(
                    "貼紙庫已清空。",
                    "贴纸库已清空。",
                    "The sticker library is empty now."
                ));
                self.sticker_page(chat, user, &language, false).await?
            }
            "forget" => {
                self.require_manage_view(chat, user, at).await?;
                ui::menu(
                    user,
                    format!(
                        "🧹 <b>{}</b>\n\n{}",
                        tr("清空對話記憶", "清空对话记忆", "Clear the conversations"),
                        tr(
                            "確定清空本群所有 AI 對話記憶？記憶裡的提問與回答內容會立刻刪除，AI 不再記得；提問次數仍計入頻率與額度。",
                            "确定清空本群所有 AI 对话记忆？记忆里的提问与回答内容会立即删除，AI 不再记得；提问次数仍计入频率与额度。",
                            "Clear every AI conversation of this group? The questions and answers it remembers are removed at once and the AI forgets them; the questions still count toward the limits.",
                        )
                    ),
                    vec![
                        vec![ui::button(
                            tr("🧹 確認清空", "🧹 确认清空", "🧹 Clear"),
                            format!("aic:{chat}:forgetyes"),
                        )],
                        vec![ui::button(
                            tr("« 返回", "« 返回", "« Back"),
                            format!("m:{chat}:{MODULE}:more"),
                        )],
                    ],
                )
            }
            "forgetyes" => {
                self.require_manage(chat, user).await?;
                let removed = aichat::forget(self, &scope).await?;
                self.db
                    .audit(&scope, user, "aichat_forget", &json!({"answers":removed}))
                    .await?;
                effects[0].body["text"] = json!(tr(
                    "已清空本群的 AI 對話記憶。",
                    "已清空本群的 AI 对话记忆。",
                    "This group's AI conversations are cleared."
                ));
                settings::panel_in_sub(&self.db, &scope, MODULE, Some("more"), user, &language)
                    .await?
            }
            _ => bail!("按鈕資料無效。"),
        };
        effects.push(page);
        Ok(effects)
    }
    /// A sticker sent while the library waits for one (session `aichat_ui`):
    /// kept once (by its unique id) with its emoji (❓ without), then the
    /// library again, still waiting for the next.
    pub(super) async fn aichat_input(
        &self,
        session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = message.from.as_ref().context("缺少使用者。")?;
        ensure!(session.field == "sticker", "無效輸入狀態。");
        let chat = session.chat;
        self.require_manage(chat, user.id).await?;
        let sticker = message.extra.get("sticker").context("請傳送貼圖。")?;
        let (Some(file_id), Some(unique_id)) = (
            sticker["file_id"].as_str(),
            sticker["file_unique_id"].as_str(),
        ) else {
            bail!("請傳送貼圖。");
        };
        let item = Sticker {
            file_id: file_id.into(),
            unique_id: unique_id.into(),
            emoji: sticker["emoji"]
                .as_str()
                .filter(|e| !e.is_empty())
                .unwrap_or("❓")
                .into(),
        };
        let scope = self.scope(chat);
        let mut added = false;
        self.edit_stickers(&scope, None, |stickers| {
            if !stickers.iter().any(|s| s.unique_id == item.unique_id) {
                ensure!(stickers.len() < MAX_STICKERS, "貼圖庫最多 30 張。");
                stickers.push(item);
                added = true;
            }
            Ok(())
        })
        .await?;
        if added {
            self.db
                .audit(&scope, user.id, "aichat_sticker", &json!({"action":"add"}))
                .await?;
        }
        settings::save_session(&self.db, &self.tenant, user.id, session, at).await?;
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        Ok(vec![
            self.sticker_page(chat, message.chat.id, &language, true)
                .await?,
        ])
    }
    /// Change the library in one transaction; with `revision`, only while
    /// the settings are still the ones that page showed.
    async fn edit_stickers<F>(&self, scope: &Scope, revision: Option<i64>, edit: F) -> Result<()>
    where
        F: FnOnce(&mut Vec<Sticker>) -> Result<()> + Send,
    {
        let mut tx = self.db.pool.begin().await?;
        let created = sqlx::query(&self.db.sql(
            "INSERT OR IGNORE INTO settings (tenant,chat_id,module,body) VALUES (?,?,?,'{}')",
        ))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(MODULE)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        // A page drawn before the settings existed showed revision 0.
        let checked = revision.filter(|r| !(created && *r == 0));
        let sql = self.db.sql(if checked.is_some() {
            "UPDATE settings SET revision=revision+1 WHERE tenant=? AND chat_id=? AND module=? AND revision=?"
        } else {
            "UPDATE settings SET revision=revision+1 WHERE tenant=? AND chat_id=? AND module=?"
        });
        let mut bump = sqlx::query(&sql)
            .bind(&scope.tenant)
            .bind(scope.chat)
            .bind(MODULE);
        if let Some(revision) = checked {
            bump = bump.bind(revision);
        }
        let bumped = bump.execute(&mut *tx).await?;
        ensure!(bumped.rows_affected() == 1, "貼圖庫已更新，請重新開啟。");
        let body: String = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT body FROM settings WHERE tenant=? AND chat_id=? AND module=?"),
        )
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(MODULE)
        .fetch_one(&mut *tx)
        .await?;
        let mut value: Value = serde_json::from_str(&body)?;
        let mut stickers: Vec<Sticker> =
            serde_json::from_value(value["stickers"].clone()).unwrap_or_default();
        edit(&mut stickers)?;
        ensure!(stickers.len() <= MAX_STICKERS, "貼圖庫最多 30 張。");
        value["stickers"] = serde_json::to_value(&stickers)?;
        sqlx::query(
            &self
                .db
                .sql("UPDATE settings SET body=? WHERE tenant=? AND chat_id=? AND module=?"),
        )
        .bind(serde_json::to_string(&value)?)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(MODULE)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
    /// 🖼 贴纸库: what it is for, its stickers (🗑 each), adding and clearing;
    /// `adding`: waiting for stickers in this chat.
    async fn sticker_page(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
        adding: bool,
    ) -> Result<Effect> {
        let tr = |a, b, c| lang::choose(language, a, b, c);
        let (settings, revision): (Settings, i64) =
            self.db.settings_snapshot(&self.scope(chat), MODULE).await?;
        let mut text = format!(
            "🖼 <b>{}</b>\n\n{}",
            tr("貼紙庫", "贴纸库", "Sticker library"),
            tr(
                "AI 回答裡寫 {tz:表情} 時，從這裡挑同表情的貼紙，沒有同表情就隨機一張。最多 {max} 張，目前 {n} 張。",
                "AI 回答里写 {tz:表情} 时，从这里挑同表情的贴纸，没有同表情就随机一张。最多 {max} 张，当前 {n} 张。",
                "When an answer writes {tz:emoji}, a sticker with that emoji is picked from here, else any. Up to {max}; {n} now.",
            )
            .replace("{max}", &MAX_STICKERS.to_string())
            .replace("{n}", &settings.stickers.len().to_string())
        );
        if !settings.interactions {
            text.push_str("\n\n⚠️ ");
            text.push_str(tr(
                "「貼紙與骰子」目前關閉，貼紙不會發出。",
                "「贴纸与骰子」目前关闭，贴纸不会发出。",
                "\"Stickers and dice\" is off: no sticker is sent.",
            ));
        }
        if adding {
            text.push_str("\n\n👉 ");
            text.push_str(tr(
                "請在這裡傳送貼紙，一次一張，可以連續傳；傳完按「完成」。",
                "请在这里发送贴纸，一次一张，可以连续发；发完点「完成」。",
                "Send stickers here, one at a time, as many as you like; tap Done when finished.",
            ));
        }
        let mut rows: Vec<Vec<Value>> = vec![];
        if !adding {
            let cells: Vec<Value> = settings
                .stickers
                .iter()
                .enumerate()
                .map(|(i, sticker)| {
                    ui::button(
                        format!("🗑 {}", sticker.emoji),
                        format!("aic:{chat}:stkdel:{revision}:{i}"),
                    )
                })
                .collect();
            rows.extend(cells.chunks(5).map(<[Value]>::to_vec));
        }
        rows.push(if adding {
            vec![ui::button(
                tr("✅ 完成", "✅ 完成", "✅ Done"),
                format!("aic:{chat}:stk"),
            )]
        } else {
            let mut row = vec![ui::button(
                tr("➕ 添加貼紙", "➕ 添加贴纸", "➕ Add stickers"),
                format!("aic:{chat}:stkadd"),
            )];
            if !settings.stickers.is_empty() {
                row.push(ui::button(
                    tr("🗑 清空", "🗑 清空", "🗑 Clear"),
                    format!("aic:{chat}:stkclr:{revision}"),
                ));
            }
            row
        });
        rows.push(vec![ui::button(
            tr("« 返回", "« 返回", "« Back"),
            format!("m:{chat}:{MODULE}"),
        )]);
        Ok(ui::menu(destination, text, rows))
    }
}
