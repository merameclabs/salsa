// The audit log's filters, with no DOM (Live sessions and the audit log): the URL's query as a filter and back, and a
// filter as `audit_list`'s and `audit_export`'s query. From and To are the person's local days,
// as Recordings' are: `since` is the local midnight that starts From, and `until` the one that
// ends To.

import type { AuditListQuery } from '@salsa/api';

import { NO_FILTER, listQuery } from './recordings.ts';

/** The audit log's filters, as the URL holds them: each a string, or null when not given. */
export interface AuditFilter {
  /** What: an action (`session.ended`), or a family of them (`session`, `session.` or `session.*`). */
  readonly action: string | null;
  /** Who: a principal's id, or a user's email. */
  readonly actor: string | null;
  readonly subject: string | null;
  readonly from: string | null;
  readonly to: string | null;
}

/** The filter's members, in the URL's order. */
export const AUDIT_KEYS = ['action', 'actor', 'subject', 'from', 'to'] as const;

/** No filter. */
export const NO_AUDIT_FILTER: AuditFilter = { action: null, actor: null, subject: null, from: null, to: null };

/** The filter a URL's query holds: an empty value is no filter. */
export function auditFilterOf(query: URLSearchParams): AuditFilter {
  const get = (name: string) => {
    const value = query.get(name);
    return value === null || value === '' ? null : value;
  };
  return { action: get('action'), actor: get('actor'), subject: get('subject'), from: get('from'), to: get('to') };
}

/** A filter as a URL's query, without `?`: '' for none. */
export function auditFilterQuery(filter: AuditFilter): string {
  const query = new URLSearchParams();
  for (const key of AUDIT_KEYS) {
    const value = filter[key];
    if (value !== null) query.set(key, value);
  }
  return query.toString();
}

/** `audit_list`'s query for a filter (`audit_export` takes the same, without a page): the text
 * filters as they are, and From and To as instants. */
export function auditQuery(filter: AuditFilter): Omit<AuditListQuery, 'limit' | 'cursor'> {
  const query: { -readonly [K in keyof AuditListQuery]: AuditListQuery[K] } = {};
  if (filter.action !== null) query.action = filter.action;
  if (filter.actor !== null) query.actor = filter.actor;
  if (filter.subject !== null) query.subject = filter.subject;
  const days = listQuery({ ...NO_FILTER, from: filter.from, to: filter.to });
  if (days.since !== undefined) query.since = days.since;
  if (days.until !== undefined) query.until = days.until;
  return query;
}

/** Whether the filter's To day comes before its From day (the server would refuse it). */
export function auditBackwards(filter: AuditFilter): boolean {
  const query = auditQuery(filter);
  return query.since !== undefined && query.until !== undefined && Date.parse(query.until) <= Date.parse(query.since);
}

/** One member of an entry's detail, as the list shows it. */
export interface DetailPart {
  readonly key: string;
  /** The value as text: a string as it is, anything else as JSON; a principal's id the entry's
   * `names` knows as who that is. */
  readonly text: string;
  /** The principal's id `text` stands for, when it is a name. */
  readonly id: string | null;
}

/** An entry's detail as its members in order, nulls left out. Its `owner` (a session's, a skill's:
 * a principal's id) is shown as who the entry's `names` says that is, as the Who column shows the
 * actor. No other member is: a target may be named as an id is. */
export function detailParts(detail: Readonly<Record<string, unknown>>, names: Readonly<Record<string, unknown>> = {}): readonly DetailPart[] {
  return Object.entries(detail)
    .filter(([, value]) => value !== null && value !== undefined)
    .map(([key, value]) => {
      if (typeof value !== 'string') return { key, text: JSON.stringify(value), id: null };
      const name = key === 'owner' && Object.hasOwn(names, value) ? names[value] : undefined;
      return typeof name === 'string' && name !== '' ? { key, text: name, id: value } : { key, text: value, id: null };
    });
}
