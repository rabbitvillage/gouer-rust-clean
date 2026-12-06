//! Render sample cards in the 頭像虛化 layout (1.1 補六十四) from a profile
//! photo, so the drawing can be checked against a sample card of
//! 11-03 (its background and panel) and the reference layout (its fields)
//! before anyone calls a card up.
//!
//! ```sh
//! cargo run --example card_blur_preview -- <photo.jpg|png> <out-dir> [name]
//! ```
//! Writes `<name>-regular.png` (普通, a number shown), `<name>-vip.png` (a
//! 尊贵 member with a title), `<name>-bare.png` (nothing known: no handle,
//! no number, no tag, no join time) and `<name>-nophoto.png` (the stand-in
//! background) into `<out-dir>`.
use anyhow::{Context, Result};
use gouer::content::card::{self, Art, CardData, Details, Style};

fn sample(avatar: Option<Vec<u8>>) -> CardData {
    CardData {
        name: "示范用户".into(),
        username: Some("demo_member".into()),
        id: 987_654_321,
        title: None,
        joined: Some("2026.03.10 09:00".into()),
        label: "由 @example_bot 生成".into(),
        avatar,
        phone: Some("+88800000001".into()),
        details: Details {
            premium: true,
            language: Some("zh-hans".into()),
            tag: Some("店长".into()),
            messages: 212,
            last_post: Some("2026.11.03 12:00".into()),
            group: "测试群".into(),
            locale: "zh-CN".into(),
            ..Details::default()
        },
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, photo, out_dir, rest @ ..] = args.as_slice() else {
        anyhow::bail!("usage: card_blur_preview <photo> <out-dir> [name]");
    };
    let name = rest.first().cloned().unwrap_or_else(|| "blur".into());
    let avatar = std::fs::read(photo).with_context(|| format!("read {photo}"))?;
    std::fs::create_dir_all(out_dir)?;
    let regular = sample(Some(avatar.clone()));
    let vip = CardData {
        title: Some("永久认证".into()),
        ..sample(Some(avatar.clone()))
    };
    let bare = CardData {
        username: None,
        phone: None,
        joined: None,
        details: Details {
            premium: false,
            language: None,
            tag: None,
            messages: 0,
            last_post: None,
            ..regular.details.clone()
        },
        ..sample(Some(avatar))
    };
    let no_photo = sample(None);
    for (suffix, data) in [
        ("regular", &regular),
        ("vip", &vip),
        ("bare", &bare),
        ("nophoto", &no_photo),
    ] {
        let png = card::render(Style::Blur, data, &Art::default())?;
        let path = format!("{out_dir}/{name}-{suffix}.png");
        std::fs::write(&path, png)?;
        println!("{path}");
    }
    Ok(())
}
