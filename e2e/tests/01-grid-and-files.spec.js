// SPDX-License-Identifier: MIT OR Apache-2.0

// The two scripts of the pages: editing a cell of the grid (grid.js) and
// uploading a file in the record form (files.js). Runs after the first
// look, which installs the sample.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test.describe.configure({ mode: 'serial' });

async function items(page) {
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const workspace = new URL(page.url()).pathname;
  await page.goto(`${workspace}/a/inventory/t/items/v/all`);
  return workspace;
}

test('a cell of the grid is edited with the keyboard and stays changed', async ({ page, browserName }) => {
  const problems = watch(page);
  await items(page);
  const cell = page.locator('#r1 > td[data-f="name"]');
  // Each browser writes a text of its own: they share the database.
  const text = `Hex bolt M8 ${browserName}`;
  await expect(cell).not.toHaveText(text);
  await cell.dblclick();
  const input = page.locator('.nx-grid-editor input').first();
  await expect(input).toBeVisible();
  await input.fill(text);
  await input.press('Enter');
  await expect(cell).toHaveText(text);
  await shot(page, '30-cell-edited');
  await page.reload();
  await expect(page.locator('#r1 > td[data-f="name"]')).toHaveText(text);
  expect(problems).toEqual([]);
});

test('a number that is none is refused with a message and the cell keeps its value', async ({ page }) => {
  await items(page);
  const cell = page.locator('#r1 > td[data-f="stock"]');
  const before = (await cell.innerText()).trim();
  await cell.dblclick();
  const input = page.locator('.nx-grid-editor input').first();
  await input.fill('many');
  await input.press('Enter');
  await expect(page.locator('#nx-grid-msg')).not.toBeEmpty();
  await expect(cell).toHaveClass(/nx-cell-error/);
  // The row keeps what it had before the answer replaced it.
  await expect(page.locator('#r1 input[type=checkbox]')).toBeVisible();
  await shot(page, '31-cell-refused');
  await page.reload();
  await expect(page.locator('#r1 > td[data-f="stock"]')).toHaveText(before);
});

test('a file is uploaded in the record form and can be fetched again', async ({ page, browserName }) => {
  const name = `note-${browserName}.txt`;
  const problems = watch(page);
  const workspace = await items(page);
  await page.goto(`${workspace}/a/inventory/t/items/r/1`);
  await page.locator('input[type=file]').first().setInputFiles({
    name,
    mimeType: 'text/plain',
    buffer: Buffer.from('a note about hex bolts'),
  });
  const link = page.locator('a', { hasText: name }).first();
  await expect(link).toBeVisible();
  const answered = page.waitForResponse((r) => r.request().method() !== 'GET');
  await page.locator('form button[type=submit]', { hasText: 'Save' }).first().click();
  expect((await answered).status()).toBeLessThan(400);
  await page.waitForLoadState('networkidle');
  await page.goto(`${workspace}/a/inventory/t/items/r/1`);
  const saved = page.locator('a', { hasText: name }).first();
  await expect(saved).toBeVisible();
  await shot(page, '32-file-attached');
  const answer = await page.request.get(await saved.getAttribute('href'));
  expect(answer.status()).toBe(200);
  expect(await answer.text()).toBe('a note about hex bolts');
  expect(answer.headers()['x-content-type-options']).toBe('nosniff');
  expect(problems).toEqual([]);
});
