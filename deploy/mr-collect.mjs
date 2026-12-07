// Collect the official MR Group apartment catalog through the trusted local browser.
import fs from 'node:fs';

const CDP = 'http://127.0.0.1:9344';
const URL = 'https://www.mr-group.ru/';
const OUT = '/var/lib/pik-samolet/mrgroup.json';
const PAGE = 1000;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

class Cdp {
  constructor(ws) {
    this.ws = ws; this.id = 0; this.pending = new Map();
    ws.addEventListener('message', (ev) => {
      const m = JSON.parse(ev.data);
      if (m.id && this.pending.has(m.id)) {
        const { resolve, reject } = this.pending.get(m.id);
        this.pending.delete(m.id);
        m.error ? reject(new Error(JSON.stringify(m.error))) : resolve(m.result);
      }
    });
  }
  send(method, params = {}, sessionId) {
    const id = ++this.id;
    const payload = { id, method, params };
    if (sessionId) payload.sessionId = sessionId;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify(payload));
      setTimeout(() => { if (this.pending.delete(id)) reject(new Error('timeout ' + method)); }, 45000);
    });
  }
}

async function connect() {
  let ver;
  for (let i = 0; i < 30; i++) {
    try { ver = await (await fetch(CDP + '/json/version')).json(); break; } catch { await sleep(1000); }
  }
  if (!ver) throw new Error('browser CDP is unavailable');
  const ws = new WebSocket(ver.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.addEventListener('open', res); ws.addEventListener('error', rej); });
  return new Cdp(ws);
}

async function openPage(cdp) {
  const { targetId } = await cdp.send('Target.createTarget', { url: 'about:blank' });
  try {
    const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
    await cdp.send('Page.enable', {}, sessionId);
    for (let attempt = 0; attempt < 3; attempt++) {
      await cdp.send('Page.navigate', { url: URL }, sessionId);
      await sleep(9000);
      const title = (await cdp.send('Runtime.evaluate', { expression: 'document.title', returnByValue: true }, sessionId)).result.value || '';
      const href = (await cdp.send('Runtime.evaluate', { expression: 'location.href', returnByValue: true }, sessionId)).result.value || '';
      if (!href.includes('/xpvnsulc/') && !/HTTP 401|HTTP 403/.test(title)) return { targetId, sessionId, title };
      await sleep(3000);
    }
    throw new Error('MR Group session requires a captcha');
  } catch (e) {
    await cdp.send('Target.closeTarget', { targetId }).catch(() => {});
    throw e;
  }
}

function quarter(deadline) {
  const d = new Date(deadline);
  if (isNaN(d.getTime())) return '';
  const names = ['I', 'II', 'III', 'IV'];
  return `${names[Math.floor(d.getUTCMonth() / 3)]} кв. ${d.getUTCFullYear()}`;
}

function finish(o) {
  const name = (o.decoration && o.decoration.name) || '';
  const lower = name.toLowerCase();
  if (lower.includes('без отделки')) return { type: 0, label: '' };
  if (lower.includes('мебел')) return { type: 6, label: 'с отделкой и мебелью' };
  if (lower.includes('отделк') || lower.includes('готов')) return { type: 1, label: 'готовая отделка' };
  return { type: 0, label: lower };
}

function flat(o) {
  const p = o.project || {};
  const b = o.building || {};
  const base = Number(o.price) || 0;
  const disc = o.discount && Number(o.discount.price) > 0 ? Number(o.discount.price) : 0;
  const price = disc > 0 ? disc : base;
  const f = finish(o);
  const code = o.code;
  return {
    id: o.id,
    area: Number(o.area),
    price,
    oldPrice: disc > 0 ? base : 0,
    floor: Number(o.floor) || 0,
    rooms: (Number(o.rooms_number) || 0) === 0 ? -1 : Number(o.rooms_number),
    status: (o.status && o.status.code) || 'free',
    blockName: String(p.name || '').replace(/\.?\s*Квартиры$/i, '').trim(),
    blockSlug: `mrgroup_${p.code}`,
    bulkName: b.name || '',
    listingUrl: `https://www.mr-group.ru/catalog/apartments/${code}/`,
    sourceId: code,
    listingNumber: String(o.number ?? ''),
    catalogUrl: `https://www.mr-group.ru/projects/apartments/?project=${p.code}`,
    catalogTerm: quarter(b.deadline),
    settlementDate: (b.deadline || '').slice(0, 10),
    finishLabel: f.label,
    finishType: f.type,
    maxFloor: Number(b.floors_number) || 0,
  };
}

const cdp = await connect();
try {
  const { targetInfos } = await cdp.send('Target.getTargets');
  const pages = targetInfos.filter((t) => t.type === 'page');
  if (!pages.some((t) => t.url.includes('/xpvnsulc/'))) {
    const keep = pages.find((t) => t.url === 'about:blank') || pages[0];
    for (const t of pages) if (t.targetId !== (keep && keep.targetId)) await cdp.send('Target.closeTarget', { targetId: t.targetId }).catch(() => {});
  }
} catch {}
const { targetId, sessionId, title } = await openPage(cdp);
console.log('session:', title.slice(0, 80));

const get = async (path) => {
  const out = await cdp.send('Runtime.evaluate', {
    expression: `(async()=>{try{const r=await fetch(${JSON.stringify(path)},{headers:{Accept:'application/json'},credentials:'include'});return r.status+' '+await r.text()}catch(e){return 'ERR '+e}})()`,
    returnByValue: true, awaitPromise: true,
  }, sessionId);
  const s = out.result.value;
  const i = s.indexOf(' ');
  return { status: Number(s.slice(0, i)), body: s.slice(i + 1) };
};

let first = await get(`/api/realty/objects?category=flats&page=1&limit=${PAGE}`);
if (first.status !== 200) throw new Error(`first page HTTP ${first.status}`);
let meta;
  try { meta = JSON.parse(first.body); } catch { throw new Error('MR Group API returned a challenge page'); }
const pageCount = Number(meta.page_count);
if (!(pageCount > 0)) throw new Error('missing page_count');
let items = meta.items;
for (let page = 2; page <= pageCount; page++) {
  let r = await get(`/api/realty/objects?category=flats&page=${page}&limit=${PAGE}`);
  if (r.status !== 200) {
    console.log('page', page, 'HTTP', r.status, '- refreshing session');
    await cdp.send('Page.navigate', { url: URL }, sessionId);
    await sleep(9000);
    r = await get(`/api/realty/objects?category=flats&page=${page}&limit=${PAGE}`);
  }
  if (r.status !== 200) throw new Error(`page ${page} HTTP ${r.status}`);
  let pj;
  try { pj = JSON.parse(r.body); } catch { throw new Error(`MR Group API returned a challenge page on ${page}`); }
  items = items.concat(pj.items);
  console.log(`  ${page}/${pageCount} total ${items.length}`);
  await sleep(1500);
}

const seen = new Set();
const flats = [];
for (const o of items) {
  if (seen.has(o.id)) throw new Error(`duplicate apartment ${o.id}`);
  seen.add(o.id);
  const f = flat(o);
  if (!(f.id > 0 && f.area > 0 && f.price > 0 && f.blockName && f.blockSlug !== 'mrgroup_undefined' && f.listingUrl.includes('/catalog/apartments/'))) {
    throw new Error(`invalid apartment ${o.id}`);
  }
  flats.push(f);
}
const snapshot = { observed_at: new Date().toISOString(), count: flats.length, flats };
const tmp = OUT + '.tmp';
fs.writeFileSync(tmp, JSON.stringify(snapshot));
fs.chmodSync(tmp, 0o644);
fs.renameSync(tmp, OUT);
console.log(`published ${flats.length} MR Group apartments`);


await cdp.send('Target.closeTarget', { targetId }).catch(() => {});
cdp.ws.close();
process.exit(0);
