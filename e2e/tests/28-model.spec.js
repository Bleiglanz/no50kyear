// SPDX-License-Identifier: MIT OR Apache-2.0

// The data-model graph (plan 7.6): the Inventory app's tables are drawn
// with their links; a table dragged to another place stays there after a
// reload; dragging from a table's dot onto another fills the form for a
// new link; a click on a table's name opens its fields.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

async function centre(locator) {
  const box = await locator.boundingBox();
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

test('the data model is drawn, a table is moved and a link is started by dragging', async ({ page }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const workspace = new URL(page.url()).pathname.match(/^\/w\/\d+/)[0];
  await page.goto(`${workspace}/a/inventory`);
  await page.locator('a.nx-model-link').click();
  await expect(page.locator('h1')).toContainText('Data model');
  // The sample's tables (other tests add more to the app) and its links.
  for (const table of ['categories', 'storage_locations', 'suppliers', 'items', 'purchase_orders', 'order_lines', 'stock_movements']) {
    await expect(page.locator(`#nx-model g.nx-model-table[data-table="${table}"]`)).toHaveCount(1);
  }
  await expect(page.locator('#nx-model g.nx-model-edge[data-from="items"][data-to="categories"]')).toHaveCount(1);
  await expect(page.locator('#nx-model g.nx-model-edge[data-from="order_lines"][data-to="purchase_orders"]')).toHaveCount(1);
  await shot(page, '99-model');

  // Moved by its title.
  const items = page.locator('#nx-model g.nx-model-table[data-table="items"]');
  const before = await items.getAttribute('transform');
  const head = items.locator('rect.nx-model-head');
  // Grabbed near the left of its title: the canvas may show only part of it.
  const box = await head.boundingBox();
  const from = { x: box.x + 30, y: box.y + box.height / 2 };
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(from.x - 20, from.y + 30, { steps: 5 });
  await page.mouse.move(from.x - 40, from.y + 60, { steps: 5 });
  const saved = page.waitForResponse((r) => r.url().endsWith('/model/positions') && r.status() === 200);
  await page.mouse.up();
  await saved;
  const after = await page.locator('#nx-model g.nx-model-table[data-table="items"]').getAttribute('transform');
  expect(after).not.toBe(before);
  await page.reload();
  await expect(page.locator('#nx-model g.nx-model-table[data-table="items"]')).toHaveAttribute('transform', after);

  // A link started from the dot of Categories, let go over Storage locations.
  const dot = page.locator('#nx-model g.nx-model-table[data-table="categories"] circle.nx-model-handle');
  await dot.scrollIntoViewIfNeeded();
  const start = await centre(dot);
  // Its neighbour, which no test moves (Items is moved by every browser).
  const near = await page.locator('#nx-model g.nx-model-table[data-table="storage_locations"] rect.nx-model-box').boundingBox();
  const target = { x: near.x + 40, y: near.y + near.height / 2 };
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move((start.x + target.x) / 2, (start.y + target.y) / 2, { steps: 5 });
  await page.mouse.move(target.x, target.y, { steps: 5 });
  await expect(page.locator('#nx-model g.nx-model-table[data-table="storage_locations"]')).toHaveClass(/nx-model-target/);
  await page.mouse.up();
  const form = page.locator('form.nx-model-new-relation');
  await expect(form.locator('select[name="from"]')).toHaveValue('categories');
  await expect(form.locator('select[name="to"]')).toHaveValue('storage_locations');
  await expect(form.locator('input[name="name"]')).toBeFocused();
  await expect(page.locator('#nx-model line.nx-model-drawing')).toHaveCount(0);

  // A click on a name, without moving, opens the table's fields.
  await page.locator('#nx-model g.nx-model-table[data-table="suppliers"] a').click();
  await expect(page).toHaveURL(/\/a\/inventory\/t\/suppliers\/fields$/);
  expect(problems).toEqual([]);
});
