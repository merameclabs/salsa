// The messages lint: the app's strings come from its
// catalogue, `app/src/messages/en.ts`, so a string a person would read is never a literal in a
// component.
//
//   node web/scripts/messages-lint.mjs DIR...
//
// It reads every `.ts` and `.tsx` file under the directories, but those under a `messages/`
// directory and tests (`*.test.ts`, `*.test.tsx`), with a tokenizer of its own for TypeScript and
// JSX (comments, strings, template literals with their `${…}`, regular expressions, JSX elements,
// attributes, text and expression containers). It reports each of these, as
// `FILE:LINE:COL: a string literal in a component: "TEXT" (use a message from messages/en.ts)`:
//
// - R1: JSX text that contains a letter.
// - R2: a string literal, or a template literal's text (each `${…}` read as white space), with two
//   words (`[A-Za-z]{2,}` each) separated by white space; but the value of a `class` or
//   `className`, and the arguments of `new …Error(` and `console.…(`.
// - R3: a string literal with a letter that is the value of a user-text JSX attribute or object
//   property (`aria-label`, `ariaLabel`, `aria-description`, `title`, `placeholder`, `alt`,
//   `label`), or is assigned to `.textContent`, `.innerText`, `.title`, `.ariaLabel`,
//   `.placeholder` or `.alt`.
//
// There is no comment or setting that switches it off. It exits 0 with `ok: N files` when nothing
// is reported, and 1 otherwise (2 for a usage error). No dependency.

import { readdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';

const USER_TEXT = new Set(['aria-label', 'ariaLabel', 'aria-description', 'title', 'placeholder', 'alt', 'label']);
const ASSIGNED = new Set(['textContent', 'innerText', 'title', 'ariaLabel', 'placeholder', 'alt']);
const CLASS = new Set(['class', 'className']);
const TWO_WORDS = /[A-Za-z]{2,}\s+[A-Za-z]{2,}/;
const LETTER = /[A-Za-z]/;
// After these words, an expression starts: `/` is a regular expression and `<` an element.
const EXPRESSION_WORDS = new Set([
  'return', 'typeof', 'case', 'do', 'else', 'in', 'of', 'new', 'delete', 'void', 'throw',
  'instanceof', 'yield', 'await', 'default', 'extends',
]);

/** One file's findings: `[line, col, text]`. */
function lint(source, jsx) {
  const found = [];
  let i = 0;
  let line = 1;
  let col = 1;
  // The last significant tokens, newest last: {t: 'word' | 'punct' | 'string', v}.
  const recent = [];
  // Open parentheses: whether strings inside are exempt from R2 (new …Error( and console.…().
  const parens = [];

  const peek = (k = 0) => source[i + k] ?? '';
  const advance = () => {
    const c = source[i++];
    if (c === '\n') {
      line += 1;
      col = 1;
    } else {
      col += 1;
    }
    return c;
  };
  const push = (t, v) => {
    recent.push({ t, v });
    if (recent.length > 8) recent.shift();
  };
  const last = (k = 1) => recent[recent.length - k];
  const report = (at, text) => found.push([at.line, at.col, text]);
  const exempt = () => parens.some(Boolean);
  const expressionStart = () => {
    const p = last();
    if (p === undefined) return true;
    if (p.t === 'word') return EXPRESSION_WORDS.has(p.v);
    if (p.t === 'string') return false;
    return !(p.v === ')' || p.v === ']' || p.v === '}');
  };

  /** A string literal's or template's text at `at`, outside JSX attributes: R2 and R3. */
  const literal = (at, text, isTemplate) => {
    // R3: `.NAME = '…'`, or `NAME: '…'` / `'NAME': '…'` in an object.
    const a = last();
    const b = last(2);
    const c = last(3);
    let userText = false;
    let isClass = false;
    if (a?.t === 'punct' && a.v === '=' && b?.t === 'word' && c?.t === 'punct' && c.v === '.') {
      userText = ASSIGNED.has(b.v);
    } else if (a?.t === 'punct' && a.v === ':' && (b?.t === 'word' || b?.t === 'string')) {
      userText = USER_TEXT.has(b.v);
      isClass = CLASS.has(b.v);
    }
    if (userText && LETTER.test(text) && !isTemplate) {
      report(at, text);
      return;
    }
    if (!isClass && !exempt() && TWO_WORDS.test(text)) report(at, text);
  };

  const skipComment = () => {
    if (peek() === '/' && peek(1) === '/') {
      while (i < source.length && peek() !== '\n') advance();
      return true;
    }
    if (peek() === '/' && peek(1) === '*') {
      advance();
      advance();
      while (i < source.length && !(peek() === '*' && peek(1) === '/')) advance();
      advance();
      advance();
      return true;
    }
    return false;
  };

  const readString = () => {
    const quote = advance();
    let text = '';
    while (i < source.length && peek() !== quote && peek() !== '\n') {
      if (peek() === '\\') advance();
      text += advance();
    }
    advance();
    return text;
  };

  /** A template literal: its text, each `${…}` read as a space (and scanned as code). */
  const readTemplate = () => {
    advance();
    let text = '';
    while (i < source.length && peek() !== '`') {
      if (peek() === '$' && peek(1) === '{') {
        advance();
        advance();
        const saved = recent.splice(0);
        code('}');
        recent.push(...saved);
        advance();
        text += ' ';
      } else {
        if (peek() === '\\') advance();
        text += advance();
      }
    }
    advance();
    return text;
  };

  const readRegex = () => {
    advance();
    let inClass = false;
    while (i < source.length && peek() !== '\n') {
      const ch = advance();
      if (ch === '\\') advance();
      else if (ch === '[') inClass = true;
      else if (ch === ']') inClass = false;
      else if (ch === '/' && !inClass) break;
    }
    while (/[a-z]/i.test(peek())) advance();
  };

  const readWord = () => {
    let w = '';
    while (/[\w$]/.test(peek())) w += advance();
    return w;
  };

  const skipSpace = () => {
    for (;;) {
      if (/\s/.test(peek())) advance();
      else if (!skipComment()) return;
    }
  };

  /** A JSX element, from its `<`. */
  const element = () => {
    advance();
    skipSpace();
    if (peek() === '>') {
      // A fragment.
      advance();
      children();
      return;
    }
    // The element's name.
    while (/[\w$.:-]/.test(peek())) advance();
    for (;;) {
      skipSpace();
      if (peek() === '/' && peek(1) === '>') {
        advance();
        advance();
        return;
      }
      if (peek() === '>') {
        advance();
        children();
        return;
      }
      if (peek() === '{') {
        // A spread: {...props}.
        advance();
        code('}');
        advance();
        continue;
      }
      let attr = '';
      while (/[\w$:-]/.test(peek())) attr += advance();
      if (attr === '') {
        advance();
        continue;
      }
      skipSpace();
      if (peek() !== '=') continue;
      advance();
      skipSpace();
      if (peek() === '"' || peek() === "'") {
        const at = { line, col };
        const text = readString();
        if (USER_TEXT.has(attr) && LETTER.test(text)) report(at, text);
        else if (!CLASS.has(attr) && TWO_WORDS.test(text)) report(at, text);
      } else if (peek() === '{') {
        advance();
        recent.length = 0;
        if (CLASS.has(attr)) push('word', 'class'), push('punct', ':');
        else if (USER_TEXT.has(attr)) push('word', attr), push('punct', ':');
        code('}');
        advance();
      } else if (peek() === '<') {
        element();
      }
    }
  };

  /** An element's children, up to and through its closing tag. */
  const children = () => {
    let text = '';
    let at = null;
    const flush = () => {
      if (at !== null && LETTER.test(text)) report(at, text.trim().replace(/\s+/g, ' '));
      text = '';
      at = null;
    };
    while (i < source.length) {
      const ch = peek();
      if (ch === '<') {
        flush();
        if (peek(1) === '/') {
          while (i < source.length && peek() !== '>') advance();
          advance();
          return;
        }
        element();
      } else if (ch === '{') {
        flush();
        advance();
        recent.length = 0;
        push('punct', '{');
        code('}');
        advance();
      } else {
        if (at === null && !/\s/.test(ch)) at = { line, col };
        text += advance();
      }
    }
    flush();
  };

  /** TypeScript code, up to an unmatched `end` (not consumed) or the end of the file. */
  const code = (end) => {
    let depth = 0;
    while (i < source.length) {
      if (skipComment()) continue;
      const ch = peek();
      if (/\s/.test(ch)) {
        advance();
        continue;
      }
      const at = { line, col };
      if (ch === '"' || ch === "'") {
        const text = readString();
        literal(at, text, false);
        push('string', text);
      } else if (ch === '`') {
        const text = readTemplate();
        literal(at, text, true);
        push('string', text);
      } else if (/[A-Za-z_$]/.test(ch)) {
        push('word', readWord());
      } else if (/[0-9]/.test(ch)) {
        let n = '';
        while (/[\w.]/.test(peek())) n += advance();
        push('word', n);
      } else if (ch === '/' && expressionStart()) {
        readRegex();
        push('string', '');
      } else if (ch === '<' && jsx && expressionStart() && /[A-Za-z>]/.test(peek(1))) {
        element();
        push('punct', ')');
      } else if (ch === '{') {
        advance();
        depth += 1;
        push('punct', '{');
      } else if (ch === '}') {
        if (depth === 0 && end === '}') return;
        advance();
        depth -= 1;
        push('punct', '}');
      } else if (ch === '(') {
        const a = last();
        const b = last(2);
        const c = last(3);
        const isError = a?.t === 'word' && /Error$/.test(a.v) && b?.t === 'word' && b.v === 'new';
        const isConsole = a?.t === 'word' && b?.t === 'punct' && b.v === '.' && c?.t === 'word' && c.v === 'console';
        parens.push(isError || isConsole);
        advance();
        push('punct', '(');
      } else if (ch === ')') {
        parens.pop();
        advance();
        push('punct', ')');
      } else if (ch === '=' && peek(1) === '>') {
        advance();
        advance();
        push('punct', '=>');
      } else if (ch === '=' && (peek(1) === '=' || last()?.v === '!' || last()?.v === '<' || last()?.v === '>')) {
        advance();
        push('punct', '==');
      } else {
        advance();
        push('punct', ch);
      }
    }
  };

  code(null);
  return found;
}

function files(dir) {
  const out = [];
  for (const name of readdirSync(dir).sort()) {
    const full = path.join(dir, name);
    if (statSync(full).isDirectory()) {
      if (name !== 'messages' && name !== 'node_modules') out.push(...files(full));
    } else if (/\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name)) {
      out.push(full);
    }
  }
  return out;
}

const dirs = process.argv.slice(2);
if (dirs.length === 0) {
  console.error('usage: node web/scripts/messages-lint.mjs DIR...');
  process.exit(2);
}
let count = 0;
let failed = 0;
for (const dir of dirs) {
  for (const file of files(dir)) {
    count += 1;
    for (const [l, c, text] of lint(readFileSync(file, 'utf8'), file.endsWith('.tsx'))) {
      failed += 1;
      console.log(`${file}:${l}:${c}: a string literal in a component: ${JSON.stringify(text)} (use a message from messages/en.ts)`);
    }
  }
}
if (failed > 0) {
  console.log(`${failed} string literal(s) in ${count} files`);
  process.exit(1);
}
console.log(`ok: ${count} files`);
