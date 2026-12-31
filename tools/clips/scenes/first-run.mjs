// From a new server's first-run link to the first terminal: the admin made with a passkey, a
// connection added with its host key fetched and pinned, and its terminal opened.
//
// First run happens once per server, and the stage's Salsa has no sign-in, so this scene starts
// a `salsa serve` of its own on a new, empty state directory, and a shell host that trusts it
// (`salsa-dev testenv sshd`), and stops both at its end. The passkey is a virtual authenticator
// of the browser's (DevTools' WebAuthn), which answers as a person's fingerprint would.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { project } from './terminal.mjs';

export const viewport = { width: 1024, height: 640 };

const slot = Number(process.env.SALSA_SLOT ?? 0);
const PORT = 8490 + slot * 100;
const SSH_PORT = 2222 + slot * 100;

/** Starts `cmd`, and resolves with its first line on `stream` that `want` accepts. */
function started(cmd, args, stream, want) {
  const child = spawn(cmd, args, { stdio: ['ignore', 'pipe', 'pipe'], detached: true });
  const seen = [];
  const line = new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${path.basename(cmd)} said nothing in 60 s: ${seen.join('\n')}`)), 60000);
    child.once('exit', (code) => reject(new Error(`${path.basename(cmd)} exited (${code}): ${seen.join('\n')}`)));
    for (const s of ['stdout', 'stderr']) {
      createInterface({ input: child[s] }).on('line', (l) => {
        seen.push(l);
        if (s === stream && want(l)) {
          clearTimeout(timer);
          resolve(l);
        }
      });
    }
  });
  const stop = () => new Promise((resolve) => {
    if (child.exitCode !== null || child.signalCode !== null) return resolve();
    child.once('exit', resolve);
    try { process.kill(-child.pid, 'SIGTERM'); } catch { resolve(); }
    setTimeout(() => { try { process.kill(-child.pid, 'SIGKILL'); } catch { /* gone */ } }, 5000);
  });
  return { line, stop };
}

export default async function (clip) {
  const { page, cdp } = clip;
  const dir = path.join(clip.stage.dir, 'first-run');
  fs.rmSync(dir, { recursive: true, force: true });
  const state = path.join(dir, 'state');
  const home = path.join(dir, 'home');
  fs.mkdirSync(state, { recursive: true, mode: 0o700 });
  fs.mkdirSync(home, { recursive: true, mode: 0o700 });
  project(home);
  const config = path.join(dir, 'salsa.toml');
  fs.writeFileSync(config, '[dialer]\nallow_loopback = true\n');
  const ca = path.join(dir, 'user-ca.pub');
  fs.writeFileSync(ca, await clip.sh(clip.stage.bin, ['ca', 'show', '--state-dir', state]));
  const sshd = started(clip.stage.dev_bin, ['testenv', 'sshd', '--json', '--port', String(SSH_PORT), '--user-ca', ca, '--target', 'web-01', '--home', home], 'stdout', (l) => l.startsWith('{'));
  clip.cleanups.push(sshd.stop);
  const user = JSON.parse(await sshd.line).user;
  const url = `http://localhost:${PORT}`;
  const serve = started(clip.stage.bin, ['serve', '--listen', `127.0.0.1:${PORT}`, '--public-url', url, '--state-dir', state, '--config', config], 'stderr', (l) => l.includes('first run: open '));
  clip.cleanups.push(serve.stop);
  const link = /open (\S+)/.exec(await serve.line)[1];
  await clip.pause(1500);

  await cdp.send('WebAuthn.enable');
  await cdp.send('WebAuthn.addVirtualAuthenticator', { options: { protocol: 'ctap2', transport: 'internal', hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true } });

  await page.goto(link);
  await page.evaluate(() => localStorage.setItem('salsa.hint.chord', '1'));
  await page.getByTestId('app-first-run-form').waitFor();
  await page.evaluate(() => document.activeElement?.blur());
  await clip.move({ x: 700, y: 200 }, { ms: 1 });
  await clip.pause(600);
  await clip.start();
  // The forms, half as fast again as they were filled in: the caption says so.
  await clip.fast(1.5, async () => {
    await clip.click(page.getByLabel('Email'));
    await clip.type('sam@example.com');
    await clip.click(page.getByLabel('Name'));
    await clip.type('Sam Rivera');
    await clip.click('[data-testid=app-first-run-submit]', { after: 1500 });
    await clip.click('[data-testid=app-home-add-target]', { after: 500 });
    await clip.click('#admin-field-name');
    await clip.type('web-01');
    await clip.click('[id="admin-field-address.host"]');
    await clip.type('localhost');
    await clip.click('[id="admin-field-address.port"]');
    await clip.press('Control+a', { after: 150 });
    await clip.type(String(SSH_PORT));
    await clip.click('[data-testid=admin-fetch-ssh-button]', { after: 400 });
    const pin = page.getByRole('button', { name: 'Pin this key' });
    await pin.waitFor();
    await clip.pause(900);
    await clip.click(pin, { after: 500 });
    await clip.click('#admin-field-user');
    await clip.type(user);
    await clip.click('[data-testid=app-admin-save]', { after: 1200 });
    await clip.click('[data-testid=app-nav-targets]', { after: 700 });
  });
  await clip.click(page.getByTestId('app-home').getByRole('link', { name: 'web-01' }).first());
  await page.getByTestId('app-session-status').filter({ hasText: 'Open' }).first().waitFor({ timeout: 30000 });
  await clip.pause(500);
  await clip.type('cd shop-api && git log --oneline');
  await clip.press('Enter', { after: 1500 });
}
