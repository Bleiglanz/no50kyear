// SPDX-License-Identifier: MIT OR Apache-2.0

// A view as a board (plan 3.2): a card is dragged to another column, the
// record has the column's value then, and a second page that shows the
// board follows without a reload. Works on the table that 03 built: its
// tools link to an item, and 05 left one tool without.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('a card is dragged to another column and another page follows', async ({ page, context, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const table = `${ws}/a/inventory/t/tools_${browserName}`;

  // A view of its own, made a board in its settings (as the pages send them).
  await page.goto(`${table}/v/all`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  const made = await page.request.post(`${table}/views`, { form: { from: 'all', name: 'Board' }, headers });
  expect(made.ok()).toBeTruthy();
  const saved = await page.request.put(`${table}/v/board`, {
    form: { name: 'Board', internal_name: 'board', rev: '1', 'c.name.on': '1', 'c.item.on': '1', no_filter: '1', board_by: 'item' },
    headers,
  });
  expect(saved.ok()).toBeTruthy();

  const other = await context.newPage();
  await Promise.all([
    other.waitForResponse((r) => r.url().includes('/events?') && r.status() === 200),
    other.goto(`${table}/v/board`),
  ]);
  await page.goto(`${table}/v/board`);
  const lanes = page.locator('#nx-board .nx-lane');
  await expect(lanes).toHaveCount(2);
  const none = lanes.nth(0);
  const linked = lanes.nth(1);
  await expect(none.locator('.nx-kcard-title')).toHaveText(['Saw']);
  await expect(linked.locator('.nx-kcard-title')).toHaveText(['Drill']);
  // The settings say what the board is made of.
  await page.locator('a.nx-view-settings').click();
  await expect(page.locator('#nx-panel select[name="board_by"]')).toHaveValue('item');
  await page.goto(`${table}/v/board`);

  // Saw is dragged onto the column of Drill.
  const card = none.locator('.nx-kcard').first();
  const target = linked.locator('.nx-kcard').first();
  const from = await card.boundingBox();
  const to = await target.boundingBox();
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + from.width / 2 + 10, from.y + from.height / 2 + 10, { steps: 4 });
  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes('/move')),
    (async () => {
      // Onto the lower half of the card there: behind it.
      await page.mouse.move(to.x + to.width / 2, to.y + to.height / 4, { steps: 12 });
      await page.mouse.move(to.x + to.width / 2, to.y + to.height * 0.8, { steps: 6 });
      await page.mouse.up();
    })(),
  ]);
  // Both cards are in the item's column now (in which order depends on
  // where exactly the card was let go; the Rust tests have the order).
  await expect(linked.locator('.nx-kcard')).toHaveCount(2);
  await expect(linked).toContainText('Saw');
  await expect(linked).toContainText('Drill');
  await expect(none.locator('.nx-kcard')).toHaveCount(0);
  await shot(page, '80-board-moved');
  // The other page shows it without a reload; and it is the record that changed.
  await expect(other.locator('#nx-board .nx-lane').nth(1).locator('.nx-kcard')).toHaveCount(2);
  await page.goto(`${table}/v/all`);
  await expect(page.locator('#nx-grid td[data-f="item"] a.nx-link')).toHaveCount(2);
  expect(problems).toEqual([]);
});
