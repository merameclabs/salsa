import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

// A person's slow link (tools/harness/link) between the test's browser and a server: its state in
// a directory of the test's own, so that tests in parallel each have theirs.

const REPO = fileURLToPath(new URL('../../../', import.meta.url));
const LINK = path.join(REPO, 'tools/harness/link');

export class SlowLink {
  /** The link's address, `https://127.0.0.1:PORT`: the page's base URL for the server. */
  readonly base: string;
  readonly #name: string;
  readonly #dir: string;

  private constructor(name: string, dir: string, port: number) {
    this.base = `https://127.0.0.1:${port}`;
    this.#name = name;
    this.#dir = dir;
  }

  /** Starts link `name` to `server`'s host (a URL), with `settings` (`--delay`, `--down`, …). */
  static start(name: string, server: string, ...settings: string[]): SlowLink {
    const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-link-'));
    try {
      const started = JSON.parse(run(dir, 'start', name, '--to', new URL(server).host, ...settings, '--json')) as { port: number };
      return new SlowLink(name, dir, started.port);
    } catch (e) {
      rmSync(dir, { recursive: true, force: true });
      throw e;
    }
  }

  /** Changes the running link's settings (`--down KBIT`, …). */
  set(...settings: string[]): void {
    run(this.#dir, 'set', this.#name, ...settings);
  }

  /** Stops the link, and removes its state, even when the stop failed. */
  stop(): void {
    try {
      run(this.#dir, 'stop', '--all');
    } finally {
      rmSync(this.#dir, { recursive: true, force: true });
    }
  }
}

function run(dir: string, ...args: string[]): string {
  return execFileSync('python3', ['-I', LINK, ...args], {
    env: { ...process.env, LINK_STATE_DIR: dir },
    encoding: 'utf8',
    timeout: 15_000,
  });
}
