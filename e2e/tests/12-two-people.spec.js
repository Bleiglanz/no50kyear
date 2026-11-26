// SPDX-License-Identifier: MIT OR Apache-2.0

// Release 0.2 (plan 3.8): two people, each in a browser of their own, see
// what the other changes in the grid, on the board and in the calendar of
// the sample's purchase orders without a reload; and an order prints.
// Each browser works on an order of its own, made here; the second person
// is the reader of 03.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

// Opens an address and waits until the page's stream of events is open.
async function watching(page, address) {
  await Promise.all([
    page.waitForResponse((r) => r.url().includes('/events?') && r.status() === 200),
    page.goto(address),
  ]);
}

// Drags one element onto another with the mouse, and waits for the PATCH it sends.
async function drag(page, what, onto, path) {
  const from = await what.boundingBox();
  const to = await onto.boundingBox();
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + from.width / 2 + 10, from.y + from.height / 2 + 5, { steps: 4 });
  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes(path)),
    (async () => {
      await page.mouse.move(to.x + to.width / 2, to.y + to.height / 2, { steps: 12 });
      await page.mouse.move(to.x + to.width / 2, to.y + to.height * 0.8, { steps: 6 });
      await page.mouse.up();
    })(),
  ]);
}

test('two people see each other change orders in the grid, on the board and in the calendar', async ({ page, browser, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  const orders = `${ws}/a/inventory/t/purchase_orders`;
  const number = `PO-E2E-${browserName}`;

  // An order of this browser's own, a draft to be delivered on 2026-05-05.
  await page.goto(`${orders}/v/all`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const made = await page.request.post(`${orders}/records?view=all`, {
    form: { _form: '1', back: '', 'f.number': number, 'f.supplier': '#1', 'f.delivery_on': '2026-05-05', 'f.state': 'Draft' },
    headers: { 'X-CSRF-Token': token },
  });
  expect(made.ok()).toBeTruthy();

  // A second person in a browser of their own: the reader whom 03 invited,
  // made an editor here. (Accepting invitations is limited for the whole
  // instance — a few a minute — so this test invites nobody.)
  const email = `reader-${browserName}@example.org`;
  await page.goto(`${ws}/settings/members`);
  const member = page.locator('.nx-row[data-member]', { has: page.locator('code', { hasText: email }) });
  const form = member.locator('form[hx-patch]');
  await form.locator('select[name=base_role]').selectOption('editor');
  await Promise.all([
    page.waitForResponse((r) => r.request().method() === 'PATCH'),
    form.locator('button[type=submit]').click(),
  ]);
  const context = await browser.newContext({ baseURL: 'http://127.0.0.1:8099', locale: 'en-GB' });
  const buyer = await context.newPage();
  const buyerProblems = watch(buyer);
  await buyer.goto('/login');
  await buyer.locator('input[name=email]').fill(email);
  await buyer.locator('input[name=password]').fill(`a long password for ${browserName} 4711`);
  await buyer.locator('button[type=submit]').click();
  await buyer.waitForURL((url) => !url.pathname.startsWith('/login'));

  // The grid: the buyer changes the delivery date in a cell; the administrator's row follows.
  await watching(page, `${orders}/v/all?q=${number}`);
  await buyer.goto(`${orders}/v/all?q=${number}`);
  const row = page.locator('#nx-grid tbody tr[data-id]').first();
  const id = await row.getAttribute('data-id');
  const cell = buyer.locator(`#r${id} td[data-f="delivery_on"]`);
  await cell.dblclick();
  const input = buyer.locator('.nx-grid-editor input').first();
  await expect(input).toBeVisible();
  await input.fill('2026-05-06');
  await Promise.all([
    buyer.waitForResponse((r) => r.request().method() === 'PATCH'),
    input.press('Enter'),
  ]);
  await expect(page.locator(`#r${id} td[data-f="delivery_on"]`)).toContainText('06');
  await shot(page, '120-two-people-grid');

  // The board: the administrator moves the draft to "Ordered"; the buyer's board follows.
  const lane = (p, name) => p.locator('#nx-board .nx-lane').filter({ has: p.locator('.nx-lane-head', { hasText: name }) });
  await watching(buyer, `${orders}/v/by_state`);
  await page.goto(`${orders}/v/by_state`);
  const card = lane(page, 'Draft').locator('.nx-kcard', { hasText: number });
  await expect(card).toHaveCount(1);
  // Taken by a label: the title and the values of links are links.
  await drag(page, card.locator('.nx-kcard-label').first(), lane(page, 'Ordered').locator('.nx-lane-cards'), '/move');
  await expect(lane(page, 'Ordered').locator('.nx-kcard', { hasText: number })).toHaveCount(1);
  await expect(lane(buyer, 'Ordered').locator('.nx-kcard', { hasText: number })).toHaveCount(1);
  await expect(lane(buyer, 'Draft').locator('.nx-kcard', { hasText: number })).toHaveCount(0);
  await shot(buyer, '121-two-people-board');

  // The calendar: the buyer moves the delivery to Friday; the administrator's calendar follows.
  const week = `${orders}/v/deliveries?at=2026-05-06&span=week`;
  await watching(page, week);
  await buyer.goto(week);
  const day = (p, d) => p.locator(`#nx-calendar .nx-cal-day[data-day="${d}"]`);
  const entry = day(buyer, '2026-05-06').locator('.nx-centry', { hasText: number });
  await expect(entry).toHaveCount(1);
  await drag(buyer, entry, day(buyer, '2026-05-08').locator('.nx-cal-entries'), '/day');
  await expect(day(buyer, '2026-05-08').locator('.nx-centry', { hasText: number })).toHaveCount(1);
  await expect(day(page, '2026-05-08').locator('.nx-centry', { hasText: number })).toHaveCount(1);
  await expect(day(page, '2026-05-06').locator('.nx-centry', { hasText: number })).toHaveCount(0);
  await shot(page, '122-two-people-calendar');

  // The order prints with its layout, from the record form.
  await page.goto(`${orders}/r/${id}`);
  const print = page.locator('a.nx-print-link', { hasText: 'Purchase order' });
  const pdf = await page.request.get(await print.getAttribute('href'));
  expect(pdf.status()).toBe(200);
  expect(pdf.headers()['content-type']).toBe('application/pdf');
  expect((await pdf.body()).subarray(0, 5).toString()).toBe('%PDF-');

  await context.close();
  expect(problems).toEqual([]);
  expect(buyerProblems).toEqual([]);
});
