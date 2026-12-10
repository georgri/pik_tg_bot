use crate::{
    a101,
    inventory::Inventory,
    model::*,
    store::{self, Store},
    telegram::Telegram,
    view::{self, Reply},
};
use anyhow::{ensure, Context, Result};
use chrono::Utc;
use reqwest::blocking::Client;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
const PIK: &str = "https://filter.dev-service.tech/api/v1/filter";
pub struct Updates {
    pub data: Arc<Store>,
    pub http: Client,
    pub tg: Telegram,
}
#[derive(Deserialize)]
struct Page<T> {
    data: PageData<T>,
}
#[derive(Deserialize)]
struct PageData<T> {
    items: Vec<T>,
    #[serde(default)]
    stats: Stats,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    #[serde(default)]
    last_page: usize,
    #[serde(default)]
    blocks: Vec<Option<i64>>,
    count_blocks: Option<i64>,
}
#[derive(Deserialize)]
struct PikBlock {
    id: i64,
    name: String,
    path: String,
}
struct Message {
    chat: i64,
    text: String,
    kind: Option<&'static str>,
}
impl Updates {
    fn chats(&self) -> BTreeSet<i64> {
        self.data
            .subscriptions()
            .into_iter()
            .map(|x| x.chat_id)
            .collect()
    }
    fn deliver(&self, items: Vec<Message>) {
        for m in items {
            if let Err(e) = self.tg.reply(
                m.chat,
                Reply {
                    text: m.text,
                    markup: m.kind.map(view::alert_markup),
                    ..Default::default()
                },
            ) {
                crate::maintenance::log(&format!("notification failed: {e}"))
            }
        }
    }
    fn notices(&self, k: &str, p: &Project, c: Changes) -> Vec<Message> {
        if c.added.is_empty() && c.dropped.is_empty() {
            return vec![];
        }
        let subscriptions = self.data.subscriptions();
        let subscribers: BTreeSet<_> = subscriptions
            .iter()
            .filter(|s| s.block_slug == k)
            .map(|s| s.chat_id)
            .collect();
        let mut out = vec![];
        if !c.added.is_empty() && !subscribers.is_empty() {
            let text = self.notice_text(k, p, c.added.clone(), None);
            out.extend(subscribers.iter().map(|&chat| Message {
                chat,
                text: text.clone(),
                kind: None,
            }));
        }
        let settings = self.data.alert_settings();
        let mut chats_by_settings = BTreeMap::<_, Vec<_>>::new();
        for chat in subscriptions
            .into_iter()
            .map(|s| s.chat_id)
            .collect::<BTreeSet<_>>()
        {
            let key = (
                settings.get(&chat).copied().unwrap_or_default(),
                subscribers.contains(&chat),
            );
            chats_by_settings.entry(key).or_default().push(chat);
        }
        for ((settings, subscribed), chats) in chats_by_settings {
            let send_regular = settings.drop_enabled && subscribed;
            if !send_regular && !settings.extreme_enabled {
                continue;
            }
            let mut dropped = vec![];
            let mut extreme = vec![];
            for &i in &c.dropped {
                let f = &p.flats[i];
                if !settings.includes_price(f) {
                    continue;
                }
                if settings.extreme_enabled
                    && dropped_by(f, settings.extreme_percent)
                    && f.deviation() <= -10.0
                {
                    extreme.push(i);
                } else if send_regular && dropped_by(f, settings.drop_percent) {
                    dropped.push(i);
                }
            }
            if settings.extreme_enabled {
                extreme.extend(c.added.iter().copied().filter(|&i| {
                    let f = &p.flats[i];
                    settings.includes_price(f)
                        && f.deviation() <= -f64::from(settings.extreme_percent)
                }));
            }
            for (indices, kind) in [(dropped, "drop"), (extreme, "extreme")] {
                if indices.is_empty() {
                    continue;
                }
                let text = self.notice_text(k, p, indices, Some(kind));
                out.extend(chats.iter().map(|&chat| Message {
                    chat,
                    text: text.clone(),
                    kind: Some(kind),
                }));
            }
        }
        out
    }
    fn notice_text(
        &self,
        k: &str,
        p: &Project,
        mut indices: Vec<usize>,
        kind: Option<&str>,
    ) -> String {
        let head = match kind {
            Some("extreme") => "extreme price drops in",
            Some(_) => "flats dropped prices in",
            None => "new flats in",
        };
        let change = |i: usize| {
            let f = &p.flats[i];
            if f.old_price > 0 {
                f.price as f64 / f.old_price as f64 - 1.
            } else {
                0.
            }
        };
        if kind.is_some() {
            indices.sort_by(|&a, &b| change(a).total_cmp(&change(b)));
        } else {
            indices.sort_by_key(|&i| p.flats[i].price);
        }
        let mut lines = vec![format!(
            "{}{} {head} {}{}",
            if kind == Some("extreme") { "!!! " } else { "" },
            indices.len(),
            view::esc(&p.name),
            view::source_note(k)
        )];
        let now = Utc::now().timestamp();
        for i in indices {
            let f = &p.flats[i];
            let mut row = view::row(f, &self.data.env, now);
            if kind.is_some() && f.old_price > 0 {
                row.push_str(&format!(" price{:.1}%", change(i) * 100.));
            }
            lines.push(row);
        }
        lines.join("\n")
    }
    fn announce(&self, blocks: &[Block], head: &str) {
        if blocks.is_empty() {
            return;
        }
        let mut lines = vec![head.to_string()];
        for b in blocks {
            lines.push(format!(
                "{} {}",
                view::esc(&b.name),
                view::action(&self.data.env, &format!("dump_{}", slug(&b.slug)), "dump")
            ))
        }
        let text = lines.join("\n");
        self.deliver(
            self.chats()
                .into_iter()
                .map(|chat| Message {
                    chat,
                    text: text.clone(),
                    kind: None,
                })
                .collect(),
        )
    }
    pub fn blocks(&self) -> Result<()> {
        let resp: Page<PikBlock> = pik_request(
            &self.http,
            &format!("{PIK}/block?type=1,2&location=2,3&flatLimit=1&blockLimit=2000"),
        )
        .send()?
        .error_for_status()?
        .json()?;
        ensure!(!resp.data.items.is_empty(), "empty project list");
        let mut next = self.data.pik.read().unwrap().clone();
        let mut added = vec![];
        for v in resp.data.items {
            let path = v.path.trim_matches('/');
            if path.is_empty() || v.id <= 0 {
                continue;
            }
            let k = slug(path);
            let b = Block {
                no_listings: false,
                id: v.id,
                name: v.name,
                slug: path.into(),
            };
            if !next.contains_key(&k) {
                added.push(b.clone())
            }
            next.insert(k, b);
        }
        store::write(
            &self.data.dir.join("blocks.json"),
            &next.values().collect::<Vec<_>>(),
        )?;
        *self.data.pik.write().unwrap() = next;
        self.announce(&added, "#NewPikProjects");
        Ok(())
    }
    pub fn pik(&self, k: &str, b: &Block) -> Result<()> {
        let (flats, last) = fetch_pik(&self.http, k, b)?;
        let (p, c) = self
            .data
            .inventory
            .write(|tx| Inventory::refresh(tx, k, "pik", flats, &stamp(Utc::now()), last, None))?;
        self.deliver(self.notices(k, &p, c));
        Ok(())
    }
    pub fn pik_all(&self) -> Result<()> {
        let blocks = self.data.pik.read().unwrap().clone();
        let jobs = Mutex::new(blocks.into_iter());
        let errors = Mutex::new(vec![]);
        thread::scope(|s| {
            for _ in 0..10 {
                s.spawn(|| loop {
                    let item = jobs.lock().unwrap().next();
                    let Some((k, b)) = item else { break };
                    if let Err(e) = self.pik(&k, &b) {
                        errors.lock().unwrap().push(format!("{k}: {e}"));
                    }
                });
            }
        });
        let errors = errors.into_inner().unwrap();
        if !errors.is_empty() {
            crate::maintenance::log(&format!(
                "PIK skipped {} projects; {}",
                errors.len(),
                errors[0]
            ))
        }
        Ok(())
    }
    fn publish(
        &self,
        initial: bool,
        rows: Vec<Flat>,
        generation: String,
        observed: String,
        baseline: Option<a101::Snapshot>,
    ) -> Result<()> {
        let known: BTreeSet<_> = self
            .data
            .inventory
            .source_blocks("a101")?
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        let mut groups = BTreeMap::<String, Vec<Flat>>::new();
        for f in rows {
            groups.entry(f.block_slug.clone()).or_default().push(f)
        }
        let (notices, added) = self.data.inventory.write(|tx| {
            let mut notices = vec![];
            let mut added = vec![];
            for (k, flats) in groups {
                let (p, c) =
                    Inventory::refresh(tx, &k, "a101", flats, &observed, 0, baseline.as_ref())?;
                if !initial {
                    if !known.contains(&k) {
                        added.push(Block {
                            no_listings: false,
                            slug: k.clone(),
                            name: p.name.clone(),
                            id: 0,
                        });
                    }
                    notices.extend(self.notices(&k, &p, c));
                }
            }
            Inventory::mark_feed(tx, "a101", &generation, &observed)?;
            Ok((notices, added))
        })?;
        self.announce(&added, "#NewA101Projects");
        self.deliver(notices);
        Ok(())
    }
    pub fn developer(&self, source: crate::developers::Developer) -> Result<()> {
        let start = Utc::now();
        let flats = source.fetch(&self.http)?;
        let count = flats.len();
        let mut notices = Vec::new();
        self.data
            .inventory
            .publish_developer(source, flats, &stamp(start), |k, p, c| {
                notices.extend(self.notices(k, p, c))
            })?;
        crate::maintenance::log(&format!(
            "{} refreshed {count} offers in {}s",
            source.code(),
            (Utc::now() - start).num_seconds()
        ));
        self.deliver(notices);
        Ok(())
    }
    pub fn a101(&self) -> Result<()> {
        let (generation, imported) = self.data.inventory.feed("a101")?;
        let previous = if Utc::now().timestamp() - time(&imported) < 1800 {
            &generation
        } else {
            ""
        };
        let Some(s) = a101::fetch(&self.http, previous)? else {
            return Ok(());
        };
        ensure!(
            time(&s.generated_at) >= time(&generation),
            "outdated A101 feed"
        );
        let base = self.data.dir.join("a101.json");
        let baseline = if self.data.env == "prod" && generation.is_empty() && base.try_exists()? {
            let b: a101::Snapshot = store::read(&base)?;
            ensure!(
                time(&b.generated_at) > 0
                    && !b.offers.is_empty()
                    && time(&s.generated_at) >= time(&b.generated_at),
                "invalid A101 baseline"
            );
            Some(b)
        } else {
            None
        };
        let flats = s
            .offers
            .into_values()
            .map(|o| o.flat())
            .collect::<Result<_>>()?;
        self.publish(
            generation.is_empty(),
            flats,
            s.generated_at,
            stamp(Utc::now()),
            baseline,
        )
    }
}
pub fn periodic(name: &'static str, seconds: u64, job: impl Fn() -> Result<()> + Send + 'static) {
    thread::Builder::new()
        .name(name.into())
        .spawn(move || loop {
            if let Err(e) = job() {
                crate::maintenance::log(&format!("{name}: {e}"))
            }
            thread::sleep(Duration::from_secs(seconds))
        })
        .expect("start worker");
}

fn pik_request(http: &Client, url: &str) -> reqwest::blocking::RequestBuilder {
    http.get(url)
        .header("Accept", "application/json, text/plain, */*")
        .header("Accept-Language", "ru,en;q=0.9")
        .header("Cache-Control", "no-cache")
}

pub fn fetch_pik(http: &Client, k: &str, b: &Block) -> Result<(Vec<Flat>, usize)> {
    let mut flats = vec![];
    let mut page = 1;
    let mut last = 1;
    while page <= last {
        let url = format!("{PIK}/flat-by-block/{}", b.id);
        let page_index = page.to_string();
        let query = [
            ("flatLimit", "8"),
            ("flatPage", page_index.as_str()),
            ("location", "2,3"),
            ("onlyFlats", "1"),
            ("orderBy", "asc"),
            ("sortBy", "price"),
            ("type", "1,2"),
        ];
        let mut valid = None;
        for attempt in 0..50 {
            let response = pik_request(http, &url)
                .query(&query)
                .send()?
                .error_for_status()?;
            let result: Page<serde_json::Value> = response.json()?;
            if result.data.stats.count_blocks.unwrap_or(1) <= 1
                && (result.data.stats.blocks.is_empty()
                    || result.data.stats.blocks.contains(&Some(b.id)))
                && result
                    .data
                    .items
                    .iter()
                    .all(|f| f["blockSlug"].as_str().is_some_and(|s| slug(s) == k))
            {
                valid = Some(result.data);
                break;
            }
            if attempt < 49 {
                thread::sleep(Duration::from_millis(20));
            }
        }
        let batch = valid.context("project does not match response")?;
        if page == 1 {
            last = batch.stats.last_page.max(1);
            ensure!(last < 100000, "invalid last page")
        }
        ensure!(!batch.items.is_empty(), "empty PIK page {}", page);
        for row in batch.items {
            let f: Flat = serde_json::from_value(row)?;
            ensure!(f.id > 0 && f.area > 0. && f.price > 0, "invalid PIK flat");
            flats.push(f);
        }
        page += 1;
    }
    Ok((flats, last))
}

#[test]
fn catalog_price_drop_reaches_only_current_project_subscribers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let data = Arc::new(Store::open(dir.path().into(), "dev".into())?);
    let http = Client::new();
    let updates = Updates {
        data: data.clone(),
        tg: Telegram::new(http.clone(), "unused"),
        http,
    };
    for source in crate::developers::DEVELOPERS {
        let project = source.project("test-project");
        let mut f = Flat {
            id: 1,
            block_name: "ЖК".into(),
            block_slug: project.clone(),
            area: 40.,
            price: 10_000_000,
            status: "free".into(),
            ..Default::default()
        };
        data.subscribe(41, &project, true)?;
        data.subscribe(42, &project, true)?;
        data.subscribe(42, &project, false)?;
        data.inventory.publish_developer(
            source,
            vec![f.clone()],
            "2026-12-01T10:00:00Z",
            |_, _, _| panic!("initial alert"),
        )?;
        f.price = 8_500_000;
        let mut messages = vec![];
        data.inventory
            .publish_developer(source, vec![f], "2026-12-01T10:01:00Z", |k, p, c| {
                messages.extend(updates.notices(k, p, c));
            })?;
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].chat, 41);
        assert!(messages[0].text.contains("price-15.0%"));
        assert!(messages[0].text.contains(&format!("info_{project}_1")));
    }
    Ok(())
}

#[test]
fn drop_alerts_apply_each_chats_saved_thresholds_and_price_range() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().to_path_buf();
    let k = "mrgroup_nicole";
    store::write(
        &path.join("price-alerts.json"),
        &serde_json::json!({"dev": {"42": {"drop_percent": 10, "extreme_percent": 30}}}),
    )?;
    let data = Store::open(path.clone(), "dev".into())?;
    data.subscribe(41, k, true)?;
    data.subscribe(42, k, true)?;
    data.subscribe(43, "other_project", true)?;
    data.subscribe(44, "other_project", true)?;
    for chat in [45, 46, 47] {
        data.subscribe(chat, k, true)?;
    }
    assert!(data.set_alert_settings(41, |s| {
        s.drop_percent = 5;
        s.extreme_percent = 25;
        s.max_millions = 30;
        true
    })?);
    assert!(data.set_alert_settings(43, |s| {
        s.extreme_percent = 45;
        s.min_millions = 100;
        true
    })?);
    assert!(data.set_alert_settings(45, |s| {
        s.extreme_enabled = false;
        s.max_millions = 50;
        true
    })?);
    assert!(data.set_alert_settings(46, |s| {
        s.drop_enabled = false;
        true
    })?);
    assert!(data.set_alert_settings(47, |s| {
        s.drop_enabled = false;
        s.extreme_enabled = false;
        true
    })?);
    drop(data);
    let data = Arc::new(Store::open(path, "dev".into())?);
    let http = Client::new();
    let updates = Updates {
        data,
        tg: Telegram::new(http.clone(), "unused"),
        http,
    };
    let flat = |id, price, kopecks| Flat {
        id,
        price,
        kopecks,
        block_slug: k.into(),
        area: 50.,
        ..Default::default()
    };
    let (previous, _) = merge(
        Project::default(),
        vec![
            flat(1, 20_000_000, 0),
            flat(2, 40_000_000, 0),
            flat(3, 50_000_000, 0),
            flat(4, 400_000_000, 0),
            flat(5, 65_000_000, 0),
            flat(6, 65_000_000, 0),
        ],
        "2026-12-01T10:00:00Z",
    );
    let (mut current, changes) = merge(
        previous,
        vec![
            flat(1, 19_000_000, 0),
            flat(2, 30_000_000, 0),
            flat(3, 30_000_000, 1),
            flat(4, 300_000_000, 0),
            flat(5, 50_000_000, 0),
            flat(6, 50_000_000, 1),
        ],
        "2026-12-01T10:01:00Z",
    );
    for flat in &mut current.flats {
        flat.average_price = 10_000_000;
    }
    let messages = updates.notices(k, &current, changes);
    let find = |chat, kind| {
        messages
            .iter()
            .find(|m| m.chat == chat && m.kind == Some(kind))
            .unwrap()
    };
    assert!(find(41, "drop").text.contains("price-5.0%"));
    let extreme = &find(41, "extreme").text;
    assert!(extreme.starts_with("!!! 1 extreme price drops"));
    assert!(extreme.contains("info_mrgroup_nicole_2"));
    assert!(find(42, "drop").text.starts_with("4 flats dropped prices"));
    assert!(find(42, "extreme").text.contains("info_mrgroup_nicole_3"));
    assert!(!messages.iter().any(|m| m.chat == 43));
    assert!(find(44, "extreme").text.contains("info_mrgroup_nicole_3"));
    assert!(!messages
        .iter()
        .any(|m| m.chat == 44 && m.kind == Some("drop")));
    assert!(find(45, "drop").text.starts_with("3 flats dropped prices"));
    assert!(find(45, "drop").text.contains("info_mrgroup_nicole_5"));
    assert!(!find(45, "drop").text.contains("info_mrgroup_nicole_6"));
    assert!(!messages
        .iter()
        .any(|m| m.chat == 45 && m.kind == Some("extreme")));
    assert!(find(46, "extreme").text.contains("info_mrgroup_nicole_3"));
    assert!(!messages
        .iter()
        .any(|m| m.chat == 46 && m.kind == Some("drop")));
    assert!(!messages.iter().any(|m| m.chat == 47));
    Ok(())
}
