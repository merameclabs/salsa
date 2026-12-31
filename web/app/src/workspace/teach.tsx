// Teach a skill, a desktop target's: from the Session menu, the
// person does the task once while Salsa watches, then stops. The strip says how many steps it has
// seen, with Stop and Cancel; Stop opens the dialog of what they did: a line on what to do next,
// then the steps (demonstration.ts's, a click with the part of the screen it was on), where a slip
// is left out and each typed value may be named as an input or marked a secret; under them the
// person says what the clicks don't (how they choose, what to check), and the provider may be
// changed when there are several. What a newcomer must read is one line at each place: the
// strip's, the dialog's, the line over what was typed, the line over the screens.
// Draft the skill sends the steps and their screens (`skill_draft`); the draft goes to the Skills
// page's New skill dialog, to read, edit and save as any skill.
//
// - **What is watched:** the desktop session's tap (internal to @salsa/client) is told each pointer
//   state and keysym the page sends; each new step's screen is what the canvas showed as it was
//   sent, a PNG from the display worker (`look`), of the size a run's model sees
//   a desktop at (FIT), so that a step's place is where a run would look. Nothing is sent to the
//   server until Draft the skill.
// - **A secret** (a password, a code): what was typed is never sent, nor shown in the list. All that
//   was typed is one until the person unticks it, by that step alone. The display worker judges
//   whether the screen showed it, but a slow desktop draws a user name while the password is typed,
//   and it took the one for the other: so what it says unticks nothing by itself. The dialog lists
//   the steps the screen seems to have shown, and one press of the person's unticks those, or ticks
//   them again. Before it a value is its first letter and dots there, since a password the screen hid
//   may be among them; after it, all of it, to be read before anything is sent.
// - **A secret on the screens** is covered on every one sent, where the display worker finds it
//   (cover.ts there, which says what it misses): the dialog says that some may be left, and shows
//   the screens as they are sent.
// - **The focus:** Cancel gives the keyboard back to the desktop. Stop gives it to the list of what
//   the screen showed, at the top; not to its button, since a Return meant for the desktop would say
//   "no secrets" for the person. Without a list it goes to Draft, under all the steps. A wrong field
//   has it once Draft is pressed, and a refused draft keeps it on Draft with the reason in the
//   status; Discard and Escape give it back to the desktop.
// - **Both kinds of keyboard:** an RDP desktop in physical mode sends scancodes, and the tap is
//   told the keysym each key means, so what the person types there is a step as on VNC.

import type { RefObject } from 'preact';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';

import { api, fieldErrors, isCode, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Dialog } from '../ds/dialog.tsx';
import { Field, TextArea } from '../ds/field.tsx';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { href } from '../routes.ts';
import { handDraft } from '../skills/handoff.ts';
import { LIMITS, firstOf, longOf } from '../skills/model.ts';
import { useWriter } from '../skills/provider.tsx';
import { sentence } from './agent-model.ts';
import { type DemoAct, type DemoStep, Recorder, draftSteps, fieldsOf, inputFaults } from './demonstration.ts';
import { type Cover, FIT, type Watched, watched } from './screen.ts';

/** A step in the person's words; a secret's are not said. */
function stepText(act: DemoAct, secret: boolean): string {
  return secret ? t('teach.step.secret') : t(`teach.step.${act.action}`, act);
}

/** A little of a typed value, for the person who typed it to know it by: the first letter, unless it
 * is short, and as many dots for any, since a password the screen hid may be among them. */
function hintOf(text: string): string {
  const [first, ...rest] = text;
  return `${rest.length < 5 ? '' : first}••••••`;
}

const PNG = 'data:image/png;base64,';

/** Where the field is that `step` clicked into: a part of its screen, from well left of the click and
 * above it, where a form has the field's name. */
function FieldPicture({ step, label }: { readonly step: DemoStep; readonly label: string }) {
  if (!('x' in step.act) || step.screen === null) return null;
  const [sx, sy] = step.scale ?? [1, 1];
  const [left, top] = [step.act.x * sx - 460, step.act.y * sy - 80].map((v) => Math.max(0, Math.round(v)));
  return (
    <svg role="img" aria-label={label} class="teach-field" viewBox={`${left} ${top} 540 110`}>
      <image href={PNG + step.screen} />
    </svg>
  );
}

/** What was demonstrated: the steps, and the screen once the person was done. */
export interface Demonstrated {
  readonly target: string;
  readonly steps: readonly DemoStep[];
  readonly end: string | null;
  /** The part of the screen each click and drag was on, by step id: a data URL. */
  readonly pictures: ReadonlyMap<number, string>;
  /** The screens in the order they were read, which `covers` answers in. */
  readonly screens: readonly (string | null)[];
  /** Where each screen shows what was typed in these fields (by the id of their first step): each
   * field is looked for once, when it is first asked for, since that reads every screen. The answer
   * lacks a screen that couldn't be searched. */
  readonly covers: (fields: readonly number[]) => Promise<readonly (readonly Cover[])[]>;
  /** The screens are needed no more. */
  readonly letGo: () => void;
  /** The steps whose typing the screen hid, by id, as far as its pictures tell. */
  readonly hidden: ReadonlySet<number>;
}

/** A screen it couldn't tell of is covered whole. */
const WHOLE: readonly Cover[] = [{ field: 0, x: 0, y: 0, width: FIT[0], height: FIT[1] }];

/** `png`, as it is sent: what was typed as a secret covered, wherever it was found. */
async function coveredOf(png: string, { steps, screens, covers }: Demonstrated, secrets: ReadonlySet<number>): Promise<string> {
  const fields = fieldsOf(steps).filter((field) => field.some((x) => secrets.has(x.id)));
  const over = fields.length === 0 ? [] : ((await covers(fields.map((field) => field[0]!.id)))[screens.lastIndexOf(png)] ?? WHOLE);
  if (over.length === 0) return png;
  const image = new Image();
  image.src = PNG + png;
  await image.decode();
  const canvas = document.createElement('canvas');
  [canvas.width, canvas.height] = [image.width, image.height];
  const on = canvas.getContext('2d')!;
  on.drawImage(image, 0, 0);
  on.fillStyle = '#777';
  for (const c of over) on.fillRect(c.x, c.y, c.width, c.height);
  return canvas.toDataURL().slice(PNG.length);
}

/** The strip while the person teaches: how many steps, Stop and Cancel. */
export function TeachStrip({ element, target, onStopped, onCancel }: {
  readonly element: RefObject<HTMLElement>;
  readonly target: string;
  readonly onStopped: (shown: Demonstrated) => void;
  readonly onCancel: () => void;
}) {
  const [count, setCount] = useState(0);
  const [full, setFull] = useState(false);
  const [busy, setBusy] = useState(false);
  // The desktop watched, and what records it.
  const watching = useRef<readonly [Watched, Recorder] | null>(null);
  const looks = useRef<Promise<string | null>[]>([]);
  const pictures = useRef(new Map<number, string>());
  const hidden = useRef(new Set<number>());

  // Before the strip is painted: once it says it watches, every act is seen.
  useLayoutEffect(() => {
    const s = watched(element.current);
    if (s === null) {
      onCancel();
      return undefined;
    }
    const r = new Recorder();
    watching.current = [s, r];
    // The screen is kept from here on, so that each look has it as it was at its act.
    void s.covers([]);
    s.tap = (input) => {
      const step = r.take(input);
      if (step !== null) looks.current.push(look(s, r.steps.slice(0, -1), step));
      setCount(r.steps.length);
      setFull(r.full);
    };
    return () => {
      s.tap = null;
      // What a cancelled demonstration showed is let go.
      if (watching.current !== null) void s.covers(null);
    };
  }, []);

  /** Reads the screen as it is now: `step`'s (null: the last), and what came of the typing in the
   * field before it. */
  const look = async (s: Watched, steps: readonly DemoStep[], step: DemoStep | null) => {
    const act = step?.act;
    const field = fieldsOf(steps).at(-1)!;
    const typed = field.map((x) => (x.act.action === 'type' ? x.act.text : '')).join('');
    const shown = await s.look({
      fit: FIT,
      at: act !== undefined && 'x' in act ? [act.x, act.y] : undefined,
      typed: [...typed].length,
      digit: /^\d$/.test(typed),
      field: field[0]?.id,
      goesOn: typed !== '' && step !== null && fieldsOf([...steps, step]).length === fieldsOf(steps).length,
    });
    // A screen that couldn't be read showed nothing of what was typed.
    if (shown?.hid !== false && field[0] !== undefined) hidden.current.add(field[0].id);
    if (shown === null) return null;
    if (step !== null) {
      step.screen = shown.png;
      step.scale = shown.scale;
      if (shown.part !== null) pictures.current.set(step.id, PNG + shown.part);
    }
    return shown.png;
  };

  const stop = () => {
    if (watching.current === null) return;
    const [s, r] = watching.current;
    watching.current = null;
    s.tap = null;
    setBusy(true);
    const steps = [...r.steps];
    Promise.all([...looks.current, look(s, steps, null)]).then((screens) => {
      const asked = new Map<number, ReturnType<Demonstrated['covers']>>();
      const covers = async (fields: readonly number[]) => {
        const more = fields.filter((field) => !asked.has(field));
        // A session that went away meanwhile doesn't answer.
        const answer = Promise.race([s.covers(more), new Promise<[]>((none) => setTimeout(none, 60_000, []))]);
        for (const field of more) asked.set(field, answer);
        const found = await Promise.all(fields.map((field) => asked.get(field)!));
        return found.some((f) => f.length < screens.length) ? [] : screens.map((_, i) => found.flatMap((f) => f[i]!).filter((c) => fields.includes(c.field)));
      };
      // What is typed in a field is hidden whole, or not at all.
      const fields = fieldsOf(steps).filter((field) => field.some((x) => hidden.current.has(x.id)));
      if (fields.length > 0) void covers(fields.map((field) => field[0]!.id));
      onStopped({
        target,
        steps,
        screens,
        covers,
        letGo: () => void s.covers(null),
        end: screens.at(-1) ?? null,
        pictures: pictures.current,
        hidden: new Set(fields.flat().map((x) => x.id)),
      });
    });
  };

  return (
    <div role="group" aria-label={t('teach.label')} class="session-lease" data-testid="app-teach">
      <p role="status" data-testid="app-teach-count" class="session-lease-state">
        {full ? t('teach.full', { count }) : t('teach.count', { count })}
      </p>
      <Button variant="primary" testId="app-teach-stop" busy={busy} onClick={stop}>
        {t('teach.stop')}
      </Button>
      <Button testId="app-teach-cancel" busy={busy} onClick={onCancel}>
        {t('teach.cancel')}
      </Button>
    </div>
  );
}

/** The dialog of what was demonstrated: inputs named, the provider chosen, and Draft the skill. */
export function TeachDialog({ shown, onClose, returnFocus }: {
  readonly shown: Demonstrated | null;
  readonly onClose: () => void;
  /** Where the keyboard goes when the dialog closes: the desktop (Stop's button, its opener, is
   * gone by then). */
  readonly returnFocus: () => HTMLElement | null;
}) {
  const first = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const [about, setAbout] = useState('');
  const [inputs, setInputs] = useState<ReadonlyMap<number, string>>(new Map());
  // The typed steps the person said are no secret, by id, of the demonstration `of`: of another, or
  // before they say anything, all that was typed is one.
  const [told, setTold] = useState<{ readonly of: Demonstrated | null; readonly ids: ReadonlySet<number> }>({ of: null, ids: new Set() });
  const tell = (secret: boolean, ids: readonly number[]) =>
    setTold((was) => ({ of: shown, ids: new Set([...(was.of === shown ? was.ids : [])].filter((x) => !ids.includes(x)).concat(secret ? [] : ids)) }));
  // Those the last press unticked together.
  const [together, setTogether] = useState<readonly number[]>([]);
  const secrets = useMemo<ReadonlySet<number>>(
    () => new Set((shown?.steps ?? []).filter((s) => s.act.action === 'type' && !(told.of === shown && told.ids.has(s.id))).map((s) => s.id)),
    [shown, told],
  );
  // The slips the person left out.
  const [removed, setRemoved] = useState<ReadonlySet<number>>(new Set());
  const [errors, setErrors] = useState<Readonly<Record<string, string>>>({});
  const [status, setStatus] = useState('');
  const [busy, setBusy] = useState(false);
  const asked = useRef(0);
  const writer = useWriter(shown, 'app-teach-provider', setStatus);

  useEffect(() => {
    if (shown === null) return;
    setAbout('');
    setInputs(new Map());
    setRemoved(new Set());
    setTogether([]);
    setErrors({});
    setStatus('');
    setBusy(false);
  }, [shown]);

  const steps = (shown?.steps ?? []).filter((s) => !removed.has(s.id));
  const typed = steps.filter((s) => s.act.action === 'type');
  /** The secrets the screen seems to have shown; with none left, those just unticked together. */
  const seen = typed.filter((s) => secrets.has(s.id) && shown?.hidden.has(s.id) === false);
  const listed = seen.length > 0 ? seen : typed.filter((s) => together.includes(s.id) && !secrets.has(s.id));
  /** There is something to draft, and a model to draft it. */
  const ready = steps.length > 0 && !writer.none;

  /** A field's own: what was wrong with it is no longer said once it is changed. */
  const field = (id: string, value: string, set: (value: string) => void) => ({
    id,
    value,
    onInput: (now: string) => {
      set(now);
      setErrors(({ [id]: _, ...rest }) => rest);
    },
    error: errors[id],
    errorAlert: true,
  });

  /** The screens of the steps and the last, and the steps, as they are sent. */
  const sent = async (shown: Demonstrated) => {
    const all = draftSteps(steps, inputs, secrets, shown.end);
    const screens = await Promise.all([...all.map((s) => s.screen), shown.end].map((png) => png && coveredOf(png, shown, secrets)));
    return [screens, all.map((s, i) => (s.screen ? { ...s, screen: screens[i]! } : s))] as const;
  };

  // The screens as they are sent, while the person looks at them.
  const [looking, setLooking] = useState(false);
  const [screens, setScreens] = useState<readonly (string | null | undefined)[]>([]);
  useEffect(() => {
    let on = looking && shown !== null;
    if (on) void sent(shown!).then(([now]) => on && setScreens(now));
    return () => {
      on = false;
    };
  }, [looking, shown, secrets, removed]);

  const draft = async () => {
    if (shown === null || busy) return;
    const found: Record<string, string> = {};
    const faults = inputFaults(steps.filter((s) => !secrets.has(s.id)), inputs);
    const long = longOf(about.trim(), LIMITS.about);
    if (long !== null) found['app-teach-about'] = long;
    for (const id of faults.bad) found[`app-teach-input-${id}`] = t('teach.input.invalid');
    for (const id of faults.twice) found[`app-teach-input-${id}`] = t('teach.input.twice', { name: (inputs.get(id) ?? '').trim() });
    setErrors(found);
    // The focus goes to the first field that is wrong.
    const wrong = firstOf(['app-teach-about', ...typed.map((s) => `app-teach-input-${s.id}`)], found);
    if (wrong !== null) return document.getElementById(wrong)?.focus();
    setBusy(true);
    setStatus(t('skills.writing'));
    const seq = ++asked.current;
    const [screens, sending] = await sent(shown);
    if (seq !== asked.current) return;
    const end = screens.at(-1);
    const body = {
      target: shown.target,
      ...writer.body,
      ...(about.trim() === '' ? {} : { about: about.trim() }),
      steps: sending,
      ...(end ? { end } : {}),
    };
    api.skillDraft(body).then(
      (answer) => {
        if (seq !== asked.current) return;
        setBusy(false);
        if (answer.draft === null) {
          setStatus(t('teach.trouble', { why: sentence(answer.trouble ?? '') }));
          return;
        }
        handDraft({ ...answer.draft, questions: answer.questions });
        close();
        go(href({ view: 'skills' }));
      },
      (e: unknown) => {
        if (seq !== asked.current) return;
        setBusy(false);
        // The provider may be gone, or another come: the list is read again.
        writer.read();
        const wrong = fieldErrors(e)[0];
        const large = isCode(e, 413) || /\/(screen|end)$/.test(wrong?.name ?? '');
        setStatus(large ? t('teach.large') : t('teach.trouble', { why: sentence(wrong?.detail ?? messageOf(e)) }));
      },
    );
  };

  const close = () => {
    asked.current++;
    shown?.letGo();
    onClose();
  };

  return (
    <Dialog
      id="app-teach-dialog"
      open={shown !== null}
      title={t('teach.title')}
      message={<p>{steps.length === 0 ? t('teach.none') : t('teach.text')}</p>}
      onClose={close}
      initialFocus={seen.length > 0 ? list : first}
      returnFocus={returnFocus}
      buttons={
        <>
          {ready && (
            <Button variant="primary" type="submit" form="app-teach-form" busy={busy} testId="app-teach-draft" buttonRef={first}>
              {t('teach.draft')}
            </Button>
          )}
          <Button testId="app-teach-discard" onClick={close} {...(ready ? {} : { buttonRef: first })}>
            {t('teach.discard')}
          </Button>
        </>
      }
    >
      <form
        id="app-teach-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void draft();
        }}
      >
        {typed.length > 0 && <p data-testid="app-teach-typed">{t('teach.typed')}</p>}
        {listed.length > 0 && (
          <div ref={list} tabIndex={-1} class="admin-section" role="group" aria-label={t('teach.seen.label')} aria-describedby="app-teach-seen-text" data-testid="app-teach-seen">
            <p id="app-teach-seen-text" role="status">{t(seen.length > 0 ? 'teach.seen' : 'teach.seen.told')}</p>
            <ul>
              {listed.map((s) => {
                const n = steps.indexOf(s);
                const text = s.act.action === 'type' ? s.act.text : '';
                const before = steps[n - 1];
                return (
                  <li key={s.id} data-testid="app-teach-seen-step">
                    {t('teach.seen.step', { n: n + 1, text: seen.length > 0 ? hintOf(text) : text })}
                    {before !== undefined && <FieldPicture step={before} label={t('teach.step.picture', { n })} />}
                  </li>
                );
              })}
            </ul>
            <div class="confirm-buttons">
              <Button
                testId="app-teach-seen-untick"
                onClick={() => {
                  const ids = listed.map((s) => s.id);
                  setTogether(ids);
                  tell(seen.length === 0, ids);
                }}
              >
                {t(seen.length > 0 ? 'teach.seen.untick' : 'teach.seen.tick', { count: listed.length })}
              </Button>
            </div>
          </div>
        )}
        {steps.length > 0 && (
          <ol aria-label={t('teach.steps')} data-testid="app-teach-steps">
            {steps.map((step, i) => {
              return (
                <li key={step.id} class="teach-step" data-testid="app-teach-step">
                  <span data-testid="app-teach-step-text">{stepText(step.act, secrets.has(step.id))}</span>{' '}
                  <Button
                    variant="quiet"
                    size="small"
                    testId="app-teach-step-remove"
                    label={t('teach.step.remove.label', { n: i + 1 })}
                    onClick={() => {
                      setRemoved((was) => new Set(was).add(step.id));
                      // The button goes with its step: the focus to the first that is always there.
                      document.getElementById('app-teach-about')?.focus();
                    }}
                  >
                    {t('teach.step.remove')}
                  </Button>
                  {shown?.pictures.has(step.id) === true && <img class="teach-step-picture" src={shown.pictures.get(step.id)} alt={t('teach.step.picture', { n: i + 1 })} data-testid="app-teach-step-picture" />}
                  {step.act.action === 'type' && (
                    <div class="teach-typed">
                      {!secrets.has(step.id) && (
                        <Field
                          {...field(`app-teach-input-${step.id}`, inputs.get(step.id) ?? '', (value) => setInputs((was) => new Map(was).set(step.id, value)))}
                          testId="app-teach-input"
                          label={t('teach.input', { n: i + 1 })}
                        />
                      )}
                      <label class="ds-radio">
                        <input
                          type="checkbox"
                          data-testid="app-teach-secret"
                          checked={secrets.has(step.id)}
                          aria-label={t('teach.secret.label', { n: i + 1 })}
                          onChange={(e) => tell((e.currentTarget as HTMLInputElement).checked, [step.id])}
                          onKeyDown={(e) => {
                            const by = { ArrowDown: 1, ArrowUp: -1 }[e.key];
                            if (by === undefined) return;
                            e.preventDefault();
                            const all = [...e.currentTarget.closest('ol')!.querySelectorAll<HTMLElement>('input[type=checkbox]')];
                            all[all.indexOf(e.currentTarget) + by]?.focus();
                          }}
                        />
                        <span>{t('teach.secret')}</span>
                      </label>
                    </div>
                  )}
                </li>
              );
            })}
          </ol>
        )}
        {steps.length > 0 && (
          <TextArea
            {...field('app-teach-about', about, setAbout)}
            label={t('teach.about')}
            description={t('teach.about.help')}
            rows={3}
          />
        )}
        {typed.some((x) => secrets.has(x.id)) && <p data-testid="app-teach-screens-note">{t('teach.screens.note')}</p>}
        {steps.length > 0 && (
          <details data-testid="app-teach-screens" onToggle={(e) => setLooking((e.currentTarget as HTMLDetailsElement).open)}>
            <summary data-testid="app-teach-screens-show">{t('teach.screens')}</summary>
            {looking && screens.map((png, i) => png && <img key={i} class="teach-step-picture" src={PNG + png} alt={t('teach.screen', { n: i + 1 })} />)}
          </details>
        )}
        {writer.select}
        {writer.none && (
          <p class="ds-error" data-testid="app-teach-no-provider">
            {t('teach.provider.none')}
          </p>
        )}
        <p role="status" data-testid="app-teach-status" class="admin-status">
          {status}
        </p>
      </form>
    </Dialog>
  );
}
