use serde_json::Value;
use std::{collections::HashMap, sync::OnceLock};

pub fn text(language: &str, key: &str) -> String {
    static TEXT: OnceLock<Value> = OnceLock::new();
    let data = TEXT.get_or_init(|| {
        serde_json::from_str(include_str!("../../assets/languages.json"))
            .expect("checked-in language resource")
    });
    data.get(language)
        .and_then(|v| v.get(key))
        .and_then(Value::as_str)
        .or_else(|| data["zh-TW"][key].as_str())
        .unwrap_or(key)
        .to_owned()
}
pub fn choose<'a>(
    language: &str,
    traditional: &'a str,
    simplified: &'a str,
    english: &'a str,
) -> &'a str {
    match language {
        "zh-CN" => simplified,
        "en" => english,
        _ => traditional,
    }
}
/// Deployment default for users without a stored preference. Set by
/// GOUER_DEFAULT_LANGUAGE / GOUER_DEFAULT_TIMEZONE; the built-in default keeps
/// existing tests and installations unchanged.
pub fn default_language() -> String {
    match std::env::var("GOUER_DEFAULT_LANGUAGE").as_deref() {
        Ok(l @ ("zh-TW" | "zh-CN" | "en")) => l.into(),
        _ => "zh-TW".into(),
    }
}
pub fn default_timezone() -> String {
    std::env::var("GOUER_DEFAULT_TIMEZONE")
        .ok()
        .filter(|tz| tz.parse::<chrono_tz::Tz>().is_ok())
        .unwrap_or_else(|| "Asia/Taipei".into())
}
/// Taiwan terms OpenCC's tw2sp replaces with mainland computing words that
/// read wrong in this bot's messages, where the mainland says them as they
/// are (查詢 stays 查询, not 查找; 啟用 stays 启用, not 激活; 智慧 is the
/// verification mode's name). Provisional (09-29): add a word here rather
/// than editing the generated table.
const KEEP: [&str; 16] = [
    "查詢", "啟用", "開啟", "執行", "複製", "資料", "智慧", "程序", "行程", "文件", "物件", "社群",
    "核心", "整合", "影像", "序列",
];
/// One OpenCC dictionary, and per first character the longest key that
/// starts with it (in characters), so most places cost a single lookup.
struct Dictionary {
    entries: HashMap<String, String>,
    longest: HashMap<char, usize>,
}
impl Dictionary {
    fn new(entries: HashMap<String, String>) -> Self {
        let mut longest = HashMap::new();
        for key in entries.keys() {
            if let Some(first) = key.chars().next() {
                let most = longest.entry(first).or_insert(0);
                *most = (*most).max(key.chars().count());
            }
        }
        Self { entries, longest }
    }
    /// The longest key at character `at` of `text` (`bounds` are its
    /// characters' byte offsets and its length): the key's length in
    /// characters and its value.
    fn at<'a>(&'a self, text: &str, bounds: &[usize], at: usize) -> Option<(usize, &'a str)> {
        let first = text[bounds[at]..].chars().next()?;
        let most = (*self.longest.get(&first)?).min(bounds.len() - 1 - at);
        (1..=most).rev().find_map(|n| {
            self.entries
                .get(&text[bounds[at]..bounds[at + n]])
                .map(|value| (n, value.as_str()))
        })
    }
}
/// OpenCC's tw2sp tables (assets/licenses/OpenCC-t2s.md): Traditional
/// characters, Traditional phrases (TSPhrases) and, in the order OpenCC
/// tries them, Taiwan terms and variants (TWPhrasesRev,
/// TWVariantsRevPhrases, TWVariantsRev).
struct Tables {
    characters: HashMap<char, char>,
    phrases: Dictionary,
    taiwan: Vec<Dictionary>,
}
fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let characters: HashMap<String, String> =
            serde_json::from_str(include_str!("../../assets/t2s.json"))
                .expect("checked-in conversion table");
        #[derive(serde::Deserialize)]
        struct Phrases {
            phrases: HashMap<String, String>,
            taiwan: Vec<HashMap<String, String>>,
        }
        let phrases: Phrases = serde_json::from_str(include_str!("../../assets/t2s_phrases.json"))
            .expect("checked-in phrase table");
        Tables {
            characters: characters
                .into_iter()
                .filter_map(|(k, v)| Some((k.chars().next()?, v.chars().next()?)))
                .collect(),
            phrases: Dictionary::new(phrases.phrases),
            taiwan: phrases
                .taiwan
                .into_iter()
                .map(|mut table| {
                    table.retain(|key, _| !KEEP.contains(&key.as_str()));
                    Dictionary::new(table)
                })
                .collect(),
        }
    })
}
/// Words typed in either script, as compared (設定, 设定 and 設置 are not the
/// same word, but 設定 and 设定 are): Simplified character by character, no
/// phrases, so a word matches whatever surrounds it. Cheap enough for every
/// group message.
pub fn fold(text: &str) -> String {
    let characters = &tables().characters;
    text.chars()
        .map(|c| *characters.get(&c).unwrap_or(&c))
        .collect()
}
/// Traditional (Taiwan) text as mainland Simplified, the way OpenCC's tw2sp
/// does it: split at the Traditional phrases, then in each piece Taiwan terms
/// to mainland ones (訊息 → 消息, 軟體 → 軟件), then Traditional phrases (the
/// longest match) and single characters.
fn simplify(text: &str, out: &mut String) {
    let tables = tables();
    let bounds: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    // OpenCC's segmentation: every Traditional phrase is a piece of its own,
    // the text between them another.
    let (mut start, mut at) = (0, 0);
    while at + 1 < bounds.len() {
        match tables.phrases.at(text, &bounds, at) {
            Some((n, _)) => {
                convert(&text[bounds[start]..bounds[at]], out);
                convert(&text[bounds[at]..bounds[at + n]], out);
                at += n;
                start = at;
            }
            None => at += 1,
        }
    }
    convert(&text[bounds[start]..], out);
}
/// One piece: Taiwan terms first (the first dictionary with a match wins, as
/// OpenCC's groups do), then phrases and characters.
fn convert(piece: &str, out: &mut String) {
    if piece.is_empty() {
        return;
    }
    let tables = tables();
    let mainland = replace(piece, &tables.taiwan, None);
    out.push_str(&replace(
        &mainland,
        std::slice::from_ref(&tables.phrases),
        Some(&tables.characters),
    ));
}
fn replace(
    text: &str,
    dictionaries: &[Dictionary],
    characters: Option<&HashMap<char, char>>,
) -> String {
    let bounds: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at + 1 < bounds.len() {
        if let Some((n, value)) = dictionaries.iter().find_map(|d| d.at(text, &bounds, at)) {
            out.push_str(value);
            at += n;
            continue;
        }
        let c = text[bounds[at]..].chars().next().unwrap_or_default();
        out.push(characters.and_then(|m| m.get(&c)).copied().unwrap_or(c));
        at += 1;
    }
    out
}
/// Hard-coded messages are written in Traditional Chinese (Taiwan). For
/// Simplified readers they are converted with OpenCC's tw2sp tables (09-29:
/// mainland words too, 訊息 → 消息, not only characters; see `simplify`).
/// Text already written in Simplified must not come here: a Taiwan term that
/// is spelt the same in both scripts would still be replaced. Fully localized
/// strings should still go through `choose` or the UI tables.
pub fn localize(language: &str, text: &str) -> String {
    if language != "zh-CN" {
        return text.to_owned();
    }
    // Member names sit inside this bot's own mention links and keep their
    // script. User text is HTML-escaped, so a literal `<a ` is always ours.
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<a ") {
        let (before, link) = rest.split_at(start);
        simplify(before, &mut out);
        let end = link.find("</a>").map_or(link.len(), |i| i + 4);
        out.push_str(&link[..end]);
        rest = &link[end..];
    }
    simplify(rest, &mut out);
    out
}
pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
