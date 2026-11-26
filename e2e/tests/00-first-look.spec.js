// SPDX-License-Identifier: MIT OR Apache-2.0

// From an empty instance to the first record: log in, make an
// organization, install the sample, and look at every kind of page once.
// Each page is photographed into e2e/.state/shots, and nothing may go
// wrong in the console on the way.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test.describe.configure({ mode: 'serial' });

test('an administrator logs in and sees the start page', async ({ page }) => {
  const problems = watch(page);
  await page.goto('/');
  await expect(page).toHaveURL(/\/login/);
  await shot(page, '00-login');
  await login(page);
  await page.goto('/');
  await expect(page.locator('h1')).toHaveText('Your workspaces');
  await shot(page, '01-start');
  expect(problems).toEqual([]);
});

test('an organization is made and the sample installed', async ({ page }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/admin');
  await page.locator('form[action="/admin/organizations"] input[name=name]').fill('Acme');
  await page.locator('form[action="/admin/organizations"] button[type=submit]').click();
  // Making it leads to its page.
  await expect(page.locator('h1')).toHaveText('Acme');
  await expect(page).toHaveURL(/\/o\/\d+$/);
  await shot(page, '03-organization');
  await page.locator('#nx-sample button').click();
  await page.waitForURL(/\/w\/\d+$/);
  await expect(page.locator('h1')).toHaveText('Inventory');
  await shot(page, '04-workspace');
  expect(problems).toEqual([]);
});

test('the pages of the sample are looked at once', async ({ page }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const workspace = new URL(page.url()).pathname;
  const pages = [
    ['10-app', `${workspace}/a/inventory`],
    ['11-items', `${workspace}/a/inventory/t/items/v/all`],
    ['12-items-grouped', `${workspace}/a/inventory/t/items/v/by_category`],
    ['13-item', `${workspace}/a/inventory/t/items/r/1`],
    ['14-item-history', `${workspace}/a/inventory/t/items/r/1/history`],
    ['15-fields', `${workspace}/a/inventory/t/items/fields`],
    ['16-rules', `${workspace}/a/inventory/t/items/rules`],
    ['17-form-layout', `${workspace}/a/inventory/t/items/forms/default`],
    ['18-import', `${workspace}/a/inventory/t/items/import`],
    ['19-orders', `${workspace}/a/inventory/t/purchase_orders/v/all`],
    ['20-search', `${workspace}/search?q=bolt`],
    ['21-history', `${workspace}/history`],
    ['22-members', `${workspace}/settings/members`],
    ['23-api-keys', `${workspace}/settings/api-keys`],
    ['24-structure', `${workspace}/structure`],
    ['25-jobs', `${workspace}/jobs`],
    ['26-database-access', `${workspace}/settings/database`],
  ];
  for (const [name, address] of pages) {
    const answer = await page.goto(address);
    expect(answer.status(), address).toBe(200);
    await expect(page.locator('h1, h2').first(), address).toBeVisible();
    await shot(page, name);
  }
  expect(problems).toEqual([]);
});
