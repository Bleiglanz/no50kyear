// SPDX-License-Identifier: MIT OR Apache-2.0

// Release 1.3: an administrator drags the edge of a column's head to make
// it wider, and a head onto another to move its column; both are saved in
// the view. Works on the table that 03 built and the field that 14 gave it.
const { test, expect } = require('@playwright/test');
const { login, watch } = require('./helpers');

test('columns are made wider and moved by dragging their heads', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const table = `${ws}/a/inventory/t/tools_${browserName}`;

  await page.goto(`${table}/v/all`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  const made = await page.request.post(`${table}/views`, { form: { from: 'all', name: 'Cols' }, headers });
  expect(made.ok()).toBeTruthy();
  const saved = await page.request.put(`${table}/v/cols`, {
    form: { name: 'Cols', internal_name: 'cols', rev: '1', 'c.name.on': '1', 'c.slot.on': '1', no_filter: '1' },
    headers,
  });
  expect(saved.ok(), await saved.text()).toBeTruthy();

  await page.goto(`${table}/v/cols`);
  const head = (name) => page.locator(`#nx-grid thead th[data-f="${name}"]`);
  await expect(head('name')).toBeVisible();
  const before = (await head('name').boundingBox()).width;
  const edge = await head('name').locator('.nx-col-resize').boundingBox();
  await page.mouse.move(edge.x + edge.width / 2, edge.y + edge.height / 2);
  await page.mouse.down();
  await page.mouse.move(edge.x + edge.width / 2 + 100, edge.y + edge.height / 2, { steps: 8 });
  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'POST' && r.url().endsWith('/columns')),
    page.mouse.up(),
  ]);
  await expect(head('name')).toHaveAttribute('data-w', /\d+/);
  const wider = Number(await head('name').getAttribute('data-w'));
  expect(Math.abs(wider - (before + 100))).toBeLessThan(12);

  // The second head onto the first: its column comes first.
  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'POST' && r.url().endsWith('/columns')),
    head('slot').dragTo(head('name')),
  ]);
  await expect(page.locator('#nx-grid thead th[data-f]').first()).toHaveAttribute('data-f', 'slot');
  await expect(head('name')).toHaveAttribute('data-w', String(wider));
  expect(problems).toEqual([]);
});
