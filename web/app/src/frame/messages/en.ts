// The iframe page's words at Guacamole's addresses, what a person
// of the application that framed it reads, by key as the app's catalogue (app/src/messages/en.ts)
// has them. They are a catalogue of their own because the iframe page never loads the app's entry
// chunk, where that catalogue is (vite.app.config.ts, `chunkWithout('frame', 'ds')`); the messages
// lint reads neither file as a component.

export const en = {
  'guacamole.opening': 'Opening…',
  'guacamole.no-token': 'This page opens a connection from an application that signs you in. Open it from that application.',
  'guacamole.sign-in-refused': 'The sign-in was refused, or its link was used already. Open the connection again from your application.',
  'guacamole.connections': 'Your connections',
  'guacamole.ended': 'The session has ended.',
  'guacamole.failed': 'The connection could not be opened: {why}',
  'guacamole.why.auth_failed': 'the target refused the sign-in: a password, key or answer was wrong, or none is set. If it goes on, ask an admin to check its password.',
  'guacamole.why.target_unreachable': 'the target can’t be reached: it may be off or still starting. Try again shortly.',
  'guacamole.why.host_key_mismatch': 'the target’s host key or certificate isn’t the one Salsa trusts for it, so Salsa sent it no password. Ask an admin to check it.',
  'guacamole.why.target_denied': 'Salsa won’t connect to this target’s address. Ask an admin to check it.',
  'guacamole.why.unknown_target': 'this sign-in may not use the connection any more. Open it again from your application.',
  'guacamole.why.busy': 'the server is busy. Try again shortly.',
  'guacamole.failed.code': 'it failed ({code}).',
  'guacamole.refused.none': 'This sign-in has no connection that could be opened. {why}',
  'guacamole.refused.group': 'The address names a connection group, and this sign-in has connections alone.',
  'guacamole.refused.type': 'The address names a client of the type “{type}”, and this sign-in has connections alone.',
  'guacamole.refused.source': 'The address names a connection of the data source “{source}”, and this sign-in’s are “json”.',
  'guacamole.refused.connection': 'The connection “{name}” was refused: {why}',
  'guacamole.refused.unknown': '“{name}” is not one of this sign-in’s connections.',
} as const;

export type FrameMessageKey = keyof typeof en;

/** The failures that share another's words. */
const SAME_AS: Readonly<Record<string, string>> = {
  certificate_mismatch: 'host_key_mismatch',
  not_found: 'unknown_target',
  forbidden: 'unknown_target',
  unauthenticated: 'unknown_target',
  at_capacity: 'busy',
  store_away: 'busy',
};

/** Why a connection didn't open, from its failure's code (`StatusDetail.error`): the words of
 * those a person can do something about, and any other named. The client's own words for a code
 * aren't in the app's build (`__SALSA_CLIENT_WORDS__`), and the app's are in its entry's chunk. */
export function why(code: string): string {
  const key = `guacamole.why.${Object.hasOwn(SAME_AS, code) ? SAME_AS[code] : code}`;
  return Object.hasOwn(en, key) ? t(key as FrameMessageKey) : t('guacamole.failed.code', { code });
}

/** The message `key`, with its `{name}` placeholders filled from `params`. */
export function t(key: FrameMessageKey, params: Readonly<Record<string, string>> = {}): string {
  return en[key].replace(/\{([a-z]+)\}/g, (whole, name: string) => params[name] ?? whole);
}
