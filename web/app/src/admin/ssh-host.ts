// What a host's sshd needs to take Salsa's certificates, as an ssh target's form
// shows it (ssh-host-setup.tsx), and as docs/homelab.md and the operator's guide have it.

/** The file of Salsa's SSH user CA on the host. */
export const CA_FILE = '/etc/ssh/salsa_user_ca.pub';
/** The directory of each account's principals on the host, a file for each account. */
export const PRINCIPALS = '/etc/ssh/principals';
/** The `sshd_config` lines that name them, each a directive and its file: `%u` is the account
 * signed in to. */
export const SSHD_LINES = [
  ['TrustedUserCAKeys', CA_FILE],
  ['AuthorizedPrincipalsFile', `${PRINCIPALS}/%u`],
]
  .map((words) => words.join(' '))
  .join('\n');

/** A target's certificate principal, `NAME/USER` (AdminTarget's `principal`), from its form's
 * name and user; null until it has both. */
export function principalOf(name: string, user: string): string | null {
  return name !== '' && user !== '' ? `${name}/${user}` : null;
}
