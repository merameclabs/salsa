// The embed kit's three example hosts: the
// plain example, the React example (the plain backend with `--page examples/react/dist`) and the
// iframe example's site, each on an origin of its own that `[embed] origins` lists. The e2e suite's
// global setup (global-setup.ts) and `just dev-embed` both start them from here, so that the two
// can't drift: the list, the origins, the React example's build and the first-line handshake.
//
// As a command (`just dev-embed` runs it; `node web/tests/e2e/embed-hosts.ts --help`):
//
//   node web/tests/e2e/embed-hosts.ts build
//       builds the React example into web/examples/react/dist.
//   node web/tests/e2e/embed-hosts.ts toml --plain PORT --react PORT --iframe PORT
//       prints the `[embed]` table that lists the three origins and the dev principal.
//   node web/tests/e2e/embed-hosts.ts serve --plain PORT --react PORT --iframe PORT \
//       --agent-file FILE --since FILE --server-port PORT --log-dir DIR [--target NAME …] [--stop-on-fail PID]
//       waits until the agent file is at least as new as --since and 127.0.0.1:--server-port accepts
//       (the `--dev` server started after --since was made), starts the three hosts as that agent
//       file's principal, each with its output in DIR/embed-NAME.log (emptied first: its ticket
//       lines), prints `NAME: URL (pid N, log FILE)` for each and then `embed hosts: ready`,
//       and keeps them running. SIGTERM, SIGINT or SIGHUP stops all three, and it exits 0. A host
//       that fails to start, or exits on its own, stops the others, sends SIGTERM to --stop-on-fail
//       (the recipe's shell, whose trap then stops everything else), and it exits 1.

import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { connect } from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

export type EmbedHostName = 'plain' | 'react' | 'iframe';

/** The guide's smallest page (web/examples/minimal), a Node server that offers dev-ssh alone: the
 * e2e suite's, not `just dev-embed`'s. */
export const MINIMAL = 'minimal';

/** The plain example whose user may take its runs' desktops over (`--take-over`): the e2e suite's. */
export const TAKE_OVER = 'take_over';

/** Each host's port: each is another origin, which `[embed] origins` lists. */
export type EmbedPorts = Record<EmbedHostName, number>;

/** The hosts, in the order they start: each one's script and arguments (relative to
 * web/examples), and the name its first line starts with (the React example's backend is the
 * plain one). */
export const EMBED_HOSTS: ReadonlyArray<{ name: EmbedHostName; args: readonly string[]; line: string }> = [
  { name: 'plain', args: ['plain/serve.py'], line: 'plain' },
  { name: 'react', args: ['plain/serve.py', '--page', 'react/dist'], line: 'plain' },
  { name: 'iframe', args: ['iframe/serve.py'], line: 'iframe' },
];

/** A host's URL on `port`: localhost, a secure context without a certificate. */
export function embedUrl(port: number): string {
  return `http://localhost:${port}/`;
}

/** The `[embed]` table that lets the three hosts, and any on `more` ports, embed Salsa, as
 * `principals`. */
export function embedToml(ports: EmbedPorts, principals: readonly string[] = ['dev'], more: readonly number[] = []): string {
  const origins = [...EMBED_HOSTS.map((h) => ports[h.name]), ...more].map((port) => JSON.stringify(`http://localhost:${port}`));
  return `[embed]\norigins = [${origins.join(', ')}]\nprincipals = ${JSON.stringify(principals)}\n`;
}

/** Builds the React example into web/examples/react/dist: its
 * dependencies from its own lockfile when they changed (as `just web-install` does the web
 * client's), then its Vite build, on the packages' builds that `npm run build` made. */
export function buildReactExample(webDir: string, env: NodeJS.ProcessEnv): void {
  const dir = path.join(webDir, 'examples', 'react');
  const run = (args: string[]) => {
    const result = spawnSync('npm', ['--prefix', dir, ...args], { env, encoding: 'utf8' });
    if (result.status !== 0) throw new Error(`npm ${args.join(' ')} in ${dir} failed:\n${result.stdout}${result.stderr}`);
  };
  const installed = path.join(dir, 'node_modules', '.package-lock.json');
  if (!existsSync(installed) || statSync(installed).mtimeMs <= statSync(path.join(dir, 'package-lock.json')).mtimeMs) {
    run(['ci', '--ignore-scripts', '--no-audit', '--no-fund']);
  }
  run(['run', 'build']);
}

/** A host being started: its process at once (to stop it, whatever happens next), and `ready`,
 * which resolves with its URL once it has printed its first line. */
export interface EmbedHost {
  name: EmbedHostName | typeof MINIMAL | typeof TAKE_OVER;
  child: ChildProcess;
  log: string;
  ready: Promise<string>;
}

/** Starts the host `name` on `port` as the principal of `agentFile`, for the targets `targets`
 * allows (a NAME ending in `*` matches by prefix), its output appended to `log` and its errors to
 * this process's stderr. */
export function spawnEmbedHost(
  webDir: string,
  name: EmbedHostName | typeof MINIMAL | typeof TAKE_OVER,
  opts: { port: number; agentFile: string; targets: readonly string[]; log: string; env: NodeJS.ProcessEnv },
): EmbedHost {
  const known = name === TAKE_OVER ? { args: ['plain/serve.py', '--take-over'], line: 'plain' } : EMBED_HOSTS.find((h) => h.name === name);
  const line = known?.line ?? name;
  const examples = path.join(webDir, 'examples');
  const args = (known?.args ?? []).map((a) => (a.includes('/') ? path.join(examples, a) : a));
  const targets = opts.targets.flatMap((t) => ['--target', t]);
  const out = openSync(opts.log, 'a');
  const start = readFileSync(opts.log, 'utf8').length;
  const child =
    name === MINIMAL
      ? spawn('node', [path.join(examples, 'minimal/server.ts')], {
          cwd: webDir,
          stdio: ['ignore', out, 'inherit'],
          env: { ...opts.env, SALSA_AGENT_FILE: opts.agentFile, PORT: String(opts.port) },
        })
      : spawn('python3', ['-I', ...args, '--agent-file', opts.agentFile, ...targets, '--port', String(opts.port)], {
          stdio: ['ignore', out, 'inherit'],
          env: opts.env,
        });
  closeSync(out);
  // A host that can't be started (no python3) is an 'error' event, which would end this process
  // with its hosts left running: `ready` rejects instead.
  let failed: Error | undefined;
  child.once('error', (e) => (failed = e));
  const url = embedUrl(opts.port);
  const want = `${line}: ${url}`;
  const ready = (async () => {
    const deadline = Date.now() + 15_000;
    // Its first line since it started (the log may hold an earlier run's).
    while (!readFileSync(opts.log, 'utf8').slice(start).startsWith(want)) {
      if (failed) throw new Error(`the ${name} example didn't start: ${failed.message}`);
      if (child.exitCode !== null || child.signalCode !== null) {
        throw new Error(`the ${name} example exited (${child.exitCode ?? child.signalCode}): its log is ${opts.log}`);
      }
      if (Date.now() > deadline) throw new Error(`the ${name} example printed no '${want}' line within 15 s`);
      await new Promise((r) => setTimeout(r, 20));
    }
    return url;
  })();
  return { name, child, log: opts.log, ready };
}

/** Whether 127.0.0.1:`port` accepts a connection. */
function accepts(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const socket = connect(port, '127.0.0.1');
    socket.once('connect', () => {
      socket.destroy();
      resolve(true);
    });
    socket.once('error', () => resolve(false));
  });
}

function alive(child: ChildProcess): boolean {
  return child.exitCode === null && child.signalCode === null;
}

/** Stops `child`: SIGTERM, then SIGKILL after 3 s. */
async function stop(child: ChildProcess): Promise<void> {
  if (!alive(child)) return;
  const exited = new Promise<void>((r) => child.once('exit', () => r()));
  child.kill('SIGTERM');
  const killed = setTimeout(() => child.kill('SIGKILL'), 3_000);
  await exited;
  clearTimeout(killed);
}

/** `serve`: the hosts beside a `--dev` server, until a signal says stop (the header). */
async function serve(webDir: string, ports: EmbedPorts, o: Record<string, string | string[] | boolean | undefined>): Promise<number> {
  const agentFile = String(o['agent-file']);
  const since = statSync(String(o['since'])).mtimeMs;
  const serverPort = Number(o['server-port']);
  const logDir = String(o['log-dir']);
  const targets = (o['target'] as string[] | undefined) ?? ['dev-*', 'embed-*'];
  const parent = o['stop-on-fail'] === undefined ? 0 : Number(o['stop-on-fail']);
  mkdirSync(logDir, { recursive: true });
  const hosts: EmbedHost[] = [];
  let stopping = false;
  const stopAll = () => Promise.all(hosts.map((h) => stop(h.child)));
  let resolveDone: (code: number) => void = () => {};
  const done = new Promise<number>((r) => (resolveDone = r));
  const fail = async (why: string): Promise<number> => {
    if (stopping) return done;
    stopping = true;
    console.error(`embed hosts: ${why}; stopping`);
    await stopAll();
    if (parent > 0) {
      try {
        process.kill(parent, 'SIGTERM');
      } catch {
        // Gone already.
      }
    }
    resolveDone(1);
    return 1;
  };
  for (const signal of ['SIGTERM', 'SIGINT', 'SIGHUP'] as const) {
    process.on(signal, () => {
      if (stopping) return;
      stopping = true;
      void stopAll().then(() => resolveDone(0));
    });
  }

  // The server this run started: its agent file rewritten since --since, and its port open.
  const deadline = Date.now() + 120_000;
  for (;;) {
    if (stopping) return done;
    const fresh = existsSync(agentFile) && statSync(agentFile).mtimeMs >= since;
    if (fresh && (await accepts(serverPort))) break;
    if (Date.now() > deadline) return fail(`the server on 127.0.0.1:${serverPort} didn't write ${agentFile} and listen within 120 s`);
    await new Promise((r) => setTimeout(r, 100));
  }
  for (const { name } of EMBED_HOSTS) {
    if (stopping) return done;
    const log = path.join(logDir, `embed-${name}.log`);
    writeFileSync(log, '');
    const host = spawnEmbedHost(webDir, name, { port: ports[name], agentFile, targets, log, env: process.env });
    hosts.push(host);
    host.child.once('exit', (code, signal) => {
      if (!stopping) void fail(`the ${name} example exited (${code ?? signal}): its errors are above, and its log is ${host.log}`);
    });
    try {
      const url = await host.ready;
      console.log(`${name}: ${url} (pid ${host.child.pid}, log ${host.log})`);
    } catch (e) {
      return fail((e as Error).message);
    }
  }
  if (stopping) return done;
  console.log(`embed hosts: ready (targets ${targets.join(' ')}; pids ${hosts.map((h) => h.child.pid).join(' ')})`);
  return done;
}

async function main(argv: string[]): Promise<number> {
  const webDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
  const { values: o, positionals } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: {
      plain: { type: 'string' },
      react: { type: 'string' },
      iframe: { type: 'string' },
      'agent-file': { type: 'string' },
      since: { type: 'string' },
      'server-port': { type: 'string' },
      'log-dir': { type: 'string' },
      target: { type: 'string', multiple: true },
      'stop-on-fail': { type: 'string' },
      help: { type: 'boolean' },
    },
  });
  if (o.help) {
    // This file's header.
    const lines = readFileSync(fileURLToPath(import.meta.url), 'utf8').split('\n');
    const header = lines.slice(0, lines.findIndex((l) => !l.startsWith('//')));
    console.log(header.map((l) => l.replace(/^\/\/ ?/, '')).join('\n'));
    return 0;
  }
  const command = positionals[0];
  if (command === 'build') {
    buildReactExample(webDir, process.env);
    return 0;
  }
  const ports = {} as EmbedPorts;
  for (const { name } of EMBED_HOSTS) {
    const port = Number(o[name]);
    if (!Number.isInteger(port) || port <= 0 || port > 65_535) throw new Error(`--${name} PORT is needed (a TCP port)`);
    ports[name] = port;
  }
  if (command === 'toml') {
    process.stdout.write(embedToml(ports));
    return 0;
  }
  if (command === 'serve') {
    for (const need of ['agent-file', 'since', 'server-port', 'log-dir'] as const) {
      if (o[need] === undefined) throw new Error(`serve needs --${need}`);
    }
    return serve(webDir, ports, o);
  }
  throw new Error(`unknown command ${JSON.stringify(command)}: build, toml or serve (--help)`);
}

if (import.meta.main) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (e: unknown) => {
      console.error(`embed-hosts: ${e instanceof Error ? e.message : String(e)}`);
      process.exit(1);
    },
  );
}
