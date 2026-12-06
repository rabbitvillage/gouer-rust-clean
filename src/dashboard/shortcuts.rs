//! 釘選 (網頁後台; 10-20 常用功能, 1.1 補五十四; 10-21 原生改版): each person's
//! own pinned pages beside the page, in their order. A pin names a page by its
//! code (`welcome`, `announcements`, `stats`…, as in `layout.json`), so the
//! same pin opens that page of whichever group is chosen; opening it is the
//! page's own request, with the bot's own checks. Kept on the server, so the
//! phone and the computer show the same column.
//!
//! Before 10-21 a shortcut named a button of the Telegram panel (`cb:m:#:
//! welcome`, `style::key_of`): such a list reads as the pages those buttons
//! opened ([`migrate`]), and is kept in the new form at its next save. The
//! table is the same (`dashboard_shortcuts`, schema 37).
use crate::db::Database;
use anyhow::Result;
use serde_json::Value;

/// Pages a person pins, and the longest code one has.
pub const MAX: usize = 12;
pub const PAGE_MAX: usize = 40;

/// A page code: lowercase letters, digits, `-` and `_`.
pub fn valid_page(page: &str) -> bool {
    !page.is_empty()
        && page.len() <= PAGE_MAX
        && page
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}
/// The page a settings module's panel became: a module shown on another
/// module's page goes to that page.
pub fn module_page(module: &str) -> &str {
    match module {
        "reactlimit" | "cleanup" | "linkblock" | "warn" => "spam",
        "kwreply" | "keywords" => "keywords",
        "postbatch" => "announcements",
        other => other,
    }
}
/// The page a shortcut kept before 10-21 (a Telegram panel button's key)
/// opened; `None` for one with no page of its own.
pub fn migrate(key: &str) -> Option<String> {
    let rest = key.strip_prefix("cb:")?;
    let mut parts = rest.split(':');
    let head = parts.next()?;
    let page = match head {
        "m" => {
            let _group = parts.next()?;
            module_page(parts.next()?)
        }
        "lib" => match parts.next()? {
            "kw" => "keywords",
            "ann" => "announcements",
            _ => return None,
        },
        "st" => "stats",
        "gc" => "commands",
        "perm" => "access",
        "imp" => "import",
        "tag" => "tags",
        "rxlist" => "reaction",
        "ginfo" => "info",
        "manage" => "overview",
        _ => return None,
    };
    valid_page(page).then(|| page.to_owned())
}
/// The list as kept: pages `known` has, each once, at most `MAX`.
pub fn clean(list: Vec<String>, known: impl Fn(&str) -> bool) -> Vec<String> {
    let mut kept: Vec<String> = vec![];
    for page in list {
        let page = page.trim().to_owned();
        if !valid_page(&page) || !known(&page) || kept.contains(&page) {
            continue;
        }
        kept.push(page);
        if kept.len() == MAX {
            break;
        }
    }
    kept
}
/// A kept list as read: page codes, and the shortcuts kept before 10-21
/// (`{"key": "cb:…", "label": …}`) as the pages they opened.
pub fn read(body: &str) -> Vec<String> {
    serde_json::from_str::<Vec<Value>>(body)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| match item {
            Value::String(page) => Some(page),
            Value::Object(old) => old.get("key").and_then(Value::as_str).and_then(migrate),
            _ => None,
        })
        .collect()
}
/// `user`'s pinned pages, in their order.
pub async fn load(db: &Database, tenant: &str, user: i64) -> Result<Vec<String>> {
    let body: Option<String> = sqlx::query_scalar(
        &db.sql("SELECT body FROM dashboard_shortcuts WHERE tenant=? AND user_id=?"),
    )
    .bind(tenant)
    .bind(user)
    .fetch_optional(&db.pool)
    .await?;
    Ok(body
        .map(|b| clean(read(&b), super::page_known))
        .unwrap_or_default())
}
/// Keep `list` (cleaned) as `user`'s pinned pages; what was kept.
pub async fn save(
    db: &Database,
    tenant: &str,
    user: i64,
    list: Vec<String>,
    at: i64,
) -> Result<Vec<String>> {
    let list = clean(list, super::page_known);
    let mut tx = db.pool.begin().await?;
    sqlx::query(&db.sql("DELETE FROM dashboard_shortcuts WHERE tenant=? AND user_id=?"))
        .bind(tenant)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        &db.sql(
            "INSERT INTO dashboard_shortcuts (tenant,user_id,body,updated_at) VALUES (?,?,?,?)",
        ),
    )
    .bind(tenant)
    .bind(user)
    .bind(serde_json::to_string(&list)?)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(list)
}
