//! Premium emoji (A5): buttons and headers carry the reference set's custom
//! emoji when enabled, plain glyphs otherwise, and a rejected message can be
//! stripped back to plain.
use gouer::bot::emoji;
use serde_json::json;

#[test]
fn buttons_and_headers_switch_between_premium_and_plain() {
    let premium = emoji::button_with("card", "群名片", "m:1:card", true);
    assert_eq!(premium["text"], "群名片");
    assert_eq!(premium["icon_custom_emoji_id"], "6059834826112901364");
    let plain = emoji::button_with("card", "群名片", "m:1:card", false);
    assert_eq!(plain["text"], "🪪 群名片");
    assert!(plain.get("icon_custom_emoji_id").is_none());
    // Every menu key carries an animated id; plain mode keeps the glyph, and
    // unknown keys are bare.
    assert_eq!(
        emoji::button_with("welcome", "欢迎", "x", true)["icon_custom_emoji_id"],
        "5798587088077066898"
    );
    assert_eq!(
        emoji::button_with("welcome", "欢迎", "x", false)["text"],
        "👋 欢迎"
    );
    assert_eq!(emoji::button_with("nope", "x", "d", true)["text"], "x");
    assert_eq!(
        emoji::text_with("warn", true),
        "<tg-emoji emoji-id=\"5447644880824181073\">⚠️</tg-emoji>"
    );
    assert_eq!(emoji::text_with("warn", false), "⚠️");
    assert!(
        emoji::text_with("reaction", true)
            .starts_with("<tg-emoji emoji-id=\"5456140674028019486\">")
    );
    assert_eq!(emoji::text_with("reaction", false), "⚡");
}

#[test]
fn stripping_restores_glyphs_and_removes_tags() {
    let body = json!({
        "chat_id": 1,
        "text": "<tg-emoji emoji-id=\"5447644880824181073\">⚠️</tg-emoji> <b>注意</b> 兩個 <tg-emoji emoji-id=\"5776375003280838798\">✅</tg-emoji>",
        "reply_markup": {"inline_keyboard": [[
            {"text":"群名片","callback_data":"m:1:card","icon_custom_emoji_id":"6059834826112901364"},
            {"text":"‹ 返回","callback_data":"home"}
        ]]}
    });
    assert!(emoji::has_premium(&body));
    let plain = emoji::strip_effect(&body);
    assert_eq!(plain["text"], "⚠️ <b>注意</b> 兩個 ✅");
    let cells = plain["reply_markup"]["inline_keyboard"][0]
        .as_array()
        .unwrap();
    assert_eq!(cells[0]["text"], "🪪 群名片");
    assert!(cells[0].get("icon_custom_emoji_id").is_none());
    assert_eq!(cells[1]["text"], "‹ 返回");
    assert!(!emoji::has_premium(&plain));
    assert!(!emoji::has_premium(&json!({"text":"hi"})));
}

/// 10-04 (首頁文案: the owners' own text keeps the member emoji it was sent
/// with): a `custom_emoji` entity counts as premium emoji too, and the plain
/// resend goes without it, the other formatting and the text as they were.
#[test]
fn stripping_drops_custom_emoji_entities_and_keeps_the_rest() {
    for field in ["entities", "caption_entities"] {
        let words = if field == "entities" {
            "text"
        } else {
            "caption"
        };
        let mut body = json!({"chat_id": 1});
        body[words] = json!("🔥 熱門 廣告");
        body[field] = json!([
            {"type":"custom_emoji","offset":0,"length":2,"custom_emoji_id":"5447644880824181073"},
            {"type":"bold","offset":3,"length":2},
            {"type":"text_link","offset":6,"length":2,"url":"https://example.com"}
        ]);
        assert!(emoji::has_premium(&body), "{field}");
        let plain = emoji::strip_effect(&body);
        assert_eq!(plain[words], "🔥 熱門 廣告");
        assert_eq!(
            plain[field],
            json!([
                {"type":"bold","offset":3,"length":2},
                {"type":"text_link","offset":6,"length":2,"url":"https://example.com"}
            ])
        );
        assert!(!emoji::has_premium(&plain), "{field}");
    }
    // Formatting with no member emoji is not premium.
    assert!(!emoji::has_premium(
        &json!({"text":"粗體","entities":[{"type":"bold","offset":0,"length":2}]})
    ));
}

#[test]
fn action_glyphs_become_premium_emoji_where_one_fits() {
    // 09-29 (R27): settings pages' action buttons carried plain glyphs only.
    let edit = emoji::glyph_button_with("✏️", "编辑", "m:1:x", true);
    assert_eq!(edit["text"], "编辑");
    assert_eq!(edit["icon_custom_emoji_id"], "5395444784611480792");
    assert_eq!(
        emoji::glyph_button_with("✏️", "编辑", "m:1:x", false)["text"],
        "✏️ 编辑"
    );
    // Plain mode keeps the page's own glyph (⊕, not the table's ➕).
    assert_eq!(
        emoji::glyph_button_with("⊕", "新增", "m:1:x", false)["text"],
        "⊕ 新增"
    );
    assert!(
        emoji::glyph_button_with("⊕", "新增", "m:1:x", true)["icon_custom_emoji_id"].is_string()
    );
    // A glyph without a fitting premium emoji stays as it was.
    let timer = emoji::glyph_button_with("⏱", "验证时长", "m:1:x", true);
    assert_eq!(timer["text"], "⏱ 验证时长");
    assert!(timer.get("icon_custom_emoji_id").is_none());
    // Every glyph listed has its premium emoji.
    for (glyph, key) in emoji::GLYPHS {
        assert!(
            emoji::entry(key).and_then(|e| e.id).is_some(),
            "{glyph} {key}"
        );
    }
}

#[test]
fn the_seven_panel_entries_carry_premium_emoji_and_ids_keep_one_glyph() {
    // 09-29 (R23, F369): 入群审核, 闪退屏蔽, 统计, 邀请链接, 群组命令, 导入配置
    // and 群组标签 were the main panel's only plain glyphs; 入群审核 went into
    // 入群验证 on 09-30.
    for key in [
        "quickleave",
        "stats",
        "invite",
        "group_commands",
        "import_config",
        "group_tags",
        "ads",
        "list",
    ] {
        let entry = emoji::entry(key).unwrap_or_else(|| panic!("{key}"));
        let id = entry.id.unwrap_or_else(|| panic!("{key} has no id"));
        assert!(
            id.len() >= 18 && id.bytes().all(|b| b.is_ascii_digit()),
            "{key}"
        );
        assert!(emoji::text_with(key, true).contains(id));
    }
    // One premium emoji stands for one glyph wherever it is used, so the
    // plain fallback after a refusal (strip_effect) is always that glyph.
    let table: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(include_str!("../assets/emoji.json")).unwrap();
    let mut glyphs = std::collections::HashMap::new();
    for (key, entry) in &table {
        if let Some(id) = entry["id"].as_str() {
            let glyph = entry["emoji"].as_str().unwrap();
            let first = glyphs.entry(id.to_owned()).or_insert((key.clone(), glyph));
            assert_eq!(first.1, glyph, "{key} and {} share {id}", first.0);
        }
    }
}
