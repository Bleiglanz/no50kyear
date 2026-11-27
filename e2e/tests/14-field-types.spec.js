// SPDX-License-Identifier: MIT OR Apache-2.0

// The field types of plan 5.1 in the record form: a colour and an icon
// are picked, an appointment has its two inputs, a duration is typed, and
// a signature is drawn on the pad — uploaded as a picture when the line
// ends — then saved and shown. Works on the table that 03 built; it gets
// the fields here.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

// The table has the location field of 09, whose map asks for tiles: one transparent pixel.
const TILE = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==',
  'base64',
);

test('a colour, an icon, an appointment, a duration and a signature are given in the form', async ({ page, browserName }) => {
  const problems = watch(page);
  await page.route('http://tiles.invalid/**', (route) => route.fulfill({ contentType: 'image/png', body: TILE }));
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const table = `${ws}/a/inventory/t/tools_${browserName}`;

  await page.goto(`${table}/v/all`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  for (const [name, type] of [['Tint', 'color'], ['Mark', 'icon'], ['Slot', 'appointment'], ['Effort', 'duration'], ['Signed', 'signature']]) {
    const made = await page.request.post(`${table}/fields`, {
      form: { name, type },
      headers: { 'X-CSRF-Token': token },
    });
    expect(made.ok(), `${name}: ${await made.text()}`).toBeTruthy();
  }

  await page.goto(`${table}/v/all`);
  const id = await page.locator('#nx-grid tbody tr[data-id]').first().getAttribute('data-id');
  await page.goto(`${table}/v/all/r/${id}`);
  const form = page.locator('#nx-record form').first();

  // Picked by a click on the drawn swatch and icon.
  await form.locator('fieldset.nx-pictures').filter({ hasText: 'Tint' }).locator('label[title="#188038"]').click();
  await form.locator('fieldset.nx-pictures').filter({ hasText: 'Mark' }).locator('label[title="Truck"], label[title="Lorry"]').first().click();
  await form.locator('input[name="f.slot"]').fill('2026-12-01T09:00');
  await form.locator('input[name="f.slot.end"]').fill('2026-12-01T10:30');
  await form.locator('input[name="f.effort"]').fill('90 min');

  // A line on the pad: when it ends, the picture goes up and its number into the form.
  const pad = form.locator('canvas.nx-signature-pad');
  await pad.scrollIntoViewIfNeeded();
  const box = await pad.boundingBox();
  const uploaded = page.waitForResponse((r) => r.request().method() === 'POST' && r.url().includes('/files?name=signature.png'));
  await page.mouse.move(box.x + 20, box.y + 40);
  await page.mouse.down();
  for (let step = 1; step <= 10; step += 1) {
    await page.mouse.move(box.x + 20 + step * 15, box.y + 40 + (step % 2) * 25);
  }
  await page.mouse.up();
  expect((await uploaded).status()).toBe(201);
  await expect(form.locator('input[name="f.signed"]')).not.toHaveValue('');
  await shot(page, '97-field-types-form');

  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes(`/r/${id}`)),
    form.locator('button[type=submit]').click(),
  ]);

  await page.goto(`${table}/v/all`);
  const row = page.locator(`#nx-grid tr[data-id="${id}"]`);
  await expect(row.locator('td[data-f="tint"]')).toContainText('#188038');
  await expect(row.locator('td[data-f="mark"] svg.nx-icon')).toHaveCount(1);
  await expect(row.locator('td[data-f="slot"]')).toHaveText(/2026.12.01 09:00 – 10:30|01\.12\.2026 09:00 – 10:30/);
  await expect(row.locator('td[data-f="effort"]')).toHaveText('1:30');
  const signature = row.locator('td[data-f="signed"] img.nx-signature-img');
  await expect(signature).toHaveCount(1);
  // The picture is served, and is a picture.
  const served = await page.request.get(await signature.getAttribute('src'));
  expect(served.headers()['content-type']).toBe('image/png');
  await shot(page, '98-field-types-grid');
  expect(problems).toEqual([]);
});
