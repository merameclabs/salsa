import { readFileSync, readdirSync } from 'node:fs';
import zlib from 'node:zlib';
import { en } from './app/src/messages/en.ts';
const keys = Object.keys(en); const known = new Set(keys);
const dir = process.argv[2]!;
let saved = 0; const ids = new Map<string, string>();
const id = (k: string) => { let v = ids.get(k); if (!v) { v = ids.size.toString(36); ids.set(k, v); } return v; };
for (const f of readdirSync(dir).filter((f) => f.endsWith('.js'))) {
  const s = readFileSync(`${dir}/${f}`, 'utf8');
  const out = s.replace(/([`"'])([a-z][a-z0-9-]*\.[a-z0-9._-]+)\1/g, (m, q, k) => (known.has(k) ? q + id(k) + q : m));
  const a = zlib.gzipSync(s, { level: 9 }).length, b = zlib.gzipSync(out, { level: 9 }).length;
  saved += a - b; console.log(f, a - b);
}
console.log('code+catalogue-literal side saved', saved, 'ids', ids.size);
