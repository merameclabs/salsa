// A recording's trajectory beside its video: its lines
// as entries, the one the video has reached, and where an act's pointer went over the video.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { MARK_MS, fittedBox, marksAt, parseTrajectory, pointerMarks, reachedEntry, type TrajectoryEntry } from './trajectory.ts';

const A = 'a'.repeat(64);
const B = 'b'.repeat(64);

const lines = [
  { trajectory: { recording: 's-1', kind: 'desktop' } },
  {
    call: {
      call: 1,
      t_ms: 1000,
      tool: 'observe',
      arguments: { handle: 'h' },
      status: 200,
      outcome: 'complete',
      error: null,
      result: { frame: 3, screen: { width: 2048, height: 1536 }, image: { width: 1024, height: 768 }, region: null },
      images: [A, 'not a sha'],
    },
  },
  { approval: { t_ms: 2000, approval: 'ap-1', status: 'pending', call: 2, via: null, action: 'act', command: null, screen: { image: { sha256: B } } } },
  {
    call: {
      call: 2,
      t_ms: 3000,
      tool: 'act',
      arguments: { handle: 'h', actions: [{ type: 'click', x: 512, y: 384 }, { type: 'type', text: 'hi' }, { type: 'click' }] },
      status: 200,
      outcome: 'error',
      error: { code: 'stale', message: 'the screen changed' },
      result: null,
      images: [],
    },
  },
  {
    call: {
      call: 3,
      t_ms: 4000,
      tool: 'act',
      arguments: { handle: 'h', actions: [{ type: 'click', x: 512, y: 384 }, { type: 'type', text: 'hi' }, { type: 'click' }] },
      status: 200,
      outcome: 'complete',
      error: null,
      result: null,
      images: [],
    },
  },
  { end: { calls: 2, approvals: 1, images: 2, partial_images: 0, state: 'complete' } },
];
const text = lines.map((l) => JSON.stringify(l)).join('\n') + '\n';

test("a trajectory's lines are its calls and approvals, in order; what isn't one is skipped", () => {
  const t = parseTrajectory(`${text}not json\n{"call": {"t_ms": 5}}\n{"approval": {"approval": "x"}}\n\n`);
  assert.equal(t.state, 'complete');
  assert.deepEqual(
    t.entries.map((e) => [e.kind, e.tMs]),
    [
      ['call', 1000],
      ['approval', 2000],
      ['call', 3000],
      ['call', 4000],
    ],
  );
  const [observe, approval, act] = t.entries as [TrajectoryEntry, TrajectoryEntry, TrajectoryEntry, TrajectoryEntry];
  assert.ok(observe.kind === 'call' && approval.kind === 'approval' && act.kind === 'call');
  assert.equal(observe.tool, 'observe');
  assert.deepEqual(observe.images, [A]);
  assert.deepEqual(observe.arguments, { handle: 'h' });
  assert.equal(approval.screen, B);
  assert.equal(approval.call, 2);
  assert.equal(act.outcome, 'error');
  assert.deepEqual(act.error, { code: 'stale', message: 'the screen changed' });
  assert.deepEqual(parseTrajectory(''), { entries: [], state: null });
});

test('the entry the video has reached is the newest at or before its position', () => {
  const { entries } = parseTrajectory(text);
  assert.equal(reachedEntry(entries, 0), -1);
  assert.equal(reachedEntry(entries, 1000), 0);
  assert.equal(reachedEntry(entries, 2999), 1);
  assert.equal(reachedEntry(entries, 3500), 2);
  assert.equal(reachedEntry(entries, 60_000), 3);
});

test('of entries of one moment, the one sought is reached: an act and the approval it used', () => {
  // The act that ran on a confirmed approval, and the approval's use, in the same millisecond.
  const used = { approval: { t_ms: 4000, approval: 'ap-1', status: 'used', call: 3, via: null, action: 'act', command: null, screen: null } };
  const { entries } = parseTrajectory(`${text}${JSON.stringify(used)}\n`);
  assert.equal(entries.length, 5);
  assert.equal(reachedEntry(entries, 4000), 4);
  assert.equal(reachedEntry(entries, 4000, 3), 3);
  assert.equal(reachedEntry(entries, 4000, 4), 4);
  // One sought at another moment doesn't hold the mark once the video is past it, or before it.
  assert.equal(reachedEntry(entries, 4000, 1), 4);
  assert.equal(reachedEntry(entries, 2500, 3), 1);
  assert.equal(reachedEntry(entries, 0, 0), -1);
});

test("an act's points are fractions of the screen, mapped from its space, and shown for a while", () => {
  const { entries } = parseTrajectory(text);
  // The image space: the observation before it was 1024 × 768. The click with no point is where
  // the last one left the pointer. The act that failed (held, refused) moved nothing.
  const marks = pointerMarks(entries);
  assert.deepEqual(marks, [
    { tMs: 4000, call: 3, x: 0.5, y: 0.5, press: true },
    { tMs: 4000, call: 3, x: 0.5, y: 0.5, press: true },
  ]);
  assert.equal(marksAt(marks, 3999).length, 0);
  assert.equal(marksAt(marks, 4000).length, 2);
  assert.equal(marksAt(marks, 4000 + MARK_MS).length, 0);

  const call = (tMs: number, args: unknown, result: unknown = null): TrajectoryEntry => ({
    kind: 'call',
    tMs,
    call: tMs,
    tool: 'act',
    outcome: 'complete',
    status: 200,
    arguments: args,
    result,
    error: null,
    images: [],
  });
  // No observation yet: an image-space point can't be placed; norm1000 and screen (the video's
  // size) can. A drag's ends are presses, its middle moves; a move and a scroll are moves.
  const placed = pointerMarks(
    [
      call(1, { actions: [{ type: 'click', x: 10, y: 10 }] }),
      call(2, { space: 'norm1000', actions: [{ type: 'move', x: 250, y: 750 }] }),
      call(3, { space: 'screen', actions: [{ type: 'drag', path: [{ x: 0, y: 0 }, { x: 400, y: 300 }, { x: 800, y: 600 }] }] }),
      // An act's observation of a region isn't a frame; its whole-screen one is.
      call(4, { actions: [{ type: 'scroll', x: 1, y: 1, dy: 3 }] }, { observation: { image: { width: 10, height: 10 }, region: { x: 0, y: 0, width: 10, height: 10 } } }),
      call(5, { actions: [{ type: 'down', x: 50, y: 25 }] }, { observation: { image: { width: 100, height: 50 }, region: null } }),
      call(6, { actions: [{ type: 'up', x: 100, y: 50 }] }),
    ],
    [800, 600],
  );
  assert.deepEqual(
    placed.map((m) => [m.tMs, m.x, m.y, m.press]),
    [
      [2, 0.25, 0.75, false],
      [3, 0, 0, true],
      [3, 0.5, 0.5, false],
      [3, 1, 1, true],
      [6, 1, 1, true],
    ],
  );
});

test("the video's picture is fitted in its element, centred", () => {
  assert.deepEqual(fittedBox([1000, 500], [1024, 768]), { left: (1000 - (1024 * 500) / 768) / 2, top: 0, width: (1024 * 500) / 768, height: 500 });
  assert.deepEqual(fittedBox([400, 400], [800, 400]), { left: 0, top: 100, width: 400, height: 200 });
  assert.deepEqual(fittedBox([400, 400], [0, 0]), { left: 0, top: 0, width: 400, height: 400 });
});
