//! Durable reaction evidence. Timing creates candidates; only an administrator's
//! recorded confirmation can enqueue a ban or add a shared blacklist entry.
use crate::{
    bot::{
        api::BotApi,
        lang,
        permission::{self, Permission},
    },
    content::delivery::AfterSend,
    db::{Database, Job},
    model::{Effect, Scope, User},
};
use anyhow::{Context, Result, bail};
use rand::{Rng, seq::SliceRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Any, Row, Transaction};

pub const DURATION_MS: i64 = 30_000;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Question {
    pub a: i64,
    pub b: i64,
    pub choices: Vec<i64>,
    pub correct: usize,
    pub actor: i64,
    pub language: String,
}
#[derive(Clone, Debug)]
pub struct Test {
    pub id: String,
    pub scope: Scope,
    pub question: Question,
    pub state: String,
    pub started_ms: i64,
    pub closes_ms: i64,
    pub message: i64,
    pub revision: i64,
}
#[derive(Clone, Debug)]
pub struct Answer {
    pub user: i64,
    pub name: String,
    pub elapsed_ms: i64,
    pub correct: bool,
}
#[derive(Clone, Debug)]
pub struct Action {
    pub id: String,
    pub test: Test,
    pub actor: i64,
    pub kind: String,
    pub targets: Vec<i64>,
    pub state: String,
    pub expires: i64,
}
pub fn key(input: &str) -> String {
    Sha256::digest(input)[..16]
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect()
}
fn tr<'a>(language: &str, values: [&'a str; 3]) -> &'a str {
    lang::choose(language, values[0], values[1], values[2])
}
fn decode(row: sqlx::any::AnyRow) -> Result<Test> {
    Ok(Test {
        id: row.try_get("id")?,
        scope: Scope {
            tenant: row.try_get("tenant")?,
            chat: row.try_get("chat_id")?,
        },
        question: serde_json::from_str(&row.try_get::<String, _>("body")?)?,
        state: row.try_get("state")?,
        started_ms: row.try_get("started_ms")?,
        closes_ms: row.try_get("closes_ms")?,
        message: row.try_get("message_id")?,
        revision: row.try_get("revision")?,
    })
}
pub async fn get(db: &Database, tenant: &str, id: &str) -> Result<Test> {
    decode(
        sqlx::query(&db.sql("SELECT * FROM reaction_tests WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(id)
            .fetch_optional(&db.pool)
            .await?
            .context("測試不存在。")?,
    )
}
async fn get_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    tenant: &str,
    id: &str,
) -> Result<Test> {
    decode(
        sqlx::query(&db.sql("SELECT * FROM reaction_tests WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .context("測試不存在。")?,
    )
}
pub async fn list(db: &Database, scope: &Scope, page: usize) -> Result<Vec<Test>> {
    if page > 10_000 {
        bail!("頁碼無效。");
    }
    sqlx::query(&db.sql("SELECT * FROM reaction_tests WHERE tenant=? AND chat_id=? AND state<>'removed' ORDER BY CASE WHEN started_ms>0 THEN started_ms ELSE started_at*1000 END DESC,id DESC LIMIT 10 OFFSET ?"))
        .bind(&scope.tenant).bind(scope.chat).bind((page*10) as i64).fetch_all(&db.pool).await?.into_iter().map(decode).collect()
}
/// Tests on the group's list (not deleted), for the web page's pager.
pub async fn count(db: &Database, scope: &Scope) -> Result<i64> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT COUNT(*) FROM reaction_tests WHERE tenant=? AND chat_id=? AND state<>'removed'",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_one(&db.pool)
    .await?)
}
pub async fn start(
    db: &Database,
    scope: &Scope,
    actor: i64,
    language: &str,
    request: &str,
    at: i64,
) -> Result<Test> {
    if scope.chat >= 0 {
        bail!("請選擇群組。");
    }
    let identity = crate::content::migration::identity(db, &scope.tenant, scope.chat).await?;
    let id = key(&format!("{}:{identity}:{request}", scope.tenant));
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO reaction_chat_locks (tenant,chat_id) VALUES (?,?)"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        &db.sql("UPDATE reaction_chat_locks SET revision=revision+1 WHERE tenant=? AND chat_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .execute(&mut *tx)
    .await?;
    let existing: Option<String> =
        sqlx::query_scalar(&db.sql("SELECT id FROM reaction_tests WHERE tenant=? AND id=?"))
            .bind(&scope.tenant)
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
    if existing.is_some() {
        return get_tx(db, &mut tx, &scope.tenant, &id).await;
    }
    let open: Vec<(String,String)> = sqlx::query_as(&db.sql("SELECT id,state FROM reaction_tests WHERE tenant=? AND chat_id=? AND state IN ('queued','active')"))
        .bind(&scope.tenant).bind(scope.chat).fetch_all(&mut *tx).await?;
    for (old, state) in open {
        let job: Option<String> =
            sqlx::query_scalar(&db.sql("SELECT state FROM jobs WHERE tenant=? AND id=?"))
                .bind(&scope.tenant)
                .bind(format!("rx-publish:{old}"))
                .fetch_optional(&mut *tx)
                .await?;
        if state == "queued" && matches!(job.as_deref(), Some("failed" | "uncertain" | "cancelled"))
        {
            sqlx::query(
                &db.sql(
                    "UPDATE reaction_tests SET state='delivery_failed' WHERE tenant=? AND id=?",
                ),
            )
            .bind(&scope.tenant)
            .bind(old)
            .execute(&mut *tx)
            .await?;
        } else {
            bail!("本群已有尚未結束的反應測試。");
        }
    }
    let mut rng = rand::rngs::OsRng;
    let a = rng.gen_range(1..=20);
    let b = rng.gen_range(1..=20);
    let mut choices = vec![a + b];
    while choices.len() < 6 {
        let value = a + b + rng.gen_range(-5..=5);
        if value >= 0 && !choices.contains(&value) {
            choices.push(value);
        }
    }
    choices.shuffle(&mut rng);
    let q = Question {
        a,
        b,
        correct: choices.iter().position(|v| *v == a + b).unwrap(),
        choices,
        actor,
        language: language.into(),
    };
    sqlx::query(&db.sql("INSERT INTO reaction_tests (id,tenant,chat_id,body,state,started_at,closes_at) VALUES (?,?,?,?,'queued',?,0)"))
        .bind(&id).bind(&scope.tenant).bind(scope.chat).bind(serde_json::to_string(&q)?).bind(at).execute(&mut *tx).await?;
    let mut effect = question_effect(scope.chat, &id, &q);
    AfterSend {
        reaction_test: id.clone(),
        ..Default::default()
    }
    .attach(&mut effect)?;
    db.enqueue_tx(
        &mut tx,
        &format!("rx-publish:{id}"),
        &scope.tenant,
        scope.chat,
        "telegram",
        &serde_json::to_value(effect)?,
        at,
    )
    .await?;
    tx.commit().await?;
    get(db, &scope.tenant, &id).await
}
fn buttons(id: &str, q: &Question) -> Vec<Vec<Value>> {
    q.choices
        .iter()
        .enumerate()
        .map(|(i, n)| json!({"text":n.to_string(),"callback_data":format!("rx:{id}:a:{i}")}))
        .collect::<Vec<_>>()
        .chunks(3)
        .map(|v| v.to_vec())
        .collect()
}
fn heading(q: &Question) -> String {
    format!(
        "{}\n{}\n{} + {} = ?",
        tr(&q.language, ["反應測試", "反应测试", "Reaction test"]),
        tr(
            &q.language,
            [
                "30 秒內選擇答案；只記錄首次回答。速度只作人工判讀線索。",
                "30 秒内选择答案；只记录首次回答。速度只作人工判断线索。",
                "Choose an answer within 30 seconds. Only your first answer counts; speed is a clue for human review."
            ]
        ),
        q.a,
        q.b
    )
}
fn question_effect(chat: i64, id: &str, q: &Question) -> Effect {
    Effect::new(
        "sendMessage",
        json!({"chat_id":chat,"text":heading(q),"reply_markup":{"inline_keyboard":buttons(id,q)}}),
    )
}
pub async fn activate_tx(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    scope: &Scope,
    id: &str,
    message: i64,
    millis: i64,
) -> Result<()> {
    let changed = sqlx::query(&db.sql("UPDATE reaction_tests SET state='active',started_at=?,closes_at=?,started_ms=?,closes_ms=?,message_id=?,revision=revision+1 WHERE tenant=? AND chat_id=? AND id=? AND state='queued'"))
        .bind(millis/1000).bind((millis+DURATION_MS+999)/1000).bind(millis).bind(millis+DURATION_MS).bind(message).bind(&scope.tenant).bind(scope.chat).bind(id).execute(&mut **tx).await?;
    if changed.rows_affected() == 1 {
        db.enqueue_tx(
            tx,
            &format!("rx-close:{id}"),
            &scope.tenant,
            scope.chat,
            "reaction_close",
            &json!({"id":id}),
            (millis + DURATION_MS + 999) / 1000,
        )
        .await?;
    }
    Ok(())
}
async fn answers_tx(db: &Database, tx: &mut Transaction<'_, Any>, id: &str) -> Result<Vec<Answer>> {
    let rows: Vec<(i64,String,i64,i64)> = sqlx::query_as(&db.sql("SELECT user_id,name,elapsed_ms,correct FROM reaction_answers WHERE test_id=? ORDER BY CASE WHEN elapsed_ms<0 THEN 1 ELSE 0 END,elapsed_ms,user_id"))
        .bind(id).fetch_all(&mut **tx).await?;
    Ok(rows
        .into_iter()
        .map(|(user, name, elapsed_ms, correct)| Answer {
            user,
            name,
            elapsed_ms,
            correct: correct == 1,
        })
        .collect())
}
pub async fn answers(db: &Database, test: &Test) -> Result<Vec<Answer>> {
    let mut tx = db.pool.begin().await?;
    answers_tx(db, &mut tx, &test.id).await
}
pub fn suspect(a: &Answer) -> bool {
    (0..1000).contains(&a.elapsed_ms)
}
fn short_name(name: &str) -> String {
    lang::escape_html(&name.chars().take(32).collect::<String>())
}
pub fn result(test: &Test, answers: &[Answer], destination: i64, page: usize) -> Result<Effect> {
    if page > 10_000 {
        bail!("頁碼無效。");
    }
    let language = &test.question.language;
    let suspects = answers.iter().filter(|a| suspect(a)).count();
    let correct = answers.iter().filter(|a| a.correct).count();
    let mut text = if test.state == "active" {
        heading(&test.question)
    } else {
        tr(
            language,
            ["反應測試紀錄", "反应测试记录", "Reaction test record"],
        )
        .into()
    };
    text.push_str(&format!(
        "\n{} {} · {} {} · {} {}",
        tr(language, ["回答", "回答", "Answers"]),
        answers.len(),
        tr(language, ["答對", "答对", "Correct"]),
        correct,
        tr(language, ["待人工檢視", "待人工检查", "For review"]),
        suspects
    ));
    let limit = if test.state == "active" && destination == test.scope.chat {
        30
    } else {
        10
    };
    for (i, a) in answers.iter().enumerate().skip(page * 10).take(limit) {
        let timing = if a.elapsed_ms < 0 {
            tr(
                language,
                ["時間無法判定", "时间无法判断", "Timing unavailable"],
            )
            .into()
        } else {
            format!("{} ms", a.elapsed_ms)
        };
        text.push_str(&format!(
            "\n{}. <a href=\"tg://user?id={}\">{}</a> · {} · {}{}",
            i + 1,
            a.user,
            short_name(&a.name),
            timing,
            if a.correct { "✓" } else { "✗" },
            if suspect(a) { " ⚑" } else { "" }
        ));
    }
    text.push_str(&format!(
        "\n\n{}",
        tr(
            language,
            [
                "時間以伺服器收到事件計算，受網路影響；不會自動封禁。",
                "时间以服务器收到事件计算，受网络影响；不会自动封禁。",
                "Timing uses server receipt and is affected by the network. No automatic ban."
            ]
        )
    ));
    let mut rows = if test.state == "active" && destination == test.scope.chat {
        buttons(&test.id, &test.question)
    } else {
        vec![]
    };
    if matches!(test.state.as_str(), "active" | "closed") {
        rows.push(vec![json!({"text":tr(language,["管理與完整紀錄","管理与完整记录","Manage and view records"]),"callback_data":format!("rx:{}:view:0",test.id)})]);
    }
    if destination != test.scope.chat {
        let mut nav = vec![];
        if page > 0 {
            nav.push(json!({"text":"←","callback_data":format!("rx:{}:view:{}",test.id,page-1)}));
        }
        if answers.len() > (page + 1) * 10 {
            nav.push(json!({"text":"→","callback_data":format!("rx:{}:view:{}",test.id,page+1)}));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        if test.state == "closed" && suspects > 0 {
            rows.push(vec![json!({"text":tr(language,["檢視全部嫌疑後封禁","检查全部嫌疑后封禁","Review all candidates for ban"]),"callback_data":format!("rx:{}:ban:all",test.id)})]);
            rows.push(vec![json!({"text":tr(language,["檢視加入共享黑名單","检查加入共享黑名单","Review shared blacklist"]),"callback_data":format!("rx:{}:blacklist:all",test.id)})]);
            for a in answers
                .iter()
                .skip(page * 10)
                .take(10)
                .filter(|a| suspect(a))
            {
                rows.push(vec![json!({"text":format!("{} {}",tr(language,["檢視封禁","检查封禁","Review ban"]),a.user),"callback_data":format!("rx:{}:ban:{}",test.id,a.user)})]);
            }
        }
    }
    // Keep the live public question available for participants. Completed
    // results and management views must always have a way out of the record.
    if test.state != "active" || destination != test.scope.chat {
        // 10-01: the private record of a finished test can be deleted from
        // here; the public group result keeps its way back to the group menu.
        let second = if destination != test.scope.chat && removable(test) {
            crate::bot::ui::button(
                format!("🗑 {}", tr(language, ["刪除", "删除", "Delete"])),
                format!("rx:{}:del", test.id),
            )
        } else {
            crate::bot::ui::group_back(language, test.scope.chat)
        };
        rows.push(vec![
            crate::bot::ui::button(
                tr(language, ["返回測試列表", "返回测试列表", "Back to tests"]),
                format!("rxlist:{}:0", test.scope.chat),
            ),
            second,
        ]);
        rows.push(vec![crate::bot::ui::home_back(language)]);
    }
    let mut body = json!({"chat_id":destination,"text":text,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}});
    let method = if destination == test.scope.chat && test.message > 0 {
        body["message_id"] = json!(test.message);
        body["_reaction_revision"] = json!({"id":test.id,"revision":test.revision});
        "editMessageText"
    } else {
        "sendMessage"
    };
    Ok(Effect::new(method, body))
}
async fn queue_result(
    db: &Database,
    tx: &mut Transaction<'_, Any>,
    test: &Test,
    at: i64,
) -> Result<()> {
    let answers = answers_tx(db, tx, &test.id).await?;
    let effect = result(test, &answers, test.scope.chat, 0)?;
    db.enqueue_tx(
        tx,
        &format!("rx-view:{}:{}", test.id, test.revision),
        &test.scope.tenant,
        test.scope.chat,
        "telegram",
        &serde_json::to_value(effect)?,
        at,
    )
    .await
}
#[allow(clippy::too_many_arguments)]
pub async fn answer(
    db: &Database,
    tenant: &str,
    id: &str,
    user: &User,
    message_chat: i64,
    message_id: i64,
    choice: usize,
    update_id: i64,
    received_ms: i64,
    at: i64,
) -> Result<bool> {
    if user.is_bot {
        bail!("機器人不能參加反應測試。");
    }
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("UPDATE reaction_tests SET revision=revision WHERE tenant=? AND id=?"))
        .bind(tenant)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let mut test = get_tx(db, &mut tx, tenant, id).await?;
    if test.state != "active"
        || test.scope.chat != message_chat
        || test.message != message_id
        || choice >= test.question.choices.len()
        || received_ms >= test.closes_ms
    {
        bail!("測試尚未開始、已結束或按鈕無效。");
    }
    let existing: Option<(i64, i64)> = sqlx::query_as(
        &db.sql("SELECT received_ms,update_id FROM reaction_answers WHERE test_id=? AND user_id=?"),
    )
    .bind(id)
    .bind(user.id)
    .fetch_optional(&mut *tx)
    .await?;
    if existing.is_some_and(|old| old <= (received_ms, update_id)) {
        return Ok(false);
    }
    let elapsed = if received_ms < test.started_ms {
        -1
    } else {
        received_ms - test.started_ms
    };
    let name = format!("{} {}", user.first_name, user.last_name)
        .trim()
        .to_owned();
    sqlx::query(&db.sql("INSERT OR IGNORE INTO reaction_answers (test_id,user_id,elapsed_ms,correct) VALUES (?,?,0,0)"))
        .bind(id).bind(user.id).execute(&mut *tx).await?;
    sqlx::query(&db.sql("UPDATE reaction_answers SET elapsed_ms=?,correct=?,received_ms=?,update_id=?,name=?,choice=? WHERE test_id=? AND user_id=?"))
        .bind(elapsed).bind(i64::from(choice==test.question.correct)).bind(received_ms).bind(update_id).bind(name).bind(choice as i64).bind(id).bind(user.id).execute(&mut *tx).await?;
    test.revision += 1;
    sqlx::query(&db.sql("UPDATE reaction_tests SET revision=? WHERE tenant=? AND id=?"))
        .bind(test.revision)
        .bind(tenant)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    queue_result(db, &mut tx, &test, at).await?;
    tx.commit().await?;
    Ok(true)
}
/// A record can be deleted once the test is no longer being asked or waiting
/// to be published. Queued and active tests keep their timer and buttons.
pub fn removable(test: &Test) -> bool {
    !matches!(test.state.as_str(), "queued" | "active" | "removed")
}
/// 10-01: delete a finished test's record from the list (soft delete: the
/// row, its answers, decisions and actions stay in the database for audit).
/// Refused while a proposal is still awaiting confirmation or a confirmed
/// action still has unfinished jobs, so nothing in flight loses its evidence.
/// Returns the group message to delete (0 when there is none).
pub async fn remove(db: &Database, test: &Test, actor: i64, at: i64) -> Result<i64> {
    let mut tx = db.pool.begin().await?;
    let current = get_tx(db, &mut tx, &test.scope.tenant, &test.id).await?;
    if current.state == "removed" {
        return Ok(0);
    }
    if !removable(&current) {
        bail!("測試還沒結束，結束後才能刪除。");
    }
    let pending: i64 = sqlx::query_scalar(&db.sql(
        "SELECT COUNT(*) FROM reaction_actions WHERE tenant=? AND test_id=? AND state='pending' AND expires_at>?",
    ))
    .bind(&test.scope.tenant)
    .bind(&test.id)
    .bind(at)
    .fetch_one(&mut *tx)
    .await?;
    let running:i64=sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM reaction_actions a JOIN reaction_action_targets target ON target.action_id=a.id JOIN jobs ON jobs.id=target.job_id AND jobs.tenant=a.tenant WHERE a.tenant=? AND a.test_id=? AND a.state='confirmed' AND jobs.state IN ('pending','running')"))
        .bind(&test.scope.tenant).bind(&test.id).fetch_one(&mut *tx).await?;
    if pending > 0 || running > 0 {
        bail!("這筆測試還有處置在進行中，處理完再刪除。");
    }
    sqlx::query(&db.sql(
        "UPDATE reaction_tests SET state='removed',revision=revision+1 WHERE tenant=? AND id=?",
    ))
    .bind(&test.scope.tenant)
    .bind(&test.id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO audit_log (id,tenant,chat_id,user_id,action,body,created_at) VALUES (?,?,?,?,?,?,?)"))
        .bind(format!("rx-remove:{}",test.id)).bind(&test.scope.tenant).bind(test.scope.chat).bind(actor)
        .bind("reaction_removed").bind(json!({"test":test.id,"state":current.state,"message":current.message}).to_string()).bind(at).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(current.message)
}
pub async fn close(db: &Database, tenant: &str, id: &str, at: i64) -> Result<bool> {
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("UPDATE reaction_tests SET revision=revision WHERE tenant=? AND id=?"))
        .bind(tenant)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let mut test = get_tx(db, &mut tx, tenant, id).await?;
    if test.state != "active" {
        return Ok(true);
    }
    if at * 1000 < test.closes_ms {
        return Ok(false);
    }
    let pending:i64=sqlx::query_scalar(&db.sql("SELECT COUNT(*) FROM inbox WHERE tenant=? AND state='pending' AND received_at_ms<? AND body LIKE ?"))
        .bind(tenant).bind(test.closes_ms).bind(format!("%\"data\":\"rx:{id}:a:%")).fetch_one(&mut *tx).await?;
    if pending > 0 {
        return Ok(false);
    }
    test.state = "closed".into();
    test.revision += 1;
    sqlx::query(
        &db.sql("UPDATE reaction_tests SET state='closed',revision=? WHERE tenant=? AND id=?"),
    )
    .bind(test.revision)
    .bind(tenant)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    queue_result(db, &mut tx, &test, at).await?;
    tx.commit().await?;
    Ok(true)
}
pub async fn prepare(
    db: &Database,
    test: &Test,
    actor: i64,
    kind: &str,
    target: &str,
    request: &str,
    at: i64,
) -> Result<Action> {
    if test.state != "closed" || !matches!(kind, "ban" | "blacklist") {
        bail!("測試尚未結束或處置無效。");
    }
    let targets: Vec<i64> = answers(db, test)
        .await?
        .iter()
        .filter(|a| suspect(a) && (target == "all" || target == a.user.to_string()))
        .map(|a| a.user)
        .collect();
    if targets.is_empty() {
        bail!("沒有符合條件的待檢視紀錄。");
    }
    let id = key(&format!(
        "{}:{}:{actor}:{request}",
        test.scope.tenant, test.id
    ));
    sqlx::query(&db.sql("INSERT OR IGNORE INTO reaction_actions (id,tenant,test_id,actor,kind,targets,state,expires_at) VALUES (?,?,?,?,?,?,'pending',?)"))
        .bind(&id).bind(&test.scope.tenant).bind(&test.id).bind(actor).bind(kind).bind(serde_json::to_string(&targets)?).bind(at+300).execute(&db.pool).await?;
    action(db, &test.scope.tenant, &id).await
}
pub async fn action(db: &Database, tenant: &str, id: &str) -> Result<Action> {
    let row = sqlx::query(&db.sql("SELECT * FROM reaction_actions WHERE tenant=? AND id=?"))
        .bind(tenant)
        .bind(id)
        .fetch_optional(&db.pool)
        .await?
        .context("確認紀錄不存在。")?;
    Ok(Action {
        id: id.into(),
        test: get(db, tenant, &row.try_get::<String, _>("test_id")?).await?,
        actor: row.try_get("actor")?,
        kind: row.try_get("kind")?,
        targets: serde_json::from_str(&row.try_get::<String, _>("targets")?)?,
        state: row.try_get("state")?,
        expires: row.try_get("expires_at")?,
    })
}
pub async fn confirm(
    db: &Database,
    item: &Action,
    actor: i64,
    cancel: bool,
    at: i64,
) -> Result<()> {
    if item.actor != actor {
        bail!("請由發起確認的管理員操作。");
    }
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("UPDATE reaction_actions SET state=state WHERE tenant=? AND id=?"))
        .bind(&item.test.scope.tenant)
        .bind(&item.id)
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query(
        &db.sql("SELECT a.*,t.chat_id,t.state AS test_state FROM reaction_actions a JOIN reaction_tests t ON t.id=a.test_id AND t.tenant=a.tenant WHERE a.tenant=? AND a.id=?"),
    )
    .bind(&item.test.scope.tenant)
    .bind(&item.id)
    .fetch_one(&mut *tx)
    .await?;
    let state: String = row.try_get("state")?;
    let expires: i64 = row.try_get("expires_at")?;
    let targets: Vec<i64> = serde_json::from_str(&row.try_get::<String, _>("targets")?)?;
    if row.try_get::<i64, _>("actor")? != actor
        || targets != item.targets
        || row.try_get::<String, _>("kind")? != item.kind
        || row.try_get::<String, _>("test_id")? != item.test.id
        || row.try_get::<i64, _>("chat_id")? != item.test.scope.chat
        || row.try_get::<String, _>("test_state")? != "closed"
    {
        bail!("確認名單與保存紀錄不符。");
    }
    if state == "confirmed" && !cancel {
        return Ok(());
    }
    if state != "pending" || expires <= at {
        bail!("確認已取消、已處理或逾時。");
    }
    if !cancel {
        for user in &item.targets {
            sqlx::query(&db.sql(
                "INSERT OR IGNORE INTO reaction_decisions (test_id,kind,user_id) VALUES (?,?,?)",
            ))
            .bind(&item.test.id)
            .bind(&item.kind)
            .bind(user)
            .execute(&mut *tx)
            .await?;
            sqlx::query(&db.sql("UPDATE reaction_decisions SET job_id=job_id WHERE test_id=? AND kind=? AND user_id=?"))
                .bind(&item.test.id).bind(&item.kind).bind(user).execute(&mut *tx).await?;
            let previous: String = sqlx::query_scalar(&db.sql(
                "SELECT job_id FROM reaction_decisions WHERE test_id=? AND kind=? AND user_id=?",
            ))
            .bind(&item.test.id)
            .bind(&item.kind)
            .bind(user)
            .fetch_one(&mut *tx)
            .await?;
            let previous_state: Option<String> =
                sqlx::query_scalar(&db.sql("SELECT state FROM jobs WHERE id=?"))
                    .bind(&previous)
                    .fetch_optional(&mut *tx)
                    .await?;
            let reuse =
                previous_state.is_some_and(|s| !matches!(s.as_str(), "failed" | "cancelled"));
            let job_id = if reuse {
                previous
            } else {
                format!("rx-action:{}:{user}", item.id)
            };
            if !reuse {
                let meta = json!({"test":item.test.id,"actor":actor,"user":user,"action":item.id});
                let (kind, body) = if item.kind == "ban" {
                    (
                        "telegram",
                        serde_json::to_value(Effect::new(
                            "banChatMember",
                            json!({"chat_id":item.test.scope.chat,"user_id":user,"_reaction_action":meta}),
                        ))?,
                    )
                } else {
                    ("reaction_blacklist", meta)
                };
                db.enqueue_tx(
                    &mut tx,
                    &job_id,
                    &item.test.scope.tenant,
                    item.test.scope.chat,
                    kind,
                    &body,
                    at,
                )
                .await?;
                sqlx::query(&db.sql("UPDATE reaction_decisions SET job_id=? WHERE test_id=? AND kind=? AND user_id=?"))
                    .bind(&job_id).bind(&item.test.id).bind(&item.kind).bind(user).execute(&mut *tx).await?;
            }
            sqlx::query(&db.sql("INSERT OR IGNORE INTO reaction_action_targets (action_id,user_id,job_id) VALUES (?,?,?)"))
                .bind(&item.id).bind(user).bind(job_id).execute(&mut *tx).await?;
        }
    }
    sqlx::query(&db.sql("UPDATE reaction_actions SET state=? WHERE tenant=? AND id=?"))
        .bind(if cancel { "cancelled" } else { "confirmed" })
        .bind(&item.test.scope.tenant)
        .bind(&item.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO audit_log (id,tenant,chat_id,user_id,action,body,created_at) VALUES (?,?,?,?,?,?,?)"))
        .bind(format!("rx-confirm:{}",item.id)).bind(&item.test.scope.tenant).bind(item.test.scope.chat).bind(actor)
        .bind(if cancel{"reaction_cancelled"}else{"reaction_confirmed"}).bind(json!({"test":item.test.id,"kind":item.kind,"targets":item.targets}).to_string()).bind(at).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
/// Recheck just before each independent action; a promoted target is never banned.
pub async fn authorize(
    api: &dyn BotApi,
    chat: i64,
    bot: i64,
    actor: i64,
    target: i64,
) -> Result<bool> {
    if target == actor || target == bot {
        return Ok(false);
    }
    for id in [actor, bot] {
        let member = api
            .call("getChatMember", json!({"chat_id":chat,"user_id":id}))
            .await?;
        if !permission::allowed(&member, Permission::Restrict) {
            return Ok(false);
        }
    }
    Ok(!permission::allowed(
        &api.call("getChatMember", json!({"chat_id":chat,"user_id":target}))
            .await?,
        Permission::Manage,
    ))
}
pub async fn authorize_job(
    db: &Database,
    api: &dyn BotApi,
    job: &Job,
    meta: &Value,
    bot: i64,
) -> Result<bool> {
    let action = meta["action"].as_str().context("missing confirmation")?;
    let user = meta["user"].as_i64().context("missing reviewed user")?;
    let row:Option<(i64,String,i64,String)>=sqlx::query_as(&db.sql("SELECT a.actor,a.test_id,t.chat_id,a.kind FROM reaction_actions a JOIN reaction_action_targets targets ON targets.action_id=a.id JOIN reaction_tests t ON t.id=a.test_id WHERE a.tenant=? AND t.tenant=? AND a.id=? AND a.state='confirmed' AND targets.user_id=? AND targets.job_id=?"))
        .bind(&job.tenant).bind(&job.tenant).bind(action).bind(user).bind(&job.id).fetch_optional(&db.pool).await?;
    let Some((actor, test, chat, kind)) = row else {
        return Ok(false);
    };
    if Some(actor) != meta["actor"].as_i64()
        || Some(test.as_str()) != meta["test"].as_str()
        || chat != job.chat
        || (kind == "ban" && job.kind != "telegram")
        || (kind == "blacklist" && job.kind != "reaction_blacklist")
    {
        return Ok(false);
    }
    if kind == "ban"
        && (job.body["method"] != "banChatMember"
            || job.body["body"]["user_id"].as_i64() != Some(user)
            || job.body["body"]["chat_id"].as_i64() != Some(chat))
    {
        return Ok(false);
    }
    // Whoever operates the bot there (`bot::standing`), asked live.
    if crate::bot::standing::standing(db, api, None, &job.tenant, chat, actor)
        .await?
        .is_none()
    {
        return Ok(false);
    }
    authorize(api, chat, bot, actor, user).await
}
pub async fn listed(db: &Database, scope: &Scope, user: i64, shared: bool) -> Result<bool> {
    let id:Option<i64>=sqlx::query_scalar(&db.sql("SELECT user_id FROM blacklist WHERE user_id=? AND active=1 AND (scope=? OR (scope='shared' AND ?=1))"))
        .bind(user).bind(&scope.tenant).bind(i64::from(shared)).fetch_optional(&db.pool).await?;
    Ok(id.is_some())
}
pub async fn add_blacklist(db: &Database, job: &Job, at: i64) -> Result<()> {
    let user = job.body["user"].as_i64().context("missing reviewed user")?;
    let actor = job.body["actor"].as_i64().context("missing reviewer")?;
    let test = job.body["test"].as_str().context("missing test")?;
    let mut tx = db.pool.begin().await?;
    let changed = sqlx::query(&db.sql(
        "UPDATE jobs SET state='done',lease_until=0 WHERE tenant=? AND id=? AND state='running' AND attempts=?",
    ))
    .bind(&job.tenant)
    .bind(&job.id)
    .bind(job.attempts)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() == 0 {
        return Ok(());
    }
    sqlx::query(&db.sql("INSERT OR IGNORE INTO blacklist (scope,user_id,reason,added_by,created_at) VALUES ('shared',?,'reaction_review',?,?)"))
        .bind(user).bind(actor).bind(at).execute(&mut *tx).await?;
    sqlx::query(&db.sql("UPDATE blacklist SET active=1,reason='reaction_review',added_by=?,created_at=?,source_tenant=?,source_chat=?,source_test=? WHERE scope='shared' AND user_id=?"))
        .bind(actor).bind(at).bind(&job.tenant).bind(job.chat).bind(test).bind(user).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
pub async fn action_status(db: &Database, item: &Action) -> Result<Vec<(i64, String, String)>> {
    Ok(sqlx::query_as(&db.sql("SELECT target.user_id,jobs.state,jobs.last_error FROM reaction_action_targets target JOIN jobs ON jobs.id=target.job_id WHERE target.action_id=? AND jobs.tenant=? ORDER BY target.user_id"))
        .bind(&item.id).bind(&item.test.scope.tenant).fetch_all(&db.pool).await?)
}
