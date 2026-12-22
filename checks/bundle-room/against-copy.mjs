// bundle-room.against's copy, built in a thread of its own (a worker of against.mjs) while
// against.mjs reads this checkout's build: this checkout's web/ as it is, in `workerData.scratch`,
// with a module the app's entry imports, built as 53.bundle.room's `--self` builds its copy
// (bundle-room.mjs's measureWorking). It posts `{}` when the copy is built, or `{ failed }`.

import { appendFileSync, existsSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { parentPort, workerData } from 'node:worker_threads';

import { measureWorking } from '../../web/scripts/bundle-room.mjs';

const ROOT = path.join(import.meta.dirname, '..', '..');
const { scratch, probe: PROBE, main: MAIN } = workerData;

try {
  measureWorking(ROOT, scratch, (into) => {
    const main = path.join(into, 'web', MAIN);
    if (!existsSync(main)) throw new Error(`web/${MAIN}, which this adds an import to, isn't there`);
    writeFileSync(
      path.join(into, 'web', PROBE),
      "export const probe: string[] = ['where a change went', 'is what this run says', 'a module by its name', 'and its bytes'];\n" +
        'export function probed(n: number): string {\n  return probe.map((p, i) => `${i + n}: ${p.toUpperCase()}`).join(String(n));\n}\n',
    );
    appendFileSync(main, "\nimport { probed } from './against-probe';\n(globalThis as unknown as { againstProbe: string }).againstProbe = probed(document.title.length);\n");
  });
  parentPort.postMessage({});
} catch (e) {
  parentPort.postMessage({ failed: e instanceof Error ? (e.stack ?? e.message) : String(e) });
}
