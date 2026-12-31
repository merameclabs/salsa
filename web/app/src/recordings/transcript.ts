// An agent's transcript as a person reads it, with no DOM (player.tsx plays it; transcript.test.ts
// holds it). The server's cast of an agent's calls says a held command as the agent heard it: a
// call that "failed" with `approval_required`, in red, and then each `wait_event` the agent waited
// for the answer with, ids and timeouts and all. To the person whose agent it was, nothing failed:
// the command waited for someone to confirm it, and they did. So here that reads as one line under
// the command, and the waits are left out. Download gives the cast as the server wrote it, and
// anything this doesn't know (another cast's lines, a later server's words) stays as it is.

/** What the lines say: that a command waited, and how its confirmation was answered. */
export interface HeldWords {
  readonly held: string;
  readonly confirmed: string;
  readonly declined: string;
  readonly expired: string;
}

const DIM = '\u001b[2m';
const PLAIN = '\u001b[0m';
/** A call's reply that it is held: by REST's code, or as MCP's asks for input. */
const HELD = /^((?:\r\n)?)\u001b\[1;31m#\d+ failed:\u001b\[0m (?:approval_required: |it waits for a person's confirmation)/;
/** The heading of a wait for a confirmation's answer. */
const WAIT = /^\r\n\u001b\[1mwait_event [^\r\n]*\bapproval_id=/;
/** What such a wait heard: nothing yet, or the answer. */
const HEARD = /^event=(timeout|approval_decided) approval=(\{.*\})\r\n$/;

/** `cast` (asciicast v2: a header line, then an event a line) with each held command in words. */
export function plainCast(cast: string, words: HeldWords): string {
  const note = (text: string, before = '') => `${before}${DIM}${text}${PLAIN}\r\n`;
  const answered = (status: unknown): string | null =>
    status === 'confirmed' || status === 'used' ? words.confirmed : status === 'declined' ? words.declined : status === 'expired' ? words.expired : null;
  const out: string[] = [];
  for (const line of cast.split('\n')) {
    let event: unknown;
    try {
      event = JSON.parse(line);
    } catch {
      event = null;
    }
    const text: unknown = Array.isArray(event) && event[1] === 'o' ? event[2] : null;
    if (typeof text !== 'string') {
      out.push(line);
      continue;
    }
    const at: unknown = (event as unknown[])[0];
    const held = HELD.exec(text);
    const heard = HEARD.exec(text);
    if (held !== null) {
      out.push(JSON.stringify([at, 'o', note(words.held, held[1])]));
    } else if (heard !== null) {
      let status: unknown = null;
      try {
        status = (JSON.parse(heard[2]!) as { status?: unknown }).status;
      } catch {
        // Not an answer this reads: the line stays.
      }
      const said = heard[1] === 'timeout' ? '' : answered(status);
      if (said === null) out.push(line);
      else if (said !== '') out.push(JSON.stringify([at, 'o', note(said)]));
    } else if (!WAIT.test(text)) {
      out.push(line);
    }
  }
  return out.join('\n');
}
