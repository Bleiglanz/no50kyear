// SPDX-License-Identifier: MIT OR Apache-2.0

// Rich text (plan 3.4): text is typed and formatted in the editor of the
// record form, saved, shown as words in the grid and formatted in the form
// again. Works on the table that 03 built; it gets a rich text field here.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('a rich text is typed, formatted and saved', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const table = `${ws}/a/inventory/t/tools_${browserName}`;

  await page.goto(`${table}/v/all`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const field = await page.request.post(`${table}/fields`, {
    form: { name: 'Notes', type: 'rich_text' },
    headers: { 'X-CSRF-Token': token },
  });
  expect(field.ok()).toBeTruthy();

  // The first record's form: the editor stands where the text area was.
  await page.goto(`${table}/v/all`);
  const id = await page.locator('#nx-grid tbody tr[data-id]').first().getAttribute('data-id');
  await page.goto(`${table}/v/all/r/${id}`);
  const form = page.locator('#nx-record form').first();
  const area = form.locator('.nx-rich-area');
  await expect(area).toBeVisible();
  await expect(form.locator('textarea[name="f.notes"]')).toBeHidden();

  // A heading, then a line with one word in bold.
  await area.click();
  await page.keyboard.type('Care');
  await form.locator('.nx-rich-tools button[data-cmd="h2"]').click();
  await page.keyboard.press('End');
  await page.keyboard.press('Enter');
  await page.keyboard.type('Oil it ');
  await form.locator('.nx-rich-tools button[data-cmd="bold"]').click();
  await page.keyboard.type('weekly');
  await expect(area.locator('h2')).toHaveText('Care');
  await expect(area.locator('b, strong')).toHaveText('weekly');
  await shot(page, '95-rich-text-typed');

  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes(`/r/${id}`)),
    form.locator('button[type=submit]').click(),
  ]);

  // The grid has the words; the form has them formatted, as they were saved.
  await page.goto(`${table}/v/all`);
  await expect(page.locator(`#nx-grid tr[data-id="${id}"] td[data-f="notes"]`)).toHaveText('Care Oil it weekly');
  await page.goto(`${table}/v/all/r/${id}`);
  const saved = page.locator('#nx-record .nx-rich-area');
  await expect(saved.locator('h2')).toHaveText('Care');
  await expect(saved.locator('b, strong')).toHaveText('weekly');
  expect(problems).toEqual([]);
});
