// A port for a `salsa serve` that a spec names before the server starts (its public URL, the
// test IdP's redirect URI), held from its pick until the server takes it over: tools/held_port.py,
// as the checks' `held_port` and `salsa_exec` use it. A port picked and let go
// could be taken by any bind before the server's own; a held one can't, and salsa serve takes its
// sockets as a service manager passes them (LISTEN_FDS), so it never binds the port itself.

import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const HELD_PORT = fileURLToPath(new URL('../../../tools/held_port.py', import.meta.url));

/** A port of 127.0.0.1, below the kernel's ephemeral range, held (TCP bound but not listening, so
 * a connection is refused, and UDP) until `onHeldPort`'s command takes it, or until this process
 * ends. */
export function heldPort(): number {
  const out = execFileSync('python3', ['-I', HELD_PORT, 'hold', '--watch', String(process.pid)], {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  const port = Number(out.trim());
  if (!Number.isInteger(port) || port <= 0) throw new Error(`held_port.py hold printed ${JSON.stringify(out)}`);
  return port;
}

/** `[command, args]` that runs `bin args…` on the sockets held for `port` (its first start: a
 * restart on the same port binds it itself, as the last server let it go). The process is `bin`'s
 * own: held_port.py execs it. */
export function onHeldPort(port: number, bin: string, args: string[]): [string, string[]] {
  return ['python3', ['-I', HELD_PORT, 'exec', '--port', String(port), '--', bin, ...args]];
}
