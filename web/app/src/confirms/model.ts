// A person's agents' confirmations and live sessions in the app, with
// no DOM: what a confirmation shows (what, the detail, why, the model's safety checks, the screen
// with its markers, what it binds, when it expires) and its state in words; and a live session's
// agent, kind, who acts on it, the ids its Watch links join, and the lease's changes its row offers.
//
// Every text from the API is the agent's, or an app's metadata, and is shown as text, never as
// markup: these functions only put words together.

import type { AgentSession, Approval, Run } from '@salsa/api';

import { type MessageKey, t } from '../messages/index.ts';
import { shown } from '@salsa/client';
import { requestKey, taskWords } from '../workspace/agent-model.ts';
import { hour, when } from '../when.ts';

/** The card's small print under its heading: what kind of agent asks, and the action as the
 * policy names it: `Connector token · shell.run`. (Who asks, and on which target, is the heading's:
 * `wantsText`.) */
export function whatText(a: Approval): string {
  return `${t(`confirm.kind.${a.agent.kind}`)} · ${a.action}`;
}

/** Who asks, as a card's heading names them: an app's or a token's agent by its name; a run's as
 * the person's own agent, or to an approver as its person's. */
function asker(a: Approval): string {
  if (a.agent.kind !== 'run') return a.agent.name;
  if (a.hold === 'approver' && a.may_decide) return a.user === null ? t('confirm.who.agent') : t('confirm.who.of', { user: a.user });
  return t('confirm.who.yours');
}

/** A card's heading: who wants to do what, on which target, in plain words: `nightly wants to run
 * a command on prod-ssh`, a run's `Your agent wants to …`. */
export function wantsText(a: Approval): string {
  return t('confirm.wants', { who: asker(a), what: plainLower(a) });
}

/** What the action does, in plain words, on its target: `Run a command on
 * prod-ssh`. */
export function plainText(a: Approval): string {
  return t(`confirm.plain.${a.action}`, { target: a.target });
}

/** A command's setup, one line each, before it: `shell "SHELL"`, `in "DIR"` and `env NAME="VALUE"`,
 * quoted as JSON so that each stays one line. */
function setupLines(a: Approval): string {
  const lines: string[] = [];
  if (a.shell !== null) lines.push(`shell ${JSON.stringify(a.shell)}`);
  if (a.workdir !== null) lines.push(`in ${JSON.stringify(a.workdir)}`);
  for (const [name, value] of Object.entries(a.env ?? {})) lines.push(`env ${name}=${JSON.stringify(value)}`);
  return lines.map((line) => `${line}\n`).join('');
}

/** What a call writes (a file's text, what is typed to a command), after what an edit puts it in the
 * place of; null for one that writes nothing, or that the server doesn't say it of. */
function writesText(a: Approval): string | null {
  // An older server's approval has no `writes`: a page asks one of either while a cluster updates.
  const w: Approval['writes'] | undefined = a.writes;
  if (!w) return null;
  const text = w.text ?? t('confirm.writes.bytes', { bytes: w.bytes });
  return w.replaces === null ? text : `${text}\n${t(w.every ? 'confirm.writes.every' : 'confirm.writes.replaces')}\n${w.replaces}`;
}

/** What the action does in detail: the command after its setup (`sudo: COMMAND`, and
 * ` (secret REF)`), the path and what is written there, `signal SIGNAL` or what is typed, or a
 * desktop act's actions; `null` for opening a session or seeing a desktop. It is whole: who shows
 * it may cut it only where the rest is a press away. */
export function detailText(a: Approval): string | null {
  switch (a.action) {
    case 'session.open':
    case 'observe':
      return null;
    case 'secret.sudo':
      return `${setupLines(a)}sudo: ${a.command ?? ''}${a.secret_ref === null ? '' : ` (secret ${a.secret_ref})`}`;
    case 'shell.write':
      return a.signal === null ? (writesText(a) ?? 'input') : `signal ${a.signal}`;
    case 'file.read':
    case 'file.write': {
      const writes = writesText(a);
      return `${a.path ?? ''}${writes === null ? '' : `\n${writes}`}`;
    }
    default:
      return `${setupLines(a)}${a.command ?? ''}`;
  }
}

/** The model's safety checks, one line each: `CODE: MESSAGE`, or `MESSAGE` without a code. */
export function safetyLines(a: Approval): string[] {
  return (a.safety_checks ?? []).map((c) => (c.code === null || c.code === undefined ? c.message : `${c.code}: ${c.message}`));
}

/** All that a held action's line in a run's row says of it: the detail, a desktop act's window and
 * what the model flagged; what hides in it written out; null for an action with none. */
export function heldAll(a: Approval): string | null {
  const flagged = safetyLines(a);
  const all = [detailText(a), a.window && `${t('confirm.window')} ${a.window}`, ...(flagged.length > 0 ? [t('confirm.safety'), ...flagged] : [])];
  return shown(all.filter((x) => x).join('\n')) || null;
}

/** The most lines, and characters, of it that the row shows before the rest is asked for. */
const FEW_LINES = 4;
const FEW_CHARS = 300;

/** `text`'s first lines (a run's row's few, unless told); all of it when it is short. */
export function fewOf(text: string, lines: number = FEW_LINES, chars: number = FEW_CHARS): string {
  const few = [...text.split('\n').slice(0, lines).join('\n')];
  return few.length > chars ? few.slice(0, chars).join('') : few.join('');
}

/** The most lines, and characters, of a detail that a card in a list shows before the rest is
 * asked for: a command and a short file are whole. */
export const CARD_LINES = 12;
export const CARD_CHARS = 1200;

/** When a confirmation was held, or expires, as its card says it: the time of day alone while it
 * is today's (a held action is answered within minutes), the day with it otherwise. */
export function heldWhen(iso: string, now: number = Date.now()): string {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return iso;
  return at.toDateString() === new Date(now).toDateString() ? hour(iso) : when(iso);
}

/** A numbered marker on a confirmation's screen: its centre in percent of the image's size, so that
 * it stays on its pixel at any scale. */
export interface Marker {
  readonly n: number;
  readonly left: string;
  readonly top: string;
}

/** A `type_secret`'s field on a confirmation's screen: its box in percent of the image's size, so
 * that it stays on its pixels at any scale. */
export interface FieldBox {
  readonly left: string;
  readonly top: string;
  readonly width: string;
  readonly height: string;
}

/** The screen a confirmation shows, while it is pending or confirmed and has an image: its URL
 * (`approval_screen`), a marker on each target, numbered in order, and the box of the field a
 * `type_secret` types into (`null` for any other act); `null` for none. */
export function screenFigure(
  a: Approval,
): { readonly src: string; readonly markers: readonly Marker[]; readonly field: FieldBox | null } | null {
  const image = a.screen?.image ?? null;
  if (a.screen === null || image === null) return null;
  if (a.status !== 'pending' && a.status !== 'confirmed') return null;
  const ratio = (v: number, of: number) => `${((v / of) * 100).toFixed(3)}%`;
  const percent = (v: number, of: number) => ratio(v + 0.5, of);
  const region = a.screen.region;
  return {
    src: `/api/v1/me/approvals/${encodeURIComponent(a.id)}/screen`,
    markers: a.screen.targets.map((p, i) => ({ n: i + 1, left: percent(p.x, image.width), top: percent(p.y, image.height) })),
    field:
      region === null
        ? null
        : {
            left: ratio(region.x, image.width),
            top: ratio(region.y, image.height),
            width: ratio(region.width, image.width),
            height: ratio(region.height, image.height),
          },
  };
}

/** What a desktop act's confirmation binds, in words: it runs only if its targets, or the whole
 * screen, are unchanged; `null` for any other call. */
export function bindsKey(a: Approval): MessageKey | null {
  if (a.screen === null) return null;
  return a.screen.binds === 'screen' ? 'confirm.binds.screen' : 'confirm.binds.targets';
}

/** A confirmation's state in words: what a link to it says once it isn't pending. */
export function statusKey(status: Approval['status']): MessageKey {
  return `confirm.status.${status}`;
}

/** Whether the person can still decide it: pending, and theirs to decide (approver role: not
 * their own agent's held for an approver). */
export function decidable(a: Approval): boolean {
  return a.status === 'pending' && a.may_decide;
}

/** Whether an admin may remember `a`'s field as a field template (remember.tsx): a type_secret a
 * person confirmed (or that was typed since), with its screen. */
export function rememberable(a: Approval, admin: boolean): boolean {
  return admin && a.action === 'secret.type' && (a.status === 'confirmed' || a.status === 'used') && a.screen !== null;
}

/** Who decides one held for an approver (approver role), in words: to an approver, whose agent
 * asks; to its user, that another person decides it. `null` for one the user confirms. */
export function approverText(a: Approval): string | null {
  if (a.hold !== 'approver') return null;
  if (!a.may_decide) return t('confirm.approver.waits');
  // A service principal's acts for no one.
  return a.user === null ? t('confirm.approver.agent', { agent: a.agent.name }) : t('confirm.approver.asks', { user: a.user });
}

/** A decision's outcome, for the status line, in the words the card showed: "Confirmed: run a
 * command on dev-ssh." (not the tool's name, `shell.run`), and whose it was, from its run's `task`
 * when the list knows it ("…, for the run “Check the disk”."); a grace hold's, "Stopped: …"
 * or "Ran now: …". */
export function decidedText(a: Approval, task: string | null = null): string {
  // Which run's it was, where the list knows: two runs held on one target read alike else.
  const who = task === null ? null : whose(a, task);
  const what = who === null ? plainLower(a) : t('confirm.for', { what: plainLower(a), who });
  if (a.grace_until !== null) return t(a.status === 'confirmed' ? 'confirm.grace.went' : 'confirm.grace.stopped', { what });
  return t(a.status === 'confirmed' ? 'confirm.confirmed' : 'confirm.declined', { what });
}

/** A grace hold's whole seconds left at `now` (Unix ms), rounded up, never below 0; null for a
 * call that waits for a person's confirmation. */
export function graceLeft(a: Approval, now: number): number | null {
  if (a.grace_until === null) return null;
  return Math.max(0, Math.ceil((Date.parse(a.grace_until) - now) / 1000));
}

/** A grace hold's countdown in words: "The agent will type on desk in 4 s", or "… now" once its
 * grace has run out. */
export function graceText(a: Approval, left: number): string {
  return left > 0 ? t('confirm.grace', { what: plainLower(a), left }) : t('confirm.grace.now', { what: plainLower(a) });
}

/** The name of a grace hold's Stop or Run now, in the card's words and whose it is, as
 * `decideLabel`'s. */
export function graceLabel(a: Approval, decision: 'stop' | 'go', task: string | null = null): string {
  const who = whose(a, task);
  const what = plainLower(a);
  return t(decision === 'stop' ? 'confirm.stop.label' : 'confirm.go.label', { what: who === null ? what : t('confirm.for', { what, who }) });
}

/** Whose a confirmation is, where its controls are named: its run's task by its first words
 * (`taskWords`) when the run is known ("the run “Check the disk”"), else an app's or a token's
 * agent by name, as the Inbox's sessions are (`sessionSays`); null for a run's that isn't known
 * here, whose name is no word for a person. Two runs held on one target are told apart
 * by it. */
function whose(a: Approval, task: string | null): string | null {
  if (task !== null) return t('confirm.run', { task: taskWords(task) });
  return a.agent.kind === 'run' ? null : a.agent.name;
}

/** The name of a card's Confirm or Decline, in the card's words too: "Decline: run a command on
 * dev-ssh" (not "Decline shell.run on dev-ssh"), and whose it is, from
 * its run's `task` when it is known: "…, for the run “Check the disk”", or "…, for nightly". */
export function decideLabel(a: Approval, decision: 'confirm' | 'decline', task: string | null = null): string {
  const who = whose(a, task);
  const what = plainLower(a);
  return t(decision === 'confirm' ? 'confirm.yes.label' : 'confirm.no.label', { what: who === null ? what : t('confirm.for', { what, who }) });
}

/** The name of a card's link to its session, to see it first: whose session, as `decideLabel`
 * says it, and on which target. */
export function seeLabel(a: Approval, task: string | null = null): string {
  const who = whose(a, task);
  return who === null ? t('confirm.see.label', { target: a.target }) : t('confirm.see.of', { target: a.target, who });
}

function plainLower(a: Approval): string {
  const what = plainText(a);
  return `${what.charAt(0).toLowerCase()}${what.slice(1)}`;
}

/** The ids a session's Watch links join, each with its kind and label: a desktop's own, or each of
 * a terminal's tty jobs. */
export function watches(s: AgentSession): { readonly id: string; readonly kind: 'desktop' | 'terminal'; readonly label: string }[] {
  if (s.watch !== null) return [{ id: s.watch, kind: 'desktop', label: t('inbox.sessions.watch') }];
  return s.jobs.map((j) => ({ id: j.watch, kind: 'terminal', label: t('inbox.sessions.watch-job', { command: j.command }) }));
}

/** A session's kind, in words: an SSH session's is a terminal, a VNC's or an RDP's a desktop. */
export function kindText(s: AgentSession): string {
  return s.kind === 'ssh' ? t('inbox.sessions.terminal') : t('inbox.sessions.desktop');
}

/** The lease's changes a session's row offers: Pause while the agent acts, and Hand back while it
 * doesn't, for a session with nothing to watch (an agent's SSH session with no tty job), which has
 * no watching tab to change them in; none for one with a Watch link, whose tab has them. */
export function rowLease(s: AgentSession): { readonly pause: boolean; readonly handBack: boolean } {
  if (watches(s).length > 0) return { pause: false, handBack: false };
  return { pause: s.lease.state === 'agent', handBack: s.lease.state !== 'agent' };
}

/** Who acts on a session, in words. */
export function leaseText(s: AgentSession): string {
  switch (s.lease.state) {
    case 'agent':
      return t('lease.state.agent');
    case 'paused':
      return t('lease.state.paused');
    default:
      return t('inbox.sessions.person');
  }
}

/** That a session is suspended, and why: it idled out, or its connection to the target was lost (a
 * sandbox paused by its provider); and what reconnects it: its Watch, or with nothing to watch the
 * agent's next call; `null` while it is connected.
 */
export function suspendedText(s: AgentSession): string | null {
  if (!s.suspended) return null;
  const watched = watches(s).length > 0;
  if (s.suspended_reason === 'lost') return watched ? t('inbox.sessions.suspended.lost') : t('inbox.sessions.suspended.lost.no-watch');
  return watched ? t('inbox.sessions.suspended') : t('inbox.sessions.suspended.no-watch');
}

/** The agent's open request for a person, in Salsa's words; `null` without one. */
export function requestText(s: AgentSession): string | null {
  return s.request === null ? null : t(requestKey(s.request.kind));
}

/** One thing that waits for the person in the Inbox's first list: a held action to confirm, or an
 * agent's request for a person at the keyboard (a sign-in, a code, a CAPTCHA). What the banner's
 * Inbox counts of these, the list shows, each a card. */
export type Asked = { readonly kind: 'confirm'; readonly approval: Approval } | { readonly kind: 'request'; readonly session: AgentSession };

/** When what `asked` waits for is lost if no one answers: a grace hold runs, a confirmation or a
 * request expires; never (Infinity) for a request with no end. */
function endsAt(asked: Asked): number {
  const iso = asked.kind === 'confirm' ? (asked.approval.grace_until ?? asked.approval.expires_at) : (asked.session.request?.expires_at ?? null);
  const at = iso === null ? Number.NaN : Date.parse(iso);
  return Number.isNaN(at) ? Number.POSITIVE_INFINITY : at;
}

/** Since when `asked` has waited. */
function askedAt(asked: Asked): number {
  return Date.parse(asked.kind === 'confirm' ? asked.approval.created_at : (asked.session.request?.created ?? asked.session.created));
}

/** The Inbox's cards: every pending confirmation and every agent's pending request for a person,
 * the one that ends soonest first (what runs or lapses in a minute before what has an hour), and
 * of two that end together the one that has waited longer. */
export function askedOf(approvals: readonly Approval[], sessions: readonly AgentSession[]): Asked[] {
  const all: Asked[] = [
    ...approvals.map((approval) => ({ kind: 'confirm', approval }) as const),
    ...sessions.filter((s) => s.request?.state === 'pending').map((session) => ({ kind: 'request', session }) as const),
  ];
  return all.sort((a, b) => {
    const [ea, eb] = [endsAt(a), endsAt(b)];
    return ea === eb ? askedAt(a) - askedAt(b) : ea - eb;
  });
}

/** A request card's heading, as a confirmation's says who wants to do what: `Your agent wants you
 * to sign in on dev-vnc` for a run's, an app's or a token's agent by its name. */
export function requestWants(s: AgentSession, run: Run | null): string {
  const kind = s.request?.kind;
  const known = kind === 'login' || kind === '2fa' || kind === 'captcha' || kind === 'approval' ? kind : 'other';
  return t(`inbox.request.${known}`, { who: run === null ? s.agent_name : t('confirm.who.yours'), target: s.target });
}
