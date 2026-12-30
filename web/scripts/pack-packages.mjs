// The embed packages as tarballs: what a host installs, made
// offline from each package's built dist/ (`npm --prefix web run build`).
//
//   node web/scripts/pack-packages.mjs OUT_DIR [NAME...]   (`just packages`: all, into target/packages/)
//
// With NAMEs (`api sdk`), only those packages are packed.
//
// For @salsa/client, @salsa/elements, @salsa/api and @salsa/sdk it lays out a directory beside OUT_DIR's
// tarballs and runs `npm pack` on it, which writes OUT_DIR/salsa-NAME-VERSION.tgz. A tarball has:
//
// - **package.json**, the published manifest (`manifest`): the workspace's, less what is the
//   workspace's own. No `private`, scripts or `engines` (the packages run in a browser); no
//   `./internal` exports, which are Salsa's and name `src/`; and only the dependencies a host has
//   to install: @salsa/elements' one on @salsa/client, and @salsa/sdk's (the TypeScript SDK, for
//   an agent's code on Node) on @salsa/api, each at exactly its version. What @salsa/client
//   bundles (its workspace `dependencies`: ghostty-web and fzstd) is in its files already. Its
//   `exports` are the workspace's `publishConfig.exports` where it has them: @salsa/api's
//   workspace `exports` name its sources, which Salsa's app imports, and the published ones dist/.
// - **dist/**: the modules, workers and WebAssembly as built, byte for byte, and under dist/types
//   only the declarations its entries reach (the files its API report has, `reachedDeclarations`):
//   no test's, and none of `./internal`'s.
// - **README.md**, the package's.
// - **LICENSE.md**, the packages' licence (web/packages/LICENSE.md).
// - **THIRD-PARTY-NOTICES.md** (`notices`): the licence of each work of others that the files
//   carry, in full (@salsa/api's says it carries none). The pack fails when @salsa/client's
//   workspace manifest names a dependency that BUNDLED has no notice for, so a new bundled
//   dependency can't ship without its licence. @salsa/client's also has every Rust crate linked
//   into dist/salsa_codecs_bg.wasm (`linkedCrates`: `cargo tree`'s, from Cargo.lock, offline),
//   each with the licence text that ships in its own directory (`crateWorks`), and the pack fails
//   when a crate has none it can name. It also has the Rust standard library the module links
//   (`RUST_STD`, `stdWorks`), and Zig's and Unicode's works in dist/ghostty-vt.wasm, each from texts
//   vendored for the toolchain that built it: the pack stops on another rustc, or another
//   ghostty-web, until their notices are named.
//
// Publishing is a maintainer's (`npm publish OUT_DIR/salsa-NAME-VERSION.tgz`): nothing here reaches
// the network. The versions are the workspace manifests'; checks/embed/stability.py holds them
// to what changed since the last release, and @salsa/api's to the API's (`info.version`). But
// @salsa/sdk has the version of the Salsa release it is in, $SALSA_VERSION (`stamped`), whatever its manifest says, as the
// Python SDK's wheel does: npm then sees another release's as another version.

import { spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { reachedDeclarations } from './declarations.mjs';

const web = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/** The packages that are packed, in the order a host installs them, each with the declaration
 * files its `exports` name (under dist/types). */
export const PACKAGES = {
  client: { entries: ['index.d.ts'] },
  elements: { entries: ['index.d.ts', 'lists.d.ts'] },
  api: { entries: ['index.d.ts'] },
  sdk: { entries: ['index.d.ts'] },
};

/**
 * The Rust standard library as rustc `rustc` links it into a module for `target`: its crates, each
 * with its version and licence (std's `library/Cargo.lock` at that tag), and its licence texts
 * vendored under `dir` (web/), a directory for each (`files`, else NAME-VERSION; its README says
 * where each came from). The in-tree crates are one work, the Rust project's (`rlibs`: the crates
 * of the sysroot it is). `unlinked` is what the target's sysroot has that std doesn't link: the
 * test harness and proc_macro, with their dependencies. The pack stops on another rustc, or a
 * sysroot with a crate this doesn't name (`stdWorks`).
 */
export const RUST_STD = {
  rustc: '1.99.1',
  target: 'wasm32-unknown-unknown',
  dir: 'packages/client/third-party/rust-1.99.1',
  crates: [
    {
      name: 'The Rust Standard Library',
      version: '1.99.1',
      licence: '(MIT OR Apache-2.0) AND Unicode-3.0',
      files: 'std',
      rlibs: ['std', 'core', 'alloc', 'panic_abort', 'panic_unwind', 'unwind', 'std_detect', 'rustc_std_workspace_core', 'rustc_std_workspace_alloc'],
    },
    { name: 'compiler_builtins', version: '0.1.160', licence: 'MIT AND Apache-2.0 WITH LLVM-exception AND (MIT OR Apache-2.0)', inTree: 'library/compiler-builtins' },
    { name: 'addr2line', version: '0.27.1', licence: 'Apache-2.0 OR MIT' },
    { name: 'adler2', version: '2.0.1', licence: '0BSD OR MIT OR Apache-2.0' },
    { name: 'cfg-if', version: '1.0.4', licence: 'MIT OR Apache-2.0' },
    { name: 'dlmalloc', version: '0.2.14', licence: 'MIT/Apache-2.0' },
    { name: 'gimli', version: '0.34.0', licence: 'MIT OR Apache-2.0' },
    { name: 'hashbrown', version: '0.17.1', licence: 'MIT OR Apache-2.0' },
    { name: 'libc', version: '0.2.189', licence: 'MIT OR Apache-2.0' },
    { name: 'memchr', version: '2.8.3', licence: 'Unlicense OR MIT' },
    { name: 'miniz_oxide', version: '0.9.1', licence: 'MIT OR Zlib OR Apache-2.0' },
    { name: 'object', version: '0.39.1', licence: 'Apache-2.0 OR MIT' },
    { name: 'rustc-demangle', version: '0.1.28', licence: 'MIT/Apache-2.0' },
  ],
  unlinked: ['test', 'getopts', 'proc_macro', 'rustc_literal_escaper', 'rustc_std_workspace_std', 'sysroot'],
};

/** The work of others that each package's files carry: a dependency (`package`, read from
 * web/node_modules: its version, licence and LICENSE file) or files vendored into the sources
 * (`name`, `version`, `licence`, and `file`, the licence's text, under web/), each with where it
 * is in the package (`where`) and where it comes from (`from`). */
export const BUNDLED = {
  client: [
    {
      package: 'ghostty-web',
      where: "dist/salsa-client.js (the terminal's emulator and renderer) and dist/ghostty-vt.wasm (its WebAssembly, unchanged)",
      from: 'https://github.com/coder/ghostty-web',
    },
    // What ghostty-web 0.4.0 builds its WebAssembly from: its `ghostty` submodule at v0.4.0. On
    // another ghostty-web, the pack stops until this names that one's Ghostty (`of`).
    {
      name: 'Ghostty',
      version: 'at commit 5714ed07a1012573261b7b7e3ed2add9c1504496',
      licence: 'MIT',
      file: 'packages/client/third-party/ghostty-LICENSE',
      of: { package: 'ghostty-web', version: '0.4.0' },
      where: "dist/ghostty-vt.wasm (the terminal's parser and state, built by ghostty-web with its patch)",
      from: 'https://github.com/ghostty-org/ghostty',
    },
    // What ghostty-web 0.4.0's build-wasm.sh links into it besides Ghostty: `zig build lib-vt
    // -Dtarget=wasm32-freestanding` with Zig 0.15.2 (its publish workflow's), which links Zig's
    // standard library and compiler-rt. On wasm its SIMD is off, so none of Ghostty's C/C++
    // packages (simdutf, utfcpp, highway) and no libc are built in. Its Unicode tables are
    // generated from the Unicode Character Database, as uucode (31655fba, Ghostty's
    // build.zig.zon) has it: the data is linked, uucode's code isn't.
    {
      name: 'Zig',
      version: '0.15.2',
      licence: 'MIT',
      file: 'packages/client/third-party/zig-0.15.2-LICENSE',
      of: { package: 'ghostty-web', version: '0.4.0' },
      where: "dist/ghostty-vt.wasm (Zig's standard library and compiler-rt, which Ghostty's build links)",
      from: 'https://ziglang.org',
    },
    {
      name: 'The Unicode Character Database',
      version: '16.0.0',
      licence: 'Unicode-3.0',
      file: 'packages/client/third-party/unicode-16.0.0-LICENSE',
      of: { package: 'ghostty-web', version: '0.4.0' },
      where: "dist/ghostty-vt.wasm (Ghostty's Unicode tables, generated from it)",
      from: 'https://www.unicode.org/ucd/, as uucode at commit 31655fba3c638229989cc524363ef5e3c7b580c1 has it',
    },
    {
      package: 'fzstd',
      where: 'dist/display-worker.js (the decompressor of Zstandard-compressed pictures)',
      from: 'https://github.com/101arrowz/fzstd',
    },
    // Every crate `cargo tree` links into the codecs' module, each a work of its own (`crateWorks`).
    {
      crates: 'salsa-codecs',
      where: "dist/salsa_codecs_bg.wasm (the RDP codecs' WebAssembly)",
    },
    // And the Rust standard library it links, which `cargo tree` doesn't list (`stdWorks`).
    {
      std: RUST_STD,
      where: "dist/salsa_codecs_bg.wasm (the Rust standard library, which the codecs link)",
    },
  ],
  elements: [
    {
      name: 'Lucide',
      version: '1.84.0',
      licence: 'ISC',
      file: 'packages/elements/src/icons/LICENSE',
      where: "dist/salsa-elements.js and dist/salsa-lists.js (the icons' paths)",
      from: 'https://lucide.dev',
    },
  ],
  // Generated from api/openapi.json and written for Salsa: nothing of others'.
  api: [],
  // Written for Salsa; @salsa/api is a dependency of its own, packed beside it.
  sdk: [],
};

/** What a published manifest keeps of the workspace's, in this order. */
const KEPT = ['name', 'version', 'description', 'type'];
const FILES = ['dist', 'README.md', 'LICENSE.md', 'THIRD-PARTY-NOTICES.md'];

/**
 * The published manifest of the package `which`, from its workspace manifest `pkg`; `bundled` is
 * the names of the dependencies its files carry (BUNDLED's), which a host doesn't install. Throws
 * on a dependency that is neither bundled nor one of the packed packages, at exactly its version:
 * a host installs from the tarballs alone.
 */
export function manifest(which, pkg, versions, bundled) {
  const out = {};
  for (const key of KEPT) {
    if (typeof pkg[key] !== 'string') throw new Error(`${which}: package.json has no ${key}`);
    out[key] = pkg[key];
  }
  out.license = 'SEE LICENSE IN LICENSE.md';
  out.exports = {};
  for (const [entry, target] of Object.entries(pkg.publishConfig?.exports ?? pkg.exports ?? {})) {
    if (entry === './internal' || entry.startsWith('./internal/')) continue;
    const files = typeof target === 'string' ? [target] : Object.values(target);
    if (!files.every((file) => typeof file === 'string' && file.startsWith('./dist/'))) {
      throw new Error(`${which}: exports[${JSON.stringify(entry)}] names a file outside dist/, which the tarball doesn't have`);
    }
    out.exports[entry] = target;
  }
  if (out.exports['.'] === undefined) throw new Error(`${which}: package.json has no exports['.']`);
  out.files = FILES;
  const dependencies = {};
  for (const [name, range] of Object.entries(pkg.dependencies ?? {})) {
    if (bundled.includes(name)) continue;
    if (versions[name] === undefined) {
      throw new Error(`${which}: the dependency ${name} is neither bundled (BUNDLED, with its licence) nor one of the packed packages`);
    }
    if (range !== versions[name]) {
      throw new Error(`${which}: depends on ${name} ${range}, not exactly ${versions[name]}, the version that is packed with it`);
    }
    dependencies[name] = range;
  }
  if (Object.keys(dependencies).length > 0) out.dependencies = dependencies;
  return out;
}

/**
 * The licences a crate's licence expression can name, each with what its text says, whitespace
 * aside: a file of the crate's is the licence's text only when it has all of them. In the order
 * one is taken among a choice (`A OR B`): the shortest texts first.
 */
export const LICENCES = {
  MIT: ['Permission is hereby granted, free of charge', 'associated documentation files (the "Software")'],
  Zlib: ["This software is provided 'as-is'", 'must not be misrepresented'],
  'BSD-3-Clause': ['Redistribution and use in source and binary forms', 'Neither the name'],
  'BSD-2-Clause': ['Redistribution and use in source and binary forms'],
  ISC: ['Permission to use, copy, modify, and/or distribute this software for any purpose'],
  Unlicense: ['This is free and unencumbered software released into the public domain'],
  'Unicode-3.0': ['UNICODE LICENSE V3', 'Permission is hereby granted, free of charge'],
  'Apache-2.0': ['Apache License', 'Version 2.0, January 2004', 'TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION'],
  'Apache-2.0 WITH LLVM-exception': ['Apache License', 'Version 2.0, January 2004', 'LLVM Exceptions to the Apache 2.0 License'],
};
/** A file in a crate's directory that may hold a licence's text, or a notice that goes with one. */
const LICENCE_FILE = /^(licen[cs]e|copying|unlicense)/i;
const NOTICE_FILE = /^notice/i;
const squash = (text) => text.replace(/\s+/g, ' ');

/**
 * The texts of the licence `expression` (SPDX's: `A OR B`, the old `A/B`, `(A OR B) AND C`) among
 * `files` (name to text): for each part of an AND, the first of its choices, in LICENCES' order,
 * that a file holds. Returns `{ licence, text }`, the licence taken and its texts, or throws.
 */
export function licenceText(expression, files) {
  const names = Object.keys(files).sort();
  const parts = expression.split(/\s+AND\s+/).map((part) => part.replace(/^\(|\)$/g, '').split(/\s+OR\s+|\//).map((id) => id.trim()));
  const taken = [];
  for (const choices of parts) {
    const known = Object.keys(LICENCES).filter((id) => choices.includes(id));
    let found;
    for (const id of known) {
      const file = names.find((name) => LICENCE_FILE.test(name) && LICENCES[id].every((mark) => squash(files[name]).includes(mark)));
      if (file !== undefined) {
        found = { id, file };
        break;
      }
    }
    if (found === undefined) {
      const ids = choices.join(' OR ');
      const unknown = choices.filter((id) => !known.includes(id));
      throw new Error(
        `no licence text for ${ids} among its files (${names.join(', ') || 'none'})` +
          (unknown.length > 0 ? `; LICENCES doesn't know ${unknown.join(', ')}` : ''),
      );
    }
    taken.push(found);
  }
  const notices = names.filter((name) => NOTICE_FILE.test(name));
  return {
    licence: [...new Set(taken.map(({ id }) => id))].join(' AND '),
    text: [...new Set([...taken.map(({ file }) => file), ...notices])].map((name) => files[name].trim()).join('\n\n'),
  };
}

/**
 * The crates linked into the WebAssembly that the workspace's crate `root` builds, as Cargo.lock
 * has them, offline: `cargo tree`'s for the wasm32 target, by normal dependencies only (build
 * and dev dependencies and proc-macros, which run on the build's machine, aren't in the module),
 * less the workspace's own crates. Each is `{ name, version, licence, source, repository, dir }`
 * (`cargo metadata`'s), in the order of their names.
 */
export function linkedCrates(root) {
  const cargo = (args) => {
    const run = spawnSync('cargo', [...args, '--offline', '--locked'], { cwd: path.join(web, '..'), encoding: 'utf8', maxBuffer: 64 << 20 });
    if (run.status !== 0) throw new Error(`cargo ${args[0]} failed (it is the dev shell's: nix develop):\n${run.stderr}`);
    return run.stdout;
  };
  const tree = cargo(['tree', '-p', root, '--target', 'wasm32-unknown-unknown', '-e', 'normal,no-proc-macro', '--prefix', 'none', '--format', '{p}']);
  const meta = JSON.parse(cargo(['metadata', '--format-version', '1']));
  const own = new Set(meta.workspace_members);
  const byKey = new Map(meta.packages.map((pkg) => [`${pkg.name} ${pkg.version}`, pkg]));
  const crates = new Map();
  for (const line of tree.split('\n')) {
    const m = /^(\S+) v(\S+)/.exec(line);
    if (m === null) continue;
    const pkg = byKey.get(`${m[1]} ${m[2]}`);
    if (pkg === undefined) throw new Error(`cargo tree names ${m[1]} ${m[2]}, which cargo metadata doesn't have`);
    if (own.has(pkg.id) || crates.has(pkg.id)) continue;
    crates.set(pkg.id, {
      name: pkg.name,
      version: pkg.version,
      licence: pkg.license,
      source: pkg.source,
      repository: pkg.repository,
      dir: path.dirname(pkg.manifest_path),
    });
  }
  if (crates.size === 0) throw new Error(`cargo tree links nothing into ${root}: is it the workspace's?`);
  return [...crates.values()].sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version, undefined, { numeric: true }));
}

/**
 * The works the crates `crates` (`linkedCrates`') are, each in `where`, with the licence text
 * that ships in its directory (`licenceText`). Throws, naming each crate, when one has no licence
 * or no text of it: a crate can't be linked into a package without its notice.
 */
export function crateWorks(crates, where) {
  const works = [];
  const missing = [];
  for (const crate of crates) {
    const label = `${crate.name} ${crate.version} (${path.relative(path.join(web, '..'), crate.dir) || crate.dir})`;
    if (typeof crate.licence !== 'string' || crate.licence === '') {
      missing.push(`${label}: its Cargo.toml names no licence`);
      continue;
    }
    const files = {};
    for (const name of existsSync(crate.dir) ? readdirSync(crate.dir) : []) {
      if ((LICENCE_FILE.test(name) || NOTICE_FILE.test(name)) && statSync(path.join(crate.dir, name)).isFile()) {
        files[name] = readFileSync(path.join(crate.dir, name), 'utf8');
      }
    }
    let found;
    try {
      found = licenceText(crate.licence, files);
    } catch (e) {
      missing.push(`${label}: ${e.message}`);
      continue;
    }
    const registry = /^(registry|sparse)\+https:\/\/(github\.com\/rust-lang\/crates\.io-index|index\.crates\.io\/)/.test(crate.source ?? '');
    const at = registry ? `https://crates.io/crates/${crate.name}/${crate.version}` : (crate.repository ?? crate.source ?? 'its authors');
    works.push({
      name: crate.name,
      version: crate.version,
      licence: found.licence === crate.licence ? found.licence : `${crate.licence}, taken as ${found.licence}`,
      where,
      from: crate.from ?? (crate.source === null ? `${at}, as Salsa vendors it, with its changes` : at),
      text: found.text,
    });
  }
  if (missing.length > 0) {
    throw new Error(`a crate linked into ${where} has no licence text to ship:\n  ${missing.join('\n  ')}`);
  }
  return works;
}

/** The dev shell's rustc: its version, and the crates its sysroot has for `target` (their rlibs'
 * names, `libNAME-HASH.rlib`). */
export function rustToolchain(target) {
  const rustc = (args) => {
    const run = spawnSync('rustc', args, { encoding: 'utf8' });
    if (run.status !== 0) throw new Error(`rustc ${args.join(' ')} failed (it is the dev shell's: nix develop):\n${run.stderr ?? run.error}`);
    return run.stdout.trim();
  };
  const version = /^rustc (\S+)/.exec(rustc(['-V']))?.[1];
  const lib = path.join(rustc(['--print', 'sysroot']), 'lib', 'rustlib', target, 'lib');
  if (!existsSync(lib)) throw new Error(`rustc ${version} has no standard library for ${target} (${lib})`);
  const rlibs = readdirSync(lib).flatMap((name) => /^lib(\w+)-[0-9a-f]+\.rlib$/.exec(name)?.[1] ?? []);
  return { version, rlibs: [...new Set(rlibs)].sort() };
}

/**
 * The works the Rust standard library `std` (RUST_STD) is, each in `where`, with its texts from
 * `std.dir` (`crateWorks`). Throws when `toolchain` (`rustToolchain`'s) isn't the rustc `std`
 * names, or its sysroot has a crate `std` doesn't name (or lacks one it names): the notices are of
 * the standard library that is linked, and a new toolchain's has to be named before the pack
 * ships it.
 */
export function stdWorks(std, toolchain, where) {
  const readme = path.join(std.dir, 'README.md');
  if (toolchain.version !== std.rustc) {
    throw new Error(
      `the Rust standard library's notices are rustc ${std.rustc}'s, and the dev shell's rustc is ${toolchain.version}: ` +
        `vendor its standard library's licences and name them in RUST_STD (web/${readme} says how)`,
    );
  }
  const named = new Set([...std.crates.flatMap((crate) => crate.rlibs ?? [crate.name.replaceAll('-', '_')]), ...std.unlinked]);
  const unnamed = toolchain.rlibs.filter((name) => !named.has(name));
  const gone = [...named].filter((name) => !toolchain.rlibs.includes(name));
  if (unnamed.length > 0 || gone.length > 0) {
    throw new Error(
      `rustc ${toolchain.version}'s standard library for ${std.target} isn't the one RUST_STD names:` +
        (unnamed.length > 0 ? ` it has ${unnamed.join(', ')}, which RUST_STD doesn't name;` : '') +
        (gone.length > 0 ? ` it lacks ${gone.join(', ')};` : '') +
        ` name what it links (web/${readme} says how)`,
    );
  }
  const tag = `https://github.com/rust-lang/rust/tree/${std.rustc}`;
  return crateWorks(
    std.crates.map((crate) => ({
      name: crate.name,
      version: crate.version,
      licence: crate.licence,
      source: 'registry+https://github.com/rust-lang/crates.io-index',
      dir: path.join(web, std.dir, crate.files ?? `${crate.name}-${crate.version}`),
      from:
        crate.rlibs !== undefined
          ? `${tag}/library: its crates ${crate.rlibs.join(', ')}`
          : crate.inTree !== undefined
            ? `${tag}/${crate.inTree}`
            : undefined,
    })),
    where,
  );
}

/** One bundled work as BUNDLED has it, read: its name, version, licence and the licence's text
 * (a list of works for an entry of `crates`). */
export function bundledWork(entry) {
  if (entry.crates !== undefined) return crateWorks(linkedCrates(entry.crates), entry.where);
  if (entry.std !== undefined) return stdWorks(entry.std, rustToolchain(entry.std.target), entry.where);
  if (entry.package === undefined) {
    if (entry.of !== undefined) {
      const { version } = JSON.parse(readFileSync(path.join(web, 'node_modules', entry.of.package, 'package.json'), 'utf8'));
      if (version !== entry.of.version) {
        throw new Error(`${entry.name}'s notice is for ${entry.of.package} ${entry.of.version}'s, and web/node_modules has ${version}: name the ${entry.name} it builds in BUNDLED`);
      }
    }
    return { ...entry, text: readFileSync(path.join(web, entry.file), 'utf8') };
  }
  const dir = path.join(web, 'node_modules', entry.package);
  const pkg = JSON.parse(readFileSync(path.join(dir, 'package.json'), 'utf8'));
  const file = readdirSync(dir).find((name) => /^licen[cs]e(\.md|\.txt)?$/i.test(name));
  if (file === undefined) throw new Error(`${entry.package}: no LICENSE file in web/node_modules/${entry.package}`);
  if (typeof pkg.license !== 'string') throw new Error(`${entry.package}: its package.json names no licence`);
  return { ...entry, name: pkg.name, version: pkg.version, licence: pkg.license, text: readFileSync(path.join(dir, file), 'utf8') };
}

/** THIRD-PARTY-NOTICES.md for the package `name`, from its bundled works as `bundledWork` read them. */
export function notices(name, works) {
  if (works.length === 0) return `# Third-party notices\n\n${name}'s files carry no work of others.\n`;
  let text = `# Third-party notices\n\n${name}'s files carry these works of others, each under its own licence, which follows in full.\n`;
  for (const work of works) {
    text += `\n## ${work.name} ${work.version} (${work.licence})\n\nIn ${work.where}. From ${work.from}.\n\n`;
    text += `${work.text.trim().split('\n').map((line) => (line === '' ? '' : `    ${line}`)).join('\n')}\n`;
  }
  return text;
}

/**
 * `text`, a built module that says the version `from` once, saying `to`. Throws when it says it
 * never or more than once, since then which one is the package's isn't known.
 */
export function stamped(text, from, to) {
  const parts = text.split(from);
  if (parts.length !== 2) throw new Error(`the built module says the version ${from} ${parts.length - 1} times, not once`);
  return parts.join(to);
}

/** Lays the package `which` out in `stage`: what its tarball has. */
function stageOne(which, stage, versions) {
  const root = path.join(web, 'packages', which);
  const pkg = JSON.parse(readFileSync(path.join(root, 'package.json'), 'utf8'));
  const dist = path.join(root, 'dist');
  if (!existsSync(path.join(dist, 'types', 'index.d.ts'))) {
    throw new Error(`${path.relative(web, dist)}/ isn't built: npm --prefix web run build`);
  }
  const bundled = BUNDLED[which].filter((entry) => entry.package !== undefined).map((entry) => entry.package);
  const published = manifest(which, pkg, versions, bundled);
  if (which === 'sdk') published.version = process.env.SALSA_VERSION || pkg.version;
  const stray = bundled.filter((name) => pkg.dependencies?.[name] === undefined);
  if (stray.length > 0) throw new Error(`${which}: BUNDLED names ${stray.join(', ')}, which its package.json doesn't depend on`);

  mkdirSync(path.join(stage, 'dist', 'types'), { recursive: true });
  writeFileSync(path.join(stage, 'package.json'), `${JSON.stringify(published, null, 2)}\n`);
  // dist/ but its types, as built; then the declarations the entries reach.
  for (const name of readdirSync(dist)) {
    if (name !== 'types') cpSync(path.join(dist, name), path.join(stage, 'dist', name), { recursive: true });
  }
  for (const [file, text] of reachedDeclarations(path.join(dist, 'types'), PACKAGES[which].entries)) {
    const to = path.join(stage, 'dist', 'types', file);
    mkdirSync(path.dirname(to), { recursive: true });
    writeFileSync(to, text);
  }
  if (which === 'sdk' && published.version !== pkg.version) {
    const module = path.join(stage, 'dist', 'salsa-sdk.js');
    writeFileSync(module, stamped(readFileSync(module, 'utf8'), pkg.version, published.version));
  }
  cpSync(path.join(root, 'README.md'), path.join(stage, 'README.md'));
  cpSync(path.join(web, 'packages', 'LICENSE.md'), path.join(stage, 'LICENSE.md'));
  writeFileSync(path.join(stage, 'THIRD-PARTY-NOTICES.md'), notices(pkg.name, BUNDLED[which].flatMap(bundledWork)));
  return published;
}

function main(outArg, names) {
  const unknown = names.filter((name) => PACKAGES[name] === undefined);
  if (outArg === undefined || unknown.length > 0) {
    console.error(`usage: node web/scripts/pack-packages.mjs OUT_DIR [${Object.keys(PACKAGES).join('|')}...]`);
    process.exit(2);
  }
  const out = path.resolve(outArg);
  mkdirSync(out, { recursive: true });
  const versions = {};
  for (const which of Object.keys(PACKAGES)) {
    const pkg = JSON.parse(readFileSync(path.join(web, 'packages', which, 'package.json'), 'utf8'));
    versions[pkg.name] = pkg.version;
  }
  const stages = mkdtempSync(path.join(out, '.stage-'));
  try {
    for (const which of names.length > 0 ? names : Object.keys(PACKAGES)) {
      const stage = path.join(stages, which);
      const published = stageOne(which, stage, versions);
      // --offline: nothing is fetched. --ignore-scripts: the manifest has none, and none runs.
      const run = spawnSync('npm', ['pack', '--offline', '--ignore-scripts', '--json', '--pack-destination', out], { cwd: stage, encoding: 'utf8' });
      if (run.status !== 0) throw new Error(`npm pack failed for ${published.name}:\n${run.stdout}${run.stderr}`);
      const [packed] = JSON.parse(run.stdout);
      console.log(`${path.join(out, packed.filename)}  ${published.name} ${published.version}, ${packed.files.length} files`);
    }
  } finally {
    rmSync(stages, { recursive: true, force: true });
  }
}

if (process.argv[1] !== undefined && path.resolve(process.argv[1]) === import.meta.filename) {
  // A failure is thrown, not an exit where it is found: `main` removes its staging directory.
  try {
    main(process.argv[2], process.argv.slice(3));
  } catch (e) {
    console.error(`pack-packages: ${e.message}`);
    process.exit(1);
  }
}
