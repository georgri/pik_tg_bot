"""Register /list in Telegram while preserving the bot's existing menu commands."""
import argparse
import json
from pathlib import Path
from urllib.request import Request, urlopen


def sync(call):
    for language in ('', 'ru'):
        scope = {'language_code': language} if language else {}
        commands = call('getMyCommands', scope)
        if language and not commands:
            continue  # This locale already inherits the default menu.
        if not any(item['command'] == 'list' for item in commands):
            commands.insert(0, {'command': 'list', 'description': 'Выбрать жилой комплекс'})
            call('setMyCommands', dict(scope, commands=commands))
        assert any(item['command'] == 'list' for item in call('getMyCommands', scope))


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
    print('/list registered')
