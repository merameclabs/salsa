// Ask about this screen, on a person's own desktop: the toolbar's Ask opens
// a dialog that takes a question, typed or spoken, and shows the picture of the screen as it was
// when the dialog opened, which goes with it unless the person drops it. Nothing of the screen
// goes otherwise: the agent sees only what is sent. The first question starts the Ask
// (`live_session_ask`), each later one goes to it with a picture of its own (`run_message`). The
// Ask is a run of the person's on the target, so the agent panel beside the desktop shows it (the
// question, the agent's words, what it drew), and its Stop closes it; its marks are drawn on the
// desktop. The toolbar offers Ask only while the policy allows it (`live_session_ask_get`).

import { useEffect, useRef, useState } from 'preact/hooks';

import { api, fieldErrors, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { Dialog } from '../ds/dialog.tsx';
import { TextArea } from '../ds/field.tsx';
import { Select } from '../ds/select.tsx';
import { t } from '../messages/index.ts';
import { MicrophoneButton } from '../runs/microphone.tsx';
import { FIT, watched } from './screen.ts';

export function AskDialog({ open, session, element, onAsked, onClose, returnFocus }: {
  readonly open: boolean;
  /** The session's id. */
  readonly session: string;
  readonly element: { readonly current: HTMLElement | null };
  /** The question went: the run that answers it. */
  readonly onAsked: (run: string) => void;
  readonly onClose: () => void;
  readonly returnFocus: () => HTMLElement | null;
}) {
  const box = useRef<HTMLTextAreaElement>(null);
  const [question, setQuestion] = useState('');
  const [picture, setPicture] = useState<string | null>(null);
  const [send, setSend] = useState(true);
  // The Ask going on the session, which a question goes to; null: the question starts one.
  const [run, setRun] = useState<string | null>(null);
  const [speech, setSpeech] = useState(false);
  // The person's providers: with several, they choose which answers (the first by default).
  const [providers, setProviders] = useState<readonly string[]>([]);
  const [provider, setProvider] = useState('');
  const [error, setError] = useState<string | undefined>();
  const [status, setStatus] = useState('');
  const [busy, setBusy] = useState(false);
  // This opening's read of the Ask going: a question sent before it answers waits for it.
  const going = useRef<Promise<string | null>>(Promise.resolve(null));

  // As it opens: the screen now, the Ask going, and whether the person may speak. What the last
  // opening read is gone, and its answers still on their way are left.
  useEffect(() => {
    if (!open) return;
    setQuestion('');
    setPicture(null);
    setSend(true);
    setError(undefined);
    setStatus('');
    setBusy(false);
    setRun(null);
    setProviders([]);
    setProvider('');
    const read = api.liveSessionAskGet(session).then(
      (state) => state.run?.id ?? null,
      () => null,
    );
    going.current = read;
    const latest = () => going.current === read;
    void read.then((id) => latest() && setRun(id));
    const s = watched(element.current);
    if (s !== null) void s.look({ fit: FIT }).then((l) => latest() && setPicture(l?.png ?? null));
    api.providerList().then(
      (list) => {
        if (!latest()) return;
        setSpeech(list.speech === true);
        setProviders(list.items.map((p) => p.name));
        setProvider(list.items[0]?.name ?? '');
      },
      () => setSpeech(false),
    );
  }, [open]);

  const ask = () => {
    const text = question.trim();
    if (text === '') {
      setError(t('ask.required'));
      box.current?.focus();
      return;
    }
    setBusy(true);
    setStatus('');
    const shown = send ? picture : null;
    const asked = going.current.then((run) =>
      run === null ? api.liveSessionAsk(session, { question: text, picture: shown, provider: provider || null }).then((r) => r.id) : api.runMessage(run, { text, picture: shown }).then(() => run),
    );
    asked.then(
      (id) => {
        setBusy(false);
        onAsked(id);
      },
      (e: unknown) => {
        setBusy(false);
        const about = fieldErrors(e).find((f) => f.name === '/question' || f.name === '/text');
        if (about !== undefined) setError(about.detail);
        else setStatus(fieldErrors(e)[0]?.detail ?? messageOf(e));
      },
    );
  };

  return (
    <Dialog
      id="app-ask-dialog"
      open={open}
      title={t('ask.title')}
      message={<p>{t('ask.text')}</p>}
      onClose={onClose}
      initialFocus={box}
      returnFocus={returnFocus}
      buttons={
        <>
          <Button variant="primary" type="submit" form="app-ask-form" busy={busy} testId="app-ask-send">
            {t('ask.send')}
          </Button>
          <Button testId="app-ask-cancel" onClick={onClose}>
            {t('ask.cancel')}
          </Button>
        </>
      }
    >
      <form
        id="app-ask-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          ask();
        }}
      >
        <TextArea
          id="app-ask-question"
          label={t('ask.question')}
          rows={3}
          value={question}
          onInput={(v) => {
            setQuestion(v);
            setError(undefined);
          }}
          error={error}
          inputRef={box}
        />
        {run === null && providers.length > 1 && (
          <Select id="app-ask-provider" label={t('ask.provider')} value={provider} onChange={setProvider} choices={providers.map((p) => ({ value: p, label: p }))} />
        )}
        {speech && <MicrophoneButton field="app-ask-question" testId="app-ask-speak" onSaid={(why) => setStatus(why ?? '')} />}
        {picture !== null && (
          <>
            {send && <img class="ask-picture" src={`data:image/png;base64,${picture}`} alt={t('ask.picture')} data-testid="app-ask-picture" />}
            <label class="ask-send">
              <input type="checkbox" checked={send} data-testid="app-ask-picture-send" onChange={(e) => setSend((e.currentTarget as HTMLInputElement).checked)} />
              {t('ask.picture.send')}
            </label>
          </>
        )}
        <p role="status" data-testid="app-ask-status" class="admin-status">
          {status}
        </p>
      </form>
    </Dialog>
  );
}
