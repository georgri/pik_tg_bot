#!/bin/bash
# Yandex Browser must pass QRATOR from the host's IP.
# --headless=new exposes HeadlessChrome unless the Yandex UA is set explicitly;
# QRATOR rejects that UA, so keep this override.
PROFILE=/opt/samolet/yb-profile2
UA='Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/154.0.0.0 YaBrowser/26.11.0.0 Safari/537.36'
pkill -f "$PROFILE" 2>/dev/null || true
sleep 1
exec /usr/bin/yandex-browser --user-data-dir="$PROFILE" --remote-debugging-port=9334 \
  --headless=new --no-sandbox --disable-gpu --disable-software-rasterizer \
  --no-first-run --no-default-browser-check --disable-background-networking --disable-sync \
  --window-size=1280,900 --user-agent="$UA" about:blank
