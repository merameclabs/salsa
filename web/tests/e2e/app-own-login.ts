// A login server of a test's own, with the test IdP: for what the suite's shared login server
// doesn't have (step-up on, the kinds of admin), or what a test would change for the others
// (removing a person). Its people sign in through the IdP (`idpSignIn`).

import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { mkdtempSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { heldPort, onHeldPort } from './app-held-port.ts';
import { env } from './desktop-helpers.ts';
import { stopped } from './first-run-helpers.ts';
import { webRoot } from './web-root.ts';

/** Starts `bin args…` and resolves with its first stdout line. */
function started(bin: string, args: string[]): Promise<{ child: ChildProcess; line: string }> {
  const child = spawn(bin, args, { stdio: ['ignore', 'pipe', 'pipe'] });
  const stderr: string[] = [];
  createInterface({ input: child.stderr! }).on('line', (l) => stderr.push(l));
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${bin} printed nothing within 60 s: ${stderr.join('\n')}`)), 60_000);
    child.once('exit', (code) => reject(new Error(`${bin} exited (${code}): ${stderr.join('\n')}`)));
    createInterface({ input: child.stdout! }).once('line', (line) => {
      clearTimeout(timer);
      child.removeAllListeners('exit');
      resolve({ child, line });
    });
  });
}

export interface OwnLogin {
  /** Its public URL: `https://localhost:PORT`. */
  readonly url: string;
  /** Its state directory, for the CLI. */
  readonly state: string;
  /** Stops the server and its IdP. */
  stop(): Promise<void>;
}

/** A login server on a new state directory under `base`, with the test IdP as its `[oidc]`, the
 * lines of `admin` as its `[admin]` (none: the defaults, roles `["admin"]` and step-up on), and
 * each of `grants` (an email, a role) granted before it starts. With `loopback`, its dialer
 * reaches 127.0.0.1 (`[dialer] allow_loopback`), where the run's test sshd is: for a test whose
 * people open a target. */
export async function ownLogin(
  base: string,
  { admin = [], grants, loopback = false }: { admin?: readonly string[]; grants: readonly (readonly [string, string])[]; loopback?: boolean },
): Promise<OwnLogin> {
  const state = mkdtempSync(path.join(base, 'state-'));
  const children: ChildProcess[] = [];
  const stop = async () => {
    for (const c of children.reverse()) await stopped(c);
  };
  try {
    const port = heldPort();
    const url = `https://localhost:${port}`;
    const idp = await started(env('SALSA_E2E_DEV_BIN'), ['testenv', 'idp', '--json', '--redirect-uri', `${url}/auth/oidc/callback`]);
    children.push(idp.child);
    const i = JSON.parse(idp.line) as { issuer: string; client_id: string; client_secret_file: string; ca_file: string };
    const config = path.join(state, 'salsa.toml');
    writeFileSync(
      config,
      [
        '[oidc]',
        `issuer = ${JSON.stringify(i.issuer)}`,
        `client_id = ${JSON.stringify(i.client_id)}`,
        `client_secret_file = ${JSON.stringify(i.client_secret_file)}`,
        `ca_file = ${JSON.stringify(i.ca_file)}`,
        ...(admin.length === 0 ? [] : ['[admin]', ...admin]),
        ...(loopback ? ['[dialer]', 'allow_loopback = true'] : []),
        '',
      ].join('\n'),
    );
    for (const [email, role] of grants) execFileSync(env('SALSA_E2E_BIN'), ['user', 'grant', email, role, '--state-dir', state]);
    const serve = await started(...onHeldPort(port, env('SALSA_E2E_BIN'), [
      'serve', '--listen', `127.0.0.1:${port}`, '--public-url', url, '--state-dir', state, '--web-root', webRoot(), '--config', config,
    ]));
    children.push(serve.child);
    return { url, state, stop };
  } catch (e) {
    await stop();
    throw e;
  }
}
