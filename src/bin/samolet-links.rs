//! Mirror the public Moscow sitemap from the Russian host. No price or session data.
use anyhow::{ensure, Context, Result};
use chrono::Utc;
use reqwest::{blocking::Client, Url};
use std::{collections::BTreeSet, fs::Permissions, io::BufReader, os::unix::fs::PermissionsExt, path::PathBuf, time::Duration};
use xml::reader::{EventReader, XmlEvent};

fn main() -> Result<()> {
    let output = PathBuf::from(std::env::args_os().nth(1).context("missing output file")?);
    let response = Client::builder().user_agent("pik-tg-bot/project-map").timeout(Duration::from_secs(60))
        .build()?.get("https://samolet.ru/sitemap-base.xml").send()?.error_for_status()?;
    let mut links = BTreeSet::new();
    let mut path = Vec::new();
    let mut location = String::new();
    for event in EventReader::new(BufReader::new(response)) {
        match event? {
            XmlEvent::StartElement { name, .. } => {
                path.push(name.local_name);
                location.clear();
            }
            XmlEvent::Characters(text) | XmlEvent::CData(text) if path == ["urlset", "url", "loc"] => location.push_str(&text),
            XmlEvent::EndElement { .. } => {
                if path == ["urlset", "url", "loc"] {
                    if let Ok(url) = Url::parse(location.trim()) {
                        let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
                        if url.origin().ascii_serialization() == "https://samolet.ru"
                            && matches!(&parts[..], ["project", name, "flats", id] if !name.is_empty() && id.parse::<u64>().is_ok_and(|i| i > 0))
                            && url.query().is_none() && url.fragment().is_none() && url.username().is_empty() && url.password().is_none() {
                            links.insert(url.to_string());
                        }
                    }
                }
                path.pop();
            }
            _ => {}
        }
    }
    ensure!(!links.is_empty(), "empty official apartment sitemap");
    let mut tmp = tempfile::NamedTempFile::new_in(output.parent().context("missing directory")?)?;
    serde_json::to_writer(&mut tmp, &serde_json::json!({"checked":Utc::now().timestamp(), "urls":links}))?;
    tmp.as_file().set_permissions(Permissions::from_mode(0o644))?;
    tmp.persist(output)?;
    println!("Published {} official Moscow apartment links", links.len());
    Ok(())
}
