// SPDX-License-Identifier: MIT OR Apache-2.0

// Browser tests of No50kyear (plan 2.14). They run against a server that
// `server.sh` starts with a database of its own; see e2e/README.md.
const { defineConfig, devices } = require('@playwright/test');

module.exports = defineConfig({
  testDir: './tests',
  outputDir: './.state/results',
  // One server, one database: the tests build on each other within a file
  // and must not run beside each other.
  workers: 1,
  fullyParallel: false,
  timeout: 60_000,
  reporter: [['list']],
  use: {
    baseURL: 'http://127.0.0.1:8099',
    locale: 'en-GB',
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
  },
  projects: [
    { name: 'chromium', use: { ...devices['Desktop Chrome'] } },
    { name: 'firefox', use: { ...devices['Desktop Firefox'] } },
  ],
  webServer: {
    command: './server.sh',
    url: 'http://127.0.0.1:8099/healthz',
    // The first start builds the binary.
    timeout: 600_000,
    reuseExistingServer: false,
    stdout: 'ignore',
    stderr: 'pipe',
  },
});
