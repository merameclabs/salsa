// The web build the suite's servers serve (`--web-root`): a copy of web/dist that global-setup.ts
// takes as the run starts (SALSA_E2E_WEB_ROOT), removed by global-teardown.ts. `npm run build`
// empties web/dist in place and writes new hashed assets, so a `just web-build` or a dev recipe's
// build in the same checkout would answer a suite serving web/dist itself with 404s.
import { cpSync, existsSync, mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const WEB_DIST = fileURLToPath(new URL('../../dist', import.meta.url));
const COPY_PREFIX = 'salsa-e2e-web-';

/** The run's copy, which global setup names in the workers' environment. */
export function webRoot(): string {
  const root = process.env['SALSA_E2E_WEB_ROOT'];
  if (!root) throw new Error('SALSA_E2E_WEB_ROOT is unset: global-setup.ts copies web/dist and sets it');
  return root;
}

/** Copies web/dist into a directory of the run's own and names it in SALSA_E2E_WEB_ROOT. */
export function copyWebBuild(): string {
  if (!existsSync(path.join(WEB_DIST, 'app', 'index.html'))) {
    throw new Error(`no ${WEB_DIST}/app/index.html: build the web client first (just web-build, or just e2e)`);
  }
  const root = mkdtempSync(path.join(tmpdir(), COPY_PREFIX));
  cpSync(WEB_DIST, root, { recursive: true });
  process.env['SALSA_E2E_WEB_ROOT'] = root;
  return root;
}

/** Whether `dir` is a copy `copyWebBuild` made: global teardown removes only that. */
export function isWebCopy(dir: string): boolean {
  return path.dirname(dir) === tmpdir() && path.basename(dir).startsWith(COPY_PREFIX);
}
