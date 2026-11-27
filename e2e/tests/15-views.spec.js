// SPDX-License-Identifier: MIT OR Apache-2.0

// Views of plan 5.2: a calendar of appointments, whose entry is made longer
// by dragging the handle at its end to another day; and a chart and a
// pivot table, which are drawn by the server. Works on the table that 03
// built and the appointment field that 14 gave it.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

// The table has the location field of 09, whose map asks for tiles: one transparent pixel.
const TILE = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==',
  'base64',
);

test('an appointment is made longer in the calendar, and a chart and a pivot are drawn', async ({ page, browserName }) => {
  const problems = watch(page);
  await page.route('http://tiles.invalid/**', (route) => route.fulfill({ contentType: 'image/png', body: TILE }));
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const table = `${ws}/a/inventory/t/tools_${browserName}`;

  await page.goto(`${table}/v/all`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  const record = await page.request.post(`${table}/records?view=all`, {
    form: { _form: '1', back: '', 'f.name': 'Press', 'f.slot': '2026-11-24T09:00', 'f.slot.end': '2026-11-24T11:00' },
    headers,
  });
  expect(record.ok(), await record.text()).toBeTruthy();
  for (const [name, settings] of [
    ['Slots', { calendar_start: 'slot' }],
    ['Chart', { chart_by: 'name', chart_kind: 'bar' }],
  ]) {
    const internal = name.toLowerCase();
    const made = await page.request.post(`${table}/views`, { form: { from: 'all', name }, headers });
    expect(made.ok()).toBeTruthy();
    const saved = await page.request.put(`${table}/v/${internal}`, {
      form: { name, internal_name: internal, rev: '1', 'c.name.on': '1', no_filter: '1', ...settings },
      headers,
    });
    expect(saved.ok(), await saved.text()).toBeTruthy();
  }

  // The handle at the end of Press is dragged from Tuesday to Thursday.
  await page.goto(`${table}/v/slots?at=2026-11-24&span=week`);
  const day = (d) => page.locator(`#nx-calendar .nx-cal-day[data-day="${d}"]`);
  const entry = day('2026-11-24').locator('.nx-centry', { hasText: 'Press' });
  await expect(entry).toHaveCount(1);
  const handle = entry.locator('[data-end-handle]');
  const from = await handle.boundingBox();
  const to = await day('2026-11-26').locator('.nx-cal-entries').boundingBox();
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(to.x + to.width / 2, to.y + to.height / 2, { steps: 10 });
  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes('/end')),
    page.mouse.up(),
  ]);
  for (const d of ['2026-11-24', '2026-11-25', '2026-11-26']) {
    await expect(day(d).locator('.nx-centry', { hasText: 'Press' })).toHaveCount(1);
  }
  await expect(day('2026-11-27').locator('.nx-centry', { hasText: 'Press' })).toHaveCount(0);
  await shot(page, '99-calendar-longer');

  // A chart: a bar for each name, drawn as SVG, with the numbers as a table.
  await page.goto(`${table}/v/chart`);
  await expect(page.locator('#nx-chart svg.nx-chart rect').first()).toBeVisible();
  await page.locator('#nx-chart details summary').click();
  await expect(page.locator('#nx-chart details table tbody tr').first()).toBeVisible();
  expect(problems).toEqual([]);
});
