// What the agent panel says aloud of its run (read-aloud.ts has
// the voice and the preference), with no DOM, so that agent-aloud.test.ts holds it: of the run's new
// events, in their order,
//
// - **its words** (`model`: an answer, a question), and the summary it ended with when that isn't
//   the words it said last, as plain text: Markdown's marks (emphasis, code, headings, lists,
//   links) aren't read, and a long answer is read to its first lines, then "There is more…";
// - **its request for a person:** Salsa's sentence for its kind, then "The agent says:" and its
//   words, as the panel's step shows them;
// - **an action held for the person**, while it is the one the run waits for: "The agent wants to
//   …, waiting for you.", in the words of the action it was held at (the panel's card's).

import type { AgentEvent } from '@salsa/elements';

import { t } from '../messages/index.ts';
import { requestKey } from './agent-model.ts';

/** The most lines of an answer read aloud, and the most characters of them. */
const LINES = 3;
const CHARS = 300;

/** The Markdown models write (workspace's `<salsa-agent>` draws it: @salsa/elements' markdown.ts),
 * as the words a person hears: each block a line, without its marks. What isn't one of those
 * forms stays as it is. */
export function plainText(md: string): string {
  const lines: string[] = [];
  for (const line of md.replace(/\r\n?/g, '\n').split('\n')) {
    // A code fence's line, and a thematic break, say nothing; what is in a fence is said as it is.
    if (/^ {0,3}(`{3,}|~{3,})|^ {0,3}([-*_])([ \t]*\2){2,}[ \t]*$/.test(line)) continue;
    const words = line
      .replace(/^ {0,3}#{1,6}[ \t]+(.*?)[ \t#]*$/, '$1')
      .replace(/^ {0,3}>[ \t]?/, '')
      .replace(/^ {0,3}(?:[-*+]|\d{1,9}[.)])[ \t]+/, '')
      .replace(/(`+)([^\n]*?[^`\n])\1(?!`)/g, '$2')
      .replace(/(\*\*|__)(?=\S)(.*?\S)\1/g, '$2')
      .replace(/(?<![\w*])\*(?=[^\s*])([^*]*?[^\s*])\*(?![\w*])|(?<![\w_])_(?=[^\s_])([^_]*?[^\s_])_(?![\w_])/g, '$1$2')
      .replace(/\[([^\]\n]+)\]\(([^)\s]+)\)/g, '$1')
      .trim();
    if (words !== '') lines.push(words);
  }
  return lines.join('\n');
}

/** `md` as it is said: plain text, its lines as sentences, to its first `LINES` lines and `CHARS`
 * characters (cut at a word), then "There is more…" when that isn't all of it. */
export function spoken(md: string): string {
  const lines = plainText(md).split('\n').filter((l) => l !== '');
  const said: string[] = [];
  let chars = 0;
  let cut = false;
  for (const line of lines.slice(0, LINES)) {
    if (chars + line.length > CHARS) {
      // The first line alone too long: its first words.
      if (said.length === 0) said.push(`${line.slice(0, CHARS).replace(/\s+\S*$/, '')}…`);
      cut = true;
      break;
    }
    said.push(line);
    chars += line.length;
  }
  const text = said.map((l) => (/[.!?:;…]$/.test(l) ? l : `${l}.`)).join(' ');
  return cut || said.length < lines.length ? `${text} ${t('agent.aloud.more')}` : text;
}

/** A string member of an event's detail, or ''. */
function word(event: AgentEvent, member: string): string {
  const value = event.detail[member];
  return typeof value === 'string' ? value : '';
}

/** What is said of `fresh`, the run's events that just came (the newest of `events`, every one it
 * has), while it waits for confirmation `waiting` (or none): a line for each. */
export function aloudOf(events: readonly AgentEvent[], fresh: readonly AgentEvent[], waiting: string | null): string[] {
  const out: string[] = [];
  for (const e of fresh) {
    const at = events.indexOf(e);
    const before = at < 0 ? [] : events.slice(0, at);
    if (e.kind === 'model') out.push(spoken(e.text));
    if (e.kind === 'ended' && word(e, 'state') === 'done' && e.text.trim() !== '') {
      // The summary task_done ends with is often the words it said last.
      const said = before.findLast((b) => b.kind === 'model')?.text.trim();
      if (said !== e.text.trim()) out.push(spoken(e.text));
    }
    const request = e.detail['request'];
    if (e.kind === 'lease' && e.detail['state'] !== 'person' && typeof request === 'object' && request !== null) {
      const { kind, reason } = request as { kind?: unknown; reason?: unknown };
      if (typeof kind === 'string' && typeof reason === 'string') out.push(`${t(requestKey(kind))} ${t('agent.aloud.says', { words: spoken(reason) })}`);
    }
    if (e.kind === 'confirmation' && waiting !== null && word(e, 'approval') === waiting) {
      // The call held is the one just said: nothing but its own action comes between.
      const action = before.at(-1);
      const what = action?.kind === 'action' && action.text !== '' ? action.text : e.text;
      out.push(t('agent.aloud.held', { what }));
    }
  }
  return out;
}
