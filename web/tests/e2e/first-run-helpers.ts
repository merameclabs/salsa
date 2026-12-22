// First run's own servers. First run happens once per server,
// so each first-run test starts a `salsa serve` of its own in login mode on a new, empty state
// directory, with no --config: no identity provider, `[admin]`'s default, and first run open. Never
// the shared login server (SALSA_LOGIN_URL), whose frank holds `admin`.

import { type ChildProcess, spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { test } from '@playwright/test';

import { heldPort, onHeldPort } from './app-held-port.ts';
import { env } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';


/** The stderr line's shape. */
export const FIRST_RUN_LINE = /^salsa serve: first run: open (https?:\/\/\S+\/app\/setup#code=([0-9A-Z]{4}(?:-[0-9A-Z]{4}){4})) to make the first admin$/;

/** What a start printed: its stdout's listening line, and its stderr's lines so far. */
export interface Started {
  readonly stdout: string;
  readonly stderr: () => readonly string[];
}

export interface FirstRunServer {
  /** The server's public URL, `https://localhost:PORT` (`http://` with `plainHttp`). */
  readonly url: string;
  /** The first-run link, from the stderr line. */
  readonly link: string;
  /** The code in it. */
  readonly code: string;
  /** The state directory. */
  readonly state: string;
  /** Stops the server and removes its state directory. */
  stop(): Promise<void>;
  /** Stops it and starts it again on the same state directory; what it printed is the caller's. */
  restart(): Promise<Started>;
}

/** Starts `salsa serve` and waits for stdout's listening line, keeping every stderr line. Its first
 * start (`held`) takes the port's held sockets; a restart binds the port the last one let go. */
function serve(url: string, port: number, state: string, held: boolean): Promise<{ child: ChildProcess; started: Started }> {
  const args = ['serve', '--listen', `127.0.0.1:${port}`, '--public-url', url, '--state-dir', state, '--web-root', webRoot()];
  const [cmd, argv] = held ? onHeldPort(port, env('SALSA_E2E_BIN'), args) : [env('SALSA_E2E_BIN'), args];
  const child = spawn(cmd, argv, { stdio: ['ignore', 'pipe', 'pipe'] });
  const lines: string[] = [];
  createInterface({ input: child.stderr! }).on('line', (line) => lines.push(line));
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`salsa serve printed nothing within 60 s: ${lines.join('\n')}`)), 60_000);
    child.once('error', (e) => reject(e));
    child.once('exit', (code) => reject(new Error(`salsa serve exited (${code}) before it listened: ${lines.join('\n')}`)));
    createInterface({ input: child.stdout! }).once('line', (stdout) => {
      clearTimeout(timer);
      child.removeAllListeners('exit');
      resolve({ child, started: { stdout, stderr: () => [...lines] } });
    });
  });
}

/** Stops `child` (SIGTERM, then SIGKILL after 10 s) and resolves once it has exited. */
export function stopped(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
  return new Promise((resolve) => {
    const kill = setTimeout(() => child.kill('SIGKILL'), 10_000);
    child.once('exit', () => {
      clearTimeout(kill);
      resolve();
    });
    child.kill('SIGTERM');
  });
}

/** A first-run server on a new, empty state directory under the test's output directory. With
 * `plainHttp`, on plain `http://localhost:PORT`, as the quick start serves it. */
export async function startFirstRun({ plainHttp = false }: { plainHttp?: boolean } = {}): Promise<FirstRunServer> {
  const base = test.info().outputPath('first-run');
  rmSync(base, { recursive: true, force: true });
  mkdirSync(base, { recursive: true });
  const state = mkdtempSync(path.join(base, 'state-'));
  const port = heldPort();
  const url = `${plainHttp ? 'http' : 'https'}://localhost:${port}`;
  let { child, started } = await serve(url, port, state, true);
  // The line is written before the listening line, so it is there now.
  const line = started.stderr().find((l) => l.startsWith('salsa serve: first run: '));
  const match = line === undefined ? null : FIRST_RUN_LINE.exec(line);
  // The link is the server's own URL's: `https://` unless `plainHttp`.
  if (match === null || match[1] === undefined || match[2] === undefined || !match[1].startsWith(`${url}/`)) {
    await stopped(child);
    throw new Error(`no first-run line on stderr: ${started.stderr().join('\n')}`);
  }
  return {
    url,
    link: match[1],
    code: match[2],
    state,
    async stop() {
      await stopped(child);
      // What the server logged stays beside the test's other output (kept when it fails).
      writeFileSync(path.join(base, 'serve.log'), started.stderr().join('\n'));
      rmSync(state, { recursive: true, force: true });
    },
    async restart() {
      await stopped(child);
      ({ child, started } = await serve(url, port, state, false));
      return started;
    },
  };
}
