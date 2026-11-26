// SPDX-License-Identifier: MIT OR Apache-2.0

// A view as a calendar (plan 3.3): an entry is dragged to another day, the
// record has that date then, and a second page that shows the calendar
// follows without a reload. Works on the table that 03 built; it gets a
// date field and a record on it here.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('an entry is dragged to another day and another page follows', async ({ page, context, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const table = `${ws}/a/inventory/t/tools_${browserName}`;

  // A date field, a record on a day, and a view that is a calendar by it.
  await page.goto(`${table}/v/all`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  const field = await page.request.post(`${table}/fields`, { form: { name: 'Due', type: 'date' }, headers });
  expect(field.ok()).toBeTruthy();
  const record = await page.request.post(`${table}/records?view=all`, {
    form: { _form: '1', back: '', 'f.name': 'Lathe', 'f.due': '2026-11-24' },
    headers,
  });
  expect(record.ok()).toBeTruthy();
  const made = await page.request.post(`${table}/views`, { form: { from: 'all', name: 'Calendar' }, headers });
  expect(made.ok()).toBeTruthy();
  const saved = await page.request.put(`${table}/v/calendar`, {
    form: { name: 'Calendar', internal_name: 'calendar', rev: '1', 'c.name.on': '1', no_filter: '1', calendar_start: 'due' },
    headers,
  });
  expect(saved.ok()).toBeTruthy();

  // A week: every day in one row, in sight.
  const address = `${table}/v/calendar?at=2026-11-24&span=week`;
  const other = await context.newPage();
  await Promise.all([
    other.waitForResponse((r) => r.url().includes('/events?') && r.status() === 200),
    other.goto(address),
  ]);
  await page.goto(address);
  const day = (d) => page.locator(`#nx-calendar .nx-cal-day[data-day="${d}"]`);
  await expect(day('2026-11-24').locator('.nx-centry')).toHaveText(['Lathe']);
  await expect(page.locator('#nx-calendar h2')).toHaveText('2026-11-23 – 2026-11-29');

  // Lathe is dragged onto Thursday.
  const entry = day('2026-11-24').locator('.nx-centry').first();
  const target = day('2026-11-26').locator('.nx-cal-entries');
  const from = await entry.boundingBox();
  const to = await target.boundingBox();
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + from.width / 2 + 10, from.y + from.height / 2 + 5, { steps: 4 });
  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes('/day')),
    (async () => {
      await page.mouse.move(to.x + to.width / 2, to.y + to.height / 2, { steps: 12 });
      await page.mouse.up();
    })(),
  ]);
  await expect(day('2026-11-26').locator('.nx-centry')).toHaveText(['Lathe']);
  await expect(day('2026-11-24').locator('.nx-centry')).toHaveCount(0);
  await shot(page, '90-calendar-moved');
  // The other page shows it without a reload.
  await expect(other.locator('#nx-calendar .nx-cal-day[data-day="2026-11-26"] .nx-centry')).toHaveText(['Lathe']);

  // A click on an entry opens its record; a day offers a new one on it.
  await day('2026-11-26').locator('.nx-centry').click();
  await expect(page.locator('#nx-record input[name="f.due"]')).toHaveValue('2026-11-26');
  await page.goto(address);
  await day('2026-11-27').hover();
  await day('2026-11-27').locator('a.nx-cal-add').click();
  await expect(page.locator('#nx-record input[name="f.due"]')).toHaveValue('2026-11-27');
  expect(problems).toEqual([]);
});
