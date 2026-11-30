// SPDX-License-Identifier: MIT OR Apache-2.0

// The map of a view (plan 7.2). The page has an empty `#nx-mapview` with
// the address of the view's GeoJSON; this script draws a map in it with
// the instance's tiles (Leaflet, loaded here only when there is a map) and
// asks the server for what is in sight whenever the map has moved: a
// point per record, or a group of close ones with their number, which a
// click zooms into. A point's popup shows the view's columns as text and
// a link that opens the record. Nothing is kept here.

let leaflet = null;

function load(el) {
  if (leaflet) return leaflet;
  leaflet = new Promise((done, failed) => {
    const css = document.createElement('link');
    css.rel = 'stylesheet';
    css.href = el.dataset.leafletCss;
    document.head.append(css);
    const script = document.createElement('script');
    script.src = el.dataset.leafletJs;
    script.onload = () => done(window.L);
    script.onerror = failed;
    document.head.append(script);
  });
  return leaflet;
}

// The attribution is text: Leaflet would read it as HTML.
function escaped(text) {
  const span = document.createElement('span');
  span.textContent = text;
  return span.innerHTML;
}

const COLORS = ['red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink', 'gray'];

// What a point says: built from text, never from HTML.
function popup(el, p) {
  const box = document.createElement('div');
  box.className = 'nx-map-popup';
  const title = document.createElement('strong');
  title.textContent = p.title;
  box.append(title);
  if (p.fields.length) {
    const list = document.createElement('dl');
    for (const [name, text] of p.fields) {
      const dt = document.createElement('dt');
      dt.textContent = name;
      const dd = document.createElement('dd');
      dd.textContent = text;
      list.append(dt, dd);
    }
    box.append(list);
  }
  const open = document.createElement('a');
  open.href = p.open;
  open.setAttribute('hx-get', p.open);
  open.setAttribute('hx-target', '#nx-panel');
  open.setAttribute('hx-push-url', 'true');
  open.dataset.id = p.id;
  open.textContent = el.dataset.msgOpen || '';
  box.append(open);
  return box;
}

async function arm(el) {
  el.dataset.armed = '1';
  const L = await load(el);
  const view = L.map(el, { attributionControl: true }).setView([20, 0], 2);
  L.tileLayer(el.dataset.tiles, { maxZoom: 19, attribution: escaped(el.dataset.attribution || '') }).addTo(view);
  const layer = L.layerGroup().addTo(view);
  let first = true;
  let asked = 0;

  const draw = (data) => {
    layer.clearLayers();
    for (const f of data.features) {
      const [lon, lat] = f.geometry.coordinates;
      const p = f.properties;
      if (p.count) {
        const count = document.createElement('span');
        count.textContent = String(p.count);
        const group = L.marker([lat, lon], {
          icon: L.divIcon({ className: 'nx-map-group', html: count.outerHTML, iconSize: [36, 36] }),
          keyboard: true,
        }).addTo(layer);
        const [w, s, e, n] = p.bbox;
        group.on('click', () => view.fitBounds([[s, w], [n, e]], { padding: [40, 40], maxZoom: 18 }));
      } else {
        const color = COLORS.includes(p.color) ? p.color : 'none';
        const point = L.circleMarker([lat, lon], { radius: 8, weight: 2, className: `nx-map-point nx-map-${color}` }).addTo(layer);
        point.bindPopup(() => popup(el, p));
        point.on('popupopen', (e) => window.htmx?.process(e.popup.getElement()));
        point.getElement?.()?.setAttribute('data-id', p.id);
      }
    }
    el.dataset.drawn = String(data.features.length);
  };

  const fetchGeo = async () => {
    const n = ++asked;
    const params = new URLSearchParams({ zoom: String(view.getZoom()) });
    if (!first) {
      const b = view.getBounds();
      params.set('bbox', [b.getWest(), b.getSouth(), b.getEast(), b.getNorth()].map((x) => x.toFixed(5)).join(','));
    }
    const url = el.dataset.geo + (el.dataset.geo.includes('?') ? '&' : '?') + params;
    let data;
    try {
      const res = await fetch(url, { headers: { Accept: 'application/geo+json' } });
      if (!res.ok) return;
      data = await res.json();
    } catch { return; }
    if (n !== asked) return;
    draw(data);
    if (first) {
      first = false;
      // The first look: everything there is, then what is in sight.
      if (data.bbox) {
        const [w, s, e, n2] = data.bbox;
        view.fitBounds([[s, w], [n2, e]], { padding: [40, 40], maxZoom: 14 });
      }
    }
  };
  view.on('moveend', fetchGeo);
  el.nxRefresh = fetchGeo;
  await fetchGeo();
}

function scan(root) {
  for (const el of root.querySelectorAll('.nx-mapview:not([data-armed])')) {
    arm(el).catch(() => { el.hidden = true; });
  }
}

// Told by the live updates (assets/js/live.js) that records changed.
let stale = null;
document.addEventListener('nx:board-stale', () => {
  clearTimeout(stale);
  stale = setTimeout(() => {
    for (const el of document.querySelectorAll('.nx-mapview[data-armed]')) el.nxRefresh?.();
  }, 300);
});
document.body.addEventListener('htmx:afterSettle', (e) => scan(e.target));
scan(document);
