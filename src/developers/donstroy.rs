use super::*;
use serde::Deserialize;
use serde_json::{json, Value};
const URL: &str = "https://donstroy.moscow/api/v1/flatssearch/choose_params_api_flats/";
const SPECS: &str = "https://donstroy.moscow/api/v1/flatssearch/choose_params_specs/";
#[derive(Deserialize)]
struct Specs {
    specs: Projects,
}
#[derive(Deserialize)]
struct Projects {
    projects: Vec<Project>,
}
#[derive(Deserialize)]
struct Project {
    pk: i64,
    quarters: Option<Vec<Value>>,
}
#[derive(Deserialize)]
struct Page {
    total_flats: usize,
    flats: Vec<Value>,
}
#[derive(Deserialize)]
struct Offer {
    id: String,
    project: String,
    link: String,
    rooms: i32,
    floor: i32,
    area: Value,
    price: Value,
    price_request: bool,
    furnish: Value,
    building: Value,
}
impl Offer {
    fn flat(self) -> Result<Flat> {
        // Keep the original Unicode path. The XLSX writer escapes literal percent
        // signs in UTF-8 percent sequences, which would break letter-suffixed cards.
        let origin = "https://donstroy.moscow";
        let path = self.link.strip_prefix(origin).unwrap_or(&self.link);
        ensure!(
            path.starts_with("/objects/"),
            "unexpected Donstroy card path"
        );
        let url = listing("donstroy.moscow", path)?;
        let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
        ensure!(
            parts.len() >= 4 && parts[0] == "objects" && parts[2] == "plans",
            "unexpected Donstroy card URL"
        );
        let project = Developer::Donstroy.project(parts[1]);
        let furnished = match &self.furnish {
            Value::Bool(b) => Some(*b),
            Value::Number(n) => n.as_i64().map(|n| n != 0),
            _ => None,
        };
        let (finish_type, finish_label) = finish(match furnished {
            Some(true) => "с отделкой",
            Some(false) => "без отделки",
            None => "",
        });
        let (price, kopecks) = if self.price_request {
            (0, 0)
        } else {
            amount(&self.price)?
        };
        Ok(Flat {
            id: stable_id(&self.id),
            source_id: self.id,
            block_name: self.project,
            block_slug: project,
            listing_url: format!("{origin}{path}"),
            rooms: rooms(self.rooms),
            floor: self.floor,
            area: number(&self.area)?,
            price,
            kopecks,
            bulk_name: label(&self.building),
            finish_type,
            finish_label,
            status: "free".into(),
            ..Default::default()
        })
    }
}
fn page(
    http: &Client,
    project: Option<i64>,
    quarter: Option<&Value>,
    sort: &str,
    n: usize,
) -> Result<Page> {
    let mut args = json!({"sort":sort,"view_type":"flats","page":n});
    if let Some(id) = project {
        args["projects"] = json!([id]);
    }
    if let Some(id) = quarter {
        args["quarters"] = json!([id]);
    }
    get(|| http.post(URL).json(&args))
}
fn scan(
    http: &Client,
    project: Option<i64>,
    quarter: Option<&Value>,
    sort: &str,
    rows: &mut Rows,
) -> Result<usize> {
    let mut total = None;
    for n in 1..=5000 {
        let d = page(http, project, quarter, sort, n)?;
        ensure!(
            *total.get_or_insert(d.total_flats) == d.total_flats,
            "Donstroy count changed during pagination"
        );
        if d.flats.is_empty() {
            return Ok(d.total_flats);
        }
        let mut real = 0;
        for v in d.flats {
            if v.get("isUtp").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let o: Offer = serde_json::from_value(v)?;
            if let Some(p) = project {
                ensure!(
                    o.id.split('-').next().and_then(|i| i.parse().ok()) == Some(p),
                    "unexpected Donstroy project"
                );
            }
            insert(rows, o.flat()?)?;
            real += 1;
        }
        if quarter.is_none() && rows.len() == d.total_flats {
            return Ok(d.total_flats);
        }
        // A trailing page can contain just an advertising insert.
        if real == 0 {
            return Ok(d.total_flats);
        }
        ensure!(n <= d.total_flats + 1, "invalid Donstroy pagination");
    }
    bail!("Donstroy pagination did not end")
}
pub(super) fn fetch(http: &Client) -> Result<Rows> {
    let expected = page(http, None, None, "price-asc", 1)?.total_flats;
    let specs: Specs = get(|| http.get(SPECS))?;
    let mut rows = Rows::new();
    let mut declared = 0;
    for p in specs.specs.projects {
        let mut local = Rows::new();
        let total = scan(http, Some(p.pk), None, "price-asc", &mut local)?;
        if local.len() < total {
            scan(http, Some(p.pk), None, "price-desc", &mut local)?;
        }
        if local.len() < total {
            for q in p.quarters.unwrap_or_default() {
                if let Some(id) = q.get("pk") {
                    scan(http, Some(p.pk), Some(id), "price-asc", &mut local)?;
                }
                if local.len() >= total {
                    break;
                }
            }
        }
        declared += total;
        for f in local.into_values() {
            insert(&mut rows, f)?;
        }
    }
    if rows.len() != expected {
        scan(http, None, None, "price-asc", &mut rows)?;
    }
    ensure!(
        rows.len() == expected && declared == expected,
        "Donstroy returned {} unique of {expected}, project counts {declared}",
        rows.len()
    );
    Ok(rows)
}
