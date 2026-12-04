The file pik-tg-bot.service should go into Ubuntu directory /lib/systemd/system/

To start service automatically:
sudo systemctl enable pik-tg-bot

To start service:
sudo service pik-tg-bot start

to restart service:
sudo service pik-tg-bot restart

To monitor service:
sudo journalctl -xefu pik-tg-bot

### Samolet

On the Russian server the collector fetches the official Moscow and Moscow
Oblast apartment selection. Build it with
`go build -o samolet-source ./cmd/samolet-source` and install the binary in
`/usr/local/libexec/pik-samolet-source`. Install `pik-samolet-source.service`
with `SAMOLET_SOURCE_IP` set to the local Russian IPv4 in its environment.
The service writes `/var/lib/pik-samolet/catalog.json` atomically after a
complete fetch. It retries in 20 minutes, or in six hours after HTTP 401/403.

Serve this single file over the existing HTTPS listener with an exact nginx
location, allow the bot server's address, deny other clients, and allow only
GET and HEAD. The file is owned and read by the web worker account.
Set `SAMOLET_SNAPSHOT_URL` in the bot service to this HTTPS URL. The bot
imports the snapshot every 20 minutes and preserves project and price history
in `data/samolet_catalog_prod.json`. Until the first successful collection,
the static location returns 404 and the bot reports that it is waiting.
