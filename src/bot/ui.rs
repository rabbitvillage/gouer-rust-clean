//! Native chat menus; presentation never grants permission to perform an action.
use super::{
    engine::Engine,
    lang::{self, escape_html},
    settings,
};
use crate::model::{Callback, Effect};
use anyhow::Result;
use serde_json::{Value, json};
use std::sync::OnceLock;

pub fn text(language: &str, key: &str) -> String {
    static LABELS: OnceLock<Value> = OnceLock::new();
    let labels = LABELS.get_or_init(|| {
        serde_json::from_str(include_str!("../../assets/ui.json")).expect("UI labels")
    });
    labels[language][key]
        .as_str()
        .or_else(|| labels["zh-TW"][key].as_str())
        .unwrap_or("…")
        .to_owned()
}
pub fn icon(module: &str) -> &'static str {
    match module {
        "welcome" => "👋",
        "verification" => "🛡",
        "spam" => "🚫",
        "words" => "⛔",
        "speak" => "🔎",
        "night" => "🌙",
        "toggle" => "🔓",
        "points" => "🏅",
        "lottery" => "🔔",
        "delete" => "🧹",
        "cleanup" => "🧽",
        "warn" => "⚠️",
        "card" => "🪪",
        "linkblock" => "⛓",
        "ai" => "🤖",
        "aichat" => "🤖",
        "nsfw" => "🔞",
        "autobutton" => "🔗",
        "query" => "🔍",
        "postbatch" => "📦",
        _ => "⚙️",
    }
}
pub fn member_status(language: &str, status: &str) -> String {
    let status = match status {
        "creator" | "administrator" | "member" | "restricted" | "left" | "kicked" => status,
        _ => "unknown",
    };
    text(language, &format!("member.status.{status}"))
}
pub fn module_name(language: &str, module: &str) -> String {
    text(language, &format!("module.{module}"))
}
pub fn field_name(language: &str, module: &str, field: &str) -> String {
    text(language, &format!("field.{module}.{field}"))
}
pub fn button(label: impl Into<String>, callback: impl Into<String>) -> Value {
    json!({"text":label.into(),"callback_data":callback.into()})
}
pub fn home_back(language: &str) -> Value {
    button(format!("« {}", text(language, "home_back")), "home")
}
pub fn group_back(language: &str, chat: i64) -> Value {
    button(
        format!("« {}", text(language, "back")),
        format!("manage:{chat}"),
    )
}
/// Add navigation to a single-message result or preview without changing its
/// content, custom buttons, delivery metadata, or menu presentation policy.
pub fn with_back(mut effect: Effect, back: Value) -> Effect {
    if effect.body.get("reply_markup").is_none() {
        effect.body["reply_markup"] = json!({"inline_keyboard":[]});
    }
    let rows = effect.body["reply_markup"]["inline_keyboard"]
        .as_array_mut()
        .expect("inline menu rows");
    if !rows.iter().any(|row| {
        row.as_array().is_some_and(|buttons| {
            buttons
                .iter()
                .any(|b| b["callback_data"] == back["callback_data"])
        })
    }) {
        rows.push(json!([back]));
    }
    effect
}
/// Command replies carry navigation only in private chats: management menus never
/// appear in groups, so a group reply is plain text.
pub fn command_result(chat: i64, body: impl Into<String>, language: &str) -> Effect {
    let effect = Effect::message(chat, body);
    if chat < 0 {
        return effect;
    }
    with_back(effect, home_back(language))
}
/// Deep link that opens the private chat and the group's management panel.
pub fn start_link(username: &str, chat: i64) -> String {
    format!("https://t.me/{username}?start=manage_{chat}")
}
/// Plain group notice after a management menu was sent privately.
pub fn sent_private(language: &str, group: i64, prefix: &str) -> Effect {
    Effect::message(
        group,
        format!(
            "{prefix}{}",
            lang::choose(
                language,
                "管理選單已私訊給你。",
                "管理菜单已私信给你。",
                "The management menu was sent to you privately.",
            )
        ),
    )
}
/// Deep link that opens the private chat on the start screen, which anyone
/// may open (a member's /start in a group, 09-29).
pub fn home_link(username: &str) -> String {
    format!("https://t.me/{username}?start=home")
}
/// Group fallback when the private send is rejected (the admin has never opened a
/// chat with the bot): a deep link that starts the private chat on the panel.
pub fn private_fallback(language: &str, group: i64, username: &str, chat: i64) -> Effect {
    fallback_to(language, group, &start_link(username, chat))
}
fn fallback_to(language: &str, group: i64, link: &str) -> Effect {
    Effect::new(
        "sendMessage",
        json!({"chat_id":group,"text":lang::choose(
            language,
            "無法私訊你。請先點下方按鈕開啟與機器人的對話，選單會在私聊顯示。",
            "无法私信你。请先点下方按钮打开与机器人的对话，菜单会在私聊显示。",
            "I cannot message you privately yet. Open a chat with the bot below; the menu appears there.",
        ),"reply_markup":{"inline_keyboard":[[{"text":lang::choose(language,"開啟私聊","打开私聊","Open private chat"),"url":link}]]}}),
    )
}
/// The start screen sent privately from a group /start, whose fallback link
/// opens the start screen too: a member cannot open the group's panel.
pub fn private_home(mut home: Effect, language: &str, group: i64, username: &str) -> Effect {
    home.body["_on_reject"] =
        serde_json::to_value(fallback_to(language, group, &home_link(username)))
            .expect("fallback effect");
    home
}
/// Plain group notice after the start screen was sent privately.
pub fn sent_home(language: &str, group: i64) -> Effect {
    Effect::message(group, text(language, "home_sent"))
}
/// Send a management menu privately from a group trigger, with the group fallback
/// attached for the case where the private send is rejected.
pub fn private_menu(mut menu: Effect, language: &str, group: i64, username: &str) -> Effect {
    menu.body["_on_reject"] =
        serde_json::to_value(private_fallback(language, group, username, group))
            .expect("fallback effect");
    menu
}
/// Private-chat single screen (D6): a menu for a private chat becomes the chat's
/// one screen once delivered (see `AfterSend::screen`).
pub fn mark_screen(effect: &mut Effect) {
    mark(effect, true);
}
/// A transient private-chat hint, gone with the next hint or screen.
pub fn mark_hint(effect: &mut Effect) {
    mark(effect, false);
}
fn mark(effect: &mut Effect, screen: bool) {
    let private = effect.body["chat_id"].as_i64().is_some_and(|c| c > 0);
    let method = effect.method.as_str();
    // A menu headed by a picture (the start screen's, 首頁文案 10-04) is a
    // screen as a text one is: sent anew, it replaces the one before.
    let media_menu = screen
        && effect.body["_ui"] == true
        && matches!(method, "sendPhoto" | "sendVideo" | "sendAnimation");
    if !private
        || !(method == "sendMessage" || (screen && method == "editMessageText") || media_menu)
    {
        return;
    }
    let mut hook: crate::content::delivery::AfterSend = effect
        .body
        .get("_after_send")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    if screen {
        hook.screen = true;
    } else {
        hook.hint = true;
    }
    effect.body["_after_send"] = serde_json::to_value(hook).expect("after-send hook");
}
pub fn menu(chat: i64, body: impl Into<String>, rows: Vec<Vec<Value>>) -> Effect {
    Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":body.into(),"parse_mode":"HTML",
        "_ui":true,"reply_markup":{"inline_keyboard":rows}}),
    )
}
pub fn short(value: &str, max: usize) -> String {
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = value.chars();
    let result = chars.by_ref().take(max).collect::<String>();
    if chars.next().is_some() {
        format!("{result}…")
    } else {
        result
    }
}
pub fn state(language: &str, enabled: bool) -> String {
    format!(
        "{} {}",
        // 09-26: no coloured dots (operator decision); ✅／❌ as on every page.
        if enabled { "✅" } else { "❌" },
        text(language, if enabled { "on" } else { "off" })
    )
}
pub fn plain_text(body: &Value) -> String {
    let content = body["text"].as_str().unwrap_or_default();
    if body["parse_mode"] != "HTML" {
        return content.into();
    }
    // Menu HTML uses only these static formatting tags; decode escaped data afterwards.
    let mut plain = content.to_owned();
    for tag in ["<b>", "</b>", "<i>", "</i>", "<code>", "</code>"] {
        plain = plain.replace(tag, "");
    }
    plain
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}
/// Navigate in the same bot-owned text message in private chats and groups.
/// Explicit menu effects replace both text and buttons; previews and other destinations
/// remain separate deliveries. Never fall back to deleting the source message.
fn menu_source(callback: &Callback, bot: i64) -> Option<&crate::model::Message> {
    callback.message.as_ref().filter(|m| {
        ((m.chat.kind == "private" && m.chat.id == callback.from.id)
            || (m.chat.is_group() && m.chat.id < 0))
            && m.message_id > 0
            && m.text.is_some()
            && m.from.as_ref().is_some_and(|u| u.id == bot && u.is_bot)
    })
}
/// The private menu message a prompt replaces. A group trigger sends a fresh
/// private message whose id is unknown here, so it has no origin.
pub fn callback_origin(callback: &Callback, bot: i64) -> Option<settings::MenuOrigin> {
    menu_source(callback, bot)
        .filter(|m| m.chat.id == callback.from.id)
        .map(|m| settings::MenuOrigin {
            chat: m.chat.id,
            message: m.message_id,
        })
}
pub fn is_management_chat(callback: &Callback, target: i64) -> bool {
    callback.message.as_ref().is_some_and(|m| {
        (m.chat.kind == "private" && m.chat.id == callback.from.id)
            || (m.chat.is_group() && m.chat.id == target)
    })
}
pub fn input_hint(language: &str, destination: i64) -> &'static str {
    if destination >= 0 {
        return "";
    }
    lang::choose(
        language,
        "\n\n請回覆這則選單訊息輸入內容；一般群聊不會套用。",
        "\n\n请回复这条菜单消息输入内容；普通群聊不会应用。",
        "\n\nReply to this menu message to enter a value. Ordinary group messages are ignored.",
    )
}
/// A private-menu click is acknowledged the moment it is picked up, in parallel
/// with handling, so the button stops spinning after one round trip. Only the
/// clicks in [`answers_with_text`] wait for their handler's answer; any text
/// another private click's handler has for it is relayed (see `present`);
/// group clicks keep the toast.
pub fn early_ack(callback: &Callback) -> bool {
    let private = callback
        .message
        .as_ref()
        .is_some_and(|m| m.chat.kind == "private" && m.chat.id == callback.from.id);
    private && !answers_with_text(&callback.data)
}
/// Clicks whose answer is itself the result, so they answer themselves (a
/// click can be answered once; a second answer never shows): verification and
/// lottery answers carry alerts, a 驗證碼's 🔄 says whether a new picture
/// came (09-28), a confirmed 導入配置 its count (or the alert
/// when the bot cannot delete there, 09-28), and a card preview says it was
/// sent, or why there is nothing to preview (09-28 review). Every other text
/// answer is known only as the handler runs, and a private click's is relayed
/// instead (09-28 按鈕提示, see `relay_answer_text`); keep this list to what
/// must stay a pop-up.
fn answers_with_text(data: &str) -> bool {
    match data.split(':').next().unwrap_or("") {
        "v" | "vr" | "lottery" | "cardp" => true,
        "imp" => data.ends_with(":yes"),
        _ => false,
    }
}
/// A transient hint in a private chat (D6): replaced by the next hint, gone
/// when the next screen lands.
pub fn hint(chat: i64, text: &str) -> Effect {
    let mut effect = Effect::message(chat, text);
    mark_hint(&mut effect);
    effect
}
/// `present_callback`, minus the acknowledgement when it was already sent at
/// pickup (see `early_ack`); the text meant for it is relayed first.
pub fn present(
    callback: &Callback,
    bot: i64,
    username: &str,
    language: &str,
    mut effects: Vec<Effect>,
) -> Vec<Effect> {
    let early = early_ack(callback);
    if early {
        relay_answer_text(callback, &mut effects);
    }
    let mut effects = present_callback(callback, bot, username, language, effects);
    if early {
        effects.retain(|e| {
            !(e.method == "answerCallbackQuery" && e.body["callback_query_id"] == callback.id)
        });
    }
    effects
}
/// 按鈕提示 (09-28): a click acknowledged at pickup cannot be answered again,
/// so the toast or alert its handler put in the answer would never show. The
/// text heads the page the click redraws instead (⚠️ for an alert, ✅ for a
/// toast, unless it starts with its own symbol), or, when the click redraws
/// no page it can head, comes as a hint in the clicker's private chat.
fn relay_answer_text(callback: &Callback, effects: &mut Vec<Effect>) {
    let mut notes = vec![];
    for effect in effects.iter_mut() {
        if effect.method != "answerCallbackQuery" || effect.body["callback_query_id"] != callback.id
        {
            continue;
        }
        let Some(body) = effect.body.as_object_mut() else {
            continue;
        };
        let alert = body.remove("show_alert") == Some(json!(true));
        if let Some(Value::String(text)) = body.remove("text")
            && !text.trim().is_empty()
        {
            notes.push((text, alert));
        }
    }
    if notes.is_empty() {
        return;
    }
    // The page this click redraws: the last menu for the clicker's chat
    // (what `present_callback` edits in place), when its text can take a
    // line on top without shifting formatting entities.
    let page = effects.iter().rposition(|e| {
        e.method == "sendMessage"
            && e.body["_ui"] == true
            && (e.body["_public"] != true || e.body["chat_id"] == callback.from.id)
            && e.body["text"].is_string()
            && e.body.get("entities").is_none()
    });
    let Some(page) = page else {
        for (text, _) in notes {
            effects.push(hint(callback.from.id, &text));
        }
        return;
    };
    let body = &mut effects[page].body;
    let html = body["parse_mode"] == "HTML";
    let mut head = String::new();
    for (text, alert) in notes {
        let symbol = if text.chars().next().is_some_and(char::is_alphanumeric) {
            if alert { "⚠️ " } else { "✅ " }
        } else {
            ""
        };
        let text = if html { escape_html(&text) } else { text };
        head.push_str(&format!("{symbol}{text}\n\n"));
    }
    let text = body["text"].as_str().unwrap_or_default();
    body["text"] = json!(format!("{head}{text}"));
}
/// Management menus (`_ui`) always land in the clicker's private chat; only menus
/// marked `_public` (member self-service) stay where the button was. A click on a
/// private menu updates that message in place; a click from a group sends a fresh
/// private menu, tells the clicker so in the button toast, and carries the group
/// fallback for a rejected private send.
pub fn present_callback(
    callback: &Callback,
    bot: i64,
    username: &str,
    language: &str,
    mut effects: Vec<Effect>,
) -> Vec<Effect> {
    let private = callback.from.id;
    let origin = callback.message.as_ref().map_or(private, |m| m.chat.id);
    let from_group = origin != private && origin < 0;
    let mut moved = false;
    for effect in &mut effects {
        let public = effect
            .body
            .as_object_mut()
            .and_then(|b| b.remove("_public"))
            == Some(json!(true));
        if effect.body["_ui"] != true {
            continue;
        }
        if public {
            if effect.body["chat_id"] == private {
                effect.body["chat_id"] = json!(origin);
            }
            continue;
        }
        effect.body["chat_id"] = json!(private);
        mark_screen(effect);
        if from_group {
            moved = true;
            effect.body["_on_reject"] =
                serde_json::to_value(private_fallback(language, origin, username, origin))
                    .expect("fallback effect");
        }
    }
    if moved {
        for effect in &mut effects {
            if effect.method == "answerCallbackQuery" && effect.body.get("text").is_none() {
                effect.body["text"] = json!(lang::choose(
                    language,
                    "管理選單已私訊給你。",
                    "管理菜单已私信给你。",
                    "The management menu was sent to you privately.",
                ));
            }
        }
    }
    let source = menu_source(callback, bot);
    let replacement = effects
        .iter()
        .rposition(|e| e.body["_ui"] == true && e.method == "sendMessage");
    effects
        .into_iter()
        .enumerate()
        .filter_map(|(index, mut effect)| {
            let is_menu =
                effect.body.as_object_mut().and_then(|b| b.remove("_ui")) == Some(json!(true));
            if is_menu
                && effect.method == "sendMessage"
                && replacement == Some(index)
                && let Some(source) = source.filter(|m| effect.body["chat_id"] == m.chat.id)
            {
                if source.text.as_deref() == Some(plain_text(&effect.body).as_str())
                    && source.extra.get("reply_markup") == effect.body.get("reply_markup")
                {
                    return None;
                }
                effect.method = "editMessageText".into();
                effect.body["message_id"] = json!(source.message_id);
            }
            Some(effect)
        })
        .collect()
}

/// Continue an input flow in the actor's private chat after saving the value,
/// replacing the private menu the prompt came from when it is known.
pub fn present_input(
    session: &settings::Session,
    message: &crate::model::Message,
    mut effects: Vec<Effect>,
) -> Vec<Effect> {
    let Some(actor) = message.from.as_ref().map(|u| u.id) else {
        return effects;
    };
    // Single screen (D6): the typed input is removed once handled, the updated
    // menu is the screen, and any other message to the actor is a hint.
    if message.chat.kind == "private" && message.chat.id == actor {
        for effect in effects.iter_mut() {
            if effect.body["_ui"] != true && effect.body["chat_id"] == actor {
                mark_hint(effect);
            }
        }
        effects.push(Effect::delete(actor, message.message_id));
    }
    let replacement = effects
        .iter()
        .rposition(|e| e.body["_ui"] == true && e.method == "sendMessage");
    for (index, effect) in effects.iter_mut().enumerate() {
        let is_menu =
            effect.body.as_object_mut().and_then(|b| b.remove("_ui")) == Some(json!(true));
        if !is_menu {
            continue;
        }
        effect.body["chat_id"] = json!(actor);
        mark_screen(effect);
        if replacement == Some(index)
            && effect.method == "sendMessage"
            && let Some(origin) = session
                .origin
                .as_ref()
                .filter(|o| o.chat == actor && o.message > 0)
        {
            effect.method = "editMessageText".into();
            effect.body["message_id"] = json!(origin.message);
        }
    }
    effects
}

impl Engine {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn setting_prompt(
        &self,
        chat: i64,
        module: &str,
        field_key: &str,
        actor: i64,
        destination: i64,
        language: &str,
        at: i64,
        origin: Option<settings::MenuOrigin>,
        sub: Option<&str>,
    ) -> Result<Effect> {
        use settings::Input;
        // Opening a prompt is a view; saving the value asks the platform live.
        self.require_manage_view(chat, actor, at).await?;
        let spec = settings::module(module)?;
        let field = spec
            .fields
            .iter()
            .find(|f| f.key == field_key)
            .ok_or_else(|| anyhow::anyhow!("未知設定欄位。"))?;
        if matches!(field.input, Input::Bool | Input::Choice(_)) {
            anyhow::bail!("請使用設定面板的按鈕選擇。");
        }
        let label = field_name(language, module, field_key);
        let tr = |tw, cn, en| lang::choose(language, tw, cn, en);
        let send = tr("請發送", "请发送", "Send ");
        // One sentence with the accepted range, like the reference bot's prompts;
        // the ten-minute expiry still applies, it is just not announced.
        let prompt = match field.input {
            Input::Integer(_, _) if field_key == "push_chat" => text(language, "input_channel"),
            Input::Integer(_, _) if module == "card" && field_key == "delete_after" => tr(
                "請發送名片發出後多久刪除，精確到秒：例如 90、1分30秒、2m、1小時（0＝不刪除，最長 47 小時 59 分）：",
                "请发送名片发出后多久删除，精确到秒：例如 90、1分30秒、2m、1小时（0＝不删除，最长 47 小时 59 分）：",
                "Send how long after posting a card is deleted, to the second: e.g. 90, 1m30s, 2m, 1h (0 = keep; at most 47h 59m):",
            )
            .to_owned(),
            Input::Integer(_, _) if module == "query" && field_key.ends_with("_delete_after") => {
                tr(
                    "請發送查詢結果發出後多久刪除，精確到秒：例如 90、1分30秒、2m（0＝不刪除，最長 47 小時 59 分）：",
                    "请发送查询结果发出后多久删除，精确到秒：例如 90、1分30秒、2m（0＝不删除，最长 47 小时 59 分）：",
                    "Send how long after posting a lookup's answer is deleted, to the second: e.g. 90, 1m30s, 2m (0 = keep; at most 47h 59m):",
                )
                .to_owned()
            }
            // ✏️ 自訂 (業主 09-28「验证时长添加一个自定义」).
            Input::Integer(_, _) if module == "verification" && field_key == "timeout_seconds" => {
                tr(
                    "請發送驗證時長，精確到秒：例如 90、1分30秒、2m、1小時（30 秒至 24 小時）：",
                    "请发送验证时长，精确到秒：例如 90、1分30秒、2m、1小时（30 秒至 24 小时）：",
                    "Send the time limit, to the second: e.g. 90, 1m30s, 2m, 1h (30 seconds to 24 hours):",
                )
                .to_owned()
            }
            Input::Integer(_, _) if module == "aichat" && field_key == "delete_after" => tr(
                "請發送 AI 回答發出後多久刪除，精確到秒：例如 90、1分30秒、2m（0＝不刪除，最長 47 小時 59 分）：",
                "请发送 AI 回答发出后多久删除，精确到秒：例如 90、1分30秒、2m（0＝不删除，最长 47 小时 59 分）：",
                "Send how long after posting an AI answer is deleted, to the second: e.g. 90, 1m30s, 2m (0 = keep; at most 47h 59m):",
            )
            .to_owned(),
            // 群組&成員 (10-05): the profile-change notice's lifetime.
            Input::Integer(_, _) if module == "memberwatch" && field_key == "notice_after" => tr(
                "請發送資料變更提醒發出後多久刪除，精確到秒：例如 90、1分30秒、2m、1小時（0＝不刪除，最長 47 小時 59 分）：",
                "请发送资料变更提醒发出后多久删除，精确到秒：例如 90、1分30秒、2m、1小时（0＝不删除，最长 47 小时 59 分）：",
                "Send how long after posting a profile-change notice is deleted, to the second: e.g. 90, 1m30s, 2m, 1h (0 = keep; at most 47h 59m):",
            )
            .to_owned(),
            // AI 審核 (10-05): the time a muted member has for the sum.
            Input::Integer(_, _) if module == "ai" && field_key == "appeal_deadline" => tr(
                "請發送自助解封期限：被 AI 禁言後要在這段時間內完成自助解封，逾期禁言改為永久。例如 30分、2小時、1天、1小時30分，或直接輸入秒數（1 分鐘至 30 天；0＝不限）：",
                "请发送自助解封期限：被 AI 禁言后要在这段时间内完成自助解封，逾期禁言改为永久。例如 30分、2小时、1天、1小时30分，或直接输入秒数（1 分钟至 30 天；0＝不限）：",
                "Send the time a muted member has for the self-service sum; after it the mute is for good. E.g. 30m, 2h, 1d, 1h30m, or seconds (1 minute to 30 days; 0 = no limit):",
            )
            .to_owned(),
            // 清理延遲 (09-29): to the second, like 媒體刪除.
            Input::Integer(_, _) if module == "cleanup" && field_key == "after" => tr(
                "請發送清理延遲，精確到秒：例如 90、1分30秒、2m（0＝立刻刪除，最長 47 小時 59 分）：",
                "请发送清理延迟，精确到秒：例如 90、1分30秒、2m（0＝立刻删除，最长 47 小时 59 分）：",
                "Send the cleanup delay, to the second: e.g. 90, 1m30s, 2m (0 = at once; at most 47h 59m):",
            )
            .to_owned(),
            // 夜間時段 to the minute (09-29).
            Input::Integer(_, _) if module == "night" && field_key == "start_hour" => tr(
                "請發送夜間開始時間，精確到分鐘：例如 23:30，或整點 23：",
                "请发送夜间开始时间，精确到分钟：例如 23:30，或整点 23：",
                "Send when the night starts, to the minute: e.g. 23:30, or 23 for the hour:",
            )
            .to_owned(),
            Input::Integer(_, _) if module == "night" && field_key == "end_hour" => tr(
                "請發送夜間結束時間，精確到分鐘：例如 07:15，或整點 7：",
                "请发送夜间结束时间，精确到分钟：例如 07:15，或整点 7：",
                "Send when the night ends, to the minute: e.g. 07:15, or 7 for the hour:",
            )
            .to_owned(),
            Input::Integer(_, _) if module == "delete" && field_key == "invite_link_after" => tr(
                "請發送 /link 的回覆發出後多久刪除，精確到秒：例如 90、1分30秒、2m、1小時（最短 1 秒，最長 47 小時 59 分；不想刪請按「關閉」）：",
                "请发送 /link 的回复发出后多久删除，精确到秒：例如 90、1分30秒、2m、1小时（最短 1 秒，最长 47 小时 59 分；不想删请按「关闭」）：",
                "Send how long after posting /link's answer is deleted, to the second: e.g. 90, 1m30s, 2m, 1h (1 s to 47h 59m; tap Off to keep it):",
            )
            .to_owned(),
            Input::Integer(_, _) if module == "delete" && field_key == "media_after" => tr(
                "請發送媒體發出後多久刪除，精確到秒：例如 90、1分30秒、2m、1小時（0＝不刪除，最長 47 小時 59 分）：",
                "请发送媒体发出后多久删除，精确到秒：例如 90、1分30秒、2m、1小时（0＝不删除，最长 47 小时 59 分）：",
                "Send how long after posting media is deleted, to the second: e.g. 90, 1m30s, 2m, 1h (0 = keep; at most 47h 59m):",
            )
            .to_owned(),
            // Where 0 means no limit, the prompt says so (as the reference bot's).
            Input::Integer(min, max)
                if module == "points"
                    && matches!(
                        field_key,
                        "message_daily_cap" | "min_length" | "invite_daily_limit"
                    ) =>
            {
                format!(
                    "{send}{label}（{min}-{max}，{}）：",
                    tr("0 表示不限", "0 表示不限", "0 = no limit")
                )
            }
            Input::Integer(min, max) if module == "warn" && field_key == "expire_days" => {
                format!(
                    "{send}{label}（{min}-{max}，{}）：",
                    tr("0 表示永不過期", "0 表示永不过期", "0 = forever")
                )
            }
            Input::Integer(min, max) => format!("{send}{label}（{min}-{max}）："),
            // AI 助手's fortune words: up to 5, commas separate them too.
            Input::Lines if module == "aichat" => format!(
                "{send}{label}（{}）：\n\n{}: 抽签, cq",
                tr(
                    "最多 5 個、每個 1 到 20 字，每行一個或用逗號隔開，輸入 - 清空",
                    "最多 5 个、每个 1 到 20 字，每行一个或用逗号隔开，输入 - 清空",
                    "up to 5, 1 to 20 characters each, one per line or separated by commas, - clears"
                ),
                tr("例如", "例如", "e.g.")
            ),
            // 必須訂閱頻道 (10-03): a channel's number is negative, and the
            // bot tells who has joined only where it is an administrator.
            // The example used to be a member's number, which no channel has.
            Input::Lines if module == "speak" && field_key == "required_channels" => format!(
                "{send}{label}（{}）：\n\n{}:\n-1001234567890\n-1009876543210\n\n{}",
                tr(
                    "每行一個，輸入 - 清空",
                    "每行一个，输入 - 清空",
                    "one per line, - clears"
                ),
                tr("例如", "例如", "e.g."),
                tr(
                    "頻道編號是 -100 開頭的負數。機器人要先是該頻道的管理員，才查得到成員有沒有訂閱；查不到的頻道不會存檔。",
                    "频道编号是 -100 开头的负数。机器人要先是该频道的管理员，才查得到成员有没有订阅；查不到的频道不会保存。",
                    "A channel's ID is a negative number starting with -100. The bot must be an administrator of the channel to tell who has subscribed; a channel it cannot check is not saved.",
                )
            ),
            Input::Lines => {
                let example = if field_key == "whitelist" {
                    "123456789\n987654321"
                } else {
                    tr("詞條一\n詞條二", "词条一\n词条二", "first\nsecond")
                };
                format!(
                    "{send}{label}（{}）：\n\n{}:\n{example}",
                    tr(
                        "每行一個，輸入 - 清空",
                        "每行一个，输入 - 清空",
                        "one per line, - clears"
                    ),
                    tr("例如", "例如", "e.g.")
                )
            }
            Input::Content => format!(
                "{send}{label}（{}）：",
                tr(
                    "文字、圖片或影片",
                    "文字、图片或视频",
                    "text, photo or video"
                )
            ),
            Input::Buttons => format!("{send}{label}：\n{}", text(language, "input_buttons")),
            // 歡迎's text and media, each on its own (10-03, the owner:
            // 分開上傳，方便單獨修改); the text's prompt shows what is set
            // and the words it may hold.
            Input::ContentText => {
                let current = settings::current(&self.db, &self.scope(chat), module).await?;
                let set = current["content"]["text"].as_str().unwrap_or("");
                let shown = if set.is_empty() {
                    String::new()
                } else {
                    // Its lines as written; a long one is cut.
                    let mut head: String = set.chars().take(500).collect();
                    if set.chars().count() > 500 {
                        head.push('…');
                    }
                    format!(
                        "{}\n<blockquote>{}</blockquote>\n\n",
                        tr("目前的文字：", "目前的文字：", "The text now:"),
                        escape_html(&head)
                    )
                };
                format!(
                    "{shown}{}\n\n{}",
                    tr(
                        "請發送新的歡迎文字（粗體、連結等格式會保留）：只換文字，已設定的圖片或影片不變。發送 - 清空文字；圖片或影片請用「編輯媒體」。",
                        "请发送新的欢迎文字（粗体、链接等格式会保留）：只换文字，已设置的图片或视频不变。发送 - 清空文字；图片或视频请用「编辑媒体」。",
                        "Send the new welcome text (formatting is kept): only the text changes, the media stays. Send - to clear it; use Edit media for a photo or video.",
                    ),
                    tr(
                        "可用變數：\n{AT} — @ 新成員（沒有用戶名的顯示名字）\n{MENTION} — 新成員的名字（可點）\n{NAME} — 新成員的名字\n{GROUPNAME} — 群名\n\n「@ 新成員」開著時，文字裡沒寫 {AT} 或 {MENTION}，機器人會自動在最前面 @ 新成員。",
                        "可用变量：\n{AT} — @ 新成员（没有用户名的显示名字）\n{MENTION} — 新成员的名字（可点）\n{NAME} — 新成员的名字\n{GROUPNAME} — 群名\n\n「@ 新成员」开着时，文字里没写 {AT} 或 {MENTION}，机器人会自动在最前面 @ 新成员。",
                        "Variables:\n{AT} — @ the newcomer (the name of one without a username)\n{MENTION} — the newcomer's name, linked\n{NAME} — the newcomer's name\n{GROUPNAME} — the group's name\n\nWhile “@ newcomer” is on and the text holds neither {AT} nor {MENTION}, the bot opens the welcome with the newcomer's @.",
                    )
                )
            }
            Input::Media => tr(
                "請發送一張圖片、影片、動圖或檔案：只換媒體，已設定的文字不變（有附文字時，附的文字會成為歡迎文字）。發送 - 移除媒體；文字請用「編輯文字」。",
                "请发送一张图片、视频、动图或文件：只换媒体，已设置的文字不变（有附文字时，附的文字会成为欢迎文字）。发送 - 移除媒体；文字请用「编辑文字」。",
                "Send a photo, video, GIF or file: only the media changes, the text stays (a caption sent with it becomes the welcome text). Send - to remove the media; use Edit text for the text.",
            )
            .to_owned(),
            _ => {
                let range = match (module, field_key) {
                    ("points", "checkin_keyword") => {
                        tr("（1-20 個字符）", "（1-20 个字符）", " (1-20 characters)")
                    }
                    ("points", "points_alias" | "rank_alias") => tr(
                        "（1-20 個字符，發送 - 清除）",
                        "（1-20 个字符，发送 - 清除）",
                        " (1-20 characters, - clears)",
                    ),
                    ("linkblock", "open_word" | "close_word") => tr(
                        "（發送 - 清除；清除開門關鍵字即停用開門）",
                        "（发送 - 清除；清除开门关键词即停用开门）",
                        " (- clears; a cleared open word turns the door off)",
                    ),
                    ("aichat", "prompt") => tr(
                        "（最多 500 字，發送 - 恢復預設；可用 {USER} 提問者、{GROUP} 群名、{BOT_NAME} 機器人名字）",
                        "（最多 500 字，发送 - 恢复默认；可用 {USER} 提问者、{GROUP} 群名、{BOT_NAME} 机器人名字）",
                        " (up to 500 characters, - restores the default; {USER} is the asker, {GROUP} the group, {BOT_NAME} the bot)",
                    ),
                    _ => "",
                };
                let current = settings::current(&self.db, &self.scope(chat), module).await?;
                match current[field_key].as_str().filter(|v| !v.is_empty()) {
                    Some(value) => format!(
                        "{label}: {}\n\n{}{label}{range}：",
                        escape_html(value),
                        tr("請發送新的", "请发送新的", "Send the new ")
                    ),
                    None => format!("{send}{label}{range}："),
                }
            }
        };
        let suffix = sub.map(|s| format!(":{s}")).unwrap_or_default();
        let mut rows = vec![];
        if field_key == "timezone" {
            for zone in [
                "Asia/Taipei",
                "Asia/Tokyo",
                "Asia/Shanghai",
                "UTC",
                "America/New_York",
                "Europe/London",
            ] {
                rows.push(vec![button(
                    zone,
                    format!("p:{chat}:{module}:{field_key}:{zone}{suffix}"),
                )]);
            }
        }
        rows.push(vec![button(
            tr("« 返回", "« 返回", "« Back"),
            format!("scancel:{chat}:{module}{suffix}"),
        )]);
        settings::save_session(
            &self.db,
            &self.tenant,
            actor,
            &settings::Session {
                chat,
                module: module.into(),
                field: field_key.into(),
                origin,
                sub: sub.map(str::to_owned),
            },
            at,
        )
        .await?;
        Ok(menu(
            destination,
            format!("{prompt}{}", input_hint(language, destination)),
            rows,
        ))
    }
    /// Title, type and member count for the management panel, reused for
    /// `CHAT_CACHE_SECONDS` so reopening the panel needs no platform round trip.
    pub(super) async fn chat_overview(&self, chat: i64) -> Result<(Value, Option<i64>)> {
        let at = crate::db::now();
        if let Some(cached) = self.lookups.chat(chat, at) {
            return Ok((cached["info"].clone(), cached["count"].as_i64()));
        }
        let (info, count) = tokio::join!(
            self.api.call("getChat", json!({"chat_id":chat})),
            self.api.call("getChatMemberCount", json!({"chat_id":chat}))
        );
        let info = info?;
        let count = count.ok().and_then(|v| v.as_i64());
        self.lookups
            .put_chat(chat, json!({"info":info,"count":count}), at);
        Ok((info, count))
    }
    pub(super) async fn manage_panel(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
    ) -> Result<Effect> {
        let (info, count) = self.chat_overview(chat).await?;
        let bound: Option<i64> = sqlx::query_scalar(
            &self
                .db
                .sql("SELECT active FROM chats WHERE tenant=? AND chat_id=?"),
        )
        .bind(&self.tenant)
        .bind(chat)
        .fetch_optional(&self.db.pool)
        .await?;
        let channel = info["type"] == "channel";
        let item = |key: &str| {
            super::emoji::button(key, module_name(language, key), format!("m:{chat}:{key}"))
        };
        let link = |key: &str, data: String| super::emoji::button(key, text(language, key), data);
        let mut rows = vec![];
        if !channel {
            // Two columns in the reference bot's order (群組詳情); only 定時訊息 and
            // 群名片 span the row, as there. Where the reference pairs a feature
            // this bot lacks, the neighbouring entries pair up instead, so every
            // other row stays split. Every entry is on this first screen; channel
            // auto-buttons only act in channels and paid features are retired
            // (A3: only cloning is paid), so neither is offered for a group.
            // 09-26: 群組&成員 opens its watch settings, which lead on to
            // the member list. 統計 and 邀請連結 take their reference places
            // beside 群組&成員 and 自動刪除. 09-28: 色情檢測 is back in the
            // reference's fourth row beside 閃退屏蔽, and 反應測試 moved down
            // beside 查詢功能. 09-30: 入群審核, which spanned its row, went
            // into 入群驗證 (the 业主「把入群审核框去掉」).
            rows.extend([
                vec![item("welcome"), item("verification")],
                vec![item("spam"), item("words")],
                vec![item("nsfw"), item("quickleave")],
                // AI 審核 and AI 助手 (09-28) side by side.
                vec![item("ai"), item("aichat")],
                vec![
                    link("keywords", format!("m:{chat}:keywords")),
                    item("speak"),
                ],
                vec![item("night"), item("toggle")],
                vec![link("announcements", format!("lib:ann:{chat}:0"))],
                vec![
                    item("points"),
                    super::emoji::button(
                        "lotteries",
                        module_name(language, "lottery"),
                        format!("m:{chat}:lottery"),
                    ),
                ],
                vec![link("stats", format!("st:{chat}")), item("memberwatch")],
                vec![item("card")],
                vec![item("invite"), item("delete")],
                vec![
                    link("group_commands", format!("gc:{chat}")),
                    link("permissions", format!("perm:{chat}")),
                ],
                vec![
                    link("import_config", format!("imp:{chat}")),
                    link("group_tags", format!("tag:{chat}")),
                ],
                // 查詢功能 (09-28): the last feature, as in the reference
                // bot, beside 反應測試.
                vec![link("reaction", format!("rxlist:{chat}:0")), item("query")],
            ]);
            // 設我為管理員 (10-27, bot::promote): an owner, in a group
            // they did not create.
            if self
                .offers_promotion(chat, destination, crate::db::now())
                .await?
            {
                rows.push(vec![button(
                    format!("👑 {}", text(language, "make_me_admin")),
                    format!("{}{chat}", super::promote::PREFIX),
                )]);
            }
            if bound != Some(1) {
                rows.push(vec![link("bind", format!("bindui:{chat}"))]);
            }
        } else {
            rows.push(vec![
                link("keywords", format!("lib:kw:{chat}:0")),
                item("autobutton"),
            ]);
            rows.push(vec![link("announcements", format!("lib:ann:{chat}:0"))]);
            rows.push(vec![item("delete")]);
            rows.push(vec![
                link("information", format!("ginfo:{chat}")),
                link("permissions", format!("perm:{chat}")),
            ]);
            if bound != Some(1) {
                rows.push(vec![link("bind", format!("bindui:{chat}"))]);
            }
        }
        // Its own key (`:back`, 10-26): a color chosen for the home page's
        // 設置群組 no longer reaches the way back.
        rows.push(vec![button(
            format!("« {}", text(language, "back")),
            "groups:0:back",
        )]);
        let title = info["title"]
            .as_str()
            .map(|v| short(v, 80))
            .unwrap_or_else(|| text(language, "untitled"));
        let members = count.map(|n| n.to_string()).unwrap_or_else(|| "—".into());
        // 群組標籤: the viewer's own tags for this group (groups only).
        let tags = if channel || destination < 0 {
            String::new()
        } else {
            let names =
                super::groupcmds::chat_tags(&self.db, &self.tenant, destination, chat).await?;
            format!(
                "\n🏷 {}: {}",
                text(language, "tags"),
                if names.is_empty() {
                    text(language, "not_set")
                } else {
                    escape_html(&names.join("、"))
                }
            )
        };
        Ok(menu(
            destination,
            format!(
                "{} <b>{}</b>\n\n{}: {}\n{}: {}\n{}: {}{tags}",
                super::emoji::text("manage"),
                text(language, if channel { "channel" } else { "details" }),
                text(language, "group"),
                escape_html(&title),
                text(language, "members_count"),
                members,
                text(language, "status"),
                if bound == Some(1) {
                    format!("✅ {}", text(language, "active"))
                } else {
                    format!("❌ {}", text(language, "unbound"))
                }
            ),
            rows,
        ))
    }
    pub(super) async fn group_info_panel(
        &self,
        chat: i64,
        destination: i64,
        language: &str,
    ) -> Result<Effect> {
        // Three independent lookups in one round trip's time.
        let (info, members, admins) = tokio::join!(
            self.api.call("getChat", json!({"chat_id":chat})),
            self.api.call("getChatMemberCount", json!({"chat_id":chat})),
            self.api
                .call("getChatAdministrators", json!({"chat_id":chat}))
        );
        let info = info?;
        let members = members.ok().and_then(|v| v.as_i64());
        let admins = admins.ok().and_then(|v| v.as_array().map(|a| a.len()));
        let unknown = || text(language, "unknown");
        let name = info["title"].as_str().unwrap_or("");
        Ok(menu(
            destination,
            format!(
                "👥 <b>{}</b>\n<b>{}</b>\n{}：<code>{chat}</code>\n{}：{}\n{}：{}\n{}：{}\n\n{}\n{}",
                text(language, "information"),
                escape_html(&short(name, 80)),
                text(language, "group_id"),
                text(language, "members"),
                members.map(|n| n.to_string()).unwrap_or_else(unknown),
                text(language, "admins"),
                admins.map(|n| n.to_string()).unwrap_or_else(unknown),
                text(language, "public_username"),
                info["username"]
                    .as_str()
                    .map(|n| escape_html(&format!("@{n}")))
                    .unwrap_or_else(|| text(language, "unset")),
                text(language, "description"),
                escape_html(&short(info["description"].as_str().unwrap_or(""), 600))
            ),
            vec![vec![button(
                format!("« {}", text(language, "back")),
                format!("manage:{chat}"),
            )]],
        ))
    }
}
