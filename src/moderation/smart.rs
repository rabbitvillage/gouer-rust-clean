//! 入群驗證「智慧」模式 (整合計畫步驟 13; 09-28 使用者逐項核對「題庫出題、AI
//! 判斷」): the member is asked a common-knowledge question from the bank
//! (assets/verify_questions.json, in their language) and answers in their own
//! words in the private chat. An answer that folds to one of the question's
//! standard answers (Traditional or Simplified, full- or half-width, Chinese
//! numerals or digits, `fold`) passes at once, without the AI; one with a
//! link, an @ or over `ANSWER_MAX` characters is simply wrong; any other goes
//! to the owners' AI service, one `verify_judge` job at a time (beside the
//! job lanes, see runtime::off_lane), where the review models race to judge
//! it (`ai::Reviewer::judge_answer`). A wrong verdict counts as any wrong
//! answer; no verdict (the service slow, failing or switched off since, or
//! a reply without one, which the member's words can bring about) counts
//! nothing the first `auth::MAX_UNJUDGED` times in a challenge, and as a
//! wrong answer after. Chosen only while the owners' AI service is ready; a
//! group that has it all the same gives newcomers a sum (`auth::plan`). The
//! challenge itself lives in `auth`.
//!
//! The bank, the folding and the limits are provisional (業主 has not seen
//! the questions): an AI-driven bot answers such questions as easily as a
//! person, so the mode keeps out simple scripts, no more.
use super::auth::{self, Typed};
use crate::{bot::engine::Engine, bot::lang, db::Job};
use anyhow::{Context, Result};
use rand::seq::SliceRandom;
use serde::Deserialize;
use serde_json::json;
use std::sync::OnceLock;

/// The background job that has the AI judge one answer.
pub const KIND: &str = "verify_judge";
/// Longer answers are wrong without asking the AI (09-28 plan: 64).
pub const ANSWER_MAX: usize = 64;

/// A question of the bank: its words in each language and its standard
/// answers (any script and form; they are compared folded).
#[derive(Debug, Deserialize)]
pub struct Question {
    pub id: String,
    q: Texts,
    #[serde(rename = "a")]
    pub answers: Vec<String>,
    #[serde(skip)]
    folded: Vec<String>,
}
#[derive(Debug, Deserialize)]
struct Texts {
    #[serde(rename = "zh-CN")]
    simplified: String,
    #[serde(rename = "zh-TW")]
    traditional: String,
    en: String,
}
impl Question {
    /// The question in `language` (Traditional Chinese for any other).
    pub fn text(&self, language: &str) -> &str {
        lang::choose(
            language,
            &self.q.traditional,
            &self.q.simplified,
            &self.q.en,
        )
    }
}

/// The bank, compiled in (assets/verify_questions.json).
pub fn bank() -> &'static [Question] {
    static BANK: OnceLock<Vec<Question>> = OnceLock::new();
    BANK.get_or_init(|| {
        let mut bank: Vec<Question> =
            serde_json::from_str(include_str!("../../assets/verify_questions.json"))
                .expect("checked-in verification questions");
        for question in &mut bank {
            question.folded = question.answers.iter().map(|a| fold(a)).collect();
        }
        bank
    })
}
/// A question for a new challenge.
pub fn pick() -> &'static Question {
    bank()
        .choose(&mut rand::rngs::OsRng)
        .expect("the question bank is not empty")
}
/// Another question than `id` (🔄, or three wrong answers in a row).
pub fn pick_other(id: &str) -> &'static Question {
    let others: Vec<&Question> = bank().iter().filter(|q| q.id != id).collect();
    others
        .choose(&mut rand::rngs::OsRng)
        .copied()
        .unwrap_or_else(pick)
}
/// The question a challenge asks; one the bank no longer has (an upgrade
/// took it away while a challenge waited) reads as the bank's first, the
/// same everywhere it is shown, matched and judged.
pub fn question(id: &str) -> &'static Question {
    bank()
        .iter()
        .find(|q| q.id == id)
        .unwrap_or_else(|| &bank()[0])
}

/// An answer as compared: Simplified, half-width, lower case, letters and
/// digits only (spaces and punctuation go), and Chinese numerals as digits
/// (「十二」「二十四」 are 12 and 24; 「一二」 without 十百千 is 12 too).
pub fn fold(text: &str) -> String {
    let plain: String = lang::fold(text)
        .chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            c => c,
        })
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect();
    let mut out = String::with_capacity(plain.len());
    let mut run = String::new();
    for c in plain.chars() {
        if digit(c).is_some() || unit(c).is_some() {
            run.push(c);
            continue;
        }
        out.push_str(&numerals(&run));
        run.clear();
        out.push(c);
    }
    out.push_str(&numerals(&run));
    out
}
fn digit(c: char) -> Option<u64> {
    match c {
        '零' | '〇' => Some(0),
        '两' => Some(2),
        _ => "一二三四五六七八九"
            .chars()
            .position(|d| d == c)
            .map(|d| d as u64 + 1),
    }
}
fn unit(c: char) -> Option<u64> {
    match c {
        '十' => Some(10),
        '百' => Some(100),
        '千' => Some(1000),
        _ => None,
    }
}
/// A run of Chinese numerals as digits: counted with 十百千 (三百六十五 is
/// 365), else read digit by digit (一二三四 is 1234).
fn numerals(run: &str) -> String {
    if run.is_empty() {
        return String::new();
    }
    if !run.chars().any(|c| unit(c).is_some()) {
        return run
            .chars()
            .filter_map(digit)
            .map(|d| d.to_string())
            .collect();
    }
    let (mut total, mut current) = (0u64, 0u64);
    for c in run.chars() {
        match (digit(c), unit(c)) {
            (Some(d), _) => current = d,
            (_, Some(u)) => {
                total += current.max(1) * u;
                current = 0;
            }
            _ => {}
        }
    }
    (total + current).to_string()
}
/// Wrong without asking the AI: a link, an @ (someone to contact), or longer
/// than any answer needs to be (09-28 plan).
pub fn suspicious(text: &str) -> bool {
    let plain: String = text
        .chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            c => c,
        })
        .flat_map(char::to_lowercase)
        .collect();
    text.trim().chars().count() > ANSWER_MAX
        || ["http", "://", "t.me", "www.", "@"]
            .iter()
            .any(|mark| plain.contains(mark))
}
/// Whether `text` answers question `id` as one of its standard answers,
/// without the AI.
pub fn local_match(id: &str, text: &str) -> bool {
    if suspicious(text) {
        return false;
    }
    let typed = fold(text);
    !typed.is_empty() && question(id).folded.contains(&typed)
}

/// Run a queued judgement (`verify_judge`, queued by `auth::typed`): the AI
/// judges the answer while nothing holds the database, then the verdict
/// counts, and the member is told, together. An answer that no longer waits
/// (passed, timed out, another question or a newer answer since) is left.
pub async fn run(engine: &Engine, job: &Job, at: i64) -> Result<()> {
    let scope = engine.scope(job.chat);
    let user = job.body["user"].as_i64().context("missing user")?;
    let nonce = job.body["nonce"].as_str().context("missing nonce")?;
    let judged = job.body["judged"]
        .as_i64()
        .context("missing answer number")?;
    let answer = job.body["answer"].as_str().unwrap_or_default();
    let Some(challenge) = auth::judging(&engine.db, &scope, user, nonce, judged).await? else {
        return engine
            .db
            .finish_job(&job.id, "done", "answer no longer judged", at)
            .await;
    };
    let asked = question(&challenge.question);
    // Switched off since, or the key cannot be opened (ENCRYPTION_KEY
    // changed): no verdict, which costs the member nothing at first (see
    // `auth::judged`).
    let reviewer = match engine.ai.reviewer(&engine.db, &engine.tenant).await {
        Ok(reviewer) => reviewer,
        Err(error) => {
            tracing::warn!(%error, "smart verification cannot reach the AI service");
            None
        }
    };
    let began = std::time::Instant::now();
    let verdict = match reviewer {
        Some(reviewer) => {
            reviewer
                .judge_answer(asked.text("zh-CN"), &asked.answers.join(" / "), answer, at)
                .await
        }
        None => None,
    };
    tracing::info!(
        correct = ?verdict,
        elapsed_ms = began.elapsed().as_millis() as u64,
        "smart verify verdict"
    );
    // Read before the transaction: the pool may have a single connection.
    let (language, _) = engine.db.preferences(&engine.tenant, user).await?;
    let title = engine.verify_title(scope.chat).await;
    let mut tx = engine.db.pool.begin().await?;
    let Some(outcome) = auth::judged(
        &engine.db, &mut tx, &scope, user, nonce, judged, verdict, &language, at,
    )
    .await?
    else {
        tx.rollback().await?;
        return engine
            .db
            .finish_job(&job.id, "done", "answer no longer judged", at)
            .await;
    };
    if let Typed::Locked { now: true } = outcome {
        engine
            .db
            .audit_tx(
                &mut tx,
                &scope,
                user,
                "verification_locked",
                &json!({"wrong":auth::MAX_WRONG}),
            )
            .await?;
    }
    let effects = crate::bot::verify::told(scope.chat, user, &outcome, &title, &language, at)?;
    engine
        .db
        .enqueue_effects_tx(&mut tx, &job.id, &job.tenant, &effects, at)
        .await?;
    tx.commit().await?;
    engine.db.finish_job(&job.id, "done", "", at).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bank_is_complete_and_its_answers_fold_alike() {
        let bank = bank();
        assert!((35..=60).contains(&bank.len()), "{}", bank.len());
        let mut ids: Vec<&str> = bank.iter().map(|q| q.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), bank.len(), "ids are unique");
        for q in bank {
            for language in ["zh-CN", "zh-TW", "en"] {
                assert!(!q.text(language).trim().is_empty(), "{}/{language}", q.id);
            }
            assert_ne!(q.text("zh-CN"), q.text("en"), "{}", q.id);
            assert!(!q.answers.is_empty(), "{}", q.id);
            for answer in &q.answers {
                assert!(local_match(&q.id, answer), "{}: {answer}", q.id);
                assert!(!suspicious(answer), "{}: {answer}", q.id);
            }
            // Every question has an answer a Chinese reader types and one
            // an English reader does.
            assert!(
                q.answers.iter().any(|a| !a.is_ascii()) && q.answers.iter().any(|a| a.is_ascii()),
                "{}",
                q.id
            );
        }
    }
    #[test]
    fn answers_fold_scripts_widths_and_numerals() {
        assert_eq!(fold("十二"), "12");
        assert_eq!(fold("二十四"), "24");
        assert_eq!(fold("三百六十五"), "365");
        assert_eq!(fold("一百零五"), "105");
        assert_eq!(fold("一二三四"), "1234");
        assert_eq!(fold("两"), "2");
        assert_eq!(fold("十二个月"), "12个月");
        assert_eq!(fold("１２"), "12");
        assert_eq!(fold(" Twenty-Four! "), "twentyfour");
        assert_eq!(fold("藍色。"), "蓝色");
        assert!(local_match("months", "12"));
        assert!(local_match("months", " 十二 "));
        assert!(local_match("months", "Twelve"));
        assert!(local_match("months", "１２。"));
        assert!(!local_match("months", "十二个月"));
        assert!(!local_match("months", ""));
        assert!(!local_match("months", "？"));
        assert!(local_match("sky", "藍色"));
        assert!(local_match("sky", "天藍"));
        assert!(local_match("day_hours", "二十四"));
        assert!(local_match("day_hours", "twenty four"));
        assert!(local_match("fish", "水裡"));
        // A standard answer with a link or an @ is still wrong.
        assert!(!local_match("months", "12 @someone"));
        assert!(!local_match("months", "12 t.me/x"));
        assert!(suspicious("https://example.com"));
        assert!(suspicious("加我 ＠someone"));
        assert!(suspicious("see T.ME/x"));
        assert!(suspicious(&"好".repeat(ANSWER_MAX + 1)));
        assert!(!suspicious(&"好".repeat(ANSWER_MAX)));
        assert!(!suspicious("十二个月"));
        // An unknown question reads as the bank's first everywhere.
        assert_eq!(question("gone").id, bank()[0].id);
        for _ in 0..50 {
            assert_ne!(pick_other("months").id, "months");
        }
    }
}
