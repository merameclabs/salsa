// The guides' own server: what the user's and the administrator's guides walk
// through, from a new server's first run. A `salsa serve` in login mode on an empty state directory,
// whose config names a test identity provider of its own (first run is open: nobody holds admin),
// with an sshd of its own for the target `web-1` and a vnc testenv for `desk-1`, which the admin
// adds in the app. Nothing of the suite's shared servers is in it, so the guides' pictures show
// only what the walk made, the same at each run (embed-shots.ts compares them).

import { type ChildProcess, spawn } from 'node:child_process';
import { appendFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { test } from '@playwright/test';

import { heldPort, onHeldPort } from './app-held-port.ts';
import { type Vnc, env, startVnc, stopVnc } from './desktop-helpers.ts';
import { FIRST_RUN_LINE, stopped } from './first-run-helpers.ts';
import { webRoot } from './web-root.ts';

const START_MS = 60_000;

export interface GuideServer {
  /** The server's public URL, `https://localhost:PORT`. */
  readonly url: string;
  /** The first-run link salsa serve printed. */
  readonly link: string;
  readonly state: string;
  /** What an admin types for `web-1`: the sshd's port, user and host key pin. */
  readonly sshd: { readonly port: number; readonly user: string; readonly host_key_sha256: string };
  /** The desktop an admin adds as `desk-1`. */
  readonly vnc: Vnc;
  /** Stops every process it started, and removes its state. */
  stop(): Promise<void>;
}

/** Starts `bin args…` (on the sockets held for `held`, when given) and resolves with its first
 * stdout line, keeping its stderr's lines. */
function started(bin: string, args: string[], held?: number): Promise<{ child: ChildProcess; line: string; stderr: string[] }> {
  const [cmd, argv] = held === undefined ? [bin, args] : onHeldPort(held, bin, args);
  const child = spawn(cmd, argv, { stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'warn' } });
  const stderr: string[] = [];
  createInterface({ input: child.stderr! }).on('line', (l) => {
    stderr.push(l);
    process.stderr.write(`${path.basename(bin)}: ${l}\n`);
  });
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      child.kill('SIGTERM');
      reject(new Error(`${bin} ${args[0]} printed nothing within ${START_MS} ms: ${stderr.join('\n')}`));
    }, START_MS);
    child.once('error', (e) => reject(e));
    child.once('exit', (code) => reject(new Error(`${bin} ${args.join(' ')} exited (${code}) before it was ready: ${stderr.join('\n')}`)));
    createInterface({ input: child.stdout! }).once('line', (line) => {
      clearTimeout(timer);
      child.removeAllListeners('exit');
      resolve({ child, line, stderr });
    });
  });
}

/** Starts the guides' server: its IdP, sshd and desktop, then `salsa serve` with first run open. */
export async function startGuideServer(): Promise<GuideServer> {
  const children: ChildProcess[] = [];
  let vnc: Vnc | null = null;
  const base = test.info().outputPath('guide-server');
  rmSync(base, { recursive: true, force: true });
  mkdirSync(base, { recursive: true });
  const state = mkdtempSync(path.join(base, 'state-'));
  const stop = async () => {
    for (const c of children.reverse()) await stopped(c);
    if (vnc !== null) await stopVnc(vnc);
    rmSync(base, { recursive: true, force: true });
  };
  try {
    const dev = env('SALSA_E2E_DEV_BIN');
    // The IdP is told the server's URL before the server starts: its port held until then.
    const port = heldPort();
    const url = `https://localhost:${port}`;
    const idp = await started(dev, ['testenv', 'idp', '--json', '--redirect-uri', `${url}/auth/oidc/callback`]);
    children.push(idp.child);
    const i = JSON.parse(idp.line) as { issuer: string; client_id: string; client_secret_file: string; ca_file: string };
    const sshd = await started(dev, ['testenv', 'sshd', '--json', '--target', 'web-1']);
    children.push(sshd.child);
    const s = JSON.parse(sshd.line) as { port: number; user: string; host_key_sha256: string; user_ca_keys: string };
    vnc = await startVnc();

    const config = path.join(state, 'salsa.toml');
    writeFileSync(
      config,
      [
        '[oidc]',
        `issuer = ${JSON.stringify(i.issuer)}`,
        `client_id = ${JSON.stringify(i.client_id)}`,
        `client_secret_file = ${JSON.stringify(i.client_secret_file)}`,
        `ca_file = ${JSON.stringify(i.ca_file)}`,
        '',
        // The targets are on this machine.
        '[dialer]',
        'allow_loopback = true',
        '',
      ].join('\n'),
    );
    const serve = await started(env('SALSA_E2E_BIN'), [
      'serve', '--listen', `127.0.0.1:${port}`, '--public-url', url, '--state-dir', state, '--web-root', webRoot(), '--config', config,
    ], port);
    children.push(serve.child);
    // The first-run line is written before the listening line.
    const match = serve.stderr.map((l) => FIRST_RUN_LINE.exec(l)).find((m) => m !== null);
    if (match?.[1] === undefined) throw new Error(`no first-run line on stderr: ${serve.stderr.join('\n')}`);
    // The sshd trusts this server's user CA, which signs each session's certificate.
    appendFileSync(s.user_ca_keys, readFileSync(path.join(state, 'keys', 'ssh-user-ca.pub'), 'utf8'));
    return { url, link: match[1], state, sshd: { port: s.port, user: s.user, host_key_sha256: s.host_key_sha256 }, vnc, stop };
  } catch (e) {
    await stop();
    throw e;
  }
}
