// The page's one Trusted Types policy, `salsa`. A CSP
// that requires Trusted Types for script sinks and allows only this policy's name makes every
// script URL the library hands the DOM come through here: its workers' and its worklet's. The
// policy vouches only for URLs on the document's origin under an assets base the library loads
// from: Salsa's page's `/assets/`, which its build writes and the edge serves, or an embedder's
// `assets`. It has no createHTML or createScript, and there is no default policy, so innerHTML
// and eval stay blocked. The library makes the policy once per page, and reuses it.
//
// The policy also vouches for exact same-origin URLs a page names (`exactScriptUrl`):
// the app's service worker, `/app/sw.js`, which `navigator.serviceWorker.register` takes. The CSP
// allows the name `salsa` once, so a page's code gets it from this module's one copy: the app
// imports `@salsa/client`, as the elements do, never this file by its path.
//
// The URL rule is a pure function (`assetScriptUrl`), so it is tested without a DOM; the policy is
// created only where `trustedTypes` exists.

/** Salsa's page's assets base, under its origin. */
export const PAGE_ASSETS = '/assets/';

/** The path an assets base names, ending in `/`; throws if it isn't on `origin`. */
export function assetsPath(base: string | URL, origin: string): string {
  let resolved: URL;
  try {
    resolved = new URL(base, origin);
  } catch {
    throw new TypeError(`not a URL: ${String(base)}`);
  }
  if (resolved.origin !== origin) {
    throw new TypeError(`the assets base must be on the page's origin (${origin}), not ${resolved.origin}`);
  }
  return resolved.pathname.endsWith('/') ? resolved.pathname : `${resolved.pathname}/`;
}

/** The URL `url` resolves to against `origin`, if it is on that origin under the assets base
 * `base` (a path or URL, default Salsa's page's `/assets/`); throws otherwise. */
export function assetScriptUrl(url: string, origin: string, base: string | URL = PAGE_ASSETS): string {
  const prefix = assetsPath(base, origin);
  let resolved: URL;
  try {
    resolved = new URL(url, origin);
  } catch {
    throw new TypeError(`not a URL: ${url}`);
  }
  if (resolved.origin !== origin || !resolved.pathname.startsWith(prefix) || resolved.pathname === prefix) {
    throw new TypeError(`the salsa policy allows only same-origin scripts under ${prefix}, not ${url}`);
  }
  return resolved.href;
}

/** The parts of the Trusted Types API the library uses. */
interface ScriptUrlPolicy {
  createScriptURL(url: string): unknown;
}
interface TrustedTypeFactory {
  createPolicy(name: string, rules: { createScriptURL(url: string): string }): ScriptUrlPolicy;
}

let policy: ScriptUrlPolicy | undefined;
/** The assets bases the library loads from on this page; the policy allows each. */
const bases = new Set<string>();
/** The exact URLs the page named (`exactScriptUrl`); the policy allows each. */
const exact = new Set<string>();

/** A TrustedScriptURL for `checked`, from the page's `salsa` policy (made at its first use). */
function trusted(factory: TrustedTypeFactory, checked: string): string {
  policy ??= factory.createPolicy('salsa', {
    createScriptURL: (u) => {
      if (exact.has(u)) return u;
      for (const b of bases) {
        try {
          return assetScriptUrl(u, location.origin, b);
        } catch {
          // Not under this base; try the next.
        }
      }
      throw new TypeError(`the salsa policy allows only same-origin scripts under ${[...bases].join(', ')}, not ${u}`);
    },
  });
  // A TrustedScriptURL, which the sinks take where their types say string | URL.
  return policy.createScriptURL(checked) as string;
}

/** The URL `path` resolves to against `origin`, if it is a path on that origin with no query or
 * fragment; throws otherwise. */
export function exactUrl(path: string, origin: string): string {
  let resolved: URL;
  try {
    resolved = new URL(path, origin);
  } catch {
    throw new TypeError(`not a URL: ${path}`);
  }
  if (resolved.origin !== origin || !path.startsWith('/') || path.startsWith('//') || resolved.search !== '' || resolved.hash !== '') {
    throw new TypeError(`the salsa policy allows only a same-origin path, not ${path}`);
  }
  return resolved.href;
}

/**
 * A script URL for exactly `path` on the page's origin (the app's service worker): a
 * TrustedScriptURL from the `salsa` policy, which allows that URL from then on, or the URL itself
 * where the browser has no Trusted Types.
 */
export function exactScriptUrl(path: string): string | URL {
  const checked = exactUrl(path, location.origin);
  const factory = (globalThis as { trustedTypes?: TrustedTypeFactory }).trustedTypes;
  if (factory === undefined) return checked;
  exact.add(checked);
  return trusted(factory, checked);
}

/**
 * A script URL for a sink such as `new Worker(…)`: a TrustedScriptURL from the `salsa` policy, or,
 * where the browser has no Trusted Types, the checked URL itself. `base` is the assets base the
 * URL must be under. Throws a TypeError for any other URL, and whatever `createPolicy` throws
 * where the page's CSP doesn't allow the policy.
 */
export function scriptUrl(url: string, base: string | URL = PAGE_ASSETS): string | URL {
  const checked = assetScriptUrl(url, location.origin, base);
  const factory = (globalThis as { trustedTypes?: TrustedTypeFactory }).trustedTypes;
  if (factory === undefined) return checked;
  bases.add(assetsPath(base, location.origin));
  return trusted(factory, checked);
}
