# pik_tg_bot
Bot to check real estate developer's new offers

# What it's intended to do
- Pull info from developer's website https://www.pik.ru/ for preset projects.
- Check if there are new flats
- Output new flats to telegram bot's channel
- Save new information to a local file

## Running the Telegram bot

Build the Rust daemon with `make build` (Rust 1.88+). From the repository
root, start `./pik_tg_bot-app -envtype prod`. The process reads `bot.token`,
the existing `data/` inventories, price histories and chat subscriptions.
Testing uses `test-bot.token` or `TELEGRAM_BOT_TOKEN`.
The systemd working directory and executable name are the same as before.
Run `cargo test --locked` for the offline tests. To validate a copy of the
production data, use `./pik_tg_bot-app -envtype prod --data DIR --check-data`.

## A101 in Telegram

The bot checks the A101 apartment feed once per minute. In `/list` and the
`/dump` picker, A101 projects follow PIK projects. Select a project or use
`/dump_a101_<project-id>`. The same project key works for `/dumpavg`,
`/dumpinfo`, subscriptions and apartment history. Listing links open the
developer’s apartment page.

The daemon saves project inventories and price histories atomically in
`data/a101_catalog_<env>.json`. Its first import seeds matching production
prices from an existing `data/a101.json`. Subsequent imports use the same
new-listing and price-drop rules as PIK. Listings that disappear age out of
dumps while their history stays available by ID.

## One-shot A101 snapshot

Run from the repository root after building the daemon:

```sh
./pik_tg_bot-app -a101-snapshot data/a101.json
```

This one-shot command reads A101's public Yandex XML feed, keeps a separate
snapshot, and emits a JSON report. The initial run establishes a baseline
rather than reporting all current offers as new. Later runs report newly
observed IDs and price changes in rubles. An absent offer is not evidence that
it sold. A failed, incomplete, or older feed does not replace the saved
snapshot. Use a single process per snapshot path. This mode does not contact
Telegram or change the default PIK polling behavior.
