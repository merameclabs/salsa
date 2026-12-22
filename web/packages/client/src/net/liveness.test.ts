import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Liveness, livenessLookMs } from './liveness.ts';

const HEARTBEAT = 5000;
const LOOK = livenessLookMs(HEARTBEAT);

/** Looks every LOOK ms from `from` until `until`: the time of the first look that found the server
 * gone, or null. */
function look(l: Liveness, from: number, until: number): number | null {
  for (let now = from + LOOK; now <= until; now += LOOK) if (l.gone(now)) return now;
  return null;
}

test('a server that sends nothing for three heartbeats, while the page runs, is gone', () => {
  const l = new Liveness(HEARTBEAT, 0);
  assert.equal(livenessLookMs(HEARTBEAT), 2500);
  const gone = look(l, 0, 60_000);
  assert.ok(gone !== null && gone > 3 * HEARTBEAT && gone <= 3 * HEARTBEAT + LOOK, `gone at ${gone}`);
});

test('a server heard from now and then stays', () => {
  const l = new Liveness(HEARTBEAT, 0);
  for (let now = LOOK; now <= 120_000; now += LOOK) {
    if (now % HEARTBEAT === 0) l.received(now);
    assert.equal(l.gone(now), false, `at ${now}`);
  }
});

// A host stopped its whole VM, the server and the browser with it, for 15 s while a
// desktop opened: the page's first look after it closed every link.
test("a pause of the page's machine isn't the server's silence: the count starts afresh", () => {
  const l = new Liveness(HEARTBEAT, 0);
  assert.equal(l.gone(LOOK), false);
  // The page didn't run from LOOK to 15 s after it: its next look comes that late.
  const resumed = LOOK + 15_000;
  assert.equal(l.gone(resumed), false, 'the look that ends the pause');
  // The server's Pong comes a round trip later, and it stays.
  l.received(resumed + 3);
  assert.equal(look(l, resumed, resumed + 2 * HEARTBEAT), null);
});

test('a server that stays silent after a pause is still gone, three heartbeats after it', () => {
  const l = new Liveness(HEARTBEAT, 0);
  const resumed = 60_000;
  assert.equal(l.gone(resumed), false);
  const gone = look(l, resumed, resumed + 60_000);
  assert.ok(gone !== null && gone - resumed > 3 * HEARTBEAT && gone - resumed <= 3 * HEARTBEAT + LOOK, `gone at ${gone}`);
});

test('a look only somewhat late, under load, is no pause: the silence still counts', () => {
  const l = new Liveness(HEARTBEAT, 0);
  // Each look 1 s late (less than a heartbeat): the server, silent since 0, is gone in time.
  let now = 0;
  let gone: number | null = null;
  while (gone === null && now < 60_000) {
    now += LOOK + 1000;
    if (l.gone(now)) gone = now;
  }
  assert.ok(gone !== null && gone > 3 * HEARTBEAT && gone <= 3 * HEARTBEAT + LOOK + 1000, `gone at ${gone}`);
});
