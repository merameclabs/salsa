// What the quick start's specs share (app-quick-start.spec.ts,
// app-quick-start-http.spec.ts, app-quick-start-open.spec.ts): the
// command's files, made by tools/quick-start/bundle.sh of the binary under test and served on
// 127.0.0.1 in place of the GitHub release, and stopping what a run started.

import { type ChildProcess, execFileSync } from 'node:child_process';
import { createReadStream, existsSync, readFileSync } from 'node:fs';
import { type Server, createServer } from 'node:http';
import { type AddressInfo, createServer as createNetServer } from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { env } from './desktop-helpers.ts';

const ROOT = fileURLToPath(new URL('../../..', import.meta.url));

/** Where the README's command downloads from. */
export const RELEASES = 'https://github.com/merameclabs/salsa/releases/latest/download';

/** The command's three files in `dir`, for `url`, of the binary under test, with the Salsa client's
 * builds in `clients`, if given. */
export function bundle(dir: string, url: string, clients?: string): void {
  const args = [path.join(ROOT, 'tools/quick-start/bundle.sh'), '--bin', env('SALSA_E2E_BIN'), '--out', dir, '--url', url];
  execFileSync('bash', clients === undefined ? args : [...args, '--clients', clients], {
    stdio: ['ignore', 'ignore', 'inherit'],
  });
}

/** Serves the files in `dir` over HTTP on 127.0.0.1. */
export async function serveFiles(dir: string): Promise<{ server: Server; url: string }> {
  const server = createServer((req, res) => {
    const name = path.basename(new URL(req.url ?? '/', 'http://x').pathname);
    const file = path.join(dir, name);
    if (name === '' || !existsSync(file)) {
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200, { 'content-type': 'application/octet-stream' });
    createReadStream(file).pipe(res);
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  return {
    server,
    url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`,
  };
}

/** Whether 127.0.0.1:`port` (0: any) can be bound, and the port it got. */
function tryPort(port: number): Promise<number | null> {
  return new Promise((resolve) => {
    const server = createNetServer();
    server.once('error', () => resolve(null));
    server.listen(port, '127.0.0.1', () => {
      const address = server.address();
      server.close(() => resolve(typeof address === 'object' && address !== null ? address.port : null));
    });
  });
}

/** A port of 127.0.0.1 that was free when picked, below the kernel's ephemeral range (no
 * connection's source port takes it), and let go: the quick start's script binds it in a salsa
 * serve of its own, so it can't be held for it. What starts on it is started again on another port
 * when it was taken meanwhile (`portTaken`, `PICKS`). */
export async function freePort(): Promise<number> {
  const FLOOR = 20_000;
  let low = 0;
  try {
    low = Number(readFileSync('/proc/sys/net/ipv4/ip_local_port_range', 'utf8').trim().split(/\s+/)[0]);
  } catch {
    // Not Linux.
  }
  if (Number.isInteger(low) && low > FLOOR + 1_000) {
    for (let i = 0; i < 100; i++) {
      const port = await tryPort(FLOOR + Math.floor(Math.random() * (low - FLOOR)));
      if (port !== null) return port;
    }
  }
  const port = await tryPort(0);
  if (port === null) throw new Error('no free TCP port on 127.0.0.1');
  return port;
}

/** How many ports a quick start is started on before a port taken each time fails the test. */
export const PICKS = 5;

/** Whether a quick start's output says that `port` was taken after it was picked: something
 * listened on it when the command started, or salsa serve's bind failed for the address being in
 * use. Said on stderr when it was, as the Rust testenvs say it (testenv.rs, `on_picked_port`). */
export function portTaken(output: string, port: number): boolean {
  const taken =
    output.includes(`quick start: something already listens on 127.0.0.1:${port}`) ||
    (output.includes('salsa serve stopped as it started') && output.includes(`127.0.0.1:${port}: Address already in use`));
  if (taken) process.stderr.write(`quick start: 127.0.0.1:${port} was taken by another process after it was picked; starting it again on another port\n`);
  return taken;
}

/** Stops a process group with TERM, and waits for its leader. */
export async function stopGroup(child: ChildProcess | null): Promise<void> {
  if (child === null || child.exitCode !== null || child.signalCode !== null) return;
  const exited = new Promise<void>((resolve) => child.once('exit', () => resolve()));
  try {
    process.kill(-child.pid!, 'SIGTERM');
  } catch {
    return;
  }
  const timer = setTimeout(() => {
    try {
      process.kill(-child.pid!, 'SIGKILL');
    } catch {
      // gone
    }
  }, 15_000);
  await exited;
  clearTimeout(timer);
}

