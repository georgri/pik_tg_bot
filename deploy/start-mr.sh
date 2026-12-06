#!/bin/bash
export DISPLAY=:94
PROFILE=/opt/mr/ams3-profile
pkill -f "$PROFILE" 2>/dev/null || true
pkill -f "Xvfb :94" 2>/dev/null || true
sleep 1
Xvfb :94 -screen 0 1280x900x24 -ac +extension GLX +render -noreset &
sleep 2
exec /usr/bin/yandex-browser --user-data-dir="$PROFILE" --remote-debugging-port=9344 --no-sandbox --disable-dev-shm-usage --no-first-run --no-default-browser-check --disable-background-networking --disable-sync --window-size=1280,900 about:blank
