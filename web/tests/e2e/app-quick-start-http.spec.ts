// The quick start's plain http://localhost in the
// browsers whose certificate steps a person found failing: Firefox and WebKit (Safari's engine)
// make the first admin, stay signed in across a reload, sign out, and sign in again, all on
// http://localhost with no certificate. What could fail there is the session cookie: Safari keeps
// no `Secure` cookie on http://localhost, and WebKit 27 none named `__Host-`, so plain HTTP's
// cookie is `salsa_session` without `Secure`. app-quick-start.spec.ts follows the README itself, in
// Chromium with its virtual authenticator.
//
// Playwright drives no authenticator in Firefox or WebKit, so the page's `navigator.credentials` is
// a software passkey (`softPasskeys`, as salsa-control's soft.rs answers the server's ceremonies):
// what is under test is the page, its cookies and the server, not the browser's WebAuthn. WebKit
// here is Playwright's Linux build, not Safari on macOS (its own cookie store): that one is
// checked by hand.

import { type ChildProcess, spawn } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import type { Server } from 'node:http';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type BrowserType, expect, firefox, test, webkit } from '@playwright/test';

import { type FirstRunServer, startFirstRun } from './first-run-helpers.ts';
import { PICKS, RELEASES, bundle, freePort, portTaken, serveFiles, stopGroup } from './quick-start-helpers.ts';

let server: FirstRunServer | null = null;
let files: Server | null = null;
let run: ChildProcess | null = null;

test.afterEach(async () => {
  await server?.stop();
  server = null;
  await stopGroup(run);
  run = null;
  await new Promise<void>((resolve) => (files === null ? resolve() : files.close(() => resolve())));
  files = null;
});

/** A software passkey in the page: `PublicKeyCredential`'s JSON parsers and `navigator.credentials`
 * answer registrations and sign-ins with a P-256 key (a `none` attestation, UP and UV), kept in
 * `localStorage` so a sign-in after a reload finds it. Runs in the page, so it is self-contained. */
function softPasskeys(): void {
  const enc = new TextEncoder();
  const b64 = (bytes: Uint8Array): string => {
    let s = '';
    for (const b of bytes) s += String.fromCharCode(b);
    return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  };
  const head = (major: number, n: number): number[] => (n < 24 ? [(major << 5) | n] : n < 256 ? [(major << 5) | 24, n] : [(major << 5) | 25, n >> 8, n & 255]);
  const text = (s: string): number[] => [...head(3, s.length), ...enc.encode(s)];
  const bytes = (b: Uint8Array): number[] => [...head(2, b.length), ...b];
  const sha256 = async (b: Uint8Array<ArrayBuffer>): Promise<Uint8Array> => new Uint8Array(await crypto.subtle.digest('SHA-256', b));
  // WebCrypto signs r || s; WebAuthn's signature is DER.
  const der = (raw: Uint8Array): Uint8Array => {
    const int = (b: Uint8Array): number[] => {
      let i = 0;
      while (i < b.length - 1 && b[i] === 0) i++;
      const v = [...b.slice(i)];
      if (v[0]! & 0x80) v.unshift(0);
      return [0x02, v.length, ...v];
    };
    const body = [...int(raw.slice(0, 32)), ...int(raw.slice(32))];
    return Uint8Array.from([0x30, body.length, ...body]);
  };
  type Json = Record<string, unknown>;
  const w = window as unknown as Record<string, unknown>;
  // WebKit's Linux build has a PublicKeyCredential that is an object, not a constructor: a class
  // stands in for it there, so that the app's `instanceof` holds.
  const native = w['PublicKeyCredential'];
  const Pkc = (typeof native === 'function' ? native : class PublicKeyCredential {}) as unknown as { prototype: object } & Record<string, unknown>;
  Pkc['parseCreationOptionsFromJSON'] = (json: Json) => json;
  Pkc['parseRequestOptionsFromJSON'] = (json: Json) => json;
  Object.defineProperty(window, 'PublicKeyCredential', { value: Pkc, configurable: true, writable: true });
  const credential = (json: Json): object => {
    const c = Object.create(Pkc.prototype) as object;
    Object.defineProperty(c, 'toJSON', { value: () => json });
    return c;
  };
  const clientData = (type: string, challenge: unknown): Uint8Array<ArrayBuffer> =>
    enc.encode(JSON.stringify({ type, challenge, origin: location.origin, crossOrigin: false }));

  async function create({ publicKey: o }: { publicKey: Json }): Promise<object> {
    const rp = o['rp'] as { id: string };
    const user = o['user'] as { id: string };
    const pair = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign']);
    const point = new Uint8Array(await crypto.subtle.exportKey('raw', pair.publicKey));
    const id = crypto.getRandomValues(new Uint8Array(16));
    const cose = [0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, ...bytes(point.slice(1, 33)), 0x22, ...bytes(point.slice(33, 65))];
    const authData = Uint8Array.from([...(await sha256(enc.encode(rp.id))), 0x45, 0, 0, 0, 0, ...new Uint8Array(16), 0, id.length, ...id, ...cose]);
    const attestation = Uint8Array.from([0xa3, ...text('fmt'), ...text('none'), ...text('attStmt'), 0xa0, ...text('authData'), ...bytes(authData)]);
    const jwk = await crypto.subtle.exportKey('jwk', pair.privateKey);
    localStorage.setItem('soft-passkey', JSON.stringify({ id: b64(id), handle: user.id, jwk, counter: 0 }));
    return credential({
      id: b64(id),
      rawId: b64(id),
      type: 'public-key',
      response: { attestationObject: b64(attestation), clientDataJSON: b64(clientData('webauthn.create', o['challenge'])), transports: ['internal'] },
      clientExtensionResults: {},
    });
  }

  async function get({ publicKey: o }: { publicKey: Json }): Promise<object> {
    const kept = JSON.parse(localStorage.getItem('soft-passkey') ?? 'null') as { id: string; handle: string; jwk: JsonWebKey; counter: number } | null;
    if (kept === null) throw new DOMException('no passkey', 'NotAllowedError');
    kept.counter += 1;
    localStorage.setItem('soft-passkey', JSON.stringify(kept));
    const key = await crypto.subtle.importKey('jwk', kept.jwk, { name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign']);
    const c = kept.counter;
    const authData = Uint8Array.from([...(await sha256(enc.encode(o['rpId'] as string))), 0x05, c >>> 24, (c >>> 16) & 255, (c >>> 8) & 255, c & 255]);
    const data = clientData('webauthn.get', o['challenge']);
    const signed = Uint8Array.from([...authData, ...(await sha256(data))]);
    const raw = new Uint8Array(await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, key, signed));
    return credential({
      id: kept.id,
      rawId: kept.id,
      type: 'public-key',
      response: { authenticatorData: b64(authData), clientDataJSON: b64(data), signature: b64(der(raw)), userHandle: kept.handle },
      clientExtensionResults: {},
    });
  }

  Object.defineProperty(navigator, 'credentials', { value: { create, get }, configurable: true });
}

for (const [name, type] of [
  ['Firefox', firefox],
  ['WebKit', webkit],
] as [string, BrowserType][]) {
  test(`${name} makes the first admin on plain http://localhost and stays signed in, with no certificate @app @quick-start`, async () => {
    test.setTimeout(90_000);
    server = await startFirstRun({ plainHttp: true });
    // No args: the config's Chromium switch (--disable-audio-output), which Playwright passes to
    // every browser type it launches, stops WebKit.
    const browser = await type.launch({ args: [] });
    try {
      const context = await browser.newContext({ ignoreHTTPSErrors: false });
      await context.addInitScript(softPasskeys);
      const page = await context.newPage();

      await page.goto(server.link);
      expect(await page.evaluate(() => [location.protocol, window.isSecureContext])).toEqual(['http:', true]);
      await page.getByTestId('app-first-run-email').fill('me@example.test');
      await page.getByTestId('app-first-run-name').fill('Me');
      await page.getByTestId('app-first-run-submit').click();
      await expect(page).toHaveURL(`${server.url}/app/`);
      await expect(page.getByTestId('app-user-menu')).toHaveText('me@example.test');
      const cookies = await context.cookies();
      expect(cookies.map((c) => [c.name, c.secure, c.httpOnly])).toEqual([['salsa_session', false, true]]);

      // The browser kept the cookie and sends it: a reload is still signed in.
      await page.reload();
      await expect(page.getByTestId('app-user-menu')).toHaveText('me@example.test');

      // Signed out, the cookie goes; the passkey signs in again, and a new cookie is kept.
      await page.getByTestId('app-user-menu').click();
      await page.getByTestId('app-menu-sign-out').click();
      await expect(page.getByTestId('app-sign-in-passkey')).toBeVisible();
      expect(await context.cookies()).toEqual([]);
      await page.getByTestId('app-sign-in-passkey').click();
      await expect(page.getByTestId('app-user-menu')).toHaveText('me@example.test');
      expect((await context.cookies()).map((c) => c.name)).toEqual(['salsa_session']);
      await page.reload();
      await expect(page.getByTestId('app-user-menu')).toHaveText('me@example.test');
    } finally {
      await browser.close();
    }
  });
}

/** What an earlier quick start wrote for HTTPS: its salsa.toml, [tls] included, and tls/. */
const OLD_CONFIG = `# Salsa's config, as the quick start wrote it (README.md, "Quick start"). It is yours now: the quick
# start never writes it again. docs/guides/operator.md says what else goes here.

[tls]
cert_file = "tls/cert.pem"
key_file = "tls/key.pem"

[dialer]
# Targets may be on this machine (127.0.0.1): its own SSH server, for a first connection. Remove
# this before Salsa serves anyone but you: it lets whoever may add a target reach every service
# on this machine's loopback.
allow_loopback = true
`;

test("the command over an earlier quick start's HOME drops the certificate it made, and stops at a [tls] of the person's own @app @quick-start", async () => {
  test.setTimeout(120_000);
  const dl = test.info().outputPath('download');
  const served = await serveFiles(dl);
  files = served.server;
  bundle(dl, served.url);
  const command = `curl -fsSL ${served.url}/quick-start.sh | sh`;
  expect(command.replace(served.url, RELEASES), "the README's command").toBe(`curl -fsSL ${RELEASES}/quick-start.sh | sh`);
  const earlier = (name: string, config: string): { home: string; salsa: string } => {
    const home = test.info().outputPath(name);
    const salsa = path.join(home, '.salsa');
    mkdirSync(path.join(salsa, 'tls'), { recursive: true, mode: 0o700 });
    for (const f of ['ca.pem', 'cert.pem', 'key.pem']) writeFileSync(path.join(salsa, 'tls', f), 'old\n');
    writeFileSync(path.join(salsa, 'salsa.toml'), config);
    return { home, salsa };
  };
  // SALSA_PORT is picked and let go (the script binds it): a run is made again on another port,
  // and another HOME of the same making, when the port was taken meanwhile.
  const onPort = async (name: string, config: string, go: (env: NodeJS.ProcessEnv) => Promise<string | null>) => {
    for (let pick = 1; ; pick++) {
      const h = earlier(pick === 1 ? name : `${name}, pick ${pick}`, config);
      const port = await freePort();
      const text = await go({ PATH: process.env['PATH'], HOME: h.home, SALSA_PORT: String(port), LANG: 'C.UTF-8' });
      if (text === null || pick === PICKS || !portTaken(text, port)) return { ...h, text };
    }
  };

  // The quick start's own [tls]: removed with tls/, the rest of the config kept, and it says so.
  const said: string[] = [];
  const mine = await onPort('an earlier home', OLD_CONFIG, async (env) => {
    said.length = 0;
    const child = spawn('sh', ['-c', command], { detached: true, stdio: ['ignore', 'pipe', 'pipe'], env });
    run = child;
    const printed = await new Promise<boolean>((resolve) => {
      child.once('close', () => resolve(false));
      createInterface({ input: child.stderr! }).on('line', (line) => said.push(line));
      createInterface({ input: child.stdout! }).on('line', (line) => {
        said.push(line);
        if (line.startsWith('3. Open it:')) resolve(true);
      });
    });
    return printed ? null : said.join('\n');
  });
  if (mine.text !== null) throw new Error(`the command exited (${run!.exitCode}):\n${mine.text}`);
  const output = said.join('\n');
  expect(output).toContain('It no longer uses a certificate: if your browser trusts the authority an earlier quick start');
  expect(output).toMatch(/^ {5}http:\/\/localhost:\d+\/app\/setup#code=\S+$/m);
  expect(existsSync(path.join(mine.salsa, 'tls'))).toBe(false);
  const config = readFileSync(path.join(mine.salsa, 'salsa.toml'), 'utf8');
  expect(config).toBe(OLD_CONFIG.replace('[tls]\ncert_file = "tls/cert.pem"\nkey_file = "tls/key.pem"\n\n', ''));
  await stopGroup(run);
  run = null;

  // A [tls] of the person's own: the run stops before it removes anything, and names the file.
  const theirs = `[tls]\ncert_file = "/etc/salsa/cert.pem"\nkey_file = "/etc/salsa/key.pem"\n`;
  let code: number | null = null;
  const other = await onPort('their own tls', theirs, async (env) => {
    const child = spawn('sh', ['-c', command], { stdio: ['ignore', 'pipe', 'pipe'], env });
    let out = '';
    child.stdout.on('data', (b: Buffer) => (out += b.toString()));
    child.stderr.on('data', (b: Buffer) => (out += b.toString()));
    code = await new Promise<number | null>((resolve) => child.once('close', (c) => resolve(c)));
    return out;
  });
  const text = other.text ?? '';
  expect(code, text).toBe(1);
  expect(text).toContain(`quick start: ${other.salsa}/salsa.toml has a [tls] table, which Salsa here doesn't take`);
  expect(readFileSync(path.join(other.salsa, 'salsa.toml'), 'utf8')).toBe(theirs);
  expect(existsSync(path.join(other.salsa, 'tls/key.pem'))).toBe(true);
});
