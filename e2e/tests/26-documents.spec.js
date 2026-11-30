// SPDX-License-Identifier: MIT OR Apache-2.0

// The documents area (plan 7.4): a folder is made, two files are added to
// it through the upload control, the search finds one by the text in it,
// and a link to it gives the file to a browser without a session until it
// is ended.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('files are filed in a folder, found by their text and given out by a link', async ({ page, browser, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  await page.locator('a.nx-apps-documents').click();
  await expect(page.locator('h1')).toHaveText('Documents');

  const folder = `Drawings ${browserName}`;
  await page.locator('input[name="name"]').fill(folder);
  await page.locator('button', { hasText: 'Make folder' }).click();
  await expect(page.locator('h1')).toHaveText(folder);

  const word = `sprocket${browserName}`;
  await page.locator('input[type="file"][data-nx-documents]').setInputFiles([
    { name: 'gear.txt', mimeType: 'text/plain', buffer: Buffer.from(`A ${word} with 24 teeth`) },
    { name: 'note.txt', mimeType: 'text/plain', buffer: Buffer.from('nothing to see') },
  ]);
  const rows = page.locator('table.nx-documents tbody tr[data-doc]');
  await expect(rows).toHaveCount(2);
  await shot(page, '96-documents');

  // The text is found once the job has read it.
  await expect
    .poll(async () => {
      await page.goto(`${new URL(page.url()).pathname}?q=${word}`);
      return page.locator('table.nx-documents tbody tr[data-doc]').count();
    }, { timeout: 15000 })
    .toBe(1);
  await page.locator('table.nx-documents a', { hasText: 'gear.txt' }).click();
  await expect(page.locator('h1')).toHaveText('gear.txt');

  // A link, shown once; another browser without a session gets the file.
  await page.locator('input[name="days"]').fill('2');
  await page.locator('button', { hasText: 'Make a link' }).click();
  const link = page.locator('a.nx-share-link');
  await expect(link).toBeVisible();
  const address = new URL(await link.getAttribute('href'), page.url()).href;
  const stranger = await browser.newContext();
  const got = await stranger.request.get(address);
  expect(got.status()).toBe(200);
  expect(await got.text()).toContain(word);

  await page.reload();
  await page.locator('button', { hasText: 'End the links' }).click();
  await expect(page.locator('p.nx-note', { hasText: 'No link to this file' })).toBeVisible();
  expect((await stranger.request.get(address)).status()).toBe(404);
  await stranger.close();
  expect(problems).toEqual([]);
});
