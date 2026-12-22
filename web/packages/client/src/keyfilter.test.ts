import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { KeyLike } from './compose.ts';
import { ALTGR_HOLD_MS, ALTGR_PAIR_MS, type FilterKey, KeyFilter, windowsPlatform } from './keyfilter.ts';
import { KeyTracker } from './keysym.ts';
import { ScancodeTracker } from './scancode.ts';

/** A key event at `t` ms; `mods` holds the modifiers' letters: c, a, s, m. */
function ev(key: string, code: string, t: number, mods = ''): FilterKey {
  return {
    key,
    code,
    isComposing: false,
    ctrlKey: mods.includes('c'),
    altKey: mods.includes('a'),
    shiftKey: mods.includes('s'),
    metaKey: mods.includes('m'),
    timeStamp: t,
  };
}

const hex = (n: number) => n.toString(16);

/** A filter wired to both modes' trackers, as the desktop wires it to the composer, with fake
 * timers: what it sent, `press 0xffe3 / 1d` (keysym / scancode). */
function rig(platform: { windows?: boolean; apple?: boolean; cmdCtrl?: boolean } = {}) {
  const sent: string[] = [];
  const keys = new KeyTracker();
  const scans = new ScancodeTracker();
  const timers = new Map<number, () => void>();
  let next = 0;
  let cmdCtrl = platform.cmdCtrl ?? false;
  const send = (e: KeyLike, down: boolean) => {
    const keysym = down ? keys.down(e) : keys.up(e);
    const scancode = down ? scans.down(e) : scans.up(e);
    if (keysym === null && scancode === null) return false;
    sent.push(`${down ? 'press' : 'release'} ${keysym === null ? '-' : hex(keysym)} / ${scancode === null ? '-' : hex(scancode)}`);
    return true;
  };
  const filter = new KeyFilter(
    { keydown: (e) => send(e, true), keyup: (e) => send(e, false) },
    {
      setTimeout: (fn, ms) => {
        assert.equal(ms, ALTGR_HOLD_MS);
        timers.set(++next, fn);
        return next;
      },
      clearTimeout: (h) => void timers.delete(h as number),
    },
    { windows: platform.windows ?? false, apple: platform.apple ?? false, cmdCtrl: () => cmdCtrl },
  );
  return {
    filter,
    sent,
    /** Runs the timers that are due, as 100 ms passing does. */
    elapse() {
      const due = [...timers.values()];
      timers.clear();
      for (const fn of due) fn();
    },
    pending: () => timers.size,
    setCmdCtrl(on: boolean) {
      cmdCtrl = on;
    },
  };
}

test('on Windows, Control then AltRight within 50 ms is AltGr, and the Control is never sent', () => {
  assert.ok(windowsPlatform('Win32'));
  assert.ok(!windowsPlatform('MacIntel') && !windowsPlatform('Linux x86_64'));
  const r = rig({ windows: true });
  // AltGr+Q on a German keyboard: ControlLeft, AltRight (key AltGraph), then `@` on KeyQ with
  // Control and Alt set.
  assert.equal(r.filter.keydown(ev('Control', 'ControlLeft', 1000, 'c')), true, 'kept back, default prevented');
  assert.equal(r.sent.length, 0, 'nothing sent yet');
  r.filter.keydown(ev('AltGraph', 'AltRight', 1000 + ALTGR_PAIR_MS, 'ca'));
  r.filter.keydown(ev('@', 'KeyQ', 1100, 'ca'));
  // Repeats of both while AltGr is held.
  assert.equal(r.filter.keydown(ev('Control', 'ControlLeft', 1500, 'ca')), true);
  r.filter.keydown(ev('AltGraph', 'AltRight', 1500, 'ca'));
  r.filter.keyup(ev('@', 'KeyQ', 1600, 'ca'));
  assert.equal(r.filter.keyup(ev('Control', 'ControlLeft', 1700, 'a')), true);
  r.filter.keyup(ev('AltGraph', 'AltRight', 1700));
  r.elapse();
  assert.ok(!r.sent.some((s) => s.includes('ffe3')), 'no Control_L');
  assert.deepEqual(r.sent, [
    'press fe03 / e038',
    'press 40 / 10',
    'press fe03 / e038',
    'release 40 / 10',
    'release fe03 / e038',
  ]);
  // An AltRight whose `key` says Alt goes as AltGraph too.
  const s = rig({ windows: true });
  s.filter.keydown(ev('Control', 'ControlLeft', 0, 'c'));
  s.filter.keydown(ev('Alt', 'AltRight', 0, 'ca'));
  s.filter.keyup(ev('Alt', 'AltRight', 10, 'c'));
  s.filter.keyup(ev('Control', 'ControlLeft', 10));
  assert.deepEqual(s.sent, ['press fe03 / e038', 'release fe03 / e038']);
  // After it, a Control alone is kept back again, and goes.
  s.filter.keydown(ev('Control', 'ControlLeft', 500, 'c'));
  s.elapse();
  assert.deepEqual(s.sent.slice(2), ['press ffe3 / 1d']);
});

test('on Windows, a Control with nothing after it goes after 100 ms, or before the next key', () => {
  // Nothing after it: it goes when the timer fires.
  const r = rig({ windows: true });
  r.filter.keydown(ev('Control', 'ControlLeft', 0, 'c'));
  assert.deepEqual(r.sent, []);
  assert.equal(r.pending(), 1);
  r.elapse();
  assert.deepEqual(r.sent, ['press ffe3 / 1d']);
  // Its repeats then go at once: a Control held isn't kept back again.
  r.filter.keydown(ev('Control', 'ControlLeft', 500, 'c'));
  assert.equal(r.pending(), 0);
  r.filter.keyup(ev('Control', 'ControlLeft', 600));
  assert.deepEqual(r.sent, ['press ffe3 / 1d', 'press ffe3 / 1d', 'release ffe3 / 1d']);

  // Ctrl+C: the Control goes before the C, once; the timer is cancelled.
  const c = rig({ windows: true });
  c.filter.keydown(ev('Control', 'ControlLeft', 0, 'c'));
  c.filter.keydown(ev('c', 'KeyC', 30, 'c'));
  assert.equal(c.pending(), 0);
  c.filter.keyup(ev('c', 'KeyC', 60, 'c'));
  c.filter.keyup(ev('Control', 'ControlLeft', 90));
  c.elapse();
  assert.deepEqual(c.sent, ['press ffe3 / 1d', 'press 63 / 2e', 'release 63 / 2e', 'release ffe3 / 1d']);

  // AltRight too late (over 50 ms): the Control goes, then a plain Right Alt.
  const late = rig({ windows: true });
  late.filter.keydown(ev('Control', 'ControlLeft', 0, 'c'));
  late.filter.keydown(ev('Alt', 'AltRight', ALTGR_PAIR_MS + 1, 'ca'));
  assert.deepEqual(late.sent, ['press ffe3 / 1d', 'press ffea / e038']);

  // The Control's own keyup before anything: its press, then its release.
  const tap = rig({ windows: true });
  tap.filter.keydown(ev('Control', 'ControlLeft', 0, 'c'));
  tap.filter.keyup(ev('Control', 'ControlLeft', 40));
  assert.equal(tap.pending(), 0);
  tap.elapse();
  assert.deepEqual(tap.sent, ['press ffe3 / 1d', 'release ffe3 / 1d']);

  // ControlRight is never kept back.
  const right = rig({ windows: true });
  right.filter.keydown(ev('Control', 'ControlRight', 0, 'c'));
  assert.deepEqual(right.sent, ['press ffe4 / e01d']);

  // A blur drops a Control kept back: it was never sent.
  const blur = rig({ windows: true });
  blur.filter.keydown(ev('Control', 'ControlLeft', 0, 'c'));
  blur.filter.blur();
  assert.equal(blur.pending(), 0);
  blur.elapse();
  assert.deepEqual(blur.sent, []);
});

test('off Windows, Control goes at once', () => {
  for (const platform of [{}, { apple: true }]) {
    const r = rig(platform);
    r.filter.keydown(ev('Control', 'ControlLeft', 0, 'c'));
    assert.equal(r.pending(), 0);
    r.filter.keydown(ev('AltGraph', 'AltRight', 0, 'ca'));
    r.filter.keyup(ev('AltGraph', 'AltRight', 10, 'c'));
    r.filter.keyup(ev('Control', 'ControlLeft', 10));
    assert.deepEqual(r.sent, ['press ffe3 / 1d', 'press fe03 / e038', 'release fe03 / e038', 'release ffe3 / 1d']);
  }
});

test('with Cmd as Ctrl, Meta goes as Control, pressed and released', () => {
  const r = rig({ cmdCtrl: true });
  // Cmd+C: Control_L and C, and their releases.
  r.filter.keydown(ev('Meta', 'MetaLeft', 0, 'm'));
  r.filter.keydown(ev('c', 'KeyC', 10, 'm'));
  r.filter.keyup(ev('c', 'KeyC', 20, 'm'));
  r.filter.keyup(ev('Meta', 'MetaLeft', 30));
  // The right one: Control_R.
  r.filter.keydown(ev('Meta', 'MetaRight', 40, 'm'));
  r.filter.keyup(ev('Meta', 'MetaRight', 50));
  assert.deepEqual(r.sent, [
    'press ffe3 / 1d',
    'press 63 / 2e',
    'release 63 / 2e',
    'release ffe3 / 1d',
    'press ffe4 / e01d',
    'release ffe4 / e01d',
  ]);
  // A Meta's keyup goes as its keydown did, though the remap changed between them.
  r.setCmdCtrl(false);
  r.filter.keydown(ev('Meta', 'MetaLeft', 60, 'm'));
  r.setCmdCtrl(true);
  r.filter.keyup(ev('Meta', 'MetaLeft', 70));
  r.filter.keydown(ev('Meta', 'MetaLeft', 80, 'm'));
  r.setCmdCtrl(false);
  r.filter.keydown(ev('Meta', 'MetaLeft', 90, 'm'));
  r.filter.keyup(ev('Meta', 'MetaLeft', 100));
  assert.deepEqual(r.sent.slice(6), [
    'press ffeb / e05b',
    'release ffeb / e05b',
    'press ffe3 / 1d',
    'press ffe3 / 1d',
    'release ffe3 / 1d',
  ]);
  // Without the remap, Meta is Super.
  const off = rig();
  off.filter.keydown(ev('Meta', 'MetaLeft', 0, 'm'));
  off.filter.keyup(ev('Meta', 'MetaLeft', 10));
  assert.deepEqual(off.sent, ['press ffeb / e05b', 'release ffeb / e05b']);
  // On Windows the remapped Meta isn't kept back as AltGr's Control would be.
  const win = rig({ windows: true, cmdCtrl: true });
  win.filter.keydown(ev('Meta', 'MetaLeft', 0, 'm'));
  assert.equal(win.pending(), 0);
  assert.deepEqual(win.sent, ['press ffe3 / 1d']);
});

test("on an Apple platform, Meta's release first releases the keys pressed under it", () => {
  const r = rig({ apple: true, cmdCtrl: true });
  // Shift held from before; Meta; then c and v pressed under it, with no keyups (macOS).
  r.filter.keydown(ev('Shift', 'ShiftLeft', 0, 's'));
  r.filter.keydown(ev('Meta', 'MetaLeft', 10, 'sm'));
  r.filter.keydown(ev('c', 'KeyC', 20, 'sm'));
  r.filter.keydown(ev('v', 'KeyV', 30, 'sm'));
  r.filter.keyup(ev('Meta', 'MetaLeft', 40, 's'));
  assert.deepEqual(r.sent, [
    'press ffe1 / 2a',
    'press ffe3 / 1d',
    'press 63 / 2e',
    'press 76 / 2f',
    'release 76 / 2f',
    'release 63 / 2e',
    'release ffe3 / 1d',
  ]);
  // Shift, pressed before the Meta, is still held; a late keyup of `c` sends nothing.
  r.filter.keyup(ev('c', 'KeyC', 50, 's'));
  r.filter.keyup(ev('Shift', 'ShiftLeft', 60));
  assert.deepEqual(r.sent.slice(7), ['release ffe1 / 2a']);
  // Without the remap: the same, with Super.
  const s = rig({ apple: true });
  s.filter.keydown(ev('Meta', 'MetaLeft', 0, 'm'));
  s.filter.keydown(ev('c', 'KeyC', 10, 'm'));
  s.filter.keyup(ev('Meta', 'MetaLeft', 20));
  assert.deepEqual(s.sent, ['press ffeb / e05b', 'press 63 / 2e', 'release 63 / 2e', 'release ffeb / e05b']);
  // Off Apple, a Meta's keyup releases only the Meta.
  const linux = rig({ cmdCtrl: true });
  linux.filter.keydown(ev('Meta', 'MetaLeft', 0, 'm'));
  linux.filter.keydown(ev('c', 'KeyC', 10, 'm'));
  linux.filter.keyup(ev('Meta', 'MetaLeft', 20));
  assert.deepEqual(linux.sent, ['press ffe3 / 1d', 'press 63 / 2e', 'release ffe3 / 1d']);
});

test('on Windows, a Control kept back goes before a pointer button or wheel', () => {
  // A quick Ctrl+click: the Control goes first, so the click arrives with Control down.
  const r = rig({ windows: true });
  r.filter.keydown(ev('Control', 'ControlLeft', 0, 'c'));
  assert.deepEqual(r.sent, []);
  r.filter.beforePointer();
  assert.deepEqual(r.sent, ['press ffe3 / 1d']);
  assert.equal(r.pending(), 0, 'the timer is cancelled');
  // Its repeats and keyup then go as a held Control's.
  r.filter.keydown(ev('Control', 'ControlLeft', 30, 'c'));
  r.filter.keyup(ev('Control', 'ControlLeft', 60));
  assert.deepEqual(r.sent, ['press ffe3 / 1d', 'press ffe3 / 1d', 'release ffe3 / 1d']);
  // With nothing kept back, a pointer event sends nothing.
  const idle = rig({ windows: true });
  idle.filter.beforePointer();
  assert.deepEqual(idle.sent, []);
});

test("on an Apple platform, a Meta's release leaves the other Meta held, and one never seen down releases the keys pressed with Cmd", () => {
  // Both Cmd keys: the left's release keeps the right, and the right's then releases `c`.
  const both = rig({ apple: true, cmdCtrl: true });
  both.filter.keydown(ev('Meta', 'MetaLeft', 0, 'm'));
  both.filter.keydown(ev('Meta', 'MetaRight', 10, 'm'));
  both.filter.keyup(ev('Meta', 'MetaLeft', 20, 'm'));
  both.filter.keydown(ev('c', 'KeyC', 30, 'm'));
  both.filter.keyup(ev('Meta', 'MetaRight', 40));
  assert.deepEqual(both.sent, [
    'press ffe3 / 1d',
    'press ffe4 / e01d',
    'release ffe3 / 1d',
    'press 63 / 2e',
    'release 63 / 2e',
    'release ffe4 / e01d',
  ]);
  // Cmd held as the desktop took focus: its keydown never came. `a`, pressed with Cmd down, is
  // released with it; Shift, pressed without, stays.
  const unseen = rig({ apple: true, cmdCtrl: true });
  unseen.filter.keydown(ev('Shift', 'ShiftLeft', 0, 's'));
  unseen.filter.keydown(ev('a', 'KeyA', 10, 'sm'));
  unseen.filter.keyup(ev('Meta', 'MetaLeft', 20, 's'));
  assert.deepEqual(unseen.sent, ['press ffe1 / 2a', 'press 61 / 1e', 'release 61 / 1e']);
  unseen.filter.keyup(ev('Shift', 'ShiftLeft', 30));
  assert.deepEqual(unseen.sent.slice(3), ['release ffe1 / 2a']);
});
