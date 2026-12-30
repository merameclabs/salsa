// The packages' tarballs (pack-packages.mjs): the published manifest, the notices, and the
// declarations a tarball carries. checks/embed/packages.sh installs the tarballs themselves.

import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';

import { reachedDeclarations } from './declarations.mjs';
import { BUNDLED, PACKAGES, RUST_STD, bundledWork, crateWorks, licenceText, manifest, notices, stamped, stdWorks } from './pack-packages.mjs';

const packages = path.resolve(import.meta.dirname, '..', 'packages');
const workspace = (which: string) => JSON.parse(readFileSync(path.join(packages, which, 'package.json'), 'utf8'));
const versions = {
  '@salsa/client': workspace('client').version,
  '@salsa/elements': workspace('elements').version,
  '@salsa/api': workspace('api').version,
  '@salsa/sdk': workspace('sdk').version,
};
const bundledOf = (which: 'client' | 'elements' | 'api' | 'sdk') => BUNDLED[which].flatMap((entry: { package?: string }) => (entry.package === undefined ? [] : [entry.package]));

test('a release\'s SDK says the release\'s version, in the one place its module says it', () => {
  assert.equal(stamped('a("0.2.0")', '0.2.0', '0.2.0-dev.25'), 'a("0.2.0-dev.25")');
  assert.throws(() => stamped('a("0.1.0")', '0.2.0', '0.3.0'), /0 times/);
  assert.throws(() => stamped('a("0.2.0", "0.2.0")', '0.2.0', '0.3.0'), /2 times/);
});

test('a published manifest: no dependency a host would have to fetch, nothing of the workspace, no internal entry', () => {
  const client = manifest('client', workspace('client'), versions, bundledOf('client'));
  assert.deepEqual(Object.keys(client), ['name', 'version', 'description', 'type', 'license', 'exports', 'files']);
  assert.equal(client.name, '@salsa/client');
  assert.deepEqual(Object.keys(client.exports), ['.']);
  assert.deepEqual(client.exports['.'], { types: './dist/types/index.d.ts', import: './dist/salsa-client.js' });
  assert.equal(client.dependencies, undefined, 'ghostty-web and fzstd are in its files');
  assert.deepEqual(client.files, ['dist', 'README.md', 'LICENSE.md', 'THIRD-PARTY-NOTICES.md']);

  const elements = manifest('elements', workspace('elements'), versions, bundledOf('elements'));
  assert.deepEqual(Object.keys(elements.exports), ['.', './lists']);
  assert.deepEqual(elements.dependencies, { '@salsa/client': versions['@salsa/client'] });
  for (const m of [client, elements]) {
    for (const key of ['private', 'scripts', 'engines', 'devDependencies']) assert.equal(key in m, false, `${m.name} has ${key}`);
    assert.equal(m.license, 'SEE LICENSE IN LICENSE.md');
  }
});

test('a manifest is refused for a dependency that is neither bundled nor packed, a loose range, or an export outside dist/', () => {
  const base = workspace('elements');
  assert.throws(() => manifest('elements', { ...base, dependencies: { ...base.dependencies, preact: '11.2.0' } }, versions, []), /preact is neither bundled/);
  assert.throws(() => manifest('elements', { ...base, dependencies: { '@salsa/client': '^0.1.0' } }, versions, []), /not exactly/);
  assert.throws(() => manifest('elements', { ...base, exports: { ...base.exports, './ui': './src/ui.ts' } }, versions, []), /outside dist/);
  // Without its bundled list, the client's own dependencies are refused: none ships without a notice.
  assert.throws(() => manifest('client', workspace('client'), versions, []), /neither bundled/);
});

test("@salsa/api's published manifest: the exports of its publishConfig, in dist/, not its workspace's sources; its version the API's", () => {
  const pkg = workspace('api');
  assert.deepEqual(pkg.exports, { '.': './src/index.ts' }, "Salsa's app imports its sources");
  const api = manifest('api', pkg, versions, []);
  assert.deepEqual(Object.keys(api), ['name', 'version', 'description', 'type', 'license', 'exports', 'files']);
  assert.deepEqual(api.exports, { '.': { types: './dist/types/index.d.ts', import: './dist/salsa-api.js' } });
  const contract = JSON.parse(readFileSync(path.resolve(packages, '..', '..', 'api', 'openapi.json'), 'utf8'));
  assert.equal(api.version, contract.info.version);
  for (const key of ['private', 'scripts', 'engines', 'publishConfig', 'dependencies']) assert.equal(key in api, false, `@salsa/api has ${key}`);
  // A publishConfig export outside dist/ is refused as a workspace one is.
  assert.throws(() => manifest('api', { ...pkg, publishConfig: { exports: { '.': './src/index.ts' } } }, versions, []), /outside dist/);
});

test("@salsa/sdk's published manifest: the exports of its publishConfig, in dist/, and @salsa/api at exactly its version", () => {
  const pkg = workspace('sdk');
  assert.deepEqual(pkg.exports, { '.': './src/index.ts' }, "Salsa's tests and examples import its sources");
  const sdk = manifest('sdk', pkg, versions, bundledOf('sdk'));
  assert.deepEqual(Object.keys(sdk), ['name', 'version', 'description', 'type', 'license', 'exports', 'files', 'dependencies']);
  assert.deepEqual(sdk.exports, { '.': { types: './dist/types/index.d.ts', import: './dist/salsa-sdk.js' } });
  assert.deepEqual(sdk.dependencies, { '@salsa/api': versions['@salsa/api'] });
  assert.throws(() => manifest('sdk', { ...pkg, dependencies: { '@salsa/api': '0.0.1' } }, versions, []), /not exactly/);
});

test('every dependency a workspace manifest names is bundled with a notice, or is the other package', () => {
  for (const which of Object.keys(PACKAGES) as ('client' | 'elements' | 'api' | 'sdk')[]) {
    for (const name of Object.keys(workspace(which).dependencies ?? {})) {
      assert.ok(bundledOf(which).includes(name) || name in versions, `${which}: ${name} has no notice in BUNDLED`);
    }
  }
});

test('the notices of a package that carries no work of others say so', () => {
  assert.equal(notices('@salsa/api', []), "# Third-party notices\n\n@salsa/api's files carry no work of others.\n");
});

test('the notices name each work, its version and licence, where it is, and carry the licence whole', () => {
  const text = notices('@salsa/client', [
    { name: 'ghostty-web', version: '0.4.0', licence: 'MIT', where: 'dist/salsa-client.js', from: 'https://example.test/g', text: 'MIT License\n\nCopyright (c) 2025 Coder\n' },
    { name: 'fzstd', version: '0.1.1', licence: 'MIT', where: 'dist/display-worker.js', from: 'https://example.test/f', text: 'MIT License\n\nCopyright (c) 2020 Arjun Barrett\n' },
  ]);
  assert.match(text, /^# Third-party notices\n\n@salsa\/client's files carry/);
  assert.match(text, /\n## ghostty-web 0\.4\.0 \(MIT\)\n\nIn dist\/salsa-client\.js\. From https:\/\/example\.test\/g\.\n\n {4}MIT License\n\n {4}Copyright \(c\) 2025 Coder\n/);
  assert.match(text, /\n## fzstd 0\.1\.1 \(MIT\)\n[^]*Copyright \(c\) 2020 Arjun Barrett\n$/);
});

const MIT = 'MIT License\n\nCopyright (c) 2020 Someone\n\nPermission is hereby granted, free of charge, to any person obtaining a copy\nof this software and associated documentation files (the "Software"), to deal\n';
const APACHE = '                Apache License\n          Version 2.0, January 2004\n\n   TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION\n';
const BSD = 'Copyright (c) 2016 Someone Else\n\nRedistribution and use in source and binary forms, with or\nwithout modification...\n3. Neither the name of the copyright holder\n';
const UNICODE = 'UNICODE LICENSE V3\n\nPermission is hereby granted, free of charge, to any person obtaining a\ncopy of data files and any associated documentation (the "Data Files")\n';

test("a crate's licence text: the first of a choice that ships, every part of an AND, read by what the text says", () => {
  assert.deepEqual(licenceText('Apache-2.0 OR MIT', { 'LICENSE-APACHE': APACHE, 'LICENSE-MIT': MIT }), { licence: 'MIT', text: MIT.trim() });
  assert.deepEqual(licenceText('MIT/Apache-2.0', { 'LICENSE-APACHE': APACHE }), { licence: 'Apache-2.0', text: APACHE.trim() });
  // A generic name holds whichever licence its text is; a file that only names the licences is none.
  assert.equal(licenceText('BSD-3-Clause OR Apache-2.0', { 'LICENSE.md': BSD, 'LICENSE-APACHE.md': APACHE }).licence, 'BSD-3-Clause');
  assert.equal(licenceText('MIT OR Apache-2.0', { LICENSE: 'MIT OR Apache-2.0\n', 'LICENSE-APACHE': APACHE }).licence, 'Apache-2.0');
  // Unicode's text grants as MIT's begins, and isn't MIT's.
  const both = licenceText('(MIT OR Apache-2.0) AND Unicode-3.0', { 'LICENSE-UNICODE': UNICODE, 'LICENSE-MIT': MIT });
  assert.deepEqual(both, { licence: 'MIT AND Unicode-3.0', text: `${MIT.trim()}\n\n${UNICODE.trim()}` });
  assert.throws(() => licenceText('MIT', { 'LICENSE-UNICODE': UNICODE }), /no licence text for MIT/);
  // A NOTICE goes with the licence.
  assert.equal(licenceText('Apache-2.0', { LICENSE: APACHE, NOTICE: 'Some notice\n' }).text, `${APACHE.trim()}\n\nSome notice`);
});

test('the pack fails for a crate linked into the codecs with no licence text, naming it', () => {
  const root = mkdtempSync(path.join(tmpdir(), 'salsa-pack-crates-'));
  const crate = (name: string, licence: string | null, files: Record<string, string>) => {
    const dir = path.join(root, name);
    mkdirSync(dir);
    writeFileSync(path.join(dir, 'Cargo.toml'), `[package]\nname = "${name}"\n`);
    for (const [file, text] of Object.entries(files)) writeFileSync(path.join(dir, file), text);
    return { name, version: '1.0.0', licence, source: 'registry+https://github.com/rust-lang/crates.io-index', repository: null, dir };
  };
  try {
    const good = crate('good', 'MIT OR Apache-2.0', { 'LICENSE-MIT': MIT, 'LICENSE-APACHE': APACHE });
    const vendored = { ...crate('vendored', 'BSD-3-Clause', { LICENSE: BSD }), source: null, repository: 'https://example.test/v' };
    const where = 'dist/salsa_codecs_bg.wasm';
    const works = crateWorks([good, vendored], where);
    assert.deepEqual(works.map((w: { name: string; licence: string; from: string }) => [w.name, w.licence, w.from]), [
      ['good', 'MIT OR Apache-2.0, taken as MIT', 'https://crates.io/crates/good/1.0.0'],
      ['vendored', 'BSD-3-Clause', 'https://example.test/v, as Salsa vendors it, with its changes'],
    ]);
    assert.match(notices('@salsa/client', works), /\n## good 1\.0\.0 \(MIT OR Apache-2\.0, taken as MIT\)\n\nIn dist\/salsa_codecs_bg\.wasm\. From https:\/\/crates\.io\/crates\/good\/1\.0\.0\.\n\n {4}MIT License\n/);

    // No licence file; a README that isn't one; a licence it doesn't ship; none named at all.
    const bare = crate('bare', 'MIT', { 'README.md': MIT });
    const apacheOnly = crate('apache-only', 'Apache-2.0', { 'LICENSE-MIT': MIT });
    const unnamed = crate('unnamed', null, { LICENSE: MIT });
    const odd = crate('odd', 'WTFPL', { LICENSE: 'DO WHAT THE ... YOU WANT TO\n' });
    assert.throws(
      () => crateWorks([good, bare, apacheOnly, unnamed, odd], where),
      (e: Error) => {
        assert.match(e.message, /^a crate linked into dist\/salsa_codecs_bg\.wasm has no licence text to ship:/);
        assert.match(e.message, /\n {2}bare 1\.0\.0 \([^)]*bare\): no licence text for MIT among its files \(none\)/);
        assert.match(e.message, /\n {2}apache-only 1\.0\.0 \([^)]*\): no licence text for Apache-2\.0 among its files \(LICENSE-MIT\)/);
        assert.match(e.message, /\n {2}unnamed 1\.0\.0 \([^)]*\): its Cargo\.toml names no licence/);
        assert.match(e.message, /\n {2}odd 1\.0\.0 \([^)]*\): no licence text for WTFPL among its files \(LICENSE\); LICENCES doesn't know WTFPL/);
        assert.doesNotMatch(e.message, /\bgood\b/);
        return true;
      },
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("@salsa/client's notices take in the codecs' crates and Ghostty, pinned to the ghostty-web that builds it", () => {
  const client = BUNDLED.client as { crates?: string; name?: string; of?: { package: string; version: string }; package?: string }[];
  assert.deepEqual(client.flatMap((e) => (e.crates === undefined ? [] : [e.crates])), ['salsa-codecs']);
  const ghostty = client.find((e) => e.name === 'Ghostty');
  assert.ok(ghostty?.of !== undefined, "Ghostty's notice names the ghostty-web it is for");
  assert.equal(ghostty.of.version, workspace('client').dependencies[ghostty.of.package]);
  // So are what its Zig build links into dist/ghostty-vt.wasm: Zig's library, and Unicode's data.
  for (const name of ['Zig', 'The Unicode Character Database']) {
    const work = client.find((e) => e.name === name);
    assert.deepEqual(work?.of, ghostty.of, `${name}'s notice is pinned to the ghostty-web that builds ghostty-vt.wasm`);
  }
  // On another ghostty-web, the pack stops until each is named again.
  const zig = client.find((e) => e.name === 'Zig')!;
  assert.throws(() => bundledWork({ ...zig, of: { package: 'ghostty-web', version: '0.3.9' } }), /Zig's notice is for ghostty-web 0\.3\.9's, and web\/node_modules has 0\.4\.0/);
  assert.match(bundledWork(zig).text, /Copyright \(c\) Zig contributors/);
});

test("the Rust standard library's notices: the pack fails on a rustc they aren't of, or a standard library with a crate they don't name", () => {
  const where = 'dist/salsa_codecs_bg.wasm (the Rust standard library, which the codecs link)';
  const rlibs = [...RUST_STD.crates.flatMap((c: { name: string; rlibs?: string[] }) => c.rlibs ?? [c.name.replaceAll('-', '_')]), ...RUST_STD.unlinked];
  const works = stdWorks(RUST_STD, { version: RUST_STD.rustc, rlibs }, where);
  const byName = new Map(works.map((w: { name: string }) => [w.name, w]));
  // The Rust project's own crates are one work, with core's Unicode tables; each crate from crates.io its own.
  const project = byName.get('The Rust Standard Library');
  assert.equal(project.version, RUST_STD.rustc);
  assert.match(project.from, /^https:\/\/github\.com\/rust-lang\/rust\/tree\/\S+\/library: its crates std, core, alloc,/);
  assert.match(project.text, /^Copyright \(c\) The Rust Project Contributors\n\nPermission is hereby granted[^]*UNICODE LICENSE V3[^]*The Crossbeam Project Developers/);
  assert.match(byName.get('dlmalloc').text, /^Copyright \(c\) 2014 Alex Crichton/);
  assert.equal(byName.get('dlmalloc').from, 'https://crates.io/crates/dlmalloc/0.2.14');
  // compiler_builtins's parts under LLVM's exception: its file, once.
  const builtins = byName.get('compiler_builtins');
  assert.equal(builtins.licence, 'MIT AND Apache-2.0 WITH LLVM-exception AND (MIT OR Apache-2.0), taken as MIT AND Apache-2.0 WITH LLVM-exception');
  assert.equal(builtins.text.match(/LLVM Exceptions to the Apache 2\.0 License/g)?.length, 1);

  // Another toolchain: the pack stops until its standard library is named.
  assert.throws(
    () => stdWorks(RUST_STD, { version: '1.100.0', rlibs }, where),
    /the Rust standard library's notices are rustc 1\.99\.1's, and the dev shell's rustc is 1\.100\.0: vendor its standard library's licences and name them in RUST_STD \(web\/packages\/client\/third-party\/rust-1\.99\.1\/README\.md says how\)/,
  );
  // The same rustc with a standard library of other crates (one more, one fewer): so does it.
  assert.throws(() => stdWorks(RUST_STD, { version: RUST_STD.rustc, rlibs: [...rlibs, 'foldhash'] }, where), /it has foldhash, which RUST_STD doesn't name; name what it links/);
  assert.throws(() => stdWorks(RUST_STD, { version: RUST_STD.rustc, rlibs: rlibs.filter((n: string) => n !== 'dlmalloc') }, where), /it lacks dlmalloc;/);
  // A crate it names whose text isn't vendored fails as a linked crate with none does.
  const bare = { ...RUST_STD, crates: [...RUST_STD.crates, { name: 'foldhash', version: '0.2.0', licence: 'Zlib' }] };
  assert.throws(() => stdWorks(bare, { version: RUST_STD.rustc, rlibs: [...rlibs, 'foldhash'] }, where), /foldhash 0\.2\.0 \([^)]*\): /);
});

test('a tarball carries the declarations its entries reach, and no others', () => {
  const out = mkdtempSync(path.join(tmpdir(), 'salsa-pack-test-'));
  try {
    mkdirSync(path.join(out, 'net'));
    writeFileSync(path.join(out, 'index.d.ts'), "export { type A } from './a.ts';\nexport * from './net/b.ts';\n");
    writeFileSync(path.join(out, 'lists.d.ts'), "import { type A } from './a.ts';\nexport declare const list: A;\n");
    writeFileSync(path.join(out, 'a.d.ts'), 'export interface A {}\n');
    writeFileSync(path.join(out, 'net', 'b.d.ts'), "import type { A } from '../a.ts';\nexport declare function b(a: A): void;\n");
    writeFileSync(path.join(out, 'a.test.d.ts'), 'export {};\n');
    writeFileSync(path.join(out, 'internal.d.ts'), "export * from './a.ts';\n");
    assert.deepEqual(reachedDeclarations(out, ['index.d.ts', 'lists.d.ts']).map(([file]: [string, string]) => file), ['index.d.ts', 'a.d.ts', 'net/b.d.ts', 'lists.d.ts']);
    writeFileSync(path.join(out, 'index.d.ts'), "export * from './gone.ts';\n");
    assert.throws(() => reachedDeclarations(out, ['index.d.ts']), /gone\.d\.ts is reached from the entry/);
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
});
