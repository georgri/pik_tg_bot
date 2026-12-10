use crate::{inventory::Inventory, model::*};
use anyhow::{Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::RwLock,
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
    pub inventory: Inventory,
    pub subs: RwLock<BTreeMap<String, Vec<Sub>>>,
    alerts: RwLock<BTreeMap<String, BTreeMap<i64, AlertSettings>>>,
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
        Ok(Self {
            alerts: RwLock::new(optional(&dir.join("price-alerts.json"))?),
            inventory: Inventory::open(&dir, &env, &pik)?,
            dir,
            env,
            pik: RwLock::new(pik),
            subs: RwLock::new(subs),
        })
    }
    pub fn alert_settings(&self) -> BTreeMap<i64, AlertSettings> {
        self.alerts
            .read()
            .unwrap()
            .get(&self.env)
            .cloned()
            .unwrap_or_default()
    }
    pub fn chat_alert_settings(&self, chat: i64) -> AlertSettings {
        self.alerts
            .read()
            .unwrap()
            .get(&self.env)
            .and_then(|chats| chats.get(&chat))
            .copied()
            .unwrap_or_default()
    }
    pub fn set_alert_settings(
        &self,
        chat: i64,
        update: impl FnOnce(&mut AlertSettings) -> bool,
    ) -> Result<bool> {
        let mut guard = self.alerts.write().unwrap();
        let current = guard
            .get(&self.env)
            .and_then(|chats| chats.get(&chat))
            .copied()
            .unwrap_or_default();
        let mut settings = current;
        if !update(&mut settings) {
            return Ok(false);
        }
        if settings == current {
            return Ok(true);
        }
        let mut next = guard.clone();
        let chats = next.entry(self.env.clone()).or_default();
        if settings == AlertSettings::default() {
            chats.remove(&chat);
        } else {
            chats.insert(chat, settings);
        }
        write(&self.dir.join("price-alerts.json"), &next)?;
        *guard = next;
        Ok(true)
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
    pub fn blocks(&self) -> Result<Vec<Vec<(String, Block)>>> {
        let mut lists = vec![self
            .pik
            .read()
            .unwrap()
            .iter()
            .filter(|(k, _)| !k.is_empty())
            .map(|(k, b)| (k.clone(), b.clone()))
            .collect::<Vec<_>>()];
        lists.push(self.inventory.source_blocks("a101")?);
        for source in crate::developers::DEVELOPERS {
            lists.push(self.inventory.source_blocks(source.code())?);
        }
        for v in &mut lists {
            v.sort_by(|a, b| {
                (a.1.no_listings, &a.1.name, &a.0).cmp(&(b.1.no_listings, &b.1.name, &b.0))
            })
        }
        Ok(lists)
    }
}
