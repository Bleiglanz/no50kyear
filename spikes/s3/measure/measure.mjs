// Spike S3: drives headless Chrome over the DevTools protocol. No npm packages.
//   node measure/measure.mjs            (server on :8733, see run.sh)
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const BASE = process.env.S3_URL || 'http://127.0.0.1:8733';
const PORT = 9333;
const here = dirname(fileURLToPath(import.meta.url));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = { checks: [], timings: {}, sizes: {}, scroll: [], server: {} };

// ---------------------------------------------------------------- browser

const chrome = spawn('google-chrome', [
  '--headless=new', `--remote-debugging-port=${PORT}`, '--no-first-run', '--disable-gpu',
  '--window-size=1400,900', `--user-data-dir=${mkdtempSync(join(tmpdir(), 's3-chrome-'))}`, 'about:blank',
], { stdio: 'ignore' });
process.on('exit', () => chrome.kill());

let target;
for (let i = 0; i < 50 && !target; i++) {
  await sleep(200);
  try {
    const list = await (await fetch(`http://127.0.0.1:${PORT}/json/list`)).json();
    target = list.find((t) => t.type === 'page');
  } catch { /* not up yet */ }
}
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let seq = 0;
const pending = new Map();
ws.onmessage = (m) => {
  const d = JSON.parse(m.data);
  if (d.id && pending.has(d.id)) {
    const { res, rej } = pending.get(d.id);
    pending.delete(d.id);
    d.error ? rej(new Error(JSON.stringify(d.error))) : res(d.result);
  }
};
const cdp = (method, params = {}) => new Promise((res, rej) => {
  pending.set(++seq, { res, rej });
  ws.send(JSON.stringify({ id: seq, method, params }));
});
await cdp('Page.enable');
await cdp('Runtime.enable');
await cdp('Performance.enable');
const pageErrors = [];
const onEvent = ws.onmessage;
ws.onmessage = (m) => {
  const d = JSON.parse(m.data);
  if (d.method === 'Runtime.exceptionThrown') { pageErrors.push(d.params.exceptionDetails.exception?.description || d.params.exceptionDetails.text); console.error('PAGE ERROR', pageErrors.at(-1)); }
  onEvent(m);
};

async function js(expression) {
  const r = await cdp('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
  return r.result.value;
}

const HELPERS = `
  window.__t0 = null; window.__armed = false;
  for (const ev of ['keydown', 'mousedown', 'paste'])
    document.addEventListener(ev, () => { if (__armed && __t0 === null) __t0 = performance.now(); }, true);
  // Resolves with the time from the first input event to the moment pred() holds.
  window.__arm = (pred) => {
    __t0 = null; __armed = true;
    window.__p = new Promise((res) => {
      const check = () => { if (__t0 !== null && pred()) { stop(); res(performance.now() - __t0); } };
      const mo = new MutationObserver(check);
      const stop = () => { __armed = false; mo.disconnect(); document.removeEventListener('focusin', check, true); clearInterval(iv); };
      mo.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
      document.addEventListener('focusin', check, true);
      const iv = setInterval(check, 4);
    });
  };
  window.__busy = 0;
  document.addEventListener('htmx:beforeRequest', () => __busy++);
  document.addEventListener('htmx:afterSettle', () => __busy = Math.max(0, __busy - 1));
  document.addEventListener('htmx:responseError', () => __busy = Math.max(0, __busy - 1));
  document.addEventListener('htmx:sendError', () => __busy = Math.max(0, __busy - 1));
  window.__saved = [];
  document.addEventListener('grid:saved', (e) => __saved.push(e.detail));
  window.__cell = (row, f) => document.querySelector('#grid tbody tr:nth-child(' + row + ') td[data-f="' + f + '"]');
  window.__text = (row, f) => __cell(row, f).textContent;
`;

async function goto(path) {
  await cdp('Page.navigate', { url: BASE + path });
  for (let i = 0; i < 200; i++) {
    await sleep(25);
    if (await js(`document.readyState === 'complete' && !!window.htmx && !!document.querySelector('#grid tbody tr')`).catch(() => false)) break;
  }
  await js(HELPERS);
  await sleep(50);
}

const VK = { Enter: 13, Tab: 9, Escape: 27, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40,
             PageDown: 34, PageUp: 33, Delete: 46, F2: 113 };
const SHIFT = 8, CTRL = 2;
async function press(key, modifiers = 0) {
  const base = { key, modifiers, windowsVirtualKeyCode: VK[key] ?? key.toUpperCase().charCodeAt(0), code: VK[key] ? key : undefined };
  const text = key === 'Enter' ? '\r' : (key.length === 1 && !(modifiers & CTRL) ? key : undefined);
  await cdp('Input.dispatchKeyEvent', { ...base, type: text ? 'keyDown' : 'rawKeyDown', text, unmodifiedText: text });
  await cdp('Input.dispatchKeyEvent', { ...base, type: 'keyUp' });
}
const type = async (s) => { for (const ch of s) await press(ch); };
// 80 ms between keys: a fast typist.
const typeHuman = async (s) => { for (const ch of s) { await sleep(80); await press(ch); } };

async function click(sel, clickCount = 1) {
  const r = await js(`(() => { const e = ${sel.startsWith('__') ? sel : `document.querySelector(${JSON.stringify(sel)})`};
    e.scrollIntoView({ block: 'nearest' }); const b = e.getBoundingClientRect();
    return { x: b.x + b.width / 2, y: b.y + b.height / 2 }; })()`);
  for (const t of ['mousePressed', 'mouseReleased'])
    await cdp('Input.dispatchMouseEvent', { type: t, x: r.x, y: r.y, button: 'left', buttons: t === 'mousePressed' ? 1 : 0, clickCount });
}

async function timed(pred, action) {
  await js(`__arm(() => ${pred})`);
  await action();
  return js('__p');
}
const idle = async () => { for (let i = 0; i < 400; i++) { if (await js('__busy === 0')) return; await sleep(10); } throw new Error('never idle'); };
const savedCount = () => js('__saved.length');
async function waitSaved(n) {
  for (let i = 0; i < 1000; i++) { if (await savedCount() >= n) return js(`__saved[${n - 1}]`); await sleep(10); }
  throw new Error('batch not answered');
}

function stats(a) {
  const s = [...a].sort((x, y) => x - y);
  const r = (x) => Math.round(x * 10) / 10;
  return { n: s.length, median: r(s[Math.floor(s.length / 2)]), min: r(s[0]), max: r(s[s.length - 1]) };
}
function check(name, ok, detail = '') {
  results.checks.push({ name, ok: !!ok, detail: String(detail) });
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${name}${detail ? '  — ' + detail : ''}`);
}
const setDelay = (ms) => fetch(`${BASE}/_delay/${ms}`);
const tag = () => Math.random().toString(36).slice(2, 7);

// ---------------------------------------------------------------- variant A

async function variantA(delay) {
  await setDelay(delay);
  await goto('/a');
  const T = (results.timings[`A ${delay} ms`] = {});
  const open = [], save = [], tabNext = [], enterNext = [];
  for (let i = 0; i < 10; i++) {
    const row = 2 + i;
    open.push(await timed(`document.activeElement?.matches('#grid input.ed')`, () => click(`__cell(${row}, 'f_sku')`)));
    const v = 'A-' + tag();
    await type(v);
    // Tab: save, then open the next cell.
    tabNext.push(await timed(`document.activeElement?.matches('td[data-f="f_cat"] input.ed')`, () => press('Tab')));
    check(`A ${delay}: Tab saved the cell`, (await js(`__text(${row}, 'f_sku')`)) === v);
    // Enter: save (unchanged here), then open the cell below.
    enterNext.push(await timed(`document.activeElement?.matches('tr:nth-child(${row + 1}) td[data-f="f_cat"] input.ed')`, () => press('Enter')));
    await press('Escape');
    await idle();
    // Plain save on blur.
    await click(`__cell(${row}, 'f_note')`);
    await idle();
    const n = 'note ' + tag();
    await type(n);
    save.push(await timed(`__busy === 0 && !document.querySelector('#grid td.editing') && __text(${row}, 'f_note') === ${JSON.stringify(n)}`,
      () => click('header strong')));
  }
  Object.assign(T, { 'click → editor ready': stats(open), 'blur → saved row shown': stats(save),
    'Tab → next editor ready': stats(tabNext), 'Enter → editor below ready': stats(enterNext) });

  // Typing ahead across Tab: what reaches the next cell?
  let kept = 0;
  const tries = 5;
  for (let i = 0; i < tries; i++) {
    const row = 20 + i;
    await click(`__cell(${row}, 'f_sku')`);
    await idle();
    await type('abc');
    await press('Tab');
    await typeHuman('Kategorie 05');
    await sleep(delay * 3 + 150);
    await idle();
    const got = await js(`document.querySelector('#grid input.ed')?.value ?? ''`);
    if (got === 'Kategorie 05') kept++;
    else if (i === 0) T['typing ahead, first try: next editor holds'] = JSON.stringify(got);
    await press('Escape');
    await idle();
  }
  T['typing ahead across Tab: input intact'] = `${kept} of ${tries}`;

  if (delay === 0) {
    // Validation error keeps the editor and the input.
    await click(`__cell(40, 'f_qty')`);
    await idle();
    await type('abc');
    await press('Tab');
    await idle();
    check('A: invalid number → editor stays with message and input',
      await js(`(() => { const i = __cell(40, 'f_qty').querySelector('input.ed'); return !!i && i.value.endsWith('abc') && !!__cell(40, 'f_qty').querySelector('.msg'); })()`));
    await press('Escape');
    await idle();
    check('A: Escape restores the cell', await js(`!document.querySelector('#grid td.editing')`));
    // Conflict: the row changes behind the open editor.
    await click(`__cell(41, 'f_sku')`);
    await idle();
    const id = await js(`document.querySelector('#grid tbody tr:nth-child(41)').dataset.id`);
    const rev = await js(`+document.querySelector('#grid tbody tr:nth-child(41)').dataset.rev`);
    await fetch(`${BASE}/b/cells`, { method: 'PATCH', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ rows: [{ id: +id, rev, set: { f_sku: 'theirs' } }] }) });
    await type('mine');
    await click('header strong');
    await idle();
    check('A: stale rev → conflict cell, their value shown, nothing overwritten',
      await js(`__cell(41, 'f_sku').classList.contains('conflict') && __cell(41, 'f_sku').firstChild.textContent.trim() === 'theirs'`));
    await click(`#r${id} button.over`);
    await idle();
    check('A: "use mine" saves with the new rev', (await js(`__text(41, 'f_sku')`)) === 'mine');
  }
}

// ---------------------------------------------------------------- variant B

const tsvBlock = (rows, R) => Array.from({ length: rows }, (_, i) =>
  [`P-${R}-${i}`, `Kategorie ${String(1 + (i % 20)).padStart(2, '0')}`, String(i), `1.${String(i).padStart(3, '0')},50`, `${String(1 + (i % 28)).padStart(2, '0')}.11.2026`].join('\t')).join('\r\n') + '\r\n';

const pasteJs = (tsv) => `(() => { const dt = new DataTransfer(); dt.setData('text/plain', ${JSON.stringify(tsv)});
  document.getElementById('grid').focus();
  document.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true })); })()`;

async function variantB(delay) {
  await setDelay(delay);
  await goto('/b');
  const T = (results.timings[`B ${delay} ms`] = {});
  const R = tag(); // makes every typed value new, also on a second run
  const moveT = [], shown = [], confirmed = [];
  await click(`__cell(2, 'f_qty')`);
  for (let i = 0; i < 10; i++) {
    const row = 2 + i;
    moveT.push(await timed(`__cell(${row + 1}, 'f_qty').classList.contains('act')`, () => press('ArrowDown')));
    await press('ArrowUp');
    const before = await savedCount();
    const cur = await js(`__text(${row}, 'f_qty')`);
    let v = cur;
    while (v === cur) v = String(100 + Math.floor(Math.random() * 900));
    await press(v[0]);
    await type(v.slice(1));
    shown.push(await timed(`__text(${row}, 'f_qty') === '${v}' && __cell(${row + 1}, 'f_qty').classList.contains('act')`, () => press('Enter')));
    const d = await waitSaved(before + 1);
    confirmed.push(d.ms);
    check(`B ${delay}: typed value saved`, d.status === 200 && (await js(`__text(${row}, 'f_qty') === '${v}' && !__cell(${row}, 'f_qty').classList.contains('pending')`)));
  }
  Object.assign(T, { 'arrow key → cell active': stats(moveT), 'Enter → value shown, next cell active': stats(shown),
    'Enter → confirmed by server': stats(confirmed) });

  // Typing ahead: three cells without waiting.
  await click(`__cell(20, 'f_sku')`);
  let before = await savedCount();
  const words = ['one', 'two', 'three'].map((w) => w + R);
  for (const w of words) { await type(w); await press('Enter'); }
  await waitSaved(before + 3);
  const got = await js(`[20, 21, 22].map((r) => __text(r, 'f_sku')).join(',')`);
  T['typing ahead across Enter: input intact'] = got === words.join(',') ? '3 of 3' : `lost: ${got}`;
  check(`B ${delay}: three edits typed without waiting all arrive`, got === words.join(','), got);
  // Same row, Tab between cells: second edit must use the rev the first one produced.
  await click(`__cell(25, 'f_sku')`);
  before = await savedCount();
  const q7 = String(1 + Math.floor(Math.random() * 99999));
  await type('s' + R); await press('Tab'); await press('Tab'); await type(q7); await press('Tab');
  const last = await waitSaved(before + 2);
  check(`B ${delay}: two quick edits in one row, no self-conflict`, last.status === 200 && (await js(`__text(25, 'f_sku') + '|' + __text(25, 'f_qty')`)) === 's' + R + '|' + q7);

  // Paste 500 cells: 100 rows × 5 columns, German number and date formats.
  await js(`document.querySelector('.scroller').scrollTop = 1e9`); // make sure rows 30–129 exist
  for (let i = 0; i < 500 && !(await js(`document.querySelectorAll('#grid tbody tr[data-id]').length >= 200`)); i++) await sleep(10);
  await click(`__cell(30, 'f_sku')`);
  const snapshot = await js(`[...document.querySelectorAll('#grid tbody tr')].slice(29, 129).map((tr) => [...tr.cells].slice(1, 6).map((c) => c.textContent).join('|')).join('\\n')`);
  const rowsLoaded = await js(`document.querySelectorAll('#grid tbody tr[data-id]').length`);
  before = await savedCount();
  const total = await timed(`__saved.length > ${before}`, () => js(pasteJs(tsvBlock(100, R))));
  const d = await waitSaved(before + 1);
  T['paste 500 cells: paste → rows confirmed'] = Math.round(total) + ' ms';
  T['paste 500 cells: request + swap'] = Math.round(d.ms) + ' ms';
  check(`B ${delay}: paste of 500 cells saved (${rowsLoaded} rows loaded)`, d.status === 200 && d.cells === 500,
    await js(`[30, 129].map((r) => [...document.querySelector('#grid tbody tr:nth-child(' + r + ')').cells].slice(1, 6).map((c) => c.textContent).join('|')).join('  …  ')`));
  check(`B ${delay}: pasted "1.099,50" comes back as 1099,50, the date as 28.11.2026`,
    await js(`__text(129, 'f_price') === '1099,50' && __text(57, 'f_date') === '28.11.2026'`));
  // Undo the paste.
  before = await savedCount();
  const undoT = await timed(`__saved.length > ${before}`, () => press('z', CTRL));
  await waitSaved(before + 1);
  const after = await js(`[...document.querySelectorAll('#grid tbody tr')].slice(29, 129).map((tr) => [...tr.cells].slice(1, 6).map((c) => c.textContent).join('|')).join('\\n')`);
  T['undo of the 500-cell paste'] = Math.round(undoT) + ' ms';
  check(`B ${delay}: undo restores all 500 cells`, after === snapshot);

  if (delay !== 0) return;

  // One bad cell: nothing is saved, the cell is marked.
  await click(`__cell(30, 'f_sku')`);
  const bad = tsvBlock(3, R + 'x').replace('1.001,50', 'teuer');
  before = await savedCount();
  await js(pasteJs(bad));
  const e = await waitSaved(before + 1);
  check('B: paste with one invalid cell → 422, nothing saved, cell marked',
    e.status === 422 && (await js(`__cell(31, 'f_price').classList.contains('err') && !__text(30, 'f_sku').startsWith('P-${R}x') && document.getElementById('grid-msg').textContent.includes('not valid')`)),
    await js(`document.getElementById('grid-msg').textContent`));

  // Fill down.
  await click(`__cell(30, 'f_note')`);
  await type('f' + R); await press('Enter'); await press('ArrowUp');
  for (let i = 0; i < 4; i++) await press('ArrowDown', SHIFT);
  before = await savedCount();
  await press('d', CTRL);
  await waitSaved(before + 1);
  check('B: fill down over 5 rows', (await js(`[30, 31, 32, 33, 34].map((r) => __text(r, 'f_note')).join(',')`)) === Array(5).fill('f' + R).join(','));

  // Copy as TSV, including a cell that needs quoting.
  await click(`__cell(36, 'f_note')`);
  before = await savedCount();
  await js(pasteJs('"two\nlines"\t' + R + '\r\n'));
  await waitSaved(before + 1);
  await click(`__cell(36, 'f_date')`);
  await press('ArrowRight', SHIFT); await press('ArrowDown', SHIFT);
  const copied = await js(`(() => { const dt = new DataTransfer();
    document.dispatchEvent(new ClipboardEvent('copy', { clipboardData: dt, bubbles: true, cancelable: true }));
    return dt.getData('text/plain'); })()`);
  const expect = await js(`[__text(36, 'f_date'), '"two\\nlines"'].join('\\t') + '\\n' + [__text(37, 'f_date'), __text(37, 'f_note')].join('\\t')`);
  check('B: copy gives TSV with quoted multi-line cell', copied === expect && copied.includes('"two\nlines"'), JSON.stringify(copied));

  // Conflict in a batch.
  const id = await js(`document.querySelector('#grid tbody tr:nth-child(40)').dataset.id`);
  const rev = await js(`+document.querySelector('#grid tbody tr:nth-child(40)').dataset.rev`);
  await fetch(`${BASE}/b/cells`, { method: 'PATCH', headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ rows: [{ id: +id, rev, set: { f_sku: 'theirs' } }] }) });
  await click(`__cell(39, 'f_sku')`);
  before = await savedCount();
  await js(pasteJs(`m1${R}\r\nm2${R}\r\nm3${R}\r\n`));
  const c = await waitSaved(before + 1);
  check('B: batch with one stale row → 409, no row saved, fresh row shown and marked',
    c.status === 409 && (await js(`__text(40, 'f_sku') === 'theirs' && __cell(40, 'f_sku').classList.contains('conflict') && __text(39, 'f_sku') !== 'm1${R}' && __text(41, 'f_sku') !== 'm3${R}'`)),
    await js(`document.getElementById('grid-msg').textContent`));
  before = await savedCount();
  await js(pasteJs(`m1${R}\r\nm2${R}\r\nm3${R}\r\n`));
  const c2 = await waitSaved(before + 1);
  check('B: the same paste again (rows now fresh) is saved', c2.status === 200 && (await js(`__text(40, 'f_sku')`)) === 'm2' + R);

  // Sort and filter replace the table; the controller keeps working.
  await click('#grid th[data-f="f_name"] a');
  await idle();
  check('B: sort by name', await js(`(() => { const t = [...document.querySelectorAll('#grid tbody td[data-f="f_name"]')].map((c) => c.textContent); return t.length === 100 && t.every((v, i) => i === 0 || t[i - 1] <= v) && location.search.includes('sort=f_name'); })()`));
  await js(`(() => { const s = document.querySelector('select[name=cat]'); s.value = 'Kategorie 07'; s.dispatchEvent(new Event('change', { bubbles: true })); })()`);
  await idle();
  check('B: filter keeps the sort', await js(`[...document.querySelectorAll('#grid tbody td[data-f="f_cat"]')].every((c) => c.textContent === 'Kategorie 07') && location.search.includes('sort=f_name') && location.search.includes('cat=Kategorie')`), await js('location.search'));
  await click(`__cell(3, 'f_note')`);
  before = await savedCount();
  await type('sorted ' + R); await press('Enter');
  check('B: edit after sort and filter', (await waitSaved(before + 1)).status === 200);
}

// ---------------------------------------------------------------- long scrolling

async function longScroll(variant, pages) {
  await setDelay(0);
  await goto('/' + variant);
  const sample = async () => {
    const m = Object.fromEntries((await cdp('Performance.getMetrics')).metrics.map((x) => [x.name, x.value]));
    const rows = await js(`document.querySelectorAll('#grid tbody tr[data-id]').length`);
    // Cost of one cell change: write, then force layout.
    const cellMs = await js(`(() => { const td = __cell(Math.max(1, document.querySelectorAll('#grid tbody tr[data-id]').length - 5), 'f_note'); const t = performance.now();
      for (let i = 0; i < 20; i++) { td.textContent = 'x' + i; td.getBoundingClientRect(); } return (performance.now() - t) / 20; })()`);
    const frame = await js(`new Promise((res) => { const sc = document.querySelector('.scroller'); const t = []; let n = 0, last = performance.now(); const top = sc.scrollTop;
      const step = () => { const now = performance.now(); t.push(now - last); last = now; sc.scrollTop -= 300; if (++n < 30) requestAnimationFrame(step); else { sc.scrollTop = top; t.sort((a, b) => a - b); res(t[Math.floor(t.length * 0.9)]); } };
      requestAnimationFrame(step); })`);
    let move = null, range = null;
    if (variant === 'b') {
      await click(`__cell(${rows - 30}, 'f_qty')`);
      const mv = [];
      for (let i = 0; i < 5; i++) mv.push(await timed(`__cell(${rows - 29 + i}, 'f_qty').classList.contains('act')`, () => press('ArrowDown')));
      move = stats(mv).median;
      range = await timed(`document.querySelectorAll('#grid td.sel').length >= 21`, () => press('PageUp', SHIFT));
    }
    return { rows, domNodes: m.Nodes, heapMB: +(m.JSHeapUsedSize / 1048576).toFixed(1), cellChangeMs: +cellMs.toFixed(2),
      scrollFrameP90Ms: +frame.toFixed(1), arrowKeyMs: move, rangeSelectMs: range && +range.toFixed(1) };
  };
  const marks = [1, 10, 30, 100, 300].filter((p) => p <= pages);
  let loaded = 1;
  const loadTimes = [];
  for (const mark of marks) {
    while (loaded < mark) {
      const want = loaded * 100 + 1;
      const t = Date.now();
      await js(`document.querySelector('.scroller').scrollTop = 1e9`);
      for (let i = 0; i < 2000; i++) {
        if (await js(`document.querySelectorAll('#grid tbody tr[data-id]').length >= ${want}`)) break;
        await sleep(2);
        if (i % 50 === 49) await js(`document.querySelector('.scroller').scrollTop -= 50; document.querySelector('.scroller').scrollTop = 1e9`);
      }
      loadTimes.push(Date.now() - t);
      loaded++;
    }
    const s = await sample();
    s.variant = variant;
    s.pageLoadMsLast10 = stats(loadTimes.slice(-10)).median;
    results.scroll.push(s);
    console.log(JSON.stringify(s));
  }
}

// ---------------------------------------------------------------- DOM structure experiment

// Synthetic rows, no server: does splitting the table into one table per
// 100-row block keep the cost of a cell change independent of the row count?
async function domExperiment() {
  await setDelay(0);
  results.dom = [];
  for (const layout of ['one table', 'table per 100 rows', 'table per 100 rows + content-visibility']) {
    for (const rows of [10000, 30000]) {
      await goto('/b');
      const r = await js(`(async () => {
        const sc = document.querySelector('.scroller');
        const layout = ${JSON.stringify(layout)};
        const tr = (i) => '<tr>' + Array.from({ length: 7 }, (_, c) => '<td>Wert ' + i + '/' + c + '</td>').join('') + '</tr>';
        const block = (from) => { let h = ''; for (let i = from; i < from + 100; i++) h += tr(i); return h; };
        let html = '';
        if (layout === 'one table') { html = '<table id="grid"><tbody>'; for (let b = 0; b < ${rows}; b += 100) html += block(b); html += '</tbody></table>'; }
        else for (let b = 0; b < ${rows}; b += 100)
          html += '<table id="grid" class="blk"' + (layout.includes('content') ? ' style="content-visibility:auto;contain-intrinsic-size:auto 2600px"' : '') + '><tbody>' + block(b) + '</tbody></table>';
        sc.innerHTML = html;
        sc.scrollTop = sc.scrollHeight / 2;
        await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
        const tds = sc.querySelectorAll('td');
        const td = tds[Math.floor(tds.length / 2) + 300];
        td.scrollIntoView({ block: 'center' });
        await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
        let t = performance.now();
        for (let i = 0; i < 20; i++) { td.textContent = 'x' + i; td.getBoundingClientRect(); }
        const cell = (performance.now() - t) / 20;
        t = performance.now();
        const add = document.createElement('template');
        add.innerHTML = layout === 'one table' ? block(1e6) : '<table id="grid" class="blk"><tbody>' + block(1e6) + '</tbody></table>';
        (layout === 'one table' ? sc.querySelector('tbody') : sc).append(add.content);
        sc.lastElementChild.getBoundingClientRect();
        const append = performance.now() - t;
        const frame = await new Promise((res) => { const f = []; let n = 0, last = performance.now();
          const step = () => { const now = performance.now(); f.push(now - last); last = now; sc.scrollTop -= 300; if (++n < 30) requestAnimationFrame(step); else { f.sort((a, b) => a - b); res(f[Math.floor(f.length * 0.9)]); } };
          requestAnimationFrame(step); });
        return { cellChangeMs: +cell.toFixed(2), append100RowsMs: +append.toFixed(1), scrollFrameP90Ms: +frame.toFixed(1) };
      })()`);
      results.dom.push({ layout, rows, ...r });
      console.log(JSON.stringify(results.dom.at(-1)));
    }
  }
}

// ---------------------------------------------------------------- server and sizes

async function serverTimes() {
  await setDelay(0);
  const urls = {
    'page 1, by id': '/b',
    'by name': '/b?sort=f_name',
    'by name, deep (cursor near the end)': '/b?sort=f_name&after=' + encodeURIComponent('v~1~Artikel ff000000'),
    'by quantity descending': '/b?sort=-f_qty',
    'by quantity, crossing into empty values': '/b?sort=-f_qty&after=' + encodeURIComponent('v~40~0'),
    'by quantity, inside empty values': '/b?sort=f_qty&after=' + encodeURIComponent('n~5000000'),
    'filter + sort with matching index (category, name)': '/b?cat=Kategorie%2003&sort=f_name',
    'filter + sort without matching index (category, date)': '/b?cat=Kategorie%2003&sort=-f_date',
    'filter + sort, correlated worst case (category, quantity)': '/b?cat=Kategorie%2003&sort=f_qty',
    'sort without index (price)': '/b?sort=f_price',
  };
  for (const [name, u] of Object.entries(urls)) {
    const t = [];
    let bytes = 0;
    for (let i = 0; i < 7; i++) {
      const t0 = performance.now();
      const res = await fetch(BASE + u, { headers: { 'HX-Request': 'true' } });
      bytes = (await res.arrayBuffer()).byteLength;
      t.push(performance.now() - t0);
    }
    results.server[name] = { ...stats(t.slice(2)), bytes };
  }
  const batch = [];
  const page = await (await fetch(BASE + '/b?sort=-f_name', { headers: { 'HX-Request': 'true' } })).text();
  const rows = [...page.matchAll(/data-id="(\d+)" data-rev="(\d+)"/g)].map((m) => ({ id: +m[1], rev: +m[2] }));
  for (let i = 0; i < 5; i++) {
    const t0 = performance.now();
    const res = await fetch(BASE + '/b/cells', { method: 'PATCH', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ locale: 'de', rows: rows.map((r) => ({ id: r.id, rev: r.rev + i, set: { f_sku: 'S' + i, f_qty: '5', f_price: '1,5', f_date: '01.02.2026', f_note: 'n' } })) }) });
    await res.arrayBuffer();
    if (res.status !== 200) throw new Error('batch ' + res.status);
    batch.push(performance.now() - t0);
  }
  results.server['PATCH 100 rows × 5 cells'] = stats(batch);
}

function sizes() {
  for (const f of ['htmx.min.js', 'a.js', 'b.js', 'grid.css']) {
    const b = readFileSync(join(here, '../assets', f));
    results.sizes[f] = { bytes: b.length, gzip: gzipSync(b).length, lines: b.toString().split('\n').length - 1 };
  }
}

// ---------------------------------------------------------------- run

const only = process.argv[2];
try {
  sizes();
  if (!only || only === 'server') await serverTimes();
  if (!only || only === 'a') for (const d of [0, 50]) await variantA(d);
  if (!only || only === 'b') for (const d of [0, 50]) await variantB(d);
  if (!only || only === 'dom') await domExperiment();
  if (!only || only === 'scroll') { await longScroll('b', 300); await longScroll('a', 100); }
} catch (e) {
  console.error('ABORTED:', e);
  console.error('STATE', await js(`JSON.stringify({ saved: __saved, active: document.activeElement?.outerHTML.slice(0, 80), editors: document.querySelectorAll('.grid-ed').length, pending: document.querySelectorAll('td.pending').length, msg: document.getElementById('grid-msg')?.textContent, r20: [20, 21, 22, 23].map((r) => __text(r, 'f_sku')) })`).catch(String));
  results.aborted = String(e);
} finally {
  await setDelay(0);
  const failed = results.checks.filter((c) => !c.ok).length;
  console.log(JSON.stringify({ timings: results.timings, sizes: results.sizes, server: results.server }, null, 1));
  console.log(`${results.checks.length - failed} of ${results.checks.length} checks passed`);
  if (!only) writeFileSync(join(here, '../out/results.json'), JSON.stringify(results, null, 1));
  chrome.kill();
  process.exit(failed || results.aborted ? 1 : 0);
}
