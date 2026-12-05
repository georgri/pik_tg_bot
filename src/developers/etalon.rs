use super::*;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct Reply {
    status: String,
    data: Data,
    errors: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Data {
    #[serde(deserialize_with = "Option::deserialize")]
    item_list: Option<Vec<Offer>>,
    pagination: Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Offer {
    id: i64,
    price_total: Value,
    price: Value,
    area: Value,
    floor: i32,
    object_title: String,
    title_data_list: Title,
    link: String,
    delivery_name: Option<String>,
    is_booked: bool,
    is_apart: bool,
    finishing: Value,
}
#[derive(Deserialize)]
struct Title {
    rooms: i32,
}
impl Offer {
    fn flat(self, city: &str) -> Result<Flat> {
        let url = listing("etalongroup.ru", &self.link)?;
        let segments: Vec<_> = url.path().trim_matches('/').split('/').collect();
        ensure!(
            segments.len() == 5
                && segments[..3] == [city, "choose", "flat"]
                && segments[4] == self.id.to_string(),
            "unexpected Etalon card URL"
        );
        let project = Developer::Etalon.project(&format!("{city}/{}", segments[3]));
        let finish_name = self
            .finishing
            .as_str()
            .or_else(|| self.finishing["name"].as_str())
            .or_else(|| self.finishing["title"].as_str())
            .unwrap_or("");
        let (finish_type, finish_label) = finish(finish_name);
        let price = if !self.price_total.is_null() && number(&self.price_total)? > 0. {
            &self.price_total
        } else {
            &self.price
        };
        let (price, kopecks) = amount(price)?;
        Ok(Flat {
            id: self.id,
            block_slug: project,
            block_name: self.object_title,
            price,
            kopecks,
            area: number(&self.area)?,
            floor: self.floor,
            rooms: rooms(self.title_data_list.rooms),
            listing_url: url.into(),
            status: if self.is_booked { "reserve" } else { "free" }.into(),
            finish_type,
            finish_label,
            is_apartment: self.is_apart,
            catalog_term: self.delivery_name.unwrap_or_default(),
            ..Default::default()
        })
    }
}
pub(super) fn fetch(http: &Client) -> Result<Rows> {
    let mut rows = Rows::new();
    for city in [
        "msk", "spb", "ekb", "kzn", "nsk", "omsk", "tmn", "khb", "kld",
    ] {
        let url = format!("https://newsite.etalongroup.ru/api/filter/{city}/flat/list/");
        let mut cursor =
            json!({"page":1,"limit":90,"object":null,"offset":0,"haveItem":true}).to_string();
        let mut offset = 0;
        loop {
            let d: Reply = get(|| http.get(&url).query(&[("pagination", &cursor)]))?;
            ensure!(
                d.status == "success" && d.errors.is_empty(),
                "Etalon {city} returned an unsuccessful page"
            );
            let next = d.data.pagination;
            let more = next["haveItem"]
                .as_bool()
                .context("missing Etalon pagination flag")?;
            let offers = d.data.item_list.unwrap_or_default();
            ensure!(
                !more || !offers.is_empty(),
                "empty intermediate Etalon page for {city}"
            );
            for offer in offers {
                let f = offer.flat(city)?;
                ensure!(
                    !rows.contains_key(&f.id),
                    "Etalon {city} repeated ID {}",
                    f.id
                );
                insert(&mut rows, f)?;
            }
            if !more {
                break;
            }
            let next_offset = next["offset"]
                .as_u64()
                .context("missing Etalon next offset")?;
            ensure!(
                next_offset > offset && next["page"].as_u64().is_some_and(|p| p < 5000),
                "invalid Etalon {city} cursor"
            );
            offset = next_offset;
            cursor = serde_json::to_string(&next)?;
        }
    }
    Ok(rows)
}
