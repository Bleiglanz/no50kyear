// SPDX-License-Identifier: MIT OR Apache-2.0

// Live updates (plan 3.1): what someone changes elsewhere shows on an open
// page without a reload — a row of the grid is fetched again, the form of
// a record says that it is out of date, and a new record is announced.
// "Elsewhere" is a second page here. Works on the table that 03 built.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

// Opens an address and waits until the page's stream of events is open.
async function watching(page, address) {
  await Promise.all([
    page.waitForResponse((r) => r.url().includes('/events?') && r.status() === 200),
    page.goto(address),
  ]);
}

// Saves the form of a record with another name, on the other page.
async function rename(other, record, name) {
  await other.goto(record);
  const form = other.locator('#nx-record form').first();
  await form.locator('input[name="f.name"]').fill(name);
  await Promise.all([
    other.waitForResponse((r) => r.request().method() === 'PATCH'),
    form.locator('button[type=submit]').click(),
  ]);
}

test('a change made elsewhere shows on an open page', async ({ page, context, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const view = `${ws}/a/inventory/t/tools_${browserName}/v/all`;
  const other = await context.newPage();

  await watching(page, view);
  const row = page.locator('#nx-grid tbody tr[data-id]').first();
  const id = await row.getAttribute('data-id');
  await expect(page.locator('#nx-live-stale')).toBeHidden();

  // The row changes by itself.
  await rename(other, `${view}/r/${id}`, 'Hammer');
  await expect(page.locator(`#r${id} td[data-f="name"]`)).toHaveText('Hammer');

  // With the record's form open: the form says that it is older now.
  await watching(page, `${view}/r/${id}`);
  await expect(page.locator('#nx-live-record')).toBeHidden();
  await rename(other, `${view}/r/${id}`, 'Drill');
  await expect(page.locator('#nx-live-record')).toBeVisible();
  await expect(page.locator(`#r${id} td[data-f="name"]`)).toHaveText('Drill');
  await shot(page, '70-live-record-changed');

  // A record that is new is not put into the page: the page says so.
  await other.goto(view);
  await other.locator('a.nx-add-record').click();
  const form = other.locator('#nx-record form').first();
  await form.locator('input[name="f.name"]').fill('Saw');
  await Promise.all([
    other.waitForResponse((r) => r.request().method() === 'POST'),
    form.locator('button[type=submit]').click(),
  ]);
  await expect(page.locator('#nx-live-stale')).toBeVisible();
  await shot(page, '71-live-table-changed');
  expect(problems).toEqual([]);
});
