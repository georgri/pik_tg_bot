'use strict';
const statusText = document.querySelector('#status');
const searchBox = document.querySelector('#search');
const list = document.querySelector('#results');
const bot = new URLSearchParams(location.search).get('bot') === 'PikCheckerTestBot'
  ? 'PikCheckerTestBot' : 'pik_checker_bot';

function element(tag, text, className) {
  const node = document.createElement(tag);
  node.textContent = text;
  if (className) node.className = className;
  return node;
}
function projectLink(p, label) {
  const link = element('a', label, 'open');
  link.href = 'https://t.me/' + bot + '?start=project_' + encodeURIComponent(p.key);
  return link;
}
function normalize(text) {
  return text.toLowerCase().replace(/ё/g, 'е').replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
}

async function start() {
  const map = L.map('map', {zoomControl:false,fadeAnimation:false}).setView([55.74, 37.61], 10);
  L.control.zoom({position:'bottomright'}).addTo(map);
  L.tileLayer('https://tile.openstreetmap.org/{z}/{x}/{y}.png', {
    maxZoom:19, attribution:'&copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a>'
  }).addTo(map);
  const clusters = L.markerClusterGroup({maxClusterRadius:38,showCoverageOnHover:false,
    iconCreateFunction: group => L.divIcon({className:'cluster',html:String(group.getChildCount()),iconSize:[36,36]})
  }).addTo(map);
  const response = await fetch('projects.json', {cache:'no-cache'});
  if (!response.ok) throw new Error('catalog');
  const {projects} = await response.json();
  const markers = new Map();
  for (const p of projects) {
    if (!Number.isFinite(p.lat) || !Number.isFinite(p.lon)) continue;
    const card = document.createElement('div');
    card.append(element('span',p.developer,'developer'),element('strong',p.name),projectLink(p,'Открыть в боте'));
    const marker = L.marker([p.lat,p.lon],{title:p.name+' · '+p.developer,alt:p.name,
      icon:L.divIcon({className:'pin',iconSize:[18,18]})}).bindPopup(card);
    markers.set(p.key,marker);
  }
  function fit(items) {
    if (!items.length) return;
    const panel = document.querySelector('.panel').getBoundingClientRect();
    const mobile = window.innerWidth < 680;
    const pad = mobile ? [20,Math.min(panel.bottom+10,innerHeight/2)] : [panel.right+12,30];
    map.fitBounds(L.latLngBounds(items.map(m=>m.getLatLng())),{
      paddingTopLeft:pad,paddingBottomRight:[30,36],maxZoom:15});
  }
  function render(fitMatches) {
    map.closePopup();
    const terms = normalize(searchBox.value).split(' ').filter(t=>t && t!=='жк');
    const hits = projects.filter(p=>terms.every(t=>normalize(p.name+' '+p.developer+' '+p.key).includes(t)));
    const visible = hits.map(p=>markers.get(p.key)).filter(Boolean);
    clusters.clearLayers().addLayers(visible);
    list.replaceChildren(); list.hidden = !terms.length;
    statusText.textContent = terms.length ? 'Найдено '+hits.length+' · на карте '+visible.length : 'На карте '+markers.size+' из '+projects.length+' ЖК';
    if (terms.length) {
      for (const p of hits) {
        const marker = markers.get(p.key);
        const item = marker ? element('button',p.name) : projectLink(p,p.name);
        item.append(element('small',p.developer+(marker?'':' · без координат')));
        if (marker) item.onclick = () => {
          list.hidden = true; searchBox.blur();
          map.setView(marker.getLatLng(),16,{animate:false});
          clusters.zoomToShowLayer(marker,()=>marker.openPopup());
        };
        const li = document.createElement('li'); li.append(item); list.append(li);
      }
      if (fitMatches) fit(visible);
    }
    return visible;
  }
  searchBox.oninput = () => render(true);
  searchBox.onfocus = () => { if (list.children.length) list.hidden = false; };
  map.on('click',()=>{list.hidden=true; searchBox.blur();});
  document.querySelector('#all').onclick=()=>{searchBox.value='';fit(render(false));};
  render(false);
}
start().catch(()=>{statusText.textContent='Не удалось загрузить карту. Обновите страницу.';});
