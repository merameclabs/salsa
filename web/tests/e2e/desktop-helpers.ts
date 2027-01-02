// Helpers for the desktop specs: each test that types, clicks or compares pixels starts
// its own `salsa-dev testenv vnc`, and adds its own uniquely named vnc target to the server it
// uses, with `salsa target add --kind vnc --state-dir STATE` (the server reads the inventory per
// request); it removes the target and stops the testenv at the end. X tools run on the testenv's
// display, without the session's Wayland variables (x11vnc refuses them, F1) or XAUTHORITY.
//
// RDP desktops are the same, with `salsa-dev testenv rdp` (FreeRDP's shadow server on
// the Xvfb desktop), an rdp target with the testenv's user and certificate pin, and its password
// in the vault (`salsa secret set`).
//
// The keyboard and the clipboard: `xGet` reads a testenv's X selections with xclip;
// `xtermCell` finds a character cell of the testenv's xterm, to select a word with the mouse;
// `grantClipboard` gives a context the browser's clipboard.
//
// SSH targets of a test's own: `sshTargetFor` (or `sshTargetName`, for a test that makes the
// target itself, in the admin's form) on the run's one test sshd, which accepts them with no list
// kept by hand: it appends the target's principal to the sshd's principals file, which sshd reads
// at each login.

import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { appendFileSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { inflateSync } from 'node:zlib';

import { type BrowserContext, type BrowserContextOptions, type Page, expect } from '@playwright/test';

import type { CanvasRgb } from '../../packages/client/src/display/protocol.ts';
import { salsaUrl } from './helpers.ts';

const START_TIMEOUT_MS = 20_000;

export function env(name: string): string {
  const value = process.env[name];
  if (!value && (name === 'SALSA_E2E_VIDEO_STATE' || name === 'SALSA_VIDEO_URL')) {
    throw new Error(
      `${name} is unset: the \`video\` server needs a salsa built with its own H.264 (the cargo feature ` +
        `\`h264\`, which the build that ships doesn't have). Run \`just e2e-h264 FILE\`, or set SALSA_H264_BIN`,
    );
  }
  if (!value) throw new Error(`${name} is unset: global-setup.ts sets it`);
  return value;
}

/** A running `salsa-dev testenv vnc`. */
export interface Vnc {
  port: number;
  display: string;
  dir: string;
  width: number;
  height: number;
  child: ChildProcess;
}

/** A running `salsa-dev testenv rdp`: a desktop as a vnc testenv's, with the account
 * NLA checks and the shadow server's certificate pin. */
export interface Rdp extends Vnc {
  user: string;
  cert_sha256: string;
  password: string;
  /** The shadow server's log: a line for each Unicode and synchronize event it
   * ignores; with `--audio`, a line at each onset of its sound. */
  log_file: string;
  /** With `--audio`: the FIFO the shadow server plays sound from; null without. */
  audio_fifo: string | null;
  /** With `--resize`: Xvnc and the patched shadow server's Display Control. */
  resize: boolean;
}

/** `salsa-dev tone --out FIFO ARGS`: a test sound into an rdp testenv's FIFO, until it
 * ends or is stopped. */
export function playTone(rdp: Rdp, args: string[]): ChildProcess {
  if (rdp.audio_fifo === null) throw new Error('the testenv has no --audio');
  return spawn(env('SALSA_E2E_DEV_BIN'), ['tone', '--out', rdp.audio_fifo, ...args], { stdio: 'ignore' });
}

/** Stops a tone, if it still plays. */
export function stopTone(tone: ChildProcess | undefined): void {
  if (tone !== undefined && tone.exitCode === null) tone.kill('SIGTERM');
}

/** Starts a testenv of `kind` with `args`: its JSON line, and its child. */
function startTestenv<T>(kind: string, args: string[]): Promise<T & { child: ChildProcess }> {
  const child = spawn(env('SALSA_E2E_DEV_BIN'), ['testenv', kind, '--json', ...args], {
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      child.kill('SIGTERM');
      reject(new Error(`testenv ${kind} printed nothing within ${START_TIMEOUT_MS} ms`));
    }, START_TIMEOUT_MS);
    child.once('exit', (code) => reject(new Error(`testenv ${kind} exited (${code}) before it was ready`)));
    createInterface({ input: child.stdout! }).once('line', (line) => {
      clearTimeout(timer);
      child.removeAllListeners('exit');
      resolve({ ...(JSON.parse(line) as T), child });
    });
  });
}

/** Starts a testenv: `--size WxH` and `--password-file FILE` pass through. */
export function startVnc(args: string[] = []): Promise<Vnc> {
  return startTestenv<Omit<Vnc, 'child'>>('vnc', args);
}

/** Starts an rdp testenv with a fresh random password: `--size WxH` passes through. */
export async function startRdp(args: string[] = []): Promise<Rdp> {
  return startRdpWith(async () => ({ args, extra: null }));
}

/** Starts an rdp testenv with a fresh random password, and the arguments `prepare` gives once
 * the password's file exists (in a directory removed once the testenv is ready). */
async function startRdpWith<E>(
  prepare: (file: string, password: string) => Promise<{ args: string[]; extra: E }>,
): Promise<Rdp & { extra: E }> {
  const password = randomBytes(18).toString('base64url');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'salsa-rdp-pw-'));
  const file = path.join(dir, 'password');
  writeFileSync(file, `${password}\n`, { mode: 0o600 });
  try {
    const { args, extra } = await prepare(file, password);
    const info = await startTestenv<Omit<Rdp, 'child' | 'password'>>('rdp', ['--password-file', file, ...args]);
    return { ...info, password, extra };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** SIGTERM to the testenv, which stops its programs and removes its directory. */
export function stopVnc(v: { child: ChildProcess }): Promise<void> {
  if (v.child.exitCode !== null || v.child.signalCode !== null) return Promise.resolve();
  return new Promise((resolve) => {
    v.child.once('exit', () => resolve());
    v.child.kill('SIGTERM');
  });
}

/** The environment for an X tool on `display`. */
export function xEnv(display: string): NodeJS.ProcessEnv {
  const e: NodeJS.ProcessEnv = { ...process.env, DISPLAY: display };
  delete e['WAYLAND_DISPLAY'];
  delete e['XDG_SESSION_TYPE'];
  delete e['XAUTHORITY'];
  return e;
}

/** Runs an X tool on the testenv's display: its stdout. */
export function x11(v: Pick<Vnc, 'display'>, program: string, args: string[], allowFailure = false): Buffer {
  const r = spawnSync(program, args, { env: xEnv(v.display), maxBuffer: 64 * 1024 * 1024 });
  if (r.status !== 0 && !allowFailure) {
    throw new Error(`${program} ${args.join(' ')} failed (${r.status}): ${r.stderr?.toString()}`);
  }
  return r.stdout;
}

/** xev on the testenv's display, and what it has printed. */
export function startXev(v: Vnc, args: string[]): { child: ChildProcess; out: () => string } {
  const child = spawn('xev', args, { env: xEnv(v.display) });
  let out = '';
  child.stdout!.on('data', (d: Buffer) => {
    out += d.toString();
  });
  return { child, out: () => out };
}

/** xev's key events, in order: `press Control_L`, `release Delete`, … */
export function keyEvents(out: string): string[] {
  const events: string[] = [];
  for (const block of out.split('\n\n')) {
    const kind = /^(KeyPress|KeyRelease) event/m.exec(block);
    const name = /keysym 0x[0-9a-f]+, ([A-Za-z0-9_]+)\)/.exec(block);
    if (kind !== null && name !== null) events.push(`${kind[1] === 'KeyPress' ? 'press' : 'release'} ${name[1]}`);
  }
  return events;
}

/** The pointer's position, as `xdotool getmouselocation` prints it. */
export function pointerAt(v: Vnc): { x: number; y: number } {
  const out = x11(v, 'xdotool', ['getmouselocation']).toString();
  const m = /x:(\d+) y:(\d+)/.exec(out);
  if (m === null) throw new Error(`xdotool getmouselocation: ${out}`);
  return { x: Number(m[1]), y: Number(m[2]) };
}

/** The buttons of xev's ButtonPress events at (900,700), in order. */
export function presses(out: string): number[] {
  const buttons: number[] = [];
  for (const block of out.split('\n\n')) {
    if (!block.startsWith('ButtonPress') || !block.includes('(900,700)')) continue;
    const m = /button (\d+)/.exec(block);
    if (m !== null) buttons.push(Number(m[1]));
  }
  return buttons;
}

/**
 * The X screen as `xwd -root -silent` dumps it: a ZPixmap of 32 bits a pixel, each decoded by its
 * masks; the SHA-256 (hex) of its RGB bytes, rows top to bottom, and its size.
 */
export function xwdRgbSha256(v: Vnc): { width: number; height: number; rgbSha256: string } {
  const { width, height, rgb } = xwdRgb(v);
  return { width, height, rgbSha256: createHash('sha256').update(rgb).digest('hex') };
}

/** The X screen's RGB bytes, rows top to bottom, and its size. */
export function xwdRgb(v: Vnc): { width: number; height: number; rgb: Buffer } {
  const data = x11(v, 'xwd', ['-root', '-silent']);
  const u32 = (i: number) => data.readUInt32BE(i * 4);
  const headerSize = u32(0);
  const format = u32(2);
  const [width, height] = [u32(4), u32(5)];
  const byteOrder = u32(7);
  const bitsPerPixel = u32(11);
  const bytesPerLine = u32(12);
  const masks = [u32(14), u32(15), u32(16)];
  const ncolors = u32(19);
  if (format !== 2 || bitsPerPixel !== 32) throw new Error(`xwd: format ${format}, ${bitsPerPixel} bpp`);
  const start = headerSize + ncolors * 12;
  const shift = (mask: number) => {
    let s = 0;
    while (s < 32 && ((mask >>> s) & 1) === 0) s++;
    return s;
  };
  const shifts = masks.map(shift);
  const rgb = Buffer.alloc(width * height * 3);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const at = start + y * bytesPerLine + x * 4;
      const p = byteOrder === 0 ? data.readUInt32LE(at) : data.readUInt32BE(at);
      const o = (y * width + x) * 3;
      for (let c = 0; c < 3; c++) rgb[o + c] = ((p & masks[c]!) >>> shifts[c]!) & 0xff;
    }
  }
  return { width, height, rgb };
}

/** A target name no other run uses. */
export function uniqueName(prefix = 'vnc'): string {
  return `${prefix}-${randomBytes(5).toString('hex')}`;
}

/** Runs `salsa ARGS…` on a server's state directory, with `input` on its stdin.
 *
 * Its output may be large: the suite's shared server keeps every test's audit, and late in a full
 * run `audit list --json --limit 0` prints more than spawnSync's default maxBuffer (1 MB), which
 * cut it short and gave the caller half a JSON document (embed.spec.ts failed so). So the buffer
 * is 256 MB, and a command that couldn't be run or read whole throws instead. */
export function salsaCli(
  args: string[],
  state: string,
  input?: string,
): { status: number | null; stdout: string; stderr: string } {
  const r = spawnSync(env('SALSA_E2E_BIN'), [...args, '--state-dir', state], {
    encoding: 'utf8',
    maxBuffer: 256 * 1024 * 1024,
    ...(input === undefined ? {} : { input }),
  });
  if (r.error) throw new Error(`salsa ${args.join(' ')}: ${r.error.message}`);
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
}

/** Adds vnc target `name` on 127.0.0.1:`port` to the inventory in `state`, with `flags` (such as
 * `--clipboard to-remote`). */
export function addTarget(state: string, name: string, port: number, flags: string[] = []): void {
  const r = salsaCli(
    ['target', 'add', name, '--kind', 'vnc', '--host', '127.0.0.1', '--port', String(port), ...flags],
    state,
  );
  if (r.status !== 0) throw new Error(`salsa target add ${name}: ${r.stderr}`);
}

export function removeTarget(state: string, name: string): void {
  salsaCli(['target', 'remove', name], state);
}

/** Adds rdp target `name` for testenv `rdp` to the inventory in `state`, with its password in the
 * vault as `NAME-pw`, bound to it, and `flags` (such as `--class lean`). */
export function addRdpTarget(state: string, name: string, rdp: Pick<Rdp, 'port' | 'user' | 'password' | 'cert_sha256'>, flags: string[] = []): void {
  const ref = `${name}-pw`;
  const added = salsaCli(
    [
      'target',
      'add',
      name,
      '--kind',
      'rdp',
      '--host',
      '127.0.0.1',
      '--port',
      String(rdp.port),
      '--user',
      rdp.user,
      '--password-ref',
      ref,
      '--cert-sha256',
      rdp.cert_sha256,
      // The testenv's account is in its SAM file: NTLM, an opt-in; unless `flags`
      // name another (`--auth tls` on a testenv with `--tls`: xrdp hosts).
      ...(flags.includes('--auth') ? [] : ['--auth', 'ntlm']),
      ...flags,
    ],
    state,
  );
  if (added.status !== 0) throw new Error(`salsa target add ${name}: ${added.stderr}`);
  const secret = salsaCli(['secret', 'set', ref, '--target', name, '--replace'], state, rdp.password);
  if (secret.status !== 0) throw new Error(`salsa secret set ${ref}: ${secret.stderr}`);
}

/** Runs `salsa rdp probe NAME --epoch --seconds 2 FLAGS` on `state`, which stores
 * what the target's host allows; throws unless it exits 0 and says what it stored. */
export function probeRdp(state: string, name: string, flags: string[] = []): void {
  const out = mkdtempSync(path.join(os.tmpdir(), 'salsa-rdp-probe-'));
  try {
    const r = salsaCli(['rdp', 'probe', name, '--epoch', '--seconds', '2', '--out', out, ...flags], state);
    if (r.status !== 0 || !r.stdout.includes(`stored for ${name}: `)) {
      throw new Error(`salsa rdp probe ${name}: exit ${r.status}: ${r.stdout.slice(-600)} ${r.stderr.slice(-600)}`);
    }
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
}

/** A running `salsa-dev testenv kdc`: the test realm and its KDC proxy. */
export interface Kdc {
  realm: string;
  kdc: string;
  proxy: string;
  proxy_cert_sha256: string;
  log_file: string;
  proxy_log: string;
  child: ChildProcess;
}

/** Starts a realm with `accounts` (name → password), each password in a file of its own, read
 * at the start and then removed. */
export async function startKdc(accounts: Record<string, string>): Promise<Kdc> {
  const dir = mkdtempSync(path.join(os.tmpdir(), 'salsa-kdc-pw-'));
  const args: string[] = [];
  for (const [name, password] of Object.entries(accounts)) {
    const file = path.join(dir, name);
    writeFileSync(file, `${password}\n`, { mode: 0o600 });
    args.push('--account', `${name}=${file}`);
  }
  try {
    return await startTestenv<Omit<Kdc, 'child'>>('kdc', args);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** A Kerberos desktop: a realm with `salsa` (the rdp testenv's account) and `alice`, an
 * rdp testenv that accepts Kerberos, and two targets through the KDC proxy: `target`, with the
 * vaulted salsa (Restricted Admin), and `ask`, which asks the person who opens it. */
export interface KerberosDesktop {
  rdp: Rdp;
  kdc: Kdc;
  target: string;
  ask: string;
  alicePassword: string;
  done(): Promise<void>;
}

export async function kerberosDesktopFor(state: string): Promise<KerberosDesktop> {
  const rdp = await startRdpWith(async (file, password) => {
    const alicePassword = randomBytes(12).toString('base64url');
    const kdc = await startKdc({ salsa: password, alice: alicePassword });
    const kdcJson = path.join(path.dirname(file), 'kdc.json');
    const { child: _child, ...info } = kdc;
    writeFileSync(kdcJson, JSON.stringify(info));
    return { args: ['--kerberos', kdcJson], extra: { kdc, alicePassword } };
  });
  const { kdc, alicePassword } = rdp.extra;
  const target = uniqueName('krb');
  const ask = uniqueName('ask');
  const common = [
    '--kind',
    'rdp',
    '--host',
    'localhost',
    '--port',
    String(rdp.port),
    '--cert-sha256',
    rdp.cert_sha256,
    '--realm',
    kdc.realm,
    '--kdc',
    kdc.proxy,
    '--kdc-cert-sha256',
    kdc.proxy_cert_sha256,
  ];
  const added = salsaCli(['target', 'add', target, ...common, '--user', 'salsa', '--password-ref', `${target}-pw`], state);
  if (added.status !== 0) throw new Error(`salsa target add ${target}: ${added.stderr}`);
  const secret = salsaCli(['secret', 'set', `${target}-pw`, '--target', target, '--replace'], state, rdp.password);
  if (secret.status !== 0) throw new Error(`salsa secret set: ${secret.stderr}`);
  const asked = salsaCli(['target', 'add', ask, ...common, '--credentials', 'prompt'], state);
  if (asked.status !== 0) throw new Error(`salsa target add ${ask}: ${asked.stderr}`);
  return {
    rdp,
    kdc,
    target,
    ask,
    alicePassword,
    done: async () => {
      removeTarget(state, target);
      removeTarget(state, ask);
      salsaCli(['secret', 'remove', `${target}-pw`], state);
      await stopVnc(rdp);
      await stopVnc(kdc);
    },
  };
}

/** A testenv and its target on a server, for one test. */
export interface Desktop {
  /** The testenv: a vnc one, or an rdp one (`rdpDesktopFor`). */
  vnc: Vnc;
  target: string;
  state: string;
  /** Removes the target and stops the testenv. */
  done(): Promise<void>;
}

/** A vnc testenv (started with `args`) and its target (added with `flags`), for one test. */
export async function desktopFor(state: string, args: string[] = [], flags: string[] = []): Promise<Desktop> {
  const vnc = await startVnc(args);
  const target = uniqueName();
  addTarget(state, target, vnc.port, flags);
  return {
    vnc,
    target,
    state,
    done: async () => {
      removeTarget(state, target);
      await stopVnc(vnc);
    },
  };
}

/** How `rdpDesktopFor`'s target is set up: its class (`--class lean`), and the
 * flags of a `salsa rdp probe --epoch` to run once it is added (`[]` for a Text probe,
 * `['--profile', 'video']` for a Video one), which stores what its host allows: the Video profile
 * and forced Epochs follow what is stored, target by target; and more flags of its `salsa target
 * add` (`['--role', 'ops']` on the login server). */
export interface RdpSetup {
  lean?: boolean;
  probe?: string[];
  flags?: string[];
}

/** An rdp testenv and its target, for one test, set up as `setup` says. */
export async function rdpDesktopFor(state: string, args: string[] = [], setup: RdpSetup = {}): Promise<Desktop & { vnc: Rdp }> {
  const rdp = await startRdp(args);
  const target = uniqueName('rdp');
  addRdpTarget(state, target, rdp, [...(setup.lean ? ['--class', 'lean'] : []), ...(setup.flags ?? [])]);
  if (setup.probe) probeRdp(state, target, setup.probe);
  return {
    vnc: rdp,
    target,
    state,
    done: async () => {
      removeTarget(state, target);
      salsaCli(['secret', 'remove', `${target}-pw`], state);
      await stopVnc(rdp);
    },
  };
}

/** A running `salsa-dev testenv xrdp`: an X desktop behind a real xrdp, whose clipboard takes and
 * gives files and which mounts the client's drives. */
export interface Xrdp {
  port: number;
  display: string;
  width: number;
  height: number;
  cert_sha256: string;
  /** The desktop's home. */
  home: string;
  /** Where the host sees the client's side: `.clipboard` is what it has copied, and each other
   * folder one of its drives. */
  mount: string;
  child: ChildProcess;
}

/** An xrdp testenv and its target (added with `flags`), for one test. */
export async function xrdpDesktopFor(state: string, flags: string[] = []): Promise<{ host: Xrdp; target: string; done(): Promise<void> }> {
  const host = await startTestenv<Omit<Xrdp, 'child'>>('xrdp', []);
  const target = uniqueName('xrdp');
  addRdpTarget(state, target, { ...host, user: 'alice', password: randomBytes(18).toString('base64url') }, ['--auth', 'tls', ...flags]);
  return {
    host,
    target,
    done: async () => {
      removeTarget(state, target);
      salsaCli(['secret', 'remove', `${target}-pw`], state);
      await stopVnc(host);
    },
  };
}

/** The run's test sshd (global-setup.ts's SALSA_E2E_SSHD): its port, user, host key pin, and
 * principals file, the `NAME/USER` lines whose targets may log in. */
export interface TestSshd {
  port: number;
  user: string;
  host_key_sha256: string;
  principals: string;
  /** The file of user CAs it trusts: a server of a spec's own appends its `keys/ssh-user-ca.pub`. */
  user_ca_keys: string;
  /** Its host key's public line (`ssh-ed25519 AAAA… COMMENT`), as a Guacamole connection's
   * `host-key` holds it. */
  host_key: string;
}

export function sshd(): TestSshd {
  return JSON.parse(env('SALSA_E2E_SSHD')) as TestSshd;
}

/** A name for an ssh target of the calling test's own on the run's sshd (`PREFIX-` and random hex,
 * as `uniqueName`), which the sshd now accepts: its principal, NAME/USER, is appended to the
 * sshd's principals file (one short O_APPEND write, so side by side with other workers'), which
 * sshd reads at each login. For a test that makes the target itself, in the admin's form;
 * `sshTargetFor` adds it too. The line stays: the name is used once. */
export function sshTargetName(prefix = 'ssh'): string {
  const name = uniqueName(prefix);
  const s = sshd();
  appendFileSync(s.principals, `${name}/${s.user}\n`);
  return name;
}

/** An ssh target on the run's sshd and the server it was added to, for one test. */
export interface SshTarget {
  target: string;
  state: string;
  sshd: TestSshd;
  /** Removes the target. */
  done(): void;
}

/** An ssh target of this test's own on the run's sshd (`sshTargetName(prefix)`, pinned to its host
 * key), added to the server whose state directory is `state` with `flags` (such as `--role` or
 * `--tag`). Safe beside its own repeats on parallel workers, and beside any other test. */
export function sshTargetFor(state: string, flags: string[] = [], prefix = 'ssh'): SshTarget {
  const s = sshd();
  const target = sshTargetName(prefix);
  const added = salsaCli(
    ['target', 'add', target, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(s.port), '--user', s.user, '--host-key', s.host_key_sha256, ...flags],
    state,
  );
  if (added.status !== 0) throw new Error(`salsa target add ${target}: ${added.stderr}`);
  return { target, state, sshd: s, done: () => removeTarget(state, target) };
}

/** The lines of `pgrep -af` whose arguments hold `--session ID`. */
export function sessionProcesses(id: string): string[] {
  const out = spawnSync('pgrep', ['-af', '--', `--session ${id}`], { encoding: 'utf8' });
  return out.stdout
    .split('\n')
    .filter((l) => l.includes(`--session ${id}`) && !l.includes('pgrep'));
}

/** salsa frame's process for session `id`; NaN without one. */
export function framePid(id: string): number {
  const line = sessionProcesses(id).find((l) => l.includes(`frame --session ${id}`));
  return Number(line?.split(' ')[0]);
}

/** The browser's processes of `type` ('renderer', 'GPU'), from its own list. */
export async function browserProcesses(page: Page, type: string): Promise<number[]> {
  const cdp = await page.context().browser()!.newBrowserCDPSession();
  try {
    const info = (await cdp.send('SystemInfo.getProcessInfo')) as { processInfo: { type: string; id: number }[] };
    return info.processInfo.filter((p) => p.type === type).map((p) => p.id);
  } finally {
    await cdp.detach();
  }
}

/** The browser's renderer processes (`--type=renderer` in their command lines), SwiftShader's GPU
 * apart. */
export async function renderers(page: Page): Promise<number[]> {
  return (await browserProcesses(page, 'renderer')).filter((pid) => {
    try {
      return readFileSync(`/proc/${pid}/cmdline`, 'utf8').includes('--type=renderer');
    } catch {
      return false;
    }
  });
}

/** The processes' CPU time so far, in clock ticks (utime + stime); a process gone counts 0. */
export function cpuTicks(pids: number[]): number {
  let n = 0;
  for (const pid of pids) {
    try {
      const stat = readFileSync(`/proc/${pid}/stat`, 'utf8');
      const fields = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
      n += Number(fields[11]) + Number(fields[12]);
    } catch {
      // Gone.
    }
  }
  return n;
}

/** `cpuTicks`' clock ticks a second. */
export const TICKS_PER_SECOND = Number(spawnSync('getconf', ['CLK_TCK'], { encoding: 'utf8' }).stdout.trim()) || 100;

/** A `salsa-dev gfx replay --json` report: how it ended, and with `--frames`, each frame's SHA-256. */
export interface GfxReplayReport {
  ended: string;
  frames?: { frame: number; sha256: string }[];
}

/** The `salsa-dev` built with Salsa's own H.264 (the cargo feature `h264`, which the build that
 * ships doesn't have): its `gfx replay` draws a host's AVC with salsa frame's decoder. */
export function h264DevBin(): string {
  const bin = process.env['SALSA_H264_DEV_BIN'];
  if (!bin) {
    throw new Error(
      'SALSA_H264_DEV_BIN is unset: salsa frame\'s picture of a host\'s H.264 needs a salsa-dev built with the ' +
        'cargo feature `h264`. Run `just e2e-h264 FILE`',
    );
  }
  return bin;
}

/** `salsa-dev gfx replay` of `file` with these options: its report. `bin`: another `salsa-dev`
 * than the run's ([`h264DevBin`]). */
export function gfxReplay(file: string, ...options: string[]): GfxReplayReport {
  return gfxReplayWith(env('SALSA_E2E_DEV_BIN'), file, ...options);
}

export function gfxReplayWith(bin: string, file: string, ...options: string[]): GfxReplayReport {
  const run = spawnSync(bin, ['gfx', 'replay', file, '--json', ...options], {
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  });
  expect(run.status, `${file}: ${run.stderr}`).toBe(0);
  return JSON.parse(run.stdout) as GfxReplayReport;
}

/** The luma (BT.709's weights) PSNR in dB of two RGB pictures of one size; Infinity when they
 * are equal. */
export function lumaPsnr(a: Uint8Array, b: Uint8Array): number {
  if (a.length !== b.length) throw new Error(`sizes differ: ${a.length} and ${b.length} bytes`);
  let sum = 0;
  for (let i = 0; i < a.length; i += 3) {
    const ya = 0.2126 * a[i]! + 0.7152 * a[i + 1]! + 0.0722 * a[i + 2]!;
    const yb = 0.2126 * b[i]! + 0.7152 * b[i + 1]! + 0.0722 * b[i + 2]!;
    sum += (ya - yb) ** 2;
  }
  const mse = sum / (a.length / 3);
  return mse === 0 ? Infinity : 10 * Math.log10((255 * 255) / mse);
}

/** The test id of the element that has focus: inside an element's shadow root when the focused
 * node there has one of the `salsa-…` test ids @salsa/elements' list elements document (a target's
 * link), else the element (a session's, whose own field isn't). */
export function focused(page: Page): Promise<string | undefined> {
  return page.evaluate(() => {
    let e = document.activeElement as HTMLElement | null;
    for (let inner = e?.shadowRoot?.activeElement as HTMLElement | null | undefined; inner?.dataset['testid']?.startsWith('salsa-') === true; inner = e?.shadowRoot?.activeElement as HTMLElement | null | undefined) e = inner;
    return e?.dataset['testid'];
  });
}

/** Lets the pages of `context` read and write the browser's clipboard: headless Chromium refuses
 * a write without the permission, even in a click. */
export async function grantClipboard(context: BrowserContext, origin: string): Promise<void> {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin });
}

/** The browser's clipboard text. */
export function localClipboard(page: Page): Promise<string> {
  return page.evaluate(() => navigator.clipboard.readText());
}

/** Puts `text` on the browser's clipboard. */
export async function setLocalClipboard(page: Page, text: string): Promise<void> {
  await page.evaluate((t) => navigator.clipboard.writeText(t), text);
}

/** The testenv's X selection (`clipboard` or `primary`), as text; '' when no client owns it. */
export function xGet(v: Vnc, selection: 'clipboard' | 'primary' = 'clipboard'): string {
  const r = spawnSync('xclip', ['-o', '-selection', selection], { env: xEnv(v.display), timeout: 5000 });
  return r.status === 0 ? r.stdout.toString() : '';
}

/** Pastes `text` (Latin-1) into the testenv's desktop as a bare VNC client of its x11vnc does,
 * and leaves: what a VNC session's paste leaves there, x11vnc serving it as the X selections'
 * owner. Resolves once X serves it. */
export async function vncPaste(v: Vnc, text: string): Promise<void> {
  const socket = net.connect(v.port, '127.0.0.1');
  let got = Buffer.alloc(0);
  let wake = (): void => {};
  socket.on('data', (d: Buffer) => {
    got = Buffer.concat([got, d]);
    wake();
  });
  const read = async (n: number): Promise<Buffer> => {
    const deadline = Date.now() + 5000;
    while (got.length < n) {
      if (Date.now() > deadline) throw new Error(`vncPaste: ${got.length} of ${n} bytes from x11vnc`);
      await new Promise<void>((r) => {
        wake = r;
        setTimeout(r, 100);
      });
    }
    const out = got.subarray(0, n);
    got = got.subarray(n);
    return out;
  };
  try {
    await once(socket, 'connect');
    await read(12);
    socket.write('RFB 003.008\n');
    const types = await read((await read(1))[0]!);
    if (!types.includes(1)) throw new Error('vncPaste: the testenv asks for authentication');
    socket.write(Buffer.from([1]));
    await read(4);
    socket.write(Buffer.from([1]));
    const init = await read(24);
    await read(init.readUInt32BE(20));
    const latin1 = Buffer.from(text, 'latin1');
    const head = Buffer.alloc(8);
    head[0] = 6;
    head.writeUInt32BE(latin1.length, 4);
    socket.write(Buffer.concat([head, latin1]));
    await expect.poll(() => xGet(v), { timeout: 5000 }).toBe(text);
  } finally {
    socket.destroy();
  }
}

/** The centre of the character cell at (`col`, `row`) of the testenv's xterm (100 × 30 cells, at
 * the screen's top left, with xterm's 2 px border), in surface pixels: from the window's own
 * size, whatever its font. */
export function xtermCell(v: Vnc, col: number, row: number): { x: number; y: number } {
  const id = x11(v, 'xdotool', ['search', '--class', 'xterm']).toString().trim().split('\n')[0]!;
  const out = x11(v, 'xdotool', ['getwindowgeometry', id]).toString();
  const m = /Geometry: (\d+)x(\d+)/.exec(out);
  if (m === null) throw new Error(`xdotool getwindowgeometry: ${out}`);
  const border = 2;
  const [cellWidth, cellHeight] = [(Number(m[1]) - 2 * border) / 100, (Number(m[2]) - 2 * border) / 30];
  return { x: Math.round(border + (col + 0.5) * cellWidth), y: Math.round(border + (row + 0.5) * cellHeight) };
}

/** xterm counts clicks that come within this of the one before as one multi-click, wherever
 * they land (its `multiClickTime`, 250 ms): a double-click that soon after another click would be
 * its second and third, and select by lines from the first. */
export const XTERM_MULTI_CLICK_MS = 250;

/** US-layout characters typed with Shift, and the key under them. */
const SHIFTED: Readonly<Record<string, string>> = {
  '~': 'Backquote',
  '!': 'Digit1',
  '@': 'Digit2',
  '#': 'Digit3',
  $: 'Digit4',
  '%': 'Digit5',
  '^': 'Digit6',
  '&': 'Digit7',
  '*': 'Digit8',
  '(': 'Digit9',
  ')': 'Digit0',
  _: 'Minus',
  '+': 'Equal',
  '{': 'BracketLeft',
  '}': 'BracketRight',
  '|': 'Backslash',
  ':': 'Semicolon',
  '"': 'Quote',
  '<': 'Comma',
  '>': 'Period',
  '?': 'Slash',
};

/** Types `text` as a person does on a US keyboard, Shift held for capitals and shifted symbols:
 * an RDP desktop takes the keys, not the characters, and Playwright's `type` presses no
 * Shift. */
export async function typeKeys(page: Page, text: string): Promise<void> {
  for (const c of text) {
    const shifted = SHIFTED[c] ?? (/^[A-Z]$/.test(c) ? `Key${c}` : undefined);
    if (shifted === undefined) await page.keyboard.press(c === ' ' ? 'Space' : c);
    else await page.keyboard.press(`Shift+${shifted}`);
  }
}

/** Waits until the testenv's file `name` holds `text` (trimmed). */
export async function fileHolds(v: Vnc, name: string, text: string, timeout = 3000): Promise<void> {
  const file = path.join(v.dir, name);
  await expect
    .poll(() => (existsSync(file) ? readFileSync(file, 'utf8').trim() : null), { timeout })
    .toBe(text);
}

/** A latency summary, in ms: the count, p50 and p95. */
export interface Summary {
  n: number;
  p50: number;
  p95: number;
}

export function summary(samples: number[]): Summary {
  const sorted = [...samples].sort((a, b) => a - b);
  const at = (p: number) => sorted[Math.min(sorted.length - 1, Math.ceil((p / 100) * sorted.length) - 1)] ?? 0;
  const round = (n: number) => Math.round(n * 10) / 10;
  return { n: sorted.length, p50: round(at(50)), p95: round(at(95)) };
}

/** A PNG's pixels as RGB, rows top to bottom: 8-bit RGB or RGBA, not interlaced, as Chromium's
 * screenshots are. */
export function pngRgb(png: Buffer): { width: number; height: number; rgb: Buffer } {
  let at = 8;
  let width = 0;
  let height = 0;
  let channels = 0;
  const idat: Buffer[] = [];
  while (at < png.length) {
    const length = png.readUInt32BE(at);
    const type = png.toString('latin1', at + 4, at + 8);
    const data = png.subarray(at + 8, at + 8 + length);
    if (type === 'IHDR') {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      const [depth, colour, , , interlace] = [data[8], data[9], data[10], data[11], data[12]];
      if (depth !== 8 || (colour !== 2 && colour !== 6) || interlace !== 0) {
        throw new Error(`an unexpected PNG: depth ${depth}, colour ${colour}, interlace ${interlace}`);
      }
      channels = colour === 6 ? 4 : 3;
    } else if (type === 'IDAT') {
      idat.push(data);
    }
    at += 12 + length;
  }
  const raw = inflateSync(Buffer.concat(idat));
  const stride = width * channels;
  const out = Buffer.alloc(width * height * channels);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)]!;
    const line = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
    for (let i = 0; i < stride; i++) {
      const a = i >= channels ? out[y * stride + i - channels]! : 0;
      const b = y > 0 ? out[(y - 1) * stride + i]! : 0;
      const c = i >= channels && y > 0 ? out[(y - 1) * stride + i - channels]! : 0;
      const p = a + b - c;
      const paeth = Math.abs(p - a) <= Math.abs(p - b) && Math.abs(p - a) <= Math.abs(p - c) ? a : Math.abs(p - b) <= Math.abs(p - c) ? b : c;
      const predictor = [0, a, b, (a + b) >> 1, paeth][filter];
      if (predictor === undefined) throw new Error(`an unknown PNG filter ${filter}`);
      out[y * stride + i] = (line[i]! + predictor) & 0xff;
    }
  }
  if (channels === 3) return { width, height, rgb: out };
  const rgb = Buffer.alloc(width * height * 3);
  for (let i = 0, j = 0; i < out.length; i += 4, j += 3) out.copy(rgb, j, i, i + 3);
  return { width, height, rgb };
}

/** The request for a box of `box` CSS px at `dpr`, below the 3840 × 2160 cap: its device
 * pixels, floored, the width even. */
export function requestFor(box: [number, number], dpr: number): [number, number] {
  const w = Math.floor(box[0] * dpr);
  return [w - (w % 2), Math.floor(box[1] * dpr)];
}

/** A testenv's X screen, as `xdotool getdisplaygeometry` prints it. */
export function screenSize(v: Vnc): [number, number] {
  const [w, h] = x11(v, 'xdotool', ['getdisplaygeometry']).toString().trim().split(/\s+/).map(Number);
  return [w!, h!];
}

/** Context options that turn the project's device-scale emulation off: the runner
 * applies `devices['Desktop Chrome']`'s scale of 1 to every context, which Chromium refuses with
 * `viewport: null`, and an emulated scale would leave device-pixel boxes at CSS sizes. A suite that
 * launches Chromium with `--force-device-scale-factor` spreads this into its `newContext`. */
export const REAL_DEVICE_SCALE = { deviceScaleFactor: undefined } as unknown as BrowserContextOptions;

const PATCHES = [
  ['salsa-patch-grey', '#e0e0e0', '24x6-0-0'],
  ['salsa-patch-red', '#ff0000', '24x6-0+0'],
] as const;

/** The X windows named `name`, or none. */
function windows(v: Vnc, name: string): string[] {
  return x11(v, 'xdotool', ['search', '--name', name], true).toString().split('\n').filter(Boolean);
}

/** The colour patches: two flat xterms, light grey and pure red, whose centres must match the
 * X screen within ±6 a channel in what the page shows. Opens them on the testenv's display, as
 * checks/36-h-264-passthrough-and-the/lib.sh's patches_on does (their processes go into `patches`), and gives the testenv's own
 * xterm the focus back (no window manager runs). */
export async function patchesOn(v: Vnc, patches: ChildProcess[]): Promise<void> {
  for (const [title, bg, geometry] of PATCHES) {
    patches.push(
      spawn('xterm', ['-T', title, '-bg', bg, '-geometry', geometry, '-e', 'sleep', '600'], {
        env: xEnv(v.display),
        stdio: 'ignore',
      }),
    );
  }
  await expect.poll(() => PATCHES.every(([title]) => windows(v, title).length > 0), { timeout: 10_000 }).toBe(true);
  for (const id of x11(v, 'xdotool', ['search', '--class', 'XTerm']).toString().split('\n').filter(Boolean)) {
    const name = x11(v, 'xdotool', ['getwindowname', id], true).toString().trim();
    if (!name.startsWith('salsa-patch-')) {
      x11(v, 'xdotool', ['windowfocus', '--sync', id]);
      return;
    }
  }
  throw new Error("the testenv's xterm isn't there");
}

/** The mean of each channel over the 16 × 16 block centred at (cx, cy) of an RGB picture. */
function blockMean(rgb: Uint8Array, width: number, cx: number, cy: number): number[] {
  const sum = [0, 0, 0];
  for (let y = cy - 8; y < cy + 8; y++) {
    for (let x = cx - 8; x < cx + 8; x++) {
      for (let c = 0; c < 3; c++) sum[c]! += rgb[(y * width + x) * 3 + c]!;
    }
  }
  return sum.map((s) => s / 256);
}

/** Whether both patches' centres in `shown` (a page's picture) are within ±6 of the X screen's. */
export function patchesMatchRgb(shown: CanvasRgb, v: Vnc): string | true {
  const x = xwdRgb(v);
  if (shown === null || shown.width !== x.width || shown.height !== x.height) return 'no picture of the screen\'s size';
  const page_ = Buffer.from(shown.rgb, 'base64');
  for (const [title] of PATCHES) {
    const id = windows(v, title)[0]!;
    const geo = Object.fromEntries(
      x11(v, 'xdotool', ['getwindowgeometry', '--shell', id])
        .toString()
        .split('\n')
        .filter((l) => l.includes('='))
        .map((l) => l.split('=') as [string, string]),
    );
    const cx = Number(geo['X']) + Math.floor(Number(geo['WIDTH']) / 2);
    const cy = Number(geo['Y']) + Math.floor(Number(geo['HEIGHT']) / 2);
    const got = blockMean(page_, x.width, cx, cy);
    const want = blockMean(x.rgb, x.width, cx, cy);
    if (got.some((g, c) => Math.abs(g - want[c]!) > 6)) {
      return `${title}: the page shows ${got.map((n) => n.toFixed(1))}, the X screen ${want.map((n) => n.toFixed(1))}`;
    }
  }
  return true;
}

/** The dev agent's DPoP headers for one request (`salsa-dev agent headers`). */
export function agentHeaders(method: string, url: string): Record<string, string> {
  const agentFile = path.join(env('SALSA_E2E_STATE'), 'dev-agent.json');
  const out = spawnSync(
    env('SALSA_E2E_DEV_BIN'),
    ['agent', 'headers', '--agent-file', agentFile, '--method', method, '--url', url],
    { encoding: 'utf8', timeout: 30_000 },
  );
  if (out.status !== 0) throw new Error(`salsa-dev agent headers failed: ${out.stderr}`);
  const headers: Record<string, string> = {};
  for (const line of out.stdout.split('\n')) {
    const at = line.indexOf(': ');
    if (at > 0) headers[line.slice(0, at)] = line.slice(at + 2);
  }
  return headers;
}

/** A REST call as the dev agent: its status and body. */
export async function rest(
  page: Page,
  method: string,
  apiPath: string,
  body?: unknown,
): Promise<{ status: number; body: Record<string, unknown> }> {
  const url = `${salsaUrl()}/api/v1${apiPath}`;
  const headers = { ...agentHeaders(method, url), 'content-type': 'application/json' };
  const response = await page.request.fetch(url, { method, headers, ...(body === undefined ? {} : { data: body }) });
  const text = await response.text();
  return { status: response.status(), body: text === '' ? {} : (JSON.parse(text) as Record<string, unknown>) };
}
