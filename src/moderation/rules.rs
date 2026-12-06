use crate::model::{Effect, Message};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::borrow::Cow;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Penalty {
    #[default]
    Delete,
    Mute,
    Kick,
    Ban,
    /// Warn first (the message is deleted and a notice posted); once the
    /// sender reaches the module's warning limit, its `warn_action` applies.
    Warn,
}
/// The warn-first part of an automatic module's policy.
#[derive(Clone, Debug)]
pub struct WarnPolicy {
    pub limit: i64,
    pub action: Penalty,
    /// Seconds before the posted notice is deleted; 0 keeps it.
    pub notice_after: i64,
    /// Also tell the member privately (違禁詞's `notify_private`, 10-01).
    pub private: bool,
    /// Why, said under the group's notice with its buttons (發言檢查's 未訂閱
    /// 頻道, 10-03); none leaves the notice as it reads for every rule.
    pub reason: Option<Reason>,
}
/// A warning's reason line and the buttons that go under its notice.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reason {
    /// HTML, as the notice is.
    pub text: String,
    pub buttons: Vec<Vec<serde_json::Value>>,
}
/// What a member lacks of 發言檢查's conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    LastName,
    Username,
    Premium,
    Photo,
    /// Not in this required channel.
    Channel(i64),
}
fn default_warn_limit() -> i64 {
    3
}
fn default_warn_action() -> Penalty {
    Penalty::Mute
}
fn default_notice_after() -> i64 {
    30
}
fn default_mute_seconds() -> i64 {
    3600
}
impl Penalty {
    pub(super) fn effects(&self, message: &Message, at: i64, seconds: i64) -> Vec<Effect> {
        let mut effects = vec![Effect::delete(message.chat.id, message.message_id)];
        let Some(user) = &message.from else {
            return effects;
        };
        effects.extend(self.on_member(message.chat.id, user.id, at, seconds));
        effects
    }
    /// What the penalty does to the member, apart from removing a message
    /// (all there is to do when the rule is about no message of theirs:
    /// 表情回應上限, 10-04).
    pub(super) fn on_member(&self, chat: i64, user: i64, at: i64, seconds: i64) -> Vec<Effect> {
        match self {
            Self::Delete | Self::Warn => vec![],
            Self::Mute => vec![Effect::new(
                "restrictChatMember",
                json!({"chat_id":chat,"user_id":user,"permissions":{"can_send_messages":false},"until_date":at+seconds.max(60),"use_independent_chat_permissions":true}),
            )],
            Self::Kick => vec![
                Effect::new("banChatMember", json!({"chat_id":chat,"user_id":user})),
                Effect::new(
                    "unbanChatMember",
                    json!({"chat_id":chat,"user_id":user,"only_if_banned":true}),
                ),
            ],
            Self::Ban => vec![Effect::new(
                "banChatMember",
                json!({"chat_id":chat,"user_id":user}),
            )],
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SpamSettings {
    pub enabled: bool,
    pub contacts: bool,
    pub locations: bool,
    pub forwards: bool,
    pub channels: bool,
    pub links: bool,
    /// 屏蔽連結 takes administrators in too (10-19, the user: 「屏蔽連結和連結
    /// 封鎖也各加一個『管理員也適用』的開關，預設關」): their links are
    /// removed without a penalty, which Telegram cannot put on an
    /// administrator. The group's 白名單 passes its members by as before.
    pub admin_links: bool,
    pub external_replies: bool,
    pub executables: bool,
    pub bots: bool,
    pub mentions_limit: usize,
    pub flood_limit: usize,
    pub flood_window: i64,
    pub penalty: Penalty,
    pub mute_seconds: i64,
    pub allowed_domains: Vec<String>,
    pub warn_limit: i64,
    pub warn_action: Penalty,
    pub notice_after: i64,
}
impl Default for SpamSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            contacts: false,
            locations: false,
            forwards: false,
            channels: false,
            links: false,
            admin_links: false,
            external_replies: false,
            executables: true,
            bots: false,
            mentions_limit: 5,
            flood_limit: 5,
            flood_window: 10,
            penalty: Penalty::Delete,
            mute_seconds: 3600,
            allowed_domains: vec![],
            warn_limit: default_warn_limit(),
            warn_action: default_warn_action(),
            notice_after: default_notice_after(),
        }
    }
}
impl SpamSettings {
    pub fn warn_policy(&self) -> WarnPolicy {
        WarnPolicy {
            limit: self.warn_limit,
            action: self.warn_action.clone(),
            notice_after: self.notice_after,
            private: false,
            reason: None,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct WordsSettings {
    pub enabled: bool,
    pub words: Vec<String>,
    pub case_sensitive: bool,
    pub penalty: Penalty,
    pub mute_seconds: i64,
    pub warn_limit: i64,
    pub warn_action: Penalty,
    pub notice_after: i64,
    /// A warning is also sent to the member privately (10-01), next to the
    /// group's notice; a private chat that refuses the bot gets nothing.
    pub notify_private: bool,
}
impl Default for WordsSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            words: vec![],
            case_sensitive: false,
            penalty: Penalty::Delete,
            mute_seconds: default_mute_seconds(),
            warn_limit: default_warn_limit(),
            warn_action: default_warn_action(),
            notice_after: default_notice_after(),
            notify_private: true,
        }
    }
}
impl WordsSettings {
    pub fn warn_policy(&self) -> WarnPolicy {
        WarnPolicy {
            limit: self.warn_limit,
            action: self.warn_action.clone(),
            notice_after: self.notice_after,
            private: self.notify_private,
            reason: None,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SpeakSettings {
    pub enabled: bool,
    pub require_last_name: bool,
    pub require_username: bool,
    pub require_photo: bool,
    pub require_premium: bool,
    pub required_channels: Vec<i64>,
    pub penalty: Penalty,
    pub mute_seconds: i64,
    pub warn_limit: i64,
    pub warn_action: Penalty,
    pub notice_after: i64,
}
impl Default for SpeakSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            require_last_name: false,
            require_username: false,
            require_photo: false,
            require_premium: false,
            required_channels: vec![],
            penalty: Penalty::Delete,
            mute_seconds: default_mute_seconds(),
            warn_limit: default_warn_limit(),
            warn_action: default_warn_action(),
            notice_after: default_notice_after(),
        }
    }
}
impl SpeakSettings {
    pub fn warn_policy(&self) -> WarnPolicy {
        WarnPolicy {
            limit: self.warn_limit,
            action: self.warn_action.clone(),
            notice_after: self.notice_after,
            private: false,
            reason: None,
        }
    }
}

/// The first banned word the message holds. Either script counts (09-29):
/// 赌博 set, 賭博 typed, or the other way round, or the two mixed; both
/// sides are folded character by character (`lang::fold`, cheap enough for
/// every group message).
pub fn banned_word(message: &Message, settings: &WordsSettings) -> Option<String> {
    if !settings.enabled {
        return None;
    }
    let fold = |text: &str| {
        let folded = crate::bot::lang::fold(text);
        if settings.case_sensitive {
            folded
        } else {
            folded.to_lowercase()
        }
    };
    let text = fold(&message.text());
    settings
        .words
        .iter()
        .filter(|s| !s.is_empty())
        .find(|s| text.contains(&fold(s)))
        .cloned()
}
/// How far back a flood wave is looked for: a wave longer than this is cut.
pub const FLOOD_LOOKBACK: i64 = 600;
/// The album a message belongs to (Telegram's `media_group_id`), whose
/// pictures are handed over one message each; empty for none.
pub fn album(message: &Message) -> &str {
    message
        .extra
        .get("media_group_id")
        .and_then(|album| album.as_str())
        .unwrap_or("")
}
/// 刷屏 (09-30, the user: 「整波都刪」): the member's wave is the posts in a
/// row, each within `window` seconds of the next, that ends with the newest
/// of `sent` (`(message_id, sent_at, album)`, oldest first). An album is
/// one post, at its first picture's time (1.1 補六十二, 10-28, the user:
/// 「相簿只算一則」): one album of six pictures flooded a limit of five,
/// and took the member's words before it along. It is a flood when any
/// `window` seconds of the wave hold more than `limit` posts; then the
/// whole wave goes, its first messages too, and each later message while
/// the wave goes on. `None`: no flood.
pub fn flood_wave(sent: &[(i64, i64, String)], window: i64, limit: usize) -> Option<Vec<i64>> {
    // (time, its messages), an album's pictures together.
    let mut posts: Vec<(i64, Vec<i64>)> = vec![];
    let mut albums: std::collections::HashMap<&str, usize> = Default::default();
    for (id, at, album) in sent {
        if !album.is_empty() {
            if let Some(&post) = albums.get(album.as_str()) {
                posts[post].1.push(*id);
                continue;
            }
            albums.insert(album, posts.len());
        }
        posts.push((*at, vec![*id]));
    }
    let mut previous = posts.last()?.0;
    let mut start = posts.len() - 1;
    while start > 0 && previous - posts[start - 1].0 <= window {
        start -= 1;
        previous = posts[start].0;
    }
    let wave = &posts[start..];
    // Two fingers over the wave's times: the most in any `window` seconds.
    let mut first = 0;
    let flood = (0..wave.len()).any(|last| {
        while wave[last].0 - wave[first].0 > window {
            first += 1;
        }
        last - first + 1 > limit
    });
    flood.then(|| {
        wave.iter()
            .flat_map(|(_, ids)| ids.iter().copied())
            .collect()
    })
}
/// Whether an earlier picture of `message`'s album is in `sent`: the album
/// was counted, and a flood it is part of dealt with, already.
pub fn album_counted(sent: &[(i64, i64, String)], message: &Message) -> bool {
    let album = album(message);
    !album.is_empty()
        && sent
            .iter()
            .any(|(id, _, other)| other == album && *id < message.message_id)
}
pub fn spam_reason(message: &Message, settings: &SpamSettings) -> Option<&'static str> {
    if !settings.enabled {
        return None;
    }
    let extra = &message.extra;
    if settings.contacts && extra.contains_key("contact") {
        return Some("contact");
    }
    if settings.locations && (extra.contains_key("location") || extra.contains_key("venue")) {
        return Some("location");
    }
    if settings.forwards
        && (extra.contains_key("forward_origin") || extra.contains_key("forward_from"))
    {
        return Some("forward");
    }
    if settings.channels
        && extra
            .get("sender_chat")
            .and_then(|v| v.get("id"))
            .and_then(|v| v.as_i64())
            .is_some_and(|id| id != message.chat.id)
    {
        return Some("channel_sender");
    }
    if settings.external_replies && extra.contains_key("external_reply") {
        return Some("external_reply");
    }
    if settings.bots && message.from.as_ref().is_some_and(|u| u.is_bot) {
        return Some("bot");
    }
    if settings.executables
        && let Some(name) = extra
            .get("document")
            .and_then(|v| v.get("file_name"))
            .and_then(|v| v.as_str())
    {
        let lower = name.to_lowercase();
        if [
            ".exe", ".com", ".bat", ".cmd", ".scr", ".msi", ".apk", ".sh", ".ps1",
        ]
        .iter()
        .any(|s| lower.ends_with(s))
        {
            return Some("executable");
        }
    }
    // A rich message's formatting counts as a plain one's entities (10-08).
    let marks = message.marks();
    let entities = marks.iter();
    if settings.mentions_limit > 0
        && entities
            .clone()
            .filter(|e| matches!(e["type"].as_str(), Some("mention" | "text_mention")))
            .count()
            > settings.mentions_limit
    {
        return Some("mentions");
    }
    if settings.links && outside_links(message, settings) {
        return Some("link");
    }
    None
}
/// 屏蔽連結 alone: an administrator's message is looked at for this only,
/// while the group takes administrators in (10-19, `admin_links`).
pub fn spam_link(message: &Message, settings: &SpamSettings) -> bool {
    settings.enabled && settings.links && outside_links(message, settings)
}
/// A link outside the allowed domains, as 屏蔽連結 reads one.
fn outside_links(message: &Message, settings: &SpamSettings) -> bool {
    let marks = message.marks();
    let entities = marks.iter();
    let text = message.text();
    let linked = entities
        .clone()
        .any(|e| matches!(e["type"].as_str(), Some("url" | "text_link")))
        || text.contains("http://")
        || text.contains("https://")
        || text.contains("t.me/")
        || text.contains("www.");
    if !linked {
        return false;
    }
    let mut urls: Vec<String> = entities
        .filter_map(|e| e["url"].as_str().map(str::to_owned))
        .collect();
    urls.extend(
        text.split_whitespace()
            .filter(|s| s.contains("http") || s.contains("t.me/") || s.contains("www."))
            .map(str::to_owned),
    );
    urls.is_empty()
        || urls
            .iter()
            .any(|s| !allowed_url(s, &settings.allowed_domains))
}
fn allowed_url(text: &str, allowed: &[String]) -> bool {
    let normalized = if text.starts_with("http://") || text.starts_with("https://") {
        text.to_owned()
    } else {
        format!("https://{text}")
    };
    let Ok(url) = url::Url::parse(&normalized) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    allowed.iter().any(|domain| {
        host.eq_ignore_ascii_case(domain) || host.ends_with(&format!(".{}", domain.to_lowercase()))
    })
}
/// What the sender lacks of the conditions read from the message itself; the
/// profile photo and the required channels are asked of the platform.
pub fn speak_missing(message: &Message, settings: &SpeakSettings) -> Vec<Missing> {
    let mut missing = vec![];
    let Some(user) = message.from.as_ref().filter(|_| settings.enabled) else {
        return missing;
    };
    if settings.require_last_name && user.last_name.is_empty() {
        missing.push(Missing::LastName);
    }
    if settings.require_username && user.username.is_empty() {
        missing.push(Missing::Username);
    }
    if settings.require_premium && !user.is_premium {
        missing.push(Missing::Premium);
    }
    missing
}

/// Media and link cleanup: per-kind switches, one delay, and the group's
/// 白名單. Administrators are passed by, as by every member rule (10-10:
/// 「管理員…理論上就是該豁免一切預設限制」; it removed theirs too before); the
/// list passes its members by the rules the group chose for it (`exempts`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CleanupSettings {
    /// 總開關 (09-28 使用者逐項核對): off, no item below removes anything and
    /// each keeps its setting. On unless switched off, so a group upgraded
    /// keeps what it did (it matters only once an item is on).
    pub enabled: bool,
    /// 屏蔽媒體: pictures and moving pictures, one switch (09-28: not split),
    /// a photo or video sent as a file too (09-29).
    pub photos: bool,
    pub stickers: bool,
    pub links: bool,
    pub emoji: bool,
    pub hidden_links: bool,
    /// 管理員的連結也刪除 (10-19, the user: 「連結自動刪除的功能也要能對管理員
    /// 發出的連結生效，然後一樣設置成可選擇是否開啟」): the two link items
    /// above take administrators' links too, the group's owner and its
    /// anonymous administrators among them. Off unless switched on, so a group
    /// upgraded keeps what it did; the 白名單 still passes its members by.
    pub admin_links: bool,
    /// Seconds after arrival, typed to the second (09-29); zero deletes at
    /// once.
    pub after: i64,
    pub whitelist: Vec<i64>,
    pub whitelist_word: String,
    pub unwhitelist_word: String,
    /// 白名單豁免 (10-10, 第三組: 「可以根據設定，豁免一些或全部的規矩規範」):
    /// which rules pass the list's members by, one switch a rule. The first
    /// two are on unless switched off, as the list always passed them; the
    /// others start off, so a group upgraded keeps what it did.
    pub exempt_cleanup: bool,
    pub exempt_reactions: bool,
    pub exempt_closed: bool,
    pub exempt_words: bool,
    pub exempt_spam: bool,
    pub exempt_speak: bool,
    pub exempt_nsfw: bool,
    pub exempt_ai: bool,
}
impl CleanupSettings {
    /// Whether the group's 白名單 passes its members by `rule`.
    pub fn exempts(&self, rule: crate::bot::standing::Rule) -> bool {
        use crate::bot::standing::Rule;
        match rule {
            Rule::Cleanup => self.exempt_cleanup,
            Rule::Reactions => self.exempt_reactions,
            Rule::Closed => self.exempt_closed,
            Rule::Words => self.exempt_words,
            Rule::Spam => self.exempt_spam,
            Rule::Speak => self.exempt_speak,
            Rule::Nsfw => self.exempt_nsfw,
            Rule::Ai => self.exempt_ai,
        }
    }
}
impl Default for CleanupSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            photos: false,
            stickers: false,
            links: false,
            emoji: false,
            hidden_links: false,
            admin_links: false,
            after: 15,
            whitelist: vec![],
            whitelist_word: "加白".into(),
            unwhitelist_word: "移白".into(),
            exempt_cleanup: true,
            exempt_reactions: true,
            exempt_closed: false,
            exempt_words: false,
            exempt_spam: false,
            exempt_speak: false,
            exempt_nsfw: false,
            exempt_ai: false,
        }
    }
}
/// Delete every link at once, no domain exceptions; shares the cleanup whitelist.
/// The group's owner can open the door for a while (`open_word` [duration]):
/// every link rule then lets links through until `open_until` (09-27, from the
/// 哈士奇 bot; owner only and at most a day since 09-28).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkBlockSettings {
    pub enabled: bool,
    /// Tell the group who lost a link (the notice deletes itself).
    pub notice: bool,
    /// `@username` counts as a link.
    pub mentions: bool,
    /// 管理員也適用 (10-19): administrators' links go too, at once as a
    /// member's; the cleanup 白名單 passes its members by as before.
    pub admins: bool,
    /// Blank: the door cannot be opened (the word is ordinary chat).
    pub open_word: String,
    pub close_word: String,
    /// Minutes the door stays open when the open word names no duration.
    pub open_minutes: i64,
    /// State, not a setting: links pass every rule until this time.
    pub open_until: i64,
    /// Who may open the door: `owner`, or `control` (administrators the
    /// owner's access control admits). Only the owner changes it (09-28).
    pub door_who: String,
}
impl Default for LinkBlockSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            notice: false,
            mentions: false,
            admins: false,
            open_word: "开门".into(),
            close_word: "关门".into(),
            open_minutes: 10,
            open_until: 0,
            door_who: "owner".into(),
        }
    }
}
/// The longest the door stays open (09-28): a day.
pub const DOOR_MAX_SECONDS: i64 = 86_400;
/// What an open or close word asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    /// Open for this many seconds.
    Open(i64),
    Close,
    /// Open for longer than [`DOOR_MAX_SECONDS`]: refused, with a hint.
    TooLong,
}
impl LinkBlockSettings {
    /// Whether this message carries a link the lockdown removes (anywhere
    /// it shows one, see `has_link` and `has_hidden_link`).
    pub fn blocks(&self, message: &Message) -> bool {
        has_link(message)
            || has_hidden_link(message)
            || (self.mentions
                && shown(message)
                    .iter()
                    .any(|(_, entities)| entities.iter().any(|e| e["type"] == "mention")))
    }
    /// The open word, alone or with a duration (`开门`, `开门 30`, `开门 2h`,
    /// `开门 1d`), or the close word. Traditional and Simplified spellings of
    /// the words both count; a blank word never matches.
    pub fn door(&self, text: &str) -> Option<Door> {
        let fold = |s: &str| crate::bot::lang::fold(s.trim());
        let text = fold(text);
        if !self.close_word.is_empty() && text == fold(&self.close_word) {
            return Some(Door::Close);
        }
        if self.open_word.is_empty() {
            return None;
        }
        let rest = text.strip_prefix(&fold(&self.open_word))?.trim();
        if rest.is_empty() {
            return Some(Door::Open(self.open_minutes.clamp(1, 1440) * 60));
        }
        let (number, unit) = rest.split_at(
            rest.find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len()),
        );
        if number.is_empty() {
            return None;
        }
        let factor = match unit.trim().to_ascii_lowercase().as_str() {
            "" | "m" => 60,
            "h" => 3600,
            "d" => 86400,
            _ => return None,
        };
        // Too many digits to count is too long, not ordinary chat.
        let seconds = number
            .parse::<i64>()
            .ok()
            .and_then(|n| n.checked_mul(factor))
            .unwrap_or(i64::MAX);
        if seconds < 60 {
            None
        } else if seconds > DOOR_MAX_SECONDS {
            Some(Door::TooLong)
        } else {
            Some(Door::Open(seconds))
        }
    }
}
/// A text a message shows and the entities marking it.
type Shown<'a> = (String, Vec<Cow<'a, serde_json::Value>>);
/// The text at `text` in `value` and its entities at `entities`.
fn pair<'a>(value: &'a serde_json::Value, text: &str, entities: &str) -> Option<Shown<'a>> {
    let text = value.get(text)?.as_str()?.to_owned();
    let entities = value
        .get(entities)
        .and_then(serde_json::Value::as_array)
        .map(|list| list.iter().map(Cow::Borrowed).collect())
        .unwrap_or_default();
    Some((text, entities))
}
/// Every text a message shows, with its entities (09-29 R56: links are to
/// go 100%): the text or caption (a forward keeps its own; a rich message's
/// blocks and what their formatting stands for, 10-08), a poll's question,
/// options and explanation, the part of another message quoted, and a poll
/// replied to from another chat (an external reply).
fn shown(message: &Message) -> Vec<Shown<'_>> {
    let mut texts = vec![(message.text(), message.marks())];
    let polls = [
        message.extra.get("poll"),
        message
            .extra
            .get("external_reply")
            .and_then(|r| r.get("poll")),
    ];
    for poll in polls.into_iter().flatten() {
        texts.extend(pair(poll, "question", "question_entities"));
        texts.extend(pair(poll, "explanation", "explanation_entities"));
        for option in poll
            .get("options")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            texts.extend(pair(option, "text", "text_entities"));
        }
    }
    if let Some(quote) = message.extra.get("quote") {
        texts.extend(pair(quote, "text", "entities"));
    }
    texts
}
/// Top-level domains a bare domain is recognised by when the platform marked
/// no link (a poll's options carry no link entities): the common ones and
/// those spam comes from. Provisional (09-29): file names such as .md, .rs
/// or .py are left out on purpose.
const BARE_TLDS: [&str; 58] = [
    "com", "net", "org", "info", "biz", "io", "co", "me", "cc", "tv", "xyz", "top", "vip", "app",
    "site", "online", "shop", "store", "club", "live", "pro", "link", "dev", "ai", "cn", "hk",
    "tw", "jp", "kr", "ru", "uk", "us", "de", "sg", "ph", "vn", "th", "my", "gg", "to", "ly", "la",
    "ws", "icu", "cloud", "tech", "bet", "casino", "mobi", "asia", "tk", "ml", "ga", "cf", "gq",
    "cyou", "buzz", "fun",
];
/// A domain written without http:// (`example.com`, `abc.example.xyz/path`):
/// letters, digits and hyphens in two or more parts, the last a known
/// top-level domain. Either side of an e-mail address's @ is not one
/// (`abc@gmail.com`, `john.me@163.com`): the platform marks those as e-mail,
/// not as links (provisional, 09-29).
pub fn has_bare_domain(text: &str) -> bool {
    let domain_char = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
    // What came right before the word: `@` makes it an address's domain.
    let mut before = ' ';
    text.to_ascii_lowercase()
        .split_inclusive(|c: char| !domain_char(c))
        .any(|piece| {
            let (word, after) = match piece.chars().last() {
                Some(c) if !domain_char(c) => (&piece[..piece.len() - c.len_utf8()], c),
                _ => (piece, ' '),
            };
            let address = before == '@' || after == '@';
            before = after;
            let word = word.trim_matches(|c| c == '.' || c == '-');
            let labels: Vec<&str> = word.split('.').collect();
            !address
                && labels.len() >= 2
                && labels.iter().all(|label| {
                    !label.is_empty() && !label.starts_with('-') && !label.ends_with('-')
                })
                && labels.last().is_some_and(|tld| BARE_TLDS.contains(tld))
        })
}
/// Link-looking text, in any letter case: a web address, a Telegram link
/// (t.me and its other names, tg://) or a bare domain.
fn link_text(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "http://",
        "https://",
        "t.me/",
        "telegram.me/",
        "telegram.dog/",
        "www.",
        "tg://",
    ]
    .iter()
    .any(|pattern| lower.contains(pattern))
        || has_bare_domain(text)
}
/// A visible link: a URL entity or URL-looking text anywhere the message
/// shows text (see `shown`), or the link a preview is drawn from (09-29).
pub fn has_link(message: &Message) -> bool {
    let previewed = [
        message.extra.get("link_preview_options"),
        message
            .extra
            .get("external_reply")
            .and_then(|r| r.get("link_preview_options")),
    ]
    .into_iter()
    .flatten()
    .any(|options| {
        options
            .get("url")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|url| !url.is_empty())
    });
    previewed
        || shown(message)
            .iter()
            .any(|(text, entities)| entities.iter().any(|e| e["type"] == "url") || link_text(text))
}
/// A link hidden behind other text: a text_link entity anywhere the message
/// shows text, or a button that opens a link (09-29: a member's message
/// carries url, login and web app buttons through an inline bot; the linked
/// channel's own posts keep theirs, 頻道自動按鈕 among them).
pub fn has_hidden_link(message: &Message) -> bool {
    shown(message)
        .iter()
        .any(|(_, entities)| entities.iter().any(|e| e["type"] == "text_link"))
        || (!super::sender::automatic_forward(message) && link_buttons(message))
}
/// Buttons under the message that open a link.
fn link_buttons(message: &Message) -> bool {
    message
        .extra
        .get("reply_markup")
        .and_then(|markup| markup.get("inline_keyboard"))
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_array)
        .flatten()
        .any(|button| {
            ["url", "login_url", "web_app"]
                .iter()
                .any(|key| button.get(*key).is_some())
        })
}
/// Emoji shown as pictures even without a variation selector, outside the
/// blocks `emoji_in` takes whole (⌚⌛⏩–⏬⏰⏳◽◾⬛⬜⭐⭕).
const EMOJI_PRESENTATION: [(u32, u32); 8] = [
    (0x231A, 0x231B),
    (0x23E9, 0x23EC),
    (0x23F0, 0x23F0),
    (0x23F3, 0x23F3),
    (0x25FD, 0x25FE),
    (0x2B1B, 0x2B1C),
    (0x2B50, 0x2B50),
    (0x2B55, 0x2B55),
];
/// Characters that are emoji when followed by U+FE0F (as emoji keyboards
/// send them: ⬆️ ▶️ ©️ ‼️ ↩️ ⏱️ ㊙️…), text otherwise.
const EMOJI_WITH_SELECTOR: [(u32, u32); 24] = [
    (0x00A9, 0x00A9),
    (0x00AE, 0x00AE),
    (0x203C, 0x203C),
    (0x2049, 0x2049),
    (0x2122, 0x2122),
    (0x2139, 0x2139),
    (0x2194, 0x2199),
    (0x21A9, 0x21AA),
    (0x2328, 0x2328),
    (0x23CF, 0x23CF),
    (0x23ED, 0x23EF),
    (0x23F1, 0x23F2),
    (0x23F8, 0x23FA),
    (0x24C2, 0x24C2),
    (0x25AA, 0x25AB),
    (0x25B6, 0x25B6),
    (0x25C0, 0x25C0),
    (0x25FB, 0x25FC),
    (0x2934, 0x2935),
    (0x2B05, 0x2B07),
    (0x3030, 0x3030),
    (0x303D, 0x303D),
    (0x3297, 0x3297),
    (0x3299, 0x3299),
];
fn within(ranges: &[(u32, u32)], c: char) -> bool {
    ranges
        .iter()
        .any(|(low, high)| (*low..=*high).contains(&(c as u32)))
}
/// Whether the text holds an ordinary emoji character (09-29 R53: the blocks
/// left out before, ⭐ ⌛ ⏰ ⬆️ among them, are counted too).
pub fn emoji_in(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    chars.iter().enumerate().any(|(i, &c)| {
        matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF)
            || within(&EMOJI_PRESENTATION, c)
            // A keycap (1️⃣ #️⃣) ends with U+20E3.
            || c == '\u{20E3}'
            || (within(&EMOJI_WITH_SELECTOR, c) && chars.get(i + 1) == Some(&'\u{FE0F}'))
    })
}
/// Custom (premium) emoji entities, ordinary emoji characters, or an
/// animated dice (🎲🎯🏀⚽🎳🎰, 09-29). Ordinary emoji count too: custom sets
/// can carry promotional artwork.
pub fn has_emoji(message: &Message) -> bool {
    message.extra.contains_key("dice")
        || message.marks().iter().any(|e| e["type"] == "custom_emoji")
        || emoji_in(&message.text())
}
pub fn cleanup_reason(message: &Message, settings: &CleanupSettings) -> Option<&'static str> {
    // The master switch off: every item rests (its setting stays).
    if !settings.enabled {
        return None;
    }
    let media = message.media().map(|(kind, _)| kind);
    // 「屏蔽媒體」: pictures and moving pictures alike (a video always arrives
    // as MP4 and a GIF as an MP4 animation, 09-26), and a photo or video
    // sent as a file (09-29).
    if settings.photos
        && (matches!(media, Some("photo" | "video" | "animation" | "video_note"))
            || message.file_media().is_some())
    {
        return Some("media");
    }
    if settings.stickers && media == Some("sticker") {
        return Some("sticker");
    }
    if let Some(reason) = cleanup_link_reason(message, settings) {
        return Some(reason);
    }
    if settings.emoji && has_emoji(message) {
        return Some("emoji");
    }
    None
}

/// The two link items of [`cleanup_reason`] alone: what an administrator's
/// message is looked at for while 管理員的連結也刪除 is on (10-19), whatever
/// media it carries.
pub fn cleanup_link_reason(message: &Message, settings: &CleanupSettings) -> Option<&'static str> {
    if !settings.enabled {
        return None;
    }
    if settings.hidden_links && has_hidden_link(message) {
        return Some("hidden_link");
    }
    if settings.links && has_link(message) {
        return Some("link");
    }
    None
}

/// Reply-based moderation words; warnings are counted per member and turn into a
/// ban at the limit.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct WarnSettings {
    pub enabled: bool,
    pub warn_word: String,
    pub ban_word: String,
    pub limit: i64,
    /// Reply word that lifts a mute (09-27, from the 哈士奇 bot).
    pub unmute_word: String,
    /// 禁N (09-30, the user: 「禁100」 mutes for 100 minutes): `mute_word`
    /// and a number of minutes, replying to a member, mutes them. Heard
    /// while reply moderation is on, as 警告, 封 and 解.
    pub mute_word: String,
    /// 咬他: for `bite_minutes`, every message of the member replied to gets a
    /// teasing reply. Off unless switched on.
    pub bite: bool,
    pub bite_word: String,
    pub bite_minutes: i64,
    /// Days a warning counts (09-28; 30 unless the group chose otherwise); 0
    /// keeps every warning until the count is cleared. Shared by the
    /// automatic modules' warn-first policies.
    pub expire_days: i64,
    /// 撤销警告 (09-28): an administrator, or a member of the owner's
    /// moderator list, replies with `revoke_word` to take one warning back.
    /// Off unless switched on; 撤銷警告 in Traditional script is the word too.
    pub revoke: bool,
    pub revoke_word: String,
    /// 警告次数 (09-28): a member sends `count_word` to see their own count;
    /// an administrator replying with it sees the member's. Off unless
    /// switched on; either script is the word.
    pub count: bool,
    pub count_word: String,
    /// Seconds the group's notices of a moderator's action (warned, banned,
    /// muted for how long, by reply word or by command) stay before they
    /// delete themselves (09-30, the user: five minutes to begin with); 0
    /// keeps them. The automatic modules' notices keep their own setting.
    pub notice_after: i64,
}
impl WarnSettings {
    /// Whether `text` is `word`, in either script (撤銷警告 is 撤销警告).
    pub fn says(text: &str, word: &str) -> bool {
        let fold = |text: &str| crate::bot::lang::fold(text.trim());
        !word.trim().is_empty() && fold(text) == fold(word)
    }
    /// 禁N: the minutes `text` asks for, when it is `mute_word` and then a
    /// whole number (spaces between, full-width digits and either script
    /// allowed); a number too large for any mute reads as the largest.
    pub fn mute_minutes(&self, text: &str) -> Option<i64> {
        let fold = |text: &str| crate::bot::lang::fold(text.trim());
        let word = fold(&self.mute_word);
        if word.is_empty() {
            return None;
        }
        let text = fold(text);
        let digits = text.strip_prefix(word.as_str())?.trim();
        if digits.is_empty() {
            return None;
        }
        digits.chars().try_fold(0i64, |minutes, c| {
            let digit = match c {
                '0'..='9' => c as i64 - '0' as i64,
                '０'..='９' => c as i64 - '０' as i64,
                _ => return None,
            };
            Some(minutes.saturating_mul(10).saturating_add(digit))
        })
    }
}
impl Default for WarnSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            warn_word: "警告".into(),
            ban_word: "封".into(),
            limit: 3,
            unmute_word: "解".into(),
            mute_word: "禁".into(),
            bite: false,
            bite_word: "咬他".into(),
            bite_minutes: 5,
            expire_days: 30,
            revoke: false,
            revoke_word: "撤销警告".into(),
            count: false,
            count_word: "警告次数".into(),
            notice_after: 300,
        }
    }
}
