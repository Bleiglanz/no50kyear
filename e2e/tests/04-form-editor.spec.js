// SPDX-License-Identifier: MIT OR Apache-2.0

// The form editor (plan 2.10): a builder reads the help at its top, gives
// the form a heading, takes a field out and saves; the form of a record is
// then laid out so. The automatic form comes back at the end. Works on the
// table that the tests of 03 built.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test.describe.configure({ mode: 'serial' });

// Presses a button of the editor and waits for the page it answers with.
async function press(page, button, method = 'GET') {
  await Promise.all([
    page.waitForResponse((r) => r.request().method() === method && r.url().includes('/forms/default')),
    button.click(),
  ]);
}

test('a form is laid out in the editor and a record opens with it', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const table = `${ws}/a/inventory/t/tools_${browserName}`;
  const editor = page.locator('#nx-form-layout');

  await page.goto(`${table}/forms/default`);
  // The help is open without a click, and says something.
  await expect(page.locator('details.nx-help[open] li')).toHaveCount(4);
  await expect(page.locator('#nx-form-left')).toHaveCount(0);

  // A heading is added: the page comes back with it, nothing is saved yet.
  await editor.locator('select[name="new.0.0"]').selectOption('heading');
  await press(page, editor.locator('button[name=do][value="add:0.0"]'));
  await editor.locator('input[name="t.0.s.0.i.2.text"]').fill('Details');
  // The linked item is taken out, and is then listed as left out.
  await press(page, editor.locator('button[name=do][value="del:0.0.1"]'));
  await expect(page.locator('#nx-form-left span[data-left=item]')).toBeVisible();
  await expect(editor.locator('input[name="t.0.s.0.i.1.text"]')).toHaveValue('Details');
  await shot(page, '60-form-editor');
  // Dragged by its handle (release 1.2): the heading to the top and back.
  const first = editor.locator('[data-drag="0.0.0"]');
  await Promise.all([
    page.waitForResponse((r) => r.url().includes('do=move')),
    editor.locator('[data-drag="0.0.1"] .nx-drag-handle').dragTo(first),
  ]);
  await expect(editor.locator('input[name="t.0.s.0.i.0.text"]')).toHaveValue('Details');
  await Promise.all([
    page.waitForResponse((r) => r.url().includes('do=move')),
    editor.locator('[data-drag="0.0.0"] .nx-drag-handle').dragTo(editor.locator('[data-drag="0.0.1"]')),
  ]);
  await expect(editor.locator('input[name="t.0.s.0.i.1.text"]')).toHaveValue('Details');

  await press(page, editor.locator('button[type=submit]:not([name])'), 'PUT');
  await expect(editor.locator('button[name=auto]')).toBeVisible();

  // The record's form: the heading is there, the item is not.
  await page.goto(`${table}/v/all`);
  const id = await page.locator('#nx-grid tbody tr[data-id]').first().getAttribute('data-id');
  await page.goto(`${table}/r/${id}`);
  const form = page.locator('#nx-record form').first();
  await expect(form.locator('input[name="f.name"]')).toBeVisible();
  await expect(form.locator('h3.nx-form-heading')).toHaveText('Details');
  await expect(form.locator('[name="f.item"]')).toHaveCount(0);
  await shot(page, '61-form-laid-out');

  // Back to the automatic form: every field again.
  await page.goto(`${table}/forms/default`);
  page.once('dialog', (dialog) => dialog.accept());
  await press(page, editor.locator('button[name=auto]'), 'PUT');
  await page.goto(`${table}/r/${id}`);
  await expect(page.locator('#nx-record form').first().locator('[name="f.item"]')).toHaveCount(1);
  expect(problems).toEqual([]);
});
