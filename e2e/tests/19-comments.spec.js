// SPDX-License-Identifier: MIT OR Apache-2.0

// Collaboration (plan 5.6): a comment is written under the form of a
// record in the panel and shows there at once; a view, filtered, is kept
// as a bookmark from the top bar and listed on the workspace's start page.
const { test, expect } = require('@playwright/test');
const { login, watch, shot } = require('./helpers');

test('a comment is written on a record and a view is bookmarked', async ({ page, browserName }) => {
  const problems = watch(page);
  await login(page);
  await page.goto('/');
  await page.locator('a', { hasText: 'Inventory' }).first().click();
  const ws = new URL(page.url()).pathname;

  // The comments come with the record in the panel.
  await page.goto(`${ws}/a/inventory/t/items/v/all`);
  await page.locator('#nx-grid tbody tr').first().locator('a.nx-row-open').click();
  const comments = page.locator('#nx-record #nx-comments');
  await expect(comments.locator('textarea[name="body"]')).toBeVisible();
  const text = `Counted again in ${browserName}`;
  await comments.locator('textarea[name="body"]').fill(text);
  await comments.locator('button[type="submit"]', { hasText: 'Add comment' }).click();
  await expect(page.locator('#nx-comments .nx-comment-body', { hasText: text })).toBeVisible();
  // The form of the record is still there.
  await expect(page.locator('#nx-record form.nx-form').first()).toBeVisible();
  await shot(page, '99-comment');

  // A filtered view kept as a bookmark, under the title of the page.
  await page.goto(`${ws}/a/inventory/t/items/v/all?q=${browserName}`);
  await page.locator('#nx-bookmark button').click();
  await expect(page.locator('#nx-messages')).toContainText('Kept among your bookmarks.');
  await page.goto(ws);
  await expect(page.locator(`#nx-bookmarks a[href$="q=${browserName}"]`)).toBeVisible();
  expect(problems).toEqual([]);
});
