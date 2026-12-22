// A host's backend in TypeScript on Node (checks/embed/packages.sh), against @salsa/api as its
// tarball installs it: type-checked strictly with Node's types and the package's own declarations
// (`skipLibCheck` off), then run on a stand-in for Salsa (`listTargets` below, given a `send` that
// answers as the server would and checks what it was sent).
//
// The backend calls Salsa as its service principal, with a DPoP-bound access token: every request
// carries `Authorization: DPoP TOKEN` and a fresh proof (RFC 9449) signed with the principal's key.
// @salsa/api makes the calls; the `fetch` it is given adds those two headers. The token comes from
// Salsa's token endpoint, as the Python SDK gets it (sdk/python/src/salsa_sdk/_http.py).

import { createHash, createPrivateKey, createPublicKey, type KeyObject, randomUUID, sign } from 'node:crypto';
import { type Api, ApiError, createApi, type Target } from '@salsa/api';

/** The service principal's key: its private half, which signs, and its public JWK, which each proof carries. */
export interface PrincipalKey {
  readonly privateKey: KeyObject;
  readonly jwk: { readonly kty: string; readonly crv: string; readonly x: string; readonly y: string };
}

/** The principal's key from its PEM file (`salsa principal keygen`: PKCS#8, P-256). */
export function principalKey(pem: string): PrincipalKey {
  const privateKey = createPrivateKey(pem);
  const { kty, crv, x, y } = createPublicKey(privateKey).export({ format: 'jwk' });
  if (kty !== 'EC' || crv !== 'P-256' || x === undefined || y === undefined) throw new Error('the key is not a P-256 key');
  return { privateKey, jwk: { kty, crv, x, y } };
}

const part = (value: object): string => Buffer.from(JSON.stringify(value)).toString('base64url');

/** A DPoP proof for one request: `htu` the URL without its query, `ath` the token's hash. */
export function proof(key: PrincipalKey, method: string, url: string, token: string): string {
  const { origin, pathname } = new URL(url);
  const claims = {
    jti: randomUUID(),
    htm: method.toUpperCase(),
    htu: origin + pathname,
    iat: Math.floor(Date.now() / 1000), // wall clock: a proof's iat is the time of day Salsa holds it to
    ath: createHash('sha256').update(token).digest('base64url'),
  };
  const input = `${part({ typ: 'dpop+jwt', alg: 'ES256', jwk: key.jwk })}.${part(claims)}`;
  // ES256 as JWS has it: the signature's r and s, 32 bytes each.
  const signature = sign('sha256', Buffer.from(input), { key: key.privateKey, dsaEncoding: 'ieee-p1363' });
  return `${input}.${signature.toString('base64url')}`;
}

/** A `fetch` that sends each request with the principal's token and a fresh proof, through `send`. */
export function dpopFetch(key: PrincipalKey, token: string, send: typeof fetch = fetch): typeof fetch {
  return (input, init) => {
    const url = input instanceof Request ? input.url : String(input);
    const headers = new Headers(init?.headers);
    headers.set('Authorization', `DPoP ${token}`);
    headers.set('DPoP', proof(key, init?.method ?? 'GET', url, token));
    return send(input, { ...init, headers });
  };
}

/** Salsa's API at `url` (`https://salsa.example.com/api/v1`), as the principal. */
export function salsa(url: string, key: PrincipalKey, token: string, send?: typeof fetch): Api {
  return createApi({ baseUrl: url, fetch: dpopFetch(key, token, send) });
}

/** The targets the principal may use whose names or hosts match `q`: every page of them. A
 * refusal is Salsa's error, with its code. */
export async function listTargets(api: Api, q: string): Promise<Target[]> {
  const targets: Target[] = [];
  let cursor: string | undefined;
  do {
    const page = await api.targetList(cursor === undefined ? { q, limit: 50 } : { q, limit: 50, cursor });
    targets.push(...page.items);
    cursor = page.next_cursor ?? undefined;
  } while (cursor !== undefined);
  return targets;
}

/** What a host hands its page for a refusal: Salsa's status and code. */
export function refusal(e: unknown): { status: number; code: string } {
  if (e instanceof ApiError) return { status: e.status, code: e.code };
  throw e;
}
