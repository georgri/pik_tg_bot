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

Scheduled catalog collection is disabled. The source investigation is tracked
in [issue #67](https://github.com/georgri/pik_tg_bot/issues/67).
