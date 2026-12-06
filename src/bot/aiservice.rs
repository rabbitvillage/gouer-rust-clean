//! AI 服務 (09-28, owner request): the owners fill in the AI service's address
//! and key with the private command /ai and switch AI on for the whole bot.
//! The switch turns on only once both are in; until then nothing that needs AI
//! runs and no group can switch AI review on (see moderation::ai). The key is
//! sealed with ENCRYPTION_KEY before it is stored, its message is removed from
//! the chat and blanked in the inbox, and the page shows only its last four
//! characters.
//!
//! AI 服務擴充 (09-28): the page also sets the AI assistant's chat model and
//! the NSFW check's vision model ("-" switches either off) with their
//! bot-wide daily limits (0 pauses), and its test names why a model failed.
//! The test runs as an `ai_probe` job beside the job lanes (09-29 review):
//! the models may take 20 seconds, and the inbox must not wait for them.
//!
//! 判定補充 (10-02): the owners may add their own criteria to the questions
//! AI 審核 asks, for the kinds of ad the built-in ones do not name ("-"
//! clears them; blank, the questions are as they were).
//!
//! 授權名單可操作 (10-06, the owner: 「白名單都可以操作，不用只限定業主」;
//! on the live bot the two people on 授權名單 of the owner's groups were the
//! ones refused): once the owners switch it on, whoever is on the bot's
//! 授權名單 (10-10: one list for the whole bot, `operators`) opens the page
//! too ([`AiAccess::Listed`]) and sets what keeps the service answering: the
//! models, the limits, the criteria, the switch and the test. The address
//! and the key stay the owners': the key is sent to whatever address is set.
//!
//! Whose the service is (10-10, `standing`): this bot's owners, on a clone
//! its buyer. 原委者 has the advertising of a clone and nothing of its AI.
//!
//! 多組連線與格式 (1.1 補五十六, 10-26): the owners keep up to nine
//! connections (🔌 連線設定), each with its own format (OpenAI-compatible,
//! Claude, Gemini or their own template, `moderation::aiformat`), address
//! and key, and choose which one each part asks (初篩、複審、聊天、看圖) and
//! how screening is asked. With a single connection the page reads as it
//! did, its address and key on the first page; a template is edited on the
//! web dashboard only (Telegram shows whether it is set).
use super::{engine::Engine, lang, operators, settings, ui};
use crate::{
    db::Job,
    model::{Callback, Effect, Message, User},
    moderation::{
        ai::{
            self, AiError, Connection, MAX_DAILY_LIMIT, Probe, Role, SCREEN_BY_CHAT, SERVICE,
            ServiceConfig,
        },
        aiformat::{self, Format},
    },
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

/// Most review models the service may race.
const MAX_REVIEW_MODELS: usize = 5;

/// How far /ai is open to someone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiAccess {
    /// This bot's owners (a clone's buyer), and an engineer: all of it.
    Full,
    /// On the bot's 授權名單, while the owners' switch allows it (10-06):
    /// everything but the address, the key and that switch.
    Listed,
}
impl AiAccess {
    /// Whether `action` of the page is the owners' alone.
    pub(crate) fn owners_only(action: &str) -> bool {
        matches!(
            action,
            "base" | "key" | "clear" | "clearyes" | "listed" | "listedon" | "listedoff" | "cadd"
        ) || action.split_once('-').is_some_and(|(what, _)| {
            matches!(
                what,
                "conn"
                    | "cadd"
                    | "cname"
                    | "cbase"
                    | "ckey"
                    | "cextra"
                    | "cheaders"
                    | "cbody"
                    | "canswer"
                    | "cfmt"
                    | "cclr"
                    | "cclryes"
                    | "cdel"
                    | "cdelyes"
            )
        })
    }
}

/// Why 測試連線 got no answer from a model, for the owners (09-28: the
/// service says 402 when the balance is used up, 401 for a wrong key, 403
/// for a model the key may not use).
pub fn failure_reason(language: &str, error: &AiError) -> String {
    let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
    match error {
        AiError::Refused(401) => t(
            "金鑰無效（401），請重新填入金鑰",
            "密钥无效（401），请重新填入密钥",
            "invalid key (401); fill in the key again",
        )
        .to_owned(),
        AiError::Refused(402) => t(
            "餘額不足（402），請到服務商儲值",
            "余额不足（402），请到服务商充值",
            "out of credit (402); top up with the provider",
        )
        .to_owned(),
        AiError::Refused(403) => t(
            "模型不可用（403），這把金鑰不能用這個模型",
            "模型不可用（403），这把密钥不能用这个模型",
            "model not available (403) to this key",
        )
        .to_owned(),
        AiError::Refused(404) => t(
            "找不到（404），服務位址或模型名稱有誤",
            "找不到（404），服务地址或模型名称有误",
            "not found (404): wrong address or model name",
        )
        .to_owned(),
        AiError::Refused(400) => t(
            "請求被拒絕（400）：模型名稱、格式或參數不被接受",
            "请求被拒绝（400）：模型名称、格式或参数不被接受",
            "rejected (400): the model name, the format or a field was not accepted",
        )
        .to_owned(),
        AiError::Refused(code) => format!(
            "{}（HTTP {code}）",
            t("服務拒絕了請求", "服务拒绝了请求", "refused by the service")
        ),
        AiError::Busy => t(
            "服務繁忙（429），請稍後再試",
            "服务繁忙（429），请稍后再试",
            "busy (429); try again later",
        )
        .to_owned(),
        AiError::Timeout => t(
            "逾時，服務太慢或暫時不可用",
            "超时，服务太慢或暂时不可用",
            "timed out: the service is slow or down",
        )
        .to_owned(),
        AiError::Network => t(
            "連不上服務（位址有誤、服務出錯或暫時不可用）",
            "连不上服务（地址有误、服务出错或暂时不可用）",
            "cannot reach the service (wrong address, a service error, or it is down)",
        )
        .to_owned(),
        AiError::Empty => t(
            "沒有回應（模型沒有給出可用的答案）",
            "没有回应（模型没有给出可用的答案）",
            "no answer (the model gave nothing usable)",
        )
        .to_owned(),
        AiError::Unsupported => t("不支援", "不支持", "not supported").to_owned(),
        AiError::Blind => t(
            "看不懂圖片（答不出測試圖的顏色），請換能看圖的模型",
            "看不懂图片（答不出测试图的颜色），请换能看图的模型",
            "cannot see pictures (missed the test picture's colour); choose a model that reads images",
        )
        .to_owned(),
        AiError::Unfilled => t(
            "這組連線還沒填好（位址、金鑰或模板）",
            "这组连线还没填好（地址、密钥或模板）",
            "this connection is not filled in (address, key or template)",
        )
        .to_owned(),
    }
}
/// A format's name on the pages.
pub fn format_label(language: &str, format: Format) -> &'static str {
    match format {
        Format::Openai => lang::choose(language, "OpenAI 相容", "OpenAI 兼容", "OpenAI-compatible"),
        Format::Anthropic => "Claude",
        Format::Gemini => "Gemini",
        Format::Custom => lang::choose(language, "自訂模板", "自定义模板", "Custom template"),
    }
}
/// A connection's number as the pages show it (①…⑨).
pub fn badge(id: &str) -> String {
    match id.parse::<u32>() {
        Ok(n @ 1..=9) => {
            char::from_u32(0x2460 + n - 1).map_or_else(|| format!("#{id}"), String::from)
        }
        _ => format!("#{id}"),
    }
}
/// A part's name on the pages.
pub fn role_label(language: &str, role: Role) -> &'static str {
    match role {
        Role::Screen => lang::choose(language, "初篩", "初筛", "Screening"),
        Role::Review => lang::choose(language, "複審", "复审", "Review"),
        Role::Chat => lang::choose(language, "聊天", "聊天", "Chat"),
        Role::Vision => lang::choose(language, "看圖", "看图", "Vision"),
    }
}
/// The longest connection name.
const MAX_NAME: usize = 24;
/// One field of a connection set from the words typed for it (`what`:
/// `cname`, `cbase`, `cextra`, and on the web `cheaders`, `cbody`,
/// `canswer`, `cfmt`), with the bot's checks; connection 1 is made when
/// there is none yet.
fn apply_conn_field(config: &mut ServiceConfig, what: &str, id: &str, text: &str) -> Result<()> {
    config.keep_links();
    if config.connections.is_empty() && id == "1" {
        config.connections.push(Connection {
            id: "1".into(),
            format: Format::Openai.name().into(),
            ..Connection::default()
        });
    }
    let connection = config
        .connections
        .iter_mut()
        .find(|c| c.id == id)
        .context("找不到這組連線，請重新開啟 /ai。")?;
    let format = connection.format();
    let cleared = text == "-" || text.is_empty();
    match what {
        "cname" => {
            ensure!(
                cleared || (text.chars().count() <= MAX_NAME && !text.contains(['\n', '\r'])),
                "連線名稱最多 24 字、不能換行；傳「-」清除。"
            );
            connection.name = if cleared { "" } else { text }.to_owned();
        }
        "cbase" => {
            if format == Format::Custom {
                aiformat::check_url(text)?;
                connection.base = text.to_owned();
            } else {
                ensure!(
                    ai::valid_base(text),
                    "服務位址需為 https:// 開頭、不含帳號密碼與查詢參數的網址。"
                );
                connection.base = text.trim_end_matches('/').to_owned();
            }
        }
        "cextra" => {
            ensure!(
                format != Format::Custom,
                "自訂模板沒有額外參數，請直接改請求內容模板。"
            );
            connection.extra = if cleared {
                String::new()
            } else {
                aiformat::parse_extra(text)?;
                text.to_owned()
            };
        }
        "cheaders" => {
            connection.headers = if cleared {
                String::new()
            } else {
                aiformat::parse_headers(text)?;
                text.to_owned()
            };
        }
        "cbody" => {
            aiformat::parse_body(text)?;
            connection.body = text.to_owned();
        }
        "canswer" => {
            aiformat::parse_answer(text)?;
            connection.answer = text.to_owned();
        }
        "cfmt" => {
            let next = Format::parse(text).context("不支援這個格式。")?;
            // An address left as the old format's own (or none) becomes the
            // new format's; one the owners typed stays.
            if connection.base.is_empty() || connection.base == format.default_base() {
                connection.base = next.default_base().to_owned();
            }
            connection.format = next.name().to_owned();
        }
        _ => bail!("無效輸入狀態。"),
    }
    Ok(())
}
/// A new connection of `format` (its own address to start with); its id.
pub(crate) fn add_connection(config: &mut ServiceConfig, format: &str) -> Result<String> {
    let format = Format::parse(format).context("不支援這個格式。")?;
    let id = config.free_id().context("最多 9 組連線。")?;
    config.keep_links();
    config.connections.push(Connection {
        id: id.clone(),
        format: format.name().into(),
        base: format.default_base().into(),
        ..Connection::default()
    });
    Ok(id)
}
/// Remove connection `id`: never the last one, nor one a part still asks.
pub(crate) fn remove_connection(config: &mut ServiceConfig, id: &str) -> Result<()> {
    ensure!(
        config.link(id).is_some(),
        "找不到這組連線，請重新開啟 /ai。"
    );
    ensure!(config.links().len() > 1, "至少要留一組連線。");
    ensure!(
        config.used_by(id).is_empty(),
        "這組連線還有功能在用，請先把那些功能改到別的連線。"
    );
    config.keep_links();
    config.connections.retain(|c| c.id != id);
    Ok(())
}
/// Clear connection `id`'s key; AI switches off when the review's
/// connection is left unfilled.
pub(crate) fn clear_connection_key(config: &mut ServiceConfig, id: &str) -> Result<()> {
    config.keep_links();
    let connection = config
        .connections
        .iter_mut()
        .find(|c| c.id == id)
        .context("找不到這組連線，請重新開啟 /ai。")?;
    connection.key.clear();
    connection.key_hint.clear();
    if !config.filled() {
        config.enabled = false;
    }
    Ok(())
}

/// One of the page's fields set from the words typed for it (`action` as the
/// page's buttons name it: `base`, `screen`, `review`, `criteria`, `chat`,
/// `vision`, `climit`, `vlimit`), with the bot's checks and refusals; the
/// key is not one of them (`Engine::seal_key`). Shared by the Telegram
/// input and the web dashboard (網頁後台, 10-21).
pub(crate) fn apply_field(config: &mut ServiceConfig, action: &str, text: &str) -> Result<()> {
    let text = text.trim();
    // 1.1 補五十六: a connection's own field (`cbase-2`), and the
    // connection a part asks (`use-chat`, the words its id).
    if let Some((what, id)) = action.split_once('-') {
        if what == "use" {
            let role = Role::parse(id).context("無效輸入狀態。")?;
            ensure!(
                config.link(text).is_some(),
                "找不到這組連線，請重新開啟 /ai。"
            );
            config.keep_links();
            config.set_conn(role, text);
            return Ok(());
        }
        return apply_conn_field(config, what, id, text);
    }
    match action {
        // The single connection's (or the first's) address, as before.
        "base" => {
            let id = config
                .links()
                .first()
                .map_or_else(|| "1".to_owned(), |c| c.id.clone());
            apply_conn_field(config, "cbase", &id, text)?;
        }
        // 初篩方式 (1.1 補五十六): systemone, or a chat question.
        "sby" => {
            config.screen_by = match text {
                "chat" => SCREEN_BY_CHAT.to_owned(),
                "one" | "systemone" | "-" | "" => String::new(),
                _ => bail!("初篩方式只能是 systemone 或 chat。"),
            };
        }
        // "-" switches screening off (1.1 補五十六): the review decides alone.
        "screen" => {
            ensure!(
                text == "-" || ai::valid_model(text),
                "模型名稱只能用英文字母、數字與 ._:/-，最多 64 字。"
            );
            config.screen_model = if text == "-" { "" } else { text }.to_owned();
        }
        "review" => {
            let models = ai::model_list(text);
            ensure!(
                (1..=MAX_REVIEW_MODELS).contains(&models.len())
                    && models.iter().all(|m| ai::valid_model(m)),
                "複審模型要 1 到 5 個，用逗號隔開，名稱只能用英文字母、數字與 ._:/-。"
            );
            config.review_models = models.join(",");
        }
        // The owners' own criteria (10-02); "-" clears them.
        "criteria" => {
            config.criteria = if text == "-" {
                String::new()
            } else {
                ai::criteria(text).context("判定補充最多 300 字；傳「-」清除。")?
            };
        }
        // "-" clears the model, which switches its feature off.
        "chat" => {
            ensure!(
                text == "-" || ai::valid_model(text),
                "聊天模型名稱只能用英文字母、數字與 ._:/-，最多 64 字；傳「-」關閉 AI 助手。"
            );
            config.chat_model = if text == "-" { "" } else { text }.to_owned();
        }
        "vision" => {
            ensure!(
                text == "-" || ai::valid_model(text),
                "看圖模型名稱只能用英文字母、數字與 ._:/-，最多 64 字；傳「-」關閉看圖。"
            );
            config.vision_model = if text == "-" { "" } else { text }.to_owned();
        }
        "climit" | "vlimit" => {
            let limit = text
                .parse::<i64>()
                .ok()
                .filter(|n| (0..=MAX_DAILY_LIMIT).contains(n))
                .context("每日額度要是 0 到 100000 的整數（0 為暫停）。")?;
            if action == "climit" {
                config.chat_daily_limit = limit;
            } else {
                config.vision_daily_limit = limit;
            }
        }
        _ => bail!("無效輸入狀態。"),
    }
    Ok(())
}
/// Whether typed words may be a key: 8 to 512 visible characters, no space.
pub(crate) fn valid_key(text: &str) -> bool {
    (8..=512).contains(&text.len()) && text.chars().all(|c| c.is_ascii_graphic())
}

/// Run a queued 測試連線 (`ai_probe`, off the job lanes, see
/// runtime::off_lane) and redraw the page the owner clicked with the report.
pub async fn run_probe(engine: &Engine, job: &Job, at: i64) -> Result<()> {
    let callback: Callback = serde_json::from_value(job.body["callback"].clone())?;
    let owner = callback.from.id;
    // Asked again: whoever clicked may have been taken off 授權名單 since.
    let Some(access) = engine.ai_access(owner).await? else {
        return engine
            .db
            .finish_job(&job.id, "done", "no longer allowed", at)
            .await;
    };
    let (language, _) = engine.db.preferences(&engine.tenant, owner).await?;
    let report = engine.probe_report(owner, &language).await?;
    let page = engine
        .ai_service_page(owner, &language, access, Some(report))
        .await?;
    let effects = ui::present_callback(
        &callback,
        engine.bot_id,
        &engine.username,
        &language,
        vec![page],
    );
    let mut tx = engine.db.pool.begin().await?;
    engine
        .db
        .enqueue_effects_tx(&mut tx, &job.id, &job.tenant, &effects, at)
        .await?;
    tx.commit().await?;
    engine.db.finish_job(&job.id, "done", "", at).await
}

impl Engine {
    /// How far /ai is open to `user`; `None`, not at all. Anyone but the
    /// owners is asked about anew each time, so being taken off 授權名單 or
    /// the owners' switch going off ends it at once.
    pub async fn ai_access(&self, user: i64) -> Result<Option<AiAccess>> {
        if self.owned_by(user).await? {
            return Ok(Some(AiAccess::Full));
        }
        if !ai::service_config(&self.db, &self.tenant)
            .await?
            .0
            .listed_access
        {
            return Ok(None);
        }
        Ok(operators::listed(&self.db, &self.tenant, user)
            .await?
            .then_some(AiAccess::Listed))
    }
    /// `/ai`: the owners' private page (in a clone, its buyer's as well),
    /// and what [`AiAccess::Listed`] leaves of it. Anyone else is told it
    /// is the owners' only.
    pub(super) async fn ai_command(
        &self,
        message: &Message,
        user: &User,
        language: &str,
    ) -> Result<Vec<Effect>> {
        if message.chat.kind != "private" || message.chat.id != user.id {
            return Ok(vec![]);
        }
        let Some(access) = self.ai_access(user.id).await? else {
            bail!("此指令只限業主使用。");
        };
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        Ok(vec![
            self.ai_service_page(user.id, language, access, None)
                .await?,
        ])
    }
    pub(crate) async fn ai_service_page(
        &self,
        destination: i64,
        language: &str,
        access: AiAccess,
        note: Option<String>,
    ) -> Result<Effect> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let (config, revision) = ai::service_config(&self.db, &self.tenant).await?;
        let switch = if config.ready() {
            t("🟢 開啟", "🟢 开启", "🟢 On")
        } else if config.filled() {
            t("⚪ 關閉", "⚪ 关闭", "⚪ Off")
        } else {
            t(
                "⚪ 關閉（要先填入服務位址與金鑰）",
                "⚪ 关闭（要先填入服务地址与密钥）",
                "⚪ Off (fill in the address and key first)",
            )
        };
        let full = access == AiAccess::Full;
        let links = config.links();
        let several = links.len() > 1;
        // The address and the key's last four are the owners' to see: a
        // listed member reads only whether each is in.
        let connection_lines = if several {
            let mut lines = format!("{} ({}):", t("連線", "连线", "Connections"), links.len());
            for connection in &links {
                lines.push_str(&format!(
                    "\n{}",
                    self.connection_line(connection, language, full)
                ));
            }
            lines
        } else {
            let connection = links.first().cloned().unwrap_or_default();
            let (address, key) = self.address_and_key(&connection, language, full);
            format!(
                "{}: {address}\n{}: {key}\n{}: {}",
                t("服務位址", "服务地址", "Address"),
                t("金鑰", "密钥", "Key"),
                t("格式", "格式", "Format"),
                format_label(language, connection.format()),
            )
        };
        // With several connections, each part names the one it asks.
        let on = |role: Role| {
            if several {
                config
                    .conn_of(role)
                    .map(|c| format!(" · {} {}", badge(&c.id), lang::escape_html(&c.label())))
                    .unwrap_or_default()
            } else {
                String::new()
            }
        };
        let model = |name: &str| {
            if name.is_empty() {
                t("未設定", "未设置", "not set").to_owned()
            } else {
                lang::escape_html(name)
            }
        };
        let screen = if config.screen_model.is_empty() {
            t(
                "關閉（直接複審）",
                "关闭（直接复审）",
                "off (straight to review)",
            )
            .to_owned()
        } else if config.screens_by_chat() {
            format!(
                "{}{}{}",
                lang::escape_html(&config.screen_model),
                on(Role::Screen),
                t("（對話模型打分）", "（对话模型打分）", " (scored by chat)")
            )
        } else {
            format!(
                "{}{}",
                lang::escape_html(&config.screen_model),
                on(Role::Screen)
            )
        };
        // AI 助手 (09-28): what the last 24 hours used of the chat limit.
        let used =
            crate::engagement::aichat::used(&self.db, &self.tenant, crate::db::now()).await?;
        let chat_limit = format!(
            "{} · {}",
            t(
                "{n} 次／24 小時（0 為暫停）",
                "{n} 次／24 小时（0 为暂停）",
                "{n} answers per 24 hours (0 pauses)"
            )
            .replace("{n}", &config.chat_daily_limit.to_string()),
            t("已用 {n}", "已用 {n}", "{n} used").replace("{n}", &used.to_string())
        );
        // 色情檢測 (09-28): the pictures tried today across the bot.
        let looked =
            crate::moderation::nsfw::owner_today(&self.db, &self.tenant, crate::db::now()).await?;
        // 09-30 (the user: 「拿掉上限」): no daily count any more; 0 pauses.
        let vision_limit = format!(
            "{} · {}",
            if config.vision_daily_limit > 0 {
                t(
                    "不限張數（填 0 暫停）",
                    "不限张数（填 0 暂停）",
                    "no daily limit (0 pauses)",
                )
            } else {
                t(
                    "暫停（填 1 恢復）",
                    "暂停（填 1 恢复）",
                    "paused (1 resumes)",
                )
            },
            t("今日已用 {n}", "今日已用 {n}", "{n} used today").replace("{n}", &looked.to_string())
        );
        // AI 審核 (10-02, the user: 「每日用量也順便顯示在頁面上」): the
        // messages every group sent to review today, as the owners pay.
        let reviewed = ai::today(&self.db, &self.tenant, None, crate::db::now()).await?;
        let review_use = t(
            "今日送審 {n} 則、攔截 {k} 則（所有群合計；送審紀錄保留一天）",
            "今日送审 {n} 条、拦截 {k} 条（所有群合计；送审记录保留一天）",
            "{n} reviewed and {k} removed today (all groups; reviews are kept a day)",
        )
        .replace("{n}", &reviewed.reviewed.to_string())
        .replace("{k}", &reviewed.removed.to_string());
        // The owners' own criteria (10-02), beside the built-in questions.
        let criteria = if config.criteria.is_empty() {
            t(
                "未設定（只用內建標準）",
                "未设置（只用内置标准）",
                "not set (the built-in questions only)",
            )
            .to_owned()
        } else {
            format!("「{}」", lang::escape_html(&config.criteria))
        };
        let mut text = format!(
            "🤖 <b>{}</b>\n\n{}\n\n{}: {switch}\n{connection_lines}\n{}: {screen}\n{}: {}{}\n{}: {criteria}\n{}: {}{}\n{}: {}\n{}: {}{}\n{}: {}\n{}: {review_use}",
            if full {
                t("AI 服務（業主）", "AI 服务（业主）", "AI service (owners)")
            } else {
                t(
                    "AI 服務（授權名單）",
                    "AI 服务（授权名单）",
                    "AI service (authorized)",
                )
            },
            t(
                "各群的 AI 審核、AI 助手、色情檢測與入群驗證「智慧」模式靠這裡的服務運作。填入服務位址與金鑰後才能開啟總開關；總開關關閉時，所有群的 AI 功能都暫停。",
                "各群的 AI 审核、AI 助手、色情检测与入群验证「智慧」模式靠这里的服务运作。填入服务地址与密钥后才能开启总开关；总开关关闭时，所有群的 AI 功能都暂停。",
                "Every group's AI review, AI assistant, NSFW check and \"smart\" join verification run on this service. The switch turns on once the address and key are in; while it is off, AI pauses in every group.",
            ),
            t("總開關", "总开关", "Switch"),
            t("初篩模型", "初筛模型", "Screening model"),
            t("複審模型", "复审模型", "Review models"),
            lang::escape_html(&config.review_models.replace(',', ", ")),
            on(Role::Review),
            t("判定補充", "判定补充", "Own criteria"),
            t(
                "聊天模型（AI 助手）",
                "聊天模型（AI 助手）",
                "Chat model (AI assistant)"
            ),
            model(&config.chat_model),
            if config.chat_model.is_empty() {
                String::new()
            } else {
                on(Role::Chat)
            },
            t("聊天每日額度", "聊天每日额度", "Chat daily limit"),
            chat_limit,
            t(
                "看圖模型（色情檢測）",
                "看图模型（色情检测）",
                "Vision model (NSFW check)"
            ),
            model(&config.vision_model),
            if config.vision_model.is_empty() {
                String::new()
            } else {
                on(Role::Vision)
            },
            t("看圖", "看图", "Vision"),
            vision_limit,
            t("AI 審核", "AI 审核", "AI review"),
        );
        // 授權名單可操作 (10-06): the owners read their switch, a listed
        // member what is theirs to set.
        if full {
            text.push_str(&format!(
                "\n{}: {}",
                t("授權名單可操作", "授权名单可操作", "Authorized list"),
                if config.listed_access {
                    t("✅ 開啟", "✅ 开启", "✅ On")
                } else {
                    t("❌ 關閉", "❌ 关闭", "❌ Off")
                }
            ));
        } else {
            text.push_str(&format!(
                "\n\nℹ️ {}",
                t(
                    "你在授權名單上：可以改模型、額度、判定補充與總開關，也可以測試連線，改動對所有群生效。服務位址與金鑰只有業主能改。",
                    "你在授权名单上：可以改模型、额度、判定补充与总开关，也可以测试连线，改动对所有群生效。服务地址与密钥只有业主能改。",
                    "You are on the authorized list: you set the models, the limits, the criteria and the switch, and run the test, for every group. The address and the key are the owners' to set.",
                )
            ));
        }
        if full && !self.ai.can_seal() {
            text.push_str(&format!(
                "\n\n⚠️ {}",
                t(
                    "主機缺少 ENCRYPTION_KEY，無法安全保存金鑰；請管理主機的人補上後再填。",
                    "主机缺少 ENCRYPTION_KEY，无法安全保存密钥；请管理主机的人补上后再填。",
                    "The host has no ENCRYPTION_KEY, so no key can be kept safely; ask whoever runs the host to add it.",
                )
            ));
        }
        if let Some(note) = note {
            text.push_str("\n\n");
            text.push_str(&note);
        }
        let cb = |action: &str| format!("ais:{revision}:{action}");
        let mut rows = vec![vec![
            if config.ready() {
                ui::button(t("⏸ 關閉總開關", "⏸ 关闭总开关", "⏸ Switch off"), cb("off"))
            } else {
                ui::button(
                    t("✅ 開啟總開關", "✅ 开启总开关", "✅ Switch on"),
                    cb("on"),
                )
            },
            ui::button(t("🧪 測試連線", "🧪 测试连线", "🧪 Test"), cb("test")),
        ]];
        // A single connection keeps its address and key here, as before;
        // more than one are set on their own page.
        if full && !several {
            rows.push(vec![
                ui::button(t("✏️ 服務位址", "✏️ 服务地址", "✏️ Address"), cb("base")),
                ui::button(t("🔑 金鑰", "🔑 密钥", "🔑 Key"), cb("key")),
            ]);
        }
        rows.push(vec![ui::button(
            if several {
                format!(
                    "{} ({})",
                    t("🔌 連線與格式", "🔌 连线与格式", "🔌 Connections"),
                    links.len()
                )
            } else {
                t("🔌 連線與格式", "🔌 连线与格式", "🔌 Connections & format").to_owned()
            },
            cb("conns"),
        )]);
        // A part's button: its model at once, or (several connections) its
        // page, where its connection is chosen too. Screening always has
        // its page, for how it is asked.
        let part = |role: Role, label: &'static str| {
            if several || role == Role::Screen {
                ui::button(label, cb(&format!("role-{}", role.name())))
            } else {
                ui::button(label, cb(role.name()))
            }
        };
        rows.extend([
            vec![
                part(
                    Role::Screen,
                    t("✏️ 初篩模型", "✏️ 初筛模型", "✏️ Screening"),
                ),
                part(Role::Review, t("✏️ 複審模型", "✏️ 复审模型", "✏️ Review")),
            ],
            vec![ui::button(
                t("✏️ 判定補充", "✏️ 判定补充", "✏️ Own criteria"),
                cb("criteria"),
            )],
            vec![
                part(Role::Chat, t("✏️ 聊天模型", "✏️ 聊天模型", "✏️ Chat model")),
                part(
                    Role::Vision,
                    t("✏️ 看圖模型", "✏️ 看图模型", "✏️ Vision model"),
                ),
            ],
            vec![
                ui::button(
                    t("✏️ 聊天額度", "✏️ 聊天额度", "✏️ Chat limit"),
                    cb("climit"),
                ),
                ui::button(
                    t("✏️ 看圖暫停／恢復", "✏️ 看图暂停／恢复", "✏️ Vision on/off"),
                    cb("vlimit"),
                ),
            ],
        ]);
        if full {
            rows.push(vec![if config.listed_access {
                ui::button(
                    t(
                        "👥 關閉授權名單操作",
                        "👥 关闭授权名单操作",
                        "👥 Close to authorized lists",
                    ),
                    cb("listedoff"),
                )
            } else {
                ui::button(
                    t(
                        "👥 開放給授權名單",
                        "👥 开放给授权名单",
                        "👥 Open to authorized lists",
                    ),
                    cb("listed"),
                )
            }]);
        }
        if full && !several && links.first().is_some_and(|c| !c.key.is_empty()) {
            rows.push(vec![ui::button(
                t("🗑 清除金鑰", "🗑 清除密钥", "🗑 Clear key"),
                cb("clear"),
            )]);
        }
        let mut effect = ui::menu(destination, text, rows);
        effect.body["link_preview_options"] = json!({"is_disabled": true});
        Ok(effect)
    }
    /// A connection's address and key as `full` (the owners) or a listed
    /// member may read them.
    fn address_and_key(
        &self,
        connection: &Connection,
        language: &str,
        full: bool,
    ) -> (String, String) {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let filled = t("已填", "已填", "set");
        let key = if connection.key.is_empty() {
            if connection.format() == Format::Custom
                && !aiformat::uses_key(&connection.base, &connection.headers)
            {
                t(
                    "不需要（模板沒有用到）",
                    "不需要（模板没有用到）",
                    "not needed (the template sends none)",
                )
                .to_owned()
            } else {
                t("未填", "未填", "not set").to_owned()
            }
        } else if full {
            format!(
                "……{} {}",
                lang::escape_html(&connection.key_hint),
                t("（已加密）", "（已加密）", "(sealed)")
            )
        } else {
            filled.to_owned()
        };
        let address = if connection.base.is_empty() {
            t("未填", "未填", "not set").to_owned()
        } else if full {
            lang::escape_html(&connection.base)
        } else {
            filled.to_owned()
        };
        (address, key)
    }
    /// One connection on a line: its number, name, format, address and key.
    fn connection_line(&self, connection: &Connection, language: &str, full: bool) -> String {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let (_, key) = self.address_and_key(connection, language, full);
        format!(
            "{} {} · {} · {}{}",
            badge(&connection.id),
            lang::escape_html(&connection.label()),
            format_label(language, connection.format()),
            t("金鑰 ", "密钥 ", "key "),
            key,
        ) + if connection.usable() {
            ""
        } else {
            t("（未填好）", "（未填好）", " (not filled in)")
        }
    }
    /// 🔌 連線與格式: every connection, the owners' to open and add to.
    async fn connections_page(
        &self,
        destination: i64,
        language: &str,
        access: AiAccess,
    ) -> Result<Effect> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let (config, revision) = ai::service_config(&self.db, &self.tenant).await?;
        let full = access == AiAccess::Full;
        let links = config.links();
        let mut text = format!(
            "🔌 <b>{}</b>\n\n{}\n",
            t("連線與格式", "连线与格式", "Connections & format"),
            t(
                "每組連線是一個 AI 服務：有自己的格式（OpenAI 相容、Claude、Gemini 或自訂模板）、位址與金鑰。初篩、複審、聊天、看圖各自選要用哪一組。自訂模板請到網頁後台編輯。",
                "每组连线是一个 AI 服务：有自己的格式（OpenAI 兼容、Claude、Gemini 或自定义模板）、地址与密钥。初筛、复审、聊天、看图各自选要用哪一组。自定义模板请到网页后台编辑。",
                "Each connection is one AI service with its own format (OpenAI-compatible, Claude, Gemini or a custom template), address and key. Screening, review, chat and vision each choose one. Custom templates are edited on the web dashboard.",
            ),
        );
        if links.is_empty() {
            text.push_str(&format!(
                "\n{}",
                t("還沒有連線。", "还没有连线。", "No connection yet.")
            ));
        }
        for connection in &links {
            let used: Vec<&str> = config
                .used_by(&connection.id)
                .into_iter()
                .map(|role| role_label(language, role))
                .collect();
            text.push_str(&format!(
                "\n{}\n   {}: {}",
                self.connection_line(connection, language, full),
                t("用在", "用在", "Used by"),
                if used.is_empty() {
                    t("沒有", "没有", "nothing").to_owned()
                } else {
                    used.join("、")
                }
            ));
        }
        let cb = |action: &str| format!("ais:{revision}:{action}");
        let mut rows: Vec<Vec<serde_json::Value>> = vec![];
        if full {
            for chunk in links.chunks(2) {
                rows.push(
                    chunk
                        .iter()
                        .map(|c| {
                            ui::button(
                                format!("{} {}", badge(&c.id), c.label()),
                                cb(&format!("conn-{}", c.id)),
                            )
                        })
                        .collect(),
                );
            }
            if config.free_id().is_some() {
                rows.push(vec![ui::button(
                    t("➕ 新增連線", "➕ 新增连线", "➕ Add a connection"),
                    cb("cadd"),
                )]);
            }
        }
        rows.push(vec![ui::button(
            t("« 返回", "« 返回", "« Back"),
            cb("view"),
        )]);
        let mut effect = ui::menu(destination, text, rows);
        effect.body["link_preview_options"] = json!({"is_disabled": true});
        Ok(effect)
    }
    /// One connection's page (the owners'): its fields and their buttons.
    async fn connection_page(
        &self,
        destination: i64,
        language: &str,
        id: &str,
        note: Option<String>,
    ) -> Result<Effect> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let (config, revision) = ai::service_config(&self.db, &self.tenant).await?;
        let connection = config
            .link(id)
            .context("找不到這組連線，請重新開啟 /ai。")?;
        let format = connection.format();
        let (address, key) = self.address_and_key(&connection, language, true);
        let used: Vec<&str> = config
            .used_by(id)
            .into_iter()
            .map(|role| role_label(language, role))
            .collect();
        let mut text = format!(
            "🔌 <b>{} {}</b>\n\n{}: {}\n{}: {}\n{}: {address}\n{}: {key}",
            badge(id),
            lang::escape_html(&connection.label()),
            t("名稱", "名称", "Name"),
            if connection.name.is_empty() {
                t(
                    "未設定（顯示位址）",
                    "未设置（显示地址）",
                    "not set (the address shows)",
                )
                .to_owned()
            } else {
                lang::escape_html(&connection.name)
            },
            t("格式", "格式", "Format"),
            format_label(language, format),
            if format == Format::Custom {
                t("請求網址", "请求网址", "Request address")
            } else {
                t("服務位址", "服务地址", "Address")
            },
            t("金鑰", "密钥", "Key"),
        );
        if format == Format::Custom {
            text.push_str(&format!(
                "\n{}: {}",
                t("模板", "模板", "Template"),
                if aiformat::template(
                    &connection.base,
                    &connection.headers,
                    &connection.body,
                    &connection.answer
                )
                .is_ok()
                {
                    t(
                        "已設定（到網頁後台修改）",
                        "已设置（到网页后台修改）",
                        "set (change it on the web dashboard)",
                    )
                } else {
                    t(
                        "未設定好，請到網頁後台編輯",
                        "未设置好，请到网页后台编辑",
                        "not set; edit it on the web dashboard",
                    )
                }
            ));
        } else {
            text.push_str(&format!(
                "\n{}: {}",
                t("額外參數", "额外参数", "Extra fields"),
                if connection.extra.trim().is_empty() {
                    t("未設定", "未设置", "none").to_owned()
                } else {
                    format!("<code>{}</code>", lang::escape_html(&connection.extra))
                }
            ));
        }
        text.push_str(&format!(
            "\n{}: {}",
            t("用在", "用在", "Used by"),
            if used.is_empty() {
                t("沒有", "没有", "nothing").to_owned()
            } else {
                used.join("、")
            }
        ));
        if let Some(note) = note {
            text.push_str("\n\n");
            text.push_str(&note);
        }
        let cb = |action: &str| format!("ais:{revision}:{action}-{id}");
        let mut rows = vec![
            vec![
                ui::button(t("✏️ 名稱", "✏️ 名称", "✏️ Name"), cb("cname")),
                ui::button(t("🔁 格式", "🔁 格式", "🔁 Format"), cb("cfmt")),
            ],
            vec![
                ui::button(
                    if format == Format::Custom {
                        t("✏️ 請求網址", "✏️ 请求网址", "✏️ Request address")
                    } else {
                        t("✏️ 服務位址", "✏️ 服务地址", "✏️ Address")
                    },
                    cb("cbase"),
                ),
                ui::button(t("🔑 金鑰", "🔑 密钥", "🔑 Key"), cb("ckey")),
            ],
        ];
        if format != Format::Custom {
            rows.push(vec![ui::button(
                t("✏️ 額外參數", "✏️ 额外参数", "✏️ Extra fields"),
                cb("cextra"),
            )]);
        }
        let mut last = vec![];
        if !connection.key.is_empty() {
            last.push(ui::button(
                t("🗑 清除金鑰", "🗑 清除密钥", "🗑 Clear key"),
                cb("cclr"),
            ));
        }
        if config.links().len() > 1 {
            last.push(ui::button(
                t("🗑 刪除連線", "🗑 删除连线", "🗑 Remove"),
                cb("cdel"),
            ));
        }
        if !last.is_empty() {
            rows.push(last);
        }
        rows.push(vec![ui::button(
            t("« 連線列表", "« 连线列表", "« Connections"),
            format!("ais:{revision}:conns"),
        )]);
        let mut effect = ui::menu(destination, text, rows);
        effect.body["link_preview_options"] = json!({"is_disabled": true});
        Ok(effect)
    }
    /// A part's page: its model, the connection it asks (with several), and
    /// for screening how it is asked.
    async fn role_page(&self, destination: i64, language: &str, role: Role) -> Result<Effect> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let (config, revision) = ai::service_config(&self.db, &self.tenant).await?;
        let links = config.links();
        let current = config.conn_of(role);
        let model = match role {
            Role::Screen => config.screen_model.clone(),
            Role::Review => config.review_models.replace(',', ", "),
            Role::Chat => config.chat_model.clone(),
            Role::Vision => config.vision_model.clone(),
        };
        let mut text = format!(
            "✏️ <b>{}</b>\n\n{}: {}",
            match role {
                Role::Screen => t("初篩模型", "初筛模型", "Screening model"),
                Role::Review => t("複審模型", "复审模型", "Review models"),
                Role::Chat => t(
                    "聊天模型（AI 助手）",
                    "聊天模型（AI 助手）",
                    "Chat model (AI assistant)"
                ),
                Role::Vision => t(
                    "看圖模型（色情檢測）",
                    "看图模型（色情检测）",
                    "Vision model (NSFW check)"
                ),
            },
            t("模型", "模型", "Model"),
            if model.is_empty() {
                t("未設定", "未设置", "not set").to_owned()
            } else {
                lang::escape_html(&model)
            }
        );
        if let Some(connection) = &current {
            text.push_str(&format!(
                "\n{}: {} {} · {}",
                t("連線", "连线", "Connection"),
                badge(&connection.id),
                lang::escape_html(&connection.label()),
                format_label(language, connection.format())
            ));
        }
        let openai = current
            .as_ref()
            .is_some_and(|c| c.format() == Format::Openai);
        if role == Role::Screen {
            text.push_str(&format!(
                "\n{}: {}\n\n{}",
                t("方式", "方式", "Asked by"),
                if config.screens_by_chat() {
                    t("對話模型打分", "对话模型打分", "a chat question")
                } else {
                    t("打分介面（OpenCode 的 systemone）", "打分接口（OpenCode 的 systemone）", "OpenCode's systemone")
                },
                t(
                    "打分介面只有 OpenCode 一類的服務有；其他服務（DeepSeek、通義、Claude、Gemini……）請選「對話模型打分」，或把初篩模型設成「-」關閉初篩、全部交給複審。",
                    "打分接口只有 OpenCode 一类的服务有；其他服务（DeepSeek、通义、Claude、Gemini……）请选「对话模型打分」，或把初筛模型设成「-」关闭初筛、全部交给复审。",
                    "Only OpenCode-like services have systemone; for others (DeepSeek, Qwen, Claude, Gemini…) choose a chat question, or set the screening model to - to switch screening off and leave everything to the review.",
                )
            ));
        }
        let cb = |action: &str| format!("ais:{revision}:{action}");
        let mut rows = vec![];
        if links.len() > 1 {
            for chunk in links.chunks(2) {
                rows.push(
                    chunk
                        .iter()
                        .map(|c| {
                            let chosen = current.as_ref().is_some_and(|now| now.id == c.id);
                            ui::button(
                                format!(
                                    "{}{} {}",
                                    if chosen { "✅ " } else { "" },
                                    badge(&c.id),
                                    c.label()
                                ),
                                cb(&format!("use-{}-{}", role.name(), c.id)),
                            )
                        })
                        .collect(),
                );
            }
        }
        rows.push(vec![ui::button(
            t("✏️ 輸入模型名稱", "✏️ 输入模型名称", "✏️ Type the model"),
            cb(role.name()),
        )]);
        if role == Role::Screen && openai {
            let by_chat = config.screens_by_chat();
            rows.push(vec![
                ui::button(
                    format!(
                        "{}{}",
                        if by_chat { "" } else { "✅ " },
                        t("打分介面", "打分接口", "systemone")
                    ),
                    cb("sby-one"),
                ),
                ui::button(
                    format!(
                        "{}{}",
                        if by_chat { "✅ " } else { "" },
                        t("對話模型打分", "对话模型打分", "Chat question")
                    ),
                    cb("sby-chat"),
                ),
            ]);
        }
        rows.push(vec![ui::button(
            t("« 返回", "« 返回", "« Back"),
            cb("view"),
        )]);
        Ok(ui::menu(destination, text, rows))
    }
    /// `ais:<revision>:<action>` from the page. Every change is checked against
    /// the revision the page was drawn from.
    pub(super) async fn ai_service_callback(
        &self,
        callback: &Callback,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = &callback.from;
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        let t =
            |a: &'static str, b: &'static str, c: &'static str| lang::choose(&language, a, b, c);
        let alert = |text: &str| {
            Effect::new(
                "answerCallbackQuery",
                json!({"callback_query_id":callback.id,"text":text,"show_alert":true}),
            )
        };
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        let Some(access) = self.ai_access(user.id).await? else {
            bail!("此指令只限業主使用。");
        };
        let parts: Vec<&str> = callback.data.split(':').collect();
        let (Some(revision), Some(action)) = (
            parts.get(1).and_then(|v| v.parse::<i64>().ok()),
            parts.get(2).copied(),
        ) else {
            bail!("按鈕資料無效。");
        };
        // The page shows a listed member no such button; one kept from
        // before, or made up, is refused all the same.
        if access != AiAccess::Full && AiAccess::owners_only(action) {
            bail!("這一項只有業主可以操作。");
        }
        let (mut config, current) = ai::service_config(&self.db, &self.tenant).await?;
        // Pages that only show may come from an older one.
        let viewing = matches!(action, "view" | "test" | "conns")
            || action.starts_with("conn-")
            || action.starts_with("role-");
        if !viewing && current != revision {
            bail!("AI 服務設定已更新，請重新開啟 /ai。");
        }
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        // 多組連線 (1.1 補五十六): the connections' pages and the parts'.
        if let Some(more) = self
            .connection_callback(
                user,
                &language,
                access,
                action,
                &mut config,
                current,
                callback,
                at,
            )
            .await?
        {
            effects.extend(more);
            return Ok(effects);
        }
        let mut note = None;
        match action {
            "view" => {}
            "on" => {
                if !config.filled() {
                    return Ok(vec![alert(t(
                        "請先填入服務位址與金鑰，才能開啟總開關。",
                        "请先填入服务地址与密钥，才能开启总开关。",
                        "Fill in the address and key before switching on.",
                    ))]);
                }
                config.enabled = true;
                self.save_ai_service(user.id, &config, "ai_service_on")
                    .await?;
            }
            "off" => {
                config.enabled = false;
                self.save_ai_service(user.id, &config, "ai_service_off")
                    .await?;
            }
            "test" => {
                if !config.filled() {
                    return Ok(vec![alert(lang::choose(
                        &language,
                        "請先填入服務位址與金鑰。",
                        "请先填入服务地址与密钥。",
                        "Fill in the service address and key first.",
                    ))]);
                }
                // The models answer within 20 seconds; a job asks them
                // (run_probe) and redraws this page with the report.
                self.db
                    .enqueue(
                        &format!("{}:aiprobe:{}:{}", self.tenant, user.id, callback.id),
                        &self.scope(user.id),
                        "ai_probe",
                        &json!({"callback": callback}),
                        at,
                    )
                    .await?;
                note = Some(format!(
                    "🧪 {}",
                    t(
                        "測試中……各模型的結果約 20 秒內更新在這一頁。",
                        "测试中……各模型的结果约 20 秒内更新在这一页。",
                        "Testing… each model's result appears on this page within about 20 seconds.",
                    )
                ));
            }
            "base" | "key" | "screen" | "review" | "criteria" | "chat" | "vision" | "climit"
            | "vlimit" => {
                if action == "key" && !self.ai.can_seal() {
                    return Ok(vec![alert(t(
                        "主機缺少 ENCRYPTION_KEY，無法安全保存金鑰；請管理主機的人補上後再填。",
                        "主机缺少 ENCRYPTION_KEY，无法安全保存密钥；请管理主机的人补上后再填。",
                        "The host has no ENCRYPTION_KEY, so no key can be kept safely.",
                    ))]);
                }
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    user.id,
                    &settings::Session {
                        origin: ui::callback_origin(callback, self.bot_id),
                        // The owner's own chat keeps the input inside the deployment scope.
                        chat: user.id,
                        module: "ais_ui".into(),
                        field: format!("{action}:{current}"),
                        sub: None,
                    },
                    at,
                )
                .await?;
                let prompt = match action {
                    "base" => t(
                        "請傳送服務位址，例如 https://opencode.ai/zen（程式會自己接上 /v1/systemone 與 /v1/chat/completions）。",
                        "请发送服务地址，例如 https://opencode.ai/zen（程序会自己接上 /v1/systemone 与 /v1/chat/completions）。",
                        "Send the service address, e.g. https://opencode.ai/zen (/v1/systemone and /v1/chat/completions are added).",
                    ),
                    "key" => t(
                        "請傳送 API 金鑰。保存後這則訊息會立刻刪除，金鑰加密後才存進資料庫，頁面只顯示末四碼。",
                        "请发送 API 密钥。保存后这条消息会立刻删除，密钥加密后才存进数据库，页面只显示末四码。",
                        "Send the API key. The message is deleted once saved, the key is sealed before it is stored, and the page shows only its last four characters.",
                    ),
                    "screen" => t(
                        "請傳送初篩模型名稱，例如 jev-1.13（限時免費版為 jev-1.13-free）；傳「-」關閉初篩，全部交給複審。",
                        "请发送初筛模型名称，例如 jev-1.13（限时免费版为 jev-1.13-free）；发「-」关闭初筛，全部交给复审。",
                        "Send the screening model, e.g. jev-1.13 (free for a while: jev-1.13-free); send - to switch screening off and leave it all to the review.",
                    ),
                    "review" => t(
                        "請傳送複審模型名稱，多個用逗號隔開，例如 big-pickle,mimo-v2.6-flash-free（最多 5 個）。",
                        "请发送复审模型名称，多个用逗号隔开，例如 big-pickle,mimo-v2.6-flash-free（最多 5 个）。",
                        "Send the review models, comma-separated, e.g. big-pickle,mimo-v2.6-flash-free (at most 5).",
                    ),
                    // 10-02, the user: an ad of a kind the built-in question
                    // does not name was screened as safe.
                    "criteria" => t(
                        "請傳送判定補充：用一段話寫出在你的群裡還有哪些也算廣告，例如「云控、群发软件、协议号、引流工具的推广也算广告」。它會加在給初篩模型與複審模型的題目後面，所有群一起生效；最多 300 字，傳「-」清除。存好後到群裡用「测 文字」試幾句廣告和幾句正常話：寫得太寬會把正常聊天判成廣告。",
                        "请发送判定补充：用一段话写出在你的群里还有哪些也算广告，例如「云控、群发软件、协议号、引流工具的推广也算广告」。它会加在给初筛模型与复审模型的题目后面，所有群一起生效；最多 300 字，发「-」清除。存好后到群里用「测 文字」试几句广告和几句正常话：写得太宽会把正常聊天判成广告。",
                        "Send your own criteria: a passage saying what else counts as an ad in your groups, e.g. \"promoting mass-messaging tools counts as an ad\". It is added after the questions the screening and review models get, in every group; at most 300 characters, - clears it. Once saved, try a few ads and a few ordinary messages in a group with the test word: too broad a wording makes ordinary chat an ad.",
                    ),
                    "chat" => t(
                        "請傳送聊天模型名稱（AI 助手用），例如 big-pickle；傳「-」關閉 AI 助手。",
                        "请发送聊天模型名称（AI 助手用），例如 big-pickle；发「-」关闭 AI 助手。",
                        "Send the chat model (for the AI assistant), e.g. big-pickle; send - to switch the assistant off.",
                    ),
                    // 09-30: big-pickle gave no answer on a nude picture in 15
                    // or 30 seconds; ling-3.0-flash-fin rated it 95 in 6.
                    "vision" => t(
                        "請傳送看圖模型名稱（色情檢測用，要能看圖的模型），例如 ling-3.0-flash-fin；big-pickle 遇到色情圖常逾時，不建議。傳「-」關閉看圖。填好後按「🧪 測試連線」：會給它看一張紅色小圖、問是什麼顏色，答對才算通過（判讀準不準要用真的圖片確認）。",
                        "请发送看图模型名称（色情检测用，要能看图的模型），例如 ling-3.0-flash-fin；big-pickle 遇到色情图常超时，不建议。发「-」关闭看图。填好后点「🧪 测试连线」：会给它看一张红色小图、问是什么颜色，答对才算通过（判读准不准要用真的图片确认）。",
                        "Send the vision model (for the NSFW check; it must read pictures), e.g. ling-3.0-flash-fin; big-pickle often times out on explicit pictures, so it is not advised. Send - to switch pictures off. 🧪 Test then shows it a small red picture and passes it only if it names the colour (how well it judges needs real pictures).",
                    ),
                    "climit" => t(
                        "請傳送 AI 助手全機器人每 24 小時最多回答幾次（0 到 100000，0 為暫停）。",
                        "请发送 AI 助手全机器人每 24 小时最多回答几次（0 到 100000，0 为暂停）。",
                        "Send how many answers the AI assistant may give per 24 hours across the bot (0 to 100000; 0 pauses it).",
                    ),
                    _ => t(
                        "請傳送 0 暫停看圖（色情檢測跟著暫停），傳 1 恢復；色情檢測不限張數。",
                        "请发送 0 暂停看图（色情检测跟着暂停），发 1 恢复；色情检测不限张数。",
                        "Send 0 to pause pictures (the NSFW check pauses too) or 1 to resume; there is no daily limit.",
                    ),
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
                        format!("ais:{current}:view"),
                    )]],
                ));
                return Ok(effects);
            }
            "clear" => {
                effects.push(ui::menu(
                    user.id,
                    t(
                        "確定清除金鑰？清除後總開關會關閉，所有群的 AI 功能暫停。",
                        "确定清除密钥？清除后总开关会关闭，所有群的 AI 功能暂停。",
                        "Clear the key? The switch turns off and AI pauses in every group.",
                    )
                    .to_owned(),
                    vec![vec![
                        ui::button(
                            t("確認清除", "确认清除", "Clear"),
                            format!("ais:{current}:clearyes"),
                        ),
                        ui::button(
                            t("« 返回", "« 返回", "« Back"),
                            format!("ais:{current}:view"),
                        ),
                    ]],
                ));
                return Ok(effects);
            }
            "clearyes" => {
                if let Some(first) = config.links().first() {
                    clear_connection_key(&mut config, &first.id)?;
                }
                config.enabled = false;
                self.save_ai_service(user.id, &config, "ai_service_key_cleared")
                    .await?;
            }
            // 授權名單可操作 (10-06): said in full before it is switched on,
            // as it hands the page to people the owners listed for something
            // else.
            "listed" => {
                effects.push(ui::menu(
                    user.id,
                    t(
                        "確定開放給授權名單？\n\n開放後，授權名單（業主私聊 /admins 那一份）上的人，都能私聊發 /ai：可以改各個模型、額度、判定補充與總開關，也能測試連線，改動對所有群生效。\n\n服務位址與金鑰仍只有業主能改。把人移出授權名單，或在這裡關閉，就立刻收回。",
                        "确定开放给授权名单？\n\n开放后，授权名单（业主私聊 /admins 那一份）上的人，都能私聊发 /ai：可以改各个模型、额度、判定补充与总开关，也能测试连线，改动对所有群生效。\n\n服务地址与密钥仍只有业主能改。把人移出授权名单，或在这里关闭，就立刻收回。",
                        "Open /ai to the authorized list?\n\nWhoever is on the authorized list (the owners' /admins) may then send /ai in private chat: they set the models, the limits, the criteria and the switch, and run the test, for every group.\n\nThe address and the key stay the owners' to set. Taking someone off the list, or closing this here, ends it at once.",
                    )
                    .to_owned(),
                    vec![vec![
                        ui::button(
                            t("確認開放", "确认开放", "Open"),
                            format!("ais:{current}:listedon"),
                        ),
                        ui::button(
                            t("« 返回", "« 返回", "« Back"),
                            format!("ais:{current}:view"),
                        ),
                    ]],
                ));
                return Ok(effects);
            }
            "listedon" | "listedoff" => {
                config.listed_access = action == "listedon";
                self.save_ai_service(
                    user.id,
                    &config,
                    if config.listed_access {
                        "ai_service_listed_on"
                    } else {
                        "ai_service_listed_off"
                    },
                )
                .await?;
            }
            _ => bail!("按鈕資料無效。"),
        }
        effects.push(
            self.ai_service_page(user.id, &language, access, note)
                .await?,
        );
        Ok(effects)
    }
    /// The buttons of the connections' pages and the parts' (1.1 補五十六);
    /// `None` for the first page's own.
    #[allow(clippy::too_many_arguments)]
    async fn connection_callback(
        &self,
        user: &User,
        language: &str,
        access: AiAccess,
        action: &str,
        config: &mut ServiceConfig,
        current: i64,
        callback: &Callback,
        at: i64,
    ) -> Result<Option<Vec<Effect>>> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let page = |effect: Effect| Ok(Some(vec![effect]));
        if action == "conns" {
            return page(self.connections_page(user.id, language, access).await?);
        }
        if action == "cadd" {
            let id = add_connection(config, Format::Openai.name())?;
            self.save_ai_service(user.id, config, "ai_service_changed")
                .await?;
            return page(self.connection_page(user.id, language, &id, None).await?);
        }
        if action == "sby-one" || action == "sby-chat" {
            apply_field(
                config,
                "sby",
                if action == "sby-chat" { "chat" } else { "one" },
            )?;
            self.save_ai_service(user.id, config, "ai_service_changed")
                .await?;
            return page(self.role_page(user.id, language, Role::Screen).await?);
        }
        let Some((what, rest)) = action.split_once('-') else {
            return Ok(None);
        };
        match what {
            "role" => {
                let role = Role::parse(rest).context("按鈕資料無效。")?;
                page(self.role_page(user.id, language, role).await?)
            }
            "use" => {
                let (role, id) = rest.split_once('-').context("按鈕資料無效。")?;
                apply_field(config, &format!("use-{role}"), id)?;
                self.save_ai_service(user.id, config, "ai_service_changed")
                    .await?;
                let role = Role::parse(role).context("按鈕資料無效。")?;
                page(self.role_page(user.id, language, role).await?)
            }
            "conn" => page(self.connection_page(user.id, language, rest, None).await?),
            "cfmt" => {
                let (id, format) = match rest.split_once('-') {
                    Some((id, format)) => (id, Some(format)),
                    None => (rest, None),
                };
                let Some(format) = format else {
                    // Which format: the choices, the custom one noted.
                    let mut rows: Vec<Vec<serde_json::Value>> = Format::ALL
                        .chunks(2)
                        .map(|pair| {
                            pair.iter()
                                .map(|f| {
                                    ui::button(
                                        format_label(language, *f),
                                        format!("ais:{current}:cfmt-{id}-{}", f.name()),
                                    )
                                })
                                .collect()
                        })
                        .collect();
                    rows.push(vec![ui::button(
                        t("« 返回", "« 返回", "« Back"),
                        format!("ais:{current}:conn-{id}"),
                    )]);
                    return page(ui::menu(
                        user.id,
                        t(
                            "選這組連線的格式：\n· OpenAI 相容：OpenCode、OpenAI、DeepSeek、通義（compatible-mode）、OpenRouter 等\n· Claude：Anthropic 的 Messages API\n· Gemini：Google 的 generateContent\n· 自訂模板：自己寫請求網址、標頭、請求內容與回答位置（到網頁後台編輯）\n\n位址還是原本格式的預設位址時，會換成新格式的預設位址。",
                            "选这组连线的格式：\n· OpenAI 兼容：OpenCode、OpenAI、DeepSeek、通义（compatible-mode）、OpenRouter 等\n· Claude：Anthropic 的 Messages API\n· Gemini：Google 的 generateContent\n· 自定义模板：自己写请求网址、标头、请求内容与回答位置（到网页后台编辑）\n\n地址还是原本格式的默认地址时，会换成新格式的默认地址。",
                            "Choose this connection's format:\n· OpenAI-compatible: OpenCode, OpenAI, DeepSeek, Qwen compatible mode, OpenRouter…\n· Claude: Anthropic's Messages API\n· Gemini: Google's generateContent\n· Custom template: your own address, headers, body and answer path (edited on the web dashboard)\n\nAn address still the old format's own becomes the new format's.",
                        )
                        .to_owned(),
                        rows,
                    ));
                };
                apply_field(config, &format!("cfmt-{id}"), format)?;
                self.save_ai_service(user.id, config, "ai_service_changed")
                    .await?;
                page(self.connection_page(user.id, language, id, None).await?)
            }
            "cclr" | "cdel" => {
                let confirm = if what == "cclr" {
                    t(
                        "確定清除這組連線的金鑰？用它的功能會停下；複審用的連線清掉時總開關會關閉。",
                        "确定清除这组连线的密钥？用它的功能会停下；复审用的连线清掉时总开关会关闭。",
                        "Clear this connection's key? The parts using it stop; clearing the review's switches AI off.",
                    )
                } else {
                    t(
                        "確定刪除這組連線？還有功能在用的連線不能刪。",
                        "确定删除这组连线？还有功能在用的连线不能删。",
                        "Remove this connection? One a part still uses cannot be removed.",
                    )
                };
                page(ui::menu(
                    user.id,
                    confirm.to_owned(),
                    vec![vec![
                        ui::button(
                            t("確認", "确认", "Confirm"),
                            format!("ais:{current}:{what}yes-{rest}"),
                        ),
                        ui::button(
                            t("« 返回", "« 返回", "« Back"),
                            format!("ais:{current}:conn-{rest}"),
                        ),
                    ]],
                ))
            }
            "cclryes" => {
                clear_connection_key(config, rest)?;
                self.save_ai_service(user.id, config, "ai_service_key_cleared")
                    .await?;
                page(self.connection_page(user.id, language, rest, None).await?)
            }
            "cdelyes" => {
                remove_connection(config, rest)?;
                self.save_ai_service(user.id, config, "ai_service_changed")
                    .await?;
                page(self.connections_page(user.id, language, access).await?)
            }
            "cname" | "cbase" | "ckey" | "cextra" => {
                let connection = config
                    .link(rest)
                    .context("找不到這組連線，請重新開啟 /ai。")?;
                let format = connection.format();
                if what == "cextra" && format == Format::Custom {
                    bail!("自訂模板沒有額外參數，請直接改請求內容模板。");
                }
                if what == "ckey" && !self.ai.can_seal() {
                    bail!("主機缺少 ENCRYPTION_KEY，無法安全保存金鑰；請管理主機的人補上後再填。");
                }
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    user.id,
                    &settings::Session {
                        origin: ui::callback_origin(callback, self.bot_id),
                        chat: user.id,
                        module: "ais_ui".into(),
                        field: format!("{action}:{current}"),
                        sub: None,
                    },
                    at,
                )
                .await?;
                let prompt = match (what, format) {
                    ("cname", _) => t(
                        "請傳送這組連線的名稱（最多 24 字，例如「Claude」「DeepSeek」）；傳「-」清除，改顯示位址。",
                        "请发送这组连线的名称（最多 24 字，例如「Claude」「DeepSeek」）；发「-」清除，改显示地址。",
                        "Send a name for this connection (up to 24 characters, e.g. Claude); - clears it and the address shows.",
                    ),
                    ("cbase", Format::Anthropic) => t(
                        "請傳送服務位址，Claude 官方是 https://api.anthropic.com（程式會接上 /v1/messages）。",
                        "请发送服务地址，Claude 官方是 https://api.anthropic.com（程序会接上 /v1/messages）。",
                        "Send the address; Claude's own is https://api.anthropic.com (/v1/messages is added).",
                    ),
                    ("cbase", Format::Gemini) => t(
                        "請傳送服務位址，Gemini 官方是 https://generativelanguage.googleapis.com（程式會接上 /v1beta/models/模型:generateContent）。",
                        "请发送服务地址，Gemini 官方是 https://generativelanguage.googleapis.com（程序会接上 /v1beta/models/模型:generateContent）。",
                        "Send the address; Gemini's own is https://generativelanguage.googleapis.com (/v1beta/models/<model>:generateContent is added).",
                    ),
                    ("cbase", Format::Custom) => t(
                        "請傳送模板的請求網址（可以用 {{model}}、{{key}}，例如 https://example.com/api/chat）。標頭、請求內容與回答位置請到網頁後台編輯。",
                        "请发送模板的请求网址（可以用 {{model}}、{{key}}，例如 https://example.com/api/chat）。标头、请求内容与回答位置请到网页后台编辑。",
                        "Send the template's request address ({{model}} and {{key}} may be used, e.g. https://example.com/api/chat). Headers, body and answer path are edited on the web dashboard.",
                    ),
                    ("cbase", _) => t(
                        "請傳送服務位址，例如 https://opencode.ai/zen 或 https://api.deepseek.com（程式會接上 /v1/chat/completions）；位址已經寫到版本的（例如 …/compatible-mode/v1）只接上 /chat/completions。",
                        "请发送服务地址，例如 https://opencode.ai/zen 或 https://api.deepseek.com（程序会接上 /v1/chat/completions）；地址已经写到版本的（例如 …/compatible-mode/v1）只接上 /chat/completions。",
                        "Send the address, e.g. https://opencode.ai/zen or https://api.deepseek.com (/v1/chat/completions is added); one that already ends in a version (…/compatible-mode/v1) only gets /chat/completions.",
                    ),
                    ("ckey", _) => t(
                        "請傳送這組連線的 API 金鑰。保存後這則訊息會立刻刪除，金鑰加密後才存進資料庫，頁面只顯示末四碼。",
                        "请发送这组连线的 API 密钥。保存后这条消息会立刻删除，密钥加密后才存进数据库，页面只显示末四码。",
                        "Send this connection's API key. The message is deleted once saved, the key is sealed before it is stored, and the page shows only its last four characters.",
                    ),
                    _ => t(
                        "請傳送額外參數：一個 JSON 物件，會合併進每次請求，例如 {\"reasoning_effort\":\"low\"}（OpenAI 相容）或 {\"output_config\":{\"effort\":\"low\"}}（Claude）；傳「-」清除。金鑰不要寫在這裡。",
                        "请发送额外参数：一个 JSON 对象，会合并进每次请求，例如 {\"reasoning_effort\":\"low\"}（OpenAI 兼容）或 {\"output_config\":{\"effort\":\"low\"}}（Claude）；发「-」清除。密钥不要写在这里。",
                        "Send extra fields: a JSON object merged into every request, e.g. {\"reasoning_effort\":\"low\"} (OpenAI-compatible) or {\"output_config\":{\"effort\":\"low\"}} (Claude); - clears them. Never put a key here.",
                    ),
                };
                page(ui::menu(
                    user.id,
                    lang::escape_html(prompt),
                    vec![vec![ui::button(
                        t(
                            "取消輸入並返回",
                            "取消输入并返回",
                            "Cancel input and return",
                        ),
                        format!("ais:{current}:conn-{rest}"),
                    )]],
                ))
            }
            _ => Ok(None),
        }
    }
    /// The typed address, key or model names for an open `ais_ui` input.
    pub(super) async fn ai_service_input(
        &self,
        session: &settings::Session,
        message: &Message,
        update_id: i64,
        _at: i64,
    ) -> Result<Vec<Effect>> {
        let user = message.from.as_ref().context("缺少使用者。")?;
        let (action, revision) = session
            .field
            .split_once(':')
            .and_then(|(a, r)| Some((a, r.parse::<i64>().ok()?)))
            .context("無效輸入狀態。")?;
        let access = match self.ai_access(user.id).await? {
            Some(access) if access == AiAccess::Full || !AiAccess::owners_only(action) => access,
            // No longer theirs to set (taken off 授權名單 or the owners'
            // switch off since the prompt, or an owners' input someone else
            // holds): the input closes, so that what they type next is not
            // held for it, and what may be a key does not stay readable.
            denied => {
                if action == "key" || action.starts_with("ckey-") {
                    self.redact_typed(update_id).await?;
                }
                settings::cancel(&self.db, &self.tenant, user.id).await?;
                bail!(if denied.is_some() {
                    "這一項只有業主可以操作。"
                } else {
                    "此指令只限業主使用。"
                });
            }
        };
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        let t =
            |a: &'static str, b: &'static str, c: &'static str| lang::choose(&language, a, b, c);
        let (mut config, current) = ai::service_config(&self.db, &self.tenant).await?;
        let text = message.text();
        let text = text.trim();
        // A connection's own field (1.1 補五十六) redraws its page.
        let connection = action.split_once('-').map(|(_, id)| id.to_owned());
        if action == "key" || action.starts_with("ckey-") {
            // The key must not stay readable anywhere: blank it in the inbox
            // and the update archive now, and answer every outcome normally
            // so the chat copy is always deleted with the reply
            // (ui::present_input).
            self.redact_typed(update_id).await?;
            settings::cancel(&self.db, &self.tenant, user.id).await?;
            let problem = if current != revision {
                Some(t(
                    "AI 服務設定已更新，金鑰沒有保存，請重新開啟 /ai。",
                    "AI 服务设置已更新，密钥没有保存，请重新开启 /ai。",
                    "The settings changed meanwhile; the key was not saved. Open /ai again.",
                ))
            } else if !self.ai.can_seal() {
                Some(t(
                    "主機缺少 ENCRYPTION_KEY，金鑰沒有保存。",
                    "主机缺少 ENCRYPTION_KEY，密钥没有保存。",
                    "The host has no ENCRYPTION_KEY; the key was not saved.",
                ))
            } else if !valid_key(text) {
                Some(t(
                    "金鑰格式不對（要 8 到 512 個英數符號、不能有空白），沒有保存。",
                    "密钥格式不对（要 8 到 512 个英数符号、不能有空白），没有保存。",
                    "That does not look like a key (8 to 512 characters, no spaces); nothing was saved.",
                ))
            } else {
                None
            };
            let note = match problem {
                Some(problem) => format!("⚠️ {problem}"),
                None => {
                    match &connection {
                        Some(id) => self.seal_key_for(&mut config, id, text)?,
                        None => self.seal_key(&mut config, text)?,
                    }
                    self.save_ai_service(user.id, &config, "ai_service_key_set")
                        .await?;
                    format!(
                        "🔑 {}",
                        t(
                            "金鑰已加密保存，原訊息已刪除。",
                            "密钥已加密保存，原消息已删除。",
                            "The key is sealed and saved; your message was deleted.",
                        )
                    )
                }
            };
            return Ok(vec![match &connection {
                Some(id) => {
                    self.connection_page(message.chat.id, &language, id, Some(note))
                        .await?
                }
                None => {
                    self.ai_service_page(message.chat.id, &language, access, Some(note))
                        .await?
                }
            }]);
        }
        if current != revision {
            settings::cancel(&self.db, &self.tenant, user.id).await?;
            bail!("AI 服務設定已更新，請重新開啟 /ai。");
        }
        apply_field(&mut config, action, text)?;
        self.save_ai_service(user.id, &config, "ai_service_changed")
            .await?;
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        Ok(vec![match &connection {
            Some(id) => {
                self.connection_page(message.chat.id, &language, id, None)
                    .await?
            }
            None => {
                self.ai_service_page(message.chat.id, &language, access, None)
                    .await?
            }
        }])
    }
    /// 測試連線's report for the page, and its audit: each model's line, or
    /// why none could be asked.
    async fn probe_report(&self, actor: i64, language: &str) -> Result<String> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let results = match self.ai.probe(&self.db, &self.tenant).await {
            Ok(results) => results,
            Err(error) => {
                return Ok(format!(
                    "⚠️ {}",
                    super::editor::error_text(&error, language)
                        .unwrap_or_else(|| lang::localize(language, &error.to_string()))
                ));
            }
        };
        let mut lines = vec![format!("🧪 <b>{}</b>", t("測試連線", "测试连线", "Test"))];
        for probed in &results {
            let model = if probed.connection.is_empty() {
                lang::escape_html(&probed.model)
            } else {
                format!(
                    "{} · {}",
                    lang::escape_html(&probed.model),
                    lang::escape_html(&probed.connection)
                )
            };
            let name = match probed.probe {
                Probe::Chat => format!("💬 {model}"),
                Probe::Vision => format!("{model}{}", t("（看圖）", "（看图）", " (vision)")),
                _ => model,
            };
            lines.push(match &probed.outcome {
                Ok(()) => format!("✅ {name} · {:.1}s", probed.seconds),
                Err(error) => format!("❌ {name} · {}", failure_reason(language, error)),
            });
        }
        self.audit_probe(actor, &results).await?;
        Ok(lines.join("\n"))
    }
    /// 測試連線 on record: how many models answered, and why the others
    /// did not.
    pub(crate) async fn audit_probe(&self, actor: i64, results: &[ai::Probed]) -> Result<()> {
        let failed: Vec<String> = results
            .iter()
            .filter_map(|p| p.outcome.err().map(|error| format!("{}: {error}", p.model)))
            .collect();
        self.db
            .audit(
                &ai::service_scope(&self.tenant),
                actor,
                "ai_service_test",
                &json!({"answered":results.len() - failed.len(),"asked":results.len(),"failed":failed}),
            )
            .await
    }
    /// The key as kept: sealed with ENCRYPTION_KEY, and its last four
    /// characters to recognise it by. Never stored plain.
    pub(crate) fn seal_key(&self, config: &mut ServiceConfig, text: &str) -> Result<()> {
        let id = config
            .links()
            .first()
            .map_or_else(|| "1".to_owned(), |c| c.id.clone());
        self.seal_key_for(config, &id, text)
    }
    /// `seal_key` for connection `id` (connection 1 made when there is none).
    pub(crate) fn seal_key_for(
        &self,
        config: &mut ServiceConfig,
        id: &str,
        text: &str,
    ) -> Result<()> {
        let sealed = self.ai.seal(&self.tenant, text)?;
        config.keep_links();
        if config.connections.is_empty() && id == "1" {
            config.connections.push(Connection {
                id: "1".into(),
                format: Format::Openai.name().into(),
                ..Connection::default()
            });
        }
        let connection = config
            .connections
            .iter_mut()
            .find(|c| c.id == id)
            .context("找不到這組連線，請重新開啟 /ai。")?;
        connection.key = sealed;
        connection.key_hint = text
            .chars()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        Ok(())
    }
    /// Store the settings and note who changed what; the key never goes into
    /// the log, only whether one is set.
    pub(crate) async fn save_ai_service(
        &self,
        actor: i64,
        config: &ServiceConfig,
        action: &str,
    ) -> Result<()> {
        let place = ai::service_scope(&self.tenant);
        let mut config = config.clone();
        config.settle();
        self.db.put_settings(&place, SERVICE, &config).await?;
        // Each connection without its key: whether one is set.
        let connections: Vec<Value> = config
            .links()
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "name": c.name,
                    "format": c.format().name(),
                    "base": c.base,
                    "key_set": !c.key.is_empty(),
                    "extra": !c.extra.trim().is_empty(),
                    "template": c.format() == Format::Custom && !c.body.trim().is_empty(),
                })
            })
            .collect();
        self.db
            .audit(
                &place,
                actor,
                action,
                &json!({
                    "enabled": config.enabled,
                    "base": config.base,
                    "key_set": !config.key.is_empty(),
                    "connections": connections,
                    "routes": {
                        "screen": config.conn_of(Role::Screen).map(|c| c.id),
                        "review": config.conn_of(Role::Review).map(|c| c.id),
                        "chat": config.conn_of(Role::Chat).map(|c| c.id),
                        "vision": config.conn_of(Role::Vision).map(|c| c.id),
                        "screen_by": config.screen_by,
                    },
                    "screen_model": config.screen_model,
                    "review_models": config.review_models,
                    "chat_model": config.chat_model,
                    "chat_daily_limit": config.chat_daily_limit,
                    "vision_model": config.vision_model,
                    "vision_daily_limit": config.vision_daily_limit,
                    "criteria": config.criteria,
                    "listed_access": config.listed_access,
                }),
            )
            .await
    }
    /// Blank a typed key in the stored update, in the inbox and in the
    /// update archive: processed updates stay in both (the archive keeps
    /// every update as received, and backups copy it), and a key must not
    /// stay readable in either (整體審查 09-29: only the inbox was blanked).
    pub(super) async fn redact_typed(&self, update_id: i64) -> Result<()> {
        let mut tx = self.db.pool.begin().await?;
        for table in ["inbox", "update_archive"] {
            let body: Option<String> = sqlx::query_scalar(&self.db.sql(&format!(
                "SELECT body FROM {table} WHERE tenant=? AND update_id=?"
            )))
            .bind(&self.tenant)
            .bind(update_id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(body) = body else {
                continue;
            };
            let mut update: Value = serde_json::from_str(&body)?;
            if !crate::ingress::redact(&mut update) {
                continue;
            }
            sqlx::query(&self.db.sql(&format!(
                "UPDATE {table} SET body=? WHERE tenant=? AND update_id=?"
            )))
            .bind(serde_json::to_string(&update)?)
            .bind(&self.tenant)
            .bind(update_id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
