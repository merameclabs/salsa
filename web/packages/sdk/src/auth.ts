// The agent file, the principal's key, and the JWTs it signs (the Python SDK's _auth.py).
//
// - **Which file** (`locate`): the argument, else a non-empty `$SALSA_AGENT_FILE`, else
//   `dev-agent.json` in the state directory: the argument, else a non-empty `$SALSA_STATE_DIR`,
//   else `salsa serve`'s default (`$XDG_STATE_HOME/salsa`, else `~/.local/state/salsa`), as
//   `salsa exec` finds it.
// - **The file** (`loadAgentFile`): JSON with exactly `url`, `principal`, `key_file` and an
//   optional `ca_file`; relative paths are the file's directory's. The key is a P-256 PKCS#8 PEM
//   file that no one else may read or write.
// - **Signatures:** ES256 by WebCrypto, whose ECDSA signature is the raw 64-byte `r‖s` JWS wants.
//
// Nothing here logs, and no message, error or inspection holds the key, a token or a proof.

import { closeSync, fstatSync, openSync, readFileSync, statSync } from 'node:fs';
import { isIPv4 } from 'node:net';
import path from 'node:path';
import { env } from 'node:process';

import { SalsaError, isObject } from './errors.ts';

export const AGENT_FILE_ENV = 'SALSA_AGENT_FILE';
export const STATE_DIR_ENV = 'SALSA_STATE_DIR';
export const DEV_AGENT_FILE = 'dev-agent.json';
export const ASSERTION_TYPE = 'urn:ietf:params:oauth:client-assertion-type:jwt-bearer';
const ASSERTION_LIFETIME_S = 60;
const AGENT_FILE_KEYS = ['url', 'principal', 'key_file', 'ca_file'];
const INSPECT = Symbol.for('nodejs.util.inspect.custom');

export function b64url(data: Uint8Array | string): string {
  return Buffer.from(data).toString('base64url');
}

/** 22 characters: 16 random bytes, base64url without padding, as the server makes them. */
export function newJti(): string {
  return b64url(crypto.getRandomValues(new Uint8Array(16)));
}

/** A proof's `ath`: the access token's SHA-256, base64url without padding. */
export async function ath(token: string): Promise<string> {
  return b64url(new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(token))));
}

/** The time of day in seconds: what Salsa holds a JWT's `iat` to. */
const now = (): number => Math.floor(Date.now() / 1000);

/** `salsa serve`'s default state directory. */
export function defaultStateDir(): string {
  const xdg = env.XDG_STATE_HOME;
  if (xdg) return path.join(xdg, 'salsa');
  const home = env.HOME;
  if (!home) throw new SalsaError('agent_file', 'neither XDG_STATE_HOME nor HOME is set');
  return path.join(home, '.local', 'state', 'salsa');
}

/** The agent file to read, and whether it is `--dev`'s `dev-agent.json`. */
export function locate(agentFile?: string, stateDir?: string): { path: string; dev: boolean } {
  if (agentFile !== undefined) return { path: agentFile, dev: false };
  const named = env[AGENT_FILE_ENV];
  if (named) return { path: named, dev: false };
  if (stateDir !== undefined) return { path: path.join(stateDir, DEV_AGENT_FILE), dev: true };
  const state = env[STATE_DIR_ENV];
  if (state) return { path: path.join(state, DEV_AGENT_FILE), dev: true };
  return { path: path.join(defaultStateDir(), DEV_AGENT_FILE), dev: true };
}

/** Where the server is: `url` is `https://AUTHORITY` and the path, without a trailing `/`. */
export interface Server {
  readonly url: string;
  readonly authority: string;
  readonly host: string;
  readonly port: number;
  readonly basePath: string;
}

/** `https://HOST[:PORT]`, with an optional path, and no query, fragment or userinfo. `http://` is
 * taken for this machine alone (`localhost`, or a loopback address), where the quick start serves
 * it: a token never crosses a network in the clear. Throws an `Error` saying what is wrong. */
export function parseServer(url: string): Server {
  const problem = `the server URL ${JSON.stringify(url)} must be https://HOST[:PORT], with an optional path (http:// only for this machine: localhost or 127.0.0.1)`;
  const scheme = /^(https?):\/\//.exec(url)?.[1];
  if (scheme === undefined) throw new Error(problem);
  const rest = url.slice(`${scheme}://`.length);
  if (/[?#@]/.test(rest)) throw new Error(problem);
  const authority = rest.split('/', 1)[0] ?? '';
  if (!authority) throw new Error(problem);
  const colon = authority.lastIndexOf(':');
  const ported = colon >= 0 && !authority.endsWith(']');
  let host = ported ? authority.slice(0, colon) : authority;
  const port = ported ? authority.slice(colon + 1) : scheme === 'https' ? '443' : '80';
  if (host.startsWith('[') && host.endsWith(']')) host = host.slice(1, -1);
  if (!/^\d+$/.test(port) || Number(port) <= 0 || Number(port) >= 65536) {
    throw new Error(`the server URL's port ${JSON.stringify(port)} isn't a number`);
  }
  if (!host) throw new Error(`the server URL has no host: ${JSON.stringify(authority)}`);
  if (scheme === 'http' && host !== 'localhost' && host !== '::1' && !(isIPv4(host) && host.startsWith('127.'))) throw new Error(problem);
  const basePath = rest.slice(authority.length).replace(/\/+$/, '');
  return { url: `${scheme}://${authority}${basePath}`, authority, host, port: Number(port), basePath };
}

/** A public P-256 key as a JWK: what a proof carries. */
export interface PublicJwk {
  readonly kty: 'EC';
  readonly crv: 'P-256';
  readonly x: string;
  readonly y: string;
}

/** A principal's P-256 private key (not extractable). Inspected, it shows only the public key's
 * thumbprint. */
export class Key {
  readonly #key: CryptoKey;
  readonly jwk: PublicJwk;
  readonly thumbprint: string;

  private constructor(key: CryptoKey, jwk: PublicJwk, thumbprint: string) {
    this.#key = key;
    this.jwk = jwk;
    this.thumbprint = thumbprint;
  }

  /** The key of a PKCS#8 PEM file's text. Throws a `TypeError` when it isn't a P-256 private key. */
  static async fromPem(pem: string): Promise<Key> {
    const body = /-----BEGIN PRIVATE KEY-----([\s\S]*?)-----END PRIVATE KEY-----/.exec(pem)?.[1];
    if (body === undefined) throw new TypeError("it isn't a PKCS#8 PEM file (-----BEGIN PRIVATE KEY-----)");
    const der = Buffer.from(body.replace(/\s+/g, ''), 'base64');
    const algorithm = { name: 'ECDSA', namedCurve: 'P-256' };
    let jwk: JsonWebKey;
    try {
      // Extractable only for as long as it takes to read its public half.
      const extractable = await crypto.subtle.importKey('pkcs8', der, algorithm, true, ['sign']);
      jwk = await crypto.subtle.exportKey('jwk', extractable);
    } catch {
      throw new TypeError("it isn't a P-256 private key");
    }
    if (jwk.kty !== 'EC' || jwk.crv !== 'P-256' || !jwk.x || !jwk.y || !jwk.d) throw new TypeError("it isn't a P-256 private key");
    const key = await crypto.subtle.importKey('jwk', jwk, algorithm, false, ['sign']);
    const pub: PublicJwk = { kty: 'EC', crv: 'P-256', x: jwk.x, y: jwk.y };
    // RFC 7638: the members in order, no spaces.
    const canonical = JSON.stringify({ crv: pub.crv, kty: pub.kty, x: pub.x, y: pub.y });
    const thumbprint = b64url(new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(canonical))));
    return new Key(key, pub, thumbprint);
  }

  [INSPECT](): string {
    return `Key(thumbprint=${this.thumbprint})`;
  }

  toJSON(): unknown {
    return { thumbprint: this.thumbprint };
  }

  /** A compact JWS, ES256, its signature the raw 64-byte `r‖s`. */
  async sign(header: object, claims: object): Promise<string> {
    const input = `${b64url(JSON.stringify(header))}.${b64url(JSON.stringify(claims))}`;
    const signature = await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, this.#key, new TextEncoder().encode(input));
    return `${input}.${b64url(new Uint8Array(signature))}`;
  }

  /** A client assertion for the token endpoint `endpoint`. */
  async assertion(principal: string, endpoint: string, at: number = now()): Promise<string> {
    return await this.sign(
      { alg: 'ES256', typ: 'JWT' },
      { iss: principal, sub: principal, aud: endpoint, iat: at, exp: at + ASSERTION_LIFETIME_S, jti: newJti() },
    );
  }

  /** A DPoP proof (RFC 9449) for one request: `htu` is `url` without its query or fragment, and
   * at a resource `ath` binds the access token. */
  async proof(method: string, url: string, token?: string, at: number = now()): Promise<string> {
    const htu = url.split('#', 1)[0]!.split('?', 1)[0]!;
    const claims: Record<string, unknown> = { jti: newJti(), htm: method.toUpperCase(), htu, iat: at };
    if (token !== undefined) claims.ath = await ath(token);
    return await this.sign({ typ: 'dpop+jwt', alg: 'ES256', jwk: this.jwk }, claims);
  }
}

/** The key in `file`, refusing a file with any group or other permission bit. */
export async function readKey(file: string): Promise<Key> {
  let pem: string;
  let fd: number | undefined;
  try {
    fd = openSync(file, 'r');
    const mode = fstatSync(fd).mode;
    if ((mode & 0o077) !== 0) {
      throw new SalsaError(
        'agent_file',
        `${file} is readable or writable by others (mode ${(mode & 0o777).toString(8).padStart(3, '0')}); run chmod 600 ${file}`,
      );
    }
    pem = readFileSync(fd, 'utf8');
  } catch (e) {
    if (e instanceof SalsaError) throw e;
    throw new SalsaError('agent_file', `reading ${file}: ${systemWords(e)}`);
  } finally {
    if (fd !== undefined) closeSync(fd);
  }
  try {
    return await Key.fromPem(pem);
  } catch (e) {
    throw new SalsaError('agent_file', `reading ${file}: ${(e as Error).message}`);
  }
}

/** An agent file, read and checked. Inspected, it leaves the key out. */
export interface AgentFile {
  readonly path: string;
  readonly server: Server;
  readonly principal: string;
  readonly keyFile: string;
  readonly caFile: string | null;
  readonly key: Key;
}

/** What a system call's error says, without its path (the message names the file already). */
function systemWords(e: unknown): string {
  const err = e as NodeJS.ErrnoException;
  if (err.code === 'ENOENT') return 'no such file';
  if (err.code === 'EACCES') return 'permission denied';
  if (err.code === 'EISDIR') return 'it is a directory';
  return err.code ?? String(err.message ?? e);
}

/** Reads the agent file `file` and its key; `url` overrides its `url`. */
export async function loadAgentFile(file: string, dev = false, url?: string): Promise<AgentFile> {
  const bad = (problem: string): SalsaError => {
    let message = `reading ${file}: ${problem}`;
    if (dev) {
      message +=
        '; is salsa serve --dev running with this state directory? Outside --dev, pass agentFile or set SALSA_AGENT_FILE';
    }
    return new SalsaError('agent_file', message);
  };
  let raw: string;
  try {
    raw = readFileSync(file, 'utf8');
  } catch (e) {
    throw bad(systemWords(e));
  }
  let doc: unknown;
  try {
    doc = JSON.parse(raw);
  } catch (e) {
    throw bad(`it isn't JSON (${(e as Error).message})`);
  }
  if (!isObject(doc)) throw bad("it isn't a JSON object");
  const unknown = Object.keys(doc).filter((k) => !AGENT_FILE_KEYS.includes(k)).sort();
  if (unknown.length > 0) {
    throw bad(`unknown field ${JSON.stringify(unknown[0])}, expected one of url, principal, key_file, ca_file`);
  }
  for (const name of ['url', 'principal', 'key_file']) {
    if (!(name in doc)) throw bad(`missing field ${JSON.stringify(name)}`);
    if (typeof doc[name] !== 'string') throw bad(`${name} isn't a string`);
  }
  const ca = doc.ca_file;
  if (ca !== undefined && ca !== null && typeof ca !== 'string') throw bad("ca_file isn't a string");
  let server: Server;
  try {
    server = parseServer(url ?? (doc.url as string));
  } catch (e) {
    throw bad((e as Error).message);
  }
  const base = path.dirname(file);
  const keyFile = path.resolve(base, doc.key_file as string);
  const caFile = typeof ca === 'string' ? path.resolve(base, ca) : null;
  if (caFile !== null) {
    let isFile = false;
    try {
      isFile = statSync(caFile).isFile();
    } catch {
      // No such file: said below.
    }
    if (!isFile) throw new SalsaError('agent_file', `reading ${caFile}: no such file`);
  }
  return { path: file, server, principal: doc.principal as string, keyFile, caFile, key: await readKey(keyFile) };
}
