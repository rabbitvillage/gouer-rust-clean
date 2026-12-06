//! 克隆機器人 (A3): the main menu's entry. Part 1 (09-26) sells the term:
//! status, TRC-20 orders, checks, cancels. Part 2 (10-06) is the buyer's own
//! bot: someone with a term (or an owner account) sends a token from
//! @BotFather here, and the service runs that bot beside this one
//! (`payments::clones`, `runtime::clones`). The token is read once, sealed
//! before it is kept, and its message deleted; the page never shows it.
use super::{engine::Engine, lang, settings, ui};
use crate::{
    model::{Callback, Effect, Message},
    payments::{
        self,
        clones::{self, Checked},
        trc20,
    },
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

/// The session of a typed token.
pub const SESSION: &str = "clone_ui";

impl Engine {
    /// A clone sells and makes no clones.
    async fn not_in_a_clone(&self) -> Result<()> {
        if self.db.clone_buyer(&self.tenant).await?.is_some() {
            bail!("克隆機器人不能再克隆。");
        }
        Ok(())
    }
    /// How the account's clone is doing, in a line.
    fn clone_state_line(clone: &clones::Clone, meta: &clones::Meta, language: &str) -> String {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        match (clone.state.as_str(), meta.problem.as_str()) {
            (clones::ACTIVE, "conflict") => t(
                "⚠️ 這個 token 正在別的地方使用，無法運行。請到 @BotFather 用 /revoke 換新 token，再按「更換 token」。",
                "⚠️ 这个 token 正在别的地方使用，无法运行。请到 @BotFather 用 /revoke 换新 token，再点「更换 token」。",
                "⚠️ This token is in use elsewhere, so the bot cannot run. Get a new one from @BotFather (/revoke), then tap \"Change token\".",
            ),
            (clones::ACTIVE, "webhook") => t(
                "⚠️ 這個機器人設有 webhook（正在別的地方使用），無法運行。請換一個機器人，或先在原來的地方停用。",
                "⚠️ 这个机器人设有 webhook（正在别的地方使用），无法运行。请换一个机器人，或先在原来的地方停用。",
                "⚠️ A webhook is set on this bot (it is in use elsewhere), so it cannot run here.",
            ),
            (clones::ACTIVE, "unreadable") => t(
                "⚠️ 保存的 token 讀不出來，請按「更換 token」重新提交。",
                "⚠️ 保存的 token 读不出来，请点「更换 token」重新提交。",
                "⚠️ The kept token cannot be read; send it again with \"Change token\".",
            ),
            (clones::ACTIVE, _) => t("🟢 運行中", "🟢 运行中", "🟢 Running"),
            (clones::PAUSED, _) => t("⏸ 已停用", "⏸ 已停用", "⏸ Stopped"),
            (clones::EXPIRED, _) => t(
                "⌛ 已到期，已停止；續費後自動恢復。",
                "⌛ 已到期，已停止；续费后自动恢复。",
                "⌛ The term ended and the bot stopped; it resumes once renewed.",
            ),
            (clones::REJECTED, _) => t(
                "⚠️ token 已失效（被撤銷或機器人已刪除），請按「更換 token」。",
                "⚠️ token 已失效（被撤销或机器人已删除），请点「更换 token」。",
                "⚠️ Telegram refuses the token (revoked, or the bot deleted); tap \"Change token\".",
            ),
            _ => "-",
        }
        .to_owned()
    }
    pub(super) async fn clone_panel(
        &self,
        user: i64,
        language: &str,
        at: i64,
        note: Option<String>,
    ) -> Result<Effect> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        // 09-26 copy: one line on what it is, the rest as short as possible.
        let title = format!(
            "🤖 <b>{}</b>\n{}",
            ui::text(language, "clone"),
            t(
                "擁有你自己的機器人：自己的名字和頭像，功能和本機器人一樣。",
                "拥有你自己的机器人：自己的名字和头像，功能和本机器人一样。",
                "Your own bot: your name and picture, the same features as this one.",
            )
        );
        let config = trc20::current(&self.db, &self.tenant).await?;
        let owner = super::standing::clones_freely(user)
            || config.as_ref().is_some_and(|c| c.is_owner(user));
        let expiry = trc20::entitlement(&self.db, &self.tenant, user, at).await?;
        let own = clones::of_owner(&self.db, user).await?;
        // Sales closed and nothing of theirs to manage.
        if config.is_none() && !owner && expiry.is_none() && own.is_none() {
            return Ok(ui::menu(
                user,
                format!(
                    "{title}\n\n{}",
                    t("暫未開放。", "暂未开放。", "Not available yet.")
                ),
                vec![vec![ui::home_back(language)]],
            ));
        }
        let status = if owner {
            t(
                "業主帳號，免費使用。",
                "业主账号，免费使用。",
                "Owner account, free.",
            )
            .to_owned()
        } else if let Some(expiry) = expiry {
            let date = chrono::DateTime::from_timestamp(expiry, 0)
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_default();
            format!(
                "{} {date}",
                t("已開通，有效至", "已开通，有效至", "Active until")
            )
        } else if config.is_some() {
            t("選擇時長：", "选择时长：", "Choose a duration:").to_owned()
        } else {
            t(
                "尚未開通；目前暫不開放購買。",
                "尚未开通；目前暂不开放购买。",
                "No term; not on sale at the moment.",
            )
            .to_owned()
        };
        let mut text = format!("{title}\n\n{status}");
        let mut rows: Vec<Vec<Value>> = vec![];
        match &own {
            Some(clone) => {
                let meta = clones::meta(&self.db, &clone.id).await?;
                let name = if meta.username.is_empty() {
                    clone.bot_id().map(|id| id.to_string()).unwrap_or_default()
                } else {
                    format!("@{}", lang::escape_html(&meta.username))
                };
                text.push_str(&format!(
                    "\n\n{}: {name}\n{}: {}",
                    t("我的機器人", "我的机器人", "My bot"),
                    t("狀態", "状态", "Status"),
                    Self::clone_state_line(clone, &meta, language),
                ));
                let mut row = vec![ui::button(
                    t("🔑 更換 token", "🔑 更换 token", "🔑 Change token"),
                    "clonekey",
                )];
                match clone.state.as_str() {
                    clones::ACTIVE => {
                        row.push(ui::button(t("⏸ 停用", "⏸ 停用", "⏸ Stop"), "clonestop"))
                    }
                    clones::PAUSED => row.push(ui::button(
                        t("▶️ 啟用", "▶️ 启用", "▶️ Start"),
                        "clonestart",
                    )),
                    _ => {}
                }
                rows.push(row);
                rows.push(vec![ui::button(
                    t("🗑 刪除機器人", "🗑 删除机器人", "🗑 Remove bot"),
                    "clonedel",
                )]);
            }
            None if owner || expiry.is_some() => {
                text.push_str(&format!(
                    "\n\n{}",
                    t(
                        "還沒有機器人。到 @BotFather 發送 /newbot 建立一個，再按下面的按鈕把它給的 token 交給我。",
                        "还没有机器人。到 @BotFather 发送 /newbot 创建一个，再点下面的按钮把它给的 token 交给我。",
                        "No bot yet. Make one with /newbot at @BotFather, then tap below and send me its token.",
                    )
                ));
                rows.push(vec![ui::button(
                    t("➕ 建立我的機器人", "➕ 创建我的机器人", "➕ Make my bot"),
                    "clonenew",
                )]);
            }
            None => {}
        }
        if !owner && let Some(config) = &config {
            if own.is_some() || expiry.is_some() {
                text.push_str(&format!("\n\n{}", t("續費：", "续费：", "Renew:")));
            }
            for (months, amount) in &config.prices {
                rows.push(vec![ui::button(
                    format!(
                        "{months} {} · {} USDT",
                        t("個月", "个月", "month(s)"),
                        trc20::format_usdt(*amount)
                    ),
                    format!("clonebuy:{months}"),
                )]);
            }
        }
        if let Some(note) = note {
            text.push_str("\n\n");
            text.push_str(&note);
        }
        rows.push(vec![ui::home_back(language)]);
        Ok(ui::menu(user, text, rows))
    }
    pub(super) async fn clone_callback(
        &self,
        callback: &Callback,
        language: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        self.not_in_a_clone().await?;
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let user = callback.from.id;
        let parts: Vec<&str> = callback.data.split(':').collect();
        let part = |i: usize| parts.get(i).copied().context("按鈕資料無效。");
        let place = trc20::settings_scope(&self.tenant);
        match part(0)? {
            "clone" => {
                settings::cancel(&self.db, &self.tenant, user).await?;
                Ok(vec![self.clone_panel(user, language, at, None).await?])
            }
            "clonebuy" => {
                let config = trc20::current(&self.db, &self.tenant)
                    .await?
                    .context("付費克隆尚未設定。")?;
                let months: u32 = part(1)?.parse().context("時長無效。")?;
                anyhow::ensure!(config.price(months).is_some(), "時長無效。");
                anyhow::ensure!(
                    !config.is_owner(user) && !super::standing::clones_freely(user),
                    "業主帳號不需購買。"
                );
                let order =
                    trc20::create_order(&self.db, &self.tenant, user, months, &callback.id, at)
                        .await?;
                Ok(vec![trc20::payment_effect(&config, &order, language)?])
            }
            "paycheck" | "paycancel" => {
                let id = part(1)?;
                let (order, state) = payments::get(&self.db, &self.tenant, id).await?;
                anyhow::ensure!(order.buyer == user, "這不是你的訂單。");
                let text = if part(0)? == "paycancel" {
                    if trc20::cancel(&self.db, &self.tenant, user, id).await? {
                        trc20::describe_order_state("cancelled", language)
                    } else {
                        trc20::describe_order_state(&state, language)
                    }
                } else if state == "created" || state == "expired" {
                    // This very order is read on the chain, however old: a
                    // payment made in time is credited even if the rounds
                    // missed it (09-28 review).
                    let checked = match trc20::current(&self.db, &self.tenant).await? {
                        Some(config) => {
                            trc20::check(&self.db, &self.tenant, &config, &order, at).await?
                        }
                        None => state.clone(),
                    };
                    // Not seen is not unpaid: a failed lookup is said while the
                    // order still stands; past the grace it cannot say that.
                    let state = if checked == "lookup_failed"
                        && trc20::shown_state(&order, &state, at) != "created"
                    {
                        state
                    } else {
                        checked
                    };
                    trc20::describe_order_state(trc20::shown_state(&order, &state, at), language)
                } else {
                    trc20::describe_order_state(&state, language)
                };
                Ok(vec![Effect::message(user, text)])
            }
            // A token to send: a new clone, or another token for the one there is.
            "clonenew" | "clonekey" => {
                anyhow::ensure!(
                    clones::entitled(&self.db, &self.tenant, user, at).await?,
                    "要先開通（或續費）才能建立機器人。"
                );
                anyhow::ensure!(
                    self.ai.can_seal(),
                    "主機缺少 ENCRYPTION_KEY，無法保存 token。"
                );
                settings::cancel(&self.db, &self.tenant, user).await?;
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    user,
                    &settings::Session {
                        origin: ui::callback_origin(callback, self.bot_id),
                        chat: user,
                        module: SESSION.into(),
                        field: "token".into(),
                        sub: None,
                    },
                    at,
                )
                .await?;
                Ok(vec![ui::menu(
                    user,
                    t(
                        "請傳送 @BotFather 給你的 token（像 123456789:AAxxxx… 這樣的一串）。\n\n· 還沒有機器人：到 @BotFather 發送 /newbot。\n· 這個機器人不能同時在別的地方使用。\n· 傳送後原訊息會刪除，token 加密保存，頁面不會顯示它。\n· 換成另一個機器人的 token，就是換一個機器人：原來那個的設定不會帶過去。",
                        "请发送 @BotFather 给你的 token（像 123456789:AAxxxx… 这样的一串）。\n\n· 还没有机器人：到 @BotFather 发送 /newbot。\n· 这个机器人不能同时在别的地方使用。\n· 发送后原消息会删除，token 加密保存，页面不会显示它。\n· 换成另一个机器人的 token，就是换一个机器人：原来那个的设置不会带过去。",
                        "Send the token @BotFather gave you (it looks like 123456789:AAxxxx…).\n\n· No bot yet: send /newbot to @BotFather.\n· The bot must not be in use anywhere else.\n· Your message is deleted once read; the token is sealed before it is kept and never shown.\n· Another bot's token means another bot: the settings of the one before do not move over.",
                    )
                    .to_owned(),
                    vec![vec![ui::button(
                        t(
                            "取消輸入並返回",
                            "取消输入并返回",
                            "Cancel input and return",
                        ),
                        "clone",
                    )]],
                )])
            }
            "clonestop" | "clonestart" | "clonedel" | "clonedelyes" => {
                settings::cancel(&self.db, &self.tenant, user).await?;
                let clone = clones::of_owner(&self.db, user)
                    .await?
                    .context("你還沒有機器人。")?;
                let note = match part(0)? {
                    "clonestop" => {
                        clones::set_state(&self.db, &clone.id, &[clones::ACTIVE], clones::PAUSED)
                            .await?
                            .then(|| {
                                t(
                                    "⏸ 已停用，約半分鐘內停止。",
                                    "⏸ 已停用，约半分钟内停止。",
                                    "⏸ Stopped; it goes quiet within half a minute.",
                                )
                            })
                    }
                    "clonestart" => {
                        anyhow::ensure!(
                            clones::entitled(&self.db, &self.tenant, user, at).await?,
                            "已到期，續費後才能啟用。"
                        );
                        clones::set_state(&self.db, &clone.id, &[clones::PAUSED], clones::ACTIVE)
                            .await?
                            .then(|| {
                                t(
                                    "▶️ 已啟用，約半分鐘內開始運行。",
                                    "▶️ 已启用，约半分钟内开始运行。",
                                    "▶️ Started; it runs within half a minute.",
                                )
                            })
                    }
                    "clonedel" => {
                        return Ok(vec![ui::menu(
                            user,
                            t(
                                "確定刪除這個機器人？它會停止運行，保存的 token 會清掉；它在各群的設定會留著，之後用同一個機器人重新建立可以接回。",
                                "确定删除这个机器人？它会停止运行，保存的 token 会清掉；它在各群的设置会留着，之后用同一个机器人重新创建可以接回。",
                                "Remove this bot? It stops and its kept token is wiped; its groups' settings stay, and making it again with the same bot picks them up.",
                            )
                            .to_owned(),
                            vec![vec![
                                ui::button(t("確認刪除", "确认删除", "Remove"), "clonedelyes"),
                                ui::button(t("« 返回", "« 返回", "« Back"), "clone"),
                            ]],
                        )]);
                    }
                    _ => clones::remove(&self.db, &clone.id, user)
                        .await?
                        .then(|| t("🗑 已刪除。", "🗑 已删除。", "🗑 Removed.")),
                };
                if note.is_some() {
                    self.db
                        .audit(
                            &place,
                            user,
                            match part(0)? {
                                "clonestop" => "clone_paused",
                                "clonestart" => "clone_resumed",
                                _ => "clone_removed",
                            },
                            &json!({"clone": clone.id}),
                        )
                        .await?;
                }
                Ok(vec![
                    self.clone_panel(user, language, at, note.map(str::to_owned))
                        .await?,
                ])
            }
            _ => bail!("按鈕資料無效。"),
        }
    }
    /// The typed token of an open `clone_ui` input. It must not stay
    /// readable anywhere: blanked in the inbox and the update archive now,
    /// and every outcome answered normally, so the chat copy is always
    /// deleted with the reply (ui::present_input).
    pub(super) async fn clone_input(
        &self,
        message: &Message,
        update_id: i64,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = message.from.as_ref().context("缺少使用者。")?;
        self.redact_typed(update_id).await?;
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        let t =
            |a: &'static str, b: &'static str, c: &'static str| lang::choose(&language, a, b, c);
        let warn = |text: &str| Some(format!("⚠️ {text}"));
        let text = message.text();
        let token = text.trim();
        let note = if self.db.clone_buyer(&self.tenant).await?.is_some() {
            warn(t(
                "克隆機器人不能再克隆。",
                "克隆机器人不能再克隆。",
                "A clone makes no clones.",
            ))
        } else if !clones::entitled(&self.db, &self.tenant, user.id, at).await? {
            warn(t(
                "要先開通（或續費）才能建立機器人，token 沒有保存。",
                "要先开通（或续费）才能创建机器人，token 没有保存。",
                "A term is needed first; the token was not kept.",
            ))
        } else if !self.ai.can_seal() {
            warn(t(
                "主機缺少 ENCRYPTION_KEY，token 沒有保存。",
                "主机缺少 ENCRYPTION_KEY，token 没有保存。",
                "The host has no ENCRYPTION_KEY; the token was not kept.",
            ))
        } else {
            match clones::token_bot(token) {
                None => warn(t(
                    "這不像 @BotFather 給的 token（數字、冒號、再一串英數字），沒有保存。",
                    "这不像 @BotFather 给的 token（数字、冒号、再一串英数字），没有保存。",
                    "That does not look like a token from @BotFather; nothing was kept.",
                )),
                Some(bot) if bot == self.bot_id => warn(t(
                    "這是本機器人自己的 token，不能拿來克隆。",
                    "这是本机器人自己的 token，不能拿来克隆。",
                    "That is this bot's own token.",
                )),
                Some(_) => match clones::check_token(token).await {
                    Checked::Refused => warn(t(
                        "Telegram 不認這個 token（打錯、已撤銷，或機器人已刪除），沒有保存。",
                        "Telegram 不认这个 token（打错、已撤销，或机器人已删除），没有保存。",
                        "Telegram does not know this token; nothing was kept.",
                    )),
                    Checked::Webhook => warn(t(
                        "這個機器人設有 webhook，表示正在別的地方使用。請換一個新的機器人，沒有保存。",
                        "这个机器人设有 webhook，表示正在别的地方使用。请换一个新的机器人，没有保存。",
                        "A webhook is set on this bot: it is in use elsewhere. Nothing was kept.",
                    )),
                    Checked::Unreachable => warn(t(
                        "暫時連不上 Telegram 驗證 token，沒有保存，請稍後再試一次。",
                        "暂时连不上 Telegram 验证 token，没有保存，请稍后再试一次。",
                        "Telegram could not be reached to check the token; nothing was kept. Try again shortly.",
                    )),
                    Checked::Bot { id, username, name } => {
                        let clone_id = clones::id_of(id);
                        let sealed = self.ai.seal(&clones::seal_name(&clone_id), token)?;
                        match clones::register(&self.db, user.id, id, &sealed, at).await? {
                            Err(clones::Taken::ByAnother) => warn(t(
                                "這個機器人已經是別的帳號的克隆，沒有保存。",
                                "这个机器人已经是别的账号的克隆，没有保存。",
                                "This bot is already another account's clone; nothing was kept.",
                            )),
                            Ok(clone) => {
                                clones::put_meta(
                                    &self.db,
                                    &clone.id,
                                    &clones::Meta {
                                        username: username.clone(),
                                        name,
                                        problem: String::new(),
                                        main: self.tenant.clone(),
                                    },
                                )
                                .await?;
                                self.db
                                    .audit(
                                        &trc20::settings_scope(&self.tenant),
                                        user.id,
                                        "clone_registered",
                                        &json!({"clone": clone.id, "username": username}),
                                    )
                                    .await?;
                                Some(format!(
                                    "✅ @{} {}",
                                    lang::escape_html(&username),
                                    t(
                                        "已建立，約半分鐘內開始運行。原訊息已刪除；到它那裡發送 /start 就能使用。",
                                        "已创建，约半分钟内开始运行。原消息已删除；到它那里发送 /start 就能使用。",
                                        "is set up and runs within half a minute. Your message was deleted; send it /start to begin.",
                                    )
                                ))
                            }
                        }
                    }
                },
            }
        };
        Ok(vec![
            self.clone_panel(message.chat.id, &language, at, note)
                .await?,
        ])
    }
}
