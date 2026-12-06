//! Advertising on the start screen (09-26, owner request): the sponsor lines
//! and the help-channel button are managed inside the bot by its owners
//! (GOUER_OWNER_USERS) with the private command /ads. They are stored per bot
//! (tenant-wide settings under chat 0, which no group or private chat uses) and
//! every start screen shows the change at once. The help channel (09-28, the
//! owner's 帮助频道, where the bot's updates and maintenance are announced) is
//! what was the official channel; its button's name can be the owner's own.
//!
//! 群內廣告 (09-28): the page also sets an ad of its own for groups (text with
//! up to six link buttons), the groups it goes to and its switch; putting it
//! there and keeping it pinned is content::groupad's.
//!
//! 首頁文案 (10-04, the 業主: 首頁那段話要能改來放文字廣告，要能放圖片、能 @):
//! the start screen's own text and picture, each set apart here. The text
//! keeps the formatting it was sent with and may place its reader
//! (`{AT}`, `{MENTION}`, `{NAME}`); either left unset is the built-in one.
use super::{api::ApiError, engine::Engine, lang, settings, standing, ui};
use crate::{
    content::groupad::{
        self, CANNOT_SEND, CAPPED, NO_PIN, PIN_REFUSED, REFUSED, Rights, UNCERTAIN,
    },
    db::Database,
    model::{Callback, Effect, Message, Scope, User},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// At most this many sponsor lines on the start screen.
pub const MAX_SPONSORS: usize = 5;
/// Longest sponsor text, in characters.
pub const MAX_TEXT: usize = 60;
/// Longest name of the help channel's button, in characters.
pub const MAX_LABEL: usize = 24;
/// Longest group ad text, in characters.
pub const MAX_AD_TEXT: usize = 1000;
/// At most this many link buttons under the group ad.
pub const MAX_AD_BUTTONS: usize = 6;
/// Longest group ad button text, in characters.
pub const MAX_AD_BUTTON_TEXT: usize = 24;
/// Groups per page of the group ad's group list.
pub const GROUPS_PER_PAGE: usize = 20;
/// Groups with a problem named one by one on the /ads page; more are counted.
const LISTED_PROBLEMS: usize = 10;
/// Longest start-screen text of the owners' own (UTF-16 units, as the
/// platform counts): under a picture it is a caption, the platform's 1024
/// less room for the sponsors' block and the reader's name.
pub const MAX_HOME_CAPTION: usize = 600;
/// …and with no picture, a message's 4096 less the same room.
pub const MAX_HOME_TEXT: usize = 3000;
/// What the start screen's picture may be: what shows a caption under it.
pub const HOME_MEDIA: [&str; 3] = ["photo", "video", "animation"];
const MODULE: &str = "ads";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sponsor {
    pub text: String,
    pub url: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ads {
    pub sponsors: Vec<Sponsor>,
    /// The help channel's link (the field keeps its 09-26 name); empty hides
    /// the button.
    pub official: String,
    /// The help channel button's name; empty is the default (帮助频道).
    pub official_label: String,
    /// 群內廣告: the ad for groups.
    pub group_ad: GroupAd,
    /// The groups the owners ticked for it.
    pub group_ad_chats: Vec<i64>,
    /// 首頁文案 (10-04): the start screen's own text and picture. Left out
    /// of what is stored while neither is set, so ads saved before read
    /// and store as they did.
    #[serde(skip_serializing_if = "HomeText::is_empty")]
    pub home: HomeText,
    /// 平台廣告 (10-10): whether the clones take what this bot shows. Read
    /// on the deployment's own bot only; left out of what is stored while
    /// both are off, so ads saved before read and store as they did.
    #[serde(skip_serializing_if = "Platform::is_off")]
    pub platform: Platform,
}
/// 平台廣告 (10-10, the user: 「主機器人設一次『平台廣告』全部克隆自動帶上」;
/// 「這個廣告投放能力是原委者的權限」): 原委者 sets the advertising once, on
/// the deployment's own bot, and every clone carries it (`effective`). Both
/// start off: whether a paid clone carries advertising at all is the
/// owner's to decide, and until then none does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Platform {
    /// The start screen: the sponsors, the help channel and the text.
    pub home: bool,
    /// 群內廣告, in every group a clone serves.
    pub groups: bool,
}
impl Platform {
    pub fn is_off(&self) -> bool {
        !self.home && !self.groups
    }
}
/// 首頁文案 (10-04): the owners' own start screen. The text replaces the
/// built-in greeting, with the formatting it was sent with (bold, links,
/// @names, member emoji) and its reader where `{AT}`, `{MENTION}` or
/// `{NAME}` stands; the picture heads the screen. Each on its own: one left
/// empty is as built in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HomeText {
    pub text: String,
    /// The text's formatting as the owner sent it.
    pub entities: Vec<Value>,
    /// One of [`HOME_MEDIA`]; empty with no picture.
    pub media_kind: String,
    pub file_id: String,
}
impl HomeText {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.file_id.is_empty()
    }
    /// A picture the start screen can show: one of [`HOME_MEDIA`] with its
    /// file.
    pub fn media(&self) -> Option<(&str, &str)> {
        (!self.file_id.is_empty() && HOME_MEDIA.contains(&self.media_kind.as_str()))
            .then_some((self.media_kind.as_str(), self.file_id.as_str()))
    }
    /// The longest text that fits: under a picture, or alone.
    pub fn text_limit(with_media: bool) -> usize {
        if with_media {
            MAX_HOME_CAPTION
        } else {
            MAX_HOME_TEXT
        }
    }
}
/// 群內廣告 (09-28): one message the bot keeps pinned in the ticked groups.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupAd {
    /// Off until the owners switch it on (new features start off).
    pub enabled: bool,
    pub text: String,
    /// The text's formatting (bold, links…) as the owner sent it.
    pub entities: Vec<Value>,
    /// Link buttons, one a row.
    pub buttons: Vec<Sponsor>,
    /// 自動刪除 (10-04): seconds after it is posted that the ad is taken out
    /// of a group; 0 leaves it there. Left out of what is stored while 0, as
    /// `repeat_every` is, so ads saved before read and store as they did.
    #[serde(skip_serializing_if = "is_zero")]
    pub delete_after: i64,
    /// 下次發送 (10-04): seconds after it is posted that a fresh one takes
    /// its place (the old one is taken out first); 0 posts it once.
    #[serde(skip_serializing_if = "is_zero")]
    pub repeat_every: i64,
}
fn is_zero(seconds: &i64) -> bool {
    *seconds == 0
}
impl GroupAd {
    /// Switched on with a text: it goes to the ticked groups.
    pub fn ready(&self) -> bool {
        self.enabled && !self.text.is_empty()
    }
    /// How long a posted ad stays, in seconds: until it is deleted or a
    /// fresh one is due, whichever comes first. `None`: it stays.
    pub fn life(&self) -> Option<i64> {
        [self.delete_after, self.repeat_every]
            .into_iter()
            .filter(|seconds| *seconds > 0)
            .min()
    }
}
/// 自動刪除 and 下次發送 as typed: 1 minute to 30 days.
pub const MIN_AD_TIME: i64 = 60;
pub const MAX_AD_TIME: i64 = 30 * 86400;
/// A time typed for the group ad (see `settings::parse_duration`), within
/// [`MIN_AD_TIME`] and [`MAX_AD_TIME`].
fn parse_ad_time(text: &str) -> Result<i64> {
    match settings::parse_duration(text) {
        Some(seconds) if (MIN_AD_TIME..=MAX_AD_TIME).contains(&seconds) => Ok(seconds),
        _ => {
            bail!("請輸入 1 分鐘至 30 天之間的時間，例如 30分、2小時、1小時30分，或直接輸入秒數。")
        }
    }
}
/// A time to the second, as the settings pages write it: 「2 小時」,
/// 「1 分 30 秒」, 「3 天」.
fn span(language: &str, seconds: i64) -> String {
    let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
    if seconds > 0 && seconds % 86400 == 0 {
        return format!("{} {}", seconds / 86400, t("天", "天", "d"));
    }
    let (h, m, s) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    let mut parts = vec![];
    if h > 0 {
        parts.push(format!("{h} {}", t("小時", "小时", "h")));
    }
    if m > 0 {
        parts.push(format!("{m} {}", t("分", "分", "m")));
    }
    if s > 0 {
        parts.push(format!("{s} {}", t("秒", "秒", "s")));
    }
    parts.join(" ")
}
fn scope(tenant: &str) -> Scope {
    Scope {
        tenant: tenant.into(),
        chat: 0,
    }
}
pub async fn load(db: &Database, tenant: &str) -> Result<Ads> {
    db.settings(&scope(tenant), MODULE).await
}
/// The bot a clone was made on, whose ads it carries: the one its own
/// description names (`clones::Meta::main`), else the deployment's own
/// (TENANT_ID, as `config` reads it).
pub async fn main_of(db: &Database, clone: &str) -> Result<String> {
    let main = crate::payments::clones::meta(db, clone).await?.main;
    Ok(if main.is_empty() {
        crate::config::optional("TENANT_ID").unwrap_or_else(|| "main".into())
    } else {
        main
    })
}
/// 平台廣告 as the bot a clone was made on has it switched, with that
/// bot's ads; `None` where nothing is carried: both switches off, or a bot
/// that is no clone, which has nobody's ads to carry.
pub async fn platform(db: &Database, tenant: &str) -> Result<Option<(Ads, Platform)>> {
    if db.clone_buyer(tenant).await?.is_none() {
        return Ok(None);
    }
    let main = load(db, &main_of(db, tenant).await?).await?;
    let switches = main.platform;
    Ok((!switches.is_off()).then_some((main, switches)))
}
/// What `tenant`'s bot shows: its own ads, and on a clone, where 原委者
/// switched 平台廣告 on, the deployment's own for whatever the clone has
/// none of. What a clone was given of its own always stands (「每台克隆仍可
/// 個別覆蓋」): its sponsors, its help channel, its start text, its group ad
/// (a clone's own ad, even switched off, keeps the platform's out of its
/// groups). The start picture is never carried: the platform keeps a
/// picture per bot. The platform's group ad goes to every group the clone
/// serves.
pub async fn effective(db: &Database, tenant: &str) -> Result<Ads> {
    let mut ads = load(db, tenant).await?;
    let Some((main, switches)) = platform(db, tenant).await? else {
        return Ok(ads);
    };
    if switches.home {
        if ads.sponsors.is_empty() {
            ads.sponsors = main.sponsors;
        }
        if ads.official.trim().is_empty() {
            ads.official = main.official;
            ads.official_label = main.official_label;
        }
        if ads.home.text.trim().is_empty() {
            ads.home.text = main.home.text;
            ads.home.entities = main.home.entities;
        }
    }
    if switches.groups && ads.group_ad.text.is_empty() {
        ads.group_ad = main.group_ad;
        ads.group_ad_chats = groupad::groups(db, tenant)
            .await?
            .into_iter()
            .map(|(chat, _)| chat)
            .collect();
    }
    Ok(ads)
}
/// The ads with their settings revision.
pub async fn snapshot(db: &Database, tenant: &str) -> Result<(Ads, i64)> {
    db.settings_snapshot(&scope(tenant), MODULE).await
}
/// Written as a link: https:// or tg://, no spaces or quotes.
fn link_shaped(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("tg://"))
        && url.len() > "tg://".len()
        && url.len() <= 512
        && !url.contains(char::is_whitespace)
        && !url.contains(['"', '<', '>'])
}
/// Links the start screen, the help channel and group ads may carry: written
/// as a link, and with a host the platform takes (09-29: 「https://」 alone
/// was stored and the start screen then could not be sent): an `https://`
/// link's host has a dot and no empty part, a `tg://` link names what it
/// opens (tg://resolve…, tg://join…).
pub fn is_link(url: &str) -> bool {
    if !link_shaped(url) {
        return false;
    }
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or("");
    match parsed.scheme() {
        "https" => host.contains('.') && host.split('.').all(|label| !label.is_empty()),
        "tg" => !host.is_empty(),
        _ => false,
    }
}
/// A link a group ad's button may carry: an [`is_link`] other than a
/// user's profile (tg://user, which that user's privacy settings may refuse).
pub fn is_ad_link(url: &str) -> bool {
    is_link(url) && !url.to_ascii_lowercase().starts_with("tg://user")
}
/// `url` as a link, or why it cannot be one.
fn check_link(url: &str) -> Result<()> {
    if !link_shaped(url) {
        bail!("網址需以 https:// 或 tg:// 開頭，且不能有空白。");
    }
    if !is_link(url) {
        bail!("網址不完整：https:// 後面要有網域，例如 https://example.com。");
    }
    Ok(())
}
/// A list of people from the deployment's settings (GOUER_OWNER_USERS and
/// the like, `standing`): comma-separated user ids. A malformed list counts
/// as none, so a typo never hands a page to someone else.
pub fn parse_owners(text: &str) -> Vec<i64> {
    let parsed: Option<Vec<i64>> = text
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<i64>().ok().filter(|id| *id > 0))
        .collect();
    parsed.unwrap_or_default()
}
/// A sponsor from a message: `文字 | 網址`, text and link on two lines, text
/// followed by the link, or text that carries the link itself (a hyperlink).
pub fn parse_sponsor(message: &Message) -> Result<Sponsor> {
    let text = message.text();
    let linked: Vec<&Value> = message
        .entities
        .iter()
        .filter(|e| e["type"] == "text_link")
        .collect();
    let (label, url) = if let [entity] = linked.as_slice() {
        (
            text.trim().to_owned(),
            entity["url"].as_str().unwrap_or("").trim().to_owned(),
        )
    } else if let Some((label, url)) = text.split_once(['|', '｜']) {
        (label.trim().to_owned(), url.trim().to_owned())
    } else if let Some((label, url)) = text.trim().rsplit_once(char::is_whitespace) {
        (label.trim().to_owned(), url.trim().to_owned())
    } else {
        bail!("贊助商格式：文字 | https://網址。");
    };
    if label.is_empty() || label.chars().count() > MAX_TEXT || label.contains('\n') {
        bail!("贊助商文字需為 1 至 60 字的一行。");
    }
    check_link(&url)?;
    Ok(Sponsor { text: label, url })
}
/// The help channel: a link, or `@name` for its public link.
pub fn parse_official(text: &str) -> Result<String> {
    let text = text.trim();
    let url = match text.strip_prefix('@') {
        Some(name)
            if (4..=32).contains(&name.len())
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') =>
        {
            format!("https://t.me/{name}")
        }
        _ => text.to_owned(),
    };
    check_link(&url)?;
    Ok(url)
}
/// Whether a stored or typed name fits the help channel's button: one line of
/// 1 to [`MAX_LABEL`] characters.
pub fn is_label(label: &str) -> bool {
    (1..=MAX_LABEL).contains(&label.chars().count()) && !label.contains('\n')
}
/// The help channel button's name from a message; 「-」 is the default name
/// again (stored empty).
pub fn parse_label(text: &str) -> Result<String> {
    let label = text.trim();
    if label == "-" {
        return Ok(String::new());
    }
    if label.contains('\n') {
        bail!("按鈕名稱只能一行，不能換行。");
    }
    if !is_label(label) {
        bail!("按鈕名稱需為 1 至 24 字。");
    }
    Ok(label.to_owned())
}
/// The start screen's text from a message, with the formatting it was sent
/// with: text only, up to what fits (`with_media`: under the picture that is
/// set); 「-」 is the built-in text again (empty).
pub fn parse_home_text(message: &Message, with_media: bool) -> Result<(String, Vec<Value>)> {
    let Some(text) = message.text.clone().filter(|_| message.media().is_none()) else {
        bail!("首頁文字只能是文字訊息；圖片請用「首頁圖片」。");
    };
    if text.trim() == "-" {
        return Ok((String::new(), vec![]));
    }
    check_home_text(&text, with_media)?;
    Ok((text, message.entities.clone()))
}
/// Whether a start-screen text fits: not blank, and within the limit that
/// goes with (or without) a picture.
fn check_home_text(text: &str, with_media: bool) -> Result<()> {
    if text.trim().is_empty() {
        bail!("首頁文字不能是空白；傳「-」恢復預設文字。");
    }
    if text.encode_utf16().count() > HomeText::text_limit(with_media) {
        if with_media {
            bail!(
                "首頁文字太長：帶圖片時最多 600 字；請改短，或先移除首頁圖片（不帶圖片最多 3000 字）。"
            );
        }
        bail!("首頁文字太長：最多 3000 字。");
    }
    Ok(())
}
/// What a message sets as the start screen's picture.
pub enum HomeMedia {
    /// 「-」: the picture goes.
    Remove,
    /// A photo, a video or a GIF: its kind and file, and the caption sent
    /// with it (with its formatting), which becomes the text.
    Set {
        kind: String,
        file_id: String,
        caption: Option<(String, Vec<Value>)>,
    },
}
/// The start screen's picture from a message: a photo, a video or a GIF
/// ([`HOME_MEDIA`]); 「-」 removes it. A caption sent with it becomes the
/// text, as a scheduled post's or the welcome's does; `text` is the text set
/// now, which has to fit under a picture when no caption replaces it.
pub fn parse_home_media(message: &Message, text: &str) -> Result<HomeMedia> {
    let Some((kind, file_id)) = message.media() else {
        if message.text.as_deref().map(str::trim) == Some("-") {
            return Ok(HomeMedia::Remove);
        }
        bail!("首頁圖片請傳送一張圖片、影片或動圖；傳「-」移除。");
    };
    if !HOME_MEDIA.contains(&kind) {
        bail!("首頁圖片請傳送一張圖片、影片或動圖；傳「-」移除。");
    }
    let caption = match message.caption.as_deref() {
        Some(caption) if !caption.trim().is_empty() => {
            check_home_text(caption, true)?;
            Some((caption.to_owned(), message.caption_entities.clone()))
        }
        _ => None,
    };
    if caption.is_none() && text.encode_utf16().count() > MAX_HOME_CAPTION {
        bail!("目前的首頁文字超過 600 字，帶圖片時放不下；請先把首頁文字改短。");
    }
    Ok(HomeMedia::Set {
        kind: kind.to_owned(),
        file_id,
        caption,
    })
}
/// The help channel button's name as the /ads page shows it: the owner's, or
/// the default one marked as such.
fn label_shown(ads: &Ads, language: &str) -> String {
    if ads.official_label.is_empty() {
        format!(
            "{}{}",
            ui::text(language, "official_channel"),
            lang::choose(language, "（預設）", "（默认）", " (default)")
        )
    } else {
        lang::escape_html(&ads.official_label)
    }
}
/// The start screen's text as the /ads page shows it: the built-in one, or
/// the owners' own by its length.
fn home_text_shown(home: &HomeText, language: &str) -> String {
    if home.text.is_empty() {
        lang::choose(language, "預設", "默认", "built in").to_owned()
    } else {
        lang::choose(
            language,
            "自訂（{n} 字）",
            "自定义（{n} 字）",
            "your own ({n} characters)",
        )
        .replace("{n}", &home.text.encode_utf16().count().to_string())
    }
}
/// The start screen's picture as the /ads page shows it.
fn home_media_shown(home: &HomeText, language: &str) -> String {
    match home.media() {
        None => lang::choose(language, "未設定", "未设置", "none").to_owned(),
        Some((kind, _)) => format!(
            "{}（{}）",
            lang::choose(language, "已設定", "已设置", "set"),
            match kind {
                "video" => lang::choose(language, "影片", "视频", "video"),
                "animation" => lang::choose(language, "動圖", "动图", "GIF"),
                _ => lang::choose(language, "圖片", "图片", "photo"),
            }
        ),
    }
}
/// The group ad's text from a message, with the formatting it was sent with:
/// 1 to [`MAX_AD_TEXT`] characters of text only; 「-」 clears it. Custom
/// emoji are left as their plain emoji (the bot may not be allowed them).
pub fn parse_ad_text(message: &Message) -> Result<(String, Vec<Value>)> {
    let Some(text) = message.text.clone().filter(|_| message.media().is_none()) else {
        bail!("群內廣告只能是文字訊息。");
    };
    if text.trim() == "-" {
        return Ok((String::new(), vec![]));
    }
    if text.trim().is_empty() || text.chars().count() > MAX_AD_TEXT {
        bail!("群內廣告文字需為 1 至 1000 字；傳「-」清除。");
    }
    let entities = message
        .entities
        .iter()
        .filter(|e| e["type"] != "custom_emoji")
        .cloned()
        .collect();
    Ok((text, entities))
}
/// The group ad's buttons, one a line as `文字 | https://網址` (or text, a
/// space and the link); 「-」 clears them.
pub fn parse_ad_buttons(text: &str) -> Result<Vec<Sponsor>> {
    let text = text.trim();
    if text == "-" {
        return Ok(vec![]);
    }
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        bail!("廣告按鈕格式：每行一個「文字 | https://網址」。");
    }
    if lines.len() > MAX_AD_BUTTONS {
        bail!("群內廣告按鈕最多 6 個。");
    }
    lines
        .into_iter()
        .map(|line| {
            let Some((label, url)) = line
                .split_once(['|', '｜'])
                .or_else(|| line.rsplit_once(char::is_whitespace))
            else {
                bail!("廣告按鈕格式：每行一個「文字 | https://網址」。");
            };
            let (label, url) = (label.trim(), url.trim());
            if label.is_empty() || label.chars().count() > MAX_AD_BUTTON_TEXT {
                bail!("廣告按鈕文字需為 1 至 24 字。");
            }
            if !link_shaped(url) {
                bail!("網址需以 https:// 或 tg:// 開頭，且不能有空白。");
            }
            if !is_ad_link(url) {
                bail!(
                    "按鈕網址不完整：https:// 後面要有網域（例如 https://example.com）；不能用 tg://user 連結。"
                );
            }
            Ok(Sponsor {
                text: label.to_owned(),
                url: url.to_owned(),
            })
        })
        .collect()
}
/// A group's mark on /ads, in words.
fn problem_text(language: &str, problem: &str) -> &'static str {
    let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
    match problem {
        NO_PIN => t(
            "缺置頂權限（照樣發，不置頂；被刪不會補回）",
            "缺置顶权限（照样发，不置顶；被删不会补回）",
            "cannot pin (sent unpinned; not put back if deleted)",
        ),
        PIN_REFUSED => t(
            "置頂被平台拒絕（照樣發，之後再試置頂；被刪不會補回）",
            "置顶被平台拒绝（照样发，之后再试置顶；被删不会补回）",
            "pin refused by the platform (sent unpinned, the pin is tried again; not put back if deleted)",
        ),
        CANNOT_SEND => t(
            "無法發送（機器人被踢出、被禁言或不能發言）",
            "无法发送（机器人被踢出、被禁言或不能发言）",
            "cannot post (the bot was removed, muted or may not post)",
        ),
        REFUSED => t(
            "平台拒收（請檢查廣告內容與按鈕網址，或機器人在群裡的發言權限）",
            "平台拒收（请检查广告内容与按钮网址，或机器人在群里的发言权限）",
            "refused by the platform (check the ad's text and button links, or the bot's right to post there)",
        ),
        UNCERTAIN => t(
            "結果不明，已暫停：請到群裡確認廣告（多的請刪掉），再到「投放群組」取消勾選、重新勾選",
            "结果不明，已暂停：请到群里确认广告（多的请删掉），再到「投放群组」取消勾选、重新勾选",
            "outcome unknown, paused: check the ad in the group (delete any extra copy), then untick and tick the group again under Groups",
        ),
        _ => t(
            "今天已補回 6 次，明天再補",
            "今天已补回 6 次，明天再补",
            "put back 6 times today; again tomorrow",
        ),
    }
}

impl Engine {
    /// `/ads`: the owners' private page. Anyone else is told it is theirs only.
    pub(super) async fn ads_command(
        &self,
        message: &Message,
        user: &User,
        language: &str,
        at: i64,
    ) -> Result<Vec<Effect>> {
        if message.chat.kind != "private" || message.chat.id != user.id {
            return Ok(vec![]);
        }
        if !standing::is_principal(user.id) {
            bail!("此指令只限業主使用。");
        }
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        Ok(vec![self.ads_page(user.id, language, at).await?])
    }
    async fn ads_page(&self, destination: i64, language: &str, at: i64) -> Result<Effect> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let (ads, revision): (Ads, i64) = self
            .db
            .settings_snapshot(&scope(&self.tenant), MODULE)
            .await?;
        let lines: Vec<String> = ads
            .sponsors
            .iter()
            .enumerate()
            .map(|(i, s)| {
                format!(
                    "{}. 🏅 <a href=\"{}\">{}</a>",
                    i + 1,
                    lang::escape_html(&s.url),
                    lang::escape_html(&s.text)
                )
            })
            .collect();
        let text = format!(
            "{} <b>{}</b>\n\n{}\n\n{} ({}/{MAX_SPONSORS}):\n{}\n\n{}: {}\n{}: {}\n{}: {}\n{}: {}",
            super::emoji::text("ads"),
            t("廣告管理", "广告管理", "Advertising"),
            t(
                "首頁的文字與圖片、「我們的贊助商」與最下面的「幫助頻道」按鈕（設了連結才出現，名稱可自訂）。改完立即生效，所有人的首頁都會看到。",
                "首页的文字与图片、「我们的赞助商」与最下面的「帮助频道」按钮（设置了链接才出现，名称可自定义）。改完立即生效，所有人的首页都会看到。",
                "The start screen's text and picture, its sponsors and, at the bottom, the help channel button (shown once its link is set; its name is yours to choose). Changes show on everyone's start screen at once.",
            ),
            t("贊助商", "赞助商", "Sponsors"),
            ads.sponsors.len(),
            if lines.is_empty() {
                t("（尚未設定）", "（尚未设置）", "(none)").to_owned()
            } else {
                lines.join("\n")
            },
            t("幫助頻道", "帮助频道", "Help channel"),
            if ads.official.is_empty() {
                "-".to_owned()
            } else {
                lang::escape_html(&ads.official)
            },
            t("按鈕名稱", "按钮名称", "Button name"),
            label_shown(&ads, language),
            // 首頁文案 (10-04).
            t("首頁文字", "首页文字", "Start text"),
            home_text_shown(&ads.home, language),
            t("首頁圖片", "首页图片", "Start picture"),
            home_media_shown(&ads.home, language),
        );
        let text = format!(
            "{text}\n\n{}",
            self.group_ad_section(&ads, language, at).await?
        );
        // 平台廣告 (10-10): its switches on the deployment's own bot; on a
        // clone, what it carries of that bot's.
        let clone = self.db.clone_buyer(&self.tenant).await?.is_some();
        let text = if clone {
            let carried = load(&self.db, &main_of(&self.db, &self.tenant).await?)
                .await?
                .platform;
            format!(
                "{text}\n\n🧬 <b>{}</b>\n{}\n{}: {}／{}: {}",
                t("平台廣告", "平台广告", "Platform advertising"),
                t(
                    "這台是克隆機器人：上面沒設的項目，沿用主機器人的（首頁圖片除外）；這裡設了，那一項就以這台自己的為準。群內廣告只要這裡有填內容，就只看這台自己的開關與勾選的群。買家看不到這一頁。",
                    "这台是克隆机器人：上面没设的项目，沿用主机器人的（首页图片除外）；这里设了，那一项就以这台自己的为准。群内广告只要这里有填内容，就只看这台自己的开关与勾选的群。买家看不到这一页。",
                    "This bot is a clone: whatever is not set above is taken from the main bot (the start picture aside); what is set here stands for this clone. Once a group ad's text is set here, only this clone's own switch and ticked groups count. Its buyer does not see this page.",
                ),
                t("首頁", "首页", "Start screen"),
                ui::state(language, carried.home),
                t("群內廣告", "群内广告", "Group ad"),
                ui::state(language, carried.groups),
            )
        } else {
            format!(
                "{text}\n\n🧬 <b>{}</b>\n{}\n{}: {}\n{}: {}",
                t(
                    "平台廣告（克隆機器人）",
                    "平台广告（克隆机器人）",
                    "Platform advertising (clones)"
                ),
                t(
                    "開啟後，每台克隆機器人都帶上這裡設的廣告，買家看不到也關不掉。首頁：贊助商、幫助頻道、首頁文字（圖片不帶，Telegram 的圖片每台機器人各自保存）。群內廣告：發到每台克隆服務的所有群，約半小時內跟上這裡的修改。某一台克隆要不一樣，到那台克隆私聊 /ads 另外設定。",
                    "开启后，每台克隆机器人都带上这里设的广告，买家看不到也关不掉。首页：赞助商、帮助频道、首页文字（图片不带，Telegram 的图片每台机器人各自保存）。群内广告：发到每台克隆服务的所有群，约半小时内跟上这里的修改。某一台克隆要不一样，到那台克隆私聊 /ads 另外设置。",
                    "Once on, every clone carries the advertising set here; its buyer neither sees nor switches it. Start screen: the sponsors, the help channel and the start text (not the picture: the platform keeps pictures per bot). Group ad: posted in every group a clone serves, following a change here within about half an hour. For one clone to differ, set it with /ads in that clone's private chat.",
                ),
                t("克隆的首頁", "克隆的首页", "Clones' start screen"),
                ui::state(language, ads.platform.home),
                t("克隆的群內廣告", "克隆的群内广告", "Clones' group ad"),
                ui::state(language, ads.platform.groups),
            )
        };
        let mut rows = vec![];
        for (i, sponsor) in ads.sponsors.iter().enumerate() {
            let mut row = vec![ui::button(
                format!("✏️ {}. {}", i + 1, ui::short(&sponsor.text, 18)),
                format!("ads:{revision}:edit:{i}"),
            )];
            if i > 0 {
                row.push(ui::button("⬆", format!("ads:{revision}:up:{i}")));
            }
            row.push(ui::button("🗑", format!("ads:{revision}:del:{i}")));
            rows.push(row);
        }
        if ads.sponsors.len() < MAX_SPONSORS {
            rows.push(vec![ui::button(
                format!("⊕ {}", t("新增贊助商", "新增赞助商", "Add sponsor")),
                format!("ads:{revision}:add:0"),
            )]);
        }
        let mut official = vec![ui::button(
            format!(
                "📣 {}",
                if ads.official.is_empty() {
                    t("設定幫助頻道", "设置帮助频道", "Set help channel")
                } else {
                    t("修改幫助頻道", "修改帮助频道", "Change help channel")
                }
            ),
            format!("ads:{revision}:official:0"),
        )];
        if !ads.official.is_empty() {
            official.push(ui::button(
                format!("🗑 {}", t("移除", "移除", "Remove")),
                format!("ads:{revision}:unofficial:0"),
            ));
        }
        rows.push(official);
        rows.push(vec![ui::button(
            format!("✏️ {}", t("按鈕名稱", "按钮名称", "Button name")),
            format!("ads:{revision}:olabel:0"),
        )]);
        // 首頁文案 (10-04): the text and the picture, each on its own.
        rows.push(vec![
            ui::button(
                format!("📝 {}", t("首頁文字", "首页文字", "Start text")),
                format!("ads:{revision}:htext:0"),
            ),
            ui::button(
                format!("🖼 {}", t("首頁圖片", "首页图片", "Start picture")),
                format!("ads:{revision}:hmedia:0"),
            ),
        ]);
        // 群內廣告 (09-28).
        rows.push(vec![
            ui::button(
                format!("✏️ {}", t("廣告內容", "广告内容", "Ad text")),
                format!("ads:{revision}:gtext:0"),
            ),
            ui::button(
                format!("🔗 {}", t("廣告按鈕", "广告按钮", "Ad buttons")),
                format!("ads:{revision}:gbtn:0"),
            ),
        ]);
        rows.push(vec![
            ui::button(
                format!("🏘 {}", t("投放群組", "投放群组", "Groups")),
                format!("ads:{revision}:gchats:0"),
            ),
            if ads.group_ad.enabled {
                ui::button(
                    t("⏸ 關閉群內廣告", "⏸ 关闭群内广告", "⏸ Group ad off"),
                    format!("ads:{revision}:goff:0"),
                )
            } else {
                ui::button(
                    t("✅ 開啟群內廣告", "✅ 开启群内广告", "✅ Group ad on"),
                    format!("ads:{revision}:gon:0"),
                )
            },
        ]);
        // 自動刪除／下次發送 (10-04): 否, or a typed time (shown ticked), as on
        // the settings pages.
        for (label, seconds, off, custom, action) in [
            (
                t("自動刪除", "自动删除", "Auto-delete"),
                ads.group_ad.delete_after,
                "gdel0",
                t("自訂刪除時間", "自定义删除时间", "Custom delete time"),
                "gdel",
            ),
            (
                t("下次發送", "下次发送", "Next post"),
                ads.group_ad.repeat_every,
                "gnext0",
                t(
                    "自訂下次發送時間",
                    "自定义下次发送时间",
                    "Custom next post time",
                ),
                "gnext",
            ),
        ] {
            rows.push(vec![
                ui::button(format!("{label}:"), "noop"),
                ui::button(
                    if seconds == 0 {
                        format!("✅ {}", t("否", "否", "No"))
                    } else {
                        t("否", "否", "No").to_owned()
                    },
                    format!("ads:{revision}:{off}:0"),
                ),
            ]);
            rows.push(vec![ui::button(
                if seconds > 0 {
                    format!(
                        "✅ ✏️ {}（{}）",
                        t("自訂", "自定义", "Custom"),
                        span(language, seconds)
                    )
                } else {
                    format!("✏️ {custom}")
                },
                format!("ads:{revision}:{action}:0"),
            )]);
        }
        if !clone {
            rows.push(vec![
                ui::button(
                    format!(
                        "🧬 {} {}",
                        t("克隆首頁", "克隆首页", "Clones' start"),
                        if ads.platform.home { "✅" } else { "❌" }
                    ),
                    format!("ads:{revision}:phome:0"),
                ),
                ui::button(
                    format!(
                        "🧬 {} {}",
                        t("克隆群內廣告", "克隆群内广告", "Clones' group ad"),
                        if ads.platform.groups { "✅" } else { "❌" }
                    ),
                    format!("ads:{revision}:pgroups:0"),
                ),
            ]);
        }
        rows.push(vec![ui::button(
            format!("🏠 {}", t("看首頁效果", "看首页效果", "View start screen")),
            "home",
        )]);
        let mut effect = ui::menu(destination, text, rows);
        effect.body["link_preview_options"] = json!({"is_disabled": true});
        Ok(effect)
    }
    /// The group ad's part of the /ads page: its switch, text, buttons, how
    /// many groups it goes to, and the groups with a problem.
    async fn group_ad_section(&self, ads: &Ads, language: &str, at: i64) -> Result<String> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let ad = &ads.group_ad;
        let picked: Vec<(i64, String)> = groupad::groups(&self.db, &self.tenant)
            .await?
            .into_iter()
            .filter(|(chat, _)| ads.group_ad_chats.contains(chat) && self.access.chat(*chat))
            .collect();
        let mut lines = vec![
            format!(
                "📌 <b>{}</b>: {}",
                t("群內廣告", "群内广告", "Group ad"),
                ui::state(language, ad.enabled)
            ),
            t(
                "在勾選的群裡發一則廣告並置頂（不通知成員）；改廣告時原地更新，被刪或被取消置頂會自動補回，每群每天最多 6 次。群主不能關。設了自動刪除，到時間就刪掉、不再補回；設了下次發送，到時間刪掉舊的再發一則新的。",
                "在勾选的群里发一条广告并置顶（不通知成员）；改广告时原地更新，被删或被取消置顶会自动补回，每群每天最多 6 次。群主不能关。设了自动删除，到时间就删掉、不再补回；设了下次发送，到时间删掉旧的再发一条新的。",
                "One ad in each ticked group, pinned without notifying members; changes edit it in place, and a deleted or unpinned ad is put back, at most 6 times a group a day. Group owners cannot switch it off. With Auto-delete set it is deleted when its time is up and not put back; with Next post set the old one is deleted and a fresh one posted.",
            )
            .to_owned(),
            format!(
                "{}: {}",
                t("內容", "内容", "Text"),
                if ad.text.is_empty() {
                    t("（尚未設定）", "（尚未设置）", "(none)").to_owned()
                } else {
                    lang::escape_html(&ui::short(&ad.text, 40))
                }
            ),
            format!(
                "{}: {}/{MAX_AD_BUTTONS}",
                t("廣告按鈕", "广告按钮", "Ad buttons"),
                ad.buttons.len()
            ),
            format!(
                "{}: {}",
                t("投放群組", "投放群组", "Groups"),
                t("{n} 個", "{n} 个", "{n}").replace("{n}", &picked.len().to_string())
            ),
            // 自動刪除／下次發送 (10-04).
            format!(
                "{}: {}",
                t("自動刪除", "自动删除", "Auto-delete"),
                if ad.delete_after > 0 {
                    t("發出後 {n}", "发出后 {n}", "{n} after it is posted")
                        .replace("{n}", &span(language, ad.delete_after))
                } else {
                    t("否", "否", "No").to_owned()
                }
            ),
            format!(
                "{}: {}",
                t("下次發送", "下次发送", "Next post"),
                if ad.repeat_every > 0 {
                    t(
                        "發出後 {n} 重新發一則",
                        "发出后 {n} 重新发一条",
                        "a fresh one {n} after it is posted",
                    )
                    .replace("{n}", &span(language, ad.repeat_every))
                } else {
                    t("否", "否", "No").to_owned()
                }
            ),
        ];
        if ad.ready() {
            let problems = groupad::problems(&self.db, &self.tenant, at).await?;
            let marked: Vec<(&String, &String)> = picked
                .iter()
                .filter_map(|(chat, title)| problems.get(chat).map(|p| (title, p)))
                .collect();
            for (title, problem) in marked.iter().take(LISTED_PROBLEMS) {
                lines.push(format!(
                    "⚠️ {}{}{}",
                    lang::escape_html(&ui::short(title, 24)),
                    t("：", "：", ": "),
                    problem_text(language, problem)
                ));
            }
            if marked.len() > LISTED_PROBLEMS {
                lines.push(
                    t(
                        "⚠️ 另有 {n} 個群有問題，見「投放群組」。",
                        "⚠️ 另有 {n} 个群有问题，见「投放群组」。",
                        "⚠️ {n} more groups have a problem; see Groups.",
                    )
                    .replace("{n}", &(marked.len() - LISTED_PROBLEMS).to_string()),
                );
            }
        }
        Ok(lines.join("\n"))
    }
    /// The group ad's group list: the bot's groups, ticked or not, 20 a page,
    /// each marked when the bot cannot pin or post there (asked through the
    /// short-lived member cache) or today's restores are used up.
    async fn group_ad_groups(
        &self,
        destination: i64,
        language: &str,
        page: usize,
        at: i64,
    ) -> Result<Effect> {
        let t = |a: &'static str, b: &'static str, c: &'static str| lang::choose(language, a, b, c);
        let (ads, revision) = snapshot(&self.db, &self.tenant).await?;
        let groups: Vec<(i64, String)> = groupad::groups(&self.db, &self.tenant)
            .await?
            .into_iter()
            .filter(|(chat, _)| self.access.chat(*chat))
            .collect();
        let pages = groups.len().div_ceil(GROUPS_PER_PAGE).max(1);
        let page = page.min(pages - 1);
        let shown = &groups[(page * GROUPS_PER_PAGE).min(groups.len())
            ..((page + 1) * GROUPS_PER_PAGE).min(groups.len())];
        let problems = groupad::problems(&self.db, &self.tenant, at).await?;
        let members = futures_util::future::join_all(
            shown
                .iter()
                .map(|(chat, _)| self.cached_member(*chat, self.bot_id, at)),
        )
        .await;
        let mut rows = vec![];
        for ((chat, title), member) in shown.iter().zip(members) {
            let picked = ads.group_ad_chats.contains(chat);
            // A group the platform no longer lets the bot see (400, 403)
            // counts as left, as for the ad itself; anything else (a rate
            // limit, say) tells nothing.
            let can = match member {
                Ok(member) => Some(Rights::of(&member)),
                Err(error)
                    if matches!(
                        error.downcast_ref::<ApiError>(),
                        Some(ApiError::Rejected {
                            code: 400 | 403,
                            ..
                        })
                    ) =>
                {
                    Some(Rights::default())
                }
                Err(_) => None,
            };
            let problem = problems.get(chat).filter(|_| picked).map(String::as_str);
            let mark = match can {
                _ if problem == Some(UNCERTAIN) => {
                    t(" ⚠️結果不明", " ⚠️结果不明", " ⚠️outcome unknown")
                }
                Some(can) if !can.send => t(" ⚠️無法發送", " ⚠️无法发送", " ⚠️cannot post"),
                Some(can) if !can.pin => t(" ⚠️缺置頂", " ⚠️缺置顶", " ⚠️cannot pin"),
                _ if problem == Some(CAPPED) => {
                    t(" ⚠️今日補滿", " ⚠️今日补满", " ⚠️done for today")
                }
                _ if problem == Some(PIN_REFUSED) => {
                    t(" ⚠️置頂被拒", " ⚠️置顶被拒", " ⚠️pin refused")
                }
                _ => "",
            };
            rows.push(vec![ui::button(
                format!(
                    "{} {}{mark}",
                    if picked { "✅" } else { "❌" },
                    ui::short(title, 20)
                ),
                format!("ads:{revision}:gpick:{page}:{chat}"),
            )]);
        }
        let mut turn = vec![];
        if page > 0 {
            turn.push(ui::button(
                t("« 上一頁", "« 上一页", "« Previous"),
                format!("ads:{revision}:gchats:{}", page - 1),
            ));
        }
        if page + 1 < pages {
            turn.push(ui::button(
                t("下一頁 »", "下一页 »", "Next »"),
                format!("ads:{revision}:gchats:{}", page + 1),
            ));
        }
        if !turn.is_empty() {
            rows.push(turn);
        }
        rows.push(vec![ui::button(
            t("« 返回", "« 返回", "« Back"),
            format!("ads:{revision}:view:0"),
        )]);
        let picked = groups
            .iter()
            .filter(|(chat, _)| ads.group_ad_chats.contains(chat))
            .count();
        let text = format!(
            "🏘 <b>{}</b>\n\n{}\n{}\n\n{}",
            t(
                "群內廣告 · 投放群組",
                "群内广告 · 投放群组",
                "Group ad · Groups"
            ),
            t(
                "勾選要放群內廣告的群：✅ 放，❌ 不放。機器人沒有置頂權限的群照樣發，只是不置頂。",
                "勾选要放群内广告的群：✅ 放，❌ 不放。机器人没有置顶权限的群照样发，只是不置顶。",
                "Tick the groups for the group ad: ✅ in, ❌ out. Groups where the bot may not pin still get it, unpinned.",
            ),
            t(
                "⚠️缺置頂：機器人不是管理員或沒有「置頂訊息」權限；⚠️無法發送：機器人被踢出、被禁言或不能發言；⚠️今日補滿：今天已補回 6 次；⚠️置頂被拒：平台拒絕置頂，之後再試；⚠️結果不明：不確定廣告有沒有發出或改好，請到群裡確認（多的請刪掉），再取消勾選、重新勾選。",
                "⚠️缺置顶：机器人不是管理员或没有「置顶消息」权限；⚠️无法发送：机器人被踢出、被禁言或不能发言；⚠️今日补满：今天已补回 6 次；⚠️置顶被拒：平台拒绝置顶，之后再试；⚠️结果不明：不确定广告有没有发出或改好，请到群里确认（多的请删掉），再取消勾选、重新勾选。",
                "⚠️cannot pin: the bot is not an admin or may not pin; ⚠️cannot post: the bot was removed, muted or may not post; ⚠️done for today: put back 6 times today; ⚠️pin refused: the platform refused the pin, tried again later; ⚠️outcome unknown: whether the ad went out or was changed is unknown; check the group (delete any extra copy), then untick and tick it again.",
            ),
            if groups.is_empty() {
                t(
                    "（機器人還沒有加入任何群組）",
                    "（机器人还没有加入任何群组）",
                    "(the bot is in no group yet)",
                )
                .to_owned()
            } else {
                t(
                    "已勾選 {n} 個 · 第 {p}/{all} 頁",
                    "已勾选 {n} 个 · 第 {p}/{all} 页",
                    "{n} ticked · page {p}/{all}",
                )
                .replace("{n}", &picked.to_string())
                .replace("{p}", &(page + 1).to_string())
                .replace("{all}", &pages.to_string())
            }
        );
        Ok(ui::menu(destination, text, rows))
    }
    /// `ads:<revision>:<action>:<index>[:yes]` from the page. Every change is
    /// checked against the revision the page was drawn from.
    pub(super) async fn ads_callback(&self, callback: &Callback, at: i64) -> Result<Vec<Effect>> {
        let user = &callback.from;
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        let t =
            |a: &'static str, b: &'static str, c: &'static str| lang::choose(&language, a, b, c);
        let mut effects = vec![Effect::new(
            "answerCallbackQuery",
            json!({"callback_query_id":callback.id}),
        )];
        if !standing::is_principal(user.id) {
            bail!("此指令只限業主使用。");
        }
        let parts: Vec<&str> = callback.data.split(':').collect();
        let (Some(revision), Some(action), Some(index)) = (
            parts.get(1).and_then(|v| v.parse::<i64>().ok()),
            parts.get(2).copied(),
            parts.get(3).and_then(|v| v.parse::<usize>().ok()),
        ) else {
            bail!("按鈕資料無效。");
        };
        let place = scope(&self.tenant);
        let (mut ads, current): (Ads, i64) = self.db.settings_snapshot(&place, MODULE).await?;
        // Views draw from the current ads; only changes need the page's.
        if !matches!(action, "view" | "gchats") && current != revision {
            bail!("廣告內容已更新，請重新開啟 /ads。");
        }
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        let prompt = |text: String, extra: Option<Value>| {
            let mut rows = vec![];
            if let Some(button) = extra {
                rows.push(vec![button]);
            }
            rows.push(vec![ui::button(
                t(
                    "取消輸入並返回",
                    "取消输入并返回",
                    "Cancel input and return",
                ),
                format!("ads:{current}:view:0"),
            )]);
            ui::menu(user.id, text, rows)
        };
        match action {
            "view" => {}
            "add" | "edit" | "official" | "olabel" | "gtext" | "gbtn" | "htext" | "hmedia"
            | "gdel" | "gnext" => {
                if action == "add" && ads.sponsors.len() >= MAX_SPONSORS {
                    bail!("贊助商最多 5 則。");
                }
                if action == "edit" && index >= ads.sponsors.len() {
                    bail!("廣告內容已更新，請重新開啟 /ads。");
                }
                settings::save_session(
                    &self.db,
                    &self.tenant,
                    user.id,
                    &settings::Session {
                        origin: ui::callback_origin(callback, self.bot_id),
                        // The owner's own chat keeps the input inside the deployment scope.
                        chat: user.id,
                        module: "ads_ui".into(),
                        field: format!("{action}:{index}:{current}"),
                        sub: None,
                    },
                    at,
                )
                .await?;
                let text = match action {
                    "official" => t(
                        "請傳送幫助頻道的網址（https://t.me/…），或 @頻道帳號。",
                        "请发送帮助频道的网址（https://t.me/…），或 @频道账号。",
                        "Send the help channel's link (https://t.me/…) or its @name.",
                    )
                    .to_owned(),
                    "olabel" => format!(
                        "{}: {}\n\n{}",
                        t("目前名稱", "当前名称", "Current name"),
                        label_shown(&ads, &language),
                        t(
                            "請傳送幫助頻道按鈕的名稱（1 至 24 字、一行）；傳「-」恢復預設名稱。",
                            "请发送帮助频道按钮的名称（1 至 24 字、一行）；发「-」恢复默认名称。",
                            "Send the help channel button's name (1 to 24 characters, one line), or \"-\" for the default name.",
                        ),
                    ),
                    // 首頁文案 (10-04): what is set now, what may be sent,
                    // the reader's words and the built-in text to start from.
                    "htext" => format!(
                        "{}\n\n{}\n\n{}\n\n{}\n<code>{}</code>\n\n{}",
                        if ads.home.text.is_empty() {
                            format!(
                                "{}: {}",
                                t("目前的首頁文字", "当前的首页文字", "The start text now"),
                                t("預設", "默认", "built in")
                            )
                        } else {
                            // Its lines as written; a long one is cut.
                            let mut head: String = ads.home.text.chars().take(500).collect();
                            if ads.home.text.chars().count() > 500 {
                                head.push('…');
                            }
                            format!(
                                "{}:\n<blockquote>{}</blockquote>",
                                t("目前的首頁文字", "当前的首页文字", "The start text now"),
                                lang::escape_html(&head)
                            )
                        },
                        t(
                            "請傳送首頁的文字（粗體、連結、@帳號等格式會保留）：只換文字，已設定的首頁圖片不變。傳「-」恢復預設文字；圖片請用「首頁圖片」。",
                            "请发送首页的文字（粗体、链接、@账号等格式会保留）：只换文字，已设置的首页图片不变。发「-」恢复默认文字；图片请用「首页图片」。",
                            "Send the start screen's text (bold, links, @names and other formatting are kept): only the text changes, the picture stays. Send \"-\" for the built-in text; use Start picture for a picture.",
                        ),
                        t(
                            "可用變數：\n{AT} — @ 打開首頁的人（沒有用戶名的顯示名字）\n{MENTION} — 對方的名字（可點）\n{NAME} — 對方的名字",
                            "可用变量：\n{AT} — @ 打开首页的人（没有用户名的显示名字）\n{MENTION} — 对方的名字（可点）\n{NAME} — 对方的名字",
                            "Variables:\n{AT} — @ whoever opens the start screen (the name of one without a username)\n{MENTION} — their name, linked\n{NAME} — their name",
                        ),
                        t(
                            "預設文字是這樣寫的，可以複製後修改：",
                            "默认文字是这样写的，可以复制后修改：",
                            "The built-in text, to copy and change:",
                        ),
                        lang::escape_html(&super::home::template(&language, &self.username)),
                        t(
                            "帶首頁圖片時最多 600 字，不帶圖片最多 3000 字。「我們的贊助商」照舊接在文字後面。",
                            "带首页图片时最多 600 字，不带图片最多 3000 字。「我们的赞助商」照旧接在文字后面。",
                            "Up to 600 characters under a picture, 3000 without one. The sponsors still follow the text.",
                        ),
                    ),
                    "hmedia" => format!(
                        "{}: {}\n\n{}\n\n{}",
                        t("目前的首頁圖片", "当前的首页图片", "The start picture now"),
                        home_media_shown(&ads.home, &language),
                        t(
                            "請傳送一張圖片、影片或動圖，會顯示在首頁文字的上面：只換圖片，已設定的首頁文字不變（附了說明文字時，說明文字會成為首頁文字）。傳「-」移除圖片；文字請用「首頁文字」。",
                            "请发送一张图片、视频或动图，会显示在首页文字的上面：只换图片，已设置的首页文字不变（附了说明文字时，说明文字会成为首页文字）。发「-」移除图片；文字请用「首页文字」。",
                            "Send a photo, a video or a GIF; it shows above the start screen's text: only the picture changes, the text stays (a caption sent with it becomes the text). Send \"-\" to remove it; use Start text for the text.",
                        ),
                        t(
                            "帶圖片時首頁文字最多 600 字。有圖片的首頁在換頁時會重新發一則，不是原地更新。",
                            "带图片时首页文字最多 600 字。有图片的首页在换页时会重新发一条，不是原地更新。",
                            "Under a picture the text may be up to 600 characters. A start screen with a picture is sent anew when pages change, not updated in place.",
                        ),
                    ),
                    "gtext" => format!(
                        "{}: {}\n\n{}",
                        t("目前內容", "当前内容", "Current text"),
                        if ads.group_ad.text.is_empty() {
                            t("（尚未設定）", "（尚未设置）", "(none)").to_owned()
                        } else {
                            lang::escape_html(&ui::short(&ads.group_ad.text, 200))
                        },
                        t(
                            "請傳送群內廣告的文字（1 至 1000 字，可以帶粗體、連結等格式，不能帶圖片）；傳「-」清除（會一併關閉群內廣告）。",
                            "请发送群内广告的文字（1 至 1000 字，可以带粗体、链接等格式，不能带图片）；发「-」清除（会一并关闭群内广告）。",
                            "Send the group ad's text (1 to 1000 characters; bold, links and other formatting are kept; no pictures), or \"-\" to clear it (which switches the group ad off).",
                        ),
                    ),
                    "gbtn" => format!(
                        "{}:\n{}\n\n{}",
                        t("目前按鈕", "当前按钮", "Current buttons"),
                        if ads.group_ad.buttons.is_empty() {
                            t("（尚未設定）", "（尚未设置）", "(none)").to_owned()
                        } else {
                            ads.group_ad
                                .buttons
                                .iter()
                                .map(|b| {
                                    format!(
                                        "🔗 {} | {}",
                                        lang::escape_html(&b.text),
                                        lang::escape_html(&b.url)
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        },
                        t(
                            "請傳送廣告按鈕，每行一個「文字 | https://網址」，最多 6 個，文字 1 至 24 字，例如：\n官網 | https://example.com\n聯絡客服 | https://t.me/example\n傳「-」清除全部按鈕。",
                            "请发送广告按钮，每行一个「文字 | https://网址」，最多 6 个，文字 1 至 24 字，例如：\n官网 | https://example.com\n联系客服 | https://t.me/example\n发「-」清除全部按钮。",
                            "Send the ad's buttons, one a line as \"text | https://link\", at most 6, each text 1 to 24 characters, e.g.\nWebsite | https://example.com\nSupport | https://t.me/example\nSend \"-\" to clear them all.",
                        ),
                    ),
                    // 自動刪除／下次發送 (10-04).
                    "gdel" => format!(
                        "{}: {}\n\n{}",
                        t("目前的自動刪除", "当前的自动删除", "Auto-delete now"),
                        if ads.group_ad.delete_after > 0 {
                            span(&language, ads.group_ad.delete_after)
                        } else {
                            t("否", "否", "No").to_owned()
                        },
                        t(
                            "請傳送廣告發出後多久自動刪除（1 分鐘至 30 天），例如：30分、2小時、1小時30分，或直接傳秒數。到時間機器人會把廣告刪掉並取消置頂，不再補回；要再發請設定「下次發送」，或關閉後重新開啟群內廣告。",
                            "请发送广告发出后多久自动删除（1 分钟至 30 天），例如：30分、2小时、1小时30分，或直接发秒数。到时间机器人会把广告删掉并取消置顶，不再补回；要再发请设置「下次发送」，或关闭后重新开启群内广告。",
                            "Send how long after it is posted the ad is deleted (1 minute to 30 days), e.g. 30m, 2h, 1h30m, or a number of seconds. The bot then deletes and unpins the ad and does not put it back; set Next post to have it posted again, or switch the group ad off and on.",
                        ),
                    ),
                    "gnext" => format!(
                        "{}: {}\n\n{}",
                        t("目前的下次發送", "当前的下次发送", "Next post now"),
                        if ads.group_ad.repeat_every > 0 {
                            span(&language, ads.group_ad.repeat_every)
                        } else {
                            t("否", "否", "No").to_owned()
                        },
                        t(
                            "請傳送廣告發出後多久再發下一則（1 分鐘至 30 天），例如：30分、6小時、1小時30分，或直接傳秒數。到時間機器人會刪掉舊的、發一則新的並置頂，一直循環到關閉為止。",
                            "请发送广告发出后多久再发下一条（1 分钟至 30 天），例如：30分、6小时、1小时30分，或直接发秒数。到时间机器人会删掉旧的、发一条新的并置顶，一直循环到关闭为止。",
                            "Send how long after it is posted the next one goes out (1 minute to 30 days), e.g. 30m, 6h, 1h30m, or a number of seconds. The bot then deletes the old one and posts and pins a fresh one, again and again until switched off.",
                        ),
                    ),
                    _ => format!(
                        "{}\n\n{}",
                        if action == "edit" {
                            format!(
                                "{} {}：{}",
                                t("修改第", "修改第", "Replace sponsor"),
                                index + 1,
                                lang::escape_html(&ads.sponsors[index].text)
                            )
                        } else {
                            t("新增贊助商", "新增赞助商", "New sponsor").to_owned()
                        },
                        t(
                            "請傳送「文字 | https://網址」，例如：某某交易所 | https://example.com\n也可以直接傳一段帶超連結的文字。",
                            "请发送「文字 | https://网址」，例如：某某交易所 | https://example.com\n也可以直接发一段带超链接的文字。",
                            "Send \"text | https://link\", e.g. Example Exchange | https://example.com\nor a text that carries a hyperlink.",
                        ),
                    ),
                };
                effects.push(prompt(text, None));
                return Ok(effects);
            }
            "up" => {
                if index == 0 || index >= ads.sponsors.len() {
                    bail!("廣告內容已更新，請重新開啟 /ads。");
                }
                ads.sponsors.swap(index - 1, index);
                self.save_ads(user.id, &ads, "ads_reordered").await?;
            }
            "del" => {
                let Some(sponsor) = ads.sponsors.get(index).cloned() else {
                    bail!("廣告內容已更新，請重新開啟 /ads。");
                };
                if parts.get(4) != Some(&"yes") {
                    effects.push(ui::menu(
                        user.id,
                        format!(
                            "{}\n\n🏅 {}",
                            t(
                                "確定刪除這則贊助商？",
                                "确定删除这则赞助商？",
                                "Delete this sponsor?"
                            ),
                            lang::escape_html(&sponsor.text)
                        ),
                        vec![vec![
                            ui::button(
                                t("確認刪除", "确认删除", "Delete"),
                                format!("ads:{current}:del:{index}:yes"),
                            ),
                            ui::button(
                                t("« 返回", "« 返回", "« Back"),
                                format!("ads:{current}:view:0"),
                            ),
                        ]],
                    ));
                    return Ok(effects);
                }
                ads.sponsors.remove(index);
                self.save_ads(user.id, &ads, "ads_removed").await?;
            }
            "unofficial" => {
                // The button's name stays for the next link.
                ads.official.clear();
                self.save_ads(user.id, &ads, "ads_official_removed").await?;
            }
            // 群內廣告 (09-28): the switch, and the groups it goes to.
            "gon" => {
                if ads.group_ad.text.is_empty() {
                    return Ok(vec![Effect::new(
                        "answerCallbackQuery",
                        json!({"callback_query_id":callback.id,"show_alert":true,"text":t(
                            "請先設定群內廣告的文字，才能開啟。",
                            "请先设置群内广告的文字，才能开启。",
                            "Set the group ad's text before switching it on.",
                        )}),
                    )]);
                }
                ads.group_ad.enabled = true;
                self.save_ads(user.id, &ads, "ads_group_on").await?;
                groupad::rearm(&self.db, &self.tenant, None).await?;
                groupad::sync(self, at).await?;
            }
            "goff" => {
                ads.group_ad.enabled = false;
                self.save_ads(user.id, &ads, "ads_group_off").await?;
                groupad::sync(self, at).await?;
            }
            // 自動刪除／下次發送 (10-04): back to 否.
            "gdel0" => {
                ads.group_ad.delete_after = 0;
                self.save_ads(user.id, &ads, "ads_group_delete_after")
                    .await?;
                groupad::sync(self, at).await?;
            }
            "gnext0" => {
                ads.group_ad.repeat_every = 0;
                self.save_ads(user.id, &ads, "ads_group_repeat_every")
                    .await?;
                groupad::sync(self, at).await?;
            }
            // 平台廣告 (10-10): a click switches one; the clones' groups
            // are brought in line (`groupad::sync`). Only the deployment's
            // own bot has them: a clone's page shows no such button.
            "phome" | "pgroups" => {
                if self.db.clone_buyer(&self.tenant).await?.is_some() {
                    bail!("按鈕資料無效。");
                }
                let on = if action == "phome" {
                    ads.platform.home = !ads.platform.home;
                    ads.platform.home
                } else {
                    ads.platform.groups = !ads.platform.groups;
                    ads.platform.groups
                };
                self.save_ads(
                    user.id,
                    &ads,
                    match (action, on) {
                        ("phome", true) => "ads_platform_home_on",
                        ("phome", false) => "ads_platform_home_off",
                        (_, true) => "ads_platform_groups_on",
                        (_, false) => "ads_platform_groups_off",
                    },
                )
                .await?;
                groupad::sync(self, at).await?;
            }
            "gchats" => {
                effects.push(self.group_ad_groups(user.id, &language, index, at).await?);
                return Ok(effects);
            }
            "gpick" => {
                let chat = parts
                    .get(4)
                    .and_then(|v| v.parse::<i64>().ok())
                    .context("按鈕資料無效。")?;
                if let Some(i) = ads.group_ad_chats.iter().position(|c| *c == chat) {
                    ads.group_ad_chats.remove(i);
                } else {
                    let groups = groupad::groups(&self.db, &self.tenant).await?;
                    if !self.access.chat(chat) || !groups.iter().any(|(c, _)| *c == chat) {
                        bail!("這個群組已不在機器人的群組清單裡，請重新開啟 /ads。");
                    }
                    ads.group_ad_chats.push(chat);
                    groupad::rearm(&self.db, &self.tenant, Some(chat)).await?;
                }
                self.save_ads(user.id, &ads, "ads_group_chats").await?;
                groupad::sync(self, at).await?;
                effects.push(self.group_ad_groups(user.id, &language, index, at).await?);
                return Ok(effects);
            }
            _ => bail!("按鈕資料無效。"),
        }
        effects.push(self.ads_page(user.id, &language, at).await?);
        Ok(effects)
    }
    /// The typed sponsor, channel link or button name for an open `ads_ui`
    /// input.
    pub(super) async fn ads_input(
        &self,
        session: &settings::Session,
        message: &Message,
        at: i64,
    ) -> Result<Vec<Effect>> {
        let user = message.from.as_ref().context("缺少使用者。")?;
        if !standing::is_principal(user.id) {
            bail!("此指令只限業主使用。");
        }
        let parts: Vec<&str> = session.field.split(':').collect();
        let (Some(action), Some(index), Some(revision)) = (
            parts.first().copied(),
            parts.get(1).and_then(|v| v.parse::<usize>().ok()),
            parts.get(2).and_then(|v| v.parse::<i64>().ok()),
        ) else {
            bail!("無效輸入狀態。");
        };
        let place = scope(&self.tenant);
        let (mut ads, current): (Ads, i64) = self.db.settings_snapshot(&place, MODULE).await?;
        if current != revision {
            settings::cancel(&self.db, &self.tenant, user.id).await?;
            bail!("廣告內容已更新，請重新開啟 /ads。");
        }
        let mut audited = "ads_changed";
        // The group ad changed: the groups' ads follow.
        let mut group_ad = false;
        match action {
            "official" => ads.official = parse_official(&message.text())?,
            "olabel" => ads.official_label = parse_label(&message.text())?,
            // 首頁文案 (10-04): the text alone, the picture alone.
            "htext" => {
                let (text, entities) = parse_home_text(message, ads.home.media().is_some())?;
                ads.home.text = text;
                ads.home.entities = entities;
                audited = "ads_home_text";
            }
            "hmedia" => {
                match parse_home_media(message, &ads.home.text)? {
                    HomeMedia::Remove => {
                        ads.home.media_kind.clear();
                        ads.home.file_id.clear();
                    }
                    HomeMedia::Set {
                        kind,
                        file_id,
                        caption,
                    } => {
                        ads.home.media_kind = kind;
                        ads.home.file_id = file_id;
                        if let Some((text, entities)) = caption {
                            ads.home.text = text;
                            ads.home.entities = entities;
                        }
                    }
                }
                audited = "ads_home_media";
            }
            // 群內廣告 (09-28): clearing the text switches the ad off too.
            "gtext" => {
                let (text, entities) = parse_ad_text(message)?;
                if text.is_empty() {
                    ads.group_ad.enabled = false;
                }
                ads.group_ad.text = text;
                ads.group_ad.entities = entities;
                audited = "ads_group_text";
                group_ad = true;
            }
            "gbtn" => {
                ads.group_ad.buttons = parse_ad_buttons(&message.text())?;
                audited = "ads_group_buttons";
                group_ad = true;
            }
            // 自動刪除／下次發送 (10-04): a typed time.
            "gdel" => {
                ads.group_ad.delete_after = parse_ad_time(&message.text())?;
                audited = "ads_group_delete_after";
                group_ad = true;
            }
            "gnext" => {
                ads.group_ad.repeat_every = parse_ad_time(&message.text())?;
                audited = "ads_group_repeat_every";
                group_ad = true;
            }
            "add" => {
                if ads.sponsors.len() >= MAX_SPONSORS {
                    bail!("贊助商最多 5 則。");
                }
                ads.sponsors.push(parse_sponsor(message)?);
            }
            "edit" => {
                let sponsor = parse_sponsor(message)?;
                let slot = ads
                    .sponsors
                    .get_mut(index)
                    .context("廣告內容已更新，請重新開啟 /ads。")?;
                *slot = sponsor;
            }
            _ => bail!("無效輸入狀態。"),
        }
        self.save_ads(user.id, &ads, audited).await?;
        settings::cancel(&self.db, &self.tenant, user.id).await?;
        if group_ad {
            groupad::sync(self, at).await?;
        }
        let (language, _) = self.db.preferences(&self.tenant, user.id).await?;
        Ok(vec![self.ads_page(message.chat.id, &language, at).await?])
    }
    async fn save_ads(&self, actor: i64, ads: &Ads, action: &str) -> Result<()> {
        let place = scope(&self.tenant);
        self.db.put_settings(&place, MODULE, ads).await?;
        self.db
            .audit(&place, actor, action, &serde_json::to_value(ads)?)
            .await
    }
}

/// Put the commands that are someone's own (`standing::private_commands`:
/// /ads, /ai, /trc20, /admins) into their own command menu, their private
/// chat only, after the private chat's usual commands: this bot's owners,
/// 原委者 and the engineers, each with what is theirs here. Best effort at
/// start-up; the platform takes a menu only for someone who has opened the
/// bot.
pub async fn register_owner_commands(engine: &Engine) {
    let mut people = standing::owners(&engine.db, &engine.tenant)
        .await
        .unwrap_or_default();
    for user in standing::principals()
        .into_iter()
        .chain(standing::engineers())
    {
        if !people.contains(&user) {
            people.push(user);
        }
    }
    for person in people {
        let theirs = match standing::private_commands(&engine.db, &engine.tenant, person).await {
            Ok(theirs) if !theirs.is_empty() => theirs,
            _ => continue,
        };
        // Each one's descriptions in their own language (09-29: they were
        // Traditional for everyone).
        let language = match engine.db.preferences(&engine.tenant, person).await {
            Ok((language, _)) => language,
            Err(_) => super::lang::default_language(),
        };
        // The private chat's menu (10-01) with their own commands after
        // it: this chat's own menu replaces the one everyone sees.
        let mut commands = super::groupcmds::private_menu(&language);
        for command in theirs {
            if !commands.iter().any(|c| c["command"] == command) {
                commands.push(json!({
                    "command":command,
                    "description":super::ui::text(&language, &format!("command.{command}")),
                }));
            }
        }
        if engine
            .api
            .call(
                "setMyCommands",
                json!({"commands":commands,"scope":{"type":"chat","chat_id":person}}),
            )
            .await
            .is_err()
        {
            tracing::warn!("owner commands not registered for one owner");
        }
    }
}
