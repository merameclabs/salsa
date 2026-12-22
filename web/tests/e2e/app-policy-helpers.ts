// The login server's policy, which the suite's workers share: a test that sets it does so alone.

import { mkdirSync, rmSync } from 'node:fs';
import path from 'node:path';

import { env } from './desktop-helpers.ts';

/** Runs `body` while no other worker runs one of `name`, by a directory made atomically in the login
 * server's state directory, waited for with a deadline. `policy` is the one tests that set the
 * login server's policy take, each setting back the text it read. */
export async function alone<T>(name: string, body: () => Promise<T>): Promise<T> {
  const lock = path.join(env('SALSA_E2E_LOGIN_STATE'), `${name}.lock`);
  const deadline = Date.now() + 90_000;
  for (;;) {
    try {
      mkdirSync(lock);
      break;
    } catch {
      if (Date.now() > deadline) throw new Error(`${lock} was held for 90 s`);
      await new Promise((r) => setTimeout(r, 100));
    }
  }
  try {
    return await body();
  } finally {
    rmSync(lock, { recursive: true, force: true });
  }
}
