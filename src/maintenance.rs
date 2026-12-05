use crate::{store::Store, telegram::Telegram};
use anyhow::{Context, Result};
use chrono::{Days, Local};
use flate2::{write::GzEncoder, Compression};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::Mutex,
};
static LOG: Mutex<()> = Mutex::new(());
pub fn log(msg: &str) {
    let _lock = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let line = format!("{} {msg}", Local::now().format("%F %T"));
    if let Ok(mut f) = OpenOptions::new()
        .append(true)
        .create(true)
        .open("logs/bot.log")
    {
        let _ = writeln!(f, "{line}");
    } else {
        eprintln!("{line}")
    }
}
fn hostname() -> String {
    fs::read_to_string("/etc/hostname")
        .unwrap_or_else(|_| "localhost".into())
        .trim()
        .to_owned()
}
fn cleanup(dir: &Path, prefix: &str, suffix: &str) -> Result<()> {
    let mut files = vec![];
    for e in fs::read_dir(dir)? {
        let e = e?;
        let n = e.file_name();
        let n = n.to_string_lossy();
        if e.file_type()?.is_file() && n.starts_with(prefix) && n.ends_with(suffix) {
            files.push(e.path())
        }
    }
    files.sort();
    for f in files.iter().rev().skip(48) {
        fs::remove_file(f)?
    }
    Ok(())
}
fn upload(tg: &Telegram, p: &Path, chat: i64) -> Result<serde_json::Value> {
    tg.upload(
        chat,
        "sendDocument",
        "document",
        p.file_name().unwrap().to_string_lossy().as_ref(),
        "",
        || Ok(reqwest::blocking::multipart::Part::file(p)?),
    )
}
pub fn backup(tg: &Telegram, store: &Store, chat: i64) -> Result<()> {
    let dir = Path::new("data_backup");
    fs::create_dir_all(dir)?;
    let target = dir.join(format!(
        "data-{}-{}.tar.gz",
        hostname(),
        Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    ));
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    {
        let gz = GzEncoder::new(tmp.as_file(), Compression::fast());
        let mut tar = tar::Builder::new(gz);
        let snapshot = tempfile::NamedTempFile::new_in(dir)?;
        store.inventory.backup(snapshot.path())?;
        let db_name = store
            .inventory
            .path
            .file_name()
            .context("inventory file name")?;
        tar.append_path_with_name(snapshot.path(), Path::new("data").join(db_name))?;
        let suffix = format!("_{}.json", store.env);
        for entry in fs::read_dir(&store.dir)? {
            let e = entry?;
            let name = e.file_name();
            let n = name.to_string_lossy();
            let legacy_catalog = n.ends_with(&suffix)
                && !n.starts_with("telegram_offset_")
                && !n.starts_with("samolet_catalog_");
            if e.file_type()?.is_file()
                && !n.starts_with('.')
                && !n.contains(".sqlite3")
                && !legacy_catalog
            {
                tar.append_path_with_name(e.path(), Path::new("data").join(&name))?;
            }
        }
        tar.into_inner()?.finish()?;
    }
    tmp.persist(&target)?;
    cleanup(dir, "data-", ".tar.gz")?;
    let receipt = upload(tg, &target, chat)?;
    let bytes = target.metadata()?.len();
    anyhow::ensure!(
        receipt["chat"]["id"].as_i64() == Some(chat)
            && receipt["document"]["file_size"].as_u64() == Some(bytes),
        "backup receipt does not match the archive"
    );
    log(&format!(
        "Telegram backup delivered: {} bytes, message {}",
        bytes, receipt["message_id"]
    ));
    Ok(())
}
pub fn rotate(tg: &Telegram, chat: i64) -> Result<()> {
    let dir = Path::new("logs");
    fs::create_dir_all(dir)?;
    let yesterday = Local::now()
        .date_naive()
        .checked_sub_days(Days::new(1))
        .context("log date")?;
    let name = format!("bot-{}-{yesterday}.log", hostname());
    let target = dir.join(format!("{name}.gz"));
    if target.try_exists()? {
        return Ok(());
    }
    let src = dir.join(name);
    {
        let _g = LOG.lock().unwrap_or_else(|e| e.into_inner());
        let active = dir.join("bot.log");
        if !src.try_exists()? {
            if !active.try_exists()? {
                return Ok(());
            }
            fs::rename(active, &src)?;
        }
    }
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    let mut gz = GzEncoder::new(tmp.as_file(), Compression::fast());
    io::copy(&mut File::open(&src)?, &mut gz)?;
    gz.finish()?;
    tmp.persist(&target)?;
    fs::remove_file(src)?;
    cleanup(dir, "bot-", ".log.gz")?;
    upload(tg, &target, chat).map(|_| ())
}
