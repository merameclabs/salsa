// The audit log: its entries newest first, found by what (an action, or a family),
// who (an email or an id), the subject and local days, with Show more, and exported as JSON Lines
// (`audit.jsonl`) with the same filters. The filters are the URL's query: Find pushes it, and the
// list reads it again.
// At a glance: the filters in one row at one height, their hints and To's error in
// a line under it (on a phone, folded under Filters until one is in use, and each entry a block:
// what and when, then who, the subject and the detail, each on its line); each entry's time how long ago (its exact time on hover), its action a short
// phrase with its family's icon (the action's name on hover), and who by their email.

import { useEffect, useState } from 'preact/hooks';

import { usePages } from '../admin/pages.ts';
import { api, messageOf } from '../api.ts';
import { type AuditFilter, NO_AUDIT_FILTER, auditBackwards, auditFilterQuery, auditQuery, detailParts } from '../audit.ts';
import { saveAs } from '../download.ts';
import { Button } from '../ds/button.tsx';
import { EmptyState } from '../ds/empty-state.tsx';
import { Field } from '../ds/field.tsx';
import { Icon } from '../ds/icon.tsx';
import {
  type Path,
  appWindow,
  bot,
  circle,
  circleCheck,
  circleUser,
  film,
  graduationCap,
  inbox,
  keyRound,
  lock,
  plug,
  scrollText,
  searchX,
  users,
} from '../ds/icons.ts';
import { Table } from '../ds/table.tsx';
import { has, t } from '../messages/index.ts';
import { go } from '../navigate.ts';
import { href } from '../routes.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { ago, when } from '../when.ts';

/** Each family of actions' icon (an action's family is its name before the dot). */
const FAMILY_ICONS: Readonly<Record<string, Path>> = {
  session: appWindow,
  clipboard: appWindow,
  recording: film,
  target: plug,
  client: plug,
  role: users,
  person: users,
  user: circleUser,
  invitation: circleUser,
  setup: circleCheck,
  approval: circleCheck,
  principal: bot,
  provider: bot,
  run: bot,
  agent: bot,
  secret: lock,
  policy: lock,
  consent: keyRound,
  connector_token: keyRound,
  chat: inbox,
  skill: graduationCap,
  audit: scrollText,
  login: circleUser,
  passkey: keyRound,
  step_up: keyRound,
  credential: keyRound,
};

/** An action's icon: its family's, else a plain one (a family new to the app). */
function actionIcon(action: string): Path {
  const family = action.split('.')[0] ?? '';
  return (Object.hasOwn(FAMILY_ICONS, family) ? FAMILY_ICONS[family] : undefined) ?? circle;
}

/** An action as a short phrase, else its name (an action new to the app). */
function actionText(action: string): string {
  const key = `audit.what.${action}`;
  return has(key) ? t(key) : action;
}

/** A phone's width, where the filters are folded away under Filters until asked for, or in use
 * (base.css's is the same): the entries have the screen. */
const PHONE = '(max-width: 40rem)';

/** How often the times ago are said again. */
const AGO_MS = 30_000;

export function AuditLog({ filter }: { readonly filter: AuditFilter }) {
  const { list, busy, load, more } = usePages((f: AuditFilter, after) => api.auditList({ ...auditQuery(f), ...after }));
  const [saving, setSaving] = useState(false);
  const [said, setSaid] = useState('');
  const [exportError, setExportError] = useState<string | null>(null);
  const [action, setAction] = useState(filter.action ?? '');
  const [actor, setActor] = useState(filter.actor ?? '');
  const [subject, setSubject] = useState(filter.subject ?? '');
  const [from, setFrom] = useState(filter.from ?? '');
  const [to, setTo] = useState(filter.to ?? '');
  // The filters show, but on a phone, where they are folded until one is in use or they are asked
  // for; a window grown wider than a phone shows them again (Filters, which folds them, is gone).
  const [open, setOpen] = useState(() => auditFilterQuery(filter) !== '' || !matchMedia(PHONE).matches);
  useEffect(() => {
    const phone = matchMedia(PHONE);
    const widened = () => {
      if (!phone.matches) setOpen(true);
    };
    phone.addEventListener('change', widened);
    return () => phone.removeEventListener('change', widened);
  }, []);
  // The times ago are said again now and then: the list isn't read again by itself.
  const [, setTick] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => setTick((n) => n + 1), AGO_MS);
    return () => clearInterval(timer);
  }, []);

  const backwards = auditBackwards(filter);
  useEffect(() => {
    if (!backwards) load(filter);
  }, []);

  const find = (e: Event) => {
    e.preventDefault();
    const text = (value: string) => (value.trim() === '' ? null : value.trim());
    go(href({ view: 'audit', filter: { action: text(action), actor: text(actor), subject: text(subject), from: text(from), to: text(to) } }));
  };

  // The export: what the list's filters find, saved as audit.jsonl.
  const save = () => {
    setSaving(true);
    setSaid('');
    setExportError(null);
    api
      .auditExport(auditQuery(filter))
      .then((response) => response.blob())
      .then((blob) => {
        saveAs(blob, 'audit.jsonl');
        setSaid(t('audit.exported'));
      })
      .catch((e: unknown) => {
        setExportError(messageOf(e));
      })
      .finally(() => setSaving(false));
  };

  return (
    <>
      <form role="search" aria-label={t('audit.filters')} data-testid="app-audit-filters" class="audit-filters" onSubmit={find}>
        <details class="audit-fold" open={open} onToggle={(e) => setOpen((e.currentTarget as HTMLDetailsElement).open)}>
          <summary data-testid="app-audit-fold">{t('audit.fold')}</summary>
          <div class="audit-filter-row">
            <Field id="app-audit-action" label={t('audit.action')} describedBy="app-audit-action-hint" value={action} onInput={setAction} />
            <Field id="app-audit-actor" label={t('audit.actor')} describedBy="app-audit-actor-hint" value={actor} onInput={setActor} />
            <Field id="app-audit-subject" label={t('audit.subject')} value={subject} onInput={setSubject} />
            <Field id="app-audit-from" type="date" label={t('audit.from')} value={from} onInput={setFrom} />
            <Field
              id="app-audit-to"
              type="date"
              label={t('audit.to')}
              value={to}
              onInput={setTo}
              invalid={backwards}
              describedBy={backwards ? 'app-audit-to-error' : undefined}
            />
            <div class="audit-filter-actions">
              <Button type="submit" variant="primary" testId="app-audit-find">
                {t('audit.find')}
              </Button>
              <a href={href({ view: 'audit', filter: NO_AUDIT_FILTER })} data-testid="app-audit-clear">
                {t('audit.clear')}
              </a>
            </div>
          </div>
          <p class="ds-description audit-filter-notes" data-testid="app-audit-hints">
            <span id="app-audit-action-hint">{t('audit.action.hint')}</span> <span id="app-audit-actor-hint">{t('audit.actor.hint')}</span>
          </p>
          {backwards && (
            <p id="app-audit-to-error" class="ds-error" role="alert" data-testid="app-audit-to-error">
              {t('audit.to.before')}
            </p>
          )}
        </details>
      </form>
      <div class="audit-bar">
        <div class="audit-bar-words">
          <p role="status" data-testid="app-audit-count" class="view-text">
            {!backwards && list.state === 'ready' ? t('audit.count', { count: list.items.length }) : ''}
          </p>
          <p role="status" data-testid="app-audit-said" class="view-text">
            {said}
          </p>
        </div>
        <Button testId="app-audit-export" busy={saving} disabled={backwards} onClick={save}>
          {t('audit.export')}
        </Button>
      </div>
      {exportError !== null && (
        <p role="alert" class="ds-error" data-testid="app-audit-export-error">
          {exportError}
        </p>
      )}
      {backwards ? null : list.state === 'loading' ? (
        <Loading />
      ) : list.state === 'error' ? (
        <ErrorState message={list.message} onRetry={() => load(filter)} />
      ) : (
        <>
          {list.items.length === 0 && <EmptyState icon={searchX} text={t('audit.empty')} testId="app-audit-empty" />}
          {list.items.length > 0 && (
            <Table
              id="app-audit-table"
              // Who, Subject and Detail are names and ids: they wrap, an id inside itself, so that
              // the table fits a tablet's width.
              wraps
              caption={t('audit.table.caption')}
              captionHidden
              columns={[t('audit.table.at'), t('audit.table.who'), t('audit.table.action'), t('audit.table.subject'), t('audit.table.detail')]}
              rows={list.items.map((e) => ({
                key: String(e.seq),
                header: (
                  <span data-testid={`app-audit-${e.seq}`}>
                    <time dateTime={e.at} title={when(e.at)}>
                      {ago(e.at)}
                    </time>
                  </span>
                ),
                cells: [
                  <span key="who" data-testid="app-audit-who" title={e.actor}>
                    {e.who}
                  </span>,
                  <span key="action" class="audit-action" data-testid="app-audit-action-cell" data-action={e.action} title={e.action}>
                    <Icon icon={actionIcon(e.action)} />
                    {actionText(e.action)}
                  </span>,
                  <span key="subject" data-testid="app-audit-subject-cell">
                    {e.subject}
                  </span>,
                  // A name stands for a principal's id (a session's owner), which its title keeps,
                  // as Who's does the actor's.
                  <span key="detail" class="audit-detail" data-testid="app-audit-detail">
                    {detailParts(e.detail, e.names).map((part, i) => (
                      <>
                        {i === 0 ? '' : ', '}
                        <span class="audit-detail-key">{`${part.key}: `}</span>
                        {part.id === null ? part.text : <span title={part.id}>{part.text}</span>}
                      </>
                    ))}
                  </span>,
                ],
              }))}
            />
          )}
          {list.next !== null && (
            <p>
              <Button testId="app-audit-more" busy={busy} onClick={more}>
                {t('audit.more')}
              </Button>
            </p>
          )}
        </>
      )}
    </>
  );
}
