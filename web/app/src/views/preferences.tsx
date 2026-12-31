// The preferences view: the person's escape chord, keyboard layout, Cmd as
// Ctrl, whether Ctrl+K opens the command palette, whether
// a click or a key on an agent's desktop the person watches takes it over, the
// defaults for sound and screen-reader mode, and whether home shows their recent targets
// and which of their runs' news notifies them, kept by the server. It reads them when it
// opens, and saves with that read's tag (`If-Match`): a stale save is refused, and Reload shows the
// other change, the focus then at the chord's field (views/focus-reloaded.ts). A save's answer updates
// the shell's context, so that open sessions follow the chord and Cmd as Ctrl at once. The theme
// stays in the user's menu, in the browser. The form is in four short groups, each under its
// heading: the keyboard, sessions, home and runs. Below the form, everyone has this browser's
// notifications (views/notifications.tsx), then the chat apps a person may link (views/chats.tsx),
// and a person who signed in their passkeys (views/passkeys.tsx).
//
// The chord's Change waits for the next key press: a chord by the grammar (workspace/chord.ts, the
// schema's pattern) becomes the value; Escape alone cancels; anything else says how a chord is made
// and keeps waiting. Its key events are prevented while it waits.

import { type Preferences, PreferencesSchema, type UserPreferences } from '@salsa/api';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { api, fieldErrors, isCode, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Field } from '../ds/field.tsx';
import { Form, type FormError } from '../ds/form.tsx';
import { CheckboxGroup } from '../ds/checkbox-group.tsx';
import { RadioGroup } from '../ds/radio-group.tsx';
import { Select } from '../ds/select.tsx';
import { t } from '../messages/index.ts';
import { DEFAULTS, Prefs } from '../preferences.ts';
import { chordLabel, chordOf, isChord } from '../workspace/chord.ts';
import { useFocusReloaded } from './focus-reloaded.ts';
import { MAC } from './nav.tsx';
import { NotificationsSection } from './notifications.tsx';
import { CHATS, ChatSection } from './chats.tsx';
import { PasskeysSection } from './passkeys.tsx';
import { ErrorState, Loading } from './states.tsx';
import { User } from './user.ts';

type Loaded =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly tag: string };

/** Each member's field id, by its JSON Pointer. */
const FIELDS: Readonly<Record<string, string>> = {
  '/escape_chord': 'app-prefs-chord',
  '/keyboard_layout': 'app-prefs-layout',
  '/cmd_as_ctrl': 'app-prefs-cmd-ctrl',
  '/muted': 'app-prefs-sound',
  '/screen_reader': 'app-prefs-screen-reader',
  '/recent_targets': 'app-prefs-recent',
  '/notify': 'app-prefs-notify',
  '/palette_key': 'app-prefs-palette-key',
  '/input_takes_over': 'app-prefs-hand',
};

/** The keys that are only modifiers: a chord is still being held. */
const MODIFIERS = new Set(['Control', 'Alt', 'Shift', 'Meta', 'AltGraph', 'OS']);

export function PreferencesView() {
  const { user } = useContext(User);
  const { loaded: apply } = useContext(Prefs);
  const [loaded, setLoaded] = useState<Loaded>({ state: 'loading' });
  const [values, setValues] = useState<Preferences>(DEFAULTS);
  const [attempt, setAttempt] = useState(0);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [stale, setStale] = useState(false);
  const [errors, setErrors] = useState<{ readonly list: readonly FormError[]; readonly at: ReadonlyMap<string, string>; readonly seq: number }>({
    list: [],
    at: new Map(),
    seq: 0,
  });
  const [waiting, setWaiting] = useState(false);
  const [chordError, setChordError] = useState(false);
  const change = useRef<HTMLButtonElement>(null);

  const took = (answer: UserPreferences) => {
    setValues(answer.preferences);
    setLoaded({ state: 'ready', tag: answer.etag });
    apply(answer);
  };

  useEffect(() => {
    let live = true;
    setLoaded({ state: 'loading' });
    api.preferencesGet().then(
      (answer) => {
        if (!live) return;
        setStale(false);
        setErrors((old) => ({ list: [], at: new Map(), seq: old.seq }));
        took(answer);
      },
      (e: unknown) => {
        if (!live) return;
        setLoaded({ state: 'error', message: messageOf(e) });
      },
    );
    return () => {
      live = false;
    };
  }, [attempt]);

  // The chord's capture: the next key press, its events prevented. In a layout effect, right after
  // Change's render: a plain effect waits for a frame, and a key pressed at once would be missed.
  useLayoutEffect(() => {
    if (!waiting) return undefined;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (MODIFIERS.has(e.key)) return;
      if (e.key === 'Escape' && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
        setWaiting(false);
        setChordError(false);
        change.current?.focus();
        return;
      }
      const chord = chordOf(e);
      if (chord === null) {
        setChordError(true);
        return;
      }
      setValues((v) => ({ ...v, escape_chord: chord }));
      setWaiting(false);
      setChordError(false);
      change.current?.focus();
    };
    const swallow = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
    };
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('keyup', swallow, true);
    document.addEventListener('keypress', swallow, true);
    return () => {
      document.removeEventListener('keydown', onKey, true);
      document.removeEventListener('keyup', swallow, true);
      document.removeEventListener('keypress', swallow, true);
    };
  }, [waiting]);
  const reloading = useFocusReloaded(loaded, loaded.state, () => document.getElementById('app-prefs-chord'));

  if (loaded.state === 'loading') return <Loading />;
  if (loaded.state === 'error') return <ErrorState message={loaded.message} onRetry={() => setAttempt((n) => n + 1)} />;

  const set = (change: Partial<Preferences>) => {
    setSaved(false);
    setValues((v) => ({ ...v, ...change }));
  };
  const fail = (list: FormError[], at: ReadonlyMap<string, string>) => setErrors((old) => ({ list, at, seq: old.seq + 1 }));

  const save = () => {
    setSaved(false);
    if (!isChord(values.escape_chord)) {
      const text = t('prefs.chord.error');
      fail([{ field: FIELDS['/escape_chord'] ?? null, text }], new Map([['app-prefs-chord', text]]));
      return;
    }
    setSaving(true);
    api.preferencesPut(values, { ifMatch: loaded.tag }).then(
      (answer) => {
        setSaving(false);
        setStale(false);
        setErrors((old) => ({ list: [], at: new Map(), seq: old.seq }));
        took(answer);
        setSaved(true);
      },
      (e: unknown) => {
        setSaving(false);
        if (isCode(e, 412)) {
          setStale(true);
          return;
        }
        const at = new Map<string, string>();
        const list: FormError[] = [];
        for (const error of fieldErrors(e)) {
          const field = error.in === 'body' ? (FIELDS[error.name] ?? null) : null;
          if (field !== null && !at.has(field)) at.set(field, error.detail);
          list.push({ field, text: error.detail });
        }
        if (list.length === 0) list.push({ field: null, text: messageOf(e) });
        fail(list, at);
      },
    );
  };

  const layouts = PreferencesSchema.properties.keyboard_layout.enum.map((value) => ({ value, label: t(`prefs.layout.${value}`) }));
  const cmdCtrl = PreferencesSchema.properties.cmd_as_ctrl.enum.map((value) => ({ value, label: t(`prefs.cmd-ctrl.${value}`) }));
  const kinds = PreferencesSchema.properties.notify.items.enum.map((value) => ({ value, label: t(`prefs.notify.${value}`) }));

  return (
    <>
      {stale && (
        <div role="alert" class="state-error" data-testid="app-prefs-stale">
          <p>{t('prefs.stale')}</p>
          <Button
            testId="app-prefs-reload"
            onClick={() => {
              reloading();
              setAttempt((n) => n + 1);
            }}
          >
            {t('prefs.reload')}
          </Button>
        </div>
      )}
      <Form
        id="app-prefs"
        errors={errors.list}
        errorsSeq={errors.seq}
        onSubmit={save}
        submit={t('prefs.save')}
        busy={saving}
        testId="app-prefs-form"
        submitTestId="app-prefs-save"
        summaryTestId="app-prefs-errors"
      >
        <h2 class="prefs-group">{t('prefs.group.keyboard')}</h2>
        <Field
          id="app-prefs-chord"
          label={t('prefs.chord')}
          value={chordLabel(values.escape_chord)}
          readOnly
          description={waiting ? t('prefs.chord.waiting') : t('prefs.chord.description')}
          error={chordError ? t('prefs.chord.error') : errors.at.get('app-prefs-chord')}
          // A capture that isn't a chord is said once, as the field's error, announced as it appears.
          errorTestId={chordError ? 'app-prefs-chord-error' : undefined}
          errorAlert={chordError}
        />
        <div class="prefs-chord-buttons">
          <Button
            testId="app-prefs-chord-change"
            buttonRef={change}
            onClick={() => {
              setSaved(false);
              setChordError(false);
              setWaiting(true);
            }}
          >
            {t('prefs.chord.change')}
          </Button>
          <Button testId="app-prefs-chord-reset" onClick={() => set({ escape_chord: DEFAULTS.escape_chord })}>
            {t('prefs.chord.reset')}
          </Button>
        </div>
        <Select
          id="app-prefs-layout"
          label={t('prefs.layout')}
          value={values.keyboard_layout}
          choices={layouts}
          onChange={(value) => set({ keyboard_layout: value as Preferences['keyboard_layout'] })}
          description={t('prefs.layout.description')}
          error={errors.at.get('app-prefs-layout')}
        />
        <RadioGroup
          id="app-prefs-cmd-ctrl"
          name="app-prefs-cmd-ctrl"
          legend={t('prefs.cmd-ctrl')}
          description={t('prefs.cmd-ctrl.description')}
          value={values.cmd_as_ctrl}
          choices={cmdCtrl}
          onChange={(value) => set({ cmd_as_ctrl: value as Preferences['cmd_as_ctrl'] })}
          error={errors.at.get('app-prefs-cmd-ctrl')}
          choiceTestId="app-prefs-cmd-ctrl"
        />
        <RadioGroup
          id="app-prefs-palette-key"
          name="app-prefs-palette-key"
          legend={t(MAC ? 'prefs.palette-key.mac' : 'prefs.palette-key')}
          value={values.palette_key ? 'on' : 'off'}
          choices={[
            { value: 'on', label: t('prefs.palette-key.on') },
            { value: 'off', label: t('prefs.palette-key.off') },
          ]}
          onChange={(value) => set({ palette_key: value === 'on' })}
          error={errors.at.get('app-prefs-palette-key')}
          choiceTestId="app-prefs-palette-key"
        />
        <h2 class="prefs-group">{t('prefs.group.sessions')}</h2>
        <RadioGroup
          id="app-prefs-hand"
          name="app-prefs-hand"
          legend={t('prefs.hand')}
          value={values.input_takes_over ? 'on' : 'off'}
          choices={[
            { value: 'on', label: t('prefs.hand.on') },
            { value: 'off', label: t('prefs.hand.off') },
          ]}
          onChange={(value) => set({ input_takes_over: value === 'on' })}
          error={errors.at.get('app-prefs-hand')}
          choiceTestId="app-prefs-hand"
        />
        <RadioGroup
          id="app-prefs-sound"
          name="app-prefs-sound"
          legend={t('prefs.sound')}
          value={values.muted ? 'muted' : 'on'}
          choices={[
            { value: 'on', label: t('prefs.sound.on') },
            { value: 'muted', label: t('prefs.sound.muted') },
          ]}
          onChange={(value) => set({ muted: value === 'muted' })}
          error={errors.at.get('app-prefs-sound')}
          choiceTestId="app-prefs-sound"
        />
        <RadioGroup
          id="app-prefs-screen-reader"
          name="app-prefs-screen-reader"
          legend={t('prefs.screen-reader')}
          value={values.screen_reader ? 'on' : 'off'}
          choices={[
            { value: 'off', label: t('prefs.screen-reader.off') },
            { value: 'on', label: t('prefs.screen-reader.on') },
          ]}
          onChange={(value) => set({ screen_reader: value === 'on' })}
          error={errors.at.get('app-prefs-screen-reader')}
          choiceTestId="app-prefs-screen-reader"
        />
        <h2 class="prefs-group">{t('prefs.group.home')}</h2>
        <RadioGroup
          id="app-prefs-recent"
          name="app-prefs-recent"
          legend={t('prefs.recent')}
          value={values.recent_targets ? 'on' : 'off'}
          choices={[
            { value: 'on', label: t('prefs.recent.on') },
            { value: 'off', label: t('prefs.recent.off') },
          ]}
          onChange={(value) => set({ recent_targets: value === 'on' })}
          error={errors.at.get('app-prefs-recent')}
          choiceTestId="app-prefs-recent"
        />
        <h2 class="prefs-group">{t('prefs.group.runs')}</h2>
        <CheckboxGroup
          id="app-prefs-notify"
          legend={t('prefs.notify')}
          description={t('prefs.notify.description')}
          values={values.notify}
          choices={kinds}
          onChange={(notify) => set({ notify: notify as Preferences['notify'] })}
          error={errors.at.get('app-prefs-notify')}
          testId="app-prefs-notify-kinds"
          choiceTestId="app-prefs-notify-kind"
        />
      </Form>
      <p role="status" data-testid="app-prefs-status" class="view-text">
        {saved ? t('prefs.saved') : ''}
      </p>
      <NotificationsSection />
      {CHATS.map((chat) => (
        <ChatSection key={chat} chat={chat} />
      ))}
      {user.state === 'ready' && user.me.kind === 'user' && <PasskeysSection />}
    </>
  );
}
