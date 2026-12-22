// Teach a skill, a desktop target's: from the Session menu, the
// person does the task once while Salsa watches, then stops. The strip says how many steps it has
// seen, with Stop and Cancel; Stop opens the dialog of what they did (demonstration.ts's steps),
// where each typed value may be named as an input, and the provider chosen when there are several.
// Draft the skill sends the steps and their screens (`skill_draft`); the draft goes to the Skills
// page's New skill dialog, to read, edit and save as any skill.
//
// - **What is watched:** the desktop session's tap (internal to @salsa/client) is told each pointer
//   state and keysym the page sends; each new step's screen is what the canvas showed as it was
//   sent, read from the display worker (`rgb`) and made a PNG here. Nothing is sent to the server
//   until Draft the skill.
// - **The focus:** Stop and Cancel give the keyboard back to the desktop, or (Stop) to the dialog's
//   first field; a refused draft puts it on the first field that is wrong, or keeps it on Draft
//   with the reason in the status; Discard and Escape give it back to the desktop.
// - **Both kinds of keyboard:** an RDP desktop in physical mode sends scancodes, and the tap is
//   told the keysym each key means, so what the person types there is a step as on VNC.

import type { ProviderList } from '@salsa/api';
import type { RefObject } from 'preact';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { api, fieldErrors, isCode, messageOf, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Dialog } from '../ds/dialog.tsx';
import { Field } from '../ds/field.tsx';
import { Select } from '../ds/select.tsx';
import { t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { href } from '../routes.ts';
import { handDraft } from '../skills/handoff.ts';
import { sentence } from './agent-model.ts';
import { type DemoAct, type DemoStep, Recorder, draftSteps, inputFaults } from './demonstration.ts';
import { type Watched, screenOf, watched } from './screen.ts';

/** A step in the person's words. */
function stepText(act: DemoAct): string {
  switch (act.action) {
    case 'click':
      return t('teach.step.click', { x: act.x, y: act.y });
    case 'double_click':
      return t('teach.step.double_click', { x: act.x, y: act.y });
    case 'right_click':
      return t('teach.step.right_click', { x: act.x, y: act.y });
    case 'drag':
      return t('teach.step.drag', { x: act.x, y: act.y, to_x: act.to_x, to_y: act.to_y });
    case 'type':
      return t('teach.step.type', { text: act.text });
    case 'key':
      return t('teach.step.key', { keys: act.keys });
  }
}

/** What was demonstrated: the steps, and the screen once the person was done. */
export interface Demonstrated {
  readonly target: string;
  readonly steps: readonly DemoStep[];
  readonly end: string | null;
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
  const recorder = useRef<Recorder | null>(null);
  const screens = useRef<Promise<void>[]>([]);
  const session = useRef<Watched | null>(null);

  // Before the strip is painted: once it says it watches, every act is seen.
  useLayoutEffect(() => {
    const s = watched(element.current);
    if (s === null) {
      onCancel();
      return undefined;
    }
    const r = new Recorder();
    recorder.current = r;
    session.current = s;
    screens.current = [];
    s.tap = (input) => {
      const step = r.take(input);
      if (step !== null) {
        screens.current.push(
          screenOf(s).then((png) => {
            step.screen = png;
          }),
        );
      }
      setCount(r.steps.length);
      setFull(r.full);
    };
    return () => {
      s.tap = null;
    };
  }, []);

  const stop = () => {
    const s = session.current;
    const r = recorder.current;
    if (s === null || r === null) return;
    s.tap = null;
    setBusy(true);
    const end = screenOf(s);
    Promise.all([end, ...screens.current]).then(([png]) => onStopped({ target, steps: [...r.steps], end: png ?? null }));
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
export function TeachDialog({ shown, onClose, onSignedOut, returnFocus }: {
  readonly shown: Demonstrated | null;
  readonly onClose: () => void;
  readonly onSignedOut: () => void;
  /** Where the keyboard goes when the dialog closes: the desktop (Stop's button, its opener, is
   * gone by then). */
  readonly returnFocus: () => HTMLElement | null;
}) {
  const first = useRef<HTMLButtonElement>(null);
  const [inputs, setInputs] = useState<ReadonlyMap<number, string>>(new Map());
  const [providers, setProviders] = useState<ProviderList['items'] | null>(null);
  const [provider, setProvider] = useState('');
  const [errors, setErrors] = useState<Readonly<Record<string, string>>>({});
  const [status, setStatus] = useState('');
  const [busy, setBusy] = useState(false);
  const asked = useRef(0);
  const providersAsked = useRef(0);

  /** Reads the person's providers: one alone is the one used. */
  const readProviders = () => {
    const seq = ++providersAsked.current;
    api.providerList().then(
      (list) => {
        if (seq !== providersAsked.current) return;
        setProviders(list.items);
        setProvider((was) => (list.items.length === 1 ? list.items[0]!.name : list.items.some((p) => p.name === was) ? was : ''));
      },
      (e: unknown) => {
        if (signedOut(e)) onSignedOut();
        else setStatus(messageOf(e));
      },
    );
  };
  useEffect(() => {
    if (shown === null) return;
    setInputs(new Map());
    setErrors({});
    setStatus('');
    setBusy(false);
    setProviders(null);
    setProvider('');
    readProviders();
  }, [shown]);

  // Back in a tab the person left (to set up a provider, say): the providers as they are now.
  useEffect(() => {
    if (shown === null) return;
    const seen = () => document.visibilityState === 'visible' && readProviders();
    document.addEventListener('visibilitychange', seen);
    return () => document.removeEventListener('visibilitychange', seen);
  }, [shown]);

  const steps = shown?.steps ?? [];
  const typed = steps.filter((s) => s.act.action === 'type');
  const noProvider = providers !== null && providers.length === 0;

  /** Says what is wrong, with the focus on the first field that is. */
  const refuse = (found: Record<string, string>) => {
    setErrors(found);
    const order = [...typed.map((s) => `app-teach-input-${s.id}`), 'app-teach-provider'];
    const at = order.find((id) => found[id] !== undefined);
    if (at !== undefined) document.getElementById(at)?.focus();
  };

  const draft = () => {
    if (shown === null || busy) return;
    const found: Record<string, string> = {};
    const faults = inputFaults(steps, inputs);
    for (const id of faults.bad) found[`app-teach-input-${id}`] = t('teach.input.invalid');
    for (const id of faults.twice) found[`app-teach-input-${id}`] = t('teach.input.twice', { name: (inputs.get(id) ?? '').trim() });
    if (providers !== null && providers.length > 1 && provider === '') found['app-teach-provider'] = t('teach.provider.required');
    if (Object.keys(found).length > 0) {
      refuse(found);
      return;
    }
    setErrors({});
    setBusy(true);
    setStatus(t('teach.drafting'));
    const seq = ++asked.current;
    const body = {
      target: shown.target,
      ...(provider === '' ? {} : { provider }),
      steps: draftSteps(steps, inputs, shown.end),
      ...(shown.end === null ? {} : { end: shown.end }),
    };
    api.skillDraft(body).then(
      (answer) => {
        if (seq !== asked.current) return;
        setBusy(false);
        if (answer.draft === null) {
          setStatus(t('teach.trouble', { why: sentence(answer.trouble ?? '') }));
          return;
        }
        handDraft(answer.draft);
        onClose();
        go(href({ view: 'skills' }));
      },
      (e: unknown) => {
        if (seq !== asked.current) return;
        setBusy(false);
        if (signedOut(e)) {
          onSignedOut();
          return;
        }
        if (isCode(e, 413)) {
          setStatus(t('teach.large'));
          return;
        }
        const at: Record<string, string> = {};
        const words: string[] = [];
        for (const f of fieldErrors(e)) {
          const input = /^\/steps\/(\d+)\/input$/.exec(f.name);
          const step = input === null ? undefined : steps[Number(input[1])];
          const place = /^\/steps\/(\d+)\//.exec(f.name);
          if (step !== undefined) at[`app-teach-input-${step.id}`] ??= sentence(f.detail);
          else if (f.name === '/provider') {
            // The provider went meanwhile, or another came: the list is read again, and the reason
            // is said under it, or in the status when there is no choice to make.
            readProviders();
            if (providers !== null && providers.length > 1) at['app-teach-provider'] ??= sentence(f.detail);
            else words.push(t('teach.provider.gone', { why: sentence(f.detail) }));
          } else if (f.name === '/target') words.push(t('teach.target.gone', { target: shown.target }));
          else if (/^\/steps\/\d+\/screen$|^\/end$/.test(f.name)) words.push(t('teach.screen.large'));
          else words.push(place === null ? sentence(f.detail) : t('teach.step.wrong', { n: Number(place[1]) + 1, why: sentence(f.detail) }));
        }
        setStatus(words.length > 0 ? words.join(' ') : Object.keys(at).length > 0 ? '' : messageOf(e));
        refuse(at);
      },
    );
  };

  const close = () => {
    asked.current++;
    onClose();
  };

  return (
    <Dialog
      id="app-teach-dialog"
      open={shown !== null}
      title={t('teach.title')}
      message={<p>{steps.length === 0 ? t('teach.none') : t('teach.text')}</p>}
      onClose={close}
      initialFocus={first}
      returnFocus={returnFocus}
      buttons={
        <>
          {steps.length > 0 && !noProvider && (
            <Button variant="primary" type="submit" form="app-teach-form" busy={busy} testId="app-teach-draft" buttonRef={first}>
              {t('teach.draft')}
            </Button>
          )}
          <Button testId="app-teach-discard" onClick={close} {...(steps.length > 0 && !noProvider ? {} : { buttonRef: first })}>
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
          draft();
        }}
      >
        {steps.length > 0 && (
          <ol aria-label={t('teach.steps')} data-testid="app-teach-steps">
            {steps.map((step, i) => {
              const id = `app-teach-input-${step.id}`;
              return (
                <li key={step.id} class="teach-step" data-testid="app-teach-step">
                  <span data-testid="app-teach-step-text">{stepText(step.act)}</span>
                  {step.act.action === 'type' && (
                    <Field
                      id={id}
                      testId="app-teach-input"
                      label={t('teach.input', { n: i + 1 })}
                      description={t('teach.input.help')}
                      value={inputs.get(step.id) ?? ''}
                      onInput={(value) => {
                        setInputs((was) => new Map(was).set(step.id, value));
                        setErrors((was) => {
                          if (was[id] === undefined) return was;
                          const { [id]: _, ...rest } = was;
                          return rest;
                        });
                      }}
                      error={errors[id]}
                      errorAlert
                    />
                  )}
                </li>
              );
            })}
          </ol>
        )}
        {providers !== null && providers.length > 1 && (
          <Select
            id="app-teach-provider"
            label={t('teach.provider')}
            description={t('teach.provider.help')}
            value={provider}
            onChange={(value) => {
              setProvider(value);
              setErrors(({ 'app-teach-provider': _, ...rest }) => rest);
            }}
            error={errors['app-teach-provider']}
            choices={[{ value: '', label: t('teach.provider.choose') }, ...providers.map((p) => ({ value: p.name, label: `${p.name} (${p.model})` }))]}
          />
        )}
        {noProvider && (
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
