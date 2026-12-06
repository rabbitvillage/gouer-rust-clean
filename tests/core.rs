use gouer::{
    content::schedule::{Night, Schedule},
    db::Database,
    engagement::points,
    model::{Message, Scope, User},
    moderation::{auth, rules},
};
use serde_json::json;

async fn database() -> Database {
    let db = Database::connect(
        &std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "sqlite::memory:".into()),
    )
    .await
    .unwrap();
    db.migrate().await.unwrap();
    db
}
fn scope() -> Scope {
    Scope {
        tenant: uuid::Uuid::new_v4().simple().to_string(),
        chat: -1001,
    }
}
fn message(text: &str) -> Message {
    serde_json::from_value(json!({"message_id":1,"date":1800000000,"chat":{"id":-1001,"type":"supergroup"},"from":{"id":42,"first_name":"Tester","is_bot":false},"text":text})).unwrap()
}

#[tokio::test]
async fn accounting_is_idempotent_and_insufficient_debit_rolls_back() {
    let db = database().await;
    let s = scope();
    assert!(
        points::adjust(&db, &s, 42, 10, "seed", "admin")
            .await
            .unwrap()
    );
    assert!(
        !points::adjust(&db, &s, 42, 10, "seed", "admin")
            .await
            .unwrap()
    );
    assert!(
        points::adjust(&db, &s, 42, -11, "buy", "lottery")
            .await
            .is_err()
    );
    assert_eq!(points::balance(&db, &s, 42).await.unwrap(), 10);
    assert!(
        points::adjust(&db, &s, 42, -10, "buy", "lottery")
            .await
            .unwrap()
    );
    assert_eq!(points::balance(&db, &s, 42).await.unwrap(), 0);
}
#[tokio::test]
async fn simultaneous_identical_events_credit_once() {
    let db = database().await;
    let s = scope();
    let (a, b) = tokio::join!(
        points::adjust(&db, &s, 42, 5, "same", "message"),
        points::adjust(&db, &s, 42, 5, "same", "message")
    );
    assert_ne!(a.unwrap(), b.unwrap());
    assert_eq!(points::balance(&db, &s, 42).await.unwrap(), 5);
}
#[tokio::test]
async fn settings_and_points_do_not_cross_chat_or_tenant() {
    let db = database().await;
    let a = scope();
    let b = Scope {
        tenant: a.tenant.clone(),
        chat: -1002,
    };
    let c = scope();
    db.put_settings(&a, "sample", &json!({"active":true}))
        .await
        .unwrap();
    points::adjust(&db, &a, 42, 4, "seed", "admin")
        .await
        .unwrap();
    for other in [b, c] {
        assert!(
            db.settings::<serde_json::Value>(&other, "sample")
                .await
                .unwrap()
                .is_null()
        );
        assert_eq!(points::balance(&db, &other, 42).await.unwrap(), 0);
    }
}
#[tokio::test]
async fn checkin_obeys_local_midnight_and_deduplicates() {
    let db = database().await;
    let s = scope();
    // Kept but off by default: the streak bonus and 貼圖不加分.
    let defaults = points::Settings::default();
    assert_eq!(defaults.streak_bonus, 0);
    assert!(!defaults.ignore_stickers);
    let settings = points::Settings {
        streak_bonus: 1,
        ..defaults
    };
    let before = chrono::DateTime::parse_from_rfc3339("2026-09-23T15:59:59Z")
        .unwrap()
        .timestamp();
    let a = points::checkin(&db, &s, 42, before, &settings)
        .await
        .unwrap();
    let b = points::checkin(&db, &s, 42, before, &settings)
        .await
        .unwrap();
    let c = points::checkin(&db, &s, 42, before + 1, &settings)
        .await
        .unwrap();
    assert!(a.added);
    assert!(!b.added);
    assert!(c.added);
    assert_eq!(c.streak, 2);
    assert_eq!(c.total, 11);
}
#[tokio::test]
async fn jobs_are_claimed_once_and_interrupted_sends_are_uncertain() {
    let db = database().await;
    let s = scope();
    let id = format!("{}:send", s.tenant);
    db.enqueue(&id, &s, "telegram", &json!({}), 10)
        .await
        .unwrap();
    let (a, b) = tokio::join!(db.claim_job(&s.tenant, 10), db.claim_job(&s.tenant, 10));
    assert_eq!(
        usize::from(a.unwrap().is_some()) + usize::from(b.unwrap().is_some()),
        1
    );
    assert!(db.claim_job(&s.tenant, 131).await.unwrap().is_none());
    let state: String = sqlx::query_scalar(&db.sql("SELECT state FROM jobs WHERE id=?"))
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(state, "uncertain");
}
#[tokio::test]
async fn verification_cannot_be_answered_by_another_user_or_after_expiry() {
    let db = database().await;
    let s = scope();
    let user = User {
        id: 42,
        first_name: "Tester".into(),
        ..Default::default()
    };
    auth::start(
        &db,
        &s,
        &user,
        s.chat,
        false,
        &auth::Settings::default(),
        json!({"can_send_messages":true}),
        1000,
    )
    .await
    .unwrap();
    let body: String = sqlx::query_scalar(
        &db.sql("SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=42"),
    )
    .bind(&s.tenant)
    .bind(s.chat)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let c: auth::Challenge = serde_json::from_str(&body).unwrap();
    assert!(
        auth::answer(&db, &s, 99, 42, &c.nonce, 0, 1001)
            .await
            .is_err()
    );
    assert!(auth::pending(&db, &s, 42).await.unwrap());
    auth::expire(&db, &s, 42, &c.nonce, 1120).await.unwrap();
    assert!(!auth::pending(&db, &s, 42).await.unwrap());
    assert!(
        auth::answer(&db, &s, 42, 42, &c.nonce, 0, 1121)
            .await
            .is_err()
    );
}
#[tokio::test]
async fn successful_verification_persists_release_job_exactly_once() {
    let db = database().await;
    let s = scope();
    let user = User {
        id: 42,
        ..Default::default()
    };
    auth::start(
        &db,
        &s,
        &user,
        s.chat,
        false,
        &auth::Settings::default(),
        json!({"can_send_messages":true,"can_send_photos":false}),
        1000,
    )
    .await
    .unwrap();
    let body: String = sqlx::query_scalar(
        &db.sql("SELECT body FROM verifications WHERE tenant=? AND chat_id=? AND user_id=42"),
    )
    .bind(&s.tenant)
    .bind(s.chat)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let c: auth::Challenge = serde_json::from_str(&body).unwrap();
    assert!(
        auth::answer(&db, &s, 42, 42, &c.nonce, 0, 1001)
            .await
            .unwrap()
    );
    assert!(
        auth::answer(&db, &s, 42, 42, &c.nonce, 0, 1002)
            .await
            .is_err()
    );
    auth::expire(&db, &s, 42, &c.nonce, 2000).await.unwrap();
    let body: String = sqlx::query_scalar(&db.sql("SELECT body FROM jobs WHERE id=?"))
        .bind(format!(
            "{}:verify-pass:{}:42:{}",
            s.tenant, s.chat, c.nonce
        ))
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let effect: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(effect["body"]["permissions"]["can_send_photos"], false);
}
#[test]
fn moderation_checks_case_and_domain_boundaries() {
    let words = rules::WordsSettings {
        enabled: true,
        words: vec!["SCAM".into()],
        ..Default::default()
    };
    assert!(rules::banned_word(&message("scam now"), &words).is_some());
    let spam = rules::SpamSettings {
        enabled: true,
        links: true,
        allowed_domains: vec!["example.com".into()],
        ..Default::default()
    };
    assert!(rules::spam_reason(&message("https://safe.example.com/a"), &spam).is_none());
    assert_eq!(
        rules::spam_reason(&message("https://example.com.evil.test/a"), &spam),
        Some("link")
    );
    assert_eq!(
        rules::spam_reason(&message("https://evil.test/?example.com"), &spam),
        Some("link")
    );
}
#[test]
fn schedules_skip_missing_dst_and_do_not_repeat_fall_back() {
    let at = chrono::DateTime::parse_from_rfc3339("2026-11-01T05:30:00Z")
        .unwrap()
        .timestamp();
    let schedule = Schedule::Weekly {
        hour: 1,
        minute: 30,
        days: vec![7],
        timezone: "America/New_York".into(),
    };
    assert_eq!(
        schedule.next_after(at).unwrap().unwrap(),
        chrono::DateTime::parse_from_rfc3339("2026-11-08T06:30:00Z")
            .unwrap()
            .timestamp()
    );
    let night = Night {
        enabled: true,
        ..Default::default()
    };
    let at = chrono::DateTime::parse_from_rfc3339("2026-09-23T15:00:00Z")
        .unwrap()
        .timestamp();
    assert!(night.closed(at).unwrap());
    assert!(!night.closed(at + 8 * 3600).unwrap());
}
#[test]
fn rich_messages_retain_text_and_unknown_fields() {
    let m:Message=serde_json::from_value(json!({"message_id":1,"date":1,"chat":{"id":1,"type":"private"},"rich_message":{"blocks":[{"type":"paragraph","text":["hello ",{"type":"bold","text":"world"}]},{"type":"paragraph","text":"again"}]},"future_field":{"x":2}})).unwrap();
    // Inline formatting stays on its line; each block is a line (10-08).
    assert_eq!(m.text(), "hello world\nagain");
    assert!(m.extra.contains_key("future_field"));
}
