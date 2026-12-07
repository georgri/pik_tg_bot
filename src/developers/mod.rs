mod donstroy;
mod etalon;
mod granel;
mod level;
mod ansap;
mod sreda;
mod samolet;
mod mrgroup;
mod sezar;
mod stone;
mod vesper;
mod fsk;

use crate::model::{clean, Flat};
use anyhow::{bail, ensure, Context, Result};
use reqwest::blocking::{Client, RequestBuilder};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::BufReader, str::FromStr, thread, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Developer {
    Granel,
    Level,
    Etalon,
    Donstroy,
    Sreda,
    MrGroup,
    Samolet,
    Sezar,
    Stone,
    Vesper,
    Fsk,
}
pub const DEVELOPERS: [Developer; 11] = [
    Developer::Granel,
    Developer::Level,
    Developer::Etalon,
    Developer::Donstroy,
    Developer::Sreda,
    Developer::MrGroup,
    Developer::Samolet,
    Developer::Sezar,
    Developer::Stone,
    Developer::Vesper,
    Developer::Fsk,
];
impl Developer {
    pub fn code(self) -> &'static str {
        match self {
            Self::Granel => "granel",
            Self::Level => "level",
            Self::Etalon => "etalon",
            Self::Donstroy => "donstroy",
            Self::Sreda => "sreda",
            Self::MrGroup => "mrgroup",
            Self::Samolet => "samolet",
            Self::Sezar => "sezar",
            Self::Stone => "stone",
            Self::Vesper => "vesper",
            Self::Fsk => "fsk",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Granel => "Гранель",
            Self::Level => "Level Group",
            Self::Etalon => "Эталон",
            Self::Donstroy => "Донстрой",
            Self::Sreda => "Среда",
            Self::MrGroup => "MR Group",
            Self::Samolet => "Самолёт",
            Self::Sezar => "Сезар Групп",
            Self::Stone => "STONE",
            Self::Vesper => "Vesper",
            Self::Fsk => "ФСК",
        }
    }
    pub fn project(self, path: &str) -> String {
        let slug = path.replace(['/', '-'], "_").to_ascii_lowercase();
        let readable = slug.len() <= 29
            && !slug.is_empty()
            && slug
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        let id = if readable {
            slug
        } else {
            format!("{:016x}", stable_id(path))
        };
        format!("{}_{id}", self.code())
    }
    pub fn fetch(self, http: &Client) -> Result<Vec<Flat>> {
        let rows = match self {
            Self::Granel => granel::fetch(http),
            Self::Level => level::fetch(http),
            Self::Etalon => etalon::fetch(http),
            Self::Donstroy => donstroy::fetch(http),
            Self::Sreda => sreda::fetch(http),
            Self::MrGroup => mrgroup::fetch(http),
            Self::Samolet => samolet::fetch(http),
            Self::Sezar => sezar::fetch(http),
            Self::Stone => stone::fetch(http),
            Self::Vesper => vesper::fetch(http),
            Self::Fsk => fsk::fetch(http),
        }?;
        ensure!(self == Self::Samolet || !rows.is_empty(), "empty {} catalog", self.name());
        Ok(rows.into_values().collect())
    }
}
impl FromStr for Developer {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        DEVELOPERS
            .into_iter()
            .find(|d| d.code() == s)
            .context("unknown developer")
    }
}
pub type Rows = BTreeMap<i64, Flat>;
fn stable_id(s: &str) -> i64 {
    i64::from_be_bytes(Sha256::digest(s.as_bytes())[..8].try_into().unwrap()) & i64::MAX
}
fn insert(rows: &mut Rows, f: Flat) -> Result<()> {
    ensure!(
        f.id > 0
            && f.area.is_finite()
            && f.area > 0.
            && f.price >= 0
            && !f.block_name.trim().is_empty(),
        "invalid offer {} in {}",
        f.id,
        f.block_slug
    );
    if let Some(old) = rows.get(&f.id) {
        ensure!(
            old.block_slug == f.block_slug && old.source_id == f.source_id,
            "ambiguous offer ID {}",
            f.id
        );
    }
    rows.insert(f.id, f);
    Ok(())
}
fn get<T: DeserializeOwned>(build: impl Fn() -> RequestBuilder) -> Result<T> {
    for attempt in 0..3 {
        thread::sleep(Duration::from_millis(120));
        let res = build().header("Accept", "application/json").send();
        match res {
            Ok(r) if r.status().is_success() => {
                return Ok(serde_json::from_reader(BufReader::new(r))?)
            }
            Ok(r)
                if (r.status().is_server_error() || r.status().as_u16() == 429) && attempt < 2 =>
            {
                let delay = r
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                    .unwrap_or(2);
                ensure!(delay <= 30, "source requested backoff of {delay}s");
                thread::sleep(Duration::from_secs(delay));
            }
            Ok(r) => bail!("catalog HTTP {}", r.status()),
            Err(e) if attempt == 2 => return Err(e.into()),
            Err(_) => thread::sleep(Duration::from_secs(2)),
        }
    }
    unreachable!()
}
#[derive(serde::Deserialize)]
struct Page<T> {
    count: usize,
    results: Vec<T>,
    next: Option<String>,
}
fn number(v: &serde_json::Value) -> Result<f64> {
    let n = match v {
        serde_json::Value::String(s) => s.trim().replace(',', ".").parse()?,
        _ => v.as_f64().context("missing number")?,
    };
    ensure!(n.is_finite() && n >= 0., "invalid number");
    Ok(n)
}
fn amount(v: &serde_json::Value) -> Result<(i64, u8)> {
    let x = number(v)?;
    ensure!(x >= 1. && x < 1e14, "invalid public price");
    let cents = (x * 100.).round() as i64;
    Ok((cents / 100, (cents % 100) as u8))
}
fn label(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => clean(s),
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
fn quarter(q: &serde_json::Value, y: &serde_json::Value) -> String {
    match (label(q).parse::<u8>(), label(y).parse::<u16>()) {
        (Ok(q @ 1..=4), Ok(y @ 2000..=2100)) => format!("{:02}Q{q}", y % 100),
        _ => String::new(),
    }
}
fn rooms(n: i32) -> i32 {
    if n == 0 {
        -1
    } else {
        n
    }
}
fn finish(s: &str) -> (i32, String) {
    let s = clean(s);
    let normalized = s.to_lowercase();
    let (code, label) = match normalized.as_str() {
        "" | "не указано" => (0, "отделка не указана"),
        "without_finish" | "без отделки" => (1, "без отделки"),
        "чистовая" | "чистовая отделка" => (2, "чистовая"),
        "finish" | "с отделкой" => (6, "с отделкой"),
        "white_box" | "whitebox" | "white box" | "предчистовая" | "предчистовая отделка" => {
            (3, "предчистовая")
        }
        "черновая" | "черновая отделка" => (4, "черновая"),
        "дизайнерская" => (5, "дизайнерская"),
        _ => (
            (stable_id(&normalized) % 2_000_000_000) as i32 + 10,
            s.as_str(),
        ),
    };
    (code, label.into())
}
fn listing(host: &str, raw: &str) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(&format!("https://{host}/"))?.join(raw)?;
    ensure!(
        !raw.is_empty()
            && url.scheme() == "https"
            && url.host_str() == Some(host)
            && url.path() != "/",
        "invalid listing link"
    );
    Ok(url)
}

/// A changing total, missing page or repeated lot must never replace a complete snapshot.
fn catalog_pages<T>(
    mut fetch_page: impl FnMut(usize, usize) -> Result<(usize, Vec<T>)>,
    mut flat: impl FnMut(T) -> Result<Option<Flat>>,
) -> Result<Rows> {
    let mut rows = Rows::new();
    let mut expected = None;
    let mut offset = 0;
    for page in 1.. {
        let (total, offers) =
            fetch_page(page, offset).with_context(|| format!("catalog page {page}"))?;
        ensure!(
            *expected.get_or_insert(total) == total && !offers.is_empty(),
            "incomplete catalog on page {page}"
        );
        offset += offers.len();
        ensure!(offset <= total, "catalog exceeds advertised total {total}");
        for offer in offers {
            if let Some(f) = flat(offer)? {
                ensure!(!rows.contains_key(&f.id), "repeated catalog offer {}", f.id);
                insert(&mut rows, f)?;
            }
        }
        if offset == total {
            return Ok(rows);
        }
    }
    unreachable!()
}

fn path_segment(value: &str) -> Result<&str> {
    ensure!(
        !value.is_empty()
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')),
        "invalid catalog identifier {value:?}"
    );
    Ok(value)
}

#[cfg(test)]
mod pagination_tests {
    use super::*;

    #[test]
    fn rejects_partial_snapshots_and_repeated_lots() {
        let as_flat = |id| {
            Ok(Some(Flat {
                id,
                area: 40.,
                block_name: "ЖК".into(),
                ..Flat::default()
            }))
        };
        for second in [(2, vec![]), (3, vec![2]), (2, vec![1])] {
            assert!(catalog_pages(
                |page, _| Ok(if page == 1 {
                    (2, vec![1])
                } else {
                    second.clone()
                }),
                as_flat
            )
            .is_err());
        }
    }
}
