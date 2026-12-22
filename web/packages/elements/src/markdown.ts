// A model's words as the agent panel draws them: models write
// Markdown, and a run's answer read as typed (`**7.0.0-38-generic**`, backticks) misleads. This is
// a small reader of the forms models write, not a library: paragraphs (their line breaks kept),
// headings (drawn as a bold line, so that a step adds nothing to the page's outline), lists, a
// thematic break, fenced code, and inline emphasis, code and links. What it doesn't know stays as
// text. It never makes markup from the model's words: each element is made here, and every word of
// theirs is a text node; a link is one only to an http or https URL, which opens in a new tab with no
// opener, and any other is its words.

import { h } from './ui.ts';

/** A piece of a line: text, or text in an element of its own. */
export type Inline = string | { readonly tag: 'strong' | 'em' | 'code'; readonly in: readonly Inline[] } | { readonly tag: 'a'; readonly href: string; readonly in: readonly Inline[] };

/** A block: a paragraph, a heading (a bold line), fenced code, a list (an ordered one's first
 * number), or a break. */
export type Block =
  | { readonly tag: 'p' | 'h'; readonly in: readonly Inline[] }
  | { readonly tag: 'pre'; readonly text: string }
  | { readonly tag: 'ul' | 'ol'; readonly start: number; readonly items: Inline[][] }
  | { readonly tag: 'hr' };

// Code first, so that what is in it stays as it is; then strong, emphasis, and a link.
const INLINE = /(`+)([^\n]*?[^`\n])\1(?!`)|(\*\*|__)(?=\S)([^]*?\S)\3|(?<![\w*])\*(?=[^\s*])([^*]*?[^\s*])\*(?![\w*])|(?<![\w_])_(?=[^\s_])([^_]*?[^\s_])_(?![\w_])|\[([^\]\n]+)\]\(([^)\s]+)\)/g;

/** A line's (or a paragraph's) pieces. */
export function inline(text: string): Inline[] {
  const out: Inline[] = [];
  let at = 0;
  for (const m of text.matchAll(INLINE)) {
    if (m.index > at) out.push(text.slice(at, m.index));
    at = m.index + m[0].length;
    if (m[2] !== undefined) out.push({ tag: 'code', in: [m[2]] });
    else if (m[4] !== undefined) out.push({ tag: 'strong', in: inline(m[4]) });
    else if (m[5] !== undefined || m[6] !== undefined) out.push({ tag: 'em', in: inline(m[5] ?? m[6] ?? '') });
    else if (/^https?:\/\//i.test(m[8] ?? '')) out.push({ tag: 'a', href: m[8] ?? '', in: inline(m[7] ?? '') });
    else out.push(m[0]);
  }
  if (at < text.length) out.push(text.slice(at));
  return out;
}

/** `md`'s blocks. */
export function blocks(md: string): Block[] {
  const out: Block[] = [];
  const lines = md.replace(/\r\n?/g, '\n').split('\n');
  let para: string[] = [];
  const flush = () => {
    if (para.length > 0) out.push({ tag: 'p', in: inline(para.join('\n')) });
    para = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i] ?? '';
    const fence = /^ {0,3}(`{3,}|~{3,})/.exec(line)?.[1];
    const head = /^ {0,3}#{1,6}[ \t]+(.*?)[ \t#]*$/.exec(line);
    const item = /^ {0,3}(?:[-*+]|(\d{1,9})[.)])[ \t]+(.*)$/.exec(line);
    if (fence !== undefined) {
      flush();
      const code: string[] = [];
      while (++i < lines.length && !(lines[i] ?? '').trimStart().startsWith(fence)) code.push(lines[i] ?? '');
      out.push({ tag: 'pre', text: code.join('\n') });
    } else if (/^ {0,3}([-*_])([ \t]*\1){2,}[ \t]*$/.test(line)) {
      flush();
      out.push({ tag: 'hr' });
    } else if (head !== null) {
      flush();
      out.push({ tag: 'h', in: inline(head[1] ?? '') });
    } else if (item !== null) {
      flush();
      const tag = item[1] === undefined ? 'ul' : 'ol';
      const last = out.at(-1);
      // Items with a blank line between them are one list.
      if (last?.tag === tag) last.items.push(inline(item[2] ?? ''));
      else out.push({ tag, start: Number(item[1] ?? 1), items: [inline(item[2] ?? '')] });
    } else if (line.trim() === '') flush();
    else para.push(line);
  }
  flush();
  return out;
}

function drawInline(pieces: readonly Inline[]): Array<Node | string> {
  return pieces.map((p) =>
    typeof p === 'string' ? p : p.tag === 'a' ? h('a', { href: p.href, target: '_blank', rel: 'noopener noreferrer' }, ...drawInline(p.in)) : h(p.tag, {}, ...drawInline(p.in)),
  );
}

/** `md` drawn, in an element of class `className`: a span of its pieces when it is one paragraph
 * (as plain text was), else a div of its blocks. */
export function markdown(md: string, className: string): HTMLElement {
  const all = blocks(md);
  const [only] = all;
  if (all.length === 1 && only?.tag === 'p') return h('span', { className }, ...drawInline(only.in));
  return h('div', { className: `${className} md` }, ...all.map(drawBlock));
}

function drawBlock(b: Block): HTMLElement {
  switch (b.tag) {
    case 'pre':
      return h('pre', {}, h('code', {}, b.text));
    case 'hr':
      return h('hr');
    case 'ul':
      return h('ul', {}, ...b.items.map((i) => h('li', {}, ...drawInline(i))));
    case 'ol':
      return h('ol', b.start === 1 ? {} : { start: b.start }, ...b.items.map((i) => h('li', {}, ...drawInline(i))));
    case 'h':
      return h('p', {}, h('strong', {}, ...drawInline(b.in)));
    case 'p':
      return h('p', {}, ...drawInline(b.in));
  }
}
