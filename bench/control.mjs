// The browser's side asking bench/run for what only the bench's own side can do (put a profile
// on the link, start a scene on a desktop, read the servers' CPU and memory, dump a desktop's
// framebuffer): a JSON line on stdout, the answer a line on stdin. So a program that uses this
// keeps stdout for it alone, and writes its progress to stderr.

import readline from 'node:readline';

const waiting = new Map();
let seq = 0;
let lines = null;

export function control(cmd, args = {}) {
  lines ??= readline.createInterface({ input: process.stdin }).on('line', (line) => {
    const m = JSON.parse(line);
    const done = waiting.get(m.id);
    waiting.delete(m.id);
    done?.(m);
  });
  const id = ++seq;
  return new Promise((resolve, reject) => {
    waiting.set(id, (m) => (m.error ? reject(new Error(`${cmd}: ${m.error}`)) : resolve(m.result)));
    process.stdout.write(JSON.stringify({ id, cmd, ...args }) + '\n');
  });
}

/** Lets the process end: stdin is no longer read. */
export function controlDone() {
  lines?.close();
}
