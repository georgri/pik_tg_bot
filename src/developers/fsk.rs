use super::*;
use serde::Deserialize;

const CATALOG: &str = "https://fsk.ru/api/v3/flats";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    total: usize,
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    external_id: String,
    project: Project,
    number: String,
    rooms: i32,
    area_total: f64,
    floor_number: i32,
    price: i64,
    price_wo_discount: i64,
    status: i32,
    kind: String,
    corpus: Option<Corpus>,
}

#[derive(Deserialize)]
struct Project {
    slug: String,
    title: String,
}

#[derive(Deserialize)]
struct Corpus {
    number: String,
}

fn segment(value: &str) -> Result<&str> {
    ensure!(
        !value.is_empty()
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')),
        "invalid FSK identifier {value:?}"
    );
    Ok(value)
}

impl Item {
    fn flat(self) -> Result<Option<Flat>> {
        if self.kind != "LIVING" || self.status != 0 {
            return Ok(None);
        }
        let slug = segment(&self.project.slug)?;
        let external_id = segment(&self.external_id)?;
        let source_id = format!("{slug}:{external_id}");
        Ok(Some(Flat {
            id: stable_id(&source_id),
            source_id,
            listing_number: self.number,
            listing_url: format!("https://fsk.ru/{slug}/flats/{external_id}"),
            block_slug: Developer::Fsk.project(slug),
            block_name: clean(&self.project.title),
            rooms: rooms(self.rooms),
            area: self.area_total,
            price: self.price,
            old_price: if self.price_wo_discount > self.price {
                self.price_wo_discount
            } else {
                0
            },
            floor: self.floor_number,
            bulk_name: self
                .corpus
                .map(|corpus| format!("Корпус {}", corpus.number))
                .unwrap_or_default(),
            status: "free".into(),
            finish_label: "отделка не указана".into(),
            catalog_url: format!("https://fsk.ru/{slug}/flats"),
            ..Default::default()
        }))
    }
}

pub(super) fn fetch(http: &Client) -> Result<Rows> {
    let mut last = None;
    for _ in 0..2 {
        match fetch_once(http) {
            Ok(rows) => return Ok(rows),
            Err(error) => last = Some(error),
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    Err(last.expect("FSK fetch attempts"))
}

fn fetch_once(http: &Client) -> Result<Rows> {
    let mut rows = Rows::new();
    let mut expected = None;
    let mut offset = 0;
    for page in 1usize.. {
        let page = page.to_string();
        let response: Catalog = get(|| {
            http.get(CATALOG)
                .header(
                    "User-Agent",
                    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/154.0.0.0 YaBrowser/26.11.0.0 Safari/537.36",
                )
                .query(&[("limit", "1000"), ("page", page.as_str())])
        })?;
        let total = response.total;
        ensure!(
            *expected.get_or_insert(total) == total && !response.items.is_empty(),
            "incomplete FSK catalog on page {page}"
        );
        offset += response.items.len();
        ensure!(offset <= total, "FSK catalog exceeds advertised total {total}");
        for item in response.items {
            if let Some(f) = item.flat()? {
                if let Some(old) = rows.get(&f.id) {
                    if old.price <= f.price {
                        continue;
                    }
                    rows.remove(&f.id);
                }
                insert(&mut rows, f)?;
            }
        }
        if offset == total {
            return Ok(rows);
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_a_public_flat_and_builds_its_link() -> Result<()> {
        let item: Item = serde_json::from_value(json!({
            "externalId": "140959",
            "project": {"slug": "rezhiser", "title": "Режиссер"},
            "number": "334",
            "rooms": 2,
            "areaTotal": 65.9,
            "floorNumber": 20,
            "price": 42392086,
            "priceWoDiscount": 46584710,
            "status": 0,
            "kind": "LIVING",
            "corpus": {"number": "2"}
        }))?;
        let flat = item.flat()?.unwrap();
        assert_eq!(flat.listing_url, "https://fsk.ru/rezhiser/flats/140959");
        assert_eq!(flat.block_slug, "fsk_rezhiser");
        assert_eq!(flat.source_id, "rezhiser:140959");
        assert_eq!(flat.listing_number, "334");
        assert_eq!(
            (flat.price, flat.old_price, flat.rooms, flat.floor),
            (42392086, 46584710, 2, 20)
        );
        assert!((flat.area - 65.9).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn skips_non_living_lots() -> Result<()> {
        let item: Item = serde_json::from_value(json!({
            "externalId": "1",
            "project": {"slug": "test", "title": "Тест"},
            "number": "1",
            "rooms": 1,
            "areaTotal": 30.0,
            "floorNumber": 1,
            "price": 1,
            "priceWoDiscount": 1,
            "status": 0,
            "kind": "COMMERCE"
        }))?;
        assert!(item.flat()?.is_none());
        Ok(())
    }
}
