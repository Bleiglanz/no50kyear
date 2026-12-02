// SPDX-License-Identifier: MIT OR Apache-2.0

// The print canvas (plan 7.7): a block of a layout is placed, dragged to
// another spot and resized by its corner on the grid; the numbers of its
// controls follow and are saved. Each browser builds a table of its own.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('a block is placed, moved and resized on the grid of its part', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  await page.goto(`${ws}/a/inventory`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  const made = await page.request.post(`${ws}/a/inventory/tables`, { form: { name: `Canvas ${browserName}` }, headers });
  expect(made.ok()).toBeTruthy();
  const table = `${ws}/a/inventory/t/canvas_${browserName}`;
  expect((await page.request.post(`${table}/fields`, { form: { name: 'Name', type: 'text' }, headers })).ok()).toBeTruthy();
  // A record, for the preview beside the designer.
  const record = await page.request.post(`${table}/records?view=all`, { form: { _form: '1', back: '', 'f.name': 'Lathe' }, headers });
  expect(record.ok()).toBeTruthy();
  expect((await page.request.post(`${table}/prints`, { form: { name: 'Label' }, headers })).ok()).toBeTruthy();
  await page.goto(`${table}/prints/label`);
  const designer = page.locator('#nx-print-layout');

  // The heading of the header is placed: it gets a box on the header's canvas.
  await designer.locator('button[value="place:header.0"]').click();
  const box = designer.locator('.nx-print-canvas[data-part="header"] .nx-print-placed[data-placed="0"]');
  await expect(box).toBeVisible();
  const x = designer.locator('input[name="b.placed.0.x"]');
  const width = designer.locator('input[name="b.placed.0.width"]');
  const height = designer.locator('input[name="b.placed.0.height"]');
  await expect(x).toHaveValue('0');

  // Dragged 40 px to the right: 20 mm at 2 px a millimetre, on the grid of 5.
  await box.scrollIntoViewIfNeeded();
  const b = await box.boundingBox();
  await page.mouse.move(b.x + 10, b.y + 5);
  await page.mouse.down();
  await page.mouse.move(b.x + 30, b.y + 5, { steps: 4 });
  await page.mouse.move(b.x + 51, b.y + 5, { steps: 4 });
  await page.mouse.up();
  await expect(x).toHaveValue('20');

  // Resized by its corner: narrower, and as high as the grid allows.
  const corner = box.locator('.nx-print-resize');
  const c = await corner.boundingBox();
  // From 80 mm, 40 px to the left: 60 mm.
  const from = { x: c.x + c.width / 2, y: c.y + c.height / 2 };
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(from.x - 40, from.y + 4, { steps: 6 });
  await page.mouse.up();
  await expect(width).toHaveValue('60');
  await expect(height).not.toHaveValue('');
  await shot(page, '111-print-canvas');

  // Typed numbers move the box as well.
  await x.fill('30');
  await expect(box).toHaveCSS('left', '60px');

  // Saved as the controls say.
  const saved = page.waitForResponse((r) => r.request().method() === 'PUT');
  // After saving, the designer is loaded again.
  const reloaded = page.waitForEvent('framenavigated', (frame) => frame === page.mainFrame());
  await designer.locator('button[hx-put]').click();
  expect((await saved).status()).toBe(204);
  await reloaded;
  await page.waitForLoadState('load');
  await expect(page.locator('input[name="b.placed.0.x"]')).toHaveValue('30');
  await expect(page.locator('input[name="b.placed.0.width"]')).toHaveValue('60');
  expect(problems).toEqual([]);
});
