// The smallest page that shows a session (the embedder's guide): its files, and its tickets.
//
//   SALSA_AGENT_FILE=portal.json node server.ts        http://localhost:8453/
//
// It is run where @salsa/client, @salsa/elements and @salsa/sdk are installed (this repository's
// web/, or a project of yours).

import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import path from 'node:path';
import { text } from 'node:stream/consumers';

import { Salsa, SalsaError } from '@salsa/sdk';

const port = Number(process.env['PORT'] ?? 8453);
const origin = `http://localhost:${port}`;
const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm' };
const salsa = await Salsa.connect();

const server = createServer(async (request, response) => {
  const answer = (status: number, type: string, body: string | Buffer) => response.writeHead(status, { 'Content-Type': type }).end(body);
  try {
    if (request.method === 'POST' && request.url === '/tickets' && request.headers.origin === origin) {
      const wanted: unknown = JSON.parse(await text(request));
      // Who your page's user is, and what they may open, is yours to say: here, everyone is alice.
      const ticket = await salsa.ticket(wanted, { user: 'alice@example.com', targets: ['dev-ssh'] });
      answer(200, 'application/json', JSON.stringify(ticket));
      return;
    }
    // The page, and the two packages' files.
    const file = /^\/salsa\/(client|elements)\/([\w-]+\.(?:js|wasm))$/.exec(request.url ?? '');
    if (file === null && request.url !== '/') {
      answer(404, 'text/plain', 'not found');
      return;
    }
    const from = file === null ? path.join(import.meta.dirname, 'index.html') : path.resolve('node_modules/@salsa', file[1]!, 'dist', file[2]!);
    answer(200, TYPES[path.extname(from)]!, await readFile(from));
  } catch (e) {
    const refused = e instanceof SalsaError;
    answer(refused ? (e.status ?? 403) : 500, 'application/json', JSON.stringify({ code: refused ? e.code : 'internal', message: refused ? e.detail : 'the page failed' }));
  }
});
server.listen(port, '127.0.0.1', () => console.log(`minimal: ${origin}/`));
