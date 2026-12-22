// Builds web/dist, each CONFIG's Vite build into dist/DIR, in the order given. `npm run build`'s
// last step, after the codecs and the packages, builds the live view, then the app:
//
//   node web/scripts/build-dist.mjs vite.live-view.config.ts:mcp-app vite.app.config.ts:app
//
// They are built into web/.dist-PID/ (git-ignored, at web/dist's depth), which web/dist is then
// synced from (sync-dir.mjs): only a file whose bytes changed is written, what the build no longer
// makes is removed (the old page's index.html and assets/ too), and web/dist
// itself is never removed. So a build of unchanged code leaves web/dist as it was, mtimes too,
// and the cargo builds that embed it (salsa-web's build.rs) compile nothing.

import { execFileSync } from 'node:child_process';
import { rmSync } from 'node:fs';
import path from 'node:path';
import { syncDir } from './sync-dir.mjs';

const web = path.join(import.meta.dirname, '..');
const stage = path.join(web, `.dist-${process.pid}`);
const vite = path.join(web, 'node_modules', 'vite', 'bin', 'vite.js');

const builds = process.argv.slice(2).map((arg) => arg.split(':'));
if (builds.length === 0 || builds.some((b) => b.length !== 2 || b[0] === '' || !/^[\w-]+$/.test(b[1]))) {
  console.error('usage: node web/scripts/build-dist.mjs CONFIG:DIR… (a Vite config under web/, and its directory under dist/)');
  process.exit(2);
}

rmSync(stage, { recursive: true, force: true });
try {
  for (const [config, out] of builds) {
    execFileSync(process.execPath, [vite, 'build', '--config', config, '--outDir', path.join(stage, out)], { cwd: web, stdio: 'inherit' });
  }
  const { written, removed } = syncDir(stage, path.join(web, 'dist'));
  console.log(`web/dist: ${written.length} files written, ${removed.length} removed, the rest unchanged`);
} catch (e) {
  // The build's own error is above (stdio inherited); a failure of the sync is this.
  if (e?.status === undefined) console.error(e?.stack ?? String(e));
  process.exitCode = e?.status ?? 1;
} finally {
  rmSync(stage, { recursive: true, force: true });
}
