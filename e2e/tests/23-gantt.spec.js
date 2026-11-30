// SPDX-License-Identifier: MIT OR Apache-2.0

// A view as a Gantt chart (plan 7.1): a bar is dragged two days later,
// the end of another is dragged a day later, a dependency is drawn from
// one bar to the other and taken away again by a click on its arrow, and
// a click on a bar opens its record. Works on the table that 03 built; it
// gets its dates and a link to itself here.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

// The table has a place since 09: its form shows a map, whose tiles are
// answered here as there.
const TILE = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==',
  'base64',
);

test('a bar is moved and stretched, and a dependency drawn and taken away', async ({ page, browserName }) => {
  const problems = watch(page);
  await page.route('http://tiles.invalid/**', (route) => route.fulfill({ contentType: 'image/png', body: TILE }));
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const name = `tools_${browserName}`;
  const table = `${ws}/a/inventory/t/${name}`;

  await page.goto(`${table}/v/all`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  for (const form of [
    { name: 'Begins', type: 'date' },
    { name: 'Ends', type: 'date' },
    { name: 'After', type: 'link_many', target: name, many_to_many: '1', reverse_name: 'Before' },
  ]) {
    const made = await page.request.post(`${table}/fields`, { form, headers });
    expect(made.ok(), await made.text()).toBeTruthy();
  }
  for (const [tool, begins, ends] of [['Drill', '2026-11-10', '2026-11-12'], ['Saw', '2026-11-16', '2026-11-18']]) {
    const made = await page.request.post(`${table}/records?view=all`, {
      form: { _form: '1', back: '', 'f.name': tool, 'f.begins': begins, 'f.ends': ends },
      headers,
    });
    expect(made.ok()).toBeTruthy();
  }
  expect((await page.request.post(`${table}/views`, { form: { from: 'all', name: 'Gantt' }, headers })).ok()).toBeTruthy();
  const saved = await page.request.put(`${table}/v/gantt`, {
    form: {
      name: 'Gantt', internal_name: 'gantt', rev: '1', 'c.name.on': '1', no_filter: '1',
      gantt_start: 'begins', gantt_end: 'ends', gantt_depends: 'after',
    },
    headers,
  });
  expect(saved.ok(), await saved.text()).toBeTruthy();

  // Days from Monday the 2nd, 28 pixels each.
  await page.goto(`${table}/v/gantt?at=2026-11-12&span=day`);
  const label = (tool) => page.locator('#nx-gantt .nx-gantt-label', { hasText: tool });
  await expect(label('Drill')).toBeVisible();
  const id = async (tool) => label(tool).getAttribute('data-id');
  const bar = async (tool) => page.locator(`#nx-gantt .nx-gbar[data-id="${await id(tool)}"]`);
  const box = async (tool) => (await bar(tool)).locator('.nx-gbar-box');
  await expect(await box('Drill')).toHaveAttribute('x', '224');
  await expect(await box('Saw')).toHaveAttribute('width', '84');

  // Live updates may put the chart in again while it is measured: the
  // same layout, so it is measured once more.
  const where = async (locator) => {
    let found = null;
    await expect.poll(async () => (found = await locator.boundingBox())).not.toBeNull();
    return found;
  };
  const drag = async (locator, dx, dy, path) => {
    const at = await where(locator);
    const x = at.x + at.width / 2;
    const y = at.y + at.height / 2;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await Promise.all([
      page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes(path)),
      (async () => {
        await page.mouse.move(x + dx, y + dy, { steps: 8 });
        await page.mouse.up();
      })(),
    ]);
  };

  // Drill, two days later.
  await drag(await box('Drill'), 56, 0, '/gantt/move');
  await expect(await box('Drill')).toHaveAttribute('x', '280');
  // Saw ends a day later.
  await drag((await bar('Saw')).locator('[data-stretch]'), 28, 0, '/gantt/end');
  await expect(await box('Saw')).toHaveAttribute('width', '112');

  // Saw waits for Drill: a line from Drill's dot onto Saw.
  const dot = await where((await bar('Drill')).locator('[data-link-handle]'));
  const target = await where(await box('Saw'));
  await drag((await bar('Drill')).locator('[data-link-handle]'),
    target.x + target.width / 2 - (dot.x + dot.width / 2),
    target.y + target.height / 2 - (dot.y + dot.height / 2),
    '/gantt/link');
  await expect(page.locator('#nx-gantt .nx-gantt-arrow')).toHaveCount(1);
  await shot(page, '93-gantt-linked');

  // A click on the arrow takes it away, once confirmed.
  page.once('dialog', (dialog) => dialog.accept());
  const onArrow = await page.locator('#nx-gantt .nx-gantt-hit').evaluate((path) => {
    const at = path.getPointAtLength(path.getTotalLength() / 2);
    const m = path.getScreenCTM();
    return { x: at.x * m.a + at.y * m.c + m.e, y: at.x * m.b + at.y * m.d + m.f };
  });
  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes('/gantt/link')),
    page.mouse.click(onArrow.x, onArrow.y),
  ]);
  await expect(page.locator('#nx-gantt .nx-gantt-arrow')).toHaveCount(0);

  // A click on a bar opens its record.
  await (await box('Drill')).click();
  await expect(page.locator('#nx-record input[name="f.begins"]')).toHaveValue('2026-11-12');
  expect(problems).toEqual([]);
});
