// A model's words on a run's card: models write Markdown, which a
// card shows as plain text, its first lines: the marks of emphasis, code, headings and links go, and
// the words stay. The agent panel (`<salsa-agent>`) draws the Markdown itself.

/** `md` as plain text: its words, without the Markdown's marks. */
export function plainOf(md: string): string {
  return md
    .replace(/^ {0,3}(`{3,}|~{3,}).*$\n?/gm, '')
    .replace(/^ {0,3}#{1,6}[ \t]+/gm, '')
    .replace(/!?\[([^\]\n]*)\]\([^)\s]*\)/g, '$1')
    .replace(/(\*\*|__)(?=\S)([^\n]*?\S)\1/g, '$2')
    .replace(/(^|[^\w*])([*_])(?=[^\s*_])([^\n*_]*?[^\s*_])\2(?![\w*])/gm, '$1$3')
    .replace(/(`+)([^\n]+?)\1(?!`)/g, '$2');
}
