// SPDX-License-Identifier: MIT OR Apache-2.0

// The button script of the sample (exit criterion of 0.4): "Take one out"
// on a row of the view "Stock" books a stock movement through `nx` as the
// person who pressed it; since 0.5 the automation "Stock follows
// movements" lowers the item's stock in the same write.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('a button script makes a stock movement and changes the item', async ({ page }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;

  await page.goto(`${ws}/a/inventory/t/items/v/stock`);
  const row = page.locator('#nx-grid tbody tr').first();
  const stockCell = row.locator('td[data-f="stock"]');
  const before = Number((await stockCell.textContent()).trim() || '0');
  const movements = async () => {
    const answer = await page.request.get(`/_nx${ws}/a/inventory/t/stock_movements/records?limit=500`, {
      headers: { Accept: 'application/json' },
    });
    expect(answer.ok()).toBeTruthy();
    return (await answer.json()).records.length;
  };
  const movedBefore = await movements();

  await row.locator('button.nx-script-button', { hasText: 'Take one out' }).click();
  const dialog = page.locator('dialog.nx-dialog');
  await expect(dialog).toBeVisible();
  await shot(page, '99-button-script');
  await dialog.locator('button').first().click();
  await page.waitForLoadState('load');
  await expect(page.locator('#nx-grid tbody tr').first().locator('td[data-f="stock"]')).toHaveText(
    String(before - 1),
  );
  expect(await movements()).toBe(movedBefore + 1);
  expect(problems).toEqual([]);
});
