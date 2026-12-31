// The words and rules of the admin's agents' pages, with no DOM: a
// pre-registration's client ID and redirect URIs, every person's agent of a hosted client, a
// setting's value and range, and a section's heading; and which mail server is in use, said after a
// save too.

import type { AdminClient, AdminClientGrant, AdminMail, SettingsKey, SettingsSection } from '@salsa/api';

import { t } from '../messages/index.ts';

/** A registered client's ID: as the server's rule for a name. */
export const CLIENT_ID = /^[a-z0-9][a-z0-9-]{0,62}$/;

/** The most redirect URIs a client has. */
export const MAX_REDIRECT_URIS = 10;

/** The redirect URIs typed, separated by spaces, commas or lines: each once, in order. */
export function urisOf(text: string): string[] {
  const out: string[] = [];
  for (const uri of text.split(/[\s,]+/)) {
    if (uri !== '' && !out.includes(uri)) out.push(uri);
  }
  return out;
}

/** A person's agent of a hosted client, as the table of people's agents lists it. */
export interface GrantRow {
  readonly client: AdminClient;
  readonly grant: AdminClientGrant;
}

/** Every client's grants, a row each, by client then oldest first. */
export function grantRows(clients: readonly AdminClient[]): GrantRow[] {
  return clients.flatMap((client) => client.grants.map((grant) => ({ client, grant })));
}

/** A setting's value in words: never a secret (the server sends none). */
export function settingText(key: SettingsKey): string {
  if (key.redacted && key.value === null) return t('settings.secret');
  const value = key.value;
  let text: string;
  if (value === null) text = t('settings.unset');
  else if (typeof value === 'boolean') text = t(value ? 'settings.true' : 'settings.false');
  else if (Array.isArray(value)) text = value.length === 0 ? t('settings.none') : value.join(', ');
  else text = String(value);
  return key.redacted ? t('settings.redacted', { value: text }) : text;
}

/** A budget's range, `MIN to MAX`, or empty. */
export function rangeText(key: SettingsKey): string {
  return key.min === null || key.max === null ? '' : t('settings.range.value', { min: key.min, max: key.max });
}

/** A section's heading: The server, `[table]`, or `[[table]] name` for a repeated table's entry. */
export function sectionTitle(section: SettingsSection): string {
  if (section.table === 'server') return t('settings.section.server');
  if (section.name !== null) return t('settings.section.entry', { table: section.table, name: section.name });
  return t('settings.section.table', { table: section.table });
}

/** The budgets' sections, which show a default and a range. */
export const BUDGETS: readonly string[] = ['limits', 'budget'];

/** Which mail server mail goes through: the config's `[smtp]`, which wins, else the app's. */
export function mailInUseText(mail: AdminMail): string {
  if (mail.config !== null) return t('mail.in-use.config', { server: `${mail.config.host}:${mail.config.port}` });
  if (mail.app !== null) return t('mail.in-use.app', { server: `${mail.app.settings.host}:${mail.app.settings.port}` });
  return t('mail.in-use.none');
}

/** What a save came to: in use from now on, or kept while the config's `[smtp]` wins. */
export function mailSavedText(mail: AdminMail): string {
  return mail.config !== null ? t('mail.saved.config', { server: `${mail.config.host}:${mail.config.port}` }) : t('mail.saved');
}
