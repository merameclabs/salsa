// The oversight's views: the live sessions and the audit log, in the admin's views' chunk
// (admin/views.tsx), which the shell imports the first time either shows, for an admin or an
// auditor (`me.auditor`).

import type { OversightRoute } from '../routes.ts';
import { AuditLog } from './audit.tsx';
import { LiveSessions } from './live.tsx';

export function OversightView({ route }: { readonly route: OversightRoute }) {
  return route.view === 'live' ? <LiveSessions /> : <AuditLog filter={route.filter} />;
}
