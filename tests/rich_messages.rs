//! 富文本訊息 (10-08): a rich message (Bot API 10.1, `rich_message`) carries
//! no `text` and no entities; what it shows is in its blocks. The rules read
//! all of it: headings, lists, tables, captions, buttons, and the links and
//! mentions its formatting holds. The shapes are the ones the owner's host
//! recorded (10-07, 10-08) and the platform's own schema.
use gouer::{
    model::{Message, rich_shown},
    moderation::rules::{self, CleanupSettings, LinkBlockSettings, SpamSettings, WordsSettings},
};
use serde_json::{Value, json};

fn rich(blocks: Value) -> Message {
    serde_json::from_value(json!({
        "message_id":1,"date":1,"chat":{"id":-1001,"type":"supergroup"},
        "from":{"id":801,"is_bot":true,"first_name":"SpamBot27","username":"spamdeltabot"},
        "rich_message":{"blocks":blocks},
    }))
    .unwrap()
}
fn kinds(message: &Message) -> Vec<String> {
    message
        .marks()
        .iter()
        .map(|m| m["type"].as_str().unwrap().to_owned())
        .collect()
}

/// 示範群B 10-08 21:16:24, message 474588: eleven headings of the largest
/// size, the last with a mention.
#[test]
fn headings_read_one_to_a_line_and_their_mention_counts() {
    let message = rich(json!([
        {"type":"heading","size":1,"text":"🥰 最新项目 2026年零风控 零风险的项目来了🥰"},
        {"type":"heading","size":1,"text":"💯一组 一结帐 ☄️ 日赚3500＋➕"},
        {"type":"heading","size":1,"text":["了解对接： ",{"type":"mention","text":"@spam_contact","username":"spam_contact"}]},
    ]));
    assert_eq!(
        message.text(),
        "🥰 最新项目 2026年零风控 零风险的项目来了🥰\n💯一组 一结帐 ☄️ 日赚3500＋➕\n了解对接： @spam_contact"
    );
    assert_eq!(kinds(&message), ["mention"]);
    // The mark sits on the mention's words, counted as entities are.
    let marks = message.marks();
    let units: Vec<u16> = message.text().encode_utf16().collect();
    let (offset, length) = (
        marks[0]["offset"].as_u64().unwrap() as usize,
        marks[0]["length"].as_u64().unwrap() as usize,
    );
    assert_eq!(
        String::from_utf16(&units[offset..offset + length]).unwrap(),
        "@spam_contact"
    );
    // 發言門禁's 「@ 也算連結」 and 反垃圾's mention limit both see it.
    let block = LinkBlockSettings {
        enabled: true,
        mentions: true,
        ..Default::default()
    };
    assert!(block.blocks(&message));
    assert!(
        !LinkBlockSettings {
            mentions: false,
            ..block
        }
        .blocks(&message)
    );
    let two = rich(json!([{"type":"paragraph","text":[
        {"type":"mention","text":"@one","username":"one"}," ",
        {"type":"text_mention","text":"两","user":{"id":7,"first_name":"两"}},
    ]}]));
    let spam = SpamSettings {
        enabled: true,
        mentions_limit: 1,
        ..Default::default()
    };
    assert_eq!(rules::spam_reason(&two, &spam), Some("mentions"));
    assert_eq!(rules::spam_reason(&message, &spam), None);
}

/// 示範群A 10-07 04:00:06, message 779936 (forwarded from a channel): a
/// heading, a divider, a numbered list, and a paragraph whose words open a
/// link. The list's words were not read, nor the link seen.
#[test]
fn a_lists_items_are_read_and_a_link_behind_words_is_a_hidden_link() {
    let message = rich(json!([
        {"type":"heading","size":2,"text":{"type":"bold","text":"V I P  ❌ ❌ ❌"}},
        {"type":"divider"},
        {"type":"list","items":[
            {"type":"i","label":"i.","value":1,"blocks":[{"type":"paragraph","text":{"type":"bold","text":"HOMEMADE 📹"}}]},
            {"type":"i","label":"ii.","value":2,"blocks":[{"type":"paragraph","text":{"type":"bold","text":"HARDCORE 👀"}}]},
        ]},
        {"type":"paragraph","text":{"type":"url","url":"https://share.google/hgX0mA4TZzGKzXlYO","text":{"type":"bold","text":"👉  C L I C K  H E R E  👈"}}},
    ]));
    assert_eq!(
        message.text(),
        "V I P  ❌ ❌ ❌\nHOMEMADE 📹\nHARDCORE 👀\n👉  C L I C K  H E R E  👈"
    );
    assert_eq!(kinds(&message), ["text_link"]);
    assert!(rules::has_hidden_link(&message));
    assert!(!rules::has_link(&message));
    // 違禁詞 finds a word that is only in the list.
    let words = WordsSettings {
        enabled: true,
        words: vec!["hardcore".into()],
        ..Default::default()
    };
    assert_eq!(
        rules::banned_word(&message, &words),
        Some("hardcore".into())
    );
    // 反垃圾's links: gone, unless the address is one the group allows.
    let spam = SpamSettings {
        enabled: true,
        links: true,
        ..Default::default()
    };
    assert_eq!(rules::spam_reason(&message, &spam), Some("link"));
    let allowed = SpamSettings {
        allowed_domains: vec!["share.google".into()],
        ..spam
    };
    assert_eq!(rules::spam_reason(&message, &allowed), None);
    // 清理's 隱藏連結.
    let cleanup = CleanupSettings {
        enabled: true,
        hidden_links: true,
        ..Default::default()
    };
    assert!(rules::cleanup_reason(&message, &cleanup).is_some());
}

/// A link written out is a link in sight, not a hidden one; with or without
/// its scheme or a closing slash.
#[test]
fn a_link_whose_words_are_its_address_is_in_sight() {
    for words in ["https://t.me/abc", "t.me/abc", "HTTPS://T.me/abc/"] {
        let message = rich(json!([{"type":"paragraph","text":[
            "加入 ",{"type":"url","url":"https://t.me/abc","text":words},
        ]}]));
        assert_eq!(kinds(&message), ["url"], "{words}");
        assert!(rules::has_link(&message));
        assert!(!rules::has_hidden_link(&message));
    }
}

/// Everything else that holds words: a table's cells and caption, a details
/// block's summary and content, a quotation and its credit, a picture's
/// caption and credit, a formula, a button row (what a button copies too).
/// An invisible cell and what only says how a block looks add nothing.
#[test]
fn tables_details_quotations_captions_formulas_and_buttons_are_read() {
    let message = rich(json!([
        {"type":"table","is_bordered":true,"caption":"价目表","cells":[
            [{"text":"项目","is_header":true,"align":"left","valign":"top"},{"text":"日结","is_header":true,"align":"right","valign":"top"}],
            [{"text":{"type":"bold","text":"收款码"},"align":"left","valign":"top"},{"align":"left","valign":"top"}],
        ]},
        {"type":"details","summary":"点开看","is_open":true,"blocks":[{"type":"paragraph","text":"一单500"}]},
        {"type":"blockquote","blocks":[{"type":"paragraph","text":"放心干"}],"credit":"凡姐"},
        {"type":"pullquote","text":"零风险","credit":{"type":"italic","text":"公群"}},
        {"type":"photo","photo":[{"file_id":"p","file_unique_id":"u","width":90,"height":90}],"caption":{"text":"扫码进群","credit":"客服"}},
        {"type":"mathematical_expression","expression":"x^2"},
        {"type":"anchor","name":"chapter-1"},
        {"type":"pre","language":"python","text":"print('ad')"},
        {"type":"buttons","align":"center","buttons":[
            {"text":"进群","style":"success","url":"https://t.me/+abc"},
            {"text":"登录","login_url":{"url":"https://example.com/login"}},
            {"text":["复制 ",{"type":"custom_emoji","custom_emoji_id":"5368324170671202286","alternative_text":"💰"}],"copy_text":{"text":"@kefu888"}},
            {"text":"无效","disabled":{}},
        ]},
    ]));
    assert_eq!(
        message.text(),
        "项目\n日结\n收款码\n价目表\n点开看\n一单500\n放心干\n凡姐\n零风险\n公群\n扫码进群\n客服\nx^2\nprint('ad')\n进群\n登录\n复制 💰\n@kefu888\n无效"
    );
    // The two buttons that open a link are hidden links; the emoji is one.
    assert_eq!(kinds(&message), ["text_link", "text_link", "custom_emoji"]);
    let marks = message.marks();
    assert_eq!(marks[0]["url"], "https://t.me/+abc");
    assert_eq!(marks[1]["url"], "https://example.com/login");
    assert_eq!(marks[2]["custom_emoji_id"], "5368324170671202286");
    assert!(rules::has_hidden_link(&message));
    assert!(rules::has_emoji(&message));
}

/// What says how a block is shown is not what it shows; and a field the
/// schema does not name yet is looked into.
#[test]
fn settings_of_a_block_are_not_text_and_unknown_fields_are_looked_into() {
    let (text, marks) = rich_shown(&json!({"is_rtl":true,"blocks":[
        {"type":"paragraph","text":[
            {"type":"hashtag","text":"#招聘","hashtag":"招聘"},
            {"type":"anchor","name":"top"},
            {"type":"date_time","text":"明天","unix_time":1647531900,"date_time_format":"wDT"},
            {"type":"anchor_link","text":"回顶部","anchor_name":"top"},
        ]},
        {"type":"future_block","rows":[{"text":"新格式的字"}],"mode":"wide"},
    ]}));
    assert_eq!(text, "#招聘明天回顶部\n新格式的字");
    assert!(marks.is_empty());
    assert_eq!(rich_shown(&Value::Null), (String::new(), vec![]));
}

/// A plain message is read as before: its own entities, the caption's too.
#[test]
fn a_plain_messages_marks_are_its_entities() {
    let message: Message = serde_json::from_value(json!({
        "message_id":1,"date":1,"chat":{"id":-1001,"type":"supergroup"},
        "text":"看 这里","entities":[{"type":"text_link","offset":2,"length":2,"url":"https://t.me/x"}],
    }))
    .unwrap();
    assert_eq!(kinds(&message), ["text_link"]);
    assert!(rules::has_hidden_link(&message));
    assert!(
        message
            .marks()
            .iter()
            .all(|m| matches!(m, std::borrow::Cow::Borrowed(_)))
    );
}

/// What the host recorded, read again (not run by default): every message
/// in the file `RICH_SAMPLES` names, one a line, as the platform sent it.
/// Nothing a rich message holds under `text` may be missing from what is
/// read, and each link and mention it holds is marked. See
/// Docs/custom-queries/訪客機器人廣告查詢.md.
#[test]
#[ignore = "needs RICH_SAMPLES, a file of recorded messages"]
fn recorded_rich_messages_are_read_whole() {
    fn held(value: &Value, under_text: bool, words: &mut Vec<String>, counts: &mut [usize; 2]) {
        match value {
            Value::String(s) if under_text => words.push(s.clone()),
            Value::Array(items) => items
                .iter()
                .for_each(|item| held(item, under_text, words, counts)),
            Value::Object(object) => {
                counts[0] += usize::from(object.get("url").is_some_and(Value::is_string));
                counts[1] += usize::from(matches!(
                    object.get("type").and_then(Value::as_str),
                    Some("mention" | "text_mention")
                ));
                for (key, value) in object {
                    held(value, key == "text", words, counts);
                }
            }
            _ => {}
        }
    }
    let path = std::env::var("RICH_SAMPLES").expect("RICH_SAMPLES");
    let (mut messages, mut links, mut mentions, mut longest) = (0, 0, 0, 0);
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let Ok(message) = serde_json::from_str::<Message>(line) else {
            continue;
        };
        let Some(rich) = message.extra.get("rich_message") else {
            continue;
        };
        let (mut words, mut counts) = (vec![], [0; 2]);
        held(rich, false, &mut words, &mut counts);
        let text = message.text();
        for word in &words {
            assert!(text.contains(word.as_str()), "{word} not in {text}");
        }
        let marks = kinds(&message);
        let marked = |wanted: &[&str]| {
            marks
                .iter()
                .filter(|k| wanted.contains(&k.as_str()))
                .count()
        };
        assert_eq!(marked(&["url", "text_link"]), counts[0], "{text}");
        assert_eq!(marked(&["mention", "text_mention"]), counts[1], "{text}");
        messages += 1;
        links += counts[0];
        mentions += counts[1];
        longest = longest.max(text.chars().count());
    }
    println!(
        "{messages} messages read whole: {links} links, {mentions} mentions, longest {longest} characters"
    );
    assert!(messages > 0);
}
