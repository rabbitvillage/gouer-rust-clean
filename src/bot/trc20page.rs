//! 付費克隆收款 (09-30, the user): the owners set the TRC-20 receiving address
//! and the clone prices with /trc20 in their own private chat. Kept in the
//! bot in place of app.env's and in force at once; a typed address is shown
//! back to be checked and kept only once confirmed, and every owner is told
//! of each change, so an owner account in the wrong hands cannot move the
//! payments unseen. An order keeps the address it showed
//! (`payments::Order::pay_to`), so a change never loses an unpaid one.
use super::{
    engine::Engine,
    lang, settings,
    standing::{deployment_people, is_principal},
    ui,
};
use crate::{
    model::{Callback, Effect, Message, User},
    payments::trc20,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;

/// The session of a typed address or prices.
pub const SESSION: &str = "t20_ui";

/// "1 個月 10.00 USDT、3 個月 27.50 USDT" in the reader's language.
fn prices_line(prices: &[(u32, i64)], language: &str) -> String {
    prices
        .iter()
        .map(|(months, amount)| {
            let usdt = trc20::format_usdt(*amount);
            lang::choose(
                language,
                &format!("{months} 個月 {usdt} USDT"),
                &format!("{months} 个月 {usdt} USDT"),
                &format!("{months} month(s) {usdt} USDT"),
            )
            .to_owned()
        })
        .collect::<Vec<_>>()
        .join(lang::choose(language, "、", "、", ", "))
}

impl Engine {
    /// 原委者 only (`standing`; where the deployment names none, its
    /// owners), and not in a clone, which sells no clones.
    async fn may_set_trc20(&self, user: i64) -> Result<()> {
        if !is_principal(user) {
            bail!("此指令只限業主使用。");
        }
        if self.db.clone_buyer(&self.tenant).await?.is_some() {
            bail!("克隆機器人不能設定付費克隆。");
        }
        Ok(())
    }
    /// `/trc20`: the owners' private page. Anyone else is told it is theirs only.
    pub(super) async fn trc20_command(
        &self,
        message: &Message,
        user: &User,
        language: &str,
    ) -> Result<Vec<Effect>> {
        if message.chat.kind != "private" || message.chat.id != user.id {
            return Ok(vec![]);
        }
        self.may_set_trc20(user.id).await?;
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        Ok(vec![self.trc20_page(user.id, language, None).await?])
    }
    async fn trc20_page(
        &self,
        destination: i64,
        language: &str,
        note: Option<String>,
    ) -> Result<Effect> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let (set, revision) = trc20::settings(&self.db, &self.tenant).await?;
        let effective = trc20::effective(&self.db, &self.tenant).await?;
        let source = |own: bool| {
            if own {
                t("機器人設定", "机器人设置", "set here")
            } else {
                t("主機設定 app.env", "主机设置 app.env", "host app.env")
            }
        };
        let status = match &effective {
            Some(Ok(_)) => t("🟢 開放購買", "🟢 开放购买", "🟢 On sale").to_owned(),
            Some(Err(error)) => format!(
                "{}: {}",
                t("⚪ 未開放", "⚪ 未开放", "⚪ Closed"),
                lang::escape_html(
                    &super::editor::error_text(error, language)
                        .unwrap_or_else(|| error.to_string())
                )
            ),
            None => t(
                "⚪ 未開放（還沒有收款地址）",
                "⚪ 未开放（还没有收款地址）",
                "⚪ Closed (no receiving address yet)",
            )
            .to_owned(),
        };
        let config = effective.and_then(Result::ok);
        let address = match &config {
            Some(config) => format!(
                "<code>{}</code> · {}",
                config.address,
                source(!set.address.is_empty())
            ),
            None if !set.address.is_empty() => format!(
                "<code>{}</code> · {}",
                lang::escape_html(&set.address),
                source(true)
            ),
            None => t("未填或無效", "未填或无效", "not set or not valid").to_owned(),
        };
        let prices = match &config {
            Some(config) => format!(
                "{} · {}",
                prices_line(&config.prices, language),
                source(!set.prices.is_empty())
            ),
            None if !set.prices.is_empty() => {
                format!("{} · {}", lang::escape_html(&set.prices), source(true))
            }
            None => source(false).to_owned(),
        };
        let mut text = format!(
            "💎 <b>{}</b>\n\n{}\n\n{}: {status}\n{}: {address}\n{}: {prices}",
            t(
                "付費克隆收款（業主）",
                "付费克隆收款（业主）",
                "Paid cloning (owners)"
            ),
            t(
                "買家在主選單「克隆機器人」用 USDT（TRC-20）付款。這裡的收款地址與價格存在機器人裡，立即生效，優先於主機設定 app.env；按「改回主機設定」就用回 app.env。每次修改都會私訊通知所有業主帳號。",
                "买家在主菜单「克隆机器人」用 USDT（TRC-20）付款。这里的收款地址与价格存在机器人里，立即生效，优先于主机设置 app.env；点「改回主机设置」就用回 app.env。每次修改都会私信通知所有业主账号。",
                "Buyers pay in USDT (TRC-20) from the main menu's clone entry. The address and prices set here are kept in the bot, apply at once and come before the host's app.env; \"Back to host settings\" uses app.env again. Every owner account is told of each change.",
            ),
            t("狀態", "状态", "Status"),
            t("收款地址", "收款地址", "Address"),
            t("價格", "价格", "Prices"),
        );
        if let Some(note) = note {
            text.push_str("\n\n");
            text.push_str(&note);
        }
        let cb = |action: &str| format!("t20:{revision}:{action}");
        let mut rows = vec![vec![
            ui::button(t("✏️ 收款地址", "✏️ 收款地址", "✏️ Address"), cb("addr")),
            ui::button(t("✏️ 價格", "✏️ 价格", "✏️ Prices"), cb("price")),
        ]];
        if set != trc20::Settings::default() {
            rows.push(vec![ui::button(
                t(
                    "↩️ 改回主機設定",
                    "↩️ 改回主机设置",
                    "↩️ Back to host settings",
                ),
                cb("reset"),
            )]);
        }
        let mut effect = ui::menu(destination, text, rows);
        effect.body["link_preview_options"] = json!({"is_disabled": true});
        Ok(effect)
    }
    /// `t20:<revision>:<action>` from the page. Every change is checked against
    /// the revision the page was drawn from.
    pub(super) async fn trc20_callback(&self, callback: &Callback, at: i64) -> Result<Vec<Effect>> {
        let user = &callback.from;
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        let t =
            |a: &'static str, b: &'static str, c: &'static str| lang::choose(&language, a, b, c);
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        self.may_set_trc20(user.id).await?;
        let parts: Vec<&str> = callback.data.split(':').collect();
        let (Some(revision), Some(action)) = (
            parts.get(1).and_then(|v| v.parse::<i64>().ok()),
            parts.get(2).copied(),
        ) else {
            bail!("按鈕資料無效。");
        };
        let (mut set, current) = trc20::settings(&self.db, &self.tenant).await?;
        if action != "view" && current != revision {
            bail!("收款設定已更新，請重新開啟 /trc20。");
        }
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        let note = match action {
            "view" => None,
            "addr" | "price" => {
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    user.id,
                    &settings::Session {
                        origin: ui::callback_origin(callback, self.bot_id),
                        chat: user.id,
                        module: SESSION.into(),
                        field: format!("{action}:{current}"),
                        sub: None,
                    },
                    at,
                )
                .await?;
                let prompt = if action == "addr" {
                    t(
                        "請傳送 USDT（TRC-20）收款地址：T 開頭、34 個字。傳送後會再給你核對一次，按確認才保存。",
                        "请发送 USDT（TRC-20）收款地址：T 开头、34 个字。发送后会再给你核对一次，点确认才保存。",
                        "Send the USDT (TRC-20) receiving address: 34 characters starting with T. It is shown back to be checked and kept only once confirmed.",
                    )
                } else {
                    t(
                        "請傳送價格：月數=USDT，用逗號隔開，例如 1=10,3=27,6=50,12=90（月數 1 到 12，金額最多兩位小數）。",
                        "请发送价格：月数=USDT，用逗号隔开，例如 1=10,3=27,6=50,12=90（月数 1 到 12，金额最多两位小数）。",
                        "Send the prices as months=USDT, comma-separated, e.g. 1=10,3=27,6=50,12=90 (1 to 12 months, at most two decimals).",
                    )
                };
                effects.push(ui::menu(
                    user.id,
                    prompt.to_owned(),
                    vec![vec![ui::button(
                        t(
                            "取消輸入並返回",
                            "取消输入并返回",
                            "Cancel input and return",
                        ),
                        format!("t20:{current}:view"),
                    )]],
                ));
                return Ok(effects);
            }
            // The typed address, shown back and now confirmed.
            "ok" => {
                let address = parts.get(3).copied().context("按鈕資料無效。")?;
                ensure!(
                    trc20::valid_address(address),
                    "這不是有效的 TRC-20 收款地址（T 開頭 34 字，校驗碼要對）。"
                );
                set.address = address.to_owned();
                self.save_trc20(user, &set, "trc20_address_set", at).await?;
                Some(format!(
                    "✅ {}",
                    t(
                        "收款地址已保存，立即生效。",
                        "收款地址已保存，立即生效。",
                        "The address is saved and in force.",
                    )
                ))
            }
            "reset" => {
                effects.push(ui::menu(
                    user.id,
                    t(
                        "確定改回主機設定？收款地址與價格改用 app.env 的值；app.env 沒有有效的地址時，付費克隆會關閉。",
                        "确定改回主机设置？收款地址与价格改用 app.env 的值；app.env 没有有效的地址时，付费克隆会关闭。",
                        "Go back to the host settings? The address and prices come from app.env again; without a valid address there, paid cloning closes.",
                    )
                    .to_owned(),
                    vec![vec![
                        ui::button(
                            t("確認改回", "确认改回", "Go back"),
                            format!("t20:{current}:resetyes"),
                        ),
                        ui::button(
                            t("« 返回", "« 返回", "« Back"),
                            format!("t20:{current}:view"),
                        ),
                    ]],
                ));
                return Ok(effects);
            }
            "resetyes" => {
                set = trc20::Settings::default();
                self.save_trc20(user, &set, "trc20_reset", at).await?;
                Some(format!(
                    "↩️ {}",
                    t(
                        "已改回主機設定。",
                        "已改回主机设置。",
                        "Back on the host settings.",
                    )
                ))
            }
            _ => bail!("按鈕資料無效。"),
        };
        effects.push(self.trc20_page(user.id, &language, note).await?);
        Ok(effects)
    }
    /// The typed address or prices of an open `t20_ui` input.
    pub(super) async fn trc20_input(
        &self,
        session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = message.from.as_ref().context("缺少使用者。")?;
        self.may_set_trc20(user.id).await?;
        let (action, revision) = session
            .field
            .split_once(':')
            .and_then(|(a, r)| Some((a, r.parse::<i64>().ok()?)))
            .context("無效輸入狀態。")?;
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        let t =
            |a: &'static str, b: &'static str, c: &'static str| lang::choose(&language, a, b, c);
        let (mut set, current) = trc20::settings(&self.db, &self.tenant).await?;
        if current != revision {
            settings::cancel(&self.db, &self.tenant, user.id).await?;
            bail!("收款設定已更新，請重新開啟 /trc20。");
        }
        let text = message.text();
        let text = text.trim();
        match action {
            // Shown back first: a wrong address would take buyers' payments.
            "addr" => {
                ensure!(
                    trc20::valid_address(text),
                    "這不是有效的 TRC-20 收款地址（T 開頭 34 字，校驗碼要對）。"
                );
                settings::cancel(&self.db, &self.tenant, user.id).await?;
                let shown = format!(
                    "{}\n\n<code>{text}</code>\n\n{}",
                    t(
                        "請逐字核對收款地址，買家的款項會付到這裡：",
                        "请逐字核对收款地址，买家的款项会付到这里：",
                        "Check the address character by character; buyers pay to it:",
                    ),
                    t(
                        "無誤再按「✅ 確認收款地址」；不對就按返回重填。",
                        "无误再点「✅ 确认收款地址」；不对就点返回重填。",
                        "Tap \"✅ Confirm address\" if it is right; otherwise go back and send it again.",
                    ),
                );
                return Ok(vec![ui::menu(
                    message.chat.id,
                    shown,
                    vec![
                        vec![ui::button(
                            t("✅ 確認收款地址", "✅ 确认收款地址", "✅ Confirm address"),
                            format!("t20:{current}:ok:{text}"),
                        )],
                        vec![ui::button(
                            t("« 返回", "« 返回", "« Back"),
                            format!("t20:{current}:view"),
                        )],
                    ],
                )]);
            }
            "price" => {
                set.prices = trc20::prices_text(&trc20::check_prices(text)?);
                self.save_trc20(user, &set, "trc20_prices_set", at).await?;
            }
            _ => bail!("無效輸入狀態。"),
        }
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        let note = format!(
            "✅ {}",
            t(
                "價格已保存，立即生效。",
                "价格已保存，立即生效。",
                "The prices are saved and in force.",
            )
        );
        Ok(vec![
            self.trc20_page(message.chat.id, &language, Some(note))
                .await?,
        ])
    }
    /// Keep the owners' settings, bring the clone products in line with what
    /// is now in force, note who changed what, and tell every owner.
    async fn save_trc20(
        &self,
        actor: &User,
        set: &trc20::Settings,
        action: &str,
        at: i64,
    ) -> Result<()> {
        let place = trc20::settings_scope(&self.tenant);
        self.db.put_settings(&place, trc20::SETTINGS, set).await?;
        let (_, revision) = trc20::settings(&self.db, &self.tenant).await?;
        let config = trc20::current(&self.db, &self.tenant).await?;
        if let Some(config) = &config {
            trc20::sync_products(&self.db, &self.tenant, config).await?;
        }
        self.db
            .audit(
                &place,
                actor.id,
                action,
                &json!({
                    "address": set.address,
                    "prices": set.prices,
                    "in_force": config.as_ref().map(|c| json!({
                        "address": c.address,
                        "prices": trc20::prices_text(&c.prices),
                    })),
                }),
            )
            .await?;
        let name = lang::escape_html(&actor.first_name);
        for owner in deployment_people() {
            let (language, _) = self.db.preferences(&self.tenant, owner).await?;
            let t = |a: &'static str, b: &'static str, c: &'static str| {
                lang::choose(&language, a, b, c)
            };
            let now = match &config {
                Some(config) => format!(
                    "{}: <code>{}</code>\n{}: {}",
                    t("收款地址", "收款地址", "Address"),
                    config.address,
                    t("價格", "价格", "Prices"),
                    prices_line(&config.prices, &language)
                ),
                None => t(
                    "付費克隆現在未開放（沒有有效的收款地址或價格）。",
                    "付费克隆现在未开放（没有有效的收款地址或价格）。",
                    "Paid cloning is closed now (no valid address or prices).",
                )
                .to_owned(),
            };
            let mut effect = Effect::message(
                owner,
                format!(
                    "⚠️ <b>{}</b>\n{}: {name} (<code>{}</code>)\n{now}\n\n{}",
                    t(
                        "付費克隆收款設定已更改",
                        "付费克隆收款设置已更改",
                        "Paid cloning settings changed",
                    ),
                    t("修改者", "修改者", "By"),
                    actor.id,
                    t(
                        "不是你們改的，請立刻用 /trc20 改回，並檢查 Telegram 帳號安全。",
                        "不是你们改的，请立刻用 /trc20 改回，并检查 Telegram 账号安全。",
                        "If none of you did this, change it back with /trc20 at once and secure your Telegram accounts.",
                    ),
                ),
            );
            effect.body["parse_mode"] = json!("HTML");
            self.db
                .enqueue(
                    &format!("{}:trc20note:{owner}:{revision}", self.tenant),
                    &self.scope(owner),
                    "telegram",
                    &serde_json::to_value(effect)?,
                    at,
                )
                .await?;
        }
        Ok(())
    }
}
