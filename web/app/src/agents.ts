// A service principal's files (Agents' access), with no DOM: the agent file the app offers to save beside
// the key, the key as PKCS#8 PEM, and their names. The key is made in the browser with WebCrypto
// (`makeKey`), and only its public half is sent; the private key stays in the page's memory until
// the person has saved it, and is never written to storage, a URL or the console.

/** A P-256 public key as `PrincipalSettings.jwk` has it: exactly `kty`, `crv`, `x` and `y`. */
export interface PublicJwk {
  readonly kty: 'EC';
  readonly crv: 'P-256';
  readonly x: string;
  readonly y: string;
}

/** A new principal's key: its public JWK, and its private key as PKCS#8 PEM. */
export interface MadeKey {
  readonly jwk: PublicJwk;
  readonly pem: string;
}

/**
 * The server's URL as an agent file names it, `https://HOST:PORT` (salsa needs the port), from the
 * page's location: `https://localhost:8446` stays, `https://salsa.example` gets `:443`.
 */
export function serverUrl(location: { readonly protocol: string; readonly hostname: string; readonly port: string }): string {
  const host = location.hostname.includes(':') && !location.hostname.startsWith('[') ? `[${location.hostname}]` : location.hostname;
  return `${location.protocol}//${host}:${location.port === '' ? '443' : location.port}`;
}

/** The files' names: `NAME-agent.json` and `NAME-key.pem`, side by side. */
export function fileNames(name: string): { readonly agent: string; readonly key: string } {
  return { agent: `${name}-agent.json`, key: `${name}-key.pem` };
}

/**
 * The agent file (`salsa exec --agent-file`): exactly `url`, `principal` and `key_file`,
 * and `ca_file` when the person named one (a server whose certificate isn't from a public CA).
 * Relative paths are the file's directory's, so the key is found beside it.
 */
export function agentFile(url: string, name: string, caFile: string): string {
  const file: Record<string, string> = { url, principal: name, key_file: fileNames(name).key };
  const ca = caFile.trim();
  if (ca !== '') file['ca_file'] = ca;
  return `${JSON.stringify(file, null, 2)}\n`;
}

/** The PEM label of a PKCS#8 private key (data, not words for people). */
const PKCS8 = ['PRIVATE', 'KEY'].join(' ');

/** DER bytes as PEM: base64 in lines of 64, between the label's lines. */
export function pem(der: Uint8Array, label = PKCS8): string {
  let binary = '';
  for (const byte of der) binary += String.fromCharCode(byte);
  const lines = btoa(binary).match(/.{1,64}/g) ?? [];
  return `-----BEGIN ${label}-----\n${lines.join('\n')}\n-----END ${label}-----\n`;
}

/** The public members of a JWK WebCrypto exported, which must be a P-256 key. */
export function publicJwk(jwk: JsonWebKey): PublicJwk {
  if (jwk.kty !== 'EC' || jwk.crv !== 'P-256' || typeof jwk.x !== 'string' || typeof jwk.y !== 'string') {
    throw new Error('the browser made a key that is not a P-256 key');
  }
  return { kty: 'EC', crv: 'P-256', x: jwk.x, y: jwk.y };
}

/** A new P-256 key, made by the browser: its public JWK, and its private key as PEM. */
export async function makeKey(subtle: SubtleCrypto = crypto.subtle): Promise<MadeKey> {
  const pair = await subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const jwk = publicJwk(await subtle.exportKey('jwk', pair.publicKey));
  const der = new Uint8Array(await subtle.exportKey('pkcs8', pair.privateKey));
  return { jwk, pem: pem(der) };
}

/** Roles as a person types them: separated by spaces or commas, each once, in order. */
/** Whether a field error is one role's (`/roles/N`: its pattern or length), not the list's. */
export function roleInvalid(pointer: string): boolean {
  return /^\/roles\/\d+$/.test(pointer);
}

export function rolesOf(text: string): string[] {
  return [...new Set(text.split(/[\s,]+/).filter((role) => role !== ''))];
}
