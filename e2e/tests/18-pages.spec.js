// SPDX-License-Identifier: MIT OR Apache-2.0

// Pages (plan 5.4): an administrator makes a page of the sample app, adds
// components from the palette, sets up a metric and a view of the items,
// drags the view in front of the metric and makes the metric narrower on
// the canvas; every move is kept, and the page shows the components with
// what they read. Under the page's Content Security Policy.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('a page is arranged on the canvas and shows its components', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  const name = `stock_${browserName}`;
  const made = await page.request.post(`${ws}/a/inventory/pages`, { form: { name: `Stock ${browserName}` }, headers });
  expect(made.ok(), await made.text()).toBeTruthy();
  const address = `${ws}/a/inventory/pages/${name}`;

  // The palette: each click saves a component and shows the canvas again.
  await page.goto(`${address}/edit`);
  for (const kind of ['metric', 'view']) {
    await page.locator(`.nx-palette button[data-kind="${kind}"]`).click();
    await expect(page.locator(`#nx-canvas .nx-cell[data-kind="${kind}"]`)).toHaveCount(1);
  }
  const id = async (kind) => page.locator(`#nx-canvas .nx-cell[data-kind="${kind}"]`).getAttribute('data-id');
  const metric = await id('metric');
  const view = await id('view');
  for (const [component, form] of [
    [metric, { rev: '1', width: '12', title: 'Items', source: 'items/' }],
    [view, { rev: '1', width: '12', source: 'items/all', rows: '3' }],
  ]) {
    const saved = await page.request.put(`${address}/c/${component}`, { form, headers });
    expect(saved.ok(), await saved.text()).toBeTruthy();
  }
  await page.goto(`${address}/edit`);
  const cells = page.locator('#nx-canvas > #nx-page > .nx-page-grid > .nx-cell');
  await expect(cells.first()).toHaveAttribute('data-id', metric);

  // Dragged by its handle in front of the metric.
  const handle = page.locator(`#nx-canvas .nx-cell[data-id="${view}"] .nx-drag`);
  const target = page.locator(`#nx-canvas .nx-cell[data-id="${metric}"]`);
  const from = await handle.boundingBox();
  const to = await target.boundingBox();
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + 10, from.y - 10, { steps: 5 });
  await page.mouse.move(to.x + 40, to.y + 5, { steps: 15 });
  const placed = page.waitForResponse((r) => r.url().endsWith('/place'));
  await page.mouse.up();
  expect((await placed).ok()).toBeTruthy();
  await expect(page.locator('.htmx-swapping, .htmx-settling')).toHaveCount(0);
  await expect(cells.first()).toHaveAttribute('data-id', view);

  // The metric made about half as wide by its right edge.
  const edge = page.locator(`#nx-canvas .nx-cell[data-id="${metric}"] .nx-resize`);
  const box = await edge.boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + 20);
  await page.mouse.down();
  await page.mouse.move(box.x - box.x / 2, box.y + 20, { steps: 10 });
  const resized = page.waitForResponse((r) => r.url().endsWith('/width'));
  await page.mouse.up();
  expect((await resized).ok()).toBeTruthy();
  await expect(page.locator(`#nx-canvas .nx-cell[data-id="${metric}"]`)).not.toHaveAttribute('data-width', '12');
  await shot(page, '99-page-canvas');

  // Kept: the page in that order, the metric a number, the view its rows.
  await page.goto(address);
  const shown = page.locator('#nx-page > .nx-page-grid > .nx-cell');
  await expect(shown.first()).toHaveAttribute('data-id', view);
  await expect(page.locator('.nx-metric-value')).toHaveText(/^\d+$/);
  await expect(page.locator('table.nx-page-table tbody tr')).toHaveCount(3);
  await shot(page, '99-page');
  expect(problems).toEqual([]);
});
