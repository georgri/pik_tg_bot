use crate::{model::*, store::Store};
use anyhow::Result;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::Utc;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};
pub fn key(s: &str) -> String {
    URL_SAFE_NO_PAD.encode(&Sha256::digest(s.as_bytes())[..12])
}
pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
pub fn link(url: &str, label: &str) -> String {
    format!("<a href=\"{}\">{}</a>", esc(url), esc(label))
}
pub fn bot(env: &str) -> &str {
    if env == "prod" {
        "pik_checker_bot"
    } else {
        "PikCheckerTestBot"
    }
}
pub fn action(env: &str, arg: &str, label: &str) -> String {
    link(&format!("https://t.me/{}?start={arg}", bot(env)), label)
}
fn price(p: i64) -> String {
    let s = p.to_string();
    let mut out = String::new();
    for (i, c) in s.char_indices() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(' ')
        }
        out.push(c)
    }
    out
}
pub fn row(f: &Flat, env: &str, now: i64) -> String {
    let mut parts = Vec::new();
    let corp = if f.listing_url.is_empty() {
        f.bulk_name
            .split_whitespace()
            .nth(1)
            .unwrap_or(&f.bulk_name)
    } else {
        &f.bulk_name
    };
    if !corp.trim().is_empty() {
        parts.push(esc(&clean(corp)))
    }
    let default = format!("https://www.pik.ru/flat/{}", f.id);
    parts.push(link(
        if f.listing_url.is_empty() {
            &default
        } else {
            &f.listing_url
        },
        &format!("{}r {:.1}m2", f.rooms, f.area),
    ));
    parts.push(format!(
        "{}R f{}{}",
        price(f.price),
        f.floor,
        if f.status == "reserve" { "🔒" } else { "" }
    ));
    let quarter = if f.settlement_date == "unknown" {
        "срок не указан".into()
    } else if let Ok(date) = chrono::NaiveDate::parse_from_str(&f.settlement_date, "%Y-%m-%d") {
        use chrono::Datelike;
        format!("{:02}Q{}", date.year() % 100, (date.month() - 1) / 3 + 1)
    } else {
        "сдан".into()
    };
    parts.push(quarter);
    let finish = match f.finish() {
        "черновая" => "черн",
        "чистовая" => "чист",
        "отделка не указана" => "",
        v => v,
    };
    if !finish.is_empty() {
        parts.push(esc(finish))
    }
    let mut detail = Vec::new();
    if f.average_price > 0 {
        detail.push(format!("avg{:+.1}%", f.deviation()))
    }
    if let Some(p) = f
        .history()
        .iter()
        .rev()
        .find(|p| time(&p.date) < now - 604800 && p.price > 0)
    {
        let diff = 100. * (f.price as f64 / p.price as f64 - 1.);
        if diff.abs() > 0.05 {
            detail.push(format!(
                "{}{:.1}%",
                if diff > 0. { "⬆" } else { "🔻" },
                diff.abs()
            ))
        }
    }
    if detail.is_empty() {
        detail.push("info".into())
    }
    parts.push(action(
        env,
        &format!("info_{}_{}", slug(&f.block_slug), f.id),
        &detail.join(" "),
    ));
    parts.join(" ")
}
pub fn list(store: &Store, chat: i64, command: &str) -> String {
    let subs: HashSet<_> = store
        .subscriptions()
        .into_iter()
        .filter(|s| s.chat_id == chat)
        .map(|s| s.block_slug)
        .collect();
    let mut out = vec![];
    for (i, blocks) in store.blocks().iter().enumerate() {
        if i > 0 && blocks.is_empty() {
            if i == 2 && std::env::var("SAMOLET_SNAPSHOT_URL").is_ok() {
                out.push("\nСамолёт\nОжидаем первую загрузку квартир Москвы и области.".into())
            }
            continue;
        }
        out.push(["ПИК", "\nА101", "\nСамолёт"][i].into());
        for (k, b) in blocks {
            let c = if command.starts_with("dump") {
                command
            } else if subs.contains(k) {
                "unsub"
            } else {
                "sub"
            };
            let name = if i == 0 {
                link(&format!("https://www.pik.ru/{}", b.slug), &b.name)
            } else {
                action(&store.env, &format!("dump_{k}"), &b.name)
            };
            out.push(format!(
                "{}{name} {}",
                if c == "unsub" { "✅" } else { "" },
                action(&store.env, &format!("{c}_{k}"), c)
            ))
        }
    }
    out.join("\n")
}
#[derive(Default, Clone, PartialEq)]
pub struct Filter {
    pub rooms: String,
    pub finish: String,
}
impl Filter {
    fn matches(&self, f: &Flat) -> bool {
        (self.rooms.is_empty() || self.rooms == f.rooms.to_string())
            && (self.finish.is_empty() || self.finish == key(f.finish()))
    }
}
#[derive(Default)]
pub struct Reply {
    pub text: String,
    pub menu: Option<(String, Value)>,
    pub photo: Vec<u8>,
    pub pin: bool,
}
pub fn menu_text(name: &str, sub: bool) -> String {
    format!(
        "<b>{}</b>\nПодписка {}",
        esc(name),
        if sub {
            "включена"
        } else {
            "выключена"
        }
    )
}
fn menu(block: &Block, sub: bool, cmd: &str, filter: &Filter, listed: &[&Flat]) -> (String, Value) {
    let k = key(&slug(&block.slug));
    let button = |label: &str, data: String| json!({"text":label,"callback_data":data});
    let data = |c: &str, r: &str, f: &str| format!("{c}|{k}|{r}|{f}");
    let mut rows = vec![
        vec![
            button("/list", "list".into()),
            button("/dump", data("dump", &filter.rooms, &filter.finish)),
            button("/dumpavg", data("dumpavg", &filter.rooms, &filter.finish)),
        ],
        vec![
            button("/sub", format!("sub|{k}")),
            button("/unsub", format!("unsub|{k}")),
        ],
    ];
    let finishes: BTreeSet<_> = listed.iter().map(|f| f.finish()).collect();
    let rooms: BTreeSet<_> = listed.iter().map(|f| f.rooms).collect();
    let mut buttons = vec![];
    for label in finishes {
        let id = key(label);
        let selected = id == filter.finish;
        buttons.push(button(
            &format!("{}{label}", if selected { "✓ " } else { "" }),
            data(cmd, &filter.rooms, if selected { "" } else { &id }),
        ))
    }
    rows.extend(buttons.chunks(2).map(|v| v.to_vec()));
    buttons.clear();
    for room in rooms {
        let label = match room {
            -1 => "Студия".into(),
            0 => "Комнатность не указана".into(),
            v => format!("{v}-комн."),
        };
        let r = room.to_string();
        let selected = filter.rooms == r;
        buttons.push(button(
            &format!("{}{label}", if selected { "✓ " } else { "" }),
            data(cmd, if selected { "" } else { &r }, &filter.finish),
        ))
    }
    rows.extend(buttons.chunks(4).map(|v| v.to_vec()));
    (menu_text(&block.name, sub), json!({"inline_keyboard":rows}))
}
pub fn project(
    store: &Store,
    chat: i64,
    k: &str,
    b: &Block,
    cmd: &str,
    filter: Filter,
    id: Option<i64>,
) -> Result<Reply> {
    let now = Utc::now().timestamp();
    let mut asof = now;
    let saved;
    let catalog;
    let p = if k.starts_with("a101_") || k.starts_with("samolet_") {
        catalog = store.feed(k).read().unwrap().clone();
        if k.starts_with("samolet_") {
            asof = time(&catalog.generated_at)
        }
        &catalog.projects[k]
    } else {
        saved = store.pik_project(k)?;
        &saved
    };
    let listed: Vec<_> = p.flats.iter().filter(|f| f.listed(k, asof)).collect();
    let subscribed = store
        .subscriptions()
        .iter()
        .any(|s| s.chat_id == chat && s.block_slug == k);
    let mut reply = Reply {
        menu: Some(menu(
            b,
            subscribed,
            if cmd == "info" { "dump" } else { cmd },
            &filter,
            &listed,
        )),
        ..Reply::default()
    };
    if cmd == "info" {
        let Some(f) = p.flats.iter().find(|f| Some(f.id) == id) else {
            return Ok(Reply {
                text: format!(
                    "No flats found with ID {} in complex {k}",
                    id.unwrap_or_default()
                ),
                ..Default::default()
            });
        };
        let mut lines = vec![
            format!("info about flat #{} in complex {}", f.id, esc(k)),
            row(f, &store.env, now),
            "Price history".into(),
        ];
        for pt in f.history() {
            lines.push(format!(
                "{} {}R {}",
                esc(&pt.date),
                price(pt.price),
                esc(&pt.status)
            ))
        }
        reply.photo = crate::chart::render(f, &p.flats)?;
        if reply.photo.is_empty() {
            lines.push("Not enough data for a price comparison".into())
        }
        reply.text = lines.join("\n");
        return Ok(reply);
    }
    let mut selected: Vec<_> = listed.into_iter().filter(|f| filter.matches(f)).collect();
    if cmd == "dumpavg" {
        selected.sort_by(|a, b| {
            a.deviation()
                .total_cmp(&b.deviation())
                .then(a.id.cmp(&b.id))
        })
    } else {
        selected.sort_by_key(|f| (f.price, f.id))
    }
    reply.text = if selected.is_empty() {
        if filter != Filter::default() {
            "По выбранным фильтрам квартир нет.".into()
        } else {
            format!("No known flats for complex {}", esc(k))
        }
    } else {
        let mut lines = vec![format!("{} flats in {}", selected.len(), esc(&b.name))];
        lines.extend(selected.into_iter().map(|f| row(f, &store.env, now)));
        lines.join("\n")
    };
    if k.starts_with("samolet_") && now - asof > 3600 {
        if let Some(d) = chrono::DateTime::from_timestamp(asof, 0) {
            reply.text = format!(
                "Последние данные от {}\n{}",
                d.format("%d.%m.%Y %H:%M UTC"),
                reply.text
            )
        }
    }
    reply.pin = true;
    Ok(reply)
}
