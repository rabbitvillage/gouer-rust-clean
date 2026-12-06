//! Card rendering (A2): four styles produce a valid picture of their size;
//! black-gold and glass follow the owner's reference card of 09-28 (1280×650)
//! on generated artwork (a gold-lit planet's horizon, frosted glass), the
//! terminal and the gold ring keep their layouts with the join time and the
//! title's capsule rule. The phone number sits in the info row
//! (ID｜电话｜LANGUAGE) grouped as its country writes it, 「-」 without one
//! (09-28 晚).
use anyhow::Result;
use gouer::content::card::{self, Art, CardData, Details, Style};

fn sample(title: Option<&str>, avatar: Option<Vec<u8>>) -> CardData {
    CardData {
        name: "美國 兔子 <A&B>".into(),
        username: Some("rabbit_us".into()),
        id: 8479216015,
        title: title.map(Into::into),
        joined: Some("2026.06.24 16:43".into()),
        label: "由 @test_bot 生成".into(),
        avatar,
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
    }
}
fn avatar_png() -> Vec<u8> {
    let mut img = image::RgbaImage::new(64, 48);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba([(x * 4) as u8, (y * 5) as u8, 200, 255]);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}
fn draw(style: Style, data: &CardData) -> Result<image::RgbaImage> {
    let png = card::render(style, data, &Art::default())?;
    if let Ok(dir) = std::env::var("CARD_SAMPLE_DIR") {
        let name = format!(
            "{dir}/{style:?}-{}-{}-{}.png",
            data.title.as_deref().unwrap_or("regular"),
            data.name.chars().count(),
            data.details.messages
        );
        std::fs::write(name, &png)?;
    }
    Ok(image::load_from_memory(&png)?.to_rgba8())
}
/// Whether two pictures are the same inside a rectangle.
fn same(
    a: &image::RgbaImage,
    b: &image::RgbaImage,
    (x0, y0, x1, y1): (u32, u32, u32, u32),
) -> bool {
    (y0..y1).all(|y| (x0..x1).all(|x| a.get_pixel(x, y) == b.get_pixel(x, y)))
}
fn near(pixel: [u8; 3], color: [u8; 3], tolerance: u8) -> bool {
    pixel
        .iter()
        .zip(color)
        .all(|(a, b)| a.abs_diff(b) <= tolerance)
}

#[test]
fn every_style_renders_a_png_of_the_card_size() -> Result<()> {
    assert_eq!(Style::BlackGold.size(), (1280, 650));
    assert_eq!(Style::Glass.size(), (1280, 650));
    assert_eq!(Style::Terminal.size(), (1040, 540));
    assert_eq!(Style::GoldRing.size(), (1040, 661));
    assert_eq!(Style::Blur.size(), (1040, 560));
    for style in Style::ALL {
        for (title, avatar) in [(Some("VIP"), Some(avatar_png())), (None, None)] {
            let png = card::render(style, &sample(title, avatar), &Art::default())?;
            let decoded = image::load_from_memory(&png)?;
            assert_eq!((decoded.width(), decoded.height()), style.size());
            assert!(png.len() > 10_000, "{style:?} suspiciously small");
        }
    }
    Ok(())
}

#[test]
fn the_new_layout_follows_the_reference_for_black_gold_and_glass() -> Result<()> {
    for (style, accent) in [
        (Style::BlackGold, [238, 202, 146]),
        (Style::Glass, [192, 210, 255]),
    ] {
        let data = sample(Some("工程师"), Some(avatar_png()));
        let img = draw(style, &data)?;
        assert_eq!(img.dimensions(), (1280, 650), "{style:?}");
        // The header's short bar, left of 「群名片」.
        let bar = img.get_pixel(82, 99).0;
        assert!(
            near([bar[0], bar[1], bar[2]], accent, 16),
            "{style:?}: {bar:?}"
        );
        // The photo sits in its circle at left (centre 182, 210).
        let photo = img.get_pixel(182, 210).0;
        assert!(photo[2] > 150, "{style:?}: {photo:?}");
        // A very long name is cut short of the capsule: nothing of it lands in
        // the 26 pixels before the capsule, the same as with no name at all.
        let long = CardData {
            name: "超級無敵長的名字測試一二三四五六七八九十甲乙丙丁戊己庚辛壬癸".into(),
            ..data.clone()
        };
        let empty = CardData {
            name: String::new(),
            ..data.clone()
        };
        let (long_img, empty_img) = (draw(style, &long)?, draw(style, &empty)?);
        let left = card::capsule_left(&data) as u32;
        assert!(left > 700 && left < 1000, "{style:?}: {left}");
        assert!(
            same(&long_img, &empty_img, (left - 26, 130, left, 260)),
            "{style:?}"
        );
        assert!(
            !same(&long_img, &empty_img, (302, 140, 700, 215)),
            "{style:?}"
        );
        // What is detected shows where the reference puts it; unknown is 「-」.
        let unknown = CardData {
            joined: None,
            details: Details {
                locale: "zh-CN".into(),
                ..Details::default()
            },
            ..data.clone()
        };
        let unknown_img = draw(style, &unknown)?;
        for (what, area) in [
            (
                "language",
                (card::INFO_RULES[1] as u32 + 100, 318, 1160, 348),
            ),
            ("tag", (280, 368, 990, 412)),
            ("messages", (100, 425, 440, 490)),
            ("joined", (540, 440, 1000, 490)),
            ("last post", (900, 540, 1180, 575)),
            ("group", (200, 540, 600, 575)),
        ] {
            assert!(!same(&img, &unknown_img, area), "{style:?}: {what}");
        }
        // The frame of the header and the ID are the same either way.
        assert!(same(&img, &unknown_img, (80, 85, 300, 115)), "{style:?}");
    }
    Ok(())
}

/// The mean of each channel inside a rectangle.
fn mean(img: &image::RgbaImage, (x0, y0, x1, y1): (u32, u32, u32, u32)) -> [f64; 3] {
    let mut sum = [0.0; 3];
    for y in y0..y1 {
        for x in x0..x1 {
            for (total, value) in sum.iter_mut().zip(img.get_pixel(x, y).0) {
                *total += f64::from(value);
            }
        }
    }
    let count = f64::from((x1 - x0) * (y1 - y0));
    sum.map(|total| total / count)
}

#[test]
fn black_gold_and_glass_stand_on_the_generated_artwork() -> Result<()> {
    // 09-28: the Codex pictures replaced the drawn backgrounds (which stay,
    // see the next test). Black-gold: near-black where the text goes, the
    // planet's gold rim light down the right side, a fine gold frame.
    assert_eq!(card::BACKDROP, card::Backdrop::Artwork);
    let data = sample(Some("工程师"), Some(avatar_png()));
    let img = draw(Style::BlackGold, &data)?;
    let quiet = mean(&img, (620, 110, 900, 140));
    assert!(quiet.iter().all(|c| *c < 30.0), "{quiet:?}");
    let rim = (230..330).any(|y| {
        (1190..1260).any(|x| {
            let [r, g, b, _] = img.get_pixel(x, y).0;
            r > 150 && g > 100 && i32::from(b) < i32::from(r) - 60
        })
    });
    assert!(rim, "the gold rim light at right");
    let frame = (4..24).any(|y| {
        let [r, g, b, _] = img.get_pixel(640, y).0;
        r > 110 && g > 80 && b < r
    });
    assert!(frame, "the gold frame at the top");
    // Glass: blue, mid-dark where the text goes, a light frame.
    let img = draw(Style::Glass, &data)?;
    let [r, g, b] = mean(&img, (620, 110, 900, 140));
    assert!(
        b > r + 30.0 && b > g && (60.0..190.0).contains(&b),
        "{r} {g} {b}"
    );
    let frame = (4..24).any(|y| img.get_pixel(640, y).0[..3].iter().all(|c| *c > 150));
    assert!(frame, "the light frame at the top");
    for (style, file) in [
        (Style::BlackGold, "blackgold-horizon-background.jpg"),
        (Style::Glass, "glass-horizon-background.jpg"),
    ] {
        // Built in as JPEG, not PNG: the program stays small.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/cardart")
            .join(file);
        let bytes = std::fs::read(&path)?;
        assert_eq!(&bytes[..2], [0xFF, 0xD8], "{file}");
        assert!(bytes.len() < 256 * 1024, "{file}: {}", bytes.len());
        let art = image::load_from_memory(&bytes)?.to_rgba8();
        assert_eq!(art.dimensions(), (1280, 650), "{file}");
        // The layout's mark sits over the artwork's brightest corner (the
        // rim light, glass's glow): the artwork is shaded around it, and
        // left as it is elsewhere.
        let img = draw(style, &data)?;
        let shade = |img: &image::RgbaImage, area| mean(img, area).iter().sum::<f64>();
        let (area, most) = match style {
            // A soft patch, reaching right of the letters too (black-gold's
            // near-black hides it).
            Style::BlackGold => ((1150, 94, 1162, 106), 0.75),
            // Glass: a shadow hugging the letters, with no patch around them
            // (a darker box showed on the light glass).
            _ => ((1000, 95, 1146, 105), 0.9),
        };
        assert!(
            shade(&img, area) < shade(&art, area) * most,
            "{style:?}: {} vs {}",
            shade(&img, area),
            shade(&art, area)
        );
        if style == Style::Glass {
            for around in [
                (990, 70, 1150, 80),
                (990, 122, 1150, 132),
                (1160, 85, 1180, 115),
            ] {
                assert!(same(&img, &art, around), "{around:?}");
            }
        }
        assert!(same(&img, &art, (1200, 400, 1240, 440)), "{style:?}");
    }
    Ok(())
}

#[test]
fn the_drawn_backgrounds_stay_to_go_back_to() {
    // 步驟 4n's drawing is kept: going back from the artwork is one choice
    // (card::BACKDROP). Black-gold: near-black where the text goes, the
    // planet's gold-lit limb near the top; glass: blue. The other styles
    // have only their artwork.
    let img = card::drawn_background(Style::BlackGold).expect("black-gold");
    assert_eq!(img.dimensions(), Style::BlackGold.size());
    let quiet = mean(&img, (300, 110, 560, 140));
    assert!(quiet.iter().all(|c| *c < 30.0), "{quiet:?}");
    let limb = (95..105).any(|y| {
        (840..890).any(|x| {
            let [r, g, b, _] = img.get_pixel(x, y).0;
            r > 150 && g > 100 && i32::from(b) < i32::from(r) - 60
        })
    });
    assert!(limb, "the gold-lit limb");
    let img = card::drawn_background(Style::Glass).expect("glass");
    assert_eq!(img.dimensions(), Style::Glass.size());
    let [r, g, b] = mean(&img, (620, 110, 900, 140));
    assert!(b > r + 20.0 && b > g, "{r} {g} {b}");
    assert!(card::drawn_background(Style::Terminal).is_none());
    assert!(card::drawn_background(Style::GoldRing).is_none());
}

#[test]
fn the_capsule_shows_the_title_with_a_check_or_regular() -> Result<()> {
    // The tick's gold, drawn only inside a titled member's capsule.
    let tick = [214, 170, 84];
    for style in [Style::BlackGold, Style::Glass] {
        let titled = sample(Some("VIP"), None);
        let regular = sample(None, None);
        let (with, without) = (draw(style, &titled)?, draw(style, &regular)?);
        let ticked = |img: &image::RgbaImage, data: &CardData| {
            let left = card::capsule_left(data) as u32;
            (170..222).any(|y| {
                (left + 6..1174).any(|x| {
                    let p = img.get_pixel(x, y).0;
                    near([p[0], p[1], p[2]], tick, 6)
                })
            })
        };
        assert!(ticked(&with, &titled), "{style:?}: the title has its tick");
        assert!(!ticked(&without, &regular), "{style:?}: 普通 has none");
        // The capsule's text differs (the title, or 普通); the rest of the
        // line (the photo) does not.
        assert!(!same(&with, &without, (960, 165, 1180, 228)), "{style:?}");
        assert!(same(&with, &without, (100, 130, 270, 290)), "{style:?}");
        // A long title is made smaller, then cut: the capsule never grows
        // past its widest.
        let long = sample(Some("超級無敵長的頭銜一二三四五六七八九十"), None);
        assert!(card::capsule_left(&long) >= 1180.0 - 400.0);
        draw(style, &long)?;
    }
    Ok(())
}

#[test]
fn terminal_and_gold_ring_keep_their_layout_with_the_join_date() -> Result<()> {
    // (style, the date's area, the title's area, an area of neither: the photo)
    for (style, date, level, photo) in [
        (
            Style::Terminal,
            (80, 288, 700, 332),
            (80, 242, 700, 286),
            (800, 110, 960, 270),
        ),
        (
            Style::GoldRing,
            (96, 336, 290, 410),
            (96, 248, 330, 290),
            (720, 230, 900, 400),
        ),
    ] {
        let data = sample(Some("工程师"), Some(avatar_png()));
        let img = draw(style, &data)?;
        assert_eq!(img.dimensions(), style.size());
        let unknown = draw(
            style,
            &CardData {
                joined: None,
                ..data.clone()
            },
        )?;
        assert!(!same(&img, &unknown, date), "{style:?}: the join time");
        assert!(same(&img, &unknown, photo), "{style:?}");
        let regular = draw(
            style,
            &CardData {
                title: None,
                ..data.clone()
            },
        )?;
        assert!(!same(&img, &regular, level), "{style:?}: title or 普通");
        assert!(same(&img, &regular, date), "{style:?}");
    }
    Ok(())
}

#[test]
fn a_long_gold_ring_name_shrinks_before_it_is_cut_and_stays_left_of_the_ring() -> Result<()> {
    let mut data = sample(Some("VIP 至尊會員"), None);
    data.name = "超級無敵長的名字測試一二三四五六七八九十".into();
    let img = draw(Style::GoldRing, &data)?;
    let plain = draw(
        Style::GoldRing,
        &CardData {
            name: String::new(),
            ..data.clone()
        },
    )?;
    // Nothing of the name row is drawn past x 620 (the ring's fine lines).
    assert!(same(&img, &plain, (620, 150, 660, 240)));
    assert!(!same(&img, &plain, (96, 150, 600, 240)));
    Ok(())
}

#[test]
fn a_phone_number_is_drawn_on_every_style_without_resizing_the_card() -> Result<()> {
    for style in Style::ALL {
        let plain = card::render(
            style,
            &sample(Some("VIP"), Some(avatar_png())),
            &Art::default(),
        )?;
        let mut data = sample(Some("VIP"), Some(avatar_png()));
        data.phone = Some("+8613800138000".into());
        let png = card::render(style, &data, &Art::default())?;
        let (with, without) = (
            image::load_from_memory(&png)?.to_rgba8(),
            image::load_from_memory(&plain)?.to_rgba8(),
        );
        assert_eq!(with.dimensions(), style.size(), "{style:?}");
        assert_ne!(
            with.as_raw(),
            without.as_raw(),
            "{style:?}: the number shows"
        );
        // Every style groups the digits itself (09-28 晚): the stored number
        // and the same number spaced or dashed otherwise draw one picture.
        for other in ["+86 138 0013 8000", "+86-1380 0138 000", "8613800138000"] {
            let spaced = CardData {
                phone: Some(other.into()),
                ..data.clone()
            };
            assert_eq!(
                card::render(style, &spaced, &Art::default())?,
                png,
                "{style:?}: {other}"
            );
        }
        // …and draws it grouped, not the digits alone: its spaces are there.
        // Read against the same card with an empty number (terminal and gold
        // ring keep the line, blank), or against the artwork under black-gold's
        // and glass's phone column (they write 「-」 for an empty number).
        let (blank, area) = match style {
            Style::BlackGold | Style::Glass => {
                let [first, second] = card::INFO_RULES.map(|x| x as u32);
                (builtin_art(style)?, (first + 70, 312, second - 1, 356))
            }
            _ => {
                let empty = CardData {
                    phone: Some(String::new()),
                    ..data.clone()
                };
                let png = card::render(style, &empty, &Art::default())?;
                (
                    image::load_from_memory(&png)?.to_rgba8(),
                    (0, 0, with.width(), with.height()),
                )
            }
        };
        assert_eq!(spaces(&with, &blank, area), 3, "{style:?}: +86");
        let russian = CardData {
            phone: Some("+79123456789".into()),
            ..data.clone()
        };
        let russian = card::render(style, &russian, &Art::default())?;
        assert_eq!(
            spaces(&image::load_from_memory(&russian)?.to_rgba8(), &blank, area),
            4,
            "{style:?}: +7 912 345 67 89"
        );
        if let Ok(dir) = std::env::var("CARD_SAMPLE_DIR") {
            std::fs::write(format!("{dir}/{style:?}-phone.png"), &png)?;
        }
    }
    Ok(())
}

/// Black-gold's or glass's built-in artwork, as the card starts from it.
fn builtin_art(style: Style) -> Result<image::RgbaImage> {
    let file = match style {
        Style::BlackGold => "blackgold-horizon-background.jpg",
        _ => "glass-horizon-background.jpg",
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets/cardart")
        .join(file);
    Ok(image::load_from_memory(&std::fs::read(path)?)?.to_rgba8())
}
/// The smallest rectangle (left, top, right, bottom) holding every pixel of
/// `area` where two pictures differ; `None` when they are the same there.
fn ink(
    a: &image::RgbaImage,
    b: &image::RgbaImage,
    (x0, y0, x1, y1): (u32, u32, u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let mut found: Option<(u32, u32, u32, u32)> = None;
    for y in y0..y1 {
        for x in x0..x1 {
            if a.get_pixel(x, y) != b.get_pixel(x, y) {
                found = Some(match found {
                    None => (x, y, x, y),
                    Some((l, t, r, b)) => (l.min(x), t.min(y), r.max(x), b.max(y)),
                });
            }
        }
    }
    found
}
/// How many spaces a line of text drawn in `area` has: gaps between its
/// ink (against `blank`) of 4 pixels or more. A digit's own spacing is at
/// most 2 there, a space at least 5, on every style at its phone's size.
fn spaces(a: &image::RgbaImage, blank: &image::RgbaImage, area: (u32, u32, u32, u32)) -> usize {
    let Some((left, top, right, bottom)) = ink(a, blank, area) else {
        return 0;
    };
    let inked: Vec<bool> = (left..=right)
        .map(|x| (top..=bottom).any(|y| a.get_pixel(x, y) != blank.get_pixel(x, y)))
        .collect();
    inked
        .split(|&column| column)
        .filter(|gap| gap.len() >= 4)
        .count()
}

#[test]
fn the_phone_sits_in_the_info_row_formatted_or_a_dash() -> Result<()> {
    // 09-28 晚: 「ID｜电话｜LANGUAGE」 between two fine rules; the line under
    // the @handle keeps only TG会员.
    let [first, second] = card::INFO_RULES.map(|x| x as u32);
    assert!(first > 104 && first + 300 < second && second + 300 < 1180);
    for style in [Style::BlackGold, Style::Glass] {
        let art = builtin_art(style)?;
        let data = sample(Some("工程师"), Some(avatar_png()));
        // A made-up +888 number (the reference card's own is the owner's).
        let with = CardData {
            phone: Some("+88812345678".into()),
            ..data.clone()
        };
        let (with_img, without_img) = (draw(style, &with)?, draw(style, &data)?);
        // Only the phone's column changes: not the line under the handle,
        // the ID, the language or anything below.
        assert!(
            !same(&with_img, &without_img, (first + 2, 316, second - 1, 352)),
            "{style:?}: the number shows in its column"
        );
        for (what, area) in [
            ("under the handle", (300, 250, 1180, 298)),
            ("ID", (100, 312, first, 356)),
            ("language", (second, 312, 1180, 356)),
            ("the rest", (100, 356, 1180, 650)),
        ] {
            assert!(same(&with_img, &without_img, area), "{style:?}: {what}");
        }
        // However the service spaced the digits, the picture is the same…
        for other in ["+888 1234 5678", "+888-1234-5678", "88812345678"] {
            let spaced = CardData {
                phone: Some(other.into()),
                ..data.clone()
            };
            assert!(
                same(&draw(style, &spaced)?, &with_img, (0, 0, 1280, 650)),
                "{style:?}: {other}"
            );
        }
        // …and it is grouped as the reference writes a +888 number (+888 1234
        // 5678) and as each country's plan says: as many spaces are drawn as
        // the plan puts in (only the digits would leave none; fours
        // throughout, fewer for +1 and +7).
        let value = (first + 70, 312, second - 1, 356);
        assert_eq!(spaces(&with_img, &art, value), 2, "{style:?}: +888");
        for (number, count) in [
            ("+8613800138000", 3),
            ("+14155550132", 3),
            ("+79123456789", 4),
        ] {
            let img = draw(
                style,
                &CardData {
                    phone: Some(number.into()),
                    ..data.clone()
                },
            )?;
            assert_eq!(spaces(&img, &art, value), count, "{style:?}: {number}");
        }
        // The rules are drawn where the constants say.
        for x in [first, second] {
            assert!(
                !same(&without_img, &art, (x, 318, x + 1, 348)),
                "{style:?}: {x}"
            );
        }
        // Without a number the column reads 「-」: one short, flat mark right
        // of the label (电话 ends within 70 pixels of the rule).
        let (left, top, right, bottom) =
            ink(&without_img, &art, (first + 70, 312, second - 1, 356)).expect("the dash");
        assert!(
            right - left <= 16 && bottom - top <= 6 && right < first + 120,
            "{style:?}: {:?}",
            (left, top, right, bottom)
        );
        // An empty number is no number.
        let empty = CardData {
            phone: Some(String::new()),
            ..data.clone()
        };
        assert!(same(&draw(style, &empty)?, &without_img, (0, 0, 1280, 650)));
        // A number too long for its column is made smaller, then cut, and
        // never reaches the language.
        let long = CardData {
            phone: Some("+99912345678901234567".into()),
            ..data.clone()
        };
        let long_img = draw(style, &long)?;
        let (_, _, right, _) =
            ink(&long_img, &art, (first + 70, 312, second, 356)).expect("the long number");
        assert!(right < second - 19, "{style:?}: {right}");
        assert!(same(&long_img, &without_img, (second - 19, 312, 1180, 356)));
        // Without Premium the line under the handle is left empty; the number
        // is not moved up into it.
        let plain = CardData {
            details: Details {
                premium: false,
                ..data.details.clone()
            },
            ..with.clone()
        };
        let plain_img = draw(style, &plain)?;
        assert!(same(&plain_img, &art, (300, 256, 900, 292)), "{style:?}");
        assert!(
            !same(&with_img, &art, (300, 256, 900, 292)),
            "{style:?}: TG会员"
        );
        assert!(
            same(&plain_img, &with_img, (100, 312, 1180, 650)),
            "{style:?}"
        );
        // The label follows the card's language: 电话, 電話, PHONE.
        let label = (first + 24, 316, first + 60, 352);
        let mut labels = Vec::new();
        for locale in ["zh-CN", "zh-TW", "en"] {
            let img = draw(
                style,
                &CardData {
                    details: Details {
                        locale: locale.into(),
                        ..with.details.clone()
                    },
                    ..with.clone()
                },
            )?;
            labels.push(img);
        }
        assert!(!same(&labels[0], &labels[1], label), "{style:?}: 電話");
        assert!(!same(&labels[0], &labels[2], label), "{style:?}: PHONE");
        if let Ok(dir) = std::env::var("CARD_SAMPLE_DIR") {
            for (name, img) in [
                ("long", &long_img),
                ("plain", &plain_img),
                ("en", &labels[2]),
            ] {
                img.save(format!("{dir}/{style:?}-phone-{name}.png"))?;
            }
        }
    }
    Ok(())
}

#[test]
fn phone_numbers_are_grouped_after_the_country_code() {
    for (stored, printed) in [
        // The plan's examples (+888 as the reference card writes it, on a
        // made-up number).
        ("+88812345678", "+888 1234 5678"),
        ("+8613800138000", "+86 138 0013 8000"),
        ("+14155550132", "+1 415 555 0132"),
        ("+886912345678", "+886 912 345 678"),
        ("+85291234567", "+852 9123 4567"),
        ("+79123456789", "+7 912 345 67 89"),
        ("+447911123456", "+44 7911 123456"),
        ("+819012345678", "+81 90 1234 5678"),
        ("+85512345678", "+855 12 345 678"),
        ("+855961234567", "+855 96 123 4567"),
        // Only the digits count: the service's spacing, dashes, no 「+」.
        ("+86 138-0013 8000", "+86 138 0013 8000"),
        ("8613800138000", "+86 138 0013 8000"),
        (" +888 1234 5678 ", "+888 1234 5678"),
        // A listed code followed by a length not listed: the rest in fours.
        ("+8881234", "+888 1234"),
        ("+888123456789", "+888 1234 5678 9"),
        ("+861234567", "+86 1234 567"),
        ("+86", "+86"),
        // A code not listed: fours from the 「+」.
        ("+99912345678", "+9991 2345 678"),
    ] {
        assert_eq!(card::format_phone(stored), printed, "{stored}");
    }
    // No digits: kept as it is.
    assert_eq!(card::format_phone(""), "");
    assert_eq!(card::format_phone(" - "), "-");
    // Every plan adds up to its length, and no code begins another (else a
    // number could be split at the wrong place).
    for (code, length, groups) in card::PHONE_PLANS {
        assert_eq!(groups.iter().sum::<usize>(), *length, "{code}");
        assert!(
            (1..=3).contains(&code.len()) && code.chars().all(|c| c.is_ascii_digit()),
            "{code}"
        );
        for (other, _, _) in card::PHONE_PLANS {
            assert!(
                other == code || !other.starts_with(code),
                "{code} begins {other}"
            );
        }
        let same_plan = card::PHONE_PLANS
            .iter()
            .filter(|(other, other_length, _)| other == code && other_length == length);
        assert_eq!(same_plan.count(), 1, "{code} {length} twice");
    }
}

#[test]
fn styles_parse_their_names_and_fall_back_to_glass() {
    for style in Style::ALL {
        assert_eq!(Style::parse(style.key()), style);
    }
    assert_eq!(Style::parse("black_gold"), Style::BlackGold);
    assert_eq!(Style::parse("gold_ring"), Style::GoldRing);
    assert_eq!(Style::parse("blur"), Style::Blur);
    // Before 09-28 the gold ring was stored as 「blackgold」.
    assert_eq!(Style::parse("blackgold"), Style::GoldRing);
    assert_eq!(Style::parse("whatever"), Style::Glass);
    assert_eq!(Style::BlackGold.mark(), "01 / BLACK & GOLD");
    assert_eq!(Style::Glass.mark(), "02 / FROSTED GLASS");
    assert_eq!(Style::Terminal.mark(), "03 / TERMINAL");
    assert_eq!(Style::GoldRing.mark(), "04 / GOLD RING");
    assert_eq!(Style::Blur.mark(), "05 / AVATAR BLUR");
}

#[test]
fn artwork_replaces_the_placeholder_and_overlays_sit_on_top() -> Result<()> {
    for style in Style::ALL {
        let (width, height) = style.size();
        let mut bg = image::RgbaImage::from_pixel(width, height, image::Rgba([200, 0, 0, 255]));
        bg.put_pixel(5, 5, image::Rgba([1, 2, 3, 255]));
        let mut bg_png = std::io::Cursor::new(Vec::new());
        bg.write_to(&mut bg_png, image::ImageFormat::Png)?;
        let mut fg = image::RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 0]));
        for x in width - 40..width {
            for y in height - 40..height {
                fg.put_pixel(x, y, image::Rgba([0, 200, 0, 255]));
            }
        }
        let mut fg_png = std::io::Cursor::new(Vec::new());
        fg.write_to(&mut fg_png, image::ImageFormat::Png)?;
        let art = Art {
            background: Some(bg_png.into_inner()),
            overlay: Some(fg_png.into_inner()),
        };
        let png = card::render(style, &sample(Some("VIP"), None), &art)?;
        let img = image::load_from_memory(&png)?.to_rgba8();
        // The background pixel survives: no built-in decoration is drawn over it.
        assert_eq!(img.get_pixel(5, 5).0[..3], [1, 2, 3], "{style:?}");
        assert_eq!(
            img.get_pixel(width - 20, height - 20).0[..3],
            [0, 200, 0],
            "{style:?}"
        );
        if let Ok(dir) = std::env::var("CARD_SAMPLE_DIR") {
            std::fs::write(format!("{dir}/art-{style:?}.png"), &png)?;
        }
    }
    assert!(card::validate_art(b"not an image").is_err());
    let small = image::RgbaImage::new(100, 100);
    let mut small_png = std::io::Cursor::new(Vec::new());
    small.write_to(&mut small_png, image::ImageFormat::Png)?;
    assert!(card::validate_art(&small_png.into_inner()).is_err());
    Ok(())
}

#[test]
fn a_normalized_background_fills_the_style_canvas_as_jpeg() -> Result<()> {
    // A 2000×1000 picture, left half dark, right half light.
    let mut wide = image::RgbImage::from_pixel(2000, 1000, image::Rgb([20, 20, 20]));
    for x in 1000..2000 {
        for y in 0..1000 {
            wide.put_pixel(x, y, image::Rgb([230, 230, 230]));
        }
    }
    let mut png = std::io::Cursor::new(Vec::new());
    wide.write_to(&mut png, image::ImageFormat::Png)?;
    let png = png.into_inner();
    for style in Style::ALL {
        let jpeg = card::normalize_background(style, &png)?;
        assert_eq!(&jpeg[..2], [0xFF, 0xD8], "{style:?}: JPEG");
        let decoded = image::load_from_memory(&jpeg)?.to_rgb8();
        assert_eq!(decoded.dimensions(), style.size(), "{style:?}");
        // Centre crop: the dark half on the left, the light on the right.
        let (w, h) = style.size();
        assert!(decoded.get_pixel(10, h / 2).0[0] < 60, "{style:?}");
        assert!(decoded.get_pixel(w - 10, h / 2).0[0] > 190, "{style:?}");
        // The same file always gives the same bytes.
        assert_eq!(card::normalize_background(style, &png)?, jpeg);
    }
    assert!(card::normalize_background(Style::Glass, b"not an image").is_err());
    // A picture past 8000 pixels on a side is refused before its pixels are
    // decoded (a small file can unpack into hundreds of megabytes), with its
    // own reason; 8000 itself is fine.
    let strip = |width: u32| -> Result<Vec<u8>> {
        let mut png = std::io::Cursor::new(Vec::new());
        image::GrayImage::from_pixel(width, 540, image::Luma([90]))
            .write_to(&mut png, image::ImageFormat::Png)?;
        Ok(png.into_inner())
    };
    let wide = strip(card::MAX_ART_SIDE + 1)?;
    assert!(wide.len() < 2 * 1024 * 1024);
    for refused in [
        card::validate_art(&wide),
        card::normalize_background(Style::Glass, &wide).map(|_| ()),
    ] {
        assert_eq!(
            refused.unwrap_err().to_string(),
            "圖片太大：長寬最多 8000 像素。"
        );
    }
    card::validate_art(&strip(card::MAX_ART_SIDE)?)?;
    Ok(())
}

// ---- 09-29 細節修正二 (核表 R45 (7), F472) ---------------------------------

/// A photo of one colour.
fn solid_png(color: [u8; 3]) -> Vec<u8> {
    let img =
        image::RgbaImage::from_pixel(96, 96, image::Rgba([color[0], color[1], color[2], 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[test]
fn the_terminal_card_keeps_its_photo_and_text_inside_the_window() -> Result<()> {
    let (left, top, right, bottom) = card::TERMINAL_WINDOW;
    let (cx, cy, r) = card::TERMINAL_AVATAR;
    // The photo sits inside the artwork's window (it hung over its right
    // edge at x 880 before).
    assert!(cx - r > left && cx + r < right && cy - r > top && cy + r < bottom);
    // Two photos of different colours differ only inside the window.
    let with = |color: [u8; 3]| {
        let mut data = sample(None, Some(solid_png(color)));
        data.name = "美國 兔子".into();
        draw(Style::Terminal, &data)
    };
    let (red, blue) = (with([255, 0, 0])?, with([0, 0, 255])?);
    let mut changed = 0;
    for (x, y, pixel) in red.enumerate_pixels() {
        if pixel != blue.get_pixel(x, y) {
            changed += 1;
            assert!(
                (x as f32) > left && (x as f32) < right && (y as f32) > top && (y as f32) < bottom,
                "photo drawn outside the window at ({x}, {y})"
            );
        }
    }
    assert!(changed > 1000, "the photo was drawn");
    // A long name, handle and title stop short of the photo.
    let photo = Some(solid_png([255, 0, 0]));
    let mut short = sample(Some("VIP"), photo.clone());
    short.name = "兔".into();
    short.username = Some("ab".into());
    let mut long = sample(Some(&"長".repeat(40)), photo);
    long.name = "很長很長的名字".repeat(10);
    long.username = Some("a_very_long_username_of_32_chars".into());
    let (a, b) = (
        draw(Style::Terminal, &short)?,
        draw(Style::Terminal, &long)?,
    );
    let photo_box = (
        (cx - r - 4.0) as u32,
        (cy - r - 4.0) as u32,
        (cx + r + 4.0) as u32,
        (cy + r + 4.0) as u32,
    );
    assert!(same(&a, &b, photo_box), "text ran under the photo");
    // Nothing is written outside the window's right edge either.
    assert!(same(
        &a,
        &b,
        (right as u32 + 1, 0, card::WIDTH, card::HEIGHT)
    ));
    Ok(())
}

#[test]
fn gallery_presets_fit_their_layout_and_the_sheet_shows_them_all() -> Result<()> {
    // 內建底圖庫 (10-19): every preset is its layout's canvas already (stored
    // as is on a pick), small enough, and the sheet of all of them renders.
    for preset in card::PRESETS {
        let decoded = image::load_from_memory(preset.bytes)?;
        assert_eq!(
            (decoded.width(), decoded.height()),
            preset.style.size(),
            "{}",
            preset.key
        );
        assert!(preset.bytes.len() <= 200 * 1024, "{} too big", preset.key);
        assert!(
            preset.bytes.starts_with(&[0xFF, 0xD8]),
            "{} not JPEG",
            preset.key
        );
    }
    let presets = card::presets(Style::BlackGold);
    assert_eq!(presets.len(), 6);
    assert!(card::presets(Style::Glass).is_empty());
    let tiles: Vec<(String, &[u8])> = std::iter::once((
        "内建预设".to_owned(),
        card::default_background(Style::BlackGold),
    ))
    .chain(presets.iter().map(|p| (p.names[1].to_owned(), p.bytes)))
    .collect();
    let sheet = card::gallery_sheet(Style::BlackGold, &tiles, Some(2))?;
    if let Ok(dir) = std::env::var("CARD_SAMPLE_DIR") {
        std::fs::write(format!("{dir}/gallery-sheet.jpg"), &sheet)?;
    }
    let img = image::load_from_memory(&sheet)?.to_rgba8();
    // Two columns of 600-wide thumbnails, four rows for seven tiles.
    assert_eq!(img.dimensions(), (1272, 1580));
    // A VIP card drawn on a preset keeps that preset's pixels where no text
    // goes (bottom-left corner inside the frame).
    let art = Art {
        background: Some(presets[0].bytes.to_vec()),
        overlay: None,
    };
    let png = card::render(Style::BlackGold, &sample(Some("VIP"), None), &art)?;
    let drawn = image::load_from_memory(&png)?.to_rgba8();
    let source = image::load_from_memory(presets[0].bytes)?.to_rgba8();
    let (a, b) = (drawn.get_pixel(40, 620).0, source.get_pixel(40, 620).0);
    assert!(
        a[..3].iter().zip(&b[..3]).all(|(x, y)| x.abs_diff(*y) <= 4),
        "{a:?} vs {b:?}"
    );
    Ok(())
}

/// 頭像虛化 (1.1 補六十四): the member's photo, blurred and darkened, fills
/// the canvas behind the panel; without a photo the stand-in (or an
/// uploaded background) shows instead.
#[test]
fn the_blur_layout_puts_the_blurred_photo_behind_a_panel() -> Result<()> {
    let with_photo = draw(Style::Blur, &sample(None, Some(avatar_png())))?;
    let without = draw(Style::Blur, &sample(None, None))?;
    assert_eq!(with_photo.dimensions(), (1040, 560));
    // Outside the panel the background is the photo (blue 200 throughout),
    // darkened by 0.42, and blurred: neighbours alike.
    let corner = with_photo.get_pixel(5, 5).0;
    let beside = with_photo.get_pixel(13, 5).0;
    assert!((90..=140).contains(&corner[2]), "{corner:?}");
    assert!(
        corner
            .iter()
            .zip(beside.iter())
            .all(|(a, b)| a.abs_diff(*b) <= 6),
        "{corner:?} vs {beside:?}"
    );
    assert_ne!(corner[..3], without.get_pixel(5, 5).0[..3]);
    // Without a photo the stand-in dusk is drawn; the panel lightens it.
    let (outside, inside) = (without.get_pixel(20, 280).0, without.get_pixel(70, 280).0);
    let sum = |p: [u8; 4]| p[..3].iter().map(|v| *v as u32).sum::<u32>();
    assert!(sum(inside) > sum(outside) + 40, "{inside:?} vs {outside:?}");
    // An uploaded background shows only for a member without a photo.
    let bg = image::RgbaImage::from_pixel(1040, 560, image::Rgba([200, 0, 0, 255]));
    let mut bg_png = std::io::Cursor::new(Vec::new());
    bg.write_to(&mut bg_png, image::ImageFormat::Png)?;
    let art = Art {
        background: Some(bg_png.into_inner()),
        overlay: None,
    };
    let on_art = card::render(Style::Blur, &sample(None, None), &art)?;
    let on_art = image::load_from_memory(&on_art)?.to_rgba8();
    assert_eq!(on_art.get_pixel(5, 5).0[..3], [200, 0, 0]);
    let photo_over_art = card::render(Style::Blur, &sample(None, Some(avatar_png())), &art)?;
    let photo_over_art = image::load_from_memory(&photo_over_art)?.to_rgba8();
    assert_eq!(photo_over_art.get_pixel(5, 5).0[..3], corner[..3]);
    Ok(())
}

/// Every field the reference layout shows is drawn here too (11-03, the
/// user: the format is ours; the sample's 靓 and bio are not drawn):
/// Premium, the language, the group tag, the 30-day count and the join
/// time each change their own area and nothing else; the header's bar is
/// amber; the phone takes the middle cell.
#[test]
fn the_blur_layout_shows_what_the_reference_layout_shows() -> Result<()> {
    let full = sample(Some("工程师"), None);
    let bare = CardData {
        joined: None,
        details: Details {
            locale: "zh-CN".into(),
            group: "测试群".into(),
            ..Details::default()
        },
        ..full.clone()
    };
    let (a, b) = (draw(Style::Blur, &full)?, draw(Style::Blur, &bare)?);
    let bar = a.get_pixel(81, 80).0;
    assert!(
        near([bar[0], bar[1], bar[2]], [230, 166, 86], 16),
        "{bar:?}"
    );
    for (what, area) in [
        ("premium", (330, 224, 600, 244)),
        ("language", (810, 287, 955, 314)),
        ("tag", (470, 333, 900, 357)),
        ("count", (330, 374, 500, 422)),
        ("joined", (570, 383, 900, 413)),
        ("last post", (700, 478, 960, 498)),
    ] {
        assert!(!same(&a, &b, area), "{what} should differ");
    }
    for (what, area) in [
        ("header", (80, 70, 300, 95)),
        ("name", (330, 130, 600, 182)),
        ("id", (330, 287, 480, 314)),
        ("group", (80, 478, 300, 498)),
    ] {
        assert!(same(&a, &b, area), "{what} should not differ");
    }
    let phoned = CardData {
        phone: Some("+886912345678".into()),
        ..full.clone()
    };
    assert!(!same(
        &a,
        &draw(Style::Blur, &phoned)?,
        (530, 287, 760, 314)
    ));
    Ok(())
}
