import assert from 'node:assert/strict';
import { test } from 'node:test';

import { AAC_PROBE_CONFIG, aacConfig } from './pipe.ts';

test("an AAC stream's decoder config comes from its AudioSpecificConfig", () => {
  // Windows Server 2025's: AAC-LC, 44.1 kHz, stereo.
  const windows = aacConfig(Uint8Array.of(0x12, 0x10));
  assert.deepEqual(windows && { ...windows, description: [...(windows.description as Uint8Array)] }, {
    codec: 'mp4a.40.2',
    sampleRate: 44_100,
    numberOfChannels: 2,
    description: [0x12, 0x10],
  });
  assert.equal(AAC_PROBE_CONFIG.sampleRate, 44_100);
  // 48 kHz mono, and 8 kHz stereo.
  assert.equal(aacConfig(Uint8Array.of(0x11, 0x88))?.sampleRate, 48_000);
  assert.equal(aacConfig(Uint8Array.of(0x11, 0x88))?.numberOfChannels, 1);
  assert.equal(aacConfig(Uint8Array.of(0x15, 0x90))?.sampleRate, 8_000);
  // Not played: HE-AAC (object type 5), 96 kHz, 6 channels, an index with no rate, too short.
  assert.equal(aacConfig(Uint8Array.of(0x2a, 0x10)), null);
  assert.equal(aacConfig(Uint8Array.of(0x10, 0x10)), null);
  assert.equal(aacConfig(Uint8Array.of(0x12, 0x30)), null);
  assert.equal(aacConfig(Uint8Array.of(0x16, 0x10)), null);
  assert.equal(aacConfig(Uint8Array.of(0x12)), null);
});
