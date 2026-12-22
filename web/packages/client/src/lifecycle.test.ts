import assert from 'node:assert/strict';
import { test } from 'node:test';

import { AWAY_GRACE_MS, Lifecycle, type LifecycleAction, type LifecycleClock } from './lifecycle.ts';

/** A clock the test moves. */
class Clock implements LifecycleClock {
  now = 0;
  #timers = new Map<number, { at: number; f: () => void }>();
  #next = 1;

  setTimeout(f: () => void, ms: number): unknown {
    const id = this.#next++;
    this.#timers.set(id, { at: this.now + ms, f });
    return id;
  }

  clearTimeout(handle: unknown): void {
    this.#timers.delete(handle as number);
  }

  advance(ms: number): void {
    this.now += ms;
    for (const [id, t] of [...this.#timers]) {
      if (t.at <= this.now) {
        this.#timers.delete(id);
        t.f();
      }
    }
  }
}

function lifecycle(): { life: Lifecycle; clock: Clock; acts: LifecycleAction[] } {
  const clock = new Clock();
  const acts: LifecycleAction[] = [];
  const life = new Lifecycle((a) => acts.push(a), clock);
  return { life, clock, acts };
}

test('hidden stops presenting, and away follows after the grace', () => {
  const { life, clock, acts } = lifecycle();
  assert.equal(life.state, 'visible');
  life.documentHidden(true);
  assert.equal(life.state, 'hidden');
  assert.deepEqual(acts.splice(0), [
    { type: 'presenting', on: false },
    { type: 'visibility', state: 'hidden' },
  ]);
  clock.advance(AWAY_GRACE_MS - 1);
  assert.equal(life.state, 'hidden');
  assert.deepEqual(acts, []);
  clock.advance(1);
  assert.equal(life.state, 'away');
  assert.deepEqual(acts.splice(0), [{ type: 'closeDecoder' }, { type: 'visibility', state: 'away' }]);
  // Hidden again while away changes nothing.
  life.documentHidden(true);
  clock.advance(AWAY_GRACE_MS * 2);
  assert.deepEqual(acts, []);
  // A break in the hiding restarts the grace.
  const second = lifecycle();
  second.life.documentHidden(true);
  second.clock.advance(30_000);
  second.life.documentHidden(false);
  second.life.documentHidden(true);
  second.clock.advance(59_000);
  assert.equal(second.life.state, 'hidden');
  second.clock.advance(1_000);
  assert.equal(second.life.state, 'away');
  // The test hook's override, with a grace of its own; null follows the document again.
  const third = lifecycle();
  third.life.override('hidden', 500);
  third.clock.advance(499);
  assert.equal(third.life.state, 'hidden');
  third.clock.advance(1);
  assert.equal(third.life.state, 'away');
  third.life.override(null);
  assert.equal(third.life.state, 'visible');
  third.life.documentHidden(true);
  third.clock.advance(500);
  assert.equal(third.life.state, 'hidden', 'the page grace is back after the override');
});

test('visible again sends visible and presents at once', () => {
  const { life, clock, acts } = lifecycle();
  // Visible while visible: nothing.
  life.documentHidden(false);
  assert.deepEqual(acts, []);
  life.documentHidden(true);
  acts.splice(0);
  life.documentHidden(false);
  assert.equal(life.state, 'visible');
  assert.deepEqual(acts.splice(0), [
    { type: 'visibility', state: 'visible' },
    { type: 'presenting', on: true },
    { type: 'presentNow' },
  ]);
  // The grace's timer is gone: no away later.
  clock.advance(AWAY_GRACE_MS * 2);
  assert.deepEqual(acts, []);
  // From away, the same.
  life.documentHidden(true);
  clock.advance(AWAY_GRACE_MS);
  acts.splice(0);
  life.override('visible');
  assert.deepEqual(acts.splice(0), [
    { type: 'visibility', state: 'visible' },
    { type: 'presenting', on: true },
    { type: 'presentNow' },
  ]);
});

test('a reclaimed decoder or a lost context sends Lost once', () => {
  const { life, acts } = lifecycle();
  life.lost();
  life.lost();
  assert.deepEqual(acts.splice(0), [{ type: 'lost' }]);
  // Once the picture is back, another loss sends it again.
  life.recovered();
  life.lost();
  assert.deepEqual(acts.splice(0), [{ type: 'lost' }]);
});

test("a session the host hides is hidden whatever the document's visibility, and shown presents at once", () => {
  const { life, clock, acts } = lifecycle();
  // A background tab: the document is visible, the session isn't.
  life.hostHidden(true);
  assert.equal(life.state, 'hidden');
  assert.deepEqual(acts.splice(0), [
    { type: 'presenting', on: false },
    { type: 'visibility', state: 'hidden' },
  ]);
  // The document hiding and showing again changes nothing while the host hides it.
  life.documentHidden(true);
  life.documentHidden(false);
  assert.equal(life.state, 'hidden');
  clock.advance(AWAY_GRACE_MS);
  assert.equal(life.state, 'away');
  assert.deepEqual(acts.splice(0), [{ type: 'closeDecoder' }, { type: 'visibility', state: 'away' }]);
  // Shown again: it presents at once.
  life.hostHidden(false);
  assert.equal(life.state, 'visible');
  assert.deepEqual(acts.splice(0), [
    { type: 'visibility', state: 'visible' },
    { type: 'presenting', on: true },
    { type: 'presentNow' },
  ]);
  // Shown while the document is hidden: still hidden.
  life.documentHidden(true);
  life.hostHidden(true);
  life.hostHidden(false);
  assert.equal(life.state, 'hidden');
});
