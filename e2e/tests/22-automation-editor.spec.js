// SPDX-License-Identifier: MIT OR Apache-2.0

// The automation editor (plan 6.1b): put together by pointing — every
// choice sends the form and the editor comes back as it is then; the
// buttons that add a part do the same. Saved, it is in the list, and it
// can be switched off and deleted.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('an automation is put together by pointing, saved, switched off and deleted', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const name = `Stock follows ${browserName}`;

  await page.goto(`${ws}/a/inventory/t/stock_movements/fields`);
  await page.locator('a.nx-automations-link').click();
  await page.locator('a.nx-automation-new').click();
  const editor = page.locator('#nx-automation');
  await editor.locator('input[name="name"]').fill(name);
  await editor.locator('input[name="ev.update"]').check();
  // Fields to watch appear for a change.
  await expect(editor.locator('input[name="watch"][value="quantity"]')).toBeVisible();
  await editor.locator('input[name="watch"][value="quantity"]').check();

  // The first action sets the stock of the linked item.
  await editor.locator('select[name="a.0.do"]').selectOption('update_linked');
  await expect(editor.locator('select[name="a.0.link"]')).toBeVisible();
  await editor.locator('select[name="a.0.link"]').selectOption('item');
  await editor.locator('button[name="do"][value="set_more.0"]').click();
  await editor.locator('select[name="a.0.s.0.f"]').selectOption('stock');
  await editor.locator('select[name="a.0.s.0.m"]').selectOption('add');
  await editor.locator('select[name="a.0.s.0.v.k"]').selectOption('field');
  await editor.locator('select[name="a.0.s.0.v.v"]').selectOption('quantity');
  // A test of the condition.
  await editor.locator('button[name="do"][value="cond_more"]').click();
  await editor.locator('select[name="c.0.f"]').selectOption('quantity');
  await editor.locator('select[name="c.0.op"]').selectOption('filled');
  await shot(page, '99-automation-editor');

  await editor.locator('button.nx-automation-save').click();
  await expect(page.locator('ol.nx-automation-versions li')).toHaveCount(1);
  await expect(page.locator('select[name="a.0.s.0.v.v"]')).toHaveValue('quantity');

  // In the list, switched off, then deleted.
  await page.goto(`${ws}/a/inventory/t/stock_movements/automations`);
  const row = page.locator('li.nx-row', { hasText: name });
  await row.locator('button', { hasText: 'Switch off' }).click();
  await expect(page.locator('li.nx-row', { hasText: name }).locator('.nx-tag')).toHaveText('off');
  await page.locator('li.nx-row', { hasText: name }).locator('a.nx-row-name').click();
  page.once('dialog', (dialog) => dialog.accept());
  await page.locator('#nx-automation form[hx-delete] button.nx-danger').click();
  await expect(page.locator('li.nx-row', { hasText: name })).toHaveCount(0);
  // A change made while the editor is on its way back replaces the
  // request before it (hx-sync), which htmx reports on the console.
  expect(problems.filter((p) => !/htmx:(sendAbort|afterRequest)/.test(p))).toEqual([]);
});
