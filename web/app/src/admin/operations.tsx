// What needs an admin (an admin's operations page): `admin_operations_get`, read again every 5 s
// while the page is open. First what needs them, a line each, or that nothing does: a certificate
// near its end (a `[tls]` one is theirs to replace; a self-signed one the server renews itself),
// `--acme`'s renewal failing, or the self-signed one served while no ACME certificate has come,
// the state directory's disk nearly full or full within two days at its pace, a node fenced from its store, confirmations waiting. Then
// the parts in full, each a card with its health beside its heading (a dot and a word): the HTTPS
// certificate, the node's outage model and its disk, which are the answering node's (the page names
// it), and the confirmations waiting by approver.

import type { AdminOperations, OutageState, ServedCertificate } from '@salsa/api';
import type { ComponentChildren } from 'preact';
import { useEffect } from 'preact/hooks';

import { api } from '../api.ts';
import { StatusPill, type Tone } from '../ds/pill.tsx';
import { Table } from '../ds/table.tsx';
import { type MessageKey, t } from '../messages/index.ts';
import { when } from '../when.ts';
import { ErrorState, Loading } from '../views/states.tsx';
import { useRead } from './pages.ts';

/** How often the page reads it again. */
const EVERY_MS = 5000;

const GB = new Intl.NumberFormat(undefined, { style: 'unit', unit: 'gigabyte', maximumFractionDigits: 1 });
const gb = (bytes: number): string => GB.format(bytes / 1e9);

/** How long until the disk is full: in hours, and from three days on in days. */
const span = (hours: number): string => (hours < 1 ? t('ops.disk.hour') : hours < 72 ? t('ops.disk.hours', { count: hours }) : t('ops.disk.days', { count: Math.floor(hours / 24) }));

/** What needs the admin now, a sentence each, the most urgent first. */
function needs(ops: AdminOperations): string[] {
  const lines: string[] = [];
  const cert = ops.certificate;
  if (cert?.due === true) {
    const at = when(cert.not_after);
    if (cert.kind === 'configured') {
      lines.push(cert.days_left < 0 ? t('ops.needs.tls.ended', { at }) : t('ops.needs.tls', { count: cert.days_left, at }));
    } else if (cert.kind === 'acme') {
      lines.push(t('ops.needs.acme', { at }));
    } else if (cert.kind === 'acme_waiting') {
      lines.push(t('ops.needs.acme.waiting'));
    } else {
      lines.push(t('ops.needs.self', { at }));
    }
  }
  if (ops.disk?.low === true) {
    const room = { node: ops.node, free: gb(ops.disk.free_bytes), total: gb(ops.disk.total_bytes) };
    const hours = ops.disk.full_in_hours;
    lines.push(hours === null ? t('ops.needs.disk', room) : t('ops.needs.disk.soon', { ...room, time: span(hours) }));
  }
  if (ops.outage?.fenced === true) lines.push(t('ops.needs.fenced', { node: ops.node, s: Math.floor(ops.outage.stale_ms / 1000) }));
  const waiting = ops.confirmations.reduce((n, a) => n + a.pending, 0);
  if (waiting > 0) lines.push(t('ops.needs.confirmations', { count: waiting }));
  return lines;
}

/** What each kind of certificate is called. */
const KINDS: Readonly<Record<ServedCertificate['kind'], MessageKey>> = {
  self_signed: 'ops.cert.self',
  configured: 'ops.cert.configured',
  acme: 'ops.cert.acme',
  acme_waiting: 'ops.cert.acme.waiting',
};

/** A part's health, a dot and a word beside its heading: the word says it, the colour repeats it. */
function Health({ tone, children }: { readonly tone: Tone; readonly children: string }) {
  return <StatusPill tone={tone}>{children}</StatusPill>;
}

/** A part of the page: its heading with its health beside it, then what it has to say. */
function Part({ title, health, children }: { readonly title: string; readonly health?: ComponentChildren; readonly children: ComponentChildren }) {
  return (
    <section class="ops-part ds-card">
      <div class="ops-part-head">
        <h2>{title}</h2>
        {health}
      </div>
      {children}
    </section>
  );
}

function Certificate({ cert }: { readonly cert: ServedCertificate | null }) {
  if (cert === null) return <p class="view-text">{t('ops.cert.none')}</p>;
  return (
    <div class="ops-facts" data-ok={String(!cert.due)} data-testid="app-ops-cert">
      <dl>
        <dt>{t('ops.cert.kind')}</dt>
        <dd data-testid="app-ops-cert-kind">{t(KINDS[cert.kind])}</dd>
        <dt>{t('ops.cert.ends')}</dt>
        <dd data-testid="app-ops-cert-ends">{t('ops.cert.days', { at: when(cert.not_after), count: cert.days_left })}</dd>
        <dt>{t('ops.cert.sha256')}</dt>
        <dd data-testid="app-ops-cert-sha256">
          <code>{cert.sha256}</code>
        </dd>
      </dl>
    </div>
  );
}

/** A node's store in a word: the pill's. */
function outageWord(outage: OutageState): readonly [Tone, string] {
  if (outage.ending) return ['danger', t('ops.health.ending')];
  if (outage.fenced) return ['danger', t('ops.health.fenced')];
  return ['success', t('ops.health.ok')];
}

function Outage({ outage }: { readonly outage: OutageState | null }) {
  if (outage === null) return <p class="view-text">{t('ops.outage.none')}</p>;
  const state = outage.ending ? t('ops.outage.ending') : outage.frozen ? t('ops.outage.frozen') : outage.fenced ? t('ops.outage.fenced') : t('ops.outage.ok');
  return (
    <div class="ops-facts" data-ok={String(!outage.fenced)} data-testid="app-ops-outage">
      <dl>
        <dt>{t('ops.outage.state')}</dt>
        <dd data-testid="app-ops-outage-state">{state}</dd>
        <dt>{t('ops.outage.read')}</dt>
        <dd>{t('ops.outage.ago', { s: Math.floor(outage.stale_ms / 1000) })}</dd>
        <dt>{t('ops.outage.settings')}</dt>
        <dd>
          <code>{`locking = "${outage.locking}", stale_after_s = ${outage.stale_after_s}, lease_s = ${outage.lease_s}`}</code>
        </dd>
      </dl>
    </div>
  );
}

export function OperationsView() {
  const [read, , load] = useRead(() => api.adminOperationsGet().then((ops) => ({ ops })));
  useEffect(() => {
    load();
    const every = setInterval(load, EVERY_MS);
    return () => clearInterval(every);
  }, []);

  if (read.state === 'loading') return <Loading />;
  if (read.state === 'error') return <ErrorState message={read.message} onRetry={load} />;
  const { ops } = read;
  const lines = needs(ops);
  const waiting = ops.confirmations.reduce((n, a) => n + a.pending, 0);
  const cert = ops.certificate;
  return (
    <>
      <section class={`ops-needs ds-card${lines.length > 0 ? ' needs' : ''}`} data-testid="app-ops-needs" aria-labelledby="app-ops-needs-title">
        <div class="ops-part-head">
          <h2 id="app-ops-needs-title">{t('ops.needs.title')}</h2>
          {lines.length === 0 ? <Health tone="success">{t('ops.health.all')}</Health> : <Health tone="warning">{t('ops.health.count', { count: lines.length })}</Health>}
        </div>
        {lines.length === 0 ? (
          <p class="view-text" data-testid="app-ops-nothing">
            {t('ops.needs.nothing')}
          </p>
        ) : (
          <ul>
            {lines.map((line) => (
              <li key={line}>{line}</li>
            ))}
          </ul>
        )}
      </section>
      <div class="ops-parts">
        <Part
          title={t('ops.cert.title')}
          health={cert !== null && (cert.due ? <Health tone={cert.days_left < 0 ? 'danger' : 'warning'}>{t('ops.health.due')}</Health> : <Health tone="success">{t('ops.health.ok')}</Health>)}
        >
          <Certificate cert={cert} />
        </Part>
        <Part title={t('ops.outage.title', { node: ops.node })} health={ops.outage !== null && <Health tone={outageWord(ops.outage)[0]}>{outageWord(ops.outage)[1]}</Health>}>
          <Outage outage={ops.outage} />
        </Part>
        {ops.disk !== null && (
          <Part title={t('ops.disk.title', { node: ops.node })} health={ops.disk.low ? <Health tone="warning">{t('ops.health.low')}</Health> : <Health tone="success">{t('ops.health.ok')}</Health>}>
            <p class="view-text" data-testid="app-ops-disk" data-ok={String(!ops.disk.low)}>
              {t('ops.disk.free', { free: gb(ops.disk.free_bytes), total: gb(ops.disk.total_bytes) })}
              {ops.disk.full_in_hours !== null && ` ${t('ops.disk.pace', { time: span(ops.disk.full_in_hours) })}`}
            </p>
          </Part>
        )}
        <Part title={t('ops.confirmations.title')} health={waiting > 0 && <Health tone="warning">{t('ops.health.waiting', { count: waiting })}</Health>}>
          {ops.confirmations.length === 0 ? (
            <p class="view-text">{t('ops.confirmations.none')}</p>
          ) : (
            <Table
              id="app-ops-confirmations"
              caption={t('ops.confirmations.title')}
              captionHidden
              columns={[t('ops.confirmations.approver'), t('ops.confirmations.waiting'), t('ops.confirmations.oldest')]}
              rows={ops.confirmations.map((a) => ({
                key: a.approver,
                header: <span data-testid={`app-ops-approver-${a.approver}`}>{a.name}</span>,
                cells: [String(a.pending), when(a.oldest_at)],
              }))}
            />
          )}
        </Part>
      </div>
    </>
  );
}
