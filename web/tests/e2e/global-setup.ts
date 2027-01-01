// Starts a test sshd (`salsa-dev testenv sshd`) and `salsa serve --dev` on a free port for the
// whole run, with two targets for that sshd: `dev-ssh` (the right host-key pin) and
// `dev-ssh-badpin` (a wrong one). Exposes the server's URL to the tests as SALSA_URL, its state
// directory (which holds `dev-agent.json`) as SALSA_E2E_STATE, the `salsa` it started as
// SALSA_E2E_BIN, and the `salsa-dev` it used as SALSA_E2E_DEV_BIN. Remote
// programs may write the clipboard (`[terminal] osc52 = "allow-write"`), so that the browser's
// clipboard path can be tested; the default policy is tested black-box by the gate.
// Every server it starts serves a copy of web/dist taken as the run starts (web-root.ts), so a
// build in the same checkout meanwhile can't answer the suite's pages with 404s.
//
// It also starts a test IdP (`salsa-dev testenv idp`) and a login-mode `salsa serve` at
// https://localhost:PORT (SALSA_LOGIN_URL), whose inventory has `dev-ssh` (role ops), `lab-ssh`
// (role lab) and `prod-ssh` (role prod, tagged prod, so that the built-in policy holds its
// commands) on the same sshd, with alice granted ops, bob lab, dave (whose tests
// narrow an app's targets, so need two) ops and lab, and erin prod. Its config
// names `[admin] roles = ["admin"]`, with frank granted admin and grace staff, the role of the
// target frank makes in the app's tests. Henry, iris, jack, kate, liam
// and mona are granted ops, for the preferences tests, which each change one user's preferences.
// quinn is granted auditor (no `[recording]` table: the auditor role is `auditor`), for
// the recordings' readers test, which alone signs in as quinn.
// The grants are fixed for the run: the suite runs in parallel workers.
// The `--dev` server's policy is the built-in one and `e2e-watched`, a `@require_observer` permit
// for targets tagged `watched` (watch.spec.ts's own targets).
// With SALSA_E2E_LOGIN_NODES=N (2 to 9; by default 1), that login-mode server is N nodes of one
// instance: nodes 2…N join with `salsa node token` and `salsa serve --join`, on
// node 1's store, each on a port of its own, and SALSA_LOGIN_URL is a front that sends each new
// connection to the next node in turn, as a load balancer does. SALSA_E2E_LOGIN_STATE is node 1's.
//
// With SALSA_E2E_NODES=N (2 to 9; by default 1), the `--dev` server (SALSA_URL) is N nodes too, and
// the login-mode server is unless SALSA_E2E_LOGIN_NODES says otherwise. Each cluster is
// tools/harness/cluster's (as `just dev-cluster` runs one), node 1 on the state directory the
// variables name, the others joined to it, SALSA_URL and SALSA_LOGIN_URL its front. Each node's log lines start `[nI]`, and each front writes a
// line for each connection, naming its node, into SALSA_E2E_FRONT_LOGS' directory (`front-dev.jsonl`,
// `front-login.jsonl`; tools/e2e-run names its run's), which a failed try's report reads. WebTransport
// is off on them: a front carries TCP alone. SALSA_E2E_DEV_NODES lists the `--dev` cluster's nodes'
// own URLs, where helpers.ts's devGet asks for a dev endpoint of a session another node holds. SALSA_E2E_STORE=postgres puts those two servers each on a
// throwaway Postgres of its own (tools/harness/dev-store, `[store] url`), not salsa.db; the
// `cluster.e2e` check (checks/cluster) runs its specs with both, three nodes on Postgres. The other
// servers stay one each, on salsa.db.
//
// The sshd trusts each server's user CA (`keys/ssh-user-ca.pub` in its state directory), and lists
// the principals of the run's own targets, dev-ssh, dev-ssh-badpin, lab-ssh and prod-ssh: sessions
// log in with certificates. A test's own ssh target comes from `sshTargetFor` (or
// `sshTargetName`) in desktop-helpers.ts, which appends its principal to the sshd's principals
// file as it names it (sshd reads the file at each login): no test's name is listed here.
//
// For keyboard-interactive prompts and vaulted passwords it starts a russh test server
// (`salsa-dev testenv authsshd`) and a second `salsa serve --dev` (SALSA_AUTH_URL), with
// `[ssh] prompt_timeout_s = 10` and these targets on it: kbd-otp (the certificate, then a code
// and a PIN), kbd-two (two rounds), kbd-markup (prompt text that looks like markup) and pw-vault
// (a password from the vault secret e2e-password, which only the tests know: SALSA_E2E_PASSWORD),
// and up-pw (a wrong vaulted password) and up-cert (the certificate alone) on an account that
// lists every method as upstream OpenSSH's default does (publickey, password and
// keyboard-interactive after each refusal), whose principals aren't listed; and kbd-watch, which
// lets an agent in on its certificate alone and asks a person a code after theirs (an account's
// `alone`), for watching a tty job on a target whose login asks.
// The first server's targets stay as they were. The second also has `[recording] mode =
// "fail_closed"` and `freeze_after_s = 5`, for the paused-input test: its prompt tests
// are unaffected, since a session waiting at a prompt has recorded nothing, and so has no lag.

import type { FullConfig } from '@playwright/test';
import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { appendFileSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import { heldPort, onHeldPort } from './app-held-port.ts';
import { buildReactExample, EMBED_HOSTS, type EmbedHostName, type EmbedPorts, embedToml, embedUrl, MINIMAL, spawnEmbedHost, TAKE_OVER } from './embed-hosts.ts';
import { MARKUP_INSTRUCTION, MARKUP_PROMPT, OTP_CODE, OTP_PIN, TWO_FIRST, TWO_SECOND, WATCH_CODE } from './auth-accounts.ts';
import { copyWebBuild, webRoot } from './web-root.ts';

const STARTUP_TIMEOUT_MS = 15_000;
/** The preferences tests' users. */
const PREFS_USERS = ['henry', 'iris', 'jack', 'kate', 'liam', 'mona'] as const;
/** The recent targets test's users, one per repeat: ops and lab, so two targets. */
const RECENT_USERS = ['ruth', 'seth', 'tara'] as const;
/** The command palette test's users, one per worker: ops, so a target of the test's own. */
const PALETTE_USERS = ['abe', 'bea', 'cal', 'dot', 'eli', 'fay'] as const;
/** A pin that matches no host key. */
const WRONG_PIN = 'SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA';

/** A test SSH server, as `testenv authsshd --json` prints it. */
interface AuthSshd {
  port: number;
  host_key_sha256: string;
  user_ca_keys: string;
  principals: string;
}

/** `testenv sshd --json`: an AuthSshd with the one user it serves, and its directory. */
interface Sshd extends AuthSshd {
  user: string;
  dir: string;
}

/** The sshd trusts the user CA of the server whose state directory is `stateDir`. */
function trust(sshd: AuthSshd, stateDir: string): void {
  appendFileSync(sshd.user_ca_keys, readFileSync(path.join(stateDir, 'keys', 'ssh-user-ca.pub'), 'utf8'));
}

/** Starts `bin args…` and resolves with the first line it prints. */
function firstLine(bin: string, child: ChildProcess): Promise<string> {
  return new Promise<string>((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error(`${bin} printed nothing within ${STARTUP_TIMEOUT_MS} ms`)),
      STARTUP_TIMEOUT_MS,
    );
    child.once('error', (e) => reject(new Error(`could not start ${bin}: ${e.message}`)));
    child.once('exit', (code) => reject(new Error(`${bin} exited (${code}) before it was ready`)));
    createInterface({ input: child.stdout! }).once('line', (l) => {
      clearTimeout(timer);
      child.removeAllListeners('exit');
      resolve(l);
    });
  });
}

/** Whether a TCP listener can bind 127.0.0.1:`port` (0: any), and the port it got. */
function tryPort(port: number): Promise<number | null> {
  return new Promise((resolve) => {
    const server = createServer();
    server.once('error', () => resolve(null));
    server.listen(port, '127.0.0.1', () => {
      const address = server.address();
      server.close(() => resolve(typeof address === 'object' && address !== null ? address.port : null));
    });
  });
}

/** A free TCP port on 127.0.0.1 for an example host (embed-hosts.ts), which binds it itself after
 * other servers start (a salsa serve's port is a `heldPort()`, which nothing can take meanwhile).
 * It is below the kernel's ephemeral range (`ip_local_port_range`), so that no connection's source
 * port and no bind to port 0 can take it between this pick and that bind: a port from the range
 * could be (a full gate saw the plain example's bind fail with EADDRINUSE). Outside Linux, any
 * free port. */
async function freePort(): Promise<number> {
  const FLOOR = 20_000;
  let low = 0;
  try {
    low = Number(readFileSync('/proc/sys/net/ipv4/ip_local_port_range', 'utf8').trim().split(/\s+/)[0]);
  } catch {
    // Not Linux: no range to read.
  }
  if (Number.isInteger(low) && low > FLOOR + 1_000) {
    for (let i = 0; i < 100; i++) {
      const port = await tryPort(FLOOR + Math.floor(Math.random() * (low - FLOOR)));
      if (port !== null) return port;
    }
  }
  const port = await tryPort(0);
  if (port === null) throw new Error('no free TCP port on 127.0.0.1');
  return port;
}

/** A free port (`freePort`) other than those `taken`: each is free when picked, not held, so a
 * second pick may return the first's (a check saw the same origin listed twice in `[embed]`, which
 * the server refuses). */
async function freePortBut(taken: readonly number[]): Promise<number> {
  for (;;) {
    const port = await freePort();
    if (!taken.includes(port)) return port;
  }
}

/** Runs `salsa ARGS…`, with `input` on stdin, and fails the setup unless it succeeds. */
function salsa(bin: string, args: string[], env: NodeJS.ProcessEnv, input?: string): void {
  const result = spawnSync(bin, args, { env, encoding: 'utf8', ...(input === undefined ? {} : { input }) });
  if (result.status !== 0) throw new Error(`salsa ${args.join(' ')} failed: ${result.stderr}`);
}

interface Idp {
  issuer: string;
  client_id: string;
  client_secret_file: string;
  ca_file: string;
}

/** A count of nodes, 1 to 9, from the variable `name`, else `fallback`. */
function nodesOf(name: string, fallback: string): number {
  const text = process.env[name] ?? fallback;
  const n = Number(text);
  if (!Number.isInteger(n) || n < 1 || n > 9) throw new Error(`${name} must be 1 to 9, not ${text}`);
  return n;
}

/** How many nodes the `--dev` server is: SALSA_E2E_NODES, 1 to 9. */
function devNodes(): number {
  return nodesOf('SALSA_E2E_NODES', '1');
}

/** How many nodes the login-mode server is: SALSA_E2E_LOGIN_NODES, else SALSA_E2E_NODES, 1 to 9. */
function loginNodes(): number {
  return nodesOf('SALSA_E2E_LOGIN_NODES', String(devNodes()));
}

const ROOT = fileURLToPath(new URL('../../..', import.meta.url));

/** The `[store]` table of the server whose state directory is `stateDir`: none (salsa.db), or with
 * SALSA_E2E_STORE=postgres a throwaway Postgres of that directory's own (tools/harness/dev-store,
 * which writes its `store-path`, so the CLIs given the directory reach it too). global-teardown.ts
 * stops it (SALSA_E2E_STORES), and dev-store's watcher does when this run ends however it ends. */
function storeToml(stateDir: string, env: NodeJS.ProcessEnv): string {
  const store = process.env['SALSA_E2E_STORE'] ?? 'sqlite';
  if (store === 'sqlite') return '';
  if (store !== 'postgres') throw new Error(`SALSA_E2E_STORE must be sqlite or postgres, not ${store}`);
  const done = spawnSync(
    'python3',
    ['-I', path.join(ROOT, 'tools/harness/dev-store'), 'start', stateDir, '--owner', String(process.pid)],
    { env: { ...env, SALSA_DEV_STORE: 'postgres' }, encoding: 'utf8' },
  );
  if (done.status !== 0) throw new Error(`tools/harness/dev-store start ${stateDir} failed: ${done.stderr}`);
  process.env['SALSA_E2E_STORES'] = [process.env['SALSA_E2E_STORES'], stateDir].filter(Boolean).join(',');
  return done.stdout;
}

/** Where a front's log goes: SALSA_E2E_FRONT_LOGS' directory (tools/e2e-run's run), else the system's. */
function frontLog(name: string): string {
  let dir = process.env['SALSA_E2E_FRONT_LOGS'];
  if (!dir) {
    // global-teardown.ts removes a directory of the run's own.
    dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-fronts-'));
    process.env['SALSA_E2E_FRONT_LOGS'] = dir;
    process.env['SALSA_E2E_FRONT_TMP'] = dir;
  }
  return path.join(dir, `front-${name}.jsonl`);
}

/** Resolves once `child` prints a line starting with `ready`, passing every line it prints on to
 * this run's stderr (a cluster's nodes' `[nI]` lines). */
function readyLine(what: string, child: ChildProcess, ready: string, timeoutMs: number): Promise<string> {
  return new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${what} wasn't ready within ${timeoutMs} ms`)), timeoutMs);
    child.once('error', (e) => reject(new Error(`could not start ${what}: ${e.message}`)));
    child.once('exit', (code) => reject(new Error(`${what} exited (${code}) before it was ready`)));
    createInterface({ input: child.stdout! }).on('line', (l) => {
      process.stderr.write(`${l}\n`);
      if (!l.startsWith(ready)) return;
      clearTimeout(timer);
      child.removeAllListeners('exit');
      resolve(l);
    });
  });
}

/** `nodes` nodes of one instance, node 1 on `stateDir` with `configFile` (tools/harness/cluster
 * serve), and a front on `front` (a `heldPort()`, whose sockets the cluster takes) that sends each
 * new connection to the next in turn. The nodes' ports are the cluster's own, held from its pick
 * until each node takes its own. Resolves with the cluster's pid once every node listens; its other
 * nodes' state directories are listed in SALSA_E2E_NODE_DIRS for global-teardown.ts. */
async function startCluster(
  name: 'dev' | 'login',
  bin: string,
  stateDir: string,
  configFile: string,
  nodes: number,
  front: number,
  env: NodeJS.ProcessEnv,
  publicUrl?: string,
): Promise<number> {
  const child = spawn(
    ...onHeldPort(front, 'python3', ['-I', path.join(ROOT, 'tools/harness/cluster'), 'serve', '--nodes', String(nodes),
      '--state', stateDir, '--front', String(front), '--config', configFile,
      ...(publicUrl ? ['--public-url', publicUrl] : ['--dev']), '--web-root', webRoot(), '--front-log', frontLog(name),
      '--', '--webtransport', 'off']),
    { stdio: ['ignore', 'pipe', 'inherit'], env: { ...env, SALSA_BIN: bin } },
  );
  const dirs = Array.from({ length: nodes - 1 }, (_, k) => `${stateDir}-node${k + 2}`);
  process.env['SALSA_E2E_NODE_DIRS'] = [process.env['SALSA_E2E_NODE_DIRS'], ...dirs].filter(Boolean).join(',');
  // Node 1 starts, then the others join it one at a time: a minute or two on a loaded machine.
  await readyLine(`the ${name} server's ${nodes} nodes (tools/harness/cluster)`, child, 'cluster: ready:', 180_000);
  return child.pid!;
}

/** The test IdP and a login-mode server for the identity specs. */
async function startLogin(bin: string, devBin: string, sshd: Sshd, embedPorts: EmbedPorts, env: NodeJS.ProcessEnv): Promise<void> {
  // Held until its server (or the cluster's front) takes it: the IdP's redirect URI names it first.
  const port = heldPort();
  const nodes = loginNodes();
  const publicUrl = `https://localhost:${port}`;
  const idpChild = spawn(
    devBin,
    ['testenv', 'idp', '--json', '--redirect-uri', `${publicUrl}/auth/oidc/callback`],
    { stdio: ['ignore', 'pipe', 'inherit'], env },
  );
  process.env['SALSA_E2E_IDP_PID'] = String(idpChild.pid);
  const idp = JSON.parse(await firstLine(devBin, idpChild)) as Idp;

  const stateDir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-login-'));
  process.env['SALSA_E2E_LOGIN_STATE'] = stateDir;
  const state = ['--state-dir', stateDir];
  // First: the CLIs below write the targets and grants to the store it names.
  const store = storeToml(stateDir, env);
  for (const [name, role, tags] of [
    ['dev-ssh', 'ops', []],
    ['lab-ssh', 'lab', []],
    ['prod-ssh', 'prod', ['--tag', 'prod']],
  ] as const) {
    salsa(
      bin,
      ['target', 'add', name, '--host', '127.0.0.1', '--port', String(sshd.port), '--user', sshd.user,
        '--host-key', sshd.host_key_sha256, '--role', role, ...tags, ...state],
      env,
    );
  }
  salsa(bin, ['user', 'grant', 'alice@example.test', 'ops', ...state], env);
  salsa(bin, ['user', 'grant', 'bob@example.test', 'lab', ...state], env);
  salsa(bin, ['user', 'grant', 'dave@example.test', 'ops', 'lab', ...state], env);
  salsa(bin, ['user', 'grant', 'erin@example.test', 'prod', ...state], env);
  salsa(bin, ['user', 'grant', 'frank@example.test', 'admin', ...state], env);
  salsa(bin, ['user', 'grant', 'grace@example.test', 'staff', ...state], env);
  salsa(bin, ['user', 'grant', 'quinn@example.test', 'auditor', ...state], env);
  // The preferences tests' six users, one per test per repeat (`repeatEachIndex`).
  for (const name of PREFS_USERS) salsa(bin, ['user', 'grant', `${name}@example.test`, 'ops', ...state], env);
  for (const name of RECENT_USERS) salsa(bin, ['user', 'grant', `${name}@example.test`, 'ops', 'lab', ...state], env);
  for (const name of PALETTE_USERS) salsa(bin, ['user', 'grant', `${name}@example.test`, 'ops', ...state], env);
  // The key an application's backend shares with the server (its specs make
  // blobs under it), and where the connections of its blobs may go: the run's sshd and desktops.
  const guacamoleKey = randomBytes(16).toString('hex');
  // Its absolute path: a cluster's nodes 2 and 3 take the config in state directories of their own,
  // where a path relative to it names no file (tools/harness/cluster's node_config).
  const guacamoleKeyFile = path.join(stateDir, 'guacamole-json-key');
  writeFileSync(guacamoleKeyFile, `${guacamoleKey}\n`, { mode: 0o600 });
  process.env['SALSA_E2E_GUACAMOLE_JSON_KEY'] = guacamoleKey;
  // The origin of an application that frames Guacamole's address
  // (a port its spec serves the application on), which `[embed]` lists, and no other. The
  // principal is there for the table's form: no one mints embed tickets on this server.
  const appPort = await freePortBut(Object.values(embedPorts));
  process.env['SALSA_E2E_GUACAMOLE_APP_PORT'] = String(appPort);
  const framer = embedUrl(appPort).replace(/\/$/, '');
  const configFile = path.join(stateDir, 'salsa.toml');
  writeFileSync(
    configFile,
    [
      '[guacamole_json]',
      `secret_key_file = ${JSON.stringify(guacamoleKeyFile)}`,
      'cidrs = ["127.0.0.1/32"]',
      '',
      '[embed]',
      `origins = [${JSON.stringify(framer)}]`,
      'principals = ["portal"]',
      '',
      '[oidc]',
      `issuer = ${JSON.stringify(idp.issuer)}`,
      `client_id = ${JSON.stringify(idp.client_id)}`,
      `client_secret_file = ${JSON.stringify(idp.client_secret_file)}`,
      `ca_file = ${JSON.stringify(idp.ca_file)}`,
      '',
      '[dialer]',
      'allow_loopback = true',
      '',
      '[admin]',
      'roles = ["admin"]',
      // Frank signs in through the IdP, not with a passkey; app-step-up.spec.ts
      // has a server of its own with step-up on.
      'step_up = false',
      '',
      store,
    ].join('\n'),
  );
  if (nodes > 1) {
    // tools/harness/cluster's nodes behind a front on the public URL's port.
    const pid = await startCluster('login', bin, stateDir, configFile, nodes, port, env, publicUrl);
    trust(sshd, stateDir);
    process.env['SALSA_E2E_LOGIN_PID'] = String(pid);
    process.env['SALSA_LOGIN_URL'] = publicUrl;
    return;
  }
  const child = spawn(
    ...onHeldPort(port, bin, ['serve', '--listen', `127.0.0.1:${port}`, '--public-url', publicUrl, ...state,
      '--web-root', webRoot(), '--config', configFile]),
    { stdio: ['ignore', 'pipe', 'inherit'], env },
  );
  const startup = JSON.parse(await firstLine(bin, child)) as { event: string; pid: number };
  if (startup.event !== 'listening') throw new Error(`unexpected login-mode startup line: ${JSON.stringify(startup)}`);
  trust(sshd, stateDir);
  process.env['SALSA_E2E_LOGIN_PID'] = String(startup.pid);
  process.env['SALSA_LOGIN_URL'] = publicUrl;
}

/** The authsshd and the `--dev` server for the keyboard-interactive and vaulted-password specs. */
async function startAuth(bin: string, devBin: string, env: NodeJS.ProcessEnv): Promise<void> {
  const stateDir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-auth-'));
  process.env['SALSA_E2E_AUTH_STATE'] = stateDir;
  const password = randomBytes(18).toString('base64url');
  process.env['SALSA_E2E_PASSWORD'] = password;
  const prompt = (text: string, echo: boolean, answer: string) => ({ prompt: text, echo, answer });
  const accounts = {
    accounts: [
      {
        user: 'otp',
        methods: ['publickey', 'keyboard-interactive'],
        rounds: [
          {
            instruction: "Salsa's test server asks for a code and a PIN.",
            prompts: [prompt('Verification code: ', true, OTP_CODE), prompt('PIN: ', false, OTP_PIN)],
          },
        ],
      },
      {
        user: 'two',
        methods: ['keyboard-interactive'],
        rounds: [{ prompts: [prompt('First: ', false, TWO_FIRST)] }, { prompts: [prompt('Second: ', true, TWO_SECOND)] }],
      },
      {
        user: 'markup',
        methods: ['keyboard-interactive'],
        rounds: [{ instruction: MARKUP_INSTRUCTION, prompts: [prompt(MARKUP_PROMPT, true, OTP_CODE)] }],
      },
      {
        user: 'watched',
        methods: ['publickey', 'keyboard-interactive'],
        alone: ['agent:'],
        rounds: [{ instruction: 'A person signs in with a code.', prompts: [prompt('Watch code: ', false, WATCH_CODE)] }],
      },
      { user: 'pw', methods: ['password'], password },
      { user: 'upstream', methods: ['password'], password, offers: ['publickey', 'password', 'keyboard-interactive'] },
    ],
  };
  // Beside the state directory, not in it: the accounts hold the password and the answers.
  const accountsDir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-accounts-'));
  process.env['SALSA_E2E_ACCOUNTS'] = accountsDir;
  const accountsFile = path.join(accountsDir, 'accounts.json');
  writeFileSync(accountsFile, JSON.stringify(accounts), { mode: 0o600 });
  const authChild = spawn(devBin, ['testenv', 'authsshd', '--json', '--config', accountsFile], {
    stdio: ['ignore', 'pipe', 'inherit'],
    env,
  });
  process.env['SALSA_E2E_AUTHSSHD_PID'] = String(authChild.pid);
  const auth = JSON.parse(await firstLine(devBin, authChild)) as AuthSshd;
  salsa(bin, ['secret', 'set', 'e2e-password', '--target', 'pw-vault', '--state-dir', stateDir], env, `${password}\n`);
  salsa(bin, ['secret', 'set', 'e2e-up-wrong', '--target', 'up-pw', '--state-dir', stateDir], env, `${password}-not\n`);
  const configFile = path.join(stateDir, 'salsa.toml');
  writeFileSync(
    configFile,
    '[ssh]\nprompt_timeout_s = 10\n\n[recording]\nmode = "fail_closed"\nfreeze_after_s = 5\n\n' +
      target('kbd-otp', auth, 'otp') +
      target('kbd-two', auth, 'two') +
      target('kbd-markup', auth, 'markup') +
      target('kbd-watch', auth, 'watched') +
      target('pw-vault', auth, 'pw', auth.host_key_sha256, 'password_ref = "e2e-password"') +
      target('up-pw', auth, 'upstream', auth.host_key_sha256, 'password_ref = "e2e-up-wrong"') +
      target('up-cert', auth, 'upstream'),
  );
  const child = spawn(
    bin,
    ['serve', '--dev', '--listen', '127.0.0.1:0', '--state-dir', stateDir, '--web-root', webRoot(),
      '--config', configFile],
    { stdio: ['ignore', 'pipe', 'inherit'], env },
  );
  const startup = JSON.parse(await firstLine(bin, child)) as { event: string; url: string; pid: number };
  if (startup.event !== 'listening') throw new Error(`unexpected auth server startup line: ${JSON.stringify(startup)}`);
  process.env['SALSA_E2E_AUTH_PID'] = String(startup.pid);
  process.env['SALSA_AUTH_URL'] = startup.url;
  trust(auth, stateDir);
  appendFileSync(auth.principals, 'kbd-otp/otp\nkbd-watch/watched\n');
}

/** A `[[target]]` table for `user` on `sshd`, pinned to `pin`, with `extra` lines after it. */
function target(name: string, sshd: AuthSshd, user: string, pin = sshd.host_key_sha256, extra = ''): string {
  return [
    '[[target]]',
    `name = ${JSON.stringify(name)}`,
    'kind = "ssh"',
    'host = "127.0.0.1"',
    `port = ${sshd.port}`,
    `user = ${JSON.stringify(user)}`,
    `host_key_sha256 = ${JSON.stringify(pin)}`,
    ...(extra ? [extra] : []),
    '',
  ].join('\n');
}

/** A third `--dev` server, with `--webtransport blackhole`: it offers
 * WebTransport and never answers it, so its pages fall back to WSS. Its one target is `dev-ssh`,
 * on the run's sshd. */
async function startBlackhole(bin: string, sshd: Sshd, env: NodeJS.ProcessEnv): Promise<void> {
  const stateDir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-blackhole-'));
  process.env['SALSA_E2E_BLACKHOLE_STATE'] = stateDir;
  const configFile = path.join(stateDir, 'salsa.toml');
  writeFileSync(configFile, target('dev-ssh', sshd, sshd.user));
  const child = spawn(
    bin,
    ['serve', '--dev', '--listen', '127.0.0.1:0', '--webtransport', 'blackhole', '--state-dir', stateDir,
      '--web-root', webRoot(), '--config', configFile],
    { stdio: ['ignore', 'pipe', 'inherit'], env },
  );
  const line = await firstLine(bin, child);
  const startup = JSON.parse(line) as { event: string; url: string; webtransport: string | null; pid: number };
  if (startup.event !== 'listening' || startup.webtransport !== `${startup.url}/swp`) {
    throw new Error(`unexpected black-hole startup line: ${line}`);
  }
  process.env['SALSA_E2E_BLACKHOLE_PID'] = String(startup.pid);
  process.env['SALSA_BLACKHOLE_URL'] = startup.url;
  trust(sshd, stateDir);
}

/** A `--dev` server with its own `[rdp]` config, `toml`. Its targets are the tests' own, added to
 * its inventory (`SALSA_E2E_<NAME>_STATE`); its pid and URL are `SALSA_E2E_<NAME>_PID` and
 * `SALSA_<NAME>_URL`. */
async function startConfigured(
  name: 'lean' | 'video' | 'broker',
  toml: string,
  bin: string,
  env: NodeJS.ProcessEnv,
): Promise<void> {
  const NAME = name.toUpperCase();
  const stateDir = mkdtempSync(path.join(tmpdir(), `salsa-e2e-${name}-`));
  process.env[`SALSA_E2E_${NAME}_STATE`] = stateDir;
  const configFile = path.join(stateDir, 'salsa.toml');
  writeFileSync(configFile, toml);
  const child = spawn(
    bin,
    ['serve', '--dev', '--listen', '127.0.0.1:0', '--state-dir', stateDir, '--web-root', webRoot(),
      '--config', configFile],
    { stdio: ['ignore', 'pipe', 'inherit'], env },
  );
  const line = await firstLine(bin, child);
  const startup = JSON.parse(line) as { event: string; url: string; pid: number };
  if (startup.event !== 'listening') throw new Error(`unexpected ${name} startup line: ${line}`);
  process.env[`SALSA_E2E_${NAME}_PID`] = String(startup.pid);
  process.env[`SALSA_${NAME}_URL`] = startup.url;
}

/** The example hosts (embed-hosts.ts), each
 * on its own port, as the main server's dev principal, for dev-ssh, the tests' vnc testenvs and the
 * embed tests' own names, with their output to a file of their own. */
async function startEmbedHosts(webDir: string, stateDir: string, ports: EmbedPorts & { minimal: number; take_over: number }, env: NodeJS.ProcessEnv): Promise<void> {
  const vars: Record<EmbedHostName | typeof MINIMAL | typeof TAKE_OVER, { url: string; pid: string; log: string }> = {
    plain: { url: 'SALSA_EMBED_HOST_URL', pid: 'SALSA_E2E_EMBED_PID', log: 'SALSA_EMBED_HOST_LOG' },
    react: { url: 'SALSA_EMBED_REACT_URL', pid: 'SALSA_E2E_EMBED_REACT_PID', log: 'SALSA_EMBED_REACT_LOG' },
    iframe: { url: 'SALSA_EMBED_IFRAME_URL', pid: 'SALSA_E2E_EMBED_IFRAME_PID', log: 'SALSA_EMBED_IFRAME_LOG' },
    minimal: { url: 'SALSA_EMBED_MINIMAL_URL', pid: 'SALSA_E2E_EMBED_MINIMAL_PID', log: 'SALSA_EMBED_MINIMAL_LOG' },
    take_over: { url: 'SALSA_EMBED_TAKE_OVER_URL', pid: 'SALSA_E2E_EMBED_TAKE_OVER_PID', log: 'SALSA_EMBED_TAKE_OVER_LOG' },
  };
  for (const name of [...EMBED_HOSTS.map((h) => h.name), MINIMAL, TAKE_OVER] as const) {
    const host = spawnEmbedHost(webDir, name, {
      port: ports[name],
      agentFile: path.join(stateDir, 'dev-agent.json'),
      targets: ['dev-ssh', 'vnc-*', 'embed-*'],
      log: path.join(stateDir, `embed-${name}.log`),
      env,
    });
    process.env[vars[name].pid] = String(host.child.pid);
    process.env[vars[name].url] = await host.ready;
    process.env[vars[name].log] = host.log;
  }
}

/** Takes the machine's lock for this run, where there is one: `GATE_TURN` names a command that
 * holds a machine-wide lock (`$GATE_TURN --why TEXT --hold` prints a line once it has it, and
 * gives it back when its stdin closes), and unset, as it is by default, nothing is taken. With
 * one, this waits as long as it takes while a `just gate` or another browser run has it: two whole
 * suites side by side, or one beside a check's builds and Rust tests, load the machine past what
 * the tests' deadlines assume. Under a `just gate` or `just e2e` (both set GATE_TURN_HELD) the run
 * is in the turn already. The turn is held by a child that gives it back when global-teardown.ts stops it, or when this process ends
 * and its stdin closes, however it ends. While it waits it says what for, on stderr. */
async function takeTurn(webDir: string): Promise<void> {
  const [command, ...words] = (process.env['GATE_TURN'] ?? '').split(/\s+/).filter((w) => w !== '');
  if (process.env['GATE_TURN_HELD'] || command === undefined) return;
  const child = spawn(command, [...words, '--why', `playwright test in ${webDir}`, '--hold'], {
    cwd: webDir,
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  await new Promise<void>((resolve, reject) => {
    child.once('error', (e) => reject(new Error(`could not start GATE_TURN's command (\`${command}\`): ${e.message}`)));
    child.once('exit', (code) => reject(new Error(`GATE_TURN's command (\`${command}\`) exited (${code}) before it took the turn`)));
    createInterface({ input: child.stdout! }).once('line', () => {
      child.removeAllListeners('exit');
      resolve();
    });
  });
  process.env['SALSA_E2E_TURN_PID'] = String(child.pid);
  process.env['GATE_TURN_HELD'] = `playwright test in ${webDir}`;
  // Neither keeps the runner alive: its end is what gives the turn back.
  child.unref();
  child.stdout!.destroy();
  (child.stdin as Socket).unref();
}

export default async function globalSetup(config: FullConfig): Promise<void> {
  const webDir = path.dirname(config.configFile ?? path.join(process.cwd(), 'playwright.config.ts'));
  await takeTurn(webDir);
  // The servers serve a copy of web/dist taken now, in the turn (web-root.ts): a build in this
  // checkout from here on can't reach them.
  copyWebBuild();
  const bin = process.env['SALSA_BIN'] ?? path.resolve(webDir, '../target/debug/salsa');
  const devBin = process.env['SALSA_DEV_BIN'] ?? path.resolve(webDir, '../target/debug/salsa-dev');
  const stateDir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-'));
  // Logs go to stderr; warnings and errors only, unless RUST_LOG says otherwise.
  const env = { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'warn' };

  // The principals the sshd accepts at first, NAME/USER for each `--target NAME`: the run's own
  // targets. A test's own target is `sshTargetFor`'s, which lists its principal itself.
  const sshdChild = spawn(
    devBin,
    ['testenv', 'sshd', '--json', '--target', 'dev-ssh', '--target', 'dev-ssh-badpin', '--target', 'lab-ssh',
      '--target', 'prod-ssh'],
    { stdio: ['ignore', 'pipe', 'inherit'], env },
  );
  process.env['SALSA_E2E_SSHD_PID'] = String(sshdChild.pid);
  const sshd = JSON.parse(await firstLine(devBin, sshdChild)) as Sshd;
  // What an admin types for the sshd's targets in the app: its port, user and pin; and
  // its principals file, which the helpers read to say why a target's login was refused.
  process.env['SALSA_E2E_SSHD'] = JSON.stringify({
    port: sshd.port,
    user: sshd.user,
    host_key_sha256: sshd.host_key_sha256,
    principals: sshd.principals,
    // For a spec that starts a server of its own (app-session-outage): the file of user CAs the
    // sshd trusts, to which it appends its server's.
    user_ca_keys: sshd.user_ca_keys,
    // Its host key's public line, as a Guacamole connection's host-key holds it.
    host_key: readFileSync(path.join(sshd.dir, 'ssh_host_ed25519_key.pub'), 'utf8').trim(),
  });

  // The plain example's port: another origin, which [embed] lists.
  const plain = await freePort();
  const react = await freePortBut([plain]);
  const embedPorts: EmbedPorts = { plain, react, iframe: await freePortBut([plain, react]) };
  const minimal = await freePortBut(Object.values(embedPorts));
  const takeOver = await freePortBut([...Object.values(embedPorts), minimal]);
  const configFile = path.join(stateDir, 'salsa.toml');
  writeFileSync(
    configFile,
    `${embedToml(embedPorts, ['dev'], [minimal, takeOver])}\n` +
    // Forced Epochs (off by default) follow each target's probe since
    // Desktop-epochs.spec.ts probes its targets, whose testenvs reset in-channel.
    '[terminal]\nosc52 = "allow-write"\n\n' +
      // SALSA_E2E_GPU_TOML: a [gpu] table for this server, so that the
      // measures run the @video-perf test through the GPU broker.
      (process.env['SALSA_E2E_GPU_TOML'] ? `${process.env['SALSA_E2E_GPU_TOML']}\n\n` : '') +
      target('dev-ssh', sshd, sshd.user) +
      target('dev-ssh-badpin', sshd, sshd.user, WRONG_PIN) +
      storeToml(stateDir, env),
  );
  process.env['SALSA_E2E_STATE'] = stateDir;
  // The binaries, for tests that run `salsa exec` against it, and make API requests as its dev
  // principal.
  process.env['SALSA_E2E_BIN'] = bin;
  process.env['SALSA_E2E_DEV_BIN'] = devBin;
  const nodes = devNodes();
  if (nodes > 1) {
    // Its front's URL is the run's; node 1's dev agent (dev-agent.json) names node 1's own.
    const front = heldPort();
    process.env['SALSA_E2E_PID'] = String(await startCluster('dev', bin, stateDir, configFile, nodes, front, env));
    process.env['SALSA_URL'] = `https://127.0.0.1:${front}`;
    // Each node's own URL (dev-cluster.json, which the cluster writes in node 1's state directory),
    // for the dev endpoints of a session that another node holds (helpers.ts's devGet).
    const described = JSON.parse(readFileSync(path.join(stateDir, 'dev-cluster.json'), 'utf8')) as { nodes: { url: string }[] };
    process.env['SALSA_E2E_DEV_NODES'] = described.nodes.map((n) => n.url).join(',');
  } else {
    const child = spawn(
      bin,
      [
        'serve',
        '--dev',
        '--listen',
        '127.0.0.1:0',
        '--state-dir',
        stateDir,
        '--web-root',
        webRoot(),
        '--config',
        configFile,
      ],
      { stdio: ['ignore', 'pipe', 'inherit'], env },
    );
    const line = await firstLine(bin, child);
    const startup = JSON.parse(line) as { event: string; url: string; webtransport: string | null; pid: number };
    // It serves WebTransport on its port's UDP side: pages race the two transports.
    if (
      startup.event !== 'listening' ||
      !startup.url.startsWith('https://127.0.0.1:') ||
      startup.webtransport !== `${startup.url}/swp`
    ) {
      throw new Error(`unexpected startup line: ${line}`);
    }
    process.env['SALSA_URL'] = startup.url;
    process.env['SALSA_E2E_PID'] = String(startup.pid);
  }
  trust(sshd, stateDir);
  // require_observer (watch.spec.ts): the `--dev` server's policy is the built-in one and a permit
  // that lets an agent use a desktop's pointer and keyboard, and type into a job, on a target tagged
  // `watched` only while a person watches. Set here, once: the policy is the server's, and the
  // suite's workers share the server.
  const builtIn = spawnSync(bin, ['policy', 'show', '--built-in'], { env, encoding: 'utf8' });
  if (builtIn.status !== 0) throw new Error(`salsa policy show --built-in failed: ${builtIn.stderr}`);
  const policyFile = path.join(stateDir, 'e2e-policy.cedar');
  writeFileSync(
    policyFile,
    `${builtIn.stdout}
@id("e2e-watched")
@require_observer
permit (principal, action in [Salsa::Action::"pointer", Salsa::Action::"keyboard", Salsa::Action::"shell.write"], resource)
when { resource.tags.contains("watched") };
`,
  );
  salsa(bin, ['policy', 'set', policyFile, '--state-dir', stateDir], env);
  buildReactExample(webDir, env);
  await startEmbedHosts(webDir, stateDir, { ...embedPorts, minimal, take_over: takeOver }, env);

  await startLogin(bin, devBin, sshd, embedPorts, env);
  await startAuth(bin, devBin, env);
  await startBlackhole(bin, sshd, env);
  // A fourth server, for lean targets (a target's class,
  // `salsa target add --class lean`): a person's rdp open over passthrough runs its
  // adapter alone there.
  await startConfigured('lean', '', bin, env);
  // A fifth, with `[rdp] h264_decoder = "openh264"`: a person's `full` rdp
  // open over passthrough of a target whose probe found AVC allowed asks its host for H.264 there,
  // with forced Epochs where the probe found it resetting (desktop-h264.spec.ts
  // probes its targets as Video). The decoder is Salsa's own H.264, a cargo feature (`h264`) that
  // the build that ships doesn't have and refuses the key without: the server is a build with it,
  // `SALSA_H264_BIN` (tools/checks/h264-build.sh's in a check run, `just e2e-h264`'s by hand).
  // Without one there is no such server, and the tests on it fail saying so (desktop-helpers.ts's
  // `env`).
  const h264Bin = process.env['SALSA_H264_BIN'];
  if (h264Bin) await startConfigured('video', '[rdp]\nh264_decoder = "openh264"\n', path.resolve(webDir, '..', h264Bin), env);
  // A sixth, with the GPU encode broker's software stand-in: people's desktops there are
  // encoded by `salsa broker` (desktop-broker.spec.ts).
  await startConfigured('broker', '[gpu]\nbackend = "software"\n', bin, env);
}
