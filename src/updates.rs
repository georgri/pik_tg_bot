use crate::{
    a101,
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
    collections::{BTreeMap, BTreeSet, HashSet},
    io::Read,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
const PIK: &str = "https://filter.dev-service.tech/api/v1/filter";
pub struct Updates {
    pub data: Arc<Store>,
    pub http: Client,
    pub tg: Telegram,
    pub samolet_endpoint: Option<String>,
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
                    ..Default::default()
                },
            ) {
                crate::maintenance::log(&format!("notification failed: {e}"))
            }
        }
    }
    fn notices(&self, k: &str, p: &Project, c: Changes) -> Vec<Message> {
        let subscribers: BTreeSet<_> = self
            .data
            .subscriptions()
            .into_iter()
            .filter(|s| s.block_slug == k)
            .map(|s| s.chat_id)
            .collect();
        let mut out = vec![];
        for (mut indices, head, all) in [
            (c.added, "new flats in", false),
            (c.dropped, "flats dropped prices in", false),
            (c.extreme, "extreme price drops in", true),
        ] {
            if indices.is_empty() {
                continue;
            }
            let chats = if all {
                self.chats()
            } else {
                subscribers.clone()
            };
            if chats.is_empty() {
                continue;
            }
            if head == "new flats in" {
                indices.sort_by_key(|i| p.flats[*i].price)
            } else {
                indices.sort_by(|a, b| {
                    let diff = |i: usize| {
                        let f = &p.flats[i];
                        if f.old_price > 0 {
                            f.price as f64 / f.old_price as f64 - 1.
                        } else {
                            0.
                        }
                    };
                    diff(*a).total_cmp(&diff(*b))
                })
            }
            let mut lines = vec![format!(
                "{}{} {head} {}",
                if all { "!!! " } else { "" },
                indices.len(),
                view::esc(&p.name)
            )];
            for i in indices {
                let f = &p.flats[i];
                let mut row = view::row(f, &self.data.env, Utc::now().timestamp());
                if head != "new flats in" && f.old_price > 0 {
                    row.push_str(&format!(
                        " price{:.1}%",
                        (f.price as f64 / f.old_price as f64 - 1.) * 100.
                    ))
                }
                lines.push(row)
            }
            let text = lines.join("\n");
            out.extend(chats.into_iter().map(|chat| Message {
                chat,
                text: text.clone(),
            }));
        }
        out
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
        let old = self.data.pik_project(k)?;
        let (mut p, c) = merge(old, flats, &stamp(Utc::now()));
        p.last_page = last;
        store::write(&self.data.path(k), &p)?;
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
        source: &str,
        old: &Catalog,
        rows: Vec<Flat>,
        generation: String,
        observed: String,
        baseline: Option<a101::Snapshot>,
    ) -> Result<()> {
        let mut next = Catalog {
            generated_at: generation,
            imported_at: observed.clone(),
            projects: old.projects.clone(),
        };
        let initial = old.generated_at.is_empty();
        let mut groups = BTreeMap::<String, Vec<Flat>>::new();
        for f in rows {
            groups.entry(f.block_slug.clone()).or_default().push(f)
        }
        let mut notices = vec![];
        let mut added = vec![];
        for (k, flats) in groups {
            let existing = old.projects.get(&k);
            let mut prior = existing.map(|p| p.as_ref().clone()).unwrap_or_default();
            if let Some(base) = &baseline {
                for fresh in &flats {
                    if let Some(seed) = base.offers.get(&fresh.id.to_string()) {
                        let mut f = fresh.clone();
                        f.created = base.generated_at.clone();
                        f.updated = f.created.clone();
                        f.price = seed.price_rub;
                        prior.flats.push(f)
                    }
                }
            }
            let (p, c) = merge(prior, flats, &observed);
            if !initial {
                if existing.is_none() {
                    added.push(Block {
                        slug: k.clone(),
                        name: p.name.clone(),
                        id: 0,
                    })
                }
                notices.extend(self.notices(&k, &p, c))
            }
            next.projects.insert(k, Arc::new(p));
        }
        store::write(
            &self
                .data
                .dir
                .join(format!("{source}_catalog_{}.json", self.data.env)),
            &next,
        )?;
        *self.data.feed(source).write().unwrap() = Arc::new(next);
        self.announce(
            &added,
            if source == "a101" {
                "#NewA101Projects"
            } else {
                "#NewSamoletProjects"
            },
        );
        self.deliver(notices);
        Ok(())
    }
    pub fn a101(&self) -> Result<()> {
        let old = self.data.a101.read().unwrap().clone();
        let previous = if Utc::now().timestamp() - time(&old.imported_at) < 1800 {
            &old.generated_at
        } else {
            ""
        };
        let Some(s) = a101::fetch(&self.http, previous)? else {
            return Ok(());
        };
        ensure!(
            time(&s.generated_at) >= time(&old.generated_at),
            "outdated A101 feed"
        );
        let base = self.data.dir.join("a101.json");
        let baseline =
            if self.data.env == "prod" && old.generated_at.is_empty() && base.try_exists()? {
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
        let flats = s.offers.values().map(|o| o.flat()).collect::<Result<_>>()?;
        self.publish(
            "a101",
            &old,
            flats,
            s.generated_at,
            stamp(Utc::now()),
            baseline,
        )
    }
    pub fn samolet(&self) -> Result<()> {
        let endpoint = self
            .samolet_endpoint
            .as_deref()
            .context("missing endpoint")?;
        ensure!(
            reqwest::Url::parse(endpoint)?.scheme() == "https",
            "expected HTTPS"
        );
        let response = self.http.get(endpoint).send()?.error_for_status()?;
        let mut bytes = Vec::new();
        response.take((64 << 20) + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 64 << 20, "oversized snapshot");
        let old = self.data.samolet.read().unwrap().clone();
        let Some((s, t)) = samolet_snapshot(&bytes, &old.generated_at)? else {
            return Ok(());
        };
        self.publish(
            "samolet",
            &old,
            s.flats,
            s.observed_at.clone(),
            stamp(t.to_utc()),
            None,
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

#[derive(Deserialize)]
struct SamoletSnapshot {
    observed_at: String,
    count: usize,
    flats: Vec<Flat>,
}

fn samolet_snapshot(
    bytes: &[u8],
    previous: &str,
) -> Result<Option<(SamoletSnapshot, chrono::DateTime<chrono::FixedOffset>)>> {
    let s: SamoletSnapshot = serde_json::from_slice(bytes)?;
    let t = chrono::DateTime::parse_from_rfc3339(&s.observed_at)?;
    ensure!(
        s.count > 0
            && s.count == s.flats.len()
            && (previous.is_empty() || t >= chrono::DateTime::parse_from_rfc3339(previous)?)
            && t.timestamp() <= Utc::now().timestamp() + 60,
        "invalid or outdated snapshot"
    );
    if !previous.is_empty() && t == chrono::DateTime::parse_from_rfc3339(previous)? {
        return Ok(None);
    }
    let mut ids = HashSet::new();
    for f in &s.flats {
        ensure!(
            f.block_slug.starts_with("samolet_")
                && !f.block_name.is_empty()
                && f.area >= 1.
                && f.status == "free"
                && f.price > 0
                && f.id > 0
                && ids.insert(f.id),
            "invalid snapshot row {}",
            f.id
        )
    }
    Ok(Some((s, t)))
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;
    #[test]
    fn validates_collector_snapshot_and_preserves_generation_precision() {
        let f = serde_json::json!({"id":8,"price":12,"area":20,"status":"free","blockSlug":"samolet_5","blockName":"Дом"});
        let mut v = serde_json::json!({"observed_at":"2026-01-01T12:30:45.123Z","count":1,"flats":[f.clone()]});
        let data = v.to_string();
        assert!(
            samolet_snapshot(data.as_bytes(), "2026-01-01T12:30:45.120Z")
                .unwrap()
                .is_some()
        );
        assert!(
            samolet_snapshot(data.as_bytes(), "2026-01-01T12:30:45.123Z")
                .unwrap()
                .is_none()
        );
        assert!(samolet_snapshot(data.as_bytes(), "2026-01-01T12:30:45.124Z").is_err());
        v["count"] = serde_json::json!(2);
        assert!(samolet_snapshot(v.to_string().as_bytes(), "").is_err());
        v["flats"].as_array_mut().unwrap().push(f);
        assert!(samolet_snapshot(v.to_string().as_bytes(), "").is_err());
    }
}
