// The workspace: every open session as a tab, loaded lazily with
// @salsa/elements and @salsa/client, so that the app's entry doesn't carry the client. The shell
// holds the tabs' model (model.ts) and the heading's text; this renders the bar and a panel for
// each tab, each panel with its element and its controls (session.tsx).
//
// - The bar is one line: the heading (the selected session's name), which only a screen reader
//   meets (the selected tab shows the name),
//   the tabs, each with its kind's icon, its state's dot and its close button, and at its end the
//   selected panel's actions, which the panel draws over the room the bar keeps for them
//   (`--ws-actions`, which the panel sets): they stay in the panel, after the tabs in the Tab
//   order.
//
// - Only the selected panel shows. Every element but the selected one has `hidden`, and every one
//   has it while another route shows: its session is told it is in the background.
// - Selecting a tab from the list replaces the URL; Enter on a tab gives the keyboard
//   to its session; Delete closes it.
// - The ninth target shows a note in place of a panel.

import { useCallback, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { appWindow, monitor, squareTerminal } from '../ds/icons.ts';
import { panelId, TabPanel, Tabs } from '../ds/tabs.tsx';
import { t } from '../messages/index.ts';
import { sessionClient } from '../views/chunk.tsx';
import { type Joined, type Workspace, type WorkspaceTab } from './model.ts';
import { type PanelState, SessionPanel, tabTitle } from './session.tsx';

export interface WorkspaceProps {
  readonly ws: Workspace;
  /** The workspace's route shows (rather than another view). */
  readonly shown: boolean;
  /** The heading: the selected session's name, the bar's title while the workspace shows. */
  readonly heading: string;
  /** The name the route asked for when the workspace was full, else null. */
  readonly full: string | null;
  readonly onSelect: (key: string) => void;
  readonly onClose: (key: string) => void;
  /** `target_get` found no such target: the tab goes, and the route says not found. */
  readonly onNotFound: (key: string) => void;
  /** An open or a join found the browser signed out (its launch's 401, or its target's read): the
   * tab, which has no session to keep, goes, and its route to sign-in. */
  readonly onRefused: (key: string) => void;
  /** A join's session has been read: its tab is titled by it. */
  readonly onJoined: (key: string, joined: Joined) => void;
}

/** The tab list's id: a tab is `app-ws-tab-KEY`, its panel `app-ws-panel-KEY`. */
const LIST = 'app-ws';

/** A tab's test-id suffix: a target's name, or `join.ID` (`unlisted.ID`): a `.` can't be in a target's name. */
export function tabSuffix(tab: WorkspaceTab): string {
  if (tab.kind === 'target') return tab.name;
  // An admin's unlisted watch (invisible monitoring) is a tab of its own beside a listed one.
  return `${tab.unlisted === true ? 'unlisted' : 'join'}.${tab.name}`;
}

/** Prepares the page for its sessions while it is idle:
 * a terminal's and a desktop's workers started ahead, and their WebAssembly compiled, from the
 * build's assets, so that an open waits for none of it. The shell calls it once this module has
 * loaded. */
export function prepare(): void {
  sessionClient.value!.prepareSessions({ assets: __SALSA_CLIENT_ASSETS__ });
}

/** The selected panel's element, focused when its session is open; whether it was. */
export function focusSelected(): boolean {
  const el = document.querySelector<HTMLElement & { status?: { status: string } }>(
    '[data-testid="app-session"] .ds-tabpanel:not([hidden]) .session-screen',
  );
  if (el === null || el.hidden || el.status?.status !== 'open') return false;
  el.focus();
  return true;
}

export function WorkspaceView({ ws, shown, heading, full, onSelect, onClose, onNotFound, onRefused, onJoined }: WorkspaceProps) {
  const [states, setStates] = useState<Readonly<Record<string, PanelState>>>({});
  const title = useRef<HTMLHeadingElement>(null);
  // The heading was the shell's until this view showed: the focus it had (nowhere now) is this one's.
  useLayoutEffect(() => {
    if (shown && (document.activeElement === null || document.activeElement === document.body)) title.current?.focus();
  }, []);
  const onState = useCallback((key: string, state: PanelState) => setStates((all) => ({ ...all, [key]: state })), []);
  const selected = full === null ? ws.selected : null;

  const word = (key: string): string | undefined => {
    const state = states[key];
    if (state === undefined) return undefined;
    // The target's own question is an answer to give; an agent's request is the run's "Waiting for you".
    if (state.status === 'prompt') return t('workspace.tab.status.prompt');
    if (state.prompt) return t('workspace.tab.needs-you');
    return state.status === 'open' ? undefined : t(`workspace.tab.status.${state.status}`);
  };

  const enter = (key: string) => document.getElementById(panelId(LIST, key))?.querySelector<HTMLElement>('.session-screen')?.focus();

  return (
    <div class="workspace">
      <div class="workspace-bar">
        {shown && (
          <h1 tabIndex={-1} data-testid="app-session-target" class="workspace-title" title={heading} ref={title}>
            {heading}
          </h1>
        )}
        <Tabs
          id={LIST}
          label={t('workspace.tabs')}
          testId="app-tabs"
          selected={selected}
          onSelect={onSelect}
          onClose={onClose}
          onEnter={enter}
          tabs={ws.tabs.map((tab) => {
            const state = states[tab.key];
            const status = word(tab.key);
            const kind = state?.kind ?? (tab.kind === 'join' ? tab.sessionKind : null);
            const label = tabTitle(tab);
            return {
              key: tab.key,
              label,
              testId: `app-tab-${tabSuffix(tab)}`,
              dataStatus: state?.status ?? 'idle',
              icon: kind === 'terminal' ? squareTerminal : kind === 'desktop' ? monitor : appWindow,
              closeLabel: t('workspace.tab.close', { name: label }),
              closeTestId: `app-tab-close-${tabSuffix(tab)}`,
              ...(status === undefined ? {} : { status, urgent: state?.prompt === true || state?.status === 'prompt' }),
            };
          })}
        />
      </div>
      {full !== null && (
        <p data-testid="app-workspace-full" class="workspace-full" role="status">
          {t('workspace.full', { count: ws.tabs.length, name: full })}
        </p>
      )}
      {ws.tabs.map((tab) => {
        const on = tab.key === selected;
        return (
          <TabPanel id={LIST} tabKey={tab.key} selected={on} key={tab.key} testId={`app-panel-${tabSuffix(tab)}`}>
            <SessionPanel
              tab={tab}
              visible={on && shown}
              onState={onState}
              onClose={onClose}
              onNotFound={onNotFound}
              onRefused={onRefused}
              onJoined={onJoined}
            />
          </TabPanel>
        );
      })}
    </div>
  );
}
