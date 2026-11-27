// SPDX-License-Identifier: MIT OR Apache-2.0

// Account security (plan 5.8): the second step of signing in is set up on
// the account page with a code an app would show, the next sign-in asks
// for a code, sessions elsewhere are ended from the list, and the second
// step is turned off again. Works with the reader whom 03 invited (the
// administrator's session is shared by all tests and must stay as it is).
const crypto = require('crypto');
const { test, expect } = require('@playwright/test');
const { watch, shot } = require('./helpers');

// The code an authenticator app shows for a base32 key (RFC 6238: SHA-1, six digits, 30 s).
function totp(key, at = Date.now()) {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  let bits = '';
  for (const c of key.replace(/=+$/, '')) bits += alphabet.indexOf(c).toString(2).padStart(5, '0');
  const bytes = Buffer.from(bits.match(/.{8}/g).map((b) => parseInt(b, 2)));
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.floor(at / 1000 / 30)));
  const mac = crypto.createHmac('sha1', bytes).update(counter).digest();
  const offset = mac[mac.length - 1] & 0xf;
  const value = (mac.readUInt32BE(offset) & 0x7fffffff) % 1_000_000;
  return String(value).padStart(6, '0');
}

async function signIn(page, email, password) {
  await page.goto('/login');
  await page.locator('input[name=email]').fill(email);
  await page.locator('input[name=password]').fill(password);
  await page.locator('button[type=submit]').click();
}

test('the second step is set up, asked for, and turned off again', async ({ browser, browserName }) => {
  const email = `reader-${browserName}@example.org`;
  const password = `a long password for ${browserName} 4711`;
  const context = await browser.newContext({ baseURL: 'http://127.0.0.1:8099', locale: 'en-GB' });
  const page = await context.newPage();
  const problems = watch(page);
  await signIn(page, email, password);
  await page.waitForURL((url) => !url.pathname.startsWith('/login'));

  // Where they are signed in: here, and in the browsers of 03 and 12
  // (sign-ins are limited to five a minute per account, so this test signs
  // in no more than it must). One of those is ended, then all the others.
  await page.goto('/account');
  const rows = page.locator('#nx-sessions tbody tr');
  const before = await rows.count();
  expect(before).toBeGreaterThanOrEqual(2);
  await expect(rows.filter({ hasText: 'This browser' })).toHaveCount(1);
  await shot(page, '130-sessions');
  await rows.filter({ hasNotText: 'This browser' }).first().locator('button').click();
  await expect(rows).toHaveCount(before - 1);
  if (before > 2) {
    await page.locator('#nx-sessions form[hx-delete="/account/sessions"] button').click();
    await expect(page.locator('[role=status]')).toContainText('signed out everywhere else');
  }
  await expect(rows).toHaveCount(1);

  // Set up: the picture for the app, the key, and the code the app would show.
  const section = page.locator('#nx-second-factor');
  await section.locator('button[type=submit]').click();
  await expect(section.locator('img.nx-qr')).toBeVisible();
  const key = (await section.locator('code.nx-secret').textContent()).trim();
  expect(key).toMatch(/^[A-Z2-7]{32}$/);
  await shot(page, '131-second-step-setup');
  await section.locator('input[name=code]').fill(totp(key));
  await section.locator('form[hx-put] button[type=submit]').click();
  const codes = page.locator('.nx-recovery-codes li code');
  await expect(codes).toHaveCount(10);
  const recovery = await codes.first().textContent();
  await shot(page, '132-recovery-codes');

  // The next sign-in asks for a code; a recovery code does it once.
  await page.locator('form[action="/logout"] button, button:has-text("Sign out")').first().click();
  await page.waitForURL(/\/login/);
  await signIn(page, email, password);
  await page.waitForURL(/\/login\/code/);
  await shot(page, '133-code-asked');
  await page.locator('input[name=code]').fill('000000');
  await page.locator('button[type=submit]').click();
  await expect(page.locator('[role=alert]')).toContainText('not correct');
  await page.locator('input[name=code]').fill(recovery);
  await page.locator('button[type=submit]').click();
  await page.waitForURL((url) => !url.pathname.startsWith('/login'));

  // Off again, with the password.
  await page.goto('/account');
  await expect(page.locator('#nx-second-factor')).toContainText('Unused recovery codes: 9');
  const off = page.locator('#nx-second-factor form[hx-post="/account/second-factor/off"]');
  await off.locator('input[name=current_password]').fill(password);
  await off.locator('button[type=submit]').click();
  await expect(page.locator('[role=status]')).toContainText('The second step is off');
  await expect(page.locator('#nx-second-factor form[hx-post="/account/second-factor"] button')).toHaveText('Set up');

  await context.close();
  // The wrong code was refused on purpose (422); Chromium logs that answer.
  expect(problems.filter((p) => !p.includes('status of 422'))).toEqual([]);
});
