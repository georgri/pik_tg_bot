use super::*;
use serde::Deserialize;
use serde_json::Value;

const HOST: &str = "https://ansap.ru";
const DIRECTORY: &str = "/novostroyki/zastroyshchik/mr-group";
const DIRECTORY_KEY: &str = "/seo-hub/zastroyshchik/mr-group";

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
#[derive(Deserialize)]
struct Offer {
    id: String,
    price: Value,
    area: f64,
    floor: i32,
    floors: Option<i32>,
    rooms: String,
    building: Option<String>,
    number: Option<String>,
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
pub(super) fn fetch(http: &Client) -> Result<Rows> {
    let hub: Hub = page(http, DIRECTORY, DIRECTORY_KEY)?;
    ensure!(hub.stats.projects == hub.projects.len(), "incomplete САП project directory");
    let mut rows = Rows::new();
    for p in hub.projects {
        let slug = p.url.strip_prefix("/gk/").context("invalid САП project path")?;
        let valid_slug = !slug.is_empty()
            && slug.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
        ensure!(valid_slug && !p.id.is_empty() && p.developer == "MR Group", "invalid САП project");
        let c: Catalog = page(http, &p.url, &p.url).with_context(|| p.url.clone())?;
        ensure!(
            c.id == p.id && c.developer == p.developer
                && c.apt_cards.len() == c.apartments_count && c.apartments_count == p.count,
            "incomplete САП catalog for {}", p.url
        );
        let key = Developer::MrGroup.project(&p.id);
        let url = format!("{HOST}{}#apartments", p.url);
        for offer in c.apt_cards {
            let f = offer.flat(&key, &c.name, &url)?;
            ensure!(!rows.contains_key(&f.id), "duplicate САП offer {}", f.source_id);
            insert(&mut rows, f)?;
        }
    }
    ensure!(rows.len() == hub.stats.apartments, "incomplete САП apartment directory");
    Ok(rows)
}
