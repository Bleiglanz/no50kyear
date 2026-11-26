// SPDX-License-Identifier: MIT OR Apache-2.0

// What the browser tests share: who logs in, and a watch on the page for
// what must never happen — an error in the console, a failed script.
const fs = require('fs');
const path = require('path');

const ADMIN = 'admin@example.org';

function adminPassword() {
  return fs.readFileSync(path.join(__dirname, '..', '.state', 'admin-password'), 'utf8');
}

// Logs in as the administrator. The login is rate-limited, so the tests
// log in once and share the session: its cookies are kept in e2e/.state,
// which belongs to this run's server only.
async function login(page) {
  const kept = path.join(__dirname, '..', '.state', 'session.json');
  if (fs.existsSync(kept)) {
    await page.context().addCookies(JSON.parse(fs.readFileSync(kept, 'utf8')));
    return;
  }
  await page.goto('/login');
  await page.locator('input[name=email]').fill(ADMIN);
  await page.locator('input[name=password]').fill(adminPassword());
  await page.locator('button[type=submit]').click();
  await page.waitForURL((url) => !url.pathname.startsWith('/login'));
  fs.writeFileSync(kept, JSON.stringify(await page.context().cookies()), { mode: 0o600 });
}

// Collects what goes wrong on a page while a test uses it.
function watch(page) {
  const problems = [];
  page.on('console', (message) => {
    if (message.type() === 'error') problems.push(`console: ${message.text()}`);
  });
  page.on('pageerror', (error) => problems.push(`script: ${error.message}`));
  page.on('response', (response) => {
    if (response.status() >= 500) problems.push(`${response.status()} ${response.url()}`);
  });
  return problems;
}

function shot(page, name) {
  const dir = path.join(__dirname, '..', '.state', 'shots');
  fs.mkdirSync(dir, { recursive: true });
  return page.screenshot({ path: path.join(dir, `${name}.png`), fullPage: true });
}

module.exports = { ADMIN, adminPassword, login, watch, shot };
