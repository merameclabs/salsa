import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { WatchersState } from './net/protocol.ts';
import { watchersDetail } from './watchers.ts';

function w(partial: Partial<WatchersState>): WatchersState {
  return { count: 2, numbers: [1, 2], names: ['alice', 'bob'], roles: ['controller', 'viewer'], you: 1, withAttachment: false, ...partial };
}

test('a watchers detail lists the participants and names those who started watching', () => {
  // The one that came with the attachment announces no one.
  const first = w({ withAttachment: true });
  assert.deepEqual(watchersDetail(undefined, first), {
    count: 2,
    participants: [
      { number: 1, name: 'alice', role: 'controller', you: true },
      { number: 2, name: 'bob', role: 'viewer', you: false },
    ],
    joined: [],
  });
  // A later one names each new number but this page's.
  const later = w({ count: 4, numbers: [1, 2, 3], names: ['alice', 'bob', 'carol'], roles: ['controller', 'viewer', 'viewer'] });
  const detail = watchersDetail(first, later);
  assert.deepEqual(detail.joined, ['carol']);
  assert.equal(detail.count, 4, 'more attached than the server lists');
  assert.equal(detail.participants.length, 3);
  // With none before, every one but this page's.
  assert.deepEqual(watchersDetail(undefined, later).joined, ['bob', 'carol']);
  // Someone leaving announces no one.
  assert.deepEqual(watchersDetail(later, w({ count: 1, numbers: [1], names: ['alice'], roles: ['controller'] })).joined, []);
});

// The old page's banner test (`45.web.unit-required` names it), asked of
// what the app's toast names: the detail's `joined`.
test('the banner names a new watcher, never you or those already there', () => {
  // The opener alone had none; a joiner's arrival lists both: the banner names the joiner.
  assert.deepEqual(watchersDetail(undefined, w({ names: ['dev', 'dev'] })).joined, ['dev']);
  // One that comes with the attachment: no banner.
  assert.deepEqual(watchersDetail(undefined, w({ withAttachment: true, you: 2 })).joined, []);
  // Someone new beside those already listed: only them.
  const before = w({ names: ['Ann', 'Bo'] });
  const after = w({ count: 3, numbers: [1, 2, 3], names: ['Ann', 'Bo', 'Cy'], roles: ['controller', 'viewer', 'viewer'] });
  assert.deepEqual(watchersDetail(before, after).joined, ['Cy']);
  // Someone leaving, or a role changing: none.
  assert.deepEqual(watchersDetail(after, before).joined, []);
  assert.deepEqual(watchersDetail(before, w({ names: ['Ann', 'Bo'], roles: ['viewer', 'controller'] })).joined, []);
  // Never you: a page that resumed under a new number isn't announced to itself.
  assert.deepEqual(watchersDetail(before, w({ numbers: [1, 4], you: 4, names: ['Ann', 'Me'] })).joined, []);
});
