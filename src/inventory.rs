use crate::{a101, developers::Developer, model::*, store};
use anyhow::{ensure, Context, Result};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use std::io::{Read, Write};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const SCHEMA: &str = "
CREATE TABLE projects (key TEXT PRIMARY KEY, source TEXT NOT NULL, name TEXT NOT NULL, last_page INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE feed (source TEXT PRIMARY KEY, generation TEXT NOT NULL, imported TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE flats (
 project TEXT NOT NULL, id INTEGER NOT NULL, rooms INTEGER NOT NULL, finish INTEGER NOT NULL,
 label TEXT NOT NULL, area REAL NOT NULL, price INTEGER NOT NULL, status TEXT NOT NULL, created TEXT NOT NULL, body TEXT NOT NULL,
 PRIMARY KEY(project,id)
) WITHOUT ROWID;
CREATE INDEX peers ON flats(project,rooms,finish,area);
CREATE TABLE seen (project TEXT NOT NULL, id INTEGER NOT NULL, observed TEXT NOT NULL, ts INTEGER NOT NULL, PRIMARY KEY(project,id)) WITHOUT ROWID;
CREATE INDEX listed ON seen(project,ts);
CREATE TABLE histories (project TEXT NOT NULL,id INTEGER NOT NULL,n INTEGER NOT NULL,weekly BLOB NOT NULL,points BLOB NOT NULL, PRIMARY KEY(project,id)) WITHOUT ROWID;
PRAGMA user_version=1;";

pub struct Inventory {
    pub path: PathBuf,
    reader: Mutex<Connection>,
    writer: Mutex<Connection>,
}

fn connect(path: &Path, flags: OpenFlags) -> Result<Connection> {
    let c = Connection::open_with_flags(path, flags)?;
    c.busy_timeout(Duration::from_secs(30))?;
    c.execute_batch("PRAGMA cache_size=-512; PRAGMA temp_store=MEMORY;")?;
    Ok(c)
}

// Keep the full ordered source history for /info. The listing needs just the last
// positive comparison price before its moving seven-day cutoff.
fn save_history(tx: &Transaction, k: &str, f: &Flat) -> Result<()> {
    let packed: Vec<_> = f
        .price_history
        .iter()
        .map(|p| {
            let amount = if p.kopecks == 0 {
                serde_json::Number::from(p.price)
            } else {
                serde_json::Number::from_f64(p.price as f64 + f64::from(p.kopecks) / 100.)
                    .expect("finite price")
            };
            (&p.date, amount, &p.status)
        })
        .collect();
    let raw = serde_json::to_string(&packed)?;
    let data = if raw.len() >= 512 {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(raw.as_bytes())?;
        Value::Blob(z.finish()?)
    } else {
        Value::Text(raw)
    };
    let mut weekly = Vec::new();
    let mut previous = None;
    for p in f.history() {
        if p.price > 0 && previous != Some(p.price) {
            weekly.extend_from_slice(&time(&p.date).to_le_bytes());
            weekly.extend_from_slice(&p.price.to_le_bytes());
            previous = Some(p.price);
        }
    }
    tx.prepare_cached("INSERT INTO histories(project,id,n,weekly,points) VALUES(?,?,?,?,?)
        ON CONFLICT(project,id) DO UPDATE SET n=excluded.n,weekly=excluded.weekly,points=excluded.points")?
        .execute(params![k,f.id,f.price_history.len(),weekly,data])?;
    Ok(())
}
fn week_price(curve: &[u8], now: i64) -> Result<Option<i64>> {
    ensure!(curve.len() % 16 == 0, "invalid weekly price index");
    let mut low = 0;
    let mut high = curve.len() / 16;
    while low < high {
        let mid = low + (high - low) / 2;
        let timestamp = i64::from_le_bytes(curve[mid * 16..mid * 16 + 8].try_into()?);
        if timestamp < now - 604800 {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    if low == 0 {
        return Ok(None);
    }
    Ok(Some(i64::from_le_bytes(
        curve[low * 16 - 8..low * 16].try_into()?,
    )))
}
fn unpack(raw: ValueRef<'_>) -> Result<Vec<Point>> {
    let decoded;
    let bytes = match raw {
        ValueRef::Text(s) => s,
        ValueRef::Blob(b) => {
            let mut plain = Vec::new();
            ZlibDecoder::new(b).read_to_end(&mut plain)?;
            decoded = plain;
            &decoded
        }
        _ => anyhow::bail!("invalid stored history"),
    };
    let v: Vec<(String, serde_json::Number, String)> = serde_json::from_slice(bytes)?;
    Ok(v.into_iter()
        .map(|(date, amount, status)| {
            let (price, kopecks) = if let Some(v) = amount.as_i64() {
                (v, 0)
            } else {
                let cents = (amount.as_f64().unwrap() * 100.).round() as i64;
                (cents / 100, (cents % 100) as u8)
            };
            Point {
                date,
                price,
                kopecks,
                status,
            }
        })
        .collect())
}
fn history(c: &Connection, k: &str, id: i64) -> Result<Vec<Point>> {
    let raw: Value = c
        .prepare_cached("SELECT points FROM histories WHERE project=? AND id=?")?
        .query_row((k, id), |r| r.get(0))?;
    unpack(ValueRef::from(&raw))
}
fn save_flat(tx: &Transaction, k: &str, f: &mut Flat) -> Result<()> {
    // Keep the frequently changing observation time off the metadata and history pages.
    let points = std::mem::take(&mut f.price_history);
    let observed = std::mem::take(&mut f.updated);
    let created = std::mem::take(&mut f.created);
    let body = serde_json::to_string(f)?;
    f.price_history = points;
    f.updated = observed;
    f.created = created;
    tx.prepare_cached("INSERT INTO flats VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(project,id) DO UPDATE SET
        rooms=excluded.rooms,finish=excluded.finish,label=excluded.label,area=excluded.area,price=excluded.price,status=excluded.status,created=excluded.created,body=excluded.body
        WHERE flats.body!=excluded.body OR flats.created!=excluded.created")?
        .execute(params![k,f.id,f.rooms,f.finish_type,f.finish_label,f.area,f.price,f.status,f.created,body])?;
    tx.prepare_cached("INSERT INTO seen VALUES(?,?,?,?) ON CONFLICT(project,id) DO UPDATE SET observed=excluded.observed,ts=excluded.ts WHERE seen.observed!=excluded.observed")?
        .execute(params![k,f.id,f.updated,time(&f.updated)])?;
    Ok(())
}
fn project_meta(tx: &Transaction, k: &str, source: &str, p: &Project) -> Result<()> {
    tx.prepare_cached("INSERT INTO projects VALUES(?,?,?,?) ON CONFLICT(key) DO UPDATE SET name=excluded.name,last_page=excluded.last_page WHERE name!=excluded.name OR last_page!=excluded.last_page")?
        .execute(params![k,source,p.name,p.last_page])?;
    Ok(())
}
fn import_project(tx: &Transaction, k: &str, source: &str, p: &mut Project) -> Result<()> {
    project_meta(tx, k, source, p)?;
    let mut ids = HashSet::new();
    for f in &mut p.flats {
        ensure!(ids.insert(f.id), "duplicate flat {} in {k}", f.id);
        save_flat(tx, k, f)?;
        save_history(tx, k, f)?;
    }
    Ok(())
}
fn import(tx: &Transaction, dir: &Path, env: &str, pik: &BTreeMap<String, Block>) -> Result<()> {
    let suffix = format!("_{env}.json");
    let mut keys: std::collections::BTreeSet<_> = pik.keys().cloned().collect();
    for e in fs::read_dir(dir)? {
        let n = e?.file_name();
        let Some(k) = n.to_str().and_then(|n| n.strip_suffix(&suffix)) else {
            continue;
        };
        if !matches!(k, "telegram_offset" | "a101_catalog" | "samolet_catalog") {
            keys.insert(k.into());
        }
    }
    for k in keys {
        let mut path = dir.join(format!("{k}{suffix}"));
        if !path.try_exists()? {
            path = dir.join(format!("{k}_0.json"));
        }
        if path.try_exists()? {
            let mut p: Project = store::read(&path)?;
            import_project(tx, &k, "pik", &mut p)
                .with_context(|| format!("import {}", path.display()))?;
        }
    }
    let path = dir.join(format!("a101_catalog_{env}.json"));
    if path.try_exists()? {
        let cat: Catalog = store::read(&path)?;
        ensure!(
            time(&cat.generated_at) > 0 && !cat.projects.is_empty(),
            "invalid A101 catalog"
        );
        for (k, p) in cat.projects {
            ensure!(
                k.starts_with("a101_")
                    && !p.name.is_empty()
                    && p.flats.first().map(|f| &f.block_slug) == Some(&k),
                "invalid A101 project {k}"
            );
            import_project(tx, &k, "a101", &mut std::sync::Arc::unwrap_or_clone(p))?;
        }
        Inventory::mark_feed(tx, "a101", &cat.generated_at, &cat.imported_at)?;
    }
    Ok(())
}

impl Inventory {
    pub fn open(dir: &Path, env: &str, pik: &BTreeMap<String, Block>) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join(format!("flats_{env}.sqlite3"));
        let mut writer = connect(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )?;
        let mode: String = writer.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        ensure!(mode == "wal", "SQLite WAL unavailable");
        let ver = |c: &Connection| c.query_row("PRAGMA user_version", [], |r| r.get::<_, usize>(0));
        if ver(&writer)? == 0 {
            let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if ver(&tx)? == 0 {
                tx.execute_batch(SCHEMA)?;
                import(&tx, dir, env, pik)?;
            }
            tx.commit()?;
        }
        ensure!(ver(&writer)? == 1, "unsupported inventory schema");
        let reader = connect(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Ok(Self {
            path,
            reader: Mutex::new(reader),
            writer: Mutex::new(writer),
        })
    }
    pub fn backup(&self, dest: &Path) -> Result<()> {
        let c = connect(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        c.backup("main", dest, None)?;
        Ok(())
    }
    pub fn write<T>(&self, f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        let mut c = self.writer.lock().unwrap();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }
    pub fn source_blocks(&self, source: &str) -> Result<Vec<(String, Block)>> {
        let c = self.reader.lock().unwrap();
        let mut stmt = c.prepare_cached(
            "SELECT key,name,CASE WHEN p.source='a101' THEN 0 ELSE NOT EXISTS(
           SELECT 1 FROM seen WHERE project=p.key AND ts>=unixepoch(feed.imported)) END
           FROM projects p LEFT JOIN feed ON feed.source=p.source WHERE p.source=?",
        )?;
        let rows = stmt.query_map([source], |r| {
            let slug: String = r.get(0)?;
            Ok((
                slug.clone(),
                Block {
                    id: 0,
                    no_listings: r.get(2)?,
                    slug,
                    name: r.get(1)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn feed(&self, source: &str) -> Result<(String, String)> {
        let c = self.reader.lock().unwrap();
        Ok(c.query_row(
            "SELECT generation,imported FROM feed WHERE source=?",
            [source],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .unwrap_or_default())
    }
    pub fn mark_feed(
        tx: &Transaction,
        source: &str,
        generation: &str,
        imported: &str,
    ) -> Result<()> {
        tx.execute(
            "INSERT OR REPLACE INTO feed VALUES(?,?,?)",
            (source, generation, imported),
        )?;
        Ok(())
    }
    pub fn publish_developer(
        &self,
        source: Developer,
        rows: Vec<Flat>,
        observed: &str,
        mut on_change: impl FnMut(&str, &Project, Changes),
    ) -> Result<()> {
        ensure!(source == Developer::Samolet || !rows.is_empty(), "empty catalog");
        let archive: Vec<(&str, &str, &str)> =
            serde_json::from_str(include_str!("../assets/developer-projects.json"))?;
        let mut groups = BTreeMap::<String, Vec<Flat>>::new();
        for f in rows {
            groups.entry(f.block_slug.clone()).or_default().push(f);
        }
        self.write(|tx| {
            let previous: Option<String> = tx
                .query_row(
                    "SELECT imported FROM feed WHERE source=?",
                    [source.code()],
                    |r| r.get(0),
                )
                .optional()?;
            ensure!(
                previous.as_deref().is_none_or(|t| t < observed),
                "superseded catalog snapshot"
            );
            for (provider, path, name) in archive.iter().filter(|r| r.0 == source.code()) {
                tx.prepare_cached(
                    "INSERT OR IGNORE INTO projects(key,source,name,last_page) VALUES (?,?,?,0)",
                )?
                .execute(params![source.project(path), provider, name])?;
            }
            for (k, flats) in groups {
                let (p, c) = Self::refresh(tx, &k, source.code(), flats, observed, 0, None)?;
                if previous.is_some() {
                    on_change(&k, &p, c);
                }
            }
            Self::mark_feed(tx, source.code(), observed, observed)
        })
    }
    pub fn counts(&self) -> Result<(usize, usize)> {
        let c = self.reader.lock().unwrap();
        Ok(c.query_row(
            "SELECT count(*),coalesce(sum(n),0) FROM histories",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
    // Only the flats in this response participate in the merge. Missing offers retain
    // both their last observation and their history, so old info links still work.
    pub fn refresh(
        tx: &Transaction,
        k: &str,
        source: &str,
        fresh: Vec<Flat>,
        date: &str,
        last: usize,
        base: Option<&a101::Snapshot>,
    ) -> Result<(Project, Changes)> {
        let mut old = Project::default();
        let mut keep_history = HashSet::new();
        let mut prev = tx.prepare_cached(
            "SELECT f.price, f.status, f.created, s.observed, h.n,
                CASE WHEN ?3 THEN coalesce(json_extract(f.body,'$.kopecks'),0) ELSE 0 END,
                CASE WHEN ?4 THEN coalesce(json_extract(f.body,'$.sourceId'),'') ELSE '' END
             FROM flats f JOIN seen s USING(project,id) JOIN histories h USING(project,id)
             WHERE f.project=?1 AND f.id=?2",
        )?;
        for f in &fresh {
            let prior = prev
                .query_row(
                    params![
                        k,
                        f.id,
                        crate::developers::DEVELOPERS.iter().any(|d| d.code() == source),
                        !f.source_id.is_empty()
                    ],
                    |r| {
                        Ok((
                            Flat {
                                id: f.id,
                                price: r.get(0)?,
                                kopecks: r.get(5)?,
                                source_id: r.get(6)?,
                                status: r.get(1)?,
                                created: r.get(2)?,
                                updated: r.get(3)?,
                                ..Flat::default()
                            },
                            r.get::<_, usize>(4)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((mut past, n)) = prior {
                ensure!(
                    past.source_id == f.source_id,
                    "source ID collision for {k}/{}",
                    f.id
                );
                if n > 0
                    && past.price == f.price
                    && past.kopecks == f.kopecks
                    && past.status == f.status
                {
                    keep_history.insert(f.id);
                } else {
                    past.price_history = history(tx, k, f.id)?;
                }
                old.flats.push(past)
            } else if let Some((base, seed)) =
                base.and_then(|b| b.offers.get(&f.id.to_string()).map(|s| (b, s)))
            {
                old.flats.push(Flat {
                    id: f.id,
                    price: seed.price_rub,
                    status: f.status.clone(),
                    updated: base.generated_at.clone(),
                    created: base.generated_at.clone(),
                    ..Flat::default()
                });
            }
        }
        let (mut p, changes) = merge(old, fresh, date);
        p.last_page = last;
        project_meta(tx, k, source, &p)?;
        for f in &mut p.flats {
            save_flat(tx, k, f)?;
            if !keep_history.contains(&f.id) {
                save_history(tx, k, f)?;
            }
        }
        Ok((p, changes))
    }
}

fn flat_row(r: &rusqlite::Row) -> rusqlite::Result<(String, String, String)> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
}
fn decode(row: (String, String, String)) -> Result<Flat> {
    let (body, created, updated) = row;
    let mut f: Flat = serde_json::from_str(&body)?;
    f.created = created;
    f.updated = updated;
    Ok(f)
}
impl Inventory {
    pub fn menu_options(&self, k: &str, now: i64) -> Result<Vec<Flat>> {
        let reader = self.reader.lock().unwrap();
        menu_options(&reader, k, now)
    }
    pub fn listed(&self, k: &str, now: i64) -> Result<Vec<Flat>> {
        let mut c = self.reader.lock().unwrap();
        let tx = c.transaction()?;
        let mut out = Vec::new();
        {
            let mut stmt = tx.prepare_cached(
                "SELECT f.body, f.created, s.observed, h.weekly
                 FROM seen s JOIN flats f USING(project,id) JOIN histories h USING(project,id)
                 WHERE s.project=?1 AND s.ts>COALESCE(
                     (SELECT unixepoch(feed.imported)-1 FROM projects JOIN feed USING(source)
                      WHERE projects.key=?1 AND projects.source NOT IN ('pik','a101')),?2)",
            )?;
            let mut rows = stmt.query((k, now - 3600))?;
            while let Some(r) = rows.next()? {
                let mut f = decode(flat_row(r)?)?;
                f.weekly_price = week_price(r.get_ref(3)?.as_blob()?, now)?;
                out.push(f);
            }
        }
        tx.commit()?;
        Ok(out)
    }
    pub fn detail(
        &self,
        k: &str,
        id: i64,
        now: i64,
    ) -> Result<Option<(Flat, Vec<Flat>, Vec<Flat>)>> {
        let mut c = self.reader.lock().unwrap();
        let tx = c.transaction()?;
        let row = tx
            .query_row(
                "SELECT f.body, f.created, s.observed FROM flats f JOIN seen s USING(project,id)
             WHERE f.project=? AND f.id=?",
                (k, id),
                flat_row,
            )
            .optional()?;
        let Some(row) = row else { return Ok(None) };
        let mut base = decode(row)?;
        base.price_history = history(&tx, k, id)?;
        let mut peers = vec![];
        {
            let mut q = tx.prepare_cached(
                "SELECT f.id, f.area, f.price, f.status, s.observed, h.points
                 FROM flats f JOIN seen s USING(project,id) JOIN histories h USING(project,id)
                 WHERE f.project=? AND f.rooms=? AND f.finish=? AND f.area BETWEEN ? AND ? AND f.id!=?
                 ORDER BY f.id",
            )?;
            let mut rows = q.query(params![
                k,
                base.rooms,
                base.finish_type,
                base.area * 0.95,
                base.area * 1.05,
                id
            ])?;
            while let Some(r) = rows.next()? {
                peers.push(Flat {
                    id: r.get(0)?,
                    area: r.get(1)?,
                    price: r.get(2)?,
                    status: r.get(3)?,
                    updated: r.get(4)?,
                    rooms: base.rooms,
                    finish_type: base.finish_type,
                    price_history: unpack(r.get_ref(5)?)?,
                    ..Flat::default()
                });
            }
        }
        let menu = menu_options(&tx, k, now)?;
        tx.commit()?;
        Ok(Some((base, peers, menu)))
    }
}
fn menu_options(conn: &rusqlite::Connection, k: &str, now: i64) -> Result<Vec<Flat>> {
    let mut q = conn.prepare_cached(
        "SELECT DISTINCT f.rooms, f.finish, f.label FROM seen s JOIN flats f USING(project,id)
                 WHERE s.project=?1 AND s.ts>COALESCE(
                     (SELECT unixepoch(feed.imported)-1 FROM projects JOIN feed USING(source)
                      WHERE projects.key=?1 AND projects.source NOT IN ('pik','a101')),?2)",
    )?;
    let rows = q.query_map((k, now - 3600), |r| {
        Ok(Flat {
            rooms: r.get(0)?,
            finish_type: r.get(1)?,
            finish_label: r.get(2)?,
            ..Flat::default()
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}
