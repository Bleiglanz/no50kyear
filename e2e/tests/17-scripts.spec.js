// SPDX-License-Identifier: MIT OR Apache-2.0

// Browser scripts (plan 5.5): a button script is written in the editor,
// which checks it against the app's tables with TypeScript and finds a
// table that does not exist; corrected and published, its button in the
// record form makes a record through `nx` and says so. All of it under the
// page's Content Security Policy. Builds a table of its own.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('a script is checked in the editor, published, and run by its button', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  const tableName = `notes_${browserName}`;
  const made = await page.request.post(`${ws}/a/inventory/tables`, { form: { name: `Notes ${browserName}` }, headers });
  expect(made.ok()).toBeTruthy();
  const table = `${ws}/a/inventory/t/${tableName}`;
  const field = await page.request.post(`${table}/fields`, { form: { name: 'Text', type: 'text' }, headers });
  expect(field.ok(), await field.text()).toBeTruthy();
  const script = `note_${browserName}`;
  const created = await page.request.post(`${ws}/a/inventory/scripts`, {
    form: { name: `Note ${browserName}`, kind: 'button' },
    headers,
  });
  expect(created.ok(), await created.text()).toBeTruthy();

  // The editor: CodeMirror over the text area, and the checker at work.
  await page.goto(`${ws}/a/inventory/scripts/${script}`);
  const editor = page.locator('.nx-editor .cm-content');
  await expect(editor).toBeVisible();
  const status = page.locator('#nx-editor-status');
  await expect(status).toHaveAttribute('data-count', '0', { timeout: 30_000 });
  const source = (name) =>
    `/** @param {nx.ButtonContext} ctx */\nexport default async function (ctx) {\n` +
    `  const made = await nx.table('${name}').create({ text: 'from a button' });\n` +
    `  nx.ui.toast('Made ' + made.id);\n}\n`;
  await editor.click();
  await page.keyboard.press('ControlOrMeta+a');
  await page.keyboard.press('Delete');
  await page.locator('.nx-editor .cm-content').evaluate((el, text) => {
    const view = el.closest('.nx-editor').nxView;
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } });
  }, source('nowhere'));
  await expect(status).not.toHaveAttribute('data-count', '0', { timeout: 30_000 });
  await expect(page.locator('.cm-lintRange-error').first()).toBeVisible();
  await shot(page, '99-script-problem');
  await page.locator('.nx-editor .cm-content').evaluate((el, text) => {
    const view = el.closest('.nx-editor').nxView;
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } });
  }, source(tableName));
  await expect(status).toHaveAttribute('data-count', '0', { timeout: 30_000 });
  await Promise.all([
    page.waitForURL(`**/scripts/${script}`),
    page.locator('button', { hasText: 'Save and publish' }).click(),
  ]);
  await expect(page.locator('#nx-script-state')).toContainText('version 1 runs');

  // Its button in the form of a record of the table.
  const layout = await page.request.put(`${table}/forms/default`, {
    form: {
      't.0.label': '', 't.0.s.0.label': '', 't.0.s.0.columns': '1',
      't.0.s.0.i.0.kind': 'field', 't.0.s.0.i.0.field': 'text', 't.0.s.0.i.0.label': '', 't.0.s.0.i.0.width': '1',
      't.0.s.0.i.1.kind': 'button', 't.0.s.0.i.1.label': 'Make a note', 't.0.s.0.i.1.script': script,
    },
    headers,
  });
  expect(layout.ok(), await layout.text()).toBeTruthy();
  const first = await page.request.post(`${table}/records?view=all`, {
    form: { _form: '1', back: '', 'f.text': 'first' },
    headers,
  });
  expect(first.ok()).toBeTruthy();
  await page.goto(`${table}/v/all`);
  await page.locator('#nx-grid tbody tr').first().locator('a.nx-row-open').click();
  const button = page.locator('#nx-record button.nx-script-button', { hasText: 'Make a note' });
  await expect(button).toBeEnabled();
  await button.click();
  await expect(page.locator('#nx-messages')).toContainText('Made 2');
  await shot(page, '99-script-ran');
  const listed = await page.request.get(`/_nx${ws}/a/inventory/t/${tableName}/records?where=${encodeURIComponent(JSON.stringify({ text: 'from a button' }))}`);
  expect((await listed.json()).records).toHaveLength(1);
  // Leaving the editor while its TypeScript worker still loads makes
  // Firefox abort that request (NS_BINDING_ABORTED): no fault of the page.
  expect(problems.filter((p) => !/NS_BINDING_ABORTED/.test(p))).toEqual([]);
});
