// What the specs of speech (app-speech, app-talk) share: a `salsa serve --dev` of their own (speech
// to text is the instance's, and the suite's shared server is every worker's), the WAV file
// Chromium's fake microphone plays, and a fake OpenAI that transcribes.

import { type ChildProcess, spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type Page, expect } from '@playwright/test';

import { type Vendor, startVendor } from './app-runs-helpers.ts';
import { env } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

/** Writes `parts` to `file` as 16-bit PCM WAV at 48 kHz: each `[seconds, tone]`, a 440 Hz tone or
 * silence. */
export function wav(file: string, parts: readonly (readonly [number, boolean])[]): void {
  const rate = 48_000;
  const samples = parts.map(([s, tone]) => ({ n: Math.round(s * rate), tone }));
  const data = Buffer.alloc(samples.reduce((sum, p) => sum + p.n, 0) * 2);
  let at = 0;
  for (const { n, tone } of samples) {
    for (let i = 0; i < n; i++, at++) data.writeInt16LE(tone ? Math.round(Math.sin((2 * Math.PI * 440 * i) / rate) * 16_000) : 0, at * 2);
  }
  const head = Buffer.alloc(44);
  head.write('RIFF', 0);
  head.writeUInt32LE(36 + data.length, 4);
  head.write('WAVEfmt ', 8);
  head.writeUInt32LE(16, 16);
  head.writeUInt16LE(1, 20);
  head.writeUInt16LE(1, 22);
  head.writeUInt32LE(rate, 24);
  head.writeUInt32LE(rate * 2, 28);
  head.writeUInt16LE(2, 32);
  head.writeUInt16LE(16, 34);
  head.write('data', 36);
  head.writeUInt32LE(data.length, 40);
  writeFileSync(file, Buffer.concat([head, data]));
}

/** The browser's arguments for a microphone that plays `file` (looped, unless it ends `%noloop`),
 * asking no one whether it may. */
export function fakeMicrophone(file: string): string[] {
  return ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', `--use-file-for-fake-audio-capture=${file}`];
}

/** `salsa serve --dev` on `state`, once it listens: the process and its URL. */
export async function serve(state: string): Promise<{ child: ChildProcess; url: string }> {
  const child = spawn(env('SALSA_E2E_BIN'), ['serve', '--dev', '--listen', '127.0.0.1:0', '--state-dir', state, '--web-root', webRoot()], {
    stdio: ['ignore', 'pipe', 'inherit'],
    env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'warn' },
  });
  const lines = createInterface({ input: child.stdout! });
  const first = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('salsa serve wrote no line within 30 s')), 30_000);
    lines.once('line', (l) => {
      clearTimeout(timer);
      resolve(l);
    });
    child.once('exit', (code) => reject(new Error(`salsa serve exited (${code}) before it listened`)));
  });
  child.removeAllListeners('exit');
  // Keep reading, so that a full pipe never blocks it.
  lines.on('line', () => {});
  const line = JSON.parse(first) as { event?: string; url?: string };
  if (line.event !== 'listening' || typeof line.url !== 'string') throw new Error(`unexpected startup line: ${first}`);
  return { child, url: line.url };
}

/** Ends `server`, once it has exited. */
export async function stopServer(server: ChildProcess | null): Promise<void> {
  if (server === null || server.exitCode !== null || server.signalCode !== null) return;
  const gone = new Promise<void>((resolve) => server.once('exit', () => resolve()));
  server.kill('SIGTERM');
  await gone;
}

/** A fake OpenAI on `url`'s server whose transcriptions are `said`, in turn: set up as the
 * provider `whisper`. */
export async function speechProvider(page: Page, url: string, said: readonly string[]): Promise<Vendor> {
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-speech-vendor-'));
  const file = path.join(dir, 'transcript.json');
  writeFileSync(file, JSON.stringify({ exchanges: said.map((text) => ({ status: 200, response: { text } })) }));
  const vendor = await startVendor(file);
  rmSync(dir, { recursive: true, force: true });
  const r = await page.request.put(`${url}/api/v1/admin/providers/whisper`, {
    headers: { 'if-none-match': '*', 'sec-fetch-site': 'same-origin' },
    data: { kind: 'openai', model: 'gpt-6.2-sol', base_url: `http://127.0.0.1:${vendor.port}/v1`, roles: [], key: vendor.key },
  });
  expect(r.status(), await r.text()).toBe(201);
  return vendor;
}
