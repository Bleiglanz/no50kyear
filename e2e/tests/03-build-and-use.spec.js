// SPDX-License-Identifier: MIT OR Apache-2.0

// What a builder and the people of a workspace do, through the pages
// (plan 2.14): a table with a relation is built and gets a record; a view
// is filtered and grouped; a file is imported; someone who only reads is
// refused what they may not do. Runs after the first look, which installs
// the sample. Backup and restore are commands, not pages: the Rust tests
// have them.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test.describe.configure({ mode: 'serial' });

async function workspace(page) {
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  return new URL(page.url()).pathname;
}

// Sends a form and waits for the answer: going elsewhere at once would
// take the request back before the server has it.
async function send(page, form) {
  await Promise.all([
    page.waitForResponse((r) => r.request().method() !== 'GET'),
    form.locator('button[type=submit]').click(),
  ]);
}

test('a table with a link to another table is built and gets a record', async ({ page, browserName }) => {
  const problems = watch(page);
  const ws = await workspace(page);
  // Each browser builds a table of its own: they share the database.
  const table = `tools_${browserName}`;
  await page.goto(`${ws}/a/inventory`);
  const create = page.locator(`form[action="${ws}/a/inventory/tables"]`);
  await create.locator('input[name=name]').fill(`Tools ${browserName}`);
  await send(page, create);
  await page.goto(`${ws}/a/inventory`);
  await expect(page.locator(`a.nx-card[data-table="${table}"]`)).toBeVisible();

  const fields = `${ws}/a/inventory/t/${table}/fields`;
  for (const [name, type, target] of [['Name', 'text', null], ['Item', 'link_one', 'Items']]) {
    await page.goto(fields);
    const form = page.locator(`form[action="${fields}"]`);
    await form.locator('input[name=name]').fill(name);
    await form.locator('select[name=type]').selectOption(type);
    if (target) await form.locator('select[name=target]').selectOption({ label: target });
    await send(page, form);
    await page.goto(fields);
    await expect(page.locator('a.nx-row-name', { hasText: name })).toBeVisible();
  }
  await shot(page, '50-built-fields');

  // A record, in the form of the panel: a text and a linked item.
  await page.goto(`${ws}/a/inventory/t/${table}/v/all`);
  await page.locator('a.nx-add-record').click();
  const form = page.locator('#nx-record form').first();
  await form.locator('input[name="f.name"]').fill('Drill');
  await form.locator('select[name="f.item"]').selectOption({ index: 1 });
  await form.locator('button[type=submit]').click();
  const row = page.locator('#nx-grid tbody tr').first();
  await expect(row.locator('td[data-f="name"]')).toHaveText('Drill');
  await expect(row.locator('td[data-f="item"] a.nx-link')).toBeVisible();
  await shot(page, '51-built-record');
  // The item shows the tool that links to it, in the small grid of its form.
  await row.locator('td[data-f="item"] a.nx-link').click();
  await expect(page.locator('.nx-linked-grid td', { hasText: 'Drill' }).first()).toBeVisible();
  expect(problems).toEqual([]);
});

test('a view is filtered by a field and shown in groups', async ({ page }) => {
  const problems = watch(page);
  const ws = await workspace(page);
  await page.goto(`${ws}/a/inventory/t/items/v/all`);
  const all = await page.locator('#nx-grid tbody tr[data-id]').count();
  const filter = page.locator('form.nx-filter');
  await filter.locator('select[name=field]').selectOption('name');
  await filter.locator('select[name=test]').selectOption('contains');
  await filter.locator('input[name=value]').fill('bolt');
  await filter.locator('button[type=submit]').click();
  await expect(page).toHaveURL(/filter=/);
  const names = await page.locator('#nx-grid tbody tr[data-id] td[data-f="name"]').allTextContents();
  expect(names.length).toBeGreaterThan(0);
  expect(names.length).toBeLessThan(all);
  for (const name of names) expect(name.toLowerCase()).toContain('bolt');
  await shot(page, '52-filtered');

  // The saved view of the sample groups the items by their category.
  await page.goto(`${ws}/a/inventory/t/items/v/by_category`);
  const groups = page.locator('tbody.nx-group-body');
  expect(await groups.count()).toBeGreaterThan(1);
  await expect(groups.first().locator('.nx-group-count')).toBeVisible();
  // A group opens and closes where it stands.
  const first = groups.first();
  const before = await first.locator('tr[data-id]').count();
  await first.locator('a.nx-group-toggle').click();
  await expect.poll(async () => page.locator('tbody.nx-group-body').first().locator('tr[data-id]').count()).not.toBe(before);
  await shot(page, '53-grouped');
  expect(problems).toEqual([]);
});

test('a file is uploaded, checked and imported', async ({ page, browserName }) => {
  const problems = watch(page);
  const ws = await workspace(page);
  const address = `${ws}/a/inventory/t/items/import`;
  await page.goto(address);
  await page.locator('input[type=file]').setInputFiles({
    name: `more-${browserName}.csv`,
    mimeType: 'text/csv',
    buffer: Buffer.from(`Name,Number\nImported ${browserName},IMP-${browserName}\n`),
  });
  // The file is uploaded at once; then the form knows its number.
  await expect(page.locator('input[name=doc]')).not.toHaveValue('');
  await page.locator(`form[action="${address}"] button[type=submit]`).click();
  // The columns found their fields by name.
  await expect(page.locator('select[name="map.0"]')).toHaveValue('name');
  await page.locator('button[name=run]').click();
  const report = page.locator('.nx-import-report');
  await expect(report.locator('li[data-count=created]')).toContainText('1');
  await expect(report.locator('li[data-count=rejected]')).toContainText('0');
  await shot(page, '54-import-checked');
  await page.locator('#nx-import-apply button[type=submit]').click();
  await expect(page.locator('.nx-import-report[data-applied]')).toBeVisible();
  await page.goto(`${ws}/a/inventory/t/items/v/all?q=IMP-${browserName}`);
  await expect(page.locator('#nx-grid tbody tr[data-id] td[data-f="name"]')).toHaveText([`Imported ${browserName}`]);
  expect(problems).toEqual([]);
});

test('someone who only reads sees the records and is refused what they may not do', async ({ page, browser, browserName }) => {
  const ws = await workspace(page);
  // The administrator invites a reader; without a mail server the page shows the link.
  await page.goto(`${ws}/settings/members`);
  const invite = page.locator(`form[action="${ws}/settings/members"]`);
  await invite.locator('input[name=email]').fill(`reader-${browserName}@example.org`);
  await invite.locator('select[name=base_role]').selectOption('viewer');
  await invite.locator('button[type=submit]').click();
  const link = await page.locator('#nx-invitation-link code').textContent();
  expect(link).toMatch(/^\/invite\//);

  // The reader, in a browser of their own.
  const context = await browser.newContext({ baseURL: 'http://127.0.0.1:8099', locale: 'en-GB' });
  const reader = await context.newPage();
  await reader.goto(link);
  await reader.locator('input[name=display_name]').fill(`Reader ${browserName}`);
  await reader.locator('input[name=password]').fill(`a long password for ${browserName} 4711`);
  await reader.locator('button[type=submit]').click();
  await reader.waitForURL((url) => !url.pathname.startsWith('/invite'));

  // They read the items, and nothing offers them a change.
  const view = `${ws}/a/inventory/t/items/v/all`;
  const answer = await reader.goto(view);
  expect(answer.status()).toBe(200);
  expect(await reader.locator('#nx-grid tbody tr[data-id]').count()).toBeGreaterThan(0);
  await expect(reader.locator('a.nx-add-record')).toHaveCount(0);
  await expect(reader.locator('a.nx-bulk')).toHaveCount(0);
  await expect(reader.locator('.nx-row-delete')).toHaveCount(0);
  await shot(reader, '55-reader');
  // What only administrators have is not there for them.
  for (const address of [`${ws}/a/inventory/t/items/rules`, `${ws}/settings/members`, `${ws}/settings/database`]) {
    const refused = await reader.goto(address);
    expect([403, 404], address).toContain(refused.status());
  }
  // And a change sent past the page is refused by the server, token and all.
  await reader.goto(view);
  const csrf = JSON.parse(await reader.locator('body').getAttribute('hx-headers'))['x-csrf-token'];
  const made = await reader.request.post(`${ws}/a/inventory/t/items/records?view=all`, {
    headers: { 'x-csrf-token': csrf },
    form: { _form: '1', back: '', 'f.name': 'Not allowed' },
  });
  expect(made.status()).toBe(403);
  const gone = await reader.request.delete(`${ws}/a/inventory/t/items/r/1`, { headers: { 'x-csrf-token': csrf } });
  expect(gone.status()).toBe(403);
  await context.close();
});
