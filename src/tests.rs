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
    let check_picker = |subscribed: bool| {
        let reply = view::picker(&s, 123, usize::MAX).unwrap();
        let (_, keyboard) = reply.menu.unwrap();
        assert_eq!(keyboard["inline_keyboard"][1][0]["callback_data"], "alerts");
        let button = &keyboard["inline_keyboard"][2][0];
        assert_eq!(
            button["text"],
            if subscribed {
                "✅ Дом"
            } else {
                "▫️ Дом"
            }
        );
        assert_eq!(button["callback_data"], format!("project|{}", view::key(k)));
        let reply = telegram::command(&s, 123, "project", k, "", Filter::default()).unwrap();
        assert!(reply.text.is_empty());
        let (hint, keyboard) = reply.menu.unwrap();
        assert_eq!(hint, format!("<b>Дом</b>\nПодписка {}", if subscribed { "включена" } else { "выключена" }));
        assert_eq!(keyboard["inline_keyboard"][0][0]["callback_data"], "list");
        assert!(keyboard["inline_keyboard"][2][0]["callback_data"]
            .as_str()
            .unwrap()
            .starts_with("dump|"));
    };
    check_picker(false);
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
        let export = &m["inline_keyboard"][1][2];
        assert_eq!(export["text"], "Скачать Excel");
        let action = if cmd == "dumpavg" { "xlsxavg" } else { "xlsx" };
        assert_eq!(
            export["callback_data"],
            format!("{action}|{}|1|{}", view::key(k), f.finish)
        );
        let file = telegram::command(&s, 123, action, k, "", f.clone())
            .unwrap()
            .document
            .unwrap();
        assert_eq!(file.caption, "Дом\nКвартир в выгрузке — 2");
        assert!(file.name.ends_with(".xlsx"));
        assert!(std::fs::read(file.file.path())
            .unwrap()
            .starts_with(b"PK\x03\x04"));
    }
    let empty = Filter {
        rooms: "5".into(),
        ..Default::default()
    };
    let doc = telegram::command(&s, 123, "xlsx", k, "", empty)
        .unwrap()
        .document
        .unwrap();
    assert_eq!(doc.caption, "Дом\nКвартир в выгрузке — 0");
    assert!(s.subscribe(123, k, true).unwrap());
    check_picker(true);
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
    assert!(!view::list(&store, 0, "list").unwrap().contains("Самолёт"));
    assert!(!view::list(&store, 0, "dump").unwrap().contains("Самолёт"));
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

#[test]
fn sqlite_import_refresh_rollback_backup_and_archived_flats() -> Result<()> {
    use crate::inventory::Inventory;
    let tmp = tempfile::tempdir()?;
    let k = "volp";
    let t1 = "2026-10-01T10:00:00Z";
    let t2 = "2026-10-02T10:00:00Z";
    let flat = |id, price| Flat {
        id,
        price,
        area: 25.,
        block_slug: k.into(),
        block_name: "Дом".into(),
        status: "free".into(),
        ..Flat::default()
    };
    let (old, _) = model::merge(Project::default(), vec![flat(1, 100), flat(2, 110)], t1);
    store::write(&tmp.path().join("volp_0.json"), &old)?;
    let st = Store::open(tmp.path().into(), "prod".into())?;
    let db = &st.inventory;
    assert_eq!(db.counts()?, (2, 2));
    let refresh = |tx: &rusqlite::Transaction| {
        Inventory::refresh(
            tx,
            k,
            "pik",
            vec![flat(1, 80), flat(1, 80), flat(3, 120)],
            t2,
            1,
            None,
        )
    };
    let fail: Result<()> = db.write(|tx| {
        refresh(tx)?;
        bail!("abort")
    });
    assert!(fail.is_err());
    assert_eq!(db.counts()?, (2, 2));
    let (_, changes) = db.write(refresh)?;
    assert_eq!(changes.dropped.len(), 1);
    assert_eq!(changes.added.len(), 1);
    db.write(refresh)?;
    assert_eq!(db.counts()?, (3, 4));
    let mut ids: Vec<_> = db.listed(k, time(t2))?.into_iter().map(|f| f.id).collect();
    ids.sort();
    assert_eq!(ids, [1, 3]);
    let (archived, _, _) = db.detail(k, 2, time(t2))?.unwrap();
    assert_eq!(archived.updated, t1);
    let (current, _, _) = db.detail(k, 1, time(t2))?.unwrap();
    assert_eq!(
        current
            .price_history
            .iter()
            .map(|p| p.price)
            .collect::<Vec<_>>(),
        [100, 80]
    );
    let backup = tempfile::tempdir()?;
    db.backup(&backup.path().join("flats_prod.sqlite3"))?;
    drop(st);
    fs::write(tmp.path().join("volp_0.json"), "legacy no longer used")?;
    for path in [tmp.path(), backup.path()] {
        let st = Store::open(path.into(), "prod".into())?;
        assert_eq!(st.inventory.counts()?, (3, 4));
    }
    Ok(())
}

/// Replays the same active offers over a disposable copy using both storage paths.
#[test]
#[ignore = "set PIK_BENCH_PROJECT to a legacy project JSON snapshot"]
fn storage_refresh_benchmark() -> Result<()> {
    use crate::inventory::Inventory;
    use std::time::Instant;
    let seed: Project = store::read(Path::new(&std::env::var("PIK_BENCH_PROJECT")?))?;
    let as_of = seed
        .flats
        .iter()
        .map(|f| time(&f.updated))
        .max()
        .context("empty project")?;
    let fresh: Vec<_> = seed
        .flats
        .iter()
        .filter(|f| f.listed(as_of))
        .cloned()
        .map(|mut f| {
            f.price_history.clear();
            f.created.clear();
            f.updated.clear();
            f
        })
        .collect();
    let tmp = tempfile::tempdir()?;
    let k = "benchmark";
    let p = tmp.path().join("benchmark_prod.json");
    store::write(&p, &seed)?;
    let st = Store::open(tmp.path().into(), "prod".into())?;
    let mut samples = [Vec::new(), Vec::new()];
    for i in 0..10 {
        let date = stamp(chrono::DateTime::from_timestamp(as_of + 60 * (i + 1), 0).unwrap());
        for mode in [i as usize % 2, 1 - i as usize % 2] {
            let input = fresh.clone();
            let start = Instant::now();
            if mode == 0 {
                let (next, _) = model::merge(store::read(&p)?, input, &date);
                store::write(&p, &next)?;
            } else {
                st.inventory.write(|tx| {
                    Inventory::refresh(tx, k, "pik", input, &date, seed.last_page, None)
                })?;
            }
            if i > 0 {
                samples[mode].push(start.elapsed().as_micros());
            }
        }
    }
    for (mode, values) in ["json", "sqlite"].into_iter().zip(&mut samples) {
        values.sort();
        println!(
            "{mode}: {} archived+current, {} incoming, median refresh {:.2} ms",
            seed.flats.len(),
            fresh.len(),
            values[values.len() / 2] as f64 / 1000.
        );
    }
    Ok(())
}

#[test]
fn settlement_quarter_uses_the_developers_calendar_date() {
    for (project, date, expected) in [
        ("moskvorechye", "2028-12-31T00:00:00+00:00", "28Q4"),
        ("moskvorechye", "2028-04-01T00:00:00+03:00", "28Q2"),
        ("moskvorechye", "2028-10-01", "28Q4"),
        ("moskvorechye", "", "срок н/у"),
        ("moskvorechye", "bad-date", "срок н/у"),
        ("a101_7", "unknown", "срок н/у"),
        ("a101_7", "", "сдан"),
    ] {
        let f = Flat {
            id: 1019667,
            block_slug: project.into(),
            settlement_date: date.into(),
            ..Flat::default()
        };
        let line = view::row(&f, "prod", 0);
        assert!(line.contains(expected), "{line}");
    }
}

#[test]
fn weekly_comparison_uses_the_same_points_as_full_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let now = chrono::Utc::now().timestamp();
    let boundary = now - 604800;
    let date = |t| stamp(chrono::DateTime::from_timestamp(t, 0).unwrap());
    let mut f = Flat {
        id: 7,
        area: 30.,
        price: 180,
        block_slug: "volp".into(),
        updated: date(now),
        ..Default::default()
    };
    for days in 1..=35 {
        f.price_history.push(Point {
            kopecks: 0,
            date: date(boundary - (36 - days) * 86400),
            price: 100 + days,
            status: "free".into(),
        });
    }
    f.price_history.push(Point {
        kopecks: 0,
        date: date(boundary),
        price: 152,
        status: "free".into(),
    });
    store::write(
        &dir.path().join("volp_prod.json"),
        &Project {
            flats: vec![f.clone()],
            ..Project::default()
        },
    )?;
    let st = Store::open(dir.path().into(), "prod".into())?;
    for (as_of, expected) in [(now, 135), (now + 1, 152)] {
        let listing = st.inventory.listed("volp", as_of)?.pop().unwrap();
        assert_eq!(listing.weekly_price, Some(expected));
        assert_eq!(
            view::row(&listing, "prod", as_of),
            view::row(&f, "prod", as_of)
        );
    }
    let (detail, _, _) = st.inventory.detail("volp", 7, now)?.unwrap();
    assert_eq!(
        serde_json::to_value(detail.price_history)?,
        serde_json::to_value(f.price_history)?
    );
    Ok(())
}

#[test]
fn developer_snapshots_keep_exact_history_and_only_publish_complete_updates() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let st = Store::open(dir.path().into(), "dev".into())?;
    let db = &st.inventory;
    let times = [
        "2026-12-01T10:00:00Z",
        "2026-12-01T10:01:00Z",
        "2026-12-01T10:02:00Z",
        "2026-12-01T10:03:00Z",
    ];
    for source in developers::DEVELOPERS {
        let k = source.project("test-project");
        let flat = |id, price, kopecks| Flat {
            id,
            price,
            kopecks,
            area: 50.,
            rooms: 1,
            status: "free".into(),
            source_id: format!("building-1-{id}а"),
            block_name: "Тест".into(),
            block_slug: k.clone(),
            ..Default::default()
        };
        let first = vec![flat(11, 15000000, 13), flat(12, 0, 0)];
        db.publish_developer(source, first.clone(), times[0], |_, _, _| {
            panic!("initial alert")
        })?;
        db.publish_developer(source, first, times[1], |_, _, c| {
            assert!(c.added.is_empty() && c.dropped.is_empty());
        })?;
        let second = vec![flat(11, 15000000, 14), flat(13, 17000000, 0)];
        db.publish_developer(source, second.clone(), times[2], |_, _, c| {
            assert_eq!(c.added.len(), 1)
        })?;
        assert!(db
            .publish_developer(source, second.clone(), times[1], |_, _, _| {})
            .is_err());
        if source != developers::Developer::Samolet {
            assert!(db.publish_developer(source, vec![], times[3], |_, _, _| {}).is_err());
        }
        let mut bad = second;
        bad[1].source_id = "another-offer".into();
        assert!(db
            .publish_developer(source, bad, times[3], |_, _, _| {})
            .is_err());
        assert_eq!(db.feed(source.code())?.1, times[2]);
        // A source outage does not age its last good snapshot out of /dump.
        let now = time(times[3]) + 86400;
        let mut ids: Vec<_> = db.listed(&k, now)?.iter().map(|f| f.id).collect();
        ids.sort();
        assert_eq!(ids, [11, 13]);
        db.publish_developer(
            source,
            vec![flat(11, 15000000, 13), flat(13, 0, 0)],
            times[3],
            |_, _, c| {
                assert!(c.dropped.is_empty());
            },
        )?;
        let (f, _, _) = db.detail(&k, 11, now)?.unwrap();
        assert_eq!(
            f.history().iter().map(|p| p.kopecks).collect::<Vec<_>>(),
            [13, 14, 13]
        );
        assert_eq!(f.history()[0].date, times[0]);
        assert_eq!(db.detail(&k, 12, now)?.unwrap().0.updated, times[1]);
        let hidden = telegram::command(&st, 1, "dump", &k, "", Filter::default())?.text;
        assert!(hidden.contains("цена по запросу"));
        if source == developers::Developer::Samolet {
            db.publish_developer(source, vec![], "2026-12-01T10:04:00Z", |_, _, _| {})?;
            assert!(db.listed(&k, now)?.is_empty());
            assert_eq!(db.detail(&k, 11, now)?.unwrap().0.history().len(), 3);
        }
    }
    Ok(())
}

#[test]
fn telegram_splits_long_listing_urls_before_the_entity_payload_overflows() {
    let line = format!(
        "<a href=\"https://donstroy.moscow/{}\">студия</a> <a href=\"https://t.me/{}\">info</a>",
        "p".repeat(90),
        "a".repeat(70)
    );
    let input = vec![line; 217].join("\n");
    let chunks = telegram::split(&input);
    assert_eq!(chunks.join("\n"), input);
    for chunk in chunks {
        let bytes: usize = chunk
            .split("<a ")
            .skip(1)
            .map(|s| 4 + s.find('>').unwrap() + 16)
            .sum();
        assert!(bytes <= 7000);
    }
}

#[test]
fn search_links_to_projects_across_developers_and_preserves_filters() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let st = Store::open(dir.path().into(), "dev".into())?;
    for (i, source) in developers::DEVELOPERS.into_iter().enumerate() {
        let k = source.project("test-name");
        let f = Flat {
            id: i as i64 + 1,
            rooms: 1,
            area: 40.,
            price: 10000000,
            block_name: "Тестовый Ёлочный-парк".into(),
            block_slug: k.clone(),
            finish_label: "без отделки".into(),
            ..Default::default()
        };
        st.inventory
            .publish_developer(source, vec![f], "2026-12-01T10:00:00Z", |_, _, _| {})?;
    }
    let (_, keyboard) = view::search(&st, 7, "ЖК елочн ПАРК", 0)?.menu.unwrap();
    let hits: Vec<_> = keyboard["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row[0]["callback_data"].as_str()?.strip_prefix("project|"))
        .collect();
    assert_eq!(hits.len(), developers::DEVELOPERS.len());
    let k = developers::Developer::Donstroy.project("test-name");
    st.subscribe(7, &k, true)?;
    let (_, keyboard) = telegram::command(&st, 7, "list", "парк Донстрой", "", Filter::default())?
        .menu
        .unwrap();
    assert_eq!(
        keyboard["inline_keyboard"][0][0]["callback_data"],
        format!("project|{}", view::key(&k))
    );
    assert!(keyboard["inline_keyboard"][0][0]["text"]
        .as_str()
        .unwrap()
        .starts_with("✅"));
    let empty = view::search(&st, 7, "<нет такого>", 0)?.menu.unwrap().0;
    assert!(empty.contains("Совпадений нет") && empty.contains("&lt;нет такого&gt;"));
    let r = telegram::command(
        &st,
        7,
        "dump",
        &k,
        "",
        Filter {
            rooms: "1".into(),
            finish: view::key("без отделки"),
        },
    )?;
    assert!(r.text.contains("б/отделки") && r.text.contains("срок н/у"));
    assert_eq!(
        r.menu.unwrap().1["inline_keyboard"][2][0]["text"],
        "✓ б/отделки"
    );
    assert_eq!(
        Flat {
            finish_label: "с отделкой".into(),
            ..Default::default()
        }
        .finish_display(),
        "отделка"
    );
    let (page, buttons) = view::search(&st, 7, "ПИК", 1)?.menu.unwrap();
    assert!(page.contains("Страница 2"));
    assert!(buttons["inline_keyboard"].to_string().contains("find|0"));
    Ok(())
}

#[test]
fn map_opens_inside_private_chats_and_links_from_groups() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path().into(), "dev".into())?;
    for (chat, field) in [(42, "web_app"), (-42, "url")] {
        for cmd in ["list", "map"] {
            let (_, keyboard) = telegram::command(&store, chat, cmd, "", "", Filter::default())?
                .menu
                .unwrap();
            let button = keyboard["inline_keyboard"][0]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["text"] == "📍 На карте")
                .unwrap();
            let url = if chat > 0 {
                &button[field]["url"]
            } else {
                &button[field]
            };
            assert_eq!(url, &view::map_url("dev"));
            assert!(button[if chat > 0 { "url" } else { "web_app" }].is_null());
        }
    }
    Ok(())
}
