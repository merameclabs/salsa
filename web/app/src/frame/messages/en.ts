// The iframe page's words: the one line it shows over a session that is connecting, has ended or
// never opened (`frame.*`), and its words at Guacamole's addresses, what a person
// of the application that framed it reads, by key as the app's catalogue (app/src/messages/en.ts)
// has them. They are a catalogue of their own because the iframe page never loads the app's entry
// chunk, where that catalogue is (vite.app.config.ts, `chunkWithout('frame', 'ds')`); the messages
// lint reads neither file as a component.

export const en = {
  'frame.connecting': 'Connecting…',
  'frame.reconnecting': 'Reconnecting…',
  'frame.ended': 'This session ended.',
  'frame.failed': 'Couldn’t connect: {why}',
  'frame.reconnect': 'Reopen',
  'frame.retry': 'Try again',
  'frame.why.unavailable': 'it isn’t available to this page.',
  'guacamole.opening': 'Opening…',
  'guacamole.no-token': 'Open this connection from your application: it signs you in.',
  'guacamole.sign-in-refused': 'The sign-in was refused, or its link was used already. Open the connection again from your application.',
  'guacamole.connections': 'Your connections',
  'guacamole.why.auth_failed': 'the target refused the sign-in: a password, key or answer was wrong, or none is set. If it goes on, ask an admin to check its password.',
  'guacamole.why.target_unreachable': 'the target can’t be reached: it may be off or still starting. Try again shortly.',
  'guacamole.why.host_key_mismatch': 'the target’s host key or certificate isn’t the one Salsa trusts for it, so Salsa sent it no password. Ask an admin to check it.',
  'guacamole.why.target_denied': 'Salsa won’t connect to this target’s address. Ask an admin to check it.',
  'guacamole.why.unknown_target': 'this sign-in may not use the connection any more. Open it again from your application.',
  'guacamole.why.busy': 'the server is busy. Try again shortly.',
  'guacamole.failed.code': 'it failed ({code}).',
  'guacamole.refused.none': 'None of your connections could be opened. {why}',
  'guacamole.refused.group': 'The address names a connection group, and this sign-in has connections alone.',
  'guacamole.refused.type': 'The address names a client of the type “{type}”, and this sign-in has connections alone.',
  'guacamole.refused.source': 'The address names a connection of the data source “{source}”, and this sign-in’s are “json”.',
  'guacamole.refused.connection': 'The connection “{name}” was refused: {why}',
  'guacamole.refused.unknown': '“{name}” isn’t one of your connections.',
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

/** The same for a session a host's page opened in the frame: there is no sign-in of the person's
 * to speak of, so a target the host's backend may not open (or doesn't know) is only unavailable. */
export function whyFramed(code: string): string {
  const same = Object.hasOwn(SAME_AS, code) ? SAME_AS[code] : code;
  return same === 'unknown_target' ? t('frame.why.unavailable') : why(code);
}

/** The message `key`, with its `{name}` placeholders filled from `params`. */
export function t(key: FrameMessageKey, params: Readonly<Record<string, string>> = {}): string {
  return en[key].replace(/\{([a-z]+)\}/g, (whole, name: string) => params[name] ?? whole);
}
