// The benchmark's numbers and clips for the home page, read from the README's own section (the
// part between `bench:begin` and `bench:end`, which the benchmark tool writes): the site shows
// what the README shows, and nothing is typed twice.

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export interface BenchClip {
  /** What the clip shows, as the README says it. */
  readonly title: string;
  readonly webp: string;
  readonly webm: string;
}

export interface BenchRow {
  readonly what: string;
  readonly salsa: string;
  readonly guacamole: string;
  readonly factor: string;
}

export interface Bench {
  readonly clips: BenchClip[];
  readonly rows: BenchRow[];
  /** "Salsa leads N, level N, Guacamole leads N, of N rows.", or '' when the README has none. */
  readonly tally: string;
  /** The run's date (`2026-12-30`), or ''. */
  readonly run: string;
}

const README = fileURLToPath(new URL('../../../README.md', import.meta.url));

const plain = (cell: string): string => cell.replace(/\*\*/g, '').replace(/`/g, '').trim();

export function parse(readme: string): Bench {
  const section = readme.match(/<!-- bench:begin -->([\s\S]*?)<!-- bench:end -->/)?.[1] ?? '';
  const clips: BenchClip[] = [];
  for (const m of section.matchAll(/\[!\[([^\]]*)\]\((\S+?\.webp)\)\]\((\S+?\.webm)\)/g)) {
    clips.push({ title: m[1]!.replace(/: Salsa on the left, Guacamole on the right$/, ''), webp: m[2]!, webm: m[3]! });
  }
  const rows: BenchRow[] = [];
  for (const line of section.split('\n')) {
    const cells = line.split('|').map((c) => c.trim());
    // `| what | **salsa** | guacamole | factor |`: the first and last pieces are empty.
    if (cells.length !== 6 || cells[1] === '' || /^[-: ]*$/.test(cells[2]!)) continue;
    rows.push({ what: plain(cells[1]!), salsa: plain(cells[2]!), guacamole: plain(cells[3]!), factor: plain(cells[4]!) });
  }
  return {
    clips,
    rows,
    tally: plain(section.match(/\*\*(Salsa leads [^*]+)\*\*/)?.[1] ?? ''),
    run: section.match(/Run `(\d{4}-\d{2}-\d{2})T/)?.[1] ?? '',
  };
}

declare const data: Bench;
export { data };

export default {
  watch: [path.relative(path.dirname(fileURLToPath(import.meta.url)), README)],
  load(): Bench {
    return parse(readFileSync(README, 'utf8'));
  },
};
