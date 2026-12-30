// Stops the servers, the test IdP, the test sshd and the authsshd that global-setup.ts started,
// gives back the machine's lock it took, and removes the servers' state directories and the
// authsshd's accounts, and the run's copy of the web build (web-root.ts). With SALSA_E2E_NODES or
// SALSA_E2E_STORE, also the clusters' other nodes' state directories and their Postgres.

import { spawnSync } from 'node:child_process';
import { rmSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

import { isWebCopy } from './web-root.ts';

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

async function stop(pid: number, graceMs = 3_000): Promise<void> {
  if (!(pid > 0) || !alive(pid)) return;
  process.kill(pid, 'SIGTERM');
  const deadline = Date.now() + graceMs;
  while (alive(pid) && Date.now() < deadline) await new Promise((r) => setTimeout(r, 20));
  if (alive(pid)) process.kill(pid, 'SIGKILL');
}

export default async function globalTeardown(): Promise<void> {
  await stop(Number(process.env['SALSA_E2E_EMBED_PID']));
  await stop(Number(process.env['SALSA_E2E_EMBED_REACT_PID']));
  await stop(Number(process.env['SALSA_E2E_EMBED_IFRAME_PID']));
  await stop(Number(process.env['SALSA_E2E_EMBED_MINIMAL_PID']));
  await stop(Number(process.env['SALSA_E2E_EMBED_TAKE_OVER_PID']));
  // A cluster (tools/harness/cluster) gives each node 10 s to stop before it kills it: a SIGKILL
  // of the cluster before then would leave its nodes running.
  const grace = process.env['SALSA_E2E_NODE_DIRS'] ? 15_000 : 3_000;
  await stop(Number(process.env['SALSA_E2E_PID']), grace);
  await stop(Number(process.env['SALSA_E2E_LOGIN_PID']), grace);
  await stop(Number(process.env['SALSA_E2E_AUTH_PID']));
  await stop(Number(process.env['SALSA_E2E_BLACKHOLE_PID']));
  await stop(Number(process.env['SALSA_E2E_LEAN_PID']));
  await stop(Number(process.env['SALSA_E2E_VIDEO_PID']));
  await stop(Number(process.env['SALSA_E2E_BROKER_PID']));
  // salsa-dev testenv authsshd kills its sessions and deletes its directory on SIGTERM.
  await stop(Number(process.env['SALSA_E2E_AUTHSSHD_PID']));
  // salsa-dev testenv idp stops Dex and deletes its directory on SIGTERM.
  await stop(Number(process.env['SALSA_E2E_IDP_PID']));
  // salsa-dev testenv stops its sshd and deletes its directory on SIGTERM.
  await stop(Number(process.env['SALSA_E2E_SSHD_PID']));
  // The servers' Postgres (SALSA_E2E_STORE=postgres), once the servers are gone.
  for (const dir of (process.env['SALSA_E2E_STORES'] ?? '').split(',').filter(Boolean)) {
    spawnSync('python3', ['-I', fileURLToPath(new URL('../../../tools/harness/dev-store', import.meta.url)), 'stop', dir], {
      env: { ...process.env, SALSA_DEV_STORE: 'postgres' },
      stdio: 'inherit',
    });
  }
  // Last: the machine's lock that global-setup.ts took, once everything it started has stopped.
  await stop(Number(process.env['SALSA_E2E_TURN_PID']));
  for (const name of [
    'SALSA_E2E_STATE',
    'SALSA_E2E_LOGIN_STATE',
    'SALSA_E2E_AUTH_STATE',
    'SALSA_E2E_BLACKHOLE_STATE',
    'SALSA_E2E_BROKER_STATE',
    'SALSA_E2E_LEAN_STATE',
    'SALSA_E2E_VIDEO_STATE',
    'SALSA_E2E_ACCOUNTS',
  ]) {
    const dir = process.env[name];
    if (dir) rmSync(dir, { recursive: true, force: true });
  }
  for (const dir of [
    ...(process.env['SALSA_E2E_NODE_DIRS'] ?? '').split(',').filter(Boolean),
    process.env['SALSA_E2E_FRONT_TMP'],
  ]) {
    if (dir) rmSync(dir, { recursive: true, force: true });
  }
  // The copy of web/dist, and only a copy that global setup made: never a directory the variable
  // named on its way in (web/dist itself, say).
  const web = process.env['SALSA_E2E_WEB_ROOT'];
  if (web && isWebCopy(web)) rmSync(web, { recursive: true, force: true });
}
