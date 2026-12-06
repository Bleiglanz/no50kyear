// SPDX-License-Identifier: MIT OR Apache-2.0

// Release 1.3: a row of the records that link to a record is changed in
// place inside its form — the row turns into an editor of its own, saved
// with that record's revision, and the form around it stays. Runs on the
// sample that the first look installs.
const { test, expect } = require('@playwright/test');
const { login, watch } = require('./helpers');

test('a linking record is changed in place in the form of another', async ({ page }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const workspace = new URL(page.url()).pathname;
  await page.goto(`${workspace}/a/inventory/t/items/r/1`);
  const grid = page.locator('table.nx-linked-grid').first();
  await expect(grid).toBeVisible();
  const row = grid.locator('tbody tr').first();
  await row.locator('button.nx-card-edit').click();
  const editor = grid.locator('tr.nx-linked-edit .nx-embedded-edit');
  await expect(editor).toBeVisible();
  const input = editor.locator('input[type="text"]').first();
  const before = await input.inputValue();
  await input.fill(before);
  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().endsWith('/card')),
    editor.locator('button', { hasText: 'Save' }).click(),
  ]);
  // The saved card in the row's place; the form around it is still there.
  await expect(grid.locator('tr.nx-linked-edit dl.nx-embedded-fields')).toBeVisible();
  await expect(page.locator('#nx-record form button[type=submit]').first()).toBeVisible();
  expect(problems).toEqual([]);
});
