// The task's microphone in New task and home's task box, shown while
// the person may speak (`provider_list`'s `speech`): @salsa/client's `microphone`, loaded at the
// first press, records what they say and puts the words in the task, where they read, edit and
// send them. Its level is the design system's style of a button that listens (`data-state`).

import type { Microphone } from '@salsa/client';
import { useEffect, useRef } from 'preact/hooks';

import { Button } from '../ds/button.tsx';
import { mic } from '../ds/icons.ts';
import { t } from '../messages/index.ts';
import { speechWords, transcribe } from '../speech.ts';

export function MicrophoneButton({ field, onSaid, testId }: { readonly field: string; readonly onSaid: (why: string | null) => void; readonly testId: string }) {
  const button = useRef<HTMLButtonElement>(null);
  const made = useRef<Promise<Microphone> | null>(null);
  // A recording going when the form goes is ended, and sends nothing.
  useEffect(() => () => void made.current?.then((m) => m.end()), []);
  const press = () => {
    made.current ??= import('@salsa/client').then(({ microphone }) =>
      microphone(button.current!, { field: document.getElementById(field) as HTMLTextAreaElement, transcribe, words: speechWords(), say: onSaid }),
    );
    made.current.then(
      (m) => m.press(),
      () => {
        made.current = null;
        onSaid(t('error.network'));
      },
    );
  };
  return <Button iconOnly icon={mic} label={t('speech.speak')} buttonRef={button} onClick={press} testId={testId} />;
}
