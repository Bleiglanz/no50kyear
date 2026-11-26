// SPDX-License-Identifier: MIT OR Apache-2.0

// The list of the records that link to a record: a small grid that the
// form loads into itself (htmx), with a link that adds a record with the
// link filled in. Runs after the first look, which installs the sample.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('the form of a record loads its linked records as a small grid and stays a form', async ({ page }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const workspace = new URL(page.url()).pathname;
  // An item of the sample has the stock movements and order lines that name it.
  await page.goto(`${workspace}/a/inventory/t/items/r/1`);
  const list = page.locator('.nx-linked-list').first();
  await expect(list).toBeVisible();
  // Loaded: the grid, or the note that there is none — and the link that adds one.
  await expect(list.locator('table.nx-linked-grid, span.nx-note').first()).toBeVisible();
  const add = list.locator('a.nx-add-linked');
  await expect(add).toBeVisible();
  // The form around it is still there, with its button.
  await expect(page.locator('#nx-record form button[type=submit]').first()).toBeVisible();
  await shot(page, '40-linked-records');
  // Adding leads to a new record of the other table with this item chosen.
  await add.click();
  await expect(page.locator('#nx-record select option[selected][value="#1"]')).toHaveCount(1);
  await shot(page, '41-linked-record-new');
  expect(problems).toEqual([]);
});
