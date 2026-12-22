// Web Push in the app's e2e tests: a --dev server of the spec's own, whose `[notify]
// push_services` lists tools/harness/push-service, the stand-in for Mozilla's push service that a
// Firefox subscribes through (Chromium's is Google's, which this machine can't reach). The server's
// dev principal is then the spec's alone, and so is every subscription and message. app-notify.spec.ts
// and app-phone.spec.ts start theirs here.

import { type ChildProcess, spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import { type BrowserContext, type Page, firefox } from '@playwright/test';

import { webRoot } from './web-root.ts';

const REPO = fileURLToPath(new URL('../../../', import.meta.url));

interface Line {
  readonly [key: string]: unknown;
}

/** Spawns `cmd` and reads its first stdout line as JSON. */
async function started(cmd: string, args: string[]): Promise<{ child: ChildProcess; line: Line }> {
  // The server says each notification it sends (or why not), in the run's log.
  const child = spawn(cmd, args, { stdio: ['ignore', 'pipe', 'inherit'], env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'warn,salsa_edge::notify=info' } });
  const lines = createInterface({ input: child.stdout! });
  const first = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${cmd} wrote no line within 30 s`)), 30_000);
    lines.once('line', (l) => {
      clearTimeout(timer);
      resolve(l);
    });
    child.once('exit', (code) => reject(new Error(`${cmd} exited (${code}) before its first line`)));
  });
  // Keep reading, so that a full pipe never blocks it.
  lines.on('line', () => {});
  return { child, line: JSON.parse(first) as Line };
}

async function stop(child: ChildProcess | null): Promise<void> {
  if (child === null || child.exitCode !== null) return;
  const exited = new Promise((r) => child.once('exit', r));
  child.kill('SIGTERM');
  await Promise.race([exited, new Promise((r) => setTimeout(r, 5_000))]);
  if (child.exitCode === null) child.kill('SIGKILL');
}

/** One message the push service took for a browser. */
export interface PushMessage {
  readonly delivered: boolean;
  readonly acked: boolean;
  readonly topic: string | null;
  readonly urgency: string | null;
}

/** A notification the browser shows: what its service worker has. */
export interface Shown {
  readonly title: string;
  readonly body: string;
  readonly tag: string;
  readonly url: string;
}

export interface PushServer {
  /** The server's origin. */
  readonly base: string;
  /** Its state directory (a testenv's, for `desktopFor`). */
  readonly state: string;
  /** The push service's URL, as the server lists it. */
  readonly pushUrl: string;
  /** The push service's log. */
  readonly log: string;
  /** The Firefox preferences that subscribe through the push service. */
  readonly prefs: Record<string, string | boolean>;
  /** The push service's messages so far. */
  messages(): Promise<PushMessage[]>;
  /** Stops the server and the push service, and removes their files. */
  stop(): Promise<void>;
}

/** Starts the push service and a --dev server that sends through it. */
export async function startPushServer(): Promise<PushServer> {
  const log = path.join(mkdtempSync(path.join(tmpdir(), 'salsa-e2e-push-')), 'log');
  // --parent: it ends with this worker, if the worker ends before the spec stops it.
  const service = await started('python3', ['-I', path.join(REPO, 'tools/harness/push-service'), '--json', '--log', log, '--parent', String(process.pid)]);
  const pushUrl = service.line['url'] as string;
  const state = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-notify-'));
  const config = path.join(state, 'salsa.toml');
  writeFileSync(config, `[notify]\npush_services = [${JSON.stringify(pushUrl)}]\n`);
  const bin = process.env['SALSA_E2E_BIN'] ?? path.join(REPO, 'target/debug/salsa');
  let server: ChildProcess | null = null;
  const stopAll = async () => {
    await stop(server);
    await stop(service.child);
    rmSync(path.dirname(log), { recursive: true, force: true });
    rmSync(state, { recursive: true, force: true });
  };
  try {
    const salsa = await started(bin, ['serve', '--dev', '--listen', '127.0.0.1:0', '--state-dir', state, '--web-root', webRoot(), '--config', config]);
    server = salsa.child;
    if (salsa.line['event'] !== 'listening') throw new Error(`unexpected startup line: ${JSON.stringify(salsa.line)}`);
    return {
      base: salsa.line['url'] as string,
      state,
      pushUrl,
      log,
      prefs: service.line['prefs'] as Record<string, string | boolean>,
      messages: async () => (await (await fetch(`${pushUrl}/messages`)).json()) as PushMessage[],
      stop: stopAll,
    };
  } catch (e) {
    await stopAll();
    throw e;
  }
}

/** A headless Firefox with a profile of its own (`profile`), which subscribes through `server`'s
 * push service and shows notifications. */
export async function pushFirefox(server: PushServer, profile: string): Promise<BrowserContext> {
  return firefox.launchPersistentContext(profile, {
    headless: true,
    ignoreHTTPSErrors: true,
    firefoxUserPrefs: { ...server.prefs, 'permissions.default.desktop-notification': 1 },
  });
}

/** The notifications the browser of `page` (a page of the app's origin) shows now. A headless
 * Firefox's notification is its own alert window, which no page can click: its service worker has
 * it, and its link is what sw.js's `notificationclick` opens. */
export async function shownNotifications(page: Page): Promise<Shown[]> {
  return page.evaluate(async () => {
    const reg = await navigator.serviceWorker.ready;
    return (await reg.getNotifications()).map((n) => ({ title: n.title, body: n.body, tag: n.tag, url: (n.data as { url: string }).url }));
  });
}

/** The push service's log, for a failure's message. */
export function pushLog(server: PushServer): string {
  try {
    return readFileSync(server.log, 'utf8');
  } catch {
    return '(no log)';
  }
}
