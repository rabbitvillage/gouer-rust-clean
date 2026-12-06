//! 本地記憶庫 (09-30, the user: 「要做」, after the reference bot's newest
//! version, bot.py's spam_lexicon): ads a review model found with little doubt,
//! or that an administrator marked 「✅ 判定正确」, are kept as patterns; a
//! newcomer's message matching one is removed at once, before any AI is
//! asked. 「↩️ 误判解禁」 takes the pattern out and keeps the text as exempt
//! (the reference bot's false_positive_lexicon); since 10-05 the AI is not
//! asked about an exempt text either (`freeing`), and an administrator can
//! take the exemption back (`unfree`). One memory per bot, shared
//! by its groups; the latest patterns also go to the review models as
//! examples.
//!
//! Two departures from the reference bot, both for fewer mistakes: a single
//! telltale word is not kept alone (查档, say, is everyday talk in the
//! owner's groups) but the text it came in, and a text shorter than six
//! characters teaches nothing.
use crate::{bot::lang, db::Database};
use anyhow::Result;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

/// Patterns kept per bot; past this the least used oldest go.
const KEEP: i64 = 2000;
/// A review model's verdict at least this sure is learned from.
pub const LEARN_SCORE: i64 = 80;
/// The shortest text learned, in characters: shorter says too little.
const SHORTEST: usize = 6;
/// The longest text learned (the reference bot's 40): longer ads vary.
const LONGEST: usize = 40;
/// A text is kept by its first characters (the reference bot's 25).
const PREFIX: usize = 25;
/// An exempt text is kept by its first characters.
const EXEMPT: usize = 120;
/// An exempt text shorter than this spares the AI review only a message
/// that is that text and no more (10-05): a few freed words inside a longer
/// message say nothing about the rest of it.
const EXEMPT_WHOLE: usize = 20;
/// The engine a memory verdict names.
pub const ENGINE: &str = "memory";
/// How a pattern matches: `words`, every `+`-joined word appears; `text`,
/// the text appears whole.
const WORDS: &str = "words";
const TEXT: &str = "text";

/// The reference bot's normalize_text_for_ai, with 繁→簡 and lower case so
/// 跑分 and 跑分, APP and app compare alike: invisible characters out, a run
/// of o or O beside a digit read as zeros, blanks as one space.
pub fn normalize(text: &str) -> String {
    let chars: Vec<char> = text
        .chars()
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{feff}'))
        .collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if matches!(chars[i], 'o' | 'O') {
            let mut end = i;
            while end < chars.len() && matches!(chars[end], 'o' | 'O') {
                end += 1;
            }
            let digit_before = i > 0 && chars[i - 1].is_ascii_digit();
            let digit_after = end < chars.len() && chars[end].is_ascii_digit();
            let zero = digit_before || digit_after;
            for c in &chars[i..end] {
                out.push(if zero { '0' } else { *c });
            }
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    let spaced = out.split_whitespace().collect::<Vec<_>>().join(" ");
    lang::fold(&spaced).to_lowercase()
}

/// The telltale words the reference bot picks out of an ad (normalized
/// text: Simplified, lower case).
fn telltale() -> &'static Regex {
    static WORDS: OnceLock<Regex> = OnceLock::new();
    WORDS.get_or_init(|| {
        Regex::new(r"洗米|跑分|代收|代充|日[赚挣入]\s*\d+|一手[a-z]+|二手全球|偶混|大混|已上压|支持担保|公群|查档|开盒|四件套")
            .expect("telltale words")
    })
}

/// What a confirmed ad teaches, and how it matches: two or more telltale
/// words joined by `+` (all must appear), else its first 25 characters.
/// `None` for a text too short or too long to learn from.
pub fn pattern(text: &str) -> Option<(String, &'static str)> {
    let text = normalize(text);
    let length = text.chars().count();
    if !(SHORTEST..=LONGEST).contains(&length) {
        return None;
    }
    let mut words: Vec<&str> = vec![];
    for found in telltale().find_iter(&text) {
        if !words.contains(&found.as_str()) {
            words.push(found.as_str());
        }
    }
    Some(if words.len() >= 2 {
        (words.join("+"), WORDS)
    } else {
        (text.chars().take(PREFIX).collect(), TEXT)
    })
}

fn matches(text: &str, pattern: &str, kind: &str) -> bool {
    if kind == WORDS {
        let mut words = pattern.split('+').filter(|w| !w.is_empty()).peekable();
        words.peek().is_some() && words.all(|w| text.contains(w))
    } else {
        !pattern.is_empty() && text.contains(pattern)
    }
}

/// The texts administrators freed as mistaken, as kept (normalized).
async fn exempt_texts(db: &Database, tenant: &str) -> Result<Vec<String>> {
    Ok(
        sqlx::query_scalar(&db.sql("SELECT pattern FROM ad_memory_exempt WHERE tenant=?"))
            .bind(tenant)
            .fetch_all(&db.pool)
            .await?,
    )
}
/// Whether the freed text `exempt` spares a normalized `text` the AI review:
/// it must be in it; a short one (under `EXEMPT_WHOLE` characters) must be
/// all of it.
fn frees(exempt: &str, text: &str) -> bool {
    if exempt.chars().count() < EXEMPT_WHOLE {
        !exempt.is_empty() && text == exempt
    } else {
        text.contains(exempt)
    }
}
/// Whether a normalized `text` is one of the freed `exempt` texts (`frees`).
fn freed(exempt: &[String], text: &str) -> bool {
    exempt.iter().any(|e| frees(e, text))
}
/// The texts administrators freed as mistaken (「↩️ 誤判解禁」) that spare
/// `text` the review, as kept; none when it is reviewed. The AI review leaves
/// such a text alone as the memory does (10-05, the owner: 「解除了 不记忆本
/// 地词库还是封」: freed from the memory, the same words went to the models
/// again and were removed again).
pub async fn freeing(db: &Database, tenant: &str, text: &str) -> Result<Vec<String>> {
    let text = normalize(text);
    if text.is_empty() {
        return Ok(vec![]);
    }
    Ok(exempt_texts(db, tenant)
        .await?
        .into_iter()
        .filter(|e| frees(e, &text))
        .collect())
}
/// What a freed text goes by on a button (10-05, the user: 「誤判的取消按鈕
/// 要加一下」): the first eight bytes of its SHA-256, in hex. A button
/// carries marks, never the text, which may be longer than a button holds.
pub fn mark(exempt: &str) -> String {
    Sha256::digest(exempt.as_bytes())[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
/// Take back the freed texts that go by `marks` (「↪️ 取消誤判」): the memory
/// and the models meet them again. How many went; none when they were
/// taken back before.
pub async fn unfree(db: &Database, tenant: &str, marks: &[&str]) -> Result<u64> {
    let mut gone = 0;
    for exempt in exempt_texts(db, tenant).await? {
        if marks.contains(&mark(&exempt).as_str()) {
            gone +=
                sqlx::query(&db.sql("DELETE FROM ad_memory_exempt WHERE tenant=? AND pattern=?"))
                    .bind(tenant)
                    .bind(&exempt)
                    .execute(&db.pool)
                    .await?
                    .rows_affected();
        }
    }
    Ok(gone)
}
/// What the memory knows of a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Known {
    /// An administrator freed it as mistaken: not for the models either.
    Freed,
    /// An ad: the pattern it is caught by, and why that was kept.
    Ad(String, String),
    Nothing,
}
/// What the memory knows of `text`: freed as mistaken (`freeing`), or caught
/// by a pattern unless an exempt text is in it.
pub async fn know(db: &Database, tenant: &str, text: &str) -> Result<Known> {
    lookup(db, tenant, text, true).await
}
/// `know` without counting a hit: what a test on the web page asks.
pub async fn check(db: &Database, tenant: &str, text: &str) -> Result<Known> {
    lookup(db, tenant, text, false).await
}
async fn lookup(db: &Database, tenant: &str, text: &str, count: bool) -> Result<Known> {
    let text = normalize(text);
    if text.is_empty() {
        return Ok(Known::Nothing);
    }
    let exempt = exempt_texts(db, tenant).await?;
    if freed(&exempt, &text) {
        return Ok(Known::Freed);
    }
    if exempt
        .iter()
        .any(|e| !e.is_empty() && text.contains(e.as_str()))
    {
        return Ok(Known::Nothing);
    }
    let kept: Vec<(String, String, String)> = sqlx::query_as(&db.sql(
        "SELECT pattern,kind,reason FROM ad_memory WHERE tenant=? ORDER BY hits DESC,created_at DESC LIMIT ?",
    ))
    .bind(tenant)
    .bind(KEEP)
    .fetch_all(&db.pool)
    .await?;
    let Some((pattern, _, reason)) = kept
        .into_iter()
        .find(|(pattern, kind, _)| matches(&text, pattern, kind))
    else {
        return Ok(Known::Nothing);
    };
    if count {
        sqlx::query(&db.sql("UPDATE ad_memory SET hits=hits+1 WHERE tenant=? AND pattern=?"))
            .bind(tenant)
            .bind(&pattern)
            .execute(&db.pool)
            .await?;
    }
    Ok(Known::Ad(pattern, reason))
}
/// The pattern `text` is caught by, with why it was kept, unless an exempt
/// text is in it.
pub async fn recall(db: &Database, tenant: &str, text: &str) -> Result<Option<(String, String)>> {
    Ok(match know(db, tenant, text).await? {
        Known::Ad(pattern, reason) => Some((pattern, reason)),
        Known::Freed | Known::Nothing => None,
    })
}

/// Keep what `text` teaches (`source`: `ai` or `admin`), why, unless an
/// exempt text is in it. The pattern kept, if any.
pub async fn learn(
    db: &Database,
    tenant: &str,
    text: &str,
    reason: &str,
    source: &str,
    at: i64,
) -> Result<Option<String>> {
    let Some((pattern, kind)) = pattern(text) else {
        return Ok(None);
    };
    let normalized = normalize(text);
    if exempt_texts(db, tenant)
        .await?
        .iter()
        .any(|e| !e.is_empty() && normalized.contains(e.as_str()))
    {
        return Ok(None);
    }
    let reason: String = reason.chars().take(200).collect();
    sqlx::query(&db.sql(
        "INSERT OR IGNORE INTO ad_memory (tenant,pattern,kind,reason,source,created_at) VALUES (?,?,?,?,?,?)",
    ))
    .bind(tenant)
    .bind(&pattern)
    .bind(kind)
    .bind(&reason)
    .bind(source)
    .bind(at)
    .execute(&db.pool)
    .await?;
    sqlx::query(
        &db.sql("UPDATE ad_memory SET reason=?,source=?,created_at=? WHERE tenant=? AND pattern=?"),
    )
    .bind(&reason)
    .bind(source)
    .bind(at)
    .bind(tenant)
    .bind(&pattern)
    .execute(&db.pool)
    .await?;
    trim(db, tenant).await?;
    Ok(Some(pattern))
}
/// Past KEEP, the least used oldest go: what the AI learned first, so a
/// pattern a person taught (in a group or on the web page, 10-20) is not
/// pushed out by the AI's.
async fn trim(db: &Database, tenant: &str) -> Result<()> {
    let count: i64 = sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM ad_memory WHERE tenant=?"))
        .bind(tenant)
        .fetch_one(&db.pool)
        .await?;
    if count > KEEP {
        let dropped: Vec<String> = sqlx::query_scalar(&db.sql(
            "SELECT pattern FROM ad_memory WHERE tenant=? ORDER BY CASE WHEN source='ai' THEN 0 ELSE 1 END,hits,created_at LIMIT ?",
        ))
        .bind(tenant)
        .bind(count - KEEP)
        .fetch_all(&db.pool)
        .await?;
        for old in dropped {
            sqlx::query(&db.sql("DELETE FROM ad_memory WHERE tenant=? AND pattern=?"))
                .bind(tenant)
                .bind(&old)
                .execute(&db.pool)
                .await?;
        }
    }
    Ok(())
}

/// An administrator freed the member as mistaken: what `text` teaches and
/// the pattern it was caught by (if it was) go, and the text is kept as
/// exempt, so it is neither caught nor learned again. The exempt text as
/// kept (what `mark` and `unfree` go by), if there is one.
pub async fn forget(
    db: &Database,
    tenant: &str,
    text: &str,
    caught_by: Option<&str>,
    at: i64,
) -> Result<Option<String>> {
    let taught = pattern(text).map(|(pattern, _)| pattern);
    for pattern in [taught.as_deref(), caught_by].into_iter().flatten() {
        sqlx::query(&db.sql("DELETE FROM ad_memory WHERE tenant=? AND pattern=?"))
            .bind(tenant)
            .bind(pattern)
            .execute(&db.pool)
            .await?;
    }
    let exempt: String = normalize(text).chars().take(EXEMPT).collect();
    if !exempt.is_empty() {
        sqlx::query(&db.sql(
            "INSERT OR IGNORE INTO ad_memory_exempt (tenant,pattern,created_at) VALUES (?,?,?)",
        ))
        .bind(tenant)
        .bind(&exempt)
        .bind(at)
        .execute(&db.pool)
        .await?;
    }
    Ok((!exempt.is_empty()).then_some(exempt))
}

/// The latest patterns and why, for the review models to compare (the
/// reference bot's dynamic examples).
pub async fn examples(db: &Database, tenant: &str, count: i64) -> Result<Vec<String>> {
    let rows: Vec<(String, String)> = sqlx::query_as(&db.sql(
        "SELECT pattern,reason FROM ad_memory WHERE tenant=? ORDER BY created_at DESC LIMIT ?",
    ))
    .bind(tenant)
    .bind(count)
    .fetch_all(&db.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(pattern, reason)| format!("样本「{pattern}」→ 违规：{reason}"))
        .collect())
}

/// How many patterns and exempt texts the bot keeps.
pub async fn size(db: &Database, tenant: &str) -> Result<(i64, i64)> {
    let kept: i64 = sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM ad_memory WHERE tenant=?"))
        .bind(tenant)
        .fetch_one(&db.pool)
        .await?;
    let exempt: i64 =
        sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM ad_memory_exempt WHERE tenant=?"))
            .bind(tenant)
            .fetch_one(&db.pool)
            .await?;
    Ok((kept, exempt))
}

// 網頁後台的記憶庫 (10-20, 1.1 補五十四; 使用者「再補一個AI手動輸入的記憶庫，就是當今天
// AI認不出是廣告或違規被管理員手動輸入的這個檢索與新增的庫」): the memory looked
// through, added to and pruned by hand on the web page.

/// Where a pattern came from: the AI (`ai`), an operator's word in a group
/// (`admin`: 「测」, 「✅ 判定正確」, 「🚫 這是廣告」), or the web page
/// (`manual`).
pub const MANUAL: &str = "manual";
/// The most words a hand-made combination takes, and its longest form.
pub const HAND_WORDS: usize = 6;
const HAND_LONGEST: usize = 120;

/// One kept pattern, as the page lists it.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Entry {
    pub pattern: String,
    /// `words` (every `+`-joined word appears) or `text` (the text appears).
    pub kind: String,
    pub reason: String,
    pub source: String,
    pub hits: i64,
    pub created_at: i64,
}
/// Which patterns a listing shows: all, those a person taught (`admin`,
/// `manual`), or those the AI learned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    All,
    Taught,
    Learned,
}
/// A search word as a LIKE pattern, its wildcards taken literally.
fn like(query: &str) -> String {
    let mut out = String::from("%");
    for c in query.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}
/// The patterns kept (`query` in the pattern, as normalized, or in why it
/// was kept), newest first: how many there are, and `limit` of them from
/// `offset`.
pub async fn list(
    db: &Database,
    tenant: &str,
    query: &str,
    kept: Kept,
    offset: i64,
    limit: i64,
) -> Result<(i64, Vec<Entry>)> {
    let source = match kept {
        Kept::All => "",
        Kept::Taught => " AND source<>'ai'",
        Kept::Learned => " AND source='ai'",
    };
    let query = query.trim();
    let search = if query.is_empty() {
        ""
    } else {
        " AND (pattern LIKE ? ESCAPE '\\' OR LOWER(reason) LIKE ? ESCAPE '\\')"
    };
    let (by_pattern, by_reason) = (like(&normalize(query)), like(&query.to_lowercase()));
    let count_sql = db.sql(&format!(
        "SELECT COUNT(*) FROM ad_memory WHERE tenant=?{source}{search}"
    ));
    let mut total = sqlx::query_scalar::<_, i64>(&count_sql).bind(tenant);
    if !query.is_empty() {
        total = total.bind(by_pattern.clone()).bind(by_reason.clone());
    }
    let total = total.fetch_one(&db.pool).await?;
    let sql = db.sql(&format!(
        "SELECT pattern,kind,reason,source,hits,created_at FROM ad_memory WHERE tenant=?{source}{search} ORDER BY created_at DESC,pattern LIMIT ? OFFSET ?"
    ));
    let mut rows =
        sqlx::query_as::<_, (String, String, String, String, i64, i64)>(&sql).bind(tenant);
    if !query.is_empty() {
        rows = rows.bind(by_pattern).bind(by_reason);
    }
    let rows = rows.bind(limit).bind(offset).fetch_all(&db.pool).await?;
    Ok((
        total,
        rows.into_iter()
            .map(|(pattern, kind, reason, source, hits, created_at)| Entry {
                pattern,
                kind,
                reason,
                source,
                hits,
                created_at,
            })
            .collect(),
    ))
}
/// The texts freed as mistaken (`query` in them), newest first: how many,
/// and `limit` of them from `offset`, with when.
pub async fn list_freed(
    db: &Database,
    tenant: &str,
    query: &str,
    offset: i64,
    limit: i64,
) -> Result<(i64, Vec<(String, i64)>)> {
    let query = normalize(query.trim());
    let search = if query.is_empty() {
        ""
    } else {
        " AND pattern LIKE ? ESCAPE '\\'"
    };
    let count_sql = db.sql(&format!(
        "SELECT COUNT(*) FROM ad_memory_exempt WHERE tenant=?{search}"
    ));
    let mut total = sqlx::query_scalar::<_, i64>(&count_sql).bind(tenant);
    if !query.is_empty() {
        total = total.bind(like(&query));
    }
    let total = total.fetch_one(&db.pool).await?;
    let sql = db.sql(&format!(
        "SELECT pattern,created_at FROM ad_memory_exempt WHERE tenant=?{search} ORDER BY created_at DESC,pattern LIMIT ? OFFSET ?"
    ));
    let mut rows = sqlx::query_as::<_, (String, i64)>(&sql).bind(tenant);
    if !query.is_empty() {
        rows = rows.bind(like(&query));
    }
    Ok((
        total,
        rows.bind(limit).bind(offset).fetch_all(&db.pool).await?,
    ))
}

/// How a person gives the page an ad: its text as pasted, or the words that
/// make one (all of them in a message).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hand {
    Text,
    Words,
}
/// Why a hand-made pattern is not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// A pasted text under six characters says too little.
    Short,
    /// No word, too many, a word under two characters, or one word alone
    /// under four (it would catch everyday talk).
    Words,
    /// The combination is too long to keep.
    Long,
    /// A text freed as mistaken is in it: free it first.
    Freed,
}
/// What a pasted ad or a combination of words would keep, as `learn` keeps
/// what a group teaches: two or more telltale words of a pasted text, else
/// its first 25 characters (any length here: a person chose the text); the
/// words given, normalized, each once, in one order.
pub fn by_hand(hand: Hand, text: &str) -> std::result::Result<(String, &'static str), Refused> {
    match hand {
        Hand::Text => {
            let text = normalize(text);
            if text.chars().count() < SHORTEST {
                return Err(Refused::Short);
            }
            let mut words: Vec<&str> = vec![];
            for found in telltale().find_iter(&text) {
                if !words.contains(&found.as_str()) {
                    words.push(found.as_str());
                }
            }
            Ok(if words.len() >= 2 {
                (words.join("+"), WORDS)
            } else {
                (text.chars().take(PREFIX).collect(), TEXT)
            })
        }
        Hand::Words => {
            let mut words: Vec<String> = vec![];
            for raw in text.split(|c: char| c.is_whitespace() || "+,，、;；".contains(c)) {
                let word = normalize(raw);
                if !word.is_empty() && !words.contains(&word) {
                    words.push(word);
                }
            }
            // In one order, so the same words are one pattern however typed.
            words.sort();
            let short = words.iter().any(|w| w.chars().count() < 2);
            let alone = words.len() == 1 && words[0].chars().count() < 4;
            if words.is_empty() || words.len() > HAND_WORDS || short || alone {
                return Err(Refused::Words);
            }
            let pattern = words.join("+");
            if pattern.chars().count() > HAND_LONGEST {
                return Err(Refused::Long);
            }
            Ok((pattern, WORDS))
        }
    }
}
/// Whether a freed text is in `text` (normalized), which keeps it from being
/// learned, as in `learn`.
pub async fn freed_in(db: &Database, tenant: &str, text: &str) -> Result<bool> {
    let text = normalize(text);
    Ok(exempt_texts(db, tenant)
        .await?
        .iter()
        .any(|e| !e.is_empty() && text.contains(e.as_str())))
}
/// Whether `pattern` is kept already.
pub async fn kept(db: &Database, tenant: &str, pattern: &str) -> Result<bool> {
    Ok(sqlx::query_scalar::<_, i64>(
        &db.sql("SELECT COUNT(*) FROM ad_memory WHERE tenant=? AND pattern=?"),
    )
    .bind(tenant)
    .bind(pattern)
    .fetch_one(&db.pool)
    .await?
        > 0)
}
/// Keep a pattern a person made on the web page (`by_hand`), why: as
/// `manual`, newest. Whether it was kept before (it is renewed then).
pub async fn teach(
    db: &Database,
    tenant: &str,
    pattern: &str,
    kind: &str,
    reason: &str,
    at: i64,
) -> Result<bool> {
    let before = kept(db, tenant, pattern).await?;
    let reason: String = reason.trim().chars().take(200).collect();
    sqlx::query(&db.sql(
        "INSERT OR IGNORE INTO ad_memory (tenant,pattern,kind,reason,source,created_at) VALUES (?,?,?,?,?,?)",
    ))
    .bind(tenant)
    .bind(pattern)
    .bind(kind)
    .bind(&reason)
    .bind(MANUAL)
    .bind(at)
    .execute(&db.pool)
    .await?;
    sqlx::query(&db.sql(
        "UPDATE ad_memory SET kind=?,reason=?,source=?,created_at=? WHERE tenant=? AND pattern=?",
    ))
    .bind(kind)
    .bind(&reason)
    .bind(MANUAL)
    .bind(at)
    .bind(tenant)
    .bind(pattern)
    .execute(&db.pool)
    .await?;
    trim(db, tenant).await?;
    Ok(before)
}
/// Forget one pattern (from the web page): messages like it go to the AI
/// again. How many went.
pub async fn remove(db: &Database, tenant: &str, pattern: &str) -> Result<u64> {
    Ok(
        sqlx::query(&db.sql("DELETE FROM ad_memory WHERE tenant=? AND pattern=?"))
            .bind(tenant)
            .bind(pattern)
            .execute(&db.pool)
            .await?
            .rows_affected(),
    )
}
