// The differential fuzz's client side. Reads `salsa-dev fuzz term`'s
// stream on stdin (its format is documented in crates/salsa-dev/src/fuzz.rs), replays each case's
// diffs into ghostty-web's own WASM terminal, set up as the page sets it up (src/emulator.ts),
// and compares what it shows with the gateway's screen at every compared step:
// - each cell's text (a blank equals a space), width, background, flags, link, and foreground
//   where either side shows it (text, or inverse, underline or strikethrough);
// - the cursor's position and visibility, and whether the alternate screen is active;
// - after the last diff, on the primary screen, the newest scrollback lines both sides keep,
//   where a client line `--- N lines skipped ---` stands for N gateway lines.
// An exception from ghostty-web is a crash. Nothing is normalized here.
//
//   node web/tests/fuzz/ghostty-web.ts [--out FILE] [--explain] < stream
//
// The report (JSON, to --out or stdout) counts cases, steps, compared steps and cells, divergent
// cases (by kind, each case once per kind), crashes, subset violations and cases the gateway's
// engine crashed on, with up to 100
// divergent seeds and 20 examples. --explain prints each divergent case's first divergence, with
// both rows' text, to stderr.

import { readFileSync, writeFileSync } from 'node:fs';
import { parseArgs } from 'node:util';

import { CellFlags, type GhosttyCell, type GhosttyTerminal } from 'ghostty-web';

import { EMULATOR_INIT, cellRgb, newGhostty, wasmConfig } from '../../packages/client/src/emulator.ts';
import { cellText as readCellText, lineText, scrollbackLine } from '../../packages/client/src/screen-text.ts';
import { DEFAULT_THEME } from '../../packages/client/src/theme.ts';

const KINDS = ['text', 'width', 'fg', 'bg', 'flags', 'link', 'cursor', 'alt_screen', 'scrollback', 'crash'] as const;
type Kind = (typeof KINDS)[number];

const MAX_SEEDS = 100;
const MAX_EXAMPLES = 20;
const SCROLLBACK = 1000;
/** Flags a cell draws in its foreground. */
const FG_FLAGS = CellFlags.UNDERLINE | CellFlags.STRIKETHROUGH | CellFlags.INVERSE;
const ENABLE_2027 = '\x1b[?2027h';

interface Example {
  seed: number;
  step: number;
  kind: Kind;
  x: number;
  y: number;
  gateway: string;
  client: string;
}

const report = {
  cases: 0,
  long_cases: 0,
  steps: 0,
  compared_steps: 0,
  compared_cells: 0,
  divergent_cases: 0,
  crashes: 0,
  subset_violations: 0,
  /** Cases the gateway's engine crashed on (the generator's `X` record): divergent. */
  gateway_crashes: 0,
  by_kind: Object.fromEntries(KINDS.map((k) => [k, 0])) as Record<Kind, number>,
  divergent_seeds: [] as number[],
  examples: [] as Example[],
};

const { values: args } = parseArgs({
  options: { out: { type: 'string' }, explain: { type: 'boolean', default: false } },
});

/** One expected row: per cell, its first code point (0 when blank, -1 when it has several, then
 * in `multi`), width, colours, flags and link. */
interface Row {
  cp: Int32Array;
  multi: Map<number, string>;
  width: Uint8Array;
  fg: Uint32Array;
  bg: Uint32Array;
  flags: Uint8Array;
  link: Uint8Array;
}

const utf8 = new TextDecoder('utf-8', { fatal: true });

/** A malformed stream: rethrown, never counted as a client crash. */
class StreamError extends Error {}

/** A reader over one case's bytes. */
class Reader {
  pos = 0;
  readonly buf: Buffer;
  constructor(buf: Buffer) {
    this.buf = buf;
  }
  u8(): number {
    return this.buf[this.pos++]!;
  }
  u16(): number {
    const v = this.buf.readUInt16LE(this.pos);
    this.pos += 2;
    return v;
  }
  u32(): number {
    const v = this.buf.readUInt32LE(this.pos);
    this.pos += 4;
    return v;
  }
  u64(): number {
    const v = Number(this.buf.readBigUInt64LE(this.pos));
    this.pos += 8;
    return v;
  }
  bytes(n: number): Buffer {
    const b = this.buf.subarray(this.pos, this.pos + n);
    this.pos += n;
    return b;
  }
}

function readRow(r: Reader, cols: number): Row {
  const row: Row = {
    cp: new Int32Array(cols),
    multi: new Map(),
    width: new Uint8Array(cols),
    fg: new Uint32Array(cols),
    bg: new Uint32Array(cols),
    flags: new Uint8Array(cols),
    link: new Uint8Array(cols),
  };
  let x = 0;
  for (let runs = r.u16(); runs > 0; runs--) {
    const count = r.u16();
    const width = r.u8();
    const fg = r.u32();
    const bg = r.u32();
    const flags = r.u8();
    const link = r.u8();
    for (let i = 0; i < count; i++, x++) {
      row.width[x] = width;
      row.fg[x] = fg;
      row.bg[x] = bg;
      row.flags[x] = flags;
      row.link[x] = link;
      const len = r.u8();
      if (len === 0) continue;
      if (len === 1) {
        row.cp[x] = r.u8();
        continue;
      }
      const text = utf8.decode(r.bytes(len));
      const first = text.codePointAt(0)!;
      if (String.fromCodePoint(first).length === text.length) {
        row.cp[x] = first;
      } else {
        row.cp[x] = -1;
        row.multi.set(x, text);
      }
    }
  }
  if (x !== cols) throw new StreamError(`a row of ${x} cells, not ${cols}`);
  return row;
}

/** An expected cell's text, or '' if it is empty. */
function expectedText(row: Row, x: number): string {
  const cp = row.cp[x]!;
  return cp === -1 ? row.multi.get(x)! : cp === 0 ? '' : String.fromCodePoint(cp);
}

/** A row's text as the gateway reads it: blanks as spaces, spacers as nothing, right-trimmed. */
function rowText(row: Row): string {
  let s = '';
  for (let x = 0; x < row.cp.length; x++) {
    if (row.width[x] !== 0) s += expectedText(row, x) || ' ';
  }
  return s.replace(/ +$/, '');
}

/** A client cell's text, a space read as blank (''). */
function cellText(term: GhosttyTerminal, cell: GhosttyCell, y: number, x: number): string {
  const text = readCellText(cell, () => term.getGraphemeString(y, x));
  return text === ' ' ? '' : text;
}

const hex = (n: number) => n.toString(16).padStart(6, '0');

function describeExpected(row: Row, x: number): string {
  return JSON.stringify({
    text: expectedText(row, x),
    width: row.width[x],
    fg: hex(row.fg[x]!),
    bg: hex(row.bg[x]!),
    flags: row.flags[x],
    link: row.link[x] !== 0,
  });
}

function describeClient(term: GhosttyTerminal, c: GhosttyCell, y: number, x: number): string {
  return JSON.stringify({
    text: cellText(term, c, y, x),
    width: c.width,
    fg: hex(cellRgb(c.fg_r, c.fg_g, c.fg_b)),
    bg: hex(cellRgb(c.bg_r, c.bg_g, c.bg_b)),
    flags: c.flags & 0xff,
    link: c.hyperlink_id !== 0,
  });
}

const GAP = /^--- (\d+) lines? skipped ---$/;

/** One case's run: what diverged, first divergence first. */
class Case {
  readonly kinds = new Set<Kind>();
  /** A diff failed the restricted-subset check, or the gateway's engine crashed. */
  subset = false;
  first: string | null = null;
  step = 0;
  readonly seed: number;

  constructor(seed: number) {
    this.seed = seed;
  }

  diverge(kind: Kind, x: number, y: number, gateway: string, client: string, rows?: [string, string]): void {
    if (!this.kinds.has(kind) && report.examples.length < MAX_EXAMPLES) {
      report.examples.push({ seed: this.seed, step: this.step, kind, x, y, gateway, client });
    }
    this.kinds.add(kind);
    if (this.first === null) {
      this.first =
        `seed ${this.seed} step ${this.step}: ${kind} at (${x}, ${y})\n  gateway ${gateway}\n  client  ${client}` +
        (rows === undefined ? '' : `\n  gateway row: ${JSON.stringify(rows[0])}\n  client row:  ${JSON.stringify(rows[1])}`);
    }
  }
}

function compareScreen(c: Case, term: GhosttyTerminal, rows: Row[], cols: number, cursor: [number, number, boolean], alt: boolean): void {
  term.update();
  const cells = term.getViewport();
  report.compared_steps += 1;
  report.compared_cells += cols * rows.length;
  for (let y = 0; y < rows.length; y++) {
    const row = rows[y]!;
    let rowsText: [string, string] | undefined;
    const both = () => (rowsText ??= [rowText(row), lineText(cells, y * cols, cols, (x) => term.getGraphemeString(y, x))]);
    for (let x = 0; x < cols; x++) {
      const cell = cells[y * cols + x]!;
      const cp = row.cp[x]!;
      const clientMulti = cell.grapheme_len > 0;
      let textSame: boolean;
      let expectedShows: boolean;
      if (cp === -1 || clientMulti) {
        const expected = cp === 32 ? '' : expectedText(row, x);
        textSame = expected === cellText(term, cell, y, x);
        expectedShows = expected !== '';
      } else {
        const a = cp === 32 ? 0 : cp;
        const b = cell.codepoint === 32 ? 0 : cell.codepoint;
        textSame = a === b;
        expectedShows = a !== 0;
      }
      const flags = cell.flags & 0xff;
      const clientShows = clientMulti || (cell.codepoint !== 0 && cell.codepoint !== 32);
      const fgCompared = expectedShows || clientShows || ((row.flags[x]! | flags) & FG_FLAGS) !== 0;
      const fg = cellRgb(cell.fg_r, cell.fg_g, cell.fg_b);
      const bg = cellRgb(cell.bg_r, cell.bg_g, cell.bg_b);
      const kinds: Kind[] = [];
      if (!textSame) kinds.push('text');
      if (row.width[x] !== cell.width) kinds.push('width');
      if (fgCompared && row.fg[x] !== fg) kinds.push('fg');
      if (row.bg[x] !== bg) kinds.push('bg');
      if (row.flags[x] !== flags) kinds.push('flags');
      if ((row.link[x] !== 0) !== (cell.hyperlink_id !== 0)) kinds.push('link');
      for (const kind of kinds) {
        c.diverge(kind, x, y, describeExpected(row, x), describeClient(term, cell, y, x), both());
      }
    }
  }
  const cur = term.getCursor();
  if (cur.x !== cursor[0] || cur.y !== cursor[1] || Boolean(cur.visible) !== cursor[2]) {
    c.diverge(
      'cursor',
      cursor[0],
      cursor[1],
      JSON.stringify({ x: cursor[0], y: cursor[1], visible: cursor[2] }),
      JSON.stringify({ x: cur.x, y: cur.y, visible: Boolean(cur.visible) }),
    );
  }
  if (term.isAlternateScreen() !== alt) c.diverge('alt_screen', 0, 0, String(alt), String(term.isAlternateScreen()));
}

function compareScrollback(c: Case, term: GhosttyTerminal, gateway: string[]): void {
  const length = term.getScrollbackLength();
  let i = 0;
  for (let j = 0; i < gateway.length && j < length; j++) {
    const client = scrollbackLine(term, length - 1 - j) ?? '';
    const gap = GAP.exec(client);
    if (gap !== null) {
      i += Number(gap[1]);
      continue;
    }
    if (client !== gateway[i]) {
      c.diverge('scrollback', 0, i + 1, JSON.stringify(gateway[i]), JSON.stringify(client));
      return;
    }
    i += 1;
  }
}

async function runCase(module: WebAssembly.Module, buf: Buffer): Promise<void> {
  const r = new Reader(buf);
  if (r.u8() !== 0x43) throw new Error('a case must start with C');
  const seed = r.u64();
  const cols = r.u16();
  const rowsN = r.u16();
  const flags = r.u8();
  const c = new Case(seed);
  report.cases += 1;
  if ((flags & 2) !== 0) report.long_cases += 1;
  let term: GhosttyTerminal | null = null;
  const rows: Row[] = [];
  try {
    const ghostty = await newGhostty(module);
    term = ghostty.createTerminal(cols, rowsN, wasmConfig(DEFAULT_THEME, SCROLLBACK));
    term.write((flags & 1) !== 0 ? ENABLE_2027 : EMULATOR_INIT);
    for (;;) {
      const tag = r.u8();
      if (tag === 0x45 /* E */) break;
      if (tag === 0x44 /* D */) {
        const data = r.bytes(r.u32());
        const subsetOk = r.u8() !== 0;
        c.step += 1;
        report.steps += 1;
        if (!subsetOk) {
          report.subset_violations += 1;
          c.subset = true;
          c.first ??= `seed ${seed} step ${c.step}: the diff is outside the restricted subset`;
        }
        term.write(data);
      } else if (tag === 0x53 /* S */) {
        const cursor: [number, number, boolean] = [r.u16(), r.u16(), r.u8() !== 0];
        const alt = r.u8() !== 0;
        for (let y = 0; y < rowsN; y++) {
          if (r.u8() === 1) rows[y] = readRow(r, cols);
          else if (rows[y] === undefined) throw new StreamError('a repeated row before any');
        }
        compareScreen(c, term, rows, cols, cursor, alt);
      } else if (tag === 0x58 /* X */) {
        report.gateway_crashes += 1;
        c.subset = true;
        c.first ??= `seed ${seed}: the gateway's engine crashed`;
      } else if (tag === 0x48 /* H */) {
        const lines: string[] = [];
        for (let n = r.u16(); n > 0; n--) lines.push(utf8.decode(r.bytes(r.u16())));
        compareScrollback(c, term, lines);
      } else {
        throw new StreamError(`an unknown record ${tag} in case ${seed}`);
      }
    }
  } catch (e) {
    if (e instanceof StreamError) throw e;
    report.crashes += 1;
    c.diverge('crash', 0, 0, '', e instanceof Error ? `${e.name}: ${e.message}` : String(e));
  } finally {
    try {
      term?.free();
    } catch {
      // A crashed instance is dropped whole.
    }
  }
  if (c.kinds.size > 0 || c.subset) {
    report.divergent_cases += 1;
    for (const k of c.kinds) report.by_kind[k] += 1;
    if (report.divergent_seeds.length < MAX_SEEDS) report.divergent_seeds.push(seed);
    if (args.explain) process.stderr.write(`${c.first}\n`);
  }
}

/** Yields each case's bytes from stdin. */
async function* cases(): AsyncGenerator<Buffer> {
  let buf: Buffer = Buffer.alloc(0);
  let magic = false;
  for await (const chunk of process.stdin as AsyncIterable<Buffer>) {
    buf = buf.length === 0 ? chunk : Buffer.concat([buf, chunk]);
    if (!magic) {
      if (buf.length < 4) continue;
      if (buf.subarray(0, 4).toString('latin1') !== 'SFZ1') throw new Error('not a salsa-dev fuzz term stream');
      buf = buf.subarray(4);
      magic = true;
    }
    while (buf.length >= 4) {
      const len = buf.readUInt32LE(0);
      if (len === 0) return;
      if (buf.length < 4 + len) break;
      yield buf.subarray(4, 4 + len);
      buf = buf.subarray(4 + len);
    }
  }
  throw new Error('the stream ended before its end marker');
}

const module = await WebAssembly.compile(readFileSync(new URL(import.meta.resolve('ghostty-web/ghostty-vt.wasm'))));
for await (const buf of cases()) await runCase(module, buf);
const json = JSON.stringify(report);
if (args.out !== undefined) writeFileSync(args.out, json);
else process.stdout.write(`${json}\n`);
