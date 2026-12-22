// The app's test hook (web/tests/test-hook.ts, `window.__salsaAppTest`) as a script a driver puts
// in a page: test-hook.ts with its types stripped, in a function of its own that installs the hook
// (once: a second run does nothing). It imports nothing (test-hook.ts's imports are of types
// alone), so it runs as a classic script, through Playwright's `addInitScript` or `evaluate` and
// WebDriver's `execute/sync` alike, which the page's CSP doesn't apply to.
//
//   node web/scripts/test-hook-script.ts      prints it
//
// The e2e tests' app-helpers.ts and the harness's browser.mjs import `testHookScript`.

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { transformSync } from 'rolldown/utils';

export const TEST_HOOK_FILE = path.join(import.meta.dirname, '..', 'tests', 'test-hook.ts');

const INSTALL = /^export function installTestHook\(\)/m;

let made: string | undefined;

/** The script, made once for each process. Throws when test-hook.ts doesn't strip to one module
 * whose only export is `installTestHook` and whose only imports are types. */
export function testHookScript(): string {
  if (made !== undefined) return made;
  const { code, errors } = transformSync(TEST_HOOK_FILE, readFileSync(TEST_HOOK_FILE, 'utf8'), { lang: 'ts' });
  if (errors.length > 0) throw new Error(`${TEST_HOOK_FILE}: ${errors.map((e) => e.message).join('; ')}`);
  if (!INSTALL.test(code)) throw new Error(`${TEST_HOOK_FILE} exports no installTestHook()`);
  const body = code.replace(INSTALL, 'function installTestHook()');
  const left = body.split('\n').filter((line) => /^\s*(import|export)\b/.test(line));
  if (left.length > 0) throw new Error(`${TEST_HOOK_FILE} imports or exports more than types and installTestHook(): ${left.join(' | ')}`);
  made = `(() => {\n${body}\ninstallTestHook();\n})();\n`;
  return made;
}

if (process.argv[1] !== undefined && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.stdout.write(testHookScript());
}
