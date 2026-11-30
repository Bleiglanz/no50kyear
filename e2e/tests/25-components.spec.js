// SPDX-License-Identifier: MIT OR Apache-2.0

// Custom components (plan 7.3): an administrator writes three components
// of the sample app and puts them on a page — a trusted one in a shadow
// root that reads the items through `nx`, a sandboxed one in a frame of its
// own that reads them by messages to the page and grows to its height, and
// one that fails, which shows that in its place while the others work.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

const READS = `export default async function (ctx) {
  const first = await ctx.nx.table('items').orderBy('name').first();
  ctx.root.querySelector('[data-out]').textContent = ctx.props.label + ': ' + (first ? first.fields.name : '-');
}`;

test('custom components run in the page and in a sandbox, and one that fails stays in its place', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const app = `${ws}/a/inventory`;
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };

  const parts = {
    badge: { source: READS, template: '<p class="x" data-out></p>', style: '.x { color: rgb(200, 0, 0); }' },
    outside: {
      source: READS,
      template: '<p data-out></p><div style="height: 320px"></div>',
      style: 'p { margin: 0; }',
      sandboxed: '1',
    },
    broken: { source: "export default function () { throw new Error('on purpose'); }", template: '<p>never</p>', style: '' },
  };
  for (const [kind, part] of Object.entries(parts)) {
    const name = `${kind}_${browserName}`;
    const made = await page.request.post(`${app}/scripts`, { form: { name, kind: 'component' }, headers });
    expect(made.ok(), await made.text()).toBeTruthy();
    const published = await page.request.post(`${app}/scripts/${name}/publish`, {
      form: { name, internal_name: name, rev: '1', props: 'label', ...part },
      headers,
    });
    expect(published.ok(), await published.text()).toBeTruthy();
  }

  const pageName = `components_${browserName}`;
  expect((await page.request.post(`${app}/pages`, { form: { name: `Components ${browserName}` }, headers })).ok()).toBeTruthy();
  const address = `${app}/pages/${pageName}`;
  await page.goto(`${address}/edit`);
  for (const kind of Object.keys(parts)) {
    const before = await page.locator('#nx-canvas .nx-cell[data-kind="custom"]').count();
    await page.locator('.nx-palette button[data-kind="custom"]').click();
    await expect(page.locator('#nx-canvas .nx-cell[data-kind="custom"]')).toHaveCount(before + 1);
    const id = await page.locator('#nx-canvas .nx-cell[data-kind="custom"]').last().getAttribute('data-id');
    const saved = await page.request.put(`${address}/c/${id}`, {
      form: { rev: '1', width: '12', script: `${kind}_${browserName}`, 'prop.label': `Seen by ${kind}` },
      headers,
    });
    expect(saved.ok(), await saved.text()).toBeTruthy();
  }

  const first = await page.request.get(`/_nx${app}/t/items/records?sort=name&limit=1`, { headers: { Accept: 'application/json' } });
  const name = (await first.json()).records[0].fields.name;

  await page.goto(address);
  // Trusted: in its shadow root, with its own CSS.
  const badge = page.locator(`nx-component[data-src*="badge_${browserName}"] [data-out]`);
  await expect(badge).toHaveText(`Seen by badge: ${name}`);
  await expect(badge).toHaveCSS('color', 'rgb(200, 0, 0)');
  // Sandboxed: the same through the page's answers, and as tall as it is.
  const frame = page.frameLocator(`iframe.nx-custom-frame[src*="outside_${browserName}"]`);
  await expect(frame.locator('[data-out]')).toHaveText(`Seen by outside: ${name}`);
  const iframe = page.locator(`iframe.nx-custom-frame[src*="outside_${browserName}"]`);
  await expect.poll(async () => (await iframe.boundingBox())?.height ?? 0).toBeGreaterThan(300);
  // The frame is an origin of its own: the page is out of its reach.
  const reach = await iframe.evaluate((el) => {
    try {
      return String(el.contentWindow.document.body);
    } catch {
      return 'refused';
    }
  });
  expect(reach).toBe('refused');
  // The one that fails says so in its place.
  await expect(page.locator(`nx-component[data-src*="broken_${browserName}"] [role="alert"]`)).toContainText('on purpose');
  await shot(page, '95-components');

  // The failing one is logged on purpose; nothing else may be.
  expect(problems.filter((p) => !p.includes('on purpose') && !p.includes('[nx component]'))).toEqual([]);
});
