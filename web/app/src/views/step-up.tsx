// The step-up's dialog: mounted once in the shell, it answers step-up.ts's ask.
// Use your passkey runs the step-up (the browser's passkey prompt needs the click); Cancel or
// Escape gives up, and the change fails with the server's words. A person with no passkey is
// sent to Preferences to add one (the focus on that link); a browser that can't use one is told so.
// Its words say what the passkey is for (step-up for recordings and live monitoring): a change,
// playing someone else's recording, watching their session, or seeing the live sessions' screens.

import { useEffect, useRef, useState } from 'preact/hooks';

import { Button } from '../ds/button.tsx';
import { Dialog } from '../ds/dialog.tsx';
import { t } from '../messages/index.ts';
import { href } from '../routes.ts';
import { stepUpWithPasskey } from '../sign-in.ts';
import { type StepUpFor, onStepUp } from '../step-up.ts';
import { passkeysSupported } from '../webauthn.ts';

type State = 'ask' | 'busy' | 'failed' | 'none';

export function StepUpDialog() {
  const [open, setOpen] = useState(false);
  const [state, setState] = useState<State>('ask');
  const [what, setWhat] = useState<StepUpFor>('change');
  const answer = useRef<((stepped: boolean) => void) | null>(null);
  const use = useRef<HTMLButtonElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const add = useRef<HTMLAnchorElement>(null);
  useEffect(
    () =>
      onStepUp(
        (what) =>
          new Promise<boolean>((resolve) => {
            answer.current = resolve;
            setWhat(what);
            setState('ask');
            setOpen(true);
          }),
      ),
    [],
  );
  // Use your passkey goes when the person has none: the focus goes to Add a passkey, not the page.
  useEffect(() => {
    if (open && state === 'none') add.current?.focus();
  }, [open, state]);
  const done = (stepped: boolean) => {
    setOpen(false);
    const resolve = answer.current;
    answer.current = null;
    resolve?.(stepped);
  };
  const confirm = () => {
    setState('busy');
    stepUpWithPasskey().then(
      (stepped) => (stepped ? done(true) : setState('none')),
      () => setState('failed'),
    );
  };
  const supported = passkeysSupported();
  // A change's words say so; anything a person sees shares the words for having no passkey.
  const seeing = what === 'change' ? '' : '.seeing';
  const words =
    state === 'none'
      ? t(`step-up.none${seeing}`)
      : !supported
        ? t(`step-up.unsupported${seeing}`)
        : state === 'failed'
          ? t('step-up.failed')
          : t(what === 'change' ? 'step-up.message' : `step-up.message.${what}`);
  return (
    <Dialog
      id="app-step-up"
      open={open}
      title={t('step-up.title')}
      message={<p data-testid="app-step-up-message">{words}</p>}
      onClose={() => done(false)}
      initialFocus={supported && state !== 'none' ? use : cancel}
      buttons={
        <>
          {state === 'none' ? (
            <a ref={add} class="ds-button primary" href={href({ view: 'preferences' })} data-testid="app-step-up-add" onClick={() => done(false)}>
              {t('step-up.add')}
            </a>
          ) : (
            supported && (
              <Button variant="primary" buttonRef={use} busy={state === 'busy'} testId="app-step-up-use" onClick={confirm}>
                {t('step-up.use')}
              </Button>
            )
          )}
          <Button buttonRef={cancel} testId="app-step-up-cancel" onClick={() => done(false)}>
            {t('step-up.cancel')}
          </Button>
        </>
      }
    />
  );
}
