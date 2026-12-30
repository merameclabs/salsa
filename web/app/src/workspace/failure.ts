// Why a session failed, in a person's words: its code (`StatusDetail.error`, the element's
// `salsa-error`) as a sentence that says what happened and what to do. An admin's own words name
// where they mend it (its connection under Connections); everyone else's say whom to ask.
//
// Every code a session's failure can carry is in `FAILURES`, and has words (failure.test.ts pins
// the list against the SWP spec's and the adapters'). A code the app doesn't know yet still reads
// `session.error.other`, with the code.

import { has, t } from '../messages/index.ts';

/** The codes that share another's words: the protocol's own faults (the SWP's decode errors, a
 * refused attachment no person can cause) say the page and the server didn't understand each other. */
const SAME_AS: Readonly<Record<string, string>> = {
  not_found: 'unknown_target',
  ticket_invalid: 'ticket_source',
  trusted_types: 'assets_failed',
  error: 'internal',
  session_limit: 'protocol',
  ticket_mismatch: 'protocol',
  ticket_used: 'protocol',
  missing_field: 'protocol',
  truncated: 'protocol',
  reserved_flags: 'protocol',
  frame_too_large: 'protocol',
  message_too_large: 'protocol',
  unknown_message_type: 'protocol',
  duplicate_field: 'protocol',
  invalid_utf8: 'protocol',
  invalid_value: 'protocol',
};

/** Every code a session's failure can carry: an `Open`, `Join` or `Resume` refused, a `Closed`
 * reason, a refused handshake, an adapter's `FailCode`, and the client's and the app's own. */
export const FAILURES: readonly string[] = [
  // The launch (tickets.ts) and the client's own.
  'unknown_target',
  'unknown_session',
  'unauthenticated',
  'forbidden',
  'not_found',
  'busy',
  'store_away',
  'launch_failed',
  'step_up_required',
  'ticket_refused',
  'ticket_source',
  'ticket_invalid',
  'trusted_types',
  'assets_failed',
  'wrong_kind',
  'connection_lost',
  'unsupported_version',
  // An attachment refused (SWP §7a), and the adapters' (salsa-ipc's `FailCode`).
  'unknown_viewer',
  'session_limit',
  'ticket_mismatch',
  'ticket_used',
  'missing_field',
  'target_unreachable',
  'target_denied',
  'auth_failed',
  'auth_timeout',
  'host_key_mismatch',
  'certificate_mismatch',
  'target_unsupported',
  'target_protocol',
  'recording_failed',
  'at_capacity',
  'egress_unsupported',
  'lean_session',
  'gateway_fenced',
  'internal',
  // A `Closed` reason.
  'adapter_failed',
  'target_closed',
  'signed_in_elsewhere',
  'display_failed',
  'display_lost',
  'revoked',
  'access_revoked',
  'target_removed',
  'ended_by_admin',
  'store_lost',
  'node_lost',
  'error',
  // The SWP's decode errors (§8).
  'truncated',
  'reserved_flags',
  'frame_too_large',
  'message_too_large',
  'unknown_message_type',
  'duplicate_field',
  'invalid_utf8',
  'invalid_value',
];

/** The failures a Reopen can only meet again: the person may not use the target (an admin took
 * their access away, or their account), or it is gone. Their end offers Targets in its place, and
 * keeps the screen the session last showed, which a Reopen would clear. Every other cause (a
 * network drop, the host's restart, a busy server) may pass, and keeps Reopen. */
const FOR_GOOD: ReadonlySet<string> = new Set(['revoked', 'access_revoked', 'target_removed', 'unknown_target', 'not_found', 'forbidden']);

/** Whether a session that failed with `code` (null: it closed) may open again by a Reopen. */
export function reopens(code: string | null): boolean {
  return code === null || !FOR_GOOD.has(code);
}

/** Why a target is unsupported, when its failure names it (the `salsa-error`'s `unsupported`):
 * `legacy` (a lean session's RDP host draws without the graphics pipeline) or `drawing` (the host
 * draws with something Salsa doesn't show yet). */
export type Unsupported = 'legacy' | 'drawing';

/** Why an RDS broker's redirect wasn't followed: the `salsa-error`'s `redirect`, which
 * @salsa/client keeps only with the code it is said with. */
export type Redirect = 'no_session_hosts' | 'unnamed_session_host' | 'unlisted_session_host' | 'session_host_pin' | 'redirected_again';

/** Why a Proxmox console didn't open: the `salsa-error`'s `proxmox`, which @salsa/client keeps
 * only with the code it is said with. */
export type Proxmox = 'proxmox_not_running' | 'proxmox_refused' | 'proxmox_token';

/** Whether `why` is one of a Proxmox console's. */
export function isProxmox(why: string | null): why is Proxmox {
  return why === 'proxmox_not_running' || why === 'proxmox_refused' || why === 'proxmox_token';
}

/** Why a target failed as it did, when its failure names it: why it is unsupported, that it
 * waits for an admin (`waiting`) or its Salsa client isn't connected (`offline`), its redirect's or
 * its Proxmox console's. */
export type Why = Unsupported | 'waiting' | 'offline' | Redirect | Proxmox;

/** The failure's why, from its `salsa-error`'s fields (@salsa/client keeps each only with the code
 * it is said with): its redirect's or its Proxmox console's, else why its target is unsupported or
 * can't be reached. Never its message, whose words the app's build leaves out. */
export function whyIn(detail: {
  readonly redirect?: Redirect;
  readonly proxmox?: Proxmox;
  readonly unsupported?: Unsupported;
  readonly unreachable?: 'waiting' | 'offline';
}): Why | null {
  return detail.redirect ?? detail.proxmox ?? detail.unsupported ?? detail.unreachable ?? null;
}

/** The words for a session's failure `code`, an admin's (`admin`) or anyone else's; an admin's
 * name the certificate the target `presented`, when it is known, for them to pin; a
 * `target_unsupported`'s say `why` the target is unsupported, when that is known, not what a
 * sign-in needs; a `target_unreachable`'s that it waits for an admin or its client is offline, not a dial's causes; and a
 * Proxmox console's say what Proxmox refused, not what a dial or a sign-in does. */
export function failureText(code: string, admin: boolean, presented: string | null = null, why: Why | null = null): string {
  // A Proxmox console's why is its own words, whatever its code.
  const proxmox = isProxmox(why);
  // A redirect's why is its own words, whatever its code: never the target's (the broker's).
  const redirect = why !== null && !proxmox && why !== 'legacy' && why !== 'drawing' && why !== 'waiting' && why !== 'offline';
  const named = redirect
    ? `redirect.${why}`
    : proxmox
      ? why
      : (code === 'target_unsupported' && (why === 'legacy' || why === 'drawing')) || (code === 'target_unreachable' && (why === 'waiting' || why === 'offline'))
        ? `${code}.${why}`
        : code;
  const words = Object.hasOwn(SAME_AS, named) ? (SAME_AS[named] as string) : named;
  if (admin && presented !== null && words === 'certificate_mismatch') {
    return t('session.error.certificate_mismatch.admin.presented', { sha256: presented });
  }
  const admins = `session.error.${words}.admin`;
  const everyones = `session.error.${words}`;
  if (admin && has(admins)) return t(admins);
  // Anyone else is told whom to ask, in one sentence for every redirect's cause.
  if (redirect) return t('session.error.redirect');
  if (words !== 'other' && has(everyones)) return t(everyones);
  return t('session.error.other', { code });
}
