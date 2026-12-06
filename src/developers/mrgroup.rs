//! The official MR Group catalog published by the trusted browser collector.
use super::*;
use serde::Deserialize;

const PATH: &str = "/var/lib/pik-samolet/mrgroup.json";

#[derive(Deserialize)]
struct Snapshot {
    observed_at: String,
    count: usize,
    flats: Vec<Flat>,
}

pub(super) fn fetch(_http: &Client) -> Result<Rows> {
    let data = std::fs::read(PATH).with_context(|| format!("read {PATH}"))?;
    let snap: Snapshot = serde_json::from_slice(&data)?;
    parse(snap, chrono::Utc::now())
}

fn parse(snap: Snapshot, now: chrono::DateTime<chrono::Utc>) -> Result<Rows> {
    ensure!(
        snap.count > 0 && snap.count == snap.flats.len(),
        "incomplete MR Group catalog"
    );
    let age = now.timestamp() - crate::model::time(&snap.observed_at);
    ensure!((-300..=10800).contains(&age), "stale MR Group catalog");
    let mut rows = Rows::new();
    for f in snap.flats {
        ensure!(
            f.block_slug.starts_with("mrgroup_")
                && !f.source_id.is_empty()
                && f.listing_url.starts_with("https://www.mr-group.ru/catalog/apartments/")
                && f.listing_url.ends_with(&format!("{}/", f.source_id)),
            "invalid MR Group offer {}",
            f.id
        );
        insert(&mut rows, f)?;
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot() -> Snapshot {
        serde_json::from_value(json!({
            "observed_at": "2026-12-06T20:50:38Z",
            "count": 1,
            "flats": [{
                "id": 139989, "area": 39.09, "price": 12332700, "oldPrice": 16443599,
                "floor": 6, "rooms": 1, "status": "free", "blockName": "МЫС",
                "blockSlug": "mrgroup_mys", "bulkName": "Дом Волга",
                "listingUrl": "https://www.mr-group.ru/catalog/apartments/lik-1-1-k-6-6-2-60602/",
                "sourceId": "lik-1-1-k-6-6-2-60602", "listingNumber": "60602",
                "catalogUrl": "https://www.mr-group.ru/projects/apartments/?project=mys",
                "catalogTerm": "IV кв. 2028", "settlementDate": "2028-12-31",
                "finishLabel": "", "finishType": 0, "maxFloor": 12
            }]
        }))
        .unwrap()
    }

    #[test]
    fn accepts_a_complete_fresh_snapshot() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-06T21:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let rows = parse(snapshot(), now).unwrap();
        assert_eq!(rows.len(), 1);
        let f = &rows[&139989];
        assert_eq!(f.block_slug, "mrgroup_mys");
        assert_eq!(f.block_name, "МЫС");
        assert_eq!(f.price, 12332700);
        assert_eq!(f.old_price, 16443599);
        assert_eq!(f.listing_number, "60602");
        assert!(f.listing_url.ends_with("/lik-1-1-k-6-6-2-60602/"));
    }

    #[test]
    fn rejects_incomplete_and_stale_snapshots() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-06T21:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let mut s = snapshot();
        s.count = 2;
        assert!(parse(s, now).is_err());
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-07T01:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert!(parse(snapshot(), now).is_err());
    }
}
