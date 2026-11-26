// SPDX-License-Identifier: MIT OR Apache-2.0

// Print layouts (plan 3.7): a layout is made and changed in the designer,
// its preview is a PDF beside it, and the record form leads to the PDF of
// its record. Each browser builds a table of its own.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('a print layout is designed, previewed and prints a record', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  await page.goto(`${ws}/a/inventory`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  const made = await page.request.post(`${ws}/a/inventory/tables`, { form: { name: `Print ${browserName}` }, headers });
  expect(made.ok()).toBeTruthy();
  const table = `${ws}/a/inventory/t/print_${browserName}`;
  for (const [name, type] of [['Name', 'text'], ['Count', 'number']]) {
    expect((await page.request.post(`${table}/fields`, { form: { name, type }, headers })).ok()).toBeTruthy();
  }
  const record = await page.request.post(`${table}/records?view=all`, {
    form: { _form: '1', back: '', 'f.name': 'Lathe', 'f.count': '3' }, headers,
  });
  expect(record.ok()).toBeTruthy();

  // From the fields of the table to its print layouts, and a new one.
  await page.goto(`${table}/fields`);
  await page.locator('a.nx-print-link').click();
  await page.locator('input[name=name]').fill('Card');
  await page.locator('form button[type=submit]').last().click();
  await page.waitForURL(`**/prints/card`);
  const designer = page.locator('#nx-print-layout');
  await expect(designer.locator('[data-block="header.0"] textarea').first()).toHaveValue('{name}');

  // A block is added with a button; the page comes back with it.
  await designer.locator('select[name="new.body"]').selectOption('text');
  await designer.locator('button[value="add:body"]').click();
  const added = designer.locator('[data-block="body.1"]');
  await expect(added).toBeVisible();
  await added.locator('textarea').first().fill('Count: {count}');

  // The preview is a PDF in the frame beside it, of what the form says.
  const preview = page.waitForResponse((r) => r.url().endsWith('/prints/card/preview') && r.request().method() === 'POST');
  await designer.locator('button[type=submit]').click();
  const answer = await preview;
  expect(answer.status()).toBe(200);
  expect(answer.headers()['content-type']).toBe('application/pdf');
  await shot(page, '110-print-designer');

  // Saved, the record form leads to its document.
  const saved = page.waitForResponse((r) => r.request().method() === 'PUT');
  // After saving, the designer is loaded again.
  const reloaded = page.waitForEvent('framenavigated', (frame) => frame === page.mainFrame());
  await designer.locator('button[hx-put]').click();
  expect((await saved).status()).toBe(204);
  await reloaded;
  await page.waitForLoadState('load');
  await page.goto(`${table}/v/all`);
  const id = await page.locator('#nx-grid tbody tr[data-id]').first().getAttribute('data-id');
  await page.goto(`${table}/r/${id}`);
  const link = page.locator('a.nx-print-link', { hasText: 'Card' });
  await expect(link).toHaveAttribute('target', '_blank');
  const pdf = await page.request.get(await link.getAttribute('href'));
  expect(pdf.status()).toBe(200);
  expect(pdf.headers()['content-type']).toBe('application/pdf');
  const bytes = await pdf.body();
  expect(bytes.subarray(0, 5).toString()).toBe('%PDF-');
  expect(problems).toEqual([]);
});
