// The per-action policy (Agents' access): the policy in force (its version, who set it and when, its
// policies' ids), its text to edit, Check (`admin_policy_check`, nothing stored) and Save as the
// next version (`admin_policy_put` by the tag this page read), and the schema a policy is checked
// against. A check's or a save's problems are listed under the text, and announced; a save someone
// else's set made stale says so, and keeps the text.

import type { AdminPolicy } from '@salsa/api';
import { useEffect, useState } from 'preact/hooks';

import { api, fieldErrors, isCode, messageOf } from '../api.ts';
import { Button } from '../ds/button.tsx';
import { TextArea } from '../ds/field.tsx';
import { t } from '../messages/index.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { when } from '../when.ts';
import { AgentsNav } from './nav.tsx';

type Read =
  | { readonly state: 'loading' }
  | { readonly state: 'error'; readonly message: string }
  | { readonly state: 'ready'; readonly policy: AdminPolicy };

/** What the last Check or Save found. */
type Outcome =
  | { readonly kind: 'none' }
  | { readonly kind: 'ok'; readonly text: string }
  | { readonly kind: 'problems'; readonly problems: readonly string[] }
  | { readonly kind: 'error'; readonly text: string };

/** The policy in force, in words. */
function versionText(p: AdminPolicy): string {
  if (p.built_in) return t('policy.built-in');
  return t('policy.version', { version: p.version, when: p.set_at === null ? '' : when(p.set_at), by: p.set_by_who ?? '' });
}

/** The annotations that hold what a permit allows, as Cedar writes them, and what each does. */
const HOLDS = [
  ['@hold("confirm")', 'policy.holds.confirm'],
  ['@hold("approver")', 'policy.holds.approver'],
  ['@hold("grace")', 'policy.holds.grace'],
  ['@require_observer', 'policy.holds.observer'],
] as const;

/** A policy to start from: the administrator's guide's. */
const EXAMPLE = `@id("second-person")
@hold("approver")
permit (principal, action == Salsa::Action::"shell.run", resource)
when { resource.tags.contains("db") };`;

export function PolicyView() {
  const [read, setRead] = useState<Read>({ state: 'loading' });
  const [text, setText] = useState('');
  const [busy, setBusy] = useState<'check' | 'save' | null>(null);
  const [outcome, setOutcome] = useState<Outcome>({ kind: 'none' });

  const load = () => {
    setRead({ state: 'loading' });
    api.adminPolicyGet().then(
      (policy) => {
        setRead({ state: 'ready', policy });
        setText(policy.text);
      },
      (e: unknown) => {
        setRead({ state: 'error', message: messageOf(e) });
      },
    );
  };
  useEffect(load, []);

  const failed = (e: unknown) => {
    const problems = fieldErrors(e)
      .filter((f) => f.name === '/text')
      .map((f) => f.detail);
    if (problems.length > 0) setOutcome({ kind: 'problems', problems });
    else if (isCode(e, 412)) setOutcome({ kind: 'error', text: t('policy.stale') });
    else setOutcome({ kind: 'error', text: messageOf(e) });
  };

  const check = () => {
    setBusy('check');
    setOutcome({ kind: 'none' });
    api.adminPolicyCheck({ text }).then(
      (checked) => {
        setBusy(null);
        setOutcome(
          checked.valid
            ? { kind: 'ok', text: t('policy.checked', { count: t('policy.checked.count', { count: checked.ids.length }) }) }
            : { kind: 'problems', problems: checked.problems },
        );
      },
      (e: unknown) => {
        setBusy(null);
        failed(e);
      },
    );
  };

  const save = () => {
    if (read.state !== 'ready') return;
    setBusy('save');
    setOutcome({ kind: 'none' });
    api.adminPolicyPut({ text }, { ifMatch: read.policy.etag }).then(
      (policy) => {
        setBusy(null);
        setRead({ state: 'ready', policy });
        setText(policy.text);
        setOutcome({ kind: 'ok', text: t('policy.saved', { version: policy.version }) });
      },
      (e: unknown) => {
        setBusy(null);
        failed(e);
      },
    );
  };

  return (
    <>
      <AgentsNav current="policy" />
      {read.state === 'loading' && <Loading />}
      {read.state === 'error' && <ErrorState message={read.message} onRetry={load} />}
      {read.state === 'ready' && (
        <>
          <div class="policy-in-force">
            <p data-testid="app-policy-version">{versionText(read.policy)}</p>
            <p data-testid="app-policy-ids" class="view-text">
              {t('policy.ids', { ids: read.policy.ids.join(', ') })}
            </p>
          </div>
          <TextArea
            id="app-policy-text"
            label={t('policy.field')}
            description={t('policy.field.help')}
            value={text}
            onInput={setText}
            error={outcome.kind === 'problems' ? t('policy.problems', { count: outcome.problems.length }) : undefined}
          />
          <div class="policy-buttons">
            <Button testId="app-policy-check" busy={busy === 'check'} disabled={busy === 'save'} onClick={check}>
              {t('policy.check')}
            </Button>
            <Button variant="primary" testId="app-policy-save" busy={busy === 'save'} disabled={busy === 'check'} onClick={save}>
              {t('policy.save')}
            </Button>
          </div>
          <p class="view-text" data-testid="app-policy-save-help">
            {t('policy.save.help')}
          </p>
          <div role="status" data-testid="app-policy-said" class="admin-status">
            {outcome.kind === 'ok' && outcome.text}
          </div>
          <div role="alert" data-testid="app-policy-problems" class="policy-problems">
            {outcome.kind === 'error' && <p>{outcome.text}</p>}
            {outcome.kind === 'problems' && (
              <>
                <p>{t('policy.problems', { count: outcome.problems.length })}</p>
                <ul>
                  {outcome.problems.map((line, i) => (
                    <li key={i} class="agents-command">
                      {line}
                    </li>
                  ))}
                </ul>
              </>
            )}
          </div>
          <details class="policy-schema" data-testid="app-policy-holds">
            <summary data-testid="app-policy-holds-summary">{t('policy.holds')}</summary>
            <p>{t('policy.holds.text')}</p>
            <dl class="policy-holds">
              {HOLDS.map(([code, words]) => (
                <div key={code}>
                  <dt>
                    <code>{code}</code>
                  </dt>
                  <dd>{t(words)}</dd>
                </div>
              ))}
            </dl>
          </details>
          <details class="policy-schema" data-testid="app-policy-example">
            <summary data-testid="app-policy-example-summary">{t('policy.example')}</summary>
            <p>{t('policy.example.text')}</p>
            <pre>{EXAMPLE}</pre>
          </details>
          <details class="policy-schema" data-testid="app-policy-schema">
            <summary data-testid="app-policy-schema-summary">{t('policy.schema')}</summary>
            <pre>{read.policy.schema}</pre>
          </details>
        </>
      )}
    </>
  );
}
