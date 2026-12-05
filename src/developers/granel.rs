use super::*;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;
const URL: &str = "https://granelle.ru/api/flats/";
#[derive(Deserialize)]
struct Offer {
    id: i64,
    project: String,
    project_slug: String,
    current_price: Value,
    rooms: i32,
    area: Value,
    floor: i32,
    finish_type: Option<String>,
    building: Value,
    status: i32,
    commissioned: bool,
    completion_year: Value,
    completion_quarter: Value,
    #[serde(rename = "type")]
    kind: String,
}
impl Offer {
    fn flat(self) -> Result<Flat> {
        let (finish_type, finish_label) = finish(self.finish_type.as_deref().unwrap_or(""));
        ensure!(
            !self.project_slug.is_empty() && matches!(self.kind.as_str(), "flat" | "apartments"),
            "invalid Granel property type or project"
        );
        let (price, kopecks) = amount(&self.current_price)?;
        Ok(Flat {
            id: self.id,
            block_slug: Developer::Granel.project(&self.project_slug),
            block_name: self.project,
            listing_url: listing(
                "granelle.ru",
                &format!("/flats/{}/{}/", self.project_slug, self.id),
            )?
            .to_string(),
            price,
            kopecks,
            rooms: rooms(self.rooms),
            floor: self.floor,
            area: number(&self.area)?,
            status: match self.status {
                1 => "free".into(),
                2 => "reserve".into(),
                v => format!("статус {v}"),
            },
            finish_label,
            finish_type,
            bulk_name: label(&self.building),
            is_apartment: self.kind == "apartments",
            catalog_term: if self.commissioned {
                "сдан".into()
            } else {
                quarter(&self.completion_quarter, &self.completion_year)
            },
            ..Default::default()
        })
    }
}
pub(super) fn fetch(http: &Client) -> Result<Rows> {
    let mut rows = Rows::new();
    let mut projects = BTreeSet::new();
    let mut expected = None;
    // Equal prices may move between offset pages. Reconcile opposite sort orders,
    // then recover any missing IDs with smaller project-specific queries.
    let mut scan = |project: Option<&str>,
                    order: &str,
                    rows: &mut Rows,
                    discovered: &mut BTreeSet<String>|
     -> Result<usize> {
        let mut offset = 0;
        loop {
            let page: Page<Offer> = get(|| {
                let r = http
                    .get(URL)
                    .query(&[("offset", offset), ("limit", 96)])
                    .query(&[("order", order)]);
                if let Some(p) = project {
                    r.query(&[("project", p)])
                } else {
                    r
                }
            })?;
            let n = page.results.len();
            if project.is_none() {
                if let Some(total) = expected {
                    ensure!(
                        page.count == total,
                        "Granel catalog changed during pagination"
                    )
                } else {
                    expected = Some(page.count);
                }
            }
            for offer in page.results {
                ensure!(
                    project.is_none_or(|p| p == offer.project_slug),
                    "wrong Granel project"
                );
                discovered.insert(offer.project_slug.clone());
                insert(rows, offer.flat()?)?;
            }
            if page.next.is_none() {
                return Ok(page.count);
            }
            ensure!(n > 0 && offset < page.count, "invalid Granel pagination");
            offset += n;
        }
    };
    let total = scan(None, "price", &mut rows, &mut projects)?;
    if rows.len() != total {
        scan(None, "-price", &mut rows, &mut projects)?;
    }
    if rows.len() != total {
        for p in projects.clone() {
            scan(Some(&p), "price", &mut rows, &mut projects)?;
            if rows.len() == total {
                break;
            }
        }
    }
    ensure!(
        rows.len() == total,
        "Granel returned {} unique offers of {total}",
        rows.len()
    );
    Ok(rows)
}
