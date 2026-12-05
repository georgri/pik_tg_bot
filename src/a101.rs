use crate::{model::*, store};
use anyhow::{bail, ensure, Context, Result};
use reqwest::{blocking::Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashSet},
    io::{BufReader, Read},
    path::Path,
    time::Duration,
};
use xml::reader::{EventReader, XmlEvent};
const NS: &str = "http://webmaster.yandex.ru/schemas/feed/realty/2010-06";
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Offer {
    pub id: String,
    pub project: String,
    pub url: String,
    pub price_rub: i64,
    pub area_m2: f64,
    pub project_id: i64,
    pub rooms: i32,
    pub floor: i32,
    pub section: String,
    pub renovation: String,
    pub ready: bool,
    pub ready_year: i32,
    pub ready_quarter: String,
    pub region: String,
}
#[derive(Default, Deserialize, Serialize)]
pub struct Snapshot {
    pub generated_at: String,
    pub offers: BTreeMap<String, Offer>,
}
impl Offer {
    pub fn flat(&self) -> Result<Flat> {
        let id = self.id.parse()?;
        ensure!(
            id > 0 && self.project_id > 0 && self.area_m2 >= 1.,
            "invalid A101 flat {id}"
        );
        let finish = match self.renovation.as_str() {
            "чистовая отделка" | "под ключ" => 1,
            "предчистовая отделка" | "white box" => 2,
            "черновая отделка" => 3,
            _ => 0,
        };
        let label = if self.renovation.is_empty() {
            "отделка не указана"
        } else {
            &self.renovation
        };
        let month = match self.ready_quarter.as_str() {
            "first" => 3,
            "second" => 6,
            "third" => 9,
            "fourth" => 12,
            _ => 0,
        };
        let date = if self.ready {
            String::new()
        } else if month > 0 && self.ready_year > 0 {
            format!("{:04}-{month:02}-01", self.ready_year)
        } else {
            "unknown".into()
        };
        Ok(Flat {
            id,
            price: self.price_rub,
            area: self.area_m2,
            listing_url: self.url.clone(),
            block_name: self.project.clone(),
            block_slug: format!("a101_{}", self.project_id),
            rooms: self.rooms,
            floor: self.floor,
            finish_type: finish,
            finish_label: label.into(),
            settlement_date: date,
            bulk_name: self.section.clone(),
            status: "free".into(),
            ..Flat::default()
        })
    }
}
fn offer(id: String, fields: &BTreeMap<String, String>) -> Result<Option<Offer>> {
    let get = |key: &str| fields.get(key).map(|s| s.trim()).unwrap_or("");
    if (get("type"), get("property-type"), get("category")) != ("продажа", "жилая", "квартира")
    {
        return Ok(None);
    }
    let url = Url::parse(get("url"))?;
    let price = get("price/value").parse()?;
    ensure!(
        !id.is_empty()
            && !get("building-name").is_empty()
            && url.scheme() == "https"
            && matches!(url.host_str(), Some("a101.ru" | "spb.a101.ru"))
            && url.username().is_empty()
            && url.password().is_none()
            && price > 0
            && matches!(get("price/currency"), "RUR" | "RUB"),
        "invalid offer {id}"
    );
    Ok(Some(Offer {
        id,
        project: clean(get("building-name")),
        price_rub: price,
        url: get("url").into(),
        area_m2: get("area/value").parse().unwrap_or_default(),
        region: get("location/region").into(),
        project_id: get("yandex-building-id").parse().unwrap_or_default(),
        rooms: get("rooms").parse().unwrap_or_default(),
        floor: get("floor").parse().unwrap_or_default(),
        section: clean(get("building-section")),
        renovation: clean(get("renovation")),
        ready: matches!(get("is-building-ready"), "1" | "true"),
        ready_year: get("building-ready-year").parse().unwrap_or_default(),
        ready_quarter: get("building-ready-quarter").into(),
    }))
}
pub fn parse(input: impl Read, previous: &str) -> Result<Option<Snapshot>> {
    let mut snapshot = Snapshot::default();
    let mut path = Vec::new();
    let mut id = String::new();
    let mut fields = BTreeMap::<String, String>::new();
    let mut generation = String::new();
    let mut closed = false;
    for ev in EventReader::new(BufReader::new(input.take(96 * 1024 * 1024 + 1))) {
        match ev? {
            XmlEvent::StartElement {
                name, attributes, ..
            } => {
                if path.is_empty() {
                    ensure!(
                        !closed
                            && name.local_name == "realty-feed"
                            && name.namespace.as_deref() == Some(NS),
                        "invalid feed root"
                    )
                }
                path.push(if name.namespace.as_deref() == Some(NS) {
                    name.local_name
                } else {
                    String::new()
                });
                if path.len() == 2 && path[1] == "offer" {
                    fields.clear();
                    id = attributes
                        .iter()
                        .find(|a| a.name.local_name == "internal-id")
                        .map(|a| a.value.trim().into())
                        .unwrap_or_default()
                }
            }
            XmlEvent::Characters(s) | XmlEvent::CData(s) => {
                if path.len() == 2 && path[1] == "generation-date" {
                    generation.push_str(&s)
                }
                if path.len() >= 3 && path[1] == "offer" {
                    fields.entry(path[2..].join("/")).or_default().push_str(&s);
                }
            }
            XmlEvent::EndElement { .. } => {
                if path.len() == 2 && path[1] == "generation-date" {
                    ensure!(snapshot.generated_at.is_empty(), "duplicate generation");
                    let g = chrono::DateTime::parse_from_rfc3339(generation.trim())?;
                    snapshot.generated_at = g.to_rfc3339();
                    if !previous.is_empty()
                        && chrono::DateTime::parse_from_rfc3339(previous).ok().as_ref() == Some(&g)
                    {
                        return Ok(None);
                    }
                }
                if path.len() == 2 && path[1] == "offer" {
                    if let Some(row) = offer(std::mem::take(&mut id), &fields)? {
                        ensure!(
                            snapshot.offers.insert(row.id.clone(), row).is_none(),
                            "duplicate A101 ID"
                        )
                    }
                }
                path.pop();
                if path.is_empty() {
                    closed = true
                }
            }
            _ => (),
        }
    }
    ensure!(
        closed && !snapshot.generated_at.is_empty() && !snapshot.offers.is_empty(),
        "incomplete A101 feed"
    );
    Ok(Some(snapshot))
}
pub fn fetch(http: &Client, previous: &str) -> Result<Option<Snapshot>> {
    let response = http
        .get("https://cdn.a101.ru/feeds/yandex/")
        .timeout(Duration::from_secs(120))
        .send()?
        .error_for_status()?;
    parse(response, previous)
}
pub fn snapshot(http: &Client, path: &Path) -> Result<()> {
    let old: Snapshot = store::optional(path)?;
    if path.exists() {
        ensure!(
            time(&old.generated_at) > 0 && !old.offers.is_empty(),
            "invalid saved snapshot"
        )
    }
    let Some(cur) = fetch(http, "")? else {
        bail!("missing snapshot")
    };
    ensure!(
        time(&cur.generated_at) >= time(&old.generated_at),
        "older snapshot"
    );
    let mut new = vec![];
    let mut changed = vec![];
    let baseline = old.generated_at.is_empty();
    for (id, o) in &cur.offers {
        if baseline {
            continue;
        }
        match old.offers.get(id) {
            None => new.push(o),
            Some(p) if p.price_rub != o.price_rub => {
                let mut v = serde_json::to_value(o)?;
                v["previous_price_rub"] = json!(p.price_rub);
                changed.push(v)
            }
            _ => (),
        }
    }
    let report = json!({"generated_at":cur.generated_at,"offer_count":cur.offers.len(),"project_count":cur.offers.values().map(|o|&o.project).collect::<HashSet<_>>().len(),"baseline":baseline,"new_offers":new,"price_changes":changed});
    store::write(path, &cur).context("save A101 snapshot")?;
    println!("{report}");
    Ok(())
}
