//! The start screen (A8 stage two, from the reference bot's recording): a
//! greeting with the member's name, optional sponsor lines, and channels and
//! groups as separate entries. Sponsors and the help channel are managed by
//! the bot's owners with /ads (see `bot::ads`), and since 10-04 the
//! greeting's own text and a picture above it too (首頁文案).
use super::{
    ads::{Ads, HomeText},
    emoji, lang, ui,
};
use crate::{
    content::message::Content,
    model::{Effect, User},
};
use serde_json::{Value, json};

pub struct Home {
    /// (text, link) pairs, at most five.
    pub sponsors: Vec<(String, String)>,
    /// The help channel's link.
    pub official: Option<String>,
    /// The help channel button's own name; none is the default (帮助频道).
    pub official_label: Option<String>,
    /// 首頁文案 (10-04): the owners' own text with its formatting, in place
    /// of the built-in greeting; none is the built-in one.
    pub text: Option<(String, Vec<Value>)>,
    /// …and their picture above it, as (kind, file); none is a text screen.
    pub media: Option<(String, String)>,
}
impl Home {
    /// What the start screen shows from the stored ads; anything malformed is
    /// left out rather than shown half-broken.
    pub fn from_ads(ads: &Ads) -> Self {
        Self {
            sponsors: ads
                .sponsors
                .iter()
                .filter(|s| {
                    let length = s.text.trim().chars().count();
                    (1..=super::ads::MAX_TEXT).contains(&length) && super::ads::is_link(&s.url)
                })
                .take(super::ads::MAX_SPONSORS)
                .map(|s| (s.text.trim().to_owned(), s.url.clone()))
                .collect(),
            official: Some(ads.official.trim())
                .filter(|url| super::ads::is_link(url))
                .map(str::to_owned),
            official_label: Some(ads.official_label.trim())
                .filter(|label| super::ads::is_label(label))
                .map(str::to_owned),
            media: ads
                .home
                .media()
                .map(|(kind, file)| (kind.to_owned(), file.to_owned())),
            // A text too long for where it goes (under the picture, or
            // alone) is left out, as anything malformed is.
            text: Some(&ads.home)
                .filter(|home| {
                    !home.text.trim().is_empty()
                        && home.text.encode_utf16().count()
                            <= HomeText::text_limit(home.media().is_some())
                })
                .map(|home| (home.text.clone(), home.entities.clone())),
        }
    }
}
/// The built-in greeting as the owners would write it themselves (首頁文案's
/// prompt offers it to copy and change): `{MENTION}` is the reader.
pub fn template(language: &str, bot: &str) -> String {
    format!(
        "{}{{MENTION}}{}\n@{bot} {}\n\n{}",
        lang::choose(language, "嗨，", "嗨，", "Hi "),
        lang::choose(language, "！", "！", "!"),
        lang::choose(
            language,
            "能幫你便捷安全地管理頻道和群組。",
            "能帮你便捷安全地管理频道和群组。",
            "helps you run channels and groups simply and safely.",
        ),
        lang::choose(
            language,
            "請把我加入頻道或群組，並設為管理員！",
            "请把我加入频道或群组，并设为管理员！",
            "Add me to your channel or group as an administrator!",
        ),
    )
}
pub fn greeting(language: &str, actor: i64, name: &str, bot: &str, home: &Home) -> String {
    let who = format!(
        "<a href=\"tg://user?id={actor}\">{}</a>",
        lang::escape_html(if name.is_empty() { "你" } else { name })
    );
    let mut text = format!(
        "{}{who}！\n@{} {}\n\n{}",
        lang::choose(language, "嗨，", "嗨，", "Hi "),
        lang::escape_html(bot),
        lang::choose(
            language,
            "能幫你便捷安全地管理頻道和群組。",
            "能帮你便捷安全地管理频道和群组。",
            "helps you run channels and groups simply and safely.",
        ),
        lang::choose(
            language,
            "請把我加入頻道或群組，並設為管理員！",
            "请把我加入频道或群组，并设为管理员！",
            "Add me to your channel or group as an administrator!",
        ),
    );
    if !home.sponsors.is_empty() {
        text.push_str("\n\n");
        text.push_str(lang::choose(
            language,
            "我們的贊助商：",
            "我们的赞助商：",
            "Our sponsors:",
        ));
        for (label, url) in &home.sponsors {
            // `&` in a link (query strings) must be escaped in HTML text.
            text.push_str(&format!(
                "\n🏅 <a href=\"{}\">{}</a>",
                lang::escape_html(url),
                lang::escape_html(label)
            ));
        }
    }
    text
}
pub fn rows(language: &str, actor: i64, home: &Home) -> Vec<Vec<Value>> {
    let mut rows = vec![
        vec![
            emoji::button("channel", ui::text(language, "set_channels"), "channels:0"),
            emoji::button("groups", ui::text(language, "set_groups"), "groups:0"),
        ],
        vec![
            emoji::button(
                "materials",
                ui::text(language, "quick_publish"),
                format!("lib:mat:{actor}:0"),
            ),
            emoji::button("robot", ui::text(language, "clone"), "clone"),
        ],
        vec![
            emoji::button("timezone", ui::text(language, "set_timezone"), "timezones"),
            // English on purpose, like the reference bot: findable in any language.
            emoji::button("language", "Languages", "languages"),
        ],
    ];
    // The help channel (09-28, the owner's 帮助频道): alone on the last row,
    // below every row above, which keep their places. Only its name: the
    // platform marks a link button with its own arrow.
    if let Some(url) = &home.official {
        let label = home
            .official_label
            .clone()
            .unwrap_or_else(|| ui::text(language, "official_channel"));
        let mut official = emoji::button("official", label, "home");
        if let Some(object) = official.as_object_mut() {
            object.remove("callback_data");
            object.insert("url".into(), json!(url));
        }
        rows.push(vec![official]);
    }
    rows
}
/// The owners' own text for `reader` (首頁文案): their words with the
/// formatting kept and the reader placed, then the sponsors as links, as the
/// text and its entities. `None` when it cannot be shown as written (a name
/// that makes it too long, formatting that no longer fits): the built-in
/// greeting stands in.
fn own_text(
    language: &str,
    reader: &User,
    home: &Home,
    limit: usize,
) -> Option<(String, Vec<Value>)> {
    let (text, entities) = home.text.as_ref()?;
    // A reader with no name on record is 「你」, as in the built-in greeting:
    // a mention needs words to stand on.
    let unnamed;
    let reader = if reader.first_name.is_empty() && reader.last_name.is_empty() {
        unnamed = User {
            first_name: "你".into(),
            ..reader.clone()
        };
        &unnamed
    } else {
        reader
    };
    let rendered = Content {
        text: text.clone(),
        entities: entities.clone(),
        ..Default::default()
    }
    .render(reader.id, Some(reader), "")
    .ok()?;
    let mut text = rendered.body["text"].as_str()?.to_owned();
    let mut entities = rendered.body["entities"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if text.encode_utf16().count() > limit {
        return None;
    }
    // The sponsors follow as they do the built-in greeting; when they no
    // longer fit under the owners' text, the text goes out without them.
    if !home.sponsors.is_empty() {
        let mut block = format!(
            "\n\n{}",
            lang::choose(
                language,
                "我們的贊助商：",
                "我们的赞助商：",
                "Our sponsors:"
            )
        );
        let mut links = vec![];
        for (label, url) in &home.sponsors {
            block.push_str("\n🏅 ");
            links.push(json!({
                "type":"text_link",
                "offset":text.encode_utf16().count() + block.encode_utf16().count(),
                "length":label.encode_utf16().count(),
                "url":url,
            }));
            block.push_str(label);
        }
        if text.encode_utf16().count() + block.encode_utf16().count() <= limit {
            text.push_str(&block);
            entities.extend(links);
        }
    }
    Some((text, entities))
}
/// The platform's longest caption and message, in UTF-16 units.
const CAPTION: usize = 1024;
const MESSAGE: usize = 4096;
/// The start screen for `reader`: the built-in greeting, or the owners' own
/// text and picture where they set them (首頁文案, 10-04), over the rows.
/// With a picture it is a media message, which the platform cannot turn
/// into a text menu or back: it is sent anew, and the screen it replaces
/// goes when it lands (`ui::mark_screen`).
pub fn screen(destination: i64, language: &str, reader: &User, bot: &str, home: &Home) -> Effect {
    let keys = rows(language, reader.id, home);
    let limit = if home.media.is_some() {
        CAPTION
    } else {
        MESSAGE
    };
    let own = own_text(language, reader, home, limit);
    let built_in = || greeting(language, reader.id, &reader.first_name, bot, home);
    let Some((kind, file)) = &home.media else {
        let mut screen = match own {
            Some((text, entities)) => {
                let mut screen = ui::menu(destination, text, keys);
                if let Some(body) = screen.body.as_object_mut() {
                    body.remove("parse_mode");
                    body.insert("entities".into(), json!(entities));
                }
                screen
            }
            None => ui::menu(destination, built_in(), keys),
        };
        // Sponsor links stay text: no preview card of the first link.
        screen.body["link_preview_options"] = json!({"is_disabled": true});
        return screen;
    };
    let method = match kind.as_str() {
        "video" => "sendVideo",
        "animation" => "sendAnimation",
        _ => "sendPhoto",
    };
    let mut body = json!({"chat_id":destination,"_ui":true,
        "reply_markup":{"inline_keyboard":keys}});
    body[kind.as_str()] = json!(file);
    match own {
        Some((text, entities)) => {
            body["caption"] = json!(text);
            body["caption_entities"] = json!(entities);
        }
        None => {
            body["caption"] = json!(built_in());
            body["parse_mode"] = json!("HTML");
        }
    }
    Effect::new(method, body)
}
