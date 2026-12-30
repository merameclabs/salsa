// Salsa embedded in a page on another origin, the plain example
// (web/examples/plain), which global setup serves at SALSA_EMBED_HOST_URL with the main server's
// dev principal. The page holds only the two packages' dist/ files, and its backend asks Salsa for
// each ticket.

import { type ChildProcess, spawn } from 'node:child_process';
import { existsSync, readFileSync, rmSync } from 'node:fs';
import { randomBytes } from 'node:crypto';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { type Page, expect, test } from '@playwright/test';
import { appUrl } from './app-helpers.ts';
import { type Desktop, type Vnc, desktopFor, env, pointerAt, salsaCli, xEnv } from './desktop-helpers.ts';

/** The example at `?terminal=&desktop=`. */
function hostUrl(terminal: string, desktop = ''): string {
  return `${env('SALSA_EMBED_HOST_URL')}?terminal=${encodeURIComponent(terminal)}&desktop=${encodeURIComponent(desktop)}`;
}

/** The example's output: its ticket lines. */
function hostLog(): string {
  return readFileSync(env('SALSA_EMBED_HOST_LOG'), 'utf8');
}

/** The host page's event log, as `TAG EVENT DETAIL-JSON` lines. */
async function events(page: Page): Promise<string[]> {
  return page.getByTestId('host-events').locator('li').allTextContents();
}

/** The detail of the events named `name` from `tag`. */
async function detailsOf(page: Page, tag: string, name: string): Promise<any[]> {
  const prefix = `${tag} ${name} `;
  return (await events(page)).filter((l) => l.startsWith(prefix)).map((l) => JSON.parse(l.slice(prefix.length)));
}

async function statusOf(page: Page, testid: string): Promise<{ status: string; role: string | null; error: string | null }> {
  return page.getByTestId(testid).evaluate((e) => (e as any).status);
}

/** A scratch file the test sshd's user (this box's) writes. */
function scratch(): string {
  return path.join(tmpdir(), `salsa-embed-${randomBytes(5).toString('hex')}`);
}

/** Types `text` into the element with focus, then Enter. */
async function typeLine(page: Page, text: string): Promise<void> {
  await page.keyboard.type(text);
  await page.keyboard.press('Enter');
}

async function fileHas(file: string, text: string, timeout = 10_000): Promise<void> {
  await expect.poll(() => (existsSync(file) ? readFileSync(file, 'utf8').trim() : null), { timeout }).toBe(text);
}

/** Connects the terminal and waits for its shell's prompt to be drawn. */
async function connectTerminal(page: Page): Promise<void> {
  const readies = (await detailsOf(page, 'salsa-terminal', 'salsa-ready')).length;
  await page.getByTestId('host-terminal-connect').click();
  await expect.poll(() => statusOf(page, 'host-terminal').then((s) => s.status), { timeout: 15_000 }).toBe('open');
  // One salsa-ready for the open.
  await expect
    .poll(async () => (await detailsOf(page, 'salsa-terminal', 'salsa-ready')).length, { timeout: 15_000 })
    .toBe(readies + 1);
}

/** xev on the testenv's display, and what it has printed. */
function startXev(v: Vnc, args: string[]): { child: ChildProcess; out: () => string } {
  const child = spawn('xev', args, { env: xEnv(v.display) });
  let out = '';
  child.stdout!.on('data', (d: Buffer) => {
    out += d.toString();
  });
  return { child, out: () => out };
}

function keyEvents(out: string): string[] {
  const found: string[] = [];
  for (const block of out.split('\n\n')) {
    const kind = /^(KeyPress|KeyRelease) event/m.exec(block);
    const name = /keysym 0x[0-9a-f]+, ([A-Za-z0-9_]+)\)/.exec(block);
    if (kind !== null && name !== null) found.push(`${kind[1] === 'KeyPress' ? 'press' : 'release'} ${name[1]}`);
  }
  return found;
}

/** Where desktop pixel (x, y) is on the page: the element's screen part at 1 CSS px a pixel. */
async function desktopPixel(page: Page, x: number, y: number): Promise<{ x: number; y: number }> {
  const box = await page.getByTestId('host-desktop').evaluate((e) => {
    const c = [...e.shadowRoot!.querySelectorAll('canvas[part="screen"]')].find((c) => !(c as HTMLElement).hidden)!;
    const r = c.getBoundingClientRect();
    return { left: r.left, top: r.top, w: r.width, h: r.height, cw: (c as HTMLCanvasElement).width || r.width };
  });
  return { x: box.left + x + 0.5, y: box.top + y + 0.5 };
}

// A window that holds the example's terminal and its 1024x768 desktop, one above the other.
test.use({ viewport: { width: 1400, height: 1700 } });

let desktop: Desktop | undefined;
const files: string[] = [];
test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
  for (const f of files.splice(0)) rmSync(f, { force: true });
});

test('a page on another origin shows a terminal through the packages, with a ticket from its backend @embed', async ({ page }) => {
  await page.goto(hostUrl('dev-ssh'));
  await expect(page.locator('h1')).toHaveText('Salsa, embedded: the plain example');
  const origin = new URL(env('SALSA_EMBED_HOST_URL')).origin;
  await expect(page.getByTestId('host-origin')).toHaveText(origin);
  expect(origin).not.toBe(new URL(appUrl()).origin);
  await connectTerminal(page);
  const status = await statusOf(page, 'host-terminal');
  expect(status.role).toBe('controller');
  const opened = await detailsOf(page, 'salsa-terminal', 'salsa-status');
  expect(opened.some((d) => d.status === 'connecting')).toBe(true);
  // The Connect button's click gave the terminal the keyboard (its handler calls connect() alone,
  // as the elements README's quickstart does): typed with no click on the terminal, a line reaches
  // the shell.
  await expect.poll(() => page.evaluate(() => document.activeElement?.getAttribute('data-testid') ?? null)).toBe('host-terminal');
  const connected = scratch();
  files.push(connected);
  await typeLine(page, `printf 'connected-%s\\n' $((6*7)) > ${connected}`);
  await fileHas(connected, 'connected-42');
  // Typed into the element: shell arithmetic, to a file the test reads.
  const file = scratch();
  files.push(file);
  await page.getByTestId('host-terminal').click();
  await typeLine(page, `printf 'embedded-%s\\n' $((6*7)) > ${file}`);
  await fileHas(file, 'embedded-42');
  expect(hostLog()).toContain('ticket open dev-ssh 200');
  // Still one ready, for the one open.
  expect(await detailsOf(page, 'salsa-terminal', 'salsa-ready')).toHaveLength(1);
});

test('a page on another origin shows a vnc desktop, and its pointer and keys reach the desktop @embed', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await page.goto(hostUrl('dev-ssh', desktop.target));
  await page.getByTestId('host-desktop-connect').click();
  await expect.poll(async () => (await detailsOf(page, 'salsa-desktop', 'salsa-ready')).length, { timeout: 15_000 }).toBe(1);
  expect((await statusOf(page, 'host-desktop')).status).toBe('open');
  expect(hostLog()).toContain(`ticket open ${desktop.target} 200`);
  // A click at a point of the element's screen moves the X pointer there.
  const at = await desktopPixel(page, 300, 200);
  await page.mouse.click(at.x, at.y);
  await expect.poll(() => pointerAt(v), { timeout: 5000 }).toEqual({ x: 300, y: 200 });
  // Keys reach the window under the pointer; the Ctrl+Alt+Delete button presses its three.
  const xev = startXev(v, ['-geometry', '300x200+650+450', '-event', 'keyboard']);
  try {
    const over = await desktopPixel(page, 800, 550);
    await page.mouse.click(over.x, over.y);
    await expect
      .poll(
        async () => {
          await page.keyboard.press('z');
          return keyEvents(xev.out()).includes('release z');
        },
        { timeout: 5000 },
      )
      .toBe(true);
    // The poll may have pressed z again before the first release came: wait until every z
    // pressed is released, so only the button's keys follow.
    await expect
      .poll(
        () => {
          const k = keyEvents(xev.out());
          return k.filter((e) => e === 'press z').length === k.filter((e) => e === 'release z').length;
        },
        { timeout: 5000 },
      )
      .toBe(true);
    await page.waitForTimeout(300);
    const seen = keyEvents(xev.out()).length;
    await page.getByTestId('host-desktop-cad').click();
    await expect
      .poll(() => keyEvents(xev.out()).slice(seen), { timeout: 3000 })
      .toEqual(['press Control_L', 'press Alt_L', 'press Delete', 'release Delete', 'release Alt_L', 'release Control_L']);
  } finally {
    xev.child.kill();
  }
});

test("the elements' attributes, events and methods @embed", async ({ page }) => {
  await page.goto(hostUrl('dev-ssh'));
  // The attributes reflect.
  const reflected = await page.getByTestId('host-terminal').evaluate((e: any) => {
    e.target = 'embed-x';
    const t = e.getAttribute('target');
    e.setAttribute('assets', '/vendor/client/');
    const a = e.assets;
    e.transport = 'wss';
    const w = e.getAttribute('transport');
    e.setAttribute('transport', 'pigeon');
    const odd = e.transport;
    e.setAttribute('transport', 'auto');
    e.target = 'dev-ssh';
    return { t, a, w, odd };
  });
  expect(reflected).toEqual({ t: 'embed-x', a: '/vendor/client/', w: 'wss', odd: 'auto' });
  // connect() without tickets or target is a TypeError.
  const refusals = await page.evaluate(() => {
    const names: string[] = [];
    const bare = document.createElement('salsa-terminal') as any;
    try {
      bare.connect();
    } catch (e) {
      names.push((e as Error).name);
    }
    bare.tickets = async () => {
      throw new Error('unused');
    };
    try {
      bare.connect();
    } catch (e) {
      names.push((e as Error).name);
    }
    return names;
  });
  expect(refusals).toEqual(['TypeError', 'TypeError']);
  // The escape chord is the library's grammar (@salsa/client's parseEscapeChord): a bad attribute
  // reads as the default, a bad value set is the library's RangeError, which says the grammar, and
  // a good one is kept, as the attribute.
  const chords = await page.evaluate(() => {
    const el = document.createElement('salsa-terminal') as any;
    el.setAttribute('escape-chord', 'Ctrl+Tab');
    const fallback = el.escapeChord;
    let refused = '';
    try {
      el.escapeChord = 'Alt+Ctrl+KeyA';
    } catch (e) {
      refused = `${(e as Error).name}: ${(e as Error).message}`;
    }
    el.escapeChord = 'Ctrl+Shift+Digit1';
    return { fallback, refused, kept: el.escapeChord, attribute: el.getAttribute('escape-chord') };
  });
  expect(chords).toEqual({
    fallback: 'Ctrl+Alt+Shift+Enter',
    refused: expect.stringMatching(/^RangeError: not an escape chord: "Alt\+Ctrl\+KeyA" \(two or more of Ctrl, Alt, Shift and Meta, in that order, .*; never Tab or Escape\)\)$/),
    kept: 'Ctrl+Shift+Digit1',
    attribute: 'Ctrl+Shift+Digit1',
  });
  // A described desktop connected before it is placed: its description's ids have no document to
  // be looked up in yet, and connect() goes on.
  const unplaced = await page.evaluate(() => {
    const el = document.createElement('salsa-desktop') as any;
    el.setAttribute('aria-describedby', 'a-hint');
    el.target = 'embed-unplaced';
    el.tickets = () => new Promise(() => {});
    try {
      el.connect();
      return 'connecting';
    } catch (e) {
      return String(e);
    } finally {
      el.close();
    }
  });
  expect(unplaced).toBe('connecting');
  await connectTerminal(page);
  // While open, another connect() is an InvalidStateError.
  const again = await page.getByTestId('host-terminal').evaluate((e: any) => {
    try {
      e.connect();
      return 'none';
    } catch (err) {
      return (err as DOMException).name;
    }
  });
  expect(again).toBe('InvalidStateError');
  // Narrowing the terminal's box fires salsa-resize with fewer columns.
  await expect.poll(async () => (await detailsOf(page, 'salsa-terminal', 'salsa-resize')).length, { timeout: 10_000 }).toBeGreaterThan(0);
  const before = (await detailsOf(page, 'salsa-terminal', 'salsa-resize')).at(-1).cols as number;
  await page.getByTestId('host-terminal').evaluate((e) => {
    (e as HTMLElement).style.width = '50%';
  });
  await expect
    .poll(async () => (await detailsOf(page, 'salsa-terminal', 'salsa-resize')).at(-1).cols, { timeout: 10_000 })
    .toBeLessThan(before);
  // An OSC 52 write fires salsa-clipboard with its text.
  await page.getByTestId('host-terminal').click();
  await typeLine(page, `printf '\\033]52;c;%s\\a' "$(printf copied | base64)"`);
  await expect
    .poll(async () => (await detailsOf(page, 'salsa-terminal', 'salsa-clipboard')).map((d) => d.text), { timeout: 10_000 })
    .toContain('copied');
  // sendKeys('Ctrl+C') interrupts a program waiting in the shell.
  const file = scratch();
  files.push(file);
  await typeLine(page, `sh -c 'trap "echo INT > ${file}; exit" INT; sleep 30'`);
  await page.waitForTimeout(500);
  await page.getByTestId('host-terminal').evaluate((e: any) => e.sendKeys('Ctrl+C'));
  await fileHas(file, 'INT');
  const bad = await page.getByTestId('host-terminal').evaluate((e: any) => {
    try {
      e.sendKeys('Hyper+Q');
      return 'none';
    } catch (err) {
      return (err as Error).name;
    }
  });
  expect(bad).toBe('RangeError');
  // Full screen: the element itself.
  await page.getByTestId('host-terminal-fullscreen').click();
  await expect
    .poll(() => page.evaluate(() => (document.fullscreenElement as HTMLElement | null)?.dataset['testid'] ?? null))
    .toBe('host-terminal');
  await page.evaluate(() => document.exitFullscreen());
  // Styling: --salsa-background colours the box, and ::part(screen) takes the host's style.
  const styled = await page.getByTestId('host-terminal').evaluate((e) => {
    const box = e.shadowRoot!.querySelector('.box')!;
    const screen = e.shadowRoot!.querySelector('[part="screen"]')!;
    return { background: getComputedStyle(box).backgroundColor, outline: getComputedStyle(screen).outlineColor };
  });
  expect(styled.background).toBe('rgb(16, 32, 48)');
  expect(styled.outline).toBe('rgb(255, 0, 128)');
  // close() reaches closed.
  await page.getByTestId('host-terminal-close').click();
  await expect.poll(() => statusOf(page, 'host-terminal').then((s) => s.status), { timeout: 10_000 }).toBe('closed');
  // Removing a connected element ends its session: the audit has its session.closed.
  await connectTerminal(page);
  const session = (await statusOf(page, 'host-terminal')) as any;
  await page.getByTestId('host-terminal').evaluate((e) => e.remove());
  const state = env('SALSA_E2E_STATE');
  await expect
    .poll(
      () => {
        const r = salsaCli(['audit', 'list', '--json', '--limit', '0'], state);
        const entries = (JSON.parse(r.stdout) as { entries: { action: string; subject: string }[] }).entries;
        return entries.some((x) => x.action === 'session.closed' && x.subject === session.session);
      },
      { timeout: 10_000 },
    )
    .toBe(true);
});

test('the elements add nothing to the host page: no style, no global, and workers from the assets base @embed', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  // The window's own property names before the page runs.
  await page.addInitScript(() => {
    (window as any).__hostNames = Object.getOwnPropertyNames(window);
  });
  const fetched: string[] = [];
  page.on('request', (r) => {
    if (r.url().endsWith('.wasm')) fetched.push(r.url());
  });
  const workers: string[] = [];
  page.on('worker', (w) => workers.push(w.url()));
  await page.goto(hostUrl('dev-ssh', desktop.target));
  await connectTerminal(page);
  await page.getByTestId('host-desktop-connect').click();
  await expect.poll(async () => (await detailsOf(page, 'salsa-desktop', 'salsa-ready')).length, { timeout: 15_000 }).toBe(1);
  const look = await page.evaluate(() => ({
    sheets: [...document.styleSheets].map((s) => s.href),
    adopted: document.adoptedStyleSheets.length,
    styles: document.querySelectorAll('style').length,
    added: Object.getOwnPropertyNames(window).filter((n) => !(window as any).__hostNames.includes(n) && n !== '__hostNames'),
  }));
  expect(look.sheets).toEqual([new URL('/host.css', env('SALSA_EMBED_HOST_URL')).href]);
  expect(look.adopted).toBe(0);
  expect(look.styles).toBe(0);
  expect(look.added).toEqual([]);
  const vendor = new URL('/vendor/client/', env('SALSA_EMBED_HOST_URL')).href;
  expect(workers.length).toBeGreaterThan(2);
  for (const w of workers) expect(w.startsWith(vendor), w).toBe(true);
  expect(fetched.length).toBeGreaterThan(0);
  for (const f of fetched) expect(f.startsWith(vendor), f).toBe(true);
});

test("a host page's strict CSP and Trusted Types hold with the elements @embed", async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const errors: string[] = [];
  page.on('console', (m) => {
    if (m.type() === 'error' && /Content.Security.Policy|Trusted Type|TrustedScriptURL/i.test(m.text())) errors.push(m.text());
  });
  await page.addInitScript(() => {
    (window as any).__violations = [];
    document.addEventListener('securitypolicyviolation', (e) => (window as any).__violations.push(`${e.violatedDirective} ${e.blockedURI}`));
  });
  const response = await page.goto(hostUrl('dev-ssh', desktop.target));
  const policy = response?.headers()['content-security-policy'] ?? '';
  expect(policy).toContain("require-trusted-types-for 'script'");
  expect(policy).toContain('trusted-types salsa');
  await connectTerminal(page);
  await page.getByTestId('host-terminal').click();
  await typeLine(page, 'echo csp');
  await page.getByTestId('host-desktop-connect').click();
  await expect.poll(async () => (await detailsOf(page, 'salsa-desktop', 'salsa-ready')).length, { timeout: 15_000 }).toBe(1);
  const at = await desktopPixel(page, 200, 100);
  await page.mouse.click(at.x, at.y);
  await page.keyboard.type('csp');
  await page.waitForTimeout(500);
  expect(await page.evaluate(() => (window as any).__violations)).toEqual([]);
  expect(errors).toEqual([]);
});

test("an embedded session that the backend's ticket can't open reports its error @embed", async ({ page }) => {
  // A target the backend doesn't offer: its 403 forbidden.
  await page.goto(hostUrl('prod-ssh'));
  await page.getByTestId('host-terminal-connect').click();
  await expect.poll(() => statusOf(page, 'host-terminal').then((s) => s.status), { timeout: 10_000 }).toBe('error');
  expect((await statusOf(page, 'host-terminal')).error).toBe('forbidden');
  const forbidden = await detailsOf(page, 'salsa-terminal', 'salsa-error');
  expect(forbidden.map((d) => d.code)).toContain('forbidden');
  // One it offers that Salsa doesn't have: not_found.
  await page.goto(hostUrl('embed-nosuch'));
  await page.getByTestId('host-terminal-connect').click();
  await expect.poll(() => statusOf(page, 'host-terminal').then((s) => s.status), { timeout: 10_000 }).toBe('error');
  expect((await statusOf(page, 'host-terminal')).error).toBe('not_found');
  expect((await detailsOf(page, 'salsa-terminal', 'salsa-error')).map((d) => d.code)).toContain('not_found');
  expect(hostLog()).toContain('ticket open embed-nosuch 404');
});

test("a close while connecting, or an assets base that doesn't serve the files, ends the attempt @embed", async ({ page }) => {
  const thrown: string[] = [];
  page.on('pageerror', (e) => thrown.push(String(e)));
  // Targets of this test's own (the backend allows embed-*), so that its log shows whether it was
  // asked for them while other tests run.
  await page.goto(hostUrl('embed-closing-terminal', 'embed-closing-desktop'));
  // A ticket source that takes 3 s, and honours its signal. It notes each element that asked it.
  await page.evaluate(() => {
    const w = window as any;
    w.__asked = [];
    w.__aborted = [];
    for (const tag of ['salsa-terminal', 'salsa-desktop']) {
      const el = document.querySelector(tag) as any;
      const source = el.tickets;
      el.tickets = (request: unknown, signal: AbortSignal) =>
        new Promise((resolve, reject) => {
          w.__asked.push(tag);
          signal.addEventListener('abort', () => {
            w.__aborted.push(tag);
            reject(new DOMException('aborted', 'AbortError'));
          });
          setTimeout(() => source(request, signal).then(resolve, reject), 3000);
        });
    }
  });
  for (const kind of ['terminal', 'desktop']) {
    await page.getByTestId(`host-${kind}-connect`).click();
    await expect.poll(() => statusOf(page, `host-${kind}`).then((s) => s.status)).toBe('connecting');
    // Closed once the source was asked: a desktop asks only once it knows what it can decode (its
    // codec workers' WebAssembly loaded: 0.9 s on a busy machine), and a close before then ends
    // the attempt with no request to abort.
    await expect.poll(() => page.evaluate((tag) => (window as any).__asked.includes(tag), `salsa-${kind}`)).toBe(true);
    await page.getByTestId(`host-${kind}-close`).click();
    expect((await statusOf(page, `host-${kind}`)).status).toBe('closed');
  }
  await expect.poll(() => page.evaluate(() => (window as any).__aborted)).toEqual(['salsa-terminal', 'salsa-desktop']);
  // The source's answer, had it come, is never used: both stay closed, with no ready.
  await page.waitForTimeout(3500);
  for (const kind of ['terminal', 'desktop']) expect((await statusOf(page, `host-${kind}`)).status).toBe('closed');
  expect(await detailsOf(page, 'salsa-terminal', 'salsa-ready')).toHaveLength(0);
  expect(hostLog(), "the backend wasn't asked").not.toContain('embed-closing-');

  // An assets base with a typo: the workers and the WebAssembly don't load. The attempt ends with
  // assets_failed, and the element connects once the base is right.
  await page.goto(hostUrl('dev-ssh', 'embed-nosuch'));
  for (const kind of ['terminal', 'desktop']) {
    await page.getByTestId(`host-${kind}`).evaluate((e) => e.setAttribute('assets', '/vendor/clinet/'));
    await page.getByTestId(`host-${kind}-connect`).click();
    await expect.poll(() => statusOf(page, `host-${kind}`).then((s) => s.status), { timeout: 10_000 }).toBe('error');
    expect((await statusOf(page, `host-${kind}`)).error).toBe('assets_failed');
    expect((await detailsOf(page, `salsa-${kind}`, 'salsa-error')).map((d) => d.code)).toContain('assets_failed');
  }
  await page.getByTestId('host-terminal').evaluate((e) => e.setAttribute('assets', '/vendor/client/'));
  await connectTerminal(page);
  // A host that doesn't serve one of the files (here the codec worker) fails the desktop as well.
  await page.route('**/vendor/client/codec-worker.js', (route) => route.fulfill({ status: 404, body: '' }));
  await page.goto(hostUrl('dev-ssh', 'embed-missing-codec-worker'));
  // Its ticket never comes: the backend's 404 for this target could end the attempt before the
  // worker's does.
  await page.evaluate(() => {
    (document.querySelector('salsa-desktop') as any).tickets = () => new Promise(() => {});
  });
  await page.getByTestId('host-desktop-connect').click();
  await expect.poll(() => statusOf(page, 'host-desktop').then((s) => s.status), { timeout: 10_000 }).toBe('error');
  expect((await statusOf(page, 'host-desktop')).error).toBe('assets_failed');
  expect(thrown).toEqual([]);
});

test('a terminal element on a desktop target ends with wrong_kind, and closes the session @embed', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await page.goto(hostUrl(desktop.target, 'dev-ssh'));
  await page.getByTestId('host-terminal-connect').click();
  await expect.poll(() => statusOf(page, 'host-terminal').then((s) => s.status), { timeout: 15_000 }).toBe('error');
  expect((await statusOf(page, 'host-terminal')).error).toBe('wrong_kind');
  expect((await detailsOf(page, 'salsa-terminal', 'salsa-error')).map((d) => d.code)).toContain('wrong_kind');
  expect(await detailsOf(page, 'salsa-terminal', 'salsa-ready')).toHaveLength(0);
  // The desktop session it opened is closed: the audit has its session.closed.
  const opened = (await detailsOf(page, 'salsa-terminal', 'salsa-status')).find((d) => d.session !== null);
  expect(opened?.session).toBeTruthy();
  const state = env('SALSA_E2E_STATE');
  await expect
    .poll(
      () => {
        const r = salsaCli(['audit', 'list', '--json', '--limit', '0'], state);
        const entries = (JSON.parse(r.stdout) as { entries: { action: string; subject: string }[] }).entries;
        return entries.some((x) => x.action === 'session.closed' && x.subject === opened.session);
      },
      { timeout: 10_000 },
    )
    .toBe(true);
});
