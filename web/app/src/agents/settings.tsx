// The server's settings: first the mail server, which an admin sets
// here (`./mail.tsx`); then, read-only, what the server
// started with (`admin_settings_get`). The budgets first, `[limits]` and `[budget]`, each key with its value, its
// default and its range; then the rest, a table for each section of the configuration. Nothing
// here changes them: the configuration file and salsa serve's flags are the source. The server
// sends no secret, and a secret's key says it is set.

import type { AdminSettings, SettingsSection } from '@salsa/api';
import { useEffect, useState } from 'preact/hooks';

import { api, messageOf } from '../api.ts';
import { Table } from '../ds/table.tsx';
import { t } from '../messages/index.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { BUDGETS, rangeText, sectionTitle, settingText } from './admin-views.ts';
import { MailSection } from './mail.tsx';
import { AgentsNav } from './nav.tsx';

type Read =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly settings: AdminSettings };

/** A section's test id's part: its table, and a repeated table's entry's name. */
function idOf(section: SettingsSection): string {
  const id = section.name === null ? section.table : `${section.table}-${section.name}`;
  return id.replace(/[^A-Za-z0-9-]/g, '_');
}

export function SettingsView() {
  const [read, setRead] = useState<Read>({ state: 'loading' });

  const load = () => {
    setRead({ state: 'loading' });
    api.adminSettingsGet().then(
      (settings) => setRead({ state: 'ready', settings }),
      (e: unknown) => {
        setRead({ state: 'error', message: messageOf(e) });
      },
    );
  };
  useEffect(load, []);

  const ready = read.state === 'ready' ? read.settings : null;
  const budgets = ready?.sections.filter((s) => BUDGETS.includes(s.table)) ?? [];
  const rest = ready?.sections.filter((s) => !BUDGETS.includes(s.table)) ?? [];
  return (
    <>
      <AgentsNav current="settings" />
      <section class="agents-settings" data-testid="app-settings-mail" aria-labelledby="app-settings-mail-heading">
        <h2 id="app-settings-mail-heading">{t('mail.title')}</h2>
        <p class="view-text">{t('mail.text')}</p>
        <MailSection />
      </section>
      {read.state === 'loading' && <Loading />}
      {read.state === 'error' && <ErrorState message={read.message} onRetry={load} />}
      {ready !== null && (
        <div class="agents-settings">
          <h2>{t('settings.started.title')}</h2>
          <p class="view-text">{t('settings.started.text')}</p>
          <p data-testid="app-settings-mode">{t(ready.mode === 'dev' ? 'settings.mode.dev' : 'settings.mode.login')}</p>
          <section data-testid="app-settings-budgets" aria-labelledby="app-settings-budgets-heading">
            <h3 id="app-settings-budgets-heading">{t('settings.budgets.title')}</h3>
            <p class="view-text">{t('settings.budgets.text')}</p>
            {budgets.map((section) => (
              <Table
                key={idOf(section)}
                id={`app-settings-${idOf(section)}`}
                caption={sectionTitle(section)}
                stacks
                columns={[t('settings.key'), t('settings.value'), t('settings.default'), t('settings.range')]}
                rows={section.keys.map((key) => ({
                  key: key.key,
                  header: <code class="agents-command">{key.key}</code>,
                  cells: [
                    <span key="value" data-testid={`app-settings-${idOf(section)}-${key.key}`}>
                      {settingText(key)}
                    </span>,
                    key.default === null ? '' : typeof key.default === 'boolean' ? t(key.default ? 'settings.true' : 'settings.false') : String(key.default),
                    rangeText(key),
                  ],
                }))}
              />
            ))}
          </section>
          <details class="agents-settings-rest" data-testid="app-settings-rest">
            <summary data-testid="app-settings-rest-summary">
              {t('settings.rest.title')} <span class="agents-state-when">{t('settings.rest.count', { count: rest.length })}</span>
            </summary>
            {rest.map((section) => (
              <Table
                key={idOf(section)}
                id={`app-settings-${idOf(section)}`}
                caption={sectionTitle(section)}
                stacks
                columns={[t('settings.key'), t('settings.value')]}
                rows={section.keys.map((key) => ({
                  key: key.key,
                  header: <code class="agents-command">{key.key}</code>,
                  cells: [
                    <span key="value" data-testid={`app-settings-${idOf(section)}-${key.key}`}>
                      {settingText(key)}
                    </span>,
                  ],
                }))}
              />
            ))}
          </details>
        </div>
      )}
    </>
  );
}
