// Collect the public Samolet Moscow apartment catalog through the local Yandex Browser session.
import fs from 'node:fs';

const CDP = 'http://127.0.0.1:9334';
const API = 'https://samolet.ru/backend/api/v3/flats/';
const UA = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/154.0.0.0 YaBrowser/26.11.0.0 Safari/537.36';
const OUT = '/var/lib/pik-samolet/catalog.json';
const PAGE = 36;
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
  if (!ver) throw new Error('Yandex Browser CDP is unavailable');
  const ws = new WebSocket(ver.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.addEventListener('open', res); ws.addEventListener('error', rej); });
  return new Cdp(ws);
}

async function browserCookies(cdp) {
  const { targetId } = await cdp.send('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
  await cdp.send('Page.enable', {}, sessionId);
  await cdp.send('Network.enable', {}, sessionId);
  for (let attempt = 0; attempt < 3; attempt++) {
    await cdp.send('Page.navigate', { url: 'https://samolet.ru/' }, sessionId);
    await sleep(9000);
    const title = (await cdp.send('Runtime.evaluate', { expression: 'document.title', returnByValue: true }, sessionId)).result.value || '';
    if (title && !/HTTP 401|HTTP 403/.test(title)) {
      const cookies = (await cdp.send('Network.getAllCookies', {}, sessionId)).cookies;
      const now = Date.now() / 1000;
      const own = cookies.filter((c) => {
        const d = c.domain.replace(/^\./, '');
        return (d === 'samolet.ru' || d.endsWith('.samolet.ru')) && !(c.expires > 0 && c.expires < now);
      });
      const header = own.map((c) => `${c.name}=${c.value}`).join('; ');
      const qrator = own.filter((c) => c.name.startsWith('qrator')).map((c) => c.name).join(',');
      await cdp.send('Target.closeTarget', { targetId }).catch(() => {});
      return { header, title, qrator };
    }
    await sleep(4000);
  }
  await cdp.send('Target.closeTarget', { targetId }).catch(() => {});
  throw new Error('Samolet session did not pass QRATOR');
}

async function getPage(url, cookie) {
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const r = await fetch(url, {
        headers: { cookie, accept: 'application/json', 'user-agent': UA },
        signal: AbortSignal.timeout(45000),
      });
      const body = await r.text();
      if (r.status === 200 || r.status === 401 || r.status === 403) return { code: r.status, body };
      throw new Error('HTTP ' + r.status);
    } catch (e) {
      if (attempt === 2) throw e;
      await sleep(2000);
    }
  }
}

function rooms(n) { return n === 0 ? -1 : n; }

function finish(ren) {
  if (!ren) return { type: 0, label: 'отделка не указана' };
  if (ren.has_upgraded_decoration) return { type: 1, label: 'улучшенная отделка' };
  if (ren.has_standard_decoration) return { type: 1, label: 'чистовая отделка' };
  if (ren.has_pre_finish_decoration) return { type: 2, label: 'предчистовая отделка' };
  if (ren.has_black_box_decoration) return { type: 3, label: 'черновая отделка' };
  if (ren.has_no_decoration) return { type: 3, label: 'без отделки' };
  if (ren.has_optional_decoration) return { type: 0, label: 'отделка на выбор' };
  return { type: 0, label: 'отделка не указана' };
}

function mapOffer(o) {
  const f = finish(o.renovations);
  const b = o.building || {};
  const p = o.project || {};
  const l = o.layout || {};
  const price = o.price || {};
  const settled = !!b.is_settled;
  const date = b.estimated_settling_date || '';
  const projectSlug = (o.url || '').split('/')[4] || '';
  return {
    id: o.id,
    area: l.area,
    price: price.price,
    floor: b.floor_number || 0,
    rooms: rooms(l.rooms ?? 0),
    status: 'free',
    blockName: p.name || '',
    blockSlug: 'samolet_' + (p.id ?? 0),
    bulkName: b.number || '',
    listingUrl: o.url || '',
    sourceId: o.crm_id || '',
    listingNumber: String(o.number ?? ''),
    catalogUrl: projectSlug ? `https://samolet.ru/project/${projectSlug}/#apartments` : '',
    catalogTerm: settled ? 'Сдан' : (date ? 'до ' + date.split('-').reverse().join('.') : ''),
    finishLabel: f.label,
    finishType: f.type,
    settlementDate: settled ? '' : date,
    maxFloor: b.total_floors || 0,
  };
}

const cdp = await connect();
const { header, title, qrator } = await browserCookies(cdp);
console.log('session:', title.slice(0, 60), '| qrator:', qrator);

let cookie = header;
let offset = 0, count = null, flats = [];
const seen = new Set();
while (count === null || offset < count) {
  const url = `${API}?free=1&type=100000000&ordering=pk&limit=${PAGE}&offset=${offset}`;
  let res = await getPage(url, cookie);
  if (res.code === 401 || res.code === 403) {
    console.log('session expired at offset', offset, '- refreshing');
    cookie = (await browserCookies(cdp)).header;
    res = await getPage(url, cookie);
  }
  if (res.code !== 200) throw new Error(`API HTTP ${res.code} at offset ${offset}`);
  const page = JSON.parse(res.body);
  if (count === null) count = page.count;
  if (page.count !== count || !Array.isArray(page.results) || page.results.length === 0) {
    throw new Error(`incomplete page at offset ${offset}`);
  }
  for (const o of page.results) {
    if (seen.has(o.id)) throw new Error(`duplicate apartment ${o.id}`);
    seen.add(o.id);
    flats.push(mapOffer(o));
  }
  offset += page.results.length;
  if (offset % 360 === 0 || offset >= count) console.log(`  ${offset}/${count}`);
  await sleep(2000);
  if (offset > 200000) throw new Error('runaway pagination');
}
if (count === null || flats.length !== count) throw new Error(`incomplete catalog ${flats.length}/${count}`);
if (flats.some((f) => !(f.id > 0) || !(f.price > 0) || !(f.area > 0) || !f.blockName)) throw new Error('invalid catalog row');

const snapshot = { observed_at: new Date().toISOString(), count: flats.length, flats };
const tmp = OUT + '.tmp';
fs.writeFileSync(tmp, JSON.stringify(snapshot));
fs.chmodSync(tmp, 0o644);
fs.renameSync(tmp, OUT);
console.log(`published ${flats.length} Samolet apartments to ${OUT}`);
cdp.ws.close();
process.exit(0);
