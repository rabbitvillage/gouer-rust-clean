//! The queue (`flood_queue`): one row per newcomer and arrival (the member
//! visit's cycle), oldest first by `seq` (the arrival's update id).
//! States: `waiting`, `active` (their question is out), `done`.
use crate::{
    db::Database,
    model::{Scope, User},
};
use anyhow::Result;
use sqlx::{Row, any::AnyRow};

/// Kinds: a join request, a member who joined, or a request let in (muted)
/// because its private chat could no longer be reached (使用者 10-01).
pub const REQUEST: &str = "request";
pub const DIRECT: &str = "direct";
pub const CONVERTED: &str = "converted";

#[derive(Clone, Debug)]
pub struct Entry {
    pub chat: i64,
    pub user: i64,
    pub cycle: String,
    pub seq: i64,
    pub kind: String,
    pub user_chat: i64,
    pub user_body: String,
    pub arrived_at: i64,
    pub state: String,
    pub reachable: bool,
    pub contacted_at: i64,
    pub activated_at: i64,
    pub noticed_at: i64,
    pub nonce: String,
}
impl Entry {
    pub fn member(&self) -> Result<User> {
        Ok(serde_json::from_str(&self.user_body)?)
    }
    /// In the group already (muted while waiting), not only asking to join.
    pub fn in_group(&self) -> bool {
        self.kind != REQUEST
    }
}
const COLUMNS: &str = "chat_id,user_id,cycle,seq,kind,user_chat,user_body,arrived_at,state,reachable,contacted_at,activated_at,noticed_at,nonce";
fn entry(row: &AnyRow) -> Result<Entry> {
    Ok(Entry {
        chat: row.try_get("chat_id")?,
        user: row.try_get("user_id")?,
        cycle: row.try_get("cycle")?,
        seq: row.try_get("seq")?,
        kind: row.try_get("kind")?,
        user_chat: row.try_get("user_chat")?,
        user_body: row.try_get("user_body")?,
        arrived_at: row.try_get("arrived_at")?,
        state: row.try_get("state")?,
        reachable: row.try_get::<i64, _>("reachable")? == 1,
        contacted_at: row.try_get("contacted_at")?,
        activated_at: row.try_get("activated_at")?,
        noticed_at: row.try_get("noticed_at")?,
        nonce: row.try_get("nonce")?,
    })
}

/// Queue a newcomer; an arrival already queued (a second event of the same
/// arrival) is left as it is. Whether this added them.
#[allow(clippy::too_many_arguments)]
pub async fn insert(
    db: &Database,
    scope: &Scope,
    user: &User,
    cycle: &str,
    seq: i64,
    kind: &str,
    user_chat: i64,
    at: i64,
) -> Result<bool> {
    let done = sqlx::query(&db.sql("INSERT OR IGNORE INTO flood_queue (tenant,chat_id,user_id,cycle,seq,kind,user_chat,user_body,arrived_at,state) VALUES (?,?,?,?,?,?,?,?,?,'waiting')"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user.id)
        .bind(cycle)
        .bind(seq)
        .bind(kind)
        .bind(user_chat)
        .bind(serde_json::to_string(user)?)
        .bind(at)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() == 1)
}
pub async fn find(db: &Database, scope: &Scope, user: i64, cycle: &str) -> Result<Option<Entry>> {
    let row = sqlx::query(&db.sql(&format!(
        "SELECT {COLUMNS} FROM flood_queue WHERE tenant=? AND chat_id=? AND user_id=? AND cycle=?"
    )))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .bind(cycle)
    .fetch_optional(&db.pool)
    .await?;
    row.as_ref().map(entry).transpose()
}
/// The member's entry still in the queue (waiting or answering), if any.
pub async fn current(db: &Database, scope: &Scope, user: i64) -> Result<Option<Entry>> {
    let row = sqlx::query(&db.sql(&format!(
        "SELECT {COLUMNS} FROM flood_queue WHERE tenant=? AND chat_id=? AND user_id=? AND state IN ('waiting','active') ORDER BY seq DESC LIMIT 1"
    )))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    row.as_ref().map(entry).transpose()
}
/// Groups with anyone waiting or answering.
pub async fn groups(db: &Database, tenant: &str) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT DISTINCT chat_id FROM flood_queue WHERE tenant=? AND state IN ('waiting','active')",
    ))
    .bind(tenant)
    .fetch_all(&db.pool)
    .await?)
}
/// Anyone waiting or answering in the group.
pub async fn open(db: &Database, scope: &Scope) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar(&db.sql(
        "SELECT 1 FROM flood_queue WHERE tenant=? AND chat_id=? AND state IN ('waiting','active') LIMIT 1",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_optional(&db.pool)
    .await?;
    Ok(found.is_some())
}
/// A member waiting in the group (muted): their messages go, as a member's
/// under verification do.
pub async fn holding(db: &Database, scope: &Scope, user: i64) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar(&db.sql(
        "SELECT 1 FROM flood_queue WHERE tenant=? AND chat_id=? AND user_id=? AND state='waiting' AND kind<>'request' LIMIT 1",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    Ok(found.is_some())
}
/// Entries in one state, oldest first.
pub async fn in_state(db: &Database, scope: &Scope, state: &str, limit: i64) -> Result<Vec<Entry>> {
    let rows = sqlx::query(&db.sql(&format!(
        "SELECT {COLUMNS} FROM flood_queue WHERE tenant=? AND chat_id=? AND state=? ORDER BY seq LIMIT ?"
    )))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(state)
    .bind(limit)
    .fetch_all(&db.pool)
    .await?;
    rows.iter().map(entry).collect()
}
/// Requests waiting since `before` or earlier that never opened the bot:
/// their private chat is about to be out of reach.
pub async fn due_requests(
    db: &Database,
    scope: &Scope,
    before: i64,
    limit: i64,
) -> Result<Vec<Entry>> {
    let rows = sqlx::query(&db.sql(&format!(
        "SELECT {COLUMNS} FROM flood_queue WHERE tenant=? AND chat_id=? AND state='waiting' AND kind='request' AND reachable=0 AND arrived_at<=? ORDER BY seq LIMIT ?"
    )))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(before)
    .bind(limit)
    .fetch_all(&db.pool)
    .await?;
    rows.iter().map(entry).collect()
}
/// Requests waiting since after `after` not told their place yet.
pub async fn uncontacted(
    db: &Database,
    scope: &Scope,
    after: i64,
    limit: i64,
) -> Result<Vec<Entry>> {
    let rows = sqlx::query(&db.sql(&format!(
        "SELECT {COLUMNS} FROM flood_queue WHERE tenant=? AND chat_id=? AND state='waiting' AND kind='request' AND reachable=0 AND contacted_at=0 AND arrived_at>? ORDER BY seq LIMIT ?"
    )))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(after)
    .bind(limit)
    .fetch_all(&db.pool)
    .await?;
    rows.iter().map(entry).collect()
}
/// Members in the group whose turn came, asked by no question and named by
/// no notice yet (whether or not they opened the bot since): the next
/// notice's names.
pub async fn unnamed(db: &Database, scope: &Scope, limit: i64) -> Result<Vec<Entry>> {
    let rows = sqlx::query(&db.sql(&format!(
        "SELECT {COLUMNS} FROM flood_queue WHERE tenant=? AND chat_id=? AND state='active' AND kind<>'request' AND noticed_at=0 ORDER BY seq LIMIT ?"
    )))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(limit)
    .fetch_all(&db.pool)
    .await?;
    rows.iter().map(entry).collect()
}
/// (waiting, answering) in the group.
pub async fn counts(db: &Database, scope: &Scope) -> Result<(i64, i64)> {
    let rows: Vec<(String, i64)> = sqlx::query_as(&db.sql(
        "SELECT state,COUNT(*) FROM flood_queue WHERE tenant=? AND chat_id=? AND state IN ('waiting','active') GROUP BY state",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_all(&db.pool)
    .await?;
    let count = |state: &str| rows.iter().find(|(s, _)| s == state).map_or(0, |(_, n)| *n);
    Ok((count("waiting"), count("active")))
}
/// Members waiting in the group (muted): whom the group's notice speaks to
/// (a request waiting is not in the group to read it).
pub async fn waiting_in_group(db: &Database, scope: &Scope) -> Result<i64> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT COUNT(*) FROM flood_queue WHERE tenant=? AND chat_id=? AND state='waiting' AND kind<>'request'",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .fetch_one(&db.pool)
    .await?)
}
/// How many wait ahead of `seq`.
pub async fn ahead(db: &Database, scope: &Scope, seq: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(&db.sql(
        "SELECT COUNT(*) FROM flood_queue WHERE tenant=? AND chat_id=? AND state='waiting' AND seq<?",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(seq)
    .fetch_one(&db.pool)
    .await?)
}
/// Finished entries since `since`, by why they ended.
pub async fn ended_since(db: &Database, scope: &Scope, since: i64) -> Result<Vec<(String, i64)>> {
    Ok(sqlx::query_as(&db.sql(
        "SELECT reason,COUNT(*) FROM flood_queue WHERE tenant=? AND chat_id=? AND state='done' AND ended_at>=? GROUP BY reason",
    ))
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(since)
    .fetch_all(&db.pool)
    .await?)
}
async fn set(
    db: &Database,
    scope: &Scope,
    entry: &Entry,
    assignments: &str,
    value: i64,
) -> Result<()> {
    sqlx::query(&db.sql(&format!(
        "UPDATE flood_queue SET {assignments} WHERE tenant=? AND chat_id=? AND user_id=? AND cycle=?"
    )))
    .bind(value)
    .bind(&scope.tenant)
    .bind(scope.chat)
    .bind(entry.user)
    .bind(&entry.cycle)
    .execute(&db.pool)
    .await?;
    Ok(())
}
/// Their turn started (`nonce`: the challenge's). `told`: the question went
/// to them already (in private, or in the group), so no notice names them.
pub async fn activate(
    db: &Database,
    scope: &Scope,
    entry: &Entry,
    nonce: &str,
    at: i64,
    told: bool,
) -> Result<()> {
    sqlx::query(&db.sql("UPDATE flood_queue SET state='active',nonce=?,activated_at=?,noticed_at=? WHERE tenant=? AND chat_id=? AND user_id=? AND cycle=? AND state='waiting'"))
        .bind(nonce)
        .bind(at)
        .bind(if told { at } else { 0 })
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(entry.user)
        .bind(&entry.cycle)
        .execute(&db.pool)
        .await?;
    Ok(())
}
pub async fn end(db: &Database, scope: &Scope, entry: &Entry, reason: &str, at: i64) -> Result<()> {
    sqlx::query(&db.sql("UPDATE flood_queue SET state='done',reason=?,ended_at=? WHERE tenant=? AND chat_id=? AND user_id=? AND cycle=? AND state<>'done'"))
        .bind(reason)
        .bind(at)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(entry.user)
        .bind(&entry.cycle)
        .execute(&db.pool)
        .await?;
    Ok(())
}
pub async fn reachable(db: &Database, scope: &Scope, entry: &Entry) -> Result<()> {
    set(db, scope, entry, "reachable=?", 1).await
}
pub async fn contacted(db: &Database, scope: &Scope, entry: &Entry, at: i64) -> Result<()> {
    set(db, scope, entry, "contacted_at=?", at).await
}
/// A request let in because its private chat can no longer be reached: it
/// keeps its place, muted in the group from now on.
pub async fn convert(db: &Database, scope: &Scope, entry: &Entry) -> Result<()> {
    sqlx::query(&db.sql("UPDATE flood_queue SET kind='converted' WHERE tenant=? AND chat_id=? AND user_id=? AND cycle=? AND kind='request'"))
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(entry.user)
        .bind(&entry.cycle)
        .execute(&db.pool)
        .await?;
    Ok(())
}
/// Named in a group notice (inside the delivery's transaction).
pub async fn noticed_tx(
    db: &Database,
    tx: &mut sqlx::Transaction<'_, sqlx::Any>,
    scope: &Scope,
    user: i64,
    nonce: &str,
    at: i64,
) -> Result<()> {
    sqlx::query(&db.sql("UPDATE flood_queue SET noticed_at=? WHERE tenant=? AND chat_id=? AND user_id=? AND nonce=? AND noticed_at=0"))
        .bind(at)
        .bind(&scope.tenant)
        .bind(scope.chat)
        .bind(user)
        .bind(nonce)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
