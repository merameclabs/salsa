// Where a session loads its workers, its worklet and its WebAssembly from.
// The package's `dist/` holds them under fixed names; a host serves them from its own origin, as
// module workers require, and names the directory as `assets` (default: the directory of
// `salsa-client.js`). Salsa's own page keeps its build's hashed `/assets/` names, which its
// year-long immutable cache needs, and hands them over through the internal entry.

/** The URLs of a session's assets, each on the document's origin under `base`. */
export interface AssetUrls {
  /** The directory they are under: the Trusted Types policy allows script URLs there only. */
  readonly base: string;
  readonly netWorker: string;
  readonly displayWorker: string;
  readonly codecWorker: string;
  readonly audioWorklet: string;
  readonly ghosttyWasm: string;
  readonly codecsWasm: string;
}

/** The fixed names of the package's `dist/` files. */
export const ASSET_NAMES = {
  netWorker: 'net-worker.js',
  displayWorker: 'display-worker.js',
  codecWorker: 'codec-worker.js',
  audioWorklet: 'audio-worklet.js',
  ghosttyWasm: 'ghostty-vt.wasm',
  codecsWasm: 'salsa_codecs_bg.wasm',
} as const;

/** The assets under `base` (a URL, or a path resolved against the document's base URL), by their
 * fixed names; by default the directory this module was loaded from. */
export function assetUrls(base?: string | URL): AssetUrls {
  // The module's own URL through a variable: a bundler would take `new URL('./', import.meta.url)`
  // for an asset of its own.
  const here = import.meta.url;
  const raw = base === undefined || base === '' ? new URL('.', here) : new URL(base, document.baseURI);
  const dir = new URL(raw.href.endsWith('/') ? raw.href : `${raw.href}/`);
  dir.search = '';
  dir.hash = '';
  const at = (name: string) => new URL(name, dir).href;
  return {
    base: dir.href,
    netWorker: at(ASSET_NAMES.netWorker),
    displayWorker: at(ASSET_NAMES.displayWorker),
    codecWorker: at(ASSET_NAMES.codecWorker),
    audioWorklet: at(ASSET_NAMES.audioWorklet),
    ghosttyWasm: at(ASSET_NAMES.ghosttyWasm),
    codecsWasm: at(ASSET_NAMES.codecsWasm),
  };
}

/** Compiled WebAssembly modules, by URL: each is fetched and compiled once per page, and each
 * terminal instantiates its own. A fetch or compile that fails is forgotten, so that the next
 * session tries again. */
const compiled = new Map<string, Promise<WebAssembly.Module>>();

/** `url`'s module, compiled once (CSP: `'wasm-unsafe-eval'`, and `connect-src` for the fetch). */
export function compiledWasm(url: string): Promise<WebAssembly.Module> {
  let module = compiled.get(url);
  if (module === undefined) {
    const made = WebAssembly.compileStreaming(fetch(url));
    module = made;
    compiled.set(url, made);
    made.catch(() => {
      if (compiled.get(url) === made) compiled.delete(url);
    });
  }
  return module;
}
