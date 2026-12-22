// bundle-room.against: `just bundle-size --against REV` names a module a change adds, and its
// gzipped size, and nothing the change left alone.
//
// The change is made to a copy: this checkout's web/ as it is, in the check's scratch, with a
// module the app's entry imports (as 53.bundle.room's `--self` builds the copy: bundle-room.mjs's
// measureWorking). The copy is read as `--against` reads another commit's tree (`analyse`, of a
// scratch), this checkout's build is what it is compared with, and what differs is what the
// command prints (`changes`, `changeLines`). So the two trees' modules are one name and one size
// wherever each was built: a module that differed by its tree would be listed, and fail this.
//
// The copy is built in a thread of its own (against-copy.mjs, a worker) while this checkout's build
// is read: the two are most of the check's time, and neither needs the other.

import { mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { Worker } from 'node:worker_threads';

import { analyse, changeLines, changes, everyLimit } from '../../web/scripts/bundle-size.mjs';

const ROOT = path.join(import.meta.dirname, '..', '..');
const PROBE = 'app/src/against-probe.ts';
const MAIN = 'app/src/main.tsx';

class Failed extends Error {}
const fail = (why, lines = []) => {
  throw new Failed([`FAIL: ${why}`, ...lines].join('\n'));
};

const gate = process.env.GATE_TMP;
if (gate) mkdirSync(gate, { recursive: true });
const scratch = mkdtempSync(path.join(gate || os.tmpdir(), 'bundle-against-'));
try {
  const built = new Promise((resolve, reject) => {
    const worker = new Worker(new URL('./against-copy.mjs', import.meta.url), { workerData: { scratch, probe: PROBE, main: MAIN } });
    worker.once('message', resolve);
    worker.once('error', reject);
    worker.once('exit', (code) => reject(new Error(`against-copy.mjs ended (exit ${code}) and didn't say whether the copy was built`)));
  });
  // Both are waited for, so that the scratch isn't removed under a build that is still running.
  const [read, copy] = await Promise.allSettled([analyse(), built]);
  if (copy.status === 'rejected') throw copy.reason;
  if (copy.value.failed !== undefined) fail(`the copy wasn't built: ${copy.value.failed}`);
  if (read.status === 'rejected') throw read.reason;
  const before = read.value;
  const after = await analyse({ web: path.join(scratch, 'web'), root: scratch });
  const changed = changes(before, after, everyLimit());
  const lines = changeLines(changed, { name: 'this checkout', all: true });

  for (const c of changed) {
    if (c.field !== 'app_entry_js_kb' && c.field !== 'app_js_kb') {
      // The CSS, the packages and the WebAssembly: the change isn't in them.
      if (c.was !== c.now || c.files.length > 0 || c.modules.length > 0) fail(`${c.key} differs, and the change is to the app's JavaScript alone`, lines);
      continue;
    }
    const probe = c.modules.find((m) => m.name === PROBE);
    if (probe === undefined || probe.was !== null || !(probe.now > 100) || probe.by !== probe.now || probe.in === undefined) {
      fail(`${c.key} doesn't list ${PROBE} as a new module with its size and its file: ${JSON.stringify(probe)}`, lines);
    }
    // The largest first: the new module, then the entry that now imports it. Nothing else changed,
    // and a module that differed by where its tree is would be here.
    const names = c.modules.map((m) => m.name);
    if (names.join() !== [PROBE, MAIN].join()) fail(`${c.key}'s modules that changed aren't ${PROBE} and ${MAIN}: ${names.join(', ')}`, lines);
    // The file it is in grew. The budget may not have: with this module, another chunk imports
    // what it shares by other letters, and gzip once packed that one 157 bytes smaller.
    const file = c.files.find((f) => path.basename(f.name) === probe.in);
    if (file === undefined || !(file.by > 0)) fail(`${c.key}'s file ${probe.in}, which the module is in, isn't listed as grown: ${JSON.stringify(c.files)}`, lines);
    const line = new RegExp(`^ +\\+(\\d+\\.\\d\\d)  ${PROBE.replaceAll('.', '\\.')} \\(${probe.in.replaceAll('.', '\\.').replaceAll('*', '\\*')}\\): new, \\1$`);
    const at = lines.findIndex((l) => l.startsWith(`${c.key} `));
    const next = lines.findIndex((l, i) => i > at && !l.startsWith(' '));
    const own = lines.slice(at + 1, next < 0 ? lines.length : next);
    if (!own.some((l) => line.test(l))) fail(`${c.key}'s lines don't name ${PROBE} with its size`, lines);
  }
  console.log(lines.join('\n'));
  console.log(`ok: a module added to a copy of this checkout's web/ is named with its size under app_entry_js_kb and app_js_kb, and the rest is the same`);
} catch (e) {
  console.error(e instanceof Failed ? e.message : `FAIL: ${e instanceof Error ? (e.stack ?? e.message) : e}`);
  process.exitCode = 1;
} finally {
  // A gate's scratch is kept when its line fails, and deleted when it passes (gate-line.sh).
  if (!gate) rmSync(scratch, { recursive: true, force: true });
}
