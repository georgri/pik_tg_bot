use super::*;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Offer {
    id: String,
    article: String,
    project_slug: String,
    project_name: String,
    #[serde(rename = "type")]
    kind: String,
    project_is_selling: bool,
    number: String,
    rooms: i32,
    area: Value,
    price: Value,
    original_price: Value,
    building_number: String,
    floor_number: i32,
    max_floor: Option<i32>,
    completion_quarter: Value,
    completion_year: Value,
}

impl Offer {
    fn flat(self) -> Result<Option<Flat>> {
        if self.kind != "flat" || !self.project_is_selling {
            return Ok(None);
        }
        let url = format!(
            "https://sezar-group.ru/projects/{}/flats/{}",
            path_segment(&self.project_slug)?,
            path_segment(&self.article)?
        );
        let id = stable_id(path_segment(&self.id)?);
        let (price, kopecks) = amount(&self.price)?;
        let (finish_type, finish_label) = finish("");
        Ok(Some(Flat {
            id,
            source_id: self.id,
            listing_number: self.number,
            listing_url: url,
            block_slug: Developer::Sezar.project(&self.project_slug),
            block_name: clean(&self.project_name),
            rooms: rooms(self.rooms),
            floor: self.floor_number,
            bulk_name: clean(&self.building_number),
            max_floor: self.max_floor.unwrap_or_default(),
            area: number(&self.area)?,
            price,
            kopecks,
            old_price: if self.original_price.is_null() {
                0
            } else {
                number(&self.original_price)? as i64
            },
            catalog_term: quarter(&self.completion_quarter, &self.completion_year),
            status: "free".into(),
            finish_type,
            finish_label,
            ..Default::default()
        }))
    }
}

pub(super) fn fetch(http: &Client) -> Result<Rows> {
    catalog_pages(
        |_, offset| {
            let page: Page<Offer> = get(|| {
                http.get("https://sezar-group.ru/api/flats/")
                    .query(&[("offset", offset), ("limit", 1500)])
            })?;
            ensure!(
                page.next.is_some() == (offset + page.results.len() < page.count),
                "invalid Sezar pagination"
            );
            Ok((page.count, page.results))
        },
        Offer::flat,
    )
}
