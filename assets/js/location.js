// SPDX-License-Identifier: MIT OR Apache-2.0

// The map of a location field in the record form (plan 3.5). The form has
// the address and the two coordinates as inputs, and the server checks
// them; this script only puts a map beside them where the instance has a
// tile source (the server writes `.nx-map` then, with the addresses of
// Leaflet, which is loaded here and nowhere else). A click on the map
// writes the coordinates into the inputs; typed coordinates move the
// marker. Nothing is kept here.

let leaflet = null;

function load(map) {
  if (leaflet) return leaflet;
  leaflet = new Promise((done, failed) => {
    const css = document.createElement('link');
    css.rel = 'stylesheet';
    css.href = map.dataset.leafletCss;
    document.head.append(css);
    const script = document.createElement('script');
    script.src = map.dataset.leafletJs;
    script.onload = () => done(window.L);
    script.onerror = failed;
    document.head.append(script);
  });
  return leaflet;
}

// Coordinates as typed: a point, or a comma in its place.
function number(input) {
  const text = input.value.trim();
  const n = Number(text.includes('.') ? text : text.replace(',', '.'));
  return text === '' || !Number.isFinite(n) ? null : n;
}

// The attribution is text: Leaflet would read it as HTML.
function escaped(text) {
  const span = document.createElement('span');
  span.textContent = text;
  return span.innerHTML;
}

async function arm(map) {
  map.dataset.armed = '1';
  const field = map.closest('.nx-location');
  const lat = field?.querySelector('input.nx-lat');
  const lon = field?.querySelector('input.nx-lon');
  if (!lat || !lon) return;
  const L = await load(map);
  const at = () => {
    const [a, o] = [number(lat), number(lon)];
    return a !== null && o !== null && Math.abs(a) <= 90 && Math.abs(o) <= 180 ? [a, o] : null;
  };
  const start = at();
  const view = L.map(map, { attributionControl: true }).setView(start || [20, 0], start ? 14 : 2);
  L.tileLayer(map.dataset.tiles, { maxZoom: 19, attribution: escaped(map.dataset.attribution || '') }).addTo(view);
  // A circle, not Leaflet's marker picture: no image files to serve.
  let marker = null;
  const place = (point) => {
    if (!point) { marker?.remove(); marker = null; return; }
    if (marker) marker.setLatLng(point);
    else marker = L.circleMarker(point, { radius: 8, weight: 3 }).addTo(view);
  };
  place(start);
  view.on('click', (e) => {
    const p = e.latlng.wrap();
    lat.value = p.lat.toFixed(6);
    lon.value = p.lng.toFixed(6);
    place([p.lat, p.lng]);
    lat.dispatchEvent(new Event('input', { bubbles: true }));
  });
  for (const input of [lat, lon]) {
    input.addEventListener('change', () => {
      const point = at();
      place(point);
      if (point) view.panTo(point);
    });
  }
}

function scan(root) {
  for (const map of root.querySelectorAll('.nx-map:not([data-armed])')) {
    arm(map).catch(() => { map.hidden = true; });
  }
}

document.body.addEventListener('htmx:afterSettle', (e) => scan(e.target));
scan(document);
