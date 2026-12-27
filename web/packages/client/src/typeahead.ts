// Typeahead: Mosh's predictive local echo, with Mosh's epoch rule. Pure: the
// page feeds it the keys it sends, the diffs it applies and the emulator's screen afterwards,
// and draws what it says is shown (overlay.ts).
//
// - A printable key typed at the end of the cursor's row is predicted in the cursor's cell, and
//   Backspace there predicts a blank to the left. Any other key, a paste, or a key that can't be
//   predicted starts a new epoch, and nothing more is predicted until an `echo_ack` covers it:
//   after Enter the next prediction waits for the new prompt and anchors on the real cursor.
// - A prediction is shown only while the trigger is on and some prediction of its epoch has been
//   confirmed. So nothing appears at a no-echo prompt: its first prediction is never confirmed.
// - A diff after which the emulator's cell shows a predicted character confirms it there and
//   then: the cell was blank when the key was predicted, and held no earlier prediction, so
//   that is its echo. (The gateway
//   acknowledges a key it expects to be predicted with the next diff it sends, or a quarter of a
//   second after it wrote it: a line typed at a steady pace costs no diff but its echoes.)
// - A diff whose `echo_ack` covers a prediction judges it against the emulator's cell: confirmed
//   if the cell shows the predicted text, refuted otherwise. A refuted shown prediction rolls
//   every prediction back (a misprediction); a refuted tentative one quietly kills its epoch.
// - Full diffs, geometry changes, screen switches, scrolling and reconnects drop everything.
// - Display turns on above an SRTT of 16 ms and off at 8 ms; underlining above 80 ms and off at
//   50 ms. Only the session's controller predicts. Mosh, in a native terminal, shows above 30 ms
//   and stops at 20 ms. A page draws once a frame (16.7 ms at 60 Hz): a prediction is in the
//   next frame after its key, and an echo in the next frame after the round trip. Past a frame
//   of round trip the echo is always a frame or more behind the prediction; under half a frame
//   it is in the same frame more often than not, and a prediction would gain nothing.
// - The controller numbers its keys and pastes (`seq`) only while predictions could be shown
//   soon: above an SRTT of 8 ms, before the first sample, and while a numbered input is still
//   to be judged. An input sent without a number starts a new epoch, so predicting starts again
//   from a confirmed one once numbers resume.

/** Show predictions above this SRTT… */
export const SRTT_TRIGGER_HIGH = 16;
/** …until it falls to this or below. */
export const SRTT_TRIGGER_LOW = 8;
/** Underline them above this SRTT… */
export const FLAG_TRIGGER_HIGH = 80;
/** …until it falls to this or below. */
export const FLAG_TRIGGER_LOW = 50;
/** A prediction not judged within max(this, 3 × SRTT) is dropped. */
export const EXPIRY_MIN_MS = 2000;

/** Keys that send nothing a program sees as text, and change no prediction. */
const INERT_KEYS = new Set(['Shift', 'Control', 'Alt', 'AltGraph', 'Meta', 'CapsLock', 'NumLock', 'ScrollLock', 'Fn', 'Dead']);

/** What the page reads from the emulator. */
export interface ScreenView {
  cols: number;
  rows: number;
  cursor: { x: number; y: number; visible: boolean };
  /** A cell's text: '' for a blank cell. */
  cellText(col: number, row: number): string;
}

/** A key event, as the page sends it. */
export interface KeyPress {
  key: string;
  ctrl: boolean;
  alt: boolean;
  meta: boolean;
  /** A release (or anything but a press or repeat). */
  release: boolean;
}

/** An applied diff. */
export interface AppliedDiff {
  echoAck?: number | undefined;
  full: boolean;
  /** It started a new geometry epoch. */
  newEpoch: boolean;
  /** The emulator's scrollback grew: the screen scrolled. */
  scrolled: boolean;
  /** The active screen switched. */
  switched: boolean;
}

export interface Prediction {
  col: number;
  row: number;
  /** The predicted text; '' for a blank. */
  text: string;
  seq: number;
  epoch: number;
  /** Where the cursor is after it. */
  cursor: { col: number; row: number };
  madeAt: number;
  /** It has been drawn. */
  everShown: boolean;
}

export interface TypeaheadStats {
  made: number;
  shown: number;
  confirmed: number;
  mispredicted: number;
  dropped: number;
}

function blank(text: string): boolean {
  return text === '' || text === ' ';
}

/** Whether `key` is one printable code point Typeahead predicts. */
function printable(key: string): boolean {
  const cp = key.codePointAt(0);
  if (cp === undefined || String.fromCodePoint(cp) !== key) return false;
  return (cp >= 0x20 && cp <= 0x7e) || (cp >= 0xa0 && cp <= 0xff && cp !== 0xad);
}

export class Typeahead {
  /** Predictions are shown (the SRTT trigger). */
  enabled = false;
  /** Shown predictions are underlined. */
  underline = false;
  srttMs: number | null = null;
  epoch = 1;
  confirmedEpoch = 0;
  /** Outstanding predictions, oldest (lowest seq) first. */
  predictions: Prediction[] = [];
  readonly stats: TypeaheadStats = { made: 0, shown: 0, confirmed: 0, mispredicted: 0, dropped: 0 };
  #controller = false;
  /** The seq of the newest input that wasn't predicted; predicting resumes once acked. */
  #waitFor = 0;
  /** The highest `echo_ack` seen. */
  #acked = 0;
  /** The predictions an echo confirms: a character predicted in a blank cell that no earlier
   * prediction was in. (Typed, erased and typed again within a round trip, a cell shows the
   * first key's echo, then a blank, then the last key's: only the ack tells them apart.) */
  readonly #byEcho = new WeakSet<Prediction>();

  /** No prediction can be made: an unpredicted key or paste isn't acknowledged yet. */
  get waiting(): boolean {
    return this.#acked < this.#waitFor;
  }

  /** Whether this page controls the session; only the controller predicts. */
  setController(controller: boolean): void {
    if (controller === this.#controller) return;
    this.#controller = controller;
    if (!controller) this.reset();
    this.#trigger();
  }

  /** A new smoothed round trip from the worker. */
  setSrtt(ms: number): void {
    this.srttMs = ms;
    this.#trigger();
  }

  #trigger(): void {
    const srtt = this.srttMs;
    if (srtt === null || !this.#controller) {
      this.enabled = false;
      this.underline = false;
      return;
    }
    if (srtt > SRTT_TRIGGER_HIGH) this.enabled = true;
    else if (srtt <= SRTT_TRIGGER_LOW) this.enabled = false;
    if (srtt > FLAG_TRIGGER_HIGH) this.underline = true;
    else if (srtt <= FLAG_TRIGGER_LOW) this.underline = false;
  }

  /** Whether the controller numbers its next key or paste: while predictions could be shown soon
   * (an SRTT above the display's lower trigger, or none yet), and while a numbered input is still
   * to be judged. */
  numbers(): boolean {
    if (!this.#controller) return false;
    const srtt = this.srttMs;
    return srtt === null || srtt > SRTT_TRIGGER_LOW || this.predictions.length > 0 || this.waiting;
  }

  /** The controller sent a key or paste without a number: a new epoch. */
  unnumbered(): void {
    if (this.#controller) this.#newEpoch();
  }

  /** Whether `p` is shown now. */
  isShown(p: Prediction): boolean {
    return this.enabled && p.epoch <= this.confirmedEpoch;
  }

  /** The predictions shown now. */
  shown(): Prediction[] {
    return this.predictions.filter((p) => this.isShown(p));
  }

  /** Marks the shown predictions drawn, counting the newly drawn ones. */
  markDrawn(): void {
    for (const p of this.shown()) {
      if (!p.everShown) {
        p.everShown = true;
        this.stats.shown += 1;
      }
    }
  }

  /** Where the cursor will be once the predictions are echoed. */
  predictedCursor(screen: ScreenView): { col: number; row: number } {
    const newest = this.predictions.at(-1);
    return newest === undefined ? { col: screen.cursor.x, row: screen.cursor.y } : { ...newest.cursor };
  }

  /** Starts a new epoch: earlier predictions stay, and are judged as usual. */
  #newEpoch(): void {
    this.epoch += 1;
  }

  /** An input that isn't predicted: a new epoch, and no prediction until it is acknowledged. */
  #unpredicted(seq: number | undefined): void {
    this.#newEpoch();
    if (seq !== undefined) this.#waitFor = Math.max(this.#waitFor, seq);
  }

  /** Whether the row is blank from `col` to its end, in the emulator and in the predictions. */
  #restBlank(screen: ScreenView, row: number, col: number): boolean {
    for (let x = col; x < screen.cols; x++) {
      if (!blank(screen.cellText(x, row))) return false;
      const p = this.predictions.find((q) => q.row === row && q.col === x);
      if (p !== undefined && !blank(p.text)) return false;
    }
    return true;
  }

  #predict(col: number, row: number, text: string, cursor: { col: number; row: number }, seq: number, now: number): Prediction {
    // One prediction per cell: a new one replaces the old.
    const kept = this.predictions.filter((p) => p.row !== row || p.col !== col);
    const p: Prediction = { col, row, text, seq, epoch: this.epoch, cursor, madeAt: now, everShown: false };
    // A character in a cell that is blank, with nothing else on its way to it: the next thing
    // the cell shows is its echo.
    if (!blank(text) && kept.length === this.predictions.length) this.#byEcho.add(p);
    this.predictions = kept;
    this.predictions.push(p);
    this.stats.made += 1;
    return p;
  }

  /**
   * A key the page sent, numbered `seq` (presses and repeats). Returns the prediction it made,
   * if any.
   */
  key(k: KeyPress, seq: number | undefined, screen: ScreenView, now: number): Prediction | null {
    if (k.release || INERT_KEYS.has(k.key)) return null;
    if (!this.#controller || seq === undefined) return null;
    const plain = !k.ctrl && !k.alt && !k.meta;
    const at = this.predictedCursor(screen);
    const canPredict = !this.waiting && screen.cursor.visible && plain;
    if (canPredict && printable(k.key) && at.col <= screen.cols - 2 && this.#restBlank(screen, at.row, at.col)) {
      return this.#predict(at.col, at.row, k.key, { col: at.col + 1, row: at.row }, seq, now);
    }
    if (canPredict && k.key === 'Backspace' && at.col > 0 && this.#restBlank(screen, at.row, at.col)) {
      return this.#predict(at.col - 1, at.row, '', { col: at.col - 1, row: at.row }, seq, now);
    }
    this.#unpredicted(seq);
    return null;
  }

  /** A paste the page sent. */
  paste(seq: number | undefined): void {
    if (this.#controller) this.#unpredicted(seq);
  }

  /** A mouse press the page sent. */
  mouse(): void {
    if (this.#controller) this.#newEpoch();
  }

  /** Drops every prediction and starts a new epoch, without a misprediction. */
  #dropAll(): void {
    this.stats.dropped += this.predictions.length;
    this.predictions = [];
    this.#newEpoch();
  }

  /** `p` was echoed as predicted: its epoch's predictions are shown from here on. */
  #confirm(p: Prediction): void {
    this.confirmedEpoch = Math.max(this.confirmedEpoch, p.epoch);
    this.stats.confirmed += 1;
    this.predictions = this.predictions.filter((q) => q !== p);
  }

  /**
   * A diff was applied. Disruptions drop everything; otherwise each predicted character the
   * screen now shows is confirmed, and each prediction the diff's `echo_ack` covers is judged
   * against the emulator's screen, in seq order. Returns the seqs whose predicted text the
   * screen now shows (their echo arrived).
   */
  diff(d: AppliedDiff, screen: ScreenView, now: number): number[] {
    if (d.echoAck !== undefined) this.#acked = Math.max(this.#acked, d.echoAck);
    const echoed = this.predictions
      .filter((p) => !blank(p.text) && screen.cellText(p.col, p.row) === p.text)
      .map((p) => p.seq);
    if (d.full || d.newEpoch || d.switched || d.scrolled) {
      this.#dropAll();
      return echoed;
    }
    // An echo confirms its prediction without waiting for the ack: the cell was blank when the
    // key was predicted, and no earlier key's echo was still to come to it.
    for (const p of this.predictions.filter((q) => this.#byEcho.has(q) && echoed.includes(q.seq))) this.#confirm(p);
    for (const p of [...this.predictions].sort((a, b) => a.seq - b.seq)) {
      if (p.seq > this.#acked || !this.predictions.includes(p)) continue;
      const cell = screen.cellText(p.col, p.row);
      if (blank(p.text) ? blank(cell) : cell === p.text) {
        this.#confirm(p);
      } else if (p.epoch > this.confirmedEpoch) {
        // Tentative: its epoch, and every later one, dies quietly.
        const dead = this.predictions.filter((q) => q.epoch >= p.epoch);
        this.stats.dropped += dead.length;
        this.predictions = this.predictions.filter((q) => q.epoch < p.epoch);
        this.#newEpoch();
      } else {
        // Shown: roll everything back.
        if (p.everShown) this.stats.mispredicted += 1;
        else this.stats.dropped += 1;
        this.stats.dropped += this.predictions.length - 1;
        this.predictions = [];
        this.#newEpoch();
      }
    }
    this.expire(now);
    return echoed;
  }

  /** Drops predictions not judged within max(2 s, 3 × SRTT). */
  expire(now: number): void {
    const limit = Math.max(EXPIRY_MIN_MS, 3 * (this.srttMs ?? 0));
    const kept = this.predictions.filter((p) => now - p.madeAt <= limit);
    this.stats.dropped += this.predictions.length - kept.length;
    this.predictions = kept;
  }

  /** The connection reconnected, or the session ended: start over, keeping the stats. */
  reset(): void {
    this.#dropAll();
    this.#waitFor = 0;
    this.#acked = 0;
  }
}
