The file pik-tg-bot.service should go into Ubuntu directory /lib/systemd/system/

To start service automatically:
sudo systemctl enable pik-tg-bot

To start service:
sudo service pik-tg-bot start

to restart service:
sudo service pik-tg-bot restart

To monitor service:
sudo journalctl -xefu pik-tg-bot

### Developer catalogs

The daemon polls the public apartment APIs on granelle.ru, level.ru, newsite.etalongroup.ru,
donstroy.moscow, sreda.ru, sezar-group.ru, stone.ru and realty.vespermoscow.com. Each source starts its next scan 60 seconds after the preceding
scan finishes. MR Group uses the official catalog published by the trusted browser collector
described below. Lots carry a stable
agency ID and apartment number. The bot publishes a complete source snapshot in one SQLite transaction.
Failed scans keep the last published inventory. The first import establishes the
price history and subsequent imports use the same subscription alerts as PIK and A101.

To check a source independently, use a separate data directory:

```sh
./pik_tg_bot-app --envtype dev --data /tmp/pik-catalog-check --refresh-catalog etalon
```

The other source names are `granel`, `level`, `donstroy`, `sreda`, `mrgroup`, `samolet`,
`sezar`, `stone` and `vesper`. The built-in project
directory includes completed projects. Live offers automatically add newly listed projects.

To replay the Telegram menus and verify the corresponding Excel files for every active
project, populate the sources to check in the same dev directory. Build the Rust test
executable with `cargo test --release --no-run` and pass its printed path and the dev
data directory to `python3 deploy/check-catalog-menu.py`. The replay uses a loopback
Telegram API and a private copy of the inventory.

### Sezar Group, STONE and Vesper

Sezar uses the paginated `/api/flats/` catalog and the public lot article for the card URL.
STONE uses `/api/lots` with `filter[direction]=2` and `filter[status]=1` for residential lots on sale.
Both track history by the published lot UUID. Vesper loads open project IDs from `getProjects`
and passes them to the paginated `getObjects` endpoint. Its history follows `ob_id`. Telegram and Excel
link to the plan supplied for each available apartment, serviced apartment or penthouse.

### Samolet

The bot reads the official Samolet Moscow apartment catalog from the local browser
collector at `/var/lib/pik-samolet/catalog.json`. All free Moscow apartments come from
`https://samolet.ru/backend/api/v3/flats/`, with their official card links, prices, areas,
floors and project IDs. The old `ansap` Samolet feed is no longer used.

The site is protected by QRATOR. A real Yandex Browser 26.11 runs headless with CDP on `127.0.0.1:9334`
(`yb-samolet.service`, `deploy/start-yb.sh`). It must be launched without automation flags,
so `navigator.webdriver` stays false, and with an explicit Yandex user agent: `--headless=new`
otherwise reports `HeadlessChrome`, which QRATOR rejects. Xvfb is not required. Every 25 minutes `samolet-collect.timer` runs
`deploy/samolet-collect.mjs`, refreshes the session through CDP, pages through the API and
atomically replaces `/var/lib/pik-samolet/catalog.json`. The bot reads that file directly,
so neither nginx nor a second host is required. A snapshot older than three hours,
incomplete or containing duplicate IDs is rejected, and the bot keeps the last good
inventory. The Russian server's browser and collector were used during bring-up and are
disabled; the legacy `pik-samolet-links` sitemap mirror may stay there but is no longer
used for prices.

### MR Group

The bot reads the official MR Group catalog from `/var/lib/pik-samolet/mrgroup.json` on the bot
host. Apartments come from `https://www.mr-group.ru/api/realty/objects?category=flats` with their
unique card links `https://www.mr-group.ru/catalog/apartments/<code>/`, the effective discounted
price (the base price is kept in `old_price`), area, rooms, floor, building and project.

Servicepipe protects the site and only allows a real desktop browser; after one manual captcha it
remembers the device. A headed Yandex Browser runs under Xvfb on the bot host with CDP on
`127.0.0.1:9344` (`mr-ams3-browser.service`, `deploy/start-mr.sh`). A headless browser is rejected
even after the device is trusted, so the headed browser must stay running. The first visit, and any
new Servicepipe captcha, is solved once through x11vnc on display `:94`. Every 25 minutes
`mr-collect.timer` runs `deploy/mr-collect.mjs`, which pages through the API in six `limit=1000`
requests and atomically replaces `/var/lib/pik-samolet/mrgroup.json` on the bot host. A snapshot older than three hours, incomplete, or containing duplicate IDs is
rejected, and the bot keeps the last good inventory.

### Project selection

In a private chat, send a project name or part of it. Groups can use `/search Шагал`.
The project directory also accepts a query such as `/list парк`. Both the directory
and `/map` link to the public map. A map pin opens the same Telegram project menu.

On ams3 serve `web/map/` at `https://185.157.214.216/pik-map/` and install the
`pik-project-map.service` and `.timer` units. Run the service once before enabling
the timer. The builder reads public project names and verified developer coordinates
and atomically replaces `projects.json`. Projects without a verified location
can be selected by name. Leaflet and its clustering plugin are served locally.

Private-chat map buttons launch a Telegram Mini App. Group buttons use the same
HTTPS map in a browser. The daemon registers `/alerts` in the Telegram command menu
at startup. To synchronize `/list` and `/alerts` manually, run
`python3 deploy/sync-telegram-menu.py --token-file bot.token`.

For projects missing from developer feeds, the map builder reads
`assets/project-locations.csv`. Each row includes a source for the coordinates.
An area-level location is labelled as approximate in the popup.

Install `pik-map-availability.service` and `pik-map-availability.timer` alongside
the map units. Run the service before publishing the web page, then enable the
timer. It writes `availability.json` every minute from the inventory using the
same availability window as /dump. New map sessions initially show only projects
with listings. Clearing the checkbox includes projects with no current listings.
