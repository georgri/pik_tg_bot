use super::*;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Catalog {
    status: String,
    data: Vec<Offer>,
    meta: Meta,
}
#[derive(Deserialize)]
struct Meta {
    current_page: usize,
    total: usize,
}
#[derive(Deserialize)]
struct Project {
    name: String,
    strapi_slug: String,
}
#[derive(Deserialize)]
struct Offer {
    lot_uuid: String,
    number: String,
    project: Project,
    slug: String,
    direction: i32,
    status: i32,
    housing: String,
    floor: i32,
    area: Value,
    rooms_count: i32,
    bedrooms_count: Option<i32>,
    selling_price: Value,
    selling_price_before_discount: Value,
    show_price_flg: bool,
    building_year: Option<i32>,
    repair_type: Option<String>,
    is_decoration: Option<bool>,
    is_apart: bool,
}
impl Offer {
    fn flat(self) -> Result<Option<Flat>> {
        ensure!(
            self.direction == 2 && self.status == 1,
            "unexpected STONE sales filter"
        );
        let project = path_segment(&self.project.strapi_slug)?;
        let listing_url = format!(
            "https://stone.ru/catalog/residential/{project}/{}",
            path_segment(&self.slug)?
        );
        let (price, kopecks) = if self.show_price_flg {
            amount(&self.selling_price)?
        } else {
            (0, 0)
        };
        let (finish_type, finish_label) = finish(match self.repair_type.as_deref() {
            Some(s) if !s.trim().is_empty() => s,
            _ => match self.is_decoration {
                Some(true) => "с отделкой",
                Some(false) => "без отделки",
                None => "",
            },
        });
        Ok(Some(Flat {
            id: stable_id(path_segment(&self.lot_uuid)?),
            source_id: self.lot_uuid,
            listing_number: self.number,
            listing_url,
            block_slug: Developer::Stone.project(project),
            block_name: clean(&self.project.name),
            rooms: if self.bedrooms_count == Some(0) && self.rooms_count == 1 {
                -1
            } else {
                self.rooms_count
            },
            area: number(&self.area)?,
            price,
            kopecks,
            floor: self.floor,
            bulk_name: clean(&self.housing),
            old_price: if self.show_price_flg && !self.selling_price_before_discount.is_null() {
                number(&self.selling_price_before_discount)? as i64
            } else {
                0
            },
            catalog_term: self
                .building_year
                .filter(|y| (2000..=2100).contains(y))
                .map(|y| y.to_string())
                .unwrap_or_default(),
            finish_type,
            finish_label,
            status: "free".into(),
            is_apartment: self.is_apart,
            ..Default::default()
        }))
    }
}

pub(super) fn fetch(http: &Client) -> Result<Rows> {
    catalog_pages(
        |page, _| {
            let response: Catalog = get(|| {
                http.get("https://stone.ru/api/lots").query(&[
                    ("filter[direction]", 2),
                    ("filter[status]", 1),
                    ("per_page", 200),
                    ("page", page),
                ])
            })?;
            ensure!(
                response.status == "success" && response.meta.current_page == page,
                "invalid STONE page {page}"
            );
            Ok((response.meta.total, response.data))
        },
        Offer::flat,
    )
}
