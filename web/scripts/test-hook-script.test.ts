// The app's test hook as the drivers put it in a page (test-hook-script.ts).

import assert from 'node:assert/strict';
import { test } from 'node:test';
import vm from 'node:vm';

import { testHookScript } from './test-hook-script.ts';

/** A page with no session element: what the hook's install touches of it. */
function page() {
  const listened: string[] = [];
  const document = {
    querySelectorAll: () => [],
    addEventListener: (type: string) => listened.push(type),
  };
  const context = vm.createContext({ document, listened });
  vm.runInContext('globalThis.window = globalThis;', context);
  return context;
}

test('the script imports and exports nothing, and installs the hook once, however often it runs', () => {
  const script = testHookScript();
  assert.equal(testHookScript(), script);
  assert.doesNotMatch(script, /^\s*(import|export)\b/m);
  const context = page();
  vm.runInContext(script, context);
  vm.runInContext(script, context);
  const shape = vm.runInContext(
    'JSON.stringify({ keys: Object.keys(window.__salsaAppTest), frozen: Object.isFrozen(window.__salsaAppTest), listened, sessions: window.__salsaAppTest.sessions() })',
    context,
  ) as string;
  assert.deepEqual(JSON.parse(shape), { keys: ['sessions', 'of'], frozen: true, listened: ['salsa-status'], sessions: [] });
});
