import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import type { GhosttyCell } from 'ghostty-web';

import { EMULATOR_INIT, Recolor, SCROLLBACK_LINES, cellRgb, newGhostty, oneScreenCopy, oneViewportRead, scrollbackBytes, wasmConfig, writesNoCell } from './emulator.ts';
import { DEFAULT_THEME } from './theme.ts';

const WASM = new URL(import.meta.resolve('ghostty-web/ghostty-vt.wasm'));

test('wasm config colours are exact, black included', async () => {
  const module = await WebAssembly.compile(readFileSync(WASM));
  const ghostty = await newGhostty(module);
  const term = ghostty.createTerminal(20, 3, wasmConfig(DEFAULT_THEME, 100));
  term.write(EMULATOR_INIT);
  // d: default; 0: SGR 30 on SGR 40 (black on black); r: SGR 31; w: SGR 97; i: 256-colour
  // 100 on 196; t: RGB.
  term.write('d\x1b[30;40m0\x1b[0m\x1b[31mr\x1b[97mw\x1b[38;5;100;48;5;196mi\x1b[38;2;1;2;3;48;2;250;0;7mt\x1b[0m');
  term.update();
  const cells = term.getViewport().slice(0, 6);
  const colours = cells.map((c) => [
    String.fromCodePoint(c.codepoint),
    cellRgb(c.fg_r, c.fg_g, c.fg_b),
    cellRgb(c.bg_r, c.bg_g, c.bg_b),
  ]);
  const [fg, bg] = [DEFAULT_THEME[0]!, DEFAULT_THEME[1]!];
  assert.deepEqual(colours, [
    ['d', fg, bg],
    ['0', 0x000000, 0x000000],
    ['r', DEFAULT_THEME[3 + 1]!, bg],
    ['w', DEFAULT_THEME[3 + 15]!, bg],
    // The xterm 256-colour cube: 100 is (135, 135, 0), 196 is (255, 0, 0).
    ['i', 0x878700, 0xff0000],
    ['t', 0x010203, 0xfa0007],
  ]);
  term.free();
});

test('the scrollback keeps SCROLLBACK_LINES lines at any width', async () => {
  // Ghostty's limit is in bytes: read as lines, 10,000 kept 418 lines at 215 columns. Each
  // terminal has its own instance, as on the page, and takes the lines a thousand at a time.
  const module = await WebAssembly.compile(readFileSync(WASM));
  for (const cols of [40, 80, 215, 400]) {
    const ghostty = await newGhostty(module);
    const term = ghostty.createTerminal(cols, 24, wasmConfig(DEFAULT_THEME, scrollbackBytes(SCROLLBACK_LINES, cols)));
    for (let i = 0; i < SCROLLBACK_LINES + 2_000; i += 1_000) {
      term.write(Array.from({ length: 1_000 }, (_, j) => `${i + j + 1}\r\n`).join(''));
    }
    term.update();
    const kept = term.getScrollbackLength();
    assert.ok(kept >= SCROLLBACK_LINES, `${cols} columns kept ${kept} lines`);
    term.free();
  }
});

test("a new theme maps the emulator's colours, as it made them, to its own", async () => {
  // The emulator keeps the theme it was made with.
  const module = await WebAssembly.compile(readFileSync(WASM));
  const ghostty = await newGhostty(module);
  const term = ghostty.createTerminal(20, 3, wasmConfig(DEFAULT_THEME, 100));
  term.write(EMULATOR_INIT);
  // d: default; r: SGR 31 on 41; i: inverse; b: SGR 30 on 40 (black, the palette's 0); t: RGB.
  term.write('d\x1b[31;41mr\x1b[0m\x1b[7mi\x1b[0m\x1b[30;40mb\x1b[0m\x1b[38;2;1;2;3;48;2;250;0;7mt\x1b[0m');
  term.update();
  const cells = term.getViewport().slice(0, 5);
  const now = DEFAULT_THEME.map((c) => c ^ 0x010101);
  const recolor = new Recolor();
  recolor.set(DEFAULT_THEME, DEFAULT_THEME);
  assert.equal(recolor.active, false);
  assert.equal(recolor.cell(cells[0]!), cells[0], 'the same theme maps nothing');
  recolor.set(DEFAULT_THEME, now);
  assert.equal(recolor.active, true);
  const colours = cells.map((c) => {
    const m = recolor.cell(c);
    return [String.fromCodePoint(m.codepoint), cellRgb(m.fg_r, m.fg_g, m.fg_b), cellRgb(m.bg_r, m.bg_g, m.bg_b), m.flags === c.flags];
  });
  assert.deepEqual(colours, [
    ['d', now[0], now[1], true],
    ['r', now[3 + 1], now[3 + 1], true],
    // Inverse is the renderer's to apply: the cell's own colours are mapped.
    ['i', now[0], now[1], true],
    ['b', now[3], now[3], true],
    ['t', 0x010203, 0xfa0007, true],
  ]);
  // The emulator's own cells are left as they are.
  assert.equal(cellRgb(cells[1]!.fg_r, cells[1]!.fg_g, cells[1]!.fg_b), DEFAULT_THEME[3 + 1]);
  term.free();
});

test('a theme with one colour in two places maps a foreground as the default, a background as the default', () => {
  const built = [...DEFAULT_THEME];
  // The background and black are one colour; so are the foreground and white.
  built[1] = built[3]!;
  built[0] = built[3 + 7]!;
  const now = built.map((_, i) => 0x100000 + i);
  const recolor = new Recolor();
  recolor.set(built, now);
  const cell = (fg: number, bg: number) =>
    ({ codepoint: 0x41, fg_r: fg >> 16, fg_g: (fg >> 8) & 0xff, fg_b: fg & 0xff, bg_r: bg >> 16, bg_g: (bg >> 8) & 0xff, bg_b: bg & 0xff, flags: 0, width: 1, hyperlink_id: 0, grapheme_len: 0 }) as const;
  const m = recolor.cell(cell(built[0]!, built[1]!));
  assert.deepEqual([cellRgb(m.fg_r, m.fg_g, m.fg_b), cellRgb(m.bg_r, m.bg_g, m.bg_b)], [now[0], now[1]]);
  // Red, in neither place, is red.
  const r = recolor.cell(cell(built[3 + 1]!, built[3 + 1]!));
  assert.deepEqual([cellRgb(r.fg_r, r.fg_g, r.fg_b), cellRgb(r.bg_r, r.bg_g, r.bg_b)], [now[3 + 1], now[3 + 1]]);
});

test('a diff that only places the cursor writes no cell; any other does', () => {
  const bytes = (s: string) => new TextEncoder().encode(s);
  // The gateway's diff of a new theme's colours (salsa-term's colors.rs pins its shape).
  assert.equal(writesNoCell(bytes('\x1b[3;12H\x1b[?25h\x1b[1 q')), true);
  assert.equal(writesNoCell(bytes('\x1b[24;80H\x1b[?25l\x1b[2 q')), true);
  // The cursor's visibility and shape go only when they change, and the first column is left out.
  assert.equal(writesNoCell(bytes('\x1b[3;6H')), true, 'the place alone (colors.rs)');
  assert.equal(writesNoCell(bytes('\x1b[5H')), true, 'the first column');
  assert.equal(writesNoCell(bytes('\x1b[H')), true, 'the top left');
  assert.equal(writesNoCell(bytes('\x1b[5;3H\x1b[?25l\x1b[5 q')), true, 'both changed');
  assert.equal(writesNoCell(bytes('\x1b[5;3H\x1b[?25h')), true, 'the visibility changed');
  assert.equal(writesNoCell(bytes('\x1b[5;3H\x1b[3 q')), true, 'the shape changed');
  assert.equal(writesNoCell(bytes('\x1b[r\x1b[5H\n\x1b[5Hb1\x1b[5;3H')), false, 'a scrolled line (scroll.rs)');
  assert.equal(writesNoCell(bytes('\x1b[5Hx')), false, 'a cell after the place');
  assert.equal(writesNoCell(bytes('\x1b[1;1Hx\x1b[1;2H\x1b[?25h\x1b[1 q')), false, 'a cell');
  assert.equal(writesNoCell(bytes('\x1b[r\x1b[24;1H\n\x1b[1;1H\x1b[?25h\x1b[1 q')), false, 'a scroll');
  assert.equal(writesNoCell(bytes('\x1b[2K\x1b[1;1H\x1b[?25h\x1b[1 q')), false, 'a cleared line');
  assert.equal(writesNoCell(bytes('\x1b]2;title\x1b\\\x1b[1;1H\x1b[?25h\x1b[1 q')), false, 'a title');
  assert.equal(writesNoCell(new Uint8Array()), true);
});

test('the screen is copied once between two changes of it', () => {
  let reads = 0;
  let updates = 0;
  const log: string[] = [];
  const wasm = {
    update(): number {
      updates += 1;
      return 0;
    },
    getViewport(): GhosttyCell[] {
      reads += 1;
      return [{ codepoint: 64 + reads } as GhosttyCell];
    },
    write(data: string | Uint8Array): void {
      log.push(`write ${String(data)}`);
    },
    resize(cols: number, rows: number): void {
      log.push(`resize ${cols}x${rows}`);
    },
  };
  oneScreenCopy(wasm);
  // Every read of an unchanged screen is the first one's copy, made after an update.
  assert.deepEqual([wasm.getViewport()[0]!.codepoint, wasm.getViewport()[0]!.codepoint, wasm.getViewport()[0]!.codepoint], [65, 65, 65]);
  assert.deepEqual([reads, updates], [1, 1]);
  // A write is a change, and still writes; the next read copies anew, however many writes came.
  wasm.write('a');
  wasm.write('b');
  assert.deepEqual([wasm.getViewport()[0]!.codepoint, wasm.getViewport()[0]!.codepoint], [66, 66]);
  // So is a resize.
  wasm.resize(100, 30);
  assert.equal(wasm.getViewport()[0]!.codepoint, 67);
  assert.deepEqual([reads, updates], [3, 3]);
  assert.deepEqual(log, ['write a', 'write b', 'resize 100x30']);
  // A change with no read after it costs no copy.
  wasm.write('c');
  wasm.write('d');
  assert.equal(reads, 3);
  // An emulator without one of the methods that change a screen is not ghostty-web's.
  assert.throws(() => oneScreenCopy({ ...wasm, resize: undefined } as unknown as typeof wasm), /resize is gone/);
});

test('a real emulator read through one copy shows each write', async () => {
  const ghostty = await newGhostty(await WebAssembly.compile(readFileSync(WASM)));
  const wasm = ghostty.createTerminal(10, 2, wasmConfig(DEFAULT_THEME, 100));
  oneScreenCopy(wasm);
  const row = (): string => wasm.getViewport().slice(0, 10).map((c) => (c.codepoint === 0 ? ' ' : String.fromCodePoint(c.codepoint))).join('').trimEnd();
  assert.equal(row(), '');
  wasm.write('ab');
  assert.equal(row(), 'ab');
  assert.equal(wasm.getViewport(), wasm.getViewport(), 'the same copy');
  wasm.write('c');
  assert.equal(row(), 'abc');
  wasm.resize(12, 3);
  wasm.write('d');
  assert.equal(wasm.getViewport().length >= 36, true);
  assert.equal(wasm.getViewport().slice(0, 12).map((c) => (c.codepoint === 0 ? ' ' : String.fromCodePoint(c.codepoint))).join('').trimEnd(), 'abcd');
  wasm.free();
});

test("a frame's work reads the screen once, however often it asks; outside it every call reads", () => {
  let reads = 0;
  const wasm = {
    getViewport(): GhosttyCell[] {
      reads += 1;
      return [{ codepoint: 64 + reads } as GhosttyCell];
    },
  };
  const frame = oneViewportRead(wasm);
  // Outside a frame's work, as before: each call reads.
  assert.equal(wasm.getViewport()[0]!.codepoint, 65);
  assert.equal(wasm.getViewport()[0]!.codepoint, 66);
  // Within it: the first call's read, for every call, and for work within the work.
  const seen = frame(() => [wasm.getViewport()[0]!.codepoint, wasm.getViewport()[0]!.codepoint, frame(() => wasm.getViewport()[0]!.codepoint)]);
  assert.deepEqual(seen, [67, 67, 67]);
  assert.equal(reads, 3);
  // The next frame reads anew, and one whose work throws holds nothing after it.
  assert.equal(frame(() => wasm.getViewport()[0]!.codepoint), 68);
  assert.throws(() => frame(() => { wasm.getViewport(); throw new Error('drawing failed'); }));
  assert.equal(wasm.getViewport()[0]!.codepoint, 70);
  assert.equal(wasm.getViewport()[0]!.codepoint, 71);
  // A frame that reads nothing costs no read.
  frame(() => {});
  assert.equal(reads, 7);
});
