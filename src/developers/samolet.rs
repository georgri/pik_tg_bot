//! The Samolet catalog published by the local browser-session collector.
use super::*;
use serde::Deserialize;

const PATH: &str = "/var/lib/pik-samolet/catalog.json";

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
        "incomplete Samolet catalog"
    );
    let age = now.timestamp() - crate::model::time(&snap.observed_at);
    ensure!((-300..=10800).contains(&age), "stale Samolet catalog");
    let mut rows = Rows::new();
    for f in snap.flats {
        ensure!(
            f.block_slug.starts_with("samolet_")
                && f.listing_url.starts_with("https://samolet.ru/project/")
                && f.listing_url.ends_with(&format!("/flats/{}/", f.id)),
            "invalid Samolet offer {}",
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
            "observed_at": "2026-12-06T00:20:41Z",
            "count": 1,
            "flats": [{
                "id": 28661, "area": 71.1, "price": 17958444, "floor": 16, "rooms": 3,
                "status": "free", "blockName": "Томилино Парк", "blockSlug": "samolet_4",
                "bulkName": "19", "listingUrl": "https://samolet.ru/project/tomilino/flats/28661/",
                "sourceId": "2283cd31-5430-e911-80e6-005056b8d207", "listingNumber": "261",
                "catalogUrl": "https://samolet.ru/project/tomilino/#apartments",
                "catalogTerm": "Сдан", "finishLabel": "чистовая отделка", "finishType": 1,
                "settlementDate": "", "maxFloor": 17
            }]
        }))
        .unwrap()
    }

    #[test]
    fn accepts_a_complete_fresh_snapshot() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-06T00:25:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let rows = parse(snapshot(), now).unwrap();
        assert_eq!(rows.len(), 1);
        let f = &rows[&28661];
        assert_eq!(f.block_slug, "samolet_4");
        assert_eq!(f.block_name, "Томилино Парк");
        assert_eq!(f.listing_number, "261");
        assert_eq!(f.price, 17958444);
    }

    #[test]
    fn rejects_incomplete_and_stale_snapshots() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-06T00:25:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let mut s = snapshot();
        s.count = 2;
        assert!(parse(s, now).is_err());
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-06T05:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert!(parse(snapshot(), now).is_err());
    }
}
