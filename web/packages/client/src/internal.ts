// @salsa/client/internal: Salsa's own page's and its tests' entry. It is
// unstable, in no API report, and not for embedders. It holds the page's asset URLs, which its
// build hashes (the edge caches `/assets/*` for a year), the link the page shares between its
// terminal and its desktop, and the sessions' internal options.

import netWorker from './net/worker.ts?worker&url';
import displayWorker from './display/worker.ts?worker&url';
import codecWorker from './display/codec-worker.ts?worker&url';
import audioWorklet from './audio/worklet.ts?worker&url';
import codecsWasm from './display/codecs/salsa_codecs_bg.wasm?url';
import ghosttyWasm from 'ghostty-web/ghostty-vt.wasm?url';
import type { AssetUrls } from './assets.ts';
import { PAGE_ASSETS as PAGE_ASSETS_BASE } from './trusted-types.ts';

export * from './index.ts';
export { type AssetUrls, assetUrls, compiledWasm } from './assets.ts';
export { Link } from './link.ts';
export { INTERNAL, type SessionInternals, promptDetail } from './session.ts';
export { type TerminalBuffer, type TerminalHooks, type TerminalInternals, type T3Key, type TerminalPaint, terminalBuffer } from './terminal-session.ts';
export { type PlayerInternals } from './player/recording-player.ts';
export { type DesktopPlayerView, type DesktopSurface, type PlayerDisplayStats, RecordsEngine } from './player/records-engine.ts';
export { type DesktopHooks, type DesktopInternals, type DesktopModeState, type DesktopPlayerLink, type KeyboardSettings } from './desktop-session.ts';

/** Salsa's page's assets: its build's hashed `/assets/` files. */
export const PAGE_ASSETS: AssetUrls = {
  base: PAGE_ASSETS_BASE,
  netWorker,
  displayWorker,
  codecWorker,
  audioWorklet,
  ghosttyWasm,
  codecsWasm,
};
