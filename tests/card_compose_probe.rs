//! Ad-hoc composition probe: render a card over an external background when
//! CARD_PROBE_BG is set (ignored otherwise). Writes CARD_PROBE_OUT.
use gouer::content::card::{self, Art, CardData, Details, Style};

#[test]
fn compose_probe() {
    let (Ok(bg), Ok(out)) = (
        std::env::var("CARD_PROBE_BG"),
        std::env::var("CARD_PROBE_OUT"),
    ) else {
        return;
    };
    let style = Style::parse(&std::env::var("CARD_PROBE_STYLE").unwrap_or_default());
    let art = Art {
        background: Some(std::fs::read(bg).unwrap()),
        overlay: std::env::var("CARD_PROBE_FG")
            .ok()
            .map(|p| std::fs::read(p).unwrap()),
    };
    let data = CardData {
        name: "美國 兔子".into(),
        username: Some("rabbit_us".into()),
        id: 8479216015,
        title: Some("官方 boss".into()),
        joined: Some("2026.09.25 10:00".into()),
        label: "牛馬兔子".into(),
        avatar: None,
        phone: None,
        details: Details {
            locale: "zh-CN".into(),
            ..Details::default()
        },
    };
    std::fs::write(out, card::render(style, &data, &art).unwrap()).unwrap();
}
