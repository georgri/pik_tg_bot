use super::*;
use serde::Deserialize;

const BASE: &str = "https://realty.vespermoscow.com/be/wp-json/wp/v2";

#[derive(Deserialize)]
struct Project {
    id_fid: String,
    title: String,
    open: bool,
}
#[derive(Deserialize)]
struct Catalog {
    data: Vec<Offer>,
    pagination: Pagination,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    total: usize,
    current_page: usize,
}
#[derive(Deserialize)]
struct OfferProject {
    id: String,
}
#[derive(Deserialize)]
struct Offer {
    ob_id: String,
    project: OfferProject,
    numb: String,
    build: String,
    floor: String,
    rooms: String,
    studio: String,
    area: serde_json::Value,
    price: serde_json::Value,
    plan: Option<String>,
    status: String,
    #[serde(rename = "type")]
    kind: String,
    facing: Option<bool>,
}

impl Offer {
    fn flat(self, projects: &BTreeMap<String, String>) -> Result<Option<Flat>> {
        let project_name = projects
            .get(&self.project.id)
            .context("unknown Vesper project")?;
        if self.status != "AVAILABLE"
            || !matches!(self.kind.as_str(), "Квартира" | "Апартаменты" | "Пентхаус")
        {
            return Ok(None);
        }
        let Some(plan) = self.plan.filter(|p| !p.trim().is_empty()) else {
            // Only publish lots with a link to their own plan.
            return Ok(None);
        };
        let url = reqwest::Url::parse(&plan)?;
        ensure!(
            url.scheme() == "https" && url.host_str().is_some() && url.path() != "/",
            "invalid Vesper plan for {}",
            self.ob_id
        );
        let id = self.ob_id.parse()?;
        let (price, kopecks) = amount(&self.price)?;
        let (finish_type, finish_label) = finish(match self.facing {
            Some(true) => "с отделкой",
            Some(false) => "без отделки",
            None => "",
        });
        Ok(Some(Flat {
            id,
            source_id: self.ob_id,
            listing_number: self.numb,
            listing_url: url.into(),
            block_slug: Developer::Vesper.project(&self.project.id),
            block_name: clean(project_name),
            rooms: if self.studio == "1" {
                -1
            } else {
                self.rooms.trim().parse()?
            },
            area: number(&self.area)?,
            price,
            kopecks,
            // The catalog lists both floors of duplexes, e.g. "20,21".
            floor: self
                .floor
                .split(',')
                .next()
                .unwrap_or_default()
                .trim()
                .parse()
                .with_context(|| format!("invalid Vesper floor {:?}", self.floor))?,
            bulk_name: clean(&self.build),
            is_apartment: self.kind == "Апартаменты",
            finish_type,
            finish_label,
            status: "free".into(),
            ..Default::default()
        }))
    }
}

pub(super) fn fetch(http: &Client) -> Result<Rows> {
    let directory: Vec<Project> = get(|| http.get(format!("{BASE}/getProjects")))?;
    let mut projects = BTreeMap::new();
    for p in directory.into_iter().filter(|p| p.open) {
        ensure!(
            p.id_fid.parse::<u64>()? > 0 && projects.insert(p.id_fid, p.title).is_none(),
            "invalid Vesper project directory"
        );
    }
    ensure!(!projects.is_empty(), "empty Vesper project directory");
    let ids = projects
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(",");
    catalog_pages(
        |page, _| {
            let response: Catalog = get(|| {
                http.get(format!("{BASE}/getObjects"))
                    .query(&[("projects", &ids), ("page", &page.to_string())])
            })?;
            ensure!(
                response.pagination.current_page == page,
                "invalid Vesper page {page}"
            );
            Ok((response.pagination.total, response.data))
        },
        |offer| offer.flat(&projects),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn duplex_keeps_its_plan_price_and_first_floor() -> Result<()> {
        let offer: Offer = serde_json::from_value(json!({
            "ob_id":"345", "project":{"id":"7"}, "numb":"2-21-1", "build":"2", "floor":"20,21",
            "rooms":"3", "studio":"0", "area":"100.5", "price":"121000000.40",
            "plan":"https://pb2724.profitbase.ru/uploads/preset/2724/duplex.jpg",
            "status":"AVAILABLE", "type":"Квартира", "facing":true
        }))?;
        let f = offer
            .flat(&BTreeMap::from([("7".into(), "Тест".into())]))?
            .unwrap();
        assert_eq!(
            (f.id, f.floor, f.price, f.kopecks),
            (345, 20, 121000000, 40)
        );
        assert_eq!(
            f.listing(),
            "https://pb2724.profitbase.ru/uploads/preset/2724/duplex.jpg"
        );
        Ok(())
    }
}
