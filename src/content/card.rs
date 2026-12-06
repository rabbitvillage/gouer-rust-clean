//! Group card rendering (A2): a member's profile card drawn in pure Rust in one
//! of four styles. No browser, no external service; the font is embedded.
use crate::bot::lang;
use ab_glyph::{Font, FontRef, PxScale, ScaleFont, VariableFont, point};
use anyhow::{Context, Result};
use image::{Rgba, RgbaImage, imageops};
use serde::Serialize;
use std::sync::{Arc, Mutex, OnceLock};

pub const WIDTH: u32 = 1040;
/// Height of the terminal card.
pub const HEIGHT: u32 = 540;
/// The terminal artwork's window (left, top, right, bottom): the card's
/// text and photo stay inside it.
pub const TERMINAL_WINDOW: (f32, f32, f32, f32) = (47.0, 54.0, 818.0, 471.0);
/// The terminal card's photo (centre x, centre y, radius), in the window's
/// top right corner (09-29: it hung over the window's edge at x 880).
pub const TERMINAL_AVATAR: (f32, f32, f32) = (720.0, 190.0, 72.0);
/// Black-gold and glass follow the owner's reference card of 09-28: 1280×650.
pub const REFERENCE_WIDTH: u32 = 1280;
pub const REFERENCE_HEIGHT: u32 = 650;
/// Gold ring (the black-gold of 09-26) is taller: its artwork, the owner's
/// pick of 09-26 (a gold ring for the photo on black marble), is 1573×1000,
/// and cropping it to the terminal's shape would cut its frame.
pub const GOLD_RING_HEIGHT: u32 = 661;
/// 頭像虛化 (1.1 補六十四, 11-03): the member's photo, enlarged to fill the
/// canvas and blurred, is the background; the owner's sample card is 1040×560.
pub const BLUR_HEIGHT: u32 = 560;
/// Cards go out as JPEG at this quality: the platform re-encodes photos anyway,
/// and the file is 5–12 times smaller than the PNG (09-26: glass 684→54 KB,
/// terminal 604→49 KB, black-gold 1083→188 KB), and the upload from Taiwan to
/// the platform's servers was most of a card's time.
pub const JPEG_QUALITY: u8 = 85;
/// An uploaded background is stored cut to its canvas, as JPEG at this quality.
pub const BACKGROUND_JPEG_QUALITY: u8 = 90;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// The owner's reference layout of 09-28 on black and gold: members
    /// with a title get it by default.
    BlackGold,
    /// The same layout on frosted glass: members without a title.
    Glass,
    Terminal,
    /// The black-gold of 09-26 (the photo in a gold ring), kept as 金环.
    GoldRing,
    /// 頭像虛化 (1.1 補六十四): a frosted panel over the member's own photo,
    /// blurred to fill the canvas — the owner's sample card of 11-03.
    Blur,
}
impl Style {
    pub const ALL: [Style; 5] = [
        Self::BlackGold,
        Self::Glass,
        Self::Terminal,
        Self::GoldRing,
        Self::Blur,
    ];
    /// The card's canvas, width and height.
    pub fn size(self) -> (u32, u32) {
        match self {
            Self::BlackGold | Self::Glass => (REFERENCE_WIDTH, REFERENCE_HEIGHT),
            Self::GoldRing => (WIDTH, GOLD_RING_HEIGHT),
            Self::Terminal => (WIDTH, HEIGHT),
            Self::Blur => (WIDTH, BLUR_HEIGHT),
        }
    }
    /// A stored name; anything unknown is glass. `blackgold` was the gold
    /// ring's name before 09-28.
    pub fn parse(value: &str) -> Self {
        match value {
            "terminal" => Self::Terminal,
            "black_gold" => Self::BlackGold,
            "gold_ring" | "blackgold" => Self::GoldRing,
            "blur" => Self::Blur,
            _ => Self::Glass,
        }
    }
    /// The stored name (`black_gold`, `glass`, `terminal`, `gold_ring`,
    /// `blur`).
    pub fn key(self) -> &'static str {
        match self {
            Self::BlackGold => "black_gold",
            Self::Glass => "glass",
            Self::Terminal => "terminal",
            Self::GoldRing => "gold_ring",
            Self::Blur => "blur",
        }
    }
    /// The small mark in the card's top right corner (the reference card's
    /// `01 / BLACK & GOLD`): the layout's number and English name. The blur
    /// layout has one but does not draw it (its sample has none).
    pub fn mark(self) -> &'static str {
        match self {
            Self::BlackGold => "01 / BLACK & GOLD",
            Self::Glass => "02 / FROSTED GLASS",
            Self::Terminal => "03 / TERMINAL",
            Self::GoldRing => "04 / GOLD RING",
            Self::Blur => "05 / AVATAR BLUR",
        }
    }
}
/// Generated artwork for one style: a full-canvas background and an optional
/// transparent overlay drawn above the information layer. Without artwork the
/// built-in background is used so cards still render.
#[derive(Clone, Debug, Default)]
pub struct Art {
    pub background: Option<Vec<u8>>,
    pub overlay: Option<Vec<u8>>,
}
#[derive(Clone, Debug)]
pub struct CardData {
    pub name: String,
    pub username: Option<String>,
    pub id: i64,
    /// On the group's 尊贵 list (1.1), with their title there (empty: none).
    /// The capsule shows the title, or 尊贵, with a gold tick; off the list
    /// (`None`) it reads 普通.
    pub title: Option<String>,
    /// When the member joined this group, `YYYY.MM.DD HH:MM` (进群时间).
    pub joined: Option<String>,
    /// The terminal's and the gold ring's footer text.
    pub label: String,
    /// Raw JPEG/PNG bytes of the profile photo, if any.
    pub avatar: Option<Vec<u8>>,
    /// The member's phone number as stored (`+86…`), when the group shows
    /// numbers and the member made theirs visible (09-26); drawn grouped by
    /// [`format_phone`].
    pub phone: Option<String>,
    pub details: Details,
}
/// What the reference layout adds, all detected on its own (09-28): only the
/// title is set by hand. Anything unknown is drawn as 「-」.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Details {
    /// The member has Telegram Premium (「TG会员」).
    pub premium: bool,
    /// The member's app language (`zh-hans`, `en`…).
    pub language: Option<String>,
    /// 群内标记: the tag or custom title Telegram gives the member in this
    /// group (10-03: never the title set here).
    pub tag: Option<String>,
    /// The member's messages here over the last 30 days.
    pub messages: i64,
    /// When the member last posted here, `YYYY.MM.DD HH:MM`.
    pub last_post: Option<String>,
    /// The group's title.
    pub group: String,
    /// The labels' language (`zh-TW`, `zh-CN`, `en`).
    pub locale: String,
    /// 普通頭銜 (10-03 業主): the title a member on the 普通 list was given;
    /// the capsule reads it in place of 普通, without the tick. Left out
    /// when empty, so a card without one is the card it was.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub regular_title: String,
}

/// The embedded variable font at a given weight (its default instance is Thin).
fn font_with(weight: f32) -> FontRef<'static> {
    let mut font = FontRef::try_from_slice(include_bytes!("../../assets/fonts/NotoSansSC-VF.ttf"))
        .expect("embedded font");
    font.set_variation(b"wght", weight);
    font
}
fn font(bold: bool) -> &'static FontRef<'static> {
    static REGULAR: OnceLock<FontRef<'static>> = OnceLock::new();
    static HEAVY: OnceLock<FontRef<'static>> = OnceLock::new();
    if bold {
        HEAVY.get_or_init(|| font_with(800.0))
    } else {
        REGULAR.get_or_init(|| font_with(400.0))
    }
}
fn blend(dst: &mut Rgba<u8>, src: [u8; 3], alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    for (channel, value) in dst.0.iter_mut().zip(src) {
        *channel = (*channel as f32 * (1.0 - a) + value as f32 * a).round() as u8;
    }
    dst.0[3] = 255;
}
/// Shade the artwork softly over `area` (left, top, right, bottom): `strength`
/// of `color` inside, fading out over `feather` pixels, so small text over a
/// bright part of a dark background stays readable. On a light background
/// the patch shows as a box (see [`spaced_shadow`] there).
fn scrim(
    img: &mut RgbaImage,
    (x0, y0, x1, y1): (f32, f32, f32, f32),
    feather: f32,
    color: [u8; 3],
    strength: f32,
) {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (left, right) = ((x0 - feather).max(0.0) as u32, (x1 + feather).min(w) as u32);
    let (top, bottom) = ((y0 - feather).max(0.0) as u32, (y1 + feather).min(h) as u32);
    for py in top..bottom {
        for px in left..right {
            let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
            let dx = (x0 - fx).max(fx - x1).max(0.0);
            let dy = (y0 - fy).max(fy - y1).max(0.0);
            let t = 1.0 - ((dx * dx + dy * dy).sqrt() / feather).min(1.0);
            if t > 0.0 {
                blend(
                    img.get_pixel_mut(px, py),
                    color,
                    strength * t * t * (3.0 - 2.0 * t),
                );
            }
        }
    }
}
/// A soft shadow hugging spaced text drawn at (x, y) (see [`draw_spaced`]):
/// the letters' coverage blurred by `sigma` and laid in `color` at up to
/// `strength`, so small light text over a bright, light part of the artwork
/// stays readable with no patch around it.
#[allow(clippy::too_many_arguments)]
fn spaced_shadow(
    img: &mut RgbaImage,
    (size, spacing): (f32, f32),
    x: f32,
    y: f32,
    text: &str,
    sigma: f32,
    color: [u8; 3],
    strength: f32,
) {
    let pad = (sigma * 3.0).ceil();
    let width = spaced_width(size, spacing, text) + pad * 2.0;
    let mut mask = RgbaImage::new(width.ceil() as u32, (size * 1.3 + pad * 2.0).ceil() as u32);
    draw_spaced(&mut mask, (size, spacing), pad, pad, [255, 255, 255], text);
    let mask = imageops::blur(&mask, sigma);
    let (left, top) = ((x - pad).round() as i64, (y - pad).round() as i64);
    for (mx, my, value) in mask.enumerate_pixels() {
        let (px, py) = (left + i64::from(mx), top + i64::from(my));
        if px < 0 || py < 0 || px >= i64::from(img.width()) || py >= i64::from(img.height()) {
            continue;
        }
        // Blurred thin strokes cover little: lift it so the shade reaches
        // `strength` beside the letters.
        let cover = (f32::from(value.0[0]) / 255.0 * 3.0).min(1.0);
        if cover > 0.0 {
            blend(
                img.get_pixel_mut(px as u32, py as u32),
                color,
                strength * cover,
            );
        }
    }
}
/// Anti-aliased coverage of a rounded rectangle at pixel (px, py).
fn rr_coverage(px: i32, py: i32, x: i32, y: i32, w: i32, h: i32, radius: i32) -> f32 {
    if px < x || py < y || px >= x + w || py >= y + h {
        return 0.0;
    }
    let r = radius.max(0) as f32;
    let cx = (px as f32 + 0.5).clamp(x as f32 + r, (x + w) as f32 - r);
    let cy = (py as f32 + 0.5).clamp(y as f32 + r, (y + h) as f32 - r);
    let d = ((px as f32 + 0.5 - cx).powi(2) + (py as f32 + 0.5 - cy).powi(2)).sqrt();
    (r - d + 0.5).clamp(0.0, 1.0)
}
/// Rounded rectangle with anti-aliased corners.
#[allow(clippy::too_many_arguments)]
fn rounded_rect(
    img: &mut RgbaImage,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius: i32,
    color: [u8; 3],
    alpha: f32,
) {
    for py in y.max(0)..(y + h).min(img.height() as i32) {
        for px in x.max(0)..(x + w).min(img.width() as i32) {
            let coverage = rr_coverage(px, py, x, y, w, h, radius);
            if coverage > 0.0 {
                blend(
                    img.get_pixel_mut(px as u32, py as u32),
                    color,
                    alpha * coverage,
                );
            }
        }
    }
}
/// A rounded rectangle's outline, `stroke` pixels wide, anti-aliased.
fn outline(
    img: &mut RgbaImage,
    (x, y, w, h): (i32, i32, i32, i32),
    radius: i32,
    stroke: f32,
    color: [u8; 3],
    alpha: f32,
) {
    let inner = stroke.ceil() as i32;
    for py in y.max(0)..(y + h).min(img.height() as i32) {
        for px in x.max(0)..(x + w).min(img.width() as i32) {
            let near = px < x + radius
                || px >= x + w - radius
                || py < y + radius
                || py >= y + h - radius
                || px < x + inner
                || px >= x + w - inner
                || py < y + inner
                || py >= y + h - inner;
            if !near {
                continue;
            }
            let outer = rr_coverage(px, py, x, y, w, h, radius);
            let inside = rr_coverage(
                px,
                py,
                x + inner,
                y + inner,
                w - 2 * inner,
                h - 2 * inner,
                (radius - inner).max(0),
            );
            let coverage = (outer - inside) * (stroke / inner as f32).min(1.0);
            if coverage > 0.0 {
                blend(
                    img.get_pixel_mut(px as u32, py as u32),
                    color,
                    alpha * coverage,
                );
            }
        }
    }
}
fn circle(img: &mut RgbaImage, cx: f32, cy: f32, radius: f32, color: [u8; 3], alpha: f32) {
    let (x0, y0) = (
        (cx - radius - 1.0).max(0.0) as i32,
        (cy - radius - 1.0).max(0.0) as i32,
    );
    let (x1, y1) = (
        ((cx + radius + 1.0) as i32).min(img.width() as i32),
        ((cy + radius + 1.0) as i32).min(img.height() as i32),
    );
    for py in y0..y1 {
        for px in x0..x1 {
            let d = ((px as f32 + 0.5 - cx).powi(2) + (py as f32 + 0.5 - cy).powi(2)).sqrt();
            let coverage = (radius - d + 0.5).clamp(0.0, 1.0);
            if coverage > 0.0 {
                blend(
                    img.get_pixel_mut(px as u32, py as u32),
                    color,
                    alpha * coverage,
                );
            }
        }
    }
}
/// A ring `width` pixels wide centred on `radius`.
fn ring(
    img: &mut RgbaImage,
    (cx, cy, radius): (f32, f32, f32),
    width: f32,
    color: [u8; 3],
    alpha: f32,
) {
    let reach = radius + width + 1.0;
    let (x0, y0) = ((cx - reach).max(0.0) as u32, (cy - reach).max(0.0) as u32);
    let (x1, y1) = (
        ((cx + reach) as u32).min(img.width()),
        ((cy + reach) as u32).min(img.height()),
    );
    for py in y0..y1 {
        for px in x0..x1 {
            let d = ((px as f32 + 0.5 - cx).powi(2) + (py as f32 + 0.5 - cy).powi(2)).sqrt();
            let coverage = (width / 2.0 - (d - radius).abs() + 0.5).clamp(0.0, 1.0);
            if coverage > 0.0 {
                blend(img.get_pixel_mut(px, py), color, alpha * coverage);
            }
        }
    }
}
/// A soft glow around a circle's edge.
fn glow_ring(
    img: &mut RgbaImage,
    (cx, cy, radius): (f32, f32, f32),
    spread: f32,
    color: [u8; 3],
    strength: f32,
) {
    let reach = radius + spread * 3.0;
    let (x0, y0) = ((cx - reach).max(0.0) as u32, (cy - reach).max(0.0) as u32);
    let (x1, y1) = (
        ((cx + reach) as u32).min(img.width()),
        ((cy + reach) as u32).min(img.height()),
    );
    for py in y0..y1 {
        for px in x0..x1 {
            let d = ((px as f32 + 0.5 - cx).powi(2) + (py as f32 + 0.5 - cy).powi(2)).sqrt();
            if d < radius {
                continue;
            }
            let alpha = strength * (-((d - radius) / spread).powi(2)).exp();
            if alpha > 0.004 {
                blend(img.get_pixel_mut(px, py), color, alpha);
            }
        }
    }
}
fn text_width(size: f32, bold: bool, text: &str) -> f32 {
    let scaled = font(bold).as_scaled(PxScale::from(size));
    text.chars()
        .map(|c| scaled.h_advance(scaled.glyph_id(c)))
        .sum()
}
/// How glyph pixels are coloured: one colour, or a top-to-bottom gradient
/// across the glyph height (the "matching gradient" on names).
#[derive(Clone, Copy)]
enum Fill {
    Solid([u8; 3], f32),
    Vertical([u8; 3], [u8; 3]),
}
/// Draw text with its top-left at (x, y). Returns the advance width.
fn draw_text_fill(
    img: &mut RgbaImage,
    size: f32,
    x: f32,
    y: f32,
    fill: Fill,
    bold: bool,
    text: &str,
) -> f32 {
    let face = font(bold);
    let scaled = face.as_scaled(PxScale::from(size));
    let baseline = y + scaled.ascent();
    let mut cursor = x;
    for c in text.chars() {
        let id = scaled.glyph_id(c);
        let glyph = id.with_scale_and_position(PxScale::from(size), point(cursor, baseline));
        if let Some(outlined) = face.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, coverage| {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                if px < 0 || py < 0 || px as u32 >= img.width() || py as u32 >= img.height() {
                    return;
                }
                let (color, alpha) = match fill {
                    Fill::Solid(color, alpha) => (color, alpha),
                    Fill::Vertical(top, bottom) => {
                        let t = ((py as f32 - (y + size * 0.12)) / (size * 0.8)).clamp(0.0, 1.0);
                        let mix = |i: usize| {
                            (top[i] as f32 * (1.0 - t) + bottom[i] as f32 * t).round() as u8
                        };
                        ([mix(0), mix(1), mix(2)], 1.0)
                    }
                };
                blend(
                    img.get_pixel_mut(px as u32, py as u32),
                    color,
                    alpha * coverage,
                );
            });
        }
        cursor += scaled.h_advance(id);
    }
    cursor - x
}
/// Draw text with its top-left at (x, y). Returns the advance width.
#[allow(clippy::too_many_arguments)]
fn draw_text(
    img: &mut RgbaImage,
    size: f32,
    x: f32,
    y: f32,
    color: [u8; 3],
    alpha: f32,
    bold: bool,
    text: &str,
) -> f32 {
    draw_text_fill(img, size, x, y, Fill::Solid(color, alpha), bold, text)
}
fn fit(text: &str, size: f32, bold: bool, max_width: f32) -> String {
    if text_width(size, bold, text) <= max_width {
        return text.to_owned();
    }
    let mut out = String::new();
    for c in text.chars() {
        if text_width(size, bold, &format!("{out}{c}…")) > max_width {
            break;
        }
        out.push(c);
    }
    format!("{out}…")
}
/// Top of a line of `size` pixels whose middle is at `middle` (the font's
/// ascent is 0.8 of the pixel size, and an ideograph's middle sits 0.26
/// above the baseline).
fn centred(size: f32, middle: f32) -> f32 {
    middle - size * 0.54
}
/// Text with extra space between letters (the reference layout's small
/// capitals).
fn draw_spaced(
    img: &mut RgbaImage,
    (size, spacing): (f32, f32),
    x: f32,
    y: f32,
    color: [u8; 3],
    text: &str,
) -> f32 {
    let mut cursor = x;
    for c in text.chars() {
        cursor += draw_text(img, size, cursor, y, color, 1.0, false, &c.to_string()) + spacing;
    }
    cursor - x
}
fn spaced_width(size: f32, spacing: f32, text: &str) -> f32 {
    text_width(size, false, text) + spacing * text.chars().count() as f32
}
/// The profile photo decoded and cut to a centred square.
fn avatar_square(data: &CardData) -> Option<RgbaImage> {
    let bytes = data.avatar.as_deref()?;
    let decoded = image::load_from_memory(bytes).ok()?.to_rgba8();
    let side = decoded.width().min(decoded.height());
    Some(
        imageops::crop_imm(
            &decoded,
            (decoded.width() - side) / 2,
            (decoded.height() - side) / 2,
            side,
            side,
        )
        .to_image(),
    )
}
fn avatar_image(data: &CardData, size: u32) -> Option<RgbaImage> {
    Some(imageops::resize(
        &avatar_square(data)?,
        size,
        size,
        imageops::FilterType::Triangle,
    ))
}
/// Colours of the stand-in for a missing photo: the disc and the initial.
const PLACEHOLDER: ([u8; 3], [u8; 3]) = ([70, 76, 110], [230, 235, 245]);
fn draw_avatar(
    img: &mut RgbaImage,
    data: &CardData,
    (cx, cy, radius): (f32, f32, f32),
    (ring, width): ([u8; 3], f32),
    (disc, letter): ([u8; 3], [u8; 3]),
) {
    circle(img, cx, cy, radius + width, ring, 0.9);
    draw_photo(img, data, (cx, cy, radius), (disc, letter));
}
/// The photo in a circle, or the stand-in disc with the name's initial.
fn draw_photo(
    img: &mut RgbaImage,
    data: &CardData,
    (cx, cy, radius): (f32, f32, f32),
    (disc, letter): ([u8; 3], [u8; 3]),
) {
    match avatar_image(data, (radius * 2.0) as u32) {
        Some(photo) => {
            let x0 = (cx - radius) as i32;
            let y0 = (cy - radius) as i32;
            for py in 0..photo.height() {
                for px in 0..photo.width() {
                    let d = ((px as f32 + 0.5 - radius).powi(2)
                        + (py as f32 + 0.5 - radius).powi(2))
                    .sqrt();
                    let coverage = (radius - d + 0.5).clamp(0.0, 1.0);
                    let tx = x0 + px as i32;
                    let ty = y0 + py as i32;
                    if coverage > 0.0
                        && tx >= 0
                        && ty >= 0
                        && (tx as u32) < img.width()
                        && (ty as u32) < img.height()
                    {
                        let p = photo.get_pixel(px, py).0;
                        blend(
                            img.get_pixel_mut(tx as u32, ty as u32),
                            [p[0], p[1], p[2]],
                            coverage * p[3] as f32 / 255.0,
                        );
                    }
                }
            }
        }
        None => {
            circle(img, cx, cy, radius, disc, 1.0);
            let initial: String = data
                .name
                .chars()
                .next()
                .map(|c| c.to_string())
                .unwrap_or_default();
            let size = radius * 0.9;
            let w = text_width(size, true, &initial);
            draw_text(
                img,
                size,
                cx - w / 2.0,
                cy - size * 0.62,
                letter,
                1.0,
                true,
                &initial,
            );
        }
    }
}
/// The title's tick: a gold disc with a white check, drawn as shapes.
fn check_mark(img: &mut RgbaImage, cx: f32, cy: f32, r: f32, color: [u8; 3]) {
    circle(img, cx, cy, r, color, 1.0);
    // Two strokes of a tick, drawn as thick line segments.
    let stroke = |img: &mut RgbaImage, (x0, y0): (f32, f32), (x1, y1): (f32, f32)| {
        let steps = 40;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            circle(
                img,
                x0 + (x1 - x0) * t,
                y0 + (y1 - y0) * t,
                r * 0.13,
                [255, 255, 255],
                1.0,
            );
        }
    };
    stroke(img, (cx - r * 0.45, cy), (cx - r * 0.1, cy + r * 0.35));
    stroke(
        img,
        (cx - r * 0.1, cy + r * 0.35),
        (cx + r * 0.5, cy - r * 0.35),
    );
}
/// The tick's gold.
const TICK: [u8; 3] = [214, 170, 84];
fn handle(data: &CardData) -> String {
    match &data.username {
        Some(u) if !u.is_empty() => format!("@{u}"),
        _ => format!("@{}", data.id),
    }
}
/// A label in the card's language.
fn say<'a>(
    data: &CardData,
    traditional: &'a str,
    simplified: &'a str,
    english: &'a str,
) -> &'a str {
    lang::choose(&data.details.locale, traditional, simplified, english)
}
/// What the capsule reads (1.1): a 尊贵 member's title, or 尊贵 when they
/// have none; for everyone else their 普通 title (10-03), or 普通.
fn capsule_text(data: &CardData) -> String {
    match data.title.as_deref() {
        Some(title) if !title.is_empty() => title.to_owned(),
        Some(_) => say(data, "尊貴", "尊贵", "VIP").to_owned(),
        None if !data.details.regular_title.is_empty() => data.details.regular_title.clone(),
        None => say(data, "普通", "普通", "Regular").to_owned(),
    }
}
/// A missing value (09-28: anything unknown is drawn as 「-」).
fn or_dash(value: Option<&str>) -> &str {
    value.filter(|v| !v.is_empty()).unwrap_or("-")
}
/// How a number is grouped after its country code (09-28 晚: as the owner's
/// reference card writes a +888 number, four and four, `+888 1234 5678`;
/// the others as their countries usually do): the code, how many digits
/// follow it, and their groups. A code not listed is written in fours from
/// the `+`; a listed code followed by a length not listed, the rest in fours.
/// No code here may begin another (country codes never do).
pub const PHONE_PLANS: &[(&str, usize, &[usize])] = &[
    ("1", 10, &[3, 3, 4]),
    ("7", 10, &[3, 3, 2, 2]),
    ("44", 10, &[4, 6]),
    ("60", 9, &[2, 3, 4]),
    ("60", 10, &[2, 4, 4]),
    ("61", 9, &[3, 3, 3]),
    ("62", 10, &[3, 3, 4]),
    ("62", 11, &[3, 4, 4]),
    ("63", 10, &[3, 3, 4]),
    ("65", 8, &[4, 4]),
    ("66", 9, &[2, 3, 4]),
    ("81", 10, &[2, 4, 4]),
    ("82", 10, &[2, 4, 4]),
    ("84", 9, &[3, 3, 3]),
    ("86", 11, &[3, 4, 4]),
    ("91", 10, &[5, 5]),
    ("852", 8, &[4, 4]),
    ("853", 8, &[4, 4]),
    ("855", 8, &[2, 3, 3]),
    ("855", 9, &[2, 3, 4]),
    ("856", 10, &[2, 4, 4]),
    ("886", 9, &[3, 3, 3]),
    ("888", 8, &[4, 4]),
    ("971", 9, &[2, 3, 4]),
];
/// A phone number as a card prints it: the country code, a space, and the
/// rest in its country's usual groups (`+86 138 0013 8000`, see
/// [`PHONE_PLANS`]). Only the digits count, so the lookup service's own
/// spacing makes no difference; with no digits the text is kept as it is.
pub fn format_phone(phone: &str) -> String {
    let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return phone.trim().to_owned();
    }
    let fours = |text: &str| -> Vec<String> {
        text.chars()
            .collect::<Vec<_>>()
            .chunks(4)
            .map(|chunk| chunk.iter().collect())
            .collect()
    };
    let Some(code) = PHONE_PLANS
        .iter()
        .map(|(code, _, _)| *code)
        .find(|code| digits.starts_with(code))
    else {
        return format!("+{}", fours(&digits).join(" "));
    };
    let rest = &digits[code.len()..];
    let groups = match PHONE_PLANS
        .iter()
        .find(|(listed, length, _)| *listed == code && *length == rest.len())
    {
        Some((_, _, sizes)) => {
            let mut start = 0;
            sizes
                .iter()
                .map(|size| {
                    start += size;
                    rest[start - size..start].to_owned()
                })
                .collect()
        }
        None => fours(rest),
    };
    std::iter::once(format!("+{code}"))
        .chain(groups)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where black-gold's and glass's built-in backgrounds come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    /// Original pictures generated with Codex (09-28, 步驟 4b: the user
    /// allowed Codex for pictures that day).
    Artwork,
    /// Drawn by this file ([`drawn_background`]; 步驟 4n, after 核表〇's
    /// 「背景用程式畫」), kept so going back is this one choice.
    Drawn,
}
/// Today's built-in backgrounds for black-gold and glass. The cards' reuse
/// key follows it (src/bot/cards.rs `CARD_DRAWING`), so switching needs
/// nothing else.
pub const BACKDROP: Backdrop = Backdrop::Artwork;
/// Built-in artwork, original pictures generated with Codex (see
/// Docs/design/名片素材規格.md and assets/licenses/cardart.md). Black-gold's
/// and glass's (09-28: a planet's gold-lit horizon, frosted glass) are used
/// while [`BACKDROP`] is [`Backdrop::Artwork`]; they are JPEG, a sixth of the
/// PNG in the program, as the cards themselves go out as JPEG.
fn builtin_background(style: Style) -> Option<&'static [u8]> {
    let bytes: &'static [u8] = match style {
        Style::BlackGold => include_bytes!("../../assets/cardart/blackgold-horizon-background.jpg"),
        Style::Glass => include_bytes!("../../assets/cardart/glass-horizon-background.jpg"),
        Style::Terminal => include_bytes!("../../assets/cardart/terminal-background.png"),
        // The file keeps its name from when this was black-gold.
        Style::GoldRing => include_bytes!("../../assets/cardart/blackgold-background.png"),
        // The blur layout's background is the member's photo; without one
        // it draws its own stand-in (`dusk`).
        Style::Blur => return None,
    };
    Some(bytes)
}
/// Stars at fixed places (the same picture every time), outside `clear`.
fn stars(img: &mut RgbaImage, count: usize, color: [u8; 3], clear: impl Fn(f32, f32) -> bool) {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let mut seed: u32 = 0x9e37_79b9;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32
    };
    for index in 0..count {
        let (sx, sy) = (next() * w, next() * h);
        let brightness = next();
        if clear(sx, sy) {
            continue;
        }
        let big = index % 23 == 0;
        let size = if big { 1.8 } else { 0.6 + brightness * 0.7 };
        if big {
            circle(img, sx, sy, 7.0, color, 0.12);
        }
        circle(img, sx, sy, size, color, 0.35 + brightness * 0.5);
    }
}
/// Black-gold's drawn background (09-28, 步驟 4n), drawn here rather than copied
/// from the reference card: near-black space, a planet whose lit limb arcs
/// down the right side with a gold rim and halo, a faint outer ring, a few
/// stars, and a fine gold frame.
fn horizon((width, height): (u32, u32)) -> RgbaImage {
    let mut img = RgbaImage::new(width, height);
    let (w, h) = (width as f32, height as f32);
    let (px, py, radius) = (w * 0.26, h * 0.86, h * 1.08);
    // Where the light comes from (mostly above, a little to the right),
    // normalised: the limb is brightest at the top and fades towards the
    // footer, whose text it crosses.
    let (lx, ly) = (0.55f32, -0.835f32);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let across = fx / w;
        let mut color = [7.0 + 6.0 * across, 7.0 + 5.0 * across, 9.0 + 3.0 * across];
        let (dx, dy) = (fx - px, fy - py);
        let distance = (dx * dx + dy * dy).sqrt().max(1.0);
        let edge = distance - radius;
        let facing = ((dx * lx + dy * ly) / distance).max(0.0);
        if edge < 0.0 {
            // The night side: dark bronze, warming towards the lit limb.
            let depth = (-edge / 300.0).min(1.0);
            let lit = facing * facing * (1.0 - depth).powi(3);
            color[0] += 9.0 + 110.0 * lit;
            color[1] += 7.0 + 78.0 * lit;
            color[2] += 4.0 + 40.0 * lit;
        }
        let rim = (-(edge / 2.6).powi(2)).exp() * (0.2 + 0.8 * facing);
        let halo = if edge > 0.0 {
            (-edge / 60.0).exp() * 0.32 * facing
        } else {
            (edge / 24.0).exp() * 0.28 * facing
        };
        let outer = (-((edge - 44.0) / 1.1).powi(2)).exp() * 0.16 * facing;
        let glow = rim + halo + outer;
        for (channel, gold) in color.iter_mut().zip([255.0, 206.0, 142.0]) {
            *channel += gold * glow;
        }
        *pixel = Rgba([
            color[0].min(255.0) as u8,
            color[1].min(255.0) as u8,
            color[2].min(255.0) as u8,
            255,
        ]);
    }
    stars(&mut img, 70, [255, 232, 196], |sx, sy| {
        ((sx - px).powi(2) + (sy - py).powi(2)).sqrt() - radius < 12.0
    });
    // The frame: a fine gold line inset from the edge, the corners rounded.
    outline(
        &mut img,
        (16, 10, width as i32 - 32, height as i32 - 20),
        24,
        1.6,
        [206, 174, 122],
        0.6,
    );
    img
}
/// Glass's drawn background (09-28, 步驟 4n): a soft indigo-to-violet gradient with
/// a warm and a cool glow behind a frosted, translucent panel and its light
/// edge, drawn here.
fn frosted((width, height): (u32, u32)) -> RgbaImage {
    let mut img = RgbaImage::new(width, height);
    let (w, h) = (width as f32, height as f32);
    // (centre x, centre y, reach, colour, strength)
    let glows: [(f32, f32, f32, [f32; 3], f32); 3] = [
        (w * 0.1, h * 0.04, h * 0.42, [255.0, 196.0, 128.0], 0.34),
        (w * 0.93, h * 0.96, h * 0.55, [178.0, 128.0, 255.0], 0.42),
        (w * 0.64, h * 0.18, h * 0.5, [110.0, 150.0, 255.0], 0.2),
    ];
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let t = ((fx / w) * 0.6 + (fy / h) * 0.4).clamp(0.0, 1.0);
        let mut color = [30.0 + 40.0 * t, 36.0 + 10.0 * t, 84.0 + 36.0 * t];
        for (gx, gy, reach, tint, strength) in glows {
            let d = ((fx - gx).powi(2) + (fy - gy).powi(2)).sqrt() / reach;
            let a = strength * (-d * d * 2.2).exp();
            for (channel, value) in color.iter_mut().zip(tint) {
                *channel += (value - *channel) * a;
            }
        }
        *pixel = Rgba([
            color[0].min(255.0) as u8,
            color[1].min(255.0) as u8,
            color[2].min(255.0) as u8,
            255,
        ]);
    }
    stars(&mut img, 40, [236, 240, 255], |sx, sy| {
        sx > 16.0 && sx < w - 16.0 && sy > 10.0 && sy < h - 10.0
    });
    // The frosted panel: a lighter, translucent layer brightening towards its
    // top edge, with a thin light border.
    let (x, y, pw, ph) = (16, 10, width as i32 - 32, height as i32 - 20);
    for py in y..y + ph {
        let lift = 0.06 * (1.0 - (py - y) as f32 / (ph as f32 * 0.6)).max(0.0);
        for px in x..x + pw {
            let coverage = rr_coverage(px, py, x, y, pw, ph, 24);
            if coverage > 0.0 {
                blend(
                    img.get_pixel_mut(px as u32, py as u32),
                    [236, 240, 255],
                    (0.08 + lift) * coverage,
                );
            }
        }
    }
    outline(&mut img, (x, y, pw, ph), 24, 1.6, [226, 232, 255], 0.45);
    img
}
/// Black-gold's or glass's background as this file draws it (the other
/// styles have none): used while [`BACKDROP`] is [`Backdrop::Drawn`].
pub fn drawn_background(style: Style) -> Option<RgbaImage> {
    match style {
        Style::BlackGold => Some(horizon(style.size())),
        Style::Glass => Some(frosted(style.size())),
        Style::Blur => Some(dusk(style.size())),
        Style::Terminal | Style::GoldRing => None,
    }
}
/// The blur layout's stand-in for a member without a photo (and no uploaded
/// background): a soft dusk, deep indigo at the top left warming to plum at
/// the bottom right, with one warm glow, so the panel and the light text
/// read as they do over a photo.
fn dusk((width, height): (u32, u32)) -> RgbaImage {
    let mut img = RgbaImage::new(width, height);
    let (w, h) = (width as f32, height as f32);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let t = ((fx / w) * 0.65 + (fy / h) * 0.35).clamp(0.0, 1.0);
        let mut color = [34.0 + 44.0 * t, 38.0 + 10.0 * t, 72.0 + 12.0 * t];
        let d = ((fx - w * 0.78).powi(2) + (fy - h * 0.22).powi(2)).sqrt() / (h * 0.6);
        let a = 0.3 * (-d * d * 2.0).exp();
        for (channel, value) in color.iter_mut().zip([196.0, 128.0, 92.0]) {
            *channel += (value - *channel) * a;
        }
        *pixel = Rgba([
            color[0].min(255.0) as u8,
            color[1].min(255.0) as u8,
            color[2].min(255.0) as u8,
            255,
        ]);
    }
    img
}
/// How much smaller the photo is made before it is blurred for the blur
/// layout's background: the blur then costs little, and scaling back up
/// smooths it further (a 4.5-pixel blur at an eighth is a 36-pixel one).
const BLUR_SHRINK: u32 = 8;
const BLUR_SIGMA: f32 = 4.5;
/// The blur layout's background from the member's photo (1.1 補六十四, the
/// owner's sample of 11-03): the square photo enlarged to cover the canvas
/// (centre crop), blurred, then darkened — by 0.42, as the sample's own
/// background is against its photo, and more over a bright photo, so the
/// white text stays readable. `None` without a photo.
fn blurred_backdrop(data: &CardData, (width, height): (u32, u32)) -> Option<RgbaImage> {
    let square = avatar_square(data)?;
    if square.width() == 0 || width == 0 || height == 0 {
        return None;
    }
    let small = (width.div_ceil(BLUR_SHRINK), height.div_ceil(BLUR_SHRINK));
    let blurred = imageops::blur(&fit_image(square, small), BLUR_SIGMA);
    let mut img = imageops::resize(&blurred, width, height, imageops::FilterType::Gaussian);
    let lum = img
        .pixels()
        .map(|p| 0.299 * p.0[0] as f32 + 0.587 * p.0[1] as f32 + 0.114 * p.0[2] as f32)
        .sum::<f32>()
        / (width * height) as f32;
    let shade = (0.42 + ((lum - 140.0) / 115.0).max(0.0) * 0.2).min(0.62);
    for pixel in img.pixels_mut() {
        blend(pixel, [0, 0, 0], shade);
    }
    Some(img)
}
/// Decode artwork and fit it to a canvas of `size` (see [`fit_image`]).
fn fit_canvas(bytes: &[u8], size: (u32, u32)) -> Option<RgbaImage> {
    Some(fit_image(
        image::load_from_memory(bytes).ok()?.into_rgba8(),
        size,
    ))
}
/// Fit decoded artwork to a canvas of `(width, height)` (cover, centre crop).
fn fit_image(decoded: RgbaImage, (width, height): (u32, u32)) -> RgbaImage {
    let (w, h) = (decoded.width() as f32, decoded.height() as f32);
    let scale = (width as f32 / w).max(height as f32 / h);
    let scaled = imageops::resize(
        &decoded,
        (w * scale).round().max(width as f32) as u32,
        (h * scale).round().max(height as f32) as u32,
        imageops::FilterType::Triangle,
    );
    let x = (scaled.width() - width) / 2;
    let y = (scaled.height() - height) / 2;
    imageops::crop_imm(&scaled, x, y, width, height).to_image()
}
/// A built-in background fitted to (or drawn on) the canvas once per process;
/// each card starts from a copy.
fn builtin_canvas(style: Style) -> Option<RgbaImage> {
    static CANVAS: [OnceLock<Option<RgbaImage>>; 5] = [const { OnceLock::new() }; 5];
    let index = match style {
        Style::BlackGold => 0,
        Style::Glass => 1,
        Style::Terminal => 2,
        Style::GoldRing => 3,
        Style::Blur => 4,
    };
    let artwork = || builtin_background(style).and_then(|bytes| fit_canvas(bytes, style.size()));
    CANVAS[index]
        .get_or_init(|| {
            if style == Style::Blur {
                return drawn_background(style);
            }
            match BACKDROP {
                Backdrop::Drawn => drawn_background(style).or_else(artwork),
                Backdrop::Artwork => artwork(),
            }
        })
        .clone()
}
/// Uploaded artwork fitted to a canvas, remembered by content and size: a style
/// has at most a background and an overlay, so a few entries cover every group.
fn fitted(bytes: &[u8], size: (u32, u32)) -> Option<RgbaImage> {
    use std::hash::{Hash, Hasher};
    type Entries = Vec<((u64, usize, (u32, u32)), Arc<Option<RgbaImage>>)>;
    static CACHE: OnceLock<Mutex<Entries>> = OnceLock::new();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    let key = (hasher.finish(), bytes.len(), size);
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some((_, image)) = cache
        .lock()
        .ok()
        .and_then(|entries| entries.iter().find(|(k, _)| *k == key).cloned())
    {
        return (*image).clone();
    }
    let image = Arc::new(fit_canvas(bytes, size));
    if let Ok(mut entries) = cache.lock() {
        if entries.len() >= 12 {
            entries.remove(0);
        }
        entries.push((key, image.clone()));
    }
    (*image).clone()
}
fn composite(img: &mut RgbaImage, layer: &RgbaImage) {
    for (x, y, p) in layer.enumerate_pixels() {
        if p.0[3] > 0 {
            blend(
                img.get_pixel_mut(x, y),
                [p.0[0], p.0[1], p.0[2]],
                p.0[3] as f32 / 255.0,
            );
        }
    }
}
/// The longest side an uploaded artwork may have: far past any canvas, and
/// it bounds what a small file can make the decoder allocate (09-28 review:
/// a 2MB PNG can unpack into hundreds of megabytes).
pub const MAX_ART_SIDE: u32 = 8000;
/// Decode an uploaded artwork once: at least the canvas size, at most
/// [`MAX_ART_SIDE`] a side, the latter checked before any pixel is decoded.
fn decode_art(bytes: &[u8]) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .context("圖片無法解析，請用 PNG 或 JPEG。")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_ART_SIDE);
    limits.max_image_height = Some(MAX_ART_SIDE);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|error| match error {
        image::ImageError::Limits(_) => anyhow::anyhow!("圖片太大：長寬最多 8000 像素。"),
        _ => anyhow::anyhow!("圖片無法解析，請用 PNG 或 JPEG。"),
    })?;
    anyhow::ensure!(
        decoded.width() >= WIDTH && decoded.height() >= HEIGHT,
        "圖片至少要 1040×540。"
    );
    Ok(decoded)
}
/// Validate an uploaded artwork file: decodable, from the canvas size up to
/// [`MAX_ART_SIDE`] a side.
pub fn validate_art(bytes: &[u8]) -> Result<()> {
    decode_art(bytes).map(|_| ())
}
/// An uploaded background as a group stores it (09-28): checked like any
/// artwork, cut to `style`'s canvas (cover, centre crop) and encoded as JPEG,
/// from one decoding.
pub fn normalize_background(style: Style, bytes: &[u8]) -> Result<Vec<u8>> {
    let fitted = fit_image(decode_art(bytes)?.into_rgba8(), style.size());
    let rgb = image::DynamicImage::ImageRgba8(fitted).to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, BACKGROUND_JPEG_QUALITY)
        .encode_image(&rgb)
        .context("background encoding failed")?;
    Ok(out)
}
/// 內建底圖庫 (10-19): backgrounds a group picks for a layout from the menu
/// instead of uploading its own (the owner asked for more pictures for the
/// VIP card; the user: a pick-your-own gallery first, one picture per member
/// later). Original artwork made with Codex for this project, see
/// assets/licenses/cardart.md; all for black-gold so far, the VIP layout by
/// default. A pick is stored for the group exactly like an upload, so cards,
/// the fingerprint and 導入配置 need nothing new.
pub struct Preset {
    pub key: &'static str,
    pub style: Style,
    /// 繁體, 简体, English.
    pub names: [&'static str; 3],
    pub bytes: &'static [u8],
}
pub const PRESETS: &[Preset] = &[
    Preset {
        key: "obsidian-marble",
        style: Style::BlackGold,
        names: ["黑曜石大理石", "黑曜石大理石", "Obsidian marble"],
        bytes: include_bytes!("../../assets/cardart/gallery/vip-obsidian-marble.jpg"),
    },
    Preset {
        key: "gold-geometry",
        style: Style::BlackGold,
        names: ["金色幾何", "金色几何", "Gold geometry"],
        bytes: include_bytes!("../../assets/cardart/gallery/vip-gold-geometry.jpg"),
    },
    Preset {
        key: "violet-nebula",
        style: Style::BlackGold,
        names: ["紫金星雲", "紫金星云", "Violet nebula"],
        bytes: include_bytes!("../../assets/cardart/gallery/vip-violet-nebula.jpg"),
    },
    Preset {
        key: "carbon-gold",
        style: Style::BlackGold,
        names: ["碳纖維金光", "碳纤维金光", "Carbon & gold"],
        bytes: include_bytes!("../../assets/cardart/gallery/vip-carbon-gold.jpg"),
    },
    Preset {
        key: "emerald-gold",
        style: Style::BlackGold,
        names: ["墨綠絲絨", "墨绿丝绒", "Emerald velvet"],
        bytes: include_bytes!("../../assets/cardart/gallery/vip-emerald-gold.jpg"),
    },
    Preset {
        key: "crimson-gold",
        style: Style::BlackGold,
        names: ["酒紅絲綢", "酒红丝绸", "Crimson silk"],
        bytes: include_bytes!("../../assets/cardart/gallery/vip-crimson-gold.jpg"),
    },
];
/// The gallery's entries for a layout, in menu order.
pub fn presets(style: Style) -> Vec<&'static Preset> {
    PRESETS.iter().filter(|p| p.style == style).collect()
}
/// The built-in default background's bytes, for the gallery's first tile
/// (and the web page's preview of it). The blur layout has no picture: its
/// stand-in (`dusk`, for a member without a photo) is encoded once.
pub fn default_background(style: Style) -> &'static [u8] {
    match builtin_background(style) {
        Some(bytes) => bytes,
        None => {
            static DUSK: OnceLock<Vec<u8>> = OnceLock::new();
            DUSK.get_or_init(|| {
                let img = drawn_background(Style::Blur).unwrap_or_else(|| RgbaImage::new(1, 1));
                let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
                let mut out = Vec::new();
                let _ = image::codecs::jpeg::JpegEncoder::new_with_quality(
                    &mut out,
                    BACKGROUND_JPEG_QUALITY,
                )
                .encode_image(&rgb);
                out
            })
        }
    }
}
/// The gallery as one picture: every choice for the layout as a numbered
/// thumbnail with its label, two to a row (`current` gets a gold frame), so
/// the menu's numbers can be matched against what they look like.
pub fn gallery_sheet(
    style: Style,
    tiles: &[(String, &[u8])],
    current: Option<usize>,
) -> Result<Vec<u8>> {
    const COLUMNS: u32 = 2;
    const MARGIN: u32 = 24;
    const GAP: u32 = 24;
    const LABEL: u32 = 60;
    const THUMB_W: u32 = 600;
    const GOLD: [u8; 3] = [214, 170, 84];
    let (w, h) = style.size();
    let thumb_h = (THUMB_W as f32 * h as f32 / w as f32).round() as u32;
    let rows = (tiles.len() as u32).div_ceil(COLUMNS).max(1);
    let width = MARGIN * 2 + THUMB_W * COLUMNS + GAP * (COLUMNS - 1);
    let height = MARGIN * 2 + rows * (thumb_h + LABEL) + GAP * (rows - 1);
    let mut img = RgbaImage::from_pixel(width, height, Rgba([18, 18, 20, 255]));
    for (i, (label, bytes)) in tiles.iter().enumerate() {
        let (col, row) = (i as u32 % COLUMNS, i as u32 / COLUMNS);
        let x = MARGIN + col * (THUMB_W + GAP);
        let y = MARGIN + row * (thumb_h + LABEL + GAP);
        let thumb = fit_image(decode_art(bytes)?.into_rgba8(), (THUMB_W, thumb_h));
        imageops::replace(&mut img, &thumb, x as i64, y as i64);
        let picked = current == Some(i);
        outline(
            &mut img,
            (
                x as i32 - 3,
                y as i32 - 3,
                THUMB_W as i32 + 6,
                thumb_h as i32 + 6,
            ),
            10,
            3.0,
            if picked { GOLD } else { [70, 70, 74] },
            1.0,
        );
        let number = (i + 1).to_string();
        let (cx, cy) = (x as f32 + 34.0, y as f32 + 34.0);
        circle(&mut img, cx, cy, 24.0, GOLD, 0.96);
        let half = text_width(28.0, true, &number) / 2.0;
        draw_text(
            &mut img,
            28.0,
            cx - half,
            centred(28.0, cy),
            [24, 18, 8],
            1.0,
            true,
            &number,
        );
        let text = fit(label, 26.0, true, THUMB_W as f32 - 8.0);
        draw_text(
            &mut img,
            26.0,
            x as f32 + 4.0,
            y as f32 + thumb_h as f32 + 14.0,
            if picked { GOLD } else { [236, 232, 220] },
            1.0,
            true,
            &text,
        );
    }
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&rgb)
        .context("gallery sheet encoding failed")?;
    Ok(out)
}
/// Information layer only, drawn over the artwork; layouts follow the owner's
/// reference cards without copying them.
fn render_info(img: &mut RgbaImage, style: Style, data: &CardData) {
    match style {
        Style::BlackGold | Style::Glass => reference(img, style, data),
        Style::Blur => blur_layout(img, data),
        Style::Terminal => {
            let green: [u8; 3] = [124, 252, 152];
            let dim: [u8; 3] = [150, 165, 158];
            let muted: [u8; 3] = [200, 210, 220];
            let mut y = 108.0;
            let step = if data.phone.is_some() { 42.0 } else { 46.0 };
            let prompt = |img: &mut RgbaImage, y: f32, key: &str| -> f32 {
                draw_text(img, 28.0, 80.0, y, dim, 1.0, false, "$ ");
                let w = draw_text(img, 28.0, 112.0, y, green, 1.0, false, key);
                112.0 + w + 16.0
            };
            // Everything inside the artwork's window (09-29: the photo
            // hung over its right edge and a long name ran under the
            // photo): lines beside the photo stop short of it.
            let (cx, cy, r) = TERMINAL_AVATAR;
            let room = |x: f32, y: f32| -> f32 {
                let right = if y < cy + r {
                    cx - r - 18.0
                } else {
                    TERMINAL_WINDOW.2 - 24.0
                };
                (right - x).max(0.0)
            };
            let x = prompt(img, y, "whoami");
            draw_text_fill(
                img,
                30.0,
                x,
                y - 1.0,
                Fill::Vertical([228, 255, 236], [124, 252, 152]),
                true,
                &fit(&data.name, 30.0, true, room(x, y)),
            );
            y += step;
            let x = prompt(img, y, "handle");
            draw_text(
                img,
                28.0,
                x,
                y,
                muted,
                1.0,
                false,
                &fit(&handle(data), 28.0, false, room(x, y)),
            );
            y += step;
            let x = prompt(img, y, "id");
            draw_text(img, 28.0, x, y, muted, 1.0, false, &data.id.to_string());
            y += step;
            if let Some(phone) = data.phone.as_deref().map(format_phone) {
                let x = prompt(img, y, "phone");
                draw_text(
                    img,
                    28.0,
                    x,
                    y,
                    muted,
                    1.0,
                    false,
                    &fit(&phone, 28.0, false, room(x, y)),
                );
                y += step;
            }
            // The capsule's rule (1.1): the title or 尊贵, verified, or 普通.
            let x = prompt(img, y, "level");
            let (level, accent) = match &data.title {
                Some(_) => (
                    format!("{}  [verified]", capsule_text(data)),
                    [255, 209, 102],
                ),
                None => (capsule_text(data), [124, 140, 255]),
            };
            draw_text(
                img,
                28.0,
                x,
                y,
                accent,
                1.0,
                true,
                &fit(&level, 28.0, true, room(x, y)),
            );
            y += step;
            let x = prompt(img, y, "joined");
            draw_text(
                img,
                28.0,
                x,
                y,
                muted,
                1.0,
                false,
                or_dash(data.joined.as_deref()),
            );
            y += step;
            let x = prompt(img, y, "issuer");
            draw_text(
                img,
                28.0,
                x,
                y,
                dim,
                1.0,
                false,
                &fit(&data.label, 28.0, false, room(x, y)),
            );
            draw_avatar(img, data, TERMINAL_AVATAR, ([60, 70, 84], 4.0), PLACEHOLDER);
        }
        Style::GoldRing => {
            // The photo sits in the artwork's gold ring on the right (its
            // dotted inner ring stays visible around it); the text stands on
            // the dark marble to the left, clear of the ring's fine lines.
            let gold: [u8; 3] = [229, 193, 88];
            let gold_dim: [u8; 3] = [160, 138, 84];
            let gold_pale: [u8; 3] = [200, 178, 120];
            draw_avatar(
                img,
                data,
                (809.0, 313.0, 110.0),
                (gold, 4.0),
                ([28, 24, 16], gold),
            );
            let x0 = 96.0;
            let right = 610.0;
            // The name has the first line to itself, as large as it fits
            // (72px, stepping down before it is cut short; 09-26: the owner
            // wanted it bigger).
            let room = right - x0;
            let size = [72.0, 64.0, 56.0, 48.0]
                .into_iter()
                .find(|size| text_width(*size, true, &data.name) <= room)
                .unwrap_or(48.0);
            let name = fit(&data.name, size, true, room);
            draw_text_fill(
                img,
                size,
                x0,
                150.0 + (72.0 - size) * 0.6,
                Fill::Vertical([255, 241, 196], [204, 156, 58]),
                true,
                &name,
            );
            // Second line: the capsule (gold outline on a dark fill; the
            // title with its tick, or 普通), then the @handle.
            let capsule = fit(&capsule_text(data), 24.0, true, 300.0);
            let pill_w = text_width(24.0, true, &capsule) + 36.0;
            rounded_rect(img, x0 as i32, 250, pill_w as i32, 38, 8, gold, 0.9);
            rounded_rect(
                img,
                x0 as i32 + 2,
                252,
                pill_w as i32 - 4,
                34,
                6,
                [22, 18, 10],
                1.0,
            );
            draw_text(img, 24.0, x0 + 18.0, 254.0, gold, 1.0, true, &capsule);
            let mut x = x0 + pill_w + 18.0;
            if data.title.is_some() {
                check_mark(img, x + 14.0, 269.0, 14.0, gold);
                x += 46.0;
            }
            draw_text(
                img,
                26.0,
                x,
                253.0,
                gold_pale,
                1.0,
                false,
                &fit(&handle(data), 26.0, false, (right - x).max(0.0)),
            );
            rounded_rect(img, x0 as i32, 313, (right - x0) as i32, 1, 0, gold, 0.45);
            // 进群时间: the day only, as the old date was (the time would
            // run into the ID).
            let joined = data
                .joined
                .as_deref()
                .map(|joined| joined.split(' ').next().unwrap_or(joined));
            draw_text(
                img,
                22.0,
                x0,
                342.0,
                gold_dim,
                1.0,
                false,
                say(data, "進群時間", "进群时间", "Joined"),
            );
            draw_text(img, 34.0, x0, 368.0, gold, 1.0, true, or_dash(joined));
            rounded_rect(img, 300, 340, 1, 62, 0, gold, 0.35);
            draw_text(img, 22.0, 330.0, 342.0, gold_dim, 1.0, false, "ID");
            draw_text(
                img,
                34.0,
                330.0,
                368.0,
                gold,
                1.0,
                true,
                &data.id.to_string(),
            );
            // Footer right-aligned under the separator's end: the marble's
            // gold veins run through the lower left.
            let mut footer = 436.0;
            if let Some(phone) = data.phone.as_deref().map(format_phone) {
                draw_text(
                    img,
                    22.0,
                    330.0,
                    416.0,
                    gold_dim,
                    1.0,
                    false,
                    say(data, "手機", "手机", "Phone"),
                );
                let size = [30.0, 26.0]
                    .into_iter()
                    .find(|size| text_width(*size, true, &phone) <= right - 330.0)
                    .unwrap_or(26.0);
                draw_text(
                    img,
                    size,
                    330.0,
                    442.0,
                    gold,
                    1.0,
                    true,
                    &fit(&phone, size, true, right - 330.0),
                );
                footer = 494.0;
            }
            let label = fit(&data.label, 20.0, false, 360.0);
            let w = text_width(20.0, false, &label);
            draw_text(img, 20.0, right - w, footer, gold_pale, 1.0, false, &label);
        }
    }
}
/// The reference layout's colours: black-gold's, or glass's.
struct Palette {
    /// Name, values and the header.
    text: [u8; 3],
    /// The @handle and the group's name.
    soft: [u8; 3],
    /// The Premium line.
    faint: [u8; 3],
    /// Labels.
    grey: [u8; 3],
    /// The header bar, the counts and the join time.
    accent: [u8; 3],
    /// Dividers and the group tag's box.
    line: [u8; 3],
    /// The group tag's box and the capsule inside.
    fill: ([u8; 3], f32),
    /// The capsule's edge and the photo's ring.
    edge: [u8; 3],
    /// Icons.
    icon: [u8; 3],
    /// The photo's glow.
    glow: [u8; 3],
    /// What keeps the layout's mark readable over a bright corner.
    shade: Shade,
}
/// How the layout's mark is kept readable where the artwork is brightest
/// (black-gold's rim light, glass's glow; an uploaded picture's too).
#[derive(Clone, Copy)]
enum Shade {
    /// A soft patch of the fill colour under it: how strong, and how far it
    /// fades. On black-gold's near-black it does not show.
    Patch(f32, f32),
    /// A shadow hugging the letters: how strong, and how far it blurs. On
    /// the light glass a patch would show as a darker box.
    Letters(f32, f32),
}
fn palette(style: Style) -> Palette {
    match style {
        Style::Glass => Palette {
            text: [250, 251, 255],
            soft: [214, 220, 242],
            faint: [190, 197, 226],
            grey: [168, 176, 210],
            accent: [192, 210, 255],
            line: [222, 230, 255],
            fill: ([44, 48, 104], 0.55),
            edge: [214, 222, 255],
            icon: [226, 232, 255],
            glow: [170, 190, 255],
            shade: Shade::Letters(0.9, 2.0),
        },
        _ => Palette {
            text: [246, 243, 238],
            soft: [206, 202, 196],
            faint: [176, 172, 166],
            grey: [146, 143, 138],
            accent: [238, 202, 146],
            line: [196, 170, 128],
            fill: ([20, 17, 13], 0.9),
            edge: [226, 192, 138],
            icon: [236, 214, 176],
            glow: [255, 214, 150],
            shade: Shade::Patch(0.78, 28.0),
        },
    }
}
/// Two people, the front one larger: the capsule's and the footer's icon,
/// drawn as shapes (no emoji font), centred on (cx, cy), `size` wide.
fn people_icon(img: &mut RgbaImage, cx: f32, cy: f32, size: f32, color: [u8; 3]) {
    let s = size / 34.0;
    let person = |img: &mut RgbaImage, x: f32, scale: f32, alpha: f32| {
        circle(img, x, cy - 6.0 * s * scale, 5.6 * s * scale, color, alpha);
        let (w, h) = (20.0 * s * scale, 10.0 * s * scale);
        rounded_rect(
            img,
            (x - w / 2.0) as i32,
            (cy + 1.0 * s * scale) as i32,
            w as i32,
            h as i32,
            (5.0 * s * scale) as i32,
            color,
            alpha,
        );
    };
    person(img, cx + 7.0 * s, 0.9, 0.75);
    person(img, cx - 5.0 * s, 1.0, 1.0);
}
/// A clock face: a ring and two hands.
fn clock_icon(img: &mut RgbaImage, cx: f32, cy: f32, radius: f32, color: [u8; 3]) {
    ring(img, (cx, cy, radius), 1.8, color, 0.95);
    let steps = 12;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        circle(img, cx, cy - radius * 0.55 * t, 0.9, color, 1.0);
        circle(img, cx + radius * 0.45 * t, cy, 0.9, color, 1.0);
    }
}
/// Two overlapping squares (the group tag).
fn tag_icon(img: &mut RgbaImage, x: i32, y: i32, color: [u8; 3]) {
    outline(img, (x + 6, y, 18, 18), 3, 1.8, color, 0.9);
    outline(img, (x, y + 6, 18, 18), 3, 1.8, color, 0.9);
}
/// Three rising bars (the 30-day count).
fn bars_icon(img: &mut RgbaImage, x: f32, bottom: i32, color: [u8; 3]) {
    for (i, height) in [13, 24, 35].into_iter().enumerate() {
        rounded_rect(
            img,
            (x + i as f32 * 12.0) as i32,
            bottom - height,
            7,
            height,
            1,
            color,
            0.95,
        );
    }
}
/// The capsule's right edge and place on the name's line.
const CAPSULE_RIGHT: f32 = 1180.0;
const CAPSULE_TOP: i32 = 163;
const CAPSULE_HEIGHT: i32 = 66;
/// The widest a capsule's text may be before it is made smaller, then cut.
const CAPSULE_TEXT: f32 = 240.0;
/// The capsule's text as drawn (made smaller before it is cut short) and its
/// size, and the capsule's width.
fn capsule(data: &CardData) -> (String, f32, f32) {
    let text = capsule_text(data);
    let size = [26.0, 24.0, 22.0, 20.0, 18.0]
        .into_iter()
        .find(|size| text_width(*size, true, &text) <= CAPSULE_TEXT)
        .unwrap_or(18.0);
    let text = fit(&text, size, true, CAPSULE_TEXT);
    let tick = if data.title.is_some() { 44.0 } else { 0.0 };
    let width = (86.0 + text_width(size, true, &text) + tick + 32.0).max(200.0);
    (text, size, width)
}
/// How far the capsule's content moves right to sit in the middle of a
/// capsule widened to its least width.
fn capsule_inset(data: &CardData, (text, size, width): &(String, f32, f32)) -> f32 {
    let tick = if data.title.is_some() { 44.0 } else { 0.0 };
    ((width - (86.0 + text_width(*size, true, text) + tick + 32.0)) / 2.0).max(0.0)
}
/// Where the capsule starts: the name and the lines under it stop short of it.
pub fn capsule_left(data: &CardData) -> f32 {
    CAPSULE_RIGHT - capsule(data).2
}
/// The info row's two fine rules, x: ID｜phone｜language in three columns
/// of about a third of x 104–1180 each (09-28 晚); the first lines up with
/// the rule between the 30-day count and the join time.
pub const INFO_RULES: [f32; 2] = [460.0, 820.0];
/// The sizes a value in the info row may take: made smaller before it is
/// cut short, so it never reaches the next column.
const INFO_SIZES: [f32; 4] = [28.0, 26.0, 24.0, 22.0];
/// One column of the info row after its rule at `left`: the small spaced
/// label, then the value, kept 20 pixels short of `right`.
fn info_value(
    img: &mut RgbaImage,
    p: &Palette,
    (left, right): (f32, f32),
    label: &str,
    value: &str,
) {
    let x = left + 28.0;
    let x = x + draw_spaced(img, (17.0, 1.4), x, centred(17.0, 334.0), p.grey, label) + 22.0;
    let room = right - 20.0 - x;
    let size = INFO_SIZES
        .into_iter()
        .find(|size| text_width(*size, false, value) <= room)
        .unwrap_or(INFO_SIZES[INFO_SIZES.len() - 1]);
    draw_text(
        img,
        size,
        x,
        centred(size, 333.0),
        p.text,
        1.0,
        false,
        &fit(value, size, false, room),
    );
}
/// The owner's reference card (09-28), 1280×650, black-gold or glass: header
/// and the layout's mark, the photo, the name with the capsule at right, the
/// handle and Premium, ID, phone and language, the group tag, 30-day messages
/// and the join time, then the group's name and the last post.
fn reference(img: &mut RgbaImage, style: Style, data: &CardData) {
    let p = palette(style);
    let d = &data.details;
    // Header.
    rounded_rect(img, 81, 89, 3, 20, 1, p.accent, 0.95);
    draw_text(
        img,
        24.0,
        104.0,
        centred(24.0, 99.0),
        p.text,
        1.0,
        true,
        say(data, "群名片", "群名片", "Profile card"),
    );
    let mark = style.mark();
    let width = spaced_width(16.0, 2.6, mark);
    // The built-in artwork is brightest near this corner (black-gold's rim
    // light, glass's glow), and so may an uploaded one be: a soft shade keeps
    // the mark readable.
    let (x, y) = (1146.0 - width, centred(16.0, 100.0));
    let ink = match p.shade {
        Shade::Patch(strength, feather) => {
            let area = (x - 6.0, 91.0, 1152.0, 109.0);
            scrim(img, area, feather, p.fill.0, strength);
            p.faint
        }
        // Lighter letters: the shadow carries the contrast.
        Shade::Letters(strength, sigma) => {
            spaced_shadow(img, (16.0, 2.6), x, y, mark, sigma, p.fill.0, strength);
            p.soft
        }
    };
    draw_spaced(img, (16.0, 2.6), x, y, ink, mark);
    // The photo in a fine ring with a glow.
    let (cx, cy, radius) = (182.0, 210.0, 74.0);
    glow_ring(img, (cx, cy, radius + 3.0), 9.0, p.glow, 0.45);
    draw_avatar(
        img,
        data,
        (cx, cy, radius),
        (p.edge, 3.0),
        (p.fill.0, p.accent),
    );
    // The capsule, its right edge fixed: the title with the gold tick, or 普通.
    let shape = capsule(data);
    let inset = capsule_inset(data, &shape);
    let (text, size, capsule_w) = shape;
    let left = CAPSULE_RIGHT - capsule_w;
    let middle = (CAPSULE_TOP + CAPSULE_HEIGHT / 2) as f32;
    rounded_rect(
        img,
        left as i32,
        CAPSULE_TOP,
        capsule_w as i32,
        CAPSULE_HEIGHT,
        CAPSULE_HEIGHT / 2,
        p.edge,
        0.95,
    );
    rounded_rect(
        img,
        left as i32 + 2,
        CAPSULE_TOP + 2,
        capsule_w as i32 - 4,
        CAPSULE_HEIGHT - 4,
        CAPSULE_HEIGHT / 2 - 2,
        p.fill.0,
        0.94,
    );
    let start = left + inset;
    people_icon(img, start + 52.0, middle + 1.0, 36.0, p.icon);
    let drawn = draw_text(
        img,
        size,
        start + 86.0,
        centred(size, middle),
        p.text,
        1.0,
        true,
        &text,
    );
    if data.title.is_some() {
        check_mark(img, start + 86.0 + drawn + 24.0, middle, 12.0, TICK);
    }
    // Name, handle and Premium, all short of the capsule.
    let room = left - 28.0;
    let name = fit(&data.name, 52.0, true, room - 302.0);
    draw_text(
        img,
        52.0,
        302.0,
        centred(52.0, 182.0),
        p.text,
        1.0,
        true,
        &name,
    );
    if let Some(username) = data.username.as_ref().filter(|u| !u.is_empty()) {
        draw_text(
            img,
            28.0,
            304.0,
            centred(28.0, 233.0),
            p.soft,
            1.0,
            false,
            &fit(&format!("@{username}"), 28.0, false, room - 304.0),
        );
    }
    // Under the handle only Premium is left (09-28 晚: the number moved to
    // the row below); without it nothing is drawn there.
    if d.premium {
        draw_text(
            img,
            20.0,
            304.0,
            centred(20.0, 272.0),
            p.faint,
            1.0,
            false,
            &fit(
                say(data, "TG會員", "TG会员", "Premium"),
                20.0,
                false,
                room - 304.0,
            ),
        );
    }
    rounded_rect(img, 104, 300, 1076, 1, 0, p.line, 0.3);
    // ID, phone and language (09-28 晚: 「ID｜电话｜LANGUAGE」), between fine
    // rules.
    draw_text(
        img,
        17.0,
        105.0,
        centred(17.0, 334.0),
        p.grey,
        1.0,
        false,
        "ID",
    );
    draw_text(
        img,
        28.0,
        180.0,
        centred(28.0, 333.0),
        p.text,
        1.0,
        false,
        &fit(
            &data.id.to_string(),
            28.0,
            false,
            INFO_RULES[0] - 20.0 - 180.0,
        ),
    );
    let phone = data.phone.as_deref().map(format_phone);
    for (left, right, label, value) in [
        (
            INFO_RULES[0],
            INFO_RULES[1],
            say(data, "電話", "电话", "PHONE"),
            or_dash(phone.as_deref()),
        ),
        (
            INFO_RULES[1],
            1180.0,
            "LANGUAGE",
            or_dash(d.language.as_deref()),
        ),
    ] {
        rounded_rect(img, left as i32, 318, 1, 30, 0, p.line, 0.35);
        info_value(img, &p, (left, right), label, value);
    }
    // The group tag: the member's tag or custom title in the group.
    rounded_rect(img, 104, 362, 936, 55, 12, p.line, 0.42);
    rounded_rect(img, 105, 363, 934, 53, 11, p.fill.0, p.fill.1);
    tag_icon(img, 126, 377, p.soft);
    let label = say(data, "群內標記", "群内标记", "Group tag");
    draw_text(
        img,
        22.0,
        165.0,
        centred(22.0, 390.0),
        p.grey,
        1.0,
        false,
        label,
    );
    let tag_x = 165.0 + text_width(22.0, false, label).max(100.0) + 22.0;
    draw_text(
        img,
        24.0,
        tag_x,
        centred(24.0, 389.0),
        p.text,
        1.0,
        false,
        &fit(or_dash(d.tag.as_deref()), 24.0, false, 990.0 - tag_x),
    );
    draw_text(
        img,
        28.0,
        1004.0,
        centred(28.0, 388.0),
        p.grey,
        1.0,
        false,
        "›",
    );
    // Messages over 30 days, with a small bar chart.
    let count = d.messages.to_string();
    let count_width = draw_text(
        img,
        70.0,
        103.0,
        centred(70.0, 460.0),
        p.accent,
        1.0,
        true,
        &count,
    );
    let label_width = draw_text(
        img,
        20.0,
        106.0,
        centred(20.0, 503.0),
        p.grey,
        1.0,
        false,
        say(data, "近30天訊息", "近30天消息", "Messages, 30 days"),
    );
    // Right of the count, clear of the label under it.
    bars_icon(
        img,
        (103.0 + count_width + 42.0)
            .max(106.0 + label_width + 30.0)
            .min(420.0),
        498,
        p.accent,
    );
    rounded_rect(img, 460, 437, 1, 70, 0, p.line, 0.3);
    // When the member joined.
    draw_text(
        img,
        44.0,
        545.0,
        centred(44.0, 466.0),
        p.accent,
        1.0,
        true,
        or_dash(data.joined.as_deref()),
    );
    clock_icon(img, 563.0, 502.0, 8.5, p.soft);
    draw_text(
        img,
        20.0,
        588.0,
        centred(20.0, 503.0),
        p.grey,
        1.0,
        false,
        say(data, "進群時間", "进群时间", "Joined"),
    );
    rounded_rect(img, 104, 526, 1076, 1, 0, p.line, 0.26);
    // Footer: the group's name, and the last post at right.
    let last = format!(
        "{}  {}",
        say(data, "最後發言", "最后发言", "Last post"),
        or_dash(d.last_post.as_deref())
    );
    let last_x = 1156.0 - text_width(19.0, false, &last);
    draw_text(
        img,
        19.0,
        last_x,
        centred(19.0, 558.0),
        p.grey,
        1.0,
        false,
        &last,
    );
    clock_icon(img, last_x - 40.0, 557.0, 8.5, p.icon);
    people_icon(img, 119.0, 559.0, 30.0, p.icon);
    let group_label = say(data, "群暱稱", "群昵称", "Group");
    let label_width = draw_text(
        img,
        19.0,
        148.0,
        centred(19.0, 558.0),
        p.grey,
        1.0,
        false,
        group_label,
    );
    let group_x = 148.0 + label_width + 12.0;
    draw_text(
        img,
        19.0,
        group_x,
        centred(19.0, 558.0),
        p.soft,
        1.0,
        false,
        &fit(
            or_dash(Some(&d.group)),
            19.0,
            false,
            (last_x - 64.0 - group_x).max(0.0),
        ),
    );
}
/// 頭像虛化's panel (1.1 補六十四; the owner's sample card measured 11-03):
/// inset 47 on every side of the 1040×560 canvas, corners of 28.
const BLUR_PANEL: (i32, i32, i32, i32) = (47, 47, 946, 466);
/// The panel's inner edges: the header and the footer run from the left
/// one, the text column from [`BLUR_TEXT`], both to the right one.
const BLUR_LEFT: f32 = 80.0;
const BLUR_RIGHT: f32 = 955.0;
/// Where the text column starts, right of the photo.
const BLUR_TEXT: f32 = 330.0;
/// The photo's centre and radius.
const BLUR_AVATAR: (f32, f32, f32) = (191.0, 280.0, 92.0);
/// The info row's cells (ID｜电话｜LANGUAGE): where each starts and ends,
/// the phone's the widest (a +86 number grouped is the longest value); a
/// fine rule stands 32 before the second and the third.
const BLUR_INFO: [(f32, f32); 3] = [(330.0, 480.0), (530.0, 760.0), (810.0, 955.0)];
/// The sample's gold: the header's bar, the counts, the capsule.
const AMBER: [u8; 3] = [230, 166, 86];
const WHITE: [u8; 3] = [255, 255, 255];
/// Icons and the layout's mark: a soft light grey (icons are drawn opaque).
const BLUR_ICON: [u8; 3] = [214, 216, 222];
/// The capsule's icon and text: cream.
const CREAM: [u8; 3] = [255, 232, 202];
/// What the reference layout shows, in the owner's sample card's dress
/// (11-03, 1.1 補六十四; the user: 「格式還是按照我們原有的格式」 — so the
/// sample's own 靓, bio and totals are not drawn): over the blurred photo a
/// translucent panel holding the header (群名片 and the layout's mark), the
/// photo in a soft ring, the name with the capsule, the handle and Premium,
/// the info row (ID｜电话｜LANGUAGE), the group tag, the 30-day count and
/// the join time, then the footer (群昵称, 最后发言).
fn blur_layout(img: &mut RgbaImage, data: &CardData) {
    let d = &data.details;
    let (px, py, pw, ph) = BLUR_PANEL;
    rounded_rect(img, px, py, pw, ph, 28, WHITE, 0.14);
    outline(img, (px, py, pw, ph), 28, 1.5, WHITE, 0.26);
    // Header: the short bar and 群名片 at the panel's top left, the layout's
    // mark at its top right.
    rounded_rect(img, BLUR_LEFT as i32, 72, 3, 20, 1, AMBER, 0.95);
    draw_text(
        img,
        22.0,
        BLUR_LEFT + 16.0,
        centred(22.0, 82.0),
        WHITE,
        1.0,
        true,
        say(data, "群名片", "群名片", "Profile card"),
    );
    let mark = Style::Blur.mark();
    let mark_w = spaced_width(14.0, 2.4, mark);
    draw_spaced(
        img,
        (14.0, 2.4),
        960.0 - mark_w,
        centred(14.0, 82.0),
        BLUR_ICON,
        mark,
    );
    // The photo, in a soft light ring three pixels wide.
    let (cx, cy, radius) = BLUR_AVATAR;
    circle(img, cx, cy, radius + 3.0, WHITE, 0.32);
    draw_photo(img, data, (cx, cy, radius), ([58, 62, 96], [236, 238, 248]));
    // The name, then the capsule 22 to its right (the people icon, the
    // title — 尊贵 or 普通 — and the gold tick): a long name is made
    // smaller, then cut, so the capsule stays inside the panel.
    let capsule = fit(&capsule_text(data), 21.0, true, 240.0);
    let tick = if data.title.is_some() { 30.0 } else { 0.0 };
    let text_x = 14.0 + 26.0 + 10.0;
    let capsule_w = text_x + text_width(21.0, true, &capsule) + tick + 15.0;
    let room = BLUR_RIGHT - 22.0 - capsule_w - BLUR_TEXT;
    let size = [48.0, 42.0, 38.0, 34.0]
        .into_iter()
        .find(|size| text_width(*size, true, &data.name) <= room)
        .unwrap_or(34.0);
    let name = fit(&data.name, size, true, room);
    let name_w = draw_text(
        img,
        size,
        BLUR_TEXT,
        centred(size, 156.0),
        WHITE,
        1.0,
        true,
        &name,
    );
    let left = (BLUR_TEXT + name_w + 22.0).round() as i32;
    let (top, height) = (138, 36);
    let middle = top as f32 + height as f32 / 2.0;
    rounded_rect(
        img,
        left,
        top,
        capsule_w.round() as i32,
        height,
        height / 2,
        [222, 160, 80],
        0.36,
    );
    outline(
        img,
        (left, top, capsule_w.round() as i32, height),
        height / 2,
        1.5,
        [228, 170, 108],
        0.75,
    );
    people_icon(img, left as f32 + 14.0 + 13.0, middle + 1.0, 24.0, CREAM);
    let drawn = draw_text(
        img,
        21.0,
        left as f32 + text_x,
        centred(21.0, middle),
        CREAM,
        1.0,
        true,
        &capsule,
    );
    if data.title.is_some() {
        check_mark(img, left as f32 + text_x + drawn + 16.0, middle, 9.0, TICK);
    }
    // The handle, and Premium under it (the reference's two lines).
    if let Some(username) = data.username.as_ref().filter(|u| !u.is_empty()) {
        draw_text(
            img,
            26.0,
            BLUR_TEXT,
            centred(26.0, 200.0),
            WHITE,
            0.78,
            false,
            &fit(&format!("@{username}"), 26.0, false, BLUR_RIGHT - BLUR_TEXT),
        );
    }
    if d.premium {
        draw_text(
            img,
            18.0,
            BLUR_TEXT,
            centred(18.0, 234.0),
            WHITE,
            0.62,
            false,
            say(data, "TG會員", "TG会员", "Premium"),
        );
    }
    rounded_rect(
        img,
        BLUR_TEXT as i32,
        252,
        (BLUR_RIGHT - BLUR_TEXT) as i32,
        1,
        0,
        WHITE,
        0.16,
    );
    // The info row: ID｜电话｜LANGUAGE, the small label over the value (as
    // the sample stacks its figures), which is made smaller, then cut,
    // before it reaches the next rule.
    let phone = data.phone.as_deref().map(format_phone);
    let cells = [
        ("ID", data.id.to_string()),
        (
            say(data, "電話", "电话", "PHONE"),
            or_dash(phone.as_deref()).to_owned(),
        ),
        ("LANGUAGE", or_dash(d.language.as_deref()).to_owned()),
    ];
    for (i, ((x, right), (label, value))) in BLUR_INFO.iter().zip(cells.iter()).enumerate() {
        if i > 0 {
            rounded_rect(img, (x - 32.0) as i32, 264, 1, 50, 0, WHITE, 0.2);
        }
        draw_text(
            img,
            15.0,
            *x,
            centred(15.0, 273.0),
            WHITE,
            0.62,
            false,
            label,
        );
        let room = right - 16.0 - x;
        let size = [24.0, 22.0, 20.0, 18.0]
            .into_iter()
            .find(|size| text_width(*size, false, value) <= room)
            .unwrap_or(18.0);
        draw_text(
            img,
            size,
            *x,
            centred(size, 300.0),
            WHITE,
            0.95,
            false,
            &fit(value, size, false, room),
        );
    }
    // The group tag: the member's tag or custom title in the group, in a
    // faint box with the tag icon and the reference's 「›」.
    rounded_rect(img, BLUR_TEXT as i32, 326, 625, 38, 10, WHITE, 0.1);
    outline(img, (BLUR_TEXT as i32, 326, 625, 38), 10, 1.0, WHITE, 0.18);
    tag_icon(img, 346, 333, BLUR_ICON);
    let label = say(data, "群內標記", "群内标记", "Group tag");
    let label_w = draw_text(
        img,
        18.0,
        380.0,
        centred(18.0, 345.0),
        WHITE,
        0.62,
        false,
        label,
    );
    let tag_x = 380.0 + label_w.max(80.0) + 16.0;
    draw_text(
        img,
        20.0,
        tag_x,
        centred(20.0, 345.0),
        WHITE,
        0.92,
        false,
        &fit(or_dash(d.tag.as_deref()), 20.0, false, 925.0 - tag_x),
    );
    draw_text(
        img,
        24.0,
        930.0,
        centred(24.0, 344.0),
        WHITE,
        0.5,
        false,
        "›",
    );
    // Messages over 30 days with the bars, a rule, then the join time with
    // the clock.
    let count = d.messages.to_string();
    let count_w = draw_text(
        img,
        44.0,
        BLUR_TEXT,
        centred(44.0, 398.0),
        AMBER,
        1.0,
        true,
        &count,
    );
    let label_w = draw_text(
        img,
        16.0,
        BLUR_TEXT + 2.0,
        centred(16.0, 434.0),
        WHITE,
        0.62,
        false,
        say(data, "近30天訊息", "近30天消息", "Messages, 30 days"),
    );
    bars_icon(
        img,
        (BLUR_TEXT + count_w + 18.0)
            .max(BLUR_TEXT + 2.0 + label_w + 20.0)
            .min(500.0),
        416,
        AMBER,
    );
    rounded_rect(img, 540, 378, 1, 70, 0, WHITE, 0.2);
    draw_text(
        img,
        30.0,
        570.0,
        centred(30.0, 398.0),
        AMBER,
        1.0,
        true,
        or_dash(data.joined.as_deref()),
    );
    clock_icon(img, 580.0, 434.0, 7.5, BLUR_ICON);
    draw_text(
        img,
        16.0,
        598.0,
        centred(16.0, 434.0),
        WHITE,
        0.62,
        false,
        say(data, "進群時間", "进群时间", "Joined"),
    );
    rounded_rect(img, BLUR_LEFT as i32, 462, 880, 1, 0, WHITE, 0.16);
    // Footer as the reference layout's: 群昵称 and the group's name at left,
    // 最后发言 and the time at right, with the same icons; no label.
    let last = format!(
        "{}  {}",
        say(data, "最後發言", "最后发言", "Last post"),
        or_dash(d.last_post.as_deref())
    );
    let last_x = 960.0 - text_width(19.0, false, &last);
    draw_text(
        img,
        19.0,
        last_x,
        centred(19.0, 488.0),
        WHITE,
        0.66,
        false,
        &last,
    );
    clock_icon(img, last_x - 40.0, 487.0, 8.5, BLUR_ICON);
    people_icon(img, 95.0, 489.0, 30.0, BLUR_ICON);
    let group_label = say(data, "群暱稱", "群昵称", "Group");
    let label_width = draw_text(
        img,
        19.0,
        124.0,
        centred(19.0, 488.0),
        WHITE,
        0.62,
        false,
        group_label,
    );
    let group_x = 124.0 + label_width + 12.0;
    draw_text(
        img,
        19.0,
        group_x,
        centred(19.0, 488.0),
        WHITE,
        0.8,
        false,
        &fit(
            or_dash(Some(&d.group)),
            19.0,
            false,
            (last_x - 64.0 - group_x).max(0.0),
        ),
    );
}
/// Draw the card: uploaded (or built-in) background, the information layer,
/// then the optional overlay on top.
fn draw(style: Style, data: &CardData, art: &Art) -> RgbaImage {
    let size = style.size();
    // The blur layout's background is the member's photo when they have
    // one; the uploaded or built-in background is for members without.
    let mut img = (style == Style::Blur)
        .then(|| blurred_backdrop(data, size))
        .flatten()
        .or_else(|| {
            art.background
                .as_deref()
                .and_then(|bytes| fitted(bytes, size))
        })
        .or_else(|| builtin_canvas(style))
        .unwrap_or_else(|| RgbaImage::new(size.0, size.1));
    render_info(&mut img, style, data);
    if let Some(overlay) = art.overlay.as_deref().and_then(|bytes| fitted(bytes, size)) {
        composite(&mut img, &overlay);
    }
    img
}
/// Load the fonts and fit or draw the built-in backgrounds once at start-up,
/// so the first card after a restart does not pay for them.
pub fn warm_up() {
    for style in Style::ALL {
        let _ = builtin_canvas(style);
    }
    let _ = (font(false), font(true));
}
/// The card as PNG bytes (previews, samples and tests).
pub fn render(style: Style, data: &CardData, art: &Art) -> Result<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    draw(style, data, art)
        .write_to(&mut out, image::ImageFormat::Png)
        .context("card encoding failed")?;
    Ok(out.into_inner())
}
/// The card as JPEG bytes: what is sent to chats (see [`JPEG_QUALITY`]).
pub fn render_jpeg(style: Style, data: &CardData, art: &Art) -> Result<Vec<u8>> {
    let rgb = image::DynamicImage::ImageRgba8(draw(style, data, art)).to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&rgb)
        .context("card encoding failed")?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(title: Option<&str>, locale: &str) -> CardData {
        CardData {
            name: "Target".into(),
            username: None,
            id: 42,
            title: title.map(str::to_owned),
            joined: None,
            label: String::new(),
            avatar: None,
            phone: None,
            details: Details {
                locale: locale.into(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn the_capsule_reads_the_title_vip_or_regular() {
        // 1.1: a VIP's own title, 尊贵 without one, 普通 off the list.
        assert_eq!(capsule_text(&data(Some("店长"), "zh-CN")), "店长");
        assert_eq!(capsule_text(&data(Some(""), "zh-CN")), "尊贵");
        assert_eq!(capsule_text(&data(Some(""), "zh-TW")), "尊貴");
        assert_eq!(capsule_text(&data(Some(""), "en")), "VIP");
        assert_eq!(capsule_text(&data(None, "zh-CN")), "普通");
        assert_eq!(capsule_text(&data(None, "en")), "Regular");
        // 10-03: a regular member's own title, in place of 普通.
        let mut titled = data(None, "zh-CN");
        titled.details.regular_title = "学徒".into();
        assert_eq!(capsule_text(&titled), "学徒");
    }
}
