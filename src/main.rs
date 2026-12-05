mod a101;
mod chart;
mod maintenance;
mod model;
mod store;
mod telegram;
mod updates;
mod view;

use anyhow::{anyhow, bail, ensure, Context, Result};
use reqwest::blocking::Client;
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use store::Store;
use updates::{periodic, Updates};

fn client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent("pik-tg-bot/1.0")
        .timeout(Duration::from_secs(65))
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}
fn main() -> Result<()> {
    let mut env = "dev".to_owned();
    let mut data = PathBuf::from("data");
    let mut mode = String::new();
    let mut param = String::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-envtype" | "--envtype" => env = args.next().context("missing environment")?,
            "--data" => data = args.next().context("missing data directory")?.into(),
            "--check-data" | "--check-telegram" => mode = a,
            "--preview" | "--check-source" | "-a101-snapshot" | "--a101-snapshot" => {
                mode = a;
                param = args.next().context("missing argument")?
            }
            "--version" => {
                println!("pik-tg-bot {} (Rust)", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            _ => bail!("unknown option {a}"),
        }
    }
    if env == "testing" {
        env = "test".into()
    }
    ensure!(
        matches!(env.as_str(), "dev" | "test" | "prod"),
        "unknown environment"
    );
    let http = client()?;
    if mode.ends_with("a101-snapshot") {
        return a101::snapshot(&http, Path::new(&param));
    }
    let store = Arc::new(Store::open(data, env.clone())?);
    if mode == "--check-data" {
        return check(&store);
    }
    if mode == "--preview" {
        let (c, a) = param
            .trim_start_matches('/')
            .split_once('_')
            .unwrap_or((param.trim_start_matches('/'), ""));
        ensure!(
            matches!(
                c,
                "list" | "start" | "dump" | "dumpavg" | "dumpinfo" | "info" | "hello"
            ),
            "unsupported preview"
        );
        let r = telegram::command(&store, 0, c, a, "", view::Filter::default())?;
        println!(
            "{}",
            json!({"chunks":telegram::split(&r.text),"menu":r.menu,"photo_bytes":r.photo.len(),"pin":r.pin})
        );
        return Ok(());
    }
    if mode == "--check-source" {
        return check_source(&http, &store, &param);
    }
    let token = telegram::token(&env)?;
    let tg = telegram::Telegram::new(http.clone(), &token);
    let me = tg.api("getMe", &json!({}))?;
    ensure!(
        me["username"]
            .as_str()
            .unwrap_or("")
            .eq_ignore_ascii_case(view::bot(&env)),
        "unexpected Telegram bot identity"
    );
    if mode == "--check-telegram" {
        println!("getMe OK @{}", view::bot(&env));
        return Ok(());
    }
    fs::create_dir_all("logs")?;
    fs::create_dir_all(&store.dir)?;
    let app = Arc::new(Updates {
        data: store.clone(),
        http,
        tg: tg.clone(),
        samolet_endpoint: std::env::var("SAMOLET_SNAPSHOT_URL")
            .ok()
            .filter(|s| !s.is_empty()),
    });
    for (label, seconds, job) in [
        (
            "pik-blocks",
            3600,
            Updates::blocks as fn(&Updates) -> Result<()>,
        ),
        ("pik-flats", 60, Updates::pik_all),
        ("a101", 60, Updates::a101),
        ("samolet", 1200, Updates::samolet),
    ] {
        if label == "samolet" && app.samolet_endpoint.is_none() {
            continue;
        }
        let app = app.clone();
        periodic(label, seconds, move || job(&app))
    }
    let backup_chat: i64 = include_str!("../assets/archive-chat.txt").trim().parse()?;
    let app2 = app.clone();
    periodic("backup", 3600, move || {
        maintenance::backup(&app2.tg, &app2.data.dir, backup_chat)
    });
    let log_tg = tg.clone();
    periodic("log-rotation", 300, move || {
        maintenance::rotate(&log_tg, backup_chat)
    });
    maintenance::log(&format!(
        "Rust daemon ready: @{}, polling Telegram",
        view::bot(&env)
    ));
    loop {
        if let Err(e) = tg.poll(&store) {
            maintenance::log(&format!("poll: {e}"));
            std::thread::sleep(Duration::from_secs(5))
        }
    }
}
fn check(s: &Store) -> Result<()> {
    let mut projects = 0;
    let mut flats = 0;
    let mut points = 0;
    for b in s.pik.read().unwrap().keys() {
        let p = s.pik_project(b)?;
        projects += 1;
        flats += p.flats.len();
        points += p.flats.iter().map(|f| f.price_history.len()).sum::<usize>();
    }
    for feed in [&s.a101, &s.samolet] {
        for p in feed.read().unwrap().projects.values() {
            projects += 1;
            flats += p.flats.len();
            points += p.flats.iter().map(|f| f.price_history.len()).sum::<usize>();
        }
    }
    println!(
        "{}",
        json!({"projects":projects,"flats":flats,"history_points":points,"subscriptions":s.subscriptions().len()})
    );
    Ok(())
}
fn check_source(http: &Client, s: &Store, kind: &str) -> Result<()> {
    match kind {
        "a101" => {
            let snap = a101::fetch(http, "")?.context("empty feed")?;
            for f in snap.offers.values() {
                f.flat()?;
            }
            println!("A101 {} offers {}", snap.offers.len(), snap.generated_at);
        }
        source if source.starts_with("pik/") => {
            let k = &source[4..];
            let b = s
                .pik
                .read()
                .unwrap()
                .get(k)
                .cloned()
                .ok_or_else(|| anyhow!("unknown PIK project {k}"))?;
            let (rows, pages) = updates::fetch_pik(http, k, &b)?;
            println!("PIK {k}: {} flats across {pages} pages", rows.len());
        }
        _ => bail!("unknown source {kind}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
