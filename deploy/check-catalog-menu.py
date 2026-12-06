"""Replay the bot's Telegram menus against a disposable copy of a live dev catalog.

Usage: python3 deploy/check-catalog-menu.py /path/to/rust-test-binary /path/to/dev-data
The HTTP server only listens on loopback. No Telegram credentials are used.
"""
import base64
import hashlib
import io
import json
import os
import re
import sqlite3
import subprocess
import sys
import threading
from decimal import Decimal
from email import policy
from email.parser import BytesParser
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from xml.etree import ElementTree as ET
from zipfile import ZipFile


def key(text):
    return base64.urlsafe_b64encode(hashlib.sha256(text.encode()).digest()[:12]).decode()


def button(markup, label=None, callback=None):
    for row in markup['inline_keyboard']:
        for b in row:
            if b['text'] == label or (callback is not None and b.get('callback_data') == callback):
                return b
    raise AssertionError((label, callback, markup))


def menu(events):
    msg, = [v for method, v in events if method in ('sendMessage', 'editMessageText') and 'reply_markup' in v]
    return msg['text'], msg['reply_markup']


def message(text):
    return {'message': {'chat': {'id': 42}, 'text': text}}


def press(markup, **which):
    b = button(markup, **which)
    assert len(b['callback_data'].encode()) <= 64
    return {'callback_query': {'id': 'test', 'data': b['callback_data'],
                               'message': {'message_id': 7, 'chat': {'id': 42}, 'reply_markup': markup}}}


def dump(events, project):
    text = '\n'.join(v['text'] for method, v in events if method == 'sendMessage' and 'reply_markup' not in v)
    ids = list(map(int, re.findall(r'\?start=info_' + re.escape(project) + r'_(\d+)', text)))
    assert ids and len(ids) == len(set(ids)) and text.startswith(f'{len(ids)} flats in ')
    return ids


def check_excel(events, flats, order):
    document, = [body for method, body in events if method == 'sendDocument']
    mime = BytesParser(policy=policy.default).parsebytes(document)
    parts = {p.get_param('name', header='content-disposition'): p for p in mime.iter_parts()}
    assert parts['document'].get_filename().endswith('.xlsx')
    assert parts['caption'].get_payload(decode=True).decode('utf-8').strip().endswith(f'— {len(order)}')
    with ZipFile(io.BytesIO(parts['document'].get_payload(decode=True))) as book:
        assert book.testzip() is None
        sheet = ET.fromstring(book.read('xl/worksheets/sheet1.xml'))
        rels = 'xl/worksheets/_rels/sheet1.xml.rels'
        relationships = {r.attrib['Id']: r.attrib['Target'] for r in
                         (ET.fromstring(book.read(rels)) if rels in book.namelist() else [])}
        links = {}
        for element in sheet.findall('{*}hyperlinks/{*}hyperlink'):
            target = relationships[next(v for k, v in element.attrib.items() if k.endswith('}id'))]
            if location := element.get('location'):
                target += '#' + location
            links[element.attrib['ref']] = target
        rows = sheet.findall('{*}sheetData/{*}row')
        assert len(rows) == len(order) + 1 and len(links) == len(order)
        for n, (row, flat_id) in enumerate(zip(rows[1:], order), 2):
            cols = {cell.get('r').rstrip('0123456789'): cell for cell in row}
            f = flats[flat_id]
            assert cols['A'].findtext('.//{*}t') == (f.get('sourceId') or str(flat_id))
            if f.get('listingNumber'):
                assert cols['O'].findtext('.//{*}t') == f['listingNumber']
            price = cols['G'].findtext('{*}v') if 'G' in cols else None
            expected = Decimal(f['price']) + Decimal(f.get('kopecks', 0)) / 100
            assert (Decimal(price) if price is not None else None) == (expected or None)
            assert links[f'M{n}'] == f['listingUrl'], (f['blockSlug'], flat_id, links[f'M{n}'], f['listingUrl'])


def scenario(data):
    db = sqlite3.connect((data / 'flats_dev.sqlite3').as_uri() + '?mode=ro', uri=True)
    db.execute('BEGIN')
    names = {'granel': 'Гранель', 'level': 'Level Group', 'etalon': 'Эталон', 'donstroy': 'Донстрой'}
    projects = db.execute("SELECT source, key FROM projects JOIN feed USING(source) ORDER BY source, key").fetchall()
    names.update(sreda='Среда', mrgroup='MR Group', samolet='Самолёт', sezar='Сезар Групп', stone='STONE', vesper='Vesper')
    assert any(source in names for source, _ in projects), 'empty dev catalog'
    if ('donstroy', 'donstroy_sobytie') in projects:
        query = message('ЖК событ')
        query['message']['chat']['type'] = 'private'
        _, matches = menu((yield query))
        target = 'project|' + key('donstroy_sobytie')
        assert 'Донстрой' in button(matches, callback=target)['text']
        _, project_menu = menu((yield press(matches, callback=target)))
        assert button(project_menu, label='По цене')['callback_data'].startswith('dump|')
        _, matches = menu((yield message('/search Шагал')))
        assert button(matches, callback='project|' + key('etalon_msk_shagal'))
        title, matches = menu((yield message('/list ПИК')))
        next_page = press(matches, label='Дальше ›')
        next_page['callback_query']['message']['text'] = re.sub('<[^>]+>', '', title)
        title, _ = menu((yield next_page))
        assert 'Страница 2' in title
        _, m = menu((yield message('/map')))
        assert m['inline_keyboard'][0][0]['web_app']['url'].startswith('https://')
    for source, project in projects:
        if source not in names:
            continue
        developer = names[source]
        flats = {i: json.loads(body) for i, body in db.execute(
            """SELECT f.id,f.body FROM flats f JOIN seen s USING(project,id)
               JOIN projects p ON p.key=f.project JOIN feed ON feed.source=p.source
               WHERE f.project=? AND s.observed=feed.imported""", (project,))}
        handle = 'project|' + key(project)
        def project_page():
            _, first = menu((yield message('/list')))
            title, page = menu((yield press(first, label=developer)))
            while not any(b.get('callback_data') == handle for row in page['inline_keyboard'] for b in row):
                title, page = menu((yield press(page, label='Дальше ›')))
                assert developer in title, project
            return page
        picker = yield from project_page()
        assert button(picker, callback=handle)['text'].startswith('▫️')
        title, project_menu = menu((yield press(picker, callback=handle)))
        assert 'Подписка выключена' in title
        if source == 'mrgroup':
            assert 'Источник цен — агентство САП' in title
        elif source == 'samolet':
            assert 'Цены САП' in title
            assert all(f['listingUrl'].startswith('https://samolet.ru/project/')
                       and f['listingUrl'].endswith(f'/flats/{i}/') for i, f in flats.items())
        if source == 'vesper':
            assert 'планировку' in title
        if not flats:
            assert 'нет квартир' in button(picker, callback=handle)['text']
            events = yield press(project_menu, label='По цене')
            assert any('No known flats' in v.get('text', '') for _, v in events if isinstance(v, dict))
            check_excel((yield press(project_menu, label='Скачать Excel')), flats, [])
            continue
        yield press(project_menu, label='Подписаться')
        picker = yield from project_page()
        assert button(picker, callback=handle)['text'].startswith('✅')
        title, project_menu = menu((yield press(picker, callback=handle)))
        assert 'Подписка включена' in title
        full = yield message('/dump_' + project)
        order = dump(full, project)
        assert set(order) == set(flats)
        _, keyboard = menu(full)
        check_excel((yield press(keyboard, label='Скачать Excel')), flats, order)

        # Select a room count and a finish actually present in this project's inventory.
        first = flats[order[0]]
        room, finish = str(first['rooms']), re.sub(r' отделка$', '', first['finishLabel'])
        token = key(project)
        _, rooms_menu = menu((yield press(keyboard, callback=f'dump|{token}|{room}|')))
        filtered = yield press(rooms_menu, callback=f'dump|{token}|{room}|{key(finish)}')
        expected = {i for i,f in flats.items() if str(f['rooms']) == room
                    and re.sub(r' отделка$', '', f['finishLabel']) == finish}
        filtered_ids = dump(filtered, project)
        assert set(filtered_ids) == expected
        _, filters = menu(filtered)
        sorted_events = yield press(filters, label='По отклонению от средней')
        sorted_ids = dump(sorted_events, project)
        assert set(sorted_ids) == expected
        _, filters = menu(sorted_events)
        check_excel((yield press(filters, label='Скачать Excel')), flats, sorted_ids)
        assert set(dump((yield press(filters, label='По цене')), project)) == expected
        info = yield message(f'/start info_{project}_{order[0]}')
        assert any('Price history' in v.get('text','') for _,v in info if isinstance(v,dict))
        yield press(project_menu, label='Отписаться')
        picker = yield from project_page()
        assert button(picker, callback=handle)['text'].startswith('▫️')
        print(f'{project}: {len(order)} total, {len(expected)} filtered, menus, history, subscription and both Excel files OK', flush=True)


def main():
    exe, data = map(lambda s: Path(s).resolve(), sys.argv[1:])
    steps = scenario(data)
    events, errors = [], []
    started = False

    class API(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            nonlocal started
            method = self.path.strip('/')
            body = self.rfile.read(int(self.headers['Content-Length']))
            # Reproduce Telegram rejecting oversized hyperlink metadata. The
            # failed chunk must be retried without losing or duplicating flats.
            if method == 'sendMessage':
                text = json.loads(body).get('text', '')
                if 'info_donstroy_sobytie_' in text and sum(len(tag.encode()) for tag in re.findall(r'<a [^>]+>',text)) > 3600:
                    response = b'{"ok":false,"error_code":400,"description":"Bad Request: ENTITIES_TOO_LONG"}'
                    self.send_response(400)
                    self.send_header('Content-Length', str(len(response)))
                    self.end_headers()
                    self.wfile.write(response)
                    return
            result = {'message_id': 7}
            try:
                if method == 'getUpdates':
                    update = steps.send(events if started else None)
                    started = True
                    events.clear()
                    result = [update]
                elif self.headers.get_content_type() == 'multipart/form-data':
                    if method == 'sendDocument':
                        events.append((method, b'Content-Type: ' + self.headers['Content-Type'].encode() + b'\r\n\r\n' + body))
                else:
                    events.append((method, json.loads(body)))
            except StopIteration:
                result = []
            except Exception as exc:
                errors.append(exc)
                result = []
            response = json.dumps({'ok': True, 'result': result}).encode()
            self.send_response(200)
            self.send_header('Content-Length', str(len(response)))
            self.end_headers()
            self.wfile.write(response)

    with HTTPServer(('127.0.0.1', 0), API) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        subprocess.run([str(exe), '--ignored', '--exact', 'telegram::replay_catalog_menus'],
                       env=dict(os.environ, PIK_TEST_TELEGRAM_PORT=str(server.server_port),
                                PIK_TEST_CATALOG_DIR=str(data)), check=True, timeout=180)
        server.shutdown()
    if errors:
        raise errors[0]
    assert started and steps.gi_frame is None


if __name__ == '__main__':
    main()
