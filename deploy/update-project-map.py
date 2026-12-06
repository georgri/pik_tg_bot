"""Build the public project map from the bot's catalog and developer coordinates."""
import argparse
import concurrent.futures
import csv
import gzip
import hashlib
import json
import logging
import math
import os
import re
import sqlite3
import tempfile
from collections import defaultdict
from pathlib import Path
from statistics import median
from urllib.parse import urlsplit
from urllib.request import Request, urlopen
from xml.etree import ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
DEVS = {'pik':'ПИК', 'a101':'А101', 'granel':'Гранель', 'level':'Level Group', 'etalon':'Эталон', 'donstroy':'Донстрой', 'sreda':'Среда', 'mrgroup':'MR Group', 'samolet':'Самолёт', 'sezar':'Сезар Групп', 'stone':'STONE', 'vesper':'Vesper'}


def slug(source, path):
    key = path.lower().replace('/', '_').replace('-', '_')
    if not re.fullmatch('[a-z0-9_]{1,29}', key):
        key = '%016x' % (int.from_bytes(hashlib.sha256(path.encode()).digest()[:8], 'big') & (2**63-1))
    return source + '_' + key


def fetch(url, decode):
    req = Request(url, headers={'User-Agent':'pik-tg-bot/project-map', 'Accept-Encoding':'gzip'})
    with urlopen(req, timeout=25) as response:
        stream = gzip.GzipFile(fileobj=response) if response.headers.get('Content-Encoding') == 'gzip' else response
        return decode(stream)


def nuxt(url):
    html = fetch(url, lambda f: f.read().decode())
    m = re.search(r'<script[^>]*id="__NUXT_DATA__"[^>]*>(.*?)</script>', html, re.S)
    if not m:
        raise ValueError('missing project data')
    return json.loads(m[1])


def pik(block_id):
    url = f'https://api.pik.ru/v2/flat?block_id={block_id}&types=1&page=1'
    def read_project(stream):
        # The project precedes several MB of apartment plans in this response.
        head = stream.read(16384)
        m = re.match(rb'\s*\{\s*"block"\s*:\s*', head)
        if m:
            try:
                return json.JSONDecoder().raw_decode(head[m.end():].decode('utf-8','ignore'))[0]
            except ValueError:
                pass
        return json.loads(head + stream.read()).get('block') or {}
    b = fetch(url, read_project)
    if b and b.get('id') == block_id:
        return b.get('latitude'), b.get('longitude'), url


def granel(path):
    url = f'https://granelle.ru/objects/{path}/'
    html = fetch(url, lambda f: f.read().decode())
    for item in re.findall(r'<script[^>]*type="application/ld\+json"[^>]*>(.*?)</script>',html,re.S):
        doc = json.loads(item)
        for obj in doc.get('@graph', [doc]):
            if 'ApartmentComplex' in obj.get('@type', []) and obj.get('geo'):
                return obj['geo'].get('latitude'), obj['geo'].get('longitude'), url


def agency_point(url):
    path = urlsplit(url).path
    if urlsplit(url).netloc != 'ansap.ru' or not re.fullmatch('/gk/[a-z0-9-]+', path):
        raise ValueError('invalid САП project URL')
    html = fetch(url, lambda f: f.read().decode())
    data = json.JSONDecoder().raw_decode(html.split('window.__ANSAP_DATA__=', 1)[1])[0][path]['data']
    if data['developer'] in ('MR Group', 'ГК Самолет. Москва'):
        return data['map']['lat'], data['map']['lng'], url


def directory(source, url):
    rows = []
    if source == 'a101':
        points = defaultdict(set)
        def read_feed(stream):
            for _, item in ET.iterparse(stream):
                if item.tag.rsplit('}',1)[-1] != 'offer':
                    continue
                key = item.findtext('{*}yandex-building-id')
                loc = item.find('{*}location')
                if key and loc is not None and loc.findtext('{*}latitude') and loc.findtext('{*}longitude'):
                    points['a101_'+key].add((float(loc.findtext('{*}latitude')),float(loc.findtext('{*}longitude'))))
                item.clear()
        fetch(url,read_feed)
        for key, pts in points.items():
            center = tuple(median(a) for a in zip(*pts))
            lat,lon = min(pts,key=lambda p:(p[0]-center[0])**2+(p[1]-center[1])**2)
            rows.append((key,lat,lon))
    elif source == 'stone':
        for project in fetch(url, json.load):
            geo = project.get('geo') or {}
            if project.get('strapi_slug') and geo.get('lat') and geo.get('long'):
                rows.append((slug(source, project['strapi_slug']), geo['lat'], geo['long']))
    elif source == 'sreda':
        for p in fetch(url, json.load)['data']:
            rows.append((slug(source, str(p['id'])), p['latitude'], p['longitude']))
    elif source == 'donstroy':
        for obj in fetch(url,json.load)['objects']:
            path = urlsplit(obj['link']).path.strip('/').split('/')
            if len(path)==2 and path[0]=='objects':
                # The luxury landing page has several projects. Only its explicitly named pin applies.
                key = 'new-star' if path[1]=='luxury' and obj['name']=='Расплетина, 14' else path[1]
                rows.append((slug(source,key),*obj['coords']))
    else:
        a = nuxt(url)
        for obj in a:
            if not isinstance(obj,dict):
                continue
            if source=='sezar' and {'slug','coords','flat_count','name'} <= obj.keys():
                coords = a[obj['coords']]
                if isinstance(coords, str) and coords.count(',') == 1:
                    rows.append((slug(source, a[obj['slug']]), *coords.split(',')))
            if source=='level' and {'coords','slug','name','city','metro'} <= obj.keys():
                coords = a[obj['coords']]
                if isinstance(coords,str) and coords.count(',')==1:
                    rows.append((slug(source,a[obj['slug']]),*coords.split(',')))
            if source=='etalon' and {'lat','lng','links','name','loc'} <= obj.keys():
                links=a[obj['links']]
                if 'object' not in links: continue
                path=a[links['object']].strip('/').split('/')
                if len(path)==3 and path[1]=='object':
                    rows.append((slug(source,path[0]+'/'+path[2]),a[obj['lat']],a[obj['lng']]))
    return [(key,lat,lon,url) for key,lat,lon in rows]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data',type=Path,required=True)
    parser.add_argument('--output',type=Path,required=True)
    parser.add_argument('--env',choices=('dev','prod','test'),default='prod')
    args=parser.parse_args()
    db=sqlite3.connect((args.data/f'flats_{args.env}.sqlite3').resolve().as_uri()+'?mode=ro',uri=True)
    catalog = {k:(s,n) for k,s,n in db.execute('SELECT key,source,name FROM projects') if s in DEVS and s!='pik'}
    blocks=json.loads((ROOT/'assets/pik-projects.json').read_text())
    if (args.data/'blocks.json').exists():
        blocks+=json.loads((args.data/'blocks.json').read_text())
    pik_ids={}
    for b in blocks:
        path=b['slug'].strip('/')
        if path:
            k=path.split('/',1)[-1].replace('/','__').replace('-','_')
            pik_ids[k]=b['id']
            catalog[k]=('pik',b['name'])
    prior = json.loads(args.output.read_text())['projects'] if args.output.exists() else []
    points={p['key']:p for p in prior if p['key'] in catalog and 'lat' in p and 'locationKind' not in p}
    def add(key,lat,lon,url):
        if key not in catalog or lat is None or lon is None:return
        lat,lon=float(lat),float(lon)
        if not (math.isfinite(lat) and math.isfinite(lon) and 40<=lat<=80 and 19<=lon<180):return
        points[key]={'lat':round(lat,6),'lon':round(lon,6),'source':url}
    directory_urls={'a101':['https://cdn.a101.ru/feeds/yandex/'],
        'sreda':['https://sreda.ru/api/block/search'],
        'sezar':['https://sezar-group.ru/flats'],
        'stone':['https://stone.ru/api/projects'],
        'donstroy':['https://donstroy.moscow/api/v1/livingobjects/map_objects_points/'],
        'level':['https://level.ru/projects/','https://level.ru/spb/','https://level.ru/nn/','https://level.ru/company/'],
        'etalon':[f'https://etalongroup.ru/{city}/object/' for city in ('msk','spb','ekb','kzn','nsk','omsk','tmn','khb','kld')]}
    gr_paths={slug('granel',path):path for dev,path,_ in json.loads((ROOT/'assets/developer-projects.json').read_text()) if dev=='granel'}
    for key, url in db.execute("""SELECT f.project, json_extract(f.body,'$.listingUrl') FROM projects p
        JOIN flats f ON f.project=p.key WHERE p.source='granel' GROUP BY f.project"""):
        path=urlsplit(url).path.strip('/').split('/')
        if len(path)==3 and path[0]=='flats' and slug('granel',path[1])==key: gr_paths[key]=path[1]
    agency_urls = dict(db.execute("""SELECT f.project,
        COALESCE(json_extract(f.body,'$.catalogUrl'),json_extract(f.body,'$.listingUrl'))
        FROM projects p JOIN flats f ON f.project=p.key
        WHERE p.source IN ('mrgroup','samolet') GROUP BY f.project"""))
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        jobs={pool.submit(directory,source,url):(None,url) for source,urls in directory_urls.items() for url in urls}
        for fn, items in [(pik,pik_ids),(granel,gr_paths),(agency_point,agency_urls)]:
            for k, arg in items.items():
                if k in catalog and k not in points: jobs[pool.submit(fn,arg)]=(k,str(arg))
        for job in concurrent.futures.as_completed(jobs):
            k, ref=jobs[job]
            try:
                result=job.result()
                if k is None:
                    for row in result:add(*row)
                elif result:add(k,*result)
            except Exception as e:
                logging.warning('%s: %s', ref, e)
    # Regional directories favor current sales. Completed Etalon project pages
    # also publish their own marker. Match its project link, not a nearby project.
    archive = json.loads((ROOT/'assets/developer-projects.json').read_text())
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        jobs = {}
        for dev,path,_ in archive:
            k = slug(dev,path)
            if dev == 'etalon' and k in catalog and k not in points:
                city,project = path.split('/',1)
                url = f'https://www.etalongroup.ru/{city}/object/{project}/'
                jobs[pool.submit(directory,dev,url)] = (k,url)
        for job in concurrent.futures.as_completed(jobs):
            k,url = jobs[job]
            try:
                for row in job.result():
                    if row[0] == k: add(*row)
            except Exception as e:
                logging.warning('%s: %s',url,e)
    with (ROOT / 'assets/project-locations.csv').open(encoding='utf-8', newline='') as source:
        for row in csv.DictReader(source):
            key = row['project']
            if key in catalog and key not in points:
                add(key, row['lat'], row['lon'], row['source'])
                points[key]['locationKind'] = row['precision']
                if row['landmark']:
                    points[key]['landmark'] = row['landmark']
    if not points:raise RuntimeError('No verified project coordinates')
    projects=[]
    for k,(source,name) in sorted(catalog.items()):
        p={'key':k,'name':name,'developer':DEVS[source]}
        if k in points:
            p.update({a:points[k][a] for a in ('lat','lon','source','locationKind','landmark') if a in points[k]})
        projects.append(p)
    with tempfile.NamedTemporaryFile('w',dir=args.output.parent,delete=False) as out:
        json.dump({'projects':projects},out,ensure_ascii=False,separators=(',',':'))
    os.chmod(out.name,0o644)
    os.replace(out.name,args.output)
    print(f'{len(points)} mapped of {len(projects)} projects')

if __name__=='__main__':main()
