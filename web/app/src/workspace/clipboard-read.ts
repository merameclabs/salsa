// The session menu's Paste (the rich clipboard): what `clipboard.read()`
// gave, as the desktop's paste takes it. Its first item's text, HTML and PNG; an item's other
// types (a JPEG, a file) are left out, as the wire carries none of them.

/** One copy's formats, as `paste()` takes them. */
export interface ReadFormats {
  text?: string;
  html?: string;
  png?: Uint8Array;
}

/** The formats of the first of `items` that has one. */
export async function clipboardFormats(items: readonly ClipboardItem[]): Promise<ReadFormats> {
  for (const item of items) {
    const out: ReadFormats = {};
    if (item.types.includes('text/plain')) out.text = await (await item.getType('text/plain')).text();
    if (item.types.includes('text/html')) out.html = await (await item.getType('text/html')).text();
    if (item.types.includes('image/png')) out.png = new Uint8Array(await (await item.getType('image/png')).arrayBuffer());
    if (out.text !== undefined || out.html !== undefined || out.png !== undefined) return out;
  }
  return {};
}
