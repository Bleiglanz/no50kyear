// SPDX-License-Identifier: MIT OR Apache-2.0

// The full grid (plan 3.6, ADR 4): a range marked with Shift and the mouse,
// copied as TSV, pasted as one batch, filled down, emptied and taken back;
// row ticks with Shift; the first column stays when the grid scrolls
// sideways. Each browser builds a table of its own.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

// Sends a clipboard event to the grid as the browser would on Ctrl+C / Ctrl+V,
// and answers what the page put on the clipboard. (The real clipboard needs
// permissions the browsers grant differently.)
async function clip(page, type, text) {
  return page.evaluate(([type, text]) => {
    const data = new DataTransfer();
    if (text != null) data.setData('text/plain', text);
    // Read while the event is under way: Firefox locks the data after it.
    let put = '';
    window.addEventListener(type, (e) => { put = e.clipboardData.getData('text/plain'); }, { once: true });
    document.getElementById('nx-grid').dispatchEvent(
      new ClipboardEvent(type, { clipboardData: data, bubbles: true, cancelable: true }));
    return put;
  }, [type, text]);
}

// Puts text on the clipboard through a text area, then pastes it into the
// grid with the keys: Firefox gives a paste event made by a script no data.
async function paste(page, text) {
  await page.evaluate((text) => {
    const area = document.createElement('textarea');
    area.id = 'clip-source';
    area.value = text;
    document.body.append(area);
    area.select();
  }, text);
  await page.keyboard.press('Control+c');
  await page.evaluate(() => { document.getElementById('clip-source').remove(); document.getElementById('nx-grid').focus(); });
  await Promise.all([saved(page), page.keyboard.press('Control+v')]);
}

const saved = (page) => page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes('/records'));

test('a range is copied, pasted, filled down, emptied and taken back', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;
  await page.goto(`${ws}/a/inventory`);
  const token = await page.evaluate(() => JSON.parse(document.body.getAttribute('hx-headers'))['x-csrf-token']);
  const headers = { 'X-CSRF-Token': token };
  const made = await page.request.post(`${ws}/a/inventory/tables`, { form: { name: `Grid ${browserName}` }, headers });
  expect(made.ok()).toBeTruthy();
  const table = `${ws}/a/inventory/t/grid_${browserName}`;
  for (const [name, type] of [['Name', 'text'], ['Count', 'number'], ['Note', 'text']]) {
    const field = await page.request.post(`${table}/fields`, { form: { name, type }, headers });
    expect(field.ok()).toBeTruthy();
  }
  for (const [name, count] of [['Bolt', '1'], ['Nut', '2'], ['Washer', '3'], ['Screw', '4']]) {
    const record = await page.request.post(`${table}/records?view=all`, {
      form: { _form: '1', back: '', 'f.name': name, 'f.count': count }, headers,
    });
    expect(record.ok()).toBeTruthy();
  }
  await page.goto(`${table}/v/all`);
  const cell = (id, f) => page.locator(`#r${id} > td[data-f="${f}"]`);
  const column = async (f) => await page.locator(`#nx-grid tbody tr[data-id] > td[data-f="${f}"]`).allTextContents();
  await expect(cell(4, 'name')).toHaveText('Screw');

  // Click, then Shift+click: a range of two rows and two columns.
  await cell(1, 'name').click();
  await cell(2, 'count').click({ modifiers: ['Shift'] });
  await expect(page.locator('#nx-grid td.nx-sel')).toHaveCount(4);
  expect(await clip(page, 'copy')).toBe('Bolt\t1\r\nNut\t2');
  // Shift with an arrow key makes it one row longer.
  await page.keyboard.press('Shift+ArrowDown');
  await expect(page.locator('#nx-grid td.nx-sel')).toHaveCount(6);
  await shot(page, '100-grid-range');

  // A paste from a spreadsheet: three rows, a quoted cell with a tab in it.
  await cell(2, 'name').click();
  await paste(page, 'Pin\t20\r\n"Clip\tA"\t30\r\nRing\t40\r\n');
  await expect(cell(4, 'name')).toHaveText('Ring');
  expect(await column('name')).toEqual(['Bolt', 'Pin', 'Clip\tA', 'Ring']);
  expect(await column('count')).toEqual(['1', '20', '30', '40']);
  await expect(page.locator('#nx-grid td.nx-sel')).toHaveCount(6);
  await expect(page.locator('#nx-grid td.nx-pending')).toHaveCount(0);

  // Ctrl+Z takes the paste back; once.
  await Promise.all([saved(page), page.keyboard.press('Control+z')]);
  await expect(cell(2, 'name')).toHaveText('Nut');
  expect(await column('count')).toEqual(['1', '2', '3', '4']);
  await page.keyboard.press('Control+z');
  await expect(page.locator('#nx-grid-msg')).not.toBeEmpty();

  // Fill down: the first row of the range into the others.
  await cell(1, 'count').click();
  await cell(4, 'count').click({ modifiers: ['Shift'] });
  await Promise.all([saved(page), page.keyboard.press('Control+d')]);
  await expect(cell(4, 'count')).toHaveText('1');
  expect(await column('count')).toEqual(['1', '1', '1', '1']);

  // One value pasted into a range goes into every cell of it.
  await cell(2, 'note').click();
  await cell(3, 'note').click({ modifiers: ['Shift'] });
  await paste(page, 'checked');
  await expect(cell(3, 'note')).toHaveText('checked');
  expect(await column('note')).toEqual(['', 'checked', 'checked', '']);

  // Delete empties the range.
  await Promise.all([saved(page), page.keyboard.press('Delete')]);
  await expect(cell(2, 'note')).toHaveText('');
  expect(await column('note')).toEqual(['', '', '', '']);

  // A paste that reaches past the last row changes the rows there are and says so.
  await cell(3, 'name').click();
  await paste(page, 'A\nB\nC\nD');
  await expect(cell(4, 'name')).toHaveText('B');
  await expect(page.locator('#nx-grid-msg')).not.toBeEmpty();

  // What was written is stored.
  await page.reload();
  expect(await column('name')).toEqual(['Bolt', 'Nut', 'A', 'B']);
  expect(await column('count')).toEqual(['1', '1', '1', '1']);

  // Ticks with Shift: every row between.
  await page.locator('#r1 input.nx-row-pick').click();
  await page.locator('#r4 input.nx-row-pick').click({ modifiers: ['Shift'] });
  await expect(page.locator('#nx-grid input.nx-row-pick:checked')).toHaveCount(4);

  // The tools and the first column stay in place when the grid is scrolled sideways.
  expect(await cell(1, 'name').evaluate((td) => getComputedStyle(td).position)).toBe('sticky');
  expect(await cell(1, 'count').evaluate((td) => getComputedStyle(td).position)).not.toBe('sticky');
  await shot(page, '101-grid-filled');
  expect(problems).toEqual([]);
});
