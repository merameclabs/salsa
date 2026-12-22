// Guacamole's addresses, as the iframe page reads them at /guacamole/:
// an application that framed Guacamole, and signs its users in with Guacamole's encrypted JSON,
// points its frame at `BASE/#/client/ID?token=TOKEN`, or `BASE/#/?token=TOKEN` (`data=BLOB` in
// place of the token, as Guacamole's page takes one too). ID is Guacamole's `ClientIdentifier`:
// the base64 of the connection's identifier (the JSON's name for it), its type (`c`, a
// connection) and its data source (`json`), NUL-separated. No DOM: what the page does with them is
// guacamole.ts's.

/** What the address names: the connection (Guacamole's client ID, as given) and the credential. */
export interface GuacamoleAddress {
  readonly client: string | null;
  readonly token: string | null;
  readonly data: string | null;
}

/** The address `location` names: its parameters from the query after the hash, as Guacamole's
 * page reads them, or from the page's own query. */
export function guacamoleAddress(location: { readonly search: string; readonly hash: string }): GuacamoleAddress {
  const hash = location.hash.replace(/^#/, '');
  const at = hash.indexOf('?');
  const route = at < 0 ? hash : hash.slice(0, at);
  const inHash = new URLSearchParams(at < 0 ? '' : hash.slice(at + 1));
  const inQuery = new URLSearchParams(location.search);
  const param = (name: string) => inHash.get(name) || inQuery.get(name) || null;
  const client = /^\/client\/([^/]+)\/?$/.exec(route)?.[1];
  let id: string | null = null;
  if (client !== undefined) {
    try {
      id = decodeURIComponent(client);
    } catch {
      id = client;
    }
  }
  return { client: id, token: param('token'), data: param('data') };
}

/** The address the page leaves in the browser's, of the page at `href`: the same route, without the
 * credential, which a history, a reload or a shared link would otherwise carry. The page's own
 * query loses its `token` and `data` too, since the page reads them there as well. */
export function withoutCredential(address: GuacamoleAddress, href: string): string {
  const url = new URL(href);
  url.searchParams.delete('token');
  url.searchParams.delete('data');
  url.hash = address.client === null ? '#/' : `#/client/${encodeURIComponent(address.client)}`;
  return url.href;
}

/** A Guacamole client ID, decoded: the identifier, its type and its data source. A string that
 * isn't base64 is read as the identifier itself, as Guacamole's page reads it. */
export function clientIdentifier(id: string): { readonly name: string; readonly type: string; readonly dataSource: string } {
  let binary: string;
  try {
    binary = atob(id);
  } catch {
    return { name: id, type: 'c', dataSource: 'json' };
  }
  let text = binary;
  try {
    text = new TextDecoder('utf-8', { fatal: true }).decode(Uint8Array.from(binary, (c) => c.charCodeAt(0)));
  } catch {
    // Not UTF-8: Guacamole's own `atob`, byte for character.
  }
  const [name = '', type = '', dataSource = ''] = text.split('\0');
  return { name, type, dataSource };
}

/** A connection of the sign-in's: its target, and the kind the target is. */
export interface Connection {
  readonly target: string;
  readonly kind: 'ssh' | 'vnc' | 'rdp';
}

/** Why the page opens nothing: a message of the catalogue, and its params. */
export interface Refusal {
  readonly key:
    | 'guacamole.refused.none'
    | 'guacamole.refused.group'
    | 'guacamole.refused.type'
    | 'guacamole.refused.source'
    | 'guacamole.refused.connection'
    | 'guacamole.refused.unknown';
  readonly params: Readonly<Record<string, string>>;
}

/** What the page shows: a connection opened, the list of several, or why it opens nothing. */
export type Choice = { readonly open: string } | { readonly list: readonly string[] } | { readonly refused: Refusal };

/** What the page shows for the client ID `client` (or none) of a sign-in with `connections`, by
 * name, and `refused`, the connections Salsa refused at the sign-in with why, when the page knows
 * them (it posted the blob itself). With no ID, one connection opens and several are listed, as
 * at the top level; an ID that names none of the sign-in's connections is refused, with why. */
export function choose(
  client: string | null,
  connections: Readonly<Record<string, Connection>>,
  refused: Readonly<Record<string, string>> = {},
): Choice {
  const names = Object.keys(connections).sort();
  if (client === null) {
    if (names.length === 1) return { open: names[0]! };
    if (names.length > 1) return { list: names };
    const why = Object.entries(refused).map(([name, reason]) => `${name}: ${reason}`);
    return { refused: { key: 'guacamole.refused.none', params: { why: why.join('; ') } } };
  }
  const { name, type, dataSource } = clientIdentifier(client);
  if (type === 'g') return { refused: { key: 'guacamole.refused.group', params: {} } };
  if (type !== 'c') return { refused: { key: 'guacamole.refused.type', params: { type } } };
  if (dataSource !== 'json') return { refused: { key: 'guacamole.refused.source', params: { source: dataSource } } };
  if (Object.hasOwn(connections, name)) return { open: name };
  if (Object.hasOwn(refused, name)) return { refused: { key: 'guacamole.refused.connection', params: { name, why: refused[name]! } } };
  return { refused: { key: 'guacamole.refused.unknown', params: { name } } };
}
