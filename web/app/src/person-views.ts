// What every person uses beyond the entry, one chunk loaded the first time any of it shows
// (views/chunk.tsx's `personViews`): the runs, the inbox and a confirmation, skills, Your agents,
// the consent page, home's task box with what needs the person (views/home-agents.tsx, which shares
// the runs' form and the confirmation's card), the recordings, Preferences (with the passkeys and
// this browser's notifications, notify.ts, which a sign-out also calls, and the shell once it has
// read `me`), first run, an invitation's
// page and the command palette; and the workspace, which the shell draws once the session's client
// has loaded beside this chunk (views/chunk.tsx's `sessionClient`).
//
// Each was a chunk of its own, with what they share in small ones more: each chunk's imports and
// the context gzip starts again without cost app_js_kb more than the code (4 kB when the agents'
// six became one; 3.5 kB more for the rest).
// Home loads it anyway, so a person who opens one of
// them most often has it already. The workspace was a chunk of its own, with the session's client
// as its import, which home has no need of; every page loaded both once idle anyway. In this one,
// with the client loaded beside it and not imported (workspace/client.ts), it is 2.3 kB less of
// app_js_kb, and the modules it shared with these views left the entry's chunk (4.3 kB of it).

export { ConfirmView, InboxView } from './confirms/views.tsx';
export { ConsentView } from './mine/consent.tsx';
export { HomeAgents } from './views/home-agents.tsx';
export { MineView } from './mine/views.tsx';
export { RunsView } from './runs/views.tsx';
export { SkillsView } from './skills/views.tsx';
export { PreferencesView } from './views/preferences.tsx';
export { RecordingsView } from './recordings/views.tsx';
export { FirstRunView } from './views/first-run.tsx';
export { InviteView } from './views/invite.tsx';
export { Palette } from './palette/palette.tsx';
export { endOthers, offAtSignOut } from './notify.ts';
export { focusSelected, prepare, WorkspaceView } from './workspace/workspace.tsx';
