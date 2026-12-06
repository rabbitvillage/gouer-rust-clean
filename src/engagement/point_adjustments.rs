//! Manual point adjustments keep the confirmation and ledger change atomic.
use crate::{db::Database, model::Scope};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use sqlx::Row;

#[derive(Clone, Debug, PartialEq)]
pub struct Adjustment {
    pub id: String,
    pub scope: Scope,
    pub actor: i64,
    pub target: i64,
    pub delta: i64,
    pub before: i64,
    pub result: i64,
    pub name: String,
    pub state: String,
    pub created: i64,
    pub expires: i64,
    pub confirmed: i64,
}
fn decode(row: sqlx::any::AnyRow) -> Result<Adjustment> {
    Ok(Adjustment {
        id: row.try_get("id")?,
        scope: Scope {
            tenant: row.try_get("tenant")?,
            chat: row.try_get("chat_id")?,
        },
        actor: row.try_get("actor")?,
        target: row.try_get("target")?,
        delta: row.try_get("delta")?,
        before: row.try_get("before_balance")?,
        result: row.try_get("result_balance")?,
        name: row.try_get("target_label")?,
        state: row.try_get("state")?,
        created: row.try_get("created_at")?,
        expires: row.try_get("expires_at")?,
        confirmed: row.try_get("confirmed_at")?,
    })
}
pub async fn get(db: &Database, tenant: &str, id: &str) -> Result<Adjustment> {
    decode(
        sqlx::query(&db.sql("SELECT * FROM point_adjustments WHERE tenant=? AND id=?"))
            .bind(tenant)
            .bind(id)
            .fetch_optional(&db.pool)
            .await?
            .context("找不到積分調整紀錄。")?,
    )
}
#[allow(clippy::too_many_arguments)]
pub async fn propose(
    db: &Database,
    scope: &Scope,
    actor: i64,
    target: i64,
    delta: i64,
    name: &str,
    request: &str,
    at: i64,
) -> Result<Adjustment> {
    ensure!(
        scope.chat < 0
            && actor > 0
            && target > 0
            && delta != 0
            && delta.unsigned_abs() <= 1_000_000_000,
        "積分增減須為非零整數，單次不超過十億點。"
    );
    let before = super::points::balance(db, scope, target).await?;
    let id = crate::moderation::reaction::key(&format!(
        "{}:{}:{actor}:{target}:{delta}:{request}",
        scope.tenant, scope.chat
    ));
    sqlx::query(&db.sql("INSERT OR IGNORE INTO point_adjustments (id,tenant,chat_id,actor,target,delta,before_balance,target_label,state,created_at,expires_at) VALUES (?,?,?,?,?,?,?,?,'pending',?,?)"))
        .bind(&id).bind(&scope.tenant).bind(scope.chat).bind(actor).bind(target).bind(delta).bind(before).bind(name).bind(at).bind(at.checked_add(300).context("invalid confirmation time")?).execute(&db.pool).await?;
    get(db, &scope.tenant, &id).await
}
/// The caller checks current management policy while holding the engine's policy gate.
pub async fn confirm(
    db: &Database,
    item: &Adjustment,
    actor: i64,
    cancel: bool,
    at: i64,
) -> Result<Adjustment> {
    ensure!(item.actor == actor, "請由發起確認的管理員操作。");
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("UPDATE point_adjustments SET state=state WHERE tenant=? AND id=?"))
        .bind(&item.scope.tenant)
        .bind(&item.id)
        .execute(&mut *tx)
        .await?;
    let mut current = decode(
        sqlx::query(&db.sql("SELECT * FROM point_adjustments WHERE tenant=? AND id=?"))
            .bind(&item.scope.tenant)
            .bind(&item.id)
            .fetch_one(&mut *tx)
            .await?,
    )?;
    // State and receipt may change concurrently, but the reviewed target and delta may not.
    ensure!(
        current.scope == item.scope
            && current.actor == actor
            && current.target == item.target
            && current.delta == item.delta
            && current.created == item.created
            && current.expires == item.expires
            && current.name == item.name,
        "積分調整紀錄已改變，請重新選擇。"
    );
    if (!cancel && current.state == "done") || (cancel && current.state == "cancelled") {
        tx.commit().await?;
        return Ok(current);
    }
    ensure!(current.state == "pending", "積分調整已取消或已完成。");
    ensure!(
        cancel || current.expires > at,
        "積分調整確認已逾時，請重新選擇。"
    );
    if !cancel {
        sqlx::query(
            &db.sql("INSERT OR IGNORE INTO points (tenant,chat_id,user_id) VALUES (?,?,?)"),
        )
        .bind(&current.scope.tenant)
        .bind(current.scope.chat)
        .bind(current.target)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            &db.sql("UPDATE points SET balance=balance WHERE tenant=? AND chat_id=? AND user_id=?"),
        )
        .bind(&current.scope.tenant)
        .bind(current.scope.chat)
        .bind(current.target)
        .execute(&mut *tx)
        .await?;
        current.before = sqlx::query_scalar(
            &db.sql("SELECT balance FROM points WHERE tenant=? AND chat_id=? AND user_id=?"),
        )
        .bind(&current.scope.tenant)
        .bind(current.scope.chat)
        .bind(current.target)
        .fetch_one(&mut *tx)
        .await?;
        ensure!(
            super::points::adjust_tx(
                db,
                &mut tx,
                &current.scope,
                current.target,
                current.delta,
                &format!("ui:{}", current.id),
                "admin_ui"
            )
            .await?,
            "積分帳本與確認紀錄不一致，請先查核。"
        );
        current.result = current
            .before
            .checked_add(current.delta)
            .context("point result overflow")?;
        current.confirmed = at;
    }
    current.state = if cancel { "cancelled" } else { "done" }.into();
    sqlx::query(&db.sql("UPDATE point_adjustments SET state=?,before_balance=?,result_balance=?,confirmed_at=? WHERE tenant=? AND id=?"))
        .bind(&current.state).bind(current.before).bind(current.result).bind(current.confirmed).bind(&current.scope.tenant).bind(&current.id).execute(&mut *tx).await?;
    sqlx::query(&db.sql("INSERT OR IGNORE INTO audit_log (id,tenant,chat_id,user_id,action,body,created_at) VALUES (?,?,?,?,?,?,?)"))
        .bind(format!("points:{}",current.id)).bind(&current.scope.tenant).bind(current.scope.chat).bind(actor)
        .bind(if cancel{"point_adjustment_cancelled"}else{"point_adjustment_confirmed"})
        .bind(json!({"target":current.target,"delta":current.delta,"before":current.before,"result":current.result,"request":current.id}).to_string())
        .bind(at).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(current)
}
pub async fn history(
    db: &Database,
    scope: &Scope,
    actor: i64,
    page: usize,
) -> Result<Vec<Adjustment>> {
    ensure!(page <= 1000, "頁碼無效。");
    sqlx::query(&db.sql("SELECT * FROM point_adjustments WHERE tenant=? AND chat_id=? AND actor=? ORDER BY created_at DESC,id DESC LIMIT 9 OFFSET ?"))
        .bind(&scope.tenant).bind(scope.chat).bind(actor).bind((page*8)as i64).fetch_all(&db.pool).await?.into_iter().map(decode).collect()
}
/// Every adjustment in the group, whoever proposed it (網頁後台的群組調整紀錄,
/// 10-21; `history` is one manager's own), newest first: the page from
/// `offset` and how many there are.
pub async fn history_all(
    db: &Database,
    scope: &Scope,
    offset: usize,
    limit: usize,
) -> Result<(Vec<Adjustment>, usize)> {
    ensure!(offset <= 100_000 && limit <= 200, "頁碼無效。");
    let total: i64 = sqlx::query_scalar(
        &db.sql("SELECT COUNT(*) FROM point_adjustments WHERE tenant=? AND chat_id=?"),
    )
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_one(&db.pool)
    .await?;
    let items = sqlx::query(&db.sql("SELECT * FROM point_adjustments WHERE tenant=? AND chat_id=? ORDER BY created_at DESC,id DESC LIMIT ? OFFSET ?"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(limit as i64)
        .bind(offset as i64)
        .fetch_all(&db.pool)
        .await?
        .into_iter()
        .map(decode)
        .collect::<Result<_>>()?;
    Ok((items, usize::try_from(total).unwrap_or(0)))
}
