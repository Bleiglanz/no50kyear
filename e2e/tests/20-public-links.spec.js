// SPDX-License-Identifier: MIT OR Apache-2.0

// Public links (plan 5.7): the administrator makes a read-only link to a
// view under its settings; a browser that is signed in nowhere opens the
// address and sees the records as a table, and after "Revoke" nothing.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('a view is shared by a public link and the link is revoked', async ({ page, browser, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;

  await page.goto(`${ws}/a/inventory/t/items/v/all/links`);
  await page.locator('input[name="label"]').fill(`Shelf list ${browserName}`);
  await page.locator('form.nx-form button[type="submit"]').click();
  const shown = page.locator('#nx-public-link code');
  await expect(shown).toBeVisible();
  const address = await shown.textContent();
  expect(address).toMatch(/^\/p\/[A-Za-z0-9_-]+$/);
  await shot(page, '99-public-link-made');

  // Someone without an account.
  const stranger = await browser.newContext();
  const outside = await stranger.newPage();
  const strangers = watch(outside);
  await outside.goto(address);
  await expect(outside.locator('h1')).toHaveText(`Shelf list ${browserName}`);
  await expect(outside.locator('main.nx-public table tbody tr').first()).toBeVisible();
  await expect(outside.locator('a[href^="/w/"]')).toHaveCount(0);
  await shot(outside, '99-public-link');

  // Revoked: the address leads nowhere.
  await page.reload();
  const row = page.locator('.nx-row', { hasText: `Shelf list ${browserName}` });
  page.once('dialog', (dialog) => dialog.accept());
  await row.locator('button.nx-danger').click();
  await expect(page.locator('.nx-row', { hasText: `Shelf list ${browserName}` })).toHaveCount(0);
  const gone = await outside.goto(address);
  expect(gone.status()).toBe(404);
  await stranger.close();
  expect(problems).toEqual([]);
  // The 404 is the answer asked for; nothing else may go wrong outside.
  expect(strangers.filter((p) => !p.includes('404'))).toEqual([]);
});
