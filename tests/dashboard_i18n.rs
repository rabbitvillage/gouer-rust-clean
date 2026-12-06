//! 網頁後台語言 (10-21, 1.1 補五十五): the page speaks 简体中文, English and
//! 繁體中文 alike — every title in layout.json has all three, and every page
//! module's text table has the same keys in each language, so switching the
//! page's language never shows a raw key.
use serde_json::Value;
use std::collections::BTreeSet;

const LANGUAGES: [&str; 3] = ["zh-TW", "zh-CN", "en"];
const MODULES: [(&str, &str); 8] = [
    ("app.js", include_str!("../assets/dashboard/app.js")),
    (
        "settings.js",
        include_str!("../assets/dashboard/pages/settings.js"),
    ),
    (
        "content.js",
        include_str!("../assets/dashboard/pages/content.js"),
    ),
    (
        "engage.js",
        include_str!("../assets/dashboard/pages/engage.js"),
    ),
    (
        "cards.js",
        include_str!("../assets/dashboard/pages/cards.js"),
    ),
    (
        "members.js",
        include_str!("../assets/dashboard/pages/members.js"),
    ),
    (
        "admin.js",
        include_str!("../assets/dashboard/pages/admin.js"),
    ),
    (
        "private.js",
        include_str!("../assets/dashboard/pages/private.js"),
    ),
];

/// Every object in `value` that names one language names all three.
fn partial(value: &Value, path: &str, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            let named = LANGUAGES.iter().filter(|l| map.contains_key(**l)).count();
            if named > 0 && named < LANGUAGES.len() {
                out.push(path.to_owned());
            }
            for (key, inner) in map {
                partial(inner, &format!("{path}/{key}"), out);
            }
        }
        Value::Array(items) => {
            for (index, inner) in items.iter().enumerate() {
                partial(inner, &format!("{path}[{index}]"), out);
            }
        }
        _ => {}
    }
}

#[test]
fn every_layout_title_is_in_all_three_languages() {
    let layout: Value =
        serde_json::from_str(include_str!("../assets/dashboard/layout.json")).unwrap();
    let mut missing = vec![];
    partial(&layout, "", &mut missing);
    assert!(missing.is_empty(), "titles lacking a language: {missing:?}");
}

/// The body of the object literal that opens at `open` (a `{`), skipping
/// strings and template literals.
fn object_at(source: &str, open: usize) -> &str {
    let bytes = source.as_bytes();
    let (mut depth, mut at) = (0usize, open);
    while at < bytes.len() {
        match bytes[at] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[open + 1..at];
                }
            }
            quote @ (b'\'' | b'"' | b'`') => {
                at += 1;
                while at < bytes.len() && bytes[at] != quote {
                    if bytes[at] == b'\\' {
                        at += 1;
                    }
                    at += 1;
                }
            }
            b'/' => at = past_comment(bytes, at),
            _ => {}
        }
        at += 1;
    }
    panic!("unclosed object at {open}");
}

/// Past a `//` or `/* */` comment starting at `at` (its last byte); `at`
/// itself when it is not one.
fn past_comment(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at + 1) {
        Some(b'/') => {
            let mut end = at;
            while end < bytes.len() && bytes[end] != b'\n' {
                end += 1;
            }
            end
        }
        Some(b'*') => {
            let mut end = at + 2;
            while end + 1 < bytes.len() && !(bytes[end] == b'*' && bytes[end + 1] == b'/') {
                end += 1;
            }
            end + 1
        }
        _ => at,
    }
}

/// The top-level keys of an object literal's body.
fn keys(body: &str) -> BTreeSet<String> {
    let bytes = body.as_bytes();
    let mut found = BTreeSet::new();
    let (mut depth, mut at, mut start) = (0i32, 0usize, true);
    while at < bytes.len() {
        let c = bytes[at];
        match c {
            b'{' | b'[' | b'(' => depth += 1,
            b'}' | b']' | b')' => depth -= 1,
            b',' if depth == 0 => start = true,
            b'/' if matches!(bytes.get(at + 1), Some(b'/' | b'*')) => {
                at = past_comment(bytes, at);
            }
            b'\'' | b'"' | b'`' => {
                let quote = c;
                let from = at + 1;
                at += 1;
                while at < bytes.len() && bytes[at] != quote {
                    if bytes[at] == b'\\' {
                        at += 1;
                    }
                    at += 1;
                }
                if start && depth == 0 && body[at + 1..].trim_start().starts_with(':') {
                    found.insert(body[from..at].to_owned());
                    start = false;
                }
            }
            c if start && depth == 0 && (c.is_ascii_alphabetic() || c == b'_') => {
                let from = at;
                while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                    at += 1;
                }
                if body[at..].trim_start().starts_with(':') {
                    found.insert(body[from..at].to_owned());
                }
                start = false;
                continue;
            }
            c if !c.is_ascii_whitespace() && depth == 0 => start = false,
            _ => {}
        }
        at += 1;
    }
    found
}

#[test]
fn every_page_text_table_has_the_same_keys_in_each_language() {
    for (name, source) in MODULES {
        let at = source
            .find("TEXTS = {")
            .unwrap_or_else(|| panic!("{name} has no TEXTS table"));
        let table = object_at(source, at + "TEXTS = ".len());
        let mut sets = vec![];
        for language in LANGUAGES {
            let marker = [format!("'{language}': {{"), format!("\"{language}\": {{")];
            let marker = if language == "en" {
                vec!["en: {".to_owned(), marker[0].clone(), marker[1].clone()]
            } else {
                marker.to_vec()
            };
            let start = marker
                .iter()
                .find_map(|m| table.find(m.as_str()).map(|i| i + m.len() - 1))
                .unwrap_or_else(|| panic!("{name} lacks {language}"));
            // `table` is a slice of `source`; locate it to reuse object_at.
            let offset = table.as_ptr() as usize - source.as_ptr() as usize;
            sets.push((language, keys(object_at(source, offset + start))));
        }
        let all: BTreeSet<String> = sets.iter().flat_map(|(_, k)| k.iter().cloned()).collect();
        for (language, set) in &sets {
            let missing: Vec<_> = all.difference(set).collect();
            assert!(missing.is_empty(), "{name}: {language} lacks {missing:?}");
            assert!(set.len() > 10, "{name}: {language} table looks empty");
        }
    }
}
