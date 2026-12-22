// The suite's own deadlines (playwright.config.ts's actionTimeout and navigationTimeout): an act
// on the page that waits for what never comes fails at its deadline, naming the act and what it
// waited for, long before the test's own timeout, whose report names no step.
//
// Each test catches the error the step throws and reads it: that error is what the report of a
// test that hung there would show, with the line of the step under it.
import { createServer, type Server, type Socket } from 'node:net';

import { expect, test } from '@playwright/test';

/** The message of the error the step fails with, or null if it didn't fail. */
const failed = (step: Promise<unknown>) => step.then(() => null, (e: unknown) => (e instanceof Error ? e.message : String(e)));

test('a click, fill, choice or wait on what never comes fails at its deadline, naming the step', async ({ page }) => {
  // Far past the deadline, so that only the step's own deadline can end it.
  test.setTimeout(120_000);
  await page.setContent('<main><h1>Nothing to act on</h1></main>');
  const never = page.getByRole('button', { name: 'Never shown' });
  const field = page.getByRole('textbox', { name: 'Never shown' });
  const select = page.getByRole('combobox', { name: 'Never shown' });
  const [click, fill, choice, wait] = await Promise.all([
    failed(never.click()),
    failed(field.fill('words')),
    failed(select.selectOption('one')),
    failed(never.waitFor()),
  ]);
  expect(click).toContain('locator.click: Timeout 15000ms exceeded');
  expect(click).toContain(`getByRole('button', { name: 'Never shown' })`);
  expect(fill).toContain('locator.fill: Timeout 15000ms exceeded');
  expect(fill).toContain(`getByRole('textbox', { name: 'Never shown' })`);
  expect(choice).toContain('locator.selectOption: Timeout 15000ms exceeded');
  expect(choice).toContain(`getByRole('combobox', { name: 'Never shown' })`);
  expect(wait).toContain('locator.waitFor: Timeout 15000ms exceeded');
});

test('a navigation to a server that never answers fails at its deadline, naming the URL', async ({ page }) => {
  test.setTimeout(120_000);
  // A server that takes the connection and never says a word.
  const sockets: Socket[] = [];
  const server: Server = createServer((s) => void sockets.push(s));
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const address = server.address();
  if (address === null || typeof address === 'string') throw new Error('the silent server has no port');
  const url = `http://127.0.0.1:${address.port}/never`;
  try {
    const gone = await failed(page.goto(url));
    expect(gone).toContain('page.goto: Timeout 30000ms exceeded');
    expect(gone).toContain(`navigating to "${url}"`);
  } finally {
    for (const s of sockets) s.destroy();
    await new Promise((resolve) => server.close(resolve));
  }
});
