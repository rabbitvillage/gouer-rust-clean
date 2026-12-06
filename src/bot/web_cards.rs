//! 網頁後台「E 名片」 (10-21, 1.1 補五十五): what the web page asks of the
//! group cards — 名片呼叫名單, the 尊貴 and 普通 lists with their titles,
//! the artwork per layout with the built-in gallery, and a card drawn on the
//! spot for the page (nothing queued, nothing sent). Each change is the
//! Telegram menus' own (`cards.rs`): the same live check of the actor's
//! right (`require_manage`), the same edits and the same records, marked as
//! the web's; reads are for whoever may open the group's pages (the API
//! checks `require_manage_view` first).
use super::{
    cards::{
        self, CallersAdded, CardSettings, LineError, LineTarget, NormalOutcome, NormalReport,
        STYLES, TitleOutcome, TitlesReport, Via,
    },
    engine::Engine,
    lang,
};
use crate::{
    content::card::{self, Style},
    model::User,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;

/// The layouts in the order the Telegram 素材 menu lists them.
const ART_ORDER: [&str; 5] = ["black_gold", "glass", "terminal", "gold_ring", "blur"];
/// The largest artwork file the page sends (as Telegram's: `put_art`).
pub const ART_MAX_BYTES: usize = 2 * 1024 * 1024;

/// A member as a list on the page shows them.
fn person(id: i64, known: Option<&User>) -> Value {
    let name = known
        .map(|u| {
            format!("{} {}", u.first_name, u.last_name)
                .trim()
                .to_owned()
        })
        .unwrap_or_default();
    let username = known.map(|u| u.username.as_str()).filter(|u| !u.is_empty());
    json!({"id": id, "name": name, "username": username})
}
/// A preview asked for someone on neither of the group's lists.
#[derive(Debug, thiserror::Error)]
#[error("這位成員不在本群的尊貴或普通名單。")]
pub struct NotListed;
/// What became of a removal the page asked for, member by member.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Removed {
    /// Taken off.
    pub done: Vec<i64>,
    /// Changed since the page was drawn (尊貴: their entry is newer), or
    /// not on the list any more: left as they are.
    pub skipped: Vec<i64>,
}

impl Engine {
    /// The members the bot has seen among `users`, by id (a few queries for
    /// a whole list, not one each).
    async fn card_people(&self, users: &[i64]) -> Result<HashMap<i64, User>> {
        let mut found = HashMap::new();
        for chunk in users.chunks(200) {
            let marks = vec!["?"; chunk.len()].join(",");
            let sql = self.db.sql(&format!(
                "SELECT body FROM users WHERE tenant=? AND user_id IN ({marks})"
            ));
            let mut query = sqlx::query_scalar::<_, String>(&sql).bind(&self.tenant);
            for user in chunk {
                query = query.bind(*user);
            }
            for body in query.fetch_all(&self.db.pool).await? {
                if let Ok(user) = serde_json::from_str::<User>(&body) {
                    found.insert(user.id, user);
                }
            }
        }
        Ok(found)
    }

    /// 名片呼叫名單 for the page: who is on it (in the order added), how
    /// many it holds at most, and whether the list decides at all (with
    /// 「所有人都能叫出名片」 on, it does not).
    pub(crate) async fn web_card_callers(&self, chat: i64) -> Result<Value> {
        let card: CardSettings = self.db.settings(&self.scope(chat), "card").await?;
        let people = self.card_people(&card.trigger_users).await?;
        Ok(json!({
            "enabled": card.enabled,
            "everyone_calls": card.everyone_calls,
            "max": cards::MAX_TRIGGER_USERS,
            "count": card.trigger_users.len(),
            "users": card
                .trigger_users
                .iter()
                .map(|id| person(*id, people.get(id)))
                .collect::<Vec<_>>(),
        }))
    }

    /// 尊貴名單 for the page: every member on it, newest first, with their
    /// title (empty: none) and when it was set (`revision`, sent back with a
    /// removal so an older page removes nothing), the layout they get, and
    /// whether members on neither list get a card (`listed_only`).
    pub(crate) async fn web_card_vip(&self, chat: i64, language: &str) -> Result<Value> {
        let scope = self.scope(chat);
        let card: CardSettings = self.db.settings(&scope, "card").await?;
        let listed = cards::all_titles(&self.db, &scope).await?;
        let ids: Vec<i64> = listed.iter().map(|(user, _, _)| *user).collect();
        let people = self.card_people(&ids).await?;
        Ok(json!({
            "enabled": card.enabled,
            "listed_only": card.listed_only,
            "style": card.style_vip,
            "style_label": cards::style_name(language, &card.style_vip),
            "max": cards::MAX_TITLES,
            "max_lines": cards::MAX_TITLE_LINES,
            "max_title": cards::MAX_TITLE,
            "count": listed.len(),
            "regular_count": card.regular_users.len(),
            "users": listed
                .iter()
                .map(|(user, title, at)| {
                    let mut entry = person(*user, people.get(user));
                    entry["title"] = json!(title);
                    entry["revision"] = json!(at);
                    entry
                })
                .collect::<Vec<_>>(),
        }))
    }

    /// 普通名單 for the page: the members set to regular, newest first, with
    /// their 普通 title when they have one.
    pub(crate) async fn web_card_regular(&self, chat: i64, language: &str) -> Result<Value> {
        let scope = self.scope(chat);
        let card: CardSettings = self.db.settings(&scope, "card").await?;
        let (_, vip) = cards::titles(&self.db, &scope, 0).await?;
        let people = self.card_people(&card.regular_users).await?;
        Ok(json!({
            "enabled": card.enabled,
            "listed_only": card.listed_only,
            "style": card.style_normal,
            "style_label": cards::style_name(language, &card.style_normal),
            "max": cards::MAX_REGULAR_USERS,
            "max_lines": cards::MAX_TITLE_LINES,
            "max_title": cards::MAX_TITLE,
            "count": card.regular_users.len(),
            "vip_count": vip,
            "users": card
                .regular_users
                .iter()
                .rev()
                .map(|user| {
                    let mut entry = person(*user, people.get(user));
                    entry["title"] = json!(card.regular_titles.get(user));
                    entry
                })
                .collect::<Vec<_>>(),
        }))
    }

    /// 美術素材 of one layout for the page: which types of member use the
    /// layout here, the background (where it comes from: the built-in
    /// default, a gallery preset, a shared upload, or an upload the gallery
    /// no longer has) and the overlay, with where the page fetches each,
    /// and the gallery's choices — the shared uploads (1.1 補六十) named in
    /// `viewer`'s time, `removable` the ones they may take out.
    pub(crate) async fn web_card_art(
        &self,
        chat: i64,
        style: &str,
        language: &str,
        (viewer, timezone): (i64, &str),
    ) -> Result<Value> {
        ensure!(STYLES.contains(&style), "版式無效。");
        let scope = self.scope(chat);
        let (art, card, uploads, owner) = tokio::try_join!(
            cards::art(&self.db, &scope, style),
            self.db.settings::<CardSettings>(&scope, "card"),
            cards::gallery_uploads(&self.db, &self.tenant, style),
            super::standing::is_owner(&self.db, &self.tenant, viewer),
        )?;
        let layout = Style::parse(style);
        let presets = card::presets(layout);
        let choice = Self::gallery_choice(style, &art, &uploads);
        let current = choice.place(presets.len());
        let base = format!("/api/g/{chat}/cards/art/{style}/file");
        let version = |bytes: &Option<Vec<u8>>| {
            use sha2::{Digest, Sha256};
            bytes.as_deref().map(|b| {
                let digest = format!("{:x}", Sha256::digest(b));
                digest[..12].to_owned()
            })
        };
        let text = |key: &str| super::ui::text(language, &format!("card.{key}"));
        let source = match choice {
            cards::Choice::Default => {
                json!({"kind": "default", "index": 0, "name": text("gallery_default")})
            }
            cards::Choice::Preset(n) => {
                json!({"kind": "preset", "index": n, "name": Self::preset_name(language, presets[n - 1])})
            }
            cards::Choice::Upload(i) => json!({
                "kind": "upload",
                "index": current,
                "upload": uploads[i].id,
                "name": Self::upload_name(language, timezone, &uploads[i], true),
            }),
            cards::Choice::Custom => {
                json!({"kind": "custom", "index": null, "name": text("custom_upload")})
            }
        };
        let gallery: Vec<Value> = std::iter::once(json!({
            "index": 0,
            "key": "default",
            "name": text("gallery_default"),
            "url": format!("/api/p/cards/gallery/{style}/0"),
            "current": current == Some(0),
        }))
        .chain(presets.iter().enumerate().map(|(i, preset)| {
            json!({
                "index": i + 1,
                "key": preset.key,
                "name": Self::preset_name(language, preset),
                "url": format!("/api/p/cards/gallery/{style}/{}", i + 1),
                "current": current == Some(i + 1),
            })
        }))
        .chain(uploads.iter().enumerate().map(|(i, upload)| {
            let index = presets.len() + 1 + i;
            json!({
                "index": index,
                "key": "upload",
                "upload": upload.id,
                "name": Self::upload_name(language, timezone, upload, true),
                "url": format!("/api/g/{chat}/cards/art/{style}/upload/{}", upload.id),
                "current": current == Some(index),
                "removable": owner || upload.uploaded_by == viewer,
            })
        }))
        .collect();
        let (width, height) = layout.size();
        Ok(json!({
            "style": style,
            "styles": ART_ORDER
                .iter()
                .map(|key| json!({
                    "key": key,
                    "label": cards::style_name(language, key),
                    "normal": card.style_normal == *key,
                    "vip": card.style_vip == *key,
                }))
                .collect::<Vec<_>>(),
            "background": {
                "set": art.background.is_some(),
                "source": source,
                "url": version(&art.background).map(|v| format!("{base}/background?v={v}")),
            },
            "overlay": {
                "set": art.overlay.is_some(),
                "url": version(&art.overlay).map(|v| format!("{base}/overlay?v={v}")),
            },
            "gallery": gallery,
            "size": [width, height],
            "max_bytes": ART_MAX_BYTES,
            "uploads_max": cards::GALLERY_UPLOADS,
            "words": {
                "assets": text("assets"),
                "assets_hint": text("assets_hint"),
                "background": text("background"),
                "overlay": text("overlay"),
                "upload_bg": text("upload_bg"),
                "upload_fg": text("upload_fg"),
                "gallery": text("gallery"),
                "gallery_source": text("gallery_source"),
                "hint_asset": text("hint_asset"),
            },
        }))
    }

    /// The stored artwork of one layout (`background` or `overlay`), as
    /// kept (JPEG for a background, the upload for an overlay).
    pub(crate) async fn web_card_art_file(
        &self,
        chat: i64,
        style: &str,
        kind: &str,
    ) -> Result<Option<Vec<u8>>> {
        ensure!(STYLES.contains(&style), "版式無效。");
        let art = cards::art(&self.db, &self.scope(chat), style).await?;
        Ok(match kind {
            "background" => art.background,
            "overlay" => art.overlay,
            _ => None,
        })
    }

    /// 名片呼叫名單 新增 from the page.
    pub(crate) async fn web_add_callers(
        &self,
        chat: i64,
        actor: i64,
        text: &str,
    ) -> Result<CallersAdded> {
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        self.add_callers(chat, actor, text, Via::Web).await
    }
    /// 名片呼叫名單 移除 from the page (one or several at once); the list's
    /// size after.
    pub(crate) async fn web_remove_callers(
        &self,
        chat: i64,
        actor: i64,
        users: &[i64],
    ) -> Result<usize> {
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        self.remove_callers(chat, actor, users, Via::Web).await
    }

    /// 设为尊贵／设置头衔 typed on the page: the bot's own result, line by
    /// line, in the reader's words; `None` when nothing was typed.
    pub(crate) async fn web_apply_titles(
        &self,
        chat: i64,
        actor: i64,
        text: &str,
        language: &str,
        at: i64,
    ) -> Result<Option<Value>> {
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        Ok(self
            .titles_report(chat, actor, text, at, Via::Web)
            .await?
            .map(|report| titles_json(language, &report)))
    }
    /// 设为普通 typed on the page, likewise.
    pub(crate) async fn web_apply_normal(
        &self,
        chat: i64,
        actor: i64,
        text: &str,
        language: &str,
    ) -> Result<Option<Value>> {
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        Ok(self
            .normal_report(chat, actor, text, Via::Web)
            .await?
            .map(|report| normal_json(language, &report)))
    }

    /// 设为普通 from the 尊貴 list on the page, for each (member, revision):
    /// only while their entry is the one the page showed.
    pub(crate) async fn web_make_regular(
        &self,
        chat: i64,
        actor: i64,
        members: &[(i64, i64)],
    ) -> Result<Removed> {
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        let mut removed = Removed::default();
        for (user, revision) in members {
            match self
                .make_regular(chat, actor, *user, Some(*revision), Via::Web)
                .await?
            {
                Some(_) => removed.done.push(*user),
                None => removed.skipped.push(*user),
            }
        }
        Ok(removed)
    }
    /// Members off the 普通 list on the page.
    pub(crate) async fn web_remove_regulars(
        &self,
        chat: i64,
        actor: i64,
        users: &[i64],
    ) -> Result<Removed> {
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        let mut removed = Removed::default();
        for user in users {
            if self.remove_regular(chat, actor, *user, Via::Web).await? {
                removed.done.push(*user);
            } else {
                removed.skipped.push(*user);
            }
        }
        Ok(removed)
    }

    /// A layout's background or overlay sent from the page: the image's own
    /// bytes, straight to `put_art` (no round trip through Telegram).
    pub(crate) async fn web_store_artwork(
        &self,
        chat: i64,
        actor: i64,
        style: &str,
        kind: &str,
        bytes: &[u8],
        at: i64,
    ) -> Result<()> {
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        self.store_artwork(chat, actor, style, kind, bytes, at, Via::Web)
            .await
    }
    /// A layout's background or overlay removed from the page (the built-in
    /// one shows again), on record.
    pub(crate) async fn web_remove_artwork(
        &self,
        chat: i64,
        actor: i64,
        style: &str,
        kind: &str,
    ) -> Result<()> {
        ensure!(STYLES.contains(&style), "版式無效。");
        ensure!(matches!(kind, "background" | "overlay"), "素材種類無效。");
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        let scope = self.scope(chat);
        cards::remove_art(&self.db, &scope, style, kind).await?;
        self.db
            .audit(
                &scope,
                actor,
                "card_asset_removed",
                &Via::Web.mark(json!({"style": style, "kind": kind})),
            )
            .await
    }
    /// 內建底圖庫 pick from the page: `index` 0 the built-in default, 1..
    /// that layout's preset; the gallery's name of what now shows.
    pub(crate) async fn web_apply_preset(
        &self,
        chat: i64,
        actor: i64,
        style: &str,
        index: usize,
        language: &str,
        at: i64,
    ) -> Result<String> {
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        Ok(
            match self
                .apply_preset(chat, actor, style, index, at, Via::Web)
                .await?
            {
                Some(preset) => Self::preset_name(language, preset),
                None => super::ui::text(language, "card.gallery_default"),
            },
        )
    }

    /// A shared gallery upload (1.1 補六十) picked from the page for the
    /// group; its name.
    pub(crate) async fn web_apply_upload(
        &self,
        chat: i64,
        actor: i64,
        style: &str,
        id: &str,
        language: &str,
        at: i64,
    ) -> Result<String> {
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        self.apply_upload(chat, actor, style, id, language, at, Via::Web)
            .await
    }
    /// A shared gallery upload taken out from the page (its uploader, or
    /// the bot's owners); whether it was there.
    pub(crate) async fn web_remove_upload(
        &self,
        chat: i64,
        actor: i64,
        style: &str,
        id: &str,
    ) -> Result<bool> {
        let _guard = self.gate.read().await;
        self.require_manage(chat, actor).await?;
        self.remove_gallery_upload(chat, actor, style, id, Via::Web)
            .await
    }
    /// A shared gallery upload's picture.
    pub(crate) async fn web_gallery_upload(
        &self,
        style: &str,
        id: &str,
    ) -> Result<Option<Vec<u8>>> {
        if !STYLES.contains(&style) || !cards::is_upload_id(id) {
            return Ok(None);
        }
        cards::gallery_upload(&self.db, &self.tenant, style, id).await
    }

    /// 名片即時預覽 for the page, as JPEG (drawn now; nothing queued or
    /// sent). `member`: someone on this group's 尊貴 or 普通 list, their card
    /// as the group would show it; otherwise the viewer's own, `vip` the
    /// 尊貴 card (their title here, else a 尊貴 one without a title, as
    /// Telegram's 尊貴預覽) or the 普通 one. `style` shows that layout in
    /// place of the one the group uses for that card.
    pub(crate) async fn web_card_preview(
        &self,
        chat: i64,
        actor: &User,
        member: Option<i64>,
        vip: bool,
        style: Option<&str>,
        at: i64,
    ) -> Result<Vec<u8>> {
        if let Some(style) = style {
            ensure!(STYLES.contains(&style), "版式無效。");
        }
        let scope = self.scope(chat);
        let mut settings: CardSettings = self.db.settings(&scope, "card").await?;
        let (user, title) = match member {
            Some(id) => {
                let title = cards::title(&self.db, &scope, id).await?;
                if title.is_none() && !settings.regular_users.contains(&id) {
                    return Err(NotListed.into());
                }
                let user = self.db.user(&self.tenant, id).await?.unwrap_or(User {
                    id,
                    ..User::default()
                });
                (user, title)
            }
            None => {
                let own = cards::title(&self.db, &scope, actor.id).await?;
                let title = vip.then(|| own.unwrap_or_default());
                (actor.clone(), title)
            }
        };
        if let Some(style) = style {
            if title.is_some() {
                settings.style_vip = style.to_owned();
            } else {
                settings.style_normal = style.to_owned();
            }
        }
        cards::render_card_jpeg(self, &scope, &settings, &user, title, at).await
    }
}

/// The gallery's picture `index` of a layout (0 the built-in default), as
/// the bot keeps it.
pub fn gallery_picture(style: &str, index: usize) -> Option<&'static [u8]> {
    if !STYLES.contains(&style) {
        return None;
    }
    let layout = Style::parse(style);
    match index {
        0 => Some(card::default_background(layout)),
        n => card::presets(layout).get(n - 1).map(|p| p.bytes),
    }
}

/// A line's target on the page.
fn target_json(target: &LineTarget) -> Value {
    json!({"user": target.user, "name": target.shown})
}
fn failed_json(language: &str, error: LineError) -> Value {
    json!({"status": "failed", "message": cards::line_error(language, error)})
}
/// 设为尊贵 applied, for the page: the bot's summary and each line's outcome
/// in the reader's words.
pub(crate) fn titles_json(language: &str, report: &TitlesReport) -> Value {
    let tr =
        |tw: &'static str, cn: &'static str, en: &'static str| lang::choose(language, tw, cn, en);
    let lines: Vec<Value> = report
        .lines
        .iter()
        .map(|entry| {
            let (status, target, message, title) = match &entry.outcome {
                TitleOutcome::Failed(error) => {
                    let mut line = failed_json(language, *error);
                    line["number"] = json!(entry.number);
                    line["line"] = json!(entry.line);
                    return line;
                }
                TitleOutcome::Premium(t) => (
                    "premium",
                    t,
                    tr("已設為尊貴", "已设为尊贵", "is now VIP").to_owned(),
                    None,
                ),
                TitleOutcome::AlreadyPremium(t) => (
                    "already",
                    t,
                    tr("本來就是尊貴", "本来就是尊贵", "was VIP already").to_owned(),
                    None,
                ),
                TitleOutcome::Set(t, title) => (
                    "set",
                    t,
                    match language {
                        "en" => format!("title set to “{title}”"),
                        "zh-CN" => format!("头衔设为“{title}”"),
                        _ => format!("頭銜設為「{title}」"),
                    },
                    Some(title.as_str()),
                ),
                TitleOutcome::Cleared(t) => (
                    "cleared",
                    t,
                    tr(
                        "頭銜已清除（仍是尊貴）",
                        "头衔已清除（仍是尊贵）",
                        "title cleared (still VIP)",
                    )
                    .to_owned(),
                    None,
                ),
                TitleOutcome::Untitled(t) => (
                    "untitled",
                    t,
                    tr("本來就沒有頭銜", "本来就没有头衔", "had no title").to_owned(),
                    None,
                ),
            };
            let mut line = target_json(target);
            line["number"] = json!(entry.number);
            line["line"] = json!(entry.line);
            line["status"] = json!(status);
            line["message"] = json!(message);
            line["title"] = json!(title);
            line
        })
        .collect();
    json!({
        "summary": cards::titles_summary(language, report),
        "counts": {
            "premium": report.premium,
            "set": report.set,
            "cleared": report.cleared,
            "failed": report.failed,
        },
        "lines": lines,
    })
}
/// 设为普通 applied, for the page, likewise.
pub(crate) fn normal_json(language: &str, report: &NormalReport) -> Value {
    let tr =
        |tw: &'static str, cn: &'static str, en: &'static str| lang::choose(language, tw, cn, en);
    let lines: Vec<Value> = report
        .lines
        .iter()
        .map(|entry| {
            let (status, target, message, title) = match &entry.outcome {
                NormalOutcome::Failed(error) => {
                    let mut line = failed_json(language, *error);
                    line["number"] = json!(entry.number);
                    line["line"] = json!(entry.line);
                    return line;
                }
                NormalOutcome::Full(t) => (
                    "full",
                    t,
                    tr(
                        "普通名單已滿（最多 1000 人）",
                        "普通名单已满（最多 1000 人）",
                        "the regular list is full (1000 at most)",
                    )
                    .to_owned(),
                    None,
                ),
                NormalOutcome::Changed {
                    target,
                    was_premium,
                    added,
                    retitled,
                } => {
                    let did = if *was_premium {
                        tr(
                            "已設為普通（移出尊貴）",
                            "已设为普通（移出尊贵）",
                            "is now regular (off the VIP list)",
                        )
                    } else if *added {
                        tr("已設為普通", "已设为普通", "is now regular")
                    } else {
                        ""
                    };
                    let titled = match retitled.as_deref() {
                        Some("") => tr("頭銜已清除", "头衔已清除", "title cleared").to_owned(),
                        Some(title) => format!("{}：{title}", tr("頭銜", "头衔", "title")),
                        None => String::new(),
                    };
                    let sep = if did.is_empty() || titled.is_empty() {
                        ""
                    } else {
                        tr("，", "，", ", ")
                    };
                    (
                        "changed",
                        target,
                        format!("{did}{sep}{titled}"),
                        retitled.as_deref(),
                    )
                }
                NormalOutcome::Unchanged(t) => (
                    "unchanged",
                    t,
                    tr(
                        "本來就在普通名單",
                        "本来就在普通名单",
                        "was on the regular list already",
                    )
                    .to_owned(),
                    None,
                ),
            };
            let mut line = target_json(target);
            line["number"] = json!(entry.number);
            line["line"] = json!(entry.line);
            line["status"] = json!(status);
            line["message"] = json!(message);
            line["title"] = json!(title);
            line
        })
        .collect();
    json!({
        "summary": cards::normal_summary(language, report),
        "counts": {
            "moved": report.moved,
            "retitled": report.retitled,
            "failed": report.failed,
        },
        "lines": lines,
    })
}
