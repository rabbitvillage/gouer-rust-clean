//! Card speed probe: size and render time of each style as PNG and as JPEG.
//! Runs only when CARD_SPEED_PROBE is set (use a release build for timings):
//! `CARD_SPEED_PROBE=1 cargo test --release --test card_speed_probe -- --nocapture`
use gouer::content::card::{self, Art, CardData, Details, Style};
use std::time::Instant;

fn avatar_jpeg() -> Vec<u8> {
    let mut img = image::RgbImage::new(320, 320);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8]);
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&img)
        .unwrap();
    out
}

#[test]
fn card_speed_probe() {
    if std::env::var("CARD_SPEED_PROBE").is_err() {
        return;
    }
    let data = CardData {
        name: "美國 兔子 Rabbit".into(),
        username: Some("rabbit_us".into()),
        id: 8479216015,
        title: Some("官方 boss".into()),
        joined: Some("2026.09.25 10:00".into()),
        label: "示范群管【查档、引流】认准：888 @demo_owner".into(),
        avatar: Some(avatar_jpeg()),
        phone: None,
        details: Details {
            premium: true,
            language: Some("zh-hans".into()),
            tag: Some("店长".into()),
            messages: 377,
            last_post: Some("2026.09.28 13:37".into()),
            group: "测试群".into(),
            locale: "zh-CN".into(),
            ..Details::default()
        },
    };
    let median = |mut v: Vec<u128>| {
        v.sort();
        v[v.len() / 2]
    };
    for style in Style::ALL {
        let first = Instant::now();
        card::render_jpeg(style, &data, &Art::default()).unwrap();
        let first_ms = first.elapsed().as_millis();
        let (mut png_ms, mut jpeg_ms) = (vec![], vec![]);
        let (mut png_len, mut jpeg_len) = (0, 0);
        for _ in 0..7 {
            let t = Instant::now();
            png_len = card::render(style, &data, &Art::default()).unwrap().len();
            png_ms.push(t.elapsed().as_millis());
            let t = Instant::now();
            jpeg_len = card::render_jpeg(style, &data, &Art::default())
                .unwrap()
                .len();
            jpeg_ms.push(t.elapsed().as_millis());
        }
        println!(
            "{style:?}: first {first_ms} ms | png {} KB {} ms | jpeg {} KB {} ms",
            png_len / 1024,
            median(png_ms),
            jpeg_len / 1024,
            median(jpeg_ms)
        );
        // The same picture at other qualities (size only).
        let rgb = image::load_from_memory(&card::render(style, &data, &Art::default()).unwrap())
            .unwrap()
            .to_rgb8();
        let sizes: Vec<String> = [75u8, 80, 85, 90]
            .iter()
            .map(|q| {
                let mut out = Vec::new();
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, *q)
                    .encode_image(&rgb)
                    .unwrap();
                if let Ok(dir) = std::env::var("CARD_SPEED_DIR") {
                    std::fs::write(format!("{dir}/{style:?}-q{q}.jpg"), &out).unwrap();
                }
                format!("q{q} {} KB", out.len() / 1024)
            })
            .collect();
        println!("  {}", sizes.join(" | "));
    }
}
