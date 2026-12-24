import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import type { CanvasRenderer } from 'ghostty-web';

import { EMULATOR_INIT, newGhostty, wasmConfig } from './emulator.ts';
import { type StillBuffer, installStillRender } from './still.ts';
import { DEFAULT_THEME } from './theme.ts';

const WASM = new URL(import.meta.resolve('ghostty-web/ghostty-vt.wasm'));

/** A renderer with what `installStillRender` reaches, which counts its draws and, as
 * ghostty-web's does at the end of each, marks the buffer clean. */
function fakeRenderer() {
  const r = {
    draws: [] as (boolean | undefined)[],
    cursorVisible: true,
    canvas: { width: 180, height: 54 },
    selectionManager: { requestRender() {} },
    render(buffer: Screen, forceAll?: boolean, _scrolled?: number, _provider?: unknown, _scrollbarOpacity?: number) {
      r.draws.push(forceAll);
      buffer.drawn();
    },
    setTheme() {},
    resize() {},
    clear() {},
    setHoveredHyperlinkId(_id: number) {},
    setHoveredLinkRange(_range: Record<string, number> | null) {},
  };
  return r;
}

/** The emulator's screen as the renderer is given it: the real cursor, and a dirty state that
 * is the real one's until a render marks it clean (ghostty-web's own call for that has a name
 * Salsa's builds write short, which no source of Salsa's may name). */
interface Screen extends StillBuffer {
  write(data: string): void;
  drawn(): void;
  free(): void;
}

async function terminal(): Promise<Screen> {
  const ghostty = await newGhostty(await WebAssembly.compile(readFileSync(WASM)));
  const term = ghostty.createTerminal(20, 3, wasmConfig(DEFAULT_THEME, 100));
  term.write(EMULATOR_INIT);
  let clean = false;
  return {
    getCursor: () => term.getCursor(),
    update: () => (term.update() !== 0 && !clean ? 1 : 0),
    write: (data) => {
      clean = false;
      term.write(data);
    },
    drawn: () => (clean = true),
    free: () => term.free(),
  };
}

test('a frame with nothing new draws nothing', async () => {
  const term = await terminal();
  const r = fakeRenderer();
  installStillRender(r as unknown as CanvasRenderer);
  const frame = (force?: boolean, scrolled = 0, opacity = 0) => r.render(term, force, scrolled, undefined, opacity);
  const drew = (work: () => void): number => {
    const before = r.draws.length;
    work();
    for (let i = 0; i < 3; i++) frame();
    return r.draws.length - before;
  };

  assert.equal(drew(() => {}), 1, 'the first frame draws, and the frames after it do not');
  assert.equal(drew(() => {}), 0, 'a still terminal');
  assert.equal(drew(() => term.write('x')), 1, 'output');
  assert.equal(drew(() => term.write('\x1b[2;5H')), 1, 'the cursor moved, and no cell changed');
  assert.equal(drew(() => term.write('\x1b[?25l')), 1, 'the cursor hidden');
  assert.equal(drew(() => term.write('\x1b[?25h')), 1, 'the cursor shown');
  assert.equal(drew(() => (r.cursorVisible = false)), 1, "the cursor's blink, off");
  assert.equal(drew(() => (r.cursorVisible = true)), 1, "the cursor's blink, on");
  assert.equal(drew(() => r.selectionManager.requestRender()), 1, "the selection changed: ghostty-web's own call");
  assert.equal(drew(() => r.setHoveredHyperlinkId(7)), 1, 'a link under the pointer');
  assert.equal(drew(() => r.setHoveredHyperlinkId(7)), 0, 'the same link, as the pointer moves over it');
  assert.equal(drew(() => r.setHoveredLinkRange({ startX: 0, startY: 0, endX: 5, endY: 0 })), 1, 'a detected link under the pointer');
  assert.equal(drew(() => r.setHoveredLinkRange({ startX: 0, startY: 0, endX: 5, endY: 0 })), 0, 'the same one');
  assert.equal(drew(() => r.setHoveredLinkRange(null)), 1, 'the pointer left it');
  assert.equal(drew(() => r.setTheme()), 1, 'a new theme');
  assert.equal(drew(() => r.setTheme()), 1, 'and the same again: a setter always draws');
  assert.equal(drew(() => (r.canvas.width = 360)), 1, "the canvas's size");
  assert.equal(drew(() => frame(true)), 1, 'a forced render draws, though nothing changed');
  assert.deepEqual(r.draws.at(-1), true, 'and is passed on as forced');
  assert.equal(drew(() => frame(false, 2)), 2, 'a place in the scrollback, and back');
  assert.equal(drew(() => frame(false, 0, 0.5)), 2, "the scrollbar's fade, and its end");
  term.free();
});

test('a new emulator is drawn, as after a reset', async () => {
  const a = await terminal();
  const b = await terminal();
  const r = fakeRenderer();
  installStillRender(r as unknown as CanvasRenderer);
  r.render(a, false);
  r.render(a, false);
  assert.equal(r.draws.length, 1);
  // Clean, with the cursor where the first one's is: only the buffer differs.
  b.drawn();
  r.render(b, false);
  assert.equal(r.draws.length, 2);
  a.free();
  b.free();
});

test("ghostty-web's own changes ask for a frame, when the terminal is drawn only then", async () => {
  const term = await terminal();
  const r = fakeRenderer();
  let asked = 0;
  installStillRender(r as unknown as CanvasRenderer, () => (asked += 1));
  r.render(term, false);
  const asks = (work: () => void): number => {
    const before = asked;
    work();
    return asked - before;
  };
  // The cursor's blink is the renderer's own timer's: it writes the field.
  assert.equal(asks(() => (r.cursorVisible = false)), 1);
  assert.equal(r.cursorVisible, false);
  assert.equal(asks(() => (r.cursorVisible = false)), 0, 'no flip, no frame');
  assert.equal(asks(() => r.selectionManager.requestRender()), 1);
  assert.equal(asks(() => r.setHoveredHyperlinkId(3)), 1);
  assert.equal(asks(() => r.setHoveredHyperlinkId(3)), 0);
  assert.equal(asks(() => r.setTheme()), 1);
  // And the frame it asked for draws the blink's phase.
  const before = r.draws.length;
  r.render(term, false);
  r.render(term, false);
  assert.equal(r.draws.length, before + 1);
  term.free();
});

test('a cursor held steady is shown at once, and its blink hides it only after the hold', async () => {
  const term = await terminal();
  const r = fakeRenderer();
  let asked = 0;
  const steady = installStillRender(r as unknown as CanvasRenderer, () => (asked += 1));
  const savedNow = performance.now;
  let now = 5000;
  performance.now = () => now;
  try {
    // The renderer's timer, as ghostty-web's is: it writes the opposite of what it reads.
    const blink = (): void => {
      r.cursorVisible = !r.cursorVisible;
    };
    blink();
    assert.equal(r.cursorVisible, false);
    asked = 0;
    steady(600);
    assert.equal(r.cursorVisible, true, 'shown at once');
    assert.equal(asked, 1, 'with a frame asked for');
    now += 530;
    blink();
    assert.equal(r.cursorVisible, true, 'the blink inside the hold hides nothing');
    assert.equal(asked, 1);
    now += 530;
    blink();
    assert.equal(r.cursorVisible, false, 'and the next one, after it, does');
    assert.equal(asked, 2);
    blink();
    assert.equal(r.cursorVisible, true);
    // A hold of a cursor that is shown asks for no frame.
    asked = 0;
    steady(600);
    assert.equal(asked, 0);
  } finally {
    performance.now = savedNow;
  }
  // A terminal drawn from ghostty-web's own loop has no hold: its cursor is the renderer's alone.
  const plain = fakeRenderer();
  installStillRender(plain as unknown as CanvasRenderer)(600);
  plain.cursorVisible = false;
  assert.equal(plain.cursorVisible, false);
  term.free();
});

test('a renderer without what it reaches is refused', () => {
  assert.throws(() => installStillRender({ render() {} } as unknown as CanvasRenderer), /ghostty-web/);
  const r = fakeRenderer() as Partial<ReturnType<typeof fakeRenderer>>;
  delete r.clear;
  assert.throws(() => installStillRender(r as unknown as CanvasRenderer), /clear is gone/);
});
