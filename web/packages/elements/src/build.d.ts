// What a build of a page that bundles the elements may define.

/**
 * Whether the elements carry their English words (`AGENT_MESSAGES`, `TARGETS_MESSAGES`,
 * `RECORDINGS_MESSAGES`, `CONFIRMATIONS_MESSAGES`). Undefined, as in the package's own build and
 * an embedder's page, they do. Salsa's app, which sets each element's every word from its
 * catalogue, defines it `false` (vite.app.config.ts), and its bundler leaves the defaults out:
 * there, the constants are empty objects.
 */
declare const __SALSA_ELEMENTS_WORDS__: boolean | undefined;

/**
 * Whether importing `@salsa/elements/lists` (or the main entry) defines `<salsa-confirmations>`.
 * Undefined, as in the package's own build and an embedder's page, it does. Salsa's app, which
 * never shows the element, defines it `false` (vite.app.config.ts), and its bundler leaves the
 * element's code out.
 */
declare const __SALSA_ELEMENTS_CONFIRMATIONS__: boolean | undefined;
