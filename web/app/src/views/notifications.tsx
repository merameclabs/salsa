// Preferences' notifications: whether this browser shows the person's runs' news
// with the app's tab closed, and the button that turns it on or off (notify.ts). Which kinds of
// news notify is the form's `notify`, above it, the same in every browser.

import { useContext, useEffect, useState } from 'preact/hooks';

import { messageOf, signedOut } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { t } from '../messages/index.ts';
import { type Standing, standing, turnOff, turnOn } from '../notify.ts';
import { User } from './user.ts';

export function NotificationsSection() {
  const { signedOut: onSignedOut } = useContext(User);
  const [now, setNow] = useState<Standing | null>(null);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    standing().then(
      (s) => live && setNow(s),
      () => live && setNow('off'),
    );
    return () => {
      live = false;
    };
  }, []);

  const toggle = () => {
    const on = now !== 'on';
    setBusy(true);
    setStatus('');
    setError(null);
    (on ? turnOn() : turnOff()).then(
      (after) => {
        setBusy(false);
        setNow(after);
        if (after === 'on') setStatus(t('notify.turned-on'));
        else if (after === 'off' && !on) setStatus(t('notify.turned-off'));
      },
      (e: unknown) => {
        setBusy(false);
        if (signedOut(e)) {
          onSignedOut();
          return;
        }
        // The browser's own refusal (no push service, say) isn't the API's.
        setError(e instanceof DOMException ? t('notify.failed') : messageOf(e));
        standing().then(setNow, () => setNow('off'));
      },
    );
  };

  return (
    <section class="prefs-passkeys" data-testid="app-prefs-notify" aria-labelledby="app-prefs-notify-title">
      <h2 id="app-prefs-notify-title">{t('notify.title')}</h2>
      {now !== null && (
        <p class="view-text" data-testid="app-notify-standing">
          {t(`notify.standing.${now}`)}
        </p>
      )}
      {(now === 'on' || now === 'off') && (
        <p>
          <Button testId="app-notify-toggle" busy={busy} onClick={toggle}>
            {now === 'on' ? t('notify.off') : t('notify.on')}
          </Button>
        </p>
      )}
      <p role="status" data-testid="app-notify-status" class="admin-status">
        {status}
      </p>
      {error !== null && (
        <p role="alert" class="state-error" data-testid="app-notify-error">
          {error}
        </p>
      )}
    </section>
  );
}
