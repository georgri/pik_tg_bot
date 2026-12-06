#!/bin/bash
export DISPLAY=:99
pkill -f "yb-profile2" 2>/dev/null || true
pkill -f "Xvfb :99" 2>/dev/null || true
sleep 1
Xvfb :99 -screen 0 1280x900x24 -ac &
sleep 2
exec /usr/bin/yandex-browser --user-data-dir=/opt/samolet/yb-profile2 --remote-debugging-port=9334 --no-sandbox --disable-gpu --disable-software-rasterizer --no-first-run --no-default-browser-check --disable-background-networking --disable-sync --window-size=1280,900 about:blank
