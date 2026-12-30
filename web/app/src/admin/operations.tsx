// What needs an admin (an admin's operations page): `admin_operations_get`, read again every 5 s
// while the page is open. First what needs them, a line each, or that nothing does: a certificate
// near its end (a `[tls]` one is theirs to replace; a self-signed one the server renews itself),
// `--acme`'s renewal failing, or the self-signed one served while no ACME certificate has come,
// the state directory's disk nearly full or full within two days at its pace, a node fenced from its store, confirmations waiting. Then
// the parts in full: the confirmations waiting by approver, the HTTPS certificate, the node's outage
// model and its disk. All but the first are the answering node's, which the page names.

import type { AdminOperations, OutageState, ServedCertificate } from '@salsa/api';
import { useEffect } from 'preact/hooks';

import { api } from '../api.ts';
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

function Certificate({ cert }: { readonly cert: ServedCertificate | null }) {
  if (cert === null) return <p class="view-text">{t('ops.cert.none')}</p>;
  return (
    <div class="admin-fetch-result" data-ok={String(!cert.due)} data-testid="app-ops-cert">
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

function Outage({ outage }: { readonly outage: OutageState | null }) {
  if (outage === null) return <p class="view-text">{t('ops.outage.none')}</p>;
  const state = outage.ending ? t('ops.outage.ending') : outage.frozen ? t('ops.outage.frozen') : outage.fenced ? t('ops.outage.fenced') : t('ops.outage.ok');
  return (
    <div class="admin-fetch-result" data-ok={String(!outage.fenced)} data-testid="app-ops-outage">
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
  return (
    <>
      <section data-testid="app-ops-needs">
        <h2>{t('ops.needs.title')}</h2>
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
      <section>
        <h2>{t('ops.confirmations.title')}</h2>
        {ops.confirmations.length === 0 ? (
          <p class="view-text">
            {t('ops.confirmations.none')}
          </p>
        ) : (
          <Table
            id="app-ops-confirmations"
            caption={t('ops.confirmations.title')}
            columns={[t('ops.confirmations.approver'), t('ops.confirmations.waiting'), t('ops.confirmations.oldest')]}
            rows={ops.confirmations.map((a) => ({
              key: a.approver,
              header: <span data-testid={`app-ops-approver-${a.approver}`}>{a.name}</span>,
              cells: [String(a.pending), when(a.oldest_at)],
            }))}
          />
        )}
      </section>
      <section>
        <h2>{t('ops.cert.title')}</h2>
        <Certificate cert={ops.certificate} />
      </section>
      <section>
        <h2>{t('ops.outage.title', { node: ops.node })}</h2>
        <Outage outage={ops.outage} />
      </section>
      {ops.disk !== null && (
        <section>
          <h2>{t('ops.disk.title', { node: ops.node })}</h2>
          <p class="view-text" data-testid="app-ops-disk" data-ok={String(!ops.disk.low)}>
            {t('ops.disk.free', { free: gb(ops.disk.free_bytes), total: gb(ops.disk.total_bytes) })}
            {ops.disk.full_in_hours !== null && ` ${t('ops.disk.pace', { time: span(ops.disk.full_in_hours) })}`}
          </p>
        </section>
      )}
    </>
  );
}
