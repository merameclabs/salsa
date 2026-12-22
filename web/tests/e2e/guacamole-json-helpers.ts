// Guacamole's encrypted JSON from an application's backend, for the specs of
// the login server's sign-ins by it: a blob made with `openssl` by the recipe in Guacamole's manual
// (tools/guacamole-json/encrypt-json.sh), under the key the server shares (global-setup.ts), and
// posted to /api/tokens.

import { execFileSync } from 'node:child_process';
import { appendFileSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { request } from '@playwright/test';

import { env, sshd } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

const ROOT = fileURLToPath(new URL('../../..', import.meta.url));

/** The blob of `json`, made with `openssl` by the manual's recipe, under the server's key. */
export function seal(json: object): string {
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-guac-json-'));
  try {
    const file = path.join(dir, 'user.json');
    writeFileSync(file, JSON.stringify(json));
    return execFileSync(path.join(ROOT, 'tools/guacamole-json/encrypt-json.sh'), [env('SALSA_E2E_GUACAMOLE_JSON_KEY'), file], {
      encoding: 'utf8',
    });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** A JSON for `username`, ending in a minute, with `connections`. */
export function userJson(username: string, connections: Record<string, object>): object {
  return { username, expires: Date.now() + 60_000, connections };
}

/** The run's sshd as a Guacamole ssh connection, pinned by its host key. */
export function sshConnection(): object {
  const s = sshd();
  return { protocol: 'ssh', parameters: { hostname: '127.0.0.1', port: String(s.port), username: s.user, 'host-key': s.host_key } };
}

/** The sshd accepts target `name`'s certificate: its principal listed, as `sshTargetName` lists one. */
export function admitted(name: string): void {
  const s = sshd();
  appendFileSync(s.principals, `${name}/${s.user}\n`);
}

/** Posts `blob` as the application's backend does, to `at`: the answer's status and body. */
export async function post(blob: string, at = '/api/tokens'): Promise<{ status: number; body: Record<string, unknown> }> {
  const backend = await request.newContext({ ignoreHTTPSErrors: true });
  try {
    const answer = await backend.post(`${loginUrl()}${at}`, { form: { data: blob } });
    return { status: answer.status(), body: (await answer.json()) as Record<string, unknown> };
  } finally {
    await backend.dispose();
  }
}
