// Is told by Salsa when an agent's run needs a person, and when it ended (`[[webhook]]`).
//
//   node web/packages/sdk/examples/webhook.ts 8465 portal-webhook
//
// It listens on this machine's port 8465; `portal-webhook` is the config's `secret_file`.

import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { buffer } from 'node:stream/consumers';

import { SalsaError, readWebhook } from '@salsa/sdk';

const [port = '', secretFile = ''] = process.argv.slice(2);
const secret = readFileSync(secretFile, 'utf8');
const seen = new Set<unknown>();

createServer(async (request, response) => {
  try {
    const message = readWebhook(await buffer(request), request.headers, secret);
    // The receipt first, then the work: Salsa waits 10 seconds, then sends it again.
    response.writeHead(204).end();
    if (seen.has(request.headers['webhook-id'])) return;
    seen.add(request.headers['webhook-id']);
    const { run, need, state, unfinished } = message.data;
    // Done, its agent says, but its last change failed: look at it before you go by it.
    console.log(message.type, run, `${need ?? state ?? 'read the runs again'}${unfinished ? ' unfinished' : ''}`);
  } catch (e) {
    if (!(e instanceof SalsaError)) throw e;
    response.writeHead(401).end(e.message);
  }
}).listen(Number(port), '127.0.0.1');
