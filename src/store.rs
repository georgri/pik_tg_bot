use crate::model::*;
use anyhow::{ensure, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};
pub fn read<T: DeserializeOwned>(p: &Path) -> Result<T> {
    serde_json::from_reader(BufReader::new(File::open(p)?))
        .with_context(|| format!("read {}", p.display()))
}
pub fn optional<T: DeserializeOwned + Default>(p: &Path) -> Result<T> {
    if !p.try_exists()? {
        Ok(T::default())
    } else {
        read(p)
    }
}
pub fn write<T: Serialize>(path: &Path, data: &T) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    if let Ok(existing) = fs::metadata(path) {
        tmp.as_file().set_permissions(existing.permissions())?;
    }
    {
        let mut out = BufWriter::new(tmp.as_file_mut());
        serde_json::to_writer(&mut out, data)?;
        out.flush()?
    }
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}
pub struct Store {
    pub env: String,
    pub dir: PathBuf,
    pub pik: RwLock<BTreeMap<String, Block>>,
    pub a101: RwLock<Arc<Catalog>>,
    pub samolet: RwLock<Arc<Catalog>>,
    pub subs: RwLock<BTreeMap<String, Vec<Sub>>>,
}
impl Store {
    pub fn open(dir: PathBuf, env: String) -> Result<Self> {
        let mut pik = BTreeMap::new();
        let defaults: Vec<Block> =
            serde_json::from_str(include_str!("../assets/pik-projects.json"))?;
        for b in defaults
            .into_iter()
            .chain(optional::<Vec<Block>>(&dir.join("blocks.json"))?)
        {
            pik.insert(slug(&b.slug), b);
        }
        let mut subs: BTreeMap<String, Vec<Sub>> = optional(&dir.join("channels.json"))?;
        let defaults: BTreeMap<String, Vec<Sub>> =
            serde_json::from_str(include_str!("../assets/initial-subscriptions.json"))?;
        for (k, v) in defaults {
            subs.entry(k).or_insert(v);
        }
        let load = |s: &str| -> Result<RwLock<Arc<Catalog>>> {
            let path = dir.join(format!("{s}_catalog_{env}.json"));
            let c: Catalog = optional(&path)?;
            if path.exists() {
                ensure!(
                    time(&c.generated_at) > 0 && !c.projects.is_empty(),
                    "invalid catalog {s}"
                );
                for (k, p) in &c.projects {
                    ensure!(
                        k.starts_with(&format!("{s}_"))
                            && !p.name.is_empty()
                            && p.flats.first().map(|f| &f.block_slug) == Some(k),
                        "invalid project {k}"
                    );
                }
            }
            Ok(RwLock::new(Arc::new(c)))
        };
        Ok(Self {
            a101: load("a101")?,
            samolet: load("samolet")?,
            dir,
            env,
            pik: RwLock::new(pik),
            subs: RwLock::new(subs),
        })
    }
    pub fn feed(&self, s: &str) -> &RwLock<Arc<Catalog>> {
        if s.starts_with("a101") {
            &self.a101
        } else {
            &self.samolet
        }
    }
    pub fn path(&self, s: &str) -> PathBuf {
        self.dir.join(format!("{}_{}.json", slug(s), self.env))
    }
    pub fn pik_project(&self, s: &str) -> Result<Project> {
        let p = self.path(s);
        if p.try_exists()? {
            return read(&p);
        }
        optional(&self.dir.join(format!("{}_0.json", slug(s))))
    }
    pub fn subscriptions(&self) -> Vec<Sub> {
        self.subs
            .read()
            .unwrap()
            .get(&self.env)
            .cloned()
            .unwrap_or_default()
    }
    pub fn subscribe(&self, chat: i64, key: &str, yes: bool) -> Result<bool> {
        let mut guard = self.subs.write().unwrap();
        let mut next = guard.clone();
        let list = next.entry(self.env.clone()).or_default();
        let sub = Sub {
            chat_id: chat,
            block_slug: key.into(),
        };
        if list.contains(&sub) == yes {
            return Ok(false);
        }
        if yes {
            list.push(sub)
        } else {
            list.retain(|s| s != &sub)
        }
        write(&self.dir.join("channels.json"), &next)?;
        *guard = next;
        Ok(true)
    }
    pub fn blocks(&self) -> Vec<Vec<(String, Block)>> {
        let mut lists = vec![self
            .pik
            .read()
            .unwrap()
            .iter()
            .map(|(k, b)| (k.clone(), b.clone()))
            .collect::<Vec<_>>()];
        for state in [&self.a101, &self.samolet] {
            lists.push(
                state
                    .read()
                    .unwrap()
                    .projects
                    .iter()
                    .map(|(k, p)| {
                        (
                            k.clone(),
                            Block {
                                slug: k.clone(),
                                name: p.name.clone(),
                                id: 0,
                            },
                        )
                    })
                    .collect(),
            );
        }
        for v in &mut lists {
            v.sort_by(|a, b| (&a.1.name, &a.0).cmp(&(&b.1.name, &b.0)))
        }
        lists
    }
}
