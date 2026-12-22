// A file the app gives a person to keep, through the browser's download: an agent's key and its
// agent file, the audit's export, a recording's cast, a file downloaded from a terminal.

/** Saves `blob` as a download named `name`: a link to it, clicked. Its URL lasts a minute, for a
 * browser that reads it late. */
export function saveAs(blob: Blob, name: string): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  a.hidden = true;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}
