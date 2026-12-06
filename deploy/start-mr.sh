#!/bin/bash
export DISPLAY=:95
pkill -f "mr-ams5-profile2" 2>/dev/null || true
pkill -f "Xvfb :95" 2>/dev/null || true
sleep 1
Xvfb :95 -screen 0 1280x900x24 -ac +extension GLX +render -noreset &
sleep 2
exec /usr/bin/yandex-browser --user-data-dir=/opt/mr/mr-ams5-profile2 --remote-debugging-port=9342 --no-sandbox --no-first-run --no-default-browser-check --disable-background-networking --disable-sync --window-size=1280,900 about:blank
