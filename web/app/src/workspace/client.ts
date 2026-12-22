// What the workspace uses of the session's client at run time, which isn't in the person's views'
// chunk with the workspace (person-views.ts): it is in the client's chunk (vite.app.config.ts's
// `salsa-client` group), which the shell loads beside that one (views/chunk.tsx's `sessionClient`),
// and the iframe page loads too. Importing @salsa/elements defines its elements.

export { listen, prepareSessions, TicketError } from '@salsa/client';
export { AGENT_MESSAGES, agentWatch } from '@salsa/elements';
