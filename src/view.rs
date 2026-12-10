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
fn shown_price(value: i64, kopecks: u8) -> String {
    if kopecks > 0 {
        format!("{},{:02}R", price(value), kopecks)
    } else if value > 0 {
        format!("{}R", price(value))
    } else {
        "цена по запросу".into()
    }
}
fn group_names() -> impl Iterator<Item = &'static str> {
    ["ПИК", "А101"]
        .into_iter()
        .chain(crate::developers::DEVELOPERS.map(|d| d.name()))
}
pub(crate) fn settlement_quarter(f: &Flat) -> String {
    use chrono::{DateTime, Datelike, NaiveDate};
    if !f.catalog_term.is_empty() {
        return f.catalog_term.clone();
    }
    let raw = f.settlement_date.trim();
    let date = NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .or_else(|_| DateTime::parse_from_rfc3339(raw).map(|d| d.date_naive()));
    match date {
        Ok(d) => format!("{:02}Q{}", d.year() % 100, d.month0() / 3 + 1),
        // The A101 importer sets an empty date only for an explicitly ready building.
        Err(_) if raw.is_empty() && f.block_slug.starts_with("a101_") => "сдан".into(),
        Err(_) => "срок н/у".into(),
    }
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
    let kind = if f.is_apartment { "апарт. " } else { "" };
    let rooms = match f.rooms {
        FOUR_OR_MORE_ROOMS => "4+r".into(),
        -1 => "студия".into(),
        0 => "комнатность не указана".into(),
        n => format!("{n}r"),
    };
    parts.push(link(
        &f.listing(),
        &format!("{kind}{rooms} {:.1}m2", f.area),
    ));
    parts.push(format!(
        "{} f{}{}",
        shown_price(f.price, f.kopecks),
        f.floor,
        if f.status == "reserve" { "🔒" } else { "" }
    ));
    parts.push(esc(&settlement_quarter(f)));
    let finish = match f.finish_display() {
        "черновая" => "черн",
        "чистовая" => "чист",
        "отделка не указана" => "",
        v => v,
    };
    if !finish.is_empty() {
        parts.push(esc(finish))
    }
    let mut detail = Vec::new();
    if f.price > 0 && f.average_price > 0 {
        detail.push(format!("avg{:+.1}%", f.deviation()))
    }
    let reference = f.weekly_price.or_else(|| {
        f.history()
            .into_iter()
            .rev()
            .find(|p| time(&p.date) < now - 604800 && p.price > 0)
            .map(|p| p.price)
    });
    if let Some(price) = reference.filter(|_| f.price > 0) {
        let diff = 100. * (f.price as f64 / price as f64 - 1.);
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
pub fn list(store: &Store, chat: i64, command: &str) -> Result<String> {
    let subs: HashSet<_> = store
        .subscriptions()
        .into_iter()
        .filter(|s| s.chat_id == chat)
        .map(|s| s.block_slug)
        .collect();
    let mut out = vec![];
    for (name, blocks) in group_names().zip(store.blocks()?.iter()) {
        if name != "ПИК" && blocks.is_empty() {
            continue;
        }
        out.push(if out.is_empty() {
            name.into()
        } else {
            format!("\n{name}")
        });
        for (k, b) in blocks {
            let target = match command {
                "dump" | "dumpavg" | "dumpinfo" | "sub" | "unsub" => command,
                _ => "project",
            };
            let name = action(&store.env, &format!("{target}_{k}"), &b.name);
            let status = if subs.contains(k) { "✅" } else { "▫️" };
            out.push(format!("{status} {name}"))
        }
    }
    Ok(out.join("\n"))
}
fn subscribed_projects(store: &Store, chat: i64) -> HashSet<String> {
    store
        .subscriptions()
        .into_iter()
        .filter(|s| s.chat_id == chat)
        .map(|s| s.block_slug)
        .collect()
}
fn project_button(slug: &str, b: &Block, developer: Option<&str>, subs: &HashSet<String>) -> Value {
    let status = if subs.contains(slug) { "✅" } else { "▫️" };
    let mut label = format!("{status} {}", b.name);
    if let Some(name) = developer {
        label.push_str(&format!(" · {name}"));
    }
    if b.no_listings {
        label.push_str(" · нет квартир");
    }
    json!({"text":label, "callback_data":format!("project|{}", key(slug))})
}
pub fn map_url(env: &str) -> String {
    format!("https://185.157.214.216/pik-map/?bot={}", bot(env))
}
pub fn map_button(env: &str, chat: i64) -> Value {
    // Telegram permits inline web_app buttons only in private chats.
    let url = map_url(env);
    if chat > 0 {
        json!({"text":"📍 На карте","web_app":{"url":url}})
    } else {
        json!({"text":"📍 На карте","url":url})
    }
}
fn discovery_buttons(env: &str, chat: i64) -> Vec<Value> {
    vec![
        json!({"text":"🔎 Найти ЖК","callback_data":"search"}),
        map_button(env, chat),
    ]
}
fn words(text: &str) -> String {
    text.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty() && *s != "жк")
        .collect::<Vec<_>>()
        .join(" ")
}
pub const SEARCH_TITLE: &str = "Поиск ЖК · ";
pub fn search(store: &Store, chat: i64, raw: &str, page: usize) -> Result<Reply> {
    let query = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut rows = Vec::new();
    let mut heading = "Введите название ЖК или его часть. Например, /search Шагал.".to_string();
    let terms = words(&query);
    if query.chars().count() > 160 {
        heading = "Сократите запрос до 160 знаков.".into();
    } else if !terms.is_empty() {
        let groups = store.blocks()?;
        let aliases = [
            "пик pik",
            "а101 а 101 a101 a 101",
            "гранель granel",
            "левел level",
            "эталон etalon",
            "донстрой donstroy",
            "среда sreda",
            "мр групп mr group mrgroup",
            "самолет samolet",
            "сезар групп sezar group",
            "стоун stone",
            "веспер vesper",
            "фск fsk",
        ];
        let mut hits = vec![];
        for ((developer, blocks), alias) in group_names().zip(&groups).zip(aliases) {
            for (slug, block) in blocks {
                let name = words(&block.name);
                let full = format!("{name} {alias} {}", words(slug));
                if terms.split_whitespace().all(|t| full.contains(t)) {
                    hits.push((
                        name != terms,
                        !name.starts_with(&terms),
                        block.no_listings,
                        name,
                        developer,
                        slug,
                        block,
                    ));
                }
            }
        }
        hits.sort_by(|a, b| {
            (&a.0, &a.1, &a.2, &a.3, a.4, a.5).cmp(&(&b.0, &b.1, &b.2, &b.3, b.4, b.5))
        });
        let pages = hits.len().div_ceil(12);
        let page = page.min(pages.saturating_sub(1));
        heading = format!("<b>{SEARCH_TITLE}{}</b>\n", esc(&query));
        if hits.is_empty() {
            heading.push_str("Совпадений нет. Попробуйте часть названия.");
        } else {
            heading.push_str(&format!(
                "Найдено: {} · Страница {} из {pages}",
                hits.len(),
                page + 1
            ));
            let subs = subscribed_projects(store, chat);
            for (_, _, _, _, dev, slug, b) in hits.iter().skip(12 * page).take(12) {
                rows.push(vec![project_button(slug, b, Some(dev), &subs)]);
            }
            let mut nav = Vec::new();
            if page > 0 {
                nav.push(json!({"text":"‹ Назад","callback_data":format!("find|{}",page-1)}));
            }
            if page + 1 < pages {
                nav.push(json!({"text":"Дальше ›","callback_data":format!("find|{}",page+1)}));
            }
            if !nav.is_empty() {
                rows.push(nav);
            }
        }
    }
    rows.push(vec![json!({"text":"К списку ЖК","callback_data":"list"})]);
    Ok(Reply {
        menu: Some((heading, json!({"inline_keyboard":rows}))),
        ..Default::default()
    })
}
pub fn picker(store: &Store, chat: i64, page: usize) -> Result<Reply> {
    let groups = store.blocks()?;
    let pages: Vec<_> = group_names()
        .zip(&groups)
        .flat_map(|(name, group)| group.chunks(20).map(move |entries| (name, entries)))
        .collect();
    if pages.is_empty() {
        return Ok(Reply {
            text: "Список ЖК пока пуст.".into(),
            ..Reply::default()
        });
    }
    let page = page.min(pages.len() - 1);
    let (developer, entries) = pages[page];
    let subs = subscribed_projects(store, chat);
    let mut rows = vec![discovery_buttons(&store.env, chat)];
    rows.push(vec![alert_button("Настройки уведомлений", "alerts")]);
    for (slug, block) in entries {
        rows.push(vec![project_button(slug, block, None, &subs)]);
    }
    let mut nav = vec![];
    if page > 0 {
        nav.push(json!({"text":"‹ Назад","callback_data":format!("list|{}", page - 1)}));
    }
    if page + 1 < pages.len() {
        nav.push(json!({"text":"Дальше ›","callback_data":format!("list|{}", page + 1)}));
    }
    if !nav.is_empty() {
        rows.push(nav);
    }
    let mut shortcuts = Vec::new();
    for (i, (name, _)) in pages.iter().enumerate() {
        if i > 0 && pages[i - 1].0 == *name {
            continue;
        }
        if *name != developer {
            shortcuts.push(json!({"text":name,"callback_data":format!("list|{i}")}));
        }
    }
    rows.extend(shortcuts.chunks(3).map(|row| row.to_vec()));
    let text = format!(
        "<b>Выберите ЖК · {developer}</b>  {}/{}\n✅ Вы подписаны   ▫️ Без подписки",
        page + 1,
        pages.len()
    );
    Ok(Reply {
        menu: Some((text, json!({"inline_keyboard":rows}))),
        ..Reply::default()
    })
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
    pub markup: Option<Value>,
    pub menu: Option<(String, Value)>,
    pub photo: Vec<u8>,
    pub document: Option<crate::excel::Document>,
    pub pin: bool,
}

fn alert_button(text: &str, action: &str) -> Value {
    json!({"text": text, "callback_data": action})
}

pub fn alert_markup(kind: &str) -> Value {
    json!({"inline_keyboard": [[
        alert_button("Порог снижения", &format!("alerts|open|{kind}")),
        alert_button("Диапазон цены", "alerts|open|price"),
    ]]})
}

pub fn alert_menu(settings: AlertSettings, section: &str) -> (String, Value) {
    const DROP_TITLE: &str = "Снижение по подпискам";
    const EXTREME_TITLE: &str = "Сильное снижение по всем ЖК";
    const DROP_SCOPE: &str = "Только ЖК, на которые вы подписаны.";
    const EXTREME_SCOPE: &str = "Все ЖК, которые отслеживает бот.";
    let rows;
    let text = match section {
        "drop" | "extreme" => {
            let (title, scope, percent, enabled) = if section == "drop" {
                (
                    DROP_TITLE,
                    DROP_SCOPE,
                    settings.drop_percent,
                    settings.drop_enabled,
                )
            } else {
                (
                    EXTREME_TITLE,
                    EXTREME_SCOPE,
                    settings.extreme_percent,
                    settings.extreme_enabled,
                )
            };
            let (toggle, action, status) = if enabled {
                ("Выключить уведомления", "off", "включены")
            } else {
                ("Включить уведомления", "on", "выключены")
            };
            let mut buttons = DROP_THRESHOLDS
                .chunks(4)
                .map(|values| {
                    values
                        .iter()
                        .map(|&value| {
                            let mark = if value == percent { "✓ " } else { "" };
                            alert_button(
                                &format!("{mark}{value}%"),
                                &format!("alerts|{section}|{value}"),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            buttons.push(vec![alert_button(
                toggle,
                &format!("alerts|{section}|{action}"),
            )]);
            buttons.push(vec![alert_button("К настройкам", "alerts|home")]);
            rows = buttons;
            let note = if section == "extreme" {
                "\nДля новых квартир порог считается от средней цены за м²."
            } else {
                ""
            };
            format!("<b>{title}</b>\n{scope}\nУведомления {status}\nМинимальное снижение — {percent}%{note}")
        }
        "min" | "max" | "price" => {
            let prices = |field, prefix, selected| {
                PRICE_LIMITS
                    .into_iter()
                    .map(|value| {
                        let mark = if value == selected { "✓ " } else { "" };
                        alert_button(
                            &format!("{mark}{prefix} {value} млн"),
                            &format!("alerts|{field}|{value}"),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            rows = vec![
                prices("min", "От", settings.min_millions),
                prices("max", "До", settings.max_millions),
                vec![
                    alert_button(
                        if settings.min_millions == 0 {
                            "✓ Без минимума"
                        } else {
                            "Без минимума"
                        },
                        "alerts|min|0",
                    ),
                    alert_button(
                        if settings.max_millions == 0 {
                            "✓ Без максимума"
                        } else {
                            "Без максимума"
                        },
                        "alerts|max|0",
                    ),
                ],
                vec![alert_button("К настройкам", "alerts|home")],
            ];
            let limit = |value| {
                if value == 0 {
                    "любая".into()
                } else {
                    format!("{value} млн ₽")
                }
            };
            format!(
                "<b>Цена квартиры в обоих видах уведомлений</b>\nНижняя граница — {}\nВерхняя граница — {}",
                limit(settings.min_millions),
                limit(settings.max_millions),
            )
        }
        _ => {
            let label = |title, percent, enabled| {
                if enabled {
                    format!("{title} · от {percent}%")
                } else {
                    format!("{title} · выкл.")
                }
            };
            rows = vec![
                vec![alert_button(
                    &label(DROP_TITLE, settings.drop_percent, settings.drop_enabled),
                    "alerts|drop",
                )],
                vec![alert_button(
                    &label(
                        EXTREME_TITLE,
                        settings.extreme_percent,
                        settings.extreme_enabled,
                    ),
                    "alerts|extreme",
                )],
                vec![alert_button("Диапазон цены", "alerts|price")],
            ];
            format!("<b>Настройки уведомлений</b>\n\n<b>{DROP_TITLE}</b>\n{DROP_SCOPE}\n\n<b>{EXTREME_TITLE}</b>\n{EXTREME_SCOPE}")
        }
    };
    (text, json!({"inline_keyboard": rows}))
}
pub fn source_note(project: &str) -> &'static str {
    if project.starts_with("samolet_") {
        "\nЦены с официального сайта Самолёта"
    } else if project.starts_with("mrgroup_") {
        "\nЦены с официального сайта MR Group"
    } else if project.starts_with("vesper_") {
        "\nСсылка на квартиру открывает её планировку"
    } else if project.starts_with("fsk_") {
        "\nЦены с официального сайта ФСК"
    } else {
        ""
    }
}
pub fn menu_text(block: &Block, sub: bool) -> String {
    let source = source_note(&block.slug);
    format!(
        "<b>{}</b>{source}\nПодписка {}",
        esc(&block.name),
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
            button("К списку ЖК", "list".into()),
            button("По цене", data("dump", &filter.rooms, &filter.finish)),
            button(
                "По отклонению от средней",
                data("dumpavg", &filter.rooms, &filter.finish),
            ),
        ],
        vec![
            button("Подписаться", format!("sub|{k}")),
            button("Отписаться", format!("unsub|{k}")),
            button(
                "Скачать Excel",
                data(
                    if cmd == "dumpavg" { "xlsxavg" } else { "xlsx" },
                    &filter.rooms,
                    &filter.finish,
                ),
            ),
        ],
    ];
    let finishes: BTreeSet<_> = listed
        .iter()
        .map(|f| (f.finish(), f.finish_display()))
        .collect();
    let rooms: BTreeSet<_> = listed.iter().map(|f| f.rooms).collect();
    let mut buttons = vec![];
    for (value, label) in finishes {
        let id = key(value);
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
            FOUR_OR_MORE_ROOMS => "4+ комн.".into(),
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
    (menu_text(block, sub), json!({"inline_keyboard":rows}))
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
    let mut detail = None;
    let menu_flats = if cmd == "info" {
        let Some((base, peers, options)) =
            store.inventory.detail(k, id.unwrap_or_default(), now)?
        else {
            return Ok(Reply {
                text: format!(
                    "No flats found with ID {} in complex {k}",
                    id.unwrap_or_default()
                ),
                ..Default::default()
            });
        };
        detail = Some((base, peers));
        options
    } else if cmd == "project" {
        store.inventory.menu_options(k, now)?
    } else {
        store.inventory.listed(k, now)?
    };
    let listed: Vec<_> = menu_flats.iter().collect();
    let subscribed = store
        .subscriptions()
        .iter()
        .any(|s| s.chat_id == chat && s.block_slug == k);
    let mut reply = Reply {
        menu: (!matches!(cmd, "xlsx" | "xlsxavg")).then(|| {
            menu(
                b,
                subscribed,
                if matches!(cmd, "project" | "info") {
                    "dump"
                } else {
                    cmd
                },
                &filter,
                &listed,
            )
        }),
        ..Reply::default()
    };
    if cmd == "project" {
        return Ok(reply);
    }
    if let Some((base, peers)) = detail {
        let f = &base;
        let mut lines = vec![
            format!(
                "info about flat #{} in complex {}",
                if f.source_id.is_empty() {
                    f.id.to_string()
                } else {
                    esc(&f.source_id)
                },
                esc(k)
            ),
            row(f, &store.env, now),
            "Price history".into(),
        ];
        if !f.listing_number.is_empty() {
            lines.insert(1, format!("Квартира №{}", esc(&f.listing_number)));
        }
        for pt in f.history() {
            lines.push(format!(
                "{} {} {}",
                esc(&pt.date),
                shown_price(pt.price, pt.kopecks),
                esc(&pt.status)
            ))
        }
        reply.photo = crate::chart::render(f, &peers)?;
        if reply.photo.is_empty() {
            lines.push("Not enough data for a price comparison".into())
        }
        reply.text = lines.join("\n");
        return Ok(reply);
    }
    let mut selected: Vec<_> = listed.into_iter().filter(|f| filter.matches(f)).collect();
    if matches!(cmd, "dumpavg" | "xlsxavg") {
        selected.sort_by(|a, b| {
            (a.price == 0)
                .cmp(&(b.price == 0))
                .then_with(|| a.deviation().total_cmp(&b.deviation()))
                .then(a.id.cmp(&b.id))
        })
    } else {
        selected.sort_by_key(|f| (f.price == 0, f.price, f.kopecks, f.id))
    }
    if matches!(cmd, "xlsx" | "xlsxavg") {
        return Ok(Reply {
            document: Some(crate::excel::export(k, &b.name, &selected)?),
            ..Reply::default()
        });
    }
    reply.text = if selected.is_empty() {
        if filter != Filter::default() {
            "По выбранным фильтрам квартир нет.".into()
        } else {
            format!("No known flats for complex {}", esc(k))
        }
    } else {
        let mut lines = vec![format!("{} flats in {}{}", selected.len(), esc(&b.name), source_note(k))];
        lines.extend(selected.into_iter().map(|f| row(f, &store.env, now)));
        lines.join("\n")
    };
    reply.pin = true;
    Ok(reply)
}
