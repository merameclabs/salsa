import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type DecoderHost, PROBE_CONFIG, canDecodeH264, chooseEgress, desktopMode, egressParam, joinEgress, openEgress } from './egress.ts';
import { poolSize } from './display/pool.ts';

/** A browser whose `VideoDecoder` answers `supported`, recording what it was asked. */
function host(supported: boolean | 'throws'): { host: DecoderHost; asked: unknown[] } {
  const asked: unknown[] = [];
  return {
    asked,
    host: {
      VideoDecoder: {
        isConfigSupported: (config) => {
          asked.push(config);
          return supported === 'throws' ? Promise.reject(new Error('no')) : Promise.resolve({ supported });
        },
      },
    },
  };
}

test('the page asks for V by default', async () => {
  const h = host(true);
  assert.equal(await chooseEgress(egressParam(''), () => canDecodeH264(h.host)), 'v');
  assert.equal(await chooseEgress(egressParam('?egress=v'), () => canDecodeH264(h.host)), 'v');
  assert.equal(await chooseEgress(egressParam('?join=s-1&egress=unknown'), () => canDecodeH264(h.host)), 'v');
  // The probe: the 1080p codec string, with optimizeForLatency.
  assert.deepEqual(h.asked[0], PROBE_CONFIG);
  assert.deepEqual(PROBE_CONFIG, { codec: 'avc1.42c028', codedWidth: 1920, codedHeight: 1080, optimizeForLatency: true });
});

test('?egress=rects asks for rects', async () => {
  const h = host(true);
  assert.equal(await chooseEgress(egressParam('?egress=rects'), () => canDecodeH264(h.host)), 'rects');
  assert.equal(await chooseEgress(egressParam('?join=s-1&egress=rects'), () => canDecodeH264(h.host)), 'rects');
  assert.equal(h.asked.length, 0, 'no probe is needed');
});

test('?egress=stills asks a Join or Resume for stills, and an Open for V', async () => {
  for (const supported of [true, false] as const) {
    const h = host(supported);
    const fallback = await chooseEgress(egressParam('?join=s-1&egress=stills'), () => canDecodeH264(h.host));
    assert.equal(fallback, 'stills', 'stills need no decoder');
    assert.equal(h.asked.length, 0, 'no probe is needed');
    for (const desktop of [true, false]) {
      assert.equal(openEgress(egressParam('?egress=stills'), desktop, fallback), 'v');
    }
  }
});

test('a vnc open asks for passthrough in desktop mode too, which the gateway serves on a LAN', async () => {
  const h = host(true);
  const fallback = await chooseEgress(egressParam(''), () => canDecodeH264(h.host));
  // An open asks the same whatever its target: the gateway serves a vnc opener V until its link
  // is a LAN's, then passthrough with Tight's JPEG.
  assert.equal(openEgress(egressParam(''), true, fallback), 'passthrough');
  assert.equal(openEgress(egressParam(''), false, fallback), 'v');
  assert.equal(openEgress(egressParam('?egress=v'), true, await chooseEgress(egressParam('?egress=v'), () => canDecodeH264(h.host))), 'v');
});

test("a browser that can't decode H.264 asks for rects", async () => {
  for (const supported of [false, 'throws'] as const) {
    assert.equal(await chooseEgress(egressParam(''), () => canDecodeH264(host(supported).host)), 'rects', String(supported));
    assert.equal(await chooseEgress(egressParam('?egress=v'), () => canDecodeH264(host(supported).host)), 'rects');
  }
  // No VideoDecoder at all.
  assert.equal(await chooseEgress(egressParam(''), () => canDecodeH264({})), 'rects');
});

test('an rdp open asks for passthrough in desktop mode, and ?egress= overrides it', async () => {
  const h = host(true);
  const fallback = (search: string) => chooseEgress(egressParam(search), () => canDecodeH264(h.host));
  // Desktop mode: an open and a join (and its resumes) ask for passthrough.
  assert.equal(openEgress(egressParam(''), true, await fallback('')), 'passthrough');
  assert.equal(openEgress(egressParam('?join=s-1'), true, await fallback('?join=s-1')), 'passthrough');
  assert.equal(joinEgress(egressParam('?join=s-1'), true, await fallback('?join=s-1')), 'passthrough');
  // Outside desktop mode: the load-time default.
  assert.equal(openEgress(egressParam(''), false, await fallback('')), 'v');
  assert.equal(openEgress(egressParam(''), false, 'rects'), 'rects');
  assert.equal(joinEgress(egressParam(''), false, await fallback('')), 'v');
  assert.equal(joinEgress(egressParam(''), false, 'rects'), 'rects');
  // ?egress= is sent as given, whatever the mode and the target.
  for (const desktop of [true, false]) {
    assert.equal(openEgress(egressParam('?egress=v'), desktop, await fallback('?egress=v')), 'v');
    assert.equal(openEgress(egressParam('?egress=rects'), desktop, await fallback('?egress=rects')), 'rects');
    assert.equal(openEgress(egressParam('?egress=passthrough'), desktop, await fallback('?egress=passthrough')), 'passthrough');
    assert.equal(joinEgress(egressParam('?egress=v'), desktop, await fallback('?egress=v')), 'v');
    assert.equal(joinEgress(egressParam('?egress=stills'), desktop, await fallback('?egress=stills')), 'stills');
  }
  // An unknown value is no override.
  assert.equal(openEgress(egressParam('?egress=x'), true, await fallback('?egress=x')), 'passthrough');
  // Desktop mode is all three: the WASM codecs, WebGL2 and H.264.
  assert.equal(desktopMode({ wasm: true, webgl2: true, h264: true }), true);
  for (const missing of ['wasm', 'webgl2', 'h264'] as const) {
    assert.equal(desktopMode({ wasm: true, webgl2: true, h264: true, [missing]: false }), false, missing);
  }
  // The Progressive pool: one core left for the rest, at least 1 and at most 4 workers.
  assert.deepEqual([1, 2, 3, 4, 5, 8, 16, undefined].map(poolSize), [1, 1, 2, 3, 4, 4, 4, 1]);
});
