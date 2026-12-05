use super::*;
use crate::view::Filter;
use model::*;
use std::io::Cursor;
#[test]
fn old_prices_missing_offers_and_duplicates_survive_refresh() {
    let d1 = "2026-12-01T10:00:00Z";
    let d2 = "2026-12-02T10:00:00Z";
    let flat = |id: i64, p| Flat {
        id,
        price: p,
        area: 25.,
        rooms: 1,
        block_slug: "a101_3".into(),
        block_name: "Дом".into(),
        status: "free".into(),
        ..Flat::default()
    };
    let (first, _) = model::merge(Project::default(), vec![flat(8, 100), flat(9, 110)], d1);
    let (second, changes) = model::merge(first, vec![flat(8, 80), flat(8, 80), flat(10, 110)], d2);
    assert_eq!(second.flats.len(), 3);
    assert_eq!(changes.added.len(), 1);
    assert_eq!(changes.dropped.len(), 1);
    let f = &second.flats[0];
    assert_eq!(f.created, d1);
    assert_eq!(
        f.price_history.iter().map(|p| p.price).collect::<Vec<_>>(),
        [100, 80]
    );
    assert!(!second.flats[2].listed(time(d2)));
    assert!(f.listed(time(d2)));
}
const HEAD: &str = r#"<realty-feed xmlns="http://webmaster.yandex.ru/schemas/feed/realty/2010-06"><generation-date>2026-12-01T05:10:00Z</generation-date>"#;
const OFFER: &str = r#"<offer internal-id="35"><type>продажа</type><property-type>жилая</property-type><category>квартира</category><building-name> ЖК
 Дом </building-name><url>https://a101.ru/kvartiry/35</url><area><value>26.7</value></area><price><value>10000000</value><currency>RUR</currency></price><rooms>1</rooms><yandex-building-id>7</yandex-building-id><renovation> черновая   отделка </renovation><building-ready-year>2027</building-ready-year><building-ready-quarter>third</building-ready-quarter></offer>"#;
#[test]
fn a101_full_generation_is_required_before_publishing() {
    let parse = |s: &str| a101::parse(Cursor::new(s), "");
    let xml = format!("{HEAD}{OFFER}</realty-feed>");
    let s = parse(&xml).unwrap().unwrap();
    let f = s.offers["35"].flat().unwrap();
    assert_eq!(f.finish(), "черновая");
    assert_eq!(f.block_name, "ЖК Дом");
    assert_eq!(f.settlement_date, "2027-09-01");
    assert_eq!(f.rooms, 1);
    for bad in [
        format!("{HEAD}{OFFER}"),
        format!("{HEAD}{OFFER}{OFFER}</realty-feed>"),
        xml.replace("a101.ru", "invalid.example"),
        xml.replace("RUR", "USD"),
    ] {
        assert!(parse(&bad).is_err())
    }
    assert!(a101::parse(Cursor::new(HEAD), "2026-12-01T05:10:00Z")
        .unwrap()
        .is_none());
}
#[test]
fn telegram_splits_decoded_text_and_hyperlinks_without_dropping_rows() {
    let text = (0..135)
        .map(|i| format!(r#"<a href="https://example.test/{}">Ж&amp;🟢</a>"#, i))
        .collect::<Vec<_>>()
        .join("\n");
    let chunks = telegram::split(&text);
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].matches("<a ").count(), 100);
    assert_eq!(chunks.join("\n"), text);
    let s = format!("<b>{}</b>", "я".repeat(4097));
    let split = telegram::split(&s);
    assert_eq!(
        split,
        [format!("<b>{}</b>", "я".repeat(4096)), "<b>я</b>".into()]
    );
}
#[test]
fn stored_catalog_menu_sort_and_subscription_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let k = "a101_7";
    let dt = stamp(chrono::Utc::now());
    let (p, _) = model::merge(
        Project::default(),
        (1..=4)
            .map(|id| Flat {
                id,
                price: id * 100,
                rooms: if id < 3 { 1 } else { 2 },
                finish_label: "черновая отделка".into(),
                area: 22.,
                block_slug: k.into(),
                block_name: "Дом".into(),
                ..Default::default()
            })
            .collect(),
        &dt,
    );
    let c = Catalog {
        generated_at: dt.clone(),
        imported_at: dt,
        projects: [(k.into(), Arc::new(p))].into_iter().collect(),
    };
    store::write(&tmp.path().join("a101_catalog_prod.json"), &c).unwrap();
    let s = Store::open(tmp.path().into(), "prod".into()).unwrap();
    let f = Filter {
        rooms: "1".into(),
        finish: view::key("черновая"),
    };
    for cmd in ["dump", "dumpavg"] {
        let r = telegram::command(&s, 123, cmd, k, "", f.clone()).unwrap();
        assert!(r.text.starts_with("2 flats in Дом"));
        assert_eq!(r.text.lines().count(), 3);
        let (_, m) = r.menu.unwrap();
        for i in [1, 2] {
            let d = m["inline_keyboard"][0][i]["callback_data"]
                .as_str()
                .unwrap();
            assert!(d.ends_with(&format!("|1|{}", f.finish)));
            assert!(d.len() <= 64);
        }
    }
    assert!(s.subscribe(123, k, true).unwrap());
    assert!(!s.subscribe(123, k, true).unwrap());
    drop(s);
    let s = Store::open(tmp.path().into(), "prod".into()).unwrap();
    assert!(s
        .subscriptions()
        .iter()
        .any(|a| a.chat_id == 123 && a.block_slug == k));
    assert!(s.subscribe(123, k, false).unwrap());
    let info = telegram::command(&s, 123, "info", "a101_7_1", "", Filter::default()).unwrap();
    assert!(info.text.contains("Price history"));
    assert!(info.menu.is_some());
    assert!(info.photo.starts_with(b"\x89PNG"));
}

#[test]
fn pik_optional_prices_can_be_null() {
    let f:Flat=serde_json::from_value(serde_json::json!({"id":976679,"price":13800000,"oldPrice":null,"settlementDate":null,"blockSlug":"volp"})).unwrap();
    assert_eq!(f.old_price, 0);
    assert_eq!(f.price, 13800000);
    assert_eq!(f.block_slug, "volp");
}

#[test]
fn archived_samolet_source_is_not_loaded_or_listed() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("samolet_catalog_prod.json"),
        b"obsolete snapshot",
    )
    .unwrap();
    let store = Store::open(tmp.path().into(), "prod".into()).unwrap();
    assert!(!view::list(&store, 0, "list").contains("Самолёт"));
    assert!(!view::list(&store, 0, "dump").contains("Самолёт"));
}

#[test]
fn dump_without_a_project_opens_picker_with_legacy_empty_slug() {
    let dir = tempfile::tempdir().unwrap();
    store::write(
        &dir.path().join("blocks.json"),
        &serde_json::json!([{"id":0,"slug":"","name":"legacy empty slug"}]),
    )
    .unwrap();
    let data = Store::open(dir.path().into(), "prod".into()).unwrap();
    for cmd in ["dump", "dumpavg", "dumpinfo"] {
        let r = telegram::command(&data, 0, cmd, "", "", Filter::default()).unwrap();
        assert!(r.text.starts_with("ПИК\n"));
        assert!(!r.text.contains("legacy empty slug"));
        assert!(!r.text.contains("Самолёт"));
    }
}
