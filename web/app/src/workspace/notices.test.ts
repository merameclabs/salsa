// Notices' words: the old page's, from the catalogue.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { t } from '../messages/index.ts';
import { type Notice, noticeMessage } from './notices.ts';

const words = (kind: string, action: Notice['action'], detail: string | null = null): string | null => {
  const message = noticeMessage({ kind, action, detail });
  return message === null ? null : t(message.key, message.params);
};

test('every notice the old page named has its words, and an unknown one a fallback', () => {
  assert.equal(words('clipboard_write', 'blocked'), 'Blocked a clipboard write from the remote program');
  assert.equal(words('clipboard_write', 'allowed'), null);
  assert.equal(words('clipboard_read', 'blocked'), 'Blocked a clipboard read');
  assert.equal(words('hyperlink', 'blocked', 'javascript'), 'Removed a link with a disallowed scheme (javascript)');
  assert.equal(words('file_transfer', 'blocked', 'upload'), 'Blocked a file transfer (upload)');
  assert.equal(words('graphics', 'blocked', 'sixel'), 'Blocked inline graphics (sixel)');
  assert.equal(words('recording', 'blocked'), null);
  assert.equal(words('recording', 'allowed'), 'Input resumed: the recording caught up');
  assert.equal(words('picture', 'blocked'), null);
  assert.equal(words('picture', 'allowed'), null);
  assert.equal(words('clipboard_to_remote', 'blocked', 'policy'), 'Blocked: this target doesn’t accept pasted text');
  assert.equal(words('clipboard_to_remote', 'blocked', 'size'), 'Blocked: the text is too large for this target');
  assert.equal(words('clipboard_to_remote', 'blocked', 'unsupported'), 'This desktop has no clipboard');
  assert.equal(words('clipboard_to_remote', 'blocked', 'read'), 'Blocked: the browser didn’t let the page read your clipboard');
  assert.equal(words('clipboard_to_remote', 'blocked', 'empty'), 'Your clipboard has no text');
  assert.equal(words('clipboard_to_remote', 'blocked', 'odd'), 'Blocked a paste to the desktop (odd)');
  assert.equal(words('clipboard_from_remote', 'blocked', 'policy'), 'Blocked: this target doesn’t allow copying text out');
  assert.equal(words('clipboard_from_remote', 'blocked', 'size'), 'Blocked: the copied text is too large');
  assert.equal(words('clipboard_from_remote', 'blocked', 'rate'), 'Blocked: the desktop is copying too often');
  assert.equal(words('clipboard_from_remote', 'blocked', 'odd'), 'Blocked a copy from the desktop (odd)');
  assert.equal(words('fullscreen', 'failed'), 'This browser refused full screen');
  // The rich clipboard: a notice about a format beyond text names it, never the text.
  assert.equal(words('clipboard_to_remote', 'blocked', 'policy:image'), 'Blocked: this target doesn’t accept pasted images');
  assert.equal(words('clipboard_to_remote', 'blocked', 'policy:html'), 'Blocked: this target doesn’t accept pasted HTML');
  assert.equal(words('clipboard_to_remote', 'blocked', 'size:image'), 'Left out the image: it is too large for this target');
  assert.equal(words('clipboard_to_remote', 'blocked', 'size:html'), 'Left out the HTML: it is too large for this target');
  assert.equal(words('clipboard_to_remote', 'blocked', 'unsupported:image'), 'Left out the image: this desktop can’t take it');
  assert.equal(words('clipboard_to_remote', 'blocked', 'unsupported:html'), 'Left out the HTML: this desktop can’t take it');
  assert.equal(words('clipboard_from_remote', 'blocked', 'policy:image'), 'Blocked: this target doesn’t allow copying images out');
  assert.equal(words('clipboard_from_remote', 'blocked', 'size:image'), 'Left out the copied image: it is too large');
  assert.equal(words('clipboard_from_remote', 'blocked', 'size:html'), 'Left out the copied HTML: it is too large');
  assert.equal(words('clipboard_from_remote', 'blocked', 'unsupported:image'), 'Left out the copied image: its kind can’t be read');
  // The DLP webhook: the whole transfer, whatever format the notice names.
  for (const detail of ['dlp', 'dlp:html', 'dlp:image']) {
    assert.equal(words('clipboard_to_remote', 'blocked', detail), 'Blocked: the data-loss check didn’t allow this paste');
    assert.equal(words('clipboard_from_remote', 'blocked', detail), 'Blocked: the data-loss check didn’t allow this copy');
  }
  for (const kind of ['clipboard_to_remote', 'clipboard_from_remote']) {
    for (const reason of ['policy', 'size', 'unsupported']) {
      for (const format of ['html', 'image']) {
        const w = words(kind, 'blocked', `${reason}:${format}`) ?? '';
        assert.match(w, format === 'html' ? /HTML/ : /image/, `${kind} ${reason}:${format}`);
        assert.doesNotMatch(w, /text/, `${kind} ${reason}:${format}`);
      }
    }
  }
  // Any other: Allowed or Blocked, the kind's underscores as spaces, the detail only when there is one.
  assert.equal(words('port_forward_x', 'blocked', 'tcp'), 'Blocked port forward x (tcp)');
  assert.equal(words('port_forward', 'allowed'), 'Allowed port forward');
  assert.equal(words('bell', 'allowed', ''), 'Allowed bell');
  assert.equal(words('hyperlink', 'allowed', 'https'), 'Allowed hyperlink (https)');
});
