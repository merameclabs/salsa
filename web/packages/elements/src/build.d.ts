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

/**
 * Whether the elements carry what only another host page than Salsa's app uses:
 * `PROPERTIES.tokens`, the table of the design tokens' names, for the host's code (no element
 * reads it, and the iframe page's theme is the session's properties alone). Undefined, as in the
 * package's own build and an embedder's page, they do. Salsa's app defines it `false`
 * (vite.app.config.ts), and its bundler leaves the table out.
 */
declare const __SALSA_ELEMENTS_HOST__: boolean | undefined;
