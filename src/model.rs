use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const FOUR_OR_MORE_ROOMS: i32 = -2;

pub fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}
pub fn time(s: &str) -> i64 {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.timestamp())
        .unwrap_or(i64::MIN / 2)
}
pub fn slug(s: &str) -> String {
    let path = s.trim().trim_matches('/');
    path.split_once('/')
        .map_or(path, |(_, rest)| rest)
        .replace('/', "__")
        .replace('-', "_")
}
pub fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn nullable<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}
fn whole_rubles(kopecks: &u8) -> bool {
    *kopecks == 0
}
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Flat {
    pub id: i64,
    pub area: f64,
    pub price: i64,
    #[serde(skip_serializing_if = "whole_rubles")]
    pub kopecks: u8,
    #[serde(deserialize_with = "nullable")]
    pub floor: i32,
    #[serde(deserialize_with = "nullable")]
    pub rooms: i32,
    pub status: String,
    #[serde(deserialize_with = "nullable")]
    pub block_name: String,
    #[serde(deserialize_with = "nullable")]
    pub block_slug: String,
    #[serde(deserialize_with = "nullable")]
    pub bulk_name: String,
    pub listing_url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub listing_number: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub catalog_url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub catalog_term: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_apartment: bool,
    pub finish_label: String,
    #[serde(deserialize_with = "nullable")]
    pub finish_type: i32,
    #[serde(deserialize_with = "nullable")]
    pub settlement_date: String,
    #[serde(deserialize_with = "nullable")]
    pub average_price: i64,
    #[serde(deserialize_with = "nullable")]
    pub old_price: i64,
    pub created: String,
    pub updated: String,
    #[serde(default, deserialize_with = "nullable")]
    pub price_history: Vec<Point>,
    #[serde(deserialize_with = "nullable")]
    pub metro: Metro,
    #[serde(deserialize_with = "nullable")]
    pub plan_url: String,
    #[serde(deserialize_with = "nullable")]
    pub max_floor: i32,
    #[serde(skip)]
    pub weekly_price: Option<i64>,
}
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Metro {
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub color: String,
}
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Point {
    pub date: String,
    pub price: i64,
    #[serde(skip_serializing_if = "whole_rubles")]
    pub kopecks: u8,
    pub status: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Block {
    #[serde(skip)]
    pub no_listings: bool,
    #[serde(default)]
    pub id: i64,
    pub slug: String,
    pub name: String,
}
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Project {
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub flats: Vec<Flat>,
    #[serde(rename = "LastPage")]
    pub last_page: usize,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Catalog {
    pub generated_at: String,
    pub imported_at: String,
    pub projects: BTreeMap<String, std::sync::Arc<Project>>,
}
#[derive(Clone, Deserialize, Serialize, PartialEq)]
pub struct Sub {
    pub chat_id: i64,
    pub block_slug: String,
}

impl Flat {
    pub fn amount(&self) -> f64 {
        self.price as f64 + f64::from(self.kopecks) / 100.
    }
    pub fn listing(&self) -> std::borrow::Cow<'_, str> {
        if self.listing_url.is_empty() {
            format!("https://www.pik.ru/flat/{}", self.id).into()
        } else {
            self.listing_url.as_str().into()
        }
    }
    pub fn finish(&self) -> &str {
        if !self.finish_label.is_empty() {
            return self
                .finish_label
                .strip_suffix(" отделка")
                .unwrap_or(&self.finish_label);
        }
        match self.finish_type {
            1 => "отделка",
            2 => "whitebox",
            _ => "без отделки",
        }
    }
    pub fn finish_display(&self) -> &str {
        match self.finish() {
            "с отделкой" => "отделка",
            "без отделки" => "б/отделки",
            value => value,
        }
    }
    pub fn deviation(&self) -> f64 {
        if self.price > 0 && self.average_price > 0 && self.area > 0.0 {
            (self.amount() / self.area / self.average_price as f64 - 1.) * 100.
        } else {
            0.
        }
    }
    pub fn history(&self) -> Vec<Point> {
        let mut h = self.price_history.clone();
        if h.is_empty() {
            h.push(Point {
                date: self.updated.clone(),
                price: self.price,
                kopecks: self.kopecks,
                status: self.status.clone(),
            })
        }
        if let Some(last) = h.last_mut() {
            if last.status.is_empty() {
                last.status.clone_from(&self.status)
            }
        }
        h.retain(|p| time(&p.date) >= 1672531200);
        h.sort_by_key(|p| time(&p.date));
        let mut result = Vec::new();
        let mut i = 0;
        while i < h.len() {
            let p = &h[i];
            let start = time(&p.date);
            let mut next = i + 1;
            for (j, q) in h.iter().enumerate().skip(i + 1) {
                if time(&q.date) - start > 3600 {
                    break;
                }
                if (q.price, q.kopecks, &q.status) != (p.price, p.kopecks, &p.status) {
                    break;
                }
                next = j + 1;
            }
            result.push(p.clone());
            i = next;
        }
        result
    }
    #[cfg(test)]
    pub fn listed(&self, as_of: i64) -> bool {
        as_of - time(&self.updated) < 3600
    }
}
pub struct Changes {
    pub added: Vec<usize>,
    pub dropped: Vec<usize>,
}

pub const DROP_THRESHOLDS: [u8; 7] = [5, 10, 15, 20, 25, 30, 45];
pub const PRICE_LIMITS: [u16; 4] = [30, 50, 100, 500];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertSettings {
    pub drop_enabled: bool,
    pub extreme_enabled: bool,
    pub drop_percent: u8,
    pub extreme_percent: u8,
    pub min_millions: u16,
    pub max_millions: u16,
}

impl Default for AlertSettings {
    fn default() -> Self {
        Self {
            drop_enabled: true,
            extreme_enabled: true,
            drop_percent: 10,
            extreme_percent: 30,
            min_millions: 0,
            max_millions: 0,
        }
    }
}

impl AlertSettings {
    pub fn includes_price(self, f: &Flat) -> bool {
        let price = (f.price, f.kopecks);
        price >= (i64::from(self.min_millions) * 1_000_000, 0)
            && (self.max_millions == 0 || price <= (i64::from(self.max_millions) * 1_000_000, 0))
    }
}

pub fn dropped_by(f: &Flat, percent: u8) -> bool {
    f.price > 0
        && f.old_price > 0
        && i128::from(f.price) * 100 <= i128::from(f.old_price) * (100 - i128::from(percent))
}
pub fn merge(old: Project, mut fresh: Vec<Flat>, date: &str) -> (Project, Changes) {
    let mut ids = HashSet::new();
    fresh.retain(|f| ids.insert(f.id));
    let mut avgs = HashMap::new();
    for f in fresh.iter().filter(|f| f.price > 0) {
        let a = avgs
            .entry((&f.block_slug, f.rooms, f.finish_type))
            .or_insert((0i64, 0f64));
        a.0 += f.price;
        a.1 += f.area;
    }
    let averages: Vec<_> = fresh
        .iter()
        .map(|f| {
            let a = avgs
                .get(&(&f.block_slug, f.rooms, f.finish_type))
                .copied()
                .unwrap_or_default();
            a.0.checked_div(a.1 as i64).unwrap_or_default()
        })
        .collect();
    let mut changes = Changes {
        added: vec![],
        dropped: vec![],
    };
    let mut previous: HashMap<_, _> = old.flats.into_iter().map(|f| (f.id, f)).collect();
    for (i, f) in fresh.iter_mut().enumerate() {
        f.average_price = averages[i];
        f.updated = date.into();
        f.created = date.into();
        let point = Point {
            date: date.into(),
            price: f.price,
            kopecks: f.kopecks,
            status: f.status.clone(),
        };
        if let Some(mut past) = previous.remove(&f.id) {
            if past.created.is_empty() {
                past.created = DateTime::from_timestamp(time(date) - 315360000, 0)
                    .map(stamp)
                    .unwrap_or_else(|| date.to_owned())
            }
            if past.updated.is_empty() {
                past.updated.clone_from(&past.created)
            }
            f.price_history = past.history();
            f.created = past.created;
            f.old_price = past.price;
            if past.price != f.price
                || past.kopecks != f.kopecks
                || past.status != f.status
                || f.price_history.is_empty()
            {
                f.price_history.push(point)
            }
            if dropped_by(f, DROP_THRESHOLDS[0]) {
                changes.dropped.push(i)
            }
        } else {
            changes.added.push(i);
            f.price_history = vec![point];
        }
    }
    let name = fresh
        .first()
        .map(|f| f.block_name.clone())
        .unwrap_or(old.name);
    fresh.extend(previous.into_values());
    (
        Project {
            name,
            flats: fresh,
            last_page: old.last_page,
        },
        changes,
    )
}
