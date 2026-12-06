//! Render sample cards on a candidate background, the way an uploaded one is
//! used (cut to the layout's canvas, kept as JPEG), so a new artwork can be
//! checked for legibility before anyone uploads it.
//!
//! ```sh
//! cargo run --example card_art_preview -- black_gold <background.png> <out-dir> [name]
//! ```
//! Writes `<name>-vip.png` (a VIP with a title and a photo) and
//! `<name>-vip-plain.png` (no title, no photo) into `<out-dir>`.
use anyhow::{Context, Result};
use gouer::content::card::{self, Art, CardData, Details, Style};

fn sample(title: Option<&str>, avatar: Option<Vec<u8>>) -> CardData {
    CardData {
        name: "示範用戶".into(),
        username: Some("demo_user".into()),
        id: 123456789,
        title: title.map(Into::into),
        joined: Some("2026.06.24 16:43".into()),
        label: "由 @example_bot 生成".into(),
        avatar,
        phone: Some("+88800000000".into()),
        details: Details {
            premium: true,
            language: Some("zh-hans".into()),
            tag: Some("店长".into()),
            messages: 377,
            last_post: Some("2026.10.19 12:37".into()),
            group: "测试群".into(),
            locale: "zh-CN".into(),
            ..Details::default()
        },
    }
}
fn avatar_png() -> Vec<u8> {
    let mut img = image::RgbaImage::new(128, 128);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba([(x * 2) as u8, (y * 2) as u8, 200, 255]);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, style, background, out_dir, rest @ ..] = args.as_slice() else {
        anyhow::bail!("usage: card_art_preview <style> <background> <out-dir> [name]");
    };
    let style = Style::parse(style);
    let name = rest.first().cloned().unwrap_or_else(|| {
        std::path::Path::new(background)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "candidate".into())
    });
    let raw = std::fs::read(background).with_context(|| format!("read {background}"))?;
    let art = Art {
        background: Some(card::normalize_background(style, &raw)?),
        overlay: None,
    };
    std::fs::create_dir_all(out_dir)?;
    for (suffix, title, avatar) in [
        ("vip", Some("永久认证"), Some(avatar_png())),
        ("vip-plain", Some(""), None),
    ] {
        let png = card::render(style, &sample(title, avatar), &art)?;
        let path = format!("{out_dir}/{name}-{suffix}.png");
        std::fs::write(&path, png)?;
        println!("{path}");
    }
    Ok(())
}
