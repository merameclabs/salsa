// Builds the browser's WASM codecs: crates/salsa-codecs for
// wasm32-unknown-unknown with SIMD, then wasm-bindgen's ES-module glue, into @salsa/client's
// web/packages/client/src/display/codecs/ (git-ignored, made fresh each time). `npm run build`
// runs it first.
//
// wasm-bindgen's CLI (the flake's) and the crate's wasm-bindgen (Cargo.lock's) must be the same
// version: the glue and the module are a pair. It stops, naming both, when they differ.

import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, rmSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const web = join(dirname(fileURLToPath(import.meta.url)), '..');
const root = join(web, '..');
const out = join(web, 'packages', 'client', 'src', 'display', 'codecs');

function run(cmd, args, env = {}) {
  execFileSync(cmd, args, { cwd: root, stdio: 'inherit', env: { ...process.env, ...env } });
}

/** Cargo.lock's version of `name`, which must be locked once. */
function locked(name) {
  const lock = readFileSync(join(root, 'Cargo.lock'), 'utf8');
  const versions = [...lock.matchAll(/\[\[package\]\]\nname = "([^"]+)"\nversion = "([^"]+)"/g)]
    .filter((m) => m[1] === name)
    .map((m) => m[2]);
  if (versions.length !== 1) {
    throw new Error(`Cargo.lock locks ${versions.length} versions of ${name}: ${versions.join(', ')}`);
  }
  return versions[0];
}

let cli;
try {
  cli = execFileSync('wasm-bindgen', ['--version'], { encoding: 'utf8' }).trim();
} catch (e) {
  console.error(`codecs: wasm-bindgen isn't on PATH (the flake's dev shell has it): ${e.message}`);
  process.exit(1);
}
const crate = locked('wasm-bindgen');
const version = cli.split(/\s+/)[1];
if (version !== crate) {
  console.error(
    `codecs: the wasm-bindgen CLI is ${version} (${cli}) but Cargo.lock's wasm-bindgen is ${crate}; ` +
      'they must be equal (the flake decides the CLI, and the crate follows it)',
  );
  process.exit(1);
}

run(
  'cargo',
  ['build', '-p', 'salsa-codecs', '--target', 'wasm32-unknown-unknown', '--profile', 'wasm', '--locked'],
  { CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS: '-C target-feature=+simd128' },
);
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
// Without the name and producers sections: the functions' names (about 43 kB of the module,
// which every desktop session fetches) and the toolchain's, which only a stack trace reads.
run('wasm-bindgen', [
  '--target',
  'web',
  '--remove-name-section',
  '--remove-producers-section',
  '--out-dir',
  out,
  join(root, 'target', 'wasm32-unknown-unknown', 'wasm', 'salsa_codecs.wasm'),
]);
console.log(`codecs: ${out} (wasm-bindgen ${version})`);
