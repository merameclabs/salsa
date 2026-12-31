// What the admin's views share: the status line a save or a delete leaves
// for the list, a target's address as the table shows it, a list's rows read again, an error's
// fields, the port a kind's hosts listen on, and the fields a Proxmox console's terminal has none of.

import type { AdminTarget } from '@salsa/api';

import { t } from '../messages/index.ts';
import type { Values } from './schema-form.ts';

let flash: string | null = null;

/** Leaves `text` for the list's status line, which shows it once. */
export function setFlash(text: string): void {
  flash = text;
}

/** The status line's text a save or a delete left, once. */
export function takeFlash(): string {
  const text = flash ?? '';
  flash = null;
  return text;
}

let testOnOpen: string | null = null;

/** Asks the page of the target `name`, opened next, to test its connection as it opens (Save and
 * test, from a new target's form). */
export function setTestOnOpen(name: string): void {
  testOnOpen = name;
}

/** Whether the page of `name` was asked to test as it opens: once. */
export function takeTestOnOpen(name: string): boolean {
  const asked = testOnOpen === name;
  testOnOpen = null;
  return asked;
}

/** A target's address: `host:port` (an IPv6 address in brackets), or its URL without the query. */
export function addressOf(target: AdminTarget): string {
  const address = target.settings.address;
  // An ssh target through a client target's client names that target.
  if (address.type === 'client') return 'computer' in address ? t('admin.address.client.of', { computer: address.computer }) : t('admin.address.client');
  if (address.type === 'tcp') return `${address.host.includes(':') ? `[${address.host}]` : address.host}:${address.port}`;
  return address.url.split('?', 1)[0] ?? address.url;
}

/** A row of the Connections page: a target as last read, `gone` once a read shows it was deleted. */
export type Shown = AdminTarget & { readonly gone?: true };

/** `items` as `fresh` (the list read again, in the same order, from its start at least as far as
 * the last row of `items`) has them, with no row moved, added or dropped: a row `fresh` has is taken
 * whole from it, and one it lacks is `gone` when the read got past it (its name sorts before the
 * read's last, or `complete`: `fresh` is the whole list). Names are ASCII
 * (`^[a-z0-9][a-z0-9-]{0,62}$`), so JS's order of them is the server's. A row the read didn't reach
 * (only when `fresh` stops short of `items`' last) is kept as it was. `items` itself when nothing
 * changed. */
export function refreshed(items: readonly Shown[], fresh: readonly AdminTarget[], complete: boolean): readonly Shown[] {
  const byName = new Map(fresh.map((target) => [target.settings.name, target]));
  const last = fresh.at(-1)?.settings.name;
  const passed = (name: string) => complete || (last !== undefined && name < last);
  let changed = false;
  const merged = items.map((target): Shown => {
    const now = byName.get(target.settings.name);
    if (now !== undefined) {
      if (target.gone !== true && JSON.stringify(now) === JSON.stringify(target)) return target;
      changed = true;
      return now;
    }
    if (target.gone === true || !passed(target.settings.name)) return target;
    changed = true;
    return { ...target, gone: true };
  });
  return changed ? merged : items;
}

/** A list read through `page` (its first page with no cursor, then each after its cursor) from its
 * start until it passes `until` (the last row shown, by `key`; `null`: to its end), so that every row
 * shown is either in it or was deleted, however many were added before it meanwhile; `complete` when
 * it is the whole list, `next` the cursor after it. */
export async function readUntil<T = AdminTarget>(
  page: (cursor: string | undefined) => Promise<{ readonly items: readonly T[]; readonly next_cursor: string | null }>,
  until: string | null,
  key: (item: T) => string = (item) => (item as AdminTarget).settings.name,
): Promise<{ readonly items: readonly T[]; readonly complete: boolean; readonly next: string | null }> {
  const items: T[] = [];
  let cursor: string | undefined;
  for (;;) {
    const read = await page(cursor);
    items.push(...read.items);
    const last = items.at(-1);
    if (read.next_cursor === null || (until !== null && last !== undefined && key(last) >= until)) return { items, complete: read.next_cursor === null, next: read.next_cursor };
    cursor = read.next_cursor;
  }
}

const PORTS: Readonly<Record<string, string>> = { ssh: '22', vnc: '5900', rdp: '3389' };

/** The form's values with the port its kind's hosts listen on, where the port is empty or is still
 * the one of the kind it was (`was`: none for a new form). */
export function withPort(values: Values, was?: string): Values {
  const port = values['/address/port'] ?? '';
  if (port !== '' && port !== PORTS[was ?? '']) return values;
  return { ...values, '/address/port': PORTS[values['/kind'] ?? ''] ?? port };
}

/**
 * A Proxmox console's terminal (an ssh target trusting no host, `host_trust` `none`) has no SSH
 * account: the form draws none of these fields for it, and sends these values, which the server
 * takes for one (no user or password secret, the form's `defaults` for its sessions and sudo, no
 * file transfers). Null for any other target, whose fields are its own.
 */
export function consoleFields(values: Values, defaults: Values): Values | null {
  if (values['/kind'] !== 'ssh' || values['/host_trust/type'] !== 'none') return null;
  const of = (pointer: string) => defaults[pointer] ?? '';
  return { '/user': '', '/password_ref': '', '/max_sessions': of('/max_sessions'), '/sudo_path': of('/sudo_path'), '/files': 'off' };
}
