"""Register project and alert settings commands in the Telegram menu."""
import argparse
import json
from pathlib import Path
from urllib.request import Request, urlopen


def sync(call):
    desired = [
        {'command': 'list', 'description': 'Выбрать жилой комплекс'},
        {'command': 'alerts', 'description': 'Настроить уведомления о снижении цены'},
    ]
    for language in ('', 'ru'):
        scope = {'language_code': language} if language else {}
        commands = call('getMyCommands', scope)
        if language and not commands:
            continue  # This locale already inherits the default menu.
        existing = {item['command'] for item in commands}
        missing = [item for item in desired if item['command'] not in existing]
        if missing:
            call('setMyCommands', dict(scope, commands=missing + commands))
        actual = {item['command'] for item in call('getMyCommands', scope)}
        assert all(item['command'] in actual for item in desired)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--token-file', required=True, type=Path)
    token = parser.parse_args().token_file.read_text().strip()

    def api(method, body):
        req = Request('https://api.telegram.org/bot' + token + '/' + method,
                      data=json.dumps(body).encode(), headers={'Content-Type': 'application/json'})
        with urlopen(req, timeout=15) as result:
            data = json.load(result)
        if not data['ok']:
            raise RuntimeError(method)
        return data['result']

    sync(api)
    print('/list and /alerts registered')
