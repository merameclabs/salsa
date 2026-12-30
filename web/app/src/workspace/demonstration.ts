// Teaching a skill by demonstrating it: what the person sends a
// desktop while they teach, as steps. The session's tap (DesktopSession's `tap`) tells the recorder
// each pointer state and keysym as it is sent; the recorder makes steps of them, as a person would
// tell them:
//
// - **A press** of the pointer's buttons is a click there (the right button's a right-click); its
//   release more than a few pixels away makes it a drag; a second left click on the same spot soon
//   after makes it a double-click. The step is made at the press, so its screen is the one the
//   person acted on.
// - **Keys:** printable keys with no Ctrl, Alt or Super held are typed text, run together into one
//   step until the person does something else (Backspace takes back a character typed); any other
//   key is pressed keys, named as xdotool names them (`Return`, `ctrl+l`). Alt or Super pressed
//   and released alone, with nothing between, is a step of its own (`super` opens the Start menu,
//   `alt` a window's menu bar), made at the release; Shift or Ctrl alone is none (it does nothing,
//   and a person lets one go often without typing).
//
// Pure: it neither reads the screen nor draws; the panel gives each new step its screen.

import type { DemonstrationStep } from '@salsa/api';

import { INPUT, LIMITS, inputName } from '../skills/model.ts';

/** The most steps a demonstration holds (`skill_draft`'s). */
export const MAX_STEPS = 90;
/** The longest typed text of one step, in characters. */
export const MAX_TYPED = LIMITS.input;
/** How far (desktop pixels, either way) a release may be from its press and still be a click. */
const SLOP = 4;
/** How soon (ms) a second click on the same spot makes a double-click. */
const DOUBLE_MS = 500;

export type DemoAct =
  | { readonly action: 'click' | 'double_click' | 'right_click'; readonly x: number; readonly y: number }
  | { readonly action: 'drag'; readonly x: number; readonly y: number; readonly to_x: number; readonly to_y: number }
  | { readonly action: 'type'; readonly text: string }
  | { readonly action: 'key'; readonly keys: string };

/** A step: what the person did, and the screen it acted on (base64 PNG, once read). */
export interface DemoStep {
  readonly id: number;
  act: DemoAct;
  screen: string | null;
  /** How much smaller `screen` is than the desktop, each way: the steps' places go with it. */
  scale?: readonly [number, number];
}

/** What the session's tap tells: as `TappedInput` in @salsa/client's desktop session. */
export type Tapped =
  | { readonly kind: 'pointer'; readonly x: number; readonly y: number; readonly buttons: number }
  | { readonly kind: 'key'; readonly keysym: number; readonly down: boolean };

/** Modifier keysyms, the left key's and the right's, by the name a chord gives them. AltGr (0xfe03)
 * isn't one: it types. */
const MODIFIERS: ReadonlyMap<number, 'shift' | 'ctrl' | 'alt' | 'super'> = new Map(
  ([[0xffe1, 'shift'], [0xffe3, 'ctrl'], [0xffe9, 'alt'], [0xffeb, 'super']] as const).flatMap(([left, name]) => [[left, name], [left + 1, name]] as const),
);

/** X's names of the keys that type nothing, as xdotool takes them. */
const NAMES: ReadonlyMap<number, string> = new Map([
  [0xff08, 'BackSpace'],
  [0xff09, 'Tab'],
  [0xff0d, 'Return'],
  [0xff1b, 'Escape'],
  [0xffff, 'Delete'],
  [0xff50, 'Home'],
  [0xff51, 'Left'],
  [0xff52, 'Up'],
  [0xff53, 'Right'],
  [0xff54, 'Down'],
  [0xff55, 'Page_Up'],
  [0xff56, 'Page_Down'],
  [0xff57, 'End'],
  [0xff63, 'Insert'],
  [0xff67, 'Menu'],
  [0xff13, 'Pause'],
  [0xff61, 'Print'],
  ...Array.from({ length: 12 }, (_, i) => [0xffbe + i, `F${i + 1}`] as [number, string]),
]);

const BACKSPACE = 0xff08;

/** The modifiers that are a step pressed alone. */
const ALONE: ReadonlySet<string> = new Set(['alt', 'super']);

/** The character a keysym types, or null for one that types none: a control (C0, DEL, C1) or a
 * lone surrogate is none, as @salsa/client's `textKeysyms` skips them (a key event of "\0" comes
 * as 0x01000000), and no step's text holds one. */
export function typedBy(keysym: number): string | null {
  if ((keysym >= 0x20 && keysym <= 0x7e) || (keysym >= 0xa0 && keysym <= 0xff)) return String.fromCodePoint(keysym);
  if (keysym < 0x0100_0000 || keysym > 0x0110_ffff) return null;
  const c = keysym - 0x0100_0000;
  if (c < 0x20 || (c >= 0x7f && c <= 0x9f) || (c >= 0xd800 && c <= 0xdfff)) return null;
  return String.fromCodePoint(c);
}

/** A key's name in a chord: X's for a named key, `space`, or the character (a letter lowercase). */
function keyName(keysym: number): string | null {
  const named = NAMES.get(keysym);
  if (named !== undefined) return named;
  const c = typedBy(keysym);
  if (c === null) return null;
  return c === ' ' ? 'space' : c.toLowerCase();
}

export class Recorder {
  readonly #now: () => number;
  readonly #steps: DemoStep[] = [];
  #next = 1;
  #buttons = 0;
  /** The press being held: its place and buttons, its step, or the click it makes a double-click. */
  #press: { readonly x: number; readonly y: number; readonly buttons: number; readonly step: DemoStep | null; readonly double: DemoStep | null } | null = null;
  /** The last click, which a second press on its spot soon after makes a double-click. */
  #lastClick: { readonly at: number; readonly step: DemoStep } | null = null;
  /** The typed text that more typing goes on with. */
  #typing: DemoStep | null = null;
  readonly #held = new Set<number>();
  /** A modifier pressed with nothing else held, which is a step if it is released so. */
  #alone: number | null = null;
  /** A step was refused: the demonstration had its most. */
  full = false;

  constructor(now: () => number = () => performance.now()) {
    this.#now = now;
  }

  /** The steps so far, in order. */
  get steps(): readonly DemoStep[] {
    return this.#steps;
  }

  /** Takes a tapped input: the new step it made, which wants its screen, or null. */
  take(input: Tapped): DemoStep | null {
    return input.kind === 'pointer' ? this.#pointer(input.x, input.y, input.buttons) : this.#key(input.keysym, input.down);
  }

  #add(act: DemoAct): DemoStep | null {
    if (this.#steps.length >= MAX_STEPS) {
      this.full = true;
      return null;
    }
    const step: DemoStep = { id: this.#next++, act, screen: null };
    this.#steps.push(step);
    return step;
  }

  #pointer(x: number, y: number, buttons: number): DemoStep | null {
    const was = this.#buttons;
    this.#buttons = buttons;
    if (was === 0 && buttons !== 0) {
      this.#typing = null;
      this.#alone = null;
      const last = this.#lastClick;
      const act = last?.step.act;
      if (
        buttons === 1 &&
        last !== null &&
        act?.action === 'click' &&
        Math.abs(act.x - x) <= SLOP &&
        Math.abs(act.y - y) <= SLOP &&
        this.#now() - last.at <= DOUBLE_MS &&
        this.#steps.at(-1) === last.step
      ) {
        this.#press = { x, y, buttons, step: null, double: last.step };
        return null;
      }
      const step = this.#add({ action: (buttons & 4) !== 0 && (buttons & 1) === 0 ? 'right_click' : 'click', x, y });
      this.#press = { x, y, buttons, step, double: null };
      return step;
    }
    if (was !== 0 && buttons === 0 && this.#press !== null) {
      const press = this.#press;
      this.#press = null;
      this.#lastClick = null;
      if (press.double !== null) {
        const act = press.double.act;
        if (act.action === 'click') press.double.act = { action: 'double_click', x: act.x, y: act.y };
        return null;
      }
      const step = press.step;
      if (step === null) return null;
      if (press.buttons === 1 && (Math.abs(x - press.x) > SLOP || Math.abs(y - press.y) > SLOP)) {
        step.act = { action: 'drag', x: press.x, y: press.y, to_x: x, to_y: y };
      } else if (step.act.action === 'click') {
        this.#lastClick = { at: this.#now(), step };
      }
    }
    return null;
  }

  #key(keysym: number, down: boolean): DemoStep | null {
    const modifier = MODIFIERS.get(keysym);
    if (modifier !== undefined) {
      if (down) {
        // A key held repeats its press: it is still alone.
        if (this.#held.has(keysym)) return null;
        this.#alone = this.#held.size === 0 && this.#buttons === 0 && ALONE.has(modifier) ? keysym : null;
        this.#held.add(keysym);
        return null;
      }
      this.#held.delete(keysym);
      if (this.#alone !== keysym) return null;
      this.#alone = null;
      this.#typing = null;
      this.#lastClick = null;
      return this.#add({ action: 'key', keys: modifier });
    }
    if (!down) return null;
    this.#alone = null;
    const held = new Set([...this.#held].map((k) => MODIFIERS.get(k)));
    const chord = (['ctrl', 'alt', 'super'] as const).filter((m) => held.has(m));
    const typed = typedBy(keysym);
    this.#lastClick = null;
    if (typed !== null && chord.length === 0) {
      const open = this.#typing;
      if (open !== null && open.act.action === 'type' && [...open.act.text].length < MAX_TYPED && this.#steps.at(-1) === open) {
        open.act = { action: 'type', text: open.act.text + typed };
        return null;
      }
      const step = this.#add({ action: 'type', text: typed });
      this.#typing = step;
      return step;
    }
    const open = this.#typing;
    if (keysym === BACKSPACE && chord.length === 0 && !held.has('shift') && open !== null && open.act.action === 'type' && this.#steps.at(-1) === open) {
      const text = [...open.act.text].slice(0, -1).join('');
      if (text === '') {
        this.#steps.pop();
        this.#typing = null;
      } else open.act = { action: 'type', text };
      return null;
    }
    // A key that types and names nothing (a control character, Caps Lock) is no step, and the
    // typing goes on past it.
    const name = keyName(keysym);
    if (name === null) return null;
    this.#typing = null;
    // Shift is in the chord only where it types nothing of its own: shift+Tab, ctrl+shift+t.
    const shift = held.has('shift') && (typed === null || chord.length > 0) ? ['shift'] : [];
    return this.#add({ action: 'key', keys: [...chord, ...shift, name].join('+') });
  }
}

/** What is wrong with the inputs the person named for typed steps (by step id): the step ids of
 * those that break the rule, and of those that name an input another text was marked as. */
export function inputFaults(steps: readonly DemoStep[], inputs: ReadonlyMap<number, string>): { readonly bad: readonly number[]; readonly twice: readonly number[] } {
  const bad: number[] = [];
  const twice: number[] = [];
  const texts = new Map<string, string>();
  for (const step of steps) {
    const said = (inputs.get(step.id) ?? '').trim();
    if (said === '' || step.act.action !== 'type') continue;
    const name = inputName(said);
    if (!INPUT.test(name)) {
      bad.push(step.id);
      continue;
    }
    const was = texts.get(name);
    if (was !== undefined && was !== step.act.text) twice.push(step.id);
    else texts.set(name, step.act.text);
  }
  return { bad, twice };
}

/** The keys that edit the text of the field the focus is in, and leave it there. */
const EDITS = /^((ctrl|shift)\+)*(Left|Right|Up|Down|Home|End|Delete|BackSpace|Insert|[auvxz])$/;

/** The typing in each field, in order: its typed steps, over the keys that edit it. The last is
 * the field typing would go on in after `steps`. */
export function fieldsOf(steps: readonly DemoStep[]): DemoStep[][] {
  const fields: DemoStep[][] = [[]];
  for (const step of steps) {
    if (step.act.action === 'type') fields.at(-1)!.push(step);
    else if (step.act.action !== 'key' || !EDITS.test(step.act.keys)) fields.push([]);
  }
  return fields;
}

/** Whether a step goes on from the one before it, in the fields of one form: what it did shows on
 * the next screen, so its own isn't sent. A key that isn't Tab or an edit (Return, F2, ctrl+s) is
 * none: its screen is the one with the form filled in, its fields' labels with it. */
function goesOn(step: DemoStep, before: DemoStep | undefined): boolean {
  const typing = (s: DemoStep | undefined) => s?.act.action === 'type' || (s?.act.action === 'key' && (EDITS.test(s.act.keys) || /Tab$/.test(s.act.keys)));
  return typing(step) && typing(before);
}

/** `skill_draft`'s steps: each step with its screen (a step whose screen never came has the
 * nearest one's; one that goes on from the step before has none), its place on that screen, and the
 * input its typed text was marked as, or that it is a secret (`secrets`, by step id), without it. */
export function draftSteps(steps: readonly DemoStep[], inputs: ReadonlyMap<number, string>, secrets: ReadonlySet<number>, end: string | null): DemonstrationStep[] {
  const near = (i: number): DemoStep | undefined => {
    for (let d = 0; d < steps.length; d++) {
      const s = [steps[i + d], steps[i - d]].find((x) => x !== undefined && x.screen !== null);
      if (s !== undefined) return s;
    }
    return undefined;
  };
  return steps.map((step, i) => {
    const shown = near(i);
    const [sx, sy] = shown?.scale ?? [1, 1];
    const { act } = step;
    const screen = goesOn(step, steps[i - 1]) ? {} : { screen: shown?.screen ?? end ?? '' };
    if (act.action === 'key') return { ...act, ...screen };
    if (act.action === 'type') {
      if (secrets.has(step.id)) return { action: 'type', secret: true, ...screen };
      const input = inputName(inputs.get(step.id) ?? '');
      return { ...act, ...(input === '' ? {} : { input }), ...screen };
    }
    const place = { x: Math.floor(act.x * sx), y: Math.floor(act.y * sy) };
    if (act.action === 'drag') return { action: 'drag', ...place, to_x: Math.floor(act.to_x * sx), to_y: Math.floor(act.to_y * sy), ...screen };
    return { action: act.action, ...place, ...screen };
  });
}
