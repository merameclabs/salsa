// Guacamole's JSON authentication in a frame, on the login server: its encrypted JSON sign-in at
// Guacamole's own addresses. An application on an origin `[embed] origins` lists (global-setup.ts:
// its port is SALSA_E2E_GUACAMOLE_APP_PORT) has its backend make a blob with `openssl` and post it
// to /guacamole/api/tokens, and frames `/guacamole/#/client/ID?token=TOKEN` in its page, as it
// framed Guacamole: the frame shows the connection the ID names, and takes typed keys, with no
// cookie of Salsa's; the same page on another origin gets no frame. At the top level, `#/?token=`
// opens the one connection, or lists several, a client ID that isn't one of the sign-in's is
// refused, with why, and so is a connection whose target refuses the sign-in. A change of the
// address's hash alone, in the frame or at the top level, is followed.

import { randomBytes } from 'node:crypto';
import { existsSync, readFileSync, rmSync } from 'node:fs';
import { type Server, createServer } from 'node:http';
import type { AddressInfo } from 'node:net';

import { type Browser, type FrameLocator, type Locator, type Page, expect, test } from '@playwright/test';

import { env } from './desktop-helpers.ts';
import { admitted, post, seal, sshConnection, userJson } from './guacamole-json-helpers.ts';
import { loginUrl } from './helpers.ts';

/** Guacamole's client ID of the connection `name`: `ClientIdentifier`'s base64 of the identifier,
 * its type (`c`) and its data source (`json`), NUL-separated. */
function clientId(name: string): string {
  return Buffer.from([name, 'c', 'json'].join('\0')).toString('base64');
}

/** The ssh connection with no `host-key`, which Salsa refuses at the sign-in. */
function unpinned(): object {
  const { parameters } = sshConnection() as { parameters: Record<string, string> };
  const { 'host-key': _, ...rest } = parameters;
  return { protocol: 'ssh', parameters: rest };
}

/** The targets the answer's connections opened as, by connection name, each admitted by the sshd. */
function admit(body: Record<string, unknown>): Record<string, string> {
  const { connections } = body['salsa'] as { connections: Record<string, { target: string }> };
  const targets = Object.fromEntries(Object.entries(connections).map(([name, c]) => [name, c.target]));
  for (const target of Object.values(targets)) admitted(target);
  return targets;
}

/** The application: a page whose backend, at each load, signs `username` in with two connections
 * (a blob posted to Salsa's Guacamole address), and frames the client address of `Web 1` with its
 * token, as an application framed Guacamole; and at `/next`, signs in again and answers the client
 * address of `Other`, which the page points its frame at. On 127.0.0.1:`port` (0 for any). */
async function application(username: string, port: number): Promise<{ server: Server; port: number; targets: Record<string, string>[] }> {
  const targets: Record<string, string>[] = [];
  const server = createServer((req, res) => {
    void (async () => {
      const made = await post(seal(userJson(username, { 'Web 1': sshConnection(), Other: sshConnection() })), '/guacamole/api/tokens');
      if (made.status !== 200) {
        res.writeHead(500).end(JSON.stringify(made.body));
        return;
      }
      targets.push(admit(made.body));
      const token = encodeURIComponent(made.body['authToken'] as string);
      const at = (name: string) => `${loginUrl()}/guacamole/#/client/${encodeURIComponent(clientId(name))}?token=${token}`;
      if (req.url === '/next') {
        res.writeHead(200, { 'Content-Type': 'application/json' }).end(JSON.stringify({ src: at('Other') }));
        return;
      }
      res.writeHead(200, { 'Content-Type': 'text/html' }).end(
        `<!doctype html><title>An application</title><h1>An application</h1>` +
          `<iframe data-testid="guacamole" src="${at('Web 1')}" width="900" height="500"></iframe>`,
      );
    })();
  });
  await new Promise<void>((resolve) => server.listen(port, '127.0.0.1', resolve));
  return { server, port: (server.address() as AddressInfo).port, targets };
}

/** The element's status, read in the frame. */
function status(element: Locator): Promise<string> {
  return element.evaluate((e) => (e as unknown as { status: { status: string } }).status.status);
}

/** The page's plain message. */
// The page's one line (frame/notice.ts), and the one action beside it.
const message = (frame: FrameLocator | Page) => frame.getByTestId('frame-notice-text');
const action = (frame: FrameLocator | Page) => frame.getByTestId('frame-notice-action');

/** A browser of its own, which trusts the login server's certificate. */
async function fresh(browser: Browser): Promise<Page> {
  return (await browser.newContext({ ignoreHTTPSErrors: true })).newPage();
}

test("an application's page frames Guacamole's client address with its backend's token: the terminal takes typed keys, with no cookie, and the page on another origin gets no frame @app", async ({
  browser,
}) => {
  test.setTimeout(90_000);
  const username = `erin-frame-${Date.now()}`;
  const listed = await application(username, Number(env('SALSA_E2E_GUACAMOLE_APP_PORT')));
  const unlisted = await application(username, 0);
  const file = `/tmp/salsa-guacamole-${randomBytes(4).toString('hex')}`;
  try {
    const page = await fresh(browser);
    await page.goto(`http://localhost:${listed.port}/`);
    const frame = page.frameLocator('[data-testid="guacamole"]');
    const terminal = frame.locator('salsa-terminal');
    await expect.poll(() => status(terminal), { timeout: 30_000 }).toBe('open');
    // The connection the address's ID names, not the other one.
    expect(await terminal.evaluate((e) => (e as unknown as { target: string }).target)).toBe(listed.targets[0]!['Web 1']);
    await terminal.click();
    await page.keyboard.type(`printf '%s\\n' guacamole-framed > ${file}`);
    await page.keyboard.press('Enter');
    await expect.poll(() => (existsSync(file) ? readFileSync(file, 'utf8').trim() : null), { timeout: 10_000 }).toBe('guacamole-framed');
    // No cookie of Salsa's: the frame holds its sign-in itself. Nor is its token left in the
    // frame's address.
    expect(await page.context().cookies(loginUrl())).toEqual([]);
    const framed = () => page.frames().find((f) => f.url().startsWith(`${loginUrl()}/guacamole/`))?.url();
    expect(framed()).toBe(`${loginUrl()}/guacamole/#/client/${encodeURIComponent(clientId('Web 1'))}`);
    // The application points its frame at another client with a new token: only the hash
    // changes, so the page isn't loaded again, and follows it. The token is spent and taken out
    // of the address, and the connection it names opens in place of the first.
    await page.evaluate(async () => {
      const { src } = (await (await fetch('/next')).json()) as { src: string };
      document.querySelector('iframe')!.src = src;
    });
    await expect.poll(framed).toBe(`${loginUrl()}/guacamole/#/client/${encodeURIComponent(clientId('Other'))}`);
    await expect.poll(() => terminal.evaluate((e) => (e as unknown as { target: string }).target), { timeout: 30_000 }).toBe(listed.targets[1]!['Other']);
    await expect.poll(() => status(terminal), { timeout: 30_000 }).toBe('open');
    await expect(terminal).toHaveCount(1);
    await terminal.click();
    // Guacamole's disconnect, from the session: a plain end, not Salsa's sign-in.
    await page.keyboard.type('exit');
    await page.keyboard.press('Enter');
    await expect(message(frame)).toHaveText('This session ended.', { timeout: 15_000 });
    await expect(action(frame)).toHaveText('Reopen');
    await expect(frame.getByTestId('app-sign-in-view')).toHaveCount(0);
    await page.context().close();

    // The same page on an origin `[embed]` doesn't list: the browser refuses the frame.
    const other = await fresh(browser);
    const consoled: string[] = [];
    other.on('console', (m) => consoled.push(m.text()));
    await other.goto(`http://127.0.0.1:${unlisted.port}/`);
    await expect.poll(() => consoled.find((m) => /frame-ancestors/.test(m)) ?? null, { timeout: 15_000 }).toContain(`http://localhost:${listed.port}`);
    expect(other.frames().map((f) => f.url())).toContain('chrome-error://chromewebdata/');
    await expect(other.frameLocator('[data-testid="guacamole"]').locator('salsa-terminal')).toHaveCount(0);
    await other.context().close();
  } finally {
    listed.server.close();
    unlisted.server.close();
    rmSync(file, { force: true });
  }
});

test("Guacamole's addresses at the top level: #/?token= opens the one connection, and a client ID that isn't the sign-in's is refused, with why @app", async ({
  browser,
}) => {
  test.setTimeout(90_000);
  const username = `erin-top-${Date.now()}`;
  // One connection opens, the other refused at the sign-in for its missing pin.
  const json = userJson(username, { 'Web 1': sshConnection(), Unpinned: unpinned() });
  const made = await post(seal(json));
  expect(made.status, JSON.stringify(made.body)).toBe(200);
  const target = admit(made.body)['Web 1']!;
  const page = await fresh(browser);
  await page.goto(`${loginUrl()}/guacamole/#/?token=${encodeURIComponent(made.body['authToken'] as string)}`);
  const terminal = page.locator('salsa-terminal');
  await expect.poll(() => status(terminal), { timeout: 30_000 }).toBe('open');
  expect(await terminal.evaluate((e) => (e as unknown as { target: string }).target)).toBe(target);
  await expect(page).toHaveURL(`${loginUrl()}/guacamole/#/`);
  await page.close();

  // Several are listed, and the one chosen opens.
  const several = await post(seal(userJson(username, { 'Web 1': sshConnection(), 'Web 2': sshConnection() })));
  const both = admit(several.body);
  const listing = await page.context().newPage();
  await listing.goto(`${loginUrl()}/guacamole/#/?token=${encodeURIComponent(several.body['authToken'] as string)}`);
  const buttons = listing.locator('.guacamole-list button');
  await expect(buttons).toHaveText(['Web 1', 'Web 2']);
  await buttons.filter({ hasText: 'Web 2' }).click();
  const chosen = listing.locator('salsa-terminal');
  await expect.poll(() => status(chosen), { timeout: 30_000 }).toBe('open');
  expect(await chosen.evaluate((e) => (e as unknown as { target: string }).target)).toBe(both['Web 2']);
  await listing.context().close();

  // The page with no credential says where to open it from. Each address after it is a change
  // of the hash alone, which doesn't load the page again: the page follows each, and takes its
  // credential out of the address bar.
  const stranger = await fresh(browser);
  const to = (hash: string) => stranger.evaluate((h) => (location.hash = h), hash);
  await stranger.goto(`${loginUrl()}/guacamole/`);
  await expect(message(stranger)).toHaveText('Open this connection from your application: it signs you in.');
  // An ID that names no connection of the sign-in's opens nothing, and says so.
  const again = await post(seal(json));
  await to(`#/client/${clientId('Elsewhere')}?token=${encodeURIComponent(again.body['authToken'] as string)}`);
  await expect(message(stranger)).toHaveText('“Elsewhere” isn’t one of your connections.');
  await expect(action(stranger)).toHaveCount(0);
  await expect(stranger).toHaveURL(`${loginUrl()}/guacamole/#/client/${encodeURIComponent(clientId('Elsewhere'))}`);
  await expect(stranger.locator('salsa-terminal')).toHaveCount(0);
  // The blob in the address (`data=`), naming the connection Salsa refused: why it was.
  await to(`#/client/${clientId('Unpinned')}?${new URLSearchParams({ data: seal(json) })}`);
  await expect(message(stranger)).toContainText('The connection “Unpinned” was refused: ');
  await expect(message(stranger)).toContainText('host-key');
  await expect(stranger).toHaveURL(`${loginUrl()}/guacamole/#/client/${encodeURIComponent(clientId('Unpinned'))}`);
  await expect(stranger.locator('salsa-terminal')).toHaveCount(0);
  // A connection whose target refuses the sign-in (the sshd doesn't admit its principal) never
  // opens, and the page says why, not that a session ended.
  const refusing = await post(seal(userJson(username, { 'Web 1': sshConnection() })));
  await to(`#/?token=${encodeURIComponent(refusing.body['authToken'] as string)}`);
  await expect(message(stranger)).toHaveText(
    'Couldn’t connect: the target refused the sign-in: a password, key or answer was wrong, or none is set. If it goes on, ask an admin to check its password.',
    { timeout: 30_000 },
  );
  await expect(action(stranger)).toHaveText('Try again');
  await expect(stranger).toHaveURL(`${loginUrl()}/guacamole/#/`);
  await stranger.context().close();
});
