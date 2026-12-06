//! 入群驗證的私聊作答 (09-28, 業主「入群验证可以改成私信验证吗／群内验证太乱了」):
//! the group's notice links to the private chat (`/start v_<chat>_<nonce>`),
//! where the member gets the question, types a 驗證碼, the digits of a 語音
//! or a 智慧 answer (judged at `moderation::smart` when it is not a standard
//! one) or asks for a new one (`vr:<chat>:<nonce>`), or opens WebApp's page
//! (answered at `moderation::webapp`). The challenge itself lives in
//! `moderation::auth`.
use super::{engine::Engine, ui};
use crate::{
    content::migration,
    model::{Callback, Effect, Message, User},
    moderation::auth::{self, Mode, Refresh, Typed},
};
use anyhow::{Context, Result};
use serde_json::json;

/// 🔄 under a 驗證碼 picture, a 語音 recording or a 智慧 question.
pub fn handles(data: &str) -> bool {
    data.starts_with("vr:")
}

/// What the member is told in private of their answer's `outcome` in
/// `chat`, typed or judged: a hint, and after `auth::TRIES_PER_CODE` wrong
/// answers in a row the new question (`title`: the group's, needed only
/// then). A pass says nothing here: its confirmation follows the release
/// (`auth::pass_tx`).
pub(crate) fn told(
    chat: i64,
    user: i64,
    outcome: &Typed,
    title: &str,
    language: &str,
    at: i64,
) -> Result<Vec<Effect>> {
    let say = |key: &str| ui::hint(user, &ui::text(language, key));
    Ok(match outcome {
        Typed::Passed(_) => vec![],
        Typed::Wrong => vec![say("verify.wrong")],
        Typed::Rotated(challenge) => vec![
            ui::hint(
                user,
                &ui::text(language, "verify.rotated")
                    .replace("{n}", &auth::TRIES_PER_CODE.to_string()),
            ),
            auth::private_content(chat, challenge, title, language, at)?,
        ],
        Typed::Locked { .. } => vec![say("verify.locked")],
        Typed::Judge => vec![say("verify.judging")],
        Typed::Busy => vec![say("verify.busy")],
        Typed::Unjudged { counted: false } => vec![say("verify.judge_unavailable")],
        Typed::Unjudged { counted: true } => vec![say("verify.judge_unavailable_counted")],
    })
}

impl Engine {
    /// The group's title for the private question: as stored, else asked.
    pub(crate) async fn verify_title(&self, chat: i64) -> String {
        let stored: Option<String> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT title FROM chats WHERE tenant=? AND chat_id=?"),
        )
        .bind(&self.tenant)
        .bind(chat)
        .fetch_optional(&self.db.pool)
        .await
        .ok()
        .flatten();
        match stored.filter(|t| !t.is_empty()) {
            Some(title) => title,
            None => self
                .chat_as(chat, false)
                .await
                .ok()
                .and_then(|info| info["title"].as_str().map(str::to_owned))
                .unwrap_or_default(),
        }
    }
    /// `/start v_<chat>_<nonce>` in the private chat: the member's question.
    /// Anyone else's link, or one that ended, gets a line saying so rather
    /// than an error (it is not worth a retry).
    pub(crate) async fn verify_start_link(
        &self,
        payload: &str,
        user: &User,
        language: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let gone = || vec![ui::hint(user.id, &ui::text(language, "verify.gone"))];
        let Some((chat, nonce)) = auth::link_target(payload) else {
            return Ok(gone());
        };
        // A link from before the group became a supergroup.
        let chat = migration::resolve(&self.db, &self.tenant, chat).await?;
        if self.require_scope(chat).await.is_err() {
            return Ok(gone());
        }
        let scope = self.scope(chat);
        let Some(challenge) = auth::open(&self.db, &scope, user.id, nonce, at).await? else {
            return Ok(gone());
        };
        let title = self.verify_title(chat).await;
        Ok(vec![auth::private_content(
            chat, &challenge, &title, language, at,
        )?])
    }
    /// A message in the private chat while a shown 驗證碼, 語音 or 智慧
    /// question waits for it: the answer (to the group whose answer it is,
    /// else the one shown last; see `auth::awaiting`). `None` for everyone
    /// else, so settings input, appeals and the rest go on as before. The
    /// typed message is removed. `input_since`: when the member's open
    /// settings input was opened; a question shown before that leaves the
    /// text to the input (整體審查 09-29: the owners' /ai key, typed while a
    /// code waited, was taken as a wrong answer, kept unredacted and, for
    /// 智慧, sent to the AI judge).
    pub(super) async fn verify_typed(
        &self,
        message: &Message,
        input_since: Option<i64>,
        at: i64,
    ) -> Result<Option<Vec<Effect>>> {
        let Some(user) = &message.from else {
            return Ok(None);
        };
        let text = message.text();
        if text.trim().is_empty() {
            return Ok(None);
        }
        let Some((chat, shown)) =
            auth::awaiting(&self.db, &self.tenant, user.id, &text, at).await?
        else {
            return Ok(None);
        };
        if input_since.is_some_and(|since| since >= shown) {
            return Ok(None);
        }
        if !self.access.chat(chat) || migration::blocked(&self.db, &self.tenant, chat).await? {
            return Ok(None);
        }
        let scope = self.scope(chat);
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        let language = language.as_str();
        let Some(outcome) = auth::typed(&self.db, &scope, user.id, &text, language, at).await?
        else {
            return Ok(None);
        };
        match outcome {
            // The confirmation follows the release (see `auth::pass_tx`); a
            // 智慧 answer matched a standard one, without the AI.
            Typed::Passed(mode) => {
                self.db
                    .audit(
                        &scope,
                        user.id,
                        "verification_passed",
                        &json!({"mode":mode.key(),
                            "source":if mode == Mode::Smart {"smart_local"} else {"typed"}}),
                    )
                    .await?;
            }
            Typed::Locked { now: true } => {
                self.db
                    .audit(
                        &scope,
                        user.id,
                        "verification_locked",
                        &json!({"wrong":auth::MAX_WRONG}),
                    )
                    .await?;
            }
            _ => {}
        }
        let title = if matches!(outcome, Typed::Rotated(_)) {
            self.verify_title(chat).await
        } else {
            String::new()
        };
        let mut effects = told(chat, user.id, &outcome, &title, language, at)?;
        effects.push(Effect::delete(user.id, message.message_id));
        Ok(Some(effects))
    }
    /// 🔄 (`vr:<chat>:<nonce>`): a new picture, recording or question, up
    /// to `auth::MAX_REFRESH`; the button's answer says what happened.
    pub(super) async fn verify_refresh(&self, callback: &Callback, at: i64) -> Result<Vec<Effect>> {
        let (language, _) = self.db.preferences(&self.tenant, callback.from.id).await?;
        let parts: Vec<&str> = callback.data.split(':').collect();
        let chat: i64 = parts.get(1).context("按鈕資料無效。")?.parse()?;
        let nonce = parts.get(2).context("按鈕資料無效。")?;
        let scope = self.scope(chat);
        let outcome = auth::refresh(&self.db, &scope, callback.from.id, nonce, at).await?;
        let answer = |key: &str| {
            Effect::new(
                "answerCallbackQuery",
                json!({"callback_query_id":callback.id,"text":ui::text(&language, key)}),
            )
        };
        Ok(match outcome {
            Refresh::New(challenge) => {
                let title = self.verify_title(chat).await;
                vec![
                    answer("verify.refreshed"),
                    auth::private_content(chat, &challenge, &title, &language, at)?,
                ]
            }
            Refresh::Limit => vec![answer("verify.refresh_limit")],
            Refresh::Locked => vec![answer("verify.locked")],
            Refresh::Gone => vec![answer("verify.gone")],
        })
    }
}
