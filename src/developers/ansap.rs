use super::*;
use serde::Deserialize;
use serde_json::Value;

const HOST: &str = "https://ansap.ru";
use std::collections::{BTreeSet, HashSet};

fn page<T: DeserializeOwned>(http: &Client, path: &str, key: &str) -> Result<T> {
    let html = http
        .get(format!("{HOST}{path}"))
        .send()?
        .error_for_status()?
        .text()?;
    let (_, json) = html
        .split_once("window.__ANSAP_DATA__=")
        .context("missing САП catalog")?;
    let mut pages = serde_json::Deserializer::from_str(json)
        .into_iter::<BTreeMap<String, Value>>()
        .next()
        .context("missing САП data")??;
    let mut entry = pages.remove(key).context("missing САП page")?;
    ensure!(entry["status"] == 200, "САП page unavailable: {path}");
    Ok(serde_json::from_value(entry["data"].take())?)
}

#[derive(Deserialize)]
struct Hub {
    projects: Vec<Project>,
    stats: Stats,
}
#[derive(Deserialize)]
struct Stats {
    projects: usize,
    apartments: usize,
}
#[derive(Deserialize)]
struct Project {
    id: String,
    name: String,
    url: String,
    developer: String,
    count: usize,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    id: String,
    name: String,
    developer: String,
    apartments_count: usize,
    apt_cards: Vec<Offer>,
}
#[derive(Clone, Deserialize)]
struct Offer {
    id: String,
    price: Value,
    area: f64,
    floor: i32,
    floors: Option<i32>,
    rooms: String,
    building: Option<String>,
    number: Option<String>,
    section: Option<String>,
    deadline: Option<String>,
}
impl Offer {
    fn flat(self, key: &str, project: &str, url: &str) -> Result<Flat> {
        ensure!(!self.id.is_empty(), "САП offer without ID");
        let (price, kopecks) = amount(&self.price)?;
        let room_count = match self.rooms.as_str() {
            "4+" => crate::model::FOUR_OR_MORE_ROOMS,
            "студия" | "Студия" | "0" => -1,
            value => value.parse::<i32>().ok().filter(|n| *n > 0).unwrap_or_default(),
        };
        let term = self.deadline.unwrap_or_default();
        let catalog_term = match term.split_whitespace().collect::<Vec<_>>().as_slice() {
            [q, "кв.", y] => quarter(&Value::from(*q), &Value::from(*y)),
            _ => clean(&term),
        };
        let (finish_type, finish_label) = finish("");
        Ok(Flat {
            id: stable_id(&self.id),
            source_id: self.id,
            listing_number: self.number.unwrap_or_default(),
            listing_url: url.to_owned(),
            block_name: project.to_owned(),
            block_slug: key.to_owned(),
            rooms: room_count,
            area: self.area,
            floor: self.floor,
            max_floor: self.floors.unwrap_or_default(),
            bulk_name: self.building.unwrap_or_default(),
            price,
            kopecks,
            catalog_term,
            finish_type,
            finish_label,
            status: "в каталоге".into(),
            ..Default::default()
        })
    }
}
#[derive(Deserialize)]
struct OfficialFlat {
    url: String,
    project: String,
    project_id: i64,
    building: String,
    section: String,
    number: String,
    floor: i32,
    area: f64,
    rooms: i32,
}

impl OfficialFlat {
    fn matches(&self, offer: &Offer) -> bool {
        offer.building.as_deref() == Some(&self.building)
            && offer.section.as_deref() == Some(&self.section)
            && offer.number.as_deref() == Some(&self.number)
            && offer.floor == self.floor
            && (offer.area - self.area).abs() < 0.005
    }

    fn id(&self) -> Result<i64> {
        let u = reqwest::Url::parse(&self.url)?;
        let parts: Vec<_> = u.path().trim_matches('/').split('/').collect();
        ensure!(
            u.origin().ascii_serialization() == "https://samolet.ru"
                && matches!(&parts[..], ["project", name, "flats", _] if !name.is_empty()),
            "invalid official apartment link"
        );
        let id = parts[3].parse()?;
        ensure!(id > 0 && self.project_id > 0, "invalid official apartment ID");
        Ok(id)
    }
}

fn current_official_flats(http: &Client) -> Result<BTreeMap<String, Vec<OfficialFlat>>> {
    #[derive(Deserialize)]
    struct Sitemap {
        checked: i64,
        urls: HashSet<String>,
    }
    let map: Sitemap = get(|| http.get("https://185.231.154.188/pik-samolet/links.json"))?;
    ensure!(!map.urls.is_empty() && (-300..=86400).contains(&(chrono::Utc::now().timestamp() - map.checked)),
        "missing or stale official Samolet sitemap");
    let known: Vec<OfficialFlat> = serde_json::from_str(include_str!("../../assets/samolet-official-flats.json"))?;
    let mut projects = BTreeMap::<String, Vec<OfficialFlat>>::new();
    for f in known {
        if map.urls.contains(&f.url) {
            projects.entry(f.project.to_lowercase()).or_default().push(f);
        }
    }
    Ok(projects)
}

fn add_confirmed(rows: &mut Rows, catalog: Catalog, refs: &[OfficialFlat], partner_url: &str) -> Result<()> {
    for f in refs {
        let mut matches = catalog.apt_cards.iter().filter(|o| f.matches(o));
        let Some(offer) = matches.next() else { continue };
        if matches.next().is_some() || refs.iter().filter(|other| other.matches(offer)).count() != 1 {
            continue;
        }
        let key = Developer::Samolet.project(&f.project_id.to_string());
        let mut flat = offer.clone().flat(&key, &catalog.name, &f.url)?;
        flat.id = f.id()?;
        flat.rooms = rooms(f.rooms);
        flat.catalog_url = partner_url.to_owned();
        ensure!(!rows.contains_key(&flat.id), "duplicate confirmed apartment {}", flat.id);
        insert(rows, flat)?;
    }
    Ok(())
}

pub(super) fn fetch(http: &Client, source: Developer) -> Result<Rows> {
    let (path, publisher, refs) = match source {
        Developer::MrGroup => ("mr-group", "MR Group", None),
        Developer::Samolet => ("samolet-moskva", "ГК Самолет. Москва", Some(current_official_flats(http)?)),
        _ => bail!("unsupported САП catalog"),
    };
    let hub: Hub = page(http, &format!("/novostroyki/zastroyshchik/{path}"), &format!("/seo-hub/zastroyshchik/{path}"))?;
    ensure!(!hub.projects.is_empty() && hub.stats.projects == hub.projects.len()
        && hub.stats.apartments > 0 && hub.projects.iter().map(|p| p.count).sum::<usize>() == hub.stats.apartments,
        "incomplete САП project directory");
    let mut rows = Rows::new();
    let mut projects = BTreeSet::new();
    for p in hub.projects {
        let slug = p.url.strip_prefix("/gk/").context("invalid САП project path")?;
        ensure!(!slug.is_empty() && slug.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            && !p.id.is_empty() && p.developer == publisher && projects.insert(p.id.clone()), "invalid САП project");
        let project_refs = refs.as_ref().and_then(|r| r.get(&p.name.to_lowercase()));
        if refs.is_some() && project_refs.is_none() {
            continue;
        }
        let c: Catalog = page(http, &p.url, &p.url).with_context(|| p.url.clone())?;
        ensure!(
            c.id == p.id && c.name == p.name && c.developer == p.developer
                && c.apt_cards.len() == c.apartments_count && c.apartments_count == p.count,
            "incomplete САП catalog for {}", p.url
        );
        let url = format!("{HOST}{}#apartments", p.url);
        if let Some(known) = project_refs {
            add_confirmed(&mut rows, c, known, &url)?;
        } else {
            let key = source.project(&p.id);
            for offer in c.apt_cards {
                let f = offer.flat(&key, &c.name, &url)?;
                ensure!(!rows.contains_key(&f.id), "duplicate САП offer {}", f.source_id);
                insert(&mut rows, f)?;
            }
        }
    }
    if refs.is_none() {
        ensure!(rows.len() == hub.stats.apartments, "incomplete САП apartment directory");
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_unique_match_on_the_official_unit_gets_a_link() -> Result<()> {
        let refs: Vec<OfficialFlat> = serde_json::from_str(include_str!("../../assets/samolet-official-flats.json"))?;
        let f = &refs[0];
        let lot = json!({"id":"agency-261","price":17668604,"area":f.area,"floor":f.floor,
            "rooms":"3","building":f.building,"section":f.section,"number":f.number});
        let catalog = |offers: Vec<Value>| -> Result<Catalog> {
            Ok(serde_json::from_value(json!({"id":"p","name":f.project,"developer":"ГК Самолет. Москва",
                "apartmentsCount":offers.len(), "aptCards":offers}))?)
        };
        let mut rows = Rows::new();
        let mut wrong = lot.clone();
        wrong["section"] = json!("other");
        add_confirmed(&mut rows, catalog(vec![wrong])?, &refs[..1], "project")?;
        add_confirmed(&mut rows, catalog(vec![lot.clone(), lot.clone()])?, &refs[..1], "project")?;
        assert!(rows.is_empty());
        add_confirmed(&mut rows, catalog(vec![lot])?, &refs[..1], "project")?;
        let offer = &rows[&f.id()?];
        assert_eq!(offer.listing_url, f.url);
        assert_eq!(offer.listing_number, f.number);
        assert_eq!(offer.price, 17668604);
        Ok(())
    }
}
