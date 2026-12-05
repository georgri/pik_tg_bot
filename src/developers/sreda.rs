use super::*;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Catalog {
    data: Offers,
}
#[derive(Deserialize)]
struct Offers {
    total_count: usize,
    list: Vec<Offer>,
}
#[derive(Deserialize)]
struct Block {
    id: i64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Decoration {
    is_finish: bool,
    white_box: bool,
}
#[derive(Deserialize)]
struct Offer {
    id: i64,
    name: String,
    block: Block,
    rooms: i32,
    area: Value,
    price: Value,
    floor: i32,
    bulk_name: String,
    finish: Option<Decoration>,
    settlement_date: Option<String>,
    status: String,
}
impl Offer {
    fn flat(self) -> Result<Flat> {
        ensure!(self.block.id > 0 && !self.status.is_empty(), "invalid Sreda offer");
        let (price, kopecks) = amount(&self.price)?;
        let (finish_type, finish_label) = finish(match self.finish {
            Some(d) if d.is_finish => "с отделкой",
            Some(d) if d.white_box => "white box",
            Some(_) => "без отделки",
            None => "",
        });
        Ok(Flat {
            id: self.id,
            block_slug: Developer::Sreda.project(&self.block.id.to_string()),
            block_name: self.name,
            listing_url: format!("https://sreda.ru/flats/{}", self.id),
            area: number(&self.area)?,
            price,
            kopecks,
            rooms: rooms(self.rooms),
            floor: self.floor,
            bulk_name: self.bulk_name,
            finish_type,
            finish_label,
            settlement_date: self.settlement_date.unwrap_or_else(|| "unknown".into()),
            status: self.status,
            ..Default::default()
        })
    }
}
pub(super) fn fetch(http: &Client) -> Result<Rows> {
    let mut rows = Rows::new();
    let mut expected = None;
    loop {
        let catalog: Catalog = get(|| {
            http.get("https://sreda.ru/api/flat/search")
                .query(&[("limit", 200), ("offset", rows.len())])
        })?;
        let page = catalog.data;
        ensure!(
            *expected.get_or_insert(page.total_count) == page.total_count
                && !page.list.is_empty(),
            "incomplete Sreda catalog"
        );
        let before = rows.len();
        let size = page.list.len();
        for offer in page.list {
            insert(&mut rows, offer.flat()?)?;
        }
        ensure!(
            rows.len() == before + size && rows.len() <= page.total_count,
            "duplicate offers or incorrect count in Sreda catalog"
        );
        if rows.len() == page.total_count {
            return Ok(rows);
        }
    }
}
