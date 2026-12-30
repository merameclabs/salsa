// The recordings' views: one chunk, which the shell imports
// the first time Recordings or a recording shows. A recording's player loads @salsa/elements in a
// chunk of its own, shared with the workspace's.

import type { RecordingsRoute } from '../routes.ts';
import { Recordings } from './list.tsx';
import { RecordingPage } from './recording.tsx';

export function RecordingsView({ route }: { readonly route: RecordingsRoute }) {
  return route.view === 'recordings' ? <Recordings filter={route.filter} /> : <RecordingPage route={route} key={route.run ?? route.id} />;
}
