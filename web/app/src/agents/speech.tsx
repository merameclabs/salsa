// Speech to text under LLM providers: the provider that transcribes
// what people say aloud, a task or a message, and its model; or Off, as it is until an admin
// chooses (`admin_speech_get`, then `admin_speech_put` by the tag read). Only the providers that
// can are offered: OpenAI's (a transcription model, `gpt-4o-transcribe` unless one is named) and
// Google's (the provider's own model unless one is named). With one chosen, the people who may use
// it see a microphone beside the task and the message boxes. A save says so in the status; one
// refused says why, and reads the choice again.

import type { AdminProvider, AdminSpeech } from '@salsa/api';
import { useContext, useEffect, useState } from 'preact/hooks';

import { api, fieldErrors, isCode, messageOf, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Field } from '../ds/field.tsx';
import { Select } from '../ds/select.tsx';
import { t } from '../messages/index.ts';
import { User } from '../views/user.ts';

/** The kinds of provider that transcribe (`salsa_control::speech::KINDS`). */
const HEARS: ReadonlySet<string> = new Set(['openai', 'gemini']);

/** The model a provider transcribes with when none is named (`speech::default_model`). */
export function defaultModel(p: AdminProvider): string {
  return p.settings.kind === 'openai' ? 'gpt-4o-transcribe' : p.settings.model;
}

export function SpeechSetting({ providers }: { readonly providers: readonly AdminProvider[] }) {
  const { signedOut: onSignedOut } = useContext(User);
  const [now, setNow] = useState<AdminSpeech | null>(null);
  const [provider, setProvider] = useState('');
  const [model, setModel] = useState('');
  const [error, setError] = useState<{ readonly provider?: string | undefined; readonly model?: string | undefined }>({});
  const [status, setStatus] = useState('');
  const [busy, setBusy] = useState(false);
  const failed = (e: unknown) => {
    if (signedOut(e)) onSignedOut();
    else setStatus(messageOf(e));
  };
  const show = (read: AdminSpeech) => {
    setNow(read);
    setProvider(read.provider ?? '');
    setModel(read.model ?? '');
  };
  // Read again as the providers change: removing the one that transcribes turns speech off.
  const names = providers.map((p) => p.name).join(' ');
  useEffect(() => {
    let live = true;
    api.adminSpeechGet().then((read) => live && show(read), (e: unknown) => live && failed(e));
    return () => {
      live = false;
    };
  }, [names]);

  const able = providers.filter((p) => HEARS.has(p.settings.kind));
  const chosen = able.find((p) => p.name === provider);
  const save = () => {
    if (now === null) return;
    setBusy(true);
    setError({});
    const choice = chosen === undefined ? { provider: null } : { provider: chosen.name, model: model.trim() === '' || model.trim() === defaultModel(chosen) ? null : model.trim() };
    api.adminSpeechPut(choice, { ifMatch: now.etag }).then(
      (written) => {
        setBusy(false);
        show(written);
        setStatus(written.provider === null ? t('speech.admin.off') : t('speech.admin.on', { name: written.provider, model: written.model ?? '' }));
      },
      (e: unknown) => {
        setBusy(false);
        const at = (name: string) => fieldErrors(e).find((f) => f.name === name)?.detail;
        if (at('/provider') !== undefined || at('/model') !== undefined) {
          setError({ provider: at('/provider'), model: at('/model') });
          return;
        }
        failed(e);
        // Changed meanwhile (another tab): shown as it is now.
        if (isCode(e, 412)) {
          setStatus(t('speech.admin.stale'));
          api.adminSpeechGet().then(show, failed);
        }
      },
    );
  };

  return (
    <section class="agents-settings" data-testid="app-speech" aria-labelledby="app-speech-heading">
      <h2 id="app-speech-heading">{t('speech.admin.title')}</h2>
      <p class="view-text">{t('speech.admin.text')}</p>
      <form
        class="agent-form"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        <Select
          id="app-speech-provider"
          label={t('speech.admin.provider')}
          value={provider}
          onChange={(name) => {
            setProvider(name);
            const p = able.find((x) => x.name === name);
            setModel(p === undefined ? '' : defaultModel(p));
          }}
          error={error.provider}
          // Until the choice as it is now is read, nothing is chosen over it.
          disabled={now === null}
          description={able.length === 0 ? t('speech.admin.none') : undefined}
          choices={[{ value: '', label: t('speech.admin.choice.off') }, ...able.map((p) => ({ value: p.name, label: t('agent.provider.choice', { name: p.name, model: p.settings.model }) }))]}
        />
        {chosen !== undefined && <Field id="app-speech-model" label={t('speech.admin.model')} value={model} onInput={setModel} error={error.model} />}
        <div>
          <Button type="submit" busy={busy || now === null} testId="app-speech-save">
            {t('speech.admin.save')}
          </Button>
        </div>
      </form>
      <p role="status" class="admin-status" data-testid="app-speech-status">
        {status}
      </p>
    </section>
  );
}
