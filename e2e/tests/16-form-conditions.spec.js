// SPDX-License-Identifier: MIT OR Apache-2.0

// Conditions of a record form (plan 5.3): a field is shown only where its
// condition holds, another can be changed only where its condition holds,
// and the form follows while it is filled in. Builds a table of its own.
const { test, expect } = require('@playwright/test');
const { login, watch } = require('./helpers');

test('a field of the form shows and locks itself as the form is filled in', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  const name = `Tickets ${browserName}`;
  const made = await page.request.post(`${ws}/a/inventory/tables`, { form: { name }, headers });
  expect(made.ok()).toBeTruthy();
  const table = `${ws}/a/inventory/t/tickets_${browserName}`;
  for (const [field, type] of [['State', 'text'], ['Hours', 'number'], ['Reason', 'text']]) {
    const f = await page.request.post(`${table}/fields`, { form: { name: field, type }, headers });
    expect(f.ok(), await f.text()).toBeTruthy();
  }
  const layout = await page.request.put(`${table}/forms/default`, {
    form: {
      rev: '1', 't.0.label': '', 't.0.s.0.label': '', 't.0.s.0.columns': '1',
      't.0.s.0.i.0.kind': 'field', 't.0.s.0.i.0.field': 'state', 't.0.s.0.i.0.label': '', 't.0.s.0.i.0.width': '1',
      't.0.s.0.i.1.kind': 'field', 't.0.s.0.i.1.field': 'hours', 't.0.s.0.i.1.label': '', 't.0.s.0.i.1.width': '1',
      't.0.s.0.i.1.ef': 'state', 't.0.s.0.i.1.et': 'eq', 't.0.s.0.i.1.ev': 'open',
      't.0.s.0.i.2.kind': 'field', 't.0.s.0.i.2.field': 'reason', 't.0.s.0.i.2.label': '', 't.0.s.0.i.2.width': '1',
      't.0.s.0.i.2.vf': 'hours', 't.0.s.0.i.2.vt': 'gt', 't.0.s.0.i.2.vv': '8',
    },
    headers,
  });
  expect(layout.ok(), await layout.text()).toBeTruthy();

  await page.goto(`${table}/v/all/r/new`);
  const form = page.locator('#nx-record form').first();
  const hours = form.locator('input[name="f.hours"]');
  const reason = form.locator('input[name="f.reason"]');
  // Nothing typed: the hours are locked, the reason not shown.
  await expect(hours).toBeDisabled();
  await expect(reason).toBeHidden();
  await form.locator('input[name="f.state"]').fill('Open');
  await expect(hours).toBeEnabled();
  await hours.fill('12');
  await expect(reason).toBeVisible();
  await hours.fill('3');
  await expect(reason).toBeHidden();
  expect(problems).toEqual([]);
});
