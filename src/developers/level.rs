use super::*;
use serde::Deserialize;
use serde_json::Value;
const URL: &str = "https://level.ru/api/filter/";
#[derive(Deserialize)]
struct Offer {
    pk: i64,
    project: String,
    project_long_slug: String,
    city: String,
    room: i32,
    area: Value,
    floor: i32,
    renovation: Option<i32>,
    building_name: Option<String>,
    status: i32,
    show_price: bool,
    price: Value,
    url: String,
    is_apartment: bool,
    house_handed: bool,
    completion_quarter: Value,
    completion_year: Value,
}
impl Offer {
    fn flat(self) -> Result<Flat> {
        let finish = match self.renovation {
            Some(0) => "без отделки",
            Some(1) => "дизайнерская",
            Some(2) => "предчистовая",
            _ => "",
        };
        let (finish_type, finish_label) = super::finish(finish);
        ensure!(!self.project_long_slug.is_empty(), "missing Level project");
        let (price, kopecks) =
            if self.show_price && !self.price.is_null() && number(&self.price)? > 0. {
                amount(&self.price)?
            } else {
                (0, 0)
            };
        Ok(Flat {
            id: self.pk,
            block_slug: Developer::Level.project(&self.project_long_slug),
            block_name: self.project,
            listing_url: listing("level.ru", &self.url)?.to_string(),
            price,
            kopecks,
            rooms: rooms(self.room),
            area: number(&self.area)?,
            floor: self.floor,
            finish_type,
            finish_label,
            bulk_name: self.building_name.unwrap_or_default(),
            status: match self.status {
                1 => "free".into(),
                2 => "reserve".into(),
                v => format!("статус {v}"),
            },
            is_apartment: self.is_apartment,
            catalog_term: if self.house_handed {
                "сдан".into()
            } else {
                quarter(&self.completion_quarter, &self.completion_year)
            },
            ..Default::default()
        })
    }
}
pub(super) fn fetch(http: &Client) -> Result<Rows> {
    let mut out = Rows::new();
    for city in ["moscow", "spb", "nn"] {
        let mut local = Rows::new();
        let mut offset = 0;
        let mut expected = None;
        loop {
            let d: Page<Offer> = get(|| {
                http.get(URL).query(&[("city", city)]).query(&[
                    ("limit", 100),
                    ("offset", offset),
                    ("attractive_flat_limit", 4),
                ])
            })?;
            ensure!(
                expected.get_or_insert(d.count) == &d.count,
                "Level {city} count changed"
            );
            let n = d.results.len();
            for offer in d.results {
                ensure!(offer.city == city, "wrong Level city");
                insert(&mut local, offer.flat()?)?
            }
            if d.next.is_none() {
                ensure!(
                    local.len() == d.count,
                    "Level {city} returned {} of {}",
                    local.len(),
                    d.count
                );
                break;
            }
            ensure!(n > 0 && offset < d.count, "invalid Level pagination");
            offset += n;
        }
        for f in local.into_values() {
            insert(&mut out, f)?;
        }
    }
    Ok(out)
}
