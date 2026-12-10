use crate::{
    model::*,
    store::Store,
    view::{self, Filter, Reply},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use reqwest::blocking::{multipart, Client};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::mpsc::{sync_channel, SyncSender},
    thread,
    time::Duration,
};
#[derive(Clone)]
pub struct Telegram {
    wire: Wire,
    outgoing: SyncSender<(i64, Reply)>,
}
#[derive(Clone)]
pub struct Wire {
    client: Client,
    base: String,
}
impl std::ops::Deref for Telegram {
    type Target = Wire;
    fn deref(&self) -> &Self::Target {
        &self.wire
    }
}
impl Telegram {
    pub fn new(client: Client, token: &str) -> Self {
        let wire = Wire {
            client,
            base: format!("https://api.telegram.org/bot{token}/"),
        };
        let delivery = wire.clone();
        let (outgoing, queue) = sync_channel(64);
        thread::Builder::new()
            .name("telegram-send".into())
            .spawn(move || {
                for (chat, reply) in queue {
                    if let Err(e) = delivery.send_reply(chat, reply) {
                        crate::maintenance::log(&format!("send reply: {e}"))
                    }
                }
            })
            .expect("start Telegram delivery");
        Self { wire, outgoing }
    }
    pub fn reply(&self, chat: i64, r: Reply) -> Result<()> {
        self.outgoing
            .send((chat, r))
            .map_err(|_| anyhow!("Telegram delivery stopped"))
    }
}
impl Wire {
    pub fn api(&self, method: &str, body: &Value) -> Result<Value> {
        loop {
            let res = self
                .client
                .post(format!("{}{method}", self.base))
                .json(body)
                .send()
                .map_err(|e| e.without_url())?;
            let status = res.status();
            let r: Value = res.json().map_err(|e| e.without_url())?;
            if status.as_u16() == 429 {
                let wait = r["parameters"]["retry_after"].as_u64().unwrap_or(2);
                thread::sleep(Duration::from_secs(wait.max(1)));
                continue;
            }
            ensure!(
                r["ok"] == true,
                "Telegram {method} {status} {}",
                r["description"].as_str().unwrap_or("")
            );
            return Ok(r["result"].clone());
        }
    }

    pub fn register_alert_command(&self) -> Result<()> {
        sync_alert_command(|method, body| self.api(method, body))
    }

    pub fn upload(
        &self,
        chat: i64,
        method: &str,
        part: &str,
        name: &str,
        caption: &str,
        contents: impl Fn() -> Result<multipart::Part>,
    ) -> Result<Value> {
        loop {
            let f = multipart::Form::new()
                .text("chat_id", chat.to_string())
                .text("caption", caption.to_owned())
                .part(part.to_owned(), contents()?.file_name(name.to_owned()));
            let response = self
                .client
                .post(format!("{}{method}", self.base))
                .multipart(f)
                .send()
                .map_err(|e| e.without_url())?;
            let r: Value = response.json().map_err(|e| e.without_url())?;
            if r["error_code"] == 429 {
                thread::sleep(Duration::from_secs(
                    r["parameters"]["retry_after"].as_u64().unwrap_or(2).max(1),
                ));
                continue;
            }
            ensure!(r["ok"] == true, "Telegram {method}: {}", r["description"]);
            return Ok(r["result"].clone());
        }
    }
    fn send_reply(&self, chat: i64, r: Reply) -> Result<()> {
        let chunks = split(&r.text);
        let multiple = chunks.len() > 1;
        let mut pin = None;
        let mut pending = chunks;
        pending.reverse();
        let mut first = true;
        while let Some(chunk) = pending.pop() {
            let mut body = json!({"chat_id":chat, "text":chunk,
                "parse_mode":"HTML", "disable_web_page_preview":true});
            if pending.is_empty() {
                if let Some(markup) = &r.markup {
                    body["reply_markup"] = markup.clone();
                }
            }
            let response = self.api("sendMessage", &body);
            let m = match response {
                Err(e) if e.to_string().contains("ENTITIES_TOO_LONG") => {
                    let links = chunk.matches("<a ").count();
                    if links < 2 {
                        return Err(e);
                    }
                    let smaller = split_with_link_limit(&chunk, links.div_ceil(2));
                    if smaller.len() < 2 {
                        return Err(e);
                    }
                    pending.extend(smaller.into_iter().rev());
                    continue;
                }
                other => other?,
            };
            if first && r.pin && (multiple || !pending.is_empty()) {
                pin = m["message_id"].as_i64();
            }
            first = false;
        }
        if !r.photo.is_empty() {
            self.upload(
                chat,
                "sendPhoto",
                "photo",
                "prices.png",
                "Prices for similar apartments (two-week window)",
                || Ok(multipart::Part::bytes(r.photo.clone()).mime_str("image/png")?),
            )?;
        }
        if let Some(doc) = r.document {
            self.upload(
                chat,
                "sendDocument",
                "document",
                &doc.name,
                &doc.caption,
                || Ok(multipart::Part::file(doc.file.path())?.mime_str(crate::excel::MIME)?),
            )?;
        }
        if let Some(id) = pin {
            if let Err(e) = self.api(
                "pinChatMessage",
                &json!({"chat_id":chat,"message_id":id,"disable_notification":true}),
            ) {
                crate::maintenance::log(&format!("{e}"))
            }
        }
        if let Some((text, markup)) = r.menu {
            self.api(
                "sendMessage",
                &json!({"chat_id":chat,"text":text,"parse_mode":"HTML","reply_markup":markup}),
            )?;
        }
        Ok(())
    }
}

fn sync_alert_command(mut call: impl FnMut(&str, &Value) -> Result<Value>) -> Result<()> {
    let command = json!({
        "command": "alerts",
        "description": "Настроить уведомления о снижении цены",
    });
    for language in ["", "ru"] {
        let mut body = json!({"language_code": language});
        let mut existing = call("getMyCommands", &body)?;
        let commands = existing
            .as_array_mut()
            .context("missing Telegram commands")?;
        // An empty localized menu inherits the default commands.
        if (!language.is_empty() && commands.is_empty())
            || commands.iter().any(|entry| entry["command"] == "alerts")
        {
            continue;
        }
        commands.push(command.clone());
        body["commands"] = existing;
        call("setMyCommands", &body)?;
    }
    Ok(())
}
impl Telegram {
    pub fn poll(&self, store: &Store) -> Result<()> {
        let path = store
            .dir
            .join(format!("telegram_offset_{}.json", store.env));
        let mut offset: i64 = crate::store::optional(&path)?;
        loop {
            let updates=self.api("getUpdates",&json!({"offset":offset,"limit":100,"timeout":45,"allowed_updates":["message","callback_query"]}))?;
            for u in updates.as_array().context("missing updates")? {
                if let Err(e) = self.update(store, u) {
                    crate::maintenance::log(&format!("Telegram update: {e}"))
                }
                offset = u["update_id"].as_i64().context("missing update ID")? + 1;
                crate::store::write(&path, &offset)?;
            }
        }
    }
    fn update(&self, s: &Store, u: &Value) -> Result<()> {
        if let Some(cb) = u.get("callback_query") {
            let data = cb["data"].as_str().unwrap_or("");
            if data == "alerts" || data.starts_with("alerts|") {
                return self.alert_callback(s, cb, data);
            }
            self.api(
                "answerCallbackQuery",
                &json!({"callback_query_id":cb["id"]}),
            )
            .ok();
            let m = &cb["message"];
            let chat = m["chat"]["id"].as_i64().context("callback chat")?;
            if matches!(data, "list" | "search") {
                return self.reply(chat, command(s, chat, data, "", "", Filter::default())?);
            }
            let page = data
                .split_once('|')
                .and_then(|(cmd, n)| Some((cmd, n.parse::<usize>().ok()?)));
            let paged = match page {
                Some(("list", p)) => Some(view::picker(s, chat, p)?),
                Some(("find", p)) => {
                    let query = m["text"]
                        .as_str()
                        .and_then(|t| t.lines().next())
                        .and_then(|t| t.strip_prefix(view::SEARCH_TITLE))
                        .unwrap_or("");
                    Some(view::search(s, chat, query, p)?)
                }
                _ => None,
            };
            if let Some(reply) = paged {
                if let Some((text, markup)) = reply.menu {
                    if m["reply_markup"] != markup {
                        self.api("editMessageText",&json!({"chat_id":chat,"message_id":m["message_id"],"text":text,"parse_mode":"HTML","reply_markup":markup}))?;
                    }
                }
                return Ok(());
            }
            let a: Vec<_> = data.split('|').collect();
            if !matches!(a.len(), 2 | 4) {
                return Ok(());
            }
            let Some((k, b)) = s
                .blocks()?
                .into_iter()
                .flatten()
                .find(|(k, _)| view::key(k) == a[1])
            else {
                return self.reply(chat, command(s, chat, "list", "", "", Filter::default())?);
            };
            let filter = if a.len() == 4 {
                Filter {
                    rooms: a[2].into(),
                    finish: a[3].into(),
                }
            } else {
                legacy(&m["reply_markup"], a[1])
            };
            self.reply(chat, command(s, chat, a[0], &k, "", filter)?)?;
            if matches!(a[0], "sub" | "unsub") && m["reply_markup"].is_object() {
                let sub = s
                    .subscriptions()
                    .iter()
                    .any(|e| e.chat_id == chat && e.block_slug == k);
                let text = view::menu_text(&b, sub);
                let label = if sub {
                    "Подписка включена"
                } else {
                    "Подписка выключена"
                };
                if !m["text"].as_str().unwrap_or("").ends_with(label) {
                    self.api("editMessageText",&json!({"chat_id":chat,"message_id":m["message_id"],"text":text,"parse_mode":"HTML","reply_markup":m["reply_markup"]}))?;
                }
            }
            return Ok(());
        }
        let m = &u["message"];
        let Some(text) = m["text"].as_str() else {
            return Ok(());
        };
        let Some(line) = text.trim_start().strip_prefix('/') else {
            if m["chat"]["type"] == "private" && !text.trim().is_empty() {
                let chat = m["chat"]["id"].as_i64().context("missing chat")?;
                return self.reply(chat, view::search(s, chat, text, 0)?);
            }
            return Ok(());
        };
        let (cmd, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let (cmd, address) = cmd.split_once('@').unwrap_or((cmd, ""));
        if !address.is_empty() && !address.eq_ignore_ascii_case(view::bot(&s.env)) {
            return Ok(());
        }
        let cmd = if cmd == "start" && !args.trim().is_empty() {
            args.trim()
        } else {
            cmd
        };
        let (cmd, arg) = cmd.split_once('_').unwrap_or((cmd, args.trim()));
        if !matches!(
            cmd,
            "hello"
                | "start"
                | "list"
                | "search"
                | "map"
                | "alerts"
                | "project"
                | "dump"
                | "dumpavg"
                | "dumpinfo"
                | "info"
                | "sub"
                | "unsub"
        ) {
            return Ok(());
        }
        let chat = m["chat"]["id"].as_i64().context("missing chat")?;
        self.reply(
            chat,
            command(
                s,
                chat,
                cmd,
                arg,
                m["from"]["username"].as_str().unwrap_or(""),
                Filter::default(),
            )?,
        )
    }

    fn alert_callback(&self, s: &Store, cb: &Value, data: &str) -> Result<()> {
        let m = &cb["message"];
        let chat = m["chat"]["id"].as_i64().context("callback chat")?;
        let action = data.strip_prefix("alerts|").unwrap_or("");
        let open = action.strip_prefix("open|");
        let action = open.unwrap_or(action);
        let (section, value) = action
            .split_once('|')
            .map_or((action, None), |(section, value)| (section, Some(value)));
        let mut answer = json!({"callback_query_id":cb["id"]});
        if let Some(value) = value {
            let saved = s.set_alert_settings(chat, |settings| {
                match section {
                    "drop" | "extreme" => {
                        if let "on" | "off" = value {
                            let enabled = value == "on";
                            if section == "drop" {
                                settings.drop_enabled = enabled;
                            } else {
                                settings.extreme_enabled = enabled;
                            }
                            return true;
                        }
                        let Ok(percent) = value.parse::<u8>() else {
                            return false;
                        };
                        if !DROP_THRESHOLDS.contains(&percent) {
                            return false;
                        }
                        if section == "drop" {
                            settings.drop_percent = percent;
                        } else {
                            settings.extreme_percent = percent;
                        }
                    }
                    "min" | "max" => {
                        let Ok(limit) = value.parse::<u16>() else {
                            return false;
                        };
                        if limit != 0 && !PRICE_LIMITS.contains(&limit) {
                            return false;
                        }
                        if section == "min" {
                            settings.min_millions = limit;
                        } else {
                            settings.max_millions = limit;
                        }
                    }
                    _ => return false,
                }
                settings.max_millions == 0 || settings.min_millions <= settings.max_millions
            });
            let message = match &saved {
                Ok(true) => "Настройка сохранена",
                Ok(false) if matches!(section, "min" | "max") => {
                    "Нижняя граница должна быть меньше или равна верхней"
                }
                Ok(false) => "Допустимые пороги указаны на кнопках",
                Err(_) => "Не удалось сохранить настройку",
            };
            answer["text"] = message.into();
            self.api("answerCallbackQuery", &answer).ok();
            if !saved? {
                return Ok(());
            }
        } else {
            self.api("answerCallbackQuery", &answer).ok();
        }
        let (text, markup) = view::alert_menu(s.chat_alert_settings(chat), section);
        if data != "alerts" && open.is_none() {
            if m["reply_markup"] != markup {
                self.api(
                    "editMessageText",
                    &json!({"chat_id":chat,"message_id":m["message_id"],
                    "text":text,"parse_mode":"HTML","reply_markup":markup}),
                )?;
            }
            Ok(())
        } else {
            self.reply(
                chat,
                Reply {
                    menu: Some((text, markup)),
                    ..Default::default()
                },
            )
        }
    }
}
fn legacy(markup: &Value, key: &str) -> Filter {
    let Some(rows) = markup["inline_keyboard"].as_array() else {
        return Filter::default();
    };
    let parts = |i: usize| {
        rows.get(i)
            .and_then(|r| r.get(0))?
            .get("callback_data")?
            .as_str()
            .map(|s| s.split('|').collect::<Vec<_>>())
    };
    if rows.len() >= 4 {
        if let (Some(a), Some(b)) = (parts(2), parts(rows.len() - 1)) {
            if a.len() == 4 && b.len() == 4 && a[1] == key && b[1] == key {
                return Filter {
                    rooms: a[2].into(),
                    finish: b[3].into(),
                };
            }
        }
    }
    Filter::default()
}
pub fn command(
    s: &Store,
    chat: i64,
    cmd: &str,
    args: &str,
    name: &str,
    filter: Filter,
) -> Result<Reply> {
    let text = |t: String| {
        Ok(Reply {
            text: t,
            ..Default::default()
        })
    };
    if cmd == "hello" {
        return text(format!("Hello, {}!", view::esc(name)));
    }
    if cmd == "alerts" {
        return Ok(Reply {
            menu: Some(view::alert_menu(s.chat_alert_settings(chat), "")),
            ..Default::default()
        });
    }
    if cmd == "search" || (cmd == "list" && !args.trim().is_empty()) {
        return view::search(s, chat, args, 0);
    }
    if cmd == "map" {
        return Ok(Reply {
            menu: Some((
                "Карта жилых комплексов".into(),
                json!({"inline_keyboard":[[view::map_button(&s.env, chat)]]}),
            )),
            ..Default::default()
        });
    }
    if matches!(cmd, "start" | "list") {
        return view::picker(s, chat, 0);
    }
    let (raw, id) = if cmd == "info" {
        let (k, id) = args.rsplit_once('_').unwrap_or(("", args));
        (k, id.parse().ok())
    } else {
        (args, None)
    };
    let k = slug(raw);
    if k.is_empty() {
        return text(view::list(s, chat, cmd)?);
    }
    let Some((_, b)) = s.blocks()?.into_iter().flatten().find(|(key, _)| key == &k) else {
        return text(view::list(s, chat, cmd)?);
    };
    match cmd {
        "project" | "dump" | "dumpavg" | "dumpinfo" | "info" | "xlsx" | "xlsxavg" => {
            view::project(s, chat, &k, &b, cmd, filter, id)
        }
        "sub" | "unsub" => {
            let yes = cmd == "sub";
            let changed = s.subscribe(chat, &k, yes)?;
            let label = match (yes, changed) {
                (true, true) => "You are now subscribed to",
                (true, false) => "You are already subscribed to",
                (false, true) => "You were unsubscribed from",
                (false, false) => "You are not subscribed to",
            };
            text(format!(
                "{label} {}\n/{}_{}\n/dump_{}",
                view::esc(&b.name),
                if yes { "unsub" } else { "sub" },
                k,
                k
            ))
        }
        _ => bail!("unknown command"),
    }
}
// Scan only the HTML generated by this bot. A Telegram chunk is limited to 4096
// decoded characters and 100 links. Keep whole listing rows whenever possible.
pub fn split(input: &str) -> Vec<String> {
    split_with_link_limit(input, 100)
}
fn split_with_link_limit(mut input: &str, max_links: usize) -> Vec<String> {
    let mut out = vec![];
    let mut inherited: Vec<(&str, &str)> = vec![];
    while !input.is_empty() {
        let mut open = inherited.clone();
        let mut n = 0;
        let mut links = open.iter().filter(|(k, _)| *k == "a").count();
        let mut entity_bytes: usize = open.iter().map(|(_, tag)| tag.len() + 16).sum();
        let mut pos = 0;
        let mut newline = None;
        while pos < input.len() {
            let s = &input[pos..];
            if s.starts_with('<') {
                if let Some(end) = s.find('>') {
                    let tag = &s[..=end];
                    let name = tag[1..end]
                        .trim_start_matches('/')
                        .split_whitespace()
                        .next()
                        .unwrap_or("");
                    if matches!(name, "a" | "b") {
                        if tag.starts_with("</") {
                            open.pop();
                        } else {
                            if name == "a" {
                                // Telegram also bounds the serialized link metadata, separately
                                // from the visible text. Long developer URLs reach that limit first.
                                if links >= max_links
                                    || (links > 0 && entity_bytes + tag.len() + 16 > 7000)
                                {
                                    break;
                                }
                                entity_bytes += tag.len() + 16;
                                links += 1
                            }
                            open.push((name, tag));
                        }
                        pos += tag.len();
                        continue;
                    }
                }
            }
            if s.starts_with('\n') && open.is_empty() && pos > 0 {
                newline = Some(pos)
            }
            if n == 4096 {
                break;
            }
            let len = if s.starts_with('&') {
                s.find(';').filter(|v| *v <= 10).map(|v| v + 1).unwrap_or(1)
            } else {
                s.chars().next().unwrap().len_utf8()
            };
            pos += len;
            n += 1;
        }
        let mut chunk = inherited.iter().map(|(_, t)| *t).collect::<String>();
        if pos < input.len() {
            if let Some(i) = newline {
                chunk.push_str(&input[..i]);
                out.push(chunk);
                input = &input[i + 1..];
                inherited.clear();
                continue;
            }
        }
        chunk.push_str(&input[..pos]);
        for (name, _) in open.iter().rev() {
            chunk.push_str(&format!("</{name}>"))
        }
        out.push(chunk);
        input = &input[pos..];
        inherited = open;
    }
    out
}
pub fn token(env: &str) -> Result<String> {
    let s = std::env::var("TELEGRAM_BOT_TOKEN")
        .ok()
        .or_else(|| {
            let path = if env == "prod" {
                "bot.token"
            } else {
                "test-bot.token"
            };
            std::fs::read_to_string(Path::new(path)).ok()
        })
        .ok_or_else(|| anyhow!("missing Telegram token for {env}"))?;
    ensure!(!s.trim().is_empty(), "empty Telegram token");
    Ok(s.trim().to_owned())
}

// Drives real update handling and document uploads against a local Telegram API stub.
// deploy/check-catalog-menu.py supplies the temporary catalog and the loopback port.
#[cfg(test)]
#[test]
#[ignore = "run via deploy/check-catalog-menu.py with a populated staging database"]
fn replay_catalog_menus() -> Result<()> {
    let input = std::env::var("PIK_TEST_CATALOG_DIR")?;
    let port: u16 = std::env::var("PIK_TEST_TELEGRAM_PORT")?.parse()?;
    let tmp = tempfile::tempdir()?;
    let source = rusqlite::Connection::open_with_flags(
        Path::new(&input).join("flats_dev.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    source.backup("main", tmp.path().join("flats_dev.sqlite3"), None)?;
    let store = Store::open(tmp.path().into(), "dev".into())?;
    let (outgoing, replies) = sync_channel(2);
    let tg = Telegram {
        wire: Wire {
            client: Client::new(),
            base: format!("http://127.0.0.1:{port}/"),
        },
        outgoing,
    };
    loop {
        let update = tg.api("getUpdates", &json!({}))?;
        let Some(u) = update.get(0) else { break };
        tg.update(&store, u)?;
        for (chat, reply) in replies.try_iter() {
            tg.send_reply(chat, reply)?;
        }
    }
    Ok(())
}
