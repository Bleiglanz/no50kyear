// SPDX-License-Identifier: MIT OR Apache-2.0

// A view as a map (plan 7.2): the records with a place are points, close
// ones a group with their number; a click on a group zooms into it, a
// click on a point shows its columns, and its link opens the record.
// Works on the table that 09 gave a place ("Where", one record in
// Munich); two more places come here. The tiles are answered here.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

const TILE = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==',
  'base64',
);

test('a map shows groups and points, zooms into a group and opens a record', async ({ page, browserName }) => {
  const problems = watch(page);
  await page.route('http://tiles.invalid/**', (route) => route.fulfill({ contentType: 'image/png', body: TILE }));
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const table = `${ws}/a/inventory/t/tools_${browserName}`;

  await page.goto(`${table}/v/all`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  for (const [tool, lat, lon] of [['Press', '48.15', '11.6'], ['Crane', '52.52', '13.405']]) {
    const made = await page.request.post(`${table}/records?view=all`, {
      form: { _form: '1', back: '', 'f.name': tool, 'f.where': '', 'f.where.lat': lat, 'f.where.lon': lon },
      headers,
    });
    expect(made.ok(), await made.text()).toBeTruthy();
  }
  expect((await page.request.post(`${table}/views`, { form: { from: 'all', name: 'Map' }, headers })).ok()).toBeTruthy();
  const saved = await page.request.put(`${table}/v/map`, {
    form: { name: 'Map', internal_name: 'map', rev: '1', 'c.name.on': '1', no_filter: '1', map_location: 'where' },
    headers,
  });
  expect(saved.ok(), await saved.text()).toBeTruthy();

  // The first look takes in all three: Munich's two as a group, Crane alone.
  await page.goto(`${table}/v/map`);
  const map = page.locator('#nx-mapview');
  await expect(map.locator('.leaflet-tile-loaded').first()).toBeVisible();
  await expect(map).toContainText('Test tiles');
  const group = map.locator('.nx-map-group');
  await expect(group).toHaveCount(1);
  await expect(group).toHaveText('2');
  await expect(map.locator('path.nx-map-point')).toHaveCount(1);
  await shot(page, '94-map');

  // A click on the group: closer, two points there.
  await group.click();
  await expect(map.locator('.nx-map-group')).toHaveCount(0);
  await expect(map.locator('path.nx-map-point')).toHaveCount(2);

  // A point shows its columns; its link opens the record.
  // Which of the two is Press is not known: each is tried.
  const points = map.locator('path.nx-map-point');
  const press = map.locator('.nx-map-popup', { hasText: 'Press' });
  for (let i = 0; i < 2 && !(await press.isVisible()); i += 1) {
    await points.nth(i).click({ force: true });
    await expect(map.locator('.nx-map-popup').last()).toBeVisible();
  }
  await expect(press).toBeVisible();
  await expect(press.locator('dd')).toHaveText(['Press']);
  await press.locator('a').click();
  await expect(page.locator('#nx-record input[name="f.where.lat"]')).toHaveValue('48.15');
  expect(problems).toEqual([]);
});
