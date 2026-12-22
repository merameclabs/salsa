// The app's entry: the theme before the first render, then the shell,
// which loads the current user and renders the route.

// First: the props the build wrote short are named in full again in each element made after it.
import './short-props-hook.ts';
import './ds/tokens.css';
import './ds/base.css';

import { render } from 'preact';

import { current } from './navigate.ts';
import { isWorkspace, needsUser } from './routes.ts';
import { readChoicesEarly } from './runs/choices.ts';
import { applyTheme } from './theme.ts';
import { personViews } from './views/chunk.tsx';
import { App } from './views/shell.tsx';
// The page's `?transport=` and `?dev_latency_ms=`, read before any navigation changes the URL.
import './workspace/page-params.ts';

applyTheme();
// The person's views' chunk (home's task box, and most pages' bodies), asked for now, beside `me`,
// rather than once the page has drawn. A session's page needs the
// workspace's first, and a page for nobody none.
if (needsUser(current()) && !isWorkspace(current())) personViews.get().catch(() => {});
// Home's task box's reads too, beside `me`: its first picture is home's largest.
if (current().view === 'home') readChoicesEarly();
const root = document.getElementById('app');
if (root === null) throw new Error('the page has no #app');
render(<App />, root);
