// What the workspace uses of the session's client at run time, which isn't in the person's views'
// chunk with the workspace (person-views.ts): it is in the client's chunk (vite.app.config.ts's
// `salsa-client` group), which the shell loads beside that one (views/chunk.tsx's `sessionClient`),
// and the iframe page loads too. Importing @salsa/elements defines its elements.

import type { FilesAccess } from '@salsa/client';

export { bestWay, droppedFiles, FileMoves, listen, pickedFiles, prepareSessions, TicketError } from '@salsa/client';
export { AGENT_MESSAGES, agentWatch } from '@salsa/elements';

/** The access of Salsa's own page to a session's files: its sign-in cookie, on its own origin. */
export const ownFiles: FilesAccess = (session) => Promise.resolve({ url: `/api/v1/live-sessions/${session}`, authorization: null });
