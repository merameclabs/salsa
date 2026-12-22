// packages.sh's look at @salsa/client's notices of its WebAssembly: every crate `cargo tree` links
// into dist/salsa_codecs_bg.wasm has its notice, at its version, with a licence's text, and none is
// named that isn't linked; subtle, a crate picked from the tree, has its own BSD text; Ghostty
// (dist/ghostty-vt.wasm) has its authors' MIT licence, at a commit. And the Rust standard library
// the module links, which cargo tree doesn't list: the Rust project's notice, at the toolchain's
// version, and each crate the toolchain's sysroot has for wasm32-unknown-unknown, less the test
// harness's and proc_macro's, has one, at the version its rlib was built from where the rlib names
// it; dlmalloc, the allocator, has its author's text. Zig (its standard library and compiler-rt)
// and the Unicode data of Ghostty's tables have theirs.
//
//   node notices.mjs TREE NOTICES REPO SYSROOT_LIB RUSTC_VERSION
//
// TREE is `cargo tree -p salsa-codecs --target wasm32-unknown-unknown -e normal --prefix depth
// --format '{p}'`. The linked set is read from it here, not as the pack reads it (`-e
// no-proc-macro`): each proc-macro's subtree is left out (it runs on the build's machine), and so
// are the workspace's own crates (REPO/crates/). SYSROOT_LIB is the toolchain's
// lib/rustlib/wasm32-unknown-unknown/lib, and RUSTC_VERSION its `rustc -V` version.
//
// A crate both link (memchr) has a notice for each: a section is found by its head and its `In …`
// line, the codecs' (CODECS) or the standard library's (STD).

import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';

const [tree, file, repo, sysrootLib, rustc] = process.argv.slice(2);
const linked = new Set();
let skipBelow = Infinity;
for (const line of readFileSync(tree, 'utf8').split('\n')) {
  const m = /^(\d+)(\S+) v(\S+)(?: \(([^)]*)\))?/.exec(line);
  if (m === null) continue;
  const depth = Number(m[1]);
  if (depth > skipBelow) continue;
  skipBelow = Infinity;
  if (line.includes('(proc-macro)')) {
    skipBelow = depth;
    continue;
  }
  if (m[4] !== undefined && m[4].startsWith(`${repo}/crates/`)) continue;
  linked.add(`${m[2]} ${m[3]}`);
}

const text = readFileSync(file, 'utf8');
const sections = []; // { key: 'NAME VERSION', text }
for (const part of text.split(/\n(?=## )/).slice(1)) {
  const head = /^## (\S+) (\S+) /.exec(part);
  if (head !== null) sections.push({ key: `${head[1]} ${head[2]}`, text: part });
}
const CODECS = "In dist/salsa_codecs_bg.wasm (the RDP codecs' WebAssembly)";
const STD = 'In dist/salsa_codecs_bg.wasm (the Rust standard library, which the codecs link)';
const find = (key, where) => sections.find((s) => s.key === key && s.text.includes(where))?.text;
const squashed = (section) => section.replace(/\s+/g, ' ');
const licences = ['Permission is hereby granted', 'Apache License', 'Redistribution and use in source and binary forms', "This software is provided 'as-is'"];

const wrong = [];
if (![...linked].some((key) => key.startsWith('wasm-bindgen '))) wrong.push(`the tree's ${linked.size} linked crates don't have wasm-bindgen: is it salsa-codecs'?`);
for (const key of linked) {
  const section = find(key, CODECS);
  if (section === undefined) wrong.push(`${key} is linked and has no notice in dist/salsa_codecs_bg.wasm`);
  else if (!licences.some((mark) => squashed(section).includes(mark))) wrong.push(`${key}'s notice carries no licence's text`);
}
const subtle = [...linked].find((key) => key.startsWith('subtle '));
if (subtle === undefined) wrong.push('subtle, the crate picked, is no longer linked: pick another');
else if (!/^## subtle \S+ \(BSD-3-Clause\)[^]*Isis Agora Lovecruft[^]*Redistribution and use in source and binary forms/.test(find(subtle, CODECS) ?? '')) {
  wrong.push(`${subtle}'s notice lacks its BSD-3-Clause text`);
}

// The standard library: the sysroot's crates for the target, less what std doesn't link.
const unlinked = new Set(['test', 'getopts', 'proc_macro', 'rustc_literal_escaper', 'rustc_std_workspace_std', 'sysroot']);
const std = new Map(); // crate (its rlib's name) -> the version its rlib was built from, where it names one
for (const name of readdirSync(sysrootLib)) {
  const m = /^lib(\w+)-[0-9a-f]+\.rlib$/.exec(name);
  if (m === null || unlinked.has(m[1])) continue;
  const built = readFileSync(path.join(sysrootLib, name), 'latin1').matchAll(/\/rust\/deps\/([\w-]+?)-(\d+\.\d+\.\d+)/g);
  const versions = new Set([...built].filter((v) => v[1].replaceAll('-', '_') === m[1]).map((v) => v[2]));
  std.set(m[1], versions.size === 1 ? [...versions][0] : null);
}
if (!std.has('std') || !std.has('dlmalloc')) wrong.push(`${sysrootLib} has no std or no dlmalloc: is it wasm32-unknown-unknown's?`);
const project = sections.find((s) => s.key === 'The Rust')?.text ?? '';
const projectHead = /^## The Rust Standard Library (\S+) \([^\n]*\)\n\nIn dist\/salsa_codecs_bg\.wasm[^\n]*: its crates ([\w, ]+)\./.exec(project);
const inTree = new Set(projectHead?.[2].split(', ') ?? []);
if (projectHead === null) wrong.push("the Rust standard library has no notice of the Rust project's naming its crates");
else {
  if (projectHead[1] !== rustc) wrong.push(`the Rust standard library's notice is rustc ${projectHead[1]}'s, and the toolchain is rustc ${rustc}`);
  for (const mark of ['Copyright (c) The Rust Project Contributors', 'Permission is hereby granted', 'UNICODE LICENSE V3']) {
    if (!squashed(project).includes(mark)) wrong.push(`the Rust standard library's notice lacks: ${mark}`);
  }
}
const stdKeys = new Set();
for (const [crate, version] of std) {
  if (inTree.has(crate)) continue;
  const named = sections.filter((s) => s.key.split(' ')[0].replaceAll('-', '_') === crate && s.text.includes(STD));
  if (named.length !== 1) {
    wrong.push(`${crate}, which the standard library links, has ${named.length} notices in it, not 1`);
    continue;
  }
  const [{ key, text: section }] = named;
  stdKeys.add(key);
  if (version !== null && key.split(' ')[1] !== version) wrong.push(`${key}'s notice isn't at ${version}, the version rustc ${rustc}'s rlib was built from`);
  if (!licences.some((mark) => squashed(section).includes(mark))) wrong.push(`${key}'s notice carries no licence's text`);
}
const dlmalloc = [...stdKeys].find((key) => key.startsWith('dlmalloc '));
if (dlmalloc !== undefined && !/Copyright \(c\) 2014 Alex Crichton[^]*Permission is hereby granted/.test(find(dlmalloc, STD))) {
  wrong.push(`${dlmalloc}'s notice lacks its author's MIT text`);
}

// Nothing is named in the codecs' module that isn't linked into it.
for (const { key, text: section } of sections) {
  if (section.includes(CODECS) && !linked.has(key)) wrong.push(`${key} has a notice in the codecs' crates and isn't linked`);
  if (section.includes(STD) && key !== 'The Rust' && !stdKeys.has(key)) wrong.push(`${key} has a notice in the standard library and isn't one of its crates`);
  if (section.includes('In dist/salsa_codecs_bg.wasm') && !section.includes(CODECS) && !section.includes(STD)) wrong.push(`${key}'s notice is in dist/salsa_codecs_bg.wasm as neither the codecs' crates nor the standard library`);
}

// dist/ghostty-vt.wasm: Ghostty, and what its Zig build links.
const ghosttyVt = [
  ['Ghostty', /^## Ghostty at commit [0-9a-f]{40} \(MIT\)\n\nIn dist\/ghostty-vt\.wasm[^]*Copyright \(c\) 2024 Mitchell Hashimoto, Ghostty contributors[^]*Permission is hereby granted/],
  ['Zig', /^## Zig \S+ \(MIT\)\n\nIn dist\/ghostty-vt\.wasm[^]*Copyright \(c\) Zig contributors[^]*Permission is hereby granted/],
  ['The Unicode Character Database', /^## The Unicode Character Database \S+ \(Unicode-3\.0\)\n\nIn dist\/ghostty-vt\.wasm[^]*UNICODE LICENSE V3[^]*Unicode, Inc\./],
];
for (const [name, want] of ghosttyVt) {
  if (!sections.some((s) => want.test(s.text))) wrong.push(`${name}'s notice lacks dist/ghostty-vt.wasm or its licence's text`);
}
for (const line of wrong) console.error(`FAIL: @salsa/client's THIRD-PARTY-NOTICES.md: ${line}`);
process.exit(wrong.length > 0 ? 1 : 0);
