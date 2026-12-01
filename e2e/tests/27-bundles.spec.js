// SPDX-License-Identifier: MIT OR Apache-2.0

// App bundles and templates (plan 7.5): the gallery of the workspace shows
// the starter templates; the Inventory app is exported as a bundle from its
// page, uploaded through the import form of the workspace and compared with
// itself — everything alike, so there is nothing to write.
const fs = require('fs');
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('an app is exported as a bundle and compared with itself; the gallery shows the starters', async ({ page }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const workspace = new URL(page.url()).pathname.match(/^\/w\/\d+/)[0];

  // The gallery.
  await page.locator('a.nx-templates-link').click();
  await expect(page.locator('h1')).toHaveText('Templates');
  await expect(page.locator('[data-starter="inventory"]')).toBeVisible();
  await expect(page.locator('[data-starter="tasks"]')).toBeVisible();
  await shot(page, '97-templates');

  // The bundle of the app, as a download.
  await page.goto(`${workspace}/a/inventory`);
  const [download] = await Promise.all([
    page.waitForEvent('download'),
    page.locator('form.nx-bundle-export button').click(),
  ]);
  expect(download.suggestedFilename()).toBe('inventory.zip');
  const bundle = fs.readFileSync(await download.path());
  expect(bundle.subarray(0, 2).toString()).toBe('PK');

  // Uploaded and compared with the app it came from.
  await page.goto(workspace);
  const form = page.locator('form.nx-bundle-import');
  await form.locator('input[type="file"]').setInputFiles({
    name: 'inventory.zip',
    mimeType: 'application/zip',
    buffer: bundle,
  });
  await expect(form.locator('input[name="doc"]')).not.toHaveValue('');
  await form.locator('select[name="into"]').selectOption('inventory');
  await form.locator('button[type="submit"]').click();
  await expect(page.locator('h1')).toHaveText('Import over “Inventory”');
  await expect(page.locator('p.nx-empty')).toHaveText('The app already is what the bundle holds.');
  await expect(page.locator('form.nx-bundle-apply')).toHaveCount(0);
  await shot(page, '98-bundle-compared');
  expect(problems).toEqual([]);
});
