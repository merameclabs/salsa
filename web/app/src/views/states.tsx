// The views' states: loading (a skeleton), and the four that end a
// view, each a short page of an icon, a sentence and the way on: not found and forbidden (home), an
// error (Retry), and offline (Retry, and again by itself when the browser is back online). And the
// two roots: a view's page, and the welcome card of the pages someone sees before they are signed
// in (sign-in, first run, an invitation): Salsa's mark and name over the page's heading.

import type { ComponentChildren } from 'preact';
import { useEffect, useState } from 'preact/hooks';

import { Button } from '../ds/button.tsx';
import { Icon } from '../ds/icon.tsx';
import { lock, searchX, triangleAlert, wifiOff } from '../ds/icons.ts';
import type { Path } from '../ds/icons.ts';
import { Mark } from '../ds/mark.tsx';
import { Skeleton } from '../ds/skeleton.tsx';
import { t } from '../messages/index.ts';
import { BASE } from '../routes.ts';

/** A view's loading: the grey shapes of what is to come, one status named "Loading…". */
export function Loading() {
  return (
    <div class="state-loading">
      <Skeleton label={t('state.loading')} testId="app-loading" />
    </div>
  );
}

/** A state's body: its icon, its sentence, and the way on. */
function State({ testId, icon, alert = false, text, children }: {
  readonly testId: string;
  readonly icon: Path;
  readonly alert?: boolean;
  readonly text: string;
  readonly children: ComponentChildren;
}) {
  return (
    <div data-testid={testId} role={alert ? 'alert' : undefined} class="state">
      <Icon icon={icon} />
      <p class="state-text">{text}</p>
      {children}
    </div>
  );
}

/** Whether the browser says it is online, kept as it changes. */
function useOnline(): boolean {
  const [online, setOnline] = useState(() => navigator.onLine);
  useEffect(() => {
    const changed = () => setOnline(navigator.onLine);
    window.addEventListener('online', changed);
    window.addEventListener('offline', changed);
    return () => {
      window.removeEventListener('online', changed);
      window.removeEventListener('offline', changed);
    };
  }, []);
  return online;
}

/** A load that failed: its reason and Retry. While the browser is offline, the offline state in its
 * place, which retries by itself once the browser is back online. */
export function ErrorState({ message, onRetry }: { readonly message: string; readonly onRetry: () => void }) {
  const online = useOnline();
  const [wasOffline, setWasOffline] = useState(!online);
  useEffect(() => {
    if (!online) setWasOffline(true);
    else if (wasOffline) {
      setWasOffline(false);
      onRetry();
    }
  }, [online]);
  if (!online) {
    return (
      <State testId="app-offline" icon={wifiOff} alert text={t('state.offline')}>
        <Button testId="app-offline-retry" onClick={onRetry}>
          {t('state.retry')}
        </Button>
      </State>
    );
  }
  return (
    <State testId="app-error" icon={triangleAlert} alert text={message}>
      <Button testId="app-error-retry" onClick={onRetry}>
        {t('state.retry')}
      </Button>
    </State>
  );
}

/** What a page shows while its list isn't read: that it loads, or why it failed, with Retry. */
export function Unread({ read, onRetry }: { readonly read: { readonly state: string; readonly message?: string }; readonly onRetry: () => void }) {
  if (read.state === 'loading') return <Loading />;
  return read.state === 'error' ? <ErrorState message={read.message ?? ''} onRetry={onRetry} /> : null;
}

/** What a person sees only after their passkey, when they were asked for it and didn't give it
 * (step-up.ts): why, and the way on, which asks again. */
export function Locked({ testId, text, children }: { readonly testId: string; readonly text: string; readonly children: ComponentChildren }) {
  return (
    <State testId={testId} icon={lock} alert text={text}>
      {children}
    </State>
  );
}

/** The shown error's (or offline's) Retry, if one is shown. */
export function retryButton(): HTMLElement | null {
  return document.querySelector<HTMLElement>('[data-testid="app-error-retry"], [data-testid="app-offline-retry"]');
}

/** The way home, from a state that has no other. */
function Home({ testId }: { readonly testId: string }) {
  return (
    <a href={BASE} class="ds-button" data-testid={testId}>
      {t('state.home')}
    </a>
  );
}

export function NotFound({ text }: { readonly text: string }) {
  return (
    <State testId="app-not-found" icon={searchX} text={text}>
      <Home testId="app-not-found-home" />
    </State>
  );
}

/** A view this person may not see: why, and the way home. */
export function Forbidden({ text }: { readonly text: string }) {
  return (
    <State testId="app-forbidden" icon={lock} text={text}>
      <Home testId="app-forbidden-home" />
    </State>
  );
}

/** A view's root and its heading, which takes the focus on navigation; with `text` (one line on
 * what the page is for) or `action` (the page's main action, at the heading's end), the design
 * system's page header (the admin's pages have both). */
export function Page({ testId, title, headingTestId, text, textTestId, action, children }: {
  readonly testId: string;
  readonly title: string;
  readonly headingTestId?: string | undefined;
  readonly text?: string | undefined;
  /** The line's test id: `${testId}-text` unless set. */
  readonly textTestId?: string | undefined;
  readonly action?: ComponentChildren;
  readonly children?: ComponentChildren;
}) {
  const heading = (
    <h1 tabIndex={-1} data-testid={headingTestId}>
      {title}
    </h1>
  );
  return (
    <div data-testid={testId} class="view">
      {action === undefined && text === undefined ? (
        heading
      ) : (
        <header class="ds-page-header view-header">
          {text === undefined ? (
            heading
          ) : (
            <div class="ds-page-header-words">
              {heading}
              <p data-testid={textTestId ?? `${testId}-text`}>{text}</p>
            </div>
          )}
          {action !== undefined && <div class="ds-page-header-action">{action}</div>}
        </header>
      )}
      {children}
    </div>
  );
}

/** The root of a page someone sees before they are signed in: a card in the window's middle, with
 * Salsa's mark and name over its heading (which takes the focus, as a page's does). */
export function Welcome({ testId, title, children }: { readonly testId: string; readonly title: string; readonly children?: ComponentChildren }) {
  return (
    <div data-testid={testId} class="view welcome">
      <div class="welcome-card">
        <p class="welcome-brand" data-testid="app-welcome-brand">
          <Mark class="welcome-mark" />
          {t('app.name')}
        </p>
        <h1 tabIndex={-1}>{title}</h1>
        {children}
      </div>
    </div>
  );
}
