// What a build of a page that bundles the client from its sources may define.

/**
 * Whether the client carries its English words for a session's errors (`ErrorDetail.message`'s,
 * session.ts's `MESSAGES`). Undefined, as in the package's own build and an embedder's page, it
 * does. Salsa's app, which says each failure in its own words from its code and the detail's fields,
 * defines it `false` (vite.app.config.ts), and its bundler leaves them out:
 * there, a message is its code.
 */
declare const __SALSA_CLIENT_WORDS__: boolean | undefined;
