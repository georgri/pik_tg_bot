# pik_tg_bot
Bot to check real estate developer's new offers

# What it's intended to do
- Pull info from developer's website https://www.pik.ru/ for preset projects.
- Check if there are new flats
- Output new flats to telegram bot's channel
- Save new information to a local file

## A101 apartment feed (first stage)

Run from the repository root with Go 1.21+:

```sh
go run ./cmd -a101-snapshot data/a101.json
```

This one-shot command reads A101's public Yandex XML feed, keeps a separate
snapshot, and emits a JSON report. The initial run establishes a baseline
rather than reporting all current offers as new. Later runs report newly
observed IDs and price changes in rubles. An absent offer is not evidence that
it sold. A failed, incomplete, or older feed does not replace the saved
snapshot. Use a single process per snapshot path. This mode does not contact
Telegram or change the default PIK polling behavior.
