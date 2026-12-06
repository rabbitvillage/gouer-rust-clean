use crate::{
    bot::{lang, ui},
    content::{
        delivery::{AfterSend, MAX_DELETE_DELAY},
        welcome,
    },
    db::Database,
    model::{Effect, Scope, User},
};
use anyhow::{Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use font8x8::UnicodeFonts;
use rand::{Rng, RngCore, SeedableRng, seq::SliceRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Any, Transaction};

/// 同一題錯 3 次換題、累計 9 次鎖定 (09-28 使用者逐項核對, 暫定): a typed
/// challenge's code changes after three wrong answers in a row and stops
/// counting after nine; the outcome still waits for the timeout.
pub const TRIES_PER_CODE: i64 = 3;
pub const MAX_WRONG: i64 = 9;
/// New pictures (🔄) a member may ask for in one challenge.
pub const MAX_REFRESH: i64 = 5;
/// Characters in a 驗證碼 picture, drawn from `CODE_CHARS` (no 0/O, 1/I).
pub const CAPTCHA_LENGTH: usize = 4;
const CODE_CHARS: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
/// Digits read out in a 語音 challenge (see `voice::digits`).
pub const VOICE_DIGITS: usize = 4;
/// Longest time limit (✏️ 自訂, 09-28 業主「验证时长添加一个自定义」).
pub const MAX_TIMEOUT: i64 = 86_400;
/// 智慧: while an answer is with the AI judge, the member's next ones wait
/// (`Typed::Busy`) this many seconds at most; a judgement ends within
/// seconds, and one lost for longer (a restart) holds nobody up.
pub const JUDGE_HOLD: i64 = 60;
/// 智慧: answers the AI judge gives no verdict on cost nothing this many
/// times in a challenge (審查 09-29, 暫定); past that such an answer counts
/// as a wrong one. A member's words can make a model reply without one, and
/// each judgement asks every review model: this keeps them from asking it
/// without end, and the nine-wrong lock from being worked around.
pub const MAX_UNJUDGED: i64 = 3;
/// Modes answered in the private chat whatever the group chose for 驗證位置
/// (09-29 業主訂正): 智慧 (an answer the AI judges) and WebApp (a page opened
/// from the private chat), by their stored keys (WebApp came with 步驟 9,
/// 智慧 with 步驟 13); every other mode can also be answered in the group.
pub const PRIVATE_ONLY: [&str; 2] = ["smart", "webapp"];

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Button,
    Math,
    /// 驗證碼 (09-28): four characters in a picture, typed in the private
    /// chat. It replaced 圖片 (pick the picture's code among four buttons),
    /// which is what it became again in the group (09-29): groups that chose
    /// "image" read as this.
    #[serde(alias = "image")]
    Captcha,
    /// 語音 (步驟 8): four digits read aloud in a voice message, in the
    /// reader's language (普通話 or English), typed in the private chat; in
    /// the group they are picked among four buttons (09-29 業主訂正).
    Voice,
    /// WebApp (步驟 9): a Mini App page opened from the private chat, where
    /// the member holds a button; only data Telegram signed passes it
    /// (`webapp::check_init_data`). Stored as "webapp", not snake case's
    /// "web_app" (`PRIVATE_ONLY`). Without the deployment's public page the
    /// member gets a sum instead (`plan`).
    #[serde(rename = "webapp")]
    WebApp,
    /// 智慧 (步驟 13): a common-knowledge question from the bank (`smart`),
    /// answered in the member's own words in the private chat; what is not
    /// one of its standard answers the owners' AI judges. Without their AI
    /// service the member gets a sum instead (`plan`).
    Smart,
}
impl Mode {
    /// Answered in the private chat whatever the group chose for 驗證位置.
    pub fn private_only(self) -> bool {
        PRIVATE_ONLY.contains(&self.key())
    }
    /// Answered by typing in the private chat; in the group a code is
    /// picked among four buttons instead (see `choices`; 智慧 is never asked
    /// there).
    pub fn typed(self) -> bool {
        matches!(self, Mode::Captcha | Mode::Voice | Mode::Smart)
    }
    pub fn key(self) -> &'static str {
        match self {
            Mode::Button => "button",
            Mode::Math => "math",
            Mode::Captcha => "captcha",
            Mode::Voice => "voice",
            Mode::WebApp => "webapp",
            Mode::Smart => "smart",
        }
    }
    /// A new code to type or pick: four characters to read in a picture, or
    /// four digits to hear.
    fn code(self) -> String {
        match self {
            Mode::Voice => spoken_code(),
            _ => code(),
        }
    }
    /// A typed answer as compared with the code: a 驗證碼's characters
    /// (`normalize`), or the digits heard (`spoken`).
    fn compared(self, text: &str) -> String {
        match self {
            Mode::Voice => spoken(text),
            _ => normalize(text),
        }
    }
    /// Shaped like an answer to this mode: four characters that could be a
    /// 驗證碼, or four digits and nothing else but spaces (a sentence with
    /// digits in it, 「我2024年加入」, is not one); for 智慧, any short text
    /// without a link or an @.
    fn answer_like(self, text: &str) -> bool {
        match self {
            Mode::Smart => !text.trim().is_empty() && !super::smart::suspicious(text),
            Mode::Voice => {
                let typed: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                typed.chars().count() == VOICE_DIGITS && spoken(&typed).len() == VOICE_DIGITS
            }
            _ => code_like(&normalize(text)),
        }
    }
    /// The mode stored as `key` ("image" reads as 驗證碼); `None` for one
    /// this build does not have.
    pub fn from_key(key: &str) -> Option<Mode> {
        serde_json::from_value(json!(key)).ok()
    }
}
/// 驗證位置 (業主 09-28「入群验证可以改成私信验证吗」, 09-29 訂正「要有开关可以
/// 选私聊还是群内」): where a member who joined answers. A join request is
/// always answered in the private chat.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// A short notice in the group links to the private chat, where the
    /// question is: a new group's default.
    #[default]
    Private,
    /// The question and its buttons in the group, as before 09-28 (a 驗證碼
    /// picked among four buttons): where groups that stored their settings
    /// before 驗證位置 existed stay (09-29 業主訂正「舊群維持群內」).
    Group,
}
/// 入群申請不滿足條件時 (09-30: 入群審核 merged in, the 业主「把入群审核的几个
/// 介入入群验证里吧，把入群审核框去掉」): what becomes of a join request that
/// meets no automatic-pass condition.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum RequestFallback {
    /// Answered as any member's verification, in the private chat.
    #[default]
    Challenge,
    /// Left in the request list for the administrators (入群審核's default).
    Keep,
    /// Declined.
    Decline,
}
impl Place {
    /// A stored value without 驗證位置 was saved before it existed, when every
    /// group answered in the group: it stays there (see `upgrade`).
    fn before_choice() -> Place {
        Place::Group
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub mode: Mode,
    /// A new group's is 私聊 (`Settings::default`); one stored without it
    /// reads as 群內 (09-29 業主訂正「舊群維持群內、新群私聊」).
    #[serde(default = "Place::before_choice")]
    pub place: Place,
    pub timeout_seconds: i64,
    pub auto_pass: bool,
    pub auto_premium: bool,
    pub auto_four_char: bool,
    pub auto_phone_888: bool,
    pub auto_phone_888_four: bool,
    pub auto_nft_name: bool,
    pub auto_nft_gift: bool,
    pub timeout_ban: bool,
    pub block_blacklist: bool,
    /// See [`RequestFallback`]; one stored before it reads as the challenge,
    /// as before.
    pub request_fallback: RequestFallback,
    /// Whom an administrator unbanned or unmuted by hand is not challenged
    /// again (10-03 業主「手动放行的账号，不受群组验证影响」; default on).
    pub manual_release: bool,
    /// Whom an administrator adds to the group themselves is not challenged
    /// (10-03 業主「管理員親自邀請的人不列入入群審核」; default on). Off, only
    /// the bots and administrators they add are spared, as since 09-28.
    pub admin_added: bool,
    /// Whose request to join an administrator approved themselves is not
    /// challenged either (10-03 業主; default on): a challenge under way
    /// passes. Off, they are challenged as before (`/入群` lets them in).
    pub admin_approved: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: Mode::Button,
            place: Place::Private,
            timeout_seconds: 120,
            auto_pass: false,
            auto_premium: false,
            auto_four_char: false,
            auto_phone_888: false,
            auto_phone_888_four: false,
            auto_nft_name: false,
            auto_nft_gift: false,
            timeout_ban: false,
            block_blacklist: false,
            request_fallback: RequestFallback::Challenge,
            manual_release: true,
            admin_added: true,
            admin_approved: true,
        }
    }
}
impl Settings {
    pub fn needs_identity(&self) -> bool {
        self.enabled
            && self.auto_pass
            && (self.auto_phone_888
                || self.auto_phone_888_four
                || self.auto_nft_name
                || self.auto_four_char
                || self.auto_nft_gift)
    }
    pub fn validate(&self) -> Result<()> {
        if !(30..=MAX_TIMEOUT).contains(&self.timeout_seconds) {
            bail!("驗證時限需介於 30 秒至 24 小時。");
        }
        Ok(())
    }
}
/// Stored settings as read today: 圖片 became 驗證碼 (09-28), and a group
/// that stored its settings before 驗證位置 existed keeps answering in the
/// group (09-29 業主訂正「舊群維持群內」), as `Settings` reads it. An empty
/// value is where a group's first edit starts (`Database::edit_settings`):
/// a new group's, answered in private.
pub fn upgrade(stored: &mut Value) {
    if stored["mode"] == "image" {
        stored["mode"] = json!("captcha");
    }
    if let Some(fields) = stored.as_object_mut()
        && !fields.is_empty()
        && !fields.contains_key("place")
    {
        fields.insert("place".into(), json!("group"));
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Challenge {
    pub nonce: String,
    pub user: i64,
    /// Where the question is: the group, or the member's private chat (a
    /// positive id; 09-28 私聊作答).
    pub destination: i64,
    pub join_request: bool,
    pub correct: usize,
    pub expires: i64,
    pub original_permissions: Value,
    pub timeout_ban: bool,
    #[serde(default)]
    pub visit: String,
    /// The fields below came with 私聊作答 (09-28); challenges stored before
    /// read as buttons, sums or pictures answered in the group.
    #[serde(default)]
    pub mode: Mode,
    /// A sum's question (「37 + 5」) and the answers offered, kept for the
    /// private chat, which shows them later; a 驗證碼 in the group offers
    /// its code among three others.
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    /// The code to type (驗證碼), or to pick in the group.
    #[serde(default)]
    pub answer: String,
    /// Wrong answers to the current code in a row, and in all.
    #[serde(default)]
    pub attempts: i64,
    #[serde(default)]
    pub wrong_total: i64,
    #[serde(default)]
    pub refreshes: i64,
    /// When the private chat first showed the question (0: not yet).
    #[serde(default)]
    pub shown_at: i64,
    /// When it last showed it: the link followed again, a new picture or
    /// code. A typed answer that is no one's code counts against the
    /// challenge shown last.
    #[serde(default)]
    pub last_shown: i64,
    /// What the code's picture (a 驗證碼) or recording (語音: its pauses) is
    /// made with, drawn anew with each code: the same code always looks and
    /// sounds the same, so following the link again shows no fresh variant
    /// to set against the others.
    #[serde(default)]
    pub picture: u64,
    /// 智慧 (步驟 13): when the answer now with the AI judge was sent (0:
    /// none), and how many answers have gone to it, which names each one's
    /// job: a verdict on an earlier answer, or on a question since changed,
    /// changes nothing.
    #[serde(default)]
    pub judging: i64,
    #[serde(default)]
    pub judged: i64,
    /// 智慧: answers the judge gave no verdict on that cost nothing, up to
    /// `MAX_UNJUDGED` (審查 09-29).
    #[serde(default)]
    pub unjudged: i64,
}
impl Challenge {
    fn private(&self) -> bool {
        self.destination > 0
    }
    /// Answered by typing: a typed mode's question in the private chat (in
    /// the group its buttons answer it).
    fn typed(&self) -> bool {
        self.mode.typed() && self.private()
    }
    fn locked(&self) -> bool {
        self.wrong_total >= MAX_WRONG
    }
    fn shown_last(&self) -> i64 {
        self.last_shown.max(self.shown_at)
    }
    /// Whether `text` answers it: its code as the mode compares it, or (智慧)
    /// one of its question's standard answers, without the AI.
    fn matches(&self, text: &str) -> bool {
        match self.mode {
            Mode::Smart => super::smart::local_match(&self.question, text),
            mode => mode.compared(text) == self.answer,
        }
    }
    /// 智慧: an answer is with the AI judge, and the next ones wait.
    fn judging_at(&self, at: i64) -> bool {
        self.judging > 0 && at < self.judging + JUDGE_HOLD
    }
    /// A new code in place of the current one (never the same one again),
    /// with its own picture or recording, or (智慧) another question, shown
    /// at `at`; an answer still with the AI judge no longer counts.
    fn renew(&mut self, at: i64) {
        if self.mode == Mode::Smart {
            self.question = super::smart::pick_other(&self.question).id.clone();
        } else {
            self.answer = loop {
                let code = self.mode.code();
                if code != self.answer {
                    break code;
                }
            };
        }
        self.picture = rand::rngs::OsRng.next_u64();
        self.attempts = 0;
        self.judging = 0;
        self.last_shown = at;
    }
    /// One more wrong answer: locked at `MAX_WRONG`, a new code or question
    /// after `TRIES_PER_CODE` in a row.
    fn wrong(&mut self, at: i64) -> Typed {
        self.attempts += 1;
        self.wrong_total += 1;
        if self.locked() {
            Typed::Locked { now: true }
        } else if self.attempts >= TRIES_PER_CODE {
            self.renew(at);
            Typed::Rotated(Box::new(self.clone()))
        } else {
            Typed::Wrong
        }
    }
}
/// What a challenge needs from the engine: the bot's @name for the link to
/// the private chat, the group's title, and the languages of the group's
/// notice and of the member's private chat (empty: the deployment's).
#[derive(Clone, Debug, Default)]
pub struct StartInfo {
    pub username: String,
    /// The member's private chat is outside the deployment's scope
    /// (GOUER_ACCESS=restricted without them listed): nothing reaches it.
    pub out_of_scope: bool,
    pub title: String,
    pub group_language: String,
    pub member_language: String,
    /// The deployment's WebApp page can be opened (`webapp::available`).
    pub webapp: bool,
    /// The owners' AI service is ready (`ai::Service::ready`), so a 智慧
    /// answer can be judged.
    pub smart: bool,
}
/// How a challenge is answered once what the deployment can do is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub mode: Mode,
    /// In the member's private chat (a request's always is).
    pub private: bool,
    /// Why the group's choice could not be followed.
    pub fallback: Option<&'static str>,
}
/// A request is answered in its private chat; a member who joined, where
/// the group chose (any mode can be answered in the group but those of
/// `PRIVATE_ONLY`, 09-29). Without the bot's @name there is no link to the
/// private chat, and one outside the deployment's scope gets nothing: they
/// answer in the group, in the group's mode (a 驗證碼 picked among four
/// buttons), and a private-only mode becomes a sum. WebApp without the
/// deployment's page, and 智慧 without the owners' AI service, are a sum too
/// (09-28 使用者「用不了時自動改用數學題」), answered in private all the same,
/// as the group's page says (審查 09-29: a group from before 驗證位置 still
/// has 群内 stored under it).
pub fn plan(settings: &Settings, join_request: bool, info: &StartInfo) -> Plan {
    let (mode, fallback) = match settings.mode {
        Mode::WebApp if !info.webapp => (Mode::Math, Some("webapp_unavailable")),
        Mode::Smart if !info.smart => (Mode::Math, Some("ai_unavailable")),
        mode => (mode, None),
    };
    if join_request {
        return Plan {
            mode,
            private: true,
            fallback,
        };
    }
    if settings.place == Place::Group && !settings.mode.private_only() {
        return Plan {
            mode,
            private: false,
            fallback,
        };
    }
    let unreachable = if info.username.is_empty() {
        Some("no_username")
    } else if info.out_of_scope {
        Some("private_out_of_scope")
    } else {
        None
    };
    if unreachable.is_some() {
        return Plan {
            mode: if mode.private_only() {
                Mode::Math
            } else {
                mode
            },
            private: false,
            fallback: fallback.or(unreachable),
        };
    }
    Plan {
        mode,
        private: true,
        fallback,
    }
}
/// What names a challenge in a link: `v_<chat>_<nonce>` (`/start`, and a
/// WebApp Direct Link's start parameter).
pub fn link_payload(chat: i64, nonce: &str) -> String {
    format!("v_{chat}_{nonce}")
}
/// A link's `<chat>_<nonce>` (after `v_`): a group and a nonce shaped like
/// one, or `None`.
pub fn link_target(payload: &str) -> Option<(i64, &str)> {
    let (chat, nonce) = payload.rsplit_once('_')?;
    let chat = chat.parse::<i64>().ok().filter(|chat| *chat < 0)?;
    ((1..=32).contains(&nonce.len()) && nonce.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some((chat, nonce))
}
/// The link in the group's notice: it opens the private chat on `/start v_…`.
pub fn start_link(username: &str, chat: i64, nonce: &str) -> String {
    format!(
        "https://t.me/{username}?start={}",
        link_payload(chat, nonce)
    )
}
/// 「2 分钟」「1 分钟 30 秒」「24 小时」: a time in the reader's language.
pub fn span(language: &str, seconds: i64) -> String {
    let seconds = seconds.max(0);
    let parts: Vec<String> = [
        (seconds / 3600, "verify.hours"),
        (seconds % 3600 / 60, "verify.minutes"),
        (seconds % 60, "verify.seconds"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, key)| ui::text(language, key).replace("{n}", &n.to_string()))
    .collect();
    if parts.is_empty() {
        return ui::text(language, "verify.seconds").replace("{n}", "0");
    }
    parts.join(" ")
}
fn code() -> String {
    let mut rng = rand::rngs::OsRng;
    (0..CAPTCHA_LENGTH)
        .map(|_| CODE_CHARS[rng.gen_range(0..CODE_CHARS.len())] as char)
        .collect()
}
/// Four digits to read out (a leading 0 included).
fn spoken_code() -> String {
    let mut rng = rand::rngs::OsRng;
    (0..VOICE_DIGITS)
        .map(|_| char::from(b'0' + rng.gen_range(0..10u8)))
        .collect()
}
/// Four answers to pick from in random order, `answer` and three different
/// ones `draw` makes, with where `answer` is: how a typed mode is asked in
/// the group (09-29: 驗證碼 the old 圖片 way, 語音 its digits).
fn choices(answer: &str, mut draw: impl FnMut() -> String) -> (Vec<String>, usize) {
    let mut options = vec![answer.to_owned()];
    while options.len() < 4 {
        let other = draw();
        if !options.contains(&other) {
            options.push(other);
        }
    }
    options.shuffle(&mut rand::rngs::OsRng);
    let correct = options.iter().position(|o| o == answer).unwrap_or(0);
    (options, correct)
}
/// A fresh question: (question, options, correct option, code). A code in
/// the group (`in_group`) is picked among `choices`; in private it is typed.
fn new_question(mode: Mode, in_group: bool) -> (String, Vec<String>, usize, String) {
    let mut rng = rand::rngs::OsRng;
    match mode {
        // WebApp's page asks nothing: holding its button is the answer.
        Mode::Button | Mode::WebApp => (String::new(), vec![], 0, String::new()),
        // 智慧: the question's id; its answers are in the bank.
        Mode::Smart => (super::smart::pick().id.clone(), vec![], 0, String::new()),
        Mode::Math => {
            let a = rng.gen_range(12..80);
            let b = rng.gen_range(3..20);
            let answer = a + b;
            let mut values = [answer, answer + 1, answer - 2, answer + 7];
            values.shuffle(&mut rng);
            let correct = values.iter().position(|v| *v == answer).unwrap_or(0);
            (
                format!("{a} + {b}"),
                values.iter().map(i32::to_string).collect(),
                correct,
                String::new(),
            )
        }
        Mode::Captcha | Mode::Voice => {
            let answer = mode.code();
            let (options, correct) = if in_group {
                choices(&answer, || mode.code())
            } else {
                (vec![], 0)
            };
            (String::new(), options, correct, answer)
        }
    }
}
/// A typed code as compared: no spaces, full-width forms folded, upper case.
fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            c => c,
        })
        .collect::<String>()
        .to_uppercase()
}
/// The digits in a typed answer to a 語音 challenge, and nothing else:
/// full-width digits and 零〇一二三四五六七八九 count as digits.
fn spoken(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '0'..='9' => Some(c),
            '０'..='９' => char::from_u32(c as u32 - 0xFEE0),
            _ => "零一二三四五六七八九"
                .chars()
                .position(|d| d == c)
                .or((c == '〇').then_some(0))
                .and_then(|d| char::from_digit(d as u32, 10)),
        })
        .collect()
}
/// The answer buttons of a button or sum question.
fn answer_buttons(chat: i64, c: &Challenge, language: &str) -> Value {
    let labels = if c.options.is_empty() {
        vec![ui::text(language, "verify.button_human")]
    } else {
        c.options.clone()
    };
    let row: Vec<Value> = labels
        .iter()
        .enumerate()
        .map(|(i, text)| {
            json!({"text":text,"callback_data":format!("v:{chat}:{}:{}:{i}", c.user, c.nonce)})
        })
        .collect();
    json!({"inline_keyboard":[row]})
}
/// A 語音 challenge's voice message: its digits read out in `language`, the
/// same recording each time it is shown (the challenge's `picture` seed).
fn voice_message(c: &Challenge, language: &str, caption: String, markup: Value) -> Result<Effect> {
    let (ogg, duration) = super::voice::digits(&c.answer, language, c.picture)?;
    Ok(Effect::new(
        "sendVoice",
        json!({"chat_id":c.destination,"caption":caption,"duration":duration,"reply_markup":markup,
            "_upload":{"field":"voice","filename":"verify.ogg","base64":STANDARD.encode(ogg)}}),
    ))
}
/// A challenge's voice message the platform refused (400: a member whose
/// privacy settings take voice messages from no one, Telegram Premium's
/// VOICE_MESSAGES_FORBIDDEN), as the same recording in a file, which that
/// setting does not hold back: the same words, buttons, guard and after-send
/// hooks, the type left as sent so it does not turn back into a voice.
/// `None` for any other job body (a file refused in turn among them).
pub fn voice_as_file(job: &Value) -> Option<Value> {
    let body = &job["body"];
    if job["method"] != "sendVoice"
        || body.get("_verification").is_none()
        || body["_upload"]["field"] != "voice"
    {
        return None;
    }
    let mut file = job.clone();
    file["method"] = json!("sendDocument");
    file["body"]["_upload"]["field"] = json!("document");
    file["body"]["disable_content_type_detection"] = json!(true);
    file["body"].as_object_mut()?.remove("duration");
    Some(file)
}
/// The question in the group (驗證位置「群內」), as before 09-28: a 驗證碼 is
/// its picture with four codes to pick from (09-29, the old 圖片), a 語音 its
/// recording (in the group's language) with four sets of digits.
fn group_question(chat: i64, c: &Challenge, language: &str) -> Result<Effect> {
    let buttons = answer_buttons(chat, c, language);
    Ok(match c.mode {
        Mode::Voice => voice_message(
            c,
            language,
            ui::text(language, "verify.prompt.voice"),
            buttons,
        )?,
        Mode::Captcha => Effect::new(
            "sendPhoto",
            json!({"chat_id":c.destination,"caption":ui::text(language, "verify.prompt.captcha"),
                "reply_markup":buttons,
                "_upload":{"field":"photo","filename":"captcha.png","base64":STANDARD.encode(captcha(&c.answer, c.picture)?)}}),
        ),
        Mode::Math => Effect::new(
            "sendMessage",
            json!({"chat_id":c.destination,
                "text":ui::text(language, "verify.prompt.math").replace("{question}", &c.question),
                "reply_markup":buttons}),
        ),
        Mode::Button => Effect::new(
            "sendMessage",
            json!({"chat_id":c.destination,"text":ui::text(language, "verify.prompt.button"),
                "reply_markup":buttons}),
        ),
        // `plan` never puts one in the group.
        Mode::WebApp => bail!("a WebApp challenge is not asked in the group"),
        Mode::Smart => bail!("a smart challenge is not asked in the group"),
    })
}
/// The group's short notice: the member is to answer in the private chat;
/// WebApp with a Mini App short name opens its page from here at once.
fn gate(chat: i64, user: &User, c: &Challenge, info: &StartInfo, timeout: i64) -> Effect {
    let language = &info.group_language;
    let direct = super::webapp::served()
        .filter(|_| c.mode == Mode::WebApp)
        .and_then(|site| site.direct_link(&info.username, chat, &c.nonce));
    let text = ui::text(
        language,
        if direct.is_some() {
            "verify.gate_direct"
        } else {
            "verify.gate"
        },
    )
    .replace("{time}", &span(language, timeout))
    .replace("{user}", &super::warnings::mention(user));
    let link = direct.unwrap_or_else(|| start_link(&info.username, chat, &c.nonce));
    Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":text,"parse_mode":"HTML",
            "reply_markup":{"inline_keyboard":[[{"text":ui::text(language, "verify.open"),
            "url":link}]]}}),
    )
}
/// The question in the member's private chat, in their language (a 語音's
/// digits read in it too): a newer one replaces it (the `verify-dm` slot)
/// and it goes when time is up.
pub fn private_content(
    chat: i64,
    c: &Challenge,
    title: &str,
    language: &str,
    at: i64,
) -> Result<Effect> {
    let left = (c.expires - at).clamp(1, MAX_DELETE_DELAY);
    let title = if title.is_empty() {
        ui::text(language, "untitled")
    } else {
        title.to_owned()
    };
    let fill = |key: &str| {
        ui::text(language, key)
            .replace("{time}", &span(language, left))
            .replace("{group}", &title)
    };
    let refresh = |key: &str| {
        json!({"inline_keyboard":[[{"text":ui::text(language, key),
            "callback_data":format!("vr:{chat}:{}", c.nonce)}]]})
    };
    let mut effect = match c.mode {
        Mode::Captcha => Effect::new(
            "sendPhoto",
            json!({"chat_id":c.destination,
                "caption":fill("verify.captcha").replace("{n}", &CAPTCHA_LENGTH.to_string()),
                "reply_markup":refresh("verify.refresh_captcha"),
                "_upload":{"field":"photo","filename":"captcha.png","base64":STANDARD.encode(captcha(&c.answer, c.picture)?)}}),
        ),
        Mode::Voice => voice_message(
            c,
            language,
            fill("verify.voice").replace("{n}", &VOICE_DIGITS.to_string()),
            refresh("verify.refresh_voice"),
        )?,
        Mode::Math => Effect::new(
            "sendMessage",
            json!({"chat_id":c.destination,"text":fill("verify.math").replace("{question}", &c.question),
                "reply_markup":answer_buttons(chat, c, language)}),
        ),
        Mode::Button => Effect::new(
            "sendMessage",
            json!({"chat_id":c.destination,"text":fill("verify.button"),
                "reply_markup":answer_buttons(chat, c, language)}),
        ),
        // The page in the member's language; a Mini App button works only
        // in a private chat, which this is. Should the deployment have lost
        // its page since (its address taken away, or its port not taken
        // after a restart), the member is told and the timeout decides.
        Mode::WebApp => match super::webapp::served() {
            Some(site) => Effect::new(
                "sendMessage",
                json!({"chat_id":c.destination,"text":fill("verify.webapp"),
                    "reply_markup":{"inline_keyboard":[[{"text":ui::text(language, "verify.webapp_button"),
                    "web_app":{"url":site.page_url(chat, &c.nonce, language)}}]]}}),
            ),
            None => Effect::message(c.destination, fill("verify.webapp_unavailable")),
        },
        // The question in the member's language; they reply in their words.
        Mode::Smart => Effect::new(
            "sendMessage",
            json!({"chat_id":c.destination,
                "text":fill("verify.smart").replace("{question}", super::smart::question(&c.question).text(language)),
                "reply_markup":refresh("verify.refresh_smart")}),
        ),
    };
    effect.body["_verification"] =
        json!({"chat":chat,"user":c.user,"nonce":c.nonce,"state":"pending"});
    AfterSend {
        delete_after: left,
        replace_slot: format!("verify-dm:{chat}:{}", c.nonce),
        ..Default::default()
    }
    .attach(&mut effect)?;
    Ok(effect)
}
pub async fn visit_decision(
    db: &Database,
    scope: &Scope,
    user: i64,
    visit: &str,
) -> Result<Option<bool>> {
    let saved: Option<i64> = sqlx::query_scalar(&db.sql("SELECT permitted FROM verification_decisions WHERE tenant=? AND chat_id=? AND user_id=? AND visit=?"))
        .bind(&scope.tenant).bind(scope.chat).bind(user).bind(visit).fetch_optional(&db.pool).await?;
    Ok(saved.map(|v| v == 1))
}
pub async fn has_challenge(db: &Database, scope: &Scope, user: i64, visit: &str) -> Result<bool> {
    let body: Option<String> = sqlx::query_scalar(&db.sql("SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=? AND state IN ('pending','passed','released','expired')"))
        .bind(&scope.tenant).bind(scope.chat).bind(user).fetch_optional(&db.pool).await?;
    Ok(body
        .map(|body| serde_json::from_str::<Challenge>(&body).map(|c| c.visit == visit))
        .transpose()?
        .unwrap_or(false))
}
/// One decision per visit. Duplicate join events cannot flip after a service recovers/fails.
pub async fn save_visit_decision(
    db: &Database,
    scope: &Scope,
    user: i64,
    visit: &str,
    permitted: bool,
    source: &str,
    at: i64,
) -> Result<bool> {
    sqlx::query(&db.sql("INSERT OR IGNORE INTO verification_decisions (tenant,chat_id,user_id,visit,permitted,source,decided_at) VALUES (?,?,?,?,?,?,?)"))
        .bind(&scope.tenant).bind(scope.chat).bind(user).bind(visit).bind(i64::from(permitted)).bind(source).bind(at).execute(&db.pool).await?;
    visit_decision(db, scope, user, visit)
        .await?
        .ok_or_else(|| anyhow::anyhow!("missing verification decision"))
}
/// 手動解除 (10-03): an administrator lifted `user`'s ban or mute by hand.
/// Kept per group for good; `released` reads it when they arrive.
pub async fn release(db: &Database, scope: &Scope, user: i64, by: i64, at: i64) -> Result<()> {
    sqlx::query(&db.sql("INSERT OR IGNORE INTO verification_releases (tenant,chat_id,user_id,released_by,released_at) VALUES (?,?,?,?,?)"))
        .bind(&scope.tenant).bind(scope.chat).bind(user).bind(by).bind(at).execute(&db.pool).await?;
    Ok(())
}
/// Whether an administrator released `user` by hand in this group.
pub async fn released(db: &Database, scope: &Scope, user: i64) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar(&db.sql(
        "SELECT released_at FROM verification_releases WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    Ok(found.is_some())
}
/// The challenge `user` is still answering passes, an administrator having
/// released them by hand meanwhile: otherwise its timeout would remove them.
/// `false` when none is waiting.
pub async fn release_pending(db: &Database, scope: &Scope, user: i64, at: i64) -> Result<bool> {
    Ok(pass_pending(db, scope, user, "manual_release", at)
        .await?
        .is_some())
}
/// The challenge `user` is still answering passes by hand (`source`: an
/// administrator lifting their mute, `manual_release`, or `/入群`,
/// `join_command`), as an answer would pass it: a member's mute is lifted,
/// a join request's is approved. The challenge, or `None` when none waits.
pub async fn pass_pending(
    db: &Database,
    scope: &Scope,
    user: i64,
    source: &str,
    at: i64,
) -> Result<Option<Challenge>> {
    let (language, _) = db.preferences(&scope.tenant, user).await?;
    let mut tx = db.pool.begin().await?;
    let Some((challenge, state)) = locked_row(db, &mut tx, scope, user).await? else {
        return Ok(None);
    };
    if state != "pending" || !visit_open(db, &mut tx, scope, user, &challenge).await? {
        return Ok(None);
    }
    pass_tx(db, &mut tx, scope, user, &challenge, &language, at).await?;
    db.audit_tx(
        &mut tx,
        scope,
        user,
        "verification_passed",
        &json!({"mode":challenge.mode.key(),"source":source}),
    )
    .await?;
    tx.commit().await?;
    Ok(Some(challenge))
}
/// 入群放行 (`/入群`, 10-03): this visit of `user` passes without a
/// challenge whatever was decided when it began (a join request left to the
/// administrators was decided as not passing, and its arrival would be
/// challenged by that decision).
pub async fn permit_visit(
    db: &Database,
    scope: &Scope,
    user: i64,
    visit: &str,
    source: &str,
    at: i64,
) -> Result<()> {
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO verification_decisions (tenant,chat_id,user_id,visit,permitted,source,decided_at) VALUES (?,?,?,?,1,?,?)"))
        .bind(&scope.tenant).bind(scope.chat).bind(user).bind(visit).bind(source).bind(at).execute(&mut *tx).await?;
    sqlx::query(&db.sql("UPDATE verification_decisions SET permitted=1,source=?,decided_at=? WHERE tenant=? AND chat_id=? AND user_id=? AND visit=? AND permitted=0"))
        .bind(source).bind(at).bind(&scope.tenant).bind(scope.chat).bind(user).bind(visit).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
pub fn auto_pass(user: &User, settings: &Settings, info: Option<&Value>) -> bool {
    if !settings.auto_pass {
        return false;
    }
    fn short(s: &str) -> bool {
        s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphanumeric())
    }
    if (settings.auto_premium && user.is_premium)
        || (settings.auto_four_char && short(&user.username))
    {
        return true;
    }
    let Some(info) = info else { return false };
    let phone: String = info["phone"]
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if phone.starts_with("888")
        && phone.bytes().all(|b| b.is_ascii_digit())
        && ((settings.auto_phone_888 && matches!(phone.len(), 7 | 11))
            || (settings.auto_phone_888_four && phone.len() == 7))
    {
        return true;
    }
    let names = info["usernames"].as_array();
    if settings.auto_nft_name && names.is_some_and(|n| !n.is_empty()) {
        return true;
    }
    if settings.auto_four_char
        && names.is_some_and(|n| n.iter().any(|v| v.as_str().is_some_and(short)))
    {
        return true;
    }
    settings.auto_nft_gift
        && info["gifts"].as_array().is_some_and(|v| {
            v.iter().any(|v| {
                v.as_str()
                    .is_some_and(|v| v.to_lowercase().contains("pepe"))
            })
        })
}
/// `start_with` for a caller that knows no more than the settings: no link to
/// the private chat, so a member who joined answers in the group.
#[allow(clippy::too_many_arguments)]
pub async fn start(
    db: &Database,
    scope: &Scope,
    user: &User,
    destination: i64,
    join_request: bool,
    settings: &Settings,
    permissions: Value,
    at: i64,
) -> Result<Vec<Effect>> {
    start_with(
        db,
        scope,
        user,
        destination,
        join_request,
        settings,
        permissions,
        at,
        &StartInfo::default(),
    )
    .await
}
/// Challenge a newcomer (`destination`: the group, or a request's private
/// chat). A member who joined is muted first; the question then goes to the
/// group (驗證位置「群內」: groups from before 09-28 stay there) or to their
/// private chat (a new group's default) behind a short group notice with a
/// link; a request's question goes straight to its private chat.
#[allow(clippy::too_many_arguments)]
pub async fn start_with(
    db: &Database,
    scope: &Scope,
    user: &User,
    destination: i64,
    join_request: bool,
    settings: &Settings,
    permissions: Value,
    at: i64,
    info: &StartInfo,
) -> Result<Vec<Effect>> {
    begin(
        db,
        scope,
        user,
        destination,
        join_request,
        settings,
        permissions,
        at,
        info,
        None,
    )
    .await?;
    Ok(vec![])
}
/// A challenge started by the flood queue (防洪排隊 10-01), when the member's
/// turn comes: as `start_with`, but with no notice of its own in the group
/// (the queue's notice names the members instead). The question goes out
/// now to a request's private chat, to a member's private chat when
/// `ask_now` (they opened the bot), or to the group (群內作答); a member
/// waiting for the queue's notice gets `grace` more time, which the notice
/// takes back when it arrives (`restart_timer_tx`), as the question does.
/// The challenge's nonce; `None` when one of this visit exists already.
#[allow(clippy::too_many_arguments)]
pub async fn start_queued(
    db: &Database,
    scope: &Scope,
    user: &User,
    destination: i64,
    join_request: bool,
    settings: &Settings,
    permissions: Value,
    at: i64,
    info: &StartInfo,
    ask_now: bool,
    grace: i64,
) -> Result<Option<String>> {
    begin(
        db,
        scope,
        user,
        destination,
        join_request,
        settings,
        permissions,
        at,
        info,
        Some(Queued { ask_now, grace }),
    )
    .await
}
/// Put the member's name in front of a group question, as a mention: first
/// the flood queue's alone (防洪排隊), every group question since 10-04 (the
/// 業主: 剛進群的人分不清哪一則是自己的入群驗證).
fn name_in_question(question: &mut Effect, user: &User) {
    let key = if question.body.get("caption").is_some() {
        "caption"
    } else {
        "text"
    };
    let text = question.body[key].as_str().unwrap_or_default().to_owned();
    question.body[key] = json!(format!(
        "{} {}",
        super::warnings::mention(user),
        crate::bot::lang::escape_html(&text)
    ));
    question.body["parse_mode"] = json!("HTML");
}
/// How the flood queue starts a challenge (`start_queued`).
struct Queued {
    ask_now: bool,
    grace: i64,
}
/// Whether members who join answer in the group (群內作答) rather than in
/// private, as `plan` decides for a member with a reachable private chat.
pub fn answers_in_group(settings: &Settings) -> bool {
    settings.place == Place::Group && !settings.mode.private_only()
}
#[allow(clippy::too_many_arguments)]
async fn begin(
    db: &Database,
    scope: &Scope,
    user: &User,
    destination: i64,
    join_request: bool,
    settings: &Settings,
    permissions: Value,
    at: i64,
    info: &StartInfo,
    queued: Option<Queued>,
) -> Result<Option<String>> {
    settings.validate()?;
    let plan = plan(settings, join_request, info);
    let visit: Option<String> = sqlx::query_scalar(&db.sql(
        "SELECT cycle FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=? AND present=1",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user.id)
    .fetch_optional(&db.pool)
    .await?;
    let visit = visit.unwrap_or_default();
    let nonce = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
    let (question, options, correct, answer) = new_question(plan.mode, !plan.private);
    // The queue's member asked in private right away, and one waiting for
    // the queue's notice (who gets its grace until the notice arrives).
    let asked_now = queued
        .as_ref()
        .is_some_and(|q| q.ask_now && plan.private && !join_request);
    let grace = match &queued {
        Some(q) if plan.private && !join_request && !q.ask_now => q.grace.max(0),
        _ => 0,
    };
    let challenge = Challenge {
        nonce: nonce.clone(),
        user: user.id,
        // A member's private chat has their own id.
        destination: if plan.private && !join_request {
            user.id
        } else {
            destination
        },
        join_request,
        correct,
        expires: at + settings.timeout_seconds + grace,
        original_permissions: permissions,
        timeout_ban: settings.timeout_ban,
        visit: visit.clone(),
        mode: plan.mode,
        question,
        options,
        answer,
        attempts: 0,
        wrong_total: 0,
        refreshes: 0,
        // A request's question is in the private chat at once (and the
        // queue's, for a member who opened the bot).
        shown_at: if join_request || asked_now { at } else { 0 },
        last_shown: if join_request || asked_now { at } else { 0 },
        picture: if plan.mode.typed() {
            rand::rngs::OsRng.next_u64()
        } else {
            0
        },
        judging: 0,
        judged: 0,
        unjudged: 0,
    };
    let language = |chosen: &str| {
        if chosen.is_empty() {
            lang::default_language()
        } else {
            chosen.to_owned()
        }
    };
    let info = StartInfo {
        group_language: language(&info.group_language),
        member_language: language(&info.member_language),
        ..info.clone()
    };
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO verifications (tenant,chat_id,user_id,body,expires_at,state) VALUES (?,?,?,'{}',0,'idle')"))
        .bind(&scope.tenant).bind(scope.chat).bind(user.id).execute(&mut *tx).await?;
    sqlx::query(&db.sql(
        "UPDATE verifications SET expires_at=expires_at WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user.id)
    .execute(&mut *tx)
    .await?;
    let (body, state): (String, String) = sqlx::query_as(
        &db.sql("SELECT body,state FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;
    if let Ok(existing) = serde_json::from_str::<Challenge>(&body)
        && existing.visit == visit
        && matches!(
            state.as_str(),
            "pending" | "passed" | "released" | "expired"
        )
    {
        return Ok(None);
    }
    sqlx::query(&db.sql("UPDATE verifications SET body=?,expires_at=?,state='pending' WHERE tenant=? AND chat_id=? AND user_id=?"))
        .bind(serde_json::to_string(&challenge)?).bind(challenge.expires).bind(&scope.tenant).bind(scope.chat).bind(user.id).execute(&mut *tx).await?;
    db.enqueue_tx(
        &mut tx,
        &format!(
            "{}:verify:{}:{}:{}",
            scope.tenant, scope.chat, user.id, nonce
        ),
        &scope.tenant,
        scope.chat,
        "verify_timeout",
        &json!({"user":user.id,"nonce":nonce}),
        challenge.expires,
    )
    .await?;
    let mut effects = vec![];
    // The flood queue muted its members when they arrived.
    if !join_request && queued.is_none() {
        effects.push(Effect::new("restrictChatMember",json!({"chat_id":scope.chat,"user_id":user.id,"permissions":{"can_send_messages":false},"use_independent_chat_permissions":true})));
    }
    let prompt = if join_request || asked_now {
        Some(private_content(
            scope.chat,
            &challenge,
            &info.title,
            &info.member_language,
            at,
        )?)
    } else if queued.is_some() && plan.private {
        // The queue's notice names them (`floodgate::worker::notice`).
        None
    } else {
        let mut prompt = if plan.private {
            gate(
                scope.chat,
                user,
                &challenge,
                &info,
                settings.timeout_seconds,
            )
        } else {
            let mut question = group_question(scope.chat, &challenge, &info.group_language)?;
            // Each question names its member (10-04): two who join close
            // together each see which one is theirs, as the queue's do.
            name_in_question(&mut question, user);
            question
        };
        AfterSend {
            delete_after: settings.timeout_seconds,
            record_slot: format!("verify:{}:{nonce}", scope.chat),
            ..Default::default()
        }
        .attach(&mut prompt)?;
        Some(prompt)
    };
    if let Some(mut prompt) = prompt {
        // The queue's question: the member's time counts from its arrival.
        if queued.is_some() {
            prompt.body["_floodgate"] = json!({"chat":scope.chat,
                "timers":[[user.id, nonce, settings.timeout_seconds]],"class":"normal"});
        }
        effects.push(prompt);
    }
    for effect in &mut effects {
        effect.body["_verification"] =
            json!({"chat":scope.chat,"user":user.id,"nonce":nonce,"state":"pending"});
        if !visit.is_empty() {
            effect.body["_member_visit"] = json!({"chat":scope.chat,"user":user.id,"cycle":visit});
        }
    }
    db.enqueue_effects_tx(
        &mut tx,
        &format!(
            "{}:verify-start:{}:{}:{}",
            scope.tenant, scope.chat, user.id, nonce
        ),
        &scope.tenant,
        &effects,
        at,
    )
    .await?;
    tx.commit().await?;
    Ok(Some(nonce))
}
/// The flood queue's notice or question reached the member at `at`
/// (防洪排隊 10-01): their time counts from then, `timeout` seconds, for a
/// challenge still pending with this nonce. Its timeout job moves with it
/// (the earlier one finds the challenge not due and stops).
pub async fn restart_timer_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    user: i64,
    nonce: &str,
    timeout: i64,
    at: i64,
) -> Result<()> {
    let Some((mut c, state)) = locked_row(db, tx, scope, user).await? else {
        return Ok(());
    };
    let expires = at + timeout.clamp(30, MAX_TIMEOUT);
    if state != "pending" || c.nonce != nonce || c.expires == expires {
        return Ok(());
    }
    c.expires = expires;
    sqlx::query(&db.sql("UPDATE verifications SET body=?,expires_at=? WHERE tenant=? AND chat_id=? AND user_id=? AND state='pending'"))
        .bind(serde_json::to_string(&c)?)
        .bind(expires)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user)
        .execute(&mut **tx)
        .await?;
    db.enqueue_tx(
        tx,
        &format!(
            "{}:verify:{}:{}:{}:{expires}",
            scope.tenant, scope.chat, user, nonce
        ),
        &scope.tenant,
        scope.chat,
        "verify_timeout",
        &json!({"user":user,"nonce":nonce}),
        expires,
    )
    .await
}
/// Take the row lock and read the member's challenge.
async fn locked_row(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    user: i64,
) -> Result<Option<(Challenge, String)>> {
    sqlx::query(&db.sql(
        "UPDATE verifications SET expires_at=expires_at WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .execute(&mut **tx)
    .await?;
    let row: Option<(String, String)> = sqlx::query_as(
        &db.sql("SELECT body,state FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|(body, state)| Ok((serde_json::from_str(&body)?, state)))
        .transpose()
}
/// Whether the stay the challenge was made for goes on.
async fn visit_open(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    user: i64,
    c: &Challenge,
) -> Result<bool> {
    if c.visit.is_empty() {
        return Ok(true);
    }
    let valid: Option<i64> = sqlx::query_scalar(&db.sql(
        "SELECT present FROM member_visits WHERE tenant=? AND chat_id=? AND user_id=? AND cycle=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(&c.visit)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(valid == Some(1))
}
async fn save_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    user: i64,
    c: &Challenge,
) -> Result<()> {
    sqlx::query(
        &db.sql("UPDATE verifications SET body=? WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(serde_json::to_string(c)?)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
pub async fn answer(
    db: &Database,
    scope: &Scope,
    actor: i64,
    user: i64,
    nonce: &str,
    choice: usize,
    at: i64,
) -> Result<bool> {
    if actor != user {
        bail!("只有被驗證者能操作這個按鈕。");
    }
    let (language, _) = db.preferences(&scope.tenant, user).await?;
    let mut tx = db.pool.begin().await?;
    let Some((challenge, state)) = locked_row(db, &mut tx, scope, user).await? else {
        bail!("驗證不存在或已失效。")
    };
    if challenge.nonce != nonce || challenge.expires <= at || state != "pending" {
        bail!("驗證已完成或逾時。");
    }
    if !visit_open(db, &mut tx, scope, user, &challenge).await? {
        bail!("此入群驗證已失效。");
    }
    // A code or 智慧 answer typed in private has no buttons to press (in the
    // group, a code's four are pressed like any other), nor has WebApp's
    // page: a button's data made up for any of them passes nothing.
    if challenge.typed() || challenge.mode == Mode::WebApp || challenge.correct != choice {
        return Ok(false);
    }
    pass_tx(db, &mut tx, scope, user, &challenge, &language, at).await?;
    tx.commit().await?;
    Ok(true)
}
/// What `pass` came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Passing {
    /// Passed now: the release queued and the pass on record, together.
    Now,
    /// This very challenge passed already (its answer sent again, the reply
    /// to the first lost on the way): nothing more happens.
    Already,
    /// Anyone else's, another challenge, or one that ended otherwise or
    /// ran out of time.
    Not,
}
/// The member's own `mode` challenge `nonce` passed by other means than a
/// button or typing (WebApp's signed page, `source`): when it is still
/// waiting, in time and answered in private. The release and its record
/// (`verification_passed`) are stored together (審查 09-29), so an answer
/// cut short either did both or neither, and sent again it finds
/// `Passing::Already`.
#[allow(clippy::too_many_arguments)]
pub async fn pass(
    db: &Database,
    scope: &Scope,
    user: i64,
    nonce: &str,
    mode: Mode,
    source: &str,
    language: &str,
    at: i64,
) -> Result<Passing> {
    let mut tx = db.pool.begin().await?;
    let Some((challenge, state)) = locked_row(db, &mut tx, scope, user).await? else {
        return Ok(Passing::Not);
    };
    if challenge.nonce != nonce || challenge.mode != mode || !challenge.private() {
        return Ok(Passing::Not);
    }
    if matches!(state.as_str(), "passed" | "released") {
        return Ok(Passing::Already);
    }
    if state != "pending"
        || challenge.expires <= at
        || !visit_open(db, &mut tx, scope, user, &challenge).await?
    {
        return Ok(Passing::Not);
    }
    pass_tx(db, &mut tx, scope, user, &challenge, language, at).await?;
    db.audit_tx(
        &mut tx,
        scope,
        user,
        "verification_passed",
        &json!({"mode":mode.key(),"source":source}),
    )
    .await?;
    tx.commit().await?;
    Ok(Passing::Now)
}
/// Mark the challenge passed and queue its release: the approval, or the
/// group's own permissions back (the id and effect the delivery hook knows).
/// A question shown in the private chat is replaced there by the
/// confirmation once the release went through.
async fn pass_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    user: i64,
    challenge: &Challenge,
    language: &str,
    at: i64,
) -> Result<()> {
    let nonce = challenge.nonce.as_str();
    let updated=sqlx::query(&db.sql("UPDATE verifications SET state='passed' WHERE tenant=? AND chat_id=? AND user_id=? AND state='pending'")).bind(&scope.tenant).bind(scope.chat).bind(user).execute(&mut **tx).await?;
    if updated.rows_affected() != 1 {
        bail!("驗證已處理。");
    }
    let mut effect = if challenge.join_request {
        Effect::new(
            "approveChatJoinRequest",
            json!({"chat_id":scope.chat,"user_id":user}),
        )
    } else {
        Effect::new(
            "restrictChatMember",
            json!({"chat_id":scope.chat,"user_id":user,"permissions":challenge.original_permissions,"use_independent_chat_permissions":true}),
        )
    };
    effect.body["_verification"] =
        json!({"chat":scope.chat,"user":user,"nonce":nonce,"state":"passed"});
    if !challenge.visit.is_empty() {
        effect.body["_member_visit"] =
            json!({"chat":scope.chat,"user":user,"cycle":challenge.visit});
    }
    AfterSend {
        welcome_user: (!challenge.visit.is_empty()).then_some(user),
        visit: challenge.visit.clone(),
        verification: Some((user, nonce.into())),
        delete_slot: format!("verify:{}:{nonce}", scope.chat),
        ..Default::default()
    }
    .attach(&mut effect)?;
    let pass = format!(
        "{}:verify-pass:{}:{}:{}",
        scope.tenant, scope.chat, user, nonce
    );
    db.enqueue_tx(
        tx,
        &pass,
        &scope.tenant,
        scope.chat,
        "telegram",
        &serde_json::to_value(effect)?,
        at,
    )
    .await?;
    if challenge.shown_at > 0 && challenge.private() {
        let mut notice = Effect::message(
            challenge.destination,
            ui::text(
                language,
                if challenge.join_request {
                    "verify.passed_request"
                } else {
                    "verify.passed_group"
                },
            ),
        );
        // It takes the place of the last hint (a wrong answer's, or 智慧's
        // 「正在判断」), which would otherwise stay over it (審查 09-29).
        AfterSend {
            delete_slot: format!("verify-dm:{}:{nonce}", scope.chat),
            hint: true,
            ..Default::default()
        }
        .attach(&mut notice)?;
        let id = format!(
            "{}:verify-pass-dm:{}:{}:{}",
            scope.tenant, scope.chat, user, nonce
        );
        db.enqueue_tx(
            tx,
            &id,
            &scope.tenant,
            challenge.destination,
            "telegram",
            &serde_json::to_value(notice)?,
            at,
        )
        .await?;
        sqlx::query(&db.sql("UPDATE jobs SET depends_on=? WHERE id=?"))
            .bind(&pass)
            .bind(&id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}
/// The private link was followed (`/start v_<chat>_<nonce>`): the member's
/// own challenge, still open, to show in their private chat; the first and
/// the latest time are recorded. `None` for anyone else's, a finished or an
/// old one.
pub async fn open(
    db: &Database,
    scope: &Scope,
    user: i64,
    nonce: &str,
    at: i64,
) -> Result<Option<Challenge>> {
    let mut tx = db.pool.begin().await?;
    let Some((mut c, state)) = locked_row(db, &mut tx, scope, user).await? else {
        return Ok(None);
    };
    if state != "pending"
        || c.nonce != nonce
        || c.expires <= at
        || !c.private()
        || !visit_open(db, &mut tx, scope, user, &c).await?
    {
        return Ok(None);
    }
    if c.shown_at == 0 {
        c.shown_at = at;
    }
    c.last_shown = at;
    save_tx(db, &mut tx, scope, user, &c).await?;
    tx.commit().await?;
    Ok(Some(c))
}
/// What a typed answer did.
#[derive(Clone, Debug)]
pub enum Typed {
    /// The challenge's mode passed (for the record).
    Passed(Mode),
    Wrong,
    /// Wrong `TRIES_PER_CODE` times in a row: a new code to show.
    Rotated(Box<Challenge>),
    /// No answer counts any more (`now`: this one was the `MAX_WRONG`th).
    Locked {
        now: bool,
    },
    /// 智慧: the answer went to the AI judge (a `verify_judge` job).
    Judge,
    /// 智慧: an earlier answer is still with the judge; this one did not
    /// count.
    Busy,
    /// 智慧: the judge gave no verdict; the answer did not count, or
    /// (`counted`, past `MAX_UNJUDGED`) counted as a wrong one that neither
    /// changed the question nor locked the challenge.
    Unjudged {
        counted: bool,
    },
}
/// Four characters that could be a 驗證碼 (as typed, before comparing).
fn code_like(typed: &str) -> bool {
    typed.chars().count() == CAPTCHA_LENGTH && typed.bytes().all(|b| CODE_CHARS.contains(&b))
}
/// The group whose shown, typed challenge `user` answers with `text` in the
/// private chat, when there are several (a newcomer in two groups): the one
/// whose code it is (as its mode compares it), else the one shown last. A
/// locked challenge takes only something shaped like its answer (to say it
/// is locked) and only when no other waits; one whose member left the group
/// takes nothing, so the text goes on to settings input, appeals and the
/// rest. With the group, when its challenge was last shown (a settings input
/// opened since takes the text first, `Engine::verify_typed`).
pub async fn awaiting(
    db: &Database,
    tenant: &str,
    user: i64,
    text: &str,
    at: i64,
) -> Result<Option<(i64, i64)>> {
    let rows: Vec<(i64, String)> = sqlx::query_as(&db.sql(
        "SELECT chat_id,body FROM verifications WHERE tenant=? AND user_id=? AND state='pending' AND expires_at>?",
    ))
    .bind(tenant)
    .bind(user)
    .bind(at)
    .fetch_all(&db.pool)
    .await?;
    let (mut open, mut locked) = (vec![], vec![]);
    for (chat, body) in rows {
        let Ok(c) = serde_json::from_str::<Challenge>(&body) else {
            continue;
        };
        if c.shown_at == 0 || !c.typed() {
            continue;
        }
        let scope = Scope {
            tenant: tenant.into(),
            chat,
        };
        if !c.visit.is_empty() && !welcome::current(db, &scope, user, &c.visit).await? {
            continue;
        }
        if c.locked() {
            if c.mode.answer_like(text) {
                locked.push((c.shown_last(), chat));
            }
        } else if c.matches(text) {
            return Ok(Some((chat, c.shown_last())));
        } else {
            open.push((c.shown_last(), chat));
        }
    }
    let latest = |list: Vec<(i64, i64)>| list.into_iter().max().map(|(shown, chat)| (chat, shown));
    if !open.is_empty() {
        return Ok(latest(open));
    }
    Ok(latest(locked))
}
/// A message the member typed in the private chat, taken as the answer to
/// their shown challenge in `scope`. `None` when there is none to answer,
/// the member having left the group included. A 智慧 answer that is not one
/// of the standard answers goes to the AI judge (`smart::run`), one at a
/// time: while it is there nothing else counts, not even a right answer, so
/// answers cannot be tried for free meanwhile.
pub async fn typed(
    db: &Database,
    scope: &Scope,
    user: i64,
    text: &str,
    language: &str,
    at: i64,
) -> Result<Option<Typed>> {
    let mut tx = db.pool.begin().await?;
    let Some((mut c, state)) = locked_row(db, &mut tx, scope, user).await? else {
        return Ok(None);
    };
    if state != "pending"
        || c.expires <= at
        || c.shown_at == 0
        || !c.typed()
        || !visit_open(db, &mut tx, scope, user, &c).await?
    {
        return Ok(None);
    }
    if c.locked() {
        return Ok(Some(Typed::Locked { now: false }));
    }
    if c.judging_at(at) {
        return Ok(Some(Typed::Busy));
    }
    if c.matches(text) {
        pass_tx(db, &mut tx, scope, user, &c, language, at).await?;
        tx.commit().await?;
        return Ok(Some(Typed::Passed(c.mode)));
    }
    // 智慧: other words go to the judge, unless they carry a link or an @
    // or run long, which is simply wrong. They go on one line (審查 09-29):
    // line breaks of their own could pose as the question's lines.
    if c.mode == Mode::Smart && !super::smart::suspicious(text) {
        let answer = text.split_whitespace().collect::<Vec<_>>().join(" ");
        c.judged += 1;
        c.judging = at;
        save_tx(db, &mut tx, scope, user, &c).await?;
        db.enqueue_tx(
            &mut tx,
            &format!(
                "{}:vjudge:{}:{}:{}:{}",
                scope.tenant, scope.chat, user, c.nonce, c.judged
            ),
            &scope.tenant,
            scope.chat,
            super::smart::KIND,
            &json!({"user":user,"nonce":c.nonce,"question":c.question,"answer":answer,"judged":c.judged}),
            at,
        )
        .await?;
        tx.commit().await?;
        return Ok(Some(Typed::Judge));
    }
    let outcome = c.wrong(at);
    save_tx(db, &mut tx, scope, user, &c).await?;
    tx.commit().await?;
    Ok(Some(outcome))
}
/// 智慧: the member's challenge while answer number `judged` is with the AI
/// judge (`smart::run`), read without a lock; `None` once that answer no
/// longer waits (the challenge ended, moved on to another question, or took
/// a newer answer).
pub async fn judging(
    db: &Database,
    scope: &Scope,
    user: i64,
    nonce: &str,
    judged: i64,
) -> Result<Option<Challenge>> {
    let row: Option<(String, String)> = sqlx::query_as(
        &db.sql("SELECT body,state FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    Ok(row.and_then(|(body, state)| {
        let c: Challenge = serde_json::from_str(&body).ok()?;
        (state == "pending"
            && c.nonce == nonce
            && c.mode == Mode::Smart
            && c.judging > 0
            && c.judged == judged)
            .then_some(c)
    }))
}
/// 智慧: the AI judge's verdict on answer number `judged` (`None`: it gave
/// none), within `tx`: a right answer passes (on record, source smart_ai),
/// a wrong one counts as any wrong answer, no verdict counts nothing
/// (`Typed::Unjudged`) the first `MAX_UNJUDGED` times in the challenge and
/// as a wrong answer after. `None` when that answer no longer waits (see
/// `judging`) or the time is up.
#[allow(clippy::too_many_arguments)]
pub async fn judged(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    user: i64,
    nonce: &str,
    judged: i64,
    verdict: Option<bool>,
    language: &str,
    at: i64,
) -> Result<Option<Typed>> {
    let Some((mut c, state)) = locked_row(db, tx, scope, user).await? else {
        return Ok(None);
    };
    if state != "pending"
        || c.nonce != nonce
        || c.mode != Mode::Smart
        || c.judging == 0
        || c.judged != judged
        || c.expires <= at
        || !visit_open(db, tx, scope, user, &c).await?
    {
        return Ok(None);
    }
    c.judging = 0;
    let outcome = if c.locked() {
        Typed::Locked { now: false }
    } else {
        match verdict {
            Some(true) => {
                save_tx(db, tx, scope, user, &c).await?;
                pass_tx(db, tx, scope, user, &c, language, at).await?;
                db.audit_tx(
                    tx,
                    scope,
                    user,
                    "verification_passed",
                    &json!({"mode":Mode::Smart.key(),"source":"smart_ai"}),
                )
                .await?;
                return Ok(Some(Typed::Passed(Mode::Smart)));
            }
            Some(false) => c.wrong(at),
            None if c.unjudged < MAX_UNJUDGED => {
                c.unjudged += 1;
                Typed::Unjudged { counted: false }
            }
            None => match c.wrong(at) {
                Typed::Wrong => Typed::Unjudged { counted: true },
                outcome => outcome,
            },
        }
    };
    save_tx(db, tx, scope, user, &c).await?;
    Ok(Some(outcome))
}
/// What 🔄 did.
#[derive(Clone, Debug)]
pub enum Refresh {
    New(Box<Challenge>),
    Limit,
    Locked,
    Gone,
}
/// A new code (or 智慧 question) for the member's shown challenge, up to
/// `MAX_REFRESH` times.
pub async fn refresh(
    db: &Database,
    scope: &Scope,
    user: i64,
    nonce: &str,
    at: i64,
) -> Result<Refresh> {
    let mut tx = db.pool.begin().await?;
    let Some((mut c, state)) = locked_row(db, &mut tx, scope, user).await? else {
        return Ok(Refresh::Gone);
    };
    if state != "pending"
        || c.nonce != nonce
        || c.expires <= at
        || c.shown_at == 0
        || !c.typed()
        || !visit_open(db, &mut tx, scope, user, &c).await?
    {
        return Ok(Refresh::Gone);
    }
    if c.locked() {
        return Ok(Refresh::Locked);
    }
    if c.refreshes >= MAX_REFRESH {
        return Ok(Refresh::Limit);
    }
    c.refreshes += 1;
    c.renew(at);
    save_tx(db, &mut tx, scope, user, &c).await?;
    tx.commit().await?;
    Ok(Refresh::New(Box::new(c)))
}
pub async fn pending(db: &Database, scope: &Scope, user: i64) -> Result<bool> {
    let row: Option<(String, String)> = sqlx::query_as(
        &db.sql("SELECT body,state FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    if let Some((body, state)) = row {
        let c: Challenge = serde_json::from_str(&body)?;
        if !matches!(state.as_str(), "pending" | "passed") {
            return Ok(false);
        }
        if !c.visit.is_empty() {
            return welcome::current(db, scope, user, &c.visit).await;
        }
        return Ok(true);
    }
    Ok(false)
}
pub async fn expire(db: &Database, scope: &Scope, user: i64, nonce: &str, at: i64) -> Result<()> {
    let (language, _) = db.preferences(&scope.tenant, user).await?;
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql(
        "UPDATE verifications SET expires_at=expires_at WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .execute(&mut *tx)
    .await?;

    let row:Option<(String,String,i64)>=sqlx::query_as(&db.sql("SELECT body,state,expires_at FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?")).bind(&scope.tenant).bind(scope.chat).bind(user).fetch_optional(&mut *tx).await?;
    let Some((body, state, expires)) = row else {
        return Ok(());
    };
    let challenge: Challenge = serde_json::from_str(&body)?;
    if state != "pending" || expires > at || challenge.nonce != nonce {
        return Ok(());
    }
    let updated=sqlx::query(&db.sql("UPDATE verifications SET state='expired' WHERE tenant=? AND chat_id=? AND user_id=? AND state='pending'")).bind(&scope.tenant).bind(scope.chat).bind(user).execute(&mut *tx).await?;
    if updated.rows_affected() != 1 {
        return Ok(());
    }
    let mut effects = vec![];
    if challenge.join_request {
        effects.push(Effect::new(
            "declineChatJoinRequest",
            json!({"chat_id":scope.chat,"user_id":user}),
        ));
    } else if challenge.timeout_ban {
        effects.push(Effect::new(
            "banChatMember",
            json!({"chat_id":scope.chat,"user_id":user}),
        ));
    } else {
        // 踢出: a ban that ends by itself (`timed_kick`), let back at once.
        effects.push(Effect::new(
            "banChatMember",
            json!({"chat_id":scope.chat,"user_id":user,"_kick":true}),
        ));
        effects.push(Effect::new(
            "unbanChatMember",
            json!({"chat_id":scope.chat,"user_id":user,"only_if_banned":true}),
        ));
    }
    for effect in &mut effects {
        effect.body["_verification"] =
            json!({"chat":scope.chat,"user":user,"nonce":nonce,"state":"expired"});
        if !challenge.visit.is_empty() {
            effect.body["_member_visit"] = json!({"chat":scope.chat,"user":user,"cycle":challenge.visit,"allow_left":effect.method=="unbanChatMember"});
        }
    }
    if let Some(last) = effects.last_mut() {
        AfterSend {
            delete_slot: format!("verify:{}:{nonce}", scope.chat),
            ..Default::default()
        }
        .attach(last)?;
    }
    // A question the member saw in the private chat: they are told there,
    // and the question goes, and the last hint (the notice takes its place,
    // as when they pass).
    if challenge.shown_at > 0 && challenge.private() {
        let mut notice = Effect::message(
            challenge.destination,
            ui::text(
                &language,
                if challenge.join_request {
                    "verify.expired_request"
                } else {
                    "verify.expired_group"
                },
            ),
        );
        AfterSend {
            delete_slot: format!("verify-dm:{}:{nonce}", scope.chat),
            hint: true,
            ..Default::default()
        }
        .attach(&mut notice)?;
        effects.push(notice);
    }
    db.enqueue_effects_tx(
        &mut tx,
        &format!(
            "{}:verify-expire:{}:{}:{}",
            scope.tenant, scope.chat, user, nonce
        ),
        &scope.tenant,
        &effects,
        at,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
/// A timeout's kick is a ban that ends by itself this long after it is sent
/// (10-08), as a manual or an automatic kick's does (`manual::prepare`,
/// `automatic::prepare`). Should the release queued behind the ban not be
/// sent (the ban's answer lost, so its outcome is unknown and the release
/// waits on it; a restart; a refusal), the ban would stay for good. A
/// safeguard: found while checking a report of members banned at the
/// timeout (who were a group set to 封禁, and 閃退屏蔽), and in five days
/// of the service's records no release had failed to go.
pub const KICK_SECONDS: i64 = 60;
/// `effect` as it is sent at `at`: the kick's ban (`expire`) gets its end.
/// Counted from the send, not from the timeout: the platform keeps for good
/// a ban ending in under 30 seconds, and a send can wait (a backlog, a
/// restart). A basic group has no timed bans, and a ban there keeps nobody
/// out: the end says nothing.
pub fn timed_kick(effect: &mut Effect, at: i64) {
    if effect.method == "banChatMember" && effect.body["_kick"] == true {
        effect.body["until_date"] = json!(at + KICK_SECONDS);
    }
}
/// An administrator can accept a join request while the private challenge is pending.
/// Keep that challenge, switch its completion action to unmute, and restrict on arrival.
pub async fn arrived(db: &Database, scope: &Scope, user: i64, visit: &str, at: i64) -> Result<()> {
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql(
        "UPDATE verifications SET expires_at=expires_at WHERE tenant=? AND chat_id=? AND user_id=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .execute(&mut *tx)
    .await?;
    let row: Option<(String, String)> = sqlx::query_as(
        &db.sql("SELECT body,state FROM verifications WHERE tenant=? AND chat_id=? AND user_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((body, state)) = row {
        let mut c: Challenge = serde_json::from_str(&body)?;
        if c.visit == visit && c.join_request {
            if state == "pending" {
                c.join_request = false;
                sqlx::query(&db.sql(
                    "UPDATE verifications SET body=? WHERE tenant=? AND chat_id=? AND user_id=?",
                ))
                .bind(serde_json::to_string(&c)?)
                .bind(&scope.tenant)
                .bind(scope.chat)
                .bind(user)
                .execute(&mut *tx)
                .await?;
                let effect = Effect::new(
                    "restrictChatMember",
                    json!({"chat_id":scope.chat,"user_id":user,"permissions":{"can_send_messages":false},"use_independent_chat_permissions":true,"_verification":{"user":user,"nonce":c.nonce,"state":"pending"},"_member_visit":{"user":user,"cycle":visit}}),
                );
                db.enqueue_tx(
                    &mut tx,
                    &format!(
                        "{}:verify-arrived:{}:{}:{}",
                        scope.tenant, scope.chat, user, c.nonce
                    ),
                    &scope.tenant,
                    scope.chat,
                    "telegram",
                    &serde_json::to_value(effect)?,
                    at,
                )
                .await?;
            } else if matches!(state.as_str(), "passed" | "released") {
                welcome::ready_tx(db, &mut tx, scope, user, visit, at).await?;
                sqlx::query(&db.sql("UPDATE verifications SET state='released' WHERE tenant=? AND chat_id=? AND user_id=?"))
                    .bind(&scope.tenant).bind(scope.chat).bind(user).execute(&mut *tx).await?;
            }
        }
    }
    tx.commit().await?;
    Ok(())
}
pub async fn current(
    db: &Database,
    scope: &Scope,
    user: i64,
    nonce: &str,
    state: &str,
) -> Result<bool> {
    let body: Option<String> = sqlx::query_scalar(&db.sql(
        "SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=? AND state=?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(state)
    .fetch_optional(&db.pool)
    .await?;
    Ok(body
        .and_then(|b| serde_json::from_str::<Challenge>(&b).ok())
        .is_some_and(|c| c.nonce == nonce))
}
/// The 驗證碼 picture: the code in 8x8 letters at three times their size,
/// each at its own height and a little off its place, under a sprinkle of
/// dots and six stray lines, so it has to be read rather than copied. The
/// same `seed` (the challenge's secret `picture`) draws the same picture.
pub fn captcha(code: &str, seed: u64) -> Result<Vec<u8>> {
    const WIDTH: u32 = 240;
    const HEIGHT: u32 = 80;
    let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
    let mut image = image::RgbImage::from_pixel(WIDTH, HEIGHT, image::Rgb([250, 250, 245]));
    for _ in 0..400 {
        image.put_pixel(
            rng.gen_range(0..WIDTH),
            rng.gen_range(0..HEIGHT),
            image::Rgb([160, 175, 180]),
        );
    }
    for (i, c) in code.chars().enumerate() {
        let glyph = font8x8::BASIC_FONTS
            .get(c)
            .ok_or_else(|| anyhow::anyhow!("captcha glyph unavailable"))?;
        let ox = 18 + i as u32 * 54 + rng.gen_range(0..10);
        let oy = rng.gen_range(10..44);
        for (y, row) in glyph.iter().enumerate() {
            for x in 0..8u32 {
                if row & (1 << x) != 0 {
                    for dy in 0..3 {
                        for dx in 0..3 {
                            image.put_pixel(
                                ox + x * 3 + dx,
                                oy + y as u32 * 3 + dy,
                                image::Rgb([25, 45, 60]),
                            );
                        }
                    }
                }
            }
        }
    }
    for _ in 0..6 {
        let (x0, y0) = (
            rng.gen_range(0..WIDTH) as f32,
            rng.gen_range(0..HEIGHT) as f32,
        );
        let (x1, y1) = (
            rng.gen_range(0..WIDTH) as f32,
            rng.gen_range(0..HEIGHT) as f32,
        );
        let shade = rng.gen_range(60..140);
        let colour = image::Rgb([shade, shade + 10, shade + 20]);
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1.0) as u32;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let x = (x0 + (x1 - x0) * t) as u32;
            let y = (y0 + (y1 - y0) * t) as u32;
            if x < WIDTH && y < HEIGHT {
                image.put_pixel(x, y, colour);
            }
        }
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}
