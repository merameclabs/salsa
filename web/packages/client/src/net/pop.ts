// Proof of possession: the page's P-256 key, its public JWK and RFC 7638
// thumbprint, and the PoP input it signs when the edge sends `Challenge`. The private key is
// made non-extractable, kept in memory only, and never stored.

/** The public key as the edge takes it: exactly these four members. */
export interface PopJwk {
  kty: 'EC';
  crv: 'P-256';
  x: string;
  y: string;
}

const ALGORITHM = { name: 'ECDSA', namedCurve: 'P-256' } as const;
const SIGNATURE = { name: 'ECDSA', hash: 'SHA-256' } as const;

/** The page's key pair: the private half can sign but can't be exported. */
export function generatePopKey(): Promise<CryptoKeyPair> {
  return crypto.subtle.generateKey(ALGORITHM, false, ['sign', 'verify']);
}

export function base64url(bytes: Uint8Array): string {
  let binary = '';
  for (const b of bytes) binary += String.fromCharCode(b);
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

export function fromBase64url(text: string): Uint8Array<ArrayBuffer> {
  const binary = atob(text.replace(/-/g, '+').replace(/_/g, '/'));
  return Uint8Array.from(binary, (c) => c.charCodeAt(0));
}

async function sha256(text: string): Promise<Uint8Array> {
  return new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text)));
}

/** The public key's JWK, without WebCrypto's `ext` and `key_ops`. */
export async function publicJwk(key: CryptoKey): Promise<PopJwk> {
  const { x, y } = await crypto.subtle.exportKey('jwk', key);
  if (x === undefined || y === undefined) throw new Error('not an EC public key');
  return { kty: 'EC', crv: 'P-256', x, y };
}

/** RFC 7638: base64url(SHA-256 of the required members in lexical order, no whitespace). */
export async function thumbprint(jwk: PopJwk): Promise<string> {
  return base64url(await sha256(JSON.stringify({ crv: jwk.crv, kty: jwk.kty, x: jwk.x, y: jwk.y })));
}

/** The PoP input: the version line, the nonce, the ticket's SHA-256, the edge id and the
 * transport, one per line, with no newline at the end. */
export async function popInput(nonce: Uint8Array, ticket: string, edge: string, transport: string): Promise<string> {
  return ['salsa-pop-v1', base64url(nonce), base64url(await sha256(ticket)), edge, transport].join('\n');
}

/** The `Proof` signature: ECDSA P-256 with SHA-256, 64 bytes r ‖ s. */
export async function signPop(key: CryptoKey, input: string): Promise<Uint8Array<ArrayBuffer>> {
  return new Uint8Array(await crypto.subtle.sign(SIGNATURE, key, new TextEncoder().encode(input)));
}

/** Whether `signature` is `jwk`'s over `input`, as the edge checks it. */
export async function verifyPop(jwk: PopJwk, input: string, signature: Uint8Array<ArrayBuffer>): Promise<boolean> {
  const key = await crypto.subtle.importKey('jwk', { ...jwk }, ALGORITHM, false, ['verify']);
  try {
    return await crypto.subtle.verify(SIGNATURE, key, signature, new TextEncoder().encode(input));
  } catch {
    return false;
  }
}
