import assert from 'node:assert/strict';
import { test } from 'node:test';

import { clipboardFormats } from './clipboard-read.ts';

/** A `ClipboardItem` as a browser's `read()` gives one. */
function item(data: Record<string, string | Uint8Array>): ClipboardItem {
  return {
    types: Object.keys(data),
    presentationStyle: 'unspecified',
    getType: async (type: string) => new Blob([data[type] as BlobPart], { type }),
  } as unknown as ClipboardItem;
}

test("the Paste button takes the first item's text, HTML and PNG", async () => {
  const png = Uint8Array.of(0x89, 0x50, 0x4e, 0x47);
  assert.deepEqual(await clipboardFormats([item({ 'text/plain': 'hi', 'text/html': '<b>hi</b>', 'image/png': png })]), {
    text: 'hi',
    html: '<b>hi</b>',
    png,
  });
  // A screenshot: an image alone. A JPEG's item has nothing the wire carries: the next one.
  assert.deepEqual(await clipboardFormats([item({ 'image/jpeg': 'x' }), item({ 'image/png': png })]), { png });
  assert.deepEqual(await clipboardFormats([]), {});
});
