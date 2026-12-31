// The README's quick start with the release binary, followed as written: the one
// command under its heading of its own (the section starts with the container image, which
// container.guide holds to the operator's guide), then the section's five steps, in a browser that
// refuses certificate errors and was told to trust nothing: Salsa is on plain http://localhost, a
// secure context, so the passkey needs no certificate. It reads the command and the tunnel for
// another computer from README.md, so the README can't change without this following it, and fails
// if the README asks for a certificate to be trusted again.
//
// What differs from a person's machine, and why:
// - The command's files come from a local HTTP server (tools/quick-start/bundle.sh of the binary
//   under test, with that server's URL), not from the GitHub release: the URL is the one word of
//   the command replaced. SALSA_PORT is a free port, not 8443. HOME is a directory of the test's,
//   with a space in its name, as a person's may have.
// - The browser is on "another computer": Playwright's Chromium with a HOME of its own, empty, and
//   a context that refuses certificate errors; it reaches Salsa on localhost, where the README's
//   `ssh -L` would put it. Its passkey is a virtual authenticator. Firefox and WebKit sign in over
//   http://localhost in app-quick-start-http.spec.ts.
// - Step 3's machine is `salsa-dev testenv authsshd` (bash, a password account named as the user
//   running the test) on 127.0.0.1, rather than the machine's own sshd, whose password no test has:
//   its port, pin and password are typed where the command printed port 22's.
// - Step 4's provider is a fake one on this machine (checks/app/vendor.py), at the base URL typed in
//   place of Anthropic's, whose agent runs one command and ends.
// - While it runs, the command is run again (the same HOME, then another port, then another HOME on
//   the same port): each stops before it touches anything, and the session goes on. After the
//   command's stop, the command it printed to start Salsa again starts it, and the command, run
//   again on another port, leaves that Salsa alone too; so it does a Salsa of another binary
//   serving that HOME's state directory (named relative to its working directory).
//
// With SALSA_QUICK_START_OUT set (checks/app/quick-start-measure.sh, the `app.quick-start`
// measure), it appends one JSON line of times to that file: from the command's start to the
// first-run link printed (link_ms), and to the terminal's first picture (picture_ms).

import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { appendFileSync, existsSync, mkdirSync, readdirSync, readFileSync, statSync } from 'node:fs';
import type { Server } from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import { type Browser, chromium, expect, test } from '@playwright/test';

import { field, fill, newSecret, save } from './app-admin-helpers.ts';
import { heldPort, onHeldPort } from './app-held-port.ts';
import { chooseTarget, screenText, typeLine } from './app-helpers.ts';
import { type Vendor, startVendor } from './app-runs-helpers.ts';
import { env } from './desktop-helpers.ts';
import { addVirtualAuthenticator } from './helpers.ts';
import { PICKS, RELEASES, bundle, freePort, portTaken, serveFiles, stopGroup } from './quick-start-helpers.ts';

const ROOT = fileURLToPath(new URL('../../..', import.meta.url));

/** Its shell blocks, each without the indent of the list item it is in. */
function shBlocks(text: string): string[] {
  return [...text.matchAll(/^( *)```sh\n([\s\S]*?)^ *```$/gm)].map((m) =>
    m[2]!
      .split('\n')
      .map((line) => line.slice(m[1]!.length))
      .join('\n')
      .trim(),
  );
}

/** The README's quick start: the release binary's command, and the tunnel from another computer. */
function readme(): { command: string; tunnel: string } {
  const text = readFileSync(path.join(ROOT, 'README.md'), 'utf8');
  const start = text.indexOf('\n## Quick start\n');
  expect(start, 'README.md has a "## Quick start" section').toBeGreaterThan(-1);
  const end = text.indexOf('\n## ', start + 1);
  const section = text.slice(start, end === -1 ? undefined : end);
  // The release binary's heading of its own, within the section, and its one command.
  const heading = /^### .*release binary.*$/m.exec(section);
  expect(heading, 'the quick start has a "### …release binary…" heading').not.toBeNull();
  const rest = section.slice(heading!.index + heading![0].length);
  const next = rest.search(/^#{2,3} /m);
  const binary = rest.slice(0, next === -1 ? undefined : next);
  expect(shBlocks(binary), "the release binary's command").toHaveLength(1);
  const [command] = shBlocks(binary) as [string];
  expect(command).toBe(`curl -fsSL ${RELEASES}/quick-start.sh | sh`);
  // The tunnel from another computer, once in the section, for the image and the binary alike.
  const tunnels = shBlocks(section).filter((b) => b.startsWith('ssh '));
  expect(tunnels, 'the tunnel from another computer').toHaveLength(1);
  const [tunnel] = tunnels as [string];
  expect(tunnel).toBe('ssh -N -L 8443:127.0.0.1:8443 HOST');
  // No step has the person trust a certificate (what a check by hand found failing in Firefox,
  // macOS and Windows): the quick start is plain HTTP on localhost.
  for (const word of ['ca.pem', 'certutil', 'add-trusted-cert', 'Trust its certificate', 'openssl', 'https://localhost']) {
    expect(section, `the quick start names no certificate step (${word})`).not.toContain(word);
  }
  expect(section).toContain('`http://localhost:8443`');
  return { command, tunnel };
}

/** Chromium, as a person's browser on this machine: HOME is theirs. */
function launch(home: string): Promise<Browser> {
  const executablePath = process.env['SALSA_CHROMIUM'];
  return chromium.launch({
    ...(executablePath ? { executablePath } : {}),
    args: ['--disable-audio-output'],
    env: { ...process.env, HOME: home },
  });
}

let files: Server | null = null;
let quickStart: ChildProcess | null = null;
let sshd: ChildProcess | null = null;
let browser: Browser | null = null;
let vendor: Vendor | null = null;

test.afterEach(async () => {
  await browser?.close();
  browser = null;
  vendor?.stop();
  vendor = null;
  // The command stops salsa serve on TERM, and says so.
  await stopGroup(quickStart);
  quickStart = null;
  sshd?.kill('SIGTERM');
  sshd = null;
  await new Promise<void>((resolve) => (files === null ? resolve() : files.close(() => resolve())));
  files = null;
});

test("the README's quick start, followed as written: one command, the first admin on http://localhost, a first connection, its terminal, an agent's first task @app @quick-start", async () => {
  test.setTimeout(240_000);
  const { tunnel, command } = readme();
  const elsewhere = test.info().outputPath('another computer');
  mkdirSync(elsewhere, { recursive: true });

  // The command's files, as a release would publish them.
  const dl = test.info().outputPath('download');
  const served = await serveFiles(dl);
  files = served.server;
  bundle(dl, served.url);

  // The machine to connect to: bash over SSH with a password, as the user running the test.
  const user = os.userInfo().username;
  const password = randomBytes(9).toString('base64url');
  const accounts = test.info().outputPath('accounts.json');
  execFileSync('sh', ['-c', 'umask 077; cat >"$1"', 'sh', accounts], {
    input: JSON.stringify({
      accounts: [{ user, methods: ['password'], password }],
    }),
  });
  sshd = spawn(env('SALSA_E2E_DEV_BIN'), ['testenv', 'authsshd', '--json', '--config', accounts], { stdio: ['ignore', 'pipe', 'inherit'] });
  const target = JSON.parse(
    await new Promise<string>((resolve, reject) => {
      sshd!.once('exit', (code) => reject(new Error(`authsshd exited (${code})`)));
      createInterface({ input: sshd!.stdout! }).once('line', resolve);
    }),
  ) as { port: number; host_key_sha256: string };

  // The command, as written but for the place it downloads from, on a port picked and let go (its
  // script binds it): started again on another port and HOME when the port was taken meanwhile.
  const run = command.replace(RELEASES, served.url);
  const runEnv = (h: string, p: number) => ({
    PATH: process.env['PATH'],
    HOME: h,
    SALSA_PORT: String(p),
    LANG: 'C.UTF-8',
    ...(process.env['TMPDIR'] ? { TMPDIR: process.env['TMPDIR'] } : {}),
  });
  let port = 0;
  let home = '';
  let started = 0;
  let said: string[] = [];
  for (let pick = 1; ; pick++) {
    port = await freePort();
    home = test.info().outputPath(pick === 1 ? 'a home' : `a home, pick ${pick}`);
    mkdirSync(home, { recursive: true });
    started = Date.now();
    const child = spawn('sh', ['-c', run], {
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: runEnv(home, port),
    });
    quickStart = child;
    const lines: string[] = [];
    said = lines;
    // Its last line before it waits on salsa serve, or its end (once its output is all read).
    const printed = await new Promise<boolean>((resolve) => {
      child.once('close', () => resolve(false));
      createInterface({ input: child.stderr! }).on('line', (line) => lines.push(line));
      createInterface({ input: child.stdout! }).on('line', (line) => {
        lines.push(line);
        if (line.startsWith('5. Give an agent a task: Targets')) resolve(true);
      });
    });
    if (printed) break;
    if (pick < PICKS && portTaken(lines.join('\n'), port)) continue;
    throw new Error(`the command exited (${child.exitCode}) before its steps:\n${lines.join('\n')}`);
  }
  const output = said.join('\n');
  const link = /^ {5}(http:\/\/localhost:\d+\/app\/setup#code=\S+)$/m.exec(output)?.[1];
  expect(link, `the first-run link, in:\n${output}`).toBeDefined();
  const linkMs = Date.now() - started;
  // The tunnel for another computer, as the README has it, with the user and port; no certificate.
  const printedTunnel = tunnel.replaceAll('8443', String(port)).replace('HOST', `${os.userInfo().username}@HOST`);
  expect(output).toContain(`     ${printedTunnel}\n`);
  expect(output).not.toContain('ca.pem');
  expect(output).not.toContain('certificate');
  expect(existsSync(path.join(home, '.salsa/tls')), 'no certificate made').toBe(false);
  expect(readFileSync(path.join(home, '.salsa/salsa.toml'), 'utf8')).not.toContain('[tls]');
  expect(new URL(link!).port).toBe(String(port));
  // What it made is the person's alone: its log holds the first-run link, and 127.0.0.1 is every
  // local user's.
  const mode = (file: string) => statSync(path.join(home, '.salsa', file)).mode & 0o777;
  expect(mode('.')).toBe(0o700);
  expect(mode('salsa.log')).toBe(0o600);
  // The download carries Salsa's licence and its notices of the works of others: the repository's.
  for (const file of ['LICENSE', 'NOTICE', 'THIRD-PARTY-NOTICES']) {
    const installed = readFileSync(path.join(home, '.salsa', file), 'utf8');
    expect(installed, `~/.salsa/${file}`).toBe(readFileSync(path.join(ROOT, file), 'utf8'));
  }
  // And the licences of the libraries of lib/ (GCC's), in full, with where their source is.
  const texts = path.join(home, '.salsa/licences');
  expect(readFileSync(path.join(texts, 'README'), 'utf8')).toMatch(/Built as: \/nix\/store\/\S+-x?gcc-[0-9.]+-(lib|libgcc)\n[^]*\n {2}Source: https:\/\//);
  const gcc = readdirSync(texts).filter((name) => name.startsWith('gcc-'));
  expect(gcc).toHaveLength(1);
  const [version = ''] = gcc;
  for (const file of ['COPYING3', 'COPYING.RUNTIME']) {
    expect(readFileSync(path.join(texts, version, file), 'utf8'), `~/.salsa/licences/${version}/${file}`).toBe(
      readFileSync(path.join(ROOT, 'licences', version, file), 'utf8'),
    );
  }

  // The browser on another computer, which trusts nothing it was given and refuses certificate
  // errors; Salsa is at its localhost, where the tunnel puts it.
  browser = await launch(elsewhere);
  const context = await browser.newContext({ ignoreHTTPSErrors: false });
  const page = await context.newPage();
  await addVirtualAuthenticator(page);

  // 1. The first admin, with a passkey, on http://localhost: a secure context, no certificate.
  await page.goto(link!);
  expect(await page.evaluate(() => [location.protocol, window.isSecureContext])).toEqual(['http:', true]);
  await page.getByTestId('app-first-run-email').fill('me@example.test');
  await page.getByTestId('app-first-run-name').fill('Me');
  await page.getByTestId('app-first-run-submit').click();
  await expect(page.getByTestId('app-user-menu')).toHaveText('me@example.test');
  // Its session cookie is the plain one, which every browser keeps on http://localhost.
  const cookies = await context.cookies();
  expect(cookies.map((c) => [c.name, c.secure, c.httpOnly, c.sameSite])).toEqual([['salsa_session', false, true, 'Strict']]);

  // 2. A first connection: Connections, then Add a connection, with the values step 2 names.
  await page.getByTestId('app-nav-admin').click();
  await page.getByTestId('app-admin-add').click();
  await fill(page, 'name', 'this-machine');
  await expect(field(page, 'kind-ssh')).toBeChecked();
  await fill(page, 'address.host', '127.0.0.1');
  await expect(field(page, 'address.port')).toHaveValue('22');
  await fill(page, 'address.port', String(target.port));
  await fill(page, 'user', user);
  await fill(page, 'host_trust.sha256', target.host_key_sha256);
  await expect(field(page, 'roles')).toHaveValue('admin');
  await newSecret(page, 'password_ref', password);
  await save(page, 'this-machine');

  // 3. Open it: Targets, then this-machine; its first picture, then a command's whole output (over
  // WebTransport or ws://: the page is on http).
  await page.getByTestId('app-nav-targets').click();
  const pictureMs = await page.getByTestId('salsa-target-this-machine').evaluate(
    (a, started) =>
      new Promise<number>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error('no salsa-ready within 20 s')), 20_000);
        document.addEventListener(
          'salsa-ready',
          () => {
            clearTimeout(timer);
            resolve(Date.now() - started);
          },
          { once: true },
        );
        (a as HTMLAnchorElement).click();
      }),
    started,
  );
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');
  await typeLine(page, "printf 'X-%s\\n' DONE");
  await expect.poll(() => screenText(page)).toMatch(/^X-DONE$/m);

  const out = process.env['SALSA_QUICK_START_OUT'];
  if (out) appendFileSync(out, `${JSON.stringify({ link_ms: linkMs, picture_ms: pictureMs })}\n`);
  test.info().annotations.push({
    type: 'quick-start',
    description: `link ${linkMs} ms, first picture ${pictureMs} ms`,
  });

  // 4. An LLM provider: its key is all it asks for (and here, where the fake one is).
  vendor = await startVendor(['shell', "printf 'salsa-%s\\n' task", 'say', 'It printed salsa-task.', 'done']);
  await page.getByTestId('app-nav-agents').click();
  await page.getByTestId('app-agents-nav-providers').click();
  await page.getByTestId('app-providers-add').click();
  const dialog = page.getByTestId('app-providers-edit-dialog');
  await dialog.getByTestId('app-providers-edit-more-summary').click();
  await dialog.getByTestId('app-providers-edit-url').fill(`http://127.0.0.1:${vendor.port}`);
  await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
  await dialog.getByTestId('app-providers-save').click();
  await expect(page.getByTestId('app-providers-tested')).toHaveText('claude works: it answered.');

  // 5. An agent's first task, from home, to its result.
  await page.getByTestId('app-nav-targets').click();
  const task = page.getByRole('region', { name: 'What should an agent do?' });
  await chooseTarget(task, 'app-runs-new-target', 'this-machine');
  await task.getByTestId('app-runs-new-task').fill('Which Linux is this, and how full is its disk?');
  await task.getByTestId('app-runs-new-start').click();
  await task.getByTestId('app-runs-new-status').getByRole('link').click();
  await expect(page.getByTestId('salsa-agent-steps').getByTestId('salsa-agent-step-model').last()).toHaveText('It said: It printed salsa-task.', { timeout: 30_000 });
  // Back to the terminal the next steps type in.
  await page.getByTestId('app-nav-targets').click();
  await page.getByTestId('salsa-target-this-machine').click();
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');

  // The command again, while it runs: it says so, and touches nothing of the running one's.
  const salsaHome = path.join(home, '.salsa');
  const log = () => readFileSync(path.join(salsaHome, 'salsa.log'), 'utf8');
  const before = {
    log: log(),
    serve: readFileSync(path.join(salsaHome, 'serve.json'), 'utf8'),
    bin: statSync(path.join(salsaHome, 'bin/salsa')).ino,
  };
  // Not spawnSync: the run downloads its script from this process's own server.
  const again = async (h: string, p: number): Promise<string> => {
    const child = spawn('sh', ['-c', run], { stdio: ['ignore', 'pipe', 'pipe'], env: runEnv(h, p) });
    let text = '';
    child.stdout.on('data', (b: Buffer) => (text += b.toString()));
    child.stderr.on('data', (b: Buffer) => (text += b.toString()));
    const code = await new Promise<number | null>((resolve) => child.once('close', (c) => resolve(c)));
    expect(code, `a second run: ${text}`).toBe(1);
    return text;
  };
  for (const p of [port, await freePort()]) {
    const said2 = await again(home, p);
    expect(said2).toContain(`quick start: Salsa is already running from ${salsaHome},\non http://localhost:${port} (pid `);
    expect(said2).not.toContain('Downloading');
  }
  const third = test.info().outputPath('a third home');
  const said3 = await again(third, port);
  expect(said3).toContain(`quick start: something already listens on 127.0.0.1:${port}: Salsa, from ${salsaHome} (pid `);
  expect(said3).toMatch(/\| SALSA_PORT=\d+ sh$/m);
  expect(said3).not.toContain(`SALSA_PORT=${port} sh`);
  expect(existsSync(path.join(third, '.salsa')), 'nothing made in the third HOME').toBe(false);
  const after = log();
  expect(after.startsWith(before.log), 'salsa.log only grew').toBe(true);
  expect(after).not.toContain('\0');
  expect(after).toContain(`salsa serve: first run: open ${link} to make the first admin`);
  expect(readFileSync(path.join(salsaHome, 'serve.json'), 'utf8')).toBe(before.serve);
  expect(statSync(path.join(salsaHome, 'bin/salsa')).ino).toBe(before.bin);
  await typeLine(page, "printf 'Y-%s\\n' STILL");
  await expect.poll(() => screenText(page)).toMatch(/^Y-STILL$/m);

  // Ctrl-C's TERM: the command stops salsa serve and says how to start it again.
  await browser.close();
  browser = null;
  await stopGroup(quickStart);
  quickStart = null;
  await expect.poll(() => said.join('\n')).toContain('Salsa stopped. Run the quick start again');

  // The command it printed to start Salsa again (its paths have a space in them) starts it.
  const stopped = said.join('\n');
  // Its last line gives an agent of the person's own the way in, at this Salsa's address.
  expect(stopped).toContain(`\n     claude mcp add --transport http salsa http://localhost:${port}/mcp\n`);
  const restart = /Salsa stopped\. Run the quick start again, or this, to start it again:\n {2}(.+)$/m.exec(stopped)?.[1];
  expect(restart, `the command to start it again, in:\n${stopped}`).toBeDefined();
  quickStart = spawn('sh', ['-c', restart!], {
    detached: true,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: runEnv(home, port),
  });
  const errors: string[] = [];
  createInterface({ input: quickStart.stderr! }).on('line', (line) => errors.push(line));
  const listening = JSON.parse(
    await new Promise<string>((resolve, reject) => {
      quickStart!.once('exit', (code) => reject(new Error(`${restart} exited (${code}):\n${errors.join('\n')}`)));
      createInterface({ input: quickStart!.stdout! }).once('line', resolve);
    }),
  ) as { event: string; url: string };
  quickStart.removeAllListeners('exit');
  expect(listening.event).toBe('listening');
  expect(listening.url).toBe(`http://127.0.0.1:${port}`);

  // The command again, on the port its own message would suggest: this Salsa wrote no serve.json
  // of the quick start's, and is found all the same, before anything is touched.
  const untouched = async (what: string, h: string, p: number, servedOn: number): Promise<void> => {
    const was = { log: log(), bin: statSync(path.join(salsaHome, 'bin/salsa')).ino };
    const text = await again(h, p);
    expect(text, what).toContain(`quick start: Salsa is already running from ${salsaHome},\non http://localhost:${servedOn} (pid `);
    expect(text, what).not.toContain('Downloading');
    expect(log(), what).toBe(was.log);
    expect(statSync(path.join(salsaHome, 'bin/salsa')).ino, what).toBe(was.bin);
  };
  await untouched('after the printed restart command', home, await freePort(), port);
  await stopGroup(quickStart);
  quickStart = null;

  // A copy of the binary elsewhere, serving that HOME's state directory, named relative to its
  // working directory: the command leaves it alone too.
  const copyDir = test.info().outputPath('a copy');
  mkdirSync(copyDir, { recursive: true });
  execFileSync('cp', ['-r', path.join(salsaHome, 'bin'), path.join(salsaHome, 'lib'), copyDir]);
  // Its port is held until it takes it (it is started here, not by the script).
  const other = heldPort();
  quickStart = spawn(
    ...onHeldPort(other, path.join(copyDir, 'bin/salsa'), [
      'serve', `--listen=127.0.0.1:${other}`, '--public-url', `http://localhost:${other}`, '--state-dir', 'state', '--config', 'salsa.toml',
    ]),
    { detached: true, cwd: salsaHome, stdio: ['ignore', 'pipe', 'pipe'], env: runEnv(home, other) },
  );
  createInterface({ input: quickStart.stderr! }).on('line', (line) => errors.push(line));
  await new Promise<string>((resolve, reject) => {
    quickStart!.once('exit', (code) => reject(new Error(`the copy exited (${code}):\n${errors.join('\n')}`)));
    createInterface({ input: quickStart!.stdout! }).once('line', resolve);
  });
  quickStart.removeAllListeners('exit');
  await untouched('beside a copy serving its state', home, await freePort(), other);
});
