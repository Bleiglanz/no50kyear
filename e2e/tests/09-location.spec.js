// SPDX-License-Identifier: MIT OR Apache-2.0

// Location (plan 3.5): an address is typed, the point is set by a click on
// the map (the server of these tests has a tile source; the tiles are
// answered here), the place is saved and shown. Works on the table that
// 03 built; it gets a location field here.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

// The smallest PNG there is: one transparent pixel.
const TILE = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==',
  'base64',
);

test('a place is typed, set on the map and saved', async ({ page, browserName }) => {
  const problems = watch(page);
  await page.route('http://tiles.invalid/**', (route) => route.fulfill({ contentType: 'image/png', body: TILE }));
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const table = `${ws}/a/inventory/t/tools_${browserName}`;

  await page.goto(`${table}/v/all`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const field = await page.request.post(`${table}/fields`, {
    form: { name: 'Where', type: 'location' },
    headers: { 'X-CSRF-Token': token },
  });
  expect(field.ok()).toBeTruthy();

  await page.goto(`${table}/v/all`);
  const id = await page.locator('#nx-grid tbody tr[data-id]').first().getAttribute('data-id');
  await page.goto(`${table}/v/all/r/${id}`);
  const form = page.locator('#nx-record form').first();
  const place = form.locator('fieldset.nx-location');
  await place.locator('input[name="f.where"]').fill('Workshop, shelf 4');

  // The map comes with Leaflet; a click in it writes the coordinates.
  const map = place.locator('.nx-map');
  await expect(map.locator('.leaflet-tile-loaded').first()).toBeVisible();
  await expect(map).toContainText('Test tiles');
  await map.click({ position: { x: 120, y: 80 } });
  const lat = place.locator('input[name="f.where.lat"]');
  const lon = place.locator('input[name="f.where.lon"]');
  await expect(lat).not.toHaveValue('');
  await expect(lon).not.toHaveValue('');
  await expect(map.locator('path.leaflet-interactive')).toHaveCount(1);
  // Typed coordinates are what is saved.
  await lat.fill('48.137154');
  await lon.fill('11,576124');
  await shot(page, '96-location-typed');

  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes(`/r/${id}`)),
    form.locator('button[type=submit]').click(),
  ]);

  await page.goto(`${table}/v/all`);
  await expect(page.locator(`#nx-grid tr[data-id="${id}"] td[data-f="where"]`))
    .toHaveText('Workshop, shelf 4 (48.137154, 11.576124)');
  await page.goto(`${table}/v/all/r/${id}`);
  await expect(page.locator('input[name="f.where.lon"]')).toHaveValue('11.576124');
  expect(problems).toEqual([]);
});
